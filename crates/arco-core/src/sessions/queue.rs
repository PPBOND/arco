use super::{
    AgentError, Arc, Core, ErrorCode, HashMap, ItemDraft, ItemKind, NoticeLevel, QueuedMessage,
    Result, SteerQueueGuard, Thread, Timeline, take_ready_reply,
};
use crate::{transcript::user_text, workflows::Lang};
use std::sync::{
    Weak,
    atomic::{AtomicBool, Ordering},
};

/// What the user says while a turn runs. The agent can accept it and never read it, because the turn
/// is over before that.
#[derive(Default)]
pub(super) struct Guidance {
    /// The user stopped the last turn and has not written since.
    pub stopped: bool,
    /// The queued message that they wrote after that. It goes before all others.
    pub since_stop: Option<String>,
    /// A stop can win while the driver is waiting for the thread operation lock.
    pub(super) workflow: Weak<AtomicBool>,
    /// Where the messages stood that came back, by their IDs in the queue.
    pub(super) returned: HashMap<String, usize>,
}

impl Guidance {
    pub(super) fn workflow_cancelled(&self) -> bool {
        self.workflow
            .upgrade()
            .is_some_and(|stop| stop.load(Ordering::Acquire))
    }

    /// The items are gone.
    pub fn forget_items(&mut self) {
        self.returned.clear();
    }
}

/// How much of a message a notice about it quotes.
const NAMED: usize = 200;

impl Timeline {
    pub(super) fn ready_to_send(&self) -> bool {
        self.session.is_some() && !self.queue.is_empty() && !self.queue_held && !self.active()
    }

    /// Closing the session drops what the user queued. Only what rests since a stop outlives it, so
    /// the user decides about the rest before that.
    pub(super) fn check_detach(&self) -> Result<()> {
        let managed = !self.queue_ops.is_empty() || self.managed && !self.queue.is_empty();
        if managed {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Resolve queued messages before detaching the managed session",
            ));
        }
        if self.session.is_some() && !self.queue.is_empty() && !self.queue_rests {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Send or remove the queued messages before releasing the agent process",
            ));
        }
        Ok(())
    }

    /// A workflow, budget or takeover requires an explicit resume, even for late returns.
    pub(super) fn hold_stopped_queue(&mut self, core: &Core) {
        self.guidance.workflow = Weak::new();
        self.queue_stopped = true;
        self.queue_rests = false;
        if self.queue.is_empty() || std::mem::replace(&mut self.queue_held, true) {
            return;
        }
        self.wake_route_if_ready();
        let notice = self.notice_with_level(
            NoticeLevel::Warning,
            "Stopped. Resume or discard held messages before sending again.".into(),
        );
        self.emit(core, notice);
    }

    /// Keeps what the user queued when the conversation is stopped. Nothing of it goes out by
    /// itself then. It follows their next message, which can say something else than they had
    /// planned before.
    pub(super) fn rest_queue(&mut self, core: &Core) {
        if self.queue_stopped {
            self.hold_stopped_queue(core);
            return;
        }
        if self.queue.is_empty() {
            return;
        }
        self.queue_rests = true;
        if std::mem::replace(&mut self.queue_held, true) {
            return;
        }
        self.wake_route_if_ready();
        let text = match core.interface_language() {
            Lang::Zh => "已停止，排队的消息会在你的下一条消息之后发出。",
            Lang::En => "Stopped. Your queued messages go out after the next one that you send.",
        };
        let notice = self.notice_with_level(NoticeLevel::Info, text.into());
        self.emit(core, notice);
    }

    /// The user goes on, and what rested follows. Returns whether that can go out at once, because
    /// nothing runs any more that it has to wait for.
    pub(super) fn wake_queue(&mut self) -> bool {
        self.guidance.stopped = false;
        if !std::mem::take(&mut self.queue_rests) {
            return false;
        }
        self.queue_held = false;
        self.ready_to_send()
    }

    /// Puts a message of the user back that the agent had accepted and never read, because its turn
    /// was over before that. It waits before what they had queued, but after what they wrote since
    /// they stopped the turn. The timeline says so in its place.
    pub(super) fn return_unread(&mut self, core: &Core, item: &str) {
        let Some(&at) = self.by_id.get(item) else {
            return;
        };
        let shown = &self.items[at];
        let ItemKind::UserMessage {
            content,
            from: None,
        } = &shown.kind
        else {
            return;
        };
        let text = user_text(content);
        let mut line: String = text.trim().chars().take(NAMED).collect();
        if text.trim().chars().nth(NAMED).is_some() {
            line.push('…');
        }
        let lang = core.interface_language();
        let say = |rest: &str| match (lang, line.is_empty()) {
            (Lang::Zh, true) => format!("这一轮结束前，智能体没有读到这条消息，{rest}。"),
            (Lang::Zh, false) => {
                format!("这一轮结束前，智能体没有读到这条消息，{rest}：{line}")
            }
            (Lang::En, true) => {
                format!("The agent did not read this message before its turn ended. {rest}.")
            }
            (Lang::En, false) => {
                format!("The agent did not read this message before its turn ended. {rest}: {line}")
            }
        };
        if self.managed {
            // Every message of a conversation with a budget has a receipt, and this one is used up.
            let text = say(match lang {
                Lang::Zh => "需要的话请重新发送",
                Lang::En => "Send it again if you still need it",
            });
            let notice = self.notice_with_level(NoticeLevel::Warning, text);
            self.emit(core, notice);
            return;
        }
        let text = say(match lang {
            Lang::Zh => "已放回队列",
            Lang::En => "It is back in the queue",
        });
        // The local echo still has the original blocks until the agent reads this item.
        let content = Arc::new(content.clone());
        let notice = ItemDraft {
            id: item.to_owned(),
            ts: shown.ts,
            turn_id: shown.turn_id.clone(),
            kind: ItemKind::Notice {
                level: NoticeLevel::Warning,
                text,
                detail: None,
            },
        };
        let event = self.item(notice);
        self.emit(core, event);
        self.queue_seq += 1;
        let id = format!("q:{}", self.queue_seq);
        let queue = &self.queue;
        let returned = &mut self.guidance.returned;
        let first = queue.front().map(|entry| &entry.id);
        let since = usize::from(first.is_some() && first == self.guidance.since_stop.as_ref());
        let earlier = |entry: &&QueuedMessage| {
            let stood = returned.get(&entry.id);
            stood.is_some_and(|stood| *stood < at)
        };
        let place = since + queue.iter().skip(since).take_while(earlier).count();
        returned.insert(id.clone(), at);
        self.queue.insert(place, QueuedMessage { id, content });
        if self.queue_stopped {
            self.hold_stopped_queue(core);
        } else if self.guidance.stopped {
            self.rest_queue(core);
        }
        self.emit_queue(core);
    }
}

impl Thread {
    pub(crate) fn watch_workflow_stop(&self, first: usize, cancelled: &Arc<AtomicBool>) {
        let mut state = self.state.lock().unwrap();
        if !state.workflow_ended(first) {
            state.guidance.workflow = Arc::downgrade(cancelled);
        }
    }

    pub(super) fn ready_to_send(&self) -> bool {
        self.state.lock().unwrap().ready_to_send()
    }

    /// Drops what waits for the user's next message in a conversation that they have deleted. Arco
    /// would ask about it when they quit, and they could not find it.
    pub(crate) fn forget_resting_queue(&self) {
        let core = self.core();
        let mut state = self.state.lock().unwrap();
        if state.queue_rests {
            state.clear_queue(&core);
        }
    }

    pub(super) async fn send_queued(&self) {
        let _operation = self.operations.lock().await;
        if let Some(core) = self.core.upgrade() {
            // Nobody asked for this one, and the timeline tells of a failure.
            let _ = self.drain_queue(&core).await;
        }
    }

    /// Sends the next queued message, and returns whether one went out. The agent may have received
    /// a message whose delivery is unknown, so it leaves the queue and is never sent twice; after
    /// any other failure it goes back to the front and the queue is held until the user sends again.
    pub(super) async fn drain_queue(&self, core: &Arc<Core>) -> Result<bool> {
        self.send_from_queue(core, None).await
    }

    /// `chosen` is the message that the user wants to go out now. The others follow it, even if the
    /// queue was held.
    async fn send_from_queue(&self, core: &Arc<Core>, chosen: Option<&str>) -> Result<bool> {
        let (session, queued, seq) = {
            let mut state = self.state.lock().unwrap();
            if state.guidance.workflow_cancelled() {
                state.hold_stopped_queue(core);
            }
            if state.active() || state.queue_held && (state.queue_stopped || chosen.is_none()) {
                return Ok(false);
            }
            let Some(session) = state.session.clone() else {
                return Ok(false);
            };
            if session.has_active_turn() {
                return Ok(false);
            }
            let at = match chosen {
                Some(id) => state.queue.iter().position(|entry| entry.id == id),
                None => Some(0),
            };
            let Some(queued) = at.and_then(|at| state.queue.remove(at)) else {
                return Ok(false);
            };
            if chosen.is_some() {
                state.queue_rests = false;
                state.queue_held = false;
            }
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
                return Ok(false);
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
        self.finish_delivery(core, queued, &result);
        result
    }

    fn finish_delivery(&self, core: &Core, queued: QueuedMessage, result: &Result<bool>) {
        let mut state = self.state.lock().unwrap();
        if result
            .as_ref()
            .is_err_and(|e| e.code != ErrorCode::DeliveryUnknown)
        {
            state.queue.push_front(queued);
            state.emit_queue(core);
        } else {
            state.queue_ops.remove(&queued.id);
            state.guidance.returned.remove(&queued.id);
        }
        if result.is_err() {
            state.queue_held = !state.queue.is_empty();
            state.wake_route_if_ready();
        }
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

    pub(crate) async fn cancel_queued(self: &Arc<Self>, queue_id: &str) -> Result<bool> {
        let removed = self.take_queued(queue_id).await?;
        // What Arco has to say here may have waited for that message.
        self.check_inbox();
        Ok(removed)
    }

    async fn take_queued(&self, queue_id: &str) -> Result<bool> {
        // Native edit and cancel must be able to see steering_queue while
        // the send holds operations. Test and remove under one state lock.
        {
            let mut state = self.state.lock().unwrap();
            if !state.managed && !state.queue_ops.contains_key(queue_id) {
                return self.remove_queue_entry(&mut state, queue_id);
            }
        }
        let _operation = self.operations.lock().await;
        let seq = {
            let mut state = self.state.lock().unwrap();
            let waits = state.queue.iter().any(|entry| entry.id == queue_id);
            let seq = state.queue_ops.get(queue_id).copied();
            match seq.filter(|_| waits) {
                Some(seq) => seq,
                None => return self.remove_queue_entry(&mut state, queue_id),
            }
        };
        // The receipt goes first. If that fails, the message still waits here with its budget, and
        // the user can try again.
        let core = self.core();
        core.queued_transition(seq, None).await?;
        let mut state = self.state.lock().unwrap();
        if state.queue_ops.get(queue_id) == Some(&seq) {
            state.remove_queued(&core, queue_id);
        }
        Ok(true)
    }

    fn remove_queue_entry(&self, state: &mut Timeline, queue_id: &str) -> Result<bool> {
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
            if let Some(guard) = guard {
                state.relay.check_turn(guard)?;
            }
            let held = state.queue_held && !state.queue_rests;
            if !state.active() || held || state.blocking_input() {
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
        let ended = {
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
            state.wake_queue()
        };
        if ended {
            self.send_from_queue(&core, Some(queue_id)).await?;
        }
        Ok(())
    }

    /// Delivers a queued message now: into the running turn, or with a turn of its own if nothing
    /// runs. Returns whether it was still there.
    pub(crate) async fn steer_queued(self: &Arc<Self>, queue_id: &str) -> Result<bool> {
        let before = self.before_words();
        let delivered = self.deliver_queued(queue_id).await?;
        if delivered {
            self.user_wrote(&before);
            self.check_inbox();
        }
        Ok(delivered)
    }

    /// Begins a turn with a queued message, and the others follow it.
    async fn begin_with_queued(self: &Arc<Self>, core: &Arc<Core>, queue_id: &str) -> Result<bool> {
        let waits = |state: &Timeline| state.queue.iter().any(|q| q.id == queue_id);
        {
            let state = self.state.lock().unwrap();
            if !waits(&state) {
                return Ok(false);
            }
            if state.managed || state.queue_stopped {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Resume or discard stopped messages before sending again.",
                ));
            }
        }
        self.attach(None).await?;
        let sent = self.send_from_queue(core, Some(queue_id)).await?;
        // The session can turn out to be at work, or the user has taken the message back meanwhile.
        if !sent && waits(&self.state.lock().unwrap()) {
            return Err(stays_queued());
        }
        Ok(sent)
    }

    async fn deliver_queued(self: &Arc<Self>, queue_id: &str) -> Result<bool> {
        let _gate = self
            .route_gate
            .try_read()
            .map_err(|_| crate::conversation::busy())?;
        let _operation = self.operations.lock().await;
        let core = self.core();
        let summary = self.state.lock().unwrap().summary.clone();
        core.check_thread_visible(&summary.id)?;
        if !self.state.lock().unwrap().active() {
            return self.begin_with_queued(&core, queue_id).await;
        }
        let steer = core
            .agent_info(&summary.agent_id)
            .await?
            .capabilities
            .mid_turn_input;
        let (session, content, managed, codex_turn) = {
            let mut state = self.state.lock().unwrap();
            let Some(entry) = state.queue.iter().find(|item| item.id == queue_id) else {
                return Ok(false);
            };
            let Some(session) = state.session.as_ref().filter(|session| {
                steer
                    && state.summary.resumable
                    && state.active()
                    && (!state.queue_held || state.queue_rests)
                    && session.can_send_during_turn(&entry.content, state.blocking_input())
            }) else {
                return Err(stays_queued());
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
        result.map(|()| true)
    }
}

fn stays_queued() -> AgentError {
    AgentError::new(
        ErrorCode::Busy,
        "The current turn cannot receive this message. It remains queued.",
    )
}
