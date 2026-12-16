use super::*;

#[test]
fn shell_calls_report_their_outcome_and_exit_code() {
    let transcript = shell_transcript();
    for (id, status, code) in [
        ("failed", ToolStatus::Failed, Some(2)),
        ("denied", ToolStatus::Failed, None),
        ("ok", ToolStatus::Completed, None),
        ("crash", ToolStatus::Failed, Some(3)),
        ("done", ToolStatus::Completed, Some(0)),
        ("stopped", ToolStatus::Cancelled, None),
        ("lost", ToolStatus::Cancelled, None),
        ("lost-too", ToolStatus::Cancelled, None),
        ("running", ToolStatus::InProgress, None),
    ] {
        let call = call(&transcript, id);
        assert_eq!((call.status, exit_code(call)), (status, code), "{id}");
    }
    assert_eq!(
        call(&transcript, "failed").content,
        [ToolContent::Terminal {
            command: Some("codex exec a".into()),
            cwd: None,
            output: "bad flag".into(),
            output_deferred: None,
            exit_code: Some(2),
        }]
    );
    let levels: Vec<_> = transcript
        .items
        .iter()
        .filter_map(|item| match item.kind {
            ItemKind::Notice { level, .. } => Some((item.id.as_str(), level)),
            _ => None,
        })
        .collect();
    assert_eq!(
        levels,
        [
            ("task:t1:failed", NoticeLevel::Warning),
            ("task:t2:completed", NoticeLevel::Info),
            ("task:t4:stopped", NoticeLevel::Info),
        ]
    );
}

fn launch(id: &str, command: &str) -> Value {
    json!({"type":"assistant","uuid":format!("{id}-use"),"message":{"content":[
                {"type":"tool_use","id":id,"name":"Bash","input":{"command":command}}]}})
}
fn result(id: &str, text: &str, error: bool, native: Value) -> Value {
    json!({"type":"user","uuid":format!("{id}-result"),"toolUseResult":native,
                "message":{"content":[{"type":"tool_result","tool_use_id":id,"content":text,"is_error":error}]}})
}
fn background(id: &str, task: &str) -> Value {
    result(
        id,
        &format!("Command running in background with ID: {task}. Output is being written to: file"),
        false,
        json!({"backgroundTaskId":task}),
    )
}
fn notice(id: &str, task: &str, status: &str, summary: &str) -> Value {
    user(
        &format!("{id}-notice"),
        None,
        &format!(
            "<task-notification><task-id>{task}</task-id><tool-use-id>{id}</tool-use-id><status>{status}</status><summary>{summary}</summary></task-notification>"
        ),
    )
}
fn shell_transcript() -> Transcript {
    read_rows(&[
        user("one", None, "Run them"),
        launch("failed", "codex exec a"),
        result("failed", "Exit code 2\nbad flag", true, Value::Null),
        launch("denied", "codex exec b"),
        result("denied", "Permission denied", true, Value::Null),
        launch("ok", "ls"),
        result("ok", "Exit code 9 is only text", false, Value::Null),
        launch("crash", "codex exec c"),
        background("crash", "t1"),
        launch("done", "codex exec d"),
        background("done", "t2"),
        launch("stopped", "codex exec e"),
        background("stopped", "t3"),
        launch("lost", "codex exec f"),
        background("lost", "t4"),
        launch("running", "codex exec g"),
        background("running", "t5"),
        launch("lost-too", "codex exec h"),
        background("lost-too", "t6"),
        notice(
            "crash",
            "t1",
            "failed",
            "Background command \"c\" failed with exit code 3",
        ),
        notice(
            "done",
            "t2",
            "completed",
            "Background command \"d\" completed (exit code 0)",
        ),
        json!({"type":"assistant","uuid":"stop-use","message":{"content":[
                {"type":"tool_use","id":"stop","name":"TaskStop","input":{"task_id":"t3"}}]}}),
        result(
            "stop",
            "Stopped",
            false,
            json!({"task_id":"t3","task_type":"local_bash"}),
        ),
        json!({"type":"attachment","uuid":"queued","attachment":{"type":"queued_command","prompt":
                "<task-notification><task-id>t4</task-id><task-id>t6</task-id><task-id>__orphan_summary__:shell</task-id><status>stopped</status><summary>2 tasks didn't finish before the previous session ended.</summary></task-notification>"}}),
        json!({"type":"attachment","uuid":"typed","attachment":{"type":"queued_command","prompt":"Read <task-notification> aloud"}}),
        json!({"type":"attachment","uuid":"other","attachment":{"type":"note","prompt":
                "<task-notification><task-id>t5</task-id><status>failed</status></task-notification>"}}),
    ])
}
