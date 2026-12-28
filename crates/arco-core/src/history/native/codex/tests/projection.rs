use super::*;

#[test]
fn cancelled_jsonl_rows_are_errors_instead_of_successful_partial_history() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("rollout.jsonl");
    fs::write(&path, b"{\"payload\":1}\n{\"payload\":2}\n").unwrap();
    let token = arco_agent_api::blocking::Cancellation::default();
    token.scope(|| {
        let mut rows = json_lines::<Value>(&path).unwrap();
        assert_eq!(rows.next().unwrap().unwrap()["payload"], 1);
        token.cancel();
        assert!(rows.next().unwrap().is_err());
    });
    assert_eq!(
        json_lines::<Value>(&path)
            .unwrap()
            .collect::<Result<Vec<_>>>()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn projected_wait_preserves_only_child_outcomes_and_receivers() {
    let raw = json!({"id":"w","type":"collabAgentToolCall","tool":"wait","status":"completed",
        "receiverThreadIds":["a","b"],"agentsStates":{"a":{"status":"completed","message":"answer"},"b":{"status":"errored"}}});
    let item = projected_item(raw, None, None, true).unwrap();
    let ItemKind::ToolCall(call) = item.kind else {
        panic!()
    };
    assert_eq!(
        call.output.unwrap(),
        json!({"receiverThreadIds":["a","b"],"a":{"status":"completed"},"b":{"status":"errored"}})
    );
}

#[test]
fn projected_collaboration_uses_the_live_tool_title_and_interrupted_status() {
    for (name, expected) in [
        (json!("spawnAgent"), "spawnAgent"),
        (Value::Null, "Collaborate with agent"),
    ] {
        let draft = projected_item(json!({"id":"spawn","type":"collabAgentToolCall","tool":name,"command":"not the collaboration title","status":"interrupted","prompt":"inspect fixture","receiverThreadIds":["child-native"]}), Some(42), Some("turn".into()), true).unwrap();
        assert_eq!(draft.ts, Some(42));
        assert_eq!(draft.turn_id.as_deref(), Some("turn"));
        let ItemKind::ToolCall(call) = draft.kind else {
            panic!("tool call");
        };
        assert_eq!(call.kind, ToolKind::Agent);
        assert_eq!(call.title, expected);
        assert_eq!(call.name.as_deref(), name.as_str());
        assert_eq!(call.status, ToolStatus::Failed);
        assert_eq!(call.output.unwrap()["receiverThreadIds"][0], "child-native");
        // Relationship decoration owns the canonical child IDs and temporal checks.
        assert!(call.child_thread_ids.is_empty());
    }
}

#[test]
fn projected_commands_keep_the_original_command_and_output() {
    for (command, expected) in [
        (
            json!("pwsh -Command 'echo 中文'"),
            "pwsh -Command 'echo 中文'",
        ),
        (Value::Null, "Run command"),
    ] {
        let draft = projected_item(json!({"id":"cmd","type":"commandExecution","command":command,"status":"interrupted","aggregatedOutput":"one\n中文","exitCode":7}), None, None, true).unwrap();
        let ItemKind::ToolCall(call) = draft.kind else {
            panic!("tool call");
        };
        assert_eq!(call.kind, ToolKind::Execute);
        assert_eq!(call.title, expected);
        assert_eq!(call.status, ToolStatus::Failed);
        assert!(
            matches!(&call.content[0], ToolContent::Terminal {command: stored, output, exit_code: Some(7), ..} if stored.as_deref() == command.as_str() && output == "one\n中文")
        );
    }
}

#[test]
fn file_only_child_shows_its_task_before_work_without_inherited_mail() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("history.jsonl");
    let task = |id: &str, ordinal: i64| {
        json!({"type":"response_item","ordinal":ordinal,"payload":{
            "type":"agent_message","author":"/root","recipient":"/root/reviewer","id":id,
            "content":[{"type":"input_text","text":"Message Type: NEW_TASK\nPayload:\nReview the fixture"}]
        }})
    };
    let rows = [
        task("inherited", 1),
        task("task", 2),
        json!({"type":"event_msg","ordinal":3,"payload":{
            "type":"exec_command_begin","call_id":"run","command":["git","status"]
        }}),
    ];
    fs::write(&path, rows.map(|row| row.to_string()).join("\n")).unwrap();
    let mut span = Span::whole("child", Some(path));
    span.first = 2;
    span.of_child = true;
    let read = |span: Span| super::super::read_rollouts(&[span], "child").unwrap().items;
    let items = read(span.clone());
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].id, "task");
    assert!(
        matches!(&items[0].kind, ItemKind::UserMessage { content, .. }
        if matches!(content.as_slice(), [ContentBlock::Text { text }] if text == "Review the fixture"))
    );
    assert!(matches!(items[1].kind, ItemKind::ToolCall(_)));
    span.of_child = false;
    assert_eq!(read(span).len(), 1);
}

#[test]
fn restores_user_images_when_reopening_a_rollout() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("history.jsonl");
    let row = json!({"type":"event_msg","payload":{
        "type":"user_message", "message":"See diagram", "images":["data:image/png;base64,aW1hZ2U="]
    }});
    fs::write(&path, row.to_string()).unwrap();

    let transcript = read_rollouts(&[path], "thread", true).unwrap();
    let ItemKind::UserMessage { content, .. } = &transcript.items[0].kind else {
        panic!("expected a user message");
    };
    assert!(matches!(content.as_slice(), [
            ContentBlock::Text { text }, ContentBlock::Image { mime_type, data: Some(data), uri: None },
        ] if text == "See diagram" && mime_type == "image/png" && data == "aW1hZ2U="));
}

#[test]
fn restores_completed_file_changes_when_reopening_a_rollout() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history.jsonl");
    let rows = [
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"turn-1"}}),
        json!({"type":"event_msg","payload":{"type":"user_message","message":"Edit the files"}}),
        json!({"type":"event_msg","payload":{"type":"patch_apply_end","call_id":"patch-1","success":true,"changes":{
            "D:\\workspace\\src\\a.cpp":{"type":"update","unified_diff":"@@ -1 +1 @@\n-old\n+new\n"}
        }}}),
        json!({"type":"event_msg","payload":{"type":"item_completed","item":{"id":"patch-2","type":"FileChange","status":"completed","changes":{
            "new.txt":{"type":"add","content":"added\n"}
        }}}}),
        json!({"type":"event_msg","payload":{"type":"patch_apply_end","call_id":"failed","success":false,"changes":{
            "skipped.txt":{"type":"add","content":"not written"}
        }}}),
        json!({"type":"event_msg","payload":{"type":"agent_message","message":"Edited two files"}}),
        json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":"turn-1"}}),
    ];
    fs::write(
        &path,
        rows.iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    let transcript = read_rollouts(&[path], "thread", true).unwrap();
    assert_eq!(transcript.items.len(), 5);
    assert!(
        transcript
            .items
            .iter()
            .all(|item| item.turn_id.as_deref() == Some("turn-1"))
    );
    let ItemKind::ToolCall(first) = &transcript.items[1].kind else {
        panic!("Missing legacy patch");
    };
    assert_eq!(first.kind, ToolKind::Edit);
    assert!(matches!(&first.content[0],
        ToolContent::Diff { path, unified: Some(diff), .. } if path == r"D:\workspace\src\a.cpp" && diff.contains("+new")
    ));
    let ItemKind::ToolCall(second) = &transcript.items[2].kind else {
        panic!("Missing completed file-change item");
    };
    assert!(matches!(&second.content[0],
        ToolContent::Diff { path, new_text: Some(text), .. } if path == "new.txt" && text == "added\n"
    ));
}

#[test]
fn projects_completed_file_changes_with_their_turn_ids() {
    let item = projected_item(
        json!({"id":"edit","type":"fileChange","status":"completed","changes":[
            {"path":"src/main.rs","kind":{"type":"update"},"diff":"@@ -1 +1 @@\n-old\n+new\n"}
        ]}),
        Some(1),
        Some("turn-2".to_owned()),
        true,
    )
    .unwrap();
    assert_eq!(item.turn_id.as_deref(), Some("turn-2"));
    let ItemKind::ToolCall(tool) = item.kind else {
        panic!("Missing file-change item");
    };
    assert!(matches!(&tool.content[0],
        ToolContent::Diff { path, unified: Some(diff), .. } if path == "src/main.rs" && diff.contains("+new")
    ));
}

#[test]
fn only_arco_originators_override_the_reported_ide_source() {
    assert_eq!(
        source_kind(&json!("vscode"), Some("Arco")),
        ThreadSource::Arco
    );
    assert_eq!(
        source_kind(&json!("vscode"), Some("other-client")),
        ThreadSource::Ide
    );
}
