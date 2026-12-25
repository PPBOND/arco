use std::{
    collections::BTreeMap,
    env,
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use arco_agent_api::{
    Agent, ChildCall, ChildInput, SessionEvent, StartRequest, children::ToolServer,
    process::SpawnSpec,
};
use arco_agent_codex::CodexAgent;
use arco_proto::{
    AuthState, ContentBlock, ItemKind, RateLimit, RequestBody, RequestResolution, StopReason,
    ThreadSource, ThreadStatus, ToolContent, ToolKind, ToolStatus,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;

fn main() {
    if env::args().nth(1).as_deref() == Some("app-server") {
        app_server();
    } else if !env::args().any(|arg| arg == "--ignored") {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                if env::args().any(|arg| arg == "child-activity") {
                    test_child_activity().await;
                    test_host_child().await;
                } else if env::args().any(|arg| arg == "refresh-live-models") {
                    test_live_model_refresh().await;
                } else if env::args().any(|arg| arg == "side-chat-lifecycle") {
                    side_chat::exercise().await;
                } else {
                    test_adapter().await;
                }
            });
    }
}

fn event(method: &str, params: Value) -> Value {
    json!({"method": method, "params": params})
}

fn fake_model(model: &str, default: bool, effort: &str) -> Value {
    json!({"id": model, "model": model, "isDefault": default, "defaultReasoningEffort": effort,
        "supportedReasoningEfforts": [{"reasoningEffort": effort}]})
}

fn text(text: &str) -> ContentBlock {
    ContentBlock::Text { text: text.into() }
}

fn tool_server() -> ToolServer {
    ToolServer {
        url: "http://127.0.0.1:4777/api/child-tools".into(),
        token: "token-of-one-session".into(),
    }
}

#[path = "fake_app_server/runtime.rs"]
mod runtime;
use runtime::*;
#[path = "fake_app_server/scenarios.rs"]
mod scenarios;
use scenarios::*;

#[path = "fake_app_server/settings.rs"]
mod settings;
#[path = "fake_app_server/side_chat.rs"]
mod side_chat;
