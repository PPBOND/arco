use super::model_catalog::MoreRow;
use super::*;

#[cfg(windows)]
#[path = "tests/questions.rs"]
mod question_cards;

#[test]
fn switch_warmup_carries_only_model_settings() {
    let mut target = serde_json::from_value(json!({
        "agentId":"claude","optionId":"model","model":"fable","label":"Fable","version":"fixture",
        "inference":{"model":"wrong","mode":"bypassPermissions","effort":"high","speed":"fast","ultracode":"true"}
    })).unwrap();
    assert_eq!(
        json!(switch_warmup_options(&target)),
        json!({
            "model":"fable","effort":"high","speed":"fast","ultracode":"true"
        })
    );
    let warm = DraftWarmup {
        generation: 1,
        agent: "claude".into(),
        native: None,
        switch_version: Some(target.version.clone()),
        cwd: "C:/fixture".into(),
        options: switch_warmup_options(&target),
        at: Instant::now(),
    };
    assert!(warm.matches_switch(&target));
    target.inference.remove("speed");
    assert!(!warm.matches_switch(&target));
}

#[test]
fn a_workspace_offers_its_known_models_while_they_are_read_again() {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.connected = true;
    app.product.thread.as_mut().unwrap().cwd = Some("C:/fixture/one".into());
    let rows = |models: &[&str]| {
        let row = |model: &&str| {
            json!({"agentId":"claude","account":"Work","optionId":"model","model":model,
                "label":model,"version":"fixture"})
        };
        json!(models.iter().map(row).collect::<Vec<_>>())
    };
    let models = |app: &Conversation| {
        let targets = app.product.continuity.switch_menu.targets().iter();
        targets
            .map(|row| row.target.model.clone())
            .collect::<Vec<_>>()
    };
    app.open_switch_menu();
    assert!(models(&app).is_empty());
    app.receive_reply(app.product.next, rows(&["opus", "sonnet"]));
    assert_eq!(models(&app), ["opus", "sonnet"]);

    // Another conversation there can choose at once, and still gets what is new.
    app.generation += 1;
    app.selected = "codex:other".into();
    app.open_switch_menu();
    let late = app.product.next;
    assert!(app.product.continuity.switch_menu.loading);
    assert_eq!(models(&app), ["opus", "sonnet"]);
    app.open_switch_menu();
    assert_ne!(late, app.product.next);
    app.receive_reply(app.product.next, rows(&["fable"]));
    app.receive_reply(late, rows(&["opus"]));
    assert_eq!(models(&app), ["fable"]);

    // Nothing of it is offered in another workspace, not even by a late reply.
    app.open_switch_menu();
    let late = app.product.next;
    app.generation += 1;
    app.product.thread.as_mut().unwrap().cwd = Some("C:/fixture/two".into());
    app.open_switch_menu();
    assert!(models(&app).is_empty());
    app.receive_reply(late, rows(&["fable"]));
    assert!(models(&app).is_empty());
    app.receive_reply(app.product.next, rows(&["haiku"]));
    assert_eq!(models(&app), ["haiku"]);
}

#[test]
fn the_switch_chip_tracks_the_current_model_and_workspace_after_a_refresh() {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.connected = true;
    let id = app.selected.clone();
    let row = |model: &str, effort: &str| {
        json!({"agentId":"claude","optionId":"model","model":model,"label":model,
            "version":"fixture","settings":[{"id":"effort","name":"Effort",
            "category":"thought_level","currentValue":effort,"choices":[
                {"name":"Low","value":"low"},{"name":"High","value":"high"}]}]})
    };
    let opus = row("opus", "high");
    let sonnet = row("sonnet", "low");
    app.open_switch_menu();
    app.receive_reply(app.product.next, json!([sonnet, opus]));
    let target = serde_json::from_value(opus.clone()).unwrap();
    app.product
        .continuity
        .routes
        .insert(id.clone(), crate::completions::Selection::new(target));
    let effort = |app: &mut Conversation| app.model_chip_text(&id).unwrap().effort;
    assert_eq!(effort(&mut app).as_deref(), Some("High"));
    let target = &mut app.product.continuity.routes.get_mut(&id).unwrap().target;
    target.inference.insert("effort".into(), "low".into());
    assert_eq!(effort(&mut app).as_deref(), Some("Low"));
    app.open_switch_menu();
    app.receive_reply(app.product.next, json!([opus]));
    assert_eq!(effort(&mut app).as_deref(), Some("Low"));
    app.product.thread.as_mut().unwrap().cwd = Some("C:/another".into());
    assert_eq!(effort(&mut app), None);
}

#[test]
fn resumable_session_keeps_a_model_trigger_during_option_discovery_and_retry() {
    let mut app = Conversation::default();
    app.selected = "antigravity:id".into();
    app.product.thread = Some(
        serde_json::from_value(serde_json::json!({
            "id":app.selected,"nativeId":"id","agentId":"antigravity","title":"test",
            "updatedAt":2,"source":"cli","status":"idle","live":false,
            "resumable":true,"childCount":0,"archived":false
        }))
        .unwrap(),
    );
    let id = app.selected.clone();
    app.load_options(false);
    let chip = app.model_chip_text(&id).unwrap();
    assert!(chip.loading && !chip.new);
    assert_eq!(chip.agent, "antigravity");
    app.receive_reply(
        app.product.next,
        serde_json::json!({"options":[],"commands":[],"needsSession":true}),
    );
    assert!(!app.model_chip_text(&id).unwrap().loading);
    app.product.thread.as_mut().unwrap().resumable = false;
    assert!(app.model_chip_text(&id).is_none());
}
#[test]
fn an_effort_that_only_the_agent_knows_has_no_name_in_the_model_control() {
    let mut app = crate::render_tests::conversation_fixture();
    let id = app.product.thread.as_ref().unwrap().id.clone();
    app.selected = id.clone();
    for (current, shown) in [("ultra", Some("Ultra")), ("", None)] {
        let option = serde_json::from_value(json!({"id":"effort","name":"Reasoning effort",
            "category":"thought_level","currentValue":current,
            "choices":[{"value":"medium","name":"medium"},{"value":"ultra","name":"ultra"}]}));
        app.product.replace_options(vec![option.unwrap()]);
        assert_eq!(app.model_chip_text(&id).unwrap().effort.as_deref(), shown);
    }
}

#[cfg(windows)]
#[test]
fn loading_reasoning_from_the_menu_requests_the_selected_model() {
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let chip = self.0.model_chip_text("").unwrap();
            self.0.model_chip(ui, &chip, 180.);
        }
    }
    let mut app = Conversation::default();
    app.product.agent = "dario".into();
    app.product.cwd = "C:/fixture".into();
    app.product.connected = true;
    app.product.prefs = json!({"language":"en",
        "agentOptions":{"dario":{"model":"sonnet","options":{"model":"sonnet"}}}});
    assets::set_current(&app.product.prefs, false);
    app.load_options(false);
    app.receive_reply(
        app.product.next,
        json!({"options":[
            {"id":"model","name":"Model","category":"model","currentValue":"opus","choices":[
                {"name":"Opus","value":"opus"},{"name":"Sonnet","value":"sonnet"}]}],
            "commands":[],"needsSession":false}),
    );
    app.receive_reply(
        app.product.next,
        json!({"options":[],"commands":[],"needsSession":true}),
    );
    assert!(app.product.new_options.load_model_settings);
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    let mut d = crate::test_driver::Driver::with_size(Page(app), 720., 540.);
    d.click(Role::Button, "Sonnet");
    d.frame();
    d.click(Role::MenuItem, "Load reasoning settings");
    let crate::backend::Command::Rpc(_, "agents.options", params) = commands.try_recv().unwrap()
    else {
        panic!("expected model settings request");
    };
    assert_eq!(params["prepare"], true);
    assert_eq!(params["selected"], json!({"model":"sonnet"}));
}

fn text_agent() -> arco_proto::AgentInfo {
    serde_json::from_value(json!({
        "id":"text","name":"Text only","kind":"acp","installed":true,
        "auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":false,
        "midTurnInput":false,"resume":true,"listSessions":true}
    }))
    .unwrap()
}

#[cfg(windows)]
#[test]
fn editing_a_call_does_not_add_shortcuts_below_the_input() {
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.composer(ui, 8.);
        }
    }
    let mut app = crate::render_tests::conversation_fixture();
    app.product.agents = vec![text_agent()];
    app.product.replace_options(Vec::new());
    app.product.child_sessions = Some(true);
    app.product.composer.request_focus = true;
    let mut d = crate::test_driver::Driver::with_size(Page(app), 840., 540.);
    d.frame();
    d.type_text("@Text only");
    let no_shortcut = |d: &crate::test_driver::Driver<Page>| {
        !d.nodes()
            .iter()
            .any(|(_, node)| node.role() == Role::Button && node.label() == Some("@Text only"))
    };
    assert!(no_shortcut(&d));
    d.key(Key::Backspace);
    assert!(no_shortcut(&d));
}

#[test]
fn an_unsupported_image_names_the_destination_and_stays_in_the_draft() {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.connected = true;
    let owner = app.selected.clone();
    app.product.agents = vec![text_agent()];
    let target = serde_json::from_value(json!({
        "agentId":"text","optionId":"model","model":"m","label":"M","version":"fixture"
    }))
    .unwrap();
    app.product
        .continuity
        .routes
        .insert(owner.clone(), crate::completions::Selection::new(target));
    app.product.composer.attachments.insert(
        owner.clone(),
        vec![ContentBlock::Image {
            mime_type: "image/png".into(),
            data: Some("AA==".into()),
            uri: None,
        }],
    );
    app.send_draft();
    assert_eq!(
        app.status,
        assets::t("composer.noImages").replace("{agent}", "Text only")
    );
    assert_eq!(
        app.product.composer.attachments.get(&owner).unwrap().len(),
        1
    );
    assert!(app.product.pending.is_empty());
}

#[test]
fn a_queued_message_without_text_is_named_by_what_it_carries() {
    let image = || ContentBlock::Image {
        mime_type: "image/png".into(),
        data: Some("AA==".into()),
        uri: None,
    };
    let text = ContentBlock::Text {
        text: "look".into(),
    };
    assert_eq!(attachment_summary(std::slice::from_ref(&text)), None);
    assert_eq!(
        attachment_summary(&[image()]).as_deref(),
        Some(assets::t("item.image"))
    );
    let file = ContentBlock::File {
        path: "C:/work/notes.md".into(),
        name: None,
    };
    assert_eq!(
        attachment_summary(&[text, image(), image(), file]),
        Some(format!("{} ×2 · notes.md", assets::t("item.image")))
    );
}
#[test]
fn an_answer_on_its_way_holds_its_request_until_the_core_replies() {
    let mut app = crate::render_tests::conversation_fixture();
    let thread = app.selected.clone();
    app.action(
        "threads.respond",
        json!({"threadId":thread,"requestId":"request","resolution":{"type":"cancelled"}}),
    );
    assert_eq!(app.responding(&thread), vec!["request".to_owned()]);
    assert!(app.responding("other").is_empty());
    let id = app.product.next;
    app.reject_reply(id, "failed".into(), "The answer was lost.".into());
    assert!(app.responding(&thread).is_empty());
}
#[test]
fn composer_labels_drop_what_the_menu_and_tooltip_already_say() {
    assert_eq!(chip_model("Opus 5.5 (default)"), "Opus 5.5");
    assert_eq!(chip_model("Sonnet（1M）"), "Sonnet");
    assert_eq!(chip_model("GPT-6.1-Sol"), "GPT-6.1-Sol");
    assert_eq!(chip_model("(beta)"), "(beta)");
    assert_eq!(capitalized("high"), "High");
    assert_eq!(name_parts("Sonnet (1M context)"), ("Sonnet", "1M context"));
    assert_eq!(name_parts("Sonnet（1M）"), ("Sonnet", "1M"));
    assert_eq!(name_parts("GPT-6.1-Sol"), ("GPT-6.1-Sol", ""));
    assert_eq!(
        model_description("1M context", Some("For long tasks")),
        "1M context · For long tasks"
    );
    assert_eq!(model_description("", None), "");
}

#[test]
fn picker_distinguishes_agy_models_with_the_same_short_name() {
    let mut app = Conversation::default();
    app.product.agent = "antigravity".into();
    app.product.options = serde_json::from_value(json!([
        {"id":"model","name":"Model","category":"model","currentValue":"neon","choices":[
            {"value":"neon","name":"Orchestrator (Neon)"},{"value":"carbon","name":"Orchestrator (Carbon)"}
        ]},
        {"id":"thought_level","name":"Thinking","category":"thought_level","currentValue":"xhigh","choices":[{"value":"xhigh","name":"Extra"}]}
    ])).unwrap();
    assert_eq!(
        app.model_chip_text("").unwrap().label(),
        "Orchestrator (Neon) Extra"
    );
    app.product.options[0].current_value = "carbon".into();
    assert_eq!(
        app.model_chip_text("").unwrap().label(),
        "Orchestrator (Carbon) Extra"
    );
}

#[test]
fn model_catalog_caches_queries_and_resets_on_equal_length_replacement() {
    let mut option = arco_proto::ConfigOption {
        id: "model".into(),
        name: "Model".into(),
        description: None,
        category: arco_proto::ConfigCategory::Model,
        current_value: "0".into(),
        choices: (0..2000)
            .map(|i| arco_proto::ConfigChoice {
                name: format!("Test {i}"),
                value: i.to_string(),
                description: None,
                group: Some(format!("Group {}", i / 500)),
                danger: false,
            })
            .collect(),
    };
    let mut app = crate::Conversation::default();
    app.product.replace_options(vec![option.clone()]);
    let catalog = &mut app.product.model_catalog;
    catalog.prepare(&option);
    assert!(catalog.filter(&option, "tEsT 1999"));
    assert!(!catalog.filter(&option, "tEsT 1999"));
    assert!(matches!(
        catalog.rows.as_slice(),
        [MoreRow::Heading(_), MoreRow::Model(1999)]
    ));
    assert_eq!(catalog.neighbor(None, true), Some(1));
    assert_eq!(catalog.neighbor(Some(1), false), Some(1));
    option.choices[1999].name = "Renamed".into();
    option.choices[1999].description = Some("Fable 5.2 · Hard tasks".into());
    app.product.replace_options(vec![option.clone()]);
    let catalog = &mut app.product.model_catalog;
    catalog.prepare(&option);
    catalog.filter(&option, "Test 1999");
    assert_eq!(catalog.neighbor(None, true), None);
    catalog.filter(&option, "renamed");
    assert_eq!(catalog.neighbor(None, false), Some(1));
    for query in ["5.2", "1999", "group 3"] {
        catalog.filter(&option, query);
        assert!(catalog.rows.contains(&MoreRow::Model(1999)));
    }
}
#[test]
fn the_model_picker_lists_four_models_and_keeps_the_current_one_in_view() {
    assert_eq!(split_models(5, Some(4)), (vec![0, 1, 2, 3, 4], vec![]));
    assert_eq!(
        split_models(8, Some(1)),
        (vec![0, 1, 2, 3], vec![4, 5, 6, 7])
    );
    assert_eq!(
        split_models(8, Some(6)),
        (vec![0, 1, 2, 6], vec![3, 4, 5, 7])
    );
    assert_eq!(split_models(8, None), (vec![0, 1, 2, 3], vec![4, 5, 6, 7]));
}

#[test]
fn model_meters_come_from_the_family_in_the_name() {
    assert_eq!(model_rating("gpt-6.1-sol", "GPT-6.1-Sol"), Some([2, 5, 4]));
    assert_eq!(
        model_rating("gpt-6.1-mini", "GPT-6.1-Mini"),
        Some([5, 3, 1])
    );
    assert_eq!(
        model_rating("gemini-3-pro", "Gemini 3 Pro"),
        Some([3, 5, 3])
    );
    assert_eq!(model_rating("gpt-6", "GPT-6"), Some([3, 4, 3]));
    assert_eq!(model_rating("o3", "o3"), Some([2, 5, 4]));
    // A 1M context window costs a step more, up to 5.
    assert_eq!(
        model_rating("gpt-6-codex", "GPT-6-Codex (1M context)"),
        Some([3, 4, 4])
    );
    assert_eq!(model_rating("opus[1m]", "Opus (1M)"), Some([2, 5, 5]));
    assert_eq!(model_rating("default", "Default"), None);
    assert_eq!(model_rating("console", "Console"), None);
}

#[test]
fn every_speed_joins_the_model_control_only_beside_a_model_or_effort() {
    let option = |id: &str, category, choices: &[&str]| arco_proto::ConfigOption {
        id: id.into(),
        name: id.into(),
        description: None,
        category,
        current_value: choices[0].into(),
        choices: choices
            .iter()
            .map(|value| arco_proto::ConfigChoice {
                value: (*value).into(),
                name: (*value).into(),
                description: None,
                group: None,
                danger: false,
            })
            .collect(),
    };
    use arco_proto::ConfigCategory::{Model, Other};
    let speed = option("speed", Other, &["standard", "fast"]);
    let options = [option("model", Model, &["a", "b"]), speed.clone()];
    let chip = composer_style::chip(&options);
    assert_eq!((chip.model, chip.settings.as_slice()), (Some(0), &[1][..]));
    assert!(chip.contains(1));
    assert_eq!(composer_style::switch_parts(&speed), Some((0, 1)));
    assert!(
        composer_style::chip(std::slice::from_ref(&speed))
            .settings
            .is_empty()
    );
    // Three tiers join it too, as segments rather than a switch.
    let tiers = option("serviceTier", Other, &["default", "flex", "priority"]);
    assert_eq!(composer_style::switch_parts(&tiers), None);
    let options = [option("model", Model, &["a"]), tiers];
    assert!(composer_style::chip(&options).contains(1));
}
#[cfg(windows)]
#[test]
fn new_conversation_focuses_the_rendered_composer_before_the_first_keystroke() {
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let mut app = crate::render_tests::conversation_fixture();
    app.new_thread(None);
    assert!(app.product.composer.request_focus);
    let mut driver = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    for _ in 0..4 {
        driver.frame();
    }
    assert_eq!(
        driver.ctx.accessibility().focus,
        driver.id(Role::MultilineTextInput, assets::t("native.messageLabel"))
    );
    driver.type_text("visible first draft");
    assert_eq!(driver.app.0.drafts[""], "visible first draft");
}
#[cfg(windows)]
struct PastePage(Conversation);

#[cfg(windows)]
impl cpui::App for PastePage {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        // Keep the system clipboard out of this fixture.
        ui.copy_text("");
        self.0.render(ui);
    }
}

#[cfg(windows)]
#[test]
fn pasted_files_follow_the_selection_and_only_send_on_request() {
    use cpui::{Shortcut, accesskit::Role};
    let mut app = crate::render_tests::conversation_fixture();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    let owner = app.selected.clone();
    app.drafts.insert(owner.clone(), "已有文字".into());
    let mut d = crate::test_driver::Driver::with_size(PastePage(app), 1152., 720.);
    d.click(Role::MultilineTextInput, assets::t("native.messageLabel"));
    d.key(Key::End);
    let copied = || {
        COPIED_FILES.set(Some(vec![
            "C:/目录/说明 文档.md".into(),
            "D:/two.rs".into(),
        ]))
    };
    copied();
    d.ctx.input.shortcuts.push(Shortcut::command('v'));
    d.frame();
    d.frame();
    let visible = "已有文字 @C:/目录/说明 文档.md @D:/two.rs ";
    assert_eq!(d.app.0.drafts[&owner], visible);
    crate::render_tests::save(&d.r, "composer-pasted-files");
    assert_eq!(
        d.node(Role::MultilineTextInput, assets::t("native.messageLabel"))
            .value(),
        Some(visible)
    );
    d.key(Key::Undo);
    assert_eq!(d.app.0.drafts[&owner], "已有文字");
    d.ctx.input.shortcuts.push(Shortcut::command('v'));
    d.ctx.input.text = " plain text".into();
    d.frame();
    assert_eq!(d.app.0.drafts[&owner], "已有文字 plain text");
    d.key(Key::Undo);
    copied();
    d.click(Role::Button, assets::t("composer.add"));
    d.click(Role::MenuItem, "粘贴文件或图片");
    d.frame();
    assert_eq!(d.app.0.drafts[&owner], visible);
    while let Ok(command) = commands.try_recv() {
        assert!(!matches!(
            command,
            crate::backend::Command::Rpc(_, "threads.send" | "workspace.readFile", _)
        ));
    }
    d.click(Role::Button, assets::t("composer.send"));
    let sent = std::iter::from_fn(|| commands.try_recv().ok())
        .find_map(|cmd| match cmd {
            crate::backend::Command::Rpc(_, "threads.send", params) => Some(params),
            _ => None,
        })
        .unwrap();
    assert_eq!(sent["content"][0], json!({"type":"text","text":visible}));
    let parts = sent["content"].as_array().unwrap();
    assert_eq!(parts.len(), 3);
    for path in ["C:/目录/说明 文档.md", "D:/two.rs"] {
        assert!(
            parts
                .iter()
                .any(|part| part["type"] == "file" && part["path"] == path)
        );
    }
}

#[cfg(windows)]
#[test]
fn mixed_file_paste_keeps_documents_and_reads_only_supported_images() {
    use cpui::{Shortcut, accesskit::Role};
    let mut app = crate::render_tests::conversation_fixture();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    app.product.agents = serde_json::from_value(json!([{
        "id":"codex","name":"Codex","kind":"codex","installed":true,
        "auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,
        "midTurnInput":true,"resume":true,"listSessions":true}
    }]))
    .unwrap();
    let owner = app.selected.clone();
    let mut d = crate::test_driver::Driver::with_size(PastePage(app), 1050., 780.);
    d.click(Role::MultilineTextInput, assets::t("native.messageLabel"));
    COPIED_FILES.set(Some(vec!["C:/目录/说明.pdf".into(), "D:/图像.PNG".into()]));
    d.ctx.input.shortcuts.push(Shortcut::command('v'));
    d.frame();
    d.frame();
    assert_eq!(d.app.0.drafts[&owner], "@C:/目录/说明.pdf ");
    let reads = std::iter::from_fn(|| commands.try_recv().ok())
        .filter_map(|cmd| match cmd {
            crate::backend::Command::Rpc(_, "workspace.readFile", params) => {
                Some(params["path"].clone())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(reads, [json!("D:/图像.PNG")]);
}
#[cfg(windows)]
#[test]
fn picked_file_paths_survive_the_composer_frame_and_reach_the_send_request() {
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let mut app = crate::render_tests::conversation_fixture();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    let owner = app.selected.clone();
    app.drafts
        .insert(owner.clone(), "Keep the existing draft".into());
    PICKED_ATTACHMENT_FILES.with_borrow_mut(|paths| {
        *paths = Some(vec![
            "C:/fixture/first.txt".into(),
            "C:/fixture/second.txt".into(),
        ])
    });
    let mut driver = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    driver.click(Role::Button, assets::t("composer.add"));
    driver.click(Role::MenuItem, assets::t("composer.attach"));
    driver.frame();
    let visible = "Keep the existing draft @C:/fixture/first.txt @C:/fixture/second.txt ";
    assert_eq!(driver.app.0.drafts[&owner], visible);
    assert_eq!(
        driver
            .node(Role::MultilineTextInput, assets::t("native.messageLabel"))
            .value(),
        Some(visible)
    );
    driver.click(Role::Button, assets::t("composer.send"));
    let mut sent = None;
    while let Ok(command) = commands.try_recv() {
        if let crate::backend::Command::Rpc(_, "threads.send", params) = command {
            sent = Some(params);
        }
    }
    let sent = sent.expect("The composer queues a send after the picker returns");
    assert_eq!(sent["content"][0], json!({"type":"text","text":visible}));
    let files: std::collections::BTreeSet<_> = sent["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|part| part["type"] == "file")
        .filter_map(|part| part["path"].as_str())
        .collect();
    assert_eq!(
        files,
        std::collections::BTreeSet::from(["C:/fixture/first.txt", "C:/fixture/second.txt"])
    );
    assert!(PICKED_ATTACHMENT_FILES.with_borrow(Option::is_none));
}
#[cfg(windows)]
#[test]
fn original_composer_geometry_keeps_compact_controls_inside_narrow_cards() {
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    for width in [900., 1152., 1536.] {
        let app = crate::render_tests::conversation_fixture();
        let mut driver = crate::test_driver::Driver::with_size(Page(app), width, 720.);
        for _ in 0..4 {
            driver.frame();
        }
        let input = driver
            .node(Role::MultilineTextInput, assets::t("native.messageLabel"))
            .bounds()
            .unwrap();
        let send = driver
            .node(Role::Button, assets::t("composer.send"))
            .bounds()
            .unwrap();
        assert!(
            (send.width() - 32.).abs() < 1. && (send.height() - 32.).abs() < 1.,
            "{width}: {send:?}"
        );
        assert!(
            send.x0 >= input.x0 - 9. && send.x1 <= input.x1 + 9.,
            "{width}: {input:?} {send:?}"
        );
        assert!(send.y1 <= 720. && send.y0 >= input.y0);
        assert!(
            !driver
                .nodes()
                .iter()
                .any(|(_, node)| node.role() == Role::ComboBox),
            "Composer options use compact menu triggers"
        );
    }
}
#[cfg(windows)]
#[test]
fn a_new_conversation_centers_its_composer_and_keeps_the_project_below() {
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let mut app = crate::render_tests::conversation_fixture();
    app.selected.clear();
    app.product.thread = None;
    app.product.new_thread_open = true;
    app.product.cwd.clear();
    let mut driver = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    for _ in 0..4 {
        driver.frame();
    }
    let input = driver
        .node(Role::MultilineTextInput, assets::t("native.messageLabel"))
        .bounds()
        .unwrap();
    let project = driver
        .node(Role::Button, assets::t("composer.project"))
        .bounds()
        .unwrap();
    assert!(input.y0 > 100. && input.y1 < 500., "{input:?}");
    assert!(
        project.y0 > input.y1 && project.y1 < 600.,
        "{input:?} {project:?}"
    );
    assert_eq!(
        driver
            .nodes()
            .iter()
            .filter(|(_, node)| node.role() == Role::MultilineTextInput
                && node.label() == Some(assets::t("native.messageLabel")))
            .count(),
        1
    );
}
#[test]
fn questions_merge_current_choices_and_free_text_and_require_every_answer() {
    let mut questions = vec![Question {
        id: "q".into(),
        header: None,
        text: "choose".into(),
        choices: Vec::new(),
        multi_select: true,
        allow_free_text: true,
        optional: false,
    }];
    let mut selected =
        std::collections::BTreeMap::from([("q".into(), vec!["A".into(), "B".into()])]);
    let mut free = std::collections::HashMap::from([("q".into(), "  extra  ".into())]);
    assert_eq!(
        question_answers(&questions, &selected, &free, false).unwrap()["q"],
        ["A", "B", "extra"]
    );
    free.insert("q".into(), String::new());
    assert_eq!(
        question_answers(&questions, &selected, &free, false).unwrap()["q"],
        ["A", "B"]
    );
    selected.clear();
    assert!(question_answers(&questions, &selected, &free, false).is_none());
    questions[0].optional = true;
    assert!(
        question_answers(&questions, &selected, &free, false)
            .unwrap()
            .is_empty()
    );
    free.insert("q".into(), " notes ".into());
    assert_eq!(
        question_answers(&questions, &selected, &free, true).unwrap()["q"],
        [" notes "]
    );
    assert_eq!(
        question_answers(&questions, &selected, &free, false).unwrap()["q"],
        ["notes"]
    );
}
