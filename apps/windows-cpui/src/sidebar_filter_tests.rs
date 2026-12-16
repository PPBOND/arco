//! The sidebar's filters dialog, driven in real rendered frames. With `ARCO_SNAPSHOT_DIR` each
//! state is also written as PNG.
use crate::{Conversation, assets, backend::Command, test_driver::Driver};
use cpui::accesskit::{Node, Rect, Role, Toggled};
use cpui::{App, Context, Offscreen, Theme, Ui};
use serde_json::json;

struct Page {
    app: Conversation,
    open: bool,
}
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if std::mem::take(&mut self.open) {
            ui.open_dialog("filters");
        }
        self.app.render(ui);
    }
}

struct Paging(Conversation, bool);
impl App for Paging {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        assets::set_current(&self.0.product.prefs, self.1);
        self.0.sidebar(ui);
    }
}

#[test]
fn sidebar_paging_groups_the_project_and_keeps_global_history_separate() {
    for (width, lang, dark) in [(256., "zh", false), (220., "zh", true), (256., "en", false)] {
        let app = sidebar_fixture(lang, dark);
        let path = "C:/fixture/workspace";
        let fonts = assets::fonts(&app.product.prefs);
        let mut d = Driver {
            r: Offscreen::with_fonts(width, 530., 1.25, &fonts).unwrap(),
            ctx: Context::new(Theme {
                motion: 0.,
                ..assets::theme(&app.product.prefs, dark)
            }),
            app: Paging(app, dark),
        };
        for _ in 0..5 {
            d.frame();
        }
        crate::render_tests::save(&d.r, &format!("sidebar-paging-{lang}-{width}"));
        let show = t("sidebar.showMore").replace("{n}", "494");
        let load = t("sidebar.loadMore").replace("{n}", "14");
        let history = t("sidebar.loadOlder");
        let a = d.node(Role::Button, &show).bounds().unwrap();
        let b = d.node(Role::Button, &load).bounds().unwrap();
        let c = d.node(Role::Button, history).bounds().unwrap();
        assert!(
            a.x1 <= b.x0 && (a.y0 - b.y0).abs() < 1. && a.y1 <= c.y0,
            "{a:?} {b:?} {c:?}"
        );
        assert!(b.x1 <= f64::from(width) && c.x1 <= f64::from(width));
        d.click(Role::Button, &load);
        d.frame();
        assert!(
            d.app
                .0
                .product
                .catalogue
                .pages
                .get(&crate::catalogue::Scope::Project(path.into()))
                .is_some_and(|p| p.pending)
        );
        assert!(!d.app.0.catalog_pending);
        d.click(Role::Button, history);
        d.frame();
        assert!(d.app.0.catalog_pending);
        d.click(Role::Button, &show);
        d.frame();
        assert!(d.app.0.product.sidebar.expanded.contains(path));
    }
}

fn sidebar_fixture(lang: &str, dark: bool) -> Conversation {
    let mut app = crate::render_tests::conversation_fixture();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let path = "C:/fixture/workspace";
    app.product.prefs = json!({"language":lang,"themeId":"default","theme":if dark{"dark"}else{"light"},"projectExpanded":{(path):true}});
    app.product.connected = true;
    app.catalog_pending = false;
    app.product.catalogue.cursor = Some("earlier".into());
    app.product.catalogue.projects=serde_json::from_value(json!([{"path":path,"name":"workspace","exists":true,"pinned":false,"hidden":false,"added":true,"threadCount":513,"rootThreadCount":513,"lastActivityAt":now,"lastRootActivityAt":now}])).unwrap();
    let template = app.product.thread.clone().unwrap();
    app.upsert(
        (0..499)
            .map(|i| {
                let mut thread = template.clone();
                thread.updated_at = now - i;
                if i > 0 {
                    thread.id = format!("codex:row{i}");
                }
                thread.title = match i {
                    0 => "Benchmark text".into(),
                    1 => "Benchmark small".into(),
                    2 => "Benchmark heavy".into(),
                    3 => "Benchmark stream".into(),
                    _ => format!("Benchmark catalog {i}"),
                };
                thread.child_count = 0;
                thread
            })
            .collect(),
    );
    app
}

fn agent(id: &str, name: &str, kind: &str, installed: bool) -> arco_proto::AgentInfo {
    serde_json::from_value(json!({
        "id": id, "name": name, "kind": kind, "installed": installed,
        "auth": {"state": "ok", "methods": []},
        "capabilities": {
            "imageInput": true, "midTurnInput": false, "resume": true, "listSessions": true
        }
    }))
    .unwrap()
}

/// Two installed agents, two that are not, and a session of an agent no longer listed.
fn fixture() -> Conversation {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.agents = vec![
        agent("codex", "Codex", "codex", true),
        agent("claude", "Claude Code", "claude", true),
        agent("kiro", "Kiro", "acp", false),
        agent("gemini", "Gemini", "acp", false),
    ];
    let thread = serde_json::from_value(json!({
        "id": "scratch:one", "nativeId": "one", "agentId": "scratch", "title": "Scratch",
        "cwd": "C:/fixture/workspace", "source": "cli", "status": "idle", "updatedAt": 0,
        "live": false, "resumable": true, "childCount": 0, "archived": false
    }))
    .unwrap();
    app.upsert(vec![thread]);
    app
}

fn driver(app: Conversation, width: f32, height: f32) -> Driver<Page> {
    let fonts = assets::fonts(&app.product.prefs);
    let mut driver = Driver {
        r: Offscreen::with_fonts(width, height, 1.25, &fonts).unwrap(),
        ctx: Context::new(Theme {
            motion: 0.,
            ..Theme::light()
        }),
        app: Page { app, open: true },
    };
    for _ in 0..4 {
        driver.frame();
    }
    driver
}

fn t(key: &'static str) -> &'static str {
    assets::t(key)
}

fn within(inner: Rect, outer: Rect) -> bool {
    inner.x0 >= outer.x0 && inner.x1 <= outer.x1 && inner.y0 >= outer.y0 && inner.y1 <= outer.y1
}

fn dialog(d: &Driver<Page>) -> Rect {
    d.node(Role::Dialog, t("sidebar.filter")).bounds().unwrap()
}

/// The node of `role` named `label` in the dialog, not one of the window behind it.
fn find(d: &Driver<Page>, role: Role, label: &str) -> Option<Node> {
    let panel = dialog(d);
    d.nodes().into_iter().map(|(_, node)| node).find(|node| {
        node.role() == role
            && node.label() == Some(label)
            && node.bounds().is_some_and(|bounds| within(bounds, panel))
    })
}

fn node(d: &Driver<Page>, role: Role, label: &str) -> Node {
    find(d, role, label).unwrap_or_else(|| panic!("no {role:?} {label} in the dialog"))
}

fn press(d: &mut Driver<Page>, role: Role, label: &str) {
    let target = node(d, role, label);
    d.click_node(&target);
    d.frame();
}

fn save(d: &Driver<Page>, name: &str) {
    let Some(directory) = std::env::var_os("ARCO_SNAPSHOT_DIR") else {
        return;
    };
    std::fs::create_dir_all(&directory).unwrap();
    let path = std::path::PathBuf::from(directory).join(format!("{name}.png"));
    let frame = d.r.snapshot();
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
fn filter_chips_write_the_filters_and_clearing_restores_the_defaults() {
    let mut app = fixture();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    let mut d = driver(app, 1152., 900.);
    clear_filters(&mut d);
    assert!(find(&d, Role::Button, "Kiro").is_some());
    assert!(find(&d, Role::Button, "Gemini").is_some());
    assert!(find(&d, Role::Button, t("sidebar.showLess")).is_some());
    assert!(node(&d, Role::Button, t("sidebar.clearFilters")).is_disabled());

    while commands.try_recv().is_ok() {}
    d.app.app.product.catalogue.again = false;
    press(&mut d, Role::Button, "Codex");
    let filters = &d.app.app.product.prefs["filters"];
    assert_eq!(filters["agentIds"], json!(["codex"]));
    assert_eq!(
        node(&d, Role::Button, "Codex").toggled(),
        Some(Toggled::True)
    );
    let mut listed = false;
    while let Ok(command) = commands.try_recv() {
        listed |= matches!(command, Command::Catalog(_));
    }
    assert!(
        listed || d.app.app.product.catalogue.again,
        "a changed filter lists the catalogue again"
    );

    press(&mut d, Role::Button, t("source.cli"));
    press(&mut d, Role::Switch, t("sidebar.showArchived"));
    let filters = &d.app.app.product.prefs["filters"];
    assert_eq!(filters["sources"], json!(["cli"]));
    assert_eq!(filters["showArchived"], json!(true));
    assert!(!node(&d, Role::Button, t("sidebar.clearFilters")).is_disabled());
    save(&d, "sidebar-filters-chosen");

    press(&mut d, Role::Button, t("sidebar.clearFilters"));
    assert_eq!(
        d.app.app.product.prefs["filters"],
        json!({
            "agentIds": [], "sources": [], "showArchived": false, "showHidden": false,
            "showInternal": false
        })
    );
    assert_eq!(
        node(&d, Role::Button, "Codex").toggled(),
        Some(Toggled::False)
    );
    assert!(node(&d, Role::Button, t("sidebar.clearFilters")).is_disabled());
}

fn clear_filters(d: &mut crate::test_driver::Driver<crate::sidebar::filter_tests::Page>) {
    save(d, "sidebar-filters-open");

    // Installed agents and agents with sessions lead; the others wait behind one chip.
    for label in ["Codex", "Claude Code", "scratch"] {
        assert_eq!(node(d, Role::Button, label).toggled(), Some(Toggled::False));
    }
    assert!(find(d, Role::Button, "Kiro").is_none());
    let more = t("sidebar.showMore").replace("{n}", "2");
    press(d, Role::Button, &more);
}

#[test]
fn keyboard_focus_stays_on_an_agent_chip_when_choosing_it_reorders_the_chips() {
    let mut d = driver(fixture(), 1152., 900.);
    let more = t("sidebar.showMore").replace("{n}", "2");
    press(&mut d, Role::Button, &more);
    // Kiro is fourth; choosing it moves it ahead of scratch, and clearing it moves it back.
    press(&mut d, Role::Button, "Kiro");
    let kiro = |d: &Driver<Page>| {
        let panel = dialog(d);
        let found = d.nodes().into_iter().find(|(_, node)| {
            node.role() == Role::Button
                && node.label() == Some("Kiro")
                && node.bounds().is_some_and(|bounds| within(bounds, panel))
        });
        found.unwrap().0
    };
    for chosen in [json!([]), json!(["kiro"])] {
        assert_eq!(d.ctx.accessibility().focus, kiro(&d));
        d.key(cpui::Key::Space);
        d.frame();
        assert_eq!(d.app.app.product.prefs["filters"]["agentIds"], chosen);
    }
    assert_eq!(d.ctx.accessibility().focus, kiro(&d));
    assert_eq!(
        node(&d, Role::Button, "scratch").toggled(),
        Some(Toggled::False)
    );
}

#[test]
fn the_filters_dialog_ends_at_its_footer() {
    for (width, height) in [(1152., 900.), (420., 720.)] {
        let d = driver(fixture(), width, height);
        save(&d, &format!("sidebar-filters-{width}"));
        let panel = dialog(&d);
        let last = node(&d, Role::Switch, t("sidebar.showInternal"));
        let last = last.bounds().unwrap();
        let clear = node(&d, Role::Button, t("sidebar.clearFilters"));
        let clear = clear.bounds().unwrap();
        let close = node(&d, Role::Button, t("common.close")).bounds().unwrap();
        assert!(
            panel.x0 >= 0. && panel.x1 <= f64::from(width),
            "{width}: {panel:?}"
        );
        assert!(
            panel.height() < f64::from(height) - 120.,
            "{width}: the dialog is as tall as its content {panel:?}"
        );
        assert!(
            clear.y0 > last.y1 && clear.y0 - last.y1 < 48.,
            "{width}: the footer follows the last row {last:?} {clear:?}"
        );
        assert!(
            panel.y1 - clear.y1 < 32.,
            "{width}: nothing below the footer {panel:?} {clear:?}"
        );
        assert!(
            (clear.y0 - close.y0).abs() < 0.5 && clear.x1 < close.x0,
            "{width}: {clear:?} {close:?}"
        );
        assert!(
            panel.x1 - close.x1 < 28.,
            "{width}: the footer ends at the panel's edge {panel:?} {close:?}"
        );
        for label in ["Codex", "Claude Code", t("source.unknown")] {
            let chip = node(&d, Role::Button, label).bounds().unwrap();
            assert!(
                (chip.height() - 28.).abs() < 0.5,
                "{width}: {label} {chip:?}"
            );
        }
    }
}
