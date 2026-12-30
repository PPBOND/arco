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
fn enter_after_focus_moves_to_the_context_button_keeps_the_side_draft() {
    let (mut app, mut wire) = fixture("en", false);
    app.0.open_side_chat();
    let mut d = Driver::with_size(app, 1440., 900.);
    d.click(Role::MultilineTextInput, assets::t("side.placeholder"));
    d.type_text("Unsent");
    let labels = words(&d.app.0.product.prefs);
    // A pointer press transfers focus before the editor handles Enter in the same frame.
    d.ctx.input.pointer = Some(crate::test_driver::center(
        &d.node(Role::Button, labels.live),
    ));
    d.ctx.input.pressed = true;
    d.ctx.input.down = true;
    d.key(cpui::Key::Enter);
    let panel = d.app.0.product.side_questions.panel.as_ref().unwrap();
    assert!(!panel.following);
    assert_eq!(panel.draft, "Unsent");
    assert!(panel.entries.is_empty());
    assert!(
        rpcs(&mut wire)
            .iter()
            .all(|(_, m, _)| *m != "threads.sideChat")
    );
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
    app.0
        .product
        .continuity
        .routes
        .insert(parent.clone(), crate::completions::Selection::new(target));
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

#[test]
fn side_drag_copies_across_blocks_and_turns_without_controls() {
    let (mut app, mut wire) = fixture("en", false);
    app.0.open_side_chat();
    for (q, a) in [
        ("First question", "First sentence.\n\n**Second** sentence."),
        ("Next question", "最后一句。"),
    ] {
        assert!(app.0.ask_side(q, None));
        let (id, _) = question(&mut wire);
        app.0.receive_reply(id, json!({"answer":a}));
    }
    let mut d = Driver::with_size(app, 1440., 900.);
    for _ in 0..6 {
        d.frame();
    }
    let first = visible_text(&d, "First sentence.").bounds().unwrap();
    let last = visible_text(&d, "最后一句。").bounds().unwrap();
    d.ctx.input.pointer = Some(((first.x0 + 0.1) as f32, ((first.y0 + first.y1) / 2.) as f32));
    (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
    d.frame();
    d.ctx.input.pointer = Some(((last.x1 - 0.1) as f32, ((last.y0 + last.y1) / 2.) as f32));
    d.frame();
    (d.ctx.input.released, d.ctx.input.down) = (true, false);
    d.frame();
    d.ctx.input.keys.push(cpui::Key::Copy);
    let copy = d.frame().clipboard.or_else(|| d.frame().clipboard);
    assert_eq!(
        copy.as_deref(),
        Some("First sentence.\nSecond sentence.\nNext question\n最后一句。")
    );
}

#[test]
fn side_long_answer_prepares_once_and_releases_blocks_on_close() {
    let (mut app, mut wire) = fixture("en", false);
    app.0.open_side_chat();
    assert!(app.0.ask_side("long", None));
    let (id, _) = question(&mut wire);
    let body = "**Detail** here.\n\n".repeat(180);
    app.0.receive_reply(id, json!({"answer":body}));
    assert!(
        app.0.product.side_questions.panel.as_ref().unwrap().entries[0]
            .blocks
            .is_none()
    );
    let mut d = Driver::with_size(app, 1400., 840.);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        d.frame();
        let entry = &d
            .app
            .0
            .product
            .side_questions
            .panel
            .as_ref()
            .unwrap()
            .entries[0];
        if let Some(blocks) = &entry.blocks {
            assert_eq!(blocks.len(), 180);
            assert!(entry.preparing.is_none());
            break;
        }
        assert!(std::time::Instant::now() < until);
    }
    d.app.0.close_side_chat();
    let entry = &d
        .app
        .0
        .product
        .side_questions
        .recent
        .back()
        .unwrap()
        .entries[0];
    assert!(entry.blocks.is_none() && entry.preparing.is_none());
}

#[test]
#[ignore = "large side history and reply timings"]
fn side_history_cost() {
    let (mut app, mut wire) = fixture("en", false);
    app.0.open_side_chat();
    let body =
        "## 结果\n\n**结论** 与 [来源](https://example.org)\n\n- 第一项\n- 第二项\n\n".repeat(220);
    assert!(body.len() <= ANSWER_BYTES);
    let mut received = Vec::new();
    for i in 0..ENTRIES_TO_KEEP {
        assert!(app.0.ask_side(&format!("question {i}"), None));
        let (id, _) = question(&mut wire);
        let reply = json!({"answer":body});
        let start = std::time::Instant::now();
        app.0.receive_reply(id, reply);
        received.push(start.elapsed().as_micros());
    }
    let mut restored = Vec::new();
    for _ in 0..9 {
        app.0.close_side_chat();
        let start = std::time::Instant::now();
        app.0.open_side_chat();
        restored.push(start.elapsed().as_micros());
        assert_eq!(
            app.0
                .product
                .side_questions
                .panel
                .as_ref()
                .unwrap()
                .entries
                .len(),
            ENTRIES_TO_KEEP
        );
    }
    received.sort_unstable();
    restored.sort_unstable();
    eprintln!(
        "side history {} bytes: median receive={}us restore={}us",
        body.len(),
        received[received.len() / 2],
        restored[4]
    );
    app.0.close_side_chat();
    let mut d = Driver::with_size(app, 1440., 900.);
    for eager in [true, false] {
        let mut ready = Vec::new();
        for _ in 0..7 {
            let start = std::time::Instant::now();
            if eager {
                // Reproduce the old restore pass with the same data, fonts and renderer.
                for entry in &mut d
                    .app
                    .0
                    .product
                    .side_questions
                    .recent
                    .back_mut()
                    .unwrap()
                    .entries
                {
                    if let Answer::Text(text) = &entry.state {
                        entry.blocks = Some(crate::document::markdown(text));
                    }
                }
            }
            d.app.0.open_side_chat();
            loop {
                d.frame();
                let panel = d.app.0.product.side_questions.panel.as_ref().unwrap();
                if panel.entries.last().unwrap().blocks.is_some() {
                    break;
                }
                assert!(start.elapsed().as_secs() < 5);
            }
            d.frame();
            ready.push(start.elapsed().as_micros());
            visible_text(&d, "第二项");
            d.app.0.close_side_chat();
            d.frame();
        }
        ready.sort_unstable();
        eprintln!("side history eager={eager} median visible={}us", ready[3]);
    }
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

#[test]
fn queue_follows_its_own_background_chat_and_pauses_after_failure() {
    let (Fixture(mut app), mut wire) = fixture("en", false);
    let parent = app.selected.clone();
    app.open_side_chat();
    assert!(app.ask_side("one", None));
    let (first, params) = question(&mut wire);
    app.product.side_questions.panel.as_mut().unwrap().following = false;
    assert!(app.ask_side("  exact two  ", None));
    assert!(app.side_command("/btw three", false));
    assert!(rpcs(&mut wire).is_empty());
    app.park_side_chat();
    app.receive_reply(first, json!({"answer":"ok"}));
    let (second, next) = question(&mut wire);
    assert_eq!(next["chatId"], params["chatId"]);
    assert_eq!(next["threadId"], parent);
    assert_eq!(next["question"], "  exact two  ");
    assert_eq!(next["follow"], false);
    assert_eq!(next["requireExisting"], true);
    app.reject_reply(second, "busy".into(), "unavailable".into());
    assert!(rpcs(&mut wire).is_empty());
    app.open_side_chat();
    app.close_side_chat();
    app.open_side_chat();
    let panel = app.product.side_questions.panel.as_ref().unwrap();
    assert!(panel.paused);
    assert_eq!(panel.queue.front().unwrap().text, "three");
    app.resume_side_queue();
    let (_, third) = question(&mut wire);
    assert_eq!(third["question"], "three");
    assert_ne!(third["chatId"], params["chatId"]);
}

#[test]
fn enter_in_the_side_editor_sends_then_queues_while_the_main_chat_runs() {
    let (mut app, mut wire) = fixture("en", false);
    app.0.open_side_chat();
    app.0.product.prefs["runningSendMode"] = json!("queue");
    let mut d = Driver::with_size(app, 1280., 800.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::MultilineTextInput, assets::t("side.placeholder"));
    d.type_text("first");
    assert_eq!(
        d.app.0.product.side_questions.panel.as_ref().unwrap().draft,
        "first"
    );
    d.key(cpui::Key::Enter);
    assert!(
        d.app
            .0
            .product
            .side_questions
            .panel
            .as_ref()
            .unwrap()
            .busy()
    );
    let (id, ask) = question(&mut wire);
    assert_eq!(ask["question"], "first");
    d.frame();
    d.type_text("second");
    assert_eq!(
        d.app.0.product.side_questions.panel.as_ref().unwrap().draft,
        "second"
    );
    d.key(cpui::Key::Enter);
    assert_eq!(
        d.app
            .0
            .product
            .side_questions
            .panel
            .as_ref()
            .unwrap()
            .queue
            .len(),
        1
    );
    assert!(rpcs(&mut wire).is_empty());
    d.app.0.receive_reply(id, json!({"answer":"ok"}));
    let (_, ask) = question(&mut wire);
    assert_eq!(ask["question"], "second");
}

#[test]
fn busy_side_enter_uses_the_main_preference_and_modifier() {
    for (mode, alternate, steer) in [
        ("steer", false, true),
        ("queue", true, true),
        ("steer", true, false),
    ] {
        let (mut app, mut wire) = fixture("zh", false);
        app.0.product.prefs["runningSendMode"] = json!(mode);
        app.0.open_side_chat();
        assert!(app.0.ask_side("first", None));
        let (id, _) = question(&mut wire);
        let mut d = Driver::with_size(app, 1280., 800.);
        for _ in 0..4 {
            d.frame();
        }
        d.click(Role::MultilineTextInput, assets::t("side.placeholder"));
        d.type_text("next");
        rpcs(&mut wire);
        d.ctx.input.command = alternate;
        d.key(cpui::Key::Enter);
        if steer {
            let calls = rpcs(&mut wire);
            let [(_, "threads.controlSideChat", p)] = calls.as_slice() else {
                panic!("{calls:?}")
            };
            assert_eq!(p["action"], "steer");
            assert_eq!(p["text"], "next");
        } else {
            assert!(rpcs(&mut wire).is_empty());
            d.app.0.receive_reply(id, json!({"answer":"ok"}));
            assert_eq!(question(&mut wire).1["question"], "next");
        }
    }
}

#[test]
fn steer_and_stop_are_bound_to_the_side_question() {
    let (Fixture(mut app), mut wire) = fixture("zh", false);
    app.open_side_chat();
    assert!(app.ask_side("first", None));
    let (id, ask) = question(&mut wire);
    assert!(app.ask_side("later", None));
    app.product.side_questions.panel.as_mut().unwrap().draft = "  focus  ".into();
    app.control_side(SideAction::Steer);
    let calls = rpcs(&mut wire);
    let [(receipt, "threads.controlSideChat", steer)] = calls.as_slice() else {
        panic!()
    };
    for key in ["chatId", "threadId", "questionId"] {
        assert_eq!(steer[key], ask[key]);
    }
    assert_eq!(steer["action"], "steer");
    assert_eq!(steer["text"], "  focus  ");
    app.receive_reply(*receipt, json!({}));
    let panel = app.product.side_questions.panel.as_ref().unwrap();
    assert!(panel.draft.is_empty());
    assert_eq!(panel.entries[0].guidance, ["  focus  "]);
    app.control_side(SideAction::Stop);
    let calls = rpcs(&mut wire);
    let [(receipt, "threads.controlSideChat", stop)] = calls.as_slice() else {
        panic!()
    };
    assert_eq!(stop["action"], "interrupt");
    app.receive_reply(*receipt, json!({}));
    app.reject_reply(id, "busy".into(), arco_proto::rpc::SIDE_INTERRUPTED.into());
    let panel = app.product.side_questions.panel.as_ref().unwrap();
    assert!(panel.paused && matches!(panel.entries[0].state, Answer::Cancelled));
    assert!(rpcs(&mut wire).is_empty());
    app.resume_side_queue();
    let (_, next) = question(&mut wire);
    assert_eq!(next["chatId"], ask["chatId"]);
    assert_eq!(next["question"], "later");
}

#[test]
fn magpie_stop_and_send_requires_cancellation_and_preserves_queued_text() {
    for interrupted in [true, false] {
        let (Fixture(mut app), mut wire) = fixture("en", false);
        let agent = &mut app.product.agents[0];
        agent.kind = AgentKind::Acp;
        agent.id = "magpie".into();
        agent.capabilities.side_question = true;
        app.product.thread.as_mut().unwrap().agent_id = agent.id.clone();
        app.open_side_chat();
        assert!(app.ask_side("first", None));
        let (id, ask) = question(&mut wire);
        assert!(app.ask_side("replacement", None));
        assert!(app.ask_side("later", None));
        app.product.side_questions.panel.as_mut().unwrap().draft = "unsent".into();
        app.control_side(SideAction::StopAndSend);
        let calls = rpcs(&mut wire);
        let [(receipt, "threads.controlSideChat", stop)] = calls.as_slice() else {
            panic!()
        };
        assert_eq!(stop["action"], "interrupt");
        if interrupted {
            app.reject_reply(id, "busy".into(), arco_proto::rpc::SIDE_INTERRUPTED.into());
            let (_, next) = question(&mut wire);
            assert_eq!(next["chatId"], ask["chatId"]);
            assert_eq!(next["question"], "replacement");
        } else {
            app.side_link_lost();
            app.receive_reply(id, json!({"answer":"too late"}));
            assert_eq!(
                app.product.side_questions.panel.as_ref().unwrap().draft,
                "unsent"
            );
        }
        app.receive_reply(*receipt, json!({}));
        assert!(rpcs(&mut wire).is_empty());
        let panel = app.product.side_questions.panel.as_ref().unwrap();
        assert!(panel.paused);
        assert_eq!(panel.queue.len(), if interrupted { 1 } else { 2 });
    }
}

#[test]
fn busy_side_toolbar_fits_a_narrow_panel() {
    let (mut app, mut wire) = fixture("zh", false);
    app.0.open_side_chat();
    assert!(app.0.ask_side("先分析主会话的最新变化", None));
    question(&mut wire);
    for _ in 0..QUEUE_LIMIT {
        assert!(app.0.ask_side("再检查边界情况", None));
    }
    assert!(!app.0.ask_side("over capacity", None));
    app.0.status.clear();
    app.0.product.side_questions.panel.as_mut().unwrap().draft = "重点看写放大".into();
    let mut d = Driver::with_size(app, 780., 800.);
    for _ in 0..5 {
        d.frame();
    }
    crate::render_tests::save(&d.r, "side-controls");
    in_view(&visible_text(&d, "再检查边界情况"), 780., 800.);
}
