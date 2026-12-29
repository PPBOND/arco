//! What passes between a conversation and its child while one of them works, and when it arrives.
use super::*;
use arco_proto::{ChildTurn, ChildTurnResult, MessageSource};
use std::sync::atomic::AtomicUsize;

mod replacement;
mod rests;
mod turns;

/// Longer than news are gathered for one message.
const QUIET: Duration = Duration::from_millis(1400);

/// A Claude conversation at work, `s1`, and the AGY child `s2` that it started without waiting.
struct Pair {
    setup: Setup,
    parent: Arc<Thread>,
    child: Arc<Thread>,
    calls: AtomicUsize,
}

impl Pair {
    async fn new() -> Self {
        let setup = Setup::new();
        let parent = setup.parent("bypassPermissions").await.id;
        Self::of(setup, &parent).await
    }

    async fn of(setup: Setup, parent: &str) -> Self {
        let parent = setup.core.sessions.get(parent).unwrap();
        setup.calls("s1", "start", "arco_start_child");
        let task = json!({"title":"Review","prompt":"Read it","agent":"agy"});
        let (text, failed) = setup.call("s1", "arco_start_child", task).await;
        assert!(!failed, "{text}");
        let child = report(&text)["id"].as_str().unwrap().to_owned();
        assert_eq!(child, "antigravity:s2");
        let child = setup.core.sessions.get(&child).unwrap();
        let pair = Self {
            setup,
            parent,
            child,
            calls: AtomicUsize::new(0),
        };
        pair.works("s1", "p1");
        pair.setup.emit(
            "s2",
            SessionEvent::Item(user("prompt", Some("c1"), "Read it")),
        );
        pair.works("s2", "c1");
        pair
    }

    fn id(&self) -> String {
        self.child.state.lock().unwrap().summary.id.clone()
    }

    /// The agent of a session is at work in this turn and takes input.
    fn works(&self, session: &str, turn: &str) {
        let mut turns = self.setup.world.turns.lock().unwrap();
        turns.insert(session.into(), turn.into());
        self.setup
            .emit(session, SessionEvent::Status(ThreadStatus::Running));
    }

    fn says(&self, session: &str, turn: &str, id: &str, text: &str) {
        self.setup
            .emit(session, SessionEvent::Item(assistant(id, Some(turn), text)));
    }

    /// Ends the turn of a session. `status` is what the agent says right after that.
    fn ends(&self, session: &str, turn: &str, status: ThreadStatus) {
        self.setup.world.turns.lock().unwrap().remove(session);
        let end = ItemDraft::turn_end(turn, StopReason::EndTurn, None, None, None);
        self.setup.emit(session, SessionEvent::Item(end));
        self.setup.emit(session, SessionEvent::Status(status));
    }

    fn answers(&self, session: &str, turn: &str, text: &str) {
        self.says(session, turn, &format!("{turn}-reply"), text);
        self.ends(session, turn, ThreadStatus::Idle);
    }

    fn request(turn: &str, resolution: Option<&str>) -> SessionEvent {
        let resolution = resolution.map(|kind| json!({"type":kind,"optionId":"allow"}));
        let request = serde_json::from_value(json!({"requestId":"permission","title":"Run it",
            "detail":null,"callId":null,"resolution":resolution,
            "body":{"type":"permission","options":[]}}));
        SessionEvent::Item(ItemDraft {
            id: "permission".into(),
            ts: None,
            turn_id: Some(turn.into()),
            kind: ItemKind::Request(request.unwrap()),
        })
    }

    /// The agent of a session waits for the user, or has the answer and works on in `turn`.
    async fn permission(&self, session: &str, turn: &str, answered: bool) {
        let thread = if session == "s1" {
            &self.parent
        } else {
            &self.child
        };
        let request = Self::request(turn, answered.then_some("selected"));
        if answered {
            self.setup.emit(session, request);
            self.works(session, turn);
        } else {
            self.setup.world.turns.lock().unwrap().remove(session);
            self.setup.emit(session, request);
            self.setup
                .emit(session, SessionEvent::Status(ThreadStatus::AwaitingInput));
        }
        until(|| thread.state.lock().unwrap().blocking_input() != answered).await;
    }

    async fn call(&self, tool: &str, arguments: Value) -> (String, bool) {
        let count = self.calls.fetch_add(1, Ordering::Relaxed);
        self.setup.calls("s1", &format!("call-{count}"), tool);
        self.setup.call("s1", tool, arguments).await
    }

    async fn message(&self, text: &str, more: Value) -> Value {
        let mut arguments = json!({"id":self.id(),"text":text});
        for (key, value) in more.as_object().unwrap() {
            arguments[key] = value.clone();
        }
        let (text, failed) = self.call("arco_message_child", arguments).await;
        assert!(!failed, "{text}");
        report(&text)
    }

    async fn read(&self, more: Value) -> Value {
        let mut arguments = json!({"id":self.id()});
        for (key, value) in more.as_object().unwrap() {
            arguments[key] = value.clone();
        }
        let (text, failed) = self.call("arco_read_child", arguments).await;
        assert!(!failed, "{text}");
        report(&text)
    }

    fn sent(&self, session: &str) -> Vec<String> {
        Self::texts(&self.setup.world.sent, session)
    }

    fn steered(&self, session: &str) -> Vec<String> {
        Self::texts(&self.setup.world.steered, session)
    }

    fn texts(list: &Mutex<Vec<(String, String)>>, session: &str) -> Vec<String> {
        let list = list.lock().unwrap();
        let of = list.iter().filter(|(id, _)| id == session);
        of.map(|(_, text)| text.clone()).collect()
    }

    /// The messages in a conversation that the user did not write.
    fn sources(thread: &Thread) -> Vec<MessageSource> {
        let state = thread.state.lock().unwrap();
        let from = |item: &Item| match &item.kind {
            ItemKind::UserMessage { from, .. } => from.clone(),
            _ => None,
        };
        state.items.iter().filter_map(from).collect()
    }

    /// An agent that the child runs inside its own session begins or ends.
    fn inner(&self, status: ThreadStatus) {
        let state = arco_agent_api::ChildThreadState {
            status: Some(status),
            ..Default::default()
        };
        let native_id = "inner".to_owned();
        self.setup
            .emit("s2", SessionEvent::ChildState { native_id, state });
    }

    /// Which turns of the child its parent has not read.
    fn unread(&self) -> Vec<u32> {
        let state = self.child.state.lock().unwrap();
        state.asks.unread.iter().copied().collect()
    }

    /// The child leaves the memory and is opened again. Its agent has kept this of it.
    async fn read_again(self, kept: Vec<ItemDraft>) -> Self {
        let id = self.id();
        let Self {
            setup,
            parent,
            child,
            calls,
        } = self;
        let histories = &setup.world.histories;
        histories.lock().unwrap().insert("s2".into(), kept);
        let read = |child: &crate::home::ChildRecord| child.unread.is_empty();
        until(|| read(&saved(&setup.core).1)).await;
        leaves_memory(&setup.core, child).await;
        let child = setup.core.thread(&id).await.unwrap();
        Self {
            setup,
            parent,
            child,
            calls,
        }
    }

    fn turn(&self, turn: u32) -> MessageSource {
        MessageSource::Arco {
            children: vec![ChildTurn {
                thread_id: self.id(),
                turn: Some(turn),
                result: ChildTurnResult::Ended,
            }],
        }
    }
}

async fn idle(thread: &Thread) {
    until(|| !thread.state.lock().unwrap().active()).await;
}

/// Ends the session of a conversation that nobody shows, and forgets it as the maintenance does
/// some time later.
async fn leaves_memory(core: &Core, thread: Arc<Thread>) {
    let id = thread.state.lock().unwrap().summary.id.clone();
    thread.release(false, Some(Duration::ZERO)).await.unwrap();
    thread.flush_index(true).unwrap();
    drop(thread);
    let gone = || {
        let later = std::time::Instant::now() + Duration::from_secs(100);
        let evicted = {
            let mut threads = core.sessions.0.lock().unwrap();
            Sessions::trim(&mut threads, later, &HashSet::new())
        };
        drop(evicted);
        core.sessions.get(&id).is_none()
    };
    until(gone).await;
}

fn ended(turn: &str) -> ItemDraft {
    ItemDraft::turn_end(turn, StopReason::EndTurn, None, None, None)
}

#[tokio::test]
async fn news_joins_the_running_turn_past_what_the_user_queued() {
    let pair = Pair::new().await;
    let queue = Some(ThreadSendMode::Queue);
    let sent = pair.parent.send(words("Then translate it"), queue, None);
    sent.await.unwrap();
    pair.answers("s2", "c1", "The README is fine.");
    until(|| !pair.steered("s1").is_empty()).await;
    let news = &pair.steered("s1")[0];
    assert!(
        news.contains("Review") && news.contains(&pair.id()),
        "{news}"
    );
    assert!(
        !news.contains("README"),
        "nothing that the child wrote: {news}"
    );
    until(|| !Pair::sources(&pair.parent).is_empty()).await;
    assert_eq!(Pair::sources(&pair.parent), [pair.turn(1)]);
    // The user's own message still waits for the end of the turn.
    assert_eq!(pair.parent.state.lock().unwrap().queue.len(), 1);
    assert!(pair.sent("s1").is_empty());
    pair.answers("s1", "p1", "Done.");
    until(|| !pair.sent("s1").is_empty()).await;
    assert_eq!(pair.sent("s1"), ["Then translate it"]);
    tokio::time::sleep(QUIET).await;
    assert_eq!(pair.steered("s1").len(), 1);
}

#[tokio::test]
async fn a_conversation_with_a_budget_hears_of_its_children_during_a_turn() {
    let setup = Setup::new();
    let parent = setup.parent("bypassPermissions").await.id;
    setup.finish("s1", "What next?");
    let thread = setup.core.sessions.get(&parent).unwrap();
    until(|| !thread.state.lock().unwrap().active()).await;
    let policy = arco_proto::conversation::Policy {
        thread_id: parent.clone(),
        limit: Some(100_000_000),
        warning: None,
        reset: false,
    };
    setup.core.set_policy(policy).await.unwrap();
    let key = Some(("window".into(), "first".into()));
    thread.send(words("Review it"), None, key).await.unwrap();
    assert!(setup.core.managed_thread(&parent));
    let pair = Pair::of(setup, &parent).await;
    assert_eq!(pair.sent("s1"), ["Review it"]);
    pair.answers("s2", "c1", "Fine.");
    until(|| !pair.steered("s1").is_empty()).await;
    assert!(pair.parent.state.lock().unwrap().queue.is_empty());
    assert_eq!(pair.sent("s1").len(), 1);
}

#[tokio::test]
async fn news_waits_for_the_decision_of_the_user_and_not_for_the_end_of_the_turn() {
    let pair = Pair::new().await;
    pair.permission("s1", "p1", false).await;
    pair.answers("s2", "c1", "Fine.");
    tokio::time::sleep(QUIET).await;
    assert!(pair.steered("s1").is_empty() && pair.sent("s1").is_empty());
    assert!(pair.parent.state.lock().unwrap().queue.is_empty());
    pair.permission("s1", "p1", true).await;
    until(|| !pair.steered("s1").is_empty()).await;
    assert!(pair.sent("s1").is_empty());
}

#[tokio::test]
async fn news_does_not_cut_short_what_the_agent_writes() {
    let pair = Pair::new().await;
    let writes = |session: &str, writes: bool| {
        let mut writing = pair.setup.world.writing.lock().unwrap();
        if writes {
            writing.insert(session.into());
        } else {
            writing.remove(session);
        }
    };
    writes("s1", true);
    writes("s2", true);
    // Its parent wants the child to hear something now.
    let result = pair.message("Look at the licence too", json!({})).await;
    assert_eq!(result["message"], "joined_running_turn");
    pair.answers("s2", "c1", "Fine.");
    tokio::time::sleep(QUIET).await;
    assert!(pair.steered("s1").is_empty());
    writes("s1", false);
    pair.setup.calls("s1", "build", "Bash");
    until(|| !pair.steered("s1").is_empty()).await;
}

#[tokio::test]
async fn the_users_message_begins_the_turn_that_news_joins() {
    let pair = Pair::new().await;
    pair.parent.interrupt().await.unwrap();
    until(|| !pair.parent.state.lock().unwrap().active()).await;
    pair.answers("s2", "c1", "Fine.");
    tokio::time::sleep(QUIET).await;
    // The user stopped this conversation, so only the user starts it again.
    assert!(pair.steered("s1").is_empty() && pair.sent("s1").is_empty());
    let news = |core: &Core| {
        core.home
            .read_state(|s| s.threads["claude:s1"].child_news.len())
    };
    until(|| news(&pair.setup.core) == 1).await;
    pair.setup
        .world
        .turns
        .lock()
        .unwrap()
        .insert("s1".into(), "p2".into());
    pair.parent.send(words("Go on"), None, None).await.unwrap();
    until(|| !pair.steered("s1").is_empty()).await;
    assert_eq!(pair.sent("s1"), ["Go on"]);
    until(|| news(&pair.setup.core) == 0).await;
}

#[tokio::test]
async fn what_a_parent_writes_joins_the_turn_of_its_child() {
    let pair = Pair::new().await;
    let queue = Some(ThreadSendMode::Queue);
    let sent = pair.child.send(words("The user's next wish"), queue, None);
    sent.await.unwrap();
    let result = pair.message("Look at the licence too", json!({})).await;
    assert_eq!(result["status"], "running");
    assert_eq!(result["message"], "joined_running_turn");
    assert_eq!(pair.steered("s2"), ["Look at the licence too"]);
    let parent = MessageSource::Parent {
        thread_id: "claude:s1".into(),
    };
    // The task is the parent's as well. Only what waits in the queue is the user's.
    until(|| Pair::sources(&pair.child) == [parent.clone(), parent.clone()]).await;
    assert_eq!(pair.child.state.lock().unwrap().queue.len(), 1);
}

#[tokio::test]
async fn a_queued_parent_message_does_not_block_a_live_correction() {
    let pair = Pair::new().await;
    let next = "  Check the docs\n第二步  ";
    let result = pair.message(next, json!({"now":false})).await;
    assert_eq!(result["message"], "queued");
    assert!(pair.steered("s2").is_empty() && pair.sent("s2").is_empty());
    assert!(pair.child.state.lock().unwrap().queue.is_empty());

    let change = json!({"id":pair.id(),"text":"Use the current branch","now":true});
    let (reply, failed) = pair.call("arco_message_child", change).await;
    assert!(!failed, "{reply}");
    assert_eq!(report(&reply)["message"], "joined_running_turn");
    assert_eq!(pair.steered("s2"), ["Use the current branch"]);
    pair.answers("s2", "c1", "First answer");
    until(|| !pair.sent("s2").is_empty()).await;
    assert_eq!(pair.sent("s2"), [next]);
    pair.answers("s2", "s2-sent-1", "Second answer");
    until(|| pair.unread().contains(&2)).await;
    assert_eq!(pair.read(json!({"turn":2})).await["reply"], "Second answer");
    assert_eq!(pair.sent("s2"), [next]);
}

#[tokio::test]
async fn a_one_way_update_leaves_its_reply_readable_without_an_extra_wake() {
    let pair = Pair::new().await;
    pair.answers("s2", "c1", "Initial answer");
    until(|| pair.steered("s1").len() == 1).await;
    assert_eq!(pair.read(json!({})).await["reply"], "Initial answer");

    let result = pair
        .message("Update the notes", json!({"report":false}))
        .await;
    assert_eq!(result["message"], "started_new_turn");
    assert!(!result.to_string().contains("Arco wakes"));
    let record = {
        let state = pair.child.state.lock().unwrap();
        state.child_record(&state.turns()).unwrap()
    };
    assert!(
        !record.asked,
        "a silent turn should not become news on restart"
    );
    pair.answers("s2", "s2-sent-1", "Updated");
    until(|| pair.unread() == [2]).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(pair.steered("s1").len(), 1);
    assert!(pair.sent("s1").is_empty());
    assert_eq!(pair.read(json!({})).await["reply"], "Updated");
}

#[tokio::test]
async fn an_interrupt_precedes_work_reserved_for_the_next_turn() {
    let pair = Pair::new().await;
    assert_eq!(
        pair.message("Later", json!({"now":false})).await["message"],
        "queued"
    );
    *pair.setup.world.slow_to_confirm.lock().unwrap() = true;
    let result = pair.message("First", json!({"interrupt":true})).await;
    assert_eq!(result["message"], "started_new_turn");
    assert_eq!(pair.sent("s2"), ["First"]);
    pair.answers("s2", "s2-sent-1", "Done");
    until(|| pair.sent("s2").len() == 2).await;
    assert_eq!(pair.sent("s2"), ["First", "Later"]);
}

#[tokio::test]
async fn what_a_parent_writes_waits_only_as_long_as_the_child_cannot_take_it() {
    let pair = Pair::new().await;
    pair.permission("s2", "c1", false).await;
    let result = pair.message("Look at the licence too", json!({})).await;
    assert_eq!(result["status"], "waiting_for_user");
    assert_eq!(result["message"], "waiting");
    assert!(pair.steered("s2").is_empty());
    assert!(pair.child.state.lock().unwrap().queue.is_empty());
    pair.permission("s2", "c1", true).await;
    until(|| !pair.steered("s2").is_empty()).await;
    // The user stops the child while another one waits. It does not start the child again.
    pair.permission("s2", "c1", false).await;
    pair.message("And at the tests", json!({})).await;
    pair.child.interrupt().await.unwrap();
    pair.setup
        .emit("s2", Pair::request("c1", Some("cancelled")));
    // The parent hears that this turn is over, with both of its messages.
    until(|| !pair.steered("s1").is_empty()).await;
    assert_eq!(pair.steered("s2").len(), 1);
    assert!(pair.sent("s2").is_empty());
    let read = pair.read(json!({})).await;
    assert_eq!(
        (&read["status"], &read["turn"]),
        (&json!("stopped"), &json!(1))
    );
    tokio::time::sleep(QUIET).await;
    assert_eq!(pair.steered("s1").len(), 1);
}

#[tokio::test]
async fn a_message_for_a_turn_that_is_just_over_begins_the_next_one() {
    let pair = Pair::new().await;
    // The child has said its last word. Arco does not know yet that the turn is over.
    pair.says("s2", "c1", "c1-reply", "The first answer");
    until(|| pair.child.state.lock().unwrap().items.len() == 2).await;
    pair.setup
        .world
        .refusals
        .lock()
        .unwrap()
        .push_back(ErrorCode::Busy);
    let answer = pair.message("What about the tests?", json!({}));
    let rest = async {
        until(|| pair.setup.world.refusals.lock().unwrap().is_empty()).await;
        pair.ends("s2", "c1", ThreadStatus::Idle);
        until(|| !pair.sent("s2").is_empty()).await;
    };
    let (answer, ()) = tokio::join!(answer, rest);
    assert_eq!(pair.sent("s2"), ["What about the tests?"]);
    assert!(pair.steered("s2").is_empty());
    assert!(answer["reply"].is_null());
    pair.answers("s2", "s2-sent-1", "The second answer");
    until(|| pair.unread() == [1, 2]).await;
    let reply = pair.read(json!({"turn":2})).await;
    assert_eq!(reply["reply"], "The second answer");
    assert_eq!((&reply["turn"], &reply["turns"]), (&json!(2), &json!(2)));
}

#[tokio::test]
async fn an_answer_never_comes_from_before_the_question() {
    let pair = Pair::new().await;
    pair.says("s2", "c1", "c1-reply", "The first answer");
    let answer = pair.message("What about the tests?", json!({})).await;
    assert_eq!(answer["message"], "joined_running_turn");
    assert!(answer["reply"].is_null());
    // The child finishes its first answer and takes up the message in the next turn.
    pair.says("s2", "c1", "c1-more", "That was all.");
    pair.ends("s2", "c1", ThreadStatus::Running);
    pair.says("s2", "s2-joined-1", "c2-reply", "The second answer");
    until(|| pair.child.state.lock().unwrap().ended_turns() == 1).await;
    pair.ends("s2", "s2-joined-1", ThreadStatus::Idle);
    until(|| pair.unread() == [1, 2]).await;
    let source = MessageSource::Arco {
        children: [1, 2]
            .map(|turn| ChildTurn {
                thread_id: pair.id(),
                turn: Some(turn),
                result: ChildTurnResult::Ended,
            })
            .into(),
    };
    until(|| Pair::sources(&pair.parent).contains(&source)).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(Pair::sources(&pair.parent), [source]);
    let reply = pair.read(json!({"turn":2})).await;
    assert_eq!(reply["reply"], "The second answer");
    assert_eq!(reply["unread_turns"], json!([1]));
}

#[tokio::test]
async fn a_message_that_the_child_never_took_up_is_told_with_the_turn() {
    for read_early in [false, true] {
        let pair = Pair::new().await;
        pair.says("s2", "c1", "c1-reply", "The first answer");
        until(|| pair.child.state.lock().unwrap().items.len() == 2).await;
        pair.message("What about the tests?", json!({})).await;
        pair.ends("s2", "c1", ThreadStatus::Idle);
        if read_early {
            until(|| pair.unread() == [1]).await;
            let answer = pair.read(json!({})).await;
            assert_eq!(answer["reply"], "The first answer");
            until(|| pair.child.state.lock().unwrap().asks.passed_over(1)).await;
            let answer = pair.read(json!({"turn":1})).await;
            let note = answer["note"].as_str().unwrap();
            assert!(note.contains("without taking up"), "{note}");
            tokio::time::sleep(QUIET).await;
            assert!(pair.unread().is_empty());
            assert!(pair.steered("s1").is_empty());
        } else {
            until(|| !pair.steered("s1").is_empty()).await;
            tokio::time::sleep(QUIET).await;
            assert_eq!(pair.steered("s1").len(), 1);
            let news = pair.steered("s1").concat();
            let told = ["without taking up", "没有回应"];
            assert!(told.iter().any(|told| news.contains(told)), "{news}");
        }
    }
}

#[tokio::test]
async fn a_message_that_may_have_arrived_goes_out_once() {
    let pair = Pair::new().await;
    let unknown = || {
        let mut refusals = pair.setup.world.refusals.lock().unwrap();
        refusals.push_back(ErrorCode::DeliveryUnknown);
    };
    unknown();
    let result = pair.message("Look at the licence too", json!({})).await;
    assert_eq!(result["message"], "not_confirmed");
    unknown();
    pair.answers("s2", "c1", "Fine.");
    let notice = || {
        let state = pair.parent.state.lock().unwrap();
        let warns = |item: &Item| matches!(item.kind, ItemKind::Notice { .. });
        state.items.iter().any(warns)
    };
    until(notice).await;
    tokio::time::sleep(QUIET).await;
    pair.answers("s1", "p1", "Done.");
    tokio::time::sleep(QUIET).await;
    for session in ["s1", "s2"] {
        assert!(pair.steered(session).is_empty() && pair.sent(session).is_empty());
    }
    // The child still says what the parent has not read.
    assert_eq!(
        pair.child.state.lock().unwrap().asks.unread,
        std::collections::BTreeSet::from([1])
    );
}

#[tokio::test]
async fn a_child_that_the_user_gave_more_access_takes_nothing_from_its_parent() {
    let setup = Setup::new();
    let parent = setup.parent("default").await.id;
    let pair = Pair::of(setup, &parent).await;
    let raise = |mode: &str| {
        let mut raised = pair.setup.world.raised.lock().unwrap();
        raised.insert("s2".into(), mode.into());
    };
    raise("turbo");
    let message = json!({"id":pair.id(),"text":"Delete it"});
    let (text, failed) = pair.call("arco_message_child", message).await;
    assert!(failed && text.contains("may do more"), "{text}");
    // It holds for a message that waited meanwhile as well, and the parent hears of that.
    raise("default");
    pair.permission("s2", "c1", false).await;
    let result = pair.message("Delete it", json!({})).await;
    assert_eq!(result["message"], "waiting");
    raise("turbo");
    pair.permission("s2", "c1", true).await;
    until(|| !pair.steered("s1").is_empty()).await;
    assert!(pair.steered("s2").is_empty() && pair.sent("s2").is_empty());
    let news = pair.steered("s1").concat();
    assert!(
        news.contains("later message") || news.contains("追加的消息"),
        "{news}"
    );
    pair.answers("s2", "c1", "Fine.");
    let note = loop {
        let result = pair.read(json!({})).await;
        if result["status"] == "completed" {
            break result["note"].as_str().unwrap_or_default().to_owned();
        }
    };
    assert!(note.contains("may do more"), "{note}");
}

#[tokio::test]
async fn a_parent_can_stop_the_turn_to_say_something_first() {
    let pair = Pair::new().await;
    let queue = Some(ThreadSendMode::Queue);
    let (gone, stays) = ("Look at the licence", "The user's next wish");
    pair.message(gone, json!({})).await;
    pair.child.send(words(stays), queue, None).await.unwrap();
    pair.child.state.lock().unwrap().queue_held = true;
    let result = pair.message("Stop. Only the README", json!({"interrupt":true}));
    let result = result.await;
    assert_eq!(*pair.setup.world.stopped.lock().unwrap(), ["s2"]);
    // It does not join the turn that ends, and waits behind what the user queued.
    assert_eq!(pair.steered("s2"), [gone]);
    assert_eq!(result["message"], "waiting");
    assert_eq!(pair.child.state.lock().unwrap().queue.len(), 1);
    pair.child
        .state
        .lock()
        .unwrap()
        .clear_queue(&pair.setup.core);
    pair.child.check_inbox();
    until(|| !pair.sent("s2").is_empty()).await;
    assert_eq!(pair.sent("s2"), ["Stop. Only the README"]);
    pair.answers("s2", "s2-sent-1", "The README is fine.");
    until(|| !pair.steered("s1").is_empty()).await;
    tokio::time::sleep(QUIET).await;
    // The parent ended the first turn itself, so it only hears of the second.
    assert_eq!(Pair::sources(&pair.parent), [pair.turn(2)]);
}

#[tokio::test]
async fn reading_a_turn_takes_its_news_back() {
    let pair = Pair::new().await;
    pair.permission("s1", "p1", false).await;
    pair.answers("s2", "c1", "Fine.");
    let waits = || !pair.parent.state.lock().unwrap().inbox.news().is_empty();
    until(waits).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(pair.read(json!({})).await["reply"], "Fine.");
    assert!(!waits());
    pair.permission("s1", "p1", true).await;
    tokio::time::sleep(QUIET).await;
    pair.answers("s1", "p1", "Done.");
    tokio::time::sleep(QUIET).await;
    assert!(pair.steered("s1").is_empty() && pair.sent("s1").is_empty());
}

#[tokio::test]
async fn a_child_that_is_put_away_is_no_news() {
    let pair = Pair::new().await;
    pair.permission("s1", "p1", false).await;
    pair.answers("s2", "c1", "Fine.");
    let waits = || !pair.parent.state.lock().unwrap().inbox.news().is_empty();
    until(waits).await;
    let archive = ThreadUpdateParams {
        thread_id: pair.id(),
        title: None,
        pinned: None,
        archived: Some(true),
    };
    pair.setup.core.update_thread(archive).unwrap();
    assert!(!waits());
    // The parent can stop a child as well. What it is told then is in the result of the call.
    let pair = Pair::new().await;
    pair.permission("s1", "p1", false).await;
    pair.answers("s2", "c1", "Fine.");
    until(|| !pair.parent.state.lock().unwrap().inbox.news().is_empty()).await;
    let (text, failed) = pair.call("arco_stop_child", json!({"id":pair.id()})).await;
    assert!(!failed, "{text}");
    assert_eq!(report(&text)["reply"], "Fine.");
    assert!(pair.parent.state.lock().unwrap().inbox.news().is_empty());
}

#[tokio::test]
async fn a_failure_that_the_parent_has_read_needs_nobody_else() {
    let pair = Pair::new().await;
    let end = ItemDraft::turn_end("c1", StopReason::Error, None, None, None);
    pair.setup.emit("s2", SessionEvent::Item(end));
    let unseen = || {
        let state = pair.child.state.lock().unwrap();
        state.summary.unseen_failure_id.is_some()
    };
    until(unseen).await;
    until(|| !pair.steered("s1").is_empty()).await;
    assert_eq!(pair.read(json!({})).await["status"], "failed");
    assert!(!unseen());
}

#[tokio::test]
async fn a_parent_reads_why_an_answer_is_not_complete() {
    for (reason, why) in [
        (StopReason::MaxTokens, "cut short"),
        (StopReason::Refusal, "refused"),
    ] {
        let pair = Pair::new().await;
        pair.says("s2", "c1", "c1-reply", "The first half");
        let end = ItemDraft::turn_end("c1", reason, None, None, None);
        pair.setup.emit("s2", SessionEvent::Item(end));
        until(|| !pair.steered("s1").is_empty()).await;
        let read = pair.read(json!({})).await;
        assert_eq!(read["status"], "failed");
        assert_eq!(read["reply"], "The first half");
        let note = read["note"].as_str().unwrap();
        assert!(note.contains(why), "{note}");
    }
}

#[tokio::test]
async fn a_long_answer_before_a_short_one_is_not_lost() {
    let pair = Pair::new().await;
    let review = "The review. ".repeat(100);
    pair.says("s2", "c1", "note", "I look at the file first.");
    let call = json!({"callId":"tool","kind":"other","name":"read","title":"Read",
        "status":"completed","content":[],"locations":[],"childThreadIds":[]});
    let tool = |id: &str| ItemDraft {
        id: id.into(),
        ts: None,
        turn_id: Some("c1".into()),
        kind: ItemKind::ToolCall(serde_json::from_value(call.clone()).unwrap()),
    };
    pair.setup.emit("s2", SessionEvent::Item(tool("tool-1")));
    pair.says("s2", "c1", "body", &review);
    pair.setup.emit("s2", SessionEvent::Item(tool("tool-2")));
    pair.answers("s2", "c1", "See the review above.");
    until(|| !pair.steered("s1").is_empty()).await;
    let read = pair.read(json!({})).await;
    assert_eq!(read["reply"], "See the review above.");
    // The word on the next step is not part of the answer.
    assert_eq!(read["earlier"], json!([review]));
    assert!(read["next_offset"].is_null());
    assert_eq!((&read["turn"], &read["turns"]), (&json!(1), &json!(1)));
}

#[tokio::test]
async fn two_turns_of_a_child_are_told_apart() {
    let pair = Pair::new().await;
    pair.answers("s2", "c1", "The first answer");
    until(|| pair.steered("s1").len() == 1).await;
    pair.message("What about the tests?", json!({})).await;
    until(|| !pair.sent("s2").is_empty()).await;
    pair.answers("s2", "s2-sent-1", "The second answer");
    until(|| pair.steered("s1").len() == 2).await;
    let news = pair.steered("s1");
    assert_ne!(news[0], news[1]);
    until(|| Pair::sources(&pair.parent).len() == 2).await;
    assert_eq!(Pair::sources(&pair.parent), [pair.turn(1), pair.turn(2)]);
    // Without a number the oldest unread turn comes first, and any turn can be read again.
    let first = pair.read(json!({})).await;
    assert_eq!(first["reply"], "The first answer");
    assert_eq!(first["unread_turns"], json!([2]));
    assert_eq!(pair.read(json!({})).await["reply"], "The second answer");
    let again = pair.read(json!({"turn":1})).await;
    assert_eq!(again["reply"], "The first answer");
    let none = json!({"id":pair.id(),"turn":3});
    let (text, failed) = pair.call("arco_read_child", none).await;
    assert!(failed && text.contains("2 turns"), "{text}");
}

#[tokio::test]
async fn news_that_the_agent_never_read_joins_the_next_turn() {
    let pair = Pair::new().await;
    pair.answers("s2", "c1", "Fine.");
    until(|| Pair::sources(&pair.parent).len() == 1).await;
    // The user stops the conversation before its agent takes the message up.
    pair.parent.interrupt().await.unwrap();
    pair.setup.emit(
        "s1",
        SessionEvent::Unread {
            item_id: "s1-joined-1".into(),
        },
    );
    until(|| !pair.parent.state.lock().unwrap().inbox.news().is_empty()).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(pair.steered("s1").len(), 1);
    pair.setup
        .world
        .turns
        .lock()
        .unwrap()
        .insert("s1".into(), "p2".into());
    pair.parent.send(words("Go on"), None, None).await.unwrap();
    until(|| pair.steered("s1").len() == 2).await;
    let news = pair.steered("s1");
    assert_eq!(news[0], news[1]);
    assert_eq!(pair.sent("s1"), ["Go on"]);
}

/// Ends Arco, in good order or not, and starts it again.
async fn restart(pair: Pair, in_order: bool) -> (Arc<Core>, Arc<World>, tempfile::TempDir) {
    for thread in [&pair.parent, &pair.child] {
        thread.flush_index(true).unwrap();
    }
    if in_order {
        pair.setup.core.shutdown().await;
    }
    let Setup { core, home, .. } = pair.setup;
    drop((pair.parent, pair.child));
    let closed = Arc::downgrade(&core);
    drop(core);
    until(|| closed.strong_count() == 0).await;
    let world = Arc::new(World::default());
    (Setup::open(&home, &world), world, home)
}

/// The news for the parent in the file, and what the file knows of the child.
fn saved(core: &Core) -> (Vec<ChildNews>, crate::home::ChildRecord) {
    core.home.read_state(|state| {
        let news = state.threads["claude:s1"].child_news.iter();
        let child = &state.threads["antigravity:s2"].child;
        let news = news.map(|kept| kept.news.clone()).collect();
        (news, child.clone().unwrap_or_default())
    })
}

#[tokio::test]
async fn news_outlives_arco_and_waits_for_the_user() {
    let pair = Pair::new().await;
    pair.permission("s1", "p1", false).await;
    pair.answers("s2", "c1", "Fine.");
    until(|| {
        let (news, child) = saved(&pair.setup.core);
        news.len() == 1 && child.unread.len() == 1 && !child.asked
    })
    .await;
    let (core, world, _home) = restart(pair, true).await;
    let parent = core.thread("claude:s1").await.unwrap();
    tokio::time::sleep(QUIET).await;
    assert!(world.sent.lock().unwrap().is_empty());
    world.turns.lock().unwrap().insert("s1".into(), "p2".into());
    parent.send(words("Go on"), None, None).await.unwrap();
    until(|| !world.steered.lock().unwrap().is_empty()).await;
    let steered = world.steered.lock().unwrap().clone();
    assert_eq!(steered.len(), 1);
    assert!(steered[0].1.contains("antigravity:s2"), "{steered:?}");
    assert_eq!(world.sent.lock().unwrap().len(), 1);
    until(|| saved(&core).0.is_empty()).await;
}

#[tokio::test]
async fn a_parent_hears_of_a_child_that_ended_with_arco() {
    for in_order in [true, false] {
        let pair = Pair::new().await;
        pair.says("s2", "c1", "c1-part", "I begin.");
        until(|| pair.child.state.lock().unwrap().items.len() == 2).await;
        until(|| saved(&pair.setup.core).1.asked).await;
        let (core, world, _home) = restart(pair, in_order).await;
        let (news, child) = saved(&core);
        assert_eq!(news.len(), 1, "in order: {in_order}");
        assert_eq!(news[0].result, ChildTurnResult::Stopped);
        assert!(!child.asked);
        assert!(world.sent.lock().unwrap().is_empty());
        // Another start does not tell it again.
        core.recover_children();
        assert_eq!(saved(&core).0.len(), 1);
    }
}

#[test]
fn unread_turns_are_found_again_in_another_reading_of_the_history() {
    let turn = |n: usize, reply: &str| {
        let id = format!("t{n}");
        let end = ItemDraft::turn_end(&id, StopReason::EndTurn, None, None, None);
        [
            user(&format!("{id}-u"), Some(&id), "Go on"),
            assistant(&format!("{id}-a"), Some(&id), reply),
            end,
        ]
    };
    let mut summary = new_summary("claude", "child", "Child".into(), None);
    summary.parent = Some(ThreadParent::delegated("codex:parent".into()));
    let mut state = Timeline::new(summary);
    state.family.parent = Some("codex:parent".into());
    state.load_items([turn(1, "One"), turn(2, "Two")].concat());
    state.asks.unread = [1, 2].into();
    let stored = state.unread_turns();
    // The user wrote something during the first turn, and the agent stored that as two. Then Arco
    // ended in the middle of another turn.
    let mut again = Timeline::new(state.summary.clone());
    again.family.parent.clone_from(&state.family.parent);
    again.asks.stored = Some(stored);
    let half = turn(4, "Half")[..2].to_vec();
    let turns = [turn(1, "Half of one"), turn(2, "One"), turn(3, "Two")];
    again.load_items([turns.concat(), half].concat());
    again.recount();
    assert_eq!(again.asks.unread, [2, 3].into());
    // The same history gives the same numbers, also in a timeline that is built anew.
    state.clear_items();
    state.load_items([turn(1, "One"), turn(2, "Two")].concat());
    state.recount();
    assert_eq!(state.asks.unread, [1, 2].into());
}
