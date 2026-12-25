pub mod async_questions;
mod binary;
mod catalog;
mod interaction;
#[cfg(test)]
mod live;
mod login;
mod mapping;
mod session;
mod side_chat;

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use arco_agent_api::{
    Agent, AgentError, AgentOptions, EventSink, Result, Session, SessionPage, SideChat,
    SideChatSource, SignIn, StartRequest, Transcript, WireLog, async_trait, gateway_origin,
    jsonrpc::{self, Incoming, Peer, RemoteError, Version},
    process::{Process, SpawnSpec},
};
use arco_proto::{
    AgentAuth, AgentCapabilities, AgentInfo, AgentKind, AuthMethod, AuthState,
    HistoryEditCapabilities, ItemKind, MentionTarget, RateLimit, rpc::ErrorCode,
};
use serde_json::{Value, json};
use session::Live;
use tokio::sync::Mutex as AsyncMutex;

pub use binary::{installed_binaries, resolve_binary};
pub use mapping::{
    command_line, image_content, is_child_call, recorded_child_call, recorded_file_change,
    recorded_image, recorded_item, user_content,
};
pub use side_chat::supports_side_chat;

const SOURCE_KINDS: &[&str] = &[
    "cli",
    "vscode",
    "exec",
    "appServer",
    "subAgent",
    "subAgentReview",
    "subAgentCompact",
    "subAgentThreadSpawn",
    "subAgentOther",
    "unknown",
];
const TIMEOUT: Duration = Duration::from_secs(60);

pub fn valid_model_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./:".contains(&b))
}

type HomeLookup = Arc<dyn Fn(&str) -> Result<Option<PathBuf>> + Send + Sync>;

pub struct CodexAgent {
    id: String,
    name: String,
    folder: Option<PathBuf>,
    spec: Option<SpawnSpec>,
    missing_binary_message: &'static str,
    apps: AsyncMutex<HashMap<Option<PathBuf>, Arc<App>>>,
    home_lookup: Option<HomeLookup>,
    managed_mcp: Vec<String>,
}

impl CodexAgent {
    pub fn new(binary: Option<PathBuf>) -> Self {
        Self::from_config(binary.as_deref(), SpawnSpec::new)
    }

    pub fn from_config(binary: Option<&Path>, spec: impl FnOnce(PathBuf) -> SpawnSpec) -> Self {
        let mut agent = Self::from_spec(resolve_binary(binary).map(spec));
        if agent.spec.is_none() {
            agent.missing_binary_message = binary::missing_binary_message(binary);
        }
        agent
    }

    pub fn from_spec(spec: Option<SpawnSpec>) -> Self {
        Self {
            id: "codex".into(),
            name: "Codex".into(),
            folder: None,
            spec,
            missing_binary_message: "Codex executable not found",
            apps: AsyncMutex::new(HashMap::new()),
            home_lookup: None,
            managed_mcp: Vec::new(),
        }
    }

    /// Give an independently configured Codex home its own identity and app-server pool.
    pub fn with_profile(mut self, id: String, name: String, home: &Path) -> Self {
        self.id = id;
        self.name = name;
        if let Some(spec) = &mut self.spec {
            // Windows ignores case in environment keys. Never let an alias select another home.
            spec.env.retain(|key, _| {
                !key.to_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("CODEX_HOME"))
            });
            spec.env
                .insert("CODEX_HOME".into(), home.as_os_str().to_owned());
        }
        self.in_folder(home.to_owned())
    }

    /// The folder that Codex uses unless its launch settings name another.
    pub fn in_folder(mut self, folder: PathBuf) -> Self {
        self.folder = Some(folder);
        self
    }

    fn folder(&self) -> Option<String> {
        let folder = self.folder.as_ref()?;
        Some(mapping::display_path(&folder.to_string_lossy()))
    }

    /// Shared history is readable across homes, but launch permissions are not shared.
    pub fn with_managed_mcp(mut self, args: Vec<String>) -> Self {
        self.managed_mcp = args;
        self
    }

    pub fn with_home_lookup(
        mut self,
        lookup: impl Fn(&str) -> Result<Option<PathBuf>> + Send + Sync + 'static,
    ) -> Self {
        self.home_lookup = Some(Arc::new(lookup));
        self
    }

    async fn thread_home(&self, native_id: &str) -> Result<Option<PathBuf>> {
        let Some(lookup) = self.home_lookup.clone() else {
            return Ok(None);
        };
        let id = native_id.to_owned();
        arco_agent_api::blocking::run("codex.home", move || lookup(&id)).await
    }

    async fn app_for(&self, native_id: &str) -> Result<Arc<App>> {
        self.app_in(self.thread_home(native_id).await?).await
    }

    async fn app(&self) -> Result<Arc<App>> {
        self.app_in(None).await
    }

    fn runtime_spec(&self, home: Option<&Path>) -> Result<SpawnSpec> {
        let mut spec = self
            .spec
            .clone()
            .ok_or_else(|| unavailable(self.missing_binary_message))?;
        if let Some(root) = home {
            spec.env
                .insert("CODEX_HOME".into(), root.as_os_str().to_owned());
        } else {
            spec.args
                .extend(self.managed_mcp.iter().map(std::ffi::OsString::from));
        }
        Ok(spec)
    }

    async fn app_in(&self, home: Option<PathBuf>) -> Result<Arc<App>> {
        let mut apps = self.apps.lock().await;
        if let Some(app) = apps
            .get(&home)
            .filter(|app| !app.state.lock().unwrap().closed)
        {
            return Ok(Arc::clone(app));
        }
        let app = App::start(self.runtime_spec(home.as_deref())?).await?;
        apps.insert(home, Arc::clone(&app));
        Ok(app)
    }
}

#[test]
fn shared_history_does_not_inherit_managed_mcp() {
    let agent = CodexAgent::from_spec(Some(SpawnSpec::new("codex")))
        .with_managed_mcp(vec!["-c".into(), "mcp_servers.demo={}".into()]);
    assert_eq!(agent.runtime_spec(None).unwrap().args.len(), 2);
    let other = agent.runtime_spec(Some(Path::new("other"))).unwrap();
    assert!(other.args.is_empty());
    assert_eq!(other.env[std::ffi::OsStr::new("CODEX_HOME")], "other");
}

impl Default for CodexAgent {
    fn default() -> Self {
        Self::new(None)
    }
}

fn needs_thread_read(error: &AgentError, id: &str) -> bool {
    error.code == ErrorCode::NotResumable
        || (error.code == ErrorCode::Internal
            && error
                .message
                .strip_prefix("JSON-RPC error -32600: thread not loaded: ")
                == Some(id))
}

#[test]
fn cold_thread_uses_the_disk_capable_rpc_only_for_the_requested_thread() {
    let error = AgentError::new(
        ErrorCode::Internal,
        "JSON-RPC error -32600: thread not loaded: t1",
    );
    assert!(needs_thread_read(&error, "t1"));
    assert!(!needs_thread_read(&error, "t2"));
    assert!(!needs_thread_read(
        &AgentError::new(
            ErrorCode::Internal,
            "JSON-RPC error -32600: invalid request"
        ),
        "t1"
    ));
    assert!(needs_thread_read(
        &AgentError::new(ErrorCode::NotResumable, "unknown method"),
        "t1"
    ));
}

#[derive(Default)]
struct AppState {
    closed: bool,
    threads: HashMap<String, Weak<Live>>,
    children: HashMap<String, runtime::Child>,
    side_threads: HashMap<String, Weak<side_chat::Side>>,
    side_closures: HashMap<String, side_chat::Release>,
    account_revision: u64,
    limits: BTreeMap<String, Value>,
    limits_revision: u64,
    logins: login::Logins,
}

const MODEL_TTL: Duration = Duration::from_secs(30);

struct App {
    runtime_id: u64,
    manual_models: Vec<String>,
    prepared_models: AsyncMutex<Option<(std::time::Instant, Vec<Value>)>>,
    peer: Peer,
    version: OnceLock<String>,
    state: Mutex<AppState>,
    side_requests: Arc<tokio::sync::Semaphore>,
}

fn transport_error(error: jsonrpc::Error) -> AgentError {
    match &error {
        jsonrpc::Error::Remote(remote) => {
            let code = match remote.code {
                401 => ErrorCode::AuthRequired,
                -32602 => ErrorCode::BadRequest,
                -32601 => ErrorCode::NotResumable,
                _ => ErrorCode::Internal,
            };
            AgentError::new(code, error.to_string())
        }
        _ => unavailable(error.to_string()),
    }
}

fn unavailable(message: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::AgentUnavailable, message)
}

fn bad_request(message: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::BadRequest, message)
}

mod identity;
mod provider;
use identity::*;
mod runtime;
