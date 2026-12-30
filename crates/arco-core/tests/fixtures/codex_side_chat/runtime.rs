use super::*;

pub fn fake(log: PathBuf) {
    let mut log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .unwrap();
    let mut state = SideServer::default();
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        writeln!(log, "{request}").unwrap();
        state.receive(request, &mut log);
    }
}

#[derive(Default)]
struct SideServer {
    cwd: Value,
    parent_running: bool,
    parent_completed: bool,
    forks: u32,
    side_turns: u32,
    delayed: Option<Value>,
    tool_turn: Option<String>,
}
impl SideServer {
    fn receive(&mut self, request: Value, log: &mut std::fs::File) {
        let params = &request["params"];
        let Some(method) = request["method"].as_str() else {
            self.client_reply(&request);
            return;
        };
        let result = match method {
            "initialize" => json!({"userAgent":"arco/0.177.4"}),
            "initialized" => return,
            "account/read" => json!({"account":{"type":"chatgpt"}}),
            "account/rateLimits/read" => json!({}),
            "configRequirements/read" => json!({"requirements":null}),
            "config/read" => json!({"config":{"mcp_servers":{"fixture-service":{"enabled":true}}}}),
            "thread/list"
            | "thread/turns/list"
            | "thread/items/list"
            | "collaborationMode/list"
            | "permissionProfile/list" => json!({"data":[]}),
            "model/list" => Self::models(),
            "thread/start" => {
                self.cwd = params["cwd"].clone();
                json!({"thread":{"id":PARENT,"status":{"type":"idle"}},"model":"gpt-6.2-sol",
                    "reasoningEffort":"high","serviceTier":"fast"})
            }
            "thread/read" => {
                assert_eq!(params, &json!({"threadId":PARENT,"includeTurns":false}));
                if let Some(delayed) = self.delayed.take() {
                    emit(delayed);
                }
                json!({"thread":{"id":PARENT,"model":"gpt-6.2-sol","reasoningEffort":"high","modelProvider":"fixture-provider","cwd":self.cwd}})
            }
            "thread/fork" => {
                self.fork(params, &request["id"], log);
                return;
            }
            "turn/start" if params["threadId"] == PARENT => self.start_parent(params),
            "turn/steer" if params["threadId"] == "side-1" => {
                assert_eq!(params["expectedTurnId"], "side-turn-6");
                assert_eq!(
                    params["input"],
                    json!([{"type":"text","text":"only this side","text_elements":[]}])
                );
                json!({"turnId":"side-turn-6"})
            }
            "turn/steer" => self.advance_parent(params),
            "thread/settings/update" => Self::update_settings(params),
            "turn/start" => {
                self.ask(params, &request["id"]);
                return;
            }
            "turn/interrupt" if params["turnId"] == "side-turn-6" => {
                assert_eq!(params["threadId"], "side-1");
                emit(json!({"id":request["id"],"result":{}}));
                notify(
                    "turn/completed",
                    json!({"threadId":"side-1","turn":{"id":"side-turn-6","status":"interrupted"}}),
                );
                return;
            }
            "turn/interrupt" => Self::interrupt(params),
            "thread/unsubscribe" => Self::unsubscribe(params),
            method => panic!("Unexpected side chat fixture method {method}"),
        };
        emit(json!({"id":request["id"],"result":result}));
    }
    fn models() -> Value {
        json!({"data":[{"id":"gpt-6.2-sol","model":"gpt-6.2-sol","isDefault":true,
                "supportedReasoningEfforts":[{"reasoningEffort":"low"},{"reasoningEffort":"high"},{"reasoningEffort":"max"}],"defaultReasoningEffort":"high",
                "serviceTiers":[{"id":"priority","name":"Fast"}]}]})
    }
    fn fork(&mut self, params: &Value, id: &Value, log: &mut std::fs::File) {
        self.forks += 1;
        assert_eq!(params["threadId"], PARENT);
        assert_eq!(params["ephemeral"], true);
        assert_eq!(params["excludeTurns"], true);
        assert_eq!(params["approvalPolicy"], "never");
        assert_eq!(params["sandbox"], "read-only");
        assert_eq!(params["config"]["features"]["shell_tool"], false);
        assert_eq!(params["config"]["features"]["view_image"], false);
        assert_eq!(params["config"]["agents"]["enabled"], false);
        assert_eq!(params["config"]["thread_unload_delay_secs"], 0);
        assert_eq!(params["config"]["model_reasoning_effort"], "high");
        assert_eq!(params["modelProvider"], "fixture-provider");
        if self.forks == 1 {
            assert!(self.parent_running);
            assert!(params.get("lastTurnId").is_none());
            assert_eq!(params["serviceTier"], "priority");
        } else {
            assert!(self.parent_completed);
            assert_eq!(params["lastTurnId"], TURN);
            assert_eq!(params["serviceTier"], "default");
        }
        let forks = self.forks;
        let request_id = id;
        let id = format!("side-{forks}");
        let thread = json!({"id":id,"ephemeral":true,"forkedFromId":PARENT,"path":null,"status":{"type":"idle"}});
        notify("thread/started", json!({"thread": thread}));
        let reply = json!({"thread":thread,"model":"gpt-6.2-sol","modelProvider":"fixture-provider",
                    "reasoningEffort":"high","approvalPolicy":"never",
                    "serviceTier":if forks == 1 {json!("fast")} else {Value::Null},
                    "sandbox":{"type":if forks == 3 {"dangerFullAccess"} else {"readOnly"},"networkAccess":false}});
        if forks == 2 {
            self.delayed = Some(json!({"id":request_id, "result":reply}));
            writeln!(log, "{}", json!({"event":"holdFork"})).unwrap();
            return;
        }
        emit(json!({"id":request_id,"result":reply}));
    }
    fn start_parent(&mut self, params: &Value) -> Value {
        assert!(!self.parent_running && !self.parent_completed);
        assert_eq!(params["input"][0]["text"], "main first question");
        self.parent_running = true;
        notify(
            "turn/started",
            json!({"threadId":PARENT,"turn":{"id":TURN}}),
        );
        notify(
            "item/completed",
            json!({"threadId":PARENT,"turnId":TURN,
                    "item":{"type":"userMessage","id":"native-user","content":params["input"]}}),
        );
        notify(
            "item/agentMessage/delta",
            json!({"threadId":PARENT,"turnId":TURN,
                    "itemId":"native-answer","delta":"live parent prefix"}),
        );
        // The already-running parent keeps Fast. Future parent turns use Standard.
        notify(
            "thread/settings/updated",
            json!({"threadId":PARENT, "threadSettings":{
                "model":"gpt-6.2-sol","effort":"high","serviceTier":null,
            }}),
        );
        json!({"turn":{"id":TURN,"status":"inProgress"}})
    }
    fn advance_parent(&mut self, params: &Value) -> Value {
        assert!(self.parent_running);
        assert_eq!(params["threadId"], PARENT);
        assert_eq!(params["input"][0]["text"], "advance parent");
        notify(
            "thread/settings/updated",
            json!({"threadId":PARENT,"threadSettings":{
                "model":"gpt-6.2-sol","effort":"high","serviceTier":"priority",
            }}),
        );
        notify(
            "item/completed",
            json!({"threadId":PARENT,"turnId":TURN,
                    "item":{"type":"agentMessage","id":"native-answer","text":"live parent prefix then parent final suffix"}}),
        );
        notify(
            "turn/completed",
            json!({"threadId":PARENT,"turn":{"id":TURN,"status":"completed"}}),
        );
        self.parent_running = false;
        self.parent_completed = true;
        json!({"turnId":TURN})
    }
    fn update_settings(params: &Value) -> Value {
        assert_eq!(params, &json!({"threadId":PARENT,"serviceTier":"default"}));
        notify(
            "thread/settings/updated",
            json!({"threadId":PARENT,"threadSettings":{
                "model":"gpt-6.2-sol","effort":"high","serviceTier":null,
            }}),
        );
        json!({})
    }
    fn ask(&mut self, params: &Value, id: &Value) {
        let child = params["threadId"].as_str().unwrap();
        assert!(matches!(child, "side-1" | "side-4"));
        assert_eq!(params["approvalPolicy"], "never");
        assert_eq!(
            params["sandboxPolicy"],
            json!({"type":"readOnly","networkAccess":false})
        );
        assert_eq!(params["model"], "gpt-6.2-sol");
        let question = params["input"].as_array().unwrap().last().unwrap()["text"]
            .as_str()
            .unwrap();
        let (effort, tier) = match question {
            "side live follow-up" => ("low", "default"),
            "side fixed follow-up" => ("max", "priority"),
            _ if child == "side-1" => ("high", "priority"),
            _ => ("high", "default"),
        };
        assert_eq!(params["effort"], effort);
        assert_eq!(params["serviceTier"], tier);
        notify(
            "thread/settings/updated",
            json!({"threadId":child,
                    "threadSettings":{"model":"gpt-6.2-sol","effort":effort,"serviceTier":tier}}),
        );
        if question == "reject safely" {
            emit(
                json!({"id":id,"error":{"code":-32602,"message":"Fixture rejected before starting"}}),
            );
            return;
        }
        self.side_turns += 1;
        if question == "use a host tool" {
            self.call_host_tool(child, id);
            return;
        }
        let turn = Self::answer(self.side_turns, child, question);
        // A completed turn must be delivered even if the start acknowledgement is missing.
        if question == "side fixed follow-up" {
            return;
        }
        emit(json!({"id":id,"result":{"turn":{"id":turn,"status":"inProgress"}}}));
    }
    // Codex reports the dynamic tool item before it asks the host to run the tool.
    fn call_host_tool(&mut self, child: &str, id: &Value) {
        let turn = format!("side-turn-{}", self.side_turns);
        emit(json!({"id":id,"result":{"turn":{"id":turn,"status":"inProgress"}}}));
        notify("turn/started", json!({"threadId":child,"turn":{"id":turn}}));
        notify(
            "item/started",
            json!({"threadId":child,"turnId":turn,"item":{"type":"dynamicToolCall",
                "id":"host-tool","tool":"app_send_file","arguments":{},"status":"inProgress"}}),
        );
        emit(
            json!({"id":"side-tool","method":"item/tool/call","params":{"threadId":child,
            "turnId":turn,"callId":"host-tool","tool":"app_send_file","arguments":{}}}),
        );
        self.tool_turn = Some(turn);
    }
    fn client_reply(&mut self, reply: &Value) {
        if reply["id"] != "side-tool" {
            assert_eq!(
                reply,
                &json!({"id":"side-request","result":{"decision":"decline"}})
            );
            return;
        }
        let turn = self.tool_turn.take().expect("a pending dynamic tool call");
        assert_eq!(reply["result"]["success"], false);
        notify(
            "item/completed",
            json!({"threadId":"side-1","turnId":turn,"item":{"type":"dynamicToolCall",
                "id":"host-tool","tool":"app_send_file","status":"failed"}}),
        );
        notify(
            "item/completed",
            json!({"threadId":"side-1","turnId":turn,"item":{"type":"agentMessage",
                "id":"host-tool-answer","text":"Private answer for use a host tool"}}),
        );
        notify(
            "turn/completed",
            json!({"threadId":"side-1","turn":{"id":turn,"status":"completed"}}),
        );
    }
    fn answer(side_turns: u32, child: &str, question: &str) -> String {
        let turn = format!("side-turn-{side_turns}");
        let item = format!("side-answer-{side_turns}");
        notify("turn/started", json!({"threadId":child,"turn":{"id":turn}}));
        if side_turns == 1 {
            // Resource discovery is reported even with all configured MCP servers disabled.
            // The next questions must still use this same ephemeral thread.
            for (method, status) in [
                ("item/started", "inProgress"),
                ("item/completed", "completed"),
            ] {
                notify(
                    method,
                    json!({"threadId":child,"turnId":turn,"item":{
                        "type":"mcpToolCall","id":"discovery","server":"codex",
                        "tool":"list_mcp_resources","status":status
                    }}),
                );
            }
            emit(
                json!({"id":"side-request","method":"item/commandExecution/requestApproval",
                        "params":{"threadId":"side-1","turnId":turn,"itemId":"approval"}}),
            );
            notify(
                "account/rateLimits/updated",
                json!({"threadId":"side-1","rateLimits":{"primary":{"usedPercent":95}}}),
            );
            notify(
                "thread/tokenUsage/updated",
                json!({"threadId":"side-1","turnId":turn,
                        "tokenUsage":{"total":{"inputTokens":900000}}}),
            );
        }
        if !matches!(
            question,
            "keep side active" | "control side" | "disconnect while asking"
        ) {
            notify(
                "item/agentMessage/delta",
                json!({"threadId":"side-1","turnId":turn,
                        "itemId":item,"delta":"Private delta"}),
            );
            notify(
                "item/completed",
                json!({"threadId":"side-1","turnId":turn,
                        "item":{"type":"agentMessage","id":item,"text":format!("Private answer for {question}")}}),
            );
            notify(
                "turn/completed",
                json!({"threadId":"side-1","turn":{"id":turn,"status":"completed"}}),
            );
        }
        turn
    }
    fn interrupt(params: &Value) -> Value {
        match params["threadId"].as_str() {
            Some("side-1") => assert_eq!(params["turnId"], "side-turn-7"),
            Some("side-4") => assert_eq!(params["turnId"], "side-turn-8"),
            _ => panic!("unexpected interrupt {params}"),
        }
        json!({})
    }
    fn unsubscribe(params: &Value) -> Value {
        assert!(
            params["threadId"].as_str().unwrap().starts_with("side-")
                || params["threadId"] == PARENT
        );
        notify("thread/closed", json!({"threadId":params["threadId"]}));
        json!({"status":"unsubscribed"})
    }
}
