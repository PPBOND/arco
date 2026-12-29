use super::*;

pub(super) fn picker_options(app: &mut Conversation) {
    let model = |value: &str, name: &str, description: &str| json!({"value":value,"name":name,"description":description,"group":null});
    let effort = |value: &str, description: &str| json!({"value":value,"name":value,"description":description,"group":null});
    app.product.options = serde_json::from_value(json!([
        {"id":"model","name":"Model","description":null,"category":"model",
         "currentValue":"gpt-6.1-sol","choices":[
            model("gpt-6.1-sol", "GPT-6.1-Sol", "Latest frontier agentic coding model."),
            model("gpt-6.1-mini", "GPT-6.1-Mini", "Smaller, faster and cheaper."),
            model("gpt-6-codex", "GPT-6-Codex (1M context)", "Optimized for long agentic coding tasks."),
            model("gpt-6", "GPT-6", "Broad world knowledge with strong general reasoning."),
            model("gpt-5.5", "GPT-5.5", "Previous generation, kept for teams that pinned it in their configuration."),
            model("gpt-5.5-mini", "GPT-5.5-Mini", "Previous generation, smaller."),
         ]},
        {"id":"reasoning_effort","name":"Reasoning effort","description":null,
         "category":"thought_level","currentValue":"high","choices":[
            effort("low", "Fast responses with lighter reasoning"),
            effort("medium", "Balances speed and reasoning depth"),
            effort("high", "Greater reasoning depth for complex problems"),
            effort("xhigh", "Extra high reasoning depth for complex problems"),
            effort("max", "Maximum reasoning depth"),
            effort("ultra", "Reasoning without a budget"),
         ]},
        {"id":"serviceTier","name":"Speed","description":null,"category":"other",
         "currentValue":"default","choices":[
            model("default", "Standard", ""),
            model("priority", "Fast", "Faster responses at a higher cost."),
         ]},
    ]))
    .unwrap();
}

#[test]
fn magpie_first_open_lists_the_gateway_models_without_a_load_action() {
    let (mut app, mut commands) = fixture(false, "zh");
    let mut magpie = app.product.agents[0].clone();
    magpie.id = "magpie".into();
    magpie.name = "Magpie".into();
    magpie.kind = arco_proto::AgentKind::Acp;
    app.product.agents.push(magpie);
    app.select_new_agent("magpie".into());
    let (request, _, params) = rpcs(&mut commands)
        .into_iter()
        .find(|(_, method, _)| *method == "agents.options")
        .unwrap();
    assert_eq!(params["agentId"], "magpie");
    assert_eq!(params["prepare"], false);
    let mut d = driver(app, 1152., 720.);
    d.click(Role::Button, "Magpie");
    settle(&mut d);
    assert!(!has(&d, Role::MenuItem, t("composer.loadOptions")));
    save(&mut d, "magpie-loading");
    let names = ["Opus 5.6", "Sonnet 5.6", "Fable 5.2", "Opus 5.5"];
    let choices: Vec<_> = names
        .iter()
        .map(|name| json!({"name":name,"value":name}))
        .collect();
    d.app.0.receive_reply(request, json!({
        "options":[{"id":"model","name":"Model","category":"model","currentValue":names[0],"choices":choices}],
        "commands":[], "needsSession":false
    }));
    settle(&mut d);
    save(&mut d, "magpie-first-open");
    assert_eq!(d.app.0.product.options[0].choices.len(), names.len());
    for name in names {
        assert!(has(&d, Role::ListBoxOption, name), "{name}");
    }
}

#[test]
fn the_model_picker_lists_four_models_then_more_and_the_effort_as_segments() {
    for dark in [false, true] {
        let theme = if dark { "dark" } else { "light" };
        let (mut app, _commands) = fixture(dark, "zh");
        picker_options(&mut app);
        let mut d = driver(app, 1152., 720.);
        select_model(&mut d);
        // The speed tier is a switch in the picker, not one more control in the tray.
        assert!(has(&d, Role::Switch, "Fast"));
        assert!(!has(&d, Role::Button, t("composer.moreOptions")));
        save(&mut d, &format!("model-picker-{theme}"));
        // Up and Down reach the models as they reach menu items.
        d.key(Key::Down);
        assert_eq!(
            d.ctx.accessibility().focus,
            d.id(Role::ListBoxOption, "GPT-6.1-Sol")
        );
        d.key(Key::Down);
        assert_eq!(
            d.ctx.accessibility().focus,
            d.id(Role::ListBoxOption, "GPT-6.1-Mini")
        );
        d.click(Role::MenuItem, t("composer.moreModels"));
        settle(&mut d);
        let older = d.node(Role::ListBoxOption, "GPT-5.5").bounds().unwrap();
        assert!(
            older.width() <= 260.5,
            "the flyout keeps its width: {older:?}"
        );
        save(&mut d, &format!("model-picker-more-{theme}"));
        d.click(Role::RadioButton, "Low");
        settle(&mut d);
        assert_eq!(d.app.0.product.options[1].current_value, "low");
        assert!(
            has(&d, Role::ListBoxOption, "GPT-6.1-Mini"),
            "choosing an effort keeps the picker open"
        );
        d.click(Role::Switch, "Fast");
        settle(&mut d);
        assert_eq!(d.app.0.product.options[2].current_value, "priority");
        assert!(
            has(&d, Role::ListBoxOption, "GPT-6.1-Mini"),
            "the switch keeps the picker open"
        );
        d.click(Role::ListBoxOption, "GPT-6.1-Mini");
        settle(&mut d);
        assert_eq!(d.app.0.product.options[0].current_value, "gpt-6.1-mini");
    }
}

fn select_model(d: &mut crate::test_driver::Driver<crate::project_picker_tests::Page>) {
    d.click(Role::Button, "GPT-6.1-Sol High");
    settle(d);
    for name in [
        "GPT-6.1-Sol",
        "GPT-6.1-Mini",
        "GPT-6-Codex (1M context)",
        "GPT-6",
    ] {
        let row = d.node(Role::ListBoxOption, name).bounds().unwrap();
        assert!(row.height() >= 43.5, "{name}: {row:?}");
        assert!(row.width() <= 420.5, "{name}: {row:?}");
    }
    assert!(
        !has(d, Role::ListBoxOption, "GPT-5.5"),
        "the rest wait under More models"
    );
    // Six levels still share one row of segments, under their own label.
    let low = d.node(Role::RadioButton, "Low").bounds().unwrap();
    for level in ["Low", "Medium", "High", "Xhigh", "Max", "Ultra"] {
        let segment = d.node(Role::RadioButton, level).bounds().unwrap();
        assert!((segment.y0 - low.y0).abs() < 0.5, "{level}: {segment:?}");
    }
}

#[test]
fn switching_codex_accounts_keeps_model_rows_and_seven_effort_segments() {
    let account = "codex-0123456789abcdef";
    let (mut d, mut rx) = super::composer::existing_picker(true);
    let product = &mut d.app.0.product;
    let mut other = product.agents[0].clone();
    other.id = account.into();
    other.name = "Codex · Work".into();
    product.agents.push(other);
    product.options[1]
        .choices
        .push(serde_json::from_value(json!({"value":"persistent","name":"persistent"})).unwrap());
    let mut rows: Vec<_> = product.options[0]
        .choices
        .iter()
        .enumerate()
        .map(|(i, choice)| {
            json!({
                "agentId":account,"account":"Work","optionId":"model","model":choice.value,
                "label":choice.name,"version":"fixture","active":i == 0,
                "description":choice.description,"settings":&product.options[1..]
            })
        })
        .collect();
    // Exercise the searchable, virtualized list on the other account.
    for id in ["gpt-6.2-astra", "gpt-6.3-astra"] {
        rows.push(
            json!({"agentId":account,"optionId":"model","model":id,"label":id,"version":"fixture"}),
        );
    }
    d.click(Role::Button, "GPT-6.1-Sol High");
    settle(&mut d);
    let layout = |d: &Driver<Page>| {
        let row = d.node(Role::ListBoxOption, "GPT-6.1-Sol").bounds().unwrap();
        let low = d.node(Role::RadioButton, "Low").bounds().unwrap();
        let last = d.node(Role::RadioButton, "Persistent").bounds().unwrap();
        assert_eq!(low.y0, last.y0);
        (row.width(), row.height(), last.x1 - low.x0)
    };
    let native = layout(&d);
    save(&mut d, "codex-current");
    d.click(Role::Button, "切换智能体");
    settle(&mut d);
    let request = rpcs(&mut rx)
        .into_iter()
        .find(|(_, method, _)| *method == "conversations.targets")
        .unwrap()
        .0;
    d.app.0.receive_reply(request, json!(rows));
    settle(&mut d);
    d.click(Role::Button, "Codex · Work");
    settle(&mut d);
    save(&mut d, "codex-work");
    assert_eq!(layout(&d), native);
    d.click(Role::RadioButton, "Persistent");
    settle(&mut d);
    let app = &d.app.0;
    let target = &app.product.continuity.routes[&app.selected].target;
    assert_eq!(target.agent_id, account);
    assert_eq!(target.inference["reasoning_effort"], "persistent");
    assert_eq!(app.product.options[1].current_value, "high");
}

#[test]
fn the_model_picker_fits_a_narrow_window() {
    let width = 380.;
    let (mut app, _commands) = fixture(false, "zh");
    picker_options(&mut app);
    let mut d = driver(app, width, 720.);
    d.click(Role::Button, "GPT-6.1-Sol High");
    settle(&mut d);
    for name in ["GPT-6.1-Sol", "GPT-6-Codex (1M context)"] {
        let row = d.node(Role::ListBoxOption, name).bounds().unwrap();
        assert!(
            row.x0 >= 0. && row.x1 <= f64::from(width),
            "{name}: {row:?} in a {width}-pixel window"
        );
    }
    save(&mut d, "model-picker-380");
}

#[test]
fn model_menu_shows_confirmed_options_after_a_save_failure() {
    use arco_proto::ThreadEvent;
    for (dormant, restored) in [(false, true), (false, false), (true, true)] {
        let (mut d, mut rx) = super::composer::existing_picker(true);
        let app = &mut d.app.0;
        let owner = app.selected.clone();
        app.product.options.push(
            serde_json::from_value(json!({
                "id":"mode","name":"Mode","category":"mode","currentValue":"plan",
                "choices":[{"value":"default","name":"Default"},{"value":"plan","name":"Plan"}]
            }))
            .unwrap(),
        );
        let original = app.product.options.clone();
        if dormant {
            app.product.thread.as_mut().unwrap().live = false;
            app.product.options[3].current_value = "default".into();
        }
        d.click(Role::Button, "GPT-6.1-Sol High");
        settle(&mut d);
        d.click(Role::ListBoxOption, "GPT-6.1-Mini");
        settle(&mut d);
        let request = rpcs(&mut rx)
            .into_iter()
            .find(|(_, method, _)| *method == "threads.setOption")
            .unwrap();
        assert_eq!(
            request.2,
            json!({"threadId":owner,"optionId":"model","value":"gpt-6.1-mini"})
        );
        let mut applied = original.clone();
        applied[0].current_value = "gpt-6.1-mini".into();
        applied[3].current_value = "default".into();
        let app = &mut d.app.0;
        app.event(
            app.seq + 1,
            ThreadEvent::Options {
                options: applied.clone(),
            },
        );
        if restored {
            app.event(
                app.seq + 1,
                ThreadEvent::Options {
                    options: original.clone(),
                },
            );
        }
        let message = if restored {
            "Fixture could not save settings"
        } else {
            arco_agent_api::MODEL_RESTORE_FAILED
        };
        app.reject_reply(
            request.0,
            if restored { "internal" } else { "busy" }.into(),
            message.into(),
        );
        settle(&mut d);
        assert_eq!(
            d.app.0.product.options,
            if restored { original } else { applied }
        );
        assert_eq!(d.app.0.status, message);
        assert!(has(
            &d,
            Role::Button,
            if restored {
                "GPT-6.1-Sol High"
            } else {
                "GPT-6.1-Mini High"
            }
        ));
        assert_eq!(d.app.0.drafts[&owner], "  继续上一步  ");
    }
}

#[test]
fn model_save_error_preserves_options_confirmed_during_the_request() {
    use arco_proto::ThreadEvent;
    for confirmation_first in [true, false] {
        let (mut d, mut rx) = super::composer::existing_picker(true);
        let app = &mut d.app.0;
        let owner = app.selected.clone();
        app.product.thread.as_mut().unwrap().live = false;
        app.product.options.push(
            serde_json::from_value(json!({
                "id":"mode","name":"Mode","category":"mode","currentValue":"default",
                "choices":[{"value":"default","name":"Default"},{"value":"plan","name":"Plan"}]
            }))
            .unwrap(),
        );
        let mut applied = app.product.options.clone();
        applied[0].current_value = "gpt-6.1-mini".into();
        let mut restored = applied.clone();
        restored[3].current_value = "plan".into();

        d.click(Role::Button, "GPT-6.1-Sol High");
        settle(&mut d);
        d.click(Role::ListBoxOption, "GPT-6.1-Mini");
        settle(&mut d);
        let request = rpcs(&mut rx)
            .into_iter()
            .find(|(_, method, _)| *method == "threads.setOption")
            .unwrap();
        assert_eq!(
            request.2,
            json!({"threadId":owner,"optionId":"model","value":"gpt-6.1-mini"})
        );
        assert_eq!(d.app.0.product.options[0].current_value, "gpt-6.1-mini");

        let app = &mut d.app.0;
        let confirm = |app: &mut Conversation| {
            for options in [&applied, &restored] {
                app.event(
                    app.seq + 1,
                    ThreadEvent::Options {
                        options: options.clone(),
                    },
                );
            }
        };
        if confirmation_first {
            confirm(app);
        } else {
            app.change_option("reasoning_effort", "low");
        }
        let effort = app.product.next;
        let message = "Fixture could not save settings";
        app.reject_reply(request.0, "internal".into(), message.into());
        if !confirmation_first {
            assert_eq!(app.product.options[0].current_value, "gpt-6.1-sol");
            assert_eq!(app.product.options[1].current_value, "low");
            confirm(app);
            // The effort has no answer yet. Only its refusal brings the confirmed one back.
            assert_eq!(app.product.options[1].current_value, "low");
            app.reject_reply(effort, "internal".into(), message.into());
        }
        settle(&mut d);
        assert_eq!(d.app.0.product.options, restored);
        assert!(has(&d, Role::Button, "GPT-6.1-Mini High"));
        assert_eq!(d.app.0.status, message);
        assert_eq!(d.app.0.drafts[&owner], "  继续上一步  ");
    }
}

#[test]
fn an_effort_without_a_model_option_keeps_its_control() {
    let (mut app, _commands) = fixture(false, "zh");
    picker_options(&mut app);
    app.product.options.remove(0);
    let mut d = driver(app, 1152., 720.);
    d.click(Role::Button, "Codex High");
    settle(&mut d);
    assert!(has(&d, Role::RadioButton, "Low"));
}

pub(super) fn open_branch_fixture(dark: bool) -> (Conversation, UnboundedReceiver<Command>) {
    let (mut app, commands) = fixture(dark, "zh");
    let summary: arco_proto::ThreadSummary = serde_json::from_value(json!({"id":"codex:open","nativeId":"open","agentId":"codex","title":"Open","cwd":CWD,"source":"cli","status":"idle","updatedAt":0,"live":false,"resumable":true,"childCount":0,"archived":false})).unwrap();
    app.selected = summary.id.clone();
    app.upsert(vec![summary.clone()]);
    app.product.thread = Some(summary);
    app.product.new_thread_open = false;
    (app, commands)
}

#[test]
#[ignore = "offscreen branch trigger timings"]
fn branch_trigger_timings() {
    let (mut app, mut commands) = open_branch_fixture(false);
    app.product.worktrees.project_picker.branch_panel = Some(
        crate::chat::project_picker::branch_panel::Panel::sample(&app.selected, CWD, false),
    );
    let mut d = driver(app, 1152., 720.);
    settle(&mut d);
    rpcs(&mut commands);
    for _ in 0..11 {
        let start = std::time::Instant::now();
        for _ in 0..20 {
            d.frame();
        }
        println!("closed_us {}", start.elapsed().as_micros() / 20);
    }
    assert!(rpcs(&mut commands).is_empty());
    for _ in 0..6 {
        let start = std::time::Instant::now();
        d.click(Role::Button, "main");
        d.frame();
        println!("open_us {}", start.elapsed().as_micros());
        settle(&mut d);
        d.click_at((850., 140.));
        settle(&mut d);
    }
    assert!(
        d.app
            .0
            .product
            .worktrees
            .project_picker
            .branch_panel
            .as_ref()
            .unwrap()
            .idle()
    );
    // Do not charge the transient hover fade to steady-state chat.
    d.ctx.input.pointer = None;
    for _ in 0..20 {
        d.frame();
    }
    for _ in 0..11 {
        let start = std::time::Instant::now();
        for _ in 0..20 {
            d.frame();
        }
        println!("after_us {}", start.elapsed().as_micros() / 20);
    }
    assert!(rpcs(&mut commands).is_empty());
}

#[test]
fn branch_panel_opens_closes_and_releases_jobs() {
    for dark in [false, true] {
        let (mut app, mut commands) = open_branch_fixture(dark);
        app.product.worktrees.project_picker.branch_panel = Some(
            crate::chat::project_picker::branch_panel::Panel::sample(&app.selected, CWD, dark),
        );
        let mut d = driver(app, if dark { 920. } else { 1152. }, 720.);
        rpcs(&mut commands);
        d.click(Role::Button, "main");
        settle(&mut d);
        save(&mut d, if dark { "branch-dark" } else { "branch-light" });
        assert!(has(&d, Role::Button, "未提交"));
        assert!(has(&d, Role::MenuItem, t("git.history")));
        d.click(Role::Button, "查看本地分支最新提交");
        settle(&mut d);
        assert!(has(&d, Role::MenuItem, "release"));
        d.key(Key::Escape);
        settle(&mut d);
        assert!(
            d.app
                .0
                .product
                .worktrees
                .project_picker
                .branch_panel
                .as_ref()
                .unwrap()
                .idle()
        );
        assert!(rpcs(&mut commands).is_empty());
    }
}

#[test]
fn an_open_conversation_offers_its_folder_and_branch_without_showing_the_path() {
    for dark in [false, true] {
        let theme = if dark { "dark" } else { "light" };
        let (app, mut commands) = open_branch_fixture(dark);
        let mut d = driver(app, 1152., 720.);
        rpcs(&mut commands);
        assert!(
            !d.nodes()
                .iter()
                .any(|(_, node)| node.label().is_some_and(|label| label.contains("~/code"))),
            "the path stays out of the bar and its tooltips"
        );
        let project = d
            .node(Role::Button, t("composer.project"))
            .bounds()
            .unwrap();
        let branch = d.node(Role::Button, "main").bounds().unwrap();
        assert!((project.height() - 28.).abs() < 0.5 && (branch.y0 - project.y0).abs() < 1.);
        d.click(Role::Button, t("composer.project"));
        settle(&mut d);
        for key in [
            "files.title",
            "open.folder",
            "open.editor",
            "open.terminal",
            "open.copyPath",
        ] {
            assert!(has(&d, Role::MenuItem, t(key)), "{key}");
        }
        save(&mut d, &format!("thread-place-menu-{theme}"));
        d.click(Role::MenuItem, t("open.folder"));
        settle(&mut d);
        assert!(
            rpcs(&mut commands)
                .iter()
                .any(|(_, method, params)| *method == "workspace.openExternal"
                    && *params == json!({"cwd":CWD,"target":"folder"})),
        );
        d.click(Role::Button, "main");
        // Let the previous popup close and the branch menu finish moving before hit testing.
        let mut clock = std::time::Instant::now();
        for _ in 0..5 {
            clock += std::time::Duration::from_millis(60);
            d.ctx.input.time = Some(clock);
            d.frame();
        }
        assert!(has(&d, Role::MenuItem, t("changes.title")));
        d.click(Role::MenuItem, t("git.history"));
        settle(&mut d);
        assert!(d.app.0.workspace.open);
        assert_eq!(d.app.0.workspace.tab, "history");
    }
}
