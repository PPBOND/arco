use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, BufRead, Write},
    path::Path,
    time::Duration,
};

use arco_agent_api::{Agent, SessionEvent, StartRequest, children::ToolServer, process::SpawnSpec};
use arco_agent_claude::ClaudeAgent;
use arco_proto::{
    CHILD_SESSIONS_OPTION, ContentBlock, ItemKind, NoticeLevel, RawDirection, RequestResolution,
    StopReason, ThreadSource, ThreadStatus, ToolContent, ToolKind, ToolStatus, rpc::ErrorCode,
};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

const PROMPT: &str = "  Original prompt: \"你好\"\r\n\n  ";
const ID: &str = "00c02626-cafe-4abc-baba-000010000019";
/// What Arco itself says during a turn.
const NEWS: &str = "A child is done";
const ASSISTANT_ID: &str = "811be3aa-d4ae-4457-b2f1-304fb4114dbd";
const TOKEN: &str = "token-of-one-session";
const PREFIX: &[&str] = &[
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--include-partial-messages",
    "--permission-prompts",
    "host",
    "--permission-prompt-tool=stdio",
    "--allow-dangerously-skip-permissions",
    "--include-hook-events",
    "--replay-user-messages",
    "--forward-subagent-text",
];

fn main() {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if args.first().is_some_and(|arg| arg == "-p") {
        fake(&args);
    } else if args.first().is_some_and(|arg| arg == "auth") {
        account::fake(&args[1..]);
    } else if !args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--ignored" | "--list"))
    {
        // SAFETY: this standalone fixture has not started its runtime or any threads.
        unsafe { env::remove_var("CLAUDE_CODE_DISABLE_FILE_CHECKPOINTING") };
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(test());
    }
}

#[path = "fake/account.rs"]
mod account;

const ROLLBACK_ID: &str = "00c02626-cafe-4abc-baba-000010000030";
const FIRST: &str = "00c02626-cafe-4abc-baba-000010000031";
const SECOND: &str = "00c02626-cafe-4abc-baba-000010000032";
const STOPPED: &str = "00c02626-cafe-4abc-baba-000010000033";
const UNSAVED: &str = "00c02626-cafe-4abc-baba-000010000034";

async fn rollback(agent: &ClaudeAgent, cwd: &Path, project: &Path) {
    let log = project.join(format!("{ROLLBACK_ID}.jsonl"));
    let rows = [
        json!({"type":"user","uuid":FIRST,"parentUuid":null,"cwd":cwd,"message":{"content":"First"}}),
        json!({"type":"assistant","uuid":"first-answer","parentUuid":FIRST,"message":{"content":[{"type":"text","text":"Answer"}]}}),
        json!({"type":"user","uuid":SECOND,"parentUuid":"first-answer","message":{"content":"Second"}}),
        json!({"type":"user","uuid":STOPPED,"parentUuid":SECOND,"message":{"content":"[Request interrupted by user]"}}),
        json!({"type":"user","uuid":"tool-result","parentUuid":STOPPED,"message":{"content":[{"type":"tool_result","tool_use_id":"call"}]}}),
    ];
    let content: String = rows.iter().map(|row| format!("{row}\n")).collect();
    fs::write(&log, &content).unwrap();
    for target in ["not-a-uuid", "00c02626-cafe-4abc-baba-00001000003f"] {
        let error = agent
            .rollback_conversation(ROLLBACK_ID, Some(cwd), target, SECOND)
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::BadRequest, "{error}");
    }
    let error = agent
        .rollback_conversation(ROLLBACK_ID, Some(cwd), UNSAVED, SECOND)
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Internal, "{error}");
    assert_eq!(fs::read_to_string(&log).unwrap(), content);
    let error = agent
        .rollback_conversation(ROLLBACK_ID, Some(cwd), FIRST, FIRST)
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::BadRequest, "{error}");
    assert_eq!(fs::read_to_string(&log).unwrap(), content);
    agent
        .rollback_conversation(ROLLBACK_ID, Some(cwd), SECOND, SECOND)
        .await
        .unwrap();
    let transcript = agent.read(ROLLBACK_ID, None).await.unwrap();
    assert_eq!(transcript.items.len(), 3, "{:?}", transcript.items);
    assert_eq!(transcript.items[0].id, FIRST);
}

async fn next(receiver: &mut UnboundedReceiver<SessionEvent>) -> SessionEvent {
    let event = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(!matches!(event, SessionEvent::Closed { .. }), "{event:?}");
    event
}

fn text(text: &str) -> ContentBlock {
    ContentBlock::Text { text: text.into() }
}

fn suggestion() -> Value {
    json!({"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"echo answer"}],"behavior":"allow","destination":"localSettings"})
}

fn permission(id: &str, tool: &str, input: Value, suggestions: Value) {
    emit(json!({"type":"control_request","request_id":id,"request":{
        "subtype":"can_use_tool","tool_name":tool,"tool_use_id":format!("{id}-call"),
        "input":input,"permission_suggestions":suggestions
    }}));
}

fn stream(event: Value) {
    emit(json!({"type":"stream_event","event":event,"parent_tool_use_id":null}));
}

fn assistant(id: &str, parent: Option<&str>, block: Value) {
    let message_id = if parent.is_some() {
        "subagent-message"
    } else {
        "message"
    };
    emit(
        json!({"type":"assistant","uuid":id,"parent_tool_use_id":parent,
        "message":{"id":message_id,"content":[block]}}),
    );
}

fn emit(row: Value) {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{row}").unwrap();
    stdout.flush().unwrap();
}

#[path = "fake/scenario.rs"]
mod scenario;
use scenario::*;
#[path = "fake/runtime.rs"]
mod runtime;
use runtime::*;
