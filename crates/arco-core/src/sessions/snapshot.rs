use super::{
    Arc, AsyncMutex, Core, Mutex, ServerEvent, Session, Thread, ThreadStatus, ThreadSummary,
    Timeline, live_index,
};

impl Thread {
    pub(crate) fn events_after(&self, seq: u64) -> Option<Vec<Arc<ServerEvent>>> {
        let state = self.state.lock().unwrap();
        let count = state.seq.saturating_sub(seq) as usize;
        let start = state.events.len().checked_sub(count)?;
        Some(state.events.iter().skip(start).cloned().collect())
    }

    pub(super) fn new(core: &Arc<Core>, state: Timeline) -> Self {
        Self {
            operations: AsyncMutex::new(()),
            route_gate: Default::default(),
            changed_access: Default::default(),
            reservation: Default::default(),
            cancel_route: tokio::sync::watch::channel(0).0,
            state: Mutex::new(state),
            core: Arc::downgrade(core),
            index_writer: Mutex::new(live_index::Cache::default()),
            raw_generation: Arc::new(Mutex::new(0)),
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

    pub(crate) fn live_overlay_into(&self, summary: &mut ThreadSummary) {
        let state = self.state.lock().unwrap();
        let live = &state.summary;
        if state.session.is_some() || live.status != ThreadStatus::Idle {
            summary.live = live.live;
            summary.status = live.status;
            summary
                .unseen_failure_id
                .clone_from(&live.unseen_failure_id);
            if live.model.is_some() {
                summary.model.clone_from(&live.model);
            }
            summary.updated_at = summary.updated_at.max(live.updated_at);
        }
    }
}
