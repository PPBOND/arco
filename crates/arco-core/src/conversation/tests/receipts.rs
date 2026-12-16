use super::*;

#[test]
fn rejected_takeover_holds_both_routes_and_preserves_recovery() {
    use arco_agent_api::SubmissionReply::*;
    let db = journal();
    let seq = operation(&db, "reject", "possible");
    db.execute(
        "INSERT INTO custody VALUES(?,'local',X'5b5d','pending')",
        [seq],
    )
    .unwrap();
    apply_reply(&db, seq, Some(Rejected)).unwrap();
    assert!(require_route_choice(&db, "a").is_err());
    let view = read_usage(&db, route(&db, "a", "A").unwrap(), "a", false).unwrap();
    assert_eq!(view.unknown, Some(seq));
    assert_eq!(view.recovery, vec![seq]);
    let settled = operation(&db, "final", "settled");
    apply_reply(&db, settled, Some(Unknown)).unwrap();
    assert_eq!(
        db.query_row("SELECT phase FROM operation WHERE seq=?", [settled], |r| {
            r.get::<_, String>(0)
        })
        .unwrap(),
        "settled"
    );
}

#[test]
fn late_received_reconciles_without_overwriting_a_user_choice() {
    for checked in [true, false] {
        let db = journal();
        let seq = operation(&db, "unknown", "unknown");
        db.execute(
            "INSERT INTO evidence VALUES(?,0,'digest','b',0,0,?)",
            params![seq, checked],
        )
        .unwrap();
        apply_reply(&db, seq, Some(arco_agent_api::SubmissionReply::Received)).unwrap();
        assert_eq!(
            route(&db, "a", "A").unwrap().active,
            if checked { "a" } else { "b" }
        );
    }
}

#[test]
fn new_turn_counter_drop_rebases_then_counts_the_next_delta() {
    let db = journal();
    let mut s = snapshot();
    s.thread.id = "b".into();
    db.execute("INSERT INTO counters VALUES('b',900,0,50,0)", [])
        .unwrap();
    for (turn, input) in [(1, 40), (2, 75)] {
        let seq = operation(&db, &format!("op-{turn}"), "possible");
        db.execute("INSERT INTO awaiting VALUES(?,'b',?)", params![seq, turn])
            .unwrap();
        s.items.push(Item {
            kind: ItemKind::TurnEnd {
                usage: None,
                stop_reason: StopReason::EndTurn,
                duration_ms: None,
            },
            ..user(turn, "")
        });
        s.usage.total = Some(TokenUsage {
            input: Some(input),
            output: Some(3),
            ..Default::default()
        });
        observe(&db, &s).unwrap();
    }
    assert_eq!(
        db.query_row("SELECT sum(input) FROM meter", [], |r| r.get::<_, u64>(0))
            .unwrap(),
        35
    );
}

#[test]
fn startup_repairs_stale_membership_backup_without_reset() {
    let folder = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(folder.path().join(".arco"), folder.path().into()).unwrap();
    let db = Ledger::connect(&home.root().join("conversations.sqlite3"), true).unwrap();
    db.execute_batch(
        "INSERT INTO route(root,active) VALUES('a','a');
            INSERT INTO member VALUES('a','a','A');",
    )
    .unwrap();
    drop(db);
    home.change_state(|s| {
        s.managed_threads.insert("orphan".into());
    })
    .unwrap();
    let ledger = Ledger::open(&home);
    assert!(!ledger.damaged.load(std::sync::atomic::Ordering::Acquire));
    assert!(ledger.members.read().unwrap().contains("a"));
    assert!(!ledger.members.read().unwrap().contains("orphan"));
    assert!(home.read_state(|s| s.conversation_store.is_some()));
}

#[test]
fn startup_preserves_uncertain_attempts_and_recovers_only_unsent_bodies() {
    let db = journal();
    operation(&db, "pending", "dispatching");
    operation(&db, "orphan", "queued");
    let held = operation(&db, "held", "queued");
    db.execute(
        "INSERT INTO custody VALUES(?,'local',X'5b5d','pending')",
        [held],
    )
    .unwrap();
    db.execute(
        "INSERT INTO reservation VALUES('a','draft',X'5b5d','waiting')",
        [],
    )
    .unwrap();
    for _ in 0..2 {
        reconcile_startup(&db).unwrap();
        let view = read_usage(&db, route(&db, "a", "B").unwrap(), "a", false).unwrap();
        assert_eq!(view.unknown, Some(1));
        assert_eq!(view.recovery, vec![0, held]);
        assert_eq!(view.reserved, 200);
        assert_eq!(view.exposure, 240);
    }
}

#[test]
fn late_evidence_cannot_undo_a_newer_route_choice() {
    for checked in [false, true] {
        let db = journal();
        let seq = operation(&db, "late", if checked { "superseded" } else { "unknown" });
        db.execute(
            "INSERT INTO evidence VALUES(?,0,'body','b',3,0,?)",
            params![seq, checked],
        )
        .unwrap();
        reconcile_proof(&db, "b", "turn", 3, "wrong").unwrap();
        assert_eq!(route(&db, "a", "A").unwrap().active, "a");
        reconcile_proof(&db, "b", "turn", 3, "body").unwrap();
        reconcile_proof(&db, "b", "turn", 3, "body").unwrap();
        assert_eq!(
            route(&db, "a", "A").unwrap().active,
            if checked { "a" } else { "b" }
        );
        assert_eq!(route(&db, "a", "A").unwrap().spent, 20);
    }
}

#[test]
fn ambiguous_delivery_is_never_a_model_restore_signal() {
    assert!(!proven_rejection(ErrorCode::DeliveryUnknown));
    assert!(!proven_rejection(ErrorCode::Internal));
    assert!(proven_rejection(ErrorCode::NotResumable));
    let db = journal();
    let seq = operation(&db, "acp", "possible");
    apply_reply(&db, seq, Some(arco_agent_api::SubmissionReply::Unknown)).unwrap();
    assert_eq!(
        read_usage(&db, route(&db, "a", "B").unwrap(), "a", false)
            .unwrap()
            .unknown,
        Some(seq)
    );
    apply_reply(&db, seq, Some(arco_agent_api::SubmissionReply::Received)).unwrap();
    assert_eq!(route(&db, "a", "A").unwrap().spent, 20);
    let seq = operation(&db, "auth", "possible");
    apply_reply(&db, seq, Some(arco_agent_api::SubmissionReply::Rejected)).unwrap();
    assert_eq!(route(&db, "a", "A").unwrap().spent, 20);
}

#[test]
fn missing_first_count_does_not_shift_the_second_model() {
    let db = journal();
    let mut s = snapshot();
    s.thread.id = "b".into();
    s.thread.agent_id = "B".into();
    for (ordinal, model, usage) in [
        (1, "first", None),
        (
            2,
            "second",
            Some(TokenUsage {
                input: Some(50),
                output: Some(4),
                ..Default::default()
            }),
        ),
    ] {
        let seq = operation(&db, model, "possible");
        db.execute(
            "INSERT INTO awaiting VALUES(?,'b',?)",
            params![seq, ordinal],
        )
        .unwrap();
        s.items.push(Item {
            kind: ItemKind::TurnEnd {
                stop_reason: StopReason::Error,
                usage,
                duration_ms: None,
            },
            ..user(ordinal, "")
        });
    }
    observe(&db, &s).unwrap();
    observe(&db, &s).unwrap();
    let view = read_usage(&db, route(&db, "b", "B").unwrap(), "b", false).unwrap();
    assert_eq!(view.reserved, 0);
    assert_eq!(view.estimated, 20);
    assert_eq!(view.models["B / second"].input, Some(50));
    assert_eq!(view.exposure, 74);
}

#[tokio::test]
async fn finalization_waits_for_a_busy_ledger_and_releases_side_reserve() {
    let folder = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(folder.path().join(".arco"), folder.path().into()).unwrap();
    let registry =
        crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap();
    let core = Core::new(home, registry);
    let seq = core
        .ledger(|db| {
            db.execute_batch(
                "INSERT INTO route(root, active) VALUES('a', 'a');
                  INSERT INTO member VALUES('a', 'a', 'A');",
            )
            .map_err(internal)?;
            Ok(operation(db, "side", "possible"))
        })
        .await
        .unwrap();
    let permits = core
        .ledger_store
        .slots
        .clone()
        .acquire_many_owned(1)
        .await
        .unwrap();
    let actor = core.clone();
    let pending = tokio::spawn(async move { actor.settle_side(seq, None).await });
    tokio::task::yield_now().await;
    assert!(!pending.is_finished());
    drop(permits);
    pending.await.unwrap().unwrap();
    assert_eq!(
        core.ledger(|db| route(db, "a", "A").map_err(internal))
            .await
            .unwrap()
            .spent,
        20
    );
}

#[test]
fn checked_integers_and_phase_constraint() {
    let db = Connection::open_in_memory().unwrap();
    schema(&db).unwrap();
    assert_eq!(
        db.query_row("SELECT ?", [12usize], |row| row.get::<_, u64>(0))
            .unwrap(),
        12
    );
    assert!(
        db.query_row("SELECT -1", [], |row| row.get::<_, usize>(0))
            .is_err()
    );
    assert!(
        db.execute(
            "INSERT INTO route(root,active,exposure) VALUES('a','a',?)",
            [u64::MAX]
        )
        .is_err()
    );
    db.execute("INSERT INTO route(root,active) VALUES('a','a')", [])
        .unwrap();
    assert!(
        db.execute(
            "INSERT INTO operation(receipt, root, source, agent, model, fingerprint,
                    phase, created, estimate, reserved)
                    VALUES('x','a','a','a','m','h','accepted',0,0,0)",
            []
        )
        .is_err()
    );
}

#[test]
fn deleted_target_requires_a_new_preview_and_has_no_inherited_coverage() {
    let mut r = Route {
        destination: Some("old".into()),
        cursor: Some(99),
        ..Default::default()
    };
    r.delivered.insert("old proof".into());
    r.replace_deleted(|_| false);
    assert!(r.destination.is_some());
    r.replace_deleted(|id| id == "old");
    assert!(r.destination.is_none());
    assert_eq!(r.gap.as_deref(), Some("old"));
    assert!(r.cursor.is_none() && r.delivered.is_empty());
}

#[test]
fn edited_repeated_sections_cannot_prove_both_occurrences() {
    let mut s = snapshot();
    s.items = vec![user(1, "same"), user(2, "same")];
    let (sections, _) = extract(&s, 1500, &Default::default()).unwrap();
    let one = render_section(&sections[0]);
    assert!(approved_anchors(&s, &sections, &one).unwrap().is_empty());
    assert_eq!(
        approved_anchors(&s, &sections, &one.repeat(2))
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn delivery_holes_and_changed_text_survive_anchor_filter() {
    let mut s = snapshot();
    s.items = vec![
        user(1, "goal"),
        user(2, "task-list"),
        user(3, "sk-1234567890abcdef"),
    ];
    let (all, omitted) = extract(&s, 1500, &Default::default()).unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].text, "<redacted>");
    assert!(omitted.iter().any(|s| s.contains("Sensitive")));
    let covered = std::collections::HashSet::from([anchor(&s, &all[1]).unwrap()]);
    let (pending, _) = extract(&s, 1500, &covered).unwrap();
    assert_eq!(pending.len(), 2);
    assert_eq!(pending[1].text, "goal");
    s.items[1] = user(2, "rewritten");
    assert_eq!(extract(&s, 1500, &covered).unwrap().0.len(), 3);
    assert!(command(&[ContentBlock::Text {
        text: " /review".into()
    }]));
    assert!(!command(&[ContentBlock::File {
        path: "main.rs".into(),
        name: None
    }]));
}

#[test]
fn mode_and_danger_are_present_in_access_review() {
    let option = arco_proto::ConfigOption {
        id: "permissions".into(),
        name: "Access".into(),
        description: None,
        category: ConfigCategory::Mode,
        current_value: "bypass".into(),
        choices: vec![arco_proto::ConfigChoice {
            value: "bypass".into(),
            name: "Bypass".into(),
            description: None,
            group: None,
            danger: true,
        }],
    };
    let shown = access(&[option]);
    assert!(shown[0].contains("permissions=bypass"));
}
