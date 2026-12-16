use super::*;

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
        verify_text_layout(d, width, token);
    }
}

fn verify_text_layout(
    d: crate::test_driver::Driver<crate::conversation_layout_tests::Page>,
    width: f32,
    token: String,
) {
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

#[test]
fn jump_latest_floats_above_the_composer_in_the_chat_viewport_without_consuming_selection_or_layout()
 {
    for (width, dpi, zoom, font_size, preview, dark) in [
        (900., 1., 1., 14., false, false),
        (420., 1.25, 1., 14., false, false),
        (900., 1.25, 1.5, 15.5, false, false),
        (1200., 1.25, 1., 15.5, true, false),
        (1200., 1.25, 1., 15.5, true, true),
    ] {
        let mut d = jump_fixture(width, dpi, zoom, font_size, preview, dark);
        let label = assets::text(&d.app.conversation.product.prefs, "thread.jumpLatest");
        let jump = detach_latest(&mut d, &label, width, zoom, preview);
        check_unseen_dot(&mut d, jump, &label, dpi, zoom);
        select_across_blocks(&mut d);
        click_latest(&mut d, jump, &label, width, zoom, preview);
    }
}

const SELECT_FIRST: &str = "Selection first paragraph.";
const SELECT_SECOND: &str = "Selection second paragraph.";
fn jump_fixture(
    width: f32,
    dpi: f32,
    zoom: f32,
    font_size: f32,
    preview: bool,
    dark: bool,
) -> Driver<Page> {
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
    d
}
fn button_count(d: &Driver<Page>, label: &str) -> usize {
    d.nodes()
        .iter()
        .filter(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
        .count()
}
fn detach_latest(
    d: &mut Driver<Page>,
    label: &str,
    width: f32,
    zoom: f32,
    preview: bool,
) -> cpui::accesskit::Rect {
    let input_label = assets::text(&d.app.conversation.product.prefs, "native.messageLabel");
    assert_eq!(
        button_count(d, label),
        0,
        "Following the latest must hide the floating button"
    );
    let composer = d
        .node(Role::MultilineTextInput, &input_label)
        .bounds()
        .unwrap();
    let chat_center = (composer.x0 + composer.x1) * 0.5;
    let header = text(d, "Parity fixture").bounds().unwrap();
    d.ctx.input.pointer = Some((chat_center as f32, 100.));
    d.ctx.input.scroll = -1_000_000.;
    for _ in 0..4 {
        d.frame();
    }
    assert_eq!(
        button_count(d, label),
        1,
        "Exactly one jump control belongs to the scroll viewport"
    );
    let jump = d.node(Role::Button, label).bounds().unwrap();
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
        text(d, "Parity fixture").bounds().unwrap(),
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
    check_jump_position(jump, composer, header, chat_center, width, zoom, preview);
    jump
}
fn check_jump_position(
    jump: cpui::accesskit::Rect,
    composer: cpui::accesskit::Rect,
    header: cpui::accesskit::Rect,
    chat_center: f64,
    width: f32,
    zoom: f32,
    preview: bool,
) {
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
}
fn check_unseen_dot(
    d: &mut Driver<Page>,
    jump: cpui::accesskit::Rect,
    label: &str,
    dpi: f32,
    zoom: f32,
) {
    // New content out of view lights a dot on the button's corner.
    let dot = |d: &Driver<Page>| {
        let image = d.r.snapshot();
        let scale = f64::from(dpi * zoom);
        let (x, y) = ((jump.x1 - 4.5) * scale, (jump.y0 + 4.5) * scale);
        image.pixels[y as usize * image.width as usize + x as usize]
    };
    let quiet = dot(d);
    d.app
        .conversation
        .timeline
        .set(user(170, "Arrives while reading older turns"));
    for _ in 0..3 {
        d.frame();
    }
    assert_ne!(quiet, dot(d), "Unseen content shows the dot");
    assert_eq!(
        jump,
        d.node(Role::Button, label).bounds().unwrap(),
        "The dot does not move the button"
    );
}
fn select_across_blocks(d: &mut Driver<Page>) {
    let first = text(d, SELECT_FIRST).bounds().unwrap();
    let second = text(d, SELECT_SECOND).bounds().unwrap();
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
}
fn click_latest(
    d: &mut Driver<Page>,
    jump: cpui::accesskit::Rect,
    label: &str,
    width: f32,
    zoom: f32,
    preview: bool,
) {
    let jump_node = d.node(Role::Button, label);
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
    assert_eq!(button_count(d, label), 0);
    text(d, "Arrives while reading older turns");
    d.app
        .conversation
        .timeline
        .set(user(171, "Following continues after the jump"));
    for _ in 0..3 {
        d.frame();
    }
    text(d, "Following continues after the jump");
    assert_eq!(button_count(d, label), 0);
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
