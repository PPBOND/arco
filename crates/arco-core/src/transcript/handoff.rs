//! Bounded evidence for conversation transfer. Redact before truncation.
use super::budget::item_heap;
use crate::redaction::{redact, safe_log_tail};
use arco_proto::{ContentBlock, Item, ItemKind, ToolCall, ToolContent, ToolKind, ToolStatus};

/// Only project data a handoff can use. Do not clone a terminal transcript, inline image
/// or diff just to throw it away after taking the thread lock.
pub(crate) fn handoff_item(item: &Item) -> Option<Item> {
    let kind = match &item.kind {
        ItemKind::UserMessage { content } => ItemKind::UserMessage {
            content: content
                .iter()
                .map(|block| match block {
                    ContentBlock::Image { mime_type, .. } => ContentBlock::Image {
                        mime_type: mime_type.clone(),
                        data: None,
                        uri: None,
                    },
                    ContentBlock::File { .. } => ContentBlock::File {
                        path: String::new(),
                        name: None,
                    },
                    ContentBlock::Text { text } => ContentBlock::Text {
                        text: bounded_history_text(text),
                    },
                })
                .collect(),
        },
        ItemKind::AgentMessage {
            text,
            streaming: false,
        } => ItemKind::AgentMessage {
            text: bounded_history_text(text),
            streaming: false,
        },
        ItemKind::ToolCall(tool) => ItemKind::ToolCall(project_tool(tool)?),
        ItemKind::Plan { .. }
        | ItemKind::Request(_)
        | ItemKind::TurnEnd { .. }
        | ItemKind::Notice { .. }
            if item_heap(item) <= 65536 =>
        {
            item.kind.clone()
        }
        _ => return None,
    };
    Some(Item {
        id: item.id.clone(),
        ordinal: item.ordinal,
        ts: item.ts,
        turn_id: item.turn_id.clone(),
        kind,
    })
}

fn project_tool(tool: &ToolCall) -> Option<ToolCall> {
    let exit_code = tool
        .output
        .as_ref()
        .and_then(|output| output.get("exitCode").or_else(|| output.get("exit_code")))
        .and_then(serde_json::Value::as_i64);
    let failed = tool.status == ToolStatus::Failed
        || exit_code.is_some_and(|code| code != 0)
        || tool.content.iter().any(
            |block| matches!(block,ToolContent::Terminal{exit_code:Some(code),..} if *code!=0),
        );
    if !failed
        && !matches!(
            tool.kind,
            ToolKind::Execute | ToolKind::Edit | ToolKind::Move | ToolKind::Delete
        )
    {
        return None;
    }
    let input = tool
        .input
        .as_ref()
        .and_then(|value| value["command"].as_str())
        .map(
            |command| serde_json::json!({"command":command.chars().take(4096).collect::<String>()}),
        );
    let output = tool.output.as_ref().map(|value| {
        let error = value
            .get("error")
            .or_else(|| value.get("message"))
            .unwrap_or(value)
            .as_str()
            .map(|text| bounded_output(text).0);
        serde_json::json!({"exitCode":exit_code,"error":error})
    });
    let content = tool.content[tool.content.len().saturating_sub(16)..]
        .iter()
        .filter_map(|block| project_output(block, failed))
        .collect();
    Some(ToolCall {
        call_id: tool.call_id.clone(),
        kind: tool.kind,
        name: tool.name.clone(),
        title: tool.title.chars().take(2048).collect(),
        status: tool.status,
        input,
        output,
        content,
        locations: tool.locations.iter().take(8).cloned().collect(),
        child_thread_ids: Vec::new(),
    })
}

fn project_output(block: &ToolContent, failed: bool) -> Option<ToolContent> {
    match block {
        ToolContent::Terminal {
            command,
            cwd: _,
            output,
            output_deferred,
            exit_code,
        } => {
            let (tail, partial) = if failed {
                bounded_output(output)
            } else {
                (String::new(), false)
            };
            Some(ToolContent::Terminal {
                command: command.as_deref().map(|v| v.chars().take(4096).collect()),
                cwd: None,
                output: tail,
                output_deferred: if partial {
                    Some(true)
                } else {
                    *output_deferred
                },
                exit_code: *exit_code,
            })
        }
        ToolContent::Text { text } if failed => Some(ToolContent::Text {
            text: bounded_output(text).0,
        }),
        _ => None,
    }
}

fn bounded_output(text: &str) -> (String, bool) {
    (safe_log_tail(text, 4096), text.len() > 4096)
}

fn bounded_history_text(text: &str) -> String {
    if text.len() <= 65536 {
        return text.to_owned();
    }
    // Keep the exact bytes until Core can compare the recorded prefix digest.
    if arco_proto::conversation::has_header(text) && text.len() <= 1024 * 1024 {
        return text.to_owned();
    }
    // A giant single-line historical message may still contain a goal at
    // either end. Redact complete tokens before cutting the historical copy.
    if text.len() > 1024 * 1024 {
        return "[… oversized history omitted …]".into();
    }
    let clean = redact(text);
    let n = clean.len();
    if n <= 65536 {
        return clean.into_owned();
    }
    format!(
        "{}\n[… oversized history omitted …]\n{}",
        &clean[..clean.floor_char_boundary(32000)],
        &clean[clean.ceil_char_boundary(n - 32000)..]
    )
}

pub(crate) fn project_handoff(items: &[Item], limit: usize, early: bool) -> (Vec<Item>, bool) {
    let start = items.len().saturating_sub(limit);
    let mut out = Vec::new();
    let mut left = if early { 1024 * 1024 } else { 128 * 1024 };
    let mut partial = start > 0;
    // Sample a bounded prefix only if directly addressable, then newest-first.
    for i in (0..start.min(if early { 128 } else { 0 }))
        .filter(|i| matches!(items[*i].kind, ItemKind::UserMessage { .. }))
        .take(4)
        .chain((start..items.len()).rev())
    {
        if let Some(item) = handoff_item(&items[i]) {
            let size = item_heap(&item) + std::mem::size_of::<Item>();
            if size > left {
                partial = true;
                continue;
            }
            left -= size;
            out.push(item);
        }
    }
    out.sort_by_key(|i| i.ordinal);
    (out, partial)
}
