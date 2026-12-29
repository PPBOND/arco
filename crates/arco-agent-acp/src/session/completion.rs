use super::*;

impl AcpSession {
    pub(super) fn complete_prompt(&self, turn_id: &str, reply: Reply) {
        self.complete_prompt_part(turn_id, None, reply);
    }

    pub(super) fn complete_prompt_part(
        &self,
        turn_id: &str,
        injection: Option<&str>,
        reply: Reply,
    ) {
        self.connection.observe_auth("session/prompt", &reply);
        let mut state = self.state.lock().unwrap();
        if state.turn.as_ref().is_none_or(|turn| turn.id != turn_id) {
            return;
        }
        if state.resolve_agy_input(injection, &reply) {
            return;
        }
        if self.connection.dialect == Dialect::Magpie
            && let Some(item_id) = injection
        {
            // A cancelled request alone says nothing about delivery. Only the harness can
            // confirm that a specific follow-up never reached the model.
            if matches!(&reply, Ok(v) if v["_meta"]["arco.dev/unread"] == true) {
                state.emit(SessionEvent::Unread {
                    item_id: item_id.to_owned(),
                });
            } else if let Err(Error::Remote(error)) = &reply
                && state.turn.as_ref().is_some_and(|turn| turn.pending > 1)
            {
                let id = state.id("notice");
                let notice = state.draft(
                    id,
                    ItemKind::Notice {
                        level: NoticeLevel::Error,
                        text: error.message.clone(),
                        detail: None,
                    },
                );
                state.upsert(notice);
            }
        }
        if matches!(&reply, Err(Error::Remote(error)) if error.code == -32000) {
            state.emit(SessionEvent::AuthRequired);
        }
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        turn.pending -= 1;
        if turn.pending > 0 {
            return;
        }
        let reason = match &reply {
            Ok(value) => match value["stopReason"].as_str() {
                Some("cancelled" | "canceled") => StopReason::Cancelled,
                Some("max_tokens" | "max_turn_requests") => StopReason::MaxTokens,
                Some("refusal") => StopReason::Refusal,
                Some("error") => StopReason::Error,
                _ => StopReason::EndTurn,
            },
            Err(Error::Remote(error)) if error.code == -32800 => StopReason::Cancelled,
            Err(_) => StopReason::Error,
        };
        if let Err(error) = &reply
            && reason == StopReason::Error
        {
            let id = state.id("notice");
            let draft = state.draft(
                id,
                ItemKind::Notice {
                    level: NoticeLevel::Error,
                    text: error.to_string(),
                    detail: None,
                },
            );
            state.upsert(draft);
        }
        let confirmed = reply
            .as_ref()
            .ok()
            .and_then(|value| value["stopReason"].as_str())
            .is_some_and(|reason| {
                matches!(
                    reason,
                    "end_turn" | "max_tokens" | "max_turn_requests" | "refusal"
                )
            });
        let end_item_id = Self::finish_prompt(&mut state, reason);
        if confirmed {
            state.emit(SessionEvent::TurnConfirmed { end_item_id });
        }
        drop(state);
        self.refresh_quota();
    }

    /// Reads the agent's quota again after a turn and reports it as this thread's usage.
    pub(super) fn refresh_quota(&self) {
        let Some((reader, spec)) = self.quota.clone() else {
            return;
        };
        let Some(session) = self.connection.session(&self.id) else {
            return;
        };
        let session = Arc::downgrade(&session);
        tokio::spawn(async move {
            let open = || {
                session
                    .upgrade()
                    .filter(|session| !session.state.lock().unwrap().closed)
            };
            if open().is_none() {
                return;
            }
            let Some((limits, _)) = reader.read(&spec, crate::QUOTA_MAX_AGE).await else {
                return;
            };
            let Some(session) = open() else {
                return;
            };
            let mut state = session.state.lock().unwrap();
            if state.usage.rate_limits != limits {
                state.usage.rate_limits = limits;
                let usage = state.usage.clone();
                state.emit(SessionEvent::Usage(usage));
            }
        });
    }

    pub(super) fn finish_prompt(state: &mut State, reason: StopReason) -> String {
        state.flush_user();
        state.end_message();
        state.clear_steering();
        if matches!(reason, StopReason::Error | StopReason::Cancelled) {
            state.clear_output_speed();
        }
        let turn = state.turn.as_ref().unwrap();
        let autonomous = turn.autonomous && reason == StopReason::EndTurn;
        let advances = turn.observed || reason == StopReason::EndTurn || turn.autonomous;
        let end_item_id = format!("{}:end", turn.id);
        let draft = state.draft(
            end_item_id.clone(),
            ItemKind::TurnEnd {
                stop_reason: reason,
                usage: turn.usage.clone(),
                duration_ms: u64::try_from(turn.since.elapsed().as_millis()).ok(),
            },
        );
        state.upsert(draft);
        if advances {
            state.last_end = Some(end_item_id.clone());
        }
        if autonomous {
            state.emit(SessionEvent::AutonomousEnd {
                end_item_id: end_item_id.clone(),
            });
        }
        state.turn = None;
        state.ended_messages.clear();
        state.status_after_input(reason == StopReason::Error);
        end_item_id
    }

    pub(super) async fn steer_kiro(
        self: &Arc<Self>,
        turn_id: String,
        message: String,
    ) -> Result<()> {
        let session = Arc::downgrade(self);
        let reply = self
            .connection
            .call_ordered(
                "_session/steer",
                json!({ "sessionId": self.id, "message": message }),
                move |reply| {
                    let Some(session) = session.upgrade() else {
                        return;
                    };
                    let mut state = session.state.lock().unwrap();
                    let queued_id = reply.as_ref().ok().and_then(steering_id);
                    let content = vec![ContentBlock::Text { text: message }];
                    let Some(turn) = state.turn.as_mut().filter(|turn| turn.id == turn_id) else {
                        if queued_id.is_some() && !state.closed {
                            state.undelivered_steering(content);
                        }
                        return;
                    };
                    let early = turn.steering.early.take().unwrap_or_default();
                    if let Some(id) = queued_id {
                        turn.steering.queued.insert(id.to_owned(), content);
                        if let Some(injected) = early.get(id) {
                            state.steering_receipt(id, *injected);
                        }
                    }
                },
            )
            .await
            .map_err(agent_error)?;
        if steering_id(&reply).is_none() {
            return Err(AgentError::new(
                ErrorCode::AgentUnavailable,
                "Kiro did not acknowledge steering input",
            ));
        }
        Ok(())
    }

    pub(super) async fn cancel_interactions(&self) {
        let ids = self
            .state
            .lock()
            .unwrap()
            .interactions
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for id in ids {
            let _ = self.respond(&id, RequestResolution::Cancelled).await;
        }
    }

    pub(super) async fn respond_pending(
        self: &Arc<Self>,
        id: &str,
        resolution: RequestResolution,
    ) -> Result<()> {
        let _response = self.responses.lock().await;
        let (wire_id, reply) = {
            let state = self.state.lock().unwrap();
            state.ensure_open()?;
            let pending = state
                .interactions
                .get(id)
                .ok_or_else(|| AgentError::new(ErrorCode::NotFound, "Unknown ACP interaction"))?;
            let ItemKind::Request(request) = &pending.draft.kind else {
                unreachable!()
            };
            (
                pending.wire_id.clone(),
                pending.protocol.reply(&request.body, &resolution)?,
            )
        };
        self.connection.respond(wire_id, Ok(reply)).await?;
        let schedule = {
            let mut state = self.state.lock().unwrap();
            state.resolve_interaction(id, resolution);
            if state.interactions.is_empty() {
                state.schedule_autonomous_settle(Some("tool_call_update"))
            } else {
                None
            }
        };
        if let Some((turn_id, generation, delay)) = schedule {
            Self::spawn_autonomous_settle(self, turn_id, generation, delay);
        }
        Ok(())
    }

    pub(super) async fn approve_pending_permissions(&self) {
        let Some(session) = self.connection.session(&self.id) else {
            return;
        };
        let pending: Vec<(String, String)> = {
            let state = session.state.lock().unwrap();
            state
                .interactions
                .iter()
                .filter_map(|(id, pending)| {
                    let ItemKind::Request(request) = &pending.draft.kind else {
                        return None;
                    };
                    let option_id = auto_approve_permission_option(request)?;
                    Some((id.clone(), option_id))
                })
                .collect()
        };
        for (id, option_id) in pending {
            let _ = session
                .respond_pending(&id, RequestResolution::Selected { option_id })
                .await;
        }
    }
}

impl State {
    pub(super) fn resolve_interaction(&mut self, id: &str, resolution: RequestResolution) {
        if let Some(mut pending) = self.interactions.remove(id) {
            if let ItemKind::Request(request) = &mut pending.draft.kind {
                request.resolution = Some(resolution);
            }
            self.upsert(pending.draft);
            self.status_after_input(false);
        }
    }
}
