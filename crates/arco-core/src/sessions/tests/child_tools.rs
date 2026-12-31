//! The child tools as an agent other than Codex meets them: over the tool server of its session.
use super::*;
use arco_agent_api::{Agent, AgentOptions, EventSink, SessionPage, children::ToolServer};
use serde_json::{Value, json};

mod messages;
pub(super) mod outcomes;

/// An agent of the given name. Its sessions run with full access and answer when told to.
pub(super) struct Fake {
    id: &'static str,
    world: Arc<World>,
}

/// What a session was started with: its agent, options and first words.
type Started = (String, BTreeMap<String, String>, String);
type SteerReply = mpsc::UnboundedSender<arco_agent_api::SubmissionReply>;

#[derive(Default)]
pub(super) struct World {
    pub(super) started: Mutex<Vec<Started>>,
    sinks: Mutex<HashMap<String, EventSink>>,
    servers: Mutex<HashMap<String, ToolServer>>,
    computers: Mutex<HashMap<String, ToolServer>>,
    /// What began a turn, by session.
    pub(super) sent: Mutex<Vec<(String, String)>>,
    /// What joined one.
    pub(super) steered: Mutex<Vec<(String, String)>>,
    pub(super) stopped: Mutex<Vec<String>>,
    /// The running turns that take input.
    pub(super) turns: Mutex<HashMap<String, String>>,
    /// The sessions whose agent writes something that a message would cut short.
    writing: Mutex<HashSet<String>>,
    /// Why the next messages do not arrive.
    pub(super) refusals: Mutex<VecDeque<ErrorCode>>,
    /// The access that a session has now, if the user changed it.
    raised: Mutex<HashMap<String, String>>,
    /// The folder that each session works in.
    pub(super) folders: Mutex<HashMap<String, std::path::PathBuf>>,
    /// How many processes a session left running.
    pub(super) left_running: Mutex<HashMap<String, usize>>,
    /// The program behind a session, where it is not one of its own.
    pub(super) programs: Mutex<HashMap<String, u32>>,
    pub(super) closed: Mutex<Vec<String>>,
    /// Sessions take note of a stop and go on for now.
    pub(super) slow_to_stop: Mutex<bool>,
    /// A stop returns only once Arco has seen the end of the turn, as with Codex.
    pub(super) slow_to_confirm: Mutex<bool>,
    /// Holds sessions back while they start.
    pub(super) gate: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
    /// No session starts. This says whether the agent may have got its task before that.
    pub(super) refuses: Mutex<Option<bool>>,
    /// What the agent's own history holds, by session.
    pub(super) histories: Mutex<HashMap<String, Vec<ItemDraft>>>,
    /// A turn drops what joined it as soon as it was accepted, because it is over.
    pub(super) drops_at_once: Mutex<bool>,
    /// A message that joins a turn is confirmed only when this opens, as with AGY.
    pub(super) receipts: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
    /// A message that joins a turn shows, and its receipt is given up when this opens.
    pub(super) lost_receipts: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
    pub(super) late_steer: Mutex<Option<tokio::sync::oneshot::Sender<SteerReply>>>,
    /// The agent does not answer when it is told to stop.
    pub(super) fails_to_stop: Mutex<bool>,
    stop_receipt: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
    /// The agent's history cannot be read now.
    pub(super) fails_to_read: Mutex<bool>,
}

pub(super) struct Live {
    id: String,
    /// The option that says what the agent does without asking, and its value.
    access: (&'static str, String),
    world: Arc<World>,
}

impl Live {
    /// Shows a message like a real agent does, once it has it.
    fn takes(&self, content: Vec<ContentBlock>, joins: Option<&str>) -> Result<()> {
        arco_agent_api::claim_prompt(self)?;
        if let Some(code) = self.world.refusals.lock().unwrap().pop_front() {
            return Err(AgentError::new(code, "The agent refused it"));
        }
        let list = match joins {
            Some(_) => &self.world.steered,
            None => &self.world.sent,
        };
        let count = {
            let mut list = list.lock().unwrap();
            list.push((self.id.clone(), said(&content)));
            list.len()
        };
        let id = match joins {
            Some(_) => format!("{}-joined-{count}", self.id),
            None => format!("{}-sent-{count}", self.id),
        };
        // The local echo keeps file hints even when the wire format omits them.
        let message = ItemDraft {
            turn_id: Some(joins.unwrap_or(&id).into()),
            id,
            ts: None,
            kind: ItemKind::user(content),
        };
        let sinks = self.world.sinks.lock().unwrap();
        let _ = sinks[&self.id].send(SessionEvent::Item(message));
        let _ = sinks[&self.id].send(SessionEvent::Status(ThreadStatus::Running));
        Ok(())
    }
}

fn said(content: &[ContentBlock]) -> String {
    crate::transcript::user_text(content).into_owned()
}

impl Fake {
    fn open(&self, id: String, options: &BTreeMap<String, String>, sink: EventSink) -> Arc<Live> {
        if let Some(server) = ToolServer::computer() {
            self.world
                .computers
                .lock()
                .unwrap()
                .insert(id.clone(), server);
        }
        if let Some(server) = ToolServer::offered() {
            self.world
                .servers
                .lock()
                .unwrap()
                .insert(id.clone(), server);
        }
        self.world.sinks.lock().unwrap().insert(id.clone(), sink);
        let key = if self.id == "pi" { "access" } else { "mode" };
        let access = options.get(key).cloned().unwrap_or("default".into());
        Arc::new(Live {
            id,
            access: (key, access),
            world: self.world.clone(),
        })
    }
}

#[arco_agent_api::async_trait]
impl Agent for Fake {
    fn id(&self) -> &str {
        self.id
    }
    async fn info(&self) -> AgentInfo {
        let mut info = crate::registry::disabled_info(self.id);
        info.installed = true;
        info.capabilities.mid_turn_input = true;
        info
    }
    async fn authenticate(&self, _: &str) -> Result<arco_agent_api::SignIn> {
        unreachable!()
    }
    async fn options(
        &self,
        _: Option<&Path>,
        selected: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        if self.id == SPEED_ACCOUNT {
            let model = selected
                .get("model")
                .map_or("gpt-6.3-astra", String::as_str);
            let mut tiers = vec![
                json!({"value":"default","name":"Standard"}),
                json!({"value":"priority","name":"Fast"}),
            ];
            if model == "gpt-6.2-sol" {
                tiers.push(json!({"value":"ultrafast","name":"Ultrafast"}));
            }
            let options = json!([
                {"id":"model","name":"Model","category":"model","currentValue":model,"choices":[
                    {"value":"gpt-6.3-astra","name":"GPT-6.3-Astra"},
                    {"value":"gpt-6.2-sol","name":"GPT-6.2-Sol"}]},
                {"id":"effort","name":"Effort","category":"thought_level","currentValue":"xhigh",
                    "choices":[{"value":"xhigh","name":"Extra high"}]},
                {"id":"serviceTier","name":"Speed","category":"other","currentValue":"default",
                    "choices":tiers}
            ]);
            return Ok(AgentOptions {
                options: serde_json::from_value(options).unwrap(),
                commands: vec![],
            });
        }
        Err(internal("It has not said what it offers"))
    }
    async fn list(&self, _: Option<String>) -> Result<SessionPage> {
        Ok(Default::default())
    }
    async fn read(&self, id: &str, _: Option<&Path>) -> Result<Transcript> {
        if *self.world.fails_to_read.lock().unwrap() {
            return Err(AgentError::new(
                ErrorCode::AgentUnavailable,
                "database is locked",
            ));
        }
        let items = self.world.histories.lock().unwrap().get(id).cloned();
        Ok(Transcript {
            items: items.unwrap_or_default(),
            ..Transcript::default()
        })
    }
    async fn start(&self, request: StartRequest, sink: EventSink) -> Result<Arc<dyn Session>> {
        arco_agent_api::preparing_prompt();
        let words = said(&request.content);
        let count = {
            let mut started = self.world.started.lock().unwrap();
            started.push((self.id.into(), request.options.clone(), words));
            started.len()
        };
        let gate = self.world.gate.lock().unwrap().clone();
        if let Some(gate) = gate.filter(|_| count > 1) {
            gate.acquire().await.unwrap().forget();
        }
        if let Some(written) = *self.world.refuses.lock().unwrap() {
            if written {
                arco_agent_api::writing_prompt(None);
            }
            let why = "The agent did not start";
            return Err(AgentError::new(ErrorCode::AuthRequired, why));
        }
        let id = format!("s{count}");
        let mut folders = self.world.folders.lock().unwrap();
        folders.insert(id.clone(), request.cwd.clone());
        drop(folders);
        let session = self.open(id, &request.options, sink);
        arco_agent_api::claim_prompt(session.as_ref())?;
        Ok(session)
    }
    async fn attach(
        &self,
        id: &str,
        _: Option<&Path>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        Ok(self.open(id.into(), &BTreeMap::new(), sink))
    }
    async fn fork(
        &self,
        id: &str,
        _: Option<&Path>,
        _: Option<&str>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        Ok(self.open(format!("{id}-copy"), &BTreeMap::new(), sink))
    }
    async fn shutdown(&self) {}
}

#[arco_agent_api::async_trait]
impl Session for Live {
    fn native_id(&self) -> &str {
        &self.id
    }
    fn current_options(&self) -> Option<Vec<ConfigOption>> {
        let (id, value) = &self.access;
        let raised = self.world.raised.lock().unwrap().get(&self.id).cloned();
        let value = raised.as_ref().unwrap_or(value);
        let access = json!({"id":id,"name":"Access","category":"mode","currentValue":value,
            "choices":[]});
        Some(vec![
            serde_json::from_value(access).unwrap(),
            // As from Codex, which cannot tell what the core decided.
            arco_agent_api::children::option(false),
        ])
    }
    fn steerable_turn(&self) -> Option<String> {
        self.world.turns.lock().unwrap().get(&self.id).cloned()
    }
    fn joins_between_steps(&self) -> bool {
        !self.world.writing.lock().unwrap().contains(&self.id)
    }
    async fn steer(&self, turn: &str, content: Vec<ContentBlock>) -> Result<()> {
        if self.steerable_turn().as_deref() != Some(turn) {
            return Err(AgentError::new(ErrorCode::Busy, "The turn is over"));
        }
        arco_agent_api::writing_prompt(Some(turn));
        let receipts = self.world.receipts.lock().unwrap().clone();
        if let Some(receipts) = receipts {
            receipts.acquire().await.unwrap().forget();
        }
        self.takes(content, Some(turn))?;
        if let Some(late) = self.world.late_steer.lock().unwrap().take() {
            late.send(arco_agent_api::SUBMISSION_REPLY.with(Clone::clone))
                .unwrap();
        }
        let lost = self.world.lost_receipts.lock().unwrap().clone();
        if let Some(lost) = lost {
            lost.acquire().await.unwrap().forget();
            let why = "The agent did not confirm it";
            return Err(AgentError::new(ErrorCode::DeliveryUnknown, why));
        }
        if *self.world.drops_at_once.lock().unwrap() {
            let count = self.world.steered.lock().unwrap().len();
            let item_id = format!("{}-joined-{count}", self.id);
            let sink = self.world.sinks.lock().unwrap()[&self.id].clone();
            let _ = sink.send(SessionEvent::Unread { item_id });
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    }
    async fn send(&self, content: Vec<ContentBlock>) -> Result<()> {
        self.takes(content, None)
    }
    async fn interrupt(&self) -> Result<()> {
        let receipt = self.world.stop_receipt.lock().unwrap().take();
        if let Some(receipt) = receipt {
            receipt.acquire().await.unwrap().forget();
        }
        if *self.world.fails_to_stop.lock().unwrap() {
            return Err(AgentError::new(
                ErrorCode::AgentUnavailable,
                "It did not answer",
            ));
        }
        self.world.stopped.lock().unwrap().push(self.id.clone());
        if *self.world.slow_to_stop.lock().unwrap() {
            return Ok(());
        }
        let end = ItemDraft::turn_end("stopped", StopReason::Cancelled, None, None, None);
        let sink = self.world.sinks.lock().unwrap()[&self.id].clone();
        sink.send(SessionEvent::Item(end)).unwrap();
        let waits = *self.world.slow_to_confirm.lock().unwrap();
        if waits {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    }
    async fn set_option(&self, _: &str, _: &str) -> Result<Vec<ConfigOption>> {
        unreachable!()
    }
    async fn respond(&self, _: &str, _: RequestResolution) -> Result<()> {
        unreachable!()
    }
    async fn interrupt_child(&self, child: &str) -> Result<()> {
        self.world.stopped.lock().unwrap().push(child.into());
        let state = arco_agent_api::ChildThreadState {
            status: Some(ThreadStatus::Idle),
            ..Default::default()
        };
        let sinks = self.world.sinks.lock().unwrap();
        let native_id = child.into();
        sinks[&self.id]
            .send(SessionEvent::ChildState { native_id, state })
            .unwrap();
        Ok(())
    }
    fn runtime_pid(&self) -> Option<u32> {
        let programs = self.world.programs.lock().unwrap();
        let own = self.id.trim_start_matches('s').parse().ok();
        programs.get(&self.id).copied().or(own)
    }
    fn background_processes(&self) -> usize {
        let left = self.world.left_running.lock().unwrap();
        left.get(&self.id).copied().unwrap_or_default()
    }
    async fn detach(&self) {
        self.world.left_running.lock().unwrap().remove(&self.id);
        self.world.closed.lock().unwrap().push(self.id.clone());
    }
    fn wire_log(&self) -> Arc<arco_agent_api::WireLog> {
        Arc::default()
    }
}

pub(super) struct Setup {
    pub(super) core: Arc<Core>,
    pub(super) world: Arc<World>,
    pub(super) project: tempfile::TempDir,
    home: tempfile::TempDir,
}

const AGENTS: [&str; 4] = ["claude", "antigravity", "pi", "opencode"];

impl Setup {
    pub(super) fn new() -> Self {
        Self::with(&AGENTS)
    }

    /// With agents of these kinds.
    pub(super) fn with(agents: &[&'static str]) -> Self {
        let home = tempfile::tempdir().unwrap();
        let world = Arc::new(World::default());
        Self {
            core: Self::open_with(&home, &world, agents),
            world,
            project: tempfile::tempdir().unwrap(),
            home,
        }
    }

    fn open(home: &tempfile::TempDir, world: &Arc<World>) -> Arc<Core> {
        Self::open_with(home, world, &AGENTS)
    }

    fn open_with(
        home: &tempfile::TempDir,
        world: &Arc<World>,
        agents: &[&'static str],
    ) -> Arc<Core> {
        let agents = agents.iter().map(|id| {
            Arc::new(Fake {
                id,
                world: world.clone(),
            }) as Arc<dyn Agent>
        });
        // Nobody holds the core before this one any more, but it can still be closing its files in
        // another thread.
        let until = std::time::Instant::now() + Duration::from_secs(5);
        let own = loop {
            match crate::home::Home::open(home.path().join("arco"), home.path().into()) {
                Err(error)
                    if error.code == ErrorCode::Busy && std::time::Instant::now() < until =>
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                opened => break opened.unwrap(),
            }
        };
        let core = Core::new(own, crate::registry::Registry::new(agents).unwrap());
        core.child_tools.listen("127.0.0.1:4777".parse().unwrap());
        core
    }

    /// A Claude conversation at work that may start children.
    pub(super) async fn parent(&self, mode: &str) -> ThreadSummary {
        let options = [("arcoChildSessions", "enabled"), ("mode", mode)];
        let params = ThreadStartParams {
            agent_id: "claude".into(),
            parent_id: None,
            cwd: self.project.path().to_string_lossy().into_owned(),
            content: words("Plan the release"),
            options: options.map(|(id, value)| (id.into(), value.into())).into(),
            client_message_id: None,
            recover_only: None,
        };
        self.core.start(params).await.unwrap().0
    }

    pub(super) fn emit(&self, session: &str, event: SessionEvent) {
        let sinks = self.world.sinks.lock().unwrap();
        sinks[session].send(event).unwrap();
    }

    /// Has the agent of a session show the tool call that its request comes from.
    pub(super) fn calls(&self, session: &str, id: &str, name: &str) {
        let call = json!({"callId":id,"kind":"other","name":name,"title":"Tool",
            "status":"in_progress","content":[],"locations":[],"childThreadIds":[]});
        self.emit(
            session,
            SessionEvent::Item(ItemDraft {
                id: id.into(),
                ts: None,
                turn_id: Some("turn".into()),
                kind: ItemKind::ToolCall(serde_json::from_value(call).unwrap()),
            }),
        );
    }

    async fn ask(&self, session: &str, message: Value) -> Option<Value> {
        let token = self.world.servers.lock().unwrap()[session].token.clone();
        let grant = self.core.child_tools.find(&token).expect("still granted");
        let (_client, waits) = tokio::sync::watch::channel(());
        self.core.answer_child_client(&grant, message, waits).await
    }

    /// Calls a tool and returns its text, and whether it failed.
    pub(super) async fn call(&self, session: &str, tool: &str, arguments: Value) -> (String, bool) {
        let reply = self
            .ask(
                session,
                json!({"jsonrpc":"2.0","id":7,"method":"tools/call",
                    "params":{"name":tool,"arguments":arguments}}),
            )
            .await
            .unwrap();
        assert_eq!(reply["id"], 7);
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        (text, result["isError"].as_bool().unwrap())
    }

    pub(super) fn finish(&self, session: &str, reply: &str) {
        self.emit(
            session,
            SessionEvent::Item(assistant(&format!("{session}-reply"), Some("t"), reply)),
        );
        let end = ItemDraft::turn_end(
            &format!("{session}-turn"),
            StopReason::EndTurn,
            None,
            None,
            None,
        );
        self.emit(session, SessionEvent::Item(end));
        self.emit(session, SessionEvent::Status(ThreadStatus::Idle));
    }
}

pub(super) fn words(text: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text { text: text.into() }]
}

pub(super) fn report(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[tokio::test]
async fn computer_endpoint_authenticates_and_does_not_launch_a_driver_on_discovery() {
    let setup = Setup::new();
    let listener = crate::server::Server::bind(setup.core.clone(), Some(0))
        .await
        .unwrap();
    let (done, stop) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(listener.serve(async move {
        let _ = stop.await;
    }));
    let _parent = setup.parent("default").await;
    let server = setup.world.computers.lock().unwrap()["s1"].clone();
    let child = setup.world.servers.lock().unwrap()["s1"].clone();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let list = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    for token in ["invalid", child.token.as_str()] {
        let result = client
            .post(&server.url)
            .bearer_auth(token)
            .json(&list)
            .send()
            .await
            .unwrap();
        assert_eq!(result.status(), 403);
    }
    let response = client
        .post(&server.url)
        .bearer_auth(server.token)
        .json(&list)
        .send()
        .await
        .unwrap();
    let data: Value = response.json().await.unwrap();
    assert_eq!(data["result"]["tools"].as_array().unwrap().len(), 6);
    assert!(!setup.core.home.root().join("computer-use").exists());
    drop(client);
    let _ = done.send(());
    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn computer_credentials_follow_the_actual_process_across_accounts_fork_and_resume() {
    let work = "claude-0123456789abcdef";
    let setup = Setup::with(&["claude", work]);
    let core = &setup.core;
    core.home
        .update_settings(
            json!({"agents":{work:{"enabled":true,"name":"Work"}}}),
            |_, _| Ok(()),
        )
        .unwrap();
    core.computer_tools
        .listen("127.0.0.1:4777".parse().unwrap());
    let warm = core.computer_draft("claude").unwrap().unwrap();
    let draft = core.computer_draft("claude").unwrap().unwrap();
    assert_ne!(warm.server.token, draft.server.token);
    let stale = core.computer_tools.find(&warm.server.token).unwrap();
    let source = start_with(&setup, &[("arcoChildSessions", "disabled")]).await;
    let id = source.state.lock().unwrap().summary.id.clone();
    let read = |id: &str| setup.world.computers.lock().unwrap()[id].token.clone();
    let first = read("s1");
    assert_ne!(first, warm.server.token);
    assert_ne!(first, draft.server.token);
    assert!(stale.thread.get().is_none());
    source.detach(true).await.unwrap();
    assert!(core.computer_tools.find(&first).is_none());
    source.attach(None).await.unwrap();
    let resumed = read("s1");
    assert_ne!(first, resumed);
    let (summary, _copy) = core
        .fork_thread(serde_json::from_value(json!({"threadId":id})).unwrap())
        .await
        .unwrap();
    let fork = read(&summary.native_id);
    assert_ne!(resumed, fork);
    assert_eq!(
        core.computer_tools.find(&fork).unwrap().thread.get(),
        Some(&summary.id)
    );
    let (other, _) = core
        .start(ThreadStartParams {
            agent_id: work.into(),
            parent_id: None,
            cwd: setup.project.path().to_string_lossy().into_owned(),
            content: words("Work"),
            options: BTreeMap::new(),
            client_message_id: None,
            recover_only: None,
        })
        .await
        .unwrap();
    let own = read(&other.native_id);
    assert!(![first, resumed, fork].contains(&own));
    let grant = core.computer_tools.find(&own).unwrap();
    assert_eq!(grant.thread.get(), Some(&other.id));
    let call =
        json!({"id":1,"method":"tools/call","params":{"name":"session_status","arguments":{}}});
    let reply = core.answer_computer(&grant, call.clone()).await.unwrap();
    assert!(
        reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("desktop_observe")
    );
    core.begin_shutdown();
    let reply = core.answer_computer(&grant, call).await.unwrap();
    assert!(
        reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("off")
    );
}

#[tokio::test]
async fn computer_access_change_revokes_the_worker_until_the_next_turn() {
    let setup = Setup::new();
    setup
        .core
        .computer_tools
        .listen("127.0.0.1:4777".parse().unwrap());
    let parent = setup.parent("bypassPermissions").await;
    let server = setup.world.computers.lock().unwrap()["s1"].clone();
    let grant = setup.core.computer_tools.find(&server.token).unwrap();
    let thread = setup.core.sessions.get(&parent.id).unwrap();
    let status =
        || {
            setup.core.answer_computer(&grant,
        json!({"id":1,"method":"tools/call","params":{"name":"session_status","arguments":{}}}))
        };
    assert!(
        status()
            .await
            .unwrap()
            .to_string()
            .contains("desktop_observe")
    );
    setup
        .world
        .raised
        .lock()
        .unwrap()
        .insert("s1".into(), "default".into());
    {
        let mut state = thread.state.lock().unwrap();
        let live = state.session.as_ref().unwrap().current_options().unwrap();
        state.set_options(&live);
    }
    assert!(status().await.unwrap().to_string().contains("stopped"));
    thread.state.lock().unwrap().relay.start();
    assert!(
        status()
            .await
            .unwrap()
            .to_string()
            .contains("desktop_observe")
    );
}

#[tokio::test]
async fn computer_grants_are_separate_and_end_with_the_turn() {
    let setup = Setup::new();
    setup
        .core
        .computer_tools
        .listen("127.0.0.1:4777".parse().unwrap());
    let parent = setup.parent("default").await;
    let server = setup.world.computers.lock().unwrap()["s1"].clone();
    assert!(server.url.ends_with("/api/computer-tools"));
    assert!(setup.core.child_tools.find(&server.token).is_none());
    let grant = setup.core.computer_tools.find(&server.token).unwrap();
    for (asked, expected) in [("2025-11-25", "2025-11-25"), ("unknown", "2025-06-18")] {
        let initialize = json!({"id":0,"method":"initialize","params":{"protocolVersion":asked}});
        let reply = setup
            .core
            .answer_computer(&grant, initialize)
            .await
            .unwrap();
        assert_eq!(reply["result"]["protocolVersion"], expected);
    }
    let list = json!({"id":1,"method":"tools/list"});
    let reply = setup
        .core
        .answer_computer(&grant, list.clone())
        .await
        .unwrap();
    assert_eq!(reply["result"]["tools"].as_array().unwrap().len(), 6);
    let thread = setup.core.sessions.get(&parent.id).unwrap();
    let call =
        json!({"id":2,"method":"tools/call","params":{"name":"session_status","arguments":{}}});
    let reply = setup
        .core
        .answer_computer(&grant, call.clone())
        .await
        .unwrap();
    assert!(
        reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("desktop_observe"),
        "{reply}"
    );
    thread.state.lock().unwrap().relay.end();
    let reply = setup.core.answer_computer(&grant, call).await.unwrap();
    assert!(
        reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("No active turn"),
        "{reply}"
    );
    setup
        .core
        .update_settings(arco_proto::rpc::SettingsUpdateParams {
            patch: json!({"computerUse":false}),
        })
        .await
        .unwrap();
    assert_eq!(
        setup.core.answer_computer(&grant, list).await.unwrap()["result"]["tools"],
        json!([])
    );
    assert!(setup.core.new_computer().unwrap().is_none());
}

#[tokio::test]
async fn an_agent_starts_a_child_of_another_kind_and_hears_of_its_end() {
    let setup = Setup::new();
    let parent = setup.parent("bypassPermissions").await;
    let server = setup.world.servers.lock().unwrap()["s1"].clone();
    assert_eq!(server.url, "http://127.0.0.1:4777/api/child-tools");
    let hello = json!({"jsonrpc":"2.0","id":0,"method":"initialize",
        "params":{"protocolVersion":"2025-06-18"}});
    let hello = setup.ask("s1", hello).await.unwrap();
    assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
    let told = hello["result"]["instructions"].as_str().unwrap();
    assert!(told.contains("arco_start_child"), "{told}");
    let ready = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    assert_eq!(setup.ask("s1", ready).await, None);
    let list = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    let list = setup.ask("s1", list).await.unwrap();
    let tools = list["result"]["tools"].as_array().unwrap().clone();
    assert_eq!(tools.len(), 7);
    let load = |tool: &Value| tool["_meta"]["anthropic/alwaysLoad"] == true;
    assert!(tools.iter().all(load));
    let agents = tools[0]["inputSchema"]["properties"]["agent"]["description"].to_string();
    for name in ["claude", "antigravity", "pi", "opencode"] {
        assert!(agents.contains(name), "{agents}");
    }

    let tool = "mcp__arco__arco_start_child";
    setup.calls("s1", "toolu_1", tool);
    let task = json!({"title":"Check the README","prompt":"Read it","agent":"agy"});
    let (text, failed) = setup.call("s1", tool, task).await;
    assert!(!failed, "{text}");
    let started = report(&text);
    assert_eq!(started["status"], "running");
    let id = started["id"].as_str().unwrap().to_owned();
    assert_eq!(id, "antigravity:s2");
    // It may do as much as the conversation that asked, and gets no tools of its own.
    let (agent, options, prompt) = setup.world.started.lock().unwrap()[1].clone();
    assert_eq!(
        (agent.as_str(), prompt.as_str()),
        ("antigravity", "Read it")
    );
    assert_eq!(options, BTreeMap::from([("mode".into(), "turbo".into())]));
    assert!(!setup.world.servers.lock().unwrap().contains_key("s2"));
    let child = setup.core.open_thread(&id, None).await.unwrap().thread;
    assert!(child.live && child.resumable);
    assert_eq!(child.title, "Check the README");
    let link = child.parent.unwrap();
    assert_eq!((link.thread_id, link.delegated), (parent.id.clone(), true));
    assert_eq!(link.call_id.as_deref(), Some("toolu_1"));

    // The parent is done first. The end of the child starts its next turn.
    setup.finish("s1", "I wait for the review.");
    setup.finish("s2", "The README is fine.");
    until(|| !setup.world.sent.lock().unwrap().is_empty()).await;
    let (session, news) = setup.world.sent.lock().unwrap()[0].clone();
    assert_eq!(session, "s1");
    assert!(
        news.contains("Check the README") && news.contains(&id),
        "{news}"
    );
    setup.calls("s1", "toolu_2", "arco_read_child");
    let read = json!({"id":id});
    let (text, failed) = setup.call("s1", "arco_read_child", read).await;
    assert!(!failed, "{text}");
    assert_eq!(report(&text)["reply"], "The README is fine.");
}

#[tokio::test]
async fn a_child_gets_no_more_access_than_the_conversation_that_asks() {
    let setup = Setup::new();
    setup.parent("default").await;
    let start = async |agent: &str, mode: &str| {
        let task = json!({"title":"Task","prompt":"Do it","agent":agent,"mode":mode});
        setup.call("s1", "arco_start_child", task).await
    };
    for (agent, mode, option, value) in [
        ("agy", "default", "mode", "default"),
        // Its planning mode would ask the user about each step.
        ("Claude Code", "plan", "mode", "default"),
        ("pi", "", "access", "ask"),
    ] {
        let (text, failed) = start(agent, mode).await;
        assert!(!failed, "{agent}: {text}");
        let options = setup
            .world
            .started
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .1
            .clone();
        assert_eq!(options[option], value, "{agent}");
    }
    // Nobody can tell what this one does without asking.
    let (text, failed) = start("opencode", "").await;
    assert!(failed && text.contains("full access"), "{text}");
    let (text, failed) = start("gpt", "").await;
    assert!(failed && text.contains("antigravity"), "{text}");
    let (text, failed) = start("agy", "turbo").await;
    assert!(failed, "{text}");
    // A child that the user has given more since then answers only the user.
    let raised = Arc::new(Live {
        id: "s2".into(),
        access: ("mode", "turbo".into()),
        world: setup.world.clone(),
    });
    let child = setup.core.sessions.get("antigravity:s2").unwrap();
    child.state.lock().unwrap().session = Some(raised);
    let message = json!({"id":"antigravity:s2","text":"Go on"});
    let (text, failed) = setup.call("s1", "arco_message_child", message).await;
    assert!(failed && text.contains("may do more"), "{text}");
}

/// An agent that only wants an answer asks for plan mode, and Arco cannot always tell what the
/// conversation may do. Neither makes a child ask the user.
#[tokio::test]
async fn a_child_asks_nothing_unless_its_parent_does() {
    for access in ["bypassPermissions", "a mode of a later version"] {
        let setup = Setup::new();
        setup.parent(access).await;
        for (agent, mode, option, value) in [
            ("pi", "plan", "access", "never"),
            ("pi", "", "access", "never"),
            ("agy", "plan", "mode", "turbo"),
            ("Claude Code", "plan", "mode", "bypassPermissions"),
        ] {
            let task = json!({"title":"Task","prompt":"Do it","agent":agent,"mode":mode});
            let (text, failed) = setup.call("s1", "arco_start_child", task).await;
            assert!(!failed, "{agent}: {text}");
            assert_eq!(text.contains("plan mode"), mode == "plan", "{text}");
            let started = setup.world.started.lock().unwrap();
            assert_eq!(
                started.last().unwrap().1[option],
                value,
                "{access}, {agent}"
            );
        }
    }
}

#[tokio::test]
async fn a_new_conversation_asks_nothing_unless_the_user_says_so() {
    let setup = Setup::new();
    let offered = json!({"options":[{"id":"access","name":"Permissions","category":"mode",
        "currentValue":"ask","choices":[{"value":"ask","name":"Ask every time"},
            {"value":"never","name":"Never ask","danger":true}]}],
        "commands":[],"needsSession":false});
    let nothing = BTreeMap::<String, String>::new();
    let key = ("pi", Some("1"), Some("/another/project"), nothing);
    let key = serde_json::to_string(&key).unwrap();
    let options = serde_json::from_value(offered).unwrap();
    let kept = setup.core.home.change_state(|state| {
        state.options.insert(key, options);
    });
    kept.unwrap();
    for (chosen, value) in [(None, "never"), (Some("ask"), "ask")] {
        let params = ThreadStartParams {
            agent_id: "pi".into(),
            parent_id: None,
            cwd: setup.project.path().to_string_lossy().into_owned(),
            content: words("Hello"),
            options: chosen
                .map(|value: &str| ("access".into(), value.into()))
                .into_iter()
                .collect(),
            client_message_id: None,
            recover_only: None,
        };
        setup.core.start(params).await.unwrap();
        let started = setup.world.started.lock().unwrap();
        assert_eq!(started.last().unwrap().1["access"], value);
    }
}

const SPEED_ACCOUNT: &str = "codex-00000000000000ab";

#[tokio::test]
async fn child_speed_uses_the_named_models_tiers_on_a_cold_cache() {
    let setup = Setup::with(&["claude", SPEED_ACCOUNT]);
    setup.parent("bypassPermissions").await;
    let start = async |model: &str| {
        let task = json!({"title":"Check","prompt":"Check","agent":SPEED_ACCOUNT,
            "model":model,"effort":"xhigh","speed":"ultrafast"});
        setup.call("s1", "arco_start_child", task).await
    };
    let (text, failed) = start("sol 6.2").await;
    assert!(!failed, "{text}");
    let started = setup.world.started.lock().unwrap().last().unwrap().clone();
    assert_eq!(started.0, SPEED_ACCOUNT);
    assert_eq!(started.1["model"], "gpt-6.2-sol");
    assert_eq!(started.1["effort"], "xhigh");
    assert_eq!(started.1["serviceTier"], "ultrafast");
    let (text, failed) = start("gpt-6.3-astra").await;
    assert!(failed && text.contains("has no speed"), "{text}");
    assert_eq!(setup.world.started.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_task_names_its_model_as_the_user_does() {
    let setup = Setup::new();
    setup.parent("bypassPermissions").await;
    // As AGY reports itself. The conversation that saw it ran on this model.
    let level = |value: &str, name: &str| json!({"value":value,"name":name});
    let offered = json!({"options":[
        {"id":"model","name":"Model","category":"model","currentValue":"gemini-4-neon","choices":[
            level("gemini-4-neon", "Gemini Neon"), level("gemini-4-carbon", "Gemini Carbon")]},
        {"id":"thought_level","name":"Thinking","category":"thought_level","currentValue":"high",
            "choices":[level("high", "High"), level("xhigh", "Extra")]}],
        "commands":[],"needsSession":false});
    let nothing = BTreeMap::<String, String>::new();
    let key = (
        "antigravity",
        Some("1.6.2"),
        Some("/another/project"),
        nothing,
    );
    let key = serde_json::to_string(&key).unwrap();
    let options = serde_json::from_value(offered).unwrap();
    let kept = setup.core.home.change_state(|state| {
        state.options.insert(key, options);
    });
    kept.unwrap();

    let start = async |model: &str, effort: &str| {
        let task = json!({"title":"Task","prompt":"Do it","agent":"agy","model":model,
            "effort":effort});
        setup.call("s1", "arco_start_child", task).await
    };
    let (text, failed) = start("neon", "Extra").await;
    assert!(!failed, "{text}");
    let started = setup.world.started.lock().unwrap().last().unwrap().clone();
    assert_eq!(started.1["model"], "gemini-4-neon");
    assert_eq!(started.1["thought_level"], "xhigh");
    // This session never says that it took them. An agent can drop a choice without a word.
    let note = report(&text)["note"].to_string();
    assert!(
        note.contains("did not take the model gemini-4-neon"),
        "{note}"
    );

    let count = setup.world.started.lock().unwrap().len();
    for (model, effort, offers) in [
        ("mercury", "high", "gemini-4-carbon (Gemini Carbon)"),
        ("neon", "max", "xhigh (Extra)"),
    ] {
        let (text, failed) = start(model, effort).await;
        assert!(failed && text.contains(offers), "{text}");
    }
    assert_eq!(setup.world.started.lock().unwrap().len(), count);

    // The user chose both behind the name, and the agent hands over all of it as the name.
    let task = json!({"title":"Task","prompt":"Do it","agent":"@Antigravity (Gemini Neon, Extra)"});
    let (text, failed) = setup.call("s1", "arco_start_child", task).await;
    assert!(!failed, "{text}");
    let started = setup.world.started.lock().unwrap().last().unwrap().clone();
    assert_eq!(started.0, "antigravity");
    assert_eq!(started.1["model"], "gemini-4-neon");
    assert_eq!(started.1["thought_level"], "xhigh");

    let (text, failed) = setup.call("s1", "arco_list_agents", json!({})).await;
    assert!(!failed, "{text}");
    let agents = report(&text)["agents"].clone();
    let names: Vec<_> = agents.as_array().unwrap().iter().collect();
    assert_eq!(names.len(), 4);
    let agy = names.iter().find(|agent| agent["agent"] == "antigravity");
    let model = &agy.unwrap()["models"][0];
    assert_eq!(
        (&model["id"], &model["name"]),
        (&json!("gemini-4-neon"), &json!("Gemini Neon"))
    );
    assert_eq!(model["efforts"], json!(["high", "xhigh (Extra)"]));
    let (text, _) = setup
        .call("s1", "arco_list_agents", json!({"agent":"agy"}))
        .await;
    assert_eq!(report(&text)["agents"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_name_with_an_at_sign_means_that_very_agent() {
    let work = "claude-0123456789abcdef";
    let setup = Setup::with(&["claude", work, "antigravity"]);
    let named = json!({"agents": {work: {"enabled": true, "name": "Claude Code · Work"}}});
    let home = &setup.core.home;
    home.update_settings(named, |_, _| Ok(())).unwrap();
    setup.core.agents(false).await;
    let agent = |parent: &str, name: &str| setup.core.child_agent(parent, Some(name)).ok();
    // In plain words the name of a program means the account that the conversation runs on.
    assert_eq!(agent(work, "Claude Code").as_deref(), Some(work));
    // The menu of the message box lists both accounts, so what it writes means one of them.
    for (parent, name, meant) in [
        (work, "@Claude Code", "claude"),
        ("claude", "@Claude Code", "claude"),
        ("claude", "@Claude Code · Work", work),
        ("claude", "@claude-0123456789abcdef", work),
        ("claude", "@Antigravity", "antigravity"),
        // These the user typed.
        ("claude", "@agy", "antigravity"),
        (work, "@claude", work),
    ] {
        assert_eq!(agent(parent, name).as_deref(), Some(meant), "{name}");
    }
    assert_eq!(agent("claude", "@src/main.rs"), None);
}

#[tokio::test]
async fn only_the_running_turn_of_an_open_conversation_can_ask() {
    let setup = Setup::new();
    let parent = setup.parent("plan").await;
    let task = || json!({"title":"Task","prompt":"Do it"});
    let (text, failed) = setup.call("s1", "arco_start_child", task()).await;
    assert!(!failed, "{text}");
    assert_eq!(report(&text)["id"], "claude:s2");
    let stop = json!({"id":"claude:s2"});
    let (_, failed) = setup.call("s1", "arco_stop_child", stop).await;
    assert!(!failed);
    assert_eq!(*setup.world.stopped.lock().unwrap(), ["s2"]);
    let (text, failed) = setup
        .call("s1", "arco_read_child", json!({"id":"claude:s1"}))
        .await;
    assert!(failed, "a conversation is no child of its own: {text}");
    let (text, failed) = setup.call("s1", "rm", json!({})).await;
    assert!(failed, "{text}");

    setup.finish("s1", "Done.");
    let thread = setup.core.sessions.get(&parent.id).unwrap();
    until(|| !thread.state.lock().unwrap().active()).await;
    let (text, failed) = setup.call("s1", "arco_start_child", task()).await;
    assert!(failed && text.contains("no running turn"), "{text}");
    let token = setup.world.servers.lock().unwrap()["s1"].token.clone();
    thread.detach(true).await.unwrap();
    assert!(setup.core.child_tools.find(&token).is_none());
}

/// Starts a conversation with these options and returns it with the id of its session.
async fn start_with(setup: &Setup, options: &[(&str, &str)]) -> Arc<Thread> {
    let params = ThreadStartParams {
        agent_id: "claude".into(),
        parent_id: None,
        cwd: setup.project.path().to_string_lossy().into_owned(),
        content: words("Hello"),
        options: options
            .iter()
            .map(|(id, value)| ((*id).into(), (*value).into()))
            .collect(),
        client_message_id: None,
        recover_only: None,
    };
    let (thread, _) = setup.core.start(params).await.unwrap();
    let session = thread.native_id.clone();
    setup.finish(&session, "Hello.");
    let thread = setup.core.sessions.get(&thread.id).unwrap();
    until(|| !thread.state.lock().unwrap().active()).await;
    thread
}

/// Whether the conversation shows that it may start children.
fn shown(thread: &Thread) -> String {
    let options = thread.state.lock().unwrap().options.clone();
    let choice = options.iter().find(|one| one.id == "arcoChildSessions");
    choice.unwrap().current_value.clone()
}

fn choose(thread: &Arc<Thread>, value: &str) -> ThreadSetOptionParams {
    ThreadSetOptionParams {
        thread_id: thread.state.lock().unwrap().summary.id.clone(),
        option_id: "arcoChildSessions".into(),
        value: value.into(),
    }
}

#[tokio::test]
async fn every_conversation_gets_the_tools_unless_the_user_says_otherwise() {
    let setup = Setup::new();
    let has_tools = |session: &str| {
        let servers = setup.world.servers.lock().unwrap();
        servers
            .get(session)
            .is_some_and(|server| setup.core.child_tools.find(&server.token).is_some())
    };
    let thread = start_with(&setup, &[]).await;
    assert!(has_tools("s1"));
    assert_eq!(shown(&thread), "enabled");
    // The user turns it off for this conversation, which starts again without them, and on again.
    for (value, allowed) in [("disabled", false), ("enabled", true)] {
        setup.world.servers.lock().unwrap().clear();
        let result = thread.set_option(choose(&thread, value)).await.unwrap();
        assert_eq!(has_tools("s1"), allowed, "{value}");
        assert_eq!(shown(&thread), value);
        assert!(result.options.iter().any(|one| one.current_value == value));
    }
    start_with(&setup, &[("arcoChildSessions", "disabled")]).await;
    assert!(!has_tools("s2"));

    // Or for all that start from now on. A conversation keeps what held when it started.
    let settings = |allowed: bool| {
        let patch = json!({"childSessions": allowed});
        let params = serde_json::from_value(json!({"patch": patch})).unwrap();
        setup.core.update_settings(params)
    };
    settings(false).await.unwrap();
    start_with(&setup, &[]).await;
    assert!(!has_tools("s3"));
    start_with(&setup, &[("arcoChildSessions", "enabled")]).await;
    assert!(has_tools("s4"));
    let choice = |options: Vec<ConfigOption>| {
        let choice = options
            .into_iter()
            .find(|option| option.id == "arcoChildSessions");
        choice.unwrap().current_value
    };
    let offered = async || {
        let mut options = vec![arco_agent_api::children::option(true)];
        setup
            .core
            .show_child_sessions(&BTreeMap::new(), &mut options)
            .unwrap();
        choice(options)
    };
    assert_eq!(offered().await, "disabled");
    settings(true).await.unwrap();
    assert_eq!(offered().await, "enabled");
    // One from before Arco had this choice follows the settings when it is taken up again.
    let old = setup.core.sessions.get("claude:s3").unwrap();
    old.detach(true).await.unwrap();
    assert!(!has_tools("s3"));
    setup
        .core
        .home
        .change_state(|state| state.threads.get_mut("claude:s3").unwrap().options.clear())
        .unwrap();
    old.attach(None).await.unwrap();
    assert!(has_tools("s3"));
}

#[tokio::test]
async fn a_copy_keeps_what_the_user_chose() {
    let setup = Setup::new();
    for (choice, allowed) in [(None, true), (Some("disabled"), false)] {
        let options: Vec<_> = choice
            .map(|value| ("arcoChildSessions", value))
            .into_iter()
            .collect();
        let source = start_with(&setup, &options).await;
        let id = source.state.lock().unwrap().summary.id.clone();
        let params = serde_json::from_value(json!({"threadId": id})).unwrap();
        let (summary, copy) = setup.core.fork_thread(params).await.unwrap();
        assert_eq!(shown(&copy) == "enabled", allowed);
        let token = {
            let servers = setup.world.servers.lock().unwrap();
            servers
                .get(&summary.native_id)
                .map(|server| server.token.clone())
        };
        assert_eq!(token.is_some(), allowed);
        // The copy is what its token stands for, also after it was closed and opened again.
        copy.detach(true).await.unwrap();
        assert!(token.is_none_or(|token| setup.core.child_tools.find(&token).is_none()));
        copy.attach(None).await.unwrap();
        assert_eq!(shown(&copy) == "enabled", allowed);
    }
}

#[cfg(feature = "codex")]
#[tokio::test]
async fn codex_gets_only_the_tools_that_a_conversation_lacks() {
    let home = tempfile::tempdir().unwrap();
    let codex = home.path().join("codex");
    let folder = codex.join("sessions/2026/12/24");
    std::fs::create_dir_all(&folder).unwrap();
    let write = |id: &str, tools: Value| {
        let meta = json!({"id": id, "cwd": "/work", "source": "vscode", "dynamic_tools": tools});
        let line =
            json!({"timestamp": "2026-12-24T00:00:00Z", "type": "session_meta", "payload": meta});
        let name = format!("rollout-2026-12-24T00-00-00-{id}.jsonl");
        std::fs::write(folder.join(name), format!("{line}\n")).unwrap();
    };
    let [with, without] = ["1", "2"].map(|end| format!("019b0000-0000-7000-8000-00000000000{end}"));
    write(
        &with,
        json!([{"name": "other"}, {"name": "arco_start_child", "inputSchema": {}}]),
    );
    write(&without, json!([{"name": "other"}]));
    let core = Core::new(
        crate::home::Home::open(home.path().join("arco"), home.path().into()).unwrap(),
        crate::registry::Registry::default().watch_history("codex", vec![codex]),
    );
    core.child_tools.listen("127.0.0.1:4777".parse().unwrap());
    let thread = |id: &str| new_summary("codex", id, "Release".into(), None);
    let choice = |value: &str| BTreeMap::from([("arcoChildSessions".into(), value.into())]);

    // The choice alone does not tell: the user can have made it after the conversation started.
    for options in [BTreeMap::new(), choice("enabled")] {
        let tools = core
            .tools_for_resume(&thread(&with), &options)
            .await
            .unwrap();
        assert!(tools.allowed && tools.server().is_none());
        let tools = core
            .tools_for_resume(&thread(&without), &options)
            .await
            .unwrap();
        assert!(tools.allowed && tools.server().is_some());
    }
    // Codex may still use the server that it was given last.
    let mut tokens = Vec::new();
    for _ in 0..2 {
        let tools = core
            .tools_for_resume(&thread(&without), &BTreeMap::new())
            .await
            .unwrap();
        tokens.push(tools.server().unwrap().token);
    }
    assert_eq!(tokens[0], tokens[1]);
    let off = core
        .tools_for_resume(&thread(&without), &choice("disabled"))
        .await
        .unwrap();
    assert!(!off.allowed && off.server().is_none());

    // Codex copies the tools along with the conversation.
    assert!(
        core.tools_for_copy(&thread(&with))
            .await
            .unwrap()
            .server()
            .is_none()
    );
    let copy = core.tools_for_copy(&thread(&without)).await.unwrap();
    assert_ne!(copy.server().unwrap().token, tokens[0]);
}

#[tokio::test]
async fn a_prepared_session_is_the_one_that_starts() {
    let setup = Setup::new();
    let none = BTreeMap::new();
    let token = |options: &BTreeMap<String, String>| {
        let server = setup.core.tools_for_draft("claude", options).unwrap();
        server.map(|server| server.token)
    };
    let prepared = token(&none).unwrap();
    assert_eq!(
        token(&none).as_ref(),
        Some(&prepared),
        "asked again while the user writes"
    );
    assert_eq!(
        token(&BTreeMap::from([(
            "arcoChildSessions".into(),
            "disabled".into()
        )])),
        None
    );
    // Nobody can use it before there is a conversation.
    let grant = setup.core.child_tools.find(&prepared).unwrap();
    let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":"arco_start_child","arguments":{"title":"T","prompt":"P"}}});
    let (_client, waits) = tokio::sync::watch::channel(());
    let reply = setup.core.answer_child_client(&grant, call, waits);
    let reply = reply.await.unwrap();
    assert_eq!(reply["result"]["isError"], true);
    start_with(&setup, &[]).await;
    assert_eq!(setup.world.servers.lock().unwrap()["s1"].token, prepared);
    assert_ne!(
        token(&none).unwrap(),
        prepared,
        "the next one is another conversation"
    );
}

pub(super) async fn until(mut done: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("did not happen in time");
}
