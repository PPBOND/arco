use super::*;

impl Live {
    pub(crate) fn register(
        app: Arc<App>,
        id: String,
        sink: EventSink,
        catalog: Catalog,
        resuming: bool,
    ) -> Result<Arc<Self>> {
        let live = Arc::new(Self {
            app: Arc::clone(&app),
            id: id.clone(),
            stream: Stream::new(
                sink,
                State {
                    catalog,
                    resuming,
                    ..State::default()
                },
            ),
            operations: AsyncMutex::default(),
            responses: AsyncMutex::default(),
            log: app.peer.wire_log().session(&id),
        });
        {
            let mut state = app.state.lock().unwrap();
            if state.closed {
                return Err(unavailable("Codex app-server is closed"));
            }
            if state.side_threads.contains_key(&id)
                || state
                    .threads
                    .get(&id)
                    .and_then(std::sync::Weak::upgrade)
                    .is_some()
            {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Codex thread is already attached",
                ));
            }
            state.threads.insert(id, Arc::downgrade(&live));
            if !state.limits.is_empty() {
                live.limits(&mapping::rate_limits(&state.limits));
            }
        }
        let app = Arc::downgrade(&app);
        tokio::spawn(async move {
            if let Some(app) = app.upgrade() {
                let _ = app.refresh_limits().await;
            }
        });
        Ok(live)
    }

    /// Codex ends an idle thread before it loads it again with other tools, and reports that end
    /// before it answers the resume. It belongs to the session before.
    pub(crate) fn resuming(&self) -> bool {
        self.state.lock().unwrap().resuming
    }

    /// A session that closed meanwhile knows no settings. It fails here, so that the defaults of
    /// the catalogue never pass for those of the conversation.
    pub(crate) fn hydrate(
        &self,
        response: &Value,
        revision: u64,
        options: &BTreeMap<String, String>,
    ) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        state.resuming = false;
        check_open(&state)?;
        let thread = &response["thread"];
        state.child_policy = super::launch_policy(response, "sandbox");
        state.selected.clone_from(options);
        state.inference.observe(response, "reasoningEffort");
        let child = thread["parentThreadId"].is_string() && options.is_empty();
        if child {
            state.inference.observe(thread, "reasoningEffort");
        }
        if state.inference.model.is_none() {
            state.inference.model = options.get("model").cloned();
        }
        for (id, value) in [
            (
                "model",
                if child && thread["model"].is_string() {
                    &thread["model"]
                } else {
                    &response["model"]
                },
            ),
            (
                "effort",
                if child && thread["reasoningEffort"].is_string() {
                    &thread["reasoningEffort"]
                } else {
                    &response["reasoningEffort"]
                },
            ),
            ("serviceTier", &response["serviceTier"]),
            ("mode", &response["collaborationMode"]["mode"]),
        ] {
            if let Some(value) = value.as_str().filter(|_| !options.contains_key(id)) {
                state.selected.insert(id.into(), value.into());
            }
        }
        update_access(&mut state.selected, response, "sandbox");
        if state.revision == revision {
            let turns = response["initialTurnsPage"]["data"]
                .as_array()
                .map_or_else(|| array(&thread["turns"]), Vec::as_slice);
            state.active = turns
                .iter()
                .rev()
                .find(|turn| turn["status"] == "inProgress")
                .and_then(|turn| string(turn, "id"));
            if state.active.is_some() {
                state.recovery.progress(Instant::now());
            }
            self.emit(SessionEvent::Status(status(&state, &thread["status"])));
        }
        let source = &thread["source"];
        let title = if thread["parentThreadId"].is_string()
            || source["subagent"]["thread_spawn"].is_object()
            || source["subAgent"]["threadSpawn"].is_object()
        {
            // Resume can report a later follow-up as the preview. Only an explicit name supersedes the indexed task.
            mapping::worker_title(thread, &[])
                .filter(|name| Some(name.as_str()) != thread["preview"].as_str())
        } else {
            string(thread, "name").filter(|title| !title.is_empty())
        };
        if let Some(title) = title {
            self.emit(SessionEvent::Title(title));
        }
        self.emit(SessionEvent::Model(state.selected.get("model").cloned()));
        self.emit(SessionEvent::Options(state.options()));
        Ok(())
    }

    pub(crate) async fn start_turn(
        &self,
        content: Vec<ContentBlock>,
        input: Value,
        extra: Value,
        mode: Option<&str>,
        fresh_thread: bool,
    ) -> Result<()> {
        arco_agent_api::claim_prompt(self)?;
        let (collaboration, local_user) = {
            let mut state = self.state.lock().unwrap();
            check_open(&state)?;
            let collaboration = mode
                .map(|mode| state.catalog.collaboration(mode, &state.selected))
                .transpose()?;
            state.begin_output(Instant::now(), fresh_thread);
            self.emit(SessionEvent::Usage(state.usage.clone()));
            state.cancelling = false;
            let user = Self::reserve_local_user(&mut state, content, None)?;
            state.turn_inference = Some(state.inference.turn(&extra, collaboration.as_ref()));
            self.emit(
                if arco_agent_api::SUGGESTED_INPUT.try_with(|_| ()).is_ok() {
                    SessionEvent::SuggestedEcho(user.clone())
                } else {
                    SessionEvent::Item(user.clone())
                },
            );
            (collaboration, user)
        };
        let mut params = extra;
        params["threadId"] = json!(self.id);
        params["input"] = input;
        if let Some(collaboration) = collaboration {
            params["collaborationMode"] = collaboration;
        }
        let live = self.app.live(&self.id).map(|live| Arc::downgrade(&live));
        let local_user_id = local_user.id.clone();
        self.app.peer.begin_user_work();
        arco_agent_api::writing_prompt(None);
        let response = self
            .app
            .call_ordered("turn/start", params, move |reply| {
                Self::confirm_user_message(reply.as_ref().ok(), live, local_user);
            })
            .await;
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                self.record_turn();
                self.state
                    .lock()
                    .unwrap()
                    .pending_users
                    .retain(|id| *id != local_user_id);
                return Err(error);
            }
        };
        let confirmed_turn = string(&response["turn"], "id")
            .ok_or_else(|| unavailable("Codex returned a turn without an id"))?;
        arco_agent_api::writing_prompt(Some(&confirmed_turn));
        let _ = arco_agent_api::SUBMISSION_REPLY.try_with(|sink| {
            let _ = sink.send(arco_agent_api::SubmissionReply::Received);
        });
        Ok(())
    }

    fn confirm_user_message(
        reply: Option<&Value>,
        live: Option<std::sync::Weak<Live>>,
        mut local_user: ItemDraft,
    ) {
        if let (Some(reply), Some(live)) = (reply, live.and_then(|live| live.upgrade())) {
            let turn = &reply["turn"];
            let mut state = live.state.lock().unwrap();
            if let Some(id) = string(turn, "id") {
                if !state.closed
                    && let Some(at) = state
                        .pending_users
                        .iter()
                        .position(|id| *id == local_user.id)
                {
                    let local_id = state.pending_users.remove(at).unwrap();
                    local_user.turn_id = Some(id.clone());
                    if !state.closed_turns.contains(&id) {
                        state.pending_start = Some(PendingStart {
                            id: local_id,
                            turn: id.clone(),
                            text: plain_input(&local_user.kind).map(str::to_owned),
                        });
                    }
                    live.emit(SessionEvent::Item(local_user));
                }
                if !state.closed
                    && state.active.is_none()
                    && state.last_completed.as_deref() != Some(&id)
                    && turn["status"] == "inProgress"
                {
                    // Some servers acknowledge the turn before sending turn/started.
                    if let Some(timing) = &mut state.output_timing
                        && timing.id.is_none()
                    {
                        timing.id = Some(id.clone());
                    }
                    state.recovery.progress(Instant::now());
                    state.activate_child_policy(id);
                    live.emit(SessionEvent::Status(status(&state, &Value::Null)));
                }
            }
        }
    }

    fn record_turn(&self) {
        {
            let mut state = self.state.lock().unwrap();
            if let Some(timing) = &mut state.output_timing {
                timing.valid = false;
            }
            state.usage.output_speed = None;
            if state.active.is_none() {
                state.turn_inference = None;
            }
            self.emit(SessionEvent::Usage(state.usage.clone()));
        }
    }

    pub(super) fn reserve_local_user(
        state: &mut State,
        content: Vec<ContentBlock>,
        turn: Option<&str>,
    ) -> Result<ItemDraft> {
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce)
            .map_err(|error| AgentError::new(ErrorCode::Internal, error.to_string()))?;
        let id = format!("local-user:{:032x}", u128::from_le_bytes(nonce));
        let user = draft(&id, turn, ItemKind::user(content));
        state.pending_users.push_back(id);
        Ok(user)
    }
}

impl Stream {
    pub(crate) fn emit(&self, event: SessionEvent) {
        let outlet = self.outlet.lock().unwrap();
        outlet.flow.send(&outlet.sink, event);
    }

    pub(crate) fn limits(&self, limits: &[RateLimit]) {
        let mut state = self.state.lock().unwrap();
        if !state.closed && state.usage.rate_limits != limits {
            state.usage.rate_limits = limits.to_vec();
            self.emit(SessionEvent::Usage(state.usage.clone()));
        }
    }

    pub(crate) fn close(&self, error: Option<String>) {
        let mut state = self.state.lock().unwrap();
        if !state.closed {
            state.closed = true;
            state.pending_start = None;
            state.output_timing = None;
            state.usage.output_speed = None;
            self.emit(SessionEvent::Usage(state.usage.clone()));
            state.active = None;
            state.turn_inference = None;
            for (_, pending) in state.pending.drain() {
                self.emit(SessionEvent::Item(
                    pending.resolved(RequestResolution::Cancelled),
                ));
            }
            state.finish_streams(None, |item| self.emit(SessionEvent::Item(item)));
            self.emit(SessionEvent::Closed { error });
        }
    }
}

impl Live {
    pub(crate) async fn request(&self, id: Id, method: &str, params: &Value) -> bool {
        if method == "item/tool/call" && super::is_child_tool(params) {
            return self.request_child(id, params).await;
        }
        self.app.ask(&self.stream, id, method, params).await
    }
}

impl App {
    /// Puts a request before the user, unless there is only one answer to it.
    pub(crate) async fn ask(&self, stream: &Stream, id: Id, method: &str, params: &Value) -> bool {
        let Some(pending) = Pending::new(id, method, params) else {
            return false;
        };
        if let Some(response) = pending.automatic_response() {
            return self.peer.respond(pending.id, Ok(response)).await.is_ok();
        }
        stream.ask(pending, method, params)
    }
}

impl Stream {
    fn ask(&self, mut pending: Pending, method: &str, params: &Value) -> bool {
        let mut state = self.state.lock().unwrap();
        // A child waits for its answer even while nobody looks at it. Its status says so.
        if state.closed || !(state.led || self.heard()) {
            return false;
        }
        if method == "item/commandExecution/requestApproval"
            && params["command"].is_null()
            && let ItemKind::Request(request) = &mut pending.item.kind
        {
            let item = request
                .call_id
                .as_deref()
                .and_then(|id| state.items.get(id));
            if let Some(ItemDraft {
                kind: ItemKind::ToolCall(tool),
                ..
            }) = item
                && let Some(ToolContent::Terminal {
                    command: Some(command),
                    ..
                }) = tool.content.first()
            {
                request.detail = Some(match request.detail.take() {
                    Some(reason) => format!("{reason}\n\n{command}"),
                    None => command.clone(),
                });
            }
        }
        state.recovery.progress(Instant::now());
        self.emit(SessionEvent::Item(pending.item.clone()));
        state.pending.insert(interaction::key(&pending.id), pending);
        self.emit(SessionEvent::Status(ThreadStatus::AwaitingInput));
        true
    }
}
