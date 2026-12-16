use super::*;

#[test]
fn turn_local_usage_does_not_consume_an_inflight_side_reservation() {
    let db = Connection::open_in_memory().unwrap();
    schema(&db).unwrap();
    db.execute_batch(
        "INSERT INTO route(root,active,warn) VALUES('acp:a','acp:a',10);
            INSERT INTO member VALUES('acp:a','acp:a','acp');",
    )
    .unwrap();
    let mut s = snapshot();
    s.thread.id = "acp:a".into();
    s.thread.agent_id = "acp".into();
    for (ordinal, n) in [(1u64, 1000u64), (2, 900), (3, 1500)] {
        db.execute(
            "INSERT INTO operation(receipt, root, source, target, agent, model,
                    fingerprint, phase, created, estimate, reserved) VALUES(?, 'acp:a', 'acp:a',
                    'acp:a', 'acp', 'target', 'h', 'possible', 0, 100, 200)",
            [ordinal.to_string()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO awaiting VALUES(?,'acp:a',?)",
            params![db.last_insert_rowid(), ordinal],
        )
        .unwrap();
        s.items.push(Item {
            kind: ItemKind::TurnEnd {
                usage: Some(TokenUsage {
                    input: Some(n),
                    output: Some(2),
                    ..Default::default()
                }),
                duration_ms: None,
                stop_reason: StopReason::EndTurn,
            },
            ..user(ordinal, "")
        });
    }
    db.execute(
        "INSERT INTO operation(receipt, root, source, target, agent, model,
                fingerprint, phase, created, estimate, reserved) VALUES('side', 'acp:a',
                'acp:a', 'acp:a', 'acp', 'target', 'h', 'possible', 0, 50, 100)",
        [],
    )
    .unwrap();
    observe(&db, &s).unwrap();
    observe(&db, &s).unwrap();
    let read = || read_usage(&db, route(&db, "acp:a", "acp").unwrap(), "acp:a", false).unwrap();
    let summary = read();
    assert_eq!(summary.measured.input, Some(3400));
    assert_eq!(summary.models["acp / target"].output, Some(6));
    assert_eq!(summary.turns.len(), 3);
    assert_eq!((summary.estimated, summary.reserved), (50, 100));
    assert!(summary.warn_now);
    latch_warnings(&db, &summary.conversation_id).unwrap();
    assert!(!read().warn_now);
}

#[test]
fn incremental_handoff_keeps_utf8_and_omits_sensitive_blocks() {
    let mut s = snapshot();
    s.items = vec![
        user(0, "old"),
        user(1, "Bearer secret-example"),
        user(2, "  你好\r\n  "),
    ];
    let (text, omitted) = handoff(&s, Some(0), 1500);
    assert_eq!(
        serde_json::from_str::<[String; 3]>(text.lines().next().unwrap()).unwrap()[2],
        "  你好\r\n  "
    );
    assert!(text.contains("<redacted>"));
    assert!(omitted);
    assert_eq!(handoff(&s, Some(2), 16000).0, "");
    assert_eq!(handoff(&s, None, 0).0, "");
    assert_eq!(s.items[2], user(2, "  你好\r\n  "));
}

#[test]
fn acp_merged_echo_excludes_only_the_verified_prefix() {
    let db = Connection::open_in_memory().unwrap();
    schema(&db).unwrap();
    let mut s = snapshot();
    let prefix = "交接🙂\n";
    s.items = vec![user(1, &format!("{prefix}  body\r\n")), user(2, "other")];
    db.execute(
        "INSERT INTO route(root,active) VALUES(?1,?1)",
        [&s.thread.id],
    )
    .unwrap();
    db.execute(
        "INSERT INTO operation(receipt, root, source, target, agent, model,
                fingerprint, phase, created, estimate, reserved, handoff_hash,
                handoff_bytes) VALUES('r', ?1, 'previous', ?1, 'acp', 'm', 'h', 'confirmed',
                0, 2, 5, ?2, ?3)",
        params![s.thread.id, digest(prefix).unwrap(), prefix.len()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO handoff_item(seq,thread,ordinal) VALUES(1,?,1)",
        [&s.thread.id],
    )
    .unwrap();
    let literal = user(3, &format!("{prefix}genuine user text"));
    s.items.push(literal.clone());
    strip_prior_handoffs(&prior_prefixes(&db, &s.thread.id).unwrap(), &mut s).unwrap();
    assert_eq!(s.items[0], user(1, "  body\r\n"));
    assert_eq!(s.items[1], user(2, "other"));
    assert_eq!(s.items[2], literal);
}

#[test]
fn model_budget_counts_other_conversations_and_rolls_back() {
    let mut db = Connection::open_in_memory().unwrap();
    schema(&db).unwrap();
    db.execute_batch(
        "INSERT INTO route(root,active) VALUES('a','a'),('b','b');
            INSERT INTO operation(receipt, root, source, target, agent, model,
                fingerprint, phase, created, estimate, reserved) VALUES('r', 'a', 'a', 'a',
                'codex', 'm', 'h', 'confirmed', 0, 200, 1024);",
    )
    .unwrap();
    check_model(&db, "codex", "m", Some(1300), 76).unwrap();
    assert!(check_model(&db, "codex", "m", None, 77).is_err());
    check_model(&db, "claude", "m", None, 4000).unwrap();
    {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        check_model(&tx, "codex", "m", Some(0), 4000).unwrap();
    }
    assert!(check_model(&db, "codex", "m", None, 77).is_err());
}

#[test]
fn cumulative_samples_ignore_repeats_and_partial_regressions() {
    let db = Connection::open_in_memory().unwrap();
    schema(&db).unwrap();
    let mut s = snapshot();
    s.items.push(Item {
        kind: ItemKind::TurnEnd {
            stop_reason: StopReason::EndTurn,
            usage: None,
            duration_ms: None,
        },
        ..user(1, "")
    });
    db.execute_batch(
        "INSERT INTO route(root,active) VALUES('codex:a','codex:a');
            INSERT INTO operation(receipt, root, source, target, agent, model,
                fingerprint, phase, created, estimate, reserved) VALUES('sample', 'codex:a',
                'codex:a', 'codex:a', 'codex', 'm', 'h', 'confirmed', 0, 1, 20);
            INSERT INTO awaiting VALUES(1,'codex:a',0);",
    )
    .unwrap();
    for (n, out) in [
        (100, Some(20)),
        (120, Some(24)),
        (120, None),
        (104, Some(22)),
        (125, Some(25)),
    ] {
        s.usage.total = Some(TokenUsage {
            input: Some(n),
            cached_input: Some(5),
            output: out,
            ..Default::default()
        });
        observe(&db, &s).unwrap();
    }
    let counts: (u64, u64, Option<u64>) = db
        .query_row(
            "SELECT sum(input),sum(output),sum(reasoning) FROM meter",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(counts, (25, 5, None));
}

#[test]
fn concurrent_model_admission_cannot_spend_the_same_headroom() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("shared.sqlite3");
    let db = Connection::open(&file).unwrap();
    schema(&db).unwrap();
    db.execute_batch("INSERT INTO route(root,active) VALUES('a','a'),('b','b');")
        .unwrap();
    check_model(&db, "codex", "shared", Some(1500), 0).unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let handles = ["a", "b"].map(|root| {
        let barrier = barrier.clone();
        let file = file.clone();
        std::thread::spawn(move || {
            let mut db = Connection::open(file).unwrap();
            barrier.wait();
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            if check_model(&tx, "codex", "shared", None, 1000).is_err() {
                return false;
            }
            tx.execute(
                "INSERT INTO operation(receipt, root, source, target, agent, model,
                      fingerprint, phase, created, estimate, reserved) VALUES(?1, ?1, ?1, ?1,
                      'codex', 'shared', 'h', 'confirmed', 0, 800, 200)",
                [root],
            )
            .unwrap();
            tx.commit().unwrap();
            true
        })
    });
    assert_eq!(
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|v| *v)
            .count(),
        1
    );
}

#[test]
fn route_survives_restart_and_dispatch_is_exclusive() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("conversations.sqlite3");
    let db = Connection::open(&file).unwrap();
    schema(&db).unwrap();
    db.execute_batch(
        "INSERT INTO route(root,active) VALUES('a','a');
            INSERT INTO member VALUES('a', 'a', 'codex'), ('b', 'a', 'claude');
            UPDATE route SET active='b',revision=1;
            INSERT INTO operation(receipt, root, source, agent, model, fingerprint,
                phase, created, estimate, reserved) VALUES('r', 'a', 'a', 'claude', 'm',
                'h', 'dispatching', 0, 12, 1024);",
    )
    .unwrap();
    assert!(
        db.execute(
            "INSERT INTO operation(receipt, root, source, agent, model, fingerprint,
                    phase, created, estimate, reserved) VALUES('s', 'a', 'a', 'claude', 'm',
                    'h', 'dispatching', 0, 12, 1024)",
            []
        )
        .is_err()
    );
    drop(db);
    let db = Connection::open(file).unwrap();
    schema(&db).unwrap();
    let r = route(&db, "b", "codex").unwrap();
    assert_eq!(r.root, "a");
    assert_eq!(r.active, "b");
    assert_eq!(r.destination.as_deref(), Some("a"));
    assert_eq!(r.spent, 1036);
    db.execute(
        "UPDATE operation SET estimate=75, reserved=0, phase='confirmed'
                WHERE receipt='r'",
        [],
    )
    .unwrap();
    assert_eq!(route(&db, "a", "claude").unwrap().spent, 75);
    db.execute_batch(
        "UPDATE route SET active='a',revision=2
                WHERE root='a';
            INSERT INTO coverage(destination, source, ordinal) VALUES('b', 'a', 31);",
    )
    .unwrap();
    let returned = route(&db, "a", "claude").unwrap();
    assert_eq!(returned.active, "a");
    assert_eq!(returned.destination.as_deref(), Some("b"));
    assert_eq!(returned.cursor, Some(31));
}

#[test]
#[ignore = "Run with pinned affinity on the selected NAS"]
fn bounded_handoff_profile() {
    let mut s = snapshot();
    s.items = (0..96).map(|n| user(n, &"abc🙂".repeat(100))).collect();
    s.has_more = true;
    for tier in [1500, 6000, 16000, 32000, 196000] {
        let now = std::time::Instant::now();
        let mut tokens = 0;
        for _ in 0..1000 {
            let (text, _) = handoff(std::hint::black_box(&s), None, tier);
            tokens = estimate(&text);
            assert!(tokens <= tier);
        }
        eprintln!(
            "tier={tier} tokens={tokens} elapsed_us={}",
            now.elapsed().as_micros()
        );
    }
}
