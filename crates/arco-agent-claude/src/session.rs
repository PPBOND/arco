use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

use arco_agent_api::{
    AgentError, AgentOptions, EventSink, ItemDraft, Result, Session, SessionEvent, WireLog,
    async_trait,
    children::{self, ToolServer},
    output_speed,
    process::{Process, SpawnSpec, Stdout},
};
use arco_proto::{
    ConfigCategory, ConfigChoice, ConfigOption, ContentBlock, InteractionRequest, ItemKind,
    NoticeLevel, PermissionOption, PermissionOptionKind, Question, QuestionChoice, RateLimit,
    RequestBody, RequestResolution, SlashCommand, StopReason, ThreadStatus, ThreadUsage,
    TokenUsage,
    rpc::{ErrorCode, RewindFilesResult},
};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, oneshot};

use crate::{bad_request, events::Timeline, history, io_error, string, uuid};

const DISABLE_CHECKPOINTING: &str = "CLAUDE_CODE_DISABLE_FILE_CHECKPOINTING";
const ENABLE_CHECKPOINTING: &str = "CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING";
const SIDE_CONTROL_PREFIX: &str = "arco-btw:";
const SETTINGS_PREFIX: &str = "arco-settings:";

fn main_wire_line(line: &str) -> bool {
    // Settings responses can include user environment variables.
    if line.contains(SETTINGS_PREFIX) {
        return false;
    }
    if !line.contains(SIDE_CONTROL_PREFIX) {
        return true;
    }
    let Ok(frame) = serde_json::from_str::<Value>(line) else {
        return true;
    };
    ![&frame["request_id"], &frame["response"]["request_id"]]
        .into_iter()
        .filter_map(Value::as_str)
        .any(|id| id.starts_with(SIDE_CONTROL_PREFIX))
}

pub(crate) struct ClaudeSession {
    weak: Weak<Self>,
    id: String,
    process: Process,
    _batch_config: Option<transport::BatchConfig>,
    sink: Mutex<EventSink>,
    state: Mutex<State>,
    writes: AsyncMutex<()>,
}

#[derive(Default)]
struct State {
    timeline: Timeline,
    prompts: VecDeque<String>,
    steered_usage: Option<TokenUsage>,
    steered_ms: Option<u64>,
    interrupted: bool,
    closed: bool,
    close_error: Option<String>,
    controls: HashMap<String, oneshot::Sender<Result<Value>>>,
    permissions: HashMap<String, Permission>,
    initialize: Value,
    model: String,
    mode: String,
    effort: String,
    speed: String,
    ultracode: Option<bool>,
    /// Claude may start child sessions in Arco.
    child_tools: bool,
    commands: Vec<SlashCommand>,
    usage: ThreadUsage,
    last_request: Option<TokenUsage>,
    model_counters: BTreeMap<String, TokenUsage>,
    managed_prompts: HashSet<String>,
    /// The prompts behind the first that Claude takes up between two steps. Those of the user
    /// interrupt the step.
    waiting: HashSet<String>,
    counter_gap: bool,
    request_timing: Option<RequestTiming>,
    output_messages: HashSet<String>,
}

pub(crate) struct Catalogue(State);

struct RequestTiming {
    turn: String,
    started_at: Instant,
    start_tokens: Option<u64>,
    last: Option<(u64, Instant)>,
    valid: bool,
}

fn main_lane(row: &Value) -> bool {
    row["parent_tool_use_id"].is_null() && row["agent_id"].is_null()
}

struct Permission {
    request: InteractionRequest,
    input: Value,
    suggestions: Vec<Value>,
    draft: ItemDraft,
}

pub(crate) enum LaunchMode {
    New,
    Resume,
    Fork {
        source_id: String,
        at_message_id: Option<String>,
    },
}

struct ControlWait<'session> {
    session: &'session ClaudeSession,
    id: String,
}

struct SideControl {
    session: Weak<ClaudeSession>,
    id: String,
    complete: bool,
}

impl Drop for SideControl {
    fn drop(&mut self) {
        if !self.complete
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let session = self.session.clone();
            let id = self.id.clone();
            runtime.spawn(async move {
                if let Some(session) = session.upgrade() {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(3),
                        session.write(json!({
                            "type": "control_cancel_request", "request_id": id,
                        })),
                    )
                    .await;
                }
            });
        }
    }
}

impl Drop for ControlWait<'_> {
    fn drop(&mut self) {
        self.session.state.lock().unwrap().controls.remove(&self.id);
    }
}

fn has_native_side_history(version: &str) -> bool {
    let mut parts = version.split('.');
    let (Some(major), Some(minor), Some(patch)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    match (
        major.parse::<u64>(),
        minor.parse::<u64>(),
        patch.parse::<u64>(),
    ) {
        (Ok(major), Ok(minor), Ok(patch)) => (major, minor, patch) >= (2, 1, 346),
        _ => false,
    }
}

fn control_error(response: &Value) -> AgentError {
    let text = string(response, "error").unwrap_or("Claude rejected the control request");
    let lower = text.to_ascii_lowercase();
    let code = if lower.contains("not logged in") || lower.contains("authentication required") {
        ErrorCode::AuthRequired
    } else {
        ErrorCode::BadRequest
    };
    AgentError::new(code, text)
}

pub(crate) fn prompt_blocks(content: &[ContentBlock]) -> Result<Vec<Value>> {
    if content.is_empty() {
        return Err(bad_request("Claude prompt has no content"));
    }
    content
        .iter()
        .filter(|block| !matches!(block, ContentBlock::File { .. }))
        .map(|block| match block {
            ContentBlock::Text { text } => Ok(json!({"type":"text","text":text})),
            ContentBlock::Image {
                mime_type,
                data: Some(data),
                ..
            } => Ok(json!({
                "type":"image","source":{"type":"base64","media_type":mime_type,"data":data}
            })),
            ContentBlock::Image { uri: Some(uri), .. }
                if uri.starts_with("https://") || uri.starts_with("http://") =>
            {
                Ok(json!({
                    "type":"image","source":{"type":"url","url":uri}
                }))
            }
            ContentBlock::Image { .. } => Err(bad_request(
                "Claude images require base64 data or an HTTP URL",
            )),
            ContentBlock::File { .. } => unreachable!(),
        })
        .collect()
}

fn slash_commands(value: &Value) -> Vec<SlashCommand> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|command| {
            Some(SlashCommand {
                name: string(command, "name")
                    .or_else(|| command.as_str())?
                    .trim_start_matches('/')
                    .into(),
                description: string(command, "description").map(str::to_owned),
                input_hint: string(command, "argumentHint").map(str::to_owned),
            })
        })
        .collect()
}

mod options;
use crate::usage::{accumulate_usage, add_tokens, token_usage};
#[cfg(test)]
use options::model_family;
use options::{choice, default_alias, fast, model_name, named, option, shown_model, ultracode};

#[cfg(test)]
mod tests;

#[path = "session/accounting.rs"]
mod accounting;
#[path = "session/configuration.rs"]
mod configuration;
#[path = "session/permissions.rs"]
mod permissions;
#[path = "session/provider.rs"]
mod provider;
#[path = "session/transport.rs"]
mod transport;
use permissions::*;
