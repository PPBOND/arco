use super::*;
use crate::{
    browser::test_view::{pump, with_view},
    test_driver::Driver,
};
use cpui::{Waker, accesskit::Role};
use serde_json::json;
use windows::core::w;

struct Fixture(Conversation);
impl cpui::App for Fixture {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        assets::set_current(&self.0.product.prefs, ui.theme().is_dark());
        self.0.web_comment_card(ui);
    }
}
fn editor(quote: WebQuote) -> Driver<Fixture> {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.connected = true;
    app.product.agents.push(serde_json::from_value(json!({"id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}})).unwrap());
    app.drafts
        .insert(app.selected.clone(), "保留已有草稿".into());
    app.web_comment = Some(Box::new(Editor::new(
        &app,
        "https://example.org/guide".into(),
        quote,
    )));
    let mut browser = super::super::Browser::new(true);
    browser.add(None);
    app.browser = Some(Box::new(browser));
    let height = if matches!(app.web_comment.as_ref().unwrap().quote, WebQuote::Image(_)) {
        240.
    } else {
        184.
    };
    let mut driver = Driver::with_size(Fixture(app), 368., height);
    driver.frame();
    driver
}

#[test]
fn selection_joins_the_current_draft_and_survives_serialization() {
    assert_eq!(
        source("https://example.org/guide?token=private#hash").unwrap(),
        "https://example.org/guide"
    );
    assert!(source("file:///private").is_none());
    let mut d = editor(WebQuote::Text(
        "选中文字或图片，随时将批注添加到消息框。".into(),
    ));
    d.type_text("这里能补一个具体示例吗？");
    d.frame();
    crate::render_tests::save(&d.r, "web-comment-text");
    d.ctx.set_theme(cpui::Theme {
        motion: 0.,
        ..cpui::Theme::dark()
    });
    d.frame();
    crate::render_tests::save(&d.r, "web-comment-text-dark");
    d.click(Role::Button, assets::t("links.stage"));
    let app = &mut d.app.0;
    assert!(app.web_comment.is_none());
    assert!(app.product.pending_sends.is_empty());
    assert_eq!(app.drafts[&app.selected], "保留已有草稿");
    let notes = &app.product.composer.reviews[&app.selected];
    let saved = serde_json::to_value(notes).unwrap();
    assert_eq!(&serde_json::from_value::<Vec<Draft>>(saved).unwrap(), notes);
    app.send_draft();
    let crate::application::Pending::Sent { params, .. } = &app.product.pending[&app.product.next]
    else {
        panic!()
    };
    assert_eq!(
        params["content"][0]["text"],
        "保留已有草稿\n\nhttps://example.org/guide\n> 选中文字或图片，随时将批注添加到消息框。\n这里能补一个具体示例吗？"
    );
}
#[test]
fn page_comment_stays_in_the_new_child_draft() {
    let mut d = editor(WebQuote::Text("quote".into()));
    let app = &mut d.app.0;
    app.new_child("codex:parent", "C:/fixture".into());
    let mut form = Editor::new(
        app,
        "https://example.org/".into(),
        WebQuote::Text("quote".into()),
    );
    form.text = "only for this child".into();
    app.web_comment = Some(Box::new(form));
    d.frame();
    d.click(Role::Button, assets::t("links.stage"));
    let app = &d.app.0;
    let reviews = &app.product.composer.reviews;
    assert_eq!(reviews[app.draft_owner()][0].text(), "only for this child");
    assert!(!reviews.contains_key(""));
}

#[test]
fn enter_stages_and_escape_dismisses() {
    let mut d = editor(WebQuote::Text(
        "使用浏览器中的文字或图片，快速添加批注到消息框。".into(),
    ));
    d.type_text("这一段需要精简");
    d.key(cpui::Key::Enter);
    assert!(d.app.0.web_comment.is_none());
    assert_eq!(d.app.0.product.composer.reviews[&d.app.0.selected].len(), 1);
    let mut d = editor(WebQuote::Text("test".into()));
    d.key(cpui::Key::Escape);
    assert!(d.app.0.web_comment.is_none());
}

#[test]
fn shift_enter_and_outside_click_keep_the_draft_unsubmitted() {
    let mut d = editor(WebQuote::Text("one".into()));
    d.ctx.set_window_focused(true);
    d.type_text("line");
    d.ctx.input.shift = true;
    d.key(cpui::Key::Enter);
    assert!(d.app.0.web_comment.as_ref().unwrap().text.contains('\n'));
    d.click_at((362., 180.));
    assert!(d.app.0.web_comment.is_none());
    assert!(d.app.0.product.composer.reviews.is_empty());
}

#[test]
fn web_chip_edits_in_place_without_touching_the_message() {
    struct Composer(Conversation);
    impl cpui::App for Composer {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            assets::set_current(&self.0.product.prefs, false);
            ui.column()
                .w_fill()
                .p(16)
                .children(|ui| self.0.composer(ui, 0.));
        }
    }
    let mut app = crate::render_tests::conversation_fixture();
    app.product.connected = true;
    app.drafts
        .insert(app.selected.clone(), "帮我整理以下两处修改。".into());
    for (id, text, quote) in [
        ("a", "补一个例子", WebQuote::Text("在网页中添加批注".into())),
        (
            "b",
            "换成深色图标",
            WebQuote::Image("https://example.org/logo.png".into()),
        ),
    ] {
        app.stage_comment(
            app.selected.clone(),
            Draft::Web {
                id: id.into(),
                page: "https://example.org/guide".into(),
                quote,
                text: text.into(),
            },
        );
    }
    let mut d = Driver::with_size(Composer(app), 680., 340.);
    d.frame();
    crate::render_tests::save(&d.r, "web-comment-chips");
    d.click(Role::Button, "补一个例子");
    assert!(
        d.app.0.web_comment.is_some(),
        "clicking the chip should open its editor"
    );
    let mut popup = Driver::with_size(Fixture(d.app.0), 368., 184.);
    popup.frame();
    assert_eq!(popup.app.0.web_comment.as_ref().unwrap().text, "补一个例子");
    popup.app.0.web_comment.as_mut().unwrap().text = "举例说明".into();
    popup.click(Role::Button, assets::t("common.save"));
    let app = popup.app.0;
    let notes = &app.product.composer.reviews[&app.selected];
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0].text(), "举例说明");
    assert_eq!(notes[1].text(), "换成深色图标");
    let mut d = Driver::with_size(Composer(app), 900., 600.);
    d.frame();
    d.click(Role::Button, assets::t("common.close"));
    let app = d.app.0;
    assert_eq!(app.product.composer.reviews[&app.selected].len(), 1);
    assert_eq!(app.product.composer.reviews[&app.selected][0].id(), "b");
    assert_eq!(app.drafts[&app.selected], "帮我整理以下两处修改。");
    assert!(app.product.pending_sends.is_empty());
}

#[test]
fn card_near_the_bottom_right_stays_in_the_main_window() {
    let mut d = editor(WebQuote::Text("Selection".into()));
    d.app.0.web_comment.as_mut().unwrap().anchor = cpui::Rect::new(355., 173., 1., 10.);
    for _ in 0..3 {
        assert!(d.frame().open_windows.is_empty());
    }
    let rect = d.app.0.web_comment.as_ref().unwrap().bounds.unwrap();
    assert!(rect.x >= 0. && rect.x + rect.w <= 368.);
    assert!(rect.y >= 0. && rect.y + rect.h < 173.);
    d.app.0.web_comment.as_mut().unwrap().anchor = cpui::Rect::new(16., 4., 120., 20.);
    for _ in 0..3 {
        assert!(d.frame().open_windows.is_empty());
    }
    let rect = d.app.0.web_comment.as_ref().unwrap().bounds.unwrap();
    assert!(rect.y > 24., "card should start below the entire selection");
}

#[test]
fn cancel_and_switch_never_move_a_comment_between_threads() {
    for switch in [true, false] {
        let mut d = editor(WebQuote::Text("quote".into()));
        d.type_text("comment");
        if switch {
            d.app.0.selected = "other".into();
            d.frame();
        } else {
            d.click(Role::Button, assets::t("common.cancel"));
        }
        assert!(d.app.0.web_comment.is_none());
        assert!(d.app.0.product.composer.reviews.is_empty());
    }
}

#[test]
fn unavailable_image_keeps_the_source_and_comment_without_an_attachment() {
    let mut d = editor(WebQuote::Image("https://example.org/missing.png".into()));
    d.type_text("查看来源");
    d.click(Role::Button, assets::t("links.stage"));
    let app = &d.app.0;
    assert!(
        app.product
            .composer
            .attachments
            .get(&app.selected)
            .is_none_or(Vec::is_empty)
    );
    let comment = &app.product.composer.reviews[&app.selected][0];
    assert!(
        comment
            .message()
            .contains("https://example.org/missing.png")
    );
    assert_eq!(comment.text(), "查看来源");
}

#[test]
fn picture_uses_the_regular_attachment_queue() {
    let mut d = editor(WebQuote::Image("https://example.org/arco.png".into()));
    let form = d.app.0.web_comment.as_mut().unwrap();
    use base64::Engine;
    let png = base64::engine::general_purpose::STANDARD.encode(assets::APP_MARK);
    form.image = Some(ContentBlock::Image {
        mime_type: "image/png".into(),
        data: Some(png.clone()),
        uri: None,
    });
    form.attach = true;
    d.frame();
    d.type_text("这个图标的主色是什么？");
    d.frame();
    pump(|| {
        d.frame();
        d.app
            .0
            .web_comment
            .as_ref()
            .unwrap()
            .preview
            .as_ref()
            .is_some_and(|p| !p.loading())
    });
    crate::render_tests::save(&d.r, "web-comment-image");
    d.ctx.set_theme(cpui::Theme {
        motion: 0.,
        ..cpui::Theme::dark()
    });
    d.frame();
    crate::render_tests::save(&d.r, "web-comment-image-dark");
    d.click(Role::Button, assets::t("links.stage"));
    let app = &mut d.app.0;
    assert!(app.product.pending_sends.is_empty());
    assert_eq!(
        app.product
            .composer
            .attachments
            .get(&app.selected)
            .unwrap()
            .len(),
        1
    );
    app.send_draft();
    let crate::application::Pending::Sent { params, .. } = &app.product.pending[&app.product.next]
    else {
        panic!()
    };
    assert_eq!(params["content"][1]["data"], png);
    assert!(
        params["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("arco.png")
    );
}

#[test]
fn a_comment_on_a_whole_page_quotes_nothing() {
    let mut d = editor(WebQuote::Text(String::new()));
    let shown = |name: &str| {
        let nodes = d.nodes().into_iter();
        nodes
            .filter(|(_, node)| [node.label(), node.value()].contains(&Some(name)))
            .count()
    };
    assert_eq!(
        (shown("guide"), shown(assets::t("links.wholePage"))),
        (1, 1)
    );
    d.type_text("导航太长了");
    d.click(Role::Button, assets::t("links.stage"));
    let app = &d.app.0;
    let comment = &app.product.composer.reviews[&app.selected][0];
    assert_eq!(comment.message(), "https://example.org/guide\n导航太长了");
    assert_eq!(comment.label(false), "https://example.org/guide");
}

/// Shows a page with a passage, a picture, a line with bold words, an online document and a chart,
/// each at a place of its own.
fn show_page(view: &wry::WebView) -> tempfile::TempDir {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY, ICoreWebView2_3,
    };
    let fixture = tempfile::tempdir().unwrap();
    let dir = fixture.path();
    std::fs::write(dir.join("image.png"), assets::APP_MARK).unwrap();
    // Everything is in view at twice the size, too.
    let page = r#"<style>body{margin:0;height:100vh}p{margin:0;font:14px/20px sans-serif}
        img,section,canvas{position:absolute;left:0;height:20px;width:200px}</style>
        <p>Selected text<br>Last line</p><img src="image.png" style="top:50px">
        <section style="top:80px" onclick="document.title='clicked'">Plain <b>bold</b> words</section>
        <section style="top:110px" contenteditable>An online document</section>
        <canvas style="top:140px" id="chart" class="wide"></canvas>
        <script>onload=()=>{getSelection().selectAllChildren(document.querySelector('p'));document.title='ready'}</script>"#;
    std::fs::write(dir.join("index.html"), page).unwrap();
    let web = view.webview();
    // SAFETY: the test runs on the window's owner thread.
    unsafe {
        web.cast::<ICoreWebView2_3>()
            .unwrap()
            .SetVirtualHostNameToFolderMapping(
                w!("fixture.test"),
                &HSTRING::from(dir.as_os_str()),
                COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY,
            )
            .unwrap();
    }
    view.load_url("https://fixture.test/index.html").unwrap();
    pump(|| page_title(view) == "ready");
    fixture
}

fn page_title(view: &wry::WebView) -> String {
    let mut title = PWSTR::null();
    // SAFETY: read a WebView2-allocated title on the UI thread.
    unsafe { view.webview().DocumentTitle(&mut title) }.unwrap();
    take_pwstr(title)
}

/// Chooses the first item of each menu at once, which is Arco's, in place of showing it.
fn choose_first(view: &wry::WebView) {
    let mut token = 0;
    // SAFETY: this test-only callback runs on the window's owner thread.
    unsafe {
        view.webview()
            .cast::<ICoreWebView2_11>()
            .unwrap()
            .add_ContextMenuRequested(
                &ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
                    let args = args.unwrap();
                    args.SetHandled(true)?;
                    let item = args.MenuItems()?.GetValueAtIndex(0)?;
                    let mut id = 0;
                    item.CommandId(&mut id)?;
                    args.SetSelectedCommandId(id)
                })),
                &mut token,
            )
            .unwrap();
    }
}

/// Moves the mouse there and presses and releases a button.
fn mouse(view: &wry::WebView, button: &str, x: i32, y: i32) {
    let held = if button == "right" { 2 } else { 1 };
    for event in ["mouseMoved", "mousePressed", "mouseReleased"] {
        let moved = event == "mouseMoved";
        let (sent, ack) = std::sync::mpsc::channel();
        image::call(
            &view.webview(),
            w!("Input.dispatchMouseEvent"),
            json!({"type":event,"x":x,"y":y,"button": if moved {"none"} else {button},
                "buttons": if event=="mousePressed" {held} else {0}, "clickCount": if moved {0} else {1}}),
            move |value| {
                let _ = sent.send(value);
            },
        )
        .unwrap();
        // A page that chooses an element answers a press only when it is over.
        let start = std::time::Instant::now();
        pump(|| ack.try_recv().is_ok() || start.elapsed().as_millis() > 400);
    }
}

fn wait_for<T>(mut read: impl FnMut() -> Option<T>) -> T {
    let mut value = None;
    pump(|| {
        value = read();
        value.is_some()
    });
    value.unwrap()
}

#[test]
#[ignore = "requires a Windows desktop with WebView2"]
fn native_context_menu_captures_selection_and_cached_picture() {
    with_view(|view, _| {
        let inbox = Inbox::default();
        install(&view, inbox.clone(), Waker::new(|| {})).unwrap();
        choose_first(&view);
        let _files = show_page(&view);
        let ask = |y: i32| {
            mouse(&view, "right", 20, y);
            let pick = wait_for(|| inbox.take());
            assert_eq!(pick.page, "https://fixture.test/index.html");
            let bounds = (0, 0, 640, 480);
            let point = (pick.point.x, pick.point.y);
            let found = measure(&view, pick.quote.as_ref(), point, bounds, 1.).unwrap();
            let found = wait_for(|| found.try_recv().ok());
            let anchor = found.anchor.unwrap();
            assert!(anchor.y + anchor.h > y as f32, "{anchor:?}");
            (pick.quote, found.text, anchor)
        };
        let (quote, _, anchor) = ask(10);
        let Some(WebQuote::Text(text)) = quote else {
            panic!()
        };
        assert!(text.starts_with("Selected text") && text.ends_with("Last line"));
        assert!(
            anchor.y + anchor.h >= 44.,
            "the first line must not be used as the bottom edge: {anchor:?}"
        );
        let (quote, _, _) = ask(60);
        let Some(WebQuote::Image(url)) = quote else {
            panic!()
        };
        assert_eq!(url, "https://fixture.test/image.png");
        let image = image::cached(&view, &url).unwrap();
        let block = wait_for(|| image.try_recv().ok());
        assert!(matches!(block, ContentBlock::Image { mime_type, .. } if mime_type == "image/png"));
        // Nothing is selected in these places, so the page says what is there.
        for (y, words) in [
            (90, "Plain bold words"),
            (120, "An online document"),
            (150, "<canvas#chart.wide>"),
            (180, ""),
        ] {
            let (quote, text, _) = ask(y);
            assert!(quote.is_none(), "{words}");
            assert_eq!(text.as_deref(), Some(words));
        }
        // The words that are quoted are selected now, also in a page that can be edited.
        ask(120);
        let (quote, _, _) = ask(120);
        assert_eq!(quote, Some(WebQuote::Text("An online document".into())));
    });
}

#[test]
#[ignore = "requires a Windows desktop with WebView2"]
fn a_click_chooses_what_a_comment_is_about_without_reaching_the_page() {
    with_view(|view, _| {
        let _files = show_page(&view);
        let inbox = Inbox::default();
        let picking = Picking::start(&view, inbox.clone(), Waker::new(|| {})).unwrap();
        // The page takes a moment to turn into something to choose from.
        let start = std::time::Instant::now();
        pump(|| start.elapsed().as_millis() > 500);
        mouse(&view, "left", 20, 90);
        let pick = wait_for(|| inbox.take());
        assert!(picking.over());
        assert_eq!(pick.page, "https://fixture.test/index.html");
        assert_eq!(pick.quote, Some(WebQuote::Text("Plain bold words".into())));
        let [_, top, bottom] = pick.place.unwrap();
        assert!(top > 70. && bottom > top, "{top} {bottom}");
        assert_eq!(page_title(&view), "ready", "the page has seen no click");
        drop(picking);
        pump(|| {
            mouse(&view, "left", 20, 90);
            page_title(&view) == "clicked"
        });
    });
}

/// From the right click to the message for the agent, with the page in Arco's own pane.
#[test]
#[ignore = "requires a Windows desktop with WebView2"]
fn a_right_click_in_the_pane_ends_in_the_message() {
    struct Window(Conversation);
    impl cpui::App for Window {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    with_view(|view, _| {
        let inbox = Inbox::default();
        install(&view, inbox.clone(), Waker::new(|| {})).unwrap();
        choose_first(&view);
        let _files = show_page(&view);
        let mut app = crate::render_tests::conversation_fixture();
        app.product.connected = true;
        let mut browser = crate::browser::Browser::new(true);
        browser.tabs.push(crate::browser::Tab {
            view: Some(view),
            comment: inbox,
            ..Default::default()
        });
        app.browser = Some(Box::new(browser));
        let mut d = Driver::with_size(Window(app), 1460., 820.);
        for _ in 0..4 {
            d.frame();
        }
        let view = |d: &Driver<Window>| {
            let tab = &d.app.0.browser.as_ref().unwrap().tabs[0];
            std::ptr::from_ref(tab.view.as_ref().unwrap())
        };
        for (y, words, note) in [
            (90, "Plain bold words", "太长了"),
            (120, "An online document", "补上日期"),
        ] {
            // SAFETY: the tab keeps its view while the test runs.
            mouse(unsafe { &*view(&d) }, "right", 20, y);
            pump(|| {
                d.frame();
                let form = d.app.0.web_comment.as_ref();
                form.is_some_and(|form| form.quote.preview() == words && form.bounds.is_some())
            });
            assert!(d.app.0.browser.as_ref().unwrap().tabs[0].hidden.is_none());
            d.type_text(note);
            d.frame();
            crate::render_tests::save(&d.r, "web-comment-in-pane");
            d.click(Role::Button, assets::t("links.stage"));
            for _ in 0..3 {
                d.frame();
            }
            assert!(d.app.0.web_comment.is_none());
        }
        let app = &d.app.0;
        let notes = app.product.composer.reviews[&app.selected].iter();
        let sent: Vec<_> = notes.map(Draft::message).collect();
        let page = "https://fixture.test/index.html";
        assert_eq!(
            sent,
            [
                format!("{page}\n> Plain bold words\n太长了"),
                format!("{page}\n> An online document\n补上日期"),
            ]
        );
    });
}
