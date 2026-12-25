use super::*;

impl<F: FnMut(Value)> Server<F> {
    pub(super) fn command_reply(&mut self, message: &Value) {
        assert_eq!(message["result"], json!({"decision": "accept"}));
        (self.send)(event(
            "serverRequest/resolved",
            json!({"threadId": "thread-1", "requestId": "server-command"}),
        ));
        for delta in ["approved", "\n"] {
            (self.send)(event(
                "item/commandExecution/outputDelta",
                json!({
                    "threadId": "thread-1", "turnId": "turn-1", "itemId": "command", "delta": delta,
                }),
            ));
        }
        (self.send)(event(
            "item/completed",
            json!({"threadId": "thread-1", "turnId": "turn-1", "item":
                json!({"type": "commandExecution", "id": "command", "command": "echo approved", "cwd": self.cwd,
                    "status": "completed", "exitCode": 0, "aggregatedOutput": "approved\n"}),
            }),
        ));
    }
    pub(super) fn recovering(&self) -> bool {
        matches!(self.scenario.as_deref(), Some("recovery" | "race"))
    }
    pub(super) fn recover(&mut self, message: &Value, params: &Value) {
        let thread = "thread-1";
        let next = params["input"][0]["text"] == "next";
        let turn = if next { "next" } else { "running" };
        (self.send)(
            json!({"id":message["id"],"result":{"turn":{"id":turn,"status":"inProgress"}}}),
        );
        (self.send)(event(
            "turn/started",
            json!({"threadId":thread,"turn":{"id":turn}}),
        ));
        if next {
            (self.send)(event(
                "turn/completed",
                json!({"threadId":thread,"turn":{"id":turn,"status":"failed","error":{"message":"native failure"}}}),
            ));
            (self.send)(event(
                "thread/status/changed",
                json!({"threadId":thread,"status":{"type":"idle"}}),
            ));
            (self.send)(event("thread/closed", json!({"threadId":thread})));
        } else {
            (self.send)(event(
                "turn/completed",
                json!({"threadId":thread,"turn":{"id":"older","status":"completed"}}),
            ));
            (self.send)(event(
                "thread/status/changed",
                json!({"threadId":thread,"status":{"type":"systemError"}}),
            ));
            (self.send)(event(
                "thread/status/changed",
                json!({"threadId":thread,"status":{"type":"idle"}}),
            ));
            (self.send)(event(
                "thread/name/updated",
                json!({"threadId":thread,"threadName":"probe now"}),
            ));
        }
    }
    pub(super) fn probe(&mut self, params: &Value) -> Value {
        assert_eq!(params["limit"], 1);
        assert_eq!(params["sortDirection"], "desc");
        if self.scenario.as_deref() == Some("race") {
            // A real answer and terminal event win over the older probe response.
            (self.send)(event(
                "item/completed",
                json!({"threadId":"thread-1","turnId":"running","item":{"id":"live","type":"agentMessage","text":"live answer"}}),
            ));
            (self.send)(event(
                "turn/completed",
                json!({"threadId":"thread-1","turn":{"id":"running","status":"completed"}}),
            ));
            json!({"data":[{"id":"running","status":"failed"}]})
        } else {
            json!({"data":[{"id":"running","status":"completed"}]})
        }
    }
    pub(super) fn first_turn(&mut self, params: &Value) -> Value {
        assert_eq!(
            params,
            &json!({"threadId": "thread-1", "input": [
                {"type": "text", "text": " user text\r\n第二行  ", "text_elements": []},
                {"type": "image", "url": "https://example.invalid/test.png"},
                {"type": "image", "url": "data:image/png;base64,AA=="},
            ]})
        );
        (self.send)(event(
            "turn/started",
            json!({"threadId": "thread-1", "turn": {"id": "turn-1"}}),
        ));
        for (method, name, status, entries) in [
            ("hook/started", "preToolUse", "running", json!([])),
            ("hook/completed", "preToolUse", "completed", json!([])),
            (
                "hook/completed",
                "userPromptSubmit",
                "completed",
                json!([{"kind":"context","text":"Review rules"}]),
            ),
        ] {
            (self.send)(event(
                method,
                json!({"threadId":"thread-1", "turnId":"turn-1",
                    "run":{"eventName":name,"status":status,"entries":entries}}),
            ));
        }
        (self.send)(event(
            "item/started",
            json!({"threadId": "thread-1", "turnId": "turn-1", "item":
                    {"type": "userMessage", "id": "user", "content": params["input"]}}),
        ));
        (self.send)(event(
            "item/agentMessage/delta",
            json!({"threadId": "thread-1", "turnId": "turn-1", "itemId": "answer", "delta": "stream"}),
        ));
        (self.send)(event(
            "item/completed",
            json!({"threadId": "thread-1", "turnId": "turn-1", "item":
                    {"type": "agentMessage", "id": "answer", "text": "streamed"}}),
        ));
        self.reasoning();
        (self.send)(event(
            "item/started",
            json!({"threadId": "thread-1", "turnId": "turn-1", "item":
                    {"type": "commandExecution", "id": "command", "command": "echo approved", "cwd": self.cwd, "status": "inProgress"}}),
        ));
        for (id, decisions) in [
            ("empty-decisions", json!([])),
            ("unknown-decisions", json!(["futureDecision"])),
        ] {
            (self.send)(
                json!({"id":id, "method":"item/commandExecution/requestApproval", "params":{
                    "threadId":"thread-1", "turnId":"turn-1", "itemId":"command", "availableDecisions":decisions
                }}),
            );
        }
        (self.send)(
            json!({"id": "server-command", "method": "item/commandExecution/requestApproval", "params":
                    {"threadId": "thread-1", "turnId": "turn-1", "itemId": "command", "availableDecisions": ["accept", "decline"]}}),
        );
        json!({"turn": {"id": "turn-1", "status": "inProgress"}})
    }
    fn reasoning(&mut self) {
        for (channel, payload) in [
            (
                "summaryTextDelta",
                json!({"summaryIndex": 0, "delta": "summary"}),
            ),
            (
                "textDelta",
                json!({"contentIndex": 0, "delta": "reasoning"}),
            ),
        ] {
            let mut payload = payload;
            payload["threadId"] = json!("thread-1");
            payload["turnId"] = json!("turn-1");
            payload["itemId"] = json!("thinking");
            (self.send)(event(&format!("item/reasoning/{channel}"), payload));
        }
        (self.send)(event(
            "item/completed",
            json!({"threadId": "thread-1", "turnId": "turn-1", "item":
                    {"type": "reasoning", "id": "thinking", "summary": ["summary"], "content": ["reasoning"]}}),
        ));
    }
    pub(super) fn other_turn(&mut self, message: &Value) {
        (self.send)(event(
            "turn/completed",
            json!({
                "threadId": "thread-2", "turn": {"id": "prior", "status": "completed"}
            }),
        ));
        (self.send)(json!({"id": message["id"], "result": {
            "turn": {"id": "turn-other", "status": "inProgress"}
        }}));
        // Only the Stop hooks of this turn that Codex waits for run after its answer.
        for (method, turn, name, mode, status) in [
            (
                "hook/started",
                "turn-other",
                "preToolUse",
                "sync",
                "running",
            ),
            ("hook/started", "turn-other", "stop", "async", "running"),
            ("hook/started", "prior", "stop", "sync", "running"),
            ("hook/started", "turn-other", "stop", "sync", "running"),
            ("hook/completed", "turn-other", "stop", "sync", "blocked"),
            ("hook/started", "turn-other", "stop", "sync", "running"),
            ("hook/completed", "turn-other", "stop", "sync", "completed"),
        ] {
            (self.send)(event(
                method,
                json!({"threadId":"thread-2", "turnId":turn, "run":{"eventName":name,
                    "executionMode":mode,"status":status,"entries":[]}}),
            ));
        }
        (self.send)(event(
            "turn/completed",
            json!({
                "threadId": "thread-2", "turn": {"id": "turn-other", "status": "completed"}
            }),
        ));
    }
    pub(super) fn additional_turn(params: &Value) -> Value {
        if params["threadId"] == "thread-3" {
            assert_eq!(
                params,
                &json!({"threadId": "thread-3", "effort": "high", "input": [
                    {"type": "text", "text": "third", "text_elements": []},
                ]})
            );
        }
        json!({"turn": {"id": "turn-other", "status": "inProgress"}})
    }
    pub(super) fn steer(params: &Value) -> Value {
        assert_eq!(
            params,
            &json!({"threadId": "thread-1", "expectedTurnId": "turn-1", "input": [
                {"type": "text", "text": "steer exactly", "text_elements": []},
            ]})
        );
        json!({"turnId": "turn-1"})
    }
    pub(super) fn interrupt(&mut self, params: &Value) -> Value {
        assert_eq!(params, &json!({"threadId": "thread-1", "turnId": "turn-1"}));
        (self.send)(event(
            "thread/tokenUsage/updated",
            json!({"threadId": "thread-1", "turnId": "turn-1",
                    "tokenUsage": {"last": {"inputTokens": 10}, "total": {"inputTokens": 20}, "modelContextWindow": 100}}),
        ));
        (self.send)(event(
            "account/rateLimits/updated",
            json!({"rateLimits": {"limitId": "main",
                    "secondary": {"usedPercent": 32, "windowDurationMins": 10080}}}),
        ));
        (self.send)(event(
            "turn/completed",
            json!({"threadId": "thread-1", "turn": {"id": "turn-1", "status": "interrupted"}}),
        ));
        json!({})
    }
}
