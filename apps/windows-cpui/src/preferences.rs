//! `prefs.set` replaces one device's complete document. Keep explicit edits until
//! delivery is confirmed, and merge reads before writing a replacement snapshot.
use crate::application::SettingsRequest;
use crate::{Conversation, application::Pending};
#[cfg(test)]
use serde_json::json;
use serde_json::{Map, Value};

#[derive(Default)]
pub(crate) struct Store {
    dirty: Map<String, Value>,
    acked_during_read: Map<String, Value>,
    reading: bool,
    epoch: u64,
    next: u64,
    writing: Option<u64>,
    unread: Option<u64>,
    unread_ack: Option<u64>,
    blocked: bool,
    error: String,
}

pub(crate) struct Write {
    epoch: u64,
    serial: u64,
    values: Map<String, Value>,
    unread: Option<u64>,
}
impl Store {
    pub(crate) fn reset_transport(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.writing = None;
        self.reading = false;
        self.acked_during_read.clear();
        self.blocked = false;
        self.unread = None;
        self.unread_ack = None;
    }
    pub(crate) fn begin_read(&mut self) {
        self.reading = true;
        self.acked_during_read.clear();
    }
    fn owns(&self, write: &Write) -> bool {
        write.epoch == self.epoch && self.writing == Some(write.serial)
    }
}
impl Conversation {
    pub(crate) fn preferences_read_failed(&mut self) {
        let store = &mut self.product.pref_store;
        store.reading = false;
        store.acked_during_read.clear();
        if let Some(revision) = store.unread_ack.take() {
            self.product.notices.acknowledge(revision);
        }
        self.flush_prefs();
    }
    pub(crate) fn queue_prefs(&mut self, patch: Map<String, Value>) {
        #[cfg(windows)]
        if let Some(guest) = self.guest.as_deref_mut() {
            guest.edit_shared(&patch);
        }
        let store = &mut self.product.pref_store;
        for (key, value) in patch {
            // The local window persists shared edits.
            #[cfg(windows)]
            if self
                .guest
                .as_ref()
                .is_some_and(|guest| guest.edited.contains_key(&key))
            {
                continue;
            }
            store.blocked = false;
            store.dirty.insert(key, value);
        }
    }
    pub(crate) fn flush_prefs(&mut self) {
        let store = &mut self.product.pref_store;
        if !self.product.ready
            || !self.product.connected
            || store.reading
            || store.writing.is_some()
            || store.blocked
            || (store.dirty.is_empty() && store.unread.is_none())
        {
            return;
        }
        // An earlier write can finish while the divider is still being dragged.
        if store.unread.is_none()
            && !self.product.resize_prefs.is_empty()
            && store
                .dirty
                .keys()
                .all(|key| self.product.resize_prefs.contains_key(key))
        {
            return;
        }
        store.next = store.next.wrapping_add(1);
        store.writing = Some(store.next);
        let write = Write {
            epoch: store.epoch,
            serial: store.next,
            values: store.dirty.clone(),
            unread: self.product.notices.begin_write().or(store.unread.take()),
        };
        #[allow(unused_mut)]
        let mut prefs = self.product.prefs.clone();
        #[cfg(windows)]
        if self.guest.is_some() {
            crate::relay::strip_shared(&mut prefs);
        }
        self.rpc(
            "prefs.set",
            Value::Object(Map::from_iter([("prefs".into(), prefs)])),
            Pending::Settings(SettingsRequest::Preferences(write)),
        );
    }
    /// Retry a rejected snapshot without resetting reads or notification state on a live link.
    pub(crate) fn retry_rejected_preferences(&mut self) -> bool {
        if !std::mem::take(&mut self.product.pref_store.blocked) {
            return false;
        }
        self.flush_prefs();
        self.product.pref_store.writing.is_some()
    }
    pub(crate) fn flush_pane_prefs(&mut self) {
        if !self.product.resize_prefs.is_empty() {
            self.product.resize_prefs.clear();
            self.flush_prefs();
        }
    }
    pub(crate) fn queue_unread(&mut self, revision: u64) {
        self.product.pref_store.blocked = false;
        self.product.pref_store.unread = Some(revision);
        self.flush_prefs();
    }
    pub(crate) fn receive_preferences(&mut self, raw: Value) {
        let mut prefs = match raw {
            Value::Object(prefs) => prefs,
            _ => Map::new(),
        };
        let store = &mut self.product.pref_store;
        prefs.append(&mut store.acked_during_read);
        for (key, value) in &store.dirty {
            prefs.insert(key.clone(), value.clone());
        }
        self.product.prefs = Value::Object(prefs);
        #[cfg(windows)]
        if let Some(guest) = self.guest.as_deref() {
            guest.preferences_replaced(&mut self.product.prefs);
        }
        // Unread edits are per thread, including removals. A stale whole map
        // must not erase another thread restored by this read.
        self.product
            .notices
            .merge_unconfirmed(&mut self.product.prefs);
        store.reading = false;
        if let Some(revision) = store.unread_ack.take() {
            self.product.notices.acknowledge(revision);
        }
        self.product.ready = true;
        self.flush_prefs();
    }
    pub(crate) fn preferences_written(&mut self, write: Write) {
        let store = &mut self.product.pref_store;
        if !store.owns(&write) {
            return;
        }
        store.writing = None;
        store
            .dirty
            .retain(|key, value| write.values.get(key) != Some(value));
        if store.reading {
            // Only the write already in flight can finish before this read.
            store.acked_during_read = write.values;
        }
        if let Some(revision) = write.unread {
            if store.reading {
                store.unread_ack = Some(revision);
            } else {
                self.product.notices.acknowledge(revision);
            }
        }
        if !store.error.is_empty() && self.status == store.error {
            self.status.clear();
        }
        store.error.clear();
        self.flush_prefs();
    }
    pub(crate) fn preferences_rejected(&mut self, write: Write, message: String) {
        let store = &mut self.product.pref_store;
        if !store.owns(&write) {
            return;
        }
        store.writing = None;
        // Release the notice ticket, but acknowledge its edits if a later replacement succeeds.
        store.unread = store.unread.or(write.unread);
        if let Some(revision) = store.unread {
            self.product.notices.reject(revision);
        }
        // A paired view calls flush_prefs on every frame, even without a new edit.
        store.blocked = true;
        store.error = format!("Could not save preferences: {message}");
        self.status = store.error.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use crate::assets;
    use crate::backend::{Backend, Command};
    use tokio::sync::mpsc::UnboundedReceiver;
    fn app() -> (Conversation, UnboundedReceiver<Command>) {
        let mut app = Conversation::default();
        let (backend, commands) = Backend::recording();
        app.backend = Some(backend);
        app.product.ready = true;
        app.product.connected = true;
        app.product.prefs = json!({"language":"en","chatFontSize":15.5,"future":{"keep":[1,2]}});
        (app, commands)
    }
    fn next_write(commands: &mut UnboundedReceiver<Command>) -> (u64, Value) {
        while let Ok(command) = commands.try_recv() {
            if let Command::Rpc(id, "prefs.set", params) = command {
                return (id, params["prefs"].clone());
            }
        }
        panic!("No preference replacement was sent");
    }
    fn replace_all(
        app: &mut Conversation,
        commands: &mut UnboundedReceiver<Command>,
        stored: &mut Value,
    ) -> usize {
        let mut writes = 0;
        while let Ok(command) = commands.try_recv() {
            if let Command::Rpc(id, "prefs.set", params) = command {
                *stored = params["prefs"].clone();
                writes += 1;
                app.receive_reply(id, json!({}));
            }
        }
        writes
    }
    #[test]
    fn replacement_store_keeps_ssh_theme_resize_unknown_fields_and_nulls_together() {
        let (mut app, mut commands) = app();
        let mut stored = app.product.prefs.clone();
        app.pref("sshRecent", json!(["nas"]));
        app.pref("sshLogins", json!({"nas":{"auth":"private_key"}}));
        app.pref("customThemes", json!([{"id":"mine"}]));
        app.pref("themeId", json!("mine"));
        app.pane_pref("sidebarWidth", json!(321));
        app.flush_pane_prefs();
        app.pref("fontScale", json!("large"));
        assert_eq!(replace_all(&mut app, &mut commands, &mut stored), 2);
        assert_eq!(stored["language"], "en");
        assert_eq!(stored["future"], json!({"keep":[1,2]}));
        assert_eq!(stored["sshRecent"], json!(["nas"]));
        assert_eq!(stored["sshLogins"]["nas"]["auth"], "private_key");
        assert_eq!(stored["themeId"], stored["customThemes"][0]["id"]);
        assert_eq!(stored["sidebarWidth"], 321);
        assert!(stored["chatFontSize"].is_null());
        assert!(app.product.pref_store.dirty.is_empty());
    }
    #[test]
    fn an_edit_before_initial_read_waits_for_and_preserves_the_complete_baseline() {
        let (mut app, mut commands) = app();
        app.product.ready = false;
        app.product.prefs = json!({});
        app.pref("language", json!("zh"));
        assert!(commands.try_recv().is_err());
        app.fetch("prefs.get", json!({}), "prefs");
        let read = app.product.next;
        app.receive_reply(
            read,
            json!({"prefs":{"language":"en","themeId":"retained","unknown":42}}),
        );
        let mut stored = Value::Null;
        replace_all(&mut app, &mut commands, &mut stored);
        assert_eq!(
            stored,
            json!({"language":"zh","themeId":"retained","unknown":42})
        );
    }
    #[test]
    fn an_ack_during_a_read_does_not_erase_edits_from_a_late_baseline() {
        let (mut app, mut commands) = app();
        app.pref("language", json!("zh"));
        let (write, _) = next_write(&mut commands);
        app.fetch("prefs.get", json!({}), "prefs");
        let read = app.product.next;
        app.pref("chatWidth", json!("wide"));
        app.receive_reply(write, json!({}));
        app.receive_reply(read, json!({"prefs":{"language":"en","remoteField":7}}));
        let mut stored = Value::Null;
        replace_all(&mut app, &mut commands, &mut stored);
        assert_eq!(stored["language"], "zh");
        assert_eq!(stored["chatWidth"], "wide");
        assert_eq!(stored["remoteField"], 7);
    }
    #[test]
    fn newer_edit_wins_over_ack_during_read() {
        let (mut app, mut commands) = app();
        app.pref("language", json!("zh"));
        let (write, _) = next_write(&mut commands);
        app.fetch("prefs.get", json!({}), "prefs");
        let read = app.product.next;
        app.pref("language", json!("ja"));
        app.receive_reply(write, json!({}));
        app.receive_reply(read, json!({"prefs":{"language":"en","remote":7}}));
        let (_, prefs) = next_write(&mut commands);
        assert_eq!(prefs, json!({"language":"ja","remote":7}));
    }

    #[test]
    fn write_ack_waits_for_resize_end() {
        let (mut app, mut commands) = app();
        app.pref("language", json!("zh"));
        let (write, _) = next_write(&mut commands);
        app.pane_pref("sidebarWidth", json!(260));
        app.receive_reply(write, json!({}));
        assert!(commands.try_recv().is_err());
        app.pane_pref("sidebarWidth", json!(310));
        app.flush_pane_prefs();
        let (_, prefs) = next_write(&mut commands);
        assert_eq!(prefs["sidebarWidth"], 310);
    }

    #[cfg(windows)]
    #[test]
    fn guest_keeps_shared_edits_local() {
        let (app, mut commands) = app();
        let home = tempfile::tempdir().unwrap();
        let mut guest = Conversation::sample_computer("card", "Studio", home.path(), app);
        guest.pref("theme", json!("dark"));
        assert!(commands.try_recv().is_err());
        guest.apply_pref_patch(Map::from_iter([
            ("composerShowLimits".into(), json!(true)),
            ("usageDisplay".into(), json!("used")),
        ]));
        let (_, prefs) = next_write(&mut commands);
        assert_eq!(prefs["usageDisplay"], "used");
        assert!(prefs.get("theme").is_none() && prefs.get("composerShowLimits").is_none());
        let edited = &guest.guest.as_ref().unwrap().edited;
        assert_eq!(edited["theme"], "dark");
        assert_eq!(edited["composerShowLimits"], true);
    }

    #[test]
    fn reconnect_and_old_ack_keep_unconfirmed_new_values() {
        let (mut app, mut commands) = app();
        app.pref("language", json!("zh"));
        let (old, _) = next_write(&mut commands);
        app.product.pref_store.reset_transport();
        app.product.ready = false;
        app.pref("language", json!("ja"));
        app.fetch("prefs.get", json!({}), "prefs");
        let read = app.product.next;
        app.receive_reply(old, json!({}));
        app.receive_reply(read, json!({"prefs":{"language":"en","serverOnly":true}}));
        let mut stored = Value::Null;
        replace_all(&mut app, &mut commands, &mut stored);
        assert_eq!(stored["language"], "ja");
        assert_eq!(stored["serverOnly"], true);
    }
    #[test]
    fn failed_delivery_keeps_edits_without_a_retry_loop_and_later_recovers() {
        let (mut app, mut commands) = app();
        app.pref("language", json!("zh"));
        let (write, _) = next_write(&mut commands);
        app.reject_reply(write, "delivery_unknown".into(), "closed".into());
        // The local window flushes on every frame while a paired computer is shown.
        app.flush_prefs();
        app.flush_prefs();
        assert!(commands.try_recv().is_err());
        assert_eq!(app.product.pref_store.dirty["language"], "zh");
        app.pref("uiZoom", json!(1.25));
        let mut stored = Value::Null;
        replace_all(&mut app, &mut commands, &mut stored);
        assert_eq!(stored["language"], "zh");
        assert_eq!(stored["uiZoom"], 1.25);
        assert!(app.status.is_empty());
    }
    #[test]
    fn unread_rebase_retains_other_threads_and_does_not_restore_a_confirmed_removal() {
        let (mut app, mut commands) = app();
        app.product.prefs["unreadCompleted"] = json!({"a":true,"b":true});
        app.clear_unread("a");
        app.sync_notices();
        let (write, _) = next_write(&mut commands);
        app.fetch("prefs.get", json!({}), "prefs");
        let read = app.product.next;
        app.receive_reply(write, json!({}));
        app.receive_reply(
            read,
            json!({"prefs":{"unreadCompleted":{"a":true,"b":true,"c":true},"future":19}}),
        );
        assert_ne!(app.product.prefs["unreadCompleted"]["a"], true);
        assert_eq!(app.product.prefs["unreadCompleted"]["b"], true);
        assert_eq!(app.product.prefs["unreadCompleted"]["c"], true);
        assert_eq!(app.product.prefs["future"], 19);
    }
    #[test]
    fn a_failed_normal_write_releases_the_unread_ticket_queued_behind_it() {
        let (mut app, mut commands) = app();
        app.product.prefs["unreadCompleted"] = json!({"a":true,"b":true});
        app.pref("language", json!("zh"));
        let (ordinary, _) = next_write(&mut commands);
        app.clear_unread("a");
        app.sync_notices();
        assert!(app.product.pref_store.unread.is_some());
        app.reject_reply(ordinary, "internal".into(), "write failed".into());
        app.sync_notices();
        while let Ok(command) = commands.try_recv() {
            assert!(!matches!(command, Command::Rpc(_, "prefs.set", _)));
        }
        app.clear_unread("b");
        app.sync_notices();
        let (write, snapshot) = next_write(&mut commands);
        assert_eq!(snapshot["language"], "zh");
        assert_ne!(snapshot["unreadCompleted"]["a"], true);
        assert_ne!(snapshot["unreadCompleted"]["b"], true);
        app.receive_reply(write, json!({}));
        app.sync_notices();
        while let Ok(command) = commands.try_recv() {
            assert!(!matches!(command, Command::Rpc(_, "prefs.set", _)));
        }
    }
    #[test]
    fn later_write_confirms_rejected_unread_edits() {
        let (mut app, mut commands) = app();
        app.product.prefs["unreadCompleted"] = json!({"a":true});
        app.clear_unread("a");
        app.sync_notices();
        let (write, _) = next_write(&mut commands);
        app.reject_reply(write, "internal".into(), "write failed".into());
        app.pref("language", json!("zh"));
        let (retry, prefs) = next_write(&mut commands);
        assert_ne!(prefs["unreadCompleted"]["a"], true);
        app.receive_reply(retry, json!({}));
        // A new completion on the host must survive the next read.
        app.receive_preferences(json!({"unreadCompleted":{"a":true}}));
        assert_eq!(app.product.prefs["unreadCompleted"]["a"], true);
    }
    #[test]
    fn a_failed_read_releases_deferred_unread_ack_and_flushes_ready_edits() {
        let (mut app, mut commands) = app();
        app.product.prefs["unreadCompleted"] = json!({"a":true,"b":true});
        app.clear_unread("a");
        app.sync_notices();
        let (write, _) = next_write(&mut commands);
        app.fetch("prefs.get", json!({}), "prefs");
        let read = app.product.next;
        app.pref("language", json!("zh"));
        app.receive_reply(write, json!({}));
        app.reject_reply(read, "internal".into(), "read failed".into());
        let mut stored = Value::Null;
        replace_all(&mut app, &mut commands, &mut stored);
        assert_eq!(stored["language"], "zh");
        app.clear_unread("b");
        app.sync_notices();
        let (_, next) = next_write(&mut commands);
        assert_ne!(next["unreadCompleted"]["a"], true);
        assert_ne!(next["unreadCompleted"]["b"], true);
        assert_eq!(next["future"], json!({"keep":[1,2]}));
    }
    #[cfg(windows)]
    #[test]
    fn the_actual_entry_waits_for_preferences_before_exposing_collection_controls() {
        use cpui::accesskit::Role;
        let (mut app, _) = app();
        app.product.ready = false;
        let mut d = crate::test_driver::Driver::with_size(app, 1152., 720.);
        d.frame();
        assert!(
            !d.nodes().iter().any(|(_, node)| node.role() == Role::Button
                && node.label() == Some(assets::t("ssh.title")))
        );
        d.app
            .receive_preferences(json!({"language":"en","sshRecent":["retained"]}));
        d.frame();
        assert!(
            d.nodes().iter().any(|(_, node)| node.role() == Role::Button
                && node.label() == Some(assets::t("ssh.title")))
        );
        assert_eq!(d.app.product.prefs["sshRecent"], json!(["retained"]));
    }
}
