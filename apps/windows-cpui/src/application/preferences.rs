use super::{Conversation, OptionChange, Pending, Value, json};
use crate::application::SettingsRequest;

impl Conversation {
    pub(crate) fn restore_new_target(&mut self) {
        if !self.product.ready {
            return;
        }
        let available: Vec<_> = self.product.usable_agents().collect();
        let agent = available
            .iter()
            .find(|agent| agent.id == self.product.agent)
            .or_else(|| {
                available.iter().find(|agent| {
                    Some(agent.id.as_str()) == self.product.prefs["lastAgent"].as_str()
                })
            })
            .or_else(|| {
                available
                    .iter()
                    .find(|agent| agent.auth.state != arco_proto::AuthState::Required)
            })
            .or_else(|| available.first())
            .map(|agent| agent.id.clone())
            .unwrap_or_default();
        drop(available);
        self.product.agent = agent;
        let version = self
            .product
            .agents
            .iter()
            .find(|agent| agent.id == self.product.agent)
            .and_then(|agent| agent.version.as_deref());
        if self.selected.is_empty()
            && !self.product.agent.is_empty()
            && !self.product.new_options.target_matches(
                &self.product.agent,
                &self.product.cwd,
                version,
                self.product.prefs["bypassMemoryScope"] == "global",
            )
        {
            self.load_options(false);
        }
    }
    pub(crate) fn selecting_codex(&self) -> bool {
        self.product.pending.values().any(|pending| {
            matches!(
                pending,
                Pending::Settings(SettingsRequest::EnableCodex { generation, .. }) | Pending::Settings(SettingsRequest::SelectCodex { generation, .. })
                    if *generation == self.generation
            )
        })
    }
    pub(crate) fn new_agent_can_send(&self) -> bool {
        !self.selecting_codex()
            && self.product.usable_agents().any(|agent| {
                agent.id == self.product.agent
                    && agent.auth.state != arco_proto::AuthState::Required
            })
    }
    pub(super) fn new_permission_cwd(&self) -> String {
        if self.product.cwd.is_empty() {
            self.product
                .host
                .app_info
                .as_ref()
                .map(|info| format!("{}/scratch", info.data_dir))
                .unwrap_or_default()
        } else {
            self.product.cwd.clone()
        }
    }
    /// Shows the requested option value while the agent confirms it.
    pub(crate) fn change_option(&mut self, id: &str, value: &str) {
        if self.read_only_thread().is_some() {
            return;
        }
        let Some(index) = self.product.options.iter().position(|option| {
            option.id == id && option.choices.iter().any(|choice| choice.value == value)
        }) else {
            return;
        };
        if self.product.options[index].category == arco_proto::ConfigCategory::Model
            && self.product.options[index].current_value == value
            && !self.product.new_options.unavailable()
        {
            return;
        }
        let previous = std::mem::replace(
            &mut self.product.options[index].current_value,
            value.to_owned(),
        );
        let option = self.product.options[index].clone();
        let model = self
            .product
            .options
            .iter()
            .find(|option| option.category == arco_proto::ConfigCategory::Model)
            .map(|option| option.current_value.clone())
            .unwrap_or_default();
        if self.selected.is_empty() {
            self.apply_option_change(&option, value, id, &model);
        } else {
            let Some(thread) = self.product.thread.as_ref() else {
                return;
            };
            let (thread, agent, cwd) = (
                thread.id.clone(),
                thread.agent_id.clone(),
                thread.cwd.clone().unwrap_or_default(),
            );
            let revision = self.product.revisions.entry("options").or_default();
            *revision += 1;
            let revision = *revision;
            self.product
                .option_edits
                .insert((thread.clone(), id.into()), self.product.next + 1);
            self.rpc(
                "threads.setOption",
                json!({"threadId":thread,"optionId":id,"value":value}),
                Pending::Option(OptionChange {
                    thread,
                    agent,
                    cwd,
                    option,
                    value: value.into(),
                    previous,
                    model,
                    generation: self.generation,
                    revision,
                    snapshot_revision: self.product.options_snapshot_revision,
                }),
            );
        }
    }

    fn apply_option_change(
        &mut self,
        option: &arco_proto::ConfigOption,
        value: &str,
        id: &str,
        model: &str,
    ) {
        if option.category != arco_proto::ConfigCategory::Model {
            let memory = crate::options::remember(
                &self.product.prefs,
                &self.product.agent,
                &self.new_permission_cwd(),
                option,
                value,
                self.product.new_options.default_value(id),
                model,
            );
            self.pref("agentOptions", memory);
        }
        self.product
            .new_options
            .change(option, value, &self.product.options);
        if option.category == arco_proto::ConfigCategory::Model {
            self.load_options(false);
        }
    }
    pub(super) fn restore_option(&mut self, change: &OptionChange) {
        if self.product.options_snapshot_revision == change.snapshot_revision
            && let Some(option) = self.product.options.iter_mut().find(|option| {
                option.id == change.option.id && option.current_value == change.value
            })
        {
            option.current_value = change.previous.clone();
        }
    }
    pub(crate) fn pref(&mut self, key: &str, value: Value) {
        if key == "unreadCompleted" {
            self.set_unread_map(value);
            return;
        }
        let value = match (key, value.as_f64()) {
            ("chatFontSize", Some(size)) => json!((size.clamp(11., 24.) * 10.).round() / 10.),
            ("uiZoom", Some(zoom)) => json!((zoom.clamp(0.8, 1.5) * 100.).round() / 100.),
            _ => value,
        };
        let mut patch = serde_json::Map::from_iter([(key.to_owned(), value)]);
        if key == "chatWidth" && !self.product.prefs["chatColumnWidth"].is_null() {
            patch.insert("chatColumnWidth".into(), Value::Null);
        }
        if key == "fontScale" {
            patch.insert("chatFontSize".into(), Value::Null);
        }
        self.apply_pref_patch(patch);
        if key == "bypassMemoryScope" {
            self.product.new_options = Default::default();
            if self.selected.is_empty() {
                self.product.replace_options(Vec::new());
            }
            self.restore_new_target();
        }
    }
    pub(crate) fn apply_pref_patch(&mut self, patch: serde_json::Map<String, Value>) {
        for (key, value) in &patch {
            self.product.resize_prefs.remove(key);
            self.product.prefs[key] = value.clone();
            if !matches!(
                key.as_str(),
                "runningSendMode"
                    | "composerShowContext"
                    | "composerShowLimits"
                    | "usageDisplay"
                    | "bypassMemoryScope"
                    | "agentOptions"
            ) {
                self.product.sidebar.dirty = true;
            }
        }
        self.queue_prefs(patch);
        self.flush_prefs();
    }
    pub(crate) fn pane_pref(&mut self, key: &str, value: Value) {
        self.product.prefs[key] = value.clone();
        self.product.resize_prefs.insert(key.into(), value.clone());
        self.queue_prefs(serde_json::Map::from_iter([(key.into(), value)]));
    }
    pub(crate) fn setting(&mut self, key: &str, value: Value) {
        *self.product.revisions.entry("settings").or_default() += 1;
        self.product.settings[key] = value.clone();
        self.product.notices.configure(&self.product.settings);
        self.fetch(
            "settings.update",
            json!({"patch":{(key):value}}),
            "settings-write",
        );
    }
    pub(crate) fn action(&mut self, method: &'static str, params: Value) {
        if method == "agents.authenticate" {
            self.product.authentication.agent = params["agentId"].as_str().map(str::to_owned);
            self.product.authentication.request = Some(self.product.next + 1);
            self.product.authentication.result = None;
            self.product.authentication.shown = false;
        }
        self.rpc(
            method,
            params.clone(),
            Pending::Action {
                method,
                params,
                generation: self.generation,
            },
        );
    }
}
