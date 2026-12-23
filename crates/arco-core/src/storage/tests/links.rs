use super::*;
use crate::links;
use crate::storage::relationships::{DEPENDENTS, LINK_CANDIDATES};

#[test]
fn two_parallel_acp_jobs_relink_live_and_after_history_reload() {
    use arco_proto::{ItemKind, ToolCall};
    let index = Index::temporary();
    let mut parent = batch_thread(0);
    parent.id = "antigravity:main".into();
    parent.agent_id = "antigravity".into();
    parent.native_id = "main".into();
    parent.cwd = Some(
        crate::files::normalize(std::path::Path::new("/project"))
            .to_string_lossy()
            .into_owned(),
    );
    let tool = |id: &str, file: &str| {
        let call: ToolCall = serde_json::from_value(serde_json::json!({
            "callId":id,"kind":"execute","title":"run_command","status":"completed",
            "input":{"CommandLine":format!("pwsh -File worker.ps1 -OutImage {file}.png")},
            "content":[],"locations":[],"childThreadIds":[]
        }))
        .unwrap();
        ItemKind::ToolCall(call)
    };
    let a = tool("a", "fig_1_3");
    let b = tool("b", "fig_3_2");
    let children = [("fig_1_3", "a"), ("fig_3_2", "b")];
    for (i, (file, _)) in children.iter().enumerate() {
        let mut child = batch_thread(i + 1);
        child.source = ThreadSource::Exec;
        child.cwd.clone_from(&parent.cwd);
        child.created_at = Some(1200 + i as i64 * 5000);
        index
            .index(
                &child,
                None,
                &Projection {
                    prompt: Some(format!("Write {file}.png")),
                    ..Default::default()
                },
                "child",
            )
            .unwrap();
    }
    let project = |a: &ItemKind, b: &ItemKind| {
        Projection::from_items(
            &parent,
            [
                ("first", a, Some(1000), Some("t")),
                ("second", b, Some(1000), Some("t")),
            ]
            .into_iter(),
            None,
        )
    };
    index
        .index(&parent, None, &project(&a, &b), "parent")
        .unwrap();
    let linked = index.children(&parent.id).unwrap();
    assert_eq!(linked.len(), 2);
    let replay = Projection::from_items(
        &parent,
        [
            ("first", &a, None, Some("t")),
            ("second", &b, None, Some("t")),
        ]
        .into_iter(),
        None,
    );
    index.index(&parent, None, &replay, "parent").unwrap();
    assert_eq!(index.children(&parent.id).unwrap(), linked);
    for (i, (_, id)) in children.iter().enumerate() {
        assert_eq!(linked[i].1.call_id.as_deref(), Some(*id));
    }
    for status in [
        arco_proto::ToolStatus::Failed,
        arco_proto::ToolStatus::Cancelled,
    ] {
        let mut failed = a.clone();
        let ItemKind::ToolCall(c) = &mut failed else {
            unreachable!()
        };
        c.status = status;
        let mut update = project(&failed, &b);
        update
            .calls
            .iter_mut()
            .find(|c| c.id == "b")
            .unwrap()
            .processes
            .push(("codex".into(), 1100));
        index.index(&parent, None, &update, "parent").unwrap();
        assert_eq!(index.children(&parent.id).unwrap(), linked);
    }
    let other = tool("c", "fig_1_3");
    let changes = index
        .index(&parent, None, &project(&other, &b), "parent")
        .unwrap();
    assert!(
        changes
            .upserted
            .iter()
            .any(|s| s.id == parent.id && s.child_count == 2)
    );
    assert_eq!(
        index.children(&parent.id).unwrap()[0].1.call_id.as_deref(),
        Some("c")
    );
}

#[test]
fn second_precision_launch_window_is_scoped_to_legacy_rows() {
    let (parent, children, mut projection) = launch_fixture(1650, links::LAUNCH_WINDOW);
    projection.calls.truncate(1);
    let mut legacy = children[1].clone();
    legacy.created_at = Some(1000);
    for reverse in [true, false] {
        for (mark, count) in [("seconds:abc", 1), ("precise", 0)] {
            let index = Index::temporary();
            if reverse {
                index.mark(&legacy, None, mark, "name").unwrap();
            }
            index.index(&parent, None, &projection, "parent").unwrap();
            if !reverse {
                index.mark(&legacy, None, mark, "name").unwrap();
            }
            assert_eq!(
                index.children(&parent.id).unwrap().len(),
                count,
                "{mark} reverse={reverse}"
            );
        }
    }
}

#[test]
fn direct_cli_replay_reuses_the_same_launch_only() {
    let index = Index::temporary();
    let (parent, children, _) = launch_fixture(1000, links::LAUNCH_WINDOW);
    let child = &children[1];
    index.mark(child, None, "m", "child").unwrap();
    let project = |command: &str, ts: Option<i64>| {
        let item = arco_proto::ItemKind::ToolCall(
            serde_json::from_value(serde_json::json!({
                "callId":"run","kind":"execute","title":command,"status":"in_progress",
                "content":[],"locations":[],"childThreadIds":[]
            }))
            .unwrap(),
        );
        Projection::from_items(&parent, [("tool", &item, ts, None)].into_iter(), None)
    };
    for (cmd, ts, count) in [
        ("codex exec -", Some(980), 1),
        ("codex exec -", None, 1),
        ("codex exec changed", None, 0),
    ] {
        index
            .index(&parent, None, &project(cmd, ts), "parent")
            .unwrap();
        assert_eq!(
            index.children(&parent.id).unwrap().len(),
            count,
            "{cmd} {ts:?}"
        );
    }
}

#[test]
fn qualified_children_preserve_their_provider_even_with_identical_native_ids() {
    let index = Index::temporary();
    let parent = batch_thread(0);
    let mut child = batch_thread(1);
    child.source = ThreadSource::Exec;
    child.created_at = Some(2000);
    let tool = arco_proto::ItemKind::ToolCall(
        serde_json::from_value(serde_json::json!({
            "callId":"launch", "kind":"agent", "title":"Launch", "status":"completed",
            "content":[], "locations":[], "childThreadIds":["claude:batch-1","codex:other"]
        }))
        .unwrap(),
    );
    let projection = Projection::from_items(
        &parent,
        [("tool", &tool, Some(1000), None)].into_iter(),
        None,
    );
    index.index(&parent, None, &projection, "parent").unwrap();
    index.mark(&child, None, "m", "unrelated").unwrap();
    assert!(index.children(&parent.id).unwrap().is_empty());
    child.id = "claude:batch-1".into();
    child.agent_id = "claude".into();
    index.mark(&child, None, "m", "matched").unwrap();
    assert_eq!(index.children(&parent.id).unwrap()[0].0, child.id);
}

#[test]
fn launch_windows_and_named_children_link_in_any_write_order_or_batch() {
    let (start, window) = (1_000_000, links::LAUNCH_WINDOW);
    let (parent, children, projection) = launch_fixture(start, window);
    use arco_proto::LinkConfidence::{Exact, Heuristic};
    let expected = vec![
        ("codex:Named".to_string(), Exact),
        ("codex:first".to_string(), Heuristic),
        ("codex:last".to_string(), Heuristic),
    ];
    let mark_children = |index: &Index| {
        for child in &children {
            index.mark(child, None, "mark", &child.title).unwrap();
        }
    };

    let children_first = Index::temporary();
    mark_children(&children_first);
    children_first
        .index(&parent, None, &projection, "parent")
        .unwrap();
    assert_eq!(linked(&children_first), expected);

    let parent_first = Index::temporary();
    parent_first
        .index(&parent, None, &projection, "parent")
        .unwrap();
    mark_children(&parent_first);
    assert_eq!(linked(&parent_first), expected);

    let history = |thread: &ThreadSummary, projection: &Projection| IndexedHistory {
        thread: thread.clone(),
        mark: "indexed".into(),
        projection: Projection {
            calls: projection.calls.clone(),
            ..Projection::default()
        },
        usage: arco_proto::ThreadUsage::default(),
        title: thread.title.clone(),
    };
    let mut histories: Vec<_> = children
        .iter()
        .map(|child| history(child, &Projection::default()))
        .collect();
    histories.push(history(&parent, &projection));
    for _ in 0..2 {
        let batched = Index::temporary();
        let changes = batched.index_histories(&histories).unwrap();
        assert_eq!(linked(&batched), expected);
        let mut published: Vec<_> = changes.upserted.iter().map(|t| t.id.as_str()).collect();
        published.sort_unstable();
        assert_eq!(published.len(), children.len() + 1, "{published:?}");
        histories.reverse();
    }

    check_link_plan(&parent_first, start, window);
}

fn launch_fixture(start: i64, window: i64) -> (ThreadSummary, [ThreadSummary; 5], Projection) {
    let make = |native: &str, source: ThreadSource, created: i64| {
        crate::service::summary(
            "codex",
            arco_agent_api::SessionRecord {
                native_id: native.into(),
                title: native.into(),
                preview: None,
                cwd: Some("/work".into()),
                created_at: Some(created),
                updated_at: created,
                source,
                origin: None,
                model: None,
                resumable: true,
                parent_native_id: None,
                internal: false,
            },
        )
    };
    let parent = make("parent", ThreadSource::Cli, 1);
    let children = [
        make("early", ThreadSource::Exec, start - 1),
        make("first", ThreadSource::Exec, start),
        make("last", ThreadSource::Unknown, start + window),
        make("late", ThreadSource::Exec, start + window + 1),
        make("Named", ThreadSource::Exec, start + 10 * window),
    ];
    let cwd = &parent.cwd;
    let calls: Vec<Call> = serde_json::from_value(serde_json::json!([
        { "id": "run", "targets": [], "ids": [], "command": "tool", "cwd": cwd,
          "start": start, "end": null, "launch": true },
        { "id": "named", "targets": [], "ids": ["named"], "command": "tool",
          "cwd": "/elsewhere", "start": start, "end": null },
        { "id": "spawn", "targets": ["codex"], "ids": [], "command": "codex exec",
          "cwd": "/elsewhere", "start": start + 5 * window, "end": null },
    ]))
    .unwrap();
    let projection = Projection {
        calls,
        ..Projection::default()
    };
    (parent, children, projection)
}

#[test]
fn an_acp_session_is_linked_by_the_process_that_opened_it() {
    let start = 1_790_000_000_000_i64;
    let mut parent = batch_thread(0);
    parent.cwd = Some("/project".into());
    let script = |processes: &[(&str, i64)], end: Option<i64>| Projection {
        calls: serde_json::from_value(serde_json::json!([{
            "id": "script", "targets": [], "ids": [], "command": "python run_acp.py",
            "cwd": "/project", "start": start, "end": end, "launch": true, "processes": processes,
        }]))
        .unwrap(),
        ..Projection::default()
    };
    let mut session = batch_thread(1);
    session.id = "antigravity:session".into();
    session.agent_id = "antigravity".into();
    session.native_id = "session".into();
    session.origin = Some("antigravity-cli acp".into());
    session.cwd = Some("/project".into());
    session.created_at = Some(start + 3_000);
    let variant = |edit: fn(&mut ThreadSummary)| {
        let mut other = session.clone();
        edit(&mut other);
        other
    };
    let agy = [("antigravity", start + 400)];
    for (name, child, processes, expected) in [
        ("script", session.clone(), &agy[..], true),
        ("someone else's client", session.clone(), &[], false),
        (
            "another agent",
            session.clone(),
            &[("claude", start + 400)],
            false,
        ),
        // Arco opens an empty session in the same folder to read the models.
        ("empty", variant(|s| s.internal = true), &agy, false),
        (
            "much later",
            variant(|s| *s.created_at.as_mut().unwrap() += 30_000),
            &agy,
            false,
        ),
        (
            "another folder",
            variant(|s| s.cwd = Some("/other".into())),
            &agy,
            false,
        ),
        (
            "terminal session",
            variant(|s| s.origin = Some("antigravity-cli".into())),
            &agy,
            false,
        ),
    ] {
        for parent_first in [true, false] {
            let index = Index::temporary();
            let write_parent = |projection: &Projection| {
                index.index(&parent, None, projection, "parent").unwrap();
            };
            if parent_first {
                write_parent(&script(processes, None));
            }
            index
                .index(&child, None, &Projection::default(), "child")
                .unwrap();
            if !parent_first {
                // The process shows up only after the command was first recorded.
                write_parent(&script(&[], None));
                write_parent(&script(processes, None));
            }
            let linked = || !index.children(&parent.id).unwrap().is_empty();
            assert_eq!(linked(), expected, "{name}, parent first: {parent_first}");
            // The process is gone once the command ends. Its evidence must stay.
            write_parent(&script(&[], Some(start + 300_000)));
            assert_eq!(linked(), expected, "{name} after the command ended");
        }
    }
}

fn linked(index: &Index) -> Vec<(String, arco_proto::LinkConfidence)> {
    let mut links: Vec<_> = index
        .links()
        .unwrap()
        .into_iter()
        .map(|(child, link)| {
            assert_eq!(link.thread_id, "codex:parent");
            (child, link.confidence)
        })
        .collect();
    links.sort_by(|left, right| left.0.cmp(&right.0));
    links
}

fn check_link_plan(parent_first: &Index, start: i64, window: i64) {
    let conn = parent_first.0.lock().unwrap();
    // The targeted call starts after `early`, `first`, `last` and `late` were created: only
    // the children it can link, or that are linked already, depend on it.
    let mut affected = dependents(&conn, "codex:parent").unwrap();
    affected.sort();
    let expected_affected = [":named", "codex:Named", "codex:first", "codex:last"];
    assert_eq!(affected, expected_affected);
    let plan = |sql: &str, params: &[&dyn rusqlite::ToSql]| {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let rows = stmt.query_map(params, |row| row.get::<_, String>(3));
        let rows: rusqlite::Result<Vec<_>> = rows.unwrap().collect();
        rows.unwrap().join("\n")
    };
    let dependents = plan(DEPENDENTS, &[&"codex:parent", &window]);
    assert!(dependents.contains("threads_created"), "{dependents}");
    let hint: Option<&str> = None;
    let child = ["codex:first", "codex", ":first"];
    let candidates = plan(
        LINK_CANDIDATES,
        &[&child[0], &child[1], &hint, &child[2], &start, &window],
    );
    assert!(candidates.contains("calls_start"), "{candidates}");
}

#[test]
fn adjacent_marks_join_into_one() {
    let marked = |text: &str| text.replace('[', "\u{2}").replace(']', "\u{3}");
    assert_eq!(
        merge_adjacent_marks(&marked("a [Browser] [regression]  [prompt] b")),
        marked("a [Browser regression  prompt] b")
    );
    assert_eq!(
        merge_adjacent_marks(&marked("[fast]-[path] and [x]")),
        marked("[fast]-[path] and [x]")
    );
    assert_eq!(merge_adjacent_marks(&marked("[滚][动]")), marked("[滚动]"));
    assert_eq!(merge_adjacent_marks("plain"), "plain");
}

#[test]
fn current_writer_replaces_messages_and_item_ids_atomically() {
    let root = tempfile::tempdir().unwrap();
    let index = Index::open(root.path()).unwrap();
    let thread = persisted_summary();
    let projection = |id: &str, text: &str| Projection {
        messages: vec![IndexedMessage {
            item_id: id.into(),
            text: text.into(),
        }],
        ..Projection::default()
    };
    index
        .index(
            &thread,
            Some("first-mark"),
            &projection("layout:first", "first wording"),
            "Layout",
        )
        .unwrap();
    index
        .index(
            &thread,
            Some("second-mark"),
            &projection("layout:second", "second wording"),
            "Layout",
        )
        .unwrap();
    drop(index);
    let reopened = Index::open(root.path()).unwrap();
    check_previous_rows(&reopened, &thread);
    assert!(
        reopened
            .index(
                &thread,
                Some("rejected-mark"),
                &projection("layout:rejected", "rejected wording"),
                "Layout"
            )
            .is_err()
    );
    verify_reopened_rows(reopened, thread)
}

fn verify_reopened_rows(reopened: crate::storage::Index, thread: arco_proto::ThreadSummary) {
    assert!(
        reopened
            .search("rejected", 10, "{}", EVERYTHING, |_| true)
            .unwrap()
            .is_empty()
    );
    let hits = reopened
        .search("second", 10, "{}", EVERYTHING, |_| true)
        .unwrap();
    assert_eq!(hits[0].item_id.as_deref(), Some("layout:second"));
    assert_eq!(
        reopened.marks("codex").unwrap(),
        [(thread.id.clone(), None, Some("second-mark".into()))]
    );
    let conn = reopened.0.lock().unwrap();
    assert_eq!(
        conn.query_row("SELECT count(*) FROM message_items", [], |row| row
            .get::<_, u32>(0))
            .unwrap(),
        1
    );
    assert_eq!(range_rows(&conn, &thread.id), 1);
}

fn persisted_summary() -> arco_proto::ThreadSummary {
    crate::service::summary(
        "codex",
        arco_agent_api::SessionRecord {
            native_id: "layout".into(),
            title: "Layout".into(),
            preview: None,
            cwd: None,
            created_at: None,
            updated_at: 10,
            source: ThreadSource::Cli,
            origin: None,
            model: None,
            resumable: true,
            parent_native_id: None,
            internal: false,
        },
    )
}

fn check_previous_rows(reopened: &crate::storage::Index, thread: &arco_proto::ThreadSummary) {
    assert!(
        reopened
            .search("first", 10, "{}", EVERYTHING, |_| true)
            .unwrap()
            .is_empty()
    );
    let hits = reopened
        .search("second", 10, "{}", EVERYTHING, |_| true)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].item_id.as_deref(), Some("layout:second"));
    assert_eq!(
        reopened.marks("codex").unwrap(),
        [(thread.id.clone(), None, Some("second-mark".into()))]
    );
    reopened
        .0
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_replacement BEFORE INSERT ON message_items
             WHEN new.item='layout:rejected' BEGIN SELECT RAISE(ABORT,'test rollback'); END;",
        )
        .unwrap();
}
