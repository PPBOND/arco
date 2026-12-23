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
    // A child that Arco hosts outlives the parent's wait for it.
    let mut hosted = tool(ToolStatus::Failed);
    hosted.name = Some("arco_start_child".into());
    for (status, expected) in [
        (ThreadStatus::Running, Outcome::Running),
        (ThreadStatus::AwaitingInput, Outcome::Waiting),
        (ThreadStatus::Idle, Outcome::Failed),
    ] {
        assert_eq!(outcome(Some(status), Some(&hosted), false), Some(expected));
    }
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
    app.bookmarks.insert("parent".into(), (9, 0, -4.));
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
    app.child.bookmark = Some((1, 0, -3.));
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
    assert_eq!(app.child.restore, Some((1, 0, -3.)));
    assert!(app.child.disclosures["launch"].expanded);
    assert_eq!(app.selected, "parent");
    assert_eq!(app.generation, 7);
    assert_eq!(app.drafts["parent"], "keep draft 中文");
    assert_eq!(app.bookmarks["parent"], (9, 0, -4.));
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
    assert_eq!(app.child.pending_bytes, 0);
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
            for seq in 0..513 {
                app.child_event(seq, ThreadEvent::Options { options: vec![] });
            }
        }
        assert!(app.child.resync);
        assert!(app.child.pending.is_empty());
        app.receive_reply(request, opened("child", 999, json!([]), false));
        app.finish_history_for_test();
        assert!(app.child.epoch > epoch && app.child.opening);
        assert!(!app.child.resync);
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
        (app.product.catalogue.clock, app.generation),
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
        .refresh("parent", (1, 1), 0, &HashMap::new(), &[], &app.timeline);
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
    app.child
        .directory
        .refresh("parent", (1, 2), 0, &HashMap::new(), &[], &timeline);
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
