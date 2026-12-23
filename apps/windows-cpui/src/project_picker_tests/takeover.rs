use super::*;

type Window = crate::test_driver::Driver<crate::project_picker_tests::Page>;
type Requests = tokio::sync::mpsc::UnboundedReceiver<crate::backend::Command>;

/// The window with a conversation in the sidebar and the open child below it.
fn family(
    dark: bool,
) -> (
    Window,
    Requests,
    arco_proto::ThreadSummary,
    arco_proto::ThreadSummary,
) {
    let mut app = crate::render_tests::conversation_fixture();
    let (backend, rx) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    let cwd = "C:/fixture/workspace";
    app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
    app.product.prefs["projectExpanded"] = json!({(cwd):true});
    app.product.catalogue.projects =
        serde_json::from_value(json!([project(cwd, "workspace", 2, 0, false)])).unwrap();
    let mut root = app.product.thread.clone().unwrap();
    root.updated_at = now();
    root.title = "会话接管与用量控制".into();
    let mut child = root.clone();
    child.id = "codex:child".into();
    child.native_id = "child".into();
    child.child_count = 0;
    child.title = "检查切换逻辑".into();
    child.parent = Some(arco_proto::ThreadParent {
        delegated: false,
        thread_id: root.id.clone(),
        call_id: None,
        confidence: arco_proto::LinkConfidence::Exact,
    });
    app.product.sidebar.children_open.insert(root.id.clone());
    app.upsert(vec![root.clone(), child.clone()]);
    app.selected = child.id.clone();
    app.product.thread = Some(child.clone());
    app.product.catalogue.loaded = true;
    (driver(app, 1000., 740.), rx, root, child)
}

#[test]
fn the_id_of_a_session_is_copied_from_its_row_and_from_the_conversation_menu() {
    fn copy(d: &mut Window) -> Option<String> {
        let item = d.node(Role::MenuItem, t("thread.copyId"));
        let clicked = d.click_at(crate::test_driver::center(&item)).clipboard;
        let copied = clicked.or_else(|| d.frame().clipboard);
        settle(d);
        assert!(!has(d, Role::MenuItem, t("thread.copyId")), "it closes");
        let told = |(_, node): &(_, cpui::accesskit::Node)| {
            [node.label(), node.value()].contains(&Some(t("common.copied")))
        };
        assert!(d.nodes().iter().any(told));
        copied
    }
    let (mut d, _rx, root, child) = family(false);
    let native = root.id.split_once(':').unwrap().1;
    for (thread, id) in [(&root, native), (&child, "child")] {
        open_context_menu(&mut d, &thread.title);
        assert_eq!(copy(&mut d).as_deref(), Some(id));
    }
    let more = d.node(Role::Button, t("thread.more"));
    d.click_node(&more);
    settle(&mut d);
    assert_eq!(copy(&mut d).as_deref(), Some("child"));

    // After a change of model the row opens the new agent's session, and copies its ID.
    d.app
        .0
        .product
        .continuity
        .logical
        .apply(arco_proto::conversation::Binding {
            root: root.id.clone(),
            active: "claude:later".into(),
            revision: 1,
            members: vec![root.id.clone(), "claude:later".into()],
        });
    open_context_menu(&mut d, &root.title);
    assert_eq!(copy(&mut d).as_deref(), Some("later"));
}

#[test]
fn secondary_click_opens_real_sidebar_menus_and_delete_still_requires_confirmation() {
    for dark in [false, true] {
        let (mut d, mut rx, root, child) = family(dark);
        for (key, title) in [
            ("project", "workspace"),
            ("child", child.title.as_str()),
            ("thread", root.title.as_str()),
        ] {
            verify_context_menu(&mut d, title, key, dark);
            d.ctx.input.pointer = None;
            d.key(Key::Escape);
            settle(&mut d);
            assert!(!has(&d, Role::MenuItem, t("thread.rename")));
        }
        assert!(!rpcs(&mut rx).iter().any(|(_, method, _)| matches!(
            *method,
            "threads.setDeleted" | "threads.detach" | "threads.update" | "projects.remove"
        )));
    }
}

fn open_context_menu(d: &mut Window, title: &str) {
    let nodes = d.nodes();
    let row = nodes
        .iter()
        .filter(|(_, node)| node.label() == Some(title))
        .filter_map(|(_, node)| node.bounds())
        .find(|b| b.x0 < 220. && b.y0 > 60.)
        .unwrap_or_else(|| {
            panic!(
                "missing {title} {:?}",
                nodes
                    .iter()
                    .filter_map(|(_, n)| n.label())
                    .take(24)
                    .collect::<Vec<_>>()
            )
        });
    d.ctx.input.pointer = Some((
        ((row.x0 + row.x1) / 2.) as f32,
        ((row.y0 + row.y1) / 2.) as f32,
    ));
    d.frame();
    d.ctx.input.secondary = true;
    settle(d);
}

fn verify_context_menu(d: &mut Window, title: &str, key: &str, dark: bool) {
    open_context_menu(d, title);
    assert!(has(d, Role::MenuItem, t("thread.rename")), "{key}");
    if key == "child" {
        assert!(has(d, Role::MenuItem, t("thread.parent")));
        assert!(d.node(Role::MenuItem, t("drawer.child")).is_disabled());
    }
    if key == "project" {
        assert!(has(d, Role::MenuItem, t("sidebar.newThread")));
    }
    save(
        d,
        &format!("context-{key}-{}", if dark { "dark" } else { "light" }),
    );
    if key == "thread" {
        assert!(d.node(Role::MenuItem, t("thread.detach")).is_disabled());
        d.click(Role::MenuItem, t("thread.delete"));
        settle(d);
        assert_eq!(
            d.last(Role::Dialog).label(),
            Some(format!("{} · {title}", t("thread.delete")).as_str())
        );
        let (_, params, _) = d.app.0.product.dialogs.confirm.as_ref().unwrap();
        let id = params["threadId"].as_str().unwrap();
        assert_ne!(id, d.app.0.selected);
        assert!(d.nodes().iter().any(|(_, node)| node.value() == Some(id)));
        assert!(
            d.nodes()
                .iter()
                .any(|(_, n)| matches!(n.role(), Role::Dialog | Role::AlertDialog))
        );
        save(
            d,
            &format!("context-delete-{}", if dark { "dark" } else { "light" }),
        );
    }
}

#[test]
fn takeover_images_and_side_command_follow_the_destination() {
    let (mut d, mut rx) = existing_picker(true);
    let app = &mut d.app.0;
    let id = app.selected.clone();
    for agent in &mut app.product.agents {
        agent.capabilities.image_input = agent.id == "claude";
    }
    let target=serde_json::from_value(json!({"agentId":"claude","optionId":"model","model":"opus","label":"Opus","account":"Work","version":"fixture"})).unwrap();
    app.product.continuity.routes.insert(
        id.clone(),
        crate::completions::Selection::new(target, 0, String::new()),
    );
    assert!(app.attachment_agent().unwrap().capabilities.image_input);
    app.drafts.insert(id.clone(), "/btw please check".into());
    app.send_draft();
    assert_eq!(app.drafts[&id], "/btw please check");
    assert!(!rpcs(&mut rx).iter().any(|(_, method, _)| matches!(
        *method,
        "threads.send" | "threads.sideQuestion" | "conversations.submit"
    )));
}

#[test]
fn logical_history_appears_above_live_rows_and_ignores_stale_pages() {
    let (host, mut rx) = existing_picker(true);
    let mut d = driver(host.app.0, 1152., 1150.);
    d.app.0.has_more = false;
    let id = d.app.0.selected.clone();
    d.app.0.request_past();
    let query = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.timeline")
        .unwrap()
        .0;
    let response = json!({"root":"claude:first","revision":2,"first":0,"model":"Opus","next":null,
      "page":{"threadId":"claude:first","segment":1,"before":null,
      "rows":[{"role":"User","text":"先保留现有接口"},{"role":"Assistant","text":"已核对 **旧接口**，后续只改显示层。\n\n[设计说明](https://example.org/design) · [高清原图](build/share/diagram.png)"}]}});
    d.app.0.receive_reply(query, response.clone());
    settle(&mut d);
    assert_eq!(d.app.0.product.continuity.past.rows.len(), 3);
    assert!(
        matches!(&d.app.0.product.continuity.past.rows[1], crate::continuity::PastRow::User(text) if text == "先保留现有接口")
    );
    let labels = d
        .nodes()
        .into_iter()
        .filter_map(|(_, n)| n.value().or(n.label()).map(str::to_owned))
        .collect::<Vec<_>>();
    assert!(labels.iter().any(|s| s.contains("旧接口")));
    assert!(labels.iter().any(|s| s.contains("设计说明")));
    assert!(
        !labels
            .iter()
            .any(|s| s.contains("**旧接口**") || s.contains("](https://") || s == "Opus")
    );
    assert_eq!(d.app.0.drafts[&id], "  继续上一步  ");
    save(&mut d, "logical-history");
    d.app.0.product.continuity.past.next = Some(1);
    d.app.0.request_past();
    let stale = d.app.0.product.next;
    d.app
        .0
        .reject_reply(stale, "busy".into(), "Timeline changed".into());
    let retry = d.app.0.product.next;
    assert_ne!(retry, stale);
    assert!(d.app.0.product.continuity.past.rebuilding);
    assert_eq!(d.app.0.product.continuity.past.rows.len(), 3);
    d.app.0.receive_reply(retry, response.clone());
    assert!(!d.app.0.product.continuity.past.rebuilding);
    assert_eq!(d.app.0.product.continuity.past.rows.len(), 3);
    assert!(d.nodes().iter().any(|(_, n)| {
        n.label()
            .or(n.value())
            .is_some_and(|s| s.contains("先保留现有接口"))
    }));
    settle(&mut d);
    d.node(Role::Link, "设计说明");
    d.click(Role::Link, "高清原图");
    settle(&mut d);
    assert!(rpcs(&mut rx).into_iter().any(|(_, method, params)| {
        method == "workspace.readFile" && params["path"] == "build/share/diagram.png"
    }));
    assert_eq!(d.app.0.selected, id);
    assert_eq!(d.app.0.drafts[&id], "  继续上一步  ");
    d.app.0.request_past();
    let query = d.app.0.product.next;
    d.app.0.generation += 1;
    d.app.0.product.continuity.past = Default::default();
    d.app.0.receive_reply(query, response);
    assert!(d.app.0.product.continuity.past.rows.is_empty());
}

#[test]
fn inactive_route_refusal_links_to_active_thread_and_keeps_draft() {
    let (mut d, mut rx) = existing_picker(true);
    let id = d.app.0.selected.clone();
    let generation = d.app.0.generation;
    d.app.0.rpc(
        "conversations.activeMember",
        json!({"threadId":id}),
        crate::application::Pending::ActiveMember(id.clone(), generation),
    );
    let request = d.app.0.product.next;
    d.app.0.receive_reply(request, json!("claude:active"));
    settle(&mut d);
    assert!(has(&d, Role::Button, "前往当前会话"));
    d.app.0.rpc(
        "conversations.preview",
        json!({}),
        crate::application::Pending::RoutePreview(
            id.clone(),
            json!({}),
            crate::application::PreviewStep::Initial,
        ),
    );
    let request = d.app.0.product.next;
    d.app.0.reject_reply(
        request,
        "busy".into(),
        "Inactive conversation member. Open Usage to go to the active member.".into(),
    );
    settle(&mut d);
    let health = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.capabilities")
        .unwrap()
        .0;
    d.app.0.receive_reply(health, json!({"status":"ready"}));
    let lookup = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.usage")
        .unwrap()
        .0;
    d.app.0.receive_reply(
        lookup,
        json!({"active":"claude:active","managed":true,"exposure":22}),
    );
    settle(&mut d);
    save(&mut d, "inactive-member");
    d.click(Role::Button, "前往当前会话");
    settle(&mut d);
    assert_eq!(d.app.0.selected, "claude:active");
    assert_eq!(d.app.0.drafts[&id], "  继续上一步  ");
    assert!(
        !rpcs(&mut rx)
            .iter()
            .any(|(_, m, _)| matches!(*m, "threads.send" | "conversations.submit"))
    );
}

#[test]
fn long_model_budget_list_pages_and_preserves_the_draft() {
    let (mut d, mut rx) = existing_picker(true);
    let id = d.app.0.selected.clone();
    d.click(Role::Button, "用量");
    settle(&mut d);
    let health = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.capabilities")
        .unwrap()
        .0;
    d.app.0.receive_reply(health, json!({"status":"ready"}));
    let req = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.usage")
        .unwrap()
        .0;
    let policies = (0..24)
        .map(|i| json!({"agent":"codex","model":format!("example-{i}"),"spent":1234,"limit":60000}))
        .collect::<Vec<_>>();
    d.app.0.receive_reply(
        req,
        json!({"active":id,"managed":true,"managedRoots":2,"visibleRoots":9,"exposure":1234,"policies":policies}),
    );
    settle(&mut d);
    d.click(Role::Button, "模型预算");
    settle(&mut d);
    assert!(has(&d, Role::Button, "codex / example-0"));
    for hint in ["仅受管会话", "2 / 9"] {
        assert!(
            d.nodes()
                .iter()
                .any(|(_, n)| n.label().or(n.value()).is_some_and(|v| v.contains(hint))),
            "missing {hint}"
        );
    }
    assert!(!has(&d, Role::Button, "codex / example-8"));
    d.click(Role::Button, "模型预算 · 下一页");
    settle(&mut d);
    save(&mut d, "usage-paged");
    assert!(!has(&d, Role::Button, "codex / example-0"));
    assert!(has(&d, Role::Button, "codex / example-8"));
    d.key(Key::Escape);
    settle(&mut d);
    assert_eq!(d.app.0.drafts[&id], "  继续上一步  ");
}

#[test]
fn settings_submenus_open_with_visible_choices_and_close_without_changes() {
    for (page, key) in [
        ("general", "settings.language"),
        ("general", "settings.externalEditor"),
        ("notifications", "settings.notificationsMode"),
    ] {
        for (width, dark) in [(1030., false), (690., true)] {
            let (mut app, _rx) = fixture(dark, "zh");
            app.product.settings =
                serde_json::to_value(arco_proto::rpc::Settings::default()).unwrap();
            app.product.settings_page = Some(page.into());
            let mut d = driver(app, width, 790.);
            let before = d.app.0.product.prefs.clone();
            d.click(Role::ComboBox, t(key));
            settle(&mut d);
            save(&mut d, &format!("submenu-{key}-{width}"));
            let choices = d
                .nodes()
                .into_iter()
                .filter(|(_, n)| n.role() == Role::ListBoxOption)
                .collect::<Vec<_>>();
            assert!(
                choices.len() >= 3,
                "{key}: expected choices, got {}",
                choices.len()
            );
            for (_, choice) in choices {
                let b = choice.bounds().unwrap();
                assert!(
                    b.x0 >= 0. && b.x1 <= f64::from(width) + 1. && b.width() >= 90.,
                    "{key} {b:?}"
                );
            }
            d.key(Key::Escape);
            settle(&mut d);
            assert!(
                !d.nodes()
                    .iter()
                    .any(|(_, n)| n.role() == Role::ListBoxOption)
            );
            assert_eq!(before, d.app.0.product.prefs);
        }
    }
}

#[test]
fn earlier_handoff_reloads_only_on_request_and_never_sends_the_user_body() {
    let (mut d, mut rx) = existing_picker(true);
    let id = d.app.0.selected.clone();
    let target=serde_json::from_value(json!({"agentId":"claude","optionId":"model","model":"opus","label":"Opus","account":"Work","version":"fixture"})).unwrap();
    d.app.0.product.continuity.routes.insert(
        id.clone(),
        crate::completions::Selection::new(target, 0, String::new()),
    );
    d.app.0.send_draft();
    let preview = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.preview")
        .unwrap()
        .0;
    let rows=(0..256).map(|ordinal|json!({"ordinal":ordinal,"source":"Codex","kind":"User","text":format!("第 {ordinal} 条 {}", "交接内容".repeat(100))})).collect::<Vec<_>>();
    let handoff = format!(
        "{}{}\n\n",
        arco_proto::conversation::HANDOFF_HEADER,
        rows.iter()
            .map(|r| json!([r["source"], r["kind"], r["text"]]).to_string())
            .collect::<Vec<_>>()
            .join("\n")
    );
    let tokens = handoff.len() / 2;
    assert!(arco_proto::conversation::split_handoff(&handoff).is_some());
    d.app.0.receive_reply(preview,json!({"source":"Codex","destination":"Claude","digest":"fixture","text":handoff,"tokens":tokens,"available":196000,"spent":14,"warning":true,"truncated":true,"resume":false,"requiresAccess":true,"access":["Target permissions unknown"],"omissions":["Older history outside loaded window"],"sections":rows}));
    settle(&mut d);
    assert!(
        d.nodes()
            .iter()
            .filter(|(_, node)| node.role() == Role::TextInput)
            .count()
            <= 7
    );
    save(&mut d, "long-handoff");
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, node)| node.role() == Role::Dialog)
    );
    d.click(Role::Button, "详情");
    settle(&mut d);
    d.click(Role::Button, "历史摘录 · 下一页");
    settle(&mut d);
    assert!(
        d.nodes()
            .iter()
            .any(|(_, node)| node.value().is_some_and(|text| text.contains("第 4 条")))
    );
    d.key(Key::Escape);
    settle(&mut d);
    assert_eq!(d.app.0.drafts[&id], "  继续上一步  ");
    assert!(
        !rpcs(&mut rx)
            .iter()
            .any(|(_, m, _)| matches!(*m, "threads.send" | "conversations.submit"))
    );
}

#[test]
fn selected_target_keeps_the_editor_clean_and_cancellation_restores_the_menu() {
    for (width, dark) in [(1152., false), (408., true)] {
        let (host, mut rx) = existing_picker(true);
        let mut app = host.app.0;
        app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
        let id = app.selected.clone();
        let target=serde_json::from_value(json!({"agentId":"claude","optionId":"model","model":"opus","label":"Opus","account":"Work","version":"fixture"})).unwrap();
        app.product.continuity.routes.insert(
            id.clone(),
            crate::completions::Selection::new(target, 0, "@Opus".into()),
        );
        app.drafts.insert(id.clone(), String::new());
        let mut d = driver(app, width, 760.);
        settle(&mut d);
        save(&mut d, &format!("composer-selected-{width}"));
        assert!(!has(&d, Role::Button, "交接设置"));
        assert!(has(&d, Role::Button, "取消切换"));
        assert!(!d.nodes().iter().any(|(_, n)| {
            n.label()
                .or(n.value())
                .is_some_and(|v| v.contains("沿用权限") || v.contains("带上对话"))
        }));
        d.click(Role::Button, "Opus");
        settle(&mut d);
        assert!(has(&d, Role::Button, "撤销 @ 选择"));
        save(&mut d, &format!("composer-change-{width}"));
        d.key(Key::Escape);
        settle(&mut d);
        d.click(Role::Button, "取消切换");
        settle(&mut d);
        assert!(!d.app.0.product.continuity.routes.contains_key(&id));
        assert_eq!(d.app.0.drafts[&id], "");
        assert!(has(&d, Role::Button, "GPT-6.1-Sol High"));
        for (name, control) in [("attachments", "composer.add"), ("actions", "thread.more")] {
            d.click(Role::Button, t(control));
            settle(&mut d);
            assert!(
                d.nodes().iter().any(|(_, n)| n.role() == Role::MenuItem),
                "{control}"
            );
            save(&mut d, &format!("submenu-{name}-{width}"));
            d.key(Key::Escape);
            settle(&mut d);
        }
        assert!(!rpcs(&mut rx).iter().any(|(_, m, _)| matches!(
            *m,
            "threads.send" | "conversations.submit" | "threads.start"
        )));
    }
}

#[test]
fn cached_dario_picker_does_not_prepare_another_session_on_reopen() {
    let (mut d, mut rx) = existing_picker(true);
    let agent = d.app.0.product.agents.last_mut().unwrap();
    agent.id = "dario".into();
    agent.name = "Dario".into();
    agent.auth.account = None;
    d.click(Role::Button, "GPT-6.1-Sol High");
    settle(&mut d);
    d.click(Role::Button, "切换智能体");
    settle(&mut d);
    let request = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.targets")
        .unwrap()
        .0;
    d.app.0.receive_reply(request, json!([{
        "agentId":"dario","account":null,"optionId":"model","model":"opus","label":"Opus","version":"fixture",
        "active":true,"settings":[],"accessMode":{"id":"mode","category":"mode","name":"Mode","currentValue":"default",
            "choices":[{"name":"Manual","value":"default"}]}
    },{"agentId":"dario","account":null,"optionId":"model","model":"sonnet","label":"Sonnet","version":"fixture"}]));
    settle(&mut d);
    for _ in 0..2 {
        d.click(Role::Button, "Dario");
        settle(&mut d);
        assert!(has(&d, Role::ListBoxOption, "Opus"));
        assert!(!rpcs(&mut rx).iter().any(|(_, m, _)| *m == "agents.options"));
        d.click(Role::Button, "返回智能体");
        settle(&mut d);
    }
    d.click(Role::Button, "Dario");
    settle(&mut d);
    d.click(Role::ListBoxOption, "Sonnet");
    settle(&mut d);
    assert!(!rpcs(&mut rx).iter().any(|(_, m, _)| *m == "agents.options"));
}

#[test]
fn dario_native_switch_updates_the_live_mode_before_sending() {
    let (mut d, mut rx) = existing_picker(true);
    let app = &mut d.app.0;
    app.product.thread.as_mut().unwrap().agent_id = "dario".into();
    app.product.options = serde_json::from_value(json!([
        {"id":"mode","name":"Mode","category":"mode","currentValue":"default","choices":[
            {"value":"default","name":"Manual"},{"value":"acceptEdits","name":"Accept edits"}]}
    ]))
    .unwrap();
    let id = app.selected.clone();
    let target=serde_json::from_value(json!({"agentId":"dario","optionId":"model","model":"opus","label":"Opus","account":null,"version":"fixture"})).unwrap();
    app.product.continuity.routes.insert(
        id.clone(),
        crate::completions::Selection::new(target, 0, String::new()),
    );
    settle(&mut d);
    d.click(Role::Button, "Manual");
    settle(&mut d);
    d.click(Role::ListBoxOption, "Accept edits");
    settle(&mut d);
    d.app.0.send_draft();
    let calls = rpcs(&mut rx);
    assert!(calls.iter().any(|(_, m, p)| *m == "threads.setOption"
        && p["optionId"] == "mode"
        && p["value"] == "acceptEdits"));
    assert!(!calls.iter().any(|(_, m, _)| *m == "conversations.preview"));
    assert!(
        d.app.0.product.continuity.routes[&id]
            .target
            .permission_mode
            .is_none()
    );
}

#[test]
fn dario_switch_shows_permissions_and_keeps_the_source_untouched() {
    for width in [1152., 408.] {
        let (host, mut rx) = existing_picker(true);
        let mut app = host.app.0;
        let id = app.selected.clone();
        let rows: Vec<arco_proto::conversation::ModelTarget> = serde_json::from_value(json!([{
            "agentId":"dario","optionId":"model","model":"opus","label":"Claude Opus 5.6","account":null,"version":"fixture",
            "accessMode":{"id":"mode","name":"Mode","category":"mode","currentValue":"default","choices":[
                {"value":"default","name":"Manual"},{"value":"acceptEdits","name":"Accept edits"},
                {"value":"plan","name":"Plan"},{"value":"auto","name":"Auto"},
                {"value":"bypassPermissions","name":"Bypass permissions","danger":true}
            ]}
        }])).unwrap();
        let mut route =
            crate::completions::Selection::new(rows[0].target.clone(), 0, String::new());
        route.update_access_mode(&rows, app.product.thread.as_ref(), &app.product.options);
        app.product.continuity.routes.insert(id.clone(), route);
        app.drafts.insert(id.clone(), "继续优化".into());
        let mut d = driver(app, width, 760.);
        settle(&mut d);
        save(&mut d, &format!("dario-switch-{width}"));
        d.click(Role::Button, "Manual");
        settle(&mut d);
        save(&mut d, &format!("dario-menu-{width}"));
        d.click(Role::ListBoxOption, "Accept edits");
        settle(&mut d);
        assert_eq!(
            d.app.0.product.continuity.routes[&id]
                .target
                .permission_mode
                .as_deref(),
            Some("acceptEdits")
        );
        assert_eq!(d.app.0.drafts[&id], "继续优化");
        assert!(!rpcs(&mut rx).iter().any(|(_, m, _)| matches!(
            *m,
            "threads.setOption" | "threads.send" | "conversations.submit" | "threads.start"
        )));
    }
}

#[test]
fn selected_agent_discovers_models_once_and_never_sends_a_prompt() {
    for dark in [false, true] {
        let (mut d, mut rx) = existing_picker(true);
        if dark {
            d.app.0.product.prefs["theme"] = json!("dark");
            settle(&mut d);
        }
        let thread = d.app.0.selected.clone();
        d.click(Role::Button, "GPT-6.1-Sol High");
        settle(&mut d);
        d.click(Role::Button, "切换智能体");
        settle(&mut d);
        let query = rpcs(&mut rx)
            .into_iter()
            .find(|(_, m, _)| *m == "conversations.targets")
            .unwrap()
            .0;
        if !dark {
            d.app.0.receive_reply(query, json!([]));
            settle(&mut d);
        }
        assert!(!rpcs(&mut rx).iter().any(|(_, m, _)| *m == "agents.options"));
        d.click(Role::Button, "Claude Code");
        settle(&mut d);
        if dark {
            d.app.0.receive_reply(query, json!([]));
            settle(&mut d);
        }
        discover_agent(&mut rx, &mut d, dark);
        settle(&mut d);
        assert!(has(&d, Role::ListBoxOption, "Opus"));
        save(
            &mut d,
            if dark {
                "switch-auto-dark"
            } else {
                "switch-auto-light"
            },
        );
        d.click(Role::ListBoxOption, "Sonnet");
        settle(&mut d);
        assert_eq!(
            d.app.0.product.continuity.routes[&thread].target.model,
            "sonnet"
        );
        assert_eq!(d.app.0.drafts[&thread], "  继续上一步  ");
        assert!(!rpcs(&mut rx).iter().any(|(_, m, _)| matches!(
            *m,
            "threads.start" | "threads.send" | "conversations.submit" | "agents.options"
        )));
    }
}

fn discover_agent(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::backend::Command>,
    d: &mut crate::test_driver::Driver<crate::project_picker_tests::Page>,
    dark: bool,
) {
    let list = rpcs(rx);
    let preparations = list
        .iter()
        .filter(|(_, m, _)| *m == "agents.options")
        .collect::<Vec<_>>();
    assert_eq!(preparations.len(), 1);
    let req = preparations[0];
    assert_eq!(req.2["agentId"], "claude");
    assert_eq!(req.2["prepare"], true);
    assert!(!has(d, Role::Button, "加载模型"));
    if !dark {
        save(d, "switch-auto-loading");
    }
    d.app
        .0
        .receive_reply(req.0, json!({"options":[],"needsSession":false}));
    let refreshed = rpcs(rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.targets")
        .unwrap()
        .0;
    if dark {
        d.app.0.receive_reply(refreshed, json!([]));
        settle(d);
        assert!(!rpcs(rx).iter().any(|(_, m, _)| *m == "agents.options"));
        d.click(Role::Button, crate::assets::t("common.retry"));
        settle(d);
        let retry = rpcs(rx)
            .into_iter()
            .find(|(_, m, _)| *m == "agents.options")
            .unwrap()
            .0;
        d.app
            .0
            .receive_reply(retry, json!({"options":[],"needsSession":false}));
    }
    let request = if dark {
        rpcs(rx)
            .into_iter()
            .find(|(_, m, _)| *m == "conversations.targets")
            .unwrap()
            .0
    } else {
        refreshed
    };
    let rows=[("Fable","claude-fable-5-2[1m]"),("Haiku","haiku"),("Opus","opus"),("Sonnet","sonnet")].map(|(label,id)|json!({"agentId":"claude","optionId":"model","model":id,"label":label,"account":"Claude Ultra","version":"fixture"}));
    d.app.0.receive_reply(request, json!(rows));
}

#[test]
fn picker_switch_shows_model_details_and_keeps_inference_on_the_target() {
    let (mut d, mut rx) = existing_picker(true);
    let id = d.app.0.selected.clone();
    d.click(Role::Button, "GPT-6.1-Sol High");
    settle(&mut d);
    d.click(Role::Button, "切换智能体");
    settle(&mut d);
    let request = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.targets")
        .unwrap()
        .0;
    let rows = json!([{
        "agentId":"claude","account":"Claude Ultra","optionId":"model","model":"fable","label":"Fable","version":"fixture",
        "active":true,"description":"Fable 5.2 · For your toughest challenges",
        "settings":[
            {"id":"effort","name":"Effort","category":"thought_level","currentValue":"high","choices":[{"name":"Low","value":"low"},{"name":"High","value":"high"}]},
            {"id":"speed","name":"Speed","category":"other","currentValue":"standard","choices":[{"name":"Standard","value":"standard"},{"name":"Fast mode","value":"fast"}]},
            {"id":"ultracode","name":"Ultracode","category":"other","currentValue":"false","choices":[{"name":"Off","value":"false"},{"name":"Ultracode","value":"true"}]}
        ]
    },{"agentId":"claude","account":"Claude Ultra","optionId":"model","model":"sonnet","label":"Sonnet","version":"fixture","description":"Sonnet 5.5 · Efficient"}]);
    d.app.0.receive_reply(request, rows.clone());
    settle(&mut d);
    d.click(Role::Button, "Claude Code");
    settle(&mut d);
    let prepare = |rx: &mut _| {
        let requests: Vec<_> = rpcs(rx)
            .into_iter()
            .filter(|(_, method, params)| {
                *method == "agents.options" && params["agentId"] == "claude"
            })
            .collect();
        let [request] = requests.as_slice() else {
            panic!("expected one Claude refresh: {requests:?}")
        };
        assert_eq!(request.2["prepare"], true);
        request.0
    };
    let first = prepare(&mut rx);
    d.app
        .0
        .reject_reply(first, "busy".into(), "Fixture refresh failed".into());
    settle(&mut d);
    assert!(has(&d, Role::ListBoxOption, "Fable"));
    d.click(Role::Button, t("common.retry"));
    settle(&mut d);
    let retry = prepare(&mut rx);
    d.app
        .0
        .reject_reply(retry, "busy".into(), "Fixture retry failed".into());
    settle(&mut d);
    d.click(Role::Button, "返回智能体");
    settle(&mut d);
    d.click(Role::Button, "Claude Code");
    settle(&mut d);
    let reopened = prepare(&mut rx);
    assert!(has(&d, Role::ListBoxOption, "Fable"));
    assert!(has(&d, Role::Switch, "Fast mode"));
    assert!(has(&d, Role::Switch, "Ultracode"));
    save(&mut d, "picker-claude");
    d.click(Role::RadioButton, "Low");
    settle(&mut d);
    d.click(Role::Switch, "Ultracode");
    settle(&mut d);
    d.app.0.receive_reply(reopened, json!({"options":[]}));
    let request = rpcs(&mut rx)
        .into_iter()
        .find(|(_, method, _)| *method == "conversations.targets")
        .unwrap()
        .0;
    let mut rows = rows;
    rows.as_array_mut().unwrap().push(json!({
        "agentId":"claude","account":"Claude Ultra","optionId":"model","model":"new","label":"New Model","version":"fixture"
    }));
    d.app.0.receive_reply(request, rows);
    settle(&mut d);
    assert!(has(&d, Role::ListBoxOption, "New Model"));
    let target = &d.app.0.product.continuity.routes[&id].target;
    assert_eq!(target.inference["effort"], "low");
    assert_eq!(target.inference["ultracode"], "true");
    assert!(has(&d, Role::Button, "Fable Low"));
    assert_eq!(d.app.0.product.options[1].current_value, "high");
    assert!(
        !rpcs(&mut rx)
            .iter()
            .any(|(_, m, _)| matches!(*m, "agents.options" | "threads.setOption" | "threads.send"))
    );
}

#[test]
fn existing_model_menu_switches_agent_without_sending() {
    for native in [true, false] {
        let (mut d, mut rx) = existing_picker(native);
        let id = d.app.0.selected.clone();
        d.click(
            Role::Button,
            if native {
                "GPT-6.1-Sol High"
            } else {
                "切换模型"
            },
        );
        settle(&mut d);
        if native {
            save(&mut d, "existing-model-menu");
            d.click(Role::Button, "切换智能体");
            settle(&mut d);
        }
        let list = rpcs(&mut rx);
        let request = list
            .iter()
            .find(|(_, method, _)| *method == "conversations.targets")
            .expect("catalogue request")
            .0;
        d.app.0.receive_reply(request,json!([{"agentId":"claude","account":"Work","label":"Opus","model":"opus","optionId":"model","version":"fixture"}]));
        settle(&mut d);
        if native {
            save(&mut d, "existing-agents");
        }
        d.click(Role::Button, "Claude Code");
        settle(&mut d);
        if native {
            save(&mut d, "existing-agent-models");
        }
        d.click(Role::ListBoxOption, "Opus");
        settle(&mut d);
        assert_eq!(d.app.0.selected, id);
        assert_eq!(
            d.app.0.product.continuity.routes[&id].target.agent_id,
            "claude"
        );
        assert_eq!(d.app.0.drafts[&id], "  继续上一步  ");
        assert!(!rpcs(&mut rx).iter().any(|(_, m, _)| matches!(
            *m,
            "threads.start" | "threads.send" | "conversations.submit"
        )));
        if native {
            save(&mut d, "existing-selected");
        }
    }
}
