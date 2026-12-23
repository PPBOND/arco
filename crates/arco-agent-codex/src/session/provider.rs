use super::*;

#[async_trait]
impl Session for Live {
    fn event_consumer(&self) -> Option<arco_agent_api::EventConsumer> {
        Some(self.flow.consumer())
    }

    fn native_id(&self) -> &str {
        &self.id
    }

    fn child_request_current(&self, turn: &str) -> bool {
        let state = self.state.lock().unwrap();
        !state.closed && !state.cancelling && state.active.as_deref() == Some(turn)
    }
    fn allows_child_edits(&self, turn: &str) -> bool {
        let state = self.state.lock().unwrap();
        state.active.as_deref() == Some(turn)
            && state.child_edits_at_start
            && state.allows_child_edits()
    }
    async fn start_child(
        &self,
        turn: &str,
        req: arco_agent_api::StartRequest,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        self.launch_child(turn, req, sink).await
    }
    async fn finish_child_request(&self, request: Id, result: Result<String>) {
        let success = result.is_ok();
        let text = result.unwrap_or_else(|error| error.message);
        let _ = self
            .app
            .peer
            .respond(
                request,
                Ok(json!({"success":success,"contentItems":[{"type":"inputText","text":text}]})),
            )
            .await;
    }
    async fn inspect_child(&self, native_id: &str) -> Option<arco_agent_api::ChildThreadState> {
        let response = self
            .app
            .call(
                "thread/read",
                json!({
                    "threadId": native_id, "includeTurns": false,
                }),
            )
            .await
            .ok()?;
        let thread = &response["thread"];
        if thread["id"] != native_id || thread["parentThreadId"] != self.id {
            return None;
        }
        let mut app = self.app.state.lock().unwrap();
        if let Some(owner) = app.threads.get(&self.id).and_then(std::sync::Weak::upgrade)
            && std::ptr::eq(owner.as_ref(), self)
        {
            app.track_child(native_id, &owner);
        }
        Some(arco_agent_api::ChildThreadState {
            direct_input: Some(thread["canAcceptDirectInput"].as_bool().unwrap_or(false)),
            status: crate::runtime::reported_status(&thread["status"]),
            model: string(thread, "model"),
            effort: crate::runtime::reported_effort(thread, "reasoningEffort"),
        })
    }

    async fn fork_side_chat(
        &self,
        source: arco_agent_api::SideChatSource<'_>,
    ) -> Result<Arc<dyn arco_agent_api::SideChat>> {
        if source.native_id != self.id {
            return Err(bad_request("Side chat source changed"));
        }
        let (inference, active) = {
            let state = self.state.lock().unwrap();
            check_open(&state)?;
            let (inference, active) = state.side_inference();
            (inference.clone(), active)
        };
        self.app.fork_side_chat(source, inference, active).await
    }

    fn verify_side_chat(&self, side: &dyn arco_agent_api::SideChat) -> Result<()> {
        let state = self.state.lock().unwrap();
        let (inference, _) = state.side_inference();
        let changed = side.account().runtime != self.app.runtime_id
            || inference
                .model
                .as_deref()
                .is_some_and(|model| model != side.model())
            || inference
                .effort
                .as_deref()
                .is_some_and(|effort| side.reasoning_effort() != Some(effort))
            || inference
                .service_tier
                .as_deref()
                .is_some_and(|tier| side.service_tier() != Some(tier));
        if changed {
            return Err(AgentError::new(
                ErrorCode::HistoryChanged,
                "The main Codex runtime, model, reasoning effort or speed changed. Start a new side chat to inherit its current settings.",
            ));
        }
        Ok(())
    }

    fn current_options(&self) -> Option<Vec<ConfigOption>> {
        let state = self.state.lock().unwrap();
        Some(state.catalog.options(&state.selected))
    }

    fn can_send_during_turn(&self, _: &[ContentBlock], awaiting_input: bool) -> bool {
        !awaiting_input && !self.state.lock().unwrap().recovery.uncertain()
    }

    fn has_active_turn(&self) -> bool {
        self.state.lock().unwrap().active.is_some()
    }

    fn steerable_turn(&self) -> Option<String> {
        let state = self.state.lock().unwrap();
        if state.closed
            || state.cancelling
            || state.recovery.uncertain()
            || !state.pending.is_empty()
        {
            return None;
        }
        state.active.clone()
    }

    async fn steer(&self, turn: &str, content: Vec<ContentBlock>) -> Result<()> {
        arco_agent_api::preparing_prompt();
        let content = mapping::without_file_hints(content);
        let input = mapping::input(content.clone())?;
        let _operation = self.operations.lock().await;
        arco_agent_api::claim_prompt(self)?;
        if self.steerable_turn().as_deref() != Some(turn) {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "The Codex turn changed or is waiting for input",
            ));
        }
        self.steer_turn(turn, content, input).await
    }

    async fn send(&self, content: Vec<ContentBlock>) -> Result<()> {
        arco_agent_api::preparing_prompt();
        let content = mapping::without_file_hints(content);
        let input = mapping::input(content.clone())?;
        let _operation = self.operations.lock().await;
        let active = {
            let state = self.state.lock().unwrap();
            check_open(&state)?;
            if state.recovery.uncertain() && state.active.is_some() {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Checking the current Codex turn. Wait for the result before steering.",
                ));
            }
            state.active.clone()
        };
        self.submit_turn(active, content, input).await
    }

    async fn interrupt(&self) -> Result<()> {
        let _operation = self.operations.lock().await;
        let active = {
            let mut state = self.state.lock().unwrap();
            check_open(&state)?;
            state.cancelling = state.active.is_some();
            if let Some(timing) = &mut state.output_timing {
                timing.valid = false;
            }
            state.usage.output_speed = None;
            self.emit(SessionEvent::Usage(state.usage.clone()));
            state.active.clone()
        };
        if let Some(turn) = active
            && let Err(error) = self
                .app
                .call(
                    "turn/interrupt",
                    json!({"threadId": self.id, "turnId": turn}),
                )
                .await
        {
            self.state.lock().unwrap().cancelling = false;
            return Err(error);
        }
        Ok(())
    }

    async fn set_option(&self, option_id: &str, value: &str) -> Result<Vec<ConfigOption>> {
        let _operation = self.operations.lock().await;
        let refresh_models = {
            let state = self.state.lock().unwrap();
            check_open(&state)?;
            option_id == "model"
                && state
                    .catalog
                    .validate(option_id, value, &state.selected)
                    .is_err()
        };
        let models = if refresh_models {
            Some(crate::catalog::pages(&self.app, "model/list", json!({})).await?)
        } else {
            None
        };
        let mut params = json!({"threadId": self.id});
        let (mut selected, revision, refreshed) = {
            let state = self.state.lock().unwrap();
            check_open(&state)?;
            let refreshed = models.map(|models| {
                let mut catalog = state.catalog.clone();
                catalog.replace_models(models, &self.app.manual_models);
                catalog
            });
            let catalog = refreshed.as_ref().unwrap_or(&state.catalog);
            catalog.validate(option_id, value, &state.selected)?;
            if option_id == "mode" {
                params["collaborationMode"] = catalog.collaboration(value, &state.selected)?;
            }
            (state.selected.clone(), state.settings_revision, refreshed)
        };
        match option_id {
            "mode" => {}
            "approvalPolicy" => params[option_id] = approval_value(value),
            "sandbox" => {
                selected.remove("permissions");
                params["sandboxPolicy"] = match value {
                    "read-only" => json!({"type": "readOnly", "networkAccess": false}),
                    "workspace-write" => json!({
                        "type": "workspaceWrite", "networkAccess": false, "writableRoots": [],
                        "excludeTmpdirEnvVar": false, "excludeSlashTmp": false,
                    }),
                    "danger-full-access" => json!({"type": "dangerFullAccess"}),
                    _ => return Err(bad_request("Unsupported Codex sandbox")),
                };
            }
            "permissions" => {
                selected.remove("sandbox");
                params[option_id] = json!(value);
            }
            _ => params[option_id] = json!(value),
        }
        self.app.call("thread/settings/update", params).await?;
        self.publish_options(selected, option_id, value, revision, refreshed)
    }

    async fn respond(&self, request_id: &str, resolution: RequestResolution) -> Result<()> {
        let _response = self.responses.lock().await;
        let (id, payload) = {
            let mut state = self.state.lock().unwrap();
            check_open(&state)?;
            let pending = state.pending.get_mut(request_id).ok_or_else(|| {
                AgentError::new(ErrorCode::NotFound, "Codex request is no longer pending")
            })?;
            let payload = pending.payload(&resolution)?;
            pending.responding = true;
            (pending.id.clone(), payload)
        };
        let reply = self.app.peer.respond(id, Ok(payload)).await;
        let mut state = self.state.lock().unwrap();
        if let Err(error) = reply {
            if let Some(pending) = state.pending.get_mut(request_id) {
                pending.responding = false;
            }
            return Err(transport_error(error));
        }
        if let Some(pending) = state.pending.remove(request_id) {
            self.emit(SessionEvent::Item(pending.resolved(resolution)));
            self.emit(SessionEvent::Status(status(&state, &Value::Null)));
        }
        Ok(())
    }

    async fn detach(&self) {
        let _operation = self.operations.lock().await;
        let _response = self.responses.lock().await;
        if self.state.lock().unwrap().closed {
            return;
        }
        let _ = self
            .app
            .call("thread/unsubscribe", json!({"threadId": self.id}))
            .await;
        let mut app = self.app.state.lock().unwrap();
        if app
            .threads
            .get(&self.id)
            .is_some_and(|live| std::ptr::eq(live.as_ptr(), self))
        {
            app.threads.remove(&self.id);
        }
        self.close(None);
    }

    fn wire_log(&self) -> Arc<WireLog> {
        self.log.clone()
    }

    fn child_launches(&self) -> Vec<(String, i64)> {
        self.app.peer.child_launches()
    }

    fn runtime_pid(&self) -> Option<u32> {
        Some(self.app.peer.runtime_pid())
    }

    fn exit_background_count(&self) -> Option<usize> {
        self.app.peer.exit_background_count()
    }

    fn background_processes(&self) -> usize {
        self.app.peer.background_processes()
    }
}

impl Live {
    fn publish_options(
        &self,
        mut selected: std::collections::BTreeMap<String, String>,
        option_id: &str,
        value: &str,
        revision: u64,
        refreshed: Option<Catalog>,
    ) -> Result<Vec<ConfigOption>> {
        let mut state = self.state.lock().unwrap();
        check_open(&state)?;
        if state.settings_revision != revision {
            // A notification about access can arrive before the model update's empty ACK.
            // Only an authoritative model notification supersedes the requested model.
            if option_id != "model" {
                return Ok(state.catalog.options(&state.selected));
            }
            if state.model_revision > revision {
                if state.selected.get("model").map(String::as_str) != Some(value) {
                    return Err(AgentError::new(
                        ErrorCode::Busy,
                        "Codex reported a different live model",
                    ));
                }
                if let Some(catalog) = refreshed {
                    state.catalog = catalog;
                    self.emit(SessionEvent::Options(
                        state.catalog.options(&state.selected),
                    ));
                }
                return Ok(state.catalog.options(&state.selected));
            }
            selected.clone_from(&state.selected);
        }
        selected.insert(option_id.into(), value.into());
        if let Some(catalog) = refreshed {
            state.catalog = catalog;
        }
        if option_id == "model" {
            let options = state.catalog.options(&selected);
            for dependent in ["effort", "serviceTier"] {
                let supported = options.iter().any(|option| {
                    option.id == dependent
                        && option
                            .choices
                            .iter()
                            .any(|choice| choice.value == option.current_value)
                });
                if !supported {
                    selected.remove(dependent);
                }
            }
        }
        let options = state.catalog.options(&selected);
        state.selected = selected;
        match option_id {
            "serviceTier" => state.inference.service_tier = Some(canonical_tier(value).into()),
            "effort" => state.inference.effort = Some(value.into()),
            "model" => {
                if state.inference.model.as_deref() != Some(value) {
                    state.inference.effort = None;
                    state.inference.service_tier = None;
                }
                state.inference.model = Some(value.into());
            }
            _ => {}
        }
        if option_id == "model" {
            self.emit(SessionEvent::Model(Some(value.into())));
        }
        self.emit(SessionEvent::Options(options.clone()));
        Ok(options)
    }
}

impl Live {
    async fn submit_turn(
        &self,
        active: Option<String>,
        content: Vec<arco_proto::ContentBlock>,
        input: Value,
    ) -> Result<()> {
        if let Some(turn) = active {
            if arco_agent_api::SINGLE_SUBMISSION.try_with(|_| ()).is_ok() {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Managed input requires a new Codex turn",
                ));
            }
            self.steer_turn(&turn, content, input).await
        } else {
            self.start_turn(content, input, json!({}), None, false)
                .await
        }
    }

    async fn steer_turn(&self, turn: &str, content: Vec<ContentBlock>, input: Value) -> Result<()> {
        let local_user = {
            let mut state = self.state.lock().unwrap();
            check_open(&state)?;
            Self::reserve_local_user(&mut state, content, Some(turn))?
        };
        let local_user_id = local_user.id.clone();
        let live = self.app.live(&self.id).map(|live| Arc::downgrade(&live));
        arco_agent_api::writing_prompt(Some(turn));
        if let Err(error) = self
            .app
            .call_ordered(
                "turn/steer",
                json!({
                    "threadId": self.id, "expectedTurnId": turn, "input": input,
                }),
                move |reply| {
                    if let (Ok(_), Some(live)) = (reply, live.and_then(|live| live.upgrade())) {
                        let state = live.state.lock().unwrap();
                        if !state.closed && state.pending_users.contains(&local_user.id) {
                            live.emit(SessionEvent::Item(local_user));
                        }
                    }
                },
            )
            .await
        {
            self.state
                .lock()
                .unwrap()
                .pending_users
                .retain(|id| *id != local_user_id);
            return Err(error);
        }
        Ok(())
    }
}
