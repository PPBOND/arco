use super::{AgentError, Arc, ErrorCode, NoticeLevel, Ordering, Result, Thread, bad_request};

impl Thread {
    pub(crate) fn cancel_takeover(&self) -> bool {
        let mut phase = self.reservation.load(Ordering::Acquire);
        while matches!(phase, 1..=3) {
            match self
                .reservation
                .compare_exchange(phase, 5, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => {
                    phase = 5;
                    break;
                }
                Err(seen) => phase = seen,
            }
        }
        self.cancel_route.send_modify(|n| *n = n.wrapping_add(1));
        phase == 5
    }

    pub(crate) fn recent_confirmation(&self, first: u64) -> Option<String> {
        let state = self.state.lock().unwrap();
        state
            .items
            .iter()
            .rev()
            .take(8)
            .find(|i| i.ordinal >= first && state.confirmed_turn_ends.contains(&i.id))
            .map(|i| i.id.clone())
    }

    pub(crate) fn notify_settle_failure(&self) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        let mut state = self.state.lock().unwrap();
        let notice=state.notice_with_level(NoticeLevel::Warning,"The provider received this message but its local receipt needs review. Check Usage on the desktop before sending again.".into());
        state.emit(&core, notice);
    }

    pub(crate) fn notify_budget_warning(&self) {
        let core = self.core();
        let mut state = self.state.lock().unwrap();
        let notice = state.notice_with_level(
            NoticeLevel::Warning,
            "Conversation or model token warning threshold reached".into(),
        );
        state.emit(&core, notice);
    }
    pub(crate) fn notify_rejection(&self) {
        let core = self.core();
        let mut state = self.state.lock().unwrap();
        let notice = state.notice(
            "Provider rejected the prompt. Open Usage on the desktop to review the draft and choose a member."
                .into(),
        );
        state.emit(&core, notice);
    }

    pub(crate) fn reset_management(&self) {
        let mut state = self.state.lock().unwrap();
        state.managed = false;
        state.queue_ops.clear();
        state.queue_stopped = false;
    }

    pub(crate) fn queue_blocked(&self) -> bool {
        self.state.lock().unwrap().queue_held
    }

    /// What the user has to do about a blocked queue before another agent can take over.
    pub(crate) fn how_to_unblock(&self) -> &'static str {
        if self.state.lock().unwrap().queue_rests {
            "Send or cancel your queued messages before you switch"
        } else {
            "Discard your held messages or continue on the desktop"
        }
    }

    pub(crate) async fn resume_takeover(&self) -> Result<()> {
        let _operation = self.operations.lock().await;
        if self.reservation.load(Ordering::Acquire) != 2 {
            return Err(crate::conversation::busy());
        }
        let core = self.core();
        let seqs = {
            let state = self.state.lock().unwrap();
            state
                .queue
                .iter()
                .map(|q| {
                    state.queue_ops.get(&q.id).copied().ok_or_else(|| {
                        bad_request("Return older native entries to drafts before switching")
                    })
                })
                .collect::<Result<Vec<_>>>()?
        };
        if !seqs.is_empty() {
            core.hold_queue(seqs, "returned").await?;
            self.state.lock().unwrap().clear_queue(&core);
        }
        self.reservation
            .compare_exchange(2, 1, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| crate::conversation::busy())?;
        self.wake_route_waiter();
        Ok(())
    }

    pub(crate) async fn resume_stopped(self: &Arc<Self>) -> Result<()> {
        let _operation = self.operations.lock().await;
        if self.reservation.load(Ordering::Acquire) != 0 {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Resume or cancel the takeover first",
            ));
        }
        {
            let state = self.state.lock().unwrap();
            if !state.queue_held || state.queue.is_empty() {
                return Err(bad_request("No held queue"));
            }
        }
        self.attach(None).await?;
        {
            let mut state = self.state.lock().unwrap();
            state.queue_stopped = false;
            state.queue_rests = false;
            state.queue_held = false;
            // The user goes on here, as if they had written.
            state.guidance.stopped = false;
            state.inbox.attended();
        }
        self.save_family();
        let sent = self.drain_queue(&self.core()).await;
        self.check_inbox();
        // That message has left the queue, so the queue alone would look as if it had arrived.
        if let Some(error) = sent.err().filter(|e| e.code == ErrorCode::DeliveryUnknown) {
            return Err(error);
        }
        if self.queue_blocked() {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Queue remains held. Check budget and delivery status.",
            ));
        }
        Ok(())
    }

    pub(crate) fn claim_route(&self) -> bool {
        let Ok(_operation) = self.operations.try_lock() else {
            return false;
        };
        self.claim_route_locked()
    }

    pub(crate) fn claim_route_locked(&self) -> bool {
        self.route_ready()
            && self
                .reservation
                .compare_exchange(1, 3, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }

    pub(crate) fn route_waiter(&self) -> Arc<tokio::sync::Notify> {
        let mut state = self.state.lock().unwrap();
        let signal = state.route_waiter.upgrade().unwrap_or_default();
        state.route_waiter = Arc::downgrade(&signal);
        signal
    }

    pub(crate) fn wake_route_waiter(&self) {
        if let Some(signal) = self.state.lock().unwrap().route_waiter.upgrade() {
            signal.notify_one();
        }
    }

    pub(crate) fn route_ready(&self) -> bool {
        let state = self.state.lock().unwrap();
        !state.has_work()
    }
}
