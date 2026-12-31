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
    // Offscreen layout fixtures do not require a system browser runtime.
    #[cfg(windows)]
    {
        app.link_ui.available = Some(true);
    }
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
        kind: ItemKind::user(vec![
            ContentBlock::Text {
                text: "Inspect the attachment.".into(),
            },
            ContentBlock::Image {
                mime_type: "image/png".into(),
                data: Some(STANDARD.encode(include_bytes!("../../desktop/icons/128x128.png"))),
                uri: None,
            },
        ]),
    });
    app.timeline.set(Item{id:"answer".into(),ordinal:3,ts:None,turn_id:None,kind:ItemKind::AgentMessage{streaming:false,text:"## Fixture review\n\nMixed text · 中文 · العربية\n\n| File | Result |\n| --- | --- |\n| sample.txt | OK |\n\n$$\\frac{1}{2}$$\n\n```rust\nlet n = 2;\n```".into()}});
    Fixture(app)
}
pub(crate) fn conversation_fixture() -> Conversation {
    fixture().0
}
/// Draws `app` at 100%, for a check that names places in window pixels. Arco itself starts at 110%.
pub(crate) fn unscaled(mut app: Conversation) -> Conversation {
    app.product.prefs["uiZoom"] = json!(1.);
    app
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

#[path = "render_tests/at_work.rs"]
mod at_work;
#[path = "render_tests/children.rs"]
mod children;
#[path = "render_tests/composer.rs"]
mod composer;
#[path = "render_tests/family.rs"]
mod family;
#[path = "render_tests/files.rs"]
mod files;
#[path = "render_tests/navigation.rs"]
mod navigation;
#[path = "render_tests/preferences.rs"]
mod preferences;
#[path = "render_tests/side_by_side.rs"]
mod side_by_side;
#[path = "render_tests/teams.rs"]
mod teams;
#[path = "render_tests/usage.rs"]
mod usage;
#[path = "render_tests/workflows.rs"]
mod workflows;
#[path = "render_tests/workspace.rs"]
mod workspace;

#[test]
fn device_zoom_defaults_to_110_percent_and_preserves_explicit_choices() {
    let mut view = fixture();
    let mut ctx = Context::new(Theme::light());
    let mut target =
        Offscreen::with_fonts(1440., 860., 1., &assets::fonts(&view.0.product.prefs)).unwrap();
    for (setting, expected) in [
        (None, 1.10),
        (Some(1.0), 1.0),
        (Some(1.25), 1.25),
        (None, 1.10),
    ] {
        if let Some(zoom) = setting {
            view.0.product.prefs["uiZoom"] = json!(zoom);
        } else {
            view.0
                .product
                .prefs
                .as_object_mut()
                .unwrap()
                .remove("uiZoom");
        }
        for _ in 0..4 {
            ctx.frame(&mut target, &mut view);
        }
        assert_eq!(assets::ui_zoom(&view.0.product.prefs), expected);
        assert_eq!(ctx.zoom(), expected as f32);
        assert_eq!(view.0.product.prefs["uiZoom"].as_f64(), setting);
        assert_eq!(view.0.column_target(), 728.);
    }
}

#[test]
fn conversation_columns_render_neutral_navigation_and_aligned_content() {
    for (preset, dark) in [("standard", false), ("wide", false), ("wide", true)] {
        let mut view = fixture();
        let app = &mut view.0;
        if preset == "wide" {
            app.product.prefs["chatWidth"] = json!(preset);
        }
        app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
        app.product.prefs["sidebarWidth"] = json!(276);
        app.product.prefs["projectExpanded"] = json!({"C:/fixture/workspace":true});
        app.product.catalogue.projects=serde_json::from_value(json!([{"path":"C:/fixture/workspace","name":"workspace","exists":true,"pinned":false,"hidden":false,"added":true,"threadCount":4,"rootThreadCount":4,"lastActivityAt":1,"lastRootActivityAt":1}])).unwrap();
        let mut threads = Vec::new();
        for (i, title) in [
            "检查桌面端的会话显示效果",
            "整理命令记录与缩略图",
            "核对这周的更新",
            "调整字号与间距",
        ]
        .iter()
        .enumerate()
        {
            let mut t = app.product.thread.clone().unwrap();
            if i > 0 {
                t.id = format!("codex:demo-{i}");
            }
            t.status = if i == 1 {
                arco_proto::ThreadStatus::Running
            } else {
                arco_proto::ThreadStatus::Idle
            };
            t.title = title.to_string();
            t.updated_at = 100 - i as i64;
            t.child_count = 0;
            threads.push(t);
        }
        app.upsert(threads);
        app.timeline = Default::default();
        app.timeline.set(Item {
            id: "ask".into(),
            ordinal: 1,
            ts: None,
            turn_id: None,
            kind: ItemKind::user(vec![ContentBlock::Text {
                text: "这两种宽度怎么选？".into(),
            }]),
        });
        app.timeline.set(Item{id:"answer".into(),ordinal:2,ts:None,turn_id:None,kind:ItemKind::AgentMessage{streaming:false,text:"## 会话显示\n\n标准宽度适合连续阅读，宽版可以给代码和表格留出更多空间。正文和输入框使用同一列宽。窗口变窄时，内容会自动收进可用区域，重新放大后恢复原来的宽度。\n\n| 设置 | 适合的内容 | 默认字号下的宽度 |\n|---|---|---|\n| 标准 | 长段落、讨论记录 | 728 px |\n| 宽版 | 表格、代码和日志 | 1088 px |\n\n### 操作方式\n\n- 在会话两侧拖动，可以精确调整阅读区域。\n- 双击把手，恢复当前档位。\n\n```rust\nlet width = column.min(available);\n```".into()}});
        let mut target =
            Offscreen::with_fonts(1720., 900., 1., &assets::fonts(&app.product.prefs)).unwrap();
        let mut ctx = Context::new(assets::theme(&app.product.prefs, dark));
        for _ in 0..6 {
            ctx.frame(&mut target, &mut view);
        }
        assert_eq!(ctx.zoom(), 1.1);
        let expected = if preset == "wide" { 1197. } else { 801. };
        assert!((view.0.column_target() * ctx.zoom() - expected).abs() < 0.5);
        let snap = target.snapshot();
        let pixel = snap.pixels[4 * snap.width as usize + 5];
        let chrome = crate::surface::chrome();
        for (shift, want) in [(16, chrome.r), (8, chrome.g), (0, chrome.b)] {
            let got = (pixel >> shift & 255) as f32;
            assert!((got - want * 255.).abs() <= 3., "{pixel:x} {chrome:?}");
        }
        save(
            &target,
            &format!("layout-{preset}-{}", if dark { "dark" } else { "light" }),
        );
    }
}
