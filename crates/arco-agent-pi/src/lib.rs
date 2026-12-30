//! Pi through its own RPC mode. A conversation that is worked on has one `pi --mode rpc` process.
//! Stored conversations are read from Pi's session files, so looking at them starts nothing.

use std::{
    collections::BTreeMap,
    fmt::Display,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use arco_agent_api::{
    Agent, AgentError, AgentOptions, EventSink, Result, Session, SessionEvent, SessionPage, SignIn,
    StartRequest, Transcript, async_trait,
    children::{self as tools, ToolServer},
    process::{self, SpawnSpec},
};
use arco_proto::{
    AgentAuth, AgentCapabilities, AgentInfo, AgentKind, AuthState, ForkCapabilities, rpc::ErrorCode,
};
use serde_json::Value;
use tokio::sync::{OnceCell, mpsc, oneshot};
use tokio::time::Instant;

mod access;
mod account;
mod children;
mod history;
mod items;
mod options;
mod rpc;
mod services;
mod session;

pub use history::{
    Follower, agent_folder, read_file, record, session_files, session_id, sessions_folder,
};
use services::place;
pub use services::{KeyOf, Services, addresses, is_built_in};
use session::{Launch, PiSession};

/// How long a process waits for the first message of a conversation that is being written.
const DRAFT: Duration = Duration::from_secs(60);

type Ready = (Arc<PiSession>, mpsc::UnboundedReceiver<SessionEvent>);

/// A process that was started while the user still wrote the first message.
struct Prepared {
    created: Instant,
    cwd: PathBuf,
    options: BTreeMap<String, String>,
    /// Names the tool server that it was started with.
    tools: arco_agent_api::children::PreparedTools,
    ready: oneshot::Receiver<Ready>,
}

impl Prepared {
    fn fits(&self, cwd: &Path, options: &BTreeMap<String, String>) -> bool {
        self.created.elapsed() < DRAFT
            && self.cwd == cwd
            && &self.options == options
            && self.tools.fits()
    }

    async fn discard(slot: Option<Self>) {
        if let Some(mut held) = slot {
            // Close first so a concurrent launch either hands us the session or detaches it itself.
            held.ready.close();
            if let Ok((session, _)) = held.ready.try_recv() {
                session.detach().await;
            }
        }
    }
}

fn launch_options(options: &BTreeMap<String, String>) -> Result<(bool, BTreeMap<String, String>)> {
    let (allowed, mut options) = tools::take(options)?;
    // The core can fill in Pi's default access between warming a draft and sending it.
    let key = arco_proto::ACCESS_OPTION;
    if options.get(key).and_then(|v| access::Access::read(v)) == Some(access::Access::default()) {
        options.remove(key);
    }
    Ok((allowed, options))
}

pub struct PiAgent {
    spec: SpawnSpec,
    connector: Option<arco_proto::rpc::McpServer>,
    sessions_folder: PathBuf,
    sessions: Mutex<Vec<Weak<PiSession>>>,
    prepared: Mutex<Option<Prepared>>,
    version: OnceCell<Option<String>>,
    ready: account::Ready,
    services: Services,
    used: Arc<services::UsedServices>,
    /// What `used` found when Pi was last looked at.
    providers: Mutex<services::Used>,
}

impl PiAgent {
    /// `spec.args` go to every process after Arco's own. The program may be missing.
    pub fn new(spec: SpawnSpec, sessions_folder: PathBuf) -> Self {
        Self {
            spec,
            connector: None,
            sessions_folder,
            sessions: Mutex::default(),
            prepared: Mutex::default(),
            version: OnceCell::new(),
            ready: account::Ready::default(),
            services: Services::new(Vec::new(), PathBuf::new(), Arc::new(|_| None)),
            used: Arc::default(),
            providers: Mutex::default(),
        }
    }

    /// Connects every process to these model services.
    pub fn with_services(mut self, services: Services) -> Self {
        self.services = services;
        self
    }

    pub fn with_connector(mut self, connector: Option<arco_proto::rpc::McpServer>) -> Self {
        self.connector = connector;
        self
    }

    fn installed(&self) -> bool {
        self.spec.program.is_file()
    }

    fn program(&self) -> Result<SpawnSpec> {
        if self.installed() {
            return Ok(self.spec.clone());
        }
        let program = self.spec.program.display();
        Err(rpc::unavailable(format!("Pi was not found: {program}")))
    }

    async fn launch(
        &self,
        cwd: Option<PathBuf>,
        mode: Launch,
        options: &BTreeMap<String, String>,
        sink: EventSink,
    ) -> Result<Arc<PiSession>> {
        if let Some(cwd) = cwd.as_deref().filter(|cwd| !cwd.is_dir()) {
            // Without the folder the start fails and blames the program.
            return Err(rpc::unavailable(format!(
                "The folder of this conversation no longer exists: {}",
                cwd.display()
            )));
        }
        let mut spec = self.program()?;
        access::attach(&mut spec, self.services.folder())?;
        children::attach(&mut spec, self.services.folder())?;
        if let Some(server) = self.connector.as_ref().filter(|s| s.enabled) {
            let script = place(
                self.services.folder(),
                "connector.ts",
                include_bytes!("connector.ts"),
            )?;
            spec.args.extend(["--extension".into(), script.into()]);
            let config =
                serde_json::json!({"name":server.name,"command":server.command,"args":server.args});
            spec.env
                .insert("ARCO_MCP_CONNECTOR".into(), config.to_string().into());
        }
        self.services.attach(&mut spec)?;
        let names = self.services.names();
        let session = PiSession::launch(spec, cwd, mode, options, names, sink).await?;
        *self.ready.lock().unwrap() = Some(session.providers());
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|session| session.strong_count() > 0);
        sessions.push(Arc::downgrade(&session));
        Ok(session)
    }

    /// Starts Pi in `cwd` ahead of a first message, which then takes this process over.
    async fn prepare(
        &self,
        cwd: &Path,
        options: &BTreeMap<String, String>,
    ) -> Result<Option<AgentOptions>> {
        let (send, ready) = oneshot::channel();
        let previous = {
            let mut slot = self.prepared.lock().unwrap();
            if slot.as_ref().is_some_and(|held| held.fits(cwd, options)) {
                return Ok(None);
            }
            slot.replace(Prepared {
                created: Instant::now(),
                cwd: cwd.into(),
                options: options.clone(),
                tools: arco_agent_api::children::PreparedTools::current(),
                ready,
            })
        };
        Prepared::discard(previous).await;
        let (sink, events) = mpsc::unbounded_channel();
        let session = self
            .launch(Some(cwd.into()), Launch::New, options, sink)
            .await?;
        let shown = session.agent_options();
        if let Err((session, _)) = send.send((session, events)) {
            session.detach().await;
        }
        Ok(Some(shown))
    }

    async fn locate(&self, id: &str) -> Result<PathBuf> {
        let (root, id) = (self.sessions_folder.clone(), id.to_owned());
        disk(move || history::locate(&root, &id))
            .await?
            .ok_or_else(|| AgentError::new(ErrorCode::NotFound, "Pi has no such session"))
    }

    async fn stored(&self, id: &str) -> Result<Transcript> {
        let path = self.locate(id).await?;
        disk(move || history::read(&path)).await
    }

    fn describe(&self, version: Option<String>) -> AgentInfo {
        let installed = self.installed();
        AgentInfo {
            id: self.id().into(),
            name: "Pi".into(),
            kind: AgentKind::Acp,
            installed,
            path: installed.then(|| self.spec.program.display().to_string()),
            folder: self.folder(),
            version,
            auth: if installed {
                let ready = self.ready.lock().unwrap();
                let used = self.providers.lock().unwrap();
                account::describe(ready.as_deref(), &self.services, &used)
            } else {
                AgentAuth::default()
            },
            capabilities: AgentCapabilities {
                image_input: true,
                mid_turn_input: true,
                resume: true,
                list_sessions: true,
                fork: ForkCapabilities {
                    whole: true,
                    at_turn: false,
                },
                history_edit: self.history_edit_capabilities(),
                side_question: false,
                mention_targets: false,
            },
            error: (!installed).then(|| "Pi executable not found".into()),
            rate_limits: Vec::new(),
            rate_limits_updated_at: None,
            rate_limits_source: None,
            rate_limits_external: false,
        }
    }

    fn folder(&self) -> Option<String> {
        let folder = agent_folder(|variable| {
            let own = self.spec.env.get(std::ffi::OsStr::new(variable)).cloned();
            own.or_else(|| std::env::var_os(variable))
                .map(PathBuf::from)
        });
        Some(folder?.display().to_string())
    }

    /// Pi itself, without the arguments the user adds to conversations.
    fn own_command(&self) -> Result<SpawnSpec> {
        let mut spec = rpc::launch(self.program()?);
        // Only the script in front of the user's own arguments belongs to the program.
        let own = spec.args.len() - self.spec.args.len();
        spec.args.truncate(own);
        Ok(spec)
    }

    async fn read_version(&self) -> Option<String> {
        let mut spec = self.own_command().ok()?;
        spec.args.push("--version".into());
        let output = process::run(spec, Duration::from_secs(15)).await.ok()?;
        let version = output.stdout.lines().next()?.trim().trim_start_matches('v');
        (output.status.success() && version.starts_with(|c: char| c.is_ascii_digit()))
            .then(|| version.to_owned())
    }
}

#[async_trait]
impl Agent for PiAgent {
    fn validate_takeover(
        &self,
        content: &[arco_proto::ContentBlock],
        _cwd: &Path,
        _images: bool,
    ) -> Result<()> {
        session::prompt(content).map(drop)
    }

    fn id(&self) -> &str {
        "pi"
    }

    fn snapshot(&self) -> Option<AgentInfo> {
        Some(self.describe(self.version.get().cloned().flatten()))
    }

    async fn info(&self) -> AgentInfo {
        if !self.installed() {
            return self.describe(None);
        }
        let (root, used) = (self.sessions_folder.clone(), self.used.clone());
        let (version, (), used) = tokio::join!(
            self.version.get_or_init(|| self.read_version()),
            self.look_for_credentials(),
            disk(move || Ok(used.read(&root))),
        );
        *self.providers.lock().unwrap() = used.unwrap_or_default();
        self.describe(version.clone())
    }

    fn process_auth(&self) -> Option<AuthState> {
        let ready = self.ready.lock().unwrap();
        ready.as_deref().map(|ready| account::state_of(Some(ready)))
    }

    async fn authenticate(&self, method_id: &str) -> Result<SignIn> {
        self.sign_in(method_id)
    }

    async fn sign_out(&self, method_id: Option<&str>) -> Result<Option<String>> {
        let provider = method_id.ok_or_else(|| bad_request("Name the provider to sign out of"))?;
        self.log_out(provider).await
    }

    async fn forget_account(&self) -> bool {
        let held = self.prepared.lock().unwrap().take();
        self.ready.lock().unwrap().take();
        Prepared::discard(held).await;
        true
    }

    async fn options(
        &self,
        cwd: Option<&Path>,
        selected: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        let home = std::env::home_dir();
        let cwd = cwd
            .map(Path::to_owned)
            .or(home)
            .ok_or_else(|| bad_request("Pi needs a folder to start in"))?;
        let (allowed, selected) = launch_options(selected)?;
        let mut found = match self.prepare(&cwd, &selected).await? {
            Some(options) => options,
            // A process for this folder is starting. Its options would take a second one to read here.
            None => {
                let (sink, _events) = mpsc::unbounded_channel();
                let launch = self.launch(Some(cwd), Launch::New, &selected, sink);
                let session = ToolServer::probe(launch).await?;
                let options = session.agent_options();
                session.detach().await;
                options
            }
        };
        tools::show(&mut found.options, allowed);
        Ok(found)
    }

    fn defaults_revision(&self) -> Option<String> {
        arco_agent_api::file_revision(&Path::new(&self.folder()?).join("settings.json"))
    }

    fn keeps_settings(&self) -> bool {
        true
    }

    async fn list(&self, _cursor: Option<String>) -> Result<SessionPage> {
        let root = self.sessions_folder.clone();
        disk(move || {
            let mut sessions = Vec::new();
            for path in session_files(&root).map_err(internal)? {
                if let Some(id) = session_id(&path)
                    && let Some(record) = record(&path, id)?
                {
                    sessions.push(record);
                }
            }
            sessions.sort_by_key(|record| std::cmp::Reverse(record.updated_at));
            Ok(SessionPage {
                sessions,
                ..SessionPage::default()
            })
        })
        .await
    }

    async fn read(&self, native_id: &str, _cwd: Option<&Path>) -> Result<Transcript> {
        self.stored(native_id).await
    }

    async fn read_without_runtime(&self, native_id: &str) -> Result<Option<Transcript>> {
        self.stored(native_id).await.map(Some)
    }

    async fn warm_draft(
        &self,
        cwd: Option<&Path>,
        native_id: Option<&str>,
        options: &BTreeMap<String, String>,
    ) -> Result<()> {
        let (_, options) = launch_options(options)?;
        if let Some(cwd) = cwd.filter(|_| native_id.is_none()) {
            self.prepare(cwd, &options).await?;
        }
        Ok(())
    }

    async fn start(&self, req: StartRequest, sink: EventSink) -> Result<Arc<dyn Session>> {
        arco_agent_api::preparing_prompt();
        let (_, options) = launch_options(&req.options)?;
        let held = self.prepared.lock().unwrap().take();
        let ready = match held {
            Some(held) if held.fits(&req.cwd, &options) => held
                .ready
                .await
                .ok()
                .filter(|(session, _)| !session.closed())
                .inspect(|_| held.tools.activate()),
            other => {
                Prepared::discard(other).await;
                None
            }
        };
        let session = match ready {
            Some((session, events)) => {
                session.activate(sink, events);
                session
            }
            None => {
                self.launch(Some(req.cwd), Launch::New, &options, sink)
                    .await?
            }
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
        let path = self.locate(native_id).await?;
        let cwd = cwd.map(Path::to_owned);
        let mode = Launch::Resume(path);
        Ok(self.launch(cwd, mode, &BTreeMap::new(), sink).await?)
    }

    async fn fork(
        &self,
        native_id: &str,
        cwd: Option<&Path>,
        turn_id: Option<&str>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        if turn_id.is_some() {
            return Err(bad_request("Pi only copies whole conversations here"));
        }
        let path = self.locate(native_id).await?;
        let cwd = cwd.map(Path::to_owned);
        let mode = Launch::Fork(path);
        Ok(self.launch(cwd, mode, &BTreeMap::new(), sink).await?)
    }

    async fn maintain(&self) {
        let expired = self
            .prepared
            .lock()
            .unwrap()
            .take_if(|held| held.created.elapsed() >= DRAFT);
        Prepared::discard(expired).await;
    }

    async fn shutdown(&self) {
        let held = self.prepared.lock().unwrap().take();
        Prepared::discard(held).await;
        let sessions = std::mem::take(&mut *self.sessions.lock().unwrap());
        for session in sessions.into_iter().filter_map(|session| session.upgrade()) {
            session.finish().await;
        }
    }
}

async fn disk<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    arco_agent_api::blocking::run("pi.history", work).await
}

fn string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

fn bad_request(message: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::BadRequest, message)
}

fn internal(error: impl Display) -> AgentError {
    AgentError::new(ErrorCode::Internal, error.to_string())
}

fn uuid() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(internal)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let parts = [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ];
    Ok(parts.join("-"))
}
