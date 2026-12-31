use super::{Core, child_tools::Grant};
use crate::access::Access;
use crate::computer::{Connection, Review, TOOLS, error};
use arco_agent_api::children::ToolServer;
use serde_json::{Value, json};
use std::sync::Arc;

fn desktop_review(agent: &str, options: &[arco_proto::ConfigOption]) -> Review {
    // Access::of checks the active Magpie choice's name as well as its wire ID.
    // Pi can omit its access selector. Its implicit default cannot grant unattended control.
    if Access::of(agent, options) == Some(Access::Everything)
        && (arco_proto::harness_of(agent) != "pi"
            || options
                .iter()
                .any(|o| o.id == arco_proto::ACCESS_OPTION && !o.current_value.is_empty()))
    {
        Review::Unattended
    } else {
        Review::Standard
    }
}

impl Core {
    pub(crate) async fn answer_computer(&self, grant: &Grant, mut message: Value) -> Option<Value> {
        if message["method"] == "notifications/cancelled" {
            if let Some(thread) = grant.thread.get().and_then(|id| self.sessions.get(id)) {
                let mut state = thread.state.lock().unwrap();
                if state
                    .child_tools
                    .computer
                    .as_ref()
                    .is_some_and(|g| std::ptr::eq(Arc::as_ptr(g), grant))
                    && let Some(connection) = state.relay.computer.as_mut()
                {
                    connection.cancel(&message["params"]["requestId"]);
                }
            }
            return None;
        }
        let id = message.get_mut("id")?.take();
        if id.is_null() {
            return None;
        }
        let result = match message["method"].as_str().unwrap_or_default() {
            "initialize" => {
                if let Some(pid) = message["arcoRelayPid"]
                    .as_u64()
                    .and_then(|p| u32::try_from(p).ok())
                    && let Some(process) = arco_agent_api::process::RelayProcess::register(pid)
                {
                    *grant.relay.lock().unwrap() = Some(process);
                }
                let revision = super::child_tools::protocol_revision(&message["params"]);
                json!({"protocolVersion":revision,"capabilities":{"tools":{}},"serverInfo":{"name":ToolServer::COMPUTER_NAME,"version":env!("CARGO_PKG_VERSION")}})
            }
            "ping" => json!({}),
            "tools/list" if self.home.settings_snapshot().computer_use => json!({"tools":*TOOLS}),
            "tools/list" => json!({"tools":[]}),
            "tools/call" => match self.computer_request(grant, &id, message["params"].take()) {
                Ok(answer) => answer
                    .await
                    .unwrap_or_else(|_| error("Computer Use stopped")),
                Err(reason) => error(&reason.to_string()),
            },
            _ => {
                return Some(
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}),
                );
            }
        };
        let mut reply = json!({"jsonrpc":"2.0","id":id});
        reply["result"] = result;
        Some(reply)
    }

    fn computer_request(
        &self,
        grant: &Grant,
        id: &Value,
        params: Value,
    ) -> anyhow::Result<tokio::sync::oneshot::Receiver<Value>> {
        use anyhow::{Context, ensure};
        let revoke = self.revoke_computer.subscribe();
        ensure!(
            self.home.settings_snapshot().computer_use && !self.is_shutting_down(),
            "Computer Use is off"
        );
        let thread = grant
            .thread
            .get()
            .and_then(|id| self.sessions.get(id))
            .context("No live conversation")?;
        let mut state = thread.state.lock().unwrap();
        ensure!(
            state.active()
                && state.session.is_some()
                && state.relay.turn.is_some()
                && state
                    .child_tools
                    .computer
                    .as_ref()
                    .is_some_and(|own| std::ptr::eq(Arc::as_ptr(own), grant)),
            "No active turn for this session"
        );
        if state.relay.computer.is_none() {
            // A reattached session can still display the previous process's
            // options. Only the current session can grant unattended control.
            let review = state
                .session
                .as_ref()
                .and_then(|session| session.current_options())
                .map_or(Review::Standard, |options| {
                    desktop_review(&state.summary.agent_id, &options)
                });
            state.relay.computer = Some(Connection::new(
                self.home.root().to_owned(),
                revoke,
                review,
                arco_proto::harness_of(&state.summary.agent_id).to_owned(),
            ));
        }
        state.relay.computer.as_mut().unwrap().request(id, params)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computer_review_requires_confirmed_full_access() {
        let review = |agent: &str, pairs: &[(&str, &str)]| {
            let options: Vec<_> = pairs
                .iter()
                .map(|(id, value)| {
                    serde_json::from_value(json!({"id":id,"name":id,"category":"mode",
                    "currentValue":value,"choices":[]}))
                    .unwrap()
                })
                .collect();
            desktop_review(agent, &options)
        };
        let full = [
            ("permissions", ":danger-full-access"),
            ("approvalPolicy", "never"),
        ];
        assert_eq!(review("codex-0123456789abcdef", &full), Review::Unattended);
        for pairs in [
            vec![full[0]],
            vec![full[0], ("approvalPolicy", "on-request")],
            vec![("sandbox", "workspace-write"), full[1]],
            vec![("permissions", "custom"), full[1]],
            vec![full[0], full[1], ("mode", "plan")],
        ] {
            assert_eq!(review("codex", &pairs), Review::Standard);
        }
        assert_eq!(
            review("claude", &[("mode", "bypassPermissions")]),
            Review::Unattended
        );
        assert_eq!(
            review("magpie", &[("mode", "full-access")]),
            Review::Standard
        );
        for (name, expected) in [
            ("Workspace Access", Review::Standard),
            ("Full Access", Review::Unattended),
        ] {
            let mode = serde_json::from_value(json!({
                "id":"mode", "name":"Mode", "category":"mode", "currentValue":"full-access",
                "choices":[{"value":"full-access","name":name}]
            }))
            .unwrap();
            assert_eq!(desktop_review("magpie", &[mode]), expected);
        }
        assert_eq!(review("pi", &[]), Review::Standard);
        assert_eq!(review("pi", &[("access", "never")]), Review::Unattended);
        assert_eq!(
            review("other", &[("mode", "full-access")]),
            Review::Standard
        );
    }
}
