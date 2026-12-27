//! When a message of Arco sets a conversation to work, and when it waits for the user.
use super::*;

/// How many messages began a turn of the parent or joined one.
fn heard(world: &World) -> (usize, usize) {
    let count = |list: &Mutex<Vec<(String, String)>>| Pair::texts(list, "s1").len();
    (count(&world.sent), count(&world.steered))
}

/// What the file knows of the parent: whether children begin no turns in it, and how many they did.
fn rests(core: &Core) -> (bool, u32) {
    core.home.read_state(|state| {
        let parent = &state.threads["claude:s1"];
        (
            parent.children_quiet,
            parent.child_wakes.map_or(0, u32::from),
        )
    })
}

#[tokio::test]
async fn a_stopped_conversation_stays_stopped_after_it_left_the_memory() {
    let Pair {
        setup,
        parent,
        child,
        ..
    } = Pair::new().await;
    parent.interrupt().await.unwrap();
    idle(&parent).await;
    until(|| rests(&setup.core) == (true, 0)).await;
    // Its agent does nothing for half an hour, and nobody shows the conversation.
    leaves_memory(&setup.core, parent).await;
    setup.finish("s2", "Fine.");
    idle(&child).await;
    until(|| saved(&setup.core).0.len() == 1).await;
    tokio::time::sleep(QUIET * 2).await;
    assert_eq!(heard(&setup.world), (0, 0));
    // The user goes on, and the news joins that turn.
    let parent = setup.core.thread("claude:s1").await.unwrap();
    setup
        .world
        .turns
        .lock()
        .unwrap()
        .insert("s1".into(), "p2".into());
    parent.send(words("Go on"), None, None).await.unwrap();
    until(|| heard(&setup.world) == (1, 1)).await;
    until(|| rests(&setup.core) == (false, 0)).await;
}

#[tokio::test]
async fn how_often_children_woke_a_conversation_is_known_after_it_left_the_memory() {
    let setup = Setup::new();
    let patch = json!({"patch": {"childLimits": {"wakes": 1}}});
    let params = serde_json::from_value(patch).unwrap();
    setup.core.update_settings(params).await.unwrap();
    let parent = setup.parent("bypassPermissions").await.id;
    let pair = Pair::of(setup, &parent).await;
    pair.answers("s1", "p1", "I wait for it.");
    idle(&pair.parent).await;
    pair.answers("s2", "c1", "The tests run in the background.");
    until(|| pair.sent("s1").len() == 1).await;
    pair.read(json!({})).await;
    pair.answers("s1", "s1-sent-1", "I wait for the tests.");
    idle(&pair.parent).await;
    let Pair {
        setup,
        parent,
        child,
        ..
    } = pair;
    until(|| rests(&setup.core) == (false, 1)).await;
    leaves_memory(&setup.core, parent).await;
    setup.emit("s2", SessionEvent::Status(ThreadStatus::Running));
    setup.finish("s2", "They pass.");
    idle(&child).await;
    until(|| saved(&setup.core).0.len() == 1).await;
    tokio::time::sleep(QUIET * 2).await;
    assert_eq!(heard(&setup.world), (1, 0));
}

/// A stop in a conversation without children has nothing to keep, so it writes no file.
#[tokio::test]
async fn a_stop_writes_no_file_where_there_are_no_children() {
    let setup = Setup::new();
    let parent = setup.parent("bypassPermissions").await.id;
    let parent = setup.core.sessions.get(&parent).unwrap();
    parent.interrupt().await.unwrap();
    idle(&parent).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(parent.state.lock().unwrap().inbox.rests().0);
    assert_eq!(rests(&setup.core), (false, 0));
}

#[tokio::test]
async fn children_wake_a_conversation_again_once_its_queue_goes_on() {
    let pair = Pair::new().await;
    let queue = Some(ThreadSendMode::Queue);
    let sent = pair.parent.send(words("Then commit"), queue, None);
    sent.await.unwrap();
    pair.parent.interrupt().await.unwrap();
    idle(&pair.parent).await;
    pair.parent.resume_stopped().await.unwrap();
    until(|| pair.sent("s1") == ["Then commit"]).await;
    pair.answers("s1", "s1-sent-1", "Done. I wait for the review.");
    idle(&pair.parent).await;
    pair.answers("s2", "c1", "Fine.");
    until(|| pair.sent("s1").len() == 2).await;
}

#[tokio::test]
async fn stop_withdraws_a_parent_message_refused_after_it_left_the_inbox() {
    let pair = Pair::new().await;
    let world = &pair.setup.world;
    let receipts = Arc::new(tokio::sync::Semaphore::new(0));
    *world.receipts.lock().unwrap() = Some(receipts.clone());
    *world.slow_to_stop.lock().unwrap() = true;
    let queue = Some(ThreadSendMode::Queue);
    until(|| pair.child.state.lock().unwrap().active()).await;
    pair.child
        .send(words("User's next turn"), queue, None)
        .await
        .unwrap();
    world.refusals.lock().unwrap().push_back(ErrorCode::Busy);
    let send = pair.call(
        "arco_message_child",
        json!({"id":pair.id(),"text":"Before stop","wait":false}),
    );
    let stop = async {
        until(|| Arc::strong_count(&receipts) == 3).await;
        pair.child.interrupt().await.unwrap();
        receipts.add_permits(1);
    };
    let ((text, failed), ()) = tokio::join!(send, stop);
    assert!(failed && text.contains("Stopped before"), "{text}");
    pair.ends("s2", "c1", ThreadStatus::Idle);
    idle(&pair.child).await;
    assert!(pair.sent("s2").is_empty());
    assert!(pair.steered("s2").is_empty());
    {
        let state = pair.child.state.lock().unwrap();
        assert!(!state.inbox.has_words());
        assert_eq!(state.queue.len(), 1);
    }
    pair.message("After stop", json!({})).await;
    assert_eq!(pair.sent("s2"), ["After stop"]);
    assert_eq!(pair.child.state.lock().unwrap().queue.len(), 1);
}

/// A child was stopped, by its parent or by the user, and its parent goes on with it.
#[tokio::test]
async fn a_child_that_was_stopped_once_goes_on_for_its_parent() {
    for by_user in [false, true] {
        let pair = Pair::new().await;
        if by_user {
            pair.child.interrupt().await.unwrap();
        } else {
            let (text, failed) = pair.call("arco_stop_child", json!({"id": pair.id()})).await;
            assert!(!failed, "{text}");
        }
        idle(&pair.child).await;
        pair.message("Have it checked", json!({})).await;
        until(|| pair.sent("s2").len() == 1).await;
        pair.inner(ThreadStatus::Running);
        pair.answers("s2", "s2-sent-1", "I wait for my agent.");
        idle(&pair.child).await;
        // Its own agent wakes it, as before the stop.
        pair.inner(ThreadStatus::Idle);
        until(|| pair.sent("s2").len() == 2).await;
        pair.answers("s2", "s2-sent-2", "It found a bug.");
        idle(&pair.child).await;
        let result = pair.message("Which one?", json!({})).await;
        assert_eq!(
            result["message"], "started_new_turn",
            "by the user: {by_user}"
        );
        assert_eq!(pair.sent("s2")[2], "Which one?");
    }
}

/// What a parent writes and news do not wait for each other.
#[tokio::test]
async fn the_words_of_a_parent_pass_news_that_has_to_wait() {
    let inner = |result| ChildNews {
        child: "antigravity:inner".into(),
        turn: None,
        result,
        answered: None,
    };
    // The child writes a sentence that news does not cut short.
    let pair = Pair::new().await;
    pair.setup.world.writing.lock().unwrap().insert("s2".into());
    pair.child.post_news(inner(ChildTurnResult::Ended), false);
    tokio::time::sleep(QUIET).await;
    let result = pair.message("Only the title", json!({})).await;
    assert_eq!(result["message"], "joined_running_turn");
    assert_eq!(pair.steered("s2"), ["Only the title"]);
    // The user has stopped the child. The words begin the turn that the news joins.
    pair.child.interrupt().await.unwrap();
    idle(&pair.child).await;
    pair.setup.world.writing.lock().unwrap().clear();
    let turn = "s2-sent-1".to_owned();
    pair.setup
        .world
        .turns
        .lock()
        .unwrap()
        .insert("s2".into(), turn);
    let result = pair.message("And the tests", json!({})).await;
    assert_eq!(result["message"], "started_new_turn");
    assert_eq!(pair.sent("s2"), ["And the tests"]);
    until(|| pair.steered("s2").len() == 2).await;
}

#[tokio::test]
async fn news_is_tried_again_when_the_history_could_not_be_read() {
    let pair = Pair::new().await;
    pair.answers("s1", "p1", "I wait for it.");
    idle(&pair.parent).await;
    pair.parent.state.lock().unwrap().paged_history = true;
    *pair.setup.world.fails_to_read.lock().unwrap() = true;
    pair.answers("s2", "c1", "Fine.");
    let log = pair.setup.core.home.root().join("logs/core.log");
    let logged = || {
        let log = std::fs::read_to_string(&log).unwrap_or_default();
        log.matches("database is locked").count()
    };
    until(|| logged() == 1).await;
    *pair.setup.world.fails_to_read.lock().unwrap() = false;
    until(|| pair.sent("s1").len() == 1).await;
    assert_eq!(logged(), 1);
}

#[tokio::test]
async fn news_goes_on_once_the_user_has_taken_their_message_back() {
    let pair = Pair::new().await;
    let queue = Some(ThreadSendMode::Queue);
    let sent = pair.parent.send(words("Then commit"), queue, None);
    sent.await.unwrap();
    pair.setup.world.turns.lock().unwrap().remove("s1");
    let error = Some("connection lost".into());
    pair.setup.emit("s1", SessionEvent::Closed { error });
    until(|| pair.parent.session().is_none()).await;
    pair.answers("s2", "c1", "Fine.");
    idle(&pair.child).await;
    tokio::time::sleep(QUIET).await;
    assert!(pair.sent("s1").is_empty());
    let id = pair.parent.state.lock().unwrap().queue[0].id.clone();
    assert!(pair.parent.cancel_queued(&id).await.unwrap());
    until(|| pair.sent("s1").len() == 1).await;
}

/// The user agreed that everything stops for an update. That a child was stopped by that sets
/// nothing to work, whether or not its parent is in memory.
#[tokio::test]
async fn nothing_begins_once_everything_was_stopped_for_an_update() {
    for in_memory in [true, false] {
        let pair = Pair::new().await;
        pair.answers("s1", "p1", "I wait for it.");
        idle(&pair.parent).await;
        let Pair {
            setup,
            parent,
            child,
            ..
        } = pair;
        let parent = if in_memory {
            Some(parent)
        } else {
            leaves_memory(&setup.core, parent).await;
            None
        };
        assert!(child.state.lock().unwrap().active());
        setup.core.prepare_for_update().await;
        assert!(child.session().is_none());
        until(|| saved(&setup.core).0.len() == 1).await;
        tokio::time::sleep(QUIET * 2).await;
        assert_eq!(heard(&setup.world), (0, 0), "in memory: {in_memory}");
        // There was no update after all, and the user goes on.
        drop(parent);
        let parent = setup.core.thread("claude:s1").await.unwrap();
        setup
            .world
            .turns
            .lock()
            .unwrap()
            .insert("s1".into(), "p2".into());
        parent.send(words("Go on"), None, None).await.unwrap();
        until(|| heard(&setup.world) == (1, 1)).await;
        assert!(!setup.core.keeps_messages());
    }
}

/// The agent accepted news and never read it. It comes back, whatever it is about.
#[tokio::test]
async fn news_that_was_never_read_is_not_lost() {
    let about = |child: &str, result| ChildNews {
        child: child.into(),
        turn: None,
        result,
        answered: None,
    };
    let start = about("starting:0011aabb", ChildTurnResult::Failed);
    let own = about("claude:inner", ChildTurnResult::Ended);
    for (extra, with_child) in [(start, false), (own, true)] {
        let pair = Pair::new().await;
        pair.permission("s1", "p1", false).await;
        if with_child {
            pair.answers("s2", "c1", "Fine.");
        }
        pair.parent.post_news(extra, false);
        let count = 1 + usize::from(with_child);
        let news = || pair.parent.state.lock().unwrap().inbox.news();
        until(|| news().len() == count).await;
        tokio::time::sleep(QUIET).await;
        pair.permission("s1", "p1", true).await;
        let joined = |count| Pair::sources(&pair.parent).len() == count && news().is_empty();
        until(|| joined(1)).await;
        // Several messages can wait there for the next step.
        let second = about("claude:second", ChildTurnResult::Ended);
        pair.parent.post_news(second, false);
        until(|| joined(2)).await;
        pair.parent.interrupt().await.unwrap();
        for item in ["s1-joined-1", "s1-joined-2"] {
            let item_id = item.into();
            pair.setup.emit("s1", SessionEvent::Unread { item_id });
        }
        let count = count + 1;
        until(|| news().len() == count).await;
        // The user has stopped this conversation, so the news joins their next turn.
        tokio::time::sleep(QUIET * 2).await;
        assert_eq!(heard(&pair.setup.world), (0, 2));
        let turns = &pair.setup.world.turns;
        turns.lock().unwrap().insert("s1".into(), "p2".into());
        pair.parent.send(words("Go on"), None, None).await.unwrap();
        until(|| heard(&pair.setup.world) == (1, 3) && joined(3)).await;
        let Some(MessageSource::Arco { children }) = Pair::sources(&pair.parent).pop() else {
            panic!()
        };
        assert_eq!(children.len(), count, "{children:?}");
    }
}

/// An agent can say that it has a message and right after that that it never read it, as Pi does.
/// Nobody has stopped the conversation, so the news begins the next turn.
#[tokio::test]
async fn news_that_came_too_late_for_a_turn_begins_the_next_one() {
    let pair = Pair::new().await;
    *pair.setup.world.drops_at_once.lock().unwrap() = true;
    pair.answers("s2", "c1", "Fine.");
    until(|| pair.steered("s1").len() == 1).await;
    pair.answers("s1", "p1", "I wait for the review.");
    until(|| pair.sent("s1").len() == 1).await;
    assert_eq!(pair.sent("s1"), pair.steered("s1"));
}

/// AGY confirms a message for the running turn only with its next step. The user goes on meanwhile
/// as they like, and so does the parent of a child.
#[tokio::test]
async fn nobody_waits_until_an_agent_has_confirmed_a_message_of_arco() {
    let pair = Pair::new().await;
    let receipts = Arc::new(tokio::sync::Semaphore::new(0));
    *pair.setup.world.receipts.lock().unwrap() = Some(receipts);
    // The child does not confirm what its parent writes, and the parent stops it for something else.
    let first = tokio::time::timeout(
        Duration::from_secs(20),
        pair.message("Look at the licence", json!({})),
    );
    first.await.unwrap();
    let limit = Duration::from_secs(5);
    let read = tokio::time::timeout(limit, pair.read(json!({}))).await;
    assert_eq!(read.unwrap()["status"], "running");
    let stop = pair.call("arco_stop_child", json!({"id": pair.id()}));
    let (text, failed) = tokio::time::timeout(limit * 2, stop).await.unwrap();
    assert!(!failed, "{text}");
    drop(pair);

    let pair = Pair::new().await;
    let receipts = Arc::new(tokio::sync::Semaphore::new(0));
    *pair.setup.world.receipts.lock().unwrap() = Some(receipts.clone());
    pair.answers("s2", "c1", "Fine.");
    let sending = || pair.parent.state.lock().unwrap().inbox.news().len() == 1;
    until(sending).await;
    tokio::time::sleep(QUIET).await;
    let queue = Some(ThreadSendMode::Queue);
    let sent = pair.parent.send(words("Then commit"), queue, None);
    assert!(tokio::time::timeout(limit, sent).await.unwrap().unwrap());
    let free = tokio::time::timeout(limit, pair.parent.operations.lock()).await;
    drop(free.unwrap());
    // The receipt comes late. The message arrived once, and the news is over with it.
    assert!(pair.steered("s1").is_empty());
    receipts.add_permits(1);
    until(|| pair.steered("s1").len() == 1).await;
    until(|| Pair::sources(&pair.parent) == [pair.turn(1)]).await;
    until(|| !sending()).await;
    let stop = pair.parent.interrupt();
    tokio::time::timeout(limit, stop).await.unwrap().unwrap();
    tokio::time::sleep(QUIET * 2).await;
    assert_eq!(heard(&pair.setup.world), (0, 1));
}

/// A Stop of a paired device names the turn that it saw.
#[tokio::test]
async fn a_stop_for_an_earlier_turn_changes_nothing() {
    let pair = Pair::new().await;
    pair.permission("s2", "c1", false).await;
    let result = pair.message("Look at the licence too", json!({})).await;
    assert_eq!(result["message"], "waiting");
    let stale = arco_proto::rpc::RelayInterruptParams {
        thread_id: pair.id(),
        incarnation: "gone".into(),
        turn_id: "earlier".into(),
    };
    let error = pair.child.interrupt_relay(stale).await.unwrap_err();
    assert_eq!(error.message, "Stale turn");
    {
        let state = pair.child.state.lock().unwrap();
        assert!(state.inbox.has_words() && !state.inbox.rests().0);
    }
    pair.permission("s2", "c1", true).await;
    until(|| pair.steered("s2") == ["Look at the licence too"]).await;
}

/// The user has gone on with another agent. What the children of the first one did is for that one,
/// so it waits there, and the user hears of it where they are.
#[tokio::test]
async fn what_a_child_did_waits_for_the_agent_that_started_it() {
    let setup = Setup::new();
    let parent = setup.parent("bypassPermissions").await.id;
    setup.finish("s1", "What next?");
    let thread = setup.core.sessions.get(&parent).unwrap();
    idle(&thread).await;
    let policy = arco_proto::conversation::Policy {
        thread_id: parent.clone(),
        limit: Some(100_000_000),
        warning: None,
        reset: false,
    };
    setup.core.set_policy(policy).await.unwrap();
    let key = || Some(("window".into(), crate::home::secret(4).unwrap()));
    thread.send(words("Review it"), None, key()).await.unwrap();
    let pair = Pair::of(setup, &parent).await;
    pair.answers("s1", "p1", "I wait for it.");
    idle(&pair.parent).await;
    let project = pair.setup.project.path().to_string_lossy().into_owned();
    let other = new_summary("pi", "other", "Plan the release".into(), Some(project));
    pair.setup.core.store.attached(&other, "").unwrap();
    let moves = |to: &str| {
        let path = pair.setup.core.home.root().join("conversations.sqlite3");
        let db = rusqlite::Connection::open(path).unwrap();
        db.busy_timeout(Duration::from_secs(5)).unwrap();
        let root = "(SELECT root FROM member WHERE thread='claude:s1')";
        db.execute(
            &format!("INSERT OR IGNORE INTO member SELECT 'pi:other',{root},'pi'"),
            [],
        )
        .unwrap();
        let changed = db.execute(
            &format!("UPDATE route SET active=?1 WHERE root={root}"),
            [to],
        );
        assert_eq!(changed.unwrap(), 1);
    };
    moves("pi:other");
    pair.answers("s2", "c1", "Fine.");
    let shown = || {
        let thread = pair.setup.core.sessions.get("pi:other")?;
        let state = thread.state.lock().unwrap();
        let notice = |item: &Item| match &item.kind {
            ItemKind::Notice { text, .. } => Some(text.clone()),
            _ => None,
        };
        Some(state.items.iter().filter_map(notice).collect::<Vec<_>>())
    };
    until(|| shown().is_some_and(|notices| !notices.is_empty())).await;
    let notices = shown().unwrap();
    assert!(
        notices.len() == 1 && notices[0].contains("Review"),
        "{notices:?}"
    );
    tokio::time::sleep(QUIET * 3).await;
    assert_eq!(shown().unwrap().len(), 1);
    let sent = pair.sent("s1").len();
    {
        // It does not try again and again, and nothing keeps the conversation in memory.
        let state = pair.parent.state.lock().unwrap();
        assert!(!state.inbox.goes_on() && state.inbox.news().len() == 1);
    }
    until(|| saved(&pair.setup.core).0.len() == 1).await;
    // The conversation is back, and its next turn takes the news along.
    moves("claude:s1");
    let turns = &pair.setup.world.turns;
    turns.lock().unwrap().insert("s1".into(), "p2".into());
    pair.parent.send(words("Go on"), None, key()).await.unwrap();
    until(|| pair.steered("s1").len() == 1).await;
    assert_eq!(pair.sent("s1").len(), sent + 1);
}
