//! Teams: the role editor and route, the launch confirmation, a run's route and its acceptance.
//! Set `ARCO_SNAPSHOT_DIR` to keep the frames. They are drawn at 125% with long Chinese names.
use super::*;
use crate::workflows::Page;
use arco_proto::rpc::{WorkflowRun, WorkflowTemplate};
use cpui::accesskit::Role;

fn role(id: &str, title: &str, agent: Option<&str>, model: Option<&str>) -> serde_json::Value {
    json!({
        "id": id, "title": title, "kind": if agent.is_some() || id == "synthesis" { "agent" } else { "human" },
        "prompt": format!("{title}的职责"), "agentId": agent,
        "options": model.map_or(json!({}), |m| json!({"model": m})),
        "next": [], "sendBack": [], "sendBackLimit": if id == "accept" { 2 } else { 3 },
        "carryFeedback": true, "x": 0, "y": 0
    })
}

fn team() -> WorkflowTemplate {
    serde_json::from_value(json!({
        "id": "wf-team", "name": "支付重复扣款排查团队（含实现与验收）", "start": [], "steps": [], "updatedAt": 7,
        "team": {
            "coordinator": role("coordinator", "协调者", Some("claude"), Some("opus")),
            "specialists": [
                role("ledger", "交易与幂等性排查专员（支付网关）", Some("codex"), Some("gpt-6.3-astra")),
                role("tests", "测试专员", Some("codex"), Some("gpt-6.3-astra")),
                role("support", "客服与退款历史", Some("claude"), Some("opus")),
            ],
            "synthesis": role("synthesis", "汇总结论", None, None),
            "author": role("author", "作者", Some("codex"), Some("gpt-6.3-astra")),
            "verifier": role("verify", "验证", Some("codex"), Some("gpt-6.3-astra")),
            "reviewer": role("review", "独立评审", Some("claude"), Some("opus")),
            "acceptance": role("accept", "你的验收", None, None)
        }
    }))
    .unwrap()
}

fn with_team(theme: &str) -> Fixture {
    let mut app = fixture();
    app.0.product.prefs["theme"] = json!(theme);
    app.0.product.connected = true;
    app.0.product.catalogue.projects = vec![serde_json::from_value(json!({"path":"C:/Users/dev/payments","name":"payments","exists":true,"pinned":false,"hidden":false,"added":true,"threadCount":1,"lastActivityAt":1})).unwrap()];
    app.0.product.workflows.templates = vec![team()];
    app
}

fn labels(state: &Context, role: Role) -> Vec<String> {
    state
        .accessibility()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == role)
        .filter_map(|(_, node)| node.label().map(str::to_owned))
        .collect()
}

/// The rendered bounds of the route's button `label`.
fn bounds(state: &Context, label: &str) -> cpui::accesskit::Rect {
    state
        .accessibility()
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
        .and_then(|(_, node)| node.bounds())
        .unwrap_or_else(|| panic!("no bounds for {label}"))
}

fn labelled(state: &Context, prefix: &str) -> Vec<cpui::accesskit::Rect> {
    state
        .accessibility()
        .nodes
        .iter()
        .filter(|(_, node)| {
            node.label()
                .or(node.value())
                .is_some_and(|l| l.starts_with(prefix))
        })
        .filter_map(|(_, node)| node.bounds())
        .collect()
}

/// Every stage of the flow shares one spine, including on a maximized display.
fn assert_route_geometry(state: &Context, name: &str, implementation: bool) {
    let centre = |r: cpui::accesskit::Rect| (r.x0 + r.x1) / 2.;
    let axis = centre(bounds(state, "协调者"));
    let stacked: &[&str] = if implementation {
        &["作者", "验证", "独立评审", "你的验收"]
    } else {
        &["汇总结论"]
    };
    for title in stacked {
        let x = centre(bounds(state, title));
        assert!(
            (x - axis).abs() < 1.,
            "{name}: {title} centred at {x}, coordinator at {axis}"
        );
    }
    // Specialist rows share an indented branch inside the same stage column.
    let lead = bounds(state, "协调者");
    let mut previous = lead;
    let mut branch = None;
    for role in [
        "交易与幂等性排查专员（支付网关）",
        "测试专员",
        "客服与退款历史",
    ] {
        let rect = bounds(state, role);
        let inset = rect.x0 - lead.x0;
        assert!(
            (-1.0..=44.).contains(&inset) && rect.x1 <= lead.x1 + 1.0 && rect.x1 >= lead.x1 - 44.,
            "{name}: {role} {rect:?} outside lead {lead:?}"
        );
        assert!(
            rect.y0 >= previous.y1 - 0.5,
            "{name}: overlapping role rows"
        );
        let edge = *branch.get_or_insert(rect.x0);
        assert!(
            (edge - rect.x0).abs() < 1.,
            "{name}: inconsistent branch indentation"
        );
        previous = rect;
    }
    assert!(bounds(state, stacked[0]).y0 >= previous.y1 - 0.5);
    for title in stacked {
        let r = bounds(state, title);
        assert!(
            (r.x0 - lead.x0).abs() < 1. && (r.x1 - lead.x1).abs() < 1.,
            "{name}: {r:?} vs {lead:?}"
        );
    }
}

#[test]
fn team_model_effort_and_permissions_do_not_overlap_and_save_the_selected_level() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    let mut app = with_team("light");
    let (backend, mut commands) = Backend::recording();
    app.0.backend = Some(backend);
    let mut template = team();
    let roster = template.team.as_mut().unwrap();
    roster.coordinator.agent_id = Some("codex".into());
    roster.coordinator.options =
        std::collections::BTreeMap::from([("model".into(), "astra".into())]);
    roster.specialists.truncate(2);
    app.0.product.workflows.templates = vec![template];
    app.0.open_workflows(Page::Template(Some("wf-team".into())));
    app.0
        .product
        .workflows
        .editor
        .as_mut()
        .unwrap()
        .open_role_for_test("coordinator");
    app.0.product.workflows.editor.as_mut().unwrap().options_loaded("codex".into(),&json!({"options":[
        {"id":"model","name":"Model","category":"model","currentValue":"astra","choices":[{"name":"GPT-6.3-Astra","value":"astra"}]},
        {"id":"effort","name":"Effort","category":"thought_level","currentValue":"medium","choices":[{"name":"Medium","value":"medium"},{"name":"Xhigh","value":"xhigh"}]},
        {"id":"permissions","name":"Sandbox","category":"mode","currentValue":":read-only","choices":[{"name":"Read only","value":":read-only"}]},
        {"id":"approvalPolicy","name":"Approval","category":"mode","currentValue":"never","choices":[{"name":"Never","value":"never"}]}
    ]}));
    let mut d = Driver::with_size(app, 1650., 1020.);
    for _ in 0..4 {
        d.frame();
    }
    let mut prior: Option<cpui::accesskit::Rect> = None;
    for key in [
        "team.agent",
        "workflow.model",
        "workflow.effort",
        "composer.sandbox",
        "composer.approval",
    ] {
        let r = d.node(Role::ComboBox, assets::t(key)).bounds().unwrap();
        assert!(r.width() > 95. && r.x1 <= 1650., "{key}: {r:?}");
        if let Some(prev) = prior {
            assert!(
                prev.y1 <= r.y0 && (prev.x0 - r.x0).abs() <= 1.,
                "{key}: {prev:?} {r:?}"
            );
        }
        prior = Some(r);
    }
    d.click(Role::ComboBox, assets::t("workflow.effort"));
    d.frame();
    let choice = d
        .nodes()
        .into_iter()
        .find(|(_, n)| {
            n.role() == Role::ListBoxOption
                && n.label().is_some_and(|s| {
                    s.to_lowercase().contains("xhigh") || s.contains("极高") || s.contains("超高")
                })
        })
        .expect("xhigh")
        .1;
    d.click_node(&choice);
    let now = std::time::Instant::now();
    for tick in 1..=14 {
        d.ctx.input.time = Some(now + std::time::Duration::from_millis(30 * tick));
        d.frame();
    }
    save(&d.r, "team-role-effort");
    d.click(Role::Button, assets::t("common.save"));
    let saved = std::iter::from_fn(|| commands.try_recv().ok())
        .find_map(|cmd| match cmd {
            Command::Rpc(_, "workflows.saveTemplate", params) => Some(params),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        saved["template"]["team"]["coordinator"]["options"]["effort"],
        "xhigh"
    );
    assert!(saved["template"]["team"]["specialists"][0]["options"]["effort"].is_null());
}

fn with_magpie_team() -> Fixture {
    let mut app = with_team("light");
    app.0.product.agents.push(serde_json::from_value(json!({
        "id":"magpie","name":"Magpie","kind":"acp","installed":true,"auth":{"state":"ok","methods":[]},
        "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
    })).unwrap());
    app
}

#[test]
fn team_access_picker_saves_and_reopens_only_advertised_choices() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    assets::set_current(&json!({"language":"zh"}), false);
    for (agent, field, value, name, label) in [
        (
            "magpie",
            "mode",
            "full-access",
            "Workspace Access",
            assets::t("team.workspaceAccess"),
        ),
        (
            "magpie",
            "mode",
            "full-access",
            "Full Access",
            assets::t("team.fullAccess"),
        ),
        (
            "codex",
            "permissions",
            ":danger-full-access",
            "Full access",
            "Full access",
        ),
        (
            "codex",
            "sandbox",
            "danger-full-access",
            "Full access",
            "Full access",
        ),
    ] {
        let mut app = with_magpie_team();
        let (backend, mut commands) = Backend::recording();
        app.0.backend = Some(backend);
        let lead = &mut app.0.product.workflows.templates[0]
            .team
            .as_mut()
            .unwrap()
            .coordinator;
        lead.agent_id = Some(agent.into());
        lead.options.clear();
        let magpie = agent == "magpie";
        let title = assets::t(if magpie {
            "access.title"
        } else {
            "composer.sandbox"
        });
        let mut choices = vec![
            json!({"id":field,"name":"Permissions","category":"mode","currentValue":value,
            "choices":[{"value":value,"name":name,"danger":true,
            "description":if name == "Workspace Access" { Some("Edit project files. Ask before each PowerShell, desktop or MCP action.") } else { None }}]}),
        ];
        if !magpie {
            choices.push(json!({"id":"approvalPolicy","name":"Approval","category":"mode","currentValue":"on-request",
                "choices":[{"value":"never","name":"Never ask","danger":true},{"value":"on-request","name":"On request"}]}));
        }
        let open = |app: &mut Fixture| {
            app.0.open_workflows(Page::Template(Some("wf-team".into())));
            app.0
                .product
                .workflows
                .editor
                .as_mut()
                .unwrap()
                .open_role_for_test("coordinator");
            app.0
                .product
                .workflows
                .editor
                .as_mut()
                .unwrap()
                .options_loaded(agent.into(), &json!({"options":choices}));
        };
        open(&mut app);
        let mut d = Driver::with_size(app, 1440., 940.);
        let settle = |d: &mut Driver<Fixture>| {
            for _ in 0..6 {
                d.frame();
            }
        };
        settle(&mut d);
        assert_eq!(
            d.node(Role::ComboBox, title).value(),
            Some(assets::t("team.readDefault"))
        );
        d.click(Role::ComboBox, title);
        settle(&mut d);
        if name == "Workspace Access" {
            assert!(
                !labels(&d.ctx, Role::ListBoxOption)
                    .contains(&assets::t("team.fullAccess").to_owned())
            );
        }
        d.click(Role::ListBoxOption, label);
        settle(&mut d);
        if !magpie {
            d.click(Role::ComboBox, assets::t("composer.approval"));
            settle(&mut d);
            d.click(Role::ListBoxOption, "Never ask");
            settle(&mut d);
        }
        d.click(Role::Button, assets::t("common.save"));
        let (id, mut reply) = std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|cmd| match cmd {
                Command::Rpc(id, "workflows.saveTemplate", params) => Some((id, params)),
                _ => None,
            })
            .unwrap();
        let options = &reply["template"]["team"]["coordinator"]["options"];
        assert_eq!(options[field], value);
        if !magpie {
            assert_eq!(options["approvalPolicy"], "never");
        }
        reply["template"]["updatedAt"] = json!(8);
        d.app.0.receive_reply(id, reply);
        d.app.0.open_workflows(Page::Teams);
        open(&mut d.app);
        settle(&mut d);
        assert_eq!(d.node(Role::ComboBox, title).value(), Some(label));
        if !magpie {
            assert_eq!(
                d.node(Role::ComboBox, assets::t("composer.approval"))
                    .value(),
                Some("Never ask")
            );
        }
        if name == "Workspace Access" {
            assert!(!labelled(&d.ctx, assets::t("team.workspaceAccessHint")).is_empty());
            save(&d.r, "team-magpie-workspace-access");
        } else {
            save(&d.r, &format!("team-{agent}-{field}-full-access"));
        }
    }
}

#[test]
fn team_magpie_switch_prepares_only_the_selected_model_and_retries_with_its_scope() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    let mut app = with_magpie_team();
    let (backend, mut commands) = Backend::recording();
    app.0.backend = Some(backend);
    let lead = &mut app.0.product.workflows.templates[0]
        .team
        .as_mut()
        .unwrap()
        .coordinator;
    lead.agent_id = Some("magpie".into());
    lead.title = "技术负责人".into();
    lead.options = std::collections::BTreeMap::from([
        ("model".into(), "initial".into()),
        ("mode".into(), "auto".into()),
        ("effort".into(), "low".into()),
    ]);
    app.0.open_workflows(Page::Template(Some("wf-team".into())));
    app.0
        .product
        .workflows
        .editor
        .as_mut()
        .unwrap()
        .open_role_for_test("coordinator");
    let mut d = Driver::with_size(app, 1440., 940.);
    let mut next = || {
        std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|cmd| match cmd {
                Command::Rpc(id, "agents.options", params) if params["agentId"] == "magpie" => {
                    Some((id, params))
                }
                _ => None,
            })
            .unwrap()
    };
    let (id, params) = next();
    assert_eq!(params["prepare"], false);
    let model = |current: &str| {
        json!({"id":"model","name":"Model","category":"model","currentValue":current,
        "choices":[{"name":"Initial","value":"initial"},{"name":"claude/fable 5.2","value":"fable"},{"name":"Basic","value":"basic"}]})
    };
    d.app.0.receive_reply(id, json!({"options":[model("initial"),
        {"id":"effort","name":"Effort","category":"thought_level","currentValue":"low","choices":[{"value":"low","name":"Low"}]},
        {"id":"mode","name":"Permissions","category":"mode","currentValue":"auto",
         "choices":[{"value":"auto","name":"Ask every time"},{"value":"read-only","name":"Read only"}]}
    ]}));
    let settle = |d: &mut Driver<Fixture>| {
        for _ in 0..4 {
            d.frame();
        }
    };
    settle(&mut d);
    assert_eq!(
        d.node(Role::ComboBox, assets::t("access.title")).value(),
        Some(assets::t("access.ask"))
    );
    let select = |d: &mut Driver<Fixture>, key, value| {
        d.click(Role::ComboBox, assets::t(key));
        settle(d);
        d.click(Role::ListBoxOption, value);
        settle(d);
    };
    select(&mut d, "workflow.model", "claude/fable 5.2");
    let (id, request) = next();
    assert_eq!(request["selected"], json!({"model":"fable"}));
    assert_eq!(request["prepare"], true);
    assert!(!labels(&d.ctx, Role::ComboBox).contains(&assets::t("workflow.effort").to_owned()));
    d.app
        .0
        .receive_reply(id, json!({"needsSession":true,"options":[]}));
    settle(&mut d);
    assert!(!labels(&d.ctx, Role::Button).contains(&assets::t("common.retry").to_owned()));
    d.click(Role::Button, assets::t("composer.callLoad"));
    let (id, retry) = next();
    assert_eq!(retry, request);
    d.app.0.receive_reply(id, json!(null));
    settle(&mut d);
    save(&d.r, "team-magpie-failed");
    d.click(Role::Button, assets::t("common.retry"));
    let (id, retry) = next();
    assert_eq!(retry, request);
    d.app.0.receive_reply(id, json!({"options":[model("fable"),
        {"id":"thinking_level","name":"Effort","category":"thought_level","currentValue":"high","choices":[{"value":"high","name":"High"}]}
    ]}));
    settle(&mut d);
    select(&mut d, "workflow.effort", "High");
    // Keep the driver's clock monotonic through the next popup.
    for _ in 0..12 {
        d.frame();
    }
    save(&d.r, "team-magpie-effort");
    select(&mut d, "workflow.model", "Basic");
    let (id, request) = next();
    assert_eq!(request["selected"], json!({"model":"basic"}));
    d.app
        .0
        .receive_reply(id, json!({"options":[model("basic")]}));
    settle(&mut d);
    save(&d.r, "team-magpie-no-effort");
    assert!(!labelled(&d.ctx, assets::t("team.noEffort")).is_empty());
    d.click(Role::Button, assets::t("common.save"));
    let options = std::iter::from_fn(|| commands.try_recv().ok())
        .find_map(|cmd| match cmd {
            Command::Rpc(_, "workflows.saveTemplate", params) => {
                Some(params["template"]["team"]["coordinator"]["options"].clone())
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(options, json!({"model":"basic","mode":"auto"}));
}

#[test]
fn existing_chat_inherits_access_and_keeps_launch_settings_collapsed() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    let mut app = with_magpie_team();
    super::files::gallery_settings(&mut app.0);
    app.0.snapshot_ready = true;
    let cwd = "C:/demo/Atlas/isolated-worktree";
    app.0.product.thread.as_mut().unwrap().cwd = Some(cwd.into());
    let (backend, mut wire) = Backend::recording();
    app.0.backend = Some(backend);
    assert!(app.0.choose_workflow("wf-team"));
    let mut d = Driver::with_size(app, 1440., 1100.);
    let settle = |d: &mut Driver<Fixture>| {
        for _ in 0..4 {
            d.frame();
        }
    };
    settle(&mut d);
    let (id, p) = std::iter::from_fn(|| wire.try_recv().ok())
        .find_map(|c| match c {
            Command::Rpc(id, "workflows.previewTeam", p) => Some((id, p)),
            _ => None,
        })
        .expect("team preview");
    assert_eq!(p["cwd"], cwd);
    assert_eq!(p["policy"]["access"]["inherit"], d.app.0.selected);
    d.app.0.receive_reply(id,json!({
        "templateId":"wf-team","templateUpdatedAt":7,"cwd":cwd,"mode":"analysis","models":{},"policy":p["policy"],
        "effortPending":["coordinator"],"members":[{"roleId":"coordinator","role":"coordinator",
        "title":"方案设计专家","agentId":"magpie","options":{"model":"fable","thinking_level":"high","mode":"full-access"},
        "magpieFullAccess":true,"access":"writable","planNote":false,"needsConfirmation":false,"conditional":false}],
        "sendBackLimit":3,"acceptanceLimit":2,"token":"saved"
    }));
    settle(&mut d);
    assert!(!labels(&d.ctx, Role::ComboBox).contains(&assets::t("workflow.project").into()));
    assert!(!labels(&d.ctx, Role::Button).contains(&assets::t("composer.callLoad").into()));
    d.click(Role::MultilineTextInput, assets::t("team.task"));
    d.type_text("分析当前方案");
    settle(&mut d);
    let run = assets::t("workflow.run");
    assert!(
        !labels(&d.ctx, Role::CheckBox).contains(&assets::t("team.confirm").replace("{n}", "1"))
    );
    assert!(!labels(&d.ctx, Role::ComboBox).contains(&assets::t("team.collab").to_string()));
    save(&d.r, "team-existing-chat-ready");
    d.click(Role::Button, assets::t("team.launchSettings"));
    settle(&mut d);
    d.node(Role::ComboBox, assets::t("team.collab"));
    save(&d.r, "team-existing-chat-settings");
    assert!(!d.node(Role::Button, run).is_disabled());
    d.click(Role::Button, run);
    let mut starts = 0;
    while let Ok(cmd) = wire.try_recv() {
        match cmd {
            Command::Rpc(_, "workflows.start", p) => {
                starts += 1;
                assert_eq!(p["task"]["team"]["originThreadId"], d.app.0.selected);
                assert_eq!(p["task"]["team"]["includeOriginContext"], true);
                assert_eq!(p["cwd"], cwd);
                assert_eq!(p["task"]["team"]["acknowledged"], json!([]));
                assert_eq!(p["task"]["team"]["preview"], "saved");
            }
            Command::Rpc(_, "agents.options", _) => {
                panic!("launching a saved team must not fetch an option menu")
            }
            _ => {}
        }
    }
    assert_eq!(starts, 1);
}

#[test]
fn launch_prepares_the_pending_model_on_demand_and_rechecks_before_start() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    for saved in [false, true] {
        let mut app = with_magpie_team();
        let (backend, mut commands) = Backend::recording();
        app.0.backend = Some(backend);
        let lead = &mut app.0.product.workflows.templates[0]
            .team
            .as_mut()
            .unwrap()
            .coordinator;
        lead.agent_id = Some("magpie".into());
        lead.options.insert("model".into(), "fable".into());
        if saved {
            lead.options.insert("thinking_level".into(), "high".into());
        }
        let options = lead.options.clone();
        app.0.open_workflows(Page::Template(Some("wf-team".into())));
        let editor = app.0.product.workflows.editor.as_mut().unwrap();
        editor.team_for_test(false, true, "Check the change");
        editor.note_for_test("coordinator", "");
        let mut d = Driver::with_size(app, 1320., 1050.);
        let mut next = |method| {
            std::iter::from_fn(|| commands.try_recv().ok())
                .find_map(|cmd| match cmd {
                    Command::Rpc(id, m, params)
                        if m == method && (m != "agents.options" || params["prepare"] == true) =>
                    {
                        Some((id, params))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {method}"))
        };
        let settle = |d: &mut Driver<Fixture>| {
            for _ in 0..4 {
                d.frame();
            }
        };
        let (id, request) = next("workflows.previewTeam");
        let mut preview = json!({
            "templateId":"wf-team", "templateUpdatedAt":7, "cwd":request["cwd"],
            "mode":"analysis", "models":{}, "effortPending":["coordinator"],
            "members":[{"roleId":"coordinator","role":"coordinator","title":"Lead",
                "agentId":"magpie","options":options,"access":"read","planNote":false,
                "needsConfirmation":false,"conditional":false}],
            "sendBackLimit":3,"acceptanceLimit":2,"token":"before"
        });
        d.app.0.receive_reply(id, preview.clone());
        settle(&mut d);
        assert!(
            !d.node(Role::Button, assets::t("workflow.run"))
                .is_disabled()
        );
        if saved {
            save(&d.r, "team-saved-effort-ready");
            d.click(Role::Button, assets::t("workflow.run"));
            let (_, start) = next("workflows.start");
            assert_eq!(start["task"]["team"]["preview"], "before");
            continue;
        }
        assert!(labelled(&d.ctx, assets::t("team.noEffort")).is_empty());
        d.click(Role::Button, assets::t("composer.callLoad"));
        let (id, prepare) = next("agents.options");
        assert_eq!(prepare["agentId"], "magpie");
        assert_eq!(prepare["selected"], json!({"model":"fable"}));
        assert_eq!(prepare["cwd"], request["cwd"]);
        d.app.0.receive_reply(id, json!(null));
        settle(&mut d);
        d.click(Role::Button, assets::t("common.retry"));
        let (id, retry) = next("agents.options");
        assert_eq!(retry, prepare);
        let effort = json!({"id":"thinking_level","name":"Effort","category":"thought_level",
            "currentValue":"high","choices":[{"value":"high","name":"High"}]});
        d.app.0.receive_reply(id,json!({"options":[
            {"id":"model","name":"Model","category":"model","currentValue":"fable","choices":[]},
            effort
        ]}));
        settle(&mut d);
        let (id, recheck) = next("workflows.previewTeam");
        assert_eq!(recheck, request);
        assert!(
            d.node(Role::Button, assets::t("workflow.run"))
                .is_disabled()
        );
        preview["effortPending"] = json!(null);
        preview["effortOptions"] = json!({"coordinator":effort});
        preview["token"] = json!("after");
        d.app.0.receive_reply(id, preview);
        settle(&mut d);
        d.node(Role::ComboBox, assets::t("workflow.effort"));
        d.click(Role::Button, assets::t("workflow.run"));
        let (_, start) = next("workflows.start");
        assert_eq!(start["task"]["team"]["preview"], "after");
        assert!(start["task"]["team"]["policy"]["efforts"].is_null());
    }
}

#[test]
fn custom_team_adds_steps_and_launches_the_saved_graph_from_the_same_team() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    let mut app = with_magpie_team();
    let (backend, mut commands) = Backend::recording();
    app.0.backend = Some(backend);
    app.0.open_workflows(Page::Template(Some("wf-team".into())));
    app.0
        .product
        .workflows
        .editor
        .as_mut()
        .unwrap()
        .team_for_test(false, false, "Check the change");
    let mut d = Driver::with_size(app, 1440., 940.);
    let settle = |d: &mut Driver<Fixture>| {
        for _ in 0..4 {
            d.frame();
        }
    };
    settle(&mut d);
    d.click(Role::RadioButton, assets::t("team.custom"));
    settle(&mut d);
    assert!(
        d.node(Role::Button, assets::t("workflow.run"))
            .is_disabled()
    );
    save(&d.r, "team-custom-empty");
    let empty = all_text(&d.ctx);
    for label in ["team.route", "team.rolesTitle", "team.emptyCustom"] {
        assert!(empty.contains(assets::t(label)), "{label}");
    }
    assert!(!empty.contains(assets::t("workflow.starters")));
    d.click(Role::Button, assets::t("workflow.addAgentStep"));
    settle(&mut d);
    d.click(Role::Button, assets::t("workflow.addHumanStep"));
    settle(&mut d);
    save(&d.r, "team-custom-graph");
    let first = format!("{} 1", assets::t("workflow.agentStep"));
    d.click(Role::Button, &first);
    settle(&mut d);
    let opened = all_text(&d.ctx);
    for key in ["team.agent", "workflow.routing", "team.rolesTitle"] {
        assert!(opened.contains(assets::t(key)), "{key}");
    }
    assert!(!opened.contains(assets::t("workflow.graphHint")));
    save(&d.r, "team-custom-role");
    d.click(Role::RadioButton, assets::t("team.analysis"));
    settle(&mut d);
    d.node(Role::Button, "协调者");
    d.click(Role::RadioButton, assets::t("team.custom"));
    settle(&mut d);
    d.click(Role::Button, assets::t("workflow.run"));
    let mut next = |method| {
        std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|cmd| match cmd {
                Command::Rpc(id, m, params) if m == method => Some((id, params)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {method}"))
    };
    let (id, mut saved) = next("workflows.saveTemplate");
    let template = &mut saved["template"];
    assert_eq!(template["id"], "wf-team");
    assert_eq!(template["team"]["custom"], true);
    assert_eq!(template["team"]["customCoordination"], true);
    assert_eq!(template["team"]["coordinator"]["title"], "协调者");
    let steps = template["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["kind"], "agent");
    assert_eq!(steps[0]["agentId"], "magpie");
    assert_eq!(steps[0]["next"][0], steps[1]["id"]);
    assert_eq!(steps[1]["kind"], "human");
    let members: Vec<_> = steps.iter().map(|s| json!({
        "roleId":s["id"],"role":"custom","title":s["title"],"agentId":s["agentId"],"options":{},
        "access":"read","planNote":false,"needsConfirmation":false,"conditional":false
    })).collect();
    template["updatedAt"] = json!(8);
    d.app.0.receive_reply(id, saved);
    settle(&mut d);
    let (id, params) = next("workflows.previewTeam");
    assert_eq!(params["mode"], "custom");
    assert_eq!(params["templateUpdatedAt"], 8);
    d.app.0.receive_reply(
        id,
        json!({"templateId":"wf-team","templateUpdatedAt":8,
        "cwd":params["cwd"],"mode":"custom","models":{},"members":members,
        "sendBackLimit":0,"acceptanceLimit":0,"token":"custom-token"}),
    );
    settle(&mut d);
    save(&d.r, "team-custom-launch");
    d.click(Role::Button, assets::t("workflow.run"));
    let (_, start) = next("workflows.start");
    assert_eq!(start["task"]["team"]["mode"], "custom");
    assert_eq!(start["task"]["team"]["preview"], "custom-token");
}

#[test]
fn team_editor_shows_the_whole_route_and_grouped_roles() {
    for (width, theme, implementation, name) in [
        (1440., "light", false, "team-editor-analysis"),
        (2280., "light", false, "team-editor-wide"),
        (1440., "dark", true, "team-editor-implementation-dark"),
        (720., "light", true, "team-editor-narrow"),
        (560., "dark", true, "team-editor-narrowest-dark"),
    ] {
        let mut app = with_team(theme);
        app.0.open_workflows(Page::Template(Some("wf-team".into())));
        app.0
            .product
            .workflows
            .editor
            .as_mut()
            .unwrap()
            .team_for_test(implementation, false, "");
        let (state, target) = render(&mut app, width, 900.);
        save(&target, name);
        let buttons = labels(&state, Role::Button);
        // Every stage of the route is a node, including those past the join.
        for title in ["协调者", "交易与幂等性排查专员（支付网关）", "测试专员"]
        {
            assert!(
                buttons.iter().any(|b| b == title),
                "{name}: {title} in {buttons:?}"
            );
        }
        let delivery: &[&str] = if implementation {
            &["作者", "验证", "独立评审", "你的验收"]
        } else {
            &["汇总结论"]
        };
        for title in delivery {
            assert!(buttons.iter().any(|b| b == title), "{name}: {title}");
        }
        // A team has no graph to connect: no step canvas handles.
        assert!(
            !buttons
                .iter()
                .any(|b| b.contains(assets::t("workflow.pickNext")))
        );
        assert_route_geometry(&state, name, implementation);
        // Nothing is cut off at the window's right edge, the roles' column included.
        let nodes = &state.accessibility().nodes;
        let window = nodes
            .iter()
            .filter_map(|(_, n)| n.bounds())
            .map(|b| b.x1)
            .fold(0., f64::max);
        let edge = nodes
            .iter()
            .find(|(_, n)| n.role() == Role::Window)
            .and_then(|(_, n)| n.bounds())
            .map_or(window, |b| b.x1);
        for (_, node) in nodes.iter().filter(|(_, n)| n.role() == Role::Button) {
            if let (Some(b), Some(label)) = (node.bounds(), node.label())
                && label.starts_with(assets::t("team.removeSpecialist"))
            {
                assert!(
                    b.x1 <= edge + 0.5,
                    "{name}: {label} ends at {} past {edge}",
                    b.x1
                );
            }
        }
    }
}

#[test]
fn a_route_click_brings_its_role_into_view_and_frames_hold_at_125_percent() {
    use crate::test_driver::Driver;
    for (width, zoom, name) in [
        (560., 1.1, "team-editor-locate-narrow"),
        (1180., 1.25, "team-editor-locate-zoom125"),
    ] {
        let mut app = with_team("light");
        app.0.product.prefs["uiZoom"] = json!(zoom);
        app.0.open_workflows(Page::Template(Some("wf-team".into())));
        let editor = app.0.product.workflows.editor.as_mut().unwrap();
        editor.team_for_test(true, false, "");
        let mut d = Driver::with_size(app, width, 900.);
        for _ in 0..3 {
            d.frame();
        }
        // The review's card is far below the route when narrow. A click on its node shows it
        // and puts the focus on its name.
        d.click(Role::Button, "独立评审");
        for _ in 0..4 {
            d.frame();
        }
        save(&d.r, name);
        let tree = d.ctx.accessibility();
        let focused = tree
            .nodes
            .iter()
            .find(|(id, _)| *id == tree.focus)
            .map(|(_, n)| n)
            .expect("a focused node");
        assert_eq!(focused.value(), Some("独立评审"), "{name}");
        let b = focused.bounds().expect("bounds");
        let height = 900. / zoom;
        assert!(b.y0 >= 0. && b.y1 <= height, "{name}: {b:?} in {height}");
        assert_inside(&d.ctx, &d.app, width, name, &["独立评审"]);
    }
    // The acceptance at 125%: its decision stays in view below the reports.
    let mut app = with_team("light");
    app.0.product.prefs["uiZoom"] = json!(1.25);
    app.0.workflow_updated(accepting_run());
    app.0.open_workflows(Page::Run("run-team".into()));
    let (state, target) = render(&mut app, 1180., 900.);
    let name = "team-run-acceptance-zoom125";
    save(&target, name);
    let approve = assets::t("team.acceptReport");
    assert_inside(
        &state,
        &app,
        1180.,
        name,
        &[approve, assets::t("workflow.sendBack")],
    );
    let b = bounds(&state, approve);
    assert!(b.y1 <= 900. / 1.25, "{name}: {b:?}");
}

#[test]
fn team_launch_override_is_repreviewed_and_only_sent_after_confirmation() {
    launch_at(None, "-effort");
}

#[test]
fn team_launch_confirms_the_host_preview_before_it_runs() {
    launch_at(None, "");
    // At the app's own 125% the card scrolls below the caption buttons and Run stays in view.
    launch_at(Some(1.25), "-zoom125");
    launch_at(Some(1.25), "-fixed14");
}

#[test]
fn consultation_picker_keeps_all_four_routes_and_requires_two_analysis_specialists() {
    use crate::test_driver::Driver;
    for eligible in [0, 1, 2] {
        let mut app = with_team("light");
        let team = app.0.product.workflows.templates[0].team.as_mut().unwrap();
        team.specialist_modes = Some(
            team.specialists
                .iter()
                .skip(eligible)
                .map(|s| {
                    (
                        s.id.clone(),
                        arco_proto::rpc::WorkflowTeamMode::Implementation,
                    )
                })
                .collect(),
        );
        app.0.open_workflows(Page::Template(Some("wf-team".into())));
        app.0
            .product
            .workflows
            .editor
            .as_mut()
            .unwrap()
            .team_for_test(false, true, "Review this");
        let mut d = Driver::with_size(app, 1280., 960.);
        for _ in 0..4 {
            d.frame();
        }
        d.click(Role::ComboBox, assets::t("team.collab"));
        for _ in 0..5 {
            d.frame();
        }
        save(&d.r, &format!("team-consult-{eligible}"));
        assert!(
            !d.node(Role::ListBoxOption, assets::t("team.adaptive"))
                .is_disabled()
        );
        for id in ["team.delegate", "team.parallel_review"] {
            assert_eq!(
                d.node(Role::ListBoxOption, assets::t(id)).is_disabled(),
                eligible == 0
            );
        }
        let key = if eligible < 2 {
            "team.consultMinimum"
        } else {
            "team.consult"
        };
        let label = assets::t(key);
        assert_eq!(
            d.node(Role::ListBoxOption, label).is_disabled(),
            eligible < 2
        );
        if eligible == 2 {
            d.click(Role::ListBoxOption, label);
            for _ in 0..4 {
                d.frame();
            }
            assert_eq!(
                d.node(Role::ComboBox, assets::t("team.collab")).value(),
                Some(label)
            );
        }
    }
}

#[test]
fn team_preview_keeps_one_in_flight_and_sends_only_the_last_edit() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    let mut app = with_team("light");
    let (backend, mut commands) = Backend::recording();
    app.0.backend = Some(backend);
    app.0.open_workflows(Page::Template(Some("wf-team".into())));
    app.0
        .product
        .workflows
        .editor
        .as_mut()
        .unwrap()
        .team_for_test(true, true, "task");
    let mut d = Driver::with_size(app, 1180., 900.);
    let mut next = || {
        std::iter::from_fn(|| commands.try_recv().ok()).find_map(|cmd| match cmd {
            Command::Rpc(id, "workflows.previewTeam", value) => Some((id, value)),
            _ => None,
        })
    };
    let first = next().unwrap().0;
    for i in 2..=6 {
        d.app
            .0
            .product
            .workflows
            .editor
            .as_mut()
            .unwrap()
            .fixed_reviews_for_test(i);
        d.frame();
        assert!(next().is_none());
    }
    std::thread::sleep(std::time::Duration::from_millis(240));
    d.frame();
    assert!(next().is_none());
    d.app.0.receive_reply(first, json!({"stale":true}));
    d.frame();
    assert_eq!(next().unwrap().1["policy"]["review"]["fixed"], 6);
    d.frame();
    assert!(next().is_none());
}

#[cfg(windows)]
#[test]
fn update_reminder_dismissal_is_versioned_and_manual_checks_stay_available() {
    use crate::test_driver::Driver;
    let mut app = with_team("light");
    app.0.product.prefs["language"] = json!("zh");
    app.0.product.updates.status = json!({"available":true,"latestVersion":"1.2.0"});
    let mut d = Driver::with_size(app, 1180., 820.);
    d.frame();
    let pill =
        |v: &str| assets::t("update.available").replace("{version}", v.trim_start_matches('v'));
    d.node(Role::Button, &pill("v1.2.0"));
    save(&d.r, "desktop-update-reminder");
    for (theme, width, name) in [("dark", 264, "dark"), ("light", 200, "narrow")] {
        let mut sample = with_team(theme);
        sample.0.product.prefs["sidebarWidth"] = json!(width);
        sample.0.product.prefs["language"] = json!("zh");
        sample.0.product.updates.status = json!({"available":true,"latestVersion":"1.2.0"});
        let mut view = Driver::with_size(sample, 1060., 740.);
        view.frame();
        let card = bounds(&view.ctx, &pill("v1.2.0"));
        let close = bounds(&view.ctx, assets::t("update.dismissVersion"));
        // The action row exposes a single accessible name for both visible lines.
        assert!(
            labels(&view.ctx, Role::Button)
                .iter()
                .any(|s| s.contains("新版本") && s.contains("v1.2.0"))
        );
        assert!(card.height() >= 36. && card.width() >= 124.);
        assert!(card.x1 <= close.x0 + 1. && card.y0 <= close.y0 && card.y1 >= close.y1);
        save(&view.r, &format!("desktop-update-{name}"));
    }
    d.click(Role::Button, assets::t("update.dismissVersion"));
    d.frame();
    assert_eq!(d.app.0.product.prefs["dismissedDesktopUpdate"], "1.2.0");
    assert!(!labels(&d.ctx, Role::Button).contains(&pill("v1.2.0")));
    d.app.0.product.updates.status["latestVersion"] = json!("1.3.0");
    d.frame();
    d.click(Role::Button, &pill("v1.3.0"));
    d.frame();
    assert_eq!(d.app.0.product.settings_page.as_deref(), Some("about"));
    d.click(Role::Switch, assets::t("update.reminders"));
    d.frame();
    assert_eq!(d.app.0.product.prefs["desktopUpdateReminders"], false);
    save(&d.r, "desktop-update-settings");
    d.click(Role::Button, assets::t("update.check"));
    assert!(d.app.0.product.updates.checking);
    d.app.0.product.settings_page = None;
    d.app.0.product.updates.status["latestVersion"] = json!("1.4.0");
    d.frame();
    assert!(!labels(&d.ctx, Role::Button).contains(&pill("v1.4.0")));
}

fn launch_at(zoom: Option<f64>, suffix: &str) {
    let fixed = suffix == "-fixed14";
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    let mut app = with_team("light");
    if let Some(zoom) = zoom {
        app.0.product.prefs["uiZoom"] = json!(zoom);
    }
    let (backend, mut commands) = Backend::recording();
    app.0.backend = Some(backend);
    app.0.open_workflows(Page::Template(Some("wf-team".into())));
    app.0
        .product
        .workflows
        .editor
        .as_mut()
        .unwrap()
        .team_for_test(true, true, "修复网关超时后重复扣款，并补上回归测试");
    {
        let editor = app.0.product.workflows.editor.as_mut().unwrap();
        // Each note goes to its own role only. A role this mode hides, the human acceptance and
        if fixed {
            editor.fixed_reviews_for_test(14);
        }
        // an unknown ID receive nothing, whatever was typed for them.
        editor.note_for_test("ledger", "重点查网关重试");
        editor.note_for_test("synthesis", "分析模式才有的角色");
        editor.note_for_test("accept", "人工步骤");
        editor.note_for_test("ghost", "不存在");
        editor.note_for_test("tests", "   ");
        // A note written before the role went to another agent is not given to the new one.
        editor.note_for_test("coordinator", "只看账本");
        editor.note_agent_for_test("coordinator", "previous-agent");
    }
    let mut d = Driver::with_size(app, 1180., 900.);
    for _ in 0..3 {
        d.frame();
    }
    let mut preview = None;
    while let Ok(cmd) = commands.try_recv() {
        if let Command::Rpc(id, "workflows.previewTeam", params) = cmd {
            assert_eq!(params["mode"], "implementation");
            assert_eq!(params["templateUpdatedAt"], 7);
            if fixed {
                assert_eq!(params["policy"]["review"]["fixed"], 14);
            }
            preview = Some(id);
        }
    }
    let id = preview.expect("the card asks the host for the effective roster");
    let member = |id: &str,
                  title: &str,
                  role: &str,
                  agent: Option<&str>,
                  access: &str,
                  confirm: bool,
                  plan: bool| {
        json!({
            "roleId": id, "role": role, "title": title, "agentId": agent,
            "account": agent.map(|_| "dev@example.com"), "options": {"model": if agent == Some("claude") { "opus" } else { "gpt-6.3-astra" }},
            "access": access, "planNote": plan, "needsConfirmation": confirm, "conditional": role == "specialist"
        })
    };
    let mut payload = json!({
        "templateId": "wf-team", "templateUpdatedAt": 7, "cwd": "C:/Users/dev/payments", "mode": "implementation", "models": {},
        "members": [
            member("coordinator", "协调者", "coordinator", Some("claude"), "asks", true, true),
            member("ledger", "交易与幂等性排查专员（支付网关）", "specialist", Some("codex"), "read", false, false),
            member("tests", "测试专员", "specialist", Some("codex"), "read", false, false),
            member("support", "客服与退款历史", "specialist", Some("claude"), "asks", true, true),
            member("author", "作者", "author", Some("codex"), "writable", true, false),
            member("verify", "验证", "verifier", Some("codex"), "writable", true, false),
            member("review", "独立评审", "reviewer", Some("claude"), "asks", true, true),
            member("accept", "你的验收", "acceptance", None, "read", false, false)
        ],
        "sendBackLimit": 3, "acceptanceLimit": 2, "token": "preview-token",
        "policy": if fixed {json!({"review":{"fixed":14},"route":"adaptive"})} else {json!(null)}
    });
    if suffix == "-effort" {
        payload["effortOptions"] = json!({"coordinator":{"id":"effort","name":"Effort","category":"thought_level","currentValue":"medium","choices":[
            {"name":"Medium","value":"medium"},{"name":"High","value":"high"}]}});
    }
    d.app.0.receive_reply(id, payload.clone());
    if suffix == "-effort" {
        for _ in 0..4 {
            d.frame();
        }
        d.click(Role::ComboBox, assets::t("workflow.effort"));
        d.frame();
        d.click(Role::ListBoxOption, "High");
        d.frame();
        std::thread::sleep(std::time::Duration::from_millis(245));
        d.frame();
        let (id, params) = std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|cmd| match cmd {
                Command::Rpc(id, "workflows.previewTeam", p) => Some((id, p)),
                Command::Rpc(_, "workflows.start", _) => panic!("unconfirmed start"),
                _ => None,
            })
            .expect("preview with new effort");
        assert_eq!(params["policy"]["efforts"], json!({"coordinator":"high"}));
        payload["members"][0]["options"]["effort"] = json!("high");
        payload["policy"] = params["policy"].clone();
        payload["token"] = json!("effort-preview");
        d.app.0.receive_reply(id, payload);
    }
    for _ in 0..3 {
        d.frame();
    }
    save(&d.r, &format!("team-launch-unconfirmed{suffix}"));
    let run = assets::t("workflow.run");
    // Nothing runs before every role that may do more than read is confirmed.
    d.click(Role::Button, run);
    assert!(
        !std::iter::from_fn(|| commands.try_recv().ok())
            .any(|c| matches!(c, Command::Rpc(_, "workflows.start", _)))
    );
    assert!(
        d.app
            .0
            .product
            .workflows
            .editor
            .as_mut()
            .unwrap()
            .acknowledge_for_test()
    );
    for _ in 0..3 {
        d.frame();
    }
    let name = format!("team-launch{suffix}");
    save(&d.r, &name);
    assert_inside(
        &d.ctx,
        &d.app,
        1180.,
        &name,
        &[run, assets::t("common.cancel")],
    );
    // Drawn bounds: Cancel below the caption strip, Run in full above the page's bottom (the
    // window's own bar is below it) with room to spare, and the page needs no scrolling.
    let bottom = f64::from(
        d.app
            .0
            .product
            .workflows
            .editor
            .as_ref()
            .unwrap()
            .launch_bottom_for_test(),
    );
    assert!(
        bottom > 0. && bottom <= 900. / assets::ui_zoom(&d.app.0.product.prefs),
        "{name}: {bottom}"
    );
    let cancel = bounds(&d.ctx, assets::t("common.cancel"));
    assert!(cancel.y0 >= 36., "{name}: cancel at {cancel:?}");
    let b = bounds(&d.ctx, run);
    assert!(
        b.y0 > cancel.y1 && b.y1 + 12. <= bottom,
        "{name}: run at {b:?} above {bottom}"
    );
    d.click(Role::Button, run);
    let start = std::iter::from_fn(|| commands.try_recv().ok())
        .find_map(|c| match c {
            Command::Rpc(_, "workflows.start", params) => Some(params),
            _ => None,
        })
        .expect("a confirmed launch starts");
    let team = &start["task"]["team"];
    if suffix == "-effort" {
        assert_eq!(team["preview"], "effort-preview");
        assert_eq!(team["policy"]["efforts"], json!({"coordinator":"high"}));
    } else {
        assert_eq!(team["preview"], "preview-token");
    }
    assert_eq!(team["mode"], "implementation");
    if fixed {
        assert_eq!(team["policy"]["review"]["fixed"], 14);
    }
    assert_eq!(
        team["acknowledged"],
        json!(["coordinator", "support", "author", "verify", "review"])
    );
    assert_eq!(start["templateUpdatedAt"], 7);
    assert_eq!(team["supplements"], json!({"ledger": "重点查网关重试"}));
}

fn accepting_run() -> WorkflowRun {
    let mut template = serde_json::to_value(team()).unwrap();
    let step = |id: &str, next: &[&str], back: &[&str]| {
        let saved = &template["team"];
        let mut def = [
            &saved["coordinator"],
            &saved["author"],
            &saved["verifier"],
            &saved["reviewer"],
            &saved["acceptance"],
        ]
        .into_iter()
        .chain(saved["specialists"].as_array().unwrap())
        .find(|s| s["id"] == id)
        .unwrap()
        .clone();
        def["next"] = json!(next);
        def["sendBack"] = json!(back);
        def
    };
    let steps = json!([
        step("coordinator", &["ledger"], &[]),
        step("ledger", &["author"], &[]),
        step("author", &["verify"], &[]),
        step("verify", &["review"], &[]),
        step("review", &["accept"], &["author"]),
        step("accept", &[], &["author"]),
    ]);
    template["steps"] = steps;
    let state = |id: &str, status: &str, result: Option<&str>, used: u32| {
        json!({"stepId": id, "status": status,
        "threadId": if status == "pending" || id == "accept" { json!(null) } else { json!(format!("codex:{id}")) }, "cwd": null,
        "rounds": 1, "sentBack": 0, "sendBackUsed": used, "feedback": [], "result": result})
    };
    serde_json::from_value(json!({
        "id": "run-team", "template": template, "cwd": "C:/Users/dev/payments", "task": "修复网关超时后重复扣款，并补上回归测试",
        "status": "needs_attention",
        "steps": [
            state("coordinator", "done", Some("只需要交易专员。"), 0),
            state("ledger", "done", Some("重试调用 capture() 时没有带上订单的幂等键。"), 0),
            state("author", "done", Some("每次重试都传入订单幂等键，并新增网关超时后的回归测试。"), 0),
            state("verify", "done", Some("cargo test -p payments：84 通过。\n未运行：沙箱网关集成测试（无凭据）。"), 0),
            state("review", "done", Some("已复查此前意见，未发现回归。\n```arco-review\n{\"pass\": true, \"comments\": []}\n```"), 1),
            state("accept", "awaiting_decision", None, 0)
        ],
        "team": {"mode": "implementation", "members": [], "preview": "t", "selection": ["ledger"], "settings": {},
                 "unknownDelivery": [], "queued": [], "truncated": [], "drift": [],
                 "sendBackNotes": [{"fromStep": "review", "toStep": "author", "round": 1, "manual": false,
                     "comments": ["网关超时后的退款仍会重复扣款，那里也要复用幂等键。", "为退款路径补一个测试。"]}]},
        "sendBacks": {"review>author": 1}, "attention": [], "archived": false, "createdAt": 1, "updatedAt": 2
    }))
    .unwrap()
}

fn all_text(state: &Context) -> String {
    state
        .accessibility()
        .nodes
        .iter()
        .filter_map(|(_, n)| n.label().or(n.value()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The author on its second round after a send-back, with the review's comments on record.
fn revising_run() -> WorkflowRun {
    let mut run = accepting_run();
    run.status = arco_proto::rpc::WorkflowRunStatus::Running;
    for state in &mut run.steps {
        match state.step_id.as_str() {
            "author" => {
                state.status = arco_proto::rpc::WorkflowStepStatus::Running;
                state.rounds = 2;
            }
            "verify" | "accept" => state.status = arco_proto::rpc::WorkflowStepStatus::Pending,
            "review" => {
                state.status = arco_proto::rpc::WorkflowStepStatus::AwaitingFix;
                state.result = Some("退款路径仍会重复扣款。\n```arco-review\n{\"pass\": false, \"comments\": [{\"step\": \"author\", \"text\": \"网关超时后的退款仍会重复扣款，那里也要复用幂等键。\"}, {\"step\": \"author\", \"text\": \"为退款路径补一个测试。\"}]}\n```".into());
            }
            _ => {}
        }
    }
    run
}

#[test]
fn team_events_reuse_the_snapshot_and_reject_late_delivery() {
    use std::sync::Arc;
    let mut app = with_team("light");
    let mut run = revising_run();
    let id = run.id.clone();
    let event = Arc::new(arco_proto::rpc::ServerEvent::WorkflowUpdated { run: run.clone() });
    app.0.workflow_event(event.clone());
    assert_eq!(Arc::strong_count(&event), 2);
    run.updated_at += 1;
    app.0.workflow_updated(run.clone());
    assert_eq!(Arc::strong_count(&event), 1);
    app.0.workflow_event(event);
    assert_eq!(app.0.product.workflows.runs[&id].updated_at, run.updated_at);
}

/// Nothing in the frame ends past the window's right edge: the last stage, every session button,
/// the process's statuses and the run's controls stay in view.
fn assert_inside(state: &Context, app: &Fixture, width: f32, name: &str, must: &[&str]) {
    let nodes = &state.accessibility().nodes;
    // Bounds are in the app's zoomed units: the window is width / zoom wide in them.
    let edge = f64::from(width) / assets::ui_zoom(&app.0.product.prefs);
    for text in must {
        assert!(
            nodes
                .iter()
                .any(|(_, n)| n.label().or(n.value()).is_some_and(|l| l.starts_with(text))),
            "{name}: {text} is not drawn"
        );
    }
    for (_, node) in nodes.iter() {
        let (Some(b), Some(text)) = (node.bounds(), node.label().or(node.value())) else {
            continue;
        };
        assert!(
            b.x1 <= edge + 0.5,
            "{name}: {text:?} ends at {} past the window's {edge}",
            b.x1
        );
    }
}

#[test]
fn the_list_offers_a_team_and_a_fixed_workflow_and_a_run_says_who_works_now() {
    for (width, theme, name) in [
        (1180., "light", "team-list"),
        (560., "dark", "team-list-narrow-dark"),
    ] {
        let mut app = with_team(theme);
        app.0.open_workflows(Page::Teams);
        let (state, target) = render(&mut app, width, 900.);
        save(&target, name);
        let buttons = labels(&state, Role::Button);
        for entry in [
            assets::t("team.entry"),
            assets::t("team.hub"),
            assets::t("workflow.sidebar"),
            assets::t("workflow.run"),
        ] {
            assert!(
                buttons.iter().any(|b| b == entry),
                "{name}: {entry} in {buttons:?}"
            );
        }
        assert!(!buttons.contains(&assets::t("team.flowEntry").to_string()));
        assert_inside(
            &state,
            &app,
            width,
            name,
            &[assets::t("team.entry"), assets::t("workflow.run")],
        );
        app.0.open_workflows(Page::List);
        let (state, _) = render(&mut app, width, 900.);
        assert!(labels(&state, Role::Button).contains(&assets::t("team.flowEntry").to_string()));
        let content = bounds(&state, assets::t("team.flowEntry"));
        assert!(
            labelled(&state, &team().name)
                .iter()
                .all(|row| row.x1 <= content.x0)
        );
    }
    for (width, theme, name) in [
        (1440., "light", "team-run-revision"),
        (720., "dark", "team-run-revision-narrow-dark"),
    ] {
        let mut app = with_team(theme);
        let mut running = revising_run();
        running
            .steps
            .iter_mut()
            .find(|s| s.step_id == "accept")
            .unwrap()
            .rounds = 0;
        for (index, ms) in [
            (0, 32_000),
            (1, 28_000),
            (2, 150_000),
            (3, 24_000),
            (4, 66_000),
        ] {
            running.steps[index].metrics = Some(arco_proto::rpc::WorkflowMetrics {
                elapsed_ms: ms,
                input: Some(720),
                output: Some(240),
            });
        }
        running.template.steps[2]
            .options
            .insert("effort".into(), "high".into());
        app.0.workflow_updated(running);
        app.0.open_workflows(Page::Run("run-team".into()));
        app.0.close_step_session();
        let (state, target) = render(&mut app, width, 900.);
        save(&target, name);
        if width >= 1440. {
            let head = labelled(&state, assets::t("team.implementation"))
                .into_iter()
                .next()
                .unwrap();
            let map = bounds(&state, assets::t("team.routeMap"));
            assert!(
                (map.y0 - head.y0).abs() < 25.,
                "trace and map misaligned {map:?} {head:?}"
            );
            let text = all_text(&state);
            assert!(text.contains("80%") && text.contains("20%"), "{text}");
        }
        let all: String = state
            .accessibility()
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()))
            .collect::<Vec<_>>()
            .join("\n");
        // Who works, on which round, and the comments that sent the work back.
        assert!(all.contains(assets::t("team.now")), "{name}");
        assert!(all.contains("网关超时后的退款仍会重复扣款"), "{name}");
        assert!(
            all.contains(&assets::t("workflow.round").replace("{n}", "2")),
            "{name}"
        );
        // Waiting for a fix is not waiting for the user.
        assert!(!all.contains(assets::t("team.needsYou")), "{name}");
        let open = assets::t("team.openSession");
        assert_inside(
            &state,
            &app,
            width,
            name,
            &[
                "你的验收",
                open,
                assets::t("workflow.stopRun"),
                assets::t("workflow.status.pending"),
            ],
        );
    }
}

#[test]
fn sharing_a_specialist_is_explicit_and_antigravity_is_available() {
    use crate::test_driver::Driver;
    let mut app = with_team("light");
    app.0.product.agents.push(serde_json::from_value(json!({
        "id":"antigravity","name":"Antigravity","kind":"acp","installed":true,"auth":{"state":"ok","methods":[]},
        "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
    })).unwrap());
    let mut source = team();
    source.id = "other".into();
    source.name = "调查团队".into();
    source.team.as_mut().unwrap().specialists[0].title = "链路专员".into();
    app.0.product.workflows.templates.push(source);
    app.0.open_workflows(Page::Template(Some("wf-team".into())));
    let mut d = Driver::with_size(app, 1550., 1480.);
    let settle = |d: &mut Driver<Fixture>| {
        for _ in 0..4 {
            d.frame();
        }
    };
    settle(&mut d);
    d.click(Role::RadioButton, assets::t("team.custom"));
    settle(&mut d);
    d.click(Role::CheckBox, assets::t("team.customCoordination"));
    settle(&mut d);
    d.click(Role::ComboBox, assets::t("team.reuse"));
    settle(&mut d);
    d.click(Role::ListBoxOption, "调查团队 · 链路专员");
    settle(&mut d);
    assert!(all_text(&d.ctx).contains(assets::t("team.unlink")));
    d.click(Role::Button, "链路专员");
    settle(&mut d);
    d.click(Role::ComboBox, assets::t("team.agent"));
    settle(&mut d);
    d.click(Role::ListBoxOption, "Antigravity");
    settle(&mut d);
    save(&d.r, "team-custom-shared-agy");
    assert_eq!(
        d.node(Role::ComboBox, assets::t("team.agent")).value(),
        Some("Antigravity")
    );
    d.click(Role::Button, assets::t("team.unlink"));
    settle(&mut d);
    assert!(!all_text(&d.ctx).contains(assets::t("team.unlink")));
    d.click(Role::RadioButton, assets::t("team.analysis"));
    settle(&mut d);
    assert!(!labels(&d.ctx, Role::ComboBox).contains(&assets::t("team.participation").to_owned()));
    d.click(Role::Button, "交易与幂等性排查专员（支付网关）");
    settle(&mut d);
    save(&d.r, "team-specialist-modes");
    assert!(labels(&d.ctx, Role::ComboBox).contains(&assets::t("team.participation").to_owned()));
}

#[test]
fn reopening_custom_teams_keeps_parallel_roles_and_returns_in_the_team_editor() {
    for (width, theme, name) in [
        (1520., "light", "team-custom-reopened"),
        (650., "dark", "team-custom-narrow"),
    ] {
        let mut app = with_team(theme);
        let mut saved = team();
        saved.team.as_mut().unwrap().custom = Some(true);
        let mut definitions = vec![
            role("start", "问题定位", Some("codex"), Some("gpt-6.3-astra")),
            role("gate", "人工验收", None, None),
            role("audit", "代码审查", Some("claude"), Some("opus")),
            role("check", "测试验证", Some("codex"), Some("gpt-6.3-astra")),
        ];
        definitions[0]["next"] = json!(["audit", "check"]);
        definitions[1]["sendBack"] = json!(["start"]);
        definitions[2]["next"] = json!(["gate"]);
        definitions[3]["next"] = json!(["gate"]);
        saved.steps = serde_json::from_value(json!(definitions)).unwrap();
        app.0.product.workflows.templates = vec![saved.clone()];
        app.0.open_workflows(Page::Template(Some(saved.id.clone())));
        let (state, target) = render(&mut app, width, 1050.);
        save(&target, name);
        let text = all_text(&state);
        for key in [
            "team.route",
            "team.rolesTitle",
            "workflow.parallel",
            "workflow.addAgentStep",
            "workflow.addHumanStep",
        ] {
            assert!(text.contains(assets::t(key)), "{name}: {key}");
        }
        assert!(!text.contains(assets::t("workflow.graphHint")));
        assert!(bounds(&state, "问题定位").y0 < bounds(&state, "代码审查").y0);
        assert!(bounds(&state, "测试验证").y0 < bounds(&state, "人工验收").y0);
        if width > 1000. {
            assert!(
                bounds(&state, "问题定位").x1
                    < bounds(&state, assets::t("workflow.addAgentStep")).x0
            );
        }
    }
}

#[test]
fn custom_team_run_uses_the_team_dashboard_and_its_own_route() {
    let mut app = with_team("light");
    let mut run = accepting_run();
    let team = run.team.as_mut().unwrap();
    team.mode = arco_proto::rpc::WorkflowTeamMode::Custom;
    team.selection = Some(vec![]);
    team.send_back_notes.clear();
    run.template.team.as_mut().unwrap().custom = Some(true);
    run.template.steps = vec![run.template.steps[2].clone(), run.template.steps[5].clone()];
    run.steps = vec![run.steps[2].clone(), run.steps[5].clone()];
    run.template.steps[0].id = "draft".into();
    run.template.steps[0].title = "整理证据".into();
    run.template.steps[0].next = vec!["gate".into()];
    run.template.steps[1].id = "gate".into();
    run.template.steps[1].title = "确认调查结论".into();
    run.template.steps[1].send_back = vec!["draft".into()];
    run.steps[0].step_id = "draft".into();
    run.steps[1].step_id = "gate".into();
    app.0.workflow_updated(run);
    app.0.open_workflows(Page::Run("run-team".into()));
    let (state, target) = render(&mut app, 1440., 940.);
    save(&target, "team-custom-run");
    let text = all_text(&state);
    for label in [
        assets::t("team.custom"),
        assets::t("team.routeMap"),
        "整理证据",
        "确认调查结论",
        assets::t("workflow.approve"),
    ] {
        assert!(text.contains(label), "{label}: {text}");
    }
    assert!(!text.contains("测试专员") && !text.contains("独立评审"));
}

#[test]
fn a_team_run_shows_its_route_and_accepts_beside_all_three_reports() {
    for (theme, name) in [("light", "team-run-route"), ("dark", "team-run-route-dark")] {
        let mut app = with_team(theme);
        app.0.workflow_updated(accepting_run());
        app.0.open_workflows(Page::Run("run-team".into()));
        // The acceptance opens with its reports.
        let (state, target) = render(&mut app, 1440., 900.);
        save(&target, &format!("{name}-acceptance"));
        let all: String = state
            .accessibility()
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(all.contains(assets::t("team.approveMeans")), "{name}");
        app.0.close_step_session();
        let (state, target) = render(&mut app, 1440., 900.);
        save(&target, name);
        assert_inside(
            &state,
            &app,
            1440.,
            name,
            &["你的验收", assets::t("team.reports")],
        );
        let buttons = labels(&state, Role::Button);
        for title in ["协调者", "作者", "验证", "独立评审", "你的验收"] {
            assert!(buttons.iter().any(|b| b == title), "{name}: {title}");
        }
        // Skipped specialists stay visible, so the user sees what the coordinator left out, but
        // they have no session to open: they are no buttons.
        assert!(all_text(&state).contains("测试专员"), "{name}");
        assert!(!buttons.iter().any(|b| b == "测试专员"), "{name}");
        // A send-back leads to the sessions that hold its comments and rounds.
        let open = assets::t("team.openSession");
        assert!(
            buttons
                .iter()
                .any(|b| b.starts_with(open) && b.ends_with("作者")),
            "{name}: {buttons:?}"
        );
    }
}

#[test]
fn saved_team_remains_in_the_sidebar_with_only_archived_runs() {
    use crate::backend::{Backend, Command};

    let mut app = with_team("light");
    super::files::gallery_settings(&mut app.0);
    app.0.product.workflows.templates.clear();
    app.0.snapshot_ready = false;
    let mut archived = accepting_run();
    archived.archived = true;
    archived.status = arco_proto::rpc::WorkflowRunStatus::Done;
    app.0.workflow_updated(archived);
    let (backend, mut wire) = Backend::recording();
    app.0.backend = Some(backend);
    let mut d = crate::test_driver::Driver::with_size(app, 1440., 960.);
    let request = std::iter::from_fn(|| wire.try_recv().ok())
        .find_map(|command| match command {
            Command::Rpc(id, "workflows.templates", _) => Some(id),
            _ => None,
        })
        .expect("the sidebar reads saved teams while the conversation loads");

    let mut saved = team();
    saved.name = "界面评审团队".into();
    let mut profile = team();
    profile.id = "profile-only".into();
    profile.name = "共享专员资料".into();
    profile.team.as_mut().unwrap().profile_only = Some(true);
    d.app
        .0
        .receive_reply(request, json!({"templates":[profile, saved]}));
    for _ in 0..4 {
        d.frame();
    }
    let team = bounds(&d.ctx, "界面评审团队");
    assert!(bounds(&d.ctx, assets::t("team.hub")).y0 < team.y0);
    assert!(team.y0 < bounds(&d.ctx, assets::t("team.role.specialist")).y0);
    assert!(
        !labels(&d.ctx, Role::Button)
            .iter()
            .any(|s| s == "共享专员资料")
    );
    save(&d.r, "saved-team-sidebar");
    d.click(Role::Button, "界面评审团队");
    assert!(
        matches!(&d.app.0.product.workflows.page, Some(Page::Template(Some(id))) if id == "wf-team")
    );

    d.click(Role::Button, assets::t("team.hub"));
    d.frame();
    assert!(all_text(&d.ctx).contains(assets::t("sidebar.archived")));
}

#[test]
fn specialist_directory_and_team_tree_keep_runs_separate() {
    let mut app = with_team("light");
    let team = app.0.product.workflows.templates[0].team.as_mut().unwrap();
    team.specialist_types = Some(
        [
            ("ledger".into(), "支付问题查找专员".into()),
            ("tests".into(), "测试专员".into()),
        ]
        .into(),
    );
    team.specialist_aliases = Some([("ledger".into(), "侦探".into())].into());
    team.required_specialists = Some(vec!["ledger".into()]);
    app.0.workflow_updated(accepting_run());
    app.0.open_workflows(Page::Teams);
    let (backend, mut wire) = crate::backend::Backend::recording();
    app.0.backend = Some(backend);
    let mut d = crate::test_driver::Driver::with_size(app, 1450., 1080.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Button, assets::t("team.role.specialist"));
    for _ in 0..4 {
        d.frame();
    }
    assert!(matches!(d.app.0.product.workflows.page, Some(Page::Teams)));
    save(&d.r, "team-specialist-types");
    let text = all_text(&d.ctx);
    assert!(
        text.contains("支付问题查找专员")
            && text.contains("交易与幂等性排查专员")
            && text.contains(assets::t("team.uncategorized")),
        "{text}"
    );
    d.click(Role::Button, "交易与幂等性排查专员（支付网关）");
    for _ in 0..4 {
        d.frame();
    }
    assert!(matches!(
        d.app.0.product.workflows.page,
        Some(Page::Template(_))
    ));
    let options_id = std::iter::from_fn(|| wire.try_recv().ok())
        .find_map(|c| match c {
            crate::backend::Command::Rpc(id, "agents.options", p) if p["agentId"] == "codex" => {
                Some(id)
            }
            _ => None,
        })
        .expect("specialist model menu");
    d.app.0.receive_reply(options_id,json!({"options":[
        {"id":"model","name":"Model","category":"model","currentValue":"gpt-6.3-astra","choices":[{"name":"GPT-6.3-Astra","value":"gpt-6.3-astra"}]},
        {"id":"effort","name":"Effort","category":"thought_level","currentValue":"medium","choices":[{"name":"Medium","value":"medium"},{"name":"Xhigh","value":"xhigh"}]},
        {"id":"permissions","name":"Sandbox","category":"mode","currentValue":":read-only","choices":[{"name":"Read only","value":":read-only"}]},
        {"id":"approvalPolicy","name":"Approval","category":"mode","currentValue":"never","choices":[{"name":"Never","value":"never"}]}
    ]}));
    for _ in 0..4 {
        d.frame();
    }
    d.node(Role::MultilineTextInput, assets::t("team.brief"));
    save(&d.r, "team-specialist-profile");
    d.node(Role::ComboBox, assets::t("workflow.model"));
    d.node(Role::ComboBox, assets::t("workflow.effort"));
    d.click(Role::MultilineTextInput, assets::t("team.brief"));
    d.type_text("检查服务日志");
    d.frame();
    d.click(Role::Button, "客服与退款历史");
    for _ in 0..3 {
        d.frame();
    }
    d.click(Role::Button, "交易与幂等性排查专员（支付网关）");
    for _ in 0..3 {
        d.frame();
    }
    d.click(Role::Button, assets::t("common.save"));
    let saved = std::iter::from_fn(|| wire.try_recv().ok())
        .find_map(|c| match c {
            crate::backend::Command::Rpc(_, "workflows.saveTemplate", p) => Some(p),
            _ => None,
        })
        .expect("profile save");
    let roster = &saved["template"]["team"];
    assert!(
        roster["specialists"][0]["prompt"]
            .as_str()
            .unwrap()
            .contains("检查服务日志")
    );
    assert_eq!(roster["specialistAliases"]["ledger"], "侦探");
    assert_eq!(roster["requiredSpecialists"], json!(["ledger"]));
    let mut app = d.app;
    app.0.open_workflows(Page::Template(Some("wf-team".into())));
    app.0
        .product
        .workflows
        .editor
        .as_mut()
        .unwrap()
        .open_role_for_test("ledger");
    let (ctx, r) = render(&mut app, 1440., 1100.);
    save(&r, "team-specialist-pin");
    assert!(all_text(&ctx).contains(assets::t("team.mustJoin")));
}

#[test]
fn team_card_returns_to_its_original_chat_without_touching_the_draft() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    let mut app = with_team("light");
    super::files::gallery_settings(&mut app.0);
    app.0.snapshot_ready = true;
    let origin = app.0.selected.clone();
    assert!(!origin.is_empty());
    app.0.drafts.insert(origin.clone(), "Unsent notes".into());
    let mut run = accepting_run();
    run.status = arco_proto::rpc::WorkflowRunStatus::Done;
    run.steps.last_mut().unwrap().status = arco_proto::rpc::WorkflowStepStatus::Done;
    run.team.as_mut().unwrap().origin_thread_id = Some(origin.clone());
    run.team.as_mut().unwrap().context_messages = Some(8);
    run.steps[2].result = Some("已修复重复扣款并补充回归测试。\n\n[说明](docs/payment.md)".into());
    let mut other = run.clone();
    other.id = "different".into();
    other.task = Some("复核支付接口的异常路径".into());
    other.team.as_mut().unwrap().origin_thread_id = Some("other".into());
    app.0.workflow_updated(other);
    app.0.workflow_updated(run.clone());
    let (backend, mut wire) = Backend::recording();
    app.0.backend = Some(backend);
    let mut d = Driver::with_size(app, 1440., 960.);
    for _ in 0..4 {
        d.frame();
    }
    save(&d.r, "team-origin-card");
    d.node(Role::Button, "payment.md");
    let label = assets::t("team.sendResult");
    assert!(!labels(&d.ctx, Role::Button).contains(&label.to_string()));
    let card = d
        .nodes()
        .into_iter()
        .find(|(_, n)| {
            n.label() == Some(run.template.name.as_str())
                && n.role() == Role::Button
                && n.bounds().is_some_and(|r| r.x0 > 300.)
        })
        .unwrap()
        .1;
    d.click_node(&card);
    for _ in 0..6 {
        d.frame();
    }
    let req = std::iter::from_fn(|| wire.try_recv().ok())
        .find_map(|c| match c {
            Command::Rpc(id, "threads.open", p) if p["threadId"] == "codex:author" => Some(id),
            _ => None,
        })
        .expect("the result session opens inside the team dialog");
    d.app
        .0
        .receive_reply(req, mention_history("author", &origin, "idle"));
    d.app.0.finish_history_for_test();
    assert!(d.app.0.child.ready_to_send());
    for _ in 0..8 {
        d.frame();
    }
    d.click(Role::MultilineTextInput, assets::t("composer.send"));
    d.type_text("请补充回归测试结果");
    d.frame();
    assert_eq!(d.app.0.drafts["codex:author"], "请补充回归测试结果");
    let input = d
        .node(Role::MultilineTextInput, assets::t("composer.send"))
        .bounds()
        .unwrap();
    assert!(input.width() > 720. && input.height() > 34., "{input:?}");
    save(&d.r, "team-card-preview");
    d.app.0.product.prefs["theme"] = json!("dark");
    d.r = cpui::Offscreen::new(680., 740., 1.25).unwrap();
    for _ in 0..6 {
        d.frame();
    }
    save(&d.r, "team-preview-dark-narrow");
    d.node(Role::ComboBox, assets::t("team.rolesTitle"));
    d.node(Role::Button, assets::t("team.openRun"));
    d.app.0.product.prefs["theme"] = json!("light");
    d.r = cpui::Offscreen::new(1440., 960., 1.).unwrap();
    for _ in 0..6 {
        d.frame();
    }
    d.click(Role::Button, "验证");
    for _ in 0..4 {
        d.frame();
    }
    assert_eq!(d.app.0.child.id, "codex:verify");
    assert!(d.app.0.product.workflows.page.is_none());
    assert_eq!(d.app.0.drafts["codex:author"], "请补充回归测试结果");
    assert!(!d.app.0.drafts.contains_key("codex:verify"));
    let req = std::iter::from_fn(|| wire.try_recv().ok())
        .find_map(|c| match c {
            Command::Rpc(id, "threads.open", p) if p["threadId"] == "codex:verify" => Some(id),
            _ => None,
        })
        .unwrap();
    d.app
        .0
        .receive_reply(req, mention_history("verify", &origin, "idle"));
    d.app.0.finish_history_for_test();
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::MultilineTextInput, assets::t("composer.send"));
    d.type_text("再查一下异常路径");
    d.frame();
    d.key(cpui::Key::Enter);
    d.frame();
    let (sent, params) = std::iter::from_fn(|| wire.try_recv().ok())
        .find_map(|c| match c {
            Command::Rpc(id, "threads.send", p) => Some((id, p)),
            _ => None,
        })
        .expect("reply to selected member");
    assert_eq!(params["threadId"], "codex:verify");
    assert_eq!(params["content"][0]["text"], "再查一下异常路径");
    assert!(params["clientMessageId"].is_string());
    d.app.0.receive_reply(sent, json!({}));
    for _ in 0..3 {
        d.frame();
    }
    assert_eq!(d.app.0.drafts["codex:author"], "请补充回归测试结果");
    assert_eq!(d.app.0.drafts[&origin], "Unsent notes");
    d.click(Role::Button, assets::t("common.close"));
    for _ in 0..6 {
        d.frame();
    }
    assert_eq!(d.app.0.selected, origin);
    d.click_node(&card);
    for _ in 0..6 {
        d.frame();
    }
    d.click(Role::Button, assets::t("team.openRun"));
    for _ in 0..4 {
        d.frame();
    }
    assert!(
        matches!(d.app.0.product.workflows.page.as_ref(),Some(Page::Run(id)) if id=="run-team")
    );
    save(&d.r, "team-result-send");
    assert_eq!(
        labels(&d.ctx, Role::Button)
            .iter()
            .filter(|s| s.as_str() == label)
            .count(),
        1
    );
    d.click(Role::Button, label);
    let (id, p) = std::iter::from_fn(|| wire.try_recv().ok())
        .find_map(|c| match c {
            Command::Rpc(id, "workflows.sendResult", p) => Some((id, p)),
            _ => None,
        })
        .unwrap();
    assert_eq!(p, json!({"runId":"run-team"}));
    run.team.as_mut().unwrap().result_sent = Some(true);
    run.updated_at += 1;
    d.app.0.receive_reply(id, json!({"run":run}));
    for _ in 0..3 {
        d.frame();
    }
    assert!(!labels(&d.ctx, Role::Button).contains(&label.to_string()));
    assert_eq!(d.app.0.drafts[&origin], "Unsent notes");
}

#[test]
fn mention_by_nickname_or_canonical_name_targets_the_same_child() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
        workflows::Request,
    };
    for mention in ["@Scout", "@测试专员"] {
        let mut app = with_team("light");
        super::files::gallery_settings(&mut app.0);
        if mention != "@Scout" {
            app.0.product.prefs["theme"] = json!("dark");
        }
        app.0.snapshot_ready = true;
        let mut saved = team();
        saved.team.as_mut().unwrap().specialist_aliases =
            Some([("tests".into(), "Scout".into())].into());
        app.0
            .workflow_reply(Request::Templates, json!({"templates":[saved]}));
        let parent = app.0.selected.clone();
        let (backend, mut wire) = Backend::recording();
        app.0.backend = Some(backend);
        let mut d = Driver::with_size(app, 1330., 980.);
        let settle = |d: &mut Driver<Fixture>| {
            for _ in 0..4 {
                d.frame();
            }
        };
        settle(&mut d);
        d.click(Role::MultilineTextInput, assets::t("native.messageLabel"));
        d.type_text(&format!("保留草稿 {mention}"));
        settle(&mut d);
        if mention == "@Scout" {
            save(&d.r, "team-alias-mention");
        }
        d.key(cpui::Key::Enter);
        settle(&mut d);
        let mut next = |name| {
            std::iter::from_fn(|| wire.try_recv().ok())
                .find_map(|c| match c {
                    Command::Rpc(id, method, p) if method == name => Some((id, p)),
                    _ => None,
                })
                .expect("specialist request")
        };
        let (id, p) = next("workflows.previewTeam");
        assert_eq!(p["specialistId"], "tests");
        assert_eq!(p["mode"], "custom");
        d.app.0.receive_reply(id,json!({
            "templateId":"wf-team","templateUpdatedAt":7,"cwd":p["cwd"],"mode":"custom","models":{},"policy":p["policy"],
            "members":[{"roleId":"solo","role":"custom","title":"测试专员","agentId":"codex","options":{},
            "access":"read","planNote":false,"needsConfirmation":false,"conditional":false}],
            "sendBackLimit":0,"acceptanceLimit":0,"token":"checked"
        }));
        settle(&mut d);
        d.click(Role::MultilineTextInput, assets::t("team.specialistTask"));
        d.type_text("检查边界条件");
        settle(&mut d);
        save(&d.r, "team-specialist-launch");
        d.click(Role::Button, assets::t("workflow.run"));
        let (started, params) = next("workflows.startSpecialist");
        assert_eq!(params["task"]["team"]["specialistId"], "tests");
        assert_eq!(params["task"]["team"]["originThreadId"], parent);
        assert_eq!(params["task"]["team"]["task"], "检查边界条件");
        d.app.0.receive_reply(started,json!({"thread":{
            "id":"codex:child","nativeId":"child","agentId":"codex","title":"测试专员","preview":"检查边界条件",
            "cwd":p["cwd"],"source":"arco","status":"running","updatedAt":3,"live":true,"resumable":true,
            "childCount":0,"archived":false,"parent":{"threadId":parent,"confidence":"exact","delegated":true}
        }}));
        settle(&mut d);
        save(&d.r, "team-specialist-child");
        d.click(
            Role::Button,
            &format!("测试专员 · {}", assets::t("team.openSession")),
        );
        settle(&mut d);
        let (request, opened) = next("threads.open");
        assert_eq!(opened["threadId"], "codex:child");
        d.app
            .0
            .receive_reply(request, mention_history("child", &parent, "running"));
        d.app.0.finish_history_for_test();
        assert!(d.app.0.child.ready_to_send());
        for _ in 0..8 {
            d.frame();
        }
        save(
            &d.r,
            if mention == "@Scout" {
                "team-specialist-preview"
            } else {
                "team-specialist-preview-dark"
            },
        );
        assert_eq!(d.app.0.selected, parent);
        assert_eq!(d.app.0.drafts[&parent], "保留草稿 ");
        d.click(Role::MultilineTextInput, assets::t("composer.send"));
        d.type_text("验证超时重试");
        settle(&mut d);
        let button =
            if labels(&d.ctx, Role::Button).contains(&assets::t("composer.steer").to_owned()) {
                assets::t("composer.steer")
            } else {
                assets::t("composer.queue")
            };
        d.click(Role::Button, button);
        let (sent, message) = next("threads.send");
        assert_eq!(message["threadId"], "codex:child");
        assert_eq!(message["content"][0]["text"], "验证超时重试");
        d.app.0.receive_reply(sent, json!({}));
        settle(&mut d);
        assert_eq!(d.app.0.drafts[&parent], "保留草稿 ");
        d.click(Role::Button, assets::t("workflow.openFull"));
        settle(&mut d);
        assert_eq!(d.app.0.selected, "codex:child");
    }
}

#[test]
fn consensus_switch_and_individual_return_limit_are_saved() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    let mut app = with_team("light");
    app.0.open_workflows(Page::Template(Some("wf-team".into())));
    let (backend, mut wire) = Backend::recording();
    app.0.backend = Some(backend);
    let mut d = Driver::with_size(app, 1550., 1320.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::CheckBox, assets::t("team.consensus"));
    for _ in 0..4 {
        d.frame();
    }
    d.click(
        Role::Button,
        &format!("{} − 1 · 测试专员", assets::t("workflow.sendBackLimit")),
    );
    for _ in 0..4 {
        d.frame();
    }
    save(&d.r, "team-consensus");
    d.click(Role::Button, assets::t("common.save"));
    let p = std::iter::from_fn(|| wire.try_recv().ok())
        .find_map(|c| match c {
            Command::Rpc(_, "workflows.saveTemplate", p) => Some(p),
            _ => None,
        })
        .unwrap();
    assert_eq!(p["template"]["team"]["consensus"], true);
    assert_eq!(p["template"]["team"]["specialists"][1]["sendBackLimit"], 2);
    assert_eq!(p["template"]["team"]["specialists"][0]["sendBackLimit"], 3);
}

fn mention_history(native: &str, parent: &str, status: &str) -> serde_json::Value {
    json!({
        "thread":{"id":format!("codex:{native}"),"nativeId":native,"agentId":"codex",
            "title":if native=="child"{"测试专员"}else{"作者"},"cwd":"C:/demo/payments","source":"arco","status":status,"updatedAt":3,
            "live":true,"resumable":true,"childCount":0,"archived":false,
            "parent":{"threadId":parent,"confidence":"exact","delegated":true}},
        "items":[
            {"id":"task","ordinal":1,"turnId":"one","type":"user_message","content":[{"type":"text","text":"检查支付网关超时重试时的边界条件，给出修复方案和验证结果。"}]},
            {"id":"tool","ordinal":2,"turnId":"one","type":"tool_call","callId":"inspect","title":"cargo test -p payments","kind":"execute","status":"completed","content":[],"locations":[],"childThreadIds":[]},
            {"id":"reply","ordinal":3,"turnId":"one","type":"agent_message","text":"## 检查结论\n\n重复扣款发生在网关已成功扣款，但客户端未收到响应时。重试请求需要复用首次请求的幂等键。\n\n### 已验证的边界条件\n\n- 请求超时后立即重试，订单只扣款一次。\n- 多个并发请求使用同一个幂等键，返回一致结果。\n- 不同订单使用独立的幂等键。\n\n完整说明见 [支付重试方案](docs/payment.md)。","streaming":false}
        ],
        "seq":3,"hasMore":false,"options":[{"id":"model","name":"Model","category":"model","currentValue":"astra","choices":[{"name":"GPT-6.3-Astra","value":"astra"}]}],"commands":[],"queue":[],"usage":arco_proto::ThreadUsage::default()
    })
}

#[test]
fn sidebar_categories_and_recent_steps_share_the_available_space() {
    use crate::test_driver::Driver;
    use arco_proto::rpc::{WorkflowRunStatus, WorkflowStepStatus};
    struct Sidebar(Conversation);
    impl cpui::App for Sidebar {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            assets::set_current(&self.0.product.prefs, ui.theme().is_dark());
            self.0.sidebar(ui, false);
        }
    }
    for (theme, zoom, width, height, scene) in [
        ("light", 1., 300., 940., "sidebar-directory-light"),
        ("dark", 1.25, 340., 1180., "sidebar-directory-dark"),
        ("light", 1., 226., 760., "sidebar-directory-short"),
    ] {
        let mut app = with_team(theme);
        app.0.product.prefs["uiZoom"] = json!(zoom);
        let saved = &mut app.0.product.workflows.templates[0];
        saved.name = "方案设计团队".into();
        let team = saved.team.as_mut().unwrap();
        team.specialists[0].title = "方案设计师".into();
        team.specialists[0].agent_id = Some("claude".into());
        team.specialists[1].title = "测试专员".into();
        team.specialists[1].agent_id = Some("antigravity".into());
        team.specialist_types = Some(
            [
                ("tests".into(), "开发小弟".into()),
                ("ledger".into(), "开发小弟".into()),
            ]
            .into(),
        );
        let mut run = super::workflows::three_reviews();
        run.status = WorkflowRunStatus::Done;
        for step in &mut run.steps {
            step.status = WorkflowStepStatus::Done;
        }
        app.0.workflow_updated(run);
        let prefs = &app.0.product.prefs;
        let mut d = Driver {
            r: cpui::Offscreen::with_fonts(width, height, 1.5, &assets::fonts(prefs)).unwrap(),
            ctx: cpui::Context::new(assets::theme(prefs, theme == "dark")),
            app: Sidebar(app.0),
        };
        d.ctx.set_zoom(zoom);
        let settle = |d: &mut Driver<Sidebar>| {
            for _ in 0..4 {
                d.frame();
            }
        };
        settle(&mut d);
        d.click(Role::Button, assets::t("team.role.specialist"));
        settle(&mut d);
        d.click(Role::Button, assets::t("team.uncategorized"));
        settle(&mut d);
        d.click(
            Role::Button,
            &assets::t("workflow.groupRecent").replace("{n}", "1"),
        );
        settle(&mut d);
        d.click(Role::Button, assets::t("sidebar.showChildren"));
        d.ctx.input.pointer = None;
        settle(&mut d);
        save(&d.r, scene);
        let category = bounds(&d.ctx, "开发小弟");
        let member = bounds(&d.ctx, "方案设计师");
        let last = bounds(&d.ctx, "人工验收");
        assert!(category.y1 <= member.y0 && member.y1 < last.y0);
        let projects = bounds(&d.ctx, assets::t("sidebar.addProject"));
        assert!(last.y1 <= projects.y0, "{theme} {last:?} {projects:?}");
        assert!(last.x1 <= f64::from(width / zoom) - 7.);
        let step = d.node(Role::Button, "代码评审");
        assert!(
            step.description()
                .is_some_and(|label| label.contains(assets::t("workflow.status.done")))
        );
        d.click(Role::Button, "开发小弟");
        settle(&mut d);
        assert!(
            !labels(&d.ctx, Role::Button)
                .iter()
                .any(|name| name == "方案设计师")
        );
        d.node(Role::Button, "人工验收");
        d.click(Role::Button, "代码评审");
        settle(&mut d);
        assert!(matches!(&d.app.0.product.workflows.page, Some(Page::Run(id)) if id == "run-1"));
    }
}

#[test]
fn sidebar_can_create_a_category_before_its_first_specialist() {
    let mut app = with_magpie_team();
    app.0.product.workflows.templates.clear();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.0.backend = Some(backend);
    let mut d = crate::test_driver::Driver::with_size(app, 1250., 980.);
    let settle = |d: &mut crate::test_driver::Driver<Fixture>| {
        for _ in 0..4 {
            d.frame();
        }
    };
    settle(&mut d);
    d.click(Role::Button, assets::t("team.role.specialist"));
    settle(&mut d);
    let create = assets::t("team.addCategory");
    d.click(Role::Button, create);
    settle(&mut d);
    d.type_text("  开发小弟  ");
    settle(&mut d);
    save(&d.r, "sidebar-create-category");
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, node)| node.role() == Role::Dialog)
    );
    let field = d.node(Role::TextInput, assets::t("team.categoryName"));
    let input = field.bounds().unwrap();
    assert!(input.x1 < 300. && input.y0 > bounds(&d.ctx, assets::t("team.role.specialist")).y0);
    d.click(Role::Button, assets::t("workflow.sidebar"));
    settle(&mut d);
    assert!(matches!(d.app.0.product.workflows.page, Some(Page::List)));
    d.click(Role::TextInput, assets::t("team.categoryName"));
    d.key(cpui::Key::Enter);
    settle(&mut d);
    assert_eq!(
        d.app.0.product.prefs["specialistCategories"],
        json!(["开发小弟"])
    );
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok()).any(|command| {
            matches!(command, crate::backend::Command::Rpc(_, "prefs.set", params)
            if params["prefs"]["specialistCategories"] == json!(["开发小弟"]))
        })
    );
    d.click(Role::Button, create);
    settle(&mut d);
    assert_eq!(
        d.node(Role::TextInput, assets::t("team.categoryName"))
            .value()
            .unwrap_or(""),
        ""
    );
    d.type_text("开发小弟");
    settle(&mut d);
    assert!(
        d.node(Role::Button, assets::t("composer.add"))
            .is_disabled()
    );
    d.key(cpui::Key::Escape);
    settle(&mut d);
    let add = format!("{} · 开发小弟", assets::t("team.addSpecialist"));
    d.click(Role::Button, &add);
    settle(&mut d);
    assert_eq!(
        d.node(Role::ComboBox, assets::t("team.specialistType"))
            .value(),
        Some("开发小弟")
    );
    d.click(Role::ComboBox, assets::t("team.specialistType"));
    d.type_text("放弃创建");
    d.key(cpui::Key::Escape);
    settle(&mut d);
    assert_eq!(
        d.node(Role::ComboBox, assets::t("team.specialistType"))
            .value(),
        Some("开发小弟")
    );
    d.click(Role::Button, assets::t("team.removeCategory"));
    settle(&mut d);
    assert_eq!(d.app.0.product.prefs["specialistCategories"], json!([]));
    assert_eq!(
        d.node(Role::ComboBox, assets::t("team.specialistType"))
            .value(),
        Some("开发小弟")
    );
}

#[test]
fn create_standalone_specialist_and_edit_directory_categories() {
    let mut app = with_magpie_team();
    app.0.product.workflows.templates.clear();
    app.0.open_workflows(Page::Teams);
    let (backend, mut wire) = crate::backend::Backend::recording();
    app.0.backend = Some(backend);
    let mut d = crate::test_driver::Driver::with_size(app, 1450., 1080.);
    let settle = |d: &mut crate::test_driver::Driver<Fixture>| {
        for _ in 0..4 {
            d.frame();
        }
    };
    settle(&mut d);
    d.click(Role::Button, assets::t("team.addSpecialist"));
    settle(&mut d);
    d.click(Role::TextInput, assets::t("workflow.stepTitle"));
    d.type_text("存储设计专员");
    settle(&mut d);
    d.click(Role::MultilineTextInput, assets::t("team.brief"));
    d.type_text("评审存储方案，指出容量和可靠性风险。");
    settle(&mut d);
    let mut next = || {
        std::iter::from_fn(|| wire.try_recv().ok())
            .find_map(|c| match c {
                crate::backend::Command::Rpc(id, "workflows.saveTemplate", p) => Some((id, p)),
                _ => None,
            })
            .expect("profile save")
    };
    for (i, key) in ["team.kindDesign", "team.newType", "team.uncategorized"]
        .into_iter()
        .enumerate()
    {
        let label = assets::t("team.specialistType");
        d.click(Role::ComboBox, label);
        settle(&mut d);
        let kind = if i == 1 {
            d.type_text("  存储架构  ");
            settle(&mut d);
            save(&d.r, "specialist-edit-category");
            d.key(cpui::Key::Enter);
            "存储架构"
        } else {
            d.click(Role::ListBoxOption, assets::t(key));
            assets::t(key)
        };
        settle(&mut d);
        d.click(Role::Button, assets::t("common.save"));
        let (id, mut saved) = next();
        let roster = &saved["template"]["team"];
        assert_eq!(roster["profileOnly"], true);
        let role = &roster["specialists"][0];
        let name = role["title"].as_str().unwrap().to_owned();
        let kind_value = &roster["specialistTypes"][role["id"].as_str().unwrap()];
        if i == 2 {
            assert!(kind_value.is_null());
        } else {
            assert_eq!(kind_value, kind);
        }
        saved["template"]["updatedAt"] = json!(i + 1);
        d.app.0.receive_reply(id, saved);
        settle(&mut d);
        d.node(Role::Button, kind);
        assert_eq!(d.node(Role::ComboBox, label).value(), Some(kind));
        d.app.0.open_workflows(Page::Teams);
        settle(&mut d);
        d.click(Role::Button, &name);
        settle(&mut d);
        assert_eq!(d.node(Role::ComboBox, label).value(), Some(kind));
        if i == 1 {
            save(&d.r, "specialist-saved-category");
        }
    }
}

#[test]
fn custom_coordination_can_be_disabled_without_losing_delivery() {
    let mut app = with_team("light");
    app.0.open_workflows(Page::Template(Some("wf-team".into())));
    let mut d = crate::test_driver::Driver::with_size(app, 1580., 1240.);
    let settle = |d: &mut crate::test_driver::Driver<Fixture>| {
        for _ in 0..4 {
            d.frame();
        }
    };
    settle(&mut d);
    d.click(Role::RadioButton, assets::t("team.custom"));
    settle(&mut d);
    d.node(Role::Button, "协调者");
    d.click(Role::CheckBox, assets::t("team.consensus"));
    settle(&mut d);
    d.click(Role::Button, assets::t("team.addDelivery"));
    settle(&mut d);
    d.click(Role::MenuItem, "作者");
    settle(&mut d);
    d.node(Role::Button, "作者");
    save(&d.r, "custom-coordination-discussion");
    d.click(Role::CheckBox, assets::t("team.customCoordination"));
    settle(&mut d);
    assert!(!labels(&d.ctx, Role::Button).contains(&"协调者".to_string()));
    d.node(Role::Button, "作者");
}

#[test]
fn quick_team_exchange_can_change_without_opening_settings() {
    use crate::backend::{Backend, Command};
    let mut app = with_magpie_team();
    super::files::gallery_settings(&mut app.0);
    app.0.snapshot_ready = true;
    let cwd = "C:/demo/Atlas/isolated-worktree";
    app.0.product.thread.as_mut().unwrap().cwd = Some(cwd.into());
    let (backend, mut wire) = Backend::recording();
    app.0.backend = Some(backend);
    assert!(app.0.choose_workflow("wf-team"));
    let mut d = crate::test_driver::Driver::with_size(app, 1440., 1100.);
    for on in [false, true] {
        for _ in 0..4 {
            d.frame();
        }
        let (id, p) = std::iter::from_fn(|| wire.try_recv().ok())
            .find_map(|c| match c {
                Command::Rpc(id, "workflows.previewTeam", p) => Some((id, p)),
                _ => None,
            })
            .expect("preview after toggling discussion");
        assert_eq!(p["policy"]["access"]["inherit"], d.app.0.selected);
        assert_eq!(p["policy"]["consensus"].as_bool(), on.then_some(true));
        d.app.0.receive_reply(id,json!({
            "templateId":"wf-team","templateUpdatedAt":7,"cwd":cwd,"mode":"analysis","models":{},"policy":p["policy"],
            "members":[{"roleId":"coordinator","role":"coordinator","title":"协调者","agentId":"magpie","options":{},
            "access":"read","planNote":false,"needsConfirmation":false,"conditional":false}],
            "sendBackLimit":3,"acceptanceLimit":2,"token":if on{"fresh"}else{"saved"}
        }));
        for _ in 0..4 {
            d.frame();
        }
        if !on {
            d.click(Role::CheckBox, assets::t("team.consensus"));
        }
    }
    d.click(Role::MultilineTextInput, assets::t("team.task"));
    d.type_text("讨论方案");
    for _ in 0..4 {
        d.frame();
    }
    save(&d.r, "team-quick-exchange");
    d.click(Role::Button, assets::t("workflow.run"));
    let p = std::iter::from_fn(|| wire.try_recv().ok())
        .find_map(|c| match c {
            Command::Rpc(_, "workflows.start", p) => Some(p),
            _ => None,
        })
        .expect("start");
    assert_eq!(p["task"]["team"]["preview"], "fresh");
    assert_eq!(p["task"]["team"]["policy"]["consensus"], true);
    assert_eq!(
        d.app.0.product.workflows.templates[0]
            .team
            .as_ref()
            .unwrap()
            .consensus,
        None
    );
}

#[test]
fn chat_launch_shows_the_preview_specialists_before_settings_and_keeps_run_visible() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    for (width, height, zoom, count, name) in [
        (1500., 1020., 1., 2, "team-chat-roster"),
        (1180., 900., 1.25, 6, "team-chat-roster-zoom"),
        (710., 820., 1., 2, "team-chat-roster-narrow"),
    ] {
        let mut app = with_magpie_team();
        super::files::gallery_settings(&mut app.0);
        app.0.snapshot_ready = true;
        app.0.product.prefs["uiZoom"] = json!(zoom);
        let cwd = "C:/demo/Atlas/isolated-worktree";
        app.0.product.thread.as_mut().unwrap().cwd = Some(cwd.into());
        let mut template = team();
        template.name = "方案设计团队".into();
        let roster = template.team.as_mut().unwrap();
        roster.required_specialists = Some(vec!["ledger".into()]);
        let mut members = vec![
            json!({"roleId":"coordinator","title":"协调者","role":"coordinator","agentId":"magpie","options":{},"access":"read","needsConfirmation":false,"conditional":false,"planNote":false}),
        ];
        roster.specialists.clear();
        for (i, title) in [
            "GPT 方案设计师",
            "Claude 方案设计师",
            "测试专员",
            "性能分析专员",
            "架构师",
            "独立验证专员",
        ]
        .into_iter()
        .take(count)
        .enumerate()
        {
            let id = if i == 0 {
                "ledger".to_owned()
            } else {
                format!("expert-{i}")
            };
            let (agent, model) = if i % 2 == 0 {
                ("codex", "gpt-6.3-astra")
            } else {
                ("magpie", "claude/opus")
            };
            roster
                .specialists
                .push(serde_json::from_value(role(&id, title, Some(agent), Some(model))).unwrap());
            members.push(json!({"roleId":id,"title":title,"role":"specialist","agentId":agent,"options":{"model":model,"effort":"high"},"access":"read","needsConfirmation":false,"conditional":i!=0,"planNote":false}));
        }
        if count == 2 {
            roster.specialists.push(
                serde_json::from_value(role("unused", "仅实现时参与", Some("codex"), None))
                    .unwrap(),
            );
            roster.specialist_modes = Some(
                [(
                    "unused".into(),
                    arco_proto::rpc::WorkflowTeamMode::Implementation,
                )]
                .into(),
            );
        }
        app.0.product.workflows.templates = vec![template];
        let (backend, mut wire) = Backend::recording();
        app.0.backend = Some(backend);
        assert!(app.0.choose_workflow("wf-team"));
        let mut d = Driver::with_size(app, width, height);
        let settle = |d: &mut Driver<Fixture>| {
            for _ in 0..6 {
                d.frame();
            }
        };
        settle(&mut d);
        let (id, p) = std::iter::from_fn(|| wire.try_recv().ok())
            .find_map(|c| match c {
                Command::Rpc(id, "workflows.previewTeam", p) => Some((id, p)),
                _ => None,
            })
            .unwrap();
        d.app.0.receive_reply(id,json!({"templateId":"wf-team","templateUpdatedAt":7,"cwd":cwd,"mode":"analysis","models":{},"policy":p["policy"],"members":members,"sendBackLimit":3,"acceptanceLimit":2,"token":"eligible"}));
        settle(&mut d);
        d.click(Role::MultilineTextInput, assets::t("team.task"));
        d.type_text("检查当前实现与方案的差异，讨论后给出改进建议。");
        settle(&mut d);
        save(&d.r, name);
        let text = all_text(&d.ctx);
        d.node(
            Role::Button,
            &format!("{} · GPT 方案设计师", assets::t("team.unpinOnce")),
        );
        d.node(
            Role::Button,
            &format!("{} · Claude 方案设计师", assets::t("team.pinOnce")),
        );
        for label in ["GPT 方案设计师", "Claude 方案设计师"] {
            assert!(text.contains(label), "{name}: {label}");
        }
        assert!(!text.contains("仅实现时参与"));
        assert!(!labels(&d.ctx, Role::ComboBox).contains(&assets::t("team.collab").into()));
        if width > 1400. {
            for route in [
                "team.adaptive",
                "team.delegate",
                "team.consult",
                "team.parallel_review",
            ] {
                assert!(!d.node(Role::RadioButton, assets::t(route)).is_disabled());
            }
            assert!(text.contains(assets::t("team.hintAdaptive")));
            assert!(text.contains(assets::t("team.byNeed")));
            assert!(text.contains(assets::t("team.role.coordinator")));
        } else if width < 800. {
            d.node(Role::Button, assets::t("team.collab"));
        }
        let run = bounds(&d.ctx, assets::t("workflow.run"));
        let field = d
            .node(Role::MultilineTextInput, assets::t("team.task"))
            .bounds()
            .unwrap();
        let settings = format!("{} · GPT 方案设计师", assets::t("team.memberSettings"));
        let first = bounds(&d.ctx, &settings);
        assert!(
            field.y1 < first.y0 && first.y1 < run.y0 && run.y1 <= f64::from(height) / zoom - 12.,
            "{name}: {field:?} {first:?} {run:?}"
        );
        if width > 1400. {
            assert!(field.width() > 900. && field.height() > 70., "{field:?}");
            d.click(Role::Button, &settings);
            settle(&mut d);
            d.node(
                Role::MultilineTextInput,
                &format!("{} · GPT 方案设计师", assets::t("team.supplement")),
            );
        } else {
            d.key(cpui::Key::Enter);
            settle(&mut d);
            let starts: Vec<_> = std::iter::from_fn(|| wire.try_recv().ok())
                .filter_map(|c| match c {
                    Command::Rpc(_, "workflows.start", p) => Some(p),
                    _ => None,
                })
                .collect();
            assert_eq!(starts.len(), 1, "{name}");
            assert_eq!(starts[0]["task"]["team"]["preview"], "eligible");
        }
    }
}

#[test]
fn quick_launch_keeps_an_empty_drafts_scope_and_discloses_hidden_confirmations() {
    use crate::backend::{Backend, Command};
    let mut app = with_magpie_team();
    super::files::gallery_settings(&mut app.0);
    app.0.snapshot_ready = true;
    let cwd = "C:/demo/Atlas/isolated-worktree";
    app.0.product.thread.as_mut().unwrap().cwd = Some(cwd.into());
    let (backend, mut wire) = Backend::recording();
    app.0.backend = Some(backend);
    let mut last = accepting_run();
    last.cwd = cwd.into();
    let run_team = last.team.as_mut().unwrap();
    run_team.mode = arco_proto::rpc::WorkflowTeamMode::Analysis;
    run_team.origin_thread_id = Some(app.0.selected.clone());
    run_team.context_messages = Some(8);
    app.0.workflow_updated(last);
    assert!(app.0.choose_workflow("wf-team"));
    let mut d = crate::test_driver::Driver::with_size(app, 1180., 900.);
    let settle = |d: &mut crate::test_driver::Driver<Fixture>| {
        for _ in 0..5 {
            d.frame();
        }
    };
    let mut next = |method| {
        std::iter::from_fn(|| wire.try_recv().ok())
            .find_map(|c| match c {
                Command::Rpc(id, m, p) if m == method => Some((id, p)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {method}"))
    };
    settle(&mut d);
    let (id, p) = next("workflows.previewTeam");
    let payload = |p: &serde_json::Value| {
        json!({"templateId":"wf-team","templateUpdatedAt":7,"cwd":cwd,"mode":"analysis","models":{},"policy":p["policy"],
    "members":[{"roleId":"coordinator","role":"coordinator","title":"方案协调者","agentId":"magpie","options":{"model":"claude/fable","mode":"auto"},"access":"asks","planNote":true,"needsConfirmation":true,"conditional":false},{"roleId":"ledger","role":"specialist","title":"方案设计师","agentId":"codex","options":{"model":"gpt-6.3-astra"},"access":"read","planNote":false,"needsConfirmation":false,"conditional":true}],
    "sendBackLimit":3,"acceptanceLimit":2,"token":"scoped"})
    };
    d.app.0.receive_reply(id, payload(&p));
    settle(&mut d);
    d.click(Role::CheckBox, assets::t("team.includeContext"));
    d.click(Role::ComboBox, assets::t("access.title"));
    settle(&mut d);
    d.click(Role::ListBoxOption, assets::t("team.access.read"));
    settle(&mut d);
    d.click(Role::Button, assets::t("common.cancel"));
    settle(&mut d);
    assert!(d.app.0.choose_workflow("wf-team"));
    settle(&mut d);
    let (id, p) = next("workflows.previewTeam");
    assert_eq!(p["policy"]["access"], "read");
    d.app.0.receive_reply(id, payload(&p));
    settle(&mut d);
    d.node(
        Role::Button,
        &format!("{} · 方案协调者", assets::t("team.memberSettings")),
    );
    d.node(
        Role::Button,
        &format!("{} · 方案设计师", assets::t("team.memberSettings")),
    );
    d.click(Role::MultilineTextInput, assets::t("team.task"));
    d.type_text("仅使用本次任务");
    settle(&mut d);
    assert!(
        d.node(Role::Button, assets::t("workflow.run"))
            .is_disabled()
    );
    d.key(cpui::Key::Enter);
    settle(&mut d);
    assert!(
        d.node(Role::Button, assets::t("workflow.run"))
            .is_disabled()
    );
    assert!(all_text(&d.ctx).contains(assets::t("team.needConfirmation")));
    save(&d.r, "team-chat-roster-confirm");
    d.click(
        Role::CheckBox,
        &assets::t("team.confirm").replace("{n}", "1"),
    );
    settle(&mut d);
    d.click(Role::Button, assets::t("workflow.run"));
    let (_, start) = next("workflows.start");
    assert_eq!(start["task"]["team"]["includeOriginContext"], false);
    assert_eq!(
        start["task"]["team"]["acknowledged"],
        json!(["coordinator"])
    );
    assert_eq!(start["task"]["team"]["policy"]["access"], "read");
}

#[test]
fn empty_mention_loads_recent_project_teams_and_clicks_only_open_the_preview() {
    use crate::backend::{Backend, Command};
    for specialist in [false, true] {
        let mut app = with_team("light");
        super::files::gallery_settings(&mut app.0);
        app.0.product.workflows.hide_entry = true;
        app.0.product.workflows.templates.clear();
        app.0.snapshot_ready = true;
        let parent = app.0.selected.clone();
        let mut recent = accepting_run();
        recent.cwd = "C:/demo/Atlas".into();
        recent.team.as_mut().unwrap().selection = Some(vec!["tests".into()]);
        let mut elsewhere = recent.clone();
        elsewhere.id = "elsewhere".into();
        elsewhere.template.id = "other".into();
        elsewhere.cwd = "C:/demo/Orchid".into();
        elsewhere.updated_at += 100;
        app.0.workflow_updated(recent);
        app.0.workflow_updated(elsewhere);
        let (backend, mut wire) = Backend::recording();
        app.0.backend = Some(backend);
        let mut d = crate::test_driver::Driver::with_size(app, 1330., 980.);
        let settle = |d: &mut crate::test_driver::Driver<Fixture>| {
            for _ in 0..4 {
                d.frame();
            }
        };
        settle(&mut d);
        d.click(Role::MultilineTextInput, assets::t("native.messageLabel"));
        d.type_text("保留草稿 @");
        settle(&mut d);
        let loads: Vec<_> = std::iter::from_fn(|| wire.try_recv().ok())
            .filter_map(|c| match c {
                Command::Rpc(id, "workflows.templates", _) => Some(id),
                _ => None,
            })
            .collect();
        assert_eq!(loads.len(), 1);
        let mut other = team();
        other.id = "other".into();
        other.name = "另一个团队".into();
        let other_roles = &mut other.team.as_mut().unwrap().specialists;
        other_roles.truncate(1);
        other_roles[0].title = "对账专员".into();
        let mut saved = team();
        saved.name = "支付排查".into();
        d.app
            .0
            .receive_reply(loads[0], json!({"templates":[other, saved]}));
        settle(&mut d);
        assert!(bounds(&d.ctx, "@支付排查").y0 < bounds(&d.ctx, "@测试专员").y0);
        assert!(bounds(&d.ctx, "@测试专员").y0 < bounds(&d.ctx, "@另一个团队").y0);
        if !specialist {
            save(&d.r, "team-empty-mention");
            // The composer also has a Teams button below this popup.
            let (_, tab) = d
                .nodes()
                .into_iter()
                .filter(|(_, n)| {
                    n.role() == Role::Button && n.label() == Some(assets::t("team.hub"))
                })
                .min_by(|(_, a), (_, b)| {
                    crate::test_driver::center(a)
                        .1
                        .total_cmp(&crate::test_driver::center(b).1)
                })
                .expect("full directory tab");
            d.click_node(&tab);
            settle(&mut d);
            d.node(Role::Button, "@对账专员");
        }
        d.click(
            Role::Button,
            if specialist {
                "@测试专员"
            } else {
                "@支付排查"
            },
        );
        settle(&mut d);
        assert_eq!(d.app.0.selected, parent);
        assert_eq!(d.app.0.drafts[&parent], "保留草稿 ");
        let mut previews = 0;
        while let Ok(command) = wire.try_recv() {
            if let Command::Rpc(_, method, params) = command {
                assert!(!matches!(
                    method,
                    "workflows.start"
                        | "workflows.startSpecialist"
                        | "threads.send"
                        | "threads.setOption"
                ));
                if method == "workflows.previewTeam" {
                    previews += 1;
                    assert_eq!(params["templateId"], "wf-team");
                    assert_eq!(
                        params["specialistId"].as_str(),
                        specialist.then_some("tests")
                    );
                    assert_eq!(params["policy"]["access"]["inherit"], parent);
                }
            }
        }
        assert_eq!(previews, 1);
        if specialist {
            d.click(Role::Button, assets::t("common.cancel"));
            settle(&mut d);
            d.click(Role::MultilineTextInput, assets::t("native.messageLabel"));
            d.key(cpui::Key::End);
            d.type_text("@");
            settle(&mut d);
            assert!(bounds(&d.ctx, "@测试专员").y0 < bounds(&d.ctx, "@支付排查").y0);
        }
    }
}

#[test]
fn mention_category_keeps_distinct_namesakes_and_only_one_shared_specialist() {
    use crate::{
        backend::{Backend, Command},
        workflows::Request,
    };
    let mut app = with_team("dark");
    super::files::gallery_settings(&mut app.0);
    app.0.snapshot_ready = true;
    let mut first = team();
    first.name = "支付审查".into();
    let roster = first.team.as_mut().unwrap();
    roster.specialists.retain(|role| role.id == "tests");
    roster.specialist_types = Some([("tests".into(), "Quality".into())].into());
    roster.specialist_aliases = Some([("tests".into(), "Scout".into())].into());
    let mut other = first.clone();
    other.id = "other".into();
    other.name = "退款审查".into();
    other.team.as_mut().unwrap().specialists[0]
        .options
        .insert("model".into(), "opus".into());
    let mut profile = first.clone();
    profile.id = "profile".into();
    profile.name = "独立资料".into();
    profile.team.as_mut().unwrap().profile_only = Some(true);
    let shared = profile
        .team
        .as_ref()
        .unwrap()
        .specialist_key(&profile, "tests");
    first.team.as_mut().unwrap().specialist_links = Some([("tests".into(), shared)].into());
    app.0.workflow_reply(
        Request::Templates,
        json!({"templates":[first, other, profile]}),
    );
    let (backend, mut wire) = Backend::recording();
    app.0.backend = Some(backend);
    let mut d = crate::test_driver::Driver::with_size(app, 1330., 980.);
    let settle = |d: &mut crate::test_driver::Driver<Fixture>| {
        for _ in 0..4 {
            d.frame();
        }
    };
    settle(&mut d);
    d.click(Role::MultilineTextInput, assets::t("native.messageLabel"));
    d.type_text("@qUaLiTy");
    settle(&mut d);
    let buttons = labels(&d.ctx, Role::Button);
    assert_eq!(
        buttons.iter().filter(|s| s.as_str() == "@测试专员").count(),
        2
    );
    assert!(!buttons.iter().any(|s| s == "@独立资料"));
    assert!(buttons.iter().any(|s| s == "@支付审查"));
    assert!(buttons.iter().any(|s| s == "@退款审查"));
    let nodes = d.nodes();
    let text = nodes
        .iter()
        .filter(|(_, n)| n.label() == Some("@测试专员"))
        .filter_map(|(_, n)| n.description())
        .collect::<Vec<_>>()
        .join("\n");
    for part in ["Scout", "独立资料", "退款审查", "Claude Opus", "Quality"] {
        assert!(text.contains(part), "missing {part}");
    }
    d.key(cpui::Key::Down);
    d.key(cpui::Key::Tab);
    settle(&mut d);
    let params = std::iter::from_fn(|| wire.try_recv().ok())
        .find_map(|c| match c {
            Command::Rpc(_, "workflows.previewTeam", params) => Some(params),
            _ => None,
        })
        .expect("keyboard selection opens the second namesake");
    assert_eq!(params["templateId"], "other");
    assert_eq!(params["specialistId"], "tests");
}

#[test]
fn mention_directory_stays_out_of_paste_and_code_and_keeps_the_draft_on_escape() {
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            // Keep even the image-paste check off the system clipboard.
            ui.copy_text("");
            self.0.render(ui);
        }
    }
    let mut app = with_team("light");
    super::files::gallery_settings(&mut app.0);
    app.0.snapshot_ready = true;
    app.0.workflow_reply(
        crate::workflows::Request::Templates,
        json!({"templates":[team()]}),
    );
    let (backend, _wire) = crate::backend::Backend::recording();
    app.0.backend = Some(backend);
    let parent = app.0.selected.clone();
    let mut d = crate::test_driver::Driver::with_size(Page(app.0), 1250., 930.);
    let settle = |d: &mut crate::test_driver::Driver<Page>| {
        for _ in 0..4 {
            d.frame();
        }
    };
    let visible = |d: &crate::test_driver::Driver<Page>| {
        labels(&d.ctx, Role::Button)
            .iter()
            .any(|s| s == "@测试专员")
    };
    settle(&mut d);
    d.click(Role::MultilineTextInput, assets::t("native.messageLabel"));
    d.ctx.input.shortcuts.push(cpui::Shortcut::command('v'));
    d.type_text("保留 @测试专员");
    settle(&mut d);
    assert!(!visible(&d));
    d.type_text(" `示例 @测试专员");
    settle(&mut d);
    assert!(!visible(&d));
    d.type_text("` @测试专员");
    settle(&mut d);
    assert!(visible(&d));
    d.key(cpui::Key::Escape);
    settle(&mut d);
    assert!(!visible(&d));
    assert_eq!(
        d.app.0.drafts[&parent],
        "保留 @测试专员 `示例 @测试专员` @测试专员"
    );
}

#[test]
fn per_launch_pins_replace_the_roster_only_after_the_updated_preview() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    let mut app = with_magpie_team();
    super::files::gallery_settings(&mut app.0);
    app.0.snapshot_ready = true;
    let cwd = "C:/demo/Atlas/isolated-worktree";
    app.0.product.thread.as_mut().unwrap().cwd = Some(cwd.into());
    let (backend, mut wire) = Backend::recording();
    app.0.backend = Some(backend);
    let mut template = team();
    template.name = "方案设计团队".into();
    let tm = template.team.as_mut().unwrap();
    tm.consensus = Some(true);
    tm.required_specialists = Some(vec!["ledger".into()]);
    tm.specialists.truncate(2);
    tm.specialists[0].title = "GPT 方案设计师".into();
    tm.specialists[1].title = "Claude 方案设计师".into();
    app.0.product.workflows.templates = vec![template.clone()];
    assert!(app.0.choose_workflow("wf-team"));
    let mut d = Driver::with_size(app, 1560., 1060.);
    let settle = |d: &mut Driver<Fixture>| {
        for _ in 0..5 {
            d.frame();
        }
    };
    let mut next = |method| {
        std::iter::from_fn(|| wire.try_recv().ok())
            .find_map(|c| match c {
                Command::Rpc(id, m, p) if m == method => Some((id, p)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {method}"))
    };
    let payload = |p: &serde_json::Value, token: &str| {
        json!({"templateId":"wf-team","templateUpdatedAt":7,"cwd":cwd,"mode":"analysis","models":{},"policy":p["policy"],
    "members":[{"roleId":"coordinator","role":"coordinator","title":"技术负责人","agentId":"magpie","options":{"model":"fable"},"access":"read","planNote":false,"needsConfirmation":false,"conditional":false},
        {"roleId":"ledger","role":"specialist","title":"GPT 方案设计师","agentId":"codex","options":{"model":"gpt-6.3-astra","effort":"xhigh"},"access":"read","planNote":false,"needsConfirmation":false,"conditional":false},
        {"roleId":"tests","role":"specialist","title":"Claude 方案设计师","agentId":"magpie","options":{"model":"claude/opus","effort":"max"},"access":"read","planNote":false,"needsConfirmation":false,"conditional":token=="first"}],
    "sendBackLimit":3,"acceptanceLimit":2,"token":token})
    };
    settle(&mut d);
    let (id, p) = next("workflows.previewTeam");
    d.app.0.receive_reply(id, payload(&p, "first"));
    settle(&mut d);
    d.click(Role::MultilineTextInput, assets::t("team.task"));
    d.type_text("对照实现和方案，分别列出证据，再核对分歧。");
    settle(&mut d);
    d.click(
        Role::Button,
        &format!("{} · Claude 方案设计师", assets::t("team.pinOnce")),
    );
    settle(&mut d);
    assert!(
        d.node(Role::Button, assets::t("workflow.run"))
            .is_disabled()
    );
    std::thread::sleep(std::time::Duration::from_millis(245));
    settle(&mut d);
    let (id, p) = next("workflows.previewTeam");
    assert_eq!(
        p["policy"]["requiredSpecialists"],
        json!(["ledger", "tests"])
    );
    d.app.0.receive_reply(id, payload(&p, "pinned"));
    settle(&mut d);
    d.node(
        Role::Button,
        &format!("{} · Claude 方案设计师", assets::t("team.unpinOnce")),
    );
    let label = format!(
        "{} · Claude 方案设计师",
        assets::t("workflow.sendBackLimit")
    );
    d.click(Role::SpinButton, &label);
    d.key(cpui::Key::Down);
    settle(&mut d);
    std::thread::sleep(std::time::Duration::from_millis(245));
    settle(&mut d);
    let (id, p) = next("workflows.previewTeam");
    assert_eq!(p["policy"]["specialistLimits"], json!({"tests":2}));
    d.app.0.receive_reply(id, payload(&p, "limited"));
    settle(&mut d);
    assert_eq!(d.node(Role::SpinButton, &label).numeric_value(), Some(2.));
    d.click(Role::MultilineTextInput, assets::t("team.task"));
    d.ctx.input.pointer = None;
    settle(&mut d);
    save(&d.r, "team-temporary-roster");
    d.click(Role::Button, assets::t("workflow.run"));
    let (_, p) = next("workflows.start");
    assert_eq!(
        p["task"]["team"]["policy"]["requiredSpecialists"],
        json!(["ledger", "tests"])
    );
    assert_eq!(p["task"]["team"]["preview"], "limited");
    assert_eq!(
        p["task"]["team"]["policy"]["specialistLimits"],
        json!({"tests":2})
    );
    assert_eq!(d.app.0.product.workflows.templates[0], template);
}

#[test]
fn compare_reports_uses_the_specialists_limits_and_links_to_each_session() {
    let mut app = with_team("light");
    let mut run = accepting_run();
    let saved = run.template.team.as_mut().unwrap();
    saved.consensus = Some(true);
    saved.specialists[0].title = "架构专员".into();
    let mut a = saved.specialists[0].clone();
    a.next = vec!["synthesis".into()];
    a.title = "架构专员".into();
    let mut b = saved.specialists[1].clone();
    b.next = a.next.clone();
    let mut join = saved.synthesis.clone();
    join.send_back = vec!["ledger".into(), "tests".into()];
    join.send_back_limit = 100;
    run.template.steps = vec![a, b, join];
    let t = run.team.as_mut().unwrap();
    t.mode = arco_proto::rpc::WorkflowTeamMode::Analysis;
    t.selection = Some(vec!["ledger".into(), "tests".into()]);
    t.send_back_notes.clear();
    run.status = arco_proto::rpc::WorkflowRunStatus::NeedsAttention;
    run.steps.truncate(3);
    for (i, (id, body)) in [
        ("ledger", "同一请求重试时应沿用原 ID。"),
        ("tests", "需要先验证重启后能否找回原 ID。"),
        (
            "synthesis",
            "分歧集中在持久化时点，请补充重启后的恢复依据。",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        run.steps[i].step_id = id.into();
        run.steps[i].result = Some(body.into());
    }
    run.steps[1].sent_back = 3;
    run.steps[2].status = arco_proto::rpc::WorkflowStepStatus::NeedsAttention;
    run.steps[2].rounds = 4;
    run.steps[2].send_back_used = 3;
    run.attention=vec![arco_proto::rpc::WorkflowAttention{step_id:"synthesis".into(),remedy:arco_proto::rpc::WorkflowRemedy::Decide,reason:"测试专员已退回 3/3 次。重启后能否复用原 ID 仍缺少验证，请决定是否保留这条分歧交付，或请相关专员继续核对。".into()}];
    let (backend, mut wire) = crate::backend::Backend::recording();
    app.0.backend = Some(backend);
    app.0.workflow_updated(run);
    app.0.product.workflows.page = Some(Page::Run("run-team".into()));
    let mut d = crate::test_driver::Driver::with_size(app, 1550., 1100.);
    for _ in 0..5 {
        d.frame();
    }
    save(&d.r, "team-comparison");
    let text = all_text(&d.ctx);
    assert!(
        text.contains("同一请求重试时应沿用原 ID。")
            && text.contains("需要先验证重启后能否找回原 ID。")
    );
    assert!(text.contains("3/3"));
    d.click(Role::TextInput, assets::t("team.sendBackReason"));
    d.type_text("请核对恢复时点");
    d.frame();
    assert!(
        d.node(Role::Button, assets::t("workflow.sendBack"))
            .is_disabled()
    );
    d.click(Role::ComboBox, assets::t("workflow.sendBackTargets"));
    d.frame();
    d.click(Role::ListBoxOption, "测试专员");
    d.frame();
    d.click(Role::Button, assets::t("workflow.sendBack"));
    let req = std::iter::from_fn(|| wire.try_recv().ok())
        .find_map(|cmd| match cmd {
            crate::backend::Command::Rpc(_, "workflows.decide", p) => Some(p),
            _ => None,
        })
        .expect("manual return");
    assert_eq!(req["decision"]["send_back_to"]["target"], "tests");
    assert_eq!(req["note"], "请核对恢复时点");
}

#[test]
fn quick_routes_explain_the_result_and_wait_for_the_same_preview() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    let mut app = with_magpie_team();
    super::files::gallery_settings(&mut app.0);
    app.0.snapshot_ready = true;
    let cwd = "C:/demo/Atlas/isolated-worktree";
    app.0.product.thread.as_mut().unwrap().cwd = Some(cwd.into());
    let (backend, mut wire) = Backend::recording();
    app.0.backend = Some(backend);
    assert!(app.0.choose_workflow("wf-team"));
    let mut d = Driver::with_size(app, 1500., 1020.);
    let settle = |d: &mut Driver<Fixture>| {
        for _ in 0..5 {
            d.frame();
        }
    };
    let mut next = || {
        std::iter::from_fn(|| wire.try_recv().ok())
            .find_map(|c| match c {
                Command::Rpc(id, "workflows.previewTeam", p) => Some((id, p)),
                Command::Rpc(_, "workflows.start", _) => {
                    panic!("a strategy choice must not dispatch")
                }
                _ => None,
            })
            .expect("preview")
    };
    let mut members = vec![
        json!({"roleId":"ledger","role":"specialist","title":"交易专员","agentId":"codex","options":{"model":"gpt-6.3-astra"},"access":"read","planNote":false,"needsConfirmation":false,"conditional":false}),
        json!({"roleId":"tests","role":"specialist","title":"测试专员","agentId":"codex","options":{"model":"gpt-6.3-astra"},"access":"read","planNote":false,"needsConfirmation":false,"conditional":false}),
        json!({"roleId":"synthesis","role":"synthesis","title":"汇总结论","agentId":"magpie","options":{"model":"opus"},"access":"read","planNote":false,"needsConfirmation":false,"conditional":false}),
    ];
    let payload = |p: &serde_json::Value, members: &[serde_json::Value]| json!({"templateId":"wf-team","templateUpdatedAt":7,"cwd":cwd,"mode":"analysis","models":{},"policy":p["policy"],"members":members,"sendBackLimit":3,"acceptanceLimit":2,"token":p["policy"]["route"]});
    members.push(json!({"roleId":"coordinator","role":"coordinator","title":"技术负责人","agentId":"magpie","options":{"model":"fable"},"access":"read","planNote":false,"needsConfirmation":false,"conditional":false}));
    settle(&mut d);
    let (id, p) = next();
    d.app.0.receive_reply(id, payload(&p, &members));
    settle(&mut d);
    assert!(all_text(&d.ctx).contains(assets::t("team.needTask")));
    assert!(!labels(&d.ctx, Role::Slider).contains(&assets::t("settings.chatWidth").to_string()));
    d.click(Role::MultilineTextInput, assets::t("team.task"));
    d.type_text("核对退款与重试路径");
    settle(&mut d);
    for (key, value, hint, all) in [
        ("team.delegate", "delegate", "team.hintDelegate", false),
        ("team.consult", "consult", "team.hintConsult", true),
        (
            "team.parallel_review",
            "parallel_review",
            "team.hintParallel",
            true,
        ),
        ("team.adaptive", "adaptive", "team.hintAdaptive", false),
    ] {
        let option = d.node(Role::RadioButton, assets::t(key));
        assert!(!option.is_disabled(), "{key} should accept a selection");
        d.click_node(&option);
        settle(&mut d);
        if !d
            .node(Role::Button, assets::t("workflow.run"))
            .is_disabled()
        {
            save(&d.r, "route-unexpected");
            panic!(
                "route {key}, before {:?}, after {:?}: {}",
                option.bounds(),
                d.node(Role::RadioButton, assets::t(key)).bounds(),
                all_text(&d.ctx)
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(245));
        settle(&mut d);
        let (id, p) = next();
        assert_eq!(p["policy"]["route"], value);
        assert_eq!(p["policy"]["access"]["inherit"], d.app.0.selected);
        d.app
            .0
            .receive_reply(id, payload(&p, &members[..if all { 3 } else { 4 }]));
        settle(&mut d);
        let text = all_text(&d.ctx);
        assert!(text.contains(assets::t(hint)), "{key}: {text}");
        assert_eq!(text.contains(assets::t("team.allParticipate")), all);
        assert_eq!(text.contains("技术负责人"), !all);
        assert!(
            !d.node(Role::Button, assets::t("workflow.run"))
                .is_disabled()
        );
        if all && value == "consult" {
            save(&d.r, "team-chat-direct-consult");
        }
    }
}

#[test]
fn delivery_is_scoped_to_one_revision_and_never_sends_on_read_or_retry() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    let mut app = with_team("light");
    let mut run = accepting_run();
    run.status = arco_proto::rpc::WorkflowRunStatus::Done;
    run.steps.last_mut().unwrap().status = arco_proto::rpc::WorkflowStepStatus::Done;
    run.team.as_mut().unwrap().origin_thread_id = Some("source".into());
    app.0.workflow_updated(run.clone());
    app.0.product.workflows.page = Some(Page::Run(run.id.clone()));
    let (backend, mut wire) = Backend::recording();
    app.0.backend = Some(backend);
    let mut d = Driver::with_size(app, 1440., 990.);
    let settle = |d: &mut Driver<Fixture>| {
        for _ in 0..5 {
            d.frame();
        }
    };
    let mut calls = || {
        std::iter::from_fn(|| wire.try_recv().ok())
            .filter_map(|c| match c {
                Command::Rpc(id, "workflows.delivery", p) => Some((id, p)),
                Command::Rpc(_, "workflows.sendResult", _) => {
                    panic!("opening reports must not send")
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    settle(&mut d);
    let first = calls();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].1["runVersion"], run.updated_at);
    run.updated_at += 1;
    d.app.0.workflow_updated(run.clone());
    settle(&mut d);
    let second = calls();
    assert_eq!(second.len(), 1);
    d.app.0.receive_reply(
        first[0].0,
        json!({"runId":run.id,"runVersion":run.updated_at-1,"reports":[]}),
    );
    d.app
        .0
        .reject_reply(second[0].0, "busy".into(), "busy".into());
    settle(&mut d);
    assert!(calls().is_empty());
    d.click(Role::Button, assets::t("common.retry"));
    settle(&mut d);
    let retry = calls();
    assert_eq!(retry.len(), 1);
    let href = "docs/payment-retry.md";
    d.app.0.receive_reply(retry[0].0,json!({"runId":run.id,"runVersion":run.updated_at,"reports":[
        {"stepId":"author","title":"作者","terminal":true,"truncated":false,"body":"重复请求已复用同一幂等键。\n\n## 异常恢复\n\n恢复后先核对原订单状态，再发起后续操作。","links":[href]},
        {"stepId":"verify","title":"验证","terminal":false,"truncated":false,"body":"已核对恢复路径。","links":[]}
    ]}));
    settle(&mut d);
    d.node(Role::Button, href);
    assert!(all_text(&d.ctx).contains(assets::t("team.hostNotRun")));
    save(&d.r, "delivery-summary");
    d.click(
        Role::Button,
        &format!("{} · 作者", assets::t("team.deliveryBody")),
    );
    settle(&mut d);
    d.node(
        Role::Button,
        &format!("{} · 作者", assets::t("item.showLess")),
    );
    save(&d.r, "delivery-report-open");
    assert!(calls().is_empty());
}
