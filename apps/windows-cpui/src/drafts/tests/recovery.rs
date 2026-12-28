use super::*;

#[test]
fn a_child_agent_without_an_explicit_model_is_local_to_its_parent() {
    let directory = Fixture::new();
    let mut app = Conversation::default();
    let commands = recording_writer(&mut app);
    app.product.agent = "codex".into();
    app.new_child("codex:first", "C:/fixture".into());
    app.select_new_agent("claude".into());
    let key = app.draft_owner().to_owned();
    let draft = snapshot(&mut app, &commands, &key);
    save(&directory.0, &key, &draft, 1).unwrap();
    app.new_thread(None);
    assert_eq!(app.product.agent, "codex");
    let mut app = Conversation::default();
    app.product.agent = "codex".into();
    app.draft_reply(Reply::Loaded(load(&directory.0).unwrap()));
    app.new_child("codex:first", "C:/fixture".into());
    assert_eq!(app.product.agent, "claude");
    app.new_child("codex:second", "C:/fixture".into());
    assert_eq!(app.product.agent, "codex");
}

#[test]
fn ordinary_child_model_choices_survive_restart_without_changing_global_defaults() {
    let directory = Fixture::new();
    let mut app = Conversation::default();
    let commands = recording_writer(&mut app);
    app.product.agent = "codex".into();
    let options = |model: &str| {
        serde_json::json!({
            "options":[{"id":"model","name":"Model","category":"model","currentValue":model,
                "choices":[{"value":"a","name":"A"},{"value":"b","name":"B"},{"value":"c","name":"C"}]}],
            "commands":[]
        })
    };
    let parents = [("codex:first", "b"), ("codex:second", "c")];
    for (parent, model) in parents {
        app.new_child(parent, "C:/fixture".into());
        app.receive_reply(app.product.next, options("a"));
        app.change_option("model", model);
        app.receive_reply(app.product.next, options(model));
        let key = app.draft_owner().to_owned();
        assert_eq!(app.product.options[0].current_value, model);
        let draft = snapshot(&mut app, &commands, &key);
        save(&directory.0, &key, &draft, 1).unwrap();
    }
    assert!(app.product.prefs["agentOptions"]["codex"]["model"].is_null());
    let mut app = Conversation::default();
    app.draft_reply(Reply::Loaded(load(&directory.0).unwrap()));
    for (parent, model) in parents {
        app.new_child(parent, "C:/fixture".into());
        app.receive_reply(app.product.next, options("a"));
        assert_eq!(app.product.new_options.selected["model"], model);
        app.receive_reply(app.product.next, options(model));
        assert_eq!(app.product.options[0].current_value, model);
        assert!(!app.product.new_options.loading());
    }
}

#[test]
fn child_drafts_keep_their_parent_across_navigation_and_restart() {
    let mut app = Conversation::default();
    let commands = recording_writer(&mut app);
    let mut saved = HashMap::new();
    for parent in ["codex:first", "codex:second"] {
        app.new_child(parent, "C:/fixture".into());
        let owner = app.draft_owner().to_owned();
        assert!(app.drafts.get(&owner).is_none());
        app.drafts
            .insert(owner.clone(), format!("draft for {parent}"));
        app.product.composer.attachments.insert(
            owner.clone(),
            vec![ContentBlock::File {
                path: format!("{parent}.txt"),
                name: None,
            }],
        );
        let target = serde_json::from_value(serde_json::json!({
            "agentId":"codex", "optionId":"model", "model":parent, "label":parent, "version":"v"
        }))
        .unwrap();
        app.product
            .continuity
            .routes
            .insert(owner.clone(), crate::completions::Selection::new(target));
        let mut draft = snapshot(&mut app, &commands, &owner);
        let mut receipt = attempt("", parent);
        receipt.params["parentId"] = serde_json::json!(parent);
        draft.attempt = Some(receipt.into());
        saved.insert(owner, draft);
    }
    saved.insert(
        String::new(),
        Saved {
            text: "ordinary".into(),
            ..Default::default()
        },
    );
    let mut app = Conversation::default();
    app.draft_reply(loaded(saved));
    for parent in ["codex:second", "codex:first"] {
        app.new_child(parent, "C:/fixture".into());
        let key = app.draft_owner();
        assert_eq!(app.drafts[key], format!("draft for {parent}"));
        assert_eq!(app.product.continuity.routes[key].target.model, parent);
        assert_eq!(app.product.recovery[key].1["parentId"], parent);
        assert!(
            matches!(&app.product.composer.attachments.get(key).unwrap()[..],
            [ContentBlock::File { path, .. }] if *path == format!("{parent}.txt"))
        );
    }
    app.new_thread(None);
    assert_eq!(app.drafts[app.draft_owner()], "ordinary");
    assert!(
        !app.product
            .continuity
            .routes
            .contains_key(app.draft_owner())
    );
    assert!(!app.product.recovery.contains_key(app.draft_owner()));
}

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
    assert!(app.shutdown_drafts_saved());
    assert!(app.finish_draft_shutdown(), "a stopped writer cannot reply");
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
