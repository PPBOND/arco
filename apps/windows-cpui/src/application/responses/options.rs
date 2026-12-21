use super::{AgentInfo, Conversation, OptionChange, Pending, Value, assets, json};
use crate::application::SettingsRequest;
impl Conversation {
    pub(super) fn reply_switch_targets(&mut self, request: u64, value: Value) {
        let state = &mut self.product.continuity.switch_menu;
        if state.request == request
            && state.owner == self.selected
            && state.generation == self.generation
        {
            state.loading = false;
            match serde_json::from_value(value) {
                Ok(models) => state.targets = models,
                Err(e) => state.error = e.to_string(),
            }
        }
    }

    pub(super) fn reply_prepare_switch(&mut self, request: u64) {
        let state = &mut self.product.continuity.switch_menu;
        if state.request == request
            && state.owner == self.selected
            && state.generation == self.generation
        {
            self.request_switch_targets(None);
        }
    }

    pub(super) fn reply_slash_catalog(&mut self, epoch: u64, mut value: Value) {
        let state = &mut self.product.completions;
        if state.epoch == epoch {
            state.fetching_commands = false;
            if value["targets"].is_array() && state.accepts_cached_targets() {
                state.targets = serde_json::from_value(value["targets"].take()).unwrap_or_default();
                state.targets_loaded = true;
            }
            state.commands =
                Some(serde_json::from_value(value["commands"].take()).unwrap_or_default());
            state.dirty = true;
        }
    }

    pub(super) fn reply_enable_profile(&mut self, profile: String, generation: u64) {
        self.fetch("settings.get", json!({}), "settings");
        self.rpc(
            "agents.list",
            json!({}),
            Pending::Settings(SettingsRequest::SelectCodex {
                profile,
                generation,
            }),
        );
    }

    pub(super) fn reply_select_profile(&mut self, profile: String, generation: u64, value: Value) {
        if generation != self.generation || !self.selected.is_empty() {
            return;
        }
        let info = serde_json::from_value::<Vec<AgentInfo>>(value["agents"].clone())
            .ok()
            .and_then(|agents| agents.into_iter().find(|a| a.id == profile));
        let Some(info) = info else {
            self.report(format!("Codex · {}", assets::t("composer.unavailable")));
            return;
        };
        if let Some(entry) = self.product.agents.iter_mut().find(|a| a.id == profile) {
            *entry = info;
        } else {
            self.product.agents.push(info);
        }
        self.product.sidebar.dirty = true;
        if self
            .product
            .usable_agents()
            .any(|agent| agent.id == profile)
        {
            self.select_new_agent(profile);
        } else {
            let error = self
                .product
                .agents
                .iter()
                .find(|a| a.id == profile)
                .and_then(|a| a.error.clone())
                .unwrap_or_else(|| format!("Codex · {}", assets::t("composer.unavailable")));
            self.report(error);
        }
    }

    pub(super) fn reply_confirm_option(&mut self, change: OptionChange, id: u64, value: Value) {
        let key = (change.thread.clone(), change.option.id.clone());
        if self.product.option_edits.get(&key) != Some(&id) {
            return;
        }
        self.product.option_edits.remove(&key);
        let current = change.generation == self.generation && change.thread == self.selected;
        let result = match serde_json::from_value::<arco_proto::rpc::OptionsResult>(value) {
            Ok(result) => result,
            Err(error) => {
                if current {
                    self.restore_option(&change);
                    self.status = error.to_string();
                }
                return;
            }
        };
        let applied = result
            .options
            .iter()
            .any(|option| option.id == change.option.id && option.current_value == change.value);
        if current && self.product.revisions.get("options") == Some(&change.revision) {
            self.replace_session_options(result.options);
        } else if current && !applied {
            self.restore_option(&change);
        }
        if applied && change.option.category != arco_proto::ConfigCategory::Mode {
            let model = if change.option.category == arco_proto::ConfigCategory::Model {
                change.value.as_str()
            } else {
                change.model.as_str()
            };
            let memory = crate::options::remember(
                &self.product.prefs,
                &change.agent,
                &change.cwd,
                &change.option,
                &change.value,
                None,
                model,
            );
            self.pref("agentOptions", memory);
        } else if !applied && current {
            self.status = assets::text(&self.product.prefs, "composer.modelUnavailable");
        }
    }

    pub(super) fn reply_options(&mut self, value: Value) {
        let result = match serde_json::from_value::<arco_proto::rpc::AgentOptionsResult>(value) {
            Ok(result) => result,
            Err(error) => {
                self.product
                    .new_options
                    .failed_with(&mut self.product.options, error.to_string());
                self.status = error.to_string();
                return;
            }
        };
        if self.selected.is_empty() {
            self.product.new_options.cache_model(&result);
        }
        self.install_options(result);
    }

    pub(crate) fn install_options(&mut self, mut result: arco_proto::rpc::AgentOptionsResult) {
        let was_model = self.product.new_options.loading_model() && self.selected.is_empty();
        if was_model && result.needs_session && self.product.new_options.lookup_model() {
            self.load_options(true);
            return;
        }
        let unconfirmed = was_model
            && (result.needs_session
                || !result
                    .options
                    .iter()
                    .any(|option| option.category == arco_proto::ConfigCategory::Model));
        if !self.selected.is_empty() {
            if result.options.is_empty() && !self.product.options.is_empty() {
                return;
            }
            if let Some(saved) = self.product.thread.as_ref().and_then(|t| t.model.as_ref())
                && let Some(model) = result.options.iter_mut().find(|option| {
                    option.category == arco_proto::ConfigCategory::Model
                        && option.choices.iter().any(|choice| &choice.value == saved)
                })
            {
                model.current_value.clone_from(saved);
            }
        }
        if !unconfirmed {
            self.replace_session_options(result.options);
        }
        self.product.commands = result.commands;
        self.invalidate_completions();
        if self.selected.is_empty() {
            self.accept_options(was_model, result.needs_session || unconfirmed);
        }
    }
    fn accept_options(&mut self, was_model: bool, needs_session: bool) {
        let permission_cwd = self.new_permission_cwd();
        let accepted = self.product.new_options.accept(
            &self.product.prefs,
            &self.product.agent,
            &permission_cwd,
            &mut self.product.options,
            needs_session,
        );
        match accepted {
            crate::options::Accepted::LoadModel => self.load_options(false),
            crate::options::Accepted::ModelUnavailable => {
                self.status = assets::text(&self.product.prefs, "composer.modelUnavailable")
            }
            crate::options::Accepted::Ready => {
                if was_model
                    && let Some(option) = self
                        .product
                        .options
                        .iter()
                        .find(|option| {
                            option.category == arco_proto::ConfigCategory::Model
                                && self.product.new_options.selected.contains_key(&option.id)
                        })
                        .cloned()
                {
                    if self.product.new_parent().is_some() {
                        let key = self.product.new_draft_key.clone();
                        self.product.new_options.child_model = Some(option.current_value.clone());
                        self.product.composer.drafts.child_models.insert(
                            key.clone(),
                            (self.product.agent.clone(), Some(option.current_value)),
                        );
                        self.mark_draft(&key);
                        return;
                    }
                    let memory = crate::options::remember(
                        &self.product.prefs,
                        &self.product.agent,
                        &permission_cwd,
                        &option,
                        &option.current_value,
                        self.product.new_options.default_value(&option.id),
                        &option.current_value,
                    );
                    self.pref("agentOptions", memory);
                }
            }
        }
    }
}
