use super::*;

impl Conversation {
    pub(super) fn refresh(&mut self) {
        if !self.product.ready || self.drafts_loading() {
            self.product.catalogue.again = true;
            return;
        }
        if self.catalog_pending {
            self.product.catalogue.again = true;
            return;
        }
        if !self.catalog_pending {
            self.catalog_pending = true;
            self.product.catalogue.again = false;
            self.product.catalogue.started = self.product.catalogue.clock;
            self.request(Command::Catalog(serde_json::json!(catalogue::root_params(
                &self.product.prefs,
                None
            ))))
        }
    }

    pub(crate) fn more_catalogue(&mut self) {
        if self.catalog_pending || !self.product.connected {
            return;
        }
        if let Some(cursor) = self.product.catalogue.cursor.clone() {
            self.catalog_pending = true;
            self.product.catalogue.started = self.product.catalogue.clock;
            self.request(Command::More(serde_json::json!(catalogue::root_params(
                &self.product.prefs,
                Some(cursor)
            ))));
        }
    }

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
            self.restoring_thread = false;
        }
        if !refresh && id == self.selected && (self.snapshot_ready || self.opening) {
            self.product.settings_page = None;
            return;
        }
        let switching = id != self.selected;
        let cached = self.leave_thread(switching, id);
        self.restore_thread(switching, cached);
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

    fn restore_thread(&mut self, switching: bool, cached: Option<crate::hot_sessions::State>) {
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
        if switching && cached.is_none() {
            self.clear_session_snapshot();
        }
        let dirty = cached.as_ref().is_some_and(|state| state.dirty.is_some());
        let restored = cached.is_some();
        let anchor = cached.as_ref().and_then(|state| state.tail_anchor);
        if let Some(state) = cached {
            self.restore_session(state);
        }
        self.timeline
            .projection
            .set_running(work_projection::running(self.product.thread.as_ref()));
        self.opening = !restored || dirty;
        self.open_error = None;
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
        self.restore = if switching {
            self.bookmarks.remove(&self.selected);
            anchor.filter(|_| !dirty)
        } else {
            self.bookmarks.get(&self.selected).copied()
        };
    }

    fn leave_thread(&mut self, switching: bool, id: String) -> Option<crate::hot_sessions::State> {
        if switching {
            // The subscription set is sent once below, after restoring the new thread.
            self.close_side_chat();
            self.reset_child();
            self.workspace.open = false;
        }
        let (cached, _) = if switching {
            self.recent.take(&id, Instant::now())
        } else {
            (None, Vec::new())
        };
        if switching {
            self.retain_current_session();
        }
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
        self.selected = id;
        self.product.continuity.past = Default::default();
        cached
    }

    pub(super) fn fail_open(&mut self, message: &str) {
        self.cancel_main_history();
        if std::mem::take(&mut self.opening) {
            self.open_error = Some(message.to_owned());
            self.pending.clear();
        }
    }

    pub(super) fn earlier(&mut self) {
        if self.opening
            || self.history.active(history_load::Lane::Main)
            || self.loading
            || !self.has_more
        {
            return;
        }
        if let Some(before) = self.history_before {
            self.loading = true;
            self.request(Command::Earlier(
                self.generation,
                self.selected.clone(),
                before,
                self.snapshot_seq,
            ));
        }
    }
}
