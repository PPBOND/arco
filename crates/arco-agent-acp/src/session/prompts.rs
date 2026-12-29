use super::*;

impl AcpSession {
    pub fn new(
        connection: Arc<Connection>,
        id: String,
        cwd: PathBuf,
        capabilities: &crate::Capabilities,
        sink: Option<EventSink>,
        capture_replay: bool,
    ) -> Arc<Self> {
        let log = if capture_replay {
            Arc::new(WireLog::default())
        } else {
            connection.log().session(&id)
        };
        let dialect = connection.dialect;
        Arc::new(Self {
            connection,
            id,
            cwd,
            image: capabilities.image,
            steering: capabilities.steering,
            kiro_steering: capabilities.kiro_steering,
            magpie_history: capabilities.magpie_history,
            side_question: capabilities.side_question,
            can_close: capabilities.close,
            quota: capabilities.quota.clone(),
            outbound: AsyncMutex::new(()),
            steer_pending: tokio::sync::Notify::new(),
            responses: AsyncMutex::new(()),
            initial_options: OnceLock::new(),
            tools: ToolServer::offered().map(|server| server.token),
            log,
            state: Mutex::new(State {
                sink,
                replay: capture_replay.then(Replay::default),
                antigravity: dialect == Dialect::Antigravity,
                goose: dialect == Dialect::Goose,
                child_tools: capabilities
                    .tool_servers
                    .then(|| ToolServer::offered().is_some()),
                instance: if capture_replay { 0 } else { live_instance() },
                ..State::default()
            }),
        })
    }

    pub fn initialize(&self, value: &Value) {
        let mut state = self.state.lock().unwrap();
        if state.config.update(value) {
            state.sync_turbo();
            state.emit_options();
        }
        if value["availableCommands"].is_array() {
            state.set_commands(&value["availableCommands"]);
        }
    }

    pub fn options(&self) -> AgentOptions {
        let state = self.state.lock().unwrap();
        AgentOptions {
            options: state.options(),
            commands: state.commands.clone(),
        }
    }

    pub fn set_permission_preset(&self, permission_preset: Option<ConfigOption>) {
        self.state.lock().unwrap().permission_preset = permission_preset;
    }

    pub fn set_awaiting_first_prompt(&self, awaiting: bool) {
        self.state.lock().unwrap().awaiting_first_prompt = awaiting;
    }

    pub fn capture_initial_options(&self) {
        self.initial_options.get_or_init(|| {
            let mut options = self.options();
            if let Some(preset) = options
                .options
                .iter_mut()
                .find(|option| option.id == crate::KIRO_PERMISSIONS)
            {
                preset.current_value = crate::KIRO_DEFAULT_PERMISSIONS.into();
            }
            options
        });
    }

    pub(super) async fn submit_prompt(
        self: &Arc<Self>,
        params: Value,
        turn_id: String,
        follow_up: Option<String>,
        retry: bool,
    ) -> Result<()> {
        let session = Arc::downgrade(self);
        arco_agent_api::writing_prompt(Some(&turn_id));
        let sink = arco_agent_api::SUBMISSION_REPLY.try_with(Clone::clone).ok();
        let suggestion = arco_agent_api::SUGGESTED_INPUT
            .try_with(|input| {
                input
                    .deferred
                    .store(true, std::sync::atomic::Ordering::Release);
                input.request_id.clone()
            })
            .ok();
        let retry_params = retry.then(|| params.clone());
        self.connection.begin_user_work();
        self.connection
            .submit("session/prompt", params, move |reply| {
                let Some(session) = session.upgrade() else {
                    return;
                };
                if sink.is_some() || suggestion.is_some() {
                    let observed = {
                        let state = session.state.lock().unwrap();
                        state
                            .turn
                            .as_ref()
                            .filter(|turn| turn.id == turn_id && !state.closed)
                            .map(|turn| turn.observed)
                    };
                    let code = match &reply {
                        Ok(_) => Ok(()),
                        Err(Error::Remote(e)) => Err(Some(e.code)),
                        Err(_) => Err(None),
                    };
                    let outcome = classify_submission(code, observed);
                    if let Some(sink) = sink {
                        let _ = sink.send(outcome);
                    }
                    if let Some(request_id) = suggestion {
                        session
                            .state
                            .lock()
                            .unwrap()
                            .emit(SessionEvent::SuggestionReceipt {
                                request_id,
                                reply: outcome,
                            });
                    }
                }
                if let (Some(params), Err(Error::Remote(error))) = (retry_params, &reply)
                    && error.code == -32000
                {
                    session.connection.observe_auth("session/prompt", &reply);
                    tokio::spawn(async move {
                        if session.has_turn(&turn_id)
                            && matches!(session.connection.recover_auth(None).await, Ok(true))
                            && session.has_turn(&turn_id)
                            && session
                                .submit_prompt_once(params, turn_id.clone())
                                .await
                                .is_ok()
                        {
                            return;
                        }
                        session.complete_prompt(&turn_id, reply);
                    });
                    return;
                }
                session.complete_prompt_part(&turn_id, follow_up.as_deref(), reply);
            })
            .await
    }

    pub(super) async fn submit_prompt_once(
        self: &Arc<Self>,
        params: Value,
        turn_id: String,
    ) -> Result<()> {
        let session = Arc::downgrade(self);
        self.connection
            .submit("session/prompt", params, move |reply| {
                if let Some(session) = session.upgrade() {
                    session.complete_prompt(&turn_id, reply);
                }
            })
            .await
    }

    pub fn activate(&self, value: &Value, sink: EventSink) {
        self.initialize(value);
        let mut state = self.state.lock().unwrap();
        state.end_message();
        state.ended_messages.clear();
        if state.closed {
            return;
        }
        state.sink = Some(sink);
        state.emit_options();
        if let Some(title) = &state.title {
            state.emit(SessionEvent::Title(title.clone()));
        }
        state.emit(SessionEvent::Commands(state.commands.clone()));
    }

    pub fn take_replay(&self) -> Transcript {
        let mut state = self.state.lock().unwrap();
        state.end_message();
        state
            .replay
            .take()
            .map(|mut replay| {
                replay.transcript.items = replay_turns(replay.transcript.items);
                replay.transcript
            })
            .unwrap_or_default()
    }

    pub fn closed(&self, error: Option<String>) {
        let mut state = self.state.lock().unwrap();
        if !state.closed {
            state.flush_user();
            state.end_message();
            state.interactions.clear();
            state.clear_steering();
            if state.turn.take().is_some() {
                state.clear_output_speed();
            }
            state.closed = true;
            state.emit(SessionEvent::Closed { error });
            state.sink = None;
        }
    }
}
