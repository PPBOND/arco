use super::{Conversation, Pending, Ui, Value, json};

impl Conversation {
    #[cfg(windows)]
    pub(crate) fn startup_updates(&mut self, waker: cpui::Waker) {
        if !self.product.ready
            || !self.product.connected
            || self.product.updates.checked
            || self.product.host.app_info.is_none()
            || self.core.upgrade().is_none()
        {
            return;
        }
        let Some(runtime) = self.core_runtime.as_ref() else {
            return;
        };
        let now = std::time::Instant::now();
        let due = *self.product.updates.due.get_or_insert_with(|| {
            let delay = std::time::Duration::from_millis(4500);
            runtime.spawn(async move {
                tokio::time::sleep(delay).await;
                waker.wake();
            });
            now + delay
        });
        if now >= due {
            self.fetch("app.checkUpdate", json!({}), "update");
            self.product.updates.auto_request = Some(self.product.next);
        }
    }
    pub(crate) fn finish_auth_if_ready(&mut self) {
        if self.product.authentication.result.is_some()
            && self
                .product
                .authentication
                .agent
                .as_ref()
                .is_some_and(|id| {
                    self.product.agents.iter().any(|agent| {
                        &agent.id == id && agent.auth.state == arco_proto::AuthState::Ok
                    })
                })
        {
            self.product.authentication.result = None;
            self.product.authentication.agent = None;
            self.product.authentication.request = None;
            self.product.authentication.shown = false;
        }
    }
    pub(crate) fn auth_focus(&mut self, ui: &mut Ui<'_>) {
        let focused = ui.window_focused();
        #[cfg(windows)]
        self.watch_workspace(ui, focused && !self.product.authentication.focused);
        if focused
            && !self.product.authentication.focused
            && self.product.authentication.result.is_some()
            && self.product.connected
            && !self
                .product
                .pending
                .values()
                .any(|pending| matches!(pending, Pending::Data("agents", _, _)))
        {
            self.fetch("agents.refresh", json!({}), "agents");
        }
        self.product.authentication.focused = focused;
    }
    pub(crate) fn native_has_work(&self) -> bool {
        let core = self
            .core
            .upgrade()
            .is_some_and(|core| core.has_active_work());
        #[cfg(windows)]
        let terminals = self.ssh.has_sessions();
        #[cfg(not(windows))]
        let terminals = false;
        core || terminals || self.pending_delivery()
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
        self.product.next += 1;
        let id = self.product.next;
        self.product.pending.insert(id, pending);
        self.dispatch_draft_rpc(id, method, params);
    }
    pub(crate) fn fetch(&mut self, method: &'static str, params: Value, key: &'static str) {
        if method == "app.checkUpdate" {
            self.product.updates.checked = true;
        }
        if key == "prefs" {
            self.product.pref_store.begin_read();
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
    /// Reads again what a client that fell behind the event stream may have missed. Preferences
    /// and settings are not reread, so unconfirmed local changes are not overwritten.
    pub(crate) fn resync_global_state(&mut self) {
        self.product.continuity.logical = Default::default();
        self.fetch("agents.list", json!({}), "agents");
        self.fetch("projects.list", json!({}), "projects");
        self.fetch("remote.status", json!({}), "remote");
    }
    pub(crate) fn initialize(&mut self) {
        self.reset_mcp_transport();
        self.fetch("prefs.get", json!({}), "prefs");
        self.initialize_services();
    }

    pub(crate) fn initialize_services(&mut self) {
        self.fetch("settings.get", json!({}), "settings");
        self.fetch("agents.list", json!({}), "agents");
        self.fetch("projects.list", json!({}), "projects");
        self.refresh_active();
        self.fetch("remote.status", json!({}), "remote");
        #[cfg(windows)]
        self.refresh_voice();
    }
}
