use super::*;

#[test]
fn temporary_navigation_restores_unsent_side_text_only_for_its_thread() {
    let (Fixture(mut app), mut wire) = fixture("en", false);
    let parent = app.selected.clone();
    let original = "   draft\n保留原文  ";
    app.open_side_chat();
    app.product.side_questions.panel.as_mut().unwrap().draft = original.into();
    app.show_workspace_at("files", "C:/workspace".into());
    assert!(!app.side_open());
    app.open_side_chat();
    assert_eq!(
        app.product.side_questions.panel.as_ref().unwrap().draft,
        original
    );
    app.open("codex:another".into());
    app.open_side_chat();
    assert!(
        app.product
            .side_questions
            .panel
            .as_ref()
            .unwrap()
            .draft
            .is_empty()
    );
    app.open(parent);
    app.open_side_chat();
    let restored = app.product.side_questions.panel.as_ref().unwrap();
    assert_eq!(restored.draft, original);
    assert!(restored.entries.is_empty() && !restored.requested && restored.inference.inherits());
    app.clear_side_chat();
    app.close_side_chat();
    app.open_side_chat();
    assert!(
        app.product
            .side_questions
            .panel
            .as_ref()
            .unwrap()
            .draft
            .is_empty()
    );
    assert!(
        !rpcs(&mut wire)
            .iter()
            .any(|(_, method, _)| *method == "threads.sideChat")
    );
}

#[test]
fn retry_after_local_rejection_can_open_a_fork_but_never_replaces_a_live_one() {
    let (Fixture(mut app), mut wire) = fixture("en", false);
    app.open_side_chat();
    assert!(app.ask_side("first", None));
    let (id, first) = question(&mut wire);
    app.update_model(Update::SideChatOpenDeferred(id));
    assert!(!app.product.side_questions.panel.as_ref().unwrap().requested);
    assert!(app.ask_side("first", Some(id)));
    let (retry, params) = question(&mut wire);
    assert_eq!(params["chatId"], first["chatId"]);
    assert_eq!(params["requireExisting"], false);
    app.receive_reply(retry, json!({"answer":"ok"}));
    app.update_model(Update::SideChatOpenDeferred(id));
    assert!(app.ask_side("second", None));
    let (next, follow) = question(&mut wire);
    assert_eq!(follow["requireExisting"], true);
    app.update_model(Update::SideChatRejected(
        next,
        "busy".into(),
        "retry later".into(),
    ));
    assert!(app.ask_side("second", Some(next)));
    assert_eq!(question(&mut wire).1["requireExisting"], true);
}

#[test]
fn main_enter_and_send_button_route_native_btw_only_through_side_chat() {
    for enter in [true, false] {
        let (mut app, mut wire) = fixture("en", false);
        app.0.product.commands = serde_json::from_value(json!([
            {"name":"/btw","description":"Agent-advertised command"},
            {"name":"help","description":"Unrelated native command"},
        ]))
        .unwrap();
        let parent = app.0.selected.clone();
        let mut driver = Driver::with_size(app, 1440., 900.);
        let main = assets::t("native.messageLabel");
        driver.click(Role::MultilineTextInput, main);
        driver.type_text("  /btw-more is ordinary text");
        assert!(!driver.nodes().iter().any(|(_, node)| {
            node.role() == Role::Button && node.label() == Some(assets::t("side.ask"))
        }));
        driver.key(cpui::Key::SelectAll);
        driver.type_text("\u{2003}/BtW  question from main  ");
        if enter {
            driver.key(cpui::Key::Enter);
        } else {
            driver.click(Role::Button, assets::t("side.ask"));
        }
        let (_, sent) = question(&mut wire);
        assert_eq!(sent["threadId"], parent);
        assert_eq!(sent["question"], "question from main");
        assert!(driver.app.0.side_open());
        assert!(
            driver
                .app
                .0
                .drafts
                .get(&parent)
                .is_none_or(String::is_empty)
        );
    }
}

#[test]
fn enter_on_exact_btw_opens_the_panel_without_creating_a_side_turn() {
    let (app, mut wire) = fixture("en", false);
    let mut driver = Driver::with_size(app, 1440., 900.);
    driver.click(Role::MultilineTextInput, assets::t("native.messageLabel"));
    driver.type_text("/btw");
    driver.key(cpui::Key::Enter);
    assert!(driver.app.0.side_open());
    assert!(rpcs(&mut wire).into_iter().all(|(_, method, _)| !matches!(
        method,
        "threads.start" | "threads.send" | "threads.sideChat" | "threads.sideQuestion"
    )));
}

#[test]
fn composer_keeps_unsupported_native_btw_and_old_codex_drafts() {
    for old_codex in [true, false] {
        let (mut app, mut wire) = fixture("en", false);
        let agent = &mut app.0.product.agents[0];
        if old_codex {
            agent.version = Some("0.177.3".into());
        } else {
            agent.kind = AgentKind::Acp;
        }
        app.0.product.commands = serde_json::from_value(json!([{"name":"btw"}])).unwrap();
        let mut driver = Driver::with_size(app, 1440., 900.);
        driver.click(Role::MultilineTextInput, assets::t("native.messageLabel"));
        driver.type_text("/BTW keep the draft");
        driver.key(cpui::Key::Enter);
        let labels = words(&driver.app.0.product.prefs);
        assert_eq!(
            driver.app.0.drafts[&driver.app.0.selected],
            "/BTW keep the draft"
        );
        assert!(driver.app.0.side_open());
        driver.frame();
        visible_text(
            &driver,
            if old_codex {
                labels.codex_version
            } else {
                labels.conflict
            },
        );
        assert!(!rpcs(&mut wire).iter().any(|(_, method, _)| matches!(
            *method,
            "threads.send" | "threads.start" | "threads.sideChat" | "threads.sideQuestion"
        )));
    }
}

#[test]
fn side_composer_cannot_send_while_a_model_switch_awaits_confirmation() {
    let (mut app, mut wire) = fixture("en", false);
    app.0.open_side_chat();
    let parent = app.0.selected.clone();
    let target = serde_json::from_value(json!({"agentId":"claude","optionId":"model",
            "model":"opus","label":"Opus","account":"Work","version":"fixture"}))
    .unwrap();
    app.0.product.continuity.routes.insert(
        parent.clone(),
        crate::completions::Selection::new(target, 0, String::new()),
    );
    let mut driver = Driver::with_size(app, 1440., 900.);
    driver.click(Role::MultilineTextInput, assets::t("side.placeholder"));
    driver.type_text("Wait for the current selection");
    driver.key(cpui::Key::Enter);
    let ask = driver.node(Role::Button, assets::t("side.ask"));
    // The empty main composer does not expose an Ask action.
    assert!(ask.is_disabled());
    driver.click_node(&ask);
    let panel = driver.app.0.product.side_questions.panel.as_ref().unwrap();
    assert_eq!(panel.draft, "Wait for the current selection");
    assert!(panel.entries.is_empty());
    assert!(driver.app.0.product.continuity.routes.contains_key(&parent));
    assert!(!rpcs(&mut wire).iter().any(|(_, method, _)| matches!(
        *method,
        "threads.send" | "threads.sideChat" | "conversations.submit"
    )));
}

#[test]
fn fixed_side_context_survives_retry_and_resumes_live_on_the_same_chat() {
    let (mut app, mut wire) = fixture("en", false);
    app.0.open_side_chat();
    app.0.ask_side("First question", None);
    let (first, opened) = question(&mut wire);
    app.0.receive_reply(first, json!({"answer":"First answer"}));
    let mut driver = Driver::with_size(app, 1440., 900.);
    let labels = words(&driver.app.0.product.prefs);
    driver.click(Role::Button, labels.live);
    assert_eq!(opened["follow"], true);
    driver.app.0.timeline.set(arco_proto::Item {
        id: "latest-progress".into(),
        ordinal: 20,
        ts: None,
        turn_id: None,
        kind: arco_proto::ItemKind::AgentMessage {
            text: "A newer main answer".into(),
            streaming: false,
        },
    });
    driver.app.0.ask_side("Fixed question", None);
    let (fixed, params) = question(&mut wire);
    assert_eq!(params["follow"], false);
    assert_eq!(params["chatId"], opened["chatId"]);
    assert_eq!(params["requireExisting"], true);
    driver.app.0.update_model(Update::SideChatRejected(
        fixed,
        "busy".into(),
        "Retryable fixture error".into(),
    ));
    driver.frame();
    assert!(
        !driver
            .app
            .0
            .product
            .side_questions
            .panel
            .as_ref()
            .unwrap()
            .following
    );
    driver.click(Role::Button, assets::t("common.retry"));
    let (retry, params) = question(&mut wire);
    assert_eq!(params["follow"], false);
    assert_eq!(params["chatId"], opened["chatId"]);
    assert_eq!(params["question"], "Fixed question");
    driver
        .app
        .0
        .receive_reply(retry, json!({"answer":"Fixed answer"}));
    assert!(!params.to_string().contains("A newer main answer"));
    follow_again(&mut driver, &mut wire, &opened, labels);
}

fn follow_again(
    driver: &mut Driver<Fixture>,
    wire: &mut UnboundedReceiver<Command>,
    opened: &Value,
    labels: &Words,
) {
    driver.frame();
    driver.click(Role::Button, labels.fixed);
    driver.app.0.ask_side("Follow again", None);
    let (follow, params) = question(wire);
    assert_eq!(params["follow"], true);
    assert_eq!(params["chatId"], opened["chatId"]);
    driver
        .app
        .0
        .receive_reply(follow, json!({"answer":"Live answer"}));
    let panel = driver.app.0.product.side_questions.panel.as_ref().unwrap();
    assert!(panel.following);
    assert_eq!(panel.entries.len(), 3);
    assert!(
        panel
            .entries
            .iter()
            .all(|e| !e.question.contains("A newer main answer"))
    );
}

#[test]
fn a_lost_fixed_context_requires_an_explicit_new_chat_and_archives_the_old_text() {
    for disconnect in [true, false] {
        let (mut app, mut wire) = fixture("en", false);
        app.0.open_side_chat();
        app.0
            .product
            .side_questions
            .panel
            .as_mut()
            .unwrap()
            .following = false;
        app.0.ask_side("An original fixed question", None);
        let (id, first) = question(&mut wire);
        app.0
            .receive_reply(id, json!({"answer":"Original fixed answer"}));
        assert_eq!(first["follow"], false);
        if disconnect {
            app.0
                .update_model(Update::Disconnected("fixture offline".into()));
            app.0.product.connected = true;
        } else {
            app.0.ask_side("Uncertain continuation", None);
            let (id, _) = question(&mut wire);
            app.0.update_model(Update::SideChatRejected(
                id,
                "history_changed".into(),
                "fixture context lost".into(),
            ));
        }
        let panel = app.0.product.side_questions.panel.as_ref().unwrap();
        assert!(
            matches!(&panel.entries[0].state,Answer::Text(answer) if answer=="Original fixed answer")
        );
        assert!(panel.ended);
        assert!(panel.entries.iter().all(|entry| entry.archived));
        let failed = if disconnect {
            ""
        } else {
            "Uncertain continuation"
        };
        verify_lost_context(app, &mut wire, failed);
        let (_, new) = question(&mut wire);
        assert_ne!(new["chatId"], first["chatId"]);
        assert_eq!(new["requireExisting"], false);
        assert_eq!(new["follow"], false);
        assert_eq!(new["question"], "A new fixed question");
    }
}

fn verify_lost_context(
    mut app: Fixture,
    wire: &mut tokio::sync::mpsc::UnboundedReceiver<crate::backend::Command>,
    failed: &str,
) {
    assert!(!app.0.ask_side("Must wait for a new chat", None));
    assert!(rpcs(wire).is_empty());
    let mut driver = Driver::with_size(app, 1440., 900.);
    let labels = words(&driver.app.0.product.prefs);
    visible_text(&driver, labels.ended);
    visible_text(&driver, labels.archive);
    // The ended chat hides its composer, so no send control is left to try.
    let ask = assets::t("side.ask");
    assert!(
        !driver
            .nodes()
            .iter()
            .any(|(_, node)| node.role() == Role::Button && node.label() == Some(ask))
    );
    driver.click(Role::Button, labels.restart);
    driver.frame();
    visible_text(&driver, labels.archive);
    visible_text(&driver, "Original fixed answer");
    let panel = driver.app.0.product.side_questions.panel.as_ref().unwrap();
    assert_eq!(panel.draft, failed);
    assert!(!panel.ended && !panel.requested);
    let requests = rpcs(wire);
    assert!(
        requests
            .iter()
            .all(|(_, method, _)| *method != "threads.sideChat")
    );
    assert!(driver.app.0.ask_side("A new fixed question", None));
}

#[test]
fn the_question_that_ends_a_chat_returns_once_as_a_draft() {
    let (Fixture(mut app), mut wire) = fixture("en", false);
    let reopen = |app: &mut Conversation| {
        app.show_workspace_at("files", "C:/workspace".into());
        assert!(!app.side_open());
        app.open_side_chat();
    };
    app.open_side_chat();
    assert!(app.ask_side("Lost with the chat", None));
    let (id, _) = question(&mut wire);
    app.update_model(Update::SideChatRejected(
        id,
        "history_changed".into(),
        "fixture context lost".into(),
    ));
    assert!(app.product.side_questions.panel.as_ref().unwrap().ended);
    reopen(&mut app);
    let panel = app.product.side_questions.panel.as_mut().unwrap();
    assert!(!panel.ended && !panel.requested);
    assert_eq!(panel.draft, "Lost with the chat");
    assert!(
        rpcs(&mut wire)
            .iter()
            .all(|(_, method, _)| *method != "threads.sideChat")
    );
    // A cleared draft stays cleared, and a retryable failure never fills it.
    panel.draft.clear();
    reopen(&mut app);
    assert!(app.ask_side("Busy question", None));
    let (id, _) = question(&mut wire);
    app.update_model(Update::SideChatRejected(
        id,
        "busy".into(),
        "fixture busy".into(),
    ));
    assert!(!app.product.side_questions.panel.as_ref().unwrap().ended);
    reopen(&mut app);
    assert!(
        app.product
            .side_questions
            .panel
            .as_ref()
            .unwrap()
            .draft
            .is_empty()
    );
}

#[test]
fn a_draft_typed_while_waiting_survives_the_end_of_the_chat() {
    for (disconnect, typed, expected) in [
        (false, "Draft B", "Draft B"),
        (true, "Draft B", "Draft B"),
        (true, "", "Question A"),
    ] {
        let (Fixture(mut app), mut wire) = fixture("en", false);
        app.open_side_chat();
        assert!(app.ask_side("Question A", None));
        let (id, _) = question(&mut wire);
        app.product.side_questions.panel.as_mut().unwrap().draft = typed.into();
        if disconnect {
            app.update_model(Update::Disconnected("fixture offline".into()));
            app.product.connected = true;
        } else {
            app.update_model(Update::SideChatRejected(
                id,
                "history_changed".into(),
                "fixture context lost".into(),
            ));
        }
        assert!(app.product.side_questions.panel.as_ref().unwrap().ended);
        app.restart_side_chat();
        let panel = app.product.side_questions.panel.as_ref().unwrap();
        assert!(!panel.ended);
        assert_eq!(panel.draft, expected, "disconnect={disconnect}");
        assert!(
            rpcs(&mut wire)
                .iter()
                .all(|(_, method, _)| *method != "threads.sideChat")
        );
    }
}

#[test]
#[ignore = "offscreen side chat timings"]
fn side_chat_frame_performance() {
    let (mut app, mut wire) = fixture("en", false);
    for ordinal in 4..1004 {
        app.0.timeline.set(arco_proto::Item {
            id: format!("perf-{ordinal}"),
            ordinal,
            ts: None,
            turn_id: None,
            kind: arco_proto::ItemKind::AgentMessage {
                text: format!("Main context at row **{ordinal}**"),
                streaming: false,
            },
        });
    }
    let mut driver = Driver::with_size(app, 1440., 900.);
    let sample = |driver: &mut Driver<Fixture>| {
        for _ in 0..12 {
            driver.frame();
        }
        let mut micros = Vec::new();
        for _ in 0..40 {
            let start = std::time::Instant::now();
            driver.frame();
            micros.push(start.elapsed().as_micros());
        }
        micros.sort_unstable();
        (micros[20], micros[37])
    };
    let unopened = sample(&mut driver);
    driver.app.0.open_side_chat();
    for index in 0..ENTRIES_TO_KEEP {
        driver
            .app
            .0
            .ask_side(&format!("Side question {index}"), None);
        let (id, _) = question(&mut wire);
        driver
            .app
            .0
            .receive_reply(id, json!({"answer":"## Side answer\n\n**Markdown** reply"}));
    }
    let open = sample(&mut driver);
    driver.app.0.close_side_chat();
    let closed = sample(&mut driver);
    assert!(!driver.app.0.side_open());
    assert!(
        driver
            .app
            .0
            .product
            .side_questions
            .recent
            .iter()
            .flat_map(|chat| &chat.entries)
            .all(|entry| entry.blocks.is_none())
    );
    eprintln!("BTW frame p50/p95 us unopened={unopened:?} open={open:?} closed={closed:?}");
}

/// At 900 x 600 with the default sidebar and the SSH terminal at its tallest, the stacked side
/// chat is about 101 pixels tall. An ended chat still shows its restart there.
#[test]
fn an_ended_chat_keeps_restart_in_view_in_a_short_panel() {
    use cpui::App;
    struct Short(Conversation);
    impl App for Short {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            ui.column()
                .w_fill()
                .h(101.)
                .children(|ui| self.0.side_ui(ui, false));
        }
    }
    let (Fixture(mut app), mut wire) = fixture("en", false);
    app.open_side_chat();
    app.ask_side("Uncertain continuation", None);
    let (id, _) = question(&mut wire);
    app.update_model(Update::SideChatRejected(
        id,
        "history_changed".into(),
        "fixture context lost".into(),
    ));
    assert!(app.product.side_questions.panel.as_ref().unwrap().ended);
    let labels = words(&app.product.prefs);
    let mut driver = Driver::with_size(Short(app), 644., 600.);
    for _ in 0..4 {
        driver.frame();
    }
    let restart = driver.node(Role::Button, labels.restart).bounds().unwrap();
    assert!(restart.y0 >= 48. && restart.y1 <= 101., "{restart:?}");
    driver.click(Role::Button, labels.restart);
    driver.frame();
    let panel = driver.app.0.product.side_questions.panel.as_ref().unwrap();
    assert!(!panel.ended && !panel.requested);
    assert_eq!(panel.draft, "Uncertain continuation");
    assert!(
        rpcs(&mut wire)
            .iter()
            .all(|(_, method, _)| *method != "threads.sideChat")
    );
}
