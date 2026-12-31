#[cfg(not(windows))]
use super::assets;
use super::{Conversation, FindResults, Value, json};
impl Conversation {
    pub(super) fn reply_data(
        &mut self,
        key: &'static str,
        generation: u64,
        revision: u64,
        value: Value,
    ) {
        crate::startup_trace::step(format_args!("apply {key}"));
        if !matches!(key, "ignore" | "action" | "settings-write")
            && self.product.revisions.get(key) != Some(&revision)
        {
            return;
        }
        self.apply_data(key, generation, value)
    }

    fn apply_data(&mut self, key: &'static str, generation: u64, value: Value) {
        if matches!(key, "options" | "mentions" | "find" | "raw") && generation != self.generation {
            return;
        }
        match key {
            "prefs" => self.initial_preferences(value),
            "settings" => self.apply_settings(value),
            "mcp-save" => self.mcp_saved(value),
            "mcp-keys" | "mcp-restart" => self.mcp_keys(value, false),
            "mcp-keys-save" => self.mcp_keys(value, true),
            "settings-custom" => self.custom_agents_saved(value),
            "settings-write" => self.settings_written(),
            "agents" => self.apply_agents(value),
            "harnesses" | "harness-check" => {
                let list = serde_json::from_value(take_field(value, "harnesses"));
                let checked = key == "harness-check";
                self.product
                    .harnesses
                    .answered(list.unwrap_or_default(), checked);
            }
            "account-folders" => {
                self.product.accounts.folders =
                    serde_json::from_value(take_field(value, "folders")).unwrap_or_default();
            }
            "projects" => {
                self.replace_projects(
                    serde_json::from_value(take_field(value, "projects")).unwrap_or_default(),
                );
            }
            "children" => {
                if let Ok(threads) = serde_json::from_value(take_field(value, "threads")) {
                    self.upsert(threads);
                }
            }
            "options" => self.reply_options(value),
            "mentions" => {
                self.product.composer.mentions =
                    serde_json::from_value(take_field(value, "targets")).unwrap_or_default()
            }
            "search" => self.apply_search_results(value),
            "search-item" if generation == self.generation => self.search_item(value),
            "find" => {
                self.product.finder.results = FindResults::from_reply(&value);
                self.find_target();
            }
            "remote" => self.product.host.remote = value,
            #[cfg(windows)]
            "relayCheck" => self.relay_checked(value),
            #[cfg(windows)]
            "relayProfile" => self.profile_saved(value),
            #[cfg(windows)]
            "relayInvitation" => self.relay.invitation(value),
            #[cfg(windows)]
            "relayAnswer" => self.fetch("remote.status", json!({}), "remote"),
            #[cfg(windows)]
            "computerRevoke" => self.computer_revoked(),
            #[cfg(windows)]
            "computerFolders" => self.computer_folders(value),
            #[cfg(windows)]
            "computerProject" => self.computer_project_added(value),
            "autostart" => self.product.host.autostart = Some(value["enabled"].as_bool()),
            "pairing" => self.pairing_code(value),
            "update" => self.update_available(value),
            "voice" => self.voice_status(value),
            "voice-install" => self.voice_installed(value),
            "raw" => match serde_json::from_value::<arco_proto::rpc::ThreadRawResult>(value) {
                Ok(result) => self.product.tools.raw.receive(result),
                Err(error) => {
                    self.product.tools.raw.loading = false;
                    self.product.tools.raw.dirty = false;
                    self.status = error.to_string();
                }
            },
            "action" => {}
            "shutdown" => self.product.dialogs.confirm = Some(("quit", json!({}), String::new())),
            _ if key.starts_with("workspace:") => self.workspace_reply(key, generation, value),
            _ => {}
        }
    }

    pub(crate) fn initial_preferences(&mut self, value: Value) {
        self.receive_preferences(take_field(value, "prefs"));
        self.product
            .notices
            .rebuild(&self.catalog, &self.product.prefs);
        self.product.ready = true;
        self.product.sidebar.dirty = true;
        if !self.product.new_options.has_target() {
            self.product.cwd = self.product.prefs["lastProject"]
                .as_str()
                .unwrap_or("")
                .to_owned();
        }
        #[cfg(windows)]
        if self.generation == 0
            && let Some(target) = crate::remote_project::link::target()
        {
            self.new_thread(Some(target.path.clone()));
        }
        // Give the selected history page priority over catalogue, model
        // discovery and worktree reads. Late drafts use the frame fallback.
        if !self.drafts_loading() {
            self.restore_last_thread();
        }
        self.each_pane(Self::restore_new_target);
        self.restore_unread();
        self.refresh();
    }

    fn apply_settings(&mut self, value: Value) {
        self.product.settings_loaded = true;
        let changed = self
            .product
            .mcp
            .as_mut()
            .map(|center| center.reconcile(&value))
            .unwrap_or_default();
        if self.product.settings["agents"] != value["agents"] {
            self.invalidate_model_lists();
        }
        // The options of a new conversation show this choice as it was when they were loaded.
        let child_sessions = value["childSessions"].as_bool();
        let before = std::mem::replace(&mut self.product.child_sessions, child_sessions);
        if before.is_some() && before != child_sessions {
            self.each_pane(Self::reload_new_options);
        }
        self.product.settings = value;
        for agent in changed {
            self.invalidate_mcp_commands(&agent);
        }
        self.product.notices.configure(&self.product.settings);
        self.product.sidebar.dirty = true;
        self.each_pane(Self::restore_new_target);
    }

    fn settings_written(&mut self) {
        self.codex_manager.rescan();
        self.fetch("settings.get", json!({}), "settings");
        let page = self.product.settings_page.as_deref().unwrap_or_default();
        if page.starts_with("agents") || page.starts_with("harnesses") {
            self.fetch("agents.list", json!({}), "agents");
            self.fetch("harnesses.list", json!({}), "harnesses");
        }
        #[cfg(windows)]
        self.refresh_voice();
    }

    fn apply_agents(&mut self, value: Value) {
        self.product.preload = Default::default();
        let mut value = value;
        let sign_ins = serde_json::from_value(value["signIns"].take()).unwrap_or_default();
        self.product.accounts.replace_sign_ins(sign_ins);
        self.replace_agent_list(
            serde_json::from_value(take_field(value, "agents")).unwrap_or_default(),
        );
        self.product.sidebar.dirty = true;
        self.each_pane(Self::restore_new_target);
        self.each_pane(Self::invalidate_completions);
    }

    fn apply_search_results(&mut self, value: Value) {
        self.product.search.waiting = false;
        if let Ok(result) = serde_json::from_value(value) {
            self.product.search.receive(result);
        }
    }

    fn search_item(&mut self, value: Value) {
        if let Some((item, needle)) = self.search_jump.take()
            && let Some(ordinal) = value["matches"]
                .as_array()
                .and_then(|rows| rows.iter().find(|r| r["itemId"] == item))
                .and_then(|r| r["ordinal"].as_u64())
        {
            self.reveal_search_item(ordinal, &needle);
        }
    }

    fn pairing_code(&mut self, value: Value) {
        // The core does not announce a new code; later remote updates clear
        // this when the code is used, replaced or the address changes.
        if self.product.host.remote.is_object() {
            self.product.host.remote["pairingExpiresAt"] = value["expiresAt"].clone();
        }
        self.product.host.pairing = value;
    }

    fn update_available(&mut self, value: Value) {
        let changed = self.product.updates.status["latestVersion"] != value["latestVersion"];
        if changed || self.product.updates.status["notes"] != value["notes"] {
            // Dropping the receiver also discards a late result for the old release.
            self.product.updates.notes = Default::default();
        }
        let progress = self.product.updates.status["progress"].take();
        self.product.updates.finish_check(true);
        self.product.updates.status = value;
        if progress.is_object() && progress["done"] != true {
            self.product.updates.status["progress"] = progress;
        }
        // Windows keeps a version-specific reminder in the sidebar.
        #[cfg(not(windows))]
        if changed && self.product.updates.status["available"] == true && self.status.is_empty() {
            self.status = assets::t("update.availableToast").replace(
                "{version}",
                &format!(
                    "v{}",
                    self.product.updates.status["latestVersion"]
                        .as_str()
                        .unwrap_or("")
                ),
            );
        }
    }

    fn voice_status(&mut self, value: Value) {
        self.product.host.voice = value;
        #[cfg(windows)]
        if self.product.host.voice_again {
            self.refresh_voice();
        }
    }

    fn voice_installed(&mut self, value: Value) {
        let model = self.product.dialogs.fields.remove("voice:installModel");
        self.product.host.voice = value;
        if let Some(model) = model
            .filter(|id| self.product.host.voice["activeModelId"].as_str() != Some(id.as_str()))
        {
            let mut voice = self.product.settings["voice"].clone();
            if !voice.is_object() {
                voice = json!({});
            }
            voice["modelId"] = json!(model);
            self.setting("voice", voice);
        }
    }
}

/// The reply owns its JSON tree. Transfer large arrays directly to the decoder.
fn take_field(mut reply: Value, key: &str) -> Value {
    reply.get_mut(key).map(Value::take).unwrap_or_default()
}
