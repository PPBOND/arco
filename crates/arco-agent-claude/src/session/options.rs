//! Normalize native model aliases and speed choices without accessing session state.
use crate::{bad_request, string};
use arco_agent_api::Result;
use arco_proto::{ConfigCategory, ConfigChoice, ConfigOption};
use serde_json::Value;

pub(super) fn ultracode(value: &str) -> Result<bool> {
    value
        .parse()
        .map_err(|_| bad_request("Unknown Ultracode setting"))
}

pub(super) fn model_description(model: &Value) -> Option<String> {
    let text = string(model, "description").unwrap_or_default().trim();
    let title = string(model, "resolvedModel").and_then(model_family);
    match title {
        Some(title) if title.contains(' ') && !text.contains(&title) => Some(if text.is_empty() {
            title
        } else {
            format!("{title} · {text}")
        }),
        _ => (!text.is_empty()).then(|| text.to_owned()),
    }
}

// Used only for previews without a reported default. Never submit this as an override.
pub(super) fn default_effort<'a>(model: &Value, levels: &[&'a str]) -> Option<&'a str> {
    let resolved = string(model, "resolvedModel")
        .or_else(|| string(model, "value"))
        .unwrap_or_default();
    let wanted = string(model, "defaultEffortLevel").unwrap_or_else(|| {
        if ["opus-5-5", "sonnet-5-5", "haiku-5-5"]
            .iter()
            .any(|id| resolved.contains(id))
        {
            "medium"
        } else if resolved.contains("opus-4-7") {
            "xhigh"
        } else {
            "high"
        }
    });
    let order = ["low", "medium", "high", "xhigh", "max"];
    let rank = order.iter().position(|level| *level == wanted);
    levels
        .iter()
        .copied()
        .find(|level| *level == wanted)
        .or_else(|| {
            order[..rank?]
                .iter()
                .rev()
                .copied()
                .find(|level| levels.contains(level))
        })
        .or_else(|| levels.first().copied())
}

/// The `fastMode` setting for a speed choice.
pub(super) fn fast(speed: &str) -> Result<bool> {
    match speed {
        "fast" => Ok(true),
        "standard" => Ok(false),
        _ => Err(bad_request("Unknown Claude speed")),
    }
}

/// Claude Code calls its default "Default (recommended)" and says which model that is only in
/// the description, "Use the default model (currently Opus 5.5) · …"; naming the model keeps
/// the composer from showing just "Default".
pub(super) fn model_name(model: &Value, value: &str) -> String {
    let display = string(model, "displayName").unwrap_or(value);
    let current = string(model, "resolvedModel")
        .and_then(model_family)
        .or_else(|| {
            let text = string(model, "description")?;
            let (current, _) = text.split_once("(currently ")?.1.split_once(')')?;
            Some(current.trim().to_owned()).filter(|current| !current.is_empty())
        });
    match current {
        Some(model) if value == "default" || display.starts_with("Default") => {
            format!("{model} (default)")
        }
        _ => display.to_owned(),
    }
}

/// Claude Code lists its default beside the alias that names the same model ("default" and
/// "opus" both resolve to claude-opus-5-5); the alias stands for it so the menu shows one row.
pub(super) fn default_alias(models: &[Value]) -> Option<&str> {
    let default = models.iter().find(|model| model["value"] == "default")?;
    let resolved = string(default, "resolvedModel")?;
    models
        .iter()
        .filter(|model| model["value"] != "default")
        .find(|model| string(model, "resolvedModel") == Some(resolved))
        .and_then(|model| string(model, "value"))
}

/// The listed value the session's model is: itself when listed, else the entry it resolves
/// to, with the default shown as its alias.
pub(super) fn shown_model<'a>(
    models: &'a [Value],
    current: &'a str,
    alias: Option<&'a str>,
) -> &'a str {
    let listed = if models.iter().any(|model| model["value"] == current) {
        Some(current)
    } else {
        models
            .iter()
            .filter(|model| string(model, "resolvedModel") == Some(current))
            .filter_map(|model| string(model, "value"))
            .min_by_key(|value| *value == "default")
    };
    match (listed, alias) {
        (Some("default"), Some(alias)) => alias,
        (Some(listed), _) => listed,
        (None, _) => current,
    }
}

/// "claude-opus-5-5[1m]" reads "Opus 5.5".
pub(super) fn model_family(id: &str) -> Option<String> {
    let id = id.split('[').next()?.strip_prefix("claude-")?;
    let mut parts = id.split('-');
    let family = parts.next().filter(|family| !family.is_empty())?;
    let version: Vec<_> = parts
        .take_while(|part| part.len() <= 2 && part.chars().all(|c| c.is_ascii_digit()))
        .collect();
    let mut letters = family.chars();
    let name: String = letters.next()?.to_uppercase().chain(letters).collect();
    Some(if version.is_empty() {
        name
    } else {
        format!("{name} {}", version.join("."))
    })
}

pub(super) fn named(value: &str, name: &str) -> ConfigChoice {
    ConfigChoice {
        name: name.into(),
        ..choice(value)
    }
}

pub(super) fn choice(value: &str) -> ConfigChoice {
    ConfigChoice {
        value: value.into(),
        name: value.into(),
        description: None,
        group: None,
        danger: false,
    }
}

pub(super) fn option(
    id: &str,
    name: &str,
    category: ConfigCategory,
    current: &str,
    choices: Vec<ConfigChoice>,
) -> ConfigOption {
    ConfigOption {
        id: id.into(),
        name: name.into(),
        description: None,
        category,
        current_value: current.into(),
        choices,
    }
}
