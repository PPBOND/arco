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
        self.0.sidebar(ui, false);
    }
}

#[test]
fn sidebar_marks_pending_changes_until_success_or_failure() {
    let mut app = sidebar_fixture("en", false);
    let (backend, _requests) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    let thread = app.product.thread.as_ref().unwrap().id.clone();
    let mut d = Driver::with_size(Paging(app, false), 280., 720.);
    let busy = |d: &Driver<Paging>| {
        d.nodes().iter().any(|(_, node)| {
            node.role() == Role::ProgressIndicator && node.label() == Some(t("common.loading"))
        })
    };
    for _ in 0..4 {
        d.frame();
    }
    assert!(!busy(&d));
    d.app
        .0
        .action("threads.update", json!({"threadId":thread,"pinned":true}));
    let id = d.app.0.product.next;
    d.frame();
    assert!(busy(&d));
    crate::render_tests::save(&d.r, "sidebar-pending");
    d.app
        .0
        .reject_reply(id, "rejected".into(), "offline".into());
    d.frame();
    assert!(!busy(&d));
    d.app.0.action(
        "projects.update",
        json!({"path":"C:/fixture/workspace","hidden":true}),
    );
    let id = d.app.0.product.next;
    d.frame();
    assert!(busy(&d));
    d.app.0.receive_reply(id, json!({}));
    d.frame();
    assert!(!busy(&d));
}

#[test]
fn a_running_row_that_saves_a_change_still_shows_one_mark() {
    let mut app = sidebar_fixture("en", false);
    let (backend, _requests) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    let path = "C:/fixture/workspace";
    let mut thread = app.product.thread.clone().unwrap();
    thread.status = arco_proto::ThreadStatus::Running;
    thread.updated_at = crate::wall_time::now_ms();
    app.upsert(vec![thread.clone()]);
    let mut d = Driver::with_size(Paging(app, false), 280., 720.);
    let marks = |d: &Driver<Paging>| {
        let moving = d.nodes().into_iter();
        moving
            .filter(|(_, node)| node.role() == Role::ProgressIndicator)
            .map(|(_, node)| node.label().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    for _ in 0..4 {
        d.frame();
    }
    assert_eq!(marks(&d), [t("status.running")]);
    for (method, params) in [
        (
            "threads.update",
            json!({"threadId":thread.id,"pinned":true}),
        ),
        ("projects.update", json!({"path":path,"name":"other"})),
    ] {
        d.app.0.action(method, params);
        let id = d.app.0.product.next;
        d.frame();
        let shown = marks(&d);
        let saving = shown.iter().filter(|label| *label == t("common.loading"));
        assert_eq!(saving.count(), 1, "{method}: {shown:?}");
        if method == "threads.update" {
            assert_eq!(shown.len(), 1, "{shown:?}");
        }
        d.app
            .0
            .reject_reply(id, "rejected".into(), "offline".into());
        d.frame();
    }
    assert_eq!(marks(&d), [t("status.running")]);
}

#[test]
fn opening_a_child_reveals_the_correct_row_once_even_after_a_late_summary() {
    let mut app = sidebar_fixture("zh", false);
    let path = "C:/fixture/workspace";
    app.product.prefs["projectExpanded"][path] = json!(false);
    app.product.sidebar.expanded.insert(path.to_owned());
    let mut parent = app.catalog[app.product.catalogue.ids["codex:row160"]].clone();
    parent.child_count = 1;
    parent.title = "核对项目配置".into();
    let mut child = parent.clone();
    child.id = "codex:child".into();
    child.title = "核对副本池与 EC 对比恢复结果".into();
    child.parent = Some(arco_proto::ThreadParent::delegated(parent.id.clone()));
    child.child_count = 0;
    app.upsert(vec![parent.clone()]);
    let mut d = Driver::with_size(Paging(app, false), 300., 520.);
    for _ in 0..3 {
        d.frame();
    }
    d.app.0.open_child(child.id.clone(), None);
    d.frame();
    d.app.0.upsert(vec![child.clone()]);
    for _ in 0..7 {
        d.frame();
    }
    let node = d.node(Role::Link, &child.title);
    let bounds = node.bounds().unwrap();
    assert!(bounds.y0 >= 0. && bounds.y1 <= 520., "{bounds:?}");
    assert_eq!(d.app.0.sidebar_target(), child.id);
    assert!(d.app.0.product.sidebar.children_open.contains(&parent.id));
    assert!(d.app.0.product.sidebar.reveal.is_none());
    crate::render_tests::save(&d.r, "sidebar-child-location");
    d.app.0.close_child();
    assert_eq!(d.app.0.sidebar_target(), d.app.0.selected);
}

#[test]
fn a_moved_rows_disclosure_ignores_the_incoming_click() {
    let mut app = sidebar_fixture("en", false);
    let mut parent = app.catalog[1].clone();
    parent.child_count = 1;
    app.upsert(vec![parent.clone()]);
    let mut d = Driver::with_size(Paging(app, false), 280., 720.);
    for _ in 0..4 {
        d.frame();
    }
    let toggle = t("sidebar.children").replace("{n}", "1");
    let before = d.node(Role::Button, &toggle).bounds().unwrap().y0;
    d.app.0.product.prefs["unreadCompleted"] = json!({"codex:row2":true});
    d.app.0.product.sidebar.dirty = true;
    d.frame();
    d.frame();
    assert!(d.node(Role::Button, &toggle).bounds().unwrap().y0 > before);
    d.click(Role::Button, &toggle);
    assert!(!d.app.0.product.sidebar.children_open.contains(&parent.id));
    d.app.0.product.sidebar.places.settle();
    d.click(Role::Button, &toggle);
    assert!(d.app.0.product.sidebar.children_open.contains(&parent.id));
}

#[test]
fn sidebar_paging_groups_the_project_and_keeps_global_history_separate() {
    for (width, lang, dark) in [(256., "zh", false), (220., "zh", true), (256., "en", false)] {
        let app = sidebar_fixture(lang, dark);
        let path = "C:/fixture/workspace";
        let fonts = assets::fonts(&app.product.prefs);
        let mut d = Driver {
            r: Offscreen::with_fonts(width, 566., 1.25, &fonts).unwrap(),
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
        d.click(Role::Button, history);
        d.frame();
        assert!(d.app.0.catalog_pending);
        d.click(Role::Button, &show);
        d.frame();
        assert!(d.app.0.product.sidebar.expanded.contains(path));
        assert!(d.app.0.product.catalogue.pages.is_empty());
    }
}

#[test]
fn index_completion_leaves_global_history_at_the_current_page() {
    use crate::backend::Update;
    let mut app = sidebar_fixture("zh", false);
    app.product.ready = true;
    app.product.catalogue.loaded = false;
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    let indexed = || crate::ServerEvent::IndexProgress {
        agent_id: "codex".into(),
        scanned: 1,
        total: 1,
        done: true,
    };
    app.server_event(indexed());
    assert!(matches!(commands.try_recv(), Ok(Command::Catalog(_))));
    app.server_event(indexed());
    app.update_model(Update::More(
        app.catalog.clone(),
        Some("earlier".into()),
        true,
    ));
    let mut d = Driver {
        r: Offscreen::with_fonts(320., 600., 1.25, &assets::fonts(&app.product.prefs)).unwrap(),
        ctx: Context::new(Theme::light()),
        app: Paging(app, false),
    };
    for _ in 0..4 {
        d.frame();
    }
    d.app.0.server_event(indexed());
    d.frame();
    crate::render_tests::save(&d.r, "sidebar-index-complete");
    assert!(commands.try_recv().is_err());
    d.app.0.refresh();
    d.frame();
    assert!(matches!(commands.try_recv(), Ok(Command::Catalog(_))));
    assert!(d.node(Role::Button, t("sidebar.loadOlder")).is_disabled());
    crate::render_tests::save(&d.r, "sidebar-background-refresh");
    let recent = d.app.0.catalog.clone();
    d.app
        .0
        .update_model(Update::More(recent, Some("earlier".into()), true));
    d.frame();
    d.click(Role::Button, t("sidebar.loadOlder"));
    d.frame();
    assert!(
        matches!(commands.try_recv(), Ok(Command::More(query)) if query["cursor"] == "earlier")
    );
    assert!(d.node(Role::Button, t("common.loading")).is_disabled());
    crate::render_tests::save(&d.r, "sidebar-history-loading");
    d.app.0.server_event(indexed());
    d.app.0.update_model(Update::More(vec![], None, false));
    d.app.0.server_event(indexed());
    d.frame();
    crate::render_tests::save(&d.r, "sidebar-history-end");
    assert!(commands.try_recv().is_err());
    assert!(!d.nodes().iter().any(|(_, n)| {
        n.label() == Some(t("sidebar.loadOlder")) || n.label() == Some(t("common.loading"))
    }));
}

#[test]
fn loading_two_older_threads_reveals_all_rows_and_retries_without_duplicate_reads() {
    for remote in [false, true] {
        let mut app = sidebar_fixture("zh", false);
        let path = "C:/fixture/workspace";
        app.catalog.truncate(29);
        app.product.catalogue.ids.retain(|_, at| *at < 29);
        app.product.catalogue.projects[0].root_thread_count = 31;
        app.product.catalogue.projects[0].thread_count = 31;
        app.product.catalogue.cursor = None;
        if let Some(info) = app.product.host.app_info.as_mut() {
            info.remote_client = remote;
        }
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        let fonts = assets::fonts(&app.product.prefs);
        let mut d = Driver {
            r: Offscreen::with_fonts(336., 1390., 1., &fonts).unwrap(),
            ctx: Context::new(Theme {
                motion: 0.,
                ..assets::theme(&app.product.prefs, false)
            }),
            app: Paging(app, false),
        };
        let settle = |d: &mut Driver<Paging>| {
            for _ in 0..4 {
                d.frame();
            }
        };
        settle(&mut d);
        let count = |d: &Driver<Paging>| {
            d.nodes()
                .iter()
                .filter(|(_, n)| n.role() == Role::Link)
                .count()
        };
        assert_eq!(count(&d), 5);
        let load = t("sidebar.loadMore").replace("{n}", "2");
        d.node(Role::Button, &t("sidebar.showMore").replace("{n}", "24"));
        crate::render_tests::save(&d.r, "sidebar-29");
        d.click(Role::Button, &load);
        settle(&mut d);
        assert_eq!(count(&d), 29);
        let request = |commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>| {
            let Command::Rpc(id, "threads.list", query) = commands.try_recv().unwrap() else {
                panic!("missing project request")
            };
            assert_eq!(query["projectPath"], path);
            assert!(commands.try_recv().is_err());
            id
        };
        let mut id = request(&mut commands);
        let pending = d.node(Role::Button, t("common.loading"));
        assert!(pending.is_disabled());
        d.click_node(&pending);
        assert!(commands.try_recv().is_err());
        if remote {
            d.app.0.reject_reply(id, "busy".into(), "busy".into());
            settle(&mut d);
            d.click(Role::Button, t("common.retry"));
            id = request(&mut commands);
            d.click(Role::Button, t("sidebar.showLess"));
            settle(&mut d);
            assert_eq!(count(&d), 5);
        }
        let older: Vec<_> = (1..=2)
            .map(|i| {
                let mut thread = d.app.0.catalog[0].clone();
                thread.id = format!("codex:older-{i}");
                thread.native_id = format!("older-{i}");
                thread.title = format!("Earlier session {i}");
                thread.updated_at = i;
                thread
            })
            .collect();
        d.app
            .0
            .receive_reply(id, json!({"threads":older,"nextCursor":null}));
        settle(&mut d);
        if remote {
            assert_eq!(count(&d), 5, "a late reply must respect a manual collapse");
            d.click(Role::Button, &t("sidebar.showMore").replace("{n}", "26"));
            settle(&mut d);
        }
        assert_eq!(count(&d), 31);
        assert!(!d.nodes().iter().any(|(_, n)| n.label() == Some(&load)));
        crate::render_tests::save(&d.r, "sidebar-31");
        d.click(Role::Link, "Earlier session 1");
        assert_eq!(d.app.0.selected, "codex:older-1");
        settle(&mut d);
        d.click(Role::Button, t("sidebar.showLess"));
        settle(&mut d);
        assert_eq!(count(&d), 5);
        d.node(Role::Link, "Earlier session 1");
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

#[test]
fn project_running_ring_survives_expansion_and_other_alerts_until_the_last_job_finishes() {
    use arco_proto::ThreadStatus;
    for dark in [false, true] {
        let mut app = sidebar_fixture("zh", dark);
        // The open conversation asks in its project. Any other would stand above the projects.
        let mut open = app.catalog[0].clone();
        assert_eq!(open.id, app.selected);
        let mut first = app.catalog[1].clone();
        let mut second = app.catalog[2].clone();
        first.status = ThreadStatus::Running;
        second.status = ThreadStatus::Running;
        open.status = ThreadStatus::AwaitingInput;
        app.upsert(vec![first.clone(), second.clone(), open]);
        let mut d = Driver {
            r: Offscreen::with_fonts(268., 540., 1.25, &assets::fonts(&app.product.prefs)).unwrap(),
            ctx: Context::new(assets::theme(&app.product.prefs, dark)),
            app: Paging(app, dark),
        };
        let desc = |d: &Driver<Paging>| {
            d.node(Role::Button, "workspace")
                .description()
                .unwrap_or_default()
                .to_owned()
        };
        for _ in 0..5 {
            d.frame();
        }
        assert!(desc(&d).contains(t("status.running")), "{}", desc(&d));
        assert!(desc(&d).contains(t("status.awaiting_input")));
        let name = if dark { "dark" } else { "light" };
        crate::render_tests::save(&d.r, &format!("project-running-{name}"));
        d.click(Role::Button, "workspace");
        d.ctx.input.pointer = None;
        for _ in 0..4 {
            d.frame();
        }
        assert_eq!(
            d.app.0.product.prefs["projectExpanded"]["C:/fixture/workspace"],
            false
        );
        assert!(desc(&d).contains(t("status.running")));
        crate::render_tests::save(&d.r, &format!("project-running-{name}-closed"));
        first.status = ThreadStatus::Idle;
        d.app.0.upsert(vec![first]);
        d.frame();
        assert!(desc(&d).contains(t("status.running")));
        second.status = ThreadStatus::Idle;
        d.app.0.upsert(vec![second]);
        d.frame();
        assert!(!desc(&d).contains(t("status.running")));
        assert!(desc(&d).contains(t("status.awaiting_input")));
    }
}
