use super::*;

#[test]
#[ignore = "on-disk growing-thread comparison; run alone with --ignored --nocapture"]
fn growing_live_index_comparison() {
    use crate::live_index::{Cache, Pending};

    let root = tempfile::tempdir().unwrap();
    let open = |name: &str| {
        let path = root.path().join(name);
        fs::create_dir(&path).unwrap();
        Index::open(&path).unwrap()
    };
    let full = open("full");
    let live = open("live");
    let mut thread = batch_thread(0);
    thread.live = true;
    for index in [&full, &live] {
        index.attached(&thread, &thread.title).unwrap();
    }
    let mut cache = Cache::default();
    let mut pending = Pending::default();
    let mut items = Vec::new();
    let mut elapsed = [Duration::ZERO; 2];
    let mut rows = [0usize; 2];
    let children = HashMap::new();
    for turn in 1usize..=192 {
        append_turn(&mut items, turn);
        // Alternate order to share any warm-up and scheduling effects.
        for variant in [turn % 2, 1 - turn % 2] {
            let started = Instant::now();
            if variant == 0 {
                rows[variant] += rebuild(&full, &thread, &items, &children);
            } else {
                pending.item(items.len() - 2, true);
                pending.item(items.len() - 1, true);
                let delta = cache
                    .snapshot(0, false, thread.updated_at, &items, &children, &pending)
                    .project(&thread)
                    .unwrap();
                rows[variant] += delta.messages.len();
                live.index_live(&thread, &delta, &thread.title).unwrap();
                pending.committed(pending.revision, true);
                cache.committed();
            }
            elapsed[variant] += started.elapsed();
        }
        if [32, 96, 192].contains(&turn) {
            report_times(turn, rows, elapsed);
        }
    }
    assert_eq!(rows, [192 * 193, 384]);
    compare_indexes(&live, &full);
}

fn append_turn(items: &mut Vec<arco_proto::Item>, turn: usize) {
    use arco_proto::{ContentBlock, Item, ItemKind};
    for kind in [
        ItemKind::UserMessage {
            content: vec![ContentBlock::Text {
                text: "repeat this prompt".into(),
            }],
        },
        ItemKind::AgentMessage {
            text: format!(
                "answer{turn} {}",
                "A growing transcript with searchable text. ".repeat(8)
            ),
            streaming: false,
        },
    ] {
        let ordinal = items.len() as u64 + 1;
        items.push(Item {
            id: format!("item-{ordinal}"),
            ordinal,
            ts: Some(ordinal as i64),
            turn_id: Some(turn.to_string()),
            kind,
        });
    }
}

fn rebuild(
    full: &Index,
    thread: &ThreadSummary,
    items: &[arco_proto::Item],
    children: &HashMap<String, Vec<String>>,
) -> usize {
    let projection = Projection::from_items(
        thread,
        items.iter().map(|item| {
            (
                item.id.as_str(),
                &item.kind,
                item.ts,
                item.turn_id.as_deref(),
            )
        }),
        Some(children),
    );
    full.index(thread, None, &projection, &thread.title)
        .unwrap();
    projection.messages.len()
}

fn report_times(turn: usize, rows: [usize; 2], elapsed: [Duration; 2]) {
    eprintln!(
        "turns={turn} full_rows={} live_rows={} full_ms={:.3} live_ms={:.3} speedup={:.2}x",
        rows[0],
        rows[1],
        elapsed[0].as_secs_f64() * 1000.,
        elapsed[1].as_secs_f64() * 1000.,
        elapsed[0].as_secs_f64() / elapsed[1].as_secs_f64()
    );
}

fn compare_indexes(live: &Index, full: &Index) {
    let bodies = |index: &Index| {
        let conn = index.0.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT i.item,m.body FROM message_items i
                 JOIN messages m ON i.row_id=m.rowid ORDER BY i.item",
            )
            .unwrap();
        collect(&mut stmt, [], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
    };
    assert_eq!(bodies(live), bodies(full));
    assert_eq!(
        search_rows(live, "answer192"),
        search_rows(full, "answer192")
    );
}

#[test]
fn live_shell_receipts_relink_only_the_original_launch_even_after_a_failed_write() {
    use crate::live_index::{Cache, Pending};
    use arco_proto::{Item, LinkConfidence};
    let index = Index::temporary();
    let mut parent = batch_thread(0);
    parent.created_at = Some(1);
    let mut child = batch_thread(1);
    child.created_at = Some(15);
    index.mark(&child, None, "known", &child.title).unwrap();
    let mut cache = Cache::default();
    let mut pending = Pending::default();
    let mut items = vec![launch("start", 1)];
    let mut write = |items: &[Item], index_changed: usize| {
        pending.item(index_changed, true);
        let delta = cache
            .snapshot(
                0,
                false,
                parent.updated_at,
                items,
                &HashMap::new(),
                &pending,
            )
            .project(&parent)
            .unwrap();
        let result = index.index_live(&parent, &delta, &parent.title);
        if result.is_ok() {
            cache.committed();
            pending.committed(pending.revision, true);
        }
        result
    };
    write(&items, 0).unwrap();
    assert!(index.children(&parent.id).unwrap().is_empty());
    items.push(receipt("job", &child));
    write(&items, 1).unwrap();
    let linked = index.children(&parent.id).unwrap();
    assert_eq!(linked.len(), 1);
    assert_eq!(linked[0].1.call_id.as_deref(), Some("start"));
    assert_eq!(linked[0].1.confidence, LinkConfidence::Exact);
    reject_call_deletion(&index);
    items[1] = receipt("different", &child);
    assert!(write(&items, 1).is_err());
    assert_eq!(index.children(&parent.id).unwrap(), linked);
    allow_call_deletion(&index);
    write(&items, 1).unwrap();
    assert!(index.children(&parent.id).unwrap().is_empty());
    items[1] = receipt("job", &child);
    write(&items, 1).unwrap();
    assert_eq!(index.children(&parent.id).unwrap(), linked);
    items.push(launch("duplicate", 3));
    write(&items, 2).unwrap();
    assert!(index.children(&parent.id).unwrap().is_empty());
}

fn shell_tool(
    id: &str,
    ordinal: u64,
    kind: arco_proto::ToolKind,
    input: serde_json::Value,
    output: serde_json::Value,
) -> arco_proto::Item {
    use arco_proto::{Item, ItemKind, ToolCall, ToolStatus};
    Item {
        id: id.into(),
        ordinal,
        ts: Some(ordinal as i64 * 10),
        turn_id: None,
        kind: ItemKind::ToolCall(ToolCall {
            call_id: id.into(),
            kind,
            name: None,
            title: id.into(),
            status: ToolStatus::Completed,
            input: Some(input),
            output: Some(output),
            content: vec![],
            locations: vec![],
            child_thread_ids: vec![],
        }),
    }
}
fn launch(id: &str, ordinal: u64) -> arco_proto::Item {
    shell_tool(
        id,
        ordinal,
        arco_proto::ToolKind::Execute,
        serde_json::json!({"command":"wrapper"}),
        serde_json::json!({"shell_id":"job"}),
    )
}
fn receipt(handle: &str, child: &ThreadSummary) -> arco_proto::Item {
    shell_tool(
        "read",
        2,
        arco_proto::ToolKind::Read,
        serde_json::json!({"shell_id":handle}),
        serde_json::json!({"session_id":child.native_id}),
    )
}

fn reject_call_deletion(index: &Index) {
    index
        .0
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_call BEFORE DELETE ON calls
             BEGIN SELECT RAISE(ABORT,'reject change'); END;",
        )
        .unwrap();
}

fn allow_call_deletion(index: &Index) {
    index
        .0
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER fail_call")
        .unwrap();
}

#[test]
fn live_search_updates_only_touched_rows_across_native_reindex_and_delete() {
    let index = Index::temporary();
    let thread = batch_thread(0);
    let sibling = batch_thread(1);
    verify_live_rows(&index, &thread, &sibling);
    assert!(search_rows(&index, "afterrefresh").is_empty());
    assert_eq!(search_rows(&index, "Shared").len(), 2);
    index.remove(vec![thread.id.clone()]).unwrap();
    assert_eq!(search_rows(&index, "Shared")[0].0, sibling.id);
    assert_eq!(
        index
            .0
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM live_messages", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

fn verify_live_rows(
    index: &crate::storage::Index,
    thread: &arco_proto::ThreadSummary,
    sibling: &arco_proto::ThreadSummary,
) {
    use crate::live_index::Delta;
    let primary = || {
        index
            .0
            .lock()
            .unwrap()
            .query_row(
                "SELECT row_id FROM message_items WHERE item='batch-0:a'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
    };
    let write = |seed, text: &str| {
        let delta = Delta {
            partial: true,
            seed,
            messages: vec![IndexedMessage {
                item_id: "batch-0:b".into(),
                text: text.into(),
            }],
            ..Default::default()
        };
        index.index_live(thread, &delta, &thread.title).unwrap();
    };
    let threads = [thread.clone(), sibling.clone()];
    index.mark_many(&native_marks(&threads)).unwrap();
    index.index_histories(&indexed_histories(&threads)).unwrap();
    let old = primary();
    write(true, "livepatched");
    assert_eq!(primary(), old);
    assert_eq!(
        search_rows(index, "livepatched")[0].1.as_deref(),
        Some("batch-0:b")
    );
    assert_eq!(search_rows(index, "滚动").len(), 1);
    write(false, "revisedtail");
    assert_eq!(primary(), old);
    assert!(search_rows(index, "livepatched").is_empty());
    assert_eq!(search_rows(index, "revisedtail").len(), 1);
    index
        .index_histories(&indexed_histories(std::slice::from_ref(thread)))
        .unwrap();
    let refreshed = primary();
    write(false, "afterrefresh");
    assert_eq!(primary(), refreshed);
    assert_eq!(search_rows(index, "滚动").len(), 1);
    assert!(search_rows(index, "revisedtail").is_empty());
    write(false, "");
}
