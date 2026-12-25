use std::{
    collections::BTreeMap,
    fmt::Write,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use arco_agent_api::{AgentError, Result, SessionRecord, children};
use arco_proto::{
    ConfigCategory, ConfigChoice, ConfigOption, ContentBlock, SlashCommand, ThreadSource, ToolCall,
    ToolContent, ToolKind, ToolLocation, ToolStatus, rpc::ErrorCode,
};
use serde_json::{Value, json};

pub fn string(value: &Value, key: &str) -> Option<String> {
    value[key].as_str().map(str::to_owned)
}

pub fn array(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

pub fn timestamp(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| {
        let instant = humantime::parse_rfc3339_weak(value.as_str()?).ok()?;
        i64::try_from(instant.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()
    })
}

pub fn update_timestamp(value: &Value) -> Option<i64> {
    timestamp(&value["timestamp"]).or_else(|| timestamp(&value["_meta"]["cognition.ai/timestamp"]))
}

pub fn record(agent_id: &str, value: &Value, resumable: bool) -> Option<SessionRecord> {
    let native_id = string(value, "sessionId")?;
    let record = SessionRecord {
        title: string(value, "title").unwrap_or_else(|| native_id.clone()),
        native_id,
        preview: string(value, "preview"),
        cwd: value["cwd"]
            .as_str()
            .and_then(|cwd| native_cwd(cwd, cfg!(windows))),
        created_at: timestamp(&value["createdAt"]),
        updated_at: timestamp(&value["updatedAt"]).unwrap_or_default(),
        source: match value["source"].as_str() {
            Some("exec") => ThreadSource::Exec,
            Some("cli") => ThreadSource::Cli,
            Some("desktop") => ThreadSource::Desktop,
            _ => ThreadSource::Unknown,
        },
        origin: string(value, "origin"),
        model: string(value, "model"),
        resumable,
        parent_native_id: string(value, "parentSessionId"),
        internal: value["internal"].as_bool() == Some(true),
    };
    Some(record.classify(agent_id))
}

fn native_cwd(cwd: &str, windows: bool) -> Option<PathBuf> {
    let (authority, path) = if let Some(uri) = cwd.strip_prefix("file://") {
        uri.split_once('/')
            .map(|(host, _)| (host, &uri[host.len()..]))?
    } else if let Some(path) = cwd.strip_prefix("file:") {
        ("", path)
    } else if cwd.starts_with('/') {
        ("", cwd)
    } else {
        let path = PathBuf::from(cwd);
        return path.is_absolute().then_some(path);
    };
    let decoded = percent_encoding::percent_decode_str(path)
        .decode_utf8()
        .ok()?;
    if decoded.contains('\0') {
        return None;
    }
    if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
        return (windows && !authority.contains(['\\', ':', '@']))
            .then(|| PathBuf::from(format!(r"\\{authority}{}", decoded.replace('/', "\\"))));
    }
    let path = decoded.as_ref();
    if windows {
        let path = path
            .strip_prefix('/')
            .filter(|drive| {
                let bytes = drive.as_bytes();
                bytes.len() >= 3
                    && bytes[0].is_ascii_alphabetic()
                    && bytes[1] == b':'
                    && bytes[2] == b'/'
            })
            .unwrap_or(path);
        let path = PathBuf::from(path.replace('/', "\\"));
        path.is_absolute().then_some(path)
    } else {
        let path = PathBuf::from(path);
        path.is_absolute().then_some(path)
    }
}

#[cfg(test)]
mod cwd_tests {
    use super::*;

    #[test]
    fn decodes_absolute_paths_and_ignores_missing_directories() {
        let (uri, expected) = if cfg!(windows) {
            (
                "file://localhost/d%3A/Dev/My%20Project",
                PathBuf::from(r"d:\Dev\My Project"),
            )
        } else {
            (
                "file://localhost/tmp/My%20Project",
                PathBuf::from("/tmp/My Project"),
            )
        };
        assert_eq!(native_cwd(uri, cfg!(windows)), Some(expected.clone()));
        let encoded = uri.strip_prefix("file://localhost").unwrap();
        assert_eq!(native_cwd(encoded, cfg!(windows)), Some(expected));
        assert_eq!(native_cwd("", cfg!(windows)), None);
        assert_eq!(native_cwd("relative", cfg!(windows)), None);
        assert!(
            record("devin", &serde_json::json!({"sessionId": "no-cwd"}), true)
                .unwrap()
                .cwd
                .is_none()
        );
    }
}

fn bad_content(message: &str) -> AgentError {
    AgentError::new(ErrorCode::BadRequest, message)
}

fn file_path(uri: &str) -> String {
    let Some(path) = uri.strip_prefix("file://") else {
        return uri.to_owned();
    };
    let mut decoded = Vec::new();
    let mut offset = 0;
    let bytes = path.as_bytes();
    while offset < bytes.len() {
        if bytes[offset] == b'%' && offset + 2 < bytes.len() {
            let hex = |byte| char::from(byte).to_digit(16);
            if let (Some(high), Some(low)) = (hex(bytes[offset + 1]), hex(bytes[offset + 2])) {
                decoded.push((high * 16 + low) as u8);
                offset += 3;
                continue;
            }
        }
        decoded.push(bytes[offset]);
        offset += 1;
    }
    let path = String::from_utf8_lossy(&decoded);
    if !path.starts_with('/') {
        return format!("//{path}");
    }
    #[cfg(windows)]
    if path.as_bytes().get(2) == Some(&b':') {
        return path[1..].to_owned();
    }
    path.into_owned()
}

pub const ANTIGRAVITY_TURBO: &str = "turbo";
pub const ANTIGRAVITY_DEFAULT_MODE: &str = "default";

#[derive(Default)]
pub struct Config {
    modern: Vec<ConfigOption>,
    legacy: BTreeMap<String, ConfigOption>,
    boolean: Vec<String>,
}

impl Config {
    pub fn update(&mut self, value: &Value) -> bool {
        let mut changed = false;
        if let Some(options) = value["configOptions"].as_array() {
            self.modern = options.iter().filter_map(config_option).collect();
            self.boolean = options
                .iter()
                .filter(|option| option["currentValue"].is_boolean())
                .filter_map(|option| string(option, "id"))
                .collect();
            changed = true;
        }
        for (id, category, state, current_key, choices_key, value_key) in [
            (
                "mode",
                ConfigCategory::Mode,
                "modes",
                "currentModeId",
                "availableModes",
                "id",
            ),
            (
                "model",
                ConfigCategory::Model,
                "models",
                "currentModelId",
                "availableModels",
                "modelId",
            ),
        ] {
            if let Some(current_value) = string(&value[state], current_key) {
                self.legacy.insert(
                    id.to_owned(),
                    ConfigOption {
                        id: id.to_owned(),
                        name: if id == "mode" { "Mode" } else { "Model" }.into(),
                        description: None,
                        category,
                        current_value,
                        choices: array(&value[state][choices_key])
                            .filter_map(|choice| {
                                config_choice(id, category, choice, value_key, None)
                            })
                            .collect(),
                    },
                );
                changed = true;
            }
        }
        changed
    }

    pub fn options(&self) -> Vec<ConfigOption> {
        let mut options: Vec<_> = self
            .modern
            .iter()
            .chain(self.legacy.values().filter(|legacy| {
                !self
                    .modern
                    .iter()
                    .any(|option| option.category == legacy.category)
            }))
            .cloned()
            .collect();
        arco_agent_api::normalize_option_danger(&mut options);
        options
    }

    pub fn request(&self, id: &str, value: &str) -> Result<(&'static str, Value)> {
        if self.modern.iter().any(|option| option.id == id) {
            let value = if self.boolean.iter().any(|option| option == id) {
                json!(
                    value
                        .parse::<bool>()
                        .map_err(|_| bad_content("Invalid ACP boolean value"))?
                )
            } else {
                json!(value)
            };
            return Ok((
                "session/set_config_option",
                json!({ "configId": id, "value": value }),
            ));
        }
        match self.legacy.get(id).map(|option| option.category) {
            Some(ConfigCategory::Mode) => Ok(("session/set_mode", json!({ "modeId": value }))),
            Some(ConfigCategory::Model) => Ok(("session/set_model", json!({ "modelId": value }))),
            _ => Err(bad_content("Unknown ACP session option")),
        }
    }

    pub fn set_current(&mut self, id: &str, value: &str) -> bool {
        let option = self
            .modern
            .iter_mut()
            .find(|option| option.id == id)
            .or_else(|| self.legacy.get_mut(id));
        if let Some(option) = option {
            option.current_value = value.to_owned();
            true
        } else {
            false
        }
    }

    pub fn set_mode(&mut self, value: &str) -> bool {
        let id = self
            .modern
            .iter()
            .find(|option| option.category == ConfigCategory::Mode)
            .map_or_else(|| "mode".into(), |option| option.id.clone());
        self.set_current(&id, value)
    }

    pub fn needs_anthropic_effort(&self) -> bool {
        let value = |id: &str| {
            self.modern
                .iter()
                .find(|o| o.id == id)
                .map(|o| o.current_value.as_str())
        };
        value("provider") == Some("anthropic")
            && value("model").is_some_and(|m| m.starts_with("claude-"))
            && value("thinking_effort").is_some_and(|level| !matches!(level, "" | "off"))
    }

    pub fn mode_option(&self) -> Option<&ConfigOption> {
        self.modern
            .iter()
            .find(|option| option.category == ConfigCategory::Mode)
            .or_else(|| {
                self.legacy
                    .values()
                    .find(|option| option.category == ConfigCategory::Mode)
            })
    }

    pub fn mode_option_id(&self) -> Option<&str> {
        self.mode_option().map(|option| option.id.as_str())
    }

    pub fn native_mode_value(&self) -> Option<&str> {
        self.mode_option()
            .map(|option| option.current_value.as_str())
    }

    pub fn has_native_mode_value(&self, value: &str) -> bool {
        self.mode_option()
            .is_some_and(|option| option.choices.iter().any(|choice| choice.value == value))
    }
}

pub fn ensure_antigravity_turbo_option(options: &mut [ConfigOption]) {
    let Some(mode) = options
        .iter_mut()
        .find(|option| option.category == ConfigCategory::Mode)
    else {
        return;
    };
    let has_default = mode
        .choices
        .iter()
        .any(|choice| choice.value == ANTIGRAVITY_DEFAULT_MODE);
    let has_turbo = mode
        .choices
        .iter()
        .any(|choice| choice.value == ANTIGRAVITY_TURBO);
    if has_default && !has_turbo {
        mode.choices.push(ConfigChoice {
            value: ANTIGRAVITY_TURBO.into(),
            name: "Turbo".into(),
            description: Some(
                "Auto-approve permission requests in default mode; questions still prompt.".into(),
            ),
            group: None,
            danger: true,
        });
    }
}

fn is_danger_choice(option_id: &str, category: ConfigCategory, value: &str) -> bool {
    let id_lower = option_id.to_ascii_lowercase();
    let mode_like = category == ConfigCategory::Mode
        || id_lower.contains("mode")
        || id_lower.contains("perm")
        || id_lower.contains("approval")
        || id_lower.contains("sandbox");
    if !mode_like {
        return false;
    }
    let val = value.to_ascii_lowercase();
    val.contains("bypass")
        || val.contains("yolo")
        || val.contains("full-access")
        || val.contains("full_access")
        || val.contains("danger")
        || val.contains("turbo")
        || (id_lower.contains("approval") && val == "never")
}

fn config_choice(
    option_id: &str,
    category: ConfigCategory,
    value: &Value,
    key: &str,
    group: Option<&str>,
) -> Option<ConfigChoice> {
    let id = string(value, key).or_else(|| string(value, "id"))?;
    let danger = is_danger_choice(option_id, category, &id);
    Some(ConfigChoice {
        name: string(value, "name").unwrap_or_else(|| id.clone()),
        value: id,
        description: string(value, "description"),
        group: group.map(str::to_owned),
        danger,
    })
}

#[test]
fn picker_recognizes_acp_effort_without_reclassifying_modes() {
    for (id, category, expected) in [
        (
            "thought_level",
            "thought_level",
            ConfigCategory::ThoughtLevel,
        ),
        (
            "reasoning_effort",
            "model_config",
            ConfigCategory::ThoughtLevel,
        ),
        ("effort", "mode", ConfigCategory::Mode),
        ("speed", "model_config", ConfigCategory::Other),
    ] {
        let option = config_option(&json!({"id":id,"category":category,"currentValue":"high","options":[{"value":"high","name":"High"}]})).unwrap();
        assert_eq!(option.category, expected);
        assert_eq!(option.choices[0].value, "high");
    }
}

fn config_option(value: &Value) -> Option<ConfigOption> {
    let id = string(value, "id")?;
    let category = match value["category"].as_str().unwrap_or(&id) {
        "mode" => ConfigCategory::Mode,
        "model" => ConfigCategory::Model,
        "thought_level" | "reasoning_effort" | "reasoningEffort" | "effort" | "thinking_level" => {
            ConfigCategory::ThoughtLevel
        }
        "model_config" | "other"
            if matches!(
                id.as_str(),
                "thought_level"
                    | "reasoning_effort"
                    | "reasoningEffort"
                    | "effort"
                    | "thinking_level"
            ) =>
        {
            ConfigCategory::ThoughtLevel
        }
        _ => ConfigCategory::Other,
    };
    let current = &value["currentValue"];
    let (current_value, choices) = if let Some(current) = current.as_bool() {
        let choices = [false, true]
            .into_iter()
            .map(|choice| ConfigChoice {
                value: choice.to_string(),
                name: choice.to_string(),
                description: None,
                group: None,
                danger: false,
            })
            .collect();
        (current.to_string(), choices)
    } else {
        let choices = array(&value["options"])
            .flat_map(|choice| {
                if let Some(options) = choice["options"].as_array() {
                    options
                        .iter()
                        .filter_map(|option| {
                            config_choice(&id, category, option, "value", choice["name"].as_str())
                        })
                        .collect()
                } else {
                    config_choice(&id, category, choice, "value", None)
                        .into_iter()
                        .collect::<Vec<_>>()
                }
            })
            .collect();
        (current.as_str()?.to_owned(), choices)
    };
    Some(ConfigOption {
        name: string(value, "name").unwrap_or_else(|| id.clone()),
        description: string(value, "description"),
        id,
        category,
        current_value,
        choices,
    })
}

pub fn command(value: &Value) -> Option<SlashCommand> {
    Some(SlashCommand {
        name: string(value, "name")?,
        description: string(value, "description"),
        input_hint: string(&value["input"], "hint"),
    })
}

pub fn new_tool(call_id: String) -> ToolCall {
    ToolCall {
        call_id,
        kind: ToolKind::Other,
        name: None,
        title: String::new(),
        status: ToolStatus::Pending,
        input: None,
        output: None,
        content: Vec::new(),
        locations: Vec::new(),
        child_thread_ids: Vec::new(),
    }
}

/// The name of the tool that a call is for, as far as the agent tells it.
pub fn tool_name(call: &Value) -> Option<String> {
    let meta = &call["_meta"];
    string(call, "name")
        .or_else(|| string(meta, "cognition.ai/inferenceToolName"))
        .or_else(|| {
            // Goose and Claude's adapter title their calls well. Only Arco's own tools have to be
            // known by name.
            [&meta["goose"]["toolCall"], &meta["claudeCode"]]
                .into_iter()
                .find_map(|meta| string(meta, "toolName"))
                .filter(|name| children::tool_named(name).is_some())
        })
}

pub fn patch_tool(tool: &mut ToolCall, value: &Value) {
    if let Some(kind) = value["kind"].as_str() {
        tool.kind = match kind {
            "read" => ToolKind::Read,
            "edit" => ToolKind::Edit,
            "delete" => ToolKind::Delete,
            "move" => ToolKind::Move,
            "search" => ToolKind::Search,
            "execute" => ToolKind::Execute,
            "think" => ToolKind::Think,
            "fetch" => ToolKind::Fetch,
            "switch_mode" | "other" => ToolKind::Other,
            "agent" => ToolKind::Agent,
            "mcp" => ToolKind::Mcp,
            _ => ToolKind::Other,
        };
    }
    if let Some(title) = string(value, "title") {
        tool.title = title;
    }
    if let Some(name) = tool_name(value) {
        tool.name = Some(name);
    }
    if let Some(status) = value["status"].as_str() {
        tool.status = match status {
            "in_progress" => ToolStatus::InProgress,
            "completed" => ToolStatus::Completed,
            "failed" => ToolStatus::Failed,
            "cancelled" | "canceled" => ToolStatus::Cancelled,
            "pending" => ToolStatus::Pending,
            _ => tool.status,
        };
    }
    if let Some(input) = value.get("rawInput").filter(|value| !value.is_null()) {
        if let (Some(current), Some(patch)) = (
            tool.input.as_mut().and_then(Value::as_object_mut),
            input.as_object(),
        ) && matches!(tool.kind, ToolKind::Execute | ToolKind::Agent)
        {
            current.extend(patch.clone());
        } else {
            tool.input = Some(input.clone());
        }
    }
    if let Some(output) = value.get("rawOutput").filter(|value| !value.is_null()) {
        tool.output = Some(output.clone());
    }
    if let Some(children) = value["childThreadIds"]
        .as_array()
        .or_else(|| value["_meta"]["childThreadIds"].as_array())
        .or_else(|| value["rawOutput"]["childThreadIds"].as_array())
    {
        // An explicit replacement supersedes IDs in an earlier raw receipt.
        if let Some(fields) = tool.output.as_mut().and_then(Value::as_object_mut)
            && (value["childThreadIds"].is_array() || value["_meta"]["childThreadIds"].is_array())
        {
            fields.remove("childThreadIds");
        }
        tool.child_thread_ids = children
            .iter()
            .filter_map(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 256)
            .take(128)
            .map(str::to_owned)
            .collect();
    }
    if let Some(content) = value["content"].as_array() {
        tool.content = content.iter().filter_map(tool_content).collect();
    }
    if let Some(locations) = value["locations"].as_array() {
        tool.locations = locations
            .iter()
            .filter_map(|location| {
                Some(ToolLocation {
                    path: string(location, "path")?,
                    line: location["line"]
                        .as_u64()
                        .and_then(|line| u32::try_from(line).ok()),
                })
            })
            .collect();
    }
}

#[test]
fn launch_updates_keep_the_command_and_report_cancellation() {
    let mut tool = new_tool("task".into());
    patch_tool(
        &mut tool,
        &serde_json::json!({"kind":"execute","status":"in_progress",
        "rawInput":{"CommandLine":"pwsh -File wrapper.ps1"},"childThreadIds":["codex:one"]}),
    );
    patch_tool(
        &mut tool,
        &serde_json::json!({"status":"cancelled","rawInput":{"completedAtMs":20}}),
    );
    assert_eq!(tool.status, ToolStatus::Cancelled);
    assert_eq!(
        tool.input.as_ref().unwrap()["CommandLine"],
        "pwsh -File wrapper.ps1"
    );
    assert_eq!(tool.child_thread_ids, ["codex:one"]);
    patch_tool(
        &mut tool,
        &serde_json::json!({"rawOutput":{"childThreadIds":["team.agent:run.1"]}}),
    );
    assert_eq!(tool.child_thread_ids, ["team.agent:run.1"]);
    patch_tool(&mut tool, &serde_json::json!({"childThreadIds":[]}));
    assert!(tool.child_thread_ids.is_empty());
    assert!(
        tool.output
            .as_ref()
            .unwrap()
            .get("childThreadIds")
            .is_none()
    );
    patch_tool(
        &mut tool,
        &serde_json::json!({"rawOutput":{"childThreadIds":["worker"],"exit_code":0}}),
    );
    patch_tool(&mut tool, &serde_json::json!({"childThreadIds":[]}));
    assert_eq!(tool.output, Some(serde_json::json!({"exit_code":0})));
}

fn tool_content(value: &Value) -> Option<ToolContent> {
    match value["type"].as_str()? {
        "diff" => Some(ToolContent::Diff {
            path: string(value, "path")?,
            old_text: string(value, "oldText"),
            new_text: string(value, "newText"),
            unified: None,
        }),
        "content" => match content(&value["content"])? {
            ContentBlock::Text { text } => Some(ToolContent::Text { text }),
            ContentBlock::Image {
                mime_type,
                data: Some(data),
                ..
            } => Some(ToolContent::Image { mime_type, data }),
            _ => None,
        },
        _ => None,
    }
}

#[path = "mapping/content.rs"]
mod content;
pub use content::content;
pub use content::prompt;
