//! Offscreen screenshots of every settings page and form dialog, for visual review.
//! Run with `--ignored settings_gallery` and `ARCO_SNAPSHOT_DIR` set.
use crate::Conversation;
use cpui::{App, Context, Offscreen, Theme, Ui};
use serde_json::{Value, json};

const PAGES: [&str; 8] = [
    "general",
    "threads",
    "appearance",
    "notifications",
    "agents",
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

fn app(language: &str, dark: bool, zoom: f64) -> Conversation {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.prefs["language"] = json!(language);
    app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
    app.product.prefs["uiZoom"] = json!(zoom);
    app.product.prefs["fontSans"] = json!("Arial");
    app.product.prefs["fontMono"] = json!("Consolas");
    app.product.prefs["customThemes"] = json!([custom_theme()]);
    app.product.agents = agents();
    app.product.voice = json!({
        "supported": true, "languageHint": true, "mode": "local",
        "models": [
            {"id": "sensevoice-small", "name": "SenseVoice Small", "description": "Fast multilingual model",
             "installed": true, "active": true, "installedBytes": 240_000_000u64},
            {"id": "paraformer-zh", "name": "Paraformer", "description": "Chinese model",
             "installed": false, "downloadBytes": 220_000_000u64}
        ]
    });
    app.product.remote = json!({
        "lanUrl": "http://192.168.1.20:4180",
        "pairingExpiresAt": 4_102_444_800_000i64,
        "devices": [{"id": "phone", "name": "iPhone 17"}, {"id": "tablet", "name": "iPad Air"}]
    });
    app.product.pairing = json!({"code": "482913", "url": "http://192.168.1.20:4180/pair#482913", "expiresAt": 4_102_444_800_000i64});
    app.product.update = json!({
        "available": true, "latestVersion": "0.6.0", "canAutoInstall": true,
        "notes": "Faster history.\nCalmer settings.", "releaseUrl": "https://example.invalid/release"
    });
    app.product.app_info = Some(arco_proto::rpc::AppInfo {
        version: "0.5.37".into(),
        protocol_version: 7,
        platform: "windows".into(),
        hostname: "FIXTURE-PC".into(),
        home_dir: "C:/Users/fixture".into(),
        data_dir: "C:/Users/fixture/.arco".into(),
        remote_client: false,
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
    type Setup = fn(&mut Conversation) -> Vec<&'static str>;
    let dialogs: [(&str, Setup); 9] = [
        ("confirm", |app| {
            app.product.confirm = Some(("remote.revokeDevice", json!({}), "撤销设备访问？".into()));
            vec![]
        }),
        ("auth", |app| {
            app.product.auth = Some(arco_proto::rpc::AuthenticateResult {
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
                app.product.fields.insert(key.into(), value.into());
            }
            vec!["rename"]
        }),
        ("reply", |app| {
            app.product.reply_open = true;
            app.product
                .fields
                .insert("reply:thread".into(), app.selected.clone());
            app.product
                .fields
                .insert("reply:quote".into(), "Mixed text · 中文 · العربية".into());
            vec![]
        }),
        ("theme-editor", |app| {
            app.product.settings_page = Some("appearance".into());
            app.product.theme_edit = Some(custom_theme());
            vec!["theme-editor"]
        }),
        ("delete-theme", |app| {
            app.product.settings_page = Some("appearance".into());
            app.product.theme_edit = Some(custom_theme());
            vec!["theme-editor", "delete-theme"]
        }),
        ("search", |_| vec!["search"]),
        ("filters", |_| vec!["filters"]),
    ];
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
            let label = crate::assets::text(&before, &format!("settings.{page}"));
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
        d.click(Role::Button, &crate::assets::t("git.back"));
        d.frame();
        assert!(d.app.app.product.settings_page.is_none());
        assert_eq!(d.app.app.product.prefs, before);
        assert_eq!(d.app.app.selected, selected);
    }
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
    gallery.app.product.autostart = Some(false);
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
