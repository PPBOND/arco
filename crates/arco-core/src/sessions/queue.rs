use super::{
    AgentError, Arc, Core, ErrorCode, Result, SteerQueueGuard, Thread, Timeline, take_ready_reply,
};

impl Timeline {
    pub(super) fn ready_to_send(&self) -> bool {
        self.session.is_some() && !self.queue.is_empty() && !self.queue_held && !self.active()
    }
}

impl Thread {
    pub(super) fn ready_to_send(&self) -> bool {
        self.state.lock().unwrap().ready_to_send()
    }

    pub(super) async fn send_queued(&self) {
        let _operation = self.operations.lock().await;
        if let Some(core) = self.core.upgrade() {
            self.drain_queue(&core).await;
        }
    }

    /// Sends the next queued message. The agent may have received a message whose delivery is
    /// unknown, so it leaves the queue and is never sent twice; after any other failure it goes
    /// back to the front and the queue is held until the user sends again.
    pub(super) async fn drain_queue(&self, core: &Arc<Core>) {
        let (session, queued, seq) = {
            let mut state = self.state.lock().unwrap();
            if state.active() || state.queue_held {
                return;
            }
            let Some(session) = state.session.clone() else {
                return;
            };
            if session.has_active_turn() {
                return;
            }
            let Some(queued) = state.queue.pop_front() else {
                return;
            };
            state.emit_queue(core);
            let seq = state.queue_ops.get(&queued.id).copied();
            (session, queued, seq)
        };
        let trace = Arc::new(arco_agent_api::SubmissionTrace::default());
        if let Some(seq) = seq {
            if let Ok(Some(target)) = core
                .queued_transition(seq, Some(self.meter_snapshot(16, false)))
                .await
            {
                let _ = trace.target.set(target);
            } else {
                let _ = core.hold_queue(vec![seq], "admission").await;
                let mut state = self.state.lock().unwrap();
                state.queue.push_front(queued);
                state.queue_held = true;
                state.emit_queue(core);
                return;
            }
        }
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let result = arco_agent_api::SUBMISSION_TRACE
            .scope(
                trace.clone(),
                arco_agent_api::SUBMISSION_REPLY.scope(
                    tx,
                    self.send_next_turn(core, session, queued.content.clone()),
                ),
            )
            .await
            .map(|_| true);
        if let Some(seq) = seq {
            self.record_queued_delivery(core, seq, &result, &trace, rx)
                .await;
        }
        self.finish_delivery(core, queued, result);
    }

    fn finish_delivery(&self, core: &Core, queued: super::QueuedMessage, result: Result<bool>) {
        let Err(error) = result else {
            let mut state = self.state.lock().unwrap();
            state.queue_ops.remove(&queued.id);
            state.queue_owners.remove(&queued.id);
            return;
        };
        let mut state = self.state.lock().unwrap();
        if error.code != ErrorCode::DeliveryUnknown {
            state.queue.push_front(queued);
            state.emit_queue(core);
        } else {
            state.queue_ops.remove(&queued.id);
            state.queue_owners.remove(&queued.id);
        }
        state.queue_held = !state.queue.is_empty();
        state.wake_route_if_ready();
    }

    async fn record_queued_delivery(
        &self,
        core: &Arc<Core>,
        seq: i64,
        result: &Result<bool>,
        trace: &arco_agent_api::SubmissionTrace,
        rx: tokio::sync::mpsc::UnboundedReceiver<arco_agent_api::SubmissionReply>,
    ) {
        let mut reply = Some(rx);
        if result
            .as_ref()
            .is_err_and(|e| e.code != ErrorCode::DeliveryUnknown)
        {
            if core.hold_queue(vec![seq], "failed").await.is_err() {
                core.home.log("Failed entry requires recovery");
            }
        } else if core
            .settle_native(seq, result, false, trace.turn.get().cloned(), None, {
                let id = self.state.lock().unwrap().summary.id.clone();
                take_ready_reply(&mut reply, &id)
            })
            .await
            .is_err()
        {
            core.home.log("Queue receipt requires reconciliation");
        }
        if let Some(rx) = reply {
            core.track_submission(rx, Some(seq), None);
        }
    }

    pub(crate) async fn cancel_queued(
        &self,
        queue_id: &str,
        device: &str,
        discard: bool,
    ) -> Result<bool> {
        // Native edit and cancel must be able to see steering_queue while
        // the send holds operations. Test and remove under one state lock.
        {
            let mut state = self.state.lock().unwrap();
            if !state.managed && !state.queue_ops.contains_key(queue_id) {
                return self.remove_queue_entry(&mut state, queue_id, device, discard);
            }
        }
        let _operation = self.operations.lock().await;
        let (seq, removed) = {
            let mut state = self.state.lock().unwrap();
            let seq = state.queue_ops.get(queue_id).copied();
            (
                seq,
                self.remove_queue_entry(&mut state, queue_id, device, discard)?,
            )
        };
        if removed && let Some(seq) = seq {
            self.core().queued_transition(seq, None).await?;
        }
        Ok(removed)
    }

    fn remove_queue_entry(
        &self,
        state: &mut Timeline,
        queue_id: &str,
        device: &str,
        discard: bool,
    ) -> Result<bool> {
        if state.managed
            && device != "local"
            && !(discard && state.queue_stopped)
            && state
                .queue_owners
                .get(queue_id)
                .is_some_and(|owner| owner != device)
        {
            return Err(AgentError::new(
                ErrorCode::Unauthorized,
                "This queue entry belongs to another device",
            ));
        }
        if state.steering_queue.as_deref() == Some(queue_id) {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "This message is being sent.",
            ));
        }
        Ok(state.remove_queued(&self.core(), queue_id))
    }

    /// Interrupt only after an explicit choice. The ordinary end event drains
    /// the selected entry through the same admission and receipt checks as any queued turn.
    pub(crate) async fn stop_and_send_queued(
        &self,
        queue_id: &str,
        device: &str,
        guard: Option<&arco_proto::rpc::RelayInterruptParams>,
    ) -> Result<()> {
        let _gate = self
            .route_gate
            .try_read()
            .map_err(|_| crate::conversation::busy())?;
        let _operation = self.operations.lock().await;
        let core = self.core();
        let (session, turn) = {
            let mut state = self.state.lock().unwrap();
            if !state.queue.iter().any(|q| q.id == queue_id) {
                return Ok(());
            }
            if device != "local"
                && state
                    .queue_owners
                    .get(queue_id)
                    .is_none_or(|owner| owner != device)
            {
                return Err(AgentError::new(
                    ErrorCode::Unauthorized,
                    "This queue entry belongs to another device",
                ));
            }
            if let Some(guard) = guard {
                state.relay.check_turn(guard)?;
            }
            if !state.active() || state.queue_held || state.blocking_input() {
                return Err(crate::conversation::busy());
            }
            let session = state
                .session
                .clone()
                .ok_or_else(crate::conversation::busy)?;
            let turn = state
                .relay
                .turn
                .clone()
                .ok_or_else(crate::conversation::busy)?;
            state.steering_queue = Some(queue_id.to_owned());
            (session, turn)
        };
        let _guard = SteerQueueGuard(self);
        let thread = self.state.lock().unwrap().summary.id.clone();
        core.check_thread_visible(&thread)?;
        session.interrupt().await?;
        let mut state = self.state.lock().unwrap();
        if state.relay.turn.as_ref() == Some(&turn) {
            state.relay.turn = None;
        }
        if let Some(index) = state.queue.iter().position(|q| q.id == queue_id)
            && index > 0
            && let Some(entry) = state.queue.remove(index)
        {
            state.queue.push_front(entry);
            state.emit_queue(&core);
        }
        Ok(())
    }

    pub(crate) async fn steer_queued(&self, queue_id: &str, device: &str) -> Result<()> {
        let _gate = self
            .route_gate
            .try_read()
            .map_err(|_| crate::conversation::busy())?;
        let _operation = self.operations.lock().await;
        let core = self.core();
        let summary = self.state.lock().unwrap().summary.clone();
        core.check_thread_visible(&summary.id)?;
        let steer = core
            .agent_info(&summary.agent_id)
            .await?
            .capabilities
            .mid_turn_input;
        let (session, content, managed, codex_turn) = {
            let mut state = self.state.lock().unwrap();
            let Some(entry) = state.queue.iter().find(|item| item.id == queue_id) else {
                return Ok(());
            };
            if state.managed
                && device != "local"
                && state
                    .queue_owners
                    .get(queue_id)
                    .is_none_or(|owner| owner != device)
            {
                return Err(AgentError::new(
                    ErrorCode::Unauthorized,
                    "This queue entry belongs to another device",
                ));
            }
            let Some(session) = state.session.as_ref().filter(|session| {
                steer
                    && state.summary.resumable
                    && state.active()
                    && !state.queue_held
                    && session.can_send_during_turn(&entry.content, state.blocking_input())
            }) else {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "The current turn cannot receive this message. It remains queued.",
                ));
            };
            let managed = if state.managed {
                let seq = *state
                    .queue_ops
                    .get(queue_id)
                    .ok_or_else(crate::conversation::busy)?;
                let turn = session
                    .steerable_turn()
                    .ok_or_else(crate::conversation::busy)?;
                Some((seq, turn))
            } else {
                None
            };
            let codex_turn = if managed.is_none() && crate::history::is_codex(&summary.agent_id) {
                Some(
                    session
                        .steerable_turn()
                        .ok_or_else(crate::conversation::busy)?,
                )
            } else {
                None
            };
            let send = (session.clone(), entry.content.clone(), managed, codex_turn);
            state.steering_queue = Some(queue_id.to_owned());
            send
        };
        let _queued_steer = SteerQueueGuard(self);
        let result = if let Some((seq, turn)) = managed {
            let expected = core
                .queued_transition(seq, Some(self.meter_snapshot(16, false)))
                .await?
                .ok_or_else(crate::conversation::busy)?;
            self.steer_once(seq, expected, session, turn, content, true)
                .await
        } else if let Some(turn) = codex_turn {
            self.steer_current(&core, &summary.agent_id, session, turn, content)
                .await
        } else {
            self.send_now(&core, session, content, false).await
        };
        let unknown = result
            .as_ref()
            .is_err_and(|e| e.code == ErrorCode::DeliveryUnknown);
        if result.is_ok() || unknown {
            let mut state = self.state.lock().unwrap();
            state.remove_queued(&core, queue_id);
            if unknown && state.managed {
                state.queue_held = !state.queue.is_empty();
                state.wake_route_if_ready();
            }
        }
        result
    }
}
