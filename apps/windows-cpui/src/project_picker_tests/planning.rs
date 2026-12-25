use super::*;

/// What an agent's adapter reports, with `danger` where safeguards are off.
pub(super) fn access_options(app: &mut Conversation, modes: serde_json::Value) {
    let pick = |value: &str, name: &str| json!({"value":value,"name":name,"description":null,"group":null});
    let mut options = vec![
        json!({"id":"model","name":"Model","description":null,"category":"model",
         "currentValue":"gpt-6.1-sol","choices":[pick("gpt-6.1-sol", "GPT-6.1-Sol")]}),
        json!({"id":"effort","name":"Effort","description":null,"category":"thought_level",
         "currentValue":"high","choices":[pick("low", "low"), pick("high", "high")]}),
    ];
    options.extend(modes.as_array().unwrap().iter().cloned());
    app.product.options = serde_json::from_value(json!(options)).unwrap();
}

#[test]
fn planning_is_separate_from_access_and_speed_stays_in_the_model_picker() {
    shared_plan_and_access();

    // A sandbox, an approval policy and a collaboration mode, as Codex reports them.
    let (mut app, _commands) = fixture(false, "zh");
    access_options(
        &mut app,
        json!([
            {"id":"serviceTier","name":"Speed","description":null,"category":"other","currentValue":"default",
             "choices":[level("default", "Standard", false), level("priority", "Fast", false),
                level("ultrafast", "Ultrafast", false)]},
            {"id":"mode","name":"Collaboration mode","description":null,"category":"mode",
             "currentValue":"default","choices":[level("plan", "Plan", false), level("default", "Default", false)]},
            {"id":"approvalPolicy","name":"Approval policy","description":null,"category":"mode",
             "currentValue":"never","choices":[level("on-request", "On request", false),
                level("never", "Never ask", true)]},
            {"id":"sandbox","name":"Sandbox","description":null,"category":"mode",
             "currentValue":"danger-full-access","choices":[level("read-only", "Read only", false),
                level("workspace-write", "Workspace", false),
                level("danger-full-access", "Full access", true)]},
        ]),
    );
    let mut d = driver(app, 1152., 720.);
    assert_access_menu(&mut d);
    let label = d
        .nodes()
        .into_iter()
        .find(|(_, n)| n.role() == Role::Label && n.value() == Some("Plan"))
        .expect("The Plan label is visible even when off")
        .1;
    d.click_node(&label);
    settle(&mut d);
    assert_eq!(d.app.0.product.options[3].current_value, "plan");
    assert!(has(&d, Role::Button, "Full access"));
    assert_eq!(
        d.node(Role::Switch, "Plan").toggled(),
        Some(cpui::accesskit::Toggled::True)
    );
    assert_eq!(d.app.0.product.options[4].current_value, "never");
    assert_eq!(
        d.app.0.product.options[5].current_value,
        "danger-full-access"
    );
    save(&mut d, "access-codex-plan");
    d.click(Role::Switch, "Plan");
    settle(&mut d);
    assert_eq!(d.app.0.product.options[3].current_value, "default");
    assert_eq!(d.app.0.product.options[4].current_value, "never");
    assert_eq!(
        d.app.0.product.options[5].current_value,
        "danger-full-access"
    );
    d.click(Role::Button, "GPT-6.1-Sol High");
    settle(&mut d);
    for tier in ["Standard", "Fast", "Ultrafast"] {
        assert!(has(&d, Role::RadioButton, tier), "{tier}");
    }
    save(&mut d, "access-model-speed-tiers");
}

/// Pi never asks by itself, so what it may do comes from Arco and speaks the user's language.
#[test]
fn pi_offers_what_it_may_do_without_asking() {
    for (dark, name) in [(false, "access-pi"), (true, "access-pi-dark")] {
        let (mut app, mut commands) = fixture(dark, "zh");
        app.product.agent = "pi".into();
        access_options(
            &mut app,
            json!([{"id":"access","name":"Permissions","description":null,"category":"mode",
                "currentValue":"never","choices":[level("ask", "Ask every time", false),
                    level("accept-edits", "Accept edits", false),
                    level("never", "Never ask", true)]}]),
        );
        let mut d = driver(app, 1152., 720.);
        // As when an answer of the core arrives.
        let options = std::mem::take(&mut d.app.0.product.options);
        d.app.0.product.replace_options(options);
        settle(&mut d);
        d.click(Role::Button, "从不询问");
        settle(&mut d);
        save(&mut d, name);
        while commands.try_recv().is_ok() {}
        let label = d
            .nodes()
            .into_iter()
            .find(|(_, n)| {
                let texts = [n.label(), n.value()];
                texts
                    .iter()
                    .flatten()
                    .any(|text| text.starts_with("自动接受编辑"))
            })
            .expect("the level between the two")
            .1;
        d.click_node(&label);
        settle(&mut d);
        assert_eq!(d.app.0.product.options[2].current_value, "accept-edits");
        assert!(has(&d, Role::Button, "自动接受编辑"));
        save(&mut d, &format!("{name}-edits"));
    }
}

fn shared_plan_and_access() {
    // A permission mode with planning among its levels, as Claude Code reports it.
    let (mut app, _commands) = fixture(false, "zh");
    access_options(
        &mut app,
        json!([
            {"id":"speed","name":"Speed","description":null,"category":"other","currentValue":"standard",
             "choices":[level("standard", "Standard", false), level("fast", "Fast", false)]},
            {"id":"mode","name":"Permission mode","description":null,"category":"mode",
             "currentValue":"bypassPermissions","choices":[
                level("default", "Default", false), level("acceptEdits", "Accept edits", false),
                level("plan", "Plan", false), level("auto", "Auto", false),
                level("bypassPermissions", "Bypass permissions", true)]},
        ]),
    );
    let mut d = driver(app, 1152., 720.);
    assert!(has(&d, Role::Button, "Bypass permissions"));
    assert!(!has(&d, Role::Button, t("composer.moreOptions")));
    d.click(Role::Button, "Bypass permissions");
    settle(&mut d);
    assert!(!has(&d, Role::ListBoxOption, "Plan"));
    for name in ["Default", "Accept edits", "Auto", "Bypass permissions"] {
        let row = d.node(Role::ListBoxOption, name).bounds().unwrap();
        assert!(
            row.height() >= 43.5,
            "{name} keeps its line of what it allows: {row:?}"
        );
    }
    save(&mut d, "access-permission-mode");
    d.click(Role::ListBoxOption, "Accept edits");
    settle(&mut d);
    assert_eq!(d.app.0.product.options[3].current_value, "acceptEdits");
    assert!(has(&d, Role::Button, "Accept edits"));
    d.click(Role::Button, "GPT-6.1-Sol High");
    settle(&mut d);
    assert!(has(&d, Role::Switch, "Fast"));
}

fn level(value: &str, name: &str, danger: bool) -> Value {
    json!({"value":value,"name":name,"description":format!("What {name} allows"),"group":null,"danger":danger})
}

fn assert_access_menu(d: &mut Driver<Page>) {
    assert!(has(d, Role::Button, "Full access"));
    for other in [
        "Never ask",
        "Default",
        "Standard",
        t("composer.moreOptions"),
    ] {
        assert!(
            !has(d, Role::Button, other),
            "{other} is not a control of its own"
        );
    }
    d.click(Role::Button, "Full access");
    settle(d);
    for name in [
        "Read only",
        "Workspace",
        "Full access",
        "On request",
        "Never ask",
    ] {
        assert!(has(d, Role::ListBoxOption, name), "{name}");
    }
    save(d, "access-sandbox-approval");
    assert_eq!(
        d.nodes()
            .iter()
            .filter(|(_, n)| n.role() == Role::Switch && n.label() == Some("Plan"))
            .count(),
        1
    );
    assert!(!has(d, Role::ListBoxOption, "Plan"));
    d.key(Key::Escape);
    settle(d);
}

pub(super) fn shared_mode_fixture(
    dark: bool,
    value: &str,
) -> (Conversation, UnboundedReceiver<Command>) {
    let (mut app, commands) = fixture(dark, "zh");
    app.product.agent = "antigravity".into();
    app.product.agents[0].id = app.product.agent.clone();
    app.product.agents[0].name = "Antigravity".into();
    app.product.prefs["chatFontSize"] = json!(15.5);
    access_options(
        &mut app,
        json!([{
            "id":"mode", "name":"Mode", "category":"mode", "currentValue":value,
            "choices":[
                {"value":"default","name":"Default","description":"Ask before edits and commands, per your permission settings."},
                {"value":"accept-edits","name":"Accept edits","description":"Approve file edits in the workspace without asking. Ask before running commands."},
                {"value":"plan","name":"Plan","description":"Plan carefully before executing a task."},
                {"value":"turbo","name":"Turbo","description":"Auto-approve permission requests in default mode; questions still prompt.","danger":true}
            ]
        }]),
    );
    app.product.options[0].choices[0].name = "Gemini 4 Neon".into();
    (app, commands)
}

#[test]
fn shared_planning_mode_wraps_access_details_and_never_restores_turbo() {
    use cpui::accesskit::Toggled;
    for (dark, width) in [(false, 1024.), (true, 550.), (false, 390.)] {
        let (app, _commands) = shared_mode_fixture(dark, "default");
        let mut d = driver(crate::render_tests::unscaled(app), width, 720.);
        let plan = d.node(Role::Switch, "Plan").bounds().unwrap();
        let mode = d.node(Role::Button, "Default").bounds().unwrap();
        let chip = d.node(Role::Button, "Gemini 4 Neon High").bounds().unwrap();
        assert!(
            mode.x1 <= plan.x0
                && plan.x1 <= chip.x0
                && (mode.y0 + mode.y1 - plan.y0 - plan.y1).abs() < 2.
                && (plan.y0 + plan.y1 - chip.y0 - chip.y1).abs() < 2.,
            "{width}: {mode:?} {plan:?} {chip:?}"
        );
        assert_eq!(d.node(Role::Switch, "Plan").toggled(), Some(Toggled::False));
        save(&mut d, &format!("agy-default-{width}"));
        let send = d.node(Role::Button, t("composer.send")).bounds().unwrap();
        assert!(chip.x1 < send.x0 && send.x1 <= f64::from(width));
        d.click(Role::Button, "Default");
        settle(&mut d);
        assert!(!has(&d, Role::ListBoxOption, "Plan"));
        let mut bottom = 0.;
        for name in ["Default", "Accept edits", "Turbo"] {
            let row = d.node(Role::ListBoxOption, name).bounds().unwrap();
            assert!(
                row.x0 >= 0. && row.x1 <= width as f64 + 1. && row.y0 >= bottom - 1.,
                "{width} {name} {row:?}"
            );
            if name != "Default" {
                assert!(row.height() > 48., "wrap {name}: {row:?}");
            }
            bottom = row.y1;
        }
        save(&mut d, &format!("agy-access-{width}"));
        d.click(Role::ListBoxOption, "Turbo");
        settle(&mut d);
        assert!(has(&d, Role::Button, "Turbo"));
        d.click(Role::Switch, "Plan");
        settle(&mut d);
        assert_eq!(d.app.0.product.options[2].current_value, "plan");
        assert!(!has(&d, Role::Button, "Turbo"));
        assert!(has(&d, Role::Button, t("settings.permissions")));
        assert_eq!(d.node(Role::Switch, "Plan").toggled(), Some(Toggled::True));
        let on = d.node(Role::Switch, "Plan").bounds().unwrap();
        assert_eq!(on, plan, "{width}: the switch stays in place");
        save(&mut d, &format!("agy-plan-{width}"));
        d.click(Role::Switch, "Plan");
        settle(&mut d);
        assert_eq!(d.app.0.product.options[2].current_value, "default");
        d.click(Role::Switch, "Plan");
        settle(&mut d);
        d.click(Role::Button, t("settings.permissions"));
        settle(&mut d);
        d.click(Role::ListBoxOption, "Accept edits");
        settle(&mut d);
        assert_eq!(d.app.0.product.options[2].current_value, "accept-edits");
        assert_eq!(d.node(Role::Switch, "Plan").toggled(), Some(Toggled::False));
    }
}

#[test]
fn read_only_history_replaces_cached_controls_and_starts_in_the_same_project() {
    for (dark, width) in [(false, 1024.), (true, 390.)] {
        let (mut app, mut commands) = shared_mode_fixture(dark, "default");
        let thread: arco_proto::ThreadSummary = serde_json::from_value(json!({
            "id":"antigravity:saved","nativeId":"saved","agentId":"antigravity",
            "title":"Saved","cwd":CWD,"source":"cli","status":"idle","updatedAt":0,
            "live":false,"resumable":false,"childCount":0,"archived":false
        }))
        .unwrap();
        app.selected = thread.id.clone();
        app.product.cwd = "C:/other".into();
        app.product.thread = Some(thread);
        app.product.new_thread_open = false;
        app.drafts.insert(app.selected.clone(), "preserved".into());
        let mut d = driver(app, width, 720.);
        assert!(!has(&d, Role::Switch, "Plan"));
        assert!(!has(&d, Role::Button, "Default"));
        assert!(!has(&d, Role::Button, "Gemini 4 Neon High"));
        assert!(!has(&d, Role::MultilineTextInput, t("native.messageLabel")));
        let new = t("sidebar.newThreadIn").replace("{name}", "arco");
        let bounds = d.node(Role::Button, &new).bounds().unwrap();
        assert!(bounds.x1 <= width as f64 && bounds.y1 <= 720.);
        save(&mut d, &format!("read-only-{width}"));
        d.app.0.change_option("mode", "plan");
        assert_eq!(d.app.0.product.options[2].current_value, "default");
        d.click(Role::Button, &new);
        settle(&mut d);
        assert!(d.app.0.selected.is_empty());
        assert_eq!(d.app.0.product.cwd, CWD);
        assert_eq!(d.app.0.product.agent, "antigravity");
        assert_eq!(d.app.0.drafts["antigravity:saved"], "preserved");
        assert!(
            !rpcs(&mut commands)
                .iter()
                .any(|(_, method, _)| *method == "threads.setOption")
        );
    }
}

#[test]
fn planning_changes_only_one_option_on_a_live_thread_and_reverts_on_rejection() {
    let (mut app, mut commands) = shared_mode_fixture(false, "accept-edits");
    let thread:arco_proto::ThreadSummary=serde_json::from_value(json!({"id":"antigravity:open","nativeId":"open","agentId":"antigravity","title":"Open","cwd":CWD,"source":"cli","status":"idle","updatedAt":0,"live":true,"resumable":true,"childCount":0,"archived":false})).unwrap();
    app.selected = thread.id.clone();
    app.upsert(vec![thread.clone()]);
    app.product.thread = Some(thread);
    app.product.new_thread_open = false;
    let mut d = driver(app, 1024., 720.);
    rpcs(&mut commands);
    d.click(Role::Switch, "Plan");
    settle(&mut d);
    let edits = rpcs(&mut commands);
    let [(id, "threads.setOption", params)] = edits.as_slice() else {
        panic!("unexpected requests: {edits:?}")
    };
    assert_eq!(
        params,
        &json!({"threadId":"antigravity:open","optionId":"mode","value":"plan"})
    );
    d.app
        .0
        .reject_reply(*id, "unsupported".into(), "Mode unavailable".into());
    settle(&mut d);
    assert!(has(&d, Role::Button, "Accept edits"));
    assert_eq!(
        d.node(Role::Switch, "Plan").toggled(),
        Some(cpui::accesskit::Toggled::False)
    );
}
