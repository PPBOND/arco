use super::*;

#[test]
fn queued_edit_markers_are_optional_and_keep_an_otherwise_empty_record() {
    let old: Saved = serde_json::from_value(serde_json::json!({"text":"old"})).unwrap();
    assert!(old.queued_edits.is_empty());
    assert!(
        serde_json::to_value(&old)
            .unwrap()
            .get("queuedEdits")
            .is_none()
    );
    let fixture = Fixture::new();
    let content = vec![ContentBlock::Text {
        text: "taken from queue".into(),
    }];
    save(
        &fixture.0,
        "owner",
        &Saved {
            queued_edits: vec![QueuedEdit {
                id: "queue".into(),
                content: content.clone(),
            }],
            ..Default::default()
        },
        1,
    )
    .unwrap();
    assert_eq!(
        load(&fixture.0).unwrap().drafts["owner"].queued_edits[0].content,
        content
    );
}

#[test]
fn queued_edit_snapshots_restore_to_their_owner_without_resending_and_then_clear() {
    let mut app = Conversation::default();
    app.selected = "other".into();
    app.drafts.insert("owner".into(), "existing".into());
    app.drafts.insert("other".into(), "untouched".into());
    for (request, thread, id, text) in [
        (5, "owner", "second", "queued second"),
        (4, "other", "foreign", "foreign queued"),
        (3, "owner", "first", "queued first"),
    ] {
        let mut content = vec![ContentBlock::Text { text: text.into() }];
        if id == "second" {
            content.push(ContentBlock::Image {
                mime_type: "image/png".into(),
                data: Some("AA==".into()),
                uri: None,
            });
        }
        app.product.pending.insert(
            request,
            Pending::EditQueue {
                thread: thread.into(),
                queue_id: id.into(),
                content,
            },
        );
    }
    verify_queued_edit(app)
}

fn verify_queued_edit(mut app: Conversation) {
    let commands = recording_writer(&mut app);
    let saved = snapshot(&mut app, &commands, "owner");
    assert_eq!(
        saved
            .queued_edits
            .iter()
            .map(|edit| edit.id.as_str())
            .collect::<Vec<_>>(),
        ["first", "second"]
    );
    let fixture = Fixture::new();
    save(&fixture.0, "owner", &saved, 1).unwrap();
    let saved = record(&fixture.0, &filename("owner")).unwrap().draft;
    let mut restored = Conversation::default();
    restored.selected = "other".into();
    restored.drafts.insert("other".into(), "untouched".into());
    let (backend, mut requests) = crate::backend::Backend::recording();
    restored.backend = Some(backend);
    restored.draft_reply(loaded(HashMap::from([("owner".into(), saved)])));
    assert_eq!(
        restored.drafts["owner"],
        "existing\nqueued first\nqueued second"
    );
    assert_eq!(restored.drafts["other"], "untouched");
    assert!(
        matches!(&restored.product.composer.attachments["owner"][0], ContentBlock::Image { data: Some(data), .. } if data == "AA==")
    );
    assert_eq!(
        restored.status,
        crate::assets::t("composer.editQueuedUnknown")
    );
    assert!(restored.product.pending.is_empty() && restored.product.pending_sends.is_empty());
    assert!(requests.try_recv().is_err());
    let restored_commands = recording_writer(&mut restored);
    let next = snapshot(&mut restored, &restored_commands, "owner");
    assert!(next.queued_edits.is_empty());
    assert_eq!(next.text, "existing\nqueued first\nqueued second");
    app.receive_reply(3, serde_json::json!({}));
    app.reject_reply(
        5,
        "delivery_unknown".into(),
        "fixture connection lost".into(),
    );
    let settled = snapshot(&mut app, &commands, "owner");
    assert!(settled.queued_edits.is_empty());
    assert_eq!(settled.text, "existing\nqueued first\nqueued second");
}

#[test]
fn a_queued_edit_is_retained_even_if_a_newer_draft_was_edited_during_loading() {
    let mut app = Conversation::default();
    app.drafts.insert("owner".into(), "new edit".into());
    app.mark_draft("owner");
    app.draft_reply(loaded(HashMap::from([(
        "owner".into(),
        Saved {
            text: "old saved draft".into(),
            queued_edits: vec![QueuedEdit {
                id: "queue".into(),
                content: vec![ContentBlock::Text {
                    text: "uncertain edit".into(),
                }],
            }],
            ..Default::default()
        },
    )])));
    assert_eq!(app.drafts["owner"], "new edit\nuncertain edit");
    assert_eq!(app.status, crate::assets::t("composer.editQueuedUnknown"));
}
