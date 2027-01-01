//! Offscreen screenshots of every settings page and form dialog, for visual review.
//! Run with `--ignored settings_gallery` and `ARCO_SNAPSHOT_DIR` set.
use crate::Conversation;
use cpui::{App, Context, Offscreen, Theme, Ui};
use serde_json::{Value, json};

const PAGES: [&str; 10] = [
    "general",
    "threads",
    "appearance",
    "notifications",
    "agents",
    "harnesses",
    "mcp",
    "voice",
    "remote",
    "about",
];

pub(super) struct Gallery {
    pub app: Conversation,
    pub open: Vec<&'static str>,
}
impl App for Gallery {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        for key in self.open.drain(..) {
            ui.open_dialog(key);
        }
        // An opened computer renders in place of the local view, as in the window.
        #[cfg(windows)]
        if self.app.show_computer(ui) {
            return;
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
        full_access: true,
        relay_actions_v1: false,
        content_connections: false,
    });
    app
}

pub(super) fn shoot(gallery: &mut Gallery, width: f32, height: f32, name: &str) {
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
fn relay_device_list_displays_platforms_and_keeps_actions_bound_to_the_right_device() {
    use cpui::accesskit::Role;
    let home = tempfile::tempdir().unwrap();
    let now = crate::wall_time::now_ms();
    let setup = |lang, dark| {
        let mut app = app(lang, dark, 1.);
        app.product.host.app_info.as_mut().unwrap().data_dir = home.path().to_string_lossy().into();
        app.product.host.remote = json!({
            "relayProfileId":"studio","relaySavedId":"studio","relayOrigin":"https://relay.example.org:50000",
            "relayOnline":true,"relayRegistrationMs":34,"devices":[
                {"id":"relay:A3m9Tf","name":"Relay A3m9Tf","platform":"android","model":"Pixel 9 Pro","lastSeenAt":now-90_000},
                {"id":"relay:F8xd6B","name":"Relay F8xd6B","platform":"ios","model":"iPhone 16 Pro","lastSeenAt":now-3_600_000},
                {"id":"relay:N6cs2Q","name":"Relay N6cs2Q","platform":"windows","lastSeenAt":now-86_400_000},
                {"id":"relay:old123","name":"Relay old123","createdAt":now-172_800_000}
            ]
        });
        app.product.settings_page = Some("remote".into());
        Gallery { app, open: vec![] }
    };
    for (lang, dark, width, name) in [
        ("zh", false, 1080., "devices-light"),
        ("zh", true, 1080., "devices-dark"),
        ("en", false, 450., "devices-narrow"),
    ] {
        let mut gallery = setup(lang, dark);
        if width < 600. {
            gallery.app.product.prefs["deviceAliases"] = json!({"relay:A3m9Tf":"This is a very long device label that should never overlap the menu"});
        }
        shoot(&mut gallery, width, 850., name);
    }
    let mut d = crate::test_driver::Driver::with_size(setup("zh", false), 1080., 850.);
    for _ in 0..6 {
        d.frame();
    }
    let open = |d: &mut crate::test_driver::Driver<Gallery>, label: &str| {
        d.click(Role::Button, label);
        for _ in 0..4 {
            d.frame();
        }
    };
    open(&mut d, "设备操作 · Pixel 9 Pro · A3m9Tf");
    d.click(Role::MenuItem, "设置备注");
    for _ in 0..5 {
        d.frame();
    }
    d.type_text("Travel");
    d.click(Role::Button, "保存");
    for _ in 0..6 {
        d.frame();
    }
    assert_eq!(
        d.app.app.product.prefs["deviceAliases"]["relay:A3m9Tf"],
        "Travel"
    );
    open(&mut d, "设备操作 · iPhone 16 Pro · F8xd6B");
    d.click(Role::MenuItem, "撤销访问");
    let (method, args, detail) = d
        .app
        .app
        .product
        .dialogs
        .confirm
        .as_ref()
        .expect("confirmation");
    assert_eq!(*method, "remote.revokeDevice");
    assert_eq!(args["deviceId"], "relay:F8xd6B");
    assert!(detail.contains("iPhone") && detail.contains("F8xd6B"));
}

#[cfg(windows)]
#[test]
fn saved_relay_connect_offers_automatic_reconnection_without_changing_lan() {
    use crate::backend::{Backend, Command};
    use cpui::accesskit::{Role, Toggled};
    let mut app = app("zh", false, 1.25);
    app.product.settings_page = Some("remote".into());
    app.product.host.remote = json!({"relaySavedId":"studio","relayOrigin":"https://relay.example.org:50000","devices":[]});
    app.product.settings["remoteResume"] = json!(false);
    let (backend, mut commands) = Backend::recording();
    app.backend = Some(backend);
    let mut d = crate::test_driver::Driver::with_size(Gallery { app, open: vec![] }, 1152., 780.);
    for _ in 0..5 {
        d.frame();
    }
    let label = "启动时自动连接中继";
    assert_eq!(d.node(Role::Switch, label).toggled(), Some(Toggled::True));
    d.click(Role::Switch, label);
    d.frame();
    assert_eq!(d.node(Role::Switch, label).toggled(), Some(Toggled::False));
    assert!(std::iter::from_fn(|| commands.try_recv().ok()).any(|cmd| {
        matches!(cmd, Command::Rpc(_, "settings.update", params)
            if params == json!({"patch":{"relayResume":false}}))
    }));
    d.click(Role::Button, "连接");
    assert!(std::iter::from_fn(|| commands.try_recv().ok()).any(|cmd| {
        matches!(cmd, Command::Rpc(_, "remote.set", params)
            if params == json!({"enabled":true,"relayProfileId":"studio"}))
    }));
    assert_eq!(d.app.app.product.settings["remoteResume"], false);
}

#[cfg(windows)]
#[test]
fn relay_offscreen_local_host_and_controller() {
    use arco_mobile::{Entry, View};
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
        "relayProfileId":"studio", "relaySavedId":"studio","relayOrigin":"https://relay.example.org:50000", "relayOnline":true, "relayRegistrationMs":34, "devices":[],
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
    gallery.app.product.settings["relayResume"] = json!(true);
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
    gallery.app.relay.sample_directory(View {
        origin: "https://relay.example.org:50000".into(),
        ..View::default()
    });
    shoot(&mut gallery, 900., 600., "relay-connect-confirm");
    gallery.app.relay.sample_directory(View {
        origin: "https://relay.example.org:50000".into(),
        fingerprint: "0000 1111 2222 3333 4444".into(),
        ..View::default()
    });
    shoot(&mut gallery, 900., 600., "relay-connect-code");
    gallery.app.relay.sample_directory(View {
        hosts: vec![
            Entry::new(STUDIO, "工作室", "https://relay.example.org · 1700000000"),
            Entry::new(
                LAPTOP,
                "MacBook Pro",
                "https://relay.example.org · 1700000000",
            ),
        ],
        ..View::default()
    });
    shoot(&mut gallery, 1024., 760., "relay-computers");
    // An opened computer shows the whole local interface, served by that computer.
    gallery.app.relay.sample_computer(computer_view(
        STUDIO,
        "工作室",
        home.path(),
        "精确统计 ART 逻辑垃圾量",
    ));
    gallery.app.relay.sample_shown().unwrap().sample_latency(68);
    settle(&mut gallery);
    shoot(&mut gallery, 1024., 760., "relay-computer-zh");
    gallery.app.product.prefs["theme"] = json!("dark");
    shoot(&mut gallery, 1024., 760., "relay-computer-dark");
    gallery.app.product.prefs["theme"] = json!("light");
    gallery.app.product.prefs["language"] = json!("en");
    shoot(&mut gallery, 1024., 760., "relay-computer");
    let mut connecting = computer_view(LAPTOP, "MacBook Pro", home.path(), "Review");
    connecting.product.ready = false;
    gallery.app.relay.sample_computer(connecting);
    shoot(&mut gallery, 1024., 760., "relay-computer-connecting");
    gallery
        .app
        .relay
        .sample_shown()
        .unwrap()
        .guest
        .as_mut()
        .unwrap()
        .failure = Some(arco_mobile::Failure::UntrustedKey);
    shoot(&mut gallery, 1024., 760., "relay-computer-failed");
    gallery.app.return_local();
    shoot(&mut gallery, 1024., 760., "relay-local");
}

const STUDIO: &str = "4b7d2e6a-61a4-4c8e-9f1d-2a5c7e0b3d91";
const LAPTOP: &str = "9e3f1c52-08b7-4d6a-b2e4-71c9a0f5d863";

/// A paired computer's view over the conversation fixture, with the tool rows of a real turn.
#[cfg(windows)]
fn computer_view(card: &str, name: &str, home: &std::path::Path, title: &str) -> Box<Conversation> {
    use arco_proto::{Item, ItemKind, ToolCall, ToolKind, ToolStatus};
    let mut view = crate::render_tests::conversation_fixture();
    view.product.connected = true;
    view.product.host.app_info = Some(arco_proto::rpc::AppInfo {
        version: "1.1.5".into(),
        protocol_version: 1,
        platform: "windows".into(),
        hostname: name.into(),
        home_dir: "C:/Users/remote".into(),
        data_dir: "C:/Users/remote/.arco".into(),
        remote_client: true,
        full_access: true,
        relay_actions_v1: true,
        content_connections: false,
    });
    for thread in &mut view.catalog {
        thread.title = title.into();
    }
    if let Some(thread) = view.product.thread.as_mut() {
        thread.title = title.into();
    }
    view.product.sidebar.dirty = true;
    for (ordinal, kind, title, status) in [
        (1, ToolKind::Edit, "Edit files", ToolStatus::Completed),
        (2, ToolKind::Execute, "Run command", ToolStatus::Failed),
    ] {
        view.timeline.set(Item {
            id: format!("tool-{ordinal}"),
            ordinal,
            ts: None,
            turn_id: None,
            kind: ItemKind::ToolCall(ToolCall {
                call_id: format!("call-{ordinal}"),
                kind,
                name: None,
                title: title.into(),
                status,
                input: None,
                output: None,
                content: vec![],
                locations: vec![],
                child_thread_ids: vec![],
            }),
        });
    }
    Conversation::sample_computer(card, name, home, view)
}

/// Frames until the shown computer has read its drafts, as it does once after opening.
#[cfg(windows)]
fn settle(gallery: &mut Gallery) {
    let mut target = Offscreen::new(1024., 760., 1.).unwrap();
    let mut context = Context::new(Theme::light());
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        context.frame(&mut target, gallery);
        if gallery
            .app
            .relay
            .sample_shown()
            .is_some_and(|view| !view.drafts_loading())
        {
            return;
        }
        assert!(std::time::Instant::now() < until, "drafts never loaded");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[cfg(windows)]
#[test]
fn computers_replace_the_whole_window_and_keep_their_own_state() {
    use arco_mobile::{Entry, View};
    use cpui::accesskit::Role;
    let home = tempfile::tempdir().unwrap();
    let mut app = app("en", false, 1.);
    app.product.host.app_info.as_mut().unwrap().data_dir = home.path().to_string_lossy().into();
    let mut d = crate::test_driver::Driver::with_size(Gallery { app, open: vec![] }, 1080., 900.);
    d.frame();
    d.app.app.relay.sample_directory(View {
        hosts: vec![
            Entry::new(STUDIO, "Studio", "https://relay.example.org · 1700000000"),
            Entry::new(LAPTOP, "Laptop", "https://relay.example.org · 1700000000"),
        ],
        ..View::default()
    });
    for (card, name) in [(STUDIO, "Studio"), (LAPTOP, "Laptop")] {
        let view = computer_view(card, name, home.path(), &format!("Review on {name}"));
        view.sample_latency(if card == STUDIO { 68 } else { 281 });
        d.app.app.relay.sample_computer(view);
    }
    d.app.app.return_local();
    // Buttons carry their name as a label, rendered text as a value.
    let label = |d: &crate::test_driver::Driver<Gallery>, text: &str| {
        d.nodes()
            .iter()
            .any(|(_, n)| n.label().or(n.value()) == Some(text))
    };
    let settle = |d: &mut crate::test_driver::Driver<Gallery>| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            d.frame();
            let ready = d
                .app
                .app
                .relay
                .sample_shown()
                .is_none_or(|view| !view.drafts_loading());
            if ready {
                d.frame();
                return;
            }
            assert!(std::time::Instant::now() < until, "drafts never loaded");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    settle(&mut d);
    assert!(label(&d, "Parity fixture"));
    assert!(!label(&d, "Review on Studio"));
    for (host, expected) in [("Studio", "68 ms"), ("Laptop", "281 ms")] {
        let row = d.node(Role::Button, host);
        assert!(
            row.description()
                .is_some_and(|text| text.ends_with(expected)),
            "{host} {:?}",
            row.description()
        );
    }
    let composer = crate::assets::t("native.messageLabel");
    for (host, text) in [("Studio", "studio draft"), ("Laptop", "laptop draft")] {
        d.click(Role::Button, host);
        settle(&mut d);
        // The whole window shows the computer: its threads, its timeline and its name.
        assert!(label(&d, &format!("Review on {host}")), "{host}");
        assert!(!label(&d, "Parity fixture"), "{host}");
        d.click(Role::MultilineTextInput, composer);
        d.type_text(text);
        let view = d.app.app.relay.sample_shown().unwrap();
        assert_eq!(view.drafts["codex:fixture"], text);
        assert_eq!(view.computer_name(), Some(host));
    }
    d.click(Role::Button, "This computer");
    settle(&mut d);
    assert!(label(&d, "Parity fixture"));
    assert!(!label(&d, "Review on Laptop"));
    assert!(
        d.app
            .app
            .drafts
            .get("codex:fixture")
            .is_none_or(String::is_empty)
    );
    d.click(Role::Button, "Studio");
    settle(&mut d);
    let view = d.app.app.relay.sample_shown().unwrap();
    assert_eq!(view.drafts["codex:fixture"], "studio draft");
    assert_eq!(view.computer_name(), Some("Studio"));
}

#[cfg(windows)]
#[test]
fn computer_views_share_this_pcs_look_and_keep_it_off_the_computer() {
    let home = tempfile::tempdir().unwrap();
    let mut app = app("en", false, 1.);
    app.product.host.app_info.as_mut().unwrap().data_dir = home.path().to_string_lossy().into();
    let mut d = crate::test_driver::Driver::with_size(Gallery { app, open: vec![] }, 1080., 900.);
    d.frame();
    d.app.app.relay.sample_directory(arco_mobile::View {
        hosts: vec![arco_mobile::Entry::new(STUDIO, "Studio", "")],
        ..Default::default()
    });
    d.app
        .app
        .relay
        .sample_computer(computer_view(STUDIO, "Studio", home.path(), "Review"));
    d.frame();
    d.frame();
    let view = d.app.app.relay.sample_shown().unwrap();
    assert_eq!(view.product.prefs["fontSans"], "Arial");
    assert_eq!(
        view.product.prefs["customThemes"][0]["id"],
        "custom-gallery"
    );
    // The computer's own stored document replaces the view's but never its look.
    view.receive_preferences(
        json!({"theme": "dark", "fontSans": "Comic Sans MS", "filters": {"x": 1}}),
    );
    assert_eq!(view.product.prefs["fontSans"], "Arial");
    assert_eq!(view.product.prefs["theme"], "light");
    assert_eq!(view.product.prefs["filters"]["x"], 1);
    let mut stored = view.product.prefs.clone();
    crate::relay::strip_shared(&mut stored);
    assert!(stored.get("fontSans").is_none() && stored.get("theme").is_none());
    assert_eq!(stored["filters"]["x"], 1);
    // A look chosen in the computer's view applies to this PC and every view.
    view.pref("theme", json!("dark"));
    d.frame();
    assert_eq!(d.app.app.product.prefs["theme"], "dark");
    d.frame();
    let view = d.app.app.relay.sample_shown().unwrap();
    assert_eq!(view.product.prefs["theme"], "dark");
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
fn dialog_fixtures() -> [(&'static str, Setup); 8] {
    [
        ("confirm", |app| {
            app.product.dialogs.confirm =
                Some(("remote.revokeDevice", json!({}), "撤销设备访问？".into()));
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
        let nav = d.node(Role::Link, "智能体").bounds().unwrap();
        let control = d
            .node(Role::Button, "Claude Code · 1.2.3")
            .bounds()
            .unwrap();
        let room = f64::from(width) / zoom;
        for page in PAGES {
            let label = match page {
                "mcp" => "MCP".to_owned(),
                "harnesses" => crate::assets::text(&before, "harness.title"),
                _ => crate::assets::text(&before, &format!("settings.{page}")),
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
fn computer_use_can_be_disabled_from_thread_settings() {
    use crate::backend::{Backend, Command};
    use cpui::accesskit::Role;
    let mut app = app("zh", false, 1.);
    let (backend, mut commands) = Backend::recording();
    app.backend = Some(backend);
    app.product.settings_page = Some("threads".into());
    app.product.settings["computerUse"] = json!(true);
    let mut d = crate::test_driver::Driver::with_size(Gallery { app, open: vec![] }, 1080., 800.);
    for _ in 0..4 {
        d.frame();
    }
    crate::render_tests::save(&d.r, "computer-use");
    d.click(Role::Switch, "电脑操作 · Computer Use");
    while let Ok(command) = commands.try_recv() {
        if let Command::Rpc(_, "settings.update", params) = command {
            assert_eq!(params["patch"], json!({"computerUse":false}));
            return;
        }
    }
    panic!("Missing settings update");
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
    app.product.host.autostart = Some(Some(true));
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
        assert_eq!(d.app.app.product.host.autostart, Some(Some(true)));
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
    gallery.app.product.host.autostart = Some(Some(false));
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

#[cfg(windows)]
#[test]
fn opened_computers_reconnect_in_the_background_once_the_local_view_settles() {
    use arco_mobile::{Entry, View};
    let home = tempfile::tempdir().unwrap();
    let mut app = app("en", false, 1.);
    app.product.host.app_info.as_mut().unwrap().data_dir = home.path().to_string_lossy().into();
    app.product.prefs["openComputers"] = json!([STUDIO, LAPTOP, "missing"]);
    let mut d = crate::test_driver::Driver::with_size(Gallery { app, open: vec![] }, 1080., 900.);
    d.frame();
    d.app.app.relay.sample_directory(View {
        hosts: vec![
            Entry::new(STUDIO, "Studio", "https://relay.example.org · 1700000000"),
            Entry::new(LAPTOP, "Laptop", "Pending · https://relay.example.org"),
        ],
        ..View::default()
    });
    // Nothing reconnects before the local conversations are listed.
    d.frame();
    assert!(d.app.app.relay.sample_opened().is_empty());
    d.app.app.product.catalogue.loaded = true;
    d.frame();
    // Only usable cards come back, hidden: the window stays on this computer.
    assert_eq!(d.app.app.relay.sample_opened(), [STUDIO]);
    assert!(!d.app.app.remote_active());
    assert_eq!(
        d.app.app.product.prefs["openComputers"],
        json!([STUDIO, LAPTOP, "missing"])
    );
    d.app.app.relay.sample_disconnect(STUDIO);
    d.frame();
    assert!(d.app.app.relay.sample_opened().is_empty());
    assert_eq!(d.app.app.product.prefs["openComputers"], json!([]));
}

/// The disk refuses the drafts of a computer that the user disconnects.
#[cfg(windows)]
#[test]
fn a_disconnected_computer_offers_a_retry_and_opens_again_with_its_draft() {
    use cpui::accesskit::Role;
    let home = tempfile::tempdir().unwrap();
    let mut app = app("en", false, 1.);
    app.product.host.app_info.as_mut().unwrap().data_dir = home.path().to_string_lossy().into();
    let mut d = crate::test_driver::Driver::with_size(Gallery { app, open: vec![] }, 1080., 900.);
    d.frame();
    d.app.app.relay.sample_directory(arco_mobile::View {
        hosts: vec![arco_mobile::Entry::new(STUDIO, "Studio", "")],
        ..Default::default()
    });
    let view = computer_view(STUDIO, "Studio", home.path(), "Review");
    d.app.app.relay.sample_computer(view);
    settle(&mut d.app);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let wait = |what: &str| {
        assert!(std::time::Instant::now() < until, "{what}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let root = home.path().join("computer-drafts-v1").join(STUDIO);
    std::fs::create_dir_all(root.parent().unwrap()).unwrap();
    // The writer can still be busy with the markers of the view it just opened.
    while std::fs::write(&root, "in the way").is_err() {
        let _ = std::fs::remove_dir_all(&root);
        wait("the drafts directory stayed");
    }
    let view = d.app.app.relay.sample_shown().unwrap();
    view.drafts
        .insert("codex:fixture".into(), "latest words".into());
    view.mark_draft("codex:fixture");
    d.app.app.relay.sample_disconnect(STUDIO);
    let refused = |d: &crate::test_driver::Driver<Gallery>| {
        d.nodes().iter().any(|(_, node)| {
            let told = node.description();
            node.label() == Some("Studio")
                && told.is_some_and(|text| text.ends_with("Drafts not saved"))
        })
    };
    d.frame();
    while !refused(&d) {
        wait("the row never told");
        d.frame();
    }
    // Choosing it again shows why, and starts no second view over the same drafts.
    d.click(Role::Button, "Studio");
    d.frame();
    assert!(d.app.app.remote_active());
    assert!(d.app.app.relay.sample_opened().is_empty());
    std::fs::remove_file(&root).unwrap();
    d.click(Role::Button, crate::assets::t("common.retry"));
    loop {
        d.frame();
        let view = d.app.app.relay.sample_shown();
        if let Some(view) = view.filter(|view| !view.drafts_loading())
            && let Some(text) = view.drafts.get("codex:fixture")
        {
            assert_eq!(text, "latest words");
            break;
        }
        wait("it never opened again");
    }
    assert!(d.app.app.relay.sample_closing().is_empty());
}

#[test]
fn opening_voice_while_its_status_is_pending_does_not_queue_another_read() {
    use crate::backend::{Backend, Command};
    use cpui::accesskit::Role;
    let mut app = app("en", false, 1.);
    let (backend, mut commands) = Backend::recording();
    app.backend = Some(backend);
    app.product.settings_page = Some("threads".into());
    app.product.host.voice = Value::Null;
    app.fetch("voice.status", json!({}), "voice");
    let id = app.product.next;
    let gallery = Gallery { app, open: vec![] };
    let mut d = crate::test_driver::Driver::with_size(gallery, 1152., 780.);
    d.click(Role::Link, crate::assets::t("settings.voice"));
    d.frame();
    assert_eq!(d.app.app.product.settings_page.as_deref(), Some("voice"));
    d.app.app.receive_reply(id, json!({"supported":true}));
    d.frame();
    assert_eq!(d.app.app.product.host.voice["supported"], true);
    let commands = std::iter::from_fn(|| commands.try_recv().ok());
    assert_eq!(
        commands
            .filter(|c| matches!(c, Command::Rpc(_, "voice.status", _)))
            .count(),
        1
    );
}

#[test]
fn a_refused_start_at_sign_in_shows_the_old_value() {
    use cpui::accesskit::{Role, Toggled};
    let mut app = app("zh", false, 1.);
    app.product.settings_page = Some("general".into());
    app.product.host.autostart = Some(Some(true));
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    let gallery = Gallery { app, open: vec![] };
    let mut d = crate::test_driver::Driver::with_size(gallery, 1152., 780.);
    for _ in 0..4 {
        d.frame();
    }
    while commands.try_recv().is_ok() {}
    let label = crate::assets::t("settings.launchAtLogin");
    d.click(Role::Switch, label);
    d.frame();
    assert!(d.node(Role::Switch, label).is_disabled());
    let mut asked = None;
    while let Ok(command) = commands.try_recv() {
        if let crate::backend::Command::Rpc(id, "app.launchAtLogin", _) = command {
            asked = Some(id);
        }
    }
    let app = &mut d.app.app;
    app.reject_reply(asked.unwrap(), "internal".into(), "Access is denied".into());
    for _ in 0..4 {
        d.frame();
    }
    assert_eq!(d.node(Role::Switch, label).toggled(), Some(Toggled::True));
    assert!(!d.node(Role::Switch, label).is_disabled());
}

/// The menu in the list of computers disconnects the one that the window shows.
#[cfg(windows)]
#[test]
fn the_shown_computer_disconnects_at_once_while_it_records() {
    use cpui::accesskit::Role;
    let home = tempfile::tempdir().unwrap();
    let mut app = app("en", false, 1.);
    app.product.host.app_info.as_mut().unwrap().data_dir = home.path().to_string_lossy().into();
    let mut d = crate::test_driver::Driver::with_size(Gallery { app, open: vec![] }, 1080., 900.);
    d.frame();
    d.app.app.relay.sample_directory(arco_mobile::View {
        hosts: vec![arco_mobile::Entry::new(STUDIO, "Studio", "")],
        ..Default::default()
    });
    let mut view = computer_view(STUDIO, "Studio", home.path(), "Review");
    let microphone = crate::voice::shutdown_tests::SlowMicrophone::of(&mut view);
    d.app.app.relay.sample_computer(view);
    settle(&mut d.app);
    d.frame();
    let row = d.node(Role::Button, "Studio").bounds().unwrap();
    let more = d.nodes().into_iter().map(|(_, node)| node).find(|node| {
        let beside = |at: cpui::accesskit::Rect| at.y0 < row.y1 && at.y1 > row.y0;
        node.label() == Some("More actions") && node.bounds().is_some_and(beside)
    });
    d.click_node(&more.unwrap());
    d.frame();
    d.click(Role::MenuItem, "Disconnect");
    assert!(d.app.app.relay.sample_opened().is_empty());
    assert!(!microphone.held_up(), "the window stood still");
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !microphone.gone() {
        assert!(std::time::Instant::now() < until, "nobody lets go of it");
        std::thread::sleep(std::time::Duration::from_millis(20));
        d.frame();
    }
    assert!(!microphone.held_up());
}
