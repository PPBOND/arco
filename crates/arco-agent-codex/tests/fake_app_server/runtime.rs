use super::*;

pub(super) fn app_server() {
    let scenario = env::args().nth(2);
    if scenario.as_deref() == Some("side-chat-lifecycle") {
        super::side_chat::fake();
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
        let result = match method {
            "account/rateLimits/read" => {
                self.rate_limits(message);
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
            "turn/steer" => Self::steer(params),
            "turn/interrupt" => self.interrupt(params),
            "thread/list" => Self::threads(params),
            "thread/turns/list" | "thread/items/list" => Self::history(method, params),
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
                    "thread": {"id": "saved-fork", "name": "Forked", "status": {"type": "idle"}},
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
                json!({"account": {"type": "chatgpt", "planType": "pro"}, "requiresOpenaiAuth": true})
            }
            "account/login/start" => {
                assert_eq!(params, &json!({"type": "chatgptDeviceCode"}));
                json!({"type": "chatgptDeviceCode", "loginId": "fake-login", "userCode": "fake-code",
                    "verificationUrl": "https://example.test/device"})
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
        Some(json!({"thread": {"id": "saved", "name": "Renamed", "status": {"type": "idle"}}}))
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
