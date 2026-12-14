#[cfg(windows)]
mod activation;
mod appearance;
mod application;
mod assets;
mod backend;
mod catalogue;
mod chat;
mod chrome;
mod code_view;
mod codex_manager;
mod colors;
mod completions;
mod continuity;
#[path = "../../desktop/src-tauri/src/core.rs"]
mod core_host;
#[path = "../../desktop/src-tauri/src/desktop_state.rs"]
mod desktop_state;
mod quit;
mod host_runtime {
    pub use reqwest::Url;
    pub use tokio::spawn;
}
mod blame;
mod child;
#[cfg(windows)]
mod chime;
#[cfg(all(test, windows))]
mod conversation_layout_tests;
#[cfg(all(test, windows))]
mod conversation_open_tests;
#[cfg(all(test, windows))]
mod conversation_perf_tests;
mod document;
mod document_table;
mod document_view;
mod drafts;
mod fade;
#[cfg(windows)]
mod font_picker;
mod git_history;
mod history_actions;
mod history_load;
mod hot_sessions;
mod image_viewer;
mod inline_images;
mod math;
#[cfg(windows)]
mod native_updater;
mod notices;
mod options;
#[cfg(all(test, windows))]
mod panel_perf_tests;
mod preferences;
#[cfg(all(test, windows))]
mod project_picker_tests;
mod rail;
mod reasoning;
#[cfg(test)]
mod render_tests;
mod replies;
mod review;
mod search;
mod session_navigation;
mod settings;
mod side_questions;
mod sidebar;
mod startup_trace;
mod syntax;
#[cfg(all(test, windows))]
#[allow(dead_code)]
mod test_driver;
mod theme_editor;
mod timeline;
mod timeline_view;
mod tool_diff;
mod tool_log;
mod tool_panel;
mod tool_terminal;
mod typography;
mod ui_updates;
mod user_message;
#[cfg(windows)]
mod voice;
#[cfg(any(windows, test))]
mod voice_audio;
mod welcome;
#[cfg(all(test, windows))]
mod wheel_glide_tests;
mod work_header;
mod work_log;
mod work_projection;
mod workspace;
#[cfg(windows)]
mod workspace_watch;
mod worktree_cache;
use math::Math;
#[cfg(windows)]
#[path = "../../desktop/src-tauri/src/autostart.rs"]
mod autostart;
#[cfg(windows)]
#[path = "../../desktop/src-tauri/src/fonts.rs"]
#[allow(dead_code)]
mod fonts;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
mod ssh;
#[cfg(windows)]
mod ssh_hosts;

use arco_proto::{ThreadEvent, ThreadSummary, rpc::ServerEvent};
use backend::{Backend, Command, Update};
use cpui::{App, Ui};
#[cfg(not(windows))]
use cpui::{Bitmap, Options};
use document::{Block, Picture, Run};
use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Instant};
use timeline::Timeline;

#[derive(Default)]
enum Shutdown {
    #[default]
    Running,
    Drafts(ExitAction),
    Backend(ExitAction),
    FinalDrafts(ExitAction),
    Failed(String),
}

enum ExitAction {
    Quit,
    #[cfg(windows)]
    Update(native_updater::Installer),
    #[cfg(windows)]
    PrepareUpdate(native_updater::Installer),
}

#[derive(Default)]
struct Conversation {
    codex_manager: codex_manager::Manager,
    quit_check: quit::Check,
    core: std::sync::Weak<arco_core::Core>,
    core_runtime: Option<tokio::runtime::Handle>,
    draft_warmup: Option<chat::DraftWarmup>,
    product: application::Product,
    workspace: workspace::Workspace,
    child: child::State,
    #[cfg(windows)]
    ssh: ssh::Terminals,
    #[cfg(windows)]
    shell: Option<shell::Shell>,
    backend: Option<Backend>,
    shutdown: Shutdown,
    catalog: Vec<ThreadSummary>,
    catalog_pending: bool,
    selected: String,
    restoring_thread: bool,
    generation: u64,
    opening: bool,
    open_error: Option<String>,
    loading: bool,
    has_more: bool,
    snapshot_seq: u64,
    history_before: Option<u64>,
    seq: u64,
    pending: Vec<(u64, ThreadEvent)>,
    history: history_load::History,
    upward: history_load::Upward,
    timeline: Timeline,
    recent: hot_sessions::Cache,
    snapshot_ready: bool,
    drafts: HashMap<String, String>,
    bookmarks: HashMap<String, (u64, usize, f32)>,
    restore: Option<(u64, usize, f32)>,
    find_reveal: Option<u64>,
    search_jump: Option<(String, String)>,
    pinned: Option<((u64, usize, f32), u8)>,
    status: String,
    /// Counts statuses set through `report`, so the same failure from a new attempt shows again.
    status_serial: u64,
    /// The status last shown as a toast, so each new one shows once.
    toasted_status: (String, u64),
    math: Math,
    inline_images: inline_images::Images,
    #[cfg(windows)]
    voice: voice::Voice,
    viewer: image_viewer::Viewer,
    /// Items that arrived live, fading in.
    arrivals: fade::Arrivals,
    /// The generation and timeline live revision last seen at the end, for the unseen dot.
    seen_latest: (u64, u64),
    /// The running turn's clock: thread, last turn end before it, and when it started.
    working_since: Option<(String, Option<u64>, Instant)>,
}

impl Conversation {
    fn request(&self, c: Command) {
        if let Some(b) = &self.backend {
            b.send(c)
        }
    }
    fn shutting_down(&self) -> bool {
        !matches!(self.shutdown, Shutdown::Running)
    }
    fn request_shutdown(&mut self) {
        self.begin_shutdown(ExitAction::Quit);
    }
    fn begin_shutdown(&mut self, action: ExitAction) {
        if matches!(
            self.shutdown,
            Shutdown::Drafts(_) | Shutdown::Backend(_) | Shutdown::FinalDrafts(_)
        ) {
            return;
        }
        self.product.confirm = None;
        self.product.confirm_shown = None;
        #[cfg(windows)]
        self.cancel_voice();
        self.history.cancel(history_load::Lane::Main);
        self.history.cancel(history_load::Lane::Child);
        self.flush_shutdown_drafts();
        self.shutdown = Shutdown::Drafts(action);
    }
    fn poll_shutdown(&mut self) -> bool {
        let action = match std::mem::take(&mut self.shutdown) {
            Shutdown::Drafts(action) => {
                if !self.product.connected {
                    self.settle_disconnected_delivery();
                }
                self.flush_shutdown_drafts();
                if !self.shutdown_drafts_saved() || self.pending_delivery() {
                    self.shutdown = Shutdown::Drafts(action);
                    return false;
                }
                #[cfg(windows)]
                if !self.poll_voice_shutdown() {
                    self.shutdown = Shutdown::Drafts(action);
                    return false;
                }
                #[cfg(windows)]
                if let ExitAction::PrepareUpdate(installer) = action {
                    drop(std::mem::take(&mut self.ssh));
                    installer.prepare();
                    return false;
                }
                if let Some(backend) = &mut self.backend {
                    backend.request_shutdown();
                }
                action
            }
            Shutdown::Backend(action) => action,
            Shutdown::FinalDrafts(action) => {
                self.flush_shutdown_drafts();
                if !self.shutdown_drafts_saved() || !self.finish_draft_shutdown() {
                    self.shutdown = Shutdown::FinalDrafts(action);
                    return false;
                }
                return self.finish_shutdown(action);
            }
            other => {
                self.shutdown = other;
                return false;
            }
        };
        if self
            .backend
            .as_ref()
            .is_some_and(|backend| !backend.shutdown_finished() || !backend.updates_drained())
        {
            self.shutdown = Shutdown::Backend(action);
            return false;
        }
        self.flush_shutdown_drafts();
        self.shutdown = Shutdown::FinalDrafts(action);
        false
    }
    fn finish_shutdown(&mut self, action: ExitAction) -> bool {
        match action {
            ExitAction::Quit => {
                self.shutdown = Shutdown::FinalDrafts(ExitAction::Quit);
                true
            }
            #[cfg(windows)]
            ExitAction::Update(installer) => match installer.launch() {
                Ok(()) => {
                    self.shutdown = Shutdown::FinalDrafts(ExitAction::Quit);
                    true
                }
                Err(error) => {
                    self.shutdown = Shutdown::Failed(error);
                    false
                }
            },
            #[cfg(windows)]
            ExitAction::PrepareUpdate(_) => {
                unreachable!("update preparation precedes backend shutdown")
            }
        }
    }
    fn shutdown_ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_themes(
            assets::theme(&self.product.prefs, false),
            assets::theme(&self.product.prefs, true),
        );
        assets::set_current(&self.product.prefs, ui.theme().is_dark());
        ui.column().fill().center().gap(12).children(|ui| {
            let key = if matches!(
                self.shutdown,
                Shutdown::Drafts(_) | Shutdown::FinalDrafts(_)
            ) {
                "common.save"
            } else {
                "common.close"
            };
            if let Shutdown::Failed(error) = &self.shutdown {
                ui.text(error).w(480).selectable();
                if ui.button(assets::t("common.close")).clicked() {
                    self.request_shutdown();
                }
            } else {
                ui.spinner().size(20);
                ui.text(format!("{}…", assets::t(key))).muted();
                if let Some(error) = self.draft_error() {
                    ui.text(error).w(480).selectable();
                    if ui.button(assets::t("common.retry")).clicked() {
                        self.retry_drafts();
                    }
                }
            }
        });
        ui.request_repaint_after(std::time::Duration::from_millis(50));
        chrome::controls(ui);
    }
    fn refresh(&mut self) {
        if !self.product.ready || self.drafts_loading() {
            self.product.catalog_again = true;
            return;
        }
        if self.catalog_pending {
            self.product.catalog_again = true;
            return;
        }
        if !self.catalog_pending {
            self.catalog_pending = true;
            self.product.catalog_again = false;
            self.product.catalog_started = self.product.catalog_clock;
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
        if let Some(cursor) = self.product.catalog_cursor.clone() {
            self.catalog_pending = true;
            self.product.catalog_started = self.product.catalog_clock;
            self.request(Command::More(serde_json::json!(catalogue::root_params(
                &self.product.prefs,
                Some(cursor)
            ))));
        }
    }
    fn reopen(&mut self) {
        self.activate_thread(self.selected.clone(), true);
    }
    fn open(&mut self, id: String) {
        self.activate_thread(id, false);
    }
    fn activate_thread(&mut self, id: String, refresh: bool) {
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
        if switching {
            self.close_child();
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
        self.product.find_results = serde_json::Value::Null;
        self.product.find_at = 0;
        self.product.find_total = 0;
        #[cfg(windows)]
        self.cancel_voice();
        self.product.settings_page = None;
        if self.product.visible {
            self.clear_unread(&id);
        }
        #[cfg(windows)]
        if let Some(shell) = &self.shell {
            shell.remove_notification(&id);
        }
        self.generation += 1;
        self.arrivals.clear();
        self.product.raw.clear();
        self.product.new_thread_open = false;
        self.selected = id;
        self.product.past = Default::default();
        self.product.inactive_route = None;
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
            .catalog_ids
            .get(&self.selected)
            .and_then(|&at| self.catalog.get(at))
            .cloned();
        if switching {
            self.clear_session_snapshot();
        }
        let dirty = cached.as_ref().is_some_and(|state| state.dirty.is_some());
        let restored = cached.is_some();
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
            None
        } else {
            self.bookmarks.get(&self.selected).copied()
        };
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
    fn fail_open(&mut self, message: &str) {
        self.cancel_main_history();
        if std::mem::take(&mut self.opening) {
            self.open_error = Some(message.to_owned());
            self.pending.clear();
        }
    }
    fn earlier(&mut self) {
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
    fn set_item(&mut self, item: arco_proto::Item) {
        if matches!(&item.kind, arco_proto::ItemKind::Request(request) if request.resolution.is_some())
        {
            self.product
                .question_drafts
                .remove(&(self.selected.clone(), item.id.clone()));
        }
        self.timeline
            .projection
            .set_running(work_projection::running(self.product.thread.as_ref()));
        self.timeline.set_live(item);
    }
    fn event(&mut self, seq: u64, event: ThreadEvent) {
        if self.history_event_buffering() {
            self.buffer_history_event(seq, event);
            return;
        }
        if seq <= self.seq {
            return;
        }
        if seq != self.seq + 1 {
            self.reopen();
            return;
        }
        self.seq = seq;
        self.product.raw.dirty = true;
        if self.pinned.is_none()
            && matches!(
                &event,
                ThreadEvent::TextDelta { .. }
                    | ThreadEvent::ItemAdded { .. }
                    | ThreadEvent::ItemUpdated { .. }
            )
            && let Some(&bookmark) = self.bookmarks.get(&self.selected)
        {
            self.pinned = Some((bookmark, 2));
        }
        match event {
            ThreadEvent::ItemAdded { item } => {
                if self.snapshot_ready && !self.opening {
                    self.arrivals.add(item.ordinal);
                }
                self.set_item(item)
            }
            ThreadEvent::ItemUpdated { item } => self.set_item(item),
            ThreadEvent::TextDelta { item_id, delta } => self.timeline.delta(&item_id, &delta),
            ThreadEvent::Summary { thread } => {
                self.notice_transition(&thread);
                self.upsert(vec![thread]);
            }
            ThreadEvent::Options { options } => {
                *self.product.revisions.entry("options").or_default() += 1;
                self.product.replace_options(options);
            }
            ThreadEvent::Commands { commands } => {
                self.product.commands = commands;
                self.invalidate_completions();
            }
            ThreadEvent::Usage { usage } => self.product.usage = usage,
            ThreadEvent::Queue { messages } => self.product.queue = messages,
        }
    }
    fn server_event(&mut self, event: ServerEvent) {
        match event {
            ServerEvent::Thread {
                thread_id,
                seq,
                event,
            } if thread_id == self.child.id => self.child_event(seq, event),
            ServerEvent::Thread {
                thread_id,
                seq,
                event,
            } if thread_id == self.selected => self.event(seq, event),
            ServerEvent::Thread {
                thread_id,
                seq,
                event,
            } => {
                if !self.recent.event(&thread_id, seq, event).is_empty() {
                    self.sync_subscriptions();
                }
            }
            ServerEvent::IndexProgress { done: true, .. } => self.refresh(),
            ServerEvent::ThreadsRemoved { thread_ids } => self.remove_threads(thread_ids),
            ServerEvent::ThreadsUpserted { threads } => {
                for thread in &threads {
                    self.notice_transition(thread);
                }
                self.upsert(threads);
            }
            ServerEvent::ThreadCompleted { thread } => {
                self.refresh_workspace_after_turn(thread.cwd.as_deref());
                self.notice_completion(thread)
            }
            ServerEvent::AgentsUpdated { agents } => {
                self.supersede_fetch("agents");
                self.product.agents = agents;
                self.finish_auth_if_ready();
                self.product.sidebar_dirty = true;
                self.restore_new_target();
            }
            ServerEvent::ProjectsUpdated { projects } => {
                self.supersede_fetch("projects");
                self.replace_projects(projects);
            }
            ServerEvent::AppNavigate { thread_id } => self.open(thread_id),
            ServerEvent::UpdateProgress {
                stage,
                downloaded_bytes,
                total_bytes,
                done,
                error,
            } => {
                self.product.update["progress"] = serde_json::json!({"stage":stage,"downloadedBytes":downloaded_bytes,"totalBytes":total_bytes,"done":done,"error":error});
            }
            ServerEvent::AgentChanged { agent } => {
                if let Some(old) = self
                    .product
                    .agents
                    .iter_mut()
                    .find(|old| old.id == agent.id)
                {
                    *old = agent;
                } else {
                    self.product.agents.push(agent);
                }
                self.product.sidebar_dirty = true;
                self.restore_new_target();
                self.finish_auth_if_ready();
            }
            #[cfg(windows)]
            ServerEvent::VoiceProgress {
                stage,
                downloaded_bytes,
                total_bytes,
                done,
                error,
            } => {
                self.voice.progress = serde_json::json!({"stage":stage,"downloadedBytes":downloaded_bytes,"totalBytes":total_bytes,"done":done,"error":error});
                if done {
                    self.refresh_voice();
                }
            }
            ServerEvent::RemoteUpdated { status } => {
                self.supersede_fetch("remote");
                self.product.remote = serde_json::to_value(status).unwrap_or_default()
            }
            ServerEvent::AppResync {} => {
                self.recent
                    .mark_all_dirty(hot_sessions::DirtyReason::Resync);
                self.resync_global_state();
                self.refresh();
                if !self.selected.is_empty() {
                    self.reopen()
                }
                self.reload_child();
            }
            _ => {}
        }
    }

    fn update_model(&mut self, update: Update) {
        match update {
            Update::Connected(info) => {
                self.recent.clear();
                self.product.pref_store.reset_transport();
                self.product.raw.loading = false;
                self.product.raw.dirty = true;
                self.product.notices.reset_transport();
                self.product.connected = true;
                self.product.app_info = Some(info);
                self.status.clear();
                self.catalog_pending = false;
                self.product.ready = false;
                self.product.new_options = Default::default();
                self.initialize();
                self.fetch(
                    "app.presence",
                    serde_json::json!({"visible":self.product.visible}),
                    "ignore",
                );
                if !self.selected.is_empty() {
                    self.reopen();
                }
                self.reload_child();
            }
            Update::Disconnected(message) => {
                self.recent
                    .mark_all_dirty(hot_sessions::DirtyReason::Disconnected);
                self.snapshot_ready = false;
                self.product.pref_store.reset_transport();
                self.product.connected = false;
                self.fail_open(&message);
                #[cfg(windows)]
                self.cancel_voice();
                self.status = message;
            }
            Update::ThreadFailed(g, code, message) if g == self.generation => {
                self.loading = false;
                if self.restoring_thread && code == "not_found" {
                    // The saved conversation was removed while Arco was closed.
                    self.remove_threads(vec![self.selected.clone()]);
                } else if code == "history_changed" {
                    self.reopen();
                } else {
                    self.fail_open(&message);
                    self.status = message;
                }
            }
            Update::Core(core, runtime) => {
                self.core = core;
                self.core_runtime = Some(runtime);
                self.draft_warmup = None;
            }
            Update::Badge(count) => self.product.host_badge = count,
            Update::Language(language) => {
                self.product.host_language = Some(assets::language(
                    &serde_json::json!({"language":language.unwrap_or_else(||"system".into())}),
                ))
            }
            Update::Notify(notification) => self.product.notifications.push(notification),
            Update::More(threads, cursor, reset) => {
                self.catalog_pending = false;
                self.product.catalog_cursor = cursor;
                self.product.catalog_loaded = true;
                if reset {
                    self.reset_catalogue(threads, self.product.catalog_started);
                    self.restore_unread();
                } else {
                    self.upsert_page(threads, self.product.catalog_started);
                }
                if self.product.catalog_again {
                    self.refresh();
                }
            }
            Update::Opened(g, open) if g == self.generation => {
                if self.selected == open.thread.id {
                    // Remember the successful reply, even during multi-frame layout.
                    self.remember_thread(true);
                }
                if self.restoring_thread {
                    startup_trace::process_mark("previous-conversation-opened");
                    self.restoring_thread = false;
                    // This conversation can be outside the first catalogue page.
                    if !self.product.catalog_ids.contains_key(&open.thread.id) {
                        self.upsert(vec![open.thread.clone()]);
                    }
                }
                self.begin_history_open(g, *open);
            }
            Update::Earlier(g, page) if g == self.generation => {
                self.begin_history_earlier(g, page);
            }
            Update::Deltas(mut run) => {
                let last = run.last();
                if run.thread == self.selected
                    && run.thread != self.child.id
                    && !self.history_event_buffering()
                {
                    if last <= self.seq {
                        return;
                    }
                    if self.seq.saturating_add(1) < run.first {
                        self.reopen();
                        return;
                    }
                    let text = if self.seq >= run.first {
                        run.text
                            .split_off(run.ends[(self.seq - run.first) as usize])
                    } else {
                        run.text
                    };
                    self.seq = last - 1;
                    self.event(
                        last,
                        ThreadEvent::TextDelta {
                            item_id: run.item,
                            delta: text,
                        },
                    );
                } else {
                    // Pending snapshots and child subscriptions replay against their own sequence.
                    let mut begin = 0;
                    for (index, end) in run.ends.into_iter().enumerate() {
                        let seq = run.first + index as u64;
                        let event = ThreadEvent::TextDelta {
                            item_id: run.item.clone(),
                            delta: run.text[begin..end].to_owned(),
                        };
                        if run.thread == self.child.id {
                            self.child_event(seq, event);
                        } else if run.thread == self.selected {
                            self.event(seq, event);
                        } else if !self.recent.event(&run.thread, seq, event).is_empty() {
                            self.sync_subscriptions();
                        }
                        begin = end;
                    }
                }
            }
            Update::Event(event) => self.server_event(std::sync::Arc::unwrap_or_clone(event)),
            Update::Stopped(message) => {
                self.recent.clear();
                self.snapshot_ready = false;
                self.product.connected = false;
                self.fail_open(&message);
                self.loading = false;
                let pending: Vec<_> = self.product.pending.keys().copied().collect();
                for id in pending {
                    self.reject_reply(id, "delivery_unknown".into(), message.clone());
                }
                self.product.pending_sends.clear();
                self.update_model(Update::Failed(message));
            }
            Update::Failed(e) => {
                self.status = e;
                self.catalog_pending = false;
            }
            Update::Reply(id, value) => self.receive_reply(id, value),
            Update::Rejected(id, code, message) => self.reject_reply(id, code, message),
            _ => {}
        }
    }

    fn conversation(&mut self, ui: &mut Ui<'_>) {
        ui.global_key(("primary-conversation", self.generation), |ui| {
            self.conversation_inner(ui)
        });
    }
    fn conversation_inner(&mut self, ui: &mut Ui<'_>) {
        if self.selected.is_empty() && !self.product.new_thread_open {
            ui.row()
                .absolute()
                .top(0)
                .left(0)
                .w_fill()
                .h(48)
                .drag_window()
                .children(|_| {});
            if self.awaiting_last_thread() {
                self.launch_progress(ui, true);
            } else {
                self.welcome(ui);
            }
            return;
        }
        let title = self
            .product
            .thread
            .as_ref()
            .map_or_else(|| "Arco".into(), |t| single_line(&t.title));
        let sidebar = if self.product.prefs["sidebarCollapsed"] == true {
            48.
        } else {
            self.product.prefs["sidebarWidth"].as_f64().unwrap_or(256.) as f32
        };
        let horizontal = self.workspace.open && ui.window_size().0 - sidebar >= 768.
            || self.child.visible() && ui.window_size().0 >= 768.;
        let place = self.header_place();
        // The original hides the project below a 30rem header.
        let roomy = ui.available_width() >= 480.;
        ui.row()
            .w_fill()
            .h(48)
            .items_center()
            .px(18)
            .pr(if horizontal {
                8.
            } else {
                chrome::CAPTION_WIDTH
            })
            .drag_window()
            .children(|ui| {
                // The original's breadcrumb: the agent's mark and the project, then the title.
                if let Some((agent, project)) = &place {
                    ui.row().gap(6).pr(6).items_center().children(|ui| {
                        let icon = assets::icon(ui, agent, true);
                        ui.image(&icon).size(18, 18);
                        if let Some(project) = project.as_deref().filter(|_| roomy) {
                            let font = cpui::Font::ui(ui.theme().text_size(14.));
                            const PROJECT_MAX: f32 = 104.;
                            let clipped =
                                ui.font_system().measure(font, project) > PROJECT_MAX + 0.5;
                            ui.row().max_w(PROJECT_MAX).children(|ui| {
                                let text = ui.text(project).text_size(14.).muted().truncate();
                                // Only a name cut short repeats itself in a tooltip.
                                if clipped {
                                    text.tooltip(project);
                                }
                            });
                            let chevron = assets::icon_color_at(
                                ui,
                                "chevron-right",
                                false,
                                ui.theme().muted_foreground.alpha(0.45),
                                16.,
                            );
                            ui.image(&chevron).size(16, 16);
                        }
                    });
                }
                // A title is often the whole first prompt; wrapped, it overflows the 48-pixel
                // header and paints under the timeline, which has no background of its own.
                // Leave the last third of the title slot clear. The project and window
                // actions keep their intrinsic widths even as the pane is resized.
                let shown = ui.row().w_fill().gap(0).items_center().children(|ui| {
                    ui.text(&title)
                        .font_medium()
                        .w(cpui::Sizing::Percent(2. / 3.))
                        .truncate()
                        .response()
                });
                // Only a title cut short repeats itself in a tooltip.
                let font = cpui::Font::ui(ui.theme().font_size).weight(cpui::FontWeight::MEDIUM);
                assets::tooltip_if_clipped(ui, &shown, &title, font, shown.rect().w);
                if header_button(ui, "git-diff", crate::assets::t("changes.title")) {
                    self.show_workspace("changes");
                }
                if header_button(ui, "file-search", crate::assets::t("files.title")) {
                    self.show_workspace("files");
                }
                if header_button(ui, "search", crate::assets::t("find.placeholder")) {
                    if self.product.find_open {
                        self.close_find();
                    } else {
                        self.product.find_open = true;
                    }
                }
                let more_icon = assets::icon(ui, "ellipsis", false);
                let more = ui
                    .button(crate::assets::t("thread.more"))
                    .icon(&more_icon)
                    .icon_size(HEADER_ICON)
                    .icon_only()
                    .tooltip(crate::assets::t("thread.more"))
                    .ghost()
                    .response();
                ui.dropdown_menu(&more).children(|ui| {
                    let children = assets::icon(ui, "layers", false);
                    let log = assets::icon(ui, "file-text", false);
                    let side = assets::icon(ui, "message-square", false);
                    let fork = assets::icon(ui, "git-fork", false);
                    if ui
                        .menu_item(
                            assets::t("drawer.children").replace(
                                "{n}",
                                &self
                                    .product
                                    .thread
                                    .as_ref()
                                    .map_or(0, |t| t.child_count)
                                    .to_string(),
                            ),
                        )
                        .icon(&children)
                        .disabled(
                            self.product
                                .thread
                                .as_ref()
                                .is_none_or(|t| t.child_count == 0),
                        )
                        .clicked()
                    {
                        self.open_children(self.selected.clone());
                    }
                    if ui
                        .menu_item(crate::assets::t("thread.rawLog"))
                        .icon(&log)
                        .clicked()
                    {
                        self.product.raw_open = true;
                    }
                    if self.side_supported()
                        && ui.menu_item(assets::t("side.title")).icon(&side).clicked()
                    {
                        self.show_workspace("side");
                    }
                    let caps = self.history_caps();
                    if ui
                        .menu_item(assets::t("thread.fork"))
                        .icon(&fork)
                        .disabled(!caps.idle || !caps.fork.whole)
                        .clicked()
                    {
                        self.action(
                            "threads.fork",
                            serde_json::json!({"threadId":self.selected}),
                        );
                    }
                });
            });
        self.status_toast(ui);
        let width = ui.available_width();
        let max = match self.product.prefs["chatWidth"].as_str() {
            Some("wide") => 960.,
            Some("full") => width,
            _ => 736.,
        };
        let inset = ((width - max) * 0.5).max(20.);
        if self.selected.is_empty() {
            self.new_view(ui);
            return;
        }
        self.find_bar(ui);
        if self.history_placeholder(ui, inset) {
            return;
        }
        let generation = self.generation;
        let mut clicked_link = None;
        let mut editor_path = None;
        let cwd = self
            .product
            .thread
            .as_ref()
            .and_then(|thread| thread.cwd.as_deref())
            .unwrap_or(&self.product.cwd)
            .to_owned();
        self.timeline
            .projection
            .set_running(work_projection::running(self.product.thread.as_ref()));
        if (self.find_reveal.is_some() || self.search_jump.is_some()) && ui.input().scroll != 0. {
            self.cancel_find_reveal();
        }
        if let Some(ordinal) = self.find_reveal {
            if self.timeline.projection.contains(ordinal) {
                self.timeline.projection.expand(ordinal);
                self.timeline.user_folds.reveal(ordinal);
            } else if !self.has_more && !self.opening {
                self.cancel_find_reveal();
            }
        }
        let caps = self.history_caps();
        let mut message_action = None;
        let mut list_response = None;
        let mut group_toggle = None;
        let mut tool_requests = Vec::new();
        let mut child_navigation = None;
        let mut responses = Vec::new();
        let history_busy =
            self.opening || self.loading || self.history.active(history_load::Lane::Main);
        let working_since = self.working_since();
        ui.key(generation, |ui| {
            ui.column().fill().children(|ui| {
                let rows = &self.timeline.rows;
                let projection = &self.timeline.projection;
                let actions = &self.timeline.actions;
                let math = &mut self.math;
                let images = &mut self.inline_images;
                let viewer = &mut self.viewer;
                let group = self.selected.as_str();
                let thoughts = &mut self.timeline.thoughts;
                let thought_rows = &self.timeline.thought_rows;
                let folds = &mut self.timeline.user_folds;
                let tools = work_log::Tools {
                    tools: &mut self.timeline.tools,
                    rows: &self.timeline.tool_rows,
                    disclosures: &mut self.product.tool_disclosures,
                    loads: &mut self.product.tool_loads,
                    requests: &mut tool_requests,
                    selected: group,
                    connected: self.product.connected,
                    cwd: &cwd,
                    wrap: self.product.prefs["codeWrap"] != false,
                    open_file: &mut editor_path,
                    catalog: &self.catalog,
                    catalog_ids: &self.product.catalog_ids,
                    navigate: &mut child_navigation,
                    active_child: Some(&self.child.id),
                    agents: &self.product.agents,
                    unobserved_before: work_log::cutoff(
                        self.product.thread.as_ref(),
                        self.timeline.last_end,
                    ),
                };
                let mut view = timeline_view::View {
                    previous: None,
                    projection,
                    requests: &self.timeline.requests,
                    forms: &mut self.product.question_drafts,
                    responses: &mut responses,
                    responding: None,
                    rows,
                    thoughts,
                    thought_rows,
                    folds,
                    tools,
                    math,
                    images,
                    cwd: &cwd,
                    group,
                };
                let past = &self.product.past;
                // On return to an older member its native prefix already occurs
                // in the logical segments. Keep its live suffix in the normal renderer.
                let first = past.first;
                let trim = if first == 0 {
                    0
                } else {
                    let mut left = 0;
                    let mut right = projection.len();
                    while left < right {
                        let mid = (left + right) / 2;
                        if projection.at(mid).is_some_and(|row| row.anchor().0 < first) {
                            left = mid + 1;
                        } else {
                            right = mid;
                        }
                    }
                    left
                };
                let native_more =
                    self.has_more && trim == 0 && (first == 0 || !projection.contains(first));
                let history_rows = if native_more {
                    0
                } else {
                    past.rows.len() + usize::from(past.next.is_some() || past.failed)
                };
                let more = history_rows + native_more as usize;
                let mut previous = false;
                let zh = assets::language(&self.product.prefs).starts_with("zh");
                let arrivals = &self.arrivals;
                let mut older = false;
                let items = projection.len() - trim + more;
                // An opaque viewport lets CPUI reuse lines shifted by a whole pixel.
                let viewport = cpui::Style::column().fill().bg(ui.theme().background);
                let list = ui
                    .list(items + working_since.is_some() as usize)
                    .estimated_row_height(40)
                    .style(viewport)
                    .stick_to_end()
                    .row_key(|i| {
                        if i < history_rows {
                            (5u8, 0u64, history_rows - i)
                        } else if i < more {
                            (0u8, 0u64, 0usize)
                        } else if i == items {
                            (3u8, 0u64, 0usize)
                        } else {
                            projection.at(i - more + trim).unwrap().key()
                        }
                    })
                    .show(|ui, i| {
                        if i < history_rows {
                            previous |= past.paint(ui, history_rows - 1 - i, inset, zh);
                            return;
                        }
                        if i < more {
                            history_load::older_row(ui, history_busy);
                            return;
                        }
                        if let Some(since) = working_since.filter(|_| i == items) {
                            work_log::working(ui, inset, since);
                            ui.column().h(32).children(|_| {});
                            return;
                        }
                        let visible = projection.at(i - more + trim).unwrap();
                        let arrived = arrivals.opacity(ui, visible.anchor().0);
                        // Virtual rows are horizontal. A growing child would retain
                        // the longest token as its minimum, widening the whole row.
                        let row = ui.column().w(cpui::Sizing::Percent(1.)).opacity(arrived);
                        row.children(|ui| {
                            let (paint, body, position) = view.row_with_response(
                                ui,
                                i - more + trim,
                                visible,
                                inset,
                                &mut group_toggle,
                            );
                            if let Some(action) = paint {
                                match action {
                                    PaintAction::Picture(open) => viewer.open(ui, open),
                                    PaintAction::Link(link) => clicked_link = Some(link),
                                }
                            }
                            if let work_projection::Visible::Item { ordinal, .. } = visible
                                && rows
                                    .get(position + 1)
                                    .is_none_or(|next| next.ordinal != ordinal)
                                && let Some(action) = history_actions::row_with_message(
                                    ui, actions, projection, ordinal, &caps, inset, &body,
                                )
                            {
                                message_action = Some(action);
                            }
                            if i + 1 == items && working_since.is_none() {
                                ui.column().h(32).children(|_| {});
                            }
                        });
                    });
                list_response = Some(list);
                let at_end = ui.is_scrolled_to_end(&list);
                let revision = self.timeline.live_revision;
                if at_end || self.seen_latest.0 != generation {
                    self.seen_latest = (generation, revision);
                }
                let unseen = revision > self.seen_latest.1;
                // The original hides the rail while find is open.
                let rail_jump = if self.product.find_open {
                    None
                } else {
                    let reading = ui
                        .top_row(&list)
                        .0
                        .checked_sub(more)
                        .and_then(|at| projection.at(at + trim))
                        .map(|visible| visible.anchor().0);
                    self.timeline.rail.show(ui, reading)
                };
                let jump = !at_end && jump_latest_button(ui, inset + 24., unseen);
                if let Some(ordinal) = rail_jump {
                    self.find_reveal = None;
                    self.pinned = None;
                    self.restore = Some((ordinal, 0, 0.));
                }
                let (top, offset) = ui.top_row(&list);
                let input = ui.input();
                let scrolling =
                    input.scroll < 0. || input.down || input.touch_scroll || !input.keys.is_empty();
                // A wheel turned at the top of a short thread does not move the list.
                let wheel_at_top = top <= more + 1 && list.hovered() && input.scroll < 0.;
                let metrics = ui
                    .scroll_metrics(&list)
                    .map(|metrics| (metrics.offset, metrics.viewport));
                let upward = self
                    .upward
                    .reached(generation, metrics, scrolling, Instant::now());
                older |= native_more && !history_busy && (upward || wheel_at_top);
                previous |= !native_more
                    && past.next.is_some()
                    && !past.failed
                    && !past.pending
                    && top == 0
                    && scrolling;
                if ui.input().scroll != 0. || ui.input().pressed {
                    self.pinned = None;
                }
                if ui.input().scroll != 0. || jump {
                    self.timeline.rail.follow_reading();
                }
                if jump {
                    self.cancel_find_reveal();
                    self.pinned = None;
                    self.restore = None;
                    self.bookmarks.remove(&self.selected);
                    ui.scroll_to_end(&list);
                } else if let Some(((ordinal, part, y), frames)) = self.pinned {
                    let row = projection.position(ordinal, part);
                    if projection.contains(ordinal) {
                        ui.set_top_row(&list, row.saturating_sub(trim) + more, y);
                    }
                    self.pinned =
                        (frames > 1).then_some(((ordinal, part, y), frames.saturating_sub(1)));
                } else if let Some((ordinal, part, y)) = self.restore {
                    let at = projection.position(ordinal, part);
                    if projection.contains(ordinal) || (!self.has_more && !self.opening) {
                        ui.set_top_row(&list, at.saturating_sub(trim) + more, y);
                        self.restore = None;
                        if self.find_reveal == Some(ordinal) {
                            self.find_reveal = None;
                        }
                    } else {
                        older = true
                    }
                } else if ui.is_scrolled_to_end(&list) {
                    self.bookmarks.remove(&self.selected);
                } else if let Some(visible) =
                    top.checked_sub(more).and_then(|i| projection.at(i + trim))
                {
                    let (ordinal, part) = visible.anchor();
                    self.bookmarks
                        .insert(self.selected.clone(), (ordinal, part, offset));
                }
                if previous {
                    self.request_past();
                } else if older {
                    self.earlier()
                }
            });
        });
        if let Some(response) = list_response {
            self.selection_actions(ui, &response);
        }
        if let Some(action) = message_action {
            self.history_action(action);
        }
        if let Some(ordinal) = group_toggle {
            self.timeline.projection.toggle(ordinal);
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        if let Some((ordinal, part)) = self.timeline.user_folds.code.take() {
            self.timeline.toggle_code(ordinal, part);
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        for (id, ordinal, revision) in tool_requests {
            self.rpc(
                "threads.items",
                serde_json::json!({"threadId":self.selected,"before":ordinal+1,"limit":1}),
                application::Pending::Tool {
                    generation: self.generation,
                    id,
                    ordinal,
                    revision,
                },
            );
        }
        if let Some(child) = child_navigation {
            self.open_child(child, None);
        }
        if let Some(link) = clicked_link {
            self.open_link(&link);
        }
        if let Some(path) = editor_path {
            self.action(
                "workspace.openExternal",
                serde_json::json!({"cwd":cwd,"target":"editor","path":path}),
            );
        }
        if let Some(range) = ui.take_selection_copy(("conversation", &self.selected)) {
            ui.copy_text(self.timeline.selection_text(range));
        }
        self.composer(ui, inset);
    }
    /// The open thread's agent, project label and folder for the header breadcrumb: the
    /// project's own name when the folder is one, else the folder's last segment.
    fn header_place(&self) -> Option<(String, Option<String>)> {
        let thread = self.product.thread.as_ref()?;
        let cwd = thread
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|cwd| !cwd.is_empty());
        let project = cwd.map(|cwd| {
            let key = sidebar::path_key(cwd);
            self.project_by_key(&key)
                .map(|project| project.name.clone())
                .unwrap_or_else(|| {
                    let trimmed = cwd.trim_end_matches(['\\', '/']);
                    trimmed
                        .rsplit(['\\', '/'])
                        .next()
                        .unwrap_or(trimmed)
                        .to_owned()
                })
        });
        Some((thread.agent_id.clone(), project))
    }
    /// When the running turn started, while nothing in it shows progress yet: the original's
    /// working row then fills the gap between the sent message and the first thought or tool.
    fn working_since(&mut self) -> Option<Instant> {
        let running = self
            .product
            .thread
            .as_ref()
            .is_some_and(|thread| thread.status == arco_proto::ThreadStatus::Running);
        if !running || self.opening || self.timeline.live_tail() {
            return None;
        }
        let end = self.timeline.last_end;
        if let Some((thread, last_end, since)) = &self.working_since
            && *thread == self.selected
            && *last_end == end
        {
            return Some(*since);
        }
        // The sent message's time keeps the clock across reopening; a clock far off is ignored.
        let now = Instant::now();
        let wall = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as i64);
        let since = self
            .timeline
            .turn_sent()
            .map(|sent| wall - sent)
            .filter(|ago| (0..3_600_000).contains(ago))
            .and_then(|ago| now.checked_sub(std::time::Duration::from_millis(ago as u64)))
            .unwrap_or(now);
        self.working_since = Some((self.selected.clone(), end, since));
        Some(since)
    }
    fn history_placeholder(&mut self, ui: &mut Ui<'_>, inset: f32) -> bool {
        if self.timeline.oldest.is_some() {
            return false;
        }
        if self.opening {
            if self.restoring_thread {
                self.launch_progress(ui, true);
            } else {
                ui.column().fill().pt(64).items_center().children(|ui| {
                    ui.spinner()
                        .size(20)
                        .aria_label(assets::t("common.loading"));
                });
            }
            self.composer(ui, inset);
        } else if let Some(error) = self.open_error.clone() {
            let mut retry = false;
            ui.column()
                .fill()
                .center()
                .gap(12)
                .px(inset)
                .children(|ui| {
                    ui.text(assets::t("thread.notFound")).text_sm().muted();
                    let width = ui.available_width().min(512.);
                    ui.text(error)
                        .w(width)
                        .text_align(cpui::Align::Center)
                        .text_size(12.)
                        .muted()
                        .selectable();
                    retry = ui
                        .button(assets::t("common.retry"))
                        .small()
                        .disabled(!self.product.connected)
                        .clicked();
                });
            if retry {
                self.reopen();
            }
        } else if !work_projection::running(self.product.thread.as_ref()) {
            ui.column()
                .fill()
                .pt(64)
                .px(inset)
                .items_center()
                .children(|ui| {
                    ui.text(assets::t("thread.empty")).text_sm().muted();
                });
            self.composer(ui, inset);
        } else {
            return false;
        }
        true
    }
    fn image_dialog(&mut self, ui: &mut Ui<'_>) {
        self.viewer.show(ui);
    }
    /// Shows a new status as the original does: a toast at the window's edge, which leaves the
    /// layout alone, rather than an unpadded line between the header and the timeline.
    /// A failure of something the user just did, shown even when it repeats the last one.
    pub(crate) fn report(&mut self, message: String) {
        self.status = message;
        self.status_serial += 1;
    }
    fn status_toast(&mut self, ui: &mut Ui<'_>) {
        if self.status == self.toasted_status.0 && self.status_serial == self.toasted_status.1 {
            return;
        }
        self.toasted_status = (self.status.clone(), self.status_serial);
        if self.status.is_empty() || self.open_error.as_ref() == Some(&self.status) {
            return;
        }
        let (icon, role, seconds) = status_kind(&self.status);
        let icon = assets::icon_color_at(ui, icon, false, work_header::token(role), 16.);
        ui.toast(&self.status)
            .icon(&icon)
            .duration(std::time::Duration::from_secs(seconds));
    }
}
/// The original's toast for a status: its icon, color role and seconds shown. Most statuses
/// are failures; these few are notes.
fn status_kind(status: &str) -> (&'static str, &'static str, u64) {
    if status == assets::t("history.rewound") {
        return ("circle-check", "success", 3);
    }
    let update = assets::t("update.availableToast");
    let update = update.split('{').next().unwrap_or(update);
    let note = [
        "history.imagesNotRestored",
        "voice.empty",
        "composer.editQueuedUnknown",
        "composer.editQueuedImageUnavailable",
    ]
    .into_iter()
    .any(|key| status == assets::t(key));
    if note || (!update.is_empty() && status.starts_with(update)) {
        ("info", "info", 3)
    } else {
        ("circle-alert", "error", 6)
    }
}
/// One line for a header, as HTML shows text: runs of whitespace, line breaks included, become
/// one space.
pub(crate) fn single_line(text: &str) -> String {
    let mut line = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    line
}
/// An agent notice as a one-line work row, as the original timeline shows it: startup and
/// stderr warnings stay out of the way of the conversation.
fn notice_row(ui: &mut Ui<'_>, level: arco_proto::NoticeLevel, text: &str) {
    let (icon, icon_color, text_color) = match level {
        arco_proto::NoticeLevel::Error => ("circle-alert", "error", "errorForeground"),
        arco_proto::NoticeLevel::Warning => ("triangle-alert", "warning", "warningForeground"),
        arco_proto::NoticeLevel::Info => ("info", "info", "secondaryLabel"),
    };
    let line = single_line(text);
    work_header::Header {
        hint: None,
        name: &line,
        shown: &line,
        icon,
        spinning: false,
        icon_color: work_header::token(icon_color),
        expanded: None,
        clock: None,
    }
    .show(
        ui,
        |ui| {
            ui.text(&line)
                .text_size(14.)
                .line_height(22.75)
                .text_color(work_header::token(text_color))
                .w_fill()
                .truncate()
                .selectable();
        },
        |_| {},
    );
}
/// The round button that follows the latest again, at the conversation's right edge `end`
/// pixels from the viewport's, 12 above its bottom. A dot tells that content arrived out of view.
/// The original header's `size-5` icons.
const HEADER_ICON: f32 = 20.;

/// An icon button in the conversation header, at the original's full control size.
fn header_button(ui: &mut Ui<'_>, name: &str, label: &str) -> bool {
    let icon = assets::icon(ui, name, false);
    let mut theme = ui.theme();
    // CPUI hovers ghost buttons with `muted`; the original UI uses the `accent` token.
    theme.muted = assets::color(&assets::current_palette()["accent"]);
    ui.with_theme(theme, |ui| {
        ui.button(label)
            .icon(&icon)
            .icon_size(HEADER_ICON)
            .icon_only()
            .ghost()
            .tooltip(label)
            .clicked()
    })
}

fn jump_latest_button(ui: &mut Ui<'_>, end: f32, unseen: bool) -> bool {
    const SIZE: f32 = 32.;
    ui.column()
        .absolute()
        .right(end)
        .bottom(12)
        .w(SIZE)
        .h(SIZE)
        .children(|ui| {
            let label = assets::t("thread.jumpLatest");
            let mut theme = ui.theme();
            theme.control_height_sm = SIZE;
            theme.radius = SIZE * 0.5;
            let clicked = ui.with_theme(theme, |ui| {
                ui.row().rounded_full().shadow_md().children(|ui| {
                    let icon =
                        assets::icon_color_at(ui, "arrow-down", false, ui.theme().foreground, 16.);
                    ui.button(label)
                        .outline()
                        .small()
                        .icon(&icon)
                        .icon_size(16.)
                        .icon_only()
                        .tooltip(label)
                        .clicked()
                })
            });
            if unseen {
                let background = ui.theme().background;
                ui.column()
                    .absolute()
                    .top(0)
                    .right(0)
                    .w(9)
                    .h(9)
                    .rounded_full()
                    .bg(work_header::token("infoForeground"))
                    .border(1.5, background)
                    .children(|_| {});
            }
            clicked
        })
}
/// The control under a long code block: "Show more" over its folded lines, "Show less" once
/// opened, inside the block's card.
pub(crate) fn code_fold(ui: &mut Ui<'_>, hidden: usize) -> bool {
    code_card(ui, false, false, |ui| {
        ui.row().w_fill().h(32).px(8).items_center().children(|ui| {
            let mut theme = ui.theme();
            theme.font_size_sm = 12.;
            theme.control_height_sm = 24.;
            theme.foreground = theme.muted_foreground;
            let label = assets::t(if hidden > 0 {
                "files.more"
            } else {
                "item.showLess"
            });
            ui.with_theme(theme, |ui| {
                ui.button(label)
                    .ghost()
                    .small()
                    .expanded(hidden == 0)
                    .clicked()
            })
        })
    })
}
/// The surface of a code block, the original's `--muted`: `codeBackground` is the page color in
/// some themes, and in the default light theme too close to it to see.
fn code_surface() -> cpui::Color {
    assets::color(&assets::current_palette()["muted"])
}
/// One row of a code block's card, the original's 1-pixel border and 8-pixel radius. Each row of
/// the block is its own virtual-list row, so each draws its part of the frame, as table rows do:
/// the border color shows around the surface at the sides, above the header and below the end.
fn code_card<R>(
    ui: &mut Ui<'_>,
    top: bool,
    bottom: bool,
    draw: impl FnOnce(&mut Ui<'_>) -> R,
) -> R {
    let border = assets::color(&assets::current_palette()["border"]);
    // The width of the frame on each edge, which also scales its radius.
    let (top, bottom): (f32, f32) = (if top { 1. } else { 0. }, if bottom { 1. } else { 0. });
    ui.column()
        .w_fill()
        .gap(0)
        .px(1)
        .pt(top)
        .pb(bottom)
        .rounded_t(8. * top)
        .rounded_b(8. * bottom)
        .bg(border)
        .children(|ui| {
            ui.column()
                .w_fill()
                .gap(0)
                .rounded_t(7. * top)
                .rounded_b(7. * bottom)
                .bg(code_surface())
                .children(draw)
        })
}
/// Where a line of code sits in its block, which only a caller that sees the next row knows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodeLine {
    Inside,
    /// The last line shown above a fold, fading into its control.
    Fading,
    /// The last line so far of a block still streaming, which closes the card until its end
    /// arrives.
    Last,
    /// A streamed line the text no longer arrives at, which shows no caret.
    Quiet,
}
impl CodeLine {
    pub(crate) fn before(next: Option<&Block>) -> Self {
        match next.map(Block::content) {
            Some(Block::CodeFold(hidden)) if *hidden > 0 => Self::Fading,
            Some(Block::Highlighted(_) | Block::CodeFold(_) | Block::CodeEnd) => Self::Inside,
            _ => Self::Last,
        }
    }
    /// The place of `current` among the rows of its message around it. Of the streamed lines
    /// waiting to be parsed, only the one the text arrives at keeps the caret: the unfinished
    /// last line, or else the empty row after the last finished one.
    pub(crate) fn of(
        previous: Option<&Block>,
        current: &Block,
        next: Option<&Block>,
        after: Option<&Block>,
    ) -> Self {
        let Block::Live(text) = current.content() else {
            return Self::before(next);
        };
        let unfinished = |block: Option<&Block>| matches!(block.map(Block::content), Some(Block::Live(text)) if !text.is_empty() && !text.ends_with('\n'));
        let caret = match next.map(Block::content) {
            None => !text.is_empty() || !unfinished(previous),
            Some(Block::Live(next)) => {
                next.is_empty() && after.is_none() && unfinished(Some(current))
            }
            Some(_) => false,
        };
        if caret { Self::Last } else { Self::Quiet }
    }
}
fn runs(
    ui: &mut Ui<'_>,
    runs: &[Run],
    size: f32,
    heading: bool,
    math: &mut Math,
    font: cpui::FontKind,
) -> Option<String> {
    runs_aligned(ui, runs, size, heading, math, font, cpui::Align::Start)
}
fn runs_aligned(
    ui: &mut Ui<'_>,
    runs: &[Run],
    size: f32,
    heading: bool,
    math: &mut Math,
    font: cpui::FontKind,
    align: cpui::Align,
) -> Option<String> {
    let line = typography::line(size, font, runs);
    // Plain paragraphs and headings need no rich spans, link targets or inline images.
    if let [run] = runs
        && !run.text.is_empty()
        && !run.italic
        && !run.strike
        && !run.math
        && !run.code
        && run.link.is_none()
        && run.role.is_none()
        && !run.annotation
    {
        ui.text(&run.text)
            .w_fill()
            .font(font)
            .text_size(size)
            .font_weight(typography::weight(run, heading))
            .text_align(align)
            .line_height(line)
            .selectable();
        return None;
    }
    let color = ui.theme().foreground;
    let scale = ui.scale_factor() * ui.zoom();
    let dark = ui.theme().is_dark();
    // Inline code reads in a warm ink on a faint wash of the same hue, apart from the prose.
    let (code_ink, chip) = if dark {
        (
            cpui::Color::hex(0xf2a27c),
            cpui::Color::hex(0xff6a2b).alpha(0.141),
        )
    } else {
        (
            cpui::Color::hex(0xa8431c),
            cpui::Color::hex(0xf2581b).alpha(0.102),
        )
    };
    let link_color = work_header::token("infoForeground");
    let muted = ui.theme().muted_foreground;
    // A link to a file starts with its type's icon, 16 pixels at the 15-pixel text with 6 after
    // it, and sits a little above the baseline as the text's middle does.
    let icon_size = (size * 16. / 15.).round();
    let same_link = |at: usize, other: Option<&Run>| {
        other.is_some_and(|other| other.link.is_some() && other.link == runs[at].link)
    };
    // Return only the allocation to this UI thread, never a bitmap or a link.
    thread_local! {
        static ICONS: RefCell<Vec<Option<cpui::Bitmap>>> = const { RefCell::new(Vec::new()) };
    }
    let mut icons = Vec::new();
    if runs.iter().any(|r| r.link.is_some()) {
        icons = ICONS.take();
        icons.extend((0..runs.len()).map(|at| {
            let r = &runs[at];
            let starts = at == 0 || !same_link(at, runs.get(at - 1));
            let (path, _) = r
                .link
                .as_deref()
                .filter(|_| starts && !r.code && !r.math)
                .and_then(document::file_link)?;
            assets::file_icon(ui, path, icon_size, 6.)
        }));
    }
    // A bitmap cannot break across lines. CPUI can repeat the whole image on
    // each fragment when its backing string wraps. Keep oversized expressions
    // selectable as source and let them reflow with the surrounding paragraph.
    let math_room = runs.iter().any(|r| r.math).then(|| ui.available_width());
    let clicked = ui
        .rich_text::<&str>(|rich| {
            for (at, r) in runs.iter().enumerate() {
                if r.annotation {
                    rich.text(&r.text)
                        .mono()
                        .text_size((size.min(15.) * 0.82).max(10.))
                        .text_color(muted);
                    continue;
                }
                if let Some(icon) = icons.get(at).and_then(Option::as_ref) {
                    // An image run needs text to be laid out; a word joiner keeps the icon on the
                    // name's line and copies as nothing visible.
                    rich.inline_image(
                        "\u{2060}",
                        icon,
                        icon_size + 6.,
                        icon_size,
                        icon_size * 0.75,
                    );
                }
                if r.math
                    && let Some(image) = math.get(&r.text, size * 1.21, scale, color, false)
                    && image.width <= math_room.unwrap_or_default()
                {
                    rich.inline_image(
                        &r.text,
                        &image.bitmap,
                        image.width,
                        image.height,
                        image.baseline,
                    );
                    continue;
                }
                let mut run = if r.code && r.link.is_none() {
                    rich.code(&r.text)
                        .bg(chip)
                        .text_color(code_ink)
                        .text_size(size * typography::INLINE_SCALE)
                } else if let Some(link) = r.link.as_deref() {
                    let alone =
                        !same_link(at, at.checked_sub(1).and_then(|before| runs.get(before)))
                            && !same_link(at, runs.get(at + 1));
                    match document::file_link(link).filter(|_| alone && !r.code) {
                        // A file reads as its name, then the lines it points at in a quieter ink.
                        Some((path, lines)) => {
                            let label = document::file_link_label(&r.text, path);
                            match lines.or_else(|| document::label_lines(&r.text)) {
                                Some(lines) => {
                                    {
                                        let name = rich.link(label, link).text_color(link_color);
                                        let name = if r.bold || heading || r.heading {
                                            name.font_weight(cpui::FontWeight::SEMIBOLD)
                                        } else {
                                            name
                                        };
                                        if r.italic {
                                            name.italic();
                                        }
                                    }
                                    rich.link(format!(":{}", document::lines_text(lines)), link)
                                        .text_color(muted)
                                }
                                None => rich.link(label, link).text_color(link_color),
                            }
                        }
                        None if r.code => rich
                            .link(&r.text, link)
                            .mono()
                            .bg(chip)
                            .text_color(link_color)
                            .text_size(size * typography::INLINE_SCALE),
                        None => rich.link(&r.text, link).text_color(link_color),
                    }
                } else {
                    rich.text(&r.text)
                };
                if r.bold || heading || r.heading {
                    run = run.font_weight(typography::weight(r, heading));
                }
                if r.italic {
                    run = run.italic();
                }
                if r.strike {
                    run = run.line_through();
                }
                if let Some(color) = r.role.and_then(|role| crate::syntax::color(role, dark)) {
                    run.text_color(color);
                }
            }
        })
        .w_fill()
        .font(font)
        .text_size(size)
        .text_align(align)
        .line_height(line)
        .selectable()
        .clicked_key()
        .map(str::to_owned);
    if !icons.is_empty() && icons.capacity() <= 256 {
        icons.clear();
        ICONS.set(icons);
    }
    clicked
}
/// Popovers, menus and tooltips fade in and out over this long, on a strong ease-out.
const OVERLAY_SECONDS: f32 = 0.16;
/// Hover highlights come and go over this long.
const HOVER_SECONDS: f32 = 0.12;
fn draw_picture(
    ui: &mut Ui<'_>,
    picture: &RefCell<Picture>,
    actual: bool,
    max_h: f32,
    max_w: Option<f32>,
) -> bool {
    let frame = picture.borrow_mut().frame(Instant::now(), ui.waker());
    let Some((bitmap, delay)) = frame else {
        if picture.borrow().loading() {
            ui.text(assets::t("common.loading"));
            if let Some(retry) = picture.borrow().retry() {
                ui.request_repaint_after(retry);
            }
        } else {
            ui.text(assets::t("native.imageUnavailable"));
        }
        return false;
    };
    if let Some(delay) = delay {
        ui.request_repaint_after(delay);
    }
    let (w, h) = bitmap.size();
    let measured = ui.available_width();
    let available = if measured > 0. {
        measured
    } else {
        ui.window_size().0
    };
    let factor = if actual {
        1.
    } else {
        (available.min(max_w.unwrap_or(f32::MAX)) / w as f32)
            .min(max_h / h as f32)
            .min(1.)
    };
    ui.image(&bitmap)
        .size(w as f32 * factor, h as f32 * factor)
        .button(assets::t("native.previewImage"))
        .clicked()
}
enum PaintAction {
    Picture(Rc<RefCell<Picture>>),
    Link(String),
}
fn paint_block(
    ui: &mut Ui<'_>,
    block: &Block,
    math: &mut Math,
    images: &mut inline_images::Images,
    cwd: &str,
) -> Option<PaintAction> {
    paint_block_sized(ui, block, math, images, cwd, None, CodeLine::Inside)
}
/// The original's header strip of a code block: the language in small muted monospace ("text"
/// when the fence names none), a border line under it, and a quiet 24-pixel copy button that
/// confirms with a check for 1.2 seconds.
fn code_header(ui: &mut Ui<'_>, language: &str, text: &str) {
    let border = assets::color(&assets::current_palette()["border"]);
    ui.row()
        .w_fill()
        .h(32)
        .pl(12)
        .pr(4)
        .items_center()
        .children(|ui| {
            let label = if language.is_empty() {
                "text"
            } else {
                language
            };
            let shown = ui
                .text(label)
                .mono()
                .text_size(12.)
                .muted()
                .w_fill()
                .truncate()
                .response();
            let font = cpui::Font::new(cpui::FontKind::Mono, ui.theme().text_size(12.));
            assets::tooltip_if_clipped(ui, &shown, label, font, shown.rect().w);
            let copied = ui.local("copied", || None::<Instant>);
            let since = copied.map(|at| at.elapsed());
            let confirming =
                since.is_some_and(|since| since < std::time::Duration::from_millis(1200));
            if let Some(since) = since.filter(|_| confirming) {
                ui.request_repaint_after(std::time::Duration::from_millis(1200) - since);
            }
            let (name, color) = if confirming {
                ("check", work_header::token("successForeground"))
            } else {
                ("copy", ui.theme().muted_foreground.alpha(0.7))
            };
            let icon = assets::icon_color_at(ui, name, false, color, 14.);
            let mut theme = ui.theme();
            theme.control_height_sm = 24.;
            theme.radius = 6.;
            // Lit with `accent` as the original's ghost buttons, not the card's own color.
            theme.muted = assets::color(&assets::current_palette()["accent"]);
            let label = assets::t(if confirming {
                "common.copied"
            } else {
                "common.copy"
            });
            let clicked = ui.with_theme(theme, |ui| {
                ui.button(label)
                    .icon(&icon)
                    .icon_size(14.)
                    .icon_only()
                    .ghost()
                    .small()
                    .tooltip(label)
                    .clicked()
            });
            if clicked {
                ui.copy_text(text);
                ui.local_mut("copied", || None, |at| *at = Some(Instant::now()));
            }
            ui.column()
                .absolute()
                .inset_x(0)
                .bottom(0)
                .h(1)
                .bg(border)
                .children(|_| {});
        });
    // Room between that line and the first line of code, which brings its own leading.
    ui.column().w_fill().h(4).children(|_| {});
}
fn paint_block_sized(
    ui: &mut Ui<'_>,
    block: &Block,
    math: &mut Math,
    images: &mut inline_images::Images,
    cwd: &str,
    size: Option<f32>,
    line: CodeLine,
) -> Option<PaintAction> {
    let (default_size, font) = assets::chat_style();
    let size = size.unwrap_or(default_size);
    let palette = assets::current_palette();
    match block {
        Block::Markup { layout, block } => {
            let mut action = None;
            let marker_line = match block.content() {
                Block::Paragraph(runs, relative) if !layout.markers.is_empty() => {
                    typography::line(*relative * size / typography::BODY, font, runs)
                }
                _ => size * typography::LATIN_LEADING,
            };
            document_view::markup_with_line(ui, layout, size, marker_line, |ui| {
                action = if let (Some(table), Block::Table(cells, header)) =
                    (&layout.table, block.content())
                {
                    document_table::row(ui, table, cells, *header, size, font, math)
                        .map(PaintAction::Link)
                } else {
                    paint_block_sized(ui, block, math, images, cwd, Some(size), line)
                };
            });
            return action;
        }
        Block::InlineImage { path, alt } => {
            // A path outside the conversation's folder is never read, so its link stands in
            // for the preview the text left out.
            if inline_images::local_path(cwd, path).is_none() {
                let link = Run {
                    text: document::image_name(path).to_owned(),
                    link: Some(path.clone()),
                    ..Default::default()
                };
                if let Some(link) = runs(ui, &[link], size, false, math, font) {
                    return Some(PaintAction::Link(link));
                }
            } else if let Some(picture) = images.get(cwd, path) {
                if draw_picture(ui, &picture, false, 288., None) {
                    return Some(PaintAction::Picture(picture));
                }
            } else {
                ui.text("").aria_label(alt).line_height(20.).w_fill();
            }
        }
        Block::Paragraph(text, relative) => {
            if let Some(link) = runs(
                ui,
                text,
                *relative * size / typography::BODY,
                false,
                math,
                font,
            ) {
                return Some(PaintAction::Link(link));
            }
        }
        Block::Answered(rows) => user_message::answered_card(ui, rows, None),
        Block::User(text) => {
            return user_message::bubble(ui, text, size, font, None).map(PaintAction::Link);
        }
        Block::Highlighted(text) => {
            let mut link = None;
            let last = line == CodeLine::Last;
            code_card(ui, false, last, |ui| {
                ui.column()
                    .w_fill()
                    .px(12)
                    .pt(2)
                    // The frame's bottom edge takes a pixel, so the row keeps its height when
                    // the next line arrives.
                    .pb(if last { 1. } else { 2. })
                    .children(|ui| {
                        link = runs(ui, text, size * 0.9, false, math, cpui::FontKind::Mono);
                    });
                if line == CodeLine::Fading {
                    let surface = code_surface();
                    ui.column()
                        .absolute()
                        .inset(0)
                        .bg_gradient(cpui::Gradient::linear(
                            180.,
                            surface.alpha(0.),
                            surface.alpha(0.85),
                        ))
                        .children(|_| {});
                }
            });
            if let Some(link) = link {
                return Some(PaintAction::Link(link));
            }
        }
        Block::CodeHeader(language, text) => {
            code_card(ui, true, false, |ui| code_header(ui, language, text))
        }
        Block::CodeEnd => code_card(ui, false, true, |ui| {
            ui.column().w_fill().h(8).children(|_| {});
        }),
        Block::Thought(text) => {
            ui.collapsible(crate::assets::t("item.thought"))
                .children(|ui| {
                    ui.text(text).text_sm().muted().w_fill().selectable();
                });
        }
        Block::Table(cells, header) => {
            // Rows without the shared Markdown table layout still need explicit
            // column widths. An unbroken token otherwise sizes the entire row.
            let mut link = None;
            let column =
                (ui.available_width() / cells.len().max(1) as f32).max(6. * size * 0.9 + 24.);
            ui.scroll()
                .flex_row()
                .w_fill()
                .gap(0)
                .bg(if *header {
                    assets::color(&palette["muted"])
                } else {
                    assets::color(&palette["background"])
                })
                .children(|ui| {
                    for cell in cells.iter() {
                        ui.column().w(column).px(12).py(6.4).children(|ui| {
                            if let Some(clicked) = runs(ui, cell, size * 0.9, *header, math, font) {
                                link = Some(clicked);
                            }
                        });
                    }
                });
            ui.separator();
            if let Some(link) = link {
                return Some(PaintAction::Link(link));
            }
        }
        Block::Formula(src) => {
            let scale = ui.scale_factor() * ui.zoom();
            let color = ui.theme().foreground;
            let image = math.get(src, size * 1.21, scale, color, true);
            match image {
                // A formula wider than the answer scrolls sideways rather than leaving the view.
                Some(image) if image.width > ui.available_width() => {
                    ui.scroll()
                        .flex_row()
                        .w_fill()
                        .h(image.height + 10.)
                        .children(|ui| {
                            ui.image(&image.bitmap)
                                .size(image.width, image.height)
                                .aria_label(src);
                        });
                }
                image => {
                    ui.column().w_fill().items_center().children(|ui| {
                        if let Some(image) = image {
                            ui.image(&image.bitmap)
                                .size(image.width, image.height)
                                .aria_label(src);
                        } else {
                            ui.text(src)
                                .mono()
                                .w_fill()
                                .text_align(cpui::Align::Center)
                                .selectable();
                        }
                    });
                }
            }
        }
        Block::Image(pic) => {
            let (width, height) = pic
                .borrow_mut()
                .frame(Instant::now(), ui.waker())
                .map(|(bitmap, _)| bitmap.size())
                .unwrap_or((224, 20));
            let limit = (ui.available_width() - 2.).clamp(1., 224.);
            let factor = (limit / width.max(1) as f32)
                .min(160. / height.max(1) as f32)
                .min(1.);
            let clicked = ui.row().w_fill().justify_end().children(|ui| {
                ui.column()
                    .w(width as f32 * factor + 2.)
                    .h(height as f32 * factor + 2.)
                    .rounded(12)
                    .border(1, assets::color(&palette["border"]))
                    .overflow_hidden()
                    .children(|ui| draw_picture(ui, pic, false, 160., Some(limit)))
            });
            if clicked {
                return Some(PaintAction::Picture(pic.clone()));
            }
        }
        Block::Request(_) | Block::TurnEnd => {}
        Block::Note(text) if text.starts_with("Handoff · quoted history\n") => {
            let label = if assets::t("common.close") == "关闭" {
                "交接记录"
            } else {
                "Quoted handoff"
            };
            ui.collapsible(label).children(|ui| {
                let page = ui.local("handoff-page", || 0usize);
                let mut next = page;
                let mut lines = text.lines().skip(1 + page * 4);
                for row in lines.by_ref().take(4) {
                    if let Ok([source, kind, body]) = serde_json::from_str::<[String; 3]>(row) {
                        ui.text(format!("{source} · {kind}"))
                            .text_sm()
                            .muted()
                            .w_fill();
                        ui.text(body).text_sm().selectable().w_fill();
                    }
                }
                let more = lines.next().is_some();
                if page > 0 || more {
                    ui.row().gap(6).items_center().children(|ui| {
                        if ui.button("←").ghost().small().disabled(page == 0).clicked() {
                            next = page.saturating_sub(1);
                        }
                        ui.text((page + 1).to_string()).text_sm().muted();
                        if ui.button("→").ghost().small().disabled(!more).clicked() {
                            next = page + 1;
                        }
                    });
                }
                if next != page {
                    ui.local_mut("handoff-page", || 0usize, |value| *value = next);
                }
            });
        }
        Block::Note(text) | Block::Tool(text) => {
            ui.text(text).text_sm().muted().w_fill().selectable();
        }
        Block::Notice(level, text) => notice_row(ui, *level, text),
        Block::Live(text) => {
            // The streamed tail ends in the original's blinking block caret: 0.45em wide, in
            // the text color at 55%, on for half of each second.
            let shown = line != CodeLine::Quiet && fade::caret(ui);
            let caret = ui.theme().foreground.alpha(if shown { 0.55 } else { 0. });
            let height = typography::prose(size, font, std::iter::once(text.as_str()));
            ui.rich_text::<()>(|rich| {
                rich.text(text);
                rich.text("\u{2009}");
                rich.text("\u{2002}").bg(caret);
            })
            .font(font)
            .text_size(size)
            .line_height(height)
            .w_fill()
            .selectable();
        }
        Block::Rule => {
            let border = ui.theme().border;
            ui.column().w_fill().h(1).bg(border).children(|_| {});
        }
        Block::CodeFold(hidden) => {
            code_fold(ui, *hidden);
        }
    }
    None
}
impl App for Conversation {
    fn update(&mut self, app: &mut cpui::AppControl<'_>) {
        if self.shutting_down() {
            self.pump_backend();
            self.poll_history(app.waker());
            self.poll_drafts(app.waker());
            if self.poll_shutdown() {
                app.quit();
            } else if app.windows().is_empty() {
                app.open_window(
                    cpui::Window::MAIN,
                    cpui::Options::new("Arco").size(640, 480),
                );
            } else if !app.is_window_visible(cpui::Window::MAIN) {
                app.show_window(cpui::Window::MAIN);
            }
            return;
        }
        let visible = app.is_window_visible(cpui::Window::MAIN)
            && !app.is_window_minimized(cpui::Window::MAIN);
        #[cfg(windows)]
        if visible {
            activation::disable_window_transitions();
        }
        if self.product.visible != visible {
            if !visible {
                self.product.auth_focused = false;
                self.inline_images.hidden();
                #[cfg(windows)]
                self.cancel_voice();
            }
            self.product.visible = visible;
            self.product.autostart = None;
            self.product.raw.dirty |= visible;
            if self.product.connected {
                self.fetch(
                    "app.presence",
                    serde_json::json!({"visible":visible}),
                    "ignore",
                );
            }
        }
        if self.backend.is_none() {
            self.backend = Some(Backend::start(app.waker(), visible));
        }
        #[cfg(windows)]
        self.product.notices.focus(shell::focused());
        self.pump_backend();
        self.expire_sessions();
        self.poll_history(app.waker());
        self.poll_drafts(app.waker());
        #[cfg(windows)]
        self.poll_ssh();
        self.sync_notices();
        if self.product.applied_badge != Some(self.product.host_badge) {
            if let Some(text) = assets::badge_text(self.product.host_badge) {
                app.set_badge(text);
            } else {
                app.clear_badge();
            }
            self.product.applied_badge = Some(self.product.host_badge);
        }
        let fonts_key = (
            self.product.prefs["fontSans"]
                .as_str()
                .unwrap_or("")
                .to_owned(),
            self.product.prefs["fontMono"]
                .as_str()
                .unwrap_or("")
                .to_owned(),
            self.product.prefs["language"]
                .as_str()
                .unwrap_or("system")
                .to_owned(),
        );
        if self.product.fonts_key.as_ref() != Some(&fonts_key) {
            app.set_fonts(assets::fonts(&self.product.prefs));
            self.product.fonts_key = Some(fonts_key);
        }
        #[cfg(windows)]
        {
            if self.shell.is_none() {
                match shell::Shell::new(
                    app.waker(),
                    self.product
                        .host_language
                        .unwrap_or_else(|| assets::language(&self.product.prefs)),
                ) {
                    Ok(shell) => self.shell = Some(shell),
                    Err(error) => self.status = format!("Tray: {error:#}"),
                }
            }
            let windowless = app.windows().is_empty();
            if let Some(Err(error)) = self.shell.as_mut().map(|shell| shell.add_tray(windowless)) {
                self.shell = None;
                self.status = format!("Tray: {error:#}");
            }
            if let (Some(shell), Some(core), Some(info)) =
                (&mut self.shell, self.core.upgrade(), &self.product.app_info)
            {
                shell.register_updater(&core, &info.version);
            }
            self.startup_updates(app.waker());
            let mut install_update = None;
            let mut launch_update = None;
            let mut show = false;
            let mut quit = false;
            let mut end_session = false;
            let mut hide = false;
            let mut notification_clicks = Vec::new();
            if let Some(shell) = &mut self.shell {
                for notification in std::mem::take(&mut self.product.notifications) {
                    if let Err(error) = shell.notify(notification) {
                        eprintln!("Could not queue desktop notification: {error}");
                    }
                }
                notification_clicks = shell.notification_clicks();
                shell.set_language(
                    self.product
                        .host_language
                        .unwrap_or_else(|| assets::language(&self.product.prefs)),
                );
                for event in shell.drain() {
                    match event {
                        shell::Event::Show => show = true,
                        shell::Event::Quit => quit = true,
                        shell::Event::EndSession => end_session = true,
                        shell::Event::InstallUpdate(installer) => install_update = Some(installer),
                        shell::Event::LaunchUpdate(installer) => launch_update = Some(installer),
                    }
                }
                hide = std::mem::take(&mut shell.hide);
                quit |= std::mem::take(&mut shell.close);
            }
            if let Some(installer) = install_update {
                if let Some(previous) = self.product.pending_update.replace(installer) {
                    previous.cancel();
                }
                shell::Shell::show(app);
            }
            if self.product.pending_update.is_some() && self.product.confirm.is_none() {
                let active = self.native_has_work();
                let title = if active {
                    "update.activeWorkTitle"
                } else {
                    "update.installRestart"
                };
                self.product.confirm = Some((
                    "native-update",
                    serde_json::json!({"active": active}),
                    assets::text(&self.product.prefs, title),
                ));
            }
            if let Some(installer) = launch_update {
                shell::Shell::show(app);
                self.begin_shutdown(ExitAction::Update(installer));
            }
            if show {
                shell::Shell::show(app);
                self.fetch(
                    "app.presence",
                    serde_json::json!({"visible":true}),
                    "ignore",
                );
            }
            for thread in notification_clicks {
                shell::Shell::show(app);
                if thread != "arco" {
                    self.product.settings_page = None;
                    self.open(thread);
                }
            }
            if hide {
                app.hide_window(cpui::Window::MAIN);
                self.fetch(
                    "app.presence",
                    serde_json::json!({"visible":false}),
                    "ignore",
                );
            }
            if end_session {
                self.request_shutdown();
            } else if quit {
                shell::Shell::show(app);
                self.check_quit();
            }
        }
        if app.windows().is_empty() {
            #[cfg(windows)]
            if self.shell.is_some() {
                return;
            }
            self.request_shutdown();
        }
    }
    fn close_requested(&mut self, _window: cpui::Window) -> bool {
        if self.shutting_down() {
            return false;
        }
        self.flush_shutdown_drafts();
        #[cfg(windows)]
        {
            if let Some(shell) = &mut self.shell {
                if self.product.settings["closeToTray"] == true {
                    shell.hide = true;
                } else {
                    shell.close = true;
                }
                shell.waker.wake();
                return false;
            }
        }
        self.check_quit();
        false
    }
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if self.shutting_down() {
            self.pump_backend();
            if let Some(delay) = self.poll_history(ui.waker()) {
                ui.request_repaint_after(delay);
            }
            self.poll_drafts(ui.waker());
            if self.poll_shutdown() {
                ui.quit();
            } else {
                self.shutdown_ui(ui);
            }
            return;
        }
        if self.poll_quit(ui) {
            ui.request_repaint();
            return;
        }
        self.poll_codex_manager(ui);
        self.auth_focus(ui);
        if self.backend.is_none() {
            self.backend = Some(Backend::start(ui.waker(), true));
        }
        self.pump_backend();
        if let Some(delay) = self.poll_history(ui.waker()) {
            ui.request_repaint_after(delay);
        }
        self.poll_drafts(ui.waker());
        self.sync_notices();
        #[cfg(windows)]
        if (self.product.catalog_loaded || !self.status.is_empty())
            && let Some(shell) = &mut self.shell
        {
            shell.listed();
        }
        if !self.product.ready || self.drafts_loading() {
            ui.set_themes(
                assets::theme(&self.product.prefs, false),
                assets::theme(&self.product.prefs, true),
            );
            assets::set_current(&self.product.prefs, ui.theme().is_dark());
            self.launch_progress(ui, self.awaiting_last_thread());
            self.dialogs(ui);
            chrome::controls(ui);
            return;
        }
        self.restore_last_thread();
        self.render(ui);
        self.draft_timer(ui);
        self.trace_startup_frame();
    }
}
impl Conversation {
    pub(crate) fn conversation_height(&self, ui: &Ui<'_>) -> f32 {
        let mut room = ui.window_size().1;
        #[cfg(windows)]
        {
            if !self.ssh.in_gutter {
                room -= ssh::FOOTER;
            }
            if self.ssh.open {
                room -= self.ssh.shown_height;
            }
        }
        let sidebar = if self.product.prefs["sidebarCollapsed"] == true {
            48.
        } else {
            self.product.prefs["sidebarWidth"].as_f64().unwrap_or(256.) as f32
        };
        if self.workspace.open
            && !self.child.visible()
            && !self.workspace_sheet_needed(ui)
            && ui.window_size().0 - sidebar < 768.
        {
            room *= 0.58;
        }
        room.max(0.)
    }
    fn desktop_content(&mut self, ui: &mut Ui<'_>) {
        if self.product.settings_page.is_some() {
            self.settings_ui(ui);
        } else {
            let width = ui.available_width();
            if self.child.visible() && ui.window_size().0 >= 768. {
                let before = child::drawer_width(
                    ui.window_size().0,
                    width,
                    self.product.prefs["drawerWidth"].as_f64().map(|v| v as f32),
                );
                let mut chat = width - before - 1.;
                let minimum = (width - (ui.window_size().0 * 0.72).floor()).max(0.);
                let (_, divider) = ui
                    .resizable(&mut chat)
                    .divider_width(1.)
                    .resize_on_release()
                    .min(minimum)
                    .min_rest(340.)
                    .first(|ui| self.conversation(ui))
                    .second_with_response(|ui| self.child_ui(ui));
                if divider.double_clicked() {
                    self.pref("drawerWidth", serde_json::json!(480));
                } else if (width - chat - 1. - before).abs() > 0.01 {
                    self.pane_pref(
                        "drawerWidth",
                        serde_json::json!((width - chat - 1.).round()),
                    );
                }
            } else if self.child.visible() || self.workspace_sheet_needed(ui) {
                self.conversation(ui);
            } else if self.workspace.open && width >= 768. {
                let max = match self.product.prefs["chatWidth"].as_str() {
                    Some("wide") => 960.,
                    Some("full") => width,
                    _ => 736.,
                };
                let ordinary = workspace::chat_width(
                    width,
                    max,
                    self.product.prefs["workspaceChatWidth"]
                        .as_f64()
                        .map(|w| w as f32),
                );
                let markdown = self.workspace.markdown_open();
                let before = if markdown {
                    workspace::markdown_split(width, ordinary, self.workspace.markdown_chat_width)
                } else {
                    ordinary
                };
                let mut chat = before;
                let (_, divider) = ui
                    .resizable(&mut chat)
                    .divider_width(1.)
                    .resize_on_release()
                    .min(320.)
                    .min_rest(340.)
                    .first(|ui| self.conversation(ui))
                    .second_with_response(|ui| self.workspace_ui(ui));
                if markdown {
                    if divider.double_clicked() {
                        self.workspace.markdown_chat_width = None;
                    } else if (chat - before).abs() > 0.01 {
                        self.workspace.markdown_chat_width = Some(chat);
                    }
                } else if divider.double_clicked() {
                    self.pref("workspaceChatWidth", serde_json::Value::Null);
                } else if (chat - before).abs() > 0.01 {
                    self.pane_pref("workspaceChatWidth", serde_json::json!(chat));
                }
            } else if self.workspace.open {
                let chat_height = self.conversation_height(ui);
                ui.column().fill().gap(0).children(|ui| {
                    ui.column()
                        .w_fill()
                        .h(chat_height)
                        .gap(0)
                        .children(|ui| self.conversation(ui));
                    ui.separator();
                    self.workspace_ui(ui);
                });
            } else {
                self.conversation(ui);
            }
        }
    }
    fn desktop_panels(&mut self, ui: &mut Ui<'_>) {
        #[cfg(windows)]
        {
            // Use the free space beside a centered composer. A split, full-width
            // chat or open terminal still needs its own unobstructed footer.
            let max = match self.product.prefs["chatWidth"].as_str() {
                Some("wide") => 960.,
                Some("full") => f32::INFINITY,
                _ => 736.,
            };
            self.ssh.in_gutter = !self.ssh.open
                && !self.workspace.open
                && !self.child.visible()
                && self.product.settings_page.is_none()
                && !self.selected.is_empty()
                && ui.available_width() >= max + 96.;
        }
        ui.column().fill().gap(0).children(|ui| {
            ui.column().fill().gap(0).children(|ui| {
                #[cfg(windows)]
                if self.ssh.open {
                    let mut height = self.ssh.height;
                    let max = ssh::max_height(ui.window_size().1);
                    let minimum = ssh::MIN_HEIGHT.min(max);
                    let min_rest =
                        (ui.window_size().1 - ssh::FOOTER - minimum).clamp(0., ssh::CHAT_ROOM);
                    let (_, divider) = ui
                        .resizable(&mut height)
                        .vertical()
                        .size_second()
                        .divider_width(0.)
                        .resize_on_release()
                        .aria_label(assets::t("ssh.resize"))
                        .keyboard_step(24.)
                        .min(minimum)
                        .max(max)
                        .min_rest(min_rest)
                        .first_with_size(|ui, shown| {
                            self.ssh.shown_height = shown;
                            ui.global_key("desktop-content", |ui| self.desktop_content(ui))
                        })
                        .second_with_response(|ui| self.ssh_ui(ui));
                    let next = if divider.double_clicked() {
                        ssh::DEFAULT_HEIGHT
                    } else {
                        height
                    };
                    if next != self.ssh.height {
                        ui.request_repaint_after(std::time::Duration::ZERO);
                    }
                    self.ssh.height = next;
                } else {
                    self.ssh.focused = false;
                    ui.global_key("desktop-content", |ui| self.desktop_content(ui));
                }
                #[cfg(not(windows))]
                ui.global_key("desktop-content", |ui| self.desktop_content(ui));
            });
            #[cfg(windows)]
            self.ssh_footer(ui);
        });
    }
    fn render(&mut self, ui: &mut Ui<'_>) {
        self.expire_sessions();
        if let Some(expiry) = self.recent.next_expiry() {
            ui.request_repaint_after(expiry.saturating_duration_since(Instant::now()));
        }
        #[cfg(windows)]
        self.voice_tick(ui);
        self.inline_images.begin(self.product.connected);
        if let Some(text) = assets::badge_text(self.product.host_badge) {
            ui.set_badge(text);
        } else {
            ui.clear_badge();
        }
        let prefs = self
            .product
            .theme_preview
            .as_ref()
            .unwrap_or(&self.product.prefs);
        ui.set_themes(assets::theme(prefs, false), assets::theme(prefs, true));
        // The original's WebView glided each wheel notch. Of the other transitions only those
        // that answer the pointer run: popovers, menus and tooltips fade in from what opened
        // them, and hover highlights ease. Keyboard-driven changes, dialogs, lists and pages
        // stay instant.
        ui.set_wheel_glide(true);
        ui.set_overlay_motion(OVERLAY_SECONDS);
        ui.set_hover_motion(HOVER_SECONDS);
        ui.set_appearance(assets::appearance(prefs));
        ui.set_locale(assets::locale(prefs));
        assets::set_current(prefs, ui.theme().is_dark());
        let zoom = self.product.prefs["uiZoom"]
            .as_f64()
            .unwrap_or(1.)
            .clamp(0.8, 1.5) as f32;
        if (ui.zoom() - zoom).abs() > 0.001 {
            ui.set_zoom(zoom);
        }
        let collapsed = self.product.prefs["sidebarCollapsed"] == true;
        // Settings owns the navigation column until Back. Leave the project
        // sidebar's width, collapsed state and active conversation intact.
        if self.product.settings_page.is_some() {
            self.desktop_panels(ui);
        } else {
            let before = if collapsed {
                48.
            } else {
                self.product.prefs["sidebarWidth"].as_f64().unwrap_or(256.) as f32
            };
            // The stored sidebar width includes its one-pixel border.
            let mut sidebar = before - 1.;
            let (_, divider) = ui
                .resizable(&mut sidebar)
                .divider_width(1.)
                .resize_on_release()
                .min(if collapsed { 47. } else { 199. })
                .max(if collapsed { 47. } else { 419. })
                .min_rest(480.)
                .first(|ui| self.sidebar(ui))
                .second_with_response(|ui| self.desktop_panels(ui));
            if divider.double_clicked() {
                self.pref("sidebarWidth", serde_json::json!(256));
            } else if !collapsed && (sidebar + 1. - before).abs() > 0.01 {
                self.pane_pref("sidebarWidth", serde_json::json!(sidebar + 1.));
            }
        }
        self.dialogs(ui);
        self.child_sheet(ui);
        self.workspace_sheet(ui);
        self.raw_dialog(ui);
        self.image_dialog(ui);
        let requests = self.inline_images.requests();
        if self.product.connected {
            for key in requests {
                self.rpc(
                    "workspace.inlineImage",
                    serde_json::json!({"cwd":key.0,"path":key.1}),
                    application::Pending::InlineImage(key),
                );
            }
            if let Some(delay) = self.inline_images.retry_after() {
                ui.request_repaint_after(delay);
            }
        }
        self.theme_dialog(ui);
        chrome::controls(ui);
        #[cfg(windows)]
        let terminal_focused = self.ssh.open && self.ssh.focused;
        #[cfg(not(windows))]
        let terminal_focused = false;
        #[cfg(windows)]
        let voice_enabled = !terminal_focused
            && !ui.has_overlay()
            && !self.child.sheet_opened
            && !self.workspace.sheet_opened
            && self.product.settings_page.is_none()
            && self.composer_enabled();
        #[cfg(windows)]
        self.voice_keys(ui, voice_enabled);
        if !terminal_focused && ui.input().preedit.is_empty() {
            let overlay = ui.has_overlay();
            if (!overlay || ui.is_dialog_open("search"))
                && (ui.shortcut_pressed(cpui::Shortcut::command('k'))
                    || ui.shortcut_pressed(cpui::Shortcut::command('k').shift()))
            {
                if ui.is_dialog_open("search") {
                    ui.close_dialog("search");
                } else {
                    ui.open_dialog("search");
                }
                ui.request_repaint_after(std::time::Duration::ZERO);
            }
            if !overlay && ui.shortcut_pressed(cpui::Shortcut::command('p')) {
                self.show_workspace("files");
                ui.request_repaint_after(std::time::Duration::ZERO);
            }
            if !overlay
                && !self.selected.is_empty()
                && self.product.settings_page.is_none()
                && ui.shortcut_pressed(cpui::Shortcut::command('f'))
            {
                self.product.find_open = true;
                ui.request_repaint_after(std::time::Duration::ZERO);
            }
            if !overlay
                && self.product.settings_page.is_none()
                && ui.shortcut_pressed(cpui::Shortcut::command('b'))
            {
                self.pref("sidebarCollapsed", serde_json::json!(!collapsed));
                ui.request_repaint_after(std::time::Duration::ZERO);
            }
            if !overlay
                && self.product.settings_page.is_some()
                && ui.shortcut_pressed(cpui::Shortcut::new(cpui::Key::Escape))
            {
                self.product.settings_page = None;
                ui.request_repaint_after(std::time::Duration::ZERO);
            }
        }
        if !ui.input().down && !self.product.resize_prefs.is_empty() {
            self.flush_pane_prefs();
        }
        appearance::paint_grain(
            ui,
            self.product
                .theme_preview
                .as_ref()
                .unwrap_or(&self.product.prefs),
        );
    }
}
pub fn run() -> anyhow::Result<()> {
    startup_trace::process_mark("run-entered");
    #[cfg(windows)]
    let _instance = match shell::SingleInstance::acquire()? {
        Some(instance) => instance,
        None => return Ok(()),
    };
    #[cfg(windows)]
    if autostart::launched_at_login() {
        return cpui::run_in_background(shell::options(), Conversation::default())
            .map_err(Into::into);
    }
    #[cfg(windows)]
    return {
        // The core, agent discovery and product assets get ready while the window is created.
        std::thread::spawn(|| {
            arco_agent_api::detection::path_index();
        });
        Backend::prestart(true);
        std::thread::spawn(|| {
            assets::product();
        });
        let (options, app) = (shell::options(), Conversation::default());
        startup_trace::process_mark("event-loop-handoff");
        let result = cpui::run(options, app);
        drop(Backend::take_early());
        result.map_err(Into::into)
    };
    #[cfg(not(windows))]
    cpui::run(
        Options::new("Arco")
            .size(1280, 820)
            .decorations(false)
            .app_id("io.github.eveningstudy.arco")
            .icon(Bitmap::from_png(crate::assets::APP_MARK).expect("bundled icon"))
            .font(cpui::FontSpec::Bytes(crate::assets::INTER_REGULAR))
            .min_size(900, 600)
            .locale(assets::locale(&serde_json::Value::Null)),
        Conversation::default(),
    )
    .map_err(Into::into)
}
