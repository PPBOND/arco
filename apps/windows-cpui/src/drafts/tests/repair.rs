use super::*;

#[test]
fn a_touched_draft_keeps_new_text_and_restores_its_earlier_send_receipt() {
    let mut app = Conversation::default();
    let (backend, mut requests) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.drafts.insert("owner".into(), "newer text".into());
    app.mark_draft("owner");
    app.draft_reply(loaded(HashMap::from([(
        "owner".into(),
        Saved {
            text: "older text".into(),
            attempt: Some(attempt("owner", "old-receipt").into()),
            ..Default::default()
        },
    )])));
    assert_eq!(app.drafts["owner"], "newer text");
    assert_eq!(
        app.product.recovery["owner"].1["clientMessageId"],
        "old-receipt"
    );
    assert_eq!(
        app.product.composer.review_receipts["old-receipt"].0,
        "earlier send"
    );
    assert_eq!(
        app.product.composer.review_receipts["old-receipt"].2[0].text,
        "reply"
    );
    assert!(app.product.pending.is_empty());
    assert!(requests.try_recv().is_err());
}

#[test]
fn fatal_and_per_record_restore_errors_block_only_unknown_send_ownership() {
    let mut app = Conversation::default();
    app.draft_reply(Reply::LoadStatus("draft directory unavailable".into()));
    assert!(app.drafts_send_blocked("good") && app.drafts_send_blocked("broken"));
    assert!(!app.drafts_loading());
    app.draft_reply(Reply::Loaded(Load {
        drafts: HashMap::from([(
            "good".into(),
            Saved {
                text: "healthy".into(),
                ..Default::default()
            },
        )]),
        blocked: BTreeMap::from([(filename("broken"), "unsupported record".into())]),
        ..Default::default()
    }));
    assert!(!app.drafts_send_blocked("good"));
    assert!(app.drafts_send_blocked("broken"));
    assert!(!app.drafts_send_blocked("new"));
    app.product.composer.drafts.latest.insert("good".into(), 4);
    app.draft_reply(Reply::Failed {
        key: "good".into(),
        revision: 4,
        error: "disk full".into(),
    });
    assert!(!app.drafts_send_blocked("good"));
    app.drafts
        .insert("broken".into(), "edited during recovery".into());
    app.mark_draft("broken");
    app.draft_reply(loaded(HashMap::from([(
        "broken".into(),
        Saved {
            text: "old draft".into(),
            attempt: Some(attempt("broken", "recovered").into()),
            ..Default::default()
        },
    )])));
    assert!(!app.drafts_send_blocked("broken"));
    assert_eq!(app.drafts["broken"], "edited during recovery");
    assert_eq!(
        app.product.recovery["broken"].1["clientMessageId"],
        "recovered"
    );
}

#[test]
fn retrying_healthy_records_does_not_revive_already_settled_transactions() {
    let mut app = Conversation::default();
    let saved = Saved {
        attempt: Some(attempt("owner", "settled").into()),
        queued_edits: vec![QueuedEdit {
            id: "queue".into(),
            content: vec![ContentBlock::Text {
                text: "queued draft".into(),
            }],
        }],
        ..Default::default()
    };
    app.draft_reply(loaded(HashMap::from([("owner".into(), saved.clone())])));
    assert_eq!(app.drafts["owner"], "queued draft");
    app.product.recovery.remove("owner");
    app.product.composer.review_receipts.remove("settled");
    app.drafts.insert("owner".into(), "current draft".into());
    app.mark_draft("owner");
    app.draft_reply(loaded(HashMap::from([("owner".into(), saved)])));
    assert_eq!(app.drafts["owner"], "current draft");
    assert!(!app.product.recovery.contains_key("owner"));
    assert!(!app.product.composer.review_receipts.contains_key("settled"));
}

#[test]
fn conflicting_receipts_preserve_both_owners_until_an_explicit_retry() {
    let mut app = Conversation::default();
    app.product.recovery.insert(
        "owner".into(),
        ("threads.send", attempt("owner", "current").params),
    );
    app.drafts.insert("owner".into(), "current text".into());
    app.mark_draft("owner");
    let old = Saved {
        attempt: Some(attempt("owner", "earlier").into()),
        ..Default::default()
    };
    app.draft_reply(loaded(HashMap::from([("owner".into(), old.clone())])));
    assert!(app.drafts_send_blocked("owner"));
    assert!(!app.drafts_send_blocked("healthy"));
    assert_eq!(
        app.product.recovery["owner"].1["clientMessageId"],
        "current"
    );
    app.product.recovery.remove("owner");
    app.draft_reply(loaded(HashMap::from([("owner".into(), old)])));
    assert!(!app.drafts_send_blocked("owner"));
    assert_eq!(
        app.product.recovery["owner"].1["clientMessageId"],
        "earlier"
    );
    assert_eq!(app.drafts["owner"], "current text");
}

#[test]
fn repaired_records_keep_transactions_until_the_ui_has_imported_them() {
    let fixture = Fixture::new();
    let mut journal = Journal {
        blocked: BTreeMap::from([(filename("owner"), "unreadable".into())]),
        ..Default::default()
    };
    let previous = Saved {
        attempt: Some(attempt("owner", "earlier").into()),
        queued_edits: vec![QueuedEdit {
            id: "queue".into(),
            content: vec![ContentBlock::Text {
                text: "queue content".into(),
            }],
        }],
        ..Default::default()
    };
    save(&fixture.0, "owner", &previous, 1).unwrap();
    let mut pending = HashMap::from([(
        "owner".into(),
        Patch {
            revision: 2,
            draft: Saved {
                text: "newer text".into(),
                ..Default::default()
            },
        },
    )]);
    let replies = pending_writes(&fixture.0, &mut pending, &mut journal);
    assert!(
        matches!(&replies[0],Reply::Recovered(records) if records.len()==1 && records[0].0=="owner")
    );
    let saved = load(&fixture.0).unwrap().drafts.remove("owner").unwrap();
    assert_eq!(saved.text, "newer text");
    assert_eq!(saved.attempt.unwrap().params["clientMessageId"], "earlier");
    assert_eq!(saved.queued_edits[0].id, "queue");
    journal.claim(vec!["owner".into()]);
    pending.insert(
        "owner".into(),
        Patch {
            revision: 3,
            draft: Saved {
                text: "settled text".into(),
                ..Default::default()
            },
        },
    );
    pending_writes(&fixture.0, &mut pending, &mut journal);
    let settled = load(&fixture.0).unwrap().drafts.remove("owner").unwrap();
    assert_eq!(settled.text, "settled text");
    assert!(settled.attempt.is_none() && settled.queued_edits.is_empty());
}

#[test]
fn a_restart_claim_cannot_acknowledge_an_unreadable_record() {
    let mut journal = Journal::default();
    let old = Saved {
        attempt: Some(attempt("owner", "earlier").into()),
        ..Default::default()
    };
    journal.observe("owner", &old);
    journal.claim(vec!["owner".into()]);
    journal.observe("owner", &old);
    let mut current = Saved {
        text: "newer text".into(),
        ..Default::default()
    };
    journal.preserve("owner", &mut current).unwrap();
    assert!(current.attempt.is_none());
    journal
        .blocked
        .insert(filename("owner"), "unreadable after restart".into());
    journal.claim(vec!["owner".into()]);
    assert!(!journal.claimed.contains("owner"));
    journal.blocked.clear();
    journal.observe("owner", &old);
    journal.preserve("owner", &mut current).unwrap();
    assert_eq!(
        current.attempt.unwrap().params["clientMessageId"],
        "earlier"
    );
    assert_eq!(current.text, "newer text");
}

#[test]
fn exiting_after_a_fatal_retry_preserves_unconsumed_transactions_and_new_text() {
    let fixture = Fixture::new();
    fs::create_dir_all(&fixture.0).unwrap();
    let root = fixture.0.join("records");
    fs::write(&root, "temporarily unavailable").unwrap();
    let worker = Worker::start(root.clone(), cpui::Waker::new(|| {}));
    assert!(matches!(
        worker.rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        Reply::LoadStatus(_)
    ));
    worker
        .tx
        .send(Command::Write(vec![(
            "owner".into(),
            Patch {
                revision: 1,
                draft: Saved {
                    text: "latest edit".into(),
                    ..Default::default()
                },
            },
        )]))
        .unwrap();
    assert!(matches!(
        worker.rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        Reply::LoadStatus(_)
    ));
    fs::remove_file(&root).unwrap();
    save(
        &root,
        "owner",
        &Saved {
            attempt: Some(attempt("owner", "old-receipt").into()),
            ..Default::default()
        },
        2,
    )
    .unwrap();
    drop(worker);
    let saved = load(&root).unwrap().drafts.remove("owner").unwrap();
    assert_eq!(saved.text, "latest edit");
    assert_eq!(
        saved.attempt.unwrap().params["clientMessageId"],
        "old-receipt"
    );
}
