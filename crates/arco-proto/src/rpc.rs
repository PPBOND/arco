//! Envelopes, methods and events of the UI protocol.
//!
//! Transport: one WebSocket at `/api/ws`, JSON text frames.
//! - client -> server: [`RpcRequest`]
//! - server -> client: [`RpcResponse`] (has `id`) or [`ServerEvent`] (has `event`)
//!
//! The method catalogue lives in `docs/API.md`; parameter and result types are below.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::*;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RpcRequest {
    #[ts(type = "number")]
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ErrorCode {
    BadRequest,
    Unauthorized,
    NotFound,
    /// The agent binary is missing or failed to start.
    AgentUnavailable,
    /// The agent needs the user to sign in first.
    AuthRequired,
    /// The thread is read-only history that the agent cannot continue.
    NotResumable,
    Busy,
    /// Processes started by the thread are still running; retry with `force` to end them.
    BackgroundWork,
    DeliveryUnknown,
    ResponseTooLarge,
    HistoryChanged,
    Internal,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RpcError {
    pub code: ErrorCode,
    pub message: String,
}

/// Exactly one of `result` and `error` is present.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct RpcResponse {
    #[ts(type = "number")]
    pub id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "event", content = "data", rename_all_fields = "camelCase")]
#[ts(export)]
#[allow(clippy::large_enum_variant)]
pub enum ServerEvent {
    #[serde(rename = "app.resync")]
    AppResync {},
    /// Sent only for threads this connection opened. `seq` increases by one per thread.
    #[serde(rename = "thread.event")]
    Thread {
        thread_id: String,
        #[ts(type = "number")]
        seq: u64,
        event: ThreadEvent,
    },
    #[serde(rename = "thread.completed")]
    ThreadCompleted { thread: ThreadSummary },
    #[serde(rename = "threads.upserted")]
    ThreadsUpserted { threads: Vec<ThreadSummary> },
    #[serde(rename = "threads.removed")]
    ThreadsRemoved { thread_ids: Vec<String> },
    #[serde(rename = "agents.updated")]
    AgentsUpdated { agents: Vec<AgentInfo> },
    #[serde(rename = "agents.changed")]
    AgentChanged { agent: AgentInfo },
    #[serde(rename = "projects.updated")]
    ProjectsUpdated { projects: Vec<Project> },
    /// Background history indexing progress for one agent.
    #[serde(rename = "index.progress")]
    IndexProgress {
        agent_id: String,
        scanned: u32,
        total: u32,
        done: bool,
    },
    #[serde(rename = "remote.updated")]
    RemoteUpdated { status: RemoteStatus },
    /// A workflow run changed. Sent to connections that may see its project.
    #[serde(rename = "workflows.updated")]
    WorkflowUpdated { run: WorkflowRun },
    /// Local desktop shell request to focus a specific thread (e.g. notification click).
    #[serde(rename = "app.navigate")]
    AppNavigate { thread_id: String },
    /// Download and install progress for the on-demand local voice engine.
    #[serde(rename = "voice.progress")]
    VoiceProgress {
        stage: String,
        #[ts(type = "number")]
        downloaded_bytes: u64,
        #[ts(type = "number")]
        total_bytes: u64,
        done: bool,
        error: Option<String>,
    },
    /// Download and install progress for in-app desktop updates.
    #[serde(rename = "update.progress")]
    UpdateProgress {
        stage: String,
        #[ts(type = "number")]
        downloaded_bytes: u64,
        #[ts(type = "number | null")]
        total_bytes: Option<u64>,
        done: bool,
        error: Option<String>,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Empty {}

// --- app ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct HelloParams {
    pub client_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub device_platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub device_model: Option<String>,
    pub protocol_version: u32,
    /// The session string from `POST /api/auth/local` or `/api/auth/pair`. A connection can call nothing
    /// else until a hello with a valid session succeeded.
    pub session: Option<String>,
}

/// Body of a successful `POST /api/auth/local` or `POST /api/auth/pair`. The client keeps `session` in
/// origin-scoped storage and presents it in `app.hello` and as `Authorization: Bearer` on HTTP calls.
/// Arco sets no cookies.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AuthSession {
    pub session: String,
    pub remote_client: bool,
}

/// UI preferences of the calling device (theme, language, layout). Opaque to the core.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Prefs {
    pub prefs: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AppInfo {
    #[serde(default)]
    pub relay_actions_v1: bool,
    pub version: String,
    pub protocol_version: u32,
    /// `windows`, `macos` or `linux`: the machine the core runs on.
    pub platform: String,
    pub hostname: String,
    pub home_dir: String,
    /// Arco's only writable location.
    pub data_dir: String,
    /// This connection comes from another device.
    pub remote_client: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub available: bool,
    pub can_auto_install: bool,
    pub release_url: Option<String>,
    pub notes: Option<String>,
    pub published_at: Option<String>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UpdateInstallParams {
    #[serde(default)]
    #[ts(optional)]
    pub force: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UpdateInstallResult {
    pub restarting: bool,
    pub opened_external: bool,
}

// --- agents ------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgentsResult {
    pub agents: Vec<AgentInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AuthenticateParams {
    pub agent_id: String,
    pub method_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct AgentOptionsParams {
    pub agent_id: String,
    pub cwd: Option<String>,
    /// Choices already made in the new-thread form (option id to value). Dependent options, such as the
    /// thinking levels of the chosen model, are returned for these choices.
    pub selected: Option<BTreeMap<String, String>>,
    /// The user explicitly asked to load options from the agent. Only then may an agent that reports its
    /// options per session create one; that session is used for the thread the user starts next.
    pub prepare: Option<bool>,
}

/// What the user needs to finish a sign-in that continues outside Arco (device-code flows).
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AuthenticateResult {
    pub message: Option<String>,
    pub url: Option<String>,
    pub code: Option<String>,
}

/// What a new thread of this agent would start with. Comes from the agent, possibly cached.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgentOptionsResult {
    pub options: Vec<ConfigOption>,
    pub commands: Vec<SlashCommand>,
    /// Nothing is cached yet and this agent only reports options from a session. The UI offers an explicit
    /// "load options" action (`prepare`) and otherwise starts the thread with the agent's defaults.
    #[serde(default)]
    pub needs_session: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgentMentionsParams {
    pub agent_id: String,
    pub cwd: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgentMentionsResult {
    pub targets: Vec<MentionTarget>,
}

// --- projects ----------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProjectsResult {
    pub projects: Vec<Project>,
}

#[derive(Debug, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProjectArchiveResult {
    pub archived_count: u32,
    #[serde(default)]
    pub archived_thread_ids: Vec<String>,
}

/// Parameters for `projects.add`, `projects.remove`, and `projects.archiveThreads`.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProjectAddParams {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct ProjectUpdateParams {
    pub path: String,
    pub name: Option<String>,
    pub pinned: Option<bool>,
    pub hidden: Option<bool>,
}

#[path = "rpc/threads.rs"]
mod threads;
pub use threads::*;
#[path = "rpc/workspace.rs"]
mod workspace;
pub use workspace::*;
#[path = "rpc/history.rs"]
mod history;
pub use history::*;
#[path = "rpc/settings.rs"]
mod settings;
pub use settings::*;
#[path = "rpc/workflows.rs"]
mod workflows;
pub use workflows::*;
