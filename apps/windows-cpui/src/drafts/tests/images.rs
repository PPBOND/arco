use super::*;

#[test]
fn picture_sends_share_the_durable_body_until_ack_or_failure() {
    use crate::backend::{Backend, Command as Rpc};
    use serde_json::json;
    let mut seed = 1234u32;
    for i in 0..36 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let mut app = crate::render_tests::conversation_fixture();
        app.product.connected = true;
        app.product.agents.push(serde_json::from_value(json!({"id":"codex","name":"codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}})).unwrap());
        let (backend, mut commands) = Backend::recording();
        app.backend = Some(backend);
        let writes = recording_writer(&mut app);
        let key = app.selected.clone();
        let mut original = vec![png("AA==")];
        for j in 0..seed % 6 {
            original.push(if (seed >> j) & 1 == 1 {
                png("AA==")
            } else {
                ContentBlock::File {
                    path: format!("a{j}"),
                    name: Some("file".into()),
                }
            });
        }
        let mut expected = vec![ContentBlock::Text {
            text: "hello".into(),
        }];
        expected.extend(original.iter().cloned());
        app.drafts.insert(key.clone(), "hello".into());
        app.product
            .composer
            .attachments
            .insert(key.clone(), original.clone());
        app.send_draft();
        let id = app.product.next;
        let revision = app.product.composer.drafts.latest[&key];
        let patch = written_patch(&writes, revision);
        assert!(patch.attempt.is_some());
        assert!(commands.try_recv().is_err());
        let Pending::Sent { params, .. } = &app.product.pending[&id] else {
            panic!()
        };
        let payload = params.clone();
        let echo = &app.product.composer.outgoing[&key];
        assert!(Arc::ptr_eq(&payload, &echo.params));
        assert_eq!(payload["content"], json!(expected));
        assert!(echo.carried_by(&expected, false));
        expected[1] = png("AB==");
        assert!(!echo.carried_by(&expected, false));
        let extra = png("AQ==");
        let current = app.product.composer.attachments.get_mut(&key).unwrap();
        if seed & 4 == 0 {
            current.reverse();
        }
        current.push(extra.clone());
        let before = current.clone();
        if i % 4 == 0 {
            app.settle_deferred_sends();
        }
        for _ in 0..2 {
            app.draft_reply(Reply::Written {
                key: key.clone(),
                revision,
            });
        }
        if i % 4 != 0 {
            let Rpc::Submission(request, "threads.send", body) = commands.try_recv().unwrap()
            else {
                panic!()
            };
            assert_eq!(id, request);
            assert!(Arc::ptr_eq(&body, &payload));
            if i % 4 == 1 {
                app.reject_reply(id, "not_sent".into(), "failure".into());
            } else {
                app.receive_reply(id, json!({}));
            }
        }
        assert!(commands.try_recv().is_err());
        if i % 4 <= 1 {
            assert_eq!(app.drafts[&key], "hello");
            assert_eq!(app.product.composer.attachments[&key], before);
        } else {
            assert_eq!(app.product.composer.attachments[&key], [extra]);
        }
    }
}

#[test]
fn text_edits_share_the_draft_image_instead_of_copying_it() {
    let mut app = Conversation::default();
    let commands = recording_writer(&mut app);
    app.product
        .composer
        .attachments
        .insert("chat".into(), vec![png("AA=="), png("AQ==")]);
    app.drafts.insert("chat".into(), "a".into());
    let first = snapshot(&mut app, &commands, "chat");
    assert!(first.attachments.iter().all(|block| matches!(
        block,
        ContentBlock::Image {
            data: None,
            uri: None,
            ..
        }
    )));
    assert_eq!(first.images.len(), 2);
    app.drafts.insert("chat".into(), "ab".into());
    let second = snapshot(&mut app, &commands, "chat");
    assert!(Arc::ptr_eq(&first.images[0], &second.images[0]));
    assert!(Arc::ptr_eq(&first.images[1], &second.images[1]));
    app.product
        .composer
        .attachments
        .insert("chat".into(), vec![png("AQ=="), png("Ag==")]);
    let third = snapshot(&mut app, &commands, "chat");
    assert!(Arc::ptr_eq(&first.images[1], &third.images[0]));
    assert_eq!(third.images[1].data, "Ag==");
    app.product.composer.attachments.remove("chat");
    let empty = snapshot(&mut app, &commands, "chat");
    assert!(empty.images.is_empty() && empty.attachments.is_empty());
    assert!(!app.product.composer.drafts.images.contains_key("chat"));
}

#[test]
fn receipt_and_queued_edit_images_survive_text_updates_and_restore_without_inline_bytes() {
    let fixture = Fixture::new();
    let mut app = Conversation::default();
    let commands = recording_writer(&mut app);
    let mut params = attempt("chat", "client1").params;
    let image = "AA==".repeat(65_536);
    params["content"] = serde_json::json!([png(&image)]);
    app.product
        .recovery
        .insert("chat".into(), ("threads.send", params));
    app.product.pending.insert(
        19,
        Pending::EditQueue {
            thread: "chat".into(),
            queue_id: "q".into(),
            content: vec![png(&image)],
        },
    );
    let first = snapshot(&mut app, &commands, "chat");
    save(&fixture.0, "chat", &first, 1).unwrap();
    app.drafts.insert("chat".into(), "text only".into());
    let second = snapshot(&mut app, &commands, "chat");
    assert_eq!(second.transaction_images.len(), 2);
    for (a, b) in first
        .transaction_images
        .iter()
        .zip(&second.transaction_images)
    {
        assert!(Arc::ptr_eq(a, b));
    }
    save(&fixture.0, "chat", &second, 2).unwrap();
    assert!(fixture.0.join(filename("chat")).metadata().unwrap().len() < 4096);
    assert_eq!(
        std::fs::read_dir(fixture.0.join(IMAGE_DIR))
            .unwrap()
            .count(),
        1
    );
    let restored = record(&fixture.0, &filename("chat")).unwrap().draft;
    assert_eq!(restored.queued_edits[0].content[0], png(&image));
    assert_eq!(
        restored.attempt.unwrap().params["content"][0]["data"],
        image
    );
}

#[test]
fn draft_images_are_written_once_restored_and_released_with_their_last_draft() {
    let fixture = Fixture::new();
    let blob = Blob::new("AA==".into());
    let draft = |text: &str, images: Vec<Arc<Blob>>| Saved {
        text: text.into(),
        attachments: images
            .iter()
            .map(|_| ContentBlock::Image {
                mime_type: "image/png".into(),
                data: None,
                uri: None,
            })
            .collect(),
        images,
        ..Default::default()
    };
    let mut journal = Journal::default();
    let mut write = |revision, saved| {
        let mut pending = HashMap::from([(
            "chat".to_string(),
            Patch {
                revision,
                draft: saved,
            },
        )]);
        let replies = pending_writes(&fixture.0, &mut pending, &mut journal);
        assert!(matches!(&replies[..], [Reply::Written { .. }]));
    };
    write(1, draft("one", vec![blob.clone()]));
    let path = fixture
        .0
        .join(IMAGE_DIR)
        .join(format!("{}.b64", blob.hash()));
    let record = fs::read_to_string(fixture.0.join(filename("chat"))).unwrap();
    assert!(record.contains(blob.hash()) && !record.contains("AA=="));
    let written = fs::metadata(&path).unwrap().modified().unwrap();
    write(2, draft("two", vec![blob.clone()]));
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), written);
    let restored = load(&fixture.0).unwrap().drafts.remove("chat").unwrap();
    assert_eq!(restored.text, "two");
    assert!(matches!(
        &restored.attachments[..],
        [ContentBlock::Image { data: Some(data), uri: None, .. }] if data == "AA=="
    ));
    assert_eq!(restored.images[0].hash(), blob.hash());
    fs::write(&path, "AQ==").unwrap();
    assert!(
        load(&fixture.0)
            .unwrap()
            .blocked
            .contains_key(&filename("chat"))
    );
    fs::write(&path, "AA==").unwrap();
    write(3, draft("three", Vec::new()));
    assert!(!path.exists());
    assert_eq!(load(&fixture.0).unwrap().drafts["chat"].text, "three");
}

#[test]
fn version_one_records_with_inline_images_still_restore() {
    let fixture = Fixture::new();
    fs::create_dir_all(&fixture.0).unwrap();
    fs::write(
            fixture.0.join(filename("chat")),
            serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "key": "chat",
                "draft": {"text": "old", "attachments": [{"type":"image","mimeType":"image/png","data":"AA==","uri":null}]}
            }))
            .unwrap(),
        )
        .unwrap();
    let restored = load(&fixture.0).unwrap().drafts.remove("chat").unwrap();
    assert!(matches!(
        &restored.attachments[..],
        [ContentBlock::Image { data: Some(data), .. }] if data == "AA=="
    ));
    assert_eq!(restored.images[0].data, "AA==");
    let original = restored.images[0].clone();
    let mut app = Conversation::default();
    app.draft_reply(loaded(HashMap::from([("chat".into(), restored)])));
    let commands = recording_writer(&mut app);
    let saved = snapshot(&mut app, &commands, "chat");
    assert!(Arc::ptr_eq(&saved.images[0], &original));
}

#[test]
fn image_receipt_shares_the_draft_and_is_hashed_only_by_the_writer() {
    let fixture = Fixture::new();
    let mut app = Conversation::default();
    let commands = recording_writer(&mut app);
    let raw = "ABCD".repeat(512 * 1024);
    let mut params = attempt("chat", "same").params;
    params["content"] = serde_json::json!([{"type":"text","text":"typed"},png(&raw)]);
    app.product
        .composer
        .attachments
        .insert("chat".into(), vec![png(&raw)]);
    app.product
        .recovery
        .insert("chat".into(), ("threads.send", params));
    let saved = snapshot(&mut app, &commands, "chat");
    assert!(Arc::ptr_eq(&saved.transaction_images[0], &saved.images[0]));
    assert!(saved.images[0].hash.get().is_none());
    assert!(
        saved.attempt.as_ref().unwrap().params["content"][0]
            .get("data")
            .is_none()
    );
    save(&fixture.0, "chat", &saved, 1).unwrap();
    let restored = load(&fixture.0).unwrap().drafts.remove("chat").unwrap();
    assert_eq!(restored.attempt.unwrap().params["content"][0]["data"], raw);
    // A later draft can differ from the unconfirmed receipt at the same index.
    app.product
        .composer
        .attachments
        .insert("chat".into(), vec![png("AAAA")]);
    let newer = snapshot(&mut app, &commands, "chat");
    save(&fixture.0, "chat", &newer, 2).unwrap();
    let restored = load(&fixture.0).unwrap().drafts.remove("chat").unwrap();
    assert_eq!(restored.attachments, [png("AAAA")]);
    assert_eq!(restored.attempt.unwrap().params["content"][0]["data"], raw);
}
