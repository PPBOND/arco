use super::*;

impl AcpSession {
    /// Whether the agent was told to stop the running turn. What comes now waits for the end.
    fn is_stopping(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.turn.as_ref().is_some_and(|turn| turn.stopping)
    }
}

impl AcpSession {
    async fn magpie_side_question(&self, question: &str) -> Result<String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let key = NEXT.fetch_add(1, Ordering::Relaxed).to_string();
        let params = json!({"sessionId":self.id,"requestId":key,"question":question});
        let mut cancel = SideCancel {
            connection: self.connection.clone(),
            params: Some(json!({"sessionId":self.id,"requestId":key})),
        };
        let reply = self
            .connection
            .call("_magpie/session/sideQuestion", params)
            .await
            .map_err(agent_error)?;
        cancel.params = None;
        string(&reply, "answer")
            .ok_or_else(|| AgentError::new(ErrorCode::Internal, "Magpie returned no side answer"))
    }
}

struct SideCancel {
    connection: Arc<Connection>,
    params: Option<Value>,
}

impl Drop for SideCancel {
    fn drop(&mut self) {
        if let Some(params) = self.params.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let connection = self.connection.clone();
            runtime.spawn(async move {
                let _ = connection
                    .notify("_magpie/session/cancelSideQuestion", params)
                    .await;
            });
        }
    }
}

#[async_trait]
impl Session for AcpSession {
    fn native_id(&self) -> &str {
        &self.id
    }

    fn initial_options(&self) -> Option<AgentOptions> {
        self.initial_options.get().cloned()
    }

    fn current_options(&self) -> Option<Vec<ConfigOption>> {
        Some(self.options().options)
    }

    fn can_send_during_turn(&self, content: &[ContentBlock], awaiting_input: bool) -> bool {
        if awaiting_input || self.is_stopping() {
            false
        } else if self.kiro_steering {
            matches!(content, [ContentBlock::Text { .. }])
        } else if self.connection.dialect.steers_by_turn() {
            self.steerable_turn().is_some()
        } else {
            self.steering
        }
    }

    fn steerable_turn(&self) -> Option<String> {
        if !self.steering && !self.kiro_steering {
            return None;
        }
        let state = self.state.lock().unwrap();
        let turn = if state.antigravity {
            state.eligible_agy_turn()
        } else {
            state.turn.as_ref().filter(|turn| {
                !state.closed
                    && !state.detaching
                    && state.interactions.is_empty()
                    && turn.takes_input()
                    && turn.pending > 0
            })
        };
        turn.map(|t| t.id.clone())
    }

    /// `agy` answers the prompt before with its next step, and only that says that it has this one.
    fn confirms_at_once(&self) -> bool {
        !self.connection.dialect.steers_by_turn()
    }

    async fn steer(&self, turn: &str, content: Vec<ContentBlock>) -> Result<()> {
        if self.connection.dialect.steers_by_turn() {
            self.steer_agy(turn, content).await
        } else if self.steering || self.kiro_steering {
            self.send_input(content, Some(turn)).await
        } else {
            Err(AgentError::new(
                ErrorCode::Busy,
                "This agent does not support mid-turn input",
            ))
        }
    }

    async fn send(&self, content: Vec<ContentBlock>) -> Result<()> {
        if self.connection.dialect.steers_by_turn()
            && arco_agent_api::SINGLE_SUBMISSION.try_with(|_| ()).is_err()
            && let Some(turn) = self.steerable_turn()
        {
            return self.steer_agy(&turn, content).await;
        }
        self.send_input(content, None).await
    }

    async fn release_steer_on_stop(&self) {
        if self.connection.dialect.steers_by_turn() {
            loop {
                self.steer_pending.notified().await;
                self.state.lock().unwrap().abandon_steer_receipt();
            }
        }
    }

    async fn interrupt(&self) -> Result<()> {
        let _outbound = self.outbound.lock().await;
        let (turn_id, autonomous) = {
            let mut state = self.state.lock().unwrap();
            state.ensure_open()?;
            if let Some(turn) = &mut state.turn {
                turn.stopping = true;
            }
            (
                state.turn.as_ref().map(|turn| turn.id.clone()),
                state
                    .turn
                    .as_ref()
                    .is_some_and(|turn| turn.autonomous && turn.pending == 0),
            )
        };
        let told = self
            .connection
            .notify("session/cancel", json!({ "sessionId": self.id }))
            .await;
        if told.is_err()
            && let Some(turn) = &mut self.state.lock().unwrap().turn
        {
            turn.stopping = false;
        }
        told?;
        if autonomous {
            if let Some(ref expected) = turn_id {
                let mut state = self.state.lock().unwrap();
                if state.turn.as_ref().is_some_and(|turn| {
                    turn.id == *expected && turn.autonomous && turn.pending == 0
                }) {
                    Self::finish_prompt(&mut state, StopReason::Cancelled);
                }
            }
        } else if let (Some(turn_id), Some(session)) = (turn_id, self.connection.session(&self.id))
        {
            let session = Arc::downgrade(&session);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(30)).await;
                if let Some(session) = session.upgrade() {
                    let mut state = session.state.lock().unwrap();
                    if state.turn.as_ref().is_some_and(|turn| turn.id == turn_id) {
                        Self::finish_prompt(&mut state, StopReason::Cancelled);
                    }
                }
            });
        }
        self.cancel_interactions().await;
        Ok(())
    }

    async fn set_option(&self, id: &str, value: &str) -> Result<Vec<ConfigOption>> {
        let _outbound = self.outbound.lock().await;
        match self.option_action(id, value)? {
            OptionAction::LocalTurbo(enabled) => {
                {
                    let mut state = self.state.lock().unwrap();
                    state.ensure_open()?;
                    state.turbo = enabled;
                    state.emit_options();
                }
                if enabled {
                    self.approve_pending_permissions().await;
                }
            }
            OptionAction::Send {
                method,
                params,
                wire_value,
                next_turbo,
            } => {
                self.send_option(id, method, params, wire_value, next_turbo)
                    .await?;
            }
        }
        Ok(self.options().options)
    }

    async fn rewind_files(
        &self,
        user_message_id: &str,
        dry_run: bool,
    ) -> Result<arco_proto::rpc::RewindFilesResult> {
        if !self.magpie_history {
            return Err(AgentError::new(
                ErrorCode::BadRequest,
                "The agent does not support file rewind",
            ));
        }
        let _outbound = self.outbound.lock().await;
        let reply = self
            .connection
            .call(
                "_magpie/session/rewindFiles",
                json!({
                    "sessionId": self.id, "userMessageId":user_message_id, "dryRun":dry_run
                }),
            )
            .await
            .map_err(agent_error)?;
        serde_json::from_value(reply)
            .map_err(|error| AgentError::new(ErrorCode::Internal, error.to_string()))
    }

    async fn side_question(&self, question: &str) -> Result<String> {
        if !self.side_question {
            return Err(AgentError::new(
                ErrorCode::BadRequest,
                "The agent does not support side questions",
            ));
        }
        self.magpie_side_question(question).await
    }

    async fn respond(&self, id: &str, resolution: RequestResolution) -> Result<()> {
        let session = self
            .connection
            .session(&self.id)
            .ok_or_else(|| agent_error(Error::Closed))?;
        let id = id.to_owned();
        tokio::spawn(async move { session.respond_pending(&id, resolution).await })
            .await
            .map_err(|error| AgentError::new(ErrorCode::Internal, error.to_string()))?
    }

    async fn detach(&self) {
        let _lifecycle = self.connection.lifecycle.lock().await;
        let _outbound = self.outbound.lock().await;
        {
            let mut state = self.state.lock().unwrap();
            if state.closed {
                return;
            }
            state.detaching = true;
        }
        self.cancel_interactions().await;
        if self.can_close {
            let _ = self
                .connection
                .call("session/close", json!({ "sessionId": self.id }))
                .await;
        } else if self.state.lock().unwrap().turn.is_some() {
            let _ = self
                .connection
                .notify("session/cancel", json!({ "sessionId": self.id }))
                .await;
        }
        self.connection.unregister(&self.id);
        self.closed(None);
    }

    fn wire_log(&self) -> Arc<WireLog> {
        self.log.clone()
    }

    fn child_launches(&self) -> Vec<(String, i64)> {
        self.connection.child_launches()
    }

    fn runtime_pid(&self) -> Option<u32> {
        Some(self.connection.runtime_pid())
    }

    fn exit_background_count(&self) -> Option<usize> {
        self.connection.exit_background_count()
    }

    fn background_processes(&self) -> usize {
        self.connection.background_processes()
    }
}

enum OptionAction {
    LocalTurbo(bool),
    Send {
        method: &'static str,
        params: Value,
        wire_value: String,
        next_turbo: Option<bool>,
    },
}
impl AcpSession {
    fn option_action(&self, id: &str, value: &str) -> Result<OptionAction> {
        let state = self.state.lock().unwrap();
        state.ensure_open()?;
        let synthetic_turbo_mode = state.antigravity
            && state.config.mode_option_id() == Some(id)
            && !state
                .config
                .has_native_mode_value(mapping::ANTIGRAVITY_TURBO);
        let turbo = synthetic_turbo_mode && value == mapping::ANTIGRAVITY_TURBO;
        let requested = if turbo {
            mapping::ANTIGRAVITY_DEFAULT_MODE
        } else {
            value
        };
        if turbo && !state.config.has_native_mode_value(requested) {
            return Err(AgentError::new(
                ErrorCode::BadRequest,
                "Unknown ACP session option",
            ));
        }
        if synthetic_turbo_mode
            && (turbo || state.turbo)
            && state.config.native_mode_value() == Some(requested)
        {
            return Ok(OptionAction::LocalTurbo(turbo));
        }
        let (method, mut params) = state.config.request(id, requested)?;
        params["sessionId"] = json!(self.id);
        Ok(OptionAction::Send {
            method,
            params,
            wire_value: requested.to_owned(),
            next_turbo: synthetic_turbo_mode.then_some(turbo),
        })
    }
    async fn send_option(
        &self,
        id: &str,
        method: &'static str,
        params: Value,
        wire_value: String,
        next_turbo: Option<bool>,
    ) -> Result<()> {
        let session = Arc::downgrade(
            &self
                .connection
                .session(&self.id)
                .ok_or_else(|| agent_error(Error::Closed))?,
        );
        let id = id.to_owned();
        let reply = self
            .connection
            .call_ordered(method, params, move |reply| {
                if let (Ok(result), Some(session)) = (reply, session.upgrade()) {
                    let mut state = session.state.lock().unwrap();
                    let updated =
                        state.config.update(result) || state.config.set_current(&id, &wire_value);
                    if let Some(turbo) = next_turbo {
                        state.turbo = turbo;
                    }
                    state.sync_turbo();
                    if updated || next_turbo.is_some() {
                        state.emit_options();
                    }
                }
            })
            .await;
        self.connection.observe_auth(method, &reply);
        reply.map_err(agent_error)?;
        if next_turbo == Some(true) {
            self.approve_pending_permissions().await;
        }
        Ok(())
    }
}

impl AcpSession {
    async fn send_input(&self, content: Vec<ContentBlock>, expected: Option<&str>) -> Result<()> {
        arco_agent_api::preparing_prompt();
        let prompt = mapping::prompt(&content, &self.cwd, self.image)?;
        let _outbound = self.outbound.lock().await;
        if self.connection.dialect == Dialect::Goose
            && self.state.lock().unwrap().config.needs_anthropic_effort()
        {
            self.connection.prepare_goose_anthropic().await;
        }
        let requires_auth = self.connection.auth_state() == arco_proto::AuthState::Required;
        if requires_auth && !self.connection.recover_auth(None).await? {
            return Err(AgentError::new(
                ErrorCode::AuthRequired,
                "Sign in to the agent first",
            ));
        }
        let session = self
            .connection
            .session(&self.id)
            .ok_or_else(|| agent_error(Error::Closed))?;
        arco_agent_api::claim_prompt(self)?;
        let (turn_id, steering, follow_up, history) = {
            let mut state = self.state.lock().unwrap();
            state.ensure_open()?;
            if arco_agent_api::SUGGESTED_INPUT
                .try_with(|input| !state.accepts_suggestion(&input.source_end))
                .unwrap_or(false)
            {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "The question is no longer current",
                ));
            }
            let session_running = if let Some(turn) = expected {
                if !state.interactions.is_empty()
                    || state
                        .turn
                        .as_ref()
                        .is_none_or(|active| active.id != turn || !active.takes_input())
                {
                    return Err(AgentError::new(
                        ErrorCode::Busy,
                        "The ACP turn changed or needs an answer",
                    ));
                }
                true
            } else {
                Self::record_prompt(&mut state)
            };
            if expected.is_none()
                && session_running
                && arco_agent_api::SINGLE_SUBMISSION.try_with(|_| ()).is_ok()
            {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Managed input requires a new ACP turn",
                ));
            }
            if let Some(turn) = state.turn.as_mut().filter(|_| self.kiro_steering) {
                let [ContentBlock::Text { text }] = content.as_slice() else {
                    return Err(AgentError::new(
                        ErrorCode::Busy,
                        "Kiro steering requires text",
                    ));
                };
                if turn.steering.queued.len() >= 32 {
                    return Err(AgentError::new(
                        ErrorCode::Busy,
                        "Kiro steering queue is full",
                    ));
                }
                turn.steering.early = Some(HashMap::new());
                (turn.id.clone(), Some(text.clone()), None, None)
            } else {
                if session_running && (!self.steering || state.antigravity) {
                    return Err(AgentError::new(
                        ErrorCode::Busy,
                        "An ACP turn is already running",
                    ));
                }
                Self::queue_user_turn(&mut state, content);
                let turn = state.turn.as_ref().unwrap();
                // Later output can replace the echo ID before this specific prompt replies.
                let follow_up = if session_running && self.connection.dialect == Dialect::Magpie {
                    turn.user_item_id.clone()
                } else {
                    None
                };
                let history = if self.magpie_history {
                    turn.user_item_id
                        .as_ref()
                        .map(|user| json!({"arco.dev/history":{"turnId":turn.id,"userId":user}}))
                } else {
                    None
                };
                (turn.id.clone(), None, follow_up, history)
            }
        };
        if let Some(message) = steering {
            arco_agent_api::writing_prompt(Some(&turn_id));
            return session.steer_kiro(turn_id, message).await;
        }
        let mut params = json!({ "sessionId": self.id, "prompt": prompt });
        if let Some(history) = history {
            params["_meta"] = history;
        }
        session
            .submit_prompt(
                params,
                turn_id,
                follow_up,
                arco_agent_api::SINGLE_SUBMISSION.try_with(|_| ()).is_err(),
            )
            .await
    }

    fn queue_user_turn(state: &mut State, content: Vec<ContentBlock>) {
        state.flush_user();
        state.end_message();
        state.clear_output_speed();
        if let Some(turn) = state.turn.as_mut() {
            turn.pending += 1;
            turn.user = Some(content);
            turn.user_item_id = None;
        } else {
            state.turn = Some(Turn {
                id: state.id("turn"),
                since: Instant::now(),
                pending: 1,
                observed: false,
                autonomous: false,
                stopping: false,
                reply_closed: false,
                settle_gen: 0,
                settle_timer: None,
                active_tools: HashSet::new(),
                user: Some(content),
                user_item_id: None,
                usage: None,
                steering: Steering::default(),
            });
        }
        state.flush_user();
        if arco_agent_api::SUGGESTED_INPUT.try_with(|_| ()).is_err() {
            state.status_after_input(false);
        }
    }

    fn record_prompt(state: &mut State) -> bool {
        state.awaiting_first_prompt = false;
        if state.interactions.is_empty()
            && state.turn.as_ref().is_some_and(|turn| {
                turn.autonomous && turn.pending == 0 && turn.active_tools.is_empty()
            })
        {
            Self::finish_prompt(state, StopReason::EndTurn);
        }

        state.turn.is_some()
    }
}

pub(super) fn steering_id(reply: &Value) -> Option<&str> {
    (reply["queued"].as_bool() == Some(true))
        .then(|| reply["messageId"].as_str())
        .flatten()
}
