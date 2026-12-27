use super::*;
use arco_agent_api::jsonrpc;
use std::sync::atomic::{AtomicBool, Ordering};

/// How Codex refuses a request that does not fit what it is doing.
const INVALID_REQUEST: i64 = -32600;

#[async_trait]
impl Session for Live {
    fn event_consumer(&self) -> Option<arco_agent_api::EventConsumer> {
        Some(self.flow().consumer())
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
        let thread = self.child_thread(native_id).await?;
        let mut app = self.app.state.lock().unwrap();
        if let Some(owner) = app.threads.get(&self.id).and_then(std::sync::Weak::upgrade)
            && std::ptr::eq(owner.as_ref(), self)
        {
            app.track_child(native_id, &owner);
        }
        // Codex can have answered before it set the child to work, and reported that since.
        let status = crate::runtime::reported_status(&thread["status"])
            .filter(|status| *status != ThreadStatus::Idle || !app.child_works(native_id));
        Some(arco_agent_api::ChildThreadState {
            input: Some(crate::runtime::child_input(&thread)),
            status,
            model: string(&thread, "model"),
            effort: crate::runtime::reported_effort(&thread, "reasoningEffort"),
            task: crate::runtime::task_name(crate::runtime::agent_path(&thread)),
        })
    }

    async fn child_record(&self, native_id: &str) -> Option<arco_agent_api::SessionRecord> {
        mapping::record(&self.child_thread(native_id).await?)
    }

    fn follow_child(&self, native_id: &str, sink: EventSink) -> Option<Arc<EventFlow>> {
        let app = self.app.state.lock().unwrap();
        Some(app.led_child(native_id, self)?.follow(sink))
    }

    /// Codex takes no turns from outside for a child that its parent sets to work. It has a
    /// mailbox though, which the child reads before its next step.
    async fn message_child(&self, native_id: &str, content: Vec<ContentBlock>) -> Result<String> {
        arco_agent_api::preparing_prompt();
        let text = mapping::words(content)?;
        let thread = self.child_thread(native_id).await.ok_or_else(not_a_child)?;
        // The message comes from above in the tree. Codex knows no other sender than an agent.
        let path = crate::runtime::agent_path(&thread).ok_or_else(not_a_child)?;
        let (sender, _) = path.rsplit_once('/').ok_or_else(not_a_child)?;
        let id = message_id()?;
        arco_agent_api::claim_prompt(self)?;
        self.app
            .call(
                "thread/inject_items",
                json!({"threadId": native_id, "items": [{
                    "type": "agent_message", "id": id, "author": sender, "recipient": path,
                    "content": [{"type": "input_text", "text": text}],
                }]}),
            )
            .await?;
        Ok(id)
    }

    async fn interrupt_child(&self, native_id: &str) -> Result<()> {
        self.child_thread(native_id).await.ok_or_else(not_a_child)?;
        // Without a turn Codex stops whatever runs, so a turn that ends now is no error.
        self.app
            .call(
                "turn/interrupt",
                json!({"threadId": native_id, "turnId": ""}),
            )
            .await?;
        Ok(())
    }

    fn child_turn_id(&self, native_id: &str) -> Option<String> {
        let child = self.app.state.lock().unwrap().led_child(native_id, self)?;
        let state = child.state.lock().unwrap();
        state
            .active
            .clone()
            .filter(|turn| !state.closed && !turn.is_empty())
    }

    async fn interrupt_child_turn(&self, native_id: &str, turn: &str) -> Result<()> {
        self.child_thread(native_id).await.ok_or_else(not_a_child)?;
        // Ownership was checked asynchronously. The child stream can have moved on meanwhile.
        if self.child_turn_id(native_id).as_deref() != Some(turn) {
            return Err(bad_request("Stale turn"));
        }
        self.app
            .call(
                "turn/interrupt",
                json!({"threadId": native_id, "turnId": turn}),
            )
            .await?;
        Ok(())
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
        Some(self.state.lock().unwrap().options())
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

    /// Codex drops the reply that it is writing and begins it anew. While a tool runs, it takes the
    /// message up after that.
    fn joins_between_steps(&self) -> bool {
        self.state.lock().unwrap().runs_tool()
    }

    async fn steer(&self, turn: &str, content: Vec<ContentBlock>) -> Result<()> {
        arco_agent_api::preparing_prompt();
        // Only the wire input drops file hints. Unread refers to the local echo by ID.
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
        let refreshed = {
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
            refreshed
        };
        match option_id {
            "mode" => {}
            "approvalPolicy" => params[option_id] = approval_value(value),
            "sandbox" => {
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
            _ => params[option_id] = json!(value),
        }
        // Codex acknowledges a change before it reports it. So a report ahead of the reply is about
        // an earlier change, and one after it replaces this one. That needs the order on the wire.
        let live = self.app.live(&self.id).map(|live| Arc::downgrade(&live));
        let change = (option_id.to_owned(), value.to_owned());
        self.app
            .call_ordered("thread/settings/update", params, move |reply| {
                if let (Ok(_), Some(live)) = (reply, live.and_then(|live| live.upgrade())) {
                    live.publish_option(&change.0, &change.1, refreshed);
                }
            })
            .await?;
        let state = self.state.lock().unwrap();
        check_open(&state)?;
        Ok(state.options())
    }

    async fn respond(&self, request_id: &str, resolution: RequestResolution) -> Result<()> {
        self.answer(&self.stream, request_id, resolution).await
    }

    async fn respond_child(
        &self,
        native_id: &str,
        request_id: &str,
        resolution: RequestResolution,
    ) -> Result<()> {
        let child = self.app.state.lock().unwrap().led_child(native_id, self);
        let child = child.ok_or_else(not_a_child)?;
        self.answer(&child, request_id, resolution).await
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
        let asked = {
            let mut app = self.app.state.lock().unwrap();
            if app
                .threads
                .get(&self.id)
                .is_some_and(|live| std::ptr::eq(live.as_ptr(), self))
            {
                app.threads.remove(&self.id);
            }
            app.close_children(self)
        };
        self.close(None);
        // Codex goes on with the children, and nobody is left to ask.
        for pending in asked {
            self.app.refuse(pending.id).await;
        }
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
    async fn answer(
        &self,
        stream: &Stream,
        request_id: &str,
        resolution: RequestResolution,
    ) -> Result<()> {
        let _response = self.responses.lock().await;
        let (id, payload) = {
            let mut state = stream.state.lock().unwrap();
            check_open(&state)?;
            let pending = state.pending.get_mut(request_id).ok_or_else(|| {
                AgentError::new(ErrorCode::NotFound, "Codex request is no longer pending")
            })?;
            let payload = pending.payload(&resolution)?;
            pending.responding = true;
            (pending.id.clone(), payload)
        };
        let reply = self.app.peer.respond(id, Ok(payload)).await;
        let mut state = stream.state.lock().unwrap();
        if let Err(error) = reply {
            if let Some(pending) = state.pending.get_mut(request_id) {
                pending.responding = false;
            }
            return Err(transport_error(error));
        }
        if let Some(pending) = state.pending.remove(request_id) {
            stream.emit(SessionEvent::Item(pending.resolved(resolution)));
            stream.emit(SessionEvent::Status(status(&state, &Value::Null)));
        }
        Ok(())
    }
}

fn not_a_child() -> AgentError {
    AgentError::new(
        ErrorCode::NotResumable,
        "Codex no longer runs this child here",
    )
}

/// An id in the form that Codex gives such messages itself.
fn message_id() -> Result<String> {
    let mut random = [0_u8; 16];
    getrandom::fill(&mut random).map_err(|error| unavailable(error.to_string()))?;
    random[6] = random[6] & 0x0f | 0x40;
    random[8] = random[8] & 0x3f | 0x80;
    let hex: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let (a, b, c) = (&hex[..8], &hex[8..12], &hex[12..16]);
    Ok(format!("amsg_{a}-{b}-{c}-{}-{}", &hex[16..20], &hex[20..]))
}

impl Live {
    /// A child that runs under this conversation, also one that another child started.
    async fn child_thread(&self, native_id: &str) -> Option<Value> {
        let params = json!({"threadId": native_id, "includeTurns": false});
        let mut response = self.app.call("thread/read", params).await.ok()?;
        let thread = response["thread"].take();
        let ours = |key: &str| thread[key] == self.id;
        (thread["id"] == native_id && native_id != self.id)
            .then_some(())
            .filter(|()| ours("parentThreadId") || ours("sessionId"))?;
        Some(thread)
    }

    /// Takes over a change that Codex acknowledged.
    fn publish_option(&self, option_id: &str, value: &str, refreshed: Option<Catalog>) {
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return;
        }
        let mut selected = state.selected.clone();
        match option_id {
            "sandbox" => selected.remove("permissions"),
            "permissions" => selected.remove("sandbox"),
            _ => None,
        };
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
        self.emit(SessionEvent::Options(state.options()));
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
            let content = mapping::without_file_hints(content);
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
        let refused = Arc::new(AtomicBool::new(false));
        let (over, refuses) = (turn.to_owned(), refused.clone());
        arco_agent_api::writing_prompt(Some(turn));
        if let Err(error) = self
            .app
            .call_ordered(
                "turn/steer",
                json!({
                    "threadId": self.id, "expectedTurnId": turn, "input": input,
                }),
                move |reply| {
                    if matches!(reply, Err(jsonrpc::Error::Remote(e)) if e.code == INVALID_REQUEST)
                    {
                        refuses.store(true, Ordering::Release);
                    }
                    if let (Ok(_), Some(live)) = (reply, live.and_then(|live| live.upgrade())) {
                        let mut state = live.state.lock().unwrap();
                        if !state.closed && state.pending_users.contains(&local_user.id) {
                            state.steered.push(local_user.id.clone());
                            live.emit(SessionEvent::Item(local_user));
                            if state.last_completed.as_ref() == Some(&over) {
                                live.drop_steered(&mut state);
                            }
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
            if refused.load(Ordering::Acquire) {
                // The turn is over, or it takes no input, as while it only compacts.
                return Err(AgentError::new(ErrorCode::Busy, error.message));
            }
            return Err(error);
        }
        Ok(())
    }
}
