//! Approximate payload bytes while building a history write batch.
use arco_agent_api::{ItemDraft, Transcript};
use arco_proto::{ContentBlock, ItemKind, ToolContent};
use serde_json::Value;

/// Estimated memory of one item besides its text, for `transcript_bytes`.
pub(super) const ITEM_BYTES: usize = 256;

/// Approximate memory of a transcript: a fixed cost per item plus the text it carries. Only
/// string lengths are summed, so the cost grows with the number of fields, not with their size.
pub(super) fn transcript_bytes(transcript: &Transcript) -> usize {
    transcript.items.iter().map(item_bytes).sum()
}

pub(super) fn item_bytes(item: &ItemDraft) -> usize {
    let turn = item.turn_id.as_ref().map_or(0, String::len);
    ITEM_BYTES + item.id.len() + turn + item_text_bytes(&item.kind)
}

fn item_text_bytes(kind: &ItemKind) -> usize {
    match kind {
        ItemKind::UserMessage { content, .. } => content.iter().map(block_bytes).sum(),
        ItemKind::AgentMessage { text, .. } | ItemKind::Reasoning { text, .. } => text.len(),
        ItemKind::ToolCall(call) => {
            let content: usize = call.content.iter().map(tool_content_bytes).sum();
            call.title.len()
                + call.input.as_ref().map_or(0, value_bytes)
                + call.output.as_ref().map_or(0, value_bytes)
                + content
        }
        ItemKind::Plan { entries } => entries.iter().map(|entry| entry.content.len()).sum(),
        ItemKind::Notice { text, detail, .. } => {
            text.len() + detail.as_ref().map_or(0, value_bytes)
        }
        ItemKind::Request(_) | ItemKind::TurnEnd { .. } => 0,
    }
}

fn block_bytes(block: &ContentBlock) -> usize {
    match block {
        ContentBlock::Text { text } => text.len(),
        ContentBlock::Image { data, uri, .. } => {
            data.as_ref().map_or(0, String::len) + uri.as_ref().map_or(0, String::len)
        }
        ContentBlock::File { path, .. } => path.len(),
    }
}

fn tool_content_bytes(content: &ToolContent) -> usize {
    let len = |text: &Option<String>| text.as_ref().map_or(0, String::len);
    match content {
        ToolContent::Text { text } => text.len(),
        ToolContent::Diff {
            path,
            old_text,
            new_text,
            unified,
        } => path.len() + len(old_text) + len(new_text) + len(unified),
        ToolContent::Terminal {
            command,
            cwd,
            output,
            ..
        } => output.len() + len(command) + len(cwd),
        ToolContent::Image { data, .. } => data.len(),
    }
}

fn value_bytes(value: &Value) -> usize {
    match value {
        Value::String(text) => text.len(),
        Value::Array(values) => values.iter().map(value_bytes).sum(),
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| key.len() + value_bytes(value))
            .sum(),
        _ => 8,
    }
}
