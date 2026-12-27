//! Wire contract between the Arco core and its UI clients (desktop webview, browser, phone).
//!
//! Everything here is plain data. TypeScript bindings are generated from these types with
//! `cargo test -p arco-proto` into `apps/web/src/api/bindings`.

use std::{collections::BTreeMap, sync::Arc};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

pub mod conversation;
pub mod rpc;

pub const PROTOCOL_VERSION: u32 = 1;

/// Arco's own option of a new conversation: whether its agent may start child sessions.
pub const CHILD_SESSIONS_OPTION: &str = "arcoChildSessions";
/// Arco's own option for an agent that never asks by itself: what it may do without asking.
pub const ACCESS_OPTION: &str = "access";
/// The tools that Arco adds to such a conversation. Its transcript keeps their names.
pub const START_CHILD_TOOL: &str = "arco_start_child";
pub const READ_CHILD_TOOL: &str = "arco_read_child";
pub const MESSAGE_CHILD_TOOL: &str = "arco_message_child";
pub const STOP_CHILD_TOOL: &str = "arco_stop_child";
pub const LIST_AGENTS_TOOL: &str = "arco_list_agents";
pub const LIST_CHILDREN_TOOL: &str = "arco_list_children";
pub const ARCHIVE_CHILDREN_TOOL: &str = "arco_archive_children";
pub const CHILD_TOOLS: [&str; 7] = [
    START_CHILD_TOOL,
    READ_CHILD_TOOL,
    MESSAGE_CHILD_TOOL,
    STOP_CHILD_TOOL,
    LIST_AGENTS_TOOL,
    LIST_CHILDREN_TOOL,
    ARCHIVE_CHILDREN_TOOL,
];

/// Harnesses that can run several agents, each with a sign-in and conversations of its own.
pub const ACCOUNT_HARNESSES: [&str; 3] = ["claude", "codex", "antigravity"];

/// The harness, that is the program, that an agent runs on. An agent the user added has its
/// harness's name, a dash and 16 hex digits that stand for its folder.
pub fn harness_of(agent_id: &str) -> &str {
    let added = |harness: &&str| {
        let rest = agent_id.strip_prefix(harness);
        rest.and_then(|rest| rest.strip_prefix('-'))
            .is_some_and(|folder| {
                folder.len() == 16
                    && folder
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            })
    };
    ACCOUNT_HARNESSES
        .into_iter()
        .find(added)
        .unwrap_or(agent_id)
}

/// Whether the user added this agent beside the one its harness has by itself.
pub fn is_added_agent(agent_id: &str) -> bool {
    harness_of(agent_id) != agent_id
}

// ---------------------------------------------------------------------------------------------
// Agents
// ---------------------------------------------------------------------------------------------

/// How Arco talks to an agent runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AgentKind {
    /// Claude Code: the `claude` binary driven over its stream-json stdio protocol.
    Claude,
    /// Codex: `codex app-server`.
    Codex,
    /// Any other agent over stdio: the Agent Client Protocol (`agy acp`, `devin acp`, ...), or
    /// Pi's own RPC mode. Older clients reject a kind they do not know, so Pi has none.
    Acp,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AuthState {
    Ok,
    Required,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AuthMethod {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    /// Signed in this way now. Only an agent that keeps several sign-ins side by side says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub signed_in: Option<bool>,
    /// The sign-in takes place in a terminal window that Arco opens on the computer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional = nullable)]
    pub terminal: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgentAuth {
    pub state: AuthState,
    /// Sign-in methods the agent itself offers. Arco never handles credentials.
    pub methods: Vec<AuthMethod>,
    /// Short human label reported by the agent (plan name, account type), if any.
    pub account: Option<String>,
    /// Active non-default model provider or gateway configured in the agent (e.g. `magpie`, `bedrock`, `litellm`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provider: Option<String>,
    /// Sanitized endpoint host or URL (never credentials) when routing through a custom provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub endpoint: Option<String>,
    /// The signed-in account's email, when the agent reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub email: Option<String>,
    /// The agent can remove its sign-in (`agents.signOut`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional = nullable)]
    pub can_sign_out: bool,
    /// Model services that the user connected, and those that only conversations name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional = nullable)]
    pub services: Vec<ServiceInfo>,
}

/// How to talk to a model service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum ModelApi {
    AnthropicMessages,
    OpenaiResponses,
    OpenaiCompletions,
}

/// A model service that an agent reaches by an address and a key instead of a sign-in, such as
/// the user's own gateway. The core keeps the key and shows it to nobody.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct ModelService {
    /// The agent's name for it. Conversations keep it with every reply, so it never changes.
    pub id: String,
    pub name: String,
    pub base_url: String,
    /// Without one, each model's name decides.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub api: Option<ModelApi>,
    /// It takes the key as `Authorization: Bearer` and no other way.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional = nullable)]
    pub bearer: bool,
    pub models: Vec<ServiceModel>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct ServiceModel {
    pub id: String,
    /// In tokens, when the service says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub context_window: Option<u32>,
}

/// A model service as clients show it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct ServiceInfo {
    pub id: String,
    pub name: String,
    /// `None` when only conversations name the service. Another app that runs the agent can have
    /// connected it there.
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub api: Option<ModelApi>,
    pub models: u32,
    /// The agent can use it now.
    pub ready: bool,
    /// Conversations whose newest reply came from it.
    pub conversations: u32,
}

/// A sign-in that an agent's own program is running. Arco passes on what the program asks for and
/// never sees the credentials.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SignIn {
    pub agent_id: String,
    pub method_id: String,
    /// The page to sign in on. The client that asked for the sign-in has opened it already.
    pub url: Option<String>,
    /// To type on that page.
    pub code: Option<String>,
    /// The page may show a code to send back (`agents.sendSignInCode`).
    pub takes_code: bool,
    /// The program asks in a terminal window of its own.
    pub terminal: bool,
    /// Why it ended without a sign-in. A running one has none.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ForkCapabilities {
    /// Agent supports forking from the latest state of a session.
    pub whole: bool,
    /// Agent supports forking from a specific turn id.
    pub at_turn: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct HistoryEditCapabilities {
    pub rollback_conversation: bool,
    pub rewind_files: bool,
    pub preview_rewind_files: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub delete_conversation: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgentCapabilities {
    pub image_input: bool,
    /// A prompt sent while a turn is running steers that turn instead of queueing.
    pub mid_turn_input: bool,
    /// Sessions created outside Arco can be continued.
    pub resume: bool,
    /// The agent can list its own stored sessions.
    pub list_sessions: bool,
    #[serde(default)]
    pub fork: ForkCapabilities,
    #[serde(default)]
    pub history_edit: HistoryEditCapabilities,
    #[serde(default)]
    pub side_question: bool,
    /// `agents.mentions` lists entries of the agent's own catalogue for the composer's `@` menu.
    #[serde(default)]
    pub mention_targets: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgentInfo {
    /// Stable id: `claude`, `codex`, `antigravity`, `devin`, or a user-defined ACP agent id.
    pub id: String,
    pub name: String,
    pub kind: AgentKind,
    pub installed: bool,
    /// Resolved absolute path of the binary Arco will launch.
    pub path: Option<String>,
    /// The folder with the agent's sign-in, settings and conversations, when Arco knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub folder: Option<String>,
    pub version: Option<String>,
    pub auth: AgentAuth,
    pub capabilities: AgentCapabilities,
    /// Why the agent is unusable right now, if it is.
    pub error: Option<String>,
    /// Most recent official rate-limit windows reported by this agent (e.g. 5h / weekly).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional = nullable)]
    pub rate_limits: Vec<RateLimit>,
    /// Unix timestamp (ms) when `rate_limits` were last observed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number | null")]
    pub rate_limits_updated_at: Option<i64>,
    /// Optional label for where `rate_limits` came from when they came from the external feed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rate_limits_source: Option<String>,
    /// True when the core chose the external rate-limit feed over the agent's own reading.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional = nullable)]
    pub rate_limits_external: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ConfigCategory {
    Mode,
    Model,
    ThoughtLevel,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConfigChoice {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
    pub group: Option<String>,
    /// True when this choice relaxes approval or filesystem safeguards (e.g. bypass / full access).
    #[serde(default)]
    pub danger: bool,
}

/// A session setting reported by the agent (model, mode, thinking level, ...). The UI renders
/// these generically; Arco never invents options the agent does not have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConfigOption {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub category: ConfigCategory,
    pub current_value: String,
    pub choices: Vec<ConfigChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SlashCommand {
    pub name: String,
    pub description: Option<String>,
    pub input_hint: Option<String>,
}

/// An entry of the agent's own catalogue, such as a Codex skill, offered by the composer's `@`
/// menu. Choosing it inserts `insert`, written in the agent's own syntax, so the message stays
/// plain text the user can read and edit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MentionTarget {
    pub kind: MentionKind,
    pub name: String,
    pub description: Option<String>,
    pub insert: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MentionKind {
    Skill,
}

// ---------------------------------------------------------------------------------------------
// Projects and threads
// ---------------------------------------------------------------------------------------------

/// A working directory that has threads. Derived from session history plus folders the user added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Project {
    /// Normalized absolute path; also the project id.
    pub path: String,
    pub name: String,
    pub exists: bool,
    pub pinned: bool,
    pub hidden: bool,
    /// The user added this folder by hand, so it stays a project even where Arco would list its
    /// threads as quick chats.
    #[serde(default)]
    pub added: bool,
    pub thread_count: u32,
    #[ts(type = "number | null")]
    pub last_activity_at: Option<i64>,
    /// Human-initiated root thread count (excludes child and internal/automated sessions).
    #[serde(default)]
    pub root_thread_count: u32,
    /// Latest update time among human-initiated root threads in this directory.
    #[serde(default)]
    #[ts(type = "number | null")]
    pub last_root_activity_at: Option<i64>,
}

/// Where a session was created.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ThreadSource {
    #[serde(alias = "verre", alias = "vetro")]
    Arco,
    /// The vendor's desktop app.
    Desktop,
    /// The vendor's interactive terminal UI.
    Cli,
    /// A non-interactive run (`codex exec`, `claude -p`, `agy -p`, `devin -p`), usually another agent.
    Exec,
    Ide,
    Cloud,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ThreadStatus {
    Idle,
    Running,
    /// Blocked on a permission request or a question for the user.
    AwaitingInput,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum LinkConfidence {
    /// The child session id appears in the parent's tool output, or the agent reported the link.
    Exact,
    /// The child's first prompt appears in the parent's command.
    Prompt,
    /// Matched on time window and working directory only.
    Heuristic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadParent {
    pub thread_id: String,
    /// The tool call in the parent that started this session, when known.
    pub call_id: Option<String>,
    pub confidence: LinkConfidence,
    // A separate task the user launched from the parent in Arco.
    #[serde(default)]
    pub delegated: bool,
}

impl ThreadParent {
    pub fn delegated(thread_id: String) -> Self {
        Self {
            thread_id,
            delegated: true,
            call_id: None,
            confidence: LinkConfidence::Exact,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadSummary {
    /// `<agentId>:<nativeId>`.
    pub id: String,
    pub agent_id: String,
    /// The agent's own session id.
    pub native_id: String,
    pub title: String,
    pub preview: Option<String>,
    pub cwd: Option<String>,
    #[ts(type = "number | null")]
    pub created_at: Option<i64>,
    #[ts(type = "number")]
    pub updated_at: i64,
    pub source: ThreadSource,
    /// Raw origin label from the agent's own records (`Codex Desktop`, `codex_exec`, `claude-desktop`, ...).
    pub origin: Option<String>,
    pub status: ThreadStatus,
    /// A native session is currently attached inside Arco.
    pub live: bool,
    /// Sending a message will continue the native session. False means read-only history.
    pub resumable: bool,
    pub parent: Option<ThreadParent>,
    pub child_count: u32,
    pub model: Option<String>,
    pub archived: bool,
    /// Arco-local pin flag; never written to the agent's own store.
    #[serde(default)]
    pub pinned: bool,
    /// Automated or internal background session (e.g. Codex `subAgent*`, blank history projection, unlinked `exec`).
    /// Hidden from the primary sidebar by default unless explicitly requested.
    #[serde(default)]
    pub internal: bool,
    #[serde(default)]
    pub unseen_failure_id: Option<String>,
    /// Direct input eligibility of a runtime-observed worker. Omitted for catalogue-only rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub can_accept_direct_input: Option<bool>,
    /// The parent's session runs this child and alone gives it work. While it works, messages are
    /// passed on to it and it can be stopped. In between nothing can be sent to it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub parent_led: bool,
    /// The agent has given its answer, and only this still runs before the turn is over: a hook of
    /// the user. `status` stays `running`, because a hook can send the agent back to work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub after_answer: Option<String>,
    /// How the last turn ended that Arco ran here, and whether anything has failed since. Arco keeps
    /// this over a restart: for a child session with `parent.delegated` after every turn, and
    /// for any other conversation if the turn failed or was cancelled.
    ///
    /// Without it nobody knows how that turn ended, so an idle `status` does not mean that it went
    /// well. It is absent
    /// - while a turn runs or waits for the user, which `status` says,
    /// - if no turn has ended here since Arco keeps this,
    /// - after the user took that turn back or somebody went on with the conversation outside of
    ///   Arco,
    /// - in a copy of a conversation until it has run one,
    /// - in a conversation that is no such child session, unless something failed there or the turn
    ///   was cancelled, which older versions of Arco did not keep.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_turn: Option<LastTurn>,
}

impl ThreadSummary {
    /// Whether Arco saw something fail here and no turn has begun since. The `status` is
    /// [`ThreadStatus::Error`] for as long as that is so.
    pub fn failed(&self) -> bool {
        let last = self.last_turn.as_ref();
        last.is_some_and(|turn| turn.stop_reason == StopReason::Error || turn.error.is_some())
    }
}

/// The end of a turn as Arco saw it. This goes before what the agent's own history says: many
/// agents keep a turn that failed there like one that went well.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LastTurn {
    /// `end_turn`: the agent was done. `cancelled`: somebody stopped it, or its session or Arco
    /// ended before it did. `max_tokens`: its reply is cut short. `refusal`: the model declined.
    /// `error`: it failed. Where Arco knew of no turn before, that can also be a message that the
    /// agent did not confirm.
    pub stop_reason: StopReason,
    /// When Arco saw that, in milliseconds. After a crash of Arco, when it last saw the turn run.
    #[ts(type = "number")]
    pub ended_at: i64,
    /// What went wrong, as the first line of what was reported. With any other `stop_reason` than
    /// `error` that was after this turn, for example because the agent did not confirm the next
    /// message. Either way the `status` of the thread is `error` until a turn begins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
    /// In a child session that an agent started: the user began this turn, or wrote the message
    /// that was not confirmed, so this is news for them. The parent hears of everything else there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub for_user: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TokenUsage {
    #[ts(type = "number | null")]
    pub input: Option<u64>,
    #[ts(type = "number | null")]
    pub cached_input: Option<u64>,
    #[ts(type = "number | null")]
    pub output: Option<u64>,
    #[ts(type = "number | null")]
    pub reasoning: Option<u64>,
    /// Tokens currently in the model's context, as reported by the agent.
    #[ts(type = "number | null")]
    pub context_used: Option<u64>,
    #[ts(type = "number | null")]
    pub context_window: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum ItemKind {
    UserMessage {
        content: Vec<ContentBlock>,
        /// Set by the core for a message that the user did not write.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        from: Option<MessageSource>,
    },
    AgentMessage {
        /// Markdown.
        text: String,
        streaming: bool,
    },
    Reasoning {
        text: String,
        streaming: bool,
    },
    ToolCall(ToolCall),
    Plan {
        entries: Vec<PlanEntry>,
    },
    Request(InteractionRequest),
    /// Hook output, compaction, warnings and errors that the agent surfaced.
    Notice {
        level: NoticeLevel,
        text: String,
        detail: Option<Value>,
    },
    TurnEnd {
        stop_reason: StopReason,
        usage: Option<TokenUsage>,
        #[ts(type = "number | null")]
        duration_ms: Option<u64>,
    },
}

impl ItemKind {
    /// A message as agents report it. Only the core knows who else than the user wrote one.
    pub fn user(content: Vec<ContentBlock>) -> Self {
        Self::UserMessage {
            content,
            from: None,
        }
    }
}

/// Who wrote a message that reached an agent in the place of the user's words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum MessageSource {
    /// Arco tells the conversation that turns of its child sessions have ended.
    Arco { children: Vec<ChildTurn> },
    /// The agent of the conversation that started this child session.
    Parent { thread_id: String },
}

/// A turn of a child session that ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ChildTurn {
    pub thread_id: String,
    /// Which turn of the child it was, counted from 1, if Arco knows.
    pub turn: Option<u32>,
    pub result: ChildTurnResult,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChildTurnResult {
    Ended,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Item {
    /// Unique within the thread and stable across reloads.
    pub id: String,
    /// Position in the thread; strictly increasing.
    #[ts(type = "number")]
    pub ordinal: u64,
    /// Milliseconds since the Unix epoch.
    #[ts(type = "number | null")]
    pub ts: Option<i64>,
    /// Items produced in response to the same user message share a turn id.
    pub turn_id: Option<String>,
    #[serde(flatten)]
    pub kind: ItemKind,
}

/// Account-level limits the agent reported (five-hour window, weekly window, ...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RateLimit {
    pub label: String,
    pub used_percent: f64,
    #[ts(type = "number | null")]
    pub resets_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadUsage {
    pub last_turn: Option<TokenUsage>,
    pub total: Option<TokenUsage>,
    pub rate_limits: Vec<RateLimit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_speed: Option<OutputSpeed>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct OutputSpeed {
    #[ts(type = "number")]
    pub tokens: u64,
    #[ts(type = "number")]
    pub ms: u64,
    pub approximate: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub basis: Option<OutputSpeedBasis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub elapsed_micros: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum OutputSpeedBasis {
    CounterWindow,
    TurnAverage,
}

impl OutputSpeed {
    pub fn per_second(self) -> Option<f64> {
        let micros = match self.elapsed_micros {
            Some(micros) => micros as f64,
            None => self.ms as f64 * 1000.,
        };
        (self.tokens > 0 && micros > 0.).then_some(self.tokens as f64 * 1_000_000. / micros)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct QueuedMessage {
    pub id: String,
    // Every change of the queue tells clients all of it, so the copies share the pictures. On the
    // wire this is a plain list. A doc comment here would show in the TypeScript bindings.
    pub content: Arc<Vec<ContentBlock>>,
}

#[test]
fn a_queued_message_is_a_plain_list_on_the_wire() {
    let wire = concat!(
        r#"{"id":"q:1","content":[{"type":"text","text":"Look"},"#,
        r#"{"type":"image","mimeType":"image/png","data":"aGk=","uri":null},"#,
        r#"{"type":"file","path":"a.rs","name":null}]}"#
    );
    let message: QueuedMessage = serde_json::from_str(wire).unwrap();
    assert_eq!(message.content.len(), 3);
    assert_eq!(serde_json::to_string(&message).unwrap(), wire);
    // Copies that share their content are still written in full.
    let messages = vec![message.clone(), message];
    let event = serde_json::to_string(&ThreadEvent::Queue { messages }).unwrap();
    let list = [wire, wire].join(",");
    assert_eq!(
        event,
        [r#"{"type":"queue","messages":["#, &list, "]}"].concat()
    );
}

/// Everything about one thread that changes while it is open.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum ThreadEvent {
    ItemAdded {
        item: Item,
    },
    /// Full replacement of an existing item (tool call progress, resolved request, ...).
    ItemUpdated {
        item: Item,
    },
    /// Append to a streaming message, reasoning item, or tool output.
    TextDelta {
        item_id: String,
        delta: String,
    },
    Summary {
        thread: ThreadSummary,
    },
    Options {
        options: Vec<ConfigOption>,
    },
    Commands {
        commands: Vec<SlashCommand>,
    },
    Usage {
        usage: ThreadUsage,
    },
    Queue {
        messages: Vec<QueuedMessage>,
    },
}

/// One line of the raw wire log: exactly what Arco sent to or received from the agent process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RawEntry {
    #[ts(type = "number")]
    pub ts: i64,
    pub direction: RawDirection,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RawDirection {
    /// Arco to agent (stdin).
    Sent,
    /// Agent to Arco (stdout).
    Received,
    /// Agent stderr.
    Stderr,
    /// The command line and environment overrides used to start the process.
    Spawn,
}

mod items;
pub use items::*;
