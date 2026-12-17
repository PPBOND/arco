use super::*;

/// Opening an old conversation attaches its session, and the agent then reports its model,
/// title, status and commands. None of that is activity, so the conversation keeps its place in
/// every list until something happens in it.
#[tokio::test]
async fn opening_an_old_conversation_keeps_its_place_until_it_has_new_activity() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(ResumeAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    // `QuietSession` resumes the native session "live".
    let mut state = Timeline::new(new_summary("resume-fixture", "live", "Old".into(), None));
    state.summary.updated_at = 1_000;
    let thread = core.sessions.insert(Arc::new(Thread::new(&core, state)));
    let updated = || thread.state.lock().unwrap().summary.updated_at;

    thread.attach(None).await.unwrap();
    assert!(thread.state.lock().unwrap().summary.live);
    assert_eq!(updated(), 1_000, "attaching is not activity");
    for event in [
        SessionEvent::Model(Some("model".into())),
        SessionEvent::Title("Renamed".into()),
        SessionEvent::Status(ThreadStatus::Idle),
        SessionEvent::Commands(Vec::new()),
    ] {
        assert!(thread.handle(0, event));
    }
    assert_eq!(updated(), 1_000, "reports on attach are not activity");

    assert!(thread.handle(0, SessionEvent::Status(ThreadStatus::Running)));
    assert!(updated() > 1_000, "a turn starting is activity");
}

/// An agent whose sessions resume, for opening an existing conversation.
struct ResumeAgent;

#[arco_agent_api::async_trait]
impl arco_agent_api::Agent for ResumeAgent {
    fn id(&self) -> &str {
        "resume-fixture"
    }
    async fn info(&self) -> AgentInfo {
        crate::registry::disabled_info(self.id())
    }
    async fn authenticate(&self, _: &str) -> Result<AuthenticateResult> {
        unreachable!()
    }
    async fn options(
        &self,
        _: Option<&Path>,
        _: &BTreeMap<String, String>,
    ) -> Result<arco_agent_api::AgentOptions> {
        unreachable!()
    }
    async fn list(&self, _: Option<String>) -> Result<arco_agent_api::SessionPage> {
        Ok(arco_agent_api::SessionPage::default())
    }
    async fn read(&self, _: &str, _: Option<&Path>) -> Result<Transcript> {
        Ok(Transcript::default())
    }
    async fn start(
        &self,
        _: StartRequest,
        _: arco_agent_api::EventSink,
    ) -> Result<Arc<dyn Session>> {
        unreachable!()
    }
    async fn attach(
        &self,
        _: &str,
        _: Option<&Path>,
        _: arco_agent_api::EventSink,
    ) -> Result<Arc<dyn Session>> {
        Ok(Arc::new(QuietSession))
    }
    async fn fork(
        &self,
        _: &str,
        _: Option<&Path>,
        _: Option<&str>,
        _: arco_agent_api::EventSink,
    ) -> Result<Arc<dyn Session>> {
        unreachable!()
    }
    async fn shutdown(&self) {}
}
