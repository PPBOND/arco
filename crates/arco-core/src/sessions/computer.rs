use super::{Core, child_tools::Grant};
use crate::computer::{Connection, TOOLS, error};
use arco_agent_api::children::ToolServer;
use serde_json::{Value, json};
use std::sync::Arc;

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
                let revision = match message["params"]["protocolVersion"].as_str() {
                    Some(v @ ("2024-11-05" | "2025-03-26" | "2025-11-25")) => v,
                    _ => "2025-06-18",
                };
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
            let label = format!("{} · {}", state.summary.agent_id, state.summary.title);
            state.relay.computer =
                Some(Connection::new(self.home.root().to_owned(), label, revoke));
        }
        state.relay.computer.as_mut().unwrap().request(id, params)
    }
}
