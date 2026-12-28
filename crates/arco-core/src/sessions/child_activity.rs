use super::*;
use arco_agent_api::ChildInput;

/// Codex reports these values on the parent when it creates a native worker.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Activity {
    generation: u64,
    pub(super) input: ChildInput,
    status: Option<ThreadStatus>,
    model: Option<String>,
    effort: Option<Option<String>>,
    /// What its parent calls it.
    pub(super) task: Option<String>,
    /// Counts the turns that were seen to start, so that a late Stop hits none that came after.
    turn: u32,
    /// Its parent does not hear of the end of this turn: the user stopped the parent.
    quiet: bool,
    /// The turns of it that the user is stopping.
    stops: Vec<Stop>,
}

/// What became of the Stops of one turn. It outlives the turn as long as the agent has one to answer.
#[derive(Clone, PartialEq, Eq)]
struct Stop {
    turn: u32,
    /// How many of them the agent has not answered.
    asked: usize,
    /// The parent needs to hear nothing more of this turn.
    settled: bool,
    /// How the turn ended while they waited, and how many items the parent had then.
    ended: Option<(ThreadStatus, usize)>,
}

/// One Stop that the agent has to answer, see [`Timeline::answer_stop`].
pub(super) struct AskedStop {
    child: String,
    generation: u64,
    /// `None` for a child whose work nobody has reported.
    turn: Option<u32>,
}

pub(super) fn turn_result(status: ThreadStatus) -> ChildTurnResult {
    match status {
        ThreadStatus::Error => ChildTurnResult::Failed,
        _ => ChildTurnResult::Ended,
    }
}

/// What an observation of a child changed.
pub(super) struct Observed {
    /// The conversation of the child.
    pub id: String,
    pub settings_changed: bool,
    pub works: bool,
    /// How its turn ended, if one did just now and its parent wants to know.
    pub ended: Option<ThreadStatus>,
}

impl Activity {
    /// Tells clients how messages reach the child.
    pub(super) fn apply_input(&self, thread: &mut ThreadSummary) {
        let direct = self.input == ChildInput::Direct;
        thread.resumable = direct;
        thread.can_accept_direct_input = Some(direct);
        thread.parent_led = self.input == ChildInput::Relayed;
    }

    pub(super) fn works(&self) -> bool {
        matches!(
            self.status,
            Some(ThreadStatus::Running | ThreadStatus::AwaitingInput)
        )
    }

    /// Names the turn that runs, for a Stop from another device.
    pub(super) fn turn(&self, native: &str) -> Option<String> {
        self.works()
            .then(|| format!("child:{}:{native}", self.turn))
    }

    pub(crate) fn apply_summary(&self, thread: &mut ThreadSummary) {
        self.apply_input(thread);
        if let Some(status) = self.status {
            thread.status = status;
        }
        if self.model.is_some() {
            thread.model.clone_from(&self.model);
        }
    }

    pub(crate) fn apply_options(&self, options: &mut Vec<ConfigOption>) {
        if self.effort == Some(None)
            && let Some(option) = options.iter_mut().find(|o| o.id == "effort")
        {
            option.current_value.clear();
        }
        for (id, category, name, value) in [
            ("model", ConfigCategory::Model, "Model", self.model.as_ref()),
            (
                "effort",
                ConfigCategory::ThoughtLevel,
                "Reasoning effort",
                self.effort.as_ref().and_then(Option::as_ref),
            ),
        ] {
            let Some(value) = value else { continue };
            let option = if let Some(option) = options.iter_mut().find(|o| o.id == id) {
                option
            } else {
                options.push(ConfigOption {
                    id: id.into(),
                    name: name.into(),
                    category,
                    description: None,
                    current_value: String::new(),
                    choices: Vec::new(),
                });
                options.last_mut().unwrap()
            };
            option.current_value.clone_from(value);
            if !option.choices.iter().any(|c| c.value == *value) {
                option.choices.push(ConfigChoice {
                    value: value.clone(),
                    name: value.clone(),
                    description: None,
                    group: None,
                    danger: false,
                });
            }
        }
    }
}

impl Thread {
    /// Read parent-owned observations without nesting parent and child timeline locks.
    /// A newer event published on the child wins over an older observation.
    pub(super) fn state_for_summary<'a>(
        &'a self,
        core: &Core,
        incoming: Option<&ThreadSummary>,
    ) -> (std::sync::MutexGuard<'a, Timeline>, Option<Activity>) {
        let mut state = self.state.lock().unwrap();
        loop {
            let summary = incoming.unwrap_or(&state.summary);
            if state.session.is_some()
                || !summary
                    .parent
                    .as_ref()
                    .is_some_and(|p| !p.delegated && p.confidence == LinkConfidence::Exact)
            {
                return (state, None);
            }
            let summary = summary.clone();
            let seq = state.seq;
            drop(state);
            let activity = core.child_activity(&summary);
            state = self.state.lock().unwrap();
            if state.seq == seq && state.session.is_none() {
                return (state, activity);
            }
        }
    }
}

impl Timeline {
    pub(super) fn has_active_children(&self) -> bool {
        self.child_activity
            .values()
            .any(|child| child.generation == self.generation && child.works())
    }

    /// The children that the agent runs in this session and that work.
    pub(super) fn working_children(&self) -> Vec<String> {
        let own = self.child_activity.iter();
        let working = own.filter(|(_, child)| child.generation == self.generation && child.works());
        working.map(|(id, _)| id.clone()).collect()
    }

    /// The user stopped this conversation, so the children at work no longer wake it.
    pub(super) fn quiet_native_children(&mut self) {
        self.unread_children.clear();
        for child in self
            .child_activity
            .values_mut()
            .filter(|child| child.works())
        {
            child.quiet = true;
        }
        // Whatever the agent answers to a Stop that is under way.
        for stop in self
            .child_activity
            .values_mut()
            .flat_map(|child| &mut child.stops)
        {
            stop.settled = true;
            stop.ended = None;
        }
    }

    /// This conversation is stopped as well, so the end of a child is no news to it.
    pub(super) fn quiet_native_child(&mut self, child: &str) {
        if let Some(child) = self.child_activity.get_mut(child) {
            child.quiet = true;
        }
    }

    /// What a child does in the session that is here now.
    pub(super) fn native_child(&self, child: &str) -> Option<&Activity> {
        let child = self.child_activity.get(child);
        child.filter(|child| child.generation == self.generation)
    }

    /// The user is stopping this child. Until the agent answers, the end of the turn is kept from
    /// the parent, because it depends on the answer what that end means.
    pub(super) fn ask_stop(&mut self, child: &str) -> AskedStop {
        let generation = self.generation;
        let known = self.child_activity.get_mut(child);
        let turn = known.filter(|c| c.generation == generation).map(|known| {
            let turn = known.turn;
            match known.stops.iter_mut().find(|stop| stop.turn == turn) {
                Some(stop) => stop.asked += 1,
                None => known.stops.push(Stop {
                    turn,
                    asked: 1,
                    settled: false,
                    ended: None,
                }),
            }
            turn
        });
        AskedStop {
            child: child.into(),
            generation,
            turn,
        }
    }

    /// The agent took a Stop or refused it. Returns whether the parent has yet to hear that this
    /// turn was stopped. After a refusal, an end that was kept from the parent is news again.
    pub(super) fn answer_stop(&mut self, asked: &AskedStop, taken: bool) -> bool {
        if self.generation != asked.generation {
            return false;
        }
        let Some(child) = self.child_activity.get_mut(&asked.child) else {
            return taken;
        };
        let runs = child.works().then_some(child.turn);
        let of_turn = |stop: &Stop| Some(stop.turn) == asked.turn;
        let Some(at) = child.stops.iter().position(of_turn) else {
            return taken;
        };
        let stop = &mut child.stops[at];
        stop.asked -= 1;
        let news = taken && !stop.settled;
        if taken {
            stop.settled = true;
            stop.ended = None;
        }
        if stop.asked == 0 && (!stop.settled || runs != Some(stop.turn)) {
            let stop = child.stops.remove(at);
            if let Some((status, read)) = stop.ended {
                let id = format!("{}:{}", self.summary.agent_id, asked.child);
                self.unread_children.push((id, turn_result(status), read));
            }
        }
        news
    }

    pub(super) fn observe_child(
        &mut self,
        id: String,
        update: arco_agent_api::ChildThreadState,
    ) -> Option<Observed> {
        if id.is_empty() || id == self.summary.native_id {
            return None;
        }
        let reports = &mut self.child_activity;
        if reports.len() >= 256 && !reports.contains_key(&id) {
            reports.retain(|_, a| {
                a.generation == self.generation
                    && (a.status == Some(ThreadStatus::Running) || !a.stops.is_empty())
            });
            if reports.len() >= 256 {
                return None;
            }
        }
        let previous = reports.get(&id).filter(|a| a.generation == self.generation);
        let model_changed = update.model.as_ref().is_some_and(|m| {
            previous
                .and_then(|p| p.model.as_ref())
                .is_some_and(|prev| prev != m)
        });
        let working = previous.is_some_and(Activity::works);
        let status = update.status.or_else(|| previous?.status);
        let works = matches!(
            status,
            Some(ThreadStatus::Running | ThreadStatus::AwaitingInput)
        );
        let started = works && !working;
        let mut ended = status.filter(|_| {
            working && !works && update.status.is_some() && !previous.is_some_and(|a| a.quiet)
        });
        let turn = previous.map_or(0, |a| a.turn) + u32::from(started);
        let mut stops = previous.map(|a| a.stops.clone()).unwrap_or_default();
        if ended.is_some()
            && let Some(stop) = stops.iter_mut().find(|stop| stop.turn == turn)
        {
            let ended = ended.take().filter(|_| !stop.settled);
            stop.ended = ended.map(|status| (status, self.items.len()));
        }
        stops.retain(|stop| stop.asked > 0 || works && stop.turn == turn);
        let activity = Activity {
            generation: self.generation,
            input: update
                .input
                .unwrap_or_else(|| previous.map(|a| a.input).unwrap_or_default()),
            turn,
            quiet: works && !started && previous.is_some_and(|a| a.quiet),
            stops,
            status,
            model: update.model.or_else(|| previous?.model.clone()),
            effort: update.effort.or_else(|| {
                if model_changed {
                    Some(None)
                } else {
                    previous?.effort.clone()
                }
            }),
            task: update.task.or_else(|| previous?.task.clone()),
        };
        if previous == Some(&activity) {
            return None;
        }
        let key = format!("{}:{id}", self.summary.agent_id);
        let settings_changed = previous.and_then(|a| a.model.as_ref()) != activity.model.as_ref()
            || previous.and_then(|a| a.effort.as_ref()) != activity.effort.as_ref();
        reports.insert(id, activity);
        Some(Observed {
            id: key,
            settings_changed,
            works,
            ended,
        })
    }
}

impl Core {
    /// Only the receiver reported by Codex proves who got a spawn. Display links can be inferred.
    pub(crate) fn live_spawn(
        &self,
        child: &ThreadSummary,
    ) -> Option<(String, Option<i64>, String)> {
        let link = child.parent.as_ref()?;
        let parent = self.sessions.get(&link.thread_id)?;
        let state = parent.state.lock().unwrap();
        if state.summary.agent_id != child.agent_id || state.history_reload_needed {
            return None;
        }
        let mut calls = state.native_children.iter().filter_map(|(id, ids)| {
            // The Codex adapter qualifies native receivers with the harness even for a profile.
            let [receiver] = ids.as_slice() else {
                return None;
            };
            if receiver != &child.id
                && receiver.strip_prefix("codex:") != Some(child.native_id.as_str())
            {
                return None;
            }
            let item = &state.items[*state.by_id.get(id)?];
            let ItemKind::ToolCall(call) = &item.kind else {
                return None;
            };
            (call.kind == ToolKind::Agent
                && call.name.as_deref() == Some("spawnAgent")
                && call.status == ToolStatus::Completed)
                .then_some((call, item.ts))
        });
        let (call, ts) = calls.next()?;
        let prompt = call.input.as_ref()?.as_str()?;
        calls
            .next()
            .is_none()
            .then(|| (call.call_id.clone(), ts, prompt.to_owned()))
    }

    pub(crate) fn overlay_observed(
        &self,
        mut thread: ThreadSummary,
        activity: Option<&Activity>,
    ) -> ThreadSummary {
        if let Some(activity) = activity {
            activity.apply_summary(&mut thread);
        }
        self.overlay(thread)
    }

    pub(crate) fn child_activity(&self, child: &ThreadSummary) -> Option<Activity> {
        let owner = self.child_owner(child)?;
        let state = owner.state.lock().unwrap();
        state
            .child_activity
            .get(&child.native_id)
            .filter(|a| a.generation == state.generation)
            .cloned()
    }

    /// The conversation whose session runs this child: its parent, or for the child of a child the
    /// one at the top, which hears of all of them.
    pub(super) fn child_owner(&self, child: &ThreadSummary) -> Option<Arc<Thread>> {
        let link = child.parent.as_ref()?;
        if child.live
            || link.delegated
            || link.confidence != LinkConfidence::Exact
            || link.thread_id == child.id
        {
            return None;
        }
        let runs = |thread: &Arc<Thread>| {
            let state = thread.state.lock().unwrap();
            state.session.is_some() && state.summary.agent_id == child.agent_id
        };
        if let Some(parent) = self.sessions.get(&link.thread_id).filter(runs) {
            return Some(parent);
        }
        let hears = |thread: &Arc<Thread>| {
            let state = thread.state.lock().unwrap();
            state.child_activity.contains_key(&child.native_id)
        };
        let mut threads = self.sessions.snapshot().into_iter();
        threads.find(|thread| hears(thread) && runs(thread))
    }

    pub(super) async fn inspect_child(&self, child: &ThreadSummary) -> Option<Activity> {
        self.read_child_activity(child, false).await
    }

    pub(super) async fn read_child_activity(
        &self,
        child: &ThreadSummary,
        require_confirmation: bool,
    ) -> Option<Activity> {
        if !crate::history::is_codex(&child.agent_id) {
            return None;
        }
        let parent = self.child_owner(child)?;
        let (session, generation, before) = {
            let state = parent.state.lock().unwrap();
            (
                state.session.clone()?,
                state.generation,
                state.child_activity.get(&child.native_id).cloned(),
            )
        };
        // Reading a child must never start another runtime or delay a history page on a hung one.
        let read = tokio::time::timeout(
            Duration::from_secs(1),
            session.inspect_child(&child.native_id),
        )
        .await
        .ok()
        .flatten();
        let mut state = parent.state.lock().unwrap();
        if state.generation != generation
            || !state
                .session
                .as_ref()
                .is_some_and(|s| Arc::ptr_eq(s, &session))
        {
            return None;
        }
        let current = state
            .child_activity
            .get(&child.native_id)
            .filter(|a| a.generation == generation);
        if current != before.as_ref() || read.is_none() {
            if require_confirmation {
                let mut result = current.cloned()?;
                result.input = result.input.min(read?.input?);
                return Some(result);
            }
            return current.cloned();
        }
        let observed = state.observe_child(child.native_id.clone(), read?);
        let activity = state.child_activity.get(&child.native_id).cloned();
        drop(state);
        // The event that reports the same end changes nothing any more, so the parent hears now.
        if let Some(observed) = observed
            && let Some(status) = observed.ended
        {
            parent.native_child_ended(observed.id, status);
        }
        activity
    }

    /// Returns false for a child that no list shows yet.
    pub(super) fn publish_child_activity(&self, id: &str, settings_changed: bool) -> bool {
        let summary = match self.store.get(id) {
            Ok(Some(summary)) => summary,
            unknown => return unknown.is_err(),
        };
        if self.thread_purged(id) {
            return true;
        }
        let Some(child) = self.sessions.get(id) else {
            let thread = self.overlay_with_live(summary);
            self.publish(ServerEvent::ThreadsUpserted {
                threads: vec![thread],
            });
            return true;
        };
        let cached = settings_changed.then(|| self.cached_thread_options(&summary).0.options);
        let (mut state, activity) = child.state_for_summary(self, Some(&summary));
        let Some(activity) = activity else {
            return true;
        };
        activity.apply_input(&mut state.summary);
        // Order the summary and catalogue broadcasts with concurrent edits to the child.
        let thread = self.overlay_observed(summary, Some(&activity));
        state.emit(
            self,
            ThreadEvent::Summary {
                thread: thread.clone(),
            },
        );
        if let Some(mut options) = cached {
            activity.apply_options(&mut options);
            state.emit(self, ThreadEvent::Options { options });
        }
        self.publish(ServerEvent::ThreadsUpserted {
            threads: vec![thread],
        });
        true
    }

    /// Lists a child as soon as its agent has started it. The next scan of the agent's store, which
    /// brings the rest, can be half a minute away.
    pub(super) fn list_new_child(self: &Arc<Self>, owner: &Thread, id: String) {
        let Some(session) = owner.session() else {
            return;
        };
        let core = self.clone();
        tokio::spawn(async move {
            let Some((agent, native)) = id.split_once(':') else {
                return;
            };
            if let Some(record) = session.child_record(native).await
                && let Err(error) = core.list_child(agent, record).await
            {
                core.home
                    .log(&format!("Listing the new child {id}: {error}"));
            }
        });
    }
}
