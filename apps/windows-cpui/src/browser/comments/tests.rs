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
#[ignore = "requires a Windows desktop with WebView2"]
fn native_context_menu_captures_selection_and_cached_picture() {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY, ICoreWebView2_3,
    };
    with_view(|view, _| {
        let inbox = Inbox::default();
        let wake = Waker::new(|| {});
        install(&view, inbox.clone(), wake.clone()).unwrap();
        let fixture = tempfile::tempdir().unwrap();
        let dir = fixture.path();
        std::fs::write(dir.join("image.png"), assets::APP_MARK).unwrap();
        std::fs::write(dir.join("index.html"),r#"<style>body{margin:0}p{margin:0;height:60px;font-size:24px}</style><p>Selected text<br>Last line</p><img src="image.png" width=100 height=100><script>onload=()=>{getSelection().selectAllChildren(document.querySelector('p'));document.title='ready'}</script>"#).unwrap();
        let web = view.webview();
        // SAFETY: these test-only callbacks run on the window's owner thread.
        unsafe {
            web.cast::<ICoreWebView2_3>()
                .unwrap()
                .SetVirtualHostNameToFolderMapping(
                    w!("fixture.test"),
                    &HSTRING::from(dir.as_os_str()),
                    COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY,
                )
                .unwrap();
            let mut token = 0;
            web.cast::<ICoreWebView2_11>()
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
        view.load_url("https://fixture.test/index.html").unwrap();
        pump(|| {
            let mut title = PWSTR::null();
            // SAFETY: read a WebView2-allocated title on the UI thread.
            unsafe { web.DocumentTitle(&mut title) }.unwrap();
            take_pwstr(title) == "ready"
        });
        for y in [12, 90] {
            // Finish hit testing in the new document before pressing and releasing the button.
            for event in ["mouseMoved", "mousePressed", "mouseReleased"] {
                let (sent, ack) = std::sync::mpsc::channel();
                image::call(
                    &web,
                    w!("Input.dispatchMouseEvent"),
                    json!({"type":event,"x":20,"y":y,"button": if event=="mouseMoved" {"none"} else {"right"},
                        "buttons": if event=="mousePressed" {2} else {0}, "clickCount": if event=="mouseMoved" {0} else {1}}),
                    move |value| { let _ = sent.send(value); },
                )
                .unwrap();
                let mut result = None;
                pump(|| {
                    result = ack.try_recv().ok();
                    result.is_some()
                });
                assert!(
                    result.unwrap().is_object(),
                    "WebView2 rejected {event} at y={y}"
                );
            }
            let mut pick = None;
            pump(|| {
                pick = inbox.take();
                pick.is_some()
            });
            let pick = pick.unwrap();
            assert_eq!(pick.page, "https://fixture.test/index.html");
            let anchor_rx = measure(
                &view,
                y == 90,
                (pick.point.x, pick.point.y),
                (0, 0, 640, 480),
                1.,
            )
            .unwrap();
            let mut rect = None;
            pump(|| {
                rect = anchor_rx.try_recv().ok();
                rect.is_some()
            });
            let rect = rect.unwrap();
            assert!(rect.y + rect.h > y as f32, "{rect:?}");
            if y == 12 {
                let WebQuote::Text(text) = pick.quote else {
                    panic!()
                };
                assert!(text.starts_with("Selected text") && text.ends_with("Last line"));
                assert!(
                    rect.y + rect.h >= 50.,
                    "the first line must not be used as the bottom edge: {rect:?}"
                );
            } else {
                let WebQuote::Image(url) = pick.quote else {
                    panic!()
                };
                assert_eq!(url, "https://fixture.test/image.png");
                let rx = image::cached(&view, &url).unwrap();
                let mut result = None;
                pump(|| {
                    result = match rx.try_recv() {
                        Ok(block) => Some(block),
                        Err(std::sync::mpsc::TryRecvError::Empty) => None,
                        Err(err) => panic!("Image missing {err}"),
                    };
                    result.is_some()
                });
                assert!(
                    matches!(result,Some(ContentBlock::Image{mime_type,..}) if mime_type=="image/png")
                );
            }
        }
    });
}
