use super::*;

#[test]
fn settings_routes_render_defaults_and_decimal_sizes() {
    for page in [
        "general",
        "threads",
        "appearance",
        "notifications",
        "agents",
        "voice",
        "remote",
        "about",
    ] {
        let mut app = fixture();
        app.0.product.settings_page = Some(page.into());
        app.0.product.prefs["chatFontSize"] = json!(15.5);
        let (context, target) = render(&mut app, 1152., 720.);
        let tree = context.accessibility();
        assert!(!tree.nodes.is_empty(), "{page}");
        save(&target, &format!("settings-{page}"));
    }
}

#[test]
fn notification_groups_follow_settings_and_fit_narrow_and_wide_windows() {
    for (width, mode, badge) in [
        (900., "off", false),
        (900., "notifications", true),
        (1152., "off", true),
        (1536., "notifications", true),
    ] {
        let mut app = fixture();
        app.0.product.settings_page = Some("notifications".into());
        app.0.product.settings["notifications"] = json!({"mode":mode,"badgeEnabled":badge});
        let (context, target) = render(&mut app, width, 720.);
        let tree = context.accessibility();
        for (label, visible) in [
            ("仅后台会话提醒", mode != "off"),
            ("会话完成时", mode != "off"),
            ("显示角标计数", true),
            ("计数范围", badge),
            ("清零时机", badge),
        ] {
            let node = tree.nodes.iter().find(|(_, n)| n.label() == Some(label));
            assert_eq!(node.is_some(), visible, "{width} {mode} {label}");
            if let Some((_, node)) = node {
                let bounds = node.bounds().unwrap();
                assert!(
                    bounds.x0 >= 468. && bounds.x1 <= f64::from(width),
                    "{label}: {bounds:?}"
                );
            }
        }
        save(&target, &format!("notifications-{width}-{mode}-{badge}"));
    }
}

#[test]
fn switches_stay_beside_their_text_when_other_controls_drop_below() {
    let mut app = fixture();
    app.0.product.settings_page = Some("notifications".into());
    app.0.product.settings["notifications"] = json!({"mode":"notifications"});
    let (context, target) = render(&mut app, 900., 720.);
    let tree = context.accessibility();
    let bounds = |label, switch: bool| {
        tree.nodes
            .iter()
            .find(|(_, n)| {
                let is_switch = n.role() == cpui::accesskit::Role::Switch;
                // A switch is named by its label; text carries the words as its value.
                is_switch == switch
                    && (n.label() == Some(label) || (!switch && n.value() == Some(label)))
            })
            .unwrap()
            .1
            .bounds()
            .unwrap()
    };
    let text = bounds("会话完成时", false);
    let switch = bounds("会话完成时", true);
    assert!(
        switch.y0 < text.y1 && switch.y1 > text.y0,
        "{text:?} {switch:?}"
    );
    save(&target, "notifications-900-inline-switches");
}

#[test]
fn notification_controls_share_the_card_trailing_edge() {
    let mut app = fixture();
    app.0.product.settings_page = Some("notifications".into());
    app.0.product.settings["notifications"] = json!({"mode":"off"});
    let (context, target) = render(&mut app, 1424., 892.);
    let tree = context.accessibility();
    let bounds = |label, role| {
        tree.nodes
            .iter()
            .find(|(_, n)| n.role() == role && n.label() == Some(label))
            .unwrap()
            .1
            .bounds()
            .unwrap()
    };
    let mode = bounds("提醒方式", cpui::accesskit::Role::ComboBox);
    let badge = bounds("显示角标计数", cpui::accesskit::Role::Switch);
    for (bounds, size) in [(mode, (160., 28.)), (badge, (34., 20.))] {
        let near = |a: f64, b: f64| (a - b).abs() < 0.01;
        assert!(near(bounds.width(), size.0) && near(bounds.height(), size.1));
    }
    assert!((mode.x1 - badge.x1).abs() < 1.);
    assert!(mode.y0 > 48. && mode.y1 < badge.y0 && badge.y1 < 400.);
    let nav = bounds("提醒与通知", cpui::accesskit::Role::Link);
    assert!(nav.x1 < 240. && mode.x0 > nav.x1);
    // Accessibility bounds use layout units, before interface zoom.
    // The centered column ends 16 px inside the card plus its border.
    let viewport = 1424. / f64::from(context.zoom());
    let frame = f64::from(crate::surface::MARGIN + 1.);
    let end = (viewport - frame + 229. + 756.) * 0.5 - 26. - 17.;
    assert!((mode.x1 - end).abs() < 1., "{mode:?}");
    save(&target, "notifications-reference-geometry");
}

#[cfg(windows)]
#[test]
fn notification_group_controls_receive_pointer_input() {
    let mut app = fixture();
    app.0.product.settings_page = Some("notifications".into());
    let mut d = crate::test_driver::Driver::with_size(app, 1152., 720.);
    d.frame();
    d.frame();
    d.click(cpui::accesskit::Role::Switch, "仅后台会话提醒");
    assert_eq!(
        d.app.0.product.settings["notifications"]["backgroundOnly"],
        false
    );
    d.click(cpui::accesskit::Role::Switch, "仅后台会话提醒");
    assert_eq!(
        d.app.0.product.settings["notifications"]["backgroundOnly"],
        true
    );
}

#[test]
fn settings_controls_keep_names_and_horizontal_navigation_at_high_zoom() {
    use cpui::accesskit::Role;
    for language in ["zh", "de"] {
        for (page, fields) in [
            (
                "general",
                vec![
                    ("settings.language", Role::ComboBox),
                    ("settings.keepRunning", Role::Switch),
                ],
            ),
            (
                "threads",
                vec![
                    ("settings.composerShowContext", Role::Switch),
                    ("settings.activityWindow", Role::RadioGroup),
                ],
            ),
            (
                "appearance",
                vec![
                    ("settings.interfaceFont", Role::ComboBox),
                    ("settings.codeWrap", Role::Switch),
                ],
            ),
        ] {
            render_settings(page, language, &fields);
        }
    }
}

fn render_settings(page: &str, language: &str, fields: &[(&str, cpui::accesskit::Role)]) {
    use cpui::accesskit::Role;
    let mut app = fixture();
    app.0.product.settings_page = Some(page.into());
    app.0.product.prefs["language"] = json!(language);
    app.0.product.prefs["uiZoom"] = json!(1.5);
    app.0.product.prefs["fontSans"] = json!("Arial");
    app.0.product.prefs["fontMono"] = json!("Consolas");
    let before = app.0.product.prefs.clone();
    let (context, target) = render(&mut app, 900., 720.);
    let tree = context.accessibility();
    for (key, role) in fields {
        let label = assets::text(&before, key);
        let node = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == *role && n.label() == Some(label.as_str()))
            .unwrap_or_else(|| panic!("{language} {page} {key}"));
        let bounds = node.1.bounds().unwrap();
        assert!(bounds.x0 >= 0. && bounds.x1 <= 900., "{key}: {bounds:?}");
    }
    let nav_bounds = |page| {
        let label = assets::text(&before, &format!("settings.{page}"));
        tree.nodes
            .iter()
            .find(|(_, n)| n.role() == Role::Link && n.label() == Some(label.as_str()))
            .unwrap()
            .1
            .bounds()
            .unwrap()
    };
    assert!((nav_bounds("general").y0 - nav_bounds("threads").y0).abs() < 1.);
    assert_eq!(app.0.product.prefs, before);
    assert!(app.0.product.pending.is_empty());
    save(&target, &format!("settings-{page}-{language}-zoom-1.5"));
}
