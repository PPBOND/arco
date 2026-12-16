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
                    self.send_now(core, session, queued.content.clone(), false),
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

    pub(crate) async fn steer_queued(&self, queue_id: &str, _device: &str) -> Result<()> {
        let _operation = self.operations.lock().await;
        let core = self.core();
        let agent_id = self.state.lock().unwrap().summary.agent_id.clone();
        let steer = core
            .agent_info(&agent_id)
            .await?
            .capabilities
            .mid_turn_input;
        let (session, content) = {
            let mut state = self.state.lock().unwrap();
            if state.managed {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Managed prompts wait for a separate turn to preserve accounting",
                ));
            }
            let Some(entry) = state.queue.iter().find(|item| item.id == queue_id) else {
                return Ok(());
            };
            let Some(session) = state.session.as_ref().filter(|session| {
                steer
                    && state.active()
                    && session.can_send_during_turn(&entry.content, !state.pending.is_empty())
            }) else {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "The current turn cannot receive this message. It remains queued.",
                ));
            };
            let send = (session.clone(), entry.content.clone());
            state.steering_queue = Some(queue_id.to_owned());
            send
        };
        let _queued_steer = SteerQueueGuard(self);
        let seq = self.state.lock().unwrap().queue_ops.get(queue_id).copied();
        if let Some(seq) = seq {
            core.queued_transition(seq, Some(self.meter_snapshot(16, false)))
                .await?;
        }
        let result = self
            .send_now(&core, session, content, false)
            .await
            .map(|_| true);
        self.settle_steering(seq, core, result, queue_id).await
    }

    async fn settle_steering(
        &self,
        seq: Option<i64>,
        core: Arc<Core>,
        result: Result<bool>,
        queue_id: &str,
    ) -> Result<()> {
        if let Some(seq) = seq
            && core
                .settle_native(seq, &result, false, None, None, None)
                .await
                .is_err()
        {
            core.home.log("Steer receipt requires reconciliation");
        }
        if let Err(error) = result {
            let mut state = self.state.lock().unwrap();
            if state.managed && error.code == ErrorCode::DeliveryUnknown {
                state.queue_held = true;
                state.queue_stopped = false;
            }
            return Err(error);
        }
        self.state.lock().unwrap().remove_queued(&core, queue_id);
        Ok(())
    }
}
