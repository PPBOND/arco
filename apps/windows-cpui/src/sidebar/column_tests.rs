//! Every kind of row at once, to see that they keep to the same lines. With `ARCO_SNAPSHOT_DIR`
//! the sidebar is also saved as a picture.
use crate::{Conversation, render_tests, test_driver::Driver};
use cpui::accesskit::Role;
use cpui::{App, Ui};
use serde_json::{Value, json};

struct Shown(Conversation);
impl App for Shown {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        // As in the window, which also reads the list of devices here.
        #[cfg(windows)]
        if self.0.show_computer(ui) {
            return;
        }
        self.0.render(ui);
    }
}

fn thread(id: &str, title: &str, cwd: &str, rest: Value) -> arco_proto::ThreadSummary {
    let mut thread = json!({"id": id, "agentId": "codex", "nativeId": id, "title": title,
        "updatedAt": crate::wall_time::now_ms(), "source": "cli", "status": "idle", "live": false,
        "resumable": true, "childCount": 0, "archived": false, "cwd": cwd});
    for (key, value) in rest.as_object().into_iter().flatten() {
        thread[key] = value.clone();
    }
    serde_json::from_value(thread).unwrap()
}

fn sidebar(dark: bool, width: f32) -> Driver<Shown> {
    let mut app = render_tests::unscaled(render_tests::conversation_fixture());
    app.product.connected = true;
    // The list of devices needs a folder of Arco's own, which does not have to exist.
    app.product.host.app_info = Some(
        serde_json::from_value(json!({"version": "1.0.0", "protocolVersion": 1,
            "platform": "windows", "hostname": "PC", "homeDir": "C:/Users/fixture",
            "dataDir": "C:/Users/fixture/.arco", "remoteClient": false, "relayActionsV1": false}))
        .unwrap(),
    );
    app.product.prefs["language"] = json!("zh");
    app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
    app.product.prefs["projectExpanded"] = json!({"D:/arco": true, "D:/relay": false});
    let now = crate::wall_time::now_ms();
    let project = |path: &str, name: &str, count: u32, pinned: bool, at: i64| {
        json!({"path": path, "name": name, "exists": true, "pinned": pinned, "hidden": false,
            "added": true, "threadCount": count, "lastActivityAt": at})
    };
    app.product.catalogue.projects = serde_json::from_value(json!([
        project("D:/arco", "arco", 38, true, now),
        project("D:/relay", "arco-relay", 1, false, now),
        project(
            "D:/app",
            "一个名字特别长特别长特别长的项目",
            128,
            false,
            now
        ),
        project("D:/old", "older", 8, false, 1),
    ]))
    .unwrap();
    app.product.catalogue.loaded = true;
    app.upsert(vec![
        thread(
            "codex:1",
            "整理图标",
            "D:/arco",
            json!({"status": "running", "live": true}),
        ),
        thread(
            "claude:2",
            "修正 Demo DatePicker 日期显示错位一天",
            "D:/arco",
            json!({"agentId": "claude", "childCount": 2}),
        ),
        thread(
            "pi:3",
            "Pi 会话等待确认",
            "D:/arco",
            json!({"agentId": "pi", "status": "awaiting_input", "live": true}),
        ),
        thread(
            "codex:4",
            "最近打开首页的图片列表有点慢，放在 image-cdn",
            "D:/relay",
            json!({"status": "running", "live": true}),
        ),
        thread("codex:5", "固定的会话", "D:/app", json!({"pinned": true})),
        thread("codex:6", "归档的会话", "D:/app", json!({"archived": true})),
    ]);
    let many = (0..12).map(|n| {
        let at = json!({"updatedAt": now - 60_000 * (n + 1)});
        thread(&format!("codex:m{n}"), &format!("会话 {n}"), "D:/arco", at)
    });
    app.upsert(many.collect());
    let child = |id: &str, title: &str, agent: &str, status: &str| {
        let parent = json!({"threadId": "claude:2", "confidence": "exact", "delegated": true});
        let rest = json!({"agentId": agent, "status": status, "parent": parent});
        thread(id, title, "D:/arco", rest)
    };
    app.upsert(vec![
        child("codex:c1", "审核性能、记忆和可用性", "codex", "idle"),
        child("pi:c2", "补全测试", "pi", "running"),
    ]);
    app.product.sidebar.children_open.insert("claude:2".into());
    app.product.sidebar.dirty = true;
    let mut driver = Driver::with_size(Shown(app), width, 960.);
    #[cfg(windows)]
    driver.app.0.relay.sample_directory(arco_mobile::View {
        hosts: vec![arco_mobile::Entry::new("aa", "工作室", "")],
        ..Default::default()
    });
    for _ in 0..4 {
        driver.frame();
    }
    driver
}

/// Where the shown text or the button with this label is, from its left to its right.
fn place(driver: &Driver<Shown>, role: Option<Role>, label: &str) -> (f64, f64) {
    let nodes = driver.nodes();
    let found = nodes.iter().filter(|(_, node)| {
        role.is_none_or(|role| node.role() == role)
            && (node.label() == Some(label) || node.value() == Some(label))
    });
    let bounds = found.filter_map(|(_, node)| node.bounds()).next();
    let bounds = bounds.unwrap_or_else(|| panic!("no {label}"));
    (bounds.x0, bounds.x1)
}

#[test]
fn project_rows_leave_the_end_for_activity_without_counts() {
    let driver = sidebar(false, 1100.);
    render_tests::save(&driver.r, "sidebar-columns");
    let button = |label: &str| place(&driver, Some(Role::Button), label);
    let edge = button("新建会话").1;
    let mut last = vec!["新建工作流", "添加项目", "收起侧栏"];
    if cfg!(windows) {
        last.push("添加设备");
    }
    for label in last {
        assert!(
            (button(label).1 - edge).abs() < 0.6,
            "{label} ends elsewhere"
        );
    }
    for (name, count) in [("arco", "15"), ("arco-relay", "1")] {
        let row = driver.node(Role::Button, name).bounds().unwrap();
        assert!(
            !driver.nodes().iter().any(|(_, node)| {
                node.label().or(node.value()) == Some(count)
                    && node
                        .bounds()
                        .is_some_and(|r| r.x1 <= edge && r.y0 >= row.y0 && r.y1 <= row.y1)
            }),
            "{name} still shows {count}"
        );
    }
    let heading = place(&driver, None, "项目").0;
    assert_eq!(heading, 16.);
    // Each level has its icons below the names of the one above. They are 8 px into their rows.
    let link = |label: &str| place(&driver, Some(Role::Link), label).0;
    let name = button("arco").0 + 32.;
    assert_eq!(link("会话 0") + 8., name);
    assert_eq!(link("补全测试") + 8., name + 22.);
    // The arrow of a parent stands close to its icon.
    assert_eq!(button("2 个关联").1 + 1., name);
    for dark in [true, false] {
        let narrow = sidebar(dark, 700.);
        render_tests::save(
            &narrow.r,
            if dark {
                "sidebar-columns-dark"
            } else {
                "sidebar-columns-narrow"
            },
        );
    }
}

/// The fill of a row starts at the edge, and all of it opens the conversation but the arrow.
#[test]
fn the_room_before_an_icon_opens_its_row_and_the_arrow_there_folds() {
    let mut driver = sidebar(false, 1100.);
    let parent = "修正 Demo DatePicker 日期显示错位一天";
    let selected = driver.app.0.selected.clone();
    driver.app.0.product.sidebar.places.settle();
    driver.click(Role::Button, "2 个关联");
    let app = &driver.app.0;
    assert!(!app.product.sidebar.children_open.contains("claude:2"));
    assert_eq!(app.selected, selected);
    for _ in 0..2 {
        driver.frame();
    }
    let row = driver.node(Role::Link, parent).bounds().unwrap();
    driver.app.0.product.sidebar.places.settle();
    driver.click_at((14., ((row.y0 + row.y1) / 2.) as f32));
    assert_eq!(driver.app.0.selected, "claude:2");
}

#[test]
fn keyboard_reopens_the_selected_thread_over_usage() {
    let mut d = sidebar(false, 1100.);
    d.app.0.product.sidebar.places.settle();
    d.click(Role::Link, "修正 Demo DatePicker 日期显示错位一天");
    assert_eq!(d.app.0.selected, "claude:2");
    for key in [cpui::Key::Enter, cpui::Key::Space] {
        d.app.0.product.usage_board.open = true;
        d.key(key);
        assert!(!d.app.0.product.usage_board.open);
        assert_eq!(d.app.0.selected, "claude:2");
    }
}

#[test]
fn a_quota_card_renames_the_agent_and_shows_the_confirmed_name() {
    use crate::backend::{Backend, Command};

    let id = "codex-0123456789abcdef";
    let original = "Codex · account@example.test";
    let mut app = render_tests::unscaled(render_tests::conversation_fixture());
    app.product.agents = serde_json::from_value(json!([{
        "id":id, "name":original, "kind":"codex", "installed":true,
        "auth":{"state":"ok", "methods":[], "email":"account@example.test"},
        "capabilities":{"imageInput":true, "midTurnInput":true, "resume":true, "listSessions":true},
        "rateLimits":[{"label":"7d", "usedPercent":50}]
    }]))
    .unwrap();
    app.product.settings["agents"][id] = json!({"enabled": true});
    app.product.connected = true;
    let (backend, mut sent) = Backend::recording();
    app.backend = Some(backend);
    let mut d = Driver::with_size(Shown(app), 1100., 720.);
    d.click(Role::Button, "套餐限额");
    d.frame();
    let title = d.node(Role::Button, original);
    d.ctx.input.pointer = Some(crate::test_driver::center(&title));
    d.ctx.input.secondary = true;
    d.frame();
    d.ctx.input.secondary = false;
    d.frame();
    d.click(Role::MenuItem, "重命名");
    d.frame();

    assert_eq!(d.node(Role::TextInput, "重命名").value(), Some(original));
    d.click(Role::TextInput, "重命名");
    d.key(cpui::Key::SelectAll);
    d.type_text("个人号");
    d.click(Role::Button, "保存");
    let request = std::iter::from_fn(|| sent.try_recv().ok()).find_map(|command| match command {
        Command::Rpc(_, "settings.update", params) => Some(params),
        _ => None,
    });
    assert_eq!(
        request,
        Some(json!({"patch":{"agents":{(id):{"name":"个人号"}}}}))
    );

    let mut agents = d.app.0.product.agents.clone();
    agents[0].name = "个人号".into();
    d.app
        .0
        .server_event(arco_proto::rpc::ServerEvent::AgentsUpdated { agents });
    d.frame();
    d.click(Role::Button, "套餐限额");
    d.frame();
    d.node(Role::Button, "个人号");
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, node)| node.label() == Some(original))
    );
}
