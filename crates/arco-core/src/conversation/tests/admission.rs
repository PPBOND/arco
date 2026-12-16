use super::*;

#[tokio::test]
async fn isolated_side_admission_checks_budget_without_advancing_the_native_route() {
    let dir = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
    let core = Core::new(
        home,
        crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
    );
    core.ledger(|db| {
        db.execute_batch(
            "INSERT INTO route(root,active,revision) VALUES('codex:a','codex:a',9);
                 INSERT INTO member VALUES('codex:a','codex:a','codex');",
        )
        .map_err(internal)
    })
    .await
    .unwrap();
    core.remember_member("codex:a".into()).await.unwrap();
    let body = [ContentBlock::Text {
        text: "Side question".into(),
    }];
    let mut parent = snapshot();
    parent.thread.status = ThreadStatus::Running;
    let (seq, _) = core
        .admit_side_chat((parent.clone(), 0), &body)
        .await
        .unwrap()
        .unwrap();
    core.settle_side(seq, Some(ErrorCode::DeliveryUnknown))
        .await
        .unwrap();
    core.ledger(move |db| {
        let r = route(db, "codex:a", "codex").map_err(internal)?;
        assert_eq!(r.revision, 9);
        assert!(r.spent > 0);
        check_pending_delivery(db, "codex:a")?;
        let result: (i64, String, i64) = db
            .query_row(
                "SELECT reserved,kind,(SELECT count(*) FROM awaiting)
                 FROM operation JOIN billing USING(seq) WHERE seq=?",
                [seq],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map_err(internal)?;
        assert_eq!(result, (0, "sideEstimate".into(), 0));
        db.execute("UPDATE route SET limit_tokens=1 WHERE root='codex:a'", [])
            .map_err(internal)?;
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(
        core.admit_side_chat((parent, 0), &body)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Busy,
    );
}

#[tokio::test]
async fn confirmation_promotes_only_the_matching_anchors_and_rollback_invalidates_them() {
    let folder = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(folder.path().join(".arco"), folder.path().into()).unwrap();
    let registry =
        crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap();
    let core = Core::new(home, registry);
    core.ledger(|db| {
        db.execute_batch(
            "INSERT INTO route(root,active) VALUES('a','codex:a');
                INSERT INTO member VALUES('codex:a','a','codex');
                INSERT INTO operation(receipt, root, source, target, agent, model,
                    fingerprint, phase, created, estimate, reserved) VALUES('k', 'a', 'a',
                    'codex:a', 'codex', 'm', 'h', 'possible', 0, 1, 10);
                INSERT INTO awaiting VALUES(1,'codex:a',1);
                INSERT INTO pending_anchor VALUES(1,'approved');",
        )
        .map_err(internal)
    })
    .await
    .unwrap();
    verify_confirmation(core).await
}

async fn verify_confirmation(core: Arc<crate::service::Core>) {
    core.remember_member("codex:a".into()).await.unwrap();
    let mut s = snapshot();
    s.items.push(Item {
        kind: ItemKind::TurnEnd {
            usage: None,
            stop_reason: StopReason::EndTurn,
            duration_ms: None,
        },
        ..user(1, "")
    });
    let count = |db: &mut Connection| {
        db.query_row("SELECT count(*) FROM delivered", [], |row| {
            row.get::<_, i64>(0)
        })
        .map_err(internal)
    };
    core.native_confirmation(s.clone(), "wrong".into())
        .await
        .unwrap();
    assert_eq!(core.ledger(count).await.unwrap(), 0);
    core.ledger(|db| {
        apply_reply(db, 1, Some(arco_agent_api::SubmissionReply::Received)).map_err(internal)
    })
    .await
    .unwrap();
    assert_eq!(core.ledger(count).await.unwrap(), 1);
    core.native_confirmation(s.clone(), "1".into())
        .await
        .unwrap();
    core.native_confirmation(s, "1".into()).await.unwrap();
    assert_eq!(core.ledger(count).await.unwrap(), 1);
    core.ledger(|db| {
        let view = read_usage(
            db,
            route(db, "codex:a", "codex").map_err(internal)?,
            "codex:a",
            false,
        )
        .map_err(internal)?;
        assert_eq!((view.reserved, view.estimated, view.partial), (0, 1, 1));
        Ok(())
    })
    .await
    .unwrap();
    core.invalidate_coverage("codex:a".into()).await.unwrap();
    assert_eq!(core.ledger(count).await.unwrap(), 0);
}

#[tokio::test]
async fn unbound_option_change_ignores_exhausted_managed_model() {
    let folder = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(folder.path().join(".arco"), folder.path().into()).unwrap();
    let registry =
        crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap();
    let core = Core::new(home, registry);
    core.ledger(|db| {
        db.execute_batch("INSERT INTO model_budget VALUES('codex','m',20,10);")
            .map_err(internal)
    })
    .await
    .unwrap();
    let mut s = snapshot();
    s.options.push(arco_proto::ConfigOption {
        id: "model".into(),
        name: "Model".into(),
        description: None,
        category: ConfigCategory::Model,
        current_value: "previous".into(),
        choices: Vec::new(),
    });
    let change = ThreadSetOptionParams {
        thread_id: s.thread.id.clone(),
        option_id: "model".into(),
        value: "m".into(),
    };
    core.admit_model_change(s.clone(), &change).await.unwrap();
    core.remember_member(s.thread.id.clone()).await.unwrap();
    assert_eq!(
        core.admit_model_change(s, &change).await.unwrap_err().code,
        ErrorCode::Busy
    );
}

#[test]
fn reserve_margin_and_single_request_side_do_not_use_claude_turn_sum() {
    let mut s = snapshot();
    s.thread.agent_id = "claude".into();
    s.usage.last_turn = Some(TokenUsage {
        input: Some(1_200_000),
        ..Default::default()
    });
    assert_eq!(occupancy(&s), None);
    s.usage.last_turn.as_mut().unwrap().context_used = Some(60000);
    assert_eq!(occupancy(&s), Some(60000));
    assert_eq!(reserve_requests(60000, 100, 1).unwrap(), 60000 + 125 + 64);
    assert_eq!(reserve(60000, 100).unwrap(), 3 * (60000 + 125 + 64));
}
