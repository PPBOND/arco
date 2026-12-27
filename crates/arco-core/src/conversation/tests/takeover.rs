use super::*;

#[tokio::test]
async fn takeover_failed_settle_recovers_without_replaying_or_resetting_inflight() {
    let dir = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
    let core = Core::new(
        home,
        crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
    );
    let gate = core.ledger_store.lifecycle.read().await;
    assert_eq!(
        core.recover_ledger("invalid".into())
            .await
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
    drop(gate);
    let seq=core.ledger(|db|{
            db.execute_batch("INSERT INTO route(root,active) VALUES('a','a');
            INSERT INTO member VALUES('a','a','A'),('b','a','B');").unwrap();
            let seq=operation(db,"attempt","dispatching");
            db.execute_batch("CREATE TEMP TRIGGER fail_settle BEFORE UPDATE OF phase ON operation WHEN NEW.phase='possible' BEGIN SELECT RAISE(FAIL,'disk fault'); END;").unwrap();
            Ok(seq)
        }).await.unwrap();
    assert!(
        core.settle_native(seq, &Ok(true), false, None, None, None)
            .await
            .is_err()
    );
    core.ledger(move |db| {
        let phase: String = db
            .query_row("SELECT phase FROM operation WHERE seq=?", [seq], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(phase, "unknown");
        Ok(())
    })
    .await
    .unwrap();
    assert!(core.queued_transition(seq, None).await.is_err());
}

#[test]
fn takeover_recovery_requires_digest_and_preserves_literal_envelopes() {
    let context = format!(
        "{}[\"provider\",\"assistant\",\"previous\"]\n\n",
        arco_proto::conversation::HANDOFF_HEADER
    );
    let body = vec![ContentBlock::Text {
        text: format!("{context}原文 "),
    }];
    let untouched = verified_recovery(body.clone(), None).unwrap();
    assert_eq!(untouched["content"][0]["text"], format!("{context}原文 "));
    assert!(verified_recovery(body.clone(), Some((context.len(), "stale".into()))).is_err());
    let split = verified_recovery(body, Some((context.len(), digest(&context).unwrap()))).unwrap();
    assert_eq!(split["content"][0]["text"], "原文 ");
    assert_eq!(split["context"], context);
}

#[test]
fn takeover_late_unknown_survives_concurrent_dispatch() {
    let db = journal();
    let older = operation(&db, "older", "possible");
    operation(&db, "later", "dispatching");
    apply_reply(&db, older, Some(arco_agent_api::SubmissionReply::Unknown)).unwrap();
    db.execute(
        "UPDATE operation SET phase='queued' WHERE receipt='later'",
        [],
    )
    .unwrap();
    assert!(check_pending_delivery(&db, "a").is_err());
    assert_eq!(
        read_usage(&db, route(&db, "a", "A").unwrap(), "a", false)
            .unwrap()
            .unknown,
        Some(older)
    );
}

#[tokio::test]
async fn takeover_side_timeout_preserves_exposure_until_review() {
    let dir = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
    let core = Core::new(
        home,
        crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
    );
    let seq=core.ledger(|db|{
            db.execute_batch("INSERT INTO route(root,active) VALUES('a','a');INSERT INTO member VALUES('a','a','A'),('b','a','B');").unwrap();
            Ok(operation(db,"side","possible"))
        }).await.unwrap();
    core.settle_side(seq, Some(ErrorCode::DeliveryUnknown))
        .await
        .unwrap();
    core.ledger(move |db| {
        assert_eq!(route(db, "a", "A").unwrap().spent, 20);
        assert!(check_model(db, "B", "side", Some(20), 1).is_err());
        Ok(())
    })
    .await
    .unwrap();
    core.close_estimate("a".into(), seq, 20).await.unwrap();
    core.ledger(|db| {
        assert_eq!(route(db, "a", "A").unwrap().spent, 0);
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn logical_timeline_reads_prior_cold_segments_without_starting_an_agent() {
    let dir = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
    let core = Core::new(
        home,
        crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
    );
    let mut old = snapshot();
    old.thread =
        crate::sessions::new_summary("claude", "old", "Earlier".into(), Some("work".into()));
    old.items = vec![user(1, "original goal"), user(3, "later instruction")];
    core.store
        .index(&old.thread, None, &Default::default(), "Earlier")
        .unwrap();
    core.ledger(move|db|{
            db.execute_batch("INSERT INTO route(root,active,revision) VALUES('claude:old','codex:current',2);
                INSERT INTO member VALUES('claude:old','claude:old','claude'),('codex:current','claude:old','codex');
                INSERT INTO segment(root,thread,first,last,model,created) VALUES('claude:old','claude:old',0,4,'opus',1),('claude:old','codex:current',6,NULL,'gpt',2);").unwrap();
            capture_history(db,&old)
        }).await.unwrap();
    core.remember_member("codex:current".into()).await.unwrap();
    let bindings = core.bindings(vec!["codex:current".into()]).await.unwrap();
    assert_eq!(bindings[0].members.len(), 2);
    let page = core
        .timeline_page(arco_proto::conversation::TimelineRequest {
            thread_id: "codex:current".into(),
            revision: None,
            segment: None,
            before: None,
            bounds_only: None,
        })
        .await
        .unwrap()
        .unwrap();
    assert_cold_timeline(&page, &core).await;
    core.invalidate_coverage("codex:current".into())
        .await
        .unwrap();
    let stale = core
        .timeline_page(arco_proto::conversation::TimelineRequest {
            thread_id: "codex:current".into(),
            revision: Some(page.revision),
            segment: None,
            before: None,
            bounds_only: None,
        })
        .await
        .unwrap_err();
    assert_eq!(stale.message, "Timeline changed");
}

async fn assert_cold_timeline(
    page: &arco_proto::conversation::TimelinePage,
    core: &Arc<crate::service::Core>,
) {
    assert_eq!(page.page.rows[0].text, "original goal");
    assert_eq!(page.page.rows[1].text, "later instruction");
    assert_eq!(page.first, 6);
    assert_eq!((page.start, page.end), (Some(0), Some(4)));
    assert!(page.next.is_none());
    assert!(core.sessions.get("claude:old").is_none());
    // A follow-up and a side question move the admission revision twice.
    for side in [false, true] {
        let mut follow = snapshot();
        follow.thread.id = "codex:current".into();
        let attempt = ("local".to_owned(), format!("follow-{side}"));
        let (seq, _) = core
            .admit_native(
                (follow, 6),
                &[ContentBlock::Text {
                    text: "follow".into(),
                }],
                Some(&attempt),
                side,
            )
            .await
            .unwrap()
            .unwrap();
        if side {
            core.settle_side(seq, None).await.unwrap();
        } else {
            core.settle_native(
                seq,
                &Ok(true),
                false,
                None,
                None,
                Some(Some(arco_agent_api::SubmissionReply::Received)),
            )
            .await
            .unwrap();
        }
        let older = core
            .timeline_page(arco_proto::conversation::TimelineRequest {
                thread_id: "codex:current".into(),
                revision: Some(page.revision),
                segment: Some(page.page.segment),
                before: Some(3),
                bounds_only: None,
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(older.page.rows[0].text, "original goal");
        assert_eq!(older.revision, page.revision);
    }
}
