use super::*;
#[test]
fn paths_are_literal_and_scoped() {
    for bad in [
        "../a",
        "/../outside",
        "/a/b/..",
        "/a\\b",
        "/a:b",
        "//a",
        "/a\nb",
    ] {
        assert!(!absolute(bad));
    }
    assert!(absolute("/tmp/中文 文件"));
    assert!(alias("remote-vm"));
    assert!(!alias("-oProxyCommand"));
}

#[test]
fn picker_is_lazy_and_cancel_keeps_the_thread() {
    use cpui::{App, accesskit::Role};
    struct Shell(Conversation);
    impl App for Shell {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui)
        }
    }
    let mut app = crate::render_tests::conversation_fixture();
    app.product.connected = true;
    app.snapshot_ready = true;
    app.product.prefs["sidebarCollapsed"] = serde_json::json!(false);
    let selected = app.selected.clone();
    let mut d = crate::test_driver::Driver::with_size(Shell(app), 1152., 720.);
    for _ in 0..3 {
        d.frame();
    }
    assert!(d.app.0.remote_projects.is_none());
    d.click(Role::Button, crate::assets::t("sidebar.addProject"));
    d.frame();
    d.node(Role::Button, "远程目录");
    crate::render_tests::save(&d.r, "project-location");
    let state = d.app.0.remote_projects.as_mut().unwrap();
    let picker = state.picker.as_mut().unwrap();
    picker.page = Page::Hosts(vec!["remote-vm".into(), "vm2".into()]);
    picker.finder.reset(picker.page.names());
    d.frame();
    d.frame();
    crate::render_tests::save(&d.r, "project-hosts");
    let picker = d.app.0.remote_projects.as_mut().unwrap().picker.as_mut();
    let picker = picker.unwrap();
    picker.page = Page::Directory {
        host: "remote-vm".into(),
        path: "/srv/apps".into(),
        names: ["arco", "backend", "网站"].map(String::from).into(),
        browser: None,
    };
    picker.finder.reset(picker.page.names());
    picker.error = Some("read");
    d.frame();
    d.frame();
    d.node(Role::Button, "打开此目录");
    crate::render_tests::save(&d.r, "project-directory");
    // Back leads to the servers, and from there to the choice between this PC and SSH.
    d.app.0.core_runtime = None;
    let picker = d.app.0.remote_projects.as_mut().unwrap().picker.as_mut();
    let picker = picker.unwrap();
    picker.page = Page::Hosts(vec!["remote-vm".into()]);
    picker.finder.reset(picker.page.names());
    d.frame();
    d.frame();
    d.click(Role::Button, "返回");
    d.frame();
    d.node(Role::Button, "远程目录");
    d.click(Role::Button, "取消");
    d.frame();
    assert_eq!(d.app.0.selected, selected);
    assert!(d.app.0.remote_projects.as_ref().unwrap().picker.is_none());
}

#[test]
fn a_paired_computer_offers_its_own_folders() {
    use crate::backend::{Backend, Command};
    use cpui::accesskit::Role;
    use serde_json::{Value, json};
    let home = tempfile::tempdir().unwrap();
    let mut app = crate::render_tests::conversation_fixture();
    let (backend, mut commands) = Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    app.product.ready = true;
    app.snapshot_ready = true;
    app.product.prefs["sidebarCollapsed"] = json!(false);
    let selected = app.selected.clone();
    let card = "4b7d2e6a-61a4-4c8e-9f1d-2a5c7e0b3d91";
    let view = Conversation::sample_computer(card, "工作室", home.path(), app);
    let mut d = crate::test_driver::Driver::with_size(Shell(*view), 1152., 720.);
    let mut sent = |method: &str| -> (u64, Value) {
        let mut last = None;
        while let Ok(command) = commands.try_recv() {
            if let Command::Rpc(id, name, params) = command
                && name == method
            {
                last = Some((id, params));
            }
        }
        last.unwrap_or_else(|| panic!("{method} was not sent"))
    };
    let frames = |d: &mut crate::test_driver::Driver<Shell>| {
        for _ in 0..3 {
            d.frame();
        }
    };
    let shows = |d: &crate::test_driver::Driver<Shell>, text: &str| {
        d.nodes().iter().any(|(_, node)| {
            [node.label(), node.value()]
                .iter()
                .flatten()
                .any(|shown| shown.contains(text))
        })
    };
    frames(&mut d);
    d.click(Role::Button, crate::assets::t("sidebar.addProject"));
    // The choice between this PC and SSH belongs to the local view.
    frames(&mut d);
    assert!(!shows(&d, "本地目录"));
    let (id, params) = sent("fs.list");
    assert_eq!(params, json!({"folders": true}));
    d.app.0.reject_reply(id, "io".into(), "Unavailable".into());
    frames(&mut d);
    d.click(Role::Button, "重试");
    let (id, params) = sent("fs.list");
    assert_eq!(params, json!({"folders": true}));
    let folder = |path: &str, name: &str| json!({"name": name, "path": path, "isDir": true});
    d.app.0.receive_reply(
        id,
        json!({"path": "C:\\Users\\me", "parent": "C:\\Users", "entries": [
            folder("C:\\Users\\me\\code", "code"),
            folder("C:\\Users\\me\\Documents", "Documents"),
            {"name": "notes.txt", "path": "C:\\Users\\me\\notes.txt", "isDir": false},
        ]}),
    );
    frames(&mut d);
    assert!(shows(&d, "Documents") && !shows(&d, "notes.txt"));
    crate::render_tests::save(&d.r, "project-computer");

    // A click on a folder opens it, and each folder on the way there stays one click away.
    d.click(Role::Button, "code");
    let (id, params) = sent("fs.list");
    assert_eq!(params["path"], "C:\\Users\\me\\code");
    d.app.0.receive_reply(
        id,
        json!({"path": "C:\\Users\\me\\code", "parent": "C:\\Users\\me", "entries": []}),
    );
    frames(&mut d);
    crate::render_tests::save(&d.r, "project-computer-empty");
    d.click(Role::Button, "Users");
    assert_eq!(sent("fs.list").1["path"], "C:\\Users");
    d.app
        .0
        .computer_folders_failed("Expected an existing absolute directory: x".into());
    frames(&mut d);
    crate::render_tests::save(&d.r, "project-computer-problem");
    assert!(shows(&d, "找不到这个文件夹"));

    d.click(Role::Button, "添加 code");
    let (id, params) = sent("projects.add");
    assert_eq!(params, json!({"path": "C:\\Users\\me\\code"}));
    // A malformed response must release the button for a retry.
    d.app.0.receive_reply(id, Value::Null);
    frames(&mut d);
    d.click(Role::Button, "添加 code");
    let (id, _) = sent("projects.add");
    let refusal = "Choose a folder further inside. A whole drive".to_owned();
    d.app.0.reject_reply(id, "bad_request".into(), refusal);
    frames(&mut d);
    assert!(shows(&d, "请选择里面的文件夹"));

    d.click(Role::Button, "新建文件夹");
    frames(&mut d);
    d.type_text("site");
    frames(&mut d);
    crate::render_tests::save(&d.r, "project-computer-new");
    d.click(Role::Button, "创建并添加");
    let (id, params) = sent("projects.add");
    assert_eq!(
        params,
        json!({"path": "C:\\Users\\me\\code", "create": "site"})
    );
    let path = "C:\\Users\\me\\code\\site";
    d.app.0.receive_reply(
        id,
        json!({"path": path, "name": "site", "exists": true, "pinned": false, "hidden": false,
            "added": true, "threadCount": 0, "lastActivityAt": null}),
    );
    frames(&mut d);
    assert!(!shows(&d, "创建并添加"));
    assert!(shows(&d, "已添加到「工作室」：site"));
    crate::render_tests::save(&d.r, "project-computer-added");
    assert_eq!(d.app.0.product.cwd, path);
    assert_eq!(d.app.0.selected, selected);

    // A cancelled add may finish on the host while a different picker is loading.
    d.click(Role::Button, crate::assets::t("sidebar.addProject"));
    let (id, _) = sent("fs.list");
    d.app
        .0
        .receive_reply(id, json!({"path": "D:\\old", "entries": []}));
    frames(&mut d);
    d.click(Role::Button, "添加 old");
    let (old, _) = sent("projects.add");
    d.click(Role::Button, "取消");
    frames(&mut d);
    d.click(Role::Button, crate::assets::t("sidebar.addProject"));
    let (id, _) = sent("fs.list");
    d.app.0.receive_reply(
        old,
        json!({"path": "D:\\old", "name": "old", "exists": true, "pinned": false,
            "hidden": false, "added": true, "threadCount": 0, "lastActivityAt": null}),
    );
    frames(&mut d);
    assert_eq!(d.app.0.product.cwd, path);
    assert!(d.app.0.choosing_on_host());
    let long = "D:\\work\\customers\\2026\\a very long customer folder name\\backend\\services";
    let entries: Vec<_> = [
        "api",
        "背景任务",
        "gateway",
        "web",
        "一个名字特别长特别长特别长特别长特别长的文件夹用来检查省略号",
    ]
    .iter()
    .chain(
        [
            "migrations",
            "scripts",
            "shared",
            "tests",
            "tools",
            "vendor",
        ]
        .iter(),
    )
    .map(|name| folder(&format!("{long}\\{name}"), name))
    .collect();
    d.app.0.receive_reply(
        id,
        json!({"path": long, "parent": "D:\\", "entries": entries}),
    );
    d.app.0.product.prefs["theme"] = json!("dark");
    frames(&mut d);
    crate::render_tests::save(&d.r, "project-computer-dark");
    d.app.0.product.prefs["theme"] = json!("light");
    d.click(Role::Button, "gateway");
    let (id, _) = sent("fs.list");
    // A computer with an older Arco refuses, and the dialog says what to do about it.
    let refusal = "Path is outside known project roots".to_owned();
    d.app.0.reject_reply(id, "unauthorized".into(), refusal);
    frames(&mut d);
    assert!(shows(&d, "需要更新「工作室」上的 Arco"));
    crate::render_tests::save(&d.r, "project-computer-outdated");
    d.click(Role::Button, "知道了");
    frames(&mut d);
    assert!(!shows(&d, "需要更新"));
}

/// Opens the folders of the paired computer in its first frame.
struct Opened(Conversation, Option<Purpose>);
impl cpui::App for Opened {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if let Some(purpose) = self.1.take() {
            self.0.choose_on_host(ui, purpose);
        }
        self.0.render(ui)
    }
}

#[test]
fn the_folder_browser_fits_a_narrow_window() {
    use cpui::accesskit::Role;
    use serde_json::json;
    let home = tempfile::tempdir().unwrap();
    let mut app = crate::render_tests::conversation_fixture();
    let (backend, _commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    app.product.ready = true;
    let card = "4b7d2e6a-61a4-4c8e-9f1d-2a5c7e0b3d91";
    let name = "办公室里那台名字很长的工作站";
    let view = Conversation::sample_computer(card, name, home.path(), app);
    let mut d =
        crate::test_driver::Driver::with_size(Opened(*view, Some(Purpose::Project)), 420., 560.);
    let path = "D:\\客户项目\\二零二六年第四季度的一个很长的文件夹名称";
    let long = "一个名字特别长特别长特别长特别长特别长的文件夹用来检查省略号";
    d.app
        .0
        .computer_folders(json!({"path": path, "parent": "D:\\", "entries": [
            {"name": "backend", "path": format!("{path}\\backend"), "isDir": true},
            {"name": long, "path": format!("{path}\\{long}"), "isDir": true},
        ]}));
    for _ in 0..4 {
        d.frame();
    }
    crate::render_tests::save(&d.r, "project-computer-narrow");
    for label in ["关闭", "新建文件夹", "取消", "backend", long] {
        let bounds = d.node(Role::Button, label).bounds().unwrap();
        assert!(
            bounds.x0 >= 0. && bounds.x1 <= 420. && bounds.y1 <= 560.,
            "{label}: {bounds:?}"
        );
    }
}

#[test]
fn a_missing_directory_row_is_not_a_program_choice() {
    use crate::backend::Command;
    use cpui::accesskit::Role;
    use serde_json::json;
    let mut app = crate::render_tests::conversation_fixture();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    app.product.ready = true;
    let program = Purpose::Program("codex".into());
    let mut d = crate::test_driver::Driver::with_size(Opened(app, Some(program)), 800., 600.);
    d.app.0.computer_folders(json!({"path": "/srv", "entries": [
        {"name": "gone", "path": "/srv/gone", "isDir": true},
    ]}));
    d.frame();
    d.frame();
    d.click(Role::Button, "gone");
    let id = std::iter::from_fn(|| commands.try_recv().ok())
        .find_map(|command| match command {
            Command::Rpc(id, "fs.list", params) if params["path"] == "/srv/gone" => Some(id),
            _ => None,
        })
        .expect("the directory was requested");
    d.app.0.reject_reply(
        id,
        "bad_request".into(),
        "Expected an existing absolute directory: /srv/gone".into(),
    );
    d.frame();
    assert!(d.app.0.choosing_on_host());
    while let Ok(command) = commands.try_recv() {
        assert!(!matches!(command, Command::Rpc(_, "settings.update", _)));
    }
}

#[test]
#[ignore = "requires an explicitly provisioned disposable SSH directory"]
fn live_picker_opens_a_project_and_selects_its_cwd() {
    use cpui::accesskit::Role;
    let path = std::env::var("ARCO_TEST_REMOTE").unwrap();
    let host = std::env::var("ARCO_TEST_HOST").unwrap();
    assert!(path.starts_with("/tmp/arco-smoke.") && path.matches('/').count() == 2);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()
        .unwrap();
    let mut app = crate::render_tests::conversation_fixture();
    let (backend, _commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.core_runtime = Some(runtime.handle().clone());
    app.product.connected = true;
    app.snapshot_ready = true;
    app.product.prefs["sidebarCollapsed"] = serde_json::json!(false);
    let mut d = crate::test_driver::Driver::with_size(Shell(app), 1152., 720.);
    d.click(Role::Button, crate::assets::t("sidebar.addProject"));
    d.click(Role::Button, "远程目录");
    settle(&mut d);
    let picker = d
        .app
        .0
        .remote_projects
        .as_mut()
        .unwrap()
        .picker
        .as_mut()
        .unwrap();
    assert!(matches!(&picker.page,Page::Hosts(h) if h.contains(&host)));
    picker.page = Page::Hosts(vec![host.clone()]);
    picker.finder.reset(picker.page.names());
    d.frame();
    d.frame();
    d.click(Role::Button, &host);
    settle(&mut d);
    d.app
        .0
        .remote_projects
        .as_mut()
        .unwrap()
        .picker
        .as_mut()
        .unwrap()
        .finder
        .text = path;
    d.frame();
    d.key(cpui::Key::Enter);
    settle(&mut d);
    crate::render_tests::save(&d.r, "remote-folders");
    d.node(Role::Button, "打开此目录");
    d.click(Role::Button, "取消");
    assert!(d.app.0.remote_projects.as_ref().unwrap().picker.is_none());
}

struct Shell(Conversation);
impl cpui::App for Shell {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.render(ui)
    }
}
fn settle(d: &mut crate::test_driver::Driver<Shell>) {
    for _ in 0..200 {
        d.frame();
        let p = d.app.0.remote_projects.as_ref().unwrap().picker.as_ref();
        if p.is_none_or(|picker| picker.request.is_none()) {
            assert!(p.is_none_or(|picker| picker.error.is_none()));
            d.frame();
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("request did not settle")
}

struct Dialog {
    picker: Picker,
    zh: bool,
    dark: bool,
    zoom: f32,
    shown: bool,
    choice: Option<Action>,
}
impl cpui::App for Dialog {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let prefs = &serde_json::Value::Null;
        ui.set_themes(
            crate::assets::theme(prefs, false),
            crate::assets::theme(prefs, true),
        );
        ui.set_appearance(if self.dark {
            cpui::Appearance::Dark
        } else {
            cpui::Appearance::Light
        });
        assert_eq!(ui.theme().is_dark(), self.dark);
        if (ui.zoom() - self.zoom).abs() > 0.001 {
            ui.set_zoom(self.zoom);
        }
        if !self.shown {
            ui.open_dialog(ID);
            self.shown = true;
        }
        if let Some(choice) = self.picker.view(ui, self.zh) {
            self.choice = Some(choice);
        }
    }
}

#[test]
fn location_choices_keep_full_row_targets_and_dismiss_cleanly() {
    use cpui::{Key, accesskit::Role};
    for (w, dark, zh, zoom, name) in [
        (740., true, true, 1., "chooser-dark"),
        (440., false, false, 1.25, "chooser-narrow"),
        (820., false, true, 1.5, "chooser-large"),
    ] {
        let picker = Picker {
            local: "test",
            generation: 0,
            page: Page::Location,
            request: None,
            error: None,
            finder: browser::Finder::default(),
        };
        let mut d = crate::test_driver::Driver::with_size(
            Dialog {
                picker,
                zh,
                dark,
                zoom,
                shown: false,
                choice: None,
            },
            w,
            620.,
        );
        for _ in 0..4 {
            d.frame();
        }
        let local = if zh { "本地目录" } else { "Local folder" };
        let remote = if zh { "远程目录" } else { "Remote folder" };
        let a = d.node(Role::Button, local).bounds().unwrap();
        let b = d.node(Role::Button, remote).bounds().unwrap();
        assert!(
            a.height() >= 52. && b.height() >= 52. && a.y1 < b.y0 && a.x0 == b.x0 && a.x1 == b.x1,
            "{a:?} {b:?}"
        );
        crate::render_tests::save(&d.r, name);
        d.click(Role::Button, local);
        assert!(matches!(d.app.choice.take(), Some(Action::Local)));
        d.click(Role::Button, remote);
        assert!(matches!(d.app.choice.take(), Some(Action::Hosts)));
        d.click(Role::Button, if zh { "取消" } else { "Cancel" });
        assert!(matches!(d.app.choice.take(), Some(Action::Cancel)));
        d.key(Key::Escape);
        assert!(!d.nodes().iter().any(|(_, n)| n.role() == Role::Dialog));
    }
}
