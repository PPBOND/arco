use super::{
    Arc, AsyncMutex, Core, Mutex, ServerEvent, Session, Thread, ThreadStatus, ThreadSummary,
    Timeline, live_index,
};

/// Routing and receipts need a consistent cursor, not a copy of the last message and catalogue.
pub(crate) struct ThreadHeader {
    pub thread: ThreadSummary,
    pub queued: bool,
    pub seq: u64,
    pub next_ordinal: u64,
    pub last_turn: Option<arco_proto::TokenUsage>,
}

impl Thread {
    pub(crate) fn header(&self) -> ThreadHeader {
        let mut state = self.state.lock().unwrap();
        state.last_access = std::time::Instant::now();
        ThreadHeader {
            thread: self.core().overlay(state.summary.clone()),
            queued: !state.queue.is_empty(),
            seq: state.seq,
            next_ordinal: state
                .items
                .last()
                .map_or(0, |i| i.ordinal.saturating_add(1)),
            last_turn: state.usage.last_turn.clone(),
        }
    }

    #[cfg(test)]
    pub(crate) fn subscriber_count(&self) -> usize {
        self.state.lock().unwrap().subscribers
    }

    pub(crate) fn add_subscriber(&self) {
        self.state.lock().unwrap().subscribers += 1;
    }
    pub(crate) fn remove_subscriber(&self) {
        let mut state = self.state.lock().unwrap();
        state.subscribers -= 1;
        if state.subscribers == 0
            && let Some(core) = self.core.upgrade()
        {
            state.stop_following(&core);
        }
    }
    pub(crate) fn events_after(&self, seq: u64) -> Option<Vec<Arc<ServerEvent>>> {
        let state = self.state.lock().unwrap();
        let count = state.seq.saturating_sub(seq) as usize;
        state.events.last(count)
    }

    pub(super) fn new(core: &Arc<Core>, state: Timeline) -> Self {
        Self {
            operations: AsyncMutex::new(()),
            route_gate: Default::default(),
            reservation: Default::default(),
            cancel_route: tokio::sync::watch::channel(0).0,
            state: Mutex::new(state),
            core: Arc::downgrade(core),
            index_writer: Mutex::new(live_index::Cache::default()),
            raw_save: Default::default(),
        }
    }

    pub(super) fn core(&self) -> Arc<Core> {
        self.core
            .upgrade()
            .expect("core outlives thread operations")
    }

    pub(crate) fn is_live(&self) -> bool {
        self.state.lock().unwrap().session.is_some()
    }

    pub(crate) fn live_options(&self) -> Option<Vec<arco_proto::ConfigOption>> {
        self.session()?.current_options()
    }

    pub(super) fn session(&self) -> Option<Arc<dyn Session>> {
        self.state.lock().unwrap().session.clone()
    }

    pub(crate) fn updated_at(&self) -> i64 {
        self.state.lock().unwrap().summary.updated_at
    }

    pub(crate) fn defers_history_index(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.session.is_some() || state.history_reload_needed || state.index_pending.has_body()
    }

    pub(crate) fn handoff_revision(&self) -> Option<(u64, u64, u64, u64, usize)> {
        let state = self.state.lock().unwrap();
        (!state.paged_history && !state.history_reload_needed).then_some((
            state.generation,
            state.seq,
            state.index_source,
            state.history_since,
            state.items.len(),
        ))
    }
    pub(crate) fn history_reload_needed(&self) -> bool {
        self.state.lock().unwrap().history_reload_needed
    }

    /// The caller materializes this conversation before freezing its submitted history.
    pub(crate) fn workflow_history(&self) -> Arc<Vec<arco_proto::Item>> {
        self.state.lock().unwrap().items.clone()
    }

    pub(crate) fn workflow_cursor(&self) -> arco_agent_api::Result<usize> {
        let state = self.state.lock().unwrap();
        let queued = !state.queue.is_empty() && !state.queue_rests;
        if state.active() || state.has_native_requests() || queued {
            return Err(crate::conversation::busy());
        }
        Ok(state.items.len())
    }

    /// The agent the session belongs to.
    pub(crate) fn workflow_agent(&self) -> String {
        self.state.lock().unwrap().summary.agent_id.clone()
    }

    /// Register and read under one lock. A fast turn can finish before start/send returns.
    pub(crate) fn workflow_progress(
        &self,
        first: usize,
        wake: &Arc<tokio::sync::Notify>,
    ) -> (ThreadStatus, Option<String>, Option<arco_proto::TokenUsage>) {
        use arco_proto::{ItemKind, StopReason};
        let mut state = self.state.lock().unwrap();
        state.workflow_waiter = Arc::downgrade(wake);
        let status = state.summary.status;
        let Some(items) = state.items.get(first..) else {
            return (ThreadStatus::Error, None, None);
        };
        // Later user turns may already have finished by the time the waiter runs.
        let Some(at) = items
            .iter()
            .position(|item| matches!(item.kind, ItemKind::TurnEnd { .. }))
        else {
            return (status, None, None);
        };
        let end = &items[at];
        if !state.confirmed_turn_ends.contains(&end.id) {
            return (status, None, None);
        }
        let ItemKind::TurnEnd {
            stop_reason: StopReason::EndTurn,
            usage,
            ..
        } = &end.kind
        else {
            return (ThreadStatus::Error, None, None);
        };
        // Claude's end event carries the assistant UUID, while messages use the request ID.
        let match_turn =
            !crate::history::is_claude(&state.summary.agent_id) && end.turn_id.is_some();
        let answer = items[..at]
            .iter()
            .rev()
            .filter(|i| !match_turn || i.turn_id == end.turn_id)
            .find_map(|i| match &i.kind {
                ItemKind::AgentMessage {
                    text,
                    streaming: false,
                } if !text.trim().is_empty() => Some(text.clone()),
                _ => None,
            });
        (status, Some(answer.unwrap_or_default()), usage.clone())
    }

    /// Every final answer of the confirmed turn after `first`, in order. Only the assistant's
    /// finished messages count: no reasoning, tool output or streaming text. A team's plan is read
    /// from these, because a direct answer and its plan may come as two messages of one turn.
    pub(crate) fn workflow_turn(&self, first: usize) -> String {
        use arco_proto::ItemKind;
        let state = self.state.lock().unwrap();
        let Some(items) = state.items.get(first..) else {
            return String::new();
        };
        let Some(at) = items
            .iter()
            .position(|item| matches!(item.kind, ItemKind::TurnEnd { .. }))
        else {
            return String::new();
        };
        let end = &items[at];
        if !state.confirmed_turn_ends.contains(&end.id) {
            return String::new();
        }
        let match_turn =
            !crate::history::is_claude(&state.summary.agent_id) && end.turn_id.is_some();
        items[..at]
            .iter()
            .filter(|i| !match_turn || i.turn_id == end.turn_id)
            .filter_map(|i| match &i.kind {
                ItemKind::AgentMessage {
                    text,
                    streaming: false,
                } if !text.trim().is_empty() => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub(crate) fn live_overlay_into(&self, summary: &mut ThreadSummary) {
        let state = self.state.lock().unwrap();
        let live = &state.summary;
        // The index can still be about to write how the last turn ended.
        let ahead = summary.last_turn != live.last_turn;
        if state.session.is_some() || live.status != ThreadStatus::Idle || ahead {
            summary.live = live.live;
            if state.session.is_some() {
                summary.resumable = live.resumable;
                summary.can_accept_direct_input = live.can_accept_direct_input;
                summary.parent_led = live.parent_led;
            }
            summary.status = live.status;
            summary.after_answer.clone_from(&live.after_answer);
            if live.parent.as_ref().is_some_and(|p| p.delegated) {
                summary.preview.clone_from(&live.preview);
            }
            summary
                .unseen_failure_id
                .clone_from(&live.unseen_failure_id);
            summary.last_turn.clone_from(&live.last_turn);
            if live.model.is_some() {
                summary.model.clone_from(&live.model);
            }
            summary.updated_at = summary.updated_at.max(live.updated_at);
        }
    }
}
