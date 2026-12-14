use super::*;
use crate::test_driver::Driver;
use arco_proto::{ContentBlock, Item, ItemKind, ThreadEvent};
use cpui::{
    Context, Offscreen, Theme,
    accesskit::{Node, Role},
};
use serde_json::json;

const FIRST: &str = "First paragraph keeps the complete conversation width. Its words deliberately continue across several lines so that a narrow last paragraph cannot be mistaken for naturally short text.";
const LAST: &str = "Final paragraph must keep the same complete conversation width. Its copy action belongs beneath the paragraph and must never consume half of the horizontal space beside these words.";
const SHORT: &str = "Next short user message";
const LONG: &str = "Next long user message changes this same virtual row from a short bubble to a wrapped bubble. Its right edge must stay aligned with the conversation and its copy action must stay below the entire message.";

struct Page {
    conversation: Conversation,
    child: bool,
    preview: bool,
}
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        assets::set_current(&self.conversation.product.prefs, ui.theme().is_dark());
        ui.column().fill().children(|ui| {
            if self.preview {
                self.conversation.desktop_content(ui);
            } else if self.child {
                self.conversation.child_ui(ui);
            } else {
                self.conversation.conversation(ui);
            }
        });
    }
}

fn user(ordinal: u64, text: &str) -> Item {
    Item {
        id: format!("user-{ordinal}"),
        ordinal,
        ts: Some(1_700_000_000_000),
        turn_id: Some(format!("turn-{ordinal}")),
        kind: ItemKind::UserMessage {
            content: vec![ContentBlock::Text { text: text.into() }],
        },
    }
}

fn fixture(child: bool, zoom: f32) -> Page {
    let mut conversation = crate::render_tests::conversation_fixture();
    conversation.product.prefs = json!({"language":"en","theme":"light","themeId":"default","chatFontSize":14.,"uiZoom":zoom});
    conversation.timeline = Timeline::default();
    let mut items: Vec<_> = (0..160)
        .map(|i| user(i, &format!("Earlier virtual row {i}")))
        .collect();
    items.push(user(160, "Short preceding message"));
    items.push(Item {
        id: "two-paragraph-answer".into(),
        ordinal: 161,
        ts: None,
        turn_id: Some("turn-160".into()),
        kind: ItemKind::AgentMessage {
            streaming: false,
            text: format!("{FIRST}\n\n{LAST}"),
        },
    });
    items.push(user(162, SHORT));
    if child {
        let mut summary = conversation.product.thread.clone().unwrap();
        summary.id = "codex:geometry-child".into();
        summary.title = "Geometry child".into();
        conversation.upsert(vec![summary.clone()]);
        conversation.child.id = summary.id.clone();
        conversation.child.epoch = 1;
        conversation.child_reply(1,crate::child::Read::Open,json!({"thread":summary,"items":items,"seq":0,"hasMore":false,"options":[],"commands":[],"queue":[],"usage":arco_proto::ThreadUsage::default()}));
        conversation.finish_history_for_test();
    } else {
        for item in items {
            conversation.timeline.set(item);
        }
    }
    Page {
        conversation,
        child,
        preview: false,
    }
}

#[test]
fn message_typography_keeps_cjk_lists_and_headings_aligned_at_fractional_scale() {
    let answer = "## 文件名如何定位到数据\n\n目录保存文件名和索引节点的对应关系。打开文件时，系统沿路径逐级查找，最后读取目标文件。\n\n### 查找顺序\n\n1. 在当前目录中匹配文件名\n2. 读取对应的索引节点\n3. 根据偏移量找到数据块\n\n用 `open()` 打开文件后，就可以通过文件描述符读取内容。";
    for (width, size, dpi, dark, name) in [
        (820., 14., 1.25, false, "chat-type-light"),
        (820., 14., 1.25, true, "chat-type-dark"),
        (410., 15.5, 1.25, false, "chat-type-narrow"),
    ] {
        let mut page = fixture(false, 1.);
        let token = "a".repeat(112);
        let c = &mut page.conversation;
        c.product.prefs = json!({"language":"zh","themeId":"default","theme":if dark {"dark"}else{"light"},"chatFontSize":size});
        c.product.options.clear();
        let thread = c.product.thread.as_mut().unwrap();
        thread.title = "文件系统与目录索引".into();
        c.timeline = Timeline::default();
        c.timeline
            .set(user(1, "打开一个文件时，系统是怎么找到它的？"));
        c.timeline.set(Item {
            id: "answer".into(),
            ordinal: 2,
            ts: None,
            turn_id: Some("turn-1".into()),
            kind: ItemKind::AgentMessage {
                text: format!("{answer}\n\n> - {token}"),
                streaming: false,
            },
        });
        let fonts = assets::fonts(&c.product.prefs);
        let theme = assets::theme(&c.product.prefs, dark);
        let mut d = Driver {
            r: Offscreen::with_fonts(width, 800., dpi, &fonts).unwrap(),
            ctx: Context::new(Theme {
                motion: 0.,
                ..theme
            }),
            app: page,
        };
        for _ in 0..6 {
            d.frame();
        }
        crate::render_tests::save(&d.r, name);
        let rect = |value: &str| {
            d.nodes()
                .into_iter()
                .find(|(_, node)| node.role() == Role::Label && node.value() == Some(value))
                .unwrap_or_else(|| panic!("Missing text {value}"))
                .1
                .bounds()
                .unwrap()
        };
        let first = rect("文件名如何定位到数据");
        let second = rect("查找顺序");
        let number = rect("2.");
        let text = rect("读取对应的索引节点");
        assert!(first.height() > second.height());
        assert!(first.y1 < second.y0 && second.y1 < text.y0);
        assert!((number.y0 - text.y0).abs() <= 1. && (number.height() - text.height()).abs() <= 1.);
        assert!(
            number.x1 < text.x0 && text.x1 <= f64::from(width) + 1.,
            "{number:?} {text:?}"
        );
        let nested = rect(&token);
        assert!(
            nested.x1 <= f64::from(width) + 1. && nested.height() > text.height(),
            "{nested:?}"
        );
    }
}

#[test]
fn jump_latest_floats_above_the_composer_in_the_chat_viewport_without_consuming_selection_or_layout()
 {
    const SELECT_FIRST: &str = "Selection first paragraph.";
    const SELECT_SECOND: &str = "Selection second paragraph.";
    for (width, dpi, zoom, font_size, preview, dark) in [
        (900., 1., 1., 14., false, false),
        (420., 1.25, 1., 14., false, false),
        (900., 1.25, 1.5, 15.5, false, false),
        (1200., 1.25, 1., 15.5, true, false),
        (1200., 1.25, 1., 15.5, true, true),
    ] {
        let mut page = fixture(false, zoom);
        page.preview = preview;
        page.conversation.product.prefs["chatFontSize"] = json!(font_size);
        page.conversation.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
        page.conversation.workspace.open = preview;
        page.conversation.workspace.tab = "files".into();
        page.conversation.timeline.set(Item {
            id: "selection-answer".into(),
            ordinal: 0,
            ts: None,
            turn_id: Some("selection-turn".into()),
            kind: ItemKind::AgentMessage {
                streaming: false,
                text: format!("{SELECT_FIRST}\n\n{SELECT_SECOND}"),
            },
        });
        let fonts = assets::fonts(&page.conversation.product.prefs);
        let mut d = Driver {
            r: Offscreen::with_fonts(width, 900., dpi, &fonts).unwrap(),
            ctx: Context::new(Theme {
                motion: 0.,
                ..if dark { Theme::dark() } else { Theme::light() }
            }),
            app: page,
        };
        d.ctx.set_zoom(zoom);
        for _ in 0..5 {
            d.frame();
        }
        let label = assets::text(&d.app.conversation.product.prefs, "thread.jumpLatest");
        let input_label = assets::text(&d.app.conversation.product.prefs, "native.messageLabel");
        let button_count = |d: &Driver<Page>| {
            d.nodes()
                .iter()
                .filter(|(_, node)| {
                    node.role() == Role::Button && node.label() == Some(label.as_str())
                })
                .count()
        };
        assert_eq!(
            button_count(&d),
            0,
            "Following the latest must hide the floating button"
        );
        let composer = d
            .node(Role::MultilineTextInput, &input_label)
            .bounds()
            .unwrap();
        let chat_center = (composer.x0 + composer.x1) * 0.5;
        let header = text(&d, "Parity fixture").bounds().unwrap();
        d.ctx.input.pointer = Some((chat_center as f32, 100.));
        d.ctx.input.scroll = -1_000_000.;
        for _ in 0..4 {
            d.frame();
        }
        assert_eq!(
            button_count(&d),
            1,
            "Exactly one jump control belongs to the scroll viewport"
        );
        let jump = d.node(Role::Button, &label).bounds().unwrap();
        let detached_composer = d
            .node(Role::MultilineTextInput, &input_label)
            .bounds()
            .unwrap();
        assert_eq!(
            composer, detached_composer,
            "Floating controls must not consume a flow row or move the composer"
        );
        assert_eq!(
            header,
            text(&d, "Parity fixture").bounds().unwrap(),
            "The header must keep its reclaimed space"
        );
        assert!(
            jump.x0 > chat_center && jump.x1 <= composer.x1 + 24.5,
            "Jump sits at the conversation's right edge of its own chat pane: button={jump:?}, composer={composer:?}"
        );
        assert!(
            (jump.y1 - jump.y0 - 32.).abs() < 1. && (jump.x1 - jump.x0 - 32.).abs() < 1.,
            "Jump is a 32-pixel round button: {jump:?}"
        );
        // New content out of view lights a dot on the button's corner.
        let dot = |d: &Driver<Page>| {
            let image = d.r.snapshot();
            let scale = f64::from(dpi * zoom);
            let (x, y) = ((jump.x1 - 4.5) * scale, (jump.y0 + 4.5) * scale);
            image.pixels[y as usize * image.width as usize + x as usize]
        };
        let quiet = dot(&d);
        d.app
            .conversation
            .timeline
            .set(user(170, "Arrives while reading older turns"));
        for _ in 0..3 {
            d.frame();
        }
        assert_ne!(quiet, dot(&d), "Unseen content shows the dot");
        assert_eq!(
            jump,
            d.node(Role::Button, &label).bounds().unwrap(),
            "The dot does not move the button"
        );
        // The composer adds 12 outer pixels and 16 input pixels below the viewport.
        assert!(
            (composer.y0 - jump.y1 - 40.).abs() < 1.5,
            "Jump must float 12 pixels above the scroll viewport bottom: button={jump:?}, composer={composer:?}"
        );
        assert!(
            jump.y0 > header.y1 + 120.,
            "Jump must not return to the title bar"
        );
        if preview {
            assert!(
                (chat_center - f64::from(width / zoom * 0.5)).abs() > 100.,
                "The preview fixture must really split the product into two panes"
            );
        }
        let first = text(&d, SELECT_FIRST).bounds().unwrap();
        let second = text(&d, SELECT_SECOND).bounds().unwrap();
        d.ctx.input.pointer = Some((first.x0 as f32 + 0.1, ((first.y0 + first.y1) * 0.5) as f32));
        (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
        d.frame();
        d.ctx.input.pointer = Some((
            second.x1 as f32 + 8.,
            ((second.y0 + second.y1) * 0.5) as f32,
        ));
        d.frame();
        (d.ctx.input.released, d.ctx.input.down) = (true, false);
        d.frame();
        d.ctx.input.keys.push(cpui::Key::Copy);
        let copied = d.frame().clipboard.or_else(|| d.frame().clipboard);
        assert_eq!(
            copied,
            Some(format!("{SELECT_FIRST}\n{SELECT_SECOND}")),
            "The overlay container must let the real cross-block selection gesture reach the timeline"
        );
        d.key(cpui::Key::Escape);
        for _ in 0..2 {
            d.frame();
        }
        let jump_node = d.node(Role::Button, &label);
        d.ctx.input.pointer = Some(crate::test_driver::center(&jump_node));
        (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
        d.frame();
        d.app.conversation.find_reveal = Some(0);
        d.app.conversation.restore = Some((0, 0, 0.));
        d.app.conversation.pinned = Some(((0, 0, 0.), 2));
        d.app.conversation.loading = true;
        (d.ctx.input.released, d.ctx.input.down) = (true, false);
        d.frame();
        assert_eq!(
            d.app.conversation.find_reveal, None,
            "width={width} zoom={zoom} preview={preview} jump={jump:?}"
        );
        assert_eq!(d.app.conversation.restore, None);
        assert_eq!(d.app.conversation.pinned, None);
        assert!(
            !d.app
                .conversation
                .bookmarks
                .contains_key(&d.app.conversation.selected)
        );
        assert!(
            d.app.conversation.loading,
            "Jumping must preserve a pending older-page read"
        );
        for _ in 0..4 {
            d.frame();
        }
        assert_eq!(button_count(&d), 0);
        text(&d, "Arrives while reading older turns");
        d.app
            .conversation
            .timeline
            .set(user(171, "Following continues after the jump"));
        for _ in 0..3 {
            d.frame();
        }
        text(&d, "Following continues after the jump");
        assert_eq!(button_count(&d), 0);
    }
}

#[test]
fn a_long_multiline_thread_title_stays_one_line_inside_the_header_above_the_timeline() {
    // Codex titles a thread with its whole first prompt. Wrapped, this title painted six lines
    // from the top of the window down under the timeline, beside the user bubble.
    const KOREAN: &str = "첫 직감에 따른 값 선택을 한 번 기록하세요. 하나씩 바로 1부터 355까지(양 끝 포함)의 정수 306개를 고르세요. 각 위치의 값은 따로 고르세요. 1부터 차례로 세지 말고, 연속으로 증가하거나 감소하지 말며, 등차수열, 순환, 반복되는 블록 또는 그 밖의 규칙적인 패턴도 사용하지 마세요.";
    const SPANISH: &str = "No utilices ninguna herramienta, incluidos Python, ejecutores de código, calculadoras, búsquedas, API o generadores externos de números aleatorios.";
    for (width, dpi, zoom) in [(1300., 1., 1.), (900., 1.25, 1.), (900., 1.25, 1.5)] {
        let mut page = fixture(false, zoom);
        let title = format!("{KOREAN}\n\n{SPANISH}");
        page.conversation.product.thread.as_mut().unwrap().title = title.clone();
        page.conversation.timeline.set(user(163, &title));
        let fonts = assets::fonts(&page.conversation.product.prefs);
        let mut d = Driver {
            r: Offscreen::with_fonts(width, 900., dpi, &fonts).unwrap(),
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
        let header = text(&d, &single_line(&title)).bounds().unwrap();
        let changes = assets::text(&d.app.conversation.product.prefs, "changes.title");
        let first_action = d.node(Role::Button, &changes).bounds().unwrap();
        let bubble = text(&d, &title).bounds().unwrap();
        crate::render_tests::save(&d.r, &format!("header-{width}-{zoom}"));
        assert!(
            header.y0 >= 0. && header.y1 <= 48.5 && header.height() < 30.,
            "The title must keep one line inside the 48-pixel header: {header:?}"
        );
        assert!(
            header.width() > 0. && header.width() <= (first_action.x0 - header.x0) * 2. / 3. + 1.,
            "The title must leave at least a third of its slot clear: title={header:?}, action={first_action:?}"
        );
        assert!(
            bubble.y0 >= header.y1,
            "The user bubble must stay below the header: title={header:?}, bubble={bubble:?}"
        );
    }
}

fn driver(page: Page, width: f32, height: f32) -> Driver<Page> {
    let fonts = assets::fonts(&page.conversation.product.prefs);
    let mut d = Driver {
        r: Offscreen::with_fonts(width, height, 1.25, &fonts).unwrap(),
        ctx: Context::new(Theme {
            motion: 0.,
            ..Theme::light()
        }),
        app: page,
    };
    for _ in 0..5 {
        d.frame();
    }
    d
}

#[test]
fn partial_chat_redraw_matches_a_full_frame_after_scroll_and_message_changes() {
    use std::time::{Duration, Instant};
    for width in [440., 880.] {
        // Compare the same frame in two independent contexts. Comparing adjacent frames
        // allows animated overlays or an in-flight scroll to move between captures.
        let mut retained = driver(fixture(false, 1.), width, 720.);
        let mut full = driver(fixture(false, 1.), width, 720.);
        let mut clock = Instant::now();
        let mut partial_frames = 0;
        for (step, delta) in [
            0., -160., -420., 120., 1_000_000., 0., -30., -62., -58., -80., -165., 32., 64., 177.,
            55., 52., 15., 1_000_000.,
        ]
        .into_iter()
        .enumerate()
        {
            let text = if step % 2 == 0 {
                LONG
            } else {
                "新消息和 English `code` 混排"
            };
            for d in [&mut retained, &mut full] {
                if step < 6 {
                    d.app.conversation.timeline.set(user(162, text));
                }
                d.ctx.input.pointer = Some((width * 0.6, 210.));
                d.ctx.input.scroll = delta;
            }
            for frame in 0..4 {
                clock += Duration::from_millis(16);
                retained.ctx.input.time = Some(clock);
                full.ctx.input.time = Some(clock);
                full.r.invalidate();
                let output = retained.frame();
                full.frame();
                if output.damaged > 0. && output.damaged < width * 720. {
                    partial_frames += 1;
                }
                let a = retained.r.snapshot();
                let b = full.r.snapshot();
                assert_eq!(a.pixels.len(), b.pixels.len());
                if a.pixels != b.pixels {
                    crate::render_tests::save(&retained.r, "partial-mismatch");
                    crate::render_tests::save(&full.r, "full-mismatch");
                    let diffs: Vec<_> = a
                        .pixels
                        .iter()
                        .zip(&b.pixels)
                        .enumerate()
                        .filter(|(_, (a, b))| a != b)
                        .map(|(i, _)| (i % a.width as usize, i / a.width as usize))
                        .collect();
                    panic!(
                        "width {width}, step {step}, frame {frame}, {} pixels, {:?}..{:?}",
                        diffs.len(),
                        diffs.first(),
                        diffs.last()
                    );
                }
            }
        }
        assert!(
            partial_frames > 0,
            "the fixture must exercise a partial redraw"
        );
    }
}

fn buttons(d: &Driver<Page>, label: &str) -> Vec<cpui::accesskit::Rect> {
    let mut found: Vec<_> = d
        .nodes()
        .into_iter()
        .filter(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
        .filter_map(|(_, node)| node.bounds())
        .collect();
    found.sort_by(|a, b| a.y0.total_cmp(&b.y0));
    found
}

fn middle(rect: cpui::accesskit::Rect) -> (f32, f32) {
    (
        ((rect.x0 + rect.x1) * 0.5) as f32,
        ((rect.y0 + rect.y1) * 0.5) as f32,
    )
}

#[test]
fn long_user_messages_fold_at_the_original_height_and_open_one_at_a_time() {
    let long = |name: &str| {
        (1..=16)
            .map(|line| format!("{name} line {line} of a long pasted prompt"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let (first, second) = (long("First"), long("Second"));
    let mut page = fixture(false, 1.);
    page.conversation.timeline.set(user(163, &first));
    page.conversation.timeline.set(user(164, &second));
    let mut d = driver(page, 900., 900.);
    let prefs = d.app.conversation.product.prefs.clone();
    let (show, less) = (
        assets::text(&prefs, "item.showFull"),
        assets::text(&prefs, "item.showLess"),
    );
    // A one-line message keeps its plain bubble.
    assert!(
        buttons(&d, &show).len() == 2 && buttons(&d, &less).is_empty(),
        "Only the two long messages fold"
    );
    for (message, toggle) in [
        (&first, buttons(&d, &show)[0]),
        (&second, buttons(&d, &show)[1]),
    ] {
        let body = text(&d, message).bounds().unwrap();
        assert!(
            (toggle.y0 - body.y0 - (user_message::FOLDED + 4.) as f64).abs() < 1.5,
            "The control must sit 4 pixels below the 176-pixel fold: text={body:?}, button={toggle:?}"
        );
        assert!(
            (toggle.x0 - body.x0).abs() < 1.,
            "The control starts at the text's edge: text={body:?}, button={toggle:?}"
        );
    }
    let second_toggle = buttons(&d, &show)[1];
    d.click_at(middle(second_toggle));
    for _ in 0..3 {
        d.frame();
    }
    assert_eq!(
        buttons(&d, &show).len(),
        1,
        "The first message stays folded"
    );
    let open = buttons(&d, &less);
    assert_eq!(open.len(), 1);
    let body = text(&d, &second).bounds().unwrap();
    assert!(
        body.y1 - body.y0 > 16. * 20.,
        "The opened message shows all 16 lines: {body:?}"
    );
    assert!(
        open[0].y0 >= body.y1 + 3.,
        "Show less follows the whole text: text={body:?}, button={open:?}"
    );
    d.click_at(middle(open[0]));
    for _ in 0..3 {
        d.frame();
    }
    assert_eq!(buttons(&d, &show).len(), 2);
    assert!(buttons(&d, &less).is_empty());
}

#[test]
fn dragging_the_scrollbar_to_the_top_loads_older_history() {
    let mut page = fixture(false, 1.);
    let c = &mut page.conversation;
    (c.has_more, c.history_before, c.snapshot_ready) = (true, Some(0), true);
    let mut d = driver(page, 900., 900.);
    assert!(
        !d.app.conversation.loading,
        "Opening at the latest message must not page in older history"
    );
    let input = d
        .node(
            Role::MultilineTextInput,
            &assets::text(&d.app.conversation.product.prefs, "native.messageLabel"),
        )
        .bounds()
        .unwrap();
    // The viewport ends 26 pixels above the input; at the end, the 24-pixel thumb sits 2 pixels
    // above that, 2 pixels from the right edge.
    let thumb = (900. - 5., input.y0 as f32 - 26. - 2. - 12.);
    d.ctx.input.pointer = Some(thumb);
    d.frame();
    (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
    d.frame();
    for y in [600., 300., 60.] {
        d.ctx.input.pointer = Some((thumb.0, y));
        d.frame();
    }
    (d.ctx.input.released, d.ctx.input.down) = (true, false);
    d.frame();
    assert!(
        d.app.conversation.loading,
        "A scrollbar drag to the top must ask for the previous page without the wheel"
    );
}

fn text(d: &Driver<Page>, value: &str) -> Node {
    d.nodes()
        .into_iter()
        .find(|(_, node)| node.role() == Role::Label && node.value() == Some(value))
        .unwrap_or_else(|| panic!("Missing actual rendered text {value}"))
        .1
}

fn assert_geometry(d: &Driver<Page>, user_text: &str, logical_width: f32) {
    const HORIZONTAL_PADDING: f64 = 14.;
    let first = text(d, FIRST).bounds().unwrap();
    let last = text(d, LAST).bounds().unwrap();
    assert!(
        (first.x0 - last.x0).abs() < 1. && (first.x1 - last.x1).abs() < 1.,
        "Final paragraph width changed beside its footer: first={first:?}, last={last:?}"
    );
    assert!(
        last.x1 - last.x0 > f64::from(logical_width * 0.7),
        "Final paragraph lost the available conversation width: {last:?}"
    );
    let user = text(d, user_text).bounds().unwrap();
    assert!(
        user.x1 - user.x0 + 2. * HORIZONTAL_PADDING <= (last.x1 - last.x0) * 0.8 + 1.5,
        "User bubble exceeds the 80% maximum: user={user:?}, paragraph={last:?}"
    );
    assert!(
        (user.x1 + HORIZONTAL_PADDING - last.x1).abs() < 1.5,
        "User bubble lost right alignment: user={user:?}, paragraph={last:?}"
    );
    let copy_answer = d
        .node(
            Role::Button,
            &assets::text(&d.app.conversation.product.prefs, "item.copyAnswer"),
        )
        .bounds()
        .unwrap();
    assert!(
        copy_answer.y0 >= last.y1,
        "Answer footer must be below the final paragraph: text={last:?}, footer={copy_answer:?}"
    );
    let copy_name = assets::text(&d.app.conversation.product.prefs, "common.copy");
    let user_copy = d
        .nodes()
        .into_iter()
        .filter(|(_, node)| node.role() == Role::Button && node.label() == Some(copy_name.as_str()))
        .filter_map(|(_, node)| node.bounds())
        .find(|bounds| bounds.y0 >= user.y1 && bounds.y0 < user.y1 + 48.)
        .unwrap_or_else(|| panic!("No copy footer below user message {user:?}"));
    assert!(
        (user_copy.x1 - last.x1).abs() < 2.,
        "User footer should share the conversation right edge: text={last:?}, footer={user_copy:?}"
    );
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
    assert_eq!(
        previews(&d),
        0,
        "The first turn is out of view at the start"
    );
    d.ctx.input.pointer = Some(first);
    for _ in 0..2 {
        d.frame();
    }
    assert_eq!(
        previews(&d),
        1,
        "Hovering the first tick previews its label"
    );
    (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
    d.frame();
    (d.ctx.input.released, d.ctx.input.down) = (true, false);
    d.frame();
    d.ctx.input.pointer = Some((450., 300.));
    for _ in 0..4 {
        d.frame();
    }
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
    d.app.conversation.product.find_open = true;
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
                Some(user_message::visible_text(&message).as_str())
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
        // The same widget also renders without folding in previews. Reuse
        // its position to check that narrowing the pane actually adds lines.
        d.app.folds = None;
        for value in [id.clone(), format!("`{id}`")] {
            d.app.text = value;
            let mut previous = 0.;
            for w in [width, width * 0.55] {
                d.app.width = w;
                for _ in 0..3 {
                    d.frame();
                }
                let label = d.first(Role::Label);
                let bounds = label.bounds().unwrap();
                assert_eq!(label.value(), Some(id.as_str()));
                assert!(bounds.x1 <= f64::from(w - size + 1.), "{name} {bounds:?}");
                assert!(bounds.height() > previous, "{name} {bounds:?}");
                previous = bounds.height();
            }
        }
    }
}

/// An empty gutter exposes paint leaks. Check the accessible bounds too,
/// since a scroll view can hide text and controls laid out past its edge.
#[test]
fn long_content_stays_inside_narrow_panels() {
    struct Panel {
        app: Conversation,
        kind: &'static str,
        block: Block,
        tool: tool_log::Tool,
        error: String,
        width: f32,
    }
    impl App for Panel {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let theme = ui.theme();
            assets::set_current(&self.app.product.prefs, theme.is_dark());
            ui.column().fill().bg(theme.background).children(|ui| {
                ui.column()
                    .w(self.width)
                    .h_fill()
                    .gap(0)
                    .children(|ui| match self.kind {
                        "agents" => self.app.settings_ui(ui),
                        "child" => self.app.child_ui(ui),
                        "workspace" => self.app.workspace_ui(ui),
                        "attachment" => user_message::attachment(ui, &self.error),
                        "load-error" | "terminal" => {
                            let failure = application::ToolLoad::Failed(self.error.clone());
                            work_log::body(
                                ui,
                                &mut self.tool,
                                "audit",
                                Some(&failure),
                                tool_log::Options {
                                    cwd: "",
                                    wrap: true,
                                    connected: false,
                                    running: false,
                                    surface: tool_log::Surface::Inline,
                                },
                                false,
                            );
                        }
                        _ => {
                            paint_block(
                                ui,
                                &self.block,
                                &mut self.app.math,
                                &mut self.app.inline_images,
                                "",
                            );
                        }
                    });
            });
        }
    }
    let long = "abcdefghij".repeat(15);
    let error = format!("Cannot read C:\\projects\\{long}.rs");
    let run = |text: &str| Run {
        text: text.into(),
        ..Run::default()
    };
    let math = "x+".repeat(48) + "y";
    let mut failures = Vec::new();
    for (panel, dpi, scale, theme, suffix) in [
        (310., 1.25, 1., Theme::light(), ""),
        (384., 1.5, 1.5, Theme::dark(), "-large"),
        (264., 1., 1., Theme::light(), "-compact"),
    ] {
        for (kind, block) in [
            ("agents", Block::TurnEnd),
            (
                "list",
                document::markdown(&format!("> - {long}")).pop().unwrap(),
            ),
            (
                "deep",
                document::markdown(&format!("{}{}", "> ".repeat(26), long))
                    .pop()
                    .unwrap(),
            ),
            (
                "mdtable",
                document::markdown(&format!("|file|right|\n|---|---|\n|{long}|data|"))
                    .pop()
                    .unwrap(),
            ),
            (
                "image",
                Block::Image(Rc::new(RefCell::new(Picture::Still(
                    cpui::Bitmap::from_rgba(320, 180, vec![128; 320 * 180 * 4]).unwrap(),
                )))),
            ),
            (
                "notice",
                Block::Notice(arco_proto::NoticeLevel::Warning, error.clone()),
            ),
            ("note", Block::Note(error.clone())),
            ("tool-text", Block::Tool(error.clone())),
            (
                "header",
                Block::CodeHeader(long.clone(), "fn main() {}".into()),
            ),
            ("attachment", Block::TurnEnd),
            ("workspace", Block::TurnEnd),
            ("child", Block::TurnEnd),
            ("load-error", Block::TurnEnd),
            ("terminal", Block::TurnEnd),
            ("reply", Block::Paragraph(vec![run(&long)].into(), 14.)),
            (
                "inline",
                Block::Paragraph(
                    vec![
                        run("检查 "),
                        Run {
                            code: true,
                            ..run(&long)
                        },
                    ]
                    .into(),
                    14.,
                ),
            ),
            ("code", Block::Highlighted(vec![run(&long)])),
            (
                "table",
                Block::Table(vec![vec![run(&long)], vec![run("boundary")]].into(), false),
            ),
            ("live", Block::Live(long.clone())),
            (
                "math",
                Block::Paragraph(
                    vec![
                        run("Formula "),
                        Run {
                            math: true,
                            ..run(&math)
                        },
                        run(" end"),
                    ]
                    .into(),
                    14.,
                ),
            ),
            ("display", Block::Formula(math.clone())),
            (
                "fallback",
                Block::Formula(format!("\\badcommand{{{long}}}")),
            ),
        ] {
            let mut app = crate::render_tests::conversation_fixture();
            app.workspace.tab = "files".into();
            app.workspace.error = error.clone();
            app.child.id = "test:failure".into();
            app.child_history_failed(history_load::Kind::Open, error.clone());
            let mut call: arco_proto::ToolCall = serde_json::from_value(json!({
                "callId":"abc", "kind":"execute", "title":"Command", "status":"completed",
                "content":[], "locations":[], "childThreadIds":[]
            }))
            .unwrap();
            call.content.push(arco_proto::ToolContent::Terminal {
                command: Some(long.clone()),
                cwd: None,
                output: long.clone(),
                output_deferred: Some(kind == "load-error"),
                exit_code: Some(0),
            });
            let width = match kind {
                "agents" => panel + 360.,
                "image" => panel * 0.55,
                _ => panel,
            };
            if kind == "agents" {
                app.product.settings_page = Some("agents".into());
                app.product.prefs["sidebarCollapsed"] = json!(true);
                app.product.agents = serde_json::from_value(json!([{
                "id":"fixture","name":long,"version":long,"kind":"codex","installed":true,
                "auth":{"state":"ok","methods":[],"account":long},
                "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
            }])).unwrap();
            }
            let mut d = Driver {
                r: Offscreen::with_fonts(
                    width + 150.,
                    500.,
                    dpi,
                    &assets::fonts(&app.product.prefs),
                )
                .unwrap(),
                ctx: Context::new(Theme {
                    motion: 0.,
                    ..theme
                }),
                app: Panel {
                    app,
                    kind,
                    block,
                    tool: tool_log::Tool::new(call),
                    error: error.clone(),
                    width,
                },
            };
            d.ctx.set_system_text_scale(scale);
            for _ in 0..6 {
                d.frame();
            }
            let img = d.r.snapshot();
            let edge = (width * dpi).ceil() as usize;
            let background = img.pixels[img.width as usize - 1];
            let leaked = img
                .pixels
                .chunks_exact(img.width as usize)
                .any(|row| row[edge + 1..].iter().any(|&pixel| pixel != background));
            // Display math has a deliberately wider, horizontally scrollable bitmap.
            let nodes = d.nodes();
            let clipped = kind != "display"
                && nodes
                    .iter()
                    .filter_map(|(_, node)| node.bounds())
                    .any(|bounds| bounds.x1 > f64::from(width) + 1.);
            if leaked || clipped {
                failures.push(format!("{kind}{suffix} leaked={leaked} clipped={clipped}"));
            }
            if kind == "agents" {
                assert!(nodes.iter().any(|(_, n)| n.role() == Role::Switch));
            }
            if kind == "terminal" {
                assert_eq!(
                    nodes
                        .iter()
                        .filter(|(_, n)| n.value() == Some(&long)
                            && n.bounds().is_some_and(|b| b.height() > 35.))
                        .count(),
                    2
                );
            }
            crate::render_tests::save(&d.r, &format!("bounds-{kind}{suffix}"));
        }
    }
    assert!(
        failures.is_empty(),
        "content outside the panel: {failures:?}"
    );
}
