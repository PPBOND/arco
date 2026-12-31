use super::child_reports::Look;
use super::hosted_children::STARTING_CHILDREN;
use super::{
    Arc, AuthState, Core, Instant, ItemDraft, ItemKind, NoticeLevel, ServerEvent, Session,
    SessionEvent, StopReason, Thread, ThreadEvent, ThreadStatus, Timeline, mpsc, now,
};
use crate::access::Access;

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

/// How agents call the mode in which they only plan.
pub(super) const PLAN: &str = "plan";

/// The tools by which an agent asks to leave its plan mode. Approving one of them is the user's
/// choice of the settings that follow; no other request is.
pub(super) fn leaves_plan(tool: &str) -> bool {
    matches!(tool, "ExitPlanMode" | "exit_plan_mode")
}

impl Thread {
    pub(super) fn listen(
        self: &Arc<Self>,
        generation: u64,
        events: mpsc::UnboundedReceiver<SessionEvent>,
        consumer: Option<arco_agent_api::EventConsumer>,
    ) {
        let thread = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut events = Events::new(events, consumer);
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
                        if let Some(changed) = changed
                            && let Some(core) = thread.core.upgrade()
                        {
                            let child = changed.id.clone();
                            // Preserve lifecycle order and bound outstanding database reads.
                            let listed = tokio::task::spawn_blocking(move || {
                                core.publish_child_activity(&changed.id, changed.settings_changed)
                            })
                            .await;
                            if changed.works
                                && let Some(core) = thread.core.upgrade()
                            {
                                if let Ok(false) = listed {
                                    core.list_new_child(&thread, child.clone());
                                }
                                core.follow_if_open(&child);
                            }
                            if let Some(status) = changed.ended {
                                thread.native_child_ended(child, status);
                            }
                        }
                    }
                    SessionEvent::Unread { item_id } => {
                        let live = thread.live_id(generation, |state| &state.summary.id);
                        if live.is_none() {
                            return;
                        }
                        thread.take_back(&item_id);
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
            self.settle_asks(Look::Settled);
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
        let look = match &event {
            SessionEvent::Item(draft) if matches!(draft.kind, ItemKind::TurnEnd { .. }) => {
                Look::TurnEnd
            }
            _ => Look::Event,
        };
        let delivery = self.apply_event(generation, event);
        if delivery == Delivery::Closed {
            return false;
        }
        if !streaming {
            self.settle_asks(look);
            self.tell_of_native_children();
            self.check_inbox();
            self.follow_changed_options();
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

    /// An agent changes a setting itself, as when it ends its plan mode because the user approved
    /// the plan. The conversation goes on with that after its session was closed, too. A model or
    /// speed can change for a while only, as when an agent falls back at a limit. So it counts just
    /// for the agents that keep it with the conversation.
    fn follow_changed_options(self: &Arc<Self>) {
        let changed = std::mem::take(&mut self.state.lock().unwrap().changed_options);
        if changed.is_empty() {
            return;
        }
        let thread = Arc::clone(self);
        tokio::spawn(async move {
            // A choice of the user is saved, or taken back, before this goes on.
            let _operation = thread.operations.lock().await;
            let (Some(core), Some(mut options)) = (thread.core.upgrade(), thread.live_options())
            else {
                return;
            };
            let (id, agent, before_plan, approved) = {
                let mut state = thread.state.lock().unwrap();
                let before_plan = state.before_plan.clone();
                // Only the option that left the plan right after the user approved.
                let approved = std::mem::take(&mut state.left_plan);
                (
                    state.summary.id.clone(),
                    state.summary.agent_id.clone(),
                    before_plan,
                    approved,
                )
            };
            if let Some(left) = approved
                && let Some(option) = options.iter().find(|o| o.id == left)
            {
                // Approval to leave plan mode is an explicit choice for a team step.
                let changes = vec![(option.id.clone(), option.current_value.clone())];
                let (core, id) = (core.clone(), id.clone());
                let _ = tokio::task::spawn_blocking(move || {
                    core.workflow_settings_confirmed(&id, &changes, false)
                })
                .await;
            }
            if core.managed_thread(&id) {
                return;
            }
            let keeps = (core.registry().get(&agent)).is_ok_and(|agent| agent.keeps_settings());
            arco_agent_api::normalize_option_danger(&mut options);
            let saved = core.home.saved_thread_options(&id);
            let mut before = options.clone();
            for option in &mut before {
                if let Some(saved) = saved.get(&option.id) {
                    option.current_value.clone_from(saved);
                }
            }
            // What the user allows in a request holds for this session only, whatever the agent
            // calls that.
            let more = Access::rises(&agent, &before, &options);
            options.retain(|option| {
                let current = &option.current_value;
                let Some(saved) = saved.get(&option.id).filter(|saved| *saved != current) else {
                    return false;
                };
                // Planning ends with the access from before it. Otherwise an agent never raises
                // its own access for the next session.
                let chosen = saved == PLAN && before_plan.as_ref() == Some(current);
                let follows = if arco_agent_api::is_access_option(option) {
                    chosen || !more
                } else {
                    keeps
                };
                let mut offered = option.choices.iter().filter(|c| chosen || !c.danger);
                option.id != arco_proto::CHILD_SESSIONS_OPTION
                    && follows
                    && changed.contains(&option.id)
                    && offered.any(|choice| choice.value == *current)
            });
            if options.is_empty() {
                return;
            }
            let _ = tokio::task::spawn_blocking(move || {
                let followed = core.home.change_state(|state| {
                    let saved = &mut state.threads.entry(id.clone()).or_default().options;
                    saved.extend(options.into_iter().map(|o| (o.id, o.current_value)));
                });
                if let Err(error) = followed {
                    core.home
                        .log(&format!("Could not save what {id} runs with: {error}"));
                }
            })
            .await;
        });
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
                &mut self.raw_save.lock().unwrap(),
                true,
            );
        }
        delivery
    }
}

mod incoming;
pub(super) use incoming::Events;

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
                | SessionEvent::AfterAnswer(_)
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
            SessionEvent::AfterAnswer(runs) => {
                self.set_after_answer(runs);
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
                // The report may have waited behind newer ones. What counts is what holds now.
                let session = self.session.as_ref();
                let options = session.and_then(|s| s.current_options()).unwrap_or(options);
                let before = std::mem::take(&mut self.options);
                self.set_options(&options);
                // An answer of the user counts for the next change only, decided now: an approval
                // ends the plan that follows it, and nothing that comes after another change.
                let resolved = self.options != before && std::mem::take(&mut self.user_resolved);
                for option in &self.options {
                    let was = before.iter().find(|before| before.id == option.id);
                    let Some(was) = was.filter(|was| was.current_value != option.current_value)
                    else {
                        continue;
                    };
                    self.changed_options.push(option.id.clone());
                    if option.current_value == PLAN {
                        self.before_plan = Some(was.current_value.clone());
                    }
                    if was.current_value == PLAN && resolved {
                        self.left_plan = Some(option.id.clone());
                    }
                }
                (before != self.options).then(|| ThreadEvent::Options {
                    options: self.options.clone(),
                })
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
            | SessionEvent::Unread { .. }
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
        let event = self.item(draft);
        // The agent goes on, or has a new message to take up.
        if matches!(&event, ThreadEvent::ItemAdded { item }
            if !matches!(item.kind, ItemKind::Notice { .. }))
        {
            self.summary.after_answer = None;
        }
        event
    }

    fn disconnect(
        &mut self,
        core: &Core,
        error: Option<String>,
        effects: &mut EventEffects,
    ) -> Option<ThreadEvent> {
        let generation = self.generation;
        self.index_pending.request_body();
        // What waits after a stop goes out after the user's next message, and nothing of it is under
        // way.
        let queued = !self.queue.is_empty() && !self.queue_rests;
        let was_active = self.active() || self.has_native_requests() || queued;
        let cut_off = self.turn_runs();
        let shutting_down = core.is_shutting_down();
        effects.closed_session = self.session.take();
        self.child_tools = Default::default();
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
            if cut_off {
                self.note_end(StopReason::Cancelled);
            }
            effects.keep_timestamp = true;
            None
        }
    }
}
