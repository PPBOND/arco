use super::*;
use arco_proto::{
    ConfigCategory, ConfigChoice, ConfigOption, ContentBlock, Item, ItemKind, rpc::Settings,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use cpui::{Context, Offscreen, Theme};
use serde_json::json;

struct Fixture(Conversation);
impl App for Fixture {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.render(ui);
    }
}
fn fixture() -> Fixture {
    let mut app = Conversation::default();
    app.product.prefs =
        json!({"language":"zh","theme":"light","themeId":"default","chatFontSize":14.0});
    app.product.settings = serde_json::to_value(Settings::default()).unwrap();
    app.product.ready = true;
    app.product.agent = "codex".into();
    let summary:ThreadSummary=serde_json::from_value(json!({"id":"codex:fixture","nativeId":"fixture","agentId":"codex","title":"Parity fixture","cwd":"C:/fixture/workspace","source":"cli","status":"idle","updatedAt":0,"live":false,"resumable":true,"childCount":1,"archived":false})).unwrap();
    app.selected = summary.id.clone();
    app.upsert(vec![summary.clone()]);
    app.product.thread = Some(summary);
    for (id, name) in [("sandbox", "Sandbox"), ("approval", "Approval policy")] {
        app.product.options.push(ConfigOption {
            id: id.into(),
            name: name.into(),
            description: None,
            category: ConfigCategory::Mode,
            current_value: "default".into(),
            choices: vec![ConfigChoice {
                value: "default".into(),
                name: name.into(),
                description: None,
                group: None,
                danger: false,
            }],
        });
    }
    app.timeline.set(Item {
        id: "user".into(),
        ordinal: 0,
        ts: None,
        turn_id: None,
        kind: ItemKind::UserMessage {
            content: vec![
                ContentBlock::Text {
                    text: "Inspect the attachment.".into(),
                },
                ContentBlock::Image {
                    mime_type: "image/png".into(),
                    data: Some(
                        STANDARD
                            .encode(include_bytes!("../../desktop/src-tauri/icons/128x128.png")),
                    ),
                    uri: None,
                },
            ],
        },
    });
    app.timeline.set(Item{id:"answer".into(),ordinal:3,ts:None,turn_id:None,kind:ItemKind::AgentMessage{streaming:false,text:"## Fixture review\n\nMixed text · 中文 · العربية\n\n| File | Result |\n| --- | --- |\n| sample.txt | OK |\n\n$$\\frac{1}{2}$$\n\n```rust\nlet n = 2;\n```".into()}});
    Fixture(app)
}
pub(crate) fn conversation_fixture() -> Conversation {
    fixture().0
}
fn render(app: &mut Fixture, width: f32, height: f32) -> (Context, Offscreen) {
    let fonts = assets::fonts(&app.0.product.prefs);
    let mut target = Offscreen::with_fonts(width, height, 1.25, &fonts).unwrap();
    let mut context = Context::new(Theme::light());
    for _ in 0..4 {
        context.frame(&mut target, app);
    }
    (context, target)
}
pub(crate) fn save(target: &Offscreen, name: &str) {
    let Some(directory) = std::env::var_os("ARCO_SNAPSHOT_DIR") else {
        return;
    };
    std::fs::create_dir_all(&directory).unwrap();
    let path = std::path::PathBuf::from(directory).join(format!("{name}.png"));
    let frame = target.snapshot();
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = png::Encoder::new(file, frame.width, frame.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    let pixels: Vec<u8> = frame
        .pixels
        .iter()
        .flat_map(|value| {
            [
                (value >> 16) as u8,
                (value >> 8) as u8,
                *value as u8,
                (value >> 24) as u8,
            ]
        })
        .collect();
    writer.write_image_data(&pixels).unwrap();
}
#[test]
fn settings_routes_render_defaults_and_decimal_sizes() {
    for page in [
        "general",
        "threads",
        "appearance",
        "notifications",
        "agents",
        "voice",
        "remote",
        "about",
    ] {
        let mut app = fixture();
        app.0.product.settings_page = Some(page.into());
        app.0.product.prefs["chatFontSize"] = json!(15.5);
        let (context, target) = render(&mut app, 1152., 720.);
        let tree = context.accessibility();
        assert!(!tree.nodes.is_empty(), "{page}");
        save(&target, &format!("settings-{page}"));
    }
}
#[test]
fn notification_groups_follow_settings_and_fit_narrow_and_wide_windows() {
    for (width, mode, badge) in [
        (900., "off", false),
        (900., "notifications", true),
        (1152., "off", true),
        (1536., "notifications", true),
    ] {
        let mut app = fixture();
        app.0.product.settings_page = Some("notifications".into());
        app.0.product.settings["notifications"] = json!({"mode":mode,"badgeEnabled":badge});
        let (context, target) = render(&mut app, width, 720.);
        let tree = context.accessibility();
        for (label, visible) in [
            ("仅后台会话提醒", mode != "off"),
            ("会话完成时", mode != "off"),
            ("显示角标计数", true),
            ("计数范围", badge),
            ("清零时机", badge),
        ] {
            let node = tree.nodes.iter().find(|(_, n)| n.label() == Some(label));
            assert_eq!(node.is_some(), visible, "{width} {mode} {label}");
            if let Some((_, node)) = node {
                let bounds = node.bounds().unwrap();
                assert!(
                    bounds.x0 >= 468. && bounds.x1 <= f64::from(width),
                    "{label}: {bounds:?}"
                );
            }
        }
        save(&target, &format!("notifications-{width}-{mode}-{badge}"));
    }
}
#[test]
fn switches_stay_beside_their_text_when_other_controls_drop_below() {
    let mut app = fixture();
    app.0.product.settings_page = Some("notifications".into());
    app.0.product.settings["notifications"] = json!({"mode":"notifications"});
    let (context, target) = render(&mut app, 900., 720.);
    let tree = context.accessibility();
    let bounds = |label, switch: bool| {
        tree.nodes
            .iter()
            .find(|(_, n)| {
                let is_switch = n.role() == cpui::accesskit::Role::Switch;
                // A switch is named by its label; text carries the words as its value.
                is_switch == switch
                    && (n.label() == Some(label) || (!switch && n.value() == Some(label)))
            })
            .unwrap()
            .1
            .bounds()
            .unwrap()
    };
    let text = bounds("会话完成时", false);
    let switch = bounds("会话完成时", true);
    assert!(
        switch.y0 < text.y1 && switch.y1 > text.y0,
        "{text:?} {switch:?}"
    );
    save(&target, "notifications-900-inline-switches");
}
#[test]
fn notification_controls_share_the_card_trailing_edge() {
    let mut app = fixture();
    app.0.product.settings_page = Some("notifications".into());
    app.0.product.settings["notifications"] = json!({"mode":"off"});
    let (context, target) = render(&mut app, 1424., 892.);
    let tree = context.accessibility();
    let bounds = |label, role| {
        tree.nodes
            .iter()
            .find(|(_, n)| n.role() == role && n.label() == Some(label))
            .unwrap()
            .1
            .bounds()
            .unwrap()
    };
    let mode = bounds("提醒方式", cpui::accesskit::Role::ComboBox);
    let badge = bounds("显示角标计数", cpui::accesskit::Role::Switch);
    assert_eq!((mode.width(), mode.height()), (160., 28.));
    assert_eq!((badge.width(), badge.height()), (34., 20.));
    assert!((mode.x1 - badge.x1).abs() < 1.);
    assert!(mode.y0 > 48. && mode.y1 < badge.y0 && badge.y1 < 400.);
    let nav = bounds("提醒与通知", cpui::accesskit::Role::Link);
    assert!(nav.x1 < 240. && mode.x0 > nav.x1);
    // The centered column ends 16 px inside the card plus its border.
    let end = (1424. + 229. + 756.) * 0.5 - 26. - 17.;
    assert!((mode.x1 - end).abs() < 1., "{mode:?}");
    save(&target, "notifications-reference-geometry");
}
#[cfg(windows)]
#[test]
fn notification_group_controls_receive_pointer_input() {
    let mut app = fixture();
    app.0.product.settings_page = Some("notifications".into());
    let mut d = crate::test_driver::Driver::with_size(app, 1152., 720.);
    d.frame();
    d.frame();
    d.click(cpui::accesskit::Role::Switch, "仅后台会话提醒");
    assert_eq!(
        d.app.0.product.settings["notifications"]["backgroundOnly"],
        false
    );
    d.click(cpui::accesskit::Role::Switch, "仅后台会话提醒");
    assert_eq!(
        d.app.0.product.settings["notifications"]["backgroundOnly"],
        true
    );
}
#[test]
fn settings_controls_keep_names_and_horizontal_navigation_at_high_zoom() {
    use cpui::accesskit::Role;
    for language in ["zh", "de"] {
        for (page, fields) in [
            (
                "general",
                vec![
                    ("settings.language", Role::ComboBox),
                    ("settings.keepRunning", Role::Switch),
                ],
            ),
            (
                "threads",
                vec![
                    ("settings.composerShowContext", Role::Switch),
                    ("settings.activityWindow", Role::RadioGroup),
                ],
            ),
            (
                "appearance",
                vec![
                    ("settings.interfaceFont", Role::ComboBox),
                    ("settings.codeWrap", Role::Switch),
                ],
            ),
        ] {
            let mut app = fixture();
            app.0.product.settings_page = Some(page.into());
            app.0.product.prefs["language"] = json!(language);
            app.0.product.prefs["uiZoom"] = json!(1.5);
            app.0.product.prefs["fontSans"] = json!("Arial");
            app.0.product.prefs["fontMono"] = json!("Consolas");
            let before = app.0.product.prefs.clone();
            let (context, target) = render(&mut app, 900., 720.);
            let tree = context.accessibility();
            for (key, role) in fields {
                let label = assets::text(&before, key);
                let node = tree
                    .nodes
                    .iter()
                    .find(|(_, n)| n.role() == role && n.label() == Some(label.as_str()))
                    .unwrap_or_else(|| panic!("{language} {page} {key}"));
                let bounds = node.1.bounds().unwrap();
                assert!(bounds.x0 >= 0. && bounds.x1 <= 900., "{key}: {bounds:?}");
            }
            let nav_bounds = |page| {
                let label = assets::text(&before, &format!("settings.{page}"));
                tree.nodes
                    .iter()
                    .find(|(_, n)| n.role() == Role::Link && n.label() == Some(label.as_str()))
                    .unwrap()
                    .1
                    .bounds()
                    .unwrap()
            };
            assert!((nav_bounds("general").y0 - nav_bounds("threads").y0).abs() < 1.);
            assert_eq!(app.0.product.prefs, before);
            assert!(app.0.product.pending.is_empty());
            save(&target, &format!("settings-{page}-{language}-zoom-1.5"));
        }
    }
}
#[test]
fn normal_and_workspace_composers_align_input_and_footer() {
    for (name, width, workspace) in [
        ("chat", 1152., false),
        ("workspace-wide", 1536., true),
        ("workspace-narrow", 1024., true),
    ] {
        let mut app = fixture();
        app.0.workspace.open = workspace;
        app.0.workspace.cwd = "C:/fixture/workspace".into();
        let (mut context, mut target) = render(&mut app, width, 720.);
        let blue = |target: &Offscreen| {
            target
                .snapshot()
                .pixels
                .iter()
                // The attachment is the app icon: a navy plate and a cyan bolt, both far bluer
                // than red, unlike anything else in the fixture.
                .filter(|&&pixel| {
                    let r = (pixel >> 16) & 255;
                    let b = pixel & 255;
                    b > r + 20
                })
                .count()
        };
        // The composer's tray leaves the lower part of the thumbnail in view at this height;
        // without the decoded image no pixel is this blue at all.
        // One decode thread serves every test in the process, so under a parallel run the
        // attachment can arrive a few frames late.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while name == "chat" && blue(&target) <= 1000 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
            context.frame(&mut target, &mut app);
        }
        let tree = context.accessibility();
        let input = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(crate::assets::t("native.messageLabel")))
            .and_then(|(_, n)| n.bounds())
            .expect("composer input");
        let send = tree
            .nodes
            .iter()
            .find(|(_, n)| {
                n.role() == cpui::accesskit::Role::Button
                    && n.label() == Some(crate::assets::t("composer.send"))
            })
            .and_then(|(_, n)| n.bounds())
            .expect("send control");
        save(&target, name);
        if name == "chat" {
            let blue = blue(&target);
            assert!(
                blue > 1000,
                "recovered attachment must remain visible: {blue}"
            );
        }
        assert!(
            // The original footer uses 8px padding and the input uses 16px.
            send.x0 >= input.x0 - 1. && send.x1 <= input.x1 + 9.,
            "{name}: input={input:?}, send={send:?}"
        );
    }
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
        .attachments
        .insert(selected.clone(), vec![content.clone()]);
    let _ = render(&mut app, 1152., 720.);
    assert_eq!(app.0.product.attachments[&selected], [content]);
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
    use cpui::accesskit::Role;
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
        app.0.product.catalog_loaded = true;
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
        assert_eq!(d.app.0.selected, template.id);
    }
}

#[test]
fn welcome_page_without_history_opens_search_and_new_thread() {
    use cpui::accesskit::Role;
    let mut app = fixture();
    app.0.selected.clear();
    app.0.product.thread = None;
    app.0.catalog.clear();
    app.0.product.catalog_ids.clear();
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

#[cfg(windows)]
#[test]
fn breadcrumb_uses_first_normalized_project_and_tracks_replacements() {
    let mut app = conversation_fixture();
    let make = |path: &str, name: &str| {
        serde_json::from_value(json!({
            "path":path,"name":name,"exists":true,"pinned":false,"hidden":false,"added":true,
            "threadCount":1,"lastActivityAt":0
        }))
        .unwrap()
    };
    app.replace_projects(vec![
        make(r"C:\FIXTURE\Workspace\", "First"),
        make("C:/fixture/workspace", "Second"),
    ]);
    assert_eq!(app.header_place().unwrap().1.as_deref(), Some("First"));
    app.replace_projects(vec![make("C:/fixture/workspace", "Renamed")]);
    assert_eq!(app.header_place().unwrap().1.as_deref(), Some("Renamed"));
    app.replace_projects(vec![]);
    assert_eq!(app.header_place().unwrap().1.as_deref(), Some("workspace"));
}

#[test]
fn long_project_names_leave_room_for_sidebar_counts_and_the_thread_title() {
    use cpui::accesskit::Role;
    let path = "C:/fixture/workspace";
    let name = "kettu-windows-cpui-webvi-9ad31ae1";
    for width in [220, 300] {
        let mut app = fixture();
        app.0.product.projects = serde_json::from_value(json!([{
            "path":path,"name":name,"exists":true,"pinned":false,"hidden":false,"added":true,
            "threadCount":187,"rootThreadCount":187,"lastActivityAt":0,"lastRootActivityAt":0
        }]))
        .unwrap();
        app.0.product.prefs["projectExpanded"] = json!({(path): false});
        app.0.product.prefs["sidebarWidth"] = json!(width);
        let (ctx, frame) = render(&mut app, 1152., 720.);
        let nodes = ctx.accessibility().nodes;
        let bounds = |role, label: &str| {
            nodes
                .iter()
                .find(|(_, n)| n.role() == role && n.label().or(n.value()) == Some(label))
                .unwrap_or_else(|| panic!("missing {role:?} {label}"))
                .1
                .bounds()
                .unwrap()
        };
        let project = bounds(Role::Button, name);
        let arrow = bounds(Role::Button, &format!("项目: {name}"));
        assert!(
            arrow.x0 >= 0. && arrow.x1 <= project.x0 && project.x1 <= f64::from(width) - 18.,
            "{project:?} {arrow:?}"
        );
        // The sidebar exposes the full name on its button, the header as plain text.
        let crumb = bounds(Role::Label, name);
        let title = bounds(Role::Label, "Parity fixture");
        assert!(
            crumb.width() <= 104.5 && crumb.x1 < title.x0,
            "{crumb:?} {title:?}"
        );
        save(&frame, &format!("project-labels-{width}"));
    }
}

#[cfg(windows)]
#[test]
fn the_project_chevron_toggles_without_navigating() {
    let mut app = fixture();
    let path = "C:/fixture/workspace";
    app.0.product.projects = vec![arco_proto::Project {
        path: path.into(),
        name: "workspace".into(),
        exists: true,
        pinned: false,
        hidden: false,
        added: true,
        thread_count: 1,
        root_thread_count: 1,
        last_activity_at: Some(0),
        last_root_activity_at: Some(0),
    }];
    app.0.product.prefs["projectExpanded"] = json!({(path):false});
    let selected = app.0.selected.clone();
    let mut d = crate::test_driver::Driver::with_size(app, 1152., 720.);
    d.click(cpui::accesskit::Role::Button, "项目: workspace");
    assert_eq!(d.app.0.product.prefs["projectExpanded"][path], true);
    assert_eq!(d.app.0.selected, selected);
    d.frame();
    let folder = d
        .node(cpui::accesskit::Role::Button, "workspace")
        .bounds()
        .unwrap();
    let session = d
        .node(cpui::accesskit::Role::Link, "Parity fixture")
        .bounds()
        .unwrap();
    assert!(
        session.y0 >= folder.y1 && session.x0 > folder.x0,
        "{folder:?} {session:?}"
    );
    assert!((session.height() - 32.).abs() < 1., "{session:?}");
    d.click(cpui::accesskit::Role::Button, "项目: workspace");
    assert_eq!(d.app.0.product.prefs["projectExpanded"][path], false);
    assert_eq!(d.app.0.selected, selected);
}

#[test]
fn an_empty_window_keeps_core_errors_visible_across_navigation() {
    for update in [
        backend::Update::Failed("fixture startup failure".into()),
        backend::Update::Disconnected("fixture disconnected".into()),
    ] {
        let mut app = fixture();
        app.0.selected.clear();
        app.0.product.thread = None;
        app.0.update_model(update);
        let error = app.0.status.clone();
        let (state, _) = render(&mut app, 1152., 720.);
        assert!(
            state.accessibility().nodes.iter().any(
                |(_, n)| n.label() == Some(error.as_str()) || n.value() == Some(error.as_str())
            )
        );
        app.0.new_thread(None);
        assert_eq!(app.0.status, error);
        app.0.open("codex:fixture".into());
        assert_eq!(app.0.status, error);
    }
}

#[cfg(windows)]
#[test]
fn search_and_sidebar_shortcuts_preserve_composition_and_toggle_once() {
    let mut d = crate::test_driver::Driver::with_size(fixture(), 1152., 720.);
    d.ctx.input.shortcuts.push(cpui::Shortcut::command('b'));
    d.frame();
    d.frame();
    assert_eq!(d.app.0.product.prefs["sidebarCollapsed"], true);
    d.ctx.input.preedit = "拼".into();
    d.ctx.input.shortcuts.push(cpui::Shortcut::command('k'));
    d.frame();
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, n)| n.role() == cpui::accesskit::Role::Dialog)
    );
    d.ctx.input.preedit.clear();
    d.ctx.input.shortcuts.push(cpui::Shortcut::command('k'));
    d.frame();
    d.frame();
    assert!(
        d.nodes()
            .iter()
            .any(|(_, n)| n.role() == cpui::accesskit::Role::Dialog && n.label() == Some("搜索"))
    );
    d.ctx.input.shortcuts.push(cpui::Shortcut::command('k'));
    d.frame();
    d.frame();
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, n)| n.role() == cpui::accesskit::Role::Dialog)
    );
}
#[test]
fn usage_preferences_control_the_visible_limits_and_context() {
    for (limits, context, display, expected) in [
        (true, true, "remaining", "5h 20%"),
        (true, false, "used", "5h 80%"),
        (false, true, "remaining", ""),
        (false, false, "used", ""),
    ] {
        let mut app = fixture();
        app.0.product.prefs["composerShowLimits"] = json!(limits);
        app.0.product.prefs["composerShowContext"] = json!(context);
        app.0.product.prefs["usageDisplay"] = json!(display);
        app.0.product.usage.last_turn = Some(arco_proto::TokenUsage {
            input: Some(300),
            context_window: Some(1000),
            ..Default::default()
        });
        app.0.product.usage.rate_limits =
            serde_json::from_value(json!([{"label":"5h","usedPercent":80}])).unwrap();
        let (state, _) = render(&mut app, 1152., 720.);
        let tree = state.accessibility();
        let labels: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == cpui::accesskit::Role::Button)
            .filter_map(|(_, node)| node.label())
            .collect();
        assert_eq!(labels.iter().any(|label| label.starts_with("5h ")), limits);
        if limits {
            assert!(labels.contains(&expected));
        }
        assert_eq!(labels.iter().any(|label| label.contains("30%")), context);
    }
}
#[test]
fn a_new_agent_never_inherits_the_previous_threads_usage() {
    let mut app = fixture();
    app.0.product.usage.last_turn = Some(arco_proto::TokenUsage {
        input: Some(300),
        context_window: Some(1000),
        ..Default::default()
    });
    app.0.product.usage.rate_limits =
        serde_json::from_value(json!([{"label":"OLD","usedPercent":80}])).unwrap();
    app.0.new_thread(None);
    assert_eq!(app.0.product.usage, arco_proto::ThreadUsage::default());
    app.0.product.agent = "new-agent".into();
    app.0.product.agents=serde_json::from_value(json!([{"id":"new-agent","name":"New","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true},"rateLimits":[{"label":"NEW","usedPercent":50}]}])).unwrap();
    let (state, _) = render(&mut app, 1152., 720.);
    let tree = state.accessibility();
    let labels: Vec<_> = tree
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label())
        .collect();
    assert!(labels.contains(&"NEW 50%"));
    assert!(
        !labels
            .iter()
            .any(|label| label.contains("OLD") || label.contains("30%"))
    );
}

#[test]
fn the_composer_shows_the_agents_newest_limits_over_the_conversations_older_reading() {
    let mut app = fixture();
    app.0.product.prefs["usageDisplay"] = json!("used");
    app.0.product.usage.rate_limits =
        serde_json::from_value(json!([{"label":"5h","usedPercent":80}])).unwrap();
    app.0.product.agents=serde_json::from_value(json!([{"id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true},"rateLimits":[{"label":"5h","usedPercent":30,"resetsAt":null}]}])).unwrap();
    let (state, _) = render(&mut app, 1152., 720.);
    let tree = state.accessibility();
    let labels: Vec<_> = tree
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label())
        .collect();
    assert!(labels.contains(&"5h 30%"), "{labels:?}");
    assert!(!labels.contains(&"5h 80%"));
}

#[test]
fn output_speed_footer_uses_the_precise_window_and_describes_its_basis() {
    for basis in [
        arco_proto::OutputSpeedBasis::CounterWindow,
        arco_proto::OutputSpeedBasis::TurnAverage,
    ] {
        let mut app = fixture();
        app.0.product.usage.output_speed = Some(arco_proto::OutputSpeed {
            tokens: 100,
            ms: 1000,
            approximate: true,
            basis: Some(basis),
            elapsed_micros: Some(2_000_000),
        });
        let (context, target) = render(&mut app, 1000., 720.);
        let tree = context.accessibility();
        let label = tree
            .nodes
            .iter()
            .find(|(_, n)| {
                n.value().is_some_and(|text| text.contains("≈50.0 tok/s"))
                    || n.label().is_some_and(|text| text.contains("≈50.0 tok/s"))
            })
            .expect("microsecond counter rate")
            .1
            .clone();
        assert!(
            label
                .description()
                .is_some_and(|text| text.contains(match basis {
                    arco_proto::OutputSpeedBasis::CounterWindow => "对应观测时段",
                    _ => "整轮耗时",
                }))
        );
        save(
            &target,
            match basis {
                arco_proto::OutputSpeedBasis::CounterWindow => "speed-counter",
                _ => "speed-turn",
            },
        );
    }
}

#[test]
fn overlay_tokens_follow_the_popover_palette_in_every_theme() {
    let custom = json!({"id":"custom-tip","light":{"background":"#ffffff","foreground":"#111111"},"overrides":{"light":{"popover":"#fafafa"}}});
    let mut cases: Vec<(serde_json::Value, serde_json::Value, bool)> = Vec::new();
    for theme in assets::product()["themes"].as_array().unwrap() {
        for dark in [false, true] {
            let palette = theme[if dark { "dark" } else { "light" }].clone();
            cases.push((json!({"themeId":theme["id"]}), palette, dark));
        }
    }
    let palette = crate::colors::tokens(&custom, false).unwrap();
    cases.push((
        json!({"themeId":"custom-tip","customThemes":[custom]}),
        palette,
        false,
    ));
    assert_eq!(cases.len(), 21);
    for (prefs, palette, dark) in cases {
        let theme = assets::theme(&prefs, dark);
        let token = |name: &str| assets::color(&palette[name]);
        let id = format!("{} dark={dark}", prefs["themeId"]);
        assert_eq!(theme.tooltip, token("popover"), "{id}");
        assert_eq!(theme.tooltip_foreground, token("foreground"), "{id}");
        assert_eq!(theme.tooltip_border, token("border"), "{id}");
        assert_eq!(theme.selection, token("primary").alpha(0.28), "{id}");
        assert_eq!(theme.scrim, token("background").alpha(0.6), "{id}");
        assert_eq!(theme.is_dark(), dark, "{id}");
    }
}

#[test]
fn a_scoped_control_tooltip_draws_popover_colors_at_the_window_text_size() {
    struct Page {
        label: &'static str,
    }
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let mut scoped = ui.theme();
            scoped.font_size_sm = 24.;
            scoped.foreground = scoped.foreground.alpha(0.8);
            ui.column().p(40).children(|ui| {
                ui.with_theme(scoped, |ui| {
                    ui.button(self.label).ghost().small().tooltip(self.label);
                });
            });
        }
    }
    let label = "Tooltip HHHH";
    for dark in [false, true] {
        // Grove separates the popover, card and border tokens clearly in both modes.
        let prefs = json!({"language":"en","themeId":"grove"});
        let theme = assets::theme(&prefs, dark);
        let mut target = Offscreen::with_fonts(400., 200., 1., &assets::fonts(&prefs)).unwrap();
        let mut context = Context::new(theme);
        let mut page = Page { label };
        context.frame(&mut target, &mut page);
        let bounds = |context: &Context, role| {
            context
                .accessibility()
                .nodes
                .iter()
                .find(|(_, n)| n.role() == role)
                .and_then(|(_, n)| n.bounds())
        };
        let button = bounds(&context, cpui::accesskit::Role::Button).expect("button");
        let start = Instant::now();
        context.input.pointer = Some((
            ((button.x0 + button.x1) / 2.) as f32,
            ((button.y0 + button.y1) / 2.) as f32,
        ));
        context.input.time = Some(start);
        context.frame(&mut target, &mut page);
        context.input.time = Some(start + std::time::Duration::from_millis(300));
        for _ in 0..2 {
            context.frame(&mut target, &mut page);
        }
        let tip = bounds(&context, cpui::accesskit::Role::Tooltip).expect("tooltip");
        save(
            &target,
            &format!("tooltip-{}", if dark { "dark" } else { "light" }),
        );
        assert!((button.y0 - tip.y1 - 6.).abs() < 0.5, "{tip:?} {button:?}");
        let centers = ((tip.x0 + tip.x1) / 2., (button.x0 + button.x1) / 2.);
        assert!((centers.0 - centers.1).abs() < 1., "{tip:?} {button:?}");
        assert!(tip.y1 - tip.y0 < 32., "window text size, not 24px: {tip:?}");
        let snapshot = target.snapshot();
        let pixel = |x: f64, y: f64| {
            let value = snapshot.pixels[y as usize * snapshot.width as usize + x as usize];
            [(value >> 16) & 255, (value >> 8) & 255, value & 255].map(|c| c as i32)
        };
        let rgb =
            |color: cpui::Color| [color.r, color.g, color.b].map(|c| (c * 255.).round() as i32);
        let distance =
            |a: [i32; 3], b: [i32; 3]| (0..3).map(|i| (a[i] - b[i]).abs()).max().unwrap();
        let middle = ((tip.y0 + tip.y1) / 2.).floor();
        assert!(
            distance(pixel(tip.x0 + 4., middle), rgb(theme.tooltip)) <= 2,
            "background {:?}",
            pixel(tip.x0 + 4., middle)
        );
        // A dark tooltip keeps its border; a light one is outlined by a ring of shadow just
        // outside it.
        let (edge, expected) = if dark {
            (tip.x0, rgb(theme.border))
        } else {
            (tip.x0 - 1., rgb(theme.background))
        };
        let edge = distance(pixel(edge, middle), expected);
        assert!(
            if dark { edge <= 4 } else { edge >= 3 },
            "edge {:?}",
            pixel(tip.x0 - 1., middle)
        );
        let ink = (tip.y0 as usize + 3..tip.y1 as usize - 3)
            .flat_map(|y| (tip.x0 as usize + 9..tip.x1 as usize - 9).map(move |x| (x, y)))
            .map(|(x, y)| distance(pixel(x as f64, y as f64), rgb(theme.foreground)))
            .min()
            .unwrap();
        assert!(ink < 80, "text should use the foreground token: {ink}");
    }
}
#[test]
fn file_links_show_their_type_icon_name_and_lines() {
    use cpui::accesskit::Role;
    let mut app = fixture();
    let text = "See [apps/windows-cpui/src/chat.rs](apps/windows-cpui/src/chat.rs#L24-L27) and [the manifest](Cargo.toml).";
    app.0.timeline.set(Item {
        id: "answer".into(),
        ordinal: 3,
        ts: None,
        turn_id: None,
        kind: ItemKind::AgentMessage {
            streaming: false,
            text: text.into(),
        },
    });
    let (context, target) = render(&mut app, 1152., 720.);
    let tree = context.accessibility();
    let link = |label: &str| {
        tree.nodes
            .iter()
            .find(|(_, n)| n.role() == Role::Link && n.label() == Some(label))
            .and_then(|(_, n)| n.bounds())
            .unwrap_or_else(|| panic!("{label}"))
    };
    let name = link("chat.rs");
    assert!(
        !tree.nodes.iter().any(|(_, n)| n
            .label()
            .is_some_and(|label| label.contains("apps/windows-cpui"))),
        "a path label shows only the file's name"
    );
    link("the manifest");
    // The Rust icon's orange sits in the 22 pixels before the name.
    let frame = target.snapshot();
    let scale = 1.25;
    let orange = (((name.x0 - 22.) * scale) as usize..(name.x0 * scale) as usize)
        .flat_map(|x| ((name.y0 * scale) as usize..(name.y1 * scale) as usize).map(move |y| (x, y)))
        .filter(|&(x, y)| {
            let pixel = frame.pixels[y * frame.width as usize + x];
            let (r, g, b) = ((pixel >> 16) & 255, (pixel >> 8) & 255, pixel & 255);
            r > 200 && g > 80 && g < 150 && b < 110
        })
        .count();
    assert!(orange > 20, "the Rust icon shows before the name: {orange}");
    save(&target, "file-links");
}

// Reproducible public documentation captures. The example uses no user files or accounts.
#[test]
#[ignore = "documentation captures"]
fn windows_readme_gallery() {
    for dark in [false, true] {
        for example in ["atlas", "review", "diff", "appearance", "agents", "remote"] {
            let mut c = Conversation::default();
            c.product.prefs = json!({"language":"zh","theme":if dark {"dark"} else {"light"},"themeId":"default","chatFontSize":14.0,"projectExpanded":{"C:/demo/Atlas":true,"C:/demo/Beacon":true,"C:/demo/Orchid":true}});
            c.product.settings = serde_json::to_value(Settings::default()).unwrap();
            c.product.ready = true;
            c.product.connected = true;
            c.product.agent = "codex".into();
            let (backend, _commands) = crate::backend::Backend::recording();
            c.backend = Some(backend);
            let mut projects = vec![];
            let mut summaries = vec![];
            for (i, (name, titles)) in [
                (
                    "Atlas",
                    ["让文件搜索更快", "目录索引的增量更新", "大文件的预览策略"],
                ),
                (
                    "Beacon",
                    ["整理 API 变更说明", "排查请求超时", "为缓存补充测试"],
                ),
                (
                    "Orchid",
                    ["深色模式的色彩层次", "检查键盘导航", "统一图标尺寸"],
                ),
            ]
            .iter()
            .enumerate()
            {
                let path = format!("C:/demo/{name}");
                let time = 1_796_000_000_000i64 - (i as i64) * 10000;
                projects.push(arco_proto::Project {
                    path: path.clone(),
                    name: name.to_string(),
                    exists: true,
                    pinned: false,
                    hidden: false,
                    added: true,
                    thread_count: 3,
                    root_thread_count: 3,
                    last_activity_at: Some(time),
                    last_root_activity_at: Some(time),
                });
                for (j, title) in titles.iter().enumerate() {
                    let agent = ["codex", "claude", "gemini"][(i + j) % 3];
                    let id = format!("{agent}:demo-{i}-{j}");
                    let thread:ThreadSummary=serde_json::from_value(json!({"id":id,"nativeId":format!("demo-{i}-{j}"),"agentId":agent,"title":title,"cwd":path,"source":"cli","status":"idle","updatedAt":time-j as i64,"live":false,"resumable":true,"childCount":0,"archived":false})).unwrap();
                    summaries.push(thread);
                }
            }
            c.replace_projects(projects);
            c.selected = summaries[0].id.clone();
            c.product.thread = Some(summaries[0].clone());
            c.upsert(summaries);
            c.product.options = serde_json::from_value(json!([
                {"id":"model","name":"Model","description":null,"category":"model","currentValue":"gpt-5.4","choices":[{"value":"gpt-5.4","name":"GPT-5.4","description":null,"group":null}]},
                {"id":"reasoning_effort","name":"Reasoning effort","description":null,"category":"thought_level","currentValue":"high","choices":[{"value":"high","name":"high","description":null,"group":null}]}
            ])).unwrap();
            let (question, answer) = if example == "diff" {
                (
                    "检查一下这次改动，快速输入时还会显示过期的结果吗？",
                    "## 已修复搜索结果错位\n\n现在输入内容只会查询索引。结果返回时，还会核对查询序号。\n\n```rust\nif response.id != self.latest_query {\n    return;\n}\n```\n\n### 回归测试\n\n| 场景 | 预期结果 |\n| --- | --- |\n| 请求乱序返回 | 只显示最后一次结果 |\n| 快速清空输入 | 恢复完整列表 |\n| 搜索时重命名 | 移除旧路径 |\n\n右侧的 `src/search.rs` 包含这两处修改。",
                )
            } else if example == "atlas" {
                (
                    "搜索框每输入一个字就卡一下。能不能让它只在文件变化时更新索引？",
                    "## 把索引更新移出输入事件\n\n找到了。现在每次输入都会重新遍历目录。把这两件事拆开后，**输入时只查已有索引**，文件变化时再更新对应的记录。\n\n```rust\nfn search(index: &Index, query: &str) -> Vec<PathBuf> {\n    let prefix = query.trim().to_lowercase();\n    index.by_prefix(&prefix).take(50).collect()\n}\n```\n\n### 哪些地方会变\n\n- **打开项目**　先显示上次的结果，在后台核对新增和删除的文件。\n- **连续输入**　只保留最新的查询，旧请求返回时不覆盖当前列表。\n- **重命名文件**　移除旧路径，再写入新路径。\n\n建议先补一个回归测试，模拟输入到一半时文件被重命名的情况。",
                )
            } else {
                (
                    "帮我复查这次搜索优化，重点看有没有漏掉的边界情况。",
                    "## 还有一个并发问题\n\n旧查询比新查询晚返回时，结果列表会跳回之前的内容。建议给每次查询分配一个递增的序号。\n\n| 场景 | 预期行为 | 检查结果 |\n| --- | --- | --- |\n| 清空搜索框 | 显示全部文件 | 通过 |\n| 重命名文件 | 移除旧路径 | 通过 |\n| 连续输入 | 保留最后一次结果 | 需要修复 |\n\n在结果写回界面之前，加上下面这条判断。\n\n```rust\nif response.id != self.latest_query {\n    return;\n}\n```\n\n这样即使旧请求晚到，也不会把刚显示的结果替换掉。",
                )
            };
            c.timeline.set(Item {
                id: "question".into(),
                ordinal: 1,
                ts: None,
                turn_id: Some("a".into()),
                kind: ItemKind::UserMessage {
                    content: vec![ContentBlock::Text {
                        text: question.into(),
                    }],
                },
            });
            c.timeline.set(Item {
                id: "answer".into(),
                ordinal: 2,
                ts: None,
                turn_id: Some("a".into()),
                kind: ItemKind::AgentMessage {
                    text: answer.into(),
                    streaming: false,
                },
            });
            if example == "diff" {
                c.workspace.cwd = "C:/demo/Atlas".into();
                c.workspace.status = json!({"isRepo":true,"root":"C:/demo/Atlas","branch":"feat/search","dirty":true,"files":[
                    {"path":"src/search.rs","status":"modified","additions":5,"deletions":1},
                    {"path":"src/index.rs","status":"modified","additions":12,"deletions":4},
                    {"path":"tests/search.rs","status":"modified","additions":24,"deletions":0}]});
                c.workspace_files_status();
                c.workspace.open = true;
                c.workspace.tab = "changes".into();
                c.workspace.path = "src/search.rs".into();
                c.workspace.detail = crate::workspace::Detail::WorktreeReview;
                let mut old = 37;
                let mut new = 37;
                let rows: Vec<_> = [
                    " impl SearchView {",
                    "     fn on_input(&mut self, query: String) {",
                    "         self.query = query;",
                    "-        self.scan_directory();",
                    "+        self.latest_query += 1;",
                    "+        self.index.find(&self.query, self.latest_query);",
                    "     }",
                    " ",
                    "     fn on_result(&mut self, response: Response) {",
                    "+        if response.id != self.latest_query {",
                    "+            return;",
                    "+        }",
                    "         self.results = response.items;",
                    "         self.refresh();",
                    "     }",
                    " }",
                ].into_iter().map(|line| {
                    let kind=match &line[..1] {"+"=>"added","-"=>"removed",_=>"context"};
                    let row=json!({"kind":kind,"text":&line[1..],"oldLine":(kind!="added").then_some(old),"newLine":(kind!="removed").then_some(new)});
                    if kind!="added"{old+=1;}
                    if kind!="removed"{new+=1;}
                    row
                }).collect();
                c.workspace.review =
                    json!({"rows":rows,"path":"src/search.rs","additions":5,"deletions":1});
            }
            if matches!(example, "appearance" | "agents" | "remote") {
                c.product.settings_page = Some(example.into());
            }
            c.snapshot_ready = true;
            let fonts = assets::fonts(&c.product.prefs);
            let mut target = Offscreen::with_fonts(
                if example == "diff" { 1560. } else { 1240. },
                810.,
                1.25,
                &fonts,
            )
            .unwrap();
            let mut context = Context::new(Theme {
                motion: 0.,
                ..assets::theme(&c.product.prefs, dark)
            });
            let mut app = Fixture(c);
            for _ in 0..8 {
                context.frame(&mut target, &mut app);
            }
            save(
                &target,
                &format!("{}-{}", example, if dark { "dark" } else { "light" }),
            );
        }
    }
}
