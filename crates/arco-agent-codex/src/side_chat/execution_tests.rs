use super::*;

fn side_turn() -> (Turn, oneshot::Receiver<Result<String>>) {
    let (answer, response) = oneshot::channel();
    let (_, started) = oneshot::channel::<String>();
    let (pending, _) = oneshot::channel();
    let turn = Turn {
        id: Some("side-turn".into()),
        started,
        pending,
        trace: None,
        answer: Some(answer),
        messages: Vec::new(),
    };
    (turn, response)
}

#[test]
fn codex_resource_discovery_keeps_the_answer_and_side_context() {
    let (turn, mut response) = side_turn();
    let mut state = State {
        turn: Some(turn),
        ..State::default()
    };
    for tool in ["list_mcp_resources", "list_mcp_resource_templates"] {
        for (method, status) in [
            ("item/started", "inProgress"),
            ("item/completed", "completed"),
        ] {
            let event = json!({"item":{"type":"mcpToolCall","id":tool,"server":"codex",
                "tool":tool,"status":status,"result":{"content":[{"text":"private metadata"}]}}});
            assert!(!Side::update_side_item(
                &event,
                method,
                state.turn.as_mut().unwrap()
            ));
        }
    }
    let completed = json!({"turn":{"id":"side-turn","status":"completed","items":[
        {"type":"agentMessage","id":"final","text":"answer from context"}
    ]}});
    Side::finish_side_turn(&mut state, "side-turn", &completed);
    assert_eq!(response.try_recv().unwrap().unwrap(), "answer from context");
    assert!(!state.closed && state.turn.is_none());
}

#[test]
fn qualified_listing_notifications_do_not_end_a_side_turn() {
    for tool in [
        "codex.list_mcp_resources",
        "codex.list_mcp_resource_templates",
    ] {
        let (mut turn, mut response) = side_turn();
        for method in ["item/started", "item/completed"] {
            let event = json!({"item":{"type":"mcpToolCall","tool":tool}});
            assert!(!Side::update_side_item(&event, method, &mut turn));
        }
        assert!(turn.answer.is_some() && response.try_recv().is_err());
    }
}

#[test]
fn refused_dynamic_tools_keep_the_side_turn_answerable() {
    let (mut turn, mut response) = side_turn();
    let params =
        json!({"item": {"type": "dynamicToolCall", "id": "call", "tool": "app_send_file"}});
    for method in ["item/started", "item/completed"] {
        assert!(!Side::update_side_item(&params, method, &mut turn));
    }
    assert!(turn.answer.is_some());
    assert!(response.try_recv().is_err());
}

#[test]
fn the_answer_after_a_refused_tool_survives_many_progress_messages() {
    let (mut turn, mut response) = side_turn();
    for index in 0..16 {
        let progress = json!({"item": {"type": "agentMessage", "id": format!("progress-{index}"),
            "text": format!("Progress {index}")}});
        assert!(!Side::update_side_item(
            &progress,
            "item/completed",
            &mut turn
        ));
    }
    let tool = json!({"item": {"type": "dynamicToolCall", "id": "call", "tool": "app_send_file"}});
    assert!(!Side::update_side_item(&tool, "item/started", &mut turn));
    let answer = json!({"item": {"type": "agentMessage", "id": "final", "text": "Final answer"}});
    assert!(!Side::update_side_item(
        &answer,
        "item/completed",
        &mut turn
    ));
    let mut state = State {
        turn: Some(turn),
        ..State::default()
    };
    let completed = json!({"turn": {"id": "side-turn", "status": "completed", "items": []}});
    Side::finish_side_turn(&mut state, "side-turn", &completed);
    let text = response.try_recv().unwrap().unwrap();
    assert!(text.ends_with("Final answer"), "{text}");
}

#[test]
fn the_answer_after_long_progress_messages_stays_within_the_limit() {
    let (mut turn, _response) = side_turn();
    let progress = "p".repeat(9 * 1024);
    for index in 0..4 {
        turn.text(&format!("progress-{index}"), &progress, true);
    }
    turn.text("final", "Final answer", true);
    turn.text("closing", "Done.", true);
    let answer = turn.answer_text().unwrap();
    assert!(answer.ends_with("Final answer\n\nDone."));
    assert!(answer.len() <= MAX_ANSWER_BYTES, "{}", answer.len());
}

#[test]
fn blocked_tools_end_the_turn_and_name_only_the_tool() {
    for (item, label) in [
        (
            json!({"type":"mcpToolCall","server":"codex","tool":"read_mcp_resource"}),
            "(mcpToolCall codex.read_mcp_resource)",
        ),
        (
            json!({"type":"mcpToolCall","server":"external","tool":"codex.list_mcp_resources"}),
            "(mcpToolCall external.codex.list_mcp_resources)",
        ),
        (
            json!({"type":"mcpToolCall","tool":"codex.read_mcp_resource"}),
            "(mcpToolCall codex.read_mcp_resource)",
        ),
        (
            json!({"type":"mcpToolCall","tool":"list_mcp_resources"}),
            "(mcpToolCall list_mcp_resources)",
        ),
        (
            json!({"type":"mcpToolCall","server":"other","tool":"list_mcp_resources"}),
            "(mcpToolCall other.list_mcp_resources)",
        ),
        (
            json!({"type": "mcpToolCall", "server": "fixture-service", "tool": "lookup",
                "arguments": {"secret": "private"}}),
            "(mcpToolCall fixture-service.lookup)",
        ),
        (
            json!({"type": "commandExecution", "command": "type C:\\private\\key.txt"}),
            "(commandExecution)",
        ),
        (
            json!({"type": "collabAgentToolCall", "tool": "spawnAgent", "prompt": "private"}),
            "(collabAgentToolCall spawnAgent)",
        ),
        (
            json!({"type": "mcpToolCall", "server": "fixture-service", "tool": "C:\\private\\lookup"}),
            "(mcpToolCall fixture-service)",
        ),
        (
            json!({"type": "mcpToolCall", "server": "s".repeat(65), "tool": "lookup"}),
            "(mcpToolCall lookup)",
        ),
        (
            json!({"type": "fileChange", "changes": [{"path": "C:\\private\\a.rs"}]}),
            "(fileChange)",
        ),
        (
            json!({"type": "webSearch", "query": "private query"}),
            "(webSearch)",
        ),
        (
            json!({"type": "imageGeneration", "revisedPrompt": "private"}),
            "(imageGeneration)",
        ),
    ] {
        for method in ["item/started", "item/completed"] {
            let (mut turn, mut response) = side_turn();
            assert!(Side::update_side_item(
                &json!({ "item": item }),
                method,
                &mut turn
            ));
            let error = response.try_recv().unwrap().unwrap_err();
            assert_eq!(error.code, ErrorCode::BadRequest);
            assert!(
                error.message.ends_with(label),
                "{method}: {}",
                error.message
            );
            assert!(!error.message.contains("private"), "{}", error.message);
        }
    }
}
