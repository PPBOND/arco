use super::*;

#[test]
fn image_paste_preview_copy_and_remove_preserve_text() {
    use crate::test_driver::{Driver, center};
    use cpui::{ClipboardImage, Key, Shortcut, accesskit::Role};
    struct Page(Conversation, Option<ClipboardImage>);
    impl App for Page {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            if let Some(image) = self.1.take() {
                ui.copy_image(image)
            }
            self.0.render(ui);
        }
    }
    let mut app = conversation_fixture();
    let owner = app.selected.clone();
    app.product.agents=serde_json::from_value(json!([{
        "id":"codex","name":"Codex","kind":"codex","installed":true,
        "auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
    }])).unwrap();
    app.drafts.insert(owner.clone(), "keep 已有文字".into());
    let mut d = Driver::with_size(Page(app, None), 1050., 780.);
    for _ in 0..5 {
        d.frame();
    }
    d.click(Role::MultilineTextInput, assets::t("native.messageLabel"));
    let png = include_bytes!("../../../desktop/icons/128x128.png");
    d.app.1 = ClipboardImage::from_png(png.as_slice());
    d.ctx.input.shortcuts.push(Shortcut::command('v'));
    d.ctx.input.text = "https://example.invalid/image.png".to_owned();
    d.frame();
    for _ in 0..8 {
        d.frame();
    }
    assert_eq!(d.app.0.drafts[&owner], "keep 已有文字");
    assert_eq!(d.app.0.product.composer.attachments[&owner].len(), 1);
    let label = format!("{} 1", assets::t("item.image"));
    let target = d.node(Role::Button, &label);
    save(&d.r, "composer-pasted-image");
    d.ctx.input.pointer = Some(center(&target));
    d.ctx.input.secondary = true;
    for _ in 0..10 {
        d.frame();
    }
    save(&d.r, "composer-image-menu");
    let copy = d.node(Role::MenuItem, crate::image_viewer::copy_label());
    let mut out = d.click_at(center(&copy));
    for _ in 0..50 {
        if out.clipboard_image.is_some() {
            break;
        }
        out = d.frame();
    }
    let copied = out.clipboard_image.expect("Copy original image");
    if let Some(dir) = std::env::var_os("ARCO_SNAPSHOT_DIR") {
        std::fs::write(
            std::path::PathBuf::from(dir).join("copied-fixture.png"),
            copied.png(),
        )
        .unwrap();
    }
    assert_eq!(copied.size(), (128, 128));
    assert_eq!(
        cpui::Bitmap::from_png(copied.png()).unwrap().rgba(),
        cpui::Bitmap::from_png(png).unwrap().rgba()
    );
    d.click(Role::Button, &label);
    for _ in 0..8 {
        d.frame();
    }
    d.node(Role::Dialog, assets::t("item.image"));
    save(&d.r, "composer-image-viewer");
    d.key(Key::Escape);
    d.frame();
    d.click(Role::Button, assets::t("composer.removeAttachment"));
    d.frame();
    assert!(!d.app.0.product.composer.attachments.contains_key(&owner));
    assert_eq!(d.app.0.drafts[&owner], "keep 已有文字");
}

#[cfg(windows)]
#[test]
#[ignore = "requires the private Windows test station with a known PNG, text and CF_HDROP"]
fn composer_reads_windows_fixture() {
    use crate::test_driver::Driver;
    use cpui::{Shortcut, accesskit::Role};
    assert_eq!(
        std::env::var("ARCO_TEST_CLIPBOARD").as_deref(),
        Ok("isolated")
    );
    let mut app = fixture();
    let owner = app.0.selected.clone();
    app.0.product.agents=serde_json::from_value(json!([{
        "id":"codex","name":"Codex","kind":"codex","installed":true,
        "auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
    }])).unwrap();
    app.0.drafts.insert(owner.clone(), "existing".into());
    let mut d = Driver::with_size(app, 1050., 780.);
    for _ in 0..5 {
        d.frame();
    }
    d.click(Role::MultilineTextInput, assets::t("native.messageLabel"));
    let (backend, mut requests) = crate::backend::Backend::recording();
    d.app.0.backend = Some(backend);
    d.app.0.product.connected = true;
    let files = std::env::var_os("ARCO_TEST_FILES").is_some();
    d.ctx.input.shortcuts.push(Shortcut::command('v'));
    if !files {
        d.ctx.input.text = "mixed clipboard text".into()
    }
    d.frame();
    d.frame();
    if let Ok(document) = std::env::var("ARCO_TEST_DOCUMENT") {
        assert_eq!(d.app.0.drafts[&owner], format!("existing @{document} "));
        assert!(d.app.0.product.composer.mentioned[&owner].contains(&document));
        save(&d.r, "composer-pasted-files");
    } else {
        assert_eq!(d.app.0.drafts[&owner], "existing");
    }
    if files {
        let mut paths = vec![];
        while let Ok(cmd) = requests.try_recv() {
            if let crate::backend::Command::Rpc(_, "workspace.readFile", params) = cmd {
                paths.push(params["path"].as_str().unwrap().to_owned());
            }
        }
        assert_eq!(paths.len(), 2);
        assert!(paths[0].ends_with("alpha.PNG") && paths[1].ends_with("图像.jpg"));
    } else {
        let attachments = &d.app.0.product.composer.attachments[&owner];
        assert_eq!(attachments.len(), 1);
        let ContentBlock::Image {
            data: Some(ref encoded),
            ..
        } = attachments[0]
        else {
            panic!("Expected PNG")
        };
        let bitmap = cpui::Bitmap::from_png(&STANDARD.decode(encoded).unwrap()).unwrap();
        let original =
            cpui::Bitmap::from_png(include_bytes!("../../../desktop/icons/128x128.png")).unwrap();
        assert_eq!(bitmap.size(), original.size());
        assert!(bitmap.rgba() == original.rgba());
    }
}

#[test]
fn sent_image_context_menu_copies_original() {
    use crate::test_driver::{Driver, center};
    use cpui::accesskit::Role;
    use std::time::{Duration, Instant};
    let mut d = Driver::with_size(fixture(), 1050., 1060.);
    let label = assets::t("native.previewImage");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !d
        .nodes()
        .iter()
        .any(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
    {
        assert!(Instant::now() < deadline, "Sent image did not decode");
        std::thread::sleep(Duration::from_millis(1));
        d.frame();
    }
    let image = d.node(Role::Button, label);
    d.ctx.input.pointer = Some(center(&image));
    d.ctx.input.secondary = true;
    for _ in 0..6 {
        d.frame();
    }
    let copy = d.node(Role::MenuItem, crate::image_viewer::copy_label());
    let out = d.click_at(center(&copy));
    assert_eq!(out.clipboard_image.unwrap().size(), (128, 128));
}

#[test]
fn composer_keeps_attachment_bytes_across_frames() {
    let mut app = fixture();
    let selected = app.0.selected.clone();
    let content = ContentBlock::Image {
        mime_type: "image/png".into(),
        data: Some("opaque attachment data".repeat(50_000)),
        uri: None,
    };
    app.0
        .product
        .composer
        .attachments
        .insert(selected.clone(), vec![content.clone()]);
    let _ = render(&mut app, 1152., 720.);
    assert_eq!(app.0.product.composer.attachments[&selected], [content]);
}

#[test]
fn composer_numbers_each_image_and_gives_it_its_own_remove_button() {
    let mut app = fixture();
    let selected = app.0.selected.clone();
    let image = ContentBlock::Image {
        mime_type: "image/png".into(),
        data: Some("AA==".into()),
        uri: None,
    };
    app.0
        .product
        .composer
        .attachments
        .insert(selected, vec![image.clone(), image]);
    let (state, _) = render(&mut app, 1152., 720.);
    let labels: Vec<String> = state
        .accessibility()
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label().map(str::to_owned))
        .collect();
    let name = crate::assets::t("item.image");
    assert!(labels.contains(&format!("{name} 1")), "{labels:?}");
    assert!(labels.contains(&format!("{name} 2")), "{labels:?}");
    let remove = crate::assets::t("composer.removeAttachment");
    assert_eq!(labels.iter().filter(|label| *label == remove).count(), 2);
}

#[test]
fn welcome_page_shows_recent_threads_and_keeps_primary_actions_visible() {
    for (w, h, dark, lang) in [
        (1152., 760., false, "zh"),
        (1060., 710., true, "zh"),
        (680., 520., false, "en"),
        (860., 650., false, "zh"),
    ] {
        let mut app = fixture();
        app.0.product.prefs = json!({"theme":if dark{"dark"}else{"light"},"language":lang,"themeId":"default","sidebarWidth":240,"projectExpanded":{"C:/fixture/workspace":true}});
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let template = app.0.product.thread.take().unwrap();
        app.0.selected.clear();
        app.0.product.connected = true;
        app.0.product.catalogue.loaded = true;
        app.0.replace_projects(serde_json::from_value(json!([{
            "path":"C:/fixture/workspace","name":"Arco","exists":true,"pinned":false,"hidden":false,"added":true,
            "threadCount":4,"rootThreadCount":4,"lastActivityAt":now,"lastRootActivityAt":now
        }])).unwrap());
        let titles = [
            "会话切换与上下文恢复",
            "优化工作区的文件搜索",
            "整理 Windows 安装包的图标资源",
            "不显示的归档会话",
        ];
        app.0.upsert(
            titles
                .iter()
                .enumerate()
                .map(|(n, title)| {
                    let mut t = template.clone();
                    if n > 0 {
                        t.id = format!("codex:recent-{n}");
                    }
                    if n == 1 {
                        t.agent_id = "claude".into();
                        t.id = "claude:recent".into();
                    }
                    t.archived = n == 3;
                    t.title = (*title).into();
                    t.child_count = 0;
                    t.updated_at = now - [180_000, 3_600_000, 86_400_000, 0][n];
                    t
                })
                .collect(),
        );
        let mut d = crate::test_driver::Driver::with_size(app, w, h);
        render_welcome(&mut d, lang, w, h, titles);
        assert_eq!(d.app.0.selected, template.id);
    }
}

fn render_welcome(
    d: &mut crate::test_driver::Driver<crate::render_tests::Fixture>,
    lang: &str,
    w: f32,
    h: f32,
    titles: [&str; 4],
) {
    use cpui::accesskit::Role;
    for _ in 0..5 {
        d.frame();
    }
    save(&d.r, &format!("welcome-{lang}-{w}"));
    let button = |label: &str| {
        d.nodes().into_iter().map(|(_, n)| n).find(|n| {
            n.role() == Role::Button
                && n.label() == Some(label)
                && n.bounds().is_some_and(|b| b.x0 > 220.)
        })
    };
    for key in ["sidebar.newThread", "sidebar.search", "sidebar.addProject"] {
        let label = assets::t(key);
        let bounds = button(label)
            .unwrap_or_else(|| panic!("missing {key} at {w}"))
            .bounds()
            .unwrap();
        assert!(
            bounds.x1 <= f64::from(w) + 1. && bounds.y0 > 0. && bounds.y1 < f64::from(h),
            "{bounds:?} at {w}"
        );
    }
    assert!(button(titles[3]).is_none());
    let recent = button(titles[0]).expect("recent action");
    d.click_node(&recent);
    d.frame();
}

#[test]
fn welcome_page_without_history_opens_search_and_new_thread() {
    use cpui::accesskit::Role;
    let mut app = fixture();
    app.0.selected.clear();
    app.0.product.thread = None;
    app.0.catalog.clear();
    app.0.product.catalogue.ids.clear();
    let mut d = crate::test_driver::Driver::with_size(app, 1040., 680.);
    for _ in 0..4 {
        d.frame();
    }
    save(&d.r, "welcome-first-run");
    for key in ["sidebar.search", "sidebar.newThread"] {
        let row = d
            .nodes()
            .into_iter()
            .map(|(_, n)| n)
            .find(|n| {
                n.role() == Role::Button
                    && n.label() == Some(assets::t(key))
                    && n.bounds().is_some_and(|b| b.x0 > 256.)
            })
            .unwrap();
        d.click_node(&row);
        for _ in 0..3 {
            d.frame();
        }
        if key == "sidebar.search" {
            assert!(d.nodes().iter().any(|(_, n)| n.role() == Role::Dialog));
            d.key(cpui::Key::Escape);
            for _ in 0..3 {
                d.frame();
            }
        }
    }
    assert!(d.app.0.product.new_thread_open);
}

#[test]
fn startup_empty_state_waits_for_an_explicit_new_conversation() {
    let mut app = fixture();
    app.0.selected.clear();
    app.0.product.thread = None;
    let (state, target) = render(&mut app, 1152., 720.);
    let tree = state.accessibility();
    save(&target, "startup-empty");
    assert_eq!(
        tree.nodes
            .iter()
            .filter(|(_, n)| n.role() == cpui::accesskit::Role::Button
                && n.label() == Some(assets::t("sidebar.newThread")))
            .count(),
        2
    );
    assert!(
        !tree
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some(crate::assets::t("native.messageLabel")))
    );
    app.0.new_thread(None);
    let (state, _) = render(&mut app, 1152., 720.);
    assert!(
        state
            .accessibility()
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some(crate::assets::t("native.messageLabel")))
    );
    app.0.open("codex:fixture".into());
    assert!(!app.0.product.new_thread_open);
}
