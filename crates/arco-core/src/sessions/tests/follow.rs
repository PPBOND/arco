//! The view of a child that Codex runs inside its parent's session. What the child has completed
//! is saved, and the session of its parent tells the rest.
use super::native_children::{Family, until};
use super::*;

const CHILD: &str = "codex:child";
/// One that no list knows yet.
const NEW: &str = "codex:new";

/// Somebody who has the child open, as a connected client does.
struct Viewer {
    thread: Arc<Thread>,
    opened: ThreadOpenResult,
}

impl Viewer {
    async fn open(family: &Family) -> Self {
        Self::open_id(family, CHILD).await
    }

    async fn open_id(family: &Family, id: &str) -> Self {
        let (opened, thread, _watch) = family
            .core
            .open_for_subscription(id, Some(60), false)
            .await
            .unwrap();
        Self::watch(family, opened, thread)
    }

    /// The server subscribes a client once it has what the client gets.
    fn watch(family: &Family, opened: ThreadOpenResult, thread: Arc<Thread>) -> Self {
        thread.add_subscriber();
        family.core.follow_if_open(&opened.thread.id);
        Self { thread, opened }
    }

    /// The rows of a fresh look, in their order.
    fn rows(&self) -> Vec<String> {
        rows(&self.thread.snapshot(None).items)
    }

    /// What a client was sent since it opened the child.
    fn news(&self) -> Vec<String> {
        let events = self.thread.events_after(self.opened.seq).unwrap();
        let told = events.iter().filter_map(|event| match event.as_ref() {
            ServerEvent::Thread { event, .. } => match event {
                ThreadEvent::ItemAdded { item } => Some(["new ", &row(item)].concat()),
                ThreadEvent::ItemUpdated { item } => Some(["now ", &row(item)].concat()),
                ThreadEvent::TextDelta { item_id, delta } => Some([item_id, " +", delta].concat()),
                _ => None,
            },
            _ => None,
        });
        told.collect()
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        self.thread.remove_subscriber();
    }
}

fn rows(items: &[Item]) -> Vec<String> {
    items.iter().map(row).collect()
}

fn row(item: &Item) -> String {
    let what = match &item.kind {
        ItemKind::UserMessage { .. } => "user".to_owned(),
        ItemKind::AgentMessage { text, streaming } => {
            [text.as_str(), if *streaming { "…" } else { "" }].concat()
        }
        ItemKind::ToolCall(call) => format!("{:?}", call.status),
        ItemKind::TurnEnd { .. } => "end".to_owned(),
        kind => format!("{kind:?}"),
    };
    format!("{}: {what}", item.id)
}

fn saying(id: &str, text: &str) -> ItemDraft {
    let mut item = assistant(id, Some("turn"), text);
    if let ItemKind::AgentMessage { streaming, .. } = &mut item.kind {
        *streaming = true;
    }
    item
}

fn command(id: &str, status: ToolStatus) -> ItemDraft {
    let call = ToolCall {
        call_id: id.into(),
        kind: ToolKind::Execute,
        name: None,
        title: "make".into(),
        status,
        input: None,
        output: None,
        content: Vec::new(),
        locations: Vec::new(),
        child_thread_ids: Vec::new(),
    };
    ItemDraft {
        id: id.into(),
        ts: None,
        turn_id: Some("turn".into()),
        kind: ItemKind::ToolCall(call),
    }
}

impl Family {
    /// The child does something that nobody has to ask for.
    fn tell(&self, event: SessionEvent) {
        let listeners = self.owner.listeners.lock().unwrap();
        listeners.last().unwrap().1.send(event).unwrap();
    }

    fn say(&self, item_id: &str, delta: &str) {
        self.tell(SessionEvent::TextDelta {
            item_id: item_id.into(),
            delta: delta.into(),
        });
    }

    fn listeners(&self) -> usize {
        let listeners = self.owner.listeners.lock().unwrap();
        listeners
            .iter()
            .filter(|(_, sink)| !sink.is_closed())
            .count()
    }
}

#[tokio::test]
async fn abandoning_a_child_open_releases_only_its_own_watch() {
    let family = Family::new(ThreadStatus::Running).await;
    let core = family.core.clone();
    let pending = tokio::spawn(async move {
        let _watch = core.follow_child(CHILD).await.unwrap();
        std::future::pending::<()>().await;
    });
    until(|| family.child.state.lock().unwrap().following.is_some()).await;
    pending.abort();
    assert!(pending.await.unwrap_err().is_cancelled());
    until(|| family.listeners() == 0).await;
    assert_eq!(family.child.subscriber_count(), 0);

    let viewer = Viewer::open(&family).await;
    let another = family.core.follow_child(CHILD).await.unwrap();
    drop(another);
    assert_eq!(viewer.thread.subscriber_count(), 1);
    assert_eq!(family.listeners(), 1);
    drop(viewer);
    until(|| family.listeners() == 0).await;
}

fn spawn(receiver: &str, prompt: &str) -> ItemDraft {
    let mut spawn = command("spawn", ToolStatus::Completed);
    let ItemKind::ToolCall(call) = &mut spawn.kind else {
        unreachable!()
    };
    call.kind = ToolKind::Agent;
    call.name = Some("spawnAgent".into());
    call.input = Some(prompt.into());
    call.child_thread_ids = vec![receiver.into()];
    spawn
}

#[tokio::test]
async fn a_native_child_opens_with_its_confirmed_spawn_before_live_tools() {
    let family = Family::new(ThreadStatus::Running).await;
    let prompt = "  Review the patch\nKeep the examples.  ";
    let parent = family.core.sessions.get("codex:parent").unwrap();
    parent.state.lock().unwrap().item(spawn(CHILD, prompt));
    *family.owner.under_way.lock().unwrap() = vec![command("make", ToolStatus::InProgress)];

    for _ in 0..2 {
        let viewer = Viewer::open(&family).await;
        assert_eq!(
            rows(&viewer.opened.items),
            ["codex-spawn:spawn: user", "make: InProgress"]
        );
        let first = &viewer.opened.items[0];
        assert_eq!(first.ordinal, 1);
        assert_eq!(
            first.kind,
            ItemKind::UserMessage {
                content: vec![ContentBlock::Text {
                    text: prompt.into()
                }],
                from: Some(MessageSource::Parent {
                    thread_id: "codex:parent".into()
                }),
            }
        );
    }
    assert!(family.child.snapshot(None).queue.is_empty());
}

#[tokio::test]
async fn a_display_link_cannot_supply_a_native_task() {
    let family = Family::new(ThreadStatus::Running).await;
    let parent = family.core.sessions.get("codex:parent").unwrap();
    {
        let mut state = parent.state.lock().unwrap();
        state.children.insert("spawn".into(), vec![CHILD.into()]);
        state.item(spawn("codex:elsewhere", "Another task"));
    }
    let viewer = Viewer::open(&family).await;
    assert!(viewer.opened.items.is_empty());
}

#[tokio::test]
async fn a_child_at_work_shows_what_it_did_and_then_each_step() {
    let family = Family::new(ThreadStatus::Running).await;
    let parent = family.core.sessions.get("codex:parent").unwrap();
    parent.state.lock().unwrap().item(spawn(CHILD, "Do it"));
    *family.codex.saved.lock().unwrap() = vec![
        user("task", Some("turn"), "Do it"),
        assistant("first", Some("turn"), "On it."),
    ];
    // Codex saves an item before it says so. The history can hold the end of what begins here.
    *family.owner.under_way.lock().unwrap() = vec![
        saying("first", "On"),
        command("make", ToolStatus::InProgress),
        saying("answer", "It "),
    ];
    let viewer = Viewer::open(&family).await;
    let begun = [
        "task: user",
        "first: On it.",
        "make: InProgress",
        "answer: It …",
    ];
    assert_eq!(rows(&viewer.opened.items), begun);

    family.say("first", " it.");
    family.say("answer", "works");
    family.tell(SessionEvent::Item(command("make", ToolStatus::Completed)));
    family.tell(SessionEvent::Item(assistant(
        "answer",
        Some("turn"),
        "It works.",
    )));
    until(|| viewer.news().len() >= 3).await;
    assert_eq!(
        viewer.news(),
        [
            "answer +works",
            "now make: Completed",
            "now answer: It works."
        ]
    );
    let done = [
        "task: user",
        "first: On it.",
        "make: Completed",
        "answer: It works.",
    ];
    assert_eq!(viewer.rows(), done);

    // The index reads the child again from time to time, late or in another form.
    let summary = viewer.thread.snapshot(None).thread;
    let mut other_form = command("make", ToolStatus::Completed);
    if let ItemKind::ToolCall(call) = &mut other_form.kind {
        call.title = "make all".into();
    }
    let again = Transcript {
        items: vec![user("task", Some("turn"), "Do it"), other_form],
        ..Default::default()
    };
    viewer.thread.refresh_history(summary, again);
    assert_eq!(viewer.rows(), done);
    assert_eq!(viewer.news().len(), 3, "nothing changes on the screen");
    assert_eq!(family.codex.reads.load(Ordering::Relaxed), 1);
    assert!(!family.core.shows_history(CHILD), "it needs none of it");
}

#[tokio::test]
async fn a_child_is_followed_while_it_works_and_somebody_looks() {
    let family = Family::new(ThreadStatus::Running).await;
    assert_eq!(family.listeners(), 0);
    let viewer = Viewer::open(&family).await;
    let second = Viewer::open(&family).await;
    assert_eq!(family.listeners(), 1, "all who look share one");
    drop(second);
    assert_eq!(family.listeners(), 1);
    drop(viewer);
    until(|| family.listeners() == 0).await;

    // One that rests has nothing to tell until its parent sets it to work again.
    family.report("child", ThreadStatus::Idle).await;
    let viewer = Viewer::open(&family).await;
    assert_eq!(family.listeners(), 0);
    let ended = assistant("ended", Some("turn"), "Done.");
    family.codex.saved.lock().unwrap().push(ended);
    *family.owner.under_way.lock().unwrap() = vec![saying("more", "Going ")];
    family.report("child", ThreadStatus::Running).await;
    until(|| viewer.rows().len() == 2).await;
    assert_eq!(viewer.rows(), ["ended: Done.", "more: Going …"]);
    family.say("more", "on");
    until(|| viewer.rows()[1] == "more: Going on…").await;
}

fn asking(resolution: Option<RequestResolution>) -> ItemDraft {
    ItemDraft {
        id: "question".into(),
        ts: None,
        turn_id: Some("turn".into()),
        kind: ItemKind::Request(InteractionRequest {
            request_id: "may-i".into(),
            call_id: None,
            title: "Approve command execution".into(),
            detail: None,
            body: RequestBody::Permission {
                options: Vec::new(),
            },
            resolution,
        }),
    }
}

#[tokio::test]
async fn a_child_that_begins_while_it_is_opened_is_followed_too() {
    let family = Family::new(ThreadStatus::Running).await;
    family.report("child", ThreadStatus::Idle).await;
    let (opened, thread) = family.core.open(CHILD, Some(60)).await.unwrap();
    // It begins before anybody counts as looking at it, and nothing about it changes after that.
    *family.owner.under_way.lock().unwrap() = vec![saying("answer", "Here ")];
    family.report("child", ThreadStatus::Running).await;
    assert_eq!(family.listeners(), 0);
    let viewer = Viewer::watch(&family, opened, thread);
    until(|| viewer.rows() == ["answer: Here …"]).await;
    family.say("answer", "it is");
    until(|| viewer.rows() == ["answer: Here it is…"]).await;
}

#[tokio::test]
async fn a_child_that_was_opened_before_codex_named_it_is_followed() {
    let family = Family::new(ThreadStatus::Running).await;
    // Its file is there before its parent reports it, so its conversation can be opened.
    let viewer = Viewer::open_id(&family, NEW).await;
    assert!(
        viewer.opened.thread.parent.is_none(),
        "nobody has said whose it is"
    );
    *family.owner.under_way.lock().unwrap() = vec![saying("answer", "Here ")];
    let begins = SessionEvent::ChildState {
        native_id: "new".into(),
        state: arco_agent_api::ChildThreadState {
            status: Some(ThreadStatus::Running),
            ..Default::default()
        },
    };
    family.events.send(begins).unwrap();
    until(|| viewer.rows() == ["answer: Here …"]).await;
    family.say("answer", "it is");
    until(|| viewer.rows() == ["answer: Here it is…"]).await;
    let shown = viewer.thread.snapshot(None).thread;
    assert_eq!(shown.parent.unwrap().thread_id, "codex:parent");
}

#[tokio::test]
async fn a_view_that_missed_the_work_goes_live_with_the_next_index_pass() {
    let family = Family::new(ThreadStatus::Running).await;
    family.owner.silent.store(true, Ordering::Relaxed);
    let viewer = Viewer::open(&family).await;
    let read = |text: &str| Transcript {
        items: vec![assistant("first", Some("turn"), text)],
        ..Default::default()
    };
    let summary = viewer.thread.snapshot(None).thread;
    viewer.thread.show_indexed(summary.clone(), read("Read."));
    assert_eq!(viewer.rows(), ["first: Read."], "until then the files tell");
    assert!(family.core.shows_history(CHILD));

    family.owner.silent.store(false, Ordering::Relaxed);
    *family.codex.saved.lock().unwrap() = read("Read.").items;
    *family.owner.under_way.lock().unwrap() = vec![saying("answer", "Here ")];
    viewer.thread.show_indexed(summary, read("Read."));
    until(|| viewer.rows() == ["first: Read.", "answer: Here …"]).await;
    until(|| !family.core.shows_history(CHILD)).await;
}

#[tokio::test]
async fn the_user_answers_what_a_child_asks() {
    let family = Family::new(ThreadStatus::Running).await;
    *family.owner.under_way.lock().unwrap() = vec![asking(None)];
    let viewer = Viewer::open(&family).await;
    let asked = |viewer: &Viewer| viewer.thread.snapshot(None).pending_requests.len();
    assert_eq!(viewer.opened.pending_requests.len(), 1);
    // A paired device names the session and the question that it saw.
    let actions = viewer.thread.relay_actions().unwrap();
    let action = actions.pending_actions[0].action_id.clone();
    let incarnation = actions.incarnation.unwrap();
    let answer = RequestResolution::Selected {
        option_id: "accept".into(),
    };
    let respond = |guard: Option<(&str, &str)>| {
        let params = ThreadRespondParams {
            thread_id: CHILD.into(),
            request_id: "may-i".into(),
            resolution: answer.clone(),
        };
        let guard = guard.map(|(session, action)| (session.to_owned(), action.to_owned()));
        let thread = viewer.thread.clone();
        async move { thread.respond_guarded(params, guard, "device").await }
    };
    let stale = respond(Some((&incarnation, "another question"))).await;
    assert_eq!(stale.unwrap_err().code, ErrorCode::BadRequest);
    respond(Some((&incarnation, &action))).await.unwrap();
    let told = ("child".to_owned(), "may-i".to_owned(), answer.clone());
    assert_eq!(*family.owner.answered.lock().unwrap(), [told]);
    family.tell(SessionEvent::Item(asking(Some(answer.clone()))));
    until(|| asked(&viewer) == 0).await;
    assert_eq!(
        respond(None).await.unwrap_err().code,
        ErrorCode::NotFound,
        "it is answered"
    );

    // What nobody answered does not hold on to a view that nobody looks at. It comes again.
    family.tell(SessionEvent::Item(asking(None)));
    until(|| asked(&viewer) == 1).await;
    let thread = viewer.thread.clone();
    drop(viewer);
    assert!(!thread.state.lock().unwrap().active());
    let viewer = Viewer::open(&family).await;
    assert_eq!(asked(&viewer), 1);
}

#[tokio::test]
async fn a_child_whose_parent_goes_away_keeps_what_it_showed() {
    let family = Family::new(ThreadStatus::Running).await;
    *family.owner.under_way.lock().unwrap() = vec![saying("answer", "Half a ")];
    let viewer = Viewer::open(&family).await;
    family.say("answer", "sentence");
    until(|| viewer.rows() == ["answer: Half a sentence…"]).await;
    family.owner.listeners.lock().unwrap().clear();
    until(|| family.core.shows_history(CHILD)).await;
    assert_eq!(viewer.rows(), ["answer: Half a sentence…"]);
    // From here on its files tell the rest, as for any conversation without a session.
    let saved = assistant("answer", Some("turn"), "Half a sentence, and its end.");
    let summary = viewer.thread.snapshot(None).thread;
    let transcript = Transcript {
        items: vec![saved],
        ..Default::default()
    };
    viewer.thread.refresh_history(summary, transcript);
    assert_eq!(viewer.rows(), ["answer: Half a sentence, and its end."]);
}

#[tokio::test]
async fn a_child_is_listed_as_soon_as_it_works() {
    let family = Family::new(ThreadStatus::Running).await;
    let mut published = family.core.events.subscribe();
    let begins = SessionEvent::ChildState {
        native_id: "new".into(),
        state: arco_agent_api::ChildThreadState {
            status: Some(ThreadStatus::Running),
            ..Default::default()
        },
    };
    family.events.send(begins).unwrap();
    let listed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let ServerEvent::ThreadsUpserted { threads } =
                published.recv().await.unwrap().as_ref()
                && let Some(child) = threads.iter().find(|thread| thread.id == "codex:new")
            {
                return child.clone();
            }
        }
    });
    let listed = listed.await.unwrap();
    assert_eq!(listed.title, "Ada · client io");
    assert_eq!(listed.parent.unwrap().thread_id, "codex:parent");
    assert!(family.core.store.get("codex:new").unwrap().is_some());
}
