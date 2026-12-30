use super::*;

impl AcpSession {
    pub fn update(self: &Arc<Self>, value: &Value) {
        let mut state = self.state.lock().unwrap();
        let update = value["sessionUpdate"].as_str();
        if state.closed || !Self::prepare_event(&mut state, update, value) {
            return;
        }
        self.apply_event(&mut state, update, value);
        self.arm_settle(&mut state, update);
    }

    fn prepare_event(state: &mut State, update: Option<&str>, value: &Value) -> bool {
        if let Some(turn) = state.turn.as_mut() {
            turn.observed = true;
        }
        if state.awaiting_first_prompt
            && state.turn.is_none()
            && state.replay.is_none()
            && matches!(update, Some("agent_message_chunk" | "agent_thought_chunk"))
        {
            return false;
        }
        if !state.awaiting_first_prompt
            && state.turn.is_none()
            && state.replay.is_none()
            && matches!(
                update,
                Some(
                    "agent_message_chunk"
                        | "agent_thought_chunk"
                        | "tool_call"
                        | "tool_call_update"
                        | "plan"
                )
            )
            && !(update == Some("tool_call_update") && state.is_late_terminal_tool_update(value))
        {
            state.start_autonomous_turn();
        }
        true
    }
    fn apply_event(&self, state: &mut State, update: Option<&str>, value: &Value) {
        match update {
            Some("user_message_chunk") => {
                state.message(Role::User, value, &self.connection.agent_id)
            }
            Some("agent_message_chunk") => {
                if state.replay.is_some()
                    && self.connection.dialect == Dialect::Magpie
                    && let Some(reason) = match value["_meta"]["arco.dev/stopReason"].as_str() {
                        Some("cancelled") => Some(StopReason::Cancelled),
                        Some("error") => Some(StopReason::Error),
                        _ => None,
                    }
                    && let Some(text) = string(&value["content"], "text")
                {
                    state.replay_interruption(text, reason);
                    return;
                }
                state.message(Role::Agent, value, &self.connection.agent_id)
            }
            Some("agent_thought_chunk") => {
                state.message(Role::Thought, value, &self.connection.agent_id)
            }
            Some("tool_call" | "tool_call_update") => {
                state.flush_user();
                state.tool(
                    value,
                    update == Some("tool_call"),
                    &self.connection.agent_id,
                );
            }
            Some("plan") => Self::update_plan(state, value),
            Some("available_commands_update") => state.set_commands(&value["availableCommands"]),
            Some("current_mode_update") => {
                if let Some(mode) = value["currentModeId"].as_str()
                    && state.config.set_mode(mode)
                {
                    state.sync_turbo();
                    state.emit_options();
                }
            }
            Some("config_option_update") => {
                if state.config.update(value) {
                    state.sync_turbo();
                    state.emit_options();
                }
            }
            Some("session_info_update") => self.session_info(state, value),
            Some("usage_update") => state.update_usage(value),
            _ => arco_agent_api::drift::report(
                &self.connection.agent_id,
                "ACP sessionUpdate",
                update,
            ),
        }
    }
    fn update_plan(state: &mut State, value: &Value) {
        state.flush_user();
        state.end_message();
        let entries = array(&value["entries"])
            .filter_map(|entry| {
                Some(PlanEntry {
                    content: string(entry, "content")?,
                    status: match entry["status"].as_str()? {
                        "pending" => PlanStatus::Pending,
                        "in_progress" => PlanStatus::InProgress,
                        "completed" => PlanStatus::Completed,
                        _ => return None,
                    },
                })
            })
            .collect();
        let id = match &state.turn {
            Some(turn) => format!("plan:{}", turn.id),
            None => format!("plan:{}:{}", state.instance, state.replay_turn),
        };
        let draft = state.draft(id, ItemKind::Plan { entries });
        state.upsert(draft);
    }
    fn session_info(&self, state: &mut State, value: &Value) {
        if self.magpie_history && state.replay.is_some() {
            let history = &value["_meta"]["arco.dev/history"];
            if let Some(turn) = string(history, "turnId") {
                state.end_message();
                state.native_replay_turn = Some(turn);
                // Tool IDs can be reused by a gateway in a later model response.
                state.tools.clear();
            } else if history["stopReason"] == "end_turn" && state.native_replay_turn.is_some() {
                state.replay_native_end(StopReason::EndTurn);
            }
        }
        state.permission_resolution(&value["_meta"]["arco.dev/permissionResolution"]);
        if self.kiro_steering {
            let update = &value["_meta"]["kiro"];
            match update["kind"].as_str() {
                Some("steering_injected") => {
                    if let Some(id) = update["messageId"].as_str() {
                        state.steering_receipt(id, true);
                    }
                }
                Some("steering_cleared") => {
                    for id in array(&update["messageIds"]).filter_map(Value::as_str) {
                        state.steering_receipt(id, false);
                    }
                }
                _ => {}
            }
        }
        if let Some(title) = string(value, "title") {
            state.emit(SessionEvent::Title(title.clone()));
            state.title = Some(title);
        }
    }

    pub fn interaction(
        self: &Arc<Self>,
        wire_id: Id,
        method: &str,
        params: &Value,
    ) -> std::result::Result<Option<Value>, RemoteError> {
        let mut state = self.state.lock().unwrap();
        if state.sink.is_none() || state.closed || state.detaching {
            return Ok(Some(cancelled(method)));
        }
        let id = state.id("request");
        let (protocol, request) =
            Interaction::parse(method, params, id.clone(), self.connection.dialect)?;
        if matches!(&request.body, arco_proto::RequestBody::Permission { options } if options.is_empty())
        {
            return Ok(Some(cancelled(method)));
        }
        if (state.turbo || state.asks_for_child_tool(params))
            && method == "session/request_permission"
            && let Some(option_id) = auto_approve_permission_option(&request)
            && let Ok(reply) =
                protocol.reply(&request.body, &RequestResolution::Selected { option_id })
        {
            return Ok(Some(reply));
        }
        if state.turn.is_none() && state.replay.is_none() {
            state.start_autonomous_turn();
        }
        if let Some(turn) = state.turn.as_mut().filter(|turn| turn.autonomous) {
            turn.reply_closed = false;
            turn.settle_gen += 1;
        }
        state.flush_user();
        state.end_message();
        let draft = state.draft(id.clone(), ItemKind::Request(request));
        state.upsert(draft.clone());
        if let Some(turn) = state.turn.as_mut() {
            turn.observed = true;
        }
        state.abandon_steer_receipt();
        state.interactions.insert(
            id,
            PendingInteraction {
                wire_id,
                protocol,
                draft,
            },
        );
        state.emit(SessionEvent::Status(ThreadStatus::AwaitingInput));
        Ok(None)
    }

    pub(super) fn arm_settle(self: &Arc<Self>, state: &mut State, update: Option<&str>) {
        let Some((generation, delay)) = state.schedule_autonomous_settle(update) else {
            return;
        };
        let deadline = (generation, tokio::time::Instant::now() + delay);
        let Some(mut deadlines) = state.turn.as_mut().unwrap().arm_timer(deadline) else {
            return;
        };
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                let (generation, at) = *deadlines.borrow_and_update();
                match tokio::time::timeout_at(at, deadlines.changed()).await {
                    Ok(Ok(())) => continue,
                    Ok(Err(_)) => return,
                    Err(_) => {}
                }
                let Some(session) = weak.upgrade() else {
                    return;
                };
                let mut state = session.state.lock().unwrap();
                // Check identity under the same lock that replaces the turn.
                match deadlines.has_changed() {
                    Err(_) => return,
                    Ok(true) => continue,
                    Ok(false) => {}
                }
                let idle = !state.closed && state.interactions.is_empty();
                let Some(turn) = state.turn.as_mut() else {
                    return;
                };
                turn.settle_timer = None;
                if idle
                    && turn.autonomous
                    && turn.pending == 0
                    && turn.settle_gen == generation
                    && turn.active_tools.is_empty()
                {
                    Self::finish_prompt(&mut state, StopReason::EndTurn);
                    drop(state);
                    session.refresh_quota();
                }
                return;
            }
        });
    }

    pub(super) fn has_turn(&self, turn_id: &str) -> bool {
        self.state
            .lock()
            .unwrap()
            .turn
            .as_ref()
            .is_some_and(|turn| turn.id == turn_id)
    }
}

impl State {
    pub(super) fn permission_resolution(&mut self, receipt: &Value) {
        let (Some(request_id), Some(approved)) =
            (receipt["requestId"].as_str(), receipt["approved"].as_bool())
        else {
            return;
        };
        let pending = self.interactions.iter().find_map(|(id, pending)| {
            if !matches!(&pending.wire_id, Id::String(wire) if wire == request_id)
                || !matches!(&pending.protocol, Interaction::Permission(_))
            {
                return None;
            }
            let ItemKind::Request(request) = &pending.draft.kind else {
                return None;
            };
            let resolution = if approved {
                // This records an agent decision, without granting future calls or sending a reply.
                let RequestBody::Permission { options } = &request.body else {
                    return None;
                };
                RequestResolution::Selected {
                    option_id: options
                        .iter()
                        .find(|option| option.kind == PermissionOptionKind::AllowOnce)?
                        .id
                        .clone(),
                }
            } else {
                RequestResolution::Cancelled
            };
            Some((id.clone(), resolution))
        });
        if let Some((id, resolution)) = pending {
            self.resolve_interaction(&id, resolution);
        }
    }
}
