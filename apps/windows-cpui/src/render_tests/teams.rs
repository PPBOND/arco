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
        assert_eq!(
            d.node(Role::Button, assets::t("workflow.run"))
                .is_disabled(),
            saved
        );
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
    d.click(Role::Button, assets::t("workflow.addAgentStep"));
    settle(&mut d);
    d.click(Role::Button, assets::t("workflow.addHumanStep"));
    settle(&mut d);
    save(&d.r, "team-custom-graph");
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
        assert!(!labels(&state, Role::Button).contains(&team().name));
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
