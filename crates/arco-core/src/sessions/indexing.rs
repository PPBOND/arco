use super::last_turn::{forget_outdated, prompted_at};
use super::{
    Arc, INDEX_TEXT_IDLE, ItemKind, Result, Sessions, Thread, ThreadEvent, ThreadSummary, Timeline,
    ToolKind, ToolStatus, Transcript,
};

impl Sessions {
    /// Marks running commands for another look at their processes. A script that prints nothing
    /// until it ends gives no other chance to see the agent it started.
    pub(crate) fn observe_launches(&self) -> bool {
        const RECENT_ITEMS: usize = 256;
        let mut found = false;
        for thread in self.snapshot() {
            let mut state = thread.state.lock().unwrap();
            if state.session.is_none() {
                continue;
            }
            let running: Vec<_> = state
                .items
                .iter()
                .enumerate()
                .rev()
                .take(RECENT_ITEMS)
                .filter(|(_, item)| {
                    matches!(&item.kind, ItemKind::ToolCall(call)
                        if call.kind == ToolKind::Execute && call.status == ToolStatus::InProgress)
                })
                .map(|(index, _)| index)
                .collect();
            for index in running {
                state.index_pending.item(index, true);
                found = true;
            }
        }
        found
    }
}

impl Thread {
    pub(crate) fn flush_index(&self, force: bool) -> Result<crate::storage::Changes> {
        // This lock belongs to blocking writers. Session event and UI paths never acquire it.
        let Some(core) = self.core.upgrade() else {
            return Ok(Default::default());
        };
        let mut cache = self.index_writer.lock().unwrap();
        let (summary, revision, body, summary_changed, options) = {
            let state = self.state.lock().unwrap();
            if core.thread_purged(&state.summary.id) {
                return Ok(Default::default());
            }
            if !state.index_pending.any() {
                return Ok(Default::default());
            }
            let ready = state.index_pending.body_ready(force, INDEX_TEXT_IDLE);
            let body = if ready {
                Some(cache.snapshot(
                    state.index_source,
                    state.paged_history,
                    state.summary.updated_at,
                    &state.items,
                    &state.native_children,
                    &state.index_pending,
                ))
            } else {
                None
            };
            let options = state
                .index_pending
                .options
                .is_some()
                .then(|| state.options.clone());
            (
                state.summary.clone(),
                state.index_pending.revision,
                body,
                state.index_pending.summary.is_some(),
                options,
            )
        };
        Self::store_options(options, &core, &summary)?;
        let wrote_body = body.is_some();
        let changes = if let Some(body) = body {
            let mut delta = body.project(&summary)?;
            if delta.calls.iter().any(crate::links::Call::awaiting_process)
                && let Some(session) = self.session()
            {
                let registry = core.registry();
                let mut processes = session.child_launches();
                processes.retain_mut(|(name, _)| {
                    match name.as_str() {
                        "agy" => *name = "antigravity".into(),
                        "kiro-cli" => *name = "kiro".into(),
                        _ => {}
                    }
                    registry.all().any(|agent| agent.id() == name)
                });
                for call in delta.calls.iter_mut().filter(|c| c.awaiting_process()) {
                    call.observe_processes(&processes);
                }
            }
            core.store
                .index_live(&summary, &delta, &core.index_title(&summary))?
        } else {
            if summary_changed {
                core.store.attached(&summary, &core.index_title(&summary))?;
            }
            Default::default()
        };
        self.commit_revision(revision, wrote_body, core, cache);
        Ok(changes)
    }

    fn store_options(
        options: Option<Vec<arco_proto::ConfigOption>>,
        core: &Arc<crate::service::Core>,
        summary: &arco_proto::ThreadSummary,
    ) -> Result<()> {
        if let Some(options) = options {
            core.store.set_thread_options(
                &summary.id,
                core.detected_options_version(&summary.agent_id),
                &options,
            )?;
        }
        Ok(())
    }

    fn commit_revision(
        &self,
        revision: u64,
        wrote_body: bool,
        core: Arc<crate::service::Core>,
        mut cache: std::sync::MutexGuard<'_, crate::live_index::Cache>,
    ) {
        let mut state = self.state.lock().unwrap();
        state.index_pending.committed(revision, wrote_body);
        if state.index_pending.any() {
            core.index_requested.notify_one();
        }
        drop(state);
        if wrote_body {
            cache.committed();
        }
    }

    pub(crate) fn index_readiness(&self) -> (bool, bool) {
        let state = self.state.lock().unwrap();
        (
            state.index_pending.summary.is_some()
                || state.index_pending.options.is_some()
                || state.index_pending.body_ready(false, INDEX_TEXT_IDLE),
            state.index_pending.has_tail(),
        )
    }

    pub(crate) fn refresh_history(&self, mut summary: ThreadSummary, mut transcript: Transcript) {
        let core = self.core();
        let Ok(children) = core.store.children(&summary.id) else {
            return;
        };
        let (mut state, activity) = self.state_for_summary(&core, Some(&summary));
        if state.session.is_some()
            || state.index_pending.has_body()
            || state.history_reload_needed
            || state.store_behind(&transcript)
        {
            return;
        }
        state.set_children(children);
        if summary.created_at.is_none() {
            summary.created_at = state.summary.created_at;
        }
        let ended = activity.as_ref().is_some_and(|child| !child.works());
        state.settle_passed_on(&core, &transcript, ended);
        let old = state.summary.clone();
        state.status = summary.status;
        if let Some(report) = &activity {
            report.apply_input(&mut summary);
        }
        // The index may still have to learn how the last turn ended, or that the user saw it.
        summary.last_turn.clone_from(&old.last_turn);
        summary.unseen_failure_id.clone_from(&old.unseen_failure_id);
        if forget_outdated(&mut summary, prompted_at(&transcript.items)) {
            state.status = summary.status;
        }
        state.summary = summary;
        if std::mem::take(&mut state.paged_history) || (transcript.store_ids && state.session_items)
        {
            state.rebuild(transcript);
            let thread = core.overlay_observed(state.summary.clone(), activity.as_ref());
            state.emit(&core, ThreadEvent::Summary { thread });
            return;
        }
        // Native indexing has replaced the stored rows. Reconcile IDs from the full
        // timeline on the next live write, including aliases reused by merge_history.
        state.index_source += 1;
        let changes = if state.unconfirmed {
            state.confirm(transcript)
        } else {
            if state.following.is_some() {
                // The rows that its session told stay in the form in which they show.
                transcript
                    .items
                    .retain(|draft| !state.is_complete(&draft.id));
            }
            Some(state.absorb(transcript))
        };
        let rebuilt = changes.is_none();
        for event in changes.unwrap_or_default() {
            state.emit(&core, event);
        }
        if rebuilt || state.summary != old {
            let thread = core.overlay_observed(state.summary.clone(), activity.as_ref());
            state.emit(&core, ThreadEvent::Summary { thread });
        }
    }

    pub(crate) fn refresh_links(&self, summary: &ThreadSummary) {
        let core = self.core();
        let Ok(children) = core.store.children(&summary.id) else {
            return;
        };
        let (mut state, activity) = self.state_for_summary(&core, Some(summary));
        let summary_changed = state.summary.parent != summary.parent
            || state.summary.child_count != summary.child_count
            || state.summary.internal != summary.internal
            || state.summary.archived != summary.archived;
        state.summary.archived = summary.archived;
        state.summary.parent.clone_from(&summary.parent);
        state.summary.child_count = summary.child_count;
        state.summary.internal = summary.internal;
        if summary_changed {
            let thread = core.overlay_observed(state.summary.clone(), activity.as_ref());
            state.emit(&core, ThreadEvent::Summary { thread });
        }
        let previous = std::mem::take(&mut state.children);
        state.set_children(children);
        if previous == state.children {
            return;
        }
        let Timeline {
            items, children, ..
        } = &mut *state;
        let updated: Vec<_> = Arc::make_mut(items)
            .iter_mut()
            .filter_map(|item| {
                let ItemKind::ToolCall(call) = &mut item.kind else {
                    return None;
                };
                let current = children
                    .get(&call.call_id)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                if current == call.child_thread_ids {
                    return None;
                }
                call.child_thread_ids = current.to_vec();
                Some(item.clone())
            })
            .collect();
        for item in updated {
            state.emit(&core, ThreadEvent::ItemUpdated { item });
        }
    }
}
