//! Changes on their way to the core. Keys go first, because a server that starts without its key
//! fails, and nothing here is sent twice.
use super::*;

/// The servers that agents have after a change, and what follows it.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Change {
    /// The page that it was made on.
    pub from: String,
    pub servers: BTreeMap<String, Vec<McpServer>>,
    pub keys: Vec<Keys>,
    /// Those of `keys` that the core has by now, before the servers that read them.
    pub given: Vec<Keys>,
    /// The page to show once the change is made.
    pub open: Option<String>,
    /// A server to connect to once then.
    pub check: Option<McpServer>,
}

/// Values for the variables of a server. An empty one is forgotten.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Keys {
    pub server: String,
    pub values: BTreeMap<String, String>,
}

#[derive(Default)]
pub(super) enum Save {
    #[default]
    Idle,
    /// Its keys are on their way.
    Keys(Change),
    Pending(Change),
    /// The connection broke before the core answered.
    Unknown(Change),
}

/// Why a change was not made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Notice {
    pub title: String,
    pub detail: String,
}

impl Notice {
    pub fn new(key: &'static str) -> Self {
        Self {
            title: assets::t(key).to_owned(),
            detail: String::new(),
        }
    }
}

impl Center {
    pub(super) fn saving(&self) -> bool {
        !matches!(self.save, Save::Idle)
    }

    /// Whether the core has what the change wanted.
    fn confirm(&mut self, settings: &Value, change: Change) -> bool {
        let made = change.servers.iter().all(|(agent, servers)| {
            let actual = &settings["agents"][agent]["mcpServers"];
            Vec::<McpServer>::deserialize(actual).is_ok_and(|actual| actual == *servers)
        });
        if made {
            self.finished(change);
        } else {
            self.notice = Some(Notice::new("mcp.changed"));
        }
        made
    }

    fn finished(&mut self, change: Change) {
        self.notice = None;
        self.wanted = change.check;
        if self.page.route == change.from {
            // Each row saves separately. A switch saves no keys at all.
            for keys in change.given {
                for variable in keys.values.keys() {
                    self.page.typed.remove(variable);
                }
            }
            self.page.leave_to = change.open;
        }
    }

    /// The agents whose servers can differ from what Arco showed, after settings were read again.
    pub(crate) fn reconcile(&mut self, settings: &Value) -> Vec<String> {
        self.revision = None;
        if !matches!(self.save, Save::Unknown(_)) {
            return Vec::new();
        }
        let Save::Unknown(change) = std::mem::take(&mut self.save) else {
            return Vec::new();
        };
        let agents = change.servers.keys().cloned().collect();
        self.confirm(settings, change);
        agents
    }

    /// What keeps a change from being sent.
    fn check(&self, change: &Change) -> Result<(), Notice> {
        for (agent, servers) in &change.servers {
            let target = self.targets.iter().find(|target| target.id == *agent);
            for server in servers {
                let namesakes = servers.iter();
                let named = |other: &&McpServer| other.name.eq_ignore_ascii_case(&server.name);
                if let Some(target) = target {
                    if namesakes.filter(named).count() > 1 {
                        return Err(target.taken(server));
                    }
                    if server.enabled && !target.servers.contains(server) {
                        if !self.supports(target, server) {
                            return Err(Notice::new("mcp.unsupported"));
                        }
                        target.takes(server, servers)?;
                    }
                }
            }
            if let Err(reason) = arco_core::mcp::validate(servers) {
                return Err(Notice::new(invalid(reason)));
            }
        }
        Ok(())
    }
}

impl Conversation {
    pub(crate) fn reset_mcp_transport(&mut self) {
        self.product.settings_loaded = false;
        if self.product.mcp.is_none() {
            return;
        }
        self.supersede_fetch("settings");
        self.supersede_fetch("mcp-save");
        self.supersede_fetch("mcp-keys");
        self.supersede_fetch("mcp-keys-save");
        if let Some(center) = self.product.mcp.as_mut() {
            center.keys_asked = false;
            center.look = true;
            center.save = match std::mem::take(&mut center.save) {
                Save::Pending(change) => Save::Unknown(change),
                // The servers were not sent yet, and keys can be typed again.
                Save::Keys(_) => {
                    center.notice = Some(Notice::new("mcp.saveFailed"));
                    Save::Idle
                }
                other => other,
            };
        }
    }

    /// Checks a change and sends its first part.
    pub(super) fn save_mcp(&mut self, change: Change) {
        if !self.product.connected || !self.product.settings_loaded || self.settings_read_only() {
            return;
        }
        let Some(state) = self.product.mcp.as_mut() else {
            return;
        };
        if state.saving() {
            return;
        }
        if let Err(notice) = state.check(&change) {
            state.notice = Some(notice);
            return;
        }
        state.notice = None;
        self.send_mcp_change(change);
    }

    /// Sends the next part of a change: keys, one server at a time, and then the servers.
    fn send_mcp_change(&mut self, change: Change) {
        if !change.keys.is_empty() {
            self.send_mcp_keys(change);
        } else if !change.servers.is_empty() {
            self.send_mcp_servers(change);
        } else if let Some(state) = self.product.mcp.as_mut() {
            state.finished(change);
        }
    }

    fn send_mcp_keys(&mut self, change: Change) {
        let (Some(state), Some(keys)) = (self.product.mcp.as_mut(), change.keys.first()) else {
            return;
        };
        let params = json!({"server": keys.server, "keys": keys.values});
        state.save = Save::Keys(change);
        self.fetch("agents.setMcpKeys", params, "mcp-keys-save");
    }

    fn send_mcp_servers(&mut self, change: Change) {
        let mut params = json!({"patch": {"agents": {}}});
        for (agent, servers) in &change.servers {
            let mut edit = json!({"mcpServers": servers});
            if self.product.settings["agents"][agent].is_null() {
                edit["enabled"] = json!(true);
            }
            params["patch"]["agents"][agent] = edit;
        }
        let Some(state) = self.product.mcp.as_mut() else {
            return;
        };
        state.save = Save::Pending(change);
        self.supersede_fetch("settings");
        self.fetch("settings.update", params, "mcp-save");
    }

    /// The core names the variables it has keys for, and never the keys.
    pub(crate) fn mcp_keys(&mut self, mut value: Value, saved: bool) {
        if saved {
            // A snapshot requested before this write can still arrive afterwards.
            self.supersede_fetch("mcp-keys");
            self.supersede_fetch("mcp-restart");
        }
        let Some(state) = self.product.mcp.as_mut() else {
            return;
        };
        state.stored = serde_json::from_value(value["stored"].take()).unwrap_or_default();
        state.revision = None;
        if !saved || !matches!(state.save, Save::Keys(_)) {
            return;
        }
        let Save::Keys(mut change) = std::mem::take(&mut state.save) else {
            return;
        };
        change.given.push(change.keys.remove(0));
        self.send_mcp_change(change);
    }

    /// Has the core forget the keys of servers that no agent got. Nothing would show these keys. The
    /// page still has what the user typed, so that saving again sends them again.
    fn take_keys_back(&mut self, given: Vec<Keys>) {
        for mut keys in given {
            let targets = self.product.mcp.iter().flat_map(|center| &center.targets);
            let mut servers = targets.flat_map(|target| &target.servers);
            if servers.any(|server| server.name.eq_ignore_ascii_case(&keys.server)) {
                continue;
            }
            keys.values.values_mut().for_each(String::clear);
            let params = json!({"server": keys.server, "keys": keys.values});
            self.fetch("agents.setMcpKeys", params, "mcp-restart");
        }
    }

    pub(crate) fn mcp_saved(&mut self, mut settings: Value) {
        let Some(state) = self.product.mcp.as_mut() else {
            return;
        };
        let Save::Pending(change) = std::mem::take(&mut state.save) else {
            return;
        };
        let agents: Vec<_> = change.servers.keys().cloned().collect();
        if !state.confirm(&settings, change) {
            self.product.settings_loaded = false;
            self.fetch("settings.get", json!({}), "settings");
            return;
        }
        // A concurrent edit to another settings category is not ours to replace.
        for id in &agents {
            let config = &mut self.product.settings["agents"][id];
            if config.is_null() {
                *config = settings["agents"][id].take()
            } else {
                config["mcpServers"] = settings["agents"][id]["mcpServers"].take()
            }
        }
        self.supersede_fetch("settings");
        for id in &agents {
            self.invalidate_mcp_commands(id);
        }
        if let Some(state) = self.product.mcp.as_mut() {
            state.revision = None;
        }
    }

    pub(crate) fn invalidate_mcp_commands(&mut self, id: &str) {
        self.invalidate_model_lists();
        self.recent.invalidate_agent(id);
        self.each_pane(|view| view.reload_mcp_commands(id));
    }

    fn reload_mcp_commands(&mut self, id: &str) {
        if self
            .product
            .thread
            .as_ref()
            .map_or(self.product.agent.as_str(), |t| t.agent_id.as_str())
            != id
        {
            return;
        }
        self.product.commands.clear();
        let epoch = self.product.completions.epoch.wrapping_add(1);
        self.product.completions = Default::default();
        self.product.completions.epoch = epoch;
        self.product.new_options = Default::default();
        if self.selected.is_empty() {
            self.product.replace_options(Vec::new());
        }
        self.supersede_fetch("options");
        if self.product.connected && self.product.settings["agents"][id]["enabled"] != false {
            self.load_options(false);
        }
    }

    /// `key` says which of the requests here failed.
    pub(crate) fn mcp_failed(&mut self, key: &str, code: &str, message: String) {
        let Some(state) = self.product.mcp.as_mut() else {
            return;
        };
        if matches!(key, "mcp-keys" | "mcp-restart") {
            // Without the list, a key shows as missing. An agent that works now takes up a new
            // account when it starts next.
            return;
        }
        let change = match std::mem::take(&mut state.save) {
            Save::Pending(change) | Save::Keys(change) => change,
            other => {
                state.save = other;
                return;
            }
        };
        let notice = if code == "busy" {
            Notice::new("mcp.busy")
        } else {
            Notice {
                detail: message,
                ..Notice::new("mcp.saveFailed")
            }
        };
        let page = self.product.settings_page.as_deref().unwrap_or_default();
        if !page.starts_with("mcp") {
            // The user left, so the page cannot tell them.
            self.status = [notice.title.as_str(), &notice.detail].join(" ");
        }
        state.notice = Some(notice);
        if code == "bad_request" {
            state.scan_again();
        }
        if key == "mcp-save" && !matches!(code, "busy" | "bad_request" | "unauthorized") {
            state.save = Save::Unknown(change);
            self.product.settings_loaded = false;
            if self.product.connected {
                self.fetch("settings.get", json!({}), "settings");
            }
        } else {
            self.take_keys_back(change.given);
        }
    }
}

#[cfg(test)]
impl Conversation {
    fn mcp_request(&self, key: &str) -> u64 {
        let mut pending = self.product.pending.iter();
        let asked = pending.find(|(_, pending)| {
            matches!(pending, crate::application::Pending::Data(asked, ..) if *asked == key)
        });
        *asked.expect("a request under way").0
    }

    /// The core's answer to the change under way: its keys, then its servers.
    pub(crate) fn confirm_mcp_fixture(&mut self) {
        let center = self.product.mcp.as_ref().unwrap();
        if let Save::Keys(change) = &center.save {
            let keys = &change.keys[0];
            let mut stored = center.stored.clone();
            let known = stored.entry(keys.server.to_lowercase()).or_default();
            for (name, value) in &keys.values {
                known.retain(|known| known != name);
                if !value.is_empty() {
                    known.push(name.clone());
                }
            }
            let request = self.mcp_request("mcp-keys-save");
            self.receive_reply(request, json!({"stored": stored}));
        }
        let center = self.product.mcp.as_ref().unwrap();
        let change = match &center.save {
            Save::Pending(change) => change,
            Save::Keys(_) => return self.confirm_mcp_fixture(),
            Save::Idle if center.notice.is_none() => return,
            _ => panic!("No pending MCP edit: {:?}", center.notice),
        };
        let mut value = self.product.settings.clone();
        for (agent, servers) in &change.servers {
            value["agents"][agent]["mcpServers"] = json!(servers);
        }
        self.receive_reply(self.mcp_request("mcp-save"), value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Backend, Command};

    fn fixture() -> (Conversation, Change) {
        let mut app = crate::settings::gallery_tests::app("en", false, 1.);
        app.backend = Some(Backend::recording().0);
        let server = McpServer {
            name: "demo".into(),
            enabled: true,
            command: "example".into(),
            ..Default::default()
        };
        let target = |id: &str| Target {
            id: id.into(),
            name: id.into(),
            native: Some(Ok(vec![])),
            ..Target::default()
        };
        app.product.mcp = Some(Box::new(Center {
            targets: vec![target("codex"), target("claude")],
            ..Default::default()
        }));
        let change = Change {
            servers: [("codex".to_owned(), vec![server])].into(),
            open: Some("mcp/server/codex/demo".into()),
            ..Change::default()
        };
        (app, change)
    }

    fn center(app: &mut Conversation) -> &mut Center {
        app.product.mcp.as_mut().unwrap()
    }

    #[test]
    fn new_and_reenabled_services_require_a_current_scan() {
        let (mut app, mut next) = fixture();
        let state = center(&mut app);
        state.targets[0].native = None;
        assert!(state.check(&next).is_err());
        state.targets[0].native = Some(Ok(vec!["Demo".into()]));
        assert!(state.check(&next).is_err());
        state.targets[0].native = Some(Err("unreadable"));
        assert!(state.check(&next).is_err());
        next.servers.get_mut("codex").unwrap()[0].enabled = false;
        assert!(state.check(&next).is_ok());
    }

    #[test]
    fn a_write_waits_for_load_and_confirmation() {
        let (mut app, next) = fixture();
        let (backend, mut commands) = Backend::recording();
        app.backend = Some(backend);
        app.product.settings_loaded = false;
        app.save_mcp(next.clone());
        assert!(commands.try_recv().is_err());
        app.product.settings_loaded = true;
        app.product.settings = json!({"agents":{"codex":{"enabled":false}}});
        app.save_mcp(next.clone());
        let id = app.product.next;
        app.save_mcp(Change::default());
        assert_eq!(id, app.product.next);
        assert!(app.product.settings["agents"]["codex"]["mcpServers"].is_null());
        app.reject_reply(id, "busy".into(), "busy".into());
        assert!(center(&mut app).notice.is_some() && !center(&mut app).saving());
        assert_eq!(center(&mut app).page.leave_to, None);
        app.save_mcp(next);
        let before = app.product.next;
        app.confirm_mcp_fixture();
        assert_eq!(before, app.product.next);
        assert_eq!(app.product.settings["agents"]["codex"]["enabled"], false);
        let open = center(&mut app).page.leave_to.take();
        assert_eq!(open.as_deref(), Some("mcp/server/codex/demo"));
    }

    #[test]
    fn keys_go_before_the_server_that_reads_them_and_never_into_the_settings() {
        let (mut app, mut next) = fixture();
        let (backend, mut commands) = Backend::recording();
        app.backend = Some(backend);
        app.product.settings = json!({"agents":{"codex":{"enabled":true}}});
        next.servers.get_mut("codex").unwrap()[0].env_vars = vec!["DEMO_KEY".into()];
        next.keys = vec![Keys {
            server: "demo".into(),
            values: [("DEMO_KEY".to_owned(), "typed".to_owned())].into(),
        }];
        app.save_mcp(next);
        app.confirm_mcp_fixture();
        let mut sent = Vec::new();
        while let Ok(command) = commands.try_recv() {
            if let Command::Rpc(_, method, params) = command
                && matches!(method, "agents.setMcpKeys" | "settings.update")
            {
                sent.push((method, params.to_string()));
            }
        }
        let methods: Vec<_> = sent.iter().map(|(method, _)| *method).collect();
        assert_eq!(methods, ["agents.setMcpKeys", "settings.update"]);
        assert!(sent[0].1.contains("typed") && !sent[1].1.contains("typed"));
        assert!(!app.product.settings.to_string().contains("typed"));
        assert_eq!(center(&mut app).stored["demo"], ["DEMO_KEY"]);
    }

    /// Another client can change them at any moment, and the core tells of this change as well.
    #[test]
    fn settings_that_change_during_a_save_are_read_after_it() {
        let changed = |app: &mut Conversation| {
            let event = arco_proto::rpc::ServerEvent::SettingsChanged {};
            app.update_model(crate::backend::Update::event(event));
        };
        for refused in [false, true] {
            let (mut app, mut next) = fixture();
            app.product.settings = json!({"agents":{"codex":{"enabled":true}}});
            next.servers.get_mut("codex").unwrap()[0].env_vars = vec!["DEMO_KEY".into()];
            next.keys = vec![Keys {
                server: "demo".into(),
                values: [("DEMO_KEY".to_owned(), "typed".to_owned())].into(),
            }];
            app.save_mcp(next);
            changed(&mut app);
            let keys = app.mcp_request("mcp-keys-save");
            assert!(center(&mut app).saving() && !app.awaits(&["settings"]));
            app.receive_reply(keys, json!({"stored": {"demo": ["DEMO_KEY"]}}));
            changed(&mut app);
            let servers = app.mcp_request("mcp-save");
            assert!(center(&mut app).saving() && !app.awaits(&["settings"]));
            if refused {
                app.reject_reply(servers, "busy".into(), "busy".into());
            } else {
                app.confirm_mcp_fixture();
            }
            assert!(!center(&mut app).saving() && app.awaits(&["settings"]));
            let state = center(&mut app);
            assert_eq!(state.notice.is_some(), refused);
            assert_eq!(state.page.leave_to.is_some(), !refused);
        }
    }

    #[test]
    fn saving_one_key_or_switching_an_agent_keeps_other_edits() {
        let (mut app, switch) = fixture();
        let state = center(&mut app);
        state.page.typed = [
            ("FIRST".into(), "one".into()),
            ("SECOND".into(), "two".into()),
        ]
        .into();
        app.fetch("agents.mcpKeys", json!({}), "mcp-keys");
        let stale = app.product.next;
        app.save_mcp(Change {
            keys: vec![Keys {
                server: "demo".into(),
                values: [("FIRST".into(), "one".into())].into(),
            }],
            ..Change::default()
        });
        app.confirm_mcp_fixture();
        app.receive_reply(stale, json!({"stored": {}}));
        assert_eq!(center(&mut app).stored["demo"], ["FIRST"]);
        let remaining = BTreeMap::from([("SECOND".to_owned(), "two".to_owned())]);
        assert_eq!(center(&mut app).page.typed, remaining);
        app.save_mcp(switch);
        app.confirm_mcp_fixture();
        assert_eq!(center(&mut app).page.typed, remaining);
    }

    #[test]
    fn a_refused_key_keeps_the_server_from_being_added() {
        let (mut app, mut next) = fixture();
        next.keys = vec![Keys {
            server: "demo".into(),
            values: [("DEMO_KEY".to_owned(), "a\nb".to_owned())].into(),
        }];
        app.save_mcp(next);
        let id = app.product.next;
        app.reject_reply(id, "bad_request".into(), "Paste the whole key".into());
        assert_eq!(app.product.next, id);
        let state = center(&mut app);
        assert_eq!(state.notice.as_ref().unwrap().detail, "Paste the whole key");
        assert!(!state.saving());
    }

    #[test]
    fn keys_of_a_server_that_no_agent_got_do_not_stay() {
        for another_has_it in [false, true] {
            let (mut app, mut next) = fixture();
            let (backend, mut commands) = Backend::recording();
            app.backend = Some(backend);
            if another_has_it {
                center(&mut app).targets[1].servers = next.servers["codex"].clone();
            }
            let typed = [("DEMO_KEY".to_owned(), "typed".to_owned())];
            center(&mut app).page.typed = typed.clone().into();
            next.keys = vec![Keys {
                server: "Demo".into(),
                values: typed.clone().into(),
            }];
            app.save_mcp(next);
            let keys = app.mcp_request("mcp-keys-save");
            app.receive_reply(keys, json!({"stored": {"demo": ["DEMO_KEY"]}}));
            let servers = app.mcp_request("mcp-save");
            app.reject_reply(servers, "busy".into(), "busy".into());
            let sent = std::iter::from_fn(|| commands.try_recv().ok());
            let sent = sent.filter_map(|command| match command {
                Command::Rpc(_, "agents.setMcpKeys", params) => Some(params["keys"].clone()),
                _ => None,
            });
            let mut expected = vec![json!({"DEMO_KEY": "typed"})];
            if !another_has_it {
                expected.push(json!({"DEMO_KEY": ""}));
            }
            assert_eq!(sent.collect::<Vec<_>>(), expected);
            let state = center(&mut app);
            assert!(state.page.typed == typed.into() && !state.saving());
        }
    }

    #[test]
    fn another_computer_is_only_changed_when_it_allows_that() {
        let (mut app, next) = fixture();
        let info = app.product.host.app_info.as_mut().unwrap();
        info.remote_client = true;
        info.full_access = false;
        let before = app.product.next;
        app.save_mcp(next.clone());
        assert_eq!(app.product.next, before);
        app.product.host.app_info.as_mut().unwrap().full_access = true;
        app.save_mcp(next);
        assert_eq!(app.product.next, before + 1);
    }

    #[test]
    fn only_active_agent_changes_invalidate_completion_generation() {
        let (mut app, _) = fixture();
        app.product.connected = false;
        app.product.completions.epoch = 17;
        app.product.completions.commands = Some(vec![]);
        app.invalidate_mcp_commands("claude");
        assert_eq!(app.product.completions.epoch, 17);
        app.invalidate_mcp_commands("codex");
        assert_eq!(app.product.completions.epoch, 18);
        assert!(app.product.completions.commands.is_none());
    }

    #[test]
    fn a_change_reaches_every_open_conversation_of_its_agent() {
        let (mut app, _) = fixture();
        app.open("one".into());
        app.open_beside("two".into());
        app.open_beside("three".into());
        let mut agents = ["claude", "codex", "codex"].into_iter();
        app.each_pane(|view| {
            view.product.thread = None;
            view.product.agent = agents.next().unwrap().into();
            view.product.completions.commands = Some(vec![]);
        });
        app.invalidate_mcp_commands("codex");
        app.each_pane(|view| {
            let kept = view.product.completions.commands.is_some();
            assert_eq!(kept, view.product.agent == "claude");
        });
    }

    #[test]
    fn unknown_delivery_is_reconciled_without_a_second_write() {
        let (mut app, next) = fixture();
        let (backend, _commands) = Backend::recording();
        app.backend = Some(backend);
        app.save_mcp(next.clone());
        let id = app.product.next;
        app.reject_reply(id, "delivery_unknown".into(), "offline".into());
        let read = app.product.next;
        assert!(!app.product.settings_loaded);
        app.save_mcp(next.clone());
        assert_eq!(app.product.next, read);
        let servers = &next.servers["codex"];
        app.receive_reply(
            read,
            json!({"agents":{"codex":{"enabled":true,"mcpServers":servers}}}),
        );
        assert!(app.product.settings_loaded);
        assert!(!center(&mut app).saving() && center(&mut app).notice.is_none());
        assert!(center(&mut app).page.leave_to.is_some());
    }
}
