//! The user goes on with another agent, account or model, and presses Send once.
use super::child_tools::{until, words};
use super::*;
use arco_agent_api::{Agent, AgentOptions, EventSink, SessionPage, TARGET_ACCESS_WIDER};
use arco_proto::conversation::{Intent, Preview};
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicUsize};

/// Another account of Codex.
const OTHER: &str = "codex-0123456789abcdef";
const PROFILES: [&str; 3] = [":read-only", ":workspace", ":danger-full-access"];

fn option(id: &str, category: &str, current: &str, choices: &[&str]) -> ConfigOption {
    let choices: Vec<_> = choices
        .iter()
        .map(|value| json!({"value": value, "name": value}))
        .collect();
    let option = json!({"id": id, "name": id, "category": category,
        "currentValue": current, "choices": choices});
    serde_json::from_value(option).unwrap()
}

/// What Codex offers. Without a choice in its configuration it does not name any access.
fn codex(profile: &str, approval: &str) -> Vec<ConfigOption> {
    vec![
        option("model", "model", "astra", &["astra", "sol"]),
        option("mode", "mode", "default", &["default", "plan"]),
        option("permissions", "mode", profile, &PROFILES),
        option("approvalPolicy", "mode", approval, &["on-request", "never"]),
    ]
}

fn modes(current: &str, choices: &[&str]) -> Vec<ConfigOption> {
    vec![
        option("model", "model", "opus", &["opus", "sonnet"]),
        option("mode", "mode", current, choices),
    ]
}

fn claude() -> Vec<ConfigOption> {
    let choices = ["default", "plan", "acceptEdits", "bypassPermissions"];
    modes("default", &choices)
}

/// What was said in a conversation before Arco came to it.
fn old_history() -> [ItemDraft; 3] {
    [
        user("u", Some("t"), "Plan the release"),
        assistant("a", Some("t"), "Here is the plan"),
        ItemDraft::turn_end("t", StopReason::EndTurn, None, None, None),
    ]
}

/// An agent or account, and the conversations that it keeps.
struct Program {
    id: &'static str,
    account: Option<&'static str>,
    /// How it begins a new conversation.
    usual: Vec<ConfigOption>,
    talks: Mutex<HashMap<String, Arc<Talk>>>,
    /// A new conversation begins as usual, whatever it was given.
    ignores_options: AtomicBool,
    /// It lets nobody change these.
    fixed: Mutex<Vec<&'static str>>,
    signed_out: AtomicBool,
    opened: AtomicUsize,
}

struct Talk {
    id: String,
    options: Mutex<Vec<ConfigOption>>,
    fixed: Vec<&'static str>,
    /// The messages, each with all that Arco put before it.
    got: Mutex<Vec<String>>,
    sink: Mutex<Option<EventSink>>,
}

impl Program {
    fn new(id: &'static str, usual: Vec<ConfigOption>) -> Self {
        Self {
            id,
            account: Some("Work"),
            usual,
            talks: Mutex::default(),
            ignores_options: AtomicBool::new(false),
            fixed: Mutex::default(),
            signed_out: AtomicBool::new(false),
            opened: AtomicUsize::new(0),
        }
    }

    /// It does not say whose account it uses.
    fn anonymous(mut self) -> Self {
        self.account = None;
        self
    }

    fn talk(&self, id: String, set: &BTreeMap<String, String>) -> Arc<Talk> {
        let mut options = self.usual.clone();
        for option in &mut options {
            if let Some(value) = set.get(&option.id) {
                option.current_value.clone_from(value);
            } else if option.current_value.is_empty() {
                // As Codex: what nobody chose is the first of them.
                option.current_value.clone_from(&option.choices[0].value);
            }
        }
        let talk = Arc::new(Talk {
            id: id.clone(),
            options: Mutex::new(options),
            fixed: self.fixed.lock().unwrap().clone(),
            got: Mutex::default(),
            sink: Mutex::default(),
        });
        self.talks.lock().unwrap().insert(id, talk.clone());
        talk
    }
}

#[arco_agent_api::async_trait]
impl Agent for Program {
    fn id(&self) -> &str {
        self.id
    }
    async fn info(&self) -> AgentInfo {
        let mut info = crate::registry::disabled_info(self.id);
        info.installed = true;
        info.version = Some("current".into());
        info.auth.state = AuthState::Ok;
        info.auth.account = self.account.map(str::to_owned);
        info.capabilities.resume = true;
        info
    }
    fn validate_takeover(&self, _: &[ContentBlock], _: &Path, _: bool) -> Result<()> {
        Ok(())
    }
    async fn authenticate(&self, _: &str) -> Result<arco_agent_api::SignIn> {
        unreachable!()
    }
    async fn options(
        &self,
        _: Option<&Path>,
        _: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        Ok(AgentOptions {
            options: self.usual.clone(),
            commands: vec![],
        })
    }
    async fn list(&self, _: Option<String>) -> Result<SessionPage> {
        Ok(SessionPage::default())
    }
    async fn read(&self, _: &str, _: Option<&Path>) -> Result<Transcript> {
        Ok(Transcript {
            items: old_history().into(),
            ..Transcript::default()
        })
    }
    async fn start(&self, request: StartRequest, sink: EventSink) -> Result<Arc<dyn Session>> {
        arco_agent_api::preparing_prompt();
        let set = if self.ignores_options.load(Ordering::Relaxed) {
            BTreeMap::new()
        } else {
            request.options
        };
        let count = self.talks.lock().unwrap().len();
        let talk = self.talk(format!("n{count}"), &set);
        *talk.sink.lock().unwrap() = Some(sink);
        arco_agent_api::settle_access(talk.as_ref()).await?;
        talk.send(request.content).await?;
        Ok(talk)
    }
    async fn attach(
        &self,
        id: &str,
        _: Option<&Path>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        if self.signed_out.load(Ordering::Relaxed) {
            return Err(AgentError::new(ErrorCode::AuthRequired, "Sign in first"));
        }
        self.opened.fetch_add(1, Ordering::Relaxed);
        let talk = self.talks.lock().unwrap()[id].clone();
        *talk.sink.lock().unwrap() = Some(sink);
        Ok(talk)
    }
    async fn shutdown(&self) {}
}

#[arco_agent_api::async_trait]
impl Session for Talk {
    fn native_id(&self) -> &str {
        &self.id
    }
    fn current_options(&self) -> Option<Vec<ConfigOption>> {
        Some(self.options.lock().unwrap().clone())
    }
    async fn send(&self, content: Vec<ContentBlock>) -> Result<()> {
        arco_agent_api::claim_prompt(self)?;
        arco_agent_api::writing_prompt(None);
        let text = crate::transcript::user_text(&content).into_owned();
        let turn = {
            let mut got = self.got.lock().unwrap();
            got.push(text.clone());
            format!("{}-{}", self.id, got.len())
        };
        let sink = self.sink.lock().unwrap().clone().unwrap();
        let message = ItemDraft {
            id: format!("{turn}-user"),
            ts: None,
            turn_id: Some(turn.clone()),
            kind: ItemKind::user(content),
        };
        let last = text.lines().last().unwrap_or_default();
        let answer = assistant(
            &format!("{turn}-answer"),
            Some(&turn),
            &format!("{} did this: {last}", self.id),
        );
        let end = ItemDraft::turn_end(&turn, StopReason::EndTurn, None, None, None);
        for event in [
            SessionEvent::Item(message),
            SessionEvent::Status(ThreadStatus::Running),
            SessionEvent::Item(answer),
            SessionEvent::Item(end),
            SessionEvent::Status(ThreadStatus::Idle),
        ] {
            let _ = sink.send(event);
        }
        Ok(())
    }
    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }
    async fn set_option(&self, id: &str, value: &str) -> Result<Vec<ConfigOption>> {
        if !self.fixed.contains(&id) {
            let mut options = self.options.lock().unwrap();
            let option = options.iter_mut().find(|option| option.id == id).unwrap();
            assert!(option.choices.iter().any(|choice| choice.value == value));
            option.current_value = value.into();
        }
        Ok(self.options.lock().unwrap().clone())
    }
    async fn respond(&self, _: &str, _: RequestResolution) -> Result<()> {
        unreachable!()
    }
    async fn detach(&self) {
        self.sink.lock().unwrap().take();
    }
    fn wire_log(&self) -> Arc<arco_agent_api::WireLog> {
        Arc::default()
    }
}

struct World {
    core: Arc<Core>,
    programs: Vec<Arc<Program>>,
    cwd: String,
    _home: tempfile::TempDir,
    _project: tempfile::TempDir,
}

impl World {
    async fn new(programs: impl IntoIterator<Item = Program>) -> Self {
        let (home, project) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let own = crate::home::Home::open(home.path().join("arco"), home.path().into()).unwrap();
        let programs: Vec<_> = programs.into_iter().map(Arc::new).collect();
        let agents = programs
            .iter()
            .map(|program| program.clone() as Arc<dyn Agent>);
        let core = Core::new(own, crate::registry::Registry::new(agents).unwrap());
        core.agents(false).await;
        let cwd = crate::files::directory(project.path()).unwrap();
        for program in &programs {
            let options = program.options(None, &BTreeMap::new()).await.unwrap();
            let known = core.remember_initial_options(program.id, &cwd, options);
            known.await.unwrap();
        }
        Self {
            core,
            programs,
            cwd: cwd.to_string_lossy().into_owned(),
            _home: home,
            _project: project,
        }
    }

    fn program(&self, id: &str) -> &Program {
        self.programs
            .iter()
            .find(|program| program.id == id)
            .unwrap()
    }

    fn talk(&self, thread: &str) -> Arc<Talk> {
        let (agent, native) = thread.split_once(':').unwrap();
        self.program(agent).talks.lock().unwrap()[native].clone()
    }

    fn set(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        let pairs = pairs.iter();
        pairs
            .map(|(id, value)| ((*id).into(), (*value).into()))
            .collect()
    }

    /// A conversation that began in the agent's own app. Arco has only read it so far.
    fn outside(&self, agent: &str, native: &str, set: &[(&str, &str)]) -> String {
        self.program(agent).talk(native.into(), &Self::set(set));
        let summary = new_summary(agent, native, "Old".into(), Some(self.cwd.clone()));
        let id = summary.id.clone();
        let mut state = Timeline::new(summary);
        for item in old_history() {
            state.item(item);
        }
        let thread = Arc::new(Thread::new(&self.core, state));
        self.core.sessions.insert(thread);
        id
    }

    async fn start(&self, agent: &str, set: &[(&str, &str)], text: &str) -> String {
        let params = ThreadStartParams {
            agent_id: agent.into(),
            parent_id: None,
            cwd: self.cwd.clone(),
            content: words(text),
            options: Self::set(set),
            client_message_id: None,
            recover_only: None,
        };
        let id = self.core.start(params).await.unwrap().0.id;
        self.idle(&id).await;
        id
    }

    async fn idle(&self, id: &str) {
        let thread = self.core.sessions.get(id).unwrap();
        let ended = || {
            let state = thread.state.lock().unwrap();
            !state.active() && state.ended_turns() > 0
        };
        until(ended).await;
        // The session itself says what holds now.
        let live = || thread.snapshot(Some(1)).options == thread.confirmed_options();
        until(live).await;
    }

    /// What the desktop asks for first.
    async fn preview(&self, from: &str, to: &str, text: &str) -> (Intent, Preview) {
        let rows = self.core.targets(&self.cwd);
        let row = rows
            .into_iter()
            .find(|row| row.target.agent_id == to && row.active);
        let intent: Intent = serde_json::from_value(json!({
            "threadId": from, "target": row.unwrap().target, "content": words(text),
            "carryAccess": true
        }))
        .unwrap();
        let preview = self.core.preview(intent.clone()).await.unwrap();
        (intent, preview)
    }

    /// And what it sends right after that. Nobody is asked in between.
    async fn submit(&self, mut intent: Intent, preview: Preview) -> Result<String> {
        let earlier = |label: &&String| label.starts_with("Earlier source · ");
        intent.approved_sources = preview.access.iter().filter(earlier).cloned().collect();
        intent.allow_access_change = true;
        intent.allow_transfer = !preview.text.is_empty();
        intent.approval = Some(preview.digest);
        intent.handoff = Some(preview.text);
        intent.client_message_id = crate::home::secret(8).unwrap();
        let id = self.core.takeover(intent).await?.id;
        self.idle(&id).await;
        Ok(id)
    }

    /// The whole way of a message to another agent, as an older desktop would see it too: it asks
    /// unless every line about the destination says that it is inherited.
    async fn moves(&self, from: &str, to: &str, text: &str) -> String {
        let (intent, preview) = self.preview(from, to, text).await;
        let mut target = preview
            .access
            .iter()
            .filter(|label| label.starts_with("Target"));
        assert!(
            target.all(|label| label.starts_with("Target inherited · ")),
            "{:?}",
            preview.access
        );
        self.submit(intent, preview).await.unwrap()
    }

    fn access(&self, thread: &str) -> [String; 3] {
        let options = self.talk(thread).options.lock().unwrap().clone();
        ["mode", "permissions", "approvalPolicy"].map(|id| {
            let option = options.iter().find(|option| option.id == id);
            option.map_or(String::new(), |option| option.current_value.clone())
        })
    }

    fn got(&self, thread: &str) -> Vec<String> {
        self.talk(thread).got.lock().unwrap().clone()
    }
}

const FULL: [(&str, &str); 2] = [
    ("permissions", ":danger-full-access"),
    ("approvalPolicy", "never"),
];

/// Two accounts of Codex. The conversation ran with full access in Codex itself, and Arco has not
/// opened it before. All that it knows of the access are the defaults for new conversations, which
/// say nothing.
#[tokio::test]
async fn a_conversation_that_arco_never_ran_takes_its_access_to_another_account() {
    let world = World::new([
        Program::new("codex", codex("", "")),
        Program::new(OTHER, codex("", "")),
    ])
    .await;
    let from = world.outside("codex", "old", &FULL);
    // Only its last page was loaded to show it.
    let shown = world.core.sessions.get(&from).unwrap();
    shown.state.lock().unwrap().paged_history = true;
    let there = world.moves(&from, OTHER, "Go on").await;
    let full = ["default", ":danger-full-access", "never"];
    assert_eq!(world.access(&there), full);
    let got = world.got(&there);
    assert_eq!(got.len(), 1);
    assert!(
        got[0].contains("Plan the release") && got[0].ends_with("Go on"),
        "{got:?}"
    );
    // Only its session was opened, to ask for that.
    assert_eq!(world.program("codex").opened.load(Ordering::Relaxed), 1);
    assert!(world.got(&from).is_empty());
    // Back to the first account, and once more to the second.
    let back = world.moves(&there, "codex", "And now here").await;
    assert_eq!(back, from);
    assert_eq!(world.access(&back), full);
    assert_eq!(world.moves(&back, OTHER, "And there again").await, there);
    assert_eq!(world.access(&there), full);
    assert_eq!((world.got(&back).len(), world.got(&there).len()), (1, 2));
}

/// The defaults in the configuration are not what this conversation may do.
#[tokio::test]
async fn defaults_for_new_conversations_never_pass_for_the_access_of_an_old_one() {
    let world = World::new([
        Program::new("codex", codex(":danger-full-access", "never")),
        Program::new(OTHER, codex(":danger-full-access", "never")),
    ])
    .await;
    let set = [
        ("permissions", ":read-only"),
        ("approvalPolicy", "on-request"),
    ];
    let from = world.outside("codex", "old", &set);
    let there = world.moves(&from, OTHER, "Go on").await;
    let asks = ["default", ":read-only", "on-request"];
    assert_eq!(world.access(&there), asks);
    // If its session cannot be opened, nobody knows. The user wants full access then.
    let from = world.outside("codex", "older", &set);
    world
        .program("codex")
        .signed_out
        .store(true, Ordering::Relaxed);
    let there = world.moves(&from, OTHER, "Go on").await;
    let full = ["default", ":danger-full-access", "never"];
    assert_eq!(world.access(&there), full);
}

/// Arco or the agent was updated since, so the catalogue of the last session does not count any
/// more. What the session said about itself does.
#[tokio::test]
async fn what_a_session_reported_before_an_update_still_counts() {
    let world = World::new([
        Program::new("codex", codex("", "")),
        Program::new(OTHER, codex("", "")),
    ])
    .await;
    let from = world.outside("codex", "old", &FULL);
    let reported = world.talk(&from).options.lock().unwrap().clone();
    let older = Some("0.1 arco/1.0.0 picker/4".into());
    let core = &world.core;
    core.store
        .set_thread_options(&from, older, &reported)
        .unwrap();
    let there = world.moves(&from, OTHER, "Go on").await;
    assert_eq!(
        world.access(&there),
        ["default", ":danger-full-access", "never"]
    );
    // So there was no need to start its agent.
    assert_eq!(world.program("codex").opened.load(Ordering::Relaxed), 0);
}

/// Whoever comes back finds the access from where they were, and not the one from last time.
#[tokio::test]
async fn an_agent_that_the_user_returns_to_is_set_like_the_one_before() {
    let world = World::new([
        Program::new("codex", codex("", "")),
        Program::new("claude", claude()),
    ])
    .await;
    let from = world.start("codex", &FULL, "Plan the release").await;
    let there = world.moves(&from, "claude", "Go on").await;
    assert_eq!(world.access(&there)[0], "bypassPermissions");
    let params = ThreadSetOptionParams {
        thread_id: there.clone(),
        option_id: "mode".into(),
        value: "default".into(),
    };
    let thread = world.core.sessions.get(&there).unwrap();
    thread.set_option(params).await.unwrap();
    let back = world.moves(&there, "codex", "Back again").await;
    assert_eq!(back, from);
    assert_eq!(world.access(&back), ["default", ":read-only", "on-request"]);
    // The plan is a mode in one of them and a switch of its own in the other.
    let params = ThreadSetOptionParams {
        thread_id: back.clone(),
        option_id: "mode".into(),
        value: "plan".into(),
    };
    let thread = world.core.sessions.get(&back).unwrap();
    thread.set_option(params).await.unwrap();
    let there = world.moves(&back, "claude", "Only plan it").await;
    assert_eq!(world.access(&there)[0], "plan");
    // What the user allows there holds for their next message.
    let talk = world.talk(&there);
    talk.set_option("mode", "acceptEdits").await.unwrap();
    let sink = talk.sink.lock().unwrap().clone().unwrap();
    let now = talk.current_options().unwrap();
    sink.send(SessionEvent::Options(now)).unwrap();
    world.idle(&there).await;
    let thread = world.core.sessions.get(&there).unwrap();
    let receipt = Some(("window".into(), "next".into()));
    thread.send(words("Do it"), None, receipt).await.unwrap();
    until(|| world.got(&there).len() == 3).await;
    assert_eq!(world.access(&there)[0], "acceptEdits");
}

/// An agent can begin with its own defaults, whatever it was given.
#[tokio::test]
async fn an_agent_that_begins_with_more_is_told_once_more_and_then_refused() {
    let world = World::new([
        Program::new("claude", claude()),
        Program::new("codex", codex(":danger-full-access", "never")),
    ])
    .await;
    let from = world
        .start("claude", &[("mode", "acceptEdits")], "Plan the release")
        .await;
    let program = world.program("codex");
    program.ignores_options.store(true, Ordering::Relaxed);
    *program.fixed.lock().unwrap() = vec!["permissions"];
    let (intent, preview) = world.preview(&from, "codex", "Go on").await;
    let error = world.submit(intent, preview).await.unwrap_err();
    assert_eq!(
        error.message,
        format!("{TARGET_ACCESS_WIDER}permissions: :danger-full-access")
    );
    assert_eq!(
        error.code,
        ErrorCode::BadRequest,
        "so it is known that nothing was sent"
    );
    let talks = || {
        program
            .talks
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert!(
        talks()
            .iter()
            .all(|talk| talk.got.lock().unwrap().is_empty())
    );
    // The conversation is where it was, and the same message goes out once that works.
    program.fixed.lock().unwrap().clear();
    let there = world.moves(&from, "codex", "Go on").await;
    assert_eq!(
        world.access(&there),
        ["default", ":workspace", "on-request"]
    );
    let sent: usize = talks()
        .iter()
        .map(|talk| talk.got.lock().unwrap().len())
        .sum();
    assert_eq!(sent, 1);
}

/// The same for one that has been here before.
#[tokio::test]
async fn an_agent_that_stays_wider_than_before_gets_no_message() {
    let world = World::new([
        Program::new("claude", claude()),
        Program::new("codex", codex("", "")),
    ])
    .await;
    let bypass = [("mode", "bypassPermissions")];
    let from = world.start("claude", &bypass, "Plan the release").await;
    *world.program("codex").fixed.lock().unwrap() = vec!["approvalPolicy", "permissions"];
    let there = world.moves(&from, "codex", "Go on").await;
    let full = ["default", ":danger-full-access", "never"];
    assert_eq!(world.access(&there), full);
    let back = world.moves(&there, "claude", "Back again").await;
    let params = ThreadSetOptionParams {
        thread_id: back.clone(),
        option_id: "mode".into(),
        value: "default".into(),
    };
    let thread = world.core.sessions.get(&back).unwrap();
    thread.set_option(params).await.unwrap();
    let (intent, preview) = world.preview(&back, "codex", "Go on").await;
    let error = world.submit(intent, preview).await.unwrap_err();
    assert!(error.message.starts_with(TARGET_ACCESS_WIDER), "{error}");
    assert_eq!(
        (world.got(&there).len(), world.access(&there)),
        (1, full.map(Into::into))
    );
    // The user can still go on where they are.
    let receipt = Some(("window".into(), "next".into()));
    thread
        .send(words("Then here"), None, receipt)
        .await
        .unwrap();
    until(|| world.got(&back).len() == 3).await;
}

/// The third agent has not seen what was said to the first. An agent that does not name its account
/// is no exception.
#[tokio::test]
async fn the_third_agent_gets_what_was_said_to_the_first() {
    let world = World::new([
        Program::new(
            "antigravity",
            modes("default", &["default", "plan", "turbo"]),
        )
        .anonymous(),
        Program::new("codex", codex("", "")),
        Program::new("claude", claude()),
    ])
    .await;
    let from = world
        .start("antigravity", &[], "The release is called Heron")
        .await;
    let mut events = world.core.events.subscribe();
    let second = world.moves(&from, "codex", "It ships on Friday").await;
    let mut changed = false;
    while let Ok(event) = events.try_recv() {
        if let arco_proto::rpc::ServerEvent::ThreadsUpserted { threads } = event.as_ref() {
            changed |=
                threads.iter().any(|t| t.id == from) && threads.iter().any(|t| t.id == second);
        }
    }
    assert!(changed, "both views need to recheck the active member");
    assert_eq!(
        world
            .core
            .active_member(from.clone())
            .await
            .unwrap()
            .as_deref(),
        Some(second.as_str())
    );
    let third = world.moves(&second, "claude", "Write the note").await;
    let got = world.got(&third);
    assert_eq!(got.len(), 1);
    for said in ["The release is called Heron", "It ships on Friday"] {
        let row = format!(r#""User","{said}"]"#);
        assert_eq!(got[0].matches(&row).count(), 1, "{said}: {got:?}");
    }
    assert!(got[0].ends_with("Write the note"));
}

/// The earlier members are read together. What goes along keeps the order of the members, or the
/// submission would not match its preview.
#[tokio::test]
async fn the_fourth_agent_gets_the_earlier_ones_in_their_order() {
    let world = World::new([
        Program::new("codex", codex("", "")),
        Program::new("claude", claude()),
        Program::new(
            "antigravity",
            modes("default", &["default", "plan", "turbo"]),
        ),
        Program::new("opencode", modes("build", &["build", "yolo"])),
    ])
    .await;
    let said = [
        "The release is called Heron",
        "It ships on Friday",
        "Its logo is blue",
    ];
    let mut last = world.start("codex", &FULL, said[0]).await;
    for (agent, text) in [("claude", said[1]), ("antigravity", said[2])] {
        let (intent, preview) = world.preview(&last, agent, text).await;
        last = world.submit(intent, preview).await.unwrap();
    }
    let (intent, preview) = world.preview(&last, "opencode", "Write the note").await;
    let labels = preview.access.iter();
    let earlier: Vec<_> = labels
        .filter(|label| label.starts_with("Earlier source · "))
        .collect();
    assert_eq!(
        earlier,
        [
            "Earlier source · claude · Work",
            "Earlier source · codex · Work"
        ]
    );
    let fourth = world.submit(intent, preview).await.unwrap();
    let got = world.got(&fourth);
    assert_eq!(got.len(), 1);
    for said in said {
        let row = format!(r#""User","{said}"]"#);
        assert_eq!(got[0].matches(&row).count(), 1, "{said}: {got:?}");
    }
}

/// Where the history does not fit, the message goes out alone.
#[tokio::test]
async fn a_message_goes_out_where_there_is_no_room_for_the_history() {
    let world = World::new([
        Program::new("claude", claude()),
        Program::new("codex", codex("", "")),
    ])
    .await;
    // Control characters take six times their length once they are written down.
    let long = "\u{1}".repeat(60_000);
    let from = world.start("claude", &[], "Plan the release").await;
    {
        let thread = world.core.sessions.get(&from).unwrap();
        let mut state = thread.state.lock().unwrap();
        for n in 0..12 {
            let id = format!("long-{n}");
            state.item(user(&id, Some(&id), &format!("{n}{long}")));
        }
    }
    let (mut intent, _) = world.preview(&from, "codex", "Go on").await;
    intent.allowance = Some(0);
    let preview = world.core.preview(intent.clone()).await.unwrap();
    assert!(preview.text.is_empty() && preview.tokens <= preview.available);
    let there = world.submit(intent, preview).await.unwrap();
    assert_eq!(world.got(&there), ["Go on"]);
}

/// Nothing is known about its modes but which of them is dangerous.
#[tokio::test]
async fn an_agent_that_arco_does_not_know_begins_as_with_a_new_conversation() {
    for (usual, expected) in [("build", "build"), ("yolo", "build")] {
        let world = World::new([
            Program::new("codex", codex("", "")),
            Program::new("opencode", modes(usual, &["build", "yolo"])),
        ])
        .await;
        let from = world
            .start("codex", &[("permissions", ":workspace")], "Plan")
            .await;
        let there = world.moves(&from, "opencode", "Go on").await;
        assert_eq!(world.access(&there)[0], expected);
        // What it may do there nobody can compare, so the next one asks nothing, and neither does
        // this one when the user comes back.
        let back = world.moves(&there, "codex", "Here").await;
        assert_eq!(world.access(&back)[1..], [":danger-full-access", "never"]);
        world.moves(&back, "opencode", "And there").await;
        assert_eq!(world.access(&there)[0], "yolo");
    }
}

/// Arco itself can be busy with a conversation for a moment. That is no reason to refuse the user.
#[tokio::test]
async fn a_message_waits_until_arco_is_done_with_the_conversation() {
    let world = World::new([
        Program::new("codex", codex("", "")),
        Program::new("claude", claude()),
    ])
    .await;
    let from = world.start("codex", &FULL, "Plan the release").await;
    let thread = world.core.sessions.get(&from).unwrap();
    let busy = thread.clone();
    tokio::spawn(async move {
        let _gate = busy.route_gate.write().await;
        tokio::time::sleep(Duration::from_millis(300)).await;
    });
    until(|| thread.route_gate.try_read().is_err()).await;
    let there = world.moves(&from, "claude", "Go on").await;
    assert_eq!(world.got(&there).len(), 1);
}
