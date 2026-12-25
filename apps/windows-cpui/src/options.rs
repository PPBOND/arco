use arco_proto::{ACCESS_OPTION, CHILD_SESSIONS_OPTION, ConfigCategory, ConfigOption};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};

fn project_key(cwd: &str) -> Option<String> {
    let key = cwd
        .strip_prefix(r"\\?\")
        .unwrap_or(cwd)
        .trim_end_matches(['\\', '/'])
        .to_lowercase();
    (!key.is_empty()).then_some(key)
}

pub fn saved(
    prefs: &Value,
    agent: &str,
    cwd: &str,
    options: &[ConfigOption],
) -> BTreeMap<String, String> {
    saved_for_model(prefs, agent, cwd, options, None)
}
fn saved_for_model(
    prefs: &Value,
    agent: &str,
    cwd: &str,
    options: &[ConfigOption],
    confirmed: Option<&str>,
) -> BTreeMap<String, String> {
    let memory = &prefs["agentOptions"][agent];
    let model = options
        .iter()
        .find(|option| option.category == ConfigCategory::Model);
    let saved_model = model.and_then(|option| {
        memory["model"]
            .as_str()
            .or_else(|| memory["options"][&option.id].as_str())
            .filter(|value| option.choices.iter().any(|choice| choice.value == *value))
    });
    let active_model = confirmed
        .or(saved_model)
        .or_else(|| model.map(|option| option.current_value.as_str()))
        .unwrap_or("");
    let project = project_key(cwd);
    let danger = if prefs["bypassMemoryScope"] == "global" {
        &memory["danger"]
    } else {
        project
            .as_ref()
            .map(|key| &memory["dangerByProject"][key])
            .unwrap_or(&Value::Null)
    };
    let mut out = BTreeMap::new();
    for option in options {
        // The settings say what holds for all conversations, and the core shows it as the current
        // value. A choice for one of them is never remembered for the next.
        if option.id == CHILD_SESSIONS_OPTION {
            continue;
        }
        let value = if option.category == ConfigCategory::Model {
            saved_model
        } else {
            (option.category == ConfigCategory::ThoughtLevel)
                .then(|| memory["byModel"][active_model][&option.id].as_str())
                .flatten()
                .or_else(|| danger[&option.id].as_str())
                .or_else(|| memory["options"][&option.id].as_str())
        };
        let Some(value) = value.filter(|value| !value.is_empty() && *value != option.current_value)
        else {
            continue;
        };
        let Some(choice) = option.choices.iter().find(|choice| choice.value == value) else {
            continue;
        };
        if choice.danger && danger[&option.id].as_str() != Some(value) {
            continue;
        }
        out.insert(option.id.clone(), value.into());
    }
    out
}

fn object(value: &mut Value) -> &mut Map<String, Value> {
    if !value.is_object() {
        *value = json!({});
    }
    value.as_object_mut().unwrap()
}
fn set(value: &mut Value, key: &str, next: Option<&str>) {
    let map = object(value);
    if let Some(next) = next {
        map.insert(key.into(), json!(next));
    } else {
        map.remove(key);
    }
}

pub fn remember(
    prefs: &Value,
    agent: &str,
    cwd: &str,
    option: &ConfigOption,
    value: &str,
    default: Option<&str>,
    active_model: &str,
) -> Value {
    let mut all = prefs["agentOptions"].clone();
    object(&mut all);
    if option.id == CHILD_SESSIONS_OPTION {
        return all;
    }
    let Some(selected) = option.choices.iter().find(|choice| choice.value == value) else {
        return all;
    };
    let memory = object(&mut all).entry(agent).or_insert_with(|| json!({}));
    object(memory);
    let is_default = option.category != ConfigCategory::Mode && Some(value) == default;
    let next = (!is_default).then_some(value);
    if option.category == ConfigCategory::Model {
        set(memory, "model", next);
    }

    if option.category == ConfigCategory::ThoughtLevel && !active_model.is_empty() {
        let models = object(memory).entry("byModel").or_insert_with(|| json!({}));
        let options = object(models)
            .entry(active_model)
            .or_insert_with(|| json!({}));
        set(options, &option.id, next);
        if options.as_object().is_some_and(Map::is_empty) {
            object(models).remove(active_model);
        }
    } else if selected.danger {
        let project = project_key(cwd);
        let generic = object(memory).entry("options").or_insert_with(|| json!({}));
        set(generic, &option.id, None);
        if prefs["bypassMemoryScope"] == "global" {
            let danger = object(memory).entry("danger").or_insert_with(|| json!({}));
            set(danger, &option.id, next);
        } else if let Some(project) = project {
            let projects = object(memory)
                .entry("dangerByProject")
                .or_insert_with(|| json!({}));
            let options = object(projects)
                .entry(project.clone())
                .or_insert_with(|| json!({}));
            set(options, &option.id, next);
            if options.as_object().is_some_and(Map::is_empty) {
                object(projects).remove(&project);
            }
        }
    } else {
        clear_danger(memory, cwd, &option.id);
        let generic = object(memory).entry("options").or_insert_with(|| json!({}));
        set(generic, &option.id, next);
    }
    all
}

fn clear_danger(memory: &mut Value, cwd: &str, id: &str) {
    let project = project_key(cwd);
    let danger = object(memory).entry("danger").or_insert_with(|| json!({}));
    set(danger, id, None);
    if let Some(project) = project
        && let Some(projects) = memory.get_mut("dangerByProject")
        && let Some(options) = projects.get_mut(&project)
    {
        set(options, id, None);
        if options.as_object().is_some_and(Map::is_empty) {
            object(projects).remove(&project);
        }
    }
}

#[derive(Default)]
enum Stage {
    #[default]
    Defaults,
    Model,
    LookupModel,
    Unavailable,
    Failed,
    DefaultAccepted,
    Ready,
}
/// Arco adds these options itself. An agent's own options keep the names the agent gives them.
pub(crate) fn localize(options: &mut [ConfigOption]) {
    use crate::assets::t;
    for option in options.iter_mut().filter(|o| o.id == ACCESS_OPTION) {
        option.name = t("access.title").into();
        for choice in &mut option.choices {
            let (name, hint) = match choice.value.as_str() {
                "ask" => ("access.ask", "access.askHint"),
                "accept-edits" => ("access.edits", "access.editsHint"),
                "never" => ("access.never", "access.neverHint"),
                _ => continue,
            };
            choice.name = t(name).into();
            choice.description = Some(t(hint).into());
        }
    }
    for option in options.iter_mut().filter(|o| o.id == CHILD_SESSIONS_OPTION) {
        option.name = t("option.childSessions").into();
        for choice in &mut option.choices {
            let enabled = choice.value == "enabled";
            choice.name = t(if enabled {
                "option.childSessionsOn"
            } else {
                "option.childSessionsOff"
            })
            .into();
            choice.description = enabled.then(|| t("option.childSessionsHint").into());
        }
    }
}

pub enum Accepted {
    Ready,
    LoadModel,
    ModelUnavailable,
}

#[derive(Default)]
pub struct Draft {
    pub(crate) load_model_settings: bool,
    pub(crate) child_model: Option<String>,
    pub(crate) parent_access: BTreeMap<String, String>,
    target: Option<(String, String, Option<String>, bool)>,
    defaults: BTreeMap<String, String>,
    pub selected: BTreeMap<String, String>,
    stage: Stage,
    error: Option<String>,
    models: std::collections::VecDeque<(std::time::Instant, arco_proto::rpc::AgentOptionsResult)>,
}
impl Draft {
    // Scoped to begin()'s agent, version, workspace and permission scope. Cache before
    // applying remembered choices so each model restores its own effort.
    pub fn cache_model(&mut self, result: &arco_proto::rpc::AgentOptionsResult) {
        if !self.loading() {
            return;
        }
        self.store_model(result);
    }
    pub(crate) fn store_model(&mut self, result: &arco_proto::rpc::AgentOptionsResult) {
        if result.needs_session {
            return;
        }
        let Some(model) = result
            .options
            .iter()
            .find(|o| o.category == ConfigCategory::Model)
        else {
            return;
        };
        if model.choices.len() > 256
            || !model.choices.iter().any(|c| c.value == model.current_value)
            || (self.loading_model() && self.selected.get(&model.id) != Some(&model.current_value))
        {
            return;
        }
        self.models.truncate(7);
        self.models
            .push_front((std::time::Instant::now(), result.clone()));
    }

    pub fn cached_model(&self) -> Option<arco_proto::rpc::AgentOptionsResult> {
        if !self.lookup_model() {
            return None;
        }
        self.models.iter().find_map(|(at, result)| {
            (at.elapsed().as_secs() < 60
                && result.options.iter().any(|o| {
                    o.category == ConfigCategory::Model
                        && self.selected.get(&o.id) == Some(&o.current_value)
                }))
            .then(|| result.clone())
        })
    }
    pub fn has_target(&self) -> bool {
        self.target.is_some()
    }
    pub fn target_matches(
        &self,
        agent: &str,
        cwd: &str,
        version: Option<&str>,
        global: bool,
    ) -> bool {
        self.target.as_ref().is_some_and(|(a, c, v, g)| {
            a == agent && c == cwd && v.as_deref() == version && *g == global
        })
    }
    pub fn begin(&mut self, agent: &str, cwd: &str, version: Option<&str>, global: bool) -> bool {
        let target = (
            agent.to_owned(),
            cwd.to_owned(),
            version.map(str::to_owned),
            global,
        );
        if self.target.as_ref() == Some(&target) {
            return false;
        }
        *self = Self {
            target: Some(target),
            ..Self::default()
        };
        true
    }
    pub fn loading(&self) -> bool {
        !matches!(self.stage, Stage::Ready | Stage::DefaultAccepted)
    }
    pub fn unavailable(&self) -> bool {
        matches!(self.stage, Stage::Unavailable)
    }
    pub fn fetching(&self) -> bool {
        matches!(
            self.stage,
            Stage::Defaults | Stage::Model | Stage::LookupModel
        )
    }
    pub fn failure(&self) -> Option<&str> {
        self.error
            .as_deref()
            .filter(|_| matches!(self.stage, Stage::Failed))
    }
    pub fn use_default(&mut self) {
        if matches!(self.stage, Stage::Unavailable | Stage::Failed) {
            if matches!(self.stage, Stage::Failed) {
                self.selected.clear();
                self.defaults.clear();
            }
            self.error = None;
            self.stage = Stage::DefaultAccepted;
        }
    }
    pub fn loading_model(&self) -> bool {
        matches!(self.stage, Stage::Model | Stage::LookupModel)
    }
    pub fn lookup_model(&self) -> bool {
        matches!(self.stage, Stage::LookupModel)
    }
    pub fn prepare(&mut self) {
        self.error = None;
        if std::mem::take(&mut self.load_model_settings) {
            self.stage = Stage::Model;
        }
        if !self.loading_model() {
            self.models.clear();
        }
        self.stage = if self.loading_model() {
            Stage::Model
        } else {
            Stage::Defaults
        };
    }
    pub fn failed(&mut self, options: &mut [ConfigOption]) {
        if self.loading_model() {
            for option in options {
                if matches!(
                    option.category,
                    ConfigCategory::Model | ConfigCategory::ThoughtLevel
                ) {
                    self.selected.remove(&option.id);
                    if let Some(default) = self.defaults.get(&option.id) {
                        option.current_value = default.clone();
                    }
                }
            }
            self.stage = Stage::Unavailable;
        } else {
            self.selected.clear();
            self.defaults.clear();
            self.stage = Stage::Failed;
        }
    }
    pub fn failed_with(&mut self, options: &mut [ConfigOption], error: String) {
        self.failed(options);
        if matches!(self.stage, Stage::Failed) {
            self.error = Some(error);
        }
    }
    pub fn default_value(&self, id: &str) -> Option<&str> {
        self.defaults.get(id).map(String::as_str)
    }
    pub fn model_request(&self, options: &[ConfigOption]) -> BTreeMap<String, String> {
        if !self.loading_model() {
            return self.selected.clone();
        }
        options
            .iter()
            .filter(|option| option.category == ConfigCategory::Model)
            .filter_map(|option| Some((option.id.clone(), self.selected.get(&option.id)?.clone())))
            .collect()
    }
    pub fn accept(
        &mut self,
        prefs: &Value,
        agent: &str,
        cwd: &str,
        options: &mut [ConfigOption],
        needs_session: bool,
    ) -> Accepted {
        self.error = None;
        let mut accepted = Accepted::Ready;
        let mut accepted_model = false;
        match self.stage {
            Stage::Defaults | Stage::Failed => {
                accepted = self.load_defaults(prefs, agent, cwd, options);
            }
            Stage::Model | Stage::LookupModel => {
                if self.confirm_model(prefs, agent, cwd, options, needs_session) {
                    accepted_model = true;
                } else {
                    accepted = Accepted::ModelUnavailable;
                }
            }
            Stage::Ready | Stage::Unavailable | Stage::DefaultAccepted => {}
        }
        self.apply_selected(options);
        if !self.loading_model()
            && !matches!(self.stage, Stage::DefaultAccepted)
            && !accepted_model
            && !matches!(accepted, Accepted::ModelUnavailable)
        {
            let model = options
                .iter()
                .find(|option| option.category == ConfigCategory::Model);
            let memory = &prefs["agentOptions"][agent];
            let requested = self
                .child_model
                .as_deref()
                .or_else(|| memory["model"].as_str())
                .or_else(|| {
                    memory["options"][model.map(|option| option.id.as_str()).unwrap_or("model")]
                        .as_str()
                })
                .filter(|value| !value.is_empty());
            if requested
                .is_some_and(|value| model.is_none_or(|option| option.current_value != value))
            {
                self.stage = Stage::Unavailable;
                accepted = Accepted::ModelUnavailable;
            } else if matches!(self.stage, Stage::Unavailable) {
                self.stage = Stage::Ready;
            }
        }
        accepted
    }

    fn load_defaults(
        &mut self,
        prefs: &Value,
        agent: &str,
        cwd: &str,
        options: &[ConfigOption],
    ) -> Accepted {
        self.defaults = options
            .iter()
            .map(|option| (option.id.clone(), option.current_value.clone()))
            .collect();
        self.selected.extend(saved(prefs, agent, cwd, options));
        for option in options {
            let Some(value) = self.parent_access.get(&option.id) else {
                continue;
            };
            // Never let an unrelated remembered bypass override a more restrictive parent.
            let remembered = self.selected.remove(&option.id);
            if arco_agent_api::is_access_option(option)
                && option.choices.iter().any(|choice| {
                    choice.value == *value && (!choice.danger || remembered.as_ref() == Some(value))
                })
            {
                self.selected.insert(option.id.clone(), value.clone());
            }
        }
        if let Some(value) = &self.child_model
            && let Some(model) = options.iter().find(|o| o.category == ConfigCategory::Model)
        {
            self.selected.remove(&model.id);
            if model.choices.iter().any(|c| c.value == *value && !c.danger) {
                self.selected.insert(model.id.clone(), value.clone());
            }
        }
        if options.iter().any(|option| {
            option.category == ConfigCategory::Model
                && self
                    .selected
                    .get(&option.id)
                    .is_some_and(|value| value != &option.current_value)
        }) {
            self.stage = if agent == "dario" {
                Stage::LookupModel
            } else {
                Stage::Model
            };
            Accepted::LoadModel
        } else {
            self.stage = Stage::Ready;
            Accepted::Ready
        }
    }

    fn confirm_model(
        &mut self,
        prefs: &Value,
        agent: &str,
        cwd: &str,
        options: &mut [ConfigOption],
        needs_session: bool,
    ) -> bool {
        let model = options
            .iter()
            .find(|option| option.category == ConfigCategory::Model);
        if needs_session
            || model
                .is_none_or(|option| self.selected.get(&option.id) != Some(&option.current_value))
        {
            self.failed(options);
            return false;
        }
        let confirmed = model.map(|option| option.current_value.as_str());
        let remembered = saved_for_model(prefs, agent, cwd, options, confirmed);
        for option in options
            .iter()
            .filter(|option| option.category != ConfigCategory::Model)
        {
            self.defaults
                .insert(option.id.clone(), option.current_value.clone());
            if option.category == ConfigCategory::ThoughtLevel {
                self.selected.remove(&option.id);
                if let Some(value) = remembered.get(&option.id) {
                    self.selected.insert(option.id.clone(), value.clone());
                }
            }
        }
        self.stage = Stage::Ready;
        true
    }

    fn apply_selected(&mut self, options: &mut [ConfigOption]) {
        if self.selected.is_empty() {
            return;
        }
        {
            let by_id: HashMap<_, _> = options
                .iter()
                .map(|option| (option.id.as_str(), option))
                .collect();
            self.selected.retain(|id, value| {
                by_id.get(id.as_str()).is_some_and(|option| {
                    option.choices.iter().any(|choice| &choice.value == value)
                })
            });
        }
        for option in options.iter_mut() {
            if let Some(value) = self.selected.get(&option.id) {
                option.current_value.clone_from(value);
            }
        }
    }
    pub fn change(&mut self, option: &ConfigOption, value: &str, options: &[ConfigOption]) {
        if !option.choices.iter().any(|choice| choice.value == value) {
            return;
        }
        if option.category == ConfigCategory::Model {
            self.load_model_settings = false;
            for thought in options
                .iter()
                .filter(|option| option.category == ConfigCategory::ThoughtLevel)
            {
                self.selected.remove(&thought.id);
            }
            self.stage = Stage::LookupModel;
        }
        self.selected.insert(option.id.clone(), value.into());
    }
    pub fn submitted(&self, options: &[ConfigOption]) -> BTreeMap<String, String> {
        if self.loading() {
            return BTreeMap::new();
        }
        options
            .iter()
            .filter_map(|option| {
                let value = self.selected.get(&option.id)?;
                (value == &option.current_value
                    && (self.defaults.get(&option.id) != Some(value)
                        || self.parent_access.contains_key(&option.id)))
                .then(|| (option.id.clone(), value.clone()))
            })
            .collect()
    }
}

#[path = "options/tests.rs"]
#[cfg(test)]
mod tests;
