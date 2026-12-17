use std::{borrow::Cow, collections::HashSet, io::Read};

use arco_agent_api::{ItemDraft, Transcript, codex_internal_source, codex_web_source};
use arco_proto::{
    ContentBlock, Item, ItemKind, StopReason, ThreadUsage, TokenUsage, ToolCall, ToolContent,
    ToolKind, ToolStatus, rpc::ThreadItemsResult,
};
use arco_store_antigravity::sqlite::open_readonly_cancellable;
use rusqlite::{Connection, OptionalExtension, Row};
use serde_json::json;

use super::*;
use crate::history::record_mark;

fn open_readonly(path: &Path) -> rusqlite::Result<Connection> {
    open_readonly_cancellable(path, arco_agent_api::blocking::cancelled)
}

/// Only the native state table authorizes resuming a thread in another profile.
pub(crate) fn thread_home(roots: &[PathBuf], id: &str) -> Result<Option<PathBuf>> {
    for (index, root) in roots.iter().enumerate() {
        arco_agent_api::blocking::check()?;
        let Some(path) = databases(root)?.state else {
            continue;
        };
        let connection = open_readonly(&path).map_err(internal)?;
        let source = connection
            .query_row("SELECT source FROM threads WHERE id=?1", [id], |row| {
                row.get::<_, String>(0)
            })
            .optional()
            .map_err(internal)?;
        if let Some(source) = source {
            let value = serde_json::from_str(&source).unwrap_or(Value::String(source));
            if !codex_web_source(&value) {
                return Ok((index != 0).then(|| root.clone()));
            }
        }
    }
    Err(internal(
        "Codex could not locate the conversation in its configured profiles",
    ))
}

#[derive(Default)]
struct Databases {
    state: Option<PathBuf>,
    history: Option<PathBuf>,
}

#[derive(serde::Deserialize)]
struct RolloutTimestamp {
    timestamp: Option<String>,
}

mod cache;
pub(crate) use cache::ProjectionCache;

#[derive(serde::Deserialize)]
struct SearchHeader<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow)]
    id: Cow<'a, str>,
    #[serde(borrow, default)]
    text: Cow<'a, str>,
}

#[derive(serde::Deserialize)]
struct UsageEvent {
    r#type: String,
    payload: UsagePayload,
}

#[derive(serde::Deserialize)]
struct UsagePayload {
    r#type: String,
    #[serde(default)]
    info: Value,
    turn_id: Option<String>,
    duration_ms: Option<u64>,
}

// Both history readers already walk the same events. Track one turn alongside
// that pass so reopening a thread never needs a second scan or a wall clock.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct RolloutMeter {
    usage: ThreadUsage,
    previous: Option<u64>,
    active: Option<(String, u64)>,
}

/// Inspect a large command without materializing its escaped log. Unknown shapes,
/// ambiguous lengths, whitespace-only values and unfinished commands take the normal path.
#[derive(serde::Deserialize)]
struct OutputProbe<'a> {
    #[serde(flatten)]
    fields: serde_json::Map<String, Value>,
    #[serde(rename = "aggregatedOutput", borrow)]
    output: &'a serde_json::value::RawValue,
}

#[path = "codex/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "codex/inventory_read.rs"]
mod inventory_read;
pub(super) use inventory_read::inventory;
use inventory_read::*;
#[path = "codex/rollouts.rs"]
mod rollouts;
pub(in crate::history) use rollouts::fallback;
pub(super) use rollouts::rollout_record;
pub(in crate::history) use rollouts::usage;
use rollouts::*;
#[path = "codex/projection.rs"]
mod projection;
pub(in crate::history) use projection::read_tail;
use projection::*;
#[path = "codex/items.rs"]
mod items;
use items::*;
