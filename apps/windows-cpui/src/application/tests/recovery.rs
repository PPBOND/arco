use super::*;

#[test]
fn rejected_send_keeps_its_reason_and_draft_until_manual_retry() {
    let mut app = Conversation::default();
    app.selected = "chat".into();
    app.product.connected = true;
    app.drafts.insert("chat".into(), "retry me".into());
    app.send_draft();
    let id = app.product.next;
    app.reject_reply(id, "rejected".into(), "offline fixture".into());
    assert_eq!(app.drafts["chat"], "retry me");
    assert_eq!(
        app.product.composer.send_failure.as_ref().unwrap(),
        &(app.generation, "chat".into(), "offline fixture".into())
    );
    app.send_draft();
    assert!(app.product.composer.send_failure.is_none());
    assert!(app.product.pending_sends.contains("chat"));
    app.reject_reply(
        app.product.next,
        "delivery_unknown".into(),
        "uncertain".into(),
    );
    assert!(app.product.composer.send_failure.is_none());
    assert!(app.product.recovery.contains_key("chat"));
}

#[test]
fn an_unconfirmed_model_reply_cannot_send_a_different_model_implicitly() {
    let mut app = Conversation::default();
    app.product.ready = true;
    app.product.connected = true;
    app.product.agent = "agent".into();
    app.product.agents = vec![agent("agent")];
    app.product.prefs = json!({"agentOptions":{"agent":{"model":"b"}}});
    app.product.options=serde_json::from_value(json!([{"id":"model","name":"Model","category":"model","currentValue":"a","choices":[{"value":"a","name":"A","danger":false},{"value":"b","name":"B","danger":false}]}])).unwrap();
    app.product.new_options.begin("agent", "", None, false);
    app.product.new_options.accept(
        &app.product.prefs,
        "agent",
        "",
        &mut app.product.options,
        false,
    );
    app.fetch("agents.options", json!({}), "options");
    let id = app.product.next;
    app.receive_reply(id, json!({"options":[],"commands":[],"needsSession":true}));
    app.drafts.insert(String::new(), "verbatim text".into());
    app.send_draft();
    assert!(app.product.pending.is_empty());
    assert!(app.product.new_options.unavailable());
    app.product.new_options.use_default();
    app.send_draft();
    assert!(
        matches!(&app.product.pending[&app.product.next],Pending::Sent{params,..} if params["options"]==json!({})&&params["content"]==json!([{"type":"text","text":"verbatim text"}]))
    );
}

#[test]
fn recovered_handoff_is_never_part_of_the_plain_draft() {
    let mut app = Conversation::default();
    let context = format!(
        "{}[\"provider\",\"assistant\",\"previous\"]\n\n",
        arco_proto::conversation::HANDOFF_HEADER
    );
    app.restore_held_body(
        "thread",
        vec![ContentBlock::Text {
            text: " exact ".into(),
        }],
        Some(context.clone()),
    );
    assert_eq!(app.drafts["thread"], " exact ");
    assert_eq!(app.product.continuity.recovered_context["thread"], context);
}

#[test]
fn held_draft_retains_interleaved_blocks_and_exact_whitespace() {
    let mut app = Conversation::default();
    app.selected = "thread".into();
    app.product.connected = true;
    let body = vec![
        ContentBlock::Text {
            text: "  first\r\n".into(),
        },
        ContentBlock::File {
            path: "x".into(),
            name: None,
        },
        ContentBlock::Text {
            text: "second  ".into(),
        },
    ];
    app.restore_held_body("thread", body.clone(), None);
    app.send_draft();
    let Pending::Sent { params, .. } = &app.product.pending[&app.product.next] else {
        panic!("missing send")
    };
    assert_eq!(params["content"], json!(body));
}

#[test]
fn stale_recovered_and_rejected_sends_do_not_move_the_reader() {
    for case in ["other", "reopened", "recovery", "rejected"] {
        let mut app = Conversation::default();
        app.selected = "a".into();
        app.bookmarks
            .insert("a".into(), crate::reading::Place::item(17, 0, -5.));
        let mut request = pending(if case == "other" { "b" } else { "a" });
        if case == "reopened" {
            app.generation += 1;
        }
        if case == "recovery"
            && let Pending::Sent { params, .. } = &mut request
        {
            std::sync::Arc::make_mut(params)["recoverOnly"] = json!(true);
        }
        app.product.pending.insert(7, request);
        if case == "rejected" {
            app.reject_reply(7, "rejected".into(), "offline".into());
        } else {
            app.receive_reply(7, json!({}));
        }
        assert_eq!(app.follow_sent, None, "{case}");
        assert_eq!(app.bookmarks["a"].ordinal(), Some(17));
    }
}

#[test]
fn a_background_acknowledgement_keeps_the_current_send_locked() {
    let mut app = Conversation::default();
    app.product.connected = true;
    app.selected = "b".into();
    for (id, thread) in [(1, "a"), (2, "b")] {
        app.product.pending.insert(id, pending(thread));
        app.product.pending_sends.insert(thread.into());
        app.drafts.insert(thread.into(), format!("draft {thread}"));
    }
    app.receive_reply(1, json!({}));
    assert!(app.product.pending_sends.contains("b"));
    assert_eq!(app.drafts.get("b").unwrap(), "draft b");
    let count = app.product.pending.len();
    app.send_draft();
    assert_eq!(app.product.pending.len(), count);
}

#[test]
fn takeover_receipts_preserve_ambiguous_and_rejected_drafts() {
    for phase in [
        "unknown",
        "dispatching",
        "held",
        "queued",
        "cancelled",
        "rejected",
        "superseded",
        "possible",
        "confirmed",
        "settled",
        "missing",
        "wrong",
    ] {
        let mut app = Conversation::default();
        let mut request = pending("chat");
        if let Pending::Sent { method, .. } = &mut request {
            *method = "conversations.submit";
        }
        app.product.pending.insert(7, request);
        app.product.pending_sends.insert("chat".into());
        app.drafts.insert("chat".into(), "draft chat".into());
        let receipt = if phase == "wrong" {
            "other"
        } else {
            "receipt-chat"
        };
        let mut value = json!({"thread":{"id":"claude:t","agentId":"claude","nativeId":"t","title":"Test","updatedAt":1,"source":"cli","status":"idle","live":true,"resumable":true,"childCount":0,"archived":false},
                "op":{"operationId":receipt,"conversationId":"chat","revision":1,"phase":if phase=="wrong"{"confirmed"}else{phase},"reasons":[]}});
        if phase == "missing" {
            value.as_object_mut().unwrap().remove("op");
        }
        app.receive_reply(7, value);
        let accepted = matches!(phase, "possible" | "confirmed" | "settled");
        assert_eq!(app.drafts.contains_key("chat"), !accepted, "{phase}");
        assert_eq!(
            app.product.recovery.contains_key("chat"),
            !accepted && !matches!(phase, "cancelled" | "rejected"),
            "{phase}"
        );
    }
}

#[test]
fn invalid_send_results_retain_the_draft_and_original_delivery_receipt() {
    for (method, value) in [
        ("threads.send", Value::Null),
        ("threads.send", json!([])),
        ("threads.start", json!({})),
    ] {
        let mut app = Conversation::default();
        let mut request = pending("chat");
        if let Pending::Sent {
            method: current, ..
        } = &mut request
        {
            *current = method;
        }
        app.product.pending.insert(7, request);
        app.product.pending_sends.insert("chat".into());
        app.drafts.insert("chat".into(), "draft chat".into());
        app.receive_reply(7, value);
        assert_eq!(app.drafts["chat"], "draft chat");
        assert_eq!(
            app.product.recovery["chat"].1["clientMessageId"],
            "receipt-chat"
        );
        assert!(!app.product.pending_sends.contains("chat"));
    }
}

#[test]
fn attachment_fallback_is_visible_and_stays_with_the_picker_owner() {
    for result in [
        Value::Null,
        json!({"path":"spec.txt","resolvedPath":"C:/spec.txt","sizeBytes":1,"content":{"kind":"text","text":"x","truncated":false}}),
        json!({"path":"spec.txt","resolvedPath":"C:/spec.txt","sizeBytes":1,"content":{"kind":"image","mimeType":"image/png","base64":"opaque"}}),
    ] {
        let mut app = Conversation::default();
        app.selected = "elsewhere".into();
        app.drafts.insert("chat".into(), "review this".into());
        app.product.pending.insert(
            1,
            Pending::Attachment {
                thread: "chat".into(),
                path: "spec.txt".into(),
                inline_images: false,
            },
        );
        app.receive_reply(1, result);
        assert_eq!(app.drafts["chat"], "review this @spec.txt ");
        assert!(app.product.composer.mentioned["chat"].contains("spec.txt"));
        assert!(!app.drafts.contains_key("elsewhere"));
        assert!(
            app.product
                .composer
                .attachments
                .get("chat")
                .is_none_or(Vec::is_empty)
        );
    }
}

#[test]
fn a_core_failure_retains_each_unconfirmed_receipt_without_resending() {
    let mut app = Conversation::default();
    app.selected = "a".into();
    app.drafts.insert("a".into(), "draft a".into());
    for (id, thread) in [(1, "a"), (2, "b")] {
        app.product.pending.insert(id, pending(thread));
        app.product.pending_sends.insert(thread.into());
    }
    app.update_model(crate::backend::Update::Stopped("disconnected".into()));
    assert_eq!(app.product.recovery.len(), 2);
    assert!(app.product.pending_sends.is_empty());
    app.product.connected = true;
    app.send_draft();
    assert!(app.product.pending.is_empty());
    assert_eq!(app.drafts["a"], "draft a");
    assert_eq!(app.product.recovery["a"].1["clientMessageId"], "receipt-a");
}

#[test]
fn changing_bypass_scope_reloads_the_draft_without_stale_danger_flags() {
    let mut app = Conversation::default();
    app.product.ready = true;
    app.product.agent = "agent".into();
    app.product.cwd = "C:/work".into();
    app.product.agents = vec![agent("agent")];
    app.product.prefs =
        json!({"bypassMemoryScope":"global","agentOptions":{"agent":{"danger":{"mode":"bypass"}}}});
    let base:Vec<ConfigOption>=serde_json::from_value(json!([{"id":"mode","name":"Permissions","category":"mode","currentValue":"safe","choices":[{"value":"safe","name":"Safe","danger":false},{"value":"bypass","name":"Bypass","danger":true}]}])).unwrap();
    app.product.options = base.clone();
    app.product
        .new_options
        .begin("agent", "C:/work", None, true);
    app.product.new_options.accept(
        &app.product.prefs,
        "agent",
        "C:/work",
        &mut app.product.options,
        false,
    );
    assert_eq!(app.product.new_options.selected["mode"], "bypass");
    app.pref("bypassMemoryScope", json!("project"));
    assert!(app.product.new_options.selected.is_empty());
    assert!(app.product.new_options.loading());
    app.receive_reply(
        app.product.next,
        json!({"options":base,"commands":[],"needsSession":false}),
    );
    assert!(
        app.product
            .new_options
            .submitted(&app.product.options)
            .is_empty()
    );
}

#[test]
fn a_new_conversation_shows_whether_children_are_allowed_now() {
    let mut app = Conversation::default();
    app.product.ready = true;
    app.product.agent = "agent".into();
    app.product.cwd = "C:/work".into();
    app.product.agents = vec![agent("agent")];
    let options = |value: &str| {
        let choices = json!([{"value":"disabled","name":"Off","danger":false},
            {"value":"enabled","name":"On","danger":false}]);
        json!({"options":[{"id":"arcoChildSessions","name":"Children","category":"other",
            "currentValue":value,"choices":choices}],"commands":[],"needsSession":false})
    };
    let shown = |app: &Conversation| app.product.options[0].current_value.clone();
    app.fetch("settings.get", json!({}), "settings");
    app.receive_reply(app.product.next, json!({"childSessions": true}));
    app.receive_reply(app.product.next, options("enabled"));
    assert_eq!(shown(&app), "enabled");

    // Nothing is asked again until the core has taken the change.
    app.setting("childSessions", json!(false));
    let written = app.product.next;
    app.restore_new_target();
    assert_eq!(app.product.next, written);
    app.receive_reply(written, json!({}));
    let read =
        app.product.pending.iter().find_map(|(id, pending)| {
            matches!(pending, Pending::Data("settings", ..)).then_some(*id)
        });
    app.receive_reply(read.unwrap(), json!({"childSessions": false}));
    assert!(app.product.options.is_empty() && app.product.new_options.loading());
    app.receive_reply(app.product.next, options("disabled"));
    assert_eq!(shown(&app), "disabled");

    // What is loaded stays when another setting changes.
    app.fetch("settings.get", json!({}), "settings");
    let settings = json!({"childSessions": false, "closeToTray": true});
    app.receive_reply(app.product.next, settings);
    assert_eq!(shown(&app), "disabled");
    assert!(!app.product.new_options.loading());
}

/// Every client hears of every change, so this window hears of its own ones too.
#[test]
fn changed_settings_are_read_once_no_change_of_this_window_is_on_its_way() {
    let changed = |app: &mut Conversation| {
        let event = arco_proto::rpc::ServerEvent::SettingsChanged {};
        app.update_model(crate::backend::Update::event(event));
    };
    let reads = |app: &Conversation| -> Vec<u64> {
        let pending = app.product.pending.iter();
        let mut reads: Vec<_> = pending
            .filter(|(_, pending)| matches!(pending, Pending::Data("settings", ..)))
            .map(|(id, _)| *id)
            .collect();
        reads.sort_unstable();
        reads
    };
    let mut app = Conversation::default();
    changed(&mut app);
    assert!(reads(&app).is_empty(), "nobody answers now");
    app.product.connected = true;
    changed(&mut app);
    // An answer that is on its way can be from before the next change.
    changed(&mut app);
    let [old, new] = reads(&app)[..] else {
        panic!("{:?}", reads(&app))
    };
    app.receive_reply(new, json!({"port": 2}));
    app.receive_reply(old, json!({"port": 1}));
    assert_eq!(app.product.settings["port"], 2);

    // What the user switched stays so until the core has answered, whatever the answer is.
    for refused in [false, true] {
        app.setting("closeToTray", json!(true));
        app.setting("childSessions", json!(false));
        let writes = [app.product.next - 1, app.product.next];
        changed(&mut app);
        assert!(reads(&app).is_empty());
        assert_eq!(app.product.settings["closeToTray"], true);
        for write in writes {
            assert!(reads(&app).is_empty(), "another local save is pending");
            if refused {
                app.reject_reply(write, "busy".into(), "busy".into());
            } else {
                app.receive_reply(write, json!({}));
            }
        }
        let [read] = reads(&app)[..] else {
            panic!("expected one read after both saves");
        };
        app.receive_reply(read, json!({"port": 3, "closeToTray": false}));
        assert_eq!(app.product.settings["closeToTray"], false);
        app.product.pending.clear();
    }
}

#[test]
#[ignore = "cached draft model selection without rendering or an agent process"]
fn perf_cached_model_switch() {
    for count in [3, 256] {
        let mut app = Conversation::default();
        app.product.agent = "codex".into();
        app.product.agents = vec![agent("codex")];
        let choices: Vec<_> = (0..count)
            .map(|i| json!({"value":i.to_string(),"name":format!("Model {i}")}))
            .collect();
        let result = |model: &str| {
            json!({"options":[
            {"id":"model","name":"Model","category":"model","currentValue":model,"choices":choices}
        ],"commands":[]})
        };
        let last = (count - 1).to_string();
        app.load_options(false);
        app.receive_reply(app.product.next, result("0"));
        app.change_option("model", &last);
        app.receive_reply(app.product.next, result(&last));
        let requests = app.product.next;
        let mut samples = Vec::new();
        for i in 0..220 {
            let selected = if i % 2 == 0 { "0" } else { &last };
            let start = std::time::Instant::now();
            app.change_option("model", selected);
            let elapsed = start.elapsed();
            assert_eq!(app.product.options[0].current_value, selected);
            assert!(!app.product.new_options.fetching());
            if i >= 20 {
                samples.push(elapsed.as_nanos());
            }
        }
        assert_eq!(app.product.next, requests);
        println!("MODEL {count} {samples:?}");
    }
}

#[test]
fn warm_model_switch_uses_no_rpc_and_rejects_late_results() {
    for agent_id in ["claude", "antigravity", "codex", "custom"] {
        let mut app = Conversation::default();
        app.product.agent = agent_id.into();
        app.product.agents = vec![agent(agent_id)];
        let result = |name: &str, level: &str| {
            json!({"options":[
            {"id":"model","name":"Model","category":"model","currentValue":name,
             "choices":[{"value":"a","name":"A"},{"value":"b","name":"B"},{"value":"c","name":"C"}]},
            {"id":"effort","name":"Effort","category":"thought_level","currentValue":level,
             "choices":[{"value":level,"name":level}]}
        ],"commands":[]})
        };
        app.load_options(false);
        app.receive_reply(app.product.next, result("a", "low"));
        app.change_option("model", "b");
        app.receive_reply(app.product.next, result("b", "high"));
        app.change_option("model", "c");
        let pending = app.product.next;
        let revision = app.product.revisions["options"];
        app.change_option("model", "a");
        assert_eq!(app.product.revisions["options"], revision + 1);
        assert!(!app.product.new_options.fetching());
        assert_eq!(app.product.options[1].current_value, "low");
        app.receive_reply(pending, result("c", "max"));
        assert_eq!(app.product.options[0].current_value, "a");
        app.change_option("model", "b");
        assert!(!app.product.new_options.fetching());
        assert_eq!(app.product.options[1].current_value, "high");
        assert!(
            !app.product
                .pending
                .values()
                .any(|p| matches!(p, Pending::Data("options", ..)))
        );
    }
}

#[test]
fn late_option_results_cannot_replace_a_newer_model_selection() {
    let mut app = Conversation::default();
    app.fetch("agents.options", json!({}), "options");
    let old = app.product.next;
    app.fetch("agents.options", json!({}), "options");
    let new = app.product.next;
    let result = |name: &str| json!({"options":[{"id":"model","name":"Model","category":"model","currentValue":name,"choices":[]}],"commands":[]});
    app.receive_reply(new, result("new"));
    app.receive_reply(old, result("old"));
    assert_eq!(app.product.options[0].current_value, "new");
    app.fetch("agents.options", json!({}), "options");
    let old = app.product.next;
    app.generation += 1;
    app.receive_reply(old, result("wrong thread"));
    assert_eq!(app.product.options[0].current_value, "new");
}

#[test]
fn image_attachments_use_the_file_preview_wire_contract() {
    let mut app = Conversation::default();
    app.product.pending.insert(
        1,
        Pending::Attachment {
            thread: "chat".into(),
            path: "photo.png".into(),
            inline_images: true,
        },
    );
    let file = arco_proto::rpc::WorkspaceFileResult {
        path: "photo.png".into(),
        resolved_path: "C:/photo.png".into(),
        size_bytes: 4,
        content: arco_proto::rpc::FilePreviewContent::Image {
            mime_type: "image/png".into(),
            base64: "data".into(),
            full_size: None,
        },
        review: None,
    };
    app.receive_reply(1, json!(file));
    assert!(
        matches!(&app.product.composer.attachments["chat"][0],ContentBlock::Image{mime_type,data:Some(data),..} if mime_type=="image/png"&&data=="data")
    );
}

#[test]
fn a_confirmed_fork_opens_its_returned_thread() {
    let mut app = Conversation::default();
    app.selected = "original".into();
    app.action("threads.fork", json!({"threadId":"original"}));
    let thread:ThreadSummary=serde_json::from_value(json!({"id":"codex:fork","agentId":"codex","nativeId":"fork","title":"Fork","updatedAt":0,"source":"cli","status":"idle","live":false,"resumable":true,"childCount":0,"archived":false})).unwrap();
    app.receive_reply(app.product.next, json!({"thread":thread}));
    assert_eq!(app.selected, "codex:fork");
    assert!(app.opening);
}

#[test]
fn an_uncertain_queue_edit_restores_content_into_the_existing_draft() {
    let mut app = Conversation::default();
    app.drafts.insert("chat".into(), "existing".into());
    app.product.pending.insert(
        1,
        Pending::EditQueue {
            thread: "chat".into(),
            queue_id: "queued".into(),
            content: vec![ContentBlock::Text {
                text: "queued text".into(),
            }],
        },
    );
    app.reject_reply(1, "delivery_unknown".into(), "Connection lost".into());
    assert_eq!(app.drafts["chat"], "existing\nqueued text");
    assert!(app.product.pending.is_empty());
}

#[test]
fn only_uncertain_sends_keep_a_receipt_draft_between_queries() {
    let mut app = Conversation::default();
    app.product.connected = true;
    app.selected = "chat".into();
    app.drafts.insert("chat".into(), "first".into());
    app.product.composer.replies.insert(
        "chat".into(),
        vec![crate::replies::Reply {
            id: "quoted".into(),
            quote: "source".into(),
            text: "before".into(),
        }],
    );
    app.send_draft();
    let Pending::Sent { params, .. } = &app.product.pending[&app.product.next] else {
        panic!()
    };
    let receipt = params["clientMessageId"].as_str().unwrap().to_owned();
    assert!(app.product.composer.review_receipts.is_empty());
    app.drafts.insert("chat".into(), "next".into());
    app.product.composer.replies.get_mut("chat").unwrap()[0].text = "edited".into();
    app.reject_reply(
        app.product.next,
        "delivery_unknown".into(),
        "offline".into(),
    );
    for busy in [true, false] {
        let original = &app.product.composer.review_receipts[&receipt];
        assert_eq!(original.0, "first");
        assert_eq!(original.2[0].text, "before");
        assert!(app.recover_send("chat"));
        assert!(app.product.composer.review_receipts.is_empty());
        assert!(app.product.recovery.is_empty());
        if busy {
            app.reject_reply(app.product.next, "busy".into(), "busy".into());
        }
    }
    app.receive_reply(app.product.next, json!({}));
    assert!(app.product.composer.review_receipts.is_empty());
    assert!(app.product.recovery.is_empty());
    assert_eq!(app.drafts["chat"], "first\n\nnext");
    assert_eq!(app.product.composer.replies["chat"][0].text, "edited");
}

#[test]
fn recovering_the_original_send_keeps_a_newer_draft_and_attachments() {
    let mut app = Conversation::default();
    let image = |data: &str| ContentBlock::Image {
        mime_type: "image/png".into(),
        data: Some(data.into()),
        uri: None,
    };
    let params = json!({"threadId":"chat","clientMessageId":"receipt-a","content":[ContentBlock::Text{text:"A".into()},image("A")]});
    app.product
        .recovery
        .insert("chat".into(), ("threads.send", params));
    app.drafts.insert("chat".into(), "B".into());
    app.product
        .composer
        .attachments
        .insert("chat".into(), vec![image("B")]);
    assert!(app.recover_send("chat"));
    let id = app.product.next;
    assert!(
        matches!(&app.product.pending[&id],Pending::Sent{text,attachments,params,..} if text=="A"&&*attachments==1&&params["content"][1]==json!(image("A"))&&params["recoverOnly"]==true)
    );
    app.receive_reply(id, json!({}));
    assert_eq!(app.drafts["chat"], "B");
    assert_eq!(app.product.composer.attachments["chat"], [image("B")]);
}

#[test]
fn stopping_the_core_preserves_an_unconfirmed_queue_edit() {
    let mut app = Conversation::default();
    app.product.connected = true;
    app.product.next = 1;
    app.fetch("settings.update", json!({}), "settings-write");
    app.product.pending.insert(
        1,
        Pending::EditQueue {
            thread: "chat".into(),
            queue_id: "q".into(),
            content: vec![ContentBlock::Text {
                text: "kept".into(),
            }],
        },
    );
    app.update_model(crate::backend::Update::Stopped("Core stopped".into()));
    assert_eq!(app.drafts["chat"], "kept");
    assert!(app.product.pending.is_empty());
}

/// A receipt query the desktop refuses before it leaves keeps the recovery it replaces, so
/// the original send still needs its check.
#[test]
fn a_receipt_query_refused_at_once_keeps_its_recovery() {
    let mut app = Conversation::default();
    app.product.connected = true;
    let (backend, _commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.shutdown = crate::Shutdown::Failed("closing".into());
    let params = json!({"threadId":"chat","clientMessageId":"original","content":[{"type":"text","text":"kept"}]});
    app.product
        .recovery
        .insert("chat".into(), ("threads.send", params));
    app.product
        .composer
        .review_receipts
        .insert("original".into(), ("kept".into(), Vec::new(), Vec::new()));
    assert!(app.recover_send("chat"));
    assert!(app.product.pending.is_empty());
    assert_eq!(
        app.product.recovery["chat"].1["clientMessageId"],
        "original"
    );
    assert!(
        app.product
            .composer
            .review_receipts
            .contains_key("original")
    );
}

/// A start whose query returns the original failure is settled: the recovery ends rather
/// than asking again.
#[test]
fn a_receipt_query_that_returns_a_failed_start_ends_its_recovery() {
    let mut app = Conversation::default();
    app.product.connected = true;
    let (backend, _commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    let params = json!({"agentId":"missing","cwd":"C:/work","clientMessageId":"start","content":[{"type":"text","text":"kept"}]});
    app.product
        .recovery
        .insert(String::new(), ("threads.start", params));
    assert!(app.recover_send(""));
    let id = app.product.next;
    app.reject_reply(
        id,
        "agent_unavailable".into(),
        "Agent unavailable: missing".into(),
    );
    assert!(!app.product.recovery.contains_key(""));
}

/// A receipt query the client or the core refuses as busy never ran, so the original send keeps
/// its recovery and receipt text.
#[test]
fn a_receipt_query_refused_as_busy_keeps_its_recovery() {
    let mut app = Conversation::default();
    app.product.connected = true;
    let (backend, _commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    let params = json!({"threadId":"chat","clientMessageId":"original","content":[{"type":"text","text":"kept"}]});
    app.product
        .recovery
        .insert("chat".into(), ("threads.send", params));
    app.product
        .composer
        .review_receipts
        .insert("original".into(), ("kept".into(), Vec::new(), Vec::new()));
    assert!(app.recover_send("chat"));
    let id = app.product.next;
    app.reject_reply(id, "busy".into(), "Too many requests".into());
    assert_eq!(
        app.product.recovery["chat"].1["clientMessageId"],
        "original"
    );
    assert!(
        app.product
            .composer
            .review_receipts
            .contains_key("original")
    );
}
