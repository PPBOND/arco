use super::*;

#[test]
fn partial_turn_replays_keep_each_counter_once() {
    let db = journal();
    operation(&db, "main", "confirmed");
    db.execute("INSERT INTO awaiting VALUES(1,'b',1)", [])
        .unwrap();
    let mut s = snapshot();
    s.thread.id = "b".into();
    s.thread.agent_id = "B".into();
    let mut report = |input, cached_input, output| {
        s.items = vec![Item {
            kind: ItemKind::TurnEnd {
                usage: Some(TokenUsage {
                    input,
                    cached_input,
                    output,
                    ..Default::default()
                }),
                stop_reason: StopReason::EndTurn,
                duration_ms: None,
            },
            ..user(1, "")
        }];
        observe(&db, &s).unwrap();
    };
    let read = || read_usage(&db, route(&db, "b", "B").unwrap(), "b", false).unwrap();
    report(Some(7), Some(2), None);
    report(None, None, Some(3));
    assert_eq!(read().estimated, 20);
    report(Some(7), Some(2), Some(3));
    assert_eq!(read().exposure, 10);
    report(Some(9), None, None);
    report(Some(9), Some(2), Some(3));
    let view = read();
    assert_eq!(view.exposure, 12);
    assert_eq!(view.measured.input, Some(9));
    assert_eq!(view.measured.cached, Some(2));
    assert_eq!(view.measured.output, Some(3));
    let changes = db.total_changes();
    report(Some(9), Some(2), Some(3));
    assert_eq!(db.total_changes(), changes);
}

#[test]
fn restart_retires_ordinal_matches_and_unallocated_is_idempotent() {
    let db = journal();
    operation(&db, "missed", "confirmed");
    db.execute_batch("INSERT INTO awaiting VALUES(1,'b',1)")
        .unwrap();
    reconcile_startup(&db).unwrap();
    let mut s = snapshot();
    s.thread.id = "b".into();
    s.thread.agent_id = "B".into();
    s.items.push(Item {
        kind: ItemKind::TurnEnd {
            usage: Some(TokenUsage {
                input: Some(7),
                ..Default::default()
            }),
            stop_reason: StopReason::EndTurn,
            duration_ms: None,
        },
        ..user(1, "")
    });
    observe(&db, &s).unwrap();
    let ItemKind::TurnEnd {
        usage: Some(usage), ..
    } = &mut s.items.last_mut().unwrap().kind
    else {
        unreachable!()
    };
    usage.input = None;
    usage.output = Some(3);
    observe(&db, &s).unwrap();
    let changes = db.total_changes();
    observe(&db, &s).unwrap();
    assert_eq!(db.total_changes(), changes);
    let view = read_usage(&db, route(&db, "b", "B").unwrap(), "b", false).unwrap();
    assert_eq!(
        (view.gaps, view.unallocated.input, view.unallocated.output),
        (1, Some(7), Some(3))
    );
    assert_eq!((view.reserved, view.estimated, view.exposure), (0, 20, 20));
    assert!(view.models.is_empty());
}

#[test]
fn confirmed_zero_delta_and_period_corrections_leave_new_budget_intact() {
    let db = journal();
    let mut s = snapshot();
    s.thread.id = "b".into();
    s.usage.total = Some(TokenUsage {
        input: Some(15),
        output: Some(2),
        ..Default::default()
    });
    observe(&db, &s).unwrap();
    let seq = operation(&db, "zero", "possible");
    apply_reply(&db, seq, Some(arco_agent_api::SubmissionReply::Received)).unwrap();
    db.execute_batch(
        "INSERT INTO awaiting VALUES(1,'b',1);
            INSERT INTO period(root) VALUES('a');INSERT INTO cutoff VALUES('a',1);
            INSERT INTO model_policy(agent,model,cut) VALUES('B','zero',1);",
    )
    .unwrap();
    s.items.push(Item {
        kind: ItemKind::TurnEnd {
            usage: None,
            stop_reason: StopReason::EndTurn,
            duration_ms: None,
        },
        ..user(1, "")
    });
    observe(&db, &s).unwrap();
    let view = read_usage(&db, route(&db, "b", "B").unwrap(), "b", false).unwrap();
    assert_eq!((view.reserved, view.estimated, view.exposure), (0, 0, 0));
    assert_eq!(view.measured.input, Some(0));
    let changes = db.total_changes();
    observe(&db, &s).unwrap();
    assert_eq!(db.total_changes(), changes);
    s.usage.total.as_mut().unwrap().input = Some(47);
    observe(&db, &s).unwrap();
    let view = read_usage(&db, route(&db, "b", "B").unwrap(), "b", false).unwrap();
    assert_eq!(view.measured.input, Some(32));
    assert_eq!(view.exposure, 0);
    assert_eq!(view.policies[0].spent, 0);
}

#[test]
fn child_usage_replaces_main_loop_and_charges_each_concrete_model_once() {
    let db = journal();
    let mut s = snapshot();
    s.thread.id = "b".into();
    s.thread.agent_id = "claude".into();
    operation(&db, "main", "confirmed");
    db.execute_batch("INSERT INTO awaiting VALUES(1,'b',1)")
        .unwrap();
    s.items.push(Item {
        kind: ItemKind::TurnEnd {
            usage: Some(TokenUsage {
                input: Some(10),
                output: Some(2),
                ..Default::default()
            }),
            stop_reason: StopReason::EndTurn,
            duration_ms: None,
        },
        ..user(1, "")
    });
    observe(&db, &s).unwrap();
    let read = || read_usage(&db, route(&db, "b", "B").unwrap(), "b", false).unwrap();
    assert_eq!(read().partial, 1);
    db.execute_batch("INSERT INTO provider_delta VALUES('b','1','main',10,2,2,NULL),('b','1','child',30,10,5,NULL);
            INSERT INTO model_policy(agent,model,warn) VALUES('B','child',34);").unwrap();
    observe(&db, &s).unwrap();
    observe(&db, &s).unwrap();
    let v = read();
    assert_eq!((v.exposure, v.partial, v.reserved), (47, 0, 0));
    assert_eq!(v.models["B / main"].input, Some(10));
    assert_eq!(v.models["B / child"].output, Some(5));
    assert_eq!((v.policies[0].spent, v.policies[1].spent), (35, 12));
    assert!(v.warn_now);
    latch_warnings(&db, &v.conversation_id).unwrap();
    assert!(!read().warn_now);
    check_model(&db, "B", "child", Some(40), 5).unwrap();
    assert!(check_model(&db, "B", "child", None, 6).is_err());
    assert!(check_model(&db, "B", "opus", None, 1).is_err());
    assert!(check_model(&db, "B", "unknown", None, 1).is_err());
}
