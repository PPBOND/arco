//! The adapter against a scripted Pi: this program itself, started with `--mode rpc`.

use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, BufRead, Write},
    path::Path,
    sync::Arc,
    time::Duration,
};

use arco_agent_api::{
    Agent, ItemDraft, Session, SessionEvent, StartRequest, SubmissionReply, children::ToolServer,
    process::SpawnSpec,
};
use arco_agent_pi::{PiAgent, Services};
use arco_proto::{
    ACCESS_OPTION, AuthState, CHILD_SESSIONS_OPTION, ConfigCategory, ContentBlock, ItemKind,
    RequestBody, RequestResolution, StopReason, ThreadStatus, ToolContent, ToolStatus,
    rpc::ErrorCode,
};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

const ID: &str = "01a29d98-9845-76f3-b442-ee85f122be6f";
const AT: i64 = 1_766_500_000_000;

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "--version") {
        println!("1.11.0");
    } else if args.first().is_some_and(|arg| arg == "--mode") {
        Fake::new(args).serve();
    } else if args.first().is_some_and(|arg| arg == "auth") {
        match args[1..].join(" ").as_str() {
            "logout openai-codex" => println!("Logged out of OpenAI Codex"),
            "logout xai" => println!("No stored credentials for xAI. Environment is unchanged."),
            other => panic!("unexpected auth command: {other}"),
        }
    } else if !args.iter().any(|arg| arg == "--list" || arg == "--ignored") {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(test());
    }
}

fn say(record: Value) {
    let mut out = io::stdout().lock();
    writeln!(out, "{record}").unwrap();
    out.flush().unwrap();
}

fn message(role: &str, at: i64, rest: Value) -> Value {
    let mut message = json!({"role":role,"timestamp":AT + at});
    for (key, value) in rest.as_object().unwrap() {
        message[key] = value.clone();
    }
    message
}

struct Fake {
    model: Value,
    level: String,
    /// Messages for a run that has not come to them yet.
    queued: Vec<String>,
    withheld: Option<Value>,
}

impl Fake {
    fn new(args: Vec<String>) -> Self {
        // The test reads what each process was started with.
        if let Some(log) = env::var_os("FAKE_ARGS") {
            let mut line = args.join(" ");
            for name in [
                "ARCO_CHILD_TOOLS_URL",
                ToolServer::TOKEN,
                "ARCO_COMPUTER_URL",
                ToolServer::COMPUTER_TOKEN,
            ] {
                if let Ok(value) = env::var(name) {
                    line = format!("{line} {name}={value}");
                }
            }
            line.push('\n');
            let mut file = fs::OpenOptions::new().create(true).append(true).open(log);
            file.as_mut().unwrap().write_all(line.as_bytes()).unwrap();
        }
        Self {
            model: Self::models()[0].clone(),
            level: "off".into(),
            queued: Vec::new(),
            withheld: None,
        }
    }

    fn models() -> Vec<Value> {
        if env::var_os("FAKE_SIGNED_OUT").is_some() {
            return vec![json!(null)];
        }
        vec![
            json!({"provider":"anthropic","id":"opus","name":"Opus","contextWindow":200_000}),
            json!({"provider":"openrouter","id":"z-ai/glm","name":"GLM","contextWindow":100_000}),
        ]
    }

    fn serve(mut self) {
        let _running = env::var_os("FAKE_LOCK").map(|path| {
            let file = fs::File::create(path).unwrap();
            file.try_lock().unwrap();
            file
        });
        if env::args().any(|arg| arg.ends_with("access.ts")) {
            say(
                json!({"type":"extension_ui_request","id":"s1","method":"setStatus",
                "statusKey":"arco:access","statusText":"on"}),
            );
        }
        for line in io::stdin().lock().lines() {
            let command: Value = serde_json::from_str(&line.unwrap()).unwrap();
            if let Err(error) = self.answer(&command) {
                let name = &command["type"];
                say(
                    json!({"type":"response","id":command["id"],"command":name,"success":false,"error":error}),
                );
            }
        }
    }

    fn answer(&mut self, command: &Value) -> Result<(), String> {
        let name = command["type"].as_str().unwrap();
        let ok = |data: Value| {
            say(
                json!({"type":"response","id":command["id"],"command":name,"success":true,"data":data}),
            );
        };
        match name {
            "get_state" => ok(json!({
                "sessionId":ID,"model":self.model,"thinkingLevel":self.level,"isStreaming":false
            })),
            "get_available_models" => {
                let models = Self::models();
                ok(
                    json!({"models":models.into_iter().filter(|m| !m.is_null()).collect::<Vec<_>>()}),
                );
            }
            "get_available_thinking_levels" => ok(json!({
                "levels": if self.model["id"] == "opus" { json!(["off","high"]) } else { json!(["off"]) }
            })),
            "get_commands" => {
                ok(json!({"commands":[{"name":"skill:review","description":"Review"}]}))
            }
            "get_session_stats" => {
                ok(json!({"tokens":{"input":1,"output":2,"cacheRead":0,"cacheWrite":0}}))
            }
            "set_model" => {
                let found = Self::models().into_iter().find(|model| {
                    model["provider"] == command["provider"] && model["id"] == command["modelId"]
                });
                self.model = found.ok_or("Model not found")?;
                self.level = "off".into();
                ok(self.model.clone());
            }
            "set_thinking_level" => {
                self.level = command["level"].as_str().unwrap().into();
                ok(Value::Null);
            }
            "clear_queue" => {
                let queued = std::mem::take(&mut self.queued);
                ok(json!({"steering":queued,"followUp":[]}));
            }
            "abort" => {
                say(
                    json!({"type":"message_end","message":message("assistant", 900, json!({
                        "content":[{"type":"text","text":"part"}],"stopReason":"aborted","usage":{}
                    }))}),
                );
                say(json!({"type":"agent_settled","aborted":true}));
                ok(Value::Null);
            }
            "compact" => {
                say(json!({"type":"compaction_start","reason":"manual"}));
                assert_eq!(command["customInstructions"], "keep names");
                say(
                    json!({"type":"compaction_end","reason":"manual","result":{"summary":"s","tokensBefore":9,"estimatedTokensAfter":3}}),
                );
                ok(json!({"summary":"s"}));
            }
            "prompt" => {
                let text = command["message"].as_str().unwrap();
                match text {
                    "/greet" => ok(json!({"disposition":"handled"})),
                    "signed out" => return Err("No API key found for anthropic. Use /login".into()),
                    "crash" => {
                        eprintln!("something broke");
                        std::process::exit(3);
                    }
                    "withhold receipt" | "withhold queued" => {
                        if text == "withhold queued" {
                            self.queued.push(text.into());
                        }
                        self.withheld = Some(command["id"].clone());
                        say(json!({"type":"compaction_start","reason":"threshold"}));
                    }
                    "accept receipt" | "refuse receipt" | "queued receipt" => {
                        let id = self.withheld.take().unwrap();
                        let disposition = if text == "queued receipt" {
                            "queued"
                        } else {
                            "handled"
                        };
                        say(json!({"type":"response","id":id,"command":"prompt",
                            "success":text != "refuse receipt","data":{"disposition":disposition},
                            "error":"prompt refused"}));
                        ok(json!({"disposition":"handled"}));
                    }
                    "later" => {
                        self.queued.push(text.into());
                        ok(json!({"disposition":"queued"}));
                    }
                    // As Pi does by itself when the conversation gets long.
                    "fill" => {
                        ok(json!({"disposition":"queued"}));
                        say(json!({"type":"compaction_start","reason":"threshold"}));
                    }
                    "during" => {
                        let error = "Cannot submit a prompt while compaction is in progress.";
                        say(json!({"type":"response","id":command["id"],"command":name,
                            "success":false,"error":error}));
                        say(json!({"type":"compaction_end","reason":"threshold","result":null}));
                    }
                    _ => {
                        let steers = command["streamingBehavior"] == "steer";
                        ok(json!({"disposition": if steers { "queued" } else { "started" }}));
                        self.run(text, command);
                    }
                }
            }
            "extension_ui_response" if command["id"].as_str().unwrap().starts_with("held-") => {
                let said = command["value"].as_str();
                let result =
                    json!({"content":[{"type":"text","text":said.unwrap_or("no answer")}]});
                say(
                    json!({"type":"tool_execution_end","toolCallId":"c9","toolName":"any","result":result,"isError":said != Some("allow")}),
                );
                say(json!({"type":"agent_settled","aborted":false}));
            }
            "extension_ui_response" => {
                let answer = command["value"].as_str().unwrap_or("nothing").to_owned();
                self.reply(
                    700,
                    json!([{"type":"text","text":format!("you chose {answer}")}]),
                    "stop",
                );
                say(json!({"type":"agent_settled","aborted":false}));
            }
            other => return Err(format!("unknown command {other}")),
        }
        Ok(())
    }

    fn reply(&self, at: i64, content: Value, stop: &str) {
        say(
            json!({"type":"message_end","message":message("assistant", at, json!({
                "content":content,"stopReason":stop,"model":"opus",
                "usage":{"input":10,"output":5,"cacheRead":100,"cacheWrite":0,"totalTokens":115}
            }))}),
        );
    }

    fn update(event: Value) {
        say(json!({"type":"message_update","usage":{},"assistantMessageEvent":event}));
    }

    fn run(&self, text: &str, command: &Value) {
        let said = json!({"content":[{"type":"text","text":text}]});
        if command["streamingBehavior"] != "steer" {
            say(json!({"type":"agent_start"}));
        }
        say(json!({"type":"message_start","message":message("user", 1, said.clone())}));
        say(json!({"type":"message_end","message":message("user", 1, said)}));
        let started = |at| {
            say(
                json!({"type":"message_start","message":message("assistant", at, json!({"content":[]}))}),
            )
        };
        match text {
            "work" => {
                assert_eq!(command["images"][0]["data"], "AAAA");
                started(2);
                Self::update(json!({"type":"thinking_delta","contentIndex":0,"delta":"think"}));
                Self::update(json!({"type":"thinking_delta","contentIndex":0,"delta":"ing"}));
                Self::update(json!({"type":"thinking_end","contentIndex":0,"content":"thinking"}));
                Self::update(
                    json!({"type":"toolcall_start","contentIndex":1,"id":"c1","toolName":"bash"}),
                );
                let call =
                    json!({"type":"toolCall","id":"c1","name":"bash","arguments":{"command":"ls"}});
                Self::update(json!({"type":"toolcall_end","contentIndex":1,"toolCall":call}));
                self.reply(
                    2,
                    json!([{"type":"thinking","thinking":"thinking"}, call]),
                    "toolUse",
                );
                say(
                    json!({"type":"tool_execution_start","toolCallId":"c1","toolName":"bash","args":{"command":"ls"}}),
                );
                for output in ["a", "a\nb"] {
                    let partial = json!({"content":[{"type":"text","text":output}]});
                    say(
                        json!({"type":"tool_execution_update","toolCallId":"c1","toolName":"bash","args":{},"partialResult":partial}),
                    );
                }
                let result = json!({"content":[{"type":"text","text":"a\nb"}]});
                say(
                    json!({"type":"tool_execution_end","toolCallId":"c1","toolName":"bash","result":result,"isError":false}),
                );
                started(3);
                Self::update(json!({"type":"text_delta","contentIndex":0,"delta":"do"}));
                Self::update(json!({"type":"text_delta","contentIndex":0,"delta":"ne"}));
                self.reply(3, json!([{"type":"text","text":"done"}]), "stop");
                say(json!({"type":"session_info_changed","name":"A better title"}));
                say(json!({"type":"agent_end","messages":[],"willRetry":false}));
                say(json!({"type":"agent_settled","aborted":false}));
            }
            "wait" => {
                started(900);
                Self::update(json!({"type":"text_delta","contentIndex":0,"delta":"part"}));
            }
            "ask" => say(json!({
                "type":"extension_ui_request","id":"ui-1","method":"select","title":"Which?","options":["Left","Right"]
            })),
            "steer" => {}
            // `use <tool> <argument>`, held by Arco's extension as the real one holds it.
            held if held.starts_with("use ") => {
                let mut words = held.splitn(3, ' ').skip(1);
                let (tool, argument) = (words.next().unwrap(), words.next().unwrap());
                let name = if tool == "bash" { "command" } else { "path" };
                say(
                    json!({"type":"tool_execution_start","toolCallId":"c9","toolName":tool,"args":{name: argument}}),
                );
                let mut call = json!({"id":"c9","tool":tool,"paths":[]});
                match tool {
                    "bash" => call["command"] = argument.into(),
                    _ => call["paths"] = json!([argument]),
                }
                say(
                    json!({"type":"extension_ui_request","id":format!("held-{argument}"),"method":"input",
                    "title":"arco:access","placeholder":call.to_string()}),
                );
            }
            other => panic!("unexpected prompt {other}"),
        }
    }
}

struct Place {
    folder: tempfile::TempDir,
}

impl Place {
    fn agent(&self, env: &[(&str, &str)]) -> PiAgent {
        let mut spec = SpawnSpec::new(env::current_exe().unwrap());
        spec.args.push("--own-argument".into());
        let log = self.folder.path().join("args.txt");
        spec.env.insert("FAKE_ARGS".into(), log.into());
        for (key, value) in env {
            spec.env.insert(key.into(), value.into());
        }
        PiAgent::new(spec, self.folder.path().join("sessions"))
    }

    fn started(&self) -> Vec<String> {
        let log = fs::read_to_string(self.folder.path().join("args.txt")).unwrap_or_default();
        log.lines().map(str::to_owned).collect()
    }
}

fn text(text: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text { text: text.into() }]
}

async fn until(
    events: &mut UnboundedReceiver<SessionEvent>,
    last: impl Fn(&SessionEvent) -> bool,
) -> Vec<SessionEvent> {
    let mut seen = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(20), events.recv())
            .await
            .unwrap_or_else(|_| panic!("still waiting after {seen:#?}"))
            .unwrap();
        let done = last(&event);
        seen.push(event);
        if done {
            return seen;
        }
    }
}

fn idle(event: &SessionEvent) -> bool {
    matches!(
        event,
        SessionEvent::Status(ThreadStatus::Idle | ThreadStatus::Error)
    )
}

fn items(events: &[SessionEvent]) -> Vec<&ItemDraft> {
    let items = events.iter().filter_map(|event| match event {
        SessionEvent::Item(item) => Some(item),
        _ => None,
    });
    items.collect()
}

fn ended(events: &[SessionEvent]) -> StopReason {
    let mut ends = items(events)
        .into_iter()
        .filter_map(|item| match item.kind {
            ItemKind::TurnEnd { stop_reason, .. } => Some(stop_reason),
            _ => None,
        });
    ends.next_back().expect("the turn has ended")
}

async fn test() {
    let place = Place {
        folder: tempfile::tempdir().unwrap(),
    };
    match env::args().nth(1).as_deref() {
        Some("late-receipts") => {
            late_prompt_receipts_remain_distinct(&place).await;
            stop_only_returns_confirmed_steering(&place).await;
            stop_before_a_late_queue_receipt(&place).await;
            return lost_steer_receipt_does_not_return_the_message(&place).await;
        }
        Some("lost-receipts") => {
            reports_what_goes_wrong(&place).await;
            return lost_steer_receipt_does_not_return_the_message(&place).await;
        }
        Some("prepared-processes") => {
            a_prepared_process_takes_the_first_message(&place).await;
            return unused_prepared_processes_exit(&place).await;
        }
        _ => {}
    }
    works_through_a_turn(&place).await;
    stops_steers_and_answers(&place).await;
    waits_while_it_compacts(&place).await;
    changes_models(&place).await;
    reports_what_goes_wrong(&place).await;
    late_prompt_receipts_remain_distinct(&place).await;
    stop_only_returns_confirmed_steering(&place).await;
    stop_before_a_late_queue_receipt(&place).await;
    lost_steer_receipt_does_not_return_the_message(&place).await;
    a_prepared_process_takes_the_first_message(&place).await;
    unused_prepared_processes_exit(&place).await;
    asks_before_what_the_user_did_not_allow(&place).await;
    child_tools_come_with_the_session(&place).await;
}

async fn start(
    agent: &PiAgent,
    cwd: &Path,
    content: Vec<ContentBlock>,
) -> (Arc<dyn Session>, UnboundedReceiver<SessionEvent>) {
    let (sink, events) = unbounded_channel();
    let request = StartRequest {
        cwd: cwd.into(),
        content,
        options: BTreeMap::new(),
    };
    (agent.start(request, sink).await.unwrap(), events)
}

async fn works_through_a_turn(place: &Place) {
    let agent = place.agent(&[]);
    assert_eq!(agent.info().await.version.as_deref(), Some("1.11.0"));
    // Pi has run once to say which providers it has credentials for, and is not asked again.
    assert_eq!(agent.info().await.auth.state, AuthState::Ok);
    assert_eq!(place.started(), ["--mode rpc --own-argument"]);
    let mut content = text("work");
    content.push(ContentBlock::Image {
        mime_type: "image/png".into(),
        data: Some("AAAA".into()),
        uri: None,
    });
    let (session, mut events) = start(&agent, place.folder.path(), content).await;
    assert_eq!(session.native_id(), ID);
    assert_eq!(place.started().len(), 2);
    let seen = until(&mut events, idle).await;
    assert_eq!(ended(&seen), StopReason::EndTurn);
    assert!(
        seen.iter()
            .any(|event| matches!(event, SessionEvent::Title(name) if name == "A better title"))
    );
    assert!(
        seen.iter()
            .any(|event| matches!(event, SessionEvent::TurnConfirmed { .. }))
    );

    // Every part has one item, whose last state is what the session file says as well.
    let mut last: Vec<&ItemDraft> = Vec::new();
    for item in items(&seen) {
        match last.iter_mut().find(|known| known.id == item.id) {
            Some(known) => *known = item,
            None => last.push(item),
        }
    }
    let ids: Vec<_> = last.iter().map(|item| item.id.as_str()).collect();
    let user = ids[0];
    let (thought, reply) = (format!("reply:{}:0", AT + 2), format!("reply:{}:0", AT + 3));
    assert_eq!(
        ids[1..],
        [&thought, "tool:c1", &reply, &format!("{user}:end")]
    );
    assert!(
        last[1..]
            .iter()
            .all(|item| item.turn_id.as_deref() == Some(user))
    );
    let alias = seen.iter().find_map(|event| match event {
        SessionEvent::UserMessageAlias { item_id, native_id } => Some((item_id, native_id)),
        _ => None,
    });
    assert_eq!(alias, Some((&user.to_owned(), &format!("user:{}", AT + 1))));
    let ItemKind::ToolCall(tool) = &last[2].kind else {
        panic!();
    };
    assert_eq!(tool.status, ToolStatus::Completed);
    assert!(
        matches!(&tool.content[0], ToolContent::Terminal { output, exit_code: Some(0), .. } if output == "a\nb")
    );
    let deltas: Vec<_> = seen
        .iter()
        .filter_map(|event| match event {
            SessionEvent::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(deltas, ["ing", "a", "\nb", "ne"]);
    assert!(
        matches!(&last[3].kind, ItemKind::AgentMessage { text, streaming: false } if text == "done")
    );
    let usage = seen.iter().rev().find_map(|event| match event {
        SessionEvent::Usage(usage) => usage.last_turn.clone(),
        _ => None,
    });
    let usage = usage.unwrap();
    assert_eq!((usage.input, usage.output), (Some(220), Some(10)));
    assert_eq!(
        (usage.context_used, usage.context_window),
        (Some(115), Some(200_000))
    );
    assert_eq!(agent.process_auth(), Some(AuthState::Ok));
    assert_eq!(
        agent.info().await.auth.account.as_deref(),
        Some("Anthropic · OpenRouter")
    );
    session.detach().await;
}

async fn stops_steers_and_answers(place: &Place) {
    let agent = place.agent(&[]);
    let (session, mut events) = start(&agent, place.folder.path(), text("wait")).await;
    let part = |event: &SessionEvent| matches!(event, SessionEvent::Item(item) if matches!(item.kind, ItemKind::AgentMessage { .. }));
    until(&mut events, part).await;
    let turn = session.steerable_turn().unwrap();
    session.steer(&turn, text("steer")).await.unwrap();
    session.steer(&turn, text("later")).await.unwrap();
    session.interrupt().await.unwrap();
    let mut seen = until(&mut events, idle).await;
    assert_eq!(ended(&seen), StopReason::Cancelled);
    // It took the first message up and never read the second.
    let later = seen.iter().find_map(|event| match event {
        SessionEvent::Item(item) if item.kind == ItemKind::user(text("later")) => Some(&item.id),
        _ => None,
    });
    let unread: Vec<_> = seen
        .iter()
        .filter_map(|event| match event {
            SessionEvent::Unread { item_id } => Some(item_id),
            _ => None,
        })
        .collect();
    assert_eq!(unread, [later.unwrap()]);
    seen.retain(|event| !matches!(event, SessionEvent::Unread { .. }));
    let steered = items(&seen)
        .into_iter()
        .find(|item| matches!(item.kind, ItemKind::UserMessage { .. }));
    assert_eq!(steered.unwrap().turn_id, Some(turn.clone()));
    assert!(items(&seen).iter().any(|item| matches!(&item.kind, ItemKind::AgentMessage { text, streaming: false } if text == "part")));
    assert_eq!(
        session.steer(&turn, text("steer")).await.unwrap_err().code,
        ErrorCode::Busy
    );

    session.send(text("ask")).await.unwrap();
    let asks =
        |event: &SessionEvent| matches!(event, SessionEvent::Status(ThreadStatus::AwaitingInput));
    let seen = until(&mut events, asks).await;
    let request = items(&seen)
        .into_iter()
        .rev()
        .find_map(|item| match &item.kind {
            ItemKind::Request(request) => Some(request.clone()),
            _ => None,
        });
    let request = request.unwrap();
    let RequestBody::Questions { questions } = &request.body else {
        panic!();
    };
    assert_eq!(questions[0].choices.len(), 2);
    assert_eq!(session.steerable_turn(), None);
    let wrong = RequestResolution::Selected {
        option_id: "yes".into(),
    };
    assert_eq!(
        session.respond("ui-1", wrong).await.unwrap_err().code,
        ErrorCode::BadRequest
    );
    let answers = BTreeMap::from([("value".to_owned(), vec!["Right".to_owned()])]);
    session
        .respond("ui-1", RequestResolution::Answered { answers })
        .await
        .unwrap();
    let seen = until(&mut events, idle).await;
    assert!(items(&seen).iter().any(|item| matches!(&item.kind, ItemKind::AgentMessage { text, .. } if text == "you chose Right")));

    // A command that an extension handles, and compacting, end without a run.
    for sent in ["/greet", "/compact keep names"] {
        session.send(text(sent)).await.unwrap();
        assert_eq!(
            ended(&until(&mut events, idle).await),
            StopReason::EndTurn,
            "{sent}"
        );
    }
    session.detach().await;
}

/// Pi refuses messages while it shortens the conversation, and works on in the same turn after that.
async fn waits_while_it_compacts(place: &Place) {
    let agent = place.agent(&[]);
    let (session, mut events) = start(&agent, place.folder.path(), text("wait")).await;
    let part = |event: &SessionEvent| matches!(event, SessionEvent::Item(item) if matches!(item.kind, ItemKind::AgentMessage { .. }));
    until(&mut events, part).await;
    let turn = session.steerable_turn().unwrap();
    session.steer(&turn, text("fill")).await.unwrap();
    let begins = |event: &SessionEvent| matches!(event, SessionEvent::Item(item) if item.id.starts_with("compact:"));
    until(&mut events, begins).await;
    assert_eq!(session.steerable_turn(), None);
    // One that crosses with it is refused. The answer says so, which is enough: to report it as
    // unread as well would bring the words of the user back twice.
    let refused = session.steer(&turn, text("during")).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Busy);
    let done = |event: &SessionEvent| matches!(event, SessionEvent::Item(item) if matches!(&item.kind, ItemKind::Notice { text, .. } if text == "Compacting was stopped"));
    let mut seen = until(&mut events, done).await;
    while let Ok(event) = events.try_recv() {
        seen.push(event);
    }
    let unread = |event: &SessionEvent| matches!(event, SessionEvent::Unread { .. });
    assert!(!seen.iter().any(unread));
    assert_eq!(session.steerable_turn(), Some(turn));
    session.interrupt().await.unwrap();
    session.detach().await;
}

async fn changes_models(place: &Place) {
    let agent = place.agent(&[]);
    let sessions = place.folder.path().join("sessions").join("--p--");
    fs::create_dir_all(&sessions).unwrap();
    let path = sessions.join(format!("2025-12-23T14-26-40-000Z_{ID}.jsonl"));
    fs::write(&path, "{\"type\":\"session\",\"id\":\"x\"}\n").unwrap();
    let (sink, mut events) = unbounded_channel();
    let session = agent
        .attach(ID, Some(place.folder.path()), sink)
        .await
        .unwrap();
    let started = place.started().pop().unwrap();
    assert_eq!(
        started,
        format!("--mode rpc --session {} --own-argument", path.display())
    );
    let options = session.current_options().unwrap();
    assert_eq!(
        (options[0].category, options[0].current_value.as_str()),
        (ConfigCategory::Model, "anthropic/opus")
    );
    assert_eq!(options[1].id, "thought_level");
    let options = session.set_option("thought_level", "high").await.unwrap();
    assert_eq!(options[1].current_value, "high");
    // This model does not think, so there is no level to choose.
    let options = session
        .set_option("model", "openrouter/z-ai/glm")
        .await
        .unwrap();
    let ids: Vec<_> = options.iter().map(|option| option.id.as_str()).collect();
    assert_eq!(ids, ["model", ACCESS_OPTION, CHILD_SESSIONS_OPTION]);
    assert_eq!(options[0].current_value, "openrouter/z-ai/glm");
    let error = session
        .set_option("model", "openrouter/gone")
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::BadRequest);
    assert_eq!(
        session.current_options().unwrap()[0].current_value,
        "openrouter/z-ai/glm"
    );
    let (commands, _) = (
        until(&mut events, |event| {
            matches!(event, SessionEvent::Commands(_))
        })
        .await,
        (),
    );
    let SessionEvent::Commands(commands) = commands.last().unwrap() else {
        unreachable!();
    };
    let names: Vec<_> = commands
        .iter()
        .map(|command| command.name.as_str())
        .collect();
    assert_eq!(names, ["compact", "skill:review"]);
    session.detach().await;

    let (sink, _events) = unbounded_channel();
    let copy = agent
        .fork(ID, Some(place.folder.path()), None, sink)
        .await
        .unwrap();
    assert!(place.started().pop().unwrap().contains("--fork"));
    copy.detach().await;
    let (sink, _events) = unbounded_channel();
    let missing = agent
        .attach("gone", Some(place.folder.path()), sink)
        .await
        .err()
        .unwrap();
    assert_eq!(missing.code, ErrorCode::NotFound);
}

async fn reports_what_goes_wrong(place: &Place) {
    let agent = place.agent(&[]);
    let (session, mut events) = start(&agent, place.folder.path(), text("/greet")).await;
    until(&mut events, idle).await;
    let error = session.send(text("signed out")).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::AuthRequired);
    let seen = until(&mut events, |event| {
        matches!(event, SessionEvent::AuthRequired)
    })
    .await;
    assert!(
        seen.iter()
            .any(|event| matches!(event, SessionEvent::Status(ThreadStatus::Error)))
    );

    let error = session.send(text("crash")).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::DeliveryUnknown);
    assert!(error.message.contains("something broke"), "{error}");
    let closed = until(&mut events, |event| {
        matches!(event, SessionEvent::Closed { .. })
    })
    .await;
    assert!(
        !closed
            .iter()
            .any(|event| matches!(event, SessionEvent::TurnConfirmed { .. }))
    );
    assert!(
        matches!(closed.last(), Some(SessionEvent::Closed { error: Some(reason) }) if reason.contains("something broke"))
    );
    assert_eq!(
        session.send(text("work")).await.unwrap_err().code,
        ErrorCode::AgentUnavailable
    );

    let gone = place.folder.path().join("gone");
    let (sink, _events) = unbounded_channel();
    let request = StartRequest {
        cwd: gone,
        content: text("work"),
        options: BTreeMap::new(),
    };
    let error = agent.start(request, sink).await.err().unwrap();
    assert!(error.message.contains("no longer exists"), "{error}");

    let signed_out = place.agent(&[("FAKE_SIGNED_OUT", "1")]);
    let options = signed_out
        .options(Some(place.folder.path()), &BTreeMap::new())
        .await
        .unwrap();
    assert!(options.options.iter().all(|option| option.id != "model"));
    assert_eq!(signed_out.process_auth(), Some(AuthState::Required));
    assert_eq!(
        signed_out.sign_out(Some("openai-codex")).await.unwrap(),
        None
    );
    // What Pi knows may have changed, so it is asked again.
    assert_eq!(signed_out.process_auth(), None);
    let kept = signed_out.sign_out(Some("xai")).await.unwrap().unwrap();
    assert!(kept.contains("Environment is unchanged"));
    for provider in [None, Some("--help")] {
        assert!(signed_out.sign_out(provider).await.is_err());
    }
    assert!(signed_out.authenticate("--help").await.is_err());
    signed_out.shutdown().await;
    let absent = PiAgent::new(SpawnSpec::new("no-such-pi"), "sessions".into());
    assert!(!absent.info().await.installed);
}

async fn await_late_receipt(
    events: &mut UnboundedReceiver<SessionEvent>,
    send: impl std::future::Future<Output = arco_agent_api::Result<()>>,
) {
    // Advance past ACCEPT only after the fake process has read the line.
    let (sent, ()) = tokio::join!(send, async {
        until(events, |event| {
            matches!(event, SessionEvent::Item(item)
            if item.id.starts_with("compact:"))
        })
        .await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(11)).await;
        tokio::time::resume();
    });
    sent.unwrap();
}

async fn late_prompt_receipts_remain_distinct(place: &Place) {
    for (trigger, expected) in [
        ("crash", SubmissionReply::Unknown),
        ("refuse receipt", SubmissionReply::Rejected),
        ("accept receipt", SubmissionReply::Received),
    ] {
        let agent = place.agent(&[]);
        let (session, mut events) = start(&agent, place.folder.path(), text("/greet")).await;
        until(&mut events, idle).await;
        let (sink, mut replies) = unbounded_channel();
        let send =
            arco_agent_api::SUBMISSION_REPLY.scope(sink, session.send(text("withhold receipt")));
        await_late_receipt(&mut events, send).await;
        let result = session.send(text(trigger)).await;
        let seen = if expected == SubmissionReply::Unknown {
            assert_eq!(result.unwrap_err().code, ErrorCode::DeliveryUnknown);
            until(&mut events, |event| {
                matches!(event, SessionEvent::Closed { .. })
            })
            .await
        } else {
            result.unwrap();
            until(&mut events, idle).await
        };
        assert_eq!(replies.recv().await, Some(expected));
        assert_eq!(
            seen.iter()
                .any(|event| matches!(event, SessionEvent::TurnConfirmed { .. })),
            expected == SubmissionReply::Received
        );
        assert_eq!(
            ended(&seen),
            if expected == SubmissionReply::Received {
                StopReason::EndTurn
            } else {
                StopReason::Error
            }
        );
        session.detach().await;
    }
}

async fn stop_only_returns_confirmed_steering(place: &Place) {
    let agent = place.agent(&[]);
    let (session, mut events) = start(&agent, place.folder.path(), text("wait")).await;
    until(&mut events, |event| {
        matches!(event, SessionEvent::Item(item)
            if matches!(item.kind, ItemKind::AgentMessage { .. }))
    })
    .await;
    let turn = session.steerable_turn().unwrap();
    session.steer(&turn, text("later")).await.unwrap();
    let queued = until(&mut events, |event| {
        matches!(event, SessionEvent::Item(item) if item.kind == ItemKind::user(text("later")))
    })
    .await;
    let id = items(&queued).last().unwrap().id.clone();
    let (sink, mut replies) = unbounded_channel();
    let send = arco_agent_api::SUBMISSION_REPLY
        .scope(sink, session.steer(&turn, text("withhold receipt")));
    await_late_receipt(&mut events, send).await;
    session.interrupt().await.unwrap();
    let stopped = until(&mut events, idle).await;
    let unread: Vec<_> = stopped
        .iter()
        .filter_map(|event| match event {
            SessionEvent::Unread { item_id } => Some(item_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(unread, [id]);
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(61)).await;
    let unknown = until(&mut events, |event| {
        matches!(event,
        SessionEvent::Item(item) if matches!(&item.kind,
            ItemKind::Notice { level: arco_proto::NoticeLevel::Warning, text, .. }
            if text.contains("Pi did not confirm delivery")))
    })
    .await;
    tokio::time::resume();
    assert_eq!(replies.try_recv().unwrap(), SubmissionReply::Unknown);
    assert!(
        !unknown
            .iter()
            .any(|event| matches!(event, SessionEvent::Unread { .. }))
    );
    session.detach().await;
}

async fn stop_before_a_late_queue_receipt(place: &Place) {
    let agent = place.agent(&[]);
    let (session, mut events) = start(&agent, place.folder.path(), text("wait")).await;
    until(&mut events, |event| {
        matches!(event, SessionEvent::Item(item)
            if matches!(item.kind, ItemKind::AgentMessage { .. }))
    })
    .await;
    let turn = session.steerable_turn().unwrap();
    await_late_receipt(&mut events, session.steer(&turn, text("withhold queued"))).await;
    session.interrupt().await.unwrap();
    let stopped = until(&mut events, idle).await;
    assert!(
        !stopped
            .iter()
            .any(|event| matches!(event, SessionEvent::Unread { .. }))
    );
    session.send(text("queued receipt")).await.unwrap();
    until(&mut events, |event| {
        matches!(event, SessionEvent::Unread { .. })
    })
    .await;
    session.detach().await;
}

async fn lost_steer_receipt_does_not_return_the_message(place: &Place) {
    let agent = place.agent(&[]);
    let (session, mut events) = start(&agent, place.folder.path(), text("wait")).await;
    until(&mut events, |event| {
        matches!(event, SessionEvent::Item(item)
        if matches!(item.kind, ItemKind::AgentMessage { .. }))
    })
    .await;
    let turn = session.steerable_turn().unwrap();
    await_late_receipt(&mut events, session.steer(&turn, text("withhold receipt"))).await;
    let crash = session.send(text("crash")).await.unwrap_err();
    assert_eq!(crash.code, ErrorCode::DeliveryUnknown);
    // The core stops consuming this channel at Closed.
    let seen = until(&mut events, |event| {
        matches!(event, SessionEvent::Closed { .. })
    })
    .await;
    assert!(
        !seen
            .iter()
            .any(|event| matches!(event, SessionEvent::Unread { .. }))
    );
    assert!(items(&seen).iter().any(|item|
        matches!(&item.kind, ItemKind::Notice { level: arco_proto::NoticeLevel::Warning, text, .. }
            if text.contains("Pi did not confirm delivery"))));
}

async fn a_prepared_process_takes_the_first_message(place: &Place) {
    let agent = place.agent(&[]);
    let before = place.started().len();
    let options = agent
        .options(Some(place.folder.path()), &BTreeMap::new())
        .await
        .unwrap();
    let ids: Vec<_> = options
        .options
        .iter()
        .map(|option| option.id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "model",
            "thought_level",
            ACCESS_OPTION,
            CHILD_SESSIONS_OPTION
        ]
    );
    let (sink, mut events) = unbounded_channel();
    let request = StartRequest {
        cwd: place.folder.path().into(),
        content: text("/greet"),
        options: [(ACCESS_OPTION.into(), "never".into())].into(),
    };
    let session = agent.start(request, sink).await.unwrap();
    assert_eq!(
        place.started().len(),
        before + 1,
        "the process that listed the options is used"
    );
    let seen = until(&mut events, idle).await;
    assert!(
        seen.iter()
            .any(|event| matches!(event, SessionEvent::Options(_)))
    );
    agent.shutdown().await;
    assert!(session.send(text("work")).await.is_err());

    // A process from before a change of the account is not used.
    let agent = place.agent(&[]);
    let folder = place.folder.path();
    agent.options(Some(folder), &BTreeMap::new()).await.unwrap();
    assert!(agent.forget_account().await);
    let before = place.started().len();
    let _kept = start(&agent, folder, text("/greet")).await;
    assert_eq!(place.started().len(), before + 1);
    agent.shutdown().await;
}

async fn unused_prepared_processes_exit(place: &Place) {
    let agent = place.agent(&[("FAKE_LOCK", "running.lock")]);
    let first = place.folder.path();
    let other = first.join("other-draft");
    fs::create_dir(&other).unwrap();
    let running = |cwd: &Path| {
        let file = fs::File::options()
            .read(true)
            .write(true)
            .open(cwd.join("running.lock"))
            .unwrap();
        match file.try_lock() {
            Ok(()) => false,
            Err(fs::TryLockError::WouldBlock) => true,
            Err(error) => panic!("{error}"),
        }
    };
    let options = BTreeMap::new();
    agent.warm_draft(Some(first), None, &options).await.unwrap();
    assert!(running(first));
    agent
        .warm_draft(Some(&other), None, &options)
        .await
        .unwrap();
    assert!(!running(first) && running(&other));
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(61)).await;
    tokio::time::resume();
    agent.maintain().await;
    assert!(!running(&other));

    agent.warm_draft(Some(first), None, &options).await.unwrap();
    let (session, _events) = start(&agent, &other, text("/greet")).await;
    assert!(!running(first) && running(&other));
    session.detach().await;
    agent.warm_draft(Some(first), None, &options).await.unwrap();
    assert!(agent.forget_account().await);
    assert!(!running(first));
    agent.warm_draft(Some(first), None, &options).await.unwrap();
    agent.shutdown().await;
    assert!(!running(first));
}

async fn asks_before_what_the_user_did_not_allow(place: &Place) {
    // Without the extension Pi offers what it does by itself, and nothing else can be chosen.
    let (session, _events) = start(&place.agent(&[]), place.folder.path(), text("steer")).await;
    let offered = |options: &[arco_proto::ConfigOption]| {
        let access = options.iter().find(|option| option.id == ACCESS_OPTION);
        let access = access.unwrap();
        (access.current_value.clone(), access.choices.len())
    };
    let options = session.current_options().unwrap();
    assert_eq!(offered(&options), ("never".into(), 1));
    assert!(session.set_option(ACCESS_OPTION, "ask").await.is_err());
    session.detach().await;

    let services = Services::new(
        Vec::new(),
        place.folder.path().join("arco"),
        Arc::new(|_| None),
    );
    let agent = place.agent(&[]).with_services(services);
    let work = place.folder.path().join("work");
    fs::create_dir_all(&work).unwrap();
    let (session, mut events) = start(&agent, &work, text("use bash rm x")).await;
    let asks =
        |event: &SessionEvent| matches!(event, SessionEvent::Status(ThreadStatus::AwaitingInput));
    let settled = |event: &SessionEvent| idle(event) || asks(event);
    let asked = |seen: &[SessionEvent]| seen.last().is_some_and(asks);
    // The text of the tool's result, and whether it failed.
    let result = |seen: &[SessionEvent]| {
        let mut calls = items(seen).into_iter().filter_map(|item| match &item.kind {
            ItemKind::ToolCall(call) => Some((call.status == ToolStatus::Failed, call.clone())),
            _ => None,
        });
        calls.next_back().unwrap().0
    };
    // Pi works as it does without Arco until the user chooses something else.
    let seen = until(&mut events, settled).await;
    assert!(!asked(&seen) && !result(&seen));
    let options = session.set_option(ACCESS_OPTION, "ask").await.unwrap();
    assert_eq!(offered(&options), ("ask".into(), 3));

    let choose = async |id: &str, option: &str| {
        let option_id = option.into();
        let choice = RequestResolution::Selected { option_id };
        session.respond(id, choice).await.unwrap();
    };
    session.send(text("use read a.txt")).await.unwrap();
    assert!(!asked(&until(&mut events, settled).await));
    session.send(text("use bash rm x")).await.unwrap();
    let seen = until(&mut events, settled).await;
    assert!(asked(&seen));
    let request = items(&seen).into_iter().find_map(|item| match &item.kind {
        ItemKind::Request(request) => Some(request.clone()),
        _ => None,
    });
    let request = request.unwrap();
    assert_eq!(request.detail.as_deref(), Some("rm x"));
    assert_eq!(request.call_id.as_deref(), Some("c9"));
    choose("held-rm x", "deny").await;
    assert!(result(&until(&mut events, idle).await));

    // Allowed for the session, the same command runs, and another one is asked about.
    session.send(text("use bash rm x")).await.unwrap();
    until(&mut events, asks).await;
    choose("held-rm x", "always").await;
    until(&mut events, idle).await;
    session.send(text("use bash rm x")).await.unwrap();
    assert!(!asked(&until(&mut events, settled).await));
    session.send(text("use bash rm y")).await.unwrap();
    assert!(asked(&until(&mut events, settled).await));
    // Asking for nothing any more also answers what waits.
    session.set_option(ACCESS_OPTION, "never").await.unwrap();
    assert!(!result(&until(&mut events, idle).await));

    // An allowed edit allows the others in the folder, and none outside of it.
    session.set_option(ACCESS_OPTION, "ask").await.unwrap();
    session.send(text("use write a.txt")).await.unwrap();
    until(&mut events, asks).await;
    choose("held-a.txt", "always").await;
    until(&mut events, idle).await;
    let options = session.current_options().unwrap();
    assert_eq!(offered(&options).0, "accept-edits");
    session.send(text("use edit b.txt")).await.unwrap();
    assert!(!asked(&until(&mut events, settled).await));
    session.send(text("use edit ../c.txt")).await.unwrap();
    assert!(asked(&until(&mut events, settled).await));
    session.interrupt().await.unwrap();
    until(&mut events, idle).await;
    session.detach().await;
}

async fn child_tools_come_with_the_session(place: &Place) {
    let folder = place.folder.path();
    let services = Services::new(Vec::new(), folder.join("arco"), Arc::new(|_| None));
    let agent = place.agent(&[]).with_services(services);
    for allow in [true, false] {
        let mut options = BTreeMap::new();
        if allow {
            options.insert(CHILD_SESSIONS_OPTION.into(), "enabled".into());
        }
        let request = StartRequest {
            cwd: folder.into(),
            content: text("/greet"),
            options,
        };
        let server = ToolServer {
            url: "http://127.0.0.1:4777/api/child-tools".into(),
            token: "token-of-one-session".into(),
        };
        let (sink, _events) = unbounded_channel();
        let start = agent.start(request, sink);
        let session = ToolServer::offer(allow.then_some(server), start);
        let session = session.await.unwrap();
        let started = place.started().pop().unwrap();
        for part in [
            "children.ts",
            "ARCO_CHILD_TOOLS_URL=http://127.0.0.1:4777/api/child-tools",
            "ARCO_CHILD_TOOLS_TOKEN=token-of-one-session",
        ] {
            assert_eq!(started.contains(part), allow, "{started}");
        }
        let options = session.current_options().unwrap();
        let choice = options
            .iter()
            .find(|option| option.id == CHILD_SESSIONS_OPTION);
        let expected = if allow { "enabled" } else { "disabled" };
        assert_eq!(choice.unwrap().current_value, expected);
        let log = session.wire_log().snapshot();
        assert!(log.iter().all(|entry| !entry.text.contains("token-of")));
        session.detach().await;
    }
    let desktop = |token: &str| {
        Some(arco_agent_api::children::ComputerServer::new(
            ToolServer {
                url: "http://127.0.0.1:4777/api/computer-tools".into(),
                token: token.into(),
            },
            std::sync::Arc::new(()),
        ))
    };
    // A probe while a prepared session is live must receive neither token.
    let empty = BTreeMap::new();
    for _ in 0..2 {
        ToolServer::with_computer(desktop("warm-fixture"), agent.options(Some(folder), &empty))
            .await
            .unwrap();
    }
    let started = place.started();
    assert!(started[started.len() - 2].contains("ARCO_COMPUTER_TOKEN=warm-fixture"));
    assert!(!started.last().unwrap().contains("ARCO_COMPUTER_"));
    let ((session, _), selected) = ToolServer::launch(
        desktop("fresh-fixture"),
        start(&agent, folder, text("/greet")),
    )
    .await;
    assert_eq!(selected.unwrap().server.token, "warm-fixture");
    assert_eq!(place.started().len(), started.len());
    session.detach().await;
    // What was prepared with the tools of a conversation serves this one, and no other.
    let server = |token: &str| {
        Some(ToolServer {
            url: "http://127.0.0.1:4777/api/child-tools".into(),
            token: token.into(),
        })
    };
    for (token, processes) in [("token-of-this-one", 1), ("token-of-another", 2)] {
        let before = place.started().len();
        let options = BTreeMap::new();
        let prepare = agent.options(Some(folder), &options);
        ToolServer::offer(server("token-of-this-one"), prepare)
            .await
            .unwrap();
        let start = start(&agent, folder, text("/greet"));
        let (session, _events) = ToolServer::offer(server(token), start).await;
        assert_eq!(place.started().len(), before + processes, "{token}");
        session.detach().await;
    }
}
