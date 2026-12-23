//! Mapping of trajectory steps to timeline items. Field numbers are documented in
//! `docs/agents/antigravity-store.md`.

use std::collections::HashMap;

use arco_agent_api::ItemDraft;
use arco_proto::{
    ContentBlock, ItemKind, NoticeLevel, StopReason, ToolCall, ToolContent, ToolKind, ToolLocation,
    ToolStatus,
};
use serde_json::{Map, Value, json};

use crate::{
    util::{base64, file_uri_to_path},
    wire::{Msg, timestamp_ms},
};

pub const STEP_USER_INPUT: i64 = 14;
pub const STEP_PLANNER: i64 = 15;
pub const STEP_EPHEMERAL: i64 = 17;
pub const STEP_COMPACTION: i64 = 23;
pub const STEP_SYSTEM_MESSAGE: i64 = 101;
pub const STEP_TOOL: i64 = 132;

/// Tool names of unknown step types start with this prefix.
pub const UNKNOWN_STEP_PREFIX: &str = "antigravity_step_";

/// Images in tool results above this size (raw bytes) are left out of the transcript.
const TOOL_IMAGE_LIMIT: usize = 256 * 1024;
/// Images the user attached are kept up to this size.
const USER_IMAGE_LIMIT: usize = 8 * 1024 * 1024;
const TITLE_LIMIT: usize = 120;

#[derive(Default)]
pub struct Builder {
    items: Vec<ItemDraft>,
    calls: HashMap<String, usize>,
    turn: Option<String>,
    started_at: Option<i64>,
    turn_end: Option<ItemDraft>,
    started: bool,
    refused: bool,
}

/// What the CLI records on a tool whose permission request was denied.
fn is_refusal(error: Msg<'_>) -> bool {
    [error.text(2), error.text(3)]
        .into_iter()
        .flatten()
        .any(|text| {
            text.starts_with("permission check failed for")
                && text.contains("user denied permission")
        })
}

fn status_of(step_status: i64, failed: bool) -> ToolStatus {
    match step_status {
        _ if failed => ToolStatus::Failed,
        6 | 7 => ToolStatus::Failed,
        0 => ToolStatus::Pending,
        1 | 2 | 4 => ToolStatus::InProgress,
        _ => ToolStatus::Completed,
    }
}

fn kind_of(name: &str) -> ToolKind {
    match name {
        "run_command" => ToolKind::Execute,
        "read_file" | "view_file" | "list_dir" => ToolKind::Read,
        "edit_file" | "write_file" => ToolKind::Edit,
        "search_web" | "grep_search" | "find_by_name" | "search_marketplace" => ToolKind::Search,
        "webview_browser" | "read_url_content" => ToolKind::Fetch,
        "call_mcp_tool" => ToolKind::Mcp,
        "invoke_subagent" | "define_subagent" | "manage_subagents" | "send_message" => {
            ToolKind::Agent
        }
        "update_focus" => ToolKind::Think,
        _ => ToolKind::Other,
    }
}

fn clip(s: &str) -> String {
    let line = s
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    match line.char_indices().nth(TITLE_LIMIT) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line.to_owned(),
    }
}

fn display_path(raw: &str) -> String {
    file_uri_to_path(raw).map_or_else(|| raw.to_owned(), |p| p.display().to_string())
}

fn file_name(raw: &str) -> String {
    let path = display_path(raw);
    path.rsplit(['/', '\\'])
        .find(|s| !s.is_empty())
        .unwrap_or(&path)
        .to_owned()
}

/// The text a tool returned to the model, without the `Created At:` / `Completed At:` header.
fn result_text(raw: &str) -> String {
    let mut rest = raw;
    while let Some(line) = rest.lines().next() {
        if line.starts_with("Created At:") || line.starts_with("Completed At:") {
            rest = rest[line.len()..].strip_prefix('\n').unwrap_or("");
        } else {
            break;
        }
    }
    rest.to_owned()
}

fn arg<'a>(input: Option<&'a Value>, key: &str) -> Option<&'a str> {
    input?.get(key)?.as_str().filter(|s| !s.is_empty())
}

fn parse_args(call: Option<Msg<'_>>, args: Option<Msg<'_>>) -> Option<Value> {
    if let Some(v) = call
        .and_then(|c| c.str(3))
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
    {
        return Some(v);
    }
    let map: Map<String, Value> = args?
        .msgs(1)
        .filter_map(|a| Some((a.str(1)?.to_owned(), Value::String(a.str(2)?.to_owned()))))
        .collect();
    (!map.is_empty()).then_some(Value::Object(map))
}

fn fallback_title(name: &str, input: Option<&Value>) -> String {
    let main = match name {
        "run_command" => arg(input, "CommandLine"),
        "read_file" | "edit_file" | "write_file" => {
            arg(input, "Path").or(arg(input, "AbsolutePath"))
        }
        "view_file" => arg(input, "AbsolutePath"),
        "search_web" => arg(input, "query"),
        "invoke_subagent" => arg(input, "Role").or(arg(input, "Prompt")),
        "call_mcp_tool" => {
            return match (arg(input, "ServerName"), arg(input, "ToolName")) {
                (Some(s), Some(t)) => format!("{s}: {t}"),
                (None, Some(t)) => t.to_owned(),
                _ => name.to_owned(),
            };
        }
        _ => None,
    };
    match main {
        Some(m) if matches!(name, "read_file" | "edit_file" | "write_file" | "view_file") => {
            format!("{name} {}", file_name(m))
        }
        Some(m) => clip(m),
        None => name.to_owned(),
    }
}

fn render_title(render: Msg<'_>) -> Option<String> {
    let verb = render.text(5)?;
    let chip = render.msgs(9).find_map(|c| {
        c.text(1)
            .map(clip)
            .or_else(|| c.msg(2).and_then(|f| f.text(1)).map(file_name))
            .or_else(|| c.msg(4).and_then(|f| f.text(1)).map(file_name))
            .or_else(|| c.msg(5).and_then(|s| s.text(2)).map(clip))
    });
    Some(match chip {
        Some(c) if !c.is_empty() => format!("{verb} {c}"),
        _ => verb.to_owned(),
    })
}

fn image(
    m: Msg<'_>,
    mime: u32,
    data: u32,
    limit: usize,
) -> Option<Result<(String, String), String>> {
    let bytes = m.bytes(data)?;
    let mime = m.text(mime).unwrap_or("image/png").to_owned();
    if bytes.len() > limit {
        return Some(Err(format!(
            "[{mime} image, {} KiB, not shown]",
            bytes.len().div_ceil(1024)
        )));
    }
    Some(Ok((mime, base64(bytes))))
}

fn unified_diff(path: &str, lines: &[(u64, &str)]) -> Option<String> {
    const CONTEXT: usize = 3;
    let changes: Vec<usize> = (0..lines.len()).filter(|&i| lines[i].0 != 3).collect();
    if changes.is_empty() {
        return None;
    }
    let mut numbers = Vec::with_capacity(lines.len());
    let (mut old, mut new) = (1usize, 1usize);
    for (op, _) in lines {
        numbers.push((old, new));
        match op {
            1 => new += 1,
            2 => old += 1,
            _ => {
                old += 1;
                new += 1;
            }
        }
    }
    let mut out = format!("--- {path}\n+++ {path}\n");
    let mut i = 0;
    while i < changes.len() {
        let start = changes[i].saturating_sub(CONTEXT);
        let mut last = changes[i];
        while i + 1 < changes.len() && changes[i + 1] <= last + 2 * CONTEXT + 1 {
            i += 1;
            last = changes[i];
        }
        let end = (last + CONTEXT + 1).min(lines.len());
        let hunk = &lines[start..end];
        let old_count = hunk.iter().filter(|(op, _)| *op != 1).count();
        let new_count = hunk.iter().filter(|(op, _)| *op != 2).count();
        let (old_start, new_start) = numbers[start];
        let old_start = if old_count == 0 {
            old_start - 1
        } else {
            old_start
        };
        let new_start = if new_count == 0 {
            new_start - 1
        } else {
            new_start
        };
        out.push_str(&format!(
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@\n"
        ));
        for (op, text) in hunk {
            out.push(match op {
                1 => '+',
                2 => '-',
                _ => ' ',
            });
            out.push_str(text.trim_end_matches(['\r', '\n']));
            out.push('\n');
        }
        i += 1;
    }
    Some(out)
}

/// The first short readable string inside an unknown message, for a title.
fn first_text(m: Msg<'_>, depth: usize) -> Option<String> {
    for (_, v) in m.fields() {
        let crate::wire::Value::Bytes(b) = v else {
            continue;
        };
        if depth < 4
            && !b.is_empty()
            && Msg(b).is_valid()
            && let Some(t) = first_text(Msg(b), depth + 1)
        {
            return Some(t);
        }
        if let Ok(s) = std::str::from_utf8(b)
            && s.chars().any(char::is_alphabetic)
            && !s.chars().any(|c| c.is_control() && !c.is_whitespace())
        {
            return Some(clip(s));
        }
    }
    None
}

#[path = "steps/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "steps/projection.rs"]
mod projection;
