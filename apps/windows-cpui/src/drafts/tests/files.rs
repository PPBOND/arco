use super::*;

#[cfg(windows)]
#[test]
fn long_windows_draft_paths_keep_atomic_overwrites_and_unicode() {
    use std::os::windows::ffi::OsStrExt;

    let fixture = Fixture::new();
    let root = fixture
        .0
        .join("long-draft-directory-".to_owned() + &"x".repeat(180));
    let key = "codex:长路径/owner";
    assert!(root.join(filename(key)).as_os_str().encode_wide().count() > 260);
    save(
        &root,
        key,
        &Saved {
            text: "before 中文".into(),
            ..Default::default()
        },
        1,
    )
    .unwrap();
    save(
        &root,
        key,
        &Saved {
            text: "after 中文 🦊".into(),
            attachments: vec![ContentBlock::Image {
                mime_type: "image/png".into(),
                data: Some("AA==".into()),
                uri: None,
            }],
            ..Default::default()
        },
        2,
    )
    .unwrap();
    let loaded = load(&root).unwrap().drafts.remove(key).unwrap();
    assert_eq!(loaded.text, "after 中文 🦊");
    assert_eq!(loaded.attachments.len(), 1);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
    assert_eq!(fs::read_dir(root.join(IMAGE_DIR)).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn windows_move_paths_preserve_utf16_and_verbatim_and_normalize_relative_and_unc() {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    let terminated = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    for path in [
        r"\\?\C:\arco\..\draft.json",
        r"\\?\UNC\server\share\draft.json",
        r"\\.\C:\draft.json",
    ] {
        assert_eq!(
            move_path(Path::new(path)).unwrap(),
            terminated(Path::new(path))
        );
    }
    assert_eq!(
        move_path(Path::new(r"\\server\share\folder\..\draft.json")).unwrap(),
        terminated(Path::new(r"\\?\UNC\server\share\draft.json"))
    );
    assert_eq!(
        move_path(Path::new(r".\relative\..\draft.json")).unwrap(),
        move_path(&std::env::current_dir().unwrap().join("draft.json")).unwrap()
    );
    let unusual =
        OsString::from_wide(&[b'C' as u16, b':' as u16, b'\\' as u16, 0xd800, b'x' as u16]);
    let mut expected = r"\\?\".encode_utf16().collect::<Vec<_>>();
    expected.extend(unusual.encode_wide());
    expected.push(0);
    assert_eq!(move_path(Path::new(&unusual)).unwrap(), expected);
    let nul = OsString::from_wide(&[b'C' as u16, b':' as u16, b'\\' as u16, 0]);
    assert_eq!(
        move_path(Path::new(&nul)).unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
}

#[test]
fn takeover_file_round_trip_keeps_destination_and_exact_body() {
    let fixture = Fixture::new();
    let key = "codex:source";
    let target = serde_json::json!({"agentId":"claude","optionId":"model","model":"opus","label":"Opus","account":"Work","version":"fixture","permissionMode":"bypassPermissions"});
    let content = serde_json::json!([{"type":"text","text":"  \r\n中文 "},{"type":"file","path":"note.md","name":"note.md"},{"type":"text","text":"last "}]);
    let params = serde_json::json!({"threadId":key,"target":target,"content":content,"clientMessageId":"r1"});
    save(
        &fixture.0,
        key,
        &Saved {
            target: Some(serde_json::from_value(target).unwrap()),
            text: "newer draft".into(),
            attempt: Some(Arc::new(Attempt {
                image_slots: vec![],
                method: "conversations.submit".to_owned(),
                params: params.clone(),
                text: "sent".into(),
                reviews: vec![],
                replies: vec![],
            })),
            ..Default::default()
        },
        1,
    )
    .unwrap();
    let data = load(&fixture.0).unwrap().drafts.remove(key).unwrap();
    let mut app = Conversation::default();
    app.import_drafts(vec![(key.into(), Some(data))]);
    assert_eq!(app.product.continuity.routes[key].target.model, "opus");
    // The access comes from the conversation now, and nothing is sent by itself.
    let target = &app.product.continuity.routes[key].target;
    assert!(target.permission_mode.is_none());
    assert!(app.product.continuity.routes[key].sending.is_none());
    assert!(app.product.pending.is_empty());
    assert_eq!(app.product.recovery[key].1, params);
    assert_eq!(app.drafts[key], "newer draft");
}

#[test]
fn per_conversation_atomic_updates_preserve_other_drafts_and_unicode_attachments() {
    let fixture = Fixture::new();
    let key = "codex:中文:/unsafe\\name";
    save(
        &fixture.0,
        key,
        &Saved {
            text: "before".into(),
            ..Default::default()
        },
        1,
    )
    .unwrap();
    save(
        &fixture.0,
        "other",
        &Saved {
            text: "keep".into(),
            ..Default::default()
        },
        2,
    )
    .unwrap();
    save(
        &fixture.0,
        key,
        &Saved {
            text: "after 中文".into(),
            attachments: vec![ContentBlock::Image {
                mime_type: "image/png".into(),
                data: Some("AA==".into()),
                uri: None,
            }],
            ..Default::default()
        },
        3,
    )
    .unwrap();
    let loaded = load(&fixture.0).unwrap().drafts;
    assert_eq!(loaded[key].text, "after 中文");
    assert_eq!(loaded["other"].text, "keep");
    assert_eq!(loaded[key].attachments.len(), 1);
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 3);
    save(&fixture.0, key, &Saved::default(), 4).unwrap();
    let loaded = load(&fixture.0).unwrap().drafts;
    assert!(!loaded.contains_key(key));
    assert_eq!(loaded["other"].text, "keep");
}

#[test]
fn a_future_or_mismatched_record_is_preserved_for_manual_recovery() {
    let fixture = Fixture::new();
    fs::create_dir_all(&fixture.0).unwrap();
    let path = fixture.0.join(filename("a"));
    let original = br#"{"version":100,"key":"a","draft":{"text":"keep"}}"#;
    fs::write(&path, original).unwrap();
    assert!(
        load(&fixture.0)
            .unwrap()
            .blocked
            .contains_key(&filename("a"))
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    fs::write(&path, br#"{"version":1,"key":"b","draft":{"text":"keep"}}"#).unwrap();
    assert!(
        load(&fixture.0)
            .unwrap()
            .blocked
            .contains_key(&filename("a"))
    );
}

#[test]
fn malformed_receipts_block_only_their_own_draft() {
    let fixture = Fixture::new();
    let good = Saved {
        text: "unsent".into(),
        ..Default::default()
    };
    save(&fixture.0, "good", &good, 1).unwrap();
    let mut child = attempt("", "child");
    child.params["parentId"] = "codex:parent".into();
    let mut broken = attempt("bad", "broken");
    broken.params = serde_json::json!(42);
    for (key, receipt) in [("", child), ("bad", broken)] {
        let file = File {
            version: 2,
            key: key.into(),
            draft: Saved {
                attempt: Some(receipt.into()),
                ..Default::default()
            },
        };
        let bytes = serde_json::to_vec(&file).unwrap();
        fs::write(fixture.0.join(filename(key)), bytes).unwrap();
    }
    let loaded = load(&fixture.0).unwrap();
    assert_eq!(loaded.drafts["good"].text, "unsent");
    assert!(loaded.blocked.contains_key(&filename("bad")));
    assert!(loaded.blocked.contains_key(&filename("")));
}

#[test]
fn one_corrupt_record_does_not_block_valid_drafts_or_unrelated_writes() {
    let fixture = Fixture::new();
    fs::create_dir_all(&fixture.0).unwrap();
    let path = fixture.0.join(filename("broken"));
    let original = br#"{"version":100,"key":"broken","draft":{"text":"keep"}}"#;
    fs::write(&path, original).unwrap();
    save(
        &fixture.0,
        "good",
        &Saved {
            text: "loaded".into(),
            ..Default::default()
        },
        1,
    )
    .unwrap();
    let loaded = load(&fixture.0).unwrap();
    assert_eq!(loaded.drafts["good"].text, "loaded");
    let mut journal = Journal {
        blocked: loaded.blocked,
        ..Default::default()
    };
    let mut pending = HashMap::from([
        (
            "broken".into(),
            Patch {
                revision: 2,
                draft: Saved {
                    text: "must not replace future data".into(),
                    ..Default::default()
                },
            },
        ),
        (
            "good".into(),
            Patch {
                revision: 3,
                draft: Saved {
                    text: "updated".into(),
                    ..Default::default()
                },
            },
        ),
    ]);
    let replies = pending_writes(&fixture.0, &mut pending, &mut journal);
    assert!(
        replies.iter().any(
            |reply| matches!(reply, Reply::Failed { key, revision: 2, .. } if key == "broken")
        )
    );
    assert!(
        replies
            .iter()
            .any(|reply| matches!(reply, Reply::Written { key, revision: 3 } if key == "good"))
    );
    assert_eq!(pending.len(), 1);
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(load(&fixture.0).unwrap().drafts["good"].text, "updated");
}

#[test]
fn failed_writes_keep_only_the_latest_revision_until_io_recovers() {
    let fixture = Fixture::new();
    fs::write(&fixture.0, "temporarily unavailable directory").unwrap();
    let mut pending = HashMap::from([(
        "chat".into(),
        Patch {
            revision: 1,
            draft: Saved {
                text: "before".into(),
                ..Default::default()
            },
        },
    )]);
    let mut journal = Journal::default();
    let replies = pending_writes(&fixture.0, &mut pending, &mut journal);
    assert!(matches!(&replies[0], Reply::Failed { revision: 1, .. }));
    assert_eq!(pending["chat"].draft.text, "before");
    pending.insert(
        "chat".into(),
        Patch {
            revision: 2,
            draft: Saved {
                text: "latest 中文".into(),
                ..Default::default()
            },
        },
    );
    fs::remove_file(&fixture.0).unwrap();
    let replies = pending_writes(&fixture.0, &mut pending, &mut journal);
    assert!(matches!(&replies[0], Reply::Written { revision: 2, .. }));
    assert!(pending.is_empty());
    assert_eq!(load(&fixture.0).unwrap().drafts["chat"].text, "latest 中文");
}

#[test]
fn stale_write_receipts_cannot_clear_or_replace_a_later_error() {
    let mut app = Conversation::default();
    app.product.composer.drafts.latest.insert("chat".into(), 2);
    app.product
        .composer
        .drafts
        .failed
        .insert("chat".into(), (2, "latest failure".into()));
    app.draft_status();
    let previous = app.status.clone();
    app.draft_reply(Reply::Written {
        key: "chat".into(),
        revision: 1,
    });
    app.draft_reply(Reply::Failed {
        key: "chat".into(),
        revision: 1,
        error: "stale failure".into(),
    });
    assert_eq!(app.status, previous);
    app.draft_reply(Reply::Written {
        key: "chat".into(),
        revision: 2,
    });
    assert!(app.status.is_empty());
}

#[test]
fn stopping_the_worker_retries_a_retained_failed_snapshot_once() {
    let fixture = Fixture::new();
    fs::create_dir_all(&fixture.0).unwrap();
    let root = fixture.0.join("records");
    let worker = Worker::start(root.clone(), cpui::Waker::new(|| {}));
    assert!(matches!(
        worker.rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        Reply::Loaded(_)
    ));
    fs::write(&root, "temporary write failure").unwrap();
    worker
        .tx
        .send(Command::Write(vec![(
            "chat".into(),
            Patch {
                revision: 7,
                draft: Saved {
                    text: "retained for exit".into(),
                    ..Default::default()
                },
            },
        )]))
        .unwrap();
    loop {
        if let Reply::Failed { revision: 7, .. } =
            worker.rx.recv_timeout(Duration::from_secs(5)).unwrap()
        {
            break;
        }
    }
    fs::remove_file(&root).unwrap();
    drop(worker);
    assert_eq!(
        load(&root).unwrap().drafts["chat"].text,
        "retained for exit"
    );
}
