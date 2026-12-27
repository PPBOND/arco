//! Which turns of a child its parent hears of, and that it hears of each of them once.
use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

impl Pair {
    /// The child goes on by itself, as Claude does when a command in the background is done.
    async fn goes_on(&self, turn: &str, text: &str) {
        let before = self.child.state.lock().unwrap().ended_turns();
        self.works("s2", turn);
        self.answers("s2", turn, text);
        let over = || {
            let state = self.child.state.lock().unwrap();
            !state.active() && state.ended_turns() == before + 1
        };
        until(over).await;
    }
}

#[tokio::test]
async fn a_turn_that_the_child_went_on_with_is_told_once() {
    let pair = Pair::new().await;
    pair.answers("s2", "c1", "The tests run in the background.");
    until(|| pair.steered("s1").len() == 1).await;
    assert_eq!(pair.read(json!({})).await["turn"], 1);
    // It wakes up and has nothing to say.
    pair.works("s2", "empty");
    pair.ends("s2", "empty", ThreadStatus::Idle);
    until(|| pair.child.state.lock().unwrap().ended_turns() == 2).await;
    pair.goes_on("own", "They fail.").await;
    until(|| pair.steered("s1").len() == 2).await;
    until(|| Pair::sources(&pair.parent).len() == 2).await;
    assert_eq!(Pair::sources(&pair.parent), [pair.turn(1), pair.turn(3)]);
    assert_eq!(pair.unread(), [3]);
    let read = pair.read(json!({})).await;
    assert_eq!(
        (&read["reply"], &read["turn"]),
        (&json!("They fail."), &json!(3))
    );
    // The usage of the turn comes later, and the agent says once more that it is idle.
    let usage = ItemDraft::turn_end(
        "own",
        StopReason::EndTurn,
        None,
        None,
        Some(Default::default()),
    );
    pair.setup.emit("s2", SessionEvent::Item(usage));
    pair.setup
        .emit("s2", SessionEvent::Status(ThreadStatus::Idle));
    tokio::time::sleep(QUIET * 2).await;
    assert_eq!(pair.steered("s1").len(), 2);
    assert!(pair.unread().is_empty());
}

#[tokio::test]
async fn a_turn_that_an_agent_of_the_child_set_off_is_told() {
    let pair = Pair::new().await;
    pair.inner(ThreadStatus::Running);
    pair.answers("s2", "c1", "I wait for my agent.");
    until(|| pair.steered("s1").len() == 1).await;
    pair.read(json!({})).await;
    pair.inner(ThreadStatus::Idle);
    until(|| pair.sent("s2").len() == 1).await;
    pair.answers("s2", "s2-sent-1", "My agent found a bug.");
    until(|| pair.steered("s1").len() == 2).await;
    until(|| Pair::sources(&pair.parent).len() == 2).await;
    assert_eq!(Pair::sources(&pair.parent), [pair.turn(1), pair.turn(2)]);
}

/// Whose turn one is that nobody asked for depends on the turn before it.
#[tokio::test]
async fn what_the_child_goes_on_with_for_the_user_is_no_news_for_its_parent() {
    let pair = Pair::new().await;
    pair.answers("s2", "c1", "Fine.");
    until(|| pair.steered("s1").len() == 1).await;
    pair.read(json!({})).await;
    let asks = words("And the tests? They take a while");
    pair.child.send(asks, None, None).await.unwrap();
    until(|| pair.sent("s2").len() == 1).await;
    pair.inner(ThreadStatus::Running);
    pair.answers("s2", "s2-sent-1", "They run.");
    idle(&pair.child).await;
    pair.goes_on("own", "They fail.").await;
    // An agent that it started for the user wakes it as well.
    pair.inner(ThreadStatus::Idle);
    until(|| pair.sent("s2").len() == 2).await;
    pair.answers("s2", "s2-sent-2", "It is the parser.");
    idle(&pair.child).await;
    tokio::time::sleep(QUIET * 2).await;
    assert_eq!(pair.steered("s1").len(), 1);
    assert!(pair.unread().is_empty());
    let last = pair.child.state.lock().unwrap().summary.last_turn.clone();
    assert!(last.unwrap().for_user, "the user hears of it");
}

/// The parent has been told of a turn and has yet to read it when the child goes on by itself.
#[tokio::test]
async fn a_parent_that_has_yet_to_read_a_turn_gets_no_message_about_the_next_one() {
    for reads in [true, false] {
        let pair = Pair::new().await;
        pair.answers("s2", "c1", "The tests run in the background.");
        until(|| pair.steered("s1").len() == 1).await;
        pair.goes_on("own", "They fail.").await;
        pair.goes_on("more", "It is the parser.").await;
        tokio::time::sleep(QUIET).await;
        assert_eq!(pair.steered("s1").len(), 1);
        let news = pair.parent.state.lock().unwrap().inbox.news();
        assert_eq!(news.len(), 1, "the latest is kept");
        assert_eq!(news[0].turn, Some(3));
        if reads {
            let read = pair.read(json!({})).await;
            assert_eq!(read["turn"], 1);
            let others = &read["unread_turns"];
            assert_eq!(*others, json!([2, 3]), "the answer tells of them");
        }
        pair.answers("s1", "p1", "Done.");
        if reads {
            idle(&pair.parent).await;
            tokio::time::sleep(QUIET * 2).await;
            assert!(pair.sent("s1").is_empty());
        } else {
            until(|| pair.sent("s1").len() == 1).await;
            let news = pair.sent("s1").concat();
            assert!(news.contains('3') && !news.contains('\n'), "{news}");
        }
        assert_eq!(pair.steered("s1").len(), 1);
    }
}

/// News that waited for the next turn of the parent is not needed any more either.
#[tokio::test]
async fn what_an_answer_has_told_of_gets_no_message_later() {
    let pair = Pair::new().await;
    pair.answers("s2", "c1", "The tests run in the background.");
    until(|| pair.steered("s1").len() == 1).await;
    pair.parent.interrupt().await.unwrap();
    idle(&pair.parent).await;
    pair.goes_on("own", "They fail.").await;
    let waits = || pair.parent.state.lock().unwrap().inbox.news().len();
    until(|| waits() == 1).await;
    // The agent writes a sentence that news does not cut short, and then looks by itself.
    let writing = &pair.setup.world.writing;
    writing.lock().unwrap().insert("s1".into());
    let asks = words("What does the review say?");
    pair.parent.send(asks, None, None).await.unwrap();
    pair.works("s1", "s1-sent-1");
    tokio::time::sleep(QUIET).await;
    assert_eq!(waits(), 1);
    let read = pair.read(json!({})).await;
    assert_eq!(read["unread_turns"], json!([2]));
    assert_eq!(waits(), 0);
    writing.lock().unwrap().clear();
    pair.answers("s1", "s1-sent-1", "The tests fail.");
    idle(&pair.parent).await;
    tokio::time::sleep(QUIET * 2).await;
    assert_eq!((pair.sent("s1").len(), pair.steered("s1").len()), (1, 1));
}

/// A child can go on by itself for as long as it likes, for example each time that a file changes.
#[test]
fn turns_that_nobody_reads_do_not_pile_up() {
    let mut summary = new_summary("claude", "child", "Child".into(), None);
    summary.parent = Some(ThreadParent::delegated("codex:parent".into()));
    let mut state = Timeline::new(summary);
    state.family.parent = Some("codex:parent".into());
    state.asks.seen = Some(0);
    for turn in 0..200 {
        let id = turn.to_string();
        state.item(assistant(
            &[&id, "-reply"].concat(),
            Some(&id),
            "It changed.",
        ));
        state.item(ended(&id));
        let turns = state.turns();
        let news = state.settle_own_turns(crate::sessions::child_reports::Look::TurnEnd, &turns);
        // The first turn is the task, which the parent asked for.
        assert_eq!(news.len(), usize::from(turn > 0));
    }
    assert_eq!(state.asks.unread.len(), 64);
    assert_eq!(state.asks.unread.last(), Some(&200));
}

/// Two turns that ended before a message could go out are in the same one.
#[tokio::test]
async fn what_ends_before_a_message_goes_out_is_in_that_message() {
    let pair = Pair::new().await;
    pair.permission("s1", "p1", false).await;
    pair.answers("s2", "c1", "The tests run in the background.");
    idle(&pair.child).await;
    pair.goes_on("own", "They fail.").await;
    let news = || pair.parent.state.lock().unwrap().inbox.news().len();
    until(|| news() == 2).await;
    tokio::time::sleep(QUIET).await;
    pair.permission("s1", "p1", true).await;
    until(|| pair.steered("s1").len() == 1).await;
    until(|| news() == 0).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(pair.steered("s1").len(), 1);
}

/// The call that ends a turn says how it ended, also of one that the parent had not asked for.
#[tokio::test]
async fn a_turn_that_the_parent_ends_is_in_the_answer_only() {
    let pair = Pair::new().await;
    pair.answers("s2", "c1", "The tests run in the background.");
    until(|| pair.steered("s1").len() == 1).await;
    pair.read(json!({})).await;
    pair.works("s2", "own");
    pair.says("s2", "own", "own-part", "They have");
    until(|| pair.child.state.lock().unwrap().active()).await;
    let (text, failed) = pair.call("arco_stop_child", json!({"id": pair.id()})).await;
    assert!(!failed, "{text}");
    let report = report(&text);
    assert_eq!(
        (&report["status"], &report["turn"]),
        (&json!("stopped"), &json!(2))
    );
    tokio::time::sleep(QUIET * 2).await;
    assert_eq!(pair.steered("s1").len(), 1);
    assert!(pair.unread().is_empty());
}

#[tokio::test]
async fn an_autonomous_turn_is_news_only_if_the_stop_was_refused() {
    for (end_first, refused, replace, read) in [
        (true, true, false, false),
        (false, true, false, false),
        (true, false, false, false),
        (true, true, true, false),
        (true, true, false, true),
        (true, true, true, true),
    ] {
        let pair = Pair::new().await;
        pair.answers("s2", "c1", "I will check the build.");
        until(|| pair.unread() == [1]).await;
        pair.read(json!({})).await;
        pair.works("s2", "own");
        pair.says("s2", "own", "progress", "It passed.");
        until(|| {
            pair.child
                .state
                .lock()
                .unwrap()
                .by_id
                .contains_key("progress")
        })
        .await;
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let world = &pair.setup.world;
        *world.stop_receipt.lock().unwrap() = Some(gate.clone());
        *world.fails_to_stop.lock().unwrap() = refused;
        *world.slow_to_stop.lock().unwrap() = true;
        let (tool, args) = if replace {
            (
                "arco_message_child",
                json!({"id":pair.id(),"text":"Instead","interrupt":true}),
            )
        } else {
            ("arco_stop_child", json!({"id":pair.id()}))
        };
        let release = async {
            until(|| world.stop_receipt.lock().unwrap().is_none()).await;
            if end_first {
                pair.ends("s2", "own", ThreadStatus::Idle);
                idle(&pair.child).await;
                assert!(pair.unread().is_empty());
                if read {
                    let answer = pair.read(json!({"turn":2,"wait":true})).await;
                    assert_eq!(answer["reply"], "It passed.");
                }
            }
            gate.add_permits(1);
        };
        let ((text, failed), ()) = tokio::join!(pair.call(tool, args), release);
        assert_eq!(failed, refused, "{text}");
        if !end_first {
            pair.ends("s2", "own", ThreadStatus::Idle);
        }
        if refused && !read {
            until(|| pair.unread() == [2]).await;
            until(|| Pair::sources(&pair.parent).contains(&pair.turn(2))).await;
        } else {
            assert!(pair.unread().is_empty());
            assert!(pair.parent.state.lock().unwrap().inbox.news().is_empty());
        }
    }
}

#[tokio::test]
async fn a_requested_turn_waits_for_the_stop_receipt_before_notifying() {
    for (refused, waiter) in [(false, false), (true, false), (true, true)] {
        let pair = Pair::new().await;
        until(|| pair.child.state.lock().unwrap().active()).await;
        let world = &pair.setup.world;
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        *world.stop_receipt.lock().unwrap() = Some(gate.clone());
        *world.fails_to_stop.lock().unwrap() = refused;
        *world.slow_to_stop.lock().unwrap() = true;
        let release = async {
            until(|| world.stop_receipt.lock().unwrap().is_none()).await;
            let end = async {
                if waiter {
                    until(|| Arc::strong_count(&pair.child.state.lock().unwrap().asks.changed) > 1)
                        .await;
                }
                pair.answers("s2", "c1", "Done.");
                idle(&pair.child).await;
            };
            if waiter {
                let (answer, ()) = tokio::join!(pair.read(json!({"wait":true})), end);
                assert_eq!(answer["reply"], "Done.");
            } else {
                end.await;
            }
            assert!(pair.parent.state.lock().unwrap().inbox.news().is_empty());
            assert!(pair.steered("s1").is_empty());
            gate.add_permits(1);
        };
        let stop = pair.call("arco_stop_child", json!({"id":pair.id()}));
        let ((text, failed), ()) = tokio::join!(stop, release);
        assert_eq!(failed, refused, "{text}");
        if !refused {
            assert_eq!(report(&text)["reply"], "Done.");
        }
        if refused && !waiter {
            until(|| Pair::sources(&pair.parent) == [pair.turn(1)]).await;
            assert_eq!(pair.unread(), [1]);
        } else {
            assert!(pair.unread().is_empty());
            assert!(pair.parent.state.lock().unwrap().inbox.news().is_empty());
            assert!(pair.steered("s1").is_empty());
        }
    }
}

#[tokio::test]
async fn overlapping_stops_notify_only_after_all_refuse() {
    use crate::sessions::child_reports::Look;
    for (first, second) in [(true, false), (false, true), (false, false)] {
        let pair = Pair::new().await;
        until(|| pair.child.state.lock().unwrap().active()).await;
        let turn = {
            let mut state = pair.child.state.lock().unwrap();
            let turn = state.begin_parent_stop().unwrap();
            assert_eq!(state.begin_parent_stop(), Some(turn));
            turn
        };
        pair.answers("s2", "c1", "Done.");
        until(|| pair.unread() == [turn]).await;
        let receipt = |taken| {
            pair.child
                .state
                .lock()
                .unwrap()
                .finish_parent_stop(turn, taken);
            pair.child.settle_asks(Look::Event);
        };
        receipt(first);
        assert!(pair.parent.state.lock().unwrap().inbox.news().is_empty());
        receipt(second);
        pair.child.settle_asks(Look::Event);
        if first || second {
            assert!(pair.parent.state.lock().unwrap().inbox.news().is_empty());
        } else {
            until(|| Pair::sources(&pair.parent) == [pair.turn(turn)]).await;
            until(|| pair.parent.state.lock().unwrap().inbox.news().is_empty()).await;
            pair.child.settle_asks(Look::Event);
            assert!(pair.parent.state.lock().unwrap().inbox.news().is_empty());
        }
    }
}

/// A child counts its turns anew when its history is read again. Claude keeps a turn that it began
/// by itself with the one before, and AGY one that was stopped with the one after. A rollback takes
/// turns away.
#[tokio::test]
async fn a_turn_with_the_number_of_an_earlier_one_is_told() {
    for rolled_back in [false, true] {
        let pair = Pair::new().await;
        pair.answers("s2", "c1", "The first answer");
        until(|| pair.steered("s1").len() == 1).await;
        pair.read(json!({})).await;
        pair.message("Go on", json!({})).await;
        until(|| pair.sent("s2").len() == 1).await;
        pair.answers("s2", "s2-sent-1", "The second answer");
        until(|| pair.steered("s1").len() == 2).await;
        assert_eq!(pair.read(json!({})).await["turn"], 2);
        let kept = vec![
            user("prompt", Some("c1"), "Read it"),
            assistant("c1-reply", Some("c1"), "The first answer"),
            assistant("c2-reply", Some("c1"), "The second answer"),
            ended("c1"),
        ];
        let pair = if rolled_back {
            let mut state = pair.child.state.lock().unwrap();
            state.clear_items();
            state.load_items(kept[..2].iter().cloned().chain([ended("c1")]).collect());
            state.update_status();
            drop(state);
            pair
        } else {
            pair.read_again(kept).await
        };
        assert_eq!(pair.child.state.lock().unwrap().ended_turns(), 1);
        pair.message("Another way, please", json!({})).await;
        until(|| pair.sent("s2").len() == 2).await;
        pair.answers("s2", "s2-sent-2", "Done another way");
        until(|| pair.steered("s1").len() == 3).await;
        let news = pair.steered("s1");
        assert!(
            news[2].contains('2'),
            "rolled back: {rolled_back}, {news:?}"
        );
        assert_eq!(pair.read(json!({})).await["reply"], "Done another way");
    }
}

/// Arco can be closed right after a message went out, or right before that. The state file holds the
/// same in both cases, and the history of the parent tells them apart.
#[tokio::test]
async fn news_from_the_file_goes_out_unless_the_agent_has_it() {
    for (sent_after, times) in [(None, 1), (Some(5_000), 0), (Some(-60_000), 1)] {
        let pair = Pair::new().await;
        pair.permission("s1", "p1", false).await;
        pair.answers("s2", "c1", "Fine.");
        until(|| {
            let (news, child) = saved(&pair.setup.core);
            news.len() == 1 && child.unread.len() == 1
        })
        .await;
        let at = pair.setup.core.home.read_state(|state| {
            let news = &state.threads["claude:s1"].child_news;
            news[0].at.unwrap()
        });
        let (core, world, _home) = restart(pair, true).await;
        if let Some(after) = sent_after {
            // The child can have had another first turn, of which the parent was told before.
            let text = "Arco: the child session \"Review\" (antigravity:s2) has ended turn 1. \
                Read its reply with arco_read_child.";
            let mut told = user("told", Some("p1"), text);
            told.ts = Some(at + after);
            let kept = vec![
                user("task", Some("p1"), "Have it reviewed"),
                told,
                ended("p1"),
            ];
            world.histories.lock().unwrap().insert("s1".into(), kept);
        }
        let parent = core.thread("claude:s1").await.unwrap();
        world.turns.lock().unwrap().insert("s1".into(), "p2".into());
        parent.send(words("Go on"), None, None).await.unwrap();
        if times == 1 {
            until(|| world.steered.lock().unwrap().len() == 1).await;
        } else {
            until(|| saved(&core).0.is_empty()).await;
        }
        tokio::time::sleep(QUIET).await;
        let steered = world.steered.lock().unwrap().clone();
        assert_eq!(steered.len(), times, "{sent_after:?} {steered:?}");
    }
}

/// A tool of an agent is a request to Arco's server, and its client can hang up. What was asked for
/// goes on. Nobody has read the answer then, so the parent is told.
#[tokio::test]
async fn an_answer_that_nobody_takes_is_told() {
    let pair = Pair::new().await;
    let server = crate::server::Server::bind(pair.setup.core.clone(), None);
    let server = server.await.unwrap();
    let address = server.address();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let served = tokio::spawn(server.serve(async move {
        let _ = stopped.await;
    }));
    let token = pair.setup.world.servers.lock().unwrap()["s1"].token.clone();
    let ask = async |arguments: Value| {
        pair.setup
            .calls("s1", &arguments.to_string(), "arco_read_child");
        let call = json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
            "params":{"name":"arco_read_child","arguments":arguments}});
        let body = call.to_string();
        let head = format!(
            "POST /api/child-tools HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
        client.write_all(head.as_bytes()).await.unwrap();
        client.write_all(body.as_bytes()).await.unwrap();
        // The call waits by now.
        let asked = || {
            let state = pair.child.state.lock().unwrap();
            Arc::strong_count(&state.asks.changed) > 1
        };
        until(asked).await;
        client
    };
    let client = ask(json!({"id": pair.id(), "wait": true})).await;
    drop(client);
    let left = || {
        let state = pair.child.state.lock().unwrap();
        Arc::strong_count(&state.asks.changed) == 1
    };
    until(left).await;
    pair.answers("s2", "c1", "Fine.");
    until(|| pair.steered("s1").len() == 1).await;
    assert_eq!(pair.unread(), [1]);
    pair.read(json!({})).await;

    // Somebody who stays gets the answer, and no message about it.
    pair.message("Go on", json!({})).await;
    until(|| pair.sent("s2").len() == 1).await;
    let mut client = ask(json!({"id": pair.id(), "wait": true})).await;
    pair.answers("s2", "s2-sent-1", "Fine again.");
    let mut reply = String::new();
    while !reply.contains("Fine again.") {
        let mut part = vec![0; 4096];
        let read = client.read(&mut part);
        let read = tokio::time::timeout(Duration::from_secs(5), read).await;
        let count = read.unwrap().unwrap();
        assert!(count > 0, "{reply}");
        reply.push_str(&String::from_utf8_lossy(&part[..count]));
    }
    idle(&pair.child).await;
    tokio::time::sleep(QUIET * 2).await;
    assert_eq!(pair.steered("s1").len(), 1);
    drop(client);
    // A later read has its own request for a notification if the connection closes.
    pair.message("One more", json!({"report": false})).await;
    until(|| pair.sent("s2").len() == 2).await;
    let client = ask(json!({"id": pair.id(), "wait": true})).await;
    drop(client);
    until(left).await;
    pair.answers("s2", "s2-sent-2", "Last answer");
    until(|| pair.steered("s1").len() == 2).await;
    assert_eq!(pair.unread(), [3]);
    drop(stop);
    let _ = tokio::time::timeout(Duration::from_secs(10), served).await;
}

#[tokio::test]
async fn waiting_for_a_silent_turn_survives_disconnect_and_crash() {
    let pair = Pair::new().await;
    pair.answers("s2", "c1", "Initial answer");
    until(|| pair.unread() == [1]).await;
    pair.read(json!({})).await;
    pair.message("Keep going", json!({"report":false})).await;
    until(|| {
        let record = saved(&pair.setup.core).1;
        record.from_parent.len() >= 2 && !record.asked
    })
    .await;
    pair.setup.calls("s1", "watch", "arco_read_child");
    let token = pair.setup.world.servers.lock().unwrap()["s1"].token.clone();
    let grant = pair.setup.core.child_tools.find(&token).unwrap();
    let call = json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":
        {"name":"arco_read_child","arguments":{"id":pair.id(),"wait":true}}});
    let (client, waits) = tokio::sync::watch::channel(());
    let core = pair.setup.core.clone();
    let reading = tokio::spawn(async move { core.answer_child_client(&grant, call, waits).await });
    until(|| saved(&pair.setup.core).1.asked).await;
    drop(client);
    reading.await.unwrap();
    let (core, _, _home) = restart(pair, false).await;
    let (news, record) = saved(&core);
    assert!(!record.asked);
    assert_eq!(news.len(), 1);
    assert_eq!(news[0].result, ChildTurnResult::Stopped);
}

/// The client gives up while the child is still being started. The child starts all the same.
#[tokio::test]
async fn a_child_whose_caller_hung_up_starts_and_is_told_of() {
    let setup = Setup::new();
    let parent = setup.parent("bypassPermissions").await.id;
    let parent = setup.core.sessions.get(&parent).unwrap();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    *setup.world.gate.lock().unwrap() = Some(gate.clone());
    setup.calls("s1", "start", "arco_start_child");
    let token = setup.world.servers.lock().unwrap()["s1"].token.clone();
    let grant = setup.core.child_tools.find(&token).unwrap();
    let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":
        {"name":"arco_start_child","arguments":
            {"title":"Review","prompt":"Read it","agent":"agy","wait":true}}});
    let (client, waits) = tokio::sync::watch::channel(());
    let core = setup.core.clone();
    let answer = tokio::spawn(async move { core.answer_child_client(&grant, call, waits).await });
    until(|| setup.world.started.lock().unwrap().len() == 2).await;
    drop(client);
    gate.add_permits(1);
    answer.await.unwrap();
    let child = setup.core.sessions.get("antigravity:s2").unwrap();
    setup
        .world
        .turns
        .lock()
        .unwrap()
        .insert("s1".into(), "p1".into());
    setup.finish("s2", "Fine.");
    idle(&child).await;
    until(|| Pair::texts(&setup.world.steered, "s1").len() == 1).await;
    assert_eq!(child.state.lock().unwrap().asks.unread, [1].into());
    assert!(parent.state.lock().unwrap().active());
}

/// A stop can fail. The turn goes on then, and the parent still waits for its end.
#[tokio::test]
async fn a_turn_that_could_not_be_ended_is_still_told() {
    let pair = Pair::new().await;
    *pair.setup.world.fails_to_stop.lock().unwrap() = true;
    let first = json!({"id": pair.id(), "text": "First this", "wait": false, "interrupt": true});
    let (text, failed) = pair.call("arco_message_child", first).await;
    assert!(failed, "{text}");
    assert!(pair.child.state.lock().unwrap().relay.turn.is_some());
    pair.answers("s2", "c1", "The answer to the task");
    until(|| pair.steered("s1").len() == 1).await;
    until(|| Pair::sources(&pair.parent).len() == 1).await;
    assert_eq!(Pair::sources(&pair.parent), [pair.turn(1)]);
}

/// The tool server asks for `wait`, but a model can leave it out. Only a conversation of Codex with
/// the definition from before that waits for an answer then.
#[tokio::test]
async fn a_call_without_wait_does_not_wait_and_is_told() {
    for agent in ["agy", "claude"] {
        let setup = Setup::new();
        setup.parent("bypassPermissions").await;
        setup.calls("s1", "start", "arco_start_child");
        let task = json!({"title":"Review","prompt":"Read it","agent":agent});
        let (text, failed) = setup.call("s1", "arco_start_child", task).await;
        assert!(!failed, "{text}");
        let started = report(&text);
        assert_eq!(started["status"], "running", "{agent}");
        let child = setup
            .core
            .sessions
            .get(started["id"].as_str().unwrap())
            .unwrap();
        setup
            .world
            .turns
            .lock()
            .unwrap()
            .insert("s1".into(), "p1".into());
        setup.finish("s2", "Fine.");
        idle(&child).await;
        until(|| Pair::texts(&setup.world.steered, "s1").len() == 1).await;
    }
}

/// The user can write in a child what its parent wrote there before.
#[tokio::test]
async fn the_same_words_of_the_user_are_theirs() {
    let pair = Pair::new().await;
    pair.answers("s2", "c1", "The first answer");
    idle(&pair.child).await;
    let from = |id: &str| {
        let state = pair.child.state.lock().unwrap();
        let item = &state.items[*state.by_id.get(id)?];
        match &item.kind {
            ItemKind::UserMessage { from, .. } => Some(from.clone()),
            _ => None,
        }
    };
    let parent = MessageSource::Parent {
        thread_id: "claude:s1".into(),
    };
    pair.message("Go on", json!({})).await;
    until(|| from("s2-sent-1").is_some()).await;
    assert_eq!(from("s2-sent-1"), Some(Some(parent.clone())));
    // Another version of the item changes nothing about that.
    let again = user("s2-sent-1", Some("s2-sent-1"), "Go on");
    pair.setup.emit("s2", SessionEvent::Item(again));
    pair.answers("s2", "s2-sent-1", "The second answer");
    idle(&pair.child).await;
    assert_eq!(from("s2-sent-1"), Some(Some(parent)));
    pair.child.send(words("Go on"), None, None).await.unwrap();
    until(|| from("s2-sent-2").is_some()).await;
    assert_eq!(from("s2-sent-2"), Some(None));
    // So a failure of this turn is news for the user.
    let end = ItemDraft::turn_end("s2-sent-2", StopReason::Error, None, None, None);
    pair.setup.emit("s2", SessionEvent::Item(end));
    let last = || pair.child.state.lock().unwrap().summary.last_turn.clone();
    until(|| last().is_some_and(|turn| turn.stop_reason == StopReason::Error)).await;
    assert!(last().unwrap().for_user);
}
