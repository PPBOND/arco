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
    picker.filter();
    d.frame();
    d.frame();
    crate::render_tests::save(&d.r, "project-hosts");
    d.click(Role::Button, "取消");
    d.frame();
    assert_eq!(d.app.0.selected, selected);
    assert!(d.app.0.remote_projects.as_ref().unwrap().picker.is_none());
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
    picker.filter();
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
        .path = path;
    d.frame();
    d.click(Role::Button, "前往");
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
            path: String::new(),
            search: String::new(),
            hits: Vec::new(),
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
