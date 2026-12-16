use super::*;

#[test]
#[ignore = "Small synthetic observation. No agent runtime or provider charges."]
fn adaptive_window_observation() {
    for n in [16, 700, 10000] {
        let history = (1..=n)
            .map(|i| user(i, &format!("任务 {i} {}", "检查项目状态 abc ".repeat(18))))
            .collect::<Vec<_>>();
        let mut samples = Vec::new();
        let mut tokens = 0;
        for _ in 0..25 {
            let start = std::time::Instant::now();
            let mut sample = snapshot();
            (sample.items, sample.has_more) =
                crate::transcript::handoff::project_handoff(&history, 192, true);
            let (items, mut omissions) =
                extract(&sample, 1024 * 1024, &Default::default()).unwrap();
            let output = select_history(items, automatic_allowance(&sample, 0), &mut omissions);
            tokens = estimate(&output.iter().map(render_section).collect::<String>());
            samples.push(start.elapsed().as_micros());
        }
        samples.sort_unstable();
        eprintln!(
            "rows={n} tokens={tokens} local_extract_p50_us={} p95_us={}",
            samples[12], samples[23]
        );
    }
}

#[test]
fn selection_priority_never_reverses_a_user_correction() {
    let mut s = snapshot();
    s.items = vec![
        user(1, "Use PostgreSQL"),
        user(2, "Actually switch to SQLite"),
        user(3, "Add tests"),
    ];
    let (mut rows, _) = extract(&s, 4000, &Default::default()).unwrap();
    assert_eq!(rows[0].text, "Add tests");
    let mut old = rows[0].clone();
    old.text = "Earlier member".into();
    old.member_rank = 1;
    old.ordinal = 500;
    rows.push(old);
    let picked = select_history(rows, 4000, &mut Vec::new());
    assert_eq!(
        picked.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(),
        [
            "Earlier member",
            "Use PostgreSQL",
            "Actually switch to SQLite",
            "Add tests"
        ]
    );
    let body = format!(
        "{}{}\n",
        arco_proto::conversation::HANDOFF_HEADER,
        picked.iter().map(render_section).collect::<String>()
    );
    let (rows, "") = arco_proto::conversation::split_handoff(&body).unwrap() else {
        panic!("lost envelope")
    };
    assert!(rows.find("PostgreSQL").unwrap() < rows.find("SQLite").unwrap());
    assert!(rows.find("SQLite").unwrap() < rows.find("Add tests").unwrap());
    let legacy = body.replace(
        arco_proto::conversation::HANDOFF_HEADER,
        "Arco handoff · quoted history\n",
    );
    assert!(arco_proto::conversation::split_handoff(&legacy).is_some());
}

#[test]
fn handoff_limits_unknown_and_resumed_destinations_without_touching_the_body() {
    assert_eq!(handoff_capacity(196000, None, None, 1024), (32000, None, 0));
    assert_eq!(handoff_capacity(8000, None, None, 1024).0, 8000);
    let (max, room, work) = handoff_capacity(196000, Some(200000), Some(30000), 10000);
    assert_eq!((room, work), (Some(170000), 50000));
    assert!(max > 85000 && max < 86000);
    assert!((max + 10000) * 5 / 4 + work + 64 <= room.unwrap());
    assert_eq!(
        handoff_capacity(196000, Some(1000000), Some(1024), 3000).0,
        196000
    );
    assert_eq!(
        handoff_capacity(196000, Some(200000), Some(196000), 15000).0,
        0
    );
    assert_eq!(
        handoff_capacity(196000, Some(32768), Some(1200), 600).2,
        16000
    );
    assert_eq!(
        handoff_capacity(196000, Some(4096), Some(9000), u64::MAX).0,
        0
    );
    let mut dest = snapshot();
    dest.thread.model = Some("previous".into());
    dest.usage.last_turn = Some(TokenUsage {
        context_window: Some(1000000),
        context_used: Some(9000),
        ..Default::default()
    });
    assert_eq!(target_capacity(&dest, "different"), (None, None));
    assert_eq!(
        target_capacity(&dest, "previous"),
        (Some(1000000), Some(9000))
    );
}

#[test]
fn warning_threshold_matches_admission_and_latches_once_for_a_takeover() {
    for cost in [0, 100, 10000] {
        let amount = reserve(300, 100 + cost).unwrap() + 1024;
        let at = warning_threshold(Some(amount), 300, 100).unwrap();
        assert_eq!(cost, at);
    }
    let db = journal();
    let seq = operation(&db, "threshold", "possible");
    db.execute_batch(
        "UPDATE route SET warn=120 WHERE root='a';
            INSERT INTO model_policy(agent,model,warn) VALUES('B','threshold',120)",
    )
    .unwrap();
    assert!(latch_dispatch_warning(&db, seq).unwrap());
    assert!(!latch_dispatch_warning(&db, seq).unwrap());
    assert_eq!(
        db.query_row("SELECT warned FROM model_policy", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn coverage_counts_only_visible_catalog_roots_and_distinguishes_unmanaged_starts() {
    let store = crate::storage::Index::temporary();
    for name in ["existing", "new", "archived", "deleted"] {
        let mut thread = crate::sessions::new_summary("codex", name, name.into(), None);
        thread.archived = name == "archived";
        store
            .index(&thread, None, &Default::default(), name)
            .unwrap();
    }
    let managed = std::collections::HashSet::from([
        "codex:existing".into(),
        "codex:archived".into(),
        "codex:deleted".into(),
    ]);
    let state = r#"{"codex:deleted":{"deleted":true}}"#;
    assert_eq!(store.root_coverage(state, &managed).unwrap(), (1, 2));
    assert_eq!(
        store.root_coverage(state, &Default::default()).unwrap(),
        (0, 2)
    );
}

#[test]
fn approved_shortened_quotes_do_not_reappear_when_the_budget_changes() {
    let mut s = snapshot();
    s.items = vec![user(1, &"keep this exact sentence ".repeat(320))];
    let (all, _) = extract(&s, 32000, &Default::default()).unwrap();
    let short = select_history(all, 1000, &mut Vec::new());
    assert_eq!(short.len(), 1);
    assert!(short[0].text.contains("excerpt"));
    let approved = render_section(&short[0]);
    let covered = approved_anchors(&s, &short, &approved)
        .unwrap()
        .into_iter()
        .collect();
    assert!(extract(&s, 32000, &covered).unwrap().0.is_empty());
    assert!(
        approved_anchors(&s, &short, &approved.replace("keep", "edit"))
            .unwrap()
            .is_empty()
    );
    s.items[0] = user(1, "different content");
    assert_eq!(extract(&s, 32000, &covered).unwrap().0.len(), 1);
}

#[test]
fn redact_entire_pem_before_both_tail_boundaries() {
    let fragment = "test-secret-fragment";
    let key = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\nassertion at line 7\n",
        format!("{fragment}\n").repeat(600)
    );
    let tail = safe_log_tail(&key, 4096);
    assert!(!tail.contains(fragment));
    assert!(!excerpt(&key).contains(fragment));
    assert!(excerpt(&tail).contains("assertion at line 7"));
    assert!(!excerpt(&key[80..]).contains(fragment));
    assert!(
        !safe_log_tail(
            &format!("-----BEGIN EC PRIVATE KEY-----\n{}", fragment.repeat(500)),
            4096
        )
        .contains(fragment)
    );
    assert_eq!(excerpt(&"x".repeat(300000)), "[large log omitted]");
}
