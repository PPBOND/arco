use super::*;

#[test]
fn incremental_vacuum_drains_the_batch_and_preserves_legacy_stores() {
    for incremental in [false, true] {
        let db = Connection::open_in_memory().unwrap();
        if incremental {
            db.execute_batch("PRAGMA auto_vacuum=INCREMENTAL").unwrap();
        }
        db.execute_batch(
            "CREATE TABLE scratch(payload BLOB);
                INSERT INTO scratch VALUES(zeroblob(2097152)); DROP TABLE scratch;",
        )
        .unwrap();
        let free = || {
            db.query_row("PRAGMA freelist_count", [], |row| row.get::<_, i64>(0))
                .unwrap()
        };
        let before = free();
        assert!(before > 128);
        reclaim_pages(&db).unwrap();
        assert_eq!(before - free(), if incremental { 128 } else { 0 });
    }
}

#[tokio::test]
async fn interrupted_open_releases_waiters_and_shutdown_skips_unready_store() {
    let dir = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
    let core = Core::new(
        home,
        crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
    );
    let store = &core.ledger_store;
    store.ready.send_replace(false);
    store.indexed.send_replace(false);
    tokio::time::timeout(std::time::Duration::from_millis(200), core.finish_ledger())
        .await
        .unwrap();
    assert!(!*store.ready.borrow());
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _opening = LedgerOpening(store);
        panic!("interrupted open");
    }));
    assert!(failed.is_err());
    assert!(*store.indexed.borrow() && *store.ready.borrow());
    assert!(store.damaged.load(std::sync::atomic::Ordering::Acquire));
}

#[tokio::test]
async fn unbound_dispatch_does_not_wait_for_integrity_or_ledger_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
    let core = Core::new(
        home,
        crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
    );
    core.ledger_store
        .members
        .write()
        .unwrap()
        .insert("managed".into());
    core.ledger_store.ready.send_replace(false);
    let result = tokio::time::timeout(
        std::time::Duration::from_millis(200),
        core.membership_ready("legacy"),
    )
    .await
    .unwrap();
    assert!(!result);
    tokio::time::timeout(
        std::time::Duration::from_millis(200),
        core.invalidate_coverage("legacy".into()),
    )
    .await
    .unwrap()
    .unwrap();
    let waiting = core.membership_ready("managed");
    tokio::pin!(waiting);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(10), &mut waiting)
            .await
            .is_err()
    );
    core.ledger_store.ready.send_replace(true);
    assert!(waiting.await);
}

#[test]
fn retrying_a_ledger_record_is_local_and_repair_never_replays_the_provider() {
    let mut db = journal();
    let mut writes = 0;
    retry_record(&mut db, |db| {
        writes += 1;
        let tx = db.unchecked_transaction().map_err(internal)?;
        operation(&tx, "native", "dispatching");
        if writes == 1 {
            return Err(internal("simulated write failure"));
        }
        tx.commit().map_err(internal)
    })
    .unwrap();
    assert_eq!(writes, 2);
    assert_eq!(
        db.query_row("SELECT count(*) FROM operation", [], |r| r
            .get::<_, usize>(0))
            .unwrap(),
        1
    );
    db.execute_batch("DELETE FROM member WHERE thread='b';UPDATE operation SET target=NULL;")
        .unwrap();
    assert!(
        check_pending_delivery(&db, "a")
            .unwrap_err()
            .message
            .contains("progress")
    );
    for _ in 0..2 {
        repair_dispatch(&db, "b", "native").unwrap();
    }
    assert_eq!(route(&db, "b", "B").unwrap().active, "a");
    assert_eq!(
        read_usage(&db, route(&db, "a", "A").unwrap(), "a", false)
            .unwrap()
            .unknown_target
            .as_deref(),
        Some("b")
    );
    assert!(
        check_pending_delivery(&db, "a")
            .unwrap_err()
            .message
            .contains("Usage")
    );
    assert!(repair_dispatch(&db, "unrelated", "native").is_err());
}

#[tokio::test]
async fn repaired_dispatch_consumes_buffered_acp_ack_and_rejection() {
    use arco_agent_api::SubmissionReply::{Received, Rejected};
    for (reply, expected) in [(Received, "confirmed"), (Rejected, "rejected")] {
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
        let core = Core::new(
            home,
            crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
        );
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send(reply).unwrap();
        core.ledger(|db|{
                db.execute_batch("INSERT INTO route(root,active) VALUES('a','a'); INSERT INTO member VALUES('a','a','A');").unwrap();
                operation(db, "buffered", "dispatching");
                db.execute("UPDATE operation SET target=NULL",[]).unwrap();
                repair_dispatch(db, "b", "buffered")
            }).await.unwrap();
        core.track_submission(rx, None, Some("buffered".into()));
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                let phase = core
                    .ledger(|db| {
                        db.query_row(
                            "SELECT phase FROM operation WHERE receipt='buffered'",
                            [],
                            |r| r.get::<_, String>(0),
                        )
                        .map_err(internal)
                    })
                    .await
                    .unwrap();
                if phase != "unknown" {
                    assert_eq!(phase, expected);
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn an_unproven_switch_is_remembered_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let create = || {
        let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
        Core::new(
            home,
            crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
        )
    };
    let core = create();
    core.home
        .change_state(|s| {
            s.provisional.insert("test".into(), ("B".into(), None));
        })
        .unwrap();
    let target = |core: &Core| {
        let of = |state: &crate::home::State| state.provisional.get("test").cloned();
        core.home.read_state(of).map(|(_, target)| target)
    };
    assert_eq!(target(&core), Some(None));
    let seq = core
        .ledger(|db| {
            db.execute_batch(
                "INSERT INTO route(root,active) VALUES('a','a');
            INSERT INTO member VALUES('a','a','A'),('B:native','a','B');",
            )
            .unwrap();
            let seq = operation(db, "test", "possible");
            db.execute("UPDATE operation SET target='B:native' WHERE seq=?", [seq])
                .unwrap();
            Ok(seq)
        })
        .await
        .unwrap();
    assert_eq!(target(&core), Some(Some("B:native".into())));
    core.finish_ledger().await;
    drop(core);
    let core = create();
    core.ledger_ready().await;
    assert_eq!(target(&core), Some(Some("B:native".into())));
    let mut events = core.events.subscribe();
    core.ledger(move |db| {
        apply_reply(db, seq, Some(arco_agent_api::SubmissionReply::Received)).map_err(internal)
    })
    .await
    .unwrap();
    assert_eq!(target(&core), None);
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(
            event.as_ref(),
            arco_proto::rpc::ServerEvent::AppResync {}
        ));
    }
}

#[test]
fn cold_non_codex_rows_survive_reopen_without_promoting_or_leaking_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.db");
    let mut sample = snapshot();
    sample.thread.agent_id = "claude".into();
    sample.thread.id = "claude:old".into();
    sample.thread.cwd = Some("project".into());
    sample.items = vec![user(1, "Use SQLite"), user(3, "test again")];
    let db = Ledger::connect(&path, true).unwrap();
    db.execute_batch(
        "INSERT INTO route(root,active) VALUES('a','a');
            INSERT INTO member VALUES('claude:old','a','claude');",
    )
    .unwrap();
    capture_history(&db, &sample).unwrap();
    drop(db);
    let db = Ledger::connect(&path, false).unwrap();
    let (rows, _) = retained_history(&db, &sample.thread).unwrap().unwrap();
    let scoped = prepare_history(&sample, Some("first profile"))
        .unwrap()
        .unwrap();
    save_history(&db, &sample.thread.id, &scoped).unwrap();
    assert!(
        scoped_history(&db, &sample.thread, Some("first profile"))
            .unwrap()
            .is_some()
    );
    assert!(
        scoped_history(&db, &sample.thread, Some("second profile"))
            .unwrap()
            .is_none()
    );
    assert!(scoped_history(&db, &sample.thread, None).unwrap().is_none());
    capture_history(&db, &sample).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].text, "test again");
    assert_eq!(rows[1].ordinal, 1);
    assert_eq!(rows[1].kind, "User");
    sample.thread.cwd = Some("another worktree".into());
    assert!(retained_history(&db, &sample.thread).unwrap().is_none());
    db.execute("DELETE FROM member WHERE thread='claude:old'", [])
        .unwrap();
    sample.thread.cwd = Some("project".into());
    assert!(retained_history(&db, &sample.thread).unwrap().is_none());
}
