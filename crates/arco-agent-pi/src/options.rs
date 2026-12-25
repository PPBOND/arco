//! Pi's models, thinking levels and commands as Arco shows them.

use arco_proto::{ConfigCategory, ConfigChoice, ConfigOption, SlashCommand};
use serde_json::Value;

use crate::string;

pub(crate) const MODEL: &str = "model";
/// The id that Pi's ACP adapter gave this option, so saved choices still apply.
pub(crate) const THINKING: &str = "thought_level";
/// Commands that only Pi's own terminal takes as text. Arco sends them as what they are.
pub(crate) const COMPACT: &str = "compact";

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Model {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub context: Option<u64>,
}

impl Model {
    pub fn read(value: &Value) -> Option<Self> {
        let id = string(value, "id")?;
        let provider = string(value, "provider")?;
        // Without any credentials Pi names a model of this kind.
        if provider == "unknown" {
            return None;
        }
        Some(Self {
            provider: provider.into(),
            id: id.into(),
            name: string(value, "name")
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(id)
                .into(),
            context: value["contextWindow"].as_u64().filter(|size| *size > 0),
        })
    }

    pub fn value(&self) -> String {
        format!("{}/{}", self.provider, self.id)
    }
}

/// A saved choice. A provider's name has no slash, a model's id can.
pub(crate) fn model_parts(value: &str) -> Option<(&str, &str)> {
    value
        .split_once('/')
        .filter(|(provider, id)| !provider.is_empty() && !id.is_empty())
}

fn option(
    id: &str,
    name: &str,
    category: ConfigCategory,
    current: String,
    choices: Vec<ConfigChoice>,
) -> ConfigOption {
    ConfigOption {
        id: id.into(),
        name: name.into(),
        description: None,
        category,
        current_value: current,
        choices,
    }
}

pub(crate) fn options(
    models: &[Model],
    model: Option<&Model>,
    levels: &[String],
    level: &str,
    access: ConfigOption,
    provider: impl Fn(&str) -> String,
) -> Vec<ConfigOption> {
    let mut options = Vec::new();
    if let Some(current) = model.or(models.first()) {
        // A model that lost its credentials stays selected until the user picks another.
        let missing = (!models.contains(current)).then_some(current);
        let choices = missing
            .into_iter()
            .chain(models)
            .map(|model| ConfigChoice {
                value: model.value(),
                name: model.name.clone(),
                description: None,
                group: Some(provider(&model.provider)),
                danger: false,
            })
            .collect();
        let value = current.value();
        options.push(option(
            MODEL,
            "Model",
            ConfigCategory::Model,
            value,
            choices,
        ));
    }
    // A model that does not think offers "off" alone, which is no choice.
    if levels.len() > 1 {
        let choices = levels
            .iter()
            .map(|level| ConfigChoice {
                value: level.clone(),
                name: level_name(level),
                description: None,
                group: None,
                danger: false,
            })
            .collect();
        let category = ConfigCategory::ThoughtLevel;
        options.push(option(
            THINKING,
            "Thinking",
            category,
            level.into(),
            choices,
        ));
    }
    options.push(access);
    options
}

fn level_name(level: &str) -> String {
    match level {
        "xhigh" => "Extra high".into(),
        level => {
            let mut letters = level.chars();
            letters
                .next()
                .map(|first| first.to_uppercase().chain(letters).collect())
                .unwrap_or_default()
        }
    }
}

pub(crate) fn commands(reply: &Value) -> Vec<SlashCommand> {
    let own = SlashCommand {
        name: COMPACT.into(),
        description: Some("Compact the conversation".into()),
        input_hint: Some("optional instructions".into()),
    };
    let listed = reply["commands"].as_array().into_iter().flatten();
    std::iter::once(own)
        .chain(listed.filter_map(|command| {
            let name = string(command, "name")?;
            (name != COMPACT).then(|| SlashCommand {
                name: name.into(),
                description: string(command, "description").map(str::to_owned),
                input_hint: None,
            })
        }))
        .collect()
}

/// The instructions of `/compact`, when that is what the message says.
pub(crate) fn compact_instructions(text: &str) -> Option<&str> {
    let rest = text.trim().strip_prefix('/')?.strip_prefix(COMPACT)?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::Access;
    use arco_proto::ACCESS_OPTION;
    use serde_json::json;

    fn model(provider: &str, id: &str) -> Model {
        Model::read(&json!({"provider":provider,"id":id,"name":"Shown","contextWindow":200_000}))
            .unwrap()
    }

    #[test]
    fn a_model_is_chosen_by_provider_and_id() {
        let models = [model("openrouter", "z-ai/glm-5"), model("openai", "gpt-6")];
        let levels = ["off".to_owned(), "high".to_owned()];
        let options = |models: &[Model], model, levels: &[String], level| {
            let access = Access::default().option(true);
            let mut all = options(models, model, levels, level, access, |id| id.to_uppercase());
            assert_eq!(all.pop().unwrap().id, ACCESS_OPTION);
            all
        };
        let shown = options(&models, Some(&models[1]), &levels, "high");
        assert_eq!(shown[0].current_value, "openai/gpt-6");
        assert_eq!(shown[0].choices[0].group.as_deref(), Some("OPENROUTER"));
        let value = &shown[0].choices[0].value;
        assert_eq!(model_parts(value), Some(("openrouter", "z-ai/glm-5")));
        assert_eq!(
            (shown[1].id.as_str(), shown[1].choices.len()),
            (THINKING, 2)
        );
        // The model in use is listed although its provider is signed out.
        let gone = model("xai", "grok");
        let with_gone = options(&models, Some(&gone), &[], "");
        assert_eq!(with_gone[0].choices.len(), 3);
        assert!(options(&[], None, &["off".into()], "off").is_empty());
        assert!(Model::read(&json!({"provider":"unknown","id":"unknown"})).is_none());
    }

    #[test]
    fn compact_is_told_apart_from_other_commands() {
        assert_eq!(compact_instructions("/compact"), Some(""));
        assert_eq!(
            compact_instructions(" /compact keep the plan "),
            Some("keep the plan")
        );
        assert_eq!(compact_instructions("/compaction"), None);
        assert_eq!(compact_instructions("compact this"), None);
    }
}
