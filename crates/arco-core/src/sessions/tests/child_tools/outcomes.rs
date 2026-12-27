//! How a turn ended, once its session is gone and after Arco has started again.
use super::*;

/// Arco as it starts again, with what it has kept. A crash leaves no time to write more.
pub(in crate::sessions::tests) async fn restart(setup: Setup, crash: bool) -> Setup {
    let Setup {
        core,
        project,
        home,
        ..
    } = setup;
    if !crash {
        core.shutdown().await;
    }
    let before = Arc::downgrade(&core);
    drop(core);
    until(|| before.strong_count() == 0).await;
    let world = Arc::default();
    Setup {
        core: Setup::open(&home, &world),
        world,
        project,
        home,
    }
}

/// Ends the turn of a session with an error, as the agent reports it.
pub(in crate::sessions::tests) fn fail(setup: &Setup, session: &str, why: &str) {
    let end = ItemDraft::turn_end(session, StopReason::Error, None, None, None);
    let notice = ItemDraft {
        id: [session, "-notice"].concat(),
        ts: None,
        turn_id: end.turn_id.clone(),
        kind: ItemKind::Notice {
            level: NoticeLevel::Error,
            text: why.into(),
            detail: None,
        },
    };
    setup.emit(session, SessionEvent::Item(notice));
    setup.emit(session, SessionEvent::Item(end));
    setup.emit(session, SessionEvent::Status(ThreadStatus::Error));
}

/// Has the agent of the first conversation start a child, and returns its id.
async fn child(setup: &Setup, title: &str) -> String {
    let tool = "arco_start_child";
    setup.calls("s1", title, tool);
    let task = json!({"title": title, "prompt": title, "agent": "agy", "wait": false});
    let (text, failed) = setup.call("s1", tool, task).await;
    assert!(!failed, "{text}");
    report(&text)["id"].as_str().unwrap().to_owned()
}

/// The conversation once no turn runs in it any more.
async fn ended(setup: &Setup, id: &str) -> Arc<Thread> {
    let thread = setup.core.sessions.get(id).unwrap();
    until(|| !thread.state.lock().unwrap().active()).await;
    thread
}

/// The conversation as lists show it.
fn listed(setup: &Setup, id: &str) -> ThreadSummary {
    let params = arco_proto::rpc::ThreadLookupParams {
        thread_ids: vec![id.into()],
    };
    let mut found = setup.core.lookup_threads(params).unwrap().threads;
    found.pop().unwrap()
}

/// How its last turn ended, and what went wrong.
fn end(setup: &Setup, id: &str) -> Option<(StopReason, Option<String>)> {
    let turn = listed(setup, id).last_turn?;
    Some((turn.stop_reason, turn.error))
}

/// The failures that wait for the user, as a client asks for them when it starts.
fn waiting(setup: &Setup) -> Vec<(String, Option<String>)> {
    let active = setup.core.active_threads().unwrap().threads;
    let failed = active.into_iter().filter(|t| t.unseen_failure_id.is_some());
    failed.map(|t| (t.id, t.unseen_failure_id)).collect()
}

fn see(setup: &Setup, id: &str, failure: &str) -> ThreadSummary {
    let params = arco_proto::rpc::ThreadAcknowledgeFailureParams {
        thread_id: id.into(),
        failure_id: failure.into(),
    };
    setup.core.acknowledge_failure(params).unwrap()
}

#[tokio::test]
async fn a_failure_that_nobody_saw_outlives_its_session_and_a_restart() {
    let setup = Setup::new();
    let id = setup.parent("default").await.id;
    fail(&setup, "s1", "The limit is reached\nTry again later");
    let thread = ended(&setup, &id).await;
    let failure = listed(&setup, &id).unseen_failure_id.unwrap();
    let unseen = [(id.clone(), Some(failure.clone()))];

    // An agent that does nothing for half an hour is let go.
    thread.release(false, Some(Duration::ZERO)).await.unwrap();
    assert_eq!(waiting(&setup), unseen, "after the release");
    drop(thread);
    let setup = restart(setup, false).await;
    assert_eq!(waiting(&setup), unseen, "after a restart");
    let failed = Some((StopReason::Error, Some("The limit is reached".into())));
    assert_eq!(end(&setup, &id), failed);

    // Once the user has seen it, it does not come back. The conversation still says what happened.
    let mut events = setup.core.events.subscribe();
    assert_eq!(see(&setup, &id, &failure).unseen_failure_id, None);
    let told = events.try_recv().unwrap();
    assert!(matches!(&*told, ServerEvent::ThreadsUpserted { threads }
        if threads[0].id == id && threads[0].unseen_failure_id.is_none()));
    let setup = restart(setup, false).await;
    assert_eq!(waiting(&setup), []);
    assert_eq!(listed(&setup, &id).status, ThreadStatus::Error);
    assert_eq!(end(&setup, &id), failed);
}

#[tokio::test]
async fn a_failure_lasts_until_the_next_turn() {
    let setup = Setup::new();
    let id = setup.parent("default").await.id;
    fail(&setup, "s1", "The limit is reached");
    ended(&setup, &id).await;
    let setup = restart(setup, false).await;

    // To open the conversation or to start its agent says nothing about that turn.
    let opened = setup.core.open_thread(&id, None).await.unwrap().thread;
    assert_eq!(opened.status, ThreadStatus::Error);
    assert!(opened.unseen_failure_id.is_some());
    let thread = setup.core.sessions.get(&id).unwrap();
    thread.attach(None).await.unwrap();
    setup.emit("s1", SessionEvent::Status(ThreadStatus::Idle));
    setup.emit("s1", SessionEvent::Title("Renamed".into()));
    until(|| thread.state.lock().unwrap().summary.title == "Renamed").await;
    assert_eq!(listed(&setup, &id).status, ThreadStatus::Error);
    assert_eq!(waiting(&setup).len(), 1);

    thread.send(words("Try again"), None, None).await.unwrap();
    let working = listed(&setup, &id);
    assert_eq!(working.status, ThreadStatus::Running);
    assert_eq!((working.last_turn, working.unseen_failure_id), (None, None));
    setup.finish("s1", "Done.");
    ended(&setup, &id).await;
    drop(thread);
    let setup = restart(setup, false).await;
    assert_eq!(listed(&setup, &id).status, ThreadStatus::Idle);
    assert_eq!(waiting(&setup), []);
}

/// The click that shows a failure also opens the conversation. The two can overtake each other.
#[tokio::test]
async fn a_failure_that_is_seen_while_the_conversation_opens_stays_seen() {
    let setup = Setup::new();
    let id = setup.parent("default").await.id;
    fail(&setup, "s1", "The limit is reached");
    ended(&setup, &id).await;
    let setup = restart(setup, false).await;
    let read = setup.core.store.get_catalog(&id).unwrap().unwrap();
    see(&setup, &id, read.unseen_failure_id.as_deref().unwrap());
    let opened = Arc::new(Thread::new(&setup.core, Timeline::new(read)));
    setup.core.sessions.insert(opened);
    assert_eq!(waiting(&setup), []);
}

#[tokio::test]
async fn children_still_say_how_they_ended_after_a_restart() {
    let setup = Setup::new();
    setup.parent("default").await;
    let mut ids = Vec::new();
    for title in ["Finishes", "Is stopped", "Fails", "Is cut off"] {
        ids.push(child(&setup, title).await);
    }
    setup.finish("s2", "All is well.");
    let stopped = setup.core.sessions.get(&ids[1]).unwrap();
    stopped.interrupt().await.unwrap();
    drop(stopped);
    fail(&setup, "s4", "The limit is reached");
    for id in &ids[..3] {
        ended(&setup, id).await;
    }
    assert_eq!(end(&setup, &ids[3]), None, "it works");

    // The user quits meanwhile.
    let setup = restart(setup, false).await;
    let ends: Vec<_> = ids.iter().map(|id| end(&setup, id).unwrap()).collect();
    let failed = (StopReason::Error, Some("The limit is reached".to_owned()));
    let stopped = (StopReason::Cancelled, None);
    let done = (StopReason::EndTurn, None);
    assert_eq!(ends, [done, stopped.clone(), failed, stopped]);
    // Its parent was told, or shows it. The user is not asked to look.
    assert_eq!(waiting(&setup), []);
}

/// A crash leaves no time to write anything down.
#[tokio::test]
async fn a_child_that_a_crash_cut_off_is_not_done() {
    let setup = Setup::new();
    setup.parent("default").await;
    let id = child(&setup, "Works twice").await;
    setup.finish("s2", "The first part is done.");
    let thread = ended(&setup, &id).await;
    assert_eq!(end(&setup, &id), Some((StopReason::EndTurn, None)));
    thread.send(words("Go on"), None, None).await.unwrap();
    assert_eq!(end(&setup, &id), None);
    thread.flush_index(true).unwrap();
    drop(thread);
    let setup = restart(setup, true).await;
    assert_eq!(end(&setup, &id), Some((StopReason::Cancelled, None)));
}

/// A client that was away meanwhile only finds that these are idle now, and would take them for done.
#[tokio::test]
async fn a_conversation_that_was_stopped_or_cut_off_says_so() {
    for crash in [false, true] {
        let setup = Setup::new();
        let mut ids = Vec::new();
        for _ in 0..3 {
            ids.push(setup.parent("default").await.id);
        }
        let ends = |setup: &Setup| ids.iter().map(|id| end(setup, id)).collect::<Vec<_>>();
        let stopped = Some((StopReason::Cancelled, None));
        setup.finish("s1", "All is well.");
        let thread = setup.core.sessions.get(&ids[1]).unwrap();
        thread.interrupt().await.unwrap();
        for id in &ids[..2] {
            ended(&setup, id).await;
        }
        // Nobody can take the first one for done just because nothing is known of its end.
        assert_eq!(ends(&setup), [None, stopped.clone(), None], "one works");

        // An agent that has nothing to do is let go. Then Arco ends while the last one works.
        thread.release(false, Some(Duration::ZERO)).await.unwrap();
        drop(thread);
        assert_eq!(end(&setup, &ids[1]), stopped, "after the release");
        for id in &ids {
            let thread = setup.core.sessions.get(id).unwrap();
            thread.flush_index(true).unwrap();
        }
        let setup = restart(setup, crash).await;
        assert_eq!(ends(&setup), [None, stopped.clone(), stopped], "{crash}");
        for id in &ids {
            assert_eq!(listed(&setup, id).status, ThreadStatus::Idle);
        }
        assert_eq!(waiting(&setup), [], "it is no failure");

        // The next turn is another one.
        let thread = setup.core.thread(&ids[1]).await.unwrap();
        thread.send(words("Go on"), None, None).await.unwrap();
        assert_eq!(end(&setup, &ids[1]), None);
        setup.finish("s2", "Done.");
        ended(&setup, &ids[1]).await;
        assert_eq!(end(&setup, &ids[1]), None);
    }
}

/// No list has the children, so a client that connects asks for all that works.
#[tokio::test]
async fn a_child_is_active_while_it_works_and_not_because_it_failed_for_its_parent() {
    let setup = Setup::new();
    let parent = setup.parent("default").await.id;
    let works = child(&setup, "Works").await;
    let fails = child(&setup, "Fails").await;
    fail(&setup, "s3", "The limit is reached");
    ended(&setup, &fails).await;
    assert!(listed(&setup, &fails).unseen_failure_id.is_some());
    let active = || {
        let threads = setup.core.active_threads().unwrap().threads;
        let running = threads.iter().all(|t| t.status == ThreadStatus::Running);
        assert!(running, "{threads:?}");
        let mut ids: Vec<_> = threads.into_iter().map(|thread| thread.id).collect();
        ids.sort();
        ids
    };
    assert_eq!(active(), [works.clone(), parent.clone()]);
    setup.finish("s2", "Done.");
    ended(&setup, &works).await;
    assert_eq!(active(), [parent]);
}

#[tokio::test]
async fn the_failure_of_a_child_waits_for_whoever_started_it() {
    let setup = Setup::new();
    let parent = setup.parent("default").await;
    let agents = child(&setup, "For the agent").await;
    let params = ThreadStartParams {
        agent_id: "claude".into(),
        parent_id: Some(parent.id),
        cwd: setup.project.path().to_string_lossy().into_owned(),
        content: words("For the user"),
        options: Default::default(),
        client_message_id: None,
        recover_only: None,
    };
    let own = setup.core.start(params).await.unwrap().0.id;
    for (id, session) in [(&agents, "s2"), (&own, "s3")] {
        fail(&setup, session, "The limit is reached");
        ended(&setup, id).await;
    }
    let setup = restart(setup, false).await;
    let ids: Vec<_> = waiting(&setup).into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, [own]);
    // The line in its parent still tells of the other.
    assert!(listed(&setup, &agents).unseen_failure_id.is_some());
}

/// Has the agent of the first conversation read a turn of its child.
async fn read(setup: &Setup, id: &str, turn: u32) -> Value {
    setup.calls("s1", &format!("read-{turn}"), "arco_read_child");
    let read = json!({"id": id, "turn": turn, "wait": false});
    let (text, failed) = setup.call("s1", "arco_read_child", read).await;
    assert!(!failed, "{text}");
    report(&text)
}

/// Ends the turn of a child well, and says so once the agent has confirmed that.
async fn finish(setup: &Setup, id: &str, turn: &str) -> LastTurn {
    let reply = assistant(&[turn, "-reply"].concat(), Some(turn), "Done.");
    setup.emit("s2", SessionEvent::Item(reply));
    let end = ItemDraft::turn_end(turn, StopReason::EndTurn, None, None, None);
    let end_item_id = end.id.clone();
    setup.emit("s2", SessionEvent::Item(end));
    setup.emit("s2", SessionEvent::TurnConfirmed { end_item_id });
    setup.emit("s2", SessionEvent::Status(ThreadStatus::Idle));
    ended(setup, id).await;
    listed(setup, id).last_turn.unwrap()
}

/// The parent has read how its child failed, so nobody has to look there any more.
#[tokio::test]
async fn a_failure_that_the_parent_has_read_is_no_news_after_a_restart() {
    let setup = Setup::new();
    setup.parent("default").await;
    let id = child(&setup, "Fails").await;
    fail(&setup, "s2", "The limit is reached");
    ended(&setup, &id).await;
    assert!(listed(&setup, &id).unseen_failure_id.is_some());
    assert_eq!(read(&setup, &id, 1).await["status"], "failed");
    assert_eq!(listed(&setup, &id).unseen_failure_id, None);

    let setup = restart(setup, false).await;
    assert_eq!(listed(&setup, &id).unseen_failure_id, None);
    let failed = Some((StopReason::Error, Some("The limit is reached".into())));
    assert_eq!(end(&setup, &id), failed, "its line still says so");
}

/// Many agents keep a turn that failed in their history like one that went well.
#[tokio::test]
async fn a_parent_reads_what_arco_saw_and_not_what_the_history_says() {
    let setup = Setup::new();
    setup.parent("default").await;
    let id = child(&setup, "Fails").await;
    finish(&setup, &id, "one").await;
    let thread = setup.core.sessions.get(&id).unwrap();
    thread.send(words("Go on"), None, None).await.unwrap();
    until(|| listed(&setup, &id).last_turn.is_none()).await;
    fail(&setup, "s2", "The limit is reached");
    ended(&setup, &id).await;
    thread.release(false, Some(Duration::ZERO)).await.unwrap();
    thread.flush_index(true).unwrap();
    drop(thread);
    setup.core.sessions.forget(&id);

    let summary = setup.core.store.get_catalog(&id).unwrap().unwrap();
    let mut again = Timeline::new(summary);
    setup.core.introduce(&mut again);
    for turn in ["one", "two"] {
        let reply = assistant(&[turn, "-reply"].concat(), Some(turn), "I look at it.");
        let end = ItemDraft::turn_end(turn, StopReason::EndTurn, None, None, None);
        let prompt = user(&[turn, "-prompt"].concat(), Some(turn), turn);
        again.load_items(vec![prompt, reply, end]);
    }
    again.update_status();
    let again = Arc::new(Thread::new(&setup.core, again));
    setup.core.sessions.insert(again);
    let latest = read(&setup, &id, 2).await;
    assert_eq!(latest["status"], "failed", "{latest}");
    assert_eq!(latest["error"], "The limit is reached");
    // Of the turn before that nobody knows better.
    assert_eq!(read(&setup, &id, 1).await["status"], "completed");
}

/// Arco has news for a conversation that failed, and the agent does not take them yet.
#[tokio::test]
async fn a_message_of_arco_that_comes_too_early_leaves_a_failure_as_it_was() {
    let setup = Setup::new();
    let parent = setup.parent("default").await.id;
    child(&setup, "Finishes").await;
    fail(&setup, "s1", "The limit is reached");
    ended(&setup, &parent).await;
    let before = listed(&setup, &parent);
    assert!(before.unseen_failure_id.is_some());
    let mut events = setup.core.events.subscribe();
    let refusals = &setup.world.refusals;
    refusals.lock().unwrap().push_back(ErrorCode::Busy);
    setup.finish("s2", "All is well.");
    until(|| refusals.lock().unwrap().is_empty()).await;
    until(|| listed(&setup, &parent).status != ThreadStatus::Running).await;
    let kept = |thread: &ThreadSummary| {
        let failure = thread.unseen_failure_id.clone();
        (thread.status, failure, thread.last_turn.clone())
    };
    assert_eq!(kept(&listed(&setup, &parent)), kept(&before));
    let mut seen = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let ServerEvent::ThreadsUpserted { threads } = &*event {
            seen.extend(threads.iter().filter(|t| t.id == parent).map(kept));
        }
    }
    assert_eq!(seen.last(), Some(&kept(&before)), "clients show it again");
}

/// A child that an agent started tells that agent. The user hears of what they asked it.
#[tokio::test]
async fn a_turn_that_the_user_began_in_the_child_of_an_agent_is_theirs() {
    let setup = Setup::new();
    setup.parent("default").await;
    let id = child(&setup, "Reviews").await;
    let mut events = setup.core.events.subscribe();
    let mut told = |id: &str| {
        let mut told = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let ServerEvent::ThreadCompleted { thread } = &*event
                && thread.id == id
            {
                told.push(thread.last_turn.as_ref().unwrap().for_user);
            }
        }
        told
    };
    assert!(!finish(&setup, &id, "one").await.for_user);
    assert_eq!(told(&id), [false], "the parent asked for it");

    let thread = setup.core.sessions.get(&id).unwrap();
    thread
        .send(words("And the tests?"), None, None)
        .await
        .unwrap();
    until(|| listed(&setup, &id).last_turn.is_none()).await;
    assert!(finish(&setup, &id, "two").await.for_user);
    assert_eq!(told(&id), [true]);

    // It fails there, and that is news for the user whatever the parent reads.
    thread.send(words("Go on"), None, None).await.unwrap();
    until(|| listed(&setup, &id).last_turn.is_none()).await;
    fail(&setup, "s2", "The limit is reached");
    ended(&setup, &id).await;
    let failure = listed(&setup, &id).unseen_failure_id;
    assert_eq!(read(&setup, &id, 3).await["status"], "failed");
    assert_eq!(waiting(&setup), [(id.clone(), failure.clone())]);
    drop(thread);
    let setup = restart(setup, false).await;
    assert_eq!(
        waiting(&setup),
        [(id, failure)],
        "nobody else tells the user"
    );
}

/// Somebody writes to a child whose agent is gone. That is no turn, so what is known of the last one
/// stays as it was, and it concerns whoever wrote.
#[tokio::test]
async fn a_message_that_never_arrives_changes_nothing_about_the_last_turn() {
    for users in [false, true] {
        let setup = Setup::new();
        setup.parent("bypassPermissions").await;
        let id = child(&setup, "Reviews").await;
        let first = finish(&setup, &id, "one").await;
        assert!(!first.for_user);
        let thread = setup.core.sessions.get(&id).unwrap();
        if !users {
            thread
                .send(words("And the tests?"), None, None)
                .await
                .unwrap();
            until(|| listed(&setup, &id).last_turn.is_none()).await;
            assert!(finish(&setup, &id, "two").await.for_user);
        }
        let refusals = &setup.world.refusals;
        refusals.lock().unwrap().push_back(ErrorCode::BadRequest);
        if users {
            thread
                .send(words("One more thing"), None, None)
                .await
                .unwrap_err();
        } else {
            setup.calls("s1", "write", "arco_message_child");
            let text = json!({"id": id, "text": "One more thing", "wait": false});
            setup.call("s1", "arco_message_child", text).await;
        }
        until(|| listed(&setup, &id).status == ThreadStatus::Error).await;
        let kept = Some((StopReason::EndTurn, Some("The agent refused it".into())));
        assert_eq!(end(&setup, &id), kept);
        let turn = if users { 1 } else { 2 };
        assert_eq!(read(&setup, &id, turn).await["status"], "completed");

        let failure = listed(&setup, &id).unseen_failure_id;
        let news: Vec<_> = users.then(|| (id.clone(), failure)).into_iter().collect();
        assert_eq!(waiting(&setup), news);
        drop(thread);
        let setup = restart(setup, false).await;
        assert_eq!(waiting(&setup), news);
        assert_eq!(listed(&setup, &id).status, ThreadStatus::Error);
        assert_eq!(end(&setup, &id), kept);
    }
}

#[test]
fn whose_turn_it_is_depends_on_the_message_that_began_it() {
    let mut summary = new_summary("claude", "child", "Child".into(), None);
    let mut parent = ThreadParent::delegated("codex:parent".into());
    parent.call_id = Some("call".into());
    summary.parent = Some(parent);
    let mut state = Timeline::new(summary);
    state.family.parent = Some("codex:parent".into());
    for words in ["Read it", "Look again", "And this"] {
        state.family.expect(words);
    }
    let end = |turn: &str, usage| ItemDraft::turn_end(turn, StopReason::EndTurn, None, None, usage);
    let turns: [(&[&str], bool); 7] = [
        // The agent does not show its task, and the user wrote something during the turn.
        (&["Mind the title"], false),
        (&["And the tests?"], true),
        // It goes on by itself, for example after a command in the background.
        (&[], true),
        (&["Look again", "Only the headings"], false),
        (&[], false),
        (&["What about links?", "And this"], true),
        (&["Read it"], false),
    ];
    for (n, (messages, users)) in turns.into_iter().enumerate() {
        let turn = n.to_string();
        for (at, words) in messages.iter().enumerate() {
            state.item(user(&[&turn, "-", &at.to_string()].concat(), None, words));
        }
        state.item(assistant(&[&turn, "-reply"].concat(), None, "Done."));
        state.item(end(&turn, None));
        let noted = state.summary.last_turn.as_mut().unwrap();
        assert_eq!(noted.for_user, users, "{messages:?}");
        noted.ended_at -= 1;
        let noted = noted.clone();
        // The usage of a turn can come after its end, and even after that of the next one.
        for turn in [turn.as_str(), "0"] {
            state.item(end(turn, Some(Default::default())));
            assert_eq!(state.summary.last_turn.as_ref(), Some(&noted));
        }
    }
    let failed = ItemDraft::turn_end("0", StopReason::Error, None, None, None);
    state.item(failed);
    assert!(!state.summary.failed(), "that was not the last turn");

    // Whoever started a child themselves hears of all its turns.
    state.summary.parent.as_mut().unwrap().call_id = None;
    state.item(user("own", None, "And the tests?"));
    state.item(end("own", None));
    assert!(!state.summary.last_turn.unwrap().for_user);
}

/// An agent can start several children in one step. Their requests arrive in any order, and before
/// all of the calls show.
#[tokio::test]
async fn children_that_start_together_show_on_their_own_rows() {
    for late in [false, true] {
        let setup = Setup::new();
        setup.parent("bypassPermissions").await;
        let shows = |id: &str, title: &str| {
            let input = json!({"title":title,"prompt":title,"agent":"agy","wait":false});
            let call = json!({"callId":id,"kind":"other","name":"arco_start_child",
                "title":"Tool","status":"in_progress","input":input,"content":[],"locations":[],
                "childThreadIds":[]});
            let item = ItemDraft {
                id: id.into(),
                ts: None,
                turn_id: Some("turn".into()),
                kind: ItemKind::ToolCall(serde_json::from_value(call).unwrap()),
            };
            setup.emit("s1", SessionEvent::Item(item));
        };
        shows("one", "First");
        if !late {
            shows("two", "Second");
        }
        for (title, row) in [("Second", "two"), ("First", "one")] {
            let task = json!({"title":title,"prompt":title,"agent":"agy","wait":false});
            let start = setup.call("s1", "arco_start_child", task);
            let row_shows = async {
                if late && title == "Second" {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    shows("two", "Second");
                }
            };
            let ((text, failed), ()) = tokio::join!(start, row_shows);
            assert!(!failed, "{text}");
            let id = report(&text)["id"].as_str().unwrap().to_owned();
            let child = setup.core.open_thread(&id, None).await.unwrap().thread;
            assert_eq!(child.title, title);
            assert_eq!(child.parent.unwrap().call_id.as_deref(), Some(row));
        }
    }
}
