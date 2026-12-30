use super::*;

pub(super) fn fake(args: &[String]) {
    check_args(args);
    let mut first = true;
    let mut folded = None;
    let mut waiting = None;
    let mut checkpoint = Value::Null;
    let mut marker = None;
    match env::var("FAKE_CLAUDE_MODE").as_deref() {
        Ok("crash_stderr") => {
            eprintln!("error: unknown option --bad-flag");
            std::process::exit(1);
        }
        Ok("auth_required") => {
            reject_auth();
            return;
        }
        _ => {}
    }
    for line in io::stdin().lock().lines() {
        let row: Value = serde_json::from_str(&line.unwrap()).unwrap();
        match row["type"].as_str().unwrap() {
            "control_request" => {
                if row["request"]["subtype"] == "interrupt" {
                    assert!(waiting.is_none(), "Claude would go on with it");
                }
                if row["request"]["subtype"] == "cancel_async_message" {
                    let taken = waiting.take_if(|id| *id == row["request"]["message_uuid"]);
                    emit(
                        json!({"type":"control_response","response":{"subtype":"success",
                        "request_id":row["request_id"],"response":{"cancelled":taken.is_some()}}}),
                    );
                } else if !control(args, &row, &checkpoint, &mut marker) {
                    return;
                }
            }
            "control_cancel_request" => cancel_side(&row),
            "user" if first => {
                assert!(row.get("priority").is_none());
                first = false;
                checkpoint = row["uuid"].clone();
                send_response(row);
            }
            "user" if row["message"]["content"][0]["text"] == "fold this turn" => {
                folded = Some(row);
            }
            "user" if row["message"]["content"][0]["text"] == "steer this turn" => {
                assert_eq!(row["priority"], "now");
                let mut replay = row;
                replay["isReplay"] = json!(true);
                emit(replay);
            }
            // It waits for the running tool, and does not stop it.
            "user" if row["message"]["content"][0]["text"] == NEWS => {
                assert!(row.get("priority").is_none());
                waiting = Some(row["uuid"].clone());
            }
            "user" => assert_eq!(row["message"]["content"][0]["text"], "interrupt me"),
            "control_response" => handle_permission(&row, &mut folded),
            _ => panic!("unexpected frame"),
        }
    }
    if let Some(marker) = marker {
        // Claude saves the marker while it exits, after it has answered the request.
        std::thread::sleep(Duration::from_millis(700));
        let log = env::current_dir()
            .unwrap()
            .join("encoded-project")
            .join(format!("{ROLLBACK_ID}.jsonl"));
        let mut file = fs::OpenOptions::new().append(true).open(log).unwrap();
        writeln!(file, "{marker}").unwrap();
    }
}

fn control(args: &[String], row: &Value, checkpoint: &Value, marker: &mut Option<Value>) -> bool {
    let req = &row["request"];
    let response = match req["subtype"].as_str().unwrap() {
        "initialize" => {
            let Some(value) = initialize(args, row, req) else {
                return false;
            };
            value
        }
        "get_settings" => {
            json!({"applied":{"ultracode":true},"effective":{"env":{"PRIVATE":"never-log-this"}}})
        }
        "set_model" => {
            assert_eq!(req["model"], "haiku");
            json!({})
        }
        "set_permission_mode" => {
            assert!(matches!(
                req["mode"].as_str(),
                Some("plan" | "bypassPermissions")
            ));
            json!({"mode":req["mode"]})
        }
        "apply_flag_settings" => {
            assert_eq!(
                req["settings"],
                json!({"effortLevel":"high","ultracode":true})
            );
            json!({})
        }
        "interrupt" => json!({}),
        "side_question" => {
            let Some(value) = side_question(row, req) else {
                return true;
            };
            value
        }
        "rewind_conversation" => rewind_conversation(args, req, marker),
        "rewind_files" => rewind_files(req, checkpoint),
        _ => panic!("unexpected control request"),
    };
    emit(
        json!({"type":"control_response","response":{"subtype":"success","request_id":row["request_id"],"response":response}}),
    );
    if req["subtype"] == "interrupt" {
        interrupt();
    }
    true
}
fn check_args(args: &[String]) {
    assert_eq!(&args[..PREFIX.len()], PREFIX);
    assert!(matches!(
        args[PREFIX.len()].as_str(),
        "--session-id" | "--resume"
    ));
    let extra = &args[PREFIX.len() + 2..];
    if let Ok(token) = env::var(ToolServer::COMPUTER_TOKEN) {
        assert!(!args.iter().any(|s| s.contains(&token)));
        let config: Value =
            serde_json::from_str(extra[0].strip_prefix("--mcp-config=").unwrap()).unwrap();
        let server = &config["mcpServers"]["arco-computer"];
        assert_eq!(
            server["headers"]["Authorization"],
            "Bearer ${ARCO_COMPUTER_TOKEN}"
        );
        assert_eq!(server["url"], "http://127.0.0.1:4777/api/computer-tools");
        assert!(server.get("alwaysLoad").is_none());
        assert!(
            !args
                .iter()
                .any(|s| s.starts_with("--allowedTools=mcp__arco-computer"))
        );
        if extra.len() == 1 {
            assert!(config["mcpServers"].get("arco").is_none());
            return;
        }
    }
    if let [config, allowed] = extra
        && let Some(config) = config.strip_prefix("--mcp-config=")
    {
        // Other programs can read a command line, so the token is not on it.
        assert!(!config.contains(TOKEN), "{config}");
        assert_eq!(env::var(ToolServer::TOKEN).as_deref(), Ok(TOKEN));
        let config: Value = serde_json::from_str(config).unwrap();
        let server = &config["mcpServers"]["arco"];
        assert_eq!(server["url"], "http://127.0.0.1:4777/api/child-tools");
        let grant = "Bearer ${ARCO_CHILD_TOOLS_TOKEN}";
        assert_eq!(server["headers"], json!({"Authorization": grant}));
        assert_eq!(server["alwaysLoad"], true);
        assert_eq!(allowed, "--allowedTools=mcp__arco");
        return;
    }
    assert!(env::var_os(ToolServer::TOKEN).is_none());
    assert!(
        extra.is_empty()
            || extra == ["--effort", "low"]
            || extra == ["--no-session-persistence"]
            || matches!(
                extra
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .as_slice(),
                ["--fork-session", "--session-id", _]
                    | [
                        "--fork-session",
                        "--resume-session-at",
                        ASSISTANT_ID,
                        "--session-id",
                        _
                    ]
            )
    );
}
fn reject_auth() {
    let line = io::stdin().lock().lines().next().unwrap().unwrap();
    let row: Value = serde_json::from_str(&line).unwrap();
    emit(json!({
        "type": "control_response",
        "response": {
            "subtype": "error",
            "request_id": row["request_id"],
            "error": "Not logged in · Please run /login"
        }
    }));
}
fn initialize(args: &[String], row: &Value, req: &Value) -> Option<Value> {
    assert_eq!(req, &json!({"subtype":"initialize"}));
    if let Ok(previous) = fs::read_to_string("warm-session-id") {
        fs::write("warm-session-id", &args[PREFIX.len() + 1]).unwrap();
        if previous == "reject" {
            emit(json!({"type":"control_response","response":{
                "subtype":"error","request_id":row["request_id"],"error":"simulated failure"
            }}));
            return None;
        }
    }
    Some(json!({
        "models":[
            {"value":"haiku","displayName":"Haiku","supportedEffortLevels":["low"],"defaultEffortLevel":"low"},
            {"value":"default","displayName":"Default","supportedEffortLevels":["low","high"],"defaultEffortLevel":"low"}
        ],
        "commands":[{"name":"help","description":"Help","argumentHint":""}],
        "claude_code_version":"2.1.346","current_permission_mode":"default",
        "account":{"subscriptionType":"pro","apiProvider":"vertex"}
    }))
}
fn side_question(row: &Value, req: &Value) -> Option<Value> {
    let mut expected = json!({"subtype":"side_question","question":req["question"]});
    if req["question"] == "desktop side follow-up" {
        expected["history"] = json!([{"question":"Side question","response":"First side answer"}]);
    }
    assert_eq!(req, &expected);
    Some(if req["question"] == "hold a native side question" {
        let id = row["request_id"].as_str().unwrap();
        assert!(id.starts_with("arco-btw:"));
        fs::write("side-control-id", id).unwrap();
        return None;
    } else if req["question"] == "no answer" {
        json!({"response":null})
    } else {
        json!({"response":"Side answer","synthetic":false})
    })
}
fn rewind_conversation(args: &[String], req: &Value, marker: &mut Option<Value>) -> Value {
    assert_eq!(args[PREFIX.len() + 1], ROLLBACK_ID);
    let target = req["target_message_uuid"].as_str().unwrap();
    let seen = &req["last_seen_user_message_uuid"];
    if target == UNSAVED {
        json!({"rewound":true,"prefillText":"Lost"})
    } else if target != SECOND {
        json!({"rewound":false,"error":"target not found","reason":"target_not_found"})
    } else if seen == SECOND {
        json!({"rewound":false,"error":"unseen later turn","reason":"unseen_later_turn"})
    } else {
        assert_eq!(seen, "tool-result");
        *marker = Some(
            json!({"type":"last-prompt","leafUuid":"first-answer","explicit":true,"rewound":true,"cutUuid":SECOND}),
        );
        json!({"rewound":true,"prefillText":"Second"})
    }
}
fn rewind_files(req: &Value, checkpoint: &Value) -> Value {
    assert_eq!(
        env::var("CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING").as_deref(),
        Ok("true")
    );
    let dry_run = req["dry_run"].as_bool().unwrap();
    let id = &req["user_message_id"];
    assert!(id == checkpoint || *id == ID);
    assert_eq!(
        req,
        &json!({"subtype": "rewind_files", "user_message_id": id, "dry_run": dry_run})
    );
    if *id == ID {
        assert!(dry_run);
        json!({"canRewind": false, "error": "No checkpoint"})
    } else if dry_run {
        json!({"canRewind": true, "filesChanged": ["file.rs"], "insertions": 2, "deletions": 1})
    } else {
        json!({"canRewind": true, "skippedLinks": 1})
    }
}
fn interrupt() {
    emit(
        json!({"type":"user","uuid":"stop-marker","parent_tool_use_id":null,
                        "message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}}),
    );
    emit(json!({
        "type":"result","uuid":"interrupted","is_error":true,
        "usage":{"input_tokens":8,"output_tokens":2},
        "modelUsage":{
            "primary":{"inputTokens":10,"outputTokens":6,"cacheReadInputTokens":4,"cacheCreationInputTokens":1},
            "child":{"inputTokens":7,"outputTokens":3,"thinkingTokens":2}
        }
    }));
}
fn cancel_side(row: &Value) {
    assert_eq!(
        row["request_id"],
        fs::read_to_string("side-control-id").unwrap()
    );
    fs::write("side-control-cancelled", "").unwrap();
    emit(json!({"type":"control_response","response":{
        "subtype":"success","request_id":row["request_id"],
        "response":{"response":"Late private answer"},
    }}));
}
fn send_response(row: Value) {
    assert_eq!(
        row["message"],
        json!({"role":"user","content":[{"type":"text","text":PROMPT}]})
    );
    emit(row);
    stream(json!({"type":"message_start","message":{"id":"message"}}));
    stream(
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
    );
    stream(
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"think"}}),
    );
    stream(
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"ing"}}),
    );
    assistant(
        "thought",
        None,
        json!({"type":"thinking","thinking":"  ","signature":"signed"}),
    );
    stream(
        json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
    );
    stream(
        json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"hello"}}),
    );
    assistant("answer", None, json!({"type":"text","text":"hello"}));
    stream(
        json!({"type":"content_block_start","index":2,"content_block":{"type":"thinking","thinking":""}}),
    );
    stream(
        json!({"type":"content_block_delta","index":2,"delta":{"type":"thinking_delta","thinking":""}}),
    );
    stream(
        json!({"type":"content_block_delta","index":2,"delta":{"type":"signature_delta","signature":"signed"}}),
    );
    assistant(
        "signature-only",
        None,
        json!({"type":"thinking","thinking":"","signature":"signed"}),
    );
    send_tool_events();
}
fn send_tool_events() {
    assistant(
        "agent",
        None,
        json!({"type":"tool_use","name":"Agent","id":"call","input":{"description":"Child"}}),
    );
    stream(
        json!({"type":"content_block_start","index":4,"content_block":{"type":"thinking","thinking":""}}),
    );
    assistant(
        "child",
        Some("call"),
        json!({"type":"text","text":"child text"}),
    );
    emit(
        json!({"type":"user","uuid":"output","tool_use_result":{"status":"async_launched"},"message":{"content":[{"type":"tool_result","tool_use_id":"call","content":"done"}]}}),
    );
    assistant(
        "foreground",
        None,
        json!({"type":"tool_use","name":"Read","id":"foreground","input":{}}),
    );
    emit(
        json!({"type":"system","subtype":"task_notification","uuid":"foreground","task_id":"foreground","tool_use_id":"foreground","status":"failed","summary":"Not a background task"}),
    );
    emit(
        json!({"type":"user","uuid":"foreground-result","message":{"content":[{"type":"tool_result","tool_use_id":"foreground","content":"read"}]}}),
    );
    assistant(
        "shell",
        None,
        json!({"type":"tool_use","name":"Bash","id":"shell","input":{"command":"exit 3"}}),
    );
    emit(
        json!({"type":"user","uuid":"shell-output","tool_use_result":{"backgroundTaskId":"shell-task"},"message":{"content":[{"type":"tool_result","tool_use_id":"shell","content":"Command running in background with ID: shell-task.","is_error":false}]}}),
    );
    emit(
        json!({"type":"system","subtype":"task_notification","uuid":"shell-end","task_id":"shell-task","tool_use_id":"shell","status":"failed","output_file":"","summary":"Command failed with exit code 3"}),
    );
    emit(json!({"type":"user","message":{"role":"user","content":
        "<task-notification><task-id>child</task-id><tool-use-id>call</tool-use-id><status>completed</status><summary>Child finished</summary></task-notification>"
    }}));
    permission(
        "always",
        "Bash",
        json!({"command":"echo answer"}),
        json!([suggestion()]),
    );
}
fn handle_permission(row: &Value, folded: &mut Option<Value>) {
    let response = &row["response"];
    assert_eq!(response["subtype"], "success");
    let answer = &response["response"];
    match response["request_id"].as_str().unwrap() {
        "always" => {
            assert_eq!(
                answer,
                &json!({"behavior":"allow","updatedInput":{"command":"echo answer"},"toolUseID":"always-call","updatedPermissions":[suggestion()]})
            );
            permission(
                "questions",
                "AskUserQuestion",
                json!({"questions":[{"question":"Which?","multiSelect":true}]}),
                json!([]),
            );
        }
        "questions" => {
            assert_eq!(answer["updatedInput"]["answers"], json!({"Which?":"A, B"}));
            permission(
                "plan",
                "ExitPlanMode",
                json!({"plan":"Example plan"}),
                json!([]),
            );
        }
        "plan" => {
            assert_eq!(answer["behavior"], "deny");
            finish_plan(folded.take().unwrap());
        }
        _ => panic!("unexpected permission answer"),
    }
}
fn finish_plan(mut replay: Value) {
    replay["isReplay"] = json!(true);
    emit(replay);
    emit(json!({"type":"assistant","uuid":ASSISTANT_ID,
                            "message":{"id":"folded-message","content":[{"type":"text","text":"Folded."}]}}));
    for (status, utilization) in [
        ("allowed_warning", Some(0.75)),
        ("allowed", Some(-0.2)),
        ("allowed_warning", Some(1.2)),
        ("rejected", None),
    ] {
        emit(json!({"type":"rate_limit_event","rate_limit_info":{
            "status":status,"rateLimitType":"five_hour","resetsAt":1795392000,
            "unifiedWindows":{"five_hour":{
                "status":status,"utilization":utilization,"resetsAt":1795392000
            }}
        }}));
    }
    emit(
        json!({"type":"result","uuid":"result","subtype":"success","duration_ms":123,"usage":{"input_tokens":2,"cache_creation_input_tokens":1,"cache_read_input_tokens":4,"output_tokens":4}}),
    );
}
