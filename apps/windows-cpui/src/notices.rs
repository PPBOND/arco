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
}
impl Notices {
    pub(crate) fn configure(&mut self, settings: &Value) {
        self.settings = resolved(settings);
    }
    pub(crate) fn reset_transport(&mut self) {
        self.inflight = None;
        self.blocked = None;
        self.badge = None;
    }
    pub(crate) fn observe(&mut self, thread: &ThreadSummary, prefs: &Value) {
        let pending = thread.parent.is_none() && thread.status == ThreadStatus::AwaitingInput;
        if pending {
            self.pending.insert(thread.id.clone());
        } else {
            self.pending.remove(&thread.id);
        }
        if !pending
            && thread.parent.is_none()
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
    }
    /// A top-level thread waits for an answer.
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
            self.blocked = Some(self.revision);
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

impl crate::Conversation {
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
    fn thread_read(&self, id: &str) -> bool {
        #[cfg(windows)]
        let shown = !self.remote_active();
        #[cfg(not(windows))]
        let shown = true;
        self.product.host.visible
            && shown
            && self.product.notices.focused
            && self.product.settings_page.is_none()
            && self.selected == id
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
            #[cfg(windows)]
            if self.computer_alert(
                &thread.title,
                &crate::assets::text(&self.product.prefs, kind.key()),
                &thread.id,
            ) {
                return;
            }
            self.fetch("app.notify",serde_json::json!({"title":thread.title,"body":crate::assets::text(&self.product.prefs,kind.key()),"threadId":thread.id}),"ignore");
        }
    }
    pub(crate) fn notice_transition(&mut self, thread: &ThreadSummary) {
        if !self.product.catalogue.loaded || thread.parent.is_some() {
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
        if before.status == thread.status {
            return;
        }
        if thread.status == ThreadStatus::AwaitingInput {
            self.alert(thread, Kind::Input);
        } else if thread.status == ThreadStatus::Error && thread.unseen_failure_id.is_some() {
            self.alert(thread, Kind::Error);
        }
    }
    pub(crate) fn notice_completion(&mut self, thread: ThreadSummary) {
        if !self.product.catalogue.loaded
            || thread.parent.is_some()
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
    pub(crate) fn sync_notices(&mut self) {
        #[cfg(windows)]
        self.product.notices.focus(crate::shell::focused());
        if !self.selected.is_empty()
            && self.thread_read(&self.selected)
            && self.product.prefs["unreadCompleted"][&self.selected] == true
        {
            self.clear_unread(&self.selected.clone());
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn thread(id: &str, status: &str) -> ThreadSummary {
        serde_json::from_value(json!({"id":id,"agentId":"fixture","nativeId":id,"title":id,"source":"cli","status":status,"updatedAt":0,"live":false,"resumable":true,"childCount":0,"archived":false})).unwrap()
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
