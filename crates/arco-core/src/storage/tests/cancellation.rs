use super::*;

#[test]
fn thread_option_reports_certify_versions_without_rewriting_unversioned_rows() {
    let root = tempfile::tempdir().unwrap();
    let index = Index::open(root.path()).unwrap();
    let legacy = r#"[{"id":"serviceTier","name":"Speed","category":"other","currentValue":"ultrafast","choices":[{"name":"Ultra fast","value":"ultrafast"}]}]"#;
    index
        .0
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO thread_options VALUES (?1,?2)",
            params!["codex:legacy", legacy],
        )
        .unwrap();
    let stored = index.thread_options("codex:legacy").unwrap().unwrap();
    assert!(stored.version.is_none());
    assert_eq!(stored.options[0].current_value, "ultrafast");
    assert_eq!(
        index
            .foreground()
            .query_row(
                "SELECT options FROM thread_options WHERE thread=?1",
                ["codex:legacy"],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
        legacy
    );
    let version = Some("0.175.0 arco/current".into());
    index
        .set_thread_options("codex:legacy", version.clone(), &stored.options)
        .unwrap();
    let stored = index.thread_options("codex:legacy").unwrap().unwrap();
    assert_eq!(stored.version, version);
    assert_eq!(stored.options[0].choices[0].value, "ultrafast");
    index
        .set_thread_options("codex:empty", version.clone(), &[])
        .unwrap();
    drop(index);
    let reopened = Index::open(root.path()).unwrap();
    let stored = reopened.thread_options("codex:empty").unwrap().unwrap();
    assert_eq!(stored.version, version);
    assert!(stored.options.is_empty());
}

#[test]
fn cancellation_during_replacement_rolls_back_text_targets_usage_and_indexed_mark() {
    let index = Index::temporary();
    let thread = replacement_thread();
    let usage = arco_proto::ThreadUsage {
        total: Some(arco_proto::TokenUsage {
            output: Some(7),
            ..Default::default()
        }),
        ..Default::default()
    };
    index
        .mark(&thread, None, "native-mark", "Original")
        .unwrap();
    index
        .index_history(
            &thread,
            "old-indexed",
            &projection("beforebody"),
            &usage,
            "Original",
        )
        .unwrap();
    let old_marks = index.marks("codex").unwrap();
    let old_summary = index.get(&thread.id).unwrap();
    let old_usage = index.history_usage(&thread.id).unwrap();
    interrupt_replacement(&index, &thread);
    assert_eq!(index.marks("codex").unwrap(), old_marks);
    assert_eq!(index.get(&thread.id).unwrap(), old_summary);
    assert_eq!(index.history_usage(&thread.id).unwrap(), old_usage);
    assert_original_messages(&index, &thread);
    index
        .index_history(
            &thread,
            "next-indexed",
            &projection("next"),
            &usage,
            "Original",
        )
        .unwrap();
    assert_eq!(
        index.marks("codex").unwrap()[0].2.as_deref(),
        Some("next-indexed")
    );
}

fn replacement_thread() -> ThreadSummary {
    crate::service::summary(
        "codex",
        arco_agent_api::SessionRecord {
            native_id: "cancel-replacement".into(),
            title: "Original".into(),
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

fn projection(prefix: &str) -> Projection {
    Projection {
        messages: (0..4)
            .map(|index| IndexedMessage {
                item_id: format!("{prefix}:{index}"),
                text: format!("{prefix} wording {index}"),
            })
            .collect(),
        ..Projection::default()
    }
}

fn interrupt_replacement(index: &Index, thread: &ThreadSummary) {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let token = arco_agent_api::blocking::Cancellation::default();
    let cancelled = token.clone();
    let inserted = Arc::new(AtomicUsize::new(0));
    let seen = inserted.clone();
    index
        .0
        .lock()
        .unwrap()
        .update_hook(Some(
            move |action: rusqlite::hooks::Action, _: &str, table: &str, _: i64| {
                if action == rusqlite::hooks::Action::SQLITE_INSERT && table == "message_items" {
                    seen.fetch_add(1, Ordering::Relaxed);
                    cancelled.cancel();
                }
            },
        ))
        .unwrap();
    let next_usage = arco_proto::ThreadUsage {
        total: Some(arco_proto::TokenUsage {
            output: Some(99),
            ..Default::default()
        }),
        ..Default::default()
    };
    let result = token.scope(|| {
        index.index_history(
            thread,
            "cancelled-indexed",
            &projection("replacement"),
            &next_usage,
            "Changed",
        )
    });
    assert!(result.is_err());
    assert_eq!(
        inserted.load(Ordering::Relaxed),
        1,
        "cancel only after one actual new mapping was written"
    );
    index
        .0
        .lock()
        .unwrap()
        .update_hook(None::<fn(rusqlite::hooks::Action, &str, &str, i64)>)
        .unwrap();
}

fn assert_original_messages(index: &Index, thread: &ThreadSummary) {
    assert!(
        index
            .search("replacement", 10, "{}", EVERYTHING, |_| true)
            .unwrap()
            .is_empty()
    );
    let hits = index
        .search("beforebody", 10, "{}", EVERYTHING, |_| true)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits.iter().all(|hit| {
        hit.item_id
            .as_ref()
            .is_some_and(|id| id.starts_with("beforebody:"))
    }));
    let conn = index.0.lock().unwrap();
    assert!(conn.is_autocommit());
    assert_eq!(
        conn.query_row("SELECT count(*) FROM message_items", [], |row| row
            .get::<_, u32>(0))
            .unwrap(),
        4
    );
    assert_eq!(range_rows(&conn, &thread.id), 4);
    assert_eq!(conn.query_row("SELECT count(*) FROM messages WHERE thread=?1 AND rowid>0 AND body LIKE '%beforebody%'", [&thread.id], |row| row.get::<_, u32>(0)).unwrap(), 4);
    drop(conn);
}

#[tokio::test]
async fn cancellation_interrupts_a_running_sqlite_step_and_keeps_connection_reusable() {
    let index = std::sync::Arc::new(Index::temporary());
    let worker_index = index.clone();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (ended_tx, ended_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(arco_agent_api::blocking::run(
        "test.sqlite-step",
        move || {
            let mut conn = worker_index.0.lock().unwrap();
            let mut started = Some(started_tx);
            conn.progress_handler(
                1000,
                Some(move || {
                    if let Some(started) = started.take() {
                        let _ = started.send(());
                    }
                    arco_agent_api::blocking::cancelled()
                }),
            )
            .map_err(internal)?;
            let result = conn.query_row("WITH RECURSIVE work(n) AS (VALUES(0) UNION ALL SELECT n+1 FROM work WHERE n<1000000000) SELECT sum(n) FROM work", [], |row| row.get::<_, i64>(0));
            let code = result
                .as_ref()
                .err()
                .and_then(|error| error.sqlite_error_code());
            let _ = ended_tx.send(code);
            result.map_err(internal)
        },
    ));
    tokio::time::timeout(Duration::from_secs(5), started_rx)
        .await
        .unwrap()
        .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let code = tokio::time::timeout(Duration::from_secs(5), ended_rx)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(code, Some(rusqlite::ErrorCode::OperationInterrupted));
    let mut conn = index.0.lock().unwrap();
    assert!(conn.is_autocommit());
    assert_eq!(conn.query_row("WITH RECURSIVE work(n) AS (VALUES(0) UNION ALL SELECT n+1 FROM work WHERE n<10000) SELECT sum(n) FROM work", [], |row| row.get::<_, i64>(0)).unwrap(), 50005000);
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    tx.execute("INSERT INTO thread_usage VALUES('after-cancel','{}')", [])
        .unwrap();
    tx.commit().unwrap();
    assert!(conn.is_autocommit());
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM thread_usage WHERE thread='after-cancel'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[test]
fn wal_foreground_reads_use_the_committed_snapshot_during_a_write() {
    let root = tempfile::tempdir().unwrap();
    let index = Index::open(root.path()).unwrap();
    let thread = foreground_summary();
    index.mark(&thread, None, "initial", &thread.title).unwrap();
    std::thread::scope(|scope| {
        let mut writer = index.0.lock().unwrap();
        let tx = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        tx.execute(
            "UPDATE messages SET title='uncommitted' WHERE thread=?1",
            [&thread.id],
        )
        .unwrap();
        tx.execute(
                "UPDATE threads SET summary=json_set(summary,'$.title','uncommitted'), mark='uncommitted' WHERE id=?1",
                [&thread.id],
            )
            .unwrap();
        let (send, read) = std::sync::mpsc::channel();
        let index = &index;
        let id = &thread.id;
        scope.spawn(move || {
            let hits = index
                .search("needle", 1, "{}", EVERYTHING, |_| true)
                .unwrap();
            let summary = index.get_catalog(id).unwrap().unwrap();
            let children = index.children(id).unwrap();
            let options = index.thread_options(id).unwrap();
            let usage = index.history_usage(id).unwrap();
            #[cfg(feature = "codex")]
            assert_eq!(index.history_mark(id).unwrap().as_deref(), Some("initial"));
            assert_eq!(summary.title, "Committed needle");
            let _ = send.send((hits, children, options, usage));
        });
        let result = read.recv_timeout(Duration::from_secs(5));
        drop(tx);
        drop(writer);
        let (hits, children, options, usage) =
            result.expect("read must complete while the writer holds its lock");
        assert_eq!(hits[0].thread.id, thread.id);
        assert!(children.is_empty());
        assert!(options.is_none());
        assert!(usage.is_none());
    });
}

fn foreground_summary() -> arco_proto::ThreadSummary {
    crate::service::summary(
        "codex",
        arco_agent_api::SessionRecord {
            native_id: "wal-search".into(),
            title: "Committed needle".into(),
            source: ThreadSource::Cli,
            preview: None,
            cwd: None,
            created_at: None,
            updated_at: 1,
            origin: None,
            model: None,
            resumable: true,
            parent_native_id: None,
            internal: false,
        },
    )
}
