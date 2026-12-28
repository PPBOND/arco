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

/// The parent of a workflow step is its run, which is no conversation. The run lists its steps.
#[test]
fn the_menu_of_a_row_leads_only_to_a_parent_that_can_be_opened() {
    let mut wrong = Vec::new();
    for dark in [false, true] {
        let (mut d, _rx, root, child) = family(dark);
        open_context_menu(&mut d, &child.title);
        d.click(Role::MenuItem, t("thread.parent"));
        assert_eq!(d.app.0.selected, root.id);
        for (key, parent) in [("step", "workflow:run"), ("self", child.id.as_str())] {
            let mut step = child.clone();
            step.status = arco_proto::ThreadStatus::AwaitingInput;
            step.parent.as_mut().unwrap().thread_id = parent.into();
            d.app.0.upsert(vec![step]);
            settle(&mut d);
            open_context_menu(&mut d, &child.title);
            assert!(has(&d, Role::MenuItem, t("thread.copyId")), "{key}");
            let theme = if dark { "dark" } else { "light" };
            save(&mut d, &["context-", key, "-", theme].concat());
            wrong.extend(has(&d, Role::MenuItem, t("thread.parent")).then_some(key));
            d.ctx.input.pointer = None;
            d.key(Key::Escape);
            settle(&mut d);
        }
    }
    assert!(wrong.is_empty(), "it opens the parent of {wrong:?}");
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
    app.product
        .continuity
        .routes
        .insert(id.clone(), crate::completions::Selection::new(target));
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
    assert_eq!(d.app.0.product.continuity.past.len(), 2);
    let past = &d.app.0.product.continuity.past;
    let (first, _) = past.row(past.lines() - 1).unwrap();
    assert!(matches!(&first.said, crate::continuity::Said::User(text) if text == "先保留现有接口"));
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
    d.app.0.request_past();
    let stale = d.app.0.product.next;
    d.app
        .0
        .reject_reply(stale, "busy".into(), "Timeline changed".into());
    let retry = d.app.0.product.next;
    assert_ne!(retry, stale);
    assert_eq!(d.app.0.product.continuity.past.len(), 2);
    d.app.0.receive_reply(retry, response.clone());
    assert_eq!(d.app.0.product.continuity.past.len(), 2);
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
    assert!(d.app.0.product.continuity.past.len() == 0);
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
            crate::application::PreviewStep::Preview,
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

/// The window as a whole: another account is selected, Send is pressed, and that is all.
#[test]
fn a_switch_shows_nothing_to_confirm_and_one_line_if_it_fails() {
    let (mut d, mut rx) = existing_picker(true);
    let id = d.app.0.selected.clone();
    let target = json!({"agentId":"claude","optionId":"model","model":"opus","label":"Opus","account":"Work","version":"fixture"});
    let selection = crate::completions::Selection::new(serde_json::from_value(target).unwrap());
    d.app
        .0
        .product
        .continuity
        .routes
        .insert(id.clone(), selection);
    settle(&mut d);
    let quiet = |d: &Driver<Page>, when: &str| {
        let words = ["确认", "核对", "权限", "转交", "详情", "Target", "历史摘录"];
        for (_, node) in d.nodes() {
            assert!(node.role() != Role::Dialog, "{when}");
            if matches!(node.role(), Role::Button | Role::Label) {
                let text = node.label().or(node.value()).unwrap_or_default();
                assert!(
                    !words.iter().any(|word| text.contains(word)),
                    "{when}: {text}"
                );
            }
        }
    };
    quiet(&d, "selected");
    d.click(Role::Button, t("composer.send"));
    settle(&mut d);
    quiet(&d, "waiting");
    let sent = |rx: &mut _, method: &str| {
        let mut calls = rpcs(rx)
            .into_iter()
            .filter(|(_, called, _)| *called == method);
        let call = calls.next().unwrap_or_else(|| panic!("no {method}"));
        assert!(calls.next().is_none(), "{method} once");
        call.0
    };
    let preview = sent(&mut rx, "conversations.preview");
    let reply = json!({"source":"codex · User","destination":"claude · Work","digest":"checked",
        "text":"history","tokens":4,"available":2000,"spent":0,"warning":true,"truncated":true,
        "resume":false,"requiresAccess":true,"accessChecked":true,
        "access":["Target inherited · mode=bypassPermissions (elevated)"],
        "omissions":["Older history outside loaded window"],"sections":[]});
    d.app.0.receive_reply(preview, reply);
    settle(&mut d);
    quiet(&d, "sending");
    save(&mut d, "switch-sending");
    let submit = sent(&mut rx, "conversations.submit");
    let reason = format!("{}Mode: Bypass", arco_agent_api::TARGET_ACCESS_WIDER);
    d.app.0.reject_reply(submit, "bad_request".into(), reason);
    settle(&mut d);
    save(&mut d, "switch-refused");
    let shown = d.nodes().iter().any(|(_, node)| {
        node.label()
            .or(node.value())
            .is_some_and(|text| text.contains("Mode: Bypass"))
    });
    assert!(shown);
    assert_eq!(d.app.0.drafts[&id], "  继续上一步  ");
}

#[test]
fn selected_target_keeps_the_editor_clean_and_cancellation_restores_the_menu() {
    for (width, dark) in [(1152., false), (408., true)] {
        let (host, mut rx) = existing_picker(true);
        let mut app = host.app.0;
        app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
        let id = app.selected.clone();
        let target=serde_json::from_value(json!({"agentId":"claude","optionId":"model","model":"opus","label":"Opus","account":"Work","version":"fixture"})).unwrap();
        app.product
            .continuity
            .routes
            .insert(id.clone(), crate::completions::Selection::new(target));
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
        // The one beside Send stays, and the menu of the model has the same.
        let cancel: Vec<_> = (d.nodes().into_iter())
            .filter(|(_, n)| n.role() == Role::Button && n.label() == Some("取消切换"))
            .collect();
        assert_eq!(cancel.len(), 2);
        save(&mut d, &format!("composer-change-{width}"));
        let text = "  @Opus is not sent yet  ";
        d.app.0.drafts.insert(id.clone(), text.into());
        let area = |node: &cpui::accesskit::Node| {
            let bounds = node.bounds().unwrap();
            (bounds.x1 - bounds.x0) as i32
        };
        // The one in the menu names itself, the other is only a mark.
        let menu = cancel.iter().max_by_key(|(_, node)| area(node)).unwrap();
        d.click_at(crate::test_driver::center(&menu.1));
        settle(&mut d);
        assert_eq!(d.app.0.drafts[&id], text);
        assert!(!d.app.0.product.continuity.routes.contains_key(&id));
        d.app.0.drafts.insert(id.clone(), String::new());
        let target=serde_json::from_value(json!({"agentId":"claude","optionId":"model","model":"opus","label":"Opus","account":"Work","version":"fixture"})).unwrap();
        let selection = crate::completions::Selection::new(target);
        d.app
            .0
            .product
            .continuity
            .routes
            .insert(id.clone(), selection);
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
fn an_open_page_of_models_is_not_looked_through_for_every_frame() {
    let (mut d, mut rx) = existing_picker(true);
    d.click(Role::Button, "GPT-6.1-Sol High");
    settle(&mut d);
    d.click(Role::Button, "切换智能体");
    settle(&mut d);
    let request = rpcs(&mut rx)
        .into_iter()
        .find(|(_, method, _)| *method == "conversations.targets")
        .unwrap()
        .0;
    let row = |n: usize| {
        let agent = if n < 40 { "claude" } else { "codex" };
        json!({"agentId":agent,"account":null,"optionId":"model","model":format!("m{n}"),
            "label":format!("Model {n}"),"version":"fixture"})
    };
    let rows: Vec<_> = (0..100).map(row).collect();
    d.app.0.receive_reply(request, json!(rows));
    settle(&mut d);
    let looks = |d: &Driver<Page>| d.app.0.product.continuity.switch_menu.looks();
    assert_eq!(looks(&d), 0, "no page is open");
    d.click(Role::Button, "Claude Code");
    for _ in 0..30 {
        d.frame();
    }
    assert!(has(&d, Role::ListBoxOption, "Model 0"));
    assert!(!has(&d, Role::ListBoxOption, "Model 39"));
    assert!(!has(&d, Role::ListBoxOption, "Model 40"));
    assert_eq!(looks(&d), 100);
    d.key(Key::Up);
    settle(&mut d);
    assert!(has(&d, Role::ListBoxOption, "Model 39"));
    assert!(!has(&d, Role::ListBoxOption, "Model 0"));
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
    app.product
        .continuity
        .routes
        .insert(id.clone(), crate::completions::Selection::new(target));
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

/// While an answer is written the reader goes up into what the model before said, and stays there.
#[test]
fn new_output_leaves_a_reader_in_the_earlier_model_alone() {
    use arco_proto::{ContentBlock, Item, ItemKind, ThreadEvent};
    let message = |ordinal: u64, text: String| Item {
        id: format!("live-{ordinal}"),
        ordinal,
        ts: None,
        turn_id: None,
        kind: ItemKind::user(vec![ContentBlock::Text { text }]),
    };
    let (host, mut rx) = existing_picker(true);
    let mut d = driver(host.app.0, 1152., 800.);
    let app = &mut d.app.0;
    for n in 0..12 {
        app.timeline
            .set(message(n, format!("Live message {n}. ").repeat(20)));
    }
    app.has_more = false;
    app.request_past();
    let query = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.timeline")
        .unwrap()
        .0;
    let rows: Vec<_> = (0..30)
        .map(|n| {
            json!({"role": if n % 2 == 0 { "User" } else { "Assistant" },
                "text": format!("Earlier message {n}. ").repeat(20)})
        })
        .collect();
    app.receive_reply(
        query,
        json!({"root":"claude:first","revision":2,"first":0,"model":"Opus","next":null,
        "page":{"threadId":"claude:first","segment":1,"before":null,"rows":rows}}),
    );
    settle(&mut d);
    let shows = |d: &Driver<Page>, text: &str| {
        d.nodes()
            .iter()
            .any(|(_, n)| n.label().or(n.value()).is_some_and(|s| s.contains(text)))
    };
    d.ctx.input.pointer = Some((576., 200.));
    // Up through the live messages first, as a reader does, then into the earlier ones.
    for _ in 0..400 {
        d.ctx.input.scroll = -120.;
        d.frame();
    }
    settle(&mut d);
    let seq = d.app.0.seq + 1;
    d.app.0.event(
        seq,
        ThreadEvent::ItemAdded {
            item: message(12, "New output".into()),
        },
    );
    settle(&mut d);
    assert!(shows(&d, "Earlier message 0."), "the reader is thrown back");
}

/// The reader goes up to the top of a long conversation, where the page before is on its way.
#[test]
fn a_reader_at_the_top_stays_there_while_an_earlier_page_loads() {
    use arco_proto::{ContentBlock, Item, ItemKind, ThreadEvent};
    let message = |ordinal: u64, text: String| Item {
        id: format!("live-{ordinal}"),
        ordinal,
        ts: None,
        turn_id: None,
        kind: ItemKind::user(vec![ContentBlock::Text { text }]),
    };
    let seen = |d: &Driver<Page>| {
        let mut found: Vec<(u64, i64)> = d
            .nodes()
            .iter()
            .filter_map(|(_, n)| {
                let text = n.label().or(n.value())?;
                let at = text.find("Live message ")? + "Live message ".len();
                let row = text[at..].split('.').next()?.parse().ok()?;
                Some((row, n.bounds()?.y0.round() as i64))
            })
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    };
    let at_top = |step: f32| {
        let (host, rx) = existing_picker(true);
        let mut d = driver(host.app.0, 1152., 800.);
        let app = &mut d.app.0;
        app.timeline = Default::default();
        for n in 100..180 {
            let text = format!("Live message {n}. ").repeat(20);
            app.timeline.set(message(n, text));
        }
        app.has_more = true;
        app.history_before = Some(100);
        settle(&mut d);
        d.ctx.input.pointer = Some((576., 200.));
        // A little up, then at the speed of this run.
        for _ in 0..10 {
            d.ctx.input.scroll = -120.;
            d.frame();
        }
        for _ in 0..300 {
            d.ctx.input.scroll = step;
            d.frame();
        }
        settle(&mut d);
        (d, rx)
    };
    let (mut thrown, mut lost) = (Vec::new(), Vec::new());
    for step in [-120., -1200., -6000.] {
        let (mut d, _rx) = at_top(step);
        let before = seen(&d);
        let app = &mut d.app.0;
        let seq = app.seq + 1;
        let item = message(180, "New output".into());
        app.event(seq, ThreadEvent::ItemAdded { item });
        settle(&mut d);
        let after = seen(&d);
        let place = |rows: &[(u64, i64)]| rows.iter().find(|(row, _)| *row == 100).copied();
        if place(&before) != place(&after) {
            thrown.push(step);
        }
    }
    for step in [-120., -1200., -6000.] {
        let (mut d, _rx) = at_top(step);
        let before = seen(&d);
        let items: Vec<_> = (50..100)
            .map(|n| message(n, format!("Live message {n}. ").repeat(20)))
            .collect();
        let page = serde_json::from_value(json!({"items": items, "hasMore": true})).unwrap();
        let generation = d.app.0.generation;
        d.app.0.begin_history_earlier(generation, page);
        d.app.0.finish_history_for_test();
        settle(&mut d);
        let after = seen(&d);
        let place = |rows: &[(u64, i64)]| rows.iter().find(|(row, _)| *row == 100).copied();
        if place(&before) != place(&after) {
            lost.push(step);
        }
    }
    assert!(
        thrown.is_empty() && lost.is_empty(),
        "thrown back by new output at {thrown:?}, by the page at {lost:?}"
    );
}

/// The two models before the open session: 60 messages each, numbered from the first one on.
fn earlier_page(params: &Value) -> Value {
    const PAGE: u64 = 20;
    let segment = params["segment"].as_i64().unwrap_or(2);
    let start = (segment as u64 - 1) * 60;
    let end = params["before"].as_u64().unwrap_or(60);
    let from = end.saturating_sub(PAGE);
    let rows: Vec<_> = (from..end)
        .map(|n| {
            let role = if n % 2 == 0 { "User" } else { "Assistant" };
            let text = format!("Earlier message {}. ", start + n).repeat(12);
            json!({"role":role, "text":text})
        })
        .collect();
    let before = (from > 0).then_some(from);
    let next = if from > 0 {
        Some(segment)
    } else {
        Some(segment - 1).filter(|n| *n > 0)
    };
    let agent = if segment == 1 {
        "claude:first"
    } else {
        "codex-26ca00000000beef:second"
    };
    let model = if segment == 1 {
        "opus"
    } else {
        "gpt-6.3-astra"
    };
    json!({"root":"claude:first", "revision":2, "first":0, "model":model, "next":next,
        "page":{"threadId":agent, "segment":segment, "before":before, "rows":rows}})
}

fn live_message(ordinal: u64) -> arco_proto::Item {
    arco_proto::Item {
        id: format!("live-{ordinal}"),
        ordinal,
        ts: None,
        turn_id: None,
        kind: arco_proto::ItemKind::user(vec![arco_proto::ContentBlock::Text {
            text: format!("Live message {ordinal}. ").repeat(12),
        }]),
    }
}

/// A conversation that two models had before, with `live` messages of the third.
fn third_model(live: u64) -> (Window, Requests) {
    let (host, rx) = existing_picker(true);
    let mut app = host.app.0;
    let id = app.selected.clone();
    let mut thread = app.product.thread.clone().unwrap();
    thread.id.clone_from(&id);
    app.upsert(vec![thread]);
    app.timeline = Default::default();
    (0..live).for_each(|n| app.timeline.set(live_message(n)));
    (app.has_more, app.history_before) = (false, None);
    app.product
        .continuity
        .logical
        .apply(arco_proto::conversation::Binding {
            root: "claude:first".into(),
            active: id.clone(),
            revision: 1,
            members: vec![
                "claude:first".into(),
                "codex-26ca00000000beef:second".into(),
                id,
            ],
        });
    app.request_past();
    (driver(app, 1152., 800.), rx)
}

/// Answers what was asked about earlier messages, and says how often that was.
fn answer_earlier(d: &mut Window, rx: &mut Requests) -> usize {
    let asked = rpcs(rx).into_iter();
    let asked: Vec<_> = asked
        .filter(|(_, method, _)| *method == "conversations.timeline")
        .collect();
    for (id, _, params) in &asked {
        d.app.0.receive_reply(*id, earlier_page(params));
    }
    asked.len()
}

/// The messages in view and where they stand.
fn in_view(d: &Window) -> Vec<(String, i64)> {
    let nodes = d.nodes();
    let shown = nodes.iter().filter_map(|(_, node)| {
        let text = node.label().or(node.value())?;
        let at = text
            .find("Earlier message ")
            .or(text.find("Live message "))?;
        let name = text[at..].split('.').next()?.to_owned();
        Some((name, node.bounds()?.y0.round() as i64))
    });
    let mut shown: Vec<_> = shown.collect();
    shown.sort_by_key(|(_, y)| *y);
    shown.dedup();
    shown
}

/// Whether every message that was in view is where it was.
#[track_caller]
fn assert_still(d: &Window, before: &[(String, i64)], what: &str) {
    let now = in_view(d);
    let here = |(name, y): &(String, i64)| {
        let mut now = now.iter();
        now.any(|(other, at)| other == name && (at - y).abs() <= 1)
    };
    let shown = before.iter().filter(|(_, y)| (0..700).contains(y));
    let gone: Vec<_> = shown.filter(|row| !here(row)).collect();
    assert!(
        gone.is_empty() && before.len() > 2,
        "{what}: {gone:?} went, now {now:?}"
    );
}

fn shows_text(d: &Window, text: &str) -> bool {
    let has = |s: Option<&str>| s.is_some_and(|s| s.contains(text));
    d.nodes()
        .iter()
        .any(|(_, node)| has(node.label()) || has(node.value()))
}

/// Scrolls up until a message shows, with answers on the way.
fn scroll_to(d: &mut Window, rx: &mut Requests, text: &str) {
    d.ctx.input.pointer = Some((576., 300.));
    for _ in 0..800 {
        if shows_text(d, text) {
            settle(d);
            return;
        }
        d.ctx.input.scroll = -120.;
        d.frame();
        answer_earlier(d, rx);
    }
    panic!("{text} never shows: {:?}", in_view(d));
}

fn answer_open(d: &mut Window, items: Vec<arco_proto::Item>, has_more: bool) {
    let app = &mut d.app.0;
    let open = arco_proto::rpc::ThreadOpenResult {
        thread: app.product.thread.clone().unwrap(),
        items,
        has_more,
        seq: app.seq + 50,
        options: vec![],
        commands: vec![],
        usage: Default::default(),
        queue: vec![],
        pending_requests: vec![],
    };
    app.update_model(crate::backend::Update::opened(app.generation, open));
    app.finish_history_for_test();
}

#[test]
fn a_reader_of_an_earlier_model_stays_while_all_around_them_is_read_again() {
    use arco_proto::{ThreadEvent, rpc::ServerEvent};
    let (mut d, mut rx) = third_model(12);
    settle(&mut d);
    answer_earlier(&mut d, &mut rx);
    scroll_to(&mut d, &mut rx, "Earlier message 88.");
    let before = in_view(&d);
    assert!(before.len() > 2, "{before:?}");
    let still = |d: &mut Window, what: &str| {
        d.frame();
        assert_still(d, &before, &format!("first frame: {what}"));
        settle(d);
        assert_still(d, &before, what);
    };

    let seq = d.app.0.seq + 1;
    d.app.0.event(
        seq,
        ThreadEvent::ItemAdded {
            item: live_message(12),
        },
    );
    still(&mut d, "new output");

    d.app
        .0
        .update_model(crate::backend::Update::event(ServerEvent::AppResync {}));
    assert!(d.app.0.opening);
    still(&mut d, "while it is read again");
    answer_open(&mut d, (3..14).map(live_message).collect(), true);
    assert_eq!(
        d.app.0.timeline.item_count(),
        14,
        "what reaches further back stays"
    );
    assert!(!d.app.0.has_more);
    still(&mut d, "read again");

    d.app.0.reopen();
    answer_open(&mut d, (200..230).map(live_message).collect(), true);
    assert!(d.app.0.has_more);
    still(&mut d, "a page that does not reach what was here");

    d.app.0.product.settings_page = Some("general".into());
    settle(&mut d);
    d.app.0.settings_back();
    settle(&mut d);
    assert_still(&d, &before, "back from the settings");
}

#[test]
fn a_reader_of_an_earlier_model_finds_their_place_after_another_conversation() {
    for (live, cold) in [(12, false), (700, false), (12, true)] {
        let (mut d, mut rx) = third_model(live);
        settle(&mut d);
        answer_earlier(&mut d, &mut rx);
        scroll_to(&mut d, &mut rx, "Earlier message 100.");
        let before = in_view(&d);
        let id = d.app.0.selected.clone();
        let mut other = d.app.0.product.thread.clone().unwrap();
        other.id = "codex:other".into();
        d.app.0.upsert(vec![other]);
        d.app.0.open("codex:other".into());
        answer_open(&mut d, vec![], false);
        settle(&mut d);
        assert!(!shows_text(&d, "Earlier message"));
        if cold {
            d.app.0.recent.clear();
        }
        d.app.0.open(id);
        // There is no core here that would say that it has earlier sessions.
        if cold {
            d.app.0.request_past();
        }
        if d.app.0.opening {
            answer_open(&mut d, (0..live).map(live_message).collect(), false);
        }
        for _ in 0..4 {
            settle(&mut d);
            answer_earlier(&mut d, &mut rx);
        }
        settle(&mut d);
        assert_still(&d, &before, &format!("{live} messages, cold: {cold}"));
    }
}

/// The conversation as the window draws it: each frame first takes what has arrived.
struct Arriving(Conversation);
impl App for Arriving {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.take_arrivals(ui);
        self.0.render(ui);
    }
}

/// A conversation whose earlier model gave one answer with 2,000 lines of code.
fn long_answer() -> (Window, Requests) {
    let (mut d, mut rx) = third_model(12);
    let asked = rpcs(&mut rx).into_iter();
    let mut asked = asked.filter(|(_, method, _)| *method == "conversations.timeline");
    let code: String = (0..2000)
        .map(|n| format!("Earlier message {n}.\n"))
        .collect();
    let answer = ["```text\n", &code, "```"].concat();
    let page = json!({"root":"claude:first", "revision":2, "first":0, "model":"opus", "next":null,
        "page":{"threadId":"claude:first", "segment":1, "before":null, "rows":[
            {"role":"User", "text":"Show the file"}, {"role":"Assistant", "text":answer}]}});
    d.app.0.receive_reply(asked.next().unwrap().0, page);
    assert_eq!(d.app.0.product.continuity.past.len(), 0, "a worker has it");
    // The window's own frames hand it to the worker and take it back once that wakes them.
    let (woken, wakes) = std::sync::mpsc::channel();
    d.ctx.set_waker(cpui::Waker::new(move || {
        let _ = woken.send(());
    }));
    let mut window = Arriving(std::mem::take(&mut d.app.0));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut awake = false;
    loop {
        d.ctx.frame(&mut d.r, &mut window);
        if window.0.product.continuity.past.len() > 0 {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        // A busy pool wakes nobody: the window looks again after a pause then.
        let pause = std::time::Duration::from_millis(8);
        awake |= wakes.recv_timeout(pause).is_ok();
    }
    // The page can be taken just before the wake that announces it.
    let left = deadline.saturating_duration_since(std::time::Instant::now());
    assert!(
        awake || wakes.recv_timeout(left).is_ok(),
        "the worker wakes the window"
    );
    d.app.0 = window.0;
    settle(&mut d);
    (d, rx)
}

#[test]
fn a_long_answer_of_an_earlier_model_is_drawn_only_where_it_shows() {
    let (mut d, mut rx) = long_answer();
    // The question, the code, and the top and the end of its card.
    assert_eq!(d.app.0.product.continuity.past.lines(), 2003);
    scroll_to(&mut d, &mut rx, "Earlier message 1000.");
    let before = in_view(&d);
    assert!((3..200).contains(&before.len()), "{} lines", before.len());
    let place = d.app.0.bookmarks[&d.app.0.selected];
    assert!(place.is_past() && place.above < 100., "{place:?}");

    // New output leaves the reader where they are, and so does another conversation.
    let seq = d.app.0.seq + 1;
    let item = live_message(12);
    d.app
        .0
        .event(seq, arco_proto::ThreadEvent::ItemAdded { item });
    settle(&mut d);
    assert_still(&d, &before, "new output");
    let id = d.app.0.selected.clone();
    let mut other = d.app.0.product.thread.clone().unwrap();
    other.id = "codex:other".into();
    d.app.0.upsert(vec![other]);
    d.app.0.open("codex:other".into());
    answer_open(&mut d, vec![], false);
    settle(&mut d);
    assert!(!shows_text(&d, "Earlier message"));
    d.app.0.open(id);
    assert_eq!(d.app.0.product.continuity.past.lines(), 2003, "it was kept");
    if d.app.0.opening {
        answer_open(&mut d, (0..13).map(live_message).collect(), false);
    }
    for _ in 0..3 {
        settle(&mut d);
    }
    assert_still(&d, &before, "back from another conversation");
}

#[test]
fn a_selection_in_a_long_answer_stays_while_it_is_out_of_view() {
    let (mut d, mut rx) = long_answer();
    // Up to some lines before those that are selected, so that all of them are in full view.
    scroll_to(&mut d, &mut rx, "Earlier message 990.");
    let bounds = |d: &Window, text: &str| {
        let found = |(_, node): &(_, cpui::accesskit::Node)| node.value() == Some(text);
        let node = d.nodes().into_iter().find(found);
        node.unwrap_or_else(|| panic!("no {text}"))
            .1
            .bounds()
            .unwrap()
    };
    let first = bounds(&d, "Earlier message 1001.");
    let last = bounds(&d, "Earlier message 1003.");
    let middle = |b: cpui::accesskit::Rect| ((b.y0 + b.y1) / 2.) as f32;
    d.ctx.input.pointer = Some((first.x0 as f32 + 0.1, middle(first)));
    (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
    d.frame();
    d.ctx.input.pointer = Some((last.x1 as f32 - 0.1, middle(last)));
    d.frame();
    (d.ctx.input.released, d.ctx.input.down) = (true, false);
    d.frame();
    for _ in 0..20 {
        d.ctx.input.scroll = -400.;
        d.frame();
    }
    settle(&mut d);
    assert!(!shows_text(&d, "Earlier message 1001."));
    assert!(shows_text(&d, "Earlier message "));
    d.ctx.input.keys.push(Key::Copy);
    let copied = d.frame().clipboard.or_else(|| d.frame().clipboard);
    let expected = "Earlier message 1001.\nEarlier message 1002.\nEarlier message 1003";
    let copied = copied.expect("the lines are copied from the answer");
    assert!(copied.starts_with(expected), "{copied}");
}

#[test]
fn every_way_to_scroll_goes_up_to_the_first_message() {
    #[derive(Clone, Copy, Debug)]
    enum Way {
        Wheel(f32),
        Glide,
    }
    // The last one is as fast as the scroll bar can be dragged.
    for way in [
        Way::Wheel(120.),
        Way::Glide,
        Way::Wheel(1200.),
        Way::Wheel(6000.),
    ] {
        let (mut d, mut rx) = third_model(12);
        settle(&mut d);
        answer_earlier(&mut d, &mut rx);
        settle(&mut d);
        d.ctx.input.pointer = Some((576., 300.));
        let mut waited = 0;
        for turn in 0..1500 {
            if shows_text(&d, "Earlier message 0.") {
                break;
            }
            match way {
                Way::Wheel(by) => d.ctx.input.scroll = -by,
                Way::Glide => {
                    d.ctx.input.scroll = -200. * 0.9f32.powi(turn % 30);
                    d.ctx.input.touch_scroll = true;
                }
            }
            d.frame();
            // An answer takes a moment, and moves nothing.
            waited += 1;
            if waited % 5 == 0 {
                settle(&mut d);
                let before = in_view(&d);
                if answer_earlier(&mut d, &mut rx) > 0 {
                    settle(&mut d);
                    assert_still(&d, &before, &format!("{way:?}"));
                }
            } else {
                answer_earlier(&mut d, &mut rx);
            }
        }
        settle(&mut d);
        assert!(
            shows_text(&d, "Earlier message 0."),
            "{way:?}: {:?}",
            in_view(&d)
        );
        assert!(shows_text(&d, "Claude Code · Claude Opus"), "{way:?}");
        assert!(!shows_text(&d, "26ca"), "no IDs");
    }
}

#[test]
fn the_top_says_that_earlier_messages_load_and_why_they_did_not() {
    let (mut d, mut rx) = third_model(3);
    // The third model is at work.
    let mut thread = d.app.0.product.thread.clone().unwrap();
    thread.status = arco_proto::ThreadStatus::Running;
    d.app.0.upsert(vec![thread]);
    settle(&mut d);
    assert!(shows_text(&d, "正在加载更早的消息"));
    answer_earlier(&mut d, &mut rx);
    scroll_to(&mut d, &mut rx, "Earlier message 110.");
    for _ in 0..200 {
        d.ctx.input.scroll = -400.;
        d.frame();
    }
    settle(&mut d);
    assert!(shows_text(&d, "正在加载更早的消息"), "{:?}", in_view(&d));
    save(&mut d, "earlier-messages-load");
    let (id, ..) = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.timeline")
        .unwrap();
    let before = in_view(&d);
    d.app.0.reject_reply(
        id,
        "internal".into(),
        "The history file could not be read".into(),
    );
    settle(&mut d);
    assert!(shows_text(
        &d,
        "更早的消息没有加载出来 · The history file could not be read"
    ));
    assert_still(&d, &before, "at the top");
    save(&mut d, "earlier-messages-failed");
    for _ in 0..20 {
        d.ctx.input.scroll = -400.;
        d.frame();
    }
    assert_eq!(
        answer_earlier(&mut d, &mut rx),
        0,
        "only the reader tries again"
    );
    d.click(Role::Button, "重试");
    settle(&mut d);
    assert_eq!(answer_earlier(&mut d, &mut rx), 1);
    settle(&mut d);
    assert_still(&d, &before, "at the top");
    scroll_to(&mut d, &mut rx, "Earlier message 0.");
    for _ in 0..60 {
        d.ctx.input.scroll = -400.;
        d.frame();
    }
    settle(&mut d);
    save(&mut d, "earlier-messages-top");
}

/// The way back to where the reader was leads through a page that does not load.
#[test]
fn a_failed_page_on_the_way_back_waits_for_the_reader() {
    use crate::backend::{Command, Update};
    let asked = |rx: &mut Requests| {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter(|command| matches!(command, Command::Earlier(..)))
            .count()
    };
    let (host, mut rx) = existing_picker(true);
    let mut d = driver(host.app.0, 1152., 800.);
    let app = &mut d.app.0;
    app.timeline = Default::default();
    (100..180).for_each(|n| app.timeline.set(live_message(n)));
    (app.has_more, app.history_before) = (true, Some(100));
    app.restore = Some(crate::reading::Place::item(50, 0, 0.));
    settle(&mut d);
    assert_eq!(asked(&mut rx), 1);
    let failed = Update::ThreadFailed(d.app.0.generation, "busy".into(), "Disk is busy".into());
    d.app.0.update_model(failed);
    for _ in 0..20 {
        d.frame();
    }
    assert_eq!(asked(&mut rx), 0, "it asks again and again");
    assert!(d.app.0.restore.is_some());
    d.app.0.earlier();
    assert_eq!(asked(&mut rx), 1);
    let items: Vec<_> = (40..100).map(live_message).collect();
    let page = serde_json::from_value(json!({"items": items, "hasMore": true})).unwrap();
    let generation = d.app.0.generation;
    d.app.0.begin_history_earlier(generation, page);
    d.app.0.finish_history_for_test();
    settle(&mut d);
    assert!(shows_text(&d, "Live message 50."), "{:?}", in_view(&d));

    // At the top it says why, and one press asks again.
    d.ctx.input.pointer = Some((576., 300.));
    let up = |d: &mut Window| {
        for _ in 0..60 {
            d.ctx.input.scroll = -400.;
            d.frame();
        }
        settle(d);
    };
    up(&mut d);
    assert_eq!(asked(&mut rx), 1);
    let failed = Update::ThreadFailed(d.app.0.generation, "busy".into(), "Disk is busy".into());
    d.app.0.update_model(failed);
    up(&mut d);
    assert_eq!(asked(&mut rx), 0, "only the reader asks again");
    assert!(shows_text(&d, "更早的消息没有加载出来 · Disk is busy"));
    d.click(Role::Button, "重试");
    settle(&mut d);
    assert_eq!(asked(&mut rx), 1);
}

#[test]
fn a_host_that_knows_no_earlier_messages_yet_is_asked_again() {
    let (mut d, mut rx) = third_model(3);
    for _ in 0..5 {
        let asked = rpcs(&mut rx);
        let asked = asked
            .into_iter()
            .find(|(_, m, _)| *m == "conversations.timeline");
        d.app
            .0
            .receive_reply(asked.expect("asked again").0, Value::Null);
        settle(&mut d);
        d.app.0.product.continuity.past.hurry_for_test();
        settle(&mut d);
    }
    assert!(shows_text(&d, "没有找到更早的消息"));
    d.click(Role::Button, "重试");
    settle(&mut d);
    assert_eq!(answer_earlier(&mut d, &mut rx), 1);
    settle(&mut d);
    assert!(!shows_text(&d, "没有找到更早的消息"));
    assert!(d.app.0.product.continuity.past.len() > 0);
}

#[test]
fn a_message_that_brought_history_along_says_who_said_what() {
    let (mut d, _rx) = third_model(0);
    let quote = |who: &str, kind: &str, text: &str| json!([who, kind, text]).to_string();
    let first = "codex-26ca00000000beef / gpt-6.3-astra";
    let lines = [
        quote(first, "User", "先看日志"),
        quote(first, "Assistant · unverified", "日志里有两处超时"),
    ];
    let head = arco_proto::conversation::HANDOFF_HEADER;
    let text = format!("{head}{}\n\n继续改", lines.join("\n"));
    let mut item = live_message(1);
    item.kind = arco_proto::ItemKind::user(vec![arco_proto::ContentBlock::Text { text }]);
    d.app.0.timeline.set(item);
    settle(&mut d);
    assert!(!shows_text(&d, "[\"codex"), "no JSON");
    assert!(shows_text(&d, "继续改"));
    let card = d.nodes().into_iter();
    let card = card
        .map(|(_, node)| node)
        .find(|node| node.label() == Some("已带上之前的对话"));
    d.click_node(&card.expect("the card"));
    settle(&mut d);
    assert!(shows_text(&d, "你：先看日志"));
    assert!(shows_text(&d, "Codex · GPT-6.3 Astra：日志里有两处超时"));
    d.click(Role::Button, "查看原文");
    settle(&mut d);
    assert!(shows_text(&d, &lines[1]));
}

#[test]
fn the_window_of_another_computer_asks_that_one_for_earlier_messages() {
    let (d, mut rx) = third_model(3);
    let home = tempfile::tempdir().unwrap();
    let mut app = d.app.0;
    let id = app.selected.clone();
    app.product.continuity.logical = Default::default();
    app.product.continuity.past = Default::default();
    let mut other = app.product.thread.clone().unwrap();
    other.id = "codex:other".into();
    app.upsert(vec![other]);
    let mut app = crate::Conversation::sample_computer("test", "Remote", home.path(), app);
    app.open("codex:other".into());
    rpcs(&mut rx);
    app.open(id.clone());
    let asked = rpcs(&mut rx).into_iter();
    let asked: Vec<_> = asked
        .filter(|(_, m, _)| *m == "conversations.timeline")
        .collect();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].2["threadId"], id.as_str());
    app.receive_reply(asked[0].0, earlier_page(&json!({})));
    assert_eq!(app.product.continuity.past.len(), 20);
}
