use super::*;

impl State {
    pub(super) fn abandon_steer_receipt(&mut self) {
        if let Some(input) = self
            .turn
            .as_mut()
            .and_then(|turn| turn.steering.agy.as_mut())
        {
            input.accepted.take();
        }
    }

    pub(super) fn eligible_agy_turn(&self) -> Option<&Turn> {
        self.turn.as_ref().filter(|turn| {
            self.antigravity
                && !self.closed
                && !self.detaching
                && self.interactions.is_empty()
                && turn.takes_input()
                && turn.pending == 1
                && turn.steering.agy.is_none()
        })
    }

    /// agy accepts a follow-up by completing the preceding prompt. Only the last
    /// prompt in the chain completes the logical turn. A refusal leaves the old prompt live.
    pub(super) fn resolve_agy_input(&mut self, injection: Option<&str>, reply: &Reply) -> bool {
        let Some(turn) = &mut self.turn else {
            return false;
        };
        let Some(input) = turn.steering.agy.take() else {
            return false;
        };
        let latest = injection == Some(input.id.as_str());
        if !latest && !matches!(reply, Ok(value) if value["stopReason"] == "end_turn") {
            // An error or cancellation of the preceding prompt cannot confirm delivery.
            return false;
        }
        if latest && let Err(error) = reply {
            let error = match error {
                Error::Remote(e)
                    if e.message.to_ascii_lowercase().contains(
                        "the running prompt is waiting for a permission or question answer",
                    ) =>
                {
                    AgentError::new(
                        ErrorCode::Busy,
                        "Answer the current permission or question before steering",
                    )
                }
                Error::Remote(e) if matches!(e.code, -32602..=-32600) => {
                    AgentError::new(ErrorCode::BadRequest, e.message.clone())
                }
                _ => unconfirmed(),
            };
            if let Some(accepted) = input.accepted {
                let _ = accepted.send(Err(error));
            }
            return true;
        }
        if latest
            && matches!(reply, Ok(value) if matches!(value["stopReason"].as_str(), Some("cancelled" | "canceled" | "error")))
        {
            return false;
        }
        turn.user = Some(input.content);
        turn.user_item_id = None;
        self.end_message();
        self.flush_user();
        if let Some(accepted) = input.accepted {
            let _ = accepted.send(Ok(()));
        }
        !latest
    }
}

fn unconfirmed() -> AgentError {
    AgentError::new(
        ErrorCode::DeliveryUnknown,
        "Antigravity did not confirm the follow-up. Check the conversation before resending.",
    )
}

impl AcpSession {
    pub(super) async fn steer_agy(&self, expected: &str, content: Vec<ContentBlock>) -> Result<()> {
        arco_agent_api::preparing_prompt();
        let prompt = mapping::prompt(&content, &self.cwd, self.image)?;
        let outbound = self.outbound.lock().await;
        let session = self
            .connection
            .session(&self.id)
            .ok_or_else(|| agent_error(Error::Closed))?;
        arco_agent_api::claim_prompt(self)?;
        let (accepted, receipt) = tokio::sync::oneshot::channel();
        let id = {
            let mut state = self.state.lock().unwrap();
            if !self.steering
                || state
                    .eligible_agy_turn()
                    .is_none_or(|turn| turn.id != expected)
            {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "The active Antigravity turn changed or needs an answer",
                ));
            }
            let id = state.id("steer");
            state.turn.as_mut().unwrap().steering.agy = Some(AgyInput {
                id: id.clone(),
                content,
                accepted: Some(accepted),
            });
            id
        };
        let session = Arc::downgrade(&session);
        let turn = expected.to_owned();
        self.connection.begin_user_work();
        arco_agent_api::writing_prompt(Some(expected));
        self.connection
            .submit(
                "session/prompt",
                json!({"sessionId":self.id,"prompt":prompt}),
                move |reply| {
                    if let Some(session) = session.upgrade() {
                        session.complete_prompt_part(&turn, Some(&id), reply);
                    }
                },
            )
            .await
            .map_err(|_| unconfirmed())?;
        drop(outbound);
        self.steer_pending.notify_one();
        receipt.await.map_err(|_| unconfirmed())?
    }
}
