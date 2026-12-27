use std::{
    borrow::Cow,
    collections::{HashMap, HashSet, VecDeque},
};

use arco_agent_api::{ItemDraft, SessionEvent};
use arco_proto::{
    ContentBlock, ItemKind, NoticeLevel, StopReason, ToolCall, ToolContent, ToolKind, ToolLocation,
    ToolStatus,
};
use serde_json::{Map, Value, json};

use crate::string;

#[derive(Clone, Default)]
pub(crate) struct Timeline {
    pub turn: Option<String>,
    last_assistant_uuid: Option<String>,
    last_assistant_ts: Option<i64>,
    historical: bool,
    notice_sequence: usize,
    calls: HashMap<String, Call>,
    streams: HashMap<Option<String>, Stream>,
    /// Some child wrote text that the snapshot of its call does not show yet.
    text_waits: bool,
    message_indices: HashMap<String, usize>,
    users: HashSet<String>,
    interrupted: bool,
    /// Background task ids and the calls that started them.
    tasks: HashMap<String, String>,
    #[cfg(test)]
    history_materialized: (usize, usize),
    #[cfg(test)]
    ancestry_visits: usize,
}

#[derive(Clone)]
struct Call {
    draft: ItemDraft,
    parent: Option<String>,
    output: Option<Value>,
    children: Vec<ItemDraft>,
    positions: HashMap<String, usize>,
    background: bool,
    /// A task outcome reported before the call's own result.
    outcome: Option<Outcome>,
}

#[derive(Clone, Copy)]
struct Outcome {
    status: ToolStatus,
    exit_code: Option<i32>,
}

#[derive(Clone, Default)]
struct Stream {
    message: String,
    blocks: HashMap<usize, StreamBlock>,
}

#[derive(Clone)]
struct StreamBlock {
    draft: ItemDraft,
    emitted: bool,
    /// How many bytes of the text of a child the last snapshot of its call holds.
    shown: usize,
}

#[cfg(test)]
#[path = "events_tests.rs"]
mod tests;

pub(crate) enum InjectedUser {
    Task(String),
    Stdout(String),
    Interrupted,
    Silent,
}

#[path = "events/calls.rs"]
mod calls;
#[path = "events/classification.rs"]
mod classification;
#[path = "events/messages.rs"]
mod messages;
#[path = "events/notices.rs"]
mod notices;
pub(crate) use classification::injected_user;
pub(crate) use classification::iso_millis;
pub(crate) use classification::synthetic_user;
pub(crate) use classification::timestamp;
pub(crate) use classification::user_content;
use classification::*;
