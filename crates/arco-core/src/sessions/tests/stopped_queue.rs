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
