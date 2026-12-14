use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use arco_proto::{
    AgentInfo, ConfigCategory, ConfigOption, ContentBlock, HistoryEditCapabilities, ItemKind,
    MentionTarget, RequestResolution, SlashCommand, ThreadSource, ThreadStatus, ThreadUsage,
    ToolStatus,
    rpc::{AuthenticateResult, ErrorCode, RewindFilesResult, RpcError},
};
use tokio::sync::mpsc;

pub use async_trait::async_trait;
pub use wirelog::WireLog;

pub mod blocking;
pub mod detection;
pub mod drift;
pub mod jsonrpc;
pub mod output_speed;
pub mod process;
pub mod wirelog;

pub type Result<T> = std::result::Result<T, AgentError>;
tokio::task_local! {
    /// Set only while Core is submitting a managed prompt. Native adapters must
    /// capture this decision before handing a response to a background task.
    pub static SINGLE_SUBMISSION: ();
    pub static SUBMISSION_TRACE: std::sync::Arc<SubmissionTrace>;
    pub static REVIEWED_ACCESS: Vec<String>;
    pub static SUBMISSION_REPLY: tokio::sync::mpsc::UnboundedSender<SubmissionReply>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmissionReply {
    Received,
    Rejected,
    Unknown,
}

/// These signals are scoped to one managed dispatch. Uninstrumented transports
/// leave both flags unset and retain conservative unknown-delivery handling.
#[derive(Default)]
pub struct SubmissionTrace {
    prepared: std::sync::atomic::AtomicBool,
    writing: std::sync::atomic::AtomicBool,
    pub turn: std::sync::OnceLock<String>,
    pub target: std::sync::OnceLock<WriteTarget>,
    pub restore_failed: std::sync::atomic::AtomicBool,
    pub reservation: std::sync::OnceLock<Arc<std::sync::atomic::AtomicU8>>,
    pub adapter_started: std::sync::OnceLock<std::time::Instant>,
    pub first_write: std::sync::OnceLock<std::time::Duration>,
}
impl SubmissionTrace {
    pub fn before_write(&self) -> bool {
        self.prepared.load(std::sync::atomic::Ordering::Acquire)
            && !self.writing.load(std::sync::atomic::Ordering::Acquire)
    }
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct WriteTarget {
    pub agent: String,
    pub account: Option<String>,
    pub model: String,
    pub access: Option<Vec<String>>,
}

impl WriteTarget {
    pub fn verify(&self, session: &dyn Session) -> Result<()> {
        let options = session.current_options().unwrap_or_default();
        let model = options
            .iter()
            .find(|o| o.category == ConfigCategory::Model)
            .map(|o| o.current_value.as_str())
            .unwrap_or("unknown");
        if model != self.model
            || self
                .access
                .as_ref()
                .is_some_and(|expected| owned_access(options) != *expected)
        {
            return Err(AgentError::new(
                ErrorCode::BadRequest,
                "Live model or access differs from the approved destination. Select the model again.",
            ));
        }
        Ok(())
    }
}

/// Final guard before reserving a local user item or writing any prompt.
/// 3 is a committed reservation, 4 is a provider write, 5 a winning cancellation.
pub fn claim_prompt(session: &dyn Session) -> Result<()> {
    SUBMISSION_TRACE
        .try_with(|trace| {
            if let Some(target) = trace.target.get() {
                target.verify(session)?;
            }
            if let Some(gate) = trace.reservation.get() {
                gate.compare_exchange(
                    3,
                    4,
                    std::sync::atomic::Ordering::AcqRel,
                    std::sync::atomic::Ordering::Acquire,
                )
                .map_err(|_| {
                    AgentError::new(ErrorCode::Busy, "Takeover cancelled before sending")
                })?;
            }
            Ok(())
        })
        .unwrap_or(Ok(()))
}

pub fn preparing_prompt() {
    let _ =
        SUBMISSION_TRACE.try_with(|t| t.prepared.store(true, std::sync::atomic::Ordering::Release));
}
pub fn writing_prompt(turn: Option<&str>) {
    let _ = SUBMISSION_TRACE.try_with(|t| {
        if let Some(start) = t.adapter_started.get() {
            t.first_write.get_or_init(|| start.elapsed());
        }
        t.writing.store(true, std::sync::atomic::Ordering::Release);
        if let Some(id) = turn {
            let _ = t.turn.set(id.to_owned());
        }
    });
}

pub type EventSink = mpsc::UnboundedSender<SessionEvent>;

pub fn reviewed_access(options: &[arco_proto::ConfigOption]) -> Vec<String> {
    owned_access(options.to_vec())
}

fn owned_access(mut options: Vec<arco_proto::ConfigOption>) -> Vec<String> {
    normalize_option_danger(&mut options);
    let mut result: Vec<_> = options
        .iter()
        .filter(|o| {
            o.category == ConfigCategory::Mode
                || ["sandbox", "approval", "permission", "access", "bypass"]
                    .iter()
                    .any(|key| o.id.to_ascii_lowercase().contains(key))
                || o.choices.iter().any(|c| c.danger)
        })
        .map(|o| {
            let danger = o
                .choices
                .iter()
                .any(|c| c.value == o.current_value && c.danger);
            format!(
                "{}={}{}",
                o.id,
                o.current_value,
                if danger { " (elevated)" } else { "" }
            )
        })
        .collect();
    result.sort();
    result
}

pub fn verify_reviewed_access(session: &dyn Session) -> Result<()> {
    REVIEWED_ACCESS
        .try_with(|expected| {
            let options = session.current_options().unwrap_or_default();
            if &owned_access(options) == expected {
                Ok(())
            } else {
                Err(AgentError::new(
                    ErrorCode::BadRequest,
                    "Target permissions changed. Review them again.",
                ))
            }
        })
        .unwrap_or(Ok(()))
}

pub fn normalize_option_danger(options: &mut [ConfigOption]) {
    for option in options {
        let id = option.id.to_lowercase();
        let name = option.name.to_lowercase();
        let matches_option = |term| id.contains(term) || name.contains(term);
        let mode = id
            .split("model")
            .chain(name.split("model"))
            .any(|part| part.contains("mode"));
        if option.category != ConfigCategory::Mode
            && !mode
            && ![
                "perm",
                "approval",
                "sandbox",
                "autopilot",
                "trust",
                "safety",
                "policy",
            ]
            .into_iter()
            .any(matches_option)
        {
            continue;
        }
        let autopilot = matches_option("autopilot");
        let approval = matches_option("approval");
        for choice in &mut option.choices {
            choice.danger |= (approval && choice.value.trim().eq_ignore_ascii_case("never"))
                || [&choice.value, &choice.name].into_iter().any(|text| {
                    let text = text.trim().to_lowercase();
                    (autopilot && matches!(text.as_str(), "on" | "true" | "enabled" | "always"))
                        || [
                            "bypass",
                            "yolo",
                            "danger",
                            "full-access",
                            "full_access",
                            "full access",
                            "unrestricted",
                            "skip-permissions",
                            "skip_permissions",
                            "dontask",
                            "dont-ask",
                            "autonomous",
                            "trust-all",
                            "trust_all",
                            "allow-all",
                            "allow_all",
                            "turbo",
                        ]
                        .into_iter()
                        .any(|term| text.contains(term))
                });
        }
    }
}

#[cfg(test)]
#[test]
fn normalizes_builtin_and_custom_agent_choices() {
    use serde_json::json;

    for (id, category, value, label, danger) in [
        (
            "mode",
            "mode",
            "bypassPermissions",
            "Bypass permissions",
            true,
        ),
        (
            "permissions",
            "other",
            ":danger-full-access",
            "Full access",
            true,
        ),
        ("approvalPolicy", "other", "never", "Never", true),
        ("mode", "mode", "bypass", "Bypass", true),
        ("mode", "mode", "autonomous", "Autonomous", true),
        ("autopilot", "other", "on", "On", true),
        ("autopilot", "other", "choice-id", "Enabled", true),
        ("mode", "mode", "auto", "Auto", false),
        ("toolSafety", "other", "YOLO", "Advanced", true),
        ("mode", "mode", "turbo", "Turbo", true),
        ("model", "model", "yolo", "YOLO", false),
        ("model", "model", "gpt-4-turbo", "GPT-4 Turbo", false),
    ] {
        let mut option: ConfigOption = serde_json::from_value(json!({
            "id": id, "name": id, "category": category, "currentValue": value,
            "choices": [{"value": value, "name": label}]
        }))
        .unwrap();
        normalize_option_danger(std::slice::from_mut(&mut option));
        assert_eq!(option.choices[0].danger, danger, "{id}={value}");
    }
    let mut option: ConfigOption = serde_json::from_value(json!({
        "id": "mode", "name": "Mode", "category": "mode", "currentValue": "auto",
        "choices": [
            {"value": "vendor-unsafe", "name": "Advanced", "danger": true},
            {"value": "default", "name": "Default"},
            {"value": "vibe", "name": "Vibe"},
            {"value": "plan", "name": "Plan"},
            {"value": "spec", "name": "Spec"},
            {"value": "ask", "name": "Ask"},
            {"value": "smart", "name": "Smart"},
            {"value": "accept-edits", "name": "Accept edits"},
            {"value": "acceptEdits", "name": "Accept edits"},
            {"value": "read-only", "name": "Read only"},
            {"value": "workspace-write", "name": "Workspace write"},
            {"value": "off", "name": "Off"},
            {"value": "false", "name": "False"}
        ]
    }))
    .unwrap();
    normalize_option_danger(std::slice::from_mut(&mut option));
    assert!(option.choices[0].danger);
    assert!(option.choices[1..].iter().all(|choice| !choice.danger));
}

pub fn gateway_origin(value: &str, official_hosts: &[&str]) -> Option<String> {
    let url = url::Url::parse(value.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || official_hosts.contains(&url.host_str()?.trim_end_matches('.'))
    {
        return None;
    }
    Some(url.origin().ascii_serialization())
}

fn codex_subagent(source: &str) -> bool {
    let source = source.to_ascii_lowercase();
    source.contains("subagent") || source.contains("sub_agent")
}

pub fn codex_web_source(source: &serde_json::Value) -> bool {
    matches!(
        source.as_str().or_else(|| source["custom"].as_str()),
        Some("chatgpt" | "cloud")
    )
}

pub fn codex_internal_source(source: &serde_json::Value) -> bool {
    source.as_str().map_or_else(
        || {
            source.as_object().is_some_and(|fields| {
                fields.iter().any(|(key, value)| {
                    codex_subagent(key) || value.as_str().is_some_and(codex_subagent)
                })
            })
        },
        codex_subagent,
    )
}

pub fn session_is_internal(
    agent_id: &str,
    source: ThreadSource,
    origin: Option<&str>,
    title: &str,
    preview: Option<&str>,
) -> bool {
    if source == ThreadSource::Arco {
        return false;
    }
    source == ThreadSource::Exec
        || (agent_id == "codex"
            && (origin.is_some_and(codex_subagent)
                || (origin == Some("history projection")
                    && title == "Codex thread"
                    && preview.unwrap_or_default().trim().is_empty())))
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct AgentError {
    pub code: ErrorCode,
    pub message: String,
}

impl AgentError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl From<AgentError> for RpcError {
    fn from(error: AgentError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SessionEvent {
    /// Process-local cumulative provider counters differenced by the adapter.
    /// Sent before the matching turn end, never forwarded to the browser.
    TurnBreakdown {
        prompt: String,
        turn: String,
        models: BTreeMap<String, arco_proto::TokenUsage>,
    },
    /// Upsert by id. The core assigns ordinals.
    Item(ItemDraft),
    /// The native runtime confirmed the end item for a live turn.
    TurnConfirmed {
        end_item_id: String,
    },
    UserMessageAlias {
        item_id: String,
        native_id: String,
    },
    TextDelta {
        item_id: String,
        delta: String,
    },
    Status(ThreadStatus),
    ToolOutcome {
        call_id: String,
        status: ToolStatus,
        exit_code: Option<i32>,
    },
    Title(String),
    Model(Option<String>),
    Options(Vec<ConfigOption>),
    Commands(Vec<SlashCommand>),
    Usage(ThreadUsage),
    AuthRequired,
    Closed {
        error: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ItemDraft {
    pub id: String,
    pub ts: Option<i64>,
    pub turn_id: Option<String>,
    pub kind: ItemKind,
}

impl ItemDraft {
    pub fn turn_end(
        turn_id: &str,
        stop_reason: arco_proto::StopReason,
        ts: Option<i64>,
        duration_ms: Option<u64>,
        usage: Option<arco_proto::TokenUsage>,
    ) -> Self {
        Self {
            id: format!("{turn_id}:end"),
            ts,
            turn_id: Some(turn_id.to_owned()),
            kind: ItemKind::TurnEnd {
                stop_reason,
                duration_ms,
                usage,
            },
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct AgentOptions {
    pub options: Vec<ConfigOption>,
    pub commands: Vec<SlashCommand>,
}

#[derive(Debug, Clone)]
pub struct SessionRecord {
    pub native_id: String,
    pub title: String,
    pub preview: Option<String>,
    pub cwd: Option<PathBuf>,
    pub created_at: Option<i64>,
    pub updated_at: i64,
    pub source: ThreadSource,
    pub origin: Option<String>,
    pub model: Option<String>,
    pub resumable: bool,
    pub parent_native_id: Option<String>,
    pub internal: bool,
}

impl SessionRecord {
    pub fn classify(mut self, agent_id: &str) -> Self {
        self.internal |= session_is_internal(
            agent_id,
            self.source,
            self.origin.as_deref(),
            &self.title,
            self.preview.as_deref(),
        );
        self
    }
}

#[derive(Debug, Clone, Default)]
pub struct SessionPage {
    pub sessions: Vec<SessionRecord>,
    pub next_cursor: Option<String>,
    pub incomplete: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Transcript {
    /// Oldest first. IDs should match live item IDs when the native protocol allows it.
    pub items: Vec<ItemDraft>,
    pub usage: ThreadUsage,
    /// The items come from a store that names them differently from the live session, so they
    /// replace a session's items instead of merging with them.
    pub store_ids: bool,
}

#[derive(Debug, Clone)]
pub struct StartRequest {
    pub cwd: PathBuf,
    pub content: Vec<ContentBlock>,
    /// Only choices the user changed from the agent's defaults.
    pub options: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct SessionWatch {
    pub paths: Vec<PathBuf>,
    pub relevant: fn(&str) -> bool,
}

#[async_trait]
pub trait Agent: Send + Sync + 'static {
    /// Validate the explicitly approved blocks before a model or session change.
    /// A provider must opt in and preserve the order of the supplied text blocks.
    fn validate_takeover(
        &self,
        _content: &[ContentBlock],
        _cwd: &Path,
        _images: bool,
    ) -> Result<()> {
        Err(AgentError::new(
            ErrorCode::BadRequest,
            "Agent does not support conversation takeover",
        ))
    }
    fn id(&self) -> &str;
    /// Fast non-spawning binary check used to seed UI state before `info()` probes finish.
    fn snapshot(&self) -> Option<AgentInfo> {
        None
    }
    async fn info(&self) -> AgentInfo;
    async fn authenticate(&self, method_id: &str) -> Result<AuthenticateResult>;
    fn process_auth(&self) -> Option<arco_proto::AuthState> {
        None
    }
    async fn recover_auth(&self) -> Result<bool> {
        Ok(false)
    }
    async fn maintain(&self) {}
    fn needs_runtime_warmup(&self) -> bool {
        false
    }
    /// Start the shared runtime without creating a session or requesting a turn.
    async fn warm_runtime(&self) -> Result<()> {
        Ok(())
    }
    /// Overlap startup with active typing. No prompt, attachment or turn is available here.
    /// A native id denotes a saved thread, which must not be resumed speculatively.
    async fn warm_draft(
        &self,
        _cwd: Option<&Path>,
        _native_id: Option<&str>,
        _options: &BTreeMap<String, String>,
    ) -> Result<()> {
        Ok(())
    }
    /// Whether the agent's own process is running, so a protocol call needs no launch.
    fn runtime_running(&self) -> bool {
        false
    }
    /// Folders where the agent records its sessions, and which file names there mean a session
    /// changed. Watching them tells Arco when listing is worth a protocol call.
    fn session_watch(&self) -> Option<SessionWatch> {
        None
    }
    fn options_need_session(&self) -> bool {
        false
    }
    /// The agent can prepare an unsent, reusable session to discover its native controls.
    fn prepare_options_on_cache_miss(&self) -> bool {
        false
    }
    async fn options_without_session(&self, _cwd: Option<&Path>) -> Result<AgentOptions> {
        Ok(AgentOptions::default())
    }
    async fn options(
        &self,
        cwd: Option<&Path>,
        selected: &BTreeMap<String, String>,
    ) -> Result<AgentOptions>;
    async fn prepare_options(
        &self,
        cwd: Option<&Path>,
        selected: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        self.options(cwd, selected).await
    }
    /// Entries of the agent's own catalogue that the composer's `@` menu offers for `cwd`.
    async fn mentions(&self, _cwd: &Path) -> Result<Vec<MentionTarget>> {
        Ok(Vec::new())
    }
    async fn list(&self, cursor: Option<String>) -> Result<SessionPage>;
    async fn list_without_runtime(&self) -> Result<Option<SessionPage>> {
        Ok(None)
    }
    /// Read stored items without creating a live Arco session.
    async fn read(&self, native_id: &str, cwd: Option<&Path>) -> Result<Transcript>;
    async fn read_without_runtime(&self, _native_id: &str) -> Result<Option<Transcript>> {
        Ok(None)
    }
    /// Create a native session and submit the first prompt.
    async fn start(&self, req: StartRequest, sink: EventSink) -> Result<Arc<dyn Session>>;
    async fn attach(
        &self,
        native_id: &str,
        cwd: Option<&Path>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>>;
    fn resume_option_at_launch(&self, _id: &str) -> bool {
        false
    }
    fn resume_option_requires_detach(&self, _id: &str) -> bool {
        false
    }
    fn retry_option_on_resume(&self, _id: &str, _error: &AgentError) -> bool {
        false
    }
    async fn attach_with_options(
        &self,
        native_id: &str,
        cwd: Option<&Path>,
        _options: BTreeMap<String, String>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        self.attach(native_id, cwd, sink).await
    }
    async fn fork(
        &self,
        _native_id: &str,
        _cwd: Option<&Path>,
        _turn_id: Option<&str>,
        _sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        Err(AgentError::new(
            ErrorCode::NotResumable,
            "This agent does not support native session forking",
        ))
    }
    fn history_edit_capabilities(&self) -> HistoryEditCapabilities {
        HistoryEditCapabilities::default()
    }

    async fn delete_conversation(&self, _native_id: &str) -> Result<()> {
        Err(AgentError::new(
            ErrorCode::NotResumable,
            "The agent cannot permanently delete conversations",
        ))
    }
    /// Removes the prompt that began `before_turn_id`, and everything after it, from the stored
    /// conversation. Returns only once the agent has saved the change.
    async fn rollback_conversation(
        &self,
        _native_id: &str,
        _cwd: Option<&Path>,
        _before_turn_id: &str,
        _last_seen_user_message_id: &str,
    ) -> Result<()> {
        Err(AgentError::new(
            ErrorCode::BadRequest,
            "Agent does not support conversation rollback",
        ))
    }
    async fn shutdown(&self);
}

#[async_trait]
pub trait Session: Send + Sync + 'static {
    fn native_id(&self) -> &str;
    fn initial_options(&self) -> Option<AgentOptions> {
        None
    }
    fn current_options(&self) -> Option<Vec<ConfigOption>> {
        None
    }
    fn can_send_during_turn(&self, _content: &[ContentBlock], awaiting_input: bool) -> bool {
        !awaiting_input
    }
    async fn send(&self, content: Vec<ContentBlock>) -> Result<()>;
    async fn interrupt(&self) -> Result<()>;
    async fn set_option(&self, option_id: &str, value: &str) -> Result<Vec<ConfigOption>>;
    async fn respond(&self, request_id: &str, resolution: RequestResolution) -> Result<()>;
    async fn rewind_files(
        &self,
        _user_message_id: &str,
        _dry_run: bool,
    ) -> Result<RewindFilesResult> {
        Err(AgentError::new(
            ErrorCode::BadRequest,
            "Agent does not support file rewind",
        ))
    }
    /// Answers from the session's context through the agent's own side-question call. The exchange
    /// never enters the conversation, and a running turn continues.
    async fn side_question(&self, _question: &str) -> Result<String> {
        Err(AgentError::new(
            ErrorCode::BadRequest,
            "Agent does not support side questions",
        ))
    }
    async fn detach(&self);
    fn wire_log(&self) -> Arc<WireLog>;
    /// Sessions on a shared runtime report the same process tree.
    fn runtime_pid(&self) -> Option<u32> {
        None
    }
    /// None means the process list could not be verified.
    fn exit_background_count(&self) -> Option<usize> {
        Some(self.background_processes())
    }
    /// Live descendants that appeared after the runtime began processing prompts.
    fn background_processes(&self) -> usize {
        0
    }
}
