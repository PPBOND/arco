use super::*;

#[derive(Default)]
pub(super) enum Save {
    #[default]
    Idle,
    Pending(Vec<McpServer>),
    Unknown(Vec<McpServer>),
}

impl Center {
    fn confirm(&mut self, settings: &Value, expected: Vec<McpServer>) -> bool {
        let actual = &settings["agents"][&self.agent]["mcpServers"];
        if Vec::<McpServer>::deserialize(actual).is_ok_and(|v| v == expected) {
            self.servers = expected;
            self.browsing = false;
            self.editor = None;
            self.remove = None;
            self.checked = None;
            self.notice = None;
            true
        } else {
            self.notice = Some("Server settings changed. Review before retrying.".into());
            false
        }
    }

    pub(crate) fn reconcile(&mut self, settings: &Value) -> Option<String> {
        self.revision = None;
        if matches!(self.save, Save::Unknown(_))
            && let Save::Unknown(expected) = std::mem::take(&mut self.save)
        {
            self.confirm(settings, expected);
            return Some(self.agent.clone());
        }
        None
    }

    fn check_save(&self, next: &[McpServer]) -> Result<(), &'static str> {
        arco_core::mcp::validate(next)?;
        for server in next {
            if !server.enabled || self.servers.contains(server) {
                continue;
            }
            match &self.native {
                Some(Ok(native))
                    if native
                        .names
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(&server.name)) =>
                {
                    return Err("Name already used by agent");
                }
                Some(Ok(_)) => {}
                Some(Err(_)) => {
                    return Err("Cannot verify agent configuration. Rescan before enabling.");
                }
                None => return Err("Wait for the agent configuration scan to finish."),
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
        if let Some(center) = self.product.mcp.as_mut()
            && let Save::Pending(_) = center.save
            && let Save::Pending(expected) = std::mem::take(&mut center.save)
        {
            center.save = Save::Unknown(expected);
        }
    }

    pub(super) fn save_mcp(&mut self, servers: Vec<McpServer>) {
        if !self.product.connected || !self.product.settings_loaded || !self.local_mcp_allowed() {
            return;
        }
        let Some(state) = self.product.mcp.as_mut() else {
            return;
        };
        if !matches!(state.save, Save::Idle) {
            return;
        }
        if let Err(message) = state.check_save(&servers) {
            state.notice = Some(message.into());
            return;
        }
        let id = &state.agent;
        let mut edit = json!({"mcpServers":servers});
        if self.product.settings["agents"][id].is_null() {
            edit["enabled"] = json!(true)
        }
        let mut params = json!({"patch":{"agents":{}}});
        params["patch"]["agents"][id] = edit;
        state.notice = None;
        state.save = Save::Pending(servers);
        self.supersede_fetch("settings");
        self.fetch("settings.update", params, "mcp-save");
    }

    pub(crate) fn mcp_saved(&mut self, mut settings: Value) {
        let Some(state) = self.product.mcp.as_mut() else {
            return;
        };
        let Save::Pending(expected) = std::mem::take(&mut state.save) else {
            return;
        };
        if !state.confirm(&settings, expected) {
            self.product.settings_loaded = false;
            self.fetch("settings.get", json!({}), "settings");
            return;
        }
        // A concurrent edit to another settings category is not ours to replace.
        let id = &state.agent;
        let config = &mut self.product.settings["agents"][id];
        if config.is_null() {
            *config = settings["agents"][id].take()
        } else {
            config["mcpServers"] = settings["agents"][id]["mcpServers"].take()
        }
        let id = id.clone();
        self.supersede_fetch("settings");
        self.invalidate_mcp_commands(&id);
    }

    pub(crate) fn invalidate_mcp_commands(&mut self, id: &str) {
        self.recent.invalidate_agent(id);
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
        self.product.replace_options(Vec::new());
        self.supersede_fetch("options");
        if self.product.connected && self.product.settings["agents"][id]["enabled"] != false {
            self.load_options(false);
        }
    }

    pub(crate) fn mcp_failed(&mut self, code: &str, message: String) {
        let Some(state) = self.product.mcp.as_mut() else {
            return;
        };
        let Save::Pending(expected) = std::mem::take(&mut state.save) else {
            return;
        };
        state.notice = Some(message);
        if code == "bad_request" {
            state.native = None
        }
        if !matches!(code, "busy" | "bad_request" | "unauthorized") {
            state.save = Save::Unknown(expected);
            self.product.settings_loaded = false;
            if self.product.connected {
                self.fetch("settings.get", json!({}), "settings");
            }
        }
    }
}

#[cfg(test)]
impl Conversation {
    pub(crate) fn confirm_mcp_fixture(&mut self) {
        let center = self.product.mcp.as_ref().unwrap();
        let Save::Pending(expected) = &center.save else {
            panic!("No pending MCP edit: {:?}", center.notice)
        };
        let mut value = self.product.settings.clone();
        value["agents"][&center.agent]["mcpServers"] = json!(expected);
        self.receive_reply(self.product.next, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Backend;

    fn fixture() -> (Conversation, Vec<McpServer>) {
        let mut app = crate::settings::gallery_tests::app("en", false, 1.);
        app.backend = Some(Backend::recording().0);
        let server = McpServer {
            name: "demo".into(),
            enabled: true,
            command: "example".into(),
            ..Default::default()
        };
        app.product.mcp = Some(Box::new(Center {
            agent: "codex".into(),
            native: Some(Ok(Native {
                names: vec![],
                labels: String::new(),
            })),
            editor: Some(Editor::new(server.clone())),
            ..Default::default()
        }));
        (app, vec![server])
    }

    #[test]
    fn new_and_reenabled_services_require_a_current_scan() {
        let (mut app, mut next) = fixture();
        let state = app.product.mcp.as_mut().unwrap();
        state.native = None;
        assert!(state.check_save(&next).is_err());
        state.native = Some(Ok(Native {
            names: vec!["Demo".into()],
            labels: "Demo".into(),
        }));
        assert!(state.check_save(&next).is_err());
        next[0].enabled = false;
        assert!(state.check_save(&next).is_ok());
    }
    #[test]
    fn mcp_write_waits_for_load_and_confirmation() {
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
        app.save_mcp(vec![]);
        assert_eq!(id, app.product.next);
        assert!(app.product.settings["agents"]["codex"]["mcpServers"].is_null());
        app.reject_reply(id, "busy".into(), "busy".into());
        assert!(app.product.mcp.as_ref().unwrap().editor.is_some());
        app.save_mcp(next);
        let before = app.product.next;
        app.confirm_mcp_fixture();
        assert_eq!(before, app.product.next);
        assert_eq!(app.product.settings["agents"]["codex"]["enabled"], false);
        assert!(app.product.mcp.as_ref().unwrap().editor.is_none());
    }
    #[test]
    fn ssh_and_remote_settings_cannot_launch_local_probes_or_save() {
        let (mut app, next) = fixture();
        app.product.host.app_info.as_mut().unwrap().remote_client = true;
        let before = app.product.next;
        assert!(!app.local_mcp_allowed());
        app.save_mcp(next);
        assert_eq!(app.product.next, before);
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
        app.receive_reply(
            read,
            json!({"agents":{"codex":{"enabled":true,"mcpServers":next}}}),
        );
        assert!(app.product.settings_loaded);
        assert!(app.product.mcp.as_ref().unwrap().editor.is_none());
    }
}
