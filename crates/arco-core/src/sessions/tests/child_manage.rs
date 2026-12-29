//! What an agent does with the children that it has: it stops them, puts them away, lists them and
//! gives them folders of their own.
use super::child_tools::outcomes::{fail, restart};
use super::child_tools::{Setup, report, until, words};
use super::*;
use crate::workspace::test_repo::Repo;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;

/// A conversation at work, and the tools as its agent calls them.
struct Family {
    setup: Setup,
    parent: ThreadSummary,
    calls: AtomicUsize,
}

impl Family {
    async fn new(mode: &str) -> Self {
        let setup = Setup::new();
        let parent = setup.parent(mode).await;
        Self {
            setup,
            parent,
            calls: AtomicUsize::new(0),
        }
    }

    /// One whose project is a repository with something that is not committed.
    async fn in_repo(mode: &str) -> (Self, Repo) {
        let setup = Setup::new();
        let repo = Repo::new(setup.project.path());
        repo.write("src/main.txt", "one\n");
        repo.commit("first");
        repo.write("src/main.txt", "two\n");
        repo.write("new.txt", "new\n");
        let parent = setup.parent(mode).await;
        let family = Self {
            setup,
            parent,
            calls: AtomicUsize::new(0),
        };
        (family, repo)
    }

    /// Arco as it starts again, and the user goes on with the conversation.
    async fn restart(self) -> Self {
        let setup = restart(self.setup, false).await;
        let parent = setup.core.thread(&self.parent.id).await.unwrap();
        parent.send(words("Go on"), None, None).await.unwrap();
        Self { setup, ..self }
    }

    fn core(&self) -> &Arc<Core> {
        &self.setup.core
    }

    /// Arco lets go of a child that does nothing. The index has what it needs by then.
    fn let_go(&self, id: &str) {
        self.thread(id).flush_index(true).unwrap();
        self.core().sessions.forget(id);
    }

    /// Archives a conversation or brings it back, as the user does.
    fn put_away(&self, id: &str, archived: bool) -> ThreadSummary {
        let params = json!({"threadId": id, "archived": archived});
        let params = serde_json::from_value(params).unwrap();
        self.core().update_thread(params).unwrap()
    }

    /// Calls a tool. The error is what the agent reads instead of a report.
    async fn ask(&self, tool: &str, arguments: Value) -> std::result::Result<Value, String> {
        let call = self.calls.fetch_add(1, Ordering::Relaxed);
        self.setup.calls("s1", &format!("toolu_{call}"), tool);
        let (text, failed) = self.setup.call("s1", tool, arguments).await;
        if failed { Err(text) } else { Ok(report(&text)) }
    }

    async fn start(&self, title: &str, more: Value) -> std::result::Result<Value, String> {
        let mut task = json!({"title": title, "prompt": title, "agent": "agy"});
        task.as_object_mut()
            .unwrap()
            .extend(more.as_object().cloned().unwrap_or_default());
        self.ask("arco_start_child", task).await
    }

    /// Starts a child that goes on working, and returns its thread.
    async fn child(&self, title: &str) -> Arc<Thread> {
        let started = self.start(title, json!({})).await.unwrap();
        self.thread(started["id"].as_str().unwrap())
    }

    fn thread(&self, id: &str) -> Arc<Thread> {
        self.core().sessions.get(id).unwrap()
    }

    /// Ends the turn that a child is at.
    async fn end(&self, child: &Arc<Thread>, reply: &str) {
        self.answer(child, reply);
        until(|| !child.state.lock().unwrap().active()).await;
    }

    fn answer(&self, child: &Arc<Thread>, reply: &str) {
        let (session, turn) = {
            let state = child.state.lock().unwrap();
            (state.summary.native_id.clone(), state.ended_turns())
        };
        let turn = format!("{session}-{turn}");
        let answer = assistant(&format!("{turn}-reply"), Some(&turn), reply);
        self.setup.emit(&session, SessionEvent::Item(answer));
        let end = ItemDraft::turn_end(&turn, StopReason::EndTurn, None, None, None);
        self.setup.emit(&session, SessionEvent::Item(end));
        self.setup
            .emit(&session, SessionEvent::Status(ThreadStatus::Idle));
    }

    async fn read(&self, child: &Arc<Thread>) -> Value {
        let read = json!({"id": id(child)});
        self.ask("arco_read_child", read).await.unwrap()
    }

    async fn stop(&self, child: &Arc<Thread>, end_background: bool) -> Value {
        let stop = json!({"id": id(child), "end_background": end_background});
        self.ask("arco_stop_child", stop).await.unwrap()
    }

    async fn archive(&self, arguments: Value) -> Value {
        self.ask("arco_archive_children", arguments).await.unwrap()
    }

    async fn list(&self) -> Vec<Value> {
        let list = self.ask("arco_list_children", json!({})).await.unwrap();
        list["children"].as_array().unwrap().clone()
    }

    async fn limits(&self, limits: Value) {
        let patch = json!({"patch": {"childLimits": limits}});
        let params = serde_json::from_value(patch).unwrap();
        self.core().update_settings(params).await.unwrap();
    }

    fn sent_to(&self, child: &Arc<Thread>) -> Vec<String> {
        let session = child.state.lock().unwrap().summary.native_id.clone();
        let sent = self.setup.world.sent.lock().unwrap();
        let own = sent.iter().filter(|(to, _)| *to == session);
        own.map(|(_, text)| text.clone()).collect()
    }

    fn is_archived(&self, child: &Arc<Thread>) -> bool {
        let thread = child.snapshot(None).thread;
        self.core().overlay_with_live(thread).archived
    }
}

fn id(thread: &Arc<Thread>) -> String {
    thread.state.lock().unwrap().summary.id.clone()
}

fn session(thread: &Arc<Thread>) -> String {
    thread.state.lock().unwrap().summary.native_id.clone()
}

fn queued(thread: &Arc<Thread>) -> Vec<Vec<ContentBlock>> {
    let state = thread.state.lock().unwrap();
    state
        .queue
        .iter()
        .map(|entry| entry.content.to_vec())
        .collect()
}

fn command(call: &str) -> SessionEvent {
    let call = json!({"callId": call, "kind": "execute", "title": "npm run dev",
        "status": "in_progress", "content": [], "locations": [], "childThreadIds": []});
    SessionEvent::Item(ItemDraft {
        id: "command".into(),
        ts: None,
        turn_id: None,
        kind: ItemKind::ToolCall(serde_json::from_value(call).unwrap()),
    })
}

#[tokio::test]
async fn a_stop_takes_back_the_messages_of_the_parent_and_keeps_those_of_the_user() {
    let family = Family::new("bypassPermissions").await;
    let child = family.child("Check the README").await;
    let queue = Some(ThreadSendMode::Queue);
    let asked = words("Also look at the licence");
    child
        .send(asked.clone(), queue.clone(), None)
        .await
        .unwrap();
    let more = json!({"id": id(&child), "text": "And the changelog"});
    let told = family.ask("arco_message_child", more).await.unwrap();
    assert_eq!(told["message"], "waiting");
    assert_eq!(queued(&child).len(), 1);

    let stopped = family.stop(&child, false).await;
    assert_eq!(stopped["status"], "stopped");
    assert_eq!(
        stopped["ended"],
        json!({"turn": 1, "messages_not_delivered": 1})
    );
    assert_eq!(stopped["still_there"], json!({"messages_of_the_user": 1}));
    assert_eq!(queued(&child), std::slice::from_ref(&asked));
    assert_eq!(
        family.sent_to(&child),
        [""; 0],
        "nothing goes out by itself"
    );

    // The parent can give it something else to do meanwhile, and that takes nothing along.
    let other = json!({"id": id(&child), "text": "Only the title"});
    let told = family.ask("arco_message_child", other).await.unwrap();
    assert_eq!(told["message"], "started_new_turn");
    family.end(&child, "It is right").await;
    assert_eq!(family.sent_to(&child), ["Only the title"]);
    assert_eq!(queued(&child), [asked]);

    // The next words of the user take the waiting ones along.
    child.send(words("Go on"), queue, None).await.unwrap();
    assert_eq!(family.sent_to(&child)[1..], ["Go on"]);
    family.answer(&child, "It is all right");
    until(|| family.sent_to(&child).len() == 3).await;
    assert_eq!(family.sent_to(&child)[2], "Also look at the licence");
}

#[tokio::test]
async fn the_user_can_stop_a_child_without_losing_what_waits_there() {
    let family = Family::new("bypassPermissions").await;
    let child = family.child("Check the README").await;
    let queue = Some(ThreadSendMode::Queue);
    child.send(words("Later"), queue, None).await.unwrap();
    // From the row in the parent, where the queue does not show.
    child.interrupt().await.unwrap();
    until(|| !child.state.lock().unwrap().active()).await;
    assert_eq!(queued(&child), [words("Later")]);
    let notice = child.snapshot(None).items.pop().map(|item| item.kind);
    let notices = child.snapshot(None).items.into_iter();
    let told = notices.filter(|item| matches!(item.kind, ItemKind::Notice { .. }));
    assert_eq!(told.count(), 1, "{notice:?}");
}

/// The messages of the user only wait there. The end of its session cuts nothing off.
#[tokio::test]
async fn a_stopped_child_stays_stopped_when_its_session_ends() {
    let family = Family::new("bypassPermissions").await;
    let child = family.child("Check the README").await;
    let asked = words("Also look at the licence");
    let queue = Some(ThreadSendMode::Queue);
    child.send(asked.clone(), queue, None).await.unwrap();
    family.stop(&child, false).await;
    let error = Some("The agent has quit".into());
    let closed = SessionEvent::Closed { error };
    family.setup.emit(&session(&child), closed);
    until(|| child.session().is_none()).await;
    assert_eq!(family.list().await[0]["status"], "stopped");
    let thread = child.snapshot(None).thread;
    assert_eq!(thread.status, ThreadStatus::Idle);
    assert_eq!(thread.unseen_failure_id, None);
    assert_eq!(queued(&child), [asked]);
}

#[tokio::test]
async fn a_stop_reaches_the_agents_that_the_child_runs_itself() {
    let family = Family::new("bypassPermissions").await;
    let child = family.child("Check the README").await;
    for native_id in ["inner", "deeper"] {
        let state = arco_agent_api::ChildThreadState {
            status: Some(ThreadStatus::Running),
            ..Default::default()
        };
        let native_id = native_id.to_owned();
        family.setup.emit(
            &session(&child),
            SessionEvent::ChildState { native_id, state },
        );
    }
    until(|| child.state.lock().unwrap().working_children().len() == 2).await;
    let stopped = family.stop(&child, false).await;
    assert_eq!(stopped["ended"], json!({"turn": 1, "own_agents": 2}));
    assert!(stopped["still_there"].is_null());
    let mut told = family.setup.world.stopped.lock().unwrap().clone();
    told.sort();
    assert_eq!(told, ["deeper", "inner", &session(&child)]);
}

#[tokio::test]
async fn background_work_ends_only_when_the_parent_says_so() {
    let family = Family::new("bypassPermissions").await;
    let child = family.child("Serve the page").await;
    let leave = |count| {
        let mut left = family.setup.world.left_running.lock().unwrap();
        left.insert(session(&child), count);
    };
    leave(2);
    let stopped = family.stop(&child, false).await;
    assert_eq!(stopped["still_there"], json!({"background_processes": 2}));
    assert!(stopped["note"].as_str().unwrap().contains("end_background"));
    assert!(family.setup.world.closed.lock().unwrap().is_empty());

    let stopped = family.stop(&child, true).await;
    assert_eq!(stopped["ended"], json!({"background_processes": 2}));
    assert_eq!(
        *family.setup.world.closed.lock().unwrap(),
        [session(&child)]
    );
    // The child can go on. Its program starts again for that.
    let more = json!({"id": id(&child), "text": "Go on"});
    family.ask("arco_message_child", more).await.unwrap();
    assert_eq!(family.sent_to(&child), ["Go on"]);

    // The user is waiting for something there, so this is not the parent's to end.
    leave(1);
    let queue = Some(ThreadSendMode::Queue);
    child.send(words("Later"), queue, None).await.unwrap();
    let stopped = family.stop(&child, true).await;
    assert_eq!(
        stopped["still_there"],
        json!({"background_processes": 1, "messages_of_the_user": 1})
    );
    assert_eq!(family.setup.world.closed.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_program_that_other_conversations_use_is_never_ended() {
    let family = Family::new("bypassPermissions").await;
    let child = family.child("Serve the page").await;
    let world = &family.setup.world;
    // As with Codex, one program runs both. What it counts belongs to anybody.
    world.programs.lock().unwrap().insert(session(&child), 1);
    world
        .left_running
        .lock()
        .unwrap()
        .insert(session(&child), 5);
    let stopped = family.stop(&child, true).await;
    assert!(stopped["still_there"].is_null(), "{stopped}");
    // This one is the child's own.
    family.setup.emit(&session(&child), command("dev"));
    until(|| child.state.lock().unwrap().by_id.contains_key("command")).await;
    let stopped = family.stop(&child, true).await;
    assert_eq!(stopped["still_there"], json!({"background_processes": 1}));
    assert!(
        stopped["note"]
            .as_str()
            .unwrap()
            .contains("other conversations")
    );
    assert!(world.closed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_child_that_somebody_needs_is_not_put_away() {
    let family = Family::new("bypassPermissions").await;
    let world = &family.setup.world;
    let done = async |title: &str| {
        let child = family.child(title).await;
        family.end(&child, "Done").await;
        child
    };
    let running = family.child("Running").await;
    let asking = family.child("Asking").await;
    let request = json!({"requestId": "permission", "title": "Read", "detail": null,
        "callId": null, "resolution": null, "body": {"type": "permission", "options": []}});
    family.setup.emit(
        &session(&asking),
        SessionEvent::Item(ItemDraft {
            id: "permission".into(),
            ts: None,
            turn_id: None,
            kind: ItemKind::Request(serde_json::from_value(request).unwrap()),
        }),
    );
    let waits = ThreadStatus::AwaitingInput;
    until(|| asking.state.lock().unwrap().summary.status == waits).await;
    let serving = done("Serving").await;
    world
        .left_running
        .lock()
        .unwrap()
        .insert(session(&serving), 3);
    let told = done("Told").await;
    let queue = Some(ThreadSendMode::Queue);
    let user_waits = family.child("User waits").await;
    user_waits.send(words("Later"), queue, None).await.unwrap();
    family.stop(&user_waits, false).await;
    let pinned = done("Pinned").await;
    let pin = json!({"threadId": id(&pinned), "pinned": true});
    let pin = serde_json::from_value(pin).unwrap();
    family.core().update_thread(pin).unwrap();
    let taken_up = done("Taken up").await;
    taken_up.send(words("And now?"), None, None).await.unwrap();
    family.end(&taken_up, "An answer for the user").await;
    let inner = done("Inner").await;
    let state = arco_agent_api::ChildThreadState {
        status: Some(ThreadStatus::Running),
        ..Default::default()
    };
    let native_id = "inner".to_owned();
    family.setup.emit(
        &session(&inner),
        SessionEvent::ChildState { native_id, state },
    );
    until(|| inner.state.lock().unwrap().has_active_children()).await;
    let free = done("Free").await;
    // The parent wrote and the child cannot take it yet. Arco soon tries again, so this comes last.
    world.refusals.lock().unwrap().push_back(ErrorCode::Busy);
    let more = json!({"id": id(&told), "text": "More"});
    let more = family.ask("arco_message_child", more).await.unwrap();
    assert_eq!(more["message"], "waiting");

    let expected = [
        (id(&running), "still working"),
        (id(&asking), "answer of the user"),
        (id(&serving), "3 background processes"),
        (id(&told), "has not reached it"),
        (id(&user_waits), "user has a message"),
        (id(&pinned), "pinned"),
        (id(&taken_up), "went on with it"),
        (id(&inner), "1 agents"),
        (family.parent.id.clone(), "did not start it"),
        ("claude:elsewhere".into(), "did not start it"),
    ];
    let mut ids: Vec<_> = expected.iter().map(|(id, _)| id.clone()).collect();
    ids.push(id(&free));
    let result = family.archive(json!({"ids": ids})).await;
    assert_eq!(result["archived"], json!([id(&free)]));
    let skipped = result["skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), expected.len(), "{result}");
    for (skipped, (id, why)) in skipped.iter().zip(&expected) {
        assert_eq!(skipped["id"], *id);
        let reason = skipped["reason"].as_str().unwrap();
        assert!(reason.contains(why), "{id}: {reason}");
    }
    assert!(family.is_archived(&free) && !family.is_archived(&pinned));
}

#[tokio::test]
async fn archiving_the_parent_keeps_a_running_child_alive() {
    let family = Family::new("bypassPermissions").await;
    let child = family.child("Check the README").await;
    let before = session(&child);
    family.put_away(&family.parent.id, true);
    assert!(family.is_archived(&child));
    assert_eq!(session(&child), before);
    assert_eq!(
        child.state.lock().unwrap().summary.status,
        ThreadStatus::Running
    );
    family.end(&child, "Done").await;
}

#[tokio::test]
async fn an_archived_child_still_opens_and_comes_back_with_a_message() {
    let family = Family::new("bypassPermissions").await;
    let child = family.child("Check the README").await;
    family.end(&child, "It is fine").await;
    family.archive(json!({"ids": id(&child)})).await;
    assert!(family.is_archived(&child));
    // Doing it twice is no mistake.
    let again = family.archive(json!({"ids": [id(&child)]})).await;
    assert_eq!(again, json!({"archived": [id(&child)]}));
    assert!(family.list().await.is_empty());

    // The row in the parent leads there as before.
    let page = family.core().open_thread(&family.parent.id, None).await;
    let rows = page.unwrap().items.into_iter();
    let mut started = rows.filter_map(|item| match item.kind {
        ItemKind::ToolCall(call) => Some(call.child_thread_ids),
        _ => None,
    });
    assert_eq!(started.next().unwrap(), [id(&child)]);
    let opened = family.core().open_thread(&id(&child), None).await.unwrap();
    assert!(opened.thread.archived && !opened.items.is_empty());

    let more = json!({"id": id(&child), "text": "Once more"});
    family.ask("arco_message_child", more).await.unwrap();
    assert!(!family.is_archived(&child));
    assert_eq!(family.list().await.len(), 1);
    // Nothing takes it for an archived one later, such as news of its own agents.
    let kept = family
        .core()
        .home
        .read_state(|state| state.threads[&id(&child)].archived);
    assert_eq!(kept, None);
}

/// Once somebody has dealt with a failure it needs nobody's attention, now and later.
#[tokio::test]
async fn a_failure_is_over_once_its_child_was_put_away_stopped_or_read() {
    let family = Family::new("bypassPermissions").await;
    let titles = ["Archived", "Put away", "Stopped", "Read", "Left"];
    let mut ids = Vec::new();
    for title in titles {
        let child = family.child(title).await;
        if title == "Read" {
            // It breaks off before it has shown anything.
            let error = SessionEvent::Status(ThreadStatus::Error);
            family.setup.emit(&session(&child), error);
        } else {
            fail(&family.setup, &session(&child), "The limit is reached");
        }
        until(|| !child.state.lock().unwrap().active()).await;
        ids.push(id(&child));
    }
    let unseen = |core: &Core| {
        let thread_ids = ids.clone();
        let params = arco_proto::rpc::ThreadLookupParams { thread_ids };
        let found = core.lookup_threads(params).unwrap().threads;
        let failed = found.into_iter().filter(|t| t.unseen_failure_id.is_some());
        let mut failed: Vec<_> = failed.map(|thread| thread.title).collect();
        failed.sort();
        failed
    };
    let mut all = titles;
    all.sort_unstable();
    assert_eq!(unseen(family.core()), all);

    family.let_go(&ids[0]);
    let mut events = family.core().events.subscribe();
    let archived = family.archive(json!({"ids": ids[0]})).await;
    assert_eq!(archived, json!({"archived": [ids[0]]}));
    let mut told = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let ServerEvent::ThreadsUpserted { threads } = &*event {
            let own = threads.iter().filter(|thread| thread.id == ids[0]);
            told.extend(own.map(|t| (t.archived, t.unseen_failure_id.is_some())));
        }
    }
    assert_eq!(told.last(), Some(&(true, false)), "what clients show");
    assert_eq!(family.put_away(&ids[1], true).unseen_failure_id, None);
    let stopped = family.stop(&family.thread(&ids[2]), false).await;
    assert_eq!(stopped["status"], "failed");
    let read = family.read(&family.thread(&ids[3])).await;
    assert_eq!(read["status"], "failed");
    assert_eq!(unseen(family.core()), ["Left"]);

    let family = family.restart().await;
    assert_eq!(unseen(family.core()), ["Left"], "after a restart");
    assert!(family.put_away(&ids[4], true).archived);
    for id in [&ids[0], &ids[1], &ids[4]] {
        let back = family.put_away(id, false);
        assert!(!back.archived && back.unseen_failure_id.is_none());
        assert_eq!(back.status, ThreadStatus::Error, "it still says so");
    }
    assert_eq!(unseen(family.core()), [""; 0], "once they are back");
}

#[tokio::test]
async fn all_read_takes_only_those_whose_reply_was_read() {
    let family = Family::new("bypassPermissions").await;
    let [read, kept, unread, running] = [
        family.child("Read").await,
        family.child("Kept").await,
        family.child("Unread").await,
        family.child("Running").await,
    ];
    for child in [&read, &kept, &unread] {
        family.end(child, "Done").await;
    }
    for child in [&read, &kept] {
        assert_eq!(family.read(child).await["reply"], "Done");
    }
    let result = family
        .archive(json!({"all_read": true, "except": [id(&kept)]}))
        .await;
    assert_eq!(result["archived"], json!([id(&read)]));
    let reasons: BTreeMap<_, _> = result["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|skipped| (skipped["id"].clone().to_string(), skipped["reason"].clone()))
        .collect();
    let why = |child: &Arc<Thread>| reasons[&json!(id(child)).to_string()].as_str().unwrap();
    assert!(why(&unread).contains("not read"));
    assert!(why(&running).contains("still working"));
    assert_eq!(reasons.len(), 2, "the one to leave alone is no surprise");
}

#[tokio::test]
async fn a_parent_finds_its_children_again() {
    let family = Family::new("bypassPermissions").await;
    let child = family.child("Check the README").await;
    let usage = json!({"rateLimits": [], "total": null,
        "lastTurn": {"contextUsed": 50_000, "contextWindow": 200_000}});
    let usage = SessionEvent::Usage(serde_json::from_value(usage).unwrap());
    family.setup.emit(&session(&child), usage);
    let listed = family.list().await;
    assert_eq!(listed[0]["status"], "running");
    assert_eq!(listed[0]["turns"], 1);
    family.end(&child, "It is fine").await;
    let listed = family.list().await;
    let expected = json!({"id": id(&child), "title": "Check the README", "agent": "antigravity",
        "status": "completed", "turns": 1, "unread_turns": [1], "context": "25% of 200k tokens"});
    assert_eq!(listed, [expected]);

    family.read(&child).await;
    // The next turn is the user's. The parent has nothing to read there, and it counts all the same.
    child.send(words("And now?"), None, None).await.unwrap();
    family.end(&child, "An answer for the user").await;
    let known = |child: &Arc<Thread>| {
        let id = id(child);
        family.core().home.read_state(|state| {
            let record = state.threads[&id].child.as_ref();
            record.is_some_and(|record| record.turns == 2 && record.unread.is_empty())
        })
    };
    until(|| known(&child)).await;
    // As after a restart, when only the files know it.
    family.let_go(&id(&child));
    let listed = family.list().await;
    assert_eq!(
        (&listed[0]["turns"], &listed[0]["status"]),
        (&json!(2), &json!("completed"))
    );
    assert!(listed[0]["unread_turns"].is_null());
}

#[tokio::test]
async fn a_partial_child_history_keeps_its_unread_reply_in_the_list_and_out_of_all_read() {
    let family = Family::new("bypassPermissions").await;
    let child = family.child("Check the README").await;
    family.end(&child, "Done").await;
    until(|| {
        child
            .state
            .lock()
            .unwrap()
            .family
            .kept_child()
            .is_some_and(|r| !r.unread.is_empty())
    })
    .await;
    {
        let mut state = child.state.lock().unwrap();
        state.paged_history = true;
        state.asks.unread.clear();
        state.clear_items();
    }
    let listed = family.list().await;
    assert_eq!(listed[0]["turns"], 1);
    assert_eq!(listed[0]["unread_turns"], json!([1]));
    let result = family.archive(json!({"all_read": true})).await;
    assert_eq!(result["archived"], json!([]));
    assert_eq!(result["skipped"][0]["id"], id(&child));
}

/// The parent asks after Arco has started again, and none of its children is in memory.
#[tokio::test]
async fn a_child_still_says_how_it_ended_after_a_restart() {
    let family = Family::new("bypassPermissions").await;
    for title in [
        "Ends",
        "Is stopped",
        "Fails",
        "Is cut off",
        "Is from before",
    ] {
        let child = family.child(title).await;
        match title {
            "Is stopped" => child.interrupt().await.unwrap(),
            "Fails" => fail(&family.setup, &session(&child), "The limit is reached"),
            "Is cut off" => continue,
            _ => family.answer(&child, "It is fine"),
        }
        until(|| !child.state.lock().unwrap().active()).await;
        if title == "Is from before" {
            // Arco did not always keep how a turn ended.
            family.let_go(&id(&child));
            let store = &family.core().store;
            let mut old = store.get_catalog(&id(&child)).unwrap().unwrap();
            (old.last_turn, old.live) = (None, false);
            store.attached(&old, title).unwrap();
        }
    }
    let family = family.restart().await;
    let listed = family.list().await;
    let listed: BTreeMap<_, _> = listed
        .iter()
        .map(|child| (child["title"].as_str().unwrap(), &child["status"]))
        .collect();
    let expected = json!({"Ends": "completed", "Is stopped": "stopped", "Fails": "failed",
        "Is cut off": "stopped", "Is from before": "idle"});
    assert_eq!(json!(listed), expected);
}

fn has(folder: &Path, file: &str) -> Option<String> {
    std::fs::read_to_string(folder.join(file)).ok()
}

#[tokio::test]
async fn a_child_gets_a_worktree_with_what_is_not_committed() {
    let (family, repo) = Family::in_repo("acceptEdits").await;
    let before = repo.state();
    let started = family
        .start("Edit apart", json!({"worktree": "changes"}))
        .await;
    let started = started.unwrap();
    let about = &started["worktree"];
    let path = PathBuf::from(about["path"].as_str().unwrap());
    assert_eq!(about["commit"], repo.head());
    assert_eq!(about["uncommitted_files"], 2);
    assert!(about["note"].as_str().unwrap().contains("git diff"));
    assert_eq!(has(&path, "src/main.txt").unwrap(), "two\n");
    assert_eq!(has(&path, "new.txt").unwrap(), "new\n");
    assert!(repo.state() == before, "the parent keeps its checkout");
    // It works there with the access that its parent has here, and still belongs to it.
    let child = family.thread(started["id"].as_str().unwrap());
    assert_eq!(family.setup.world.folders.lock().unwrap()["s2"], path);
    assert_eq!(
        family.setup.world.started.lock().unwrap()[1].1["mode"],
        "accept-edits"
    );
    let thread = child.snapshot(None).thread;
    assert_eq!(thread.cwd.as_deref(), path.to_str());
    assert_eq!(thread.parent.unwrap().thread_id, family.parent.id);
    let children = ThreadsListParams {
        parent_id: Some(family.parent.id.clone()),
        ..Default::default()
    };
    assert_eq!(family.core().threads(children).unwrap().threads.len(), 1);
    assert_eq!(family.list().await[0]["worktree"], about["path"]);

    let clean = family
        .start("Clean", json!({"worktree": "clean"}))
        .await
        .unwrap();
    let path = PathBuf::from(clean["worktree"]["path"].as_str().unwrap());
    assert_eq!(has(&path, "src/main.txt").unwrap(), "one\n");
    assert_eq!(has(&path, "new.txt"), None);
    assert_eq!(repo.worktrees(), 3);
}

#[tokio::test]
async fn a_worktree_that_nobody_uses_is_taken_away() {
    let (family, repo) = Family::in_repo("acceptEdits").await;
    let slots = family.core().home.root().join("worktrees");
    let slots = || std::fs::read_dir(&slots).unwrap().count();
    let refuse = |how| *family.setup.world.refuses.lock().unwrap() = how;
    refuse(Some(false));
    let apart = || json!({"worktree": "changes"});
    let error = family.start("Refused", apart()).await.unwrap_err();
    assert!(error.contains("did not start"), "{error}");
    assert_eq!((repo.worktrees(), slots()), (1, 0));

    // Git itself stops halfway, after the folder is there.
    refuse(None);
    repo.git(&["config", "filter.broken.clean", "cat"]);
    repo.git(&["config", "filter.broken.smudge", "false"]);
    repo.git(&["config", "filter.broken.required", "true"]);
    repo.write(".gitattributes", "new.txt filter=broken\n");
    family.start("Half", apart()).await.unwrap_err();
    assert_eq!((repo.worktrees(), slots()), (1, 0));
    std::fs::remove_file(repo.path.join(".gitattributes")).unwrap();

    // Nobody knows whether the agent got its task, so its folder stays.
    refuse(Some(true));
    family.start("Unknown", apart()).await.unwrap_err();
    assert_eq!((repo.worktrees(), slots()), (2, 1));
}

#[tokio::test]
async fn what_arco_left_halfway_is_taken_away_later() {
    let (family, repo) = Family::in_repo("acceptEdits").await;
    let started = family.start("Edit", json!({"worktree": "changes"})).await;
    let path = started.unwrap()["worktree"]["path"].clone();
    let slot = Path::new(path.as_str().unwrap())
        .parent()
        .unwrap()
        .to_owned();
    assert!(!slot.join(".unfinished").exists());
    // As if Arco had ended while it made this one.
    let mark = json!({"run": "another", "beside": repo.path});
    std::fs::write(slot.join(".unfinished"), mark.to_string()).unwrap();
    family.core().clear_unfinished_worktrees().await;
    assert!(!slot.exists());
    assert_eq!(repo.worktrees(), 1);
}

#[tokio::test]
async fn a_worktree_needs_a_repository_and_a_parent_that_may_write() {
    let family = Family::new("acceptEdits").await;
    let apart = || json!({"worktree": "changes"});
    let error = family.start("No repository", apart()).await.unwrap_err();
    assert!(error.contains("not in a Git repository"), "{error}");
    let error = family.start("Typo", json!({"worktree": "yes"})).await;
    assert!(error.unwrap_err().contains("none, changes and clean"));

    let (plans, repo) = Family::in_repo("plan").await;
    let error = plans.start("Plan", apart()).await.unwrap_err();
    assert!(error.contains("only read and plan"), "{error}");
    assert_eq!(repo.worktrees(), 1);
    assert_eq!(plans.setup.world.started.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_child_starts_as_deep_in_its_worktree_as_its_parent_works() {
    let setup = Setup::new();
    let repo = Repo::new(setup.project.path());
    repo.write("packages/app/main.txt", "one\n");
    repo.commit("first");
    let deep = repo.path.join("packages").join("app");
    let params = ThreadStartParams {
        agent_id: "claude".into(),
        parent_id: None,
        cwd: deep.to_string_lossy().into_owned(),
        content: words("Plan the release"),
        options: BTreeMap::from([("mode".into(), "acceptEdits".into())]),
        client_message_id: None,
        recover_only: None,
    };
    let (parent, _) = setup.core.start(params).await.unwrap();
    let family = Family {
        setup,
        parent,
        calls: AtomicUsize::new(0),
    };
    let started = family.start("Edit", json!({"worktree": "changes"})).await;
    let root = PathBuf::from(started.unwrap()["worktree"]["path"].as_str().unwrap());
    let folders = family.setup.world.folders.lock().unwrap();
    assert_eq!(folders["s2"], root.join("packages").join("app"));
}

/// A start that takes longer than the client of the tool waits.
async fn slow(family: &Family) -> (Arc<tokio::sync::Semaphore>, String) {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    *family.setup.world.gate.lock().unwrap() = Some(gate.clone());
    let started = family.start("Large repository", json!({})).await.unwrap();
    assert_eq!(started["status"], "starting");
    let ticket = started["id"].as_str().unwrap().to_owned();
    assert_eq!(started["title"], "Large repository");
    (gate, ticket)
}

#[tokio::test(start_paused = true)]
async fn a_slow_start_goes_on_after_its_call_was_answered() {
    let family = Family::new("bypassPermissions").await;
    let (gate, ticket) = slow(&family).await;
    let read = || json!({"id": ticket});
    let early = family.ask("arco_read_child", read()).await.unwrap();
    assert_eq!(early["status"], "starting");
    let more = json!({"id": ticket, "text": "Hurry"});
    let error = family.ask("arco_message_child", more).await.unwrap_err();
    assert!(error.contains("was not sent"), "{error}");
    assert_eq!(family.list().await[0]["status"], "starting");
    // The turn that asked is over long before.
    family.setup.finish("s1", "I wait for it.");
    let parent = family.thread(&family.parent.id);
    until(|| !parent.state.lock().unwrap().active()).await;
    gate.add_permits(1);
    until(|| family.core().sessions.get("antigravity:s2").is_some()).await;
    let child = family.thread("antigravity:s2");
    until(|| {
        let state = child.state.lock().unwrap();
        state.asks.get(1).is_some_and(|ask| ask.tell())
    })
    .await;
    family.end(&child, "It is large").await;
    until(|| !family.sent_to(&parent).is_empty()).await;
    let news = family.sent_to(&parent).remove(0);
    assert!(news.contains("antigravity:s2") && news.contains("Large repository"));
    // What the parent calls it still leads there.
    let reply = family.ask("arco_read_child", read()).await.unwrap();
    assert_eq!(
        (&reply["id"], &reply["reply"]),
        (&json!("antigravity:s2"), &json!("It is large"))
    );
}

#[tokio::test(start_paused = true)]
async fn a_start_can_be_stopped_before_there_is_a_child() {
    let family = Family::new("bypassPermissions").await;
    let (gate, ticket) = slow(&family).await;
    let stop = json!({"id": ticket});
    let stopped = family.ask("arco_stop_child", stop).await.unwrap();
    assert_eq!(stopped["status"], "stopped");
    // The user stops the conversation while another one starts.
    let started = family.start("Another", json!({})).await.unwrap();
    assert_eq!(started["status"], "starting");
    family.thread(&family.parent.id).interrupt().await.unwrap();
    gate.add_permits(2);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(family.core().sessions.get("antigravity:s2").is_none());
    assert!(family.core().sessions.get("antigravity:s3").is_none());
    let told = family.sent_to(&family.thread(&family.parent.id));
    assert_eq!(told, [""; 0], "whoever stopped it knows");
}

#[tokio::test(start_paused = true)]
async fn a_start_that_fails_late_is_told_with_its_reason_on_request() {
    let family = Family::new("bypassPermissions").await;
    let (gate, ticket) = slow(&family).await;
    let parent = family.thread(&family.parent.id);
    family.setup.finish("s1", "I wait for it.");
    until(|| !parent.state.lock().unwrap().active()).await;
    *family.setup.world.refuses.lock().unwrap() = Some(false);
    gate.add_permits(1);
    until(|| !family.sent_to(&parent).is_empty()).await;
    let news = family.sent_to(&parent).remove(0);
    assert!(
        news.contains("Large repository") && news.contains(&ticket),
        "{news}"
    );
    assert!(
        !news.contains("did not start"),
        "an agent wrote that: {news}"
    );
    let read = json!({"id": ticket});
    let report = family.ask("arco_read_child", read).await.unwrap();
    assert_eq!(report["status"], "failed");
    assert!(report["error"].as_str().unwrap().contains("did not start"));
}

#[tokio::test(start_paused = true)]
async fn a_late_failure_that_the_parent_has_read_is_no_news() {
    let family = Family::new("bypassPermissions").await;
    let (gate, ticket) = slow(&family).await;
    let parent = family.thread(&family.parent.id);
    *family.setup.world.refuses.lock().unwrap() = Some(false);
    gate.add_permits(1);
    // The parent is at work and takes no input now.
    let waits = || !parent.state.lock().unwrap().inbox.news().is_empty();
    until(waits).await;
    let read = json!({"id": ticket});
    let report = family.ask("arco_read_child", read).await.unwrap();
    assert_eq!(report["status"], "failed");
    assert!(!waits());
}

#[tokio::test]
async fn the_user_sets_how_many_children_work() {
    let family = Family::new("bypassPermissions").await;
    family.limits(json!({"working": 2})).await;
    let first = family.child("First").await;
    let second = family.child("Second").await;
    family.end(&second, "Done").await;
    let third = family.child("Third").await;
    let error = family.start("Fourth", json!({})).await.unwrap_err();
    assert!(error.contains("2 child sessions"), "{error}");
    assert!(
        error.contains(&id(&first)) && error.contains(&id(&third)),
        "{error}"
    );
    assert!(!error.contains(&id(&second)), "it does not work: {error}");
    // A message would set another one to work.
    let more = |child: &Arc<Thread>| json!({"id": id(child), "text": "More"});
    let error = family.ask("arco_message_child", more(&second)).await;
    assert!(error.unwrap_err().contains("2 child sessions"));
    family
        .ask("arco_message_child", more(&first))
        .await
        .unwrap();
    family.limits(json!({"working": 0})).await;
    family.child("Fourth").await;
}

#[tokio::test]
async fn as_many_children_as_allowed_can_start_at_once() {
    let family = Family::new("bypassPermissions").await;
    let starts = (0..9).map(|n| {
        let family = &family;
        async move { family.start(&format!("Task {n}"), json!({})).await }
    });
    let started = futures_util::future::join_all(starts).await;
    let refused: Vec<_> = started
        .iter()
        .filter_map(|start| start.as_ref().err())
        .collect();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(refused[0].contains("8 child sessions"));
}

#[tokio::test]
async fn a_full_list_says_which_children_can_make_room() {
    let family = Family::new("bypassPermissions").await;
    family.limits(json!({"open": 3})).await;
    let running = family.child("Running").await;
    let idle = family.child("Idle").await;
    let pinned = family.child("Pinned").await;
    for child in [&idle, &pinned] {
        family.end(child, "Done").await;
    }
    family.read(&idle).await;
    let pin = json!({"threadId": id(&pinned), "pinned": true});
    family
        .core()
        .update_thread(serde_json::from_value(pin).unwrap())
        .unwrap();
    let error = family.start("One more", json!({})).await.unwrap_err();
    let lines: Vec<_> = error.lines().skip(1).collect();
    assert_eq!(lines.len(), 3, "{error}");
    assert!(
        lines[0].contains(&id(&idle)) && lines[0].ends_with("done)"),
        "{error}"
    );
    assert!(
        lines[1..]
            .iter()
            .any(|line| line.contains(&id(&running)) && line.contains("still working"))
    );
    assert!(
        lines[1..].iter().any(|line| line.contains("pinned")),
        "{error}"
    );
    let blocked = json!({"replaces": [id(&running), id(&pinned)]});
    let error = family.start("Still full", blocked).await.unwrap_err();
    assert!(
        error.contains("still working") && error.contains("pinned"),
        "{error}"
    );
    // The new one takes the place of an old one, and says which it could not replace.
    let replaces = json!({"replaces": [id(&idle), id(&running)]});
    let started = family.start("Instead", replaces).await.unwrap();
    assert_eq!(started["replaced"]["archived"], json!([id(&idle)]));
    assert_eq!(started["replaced"]["skipped"][0]["id"], id(&running));
    assert!(family.is_archived(&idle) && !family.is_archived(&running));

    // One that does not start replaces nothing.
    family.end(&running, "Done").await;
    *family.setup.world.refuses.lock().unwrap() = Some(false);
    let replaces = json!({"replaces": [id(&running)]});
    family.start("Refused", replaces).await.unwrap_err();
    assert!(!family.is_archived(&running));
}

#[tokio::test(start_paused = true)]
async fn the_user_sets_how_often_children_wake_a_conversation() {
    let family = Family::new("bypassPermissions").await;
    let parent = family.thread(&family.parent.id);
    let child = family.child("Check the README").await;
    family.setup.finish("s1", "I wait for it.");
    until(|| !parent.state.lock().unwrap().active()).await;
    // Ends a turn of the child, and with it the turn that the news begins in the parent.
    let wakes = async |times: usize| {
        family.end(&child, "Done").await;
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert_eq!(family.sent_to(&parent).len(), times);
        if !parent.state.lock().unwrap().active() {
            return;
        }
        let more = json!({"id": id(&child), "text": "Once more"});
        family.ask("arco_message_child", more).await.unwrap();
        family.answer(&parent, "I wait again.");
        until(|| !parent.state.lock().unwrap().active()).await;
    };
    family.limits(json!({"wakes": 2})).await;
    wakes(1).await;
    wakes(2).await;
    wakes(2).await;
    let last = parent.snapshot(None).items.pop().unwrap().kind;
    let ItemKind::Notice { text, .. } = last else {
        panic!("{last:?}")
    };
    assert!(text.contains("2 times") || text.contains("2 次"), "{text}");
    // No limit, and the news that waited goes out.
    family.limits(json!({"wakes": 0})).await;
    parent.send(words("Go on"), None, None).await.unwrap();
    family.answer(&parent, "I do.");
    until(|| family.sent_to(&parent).len() == 4).await;
}

/// Whoever writes one of Arco's files can wait for a timeline, and the limits are read while one is
/// held.
#[test]
fn the_limits_never_wait_for_a_file_that_is_being_written() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let setup = runtime.block_on(async { Setup::new() });
    let core = &setup.core;
    let state = Mutex::new(Timeline::new(new_summary("claude", "a", "A".into(), None)));
    let writes = std::sync::Barrier::new(3);
    let (read, done) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            core.home.change_state(|_| {
                writes.wait();
                drop(state.lock().unwrap());
            })
        });
        scope.spawn(|| {
            let patch = json!({"childLimits": {"wakes": 3}});
            core.home.update_settings(patch, |_, _| {
                writes.wait();
                drop(state.lock().unwrap());
                Ok(())
            })
        });
        let held = state.lock().unwrap();
        writes.wait();
        scope.spawn(|| read.send(core.child_limits().wakes));
        let wakes = done.recv_timeout(Duration::from_secs(10));
        drop(held);
        assert_eq!(wakes, Ok(20), "it waited for a file");
    });
    assert_eq!(core.child_limits().wakes, 3);
}

/// Arco has no entry for a conversation that was begun in another program, so its choice is that of
/// the settings.
#[tokio::test]
async fn a_conversation_from_another_program_can_start_children() {
    let family = Family::new("bypassPermissions").await;
    let project = family.setup.project.path().to_string_lossy().into_owned();
    let mut old = new_summary("claude", "old", "Old work".into(), Some(project));
    old.source = arco_proto::ThreadSource::Cli;
    family.core().store.attached(&old, "Old work").unwrap();
    let thread = family.core().thread("claude:old").await.unwrap();
    let ask = words("Have it reviewed");
    thread.send(ask, None, None).await.unwrap();
    let setting = async |on: bool| {
        let patch = json!({"patch": {"childSessions": on}});
        let params = serde_json::from_value(patch).unwrap();
        family.core().update_settings(params).await.unwrap();
    };
    let start = async |call: &str| {
        family.setup.calls("old", call, "arco_start_child");
        let task = json!({"title":call,"prompt":"Read it","agent":"agy"});
        family.setup.call("old", "arco_start_child", task).await
    };
    setting(false).await;
    let (text, failed) = start("one").await;
    assert!(failed && text.contains("turned off"), "{text}");
    setting(true).await;
    let (text, failed) = start("two").await;
    assert!(!failed, "{text}");
    let child = report(&text)["id"].as_str().unwrap().to_owned();
    let parent = family.core().thread(&child).await.unwrap();
    let parent = parent.state.lock().unwrap().summary.parent.clone();
    assert_eq!(parent.unwrap().thread_id, "claude:old");
}

/// Codex keeps the tools that a conversation began with, so the core refuses what sets a child to
/// work. The agent can still finish what it has begun.
#[tokio::test]
async fn nothing_sets_a_child_to_work_once_the_user_turned_that_off() {
    let family = Family::new("bypassPermissions").await;
    let child = family.child("Review").await;
    let other = family.child("Tests").await;
    family.end(&child, "Fine.").await;
    let off = family.core().home.change_state(|state| {
        let options = &mut state.threads.get_mut("claude:s1").unwrap().options;
        options.insert("arcoChildSessions".into(), "disabled".into());
    });
    off.unwrap();
    let refused = family.start("Other", json!({})).await.unwrap_err();
    assert!(refused.contains("turned off"), "{refused}");
    let message = json!({"id": id(&child), "text": "Go on"});
    let refused = family.ask("arco_message_child", message).await.unwrap_err();
    assert!(refused.contains("turned off"), "{refused}");
    assert!(family.setup.world.sent.lock().unwrap().is_empty());
    assert_eq!(family.read(&child).await["reply"], "Fine.");
    assert_eq!(family.stop(&other, false).await["status"], "stopped");
    assert_eq!(family.list().await.len(), 2);
    let archived = family.archive(json!({"ids": [id(&child)]})).await;
    assert_eq!(archived["archived"], json!([id(&child)]));
}

/// A child can go on by itself after a turn that its parent has read. That it did is not read yet.
#[tokio::test]
async fn all_read_leaves_a_child_that_went_on_by_itself() {
    let family = Family::new("bypassPermissions").await;
    let child = family.child("Tests").await;
    family.end(&child, "They run in the background.").await;
    family.read(&child).await;
    let running = SessionEvent::Status(ThreadStatus::Running);
    family.setup.emit("s2", running);
    family.answer(&child, "They fail.");
    until(|| child.state.lock().unwrap().asks.unread.len() == 1).await;
    let list = family.list().await;
    assert_eq!(list[0]["unread_turns"], json!([2]));
    let archived = family.archive(json!({"all_read": true})).await;
    assert_eq!(archived["archived"], json!([]));
    assert_eq!(
        archived["skipped"][0]["reason"],
        "You have not read its reply"
    );
    assert_eq!(family.read(&child).await["reply"], "They fail.");
}
