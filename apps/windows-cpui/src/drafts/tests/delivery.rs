use super::*;

#[test]
fn destructive_rpc_waits_for_its_durable_intent_and_discards_late_acks() {
    let mut app = Conversation::default();
    let (backend, mut outbound) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    let commands = recording_writer(&mut app);
    app.rpc(
        "threads.editQueued",
        serde_json::json!({"threadId":"chat","queueId":"first"}),
        Pending::EditQueue {
            thread: "chat".into(),
            queue_id: "first".into(),
            content: vec![ContentBlock::Text {
                text: "kept".into(),
            }],
        },
    );
    let id = app.product.next;
    let (revision, saved) = loop {
        if let Command::Write(mut writes) = commands.try_recv().unwrap() {
            let (_, patch) = writes.pop().unwrap();
            break (patch.revision, patch.draft);
        }
    };
    assert_eq!(
        saved.queued_edits[0].content,
        vec![ContentBlock::Text {
            text: "kept".into()
        }]
    );
    assert!(app.product.composer.drafts.deferred.contains_key(&id));
    assert!(outbound.try_recv().is_err());
    app.draft_reply(Reply::Written {
        key: "chat".into(),
        revision: revision - 1,
    });
    assert!(app.product.composer.drafts.deferred.contains_key(&id));
    assert!(outbound.try_recv().is_err());
    app.reject_reply(id, "not_sent".into(), "cancelled before dispatch".into());
    app.draft_reply(Reply::Written {
        key: "chat".into(),
        revision,
    });
    assert!(!app.product.composer.drafts.deferred.contains_key(&id));
    assert!(!app.product.pending.contains_key(&id));
    assert!(outbound.try_recv().is_err());
}

#[test]
fn a_durable_send_keeps_its_receipt_and_file_hints_then_dispatches_once() {
    let mut app = Conversation::default();
    app.product.connected = true;
    let (backend, mut outbound) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    let commands = recording_writer(&mut app);
    let params = serde_json::json!({"threadId":"chat","clientMessageId":"stable-receipt","content":[{"type":"text","text":"review @spec.txt"},{"type":"file","path":"spec.txt","name":"spec.txt"}]});
    app.rpc(
        "threads.send",
        params.clone(),
        Pending::Sent {
            thread: "chat".into(),
            text: "review @spec.txt".into(),
            attachments: Vec::new(),
            reviews: Vec::new(),
            replies: Vec::new(),
            method: "threads.send",
            params: params.clone(),
            generation: 0,
        },
    );
    let id = app.product.next;
    let patch = loop {
        if let Command::Write(mut writes) = commands.try_recv().unwrap() {
            break writes.pop().unwrap().1;
        }
    };
    let saved = patch.draft.attempt.unwrap();
    assert_eq!(saved.params["clientMessageId"], "stable-receipt");
    assert_eq!(
        saved.params["content"],
        serde_json::json!([{"type":"file","path":"spec.txt","name":"spec.txt"}])
    );
    assert!(outbound.try_recv().is_err());
    app.draft_reply(Reply::Written {
        key: "chat".into(),
        revision: patch.revision,
    });
    assert!(
        matches!(outbound.try_recv(),Ok(crate::backend::Command::Rpc(request,"threads.send",value)) if request==id && value==params)
    );
    app.draft_reply(Reply::Written {
        key: "chat".into(),
        revision: patch.revision,
    });
    assert!(outbound.try_recv().is_err());
}

#[test]
fn disconnect_during_durable_write_never_dispatches_the_queued_edit() {
    let mut app = Conversation::default();
    let (backend, mut outbound) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    let _commands = recording_writer(&mut app);
    app.rpc(
        "threads.editQueued",
        serde_json::json!({"threadId":"chat","queueId":"first"}),
        Pending::EditQueue {
            thread: "chat".into(),
            queue_id: "first".into(),
            content: Vec::new(),
        },
    );
    let id = app.product.next;
    let revision = app.product.composer.drafts.latest["chat"];
    app.product.connected = false;
    app.draft_reply(Reply::Written {
        key: "chat".into(),
        revision,
    });
    assert!(!app.product.pending.contains_key(&id));
    assert!(!app.product.composer.drafts.deferred.contains_key(&id));
    assert!(app.status.contains("before this message was sent"));
    assert!(outbound.try_recv().is_err());
}

#[test]
fn a_definite_queue_rejection_clears_the_persisted_edit_marker() {
    for code in ["busy", "not_sent"] {
        let mut app = Conversation::default();
        app.product.connected = true;
        let commands = recording_writer(&mut app);
        app.rpc(
            "threads.editQueued",
            serde_json::json!({"threadId":"chat","queueId":"first"}),
            Pending::EditQueue {
                thread: "chat".into(),
                queue_id: "first".into(),
                content: vec![ContentBlock::Text {
                    text: "queued only".into(),
                }],
            },
        );
        let id = app.product.next;
        let revision = loop {
            if let Command::Write(mut writes) = commands.try_recv().unwrap() {
                let (_, patch) = writes.pop().unwrap();
                assert_eq!(patch.draft.queued_edits.len(), 1);
                break patch.revision;
            }
        };
        app.draft_reply(Reply::Written {
            key: "chat".into(),
            revision,
        });
        assert!(app.product.composer.drafts.dirty.is_empty());
        app.reject_reply(id, code.into(), "not removed".into());
        assert!(app.product.composer.drafts.dirty.contains("chat"));
        app.flush_drafts(true);
        loop {
            if let Command::Write(mut writes) = commands.try_recv().unwrap() {
                let (_, patch) = writes.pop().unwrap();
                assert!(patch.draft.queued_edits.is_empty());
                assert!(patch.draft.text.is_empty());
                break;
            }
        }
    }
}
