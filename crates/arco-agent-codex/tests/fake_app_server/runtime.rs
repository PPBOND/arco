use super::*;

/// The title of a thread that was opened with Arco's tool server, and nothing without it.
fn with_tools(params: &Value, title: &str) -> Value {
    let Some(config) = params.get("config") else {
        return Value::Null;
    };
    let server = tool_server();
    let entry = json!({
        "url": server.url,
        "http_headers": {"Authorization": server.authorization()},
        "default_tools_approval_mode": "approve",
    });
    assert_eq!(config, &json!({"mcp_servers.arco": entry}));
    title.into()
}

pub(super) fn app_server() {
    let args: Vec<_> = env::args().skip(2).collect();
    for key in [
        "features.computer_use",
        "features.browser_use",
        "plugins.computer-use@openai-bundled.enabled",
        "plugins.unified-computer-use@openai-bundled.enabled",
        "plugins.browser@openai-bundled.enabled",
        "plugins.chrome@openai-bundled.enabled",
    ] {
        let value = format!("{key}=false");
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "-c" && pair[1] == value),
            "{key}"
        );
    }
    let scenario = args.into_iter().next().filter(|arg| arg != "-c");
    if scenario.as_deref() == Some("side-chat-lifecycle") {
        super::side_chat::fake();
        return;
    }
    if scenario.as_deref() == Some("settings") {
        super::settings::fake();
        return;
    }
    let mut output = io::stdout().lock();
    let send = |message: Value| {
        writeln!(output, "{message}").unwrap();
        output.flush().unwrap();
    };
    let first_catalog = (scenario.as_deref() == Some("warm-parallel")).then(Vec::new);
    let mut runtime = Server {
        scenario,
        send,
        started: 0,
        limit_reads: 0,
        initialized: false,
        saved_archived: true,
        saved_resume_refused: false,
        cwd: Value::Null,
        first_catalog,
        model_lists: 0,
        cancelled_approvals: 0,
        logins: Vec::new(),
    };
    for line in io::stdin().lock().lines() {
        let message: Value = serde_json::from_str(&line.unwrap()).unwrap();
        if !runtime.dispatch(&message) {
            break;
        }
    }
}

#[path = "runtime/turn.rs"]
mod turn;
struct Server<F> {
    scenario: Option<String>,
    send: F,
    started: usize,
    limit_reads: usize,
    initialized: bool,
    saved_archived: bool,
    saved_resume_refused: bool,
    cwd: Value,
    first_catalog: Option<Vec<Value>>,
    model_lists: usize,
    cancelled_approvals: usize,
    /// What happened to the sign-ins, in order.
    logins: Vec<String>,
}

impl<F: FnMut(Value)> Server<F> {
    fn dispatch(&mut self, message: &Value) -> bool {
        assert!(message.get("jsonrpc").is_none());
        let method = message["method"].as_str().unwrap_or_default();
        let params = &message["params"];
        if method == "initialized" {
            self.initialized = true;
            return true;
        }
        if message["id"] == "server-command" {
            assert_eq!(self.cancelled_approvals, 2);
            self.command_reply(message);
            return true;
        }
        if message["id"] == "child-asks" {
            assert_eq!(message["result"], json!({"decision":"accept"}));
            return true;
        }
        if matches!(
            message["id"].as_str(),
            Some("empty-decisions" | "unknown-decisions")
        ) {
            assert_eq!(message["result"], json!({"decision":"cancel"}));
            self.cancelled_approvals += 1;
            return true;
        }
        assert!(self.initialized || method == "initialize");
        if self.scenario.as_deref() == Some("warm-parallel") {
            assert!(!method.starts_with("thread/") && !method.starts_with("turn/"));
        }
        if self.scenario.as_deref() == Some("host-child")
            && self.host_child(message, method, params)
        {
            return true;
        }
        let result = match method {
            "account/rateLimits/read" => {
                self.rate_limits(message);
                return true;
            }
            method if method.starts_with("account/log") => {
                self.login(message, method, params);
                return true;
            }
            "thread/start" => self.start_thread(params),
            "turn/start" if self.recovering() => {
                self.recover(message, params);
                return true;
            }
            "thread/turns/list" if self.recovering() => self.probe(params),
            "thread/items/list" if self.recovering() => {
                assert_eq!(params["turnId"], "running");
                json!({"data":[{"item":{"type":"agentMessage","id":"recovered","text":"final answer"}}]})
            }
            "turn/start" if params["threadId"] == "thread-1" => self.first_turn(params),
            "turn/start" if params["threadId"] == "thread-2" => {
                self.other_turn(message);
                return true;
            }
            "turn/start" => Self::additional_turn(params),
            "turn/steer" if self.scenario.as_deref() == Some("child-activity") => {
                assert_eq!(params["threadId"], "allowed");
                assert_eq!(params["expectedTurnId"], "native-turn");
                assert_eq!(params["input"][0]["text"], "direct follow-up");
                json!({"turnId":"native-turn"})
            }
            "turn/steer" if params["input"][0]["text"] == "too late" => {
                (self.send)(json!({"id": message["id"], "error":
                    {"code": -32600, "message": "no active turn to steer"}}));
                return true;
            }
            "turn/steer" => Self::steer(params),
            "thread/inject_items" => {
                let path = led_child(params).unwrap();
                let (above, _) = path.rsplit_once('/').unwrap();
                let [item] = params["items"].as_array().unwrap().as_slice() else {
                    panic!("one message at a time")
                };
                assert_eq!(item["type"], "agent_message");
                assert_eq!(item["author"], above);
                assert_eq!(item["recipient"], path);
                assert_eq!(
                    item["content"],
                    json!([{"type":"input_text","text":"Also check\n\nthe README."}])
                );
                json!({})
            }
            "turn/interrupt" if led_child(params).is_some() => {
                assert_eq!(params["turnId"], "");
                json!({})
            }
            "turn/interrupt" if params["threadId"] == "busy" => {
                assert_eq!(params["turnId"], "more");
                json!({})
            }
            "turn/interrupt" => self.interrupt(params),
            "thread/list" => Self::threads(params),
            "thread/turns/list" | "thread/items/list" => Self::history(method, params),
            "thread/resume" if self.scenario.as_deref() == Some("child-activity") => {
                match params["threadId"].as_str().unwrap() {
                    "parent" => {
                        json!({"thread":{"id":"parent","status":{"type":"idle"}},"model":"fixture"})
                    }
                    id @ ("worker" | "allowed") => {
                        json!({"thread":{"id":id,"parentThreadId":"parent","canAcceptDirectInput":id=="allowed","name":"reviewer","preview":"Later follow-up",
                        "source":{"subagent":{"thread_spawn":{"agent_path":"/root/drive_relay","agent_role":"reviewer"}}},
                        "status":{"type":"active","activeFlags":[]},"turns":[{"id":"native-turn","status":"inProgress"}]},"model":"fixture"})
                    }
                    _ => panic!("Wrong thread"),
                }
            }
            "thread/read" if self.scenario.as_deref() == Some("child-activity") => {
                assert_eq!(params["includeTurns"], false);
                if let Some(work) = child_work(params) {
                    work.into_iter().for_each(&mut self.send);
                    json!({"thread":{"id":params["threadId"]}})
                } else if params["threadId"] == "changing" {
                    for (method, id, status) in [
                        ("turn/completed", "work", "completed"),
                        ("turn/started", "next", "inProgress"),
                    ] {
                        (self.send)(event(
                            method,
                            json!({"threadId":"changing","turn":{"id":id,"status":status}}),
                        ));
                    }
                    json!({"thread":{"id":"changing","parentThreadId":"parent","status":{"type":"active"}}})
                } else if matches!(params["threadId"].as_str(), Some("busy" | "fresh")) {
                    // Codex answered this before the first turn of the child began.
                    json!({"thread":{"id":params["threadId"],"parentThreadId":"parent",
                        "canAcceptDirectInput":false,"status":{"type":"idle"}}})
                } else if let Some(path) = led_child(params) {
                    let above = if path == "/root/led" { "parent" } else { "led" };
                    json!({"thread":{"id":params["threadId"],"parentThreadId":above,"sessionId":"parent",
                        "canAcceptDirectInput":false,"status":{"type":"active","activeFlags":[]},
                        "source":{"subAgent":{"thread_spawn":{"parent_thread_id":above,"depth":1,
                            "agent_path":path,"agent_nickname":"Ada","agent_role":null}}}}})
                } else if params["threadId"] == "allowed" {
                    json!({"thread":{"id":"allowed","parentThreadId":"parent","canAcceptDirectInput":true,"status":{"type":"active","activeFlags":[]}}})
                } else if params["threadId"] == "other" {
                    json!({"thread":{"id":"other","parentThreadId":"another-parent"}})
                } else {
                    assert_eq!(params["threadId"], "worker");
                    (self.send)(event(
                        "item/completed",
                        json!({"threadId":"parent","turnId":"turn",
                        "item":{"id":"spawn","type":"subAgentActivity","kind":"started",
                                "agentThreadId":"worker","model":"chosen","reasoningEffort":"high"}}),
                    ));
                    for (method, detail) in [
                        ("thread/status/changed", json!({"status":{"type":"active"}})),
                        (
                            "turn/started",
                            json!({"turn":{"id":"task","status":"inProgress"}}),
                        ),
                        ("thread/status/changed", json!({"status":{"type":"idle"}})),
                        (
                            "turn/completed",
                            json!({"turn":{"id":"task","status":"completed"}}),
                        ),
                    ] {
                        let mut params = json!({"threadId":"worker"});
                        let detail = detail.as_object().unwrap().clone();
                        params.as_object_mut().unwrap().extend(detail);
                        (self.send)(event(method, params));
                    }
                    (self.send)(event(
                        "thread/settings/updated",
                        json!({"threadId":"worker","threadSettings":{"model":"next","effort":null}}),
                    ));
                    (self.send)(event(
                        "item/completed",
                        json!({"threadId":"parent","item":{"id":"wake","type":"subAgentActivity","kind":"interacted","agentThreadId":"worker"}}),
                    ));
                    json!({"thread":{"id":"worker","parentThreadId":"parent","canAcceptDirectInput":false,"model":"chosen",
                                     "reasoningEffort":"persistent","status":{"type":"notLoaded"}}})
                }
            }
            "thread/resume" if self.scenario.as_deref() == Some("refresh-live-models") => {
                assert_eq!(params["threadId"], "live-catalog");
                json!({"thread": {"id": "live-catalog", "status": {"type": "idle"}},
                    "model": "fixture", "activePermissionProfile": {"id": ":read-only"},
                    "approvalPolicy": "on-request"})
            }
            "thread/resume" => {
                let Some(reply) = self.resume(message, params) else {
                    return true;
                };
                reply
            }
            "thread/settings/update"
                if self.scenario.as_deref() == Some("refresh-live-models")
                    && params["model"] == "refused-model" =>
            {
                (self.send)(json!({"id":message["id"],"error":{
                    "code":-32602,"message":"Fixture refused the advertised model"
                }}));
                return true;
            }
            "thread/settings/update" => self.settings(params),
            "thread/unarchive" | "thread/delete" | "thread/fork" => {
                self.saved_thread(method, params)
            }
            "thread/unsubscribe" if params["threadId"] == "saved" => return false,
            "thread/unsubscribe" => json!({"status": "unsubscribed"}),
            _ => self.catalog(method, params),
        };
        self.respond(method, message, result);
        true
    }

    fn login(&mut self, message: &Value, method: &str, params: &Value) {
        let kind = params["type"].as_str().unwrap_or_default();
        self.logins.push(match method {
            "account/login/start" => kind.to_owned(),
            "account/login/cancel" => format!("cancel {}", params["loginId"].as_str().unwrap()),
            _ => "logout".to_owned(),
        });
        let result = match (method, kind) {
            ("account/login/start", "chatgptDeviceCode") => {
                json!({"type": kind, "loginId": "fake-login", "userCode": "fake-code",
                    "verificationUrl": "https://example.test/device"})
            }
            ("account/login/start", "chatgpt") => {
                json!({"type": kind, "loginId": "browser", "authUrl": "https://example.test/auth"})
            }
            ("account/logout", _) => {
                let mut order = self.logins.clone();
                order.sort_unstable();
                let expected = [
                    "cancel fake-login",
                    "chatgpt",
                    "chatgpt",
                    "chatgptDeviceCode",
                    "logout",
                ];
                assert_eq!(order, expected);
                json!({})
            }
            _ => json!({"status": "canceled"}),
        };
        (self.send)(json!({"id": message["id"], "result": result}));
        if kind == "chatgpt" {
            let first = self.logins.iter().filter(|login| *login == kind).count() == 1;
            let error = (!first).then_some("This workspace is not allowed");
            (self.send)(event(
                "account/login/completed",
                json!({"loginId": "browser", "success": first, "error": error}),
            ));
        }
    }

    fn host_child(&mut self, message: &Value, method: &str, params: &Value) -> bool {
        let result = match method {
            "thread/start" => {
                let parent = self.started == 0;
                assert_eq!(params.get("dynamicTools").is_some(), parent);
                if parent {
                    let tools = &params["dynamicTools"];
                    for (at, name) in arco_proto::CHILD_TOOLS.iter().enumerate() {
                        assert_eq!(tools[at]["name"], *name);
                    }
                    // The native thread keeps this definition, so it must not list the agents.
                    let agent = &tools[0]["inputSchema"]["properties"]["agent"];
                    assert!(agent["enum"].is_null());
                    assert!(
                        agent["description"]
                            .as_str()
                            .unwrap()
                            .contains("antigravity")
                    );
                    assert_eq!(
                        tools[0]["inputSchema"]["required"],
                        json!(["title", "prompt"])
                    );
                } else {
                    assert_eq!(params["model"], "alternative");
                    assert_eq!(params["permissions"], ":read-only");
                }
                self.started += 1;
                let profile = if self.started == 3 {
                    ":workspace"
                } else {
                    ":read-only"
                };
                json!({"thread":{"id":format!("host-{}",self.started),"status":{"type":"idle"}},
                    "model": if parent { "fixture" } else {"alternative"}, "modelProvider":"test",
                    "cwd":"scratch", "runtimeWorkspaceRoots":["scratch"],"approvalPolicy":"on-request",
                    "approvalsReviewer":"user","activePermissionProfile":{"id":profile},
                    "sandbox":{"type":"readOnly"}})
            }
            "turn/start" => {
                assert!(
                    self.started <= 2,
                    "changed child permissions must stop before a prompt"
                );
                if self.started == 2 {
                    assert_eq!(params["effort"], "high");
                    assert_eq!(params["input"][0]["text"], "Child task");
                    // No usable echo of the task, even as the first tool runs before the reply.
                    (self.send)(event(
                        "item/started",
                        json!({"threadId":"host-2","turnId":"turn-2",
                            "item":{"type":"userMessage","id":"empty","content":[]}}),
                    ));
                    (self.send)(event(
                        "item/completed",
                        json!({"threadId":"host-2","turnId":"turn-2",
                            "item":{"type":"commandExecution","id":"check","command":"pwd","status":"completed"}}),
                    ));
                }
                let turn = format!("turn-{}", self.started);
                self.respond(
                    method,
                    message,
                    json!({"turn":{"id":turn,"status":"inProgress"}}),
                );
                if self.started == 1 {
                    (self.send)(event(
                        "turn/started",
                        json!({"threadId":"host-1","turn":{"id":turn}}),
                    ));
                    (self.send)(
                        json!({"id":"tool-request","method":"item/tool/call","params":{
                        "threadId":"host-1","turnId":"turn-1","callId":"task","tool":"arco_start_child","arguments":{
                            "title":"Verify worker startup","prompt":"Child task","model":"alternative","effort":"high","wait":false}}}),
                    );
                }
                return true;
            }
            "turn/steer" => {
                assert_eq!(params["threadId"], "host-2");
                assert_eq!(params["expectedTurnId"], "turn-2");
                assert_eq!(params["input"][0]["text"], "Keep the patch small");
                (self.send)(event(
                    "item/completed",
                    json!({"threadId":"host-2","turnId":"turn-2",
                        "item":{"type":"userMessage","id":"follow-up","content":params["input"]}}),
                ));
                json!({"turnId":"turn-2"})
            }
            "" if message["id"] == "tool-request" => {
                assert_eq!(message["result"]["success"], true);
                for (id, arguments) in [
                    ("bad-read", json!({"id":"codex:host-2","wait":"true"})),
                    ("read-request", json!({"id":"codex:host-2","wait":true})),
                ] {
                    (self.send)(json!({"id":id,"method":"item/tool/call","params":{
                        "threadId":"host-1","turnId":"turn-1","callId":id,"tool":"arco_read_child",
                        "arguments":arguments}}));
                }
                return true;
            }
            "" if message["id"] == "bad-read" => {
                assert_eq!(message["result"]["success"], false);
                assert!(
                    message["result"]["contentItems"][0]["text"]
                        .as_str()
                        .unwrap()
                        .contains("wait must be true or false")
                );
                return true;
            }
            "" if message["id"] == "read-request" => {
                assert_eq!(message["result"]["contentItems"][0]["text"], "report");
                return true;
            }
            _ => return false,
        };
        self.respond(method, message, result);
        true
    }

    fn saved_thread(&mut self, method: &str, params: &Value) -> Value {
        match method {
            "thread/unarchive" => {
                assert_eq!(params, &json!({"threadId": "saved"}));
                assert!(self.saved_archived && self.saved_resume_refused);
                self.saved_archived = false;
                json!({"thread": {"id": "saved"}})
            }
            "thread/delete" => {
                assert_eq!(params, &json!({"threadId": "delete-fixture"}));
                json!({})
            }
            "thread/fork" => {
                assert_eq!(params["threadId"], "saved");
                assert_eq!(params["lastTurnId"], "history-turn");
                assert_eq!(params["excludeTurns"], true);
                json!({
                    "thread": {"id": "saved-fork", "name": with_tools(params, "Forked"),
                        "status": {"type": "idle"}},
                    "model": "fixture",
                    "activePermissionProfile": {"id": ":read-only"},
                    "approvalPolicy": "never"
                })
            }
            _ => unreachable!(),
        }
    }

    fn respond(&mut self, method: &str, message: &Value, result: Value) {
        let response = json!({"id": message["id"], "result": result});
        if let Some(replies) = self.first_catalog.as_mut().filter(|_| {
            matches!(
                method,
                "model/list"
                    | "collaborationMode/list"
                    | "permissionProfile/list"
                    | "config/read"
                    | "configRequirements/read"
            )
        }) {
            replies.push(response);
            if replies.len() == 5 {
                for reply in self.first_catalog.take().unwrap() {
                    (self.send)(reply);
                }
            }
        } else {
            (self.send)(response);
        }
    }

    fn catalog(&mut self, method: &str, params: &Value) -> Value {
        match method {
            "initialize" => {
                assert_eq!(params["clientInfo"]["name"], "arco");
                assert_eq!(params["capabilities"]["experimentalApi"], true);
                json!({"userAgent": "arco/0.169.0 (Test) fake"})
            }
            "account/read" => {
                assert_eq!(params, &json!({"refreshToken": false}));
                json!({"account": {"type": "chatgpt", "planType": "pro", "email": "me@example.test"},
                    "requiresOpenaiAuth": true})
            }
            "configRequirements/read" => {
                json!({"requirements": {"allowedLoginMethods": ["chatgpt"]}})
            }
            "model/list" if params["cursor"] == "next-model" => {
                let mut model = fake_model("alternative", false, "high");
                model["serviceTiers"] =
                    json!([{"id": "priority", "name": "Fast", "description": "2x speed"}]);
                let mut items = vec![model];
                if self.started >= 2 {
                    (self.send)(event(
                        "thread/settings/updated",
                        json!({"threadId":"thread-1","threadSettings":{"approvalPolicy":"never"}}),
                    ));
                    items.push(fake_model("new-model", false, "low"));
                }
                json!({"data": items})
            }
            "model/list" => {
                self.model_lists += 1;
                if self.scenario.as_deref() == Some("refresh-live-models") {
                    if self.model_lists == 2 {
                        return json!({"data":[]});
                    }
                    if self.model_lists == 3 {
                        return json!({"data":[fake_model("refused-model", true, "high")]});
                    }
                    let mut models = vec![fake_model("fixture", true, "low")];
                    if self.model_lists > 3 {
                        models.push(fake_model("new-model", false, "high"));
                    }
                    return json!({"data":models});
                }
                if self.scenario.as_deref() == Some("warm-parallel") {
                    assert!(
                        self.model_lists <= 2,
                        "a ready draft already has the second catalog"
                    );
                }
                json!({"data": [fake_model("fixture", true, "low")], "nextCursor": "next-model"})
            }
            "collaborationMode/list" => {
                json!({"data": [{"mode": "plan", "name": "Plan", "model": "preset", "reasoning_effort": "low"}, {"mode": "default", "name": "Default"}]})
            }
            "config/read" => json!({"config": {
                "sandbox_mode": "read-only",
                "approval_policy": "on-request",
                "model_provider": "magpie",
                "model_providers": {"magpie": {"base_url": "http://127.0.0.1:3425/v1"}}
            }}),
            "permissionProfile/list" => json!({"data": [
                {"id": ":read-only", "allowed": true},
                {"id": ":danger-full-access", "allowed": true},
                {"id": ":blocked", "allowed": false},
            ]}),
            _ => panic!("unexpected request: {method}"),
        }
    }

    fn rate_limits(&mut self, message: &Value) {
        self.limit_reads += 1;
        match self.scenario.as_deref() {
            Some("rate-limits-error") if self.limit_reads > 1 => {
                (self.send)(json!({"id": message["id"], "error": {
                    "code": -32601, "message": "Rate limits unavailable"
                }}));
                return;
            }
            Some("rate-limits-empty") if self.limit_reads > 1 => {
                (self.send)(json!({"id": message["id"], "result": {
                    "rateLimits": {}, "rateLimitsByLimitId": {}
                }}));
                return;
            }
            Some("rate-limits-refresh") if self.limit_reads > 1 => {
                (self.send)(
                    json!({"id": message["id"], "result": {"rateLimitsByLimitId": {
                        "main": {
                            "primary": {"usedPercent": -3, "windowDurationMins": 300},
                            "secondary": {"usedPercent": 102, "windowDurationMins": 10080}
                        }
                    }}}),
                );
                return;
            }
            _ => {}
        }
        let result = json!({"rateLimits": {"limitId": "main", "limitName": "Main",
                "primary": {"usedPercent": 7, "windowDurationMins": 300, "resetsAt": 60}}});
        (self.send)(json!({"id":message["id"],"result":result}));
    }

    fn start_thread(&mut self, params: &Value) -> Value {
        self.started += 1;
        self.cwd = params["cwd"].clone();
        if self.started < 3 {
            assert_eq!(params, &json!({"cwd": self.cwd}));
        } else {
            assert_eq!(
                params,
                &json!({"cwd": self.cwd, "model": "alternative", "serviceTier": "priority",
                            "permissions": ":danger-full-access", "approvalPolicy": "never"})
            );
        }
        json!({"thread": {"id": format!("thread-{}",self.started), "status": {"type": "idle"}}, "model": "fixture"})
    }
    fn threads(params: &Value) -> Value {
        assert_eq!(params["sourceKinds"].as_array().unwrap().len(), 10);
        assert_eq!(params["modelProviders"], json!([]));
        assert_eq!(params["useStateDbOnly"], true);
        if params["cursor"] == "next-page" {
            json!({"data": [{"id": "child", "source": {"subagent": {"thread_spawn": {"parent_thread_id": "saved"}}}}]})
        } else {
            json!({"data": [
                        {"id": "saved", "source": "vscode", "originator": "Codex Desktop",
                         "createdAt": 10, "updatedAt": 20, "preview": "Saved thread"},
                        {"id": "web", "source": "chatgpt"},
                        {"id": "cloud", "source": {"custom": "cloud"}}
                    ], "nextCursor": "next-page"})
        }
    }
    fn history(method: &str, params: &Value) -> Value {
        match method {
            "thread/turns/list" => {
                assert_eq!(params["itemsView"], "notLoaded");
                json!({"data": [{"id": "history-turn", "status": "completed"}]})
            }
            "thread/items/list" => {
                assert_eq!(params["turnId"], "history-turn");
                assert_eq!(params["sortDirection"], "asc");
                if params["cursor"] == "items-next" {
                    json!({"data": [
                        {"item": {"type": "fileChange", "id": "history-edit", "status": "completed",
                            "changes": [{"path": "foo.rs", "kind": {"type": "add"}, "diff": "added"}]}},
                        {"item": {"type": "collabAgentToolCall", "id": "history-agent", "status": "completed",
                            "tool": "spawnAgent", "receiverThreadIds": ["child"]}},
                    ]})
                } else {
                    json!({"data": [
                        {"item": {"type": "userMessage", "id": "history-user", "content": [{"type": "text", "text": "saved"}]}},
                        {"item": {"type": "agentMessage", "id": "empty", "text": ""}}
                    ], "nextCursor": "items-next"})
                }
            }
            _ => unreachable!(),
        }
    }
    fn resume(&mut self, message: &Value, params: &Value) -> Option<Value> {
        assert_eq!(params["threadId"], "saved");
        assert_eq!(params["excludeTurns"], true);
        assert_eq!(params["initialTurnsPage"]["limit"], 1);
        if self.saved_archived {
            assert!(!self.saved_resume_refused);
            self.saved_resume_refused = true;
            (self.send)(json!({"id": message["id"], "error": {
                "code": -32600,
                "message": "session saved is archived. Run `codex unarchive saved` to unarchive it first."
            }}));
            return None;
        }
        Some(
            json!({"thread": {"id": "saved", "name": with_tools(params, "Renamed"),
            "status": {"type": "idle"}}}),
        )
    }
    fn settings(&mut self, params: &Value) -> Value {
        match () {
            _ if self.scenario.as_deref() == Some("refresh-live-models") => {
                assert_eq!(
                    params,
                    &json!({"threadId": "live-catalog", "model": "new-model"})
                );
                json!({})
            }
            _ if params.get("approvalPolicy").is_some() => {
                assert_eq!(
                    params,
                    &json!({"threadId": "thread-1", "approvalPolicy": "never"})
                );
                (self.send)(event(
                    "thread/settings/updated",
                    json!({
                        "threadId": "thread-1", "threadSettings": {
                            "approvalPolicy": "never",
                            "activePermissionProfile": {"id": ":read-only"},
                            "sandboxPolicy": {"type": "readOnly"}
                        }
                    }),
                ));
                json!({})
            }
            _ if params.get("collaborationMode").is_some() => {
                assert_eq!(
                    params,
                    &json!({
                        "threadId": "thread-1", "collaborationMode": {
                            "mode": "plan", "settings": {"model": "alternative"}
                        }
                    })
                );
                (self.send)(event(
                    "thread/settings/updated",
                    json!({
                        "threadId": "thread-1", "threadSettings": {
                            "model": "alternative", "effort": "high", "collaborationMode": {"mode": "plan"}
                        }
                    }),
                ));
                json!({})
            }
            _ if params["model"] == "fixture" => {
                (self.send)(event(
                    "thread/settings/updated",
                    json!({"threadId":"thread-1","threadSettings":{"model":"new-model"}}),
                ));
                json!({})
            }
            _ if params["model"] == "new-model" => {
                (self.send)(event(
                    "thread/settings/updated",
                    json!({"threadId":"thread-1","threadSettings":{"approvalPolicy":"untrusted"}}),
                ));
                assert_eq!(params["threadId"], "thread-1");
                json!({})
            }
            _ if params.get("serviceTier").is_some() => {
                assert_eq!(
                    params,
                    &json!({"threadId": "thread-1", "serviceTier": "priority"})
                );
                json!({})
            }
            _ => {
                assert_eq!(
                    params,
                    &json!({"threadId": "thread-1", "model": "alternative"})
                );
                json!({})
            }
        }
    }
}

/// What Codex reports about the work of its children, one part for each time that it is asked.
fn child_work(params: &Value) -> Option<Vec<Value>> {
    let turn = |thread: &str, method: &str, turn: Value| {
        event(method, json!({"threadId": thread, "turn": turn}))
    };
    let item = |thread: &str, method: &str, item: Value| {
        event(
            method,
            json!({"threadId": thread, "turnId": "work", "item": item}),
        )
    };
    let piece = |thread: &str, kind: &str, id: &str, delta: &str| {
        event(
            &["item/", kind, "elta"].concat(),
            json!({"threadId": thread, "turnId": "work", "itemId": id, "delta": delta}),
        )
    };
    let command = |id: &str, status: &str, output: Value| {
        json!({"type": "commandExecution", "id": id, "command": "make", "cwd": "scratch",
            "status": status, "commandActions": [], "aggregatedOutput": output})
    };
    let message = |id: &str, text: &str| json!({"type": "agentMessage", "id": id, "text": text});
    let activity = |kind: &str, child: &str, path: &str| {
        let id = [kind, child].concat();
        json!({"type": "subAgentActivity", "id": id, "kind": kind,
            "agentThreadId": child, "agentPath": path})
    };
    let started = json!({"id": "work", "status": "inProgress"});
    let status = |thread: &str, kind: &str| {
        let status = json!({"type": kind, "activeFlags": []});
        event(
            "thread/status/changed",
            json!({"threadId": thread, "status": status}),
        )
    };
    Some(match params["threadId"].as_str()? {
        "change-begins" => vec![
            item(
                "parent",
                "item/started",
                activity("started", "changing", "/root/changing"),
            ),
            turn("changing", "turn/started", started),
        ],
        // It is at work before its parent's thread names it.
        "work-begins" => vec![
            turn("busy", "turn/started", started),
            item("busy", "item/started", message("before", "")),
            item("busy", "item/completed", message("before", "Over")),
            item(
                "busy",
                "item/started",
                command("build", "inProgress", Value::Null),
            ),
            piece("busy", "commandExecution/outputD", "build", "step one\n"),
            item("busy", "item/started", message("answer", "")),
            piece("busy", "agentMessage/d", "answer", "Hel"),
            item(
                "parent",
                "item/completed",
                activity("started", "busy", "/root/busy"),
            ),
        ],
        "work-goes-on" => vec![
            piece("busy", "agentMessage/d", "answer", "lo"),
            item("busy", "item/completed", message("answer", "Hello")),
            piece("busy", "commandExecution/outputD", "build", "two\n"),
            item(
                "busy",
                "item/completed",
                command("build", "completed", "step one\ntwo\n".into()),
            ),
            turn("inner", "turn/started", started),
            item("inner", "item/started", message("inner-answer", "Deep")),
            item(
                "busy",
                "item/completed",
                activity("started", "inner", "/root/busy/inner"),
            ),
        ],
        "work-is-given" => vec![
            item(
                "parent",
                "item/started",
                activity("started", "fresh", "/root/fresh"),
            ),
            status("fresh", "idle"),
        ],
        "work-is-done" => vec![
            status("fresh", "active"),
            turn("fresh", "turn/started", started),
            item(
                "parent",
                "item/completed",
                activity("started", "fresh", "/root/fresh"),
            ),
            status("fresh", "idle"),
            turn(
                "fresh",
                "turn/completed",
                json!({"id": "work", "status": "completed"}),
            ),
        ],
        "work-asks" => vec![json!({
            "id": "child-asks",
            "method": "item/commandExecution/requestApproval",
            "params": {"threadId": "inner", "turnId": "work", "itemId": "inner-command",
                "command": "make install", "availableDecisions": ["accept", "decline"]},
        })],
        "work-ends" => vec![
            item(
                "parent",
                "item/completed",
                activity("completed", "busy", "/root/busy"),
            ),
            status("busy", "idle"),
            turn(
                "busy",
                "turn/completed",
                json!({"id": "work", "status": "failed", "error": {"message": "No more quota"}}),
            ),
            turn(
                "busy",
                "turn/started",
                json!({"id": "more", "status": "inProgress"}),
            ),
        ],
        _ => return None,
    })
}

/// Where the children that only their parent sets to work stand among the agents.
fn led_child(params: &Value) -> Option<&'static str> {
    match params["threadId"].as_str()? {
        "led" => Some("/root/led"),
        "nested" => Some("/root/led/nested"),
        _ => None,
    }
}
