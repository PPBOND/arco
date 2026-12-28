use crate::{
    Command, Conversation,
    application::{Pending, ToolLoad},
    hot_sessions,
    timeline::Timeline,
};
use std::{collections::HashSet, time::Instant};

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
            self.product.usage_board.open = false;
            self.product.workflows.page = None;
            self.product.settings_page = None;
            self.restoring_thread = false;
            if id == self.selected && (self.snapshot_ready || self.opening) {
                return;
            }
            if self.go_to_open(&id) {
                return;
            }
            if self.product.host.visible {
                self.clear_unread(&id);
            }
            #[cfg(windows)]
            if let Some(shell) = &self.shell {
                shell.remove_notification(&id);
            }
        }
        // The sidebar keeps the rows of every open conversation in place.
        self.product.sidebar.dirty |= self.split.many();
        let source = self.leave_thread(id);
        self.restore_thread(source);
        self.invalidate_completions();
        self.sync_subscriptions();
        if self.opening {
            // A reader who went back stays there if the page reaches what is already here.
            let back = self.timeline.oldest.is_some() && !self.timeline.provisional;
            let back = back && self.bookmarks.contains_key(&self.selected);
            let open = if back { Command::Reopen } else { Command::Open };
            self.request(open(self.generation, self.selected.clone()));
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
        let again = matches!(source, Restore::Current);
        if !again {
            self.product.continuity.inactive_route = None;
        }
        self.restore_source(source);
        let core = self.core.upgrade();
        let managed = core.as_ref().map(|c| c.may_be_managed(&self.selected));
        // Whether a conversation of another computer has earlier sessions, only that one knows.
        if managed.unwrap_or_else(|| self.remote_files())
            && (self.lacks_past() || !again && !self.past_is_current())
        {
            self.request_past();
        }
        if managed == Some(true) {
            self.rpc(
                "conversations.activeMember",
                serde_json::json!({"threadId":self.selected}),
                Pending::ActiveMember(self.selected.clone(), self.generation),
            );
        }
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
            if self.timeline.oldest.is_none() {
                self.history_before = None;
                self.has_more = false;
            }
        }
        self.loading = false;
        if self.product.connected {
            self.status.clear();
        }
    }

    /// Puts back what is kept of the conversation, and where its reader was. It opens at the newest
    /// message, unless they were in an earlier session.
    fn restore_source(&mut self, source: Restore) {
        // An open reply can be newer than the catalogue, or outside its loaded pages.
        let thread = self.product.thread.as_ref();
        if thread.is_none_or(|t| t.id != self.selected) {
            self.product.thread = self
                .product
                .catalogue
                .ids
                .get(&self.selected)
                .and_then(|&at| self.catalog.get(at))
                .cloned();
        }
        self.opening = true;
        let anchor = match source {
            Restore::Current => {
                // The list holds what it shows.
                if self.timeline.oldest.is_none() {
                    self.restore = self.bookmarks.get(&self.selected).copied();
                }
                return;
            }
            Restore::Cold => {
                self.clear_session_snapshot();
                None
            }
            Restore::Cached(state) => {
                self.opening = state.dirty.is_some();
                let anchor = state.tail_anchor.filter(|_| !self.opening);
                self.restore_session(state);
                anchor
            }
        };
        // A switch or retry can interrupt the read before the earlier session is on screen.
        self.restore = match self.bookmarks.get(&self.selected) {
            Some(place) if place.is_past() => Some(*place),
            Some(_) => {
                self.bookmarks.remove(&self.selected);
                anchor
            }
            None => anchor,
        };
    }

    fn leave_thread(&mut self, id: String) -> Restore {
        let switching = id != self.selected;
        let source = if switching {
            self.park_side_chat();
            self.resume_side_chat(&id);
            self.workspace.open = false;
            let (cached, _) = self.recent.take(&id, Instant::now());
            self.retain_current_session();
            self.reset_child();
            cached.map_or(Restore::Cold, Restore::Cached)
        } else {
            Restore::Current
        };
        self.cancel_main_history();
        if !switching && self.search_jump.is_some() {
            // The new snapshot resolves the same item. Ignore the old lookup's reply or error.
            self.supersede_fetch("search-item");
        } else {
            self.close_find();
            self.product.finder.results = Default::default();
        }
        #[cfg(windows)]
        self.cancel_voice();
        self.generation += 1;
        if switching {
            self.view = self.generation;
        }
        self.behind = false;
        self.arrivals.clear();
        self.product.tools.raw.clear();
        self.product.new_thread_open = false;
        self.product.leave_child_draft();
        self.selected = id;
        source
    }

    pub(super) fn fail_open(&mut self, message: &str) {
        self.cancel_main_history();
        self.loading = false;
        if !std::mem::take(&mut self.opening) {
            return;
        }
        // Only an empty timeline shows the error page. Otherwise let the status toast through.
        if self.timeline.oldest.is_none() {
            self.open_error = Some(message.to_owned());
        } else if !self.product.tools.loads.is_empty() {
            // The rows stay. Only tool reads started during this refresh can still finish.
            let current: HashSet<_> = self
                .product
                .pending
                .values()
                .filter_map(|request| match request {
                    Pending::Tool { generation, id, .. } if *generation == self.generation => {
                        Some(id.as_str())
                    }
                    _ => None,
                })
                .collect();
            self.product.tools.loads.retain(|id, load| {
                matches!(load, ToolLoad::Failed(_)) || current.contains(id.as_str())
            });
        }
    }

    pub(crate) fn sync_subscriptions(&self) {
        let recent = self.recent.ids();
        // Unsubscribing also closes the server-side chat for that thread.
        let others = [&self.selected, &self.child.id]
            .into_iter()
            .chain(self.split.threads())
            .chain(self.product.side_questions.background_threads());
        let mut ids = Vec::with_capacity(recent.size_hint().0 + others.size_hint().0);
        ids.extend(recent.map(str::to_owned));
        for id in others {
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
            past: std::mem::take(&mut self.product.continuity.past).put_away(),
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
            tail: None,
        };
        let anchor = self.bookmarks.get(&self.selected).copied();
        if self.recent.compact(&mut state, anchor).is_none() {
            return;
        }
        // A late rejection cannot roll back an optimistic choice from a previous generation.
        let mut edits = self.product.option_edits.keys();
        if edits.any(|(id, _)| id == &self.selected) {
            state.options = Vec::new();
        }
        // A panel that shows this conversation, here or beside another one, takes all its events.
        // What is kept then misses the rest, so it is read again when it opens.
        let mut panels = self.split.others().map(|pane| &pane.child.id);
        let here = self.behind || self.child.id == self.selected;
        // An installed page may also cover events the cache has yet to receive.
        if here
            || panels.any(|id| *id == self.selected)
            || self
                .history
                .earlier(crate::history_load::Lane::Main)
                .ahead(self.seq)
        {
            state.mark_dirty(hot_sessions::DirtyReason::Resync);
        }
        self.recent
            .put(self.selected.clone(), state, Instant::now());
    }

    pub(crate) fn clear_session_snapshot(&mut self) {
        self.timeline = Timeline::default();
        self.restore = None;
        self.loading = false;
        self.product.continuity.past = Default::default();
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
        // An unchanged end is as good as its snapshot, and pages go on from it.
        self.timeline.provisional &= state.dirty.is_some();
        self.product.continuity.past = state.past;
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
