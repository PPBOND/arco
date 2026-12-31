use super::{Conversation, Pending, Ui, Value, json};

impl Conversation {
    #[cfg(windows)]
    pub(crate) fn startup_updates(&mut self, waker: cpui::Waker) {
        if self.product.prefs["desktopUpdateReminders"] == false {
            if let Some(timer) = self.product.updates.timer.take() {
                timer.abort();
            }
            self.product.updates.due = None;
            return;
        }
        if !self.product.ready
            || !self.product.connected
            || self.product.updates.checking
            || self.product.host.app_info.is_none()
            || self.core.upgrade().is_none()
        {
            return;
        }
        let Some(runtime) = self.core_runtime.as_ref() else {
            return;
        };
        let now = std::time::Instant::now();
        let updates = &mut self.product.updates;
        let due = *updates
            .due
            .get_or_insert_with(|| now + std::time::Duration::from_millis(4500));
        if now < due {
            updates.timer.get_or_insert_with(|| {
                runtime.spawn(async move {
                    tokio::time::sleep_until(due.into()).await;
                    waker.wake();
                })
            });
            return;
        }
        let progress = &updates.status["progress"];
        if updates.installer.is_some() || (progress.is_object() && progress["done"] != true) {
            return;
        }
        self.fetch("app.checkUpdate", json!({}), "update");
        self.product.updates.auto_request = Some(self.product.next);
    }
    /// Notices the window coming to the front, when files may have changed in the meantime.
    pub(crate) fn window_focus(&mut self, ui: &mut Ui<'_>) {
        let focused = ui.window_focused();
        #[cfg(windows)]
        {
            let regained = focused && !self.product.focused;
            self.with_panel(|view| view.watch_workspace(ui, regained));
        }
        self.product.focused = focused;
    }
    pub(crate) fn native_has_work(&self) -> bool {
        let core = self
            .core
            .upgrade()
            .is_some_and(|core| core.has_active_work());
        #[cfg(windows)]
        let desktop_work = self.ssh.has_sessions() || self.has_external_window();
        #[cfg(not(windows))]
        let desktop_work = false;
        core || desktop_work || self.pending_delivery()
    }
    pub(crate) fn pending_delivery(&self) -> bool {
        !self.product.pending_sends.is_empty()
            || self
                .product
                .pending
                .values()
                .any(|pending| matches!(pending, Pending::Sent { .. } | Pending::EditQueue { .. }))
            || self.has_deferred_draft_rpcs()
    }
    #[cfg(windows)]
    pub(crate) fn prepare_native_update(&mut self) {
        if let Some(installer) = self.product.updates.installer.take() {
            self.begin_shutdown(crate::ExitAction::PrepareUpdate(installer));
        }
    }
    pub(super) fn cancel_confirmation(&mut self) {
        #[cfg(windows)]
        if self
            .product
            .dialogs
            .confirm
            .as_ref()
            .is_some_and(|(method, ..)| *method == "native-update")
            && let Some(installer) = self.product.updates.installer.take()
        {
            installer.cancel();
        }
        self.product.dialogs.confirm = None;
        self.product.dialogs.confirm_shown = None;
    }
    pub(crate) fn open_link(&mut self, link: &str) {
        let cwd = self
            .product
            .thread
            .as_ref()
            .and_then(|t| t.cwd.clone())
            .unwrap_or_else(|| self.product.cwd.clone());
        self.open_link_at(link, cwd);
    }
    pub(crate) fn open_link_at(&mut self, link: &str, cwd: String) {
        if let Ok(url) = reqwest::Url::parse(link)
            && matches!(url.scheme(), "http" | "https" | "mailto")
        {
            #[cfg(windows)]
            if let Err(error) = crate::shell::open_url(url.as_str()) {
                self.status = error;
            }
            return;
        }
        let Some((path, line)) = crate::document::local_file(link) else {
            return;
        };
        // An HTML page opens rendered, as a browser shows it. A line number asks for its source.
        #[cfg(windows)]
        if line.is_none()
            && self.open_page(&cwd, &path, link.split_once('#').map(|(_, anchor)| anchor))
        {
            return;
        }
        self.show_workspace_at("files", cwd);
        self.read_file(path);
        self.workspace.note_jump = line.map(|line| ("source".into(), line));
    }
    pub(crate) fn rpc(&mut self, method: &'static str, params: Value, pending: Pending) {
        self.queue_rpc(pending, |id| {
            crate::backend::Command::Rpc(id, method, params)
        });
    }

    pub(super) fn send_rpc(&mut self, pending: Pending) {
        let Pending::Sent { method, params, .. } = &pending else {
            unreachable!()
        };
        let method = *method;
        let params = params.clone();
        self.queue_rpc(pending, |id| {
            // A switch can carry the entire earlier conversation, even without an image.
            if method == "conversations.submit"
                || params["content"]
                    .as_array()
                    .is_some_and(|blocks| blocks.iter().any(|part| part["type"] == "image"))
            {
                crate::backend::Command::Submission(id, method, params)
            } else {
                crate::backend::Command::Rpc(id, method, (*params).clone())
            }
        });
    }

    pub(super) fn queue_rpc(
        &mut self,
        pending: Pending,
        command: impl FnOnce(u64) -> crate::backend::Command,
    ) {
        self.product.next += 1;
        let id = self.product.next;
        self.product.pending.insert(id, pending);
        self.dispatch_draft_rpc(id, command(id));
    }
    pub(crate) fn fetch(&mut self, method: &'static str, params: Value, key: &'static str) {
        if method == "app.checkUpdate" {
            self.product.updates.begin_check();
        }
        if key == "prefs" {
            self.product.pref_store.begin_read();
        }
        if key == "settings" {
            // A save can finish while another edit still has only its optimistic value.
            self.product.settings_changed = self.awaits(&[
                "settings-write",
                "settings-custom",
                "mcp-save",
                "mcp-keys-save",
            ]);
            if self.product.settings_changed {
                return;
            }
        }
        let revision = self.product.revisions.entry(key).or_default();
        *revision += 1;
        let revision = *revision;
        self.rpc(
            method,
            params,
            Pending::Data(key, self.generation, revision),
        );
    }
    /// A broadcast of the whole `key` state is at least as new as any read of it still in flight.
    pub(crate) fn supersede_fetch(&mut self, key: &'static str) {
        *self.product.revisions.entry(key).or_default() += 1;
    }
    /// Reads the settings again if any client changed them. While a change of this window is on its
    /// way that would undo it here, so the read waits for the answer.
    pub(crate) fn reread_settings(&mut self) {
        let product = &self.product;
        if product.settings_changed && product.connected {
            self.fetch("settings.get", json!({}), "settings");
        }
    }
    /// Whether the core still has to answer a request for one of these.
    pub(crate) fn awaits(&self, keys: &[&str]) -> bool {
        let mut pending = self.product.pending.values();
        pending.any(|pending| matches!(pending, Pending::Data(key, ..) if keys.contains(key)))
    }
    /// Reads again what a client that fell behind the event stream may have missed. Preferences
    /// are not reread, so unconfirmed local changes are not overwritten.
    pub(crate) fn resync_global_state(&mut self) {
        self.product.continuity.logical = Default::default();
        self.product.settings_changed = true;
        self.reread_settings();
        self.refresh_service_lists();
    }
    pub(crate) fn initialize(&mut self) {
        self.reset_mcp_transport();
        self.fetch("prefs.get", json!({}), "prefs");
        self.initialize_services();
    }

    pub(crate) fn initialize_services(&mut self) {
        self.fetch("settings.get", json!({}), "settings");
        self.refresh_service_lists();
        #[cfg(windows)]
        self.refresh_voice();
    }

    fn refresh_service_lists(&mut self) {
        self.fetch("agents.list", json!({}), "agents");
        self.fetch("projects.list", json!({}), "projects");
        self.refresh_active();
        self.fetch("remote.status", json!({}), "remote");
    }
}
