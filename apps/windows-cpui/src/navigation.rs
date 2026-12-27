use super::*;

impl Conversation {
    pub(super) fn refresh(&mut self) {
        self.sync_project_filter();
        // A read queued on a disconnected backend could run after the next hello, before prefs.
        let disconnected = self.backend.is_some() && !self.product.connected;
        if !self.product.ready || self.drafts_loading() || self.catalog_pending || disconnected {
            self.product.catalogue.again = true;
            return;
        }
        let state = &mut self.product.catalogue;
        let query = state.project_filter.clone().expect("just synchronized");
        if state.root_filter.as_ref() != Some(&query) {
            state.root_filter = Some(query.clone());
            state.depth = 0;
            self.product.sidebar.dirty |= state.cursor.take().is_some();
        }
        self.catalog_pending = true;
        state.refresh = Some(Default::default());
        state.again = false;
        state.started = state.clock;
        self.request(Command::Catalog(query));
        self.refresh_project_pages();
    }

    pub(crate) fn more_catalogue(&mut self) {
        if self.catalog_pending || !self.product.connected {
            return;
        }
        let state = &mut self.product.catalogue;
        // A deferred filter change can outlive the connection that supplied this cursor.
        if state.again {
            return self.refresh();
        }
        // A paired sidebar still shows the old cursor until the new core's prefs arrive.
        if state.loaded && state.root_filter.is_none() {
            return;
        }
        if let Some(cursor) = state.cursor.clone() {
            self.catalog_pending = true;
            state.started = state.clock;
            self.request(Command::More(serde_json::json!(catalogue::root_params(
                &self.product.prefs,
                Some(cursor)
            ))));
        }
    }

    pub(super) fn earlier(&mut self) {
        if !self.product.connected
            || self.opening
            || self.history.active(history_load::Lane::Main)
            || self.loading
            || !self.has_more
        {
            return;
        }
        // A failed reopen leaves the rows but invalidates their cursor. Only Retry asks again.
        if !self.snapshot_ready {
            if self.history.failed.is_some() {
                self.reopen();
            } else {
                self.history.failed = Some(assets::t("thread.notFound").to_owned());
            }
            return;
        }
        if let Some(before) = self.history_before {
            self.loading = true;
            self.history.failed = None;
            self.request(Command::Earlier(
                self.generation,
                self.selected.clone(),
                before,
                self.snapshot_seq,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_filter_change_restarts_paging_without_the_old_cursor() {
        let mut app = Conversation::default();
        let (backend, mut commands) = Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        app.product.ready = true;
        app.refresh();
        assert!(matches!(commands.try_recv(), Ok(Command::Catalog(_))));
        app.update_model(Update::More(vec![], Some("old".into()), true));
        app.update_model(Update::Disconnected("offline".into()));
        app.product.prefs = serde_json::json!({"filters":{"agentIds":["b","a","b"]}});
        app.refresh();
        assert!(!app.catalog_pending && commands.try_recv().is_err());

        app.product.connected = true;
        app.more_catalogue();
        let expected = serde_json::json!(catalogue::root_params(&app.product.prefs, None));
        assert!(matches!(commands.try_recv(), Ok(Command::Catalog(query)) if query == expected));
        assert!(app.product.catalogue.cursor.is_none());
    }

    #[test]
    fn a_new_core_waits_for_preferences_before_paging_the_visible_catalogue() {
        let mut app = Conversation::default();
        let (backend, mut commands) = Backend::recording();
        app.backend = Some(backend);
        let mut info = arco_proto::rpc::AppInfo {
            version: "1".into(),
            protocol_version: arco_proto::PROTOCOL_VERSION,
            platform: "windows".into(),
            hostname: "host".into(),
            home_dir: "C:/fixture".into(),
            data_dir: "C:/fixture/.arco".into(),
            remote_client: true,
            full_access: true,
            relay_actions_v1: true,
            content_connections: false,
        };
        app.product.host.app_info = Some(info.clone());
        app.product.connected = true;
        app.initial_preferences(serde_json::json!({"prefs":{}}));
        app.update_model(Update::More(vec![], Some("old".into()), true));
        app.update_model(Update::Disconnected("offline".into()));
        info.version = "2".into();
        app.update_model(Update::Connected(info));
        let mut prefs = None;
        while let Ok(command) = commands.try_recv() {
            if let Command::Rpc(id, "prefs.get", _) = command {
                prefs = Some(id);
            }
        }
        app.more_catalogue();
        assert!(!app.catalog_pending && commands.try_recv().is_err());

        let filters = serde_json::json!({"sidebarScope":"arco"});
        let expected = serde_json::json!(catalogue::root_params(&filters, None));
        app.receive_reply(prefs.unwrap(), serde_json::json!({"prefs":filters}));
        assert!(matches!(commands.try_recv(), Ok(Command::Catalog(query)) if query == expected));
        assert!(app.product.catalogue.cursor.is_none());
        app.update_model(Update::More(vec![], Some("new".into()), true));
        app.more_catalogue();
        assert!(matches!(commands.try_recv(), Ok(Command::More(q)) if q["cursor"] == "new"));
    }

    #[test]
    fn a_failed_reopen_requires_retry_before_paging_the_visible_rows() {
        let mut app = crate::render_tests::conversation_fixture();
        let (backend, mut commands) = Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        app.snapshot_ready = true;
        app.snapshot_seq = 42;
        app.has_more = true;
        app.history_before = Some(100);
        app.update_model(Update::Disconnected("offline".into()));
        app.earlier();
        assert!(!app.loading && commands.try_recv().is_err());

        app.product.connected = true;
        app.reopen();
        while commands.try_recv().is_ok() {}
        app.update_model(Update::ThreadFailed(
            app.generation,
            "busy".into(),
            "busy".into(),
        ));
        app.earlier();
        assert!(!app.loading && app.history.failed.is_some());
        assert!(commands.try_recv().is_err());

        // Only the retry button asks again after the failure.
        app.earlier();
        assert!(app.opening && app.history.failed.is_none());
        assert!(
            std::iter::from_fn(|| commands.try_recv().ok())
                .any(|cmd| matches!(cmd, Command::Open(..) | Command::Reopen(..)))
        );
    }
}
