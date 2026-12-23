use super::*;

pub(super) async fn call(
    state: &HttpState,
    client: &Client,
    connection: &mut Connection,
    request: RpcRequest,
) -> Result<Output> {
    let core = &state.core;
    let params = request.params;
    let method = request.method.as_str();
    if !connection.hello && method != "app.hello" {
        return Err(bad_request("Call app.hello first"));
    }
    if client.remote() && restricted(core, &params) {
        return Err(crate::not_found("Unknown thread"));
    }
    let rpc = RpcCall {
        state,
        client,
        connection,
        method,
        params,
    };
    match method.split_once('.').map_or("", |(group, _)| group) {
        "app" | "prefs" | "settings" => rpc.application().await,
        "agents" | "projects" => rpc.agents().await,
        "harnesses" => rpc.harnesses().await,
        "threads" => rpc.threads().await,
        "conversations" => rpc.conversations().await,
        "remote" | "voice" | "search" => rpc.services().await,
        "workspace" | "fs" => rpc.workspace().await,
        "workflows" => rpc.workflows().await,
        _ => unknown(method),
    }
}

/// Request-local data after the handshake and remote visibility checks.
struct RpcCall<'a> {
    state: &'a HttpState,
    client: &'a Client,
    connection: &'a mut Connection,
    method: &'a str,
    params: Value,
}
fn unknown(method: &str) -> Result<Output> {
    Err(AgentError::new(
        ErrorCode::NotFound,
        format!("Unknown RPC method: {method}"),
    ))
}
#[path = "dispatch/agents.rs"]
mod agents;
#[path = "dispatch/application.rs"]
mod application;
#[path = "dispatch/conversations.rs"]
mod conversations;
#[path = "dispatch/harnesses.rs"]
mod harnesses;
#[path = "dispatch/services.rs"]
mod services;
#[path = "dispatch/threads.rs"]
mod threads;
#[path = "dispatch/workflows.rs"]
mod workflows;
#[path = "dispatch/workspace.rs"]
mod workspace;
