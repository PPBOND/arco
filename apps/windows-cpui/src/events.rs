use super::*;

impl Conversation {
    pub(super) fn set_item(&mut self, item: arco_proto::Item) {
        self.ensure_linked_children(&item);
        if matches!(&item.kind, arco_proto::ItemKind::Request(request) if request.resolution.is_some())
        {
            self.product
                .composer
                .question_drafts
                .remove(&(self.selected.clone(), item.id.clone()));
        }
        self.timeline
            .projection
            .set_running(work_projection::at_work(self.product.thread.as_ref()));
        self.timeline.set_live(item);
    }

    pub(super) fn event(&mut self, seq: u64, event: ThreadEvent) {
        use history_load::Lane;
        if self.history_event_buffering() {
            self.buffer_history_event(seq, event);
            return;
        }
        if seq <= self.seq {
            return;
        }
        if seq != self.seq + 1 {
            self.reopen_changed_history();
            return;
        }
        self.seq = seq;
        self.product.tools.raw.dirty = true;
        match event {
            ThreadEvent::ItemAdded { item } => {
                if self.history.earlier(Lane::Main).covers(&item.id, seq) {
                    return;
                }
                // The end of a turn takes over the line that a complete answer already has.
                let shown = matches!(item.kind, arco_proto::ItemKind::TurnEnd { .. })
                    && (self.product.thread.as_ref()).is_some_and(|t| t.after_answer.is_some());
                if self.snapshot_ready && !self.opening && !shown {
                    self.arrivals.add(item.ordinal);
                }
                self.set_item(item)
            }
            ThreadEvent::ItemUpdated { item } => {
                if !self.history.earlier(Lane::Main).covers(&item.id, seq) {
                    self.set_item(item)
                }
            }
            ThreadEvent::TextDelta { item_id, delta } => {
                if !self.history.earlier(Lane::Main).delta(
                    &mut self.timeline,
                    self.loading,
                    seq,
                    &item_id,
                    &delta,
                ) {
                    self.reopen_changed_history();
                }
            }
            ThreadEvent::Summary { thread } => {
                self.notice_transition(&thread);
                self.upsert(vec![thread]);
            }
            ThreadEvent::Options { options } => {
                *self.product.revisions.entry("options").or_default() += 1;
                self.report_options(options);
            }
            ThreadEvent::Commands { commands } => {
                self.product.commands = commands;
                self.invalidate_completions();
            }
            ThreadEvent::Usage { usage } => self.product.usage = usage,
            ThreadEvent::Queue { messages } => self.product.queue = messages,
        }
    }

    pub(super) fn server_event(&mut self, event: ServerEvent) {
        match event {
            ServerEvent::Thread {
                thread_id,
                seq,
                event,
            } => self.route_thread_event(&thread_id, seq, event),
            // Index changes arrive as thread events. A first-page reload would discard older pages.
            ServerEvent::IndexProgress { done: true, .. }
                if !self.product.catalogue.loaded && !self.catalog_pending =>
            {
                self.refresh()
            }
            ServerEvent::ThreadsRemoved { thread_ids } => self.remove_threads(thread_ids),
            ServerEvent::ThreadsUpserted { threads } => self.apply_thread_updates(threads),
            ServerEvent::ThreadCompleted { thread } => {
                self.with_panel(|view| view.refresh_workspace_after_turn(thread.cwd.as_deref()));
                self.notice_completion(thread)
            }
            ServerEvent::AgentsUpdated { agents } => {
                self.supersede_fetch("agents");
                self.replace_agent_list(agents);
                self.product.sidebar.dirty = true;
                self.each_pane(|view| {
                    view.restore_new_target();
                    view.invalidate_completions();
                });
            }
            ServerEvent::SignInChanged { agent_id, sign_in } => {
                self.product.accounts.sign_in_changed(agent_id, sign_in);
                // A list reply also replaces sign-ins. Keep the agent read, but after this change.
                if self.product.connected && self.awaits(&["agents"]) {
                    self.fetch("agents.list", serde_json::json!({}), "agents");
                }
            }
            ServerEvent::HarnessesUpdated { harnesses } => {
                self.supersede_fetch("harnesses");
                self.product.harnesses.replace(harnesses);
            }
            ServerEvent::SettingsChanged {} => {
                self.product.settings_changed = true;
                self.reread_settings();
            }
            ServerEvent::ProjectsUpdated { projects } => {
                self.supersede_fetch("projects");
                self.replace_projects(projects);
            }
            ServerEvent::AppNavigate { thread_id } => self.open(thread_id),
            ServerEvent::WorkflowUpdated { run } => self.workflow_updated(run),
            ServerEvent::UpdateProgress {
                stage,
                downloaded_bytes,
                total_bytes,
                done,
                error,
            } => {
                self.product.updates.status["progress"] = serde_json::json!({"stage":stage,"downloadedBytes":downloaded_bytes,"totalBytes":total_bytes,"done":done,"error":error});
            }
            ServerEvent::AgentChanged { agent } => self.update_agent(agent),
            #[cfg(windows)]
            ServerEvent::VoiceProgress {
                stage,
                downloaded_bytes,
                total_bytes,
                done,
                error,
            } => {
                self.product.host.voice_progress = serde_json::json!({"stage":stage,"downloadedBytes":downloaded_bytes,"totalBytes":total_bytes,"done":done,"error":error});
                if done {
                    self.refresh_voice();
                }
            }
            ServerEvent::RemoteUpdated { status } => {
                self.supersede_fetch("remote");
                self.product.host.remote = serde_json::to_value(status).unwrap_or_default()
            }
            ServerEvent::AppResync {} => {
                self.reload_workflows();
                self.resync_application()
            }
            _ => {}
        }
    }

    fn apply_thread_updates(&mut self, threads: Vec<arco_proto::ThreadSummary>) {
        for thread in &threads {
            self.notice_transition(thread);
        }
        self.upsert(threads);
    }

    fn route_thread_event(&mut self, thread_id: &str, seq: u64, event: arco_proto::ThreadEvent) {
        if thread_id == self.child.id {
            self.child_event(seq, event);
        } else if thread_id == self.selected {
            self.event(seq, event);
        } else if !self.recent.event(thread_id, seq, event).is_empty() {
            self.sync_subscriptions();
        }
    }

    pub(crate) fn replace_agent_list(&mut self, agents: Vec<arco_proto::AgentInfo>) {
        let before = std::mem::replace(&mut self.product.agents, agents);
        if before.is_empty()
            || before.len() == self.product.agents.len()
                && before
                    .iter()
                    .zip(&self.product.agents)
                    .all(|(old, next)| old.id == next.id && !model_source_changed(old, next))
        {
            return;
        }
        let current: std::collections::HashMap<_, _> = self
            .product
            .agents
            .iter()
            .map(|a| (a.id.as_str(), a))
            .collect();
        let changed: Vec<_> = before
            .iter()
            .filter(|old| {
                current
                    .get(old.id.as_str())
                    .is_none_or(|next| model_source_changed(old, next))
            })
            .map(|old| old.id.as_str())
            .collect();
        if !changed.is_empty() {
            self.invalidate_agent_options(&changed);
        }
    }

    fn update_agent(&mut self, agent: arco_proto::AgentInfo) {
        if let Some(old) = self
            .product
            .agents
            .iter_mut()
            .find(|old| old.id == agent.id)
        {
            let changed = model_source_changed(old, &agent);
            let old = std::mem::replace(old, agent);
            if changed {
                self.invalidate_agent_options(&[&old.id]);
            }
        } else {
            self.product.agents.push(agent);
        }
        self.product.sidebar.dirty = true;
        self.each_pane(Self::restore_new_target);
    }

    fn resync_application(&mut self) {
        self.recent
            .mark_all_dirty(hot_sessions::DirtyReason::Resync);
        self.resync_global_state();
        self.refresh();
        self.each_pane(|view| {
            view.invalidate_history_prefix();
            view.reread();
        });
    }

    // A missed completion can be just outside the next page, even with contiguous ordinals.
    fn invalidate_history_prefix(&mut self) {
        self.timeline.provisional = self.timeline.has_history();
        // A child worker finishing while offline would validate the old prefix again.
        self.history.cancel(history_load::Lane::Child);
        self.child.invalidate_prefix();
    }

    /// Reads the open conversation again, and the child beside it.
    fn reread(&mut self) {
        if !self.selected.is_empty() {
            self.reopen()
        }
        self.reload_child();
    }

    pub(super) fn update_model(&mut self, update: Update) {
        match update {
            Update::Connected(info) => {
                self.connected(info, None);
            }
            Update::DesktopReady(info, prefs) => self.connected(info, Some(prefs)),
            Update::Disconnected(message) => {
                self.disconnected(message);
            }
            Update::ThreadFailed(g, code, message) if g == self.generation => {
                self.open_error(code, message);
            }
            Update::Core(core, runtime, drafts) => {
                self.core = core;
                self.core_runtime = Some(runtime);
                match drafts {
                    Some(worker) => self.attach_drafts(*worker),
                    None => self.keep_drafts_in_memory(),
                }
                self.draft_warmup = None;
            }
            Update::Badge(count) => self.product.host.badge = count,
            Update::Language(language) => {
                self.product.host.language = Some(assets::language(
                    &serde_json::json!({"language":language.unwrap_or_else(||"system".into())}),
                ))
            }
            Update::Notify(notification) if cfg!(windows) => {
                self.product.host.notifications.push(notification);
            }
            Update::More(threads, cursor, reset) => {
                self.catalogue_page(cursor, reset, threads);
            }
            Update::Opened(g, open) if g == self.generation => {
                self.opened(&open.snapshot);
                self.install_open(g, *open);
            }
            Update::Earlier(g, page) if g == self.generation => {
                self.begin_history_earlier(g, page);
            }
            Update::Deltas(run) => {
                self.apply_deltas(run);
            }
            Update::Event(event) => {
                // A hidden replica only needs the sequence. The replay log may own the body too.
                if let ServerEvent::Thread {
                    thread_id,
                    seq,
                    event: ThreadEvent::ItemAdded { .. } | ThreadEvent::ItemUpdated { .. },
                } = event.as_ref()
                    && !self.pane_takes_thread(thread_id)
                {
                    self.recent.item_changed(thread_id, *seq);
                } else {
                    self.server_event(std::sync::Arc::unwrap_or_clone(event));
                }
            }
            Update::Stopped(message) => {
                self.backend_error(message);
            }
            Update::Failed(e) => {
                self.status = e;
                self.catalog_pending = false;
                self.product.catalogue.refresh = None;
                if self.product.connected && self.product.catalogue.again {
                    self.refresh();
                }
            }
            Update::Reply(id, value) => self.receive_reply(id, value),
            Update::History(id, page) => self.receive_history_reply(id, page),
            #[cfg(windows)]
            Update::Asset(id, asset) => {
                if let Some(crate::application::Pending::Asset(job)) =
                    self.product.pending.remove(&id)
                {
                    self.asset_reply(job, Ok(asset));
                }
            }
            Update::Rejected(id, code, message) => self.reject_reply(id, code, message),
            Update::SideChatOpenDeferred(id) => self.side_open_deferred(id),
            Update::SideChatRejected(id, code, message) => {
                if let Some(crate::application::Pending::SideQuestion { chat, entry }) =
                    self.product.pending.remove(&id)
                {
                    let message = self.side_chat_failure(&code, message);
                    self.side_reply(chat, entry, Err((code, message)));
                }
            }
            #[cfg(windows)]
            Update::Computer(failure) => {
                if let Some(guest) = self.guest.as_deref_mut() {
                    guest.failure = Some(failure);
                }
            }
            _ => {}
        }
    }

    /// A paired computer that predates side chat for paired devices refuses it as a local-only
    /// request. Say what to do instead of naming the refused authentication.
    fn side_chat_failure(&self, code: &str, message: String) -> String {
        #[cfg(windows)]
        if self.guest.is_some() && code == "unauthorized" {
            return if assets::language(&self.product.prefs).starts_with("zh") {
                "请先将那台电脑上的 Arco 更新到最新版本，再使用侧聊。".into()
            } else {
                "Update Arco on that computer to use side chat from here.".into()
            };
        }
        let _ = code;
        message
    }

    fn apply_deltas(&mut self, run: crate::backend::Deltas) {
        if !self.pane_takes_thread(&run.thread) {
            // Nothing shows this conversation, so its replica takes the run whole.
            if !self.recent.deltas(run).is_empty() {
                self.sync_subscriptions();
            }
            return;
        }
        let last = run.last();
        let child = run.thread == self.child.id;
        let covered = if child {
            self.child_history_seq()
        } else {
            self.seq
        };
        if last <= covered {
            return;
        }
        if child {
            if self.child_deltas(&run) {
                return;
            }
        } else if !self.history_event_buffering() {
            if self.history.earlier(history_load::Lane::Main).deltas(
                &mut self.timeline,
                self.loading,
                self.seq,
                &run,
            ) {
                self.seq = last;
                self.product.tools.raw.dirty = true;
            } else {
                self.reopen_changed_history();
            }
            return;
        }
        // An open snapshot can still supersede any prefix of this run.
        let mut begin = 0;
        for (index, end) in run.ends.into_iter().enumerate() {
            let seq = run.first + index as u64;
            if seq <= covered {
                begin = end;
                continue;
            }
            let event = ThreadEvent::TextDelta {
                item_id: run.item.clone(),
                delta: run.text[begin..end].to_owned(),
            };
            if child {
                self.child_event(seq, event);
            } else {
                self.event(seq, event);
            }
            begin = end;
        }
    }

    fn connected(&mut self, info: arco_proto::rpc::AppInfo, initial: Option<serde_json::Value>) {
        // A circuit that dropped and came back reaches the same core. Its session replicas were
        // marked dirty on the way down, so each shows its last content at once and reopens in
        // the background, as a hot switch does. Another core or version starts empty.
        let same_host = self
            .product
            .host
            .app_info
            .as_ref()
            .is_some_and(|previous| same_core(previous, &info));
        if same_host {
            self.recent
                .mark_all_dirty(hot_sessions::DirtyReason::Disconnected);
        } else {
            self.recent.clear();
        }
        // An update ends the core that reported on it. A download that goes on reports again.
        if !same_host {
            self.product.updates.status = Default::default();
        } else if let Some(status) = self.product.updates.status.as_object_mut() {
            status.remove("progress");
        }
        let remote = info.remote_client;
        #[cfg(windows)]
        let remote = remote || crate::remote_project::link::target().is_some();
        self.recent.set_remote(remote);
        self.product.pref_store.reset_transport();
        self.product.tools.raw.loading = false;
        self.product.tools.raw.dirty = true;
        self.product.notices.reset_transport();
        self.product.connected = true;
        // A previous transport cannot complete outstanding project reads.
        if same_host {
            self.product.catalogue.project_queue.clear();
            self.product.catalogue.pages.retain(|scope, page| {
                matches!(scope, catalogue::Scope::Project(_)) || !page.pending()
            });
            self.product.sidebar.dirty = true;
        } else {
            self.product.catalogue.project_filter = None;
        }
        self.product.host.app_info = Some(info);
        #[cfg(windows)]
        if let Some(guest) = self.guest.as_deref_mut() {
            guest.connected();
        }
        self.status.clear();
        self.catalog_pending = false;
        self.product.catalogue.refresh = None;
        // The same core keeps the view usable while its state is read again. `prefs.get` below
        // starts a read that holds back local preference writes until the host's values arrive.
        if !same_host {
            self.product.catalogue.root_filter = None;
            self.product.ready = false;
        }
        self.product.new_options = Default::default();
        let reopening = !self.selected.is_empty();
        if let Some(prefs) = initial {
            self.supersede_fetch("prefs");
            self.receive_drafts();
            self.reset_mcp_transport();
            self.initial_preferences(prefs);
            self.initialize_services();
        } else {
            self.initialize();
        }
        self.fetch(
            "app.presence",
            serde_json::json!({"visible":self.product.host.visible}),
            "ignore",
        );
        if reopening && !self.selected.is_empty() {
            self.reopen();
        }
        self.reload_child();
        self.each_other_pane(|view| {
            view.product.tools.raw.loading = false;
            view.product.tools.raw.dirty = true;
            view.product.new_options = Default::default();
            view.reread();
        });
        self.workflows_connected();
    }

    fn connection_lost(&mut self, message: &str) {
        self.download = None;
        self.product.connected = false;
        self.invalidate_model_lists();
        if self.generation == 0 {
            self.restoring_thread = false;
        }
        // Sends still held for their draft write never reached the backend.
        self.settle_deferred_sends();
        self.reset_mcp_transport();
        self.each_pane(|view| {
            view.snapshot_ready = false;
            view.invalidate_history_prefix();
            if view.product.option_read.take().is_some() {
                view.supersede_fetch("options");
            }
            view.side_link_lost();
            view.fail_open(message);
            #[cfg(windows)]
            view.cancel_voice();
        });
    }

    fn backend_error(&mut self, message: String) {
        self.recent.clear();
        self.connection_lost(&message);
        let pending: Vec<_> = self.product.pending.keys().copied().collect();
        for id in pending {
            self.settle_request(id, "delivery_unknown", &message);
        }
        self.product.pending_sends.clear();
        self.update_model(Update::Failed(message));
    }

    fn opened(&mut self, open: &arco_proto::rpc::ThreadOpenResult) {
        if self.selected == open.thread.id {
            // Remember the successful reply, even during multi-frame layout.
            self.remember_thread(true);
            self.check_children();
        }
        if self.restoring_thread {
            startup_trace::process_mark("previous-conversation-opened");
            self.restoring_thread = false;
            // This conversation can be outside the first catalogue page.
            if !self.product.catalogue.ids.contains_key(&open.thread.id) {
                self.upsert(vec![open.thread.clone()]);
            }
        }
    }

    fn disconnected(&mut self, message: String) {
        self.recent
            .mark_all_dirty(hot_sessions::DirtyReason::Disconnected);
        self.product.pref_store.reset_transport();
        self.connection_lost(&message);
        self.status = message;
    }

    fn reopen_changed_history(&mut self) {
        // A rebuild can change earlier rows even when every ID on the newest page matches.
        self.timeline.provisional = self.timeline.has_history();
        self.reopen();
    }

    fn open_error(&mut self, code: String, message: String) {
        let earlier = std::mem::take(&mut self.loading) && !self.opening;
        if self.restoring_thread && code == "not_found" {
            // The saved conversation was removed while Arco was closed.
            self.remove_threads(vec![self.selected.clone()]);
        } else if code == "history_changed" {
            self.reopen_changed_history();
        } else if earlier {
            self.history.earlier(history_load::Lane::Main).finish_read();
            self.history.failed = Some(message.clone());
            self.status = message;
        } else {
            self.fail_open(&message);
            self.status = message;
        }
    }

    fn catalogue_page(
        &mut self,
        cursor: Option<String>,
        reset: bool,
        mut threads: Vec<arco_proto::ThreadSummary>,
    ) {
        let state = &mut self.product.catalogue;
        if state.again
            && state.root_filter.as_ref()
                != Some(&serde_json::json!(catalogue::root_params(
                    &self.product.prefs,
                    None
                )))
        {
            state.refresh = None;
            self.catalog_pending = false;
            self.refresh();
            return;
        }
        // Replace the visible window only after rereading its previous depth on resync.
        if reset {
            let mut refresh = state.refresh.take().unwrap_or_default();
            refresh.pages += 1;
            refresh.threads.append(&mut threads);
            if refresh.pages < state.depth
                && let Some(next) = &cursor
            {
                if refresh.cursor.as_ref() == Some(next) {
                    self.update_model(Update::Failed("Repeated catalogue cursor".into()));
                    return;
                }
                refresh.cursor = cursor.clone();
                state.refresh = Some(refresh);
                self.request(Command::Catalog(serde_json::json!(catalogue::root_params(
                    &self.product.prefs,
                    cursor
                ))));
                return;
            }
            state.depth = refresh.pages;
            threads = refresh.threads;
        } else {
            state.depth += 1;
        }
        self.catalog_pending = false;
        let cursor =
            cursor.filter(|next| reset || self.product.catalogue.cursor.as_ref() != Some(next));
        // The global paging control can change even if every summary was prefetched.
        self.product.sidebar.dirty |= self.product.catalogue.cursor.is_some() != cursor.is_some();
        self.product.catalogue.cursor = cursor;
        self.product.catalogue.loaded = true;
        if reset {
            self.reset_catalogue(threads, self.product.catalogue.started);
            self.restore_unread();
        } else {
            let before = self.catalog.len();
            self.upsert_page(threads, self.product.catalogue.started);
            self.product.catalogue.history_added = Some(self.catalog.len().saturating_sub(before));
        }
        if self.product.catalogue.again {
            self.refresh();
        }
    }
}

fn model_source_changed(old: &arco_proto::AgentInfo, new: &arco_proto::AgentInfo) -> bool {
    old.version != new.version
        || old.folder != new.folder
        || old.path != new.path
        || old.auth != new.auth
        || old.installed != new.installed
        || old.error != new.error
}

/// Whether two hellos come from the same core, so thread IDs and item formats carry over.
fn same_core(previous: &arco_proto::rpc::AppInfo, next: &arco_proto::rpc::AppInfo) -> bool {
    previous.version == next.version
        && previous.protocol_version == next.protocol_version
        && previous.platform == next.platform
        && previous.hostname == next.hostname
        && previous.data_dir == next.data_dir
}

#[cfg(test)]
mod tests {
    use super::*;
    use arco_proto::{Item, ItemKind, rpc::ThreadOpenResult};

    fn message(ordinal: u64) -> Item {
        Item {
            id: format!("message-{ordinal}"),
            ordinal,
            ts: None,
            turn_id: None,
            kind: ItemKind::AgentMessage {
                text: "Reply".into(),
                streaming: true,
            },
        }
    }

    fn tail(thread: ThreadSummary) -> ThreadOpenResult {
        ThreadOpenResult {
            thread,
            items: vec![message(11)],
            has_more: true,
            seq: 3,
            options: vec![],
            commands: vec![],
            queue: vec![],
            pending_requests: vec![],
            usage: Default::default(),
        }
    }

    #[test]
    fn a_gap_or_rejected_cursor_cannot_validate_an_older_prefix_by_tail_ids() {
        for rejected in [false, true] {
            let mut app = crate::render_tests::conversation_fixture();
            app.timeline = Timeline::default();
            app.timeline.set(message(10));
            app.timeline.set(message(11));
            app.product.connected = true;
            app.snapshot_ready = true;
            app.has_more = true;
            app.history_before = Some(10);
            if rejected {
                app.earlier();
                app.update_model(Update::ThreadFailed(
                    app.generation,
                    "history_changed".into(),
                    "Reopen".into(),
                ));
            } else {
                app.event(3, ThreadEvent::Queue { messages: vec![] });
            }
            assert!(app.opening && app.timeline.item_count() == 2);
            let page = tail(app.product.thread.clone().unwrap());
            app.update_model(Update::opened(app.generation, page));
            app.finish_history_for_test();
            assert_eq!(app.timeline.ordinal("message-10"), None);
            assert_eq!(app.history_before, Some(11));
        }
    }

    #[test]
    fn a_preparing_child_buffers_only_text_newer_than_its_snapshot() {
        let mut app = crate::render_tests::conversation_fixture();
        let mut child = app.product.thread.clone().unwrap();
        child.id = "codex:child".into();
        app.open_child(child.id.clone(), None);
        app.child_reply(
            app.child.epoch,
            crate::child::Read::Open,
            crate::backend::HistoryReply::Opened(Box::new(tail(child))),
        );
        app.update_model(Update::Deltas(crate::backend::Deltas {
            thread: app.child.id.clone(),
            item: "message-11".into(),
            first: 2,
            text: "旧的尾".into(),
            ends: vec![3, 6, 9],
        }));
        let pending = app.take_child_history_events();
        assert!(
            matches!(pending.as_slice(), [(4, ThreadEvent::TextDelta { delta, .. }, _)] if delta == "尾")
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_stopped_backend_cancels_recording_before_the_next_frame() {
        let mut app = Conversation::default();
        app.product.connected = true;
        let microphone = crate::voice::shutdown_tests::SlowMicrophone::of(&mut app);
        assert!(app.voice.in_use());
        app.update_model(Update::Stopped("Core stopped".into()));
        assert!(!app.voice.in_use() && !microphone.held_up());
    }

    #[test]
    fn an_older_agent_list_cannot_restore_a_cancelled_sign_in() {
        let mut app = Conversation::default();
        app.product.connected = true;
        let running = arco_proto::SignIn {
            agent_id: "codex".into(),
            ..Default::default()
        };
        app.fetch("agents.list", serde_json::json!({}), "agents");
        let old = app.product.next;
        app.server_event(ServerEvent::SignInChanged {
            agent_id: running.agent_id.clone(),
            sign_in: None,
        });
        app.receive_reply(old, serde_json::json!({"agents":[], "signIns":[running]}));
        assert!(!app.product.accounts.signing_in());
        assert!(app.awaits(&["agents"]));
        app.receive_reply(app.product.next, serde_json::json!({"agents":[]}));
        assert!(!app.awaits(&["agents"]));
    }
}
