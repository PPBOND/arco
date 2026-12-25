use super::*;
use arco_agent_api::{SignIn as Running, SignInPrompt};
use std::sync::atomic::AtomicUsize;

const PAGE: &str = "https://example.test/sign-in";

/// Signs in when it gets the code `good`. It counts the sign-ins that were given up.
#[derive(Default)]
struct Account {
    signed_in: Arc<AtomicBool>,
    given_up: Arc<AtomicUsize>,
    looked: AtomicUsize,
}

struct Waiting(Option<Arc<AtomicUsize>>);

impl Waiting {
    fn over(mut self) {
        self.0 = None;
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        if let Some(given_up) = &self.0 {
            given_up.fetch_add(1, Ordering::SeqCst);
        }
    }
}

#[arco_agent_api::async_trait]
impl arco_agent_api::Agent for Account {
    fn id(&self) -> &str {
        "claude"
    }

    async fn info(&self) -> AgentInfo {
        self.looked.fetch_add(1, Ordering::SeqCst);
        let mut info = crate::registry::disabled_info("claude");
        info.installed = true;
        (info.auth.state, info.auth.account) = if self.signed_in.load(Ordering::SeqCst) {
            (AuthState::Ok, Some("Pro".into()))
        } else {
            (AuthState::Required, None)
        };
        info
    }

    async fn authenticate(&self, method: &str) -> Result<Running> {
        if method == "at-once" {
            self.signed_in.store(true, Ordering::SeqCst);
            return Ok(Running::finished());
        }
        let (send, mut codes) = tokio::sync::mpsc::unbounded_channel::<String>();
        let signed_in = self.signed_in.clone();
        let waiting = Waiting(Some(self.given_up.clone()));
        let prompt = SignInPrompt {
            url: Some(PAGE.into()),
            opened: true,
            ..SignInPrompt::default()
        };
        let end = async move {
            let code = codes.recv().await;
            waiting.over();
            if code.as_deref() == Some("good") {
                signed_in.store(true, Ordering::SeqCst);
                Ok(())
            } else {
                Err(AgentError::new(ErrorCode::AuthRequired, "Wrong code"))
            }
        };
        Ok(Running::waiting(prompt, end).taking_code(send))
    }

    async fn sign_out(&self, _: Option<&str>) -> Result<Option<String>> {
        self.signed_in.store(false, Ordering::SeqCst);
        Ok(Some("The key in the environment stays".into()))
    }

    async fn options(
        &self,
        _: Option<&Path>,
        _: &BTreeMap<String, String>,
    ) -> Result<arco_agent_api::AgentOptions> {
        unreachable!()
    }
    async fn list(&self, _: Option<String>) -> Result<arco_agent_api::SessionPage> {
        Ok(Default::default())
    }
    async fn read(&self, _: &str, _: Option<&Path>) -> Result<arco_agent_api::Transcript> {
        unreachable!()
    }
    async fn start(
        &self,
        _: arco_agent_api::StartRequest,
        _: arco_agent_api::EventSink,
    ) -> Result<Arc<dyn arco_agent_api::Session>> {
        unreachable!()
    }
    async fn attach(
        &self,
        _: &str,
        _: Option<&Path>,
        _: arco_agent_api::EventSink,
    ) -> Result<Arc<dyn arco_agent_api::Session>> {
        unreachable!()
    }
    async fn fork(
        &self,
        _: &str,
        _: Option<&Path>,
        _: Option<&str>,
        _: arco_agent_api::EventSink,
    ) -> Result<Arc<dyn arco_agent_api::Session>> {
        unreachable!()
    }
    async fn shutdown(&self) {}
}

fn home(root: &Path) -> Home {
    Home::open(root.join(".arco"), root.to_owned()).unwrap()
}

fn start(method: &str) -> AuthenticateParams {
    AuthenticateParams {
        agent_id: "claude".into(),
        method_id: method.into(),
    }
}

fn code(code: &str) -> SignInCodeParams {
    SignInCodeParams {
        agent_id: "claude".into(),
        code: code.into(),
    }
}

/// The next change to the sign-in that clients are told about.
async fn told(events: &mut broadcast::Receiver<Arc<ServerEvent>>) -> Option<SignIn> {
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), events.recv());
        if let ServerEvent::SignInChanged { sign_in, .. } = &*event.await.unwrap().unwrap() {
            return sign_in.clone();
        }
    }
}

#[tokio::test]
async fn a_sign_in_takes_a_code_and_ends_with_the_account_or_the_reason() {
    let temp = tempfile::tempdir().unwrap();
    let agent = Arc::new(Account::default());
    let registry = Registry::new([agent.clone() as Arc<dyn arco_agent_api::Agent>]).unwrap();
    let core = Core::new(home(temp.path()), registry);
    let state = async || core.agents(false).await[0].auth.state;
    assert_eq!(state().await, AuthState::Required);
    let mut events = core.events.subscribe();

    let answer = core.authenticate(start("page"), false).await.unwrap();
    assert_eq!(answer.url, None, "the program has opened the page");
    let shown = told(&mut events).await.unwrap();
    assert_eq!(shown.url.as_deref(), Some(PAGE));
    assert!(shown.takes_code && shown.error.is_none());
    assert_eq!(core.sign_ins(), [shown]);
    for bad in ["", "  ", "a\nb"] {
        assert!(core.send_sign_in_code(&code(bad)).is_err(), "{bad:?}");
    }
    core.send_sign_in_code(&code(" wrong ")).unwrap();
    let failed = told(&mut events).await.unwrap();
    assert_eq!(failed.error.as_deref(), Some("Wrong code"));
    assert_eq!((failed.url, failed.takes_code), (None, false));
    assert!(core.send_sign_in_code(&code("good")).is_err());
    assert_eq!(state().await, AuthState::Required);

    // Starting over puts the reason away, and once more gives the running one up.
    let answer = core.authenticate(start("page"), true).await.unwrap();
    assert_eq!(answer.url.as_deref(), Some(PAGE), "it opened out of sight");
    assert_eq!(told(&mut events).await, None);
    assert!(told(&mut events).await.is_some());
    core.authenticate(start("page"), false).await.unwrap();
    assert_eq!(told(&mut events).await, None);
    assert!(told(&mut events).await.is_some());
    assert_eq!(agent.given_up.load(Ordering::SeqCst), 1);

    // The account is known when the sign-in goes, and nothing else is looked at again.
    let looked = agent.looked.load(Ordering::SeqCst);
    core.send_sign_in_code(&code("good")).unwrap();
    assert_eq!(told(&mut events).await, None);
    assert_eq!(state().await, AuthState::Ok);
    assert_eq!(agent.looked.load(Ordering::SeqCst), looked + 1);

    let out = SignOutParams {
        agent_id: "claude".into(),
        method_id: None,
    };
    let answer = core.sign_out(out).await.unwrap();
    assert!(answer.message.unwrap().contains("environment"));
    assert_eq!(state().await, AuthState::Required);
    core.authenticate(start("at-once"), false).await.unwrap();
    assert_eq!(state().await, AuthState::Ok);
    assert!(core.sign_ins().is_empty());
}

#[tokio::test]
async fn usage_goes_with_the_account_it_belongs_to() {
    let temp = tempfile::tempdir().unwrap();
    let agent = Arc::new(Account::default());
    let registry = Registry::new([agent as Arc<dyn arco_agent_api::Agent>]).unwrap();
    let core = Core::new(home(temp.path()), registry);
    let shown = async || core.agents(false).await[0].rate_limits.len();
    core.authenticate(start("at-once"), false).await.unwrap();
    core.agents(false).await;
    let limit = json!({"label": "5h", "usedPercent": 40.0, "resetsAt": null});
    let limit: arco_proto::RateLimit = serde_json::from_value(limit).unwrap();
    core.record_agent_rate_limits("claude", vec![limit]);
    assert_eq!(shown().await, 1);
    // The same account again.
    core.authenticate(start("at-once"), false).await.unwrap();
    assert_eq!(shown().await, 1);
    let out = SignOutParams {
        agent_id: "claude".into(),
        method_id: None,
    };
    core.sign_out(out).await.unwrap();
    assert_eq!(shown().await, 0);
    core.authenticate(start("at-once"), false).await.unwrap();
    assert_eq!(shown().await, 0);
}

#[tokio::test]
async fn giving_up_frees_the_program_for_a_change_of_its_settings() {
    let temp = tempfile::tempdir().unwrap();
    let agent = Arc::new(Account::default());
    let registry = Registry::new([agent.clone() as Arc<dyn arco_agent_api::Agent>]).unwrap();
    let core = Core::new(home(temp.path()), registry);
    core.agents(false).await;
    core.authenticate(start("page"), false).await.unwrap();
    core.cancel_sign_in("claude");
    assert!(core.sign_ins().is_empty());
    core.cancel_sign_in("claude");
    core.authenticate(start("page"), false).await.unwrap();
    // Switching the agent off does not wait for a page that nobody looks at.
    let patch = json!({"agents": {"claude": {"enabled": false}}});
    core.update_settings(SettingsUpdateParams { patch })
        .await
        .unwrap();
    assert!(core.sign_ins().is_empty());
    assert_eq!(agent.given_up.load(Ordering::SeqCst), 2);
    assert!(core.authenticate(start("page"), false).await.is_err());
}

#[cfg(all(feature = "claude", feature = "codex"))]
#[tokio::test]
async fn an_added_agent_has_a_folder_of_its_own_until_it_is_removed() {
    let temp = tempfile::tempdir().unwrap();
    let home = home(temp.path());
    let registry = Registry::from_settings(&home.settings(), home.root()).unwrap();
    let core = Core::new(home, registry);
    // Nothing is started: these agents are only listed.
    let known = {
        let registry = core.registry();
        registry
            .all()
            .filter_map(|agent| agent.snapshot())
            .collect()
    };
    core.detection.write().unwrap().agents = Some(known);
    let missing = temp.path().join("missing.exe");
    let patch = json!({"agents": {
        "claude": {"binaryPath": missing}, "codex": {"binaryPath": missing},
    }});
    core.update_settings(SettingsUpdateParams { patch })
        .await
        .unwrap();
    let add = async |harness: &str, name: Option<&str>, folder: Option<&Path>| {
        core.add_agent(AgentAddParams {
            harness: harness.into(),
            name: name.map(Into::into),
            folder: folder.map(|folder| folder.to_str().unwrap().into()),
        })
        .await
    };
    let first = add("claude", Some(" Work 工作 "), None)
        .await
        .unwrap()
        .agent_id;
    let second = add("claude", Some("work"), None).await.unwrap().agent_id;
    let names = async || {
        let agents = core.agents(false).await;
        let added = agents.into_iter().filter(|a| is_added_agent(&a.id));
        added.map(|a| (a.id, a.name)).collect::<BTreeMap<_, _>>()
    };
    assert_eq!(names().await[&first], "Work 工作");
    let folder = |id: &str| {
        let settings = core.home.settings();
        PathBuf::from(&settings.agents[id].env["CLAUDE_CONFIG_DIR"])
    };
    assert!(folder(&first).ends_with("agents/claude-work"));
    assert!(folder(&second).ends_with("agents/claude-work-2"));
    assert_eq!(
        core.registry().history_paths[&first],
        [folder(&first).join("projects")]
    );
    for (harness, name) in [("gemini", None), ("claude", Some("")), (&first, None)] {
        assert!(add(harness, name, None).await.is_err(), "{harness}");
    }
    assert!(add("claude", None, Some(&folder(&first))).await.is_err());
    #[cfg(feature = "antigravity-store")]
    {
        // Before 1.5.16 every folder has the sign-in of the whole computer.
        let set = |version: &str| {
            let mut detection = core.detection.write().unwrap();
            let agents = detection.agents.as_mut().unwrap();
            let agy = agents.iter_mut().find(|a| a.id == "antigravity");
            agy.unwrap().version = Some(version.into());
        };
        for old in ["1.5.15", "unknown"] {
            set(old);
            let refused = add("antigravity", Some("Work"), None).await.unwrap_err();
            assert!(refused.message.contains("1.5.16"), "{}", refused.message);
        }
        set("1.5.16");
        let id = add("antigravity", Some("Work"), None)
            .await
            .unwrap()
            .agent_id;
        let settings = core.home.settings();
        let folder = Path::new(&settings.agents[&id].env["ANTIGRAVITY_GEMINI_DIR"]);
        assert!(folder.ends_with("agents/antigravity-work/.gemini"));
        let params = AgentRemoveParams {
            agent_id: id,
            sign_out: false,
        };
        core.remove_agent(params).await.unwrap();
    }
    std::fs::write(temp.path().join("notes.txt"), "").unwrap();
    assert!(add("codex", None, Some(temp.path())).await.is_err());

    // A new name starts nothing again.
    let before = core.registry();
    let rename = |name: Value| json!({"agents": {(&first): {"name": name}}});
    let update = async |patch| core.update_settings(SettingsUpdateParams { patch }).await;
    update(rename(json!("Team"))).await.unwrap();
    assert_eq!(names().await[&first], "Team");
    assert!(update(rename(json!("a\nb"))).await.is_err());
    update(rename(Value::Null)).await.unwrap();
    assert_eq!(names().await[&first], "Claude Code · claude-work");
    assert!(Arc::ptr_eq(&before, &core.registry()));

    let remove = async |id: &str| {
        core.remove_agent(AgentRemoveParams {
            agent_id: id.into(),
            sign_out: false,
        })
        .await
    };
    let kept = folder(&first);
    std::fs::create_dir(kept.join("projects")).unwrap();
    remove(&first).await.unwrap();
    assert_eq!(names().await.into_keys().collect::<Vec<_>>(), [second]);
    assert!(core.registry().get(&first).is_err());
    assert!(kept.is_dir(), "conversations stay on disk");
    for id in ["claude", &first] {
        assert!(remove(id).await.is_err());
    }
    let offered = core.unused_folders();
    assert!(
        offered
            .iter()
            .any(|f| Path::new(&f.folder).ends_with("claude-work"))
    );
    assert_eq!(
        add("claude", None, Some(&kept)).await.unwrap().agent_id,
        first
    );
}
