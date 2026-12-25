use super::*;
use arco_proto::{ItemKind, NoticeLevel, StopReason, ToolCall, ToolContent, ToolStatus};
use serde_json::json;

fn read_fixture(rows: &str) -> Transcript {
    let root = tempfile::tempdir().unwrap();
    let id = "01a07c95-7d45-7983-a759-ad414c92947e";
    let project = root.path().join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join(format!("{id}.jsonl")), rows).unwrap();
    read_checked(root.path(), id)
}

/// Reads without the cache, then twice through it, and checks that every read agrees.
fn read_checked(root: &Path, id: &str) -> Transcript {
    let full = read(root, id, &Cache::with_limits(0, 0, 1)).unwrap();
    let cache = Cache::with_limits(1, u64::MAX, 0);
    for _ in 0..2 {
        same(&read(root, id, &cache).unwrap(), &full);
    }
    full
}

pub(super) fn same(left: &Transcript, right: &Transcript) {
    assert_eq!(left.items, right.items);
    assert_eq!(left.usage, right.usage);
}

#[test]
fn cancelling_a_jsonl_scan_returns_error_without_delivering_the_remaining_rows() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("history.jsonl");
    fs::write(&path, b"first\nsecond\nthird\n").unwrap();
    let token = arco_agent_api::blocking::Cancellation::default();
    let mut rows = 0;
    let result = token.scope(|| {
        scan(File::open(&path).unwrap(), |_| {
            rows += 1;
            token.cancel();
        })
    });
    assert_eq!(rows, 1);
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Other);
    let mut rows = 0;
    scan(File::open(path).unwrap(), |_| rows += 1).unwrap();
    assert_eq!(rows, 3);
}

#[test]
fn a_long_sidechain_keeps_every_hook_after_the_main_file_has_finished() {
    let root = tempfile::tempdir().unwrap();
    let id = "01a07c95-7d45-7983-a759-ad414c92947e";
    let project = root.path().join("project");
    fs::create_dir(&project).unwrap();
    let main = project.join(format!("{id}.jsonl"));
    let rows = [
        json!({"type":"user","uuid":"user","message":{"content":"Start"}}),
        json!({"type":"assistant","uuid":"opened","message":{"id":"api-open","content":[{"type":"tool_use","id":"outer","name":"Agent","input":{"description":"Child task"}}]}}),
        json!({"type":"user","uuid":"result","toolUseResult":{"agentId":"child","status":"completed"},"message":{"content":[{"type":"tool_result","tool_use_id":"outer","content":"Complete result"}]}}),
        json!({"type":"assistant","uuid":"answer","message":{"id":"api-answer","content":[{"type":"text","text":"Done"}]}}),
    ];
    fs::write(
        &main,
        rows.iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    let sidechains = main.with_extension("").join("subagents");
    fs::create_dir_all(&sidechains).unwrap();
    let output = "Preserved 中文 hook output. ".repeat(32);
    let child_rows: Vec<_> = (0..2048).map(|i| json!({"type":"system","subtype":"hook_progress","uuid":format!("chunk-{i}"),"hook_name":"Fixture","output":format!("{i}: {output}")})).collect();
    fs::write(
        sidechains.join("agent-child.jsonl"),
        child_rows
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    let transcript = read_checked(root.path(), id);
    assert_eq!(
        transcript
            .items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        ["user", "outer", "api-answer:0", "turn:answer"]
    );
    let outer = call(&transcript, "outer");
    assert_eq!(outer.status, ToolStatus::Completed);
    let output_value = outer.output.as_ref().unwrap();
    assert_eq!(
        output_value["result"],
        json!({"agentId":"child","status":"completed"})
    );
    let children = output_value["subagentItems"].as_array().unwrap();
    assert_eq!(children.len(), 2048);
    for (i, child) in children.iter().enumerate() {
        assert_eq!(child["id"], format!("chunk-{i}"));
        assert_eq!(child["turnId"], "user");
        assert_eq!(
            child["kind"]["text"],
            format!("Fixture: {i}: {output}").trim_end()
        );
    }
}

#[test]
fn injected_records_keep_their_turn_and_history_ends_at_main_assistant_rows() {
    let transcript = read_fixture(
        r#"{"type":"user","uuid":"first","message":{"content":"Start the task"}}
{"type":"assistant","uuid":"opened","message":{"content":[{"type":"tool_use","id":"call","name":"Agent"}]}}
{"type":"user","uuid":"tool-result","toolUseResult":{"status":"async_launched"},"message":{"content":[{"type":"tool_result","tool_use_id":"call","content":"Started"}]}}
{"type":"assistant","uuid":"811be3aa-d4ae-4457-b2f1-304fb4114dbd","timestamp":"2026-11-23T00:00:00.100Z","message":{"content":[{"type":"thinking","thinking":"","signature":"signed"},{"type":"text","text":"Started."}]}}
{"type":"assistant","uuid":"child","parent_tool_use_id":"call","message":{"content":[{"type":"thinking","thinking":"  ","signature":"signed"}]}}
{"type":"user","message":{"content":" \n<task-notification><task-id>task</task-id><tool-use-id>call</tool-use-id><status>killed</status><summary>Stopped</summary><output-file> </output-file></task-notification> "}}
{"type":"user","uuid":"stdout","message":{"content":[{"type":"text","text":"<local-command-stdout>Command output</local-command-stdout>"}]}}
{"type":"user","uuid":"silent","message":{"content":"<system-reminder>Remember</system-reminder>"}}
{"type":"user","uuid":"command","message":{"content":"<local-command-caveat>Caveat</local-command-caveat>\n<command-name>/help</command-name><command-message>help</command-message><command-args></command-args>"}}
{"type":"user","uuid":"second","message":{"content":"Keep <system-reminder>this</system-reminder> in my message."}}
{"type":"assistant","uuid":"eabab8d4-205a-4a12-aca1-3dc3bd982055","timestamp":"2026-11-23T00:00:00.200Z","message":{"content":[{"type":"thinking","thinking":"Some thoughts"}]}}
"#,
    );
    let items = transcript.items;
    let ids: Vec<_> = items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "first",
            "call",
            "811be3aa-d4ae-4457-b2f1-304fb4114dbd:1",
            "task:task:killed",
            "stdout",
            "turn:811be3aa-d4ae-4457-b2f1-304fb4114dbd",
            "second",
            "eabab8d4-205a-4a12-aca1-3dc3bd982055:0",
            "turn:eabab8d4-205a-4a12-aca1-3dc3bd982055",
        ]
    );
    assert_injected_timeline(items)
}

fn assert_injected_timeline(items: Vec<arco_agent_api::ItemDraft>) {
    assert!(matches!(&items[1].kind, ItemKind::ToolCall(call)
            if call.status == ToolStatus::Cancelled
                && call.output == Some(json!({"status":"async_launched"}))));
    assert_eq!(items[3].turn_id.as_deref(), Some("first"));
    assert_eq!(
        items[3].kind,
        ItemKind::Notice {
            level: NoticeLevel::Info,
            text: "Background task stopped: Stopped".into(),
            detail: Some(json!({
                "task-id":"task", "tool-use-id":"call", "status":"killed", "summary":"Stopped"
            })),
        }
    );
    assert_eq!(items[4].turn_id.as_deref(), Some("first"));
    assert_eq!(
        items[4].kind,
        ItemKind::Notice {
            level: NoticeLevel::Info,
            text: "Command output".into(),
            detail: None,
        }
    );
    assert_eq!(
        items[6].kind,
        ItemKind::user(vec![ContentBlock::Text {
            text: "Keep <system-reminder>this</system-reminder> in my message.".into(),
        }])
    );
    assert!(
        matches!(&items[7].kind, ItemKind::Reasoning { text, streaming: false }
            if text == "Some thoughts")
    );
    for (index, id, ts) in [
        (5, "811be3aa-d4ae-4457-b2f1-304fb4114dbd", 1_795_392_000_100),
        (8, "eabab8d4-205a-4a12-aca1-3dc3bd982055", 1_795_392_000_200),
    ] {
        assert_eq!(items[index].turn_id.as_deref(), Some(id));
        assert_eq!(items[index].ts, Some(ts));
        assert_eq!(
            items[index].kind,
            ItemKind::TurnEnd {
                stop_reason: StopReason::EndTurn,
                usage: None,
                duration_ms: None,
            }
        );
    }
}

pub(super) fn user(id: &str, parent: Option<&str>, text: &str) -> Value {
    json!({"type":"user","uuid":id,"parentUuid":parent,"message":{"content":text}})
}

pub(super) fn answer(id: &str, parent: &str, text: &str) -> Value {
    json!({"type":"assistant","uuid":id,"parentUuid":parent,
            "message":{"id":format!("api-{id}"),"model":"claude-opus-5-5",
                "content":[{"type":"text","text":text}],
                "usage":{"input_tokens":10,"output_tokens":1}}})
}

pub(super) fn cut(id: &str) -> Value {
    json!({"type":"last-prompt","leafUuid":null,"explicit":true,"rewound":true,"cutUuid":id})
}

fn read_rows(rows: &[Value]) -> Transcript {
    let rows: Vec<_> = rows.iter().map(Value::to_string).collect();
    read_fixture(&rows.join("\n"))
}

pub(super) fn texts(transcript: &Transcript) -> Vec<&str> {
    transcript
        .items
        .iter()
        .filter_map(|item| match &item.kind {
            ItemKind::UserMessage { content, .. } => match &content[0] {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            },
            ItemKind::AgentMessage { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn sub_agents_of_rewound_calls_stay_out() {
    let root = tempfile::tempdir().unwrap();
    let id = "01a07c95-7d45-7983-a759-ad414c92947e";
    let project = root.path().join("project");
    let side = project.join(id).join("subagents");
    fs::create_dir_all(&side).unwrap();
    let rows = [
        user("one", None, "First"),
        answer("one-a", "one", "First answer"),
        user("two", Some("one-a"), "Second"),
        json!({"type":"assistant","uuid":"two-a","parentUuid":"two","message":{"content":[{"type":"tool_use","id":"call","name":"Agent","input":{}}]}}),
        json!({"type":"user","uuid":"two-r","parentUuid":"two-a","toolUseResult":{"agentId":"child"},"message":{"content":[{"type":"tool_result","tool_use_id":"call","content":"done"}]}}),
        json!({"type":"assistant","uuid":"inline","isSidechain":true,"agentId":"child","message":{"content":[{"type":"text","text":"Inline child"}]}}),
        cut("two"),
    ];
    let rows: Vec<_> = rows.iter().map(Value::to_string).collect();
    fs::write(project.join(format!("{id}.jsonl")), rows.join("\n")).unwrap();
    fs::write(
            side.join("agent-child.jsonl"),
            json!({"type":"assistant","uuid":"side","isSidechain":true,"message":{"content":[{"type":"text","text":"Side child"}]}}).to_string(),
        )
        .unwrap();
    let transcript = read_checked(root.path(), id);
    assert_eq!(texts(&transcript), ["First", "First answer"]);
    assert!(
        !transcript
            .items
            .iter()
            .any(|item| matches!(item.kind, ItemKind::ToolCall(_)))
    );
    assert!(was_rewound(root.path(), id, "two").unwrap());
    assert!(!was_rewound(root.path(), id, "one").unwrap());
    assert_eq!(latest_user_rows(root.path(), id).unwrap(), ["one"]);
}

#[test]
fn latest_user_rows_prefer_messages_over_tool_results() {
    let root = tempfile::tempdir().unwrap();
    let id = "01a07c95-7d45-7983-a759-ad414c92947e";
    let project = root.path().join("project");
    fs::create_dir(&project).unwrap();
    let rows = [
        user("one", None, "First"),
        user("stopped", Some("one"), "[Request interrupted by user]"),
        json!({"type":"user","uuid":"meta","isMeta":true,"message":{"content":"Injected"}}),
        json!({"type":"user","uuid":"result","message":{"content":[{"type":"tool_result","tool_use_id":"call"}]}}),
        json!({"type":"user","uuid":"side","isSidechain":true,"message":{"content":"Child prompt"}}),
    ];
    let rows: Vec<_> = rows.iter().map(Value::to_string).collect();
    fs::write(project.join(format!("{id}.jsonl")), rows.join("\n")).unwrap();
    assert_eq!(
        latest_user_rows(root.path(), id).unwrap(),
        ["one", "result"]
    );
}

#[test]
fn what_claude_took_up_during_a_turn_is_a_message_of_that_turn() {
    // As Claude Code 2.1.354 stores it.
    let queued = |uuid: &str, source: &str, more: Value| {
        let mut row = json!({"type":"attachment","uuid":uuid,"attachment":{
            "type":"queued_command","prompt":[{"type":"text","text":source}],
            "source_uuid":source,"commandMode":"prompt","rowSource":"local"}});
        for (key, value) in more.as_object().unwrap() {
            row["attachment"][key] = value.clone();
        }
        row
    };
    let transcript = read_rows(&[
        user("one", None, "Build it"),
        json!({"type":"assistant","uuid":"call","message":{"content":[
            {"type":"tool_use","id":"t","name":"Bash","input":{"command":"make"}}]}}),
        json!({"type":"user","uuid":"output","message":{"content":[
            {"type":"tool_result","tool_use_id":"t","content":"done"}]}}),
        queued("a", "news", json!({})),
        // Claude queues things for itself as well.
        queued("b", "tick", json!({"isMeta":true})),
        queued("c", "peer", json!({"origin":{"kind":"peer"}})),
        queued("d", "shell", json!({"commandMode":"bash"})),
        answer("two", "a", "Both are done"),
    ]);
    let items: Vec<_> = transcript
        .items
        .iter()
        .map(|item| (item.id.as_str(), item.turn_id.as_deref()))
        .collect();
    assert_eq!(texts(&transcript), ["Build it", "news", "Both are done"]);
    assert_eq!(items[2], ("news", Some("one")));
    let ends = |item: &&ItemDraft| matches!(item.kind, ItemKind::TurnEnd { .. });
    assert_eq!(transcript.items.iter().filter(ends).count(), 1);
}

#[test]
fn interruptions_end_the_turn_and_are_not_messages() {
    let transcript = read_rows(&[
        user("one", None, "First"),
        answer("one-a", "one", "Partial"),
        user("one-stop", Some("one-a"), "[Request interrupted by user]"),
        user("two", Some("one-stop"), "Second"),
        user(
            "two-stop",
            Some("two"),
            "[Request interrupted by user for tool use]",
        ),
        user("three", Some("two-stop"), "Third"),
        answer("three-a", "three", "Done"),
    ]);
    assert_eq!(
        texts(&transcript),
        ["First", "Partial", "Second", "Third", "Done"]
    );
    let ends: Vec<_> = transcript
        .items
        .iter()
        .filter_map(|item| match item.kind {
            ItemKind::TurnEnd { stop_reason, .. } => Some((item.id.as_str(), stop_reason)),
            _ => None,
        })
        .collect();
    assert_eq!(
        ends,
        [
            ("turn:one-a", StopReason::Cancelled),
            ("turn:two", StopReason::Cancelled),
            ("turn:three-a", StopReason::EndTurn),
        ]
    );
    for text in [
        "[Request interrupted by user] is what I saw",
        "[Request interrupted by user? Explain this]",
    ] {
        assert_eq!(texts(&read_rows(&[user("one", None, text)])), [text]);
    }
    assert_eq!(first_prompt(&json!("[Request interrupted by user]")), None);
}

pub(super) fn call<'a>(transcript: &'a Transcript, id: &str) -> &'a ToolCall {
    transcript
        .items
        .iter()
        .find_map(|item| match &item.kind {
            ItemKind::ToolCall(call) if call.call_id == id => Some(call),
            _ => None,
        })
        .unwrap()
}

fn exit_code(call: &ToolCall) -> Option<i32> {
    match &call.content[0] {
        ToolContent::Terminal { exit_code, .. } => *exit_code,
        content => panic!("expected terminal output, got {content:?}"),
    }
}

#[test]
fn reads_latest_assistant_context_and_totals_unique_messages() {
    let transcript = read_fixture(
        r#"{"type":"assistant","uuid":"first","message":{"id":"msg_1","model":"claude-opus-4-6","usage":{"input_tokens":10,"cache_creation_input_tokens":5,"cache_read_input_tokens":20,"output_tokens":2}}}
{"type":"assistant","uuid":"continued","message":{"id":"msg_1","model":"claude-opus-4-6","usage":{"input_tokens":10,"cache_creation_input_tokens":5,"cache_read_input_tokens":20,"output_tokens":4}}}
{"type":"assistant","uuid":"latest","message":{"id":"msg_2","model":"claude-opus-4-6","usage":{"input_tokens":2,"cache_creation_input_tokens":2973,"cache_read_input_tokens":312416,"output_tokens":604}}}
{"type":"assistant","uuid":"child","isSidechain":true,"message":{"id":"msg_3","model":"claude-haiku-4-5-20251001","usage":{"input_tokens":3,"output_tokens":1}}}
{"type":"assistant","uuid":"synthetic","message":{"model":"<synthetic>","usage":{"input_tokens":0,"output_tokens":0}}}
{"type":"assistant","uuid":"truncated"
"#,
    );
    assert_eq!(
        transcript.usage.last_turn.unwrap(),
        TokenUsage {
            input: Some(315_391),
            cached_input: Some(312_416),
            output: Some(604),
            context_used: Some(315_995),
            context_window: Some(1_000_000),
            ..TokenUsage::default()
        }
    );
    assert_eq!(
        transcript.usage.total.unwrap(),
        TokenUsage {
            input: Some(315_429),
            cached_input: Some(312_436),
            output: Some(609),
            context_window: Some(1_000_000),
            ..TokenUsage::default()
        }
    );
}

#[test]
fn activity_time_ignores_untimestamped_metadata_appended_later() {
    let root = tempfile::tempdir().unwrap();
    let id = "10000000-0000-4000-8000-000000000001";
    let project = root.path().join("fixture");
    fs::create_dir(&project).unwrap();
    let path = project.join(format!("{id}.jsonl"));
    fs::write(
        &path,
        include_str!("../../tests/fixtures/desktop_history.jsonl"),
    )
    .unwrap();
    let (record, _) = session_record(File::open(&path).unwrap(), id, &HashSet::new()).unwrap();
    let start = 1_776_070_800_000;
    assert_eq!(record.updated_at, start + 2_500);
    assert_eq!(record.created_at, Some(start));
    assert_eq!(record.source, ThreadSource::Desktop);
    let transcript = read_checked(root.path(), id);
    assert!(
        !transcript
            .items
            .iter()
            .any(|item| matches!(&item.kind, ItemKind::Reasoning { .. }))
    );
    assert!(
        transcript.items.iter().any(
            |item| matches!(&item.kind, ItemKind::AgentMessage { text, .. } if text == "Pear.")
        )
    );
}

#[test]
fn uses_recorded_window_and_leaves_unknown_model_capacity_empty() {
    let rows = r#"{"type":"assistant","message":{"model":"provider/custom","usage":{"input_tokens":10,"output_tokens":2}}}
"#;
    let unknown = read_fixture(rows);
    assert_eq!(unknown.usage.last_turn.unwrap().context_window, None);
    assert_eq!(unknown.usage.total.unwrap().context_window, None);

    let recorded = read_fixture(&format!(
        "{rows}{}\n",
        r#"{"type":"result","modelUsage":{"provider/custom":{"contextWindow":123456}}}"#
    ));
    assert_eq!(
        recorded.usage.last_turn.unwrap().context_window,
        Some(123_456)
    );
    assert_eq!(recorded.usage.total.unwrap().context_window, Some(123_456));
}

#[path = "tests/rewind.rs"]
mod rewind;
#[path = "tests/shell.rs"]
mod shell;
