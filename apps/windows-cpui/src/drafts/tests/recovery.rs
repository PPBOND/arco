use super::*;

#[test]
fn initial_restore_replaces_rendered_defaults_and_keeps_actual_edits() {
    let mut app = Conversation::default();
    app.drafts.insert("untouched".into(), String::new());
    app.product
        .composer
        .replies
        .insert("untouched".into(), Vec::new());
    app.drafts.insert("edited".into(), "new edit".into());
    app.mark_draft("edited");
    app.draft_reply(loaded(HashMap::from([
        (
            "untouched".into(),
            Saved {
                text: "restored".into(),
                replies: vec![crate::replies::Reply {
                    id: "reply".into(),
                    quote: "quote".into(),
                    text: "answer".into(),
                }],
                ..Default::default()
            },
        ),
        (
            "edited".into(),
            Saved {
                text: "old saved".into(),
                ..Default::default()
            },
        ),
    ])));
    assert_eq!(app.drafts["untouched"], "restored");
    assert_eq!(app.product.composer.replies["untouched"][0].text, "answer");
    assert_eq!(app.drafts["edited"], "new edit");
}

#[test]
fn fatal_reader_failure_releases_loading_and_exposes_an_explicit_retry() {
    let mut app = Conversation::default();
    let (tx, _commands) = mpsc::channel();
    let (replies, rx) = mpsc::channel();
    drop(replies);
    app.product.composer.drafts.worker = Some(Worker {
        tx,
        rx,
        join: None,
        stopping: false,
    });
    assert!(app.drafts_loading());
    assert!(app.drafts_send_blocked("any"));
    app.poll_drafts(cpui::Waker::new(|| {}));
    assert!(!app.drafts_loading());
    assert!(app.drafts_send_blocked("any"));
    assert!(app.draft_error().is_some());
    assert!(app.product.composer.drafts.stopped);
    app.retry_drafts();
    assert!(app.product.composer.drafts.worker.is_none());
    assert!(app.drafts_send_blocked("any"));
}

#[test]
fn unverified_draft_restore_blocks_sending_but_preserves_new_edits() {
    let mut app = Conversation::default();
    app.product.connected = true;
    app.selected = "chat".into();
    app.product.thread = Some(
        serde_json::from_value(serde_json::json!({
            "id":"chat","nativeId":"chat","agentId":"codex","title":"chat",
            "source":"cli","status":"idle","updatedAt":0,"live":false,
            "resumable":true,"childCount":0,"archived":false
        }))
        .unwrap(),
    );
    app.drafts.insert("chat".into(), "new edit".into());
    app.product.composer.drafts.read_started = true;
    assert!(!app.composer_enabled());
    let request = app.product.next;
    app.send_draft();
    assert_eq!(app.product.next, request);
    assert_eq!(app.drafts["chat"], "new edit");
    app.product.composer.drafts.loaded = true;
    assert!(app.composer_enabled());
    app.product
        .composer
        .drafts
        .protected
        .insert(filename("chat"), "broken".into());
    assert!(!app.composer_enabled());
    app.send_draft();
    assert_eq!(app.product.next, request);
    assert_eq!(app.drafts["chat"], "new edit");
}
