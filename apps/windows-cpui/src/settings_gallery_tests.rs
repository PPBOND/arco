//! Offscreen screenshots of every settings page and form dialog, for visual review.
//! Run with `--ignored settings_gallery` and `ARCO_SNAPSHOT_DIR` set.
use crate::Conversation;
use cpui::{App, Context, Offscreen, Theme, Ui};
use serde_json::{Value, json};

const PAGES: [&str; 9] = [
    "general",
    "threads",
    "appearance",
    "notifications",
    "agents",
    "mcp",
    "voice",
    "remote",
    "about",
];

struct Gallery {
    app: Conversation,
    open: Vec<&'static str>,
}
impl App for Gallery {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        for key in self.open.drain(..) {
            ui.open_dialog(key);
        }
        self.app.render(ui);
    }
}

fn agents() -> Vec<arco_proto::AgentInfo> {
    [("codex", "Codex", "codex", true), ("claude", "Claude Code", "claude", true), ("kiro", "Kiro", "acp", false)]
        .into_iter()
        .map(|(id, name, kind, installed)| {
            serde_json::from_value(json!({
                "id": id, "name": name, "kind": kind, "installed": installed,
                "path": if installed { json!(format!("C:/Users/fixture/.local/bin/{id}.exe")) } else { Value::Null },
                "version": if installed { json!("1.2.3") } else { Value::Null },
                "auth": {"state": "ok", "methods": []},
                "capabilities": {"imageInput": true, "midTurnInput": true, "resume": true, "listSessions": true},
                "rateLimits": if id == "codex" { json!([{"label":"5h","usedPercent":20}]) } else { json!([]) }
            }))
            .unwrap()
        })
        .collect()
}

fn custom_theme() -> Value {
    json!({
        "id": "custom-gallery", "name": "Gallery", "appearance": "both",
        "light": {"background": "#ffffff", "foreground": "#111111", "primary": "#2563eb"},
        "dark": {"background": "#101010", "foreground": "#eeeeee", "primary": "#2563eb"},
        "overrides": {"light": {}, "dark": {}}
    })
}

pub(super) fn app(language: &str, dark: bool, zoom: f64) -> Conversation {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.settings_loaded = true;
    app.product.connected = true;
    app.product.prefs["language"] = json!(language);
    app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
    app.product.prefs["uiZoom"] = json!(zoom);
    app.product.prefs["fontSans"] = json!("Arial");
    app.product.prefs["fontMono"] = json!("Consolas");
    app.product.prefs["customThemes"] = json!([custom_theme()]);
    app.product.agents = agents();
    app.product.host.voice = json!({
        "supported": true, "languageHint": true, "mode": "local",
        "models": [
            {"id": "sensevoice-small", "name": "SenseVoice Small", "description": "Fast multilingual model",
             "installed": true, "active": true, "installedBytes": 240_000_000u64},
            {"id": "paraformer-zh", "name": "Paraformer", "description": "Chinese model",
             "installed": false, "downloadBytes": 220_000_000u64}
        ]
    });
    app.product.host.remote = json!({
        "lanUrl": "http://192.168.1.20:4180",
        "pairingExpiresAt": 4_102_444_800_000i64,
        "devices": [{"id": "phone", "name": "iPhone 17"}, {"id": "tablet", "name": "iPad Air"}]
    });
    app.product.host.pairing = json!({"code": "482913", "url": "http://192.168.1.20:4180/pair#482913", "expiresAt": 4_102_444_800_000i64});
    app.product.updates.status = json!({
        "available": true, "latestVersion": "0.6.0", "canAutoInstall": true,
        "notes": "Faster history.\nCalmer settings.", "releaseUrl": "https://example.invalid/release"
    });
    app.product.host.app_info = Some(arco_proto::rpc::AppInfo {
        version: "0.5.37".into(),
        protocol_version: 7,
        platform: "windows".into(),
        hostname: "FIXTURE-PC".into(),
        home_dir: "C:/Users/fixture".into(),
        data_dir: "C:/Users/fixture/.arco".into(),
        remote_client: false,
        relay_actions_v1: false,
    });
    app
}

fn shoot(gallery: &mut Gallery, width: f32, height: f32, name: &str) {
    let fonts = crate::assets::fonts(&gallery.app.product.prefs);
    let mut target = Offscreen::with_fonts(width, height, 1.25, &fonts).unwrap();
    let mut context = Context::new(Theme::light());
    for _ in 0..6 {
        context.frame(&mut target, gallery);
    }
    if name == "relay-add-device" {
        let (_, button) = context
            .accessibility()
            .nodes
            .into_iter()
            .find(|(_, node)| node.label() == Some("添加设备"))
            .unwrap();
        context.input.pointer = Some(crate::test_driver::center(&button));
        (context.input.pressed, context.input.down) = (true, true);
        context.frame(&mut target, gallery);
        (context.input.released, context.input.down) = (true, false);
        context.frame(&mut target, gallery);
        let now = std::time::Instant::now();
        for step in 1..=16 {
            context.input.time = Some(now + std::time::Duration::from_millis(20 * step));
            context.frame(&mut target, gallery);
        }
        assert!(
            context
                .accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some("连接另一台电脑"))
        );
    }
    if name == "relay-approval-end" {
        // The two-line request details viewport in the 900 × 600 fixture.
        context.input.pointer = Some((450., 396.));
        context.input.scroll = 1200.;
        context.frame(&mut target, gallery);
        context.input.scroll = 0.;
        context.frame(&mut target, gallery);
    }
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
fn relay_offscreen_local_host_and_controller() {
    use arco_mobile::{Approval, Entry, View};
    let deadline = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        + 60_000;
    let home = tempfile::tempdir().unwrap();
    let mut app = app("zh", false, 1.);
    app.product.host.app_info.as_mut().unwrap().data_dir = home.path().to_string_lossy().into();
    app.product.host.app_info.as_mut().unwrap().hostname = "工作室".into();
    app.product.host.remote = json!({
        "relayProfileId":"studio", "relaySavedId":"studio","relayOrigin":"https://relay.example.org:50000", "relayOnline":true, "devices":[],
        "relayPairing":{"invitationId":"synthetic","fingerprint":"0000 1111 2222 3333 4444","expiresAt":deadline}
    });
    app.product.settings_page = Some("remote".into());
    let mut gallery = Gallery { app, open: vec![] };
    let active = gallery.app.product.host.remote.take();
    gallery.app.product.host.remote = json!({"devices":[]});
    shoot(&mut gallery, 1024., 760., "relay-setup");
    gallery.app.product.host.remote = json!({"relaySavedId":"studio","relayOrigin":"https://relay.example.org:50000","devices":[]});
    shoot(&mut gallery, 1024., 760., "relay-confirm");
    gallery.app.cancel_relay_setup();
    gallery.app.product.host.remote = active;
    let claim = gallery.app.product.host.remote["relayPairing"].take();
    shoot(&mut gallery, 1024., 760., "relay-online");
    gallery.app.relay.sample_edit_key("relay.example.org:50000");
    shoot(&mut gallery, 1024., 760., "relay-edit-key");
    gallery.app.cancel_relay_setup();
    gallery.app.product.host.remote["relayPairing"] = claim;
    shoot(&mut gallery, 1024., 760., "relay-host");
    gallery.app.product.host.remote["relayPairing"] = Value::Null;
    gallery.app.relay.sample_invitation("studio");
    shoot(&mut gallery, 1024., 760., "relay-invitation");
    gallery.app.open_add_computer();
    shoot(&mut gallery, 1024., 760., "relay-controller");
    shoot(&mut gallery, 900., 600., "relay-connect-small");
    gallery.app.product.prefs["theme"] = json!("dark");
    shoot(&mut gallery, 900., 600., "relay-connect-dark");
    gallery.app.product.prefs["theme"] = json!("light");
    gallery.app.relay.sample_workspace(View {
        origin: "https://relay.example.org:50000".into(),
        ..View::default()
    });
    shoot(&mut gallery, 900., 600., "relay-connect-confirm");
    gallery.app.relay.sample_workspace(View {
        origin: "https://relay.example.org:50000".into(),
        fingerprint: "0000 1111 2222 3333 4444".into(),
        ..View::default()
    });
    shoot(&mut gallery, 900., 600., "relay-connect-code");
    gallery.app.relay.sample_workspace(View {
        hosts: vec![
            Entry::new("a", "工作室", "https://relay.example.org · 1700000000"),
            Entry::new("b", "MacBook Pro", "https://relay.example.org · 1700000000"),
        ],
        ..View::default()
    });
    shoot(&mut gallery, 1024., 760., "relay-computers");
    gallery.app.product.prefs["language"] = json!("en");
    gallery.app.relay.sample_workspace(View {
        online: true,
        card: "a".into(),
        host: "Studio".into(),
        project: "/projects/alpha".into(),
        title: "Review changes".into(),
        thread: "t1".into(),
        projects: vec![
            Entry::new("/projects/alpha", "Alpha", ""),
            Entry::new("/projects/atlas", "Atlas", ""),
        ],
        threads: vec![
            Entry::new("t1", "Review changes", "codex · AwaitingInput"),
            Entry::new("t2", "Session recovery", "claude · Running"),
            Entry::new("t3", "File previews", "codex · Idle"),
        ],
        agents: vec![
            Entry::new("codex", "Codex", ""),
            Entry::new("claude", "Claude Code", ""),
        ],
        turn: "turn".into(),
        items: vec![
            Entry::new("1", "You", "Check the new tests."),
            Entry::new("2", "Agent", "The first two checks passed."),
        ],
        approvals: vec![Approval {
            id: "action".into(),
            title: "Run tests?".into(),
            detail: "cargo test --locked".into(),
            permissions: vec![
                Entry::new("allow", "Allow once", "AllowOnce"),
                Entry::new("deny", "Deny", "RejectOnce"),
            ],
            questions: vec![],
        }],
        ..View::default()
    });
    shoot(&mut gallery, 1024., 760., "relay-conversation");
    gallery.app.product.prefs["language"] = json!("zh");
    gallery.app.relay.sample_zh_conversation();
    shoot(&mut gallery, 1024., 760., "relay-conversation-zh");
    shoot(&mut gallery, 1024., 760., "relay-add-device");
    gallery.app.product.prefs["theme"] = json!("dark");
    shoot(&mut gallery, 1024., 760., "relay-dark-zh");
    gallery.app.product.prefs["theme"] = json!("light");
    gallery.app.relay.sample_long_request();
    shoot(&mut gallery, 900., 600., "relay-long-approval");
    shoot(&mut gallery, 900., 600., "relay-approval-end");
    gallery.app.relay.sample_workspace(View {
        online: true,
        card: "b".into(),
        host: "MacBook Pro".into(),
        project: "/projects/alpha".into(),
        title: "检查文档".into(),
        thread: "t1".into(),
        projects: vec![Entry::new("/projects/alpha", "Alpha", "")],
        agents: vec![Entry::new("claude", "Claude Code", "")],
        threads: vec![Entry::new("t1", "检查文档", "claude · Idle")],
        items: vec![
            Entry::new("1", "You", "帮我检查一下文档里的链接。"),
            Entry::new("2", "Agent", "已检查 12 个链接，均可访问。"),
        ],
        ..View::default()
    });
    shoot(&mut gallery, 1024., 760., "relay-two-computers");
    gallery.app.return_local();
    shoot(&mut gallery, 1024., 760., "relay-local");
}

#[test]
fn relay_sidebar_switches_in_place_and_preserves_independent_drafts() {
    use arco_mobile::{Entry, View};
    use cpui::accesskit::Role;
    let home = tempfile::tempdir().unwrap();
    let mut app = app("en", false, 1.);
    app.product.host.app_info.as_mut().unwrap().data_dir = home.path().to_string_lossy().into();
    let mut d = crate::test_driver::Driver::with_size(Gallery { app, open: vec![] }, 1080., 900.);
    d.frame();
    d.click(Role::Button, "Add device");
    d.frame();
    d.click(Role::MenuItem, "Connect another computer");
    d.frame();
    assert!(d.app.app.remote_active());
    assert!(!d.nodes().iter().any(|(_, n)| n.role() == Role::Dialog));
    d.app.app.relay.sample_workspace(View {
        hosts: vec![Entry::new("a", "Studio", ""), Entry::new("b", "Laptop", "")],
        ..View::default()
    });
    for (card, host) in [("a", "Studio"), ("b", "Laptop")] {
        d.app.app.relay.sample_workspace(View {
            card: card.into(),
            host: host.into(),
            online: true,
            project: "project".into(),
            thread: "same".into(),
            title: format!("Chat on {host}"),
            projects: vec![Entry::new("project", "Project", "")],
            threads: vec![Entry::new(
                "same",
                format!("Chat on {host}"),
                "Agent · Idle",
            )],
            ..View::default()
        });
    }
    for _ in 0..4 {
        d.frame();
    }
    for (host, text) in [("Studio", "first"), ("Laptop", "second")] {
        d.click(Role::Button, &format!("Chat on {host}"));
        d.frame();
        assert_eq!(d.app.app.relay.sample_current().0.host, host);
        d.click(Role::TextInput, &format!("Message {host}"));
        d.type_text(text);
        assert_eq!(d.app.app.relay.sample_current().1, text);
    }
    d.click(Role::Button, "This computer");
    d.frame();
    assert!(!d.app.app.remote_active());
    assert_eq!(d.app.app.selected, "codex:fixture");
    d.click(Role::Button, "Studio");
    d.frame();
    assert_eq!(d.app.app.relay.sample_current().1, "first");
    assert!(!d.nodes().iter().any(|(_, n)| n.role() == Role::Dialog));
    d.click(Role::Button, "Return to local");
    d.frame();
    assert!(!d.app.app.remote_active());
    d.click(Role::Button, "Toggle local projects");
    d.app.app.relay.sample_workspace(View::default());
    d.frame();
    assert!(!d.app.app.relay.computers.as_ref().unwrap().rows().0);
    d.app.app.product.host.remote = json!({"devices":[]});
    d.app.app.product.settings_page = Some("remote".into());
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Button, "Connect another computer");
    d.frame();
    assert!(d.app.app.product.settings_page.is_none());
    assert!(d.app.app.remote_active());
    assert!(!d.nodes().iter().any(|(_, n)| n.role() == Role::Dialog));
    d.app.app.product.prefs["sidebarCollapsed"] = json!(true);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Button, "Return to local");
    d.frame();
    assert!(!d.app.app.remote_active());
}

#[test]
#[ignore = "writes review screenshots"]
fn settings_gallery() {
    for page in PAGES {
        for (language, dark, zoom, width) in [
            ("zh", false, 1., 1152.),
            ("zh", true, 1., 1152.),
            ("zh", false, 1., 900.),
            ("zh", true, 1., 900.),
            ("en", false, 1., 1152.),
            ("zh", false, 1.5, 1152.),
        ] {
            let mut app = app(language, dark, zoom);
            app.product.settings_page = Some(page.into());
            let mut gallery = Gallery { app, open: vec![] };
            let theme = if dark { "dark" } else { "light" };
            let name = format!("page-{page}-{language}-{theme}-{width}-zoom{zoom}");
            shoot(&mut gallery, width, 1400., &name);
        }
    }
}

#[test]
#[ignore = "writes review screenshots"]
fn dialog_gallery() {
    let dialogs = dialog_fixtures();
    for (name, setup) in dialogs {
        for dark in [false, true] {
            for language in ["zh", "en"] {
                if dark && language == "en" {
                    continue;
                }
                let mut app = app(language, dark, 1.);
                let open = setup(&mut app);
                let mut gallery = Gallery { app, open };
                let theme = if dark { "dark" } else { "light" };
                shoot(
                    &mut gallery,
                    1152.,
                    720.,
                    &format!("dialog-{name}-{language}-{theme}"),
                );
            }
        }
    }
}

type Setup = fn(&mut Conversation) -> Vec<&'static str>;
fn dialog_fixtures() -> [(&'static str, Setup); 9] {
    [
        ("confirm", |app| {
            app.product.dialogs.confirm =
                Some(("remote.revokeDevice", json!({}), "撤销设备访问？".into()));
            vec![]
        }),
        ("auth", |app| {
            app.product.authentication.result = Some(arco_proto::rpc::AuthenticateResult {
                message: Some("Open the page and enter the code to sign in.".into()),
                url: Some("https://example.invalid/device".into()),
                code: Some("WXYZ-1234".into()),
            });
            vec![]
        }),
        ("recover", |app| {
            let thread = app.selected.clone();
            app.product
                .recovery
                .insert(thread, ("threads.send", json!({})));
            vec![]
        }),
        ("rename", |app| {
            for (key, value) in [
                ("rename:kind", "thread"),
                ("rename:id", "codex:fixture"),
                ("rename:value", "Parity fixture"),
            ] {
                app.product.dialogs.fields.insert(key.into(), value.into());
            }
            vec!["rename"]
        }),
        ("reply", |app| {
            app.product.composer.reply_open = true;
            app.product
                .dialogs
                .fields
                .insert("reply:thread".into(), app.selected.clone());
            app.product
                .dialogs
                .fields
                .insert("reply:quote".into(), "Mixed text · 中文 · العربية".into());
            vec![]
        }),
        ("theme-editor", |app| {
            app.product.settings_page = Some("appearance".into());
            app.product.theme.editing = Some(custom_theme());
            vec!["theme-editor"]
        }),
        ("delete-theme", |app| {
            app.product.settings_page = Some("appearance".into());
            app.product.theme.editing = Some(custom_theme());
            vec!["theme-editor", "delete-theme"]
        }),
        ("search", |_| vec!["search"]),
        ("filters", |_| vec!["filters"]),
    ]
}

#[test]
fn mcp_marketplace_native_install() {
    use crate::backend::{Backend, Command};
    use cpui::accesskit::Role;
    let mut app = app("zh", false, 1.);
    let (backend, mut commands) = Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    app.product.settings_page = Some("mcp".into());
    let mut d = crate::test_driver::Driver::with_size(Gallery { app, open: vec![] }, 1040., 900.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Button, "插件市场");
    for _ in 0..6 {
        d.frame();
    }
    crate::render_tests::save(&d.r, "mcp-market");
    d.click(Role::Button, "预览安装 · HTTP");
    for _ in 0..3 {
        d.frame();
    }
    crate::render_tests::save(&d.r, "mcp-preview");
    while let Ok(cmd) = commands.try_recv() {
        assert!(!matches!(cmd, Command::Rpc(_, "settings.update", _)))
    }
    d.click(Role::Button, "安装并启用");
    d.frame();
    d.app.app.confirm_mcp_fixture();
    d.frame();
    assert_eq!(
        d.app.app.product.settings["agents"]["codex"]["mcpServers"][0]["name"],
        "hindsight"
    );
    d.click(Role::Button, "插件市场");
    d.frame();
    assert_eq!(
        d.nodes()
            .iter()
            .filter(|(_, n)| n.role() == Role::Button && n.label() == Some("预览安装 · HTTP"))
            .count(),
        2
    );
}

#[test]
fn mcp_settings_native_flow() {
    use crate::backend::{Backend, Command};
    use cpui::accesskit::Role;
    let home = tempfile::tempdir().unwrap();
    let mut app = app("zh", false, 1.);
    let (backend, mut commands) = Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    app.product.settings_page = Some("general".into());
    app.product.settings = json!({"agents":{"codex":{"enabled":true,"env":{"CODEX_HOME":home.path()},"mcpServers":[
        {"name":"hindsight","enabled":true,"url":"http://127.0.0.1:8888/mcp"},
        {"name":"docs","enabled":false,"command":"uvx","args":["example-docs"]}
    ]}}});
    let mut d = crate::test_driver::Driver::with_size(Gallery { app, open: vec![] }, 1024., 760.);
    for _ in 0..4 {
        d.frame();
    }
    assert!(d.app.app.product.mcp.is_none());
    d.click(Role::Link, "MCP");
    for _ in 0..5 {
        d.frame();
    }
    crate::render_tests::save(&d.r, "mcp-list");
    d.click(Role::Button, "+ 添加服务器");
    for _ in 0..3 {
        d.frame();
    }
    crate::render_tests::save(&d.r, "mcp-form");
    d.click(Role::Button, "取消");
    d.frame();
    d.click(Role::Switch, "hindsight");
    d.frame();
    d.app.app.confirm_mcp_fixture();
    d.frame();
    let mut writes = vec![];
    while let Ok(cmd) = commands.try_recv() {
        if let Command::Rpc(_, "settings.update", params) = cmd {
            writes.push(params)
        }
    }
    assert_eq!(writes.len(), 1);
    assert_eq!(
        writes[0]["patch"]["agents"]["codex"]["mcpServers"][0]["enabled"],
        false
    );
    assert!(writes[0]["patch"]["agents"]["codex"].get("env").is_none());
    d.click(Role::Button, "移除");
    d.frame();
    d.click(Role::Button, "确认移除");
    d.frame();
    d.app.app.confirm_mcp_fixture();
    d.frame();
    assert_eq!(
        d.app.app.product.settings["agents"]["codex"]["mcpServers"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    d.click(Role::Button, "Claude Code");
    d.frame();
    assert!(d.app.app.product.settings["agents"]["claude"].is_null());
    d.click(Role::Button, "+ 添加服务器");
    d.frame();
    d.click(Role::Button, "HTTP");
    d.frame();
    d.click(Role::TextInput, "名称");
    d.type_text("local-memory");
    d.click(Role::TextInput, "服务地址");
    d.type_text("http://127.0.0.1:8888/mcp");
    d.click(Role::Button, "添加并启用");
    d.frame();
    d.app.app.confirm_mcp_fixture();
    d.frame();
    let server = &d.app.app.product.settings["agents"]["claude"]["mcpServers"][0];
    assert_eq!(server["name"], "local-memory");
    assert_eq!(server["enabled"], true);
    assert_eq!(server["url"], "http://127.0.0.1:8888/mcp");
    assert_eq!(
        d.app.app.product.settings["agents"]["codex"]["mcpServers"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    d.app.app.product.prefs["theme"] = json!("dark");
    shoot(&mut d.app, 560., 740., "mcp-narrow");
}

#[test]
fn settings_navigation_uses_one_sidebar_and_preserves_chat_preferences() {
    use cpui::accesskit::Role;
    for (width, dark, zoom) in [(1152., false, 1.), (900., true, 1.5)] {
        let mut app = app("zh", dark, zoom);
        app.product.prefs["sidebarCollapsed"] = json!(false);
        app.product.prefs["sidebarWidth"] = json!(303.);
        app.product.settings_page = Some("agents".into());
        let before = app.product.prefs.clone();
        let selected = app.selected.clone();
        let mut d =
            crate::test_driver::Driver::with_size(Gallery { app, open: vec![] }, width, 780.);
        for _ in 0..6 {
            d.frame();
        }
        let nav = d.node(Role::Link, "代理").bounds().unwrap();
        let control = d.node(Role::Switch, "Claude Code").bounds().unwrap();
        let room = f64::from(width) / zoom;
        for page in PAGES {
            let label = if page == "mcp" {
                "MCP".to_owned()
            } else {
                crate::assets::text(&before, &format!("settings.{page}"))
            };
            let bounds = d.node(Role::Link, &label).bounds().unwrap();
            assert!(bounds.x0 >= 0. && bounds.x1 <= room, "{page}: {bounds:?}");
        }
        assert!(control.x0 > 0. && control.x1 <= room, "{control:?}");
        if zoom == 1. {
            assert!(nav.x1 < 240. && nav.x1 < control.x0);
        } else {
            assert!(nav.y1 < control.y0);
        }
        crate::render_tests::save(&d.r, &format!("settings-populated-{width}"));
        d.click(Role::Button, crate::assets::t("git.back"));
        d.frame();
        assert!(d.app.app.product.settings_page.is_none());
        assert_eq!(d.app.app.product.prefs, before);
        assert_eq!(d.app.app.selected, selected);
    }
}

#[test]
fn usage_mode_click_persists_one_consistent_snapshot() {
    use crate::backend::{Backend, Command};
    use cpui::accesskit::Role;
    let mut app = app("zh", false, 1.);
    let (backend, mut commands) = Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    app.product.settings_page = Some("threads".into());
    app.product.prefs["composerShowLimits"] = json!(false);
    app.product.prefs["usageDisplay"] = json!("remaining");
    app.product.sidebar.dirty = false;
    let mut d = crate::test_driver::Driver::with_size(Gallery { app, open: vec![] }, 1152., 780.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::RadioButton, "已用");
    let mut saved = Vec::new();
    while let Ok(command) = commands.try_recv() {
        if let Command::Rpc(id, "prefs.set", params) = command {
            saved.push(params);
            d.app.app.receive_reply(id, json!({}));
        }
    }
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["prefs"]["composerShowLimits"], true);
    assert_eq!(saved[0]["prefs"]["usageDisplay"], "used");
    assert!(!d.app.app.product.sidebar.dirty);
    d.click(Role::RadioButton, "快速对话在前");
    assert!(d.app.app.product.sidebar.dirty);
}

#[test]
fn rapid_category_clicks_show_the_destination_without_an_extra_layout() {
    use cpui::accesskit::Role;
    let mut app = app("zh", false, 1.);
    app.product.settings_page = Some("general".into());
    app.product.host.autostart = Some(true);
    let mut d = crate::test_driver::Driver::with_size(Gallery { app, open: vec![] }, 1152., 780.);
    for _ in 0..4 {
        d.frame();
    }
    for page in [
        "threads",
        "appearance",
        "general",
        "appearance",
        "threads",
        "general",
    ] {
        let title = crate::assets::text(&d.app.app.product.prefs, &format!("settings.{page}"));
        d.click(Role::Link, &title);
        assert_eq!(d.app.app.product.settings_page.as_deref(), Some(page));
        assert!(d.nodes().iter().any(|(_, n)| n.role() != Role::Link
            && (n.label() == Some(title.as_str()) || n.value() == Some(title.as_str()))));
        assert!(
            d.ctx.frame_times().passes <= 2,
            "{page} took {} passes",
            d.ctx.frame_times().passes
        );
        assert_eq!(d.app.app.product.host.autostart, Some(true));
        crate::render_tests::save(&d.r, &format!("tabs-{page}"));
    }
    d.click(Role::Link, crate::assets::t("settings.remote"));
    let requests = d.app.app.product.next;
    d.click(Role::Link, crate::assets::t("settings.remote"));
    assert_eq!(
        d.app.app.product.next, requests,
        "clicking the active page refetched status"
    );
}

/// Compare the same populated pages in a release test binary. Capture cold
/// page switches separately from stable frames without PNG encoding or I/O.
#[test]
#[ignore = "timed offscreen settings comparison"]
fn settings_frame_cost() {
    use std::time::Instant;
    let mut gallery = Gallery {
        app: app("zh", false, 1.),
        open: Vec::new(),
    };
    gallery.app.product.host.autostart = Some(false);
    let fonts = crate::assets::fonts(&gallery.app.product.prefs);
    let mut target = Offscreen::with_fonts(1152., 780., 1.25, &fonts).unwrap();
    let mut context = Context::new(Theme {
        motion: 0.,
        ..Theme::light()
    });
    for round in 0..6 {
        for page in PAGES {
            gallery.app.product.settings_page = Some(page.into());
            let start = Instant::now();
            for _ in 0..3 {
                context.frame(&mut target, &mut gallery);
            }
            let switch = start.elapsed().as_nanos();
            let start = Instant::now();
            for _ in 0..15 {
                context.frame(&mut target, &mut gallery);
            }
            let stable = start.elapsed().as_nanos();
            println!("SETTINGS {round} {page} {switch} {stable}");
        }
    }
}
