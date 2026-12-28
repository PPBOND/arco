use super::*;

#[cfg(windows)]
#[test]
fn breadcrumb_uses_first_normalized_project_and_tracks_replacements() {
    let mut app = conversation_fixture();
    let make = |path: &str, name: &str| {
        serde_json::from_value(json!({
            "path":path,"name":name,"exists":true,"pinned":false,"hidden":false,"added":true,
            "threadCount":1,"lastActivityAt":0
        }))
        .unwrap()
    };
    app.replace_projects(vec![
        make(r"C:\FIXTURE\Workspace\", "First"),
        make("C:/fixture/workspace", "Second"),
    ]);
    assert_eq!(app.header_place().unwrap().1.as_deref(), Some("First"));
    app.replace_projects(vec![make("C:/fixture/workspace", "Renamed")]);
    assert_eq!(app.header_place().unwrap().1.as_deref(), Some("Renamed"));
    app.replace_projects(vec![]);
    assert_eq!(app.header_place().unwrap().1.as_deref(), Some("workspace"));
}

#[test]
fn the_header_of_a_child_names_its_parent() {
    use cpui::accesskit::Role;
    let mut app = fixture();
    let labels = |app: &mut Fixture| -> Vec<String> {
        let (ctx, _) = render(app, 1152., 720.);
        let nodes = ctx.accessibility().nodes;
        let texts = nodes.iter().filter(|(_, n)| n.role() == Role::Label);
        texts
            .filter_map(|(_, n)| n.label().or(n.value()).map(str::to_owned))
            .collect()
    };
    assert!(!labels(&mut app).iter().any(|text| text == "Its parent"));
    let mut parent = app.0.product.thread.clone().unwrap();
    parent.id = "codex:its-parent".into();
    parent.native_id = "its-parent".into();
    parent.title = "Its parent".into();
    let mut child = app.0.product.thread.clone().unwrap();
    child.parent = Some(arco_proto::ThreadParent {
        delegated: false,
        thread_id: parent.id.clone(),
        call_id: None,
        confidence: arco_proto::LinkConfidence::Exact,
    });
    app.0.upsert(vec![parent, child.clone()]);
    app.0.product.thread = Some(child);
    assert_eq!(app.0.header_parent().as_deref(), Some("Its parent"));
    assert!(labels(&mut app).iter().any(|text| text == "Its parent"));
}

#[test]
fn long_project_names_leave_room_for_sidebar_counts_and_the_thread_title() {
    use cpui::accesskit::Role;
    let path = "C:/fixture/workspace";
    let name = "kettu-windows-cpui-webvi-9ad31ae1";
    for width in [220, 300] {
        let mut app = fixture();
        app.0.product.catalogue.projects = serde_json::from_value(json!([{
            "path":path,"name":name,"exists":true,"pinned":false,"hidden":false,"added":true,
            "threadCount":187,"rootThreadCount":187,"lastActivityAt":0,"lastRootActivityAt":0
        }]))
        .unwrap();
        app.0.product.prefs["projectExpanded"] = json!({(path): false});
        app.0.product.prefs["sidebarWidth"] = json!(width);
        let (ctx, frame) = render(&mut app, 1152., 720.);
        let nodes = ctx.accessibility().nodes;
        let bounds = |role, label: &str| {
            nodes
                .iter()
                .find(|(_, n)| n.role() == role && n.label().or(n.value()) == Some(label))
                .unwrap_or_else(|| panic!("missing {role:?} {label}"))
                .1
                .bounds()
                .unwrap()
        };
        let project = bounds(Role::Button, name);
        let arrow = bounds(Role::Button, &format!("项目: {name}"));
        assert!(
            arrow.x0 >= 0. && arrow.x1 <= project.x0 && project.x1 <= f64::from(width) - 18.,
            "{project:?} {arrow:?}"
        );
        // The sidebar exposes the full name on its button, the header as plain text.
        let crumb = bounds(Role::Label, name);
        let title = bounds(Role::Label, "Parity fixture");
        assert!(
            crumb.width() <= 104.5 && crumb.x1 < title.x0,
            "{crumb:?} {title:?}"
        );
        save(&frame, &format!("project-labels-{width}"));
    }
}

#[cfg(windows)]
#[test]
fn project_quick_actions_keep_the_folder_state_and_use_its_path() {
    use crate::test_driver::{Driver, center};
    use cpui::{Key, accesskit::Role};
    let path = "C:/fixture/rust";
    let name = "Rust 学习";
    for (width, expanded, dark) in [(220, false, false), (300, true, true)] {
        let mut app = fixture();
        app.0.product.cwd = "C:/fixture/workspace".into();
        app.0.replace_projects(serde_json::from_value(json!([
            {"path":path,"name":name,"exists":true,"pinned":true,"hidden":false,"added":true,
             "threadCount":3,"rootThreadCount":3,"lastActivityAt":2,"lastRootActivityAt":2},
            {"path":"C:/fixture/workspace","name":"workspace","exists":true,"pinned":false,"hidden":false,"added":true,
             "threadCount":1,"rootThreadCount":1,"lastActivityAt":1,"lastRootActivityAt":1}
        ])).unwrap());
        app.0.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
        app.0.product.prefs["sidebarWidth"] = json!(width);
        app.0.product.prefs["projectExpanded"] = json!({(path):expanded});
        let original = app.0.selected.clone();
        let mut d = Driver::with_size(app, 1050., 740.);
        for _ in 0..4 {
            d.frame();
        }
        let add = assets::t("sidebar.newThreadIn").replace("{name}", name);
        let more = format!("{} · {name}", assets::t("thread.more"));
        assert!(!d.nodes().iter().any(|(_, n)| n.label() == Some(&add)));
        d.ctx.input.pointer = Some(center(&d.node(Role::Button, name)));
        for _ in 0..4 {
            d.frame();
        }
        let plus = d.node(Role::Button, &add);
        let menu = d.node(Role::Button, &more);
        assert!(menu.bounds().unwrap().x1 <= plus.bounds().unwrap().x0);
        assert!(plus.bounds().unwrap().x1 <= width as f64);
        d.ctx.input.pointer = Some(center(&plus));
        for _ in 0..6 {
            d.frame();
        }
        save(
            &d.r,
            if dark {
                "project-actions-dark"
            } else {
                "project-actions"
            },
        );
        d.click(Role::Button, &more);
        d.frame();
        let action = d.node(Role::MenuItem, assets::t("sidebar.newThread"));
        d.ctx.input.pointer = Some(center(&action));
        for _ in 0..4 {
            d.frame();
        }
        d.node(Role::MenuItem, assets::t("sidebar.newThread"));
        d.key(Key::Escape);
        d.frame();
        assert_eq!(d.app.0.selected, original);
        d.ctx.input.pointer = Some(center(&d.node(Role::Button, name)));
        for _ in 0..3 {
            d.frame();
        }
        d.click(Role::Button, &add);
        d.frame();
        assert!(d.app.0.product.new_thread_open && d.app.0.selected.is_empty());
        assert_eq!(d.app.0.product.cwd, path);
        assert_eq!(d.app.0.product.prefs["projectExpanded"][path], expanded);
        assert!(d.app.0.product.composer.focused);
    }
}

#[cfg(windows)]
#[test]
fn the_project_chevron_toggles_without_navigating() {
    let mut app = fixture();
    let path = "C:/fixture/workspace";
    app.0.product.catalogue.projects = vec![arco_proto::Project {
        path: path.into(),
        name: "workspace".into(),
        exists: true,
        pinned: false,
        hidden: false,
        added: true,
        thread_count: 1,
        root_thread_count: 1,
        last_activity_at: Some(0),
        last_root_activity_at: Some(0),
    }];
    app.0.product.prefs["projectExpanded"] = json!({(path):false});
    let selected = app.0.selected.clone();
    let mut d = crate::test_driver::Driver::with_size(app, 1152., 720.);
    d.click(cpui::accesskit::Role::Button, "项目: workspace");
    assert_eq!(d.app.0.product.prefs["projectExpanded"][path], true);
    assert_eq!(d.app.0.selected, selected);
    d.frame();
    let folder = d
        .node(cpui::accesskit::Role::Button, "workspace")
        .bounds()
        .unwrap();
    let session = d
        .node(cpui::accesskit::Role::Link, "Parity fixture")
        .bounds()
        .unwrap();
    // Compare centers: the 16 px agent icon has 8 px of padding, the 21 px folder has 1.5 px.
    assert!(
        session.y0 >= folder.y1 && (session.x0 + 16. - (folder.x0 + 12.)).abs() < 1.,
        "{folder:?} {session:?}"
    );
    assert!((session.height() - 32.).abs() < 1., "{session:?}");
    d.click(cpui::accesskit::Role::Button, "项目: workspace");
    assert_eq!(d.app.0.product.prefs["projectExpanded"][path], false);
    assert_eq!(d.app.0.selected, selected);
}

#[test]
fn an_empty_window_keeps_core_errors_visible_across_navigation() {
    for update in [
        backend::Update::Failed("fixture startup failure".into()),
        backend::Update::Disconnected("fixture disconnected".into()),
    ] {
        let mut app = fixture();
        app.0.selected.clear();
        app.0.product.thread = None;
        app.0.update_model(update);
        let error = app.0.status.clone();
        let (state, _) = render(&mut app, 1152., 720.);
        assert!(
            state.accessibility().nodes.iter().any(
                |(_, n)| n.label() == Some(error.as_str()) || n.value() == Some(error.as_str())
            )
        );
        app.0.new_thread(None);
        assert_eq!(app.0.status, error);
        app.0.open("codex:fixture".into());
        assert_eq!(app.0.status, error);
    }
}

#[cfg(windows)]
#[test]
fn search_and_sidebar_shortcuts_preserve_composition_and_toggle_once() {
    let mut d = crate::test_driver::Driver::with_size(fixture(), 1152., 720.);
    d.ctx.input.shortcuts.push(cpui::Shortcut::command('b'));
    d.frame();
    d.frame();
    assert_eq!(d.app.0.product.prefs["sidebarCollapsed"], true);
    d.ctx.input.preedit = "拼".into();
    d.ctx.input.shortcuts.push(cpui::Shortcut::command('k'));
    d.frame();
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, n)| n.role() == cpui::accesskit::Role::Dialog)
    );
    d.ctx.input.preedit.clear();
    d.ctx.input.shortcuts.push(cpui::Shortcut::command('k'));
    d.frame();
    d.frame();
    assert!(
        d.nodes()
            .iter()
            .any(|(_, n)| n.role() == cpui::accesskit::Role::Dialog && n.label() == Some("搜索"))
    );
    d.ctx.input.shortcuts.push(cpui::Shortcut::command('k'));
    d.frame();
    d.frame();
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, n)| n.role() == cpui::accesskit::Role::Dialog)
    );
}
