//! Calling other agents from a message with @.
use super::*;
use arco_proto::CHILD_SESSIONS_OPTION;

/// A conversation of Codex beside the other agents of this computer, with the keys in its message.
fn window(allowed: bool) -> (Driver<Page>, UnboundedReceiver<Command>) {
    let (mut d, rx) = existing_picker(true);
    let app = &mut d.app.0;
    app.drafts.clear();
    let agents = [
        ("codex", "Codex", "ok", None),
        ("claude", "Claude Code", "ok", Some("Max")),
        ("antigravity", "Antigravity", "unknown", None),
        ("codex-0123456789abcdef", "Codex · Work", "ok", Some("Team")),
        ("pi", "Pi", "required", None),
    ];
    let agent = |(id, name, state, account): (&str, &str, &str, Option<&str>)| {
        let mut agent = app.product.agents[0].clone();
        agent.id = id.into();
        agent.name = name.into();
        agent.auth.state = serde_json::from_value(json!(state)).unwrap();
        agent.auth.account = account.map(str::to_owned);
        agent.capabilities.mention_targets = id == "codex";
        agent
    };
    app.product.agents = agents.map(agent).into();
    app.product.options.push(child_sessions(allowed));
    app.product.composer.request_focus = true;
    settle(&mut d);
    (d, rx)
}

/// The choice that lets a conversation start child sessions.
fn child_sessions(allowed: bool) -> arco_proto::ConfigOption {
    let choice = json!({"id":CHILD_SESSIONS_OPTION,"name":"Arco child sessions","category":"other",
        "currentValue":if allowed {"enabled"} else {"disabled"},
        "choices":[{"value":"disabled","name":"Off"},{"value":"enabled","name":"Allow"}]});
    serde_json::from_value(choice).unwrap()
}

/// The rows of the menu from the top, as far as they are among these.
fn rows(d: &Driver<Page>, names: &[&'static str]) -> Vec<&'static str> {
    let nodes = d.nodes();
    let place = |name: &&'static str| {
        let row = nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Button && node.label() == Some(*name))?;
        Some((crate::test_driver::center(&row.1).1, *name))
    };
    let mut rows: Vec<_> = names.iter().filter_map(place).collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.into_iter().map(|(_, name)| name).collect()
}

const AGENTS: [&str; 5] = ["Codex", "Claude Code", "Antigravity", "Codex · Work", "Pi"];

#[test]
fn a_message_calls_several_agents_and_keeps_its_own_model() {
    let (mut d, mut rx) = window(true);
    let owner = d.app.0.selected.clone();
    d.type_text("@");
    std::thread::sleep(std::time::Duration::from_millis(100));
    settle(&mut d);
    for (id, method, _) in rpcs(&mut rx) {
        let reply = match method {
            "conversations.cachedCommands" => {
                json!({"targets":[{"kind":"skill","name":"review","description":"检查当前改动","insert":"$review"}]})
            }
            "fs.find" => json!({"paths":["src/main.rs","docs/README.md"]}),
            _ => continue,
        };
        d.app.0.receive_reply(id, reply);
    }
    settle(&mut d);
    save(&mut d, "mention-agents");
    // One that has to sign in first cannot take a task. A second Codex is wanted least often.
    let shown = rows(&d, &[&AGENTS[..], &["@review", "main.rs"]].concat());
    let agents = ["Claude Code", "Antigravity", "Codex · Work", "Codex"];
    assert_eq!(shown, [&agents[..], &["@review", "main.rs"]].concat());
    d.click(Role::Button, t("settings.agents"));
    settle(&mut d);
    assert_eq!(rows(&d, &["main.rs"]), Vec::<&str>::new());
    d.click(Role::Button, "Claude Code");
    settle(&mut d);
    assert_eq!(d.app.0.drafts[&owner], "@Claude Code ");
    // People know the program behind Antigravity by another name.
    d.type_text("改登录接口，再让 @agy");
    settle(&mut d);
    assert_eq!(rows(&d, &AGENTS), ["Antigravity"]);
    save(&mut d, "mention-agents-second");
    d.key(Key::Enter);
    settle(&mut d);
    d.type_text("补测试");
    settle(&mut d);
    let text = "@Claude Code 改登录接口，再让 @Antigravity 补测试";
    assert_eq!(d.app.0.drafts[&owner], text);
    assert!(d.app.0.product.continuity.routes.is_empty());

    d.key(Key::Enter);
    settle(&mut d);
    let calls = rpcs(&mut rx);
    let sent = calls
        .iter()
        .find(|(_, method, _)| *method == "threads.send");
    let params = &sent
        .expect("the message goes to the agent of the conversation")
        .2;
    assert_eq!(params["threadId"], owner);
    assert_eq!(params["content"], json!([{"type":"text","text":text}]));
    assert!(!calls.iter().any(|(_, method, _)| matches!(
        *method,
        "conversations.targets" | "conversations.submit" | "threads.start"
    )));
}

/// What Codex offers with one of its models.
fn offer(model: &str) -> Value {
    let choice = |value: &str, name: &str, about: &str| json!({"value":value,"name":name,"description":about,"group":null});
    let efforts = [("low", "low"), ("high", "high"), ("xhigh", "xhigh")];
    let efforts: Vec<_> = efforts
        .iter()
        .map(|(id, name)| choice(id, name, ""))
        .collect();
    let models = [
        (
            "gpt-6.3-astra",
            "GPT-6.3-Astra",
            "Our most capable and intuitive model.",
        ),
        (
            "gpt-6.2-sol",
            "GPT-6.2-Sol",
            "Fast, go-to model for coding and everyday work.",
        ),
        (
            "gpt-6-codex",
            "GPT-6-Codex (1M context)",
            "Optimized for long tasks.",
        ),
    ];
    let models: Vec<_> = models
        .iter()
        .map(|(id, name, about)| choice(id, name, about))
        .collect();
    json!({"needsSession":false,"commands":[],"options":[
        {"id":"model","name":"Model","category":"model","currentValue":model,"choices":models},
        {"id":"reasoning_effort","name":"Reasoning effort","category":"thought_level",
            "currentValue":"high","choices":efforts}]})
}

const MODELS: [&str; 3] = ["GPT-6.3-Astra", "GPT-6.2-Sol", "GPT-6-Codex (1M context)"];

/// Answers what the panel asks an agent as that would, and returns the questions.
fn answer(d: &mut Driver<Page>, rx: &mut UnboundedReceiver<Command>) -> Vec<Value> {
    let mut asked = Vec::new();
    for _ in 0..3 {
        settle(d);
        for (id, method, params) in rpcs(rx) {
            if method == "agents.options" {
                let model = params["selected"]["model"].as_str();
                let reply = offer(model.unwrap_or("gpt-6.3-astra"));
                d.app.0.receive_reply(id, reply);
                asked.push(params);
            }
        }
    }
    settle(d);
    asked
}

fn draft(d: &Driver<Page>) -> &str {
    &d.app.0.drafts[&d.app.0.selected]
}

/// The model with the check and the effort in use.
fn in_use(d: &Driver<Page>) -> (Option<String>, Option<String>) {
    let on = |role: Role| {
        let nodes = d.nodes().into_iter();
        let mut nodes = nodes.filter(|(_, node)| node.role() == role);
        nodes.find_map(|(_, node)| {
            let on = node.toggled() == Some(cpui::accesskit::Toggled::True);
            let known = MODELS.iter().chain(&["Low", "High", "Xhigh"]);
            let label = node.label()?;
            (on && known.into_iter().any(|name| *name == label)).then(|| label.to_owned())
        })
    };
    (on(Role::Button), on(Role::RadioButton))
}

fn uses(d: &Driver<Page>, model: &str, effort: &str) {
    let (shown, level) = in_use(d);
    assert_eq!(
        (shown.as_deref(), level.as_deref()),
        (Some(model), Some(effort))
    );
}

fn sent(rx: &mut UnboundedReceiver<Command>) -> Option<String> {
    let calls = rpcs(rx);
    let sent = calls
        .iter()
        .find(|(_, method, _)| *method == "threads.send");
    sent.map(|(_, _, params)| params["content"][0]["text"].as_str().unwrap().to_owned())
}

#[test]
fn the_keys_choose_a_model_and_an_effort_behind_a_name() {
    let (mut d, mut rx) = window(true);
    d.type_text("让@work");
    settle(&mut d);
    d.key(Key::Enter);
    let asked = answer(&mut d, &mut rx);
    assert_eq!(draft(&d), "让@Codex · Work ");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["agentId"], "codex-0123456789abcdef");
    assert!(asked[0]["selected"].is_null() && asked[0]["prepare"].is_null());
    // It looks like the page of the agent in the menu that switches the model.
    assert_eq!(rows(&d, &MODELS), MODELS);
    uses(&d, "GPT-6.3-Astra", "High");
    save(&mut d, "mention-panel");
    for key in [Key::Down, Key::Down] {
        d.key(key);
        settle(&mut d);
    }
    save(&mut d, "mention-panel-keys");
    // A step to the efforts of another model chooses that first.
    d.key(Key::Right);
    let asked = answer(&mut d, &mut rx);
    assert_eq!(asked[0]["selected"], json!({"model":"gpt-6.2-sol"}));
    assert_eq!(draft(&d), "让@Codex · Work (GPT-6.2-Sol) ");
    d.key(Key::Right);
    settle(&mut d);
    let text = "让@Codex · Work (GPT-6.2-Sol, Xhigh) ";
    assert_eq!(draft(&d), text);
    uses(&d, "GPT-6.2-Sol", "Xhigh");
    save(&mut d, "mention-panel-chosen");
    // The first Enter is for the panel, and the next one for the message.
    d.key(Key::Enter);
    settle(&mut d);
    assert!(rows(&d, &MODELS).is_empty());
    assert_eq!(sent(&mut rx), None);
    d.type_text("评审改动");
    d.key(Key::Enter);
    settle(&mut d);
    assert_eq!(sent(&mut rx), Some([text, "评审改动"].concat()));
}

#[test]
fn the_pointer_chooses_behind_a_name_and_the_keyboard_stays_with_the_message() {
    let (mut d, mut rx) = window(true);
    d.type_text("@Codex · Work ");
    answer(&mut d, &mut rx);
    d.click(Role::Button, "GPT-6.2-Sol");
    answer(&mut d, &mut rx);
    assert_eq!(draft(&d), "@Codex · Work (GPT-6.2-Sol) ");
    d.click(Role::RadioButton, "Low");
    settle(&mut d);
    assert_eq!(draft(&d), "@Codex · Work (GPT-6.2-Sol, Low) ");
    uses(&d, "GPT-6.2-Sol", "Low");
    // Another model starts from what the user takes with it.
    d.click(Role::Button, "GPT-6.3-Astra");
    answer(&mut d, &mut rx);
    assert_eq!(draft(&d), "@Codex · Work (GPT-6.3-Astra) ");
    uses(&d, "GPT-6.3-Astra", "High");
    // One that is in use already changes nothing, and the next key still goes to the message.
    d.click(Role::RadioButton, "High");
    settle(&mut d);
    d.type_text("补");
    settle(&mut d);
    assert_eq!(draft(&d), "@Codex · Work (GPT-6.3-Astra) 补");
    assert!(rows(&d, &MODELS).is_empty());
}

/// The tags below the text, each with whether the message calls that agent.
fn tags(d: &Driver<Page>) -> Vec<(String, bool)> {
    let tag = |(_, node): (_, cpui::accesskit::Node)| {
        let label = node.label().filter(|label| label.starts_with('@'))?;
        let on = node.toggled()? == cpui::accesskit::Toggled::True;
        (node.role() == Role::Button).then(|| (label.to_owned(), on))
    };
    d.nodes().into_iter().filter_map(tag).collect()
}

#[test]
fn a_tag_calls_its_agent_and_then_leads_to_its_model() {
    let (mut d, mut rx) = window(true);
    settle(&mut d);
    let names: Vec<_> = tags(&d).into_iter().collect();
    let [work, claude] = ["@Codex · Work", "@Claude Code"];
    for name in [work, claude] {
        assert!(names.contains(&(name.to_owned(), false)), "{names:?}");
    }
    // The agent of the conversation itself comes last.
    assert_eq!(names.last().unwrap().0, "@Codex");
    save(&mut d, "mention-tags");
    d.type_text("Review");
    d.click(Role::Button, claude);
    answer(&mut d, &mut rx);
    assert_eq!(draft(&d), "Review @Claude Code ");
    assert!(tags(&d).contains(&(claude.to_owned(), true)));
    assert_eq!(rows(&d, &MODELS), MODELS, "it leads on to the models");
    d.type_text("登录，再让@");
    settle(&mut d);
    // It takes the place of the name that the user began to type.
    d.click(Role::Button, work);
    answer(&mut d, &mut rx);
    d.type_text("补测试");
    settle(&mut d);
    let text = "Review @Claude Code 登录，再让@Codex · Work 补测试";
    assert_eq!(draft(&d), text);
    assert!(rows(&d, &MODELS).is_empty());
    save(&mut d, "mention-tags-called");
    d.click(Role::Button, claude);
    answer(&mut d, &mut rx);
    assert_eq!(draft(&d), text, "a second click does not call it again");
    d.click(Role::RadioButton, "Low");
    settle(&mut d);
    let chosen = "Review @Claude Code (GPT-6.3-Astra, Low) 登录，再让@Codex · Work 补测试";
    assert_eq!(draft(&d), chosen);
    save(&mut d, "mention-tags-model");
}

/// The first message of a conversation can call agents as well, with and without a project.
#[test]
fn a_new_conversation_calls_agents_with_its_first_message() {
    for cwd in [Some(CWD.to_owned()), Some(String::new())] {
        let (mut d, mut rx) = window(true);
        d.app.0.new_thread(cwd);
        settle(&mut d);
        d.app.0.product.options.push(child_sessions(true));
        d.app.0.product.composer.request_focus = true;
        settle(&mut d);
        // What the agent of the new conversation offers is here already.
        rpcs(&mut rx);
        d.click(Role::Button, "@Claude Code");
        answer(&mut d, &mut rx);
        assert_eq!(d.app.0.drafts[""], "@Claude Code ");
        assert_eq!(rows(&d, &MODELS), MODELS);
        save(&mut d, "mention-new-conversation");
    }
}

#[test]
fn a_message_shows_its_calls_and_a_narrow_window_keeps_some_tags() {
    let (wide, _rx) = window(true);
    let mut app = wide.app.0;
    let text = "@Claude Code (Opus, High) 改登录接口，@Codex · Work 补测试。`@Codex` 只是写法。";
    app.timeline.set(
        serde_json::from_value(json!({"id":"called","ordinal":90,"ts":null,"turnId":null,
            "type":"user_message","content":[{"type":"text","text":text}]}))
        .unwrap(),
    );
    let mut d = driver(app, 408., 760.);
    settle(&mut d);
    save(&mut d, "mention-message-408");
    let shown = tags(&d);
    assert!(!shown.is_empty() && shown.len() < 5, "{shown:?}");
    for (name, _) in &shown {
        assert!(d.node(Role::Button, name).bounds().unwrap().x1 < 408.);
    }
    let read = |(_, node): &(_, cpui::accesskit::Node)| {
        node.value()
            .is_some_and(|value| value.contains("@Claude Code (Opus, High) 改登录接口"))
    };
    assert!(d.nodes().iter().any(read), "the text stays whole");
}

#[test]
fn the_panel_behind_a_name_fits_a_narrow_window() {
    let (wide, mut rx) = window(true);
    let mut app = wide.app.0;
    app.product.prefs["theme"] = json!("dark");
    app.product.composer.request_focus = true;
    let mut d = driver(app, 408., 760.);
    d.type_text("@Codex · Work ");
    answer(&mut d, &mut rx);
    save(&mut d, "mention-panel-408");
    let inside = |role: Role, name: &str| {
        let place = d.node(role, name).bounds().unwrap();
        assert!(place.x0 >= 0. && place.x1 <= 408.5, "{name}: {place:?}");
        assert!(place.y0 >= 0. && place.y1 <= 760.5, "{name}: {place:?}");
    };
    for name in ["返回智能体", "关闭模型菜单"].into_iter().chain(MODELS) {
        inside(Role::Button, name);
    }
    for name in ["Low", "High", "Xhigh"] {
        inside(Role::RadioButton, name);
    }
}

#[test]
fn whoever_wants_the_usual_model_just_writes_on() {
    let (mut d, mut rx) = window(true);
    let work = "codex-0123456789abcdef";
    d.app.0.product.prefs["agentOptions"] = json!({work: {"model":"gpt-6.2-sol",
        "byModel":{"gpt-6.2-sol":{"reasoning_effort":"low"}}}});
    d.type_text("补测试 @Codex · Work ");
    let asked = answer(&mut d, &mut rx);
    // The agent tells its own model first, and then the efforts of the one that the user takes.
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1]["selected"], json!({"model":"gpt-6.2-sol"}));
    uses(&d, "GPT-6.2-Sol", "Low");
    d.key(Key::Enter);
    settle(&mut d);
    assert_eq!(sent(&mut rx).as_deref(), Some("补测试 @Codex · Work "));

    // Codex gives another session of its own kind what this conversation runs on.
    let (mut d, mut rx) = window(true);
    let options = &mut d.app.0.product.options;
    options[0] = serde_json::from_value(offer("gpt-6-codex")["options"][0].clone()).unwrap();
    options[1].current_value = "xhigh".into();
    d.type_text("@Codex ");
    answer(&mut d, &mut rx);
    uses(&d, "GPT-6-Codex (1M context)", "Xhigh");
}

#[test]
fn what_is_typed_in_brackets_looks_through_the_models_and_the_efforts() {
    let (mut d, mut rx) = window(true);
    d.type_text("@Codex · Work (1m");
    answer(&mut d, &mut rx);
    assert_eq!(rows(&d, &MODELS), MODELS[2..]);
    // A name with brackets of its own gives way to the ID.
    d.key(Key::Enter);
    answer(&mut d, &mut rx);
    assert_eq!(draft(&d), "@Codex · Work (gpt-6-codex) ");
    d.key(Key::Backspace);
    d.key(Key::Backspace);
    d.type_text(", x");
    settle(&mut d);
    uses(&d, "GPT-6-Codex (1M context)", "Xhigh");
    d.key(Key::Enter);
    settle(&mut d);
    assert_eq!(draft(&d), "@Codex · Work (gpt-6-codex, Xhigh) ");
    // A half typed name is never sent by accident.
    let (mut d, mut rx) = window(true);
    d.type_text("@Codex · Work (nothing");
    answer(&mut d, &mut rx);
    d.key(Key::Enter);
    settle(&mut d);
    assert_eq!(sent(&mut rx), None);
    assert_eq!(draft(&d), "@Codex · Work (nothing");
}

#[test]
fn an_agent_that_needs_a_session_starts_only_for_what_the_user_asks() {
    let (mut d, mut rx) = window(true);
    d.type_text("@Antigravity ");
    settle(&mut d);
    let reply = |d: &mut Driver<Page>, rx: &mut UnboundedReceiver<Command>, reply: Value| {
        settle(d);
        let mut asked = rpcs(rx)
            .into_iter()
            .filter(|call| call.1 == "agents.options");
        let (id, _, params) = asked.next().expect("the agent is asked");
        assert!(asked.next().is_none());
        d.app.0.receive_reply(id, reply);
        settle(d);
        params
    };
    let nothing = || json!({"needsSession":true,"commands":[],"options":[]});
    assert!(reply(&mut d, &mut rx, nothing())["prepare"].is_null());
    save(&mut d, "mention-panel-load");
    d.click(Role::Button, t("composer.callLoad"));
    let asked = reply(&mut d, &mut rx, offer("gpt-6.3-astra"));
    assert_eq!(asked["prepare"], true);
    uses(&d, "GPT-6.3-Astra", "High");
    // It may start for a model that the user chose, as in the menu that switches the model.
    d.click(Role::Button, "GPT-6.2-Sol");
    assert!(reply(&mut d, &mut rx, nothing())["prepare"].is_null());
    let asked = reply(&mut d, &mut rx, offer("gpt-6.2-sol"));
    assert_eq!(asked["prepare"], true);
    assert_eq!(asked["selected"], json!({"model":"gpt-6.2-sol"}));
    uses(&d, "GPT-6.2-Sol", "High");
    // An agent without any choice has no panel.
    let (mut d, mut rx) = window(true);
    d.type_text("@Claude Code ");
    let nothing = json!({"needsSession":false,"commands":[],"options":[]});
    reply(&mut d, &mut rx, nothing);
    assert!(!has(&d, Role::Button, "返回智能体"));
}

#[test]
fn many_models_have_a_search_and_the_arrow_leads_back_to_the_agents() {
    let (mut d, mut rx) = window(true);
    d.type_text("@Claude Code ");
    settle(&mut d);
    let mut many = offer("gpt-6.3-astra");
    let models = many["options"][0]["choices"].as_array_mut().unwrap();
    models.extend((1..=40).map(|n| {
        let id = ["other-", &n.to_string()].concat();
        json!({"value":id,"name":id,"description":"","group":"Gateway"})
    }));
    for (id, method, _) in rpcs(&mut rx) {
        if method == "agents.options" {
            d.app.0.receive_reply(id, many.clone());
        }
    }
    settle(&mut d);
    save(&mut d, "mention-panel-many");
    let field = |d: &Driver<Page>| {
        let nodes = d.nodes().into_iter();
        let mut fields = nodes.filter(|(_, node)| node.role() == Role::TextInput);
        fields.find(|(_, node)| node.placeholder() == Some(t("composer.searchModels")))
    };
    let (_, node) = field(&d).expect("a field to search in");
    d.click_node(&node);
    d.type_text("6.2");
    settle(&mut d);
    assert_eq!(rows(&d, &MODELS), ["GPT-6.2-Sol"]);
    assert_eq!(draft(&d), "@Claude Code ");
    // Escape leaves the search, and another one the panel.
    d.key(Key::Escape);
    settle(&mut d);
    assert_eq!(rows(&d, &MODELS), MODELS);
    let (_, node) = field(&d).unwrap();
    d.click_node(&node);
    d.type_text("6.2");
    settle(&mut d);
    d.key(Key::Enter);
    settle(&mut d);
    assert_eq!(draft(&d), "@Claude Code (GPT-6.2-Sol) ");
    d.click(Role::Button, "返回智能体");
    settle(&mut d);
    assert_eq!(draft(&d), "@");
    assert_eq!(rows(&d, &AGENTS).len(), 4);
    d.key(Key::Escape);
    settle(&mut d);
    assert!(rows(&d, &AGENTS).is_empty());
}

#[test]
fn a_conversation_without_child_sessions_offers_to_allow_them() {
    let (mut d, mut rx) = window(false);
    let allow = t("option.childSessionsOn");
    d.type_text("@");
    settle(&mut d);
    // Someone who wants a file does not have to hear of it.
    assert!(rows(&d, &AGENTS).is_empty() && !has(&d, Role::Button, allow));
    d.type_text("cla");
    settle(&mut d);
    assert!(rows(&d, &AGENTS).is_empty());
    save(&mut d, "mention-agents-off");
    rpcs(&mut rx);
    d.click(Role::Button, allow);
    settle(&mut d);
    let calls = rpcs(&mut rx);
    let change = calls
        .iter()
        .find(|(_, method, _)| *method == "threads.setOption");
    let (id, _, params) = change.expect("the conversation starts again with the tools");
    assert_eq!(
        (&params["optionId"], &params["value"]),
        (&json!(CHILD_SESSIONS_OPTION), &json!("enabled"))
    );
    assert_eq!(rows(&d, &AGENTS), ["Claude Code"]);
    assert!(!has(&d, Role::Button, allow));
    // A conversation at work cannot start again now.
    d.app
        .0
        .reject_reply(*id, "busy".into(), "It is at work".into());
    settle(&mut d);
    assert!(rows(&d, &AGENTS).is_empty() && has(&d, Role::Button, allow));
}

/// Without that the message would go out, and nobody would do the work.
#[test]
fn a_draft_that_calls_an_agent_says_that_child_sessions_are_off() {
    let (mut d, mut rx) = window(false);
    let allow = t("option.childSessionsOn");
    d.type_text("让@Claude Code 改登录接口");
    settle(&mut d);
    assert!(rows(&d, &AGENTS).is_empty() && has(&d, Role::Button, allow));
    save(&mut d, "mention-called-off");
    rpcs(&mut rx);
    d.click(Role::Button, allow);
    settle(&mut d);
    let calls = rpcs(&mut rx);
    assert!(
        calls
            .iter()
            .any(|(_, method, _)| *method == "threads.setOption")
    );
    assert!(!has(&d, Role::Button, allow));
    let called = ("@Claude Code".to_owned(), true);
    assert!(tags(&d).contains(&called), "{:?}", tags(&d));
    assert_eq!(draft(&d), "让@Claude Code 改登录接口");
}

#[test]
fn there_are_no_agents_where_none_can_be_called() {
    for case in ["child", "no tools", "code"] {
        let (mut d, _rx) = window(true);
        let product = &mut d.app.0.product;
        match case {
            "child" => {
                let parent = arco_proto::ThreadParent::delegated("codex:parent".into());
                product.thread.as_mut().unwrap().parent = Some(parent);
            }
            "no tools" => product.options.retain(|o| o.id != CHILD_SESSIONS_OPTION),
            _ => d.type_text("`npm install "),
        }
        d.type_text("@");
        settle(&mut d);
        assert!(has(&d, Role::Button, "文件"), "{case}");
        assert!(!has(&d, Role::Button, t("settings.agents")), "{case}");
        assert!(rows(&d, &AGENTS).is_empty(), "{case}");
        d.key(Key::Escape);
        settle(&mut d);
        d.click(Role::Button, t("composer.add"));
        settle(&mut d);
        let label = match case {
            "code" => "composer.mention",
            _ => "composer.mentionFile",
        };
        assert!(has(&d, Role::MenuItem, t(label)), "{case}");
    }
}
