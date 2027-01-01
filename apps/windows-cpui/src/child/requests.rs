use super::*;

impl Conversation {
    /// A pane has one child history worker. Suspend its drawer without closing the
    /// subscription or letting a late page from the drawer enter the dialog.
    pub(crate) fn suspend_task_drawer(&mut self) {
        if !self.child.visible() {
            return;
        }
        self.history.cancel(crate::history_load::Lane::Child);
        let mut drawer = Box::new(std::mem::take(&mut self.child));
        self.child.epoch = drawer.epoch + 1;
        if !drawer.id.is_empty() {
            // Events can change rows outside the newest page while the drawer is covered.
            drawer.invalidate_prefix();
        }
        self.split.covered_drawer = Some(drawer);
    }

    /// Keep just the reading anchors across switches and reopenings, independently
    /// of a main pane that may also be showing this thread.
    fn leave_task_child(&mut self) {
        if !self.child.id.is_empty() {
            self.product.sidebar.dirty = true;
            let places = &mut self.split.preview_places;
            places.retain(|(id, _)| id != &self.child.id);
            if let Some(place) = self.child.restore.or(self.child.bookmark) {
                places.push_front((self.child.id.clone(), place));
                places.truncate(64);
            }
        }
        self.reset_child();
    }

    pub(crate) fn switch_task_child(&mut self, thread: Option<&str>) {
        self.leave_task_child();
        if let Some(id) = thread {
            self.recent
                .mark_dirty(id, crate::hot_sessions::DirtyReason::Resync);
            self.child.id = id.to_owned();
            self.child.restore = self
                .split
                .preview_places
                .iter()
                .find(|(key, _)| key == id)
                .map(|(_, place)| *place);
            self.reload_child();
        } else {
            self.sync_subscriptions();
        }
    }

    pub(crate) fn resume_task_drawer(&mut self) {
        self.leave_task_child();
        if let Some(mut drawer) = self.split.covered_drawer.take() {
            // Keep generations monotonic, even after A -> B -> A in the dialog.
            drawer.epoch = self.child.epoch;
            self.child = *drawer;
            if self.child.list.is_some() {
                if std::mem::take(&mut self.child.loading) && self.product.connected {
                    self.child_directory_page();
                }
            } else if self.product.connected {
                self.reload_child();
                return;
            }
        }
        self.sync_subscriptions();
    }

    pub(crate) fn close_child(&mut self) {
        if !self.child.id.is_empty() {
            self.product.sidebar.dirty = true;
            self.product.sidebar.reveal = None;
        }
        self.reset_child();
        self.sync_subscriptions();
    }

    pub(crate) fn reset_child(&mut self) {
        self.history.cancel(crate::history_load::Lane::Child);
        self.behind |= self.child.id == self.selected && !self.selected.is_empty();
        self.child = State {
            epoch: self.child.epoch + 1,
            unfolded: self.child.unfolded.take(),
            ..Default::default()
        };
    }

    pub(crate) fn open_child(&mut self, id: String, from_parent: Option<String>) {
        if id == self.selected {
            return;
        }
        if self.child.id == id {
            return;
        }
        self.panel_picker = false;
        self.park_side_chat();
        self.close_child();
        self.recent
            .mark_dirty(&id, crate::hot_sessions::DirtyReason::Resync);
        self.workspace.open = false;
        self.locate_session(&id);
        self.child.id = id;
        self.child.from_parent = from_parent;
        self.reload_child();
    }

    pub(super) fn retry_child_read(&mut self) {
        match self.child.error_kind {
            Some(ErrorKind::Directory) => self.child_directory_page(),
            Some(ErrorKind::History) if self.child.history_before.is_some() => self.child_earlier(),
            _ => self.reload_child(),
        }
    }

    pub(crate) fn reload_child(&mut self) {
        // Discarded updates may have changed rows outside the new tail.
        if self.child.pending.resync
            || !self.child.pending.is_empty()
            || self
                .history
                .earlier(crate::history_load::Lane::Child)
                .ahead(self.child.seq)
        {
            self.child.timeline.provisional = true;
        }
        self.history.cancel(crate::history_load::Lane::Child);
        if let Some(parent) = self.child.list.clone() {
            self.refresh_child_directory(parent);
            return;
        }
        if self.child.id.is_empty() {
            return;
        }
        let epoch = self.child.epoch + 1;
        let bookmark = self.child.restore.or(self.child.bookmark);
        let disclosures = std::mem::take(&mut self.child.disclosures);
        self.child = State {
            epoch,
            id: self.child.id.clone(),
            from_parent: self.child.from_parent.clone(),
            nested: self.child.nested.take(),
            opening: true,
            restore: bookmark,
            bookmark,
            disclosures,
            // What was read stays until it is read again.
            timeline: std::mem::take(&mut self.child.timeline),
            clear_selection: self.child.clear_selection,
            has_more: self.child.has_more,
            history_before: self.child.history_before,
            unfolded: self.child.unfolded.take(),
            sheet_opened: self.child.sheet_opened,
            ..Default::default()
        };
        self.child.timeline.inline_requests = true;
        let limit = if bookmark.is_some() && self.child.timeline.oldest.is_some() {
            crate::backend::EARLIER_PAGE_LIMIT
        } else {
            crate::backend::OPEN_PAGE_LIMIT
        };
        self.sync_subscriptions();
        self.rpc(
            "threads.open",
            json!({"threadId":self.child.id,"limit":limit,"deferTerminalOutput":true}),
            Pending::Child {
                epoch,
                read: Read::Open,
            },
        );
    }

    pub(crate) fn open_children(&mut self, parent: String) {
        self.panel_picker = false;
        self.park_side_chat();
        self.workspace.open = false;
        self.refresh_child_directory(parent);
    }

    fn refresh_child_directory(&mut self, parent: String) {
        let shown = self.child.sheet_opened;
        self.close_child();
        self.child.sheet_opened = shown;
        self.child.list = Some(parent);
        self.child.directory_started = self.product.catalogue.clock;
        self.child_directory_page();
    }

    pub(super) fn child_directory_page(&mut self) {
        let Some(parent) = self.child.list.clone() else {
            return;
        };
        if self.child.loading {
            return;
        }
        self.child.loading = true;
        self.child.clear_error(ErrorKind::Directory);
        self.rpc("threads.list",json!({"parentId":parent,"includeChildren":true,"includeInternal":true,"includeArchived":true,"limit":200,"cursor":self.child.cursor}),Pending::Child{epoch:self.child.epoch,read:Read::Directory{started:self.product.catalogue.clock}});
    }

    pub(crate) fn child_event(&mut self, seq: u64, event: ThreadEvent) {
        if seq <= self.child.seq {
            return;
        }
        if self.child.opening {
            self.child.pending.push(seq, event);
        } else if seq != self.child.seq + 1 {
            self.child.timeline.provisional = true;
            self.reload_child();
        } else {
            self.replay_child_history_event(seq, event);
        }
    }

    pub(crate) fn child_deltas(&mut self, run: crate::backend::Deltas) {
        if self.child.opening {
            self.child.pending.deltas(run, self.child.seq);
            return;
        }
        let (seq, loading) = (self.child.seq, self.child.loading);
        if run.last() <= seq {
            return;
        }
        if self
            .history
            .earlier(crate::history_load::Lane::Child)
            .deltas(self.child.history_target(), loading, seq, &run)
        {
            self.child.seq = run.last();
        } else {
            self.child.timeline.provisional = true;
            self.reload_child();
        }
    }

    pub(crate) fn replay_child_history_event(&mut self, seq: u64, event: ThreadEvent) {
        self.child.seq = seq;
        let earlier = self.history.earlier(crate::history_load::Lane::Child);
        match event {
            ThreadEvent::Summary { thread } => self.upsert(vec![thread]),
            ThreadEvent::ItemAdded { item } | ThreadEvent::ItemUpdated { item } => {
                if earlier.covers(&item.id, seq) {
                    return;
                }
                self.child_request_resolved(&item);
                self.child.history_target().set_live(item);
            }
            ThreadEvent::TextDelta { item_id, delta } => {
                let loading = self.child.loading;
                if !earlier.delta(self.child.history_target(), loading, seq, &item_id, &delta) {
                    self.child.timeline.provisional = true;
                    self.reload_child();
                }
            }
            ThreadEvent::Options { mut options } => {
                crate::options::localize(&mut options);
                self.child.options_revision += 1;
                self.child.options = options;
            }
            ThreadEvent::Queue { messages } => self.child.queued = messages.len(),
            _ => {}
        }
    }

    fn child_request_resolved(&mut self, item: &arco_proto::Item) {
        if let arco_proto::ItemKind::Request(request) = &item.kind
            && request.resolution.is_some()
        {
            self.child
                .clear_error(ErrorKind::Response(request.request_id.clone()));
            self.product
                .composer
                .question_drafts
                .remove(&(self.child.id.clone(), item.id.clone()));
        }
    }

    pub(crate) fn child_reply(
        &mut self,
        epoch: u64,
        read: Read,
        value: impl Into<crate::backend::HistoryReply>,
    ) {
        if epoch != self.child.epoch || !self.child.visible() {
            return;
        }
        let value = value.into();
        match read {
            Read::Access {
                revision,
                catalogue,
            } => {
                self.child.access_pending = false;
                // A newer report from the live session wins over the RPC reply.
                if revision != self.child.options_revision {
                    return;
                }
                let result = value.json().and_then(|mut value| {
                    serde_json::from_value::<Vec<arco_proto::ConfigOption>>(value["options"].take())
                });
                match result {
                    Ok(mut options) => {
                        crate::options::localize(&mut options);
                        if catalogue {
                            // A dormant thread may not have confirmed any of the defaults.
                            let scope = |id: &str| matches!(id, "permissions" | "sandbox");
                            for mut option in
                                options.into_iter().filter(crate::workflows::access_option)
                            {
                                let known = self.child.options.iter_mut().find(|old| {
                                    old.id == option.id
                                        || (scope(&old.id)
                                            && scope(&option.id)
                                            && !old.choices.is_empty())
                                });
                                if let Some(old) = known {
                                    if old.id == option.id && old.choices.is_empty() {
                                        old.choices = option.choices;
                                    }
                                } else {
                                    option.current_value.clear();
                                    self.child.options.push(option);
                                }
                            }
                        } else {
                            self.child.options = options;
                        }
                    }
                    Err(error) => self.workflow_message_error(&error.to_string()),
                }
            }
            Read::Respond { id } => {
                self.child.responding.remove(&id);
                self.child.clear_error(ErrorKind::Response(id));
            }
            Read::Directory { started } => match value.json() {
                Ok(value) => self.receive_child_directory(value, started),
                Err(error) => self.child_rejected(epoch, read, "decode", error.to_string()),
            },
            Read::Open => match value.opened() {
                Ok(mut open) => {
                    if self.child.pending.resync {
                        self.reload_child();
                        return;
                    }
                    crate::options::localize(&mut open.options);
                    self.child.options = std::mem::take(&mut open.options);
                    self.child.queued = open.queue.len();
                    self.child.preparing = true;
                    self.child.seq = open.seq;
                    self.child.snapshot_seq = open.seq;
                    self.child.take_page(&mut open);
                    self.upsert(vec![open.thread]);
                    self.start_child_history(epoch, crate::history_load::Kind::Open, open.items);
                }
                Err(error) => self.child_rejected(epoch, Read::Open, "decode", error.to_string()),
            },
            Read::Earlier => {
                self.child_snapshot(value, epoch);
            }
            Read::Tool {
                id,
                ordinal,
                revision,
            } => {
                if self
                    .child
                    .timeline
                    .tools
                    .get(&id)
                    .is_none_or(|tool| tool.revision != revision)
                {
                    self.child.loads.insert(
                        id,
                        ToolLoad::Failed(
                            "Tool output changed. Retry reading the current output.".into(),
                        ),
                    );
                    return;
                }
                self.child_item(value, id, ordinal);
            }
        }
    }

    fn child_item(&mut self, value: crate::backend::HistoryReply, id: String, ordinal: u64) {
        match value.items() {
            Ok(page) => {
                if let Some(item) = page.items.into_iter().find(|item| {
                    item.id == id
                        && item.ordinal == ordinal
                        && matches!(item.kind, arco_proto::ItemKind::ToolCall(_))
                }) {
                    self.child.timeline.set(item);
                    self.child.loads.remove(&id);
                } else {
                    self.child.loads.insert(
                        id,
                        ToolLoad::Failed(
                            "Tool output no longer matches this history snapshot.".into(),
                        ),
                    );
                }
            }
            Err(error) => {
                self.child
                    .loads
                    .insert(id, ToolLoad::Failed(error.to_string()));
            }
        }
    }

    fn child_snapshot(&mut self, value: crate::backend::HistoryReply, epoch: u64) {
        match value.items() {
            Ok(mut page) => {
                self.child.clear_error(ErrorKind::History);
                self.child.loading = true;
                let before = page.items.iter().map(|item| item.ordinal).min();
                let previous = self
                    .child
                    .page_cursor
                    .map_or(self.child.history_before, |c| c.0);
                let seq = self.child.seq;
                if !self
                    .history
                    .earlier(crate::history_load::Lane::Child)
                    .reconcile(self.child.history_target(), seq, &mut page)
                {
                    self.child.timeline.provisional = true;
                    self.reload_child();
                    return;
                }
                self.child.page_cursor =
                    Some((before.or(previous), page.has_more && before.is_some()));
                self.child.preparing = true;
                self.start_child_history(epoch, crate::history_load::Kind::Earlier, page.items);
            }
            Err(error) => self.child_rejected(epoch, Read::Earlier, "decode", error.to_string()),
        }
    }

    fn receive_child_directory(&mut self, value: Value, started: u64) {
        self.child.loading = false;
        match serde_json::from_value::<arco_proto::rpc::ThreadsListResult>(value) {
            Ok(page) => {
                self.child.clear_error(ErrorKind::Directory);
                for thread in &page.threads {
                    self.child.directory.members.insert(thread.id.clone());
                }
                self.child.cursor = page
                    .next_cursor
                    .filter(|next| Some(next) != self.child.cursor.as_ref());
                self.upsert_page(page.threads, started);
                self.child.directory.revision = None;
            }
            Err(error) => self.child.fail(ErrorKind::Directory, error.to_string()),
        }
    }

    pub(crate) fn child_rejected(&mut self, epoch: u64, read: Read, code: &str, message: String) {
        if epoch != self.child.epoch || !self.child.visible() {
            return;
        }
        if code == "history_changed" {
            self.child.timeline.provisional = true;
            self.reload_child();
            return;
        }
        match read {
            Read::Access { .. } => {
                self.child.access_pending = false;
                self.workflow_message_error(&message);
            }
            Read::Tool { id, .. } => {
                self.child.loads.insert(id, ToolLoad::Failed(message));
            }
            Read::Respond { id } => {
                self.child.responding.remove(&id);
                if code == "not_found" && self.product.workflows.step_view.is_some() {
                    self.reload_child();
                    return;
                }
                self.child.fail(ErrorKind::Response(id), message);
            }
            Read::Earlier => {
                self.history
                    .earlier(crate::history_load::Lane::Child)
                    .finish_read();
                // The open may be waiting for the page that contains the bookmark.
                if self.child.replacement.is_some() && !self.child.preparing {
                    self.child.finish_page();
                }
                self.child.preparing = false;
                self.child.loading = false;
                self.child.fail(ErrorKind::History, message);
            }
            Read::Directory { .. } => {
                self.child.loading = false;
                self.child.fail(ErrorKind::Directory, message);
            }
            Read::Open => {
                self.history.cancel(crate::history_load::Lane::Child);
                self.child.invalidate_prefix();
                self.child.fail(ErrorKind::Open, message);
            }
        }
    }

    pub(crate) fn child_apply_history_item(
        &mut self,
        seq: Option<u64>,
        item: arco_proto::Item,
        prepared: crate::timeline::Prepared,
    ) {
        if let Some(seq) = seq {
            if seq <= self.child.seq {
                return;
            }
            if seq != self.child.seq + 1 {
                self.child.timeline.provisional = true;
                self.reload_child();
                return;
            }
            self.child.seq = seq;
        } else if self.child.loading && !self.child.history_target().accepts_earlier(&item) {
            return;
        }
        self.child_request_resolved(&item);
        self.history
            .earlier(crate::history_load::Lane::Child)
            .apply(self.child.history_target(), item, prepared);
    }

    pub(crate) fn child_history_current(&mut self, epoch: u64) -> bool {
        if epoch != self.child.epoch || !self.child.visible() {
            return false;
        }
        if self.child.pending.resync {
            self.reload_child();
            return false;
        }
        true
    }

    pub(crate) fn child_history_seq(&self) -> u64 {
        self.child.seq
    }

    pub(crate) fn take_child_history_events(&mut self) -> crate::history_load::PendingEvents {
        // A cancelled replay must not leave an unconfirmed prefix reusable.
        self.child.timeline.provisional |= !self.child.pending.is_empty();
        std::mem::take(&mut self.child.pending)
    }

    pub(crate) fn child_history_finished(&mut self, kind: crate::history_load::Kind) {
        self.child.preparing = false;
        if kind == crate::history_load::Kind::Open {
            self.child.opening = false;
            self.child.clear_error(ErrorKind::Open);
            // Keep the reader's old rows in place while fetching the first missing page.
            let bookmark = self.child.restore.or(self.child.bookmark);
            if self.product.connected
                && self.child.replacement.is_some()
                && self.child.error_kind != Some(ErrorKind::History)
                && let Some((Some(before), true)) = self.child.page_cursor
                && let Some(at) = bookmark.and_then(Place::ordinal)
                && at < before
                && self.child.timeline.projection.contains(at)
            {
                self.request_child_page(before);
                return;
            }
        } else {
            self.child.loading = false;
        }
        self.child.finish_page();
        if !self.child.has_more {
            self.child.clear_error(ErrorKind::History);
        }
    }

    pub(crate) fn child_history_failed(&mut self, kind: crate::history_load::Kind, error: String) {
        if kind == crate::history_load::Kind::Open {
            self.child_rejected(self.child.epoch, Read::Open, "prepare", error);
        } else {
            self.reload_child();
            self.child.fail(ErrorKind::History, error);
        }
    }

    #[cfg(test)]
    pub(crate) fn child_history_cursor(&self) -> (Option<u64>, bool) {
        (self.child.history_before, self.child.has_more)
    }

    #[cfg(test)]
    pub(crate) fn child_history_timeline(&self) -> &Timeline {
        &self.child.timeline
    }

    pub(crate) fn poll_child_final(&mut self, waker: &cpui::Waker) -> bool {
        self.child.timeline.poll_final_messages(waker)
    }
}

#[test]
fn task_switches_restore_independent_reading_places_and_reject_late_pages() {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.connected = true;
    let (backend, _wire) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    let drawer = Place::item(5, 0, 7.);
    let first = Place::item(12, 1, -4.);
    let second = Place::item(33, 0, 1.);
    app.open_child("codex:drawer".into(), None);
    app.child.bookmark = Some(drawer);
    let original = app.child.epoch;
    app.suspend_task_drawer();
    app.switch_task_child(Some("codex:one"));
    let old = app.child.epoch;
    app.child.bookmark = Some(first);
    app.switch_task_child(Some("codex:two"));
    assert_eq!(app.child.restore, None);
    app.child.bookmark = Some(second);
    app.switch_task_child(Some("codex:one"));
    assert_eq!(app.child.restore, Some(first));
    app.child_rejected(old, Read::Open, "late", "first open".into());
    assert!(app.child.opening && app.child.error.is_empty());
    let last = app.child.epoch;
    app.resume_task_drawer();
    assert_eq!(app.child.id, "codex:drawer");
    assert_eq!(app.child.restore, Some(drawer));
    assert!(app.child.epoch > last);
    for stale in [original, last] {
        app.child_rejected(stale, Read::Open, "late", "old reply".into());
    }
    assert!(app.child.opening && app.child.error.is_empty());
    app.suspend_task_drawer();
    app.switch_task_child(Some("codex:two"));
    assert_eq!(app.child.restore, Some(second));
}
