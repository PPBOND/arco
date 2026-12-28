use super::*;

#[test]
fn batched_marks_and_transcripts_match_writing_one_thread_at_a_time() {
    let threads: Vec<_> = (0..5).map(batch_thread).collect();
    let single = Index::temporary();
    for mark in native_marks(&threads) {
        single
            .mark(&mark.thread, None, &mark.mark, &mark.title)
            .unwrap();
    }
    for history in indexed_histories(&threads) {
        single
            .index_history(
                &history.thread,
                &history.mark,
                &history.projection,
                &history.usage,
                &history.title,
            )
            .unwrap();
    }
    let batched = Index::temporary();
    let marked = batched.mark_many(&native_marks(&threads)).unwrap();
    assert_eq!(marked.upserted.len(), threads.len());
    batched
        .index_histories(&indexed_histories(&threads))
        .unwrap();

    let snapshot = |index: &Index| {
        let mut marks = index.marks("codex").unwrap();
        marks.sort();
        let queries = ["shared", "title", "滚动", "\"shared wording\"", "batch-3"];
        (
            marks,
            index.list(&Filter::default(), 50, "{}").unwrap(),
            queries.map(|query| search_rows(index, query)),
        )
    };
    let batched = snapshot(&batched);
    assert_eq!(batched, snapshot(&single));
    let (marks, listed, searches) = batched;
    assert_eq!(marks.len(), 5);
    assert!(marks.iter().all(|(id, native, indexed)| {
        let native_id = id.strip_prefix("codex:").unwrap();
        native.as_deref() == Some(format!("native-{native_id}").as_str())
            && indexed.as_deref() == Some(format!("indexed-{native_id}").as_str())
    }));
    assert_eq!(listed.len(), 5);
    compare_search_hits(searches)
}

fn compare_search_hits(searches: [Vec<(String, Option<String>, String)>; 5]) {
    let [shared, title, cjk, phrase, _] = &searches;
    assert_eq!(shared.len(), 5);
    assert!(shared.iter().all(|(id, item, snippet)| {
        item.as_deref() == Some(format!("{}:a", id.strip_prefix("codex:").unwrap()).as_str())
            && snippet.contains("<mark>Shared</mark>")
    }));
    assert_eq!(title.len(), 5);
    assert!(
        title
            .iter()
            .all(|(_, item, snippet)| { item.is_none() && snippet.contains("<mark>title</mark>") })
    );
    assert_eq!(cjk.len(), 5);
    assert!(
        cjk.iter()
            .all(|(_, item, _)| item.as_deref().is_some_and(|item| item.ends_with(":b")))
    );
    assert_eq!(phrase.len(), 5);
}

#[test]
fn cancelled_batches_roll_back_every_thread() {
    let index = Index::temporary();
    let threads: Vec<_> = (0..3).map(batch_thread).collect();
    let cancel_on = |table, count| cancel_after(&index, table, count);

    // The second thread's row is written, then the whole batch goes.
    let token = cancel_on("threads", 2);
    assert!(
        token
            .scope(|| index.mark_many(&native_marks(&threads)))
            .is_err()
    );
    clear_hook(&index);
    assert!(index.marks("codex").unwrap().is_empty());
    assert!(search_rows(&index, "title").is_empty());
    assert!(index.0.lock().unwrap().is_autocommit());

    index.mark_many(&native_marks(&threads)).unwrap();
    // Two messages per thread: the first item of the second thread cancels.
    let token = cancel_on("message_items", 3);
    assert!(
        token
            .scope(|| index.index_histories(&indexed_histories(&threads)))
            .is_err()
    );
    clear_hook(&index);
    verify_rollback(&index);
    let conn = index.0.lock().unwrap();
    assert!(conn.is_autocommit());
    assert_eq!(
        conn.query_row("SELECT count(*) FROM message_items", [], |row| row
            .get::<_, u32>(0))
            .unwrap(),
        0
    );
    for thread in &threads {
        assert_eq!(range_rows(&conn, &thread.id), 0);
    }
    drop(conn);
    index.index_histories(&indexed_histories(&threads)).unwrap();
    assert_eq!(search_rows(&index, "shared").len(), 3);
}

#[test]
fn rolled_back_replacement_does_not_mask_a_same_mark_retry() {
    // Editing the last row and replacing both rows can each reuse the original row IDs.
    for edits in [1, 2] {
        let index = Index::temporary();
        let mut histories = indexed_histories(&[batch_thread(0), batch_thread(1)]);
        index.index_histories(&histories[..1]).unwrap();
        let messages = &mut histories[0].projection.messages;
        for message in messages.iter_mut().rev().take(edits) {
            message.text = "replacement".into();
        }
        // The second thread aborts the batch after the first was cached.
        let token = cancel_after(&index, "message_items", edits + 1);
        assert!(token.scope(|| index.index_histories(&histories)).is_err());
        clear_hook(&index);
        assert_eq!(search_rows(&index, "Shared").len(), 1);
        assert_eq!(search_rows(&index, "timeline").len(), 1);
        index.index_histories(&histories[..1]).unwrap();
        assert_eq!(search_rows(&index, "Shared").is_empty(), edits == 2);
        assert!(search_rows(&index, "timeline").is_empty());
        assert_eq!(search_rows(&index, "replacement").len(), 1);
    }
}

fn clear_hook(index: &Index) {
    index
        .0
        .lock()
        .unwrap()
        .update_hook(None::<fn(rusqlite::hooks::Action, &str, &str, i64)>)
        .unwrap();
}

fn cancel_after(
    index: &Index,
    table: &'static str,
    count: usize,
) -> arco_agent_api::blocking::Cancellation {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let token = arco_agent_api::blocking::Cancellation::default();
    let cancelled = token.clone();
    let inserted = Arc::new(AtomicUsize::new(0));
    index
        .0
        .lock()
        .unwrap()
        .update_hook(Some(
            move |action: rusqlite::hooks::Action, _: &str, name: &str, _: i64| {
                if action == rusqlite::hooks::Action::SQLITE_INSERT
                    && name == table
                    && inserted.fetch_add(1, Ordering::Relaxed) + 1 == count
                {
                    cancelled.cancel();
                }
            },
        ))
        .unwrap();
    token
}

fn verify_rollback(index: &crate::storage::Index) {
    assert!(
        index
            .marks("codex")
            .unwrap()
            .iter()
            .all(|mark| mark.2.is_none())
    );
    assert!(search_rows(index, "shared").is_empty());
    assert_eq!(search_rows(index, "title").len(), 3);
}

#[test]
fn removing_a_middle_thread_publishes_both_surviving_ends() {
    let index = Index::temporary();
    let mut threads = [batch_thread(0), batch_thread(1), batch_thread(2)];
    threads[1].parent = Some(ThreadParent::delegated(threads[0].id.clone()));
    threads[2].parent = Some(ThreadParent::delegated(threads[1].id.clone()));
    index.mark_many(&native_marks(&threads)).unwrap();
    assert_eq!(index.links().unwrap().len(), 2);

    let changes = index.remove(vec![threads[1].id.clone()]).unwrap();
    assert_eq!(changes.removed, [threads[1].id.clone()]);
    assert_eq!(changes.upserted.len(), 2);
    for thread in [&threads[0], &threads[2]] {
        let current = index.get(&thread.id).unwrap().unwrap();
        assert_eq!((current.parent.as_ref(), current.child_count), (None, 0));
        assert!(changes.upserted.contains(&current));
    }
}

#[test]
fn uncached_reindex_removes_only_missing_range_and_live_rows() {
    let index = Index::temporary();
    let thread = batch_thread(0);
    let write = |words: &[&str]| {
        let mut projection = Projection::default();
        for &word in words {
            projection.messages.push(IndexedMessage {
                item_id: word.into(),
                text: word.into(),
            });
        }
        index
            .index(&thread, None, &projection, &thread.title)
            .unwrap();
    };
    write(&["apple", "banana", "cherry", "date", "fig", "grape"]);
    write(&["banana", "cherry", "date", "fig"]);
    assert_eq!(range_rows(&index.0.lock().unwrap(), &thread.id), 4);
    write(&["banana", "cherry", "fig", "kiwi"]);
    write(&["banana", "kiwi"]);
    for word in ["apple", "cherry", "date", "fig", "grape"] {
        assert!(search_rows(&index, word).is_empty(), "{word}");
    }
    for word in ["banana", "kiwi"] {
        assert_eq!(search_rows(&index, word)[0].1.as_deref(), Some(word));
    }
}

#[test]
fn removing_or_reindexing_a_thread_drops_only_its_own_rows() {
    let index = Index::temporary();
    let threads: Vec<_> = (0..2).map(batch_thread).collect();
    index.mark_many(&native_marks(&threads)).unwrap();
    index.index_histories(&indexed_histories(&threads)).unwrap();
    let rows = |id: &str| {
        index
            .0
            .lock()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM messages WHERE thread=?1",
                [id],
                |row| row.get::<_, u32>(0),
            )
            .unwrap()
    };
    let items = || {
        index
            .0
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM message_items", [], |row| {
                row.get::<_, u32>(0)
            })
            .unwrap()
    };
    assert_eq!(
        (rows(&threads[0].id), rows(&threads[1].id), items()),
        (3, 3, 4)
    );

    let mut shorter = indexed_histories(&threads[1..]);
    shorter[0].projection.messages.truncate(1);
    index.index_histories(&shorter).unwrap();
    assert_eq!(
        (rows(&threads[0].id), rows(&threads[1].id), items()),
        (3, 2, 3)
    );
    assert_eq!(range_rows(&index.0.lock().unwrap(), &threads[1].id), 1);
    let cjk: Vec<_> = search_rows(&index, "滚动")
        .into_iter()
        .map(|(id, item, _)| (id, item))
        .collect();
    assert_eq!(cjk, [(threads[0].id.clone(), Some("batch-0:b".to_owned()))]);

    let removed = index.remove(vec![threads[0].id.clone()]).unwrap();
    assert_eq!(removed.removed, [threads[0].id.clone()]);
    assert_eq!(
        (rows(&threads[0].id), rows(&threads[1].id), items()),
        (0, 2, 1)
    );
    let shared = search_rows(&index, "shared");
    assert_eq!(shared.len(), 1);
    assert_eq!(shared[0].0, threads[1].id);
    assert_eq!(shared[0].1.as_deref(), Some("batch-1:a"));
    assert!(search_rows(&index, "\"Batch title 0\"").is_empty());
    assert_eq!(search_rows(&index, "\"Batch title 1\"").len(), 1);
}

#[test]
fn current_generation_reuses_rowids_without_cross_thread_item_targets() {
    let index = Index::temporary();
    let (thread, old_row) = index_initial_summary(&index);
    let new_row: i64 = index
        .0
        .lock()
        .unwrap()
        .query_row("SELECT row_id FROM message_items", [], |row| row.get(0))
        .unwrap();
    assert_eq!(new_row, old_row);
    let hits = index
        .search("needle", 10, "{}", EVERYTHING, |_| true)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].thread.id, thread.id);
    assert_eq!(hits[0].item_id.as_deref(), Some("new:item"));
    let columns: Vec<String> = index
        .0
        .lock()
        .unwrap()
        .prepare("SELECT name FROM pragma_table_info('message_items') ORDER BY cid")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(columns, ["row_id", "item"]);
}

fn index_initial_summary(index: &crate::storage::Index) -> (arco_proto::ThreadSummary, i64) {
    let mut thread = crate::service::summary(
        "codex",
        arco_agent_api::SessionRecord {
            native_id: "removed".into(),
            title: "Removed".into(),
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
    );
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
            Some("old-mark"),
            &projection("old:item", "old needle"),
            &thread.title,
        )
        .unwrap();
    let old_row: i64 = index
        .0
        .lock()
        .unwrap()
        .query_row("SELECT row_id FROM message_items", [], |row| row.get(0))
        .unwrap();
    index.remove(vec![thread.id.clone()]).unwrap();
    thread.id = "codex:replacement".into();
    thread.native_id = "replacement".into();
    thread.title = "Replacement".into();
    index
        .index(
            &thread,
            Some("new-mark"),
            &projection("new:item", "new needle"),
            &thread.title,
        )
        .unwrap();
    (thread, old_row)
}

#[test]
fn reader_retries_after_a_transient_open_failure() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(INDEX_FILE);
    let reader = ReadConnection::new(path.clone());
    assert!(reader.connection().is_none());
    drop(Connection::open(path).unwrap());
    assert!(reader.connection().is_none());
    *reader.retry_at.lock().unwrap() = Some(Instant::now());
    assert!(reader.connection().is_some());
}
