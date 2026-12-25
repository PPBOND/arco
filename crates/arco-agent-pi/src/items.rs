//! Pi's messages and tool calls as Arco items. Live events and stored sessions go through the
//! same mapping and get the same ids, so a conversation looks the same after it is read again.

use std::collections::{HashMap, HashSet};

use arco_agent_api::ItemDraft;
use arco_proto::{
    ContentBlock, ItemKind, NoticeLevel, TokenUsage, ToolCall, ToolContent, ToolKind, ToolLocation,
    ToolStatus,
};
use serde_json::Value;

use crate::string;

/// Pi names neither its messages nor their parts while they stream. Its time stamps are the same
/// in the stream and in the session file.
pub(crate) fn stamp(message: &Value) -> i64 {
    message["timestamp"].as_i64().unwrap_or_default()
}

pub(crate) fn user_id(message: &Value) -> String {
    format!("user:{}", stamp(message))
}

pub(crate) fn part_id(message: i64, index: usize) -> String {
    format!("reply:{message}:{index}")
}

/// Text and pictures of a message, whose content can also be plain text.
pub(crate) fn content(value: &Value) -> Vec<ContentBlock> {
    if let Some(text) = value.as_str() {
        return if text.is_empty() {
            Vec::new()
        } else {
            vec![ContentBlock::Text { text: text.into() }]
        };
    }
    let blocks = value.as_array().into_iter().flatten();
    blocks
        .filter_map(|block| match string(block, "type")? {
            "text" => Some(ContentBlock::Text {
                text: string(block, "text")?.into(),
            }),
            "image" => Some(ContentBlock::Image {
                mime_type: string(block, "mimeType").unwrap_or("image/png").into(),
                data: Some(string(block, "data")?.into()),
                uri: None,
            }),
            _ => None,
        })
        .collect()
}

pub(crate) fn text_of(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return text.into();
    }
    let blocks = value.as_array().into_iter().flatten();
    let texts: Vec<_> = blocks.filter_map(|block| string(block, "text")).collect();
    texts.join("\n")
}

/// Cache reads and writes are part of the input in Arco.
pub(crate) fn token_usage(usage: &Value) -> TokenUsage {
    let number = |key: &str| usage[key].as_u64();
    let input = ["input", "cacheRead", "cacheWrite"]
        .into_iter()
        .filter_map(number)
        .reduce(u64::saturating_add);
    TokenUsage {
        input,
        cached_input: number("cacheRead"),
        output: number("output"),
        reasoning: number("reasoning"),
        ..TokenUsage::default()
    }
}

pub(crate) fn add_usage(total: &mut TokenUsage, more: &TokenUsage) {
    let add = |total: &mut Option<u64>, more: Option<u64>| {
        *total = match (*total, more) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            (a, b) => a.or(b),
        };
    };
    add(&mut total.input, more.input);
    add(&mut total.cached_input, more.cached_input);
    add(&mut total.output, more.output);
    add(&mut total.reasoning, more.reasoning);
}

/// How much of the model's context the reply filled, itself included.
pub(crate) fn context_used(usage: &Value) -> Option<u64> {
    let total = usage["totalTokens"].as_u64().filter(|total| *total > 0);
    total.or_else(|| {
        let usage = token_usage(usage);
        Some(usage.input? + usage.output.unwrap_or_default()).filter(|total| *total > 0)
    })
}

pub(crate) fn notice(
    id: String,
    ts: Option<i64>,
    turn: Option<&str>,
    level: NoticeLevel,
    text: impl Into<String>,
    detail: Option<Value>,
) -> ItemDraft {
    ItemDraft {
        id,
        ts,
        turn_id: turn.map(str::to_owned),
        kind: ItemKind::Notice {
            level,
            text: text.into(),
            detail,
        },
    }
}

pub(crate) const COMPACTED: &str = "Pi compacted the conversation";

fn tool_kind(name: &str) -> ToolKind {
    match name {
        "read" | "ls" => ToolKind::Read,
        "write" | "edit" => ToolKind::Edit,
        "grep" | "find" | "tool_search" | "web_search" => ToolKind::Search,
        "bash" => ToolKind::Execute,
        "web_fetch" | "fetch" => ToolKind::Fetch,
        "agent" | "subagent" | "task" => ToolKind::Agent,
        _ if name.starts_with("mcp__") => ToolKind::Mcp,
        _ => ToolKind::Other,
    }
}

fn first_line(text: &str) -> String {
    let line = text.trim().lines().next().unwrap_or_default();
    line.chars().take(200).collect()
}

fn call_title(name: &str, input: &Value) -> String {
    let key = match name {
        "bash" => "command",
        "read" | "ls" | "write" | "edit" => "path",
        "grep" | "find" => "pattern",
        "tool_search" | "web_search" => "query",
        "web_fetch" | "fetch" => "url",
        _ => return name.into(),
    };
    let title = first_line(string(input, key).unwrap_or_default());
    if title.is_empty() { name.into() } else { title }
}

/// What the call itself already shows, before Pi reports a result.
fn call_content(name: &str, input: &Value) -> Vec<ToolContent> {
    match name {
        "bash" => vec![ToolContent::Terminal {
            command: string(input, "command").map(str::to_owned),
            cwd: None,
            output: String::new(),
            output_deferred: None,
            exit_code: None,
        }],
        "write" => match (string(input, "path"), string(input, "content")) {
            (Some(path), Some(text)) => vec![ToolContent::Diff {
                path: path.into(),
                old_text: None,
                new_text: Some(text.into()),
                unified: None,
            }],
            _ => Vec::new(),
        },
        "edit" => {
            let path = string(input, "path").unwrap_or_default();
            let edits = input["edits"].as_array().into_iter().flatten();
            edits
                .filter_map(|edit| {
                    Some(ToolContent::Diff {
                        path: path.into(),
                        old_text: Some(string(edit, "oldText")?.into()),
                        new_text: Some(string(edit, "newText")?.into()),
                        unified: None,
                    })
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Pi ends the output of a failed command with its exit code.
fn exit_code(output: &str) -> Option<i32> {
    let tail = output.trim_end().lines().next_back()?;
    let code = tail.strip_prefix("Command exited with code ")?;
    code.trim_end_matches('.').parse().ok()
}

fn result_content(name: &str, input: &Value, result: &Value, failed: bool) -> Vec<ToolContent> {
    let blocks = content(&result["content"]);
    let text = text_of(&result["content"]);
    match name {
        "bash" => {
            return vec![ToolContent::Terminal {
                command: string(input, "command").map(str::to_owned),
                cwd: None,
                exit_code: exit_code(&text).or((!failed).then_some(0)),
                output: text,
                output_deferred: None,
            }];
        }
        // The files' own change says more than Pi's "Successfully replaced 1 block(s)".
        "write" | "edit" if !failed => {
            let patch = string(&result["details"], "patch");
            if let (Some(patch), Some(path)) = (patch, string(input, "path")) {
                return vec![ToolContent::Diff {
                    path: path.into(),
                    old_text: None,
                    new_text: None,
                    unified: Some(patch.into()),
                }];
            }
            return call_content(name, input);
        }
        _ => {}
    }
    blocks
        .into_iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(ToolContent::Text { text }),
            ContentBlock::Image {
                mime_type,
                data: Some(data),
                ..
            } => Some(ToolContent::Image { mime_type, data }),
            _ => None,
        })
        .collect()
}

#[derive(Clone)]
struct Call {
    draft: ItemDraft,
    settled: bool,
}

impl Call {
    fn tool(&mut self) -> &mut ToolCall {
        let ItemKind::ToolCall(tool) = &mut self.draft.kind else {
            unreachable!("a call is a tool item");
        };
        tool
    }
}

/// What a running tool added to its output.
pub(crate) enum Progress {
    Text { item_id: String, delta: String },
    Item(Box<ItemDraft>),
}

/// The tool calls of a conversation, by Pi's id for them.
#[derive(Clone, Default)]
pub(crate) struct Calls {
    open: HashMap<String, Call>,
    /// Some providers count their calls from zero in every reply.
    used: HashSet<String>,
}

impl Calls {
    pub fn pending(&self, id: &str) -> bool {
        self.open.get(id).is_some_and(|call| !call.settled)
    }

    pub fn running(&self) -> impl Iterator<Item = &ItemDraft> {
        let running = self.open.values().filter(|call| !call.settled);
        running.map(|call| &call.draft)
    }

    /// Drops the calls that have a result. An id that comes again is not told apart afterwards.
    pub fn forget_settled(&mut self) {
        self.open.retain(|_, call| !call.settled);
        self.open.shrink_to_fit();
        self.used = HashSet::new();
    }

    /// A call as Pi's model wrote it. Its id leads to the item that later reports update.
    pub fn open(
        &mut self,
        id: &str,
        name: &str,
        input: Option<&Value>,
        message: i64,
        turn: Option<&str>,
        status: ToolStatus,
    ) -> ItemDraft {
        if let Some(call) = self.open.get_mut(id).filter(|call| !call.settled) {
            let tool = call.tool();
            tool.status = status;
            if let Some(input) = input {
                tool.title = call_title(name, input);
                tool.content = call_content(name, input);
                tool.locations = locations(input);
                tool.input = Some(input.clone());
            }
            return call.draft.clone();
        }
        let mut item = format!("tool:{id}");
        if !self.used.insert(item.clone()) {
            item = format!("tool:{id}:{message}");
            self.used.insert(item.clone());
        }
        let blank = Value::Null;
        let shown = input.unwrap_or(&blank);
        let draft = ItemDraft {
            id: item,
            ts: (message > 0).then_some(message),
            turn_id: turn.map(str::to_owned),
            kind: ItemKind::ToolCall(ToolCall {
                call_id: id.into(),
                kind: tool_kind(name),
                name: Some(name.into()),
                title: call_title(name, shown),
                status,
                input: input.cloned(),
                output: None,
                content: call_content(name, shown),
                locations: locations(shown),
                child_thread_ids: Vec::new(),
            }),
        };
        self.open.insert(
            id.into(),
            Call {
                draft: draft.clone(),
                settled: false,
            },
        );
        draft
    }

    /// The output so far of a call that still runs. Pi sends the whole of it each time.
    pub fn progress(&mut self, id: &str, partial: &Value) -> Option<Progress> {
        let call = self.open.get_mut(id).filter(|call| !call.settled)?;
        let item_id = call.draft.id.clone();
        let text = text_of(&partial["content"]);
        let tool = call.tool();
        let shown = match tool.content.first_mut() {
            Some(ToolContent::Terminal { output, .. }) => output,
            Some(ToolContent::Text { text }) => text,
            None if !text.is_empty() => {
                tool.content = vec![ToolContent::Text { text }];
                return Some(Progress::Item(Box::new(call.draft.clone())));
            }
            _ => return None,
        };
        let delta = text.strip_prefix(shown.as_str()).map(str::to_owned);
        *shown = text;
        match delta {
            Some(delta) if delta.is_empty() => None,
            Some(delta) => Some(Progress::Text { item_id, delta }),
            None => Some(Progress::Item(Box::new(call.draft.clone()))),
        }
    }

    /// The result of a call, as `tool_execution_end` or a stored `toolResult` gives it.
    pub fn settle(&mut self, id: &str, result: &Value, failed: bool) -> Option<ItemDraft> {
        let call = self.open.get_mut(id)?;
        call.settled = true;
        let tool = call.tool();
        let name = tool.name.clone().unwrap_or_default();
        let input = tool.input.clone().unwrap_or_default();
        tool.status = if failed {
            ToolStatus::Failed
        } else {
            ToolStatus::Completed
        };
        tool.content = result_content(&name, &input, result, failed);
        Some(call.draft.clone())
    }

    /// The calls that end with their turn and never got a result.
    pub fn abandon(&mut self) -> Vec<ItemDraft> {
        let mut left: Vec<_> = self
            .open
            .values_mut()
            .filter(|call| !call.settled)
            .map(|call| {
                call.settled = true;
                call.tool().status = ToolStatus::Cancelled;
                call.draft.clone()
            })
            .collect();
        left.sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.id.cmp(&b.id)));
        left
    }
}

fn locations(input: &Value) -> Vec<ToolLocation> {
    let Some(path) = string(input, "path") else {
        return Vec::new();
    };
    vec![ToolLocation {
        path: path.into(),
        line: input["offset"]
            .as_u64()
            .and_then(|line| u32::try_from(line).ok()),
    }]
}

/// The finished text, thoughts and calls of a reply.
pub(crate) fn reply(message: &Value, turn: Option<&str>, calls: &mut Calls) -> Vec<ItemDraft> {
    let ts = stamp(message);
    let mut items = Vec::new();
    let blocks = message["content"].as_array().into_iter().flatten();
    for (index, block) in blocks.enumerate() {
        let (text, thought) = match string(block, "type") {
            Some("text") => (string(block, "text").unwrap_or_default(), false),
            Some("thinking") => (string(block, "thinking").unwrap_or_default(), true),
            Some("toolCall") => {
                if let (Some(id), Some(name)) = (string(block, "id"), string(block, "name")) {
                    let input = Some(&block["arguments"]);
                    let status = ToolStatus::InProgress;
                    items.push(calls.open(id, name, input, ts, turn, status));
                }
                continue;
            }
            _ => continue,
        };
        if text.trim().is_empty() {
            continue;
        }
        let text = text.to_owned();
        items.push(ItemDraft {
            id: part_id(ts, index),
            ts: Some(ts),
            turn_id: turn.map(str::to_owned),
            kind: if thought {
                ItemKind::Reasoning {
                    text,
                    streaming: false,
                }
            } else {
                ItemKind::AgentMessage {
                    text,
                    streaming: false,
                }
            },
        });
    }
    items
}
