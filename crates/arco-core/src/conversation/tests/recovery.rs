use super::*;

#[test]
fn staged_bodies_are_checked_deduplicated_and_only_reaped_after_last_owner() {
    let dir = tempfile::tempdir().unwrap();
    let db = Ledger::connect(&dir.path().join("conversations.sqlite3"), true).unwrap();
    let payload = vec![b'a'; 65536];
    for seq in 1..=2 {
        let marker = stage_body(&db, format!("o:{seq}"), "root", payload.clone()).unwrap();
        assert!(marker.len() < 100);
        assert_eq!(read_body(&db, marker.clone()).unwrap(), payload);
        db.execute(
            "INSERT INTO custody VALUES(?,'owner',?,'pending')",
            params![seq, marker],
        )
        .unwrap();
    }
    let files = || {
        std::fs::read_dir(custody_dir(&db).unwrap())
            .unwrap()
            .count()
    };
    assert_eq!(files(), 1);
    db.execute_batch("DELETE FROM custody WHERE seq=1").unwrap();
    reap_blobs(&db, false).unwrap();
    assert_eq!(files(), 1);
    db.execute_batch("DELETE FROM custody WHERE seq=2").unwrap();
    reap_blobs(&db, false).unwrap();
    assert_eq!(files(), 0);
    db.execute(
        "INSERT INTO staged VALUES('other','root',?,NULL)",
        [BODY_LIMIT],
    )
    .unwrap();
    assert!(stage_body(&db, "x".into(), "root", vec![1]).is_err());
    db.execute(
        "INSERT INTO staged VALUES('global','other',?,NULL)",
        [STORE_LIMIT - BODY_LIMIT],
    )
    .unwrap();
    assert!(stage_body(&db, "y".into(), "new", vec![1]).is_err());
    assert!(read_body(&db, b"blob:../secret".to_vec()).is_err());
}

#[tokio::test]
async fn provisional_closure_is_compare_and_set_and_late_meter_replaces_it() {
    let dir = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
    let registry =
        crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap();
    let core = Core::new(home, registry);
    core.ledger(|db|{
            db.execute_batch("INSERT INTO route(root,active) VALUES('a','b');INSERT INTO member VALUES('b','a','B')").unwrap();
            operation(db,"main","confirmed");
            db.execute_batch("UPDATE operation SET reserved=0; INSERT INTO attribution VALUES(1,'b','1',NULL,'unmeasured');").unwrap();
            Ok(())
        }).await.unwrap();
    assert!(core.close_estimate("b".into(), 1, 19).await.is_err());
    core.close_estimate("b".into(), 1, 20).await.unwrap();
    assert!(core.close_estimate("b".into(), 1, 20).await.is_err());
    core.ledger(|db| {
        assert_eq!(route(db, "b", "B").unwrap().spent, 0);
        let mut s = snapshot();
        s.thread.agent_id = "B".into();
        s.thread.id = "b".into();
        s.items.push(Item {
            kind: ItemKind::TurnEnd {
                stop_reason: StopReason::EndTurn,
                usage: Some(TokenUsage {
                    input: Some(30),
                    output: Some(2),
                    ..Default::default()
                }),
                duration_ms: None,
            },
            ..user(1, "")
        });
        observe(db, &s).unwrap();
        assert_eq!(route(db, "b", "B").unwrap().spent, 32);
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn retry_requires_a_resolved_attempt_and_only_restores_a_draft() {
    let dir = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
    let registry =
        crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap();
    let core = Core::new(home, registry);
    core.sessions
        .insert_test_status(&core, "a", ThreadStatus::Idle);
    core.ledger(|db|{
            db.execute_batch("INSERT INTO route(root,active) VALUES('a','codex:a');
             INSERT INTO member VALUES('codex:a','a','codex');
             INSERT INTO operation(receipt,root,source,target,agent,model,fingerprint,phase,created,estimate,reserved)
             VALUES('lost','a','codex:a','codex:a','codex','m','f','unknown',0,14,1024);").unwrap();
            let body=body_bytes(&[ContentBlock::Text{text:"  identical  ".to_owned()}]).unwrap();
            db.execute("INSERT INTO custody VALUES(1,'local',?,'unknown')",[body]).unwrap();
            Ok(())
        }).await.unwrap();
    let content = core
        .acknowledge_unknown("codex:a".into(), 1, "codex:a".into(), true)
        .await
        .unwrap();
    assert_eq!(
        content,
        vec![ContentBlock::Text {
            text: "  identical  ".into()
        }]
    );
    assert!(
        core.acknowledge_unknown("codex:a".into(), 1, "codex:a".into(), true)
            .await
            .is_err()
    );
    core.ledger(|db| {
        assert_eq!(route(db, "codex:a", "codex").unwrap().spent, 14);
        assert_eq!(
            db.query_row("SELECT count(*) FROM operation", [], |r| r.get::<_, u64>(0))
                .unwrap(),
            1
        );
        Ok(())
    })
    .await
    .unwrap();
}
