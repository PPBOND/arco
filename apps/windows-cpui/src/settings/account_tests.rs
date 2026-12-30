//! The Agents and Harness pages as a user meets them. With `ARCO_SNAPSHOT_DIR` every step is
//! also saved as a picture for review.
use super::gallery_tests::{Gallery, app, shoot};
use crate::{
    backend::{Backend, Command},
    test_driver::Driver,
};
use arco_proto::{SignIn, rpc::ServerEvent};
use cpui::accesskit::Role;
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;

const WORK: &str = "claude-0123456789abcdef";
const CONNECT: &str = "agents.connectService";
const KEY: Role = Role::PasswordInput;

fn agent(id: &str, name: &str, version: &str, auth: Value, limits: Value) -> Value {
    json!({
        "id": id, "name": name, "kind": match arco_proto::harness_of(id) {
            "claude" => "claude", "codex" => "codex", _ => "acp",
        },
        "installed": !version.is_empty(),
        "path": format!("C:/Users/fixture/.local/bin/{}.exe", arco_proto::harness_of(id)),
        "folder": if id == WORK {
            "C:/Users/fixture/.arco/agents/claude-work".to_owned()
        } else {
            format!("C:/Users/fixture/.{}", arco_proto::harness_of(id))
        },
        "version": if version.is_empty() { Value::Null } else { json!(version) },
        "auth": auth,
        "capabilities": {"imageInput": true, "midTurnInput": true, "resume": true, "listSessions": true},
        "rateLimits": limits,
    })
}

fn method(id: &str, name: &str, rest: Value) -> Value {
    let mut method = json!({"id": id, "name": name, "description": null});
    for (key, value) in rest.as_object().into_iter().flatten() {
        method[key] = value.clone();
    }
    method
}

fn service(id: &str, name: &str, address: Option<&str>, models: u32) -> Value {
    json!({"id": id, "name": name, "baseUrl": address, "models": models,
        "ready": address.is_some(), "conversations": if address.is_some() { 0 } else { 7 }})
}

fn agents() -> Value {
    let codex = [
        method("chatgpt", "Sign in with ChatGPT", json!({})),
        method("chatgptDeviceCode", "Sign in with a device code", json!({})),
    ];
    let claude = [
        method("claudeai", "Sign in with a Claude subscription", json!({})),
        method("console", "Sign in with the Anthropic Console", json!({})),
    ];
    let key = json!({"description": "API key", "signedIn": false, "terminal": true});
    let open = json!({"signedIn": false, "terminal": true});
    let used = json!({"signedIn": true, "terminal": true});
    let pi = [
        method("openai-codex", "ChatGPT (Codex)", used),
        method("github-copilot", "GitHub Copilot", open.clone()),
        method("kimi-coding", "Kimi Code", open),
        method("anthropic", "Anthropic", key.clone()),
        method("deepseek", "DeepSeek", key),
    ];
    let now = crate::wall_time::now_ms();
    let limits = json!([
        {"label": "5h", "usedPercent": 23, "resetsAt": now + 9_000_000},
        {"label": "Weekly", "usedPercent": 84, "resetsAt": now + 260_000_000},
    ]);
    json!([
        agent(
            "claude",
            "Claude Code",
            "2.1.357",
            json!({"state": "required", "methods": claude}),
            json!([])
        ),
        agent(
            WORK,
            "工作号",
            "2.1.357",
            json!({"state": "ok", "methods": claude, "email": "work@example.com",
            "account": "Claude Max", "canSignOut": true}),
            json!([{"label": "5h", "usedPercent": 61}])
        ),
        agent(
            "codex",
            "Codex",
            "0.180.0",
            json!({"state": "ok", "methods": codex, "email": "me@example.com",
            "account": "ChatGPT Pro", "canSignOut": true}),
            limits
        ),
        agent(
            "antigravity",
            "Antigravity",
            "1.6.2",
            json!({"state": "ok", "methods": [method("oauth-personal", "Google account", json!({}))],
            "email": "me@example.com", "account": "Google AI Pro", "canSignOut": true}),
            json!([])
        ),
        agent(
            "goose",
            "Goose",
            "1.64.0",
            json!({"state": "unknown", "methods": []}),
            json!([])
        ),
        agent(
            "kiro",
            "Kiro",
            "",
            json!({"state": "unknown", "methods": []}),
            json!([])
        ),
        agent(
            "pi",
            "Pi",
            "1.11.0",
            json!({"state": "ok", "methods": pi, "account": "ChatGPT (Codex) · 实验室网关",
            "services": [
                service("lab", "实验室网关", Some("http://10.0.0.8:8080"), 12),
                service("kettu_magpie", "Magpie", None, 0),
            ]}),
            json!([])
        ),
    ])
}

fn harnesses() -> Value {
    let at = crate::wall_time::now_ms() - 7_200_000;
    let harness = |id: &str, name: &str, vendor: &str, rest: Value| {
        let mut harness = json!({
            "id": id, "name": name, "vendor": vendor, "website": "https://example.invalid",
            "installed": true, "path": format!("C:/Users/fixture/.local/bin/{id}.exe"),
            "version": "1.0.0", "source": "npm", "latest": "1.0.0", "outdated": false,
            "checkedAt": at, "command": format!("npm install -g {id}@latest"),
            "agents": [id], "custom": false, "task": null,
        });
        for (key, value) in rest.as_object().into_iter().flatten() {
            harness[key] = value.clone();
        }
        harness
    };
    let away = |command: &str| {
        json!({"installed": false, "path": null, "version": null, "source": null,
        "latest": null, "checkedAt": null, "command": command})
    };
    json!([
        harness(
            "claude",
            "Claude Code",
            "Anthropic",
            json!({"version": "2.1.357", "latest": "2.1.360",
            "outdated": true, "source": "native", "command": "claude update", "agents": ["claude", WORK]})
        ),
        harness(
            "codex",
            "Codex",
            "OpenAI",
            json!({"version": "0.180.0", "latest": "0.180.0"})
        ),
        harness(
            "goose",
            "Goose",
            "Agentic AI Foundation",
            json!({"version": "1.64.0", "latest": "1.65.0",
            "outdated": true, "source": "native", "command": "goose update",
            "task": {"action": "update", "output": null, "error": "Could not reach github.com\nCheck the network and try again."}})
        ),
        harness(
            "pi",
            "Pi",
            "Earendil Works",
            json!({"version": "1.11.0", "latest": "1.12.0", "outdated": true,
            "command": "npm install -g @earendil-works/pi-coding-agent@latest"})
        ),
        harness(
            "gemini",
            "Gemini CLI",
            "Google",
            away("npm install -g @google/gemini-cli")
        ),
        harness(
            "kiro",
            "Kiro",
            "Amazon",
            away("irm https://cli.kiro.dev/install.ps1 | iex")
        ),
    ])
}

struct Scene {
    driver: Driver<Gallery>,
    sent: UnboundedReceiver<Command>,
    name: String,
}

impl Scene {
    fn new(page: &str, dark: bool, size: (f32, f32)) -> Self {
        let mut app = app("zh", dark, 1.);
        let (backend, sent) = Backend::recording();
        app.backend = Some(backend);
        app.product.agents = serde_json::from_value(agents()).unwrap();
        app.product.settings["agents"] = json!({"goose": {"enabled": false}});
        let list = serde_json::from_value(harnesses()).unwrap();
        app.product.harnesses.replace(list);
        app.product.settings_page = Some(page.into());
        let gallery = Gallery { app, open: vec![] };
        let mut scene = Self {
            driver: Driver::with_size(gallery, size.0, size.1),
            sent,
            name: format!(
                "{}{}",
                page.replace('/', "-"),
                if dark { "-dark" } else { "" }
            ),
        };
        scene.settle();
        scene
    }

    fn open(page: &str) -> Self {
        Self::new(page, false, (1080., 860.))
    }

    fn settle(&mut self) {
        for _ in 0..5 {
            self.driver.frame();
        }
    }

    fn app(&mut self) -> &mut crate::Conversation {
        &mut self.driver.app.app
    }

    fn save(&mut self, step: &str) {
        self.settle();
        crate::render_tests::save(&self.driver.r, &format!("accounts-{}-{step}", self.name));
    }

    fn click(&mut self, role: Role, label: &str) {
        self.driver.click(role, label);
        self.settle();
    }

    fn has(&self, text: &str) -> bool {
        self.driver
            .nodes()
            .iter()
            .any(|(_, node)| node.label() == Some(text) || node.value() == Some(text))
    }

    fn page(&mut self) -> String {
        self.app().product.settings_page.clone().unwrap_or_default()
    }

    fn escape(&mut self) {
        let key = cpui::Key::Escape;
        let shortcut = cpui::Shortcut::new(key);
        self.driver.ctx.input.shortcuts.push(shortcut);
        self.driver.key(key);
        self.settle();
    }

    /// Requests since the last call, without those that only read.
    fn requests(&mut self) -> Vec<(&'static str, Value)> {
        let mut requests = Vec::new();
        while let Ok(command) = self.sent.try_recv() {
            if let Command::Rpc(_, method, params) = command
                && !method.ends_with(".list")
                && !matches!(
                    method,
                    "settings.get" | "prefs.set" | "agents.accountFolders"
                )
            {
                requests.push((method, params));
            }
        }
        requests
    }

    /// The core's answer to the request under way: a result, or an error's code and message.
    fn answer(&mut self, method: &str, answer: Result<Value, (&str, &str)>) {
        let pending = &self.app().product.pending;
        let asked = pending.iter().find(|(_, pending)| {
            matches!(pending, crate::application::Pending::Action { method: m, .. } if *m == method)
        });
        let id = *asked.expect("a request under way").0;
        match answer {
            Ok(value) => self.app().receive_reply(id, value),
            Err((code, message)) => self.app().reject_reply(id, code.into(), message.into()),
        }
        self.settle();
    }

    /// Pi without a sign-in, whose conversations were held through a gateway.
    fn without_models(&mut self) {
        let agents = &mut self.app().product.agents;
        let pi = agents.iter_mut().find(|agent| agent.id == "pi").unwrap();
        pi.auth.state = arco_proto::AuthState::Required;
        pi.auth.account = None;
        pi.auth
            .services
            .retain(|service| service.base_url.is_none());
        for method in &mut pi.auth.methods {
            method.signed_in = Some(false);
        }
        self.settle();
    }

    fn fill(&mut self, role: Role, label: &str, text: &str) {
        self.click(role, label);
        self.driver.type_text(text);
        self.settle();
    }

    fn sign_in(&mut self, agent: &str, sign_in: Option<SignIn>) {
        self.app().server_event(ServerEvent::SignInChanged {
            agent_id: agent.into(),
            sign_in,
        });
        self.settle();
    }
}

#[test]
fn the_list_leads_to_each_agent_and_back() {
    let mut scene = Scene::open("agents");
    scene.save("list");
    // A harness that is not here waits on the other page.
    assert!(!scene.has("Kiro · 未找到"));
    scene.click(
        Role::Button,
        "工作号 · Claude Code · work@example.com · Claude Max",
    );
    assert_eq!(scene.page(), format!("agents/{WORK}"));
    scene.save("added");
    scene.click(Role::Button, "Harness · Claude Code 2.1.357");
    assert_eq!(scene.page(), "harnesses/claude");
    scene.escape();
    assert_eq!(scene.page(), "harnesses");
    // The category in the rail leads back to the list as well.
    scene.click(Role::Link, "智能体");
    scene.click(Role::Button, "Codex · me@example.com · ChatGPT Pro");
    assert_eq!(scene.page(), "agents/codex");
    scene.save("codex");
    scene.click(Role::Link, "智能体");
    assert_eq!(scene.page(), "agents");
    scene.escape();
    assert_eq!(scene.page(), "");
}

#[test]
fn a_sign_in_shows_where_to_go_on_and_takes_the_code() {
    let mut scene = Scene::open("agents/claude");
    scene.save("signed-out");
    scene.click(Role::Button, "使用 Claude 订阅登录");
    let params = json!({"agentId": "claude", "methodId": "claudeai"});
    assert_eq!(scene.requests(), [("agents.authenticate", params)]);
    scene.save("starting");
    let running = SignIn {
        agent_id: "claude".into(),
        method_id: "claudeai".into(),
        url: Some("https://claude.ai/oauth/authorize?z-1".into()),
        takes_code: true,
        ..SignIn::default()
    };
    scene.sign_in("claude", Some(running.clone()));
    scene.save("under-way");
    assert!(scene.has("请在浏览器中完成登录"));
    scene.click(Role::TextInput, "如果页面显示了代码，粘贴到这里");
    scene.driver.type_text(" abc#state ");
    scene.settle();
    scene.click(Role::Button, "继续");
    let params = json!({"agentId": "claude", "code": "abc#state"});
    assert_eq!(scene.requests(), [("agents.sendSignInCode", params)]);

    let failed = SignIn {
        error: Some("Couldn't log in: That code wasn't accepted.".into()),
        url: None,
        takes_code: false,
        ..running.clone()
    };
    scene.sign_in("claude", Some(failed));
    scene.save("failed");
    assert!(scene.has("登录没有完成"));
    assert!(scene.has("使用 Claude 订阅登录"), "the user can try again");
    scene.sign_in("claude", Some(running));
    scene.click(Role::Button, "取消");
    let params = json!({"agentId": "claude"});
    assert_eq!(scene.requests(), [("agents.cancelSignIn", params)]);
    assert!(!scene.has("请在浏览器中完成登录"));
}

#[test]
fn pasted_codes_stay_with_the_sign_in_that_asked_for_them() {
    let mut scene = Scene::open("agents/claude");
    let running = |id: &str| SignIn {
        agent_id: id.into(),
        method_id: "claudeai".into(),
        takes_code: true,
        ..SignIn::default()
    };
    let prompt = "如果页面显示了代码，粘贴到这里";
    scene.sign_in("claude", Some(running("claude")));
    scene.sign_in(WORK, Some(running(WORK)));
    scene.fill(Role::TextInput, prompt, "first");
    scene.app().product.settings_page = Some(format!("agents/{WORK}"));
    scene.settle();
    assert!(scene.driver.node(Role::Button, "继续").is_disabled());
    scene.fill(Role::TextInput, prompt, "second");
    scene.sign_in("claude", None);
    assert_eq!(
        scene.driver.node(Role::TextInput, prompt).value(),
        Some("second")
    );
    let mut replacement = running(WORK);
    replacement.url = Some("https://example.invalid/new".into());
    scene
        .app()
        .product
        .accounts
        .replace_sign_ins(vec![replacement]);
    scene.settle();
    assert!(scene.driver.node(Role::Button, "继续").is_disabled());
}

#[test]
fn a_device_code_is_easy_to_read_and_signing_out_asks_first() {
    let mut scene = Scene::open("agents/codex");
    scene.click(Role::Button, "退出登录");
    let confirm = scene.app().product.dialogs.confirm.clone().unwrap();
    assert_eq!(confirm.0, "agents.signOut");
    assert!(confirm.2.contains("终端"), "{}", confirm.2);
    scene.save("sign-out");
    scene.app().product.dialogs.confirm = None;
    scene.settle();
    scene.sign_in(
        "codex",
        Some(SignIn {
            agent_id: "codex".into(),
            method_id: "chatgptDeviceCode".into(),
            url: Some("https://auth.openai.com/codex/device".into()),
            code: Some("WXYZ-12345".into()),
            ..SignIn::default()
        }),
    );
    scene.save("device-code");
    assert!(scene.has("WXYZ-12345"));
}

#[test]
fn each_provider_of_pi_signs_in_and_out_on_its_own() {
    let mut scene = Scene::open("agents/pi");
    scene.save("providers");
    // It has models already, so the ways to more of them wait one click away.
    assert!(!scene.has("登录 GitHub Copilot"));
    scene.click(Role::Button, "更多厂商（4）");
    scene.save("more-providers");
    scene.click(Role::Button, "登录 GitHub Copilot");
    let params = json!({"agentId": "pi", "methodId": "github-copilot"});
    assert_eq!(scene.requests(), [("agents.authenticate", params)]);
    scene.sign_in(
        "pi",
        Some(SignIn {
            agent_id: "pi".into(),
            method_id: "github-copilot".into(),
            terminal: true,
            ..SignIn::default()
        }),
    );
    scene.save("terminal");
    // The answer to the request has come as well by now.
    scene.app().product.pending.clear();
    scene.sign_in("pi", None);
    scene.click(Role::Button, "退出登录");
    let confirm = scene.app().product.dialogs.confirm.clone().unwrap();
    assert_eq!(confirm.1["methodId"], "openai-codex");
}

#[test]
fn magpie_gateway_is_configured_inline_without_putting_the_key_in_settings() {
    for (dark, size) in [(false, (1080., 860.)), (true, (520., 850.))] {
        let mut scene = Scene::new("agents", dark, size);
        let mut info = agent(
            "magpie",
            "Magpie",
            "arco-magpie 0.3.0",
            json!({"state":"unknown","methods":[]}),
            json!([]),
        );
        info["error"] = json!("Set MAGPIE_BASE_URL");
        info["folder"] = Value::Null;
        scene
            .app()
            .product
            .agents
            .push(serde_json::from_value(info).unwrap());
        scene.app().product.settings_page = Some("agents/magpie".into());
        scene.settle();
        assert!(!scene.has("Set MAGPIE_BASE_URL"));
        scene.fill(
            Role::TextInput,
            "网关地址",
            "https://gate.example/v1/responses",
        );
        scene.fill(KEY, "API 密钥", "fixture-only");
        scene.save("magpie");
        let bounds = |role, label| scene.driver.node(role, label).bounds().unwrap();
        let url = bounds(Role::TextInput, "网关地址");
        let key = bounds(KEY, "API 密钥");
        let name = bounds(Role::TextInput, "名称");
        assert!(
            (url.x0 - name.x0).abs() < 1. && (url.x1 - name.x1).abs() < 1.,
            "{url:?} {name:?}"
        );
        // PasswordInput is the edit area inside the shared frame with the reveal button.
        assert!(
            key.x0 >= url.x0
                && key.x0 - url.x0 <= 12.
                && key.x1 <= url.x1
                && url.x1 <= size.0 as f64,
            "{url:?} {key:?}"
        );
        scene.click(Role::Button, "保存");
        let sent = scene.requests();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, CONNECT);
        assert_eq!(sent[0].1["key"], "fixture-only");
        assert_eq!(sent[0].1["agentId"], "magpie");
        scene.answer(CONNECT, Ok(json!({"id":"gateway","models":0})));
        assert!(
            !scene
                .app()
                .product
                .settings
                .to_string()
                .contains("fixture-only")
        );
        scene.save("magpie-saved");
    }
}

#[test]
fn a_gateway_takes_an_address_and_a_key_instead_of_a_sign_in() {
    let mut scene = Scene::open("agents/pi");
    scene.without_models();
    scene.save("no-models");
    scene.click(Role::Button, "接入 Magpie");
    scene.save("connect");
    // Nothing is sent before there is an address.
    scene.click(Role::Button, "接入");
    assert_eq!(scene.requests(), []);
    scene.fill(Role::TextInput, "地址", "https://gate.example/v1");
    scene.fill(KEY, "密钥", "fixture");
    scene.click(Role::Button, "接入");
    let params = json!({"agentId": "pi", "id": "kettu_magpie", "name": "Magpie",
        "baseUrl": "https://gate.example/v1", "api": null, "key": "fixture", "models": null});
    assert_eq!(scene.requests(), [(CONNECT, params.clone())]);
    scene.save("connecting");
    // It sends one request at a time.
    scene.click(Role::Button, "接入");
    assert_eq!(scene.requests(), []);

    scene.answer(
        CONNECT,
        Err(("auth_required", "The service did not accept the key")),
    );
    assert!(scene.has("服务没有接受这个密钥"));
    scene.save("key-refused");
    scene.click(Role::Button, "接入");
    let reason = "The service did not answer: connection refused";
    scene.answer(CONNECT, Err(("agent_unavailable", reason)));
    assert!(scene.has("服务没有响应") && scene.has(reason));
    scene.click(Role::Button, "接入");
    scene.answer(
        CONNECT,
        Err(("not_found", "The service does not list its models")),
    );
    scene.requests();
    scene.click(Role::Button, "接入");
    assert_eq!(scene.requests(), [], "it needs the names of the models");
    let names = Role::MultilineTextInput;
    scene.fill(names, "模型名称", "claude-opus-5-6");
    scene.save("model-names");
    scene.click(Role::Button, "接入");
    let mut named = params;
    named["models"] = json!(["claude-opus-5-6"]);
    assert_eq!(scene.requests(), [(CONNECT, named)]);
    scene.answer(CONNECT, Ok(json!({"id": "kettu_magpie", "models": 1})));
    assert!(!scene.has("地址"));
    assert!(scene.app().status.is_empty(), "{}", scene.app().status);
}

#[test]
fn a_connected_gateway_is_changed_and_disconnected() {
    let mut scene = Scene::open("agents/pi");
    scene.click(Role::Button, "编辑");
    scene.save("edit-service");
    // The key it has stays unless the user types another.
    scene.click(Role::Button, "保存");
    let params = json!({"agentId": "pi", "id": "lab", "name": "实验室网关",
        "baseUrl": "http://10.0.0.8:8080", "api": null, "key": null, "models": null});
    assert_eq!(scene.requests(), [(CONNECT, params)]);
    scene.answer(CONNECT, Ok(json!({"id": "lab", "models": 12})));
    scene.requests();
    scene.click(Role::Button, "断开");
    let confirm = scene.app().product.dialogs.confirm.clone().unwrap();
    let params = json!({"agentId": "pi", "id": "lab"});
    assert_eq!((confirm.0, confirm.1), ("agents.disconnectService", params));
    scene.save("disconnect");
}

#[test]
fn a_gateway_that_answers_after_the_dialog_was_closed_is_not_kept() {
    let mut scene = Scene::open("agents/pi");
    let fill = |scene: &mut Scene| {
        scene.click(Role::Button, "接入服务…");
        scene.fill(Role::TextInput, "名称", "Gate");
        scene.fill(Role::TextInput, "地址", "gate.example");
    };
    fill(&mut scene);
    scene.click(Role::Button, "接入");
    scene.click(Role::Button, "取消");
    scene.requests();
    fill(&mut scene);
    assert!(scene.driver.node(Role::Button, "接入").is_disabled());
    scene.answer(CONNECT, Ok(json!({"id": "gate", "models": 3})));
    let params = json!({"agentId": "pi", "id": "gate"});
    assert_eq!(scene.requests(), [("agents.disconnectService", params)]);
    assert!(scene.driver.node(Role::Button, "接入").is_disabled());
    scene.answer("agents.disconnectService", Ok(json!({})));
    assert!(!scene.driver.node(Role::Button, "接入").is_disabled());
    // A failure no longer concerns the user either.
    scene.click(Role::Button, "接入");
    scene.click(Role::Button, "取消");
    scene.answer(CONNECT, Err(("agent_unavailable", "It did not answer")));
    assert!(scene.app().status.is_empty(), "{}", scene.app().status);
}

#[test]
fn a_new_conversation_with_pi_offers_a_gateway_before_a_sign_in() {
    let mut scene = Scene::open("");
    scene.without_models();
    scene.app().product.settings_page = None;
    scene.app().new_thread(None);
    scene.app().product.agent = "pi".into();
    scene.name = "composer-pi".into();
    scene.save("no-models");
    assert!(scene.has("还没有可用的模型") && !scene.has("需要登录"));
    scene.click(Role::Button, "接入服务…");
    scene.save("connect");
    // The one that Pi's conversations already use.
    assert!(scene.has("Magpie"));
    scene.click(Role::Button, "取消");
    scene.click(Role::Button, "登录厂商…");
    assert_eq!(scene.page(), "agents/pi");
}

#[test]
fn a_new_conversation_signs_its_agent_in_where_it_starts() {
    let mut scene = Scene::open("");
    scene.app().product.settings_page = None;
    scene.app().new_thread(None);
    scene.app().product.agent = "claude".into();
    scene.name = "composer".into();
    scene.save("signed-out");
    scene.requests();
    scene.click(Role::Button, "使用 Claude 订阅登录");
    let params = json!({"agentId": "claude", "methodId": "claudeai"});
    assert!(scene.requests().contains(&("agents.authenticate", params)));
    scene.sign_in(
        "claude",
        Some(SignIn {
            agent_id: "claude".into(),
            method_id: "claudeai".into(),
            url: Some("https://claude.ai/oauth/authorize?z-1".into()),
            takes_code: true,
            ..SignIn::default()
        }),
    );
    scene.save("under-way");
    assert!(scene.has("请在浏览器中完成登录"));
    // The agent menu leads to the page with every account.
    scene.click(Role::Button, "智能体");
    scene.save("menu");
    scene.click(Role::MenuItem, "管理智能体…");
    assert_eq!(scene.page(), "agents");
}

#[test]
fn an_agent_is_added_renamed_and_removed() {
    let mut scene = Scene::open("agents");
    scene.click(Role::Button, "添加智能体");
    scene.app().product.accounts.folders = serde_json::from_value(json!([
        {"harness": "codex", "folder": "C:/Users/fixture/.kettu/agents/codex~work", "name": "Codex · work"},
    ]))
    .unwrap();
    scene.settle();
    scene.save("add");
    scene.driver.node(Role::Button, "添加");
    scene.click(Role::RadioButton, "Antigravity");
    scene.save("add-antigravity");
    scene.fill(Role::TextInput, "名称", "工作号");
    scene.click(Role::Button, "添加");
    let params = json!({"harness": "antigravity", "name": "工作号", "folder": null});
    assert_eq!(scene.requests(), [("agents.add", params)]);
    scene.click(Role::Button, "添加智能体");
    scene.app().product.accounts.folders = serde_json::from_value(json!([
        {"harness": "codex", "folder": "C:/Users/fixture/.kettu/agents/codex~work", "name": "Codex · work"},
    ]))
    .unwrap();
    scene.settle();
    scene.click(Role::RadioButton, "Codex");
    let folder = "C:/Users/fixture/.kettu/agents/codex~work";
    scene.click(Role::Button, &format!("Codex · work · {folder}"));
    scene.save("add-folder");
    scene.click(Role::Button, "添加");
    let params = json!({"harness": "codex", "name": null, "folder": folder});
    assert_eq!(scene.requests(), [("agents.add", params)]);

    let mut scene = Scene::open(&format!("agents/{WORK}"));
    scene.click(Role::TextInput, "名称");
    scene.driver.type_text("2");
    scene.settle();
    scene.click(Role::Button, "保存");
    let (method, params) = scene.requests().remove(0);
    assert_eq!(method, "settings.update");
    assert_eq!(params["patch"]["agents"][WORK]["name"], "工作号2");
    scene.click(Role::Button, "移除");
    scene.save("remove");
    scene.click(Role::CheckBox, "同时退出它的登录");
    let buttons = scene.driver.nodes();
    let last = buttons
        .iter()
        .rfind(|(_, node)| node.role() == Role::Button && node.label() == Some("移除"));
    let (_, button) = last.unwrap();
    scene.driver.click_node(button);
    scene.settle();
    let params = json!({"agentId": WORK, "signOut": false});
    assert_eq!(scene.requests(), [("agents.remove", params)]);
}

#[test]
fn a_rename_follows_the_agent_until_the_user_edits_its_name() {
    let mut scene = Scene::open(&format!("agents/{WORK}"));
    let rename = |scene: &mut Scene, name: &str| {
        let mut agents = scene.app().product.agents.clone();
        agents.iter_mut().find(|a| a.id == WORK).unwrap().name = name.into();
        scene
            .app()
            .server_event(ServerEvent::AgentsUpdated { agents });
        scene.settle();
    };
    rename(&mut scene, "Work");
    assert_eq!(
        scene.driver.node(Role::TextInput, "名称").value(),
        Some("Work")
    );
    scene.fill(Role::TextInput, "名称", "2");
    rename(&mut scene, "Remote");
    assert_eq!(
        scene.driver.node(Role::TextInput, "名称").value(),
        Some("Work2")
    );
    assert!(scene.requests().is_empty());
}

/// Another client can change what these fields show.
#[test]
fn a_field_follows_the_settings_until_the_user_types_there() {
    let changed = |scene: &mut Scene, settings: Value| {
        scene.app().server_event(ServerEvent::SettingsChanged {});
        let read = scene.app().product.next;
        scene.app().receive_reply(read, settings);
        scene.settle();
    };
    let mut scene = Scene::new("agents/codex", false, (1080., 1200.));
    let codex = |args: &str, env: Value| json!({"agents": {"codex": {"enabled": true, "extraArgs": [args], "env": env}}});
    changed(&mut scene, codex("--one", json!({"A": "1"})));
    scene.click(Role::Button, "启动参数与环境变量");
    assert!(scene.has("--one") && scene.has("A=1"));
    scene.fill(Role::MultilineTextInput, "额外参数", " --mine");
    changed(&mut scene, codex("--one", json!({"A": "1", "B": "2"})));
    scene.save("launch");
    assert!(scene.has("--one --mine") && scene.has("A=1\nB=2"));
    scene.click(Role::Button, "保存");
    let saved = codex("--one --mine", json!({"A": "1", "B": "2"}));
    let sent = scene.requests();
    assert_eq!(sent, [("settings.update", json!({"patch": saved.clone()}))]);
    // It is the user's until the core has taken it.
    let pending = |scene: &mut Scene, key: &str| {
        let mut pending = scene.app().product.pending.iter();
        let asked = pending.find(|(_, pending)| matches!(pending, crate::application::Pending::Data(asked, ..) if *asked == key));
        *asked.expect("a request under way").0
    };
    let write = pending(&mut scene, "settings-write");
    scene
        .app()
        .reject_reply(write, "busy".into(), "busy".into());
    scene.settle();
    let read = pending(&mut scene, "settings");
    let before = codex("--one", json!({"A": "1"}));
    scene.app().receive_reply(read, before);
    scene.settle();
    assert!(scene.has("--one --mine") && scene.has("A=1"));
    changed(&mut scene, saved);
    changed(&mut scene, codex("--two", json!({"C": "3"})));
    assert!(scene.has("--two") && scene.has("C=3"));

    let mut scene = Scene::new("voice", false, (1080., 1600.));
    let voice = |host: &str| {
        let url = format!("http://{host}.example/v1");
        json!({"voice": {"cleanupUrl": url, "terms": [host]}})
    };
    changed(&mut scene, voice("old"));
    changed(&mut scene, voice("new"));
    scene.save("fields");
    assert!(scene.has("http://new.example/v1") && scene.has("new"));
    // Going through the fields writes nothing back.
    for (role, field) in [
        (Role::TextInput, "本地模型接口"),
        (Role::MultilineTextInput, "术语"),
        (Role::TextInput, "本地模型接口"),
    ] {
        scene.click(role, field);
    }
    assert_eq!(scene.requests(), []);
}

#[test]
fn a_harness_that_disappears_does_not_offer_a_different_account() {
    let mut scene = Scene::open("harnesses/claude");
    assert!(scene.has("添加智能体"));
    let app = scene.app();
    app.product
        .agents
        .iter_mut()
        .find(|a| a.id == "claude")
        .unwrap()
        .installed = false;
    assert_eq!(app.addable_harness(None), Some("codex"));
    scene.settle();
    assert!(!scene.has("添加智能体"));
}

#[test]
fn a_manual_harness_check_covers_the_first_automatic_check() {
    let mut scene = Scene::open("harnesses");
    let app = scene.app();
    let mut list: Vec<arco_proto::rpc::HarnessInfo> = serde_json::from_value(harnesses()).unwrap();
    for item in &mut list {
        item.checked_at = None;
    }
    app.product.harnesses.replace(list);
    app.check_harnesses();
    let request = app.product.revisions["harness-check"];
    scene.settle();
    assert_eq!(scene.app().product.revisions["harness-check"], request);
}

#[test]
fn harness_updates_expose_codex_and_require_consent_to_switch_manual_magpie() {
    let mut scene = Scene::open("harnesses");
    let mut items = harnesses();
    let rows = items.as_array_mut().unwrap();
    let codex = rows.iter_mut().find(|row| row["id"] == "codex").unwrap();
    codex["latest"] = json!("0.181.0");
    codex["outdated"] = json!(true);
    codex["command"] = Value::Null;
    rows.push(
        json!({"id":"magpie","name":"Magpie","installed":true,"path":"D:/manual/magpie.exe",
        "version":"0.8.1","source":"native","outdated":true,"latest":"0.9.0","managedUpdate":true,
        "agents":["magpie"],"custom":false}),
    );
    scene
        .app()
        .product
        .harnesses
        .replace(serde_json::from_value(items).unwrap());
    scene.save("available-updates");
    scene.click(Role::Button, "更新 Magpie");
    assert!(scene.requests().is_empty());
    scene.save("switch-magpie");
    scene.click(Role::Button, "取消");
    assert!(scene.requests().is_empty());
    scene.click(Role::Button, "更新 Magpie");
    scene.click(Role::Button, "确认");
    assert_eq!(
        scene.requests(),
        [(
            "harnesses.run",
            json!({
                "harness":"magpie","action":"update","replaceProgram":"D:/manual/magpie.exe"
            })
        )]
    );
    scene.click(Role::Button, "更新 Codex");
    assert_eq!(scene.page(), "harnesses/codex");
    assert!(scene.has("安装并切换"));
    assert!(scene.requests().is_empty());
}

#[test]
fn about_renders_markdown_and_replaces_the_notes_on_recheck() {
    let mut scene = Scene::open("about");
    for (i, heading) in ["会话与工作流", "修复更新提示"].iter().enumerate() {
        let notes = format!(
            "### {heading}\n\n- 支持 **多文件** 粘贴。\n- 选择 `工作流`，再点击 [查看说明](https://example.invalid/release)。"
        );
        let app = scene.app();
        app.fetch("app.checkUpdate", json!({}), "update");
        app.receive_reply(app.product.next, json!({
            "available":true,"latestVersion":"1.1.20","releaseUrl":"https://example.invalid/release",
            "canAutoInstall":true,"notes":notes
        }));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !scene.has(heading) {
            assert!(
                std::time::Instant::now() < deadline,
                "missing heading {heading}"
            );
            scene.settle();
        }
        assert!(!scene.has(&notes));
        if i == 1 {
            assert!(!scene.has("会话与工作流"));
        }
        scene.save(&format!("release-notes-{i}"));
    }
}

#[test]
fn harnesses_say_what_is_newer_and_run_only_what_the_user_starts() {
    let mut scene = Scene::open("harnesses");
    scene.save("list");
    assert_eq!(scene.requests(), []);
    scene.click(Role::Button, "更新 Pi");
    let params = json!({"harness": "pi", "action": "update"});
    assert_eq!(scene.requests(), [("harnesses.run", params)]);
    assert!(!scene.driver.nodes().iter().any(|(_, node)| {
        node.label()
            .is_some_and(|label| label.starts_with("更新 Codex"))
    }));
    let mut list: Vec<arco_proto::rpc::HarnessInfo> = serde_json::from_value(harnesses()).unwrap();
    let pi = list.iter_mut().find(|harness| harness.id == "pi").unwrap();
    pi.task = Some(arco_proto::rpc::HarnessTask {
        action: arco_proto::rpc::HarnessAction::Update,
        output: Some("added 214 packages in 31s".into()),
        error: None,
    });
    scene
        .app()
        .server_event(ServerEvent::HarnessesUpdated { harnesses: list });
    scene.save("updating");
    scene.click(Role::Button, "Pi · 正在更新… · added 214 packages in 31s");
    scene.save("pi");
    scene.click(Role::Button, "取消");
    let params = json!({"harness": "pi"});
    assert_eq!(scene.requests(), [("harnesses.cancel", params)]);

    for page in [
        "harnesses/claude",
        "harnesses/goose",
        "harnesses/kiro",
        "harnesses/codex",
    ] {
        Scene::open(page).save("page");
    }
}

#[test]
fn a_computer_with_an_older_version_is_only_read() {
    for page in [
        "agents",
        "agents/codex",
        "agents/claude",
        "harnesses",
        "harnesses/claude",
    ] {
        let mut scene = Scene::open(page);
        let info = scene.app().product.host.app_info.as_mut().unwrap();
        info.remote_client = true;
        info.full_access = false;
        scene.save("older");
        for label in [
            "添加智能体",
            "检查更新",
            "更新",
            "安装",
            "选择程序…",
            "更新 Pi",
        ] {
            assert!(
                !scene.driver.nodes().iter().any(|(_, node)| {
                    node.role() == Role::Button
                        && node.label() == Some(label)
                        && !node.is_disabled()
                }),
                "{page}: {label}"
            );
        }
        assert_eq!(scene.requests(), []);
    }
}

/// What this window offers in the settings of another computer is what that one's own window does.
#[cfg(windows)]
#[test]
fn the_settings_of_another_computer_offer_what_its_own_window_does() {
    let home = tempfile::tempdir().unwrap();
    let card = "4b7d2e6a-61a4-4c8e-9f1d-2a5c7e0b3d91";
    let controls = |page: &str, elsewhere: bool| -> Vec<String> {
        let mut scene = Scene::open(page);
        let app = scene.app();
        app.product.host.autostart = Some(Some(true));
        if elsewhere {
            let info = app.product.host.app_info.as_mut().unwrap();
            info.remote_client = true;
            let app = std::mem::take(app);
            let view = crate::Conversation::sample_computer(card, "工作室", home.path(), app);
            *scene.app() = *view;
        }
        scene.save(if elsewhere { "elsewhere" } else { "own" });
        let nodes = scene.driver.nodes();
        let works = nodes.iter().filter(|(_, node)| {
            use Role::{
                Button, ComboBox, Link, MenuItem, RadioButton, SpinButton, Switch, TextInput,
            };
            let works = [
                Button,
                ComboBox,
                Link,
                MenuItem,
                RadioButton,
                SpinButton,
                Switch,
                TextInput,
                KEY,
            ];
            works.contains(&node.role())
        });
        works
            .map(|(_, node)| {
                let off = if node.is_disabled() { " (off)" } else { "" };
                format!(
                    "{:?} {}{off}",
                    node.role(),
                    node.label().unwrap_or_default()
                )
            })
            .collect()
    };
    for page in [
        "general",
        "threads",
        "appearance",
        "notifications",
        "agents",
        "agents/codex",
        "agents/claude",
        "agents/pi",
        "agents/claude-0123456789abcdef",
        "harnesses",
        "harnesses/codex",
        "harnesses/claude",
        "harnesses/goose",
        "mcp",
        "voice",
        "remote",
        "about",
    ] {
        let mut own = controls(page, false);
        if page == "remote" {
            // The list of computers to connect to belongs to this PC.
            own.retain(|control| !control.contains("连接另一台电脑"));
        }
        assert_eq!(controls(page, true), own, "{page}");
        assert!(own.len() > 12, "{page}: {own:?}");
    }
}

/// Nobody may be at the other computer, so the question about its restart comes here, and before
/// the download.
#[cfg(windows)]
#[test]
fn an_update_of_another_computer_is_agreed_to_here() {
    let found = json!({"latestVersion": "1.2.0", "available": true, "canAutoInstall": true});
    let install = |scene: &mut Scene| {
        scene.app().product.updates.status = found.clone();
        scene.settle();
        scene.requests();
        scene.click(Role::Button, "安装并重启");
    };
    let mut own = Scene::open("about");
    install(&mut own);
    assert_eq!(own.requests(), [("app.installUpdate", json!({}))]);

    let home = tempfile::tempdir().unwrap();
    let mut scene = Scene::open("about");
    let app = scene.app();
    app.product.host.app_info.as_mut().unwrap().remote_client = true;
    let app = std::mem::take(app);
    let card = "4b7d2e6a-61a4-4c8e-9f1d-2a5c7e0b3d91";
    *scene.app() = *crate::Conversation::sample_computer(card, "工作室", home.path(), app);
    install(&mut scene);
    let (_, _, question) = scene.app().product.dialogs.confirm.clone().unwrap();
    assert!(question.contains("「工作室」"), "{question}");
    assert_eq!(scene.requests(), []);
    scene.save("elsewhere-confirm");
    scene.click(Role::Button, "确认");
    let agreed = json!({"force": true});
    assert_eq!(scene.requests(), [("app.installUpdate", agreed)]);
}

/// A program and an account folder of another computer are chosen among its own files.
#[cfg(windows)]
#[test]
fn programs_and_folders_of_another_computer_are_chosen_there() {
    let home = tempfile::tempdir().unwrap();
    let elsewhere = |page: &str| {
        let mut scene = Scene::open(page);
        let app = scene.app();
        app.product.host.app_info.as_mut().unwrap().remote_client = true;
        let app = std::mem::take(app);
        let card = "4b7d2e6a-61a4-4c8e-9f1d-2a5c7e0b3d91";
        *scene.app() = *crate::Conversation::sample_computer(card, "工作室", home.path(), app);
        scene.settle();
        scene
    };
    let entry = |name: &str, folder: bool| json!({"name": name, "path": format!("C:\\Users\\me\\{name}"), "isDir": folder});
    let listing = json!({"path": "C:\\Users\\me", "parent": "C:\\Users", "entries": [
        entry(".codex-work", true), entry("code", true), entry("codex.exe", false),
    ]});
    // The newest request for a list, and its answer.
    let list = |scene: &mut Scene, answer: Result<Value, (&str, &str)>| {
        let mut asked = None;
        while let Ok(command) = scene.sent.try_recv() {
            if let Command::Rpc(id, "fs.list", params) = command {
                asked = Some((id, params));
            }
        }
        let (id, params) = asked.expect("a request for a list");
        match answer {
            Ok(value) => scene.app().receive_reply(id, value),
            Err((code, message)) => scene.app().reject_reply(id, code.into(), message.into()),
        }
        scene.settle();
        params
    };
    let changed = |scene: &mut Scene| {
        let requests = scene.requests();
        let update = requests
            .into_iter()
            .find(|(method, _)| *method == "settings.update");
        update.expect("a change of the settings").1["patch"]["agents"]["codex"]["binaryPath"]
            .clone()
    };

    let mut scene = elsewhere("harnesses/codex");
    assert!(scene.has("工作室"));
    scene.click(Role::Button, "选择程序…");
    assert_eq!(list(&mut scene, Ok(listing.clone())), json!({}));
    scene.save("program");
    scene.click(Role::Button, "codex.exe");
    assert_eq!(changed(&mut scene), "C:\\Users\\me\\codex.exe");
    // Its path can also be entered. No folder is there, so it is the program.
    scene.click(Role::Button, "选择程序…");
    list(&mut scene, Ok(listing.clone()));
    scene.driver.type_text("D:\\tools\\codex.exe");
    scene.settle();
    scene.click(Role::Button, "前往 D:\\tools\\codex.exe");
    let refusal = (
        "bad_request",
        "Expected an existing absolute directory: D:\\tools\\codex.exe",
    );
    list(&mut scene, Err(refusal));
    assert_eq!(changed(&mut scene), "D:\\tools\\codex.exe");

    let mut scene = elsewhere("agents");
    scene.click(Role::Button, "添加智能体");
    scene.click(Role::Button, "选择目录…");
    list(&mut scene, Ok(listing.clone()));
    scene.save("account-folder");
    assert!(scene.has(".codex-work") && !scene.has("codex.exe"));
    scene.click(Role::Button, ".codex-work");
    let folder = "C:\\Users\\me\\.codex-work";
    let inside = json!({"path": folder, "parent": "C:\\Users\\me", "entries": []});
    assert_eq!(list(&mut scene, Ok(inside)), json!({"path": folder}));
    scene.click(Role::Button, "选择 .codex-work");
    scene.save("account-chosen");
    scene.click(Role::Button, "添加");
    let requests = scene.requests();
    assert_eq!(requests[0].0, "agents.add");
    assert_eq!(requests[0].1["folder"], folder);
}

#[test]
#[ignore = "writes review screenshots"]
fn account_gallery() {
    for page in [
        "agents",
        "agents/codex",
        "agents/claude",
        "agents/pi",
        "harnesses",
        "harnesses/claude",
    ] {
        Scene::new(page, true, (1080., 860.)).save("page");
        let mut narrow = Scene::new(page, false, (440., 860.));
        narrow.name.push_str("-narrow");
        narrow.save("page");
    }
    let mut gallery = Gallery {
        app: app("en", false, 1.),
        open: vec![],
    };
    gallery.app.product.agents = serde_json::from_value(agents()).unwrap();
    gallery.app.product.settings_page = Some("agents/claude".into());
    shoot(&mut gallery, 1080., 860., "accounts-english");
}
