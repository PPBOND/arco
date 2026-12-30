use super::*;
#[path = "scenario/turn.rs"]
mod turn;
use arco_agent_api::Session;
use std::sync::Arc;
type Events = UnboundedReceiver<SessionEvent>;
pub(super) async fn test() {
    let temp = tempfile::tempdir().unwrap();
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.env.insert(
        "ANTHROPIC_BASE_URL".into(),
        "https://user:fake@gateway.example:8443/v1?key=fake".into(),
    );
    let agent = ClaudeAgent::from_spec(Some(spec), temp.path());
    let info = check_options(&agent, temp.path()).await;
    account::exercise(&agent, temp.path()).await;
    startup::failed_auth(&temp).await;
    let (reserved, initialization) = prepare_session(&agent, &temp).await;
    let started = std::time::Instant::now();
    let (sink, mut receiver) = unbounded_channel();
    let session = agent
        .start(
            StartRequest {
                cwd: temp.path().to_path_buf(),
                content: vec![
                    text(PROMPT),
                    ContentBlock::File {
                        path: "file.rs".into(),
                        name: None,
                    },
                ],
                options: BTreeMap::new(),
            },
            sink,
        )
        .await
        .unwrap();
    assert_eq!(session.native_id(), reserved);
    println!(
        "Fake Claude initialization {initialization:?}, prepared send {:?}",
        started.elapsed()
    );
    let checkpoint = turn::exercise(&session, &mut receiver, &temp).await;
    check_rewind(session.as_ref(), &checkpoint).await;
    check_interrupt(session.as_ref(), &mut receiver).await;
    verify_wire(session.as_ref());
    session.detach().await;
    child_tools(&agent, temp.path()).await;
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);

    let project = temp.path().join("encoded-project");
    let original = temp.path().join("original-cwd");
    let (log_path, content) = seed_history(&project, &original);
    let turn_id = verify_history(&agent, &original, &log_path, &content).await;
    let _resumed = check_resume(&agent, temp.path(), &original).await;
    assert!(info.capabilities.fork.whole);
    assert!(info.capabilities.fork.at_turn);
    check_forks(&agent, temp.path(), &original, turn_id.as_deref()).await;
    rollback(&agent, temp.path(), &project).await;
    agent.shutdown().await;
    println!(
        "fake Claude passed: no injection, streaming, permissions, interrupt, history, resume, fork, rewind, side questions"
    );
}

async fn check_options(agent: &ClaudeAgent, root: &Path) -> arco_proto::AgentInfo {
    let starter = agent.options(Some(root), &BTreeMap::new()).await.unwrap();
    assert_eq!(starter.options[0].choices[0].value, "haiku");
    assert_eq!(starter.commands[0].name, "help");
    let selected = BTreeMap::from([("model".into(), "haiku".into())]);
    let marker = root.join("warm-session-id");
    fs::write(&marker, "no-probe").unwrap();
    let options = agent.options(Some(root), &selected).await.unwrap().options;
    assert_eq!(fs::read_to_string(&marker).unwrap(), "no-probe");
    fs::remove_file(marker).unwrap();
    assert!(
        options
            .iter()
            .any(|option| option.id == "effort" && option.current_value == "low")
    );
    assert!(options.iter().any(|option| {
        option.id == "mode"
            && option.current_value == "default"
            && option
                .choices
                .iter()
                .any(|choice| choice.value == "default")
    }));
    let info = agent.info().await;
    assert_eq!(info.auth.account.as_deref(), Some("Claude Pro"));
    assert_eq!(info.auth.provider.as_deref(), Some("Vertex AI"));
    assert_eq!(
        info.auth.endpoint.as_deref(),
        Some("https://gateway.example:8443")
    );
    assert_eq!(info.version.as_deref(), Some("2.1.346"));
    assert!(info.capabilities.mid_turn_input);
    assert!(info.capabilities.history_edit.rewind_files);
    assert!(info.capabilities.history_edit.preview_rewind_files);
    assert!(info.capabilities.history_edit.rollback_conversation);
    assert!(info.capabilities.side_question);
    info
}
async fn prepare_session(agent: &ClaudeAgent, temp: &tempfile::TempDir) -> (String, Duration) {
    // Two typing notifications must share one handshake with the actual send.
    let ready = temp.path().join("warm-session-id");
    fs::write(&ready, "").unwrap();
    let options = BTreeMap::new();
    agent
        .warm_draft(Some(temp.path()), Some(ID), &options)
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(&ready).unwrap(),
        "",
        "no speculative resume"
    );
    startup::retry_initialization(agent, &options, temp, &ready).await;
    let effort = BTreeMap::from([("effort".into(), "low".into())]);
    agent
        .warm_draft(Some(temp.path()), None, &effort)
        .await
        .unwrap();
    let with_effort = fs::read_to_string(&ready).unwrap();
    let started = std::time::Instant::now();
    agent
        .warm_draft(Some(temp.path()), None, &options)
        .await
        .unwrap();
    let initialization = started.elapsed();
    let reserved = fs::read_to_string(&ready).unwrap();
    assert!(!reserved.is_empty());
    assert_ne!(
        reserved, with_effort,
        "a changed option must use a new session"
    );
    agent
        .warm_draft(Some(temp.path()), None, &options)
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(&ready).unwrap(), reserved);
    fs::remove_file(&ready).unwrap();
    (reserved, initialization)
}
/// The fake checks how it was started.
async fn child_tools(agent: &ClaudeAgent, root: &Path) {
    let shown = |options: Vec<arco_proto::ConfigOption>| {
        let mut options = options.into_iter();
        let choice = options.find(|option| option.id == CHILD_SESSIONS_OPTION);
        choice.unwrap().current_value
    };
    let allowed = BTreeMap::from([(CHILD_SESSIONS_OPTION.into(), "enabled".into())]);
    let options = agent.options(Some(root), &allowed).await.unwrap().options;
    assert_eq!(shown(options), "enabled");
    for allow in [true, false] {
        let request = StartRequest {
            cwd: root.into(),
            content: vec![text(PROMPT)],
            options: if allow {
                allowed.clone()
            } else {
                BTreeMap::new()
            },
        };
        let server = ToolServer {
            url: "http://127.0.0.1:4777/api/child-tools".into(),
            token: TOKEN.into(),
        };
        let (sink, _events) = unbounded_channel();
        let start = agent.start(request, sink);
        let session = ToolServer::offer(allow.then_some(server), start);
        let session = session.await.unwrap();
        let options = session.current_options().unwrap();
        assert_eq!(shown(options), if allow { "enabled" } else { "disabled" });
        let log = session.wire_log().snapshot();
        assert!(log.iter().all(|entry| !entry.text.contains(TOKEN)));
        session.detach().await;
    }
    // What was prepared with the tools of a conversation serves this one, and no other.
    let desktop = |token: &str| {
        Some(arco_agent_api::children::ComputerServer::new(
            ToolServer {
                url: "http://127.0.0.1:4777/api/computer-tools".into(),
                token: token.into(),
            },
            std::sync::Arc::new(()),
        ))
    };
    let ready = root.join("warm-session-id");
    fs::write(&ready, "").unwrap();
    let server = Some(ToolServer {
        url: "http://127.0.0.1:4777/api/child-tools".into(),
        token: TOKEN.into(),
    });
    for same in [true, false] {
        let warm = agent.warm_draft(Some(root), None, &allowed);
        ToolServer::with_computer(
            desktop("warm-fixture"),
            ToolServer::offer(server.clone(), warm),
        )
        .await
        .unwrap();
        let prepared = fs::read_to_string(&ready).unwrap();
        let request = StartRequest {
            cwd: root.into(),
            content: vec![text(PROMPT)],
            options: BTreeMap::new(),
        };
        let (sink, _events) = unbounded_channel();
        let start = agent.start(request, sink);
        let session = ToolServer::offer(server.clone().filter(|_| same), start);
        let (session, actual) = ToolServer::launch(desktop("fresh-fixture"), session).await;
        let session = session.unwrap();
        let expected = if same {
            "warm-fixture"
        } else {
            "fresh-fixture"
        };
        assert_eq!(actual.unwrap().server.token, expected);
        assert!(
            session
                .wire_log()
                .snapshot()
                .iter()
                .all(|entry| !entry.text.contains(expected))
        );
        assert_eq!(session.native_id() == prepared, same);
        session.detach().await;
    }
    fs::remove_file(&ready).unwrap();
}

async fn check_rewind(session: &dyn Session, checkpoint: &str) {
    assert_eq!(
        session
            .rewind_files("invalid", true)
            .await
            .unwrap_err()
            .code,
        ErrorCode::BadRequest
    );
    let preview = session.rewind_files(checkpoint, true).await.unwrap();
    assert!(preview.can_rewind && preview.dry_run);
    assert_eq!(preview.files_changed, ["file.rs"]);
    assert_eq!(preview.insertions, Some(2));
    assert_eq!(preview.deletions, Some(1));
    assert!(preview.error.is_none() && preview.skipped_links == 0);
    let applied = session.rewind_files(checkpoint, false).await.unwrap();
    assert!(applied.can_rewind && !applied.dry_run);
    assert!(applied.files_changed.is_empty());
    assert_eq!(applied.skipped_links, 1);
    assert_eq!(applied.insertions, None);
    let unavailable = session.rewind_files(ID, true).await.unwrap();
    assert!(!unavailable.can_rewind && unavailable.dry_run);
    assert_eq!(unavailable.error.as_deref(), Some("No checkpoint"));
    assert!(unavailable.files_changed.is_empty());
    assert_eq!(
        session.side_question("And then?").await.unwrap(),
        "Side answer"
    );
    assert_eq!(
        session.side_question("no answer").await.unwrap_err().code,
        ErrorCode::Internal
    );
}
async fn check_interrupt(session: &dyn Session, receiver: &mut Events) {
    assert!(
        session
            .set_option("model", "haiku")
            .await
            .unwrap()
            .iter()
            .any(|option| option.current_value == "haiku")
    );
    session.set_option("mode", "plan").await.unwrap();
    session.send(vec![text("interrupt me")]).await.unwrap();
    let turn = session.steerable_turn().expect("active Claude prompt");
    assert_eq!(
        session
            .steer("stale", vec![text("must not send")])
            .await
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
    arco_agent_api::SINGLE_SUBMISSION
        .scope((), session.steer(&turn, vec![text("steer this turn")]))
        .await
        .unwrap();
    assert_eq!(session.steerable_turn().as_deref(), Some(turn.as_str()));
    arco_agent_api::ARCO_MESSAGE
        .scope(Default::default(), session.steer(&turn, vec![text(NEWS)]))
        .await
        .unwrap();
    session.interrupt().await.unwrap();
    assert!(session.steerable_turn().is_none());
    let mut steered = 0;
    let (mut news, mut unread) = (None, None);
    let mut cumulative = None;
    loop {
        match next(receiver).await {
            SessionEvent::Usage(usage) => cumulative = usage.total,
            SessionEvent::Unread { item_id } => unread = Some(item_id),
            SessionEvent::Item(item) => {
                if matches!(&item.kind, ItemKind::UserMessage{content, ..} if content == &[text(NEWS)])
                {
                    news = Some(item.id.clone());
                }
                if matches!(&item.kind, ItemKind::UserMessage{content, ..} if content == &[text("steer this turn")])
                {
                    assert_eq!(item.turn_id.as_deref(), Some(turn.as_str()));
                    steered += 1;
                }
                if let ItemKind::TurnEnd {
                    stop_reason: StopReason::Cancelled,
                    usage,
                    ..
                } = item.kind
                {
                    assert_eq!(usage.unwrap().input, Some(8));
                    assert!(item.id.starts_with("turn:") && item.turn_id.is_some());
                    break;
                }
            }
            _ => {}
        }
    }
    assert_eq!(steered, 1);
    assert!(news.is_some() && news == unread);
    assert!(session.steerable_turn().is_none());
    let cumulative = cumulative.unwrap();
    assert_eq!(cumulative.input, Some(22));
    assert_eq!(cumulative.reasoning, Some(2));
}
fn verify_wire(session: &dyn Session) {
    let log = session.wire_log().snapshot();
    assert!(
        log.iter()
            .all(|entry| !entry.text.contains("never-log-this"))
    );
    let spawn: Value = serde_json::from_str(
        &log.iter()
            .find(|entry| entry.direction == RawDirection::Spawn)
            .unwrap()
            .text,
    )
    .unwrap();
    let mut expected = PREFIX.to_vec();
    expected.extend(["--session-id", session.native_id()]);
    assert_eq!(spawn["args"], json!(expected));
    assert_eq!(
        spawn["env"],
        json!({
            "ANTHROPIC_BASE_URL": "<redacted>",
            "CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING": "<redacted>"
        })
    );
    let sent: Vec<Value> = log
        .iter()
        .filter(|entry| entry.direction == RawDirection::Sent)
        .map(|entry| serde_json::from_str(&entry.text).unwrap())
        .collect();
    assert_eq!(sent[0]["request"], json!({"subtype":"initialize"}));
    assert_eq!(
        sent[1]["message"],
        json!({"role":"user","content":[{"type":"text","text":PROMPT}]})
    );
}
fn seed_history(project: &Path, original: &Path) -> (std::path::PathBuf, String) {
    fs::create_dir_all(original).unwrap();
    let side = project.join(ID).join("subagents");
    fs::create_dir_all(&side).unwrap();
    let rows = [
        json!({"type":"user","uuid":"history-user","sessionId":ID,"cwd":original,"entrypoint":"sdk-cli","timestamp":"2026-11-23T00:00:00.100Z","message":{"content":"Initial title"}}),
        json!({"type":"summary","summary":"Generated summary"}),
        json!({"type":"custom-title","customTitle":"Own Title"}),
        json!({"type":"assistant","uuid":ASSISTANT_ID,"message":{"id":"history-api","model":"haiku","content":[{"type":"tool_use","id":"call","name":"Agent","input":{}}]}}),
        json!({"type":"user","uuid":"history-result","message":{"content":[{"type":"tool_result","tool_use_id":"call","content":"done"}]},"toolUseResult":{"agentId":"child"}}),
        json!({"type":"assistant","uuid":"history-inline","isSidechain":true,"agentId":"child","message":{"content":[{"type":"text","text":"inline"}]}}),
        json!({"type":"system","subtype":"compact_boundary","uuid":"compact"}),
    ];
    let content = rows
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let log_path = project.join(format!("{ID}.jsonl"));
    fs::write(&log_path, format!("{content}\n{{\"type\":\"user\"")).unwrap();
    fs::write(side.join("agent-child.jsonl"), rows[5].to_string()
        + "\n"
        + &json!({"type":"assistant","uuid":"history-child","isSidechain":true,"message":{"content":[{"type":"thinking","thinking":"child thoughts"}]}}).to_string()).unwrap();
    fs::write(
        side.join("agent-child.meta.json"),
        r#"{"toolUseId":"call"}"#,
    )
    .unwrap();
    (log_path, content)
}
async fn verify_history(
    agent: &ClaudeAgent,
    original: &Path,
    log_path: &Path,
    content: &str,
) -> Option<String> {
    let list = agent.list(None).await.unwrap();
    assert_eq!(list.sessions.len(), 1);
    let record = &list.sessions[0];
    assert_eq!(record.title, "Own Title");
    assert_eq!(record.preview.as_deref(), Some("Initial title"));
    assert_eq!(record.origin.as_deref(), Some("sdk-cli"));
    assert_eq!(record.source, ThreadSource::Exec);
    assert_eq!(record.cwd.as_deref(), Some(original));
    assert_eq!(record.created_at, Some(1_795_392_000_100));
    let history = agent.read(ID, None).await.unwrap();
    assert_eq!(history.items.len(), 4);
    let anchor = history.items.last().unwrap();
    assert!(matches!(anchor.kind, ItemKind::TurnEnd { .. }));
    assert_eq!(anchor.turn_id.as_deref(), Some(ASSISTANT_ID));
    let ItemKind::ToolCall(call) = &history.items[1].kind else {
        panic!("missing Agent call")
    };
    assert_eq!(call.status, ToolStatus::Completed);
    let children = call.output.as_ref().unwrap()["subagentItems"]
        .as_array()
        .unwrap();
    assert_eq!(children.len(), 2);
    assert_eq!(children[0]["kind"]["text"], "inline");
    assert_eq!(children[1]["kind"]["text"], "child thoughts");
    assert_eq!(
        fs::read_to_string(log_path).unwrap(),
        format!("{content}\n{{\"type\":\"user\"")
    );
    anchor.turn_id.clone()
}
async fn check_resume(agent: &ClaudeAgent, root: &Path, original: &Path) -> Arc<dyn Session> {
    let (sink, _events) = unbounded_channel();
    assert!(agent.resume_option_at_launch("effort"));
    let resumed = agent
        .attach_with_options(
            ID,
            Some(root),
            BTreeMap::from([("effort".into(), "low".into())]),
            sink,
        )
        .await
        .unwrap();
    let log = resumed.wire_log().snapshot();
    let spawn: Value = serde_json::from_str(&log[0].text).unwrap();
    let mut expected = PREFIX.to_vec();
    expected.extend(["--resume", ID, "--effort", "low"]);
    assert_eq!(spawn["args"], json!(expected));
    assert_eq!(spawn["cwd"], json!(original));
    assert!(
        resumed
            .current_options()
            .unwrap()
            .iter()
            .any(|option| option.id == "mode" && option.current_value == "default")
    );
    assert!(
        resumed
            .set_option("mode", "bypassPermissions")
            .await
            .unwrap()
            .iter()
            .any(|option| option.id == "mode" && option.current_value == "bypassPermissions")
    );
    assert!(
        resumed
            .set_option("effort", "high")
            .await
            .unwrap()
            .iter()
            .any(|option| option.id == "effort" && option.current_value == "high")
    );
    assert_eq!(resumed.wire_log().snapshot()[0], log[0]);
    resumed
}
async fn check_forks(agent: &ClaudeAgent, root: &Path, original: &Path, turn: Option<&str>) {
    let (sink, _events) = unbounded_channel();
    assert!(
        agent
            .fork(ID, Some(root), Some("turn-1"), sink)
            .await
            .is_err()
    );
    for turn_id in [None, turn] {
        let (sink, _events) = unbounded_channel();
        let forked = agent.fork(ID, Some(root), turn_id, sink).await.unwrap();
        assert_ne!(forked.native_id(), ID);
        let log = forked.wire_log().snapshot();
        let spawn: Value = serde_json::from_str(&log[0].text).unwrap();
        let mut expected = PREFIX.to_vec();
        expected.extend(["--resume", ID, "--fork-session"]);
        if let Some(turn_id) = turn_id {
            expected.extend(["--resume-session-at", turn_id]);
        }
        expected.extend(["--session-id", forked.native_id()]);
        assert_eq!(spawn["args"], json!(expected));
        assert_eq!(spawn["cwd"], json!(original));
        forked.detach().await;
    }
}
#[path = "scenario/startup.rs"]
mod startup;
