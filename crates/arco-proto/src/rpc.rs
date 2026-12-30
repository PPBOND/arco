//! Envelopes, methods and events of the UI protocol.
//!
//! Transport: one WebSocket at `/api/ws`, JSON text frames.
//! - client -> server: [`RpcRequest`]
//! - server -> client: [`RpcResponse`] (has `id`) or [`ServerEvent`] (has `event`)
//!
//! The method catalogue lives in `docs/API.md`; parameter and result types are below.

use std::{collections::BTreeMap, path::PathBuf};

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
    /// A sign-in began, asks for something else, failed (`error`) or is over (`null`).
    #[serde(rename = "agents.signIn")]
    SignInChanged {
        agent_id: String,
        sign_in: Option<SignIn>,
    },
    #[serde(rename = "harnesses.updated")]
    HarnessesUpdated { harnesses: Vec<HarnessInfo> },
    /// The settings changed, whichever client did it. It says no more, because they hold the values
    /// of environment variables, and `settings.get` has them.
    #[serde(rename = "settings.changed")]
    SettingsChanged {},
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
    /// The client reads replies and events in raw deflate. Only a relay sends them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub deflate: Option<bool>,
    /// A second connection of the same device, for content alone. A reply holds up everything after
    /// it on its connection, so pictures, files and older pages can travel beside the main one. The
    /// host sends it no events and answers only [`reads_content`] methods and `app.ping`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub content_only: Option<bool>,
    /// The client passes over events it does not know, so the host may send it newer ones. Without
    /// this a relay leaves out `agents.signIn`, `harnesses.updated` and `settings.changed`, on which
    /// older clients give up the connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub new_events: Option<bool>,
    /// The session string from `POST /api/auth/local` or `/api/auth/pair`. A connection can call nothing
    /// else until a hello with a valid session succeeded.
    pub session: Option<String>,
    /// This client behind a relay shows only the title and state of a tool. Its input and output are
    /// left out of pages and events, which keep their IDs and sequence numbers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tool_summaries: Option<bool>,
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
    /// A paired device may do everything that the desktop may. Older hosts leave this out and keep
    /// some actions to their own desktop.
    #[serde(default)]
    pub full_access: bool,
    /// The host takes a second connection with `contentOnly`.
    #[serde(default)]
    pub content_connections: bool,
}

/// The methods that only read content which can be large. None changes anything or depends on the
/// connection it arrives on, so a client may send them on one with `contentOnly`, and send them again
/// on its main one when that fails.
pub fn reads_content(method: &str) -> bool {
    matches!(
        method,
        "threads.items"
            | "threads.raw"
            | "threads.readImage"
            | "workspace.downloadFile"
            | "workspace.gitCommitDiff"
            | "workspace.gitDiff"
            | "workspace.gitReview"
            | "workspace.gitReviewContext"
            | "workspace.readAsset"
            | "workspace.readFile"
    )
}

/// `app.launchAtLogin`: whether Arco starts in the background once the host's user signs in there.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct LaunchAtLoginParams {
    /// Changes it first.
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LaunchAtLoginResult {
    /// `None` when Arco runs there without its desktop, which is what would start.
    pub enabled: Option<bool>,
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
    /// The user agreed that running work stops. From a paired device this is also the answer to
    /// the question about the restart, which the host then does not ask on its own screen.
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
    /// Sign-ins under way, for clients on the computer itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional = nullable)]
    pub sign_ins: Vec<SignIn>,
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
    /// An existing thread that the options are for. Its own values are then current, not the ones for
    /// new threads. One is empty when only the agent knows it. Older hosts ignore this.
    pub thread_id: Option<String>,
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

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SignInCodeParams {
    pub agent_id: String,
    /// What the sign-in page showed. It goes to the agent's program and nowhere else.
    pub code: String,
}

/// Connects an agent to a model service, or changes one that is connected. Arco first asks the
/// service for its models. Without `Debug`, so that the key cannot end up in a log.
#[derive(Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConnectServiceParams {
    pub agent_id: String,
    /// The service to change or to read again. For a new one, the ID that conversations use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub id: Option<String>,
    pub name: String,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub api: Option<ModelApi>,
    /// Without one the stored key stays. An empty one removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub key: Option<String>,
    /// The models of a service that does not list them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub models: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConnectServiceResult {
    pub id: String,
    pub models: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DisconnectServiceParams {
    pub agent_id: String,
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgentIdParams {
    pub agent_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct SignOutParams {
    pub agent_id: String,
    /// Which sign-in to remove, for an agent that keeps several (`AuthMethod.signedIn`).
    pub method_id: Option<String>,
}

/// Another agent on a harness that can run several.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct AgentAddParams {
    pub harness: String,
    pub name: Option<String>,
    /// An existing folder of the harness. Without one Arco creates an empty folder of its own.
    pub folder: Option<String>,
}

/// `agents.signInCallback`: some sign-in pages send the browser back to a port of the host, where the
/// agent's program waits. A client on another computer takes that request there and passes it on.
#[derive(Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SignInCallbackParams {
    pub port: u16,
    /// The path and the query as the browser asked for them. They can hold a one-time secret, so this
    /// has no `Debug`.
    pub path: String,
}

/// What the program answered the browser.
#[derive(Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SignInCallbackResult {
    pub status: u16,
    pub location: Option<String>,
    pub content_type: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgentAddResult {
    pub agent_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgentRemoveParams {
    pub agent_id: String,
    /// Sign the agent out first. Its folder and conversations stay on disk either way.
    #[serde(default)]
    pub sign_out: bool,
}

/// A harness's folder on this computer that no agent uses yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AccountFolder {
    pub harness: String,
    pub folder: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AccountFoldersResult {
    pub folders: Vec<AccountFolder>,
}

// --- harnesses ---------------------------------------------------------------------------------

/// A program that agents run on: whether it is here, how it got here and what newer version is out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct HarnessInfo {
    pub id: String,
    pub name: String,
    pub vendor: Option<String>,
    pub website: Option<String>,
    pub installed: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    /// How this copy was installed, when its place tells: `npm`, `winget`, `brew` or `native`.
    pub source: Option<String>,
    /// The newest version its maker published, as of `checked_at`.
    pub latest: Option<String>,
    /// `latest` is newer than `version`.
    pub outdated: bool,
    #[ts(type = "number | null")]
    pub checked_at: Option<i64>,
    /// What `harnesses.run` runs to install or update the program, if Arco knows how.
    pub command: Option<String>,
    /// The agents that run on it.
    pub agents: Vec<String>,
    /// The user described it: any command that speaks the Agent Client Protocol.
    pub custom: bool,
    /// Present only when Arco knows how to uninstall this exact copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub uninstall_command: Option<String>,
    // Can replace the selected program with a managed installation after confirmation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub managed_update: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub removed: bool,
    pub task: Option<HarnessTask>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum HarnessAction {
    Install,
    Update,
    Uninstall,
    Remove,
    Restore,
}

/// An installation or update that is running, or that failed (`error`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct HarnessTask {
    pub action: HarnessAction,
    /// What the command printed last.
    pub output: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct HarnessesListParams {
    /// Ask the makers for their newest versions now. Without it an older answer is used.
    pub check: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct HarnessesResult {
    pub harnesses: Vec<HarnessInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct HarnessRunParams {
    pub harness: String,
    pub action: HarnessAction,
    // Explicit consent to remove this exact executable after switching to a managed installation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub replace_program: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct HarnessIdParams {
    pub harness: String,
}

/// A copy of the Codex CLI on the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CodexInstallation {
    pub path: PathBuf,
    pub version: Option<String>,
    /// Arco downloaded it.
    pub managed: bool,
}

/// `harnesses.codex`: the copies of the Codex CLI on the host and which of them runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CodexVersions {
    pub current: Option<PathBuf>,
    pub version: Option<String>,
    pub installed: Vec<CodexInstallation>,
    /// The one that ran before the last change.
    pub previous: Option<PathBuf>,
    /// Newer copies are used as soon as they are found.
    pub follow: bool,
    /// Models the user added by name.
    pub manual: String,
    /// The file that `model_catalog_json` names in Codex's own configuration.
    pub catalog: Option<PathBuf>,
    pub catalog_issue: Option<String>,
    /// Changes with anything that decides which models there are.
    pub fingerprint: String,
    /// The path in the settings. A change has to name it, so that nobody undoes someone else's.
    pub configured: Option<String>,
    /// What following would choose.
    pub automatic: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
#[ts(export)]
pub enum CodexChange {
    Pin(PathBuf),
    Follow,
    Rollback,
    Refresh,
    Models(String),
    /// Downloads this version from its maker and then uses it.
    Install(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CodexChangeParams {
    /// `CodexVersions.configured` as the user saw it.
    pub expected: Option<String>,
    pub change: CodexChange,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CodexLatestResult {
    pub version: String,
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
#[ts(export, optional_fields)]
pub struct ProjectAddParams {
    pub path: String,
    /// `projects.add` creates a folder of this name in `path` and adds it. A folder that already has
    /// the name is added as it is.
    pub create: Option<String>,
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
#[path = "rpc/usage.rs"]
mod usage;
pub use usage::*;
