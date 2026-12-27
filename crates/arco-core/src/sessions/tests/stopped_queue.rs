//! What the user queued before a stop. It stays and nothing of it goes out by itself. It follows
//! what they write next, or they send one of the messages as it is.
use super::child_tools::{Setup, until, words};
use super::*;

/// A conversation in its first turn.
struct Chat {
    setup: Setup,
    thread: Arc<Thread>,
}

impl Chat {
    async fn new() -> Self {
        Self::with("claude").await
    }

    async fn with(agent: &'static str) -> Self {
        let setup = Setup::with(&[agent]);
        let params = ThreadStartParams {
            agent_id: agent.into(),
            parent_id: None,
            cwd: setup.project.path().to_string_lossy().into_owned(),
            content: words("Plan the release"),
            options: BTreeMap::new(),
            client_message_id: None,
            recover_only: None,
        };
        let id = setup.core.start(params).await.unwrap().0.id;
        let thread = setup.core.sessions.get(&id).unwrap();
        Self { setup, thread }
    }

    /// Stops the conversation after the user has queued these messages.
    async fn stopped(self, queued: &[&str]) -> Self {
        for text in queued {
            self.queue(text).await;
        }
        self.thread.interrupt().await.unwrap();
        until(|| !self.thread.state.lock().unwrap().active()).await;
        self
    }

    async fn queue(&self, text: &str) {
        let queue = Some(ThreadSendMode::Queue);
        self.thread.send(words(text), queue, None).await.unwrap();
    }

    fn queued(&self) -> Vec<(String, String)> {
        let state = self.thread.state.lock().unwrap();
        let entries = state.queue.iter();
        entries
            .map(|entry| (entry.id.clone(), text(&entry.content)))
            .collect()
    }

    fn waits(&self) -> Vec<String> {
        self.queued().into_iter().map(|(_, text)| text).collect()
    }

    fn id_of(&self, text: &str) -> String {
        let queued = self.queued().into_iter();
        let mut found = queued.filter(|(_, own)| own == text);
        found.next().unwrap().0
    }

    /// What the agent got after the first message.
    fn got(&self) -> Vec<String> {
        let sent = self.setup.world.sent.lock().unwrap();
        sent.iter().map(|(_, text)| text.clone()).collect()
    }

    /// Ends the running turn.
    fn end(&self) {
        let turn = format!("turn-{}", self.thread.state.lock().unwrap().items.len());
        let end = ItemDraft::turn_end(&turn, StopReason::EndTurn, None, None, None);
        self.setup.emit("s1", SessionEvent::Item(end));
        let idle = SessionEvent::Status(ThreadStatus::Idle);
        self.setup.emit("s1", idle);
    }

    /// Ends one turn after the other, and expects these messages to begin the next ones.
    async fn goes_on_with(&self, next: &[&str]) {
        let mut all = self.got();
        for text in next {
            self.end();
            all.push((*text).into());
            until(|| self.got().len() == all.len()).await;
            assert_eq!(self.got(), all);
        }
        assert!(self.queued().is_empty());
    }

    /// Gives a message that must not go out the time to do so.
    async fn settle(&self) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    fn notices(&self) -> usize {
        let items = self.thread.snapshot(None).items.into_iter();
        let notices = items.filter(|item| matches!(item.kind, ItemKind::Notice { .. }));
        notices.count()
    }

    fn rests(&self) -> bool {
        self.thread.state.lock().unwrap().queue_rests
    }

    /// The agent works in a turn that takes input, or in one that does not.
    fn takes_input(&self, takes: bool) {
        let mut turns = self.setup.world.turns.lock().unwrap();
        turns.clear();
        if takes {
            turns.insert("s1".into(), "turn-1".into());
        }
    }

    /// The items that show a message of the user.
    fn users(&self) -> Vec<String> {
        let state = self.thread.state.lock().unwrap();
        let users = |item: &&Item| matches!(item.kind, ItemKind::UserMessage { .. });
        let users = state.items.iter().filter(users);
        users.map(|item| item.id.clone()).collect()
    }

    /// Says something during the running turn. Returns the item that shows it.
    async fn guide(&self, content: Vec<ContentBlock>) -> String {
        let before = self.users().len();
        let steer = Some(ThreadSendMode::Steer);
        self.thread.send(content, steer, None).await.unwrap();
        until(|| self.users().len() == before + 1).await;
        self.users().pop().unwrap()
    }

    /// The agent had accepted these messages and says that it never read them.
    fn unread(&self, items: &[&String]) {
        for item in items {
            let item_id = (*item).clone();
            self.setup.emit("s1", SessionEvent::Unread { item_id });
        }
    }

    /// What the timeline says in the place of an item, if that is a notice.
    fn notice(&self, id: &str) -> Option<String> {
        let state = self.thread.state.lock().unwrap();
        match &state.items[state.by_id[id]].kind {
            ItemKind::Notice { text, .. } => Some(text.clone()),
            _ => None,
        }
    }
}

fn text(content: &[ContentBlock]) -> String {
    match content {
        [ContentBlock::Text { text }] => text.clone(),
        _ => panic!("{content:?}"),
    }
}

#[tokio::test]
async fn the_next_message_goes_before_what_was_queued() {
    let queued = ["Run the tests", "Then commit"];
    let chat = Chat::new().await.stopped(&queued).await;
    // A sign of life of the agent is no reason to go on.
    let idle = SessionEvent::Status(ThreadStatus::Idle);
    chat.setup.emit("s1", idle);
    chat.settle().await;
    assert_eq!(chat.waits(), queued);
    assert_eq!(chat.got(), [""; 0]);
    assert_eq!(chat.notices(), 1);

    chat.queue("Do it another way").await;
    assert_eq!(chat.got(), ["Do it another way"]);
    assert_eq!(chat.waits(), queued, "they wait for the end of that turn");
    chat.goes_on_with(&queued).await;
}

/// An agent can take a while to stop, and the user may be faster than that.
#[tokio::test]
async fn a_message_goes_first_while_the_agent_still_stops() {
    let chat = Chat::new().await;
    *chat.setup.world.slow_to_stop.lock().unwrap() = true;
    chat.queue("Run the tests").await;
    for _ in 0..2 {
        chat.thread.interrupt().await.unwrap();
    }
    assert!(chat.thread.state.lock().unwrap().active());
    assert_eq!(chat.notices(), 1);
    chat.queue("Do it another way").await;
    // From here on the user has gone on, and this is one more message for later.
    chat.queue("Then commit").await;
    let order = ["Do it another way", "Run the tests", "Then commit"];
    assert_eq!(chat.waits(), order);
    assert_eq!(chat.got(), [""; 0]);
    chat.goes_on_with(&order).await;
}

/// The agent never showed the turn of this message, or it was over before Arco looked.
#[tokio::test]
async fn what_waits_goes_out_after_a_turn_that_is_over_at_once() {
    let chat = Chat::new().await.stopped(&["Run the tests"]).await;
    let before = chat.thread.before_words();
    chat.thread.user_wrote(&before);
    until(|| chat.got() == ["Run the tests"]).await;
}

#[tokio::test]
async fn a_message_that_does_not_arrive_changes_nothing() {
    let chat = Chat::new().await.stopped(&["Run the tests"]).await;
    let refusals = &chat.setup.world.refusals;
    refusals.lock().unwrap().push_back(ErrorCode::BadRequest);
    let content = words("Do it another way");
    chat.thread.send(content, None, None).await.unwrap_err();
    chat.settle().await;
    assert_eq!(chat.waits(), ["Run the tests"]);
    assert_eq!(chat.got(), [""; 0]);
    chat.queue("Do it this way").await;
    assert_eq!(chat.got(), ["Do it this way"]);
    chat.goes_on_with(&["Run the tests"]).await;
}

/// A client asks again about a message whose receipt it lost. The user has not written since.
#[tokio::test]
async fn a_message_that_comes_twice_does_not_go_on() {
    let chat = Chat::new().await;
    let send = || {
        let queue = Some(ThreadSendMode::Queue);
        let attempt = Some(("phone".to_owned(), "message".to_owned()));
        chat.thread.send(words("Run the tests"), queue, attempt)
    };
    assert!(send().await.unwrap());
    chat.thread.interrupt().await.unwrap();
    until(|| !chat.thread.state.lock().unwrap().active()).await;
    assert!(!send().await.unwrap());
    chat.settle().await;
    assert!(chat.rests());
    assert_eq!(chat.waits(), ["Run the tests"]);
    assert_eq!(chat.got(), [""; 0]);
}

#[tokio::test]
async fn one_of_the_messages_can_go_as_it_is() {
    let queued = ["Run the tests", "Then commit", "Then push"];
    let chat = Chat::new().await.stopped(&queued).await;
    let gone = chat.id_of("Then push");
    assert!(chat.thread.cancel_queued(&gone).await.unwrap());
    assert!(!chat.thread.steer_queued(&gone).await.unwrap());
    chat.settle().await;
    assert!(
        chat.rests(),
        "nothing was sent, so the user has not gone on"
    );
    assert_eq!(chat.got(), [""; 0]);

    let refusals = &chat.setup.world.refusals;
    refusals.lock().unwrap().push_back(ErrorCode::BadRequest);
    let commit = chat.id_of("Then commit");
    chat.thread.steer_queued(&commit).await.unwrap_err();
    chat.settle().await;
    assert_eq!(chat.waits(), ["Then commit", "Run the tests"]);
    assert_eq!(chat.got(), [""; 0]);

    assert!(chat.thread.steer_queued(&commit).await.unwrap());
    assert_eq!(chat.got(), ["Then commit"]);
    chat.goes_on_with(&["Run the tests"]).await;
}

/// The page about usage has a button for this, whether or not a budget held the queue.
#[tokio::test]
async fn the_queue_can_go_on_as_it_is() {
    let queued = ["Run the tests", "Then commit"];
    let chat = Chat::new().await.stopped(&queued).await;
    chat.thread.resume_stopped().await.unwrap();
    assert_eq!(chat.got(), ["Run the tests"]);
    chat.queue("Then push").await;
    chat.goes_on_with(&["Then commit", "Then push"]).await;
}

/// Some agents go on by themselves, for example when a command in the background is done.
#[tokio::test]
async fn one_of_the_messages_can_join_a_turn_that_the_agent_began() {
    for (stops, slow) in [(false, false), (true, false), (true, true)] {
        let queued = ["Run the tests", "Then commit"];
        let chat = Chat::new().await.stopped(&queued).await;
        *chat.setup.world.slow_to_confirm.lock().unwrap() = slow;
        let runs = SessionEvent::Status(ThreadStatus::Running);
        chat.setup.emit("s1", runs);
        until(|| chat.thread.state.lock().unwrap().active()).await;
        let commit = chat.id_of("Then commit");
        if stops {
            chat.thread
                .stop_and_send_queued(&commit, None)
                .await
                .unwrap();
            until(|| !chat.got().is_empty()).await;
        } else {
            assert!(chat.thread.steer_queued(&commit).await.unwrap());
        }
        assert_eq!(chat.got(), ["Then commit"]);
        chat.goes_on_with(&["Run the tests"]).await;
    }
}

/// What rests is nothing that the agent has to do. So its program can end, and the user can change
/// what was said before. Only quitting would lose the messages.
#[tokio::test]
async fn what_waits_outlives_the_session_and_holds_nothing_up() {
    let chat = Chat::new().await;
    chat.queue("Run the tests").await;
    let sessions = &chat.setup.core.sessions;
    assert!(sessions.agent_busy("claude"));
    let editable = || chat.thread.state.lock().unwrap().editable_history();
    assert!(editable().is_err());
    let chat = chat.stopped(&[]).await;
    let sessions = &chat.setup.core.sessions;
    assert!(!sessions.agent_busy("claude"));
    assert!(sessions.has_active_work());
    let editable = chat.thread.state.lock().unwrap().editable_history();
    assert!(editable.is_ok());

    let idle = Some(Duration::ZERO);
    chat.thread.release(false, idle).await.unwrap();
    assert!(chat.thread.session().is_none());
    assert_eq!(*chat.setup.world.closed.lock().unwrap(), ["s1"]);
    assert!(matches!(
        &sessions.exit_work()[..],
        [ExitWork::Queued(_, 1)]
    ));
    assert!(chat.thread.state.lock().unwrap().holds_unsaved());

    chat.queue("Do it another way").await;
    assert_eq!(chat.got(), ["Do it another way"]);
    chat.goes_on_with(&["Run the tests"]).await;
}

#[tokio::test]
async fn nothing_waits_that_the_user_has_taken_back() {
    let chat = Chat::new().await.stopped(&["Run the tests"]).await;
    let only = chat.id_of("Run the tests");
    assert!(chat.thread.cancel_queued(&only).await.unwrap());
    assert!(!chat.rests());
    assert!(!chat.setup.core.sessions.has_active_work());
}

#[tokio::test]
async fn nothing_waits_in_a_conversation_that_the_user_has_deleted() {
    let chat = Chat::new().await.stopped(&["Run the tests"]).await;
    chat.thread.flush_index(true).unwrap();
    let thread_id = chat.thread.state.lock().unwrap().summary.id.clone();
    let delete = ThreadSetDeletedParams {
        thread_id,
        deleted: true,
        purge: None,
        force: None,
    };
    chat.setup.core.set_thread_deleted(delete).unwrap();
    assert!(chat.queued().is_empty());
    assert!(chat.setup.core.sessions.exit_work().is_empty());
}

/// Codex can ask something without waiting for it. The answer then begins a turn.
#[cfg(feature = "codex")]
#[tokio::test]
async fn the_answer_to_a_question_goes_before_what_was_queued() {
    let chat = Chat::with("codex").await;
    let question = serde_json::json!({"requestId": "codex:async:call", "callId": "call",
        "title": "Question", "detail": null, "resolution": null,
        "body": {"type": "questions", "questions": [{"id": "0", "header": null,
            "text": "Which build?", "choices": [], "allowFreeText": true,
            "multiSelect": false}]}});
    let asks = ItemDraft {
        id: "call".into(),
        ts: None,
        turn_id: Some("earlier".into()),
        kind: ItemKind::Request(serde_json::from_value(question).unwrap()),
    };
    chat.setup.emit("s1", SessionEvent::Item(asks));
    let chat = chat.stopped(&["Run the tests"]).await;
    let answers = [("0".to_owned(), vec!["Restart".to_owned()])].into();
    let params = ThreadRespondParams {
        thread_id: chat.thread.state.lock().unwrap().summary.id.clone(),
        request_id: "codex:async:call".into(),
        resolution: RequestResolution::Answered { answers },
    };
    let answered = chat.thread.respond_guarded(params, None, "local").await;
    answered.unwrap();
    assert_eq!(chat.got().len(), 1);
    assert!(chat.got()[0].contains("Restart"), "{:?}", chat.got());
    chat.goes_on_with(&["Run the tests"]).await;
}

/// An agent can accept what the user says during a turn and forget it when they stop that turn.
#[tokio::test]
async fn what_the_agent_never_read_waits_with_the_queue() {
    for agent in ["claude", "codex"] {
        let chat = Chat::with(agent).await;
        chat.takes_input(true);
        chat.queue("Use the old parser").await;
        chat.queue("Then commit").await;
        let task = chat.users();
        let first = chat.id_of("Use the old parser");
        assert!(chat.thread.steer_queued(&first).await.unwrap());
        until(|| chat.users().len() == task.len() + 1).await;
        let first = chat.users().pop().unwrap();
        let second = chat.guide(words("Leave the API as it is")).await;
        chat.thread.interrupt().await.unwrap();
        until(|| !chat.thread.state.lock().unwrap().active()).await;
        chat.takes_input(false);
        chat.unread(&[&second, &first]);
        let order = [
            "Use the old parser",
            "Leave the API as it is",
            "Then commit",
        ];
        until(|| chat.waits().len() == order.len()).await;
        assert_eq!(chat.waits(), order, "{agent}");
        // The timeline says so in their place, and nothing goes out before the user goes on.
        assert_eq!(chat.users(), task);
        for (item, text) in [(&first, order[0]), (&second, order[1])] {
            let notice = chat.notice(item).unwrap();
            assert!(notice.contains(text), "{notice}");
        }
        chat.settle().await;
        assert!(chat.rests() && chat.waits() == order);

        // The session ends, and the history of the agent knows nothing of them.
        chat.thread
            .release(false, Some(Duration::ZERO))
            .await
            .unwrap();
        chat.queue("Do it another way").await;
        until(|| {
            chat.got()
                .last()
                .is_some_and(|last| last == "Do it another way")
        })
        .await;
        assert_eq!(chat.waits(), order);
        assert!(!chat.users().contains(&first) && !chat.users().contains(&second));
        chat.goes_on_with(&order).await;
    }
}

#[tokio::test]
async fn what_was_not_read_comes_after_what_the_user_wrote_since_the_stop() {
    let chat = Chat::new().await;
    *chat.setup.world.slow_to_stop.lock().unwrap() = true;
    chat.queue("Then commit").await;
    let item = chat.guide(words("Leave the API as it is")).await;
    chat.thread.interrupt().await.unwrap();
    chat.queue("Do it another way").await;
    chat.queue("And write a summary").await;
    chat.unread(&[&item]);
    until(|| chat.waits().len() == 4).await;
    let order = [
        "Do it another way",
        "Leave the API as it is",
        "Then commit",
        "And write a summary",
    ];
    assert_eq!(chat.waits(), order);
    assert!(!chat.rests(), "the user has gone on");
    chat.goes_on_with(&order).await;
}

#[tokio::test]
async fn what_was_not_read_keeps_its_files_and_pictures() {
    for agent in ["claude", "codex"] {
        let chat = Chat::with(agent).await;
        chat.takes_input(true);
        let text = |text: &str| ContentBlock::Text { text: text.into() };
        let file = |path: &str| ContentBlock::File {
            path: path.into(),
            name: None,
        };
        let picture = ContentBlock::Image {
            mime_type: "image/png".into(),
            data: Some("aGk=".into()),
            uri: None,
        };
        // The agent has read the first one, which says the same.
        let read = vec![file("old.rs"), text("Look at this")];
        let unread = vec![file("new.rs"), text("Look at this"), picture];
        chat.guide(read).await;
        let item = chat.guide(unread.clone()).await;
        chat.thread.interrupt().await.unwrap();
        chat.unread(&[&item]);
        let queue = || chat.thread.state.lock().unwrap().queue.clone();
        until(|| !queue().is_empty()).await;
        assert_eq!(*queue()[0].content, unread, "{agent}");
    }
}

#[tokio::test]
async fn unread_identical_messages_keep_their_own_files_in_submission_order() {
    let chat = Chat::with("codex").await;
    chat.takes_input(true);
    let before = chat.users().len();
    let with_file = |i| {
        let mut content = words("Review this");
        content.push(file(&format!("{i}.rs")));
        content
    };
    let mut messages: Vec<_> = (0..16).map(with_file).collect();
    for message in &messages {
        chat.guide(message.clone()).await;
    }
    // A plain message only shows while the agent is accepting the seventeenth file.
    let plain = words("Review this");
    let last = with_file(16);
    let receipts = Arc::new(tokio::sync::Semaphore::new(0));
    *chat.setup.world.receipts.lock().unwrap() = Some(receipts.clone());
    let send = chat
        .thread
        .send(last.clone(), Some(ThreadSendMode::Steer), None);
    let echo = async {
        until(|| Arc::strong_count(&receipts) == 3).await;
        chat.setup.emit(
            "s1",
            SessionEvent::Item(ItemDraft {
                id: "plain".into(),
                ts: None,
                turn_id: Some("turn-1".into()),
                kind: ItemKind::user(plain.clone()),
            }),
        );
        until(|| chat.users().len() == before + 17).await;
        receipts.add_permits(1);
    };
    let (result, ()) = tokio::join!(send, echo);
    result.unwrap();
    messages.extend([plain, last]);
    until(|| chat.users().len() == before + messages.len()).await;
    let ids = chat.users();
    chat.thread.interrupt().await.unwrap();
    chat.unread(&ids[before..].iter().rev().collect::<Vec<_>>());
    until(|| chat.thread.state.lock().unwrap().queue.len() == messages.len()).await;
    let queued = chat.thread.snapshot(None).queue;
    for (entry, expected) in queued.iter().zip(messages) {
        assert_eq!(*entry.content, expected);
    }
}

/// Pi can refuse a message late. Nobody has stopped this turn, so the queue goes on as after any
/// other.
#[tokio::test]
async fn what_a_failed_turn_did_not_read_goes_out_next() {
    let chat = Chat::with("pi").await;
    chat.takes_input(true);
    let item = chat.guide(words("Leave the API as it is")).await;
    let end = ItemDraft::turn_end("turn-1", StopReason::Error, None, None, None);
    chat.takes_input(false);
    chat.setup.emit("s1", SessionEvent::Item(end));
    chat.unread(&[&item]);
    chat.setup
        .emit("s1", SessionEvent::Status(ThreadStatus::Error));
    // The first time it joined the turn that failed.
    until(|| chat.got() == ["Leave the API as it is"; 2]).await;
    assert!(chat.waits().is_empty() && !chat.rests());
}

/// Every message of a conversation with a budget has a receipt, so this one is not sent again.
#[tokio::test]
async fn what_was_not_read_stays_visible_in_a_conversation_with_a_budget() {
    let chat = Chat::new().await;
    let item = chat.guide(words("Leave the API as it is")).await;
    chat.thread.state.lock().unwrap().managed = true;
    let before = chat.notices();
    chat.unread(&[&item]);
    until(|| chat.notices() == before + 1).await;
    assert!(chat.waits().is_empty() && chat.users().contains(&item));
}

/// The window shows a running turn for a moment longer, so what the user writes is meant for that.
#[tokio::test]
async fn a_message_for_a_turn_that_was_stopped_is_the_next_message() {
    for agent in ["claude", "codex"] {
        let steer = Some(ThreadSendMode::Steer);
        let chat = Chat::with(agent).await;
        chat.takes_input(true);
        chat.queue("Then commit").await;
        // The stop returns after the turn is over.
        *chat.setup.world.slow_to_confirm.lock().unwrap() = true;
        let thread = chat.thread.clone();
        let stop = tokio::spawn(async move { thread.interrupt().await });
        until(|| !chat.setup.world.stopped.lock().unwrap().is_empty()).await;
        chat.takes_input(false);
        let sent = chat.thread.send(words("Do it another way"), steer, None);
        sent.await.unwrap();
        stop.await.unwrap().unwrap();
        until(|| chat.got() == ["Do it another way"]).await;
        assert_eq!(chat.waits(), ["Then commit"], "{agent}");
        chat.goes_on_with(&["Then commit"]).await;
    }
}

/// Codex takes nothing more into a turn that it stops. The message waits for the end of that.
#[tokio::test]
async fn a_message_waits_until_the_agent_has_stopped() {
    let steer = || Some(ThreadSendMode::Steer);
    let chat = Chat::with("codex").await;
    chat.takes_input(true);
    *chat.setup.world.slow_to_stop.lock().unwrap() = true;
    chat.queue("Then commit").await;
    chat.thread.interrupt().await.unwrap();
    chat.takes_input(false);
    let sent = chat.thread.send(words("Do it another way"), steer(), None);
    sent.await.unwrap();
    let order = ["Do it another way", "Then commit"];
    assert_eq!(chat.waits(), order);
    assert!(chat.got().is_empty() && chat.setup.world.steered.lock().unwrap().is_empty());
    chat.goes_on_with(&order).await;
    // A turn that runs and takes no input, as while the user decides about something, is another
    // matter: the message stays with the user.
    let refused = chat.thread.send(words("Quick"), steer(), None).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::Busy);
}

#[tokio::test]
async fn a_message_for_a_turn_that_has_just_ended_begins_the_next_one() {
    for agent in ["claude", "codex"] {
        let chat = Chat::with(agent).await;
        chat.end();
        until(|| !chat.thread.state.lock().unwrap().active()).await;
        let steer = Some(ThreadSendMode::Steer);
        let sent = chat.thread.send(words("And the tests?"), steer, None);
        sent.await.unwrap();
        assert_eq!(chat.got(), ["And the tests?"], "{agent}");
    }
}

fn file(path: &str) -> ContentBlock {
    ContentBlock::File {
        path: path.into(),
        name: None,
    }
}

fn picture(data: &str) -> ContentBlock {
    ContentBlock::Image {
        mime_type: "image/png".into(),
        data: Some(data.into()),
        uri: None,
    }
}

/// Codex can refuse a message, or not say whether it has it. The next one may say the same about
/// another file or picture, and the agent does not read that before the user stops the turn.
#[tokio::test]
async fn what_was_refused_does_not_come_back_with_another_message() {
    let said = |path: &str, data: &str| {
        let mut content = words("Look at this");
        content.insert(0, file(path));
        content.push(picture(data));
        content
    };
    for code in [ErrorCode::Busy, ErrorCode::DeliveryUnknown] {
        for wanted in [said("old.rs", "bmV3"), said("new.rs", "b2xk")] {
            let chat = Chat::with("codex").await;
            chat.takes_input(true);
            let refusals = &chat.setup.world.refusals;
            refusals.lock().unwrap().push_back(code);
            let steer = Some(ThreadSendMode::Steer);
            let refused = chat.thread.send(said("old.rs", "b2xk"), steer, None).await;
            assert_eq!(refused.unwrap_err().code, code);

            let item = chat.guide(wanted.clone()).await;
            chat.thread.interrupt().await.unwrap();
            chat.unread(&[&item]);
            let queue = || chat.thread.state.lock().unwrap().queue.clone();
            until(|| !queue().is_empty()).await;
            let contents: Vec<_> = queue().iter().map(|entry| entry.content.to_vec()).collect();
            assert_eq!(contents, [wanted]);
        }
    }
}

/// Codex can show a message and then not confirm it. If it did not read that before the stop, the
/// message comes back with its own file, and so does the next one that says the same.
#[tokio::test]
async fn what_shows_without_a_receipt_keeps_its_files() {
    let chat = Chat::with("codex").await;
    chat.takes_input(true);
    let said = |path: &str| {
        let mut content = words("Look at this");
        content.insert(0, file(path));
        content
    };
    let lost = Arc::new(tokio::sync::Semaphore::new(0));
    *chat.setup.world.lost_receipts.lock().unwrap() = Some(lost.clone());
    let before = chat.users().len();
    let thread = chat.thread.clone();
    let content = said("first.rs");
    let sent = tokio::spawn(async move {
        let steer = Some(ThreadSendMode::Steer);
        thread.send(content, steer, None).await
    });
    until(|| chat.users().len() == before + 1).await;
    let first = chat.users().pop().unwrap();
    lost.add_permits(1);
    let unconfirmed = sent.await.unwrap().unwrap_err();
    assert_eq!(unconfirmed.code, ErrorCode::DeliveryUnknown);
    *chat.setup.world.lost_receipts.lock().unwrap() = None;

    let second = chat.guide(said("second.rs")).await;
    chat.thread.interrupt().await.unwrap();
    chat.unread(&[&first, &second]);
    let queue = || chat.thread.state.lock().unwrap().queue.clone();
    until(|| queue().len() == 2).await;
    let contents: Vec<_> = queue().iter().map(|entry| entry.content.to_vec()).collect();
    assert_eq!(contents, [said("first.rs"), said("second.rs")]);
}

/// The user releases the agent's program while messages wait for it, or after one did not go out.
#[tokio::test]
async fn releasing_the_agent_does_not_drop_what_waits_for_it() {
    for fails in [false, true] {
        let chat = Chat::new().await;
        let mut first = words("Run the tests");
        first.insert(0, file("notes.md"));
        first.push(picture("aGk="));
        let messages = [first, words("Then commit")];
        for content in &messages {
            let queue = Some(ThreadSendMode::Queue);
            let sent = chat.thread.send(content.clone(), queue, None);
            sent.await.unwrap();
        }
        if fails {
            let refusals = &chat.setup.world.refusals;
            refusals.lock().unwrap().push_back(ErrorCode::BadRequest);
            chat.end();
            until(|| chat.thread.state.lock().unwrap().queue_held).await;
        }
        for force in [false, true] {
            let refused = chat.thread.detach(force).await.unwrap_err();
            assert_eq!(refused.code, ErrorCode::Busy);
        }
        // A message can come back to the queue after the first look at it.
        let refused = chat.thread.release(false, None).await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::Busy);
        assert!(chat.thread.session().is_some());
        assert!(chat.setup.world.closed.lock().unwrap().is_empty());

        // A client that connects again sees all of it.
        let waits = chat.thread.snapshot(None).queue;
        let contents: Vec<_> = waits.iter().map(|entry| entry.content.to_vec()).collect();
        assert_eq!(contents, messages);
        for entry in waits {
            assert!(chat.thread.cancel_queued(&entry.id).await.unwrap());
        }
        chat.thread.detach(false).await.unwrap();
        assert!(chat.thread.session().is_none());
    }

    // What rests since a stop goes out in the next session.
    let chat = Chat::new().await.stopped(&["Run the tests"]).await;
    chat.thread.detach(false).await.unwrap();
    assert!(chat.thread.session().is_none());
    assert_eq!(chat.waits(), ["Run the tests"]);
    chat.queue("Do it another way").await;
    assert_eq!(chat.got(), ["Do it another way"]);
    chat.goes_on_with(&["Run the tests"]).await;
}

#[tokio::test]
async fn managed_pi_steering_keeps_custody_until_a_correlated_reply() {
    use arco_agent_api::SubmissionReply::{Received, Rejected, Unknown};

    for (queued, reply, phase) in [
        (false, Received, "settled"),
        (true, Rejected, "rejected"),
        (true, Unknown, "unknown"),
        (false, Received, "superseded"),
    ] {
        let chat = Chat::with("pi").await;
        let core = &chat.setup.core;
        let id = chat.thread.header().thread.id;
        chat.end();
        until(|| !chat.thread.state.lock().unwrap().active()).await;
        core.set_policy(arco_proto::conversation::Policy {
            thread_id: id.clone(),
            limit: Some(100_000_000),
            warning: None,
            reset: false,
        })
        .await
        .unwrap();
        let key = |key: &str| Some(("window".into(), key.to_owned()));
        chat.thread
            .send(words("Start"), None, key("start"))
            .await
            .unwrap();
        chat.takes_input(true);
        let (give, mut take) = tokio::sync::oneshot::channel();
        *chat.setup.world.late_steer.lock().unwrap() = Some(give);
        let body = words("Use the old parser");
        let send = |mode| chat.thread.send(body.clone(), Some(mode), key("guide"));
        let result = if queued {
            send(ThreadSendMode::Queue).await.unwrap();
            chat.thread.steer_queued(&chat.queued()[0].0).await
        } else {
            send(ThreadSendMode::Steer).await
        };
        assert_eq!(result.unwrap_err().code, ErrorCode::DeliveryUnknown);
        assert!(chat.waits().is_empty());
        let sink = take.try_recv().unwrap();
        let seq = core
            .conversation_usage(id.clone())
            .await
            .unwrap()
            .unknown
            .unwrap();
        // A turn end can follow the local echo even though Pi never read the steering.
        let end = ItemDraft::turn_end("turn-1", StopReason::EndTurn, None, None, None);
        let end_id = end.id.clone();
        chat.setup.emit("s1", SessionEvent::Item(end));
        until(|| !chat.thread.state.lock().unwrap().active()).await;
        core.native_confirmation(chat.thread.meter_snapshot(8, true).0, end_id)
            .await
            .unwrap();
        assert_eq!(
            core.conversation_usage(id.clone()).await.unwrap().unknown,
            Some(seq)
        );
        if phase == "superseded" {
            assert_eq!(
                core.acknowledge_unknown(id.clone(), seq, id.clone(), true)
                    .await
                    .unwrap(),
                body
            );
        }
        sink.send(reply).unwrap();
        until(|| sink.is_closed()).await;
        let ledger =
            rusqlite::Connection::open(core.home.root().join("conversations.sqlite3")).unwrap();
        let row: (String, bool, bool) = ledger
            .query_row(
                "SELECT phase, EXISTS(SELECT 1 FROM custody WHERE seq=?1),
                 EXISTS(SELECT 1 FROM awaiting WHERE seq=?1) FROM operation WHERE seq=?1",
                [seq],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, (phase.into(), phase != "settled", false));
        if matches!(phase, "rejected" | "superseded") {
            assert_eq!(core.recover_entry(id, seq, false).await.unwrap(), body);
        }
        assert_eq!(chat.setup.world.steered.lock().unwrap().len(), 1);
        assert!(chat.waits().is_empty());
    }
}

#[tokio::test]
async fn a_lost_pi_receipt_does_not_replay_a_queued_command() {
    let chat = Chat::with("pi").await;
    chat.queue("Run once").await;
    let refusals = &chat.setup.world.refusals;
    refusals
        .lock()
        .unwrap()
        .push_back(ErrorCode::DeliveryUnknown);
    chat.end();
    until(|| refusals.lock().unwrap().is_empty()).await;
    chat.queue("Next task").await;
    assert_eq!(chat.got(), ["Next task"]);
    assert!(chat.waits().is_empty());
}

#[tokio::test]
async fn sending_a_queued_message_tells_whether_it_arrived() {
    let refuse = |chat: &Chat, code| {
        let refusals = &chat.setup.world.refusals;
        refusals.lock().unwrap().push_back(code);
    };
    let unknown = ErrorCode::DeliveryUnknown;
    for agent in ["claude", "codex"] {
        for code in [None, Some(ErrorCode::BadRequest), Some(unknown)] {
            let queued = ["Run the tests", "Then commit"];
            let chat = Chat::with(agent).await.stopped(&queued).await;
            if let Some(code) = code {
                refuse(&chat, code);
            }
            let commit = chat.id_of("Then commit");
            let sent = chat.thread.steer_queued(&commit).await;
            assert_eq!(sent.map_err(|error| error.code), code.map_or(Ok(true), Err));
            chat.settle().await;
            // A second attempt would have arrived.
            assert!(chat.setup.world.refusals.lock().unwrap().is_empty());
            assert_eq!(chat.got().len(), usize::from(code.is_none()));
            let waits: &[&str] = match code {
                Some(ErrorCode::BadRequest) => &["Then commit", "Run the tests"],
                _ => &["Run the tests"],
            };
            assert_eq!(chat.waits(), waits, "{agent} {code:?}");
        }
    }

    // The same for the button that lets the whole queue go on.
    let chat = Chat::new().await.stopped(&["Run the tests"]).await;
    refuse(&chat, unknown);
    let resumed = chat.thread.resume_stopped().await;
    assert_eq!(resumed.unwrap_err().code, unknown);
    chat.settle().await;
    assert!(chat.waits().is_empty() && chat.got().is_empty());
}
