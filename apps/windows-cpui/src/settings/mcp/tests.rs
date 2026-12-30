//! The MCP pages as a user meets them. With `ARCO_SNAPSHOT_DIR` every step is also saved as a
//! picture for review.
use super::*;
use crate::{
    backend::{Backend, Command, Update},
    settings::gallery_tests::{Gallery, app},
    test_driver::Driver,
};
use arco_proto::rpc::{McpAccountState as State, McpNative, McpTool};
use cpui::accesskit::Role;
use tokio::sync::mpsc::UnboundedReceiver;

const GITHUB: &str = "GITHUB_PERSONAL_ACCESS_TOKEN";
const KEY: Role = Role::PasswordInput;

struct Scene {
    driver: Driver<Gallery>,
    sent: UnboundedReceiver<Command>,
    /// Requests that nobody has answered, and those that the host answers by itself.
    waiting: Vec<(u64, &'static str, Value)>,
    log: Vec<(&'static str, Value)>,
    host: McpHostResult,
    name: String,
}

/// Servers as Arco keeps them: some shared by both agents, one without its key and one switched off.
fn some_servers() -> Value {
    let playwright = json!({"name": "playwright", "enabled": true, "command": "npx",
        "args": ["-y", "@playwright/mcp@0.0.88"]});
    let github = json!({"name": "github", "enabled": true,
        "url": "https://api.githubcopilot.com/mcp/", "bearerEnv": GITHUB});
    let linear = json!({"name": "linear", "enabled": true, "url": "https://mcp.linear.app/mcp"});
    let own = json!({"name": "team-wiki", "enabled": false, "command": "C:/tools/wiki.exe",
        "args": ["--stdio"], "envVars": ["WIKI_KEY"]});
    json!({
        "codex": [playwright, github, linear, own],
        "claude": [playwright, linear],
    })
}

impl Scene {
    fn new(servers: Value, page: &str, language: &str, dark: bool, size: (f32, f32)) -> Self {
        let mut app = app(language, dark, 1.);
        let (backend, sent) = Backend::recording();
        app.backend = Some(backend);
        app.product.settings["agents"] = json!({
            "codex": {"enabled": true, "mcpServers": servers["codex"]},
            "claude": {"enabled": true, "mcpServers": servers["claude"]},
        });
        let native = |agent: &str, path: &str, names: &[&str]| McpNative {
            agent_id: agent.into(),
            path: path.into(),
            names: Some(names.iter().map(|name| (*name).to_owned()).collect()),
        };
        let codex = ["figma", "node_repl"];
        let host = McpHostResult {
            agents: vec![
                native("codex", "C:/Users/demo/.codex/config.toml", &codex),
                native("claude", "C:/Users/demo/.claude.json", &[]),
            ],
            runners: vec!["npx".into()],
            ..McpHostResult::default()
        };
        app.product.settings_page = Some(page.into());
        let gallery = Gallery { app, open: vec![] };
        let mut scene = Self {
            driver: Driver::with_size(gallery, size.0, size.1),
            sent,
            waiting: Vec::new(),
            log: Vec::new(),
            host,
            name: format!(
                "{}{}",
                page.replace('/', "-"),
                if dark { "-dark" } else { "" }
            ),
        };
        scene.settle();
        scene
    }

    fn open(servers: Value, page: &str) -> Self {
        Self::new(servers, page, "zh", false, (1080., 860.))
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.driver.frame();
            self.serve();
        }
        for _ in 0..3 {
            self.driver.frame();
        }
    }

    /// The host answers what it finds in its own files, and leaves the rest to the test.
    fn serve(&mut self) {
        while let Ok(command) = self.sent.try_recv() {
            let Command::Rpc(id, method, params) = command else {
                continue;
            };
            self.log.push((method, params.clone()));
            if method == "agents.mcpHost" {
                let host = json!(self.host);
                self.driver.app.app.receive_reply(id, host);
            } else {
                self.waiting.push((id, method, params));
            }
        }
    }

    /// Answers the oldest request of this kind, and says what was asked.
    fn answer(&mut self, method: &str, answer: Result<Value, &str>) -> Value {
        self.serve();
        let known = self
            .waiting
            .iter()
            .position(|(_, asked, _)| *asked == method);
        let known = known.unwrap_or_else(|| panic!("no {method} in {:?}", self.waiting));
        let (id, _, params) = self.waiting.remove(known);
        let app = &mut self.driver.app.app;
        match answer {
            Ok(value) => app.receive_reply(id, value),
            Err(message) => app.reject_reply(id, "bad_request".into(), message.into()),
        }
        self.settle();
        params
    }

    /// The host refuses the oldest request of this kind.
    fn refuse(&mut self, method: &str, code: &str, message: &str) {
        self.serve();
        let known = self
            .waiting
            .iter()
            .position(|(_, asked, _)| *asked == method);
        let known = known.unwrap_or_else(|| panic!("no {method} in {:?}", self.waiting));
        let (id, ..) = self.waiting.remove(known);
        let app = &mut self.driver.app.app;
        app.reject_reply(id, code.into(), message.into());
        self.settle();
    }

    /// The connection to the host breaks and comes back. Nothing on its way is answered.
    fn reconnect(&mut self) {
        self.serve();
        let app = &mut self.driver.app.app;
        for (id, ..) in self.waiting.drain(..) {
            app.reject_reply(id, "delivery_unknown".into(), "Connection lost".into());
        }
        app.update_model(Update::Disconnected("Connection lost".into()));
        self.settle();
        let app = &mut self.driver.app.app;
        let info = app.product.host.app_info.clone().unwrap();
        app.update_model(Update::Connected(info));
        self.settle();
    }

    fn leave(&mut self) {
        self.driver.app.app.product.settings_page = None;
        self.settle();
    }

    fn labels(&self) -> Vec<String> {
        let nodes = self.driver.nodes();
        let texts = nodes
            .iter()
            .filter_map(|(_, node)| node.label().or(node.value()));
        texts.map(str::to_owned).collect()
    }

    fn center(&mut self) -> Option<&mut Center> {
        self.driver.app.app.product.mcp.as_deref_mut()
    }

    fn page(&self) -> &str {
        let page = self.driver.app.app.product.settings_page.as_deref();
        page.unwrap_or_default()
    }

    fn save(&mut self, step: &str) {
        self.settle();
        let name = format!("mcp-{}-{step}", self.name);
        crate::render_tests::save(&self.driver.r, &name);
    }

    fn click(&mut self, role: Role, label: &str) {
        self.driver.click(role, label);
        self.settle();
    }

    /// Clicks the button whose label begins with a text, such as a row or a card.
    fn choose(&mut self, start: &str) {
        let nodes = self.driver.nodes();
        let begins = |label: Option<&str>| label.is_some_and(|label| label.starts_with(start));
        let found = nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Button && begins(node.label()));
        let (_, node) = found.unwrap_or_else(|| panic!("no button {start}"));
        self.driver.click_node(node);
        self.settle();
    }

    fn fill(&mut self, role: Role, label: &str, text: &str) {
        self.click(role, label);
        self.driver.type_text(text);
        self.settle();
    }

    fn has(&self, text: &str) -> bool {
        self.driver
            .nodes()
            .iter()
            .any(|(_, node)| node.label() == Some(text) || node.value() == Some(text))
    }

    /// Requests that change something, since the last call.
    fn requests(&mut self) -> Vec<(&'static str, Value)> {
        self.serve();
        let mut sent = std::mem::take(&mut self.log);
        sent.retain(|(method, _)| matches!(*method, "settings.update" | "agents.setMcpKeys"));
        sent
    }

    /// The core makes the change under way.
    fn confirm(&mut self) {
        self.driver.app.app.confirm_mcp_fixture();
        self.settle();
    }

    fn servers(&self, agent: &str) -> Vec<McpServer> {
        let settings = &self.driver.app.app.product.settings;
        Vec::deserialize(&settings["agents"][agent]["mcpServers"]).unwrap()
    }

    fn stored(&mut self, server: &str, names: &[&str]) {
        let names = names.iter().map(|name| (*name).to_owned()).collect();
        let center = self.center().unwrap();
        center.stored.insert(server.into(), names);
        center.revision = None;
        self.settle();
    }
}

#[test]
fn hindsight_targets_installed_accounts_even_when_the_agent_is_disabled() {
    let mut scene = Scene::open(json!({"codex":[],"claude":[]}), "mcp");
    let app = &mut scene.driver.app.app;
    app.product.settings["agents"]["claude"]["enabled"] = json!(false);
    for id in ["magpie", "pi", "antigravity", "goose", "custom-test"] {
        let mut agent = app
            .product
            .agents
            .iter()
            .find(|a| a.id == "kiro")
            .unwrap()
            .clone();
        agent.installed = true;
        agent.id = id.into();
        agent.name = id.into();
        app.product.agents.push(agent);
    }
    scene.host.connector = Some(McpServer {
        name: "hindsight-vm".into(),
        command: "python.exe".into(),
        args: vec!["connect.py".into()],
        enabled: true,
        ..Default::default()
    });
    scene.settle();
    scene.driver.app.app.product.settings_page = Some("mcp/market/hindsight-vm".into());
    scene.save("hindsight-agents");
    assert!(scene.has("已停用"));
    scene.click(Role::Switch, "Claude Code");
    scene.click(Role::Switch, "goose");
    scene.click(Role::Button, "添加");
    let requests = scene.requests();
    let [("settings.update", params)] = &requests[..] else {
        panic!("{requests:?}")
    };
    let agents = &params["patch"]["agents"];
    for id in [
        "codex",
        "claude",
        "magpie",
        "pi",
        "antigravity",
        "custom-test",
    ] {
        assert_eq!(agents[id]["mcpServers"][0]["name"], "hindsight-vm", "{id}");
    }
    assert!(agents["claude"].get("enabled").is_none());
    assert!(agents.get("goose").is_none() && agents.get("kiro").is_none());
}

#[test]
fn online_search_can_be_disabled_before_typing() {
    let mut scene = Scene::open(json!({"codex":[],"claude":[]}), "mcp");
    scene.center().unwrap().tab = Tab::Market;
    scene.settle();
    scene.click(Role::Switch, "联网搜索");
    scene.fill(Role::TextInput, "搜索 MCP 服务", "github");
    scene.driver.key(cpui::Key::Enter);
    scene.settle();
    assert!(scene.center().unwrap().market.registry.asked.is_none());
}

#[test]
#[ignore = "queries the public MCP Registry without installing a server"]
fn typing_in_the_market_searches_the_live_registry() {
    let mut scene = Scene::open(json!({"codex":[],"claude":[]}), "mcp");
    scene.center().unwrap().tab = Tab::Market;
    scene.settle();
    scene.fill(Role::TextInput, "搜索 MCP 服务", "context7");
    let start = std::time::Instant::now();
    loop {
        scene.settle();
        let registry = &scene.center().unwrap().market.registry;
        assert!(!registry.failed);
        if !registry.loading() && registry.asked.as_deref() == Some("context7") {
            assert!(
                registry
                    .found
                    .iter()
                    .any(|entry| entry.id == "io.github.upstash/context7")
            );
            break;
        }
        assert!(start.elapsed().as_secs() < 20);
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    scene.save("registry-live");
    assert!(scene.requests().is_empty());
}

#[test]
fn a_server_goes_to_every_agent_and_its_key_goes_first() {
    let mut scene = Scene::open(json!({"codex": [], "claude": []}), "mcp");
    scene.save("empty");
    scene.click(Role::Button, "去市场看看");
    scene.save("market");
    scene.choose("GitHub · ");
    assert_eq!(scene.page(), "mcp/market/github");
    scene.save("listing");
    // A key that is needed is asked for before anything is saved.
    scene.click(Role::Button, "添加");
    assert!(scene.has("需要填写"));
    assert!(scene.requests().is_empty());
    scene.save("listing-without-key");
    scene.fill(KEY, "个人访问令牌", "ghp_secret");
    scene.save("listing-filled");
    scene.click(Role::Button, "添加");
    let requests = scene.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0],
        (
            "agents.setMcpKeys",
            json!({"server": "github", "keys": {GITHUB: "ghp_secret"}})
        )
    );
    scene.confirm();
    let requests = scene.requests();
    let [("settings.update", params)] = &requests[..] else {
        panic!("{requests:?}")
    };
    assert!(!params.to_string().contains("ghp_secret"));
    for agent in ["codex", "claude"] {
        let server = &params["patch"]["agents"][agent]["mcpServers"][0];
        assert_eq!(server["bearerEnv"], GITHUB, "{agent}");
        assert_eq!(scene.servers(agent)[0].name, "github");
    }
    assert_eq!(scene.page(), "mcp/server/codex/github");
    assert!(scene.has("已保存"));
    // It is there now, so the market leads to its own page.
    scene.click(Role::Button, "MCP");
    assert_eq!(scene.page(), "mcp");
    scene.choose("GitHub · ");
    assert_eq!(scene.page(), "mcp/server/codex/github");
}

#[test]
fn an_agent_with_the_name_in_its_own_file_is_left_out() {
    let mut scene = Scene::open(json!({"codex": [], "claude": []}), "mcp/market/figma");
    scene.save("taken");
    assert!(scene.has("Codex 已经有一个叫 figma 的服务"));
    scene.click(Role::Button, "添加");
    let requests = scene.requests();
    let [("settings.update", params)] = &requests[..] else {
        panic!("{requests:?}")
    };
    let agents = params["patch"]["agents"].as_object().unwrap();
    assert_eq!(agents.keys().collect::<Vec<_>>(), ["claude"]);
    scene.confirm();
    assert_eq!(scene.page(), "mcp/server/claude/figma");
}

#[test]
fn the_page_of_a_server_switches_edits_and_removes_it_for_its_agents() {
    let mut scene = Scene::open(some_servers(), "mcp");
    scene.stored("github", &[GITHUB]);
    scene.save("list");
    assert!(scene.has("node_repl") || scene.has("figma  ·  node_repl"));
    scene.choose("GitHub · ");
    assert_eq!(scene.page(), "mcp/server/codex/github");
    scene.save("server");
    // Claude Code gets the same server, and Codex keeps its own list.
    scene.click(Role::Switch, "Claude Code");
    let requests = scene.requests();
    let [("settings.update", params)] = &requests[..] else {
        panic!("{requests:?}")
    };
    let agents = params["patch"]["agents"].as_object().unwrap();
    assert_eq!(agents.keys().collect::<Vec<_>>(), ["claude"]);
    assert_eq!(
        agents["claude"],
        json!({"mcpServers": params["patch"]["agents"]["claude"]["mcpServers"]})
    );
    scene.confirm();
    assert_eq!(scene.servers("claude").len(), 3);
    assert_eq!(scene.page(), "mcp/server/codex/github");
    // Another key replaces the one that is stored.
    scene.fill(KEY, "个人访问令牌", "new");
    scene.click(Role::Button, "保存");
    assert_eq!(scene.requests()[0].1["keys"][GITHUB], "new");
    scene.confirm();
    assert!(scene.requests().is_empty());
    scene.click(Role::Button, "移除");
    scene.save("remove");
    scene.driver.frame();
    let nodes = scene.driver.nodes();
    let remove = nodes
        .iter()
        .rfind(|(_, node)| node.role() == Role::Button && node.label() == Some("移除"))
        .unwrap();
    scene.driver.click_node(&remove.1);
    scene.settle();
    scene.confirm();
    let requests = scene.requests();
    let methods: Vec<_> = requests.iter().map(|(method, _)| *method).collect();
    assert_eq!(methods, ["settings.update"]);
    // The host already forgot the key. Only the latest snapshot can replace the cached names.
    scene.answer("agents.mcpKeys", Ok(json!({"stored":{"github":[GITHUB]}})));
    scene.answer("agents.mcpKeys", Ok(json!({"stored":{}})));
    assert!(scene.center().unwrap().stored.is_empty());
    assert_eq!(scene.page(), "mcp");
    for agent in ["codex", "claude"] {
        assert!(scene.servers(agent).iter().all(|s| s.name != "github"));
    }
}

#[test]
fn losing_the_last_server_of_a_disabled_agent_refreshes_stored_names() {
    let mut app = app("en", false, 1.);
    let mut state = Center::default();
    app.product.settings["agents"] = json!({
        "codex": {"enabled":false, "mcpServers":some_servers()["codex"]}
    });
    state.sync(&app.product);
    assert!(state.targets.iter().any(|target| target.id == "codex"));
    state.keys_asked = true;
    app.product.settings["agents"]["codex"]["mcpServers"] = json!([]);
    app.supersede_fetch("settings");
    state.sync(&app.product);
    assert!(!state.targets.iter().any(|target| target.id == "codex"));
    assert!(!state.keys_asked);
}

#[test]
fn a_server_checks_accounts_again_only_for_agents_switched_back_on() {
    let mut scene = Scene::open(some_servers(), "mcp/server/codex/linear");
    scene.answer("agents.mcpAccount", Ok(account("signed_in")));
    scene.answer("agents.mcpAccount", Ok(account("signed_out")));
    scene.click(Role::Switch, "Claude Code");
    scene.confirm();
    let linear = scene.servers("codex")[2].clone();
    assert!(
        scene
            .center()
            .unwrap()
            .accounts
            .get(&linear, "claude")
            .is_none()
    );
    scene.click(Role::Switch, "Claude Code");
    scene.confirm();
    let asked = scene.answer("agents.mcpAccount", Ok(account("signed_in")));
    assert_eq!(asked["agentId"], "claude");
    assert!(
        !scene
            .waiting
            .iter()
            .any(|(_, method, _)| *method == "agents.mcpAccount")
    );
    scene.click(Role::Button, "检查");
    let refused = json!({"tools": [], "tunnel": null, "cleanupFailed": false, "failure": {"kind": "unauthorized"}});
    scene.answer("agents.checkMcp", Ok(refused));
    scene.click(Role::Button, "MCP");
    assert!(scene.has("Linear · mcp.linear.app"));
}

#[test]
fn each_agent_signs_in_with_its_own_program() {
    let mut scene = Scene::open(some_servers(), "mcp");
    let linear = scene.servers("codex")[2].clone();
    let page = "https://mcp.linear.app/authorize?x=1";
    let accounts = &mut scene.center().unwrap().accounts;
    accounts.sample(&linear, "codex", State::SignedIn, None);
    accounts.sample(&linear, "claude", State::SignedOut, None);
    scene.save("signed-out");
    assert!(scene.has("Linear · mcp.linear.app · 需要登录"));
    scene.choose("Linear · ");
    // Nothing starts for an account that is known.
    scene.save("accounts");
    assert!(scene.has("已登录") && scene.has("退出登录") && scene.has("登录"));
    let accounts = &mut scene.center().unwrap().accounts;
    accounts.sample(&linear, "claude", State::SignedOut, Some(page));
    scene.save("signing-in");
    assert!(scene.has("请在浏览器里完成登录") && scene.has("重新打开登录页"));
}

#[test]
fn a_command_and_a_configuration_become_servers() {
    let mut scene = Scene::open(json!({"codex": [], "claude": []}), "mcp");
    scene.click(Role::Button, "自定义");
    assert_eq!(scene.page(), "mcp/new");
    scene.save("new");
    scene.click(Role::Button, "添加");
    assert!(scene.has("请填写名称，只能用英文字母、数字、- 和 _"));
    scene.fill(Role::TextInput, "名称", "wiki");
    scene.fill(Role::TextInput, "命令", r#""C:\My Tools\wiki.exe" --stdio"#);
    scene.click(Role::Button, "添加变量");
    scene.fill(Role::TextInput, "变量名", "WIKI_KEY");
    scene.fill(KEY, "值", "secret");
    scene.save("new-command");
    scene.click(Role::Switch, "Claude Code");
    scene.click(Role::Button, "添加");
    scene.confirm();
    let requests = scene.requests();
    assert_eq!(requests[0].1["keys"], json!({"WIKI_KEY": "secret"}));
    let agents = requests[1].1["patch"]["agents"].as_object().unwrap();
    assert_eq!(agents.keys().collect::<Vec<_>>(), ["codex"]);
    let server = &scene.servers("codex")[0];
    assert_eq!(server.command, r"C:\My Tools\wiki.exe");
    assert_eq!(server.args, ["--stdio"]);
    assert_eq!(server.env_vars, ["WIKI_KEY"]);
    assert_eq!(scene.page(), "mcp/server/codex/wiki");
    // An edit shows the command and never the key.
    scene.click(Role::Button, "编辑");
    assert_eq!(scene.page(), "mcp/edit/codex/wiki");
    scene.save("edit");
    assert!(!scene.has("secret"));

    let mut scene = Scene::open(json!({"codex": [], "claude": []}), "mcp/new");
    scene.click(Role::RadioButton, "JSON");
    scene.fill(
        Role::MultilineTextInput,
        "mcpServers",
        r#"{"mcpServers":{"a":{"command":"npx","args":["-y","demo"],"env":{"A_KEY":"one"}},"b":{"url":"https://demo.test/mcp"}}}"#,
    );
    scene.save("new-json");
    scene.click(Role::Button, "添加 2 个");
    scene.confirm();
    assert_eq!(scene.servers("codex").len(), 2);
    assert_eq!(scene.servers("claude").len(), 2);
    assert_eq!(scene.page(), "mcp");
}

#[test]
fn leaving_the_pages_lets_go_of_them() {
    let mut scene = Scene::open(some_servers(), "mcp");
    assert!(scene.center().is_some());
    scene.click(Role::Link, "关于");
    assert!(scene.center().is_none());
    // A change under way is still answered.
    let mut scene = Scene::open(some_servers(), "mcp/server/codex/github");
    scene.click(Role::Switch, "Codex");
    scene.driver.app.app.product.settings_page = None;
    scene.settle();
    assert!(scene.center().is_some());
    scene.confirm();
    assert!(scene.center().is_none());
}

#[test]
fn only_a_computer_with_an_older_version_keeps_its_servers_to_itself() {
    let mut scene = Scene::open(some_servers(), "general");
    let info = scene.driver.app.app.product.host.app_info.as_mut().unwrap();
    info.remote_client = true;
    info.full_access = false;
    scene.click(Role::Link, "MCP");
    scene.save("remote");
    assert!(scene.has(assets::t("settings.remoteReadOnly")));
    assert!(scene.center().is_none());
    // One with this version leaves nothing out.
    let info = scene.driver.app.app.product.host.app_info.as_mut();
    info.unwrap().full_access = true;
    scene.settle();
    assert!(scene.has("GitHub · api.githubcopilot.com") || scene.center().is_some());
}

/// Pictures of every page in the sizes and themes that are easy to get wrong.
#[test]
#[ignore = "writes pictures for review"]
fn mcp_gallery() {
    let sizes = [("wide", (1152., 860.)), ("narrow", (560., 780.))];
    for (size, area) in sizes {
        for (language, dark) in [("zh", false), ("zh", true), ("de", false)] {
            for page in [
                "mcp",
                "mcp/market/postgres",
                "mcp/server/codex/playwright",
                "mcp/server/codex/linear",
            ] {
                let mut scene = Scene::new(some_servers(), page, language, dark, area);
                scene.name = format!(
                    "{}-{language}-{size}{}",
                    page.replace('/', "-"),
                    if dark { "-dark" } else { "" }
                );
                sample_state(&mut scene);
                scene.save("page");
                if page == "mcp" {
                    scene.center().unwrap().tab = Tab::Market;
                    scene.save("market");
                    scene.center().unwrap().search = "数据库".into();
                    scene.save("search");
                }
            }
        }
    }
}

/// A checked server with tools, one that failed, and an agent that is signed in.
fn sample_state(scene: &mut Scene) {
    let servers = scene.servers("codex");
    let tool = |name: &str, detail: &str| McpTool {
        name: name.into(),
        detail: detail.into(),
    };
    let tools: Vec<_> = (0..23)
        .map(|n| match n % 3 {
            0 => tool(&format!("browser_click_{n}"), "Perform click on a web page"),
            1 => tool(&format!("browser_navigate_{n}"), "Navigate to a URL and wait until the page has loaded, with everything that it shows at the start"),
            _ => tool(&format!("browser_close_{n}"), ""),
        })
        .collect();
    let report = McpCheckResult {
        tools,
        ..McpCheckResult::default()
    };
    let center = scene.center().unwrap();
    center.checks.push(Check {
        server: servers[0].clone(),
        state: Checked::Done(Ok(report)),
    });
    let failure = McpFailure::Closed("Error: Cannot find module 'wiki'".into());
    center.checks.push(Check {
        server: servers[3].clone(),
        state: Checked::Done(Err(failure)),
    });
    let accounts = &mut center.accounts;
    accounts.sample(&servers[2], "codex", State::SignedIn, None);
    accounts.sample(&servers[2], "claude", State::SignedOut, None);
}

#[test]
fn mcp_agent_arguments_are_safe() {
    let mut s = McpServer {
        name: "hindsight".into(),
        url: "http://127.0.0.1:8888/mcp".into(),
        enabled: true,
        ..Default::default()
    };
    assert!(arco_core::mcp::validate(&[s.clone()]).is_ok());
    for bad in [
        "http://example.org",
        "https://example.org/?token=value",
        "https://name:pw@example.org/",
    ] {
        s.url = bad.into();
        assert!(arco_core::mcp::validate(&[s.clone()]).is_err())
    }
}

#[test]
fn names_are_made_safe_and_variables_start_with_a_letter() {
    assert_eq!(safe_name(" my server.v2 "), "my-server-v2");
    assert_eq!(token_variable("my-server"), "MY_SERVER_TOKEN");
    assert_eq!(token_variable("12306"), "_12306_TOKEN");
}

#[test]
fn a_new_host_scan_replaces_its_connector_and_missing_keys_immediately() {
    let mut scene = Scene::open(some_servers(), "mcp");
    let mut host = scene.host.clone();
    let state = scene.center().unwrap();
    host.connector = Some(McpServer {
        name: "hindsight-vm".into(),
        command: "example".into(),
        ..Default::default()
    });
    host.variables.push(GITHUB.into());
    let connector = |listing: &Listing| listing.id == "hindsight-vm";
    let github = |server: &&Installed| server.server.name == "github";
    state.read(host);
    assert!(state.listings.iter().any(connector));
    assert!(
        state
            .servers
            .iter()
            .find(github)
            .unwrap()
            .missing
            .is_empty()
    );
    state.read(McpHostResult::default());
    assert!(!state.listings.iter().any(connector));
    assert_eq!(state.servers.iter().find(github).unwrap().missing, [GITHUB]);
}

#[test]
fn an_agent_with_another_folder_has_its_file_read_again() {
    let mut scene = Scene::open(some_servers(), "mcp");
    let looks = |scene: &mut Scene| {
        let sent = std::mem::take(&mut scene.log).into_iter();
        sent.filter(|(method, _)| *method == "agents.mcpHost")
            .count()
    };
    assert_eq!(looks(&mut scene), 1);
    let app = &mut scene.driver.app.app;
    app.product.settings["agents"]["codex"]["env"] = json!({"CODEX_HOME": "D:/other"});
    *app.product.revisions.entry("settings").or_default() += 1;
    scene.settle();
    assert_eq!(looks(&mut scene), 1);
    // Another change of the settings says nothing about the files.
    let app = &mut scene.driver.app.app;
    *app.product.revisions.entry("settings").or_default() += 1;
    scene.settle();
    assert_eq!(looks(&mut scene), 0);
}

#[test]
fn the_host_checks_a_server_and_an_agent_signs_in_there() {
    let mut scene = Scene::open(some_servers(), "mcp/server/codex/linear");
    let account = |state: &str| json!({"state": state, "tools": []});
    // Each agent that uses the server is asked once whether it is signed in.
    for agent in ["codex", "claude"] {
        let params = scene.answer("agents.mcpAccount", Ok(account("signed_out")));
        assert_eq!(params["agentId"], agent);
        assert_eq!(params["server"]["url"], "https://mcp.linear.app/mcp");
    }
    scene.click(Role::Button, "检查");
    let refused = json!({"tools": [], "tunnel": null, "cleanupFailed": false,
        "failure": {"kind": "unauthorized"}});
    scene.answer("agents.checkMcp", Ok(refused));
    assert!(
        scene.has(assets::t("mcp.reachable")),
        "{:?}",
        scene.labels()
    );
    scene.click(Role::Button, "登录");
    let page = "https://mcp.linear.app/authorize?x=1";
    let begun = json!({"id": "one", "page": page, "opened": true});
    scene.answer("agents.mcpSignIn", Ok(begun));
    assert!(scene.has("重新打开登录页"));
    let params = scene.answer("agents.mcpSignInEnd", Ok(account("signed_in")));
    assert_eq!(params, json!({"id": "one"}));
    assert!(scene.has("已登录"));
    // The agents that use it start again with the new account.
    let restart = json!({"server": "linear", "keys": {}});
    assert_eq!(scene.requests(), [("agents.setMcpKeys", restart)]);
}

#[test]
#[ignore = "offscreen MCP settings benchmark"]
fn mcp_frame_cost() {
    use cpui::{App, Context, Offscreen, Theme};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui)
        }
    }
    let mut app = app("zh", false, 1.);
    let servers: Vec<McpServer> = (0..32)
        .map(|i| McpServer {
            name: format!("demo-{i}"),
            command: "fixture".into(),
            ..Default::default()
        })
        .collect();
    app.product.settings = json!({"agents":{"codex":{"enabled":true,"mcpServers":servers}}});
    let fonts = crate::assets::fonts(&app.product.prefs);
    let mut target = Offscreen::with_fonts(1152., 780., 1.25, &fonts).unwrap();
    let mut context = Context::new(Theme {
        motion: 0.,
        ..Theme::light()
    });
    let mut page = Page(app);
    for (scenario, route) in [
        ("installed", "mcp"),
        ("tools", "mcp/server/codex/demo-0"),
        ("market", "mcp"),
        ("listing", "mcp/market/github"),
    ] {
        page.0.product.settings_page = Some(route.into());
        for _ in 0..4 {
            context.frame(&mut target, &mut page);
        }
        let center = page.0.product.mcp.as_mut().unwrap();
        assert_eq!(center.servers.len(), 32);
        if scenario == "tools" {
            let tools = (0..512).map(|n| McpTool {
                name: format!("tool-{n}"),
                detail: "What this tool does for the agent".into(),
            });
            center.checks.push(Check {
                server: servers[0].clone(),
                state: Checked::Done(Ok(McpCheckResult {
                    tools: tools.collect(),
                    ..McpCheckResult::default()
                })),
            });
        }
        if scenario == "market" {
            center.tab = Tab::Market;
        }
        // The first frame draws every logo that it shows.
        let start = std::time::Instant::now();
        context.frame(&mut target, &mut page);
        let first = start.elapsed().as_micros();
        for _ in 0..8 {
            context.frame(&mut target, &mut page);
        }
        let before = page.0.product.next;
        let mut times = Vec::new();
        for _ in 0..100 {
            let start = std::time::Instant::now();
            context.frame(&mut target, &mut page);
            times.push(start.elapsed().as_micros());
        }
        times.sort_unstable();
        assert_eq!(before, page.0.product.next);
        println!(
            "MCP {scenario} n=100 first_us={first} p50_us={} p95_us={} rpc=0",
            times[49], times[94]
        );
    }
}

/// An agent begins to sign in to a server.
fn beginning() -> Scene {
    let mut scene = Scene::open(some_servers(), "mcp/server/codex/linear");
    for _ in ["codex", "claude"] {
        scene.answer("agents.mcpAccount", Ok(account("signed_out")));
    }
    scene.click(Role::Button, "登录");
    scene
}

/// The host names the sign-in and its page, which the agent's program has opened there.
fn begun() -> Value {
    json!({"id": "one", "page": "https://mcp.linear.app/authorize?x=1", "opened": true})
}

fn account(state: &str) -> Value {
    json!({"state": state, "tools": []})
}

/// The browser asks the user for the account.
fn signing_in() -> Scene {
    let mut scene = beginning();
    scene.answer("agents.mcpSignIn", Ok(begun()));
    scene.requests();
    scene
}

#[test]
fn a_sign_in_goes_on_without_its_page() {
    let mut scene = signing_in();
    scene.leave();
    // For a paired computer, the port that the browser comes back to stays open for as long.
    assert!(scene.center().is_some_and(|center| center.signing_in()));
    scene.answer("agents.mcpSignInEnd", Ok(account("signed_in")));
    // The idle conversations take up the new account.
    let restart = json!({"server": "linear", "keys": {}});
    assert_eq!(scene.requests(), [("agents.setMcpKeys", restart)]);
    assert!(scene.center().is_none());
}

#[test]
fn a_sign_in_that_fails_tells_a_user_who_left_the_page() {
    let failure = "linear · 登录没有完成 · Access was denied";
    for (leaves, cancels) in [(true, false), (false, false), (true, true)] {
        let mut scene = signing_in();
        if cancels {
            scene.click(Role::Button, "取消");
        }
        if leaves {
            scene.leave();
        }
        scene.refuse("agents.mcpSignInEnd", "auth_required", "Access was denied");
        let told = scene.driver.app.app.status == failure;
        assert_eq!(told, leaves && !cancels, "{leaves} {cancels}");
        // The page itself says why.
        assert_eq!(scene.has("Access was denied"), !leaves);
        assert!(scene.requests().is_empty());
    }
}

/// The user gives up while the agent's program is still on its way to the page.
#[test]
fn a_sign_in_that_is_given_up_at_once_is_stopped_on_the_host() {
    for leaves in [false, true] {
        let mut scene = beginning();
        scene.click(Role::Button, "取消");
        assert!(!scene.center().unwrap().signing_in());
        assert!(!scene.has("取消") && scene.has("登录"));
        if leaves {
            scene.leave();
        }
        // The host names what it had begun by then. That ends, and nobody waits for it.
        scene.answer("agents.mcpSignIn", Ok(begun()));
        let given_up = scene.answer("agents.cancelMcpSignIn", Ok(json!({})));
        assert_eq!(given_up, json!({"id": "one"}));
        let mut waiting = scene.waiting.iter();
        assert!(!waiting.any(|(_, method, _)| *method == "agents.mcpSignInEnd"));
        assert_eq!(scene.center().is_none(), leaves);
    }
}

#[test]
fn a_sign_in_goes_on_after_the_connection_was_lost() {
    for leaves in [false, true] {
        let mut scene = signing_in();
        if leaves {
            scene.leave();
        }
        scene.reconnect();
        assert!(scene.center().is_some_and(|center| center.signing_in()));
        assert_eq!(scene.driver.app.app.status, "");
        let end = scene.answer("agents.mcpSignInEnd", Ok(account("signed_in")));
        assert_eq!(end, json!({"id": "one"}));
        let restart = json!({"server": "linear", "keys": {}});
        assert_eq!(scene.requests(), [("agents.setMcpKeys", restart)]);
    }
}

/// The host started again meanwhile, or its answer was lost with the connection.
#[test]
fn the_agent_says_how_a_sign_in_ended_that_the_host_no_longer_knows() {
    for (state, failed) in [("signed_in", false), ("signed_out", true)] {
        let mut scene = signing_in();
        scene.leave();
        scene.reconnect();
        scene.refuse("agents.mcpSignInEnd", "bad_request", "This sign-in is over");
        let asked = scene.answer("agents.mcpAccount", Ok(account(state)));
        assert_eq!(asked["agentId"], "codex");
        let told = scene.driver.app.app.status == "linear · 登录没有完成";
        assert_eq!((told, scene.requests().is_empty()), (failed, failed));
    }
}
