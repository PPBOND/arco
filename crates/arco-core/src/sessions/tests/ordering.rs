use super::*;

/// Opening an old conversation attaches its session, and the agent then reports its model,
/// title, status and commands. None of that is activity, so the conversation keeps its place in
/// every list until something happens in it.
#[tokio::test]
async fn opening_an_old_conversation_keeps_its_place_until_it_has_new_activity() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(ResumeAgent(None));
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

/// Codex ends a turn only after the user's Stop hooks, which can take half a minute. The answer is
/// complete before that, and every client hears of it. The turn itself is not over.
#[tokio::test]
async fn an_answer_is_complete_while_only_a_hook_of_the_user_still_runs() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(ResumeAgent(None));
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    let state = Timeline::new(new_summary("resume-fixture", "live", "Old".into(), None));
    let thread = core.sessions.insert(Arc::new(Thread::new(&core, state)));
    thread.attach(None).await.unwrap();
    let item = |id: &str, kind: ItemKind| {
        SessionEvent::Item(ItemDraft {
            id: id.into(),
            ts: None,
            turn_id: Some("turn".into()),
            kind,
        })
    };
    let answer = |id: &str, streaming: bool| {
        let text = "The answer".into();
        item(id, ItemKind::AgentMessage { text, streaming })
    };
    let command = |status: &str| {
        let call = serde_json::json!({"callId":"tool","kind":"execute","title":"serve",
            "status":status,"content":[],"locations":[],"childThreadIds":[]});
        item(
            "tool",
            ItemKind::ToolCall(serde_json::from_value(call).unwrap()),
        )
    };
    let runs = || SessionEvent::AfterAnswer(Some("Stop hook".into()));
    let mut events = core.events.subscribe();
    // What the last summary that clients got says.
    let mut told = move |event: SessionEvent| {
        assert!(thread.handle(0, event));
        let mut last = None;
        while let Ok(event) = events.try_recv() {
            if let ServerEvent::Thread {
                event: ThreadEvent::Summary { thread },
                ..
            } = &*event
            {
                last = Some((thread.status, thread.after_answer.clone()));
            }
        }
        let now = thread.state.lock().unwrap().summary.clone();
        if let Some(last) = last {
            assert_eq!(last, (now.status, now.after_answer.clone()));
        }
        (now.status, now.after_answer)
    };
    let hook = Some("Stop hook".to_owned());
    let (running, idle) = (ThreadStatus::Running, ThreadStatus::Idle);

    told(SessionEvent::Status(running));
    told(command("in_progress"));
    assert_eq!(told(runs()), (running, None), "there is no answer yet");
    told(answer("first", true));
    assert_eq!(told(runs()), (running, None), "it is still being written");
    told(answer("first", false));
    assert_eq!(told(runs()), (running, hook.clone()));
    // Output of the hook, and a command left behind that ends now, change nothing.
    let notice = ItemKind::Notice {
        level: NoticeLevel::Info,
        text: "Codex hook stop: completed".into(),
        detail: None,
    };
    assert_eq!(told(item("notice", notice)), (running, hook.clone()));
    assert_eq!(told(command("completed")), (running, hook.clone()));
    // The hook sends the agent back to work.
    assert_eq!(told(SessionEvent::AfterAnswer(None)), (running, None));
    told(answer("second", false));
    assert_eq!(told(runs()), (running, hook.clone()));
    // The user writes the next message meanwhile, and the agent has yet to take it up.
    let content = vec![ContentBlock::Text {
        text: "And now".into(),
    }];
    let next = item("next", ItemKind::user(content));
    assert_eq!(told(next), (running, None));
    assert_eq!(told(runs()), (running, None));
    told(answer("third", false));
    assert_eq!(told(runs()), (running, hook));
    let end = ItemDraft::turn_end("turn", StopReason::EndTurn, None, None, None);
    assert_eq!(told(SessionEvent::Item(end)), (idle, None));
}

/// An agent whose sessions resume, for opening an existing conversation.
struct ResumeAgent(Option<Arc<RunningWorker>>);

#[arco_agent_api::async_trait]
impl arco_agent_api::Agent for ResumeAgent {
    fn id(&self) -> &str {
        if self.0.is_some() {
            "codex"
        } else {
            "resume-fixture"
        }
    }
    async fn info(&self) -> AgentInfo {
        crate::registry::disabled_info(self.id())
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
        sink: arco_agent_api::EventSink,
    ) -> Result<Arc<dyn Session>> {
        if let Some(worker) = &self.0 {
            *worker.sink.lock().unwrap() = Some(sink);
            Ok(worker.clone())
        } else {
            Ok(Arc::new(QuietSession))
        }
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

struct RunningWorker {
    active: std::sync::atomic::AtomicBool,
    sink: Mutex<Option<arco_agent_api::EventSink>>,
    sent: Mutex<Vec<Vec<ContentBlock>>>,
}

#[arco_agent_api::async_trait]
impl Session for RunningWorker {
    fn native_id(&self) -> &str {
        "worker"
    }
    fn has_active_turn(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }
    async fn inspect_child(&self, id: &str) -> Option<arco_agent_api::ChildThreadState> {
        assert_eq!(id, "worker");
        Some(arco_agent_api::ChildThreadState {
            status: Some(ThreadStatus::Running),
            input: Some(arco_agent_api::ChildInput::Direct),
            ..Default::default()
        })
    }
    async fn send(&self, content: Vec<ContentBlock>) -> Result<()> {
        assert!(
            !self.has_active_turn(),
            "Queue delivered input into the current turn"
        );
        assert!(arco_agent_api::SINGLE_SUBMISSION.try_with(|_| ()).is_ok());
        self.sent.lock().unwrap().push(content);
        Ok(())
    }
    async fn interrupt(&self) -> Result<()> {
        unreachable!()
    }
    async fn set_option(&self, _: &str, _: &str) -> Result<Vec<ConfigOption>> {
        unreachable!()
    }
    async fn respond(&self, _: &str, _: RequestResolution) -> Result<()> {
        unreachable!()
    }
    async fn detach(&self) {}
    fn wire_log(&self) -> Arc<arco_agent_api::WireLog> {
        Arc::default()
    }
}

#[tokio::test]
async fn queue_on_detached_running_worker_waits_for_its_next_turn() {
    let root = tempfile::tempdir().unwrap();
    let worker = Arc::new(RunningWorker {
        active: true.into(),
        sink: Mutex::default(),
        sent: Mutex::default(),
    });
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(ResumeAgent(Some(worker.clone())));
    let home = crate::home::Home::open(root.path().join("arco"), root.path().into()).unwrap();
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    let mut parent = Timeline::new(new_summary("codex", "parent", "Parent".into(), None));
    parent.session = Some(worker.clone());
    core.sessions.insert(Arc::new(Thread::new(&core, parent)));
    let mut summary = new_summary("codex", "worker", "Worker".into(), None);
    summary.parent = Some(ThreadParent {
        thread_id: "codex:parent".into(),
        delegated: false,
        call_id: None,
        confidence: LinkConfidence::Exact,
    });
    let child = core
        .sessions
        .insert(Arc::new(Thread::new(&core, Timeline::new(summary))));
    let content = vec![ContentBlock::Text {
        text: "Next turn only".into(),
    }];
    child
        .send(content.clone(), Some(ThreadSendMode::Queue), None)
        .await
        .unwrap();
    assert!(worker.sent.lock().unwrap().is_empty());
    assert_eq!(*child.snapshot(Some(1)).queue[0].content, content);
    worker.active.store(false, Ordering::Release);
    worker
        .sink
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .send(SessionEvent::Status(ThreadStatus::Idle))
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while worker.sent.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(*worker.sent.lock().unwrap(), [content]);
    assert!(child.snapshot(Some(1)).queue.is_empty());
}
