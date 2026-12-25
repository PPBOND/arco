use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
};

use arco_agent_api::{ItemDraft, Result, SessionRecord, Transcript, codex_internal_source};
use arco_proto::{
    ContentBlock, ItemKind, MentionKind, MentionTarget, NoticeLevel, PlanEntry, PlanStatus,
    RateLimit, StopReason, ThreadSource, TokenUsage, ToolCall, ToolContent, ToolKind, ToolLocation,
    ToolStatus,
};
use serde_json::{Value, json};

use crate::bad_request;

pub(crate) fn string(value: &Value, key: &str) -> Option<String> {
    value[key].as_str().map(str::to_owned)
}

pub(crate) fn display_path(path: &str) -> String {
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
    }
}

pub(crate) fn global_notice(method: &str) -> bool {
    matches!(
        method,
        "warning"
            | "configWarning"
            | "deprecationNotice"
            | "guardianWarning"
            | "windows/worldWritableWarning"
    )
}

fn startup_config_notice(method: &str, text: &str) -> bool {
    if matches!(method, "configWarning" | "deprecationNotice") {
        return true;
    }
    method == "warning"
        && (text.contains("unrecognized configuration setting")
            || text.contains("Under-development features enabled:")
            || text.contains("suppress_unstable_features_warning"))
}

pub(crate) fn notification_notice(method: &str, params: &Value) -> Option<ItemKind> {
    let (level, text) = match method {
        "error" => (
            NoticeLevel::Error,
            params["error"]["message"]
                .as_str()
                .unwrap_or("Codex error")
                .into(),
        ),
        "hook/completed" => {
            let run = &params["run"];
            let status = run["status"].as_str().unwrap_or("completed");
            // A configured status message describes the hook even when it emitted nothing.
            if status == "completed"
                && !array(&run["entries"]).iter().any(|entry| {
                    entry["text"]
                        .as_str()
                        .is_some_and(|text| !text.trim().is_empty())
                })
            {
                return None;
            }
            let name = run["eventName"].as_str().unwrap_or("hook");
            (NoticeLevel::Info, format!("Codex hook {name}: {status}"))
        }
        "model/rerouted" => {
            let from = params["fromModel"].as_str().unwrap_or("unknown");
            let to = params["toModel"].as_str().unwrap_or("unknown");
            (
                NoticeLevel::Warning,
                format!("Codex switched models from {from} to {to}"),
            )
        }
        _ if global_notice(method) => {
            let text = string(params, "message")
                .or_else(|| string(params, "summary"))
                .unwrap_or_else(|| "Codex warning".into());
            let level = if startup_config_notice(method, &text) {
                NoticeLevel::Info
            } else {
                NoticeLevel::Warning
            };
            (level, text)
        }
        _ => return None,
    };
    Some(notice(level, text, params))
}

pub(crate) fn turn_end(turn: &Value, usage: Option<TokenUsage>) -> Option<ItemDraft> {
    let id = turn["id"].as_str()?;
    let stop_reason = match turn["status"].as_str()? {
        "completed" => StopReason::EndTurn,
        "interrupted" => StopReason::Cancelled,
        "failed" => StopReason::Error,
        _ => return None,
    };
    Some(ItemDraft {
        id: format!("{id}:end"),
        ts: millis(&turn["completedAt"]),
        turn_id: Some(id.into()),
        kind: ItemKind::TurnEnd {
            stop_reason,
            usage,
            duration_ms: turn["durationMs"].as_u64(),
        },
    })
}

pub(crate) fn tokens(raw: &Value, window: Option<u64>) -> Option<TokenUsage> {
    raw.as_object()?;
    Some(TokenUsage {
        input: raw["inputTokens"].as_u64(),
        cached_input: raw["cachedInputTokens"].as_u64(),
        output: raw["outputTokens"].as_u64(),
        reasoning: raw["reasoningOutputTokens"].as_u64(),
        context_used: None,
        context_window: window,
    })
}

pub(crate) fn limit_id(raw: &Value) -> String {
    string(raw, "limitId").unwrap_or_else(|| "codex".into())
}

pub(crate) fn rate_limits(buckets: &BTreeMap<String, Value>) -> Vec<RateLimit> {
    buckets
        .iter()
        .flat_map(|(id, bucket)| {
            let label = bucket["limitName"].as_str().unwrap_or(id);
            ["primary", "secondary"].into_iter().filter_map(move |key| {
                let window = &bucket[key];
                let Some(used_percent) = window["usedPercent"].as_f64() else {
                    if !window.is_null() {
                        arco_agent_api::drift::report("codex", "rate limit window", Some(key));
                    }
                    return None;
                };
                let duration = match window["windowDurationMins"].as_u64() {
                    Some(mins) if mins % 1440 == 0 => format!("{}d", mins / 1440),
                    Some(mins) if mins % 60 == 0 => format!("{}h", mins / 60),
                    Some(mins) => format!("{mins}m"),
                    None => key.into(),
                };
                Some(RateLimit {
                    label: format!("{label} ({duration})"),
                    used_percent: used_percent.clamp(0.0, 100.0),
                    resets_at: millis(&window["resetsAt"]),
                    detail: None,
                })
            })
        })
        .collect()
}

/// Enabled skills from `skills/list`, inserted as `$name`, which Codex resolves itself. A name
/// shared by several skills is inserted as `[$name](path)` so Codex selects the exact one, and its
/// scope and folder tell the entries apart. Such a skill whose path contains `)` cannot be written
/// that way and is left out.
pub(crate) fn skill_mentions(result: &Value) -> Vec<MentionTarget> {
    let mut seen = HashSet::new();
    let skills: Vec<_> = array(&result["data"])
        .iter()
        .flat_map(|entry| array(&entry["skills"]))
        .filter(|skill| skill["enabled"].as_bool() != Some(false))
        .filter_map(|skill| {
            let name = skill["name"].as_str()?;
            let path = skill["path"].as_str()?;
            (mentionable(name) && seen.insert((name, path))).then_some((name, path, skill))
        })
        .collect();
    let mut counts = HashMap::<&str, usize>::new();
    for (name, _, _) in &skills {
        *counts.entry(name).or_default() += 1;
    }
    skills
        .iter()
        .filter(|(name, path, _)| counts[name] == 1 || !path.contains(')'))
        .map(|&(name, path, skill)| {
            let description = [
                &skill["interface"]["shortDescription"],
                &skill["shortDescription"],
                &skill["description"],
            ]
            .into_iter()
            .filter_map(Value::as_str)
            .filter_map(|text| text.lines().map(str::trim).find(|line| !line.is_empty()))
            .next();
            if counts[name] == 1 {
                return MentionTarget {
                    kind: MentionKind::Skill,
                    name: name.to_owned(),
                    description: description.map(str::to_owned),
                    insert: format!("${name}"),
                };
            }
            let folder = path
                .rsplit_once(['/', '\\'])
                .map_or(path, |(folder, _)| folder);
            MentionTarget {
                kind: MentionKind::Skill,
                name: name.to_owned(),
                description: Some(
                    skill["scope"]
                        .as_str()
                        .map_or_else(|| folder.to_owned(), |scope| format!("{scope} · {folder}")),
                ),
                insert: format!("[${name}]({path})"),
            }
        })
        .collect()
}

/// Codex's own `$name` grammar, minus the environment variable names it never treats as tools.
fn mentionable(name: &str) -> bool {
    const ENV: &[&str] = &[
        "PATH",
        "HOME",
        "USER",
        "SHELL",
        "PWD",
        "TMPDIR",
        "TEMP",
        "TMP",
        "LANG",
        "TERM",
        "XDG_CONFIG_HOME",
    ];
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b':'))
        && !ENV.iter().any(|env| env.eq_ignore_ascii_case(name))
}

#[path = "mapping/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "mapping/messages.rs"]
mod messages;
pub(crate) use messages::array;
pub(crate) use messages::command_text;
pub use messages::image_content;
pub(crate) use messages::input;
pub(crate) use messages::item;
pub(crate) use messages::millis;
pub(crate) use messages::plan_text;
pub(crate) use messages::transcript;
pub use messages::{command_line, recorded_item, user_content};
pub(crate) use messages::{record, worker_title};
pub(crate) use messages::{without_file_hints, words};
#[path = "mapping/tools.rs"]
mod tools;
pub(crate) use tools::diffs;
pub(crate) use tools::locations;
pub(crate) use tools::notice;
pub(crate) use tools::plan_steps;
use tools::*;
pub use tools::{is_child_call, recorded_child_call, recorded_file_change, recorded_image};
