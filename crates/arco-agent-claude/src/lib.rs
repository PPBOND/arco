use std::{
    collections::BTreeMap,
    env,
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

use arco_agent_api::{
    Agent, AgentError, AgentOptions, EventSink, Result, Session, SessionPage, SignIn, StartRequest,
    Transcript, async_trait,
    children::{self, ToolServer},
    gateway_origin,
    process::SpawnSpec,
};
use arco_proto::{AgentAuth, AgentCapabilities, AgentInfo, AgentKind, AuthState, rpc::ErrorCode};
use serde_json::Value;

mod account;
mod events;
mod history;
mod session;
mod usage;

pub use history::IndexReads;
use session::{ClaudeSession, LaunchMode};

const DRAFT_TTL: Duration = Duration::from_secs(60);
type ReadySession = (
    Arc<ClaudeSession>,
    tokio::sync::mpsc::UnboundedReceiver<arco_agent_api::SessionEvent>,
);

// Claude has one process per conversation. A send may claim the in-flight handshake,
// but only for the same working directory and the exact launch options.
struct Prepared {
    created: Instant,
    cwd: PathBuf,
    options: BTreeMap<String, String>,
    /// Names the tool server that it was started with.
    tools: arco_agent_api::children::PreparedTools,
    ready: tokio::sync::oneshot::Receiver<ReadySession>,
}

impl Prepared {
    fn matches(&self, cwd: &Path, options: &BTreeMap<String, String>) -> bool {
        self.created.elapsed() < DRAFT_TTL
            && self.cwd == cwd
            && &self.options == options
            && self.tools.fits()
    }
}

pub struct ClaudeAgent {
    id: String,
    name: String,
    spec: Option<SpawnSpec>,
    projects: PathBuf,
    sessions: Mutex<Vec<Weak<ClaudeSession>>>,
    prepared: Mutex<Option<Prepared>>,
    catalogue: Mutex<Option<(Instant, PathBuf, session::Catalogue)>>,
    history: Arc<history::Cache>,
    views: history::ViewRequests,
    index_reads: Arc<history::IndexReads>,
}

impl Default for ClaudeAgent {
    fn default() -> Self {
        let home =
            env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
        let name = if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        };
        let executable = env::var_os("PATH")
            .into_iter()
            .flat_map(|paths| env::split_paths(&paths).collect::<Vec<_>>())
            .chain(home.iter().map(|home| home.join(".local/bin")))
            .map(|dir| dir.join(name))
            .find(|path| path.is_absolute() && path.is_file());
        let config = env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| home.map(|home| home.join(".claude")));
        Self::from_spec(
            executable.map(SpawnSpec::new),
            config.map(|dir| dir.join("projects")).unwrap_or_default(),
        )
    }
}

#[async_trait]
impl Agent for ClaudeAgent {
    fn validate_takeover(
        &self,
        content: &[arco_proto::ContentBlock],
        _cwd: &std::path::Path,
        _images: bool,
    ) -> arco_agent_api::Result<()> {
        session::prompt_blocks(content).map(|_| ())
    }

    fn id(&self) -> &str {
        &self.id
    }

    fn snapshot(&self) -> Option<AgentInfo> {
        let key = "ANTHROPIC_BASE_URL";
        let base_url = self
            .spec
            .as_ref()
            .and_then(|spec| {
                spec.env.iter().find_map(|(name, value)| {
                    (name == OsStr::new(key)
                        || (cfg!(windows) && name.to_string_lossy().eq_ignore_ascii_case(key)))
                    .then(|| value.clone())
                })
            })
            .or_else(|| env::var_os(key));
        let installed = self
            .spec
            .as_ref()
            .is_some_and(|spec| spec.program.is_file());
        Some(AgentInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            kind: AgentKind::Claude,
            installed,
            path: self
                .spec
                .as_ref()
                .map(|spec| spec.program.display().to_string()),
            folder: self.folder(),
            version: None,
            auth: account_info(None, base_url.as_deref().and_then(OsStr::to_str), false),
            capabilities: AgentCapabilities {
                image_input: true,
                mid_turn_input: true,
                resume: true,
                list_sessions: true,
                fork: arco_proto::ForkCapabilities {
                    whole: true,
                    at_turn: true,
                },
                history_edit: self.history_edit_capabilities(),
                side_question: true,
                mention_targets: false,
            },
            error: (!installed).then(|| "Claude Code executable not found".into()),
            rate_limits: Vec::new(),
            rate_limits_updated_at: None,
            rate_limits_source: None,
            rate_limits_external: false,
        })
    }

    async fn info(&self) -> AgentInfo {
        let probe = self
            .probe(None, &BTreeMap::new())
            .await
            .map(|(initialize, _)| initialize);
        let reply = probe.as_ref().ok();
        let account = reply.and_then(|reply| reply.get("account"));
        let error = probe.as_ref().err();
        let auth_required = error.is_some_and(|error| error.code == ErrorCode::AuthRequired);
        let base_url = self.configured_endpoint();
        let mut auth = account_info(
            account,
            base_url.as_deref().and_then(OsStr::to_str),
            auth_required,
        );
        if auth.state == AuthState::Unknown {
            auth.state = match self.signed_in().await {
                Some(true) => AuthState::Ok,
                Some(false) => AuthState::Required,
                None => AuthState::Unknown,
            };
        }
        if self.spec.is_some() {
            auth.methods = account::methods();
        }
        AgentInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            kind: AgentKind::Claude,
            installed: self
                .spec
                .as_ref()
                .is_some_and(|spec| spec.program.is_file()),
            path: self
                .spec
                .as_ref()
                .map(|spec| spec.program.display().to_string()),
            folder: self.folder(),
            version: reply_version(reply),
            auth,
            capabilities: AgentCapabilities {
                image_input: true,
                mid_turn_input: true,
                resume: true,
                list_sessions: true,
                fork: arco_proto::ForkCapabilities {
                    whole: true,
                    at_turn: true,
                },
                history_edit: self.history_edit_capabilities(),
                side_question: true,
                mention_targets: false,
            },
            error: error
                .filter(|_| !auth_required)
                .map(|error| error.message.clone()),
            rate_limits: Vec::new(),
            rate_limits_updated_at: None,
            rate_limits_source: None,
            rate_limits_external: false,
        }
    }

    fn history_edit_capabilities(&self) -> arco_proto::HistoryEditCapabilities {
        arco_proto::HistoryEditCapabilities {
            rollback_conversation: true,
            rewind_files: true,
            preview_rewind_files: true,
            ..Default::default()
        }
    }

    async fn rollback_conversation(
        &self,
        native_id: &str,
        cwd: Option<&Path>,
        before_turn_id: &str,
        last_seen_user_message_id: &str,
    ) -> Result<()> {
        history::validate_id(before_turn_id)
            .map_err(|_| bad_request("Invalid Claude message ID"))?;
        let (sink, _events) = tokio::sync::mpsc::unbounded_channel();
        let session = self.resume(native_id, cwd, BTreeMap::new(), sink).await?;
        let (root, id) = (self.projects.clone(), native_id.to_owned());
        let rewound = match disk(move || history::latest_user_rows(&root, &id)).await {
            Ok(newest)
                if newest
                    .first()
                    .is_some_and(|id| id == last_seen_user_message_id) =>
            {
                session.rewind_conversation(before_turn_id, &newest).await
            }
            Ok(_) => Err(bad_request(
                "The conversation changed. Reopen the message and try again",
            )),
            Err(error) => Err(error),
        };
        session.finish().await;
        rewound?;
        let (root, id) = (self.projects.clone(), native_id.to_owned());
        let target = before_turn_id.to_owned();
        if disk(move || history::was_rewound(&root, &id, &target)).await? {
            Ok(())
        } else {
            Err(AgentError::new(
                ErrorCode::Internal,
                "Claude Code closed before it saved the change. The conversation is unchanged.",
            ))
        }
    }

    async fn authenticate(&self, method_id: &str) -> Result<SignIn> {
        self.sign_in(method_id).await
    }

    async fn sign_out(&self, _method_id: Option<&str>) -> Result<Option<String>> {
        self.log_out().await.map(|()| None)
    }

    async fn forget_account(&self) -> bool {
        self.prepared.lock().unwrap().take();
        self.catalogue.lock().unwrap().take();
        true
    }

    async fn options(
        &self,
        cwd: Option<&Path>,
        selected: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        let (allowed, selected) = children::take(selected)?;
        let known = || {
            let catalogue = self.catalogue.lock().unwrap();
            let (created, path, catalogue) = catalogue.as_ref()?;
            let fresh = Some(path.as_path()) == cwd && created.elapsed() < DRAFT_TTL;
            (fresh && selected.contains_key("model"))
                .then(|| catalogue.select(&selected))
                .flatten()
        };
        let mut found = match known() {
            Some(options) => options,
            None => ToolServer::probe(self.probe(cwd, &selected)).await?.1,
        };
        children::show(&mut found.options, allowed);
        Ok(found)
    }

    async fn list(&self, _cursor: Option<String>) -> Result<SessionPage> {
        let root = self.projects.clone();
        Ok(SessionPage {
            incomplete: false,
            sessions: disk(move || history::list(&root)).await?,
            next_cursor: None,
        })
    }

    async fn history_view(
        &self,
        native_id: &str,
    ) -> Result<Option<Arc<dyn arco_agent_api::HistoryView>>> {
        self.views.get(&self.projects, native_id).await
    }

    async fn read(&self, native_id: &str, _cwd: Option<&Path>) -> Result<Transcript> {
        let root = self.projects.clone();
        let id = native_id.to_owned();
        let cache = self.history.clone();
        disk(move || history::read(&root, &id, &cache)).await
    }

    /// The index reads every conversation once and keeps nothing from that read. A session read
    /// again soon is still being written, so `IndexReads` continues it from the appended lines.
    async fn read_without_runtime(&self, native_id: &str) -> Result<Option<Transcript>> {
        let root = self.projects.clone();
        let id = native_id.to_owned();
        let reads = self.index_reads.clone();
        disk(move || reads.read(&root, &id).map(Some)).await
    }

    async fn warm_draft(
        &self,
        cwd: Option<&Path>,
        native_id: Option<&str>,
        options: &BTreeMap<String, String>,
    ) -> Result<()> {
        let (_, options) = children::take(options)?;
        let Some(cwd) = cwd.filter(|_| native_id.is_none()) else {
            return Ok(());
        };
        let (send, ready) = tokio::sync::oneshot::channel();
        {
            let mut slot = self.prepared.lock().unwrap();
            if slot.as_ref().is_some_and(|p| p.matches(cwd, &options)) {
                return Ok(());
            }
            *slot = Some(Prepared {
                created: Instant::now(),
                cwd: cwd.to_owned(),
                options: options.clone(),
                tools: arco_agent_api::children::PreparedTools::current(),
                ready,
            });
        }
        let (sink, events) = tokio::sync::mpsc::unbounded_channel();
        let session = self
            .launch(
                uuid()?,
                Some(cwd.to_owned()),
                LaunchMode::New,
                options.clone(),
                sink,
            )
            .await?;
        // If the slot expired or was replaced, release the unclaimed process.
        if let Err((session, _)) = send.send((session, events)) {
            session.detach().await;
        }
        Ok(())
    }

    async fn start(&self, req: StartRequest, sink: EventSink) -> Result<Arc<dyn Session>> {
        arco_agent_api::preparing_prompt();
        let (_, options) = children::take(&req.options)?;
        let prepared = self.prepared.lock().unwrap().take();
        let ready = match prepared {
            Some(p) if p.matches(&req.cwd, &options) => p
                .ready
                .await
                .ok()
                .filter(|(session, _)| !session.closed())
                .inspect(|_| p.tools.activate()),
            _ => None,
        };
        let session = if let Some((session, events)) = ready {
            session.activate(sink, events);
            session
        } else {
            self.launch(uuid()?, Some(req.cwd), LaunchMode::New, options, sink)
                .await?
        };
        if let Err(error) = arco_agent_api::settle_access(session.as_ref()).await {
            session.detach().await;
            return Err(error);
        }
        if let Err(error) = session.send(req.content).await {
            session.detach().await;
            return Err(error);
        }
        Ok(session)
    }

    async fn attach(
        &self,
        native_id: &str,
        cwd: Option<&Path>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        self.attach_with_options(native_id, cwd, BTreeMap::new(), sink)
            .await
    }

    fn defaults_revision(&self) -> Option<String> {
        arco_agent_api::file_revision(&Path::new(&self.folder()?).join("settings.json"))
    }

    fn resume_option_at_launch(&self, id: &str) -> bool {
        matches!(id, "effort" | "model" | "mode" | "speed" | "ultracode")
    }

    fn retry_option_on_resume(&self, id: &str, error: &AgentError) -> bool {
        matches!(id, "effort" | "speed")
            && error.code == ErrorCode::BadRequest
            && error.message == "Unsupported control request subtype: apply_flag_settings"
    }

    async fn attach_with_options(
        &self,
        native_id: &str,
        cwd: Option<&Path>,
        options: BTreeMap<String, String>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        Ok(self.resume(native_id, cwd, options, sink).await?)
    }

    async fn fork(
        &self,
        native_id: &str,
        cwd: Option<&Path>,
        turn_id: Option<&str>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        history::validate_id(native_id)?;
        let at_message_id = turn_id
            .map(|id| history::validate_id(id).map(|()| id.to_owned()))
            .transpose()?;
        let root = self.projects.clone();
        let id = native_id.to_owned();
        let stored = disk(move || history::original_cwd(&root, &id)).await?;
        let cwd = stored
            .or_else(|| cwd.map(Path::to_path_buf))
            .ok_or_else(|| {
                AgentError::new(
                    ErrorCode::NotResumable,
                    "Claude session has no known working directory",
                )
            })?;
        Ok(self
            .launch(
                uuid()?,
                Some(cwd),
                LaunchMode::Fork {
                    source_id: native_id.to_owned(),
                    at_message_id,
                },
                BTreeMap::new(),
                sink,
            )
            .await?)
    }

    async fn maintain(&self) {
        let mut slot = self.prepared.lock().unwrap();
        if slot
            .as_ref()
            .is_some_and(|p| p.created.elapsed() >= DRAFT_TTL)
        {
            *slot = None;
        }
    }

    async fn shutdown(&self) {
        self.prepared.lock().unwrap().take();
        let sessions = std::mem::take(&mut *self.sessions.lock().unwrap());
        for session in sessions.into_iter().filter_map(|session| session.upgrade()) {
            session.detach().await;
        }
    }
}

impl ClaudeAgent {
    fn configured_endpoint(&self) -> Option<std::ffi::OsString> {
        let key = "ANTHROPIC_BASE_URL";

        self.spec
            .as_ref()
            .and_then(|spec| {
                spec.env.iter().find_map(|(name, value)| {
                    (name == OsStr::new(key)
                        || (cfg!(windows) && name.to_string_lossy().eq_ignore_ascii_case(key)))
                    .then(|| value.clone())
                })
            })
            .or_else(|| env::var_os(key))
    }
}

async fn disk<T: Send + 'static>(read: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    arco_agent_api::blocking::run("claude.history", read).await
}

fn string<'value>(value: &'value Value, key: &str) -> Option<&'value str> {
    value.get(key)?.as_str()
}

fn bad_request(message: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::BadRequest, message)
}

fn io_error(error: io::Error) -> AgentError {
    AgentError::new(ErrorCode::Internal, error.to_string())
}

fn uuid() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|error| AgentError::new(ErrorCode::Internal, error.to_string()))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut id = String::with_capacity(36);
    use std::fmt::Write;
    for (index, byte) in bytes.iter().enumerate() {
        if matches!(index, 4 | 6 | 8 | 10) {
            id.push('-');
        }
        write!(id, "{byte:02x}").unwrap();
    }
    Ok(id)
}

mod identity;
mod preparation;
use identity::*;
