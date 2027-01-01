use super::*;

#[path = "runtime/prompts.rs"]
mod prompts;
struct Runtime<'a> {
    scenario: &'a str,
    authenticated: bool,
    session_count: usize,
    load_count: usize,
    prompt_id: Value,
    expected_session: Value,
    permission: bool,
    dynamic: (String, String),
    agy_model: String,
    agy_mode: String,
    config: Value,
}
pub(super) fn fake(scenario: &str) {
    if scenario == "startup-failure" {
        eprintln!("duplicate --process-model");
        eprintln!("failed before initialize");
        std::process::exit(71);
    }
    if scenario == "env" {
        assert_eq!(
            env::var("ARCO_FAKE_ACP_VALUE").as_deref(),
            Ok("synthetic secret")
        );
    }
    let config = json!([{ "id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "cheap", "options": [{ "group":"fast", "name":"Fast", "options":[{"value":"cheap","name":"Cheap"},{"value":"other","name":"Other"}] }] }]);
    let mut runtime = Runtime {
        scenario,
        config,
        authenticated: false,
        session_count: 0,
        load_count: 0,
        prompt_id: Value::Null,
        expected_session: Value::Null,
        permission: false,
        dynamic: ("auto".to_owned(), "medium".to_owned()),
        agy_model: "cheap".to_owned(),
        agy_mode: "auto".to_owned(),
    };
    if scenario == "magpie" {
        runtime.config = json!([{"id":"mode","category":"mode","type":"select","name":"Permissions",
            "currentValue":"auto","options":[{"value":"auto","name":"Ask every time"},
            {"value":"full-access","name":"Full Access"}]}]);
    }
    for line in io::stdin().lock().lines() {
        let message: Value = serde_json::from_str(&line.unwrap()).unwrap();
        runtime.dispatch(&message);
    }
}
fn agy_config(model: &str, mode: &str) -> Value {
    json!([
        {
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": model,
            "options": [{"value": "cheap", "name": "Cheap"}, {"value": "other", "name": "Other"}]
        },
        {
            "id": "mode",
            "name": "Mode",
            "category": "mode",
            "type": "select",
            "currentValue": mode,
            "options": [
                {"value": "default", "name": "Default"},
                {"value": "accept-edits", "name": "Accept edits"},
                {"value": "auto", "name": "Auto"},
                {"value": "plan", "name": "Plan"}
            ]
        }
    ])
}
fn dynamic_config(model: &str, effort: &str) -> Value {
    let mut opts = vec![json!({
        "id": "model",
        "name": "Model",
        "category": "model",
        "type": "select",
        "currentValue": model,
        "options": [{"value": "auto", "name": "Auto"}, {"value": "pro", "name": "Pro"}]
    })];
    if model == "pro" {
        opts.push(json!({
                "id": "effortLevel",
                "name": "Effort",
                "category": "thought_level",
                "type": "select",
                "currentValue": effort,
                "options": [{"value": "low", "name": "Low"}, {"value": "medium", "name": "Medium"}, {"value": "high", "name": "High"}]
            }));
    }
    Value::Array(opts)
}
impl Runtime<'_> {
    fn dispatch(&mut self, message: &Value) {
        let id = &message["id"];
        let params = &message["params"];
        assert_eq!(message["jsonrpc"], "2.0");
        if matches!(
            self.scenario,
            "devin-locked" | "devin-legacy-lock" | "devin-load-error"
        ) {
            assert!(matches!(
                message["method"].as_str(),
                Some("initialize" | "session/load" | "session/resume")
            ));
        }
        let result = match message["method"].as_str() {
            Some("initialize") => self.initialize(params),
            Some("session/options") if self.scenario == "magpie" => {
                assert!(params["cwd"].is_string());
                assert_eq!(self.session_count, 0);
                let models: Vec<_> = ["opus", "sonnet", "fable", "other"]
                    .into_iter()
                    .map(|name| json!({"value":name,"name":name}))
                    .collect();
                json!({"configOptions":[{"id":"model","name":"Model","category":"model",
                    "type":"select","currentValue":"opus","options":models}]})
            }
            Some("session/options") if self.scenario == "dario-options" => {
                assert!(params["cwd"].is_string());
                assert_eq!(self.session_count, 0);
                json!({"configOptions":self.config, "modes":{"currentModeId":"default","availableModes":[{"id":"default","name":"Manual"},{"id":"plan","name":"Plan"}]}})
            }
            Some("_kiro/permissions/presets/list") if self.scenario == "kiro-native-options" => {
                assert!(params["cwd"].is_string());
                json!({"presets": [{"id": "allow-all", "name": "Allow all"}]})
            }
            Some("authenticate") => {
                assert_eq!(
                    params,
                    &json!({"methodId": if self.scenario == "devin" { "devin-browser" } else { "test" }})
                );
                self.authenticated = true;
                if self.scenario == "handshake-version" {
                    json!({"_meta":{"antigravity":{"tier":{"name":"Google AI Ultra","id":"g1-ultra-tier"}}}})
                } else {
                    json!({})
                }
            }
            Some("session/new")
                if matches!(self.scenario, "auth" | "devin") && !self.authenticated =>
            {
                output(
                    json!({"id":id,"error":{"code":-32000,"message":"Authentication required"}}),
                );
                return;
            }
            Some("session/new") => self.new_session(params),
            Some("session/list") => return self.list(params, id),
            Some("session/load" | "session/resume") => return self.load(message, params, id),
            Some("session/set_config_option") => self.set_option(params),
            Some("session/close" | "session/delete") => {
                assert_eq!(params.as_object().unwrap().len(), 1);
                assert!(params["sessionId"].is_string());
                json!({})
            }
            Some("session/prompt") => return self.prompt(params, id),
            Some("session/cancel") => return self.cancel(id, params),
            Some("_session/steer") if self.scenario == "kiro-native-options" => self.steer(params),
            None => return self.interaction_response(id, message),
            _ => panic!("unexpected outgoing ACP envelope {message}"),
        };
        output(json!({"id":id,"result":result}));
    }
    fn initialize(&self, params: &Value) -> Value {
        assert_eq!(
            params,
            &json!({
                "protocolVersion": 1,
                "clientCapabilities": { "fs": {"readTextFile":false,"writeTextFile":false}, "terminal":false, "auth":{"terminal":true}, "elicitation":{"form":{}} },
                "clientInfo": {"name":"arco","version":env!("CARGO_PKG_VERSION")}
            })
        );
        let method = if self.scenario == "devin" {
            "devin-browser"
        } else {
            "test"
        };
        let mut result = json!({ "protocolVersion":1, "agentCapabilities":{"loadSession":true, "sessionCapabilities":{"list":{},"close":{},"delete":{},"resume":{}}, "promptCapabilities":{"image":true}}, "authMethods":[{"id":method,"name":"Test"}], "_meta":{"ignored":true} });
        if matches!(self.scenario, "dario-options" | "magpie") {
            result["agentCapabilities"]["sessionCapabilities"]["options"] = json!({});
        }
        if self.scenario == "magpie-steering" {
            result["agentCapabilities"]["promptCapabilities"]["midTurnInput"] = json!(true);
        }
        if self.scenario == "magpie-history" {
            result["agentCapabilities"]["sessionCapabilities"]["_meta"] =
                json!({"arco.dev/historyEdit":true});
        }
        if self.scenario == "child-tools" {
            result["agentCapabilities"]["mcpCapabilities"] = json!({"http": true});
        }
        if self.scenario == "handshake-version" {
            result["agentInfo"] = json!({"name":"agy", "version":"1.5.30"});
            result["_meta"]["antigravity"] =
                json!({"tier":{"name":"Google AI Pro","id":"g1-pro-tier"}});
        }
        if self.scenario == "kiro-native-options" {
            result["agentCapabilities"]["_meta"] = json!({
                "kiro": {"extensionMethods": ["_kiro/permissions/presets/list"]}
            });
            result["agentCapabilities"]["sessionCapabilities"]
                .as_object_mut()
                .unwrap()
                .remove("resume");
        }
        result
    }
    fn new_session(&mut self, params: &Value) -> Value {
        if self.scenario == "kiro-native-options" && self.session_count > 0 {
            assert_eq!(
                params["_meta"],
                json!({"kiro": {"policyPreset": ["allow-all"]}})
            );
        } else {
            assert_eq!(params.as_object().unwrap().len(), 2);
        }
        assert!(params["cwd"].as_str().is_some());
        let mut servers = json!([]);
        if self.scenario == "child-tools" && self.session_count == 1 {
            let grant = format!("Bearer {TOKEN}");
            servers = json!([{"type":"http","name":"arco-computer","url":"http://127.0.0.1:4777/api/computer-tools",
                "headers":[{"name":"Authorization","value":"Bearer acp-fixture"}]},
                {"type":"http","name":"arco","url":TOOLS,
                "headers":[{"name":"Authorization","value":grant}]}]);
        }
        assert_eq!(params["mcpServers"], servers);
        self.session_count += 1;
        let session = json!(format!("new-{}", self.session_count));
        for _ in 0..300 {
            update(&session, json!({"sessionUpdate":"unknown_update"}));
        }
        update(
            &session,
            json!({"sessionUpdate":"available_commands_update","availableCommands":[{"name":"help","input":{"hint":"topic"}}]}),
        );
        if self.scenario == "startup-banner" {
            chunk(
                &session,
                "agent_message_chunk",
                "pi v1.7.0\n---\n\n## Skills\n- demo-skill\n",
            );
        }
        if self.scenario == "dynamic-options" {
            self.dynamic = ("auto".to_owned(), "medium".to_owned());
            json!({"sessionId":session,"configOptions":dynamic_config(&self.dynamic.0, &self.dynamic.1)})
        } else if self.scenario == "antigravity-turbo" {
            self.agy_model = "cheap".to_owned();
            self.agy_mode = "auto".to_owned();
            json!({"sessionId":session,"configOptions":agy_config(&self.agy_model, &self.agy_mode)})
        } else {
            json!({"sessionId":session,"configOptions":self.config})
        }
    }
    fn list(&self, params: &Value, id: &Value) {
        if self.scenario == "devin-list-error" {
            output(json!({"id":id,"error":{"code":-32603,"message":"Failed to list sessions"}}));
            return;
        }
        assert!(params.as_object().is_some());
        let cwd = env::current_dir().unwrap();
        let session = if self.scenario == "kiro-history" {
            "sess_fixture"
        } else {
            "stored"
        };
        let result = json!({"sessions":[{"sessionId":session,"cwd":cwd,"title":"Saved","updatedAt":"2026-11-23T00:00:00.250Z"}]});
        output(json!({"id":id,"result":result}));
    }
    fn load(&mut self, message: &Value, params: &Value, id: &Value) {
        if matches!(
            self.scenario,
            "devin-locked" | "devin-legacy-lock" | "devin-load-error"
        ) {
            self.load_error(params, id);
            return;
        }
        if self.scenario == "devin" && !self.authenticated {
            output(json!({"id":id,"error":{"code":-32000,"message":"Authentication required"}}));
            return;
        }
        if self.scenario == "kiro-native-options" {
            self.load_count += 1;
            if self.load_count == 2 {
                assert_eq!(
                    params["_meta"],
                    json!({"kiro": {"policyPreset": ["allow-all"]}})
                );
            } else {
                assert_eq!(params.as_object().unwrap().len(), 3);
            }
        } else {
            assert_eq!(params.as_object().unwrap().len(), 3);
        }
        let session = if self.scenario == "kiro-history" {
            "sess_fixture"
        } else {
            "stored"
        };
        assert_eq!(params["sessionId"], session);
        assert_eq!(params["mcpServers"], json!([]));
        if message["method"] == "session/load" {
            self.replay(id, params);
            return;
        }
        output(json!({"id":id,"result":{"configOptions":self.config}}));
    }
    fn replay(&self, id: &Value, params: &Value) {
        if self.scenario == "magpie-interrupted" {
            let session = &params["sessionId"];
            for reason in ["cancelled", "error"] {
                chunk(session, "user_message_chunk", "request");
                chunk(session, "agent_message_chunk", "partial response");
                update(
                    session,
                    json!({
                        "sessionUpdate":"agent_message_chunk",
                        "content":{"type":"text","text":"interrupted"},
                        "_meta":{"arco.dev/stopReason":reason}
                    }),
                );
            }
            chunk(session, "user_message_chunk", "next");
            chunk(
                session,
                "agent_message_chunk",
                "[cancelled] as ordinary model text",
            );
        } else if self.scenario == "magpie-history" {
            let session = &params["sessionId"];
            for turn in ["first", "second"] {
                let user = json!([turn, "user"].join(":"));
                for value in [
                    json!({"sessionUpdate":"session_info_update",
                        "_meta":{"arco.dev/history":{"turnId":turn}}}),
                    json!({"sessionUpdate":"user_message_chunk","messageId":user,
                        "content":{"type":"text","text":"request"},
                        "_meta":{"arco.dev/history":{"userId":user}}}),
                    json!({"sessionUpdate":"tool_call","toolCallId":"call_0",
                        "title":turn,"status":"pending"}),
                    json!({"sessionUpdate":"tool_call_update","toolCallId":"call_0",
                        "status":"completed"}),
                    json!({"sessionUpdate":"session_info_update",
                        "_meta":{"arco.dev/history":{"stopReason":"end_turn"}}}),
                ] {
                    update(session, value);
                }
            }
        } else if self.scenario == "replay-boundaries" {
            for line in include_str!("../fixtures/acp_replay.jsonl").lines() {
                output(serde_json::from_str(line).unwrap());
            }
            for _ in 0..2 {
                update(
                    &params["sessionId"],
                    json!({"sessionUpdate":"fixture_future_update","content":{"text":"excluded from diagnostics"}}),
                );
            }
        } else {
            chunk(&params["sessionId"], "user_message_chunk", "old prompt");
            if self.scenario == "devin" {
                interleaved_devin_chunks(&params["sessionId"]);
            } else {
                chunk(&params["sessionId"], "agent_message_chunk", "old ");
                chunk(&params["sessionId"], "agent_message_chunk", "answer");
            }
        }
        output(json!({"id":id,"result":{"configOptions":self.config}}));
        chunk(
            &params["sessionId"],
            "agent_message_chunk",
            "after load response",
        );
    }
    fn load_error(&self, params: &Value, id: &Value) {
        assert_eq!(params["sessionId"], "stored");
        let (code, message, data) = match self.scenario {
            "devin-locked" => (
                -32015,
                "Session is already open in another process",
                json!({
                    "cognition.ai/errorKind": "session_locked",
                    "cognition.ai/retryable": true
                }),
            ),
            "devin-legacy-lock" => (
                -32603,
                "Internal error",
                json!(
                    "session initialization failed: Failed to lock session 'stored': Access is denied. (os error 5)"
                ),
            ),
            _ => (
                -32603,
                "Internal error",
                json!("session initialization failed"),
            ),
        };
        output(json!({"id":id,"error":{
            "code":code,
            "message":message,
            "data":data
        }}));
    }
    fn set_option(&mut self, params: &Value) -> Value {
        if self.scenario == "magpie" {
            assert_eq!(params["configId"], "mode");
            assert_eq!(params["value"], "full-access");
            let session = &params["sessionId"];
            update(
                session,
                json!({"sessionUpdate":"session_info_update","_meta":{
                "arco.dev/permissionResolution":{"requestId":"wire-42","approved":true}}}),
            );
            update(
                session,
                json!({"sessionUpdate":"tool_call_update","toolCallId":"interaction_42","status":"completed"}),
            );
            update(
                session,
                json!({"sessionUpdate":"tool_call","toolCallId":"picture","title":"read_file","kind":"read","status":"pending"}),
            );
            update(
                session,
                json!({"sessionUpdate":"tool_call_update","toolCallId":"picture",
                "status":"completed","content":[{"type":"content","content":{"type":"image",
                "mimeType":"image/png","data":PNG}}]}),
            );
            output(json!({"id":self.prompt_id,"result":{"stopReason":"end_turn"}}));
            let mut config = self.config.clone();
            config[0]["currentValue"] = params["value"].clone();
            return json!({"configOptions":config});
        }
        if self.scenario == "antigravity-turbo" {
            match params["configId"].as_str() {
                Some("model") => self.agy_model = params["value"].as_str().unwrap().to_owned(),
                Some("mode") => {
                    let value = params["value"].as_str().unwrap();
                    assert_ne!(value, "turbo");
                    self.agy_mode = value.to_owned();
                }
                other => panic!("unexpected configId: {other:?}"),
            }
            json!({"configOptions": agy_config(&self.agy_model, &self.agy_mode)})
        } else if self.scenario == "dynamic-options" {
            match params["configId"].as_str() {
                Some("model") => {
                    self.dynamic.0 = params["value"].as_str().unwrap().to_owned();
                    self.dynamic.1 = "medium".to_owned();
                }
                Some("effortLevel") => {
                    assert_eq!(self.dynamic.0, "pro");
                    self.dynamic.1 = params["value"].as_str().unwrap().to_owned();
                }
                other => panic!("unexpected configId: {other:?}"),
            }
            json!({"configOptions": dynamic_config(&self.dynamic.0, &self.dynamic.1)})
        } else {
            assert_eq!(params["configId"], "model");
            let mut config = self.config.clone();
            config[0]["currentValue"] = params["value"].clone();
            json!({"configOptions":config})
        }
    }
    fn cancel(&self, id: &Value, params: &Value) {
        assert!(id.is_null());
        assert_eq!(params, &json!({"sessionId":self.expected_session}));
        if self.scenario == "cancel-timeout" {
            return;
        }
        if self.scenario == "kiro-native-options" {
            update(
                &self.expected_session,
                json!({"sessionUpdate": "session_info_update",
                        "_meta": {"kiro": {"kind": "steering_cleared", "messageIds": ["cleared"]}}}),
            );
        }
        output(json!({"id":self.prompt_id,"result":{"stopReason":"cancelled"}}));
    }
    fn steer(&self, params: &Value) -> Value {
        assert_eq!(params["sessionId"], self.expected_session);
        let native_id = match params["message"].as_str() {
            Some(PROMPT) => {
                update(
                    &self.expected_session,
                    json!({"sessionUpdate": "session_info_update",
                            "_meta": {"kiro": {"kind": "steering_injected", "messageId": "delivered"}}}),
                );
                "delivered"
            }
            Some("Cancel this steering") => "cleared",
            other => panic!("Unexpected steering message {other:?}"),
        };
        json!({"queued": true, "messageId": native_id})
    }
    fn interaction_response(&mut self, id: &Value, message: &Value) {
        match () {
            _ if id == "unknown" => {
                assert_eq!(message["error"]["code"], -32601);
            }
            _ if id == "permission" => {
                assert_eq!(
                    message["result"],
                    json!({"outcome":{"outcome":"selected","optionId":"once"}})
                );
                self.permission = true;
                update(
                    &self.expected_session,
                    json!({"sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"in_progress"}),
                );
                output(
                    json!({"id":17,"method":"elicitation/create","params":{"sessionId":self.expected_session,"toolCallId":"tool-1","mode":"form","message":"Confirm","requestedSchema":{"type":"object","required":["confirm"],"properties":{"confirm":{"type":"boolean"}}}}}),
                );
            }
            _ if id == 17 && self.permission => {
                assert_eq!(
                    message["result"],
                    json!({"action":"accept","content":{"confirm":true}})
                );
                update(
                    &self.expected_session,
                    json!({"sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"completed","rawOutput":{"ok":true}}),
                );
                output(json!({"id":self.prompt_id,"result":{"stopReason":"end_turn"}}));
            }
            _ if id == "own" || id == "claude" => {
                assert_eq!(message["result"]["outcome"]["optionId"], "once");
                let (next, server) = match id == "own" {
                    true => ("claude", "arco"),
                    false => ("other", "other"),
                };
                prompts::ask_for_tool(&self.expected_session, next, server);
            }
            _ if id == "other" => {
                assert_eq!(message["result"]["outcome"]["optionId"], "no");
                output(json!({"id":self.prompt_id,"result":{"stopReason":"end_turn"}}));
            }
            _ if id == "agy-perm-1" || id == "agy-perm-2" => {
                assert_eq!(
                    message["result"],
                    json!({"outcome":{"outcome":"selected","optionId":"allow"}})
                );
                output(json!({"id":self.prompt_id,"result":{"stopReason":"end_turn"}}));
            }
            _ if id == "agy-question-1" => {
                assert_eq!(
                    message["result"],
                    json!({"outcome":{"outcome":"selected","optionId":"b"}})
                );
                output(json!({"id":self.prompt_id,"result":{"stopReason":"end_turn"}}));
            }
            _ if id == "agy-elicit-1" => {
                assert_eq!(
                    message["result"],
                    json!({"action":"accept","content":{"confirm":true}})
                );
                output(json!({"id":self.prompt_id,"result":{"stopReason":"end_turn"}}));
            }
            _ => panic!("unexpected outgoing ACP envelope {message}"),
        }
    }
}
