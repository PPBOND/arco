use super::*;

#[test]
fn the_quick_look_at_tool_output_hides_no_id() {
    let id = "01a07c95-7d45-7983-a759-ad414c92947e";
    let found = |line: &str| {
        let mut ids = Vec::new();
        text_ids(&line.replace('@', id), false, &mut ids);
        ids
    };
    for line in [
        "session id: @",
        "  Session Id:@ (resume)",
        "session_id=@",
        "THREAD_ID = '@'",
        "\"conversation_id\" : \"@\"",
        "agentId: @",
        "Agent id: @",
        "agent_id:@",
        "ok = 1; path: /tmp; session_id: @",
        r#"{"sessionId":"@"}"#,
        r#"{"agent_thread_id" : "@","status":"running"}"#,
        r#"{"receiverThreadIds":["@"]}"#,
        r#"{"result":{"spawned_agent":"@"}}"#,
        r#"{"text":"{\"session_id\": \"@\"}"}"#,
        r#"{"text":"done\nSession id: @"}"#,
    ] {
        assert_eq!(found(line), [id], "{line}");
        assert_eq!(found(&format!("a: b\n{line}\nc = d")), [id], "{line}");
    }
    for line in [
        "build: ok",
        "identity: @",
        "let id = 5;",
        "@",
        "sid=@",
        "agents: @",
    ] {
        assert!(found(line).is_empty(), "{line}");
    }
}

#[test]
fn prompt_uses_earliest_nonempty_user_text_without_reordering_messages() {
    let inputs = ["  ", "first", "second", "", "last"]
        .map(|s| ItemKind::user(vec![arco_proto::ContentBlock::Text { text: s.into() }]));
    let result = Projection::from_items(
        &child("codex"),
        inputs.iter().map(|kind| ("a", kind, None, None)),
        None,
    );
    assert_eq!(result.prompt.as_deref(), Some("first"));
    assert_eq!(
        result
            .messages
            .iter()
            .map(|m| m.text.as_str())
            .collect::<Vec<_>>(),
        ["last", "second", "first"]
    );
}

#[test]
#[ignore = "local projection timings"]
fn history_projection_cost() {
    use std::{hint::black_box, time::Instant};
    let summary = child("codex");
    for (count, repeats) in [(64, 800), (4096, 12)] {
        let items: Vec<_> = (0..count)
            .map(|i| ItemDraft {
                id: i.to_string(),
                ts: Some(i),
                turn_id: None,
                kind: ItemKind::user(vec![arco_proto::ContentBlock::Text {
                    text: format!("{i} {}", "Review 界面 ".repeat(96)),
                }]),
            })
            .collect();
        let run = || Projection::from_history(&summary, black_box(&items));
        let check = run();
        assert_eq!(check.messages.len(), count as usize);
        assert_eq!(
            check.prompt.as_deref(),
            Some(check.messages.last().unwrap().text.as_str())
        );
        drop(check);
        for _ in 0..7 {
            let start = Instant::now();
            for _ in 0..repeats {
                black_box(run());
            }
            println!("count={count} ns={}", start.elapsed().as_nanos() / repeats);
        }
    }
}

#[test]
fn large_projection_keeps_first_call_order_and_latest_duplicate_without_partial_cancelled_results()
{
    let mut parent = child("claude");
    parent.source = ThreadSource::Cli;
    let call = |id: String, title: &str| ItemDraft {
        id: id.clone(),
        ts: Some(10),
        turn_id: None,
        kind: ItemKind::ToolCall(ToolCall {
            call_id: id,
            kind: ToolKind::Agent,
            name: Some("Agent".into()),
            title: title.into(),
            status: ToolStatus::Completed,
            input: None,
            output: None,
            content: Vec::new(),
            locations: Vec::new(),
            child_thread_ids: Vec::new(),
        }),
    };
    check_call_order(call, parent)
}

fn check_call_order(call: impl Fn(String, &str) -> ItemDraft, parent: ThreadSummary) {
    let mut items: Vec<_> = (0..4096)
        .map(|index| call(format!("call-{index}"), "original"))
        .collect();
    items.push(call("call-0".into(), "latest"));
    let projection = Projection::try_from_history(&parent, &items).unwrap();
    assert_eq!(projection.calls.len(), 4096);
    for (index, call) in projection.calls.iter().enumerate() {
        assert_eq!(call.id, format!("call-{index}"));
        assert_eq!(call.command, if index == 0 { "latest" } else { "original" });
    }
    let token = arco_agent_api::blocking::Cancellation::default();
    let cancelled = token.clone();
    let mut visited = 0;
    token.scope(|| {
        let projection = Projection::from_items(
            &parent,
            items
                .iter()
                .map(|item| {
                    (
                        item.id.as_str(),
                        &item.kind,
                        item.ts,
                        item.turn_id.as_deref(),
                    )
                })
                .inspect(|_| {
                    visited += 1;
                    if visited == 64 {
                        cancelled.cancel();
                    }
                }),
            None,
        );
        assert_eq!(visited, 64);
        assert!(projection.messages.is_empty() && projection.calls.is_empty());
        assert!(Projection::try_from_history(&parent, &items).is_err());
    });
    assert_eq!(
        Projection::try_from_history(&parent, &items)
            .unwrap()
            .calls
            .len(),
        4096
    );
}

fn child(agent: &str) -> ThreadSummary {
    ThreadSummary {
        id: format!("{agent}:child-id"),
        agent_id: agent.into(),
        native_id: "child-id".into(),
        title: "Child".into(),
        preview: None,
        cwd: Some("/project".into()),
        created_at: Some(25),
        updated_at: 30,
        source: ThreadSource::Exec,
        origin: None,
        status: arco_proto::ThreadStatus::Idle,
        unseen_failure_id: None,
        can_accept_direct_input: None,
        parent_led: false,
        after_answer: None,
        last_turn: None,
        live: false,
        resumable: true,
        parent: None,
        child_count: 0,
        model: None,
        archived: false,
        pinned: false,
        internal: true,
    }
}

#[test]
fn recognizes_noninteractive_kiro_chat_commands() {
    for command in [
        "kiro-cli chat --no-interactive",
        r#""C:\Tools\kiro-cli.exe" chat --output-format=stream-json"#,
        r#"kiro-cli chat --output-format="stream-json""#,
        "kiro-cli chat --output-format 'stream-json'",
    ] {
        assert_eq!(invocations(command), ["kiro"], "{command}");
    }
    for command in [
        "kiro-cli chat",
        "kiro-cli --no-interactive",
        "kiro-cli chat -- '--no-interactive'",
        "kiro-cli login --profile chat --no-interactive",
        "kiro-cli chat --output-format json",
        "echo kiro-cli chat --no-interactive",
    ] {
        assert!(invocations(command).is_empty(), "{command}");
    }
}

#[test]
fn strongest_unique_match_wins() {
    let child = child("codex");
    let call = Call {
        retained_only: false,
        processes: vec![],
        id: "first".into(),
        targets: vec!["codex".into()],
        ids: Vec::new(),
        command: "codex exec -".into(),
        cwd: child.cwd.clone(),
        start: Some(20),
        end: Some(30),
        activity: false,
        launch: false,
    };
    let exact = Call {
        id: "exact".into(),
        ids: vec![child.native_id.clone()],
        ..call.clone()
    };
    let mut matcher = Matcher::new(&child, None, None);
    matcher.consider("claude:first".into(), &call);
    matcher.consider("claude:second".into(), &call);
    assert!(matcher.finish().is_none());
    let mut matcher = Matcher::new(&child, None, None);
    matcher.consider("claude:first".into(), &call);
    matcher.consider("claude:second".into(), &call);
    matcher.consider("claude:exact".into(), &exact);
    assert_eq!(matcher.finish().unwrap().confidence, LinkConfidence::Exact);
}

#[test]
fn a_report_of_a_child_comes_after_its_creation() {
    let mut child = child("codex");
    child.source = ThreadSource::Arco;
    child.created_at = Some(20);
    let report = Call {
        retained_only: false,
        processes: vec![],
        id: "started".into(),
        targets: vec!["codex".into()],
        ids: vec![child.id.clone()],
        command: "started".into(),
        cwd: child.cwd.clone(),
        start: Some(24),
        end: Some(24),
        activity: true,
        launch: false,
    };
    let linked = |call: &Call| {
        let mut matcher = Matcher::new(&child, Some("codex:parent"), None);
        matcher.consider("codex:parent".into(), call);
        matcher.finish().unwrap().call_id
    };
    assert_eq!(linked(&report).as_deref(), Some("started"));
    let other = Call {
        ids: vec!["another-child".into()],
        ..report.clone()
    };
    assert_eq!(linked(&other), None, "it names somebody else");
    let command = Call {
        activity: false,
        ..report
    };
    assert_eq!(
        linked(&command),
        None,
        "a command starts what comes after it"
    );
}

#[test]
fn ignores_desktop_and_older_sessions_printed_in_tool_output() {
    let mut parent = child("devin");
    parent.id = "devin:cool-syrup".into();
    parent.native_id = "cool-syrup".into();
    parent.created_at = Some(200);
    parent.updated_at = 250;

    let mut desktop = child("claude");
    desktop.id = "claude:323efdf0-b5a9-4d11-ad39-7505985a78ac".into();
    desktop.native_id = "323efdf0-b5a9-4d11-ad39-7505985a78ac".into();
    desktop.source = ThreadSource::Desktop;
    desktop.created_at = Some(240);

    exclude_older_sessions(desktop, parent)
}

fn exclude_older_sessions(
    mut desktop: arco_proto::ThreadSummary,
    parent: arco_proto::ThreadSummary,
) {
    let mut older_exec = child("claude");
    older_exec.id = "claude:11111111-2222-3333-4444-555555555555".into();
    older_exec.native_id = "11111111-2222-3333-4444-555555555555".into();
    older_exec.source = ThreadSource::Exec;
    older_exec.created_at = Some(210);

    let items = [ItemKind::ToolCall(arco_proto::ToolCall {
        call_id: "inspect".into(),
        kind: ToolKind::Execute,
        name: None,
        title: "python inspect.py".into(),
        status: ToolStatus::Completed,
        input: None,
        output: None,
        content: vec![ToolContent::Text {
            text: format!(
                "session_id={}\nsession_id={}",
                desktop.native_id, older_exec.native_id
            ),
        }],
        locations: Vec::new(),
        child_thread_ids: Vec::new(),
    })];
    let index = crate::storage::Index::temporary();
    index
        .index(&older_exec, None, &Projection::default(), &older_exec.title)
        .unwrap();
    for source in [
        ThreadSource::Desktop,
        ThreadSource::Ide,
        ThreadSource::Cloud,
    ] {
        desktop.source = source;
        index
            .index(&desktop, None, &Projection::default(), &desktop.title)
            .unwrap();
        for time in [None, Some(225)] {
            let projection = Projection::from_items(
                &parent,
                items.iter().map(|kind| ("", kind, time, None)),
                None,
            );
            assert_eq!(projection.calls[0].start, time);
            index
                .index(&parent, None, &projection, &parent.title)
                .unwrap();
            assert!(index.get(&desktop.id).unwrap().unwrap().parent.is_none());
            assert!(index.get(&older_exec.id).unwrap().unwrap().parent.is_none());
        }
    }
}

#[test]
fn string_receipts_are_parsed_once_before_deduplication() {
    let (target, items) = background_launch();
    let ItemKind::ToolCall(poll) = &items[2].0 else {
        unreachable!()
    };
    let mut ids = Vec::new();
    output_ids(poll, false, &mut ids);
    assert_eq!(ids, [target.native_id]);
}

#[test]
fn background_receipts_link_the_launch_exactly() {
    let mut parent = child("devin");
    parent.created_at = Some(1);
    let (mut target, items) = background_launch();
    let projection = Projection::from_items(
        &parent,
        items
            .iter()
            .map(|(item, time)| ("", item, Some(*time), None)),
        None,
    );
    assert_eq!(projection.calls.len(), 1);
    let launch = &projection.calls[0];
    assert_eq!(launch.id, "launch");
    assert!(launch.targets.is_empty());
    assert!(launch.launch);
    assert_eq!(launch.end, None);
    assert_eq!(launch.ids, [target.native_id.to_ascii_lowercase()]);
    for first_parent in [false, true] {
        let index = crate::storage::Index::temporary();
        if first_parent {
            index
                .index(&parent, None, &projection, &parent.title)
                .unwrap();
        }
        index
            .index(&target, None, &Projection::default(), &target.title)
            .unwrap();
        if !first_parent {
            index
                .index(&parent, None, &projection, &parent.title)
                .unwrap();
        }
        let linked = index.get(&target.id).unwrap().unwrap().parent.unwrap();
        assert_eq!(linked.call_id.as_deref(), Some("launch"));
        assert_eq!(linked.confidence, LinkConfidence::Exact);
    }
    for created in [None, Some(99)] {
        target.created_at = created;
        let mut matcher = Matcher::new(&target, None, None);
        matcher.consider(parent.id.clone(), launch);
        assert!(matcher.finish().is_none(), "{created:?}");
    }
}

fn background_launch() -> (arco_proto::ThreadSummary, [(arco_proto::ItemKind, i64); 3]) {
    let command = |id: &str, kind, input, output: &str| {
        ItemKind::ToolCall(ToolCall {
            call_id: id.into(),
            kind,
            name: None,
            title: id.into(),
            status: ToolStatus::Completed,
            input: Some(input),
            output: Some(Value::String(output.into())),
            content: Vec::new(),
            locations: Vec::new(),
            child_thread_ids: Vec::new(),
        })
    };
    let mut target = child("kiro");
    target.source = ThreadSource::Unknown;
    target.created_at = Some(110);
    let receipt = format!(
        "status=ok
session_id={}",
        target.native_id
    );
    let items = [
        (
            command(
                "launch",
                ToolKind::Execute,
                serde_json::json!({"command":"any-wrapper.ps1 task.md","timeout":0}),
                "Command running in background with ID: job-1",
            ),
            100,
        ),
        (
            command(
                "unrelated",
                ToolKind::Read,
                serde_json::json!({"shellId":"other-job"}),
                "session_id=not-the-child",
            ),
            101,
        ),
        (
            command(
                "poll",
                ToolKind::Other,
                serde_json::json!({"shell_id":"job-1"}),
                &receipt,
            ),
            200,
        ),
    ];
    (target, items)
}

#[test]
fn launch_without_receipt_links_a_unique_recent_session_in_the_same_workspace() {
    let mut candidate = child("codex");
    candidate.created_at = Some(3_000);
    let call = Call {
        retained_only: false,
        processes: vec![],
        id: "launch".into(),
        targets: Vec::new(),
        ids: Vec::new(),
        command: "any-wrapper task.md".into(),
        cwd: candidate.cwd.clone(),
        start: Some(2_000),
        end: None,
        activity: false,
        launch: true,
    };
    verify_unique_match(candidate, call)
}

fn verify_unique_match(candidate: arco_proto::ThreadSummary, call: crate::links::Call) {
    let mut matcher = Matcher::new(&candidate, None, None);
    matcher.consider("acp:parent".into(), &call);
    assert_eq!(
        matcher.finish().unwrap().confidence,
        LinkConfidence::Heuristic
    );
    let mut matcher = Matcher::new(&candidate, None, None);
    matcher.consider("acp:parent".into(), &call);
    matcher.consider("claude:parent".into(), &call);
    assert!(matcher.finish().is_none());
    let short = Call {
        launch: false,
        ..call.clone()
    };
    let finished_early = Call {
        end: Some(2_500),
        ..call.clone()
    };
    for (candidate, call) in [
        (
            ThreadSummary {
                cwd: Some("unrelated".into()),
                ..candidate.clone()
            },
            &call,
        ),
        (
            ThreadSummary {
                created_at: Some(2_000 + LAUNCH_WINDOW + 1),
                ..candidate.clone()
            },
            &call,
        ),
        (
            ThreadSummary {
                source: ThreadSource::Desktop,
                ..candidate.clone()
            },
            &call,
        ),
        (candidate.clone(), &short),
        (candidate.clone(), &finished_early),
    ] {
        let mut matcher = Matcher::new(&candidate, None, None);
        matcher.consider("acp:parent".into(), call);
        assert!(matcher.finish().is_none(), "{call:?} {candidate:?}");
    }
}

#[path = "tests/relationships.rs"]
mod relationships;
