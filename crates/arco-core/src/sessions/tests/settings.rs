//! A conversation shows the model and reasoning effort that its next turn runs with, and what the
//! user chose stays chosen.
use super::child_tools::until;
use super::*;
use crate::{home::Home, registry::Registry};
use arco_agent_api::{Agent, AgentOptions, EventSink, SessionPage, WireLog, async_trait};
use arco_proto::rpc::AgentOptionsParams;
use std::sync::atomic::{AtomicBool, AtomicU64};

type Values = BTreeMap<String, String>;

fn values(pairs: &[(&str, &str)]) -> Values {
    let pairs = pairs.iter();
    pairs.map(|(id, v)| ((*id).into(), (*v).into())).collect()
}

fn options(values: &Values) -> Vec<ConfigOption> {
    let option = |id: &str, category: &str, default: &str, choices: &[&str]| {
        let choices = choices.iter();
        let choices: Vec<_> = choices
            .map(|v| serde_json::json!({"value": v, "name": v}))
            .collect();
        let current = values.get(id).map_or(default, String::as_str);
        serde_json::from_value(
            serde_json::json!({"id": id, "name": id, "category": category,
            "currentValue": current, "choices": choices}),
        )
        .unwrap()
    };
    vec![
        option("model", "model", "astra", &["astra", "sol"]),
        option(
            "effort",
            "thought_level",
            "medium",
            &["medium", "high", "ultra"],
        ),
        option(
            "mode",
            "mode",
            "default",
            &["default", "plan", "bypass", "acceptEdits", "auto"],
        ),
    ]
}

/// An agent whose defaults are the model `astra` and the effort `medium`.
#[derive(Default)]
struct Fixture {
    keeps_settings: bool,
    /// What a session resumes with, and then runs with.
    session: Mutex<Values>,
    calls: Mutex<Vec<String>>,
    sink: Mutex<Option<EventSink>>,
    reads: AtomicU64,
    changed_defaults: AtomicBool,
}

impl Fixture {
    /// The session goes on with these values.
    fn change(&self, changed: &[(&str, &str)]) {
        self.session.lock().unwrap().extend(values(changed));
    }

    fn report(&self) -> Vec<ConfigOption> {
        let options = options(&self.session.lock().unwrap());
        let event = SessionEvent::Options(options.clone());
        if let Some(sink) = &*self.sink.lock().unwrap() {
            let _ = sink.send(event);
        }
        options
    }
}

struct FixtureSession(Arc<Fixture>);

#[async_trait]
impl Session for FixtureSession {
    fn native_id(&self) -> &str {
        "thread"
    }
    fn current_options(&self) -> Option<Vec<ConfigOption>> {
        Some(options(&self.0.session.lock().unwrap()))
    }
    async fn send(&self, _: Vec<ContentBlock>) -> Result<()> {
        unreachable!()
    }
    async fn interrupt(&self) -> Result<()> {
        unreachable!()
    }
    async fn set_option(&self, id: &str, value: &str) -> Result<Vec<ConfigOption>> {
        let call = format!("{id}={value}");
        self.0.calls.lock().unwrap().push(call);
        let mut session = self.0.session.lock().unwrap();
        session.insert(id.into(), value.into());
        drop(session);
        Ok(self.0.report())
    }
    async fn respond(&self, _: &str, _: RequestResolution) -> Result<()> {
        unreachable!()
    }
    async fn detach(&self) {
        self.0.sink.lock().unwrap().take();
    }
    fn wire_log(&self) -> Arc<WireLog> {
        Arc::new(WireLog::default())
    }
}

struct FixtureAgent(Arc<Fixture>);

#[async_trait]
impl Agent for FixtureAgent {
    fn id(&self) -> &str {
        "claude"
    }
    fn defaults_revision(&self) -> Option<String> {
        let changed = self.0.changed_defaults.load(Ordering::SeqCst);
        Some(if changed { "2" } else { "1" }.into())
    }
    fn keeps_settings(&self) -> bool {
        self.0.keeps_settings
    }
    async fn info(&self) -> AgentInfo {
        let mut info = crate::registry::disabled_info(self.id());
        (info.installed, info.version) = (true, Some("1".into()));
        info
    }
    async fn authenticate(&self, _: &str) -> Result<arco_agent_api::SignIn> {
        unreachable!()
    }
    async fn options(&self, _: Option<&Path>, selected: &Values) -> Result<AgentOptions> {
        self.0.reads.fetch_add(1, Ordering::SeqCst);
        Ok(AgentOptions {
            options: options(selected),
            commands: Vec::new(),
        })
    }
    async fn list(&self, _: Option<String>) -> Result<SessionPage> {
        Ok(SessionPage::default())
    }
    async fn read(&self, _: &str, _: Option<&Path>) -> Result<Transcript> {
        Ok(Transcript::default())
    }
    async fn start(&self, _: StartRequest, _: EventSink) -> Result<Arc<dyn Session>> {
        unreachable!()
    }
    async fn attach(&self, _: &str, _: Option<&Path>, sink: EventSink) -> Result<Arc<dyn Session>> {
        *self.0.sink.lock().unwrap() = Some(sink);
        self.0.report();
        Ok(Arc::new(FixtureSession(self.0.clone())))
    }
    async fn fork(
        &self,
        _: &str,
        _: Option<&Path>,
        _: Option<&str>,
        _: EventSink,
    ) -> Result<Arc<dyn Session>> {
        unreachable!()
    }
    async fn shutdown(&self) {}
}

const ID: &str = "claude:thread";

struct Bench {
    _root: tempfile::TempDir,
    fixture: Arc<Fixture>,
    core: Arc<Core>,
    thread: Arc<Thread>,
}

impl Bench {
    fn new(fixture: Fixture) -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let fixture = Arc::new(fixture);
        let agent: Arc<dyn Agent> = Arc::new(FixtureAgent(fixture.clone()));
        let core = Core::new(home, Registry::new([agent]).unwrap());
        let cwd = crate::files::directory(root.path()).unwrap();
        let cwd = Some(cwd.to_string_lossy().into_owned());
        let mut summary = new_summary("claude", "thread", "Test".into(), cwd);
        summary.model = Some("astra".into());
        core.store.attached(&summary, "Test").unwrap();
        let thread = Arc::new(Thread::new(&core, Timeline::new(summary)));
        let thread = core.sessions.insert(thread);
        Self {
            _root: root,
            fixture,
            core,
            thread,
        }
    }

    fn save(&self, choices: &[(&str, &str)]) {
        let choices = values(choices);
        let save = |state: &mut crate::home::State| {
            state.threads.entry(ID.into()).or_default().options = choices;
        };
        self.core.home.change_state(save).unwrap();
    }

    /// What the last session reported, under this version of the agent.
    fn reported(&self, version: Option<&str>, last: &[(&str, &str)]) {
        let version = match version {
            Some(version) => Some(version.into()),
            None => self.core.detected_options_version("claude"),
        };
        let options = options(&values(last));
        let store = &self.core.store;
        store.set_thread_options(ID, version, &options).unwrap();
    }

    async fn opened(&self) -> Values {
        shown(&self.core.open_thread(ID, Some(1)).await.unwrap().options)
    }

    async fn catalogue(&self) -> arco_proto::rpc::AgentOptionsResult {
        let summary = self.thread.state.lock().unwrap().summary.clone();
        let params = AgentOptionsParams {
            agent_id: "claude".into(),
            cwd: summary.cwd,
            selected: None,
            prepare: None,
            thread_id: None,
        };
        self.core.agent_options(params).await.unwrap()
    }
}

fn shown(options: &[ConfigOption]) -> Values {
    let options = options.iter();
    options
        .map(|o| (o.id.clone(), o.current_value.clone()))
        .collect()
}

#[tokio::test]
async fn a_conversation_without_a_session_shows_its_own_effort_and_not_the_default() {
    let bench = Bench::new(Fixture::default());
    // A window opens the last conversation before the agents are looked for.
    bench.reported(Some("1"), &[("effort", "ultra")]);
    assert_eq!(bench.opened().await["effort"], "ultra");

    bench.core.agents(false).await;
    // An update of Arco or the agent only puts the choices in doubt.
    bench.catalogue().await;
    assert_eq!(bench.opened().await["effort"], "ultra");
    // The next session starts with what the user chose here, so that shows.
    bench.reported(None, &[("effort", "medium")]);
    bench.save(&[("effort", "high"), ("mode", "removed")]);
    let opened = bench.opened().await;
    assert_eq!((&*opened["effort"], &*opened["mode"]), ("high", "default"));
}

#[tokio::test]
async fn a_catalogue_for_a_conversation_names_the_values_of_that_conversation() {
    for (keeps_settings, unknown) in [(false, "medium"), (true, "")] {
        let bench = Bench::new(Fixture {
            keeps_settings,
            ..Fixture::default()
        });
        bench.core.agents(false).await;
        let catalogue = bench.catalogue().await;
        assert_eq!(shown(&catalogue.options)["effort"], "medium");
        let ask = || async {
            let answer = bench
                .core
                .with_thread_values(ID.into(), catalogue.clone())
                .await;
            shown(&answer.unwrap().options)
        };
        // A default is for new conversations, unless every session begins with it.
        let answer = ask().await;
        assert_eq!((&*answer["model"], &*answer["effort"]), ("astra", unknown));
        assert_eq!(bench.opened().await["effort"], unknown);
        bench.save(&[("effort", "ultra")]);
        assert_eq!(ask().await["effort"], "ultra");
        // A session answers for itself.
        bench.thread.attach(None).await.unwrap();
        bench.fixture.change(&[("effort", "high")]);
        assert_eq!(ask().await["effort"], "high");
    }
}

#[tokio::test]
async fn a_session_that_starts_again_shows_what_holds_and_none_of_the_steps_to_it() {
    let bench = Bench::new(Fixture::default());
    let mut events = bench.core.events.subscribe();
    bench.core.agents(false).await;
    bench.save(&[("effort", "ultra"), ("mode", "plan")]);
    bench.thread.attach(None).await.unwrap();
    // Reports of earlier steps can still arrive.
    let old = SessionEvent::Options(options(&values(&[("effort", "high")])));
    assert!(bench.thread.handle(0, old));
    tokio::time::sleep(Duration::from_millis(50)).await;
    let mut efforts = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let ServerEvent::Thread {
            event: ThreadEvent::Options { options },
            ..
        } = &*event
        {
            efforts.push(shown(options)["effort"].clone());
        }
    }
    assert_eq!(efforts, ["ultra"]);
    let calls = bench.fixture.calls.lock().unwrap().clone();
    assert_eq!(calls, ["mode=plan", "effort=ultra"]);
}

#[tokio::test]
async fn a_newer_choice_made_in_another_program_is_not_undone() {
    // The effort the session resumes with, what it last reported here, and what then holds.
    for (keeps_settings, resumed, last, holds) in [
        (true, "medium", "ultra", "medium"),
        (true, "medium", "medium", "ultra"),
        (false, "medium", "ultra", "ultra"),
    ] {
        let bench = Bench::new(Fixture {
            keeps_settings,
            session: Mutex::new(values(&[("effort", resumed)])),
            ..Fixture::default()
        });
        bench.core.agents(false).await;
        bench.reported(None, &[("effort", last), ("mode", "plan")]);
        bench.save(&[("effort", "ultra"), ("mode", "plan")]);
        let session = bench.thread.attach(None).await.unwrap();
        let now = shown(&session.current_options().unwrap());
        // Access stays as it was set here.
        assert_eq!((&*now["effort"], &*now["mode"]), (holds, "plan"));
        assert_eq!(bench.core.home.saved_thread_options(ID)["effort"], holds);
    }
}

#[tokio::test]
async fn a_mode_that_the_agent_ends_itself_does_not_come_back_with_the_next_session() {
    // What held before planning, what the agent goes on with, and what the next session gets.
    for (keeps_settings, before, after, next, effort) in [
        // The agent also falls back to another effort, which it does not keep.
        (false, "default", "default", "default", "ultra"),
        (false, "bypass", "bypass", "bypass", "ultra"),
        // An agent does not raise its own access for later.
        (false, "default", "bypass", "plan", "ultra"),
        (true, "default", "default", "default", "high"),
    ] {
        let bench = Bench::new(Fixture {
            keeps_settings,
            ..Fixture::default()
        });
        bench.core.agents(false).await;
        bench.save(&[("mode", before), ("effort", "ultra")]);
        bench.thread.attach(None).await.unwrap();
        let choice = ThreadSetOptionParams {
            thread_id: ID.into(),
            option_id: "mode".into(),
            value: "plan".into(),
        };
        bench.thread.set_option(choice).await.unwrap();
        assert_eq!(bench.core.home.saved_thread_options(ID)["mode"], "plan");
        // The user approved the plan in a request of the agent.
        bench.fixture.change(&[("mode", after), ("effort", "high")]);
        bench.fixture.report();
        let wanted = values(&[("mode", next), ("effort", effort)]);
        let followed = async {
            while bench.core.home.saved_thread_options(ID) != wanted {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let followed = tokio::time::timeout(Duration::from_secs(3), followed).await;
        let saved = bench.core.home.saved_thread_options(ID);
        assert_eq!(saved, wanted, "{before} {after} {followed:?}");
    }
}

#[tokio::test]
async fn options_are_read_again_after_the_defaults_changed_in_the_agent_itself() {
    let bench = Bench::new(Fixture::default());
    bench.core.agents(false).await;
    let reads = || bench.fixture.reads.load(Ordering::SeqCst);
    bench.catalogue().await;
    bench.catalogue().await;
    assert_eq!(reads(), 1, "served from what is known");
    bench.fixture.changed_defaults.store(true, Ordering::SeqCst);
    bench.catalogue().await;
    bench.catalogue().await;
    assert_eq!(reads(), 2);
}

/// The user can allow something "for this session" in a request, which the agent then reports like
/// any other change of its mode.
#[tokio::test]
async fn an_agent_raises_its_access_only_for_the_running_session() {
    for (saved, now, next) in [
        ("default", "acceptEdits", "default"),
        ("acceptEdits", "auto", "acceptEdits"),
        // Arco does not know how much this one allows.
        ("default", "bypass", "default"),
        // Less than what the user chose is no risk.
        ("acceptEdits", "default", "default"),
        ("auto", "acceptEdits", "acceptEdits"),
    ] {
        let bench = Bench::new(Fixture {
            keeps_settings: true,
            ..Fixture::default()
        });
        bench.core.agents(false).await;
        bench.save(&[("mode", saved), ("effort", "medium")]);
        bench.thread.attach(None).await.unwrap();
        let runs_with = |mode: &str| {
            let options = bench.thread.state.lock().unwrap().options.clone();
            let mut options = options.iter();
            options.any(|one| one.id == "mode" && one.current_value == mode)
        };
        until(|| runs_with(saved)).await;
        bench.fixture.change(&[("mode", now)]);
        bench.fixture.report();
        until(|| runs_with(now)).await;
        // One change is saved after the other, so the first is dealt with once the second is there.
        bench.fixture.change(&[("effort", "high")]);
        bench.fixture.report();
        let kept = || bench.core.home.saved_thread_options(ID);
        until(|| kept()["effort"] == "high").await;
        assert_eq!(kept()["mode"], next, "{saved} {now}");
    }
}
