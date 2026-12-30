mod recovery;

use super::*;
#[test]
fn raw_receipts_and_failures_stay_with_their_thread() {
    let mut app = Conversation::default();
    app.selected = "a".into();
    app.fetch("threads.raw", json!({"threadId":"a","limit":2000}), "raw");
    let old = app.product.next;
    app.open("b".into());
    app.receive_reply(
        old,
        json!({"entries":[{"ts":1,"direction":"stderr","text":"old"}]}),
    );
    assert!(app.product.tools.raw.entries.is_empty());
    app.fetch("threads.raw", json!({"threadId":"b","limit":2000}), "raw");
    app.product.tools.raw.loading = true;
    app.receive_reply(app.product.next, json!({"entries":[{"ts":42,"direction":"sent","text":"current"}],"cursor":"next","prefixLen":0,"retained":2000}));
    assert!(!app.product.tools.raw.loading);
    assert_eq!(app.product.tools.raw.entries[0].entry.ts, 42);
    assert_eq!(
        app.product.tools.raw.entries[0].entry.direction,
        arco_proto::RawDirection::Sent
    );
    assert_eq!(app.product.tools.raw.cursor.as_deref(), Some("next"));
    app.fetch("threads.raw", json!({"threadId":"b","limit":2000}), "raw");
    let old = app.product.next;
    app.new_thread(None);
    app.reject_reply(old, "fixture".into(), "old failure".into());
    assert!(app.product.tools.raw.entries.is_empty() && app.product.tools.raw.cursor.is_none());
    assert!(app.product.tools.raw.dirty);
    assert_ne!(app.status, "old failure");
}
#[test]
fn new_composer_drops_the_old_snapshot_and_search_once() {
    for agent in ["", "codex"] {
        let mut app = crate::render_tests::conversation_fixture();
        app.product.agent = agent.into();
        app.product.finder.open = true;
        app.search_jump = Some(("answer".into(), "needle".into()));
        let before = app.product.options_snapshot_revision;
        app.new_thread(None);
        assert_eq!(app.product.options_snapshot_revision, before + 1);
        assert!(app.product.options.is_empty());
        assert!(!app.product.finder.open && app.search_jump.is_none());
    }
}

#[test]
fn a_send_receipt_removes_only_the_attachments_it_carried() {
    let image = |data: &str| ContentBlock::Image {
        mime_type: "image/png".into(),
        data: Some(data.into()),
        uri: None,
    };
    let mut app = Conversation::default();
    app.selected = "a".into();
    app.product
        .composer
        .attachments
        .insert("a".into(), vec![image("A"), image("A"), image("B")]);
    app.product.pending_sends.insert("a".into());
    app.rpc(
        "threads.send",
        json!({"threadId":"a"}),
        Pending::Sent {
            thread: "a".into(),
            text: String::new(),
            cleared_text: false,
            attachments: 1,
            reviews: vec![],
            replies: vec![],
            method: "threads.send",
            params: json!({"threadId":"a","content":[image("A")]}).into(),
            generation: app.generation,
        },
    );
    app.receive_reply(app.product.next, json!({}));
    assert_eq!(
        app.product.composer.attachments["a"],
        vec![image("A"), image("B")]
    );
    assert!(!app.product.pending_sends.contains("a"));
}
#[test]
fn resolved_questions_clear_only_the_matching_thread_and_item_on_every_ingress() {
    for ingress in 0..3 {
        let mut app = Conversation::default();
        check_question_state(&mut app, ingress);
        app.finish_history_for_test();
        assert!(
            !app.product
                .composer
                .question_drafts
                .contains_key(&("a".into(), "turn1:n:1".into()))
        );
        assert_eq!(
            app.product.composer.question_drafts[&("a".into(), "turn2:n:1".into())].selected["choice"],
            ["a"]
        );
        assert_eq!(
            app.product.composer.question_drafts[&("b".into(), "turn1:n:1".into())].free["choice"],
            "turn1:n:1"
        );
        assert!(
            !app.product
                .composer
                .question_drafts
                .contains_key(&("a".into(), "turn3:n:1".into()))
        );
    }
}

fn check_question_state(app: &mut Conversation, ingress: i32) {
    app.selected = "a".into();
    for (thread, item) in [("a", "turn1:n:1"), ("a", "turn2:n:1"), ("b", "turn1:n:1")] {
        app.product.composer.question_drafts.insert(
            (thread.into(), item.into()),
            AnswerDraft {
                error: None,
                focus_free: false,
                free_input: None,
                radio: false,
                expanded: false,
                page: 0,
                selected: BTreeMap::from([("choice".into(), vec![thread.into()])]),
                free: HashMap::from([("choice".into(), item.into())]),
            },
        );
    }
    let item = arco_proto::Item {
        id: "turn1:n:1".into(),
        ordinal: 1,
        ts: None,
        turn_id: Some("turn1".into()),
        kind: arco_proto::ItemKind::Request(arco_proto::InteractionRequest {
            request_id: "n:1".into(),
            call_id: None,
            title: "Choose".into(),
            detail: None,
            body: arco_proto::RequestBody::Questions { questions: vec![] },
            resolution: Some(arco_proto::RequestResolution::Cancelled),
        }),
    };
    match ingress {
        0 => app.event(1, arco_proto::ThreadEvent::ItemUpdated { item }),
        1 => app.update_model(crate::backend::Update::Earlier(
            app.generation,
            arco_proto::rpc::ThreadItemsResult {
                seq: None,
                items: vec![item],
                has_more: false,
            },
        )),
        _ => {
            let thread = serde_json::from_value(json!({"id":"a","nativeId":"a","agentId":"codex","title":"a","cwd":"C:/work","source":"cli","status":"idle","updatedAt":0,"live":false,"resumable":true,"childCount":0,"archived":false})).unwrap();
            app.update_model(crate::backend::Update::opened(
                app.generation,
                arco_proto::rpc::ThreadOpenResult {
                    thread,
                    items: vec![item],
                    has_more: false,
                    seq: 1,
                    options: vec![],
                    commands: vec![],
                    usage: ThreadUsage::default(),
                    queue: vec![],
                    pending_requests: vec![],
                },
            ));
        }
    }
}
pub(super) fn agent(id: &str) -> AgentInfo {
    serde_json::from_value(json!({"id":id,"name":id,"kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}})).unwrap()
}
#[test]
fn new_targets_restore_after_either_startup_reply_order() {
    for agents_first in [true, false] {
        let mut app = Conversation::default();
        app.fetch("prefs.get", json!({}), "prefs");
        let prefs_id = app.product.next;
        app.fetch("agents.list", json!({}), "agents");
        let agents_id = app.product.next;
        let prefs = json!({"prefs":{"lastAgent":"b","lastProject":"C:/work"}});
        let agents = json!({"agents":[agent("a"),agent("b")]});
        if agents_first {
            app.receive_reply(agents_id, agents);
            app.receive_reply(prefs_id, prefs);
        } else {
            app.receive_reply(prefs_id, prefs);
            app.receive_reply(agents_id, agents);
        }
        assert_eq!(app.product.agent, "b");
        assert_eq!(app.product.cwd, "C:/work");
        assert!(
            app.product
                .new_options
                .target_matches("b", "C:/work", None, false)
        );
    }
}
#[test]
fn default_selection_skips_an_installed_agent_with_a_detection_error() {
    let mut app = Conversation::default();
    app.product.ready = true;
    app.product.prefs = json!({"lastAgent":"broken"});
    let mut broken = agent("broken");
    broken.error = Some("Unsupported binary".into());
    app.product.agents = vec![broken, agent("working")];
    app.restore_new_target();
    assert_eq!(app.product.agent, "working");
    assert_eq!(app.product.usable_agents().count(), 1);
}
#[test]
fn a_mention_of_dario_sends_the_mode_of_the_new_composer() {
    let mut app = Conversation::default();
    let (backend, _rx) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.ready = true;
    app.product.connected = true;
    app.product.new_thread_open = true;
    app.product.agent = "dario".into();
    app.product.agents = vec![agent("dario")];
    app.product.cwd = "C:/fixture".into();
    let mode = json!({"id":"mode","name":"Mode","category":"mode","currentValue":"default",
        "choices":[{"name":"Manual","value":"default"},{"name":"Plan","value":"plan"}]});
    app.load_options(false);
    app.receive_reply(app.product.next,json!({"options":[
        {"id":"model","name":"Model","category":"model","currentValue":"opus","choices":[{"name":"Opus","value":"opus"}]},mode
    ],"commands":[],"needsSession":false}));
    let target = json!({"agentId":"dario","optionId":"model","model":"opus","label":"Opus","version":"fixture"});
    let selection = crate::completions::Selection::new(serde_json::from_value(target).unwrap());
    app.product
        .continuity
        .routes
        .insert(String::new(), selection);
    assert!(app.native_dario_selection(""));
    app.drafts.insert(String::new(), "hello".into());
    app.change_option("mode", "plan");
    app.send_draft();
    let options = app
        .product
        .pending
        .values()
        .find_map(|p| match p {
            Pending::Sent {
                method: "threads.start",
                params,
                ..
            } => Some(&params["options"]),
            _ => None,
        })
        .unwrap();
    assert_eq!(options["mode"], "plan");
    assert_eq!(options["model"], "opus");
}

#[test]
fn dario_remembered_model_restores_without_an_empty_session() {
    let mut app = Conversation::default();
    app.product.connected = true;
    app.product.ready = true;
    app.product.agent = "dario".into();
    app.product.agents = vec![agent("dario")];
    app.product.new_thread_open = true;
    app.product.cwd = "C:/fresh".into();
    app.product.prefs =
        json!({"agentOptions":{"dario":{"model":"sonnet","options":{"model":"sonnet"}}}});
    app.load_options(false);
    app.receive_reply(app.product.next,json!({"options":[
        {"id":"model","name":"Model","category":"model","currentValue":"opus","choices":[{"name":"Opus","value":"opus"},{"name":"Sonnet","value":"sonnet"}]}],
        "commands":[],"needsSession":false}));
    assert!(app.product.new_options.lookup_model());
    let lookup = app.product.next;
    app.receive_reply(
        lookup,
        json!({"options":[],"commands":[],"needsSession":true}),
    );
    assert!(!app.product.new_options.loading());
    assert!(!app.product.new_options.unavailable());
    assert_eq!(app.product.options[0].current_value, "sonnet");
    assert!(app.product.new_options.load_model_settings);
    assert!(
        !app.product
            .pending
            .values()
            .any(|p| matches!(p, Pending::Data("options", ..)))
    );
    app.load_options(true);
    assert!(app.product.new_options.loading_model());
    app.receive_reply(app.product.next,json!({"options":[
        {"id":"model","name":"Model","category":"model","currentValue":"sonnet","choices":[{"name":"Sonnet","value":"sonnet"}]},
        {"id":"effort","name":"Effort","category":"thought_level","currentValue":"high","choices":[{"name":"High","value":"high"}]}],
        "commands":[],"needsSession":false}));
    assert_eq!(app.product.options[1].id, "effort");
    assert!(!app.product.new_options.load_model_settings);
}

#[test]
fn dario_sends_the_displayed_mode_unless_it_is_an_unpicked_bypass() {
    for (shown, sent) in [("default", Some("default")), ("bypassPermissions", None)] {
        assert_eq!(unpicked_dario_mode(shown).as_deref(), sent);
    }
}

fn unpicked_dario_mode(shown: &str) -> Option<String> {
    let mut app = Conversation::default();
    let (backend, _rx) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    app.product.new_thread_open = true;
    app.product.agent = "dario".into();
    app.product.agents = vec![agent("dario")];
    app.product.cwd = "C:/fixture".into();
    app.load_options(false);
    app.receive_reply(app.product.next,json!({"options":[
        {"id":"model","name":"Model","category":"model","currentValue":"opus","choices":[{"name":"Opus","value":"opus"}]},
        {"id":"mode","name":"Mode","category":"mode","currentValue":shown,"choices":[
            {"name":"Manual","value":"default"},{"name":"Bypass","value":"bypassPermissions","danger":true}]}],
        "commands":[],"needsSession":false}));
    app.drafts.insert(String::new(), "hello".into());
    app.send_draft();
    let options = app
        .product
        .pending
        .values()
        .find_map(|p| match p {
            Pending::Sent {
                method: "threads.start",
                params,
                ..
            } => Some(&params["options"]),
            _ => None,
        })
        .unwrap();
    assert_eq!(options["model"], "opus");
    options
        .get("mode")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

#[test]
fn initial_option_errors_and_timeouts_block_sends_until_retried_or_defaults_are_chosen() {
    for code in ["invalid_params", "not_installed", "delivery_unknown"] {
        let mut app = Conversation::default();
        app.product.ready = true;
        app.product.connected = true;
        app.product.new_thread_open = true;
        app.product.agent = "agent".into();
        app.product.agents = vec![agent("agent")];
        app.product.cwd = "C:/missing".into();
        app.drafts.insert(String::new(), "verbatim text".into());
        app.load_options(false);
        let request = app.product.next;
        app.reject_reply(request, code.into(), "Could not load options".into());
        assert_eq!(
            app.product.new_options.failure(),
            Some("Could not load options")
        );
        assert!(!app.product.new_options.unavailable());
        assert!(!app.composer_enabled());
        app.send_draft();
        assert!(app.product.pending_sends.is_empty());
        assert_eq!(app.drafts[""], "verbatim text");
        app.load_options(true);
        assert!(app.product.new_options.fetching());
        assert!(app.product.new_options.failure().is_none());
        let retry = app.product.next;
        app.receive_reply(
            retry,
            json!({"options":[],"commands":[],"needsSession":false}),
        );
        assert!(app.composer_enabled());
        assert!(
            app.product
                .new_options
                .submitted(&app.product.options)
                .is_empty()
        );
    }
}
#[test]
fn malformed_initial_options_can_use_explicit_defaults_but_never_bypass_agent_availability() {
    for unavailable in 0..4 {
        let mut app = Conversation::default();
        app.product.ready = true;
        app.product.connected = true;
        app.product.new_thread_open = true;
        app.product.agent = "agent".into();
        let mut available = agent("agent");
        match unavailable {
            1 => available.installed = false,
            2 => available.error = Some("Unsupported binary".into()),
            3 => available.auth.state = arco_proto::AuthState::Required,
            _ => {}
        }
        app.product.agents = vec![available];
        app.drafts.insert(String::new(), "verbatim text".into());
        app.load_options(false);
        let request = app.product.next;
        app.receive_reply(request, json!({"options":"invalid","commands":[]}));
        assert!(app.product.new_options.failure().is_some());
        assert!(!app.composer_enabled());
        app.product.new_options.use_default();
        app.send_draft();
        assert_eq!(app.product.pending_sends.contains(""), unavailable == 0);
        if unavailable == 0 {
            assert!(
                matches!(&app.product.pending[&app.product.next],Pending::Sent{params,..} if params["options"]==json!({})&&params["content"]==json!([{"type":"text","text":"verbatim text"}]))
            );
        } else {
            assert!(app.product.pending.is_empty());
        }
    }
}
#[test]
fn an_outgoing_message_tells_images_and_files_apart() {
    let image = |data: String| ContentBlock::Image {
        mime_type: "image/gif".into(),
        data: Some(data),
        uri: None,
    };
    let file = |path: &str| ContentBlock::File {
        path: path.into(),
        name: None,
    };
    let text = |text: &str| ContentBlock::Text { text: text.into() };
    let message = |blocks: Vec<ContentBlock>, drops_files: bool| super::state::Outgoing {
        params: json!({"content":blocks}).into(),
        drops_files,
        preview: String::new(),
        attachments: 1,
        after: None,
    };
    // Two pictures of one length and the same first and last bytes, as two GIFs that differ
    // in one palette entry.
    let first = format!("{}A{}", "x".repeat(100), "y".repeat(100));
    let second = format!("{}B{}", "x".repeat(100), "y".repeat(100));
    let picture = message(vec![image(first.clone())], false);
    assert!(picture.carried_by(&[image(first.clone())], false));
    assert!(!picture.carried_by(&[image(second)], false));
    assert!(!picture.carried_by(&[text("x"), image(first)], false));
    // A file sent on its own needs its own path, not another file or nothing.
    let attached = message(vec![file("a.rs")], false);
    assert!(attached.carried_by(&[file("a.rs")], false));
    assert!(!attached.carried_by(&[file("b.rs")], false));
    assert!(!attached.carried_by(&[file("a.rs"), file("b.rs")], false));
    assert!(!attached.carried_by(&[], false));
    // Blocks keep their order across kinds, as a restored draft sends them.
    let mixed = message(vec![text("A"), file("x"), text("B")], false);
    assert!(mixed.carried_by(&[text("A"), file("x"), text("B")], false));
    assert!(!mixed.carried_by(&[text("A"), text("B"), file("x")], false));
    // Codex leaves every file block out of its copy, attached or typed as `@path`.
    let edited = message(vec![text("edited"), file("x")], true);
    assert!(edited.carried_by(&[text("edited")], true));
    assert!(!edited.carried_by(&[text("edited")], false));
    assert!(!edited.carried_by(&[text("other")], true));
}
#[test]
fn choosing_a_font_preset_clears_the_previous_numeric_override() {
    let mut app = Conversation::default();
    app.product.prefs = json!({"chatFontSize":15.5});
    app.pref("fontScale", json!("xlarge"));
    assert!(app.product.prefs["chatFontSize"].is_null());
    assert_eq!(assets::chat_size(&app.product.prefs), 17.);
}
fn pending(thread: &str) -> Pending {
    Pending::Sent {
        thread: thread.into(),
        text: format!("draft {thread}"),
        cleared_text: false,
        attachments: 0,
        reviews: Vec::new(),
        replies: Vec::new(),
        method: "threads.send",
        params: json!({"threadId":thread,"clientMessageId":format!("receipt-{thread}")}).into(),
        generation: 0,
    }
}
