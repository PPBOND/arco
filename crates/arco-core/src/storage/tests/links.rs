use super::*;
use crate::links;
use crate::storage::relationships::{DEPENDENTS, LINK_CANDIDATES};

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
