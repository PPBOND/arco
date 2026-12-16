use crate::{Command, Conversation, hot_sessions, timeline::Timeline};
use std::time::Instant;

#[cfg(test)]
#[path = "session_navigation_tests.rs"]
mod tests;

impl Conversation {
    pub(crate) fn sync_subscriptions(&self) {
        let mut ids = Vec::with_capacity(self.recent.ids().size_hint().0 + 2);
        ids.extend(self.recent.ids().map(str::to_owned));
        for id in [&self.selected, &self.child.id] {
            if !id.is_empty() && !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        self.request(Command::Subscriptions(ids));
    }

    pub(crate) fn expire_sessions(&mut self) {
        if !self.recent.expire(Instant::now()).is_empty() {
            self.sync_subscriptions();
        }
    }

    pub(crate) fn retain_current_session(&mut self) {
        if self.selected.is_empty()
            || !self.snapshot_ready
            || self.opening
            || self.loading
            || self.history.active(crate::history_load::Lane::Main)
            || !self.pending.is_empty()
        {
            return;
        }
        let mut state = hot_sessions::State {
            timeline: std::mem::take(&mut self.timeline),
            thread: self.product.thread.take(),
            options: std::mem::take(&mut self.product.options),
            commands: std::mem::take(&mut self.product.commands),
            queue: std::mem::take(&mut self.product.queue),
            usage: std::mem::take(&mut self.product.usage),
            seq: self.seq,
            snapshot_seq: self.snapshot_seq,
            history_before: self.history_before,
            has_more: self.has_more,
            tool_loads: std::mem::take(&mut self.product.tools.loads),
            tool_disclosures: std::mem::take(&mut self.product.tools.disclosures),
            dirty: None,
            tail_anchor: None,
        };
        let anchor = self.bookmarks.get(&self.selected).copied();
        if self.recent.compact(&mut state, anchor).is_none() {
            return;
        }
        self.recent
            .put(self.selected.clone(), state, Instant::now());
    }

    pub(crate) fn clear_session_snapshot(&mut self) {
        self.timeline = Timeline::default();
        self.product.replace_options(Vec::new());
        self.product.commands.clear();
        self.product.queue.clear();
        self.product.usage = Default::default();
        self.product.tools.loads.clear();
        self.product.tools.disclosures.clear();
        self.seq = 0;
        self.snapshot_seq = 0;
        self.history_before = None;
        self.has_more = false;
        self.snapshot_ready = false;
    }

    pub(crate) fn restore_session(&mut self, state: hot_sessions::State) {
        self.timeline = state.timeline;
        if self.product.thread.is_none() {
            self.product.thread = state.thread;
        }
        self.product.replace_options(state.options);
        self.product.commands = state.commands;
        self.product.queue = state.queue;
        self.product.usage = state.usage;
        self.product.tools.loads = state.tool_loads;
        self.product.tools.disclosures = state.tool_disclosures;
        self.seq = state.seq;
        self.snapshot_seq = state.snapshot_seq;
        self.history_before = state.history_before;
        self.has_more = state.has_more;
        self.snapshot_ready = state.dirty.is_none();
    }
}
