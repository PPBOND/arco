use super::*;

#[test]
#[ignore = "requires an explicit settings fixture with two existing Codex homes"]
fn configured_codex_homes_are_both_selectable_after_restart() {
    let file = std::env::var_os("ARCO_PROFILE_SETTINGS_FIXTURE").unwrap();
    let settings: arco_proto::rpc::Settings =
        serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    let registry =
        arco_core::registry::Registry::from_settings(&settings, std::path::Path::new("")).unwrap();
    let (mut app, mut commands) = fixture(false, "zh");
    app.product.settings = json!(settings);
    // The snapshots resolve installations and home ids without starting either app server.
    app.product.agents = registry
        .all()
        .filter_map(|agent| agent.snapshot())
        .filter(|agent| agent.kind == arco_proto::AgentKind::Codex)
        .collect();
    let extra = app
        .product
        .usable_agents()
        .find(|agent| agent.id != "codex")
        .unwrap()
        .clone();
    assert_eq!(app.product.usable_agents().count(), 2);
    app.product.agent = "codex".into();
    let mut d = driver(app, 1024., 720.);
    for (label, id) in [(&*extra.name, &*extra.id), ("Codex", "codex")] {
        d.click(Role::Button, t("composer.agent"));
        settle(&mut d);
        if id != "codex" {
            save(&mut d, "codex-restart");
        }
        d.click(Role::MenuItemCheckBox, label);
        settle(&mut d);
        assert_eq!(d.app.0.product.agent, id);
        assert!(
            rpcs(&mut commands)
                .iter()
                .any(|(_, method, p)| *method == "agents.options" && p["agentId"] == id)
        );
    }
}

#[test]
fn first_send_shows_progress_and_rejection_keeps_a_single_retryable_draft() {
    let (mut app, mut commands) = fixture(false, "zh");
    app.product.agent = "codex".into();
    app.product.composer.request_focus = true;
    let mut d = driver(app, 1024., 720.);
    d.type_text("first message");
    settle(&mut d);
    assert!(
        !rpcs(&mut commands)
            .iter()
            .any(|(_, m, _)| m.starts_with("threads."))
    );
    let send = t("composer.send");
    let before = d.node(Role::Button, send).bounds().unwrap();
    d.click(Role::Button, send);
    d.frame();
    assert_eq!(first_bubbles(&d), 1);
    settle(&mut d);
    let busy = d.node(Role::Button, &format!("{send}…"));
    assert!(
        busy.bounds().unwrap().y0 > before.y0,
        "the composer moves below the first message"
    );
    save(&mut d, "first-message-sending");
    assert!(
        d.node(Role::MultilineTextInput, t("native.messageLabel"))
            .value()
            .unwrap_or_default()
            .is_empty()
    );
    assert!(!d.app.0.composer_enabled());
    d.app.0.send_draft();
    let sent: Vec<_> = rpcs(&mut commands)
        .into_iter()
        .filter(|(_, m, _)| *m == "threads.start")
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].2["content"],
        json!([{"type":"text","text":"first message"}])
    );
    d.app
        .0
        .reject_reply(sent[0].0, "not_sent".into(), "unavailable".into());
    settle(&mut d);
    assert_eq!(first_bubbles(&d), 0);
    assert_eq!(d.app.0.drafts[""], "first message");
    assert!(d.app.0.composer_enabled());
}

fn first_bubbles(d: &Driver<Page>) -> usize {
    d.nodes()
        .iter()
        .filter(|(_, node)| {
            node.role() != Role::MultilineTextInput && node.value() == Some("first message")
        })
        .count()
}

#[test]
fn first_message_stays_visible_until_open_and_never_follows_a_new_draft() {
    for leave in [true, false] {
        let (mut app, mut commands) = fixture(false, "zh");
        app.product.agent = "codex".into();
        let mut d = driver(app, 1024., 720.);
        d.app.0.drafts.insert(String::new(), "first message".into());
        d.app.0.send_draft();
        let request = rpcs(&mut commands)
            .into_iter()
            .find(|(_, m, _)| *m == "threads.start")
            .unwrap()
            .0;
        d.frame();
        assert_eq!(first_bubbles(&d), 1);
        if leave {
            d.app.0.new_thread(Some("C:/other".into()));
            d.frame();
            assert_eq!(first_bubbles(&d), 0);
        }
        let thread = json!({"id":"codex:started","nativeId":"started","agentId":"codex",
            "title":"Created","cwd":CWD,"source":"cli","status":"running","updatedAt":0,
            "live":true,"resumable":true,"childCount":0,"archived":false});
        d.app.0.receive_reply(request, json!({"thread":thread}));
        settle(&mut d);
        if leave {
            assert!(d.app.0.selected.is_empty());
            assert_eq!(first_bubbles(&d), 0);
            continue;
        }
        assert!(d.app.0.opening);
        assert_eq!(first_bubbles(&d), 1);
        let page = json!({"thread":thread,"seq":1,"hasMore":false,"options":[],"commands":[],
            "queue":[],"usage":arco_proto::ThreadUsage::default(),
            "items":[{"id":"actual","ordinal":1,"type":"user_message","content":[{"type":"text","text":"first message"}]}]});
        let app = &mut d.app.0;
        app.update_model(crate::backend::Update::opened(
            app.generation,
            serde_json::from_value(page).unwrap(),
        ));
        app.finish_history_for_test();
        settle(&mut d);
        assert_eq!(first_bubbles(&d), 1);
        assert!(d.app.0.product.composer.starting.is_none());
    }
}

#[test]
fn the_project_picker_lists_searches_and_chooses_like_the_original() {
    for (dark, width) in [(false, 1152.), (true, 1152.), (false, 560.), (false, 400.)] {
        let (app, _commands) = fixture(dark, "zh");
        let mut d = driver(crate::render_tests::unscaled(app), width, 720.);
        let theme = if dark { "dark" } else { "light" };
        verify_project_labels(&mut d, width, theme);
        save(&mut d, &format!("project-picker-search-{theme}-{width}"));

        for _ in 0.."ARCO doc".chars().count() {
            d.key(Key::Backspace);
        }
        d.type_text("zzz");
        settle(&mut d);
        assert!(!has(&d, Role::Button, "arco"));
        for _ in 0..3 {
            d.key(Key::Backspace);
        }
        d.type_text("ar");
        settle(&mut d);
        // Typing highlights the first match; Down moves to the next; Enter chooses it.
        d.key(Key::Down);
        d.key(Key::Enter);
        settle(&mut d);
        assert_eq!(d.app.0.product.cwd, "C:/Users/fixture/code/arco-docs");
        assert!(!has(&d, Role::TextInput, t("sidebar.search")));
        assert_eq!(
            d.app.0.product.prefs["lastProject"],
            json!(d.app.0.product.cwd)
        );

        d.click(Role::Button, t("composer.project"));
        settle(&mut d);
        assert!(has(&d, Role::TextInput, t("sidebar.search")));
        assert_eq!(
            d.ctx.accessibility().focus,
            d.id(Role::TextInput, t("sidebar.search")),
            "reopening clears and focuses the search"
        );
        d.key(Key::Escape);
        settle(&mut d);
        assert!(!has(&d, Role::TextInput, t("sidebar.search")));

        d.click(Role::Button, t("composer.project"));
        settle(&mut d);
        d.click(Role::Button, t("composer.quickChat"));
        settle(&mut d);
        assert_eq!(d.app.0.product.cwd, "");
        assert!(!has(&d, Role::Button, t("worktree.runIn")));
        save(&mut d, &format!("project-picker-quick-{theme}-{width}"));
    }
}

fn verify_project_labels(
    d: &mut crate::test_driver::Driver<crate::project_picker_tests::Page>,
    width: f32,
    theme: &str,
) {
    let trigger = d
        .node(Role::Button, t("composer.project"))
        .bounds()
        .unwrap();
    let input = d
        .node(Role::MultilineTextInput, t("native.messageLabel"))
        .bounds()
        .unwrap();
    assert!((trigger.height() - 28.).abs() < 0.5, "{width}: {trigger:?}");
    assert!(trigger.y0 > input.y1, "{width}: {trigger:?} {input:?}");
    assert!(
        trigger.x1 <= f64::from(width) - 8.,
        "{width}: the trigger stays inside the window {trigger:?}"
    );
    d.click(Role::Button, t("composer.project"));
    settle(d);
    assert_eq!(
        d.ctx.accessibility().focus,
        d.id(Role::TextInput, t("sidebar.search")),
        "{width}: the search field takes the focus when the picker opens"
    );
    let search = d
        .node(Role::TextInput, t("sidebar.search"))
        .bounds()
        .unwrap();
    let expected = (f64::from(width) - 32.).min(384.);
    let arco = d.node(Role::Button, "arco").bounds().unwrap();
    assert!((arco.height() - 48.).abs() < 0.5, "{arco:?}");
    assert!(
        arco.width() <= expected && arco.width() >= expected - 16.,
        "{width}: {arco:?} in a {expected}-pixel popover"
    );
    assert!(search.y1 <= arco.y0, "{search:?} {arco:?}");
    assert!(arco.y1 <= trigger.y0, "the popover opens above its trigger");
    // Arco's own worktree of `arco` is reached through the worktree switcher, not listed.
    let named_arco = d
        .nodes()
        .into_iter()
        .filter(|(_, node)| node.role() == Role::Button && node.label() == Some("arco"))
        .count();
    assert_eq!(named_arco, 1);
    save(d, &format!("project-picker-open-{theme}-{width}"));

    d.type_text("ARCO doc");
    settle(d);
    assert!(has(d, Role::Button, "arco-docs"));
    assert!(!has(d, Role::Button, "beta-service"));
    assert!(!has(d, Role::Button, "infra"));
}

#[test]
fn three_hundred_projects_open_and_filter_without_slow_frames() {
    let (mut app, _commands) = fixture(false, "en");
    let mut projects = Vec::new();
    for i in 0..300 {
        projects.push(project(
            &format!("D:/src/team-{}/service-{i:03}", i % 7),
            &format!("service-{i:03}"),
            1 + i as u32 % 5,
            i % 40,
            i % 50 == 0,
        ));
    }
    app.product.catalogue.projects = serde_json::from_value(Value::Array(projects)).unwrap();
    let mut d = driver(app, 1152., 720.);
    d.click(Role::Button, t("composer.project"));
    settle(&mut d);
    let mut slowest = std::time::Duration::ZERO;
    for text in ["s", "e", "r", "v", "i", "c", "e", "-", "2", "9"] {
        d.ctx.input.text.push_str(text);
        let started = std::time::Instant::now();
        d.frame();
        slowest = slowest.max(started.elapsed());
    }
    settle(&mut d);
    let shown = |prefix: &str| {
        d.nodes()
            .into_iter()
            .filter(|(_, node)| {
                node.role() == Role::Button
                    && node.label().is_some_and(|label| label.starts_with(prefix))
            })
            .count()
    };
    // The list is virtualized: only the rows in view exist, and every one of them matches.
    assert!(shown("service-29") >= 5, "{}", shown("service-29"));
    assert_eq!(shown("service-"), shown("service-29"));
    println!("PERF project picker keystroke frame max {slowest:?}");
    assert!(
        slowest < std::time::Duration::from_millis(250),
        "slowest keystroke frame {slowest:?}"
    );
    save(&mut d, "project-picker-300-search");
}

#[test]
fn the_worktree_switcher_lists_every_checkout_and_starts_in_the_chosen_one() {
    for dark in [false, true] {
        let (app, _commands) = fixture(dark, "zh");
        let mut d = driver(app, 1152., 720.);
        let project = d
            .node(Role::Button, t("composer.project"))
            .bounds()
            .unwrap();
        let switcher = d.node(Role::Button, t("worktree.switch")).bounds().unwrap();
        assert!((switcher.height() - 28.).abs() < 0.5);
        assert!(switcher.x0 > project.x1 && (switcher.y0 - project.y0).abs() < 1.);
        d.click(Role::Button, t("worktree.switch"));
        settle(&mut d);
        assert!(has(&d, Role::ListBoxOption, "main"));
        assert!(has(&d, Role::ListBoxOption, "3f2a9c1"));
        save(
            &mut d,
            &format!("worktree-switcher-{}", if dark { "dark" } else { "light" }),
        );
        d.key(Key::Down);
        settle(&mut d);
        assert_eq!(
            d.ctx.accessibility().focus,
            d.id(Role::ListBoxOption, "main"),
            "Down moves into the worktrees as in the model menu"
        );
        d.click(Role::ListBoxOption, "feature/picker");
        settle(&mut d);
        assert_eq!(
            d.app.0.product.cwd,
            "C:/Users/fixture/code/arco-worktrees/picker"
        );
        save(
            &mut d,
            &format!("worktree-switched-{}", if dark { "dark" } else { "light" }),
        );
    }
}

#[test]
fn another_computer_creates_worktrees_unless_its_version_is_older() {
    for full_access in [true, false] {
        let (mut app, _commands) = fixture(false, "zh");
        let info = app.product.host.app_info.as_mut().unwrap();
        (info.remote_client, info.full_access) = (true, full_access);
        app.product.worktrees.draft.new = true;
        let d = driver(app, 1152., 720.);
        assert_eq!(has(&d, Role::Button, t("worktree.runIn")), full_access);
        assert!(full_access || has(&d, Role::Button, t("worktree.switch")));
        assert_eq!(d.app.0.wants_new_worktree(), full_access);
    }
}
