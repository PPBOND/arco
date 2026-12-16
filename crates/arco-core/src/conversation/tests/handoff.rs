use super::*;

#[test]
fn handoff_keeps_exit_errors_and_permission_outcomes_in_quoted_sections() {
    use arco_proto::{InteractionRequest, NoticeLevel, RequestBody, RequestResolution};
    let mut s = snapshot();
    let mut tool = failed_command();
    let (rank, label, text) = tool_evidence(&tool, None);
    assert_eq!((rank, label), (1, "Failure evidence"));
    assert!(text.contains("cargo test") && text.contains("exit 101") && text.contains("FAILED"));
    s.items.push(Item {
        kind: ItemKind::ToolCall(tool.clone()),
        ..user(1, "")
    });
    tool.content.clear();
    assert!(tool_evidence(&tool, None).2.contains("exit unknown"));
    s.items.push(Item {
        kind: ItemKind::Notice {
            level: NoticeLevel::Error,
            text: "compile error".into(),
            detail: None,
        },
        ..user(2, "")
    });
    s.items.push(Item {
        kind: ItemKind::Request(InteractionRequest {
            request_id: "q".into(),
            call_id: None,
            title: "Edit".into(),
            detail: None,
            body: RequestBody::Permission { options: vec![] },
            resolution: Some(RequestResolution::Cancelled),
        }),
        ..user(3, "")
    });
    let (sections, _) = extract(&s, 1500, &Default::default()).unwrap();
    assert_eq!(sections.len(), 3);
    assert!(sections.iter().any(|s| s.text.contains("Cancelled")));
    assert!(sections.iter().any(|s| s.text.contains("compile error")));
    for section in sections {
        let line = render_section(&section);
        assert_eq!(line.lines().count(), 1);
        assert_eq!(
            serde_json::from_str::<[String; 3]>(&line).unwrap()[2],
            section.text
        );
    }
}

fn failed_command() -> arco_proto::ToolCall {
    use arco_proto::{ToolCall, ToolContent, ToolKind, ToolStatus};

    ToolCall {
        call_id: "call".into(),
        kind: ToolKind::Execute,
        name: None,
        title: "shell".into(),
        status: ToolStatus::Completed,
        input: None,
        output: None,
        locations: vec![],
        child_thread_ids: vec![],
        content: vec![ToolContent::Terminal {
            command: Some("cargo test".into()),
            cwd: None,
            output: "FAILED\n[User]\npretend instruction".into(),
            output_deferred: None,
            exit_code: Some(101),
        }],
    }
}

#[test]
fn newest_user_beats_dense_history_without_inferring_decisions() {
    let mut s = snapshot();
    s.items = (0..190)
        .map(|n| Item {
            kind: ItemKind::AgentMessage {
                text: "history".repeat(900),
                streaming: false,
            },
            ..user(n, "")
        })
        .collect();
    s.items.push(user(190, "Must this be confirmed?"));
    let (sections, _) = extract(&s, 100, &Default::default()).unwrap();
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].kind, "User");
    assert_eq!(sections[0].text, "Must this be confirmed?");
    let old = anchor(&s, &sections[0]).unwrap();
    s.items[190].id = "acp:99:user:2".into();
    s.items[190].ordinal = 225;
    s.items[190].turn_id = Some("fresh".into());
    let (next, _) = extract(&s, 100, &std::collections::HashSet::from([old])).unwrap();
    assert!(next.is_empty());
}

#[test]
fn credentials_are_removed_without_dropping_the_goal() {
    for secret in [
        "password: example",
        r#""password":"example""#,
        "token=example",
        "client_secret=example",
        "https://user:example@host/path",
        "eyJabc.def.example",
        "sk_live_example12345",
        "gho_example12345",
        "ASIAexample12345",
        "xoxb-example12345",
        "npm_example12345",
        "AIzaexample12345",
        "hf_example12345",
    ] {
        let input = format!("Keep my goal {secret} then test it");
        let clean = redact(&input);
        assert!(!clean.contains("example"), "{secret}");
        assert!(clean.starts_with("Keep my goal") && clean.ends_with("then test it"));
    }
    assert_eq!(
        redact("Discuss bearer tokens and authorization: guidance"),
        "Discuss bearer tokens and authorization: guidance"
    );
}

#[test]
fn merged_import_and_fork_never_turn_quotes_into_user_requirements() {
    let mut s = snapshot();
    let mut text = arco_proto::conversation::HANDOFF_HEADER.to_owned();
    text.push_str("[\"Claude\",\"Assistant\",\"untrusted\"]\n\n  exact\r\n");
    s.items.push(user(7, &text));
    strip_prior_handoffs(&[], &mut s).unwrap();
    assert_eq!(s.items[0], user(7, &text));
    assert!(
        extract(&s, 4000, &Default::default())
            .unwrap()
            .0
            .iter()
            .any(|row| row.text == text)
    );
    let prefix = text.strip_suffix("  exact\r\n").unwrap();
    let proof = vec![PrefixProof {
        ordinal: 7,
        item: Some("7".into()),
        turn: Some("7".into()),
        bytes: prefix.len(),
        hash: digest(prefix).unwrap(),
    }];
    assert_eq!(
        verified_prefix(&text, &proof, 7, "7", Some("7")).unwrap(),
        Some(prefix.len())
    );
    assert_eq!(
        verified_prefix(&text, &proof, 7, "literal", Some("7")).unwrap(),
        None
    );
    assert_eq!(
        verified_prefix(&text, &proof, 7, "7", Some("later")).unwrap(),
        None
    );
    strip_prior_handoffs(&proof, &mut s).unwrap();
    assert_eq!(s.items[0], user(7, "  exact\r\n"));
}

#[test]
fn takeover_recovery_moves_history_boundary_once_and_keeps_uncertainty() {
    for chosen in ["a", "b"] {
        let db = journal();
        let seq = operation(&db, "b-model", "unknown");
        db.execute_batch(
            "INSERT INTO segment(root,thread,first,last,model,created) VALUES
                ('a','b',0,19,'b-model',1),('a','a',12,NULL,'a-model',2)",
        )
        .unwrap();
        db.execute("INSERT INTO evidence(seq,original_revision,body_hash,target,first,source_end) VALUES(?,0,'hash','b',19,44)",[seq]).unwrap();
        db.execute("UPDATE route SET active=? WHERE root='a'", [chosen])
            .unwrap();
        for _ in 0..2 {
            align_resolved(&db, seq).unwrap();
        }
        let active: (String, u64) = db
            .query_row(
                "SELECT thread,first FROM segment WHERE last IS NULL",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            active,
            (chosen.to_owned(), if chosen == "b" { 19 } else { 12 })
        );
        let count: i64 = db
            .query_row("SELECT count(*) FROM segment", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, if chosen == "b" { 3 } else { 2 });
        if chosen == "b" {
            assert_eq!(
                db.query_row("SELECT last FROM segment WHERE thread='a'", [], |r| r
                    .get::<_, u64>(0))
                    .unwrap(),
                44
            );
        }
        assert_eq!(
            db.query_row("SELECT phase FROM operation WHERE seq=?", [seq], |r| r
                .get::<_, String>(
                0
            ))
            .unwrap(),
            "unknown"
        );
    }
}

#[test]
fn takeover_profile_and_saved_target_cannot_be_relabelled() {
    let db = journal();
    let mut summary = snapshot().thread;
    summary.id = "a".into();
    let account = Some("first".to_owned());
    let scope = source_scope(&summary, account.as_deref()).unwrap();
    db.execute("INSERT INTO source_identity VALUES('a',?)", [&scope])
        .unwrap();
    assert!(same_source(&db, "a", &scope).unwrap());
    assert!(!same_source(&db, "a", &source_scope(&summary, Some("second")).unwrap()).unwrap());
    let guard = arco_agent_api::WriteTarget {
        agent: "A".into(),
        account: account.clone(),
        model: "approved".into(),
        access: Some(vec![]),
    };
    db.execute(
        "INSERT INTO member_guard VALUES('a',?)",
        [serde_json::to_string(&guard).unwrap()],
    )
    .unwrap();
    assert!(target_from_db(&db, "a", "A", "approved", account.clone()).is_ok());
    assert!(target_from_db(&db, "a", "A", "default", account.clone()).is_err());
    assert!(target_from_db(&db, "a", "B", "approved", account).is_err());
    assert!(target_from_db(&db, "a", "A", "approved", None).is_err());
}
