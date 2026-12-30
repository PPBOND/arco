use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use arco_agent_api::{
    AgentError, AgentOptions, EventSink, ItemDraft, Result, Session, SessionEvent, Transcript,
    WireLog, async_trait,
    children::{self, ToolServer},
    jsonrpc::{Error, Id, RemoteError},
    process::SpawnSpec,
};
use arco_proto::{
    ConfigCategory, ConfigOption, ContentBlock, InteractionRequest, ItemKind, NoticeLevel,
    PermissionOptionKind, PlanEntry, PlanStatus, RequestBody, RequestResolution, SlashCommand,
    StopReason, ThreadStatus, ThreadUsage, TokenUsage, ToolStatus, rpc::ErrorCode,
};
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;

use crate::{
    dialect::Dialect,
    interaction::{Interaction, cancelled},
    mapping::{self, array, string},
    wire::{Connection, Reply, agent_error},
};

// A replay keeps instance zero. Live IDs must not alias an older process's
// first live turn in the durable ledger, even on session/resume without replay.
fn live_instance() -> u64 {
    use std::hash::{BuildHasher, RandomState};
    static SEED: std::sync::LazyLock<RandomState> = std::sync::LazyLock::new(RandomState::new);
    static NEXT: AtomicU64 = AtomicU64::new(1);
    loop {
        let id = SEED.hash_one(NEXT.fetch_add(1, Ordering::Relaxed));
        if id != 0 {
            return id;
        }
    }
}
#[test]
fn live_turns_are_nonzero_and_never_reuse_the_replay_instance() {
    let ids = (0..1024).map(|_| live_instance()).collect::<HashSet<_>>();
    assert_eq!(ids.len(), 1024);
    assert!(!ids.contains(&0));
}
const AUTONOMOUS_REPLY_CLOSED_DELAY: Duration = Duration::from_millis(2500);
const AUTONOMOUS_MESSAGE_QUIET_DELAY: Duration = Duration::from_secs(15);
const AUTONOMOUS_TOOL_QUIET_DELAY: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
struct SettleTimings {
    reply_closed: Duration,
    message_quiet: Duration,
    tool_quiet: Duration,
}

impl Default for SettleTimings {
    fn default() -> Self {
        Self {
            reply_closed: AUTONOMOUS_REPLY_CLOSED_DELAY,
            message_quiet: AUTONOMOUS_MESSAGE_QUIET_DELAY,
            tool_quiet: AUTONOMOUS_TOOL_QUIET_DELAY,
        }
    }
}

pub(crate) struct AcpSession {
    pub connection: Arc<Connection>,
    pub id: String,
    pub cwd: PathBuf,
    image: bool,
    steering: bool,
    kiro_steering: bool,
    magpie_history: bool,
    side_question: bool,
    pub can_close: bool,
    /// The agent's own quota command, read again after each turn.
    quota: Option<(Arc<crate::quota::QuotaReader>, SpawnSpec)>,
    outbound: AsyncMutex<()>,
    steer_pending: tokio::sync::Notify,
    responses: AsyncMutex<()>,
    state: Mutex<State>,
    initial_options: OnceLock<AgentOptions>,
    /// Names the tool server that it was started with.
    pub tools: children::PreparedTools,
    log: Arc<WireLog>,
}

#[derive(Default)]
struct State {
    sink: Option<EventSink>,
    replay: Option<Replay>,
    closed: bool,
    detaching: bool,
    awaiting_first_prompt: bool,
    instance: u64,
    counter: u64,
    replay_turn: u64,
    native_replay_turn: Option<String>,
    config: mapping::Config,
    antigravity: bool,
    goose: bool,
    turbo: bool,
    permission_preset: Option<ConfigOption>,
    /// Whether the agent may start child sessions in Arco, if it can take the tools for that.
    child_tools: Option<bool>,
    commands: Vec<SlashCommand>,
    title: Option<String>,
    open: Option<Message>,
    ended_messages: HashMap<String, ItemDraft>,
    tools: HashMap<String, ItemDraft>,
    interactions: HashMap<String, PendingInteraction>,
    turn: Option<Turn>,
    last_end: Option<String>,
    timings: SettleTimings,
    usage: ThreadUsage,
}

fn classify_submission(
    result: std::result::Result<(), Option<i64>>,
    observed: Option<bool>,
) -> arco_agent_api::SubmissionReply {
    use arco_agent_api::SubmissionReply::*;
    match (result, observed) {
        (Ok(()), _) | (Err(Some(-32800)), Some(true)) => Received,
        (Err(Some(-32700 | -32600 | -32601 | -32602 | -32000)), Some(false)) => Rejected,
        _ => Unknown,
    }
}

#[test]
fn correlated_reply_requires_clean_observation_for_rejection() {
    use arco_agent_api::SubmissionReply::*;
    assert_eq!(classify_submission(Ok(()), Some(false)), Received);
    for code in [-32700, -32600, -32601, -32602, -32000] {
        assert_eq!(classify_submission(Err(Some(code)), Some(false)), Rejected);
        assert_eq!(classify_submission(Err(Some(code)), Some(true)), Unknown);
        assert_eq!(classify_submission(Err(Some(code)), None), Unknown);
    }
    assert_eq!(classify_submission(Err(Some(-32800)), Some(true)), Received);
    assert_eq!(classify_submission(Err(Some(-32800)), Some(false)), Unknown);
    assert_eq!(classify_submission(Err(Some(-32603)), Some(false)), Unknown);
}

struct Turn {
    id: String,
    since: Instant,
    pending: usize,
    observed: bool,
    autonomous: bool,
    /// The agent was told to stop it.
    stopping: bool,
    reply_closed: bool,
    settle_gen: u64,
    settle_timer: Option<tokio::sync::watch::Sender<Deadline>>,
    active_tools: HashSet<String>,
    user: Option<Vec<ContentBlock>>,
    user_item_id: Option<String>,
    usage: Option<TokenUsage>,
    steering: Steering,
}

type Deadline = (u64, tokio::time::Instant);

impl Turn {
    // A burst only moves one deadline. Dropping the turn closes its channel.
    fn arm_timer(&mut self, deadline: Deadline) -> Option<tokio::sync::watch::Receiver<Deadline>> {
        if let Some(timer) = &self.settle_timer {
            timer.send_replace(deadline);
            return None;
        }
        let (timer, deadlines) = tokio::sync::watch::channel(deadline);
        self.settle_timer = Some(timer);
        Some(deadlines)
    }

    /// Whether a message can join it. The agent would go on with one that comes after the stop, or
    /// drop it with the turn.
    fn takes_input(&self) -> bool {
        !self.autonomous && !self.stopping
    }
}

#[derive(Default)]
struct Steering {
    queued: HashMap<String, Vec<ContentBlock>>,
    early: Option<HashMap<String, bool>>,
    agy: Option<AgyInput>,
}

struct AgyInput {
    id: String,
    content: Vec<ContentBlock>,
    accepted: Option<tokio::sync::oneshot::Sender<Result<()>>>,
}

#[derive(Default)]
struct Replay {
    transcript: Transcript,
    index: HashMap<String, usize>,
}

struct PendingInteraction {
    wire_id: Id,
    protocol: Interaction,
    draft: ItemDraft,
}

struct Message {
    role: Role,
    native_id: Option<String>,
    draft: ItemDraft,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    User,
    Agent,
    Thought,
}

impl Role {
    fn message_id(self, native_id: &str) -> String {
        let role = match self {
            Self::User => "user",
            Self::Agent => "agent",
            Self::Thought => "thought",
        };
        format!("message:{role}:{native_id}")
    }
}

fn auto_approve_permission_option(request: &InteractionRequest) -> Option<String> {
    if request
        .call_id
        .as_deref()
        .is_some_and(|id| id.starts_with("interaction_"))
    {
        return None;
    }
    let RequestBody::Permission { options } = &request.body else {
        return None;
    };
    options
        .iter()
        .find(|option| option.kind == PermissionOptionKind::AllowOnce)
        .or_else(|| {
            options
                .iter()
                .find(|option| option.kind == PermissionOptionKind::AllowAlways)
        })
        .map(|option| option.id.clone())
}

fn replay_turns(items: Vec<ItemDraft>) -> Vec<ItemDraft> {
    let mut replay = Vec::with_capacity(items.len());
    let mut turn = None::<String>;
    let mut answered = false;
    let mut pending = false;
    for mut item in items {
        if item.turn_id.is_some() {
            replay.push(item);
            continue;
        }
        match &item.kind {
            ItemKind::UserMessage { .. } => {
                if let Some(previous) = turn.filter(|_| answered && !pending) {
                    replay.push(ItemDraft::turn_end(
                        &previous,
                        StopReason::EndTurn,
                        None,
                        None,
                        None,
                    ));
                }
                turn = Some(format!("replay:{}", item.id));
                answered = false;
                pending = false;
            }
            ItemKind::AgentMessage { text, streaming } => {
                answered = !streaming && !text.trim().is_empty();
            }
            ItemKind::Reasoning { .. } => answered = false,
            ItemKind::ToolCall(tool) => {
                answered = false;
                pending |= matches!(
                    tool.status,
                    arco_proto::ToolStatus::Pending | arco_proto::ToolStatus::InProgress
                );
            }
            ItemKind::Request(request) => pending |= request.resolution.is_none(),
            ItemKind::TurnEnd { .. } => answered = false,
            _ => {}
        }
        item.turn_id = item.turn_id.or_else(|| turn.clone());
        replay.push(item);
    }
    replay
}

#[path = "session/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "session/agy.rs"]
mod agy;
#[path = "session/completion.rs"]
mod completion;
#[path = "session/events.rs"]
mod events;
#[path = "session/prompts.rs"]
mod prompts;
#[path = "session/provider.rs"]
mod provider;
use provider::*;
#[path = "session/turns.rs"]
mod turns;
