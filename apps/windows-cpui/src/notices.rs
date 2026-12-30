#[cfg(test)]
use crate::application::SettingsRequest;
use arco_proto::{
    ThreadStatus, ThreadSummary,
    rpc::{BadgeClearMode, BadgeScope, NotificationMode, NotificationSettings},
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Complete,
    Input,
    Error,
}
impl Kind {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Complete => "notify.finished",
            Self::Input => "notify.needsInput",
            Self::Error => "notify.failed",
        }
    }
    pub(crate) fn index(self) -> usize {
        match self {
            Self::Complete => 0,
            Self::Input => 1,
            Self::Error => 2,
        }
    }
}

pub(crate) fn resolved(settings: &Value) -> NotificationSettings {
    let mut value: NotificationSettings =
        serde_json::from_value(settings["notifications"].clone()).unwrap_or_default();
    if settings["notifications"].is_null() && settings["notificationsEnabled"] == false {
        value.mode = NotificationMode::Off;
    }
    value
}

#[derive(Default)]
pub(crate) struct Notices {
    settings: NotificationSettings,
    pending: HashSet<String>,
    completed: HashSet<String>,
    focused: bool,
    cleared_on_focus: bool,
    revision: u64,
    edits: HashMap<String, (bool, u64)>,
    inflight: Option<u64>,
    blocked: Option<u64>,
    badge: Option<u32>,
    chimes: [Option<std::time::Instant>; 3],
    /// Only the latest failure of each session can return after a rejected automatic send.
    seen_failures: HashMap<String, String>,
    alerted: HashMap<String, String>,
}
impl Notices {
    pub(crate) fn configure(&mut self, settings: &Value) {
        self.settings = resolved(settings);
    }
    pub(crate) fn reset_transport(&mut self) {
        self.inflight = None;
        self.blocked = None;
        self.badge = None;
        self.seen_failures.clear();
    }
    pub(crate) fn observe(&mut self, thread: &ThreadSummary, prefs: &Value) {
        // The core ignores an acknowledgement that arrives during a tentative turn.
        if thread.status != ThreadStatus::Error || thread.unseen_failure_id.is_none() {
            self.seen_failures.remove(&thread.id);
        }
        if thread.status == ThreadStatus::Idle
            || thread.status == ThreadStatus::Error && thread.unseen_failure_id.is_none()
        {
            self.alerted.remove(&thread.id);
        }
        let pending =
            crate::child::tells_user(thread) && thread.status == ThreadStatus::AwaitingInput;
        if pending {
            self.pending.insert(thread.id.clone());
        } else {
            self.pending.remove(&thread.id);
        }
        if !pending
            && crate::child::keeps_unread(thread)
            && !thread.archived
            && prefs["unreadCompleted"][&thread.id] == true
        {
            self.completed.insert(thread.id.clone());
        } else {
            self.completed.remove(&thread.id);
        }
    }
    pub(crate) fn rebuild(&mut self, threads: &[ThreadSummary], prefs: &Value) {
        self.pending.clear();
        self.completed.clear();
        for thread in threads {
            self.observe(thread, prefs);
        }
    }
    pub(crate) fn remove(&mut self, id: &str) {
        self.pending.remove(id);
        self.completed.remove(id);
        self.seen_failures.remove(id);
        self.alerted.remove(id);
    }
    /// A thread that the user started waits for an answer.
    pub(crate) fn waiting(&self) -> bool {
        !self.pending.is_empty()
    }
    pub(crate) fn focus(&mut self, focused: bool) {
        if focused && !self.focused && self.settings.badge_clear == BadgeClearMode::OnWindowFocus {
            self.cleared_on_focus = true;
        }
        self.focused = focused;
    }
    pub(crate) fn count(&self) -> u32 {
        if !self.settings.badge_enabled {
            return 0;
        }
        let completed = if self.settings.badge_scope == BadgeScope::Attention
            && !(self.settings.badge_clear == BadgeClearMode::OnWindowFocus
                && self.cleared_on_focus)
        {
            self.completed.len()
        } else {
            0
        };
        u32::try_from(self.pending.len() + completed).unwrap_or(u32::MAX)
    }
    pub(crate) fn edit(&mut self, id: &str, unread: bool) {
        self.revision += 1;
        self.edits.insert(id.into(), (unread, self.revision));
        self.blocked = None;
        if unread {
            self.cleared_on_focus = false;
        }
    }
    pub(crate) fn merge_unconfirmed(&self, prefs: &mut Value) {
        if !self.edits.is_empty() {
            if !prefs["unreadCompleted"].is_object() {
                prefs["unreadCompleted"] = serde_json::json!({});
            }
            let unread = prefs["unreadCompleted"].as_object_mut().unwrap();
            for (id, (set, _)) in &self.edits {
                if *set {
                    unread.insert(id.clone(), Value::Bool(true));
                } else {
                    unread.remove(id);
                }
            }
        }
    }
    pub(crate) fn begin_write(&mut self) -> Option<u64> {
        if self.edits.is_empty() || self.inflight.is_some() || self.blocked == Some(self.revision) {
            return None;
        }
        self.inflight = Some(self.revision);
        Some(self.revision)
    }
    pub(crate) fn acknowledge(&mut self, revision: u64) {
        if self.inflight == Some(revision) {
            self.inflight = None;
        }
        self.edits.retain(|_, (_, at)| *at > revision);
    }
    pub(crate) fn reject(&mut self, revision: u64) {
        if self.inflight == Some(revision) {
            self.inflight = None;
            self.blocked = Some(revision);
        }
    }
    fn enabled(&self, kind: Kind, visible: bool) -> bool {
        (!self.settings.background_only || !visible)
            && match kind {
                Kind::Complete => self.settings.on_complete,
                Kind::Input => self.settings.on_input,
                Kind::Error => self.settings.on_error,
            }
    }
    fn popup(&self) -> bool {
        matches!(
            self.settings.mode,
            NotificationMode::Notifications | NotificationMode::NotificationsAndSound
        )
    }
    fn sound(&mut self, kind: Kind) -> bool {
        if !matches!(
            self.settings.mode,
            NotificationMode::Sound | NotificationMode::NotificationsAndSound
        ) {
            return false;
        }
        let now = std::time::Instant::now();
        let last = &mut self.chimes[kind.index()];
        if last.is_some_and(|at| now.duration_since(at) < std::time::Duration::from_millis(400)) {
            return false;
        }
        *last = Some(now);
        true
    }
}

// Windows gives the title one line. Keep paths, account suffixes and transcript content out.
fn toast_line(value: &str, limit: usize) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    let clean = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((end, _)) = clean.grapheme_indices(true).nth(limit) {
        format!("{}…", clean[..end].trim_end())
    } else {
        clean
    }
}

// A generated title can end with an unquoted file mention. Its name may contain
// spaces, so cutting just the first path token would still expose part of it.
fn toast_topic(title: &str) -> String {
    let prefix = title.split_whitespace().take_while(|word| {
        let bare = word.trim_start_matches(['@', '"', '\'', '`', '(', '[', '“']);
        !bare.starts_with(['/', '\\'])
            && !bare.starts_with("~/")
            && !bare.contains('\\')
            && !bare.contains(":/")
            && !bare.contains("@/")
    });
    let topic = prefix.collect::<Vec<_>>().join(" ");
    toast_line(topic.trim_end_matches('@'), 36)
}

impl crate::Conversation {
    fn notification_text(&self, thread: &ThreadSummary, kind: Kind) -> (String, String) {
        let state = crate::assets::text(&self.product.prefs, kind.key());
        let topic = toast_topic(&self.title_owner(thread).title);
        let folder = self.folder_name(thread.cwd.as_deref().unwrap_or(""));
        let project = toast_line(folder, 22);
        let name = self
            .product
            .agents
            .iter()
            .find(|a| a.id == thread.agent_id)
            .map(|a| a.name.as_str())
            .unwrap_or_else(|| arco_proto::harness_of(&thread.agent_id));
        let agent = toast_line(name.split(" · ").next().unwrap_or(name), 16);
        let header = if project.is_empty() {
            state
        } else {
            format!("{project} · {state}")
        };
        let body = if topic.is_empty() || topic == project {
            agent
        } else {
            topic
        };
        (header, body)
    }
    pub(crate) fn test_alert(&mut self, ui: &mut cpui::Ui<'_>) {
        if self.product.notices.settings.mode == NotificationMode::Off {
            ui.toast(crate::assets::text(
                &self.product.prefs,
                "settings.notificationsTestOff",
            ));
            return;
        }
        #[cfg(windows)]
        if self.product.notices.sound(Kind::Complete) {
            crate::chime::play(Kind::Complete);
        }
        if self.product.notices.popup() {
            self.fetch("app.notify",serde_json::json!({"title":crate::assets::text(&self.product.prefs,"app.name"),"body":crate::assets::text(&self.product.prefs,"settings.notificationsTestBody")}),"ignore");
        } else {
            ui.toast(crate::assets::text(
                &self.product.prefs,
                "settings.notificationsTestSound",
            ));
        }
    }
    /// The workflow page replaces the conversations, but its step dialog shows a child.
    fn shown_sessions(&self) -> impl Iterator<Item = (&str, Option<&ThreadSummary>)> {
        #[cfg(windows)]
        let shown = !self.remote_active();
        #[cfg(not(windows))]
        let shown = true;
        let reading = self.product.host.visible
            && !self.product.usage_board.open
            && shown
            && self.product.notices.focused
            && self.product.settings_page.is_none();
        let workflow = self.workflows_open();
        let open = self
            .open_sessions()
            .filter(move |(id, _)| reading && !workflow && self.on_screen(id));
        let panel = reading && (!workflow || self.product.workflows.step_view.is_some());
        let children = std::iter::once(&self.child)
            .chain(self.split.others().map(|pane| &pane.child))
            .filter(move |child| {
                panel && !child.id.is_empty() && (workflow || !self.on_screen(&child.id))
            })
            .map(move |child| {
                let at = self.product.catalogue.ids.get(&child.id);
                (child.id.as_str(), at.and_then(|&i| self.catalog.get(i)))
            });
        open.chain(children)
    }
    fn thread_read(&self, id: &str) -> bool {
        self.shown_sessions().any(|(shown, _)| shown == id)
    }
    fn alert(&mut self, thread: &ThreadSummary, kind: Kind) {
        if !self
            .product
            .notices
            .enabled(kind, self.thread_read(&thread.id))
        {
            return;
        }
        #[cfg(windows)]
        if self.product.notices.sound(kind) {
            crate::chime::play(kind);
        }
        if self.product.notices.popup() {
            // A paired computer's own core would show it on that computer. This PC shows it.
            let (title, body) = self.notification_text(thread, kind);
            #[cfg(windows)]
            if self.computer_alert(&title, &body, &thread.id) {
                return;
            }
            self.fetch(
                "app.notify",
                serde_json::json!({"title":title,"body":body,"threadId":thread.id}),
                "ignore",
            );
        }
    }
    pub(crate) fn notice_transition(&mut self, thread: &ThreadSummary) {
        // An answer has to come from the user, whoever started the session.
        let concerns =
            crate::child::tells_user(thread) || thread.status == ThreadStatus::AwaitingInput;
        if !self.product.catalogue.loaded || !concerns {
            return;
        }
        let Some(before) = self
            .product
            .catalogue
            .ids
            .get(&thread.id)
            .and_then(|&i| self.catalog.get(i))
        else {
            return;
        };
        let same = before.status == thread.status;
        let answered = before.after_answer.is_none() && thread.after_answer.is_some();
        // The answer can be read now. An alert waits for the end of the turn, which a hook can
        // still put off.
        if answered && !thread.archived && !self.thread_read(&thread.id) {
            self.set_unread(&thread.id, true);
        }
        if same {
            return;
        }
        if thread.status == ThreadStatus::AwaitingInput {
            self.alert(thread, Kind::Input);
        } else if thread.status == ThreadStatus::Error
            && let Some(failure) = &thread.unseen_failure_id
            && self.product.notices.alerted.get(&thread.id) != Some(failure)
        {
            self.product
                .notices
                .alerted
                .insert(thread.id.clone(), failure.clone());
            self.alert(thread, Kind::Error);
        }
    }
    pub(crate) fn notice_completion(&mut self, thread: ThreadSummary) {
        if !self.product.catalogue.loaded
            || !crate::child::tells_user(&thread)
            || thread.archived
            || crate::sidebar::model::stub(&thread)
        {
            return;
        }
        let index = self.product.catalogue.ids.get(&thread.id).copied();
        if index
            .and_then(|i| self.catalog.get(i))
            .is_some_and(|t| t.archived)
        {
            return;
        }
        if index.is_none() {
            self.upsert(vec![thread.clone()]);
        }
        if !self.thread_read(&thread.id) {
            self.set_unread(&thread.id, true);
        }
        self.alert(&thread, Kind::Complete);
    }
    pub(crate) fn clear_unread(&mut self, id: &str) {
        if self.product.prefs["unreadCompleted"][id] == true {
            self.set_unread(id, false);
        }
    }
    fn set_unread(&mut self, id: &str, set: bool) {
        if (self.product.prefs["unreadCompleted"][id] == true) == set {
            return;
        }
        if !self.product.prefs["unreadCompleted"].is_object() {
            self.product.prefs["unreadCompleted"] = serde_json::json!({});
        }
        let unread = self.product.prefs["unreadCompleted"]
            .as_object_mut()
            .unwrap();
        if set {
            unread.insert(id.into(), Value::Bool(true));
        } else {
            unread.remove(id);
        }
        self.product.notices.edit(id, set);
        self.product.catalogue.clock += 1;
        self.product
            .catalogue
            .changes
            .insert(id.into(), self.product.catalogue.clock);
        if let Some(thread) = self
            .product
            .catalogue
            .ids
            .get(id)
            .and_then(|&i| self.catalog.get(i))
        {
            self.product.notices.observe(thread, &self.product.prefs);
        }
        self.product.sidebar.dirty = true;
    }
    pub(crate) fn set_unread_map(&mut self, value: Value) {
        let current = self.product.prefs["unreadCompleted"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        let next = value.as_object().cloned().unwrap_or_default();
        let keys: HashSet<_> = current.keys().chain(next.keys()).cloned().collect();
        for id in keys {
            self.set_unread(&id, next.get(&id) == Some(&Value::Bool(true)));
        }
    }
    /// The user writes on below the cards of the children that failed, and has seen them by then.
    pub(crate) fn see_failed_children(&mut self) {
        let catalogue = &self.product.catalogue;
        let children = catalogue
            .delegated
            .get(&self.selected)
            .into_iter()
            .flatten();
        let children = children.filter_map(|id| self.catalog.get(*catalogue.ids.get(id)?));
        let failures: Vec<_> = children.filter_map(unseen_failure).collect();
        for failure in failures {
            self.acknowledge_failure(failure);
        }
    }
    fn acknowledge_failure(&mut self, (thread, failure): (String, String)) {
        if self.product.connected {
            let params = serde_json::json!({"threadId":thread,"failureId":failure});
            self.product.notices.seen_failures.insert(thread, failure);
            self.fetch("threads.acknowledgeFailure", params, "ignore");
        }
    }
    /// The user looks at what is on the screen, so nothing has to remind of it any more.
    fn see_open(&mut self) {
        // Most frames have nothing to clear. Borrow the pane state until an edit is needed.
        let mut unread = Vec::new();
        let mut failures = Vec::new();
        for (id, thread) in self.shown_sessions() {
            if self.product.prefs["unreadCompleted"][id] == true {
                unread.push(id.to_owned());
            }
            if self.product.connected
                && let Some(thread) = thread.filter(|t| t.id == id)
                && let Some(key) = &thread.unseen_failure_id
                && self.product.notices.seen_failures.get(id) != Some(key)
                && let Some(failure) = unseen_failure(thread)
            {
                failures.push(failure);
            }
        }
        for id in unread {
            self.clear_unread(&id);
        }
        for failure in failures {
            self.acknowledge_failure(failure);
        }
    }
    pub(crate) fn sync_notices(&mut self) {
        #[cfg(windows)]
        self.product.notices.focus(crate::shell::focused());
        #[cfg(not(windows))]
        self.product.notices.focus(self.product.focused);
        self.see_open();
        let count = self.product.notices.count();
        #[cfg(windows)]
        let count = count + self.computers_badge();
        if self.product.ready || self.product.catalogue.loaded {
            self.product.host.badge = count;
        }
        if !self.product.connected || !self.product.ready {
            return;
        }
        if let Some(revision) = self.product.notices.begin_write() {
            self.queue_unread(revision);
        }
        if self.product.notices.badge != Some(count) {
            self.product.notices.badge = Some(count);
            self.fetch("app.setBadge", serde_json::json!({"count":count}), "ignore");
        }
    }
}

/// A session that failed while nobody looked, and which failure that is.
fn unseen_failure(thread: &ThreadSummary) -> Option<(String, String)> {
    if thread.status != ThreadStatus::Error {
        return None;
    }
    let failure = thread.unseen_failure_id.clone()?;
    Some((thread.id.clone(), failure))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn thread(id: &str, status: &str) -> ThreadSummary {
        serde_json::from_value(json!({"id":id,"agentId":"fixture","nativeId":id,"title":id,"source":"cli","status":status,"updatedAt":0,"live":false,"resumable":true,"childCount":0,"archived":false})).unwrap()
    }
    #[test]
    fn completion_toast_names_the_project_and_session_without_the_transcript() {
        let mut app = crate::Conversation::default();
        app.product.prefs = json!({"language":"zh"});
        let mut t = thread("task", "idle");
        t.cwd = Some("D:/work/wqs-lmcache".into());
        t.agent_id = "codex".into();
        t.title = "核对副本池\n 与 EC 对比恢复结果".into();
        t.preview = Some("sensitive output".into());
        let (title, body) = app.notification_text(&t, Kind::Complete);
        assert_eq!(title, "wqs-lmcache · 已完成");
        assert_eq!(body, "核对副本池 与 EC 对比恢复结果");
        assert_eq!(toast_line("开发 👩‍💻 计划", 4), "开发 👩‍💻…");
    }

    #[test]
    fn notifications_omit_file_mentions_even_with_spaces() {
        let mut app = crate::Conversation::default();
        app.product.prefs = json!({"language":"zh"});
        let mut t = thread("task", "idle");
        t.cwd = Some("D:/work/demo".into());
        t.agent_id = "magpie".into();
        t.title = r"仔细调研下 @C:\Users\example\Downloads\My private file.pdf".into();
        for kind in [Kind::Complete, Kind::Input, Kind::Error] {
            let (title, body) = app.notification_text(&t, kind);
            assert!(title.starts_with("demo · "));
            assert_eq!(body, "仔细调研下");
        }
        for title in [
            r"@\\server\share\name",
            "“/home/user/My file”",
            "@C:/work/file",
            "~/Documents/file",
        ] {
            t.title = title.into();
            assert_eq!(app.notification_text(&t, Kind::Complete).1, "magpie");
        }
    }
    #[test]
    fn legacy_notification_off_and_explicit_settings_have_the_original_defaults() {
        assert_eq!(resolved(&json!({})), NotificationSettings::default());
        assert_eq!(
            resolved(&json!({"notificationsEnabled":false})).mode,
            NotificationMode::Off
        );
        assert_eq!(
            resolved(&json!({"notificationsEnabled":false,"notifications":{}})).mode,
            NotificationMode::Notifications
        );
    }
    #[test]
    fn badge_counts_roots_once_and_focus_hides_only_completed_attention() {
        let mut model = Notices::default();
        let mut pending = thread("pending", "awaiting_input");
        pending.archived = true;
        let completed = thread("completed", "idle");
        let mut archived = thread("archived", "idle");
        archived.archived = true;
        let mut child = thread("child", "awaiting_input");
        child.parent = Some(arco_proto::ThreadParent {
            delegated: false,
            thread_id: "pending".into(),
            call_id: None,
            confidence: arco_proto::LinkConfidence::Exact,
        });
        let prefs = json!({"unreadCompleted":{"pending":true,"completed":true,"archived":true,"child":true}});
        model.rebuild(&[pending, completed, archived, child], &prefs);
        assert_eq!(model.count(), 2);
        model.configure(&json!({"notifications":{"badgeScope":"needs_input"}}));
        assert_eq!(model.count(), 1);
        model.configure(&json!({"notifications":{"badgeClear":"on_window_focus"}}));
        model.focus(true);
        assert_eq!(model.count(), 1);
        model.edit("new-completion", true);
        assert!(!model.cleared_on_focus);
        assert_eq!(model.count(), 2);
        model.focus(true);
        assert_eq!(model.count(), 2);
        model.focus(false);
        model.focus(true);
        assert_eq!(model.count(), 1);
        model.configure(&json!({"notifications":{"badgeEnabled":false}}));
        assert_eq!(model.count(), 0);
    }
    #[test]
    fn unconfirmed_edits_survive_old_receipts_failures_and_reconnect_snapshots() {
        let mut model = Notices::default();
        model.edit("a", true);
        let first = model.begin_write().unwrap();
        model.edit("a", false);
        model.edit("b", true);
        assert!(model.begin_write().is_none());
        model.acknowledge(first);
        let mut prefs = json!({"unreadCompleted":{"a":true,"remote":true}});
        model.merge_unconfirmed(&mut prefs);
        assert_eq!(prefs["unreadCompleted"], json!({"b":true,"remote":true}));
        let next = model.begin_write().unwrap();
        model.reject(next);
        assert!(model.begin_write().is_none());
        model.reset_transport();
        assert_eq!(model.begin_write(), Some(next));
        model.acknowledge(next);
        assert!(model.edits.is_empty());
    }
    #[test]
    fn a_rejected_write_does_not_block_an_edit_made_while_it_was_in_flight() {
        let mut model = Notices::default();
        model.edit("a", true);
        let first = model.begin_write().unwrap();
        model.edit("a", false);
        model.reject(first);
        let next = model.begin_write().unwrap();
        assert!(next > first);
        model.reject(next);
        assert_eq!(model.begin_write(), None);
    }
    #[test]
    fn history_and_idle_transitions_do_not_infer_a_live_completion() {
        let mut app = crate::Conversation::default();
        app.product.ready = true;
        app.product.catalogue.loaded = true;
        app.product.connected = true;
        app.product
            .notices
            .configure(&json!({"notifications":{"mode":"off"}}));
        app.merge_summaries(vec![thread("a", "idle")]);
        app.upsert(vec![thread("a", "running")]);
        app.upsert(vec![thread("a", "idle")]);
        assert_ne!(app.product.prefs["unreadCompleted"]["a"], true);
        app.notice_completion(thread("a", "idle"));
        assert_eq!(app.product.prefs["unreadCompleted"]["a"], true);
        app.sync_notices();
        let pending = app.product.pending.len();
        app.sync_notices();
        assert_eq!(app.product.pending.len(), pending);
        app.product.host.visible = true;
        app.product.settings_page = Some("general".into());
        app.selected = "a".into();
        app.notice_completion(thread("a", "idle"));
        assert_eq!(app.product.prefs["unreadCompleted"]["a"], true);
        app.open("a".into());
        assert_eq!(app.product.settings_page, None);
        assert_ne!(app.product.prefs["unreadCompleted"]["a"], true);
    }
    #[test]
    fn only_the_focused_window_counts_as_reading_the_selected_thread() {
        let mut app = crate::Conversation::default();
        app.product.catalogue.loaded = true;
        app.product
            .notices
            .configure(&json!({"notifications":{"mode":"off"}}));
        app.upsert(vec![thread("a", "idle")]);
        app.product.host.visible = true;
        app.selected = "a".into();
        app.product.notices.focus(false);
        app.notice_completion(thread("a", "idle"));
        assert_eq!(app.product.prefs["unreadCompleted"]["a"], true);
        assert!(
            app.product
                .notices
                .enabled(Kind::Input, app.thread_read("a"))
        );
        app.clear_unread("a");
        app.product.notices.focus(true);
        app.notice_completion(thread("a", "idle"));
        assert_ne!(app.product.prefs["unreadCompleted"]["a"], true);
        assert!(
            !app.product
                .notices
                .enabled(Kind::Input, app.thread_read("a"))
        );
        app.product.host.visible = false;
        app.notice_completion(thread("a", "idle"));
        assert_eq!(app.product.prefs["unreadCompleted"]["a"], true);
    }
    #[cfg(not(windows))]
    #[test]
    fn cpui_focus_clears_the_visible_thread_on_unix() {
        let mut app = crate::Conversation::default();
        app.product.host.visible = true;
        app.selected = "a".into();
        app.set_unread("a", true);
        app.sync_notices();
        assert_eq!(app.product.prefs["unreadCompleted"]["a"], true);
        app.product.focused = true;
        app.sync_notices();
        assert_ne!(app.product.prefs["unreadCompleted"]["a"], true);
        app.product.focused = false;
        app.sync_notices();
        assert!(!app.thread_read("a"));
    }

    #[test]
    fn workflow_reads_the_step_dialog_but_not_the_conversation_behind_it() {
        let mut app = crate::Conversation::default();
        app.product.catalogue.loaded = true;
        app.product.host.visible = true;
        app.product.notices.focus(true);
        app.selected = "behind".into();
        app.open_workflows(crate::workflows::Page::Run("run".into()));
        app.notice_completion(thread("behind", "idle"));
        assert_eq!(app.product.pending.len(), 1);
        app.product.workflows.step_view = Some(Box::default());
        app.child.id = "step".into();
        app.set_unread("step", true);
        app.see_open();
        assert_eq!(app.product.prefs["unreadCompleted"], json!({"behind":true}));
        assert!(app.thread_read("step"));
    }
    #[test]
    fn archived_child_and_catalog_stub_completions_do_not_mark_unread() {
        let mut app = crate::Conversation::default();
        app.product.catalogue.loaded = true;
        let mut archived = thread("archived", "idle");
        archived.archived = true;
        let mut child = thread("child", "idle");
        child.parent = Some(arco_proto::ThreadParent {
            delegated: false,
            thread_id: "root".into(),
            call_id: None,
            confidence: arco_proto::LinkConfidence::Exact,
        });
        let mut stub = thread("stub", "idle");
        stub.origin = Some("Codex desktop catalog (fixture)".into());
        for thread in [archived, child, stub] {
            app.notice_completion(thread);
        }
        assert!(app.product.notices.edits.is_empty());
        assert!(app.product.pending.is_empty());
    }

    #[test]
    fn a_child_alerts_only_when_it_needs_an_answer() {
        let mut app = crate::Conversation::default();
        app.product.catalogue.loaded = true;
        let child = |status: &str| {
            let mut child = thread("child", status);
            child.parent = Some(arco_proto::ThreadParent {
                delegated: false,
                thread_id: "root".into(),
                call_id: None,
                confidence: arco_proto::LinkConfidence::Exact,
            });
            child
        };
        app.upsert(vec![child("running")]);
        app.notice_transition(&child("error"));
        app.notice_transition(&child("idle"));
        assert!(app.product.pending.is_empty());
        app.notice_transition(&child("awaiting_input"));
        assert_eq!(app.product.pending.len(), 1);
    }

    /// A child session. The one of an agent has the call that asked for it.
    fn child(id: &str, status: &str, call: Option<&str>) -> ThreadSummary {
        let mut child = thread(id, status);
        child.parent = Some(arco_proto::ThreadParent {
            call_id: call.map(str::to_owned),
            ..arco_proto::ThreadParent::delegated("root".into())
        });
        child
    }

    #[test]
    fn a_child_that_the_user_started_is_announced_like_any_conversation() {
        // The user can also go on with a child that an agent started.
        for (call, began, told) in [
            (None, false, true),
            (Some("call"), false, false),
            (Some("call"), true, true),
        ] {
            let child = |id: &str, status: &str, call: Option<&str>| {
                let mut child = child(id, status, call);
                child.last_turn = (status != "running").then(|| ended(began));
                child
            };
            let mut app = crate::Conversation::default();
            app.product.catalogue.loaded = true;
            app.upsert(vec![child("ends", "running", call)]);
            app.notice_completion(child("ends", "idle", call));
            app.upsert(vec![child("ends", "idle", call)]);
            let unread = app.product.prefs["unreadCompleted"]["ends"] == true;
            assert_eq!(
                (unread, app.product.pending.len()),
                (told, usize::from(told))
            );
            assert_eq!(app.product.notices.count(), u32::from(told));

            app.upsert(vec![child("fails", "running", call)]);
            let mut failed = child("fails", "error", call);
            failed.unseen_failure_id = Some("failure".into());
            app.notice_transition(&failed);
            assert_eq!(app.product.pending.len(), 2 * usize::from(told));
        }
    }

    fn ended(for_user: bool) -> arco_proto::LastTurn {
        arco_proto::LastTurn {
            stop_reason: arco_proto::StopReason::EndTurn,
            ended_at: 1,
            error: None,
            for_user,
        }
    }

    #[test]
    fn a_reply_to_the_user_stays_unread_when_the_parent_goes_on_with_the_child() {
        let mut app = crate::Conversation::default();
        app.product.catalogue.loaded = true;
        let asked = |status: &str, for_user: Option<bool>| {
            let mut child = child("asked", status, Some("call"));
            child.last_turn = for_user.map(ended);
            child
        };
        app.upsert(vec![asked("running", None)]);
        app.notice_completion(asked("idle", Some(true)));
        for thread in [
            asked("idle", Some(true)),
            asked("running", None),
            asked("idle", Some(false)),
        ] {
            app.upsert(vec![thread]);
            assert_eq!(app.product.prefs["unreadCompleted"]["asked"], true);
            assert_eq!(app.product.notices.count(), 1);
        }
        assert_eq!(app.product.pending.len(), 1, "one alert");
    }

    /// Arco begins a turn to pass on some news, the agent does not want it yet, and everything is
    /// as it was.
    #[test]
    fn a_failure_that_shows_again_alerts_once() {
        let mut app = crate::Conversation::default();
        app.product.catalogue.loaded = true;
        let mut failed = thread("a", "error");
        failed.unseen_failure_id = Some("one".into());
        let mut later = failed.clone();
        later.unseen_failure_id = Some("two".into());
        for (failed, alerts) in [(&failed, 1), (&failed, 1), (&later, 2)] {
            app.upsert(vec![thread("a", "running")]);
            app.notice_transition(failed);
            app.upsert(vec![failed.clone()]);
            assert_eq!(app.product.pending.len(), alerts);
            assert_eq!(app.product.notices.alerted.len(), 1);
        }
        app.remove_threads(vec!["a".into()]);
        assert!(app.product.notices.alerted.is_empty());
    }

    #[test]
    fn a_child_is_read_in_the_panel_beside_its_parent() {
        let mut app = crate::Conversation::default();
        app.product.catalogue.loaded = true;
        app.product.host.visible = true;
        app.product.notices.focus(true);
        app.selected = "root".into();
        app.child.id = "beside".into();
        app.upsert(vec![child("beside", "running", None)]);
        app.notice_completion(child("beside", "idle", None));
        assert_ne!(app.product.prefs["unreadCompleted"]["beside"], true);
        assert!(app.product.pending.is_empty(), "the user is watching");

        app.set_unread("beside", true);
        app.see_open();
        assert_ne!(app.product.prefs["unreadCompleted"]["beside"], true);
    }

    #[test]
    fn metadata_pages_do_not_alert_but_live_transitions_do() {
        let mut app = crate::Conversation::default();
        app.product.catalogue.loaded = true;
        app.merge_summaries(vec![thread("a", "idle")]);
        app.upsert_page(
            vec![thread("a", "awaiting_input")],
            app.product.catalogue.clock,
        );
        assert!(app.product.pending.is_empty());
        app.reset_catalogue(vec![thread("a", "idle")], app.product.catalogue.clock);
        app.update_model(crate::backend::Update::event(
            arco_proto::rpc::ServerEvent::ThreadsUpserted {
                threads: vec![thread("a", "awaiting_input")],
            },
        ));
        assert_eq!(app.product.pending.len(), 1);
    }

    #[test]
    fn a_failure_is_seen_in_the_conversation_and_in_the_panel_beside_it() {
        let mut app = crate::Conversation::default();
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        app.product.host.visible = true;
        app.product.notices.focus(true);
        app.selected = "open".into();
        app.child.id = "beside".into();
        let failed = ["open", "beside", "elsewhere"].map(|id| {
            let mut failed = thread(id, "error");
            failed.unseen_failure_id = Some([id, " failed"].concat());
            failed
        });
        app.upsert(failed.to_vec());
        let mut seen = |app: &mut crate::Conversation| {
            app.see_open();
            let mut seen = Vec::new();
            while let Ok(command) = commands.try_recv() {
                if let crate::Command::Rpc(_, "threads.acknowledgeFailure", params) = command {
                    seen.push(params["failureId"].clone());
                }
            }
            seen
        };
        assert_eq!(seen(&mut app), ["open failed", "beside failed"]);
        assert!(seen(&mut app).is_empty(), "the core is told once");
        app.upsert(vec![thread("open", "running")]);
        app.upsert(vec![failed[0].clone()]);
        assert_eq!(seen(&mut app), ["open failed"], "the failure came back");
        app.upsert(vec![thread("open", "idle"), thread("beside", "error")]);
        assert!(app.product.notices.seen_failures.is_empty());
    }

    #[test]
    fn an_answer_is_unread_before_a_hook_lets_the_turn_end() {
        let mut app = crate::Conversation::default();
        app.product.catalogue.loaded = true;
        app.merge_summaries(vec![thread("a", "running")]);
        let mut answered = thread("a", "running");
        answered.after_answer = Some("Stop hook".into());
        let tell = |app: &mut crate::Conversation, thread: ThreadSummary| {
            app.update_model(crate::backend::Update::event(
                arco_proto::rpc::ServerEvent::ThreadsUpserted {
                    threads: vec![thread],
                },
            ));
        };
        tell(&mut app, answered);
        assert_eq!(app.product.prefs["unreadCompleted"]["a"], true);
        assert!(app.product.pending.is_empty(), "the alert waits");
        app.notice_completion(thread("a", "idle"));
        assert_eq!(app.product.pending.len(), 1);
    }

    #[test]
    fn archive_remove_and_old_preferences_cannot_restore_a_cleared_marker() {
        let mut app = crate::Conversation::default();
        app.product.ready = true;
        app.product.connected = true;
        app.product.catalogue.loaded = true;
        app.product
            .notices
            .configure(&json!({"notifications":{"mode":"off"}}));
        app.upsert(vec![thread("a", "idle")]);
        app.notice_completion(thread("a", "idle"));
        let mut archived = thread("a", "idle");
        archived.archived = true;
        app.upsert(vec![archived]);
        app.upsert(vec![thread("a", "idle")]);
        assert_ne!(app.product.prefs["unreadCompleted"]["a"], true);
        assert_eq!(app.product.notices.count(), 0);
        app.notice_completion(thread("a", "idle"));
        app.remove_threads(vec!["a".into()]);
        assert_ne!(app.product.prefs["unreadCompleted"]["a"], true);
        app.sync_notices();
        let write = app
            .product
            .pending
            .iter()
            .find_map(|(&id, p)| {
                matches!(
                    p,
                    crate::application::Pending::Settings(SettingsRequest::Preferences(_))
                )
                .then_some(id)
            })
            .unwrap();
        app.fetch("prefs.get", json!({}), "prefs");
        let read = app.product.next;
        app.receive_reply(write, json!({}));
        app.receive_reply(read, json!({"prefs":{"unreadCompleted":{"a":true}}}));
        assert_ne!(app.product.prefs["unreadCompleted"]["a"], true);
    }

    #[test]
    fn old_badge_echoes_do_not_replace_the_current_incremental_count() {
        let mut app = crate::Conversation::default();
        app.product.ready = true;
        app.product.connected = true;
        app.product.catalogue.loaded = true;
        app.product
            .notices
            .configure(&json!({"notifications":{"mode":"off"}}));
        for id in ["a", "b"] {
            app.notice_completion(thread(id, "idle"));
            app.sync_notices();
        }
        assert_eq!(app.product.host.badge, 2);
        app.update_model(crate::backend::Update::Badge(1));
        app.sync_notices();
        assert_eq!(app.product.host.badge, 2);
        app.product.connected = false;
        app.update_model(crate::backend::Update::Badge(1));
        app.sync_notices();
        assert_eq!(app.product.host.badge, 2);
    }
}
