use std::{
    collections::BTreeMap,
    env,
    io::{self, BufRead, Write},
    sync::Arc,
    time::Duration,
};

use arco_agent_acp::{AcpAgent, QuotaCommand, SpawnSpec};
use arco_agent_api::{Agent, SessionEvent, StartRequest, children::ToolServer};
use arco_proto::{
    AuthState, CHILD_SESSIONS_OPTION, ContentBlock, ItemKind, RequestBody, RequestResolution,
    StopReason, ToolStatus, rpc::ErrorCode,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;

const PROMPT: &str = "  Keep this exactly.\r\n\t汉字 👋\n";
const TOOLS: &str = "http://127.0.0.1:4777/api/child-tools";
const TOKEN: &str = "token-of-one-session";
const DEVIN_CHUNKS: [&str; 5] = [
    "发现你已经",
    "切到了新版 `arco-desktop-new.exe`（PID 34260）并关掉了旧",
    "版 `arco-desktop.exe`！这正好省去了全量重编——直接增量编译最新版的",
    " `target\\release\\arco-desktop.exe`（与正在运行的 `arco-desktop-new.exe` 互不冲突",
    "，也可并存启动）。先取消临时目录编译，走主目录快速增量构建。",
];

fn main() {
    match env::args().nth(1).as_deref() {
        Some("--agent") => fake(env::args().nth(2).as_deref().unwrap_or_default()),
        Some("--version") => println!("fake-acp 1.0"),
        Some("usage") if env::args().nth(2).as_deref() == Some("--json") => {
            #[cfg(windows)]
            assert_eq!(
                env::var("AGY_CLI_DISABLE_AUTO_UPDATE").as_deref(),
                Ok("true")
            );
            let remaining = env::var_os("ARCO_FAKE_QUOTA_REMAINING_FILE")
                .map(|path| {
                    std::fs::read_to_string(path)
                        .unwrap()
                        .parse::<f64>()
                        .unwrap()
                })
                .unwrap_or(0.25);
            println!(
                "{}",
                json!({"status": "SUCCESS", "command": {"name": "usage", "data": {"groups": [
                {"name": "Fake Models", "buckets": [
                    {"window": "5h", "remaining_fraction": remaining, "reset_time": "2030-01-01T00:00:00Z"},
                    {"window": "weekly", "remaining_fraction": 0.9, "reset_time": "2030-01-05T00:00:00Z"}
                ]}
                ]}}})
            )
        }
        Some("auth") if env::args().nth(2).as_deref() == Some("status") => {
            if env::var_os("ARCO_FAKE_DEVIN_LOGGED_IN").is_some() {
                println!("Logged in");
            } else {
                println!("Not logged in");
            }
        }
        // Any other word would run the suites again.
        Some("login") if env::args().nth(2).as_deref() == Some("--status") => {
            println!("Signed in as me@example.test.")
        }
        Some("--ignored") => {}
        _ => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(75), suites())
                    .await
                    .unwrap();
            }),
    }
}

fn output(mut message: Value) {
    message["jsonrpc"] = json!("2.0");
    println!("{message}");
    io::stdout().flush().unwrap();
}

fn update(id: &Value, value: Value) {
    output(json!({ "method": "session/update", "params": { "sessionId": id, "update": value } }));
}

fn chunk(id: &Value, kind: &str, text: &str) {
    update(
        id,
        json!({ "sessionUpdate": kind, "content": { "type": "text", "text": text } }),
    );
}

fn interleaved_devin_chunks(session: &Value) {
    let tool = "call_18086028619706889594";
    update(
        session,
        json!({
            "sessionUpdate":"tool_call", "toolCallId":tool, "title":"Execute shell command", "kind":"execute"
        }),
    );
    for (index, (text, updates)) in DEVIN_CHUNKS.into_iter().zip([7, 5, 6, 6, 0]).enumerate() {
        update(
            session,
            json!({
                "sessionUpdate":"agent_message_chunk", "content":{"type":"text","text":text},
                "_meta":{"cognition.ai/timestamp":"2026-11-25T10:21:35.093854300+00:00"}
            }),
        );
        if index == 0 {
            output(json!({
                "method":"_cognition.ai/thinking_complete",
                "params":{"durationMs":5698,"blockIndex":10,"sessionId":session}
            }));
        }
        for _ in 0..updates {
            update(
                session,
                json!({
                    "sessionUpdate":"tool_call_update","toolCallId":tool,
                    "content":[{"type":"content","content":{"type":"text","text":"Compiling"}}]
                }),
            );
        }
    }
    update(
        session,
        json!({"sessionUpdate":"tool_call","toolCallId":"next-tool"}),
    );
    chunk(session, "agent_message_chunk", "Separate message");
}

fn agent(scenario: &str) -> AcpAgent {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), scenario.into()];
    AcpAgent::new("fake", "Fake ACP", spec)
}

fn text(text: &str) -> ContentBlock {
    ContentBlock::Text { text: text.into() }
}

fn request(content: Vec<ContentBlock>) -> StartRequest {
    StartRequest {
        cwd: env::current_dir().unwrap(),
        content,
        options: BTreeMap::new(),
    }
}

async fn until_end(
    events: &mut mpsc::UnboundedReceiver<SessionEvent>,
) -> (StopReason, Vec<SessionEvent>) {
    let mut seen = Vec::new();
    loop {
        let event = events.recv().await.unwrap();
        if let SessionEvent::Item(item) = &event
            && let ItemKind::TurnEnd { stop_reason, .. } = item.kind
        {
            return (stop_reason, seen);
        }
        seen.push(event);
    }
}

#[path = "fake_acp/runtime.rs"]
mod runtime;
use runtime::*;
#[path = "fake_acp/history.rs"]
mod history;
use history::*;
#[path = "fake_acp/turbo.rs"]
mod turbo;
use turbo::*;
#[path = "fake_acp/scenarios.rs"]
mod scenarios;
use scenarios::*;
