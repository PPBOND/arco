use super::{
    AgentError, Arc, ContentBlock, Core, ErrorCode, Instant, NoticeLevel, Result, Session, Thread,
    ThreadSendMode, ThreadStatus, bad_request, take_ready_reply,
};
use arco_agent_api::ChildInput;

pub(super) enum Input<'a> {
    Message(Option<ThreadSendMode>),
    Suggestion(&'a super::ThreadRespondParams),
    /// The user did not write it. It begins a turn, or nothing happens.
    FromArco,
}

impl Thread {
    pub(crate) async fn confirm_send(&self, key: &(String, String)) -> bool {
        let _operation = self.operations.lock().await;
        self.state.lock().unwrap().accepted_sends.contains(key)
    }

    pub(crate) async fn send(
        self: &Arc<Self>,
        content: Vec<ContentBlock>,
        mode: Option<ThreadSendMode>,
        attempt: Option<(String, String)>,
    ) -> Result<bool> {
        let _gate = self
            .route_gate
            .try_read()
            .map_err(|_| crate::conversation::busy())?;
        let before = self.before_words();
        let sent = self.send_inner(content, mode, attempt, false).await;
        // A client can ask again about a message that is here already.
        if matches!(sent, Ok(true)) {
            self.user_wrote(&before);
            self.check_inbox();
        }
        sent
    }

    /// Puts a message that the user did not write into the running turn. `Busy` says that the
    /// agent does not have it.
    pub(super) async fn join_turn(
        self: &Arc<Self>,
        core: &Arc<Core>,
        bound: bool,
        session: Arc<dyn Session>,
        turn: String,
        content: Vec<ContentBlock>,
    ) -> Result<()> {
        // A conversation with a budget needs the key for its receipt.
        let key = arco_key()?;
        if bound
            && let Some((seq, expected)) = self.admit_message(core, &content, Some(&key)).await?
        {
            self.state.lock().unwrap().managed = true;
            return self
                .steer_once(seq, expected, session, turn, content.into(), false)
                .await;
        }
        let agent = self.state.lock().unwrap().summary.agent_id.clone();
        let steer = self.steer_current(core, &agent, session, turn, content.into());
        arco_agent_api::SUBMISSION_TRACE
            .scope(Default::default(), steer)
            .await
    }

    /// Begins a turn with a message that the user did not write. `Busy` says that the agent does
    /// not have it, because something else came first.
    pub(super) async fn begin_turn(
        self: &Arc<Self>,
        core: &Arc<Core>,
        id: &str,
        bound: bool,
        content: Vec<ContentBlock>,
        operation: tokio::sync::MutexGuard<'_, ()>,
    ) -> Result<()> {
        core.check_thread_visible(id)?;
        let key = Some(arco_key()?);
        if bound {
            self.submit_bound(core, id, content, Input::FromArco, key, Some(operation))
                .await?;
            return Ok(());
        }
        let begin = self.dispatch_input(content, Input::FromArco, key);
        arco_agent_api::SUBMISSION_TRACE
            .scope(Default::default(), begin)
            .await?;
        drop(operation);
        Ok(())
    }

    pub(crate) async fn send_inner(
        self: &Arc<Self>,
        content: Vec<ContentBlock>,
        mode: Option<ThreadSendMode>,
        attempt: Option<(String, String)>,
        managed: bool,
    ) -> Result<bool> {
        self.submit_content(content, mode, attempt, managed, None)
            .await
    }

    pub(crate) async fn send_workflow(
        self: &Arc<Self>,
        text: String,
        cancelled: &std::sync::atomic::AtomicBool,
        wake: &Arc<tokio::sync::Notify>,
    ) -> Result<usize> {
        let _gate = self
            .route_gate
            .try_read()
            .map_err(|_| crate::conversation::busy())?;
        let mut first = 0;
        self.submit_content(
            vec![ContentBlock::Text { text }],
            Some(ThreadSendMode::Queue),
            None,
            false,
            Some((&mut first, cancelled, wake)),
        )
        .await?;
        Ok(first)
    }

    async fn submit_content(
        self: &Arc<Self>,
        content: Vec<ContentBlock>,
        mode: Option<ThreadSendMode>,
        attempt: Option<(String, String)>,
        managed: bool,
        workflow: Option<(
            &mut usize,
            &std::sync::atomic::AtomicBool,
            &Arc<tokio::sync::Notify>,
        )>,
    ) -> Result<bool> {
        let core = self.core();
        let (id, led) = {
            let state = self.state.lock().unwrap();
            let led = state.session.is_none() && state.summary.parent_led;
            (state.summary.id.clone(), led)
        };
        if led {
            // What is passed on to this child shows among all of its messages, not on one page.
            self.materialize_history().await?;
        }
        let bound = !managed && core.membership_ready(&id).await;
        let operation = self.operations.lock().await;
        core.check_thread_visible(&id)?;
        if let Some((first, cancelled, wake)) = workflow {
            // Capture the boundary under the same lock as dispatch, after any competing send.
            *first = self.workflow_cursor()?;
            if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                return Err(bad_request("Step stopped"));
            }
            self.state.lock().unwrap().workflow_waiter = Arc::downgrade(wake);
        }
        {
            let state = self.state.lock().unwrap();
            if attempt
                .as_ref()
                .is_some_and(|key| state.accepted_sends.contains(key))
            {
                return Ok(false);
            }
            if state.queue_stopped && state.queue_held {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Resume or discard stopped messages before sending again.",
                ));
            }
        }
        // An observed worker is not attached to the core. Only the owning runtime can
        // authorize input. Recheck before attaching; a stale catalogue row is insufficient.
        let worker = {
            let state = self.state.lock().unwrap();
            (state.session.is_none()
                && crate::history::is_codex(&state.summary.agent_id)
                && state.summary.parent.as_ref().is_some_and(|p| {
                    !p.delegated && p.confidence == arco_proto::LinkConfidence::Exact
                }))
            .then(|| state.summary.clone())
        };
        let confirmed_worker = if let Some(summary) = worker {
            match core.read_child_activity(&summary, true).await {
                Some(activity) => Some((summary, activity)),
                None if summary.can_accept_direct_input.is_some() => {
                    return Err(AgentError::new(
                        ErrorCode::Busy,
                        "The parent conversation does not answer for this child. Try again",
                    ));
                }
                None => None,
            }
        } else {
            None
        };
        if let Some((summary, activity)) = confirmed_worker {
            activity.apply_input(&mut self.state.lock().unwrap().summary);
            if activity.input == ChildInput::Relayed && activity.works() && !managed {
                return self.pass_on(&core, &summary, content, attempt).await;
            }
            if activity.input != ChildInput::Direct {
                return Err(AgentError::new(
                    ErrorCode::NotResumable,
                    "This child is done. Only its parent can give it more work",
                ));
            }
            if matches!(mode, Some(ThreadSendMode::Steer)) {
                let session = self.attach(None).await?;
                // Managed routing must keep its normal admission and receipt path.
                if !managed
                    && !bound
                    && let Some(turn) = session.steerable_turn()
                {
                    self.steer_current(&core, &summary.agent_id, session, turn, content.into())
                        .await?;
                    self.state.lock().unwrap().record_send(attempt);
                    return Ok(true);
                }
            }
        }
        let mode = {
            let state = self.state.lock().unwrap();
            if !state.summary.resumable {
                return Err(AgentError::new(
                    ErrorCode::NotResumable,
                    "This thread does not accept direct input",
                ));
            }
            // A turn that is over takes nothing more, so this begins the next one.
            let runs = state.session.is_some() && state.active();
            match mode {
                Some(ThreadSendMode::Steer) if !runs => Some(ThreadSendMode::Queue),
                mode => mode,
            }
        };
        if managed {
            return self.send_managed(&core, content, attempt).await;
        }
        if !bound {
            return self.dispatch_content(content, mode, attempt).await;
        }
        self.submit_bound(
            &core,
            &id,
            content,
            Input::Message(mode),
            attempt,
            Some(operation),
        )
        .await
    }

    pub(super) async fn submit_bound(
        self: &Arc<Self>,
        core: &Arc<Core>,
        id: &str,
        content: Vec<ContentBlock>,
        mode: Input<'_>,
        attempt: Option<(String, String)>,
        operation: Option<tokio::sync::MutexGuard<'_, ()>>,
    ) -> Result<bool> {
        let receipt = self.admit_message(core, &content, attempt.as_ref()).await?;
        let previous = {
            let mut state = self.state.lock().unwrap();
            state.managed = receipt.is_some();
            state.queue_seq
        };
        let Some((seq, expected)) = receipt else {
            return self.dispatch_input(content, mode, attempt).await;
        };
        if matches!(mode, Input::Message(Some(ThreadSendMode::Steer)))
            && let Some((session, turn)) = self.steer_target(&content)
        {
            let result = self
                .steer_once(seq, expected, session, turn, content.into(), false)
                .await;
            if result.is_ok() {
                self.state.lock().unwrap().record_send(attempt);
            }
            return result.map(|_| true);
        }
        let trace = Arc::new(arco_agent_api::SubmissionTrace::default());
        let _ = trace.target.set(expected);
        let (result, rx) = self
            .dispatch_traced(trace.clone(), content, mode, attempt)
            .await;
        let mut reply = Some(rx);
        let queued = self.bind_queued_receipt(seq, previous);
        let immediate = take_ready_reply(&mut reply, id);
        // Question replies keep the lock through resolution and drain the queue afterwards.
        let resume = queued && operation.is_some();
        let settled = core
            .settle_native(
                seq,
                &result,
                queued,
                trace.turn.get().cloned(),
                operation.map(|guard| (guard, Arc::downgrade(self))),
                immediate,
            )
            .await;
        self.finish_receipt(core, resume, settled).await;
        if let Some(rx) = reply {
            core.track_submission(rx, Some(seq), None);
        }
        result
    }

    async fn dispatch_traced(
        self: &Arc<Self>,
        trace: Arc<arco_agent_api::SubmissionTrace>,
        content: Vec<ContentBlock>,
        mode: Input<'_>,
        attempt: Option<(String, String)>,
    ) -> (
        Result<bool>,
        tokio::sync::mpsc::UnboundedReceiver<arco_agent_api::SubmissionReply>,
    ) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let result = arco_agent_api::SUBMISSION_TRACE
            .scope(
                trace,
                arco_agent_api::SUBMISSION_REPLY
                    .scope(tx, self.dispatch_input(content, mode, attempt)),
            )
            .await;
        (result, rx)
    }

    async fn send_managed(
        self: &Arc<Self>,
        core: &Arc<Core>,
        content: Vec<ContentBlock>,
        attempt: Option<(String, String)>,
    ) -> Result<bool> {
        // A takeover already has custody in its own transaction. It may
        // dispatch immediately or fail, never fall back to the native queue.
        {
            let mut state = self.state.lock().unwrap();
            if state.has_work() {
                return Err(crate::conversation::busy());
            }
            state.managed = true;
        }
        let session = self.attach(None).await?;
        self.send_now(core, session, content.into(), true).await?;
        self.state.lock().unwrap().record_send(attempt);
        Ok(true)
    }

    async fn admit_message(
        &self,
        core: &Arc<Core>,
        content: &[ContentBlock],
        attempt: Option<&(String, String)>,
    ) -> Result<Option<(i64, arco_agent_api::WriteTarget)>> {
        {
            let state = self.state.lock().unwrap();
            if state.managed && state.queue_held {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Discard your held messages or continue on the desktop",
                ));
            }
            if state.managed && state.queue.len() >= 32 {
                return Err(crate::conversation::busy());
            }
        }
        core.admit_native(self.meter_snapshot(8, false), content, attempt, false)
            .await
    }

    fn bind_queued_receipt(&self, seq: i64, previous: u64) -> bool {
        let mut state = self.state.lock().unwrap();
        if previous == state.queue_seq {
            return false;
        }
        let id = format!("q:{}", state.queue_seq);
        let queued = state.queue.iter().any(|q| q.id == id);
        if queued {
            state.queue_ops.insert(id, seq);
        }
        queued
    }

    async fn finish_receipt(&self, core: &Core, queued: bool, settled: Result<bool>) {
        let resume = queued && settled.is_ok();
        match settled {
            Ok(true) => {
                let mut state = self.state.lock().unwrap();
                let notice = state.notice_with_level(
                    NoticeLevel::Warning,
                    "Conversation token warning threshold reached".into(),
                );
                state.emit(core, notice);
            }
            Ok(false) => {}
            Err(_) => core.home.log("Managed receipt needs reconciliation"),
        }
        if resume {
            self.send_queued().await;
        }
    }

    pub(super) async fn dispatch_input(
        self: &Arc<Self>,
        content: Vec<ContentBlock>,
        input: Input<'_>,
        attempt: Option<(String, String)>,
    ) -> Result<bool> {
        let params = match input {
            Input::Message(mode) => return self.dispatch_content(content, mode, attempt).await,
            Input::FromArco => return self.dispatch_from_arco(content, attempt).await,
            Input::Suggestion(params) => params,
        };
        // Admission and acquiring the provider lease can both yield to a new autonomous turn.
        // A choice belongs to one completed turn. It must never fall back to the queue.
        let core = self.core();
        let registry = core.registry();
        let agent = self.state.lock().unwrap().summary.agent_id.clone();
        let _lease = registry.enter(&agent, true).await?;
        let session = self
            .session()
            .ok_or_else(|| super::not_found("Session replaced"))?;
        self.verify_destination(&core, session.as_ref())?;
        let input = {
            let mut state = self.state.lock().unwrap();
            if state.suggested_reply.as_ref() != Some(&params.request_id)
                || !state.pending.contains_key(&params.request_id)
                || state.active()
                || !state.queue.is_empty()
                || state.queue_held
                || !state
                    .session
                    .as_ref()
                    .is_some_and(|s| Arc::ptr_eq(s, &session))
            {
                return Err(crate::conversation::busy());
            }
            let index = state.pending[&params.request_id];
            let source_end = state
                .items
                .get(index.wrapping_sub(1))
                .filter(|i| matches!(i.kind, arco_proto::ItemKind::TurnEnd { .. }))
                .ok_or_else(crate::conversation::busy)?
                .id
                .clone();
            state.suggested_answer = Some(params.resolution.clone());
            state.suggestion_progress = false;
            state.last_activity = Instant::now();
            state.relay.start();
            state.status = ThreadStatus::Running;
            state.update_status();
            state.changed(&core);
            Arc::new(arco_agent_api::SuggestedInput {
                request_id: params.request_id.clone(),
                source_end,
                deferred: Default::default(),
            })
        };
        let result = arco_agent_api::SUGGESTED_INPUT
            .scope(input.clone(), async {
                if arco_agent_api::SUBMISSION_TRACE.try_with(|_| ()).is_ok() {
                    core.submit_guarded(&agent, || session.send(content)).await
                } else {
                    let trace = Arc::new(arco_agent_api::SubmissionTrace::default());
                    let result = arco_agent_api::SUBMISSION_TRACE
                        .scope(
                            trace.clone(),
                            arco_agent_api::SINGLE_SUBMISSION.scope((), session.send(content)),
                        )
                        .await;
                    result.map_err(|error| {
                        if trace.write_attempted()
                            && !matches!(
                                error.code,
                                ErrorCode::BadRequest | ErrorCode::Busy | ErrorCode::NotResumable
                            )
                        {
                            AgentError::new(
                                ErrorCode::DeliveryUnknown,
                                "Check native history before retrying",
                            )
                        } else {
                            error
                        }
                    })
                }
            })
            .await;
        if result.is_ok() {
            let mut state = self.state.lock().unwrap();
            state.record_send(attempt);
            if !input.deferred.load(std::sync::atomic::Ordering::Acquire)
                && state.suggested_reply.as_ref() == Some(&params.request_id)
            {
                state.dismiss_choices(&core);
            }
        }
        result.map(|_| true)
    }

    /// Past the queue of the user, which this neither resumes nor joins.
    async fn dispatch_from_arco(
        self: &Arc<Self>,
        content: Vec<ContentBlock>,
        attempt: Option<(String, String)>,
    ) -> Result<bool> {
        let core = self.core();
        let session = self.attach(None).await?;
        if self.state.lock().unwrap().active() || session.has_active_turn() {
            return Err(crate::conversation::busy());
        }
        self.send_next_turn(&core, session, content.into()).await?;
        self.state.lock().unwrap().record_send(attempt);
        Ok(true)
    }

    pub(super) async fn dispatch_content(
        self: &Arc<Self>,
        content: Vec<ContentBlock>,
        mut mode: Option<ThreadSendMode>,
        attempt: Option<(String, String)>,
    ) -> Result<bool> {
        let core = self.core();
        let agent_id = self.state.lock().unwrap().summary.agent_id.clone();
        let mut steer = !matches!(mode, Some(ThreadSendMode::Queue))
            && core
                .agent_info(&agent_id)
                .await?
                .capabilities
                .mid_turn_input;
        if matches!(mode, Some(ThreadSendMode::Steer)) && crate::history::is_codex(&agent_id) {
            let managed = self.state.lock().unwrap().managed;
            if !managed {
                if let Some((session, turn)) = self.steer_target(&content).filter(|_| steer) {
                    self.steer_current(&core, &agent_id, session, turn, content.into())
                        .await?;
                    self.state.lock().unwrap().record_send(attempt);
                    return Ok(true);
                }
                // The user stopped that turn, or it has just ended. This is the next message then,
                // which waits until the agent has stopped.
                let over = {
                    let state = self.state.lock().unwrap();
                    state.guidance.stopped || !state.active()
                };
                if !over {
                    return Err(crate::conversation::busy());
                }
                mode = Some(ThreadSendMode::Queue);
                steer = false;
            }
        }
        let resume_queue = {
            let mut state = self.state.lock().unwrap();
            let awaiting_input = state.blocking_input();
            let active = state.active();
            let can_steer = !state.managed
                && state.session.as_ref().is_some_and(|session| {
                    active && steer && session.can_send_during_turn(&content, awaiting_input)
                });
            let jump_queue = can_steer && matches!(mode, Some(ThreadSendMode::Steer));
            // What rests since a stop follows this message.
            let behind_queue = !state.queue.is_empty() && !jump_queue && !state.queue_rests;
            // A team step's message goes out now with its checks, or not at all. It never waits
            // in the queue, where an earlier turn could complete it.
            let team = crate::workflows::team_write();
            if team && (active || behind_queue || !state.queue.is_empty()) {
                return Err(crate::conversation::busy());
            }
            if state.session.is_some() && active && (behind_queue || !can_steer) {
                state.enqueue(&core, content, attempt)?;
                if state.managed && matches!(mode, Some(ThreadSendMode::Steer)) {
                    let notice = state.notice_with_level(
                        NoticeLevel::Info,
                        "Queued for the next turn. The current turn cannot accept input right now."
                            .into(),
                    );
                    state.emit(&core, notice);
                }
                return Ok(true);
            }
            behind_queue
        };
        let session = self.attach(None).await?;
        let queue_only = matches!(mode, Some(ThreadSendMode::Queue));
        {
            let mut state = self.state.lock().unwrap();
            // The resume response may already contain a running turn before the core listener
            // consumes its status event, including turns waiting for approval and unable to steer.
            if queue_only && (state.active() || session.has_active_turn()) {
                // The resumed session runs a turn of its own: a team message is not queued behind it.
                if crate::workflows::team_write() {
                    return Err(crate::conversation::busy());
                }
                state.enqueue(&core, content, attempt)?;
                return Ok(true);
            }
        }
        if resume_queue {
            self.state
                .lock()
                .unwrap()
                .enqueue(&core, content, attempt)?;
            if !self.state.lock().unwrap().managed {
                // This message is in the queue. What goes out now can be an earlier one, whose
                // failure the timeline shows.
                let _ = self.drain_queue(&core).await;
            }
            return Ok(true);
        }
        if queue_only {
            self.send_next_turn(&core, session, content.into()).await?;
        } else {
            self.send_now(&core, session, content.into(), false).await?;
        }
        self.state.lock().unwrap().record_send(attempt);
        Ok(true)
    }

    /// The running turn that can take `content` now.
    pub(super) fn steer_target(
        &self,
        content: &[ContentBlock],
    ) -> Option<(Arc<dyn Session>, String)> {
        let state = self.state.lock().unwrap();
        let session = state.session.as_ref()?;
        if !state.active()
            || state.blocking_input()
            || !session.can_send_during_turn(content, false)
        {
            return None;
        }
        Some((session.clone(), session.steerable_turn()?))
    }

    pub(super) async fn steer_once(
        &self,
        seq: i64,
        expected: arco_agent_api::WriteTarget,
        session: Arc<dyn Session>,
        turn: String,
        content: Arc<Vec<ContentBlock>>,
        queued: bool,
    ) -> Result<()> {
        let core = self.core();
        let trace = Arc::new(arco_agent_api::SubmissionTrace::default());
        let agent = expected.agent.clone();
        let _ = trace.target.set(expected);
        let send = arco_agent_api::SUBMISSION_TRACE.scope(trace, async {
            self.verify_destination(&core, session.as_ref())?;
            core.submit_once(&core.registry(), &agent, || {
                session.steer(&turn, Arc::unwrap_or_clone(content))
            })
            .await
        });
        let mut pending = None;
        let result = if agent == "pi" {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let result = arco_agent_api::SUBMISSION_REPLY.scope(tx, send).await;
            // Pi keeps the sender only when the prompt outlives its acceptance deadline.
            if result.is_ok() && (!rx.is_closed() || !rx.is_empty()) {
                pending = Some(rx);
                Err(AgentError::new(
                    ErrorCode::DeliveryUnknown,
                    "Pi has not confirmed the message. Check Usage before retrying.",
                ))
            } else {
                result
            }
        } else {
            send.await
        };
        let failure = result.as_ref().err().map(|e| e.code);
        if core.settle_steer(seq, turn, failure, queued).await.is_err() {
            core.home.log("Steer receipt requires reconciliation");
        }
        if let Some(rx) = pending {
            core.track_steer(seq, rx);
        }
        result
    }

    pub(super) async fn send_now(
        &self,
        core: &Core,
        session: Arc<dyn Session>,
        content: Arc<Vec<ContentBlock>>,
        takeover: bool,
    ) -> Result<()> {
        self.verify_destination(core, session.as_ref())?;
        self.dispatch_turn(takeover, core, session, content).await
    }

    pub(super) async fn send_next_turn(
        &self,
        core: &Core,
        session: Arc<dyn Session>,
        content: Arc<Vec<ContentBlock>>,
    ) -> Result<()> {
        let codex = crate::history::is_codex(&self.state.lock().unwrap().summary.agent_id);
        let send = self.send_now(core, session, content, false);
        if codex {
            // Codex rechecks under its own operation lock; never convert a queued send to turn/steer.
            arco_agent_api::SINGLE_SUBMISSION.scope((), send).await
        } else {
            send.await
        }
    }

    pub(super) async fn steer_current(
        &self,
        core: &Core,
        agent: &str,
        session: Arc<dyn Session>,
        turn: String,
        content: Arc<Vec<ContentBlock>>,
    ) -> Result<()> {
        self.verify_destination(core, session.as_ref())?;
        core.submit_once(&core.registry(), agent, || {
            session.steer(&turn, Arc::unwrap_or_clone(content))
        })
        .await
    }

    fn verify_destination(&self, core: &Core, session: &dyn Session) -> Result<()> {
        arco_agent_api::check_access(session)?;
        if let Ok(Some(expected)) =
            arco_agent_api::SUBMISSION_TRACE.try_with(|t| t.target.get().cloned())
        {
            let (agent, native) = {
                let s = self.state.lock().unwrap();
                (s.summary.agent_id.clone(), s.summary.native_id.clone())
            };
            if expected.agent != agent
                || session.native_id() != native
                || core.target_account(&agent).flatten() != expected.account
            {
                return Err(bad_request(
                    "The provider or account changed. Review the destination again.",
                ));
            }
            expected.verify(session)?;
        }
        Ok(())
    }

    async fn dispatch_turn(
        &self,
        takeover: bool,
        core: &Core,
        session: Arc<dyn Session>,
        content: Arc<Vec<ContentBlock>>,
    ) -> Result<()> {
        let from_arco = arco_agent_api::ARCO_MESSAGE.try_with(|_| ()).is_ok();
        let (generation, was_active, stopped, before, agent_id, managed, suggested_reply) = {
            let mut state = self.state.lock().unwrap();
            state.last_activity = Instant::now();
            let was_active = state.active();
            let stopped = state.queue_stopped;
            let last_turn = state.summary.last_turn.clone();
            let unseen = state.summary.unseen_failure_id.clone();
            let before = (state.status, last_turn, unseen);
            if (takeover && state.has_work())
                || (state.managed && was_active)
                || (state.queue_stopped && state.queue_held)
            {
                return Err(crate::conversation::busy());
            }
            if !was_active {
                state.relay.start();
                state.count_turns();
                state.inbox.turn_begins();
                state.guidance.stopped = false;
                state.guidance.workflow = Default::default();
                state.queue_stopped = false;
                // An approval counts for the plan of the turn it was given in.
                state.user_resolved = false;
            }
            state.status = ThreadStatus::Running;
            state.update_status();
            state.changed(core);
            (
                state.generation,
                was_active,
                stopped,
                before,
                state.summary.agent_id.clone(),
                state.managed,
                state.suggested_reply.clone(),
            )
        };
        // Nobody looks whether a message of Arco arrived, so it goes out once and no more.
        let result = if managed || from_arco {
            core.submit_once(&core.registry(), &agent_id, || {
                session.send(Arc::unwrap_or_clone(content))
            })
            .await
        } else {
            core.user_agent_call(&agent_id, || session.send(content.to_vec()))
                .await
        };
        if let Err(error) = result {
            let agent_id = {
                let mut state = self.state.lock().unwrap();
                // A failed new turn cannot release guidance returned during or after the send.
                if stopped && !was_active && generation == state.generation {
                    state.hold_stopped_queue(core);
                }
                if from_arco && error.code == ErrorCode::Busy {
                    // Something else came first. The message waits for that and is not lost.
                    let works = was_active || session.has_active_turn();
                    if generation == state.generation && !works {
                        state.relay.end();
                        // No turn has run, so a failure from before is still one, seen or not.
                        let (status, last_turn, unseen) = before;
                        state.status = status;
                        state.summary.last_turn = last_turn;
                        state.summary.unseen_failure_id = unseen;
                        state.update_status();
                        state.changed_without_bump(core);
                    }
                } else if generation == state.generation {
                    let status_before = state.status;
                    if !was_active && state.status == ThreadStatus::Running {
                        state.status = ThreadStatus::Error;
                    }
                    let notice = state.notice(error.message.clone());
                    state.emit(core, notice);
                    if state.status != status_before {
                        state.note_unconfirmed(before.1, !from_arco);
                    }
                    state.update_live_status(status_before);
                    state.changed(core);
                }
                state.summary.agent_id.clone()
            };
            return core.auth_result(&agent_id, Err(error)).await;
        }
        if let Some(id) = suggested_reply {
            let mut state = self.state.lock().unwrap();
            if state.suggested_reply.as_ref() == Some(&id) {
                state.dismiss_choices(core);
            }
        }
        Ok(())
    }
}

fn arco_key() -> Result<(String, String)> {
    Ok(("arco".to_owned(), crate::home::secret(16)?))
}
