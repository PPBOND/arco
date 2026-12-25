use crate::{Command, Conversation, hot_sessions, timeline::Timeline};
use std::time::Instant;

#[cfg(test)]
#[path = "session_navigation_tests.rs"]
mod tests;

// Move the cached state directly. Never copy timelines or keep an extra
// snapshot for a refresh of the current conversation.
#[allow(clippy::large_enum_variant)]
enum Restore {
    Current,
    Cold,
    Cached(hot_sessions::State),
}

impl Conversation {
    pub(super) fn reopen(&mut self) {
        self.activate_thread(self.selected.clone(), true);
    }

    pub(super) fn open(&mut self, id: String) {
        self.activate_thread(id, false);
    }

    pub(super) fn activate_thread(&mut self, id: String, refresh: bool) {
        if id.is_empty() {
            return;
        }
        if !refresh {
            self.product.workflows.page = None;
            self.restoring_thread = false;
        }
        if !refresh && id == self.selected && (self.snapshot_ready || self.opening) {
            self.product.settings_page = None;
            return;
        }
        if !refresh && self.go_to_open(&id) {
            return;
        }
        // The sidebar keeps the rows of every open conversation in place.
        self.product.sidebar.dirty |= self.split.many();
        let source = self.leave_thread(id);
        self.restore_thread(source);
        self.pinned = None;
        self.invalidate_completions();
        self.sync_subscriptions();
        if self.opening {
            self.request(Command::Open(self.generation, self.selected.clone()));
        } else if self.product.connected
            && self.product.options.is_empty()
            && self
                .product
                .thread
                .as_ref()
                .is_some_and(|t| t.resumable || t.live)
        {
            self.load_options(false);
        }
    }

    fn restore_thread(&mut self, source: Restore) {
        self.product.continuity.inactive_route = None;
        if self
            .core
            .upgrade()
            .is_some_and(|core| core.may_be_managed(&self.selected))
        {
            self.request_past();
            self.rpc(
                "conversations.activeMember",
                serde_json::json!({"threadId":self.selected}),
                crate::application::Pending::ActiveMember(self.selected.clone(), self.generation),
            );
        }
        self.product.thread = self
            .product
            .catalogue
            .ids
            .get(&self.selected)
            .and_then(|&at| self.catalog.get(at))
            .cloned();
        self.opening = true;
        self.restore = match source {
            Restore::Current => self.bookmarks.get(&self.selected).copied(),
            Restore::Cold => {
                self.bookmarks.remove(&self.selected);
                self.clear_session_snapshot();
                None
            }
            Restore::Cached(state) => {
                self.bookmarks.remove(&self.selected);
                self.opening = state.dirty.is_some();
                let anchor = state.tail_anchor.filter(|_| !self.opening);
                self.restore_session(state);
                anchor
            }
        };
        self.timeline
            .projection
            .set_running(crate::work_projection::at_work(
                self.product.thread.as_ref(),
            ));
        self.open_error = None;
        self.history.show_loading_at = (self.opening && self.timeline.oldest.is_none())
            .then(|| Instant::now() + std::time::Duration::from_millis(120));
        if self.opening {
            self.snapshot_ready = false;
            self.seq = 0;
            self.snapshot_seq = 0;
            self.history_before = None;
            self.has_more = false;
        }
        self.loading = false;
        self.pending.clear();
        if self.product.connected {
            self.status.clear();
        }
    }

    fn leave_thread(&mut self, id: String) -> Restore {
        let source = if id != self.selected {
            self.park_side_chat();
            self.resume_side_chat(&id);
            self.reset_child();
            self.workspace.open = false;
            let (cached, _) = self.recent.take(&id, Instant::now());
            self.retain_current_session();
            cached.map_or(Restore::Cold, Restore::Cached)
        } else {
            Restore::Current
        };
        self.cancel_main_history();
        self.close_find();
        self.product.finder.results = Default::default();
        #[cfg(windows)]
        self.cancel_voice();
        self.product.settings_page = None;
        if self.product.host.visible {
            self.clear_unread(&id);
        }
        #[cfg(windows)]
        if let Some(shell) = &self.shell {
            shell.remove_notification(&id);
        }
        self.generation += 1;
        self.arrivals.clear();
        self.product.tools.raw.clear();
        self.product.new_thread_open = false;
        self.product.leave_child_draft();
        self.selected = id;
        self.product.continuity.past = Default::default();
        source
    }

    pub(super) fn fail_open(&mut self, message: &str) {
        self.cancel_main_history();
        if std::mem::take(&mut self.opening) {
            self.open_error = Some(message.to_owned());
            self.pending.clear();
        }
    }

    pub(crate) fn sync_subscriptions(&self) {
        let mut ids = Vec::with_capacity(self.recent.ids().size_hint().0 + 2);
        ids.extend(self.recent.ids().map(str::to_owned));
        // Unsubscribing also closes the server-side chat for that thread.
        for id in [&self.selected, &self.child.id]
            .into_iter()
            .chain(self.split.threads())
            .chain(self.product.side_questions.background_threads())
        {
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
            || self.history.active(crate::history_load::Lane::Main)
            || !self.pending.is_empty()
        {
            return;
        }
        let mut state = hot_sessions::State {
            timeline: {
                self.timeline.settle();
                std::mem::take(&mut self.timeline)
            },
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
