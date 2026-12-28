//! Children that Codex starts for itself: the user can say something to them and stop them, and
//! their parent hears of their end.
use super::*;
use arco_agent_api::{ChildInput, ChildThreadState};

type Gate = Mutex<Option<Arc<tokio::sync::Notify>>>;

/// Runs the parent. Codex takes no turns from outside for its child, but passes messages on.
pub(super) struct Owner {
    status: Mutex<ThreadStatus>,
    input: Mutex<ChildInput>,
    /// Codex answers a Stop with an error.
    refuses: std::sync::atomic::AtomicBool,
    /// Hold back the next answer about what a child does, and the next one to a Stop.
    read_gate: Gate,
    stop_gate: Gate,
    check_turn: Gate,
    native_turn: Mutex<String>,
    passed: Mutex<Vec<(String, Vec<ContentBlock>)>>,
    stopped: Mutex<Vec<String>>,
    sent: Mutex<Vec<String>>,
    /// What a child is doing, for whoever begins to listen.
    pub(super) under_way: Mutex<Vec<ItemDraft>>,
    /// What the user answered to a child.
    pub(super) answered: Mutex<Vec<(String, String, RequestResolution)>>,
    /// It knows nothing of the work of its children.
    pub(super) silent: std::sync::atomic::AtomicBool,
    /// Who listens to a child, the latest last.
    pub(super) listeners: Mutex<Vec<(String, arco_agent_api::EventSink)>>,
}

#[arco_agent_api::async_trait]
impl Session for Owner {
    fn native_id(&self) -> &str {
        "parent"
    }
    async fn inspect_child(&self, _: &str) -> Option<ChildThreadState> {
        pass(&self.read_gate).await;
        Some(ChildThreadState {
            status: Some(*self.status.lock().unwrap()),
            input: Some(*self.input.lock().unwrap()),
            ..Default::default()
        })
    }
    async fn child_record(&self, child: &str) -> Option<arco_agent_api::SessionRecord> {
        Some(arco_agent_api::SessionRecord {
            native_id: child.into(),
            title: "Ada · client io".into(),
            preview: None,
            cwd: None,
            created_at: None,
            updated_at: 1,
            source: ThreadSource::Unknown,
            origin: None,
            model: None,
            resumable: false,
            parent_native_id: Some("parent".into()),
            internal: false,
        })
    }
    async fn respond_child(
        &self,
        child: &str,
        request: &str,
        resolution: RequestResolution,
    ) -> Result<()> {
        let mut answered = self.answered.lock().unwrap();
        answered.push((child.into(), request.into(), resolution));
        Ok(())
    }
    fn follow_child(
        &self,
        child: &str,
        sink: arco_agent_api::EventSink,
    ) -> Option<Arc<arco_agent_api::EventFlow>> {
        if self.silent.load(Ordering::Relaxed) {
            return None;
        }
        for item in self.under_way.lock().unwrap().iter() {
            sink.send(SessionEvent::Item(item.clone())).unwrap();
        }
        self.listeners.lock().unwrap().push((child.into(), sink));
        Some(Arc::default())
    }
    async fn message_child(&self, child: &str, content: Vec<ContentBlock>) -> Result<String> {
        let mut passed = self.passed.lock().unwrap();
        passed.push((child.into(), content));
        Ok(format!("amsg_{}", passed.len()))
    }
    async fn interrupt_child(&self, child: &str) -> Result<()> {
        self.stopped.lock().unwrap().push(child.into());
        pass(&self.stop_gate).await;
        if self.refuses.load(Ordering::Relaxed) {
            return Err(AgentError::new(
                ErrorCode::AgentUnavailable,
                "It did not answer",
            ));
        }
        Ok(())
    }
    fn child_turn_id(&self, _: &str) -> Option<String> {
        Some(self.native_turn.lock().unwrap().clone())
    }
    async fn interrupt_child_turn(&self, child: &str, turn: &str) -> Result<()> {
        pass(&self.check_turn).await;
        if self.child_turn_id(child).as_deref() != Some(turn) {
            return Err(crate::bad_request("Stale turn"));
        }
        self.interrupt_child(child).await
    }
    async fn send(&self, content: Vec<ContentBlock>) -> Result<()> {
        let [ContentBlock::Text { text }] = content.as_slice() else {
            unreachable!()
        };
        self.sent.lock().unwrap().push(text.clone());
        Ok(())
    }
    fn steerable_turn(&self) -> Option<String> {
        Some("turn".into())
    }
    async fn steer(&self, _: &str, content: Vec<ContentBlock>) -> Result<()> {
        self.send(content).await
    }
    async fn interrupt(&self) -> Result<()> {
        Ok(())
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

async fn pass(gate: &Gate) {
    let gate = gate.lock().unwrap().take();
    if let Some(gate) = gate {
        gate.notified().await;
    }
}

fn close(gate: &Gate) -> Arc<tokio::sync::Notify> {
    gate.lock().unwrap().insert(Arc::default()).clone()
}

#[derive(Default)]
pub(super) struct Codex {
    /// What it has saved of its children.
    pub(super) saved: Mutex<Vec<ItemDraft>>,
    pub(super) reads: std::sync::atomic::AtomicUsize,
}

#[arco_agent_api::async_trait]
impl arco_agent_api::Agent for Codex {
    fn id(&self) -> &str {
        "codex"
    }
    async fn info(&self) -> AgentInfo {
        let mut info = crate::registry::disabled_info("codex");
        info.capabilities.mid_turn_input = true;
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
        Ok(Default::default())
    }
    async fn read(&self, _: &str, _: Option<&Path>) -> Result<Transcript> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        Ok(Transcript {
            items: self.saved.lock().unwrap().clone(),
            ..Default::default()
        })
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
        unreachable!("a child that its parent leads is never resumed on its own")
    }
    async fn shutdown(&self) {}
}

pub(super) struct Family {
    pub(super) core: Arc<Core>,
    pub(super) codex: Arc<Codex>,
    pub(super) owner: Arc<Owner>,
    parent: Arc<Thread>,
    pub(super) child: Arc<Thread>,
    pub(super) events: mpsc::UnboundedSender<SessionEvent>,
    /// The events of the sessions that the parent had before.
    past: Vec<mpsc::UnboundedSender<SessionEvent>>,
    _home: tempfile::TempDir,
}

const PARENT: &str = "codex:parent";

impl Family {
    /// A running child of a parent that has the given status.
    pub(super) async fn new(parent_status: ThreadStatus) -> Self {
        let home = tempfile::tempdir().unwrap();
        let codex = Arc::new(Codex::default());
        let core = Core::new(
            crate::home::Home::open(home.path().join("arco"), home.path().into()).unwrap(),
            crate::registry::Registry::new([codex.clone() as _]).unwrap(),
        );
        let owner = Self::owner();
        let summary = new_summary("codex", "parent", "Parent".into(), None);
        core.store.attached(&summary, "Parent").unwrap();
        let mut state = Timeline::new(summary);
        state.session = Some(owner.clone());
        state.relay.attach(false);
        state.status = parent_status;
        state.update_status();
        let parent = core.sessions.insert(Arc::new(Thread::new(&core, state)));
        let (events, received) = mpsc::unbounded_channel();
        parent.listen(0, received, None);
        let child = Self::thread(&core, "child", PARENT);
        let family = Self {
            core,
            codex,
            owner,
            parent,
            child,
            events,
            past: Vec::new(),
            _home: home,
        };
        family.report("child", ThreadStatus::Running).await;
        family
    }

    fn owner() -> Arc<Owner> {
        Arc::new(Owner {
            status: Mutex::new(ThreadStatus::Running),
            input: Mutex::new(ChildInput::Relayed),
            refuses: Default::default(),
            read_gate: Gate::default(),
            stop_gate: Gate::default(),
            check_turn: Gate::default(),
            native_turn: Mutex::new("first".into()),
            passed: Mutex::default(),
            stopped: Mutex::default(),
            sent: Mutex::default(),
            under_way: Mutex::default(),
            answered: Mutex::default(),
            silent: Default::default(),
            listeners: Mutex::default(),
        })
    }

    /// Gives the parent another session, in which nobody has reported a child yet.
    fn reconnect(&mut self) {
        self.owner = Self::owner();
        let (events, received) = mpsc::unbounded_channel();
        let generation = {
            let mut state = self.parent.state.lock().unwrap();
            state.session = Some(self.owner.clone());
            state.relay.attach(false);
            state.generation += 1;
            state.generation
        };
        self.parent.listen(generation, received, None);
        self.past.push(std::mem::replace(&mut self.events, events));
    }

    /// What another device sends to stop the turn that it sees now.
    fn seen_turn(&self) -> arco_proto::rpc::RelayInterruptParams {
        let actions = self.child.relay_actions().unwrap();
        arco_proto::rpc::RelayInterruptParams {
            thread_id: "codex:child".into(),
            incarnation: actions.incarnation.unwrap(),
            turn_id: actions.turn_id.unwrap(),
        }
    }

    fn refuse_stops(&self, refuses: bool) {
        self.owner.refuses.store(refuses, Ordering::Relaxed);
    }

    fn thread(core: &Arc<Core>, id: &str, parent: &str) -> Arc<Thread> {
        let mut summary = new_summary("codex", id, "review".into(), None);
        summary.resumable = false;
        summary.parent = Some(ThreadParent {
            thread_id: parent.into(),
            delegated: false,
            call_id: None,
            confidence: LinkConfidence::Exact,
        });
        let listed = core.store.mark(&summary, Some(parent), "listed", "review");
        listed.unwrap();
        core.sessions
            .insert(Arc::new(Thread::new(core, Timeline::new(summary))))
    }

    /// Has Codex report the status of a child, and waits until Arco knows it.
    pub(super) async fn report(&self, child: &str, status: ThreadStatus) {
        *self.owner.status.lock().unwrap() = status;
        self.events
            .send(SessionEvent::ChildState {
                native_id: child.into(),
                state: ChildThreadState {
                    status: Some(status),
                    input: Some(*self.owner.input.lock().unwrap()),
                    ..Default::default()
                },
            })
            .unwrap();
        let summary = self.child.snapshot(None).thread;
        until(|| {
            self.core
                .child_activity(&summary)
                .is_some_and(|child| child.works() == (status == ThreadStatus::Running))
        })
        .await;
    }

    fn told(&self) -> Vec<String> {
        self.owner.sent.lock().unwrap().clone()
    }

    async fn news(&self, count: usize) -> Vec<String> {
        until(|| self.told().len() >= count).await;
        self.told()
    }

    fn shown(&self) -> ThreadSummary {
        let thread = self.child.snapshot(None).thread;
        self.core.overlay_with_live(thread)
    }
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

fn words(text: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text { text: text.into() }]
}

/// Longer than news are gathered for one message.
const QUIET: Duration = Duration::from_millis(1400);

#[tokio::test]
async fn the_user_can_guide_a_child_that_only_its_parent_sets_to_work() {
    let family = Family::new(ThreadStatus::Running).await;
    let shown = family.shown();
    assert!(shown.parent_led && !shown.resumable && !shown.live);
    assert_eq!(shown.can_accept_direct_input, Some(false));
    assert_eq!(shown.status, ThreadStatus::Running);
    // Whatever the client's habit is, there is no later turn to queue it for.
    for mode in [
        None,
        Some(ThreadSendMode::Steer),
        Some(ThreadSendMode::Queue),
    ] {
        family
            .child
            .send(words("Also check the README."), mode, None)
            .await
            .unwrap();
    }
    let passed = family.owner.passed.lock().unwrap().clone();
    assert_eq!(passed.len(), 3);
    assert_eq!(
        passed[0],
        ("child".to_owned(), words("Also check the README."))
    );
    let page = family.child.snapshot(None);
    assert_eq!(page.items.len(), 3);
    assert_eq!(page.items[0].id, "amsg_1");
    assert!(page.queue.is_empty());
    // The same words from its history take the place of what was shown until then.
    let read = Transcript {
        items: vec![
            user("amsg_1", None, "Also check the README."),
            user("amsg_2", None, "Also check the README."),
            assistant("reply", None, "The README is fine."),
        ],
        ..Default::default()
    };
    let summary = page.thread.clone();
    family.child.refresh_history(summary.clone(), read.clone());
    let ids = |thread: &Thread| -> Vec<String> {
        let page = thread.snapshot(None);
        page.items.into_iter().map(|item| item.id).collect()
    };
    assert_eq!(ids(&family.child), ["amsg_1", "amsg_2", "amsg_3", "reply"]);
    // It ends without having read the last one. The user hears about that once.
    family.report("child", ThreadStatus::Idle).await;
    for _ in 0..2 {
        family.child.refresh_history(summary.clone(), read.clone());
    }
    let page = family.child.snapshot(None);
    assert_eq!(page.items.len(), 5);
    assert!(matches!(
        page.items[4].kind,
        ItemKind::Notice {
            level: NoticeLevel::Warning,
            ..
        }
    ));
    let error = family.child.send(words("Go on"), None, None).await;
    assert_eq!(error.unwrap_err().code, ErrorCode::NotResumable);
}

#[tokio::test]
async fn stopping_a_child_ends_the_wait_of_its_parent() {
    let family = Family::new(ThreadStatus::Running).await;
    // The user can click twice, and once more when it is over.
    family.child.interrupt().await.unwrap();
    family.child.interrupt().await.unwrap();
    family.report("child", ThreadStatus::Idle).await;
    family.child.interrupt().await.unwrap();
    assert_eq!(*family.owner.stopped.lock().unwrap(), ["child", "child"]);
    let news = family.news(1).await;
    assert_eq!(news[0].matches("review").count(), 1, "{news:?}");
    assert!(news[0].contains("stopped"), "{news:?}");
    // The end that Codex reports afterwards is no second piece of news.
    end_parent(&family);
    tokio::time::sleep(QUIET).await;
    assert_eq!(family.told().len(), 1);

    let idle = Family::new(ThreadStatus::Idle).await;
    idle.child.interrupt().await.unwrap();
    idle.report("child", ThreadStatus::Idle).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(idle.told(), [""; 0], "nobody waits for it");
}

#[tokio::test]
async fn another_device_stops_only_the_turn_that_it_saw() {
    let family = Family::new(ThreadStatus::Running).await;
    let actions = family.child.relay_actions().unwrap();
    let stop = |turn: String| arco_proto::rpc::RelayInterruptParams {
        thread_id: "codex:child".into(),
        incarnation: actions.incarnation.clone().unwrap(),
        turn_id: turn,
    };
    let first = actions.turn_id.clone().unwrap();
    family.report("child", ThreadStatus::Idle).await;
    assert_eq!(family.child.relay_actions().unwrap().turn_id, None);
    family.report("child", ThreadStatus::Running).await;
    let late = family.child.interrupt_relay(stop(first)).await;
    assert_eq!(late.unwrap_err().message, "Stale turn");
    let second = family.child.relay_actions().unwrap().turn_id.unwrap();
    family.child.interrupt_relay(stop(second)).await.unwrap();
    assert_eq!(*family.owner.stopped.lock().unwrap(), ["child"]);
}

#[tokio::test]
async fn a_new_child_turn_during_the_providers_check_is_not_stopped() {
    let family = Family::new(ThreadStatus::Running).await;
    let seen = family.seen_turn();
    let check = close(&family.owner.check_turn);
    let child = family.child.clone();
    let stop = tokio::spawn(async move { child.interrupt_relay(seen).await });
    until(|| family.owner.check_turn.lock().unwrap().is_none()).await;
    // The provider already knows the next turn. Its events have not reached the core.
    *family.owner.native_turn.lock().unwrap() = "next".into();
    check.notify_one();
    assert_eq!(stop.await.unwrap().unwrap_err().message, "Stale turn");
    assert!(family.owner.stopped.lock().unwrap().is_empty());
    family
        .child
        .interrupt_relay(family.seen_turn())
        .await
        .unwrap();
    assert_eq!(*family.owner.stopped.lock().unwrap(), ["child"]);
}

#[tokio::test]
async fn a_late_stop_spares_the_turn_of_the_same_number_after_a_reconnect() {
    let mut family = Family::new(ThreadStatus::Running).await;
    let before = family.seen_turn();
    family.reconnect();
    family.report("child", ThreadStatus::Running).await;
    let now = family.seen_turn();
    assert_eq!(before.turn_id, now.turn_id, "turns count from one again");
    assert_ne!(before.incarnation, now.incarnation);
    let late = family.child.interrupt_relay(before).await;
    assert_eq!(late.unwrap_err().message, "Stale turn");
    assert!(family.owner.stopped.lock().unwrap().is_empty());
    family.child.interrupt_relay(now).await.unwrap();
    assert_eq!(*family.owner.stopped.lock().unwrap(), ["child"]);
}

#[tokio::test]
async fn a_reconnect_while_the_child_is_read_ends_the_stop() {
    let mut family = Family::new(ThreadStatus::Running).await;
    let seen = family.seen_turn();
    let before = family.owner.clone();
    let read = close(&before.read_gate);
    let child = family.child.clone();
    let stop = tokio::spawn(async move { child.interrupt_relay(seen).await });
    until(|| before.read_gate.lock().unwrap().is_none()).await;
    family.reconnect();
    family.report("child", ThreadStatus::Running).await;
    read.notify_one();
    let late = stop.await.unwrap();
    assert_eq!(late.unwrap_err().message, "Stale turn");
    assert!(before.stopped.lock().unwrap().is_empty());
    assert!(family.owner.stopped.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_child_that_was_not_stopped_still_tells_its_parent_of_its_end() {
    let family = Family::new(ThreadStatus::Running).await;
    family.refuse_stops(true);
    assert!(family.child.interrupt().await.is_err());
    family.report("child", ThreadStatus::Idle).await;
    end_parent(&family);
    let news = family.news(1).await;
    assert!(news[0].contains("wait_agent"), "{news:?}");
    tokio::time::sleep(QUIET).await;
    assert_eq!(family.told().len(), 1);
}

#[tokio::test]
async fn an_end_during_a_refused_stop_reaches_the_parent() {
    let family = Family::new(ThreadStatus::Idle).await;
    family.refuse_stops(true);
    let answer = close(&family.owner.stop_gate);
    let child = family.child.clone();
    let stop = tokio::spawn(async move { child.interrupt().await });
    until(|| !family.owner.stopped.lock().unwrap().is_empty()).await;
    family.report("child", ThreadStatus::Idle).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(family.told(), [""; 0], "the answer says what the end means");
    answer.notify_one();
    assert!(stop.await.unwrap().is_err());
    let news = family.news(1).await;
    assert!(news[0].contains("wait_agent"), "{news:?}");
    tokio::time::sleep(QUIET).await;
    assert_eq!(family.told().len(), 1);
}

#[tokio::test]
async fn a_stop_after_a_refused_one_tells_the_parent_once() {
    let family = Family::new(ThreadStatus::Running).await;
    family.refuse_stops(true);
    assert!(family.child.interrupt().await.is_err());
    family.refuse_stops(false);
    family.child.interrupt().await.unwrap();
    family.report("child", ThreadStatus::Idle).await;
    end_parent(&family);
    let news = family.news(1).await;
    assert!(news[0].contains("stopped"), "{news:?}");
    tokio::time::sleep(QUIET).await;
    assert_eq!(family.told().len(), 1);
}

/// The agent answers two clicks in any order, and the child ends before both answers.
#[test]
fn two_stops_at_once_make_one_piece_of_news() {
    let report = |state: &mut Timeline, status| {
        let update = ChildThreadState {
            status: Some(status),
            ..Default::default()
        };
        state.observe_child("child".into(), update)
    };
    for answers in [[true, false], [false, true], [false, false]] {
        let mut state = Timeline::new(new_summary("codex", "parent", "Parent".into(), None));
        report(&mut state, ThreadStatus::Running);
        let asked = [state.ask_stop("child"), state.ask_stop("child")];
        let ended = report(&mut state, ThreadStatus::Idle).unwrap().ended;
        assert_eq!(ended, None);
        let stopped = asked
            .iter()
            .zip(answers)
            .filter(|(asked, taken)| state.answer_stop(asked, *taken))
            .count();
        let taken = answers.contains(&true);
        assert_eq!(stopped, usize::from(taken));
        assert_eq!(state.unread_children.len(), usize::from(!taken));
        // The next turn has nothing to do with them.
        report(&mut state, ThreadStatus::Running);
        let next = report(&mut state, ThreadStatus::Idle).unwrap().ended;
        assert_eq!(next, Some(ThreadStatus::Idle));
    }
}

#[tokio::test]
async fn an_end_that_a_stop_finds_out_reaches_the_parent() {
    let family = Family::new(ThreadStatus::Idle).await;
    // The child is done, but the event that says so is still on its way.
    *family.owner.status.lock().unwrap() = ThreadStatus::Idle;
    family.child.interrupt().await.unwrap();
    assert!(family.owner.stopped.lock().unwrap().is_empty());
    family.report("child", ThreadStatus::Idle).await;
    let news = family.news(1).await;
    assert!(news[0].contains("wait_agent"), "{news:?}");
    tokio::time::sleep(QUIET).await;
    assert_eq!(family.told().len(), 1);
}

fn end_parent(family: &Family) {
    let end = ItemDraft::turn_end("turn", StopReason::EndTurn, None, None, None);
    family.events.send(SessionEvent::Item(end)).unwrap();
    family
        .events
        .send(SessionEvent::Status(ThreadStatus::Idle))
        .unwrap();
}

#[tokio::test]
async fn a_parent_that_is_done_is_woken_when_its_child_ends() {
    let family = Family::new(ThreadStatus::Idle).await;
    family.report("child", ThreadStatus::Idle).await;
    let news = family.news(1).await;
    assert!(
        news[0].contains("review") && news[0].contains("wait_agent"),
        "{news:?}"
    );
    tokio::time::sleep(QUIET).await;
    assert_eq!(family.told().len(), 1);
}

#[tokio::test]
async fn a_parent_that_goes_on_after_its_child_ended_is_not_told_twice() {
    // Codex handed over the result before the next step of the parent.
    let family = Family::new(ThreadStatus::Running).await;
    family.report("child", ThreadStatus::Idle).await;
    let reply = assistant("next", Some("turn"), "The review is in.");
    family.events.send(SessionEvent::Item(reply)).unwrap();
    end_parent(&family);
    tokio::time::sleep(QUIET).await;
    assert_eq!(family.told(), [""; 0]);

    // This one was already writing its last words.
    let late = Family::new(ThreadStatus::Running).await;
    late.report("child", ThreadStatus::Idle).await;
    end_parent(&late);
    assert_eq!(late.news(1).await.len(), 1);
}

#[tokio::test]
async fn a_parent_that_the_user_stopped_is_left_alone() {
    let family = Family::new(ThreadStatus::Running).await;
    family.parent.interrupt().await.unwrap();
    end_parent(&family);
    family.report("child", ThreadStatus::Idle).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(family.told(), [""; 0]);
}

/// A client that was away asks for all that works. Such a child has no session of its own, and can go
/// on after the turn of its parent.
#[tokio::test]
async fn a_child_that_codex_runs_is_active_while_it_works() {
    let family = Family::new(ThreadStatus::Idle).await;
    let active = || {
        let threads = family.core.active_threads().unwrap().threads;
        let row = |thread: ThreadSummary| (thread.id, thread.status);
        threads.into_iter().map(row).collect::<Vec<_>>()
    };
    assert_eq!(active(), [("codex:child".into(), ThreadStatus::Running)]);
    family.report("child", ThreadStatus::Idle).await;
    assert_eq!(active(), []);
}

#[tokio::test]
async fn a_nested_child_is_followed_only_while_a_viewer_remains() {
    let family = Family::new(ThreadStatus::Running).await;
    let nested = Family::thread(&family.core, "nested", "codex:child");
    family
        .parent
        .state
        .lock()
        .unwrap()
        .observe_child(
            "nested".into(),
            ChildThreadState {
                status: Some(ThreadStatus::Running),
                ..Default::default()
            },
        )
        .unwrap();
    let operation = nested.operations.lock().await;
    nested.add_subscriber();
    family.core.follow_if_open("codex:nested");
    tokio::task::yield_now().await;
    nested.remove_subscriber();
    drop(operation);
    // Wait behind the follow that was queued while the viewer was present.
    drop(nested.operations.lock().await);
    assert!(family.owner.listeners.lock().unwrap().is_empty());
    assert_eq!(family.codex.reads.load(Ordering::Relaxed), 0);

    let watch = family.core.follow_child("codex:nested").await.unwrap();
    assert!(nested.state.lock().unwrap().following.is_some());
    assert_eq!(family.owner.listeners.lock().unwrap()[0].0, "nested");
    drop(watch);
    assert!(nested.state.lock().unwrap().following.is_none());
}

#[tokio::test]
async fn the_child_of_a_child_is_reached_through_the_conversation_at_the_top() {
    let family = Family::new(ThreadStatus::Running).await;
    let nested = Family::thread(&family.core, "nested", "codex:child");
    let summary = nested.snapshot(None).thread;
    assert!(family.core.child_activity(&summary).is_none());
    family
        .events
        .send(SessionEvent::ChildState {
            native_id: "nested".into(),
            state: ChildThreadState {
                status: Some(ThreadStatus::Running),
                input: Some(ChildInput::Relayed),
                ..Default::default()
            },
        })
        .unwrap();
    until(|| family.core.child_activity(&summary).is_some()).await;
    nested.send(words("Hurry"), None, None).await.unwrap();
    nested.interrupt().await.unwrap();
    assert_eq!(family.owner.passed.lock().unwrap()[0].0, "nested");
    assert_eq!(*family.owner.stopped.lock().unwrap(), ["nested"]);
}
