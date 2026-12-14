use crate::{
    assets,
    document::{Indent, MarkerKind, Markup},
};
use cpui::{Align, Font, Ui};

/// A block inside lists and quotes. A bullet is a small muted dot, a hollow ring when nested, and
/// a number sits muted and right-aligned before the text; a quote has a thin rule and quieter
/// text.
pub(crate) fn markup<R>(
    ui: &mut Ui<'_>,
    layout: &Markup,
    size: f32,
    draw: impl FnOnce(&mut Ui<'_>) -> R,
) -> R {
    markup_with_line(
        ui,
        layout,
        size,
        size * crate::typography::LATIN_LEADING,
        draw,
    )
}

pub(crate) fn markup_with_line<R>(
    ui: &mut Ui<'_>,
    layout: &Markup,
    size: f32,
    line: f32,
    draw: impl FnOnce(&mut Ui<'_>) -> R,
) -> R {
    // With no list or quote there is no indent budget to measure. The
    // parent already constrains the row, including in a narrow split.
    if layout.path.is_empty() {
        return ui
            .column()
            .w_fill()
            .pt(layout.before.unwrap_or(0.) + layout.inner_before)
            .children(draw);
    }
    let theme = ui.theme();
    let mut quiet = theme;
    quiet.foreground = theme.muted_foreground;
    let quoted = layout
        .path
        .iter()
        .any(|entry| matches!(entry, Indent::Quote { .. }));
    ui.column()
        .w_fill()
        .pt(layout.before.unwrap_or(0.))
        .children(|ui| {
            ui.row().w_fill().gap(0).items_stretch().children(|ui| {
                // Keep a readable text column even inside deeply quoted lists.
                let available = ui.available_width();
                let budget = (available - 6. * size).max(0.);
                let mut indent = 0.;
                let mut markers = layout.markers.iter().peekable();
                for (index, entry) in layout.path.iter().enumerate() {
                    match entry {
                        Indent::Quote { .. } => {
                            if indent + 14.8 > budget {
                                break;
                            }
                            indent += 14.8;
                            ui.column()
                                .w(2)
                                .mt(if index < layout.continuing {
                                    0.
                                } else {
                                    layout.inner_before
                                })
                                .bg(theme.foreground.alpha(0.16))
                                .children(|_| {});
                            ui.column().w(12.8).children(|_| {});
                        }
                        Indent::List { ordered, .. } => {
                            let width = size * if *ordered { 1.8667 } else { 1.7333 };
                            if indent + width > budget {
                                break;
                            }
                            indent += width;
                            let marker = markers.next_if(|marker| marker.path == index);
                            ui.column()
                                .w(width)
                                .min_h(if marker.is_some() {
                                    line + layout.inner_before
                                } else {
                                    0.
                                })
                                .children(|ui| {
                                    if let Some(marker) = marker {
                                        list_marker(
                                            ui,
                                            marker.kind,
                                            size,
                                            line,
                                            layout.inner_before,
                                        );
                                    }
                                });
                        }
                    }
                }
                ui.column()
                    .w_fill()
                    .max_w((available - indent).max(1.))
                    .pt(layout.inner_before)
                    .children(|ui| match quoted {
                        true => ui.with_theme(quiet, draw),
                        false => draw(ui),
                    })
            })
        })
}

/// A list item's marker in a column as wide as the item's indent, `top` down.
fn list_marker(ui: &mut Ui<'_>, kind: MarkerKind, size: f32, line: f32, top: f32) {
    let (_, font) = assets::chat_style();
    let theme = ui.theme();
    let value = match kind {
        MarkerKind::Bullet(nested) => {
            // A 5-pixel dot centred on the first line, about half an em from the edge.
            let dot = ui
                .row()
                .absolute()
                .left(size * 0.5333 - 2.5)
                .top(top + (line - 5.) / 2.)
                .w(5)
                .h(5)
                .rounded(2.5);
            match nested {
                true => dot.border(1, theme.muted_foreground.alpha(0.7)),
                false => dot.bg(theme.foreground.alpha(0.28)),
            }
            .children(|_| {});
            return;
        }
        MarkerKind::Ordered(number) => format!("{number}."),
        MarkerKind::Task(false) => "☐".into(),
        MarkerKind::Task(true) => "☑".into(),
    };
    let ordered = matches!(kind, MarkerKind::Ordered(_));
    let marker_font = Font::new(font, size * theme.text_scale);
    let marker_font = if ordered {
        marker_font.tabular_nums()
    } else {
        marker_font
    };
    let measured = ui.font_system().measure(marker_font, &value).ceil() + 2.;
    // The text ends 1.2 em into the indent, leaving two thirds of an em before the item.
    let width = size * if ordered { 1.8667 } else { 1.7333 };
    ui.row()
        .absolute()
        .right(width - size * 1.2)
        .top(top)
        .w(measured)
        .h(line)
        .children(|ui| {
            ui.text(value)
                .w_fill()
                .font(font)
                .text_size(size)
                .line_height(line)
                .text_color(theme.muted_foreground)
                .text_align(Align::End)
                .tabular_nums(ordered);
        });
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::{
        Conversation, Timeline, inline_images, math::Math, test_driver::Driver, timeline_view,
        work_log,
    };
    use arco_proto::{Item, ItemKind};
    use cpui::{App, Context, Offscreen, Rect, accesskit::Role};
    use serde_json::json;

    struct Page {
        conversation: Conversation,
        rows: Vec<((u64, usize), Rect)>,
    }
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let c = &mut self.conversation;
            assets::set_current(&c.product.prefs, ui.theme().is_dark());
            self.rows.clear();
            let background = ui.theme().background;
            ui.column().fill().gap(0).bg(background).children(|ui| {
                ui.button("Header neighbor").small();
                let mut tool_requests = Vec::new();
                let mut open_file = None;
                let mut navigate = None;
                let mut responses = Vec::new();
                let mut toggle = None;
                let projection = &c.timeline.projection;
                let mut view = timeline_view::View {
                    previous: None,
                    projection,
                    rows: &c.timeline.rows,
                    thoughts: &mut c.timeline.thoughts,
                    thought_rows: &c.timeline.thought_rows,
                    folds: &mut c.timeline.user_folds,
                    tools: work_log::Tools {
                        tools: &mut c.timeline.tools,
                        rows: &c.timeline.tool_rows,
                        disclosures: &mut c.product.tool_disclosures,
                        loads: &mut c.product.tool_loads,
                        requests: &mut tool_requests,
                        selected: "markup-frame",
                        connected: false,
                        cwd: "",
                        wrap: c.product.prefs["codeWrap"].as_bool().unwrap_or(true),
                        open_file: &mut open_file,
                        catalog: &c.catalog,
                        catalog_ids: &c.product.catalog_ids,
                        navigate: &mut navigate,
                        active_child: None,
                        agents: &c.product.agents,
                        unobserved_before: None,
                    },
                    math: &mut c.math,
                    images: &mut c.inline_images,
                    cwd: "",
                    group: "markup-frame",
                    requests: &c.timeline.requests,
                    forms: &mut c.product.question_drafts,
                    responses: &mut responses,
                    responding: None,
                };
                for index in 0..projection.len() {
                    let visible = projection.at(index).unwrap();
                    let (_, body, _) = ui.key(visible.key(), |ui| {
                        view.row_with_response(ui, index, visible, 0., &mut toggle)
                    });
                    self.rows.push((visible.anchor(), body.rect()));
                }
                ui.button("Footer neighbor").small();
            });
            c.timeline
                .sync_document_selection(ui, ("conversation", "markup-frame"));
        }
    }
    fn agent(ordinal: u64, text: &str) -> Item {
        Item {
            id: ordinal.to_string(),
            ordinal,
            ts: None,
            turn_id: None,
            kind: ItemKind::AgentMessage {
                text: text.into(),
                streaming: false,
            },
        }
    }
    fn fixture(text: &str, size: f32, dark: bool) -> Page {
        let mut conversation = crate::render_tests::conversation_fixture();
        conversation.timeline = Timeline::default();
        conversation.product.prefs =
            json!({"language":"en","theme":"light","themeId":"default","chatFontSize":size});
        conversation.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
        conversation.math = Math::default();
        conversation.inline_images = inline_images::Images::default();
        conversation.timeline.set(agent(1, text));
        Page {
            conversation,
            rows: Vec::new(),
        }
    }
    fn bounds(d: &Driver<Page>, text: &str) -> cpui::accesskit::Rect {
        d.nodes()
            .into_iter()
            .find(|(_, node)| node.role() == Role::Label && node.value() == Some(text))
            .unwrap_or_else(|| panic!("Missing structured text {text}"))
            .1
            .bounds()
            .unwrap()
    }
    fn render(app: Page, width: f32, dpi: f32, zoom: f32) -> Driver<Page> {
        let dark = app.conversation.product.prefs["theme"] == "dark";
        let mut d = Driver {
            r: Offscreen::with_fonts(
                width,
                1000.,
                dpi,
                &assets::fonts(&app.conversation.product.prefs),
            )
            .unwrap(),
            ctx: Context::new(assets::theme(&app.conversation.product.prefs, dark)),
            app,
        };
        assert_eq!(d.ctx.theme().is_dark(), dark);
        d.ctx.set_zoom(zoom);
        for _ in 0..5 {
            d.frame();
        }
        d
    }
    #[test]
    fn numbered_document_rows_stay_readable_in_light_dark_and_narrow_views() {
        let source = "073 h1 4 快照与空间回收\n074 h2 4.1 快照构建与增量合并\n075 p 第一版设计依赖后台分片合并，第二版在 Vault 中引入 `SnapshotBuilder`，通过重读只读快照与切点前增量生成新快照，不阻塞在线写入。\n076 img 图 B08　按时间轴从右向左看，后台快照构建与前台写入并行。\n077.00 table 改动点 | 第一版设计 | 第二版设计\n077.01 table 整理触发方式 | 环形缓冲区 | 增量达到配置上限后开始合并\n077.02 table 一致性数据源 | 读取旧快照 | 重读快照并合并切点前的增量\n077.03 table 发布时机 | 直接替换 | 校验通过后再更新 `offset`\n078 h3 切点选择与原子发布\n079 p 复制完成后发布新快照。若提交失败，保留旧索引并记录原因。\n\n- 先校验文件和元数据\n- 再回收已标记为 `retired` 的文件";
        for (width, dark) in [(800., false), (780., true), (420., false)] {
            let d = render(fixture(source, 14., dark), width, 1.25, 1.);
            crate::render_tests::save(
                &d.r,
                &format!("reading-{}-{width}", if dark { "dark" } else { "light" }),
            );
            assert!(d.app.rows.len() >= 12);
            for pair in d.app.rows.windows(2) {
                assert!(pair[1].1.y >= pair[0].1.y + pair[0].1.h - 1., "{:?}", pair);
            }
        }
    }

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 0.65,
            "Expected {expected}, got {actual}"
        );
    }

    #[test]
    fn document_multiclick_keeps_words_and_blocks_until_drag_and_ends_offscreen() {
        const TEXT: &str = "selection example";
        struct Sample {
            visible: bool,
            selection: Option<(cpui::SelectionRange, bool)>,
        }
        impl App for Sample {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                if self.visible {
                    ui.selection_block("multi", [1, 0, 0], |ui| {
                        ui.text(TEXT).w(320).selectable();
                    });
                }
                self.selection = ui.document_selection("multi");
            }
        }
        let mut d = Driver::new(Sample {
            visible: true,
            selection: None,
        });
        let rect = d.first(Role::Label).bounds().unwrap();
        let at = (rect.x0 as f32 + 15., ((rect.y0 + rect.y1) * 0.5) as f32);
        let now = std::time::Instant::now();
        let check = |d: &mut Driver<Sample>, expected: &str, dragging| {
            d.frame();
            let (range, active) = d.app.selection.unwrap();
            assert_eq!(&TEXT[range.start.byte..range.end.byte], expected);
            assert_eq!(active, dragging);
        };
        for attempt in 1..=3 {
            d.ctx.input.time = Some(now + std::time::Duration::from_millis(100 * attempt));
            d.click_at(at);
            if attempt == 2 {
                check(&mut d, "selection", false);
            } else if attempt == 3 {
                check(&mut d, TEXT, false);
            }
        }
        (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
        d.ctx.input.time = Some(now + std::time::Duration::from_millis(400));
        d.frame();
        d.ctx.input.pointer = Some((at.0 + 1., at.1));
        check(&mut d, TEXT, true);
        d.ctx.input.pointer = Some((rect.x0 as f32, at.1));
        d.frame();
        d.frame();
        assert!(d.app.selection.is_none());
        d.ctx.input.pointer = Some((rect.x1 as f32 + 10., at.1));
        d.frame();
        check(&mut d, TEXT, true);
        d.app.visible = false;
        (d.ctx.input.released, d.ctx.input.down) = (true, false);
        d.frame();
        d.app.visible = true;
        check(&mut d, TEXT, false);
    }

    #[test]
    fn unwrapped_answer_code_scrolls_from_short_rows_and_keeps_adjacent_fences_independent() {
        let wide = "alpha12345 ".repeat(12) + "end";
        let source = format!(
            "Before\n\n```text\nshort first\n{wide}\n```\n\n```text\nshort second\n{wide} 2\n```\n\nAfter"
        );
        let mut page = fixture(&source, 15.5, false);
        page.conversation.product.prefs["codeWrap"] = json!(false);
        let mut driver = render(page, 360., 1., 1.);
        let initial = bounds(&driver, "short first");
        let long = bounds(&driver, &wide);
        near(initial.height(), long.height());
        let scroll = |driver: &mut Driver<Page>, label: &str, delta| {
            let row = bounds(driver, label);
            driver.ctx.input.pointer = Some((80., ((row.y0 + row.y1) * 0.5) as f32));
            driver.ctx.input.scroll_x = delta;
            for _ in 0..5 {
                driver.frame();
            }
        };
        scroll(&mut driver, "short first", 60.);
        let shifted = bounds(&driver, "short first");
        assert!(shifted.x0 < initial.x0 - 10.);
        near(shifted.x0, bounds(&driver, &wide).x0);
        near(initial.x0, bounds(&driver, "short second").x0);
        scroll(&mut driver, "short second", 40.);
        near(shifted.x0, bounds(&driver, "short first").x0);
        assert!(bounds(&driver, "short second").x0 < initial.x0 - 10.);
        let before = bounds(&driver, "Before");
        let after = bounds(&driver, "After");
        driver.ctx.input.pointer = Some((
            before.x0 as f32 + 0.1,
            ((before.y0 + before.y1) * 0.5) as f32,
        ));
        (driver.ctx.input.pressed, driver.ctx.input.down) = (true, true);
        driver.frame();
        driver.ctx.input.pointer =
            Some((after.x1 as f32 + 8., ((after.y0 + after.y1) * 0.5) as f32));
        driver.frame();
        (driver.ctx.input.released, driver.ctx.input.down) = (true, false);
        driver.frame();
        driver.ctx.input.keys.push(cpui::Key::Copy);
        let copied = driver
            .frame()
            .clipboard
            .or_else(|| driver.frame().clipboard);
        assert_eq!(
            copied,
            Some(format!(
                "Before\nshort first\n{wide}\nshort second\n{wide} 2\nAfter"
            ))
        );
        driver.app.conversation.product.prefs["codeWrap"] = json!(true);
        for _ in 0..5 {
            driver.frame();
        }
        assert!(bounds(&driver, &wide).height() > long.height() * 2.);
        near(initial.x0, bounds(&driver, "short first").x0);
    }

    #[test]
    fn list_markers_quotes_and_paragraph_rhythm_keep_real_geometry_and_cross_block_copy() {
        const SOURCE: &str = "Reference paragraph\n\n100. First ordered body\n101. Second ordered body\n     - Nested bullet body\n       - Deep bullet body\n\nBetween lists\n\n111. Third ordered body\n\n> First quote paragraph\n>\n> Second quote paragraph\n>\n> 1. Quoted list body\n";
        for (width, dpi, zoom, size, dark) in [
            (900., 1., 1., 14., false),
            (320., 1.25, 1., 15.5, false),
            (720., 1.25, 1.5, 15.5, true),
        ] {
            let mut d = render(fixture(SOURCE, size, dark), width, dpi, zoom);
            let reference = bounds(&d, "Reference paragraph");
            let first = bounds(&d, "First ordered body");
            let second = bounds(&d, "Second ordered body");
            let nested = bounds(&d, "Nested bullet body");
            let deep = bounds(&d, "Deep bullet body");
            for (label, body) in [
                ("100.", first),
                ("101.", second),
                ("111.", bounds(&d, "Third ordered body")),
            ] {
                let marker = bounds(&d, label);
                near(marker.height(), f64::from(size * 1.625));
                near(marker.y0, body.y0);
                // Numbers end 1.2 em into a 1.8667 em indent.
                near(body.x0 - marker.x1, f64::from(size * 0.6667));
                near(body.x0 - reference.x0, f64::from(size * 1.8667));
            }
            near(nested.x0 - first.x0, f64::from(size * 1.7333));
            near(deep.x0 - nested.x0, f64::from(size * 1.7333));
            near(first.y0 - reference.y1, 10.4);
            near(second.y0 - first.y1, 4.);
            near(nested.y0 - second.y1, 4.);
            let quote = bounds(&d, "First quote paragraph");
            let quote_next = bounds(&d, "Second quote paragraph");
            near(quote.x0 - reference.x0, 14.8);
            near(quote_next.y0 - quote.y1, 10.4);
            let quoted_list = bounds(&d, "Quoted list body");
            near(quoted_list.x0 - quote.x0, f64::from(size * 1.8667));
            near(quoted_list.y0 - quote_next.y1, 10.4);
            let image = d.r.snapshot();
            let scale = f64::from(dpi * zoom);
            let y = (((quote.y1 + quote_next.y0) / 2.) * scale).round() as usize;
            let pixel =
                |x: f64| image.pixels[y * image.width as usize + (x * scale).floor() as usize];
            assert_ne!(
                pixel(reference.x0 + 1.),
                pixel(reference.x0 + 4.),
                "The quote border must continue across its paragraph gap"
            );
            let header = d.node(Role::Button, "Header neighbor").bounds().unwrap();
            near(reference.y0 - header.y1, 16.);
            let footer = d.node(Role::Button, "Footer neighbor").bounds().unwrap();
            assert!(footer.y0 >= quoted_list.y1 && footer.x1 <= f64::from(width / zoom) + 0.5);
            d.ctx.input.pointer =
                Some((first.x0 as f32 + 0.1, ((first.y0 + first.y1) / 2.) as f32));
            (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
            d.frame();
            d.ctx.input.pointer =
                Some((second.x1 as f32 + 8., ((second.y0 + second.y1) / 2.) as f32));
            d.frame();
            (d.ctx.input.released, d.ctx.input.down) = (true, false);
            d.frame();
            d.ctx.input.keys.push(cpui::Key::Copy);
            assert_eq!(
                d.frame()
                    .clipboard
                    .or_else(|| d.frame().clipboard)
                    .as_deref(),
                Some("First ordered body\nSecond ordered body")
            );
        }
    }

    #[test]
    fn inline_code_is_the_original_visible_chip_in_light_and_dark_themes() {
        // The original's `:not(pre) > code`: foreground at 9% behind 0.85em monospace. The
        // muted token it replaces is nearly the page color in light themes.
        let distance = |a: u32, b: u32| {
            (0..3)
                .map(|channel| ((a >> (8 * channel)) & 255).abs_diff((b >> (8 * channel)) & 255))
                .sum::<u32>()
        };
        for dark in [false, true] {
            let d = render(fixture("`chip` and prose", 14., dark), 600., 1., 1.);
            let label = bounds(&d, "chip and prose");
            let image = d.r.snapshot();
            let pixel =
                |x: f64, y: f64| image.pixels[y as usize * image.width as usize + x as usize];
            let middle = (label.y0 + label.y1) / 2.;
            let page = pixel(label.x1 - 2., middle);
            // Inside the chip's 4-pixel padding, before the first glyph.
            let chip = pixel(label.x0 + 1.5, middle);
            assert!(
                distance(chip, page) >= 30,
                "dark={dark}: the chip must stand out from the page: chip={chip:06x}, page={page:06x}"
            );
            assert!(
                distance(chip, page) <= 120,
                "dark={dark}: the chip stays a quiet tint: chip={chip:06x}, page={page:06x}"
            );
        }
    }

    #[test]
    fn code_blocks_are_framed_cards_that_close_under_their_end_or_fold_control() {
        // The original's `.chat-markdown-codeblock`: a 1-pixel `--border` frame with 8-pixel
        // corners around a `--muted` surface. Each row of the block draws its part of it.
        use crate::document::Block;
        let short = "```rust\nlet framed = 1;\n```\n\nAfter code".to_owned();
        let long: String = (1..=30).map(|n| format!("let line_{n} = {n};\n")).collect();
        let folded = format!("```rust\n{long}```\n\nAfter code");
        for (source, width, dpi, dark) in [
            (&short, 900., 1., false),
            (&short, 720., 1.25, true),
            (&folded, 900., 1., false),
            (&folded, 720., 1.25, true),
        ] {
            let d = render(fixture(source, 14., dark), width, dpi, 1.);
            let id = format!("dark={dark} dpi={dpi} folded={}", source == &folded);
            let palette = assets::current_palette();
            let token = |name: &str| {
                let color = assets::color(&palette[name]);
                [color.r, color.g, color.b].map(|c| (c * 255.).round() as i32)
            };
            let (border, surface, page) = (token("border"), token("muted"), token("background"));
            let image = d.r.snapshot();
            let scale = f64::from(dpi);
            let pixel = |x: f64, y: f64| {
                let (x, y) = ((x * scale).floor() as usize, (y * scale).floor() as usize);
                let value = image.pixels[y * image.width as usize + x];
                [(value >> 16) & 255, (value >> 8) & 255, value & 255].map(|c| c as i32)
            };
            let distance =
                |a: [i32; 3], b: [i32; 3]| (0..3).map(|i| (a[i] - b[i]).abs()).max().unwrap();
            let expect = |x: f64, y: f64, color: [i32; 3], what: &str| {
                let actual = pixel(x, y);
                assert!(
                    distance(actual, color) <= 3,
                    "{id}: {what} at ({x}, {y}) is {actual:?}, expected {color:?}"
                );
            };
            let rows = &d.app.conversation.timeline.rows;
            let parts = |found: fn(&Block) -> bool| {
                rows.iter()
                    .filter(|row| found(row.block.content()))
                    .map(|row| row.part)
                    .collect::<Vec<_>>()
            };
            let rect = |part: usize| {
                d.app
                    .rows
                    .iter()
                    .find(|(key, _)| *key == (1, part))
                    .unwrap_or_else(|| panic!("{id}: no row {part}"))
                    .1
            };
            let header = rect(parts(|block| matches!(block, Block::CodeHeader(..)))[0]);
            let end = rect(parts(|block| matches!(block, Block::CodeEnd))[0]);
            let lines = parts(|block| matches!(block, Block::Highlighted(_)));
            let folds = parts(|block| matches!(block, Block::CodeFold(_)));
            // Rows are inset 20 pixels on the left and 24 on the right.
            let (left, right) = (f64::from(header.x) + 20., f64::from(header.right()) - 24.);
            let center = (left + right) / 2.;
            let copy = d
                .node(
                    Role::Button,
                    &assets::text(&d.app.conversation.product.prefs, "common.copy"),
                )
                .bounds()
                .unwrap();
            // The copy button is centered in the 32-pixel strip under the top edge.
            let strip = (copy.y0 + copy.y1) / 2.;
            expect(center, strip - 16.5, border, "top edge");
            expect(center, f64::from(end.bottom()) - 0.5, border, "bottom edge");
            expect(left + 6., strip, surface, "header surface");
            expect(center, f64::from(end.y) + 4., surface, "end surface");
            let mut sides = vec![("header", strip)];
            for (name, part) in [
                ("first line", lines[0]),
                ("last line", *lines.last().unwrap()),
            ]
            .into_iter()
            .chain(folds.first().map(|fold| ("fold control", *fold)))
            {
                let row = rect(part);
                sides.push((name, f64::from(row.y + row.h / 2.)));
            }
            for (name, y) in &sides {
                expect(left + 0.5, *y, border, &format!("{name} left edge"));
                expect(right - 0.5, *y, border, &format!("{name} right edge"));
                expect(left - 4., *y, page, &format!("{name} page outside"));
            }
            let first = rect(lines[0]);
            expect(
                left + 5.,
                f64::from(first.y + first.h / 2.),
                surface,
                "line surface",
            );
            if source == &folded {
                assert_eq!((lines.len(), folds.len()), (12, 1), "{id}");
                let fold = rect(folds[0]);
                expect(
                    left + 4.,
                    f64::from(fold.y + fold.h / 2.),
                    surface,
                    "fold surface",
                );
                assert!(
                    end.y >= fold.bottom() - 0.5,
                    "{id}: the frame closes below the fold control: fold={fold:?}, end={end:?}"
                );
            } else {
                assert_eq!((lines.len(), folds.len()), (1, 0), "{id}");
            }
        }
    }

    #[test]
    fn message_boundaries_heading_margins_and_work_rows_use_the_canonical_visible_predecessor() {
        let mut page = fixture("First paragraph\n\n# Heading\n\nAfter heading", 14., false);
        page.conversation.timeline.set(agent(2, "Second message"));
        let item = |ordinal: u64, kind| Item {
            id: ordinal.to_string(),
            ordinal,
            ts: None,
            turn_id: None,
            kind,
        };
        for (ordinal, text) in [(3, "Work first"), (4, "Work second")] {
            page.conversation.timeline.set(item(
                ordinal,
                ItemKind::Notice {
                    level: arco_proto::NoticeLevel::Error,
                    text: text.into(),
                    detail: None,
                },
            ));
        }
        page.conversation
            .timeline
            .set(agent(5, "Answer after work"));
        page.conversation.timeline.set(item(
            6,
            ItemKind::TurnEnd {
                stop_reason: arco_proto::StopReason::EndTurn,
                duration_ms: None,
                usage: None,
            },
        ));
        page.conversation.timeline.set(item(
            7,
            ItemKind::UserMessage {
                content: vec![arco_proto::ContentBlock::Text {
                    text: "Next user".into(),
                }],
            },
        ));
        let d = render(page, 900., 1.25, 1.);
        let first = bounds(&d, "First paragraph");
        let heading = bounds(&d, "Heading");
        let after = bounds(&d, "After heading");
        near(heading.y0 - first.y1, 20.);
        near(after.y0 - heading.y1, 10.4);
        near(bounds(&d, "Second message").y0 - after.y1, 16.);
        // Notices are one-line work rows: a 22.75-pixel label centered in a 24-pixel row.
        let inset = (24. - bounds(&d, "Work first").height()) / 2.;
        near(bounds(&d, "Work first").height(), 22.75);
        near(
            bounds(&d, "Work first").y0 - bounds(&d, "Second message").y1,
            8. + inset,
        );
        near(
            bounds(&d, "Work second").y0 - bounds(&d, "Work first").y1,
            2. * inset,
        );
        near(
            bounds(&d, "Answer after work").y0 - bounds(&d, "Work second").y1,
            8. + inset,
        );
        let turn_end = d.app.rows.iter().find(|(key, _)| *key == (6, 0)).unwrap().1;
        near(f64::from(turn_end.h), 6.);
        let user = bounds(&d, "Next user");
        near(user.y0 - f64::from(turn_end.bottom()), 32.);
    }

    #[test]
    fn agent_notices_stay_one_truncated_work_row_between_messages() {
        const WARNING: &str = "Under-development features enabled: standalone_web_search. Under-development features are incomplete and may behave unpredictably. To suppress this warning, set `suppress_unstable_features_warning = true` in C:\\Users\\example\\.codex\\config.toml.";
        for level in [
            arco_proto::NoticeLevel::Info,
            arco_proto::NoticeLevel::Warning,
            arco_proto::NoticeLevel::Error,
        ] {
            let mut page = fixture("", 14., false);
            page.conversation.timeline.set(Item {
                id: "1".into(),
                ordinal: 1,
                ts: None,
                turn_id: None,
                kind: ItemKind::UserMessage {
                    content: vec![arco_proto::ContentBlock::Text {
                        text: "Question before the notice".into(),
                    }],
                },
            });
            page.conversation.timeline.set(Item {
                id: "notice".into(),
                ordinal: 2,
                ts: None,
                turn_id: None,
                kind: ItemKind::Notice {
                    level,
                    text: WARNING.into(),
                    detail: None,
                },
            });
            page.conversation
                .timeline
                .set(agent(3, "Answer after the notice"));
            let d = render(page, 480., 1.25, 1.);
            let notice = bounds(&d, WARNING);
            near(notice.height(), 22.75);
            assert!(notice.x1 <= 480.5, "{level:?} notice overflows: {notice:?}");
            let after = bounds(&d, "Answer after the notice");
            assert!(
                after.y0 > notice.y1 && after.y0 - notice.y1 < 12.,
                "{level:?} notice must not push the answer away: notice={notice:?}, answer={after:?}"
            );
        }
    }

    #[test]
    fn expanded_work_preambles_measure_list_markers_with_the_actual_smaller_body_font() {
        let mut page = fixture("100. Preamble list body\n", 15.5, false);
        page.conversation.timeline.set(Item {
            id: "tool".into(), ordinal: 2, ts: None, turn_id: None,
            kind: ItemKind::ToolCall(serde_json::from_value(json!({"callId":"tool","kind":"execute","title":"Tool follows the preamble","status":"completed","content":[],"locations":[],"childThreadIds":[]})).unwrap()),
        });
        page.conversation
            .timeline
            .set(agent(3, "Final answer neighbor"));
        page.conversation.timeline.projection.expand(1);
        let d = render(page, 720., 1.25, 1.5);
        let marker = bounds(&d, "100.");
        let body = bounds(&d, "Preamble list body");
        near(marker.height(), 12. * 1.625);
        near(body.height(), 12. * 1.625);
        near(marker.y0, body.y0);
        near(body.x0 - marker.x1, 12. * 0.6667);
        assert!(bounds(&d, "Final answer neighbor").y0 > body.y1);
    }

    #[test]
    fn incremental_container_tails_render_markers_highlighting_and_shared_partial_table_columns_before_a_canonical_refresh()
     {
        for (width, dpi, zoom, dark) in [(900., 1., 1., false), (720., 1.25, 1.5, true)] {
            let mut page = fixture("", 15.5, dark);
            let seed = format!("3. {}\n", "Seed context ".repeat(30));
            let mut item = agent(1, &seed);
            if let ItemKind::AgentMessage { streaming, .. } = &mut item.kind {
                *streaming = true;
            }
            page.conversation.timeline.set(item);
            let parsed = page.conversation.timeline.parsed_bytes();
            page.conversation
                .timeline
                .delta("1", "99. Second streaming body\n");
            assert_eq!(page.conversation.timeline.parsed_bytes(), parsed);
            let d = render(page, width, dpi, zoom);
            let marker = bounds(&d, "4.");
            let body = bounds(&d, "Second streaming body");
            near(body.x0 - marker.x1, 15.5 * 0.6667);
            near(marker.y0, body.y0);

            let mut page = fixture("", 15.5, dark);
            let seed = format!("> {}\n", "Seed context ".repeat(30));
            let mut item = agent(1, &seed);
            if let ItemKind::AgentMessage { streaming, .. } = &mut item.kind {
                *streaming = true;
            }
            page.conversation.timeline.set(item);
            let parsed = page.conversation.timeline.parsed_bytes();
            page.conversation.timeline.delta("1", "> ```rust\n> let value = 1;\n> ```\n> # Streaming title\n>\n> | Left | Right |\n> | --- | --- |\n> | first | last |\n");
            page.conversation
                .timeline
                .delta("1", "> | wider pending | tail");
            assert_eq!(page.conversation.timeline.parsed_bytes(), parsed);
            let mut d = render(page, width, dpi, zoom);
            let header = bounds(&d, "Left");
            let committed = bounds(&d, "first");
            let partial = bounds(&d, "wider pending");
            near(header.x0, committed.x0);
            near(header.x1, committed.x1);
            near(header.x0, partial.x0);
            near(header.x1, partial.x1);
            let code = d
                .nodes()
                .into_iter()
                .find(|(_, node)| {
                    node.role() == Role::Label
                        && node
                            .value()
                            .is_some_and(|text| text.contains("let value = 1;"))
                })
                .unwrap()
                .1
                .bounds()
                .unwrap();
            assert!(code.y1 < header.y0);
            let heading = bounds(&d, "Streaming title");
            near(heading.height(), 15.5 * 1.36 * 1.4);
            assert!(heading.y0 > code.y1 && heading.y1 < header.y0);
            d.app.conversation.timeline.delta("1", " |\n");
            for _ in 0..3 {
                d.frame();
            }
            let committed_tail = bounds(&d, "wider pending");
            let resized_header = bounds(&d, "Left");
            near(committed_tail.x0, resized_header.x0);
            near(committed_tail.x1, resized_header.x1);
            assert!(bounds(&d, "tail").x0 >= committed_tail.x1);
        }
    }
}
