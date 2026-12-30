use super::*;

#[test]
fn a_side_question_counts_as_active_work() {
    let sessions = Sessions::default();
    let thread = dormant("asking", 10, Instant::now());
    sessions
        .0
        .lock()
        .unwrap()
        .insert("codex:asking".into(), thread.clone());
    assert!(!sessions.has_active_work());
    thread.state.lock().unwrap().side_questions = 1;
    assert!(sessions.has_active_work());
    assert!(
        !thread
            .state
            .lock()
            .unwrap()
            .can_release_idle(Duration::ZERO)
    );
}

#[tokio::test]
async fn native_fork_stays_attached_when_overlay_write_fails() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    core.ledger_ready().await;
    let state = Timeline::new(new_summary("queue-fixture", "parent", "A".into(), None));
    let thread_id = state.summary.id.clone();
    core.sessions.insert(Arc::new(Thread::new(&core, state)));
    let path = core.home.root().join("state.json");
    if path.exists() {
        std::fs::rename(&path, path.with_extension("bak")).unwrap();
    }
    std::fs::create_dir(&path).unwrap();
    let (child, thread) = core
        .fork_thread(ThreadForkParams {
            thread_id,
            turn_id: None,
        })
        .await
        .unwrap();
    assert_eq!(child.native_id, "live");
    assert!(Arc::ptr_eq(&core.sessions.get(&child.id).unwrap(), &thread));
    assert!(thread.state.lock().unwrap().session.is_some());
    assert!(core.home.read_state(|s| !s.threads.contains_key(&child.id)));
}

#[tokio::test]
async fn unbound_threads_ignore_a_damaged_ledger_and_managed_auth_is_single_shot() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    std::fs::write(home.root().join("conversations.sqlite3"), b"corrupt").unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    core.ledger_ready().await;
    assert_eq!(core.conversation_health().status, "recovery");
    let state = Timeline::new(new_summary("queue-fixture", "legacy", "L".into(), None));
    let thread = Arc::new(Thread::new(&core, state));
    let s = thread.snapshot(Some(1));
    assert!(!core.managed_thread(&s.thread.id));
    assert!(
        core.admit_native((s.clone(), 0), &[], None, false)
            .await
            .unwrap()
            .is_none()
    );
    core.admit_model_change(
        s,
        &ThreadSetOptionParams {
            thread_id: "queue-fixture:legacy".into(),
            option_id: "model".into(),
            value: "m".into(),
        },
    )
    .await
    .unwrap();
    let count = AtomicU64::new(0);
    let trace = Arc::new(arco_agent_api::SubmissionTrace::default());
    let preflight: Result<()> = arco_agent_api::SUBMISSION_TRACE
        .scope(
            trace,
            core.submit_once(&core.registry(), "queue-fixture", || async {
                arco_agent_api::preparing_prompt();
                Err(AgentError::new(
                    ErrorCode::AuthRequired,
                    "initialize refused",
                ))
            }),
        )
        .await;
    assert_eq!(preflight.unwrap_err().code, ErrorCode::AgentUnavailable);
    let result: Result<()> = core
        .submit_once(&core.registry(), "queue-fixture", || async {
            count.fetch_add(1, Ordering::SeqCst);
            assert!(arco_agent_api::SINGLE_SUBMISSION.try_with(|_| ()).is_ok());
            Err(AgentError::new(ErrorCode::AuthRequired, "after write"))
        })
        .await;
    assert_eq!(result.unwrap_err().code, ErrorCode::DeliveryUnknown);
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert!(arco_agent_api::SINGLE_SUBMISSION.try_with(|_| ()).is_err());
}

/// Magpie answers side questions from what it saved, so a conversation at rest is attached first.
struct SavedContextAgent(AtomicU64);

#[arco_agent_api::async_trait]
impl arco_agent_api::Agent for SavedContextAgent {
    fn id(&self) -> &str {
        "magpie"
    }
    /// Before its process runs, a snapshot cannot tell what it supports.
    fn snapshot(&self) -> Option<AgentInfo> {
        let mut info = crate::registry::disabled_info(self.id());
        info.installed = true;
        Some(info)
    }
    async fn info(&self) -> AgentInfo {
        let mut info = self.snapshot().unwrap();
        info.capabilities.side_question = true;
        info
    }
    async fn authenticate(&self, _: &str) -> Result<arco_agent_api::SignIn> {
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
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::new(QuietSession))
    }
    async fn shutdown(&self) {}
}

#[tokio::test]
async fn a_side_chat_attaches_a_resting_conversation_unless_it_moves_to_another_agent() {
    use arco_proto::rpc::{SideChatId, SideChatParams};
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent = Arc::new(SavedContextAgent(AtomicU64::new(0)));
    let core = Core::new(
        home,
        crate::registry::Registry::new([agent.clone() as Arc<dyn arco_agent_api::Agent>]).unwrap(),
    );
    core.ledger_ready().await;
    let state = Timeline::new(new_summary("magpie", "live", "Main".into(), None));
    let thread_id = state.summary.id.clone();
    let thread = core.sessions.insert(Arc::new(Thread::new(&core, state)));
    let mut chats = crate::sessions::side_chat::Slot::default();
    let mut ask = || {
        chats
            .prepare(SideChatParams {
                question_id: 0,
                id: SideChatId {
                    thread_id: thread_id.clone(),
                    chat_id: 1,
                },
                question: "Why?".into(),
                follow: true,
                require_existing: false,
                inference: Default::default(),
            })
            .unwrap()
            .run(&core)
    };
    let moving = thread.route_gate.write().await;
    assert_eq!(ask().await.unwrap_err().code, ErrorCode::Busy);
    assert_eq!(agent.0.load(Ordering::SeqCst), 0);
    drop(moving);
    // The fixture has no answer. The question got as far as the attached session.
    assert_eq!(ask().await.unwrap_err().code, ErrorCode::BadRequest);
    assert_eq!(agent.0.load(Ordering::SeqCst), 1);
    assert!(thread.state.lock().unwrap().session.is_some());
    let (refreshed, _) = core.registry().replace(&[], &Default::default());
    core.install_registry(refreshed);
    assert_eq!(ask().await.unwrap_err().code, ErrorCode::BadRequest);
    assert_eq!(agent.0.load(Ordering::SeqCst), 1);
    let replacement: Arc<dyn arco_agent_api::Agent> =
        Arc::new(SavedContextAgent(AtomicU64::new(0)));
    core.install_registry(crate::registry::Registry::new([replacement]).unwrap());
    assert_eq!(ask().await.unwrap_err().code, ErrorCode::HistoryChanged);
}
