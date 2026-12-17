use super::*;

#[tokio::test]
async fn synchronous_receipt_returns_after_writer_reservation_and_orders_the_next_read() {
    use arco_agent_api::SubmissionReply::Received;
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(
        home,
        crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
    );
    core.sessions
        .insert_test_status(&core, "current", ThreadStatus::Idle);
    let actor = core.sessions.get("codex:current").unwrap();
    let seq=core.ledger(|db|{
            db.execute_batch("INSERT INTO route(root,active) VALUES('a','a');INSERT INTO member VALUES('a','a','A'),('b','a','B');").unwrap();
            Ok(operation(db,"confirmed-before-settle","dispatching"))
        }).await.unwrap();
    let (locked, wait) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let db = core.ledger_store.connection.clone();
    let blocker = std::thread::spawn(move || {
        let _db = db.lock().unwrap();
        let _ = locked.send(());
        let _ = held.recv_timeout(std::time::Duration::from_secs(5));
    });
    wait.await.unwrap();
    let lock = actor.operations.lock().await;
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        core.settle_native(
            seq,
            &Ok(true),
            false,
            None,
            Some((lock, Arc::downgrade(&actor))),
            Some(Some(Received)),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(core.ledger_store.slots.available_permits(), 0);
    assert!(actor.operations.try_lock().is_ok());
    release.send(()).unwrap();
    blocker.join().unwrap();
    let phase: String = core
        .ledger(move |db| {
            db.query_row("SELECT phase FROM operation WHERE seq=?", [seq], |row| {
                row.get(0)
            })
            .map_err(internal)
        })
        .await
        .unwrap();
    assert_eq!(phase, "confirmed");
}

#[tokio::test]
async fn reservation_wait_is_cancellable_and_releases_the_saved_body() {
    use std::sync::atomic::Ordering;
    let folder = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(folder.path().join(".arco"), folder.path().into()).unwrap();
    let registry =
        crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap();
    let core = Core::new(home, registry);
    core.sessions
        .insert_test_status(&core, "a", ThreadStatus::Running);
    let owner = core.sessions.get("codex:a").unwrap();
    let p: Intent = serde_json::from_value(serde_json::json!({
        "threadId":"codex:a","clientMessageId":"wait",
        "target":{"agentId":"claude","optionId":"model","model":"x","label":"X","version":"1"},
        "content":[{"type":"text","text":"  unchanged  "}]
    }))
    .unwrap();
    owner.reservation.store(1, Ordering::Release);
    let mut stop = owner.cancel_route.subscribe();
    let blocked = p.clone();
    let actor = owner.clone();
    let worker = core.clone();
    let waiting = tokio::spawn(async move {
        let _guard = Reservation(&actor.reservation);
        worker.wait_for_turn(&actor, &mut stop, &p).await
    });
    let count = |db: &mut Connection| {
        db.query_row("SELECT count(*) FROM reservation", [], |r| {
            r.get::<_, i64>(0)
        })
        .map_err(internal)
    };
    // The waiting send says when its reservation is saved, so nothing polls or assumes how fast
    // the disk commits. The deadline only stops a broken build from hanging.
    tokio::time::timeout(
        std::time::Duration::from_secs(60),
        core.ledger_store.reserved.notified(),
    )
    .await
    .unwrap();
    assert_eq!(core.ledger(count).await.unwrap(), 1);
    assert!(!waiting.is_finished());
    let mut other = owner.cancel_route.subscribe();
    let conflict = core
        .wait_for_turn(&owner, &mut other, &blocked)
        .await
        .unwrap_err();
    assert_eq!(conflict.code, ErrorCode::Busy);
    assert!(conflict.message.contains("reservation in Usage"));
    assert_eq!(core.ledger(count).await.unwrap(), 1);
    owner.cancel_takeover();
    assert_eq!(waiting.await.unwrap().unwrap_err().code, ErrorCode::Busy);
    assert_eq!(owner.reservation.load(Ordering::Acquire), 0);
    assert_eq!(core.ledger(count).await.unwrap(), 0);
}

#[test]
fn survivor_requires_current_membership_and_no_uncertain_dispatch() {
    let db = journal();
    assert!(select_survivor(&db, "unrelated", "a").is_err());
    assert!(select_survivor(&db, "b", "stale").is_err());
    select_survivor(&db, "b", "a").unwrap();
    assert_eq!(route(&db, "a", "B").unwrap().active, "b");
    operation(&db, "uncertain", "unknown");
    assert!(select_survivor(&db, "a", "b").is_err());
    assert_eq!(route(&db, "a", "B").unwrap().active, "b");
}

#[test]
fn dispatch_in_progress_cannot_be_acknowledged_as_unknown() {
    let db = journal();
    let seq = operation(&db, "held", "dispatching");
    let read = || read_usage(&db, route(&db, "a", "B").unwrap(), "a", false).unwrap();
    assert!(read().unknown.is_none());
    reconcile_startup(&db).unwrap();
    assert_eq!(read().unknown, Some(seq));
    assert_eq!(read().unknown_target.as_deref(), Some("b"));
}
