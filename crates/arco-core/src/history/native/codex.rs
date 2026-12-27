use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
    io::Read,
};

use arco_agent_api::{ItemDraft, Transcript, codex_internal_source, codex_web_source};
use arco_proto::{
    ContentBlock, Item, ItemKind, NoticeLevel, StopReason, ThreadUsage, TokenUsage, ToolCall,
    ToolContent, ToolKind, ToolStatus, rpc::ThreadItemsResult,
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

/// The model and reasoning effort that Codex resumes a conversation with, by option.
pub(crate) fn kept_settings(roots: &[PathBuf], id: &str) -> Result<BTreeMap<String, String>> {
    for root in roots {
        let Some(path) = databases(root)?.state else {
            continue;
        };
        let conn = open_readonly(&path).map_err(internal)?;
        // The other columns can hold whole messages. An older store does not have both of these.
        let both = conn.prepare("SELECT model, reasoning_effort FROM threads WHERE id=?1");
        let one = || conn.prepare("SELECT model FROM threads WHERE id=?1");
        let Ok(mut stmt) = both.or_else(|_| one()) else {
            continue;
        };
        let names = [("model", "model"), ("effort", "reasoning_effort")];
        let kept = stmt
            .query_row([id], |row| {
                Ok(names.map(|(option, name)| (option, column(row, name))))
            })
            .optional()
            .map_err(internal)?;
        if let Some(kept) = kept {
            let kept = kept.into_iter();
            return Ok(kept
                .filter_map(|(option, value)| Some((option.to_owned(), value?)))
                .collect());
        }
    }
    Ok(BTreeMap::new())
}

#[derive(Clone, Default)]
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
mod mail;
use mail::*;
mod resume;
pub(crate) use resume::StoreCache;
use resume::*;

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
    error: Option<serde::de::IgnoredAny>,
}

// Both history readers already walk the same events. Track one turn alongside
// that pass so reopening a thread never needs a second scan or a wall clock.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
struct RolloutMeter {
    usage: ThreadUsage,
    previous: Option<u64>,
    active: Option<(String, u64)>,
}

#[path = "codex/tests.rs"]
#[cfg(test)]
pub(in crate::history) mod tests;

#[path = "codex/inventory_read.rs"]
mod inventory_read;
pub(super) use inventory_read::inventory;
use inventory_read::*;
#[path = "codex/rollouts.rs"]
mod rollouts;
pub(in crate::history) use rollouts::conversation_files;
pub(in crate::history) use rollouts::fallback;
pub(in crate::history) use rollouts::has_tool;
pub(super) use rollouts::rollout_record;
pub(in crate::history) use rollouts::rollout_task;
pub(in crate::history) use rollouts::usage;
use rollouts::*;
#[path = "codex/projection.rs"]
mod projection;
pub(in crate::history) use projection::read_tail;
use projection::*;
#[path = "codex/items.rs"]
mod items;
use items::*;
#[path = "codex/kept.rs"]
mod kept;
#[path = "codex/lineage.rs"]
mod lineage;
#[path = "codex/outline.rs"]
mod outline;
#[path = "codex/start.rs"]
mod start;
pub(in crate::history) use lineage::went_back;
use lineage::*;
use outline::Outlines;
pub(crate) use outline::PageAt;
use start::*;
