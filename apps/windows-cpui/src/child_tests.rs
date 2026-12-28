use super::*;
use crate::backend::Command;
use arco_proto::{Item, ItemKind, ThreadSummary};

fn summary(id: &str, parent: Option<&str>) -> ThreadSummary {
    serde_json::from_value(json!({"id":id,"nativeId":id,"agentId":"codex","title":id,"cwd":format!("C:/{id}"),"createdAt":1,"updatedAt":2,"source":"cli","status":"idle","live":false,"resumable":true,"childCount":1,"archived":false,"parent":parent.map(|id|json!({"threadId":id,"callId":null,"confidence":"heuristic"}))})).unwrap()
}
fn app() -> Conversation {
    let mut app = Conversation::default();
    app.product.connected = true;
    app.product.ready = true;
    app.product.prefs =
        json!({"language":"en","theme":"light","themeId":"default","chatFontSize":14.});
    app.product.settings = serde_json::to_value(arco_proto::rpc::Settings::default()).unwrap();
    app.selected = "parent".into();
    app.generation = 7;
    let thread = summary("parent", None);
    app.product.thread = Some(thread.clone());
    app.upsert(vec![thread]);
    app.drafts.insert("parent".into(), "keep draft 中文".into());
    app
}
fn opened(id: &str, seq: u64, items: Value, more: bool) -> Value {
    json!({"thread":summary(id,Some("parent")),"seq":seq,"items":items,"hasMore":more,"options":[],"commands":[],"queue":[],"usage":arco_proto::ThreadUsage::default()})
}
fn answer(id: &str, ordinal: u64, text: &str) -> Item {
    Item {
        id: id.into(),
        ordinal,
        ts: None,
        turn_id: None,
        kind: ItemKind::AgentMessage {
            text: text.into(),
            streaming: true,
        },
    }
}
fn tool(status: ToolStatus) -> ToolCall {
    serde_json::from_value(json!({"callId":"launch","kind":"agent","title":"spawn","status":status,"content":[],"locations":[],"childThreadIds":["child"]})).unwrap()
}

#[test]
fn script_child_uses_the_task_and_background_receipts_do_not_mean_done() {
    let mut c = tool(ToolStatus::Completed);
    c.kind = arco_proto::ToolKind::Execute;
    c.input = Some(json!({"toolSummary":"Generate figure 3.2"}));
    c.output = Some(json!({"backgroundTaskId":"job"}));
    let mut child = summary("child", Some("parent"));
    child.title = "Codex thread".into();
    assert_eq!(task_title(Some(&child), Some(&c)), "Generate figure 3.2");
    child.title = "User title".into();
    assert_eq!(task_title(Some(&child), Some(&c)), "User title");
    assert_eq!(outcome(Some(ThreadStatus::Idle), Some(&c), false), None);
    assert_eq!(
        outcome(Some(ThreadStatus::Running), Some(&c), false),
        Some(Outcome::Running)
    );
}

#[test]
fn cold_parent_links_load_missing_child_titles_once_and_follow_the_cursor() {
    let mut app = app();
    app.product.connected = true;
    let link = item_for_child_link();
    app.set_item(link.clone());
    let read = app.product.next;
    app.set_item(link);
    assert_eq!(app.product.next, read);
    app.receive_reply(read, json!({"threads":[], "nextCursor":"more"}));
    assert_eq!(app.product.next, read + 1);
    let mut child = summary("child", Some("parent"));
    child.title = "desktop_relay".into();
    app.receive_reply(read + 1, json!({"threads":[child],"nextCursor":null}));
    assert_eq!(
        app.catalog[app.product.catalogue.ids["child"]].title,
        "desktop_relay"
    );
    app.set_item(item_for_child_link());
    assert_eq!(app.product.next, read + 1);
}

fn item_for_child_link() -> Item {
    Item {
        kind: ItemKind::ToolCall(tool(ToolStatus::Completed)),
        ..answer("launch", 1, "")
    }
}

#[test]
fn child_outcomes_follow_replacements_and_resume_results() {
    let mut events = crate::work_projection::Projection::default();
    let mut call = tool(ToolStatus::Completed);
    call.output = Some(json!({"agentThreadId":"child"}));
    call.title = "started".into();
    events.observe_child_activity(3, &call);
    call.status = ToolStatus::Failed;
    call.output = None;
    assert_eq!(
        resolved_outcome(
            Some(ThreadStatus::Idle),
            Some(&call),
            false,
            events.latest_child_outcome("child", "parent")
        ),
        Some(Outcome::Failed)
    );
    events.observe_child_activity(3, &call);
    assert_eq!(
        events.latest_child_outcome("child", "parent"),
        Some(Outcome::ChildError)
    );
    assert_eq!(
        resolved_outcome(
            Some(ThreadStatus::Running),
            None,
            false,
            Some(Outcome::ChildError)
        ),
        Some(Outcome::Running)
    );
    call.status = ToolStatus::Completed;
    call.name = Some("resumeAgent".into());
    call.output = Some(json!({"child":{"status":"running"}}));
    events.observe_child_activity(4, &call);
    assert_eq!(
        events.latest_child_outcome("child", "parent"),
        Some(Outcome::Running)
    );
}

#[test]
fn a_child_that_codex_runs_itself_is_one_line_and_its_end_needs_none() {
    let step = |title: &str, name: Option<&str>| {
        let mut call = tool(ToolStatus::Completed);
        call.title = title.into();
        call.name = name.map(str::to_owned);
        call.output = Some(json!({"agentThreadId":"child"}));
        call
    };
    let started = step("started", None);
    assert!(is_start(&started) && !is_end(&started));
    assert!(!is_start(&step("interacted", None)));
    for (title, hidden) in [
        ("interacted", false),
        ("completed", true),
        ("interrupted", true),
    ] {
        let mut item: Item = answer("report", 2, "");
        item.kind = ItemKind::ToolCall(step(title, None));
        assert_eq!(is_end(&step(title, None)), hidden, "{title}");
        let shown = crate::work_projection::Metadata::new(&item);
        assert_eq!(shown.is_hidden(), hidden, "{title}");
    }
    let mut own = step("completed", None);
    own.output = Some(json!({}));
    assert!(!is_end(&own), "a step of its own");
    crate::assets::set_current(&json!({"language":"en"}), false);
    assert_eq!(
        tool_title(&step("wait", Some("wait"))).as_deref(),
        Some("Waiting for child sessions")
    );
    assert_eq!(
        tool_title(&step("interacted", None)).as_deref(),
        Some("Message child session")
    );
    assert_eq!(tool_title(&started), None);

    // Nobody saw how it ended once its parent's session was gone, so it does not run for ever.
    let stored = summary("child", Some("parent"));
    let shown = |settled, latest| {
        let status = known_status(Some(&stored), settled);
        resolved_outcome(status, Some(&started), false, Some(latest))
    };
    assert_eq!(shown(false, Outcome::Running), Some(Outcome::Running));
    assert_eq!(shown(true, Outcome::Running), None);
    assert_eq!(shown(true, Outcome::Completed), Some(Outcome::Completed));
}

#[test]
fn the_clock_of_a_child_begins_with_its_first_step() {
    let mut timeline = Timeline::default();
    let mut item = |ordinal: u64, ts: Option<i64>, kind: Value| {
        let mut value = json!({"id":format!("i{ordinal}"),"ordinal":ordinal,"ts":ts,"turnId":null});
        value
            .as_object_mut()
            .unwrap()
            .extend(kind.as_object().unwrap().clone());
        timeline.set_live(serde_json::from_value(value).unwrap());
        (timeline.turn_began(true), timeline.turn_began(false))
    };
    let thought = |text: &str| json!({"type":"reasoning","text":text,"streaming":false});
    let said = json!({"type":"user_message","content":[{"type":"text","text":"Hurry"}]});
    assert_eq!(item(1, None, thought("a")), (None, None));
    assert_eq!(item(2, Some(20), thought("b")), (Some(20), Some(20)));
    // What the user says to a child comes in the middle of its turn, and begins any other.
    assert_eq!(item(3, Some(30), said.clone()), (Some(20), Some(30)));
    assert_eq!(item(4, Some(40), thought("c")), (Some(20), Some(30)));
    let end = json!({"type":"turn_end","stopReason":"end_turn","usage":null,"durationMs":1});
    assert_eq!(item(5, Some(50), end), (None, None));
    assert_eq!(item(6, Some(60), said), (Some(60), Some(60)));
    assert_eq!(item(7, Some(70), thought("d")), (Some(70), Some(60)));
}

#[test]
fn outcome_precedence_never_infers_completion_from_idle() {
    let mut spawn = tool(ToolStatus::Completed);
    spawn.name = Some("spawnAgent".into());
    assert_eq!(
        outcome(Some(ThreadStatus::Idle), Some(&spawn), false),
        Some(Outcome::Running)
    );
    let mut events = crate::work_projection::Projection::default();
    spawn.name = None;
    spawn.output = Some(json!({"agentThreadId":"child"}));
    for activity in ["started", "interacted"] {
        spawn.title = activity.into();
        assert_eq!(
            outcome(Some(ThreadStatus::Idle), Some(&spawn), false),
            Some(Outcome::Running)
        );
        events.observe_child_activity(3, &spawn);
        assert_eq!(
            events.latest_child_outcome("codex:child", "codex:parent"),
            Some(Outcome::Running)
        );
    }
    spawn.title = "completed".into();
    events.observe_child_activity(10, &spawn);
    spawn.title = "started".into();
    events.observe_child_activity(1, &spawn);
    assert_eq!(
        events.latest_child_outcome("codex:child", "codex:parent"),
        Some(Outcome::Completed)
    );
    spawn.title = "completed".into();
    assert_eq!(
        outcome(Some(ThreadStatus::Idle), Some(&spawn), false),
        Some(Outcome::Completed)
    );
    assert_eq!(outcome(Some(ThreadStatus::Idle), None, false), None);
    assert_eq!(
        outcome(
            Some(ThreadStatus::Running),
            Some(&tool(ToolStatus::Failed)),
            true
        ),
        Some(Outcome::Failed)
    );
    assert_eq!(
        outcome(
            Some(ThreadStatus::Error),
            Some(&tool(ToolStatus::Cancelled)),
            true
        ),
        Some(Outcome::ChildError)
    );
    assert_eq!(
        outcome(
            Some(ThreadStatus::Running),
            Some(&tool(ToolStatus::Cancelled)),
            true
        ),
        Some(Outcome::Cancelled)
    );
    assert_eq!(
        outcome(
            Some(ThreadStatus::AwaitingInput),
            Some(&tool(ToolStatus::Completed)),
            false
        ),
        Some(Outcome::Waiting)
    );
    assert_eq!(
        outcome(
            Some(ThreadStatus::Idle),
            Some(&tool(ToolStatus::Completed)),
            true
        ),
        Some(Outcome::Running)
    );
    assert_eq!(
        outcome(
            Some(ThreadStatus::Idle),
            Some(&tool(ToolStatus::Completed)),
            false
        ),
        Some(Outcome::Completed)
    );
}
/// The step that started a child only says that it did. What became of it is up to the child.
#[test]
fn a_child_that_arco_runs_is_done_only_if_it_ended_well() {
    use arco_proto::{LastTurn, StopReason};
    let step = |status| {
        let mut call = tool(status);
        call.name = Some(arco_proto::START_CHILD_TOOL.into());
        call
    };
    let child = |status, end: Option<StopReason>, reply: Option<&str>| {
        let mut child = summary("child", Some("parent"));
        child.parent.as_mut().unwrap().delegated = true;
        (child.status, child.live) = (status, true);
        child.preview = reply.map(str::to_owned);
        child.last_turn = end.map(|stop_reason| LastTurn {
            stop_reason,
            ended_at: 1,
            error: None,
            for_user: false,
        });
        child
    };
    let shown = |child: Option<&ThreadSummary>, call: Option<&ToolCall>| {
        child_outcome(child, true, call, false, None)
    };
    use ThreadStatus::{AwaitingInput, Error, Idle, Running};
    let started = step(ToolStatus::Completed);
    for (status, end, expected) in [
        (Idle, Some(StopReason::EndTurn), Some(Outcome::Completed)),
        (Idle, Some(StopReason::Cancelled), Some(Outcome::Cancelled)),
        (Error, Some(StopReason::Error), Some(Outcome::ChildError)),
        (Idle, Some(StopReason::MaxTokens), Some(Outcome::CutShort)),
        (Idle, Some(StopReason::Refusal), Some(Outcome::Refused)),
        (Error, None, Some(Outcome::ChildError)),
        (Running, None, Some(Outcome::Running)),
        (AwaitingInput, None, Some(Outcome::Waiting)),
        (Idle, None, None),
    ] {
        // An earlier turn can have left a reply.
        let reply = end.is_some().then_some("### Done");
        let child = child(status, end, reply);
        assert_eq!(shown(Some(&child), Some(&started)), expected, "{status:?}");
        // The user started this one, so there is no step.
        assert_eq!(shown(Some(&child), None), expected, "{status:?}");
    }
    assert_eq!(shown(None, Some(&started)), None, "nobody knows yet");
    // The agent did not get the next message.
    let mut unreachable = child(Error, Some(StopReason::EndTurn), Some("### Done"));
    unreachable.last_turn.as_mut().unwrap().error = Some("The agent is gone".into());
    assert_eq!(
        shown(Some(&unreachable), Some(&started)),
        Some(Outcome::ChildError)
    );

    // Before Arco kept how a turn ended, a complete reply was all that it had.
    let earlier = child(Idle, None, Some("### Done"));
    assert_eq!(
        shown(Some(&earlier), Some(&started)),
        Some(Outcome::Completed)
    );
    // Whoever stopped the parent or its step did not stop the child.
    let done = child(Idle, Some(StopReason::EndTurn), None);
    let works = child(Running, None, None);
    for status in [ToolStatus::Cancelled, ToolStatus::Failed] {
        let step = step(status);
        assert_eq!(shown(Some(&done), Some(&step)), Some(Outcome::Completed));
        assert_eq!(shown(Some(&works), Some(&step)), Some(Outcome::Running));
    }
    let never = child(Idle, None, None);
    let failed = step(ToolStatus::Failed);
    assert_eq!(shown(Some(&never), Some(&failed)), Some(Outcome::Failed));
}

#[test]
fn qualified_activity_and_actual_execution_time_are_child_specific() {
    let mut c = tool(ToolStatus::Completed);
    c.child_thread_ids = vec!["codex:a".into()];
    c.title = "spawnAgent".into();
    c.input = Some(json!("\n核对章节。更多要求"));
    assert_eq!(task_description(&c), Some("核对章节。"));
    c.input = Some(json!({"prompt":"核对章节\n更多要求"}));
    assert_eq!(task_description(&c), Some("核对章节"));
    c.title = "completed".into();
    c.output = Some(json!({"agentThreadId":"a"}));
    let mut events = crate::work_projection::Projection::default();
    events.observe_child_activity(1, &c);
    assert_eq!(
        events.latest_child_outcome("codex:a", "custom:p"),
        Some(Outcome::Completed)
    );
    assert_eq!(events.latest_child_outcome("custom:a", "custom:p"), None);
    c.child_thread_ids.push("custom:a".into());
    c.title = "failed".into();
    events.observe_child_activity(2, &c);
    assert_eq!(events.latest_child_outcome("custom:a", "custom:p"), None);
    c.kind = arco_proto::ToolKind::Execute;
    c.input = Some(json!({"startedAtMs":31000,"completedAtMs":41000}));
    assert_eq!(
        crate::tool_terminal::duration(&c, Some(1000)).as_deref(),
        Some("10.0s")
    );
    c.output = Some(json!("Command running in background with ID: job-1"));
    assert_eq!(outcome(None, Some(&c), false), None);
    c.output = Some(json!({"rawOutput":{"exit_code":1}}));
    assert_eq!(outcome(None, Some(&c), false), Some(Outcome::ChildError));
    c.output = None;
    for (code, result) in [(0, Outcome::Completed), (1, Outcome::ChildError)] {
        c.content = vec![arco_proto::ToolContent::Terminal {
            command: None,
            cwd: None,
            output: String::new(),
            output_deferred: None,
            exit_code: Some(code),
        }];
        assert_eq!(outcome(None, Some(&c), false), Some(result));
    }
}

#[test]
fn provider_qualified_failures_and_confirmed_exit_codes_are_independent() {
    let mut events = crate::work_projection::Projection::default();
    let mut c = tool(ToolStatus::Failed);
    c.child_thread_ids = vec!["codex:abc".into()];
    events.observe_child_activity(5, &c);
    assert_eq!(
        events.latest_child_outcome("codex:abc", "agy:p"),
        Some(Outcome::ChildError)
    );
    assert_eq!(events.latest_child_outcome("custom:abc", "agy:p"), None);
    c.kind = arco_proto::ToolKind::Execute;
    c.status = ToolStatus::Completed;
    c.output = Some(json!({"backgroundTaskId":"job"}));
    c.content = vec![arco_proto::ToolContent::Terminal {
        command: None,
        cwd: None,
        output: String::new(),
        output_deferred: None,
        exit_code: Some(0),
    }];
    assert_eq!(outcome(None, Some(&c), false), Some(Outcome::Completed));
}

#[test]
fn nested_preview_keeps_its_direct_parent_across_reload() {
    let mut app = app();
    app.open_child("b".into(), None);
    let mut call = tool(ToolStatus::Completed);
    call.child_thread_ids = vec!["c".into()];
    call.input = Some(json!({"description":"Check diagram"}));
    let launch = Item {
        kind: ItemKind::ToolCall(call),
        ..answer("launch", 1, "")
    };
    app.receive_reply(app.product.next, opened("b", 1, json!([launch]), false));
    app.finish_history_for_test();
    app.preview_from_drawer("c".into());
    app.reload_child();
    let mut child = summary("c", Some("b"));
    child.title = "Codex thread".into();
    assert_eq!(app.drawer_title(Some(&child)), "Check diagram");
    assert_eq!(
        app.child.nested.as_ref().unwrap().outcome,
        Some(Outcome::Completed)
    );
    assert_eq!(app.selected, "parent");
    assert_eq!(app.child.id, "c");
    app.close_child();
    assert!(app.child.nested.is_none());
}

#[test]
fn stale_peeks_and_gapped_streams_preserve_the_primary_conversation() {
    let mut app = app();
    app.bookmarks
        .insert("parent".into(), crate::reading::Place::item(9, 0, -4.));
    app.open_child("old".into(), None);
    let old = app.product.next;
    app.open_child("child".into(), Some("parent".into()));
    let current = app.product.next;
    app.receive_reply(
        old,
        opened("old", 1, json!([answer("old", 1, "wrong")]), false),
    );
    app.finish_history_for_test();
    assert_eq!(app.child.id, "child");
    assert!(app.child.timeline.rows.is_empty());
    app.receive_reply(
        current,
        opened("child", 10, json!([answer("a", 1, "first")]), true),
    );
    app.finish_history_for_test();
    app.child_event(
        11,
        ThreadEvent::TextDelta {
            item_id: "a".into(),
            delta: " second".into(),
        },
    );
    assert_eq!(app.child.seq, 11);
    app.child.bookmark = Some(crate::reading::Place::item(1, 0, -3.));
    app.child.disclosures.insert(
        "launch".into(),
        work_log::Disclosure {
            expanded: true,
            raw: true,
        },
    );
    let epoch = app.child.epoch;
    app.child_event(
        13,
        ThreadEvent::TextDelta {
            item_id: "a".into(),
            delta: " gap".into(),
        },
    );
    assert!(app.child.epoch > epoch && app.child.opening);
    assert_eq!(
        app.child.restore,
        Some(crate::reading::Place::item(1, 0, -3.))
    );
    assert!(app.child.disclosures["launch"].expanded);
    assert_eq!(app.selected, "parent");
    assert_eq!(app.generation, 7);
    assert_eq!(app.drafts["parent"], "keep draft 中文");
    assert_eq!(
        app.bookmarks["parent"],
        crate::reading::Place::item(9, 0, -4.)
    );
    let pending = app.product.next;
    app.close_child();
    app.receive_reply(pending, opened("child", 20, json!([]), false));
    app.finish_history_for_test();
    assert!(!app.child.visible());
    assert!(app.child.timeline.rows.is_empty());
}
#[test]
fn snapshot_replay_deduplicates_events_and_bounds_the_opening_queue() {
    let mut app = app();
    app.open_child("child".into(), None);
    let request = app.product.next;
    send_child_updates(&mut app);
    app.receive_reply(
        request,
        opened("child", 10, json!([answer("a", 1, "first")]), false),
    );
    app.finish_history_for_test();
    assert_eq!(app.child.seq, 11);
    assert!(app.child.pending.is_empty());
    assert_eq!(app.child.pending.bytes, 0);
    let text = app.child.timeline.selection_text(cpui::SelectionRange {
        start: cpui::SelectionPoint {
            order: [1, 0, 0],
            byte: 0,
        },
        end: cpui::SelectionPoint {
            order: [1, 0, 0],
            byte: usize::MAX,
        },
    });
    assert_eq!(text, "first next");
    for large in [false, true] {
        app.reload_child();
        let epoch = app.child.epoch;
        let request = app.product.next;
        if large {
            app.child_event(
                1,
                ThreadEvent::TextDelta {
                    item_id: "a".into(),
                    delta: "x".repeat(4 * 1024 * 1024),
                },
            );
        } else {
            for seq in 1..=crate::history_load::PENDING_EVENTS as u64 + 1 {
                app.child_event(seq, ThreadEvent::Options { options: vec![] });
            }
        }
        assert!(app.child.pending.resync);
        assert!(app.child.pending.is_empty());
        app.receive_reply(request, opened("child", 999, json!([]), false));
        app.finish_history_for_test();
        assert!(app.child.epoch > epoch && app.child.opening);
        assert!(!app.child.pending.resync);
    }
}

fn send_child_updates(app: &mut Conversation) {
    app.child_event(
        10,
        ThreadEvent::TextDelta {
            item_id: "a".into(),
            delta: " duplicate".into(),
        },
    );
    app.child_event(
        11,
        ThreadEvent::TextDelta {
            item_id: "a".into(),
            delta: " next".into(),
        },
    );
}
#[test]
fn directory_retry_keeps_loaded_children_and_retries_only_the_failed_cursor() {
    let mut app = app();
    app.open_children("parent".into());
    let epoch = app.child.epoch;
    app.receive_reply(
        app.product.next,
        json!({"threads":[summary("first",Some("parent"))],"nextCursor":"second-page"}),
    );
    app.child_earlier();
    app.reject_reply(app.product.next, "busy".into(), "busy".into());
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.retry_child_read();
    app.child_earlier();
    let Command::Rpc(request, "threads.list", params) = commands.try_recv().unwrap() else {
        panic!("directory read expected")
    };
    assert!(commands.try_recv().is_err());
    assert_eq!(params["parentId"], "parent");
    assert_eq!(params["cursor"], "second-page");
    assert!(app.child.error.is_empty() && app.child.loading);
    assert_eq!(epoch, app.child.epoch);
    app.receive_reply(
        request,
        json!({"threads":[summary("second",Some("parent"))],"nextCursor":"second-page"}),
    );
    assert!(app.child.cursor.is_none() && !app.child.loading);
    assert_eq!(app.child.directory.members.len(), 2);
}

#[test]
fn child_history_retry_preserves_the_snapshot_and_scroll_context() {
    let mut app = app();
    app.child.id = "child".into();
    app.child.has_more = true;
    app.child.history_before = Some(30);
    app.child.snapshot_seq = 73;
    app.child_earlier();
    app.reject_reply(app.product.next, "busy".into(), "busy".into());
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.retry_child_read();
    let Command::Rpc(_, "threads.items", params) = commands.try_recv().unwrap() else {
        panic!("history page expected")
    };
    assert_eq!(params["before"], 30);
    assert_eq!(params["snapshotSeq"], 73);
    assert!(app.child.error.is_empty() && app.child.loading);
}

#[test]
fn interrupted_child_pages_retry_from_the_last_complete_cursor() {
    let items = |from, to| {
        let rows: Vec<_> = (from..=to)
            .map(|n| answer(&format!("m{n}"), n, "Body"))
            .collect();
        json!(rows)
    };
    for replacing in [false, true] {
        let mut app = app();
        app.open_child("child".into(), None);
        app.receive_reply(app.product.next, opened("child", 1, items(4, 6), true));
        app.finish_history_for_test();
        let earlier = json!({"items":items(1, 3),"hasMore":false});
        if replacing {
            app.reload_child();
            app.receive_reply(app.product.next, opened("child", 2, items(1, 6), false));
        } else {
            app.child_earlier();
            app.receive_reply(app.product.next, earlier.clone());
        }
        // Apply just the first row before cancelling the rest of the worker's page.
        let first = if replacing { 1 } else { 3 };
        let item = answer(&format!("m{first}"), first, "Body");
        let prepared = crate::timeline::prepare_history(&item);
        app.child_apply_history_item(None, item, prepared);
        assert_eq!(app.child_history_cursor(), (Some(4), true));
        assert_eq!(app.child.timeline.ordinal("m6"), Some(6));
        app.reload_child();
        app.receive_reply(app.product.next, opened("child", 8, items(5, 7), true));
        app.finish_history_for_test();
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.child_earlier();
        let Command::Rpc(id, "threads.items", params) = commands.try_recv().unwrap() else {
            panic!("history page expected")
        };
        assert_eq!(params["before"], 4);
        assert_eq!(params["snapshotSeq"], 8);
        app.receive_reply(id, earlier);
        app.finish_history_for_test();
        assert_eq!(app.child.timeline.item_count(), 7);
        assert_eq!(app.child_history_cursor(), (Some(1), false));
    }
}

fn child_permission() -> Item {
    serde_json::from_value(json!({
        "id":"old", "ordinal":1, "type":"request", "requestId":"old",
        "title":"Allow?", "body":{"type":"permission", "options":[]}
    }))
    .unwrap()
}

#[test]
fn child_reopen_rechecks_requests_and_edits_outside_the_tail() {
    for (pending, edited) in [(true, false), (false, false), (true, true)] {
        let mut app = app();
        app.open_child("child".into(), None);
        let tail = answer("tail", 11, "Tail");
        let mut page = opened("child", 1, json!([answer("prefix", 10, "Old"), tail]), true);
        page["pendingRequests"] = json!([child_permission()]);
        app.receive_reply(app.product.next, page);
        app.finish_history_for_test();
        app.reload_child();
        if edited {
            app.child_event(
                2,
                ThreadEvent::ItemUpdated {
                    item: answer("prefix", 10, "Changed"),
                },
            );
        }
        let mut page = opened("child", 2, json!([tail]), true);
        if pending {
            page["pendingRequests"] = json!([child_permission()]);
        }
        app.receive_reply(app.product.next, page);
        app.finish_history_for_test();
        assert_eq!(app.child.timeline.requests.contains_key("old"), pending);
        let keep = pending && !edited;
        assert_eq!(app.child.timeline.ordinal("prefix").is_some(), keep);
        assert_eq!(app.child.history_before, Some(if keep { 10 } else { 11 }));
    }
}

#[test]
fn a_late_child_page_cannot_revive_a_resolved_request() {
    let mut app = app();
    app.open_child("child".into(), None);
    let mut page = opened("child", 1, json!([answer("tail", 2, "Tail")]), true);
    page["pendingRequests"] = json!([child_permission()]);
    app.receive_reply(app.product.next, page);
    app.finish_history_for_test();
    app.child_earlier();
    let mut item = child_permission();
    let ItemKind::Request(request) = &mut item.kind else {
        unreachable!()
    };
    request.resolution = Some(arco_proto::RequestResolution::Cancelled);
    app.child_event(2, ThreadEvent::ItemUpdated { item });
    app.receive_reply(
        app.product.next,
        json!({"items":[child_permission()],"hasMore":false}),
    );
    app.finish_history_for_test();
    assert!(app.child.timeline.requests.is_empty());
    assert_eq!(app.child.timeline.ordinal("old"), Some(1));
    assert_eq!(app.child_history_cursor(), (Some(1), false));
}

#[test]
fn a_child_gap_refreshes_the_bookmark_without_losing_live_text() {
    let mut app = app();
    app.open_child("child".into(), None);
    let tail = answer("tail", 11, "New");
    let page = opened("child", 1, json!([answer("old", 10, "Old"), tail]), true);
    app.receive_reply(app.product.next, page);
    app.finish_history_for_test();
    app.child.bookmark = Some(Place::item(10, 0, 0.));
    app.child_event(3, ThreadEvent::Queue { messages: vec![] });
    app.receive_reply(app.product.next, opened("child", 3, json!([tail]), true));
    app.finish_history_for_test();
    assert!(app.child.loading);
    assert_eq!(app.child.timeline.ordinal("old"), Some(10));
    assert!(!app.child.clear_selection);
    app.child_event(
        4,
        ThreadEvent::TextDelta {
            item_id: "tail".into(),
            delta: " text".into(),
        },
    );
    app.receive_reply(
        app.product.next,
        json!({
            "items":[answer("changed", 10, "Changed")], "hasMore":false
        }),
    );
    app.finish_history_for_test();
    assert_eq!(app.child.timeline.ordinal("old"), None);
    assert_eq!(app.child.timeline.ordinal("changed"), Some(10));
    assert!(app.child.clear_selection);
    assert_eq!(app.child.timeline.last_text(), "New text");
    assert_eq!(app.child_history_cursor(), (Some(10), false));
}

#[test]
fn covered_child_events_release_their_budget_before_preparation() {
    let mut app = app();
    app.open_child("child".into(), None);
    let last = crate::history_load::PENDING_EVENTS as u64;
    for seq in 1..=last {
        app.child_event(seq, ThreadEvent::Queue { messages: vec![] });
    }
    app.receive_reply(app.product.next, opened("child", last, json!([]), false));
    assert!(app.child.pending.is_empty());
    assert_eq!(app.child.pending.bytes, 0);
    app.child_event(
        last + 1,
        ThreadEvent::ItemAdded {
            item: answer("new", 1, "New"),
        },
    );
    app.finish_history_for_test();
    assert_eq!(app.child.seq, last + 1);
    assert_eq!(app.child.timeline.ordinal("new"), Some(1));
}

#[test]
fn directory_resync_replaces_members_and_drops_late_pages() {
    let mut app = app();
    app.open_children("parent".into());
    let old = app.product.next;
    app.receive_reply(
        old,
        json!({"threads":[summary("old",Some("parent"))],"nextCursor":"next"}),
    );
    assert_eq!(app.child.cursor.as_deref(), Some("next"));
    app.child_directory_page();
    let late = app.product.next;
    app.reload_child();
    let current = app.product.next;
    app.receive_reply(
        current,
        json!({"threads":[summary("new",Some("parent"))],"nextCursor":null}),
    );
    app.receive_reply(
        late,
        json!({"threads":[summary("late",Some("parent"))],"nextCursor":"stale"}),
    );
    app.child.directory.refresh(
        "parent",
        app.product.catalogue.clock,
        app.child.directory_started,
        &app.product.catalogue.changes,
        &app.catalog,
        &app.timeline,
    );
    assert_eq!(app.child.directory.children, vec!["new"]);
    assert!(app.child.cursor.is_none());
    assert!(!app.child.loading);
    assert_eq!(app.selected, "parent");
}
#[test]
fn child_relative_links_use_its_working_directory() {
    let mut app = app();
    app.open_child("child".into(), None);
    app.open_link_at("src/main.rs", "C:/child".into());
    assert_eq!(app.workspace.cwd, "C:/child");
    assert!(!app.child.visible());
    assert_eq!(
        app.product.thread.as_ref().unwrap().cwd.as_deref(),
        Some("C:/parent")
    );
    assert_eq!(app.selected, "parent");
    assert_eq!(app.drafts["parent"], "keep draft 中文");
}
#[test]
fn inspector_width_uses_the_original_independent_drawer_preference() {
    assert_eq!(drawer_width(1280., 1024., None), 480.);
    assert_eq!(drawer_width(800., 544., None), 480.);
    assert_eq!(drawer_width(1280., 1024., Some(f32::NAN)), 480.);
    assert_eq!(drawer_width(1280., 1024., Some(10000.)), 921.);
    assert_eq!(drawer_width(1280., 1024., Some(10.)), 340.);
}

#[test]
fn secondary_history_matches_json_after_late_opens_and_pages() {
    use crate::backend::{HistoryReply, Update};
    let mut direct = app();
    let mut wire = app();
    let mut seed = 11u32;
    for turn in 0..24 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let name = format!("child-{turn}");
        for target in [&mut direct, &mut wire] {
            target.open_child(name.clone(), None);
        }
        let id = direct.product.next;
        let snapshot = opened(&name, turn, json!([answer("tail", 100, "中文🏡")]), true);
        if seed.is_multiple_of(3) {
            for target in [&mut direct, &mut wire] {
                target.close_child();
            }
        }
        direct.update_model(Update::History(
            id,
            HistoryReply::Opened(Box::new(serde_json::from_value(snapshot.clone()).unwrap())),
        ));
        wire.receive_reply(id, snapshot);
        for target in [&mut direct, &mut wire] {
            target.finish_history_for_test();
        }
        assert_eq!(direct.child.id, wire.child.id);
        assert_eq!(direct.child.seq, wire.child.seq);
        assert_eq!(direct.child.history_before, wire.child.history_before);
        for i in 0..3 {
            let ordinal = 90 - i * 10;
            let value =
                json!({"items":[answer(&format!("item-{i}"),ordinal,"before")],"hasMore":i<2});
            let epoch = direct
                .child
                .epoch
                .saturating_sub(u64::from(seed & (1 << i) != 0));
            direct.child_reply(
                epoch,
                Read::Earlier,
                HistoryReply::Items(serde_json::from_value(value.clone()).unwrap()),
            );
            wire.child_reply(epoch, Read::Earlier, value);
            for target in [&mut direct, &mut wire] {
                target.finish_history_for_test();
            }
            assert_eq!(
                direct.child.timeline.item_count(),
                wire.child.timeline.item_count()
            );
            assert_eq!(direct.child.timeline.oldest, wire.child.timeline.oldest);
            assert_eq!(direct.child.history_before, wire.child.history_before);
            assert_eq!(direct.child.has_more, wire.child.has_more);
        }
    }
}

#[test]
fn old_live_updates_do_not_skip_unloaded_history_in_either_view() {
    let mut app = app();
    app.open_child("child".into(), None);
    let request = app.product.next;
    app.receive_reply(
        request,
        opened("child", 10, json!([answer("recent", 801, "tail")]), true),
    );
    app.finish_history_for_test();
    app.child_event(
        11,
        ThreadEvent::ItemUpdated {
            item: answer("old", 10, "old update"),
        },
    );
    assert_eq!(app.child.history_before, Some(801));
    assert_eq!(app.child.timeline.oldest, Some(10));
    app.child_reply(
        app.child.epoch,
        Read::Earlier,
        json!({"items":[answer("middle",601,"earlier")],"hasMore":true}),
    );
    app.finish_history_for_test();
    assert_eq!(app.child.history_before, Some(601));
    let opened: arco_proto::rpc::ThreadOpenResult = serde_json::from_value(opened(
        "parent",
        10,
        json!([answer("recent", 801, "tail")]),
        true,
    ))
    .unwrap();
    app.update_model(crate::Update::opened(app.generation, opened));
    app.finish_history_for_test();
    app.set_item(answer("old", 10, "old update"));
    assert_eq!(app.history_before, Some(801));
    app.update_model(crate::Update::Earlier(
        app.generation,
        serde_json::from_value(json!({"items":[answer("middle",601,"earlier")],"hasMore":true}))
            .unwrap(),
    ));
    app.finish_history_for_test();
    assert_eq!(app.history_before, Some(601));
}

#[test]
fn a_failed_response_does_not_unlock_an_unrelated_history_read() {
    let mut app = app();
    app.open_child("child".into(), None);
    app.child.loading = true;
    app.child.responding.insert("request".into());
    app.child_rejected(
        app.child.epoch,
        Read::Respond {
            id: "request".into(),
        },
        "fixture",
        "Response failed".into(),
    );
    assert!(app.child.loading && app.child.opening);
    assert!(app.child.responding.is_empty());
    assert_eq!(app.child.error, "Response failed");
    app.child_reply(
        app.child.epoch,
        Read::Earlier,
        json!({"items":[],"hasMore":false}),
    );
    app.finish_history_for_test();
    assert_eq!(app.child.error, "Response failed");
    app.child_reply(
        app.child.epoch,
        Read::Respond {
            id: "request".into(),
        },
        json!({}),
    );
    app.finish_history_for_test();
    assert!(app.child.error.is_empty());
}

#[test]
fn child_relative_time_matches_the_original_rounding_boundaries() {
    let prefs = json!({"language":"en"});
    let now = 100_000_000;
    for (ms, expected) in [
        (44_499, "now"),
        (44_500, "1m"),
        (3_570_000, "1h"),
        (84_600_000, "1d"),
    ] {
        assert_eq!(relative_time(now - ms, now, &prefs), expected);
    }
    assert!(relative_time(0, now, &prefs).is_empty());
    assert!(relative_time(i64::MIN, now, &prefs).is_empty());
    assert!(month_day(i64::MAX, "en").is_empty());
}

#[cfg(not(windows))]
#[test]
fn child_month_day_changes_at_local_midnight_before_the_epoch() {
    let midnight = jiff::civil::date(1968, 3, 1)
        .at(0, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::system())
        .unwrap()
        .timestamp()
        .as_millisecond();
    let prefs = json!({"language":"en"});
    assert_eq!(relative_time(midnight - 1, 0, &prefs), "02-29");
    assert_eq!(relative_time(midnight, 0, &prefs), "03-01");
}

#[test]
fn directory_call_cache_is_invalidated_when_the_primary_timeline_is_rebuilt() {
    let mut app = app();
    let mut first = tool(ToolStatus::Failed);
    first.child_thread_ids = vec!["child".into()];
    app.timeline.set(Item {
        id: "first".into(),
        ordinal: 1,
        ts: None,
        turn_id: None,
        kind: ItemKind::ToolCall(first),
    });
    app.child
        .directory
        .refresh("parent", 1, 0, &HashMap::new(), &[], &app.timeline);
    assert_eq!(app.child.directory.calls["child"].1, "first");
    let mut timeline = Timeline::default();
    timeline.set(Item {
        id: "second".into(),
        ordinal: 1,
        ts: None,
        turn_id: None,
        kind: ItemKind::ToolCall(tool(ToolStatus::Completed)),
    });
    assert_eq!(app.timeline.tool_revision, timeline.tool_revision);
    // A staged replacement lands in the same generation after the old rows were drawn.
    app.child
        .directory
        .refresh("parent", 1, 0, &HashMap::new(), &[], &timeline);
    assert_eq!(app.child.directory.calls["child"].1, "second");
}

#[path = "child_tests/ui_tests.rs"]
#[cfg(windows)]
mod ui_tests;

#[test]
fn child_idle_suppresses_an_older_started_activity() {
    assert_eq!(
        resolved_outcome(
            Some(ThreadStatus::Idle),
            None,
            false,
            Some(Outcome::Running)
        ),
        None
    );
}
