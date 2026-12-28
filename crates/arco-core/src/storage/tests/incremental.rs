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
        ItemKind::user(vec![ContentBlock::Text {
            text: "repeat this prompt".into(),
        }]),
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
fn reindexing_a_grown_transcript_rewrites_only_changed_and_new_rows() {
    let index = Index::temporary();
    let thread = batch_thread(0);
    let message = |item: &str, text: &str| IndexedMessage {
        item_id: item.into(),
        text: text.into(),
    };
    // Projections list the newest message first.
    let write = |messages: Vec<IndexedMessage>| {
        let projection = Projection {
            messages,
            ..Projection::default()
        };
        index
            .index_history(
                &thread,
                "mark",
                &projection,
                &Default::default(),
                &thread.title,
            )
            .unwrap();
    };
    let rows = || -> HashMap<String, i64> {
        let conn = index.0.lock().unwrap();
        let mut statement = conn
            .prepare("SELECT item, row_id FROM message_items")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(|row| row.unwrap())
            .collect()
    };
    let count = |table: &str| -> i64 {
        let sql = format!("SELECT count(*) FROM {table}");
        index
            .0
            .lock()
            .unwrap()
            .query_row(&sql, [], |row| row.get(0))
            .unwrap()
    };
    let found = |word: &str| {
        search_rows(&index, word)
            .into_iter()
            .map(|row| row.1)
            .collect::<Vec<_>>()
    };
    write(vec![
        message("c", "orange"),
        message("b", "banana"),
        message("a", "apple"),
    ]);
    let before = rows();
    write(vec![
        message("d", "durian"),
        message("c", "purple"),
        message("b", "banana"),
        message("a", "apple"),
    ]);
    let after = rows();
    assert_eq!(
        (after["a"], after["b"]),
        (before["a"], before["b"]),
        "unchanged rows stay"
    );
    assert_ne!(after["c"], before["c"]);
    assert_eq!(after.len(), 4);
    assert_eq!(found("purple"), [Some("c".to_owned())]);
    assert_eq!(found("durian"), [Some("d".to_owned())]);
    assert!(found("orange").is_empty());
    assert_eq!(found("apple"), [Some("a".to_owned())]);
    // An unchanged projection writes nothing.
    write(vec![
        message("d", "durian"),
        message("c", "purple"),
        message("b", "banana"),
        message("a", "apple"),
    ]);
    assert_eq!(rows(), after);
    // When most rows change, the thread is replaced and packed into one range again.
    write(vec![
        message("y", "yam"),
        message("x", "xigua"),
        message("a", "apple"),
    ]);
    let conn = index.0.lock().unwrap();
    assert_eq!(range_rows(&conn, &thread.id), 3);
    drop(conn);
    assert_eq!((count("live_messages"), count("message_items")), (0, 3));
    assert!(found("durian").is_empty());
    assert_eq!(found("xigua"), [Some("x".to_owned())]);
}

#[test]
fn cached_reindex_reads_item_rows_once_after_append_change_and_delete() {
    let index = Index::temporary();
    let thread = batch_thread(0);
    let mut projection = batch_projection(&thread);
    // Keep the counters of both statements across the other work of a batch.
    index
        .0
        .lock()
        .unwrap()
        .set_prepared_statement_cache_capacity(128);
    let write = |mark, projection: &Projection| {
        index
            .index(&thread, Some(mark), projection, &thread.title)
            .unwrap();
        let conn = index.0.lock().unwrap();
        let runs = |sql| {
            conn.prepare_cached(sql)
                .unwrap()
                .reset_status(rusqlite::StatementStatus::Run)
        };
        (runs(messages::LIVE_ITEMS), runs(messages::LIVE_BODIES))
    };
    assert_eq!(write("one", &projection), (1, 1));
    assert_eq!(write("two", &projection), (1, 0));
    projection.messages.push(IndexedMessage {
        item_id: "added".into(),
        text: "apricot".into(),
    });
    assert_eq!(write("three", &projection), (1, 0));
    assert_eq!(write("four", &projection), (1, 0));
    projection.messages[0].text = "peach".into();
    assert_eq!(write("five", &projection), (1, 0));
    projection.messages.pop();
    assert_eq!(write("six", &projection), (1, 0));
    assert_eq!(write("seven", &projection), (1, 0));
    assert!(search_rows(&index, "apricot").is_empty());
    assert_eq!(
        search_rows(&index, "peach")[0].1.as_deref(),
        Some("batch-0:a")
    );
}

#[test]
fn duplicate_item_ids_bypass_cached_digests() {
    let index = Index::temporary();
    let thread = batch_thread(0);
    let mut projection = batch_projection(&thread);
    let write = |projection: &Projection| {
        index
            .index(&thread, Some("same"), projection, &thread.title)
            .unwrap();
    };
    write(&projection);
    projection.messages.push(IndexedMessage {
        item_id: projection.messages[0].item_id.clone(),
        text: "secondbody".into(),
    });
    write(&projection);
    for word in ["shared", "secondbody"] {
        assert_eq!(search_rows(&index, word)[0].1.as_deref(), Some("batch-0:a"));
    }
    projection.messages.pop();
    write(&projection);
    assert!(search_rows(&index, "secondbody").is_empty());
    assert_eq!(search_rows(&index, "shared").len(), 1);
}

/// Reindexing compares item digests remembered from the last write only while no other writer
/// touched the thread's rows; a live patch or a row rewritten under the same mark is read back.
#[test]
fn remembered_item_digests_yield_to_rows_written_elsewhere() {
    use crate::live_index::Delta;
    let index = Index::temporary();
    let thread = batch_thread(0);
    let message = |item: &str, text: &str| IndexedMessage {
        item_id: item.into(),
        text: text.into(),
    };
    let fruits = |extra: Option<(&str, &str)>| {
        extra
            .into_iter()
            .chain([
                ("e", "elderberry"),
                ("d", "date"),
                ("c", "cherry"),
                ("b", "banana"),
                ("a", "apple"),
            ])
            .map(|(item, text)| message(item, text))
            .collect::<Vec<_>>()
    };
    let write = |mark: &str, messages: Vec<IndexedMessage>| {
        let projection = Projection {
            messages,
            ..Projection::default()
        };
        index
            .index_history(
                &thread,
                mark,
                &projection,
                &Default::default(),
                &thread.title,
            )
            .unwrap();
    };
    let found = |word: &str| {
        search_rows(&index, word)
            .into_iter()
            .map(|row| row.1)
            .collect::<Vec<_>>()
    };
    write("one", fruits(None));
    // A live patch rewrites one row and clears the indexed mark.
    let delta = Delta {
        partial: true,
        messages: vec![message("a", "avocado")],
        ..Default::default()
    };
    index.index_live(&thread, &delta, &thread.title).unwrap();
    assert_eq!(found("avocado"), [Some("a".to_owned())]);
    write("two", fruits(Some(("f", "fig"))));
    assert!(found("avocado").is_empty());
    assert_eq!(found("apple"), [Some("a".to_owned())]);
    assert_eq!(found("fig"), [Some("f".to_owned())]);

    // Another writer that kept the mark still gave its rewritten row a new ID.
    {
        let conn = index.0.lock().unwrap();
        let row: i64 = conn
            .query_row(
                "SELECT row_id FROM message_items WHERE item='b'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let next = row + 1000;
        for (sql, row) in [
            ("DELETE FROM messages WHERE rowid=?1", row),
            ("DELETE FROM message_items WHERE row_id=?1", row),
            ("DELETE FROM live_messages WHERE row_id=?1", row),
            (
                "INSERT INTO messages(rowid,thread,body) VALUES (?1,?2,'blueberry')",
                next,
            ),
            ("INSERT INTO message_items VALUES (?1,'b')", next),
            ("INSERT INTO live_messages VALUES (?1,?2,'b')", next),
        ] {
            let mut statement = conn.prepare(sql).unwrap();
            if statement.parameter_count() == 2 {
                statement.execute(params![row, thread.id]).unwrap();
            } else {
                statement.execute([row]).unwrap();
            }
        }
    }
    assert_eq!(found("blueberry"), [Some("b".to_owned())]);
    write("two", fruits(Some(("f", "fig"))));
    assert!(found("blueberry").is_empty());
    assert_eq!(found("banana"), [Some("b".to_owned())]);
    assert_eq!(found("cherry"), [Some("c".to_owned())]);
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

#[cfg(feature = "codex")]
#[test]
fn rollout_checkpoint_and_search_rows_survive_restart_and_fail_as_one_transaction() {
    use crate::history::tail::TailBatch;
    let root = tempfile::tempdir().unwrap();
    let thread = batch_thread(1);
    let batch = |mark: &str, text: &str, replace| TailBatch {
        cursor: format!("cursor-{mark}"),
        mark: mark.into(),
        replace,
        more: false,
        summary: thread.clone(),
        hint: None,
        usage: Default::default(),
        projection: Projection {
            messages: vec![IndexedMessage {
                item_id: "message-id".into(),
                text: text.into(),
            }],
            ..Default::default()
        },
    };
    let index = Index::open(root.path()).unwrap();
    index.mark(&thread, None, "one", &thread.title).unwrap();
    index
        .index(&thread, Some("one"), &Projection::default(), &thread.title)
        .unwrap();
    index
        .commit_rollout("one", batch("two", "older", true), &thread.title, false)
        .unwrap()
        .unwrap();
    drop(index);
    let index = Index::open(root.path()).unwrap();
    assert_eq!(
        index.rollout_cursor(&thread.id).unwrap(),
        Some(("two".into(), Some("cursor-two".into())))
    );
    index.0.lock().unwrap().execute_batch("CREATE TEMP TRIGGER reject_cursor BEFORE INSERT ON rollout_cursors BEGIN SELECT RAISE(ABORT,'reject checkpoint'); END;").unwrap();
    assert!(
        index
            .commit_rollout("two", batch("three", "newer", false), &thread.title, false)
            .is_err()
    );
    assert_eq!(search_rows(&index, "older").len(), 1);
    assert!(search_rows(&index, "newer").is_empty());
    assert_eq!(index.rollout_cursor(&thread.id).unwrap().unwrap().0, "two");
    index
        .0
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER reject_cursor")
        .unwrap();
    index
        .commit_rollout("two", batch("three", "newer", false), &thread.title, false)
        .unwrap()
        .unwrap();
    assert!(
        index
            .commit_rollout("two", batch("three", "newer", false), &thread.title, false)
            .unwrap()
            .is_none()
    );
    assert!(search_rows(&index, "older").is_empty());
    assert_eq!(search_rows(&index, "newer").len(), 1);
}

#[test]
fn foreground_catalogue_reads_proceed_while_index_writer_is_held() {
    let root = tempfile::tempdir().unwrap();
    let index = std::sync::Arc::new(Index::open(root.path()).unwrap());
    let thread = batch_thread(0);
    index.mark(&thread, None, "seed", &thread.title).unwrap();
    let writer = index.0.lock().unwrap();
    let (done, result) = std::sync::mpsc::channel();
    let reader = index.clone();
    let job = std::thread::spawn(move || {
        let list = reader.list(&Filter::default(), 10, "{}").unwrap();
        reader.projects("{}").unwrap();
        assert_eq!(
            reader.get_catalog(&thread.id).unwrap().unwrap().id,
            thread.id
        );
        done.send(list.len()).ok();
    });
    let count = result.recv_timeout(std::time::Duration::from_secs(3));
    drop(writer);
    job.join().unwrap();
    assert_eq!(count.unwrap(), 1);
}
