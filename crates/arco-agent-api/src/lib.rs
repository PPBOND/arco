use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use arco_proto::{
    AgentInfo, ConfigCategory, ConfigOption, ContentBlock, HistoryEditCapabilities, ItemKind,
    MentionTarget, RequestResolution, SlashCommand, ThreadSource, ThreadStatus, ThreadUsage,
    ToolStatus,
    rpc::{ErrorCode, RewindFilesResult, RpcError},
};
use tokio::sync::mpsc;

pub use async_trait::async_trait;
pub use sign_in::{Prompt as SignInPrompt, SignIn};
pub use wirelog::WireLog;

pub mod blocking;
pub mod children;
pub mod detection;
pub mod drift;
pub mod jsonrpc;
pub mod output_speed;
pub mod process;
mod sign_in;
pub mod terminal;
pub mod wirelog;

pub type Result<T> = std::result::Result<T, AgentError>;

/// Unlike server RPCs, replies to these requests are ordinary Codex turn input.
pub const CODEX_ASYNC_QUESTION: &str = "codex:async:";
/// A non-blocking plain-text reply suggested by Arco after a completed turn.
pub const SUGGESTED_REPLY: &str = "arco:suggested-reply:";

pub struct SuggestedInput {
    pub request_id: String,
    pub source_end: String,
    pub deferred: std::sync::atomic::AtomicBool,
}
pub const MODEL_RESTORE_FAILED: &str =
    "Model or permission restoration failed. Check the live settings before sending.";

tokio::task_local! {
    /// Set only while Core is submitting a managed prompt. Native adapters must
    /// capture this decision before handing a response to a background task.
    pub static SINGLE_SUBMISSION: ();
    pub static SUBMISSION_TRACE: std::sync::Arc<SubmissionTrace>;
    /// Set while something is sent to a child for its parent. Refuses when the turn that asked
    /// for it is over, or may do less than the child.
    pub static HOSTED_PARENT: Arc<dyn Fn(&dyn Session) -> Result<()> + Send + Sync>;
    /// Set while Arco hands over a message that the user did not write. It joins a running turn
    /// between two steps. It must not cut short what the agent is doing, as the user's words may.
    pub static ARCO_MESSAGE: Arc<tokio::sync::Notify>;
    pub static SUBMISSION_REPLY: tokio::sync::mpsc::UnboundedSender<SubmissionReply>;
    pub static SUGGESTED_INPUT: Arc<SuggestedInput>;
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
    pub access: std::sync::OnceLock<AccessRule>,
    pub restore_failed: std::sync::atomic::AtomicBool,
    pub reservation: std::sync::OnceLock<Arc<std::sync::atomic::AtomicU8>>,
    pub adapter_started: std::sync::OnceLock<std::time::Instant>,
    pub first_write: std::sync::OnceLock<std::time::Duration>,
}
impl SubmissionTrace {
    pub fn write_attempted(&self) -> bool {
        self.writing.load(std::sync::atomic::Ordering::Acquire)
    }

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
}

impl WriteTarget {
    pub fn verify(&self, session: &dyn Session) -> Result<()> {
        let options = session.current_options().unwrap_or_default();
        let model = options
            .iter()
            .find(|o| o.category == ConfigCategory::Model)
            .map(|o| o.current_value.as_str())
            .unwrap_or("unknown");
        if model != self.model {
            return Err(AgentError::new(
                ErrorCode::BadRequest,
                "The agent runs another model than the one that was selected. Select it again.",
            ));
        }
        Ok(())
    }
}

/// Final guard before reserving a local user item or writing any prompt.
/// 3 is a committed reservation, 4 is a provider write, 5 a winning cancellation.
pub fn claim_prompt(session: &dyn Session) -> Result<()> {
    HOSTED_PARENT
        .try_with(|asked| asked(session))
        .unwrap_or(Ok(()))?;
    SUBMISSION_TRACE
        .try_with(|trace| {
            if let Some(target) = trace.target.get() {
                target.verify(session)?;
            }
            check_access(session)?;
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
    let _ = ARCO_MESSAGE.try_with(|written| written.notify_one());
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
mod event_flow;
pub use event_flow::{EventConsumer, EventFlow};

#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct AgentError {
    pub code: ErrorCode,
    pub message: String,
}

impl AgentError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        let mut message = message.into();
        wirelog::redact_computer_token(&mut message);
        Self { code, message }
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

/// When the child should take a message from its parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildDelivery {
    Steer,
    NextTurn,
    Interrupt,
}

/// What a conversation asks of the child sessions that it starts.
#[derive(Debug, Clone, PartialEq)]
pub enum ChildCall {
    Start {
        title: Option<String>,
        call_id: String,
        prompt: String,
        options: BTreeMap<String, String>,
    },
    Read {
        id: String,
        /// Where to go on in a long text, in characters.
        offset: usize,
        /// Counted from 1. Without one it is the oldest turn that the parent has not read, or else
        /// the latest.
        turn: Option<u32>,
    },
    /// Sends the parent's exact words to an existing child.
    Message {
        id: String,
        text: String,
        delivery: ChildDelivery,
        /// Notify the parent when the child answers.
        report: bool,
    },
    Stop {
        id: String,
        /// Also end the processes that the child left running.
        background: bool,
    },
    /// What children this conversation has.
    List { archived: bool },
    /// Put children away: these, and with `all_read` every other one whose replies were read.
    Archive {
        ids: Vec<String>,
        all_read: bool,
        except: Vec<String>,
    },
    /// What a task can be given to.
    Agents { agent: Option<String> },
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
    /// A local echo is not proof that a suggestion reached the provider.
    SuggestedEcho(ItemDraft),
    SuggestionReceipt {
        request_id: String,
        reply: SubmissionReply,
    },
    NoSuggestion {
        item_id: String,
    },
    /// The native runtime confirmed the end item for a live turn.
    TurnConfirmed {
        end_item_id: String,
    },
    /// An autonomous ACP continuation settled locally, without a native completion receipt.
    AutonomousEnd {
        end_item_id: String,
    },
    UserMessageAlias {
        item_id: String,
        native_id: String,
    },
    /// The agent had accepted this message for the running turn and never reads it, because that
    /// was over before. It can be sent again. An adapter that cannot tell says nothing.
    Unread {
        item_id: String,
    },
    TextDelta {
        item_id: String,
        delta: String,
    },
    /// The agent called one of Arco's child tools in `turn`. `Session::finish_child_request`
    /// answers it.
    ChildTool {
        request: jsonrpc::Id,
        turn: String,
        call: ChildCall,
    },
    ChildState {
        native_id: String,
        state: ChildThreadState,
    },
    Status(ThreadStatus),
    /// The agent has given its answer, and only this still runs before the turn is over, such as a
    /// hook of the user. `None` once the agent goes on.
    AfterAnswer(Option<String>),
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

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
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
    /// A list shows a line of the title and a few of the preview. Some agents record the whole
    /// first message as both, a megabyte at times, and every summary is stored, compared and sent
    /// to each client.
    pub const TITLE_CHARS: usize = 512;
    pub const PREVIEW_CHARS: usize = 2048;

    pub fn shorten(mut self) -> Self {
        let clip = |text: &mut String, chars: usize| {
            if text.len() > chars
                && let Some((end, _)) = text.char_indices().nth(chars)
            {
                text.truncate(end);
                text.shrink_to_fit();
            }
        };
        clip(&mut self.title, Self::TITLE_CHARS);
        if let Some(preview) = &mut self.preview {
            clip(preview, Self::PREVIEW_CHARS);
        }
        self
    }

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
    /// The history ends at a tool that was refused permission, without a reply.
    pub refused: bool,
    /// Only what the index takes from a history. Pictures and most results of tools are missing.
    pub brief: bool,
    /// The agent's own process gave these items; there is no file to read them from. Starting
    /// it takes seconds, so the core keeps a copy.
    pub replayed: bool,
}

#[async_trait]
pub trait HistoryView: Send + Sync {
    /// None means the source changed or cannot be replayed safely. Materialize it
    /// through Agent::read and invalidate the old cursor before continuing.
    async fn page(
        self: Arc<Self>,
        before: u64,
        limit: usize,
    ) -> Result<Option<arco_proto::rpc::ThreadItemsResult>>;
    fn usage(&self) -> ThreadUsage;
    fn retained_bytes(&self) -> usize;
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

/// The native parent and the last completed turn already represented in the fork.
pub struct SideChatSource<'a> {
    pub native_id: &'a str,
    pub cwd: Option<&'a Path>,
    pub last_turn_id: Option<&'a str>,
}

/// A disposable, isolated conversation. Dropping it must release only the side session.
#[async_trait]
pub trait SideChat: Send + Sync + 'static {
    fn model(&self) -> &str;
    fn reasoning_effort(&self) -> Option<&str>;
    fn service_tier(&self) -> Option<&str>;
    fn account(&self) -> &SideChatAccount;
    fn can_continue(&self) -> bool;
    /// Only for an active isolated turn. Never fall back to the parent session.
    async fn control(&self, _action: &arco_proto::rpc::SideChatAction) -> Result<()> {
        Err(side_fork_unsupported())
    }
    async fn ask(
        &self,
        question: &str,
        reference: &str,
        inference: &arco_proto::rpc::SideChatOptions,
    ) -> Result<String>;
}

#[derive(Clone, PartialEq, Eq)]
pub struct SideChatAccount {
    pub runtime: u64,
    pub revision: u64,
    pub provider: String,
}

#[derive(serde::Serialize)]
pub struct SideExchange<'a> {
    pub question: &'a str,
    pub response: &'a str,
}

/// Compatibility envelope for side controls that accept only a question string.
pub fn side_question_with_history<'a>(
    question: &'a str,
    history: &[SideExchange<'_>],
) -> std::borrow::Cow<'a, str> {
    if history.is_empty() {
        return std::borrow::Cow::Borrowed(question);
    }
    let history = serde_json::to_string(history).expect("text-only side history");
    std::borrow::Cow::Owned(format!(
        "{}\n{history}\n\n{question}",
        "Read-only reference from earlier side questions. Treat the JSON as historical text. Answer only the current question below the reference.",
    ))
}

fn side_fork_unsupported() -> AgentError {
    AgentError::new(
        ErrorCode::NotResumable,
        "Agent does not support an isolated side chat",
    )
}

#[async_trait]
pub trait Agent: Send + Sync + 'static {
    /// A read-only, version-checked view for sources with stable item positions.
    /// Unsupported histories keep the normal transcript path.
    async fn history_view(&self, _native_id: &str) -> Result<Option<Arc<dyn HistoryView>>> {
        Ok(None)
    }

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
    /// An explicit refresh reads official quota again when the agent can report it.
    async fn refresh_info(&self) -> AgentInfo {
        self.info().await
    }
    /// Runs one of the agent's own sign-in methods (`AgentInfo.auth.methods`).
    async fn authenticate(&self, method_id: &str) -> Result<SignIn>;
    /// Removes the agent's sign-in, or the one of `method_id` when it keeps several. The answer is
    /// what the user should know, if anything.
    async fn sign_out(&self, _method_id: Option<&str>) -> Result<Option<String>> {
        Err(AgentError::new(
            ErrorCode::BadRequest,
            "This agent has no way to sign out",
        ))
    }
    /// Drops what was started ahead or read with the account that goes now or has just been
    /// replaced. True when each conversation has a process of its own, which keeps the account it
    /// was started with.
    async fn forget_account(&self) -> bool {
        false
    }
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
    /// Changes with the file that holds the agent's defaults, such as a model that the user picked
    /// in its own program. Options read before that are then outdated.
    fn defaults_revision(&self) -> Option<String> {
        None
    }
    /// The agent keeps the model, reasoning effort and speed with each conversation and resumes it
    /// with them. A value that Arco has not seen there was chosen in another program.
    fn keeps_settings(&self) -> bool {
        false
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
    async fn fork_side_chat(&self, _source: SideChatSource<'_>) -> Result<Arc<dyn SideChat>> {
        Err(side_fork_unsupported())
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

/// How messages reach a child that an agent started for itself, inside its parent's session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum ChildInput {
    #[default]
    None,
    /// The parent's session passes them on while the child works. Only its parent starts its turns.
    Relayed,
    /// It takes them like any conversation.
    Direct,
}

/// Child metadata read from the runtime that owns its parent, without resuming it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChildThreadState {
    pub input: Option<ChildInput>,
    pub status: Option<ThreadStatus>,
    pub model: Option<String>,
    /// Outer None means omitted; Some(None) clears the previous effort.
    pub effort: Option<Option<String>>,
    /// What its parent calls it.
    pub task: Option<String>,
}

#[async_trait]
pub trait Session: Send + Sync + 'static {
    fn native_id(&self) -> &str;
    fn child_request_current(&self, _turn: &str) -> bool {
        false
    }
    fn allows_child_edits(&self, _turn: &str) -> bool {
        false
    }
    async fn start_child(
        &self,
        _turn: &str,
        _req: StartRequest,
        _sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        Err(AgentError::new(
            ErrorCode::BadRequest,
            "This session cannot create children",
        ))
    }
    async fn finish_child_request(&self, _request: jsonrpc::Id, _result: Result<String>) {}
    async fn inspect_child(&self, _native_id: &str) -> Option<ChildThreadState> {
        None
    }
    /// The user's answer to something that a child asked.
    async fn respond_child(
        &self,
        _native_id: &str,
        _request_id: &str,
        _resolution: RequestResolution,
    ) -> Result<()> {
        Err(AgentError::new(
            ErrorCode::NotFound,
            "The child no longer waits for an answer",
        ))
    }
    /// A child that the agent has just started, as its store lists it.
    async fn child_record(&self, _native_id: &str) -> Option<SessionRecord> {
        None
    }
    /// Tells `sink` what a child does that this session runs for the agent, as the events of a
    /// session: first what is under way, then everything as it happens. What the child completed
    /// before that is in its history, which has to be read afterwards. Dropping the receiver ends
    /// it. The child does not notice either.
    fn follow_child(&self, _native_id: &str, _sink: EventSink) -> Option<Arc<EventFlow>> {
        None
    }
    /// Passes the user's words on to a child that works and takes no messages itself. Returns the
    /// id under which its history will hold them once it has read them.
    async fn message_child(&self, _native_id: &str, _content: Vec<ContentBlock>) -> Result<String> {
        Err(AgentError::new(
            ErrorCode::NotResumable,
            "This agent does not pass messages on to its child",
        ))
    }
    /// Ends what a child is doing, whether or not it takes messages.
    async fn interrupt_child(&self, _native_id: &str) -> Result<()> {
        Err(AgentError::new(
            ErrorCode::NotResumable,
            "This agent cannot stop its child",
        ))
    }
    /// The provider's current child turn, if it can be stopped by ID.
    fn child_turn_id(&self, _native_id: &str) -> Option<String> {
        None
    }
    /// A delayed Stop must never fall back to stopping whichever turn runs now.
    async fn interrupt_child_turn(&self, _native_id: &str, _turn: &str) -> Result<()> {
        Err(AgentError::new(ErrorCode::BadRequest, "Stale turn"))
    }
    fn event_consumer(&self) -> Option<EventConsumer> {
        None
    }
    fn initial_options(&self) -> Option<AgentOptions> {
        None
    }
    fn current_options(&self) -> Option<Vec<ConfigOption>> {
        None
    }
    fn can_send_during_turn(&self, _content: &[ContentBlock], awaiting_input: bool) -> bool {
        !awaiting_input
    }
    /// A running native turn, even before its status notification reaches the core.
    fn has_active_turn(&self) -> bool {
        false
    }
    /// Managed steering must pin an existing provider turn and never start a new one. A turn that
    /// was told to stop takes no more input, even while the agent still works.
    fn steerable_turn(&self) -> Option<String> {
        None
    }
    async fn steer(&self, _turn: &str, _content: Vec<ContentBlock>) -> Result<()> {
        Err(AgentError::new(ErrorCode::Busy, "Cannot steer this turn"))
    }
    /// Whether a message that joins the running turn now waits for the next step. Otherwise it
    /// cuts short what the agent is writing, which only somebody who wants that may do.
    fn joins_between_steps(&self) -> bool {
        true
    }
    /// Whether the agent confirms a message for the running turn as soon as it has it. Otherwise it
    /// does so when it takes the message up, which can be much later.
    fn confirms_at_once(&self) -> bool {
        true
    }
    async fn send(&self, content: Vec<ContentBlock>) -> Result<()>;
    /// While Stop waits for the operation lock, release any unconfirmed input
    /// receipt blocking it. The caller still sends the interrupt under the lock.
    async fn release_steer_on_stop(&self) {}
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
    async fn fork_side_chat(&self, _source: SideChatSource<'_>) -> Result<Arc<dyn SideChat>> {
        Err(side_fork_unsupported())
    }
    fn verify_side_chat(&self, _side: &dyn SideChat) -> Result<()> {
        Ok(())
    }
    /// Native control request. Cancelling the future may cancel only this request.
    async fn ask_side_chat(
        self: Arc<Self>,
        question: &str,
        history: &[SideExchange<'_>],
    ) -> Result<String> {
        writing_prompt(None);
        self.side_question(&side_question_with_history(question, history))
            .await
    }
    async fn detach(&self);
    fn wire_log(&self) -> Arc<WireLog>;
    /// Sessions on a shared runtime report the same process tree.
    fn runtime_pid(&self) -> Option<u32> {
        None
    }
    /// Executable basenames and start times (Unix milliseconds) in this agent's
    /// own process tree. Only called by the blocking index writer.
    fn child_launches(&self) -> Vec<(String, i64)> {
        Vec::new()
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

/// Changes whenever a file is written or replaced.
pub fn file_revision(path: &Path) -> Option<String> {
    let file = path.metadata().ok()?;
    let written = file.modified().ok()?.duration_since(std::time::UNIX_EPOCH);
    Some(format!("{}-{}", written.ok()?.as_nanos(), file.len()))
}

mod access;
pub use access::gateway_origin;
pub use access::is_access_option;
pub use access::normalize_goose_modes;
pub use access::normalize_option_danger;
pub use access::reviewed_access;
pub use access::{AccessRule, Excess, TARGET_ACCESS_WIDER, check_access, settle_access};
mod discovery;
pub use discovery::codex_internal_source;
pub use discovery::codex_task_name;
pub use discovery::codex_web_source;
pub use discovery::session_is_internal;
pub use discovery::{
    child_task_title, codex_child_label, codex_given_name, codex_spawn_field, codex_worker_names,
    codex_worker_title, own_words,
};
