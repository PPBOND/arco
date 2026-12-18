use super::*;

#[test]
fn right_click_copy_matches_keyboard_across_chinese_paragraphs() {
    use cpui::accesskit::Role;
    let mut app = loaded(&[item(
        1,
        1,
        ItemKind::AgentMessage {
            text: "第一段内容从这里开始。\n\n第二段内容到这里结束。".into(),
            streaming: false,
        },
    )]);
    app.product.prefs["language"] = json!("zh");
    let mut d = crate::test_driver::Driver::with_size(Page(app), 1000., 720.);
    for _ in 0..8 {
        d.frame();
    }
    let bounds = |needle: &str| {
        d.nodes()
            .into_iter()
            .find(|(_, n)| n.value().is_some_and(|v| v.contains(needle)))
            .unwrap()
            .1
            .bounds()
            .unwrap()
    };
    let a = bounds("第一段");
    let b = bounds("第二段");
    d.ctx.input.pointer = Some((a.x0 as f32 + 1., a.y0 as f32 + 8.));
    d.ctx.input.pressed = true;
    d.ctx.input.down = true;
    d.frame();
    d.ctx.input.pointer = Some((b.x0 as f32 + 120., b.y0 as f32 + 8.));
    d.frame();
    d.ctx.input.down = false;
    d.ctx.input.released = true;
    d.frame();
    d.ctx.input.keys.push(cpui::Key::Copy);
    let keyboard = d
        .frame()
        .clipboard
        .or(d.frame().clipboard)
        .expect("keyboard copy");
    assert!(
        keyboard.contains("第一段") && keyboard.contains("第二段"),
        "{keyboard}"
    );
    d.ctx.input.pointer = Some((b.x0 as f32 + 36., b.y0 as f32 + 8.));
    d.ctx.input.secondary = true;
    for _ in 0..6 {
        std::thread::sleep(std::time::Duration::from_millis(40));
        d.frame();
    }
    let button = d.node(Role::MenuItem, "拷贝");
    assert!(!button.is_disabled());
    crate::render_tests::save(&d.r, "copy-selection");
    let mut out = d.click_at(crate::test_driver::center(&button));
    for _ in 0..6 {
        if out.clipboard.is_some() {
            break;
        }
        out = d.frame();
    }
    assert_eq!(out.clipboard.as_deref(), Some(keyboard.as_str()));
}

/// The frames the optimizations must leave identical: the tail, wheel positions up through the
/// history and back, the middle of a glide, page steps, a rail jump, the jump back, an opened
/// conversation and a finished stream. Deterministic: the frame clock is fixed.
#[test]
#[ignore]
fn perf_snapshots() {
    let size = sizes().into_iter().min().unwrap_or(3_000);
    let items = conversation_items(size, "tail-marker-snap");
    let mut bench = Bench::new(loaded(&items), true);
    bench.settle(30, None);
    bench.decode_images();
    bench.snapshot("tail");
    let mut ignored = Samples::default();
    for (step, frames) in [(1, 7), (2, 40), (3, 80), (4, 120)] {
        bench.wheel(-60., frames, &mut ignored);
        bench.snapshot(&format!("wheel-up-{step}-glide"));
        bench.settle(60, None);
        bench.decode_images();
        bench.snapshot(&format!("wheel-up-{step}"));
    }
    bench.wheel(60., 90, &mut ignored);
    bench.settle(60, None);
    bench.decode_images();
    bench.snapshot("wheel-down");
    bench.ctx.input.pointer = Some(bench.chat_center());
    for step in 0..6 {
        bench.ctx.input.scroll = -HEIGHT * 0.875;
        bench.ctx.input.scroll_notches = false;
        bench.settle(120, None);
        if step % 2 == 1 {
            bench.decode_images();
            bench.snapshot(&format!("page-up-{step}"));
        }
    }
    let ordinal = items[items.len() / 3].ordinal;
    bench.conversation().restore = Some((ordinal, 0, 0.));
    bench.settle(120, None);
    bench.decode_images();
    bench.snapshot("rail-jump");
    bench.wheel(-60., 30, &mut ignored);
    prepare_snapshots(&mut bench, &items);
    bench.conversation().arrivals.clear();
    bench.settle(60, None);
    bench.snapshot("stream-finished");
    for (name, motion) in [("open", true), ("open-still", false)] {
        let mut bench = Bench::new(loaded(&items[items.len() - 50..]), motion);
        bench.settle(30, None);
        bench.decode_images();
        bench.snapshot(name);
    }
}

fn prepare_snapshots(
    bench: &mut crate::conversation_perf_tests::Bench,
    items: &[arco_proto::Item],
) {
    bench.settle(60, None);
    bench.decode_images();
    bench.snapshot("rail-jump-wheel");
    let label = assets::text(&prefs(), "thread.jumpLatest");
    let jump = bench
        .ctx
        .accessibility()
        .nodes
        .iter()
        .find(|(_, n)| {
            n.role() == cpui::accesskit::Role::Button && n.label() == Some(label.as_str())
        })
        .and_then(|(_, n)| n.bounds())
        .expect("jump to latest");
    bench.ctx.input.pointer = Some((
        ((jump.x0 + jump.x1) / 2.) as f32,
        ((jump.y0 + jump.y1) / 2.) as f32,
    ));
    (bench.ctx.input.pressed, bench.ctx.input.down) = (true, true);
    bench.frame();
    (bench.ctx.input.released, bench.ctx.input.down) = (true, false);
    bench.settle(120, None);
    bench.ctx.input.pointer = Some(bench.chat_center());
    bench.settle(30, None);
    bench.snapshot("jump-latest");
    let ordinal = items.len() as u64;
    let id = format!("perf-{ordinal}");
    bench.conversation().timeline.set(item(
        ordinal,
        usize::MAX / 2,
        ItemKind::AgentMessage {
            text: String::new(),
            streaming: true,
        },
    ));
    let chunks = stream_chunks();
    let mut text = String::new();
    for chunk in chunks.iter().take(160) {
        bench.conversation().timeline.delta(&id, chunk);
        text.push_str(chunk);
        bench.frame();
    }
    bench.conversation().timeline.set(item(
        ordinal,
        usize::MAX / 2,
        ItemKind::AgentMessage {
            text,
            streaming: false,
        },
    ));
}

pub(super) fn select_answer() -> (Bench, cpui::accesskit::Rect) {
    let items = conversation_items(40, "tail-marker-selection");
    let mut bench = Bench::new(loaded(&items), false);
    bench.settle(30, None);
    let lines: Vec<(f32, f32, f32)> = bench
        .ctx
        .accessibility()
        .nodes
        .iter()
        .filter(|(_, n)| {
            n.value()
                .is_some_and(|v| LATIN.iter().chain(&CJK).any(|s| v.contains(s)))
        })
        .filter_map(|(_, n)| n.bounds())
        .filter(|b| b.y0 > 60. && b.y1 < f64::from(HEIGHT) - 160. && b.width() > 200.)
        .map(|b| (b.x0 as f32, b.y0 as f32, b.y1 as f32))
        .collect();
    let dialog = |bench: &Bench| {
        bench
            .ctx
            .accessibility()
            .nodes
            .iter()
            .find(|(_, n)| n.role() == cpui::accesskit::Role::Dialog)
            .and_then(|(_, n)| n.bounds())
    };
    let mut shown = None;
    for (x, top, _) in lines.into_iter().take(8) {
        let y = top + 8.;
        bench.ctx.input.pointer = Some((x + 4., y));
        bench.ctx.input.pressed = true;
        bench.ctx.input.down = true;
        bench.frame();
        bench.ctx.input.pressed = false;
        for step in 1..=6 {
            bench.ctx.input.pointer = Some((x + 4. + step as f32 * 30., y));
            bench.frame();
        }
        bench.ctx.input.down = false;
        bench.ctx.input.released = true;
        bench.frame();
        bench.ctx.input.released = false;
        bench.settle(30, None);
        if let Some(bounds) = dialog(&bench) {
            shown = Some(bounds);
            break;
        }
    }
    let bounds = shown.expect("selecting answer text shows its actions");
    (bench, bounds)
}

#[test]
fn selection_actions_follow_cancellation_and_still_accept_clicks() {
    fn click(bench: &mut Bench, x: f32, y: f32) {
        bench.ctx.input.pointer = Some((x, y));
        bench.frame();
        bench.ctx.input.pressed = true;
        bench.ctx.input.down = true;
        bench.frame();
        bench.ctx.input.pressed = false;
        bench.frame();
        bench.ctx.input.down = false;
        bench.ctx.input.released = true;
        bench.frame();
        bench.ctx.input.released = false;
        bench.settle(12, None);
    }
    for event in ["click", "escape", "scroll", "switch", "quote", "reply"] {
        let (mut bench, bounds) = select_answer();
        let x = (bounds.x0 + bounds.width() * 0.5) as f32;
        let y = (bounds.y0 + bounds.height() * 0.5) as f32;
        match event {
            "click" => click(&mut bench, x, y + 32.),
            "escape" => bench.ctx.input.keys.push(cpui::Key::Escape),
            "scroll" => bench.ctx.input.scroll = 60.,
            "switch" => bench.reopen(),
            "quote" => click(&mut bench, x - bounds.width() as f32 / 4., y),
            "reply" => click(&mut bench, x + bounds.width() as f32 / 4., y),
            _ => unreachable!(),
        }
        bench.frame();
        bench.ctx.input.scroll = 0.;
        bench.settle(12, None);
        let app = bench.conversation();
        assert_eq!(app.product.composer.reply_open, event == "reply", "{event}");
        assert_eq!(
            app.drafts
                .get(&app.selected)
                .is_some_and(|d| d.starts_with("> ")),
            event == "quote",
            "{event}"
        );
        if event != "reply" {
            assert!(
                !bench
                    .ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .any(|(_, n)| n.role() == cpui::accesskit::Role::Dialog),
                "{event}"
            );
        }
    }
}

/// Selecting part of an answer shows the quote and reply actions in a popover as narrow as its
/// two buttons, as in the original; with `ARCO_SNAPSHOT_DIR` it writes the frame.
#[test]
#[ignore]
fn snapshot_selection_actions() {
    let (bench, bounds) = select_answer();
    bench.snapshot("selection-actions");
    println!(
        "selection actions {:.0}x{:.0}",
        bounds.width(),
        bounds.height()
    );
    assert!(
        (90.0..170.0).contains(&bounds.width()),
        "{}",
        bounds.width()
    );
    assert!(
        (30.0..40.0).contains(&bounds.height()),
        "{}",
        bounds.height()
    );
}

#[test]
fn answered_questions_render_as_readable_history() {
    let question = "这套工具支持 Windows、macOS 和 Linux。你希望如何安装？";
    let answer = "先预演迁移，再共享个人技能，保留各端特例。";
    let data = serde_json::json!([{
        "questionItemId": r#"["request_user_input_async","call_history",0]"#,
        "question":question, "answer":answer
    }]);
    let envelope =
        format!("<send_user_message_question_reply>\n{data}\n</send_user_message_question_reply>");
    let message = item(
        1,
        1,
        ItemKind::UserMessage {
            content: vec![ContentBlock::Text {
                text: envelope.clone(),
            }],
        },
    );
    let reply = item(2, 1, ItemKind::AgentMessage {
        text: "已完成优化。**Codex、Claude Code、agy 现在共用一套个人技能库**，三个客户端均已识别全部 91 个技能。\n\n**一、提示词优化效果**\n\n| 优化对象 | 优化前 | 优化后 | 降幅 |\n| --- | ---: | ---: | ---: |\n| 91 个个人技能描述 | 7,334 | 1,528 | 79% |\n| 91 个个人技能入口 | 223,357 | 93,068 | 58% |\n| 36 个工程仓库技能入口 | 77,462 | 20,313 | 74% |\n| Codex 全局提示词 | 1,288 | 626 | 51% |\n\n迁移完成后，仍可在各客户端单独配置例外。".into(),streaming:false
    });
    for (width, dark, name) in [
        (1152., false, "chat-light"),
        (1152., true, "chat-dark"),
        (390., false, "chat-narrow"),
    ] {
        let mut app = loaded(&[message.clone(), reply.clone()]);
        app.product.prefs = json!({"language":"zh","theme":if dark{"dark"}else{"light"},"chatFontSize":14.0,"sidebarCollapsed":width < 680.});
        let mut bench = Bench::new(app, false);
        bench.ctx = Context::new(Theme {
            motion: 0.,
            ..if dark { Theme::dark() } else { Theme::light() }
        });
        check_answer_layout(bench, width, name, question, answer);
    }
    assert_eq!(
        user_message::copy_text(&envelope),
        format!("{question}\n{answer}")
    );
    for text in [
        format!("example {envelope}"),
        envelope.replace("call_history", ""),
        envelope.replace("request_user_input_async", "other"),
        envelope.replace("questionItemId", "unknown"),
        envelope.replace("[{", "[null,{"),
    ] {
        assert!(user_message::answers(&text).is_none());
        assert_eq!(user_message::copy_text(&text), text);
    }
}

fn check_answer_layout(
    mut bench: crate::conversation_perf_tests::Bench,
    width: f32,
    name: &str,
    question: &str,
    answer: &str,
) {
    bench.target = Offscreen::with_fonts(
        width,
        930.,
        SCALE,
        &assets::fonts(&bench.page.0.product.prefs),
    )
    .unwrap();
    if width < 680. {
        // A narrow conversation is a pane in a split, not a full desktop window.
        struct Pane(Conversation);
        impl App for Pane {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                assets::set_current(&self.0.product.prefs, ui.theme().is_dark());
                ui.column().fill().children(|ui| self.0.conversation(ui));
            }
        }
        let mut pane = Pane(std::mem::take(&mut bench.page.0));
        for _ in 0..8 {
            bench.ctx.frame(&mut bench.target, &mut pane);
        }
        bench.page.0 = pane.0;
    } else {
        bench.settle(24, None);
    }
    bench.snapshot(name);
    let nodes = bench.ctx.accessibility().nodes;
    for label in [question, answer] {
        let node = nodes
            .iter()
            .find(|(_, n)| n.value() == Some(label))
            .expect("visible question and response");
        let bounds = node.1.bounds().unwrap();
        assert!(
            bounds.x0 >= 0. && bounds.x1 <= f64::from(width) + 1.,
            "{bounds:?}"
        );
    }
    assert!(
        !nodes
            .iter()
            .any(|(_, n)| n.value().is_some_and(|s| s.contains("questionItemId")))
    );
}
