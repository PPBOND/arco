use super::*;

#[test]
fn scrolling_long_replies_repaints_width_handles_when_they_appear_and_disappear() {
    for table in [false, true] {
        let mut body = if table {
            String::from("| Item | Text |\n|---|---|\n")
        } else {
            String::new()
        };
        for i in 0..144 {
            if table {
                body.push_str(&format!("| {i} | 文字 and `code` |\n"));
            } else {
                body.push_str(&format!(
                    "Line {i} · 中文 · a long answer with descenders gy.\n"
                ));
            }
        }
        let make = || {
            let mut page = fixture(false, 1.);
            page.conversation.timeline = Timeline::default();
            page.conversation.timeline.set(user(1, "Read this"));
            page.conversation.timeline.set(Item {
                id: "answer".into(),
                ordinal: 2,
                ts: None,
                turn_id: Some("turn-1".into()),
                kind: ItemKind::AgentMessage {
                    text: body.clone(),
                    streaming: false,
                },
            });
            let mut d = driver(page, 1152., 720.);
            if table {
                // The two windows have independent wall-time budgets for measuring cells.
                // A table requests another frame until all columns have settled.
                let cells = 2 * (144 + 1);
                assert!(
                    (0..=cells).any(|_| !d.frame().repaint),
                    "table kept repainting"
                );
            }
            d
        };
        let (mut retained, mut full) = (make(), make());
        let mut clock = align_clocks(&mut retained, &mut full);
        assert!(
            retained.r.snapshot().pixels == full.r.snapshot().pixels,
            "different initial layouts"
        );
        let grip = retained.node(Role::Slider, assets::t("settings.chatWidth"));
        let edge = middle(grip.bounds().unwrap());
        let center = (576., 300.);
        for (step, (point, delta)) in [
            (center, -36.),
            (edge, 0.),
            (edge, -36.),
            (center, -36.),
            (center, 36.),
            (edge, 36.),
            (center, 0.),
        ]
        .into_iter()
        .enumerate()
        {
            clock += std::time::Duration::from_millis(16);
            for d in [&mut retained, &mut full] {
                d.ctx.input.time = Some(clock);
                d.ctx.input.pointer = Some(point);
                d.ctx.input.scroll = delta;
            }
            full.r.invalidate();
            let frame = retained.frame();
            full.frame();
            if step == 1 {
                assert_eq!(frame.cursor, cpui::CursorIcon::ResizeHorizontal);
            }
            let (a, b) = (retained.r.snapshot(), full.r.snapshot());
            if a.pixels != b.pixels {
                crate::render_tests::save(&retained.r, "partial-scroll-mismatch");
                crate::render_tests::save(&full.r, "full-scroll-mismatch");
                assert_unchanged_pixels(a, b, 1152., step, 0);
            }
            if step == 3 {
                crate::render_tests::save(
                    &retained.r,
                    if table {
                        "scroll-table"
                    } else {
                        "scroll-lines"
                    },
                );
            }
        }
    }
}

#[test]
fn streaming_rich_rows_match_full_redraw_at_125_percent() {
    use std::time::Duration;

    const WIDTH: f32 = 1080.;
    let make = || {
        let mut page = fixture(false, 1.);
        // Keep the rail visible without racing its background bitmap preparation.
        page.conversation.timeline = Timeline::default();
        for i in 1..=12 {
            page.conversation.timeline.set(user(i, "Earlier message"));
        }
        page.conversation.timeline.set(Item {
            id: "live".into(),
            ordinal: 13,
            ts: None,
            turn_id: Some("turn-12".into()),
            kind: ItemKind::AgentMessage {
                streaming: true,
                text: "A **growing** paragraph ".into(),
            },
        });
        driver(page, WIDTH, 720.)
    };
    let (mut retained, mut full) = (make(), make());
    let mut clock = align_clocks(&mut retained, &mut full);
    let prose = "混排 **bold** and `code` with a [link](https://example.org/). ".repeat(36);
    let code = "    let count = values.iter().count();\n".repeat(12);
    let mut partial = false;
    for (step, (delta, scroll)) in [
        ("", 0.),
        (prose.as_str(), 0.),
        ("\n\n```rust\nfn measure() {\n", 0.),
        (code.as_str(), 0.),
        ("    let message = \"中文", 0.),
        ("\";\n}\n```\n\nStream tail", 0.),
        ("", -8.8),
        ("", -60.),
        ("", -180.),
        ("", -75.2),
        (" grows while reading", 0.),
        ("", 60.),
        ("", 180.),
        ("", 1_000_000.),
    ]
    .into_iter()
    .enumerate()
    {
        clock += Duration::from_millis(16);
        for d in [&mut retained, &mut full] {
            if !delta.is_empty() {
                d.app.conversation.timeline.delta("live", delta);
            }
            d.ctx.input.time = Some(clock);
            d.ctx.input.pointer = Some((WIDTH * 0.5, 240.));
            d.ctx.input.scroll = scroll;
        }
        full.r.invalidate();
        let output = retained.frame();
        full.frame();
        partial |= scroll != 0. && output.damaged > 0. && output.damaged < WIDTH * 720.;
        let (a, b) = (retained.r.snapshot(), full.r.snapshot());
        if a.pixels != b.pixels {
            crate::render_tests::save(&retained.r, "streaming-partial-mismatch");
            crate::render_tests::save(&full.r, "streaming-full-mismatch");
            assert_unchanged_pixels(a, b, WIDTH, step, 0);
        }
        if step == 8 {
            crate::render_tests::save(&retained.r, "streaming-scroll");
        }
    }
    assert!(
        partial,
        "at least one scroll must repaint only part of the frame"
    );
    text(&retained, "Stream tail grows while reading");
}

#[test]
fn conversation_and_child_keep_full_width_and_vertical_footers_across_virtual_scrolls() {
    for child in [false, true] {
        for (dpi, zoom) in [(1., 1.), (1.25, 1.), (1.25, 1.5)] {
            let page = fixture(child, zoom);
            let fonts = assets::fonts(&page.conversation.product.prefs);
            let mut d = Driver {
                r: Offscreen::with_fonts(900., 900., dpi, &fonts).unwrap(),
                ctx: Context::new(Theme {
                    motion: 0.,
                    ..Theme::light()
                }),
                app: page,
            };
            d.ctx.set_zoom(zoom);
            for _ in 0..5 {
                d.frame();
            }
            let width = 900. / zoom;
            assert_geometry(&d, SHORT, width);
            let initial = text(&d, SHORT).bounds().unwrap();
            if child {
                d.app.conversation.child_event(
                    1,
                    ThreadEvent::ItemUpdated {
                        item: user(162, LONG),
                    },
                );
            } else {
                d.app.conversation.timeline.set(user(162, LONG));
            }
            for _ in 0..3 {
                d.frame();
                assert_geometry(&d, LONG, width);
            }
            if dpi == 1.25 {
                let pane = if child { "child" } else { "main" };
                crate::render_tests::save(&d.r, &format!("bubble-{pane}-{zoom}"));
            }
            assert!(
                text(&d, LONG).bounds().unwrap().x1 - text(&d, LONG).bounds().unwrap().x0
                    > 2. * (initial.x1 - initial.x0)
            );
            scroll_both_panels(d, width, child);
        }
    }
}

fn scroll_both_panels(
    mut d: crate::test_driver::Driver<crate::conversation_layout_tests::Page>,
    width: f32,
    child: bool,
) {
    for _ in 0..2 {
        d.ctx.input.pointer = Some((width * 0.5, 100.));
        d.ctx.input.scroll = -1_000_000.;
        for _ in 0..3 {
            d.frame();
        }
        text(&d, "Earlier virtual row 0");
        assert!(
            !d.nodes().iter().any(|(_, node)| node.value() == Some(LAST)),
            "Tail must really leave the virtual list, so this covers re-entry rather than only repainting"
        );
        d.ctx.input.scroll = 1_000_000.;
        for _ in 0..4 {
            d.frame();
        }
        assert_geometry(&d, LONG, width);
    }
    if child {
        d.app.conversation.child_event(
            2,
            ThreadEvent::ItemUpdated {
                item: user(162, SHORT),
            },
        );
    } else {
        d.app.conversation.timeline.set(user(162, SHORT));
    }
    for _ in 0..3 {
        d.frame();
        assert_geometry(&d, SHORT, width);
    }
}

#[test]
fn the_timeline_rail_previews_a_turn_and_jumps_to_it_without_moving_the_composer() {
    let page = fixture(false, 1.);
    let mut d = driver(page, 900., 900.);
    let prefs = d.app.conversation.product.prefs.clone();
    let rail_label = assets::text(&prefs, "thread.rail");
    let input_label = assets::text(&prefs, "native.messageLabel");
    let composer = d
        .node(Role::MultilineTextInput, &input_label)
        .bounds()
        .unwrap();
    let rail = d.node(Role::Slider, &rail_label).bounds().unwrap();
    assert!(
        (rail.x1 - (900. - 12.)).abs() < 1. && (rail.width() - 20.).abs() < 0.5,
        "The rail is 20 pixels wide, 12 from the timeline's end: {rail:?}"
    );
    assert!(
        rail.y0 > 48. && rail.y1 < composer.y0,
        "The rail stays within the timeline: {rail:?}"
    );
    hover_timeline_rail(&rail, &mut d);
    let turn = text(&d, "Earlier virtual row 0").bounds().unwrap();
    assert!(
        turn.y0 >= 48. && turn.y1 <= composer.y0,
        "The first turn is revealed in the viewport: {turn:?}"
    );
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, node)| node.value() == Some(SHORT)),
        "The jump left the latest messages"
    );
    assert_eq!(
        composer,
        d.node(Role::MultilineTextInput, &input_label)
            .bounds()
            .unwrap()
    );
    // Find hides the rail, as in the original.
    d.app.conversation.product.finder.open = true;
    for _ in 0..2 {
        d.frame();
    }
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, node)| node.role() == Role::Slider
                && node.label() == Some(rail_label.as_str()))
    );
}

fn hover_timeline_rail(
    rail: &cpui::accesskit::Rect,
    d: &mut crate::test_driver::Driver<crate::conversation_layout_tests::Page>,
) {
    let first = (
        ((rail.x0 + rail.x1) * 0.5) as f32,
        (rail.y0 + rail.height() * 0.03 + 0.5) as f32,
    );
    let previews = |d: &Driver<Page>| {
        d.nodes()
            .into_iter()
            .filter(|(_, node)| {
                node.role() == Role::Label && node.value() == Some("Earlier virtual row 0")
            })
            .count()
    };
    assert_eq!(previews(d), 0, "The first turn is out of view at the start");
    d.ctx.input.pointer = Some(first);
    for _ in 0..2 {
        d.frame();
    }
    assert_eq!(previews(d), 1, "Hovering the first tick previews its label");
    (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
    d.frame();
    (d.ctx.input.released, d.ctx.input.down) = (true, false);
    d.frame();
    d.ctx.input.pointer = Some((450., 300.));
    for _ in 0..4 {
        d.frame();
    }
}

#[test]
fn long_code_blocks_fold_under_a_show_more_control_and_open_in_place() {
    let code: String = (1..=30).map(|n| format!("let line_{n} = {n};\n")).collect();
    let mut page = fixture(false, 1.);
    page.conversation.timeline.set(Item {
        id: "code-answer".into(),
        ordinal: 163,
        ts: None,
        turn_id: Some("turn-162".into()),
        kind: ItemKind::AgentMessage {
            streaming: false,
            text: format!("Before code\n\n```rust\n{code}```\n\nAfter code"),
        },
    });
    let mut d = driver(page, 900., 1400.);
    let prefs = d.app.conversation.product.prefs.clone();
    let (more, less) = (
        assets::text(&prefs, "files.more"),
        assets::text(&prefs, "item.showLess"),
    );
    let shown = |d: &Driver<Page>, n: usize| {
        let needle = format!("let line_{n} =");
        d.nodes()
            .iter()
            .any(|(_, node)| node.value().is_some_and(|value| value.contains(&needle)))
    };
    assert!(shown(&d, 12) && !shown(&d, 13) && !shown(&d, 30));
    let control = buttons(&d, &more);
    assert_eq!(control.len(), 1);
    let after = text(&d, "After code").bounds().unwrap();
    assert!(control[0].y1 < after.y0, "The control closes the block");
    d.click_at(middle(control[0]));
    for _ in 0..4 {
        d.frame();
    }
    assert!((13..=30).all(|n| shown(&d, n)), "Opening shows every line");
    assert!(buttons(&d, &more).is_empty());
    let close = buttons(&d, &less);
    assert_eq!(close.len(), 1);
    assert!(
        close[0].y0 > text(&d, "let line_30 = 30;").bounds().unwrap().y1,
        "Show less follows the last line"
    );
    d.click_at(middle(close[0]));
    for _ in 0..4 {
        d.frame();
    }
    assert!(shown(&d, 12) && !shown(&d, 13));
    assert_eq!(buttons(&d, &more).len(), 1);
}

/// A long inline run can have a minimum width larger than the bubble.
/// Exercise both the folded clipping column and its expanded counterpart.
#[test]
fn mixed_user_prompts_wrap_inside_the_bubble() {
    let path = r"C:\Users\example\.codex\skills\draw-layered-engineering-diagrams\SKILL.md";
    // An unbroken identifier below the fold used to widen even the first line.
    let id = "a".repeat(86);
    let message = format!(
        "请检查 `draw-layered-engineering-diagrams` 的文档（位于 `{path}`），并核对 `image_gen` 的输入输出。\n\n\
         ### 检查清单\n1. 先阅读 `{path}` 以及 `references/style-spec.md`。\n\
         2. 再检查 [使用说明](https://example.org/manual)，保留文档末尾。\n\
         3. 请确认中英文标点和路径保持完整。\n4. 完成后检查结果。\n5. 核对输出标识符 `{id}`。"
    );
    for (width, dpi, zoom, size, dark, name) in [
        (692., 1.25, 1., 14., false, "mixed"),
        (372., 1.25, 1., 15.5, true, "narrow"),
        (440., 1., 1.5, 14., false, "zoom"),
    ] {
        let mut d = Driver {
            r: Offscreen::with_fonts(
                (width + 120.) * zoom,
                920. * zoom,
                dpi,
                &assets::fonts(&json!({})),
            )
            .unwrap(),
            ctx: Context::new(Theme {
                motion: 0.,
                ..if dark { Theme::dark() } else { Theme::light() }
            }),
            app: Prompt {
                text: message.clone(),
                width,
                size,
                folds: Some(Default::default()),
            },
        };
        d.ctx.set_zoom(zoom);
        check_folding(&mut d, name, &message, dpi, zoom);
        check_unfolded(&mut d, name, &id);
    }
}

struct Prompt {
    folds: Option<user_message::Folds>,
    text: String,
    width: f32,
    size: f32,
}
impl App for Prompt {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        assets::set_current(
            &json!({"themeId":"default","language":"zh"}),
            theme.is_dark(),
        );
        ui.column()
            .fill()
            .bg(theme.background)
            .pt(12)
            .children(|ui| {
                ui.column().w(self.width).children(|ui| {
                    user_message::bubble(
                        ui,
                        &self.text,
                        self.size,
                        cpui::FontKind::Ui,
                        self.folds.as_mut().map(|folds| (folds, (1, 0))),
                    );
                });
            });
    }
}

fn check_folding(d: &mut Driver<Prompt>, name: &str, message: &str, dpi: f32, zoom: f32) {
    let (width, size) = (d.app.width, d.app.size);
    let edge = (width * dpi * zoom).round() as usize;
    for expanded in [false, true] {
        for _ in 0..5 {
            d.frame();
        }
        let state = if expanded { "expanded" } else { "folded" };
        crate::render_tests::save(&d.r, &format!("bubble-{name}-{state}"));
        let img = d.r.snapshot();
        let leaked = img
            .pixels
            .chunks_exact(img.width as usize)
            .map(|row| {
                row[edge + 1..]
                    .iter()
                    .filter(|&&px| px != img.pixels[0])
                    .count()
            })
            .sum::<usize>();
        let label = d.first(Role::Label);
        assert_eq!(
            label.value(),
            Some(user_message::visible_text(message).as_str())
        );
        let body = label.bounds().unwrap();
        assert_eq!(leaked, 0, "{name} {state} {body:?}");
        assert!(
            body.x1 <= f64::from(width - size + 1.),
            "{name} {state} {body:?}"
        );
        if !expanded {
            let toggle = d
                .node(Role::Button, assets::t("item.showFull"))
                .bounds()
                .unwrap();
            d.click_at(middle(toggle));
        } else {
            let toggle = d
                .node(Role::Button, assets::t("item.showLess"))
                .bounds()
                .unwrap();
            assert!(toggle.y0 >= body.y1, "{toggle:?} {body:?}");
        }
    }
}
fn check_unfolded(d: &mut Driver<Prompt>, name: &str, id: &str) {
    let (width, size) = (d.app.width, d.app.size);
    // The same widget also renders without folding in previews. Reuse
    // its position to check that narrowing the pane actually adds lines.
    d.app.folds = None;
    for value in [id.to_owned(), format!("`{id}`")] {
        d.app.text = value;
        let mut previous = 0.;
        for w in [width, width * 0.55] {
            d.app.width = w;
            for _ in 0..3 {
                d.frame();
            }
            let label = d.first(Role::Label);
            let bounds = label.bounds().unwrap();
            assert_eq!(label.value(), Some(id));
            assert!(bounds.x1 <= f64::from(w - size + 1.), "{name} {bounds:?}");
            assert!(bounds.height() > previous, "{name} {bounds:?}");
            previous = bounds.height();
        }
    }
}
