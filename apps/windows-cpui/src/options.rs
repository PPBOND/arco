use arco_proto::{ConfigCategory, ConfigOption};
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
    if !option.choices.iter().any(|choice| choice.value == value) {
        return all;
    }
    let memory = object(&mut all).entry(agent).or_insert_with(|| json!({}));
    object(memory);
    let is_default = option.category != ConfigCategory::Mode && Some(value) == default;
    let next = (!is_default).then_some(value);
    if option.category == ConfigCategory::Model {
        set(memory, "model", next);
    }
    let project = project_key(cwd);
    if option.category == ConfigCategory::ThoughtLevel && !active_model.is_empty() {
        let models = object(memory).entry("byModel").or_insert_with(|| json!({}));
        let options = object(models)
            .entry(active_model)
            .or_insert_with(|| json!({}));
        set(options, &option.id, next);
        if options.as_object().is_some_and(Map::is_empty) {
            object(models).remove(active_model);
        }
    } else if option
        .choices
        .iter()
        .any(|choice| choice.value == value && choice.danger)
    {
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
        let danger = object(memory).entry("danger").or_insert_with(|| json!({}));
        set(danger, &option.id, None);
        if let Some(project) = project
            && let Some(projects) = memory.get_mut("dangerByProject")
        {
            if let Some(options) = projects.get_mut(&project) {
                set(options, &option.id, None);
                if options.as_object().is_some_and(Map::is_empty) {
                    object(projects).remove(&project);
                }
            }
        }
        let generic = object(memory).entry("options").or_insert_with(|| json!({}));
        set(generic, &option.id, next);
    }
    all
}

#[derive(Default)]
enum Stage {
    #[default]
    Defaults,
    Model,
    Unavailable,
    Failed,
    DefaultAccepted,
    Ready,
}
pub enum Accepted {
    Ready,
    LoadModel,
    ModelUnavailable,
}

#[derive(Default)]
pub struct Draft {
    target: Option<(String, String, Option<String>, bool)>,
    defaults: BTreeMap<String, String>,
    pub selected: BTreeMap<String, String>,
    stage: Stage,
    error: Option<String>,
}
impl Draft {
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
        matches!(self.stage, Stage::Defaults | Stage::Model)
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
        matches!(self.stage, Stage::Model)
    }
    pub fn prepare(&mut self) {
        self.error = None;
        if !self.loading_model() {
            self.stage = Stage::Defaults;
        }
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
                self.defaults = options
                    .iter()
                    .map(|option| (option.id.clone(), option.current_value.clone()))
                    .collect();
                self.selected.extend(saved(prefs, agent, cwd, options));
                if options.iter().any(|option| {
                    option.category == ConfigCategory::Model
                        && self
                            .selected
                            .get(&option.id)
                            .is_some_and(|value| value != &option.current_value)
                }) {
                    self.stage = Stage::Model;
                    accepted = Accepted::LoadModel;
                } else {
                    self.stage = Stage::Ready;
                }
            }
            Stage::Model => {
                let rejected = needs_session
                    || options
                        .iter()
                        .find(|option| option.category == ConfigCategory::Model)
                        .is_none_or(|option| {
                            self.selected.get(&option.id) != Some(&option.current_value)
                        });
                if rejected {
                    self.failed(options);
                    accepted = Accepted::ModelUnavailable;
                } else {
                    accepted_model = true;
                    let confirmed = options
                        .iter()
                        .find(|option| option.category == ConfigCategory::Model)
                        .map(|option| option.current_value.as_str());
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
                }
                if !rejected {
                    self.stage = Stage::Ready;
                }
            }
            Stage::Ready | Stage::Unavailable | Stage::DefaultAccepted => {}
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
                option.current_value = value.clone();
            }
        }
        if !self.loading_model()
            && !matches!(self.stage, Stage::DefaultAccepted)
            && !accepted_model
            && !matches!(accepted, Accepted::ModelUnavailable)
        {
            let model = options
                .iter()
                .find(|option| option.category == ConfigCategory::Model);
            let memory = &prefs["agentOptions"][agent];
            let requested = memory["model"]
                .as_str()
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
    pub fn change(&mut self, option: &ConfigOption, value: &str, options: &[ConfigOption]) {
        if !option.choices.iter().any(|choice| choice.value == value) {
            return;
        }
        if option.category == ConfigCategory::Model {
            for thought in options
                .iter()
                .filter(|option| option.category == ConfigCategory::ThoughtLevel)
            {
                self.selected.remove(&thought.id);
            }
            self.stage = Stage::Model;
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
                (value == &option.current_value && self.defaults.get(&option.id) != Some(value))
                    .then(|| (option.id.clone(), value.clone()))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arco_proto::ConfigChoice;
    fn option(id: &str, category: ConfigCategory, current: &str, choices: &[&str]) -> ConfigOption {
        ConfigOption {
            id: id.into(),
            name: id.into(),
            description: None,
            category,
            current_value: current.into(),
            choices: choices
                .iter()
                .map(|value| ConfigChoice {
                    value: (*value).into(),
                    name: (*value).into(),
                    description: None,
                    group: None,
                    danger: *value == "bypass",
                })
                .collect(),
        }
    }
    #[test]
    fn bypass_memory_stays_in_its_original_project_and_safe_choice_clears_it() {
        let mode = option("mode", ConfigCategory::Mode, "safe", &["safe", "bypass"]);
        let mut prefs = json!({});
        prefs["agentOptions"] = remember(
            &prefs,
            "agent",
            r"C:\Work\",
            &mode,
            "bypass",
            Some("safe"),
            "",
        );
        assert_eq!(
            saved(&prefs, "agent", r"\\?\c:\work", &[mode.clone()])["mode"],
            "bypass"
        );
        assert!(saved(&prefs, "agent", r"C:\Other", &[mode.clone()]).is_empty());
        prefs["agentOptions"] =
            remember(&prefs, "agent", r"C:\Work", &mode, "safe", Some("safe"), "");
        assert!(saved(&prefs, "agent", r"C:\Work", &[mode]).is_empty());
    }
    #[test]
    fn initial_option_failure_is_retryable_and_requires_explicit_native_defaults() {
        let mut options = vec![option(
            "mode",
            ConfigCategory::Mode,
            "bypass",
            &["safe", "bypass"],
        )];
        let mut draft = Draft::default();
        draft.begin("agent", "C:/missing", None, false);
        draft.selected.insert("mode".into(), "bypass".into());
        draft.failed_with(&mut options, "Directory does not exist".into());
        assert_eq!(draft.failure(), Some("Directory does not exist"));
        assert!(!draft.unavailable());
        assert!(!draft.fetching());
        assert!(draft.loading());
        assert!(draft.submitted(&options).is_empty());
        draft.use_default();
        assert!(!draft.loading());
        assert!(draft.failure().is_none());
        assert!(draft.submitted(&options).is_empty());
        assert!(draft.selected.is_empty());
    }
    #[test]
    fn retry_clears_a_load_failure_but_still_confirms_a_remembered_model() {
        let mut draft = Draft::default();
        draft.begin("agent", "", None, false);
        draft.failed_with(&mut [], "Request timed out".into());
        draft.prepare();
        assert!(draft.fetching());
        assert!(draft.failure().is_none());
        let prefs = json!({"agentOptions":{"agent":{"model":"b"}}});
        let mut options = vec![option("model", ConfigCategory::Model, "a", &["a", "b"])];
        assert!(matches!(
            draft.accept(&prefs, "agent", "", &mut options, false),
            Accepted::LoadModel
        ));
        assert!(draft.loading_model());
        assert!(draft.loading());
        assert!(draft.submitted(&options).is_empty());
        options[0].current_value = "b".into();
        assert!(matches!(
            draft.accept(&prefs, "agent", "", &mut options, false),
            Accepted::Ready
        ));
        assert!(!draft.loading());
        assert_eq!(draft.submitted(&options)["model"], "b");
    }
    #[test]
    fn a_model_change_restores_only_that_models_valid_thinking_choice() {
        let prefs =
            json!({"agentOptions":{"agent":{"model":"b","byModel":{"b":{"thought":"high"}}}}});
        let mut options = vec![
            option("model", ConfigCategory::Model, "a", &["a", "b"]),
            option("thought", ConfigCategory::ThoughtLevel, "low", &["low"]),
        ];
        let mut draft = Draft::default();
        draft.begin("agent", r"C:\Work", None, false);
        assert!(matches!(
            draft.accept(&prefs, "agent", r"C:\Work", &mut options, false),
            Accepted::LoadModel
        ));
        assert_eq!(
            draft.model_request(&options),
            BTreeMap::from([("model".into(), "b".into())])
        );
        options[0].current_value = "b".into();
        options[1] = option(
            "thought",
            ConfigCategory::ThoughtLevel,
            "medium",
            &["medium", "high"],
        );
        assert!(matches!(
            draft.accept(&prefs, "agent", r"C:\Work", &mut options, false),
            Accepted::Ready
        ));
        assert_eq!(
            draft.submitted(&options),
            BTreeMap::from([
                ("model".into(), "b".into()),
                ("thought".into(), "high".into())
            ])
        );
    }

    #[test]
    fn a_confirmed_models_speed_default_does_not_swallow_an_explicit_standard_choice() {
        let mut options = vec![
            option("model", ConfigCategory::Model, "a", &["a", "b"]),
            option(
                "serviceTier",
                ConfigCategory::Other,
                "default",
                &["default", "priority"],
            ),
        ];
        let mut draft = Draft::default();
        draft.begin("agent", "", None, false);
        draft.accept(&json!({}), "agent", "", &mut options, false);
        draft.change(&options[0], "b", &options);
        options[0].current_value = "b".into();
        options[1].current_value = "priority".into();
        draft.accept(&json!({}), "agent", "", &mut options, false);
        assert_eq!(draft.default_value("serviceTier"), Some("priority"));
        assert!(!draft.submitted(&options).contains_key("serviceTier"));
        draft.change(&options[1], "default", &options);
        options[1].current_value = "default".into();
        assert_eq!(draft.submitted(&options)["serviceTier"], "default");
        assert_eq!(options.len(), 2);
    }
    #[test]
    fn an_untouched_or_rejected_model_never_adds_native_overrides() {
        let mut options = vec![option("model", ConfigCategory::Model, "a", &["a", "b"])];
        let mut draft = Draft::default();
        draft.begin("agent", "", None, false);
        draft.accept(&json!({}), "agent", "", &mut options, false);
        assert!(draft.submitted(&options).is_empty());
        draft.change(&options[0], "b", &options);
        assert!(matches!(
            draft.accept(&json!({}), "agent", "", &mut options, false),
            Accepted::ModelUnavailable
        ));
        assert!(draft.submitted(&options).is_empty());
    }
    #[test]
    fn a_missing_saved_model_requires_an_explicit_native_default_choice() {
        let mut options = vec![option("model", ConfigCategory::Model, "a", &["a"])];
        let prefs = json!({"agentOptions":{"agent":{"model":"gone"}}});
        let mut draft = Draft::default();
        draft.begin("agent", "", None, false);
        assert!(matches!(
            draft.accept(&prefs, "agent", "", &mut options, false),
            Accepted::ModelUnavailable
        ));
        assert!(draft.loading());
        draft.use_default();
        assert!(!draft.loading());
        assert!(draft.submitted(&options).is_empty());
    }
    #[test]
    fn unconfirmed_remembered_models_stay_blocked_until_the_default_is_accepted() {
        let prefs = json!({"agentOptions":{"agent":{"model":"b"}}});
        for response in 0..3 {
            let mut options = vec![option("model", ConfigCategory::Model, "a", &["a", "b"])];
            let mut draft = Draft::default();
            draft.begin("agent", "", None, false);
            assert!(matches!(
                draft.accept(&prefs, "agent", "", &mut options, false),
                Accepted::LoadModel
            ));
            match response {
                0 => draft.failed(&mut options),
                1 => {
                    options.clear();
                    assert!(matches!(
                        draft.accept(&prefs, "agent", "", &mut options, false),
                        Accepted::ModelUnavailable
                    ));
                }
                _ => {
                    options[0].current_value = "b".into();
                    assert!(matches!(
                        draft.accept(&prefs, "agent", "", &mut options, true),
                        Accepted::ModelUnavailable
                    ));
                }
            }
            assert!(draft.unavailable());
            assert!(draft.loading());
            draft.use_default();
            assert!(draft.submitted(&options).is_empty());
        }
    }
    #[test]
    fn an_unprepared_explicit_model_never_silently_falls_back() {
        let mut options = vec![option("model", ConfigCategory::Model, "a", &["a", "b"])];
        let mut draft = Draft::default();
        draft.begin("agent", "", None, false);
        draft.accept(&json!({}), "agent", "", &mut options, false);
        draft.change(&options[0], "b", &options);
        options[0].current_value = "b".into();
        assert!(matches!(
            draft.accept(&json!({}), "agent", "", &mut options, true),
            Accepted::ModelUnavailable
        ));
        assert!(draft.loading());
        assert!(draft.unavailable());
        assert!(draft.submitted(&options).is_empty());
    }
    #[test]
    fn a_confirmed_model_uses_its_own_thinking_memory() {
        let prefs = json!({"agentOptions":{"agent":{"model":"b","byModel":{"b":{"thought":"high"},"c":{"thought":"low"}}}}});
        let mut options = vec![
            option("model", ConfigCategory::Model, "b", &["b", "c"]),
            option(
                "thought",
                ConfigCategory::ThoughtLevel,
                "medium",
                &["medium", "high", "low"],
            ),
        ];
        let mut draft = Draft::default();
        draft.begin("agent", "", None, false);
        draft.accept(&prefs, "agent", "", &mut options, false);
        draft.change(&options[0], "c", &options);
        options[0].current_value = "c".into();
        options[1].current_value = "medium".into();
        draft.accept(&prefs, "agent", "", &mut options, false);
        assert_eq!(draft.selected["thought"], "low");
    }
    #[test]
    fn changing_memory_scope_or_agent_version_discards_old_overrides() {
        let mode = option("mode", ConfigCategory::Mode, "safe", &["safe", "bypass"]);
        let mut prefs = json!({"bypassMemoryScope":"global","agentOptions":{"agent":{"danger":{"mode":"bypass"}}}});
        let mut draft = Draft::default();
        let mut options = vec![mode.clone()];
        draft.begin("agent", r"C:\Work", Some("1"), true);
        draft.accept(&prefs, "agent", r"C:\Work", &mut options, false);
        assert_eq!(draft.selected["mode"], "bypass");
        prefs["bypassMemoryScope"] = json!("project");
        assert!(draft.begin("agent", r"C:\Work", Some("1"), false));
        options = vec![mode.clone()];
        draft.accept(&prefs, "agent", r"C:\Work", &mut options, false);
        assert!(draft.submitted(&options).is_empty());
        prefs["bypassMemoryScope"] = json!("global");
        draft.begin("agent", r"C:\Work", Some("1"), true);
        options = vec![mode];
        draft.accept(&prefs, "agent", r"C:\Work", &mut options, false);
        assert_eq!(draft.selected["mode"], "bypass");
        assert!(draft.begin("agent", r"C:\Work", Some("2"), true));
        assert!(draft.selected.is_empty());
        assert!(draft.loading());
    }
}
