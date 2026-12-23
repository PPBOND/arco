use super::hosted_children::STARTING_CHILDREN;
use super::{
    Arc, AuthState, Core, Instant, ItemDraft, ItemKind, NoticeLevel, ServerEvent, Session,
    SessionEvent, StopReason, Thread, ThreadEvent, ThreadStatus, Timeline, mpsc, now,
};

#[derive(Default)]
struct EventEffects {
    closed_session: Option<Arc<dyn Session>>,
    diagnostic: Option<String>,
    keep_timestamp: bool,
}

#[derive(PartialEq, Eq)]
enum Delivery {
    Closed,
    Listening,
    DrainQueue,
}

type UsageJob = tokio::task::JoinHandle<()>;

impl Thread {
    pub(super) fn listen(
        self: &Arc<Self>,
        generation: u64,
        events: mpsc::UnboundedReceiver<SessionEvent>,
        consumer: Option<arco_agent_api::EventConsumer>,
    ) {
        let thread = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut events = incoming::Events::new(events, consumer);
            let mut breakdown = None;
            let starting = Arc::new(tokio::sync::Semaphore::new(STARTING_CHILDREN));
            while let Some(event) = events.recv().await {
                let Some(thread) = thread.upgrade() else {
                    return;
                };
                match event {
                    SessionEvent::ChildTool {
                        request,
                        turn,
                        call,
                    } => {
                        if !thread.answer_child_tool(generation, &starting, request, turn, call) {
                            return;
                        }
                    }
                    SessionEvent::ChildState {
                        native_id,
                        state: update,
                    } => {
                        let changed = {
                            let mut state = thread.state.lock().unwrap();
                            if state.generation != generation || state.session.is_none() {
                                return;
                            }
                            state.observe_child(native_id, update)
                        };
                        if let Some((id, settings_changed)) = changed
                            && let Some(core) = thread.core.upgrade()
                        {
                            // Preserve lifecycle order and bound outstanding database reads.
                            let _ = tokio::task::spawn_blocking(move || {
                                core.publish_child_activity(&id, settings_changed)
                            })
                            .await;
                        }
                    }
                    SessionEvent::TurnBreakdown {
                        turn,
                        models,
                        prompt,
                    } => {
                        let Some(id) = thread.live_id(generation, |state| &state.summary.id) else {
                            return;
                        };
                        if let Some(core) = thread.core.upgrade() {
                            breakdown = Some(tokio::spawn(async move {
                                if core
                                    .record_provider_usage(id, turn, prompt, models)
                                    .await
                                    .is_err()
                                {
                                    core.home.log("Provider usage incomplete for this turn");
                                }
                            }));
                        }
                    }
                    SessionEvent::AuthRequired => {
                        let Some(id) = thread.live_id(generation, |state| &state.summary.agent_id)
                        else {
                            return;
                        };
                        if let Some(core) = thread.core.upgrade() {
                            core.set_agent_auth(&id, AuthState::Required).await;
                        }
                    }
                    closed @ SessionEvent::Closed { .. } => {
                        thread.close_session(generation, closed).await;
                        return;
                    }
                    event => {
                        if !thread.dispatch_event(generation, event, &mut breakdown) {
                            return;
                        }
                    }
                }
            }
            if let Some(thread) = thread.upgrade() {
                let closed = SessionEvent::Closed { error: None };
                thread.close_session(generation, closed).await;
            }
        });
    }

    async fn close_session(self: Arc<Self>, generation: u64, closed: SessionEvent) {
        let _ = tokio::task::spawn_blocking(move || {
            self.handle(generation, closed);
            self.report_turn_end(true);
        })
        .await;
    }

    fn live_id(
        &self,
        generation: u64,
        select: impl FnOnce(&Timeline) -> &String,
    ) -> Option<String> {
        let state = self.state.lock().unwrap();
        (state.generation == generation && state.session.is_some()).then(|| select(&state).clone())
    }

    fn dispatch_event(
        self: &Arc<Self>,
        generation: u64,
        event: SessionEvent,
        breakdown: &mut Option<UsageJob>,
    ) -> bool {
        let proof = match &event {
            SessionEvent::TurnConfirmed { end_item_id } => Some(end_item_id.clone()),
            _ => None,
        };
        let streaming = matches!(&event, SessionEvent::TextDelta { .. });
        let delivery = self.apply_event(generation, event);
        if delivery == Delivery::Closed {
            return false;
        }
        if !streaming {
            self.report_turn_end(false);
        }
        if let Some(end) = proof {
            self.reconcile_confirmation(end, breakdown);
        }
        if delivery == Delivery::DrainQueue {
            let thread = Arc::clone(self);
            tokio::spawn(async move { thread.send_queued().await });
        }
        true
    }

    fn reconcile_confirmation(self: &Arc<Self>, end: String, breakdown: &mut Option<UsageJob>) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        let managed = {
            let state = self.state.lock().unwrap();
            core.managed_thread(&state.summary.id) || state.managed
        };
        if managed {
            let snapshot = self.meter_snapshot(8, true).0;
            let actor = self.clone();
            let preceding = breakdown.take();
            tokio::spawn(async move {
                if let Some(job) = preceding {
                    let _ = job.await;
                }
                // Wait for the receipt transaction, then let stop pass before I/O.
                drop(actor.operations.lock().await);
                if core.native_confirmation(snapshot, end).await.is_err() {
                    core.home
                        .log("Could not reconcile native turn confirmation");
                }
            });
        }
    }

    pub(super) fn handle(&self, generation: u64, event: SessionEvent) -> bool {
        self.apply_event(generation, event) != Delivery::Closed
    }

    fn apply_event(&self, generation: u64, event: SessionEvent) -> Delivery {
        let Some(core) = self.core.upgrade() else {
            return Delivery::Closed;
        };
        let mut state = self.state.lock().unwrap();
        if state.generation != generation || state.session.is_none() {
            return Delivery::Closed;
        }
        state.last_activity = Instant::now();
        let had_pending = state.index_pending.any();
        if let SessionEvent::TextDelta { item_id, delta } = event {
            state.stream_delta(&core, item_id, delta);
            if !had_pending && state.index_pending.any() {
                core.index_requested.notify_one();
            }
            return state.delivery();
        }
        if let SessionEvent::AutonomousEnd { end_item_id } = event {
            state.offer_choices(&core, &end_item_id);
            return state.delivery();
        }
        if let SessionEvent::TurnConfirmed { end_item_id } = event {
            if state.confirm_turn_end(end_item_id.clone()) {
                state.offer_choices(&core, &end_item_id);
                if state.summary.parent.as_ref().is_some_and(|p| p.delegated) {
                    state.changed(&core);
                }
                if let Some(waiter) = state.workflow_waiter.upgrade() {
                    waiter.notify_one();
                }
                core.publish(ServerEvent::ThreadCompleted {
                    thread: core.overlay(state.summary.clone()),
                });
            }
            return state.delivery();
        }
        if matches!(&event, SessionEvent::Options(options) if state.options_live && &state.options == options)
        {
            return state.delivery();
        }
        let status_before = state.status;
        let effects = state.update_from_event(&core, event);
        let delivery = state.delivery();
        if !had_pending && state.index_pending.any() {
            core.index_requested.notify_one();
        }
        let closed_log = effects
            .closed_session
            .map(|session| (state.summary.id.clone(), session));
        let diagnostic = effects.diagnostic.map(|reason| {
            format!(
                "Thread {} generation={generation} seq={} {status_before:?}->{:?}: {reason}",
                state.summary.id, state.seq, state.status
            )
        });
        drop(state);
        // Log only exceptional transitions. Never write a prompt, command, or provider
        // error body to the diagnostic file, or wait for file I/O under the timeline lock.
        if let Some(message) = diagnostic {
            let core = core.clone();
            tokio::task::spawn_blocking(move || core.home.log(&message));
        }
        if let Some((id, session)) = closed_log {
            Self::write_log(
                &core,
                &id,
                &session,
                generation,
                &mut self.raw_generation.lock().unwrap(),
            );
        }
        delivery
    }
}

mod incoming;

impl Timeline {
    fn delivery(&self) -> Delivery {
        if self.session.is_none() {
            Delivery::Closed
        } else if self.ready_to_send() {
            Delivery::DrainQueue
        } else {
            Delivery::Listening
        }
    }

    // A delta can change the body and reconcile status, but never changes usage
    // or other summary fields. Avoid cloning those records for every fragment.
    fn stream_delta(&mut self, core: &Core, item_id: String, delta: String) {
        if let Some(event) = self.delta(item_id, delta) {
            self.emit(core, event);
        }
        let status = self.summary.status;
        let unseen = self.summary.unseen_failure_id.is_some();
        self.update_live_status(self.status);
        if self.summary.status != status || self.summary.unseen_failure_id.is_some() != unseen {
            self.changed(core);
        }
    }

    fn update_from_event(&mut self, core: &Core, event: SessionEvent) -> EventEffects {
        let before = self.summary.clone();
        let status_before = self.status;
        let usage_before = self.usage.clone();
        let mut effects = EventEffects::default();
        let event = self.receive(core, event, &mut effects);
        if let Some(event) = event {
            self.emit(core, event);
        }
        if self.usage != usage_before {
            let usage = self.usage.clone();
            self.emit(core, ThreadEvent::Usage { usage });
        }
        self.update_live_status(status_before);
        if before != self.summary {
            if !effects.keep_timestamp {
                self.changed(core);
            } else {
                self.changed_without_bump(core);
            }
        }
        effects
    }

    fn receive(
        &mut self,
        core: &Core,
        event: SessionEvent,
        effects: &mut EventEffects,
    ) -> Option<ThreadEvent> {
        // A session reports its model, title, options, commands, usage and idle status when it
        // attaches. Those reports are not activity and must not move an old conversation to the
        // top of the list; a turn starting, its items and a closing connection still do.
        effects.keep_timestamp = matches!(
            event,
            SessionEvent::Model(_)
                | SessionEvent::Title(_)
                | SessionEvent::Options(_)
                | SessionEvent::Commands(_)
                | SessionEvent::Usage(_)
                | SessionEvent::UserMessageAlias { .. }
                | SessionEvent::AuthRequired
                | SessionEvent::TurnBreakdown { .. }
                | SessionEvent::Status(ThreadStatus::Idle)
        );
        match event {
            SessionEvent::Item(draft) => Some(self.receive_item(core, draft, effects)),
            SessionEvent::SuggestedEcho(draft) => Some(self.item(draft)),
            SessionEvent::NoSuggestion { item_id } => {
                self.no_suggestion.insert(item_id);
                None
            }
            SessionEvent::SuggestionReceipt { request_id, reply } => {
                self.choice_receipt(core, &request_id, reply);
                None
            }
            SessionEvent::UserMessageAlias { item_id, native_id } => {
                self.native_user_ids.insert(item_id, native_id);
                None
            }
            SessionEvent::Status(status) => {
                if status == ThreadStatus::Running && self.suggested_answer.is_some() {
                    self.suggestion_progress = true;
                }
                if self.suggested_answer.is_none()
                    && matches!(status, ThreadStatus::Running | ThreadStatus::AwaitingInput)
                {
                    self.dismiss_choices(core);
                }
                if !self.active()
                    && matches!(status, ThreadStatus::Running | ThreadStatus::AwaitingInput)
                {
                    self.relay.start();
                }
                self.status = status;
                None
            }
            SessionEvent::ToolOutcome {
                call_id,
                status,
                exit_code,
            } => self.settle_tool(&call_id, status, exit_code),
            SessionEvent::Title(title) => {
                self.summary.title = title;
                self.summary.internal = crate::storage::classified(&self.summary);
                None
            }
            SessionEvent::Model(model) => {
                self.summary.model = model;
                None
            }
            SessionEvent::Options(options) => {
                let changed = self.options != options;
                self.set_options(&options);
                changed.then_some(ThreadEvent::Options { options })
            }
            SessionEvent::Commands(commands) => {
                self.commands.clone_from(&commands);
                Some(ThreadEvent::Commands { commands })
            }
            SessionEvent::Usage(usage) => {
                if !usage.rate_limits.is_empty() {
                    core.record_agent_rate_limits(
                        &self.summary.agent_id,
                        usage.rate_limits.clone(),
                    );
                }
                self.usage = usage;
                None
            }
            SessionEvent::AuthRequired | SessionEvent::TurnBreakdown { .. } => None,
            SessionEvent::Closed { error } => self.disconnect(core, error, effects),
            SessionEvent::ChildTool { .. }
            | SessionEvent::ChildState { .. }
            | SessionEvent::TextDelta { .. }
            | SessionEvent::TurnConfirmed { .. }
            | SessionEvent::AutonomousEnd { .. } => {
                unreachable!("processed before snapshot")
            }
        }
    }

    fn receive_item(
        &mut self,
        core: &Core,
        draft: ItemDraft,
        effects: &mut EventEffects,
    ) -> ThreadEvent {
        if let ItemKind::TurnEnd { stop_reason, .. } = &draft.kind
            && *stop_reason != StopReason::EndTurn
        {
            effects.diagnostic = Some(format!("native end {stop_reason:?}"));
        }
        self.session_items = true;
        if self.suggested_answer.is_some()
            && matches!(
                draft.kind,
                ItemKind::AgentMessage { .. } | ItemKind::ToolCall(_) | ItemKind::Request(_)
            )
        {
            self.suggestion_progress = true;
            self.dismiss_choices(core);
        }
        if self.suggested_answer.is_none()
            && matches!(
                draft.kind,
                ItemKind::UserMessage { .. } | ItemKind::Request(_) | ItemKind::AgentMessage { .. }
            )
        {
            self.dismiss_choices(core);
        }
        if matches!(
            draft.kind,
            ItemKind::TurnEnd {
                stop_reason: StopReason::Cancelled,
                ..
            }
        ) {
            self.cancel_pending(core, |item| {
                item.turn_id.is_none() || item.turn_id == draft.turn_id
            });
        }
        self.item(draft)
    }

    fn disconnect(
        &mut self,
        core: &Core,
        error: Option<String>,
        effects: &mut EventEffects,
    ) -> Option<ThreadEvent> {
        let generation = self.generation;
        self.index_pending.request_body();
        let was_active = self.active() || self.has_native_requests() || !self.queue.is_empty();
        let shutting_down = core.is_shutting_down();
        effects.closed_session = self.session.take();
        self.summary.live = false;
        self.generation += 1;
        self.relay = Default::default();
        self.queue_held = !self.queue.is_empty();
        self.cancel_pending(core, |_| true);
        let codex = crate::history::is_codex(&self.summary.agent_id);
        if was_active && !shutting_down && (error.is_some() || codex) {
            self.status = ThreadStatus::Error;
            effects.diagnostic = Some("connection closed during active work".into());
            Some(self.item(ItemDraft {
                id: format!("arco:disconnect:{generation}"),
                ts: Some(now()),
                turn_id: None,
                kind: ItemKind::Notice {
                    level: NoticeLevel::Error,
                    text:
                        error.unwrap_or_else(|| {
                            "Codex connection closed before the turn ended.".into()
                        }),
                    detail: None,
                },
            }))
        } else {
            if error.is_some() {
                effects.diagnostic = Some("inactive session closed".into());
            }
            if self.status != ThreadStatus::Error {
                self.status = ThreadStatus::Idle;
            }
            effects.keep_timestamp = true;
            None
        }
    }
}
