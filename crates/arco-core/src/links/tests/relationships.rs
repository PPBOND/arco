use super::*;

#[test]
fn qualified_custom_ids_are_case_sensitive() {
    let mut target = child("custom");
    let call: Call = serde_json::from_value(serde_json::json!({
        "id":"a","targets":["custom"],"ids":["custom:RunA"],"command":"launch","cwd":null,
        "start":1,"end":null
    }))
    .unwrap();
    for (id, expected) in [("RunA", true), ("runa", false)] {
        target.native_id = id.into();
        target.id = format!("custom:{id}");
        assert_eq!(
            score(&target, None, None, || None, "custom:parent", &call).is_some(),
            expected
        );
    }
}

#[test]
fn profile_scoped_spawns_keep_their_account_and_ignore_later_activity() {
    let mut parent = child("codex-0123456789abcdef");
    parent.id = format!("{}:root", parent.agent_id);
    let step = |name: &str| {
        ItemKind::ToolCall(
            serde_json::from_value(serde_json::json!({
                "callId":name,"kind":"agent","title":name,"name":name,"status":"completed",
                "content":[],"locations":[],"childThreadIds":["codex:worker"]
            }))
            .unwrap(),
        )
    };
    let spawn = step("spawnAgent");
    let completed = step("completed");
    let calls = Projection::from_items(
        &parent,
        [("a", &spawn, None, None), ("b", &completed, None, None)].into_iter(),
        None,
    )
    .calls;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].targets, [parent.agent_id]);
    assert_eq!(calls[0].ids, ["codex-0123456789abcdef:worker"]);
}

#[test]
fn shared_runtime_cannot_break_a_parallel_launch_tie() {
    let mut child = child("custom");
    child.created_at = Some(40_000);
    let mut wrapper: Call = serde_json::from_value(serde_json::json!({
        "id":"w", "targets":[], "ids":[], "command":"pwsh -File script.ps1 -PromptFile task.md",
        "start":39_000,"end":null,"launch":true,"cwd":"/project"
    }))
    .unwrap();
    let other = wrapper.clone();
    for (agent, birth, expected) in [
        ("custom", 39_600, true),
        ("unknown", 39_600, false),
        ("custom", 41_000, false),
        ("custom", 10_000, false),
    ] {
        wrapper.observe_processes(&[(agent.into(), birth)]);
        let mut m = Matcher::new(&child, None, None);
        m.consider("a:parent".into(), &other);
        m.consider("b:parent".into(), &wrapper);
        assert!(m.finish().is_none());
        let mut m = Matcher::new(&child, None, None);
        m.consider("b:parent".into(), &wrapper);
        assert_eq!(
            m.finish().map(|p| p.thread_id),
            expected.then(|| "b:parent".to_owned())
        );
    }
}

#[test]
fn parallel_script_launches_follow_the_output_not_the_most_recent_call() {
    assert!(task_file("curl --output result.png").is_none());
    for status in ["failed", "cancelled"] {
        let failed=ItemKind::ToolCall(serde_json::from_value(serde_json::json!({
            "callId":"not-a-launch","kind":"execute","status":status,
            "title":"pwsh -File script.ps1 -OutImage result.png","content":[],"locations":[],"childThreadIds":[]
        })).unwrap());
        assert!(
            Projection::from_items(
                &child("custom"),
                [("call", &failed, Some(20), None)].into_iter(),
                None
            )
            .calls
            .iter()
            .all(|call| call.retained_only)
        );
    }
    assert!(mentions_task_file("Save Fig_32.png.", "Fig_32.png"));
    assert!(!mentions_task_file("Save Fig_32.png.bak", "Fig_32.png"));
    #[cfg(windows)]
    assert!(mentions_task_file("Save fig_32.png.", "Fig_32.png"));
    let script = |id: &str, name: &str, start| Call {
        retained_only: false,
        processes: vec![],
        id: id.into(),
        targets: vec![],
        ids: vec![],
        command: format!(
            r#"pwsh.exe -File "C:\a b\run.ps1" -PromptFile task.md -OutImage "C:\out\{name}.png""#
        ),
        cwd: Some("/project".into()),
        start: Some(start),
        end: None,
        activity: false,
        launch: true,
    };
    let a = script("first", "fig_1_3_walkthrough", 1000);
    let b = script("second", "fig_3_2_read", 6000);
    for agent in ["codex", "claude", "antigravity", "kiro", "devin", "custom"] {
        let mut child = child(agent);
        child.created_at = Some(7000);
        for (prompt, expected) in [
            ("Save C:/out/fig_1_3_walkthrough.png", Some("first")),
            ("Write `fig_3_2_read.png`", Some("second")),
            ("Neither output", None),
            ("prefixfig_3_2_read.png.bak", None),
            ("fig_1_3_walkthrough.png vs fig_3_2_read.png", None),
        ] {
            let mut matcher = Matcher::new(&child, None, Some(prompt));
            matcher.consider("custom:parent".into(), &b);
            matcher.consider("custom:parent".into(), &a);
            assert_eq!(
                matcher.finish().and_then(|p| p.call_id).as_deref(),
                expected,
                "{agent} {prompt}"
            );
        }
    }
}

#[test]
fn explicit_child_uuid_does_not_bypass_the_launch_time_boundary() {
    let mut child = child("codex");
    child.native_id = "01a07c95-7d45-7983-a759-000000000007".into();
    child.id = format!("codex:{}", child.native_id);
    let call = Call {
        retained_only: false,
        processes: vec![],
        id: "spawn".into(),
        targets: vec!["codex".into()],
        ids: vec![child.native_id.clone()],
        command: "spawnAgent".into(),
        cwd: Some("/project".into()),
        start: Some(100),
        end: Some(101),
        activity: false,
        launch: true,
    };
    for (created, expected) in [
        (99, None),
        (100, Some(LinkConfidence::Exact)),
        (101, Some(LinkConfidence::Exact)),
    ] {
        child.created_at = Some(created);
        assert_eq!(
            score(
                &child,
                Some("codex:parent"),
                None,
                || None,
                "codex:parent",
                &call
            )
            .map(|(_, confidence)| confidence),
            expected
        );
    }
}

#[test]
fn background_task_output_resolves_the_original_launch() {
    let mut parent = child("claude");
    parent.source = ThreadSource::Cli;
    let projected = |status| {
        let call = ItemKind::ToolCall(arco_proto::ToolCall {
            call_id: "background".into(),
            kind: ToolKind::Execute,
            name: Some("Bash".into()),
            title: "Build".into(),
            status,
            input: Some(serde_json::json!({"command":"make"})),
            output: Some(serde_json::json!({"backgroundTaskId":"task"})),
            content: Vec::new(),
            locations: Vec::new(),
            child_thread_ids: Vec::new(),
        });
        let output = ItemKind::ToolCall(arco_proto::ToolCall {
            call_id: "output".into(),
            kind: ToolKind::Execute,
            name: Some("TaskOutput".into()),
            title: "Read background task".into(),
            status: ToolStatus::Completed,
            input: Some(serde_json::json!({"task_id":"task"})),
            output: Some(serde_json::json!({"session_id":"01a07c95-7d45-7983-a759-ad414c92947e"})),
            content: Vec::new(),
            locations: Vec::new(),
            child_thread_ids: Vec::new(),
        });
        let items = [("", &call, Some(10), None), ("", &output, Some(20), None)];
        Projection::from_items(&parent, items.into_iter(), None)
    };
    for status in [
        ToolStatus::InProgress,
        ToolStatus::Completed,
        ToolStatus::Failed,
        ToolStatus::Cancelled,
    ] {
        let projection = projected(status);
        let call = projection
            .calls
            .iter()
            .find(|call| call.id == "background")
            .unwrap();
        assert_eq!(
            call.ids,
            ["01a07c95-7d45-7983-a759-ad414c92947e"],
            "{status:?}"
        );
    }
}

#[test]
fn wrapper_links_only_explicit_output_ids_in_either_indexing_order() {
    let mut parent = child("codex");
    parent.created_at = Some(10);
    let mut target = child("devin");
    let mut unrelated = child("claude");
    unrelated.native_id = "45d61caa-427f-4472-8a04-20357eab66ea".into();
    unrelated.id = format!("claude:{}", unrelated.native_id);
    target.source = ThreadSource::Cli;
    let items = wrapper_items(&mut target, &mut unrelated);
    let projection = Projection::from_items(
        &parent,
        items.iter().map(|kind| ("", kind, Some(20), None)),
        None,
    );
    assert_eq!(projection.calls.len(), 1);
    assert!(projection.calls[0].targets.is_empty());
    assert_eq!(projection.calls[0].ids, [target.native_id.as_str()]);

    for child_first in [true, false] {
        let index = crate::storage::Index::temporary();
        let child_projection = Projection {
            prompt: Some("a specific prompt".into()),
            ..Default::default()
        };
        let index_children = || {
            for child in [&target, &unrelated] {
                index
                    .index(child, None, &child_projection, &child.title)
                    .unwrap();
            }
        };
        if child_first {
            index_children();
        }
        index
            .index(&parent, None, &projection, &parent.title)
            .unwrap();
        if !child_first {
            index_children();
        }
        let link = index.get(&target.id).unwrap().unwrap().parent.unwrap();
        assert_eq!(link.thread_id, parent.id);
        assert_eq!(link.call_id.as_deref(), Some("wrapper"));
        assert_eq!(link.confidence, LinkConfidence::Exact);
        assert!(index.get(&unrelated.id).unwrap().unwrap().parent.is_none());
        index
            .index(&parent, None, &Projection::default(), &parent.title)
            .unwrap();
        assert!(index.get(&target.id).unwrap().unwrap().parent.is_none());
    }
}

fn wrapper_items(
    target: &mut arco_proto::ThreadSummary,
    unrelated: &mut arco_proto::ThreadSummary,
) -> [arco_proto::ItemKind; 1] {
    [ItemKind::ToolCall(arco_proto::ToolCall {
        call_id: "wrapper".into(),
        kind: ToolKind::Execute,
        name: None,
        title: "wrapper.ps1 a specific prompt".into(),
        status: ToolStatus::Completed,
        input: None,
        output: None,
        content: vec![ToolContent::Text {
            text: format!(
                "session_id={}\n{}\nbackup_session_id={}",
                target.native_id, unrelated.native_id, unrelated.native_id
            ),
        }],
        locations: Vec::new(),
        child_thread_ids: Vec::new(),
    })]
}

#[test]
fn matches_tiers_and_rejects_wrong_evidence() {
    let child = child("codex");
    for (label, output, command, input, cwd, start, expected) in exact_matches()
        .into_iter()
        .chain(prompt_matches())
        .chain(launch_matches())
    {
        let mut ids = Vec::new();
        text_ids(output, true, &mut ids);
        let call = Call {
            retained_only: false,
            processes: vec![],
            id: "call".into(),
            targets: invocations(command),
            ids,
            command: command.into(),
            cwd: Some(cwd.into()),
            start: Some(start),
            end: Some(30),
            activity: false,
            launch: false,
        };
        let result = score(
            &child,
            None,
            Some("a specific prompt"),
            || {
                assert!(start <= child.created_at.unwrap(), "{label}");
                input.map(str::to_owned)
            },
            "claude:parent",
            &call,
        );
        assert_eq!(
            result.map(|(_, confidence)| confidence),
            expected,
            "{label}"
        );
    }
}

type MatchCase = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    &'static str,
    i64,
    Option<LinkConfidence>,
);
fn exact_matches() -> [MatchCase; 2] {
    use LinkConfidence::Exact;
    [
        (
            "exact",
            "session id: child-id",
            "codex exec -",
            None,
            "/other",
            24,
            Some(Exact),
        ),
        (
            "exact boundary",
            "session id: child-id-other",
            "codex exec -",
            None,
            "/other",
            35,
            None,
        ),
    ]
}
fn prompt_matches() -> [MatchCase; 5] {
    use LinkConfidence::Prompt;
    [
        (
            "command prompt",
            "",
            "codex exec 'a specific prompt'",
            None,
            "/other",
            24,
            Some(Prompt),
        ),
        (
            "reused prompt after child started",
            "",
            "codex exec 'a specific prompt'",
            None,
            "/project",
            26,
            None,
        ),
        (
            "stdin prompt",
            "",
            "codex exec - < prompt.txt",
            Some("a specific\nprompt"),
            "/other",
            24,
            Some(Prompt),
        ),
        (
            "stdin prompt cannot override the launch time",
            "",
            "codex exec - < prompt.txt",
            Some("a specific prompt"),
            "/project",
            26,
            None,
        ),
        (
            "wrong prompt",
            "",
            "codex exec 'a different prompt'",
            None,
            "/other",
            35,
            None,
        ),
    ]
}
fn launch_matches() -> [MatchCase; 4] {
    use LinkConfidence::Heuristic;
    [
        (
            "heuristic",
            "",
            "codex exec -",
            None,
            "/project",
            20,
            Some(Heuristic),
        ),
        ("wrong cwd", "", "codex exec -", None, "/other", 20, None),
        (
            "wrong window",
            "",
            "codex exec -",
            None,
            "/project",
            26,
            None,
        ),
        (
            "not a command",
            "",
            "echo codex exec 'a specific prompt'",
            None,
            "/project",
            20,
            None,
        ),
    ]
}

#[test]
fn matches_all_agent_directions_and_native_task() {
    let commands = [
        ("codex", "codex exec 'a specific prompt'"),
        ("claude", r#""C:\Tools\claude.exe" -p 'a specific prompt'"#),
        ("antigravity", "cat prompt.txt | agy -p 'a specific prompt'"),
        ("devin", "devin -p 'a specific prompt'"),
        ("kiro", "kiro-cli chat --no-interactive 'a specific prompt'"),
    ];
    for (parent, _) in commands {
        for (agent, command) in commands {
            let child = child(agent);
            let call = Call {
                retained_only: false,
                processes: vec![],
                id: "call".into(),
                targets: invocations(command),
                ids: Vec::new(),
                command: command.into(),
                cwd: None,
                start: None,
                end: None,
                activity: false,
                launch: false,
            };
            assert_eq!(
                score(
                    &child,
                    None,
                    Some("a specific prompt"),
                    || None,
                    &format!("{parent}:parent"),
                    &call
                ),
                Some((2, LinkConfidence::Prompt)),
            );
        }
    }
    verify_native_task()
}

fn verify_native_task() {
    let mut child = child("claude");
    child.source = ThreadSource::Cli;
    let mut ids = Vec::new();
    text_ids("agentId: child-id", true, &mut ids);
    let call = Call {
        retained_only: false,
        processes: vec![],
        id: "Task".into(),
        targets: vec!["claude".into()],
        ids,
        command: String::new(),
        cwd: None,
        start: None,
        end: None,
        activity: false,
        launch: false,
    };
    let mut matcher = Matcher::new(&child, Some("claude:parent"), None);
    matcher.consider("claude:wrong-parent".into(), &call);
    matcher.consider("claude:parent".into(), &call);
    assert_eq!(matcher.finish().unwrap().call_id.as_deref(), Some("Task"));
    assert_eq!(
        Matcher::new(&child, Some("claude:parent"), None)
            .finish()
            .unwrap()
            .confidence,
        LinkConfidence::Exact
    );
}
