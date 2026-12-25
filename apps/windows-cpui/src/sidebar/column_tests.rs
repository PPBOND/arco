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
            json!({}),
        ),
        thread("codex:5", "固定的会话", "D:/app", json!({"pinned": true})),
        thread("codex:6", "归档的会话", "D:/app", json!({"archived": true})),
    ]);
    let many = (0..12).map(|n| {
        let at = json!({"updatedAt": now - 60_000 * (n + 1)});
        thread(&format!("codex:m{n}"), &format!("会话 {n}"), "D:/arco", at)
    });
    app.upsert(many.collect());
    app.product.sidebar.dirty = true;
    let mut driver = Driver::with_size(Shown(app), width, 860.);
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
fn icons_counts_and_headings_keep_to_shared_lines() {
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
    // A count ends where the icon of a button ends.
    for count in ["15", "1"] {
        let end = place(&driver, None, count).1;
        assert!(
            (edge - end - 6.).abs() < 1.1,
            "{count} ends {} before",
            edge - end
        );
    }
    let heading = place(&driver, None, "项目").0;
    assert_eq!(heading, 16.);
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
