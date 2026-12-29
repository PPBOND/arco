use super::*;

/// Asks for a tool as Goose does, with only a title on the request, or as Claude's adapter does.
pub(super) fn ask_for_tool(session: &Value, id: &str, server: &str) {
    let name = format!("{server}__arco_start_child");
    let title = format!("{server}: arco start child");
    let goose = json!({"goose":{"toolCall":{"toolName":name,"extensionName":server}}});
    let claude = json!({"claudeCode":{"toolName":format!("mcp__{name}")}});
    let (shown, asked) = match id {
        "claude" => (json!({}), claude),
        _ => (goose, json!({})),
    };
    update(
        session,
        json!({"sessionUpdate":"tool_call","toolCallId":id,"title":title,"_meta":shown}),
    );
    output(
        json!({"id":id,"method":"session/request_permission","params":{"sessionId":session,
            "toolCall":{"toolCallId":id,"title":title,"kind":"other","status":"pending","_meta":asked},
            "options":[{"optionId":"always","kind":"allow_always","name":"Always"},
                {"optionId":"once","kind":"allow_once","name":"Once"},
                {"optionId":"no","kind":"reject_once","name":"No"}]}}),
    );
}

impl Runtime<'_> {
    pub(super) fn prompt(&mut self, params: &Value, id: &Value) {
        assert_eq!(params.as_object().unwrap().len(), 2);
        let session = &params["sessionId"];
        self.expected_session = session.clone();
        match params["prompt"][0]["text"].as_str().unwrap() {
            "working" if self.scenario == "magpie-steering" => {
                self.prompt_id = id.clone();
                chunk(session, "agent_message_chunk", "First part");
                return;
            }
            "guide" if self.scenario == "magpie-steering" => {
                chunk(session, "agent_message_chunk", "Following the correction");
            }
            "not read" if self.scenario == "magpie-steering" => {
                output(json!({"id":id,"result":{"stopReason":"cancelled",
                    "_meta":{"arco.dev/unread":true}}}));
                return;
            }
            "finish" if self.scenario == "magpie-steering" => {
                output(json!({"id":id,"result":{"stopReason":"end_turn"}}));
                output(json!({"id":self.prompt_id,"result":{"stopReason":"end_turn"}}));
                return;
            }
            "live mode" if self.scenario == "magpie" => {
                self.prompt_id = id.clone();
                assert_eq!(params["prompt"][1]["data"], PNG);
                let call = json!({"toolCallId":"interaction_42","title":"edit_file","kind":"edit","status":"pending"});
                let mut event = call.clone();
                event["sessionUpdate"] = json!("tool_call");
                update(session, event);
                output(
                    json!({"id":"wire-42","method":"session/request_permission","params":{
                    "sessionId":session,"toolCall":call,"options":[
                    {"optionId":"allow","kind":"allow_once","name":"Allow once"}]}}),
                );
                return;
            }
            "hold first" if self.scenario == "handshake-version" => {
                self.prompt_id = id.clone();
                chunk(session, "agent_thought_chunk", "Thinking");
                return;
            }
            "refused steer" if self.scenario == "handshake-version" => {
                output(
                    json!({"id":id, "error":{"code":-32603,"message":"The running prompt is waiting for a permission or question answer"}}),
                );
                return;
            }
            "second" | "third" if self.scenario == "handshake-version" => {
                output(json!({"id":self.prompt_id,"result":{"stopReason":"end_turn"}}));
                self.prompt_id = id.clone();
                chunk(session, "agent_message_chunk", "Continuing");
                if params["prompt"][0]["text"] == "second" {
                    return;
                }
            }
            "crash" => std::process::exit(71),
            "cancel" => {
                self.prompt_id = id.clone();
                return;
            }
            "Interact" => {
                self.request_permission(session, id);
                return;
            }
            PROMPT => {
                self.reply_with_tools(params, session);
            }
            "hi" if matches!(self.scenario, "dynamic-options" | "child-tools") => {
                chunk(session, "agent_message_chunk", "ok");
            }
            "delegate" if self.scenario == "child-tools" => {
                self.prompt_id = id.clone();
                ask_for_tool(session, "own", "arco");
                return;
            }
            "turbo-auto" if self.scenario == "antigravity-turbo" => {
                self.turbo_approval(session, id);
                return;
            }
            "turbo-question" if self.scenario == "antigravity-turbo" => {
                self.turbo_question(session, id);
                return;
            }
            "turbo-elicitation" if self.scenario == "antigravity-turbo" => {
                self.turbo_elicitation(session, id);
                return;
            }
            "switch-to-plan" if self.scenario == "antigravity-turbo" => {
                self.activate_plan(session);
            }
            "pending-perm" if self.scenario == "antigravity-turbo" => {
                self.pending_permission(session, id);
                return;
            }
            "interleaved" if self.scenario == "devin" => interleaved_devin_chunks(session),
            "wake-after-end" if self.scenario == "reactive-wakeup" => {
                self.wake_after_end(session);
            }
            "follow-up" if self.scenario == "reactive-wakeup" => {
                chunk(session, "agent_message_chunk", "Follow-up ok.");
            }
            "hello-pi" if self.scenario == "startup-banner" => {
                chunk(session, "agent_message_chunk", "Real pi answer.");
            }
            other => panic!("unexpected or modified user input {other:?}"),
        }
        output(json!({"id":id,"result":{"stopReason":"end_turn"}}));
    }
    fn request_permission(&mut self, session: &Value, id: &Value) {
        self.prompt_id = id.clone();
        update(
            session,
            json!({"sessionUpdate":"tool_call","toolCallId":"tool-1","title":"Read file","kind":"read","status":"pending","locations":[{"path":"example.txt","line":1}]}),
        );
        output(
            json!({"id":"permission","method":"session/request_permission","params":{"sessionId":session,"toolCall":{"toolCallId":"tool-1","title":"Read file"},"options":[{"optionId":"once","kind":"allow_once","name":"Allow once"}]}}),
        );
    }

    fn reply_with_tools(&mut self, params: &Value, session: &Value) {
        let blocks = params["prompt"].as_array().unwrap();
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0], json!({"type":"text","text":PROMPT}));
        assert_eq!(
            blocks[1],
            json!({"type":"image","mimeType":"image/png","data":"AAAA"})
        );
        let uri = blocks[2]["uri"].as_str().unwrap();
        assert!(uri.starts_with("file://") && uri.ends_with("/hello%20%23.txt"));
        assert_eq!(
            blocks[2],
            json!({"type":"resource_link","name":"hello #.txt","uri":uri})
        );
        output(json!({"id": "unknown", "method":"_example/unknown","params":{}}));
        update(
            session,
            json!({"sessionUpdate":"new_unknown_update","_meta":{"ignored":1}}),
        );
        chunk(session, "agent_thought_chunk", "Thinking");
        chunk(session, "agent_message_chunk", "O");
        chunk(session, "agent_message_chunk", "K");
        update(
            session,
            json!({"sessionUpdate":"plan","entries":[{"status":"completed","content":"Answer","priority":"high"}]}),
        );
        update(
            session,
            json!({"sessionUpdate":"usage_update","used":4,"size":128,"_meta":{
                "arco.dev/outputSpeed":{"tokens":100,"elapsedMicros":2_000_000,"basis":"counterWindow"}
            }}),
        );
        update(
            session,
            json!({"sessionUpdate":"session_info_update","title":"New title"}),
        );
        update(
            session,
            json!({"sessionUpdate":"config_option_update","configOptions":self.config}),
        );
    }

    fn turbo_approval(&mut self, session: &Value, id: &Value) {
        assert_eq!(self.agy_mode, "default");
        self.prompt_id = id.clone();
        output(json!({
            "id": "agy-perm-1",
            "method": "session/request_permission",
            "params": {
                "sessionId": session,
                "toolCall": {"toolCallId": "call_1", "title": "Run command"},
                "options": [
                    {"optionId": "allow", "kind": "allow_once", "name": "Allow"},
                    {"optionId": "deny", "kind": "reject_once", "name": "Deny"}
                ]
            }
        }));
    }

    fn turbo_question(&mut self, session: &Value, id: &Value) {
        self.prompt_id = id.clone();
        output(json!({
            "id": "agy-question-1",
            "method": "session/request_permission",
            "params": {
                "sessionId": session,
                "toolCall": {"toolCallId": "interaction_1", "title": "Pick one"},
                "options": [
                    {"optionId": "a", "kind": "allow_once", "name": "Option A"},
                    {"optionId": "b", "kind": "allow_once", "name": "Option B"}
                ]
            }
        }));
    }

    fn turbo_elicitation(&mut self, session: &Value, id: &Value) {
        self.prompt_id = id.clone();
        output(json!({
            "id": "agy-elicit-1",
            "method": "elicitation/create",
            "params": {
                "sessionId": session,
                "toolCallId": "call_elicit",
                "mode": "form",
                "message": "Confirm",
                "requestedSchema": {
                    "type": "object",
                    "required": ["confirm"],
                    "properties": {"confirm": {"type": "boolean"}}
                }
            }
        }));
    }

    fn activate_plan(&mut self, session: &Value) {
        self.agy_mode = "plan".to_owned();
        update(
            session,
            json!({"sessionUpdate": "current_mode_update", "currentModeId": "plan"}),
        );
    }

    fn pending_permission(&mut self, session: &Value, id: &Value) {
        self.prompt_id = id.clone();
        output(json!({
            "id": "agy-perm-2",
            "method": "session/request_permission",
            "params": {
                "sessionId": session,
                "toolCall": {"toolCallId": "call_2", "title": "Run second command"},
                "options": [
                    {"optionId": "allow", "kind": "allow_once", "name": "Allow"},
                    {"optionId": "deny", "kind": "reject_once", "name": "Deny"}
                ]
            }
        }));
    }

    fn wake_after_end(&mut self, session: &Value) {
        chunk(session, "agent_message_chunk", "Started background job.");
        update(
            session,
            json!({"sessionUpdate":"usage_update","used":4,"size":128}),
        );
        let delayed_session = session.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            update(
                &delayed_session,
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "bg-1",
                    "title": "Background check",
                    "status": "in_progress"
                }),
            );
            std::thread::sleep(Duration::from_millis(40));
            update(
                &delayed_session,
                json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "bg-1",
                    "status": "completed"
                }),
            );
            chunk(
                &delayed_session,
                "agent_message_chunk",
                "1. First item\n2. Second item",
            );
            update(
                &delayed_session,
                json!({"sessionUpdate":"usage_update","used":12,"size":128}),
            );
        });
    }
}
