use std::{collections::BTreeMap, path::Path};

use arco_agent_api::Result;
use arco_proto::{ConfigCategory, ConfigChoice, ConfigOption};
use serde_json::{Value, json};

use crate::{
    App, bad_request,
    mapping::{array, string},
    unavailable,
};

#[derive(Clone, Default)]
pub(crate) struct Catalog {
    models: Vec<Value>,
    modes: Vec<Value>,
    permissions: Vec<Value>,
    approvals: Option<Vec<Value>>,
    sandboxes: Option<Vec<Value>>,
    /// The model and the reasoning effort in Codex's configuration.
    configured: BTreeMap<String, String>,
    default_permissions: Option<String>,
    default_approval: Option<String>,
    default_sandbox: Option<String>,
    default_service_tier: Option<String>,
    /// Codex's own `fast_mode` feature switch; off hides the speed choice as Codex does.
    speed_disabled: bool,
}

/// The tier Codex documents as standard speed.
pub(crate) const STANDARD_TIER: &str = "default";

impl Catalog {
    pub(crate) async fn load(app: &App, cwd: Option<&Path>) -> Result<Self> {
        let params = cwd.map_or_else(|| json!({}), |cwd| json!({"cwd": cwd}));
        let permissions = pages(app, "permissionProfile/list", params.clone());
        let config = app.call("config/read", params);
        let (models, modes, permissions, config, requirements) = tokio::try_join!(
            async {
                let prepared = app.prepared_models.lock().await.take();
                if let Some((_, list)) = prepared.filter(|(at, _)| at.elapsed() < super::MODEL_TTL)
                {
                    return Ok(list);
                }
                pages(app, "model/list", json!({})).await
            },
            async { Ok(app.call("collaborationMode/list", json!({})).await.ok()) },
            async { Ok(permissions.await.unwrap_or_default()) },
            async { Ok(config.await.ok()) },
            async { Ok(app.requirements().await) },
        )?;
        let mut catalog = Self {
            permissions,
            ..Self::default()
        };
        catalog.replace_models(models, &app.manual_models);
        if let Some(response) = modes {
            catalog.modes = array(&response["data"]).to_vec();
        }
        if let Some(response) = config {
            let config = &response["config"];
            for (id, key) in [("model", "model"), ("effort", "model_reasoning_effort")] {
                let value = string(config, key).filter(|value| !value.is_empty());
                catalog
                    .configured
                    .extend(value.map(|value| (id.into(), value)));
            }
            catalog.add_configured();
            catalog.default_approval = choice_id(&config["approval_policy"]);
            catalog.default_sandbox = string(config, "sandbox_mode");
            catalog.default_service_tier = string(config, "service_tier");
            catalog.speed_disabled = config["features"]["fast_mode"] == false;
            catalog.default_permissions = string(config, "default_permissions").or_else(|| {
                profile_for_sandbox(catalog.default_sandbox.as_deref()?).map(str::to_owned)
            });
        }
        catalog.approvals = requirements["allowedApprovalPolicies"].as_array().cloned();
        catalog.sandboxes = requirements["allowedSandboxModes"].as_array().cloned();
        Ok(catalog)
    }

    pub(crate) fn replace_models(&mut self, models: Vec<Value>, manual: &[String]) {
        self.models = models;
        self.add_manual(manual);
        self.add_configured();
    }

    /// Codex runs the model of its configuration even when its catalogue does not list it.
    fn add_configured(&mut self) {
        if let Some(id) = self.configured.get("model")
            && !self.models.iter().any(|m| model_id(m) == Some(id.as_str()))
        {
            self.models.push(json!({"id":id,"model":id}));
        }
    }

    fn add_manual(&mut self, ids: &[String]) {
        for id in ids {
            if crate::valid_model_id(id)
                && !self.models.iter().any(|m| model_id(m) == Some(id.as_str()))
            {
                // Never fabricate reasoning levels, context limits or service tiers.
                self.models.push(
                    json!({"id":id,"model":id,"arcoManual":true,"displayName":format!("{id} · Manual"),
                    "description":"Added locally. Availability depends on the provider."}),
                );
            }
        }
    }

    fn model(&self, selected: &BTreeMap<String, String>) -> Option<&Value> {
        match selected.get("model") {
            Some(model) => self
                .models
                .iter()
                .find(|entry| model_id(entry) == Some(model)),
            None => self.models.iter().find(|entry| entry["isDefault"] == true),
        }
    }

    /// What a new conversation starts with. Where the user chose nothing, Codex takes its
    /// configuration before the default of the model. A loaded thread reports its own settings.
    pub(crate) fn starting(&self, selected: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut starting = selected.clone();
        // The model decides which efforts there are.
        for id in ["model", "effort"] {
            if let Some(value) = self.configured.get(id)
                && !starting.contains_key(id)
                && self.validate(id, value, &starting).is_ok()
            {
                starting.insert(id.into(), value.clone());
            }
        }
        starting
    }

    pub(crate) fn options(&self, selected: &BTreeMap<String, String>) -> Vec<ConfigOption> {
        let mut options = self
            .inference_options(selected)
            .into_iter()
            .chain(self.access_options(selected))
            .filter(|entry| !entry.choices.is_empty())
            .collect::<Vec<_>>();
        arco_agent_api::normalize_option_danger(&mut options);
        options
    }

    /// Keep the choices available without presenting configuration defaults as live grants.
    pub(crate) fn live_options(&self, selected: &BTreeMap<String, String>) -> Vec<ConfigOption> {
        let mut options = self.options(selected);
        for option in &mut options {
            let confirmed = match option.id.as_str() {
                "permissions" | "sandbox" => {
                    selected.contains_key("permissions") || selected.contains_key("sandbox")
                }
                "approvalPolicy" => selected.contains_key("approvalPolicy"),
                _ => true,
            };
            if !confirmed {
                option.current_value.clear();
            }
        }
        options
    }

    fn inference_options(&self, selected: &BTreeMap<String, String>) -> [ConfigOption; 3] {
        let model = self.model(selected);
        let models = self.models.iter().filter_map(Self::model_choice);
        let efforts = model
            .into_iter()
            .flat_map(|entry| array(&entry["supportedReasoningEfforts"]))
            .filter_map(|entry| {
                let id = entry["reasoningEffort"].as_str()?;
                Some(choice(id, id, string(entry, "description")))
            });
        let speeds = self.speeds(model);
        [
            option(
                "model",
                "Model",
                ConfigCategory::Model,
                selected,
                model.and_then(model_id),
                models,
            ),
            option(
                "effort",
                "Reasoning effort",
                ConfigCategory::ThoughtLevel,
                selected,
                model.and_then(|model| model["defaultReasoningEffort"].as_str()),
                efforts,
            ),
            option(
                "serviceTier",
                "Speed",
                ConfigCategory::Other,
                selected,
                self.default_service_tier
                    .as_deref()
                    .or_else(|| model.and_then(|model| model["defaultServiceTier"].as_str()))
                    .or(Some(STANDARD_TIER)),
                speeds.into_iter(),
            ),
        ]
    }
    fn model_choice(model: &Value) -> Option<ConfigChoice> {
        let id = model_id(model)?;
        let mut option = choice(
            id,
            model["displayName"].as_str().unwrap_or(id),
            string(model, "description"),
        );
        if model["arcoManual"] == true {
            option.group = Some("Manual".into());
        }
        Some(option)
    }
    fn permission_choices(&self) -> Vec<ConfigChoice> {
        self.permissions
            .iter()
            .filter(|profile| profile["allowed"] != false)
            .filter_map(|profile| {
                let id = profile["id"].as_str()?;
                let name = match id {
                    ":read-only" => "Read only",
                    ":workspace" => "Workspace",
                    ":danger-full-access" => "Full access",
                    other => profile["name"].as_str().unwrap_or(other),
                };
                let description = string(profile, "description")
                    .or_else(|| sandbox_description(id.trim_start_matches(':')).map(str::to_owned));
                Some(choice(id, name, description))
            })
            .collect()
    }
    fn approval_choices(&self) -> impl Iterator<Item = ConfigChoice> {
        let approvals: Vec<_> = match &self.approvals {
            Some(allowed) => allowed.iter().filter_map(choice_id).collect(),
            None => ["on-request", "never"]
                .into_iter()
                .chain(
                    self.default_approval
                        .as_deref()
                        .filter(|value| !matches!(*value, "on-request" | "never")),
                )
                .map(str::to_owned)
                .collect(),
        };
        approvals.into_iter().map(|id| match id.as_str() {
            "on-request" => choice(
                &id,
                "On request",
                Some("Ask for approval when needed".into()),
            ),
            "never" => choice(
                &id,
                "Never ask",
                Some("Run commands and edits without approval prompts".into()),
            ),
            value if value.starts_with('{') => choice(&id, "Granular", None),
            value => choice(&id, value, None),
        })
    }
    fn access_options(&self, selected: &BTreeMap<String, String>) -> [ConfigOption; 4] {
        let modes = self.modes.iter().filter_map(|entry| {
            let id = entry["mode"].as_str()?;
            Some(choice(id, entry["name"].as_str().unwrap_or(id), None))
        });
        let permissions = self.permission_choices();
        // Live settings can use the legacy sandbox spelling even with a profile catalogue.
        let profile = match selected.get("sandbox") {
            Some(value) => profile_for_sandbox(value),
            None => self.default_permissions.as_deref(),
        };
        let sandbox = match selected.get("permissions").map(String::as_str) {
            Some(":read-only") => Some("read-only"),
            Some(":workspace") => Some("workspace-write"),
            Some(":danger-full-access") => Some("danger-full-access"),
            Some(_) => None,
            None => self.default_sandbox.as_deref(),
        };
        let approvals = self.approval_choices();
        let sandboxes = permissions
            .is_empty()
            .then(|| self.sandbox_modes())
            .into_iter()
            .flatten()
            .map(Self::sandbox_choice);
        [
            option(
                "mode",
                "Collaboration mode",
                ConfigCategory::Mode,
                selected,
                self.modes
                    .iter()
                    .find(|mode| mode["mode"] == "default")
                    .and_then(|mode| mode["mode"].as_str()),
                modes,
            ),
            option(
                "permissions",
                "Sandbox profile",
                ConfigCategory::Mode,
                selected,
                profile,
                permissions.into_iter(),
            ),
            option(
                "approvalPolicy",
                "Approval policy",
                ConfigCategory::Mode,
                selected,
                self.default_approval.as_deref(),
                approvals,
            ),
            option(
                "sandbox",
                "Sandbox",
                ConfigCategory::Mode,
                selected,
                sandbox,
                sandboxes,
            ),
        ]
    }
    fn sandbox_choice(id: &str) -> ConfigChoice {
        let name = match id {
            "read-only" => "Read only",
            "workspace-write" => "Workspace",
            "danger-full-access" => "Full access",
            value => value,
        };
        choice(id, name, sandbox_description(id).map(str::to_owned))
    }

    /// Standard speed plus the service tiers the model offers, named as Codex names them. Empty when
    /// the model offers none.
    fn speeds(&self, model: Option<&Value>) -> Vec<ConfigChoice> {
        let Some(model) = model.filter(|_| !self.speed_disabled) else {
            return Vec::new();
        };
        let mut tiers: Vec<_> = array(&model["serviceTiers"])
            .iter()
            .filter_map(|tier| {
                let id = tier["id"].as_str()?;
                Some(choice(
                    id,
                    tier["name"].as_str().unwrap_or(id),
                    string(tier, "description"),
                ))
            })
            .collect();
        if tiers.is_empty() && model.get("serviceTiers").is_none() {
            tiers = array(&model["additionalSpeedTiers"])
                .iter()
                .filter_map(Value::as_str)
                .map(|id| choice(id, id, None))
                .collect();
        }
        tiers.retain(|tier| tier.value != STANDARD_TIER);
        if tiers.is_empty() {
            return tiers;
        }
        std::iter::once(choice(STANDARD_TIER, "Standard", None))
            .chain(tiers)
            .collect()
    }

    fn sandbox_modes(&self) -> Vec<&str> {
        match &self.sandboxes {
            Some(allowed) => allowed.iter().filter_map(Value::as_str).collect(),
            None => vec!["read-only", "workspace-write", "danger-full-access"],
        }
    }

    pub(crate) fn validate(
        &self,
        id: &str,
        value: &str,
        selected: &BTreeMap<String, String>,
    ) -> Result<()> {
        let advertised = self
            .options(selected)
            .iter()
            .find(|option| option.id == id)
            .map(|option| option.choices.iter().any(|choice| choice.value == value));
        let permitted =
            advertised.unwrap_or_else(|| match id {
                "sandbox" => self.sandbox_modes().contains(&value),
                _ => false,
            }) || (id == "approvalPolicy" && self.approvals.is_none() && value == "untrusted");
        if permitted {
            Ok(())
        } else {
            Err(bad_request(format!(
                "Unsupported Codex option {id}={value}"
            )))
        }
    }

    pub(crate) fn start_params(
        &self,
        cwd: &Path,
        selected: &BTreeMap<String, String>,
    ) -> Result<(Value, Value)> {
        if selected.contains_key("permissions") && selected.contains_key("sandbox") {
            return Err(bad_request(
                "Codex permissions and sandbox cannot be selected together",
            ));
        }
        let starting = self.starting(selected);
        let mut thread = json!({ "cwd": cwd });
        let mut turn = json!({});
        for (id, value) in selected {
            if id == arco_proto::CHILD_SESSIONS_OPTION {
                if arco_agent_api::children::allowed(selected)? {
                    thread["dynamicTools"] = crate::session::child_tools();
                }
                continue;
            }
            self.validate(id, value, &starting)?;
            match id.as_str() {
                "mode" => {}
                "effort" => turn["effort"] = json!(value),
                "approvalPolicy" => thread[id] = approval_value(value),
                _ => thread[id] = json!(value),
            }
        }
        Ok((thread, turn))
    }

    pub(crate) fn collaboration(
        &self,
        mode: &str,
        selected: &BTreeMap<String, String>,
    ) -> Result<Value> {
        self.validate("mode", mode, selected)?;
        let model = selected
            .get("model")
            .map(String::as_str)
            .or_else(|| self.model(selected).and_then(model_id))
            .ok_or_else(|| bad_request("Codex collaboration mode requires a model"))?;
        let mut settings = json!({"model": model});
        if let Some(effort) = selected.get("effort") {
            settings["reasoning_effort"] = json!(effort);
        }
        Ok(json!({"mode": mode, "settings": settings}))
    }
}

pub(crate) fn profile_for_sandbox(mode: &str) -> Option<&'static str> {
    match mode {
        "read-only" => Some(":read-only"),
        "workspace-write" => Some(":workspace"),
        "danger-full-access" => Some(":danger-full-access"),
        _ => None,
    }
}

/// What a built-in sandbox, or the permission profile named after it, lets Codex do.
fn sandbox_description(id: &str) -> Option<&'static str> {
    match id {
        "read-only" => Some("Read files; ask before changing anything"),
        "workspace" | "workspace-write" => Some("Edit inside the project; ask to go beyond it"),
        "danger-full-access" => Some("No sandbox restrictions"),
        _ => None,
    }
}

fn model_id(model: &Value) -> Option<&str> {
    model["model"].as_str().or_else(|| model["id"].as_str())
}

fn choice(value: &str, name: &str, description: Option<String>) -> ConfigChoice {
    ConfigChoice {
        value: value.to_owned(),
        name: name.to_owned(),
        description,
        group: None,
        danger: false,
    }
}

fn option(
    id: &str,
    name: &str,
    category: ConfigCategory,
    selected: &BTreeMap<String, String>,
    default: Option<&str>,
    choices: impl Iterator<Item = ConfigChoice>,
) -> ConfigOption {
    ConfigOption {
        id: id.into(),
        name: name.into(),
        description: None,
        category,
        current_value: selected
            .get(id)
            .cloned()
            .or_else(|| default.map(str::to_owned))
            .unwrap_or_default(),
        choices: choices.collect(),
    }
}

pub(crate) fn choice_id(value: &Value) -> Option<String> {
    if let Some(value) = value.as_str() {
        Some(value.to_owned())
    } else if value.is_object() {
        Some(value.to_string())
    } else {
        None
    }
}

pub(crate) fn approval_value(value: &str) -> Value {
    if value.starts_with('{') {
        serde_json::from_str(value).unwrap_or_else(|_| json!(value))
    } else {
        json!(value)
    }
}

pub(crate) async fn pages(app: &App, method: &str, mut params: Value) -> Result<Vec<Value>> {
    let mut entries = Vec::new();
    loop {
        let mut page = app.call(method, params.clone()).await?;
        if let Some(items) = page["data"].as_array_mut() {
            entries.append(items);
        }
        let Some(cursor) = string(&page, "nextCursor") else {
            return Ok(entries);
        };
        if params["cursor"] == cursor {
            return Err(unavailable(format!("Codex {method} repeated its cursor")));
        }
        params["cursor"] = json!(cursor);
    }
}

#[path = "catalog/tests.rs"]
#[cfg(test)]
mod tests;
