use super::*;

#[test]
fn a_pending_send_keeps_the_original_on_disk_and_new_input_on_failure() {
    let mut app = Conversation::default();
    app.product.connected = true;
    let (backend, _outbound) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    let commands = recording_writer(&mut app);
    app.selected = "chat".into();
    app.drafts.insert("chat".into(), "first".into());
    app.send_draft();
    let id = app.product.next;
    assert!(app.drafts.get("chat").is_none_or(String::is_empty));
    let saved = written_patch(&commands, app.product.composer.drafts.latest["chat"]);
    assert_eq!(saved.text, "first");
    assert_eq!(saved.attempt.unwrap().text, "first");
    app.drafts.insert("chat".into(), "next".into());
    app.reject_reply(id, "not_sent".into(), "offline".into());
    assert_eq!(app.drafts["chat"], "first\n\nnext");
}

#[test]
fn draft_writes_share_one_attempt_until_its_receipt_settles() {
    let mut app = Conversation::default();
    let writes = recording_writer(&mut app);
    app.product.pending.insert(1, exit_send());
    let first = snapshot(&mut app, &writes, "owner").attempt.unwrap();
    app.drafts.insert("owner".into(), "new input".into());
    let second = snapshot(&mut app, &writes, "owner");
    assert_eq!(second.text, "new input");
    assert!(Arc::ptr_eq(&first, second.attempt.as_ref().unwrap()));
    app.reject_reply(1, "delivery_unknown".into(), "offline".into());
    let recovery = snapshot(&mut app, &writes, "owner").attempt.unwrap();
    assert!(Arc::ptr_eq(&first, &recovery));
    app.product.recovery.remove("owner");
    assert!(snapshot(&mut app, &writes, "owner").attempt.is_none());
    assert!(!app.product.composer.drafts.attempts.contains_key("owner"));
}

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
            cleared_text: false,
            attachments: 0,
            reviews: Vec::new(),
            replies: Vec::new(),
            method: "threads.send",
            params: params.clone().into(),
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

/// A send still waiting for its draft write was never handed to the backend. A disconnect ends
/// it as not sent with its draft kept, and the write finishing after a reconnect sends nothing.
#[test]
fn a_disconnect_ends_a_send_still_waiting_for_its_draft_write() {
    let mut app = Conversation::default();
    app.product.connected = true;
    let (backend, mut outbound) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    let commands = recording_writer(&mut app);
    let params = serde_json::json!({"threadId":"chat","clientMessageId":"held-receipt","content":[{"type":"text","text":"held"}]});
    app.drafts.insert("chat".into(), "held".into());
    app.product.pending_sends.insert("chat".into());
    app.rpc(
        "threads.send",
        params.clone(),
        Pending::Sent {
            thread: "chat".into(),
            text: "held".into(),
            cleared_text: false,
            attachments: 0,
            reviews: Vec::new(),
            replies: Vec::new(),
            method: "threads.send",
            params: params.into(),
            generation: app.generation,
        },
    );
    let id = app.product.next;
    let revision = loop {
        if let Command::Write(mut writes) = commands.try_recv().unwrap() {
            break writes.pop().unwrap().1.revision;
        }
    };
    assert!(app.product.composer.drafts.deferred.contains_key(&id));
    app.update_model(crate::backend::Update::Disconnected("offline".into()));
    assert!(!app.product.composer.drafts.deferred.contains_key(&id));
    assert!(!app.product.pending.contains_key(&id));
    assert!(!app.product.pending_sends.contains("chat"));
    assert!(!app.product.recovery.contains_key("chat"));
    assert_eq!(app.drafts["chat"], "held");
    app.product.connected = true;
    app.draft_reply(Reply::Written {
        key: "chat".into(),
        revision,
    });
    assert!(outbound.try_recv().is_err());
}

fn held_send(app: &mut Conversation, params: serde_json::Value) -> (u64, u64) {
    app.product.pending_sends.insert("chat".into());
    app.rpc(
        "threads.send",
        params.clone(),
        Pending::Sent {
            thread: "chat".into(),
            text: "held".into(),
            cleared_text: false,
            attachments: 0,
            reviews: Vec::new(),
            replies: Vec::new(),
            method: "threads.send",
            params: params.into(),
            generation: app.generation,
        },
    );
    (app.product.next, app.product.composer.drafts.latest["chat"])
}

/// A receipt query held for its draft write leaves the original send as uncertain as before
/// when the connection drops, so its recovery and receipt text stay for the next check.
#[test]
fn a_disconnect_keeps_recovery_for_a_receipt_query_that_was_not_sent() {
    let mut app = Conversation::default();
    app.product.connected = true;
    let (backend, mut outbound) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    let _commands = recording_writer(&mut app);
    app.drafts.insert("chat".into(), "held".into());
    app.product
        .composer
        .review_receipts
        .insert("original".into(), ("held".into(), Vec::new(), Vec::new()));
    let params = serde_json::json!({"threadId":"chat","clientMessageId":"original","recoverOnly":true,"content":[]});
    let (id, _) = held_send(&mut app, params);
    assert!(app.product.composer.drafts.deferred.contains_key(&id));
    app.update_model(crate::backend::Update::Disconnected("offline".into()));
    assert!(!app.product.composer.drafts.deferred.contains_key(&id));
    assert_eq!(app.product.recovery["chat"].0, "threads.send");
    assert!(
        app.product
            .composer
            .review_receipts
            .contains_key("original")
    );
    assert!(outbound.try_recv().is_err());
}

/// The SSH transport ends with `Stopped`, not `Disconnected`. A send still held for its draft
/// write there is not sent either, rather than left uncertain.
#[test]
fn a_stopped_backend_ends_a_send_still_waiting_for_its_draft_write_as_not_sent() {
    let mut app = Conversation::default();
    app.product.connected = true;
    let (backend, mut outbound) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    let _commands = recording_writer(&mut app);
    app.drafts.insert("chat".into(), "held".into());
    let params = serde_json::json!({"threadId":"chat","clientMessageId":"held-receipt","content":[{"type":"text","text":"held"}]});
    let (id, revision) = held_send(&mut app, params);
    app.update_model(crate::backend::Update::Stopped("ssh closed".into()));
    assert!(!app.product.composer.drafts.deferred.contains_key(&id));
    assert!(!app.product.pending.contains_key(&id));
    assert!(!app.product.recovery.contains_key("chat"));
    assert_eq!(app.drafts["chat"], "held");
    app.product.connected = true;
    app.draft_reply(Reply::Written {
        key: "chat".into(),
        revision,
    });
    assert!(outbound.try_recv().is_err());
}
