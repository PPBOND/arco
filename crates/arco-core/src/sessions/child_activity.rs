use super::*;

/// Codex reports these values on the parent when it creates a native worker.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Activity {
    generation: u64,
    pub(super) direct_input: bool,
    status: Option<ThreadStatus>,
    model: Option<String>,
    effort: Option<Option<String>>,
}

impl Activity {
    pub(crate) fn apply_summary(&self, thread: &mut ThreadSummary) {
        thread.resumable = self.direct_input;
        thread.can_accept_direct_input = Some(self.direct_input);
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
        self.child_activity.values().any(|child| {
            child.generation == self.generation
                && matches!(
                    child.status,
                    Some(ThreadStatus::Running | ThreadStatus::AwaitingInput)
                )
        })
    }

    pub(super) fn observe_child(
        &mut self,
        id: String,
        update: arco_agent_api::ChildThreadState,
    ) -> Option<(String, bool)> {
        if id.is_empty() || id == self.summary.native_id {
            return None;
        }
        let reports = &mut self.child_activity;
        if reports.len() >= 256 && !reports.contains_key(&id) {
            reports.retain(|_, a| {
                a.generation == self.generation && a.status == Some(ThreadStatus::Running)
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
        let activity = Activity {
            generation: self.generation,
            direct_input: update
                .direct_input
                .unwrap_or_else(|| previous.is_some_and(|a| a.direct_input)),
            status: update.status.or_else(|| previous?.status),
            model: update.model.or_else(|| previous?.model.clone()),
            effort: update.effort.or_else(|| {
                if model_changed {
                    Some(None)
                } else {
                    previous?.effort.clone()
                }
            }),
        };
        if previous == Some(&activity) {
            return None;
        }
        let key = format!("{}:{id}", self.summary.agent_id);
        let settings_changed = previous.and_then(|a| a.model.as_ref()) != activity.model.as_ref()
            || previous.and_then(|a| a.effort.as_ref()) != activity.effort.as_ref();
        reports.insert(id, activity);
        Some((key, settings_changed))
    }
}

impl Core {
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
        let link = child.parent.as_ref()?;
        if child.live
            || link.delegated
            || link.confidence != LinkConfidence::Exact
            || link.thread_id == child.id
        {
            return None;
        }
        let parent = self.sessions.get(&link.thread_id)?;
        let state = parent.state.lock().unwrap();
        if state.session.is_none() || state.summary.agent_id != child.agent_id {
            return None;
        }
        state
            .child_activity
            .get(&child.native_id)
            .filter(|a| a.generation == state.generation)
            .cloned()
    }

    pub(super) async fn inspect_child(&self, child: &ThreadSummary) -> Option<Activity> {
        self.read_child_activity(child, false).await
    }

    pub(super) async fn read_child_activity(
        &self,
        child: &ThreadSummary,
        require_confirmation: bool,
    ) -> Option<Activity> {
        let link = child.parent.as_ref()?;
        if child.live
            || link.delegated
            || link.confidence != LinkConfidence::Exact
            || !crate::history::is_codex(&child.agent_id)
        {
            return None;
        }
        let parent = self.sessions.get(&link.thread_id)?;
        let (session, generation, before) = {
            let state = parent.state.lock().unwrap();
            if state.summary.agent_id != child.agent_id {
                return None;
            }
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
                result.direct_input &= read?.direct_input == Some(true);
                return Some(result);
            }
            return current.cloned();
        }
        state.observe_child(child.native_id.clone(), read?);
        state.child_activity.get(&child.native_id).cloned()
    }

    pub(super) fn publish_child_activity(&self, id: &str, settings_changed: bool) {
        let Ok(Some(summary)) = self.store.get(id) else {
            return;
        };
        if self.thread_purged(id) {
            return;
        }
        let Some(child) = self.sessions.get(id) else {
            let thread = self.overlay_with_live(summary);
            self.publish(ServerEvent::ThreadsUpserted {
                threads: vec![thread],
            });
            return;
        };
        let cached = settings_changed.then(|| self.cached_thread_options(&summary).0.options);
        let (mut state, activity) = child.state_for_summary(self, Some(&summary));
        let Some(activity) = activity else { return };
        state.summary.resumable = activity.direct_input;
        state.summary.can_accept_direct_input = Some(activity.direct_input);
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
    }
}
