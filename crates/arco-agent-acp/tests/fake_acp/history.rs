use super::*;

pub(super) async fn devin_history_replay() {
    let temp = tempfile::tempdir().unwrap();
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "devin-locked".into()];
    spec.env
        .insert("APPDATA".into(), temp.path().as_os_str().to_owned());
    let locked = AcpAgent::new("devin", "Devin", spec.clone());
    let cwd = env::current_dir().unwrap();
    let error = locked.read("stored", Some(&cwd)).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Busy);
    assert!(error.message.contains("already open in another process"));

    verify_legacy_lock(&mut spec, &cwd).await;

    spec.args[1] = "devin".into();
    let devin = AcpAgent::new("devin", "Devin", spec.clone());
    assert_eq!(
        devin.read("stored", None).await.unwrap_err().code,
        ErrorCode::AuthRequired
    );
    devin.authenticate("devin-browser").await.unwrap();
    let transcript = devin.read("stored", Some(&cwd)).await.unwrap();
    assert!(transcript.replayed);
    assert!(matches!(
        &transcript.items[0].kind,
        ItemKind::UserMessage { content, .. } if *content == [text("old prompt")]
    ));
    assert!(transcript.items.iter().any(|item| {
        matches!(&item.kind, ItemKind::AgentMessage { text, streaming: false }
            if text == &DEVIN_CHUNKS.concat())
    }));

    let (failed, unlisted) = unavailable_devin_agents(&mut spec, &cwd).await;
    spec.args[1] = "startup-failure".into();
    let offline = AcpAgent::new("devin", "Devin", spec);

    let _database = open_devin_fixture(temp.path());

    assert_eq!(
        offline.list(None).await.unwrap().sessions[0].native_id,
        "stored"
    );
    for agent in [&locked, &devin, &failed, &unlisted, &offline] {
        assert_devin_replay(agent).await;
    }
    assert!(offline.wire_log().await.is_none());

    let (sink, _) = mpsc::unbounded_channel();
    assert!(matches!(
        locked.attach("stored", Some(&cwd), sink).await,
        Err(error) if error.code == ErrorCode::Busy
    ));
    locked.shutdown().await;
    devin.shutdown().await;
    failed.shutdown().await;
    unlisted.shutdown().await;
}

async fn verify_legacy_lock(spec: &mut SpawnSpec, cwd: &std::path::Path) {
    spec.args[1] = "devin-legacy-lock".into();
    let legacy = AcpAgent::new("devin", "Devin", spec.clone());
    let error = legacy.read("stored", Some(cwd)).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Busy);
    assert!(error.message.contains("Failed to lock session 'stored'"));
    legacy.shutdown().await;
}

async fn unavailable_devin_agents(
    spec: &mut SpawnSpec,
    cwd: &std::path::Path,
) -> (AcpAgent, AcpAgent) {
    spec.args[1] = "devin-load-error".into();
    let failed = AcpAgent::new("devin", "Devin", spec.clone());
    assert_eq!(
        failed.read("stored", Some(cwd)).await.unwrap_err().code,
        ErrorCode::Internal
    );
    // The agent starts although the session's folder is gone, and the error names the folder.
    let moved = AcpAgent::new("devin", "Devin", spec.clone());
    let gone = cwd.join("no-such-folder");
    let error = moved.read("stored", Some(&gone)).await.unwrap_err();
    assert!(
        error.message.contains("no longer exists") && error.message.contains("no-such-folder"),
        "{}",
        error.message
    );
    moved.shutdown().await;
    spec.args[1] = "devin-list-error".into();
    let unlisted = AcpAgent::new("devin", "Devin", spec.clone());
    assert!(
        unlisted
            .read("stored", None)
            .await
            .unwrap_err()
            .message
            .contains("Failed to list sessions")
    );
    (failed, unlisted)
}

fn open_devin_fixture(home: &std::path::Path) -> rusqlite::Connection {
    let root = home.join("Devin/cli");
    std::fs::create_dir_all(&root).unwrap();
    let db = rusqlite::Connection::open(root.join("sessions.db")).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA wal_autocheckpoint=0;
         CREATE TABLE sessions (id TEXT PRIMARY KEY, main_chain_id INTEGER, title TEXT,
            working_directory TEXT, created_at INTEGER, last_activity_at INTEGER,
            model TEXT, hidden INTEGER);
         CREATE TABLE message_nodes (
            session_id TEXT, node_id INTEGER, parent_node_id INTEGER,
            chat_message TEXT, created_at INTEGER, PRIMARY KEY (session_id, node_id)
         );
         CREATE TABLE tool_call_state (
            session_id TEXT, tool_call_id TEXT, tool_call_json TEXT,
            tool_call_update_json TEXT, PRIMARY KEY (session_id, tool_call_id)
         );
         INSERT INTO sessions VALUES ('stored', 7, 'Saved', 'project', 10, 20, 'fake', 0);",
    )
    .unwrap();
    for (node_id, parent, message) in devin_nodes() {
        db.execute(
            "INSERT INTO message_nodes VALUES ('stored', ?1, ?2, ?3, 10)",
            rusqlite::params![node_id, parent, message.to_string()],
        )
        .unwrap();
    }
    insert_tool_outputs(&db);
    db
}

fn devin_nodes() -> [(i32, Option<i32>, Value); 8] {
    [
        (
            0,
            None,
            json!({"role":"system","content":"private context"}),
        ),
        (
            1,
            Some(0),
            json!({
                "role":"user","content":"two attachments",
                "images":[
                    {"mime_type":"image/png","base64_data":"aW1hZ2Ux"},
                    {"mime_type":"image/png","base64_data":"aW1hZ2Uy"}
                ],
                "metadata":{"created_at":"2026-11-25T12:00:00Z","is_user_input":true,"extensions":{
                    "chisel/acp-content-blocks":[{"type":"text","text":"two attachments"}]
                }}
            }),
        ),
        (
            2,
            Some(1),
            json!({"role":"assistant","content":"off the main chain"}),
        ),
        (
            3,
            Some(1),
            json!({"role":"assistant","tool_calls":[
                {"id":"tool-id","name":"test"},
                {"id":"shell","name":"get_output","arguments":{"shell_id":"job-1"}}
            ]}),
        ),
        (
            4,
            Some(3),
            json!({"role":"tool","tool_call_id":"shell","content":"session_id=sess_child"}),
        ),
        (
            5,
            Some(4),
            json!({"role":"assistant","content":"saved response","metadata":{
                "created_at":"2026-11-25T12:00:03Z",
                "finish_reason":"stop", "request_id":"request",
                "metrics":{"input_tokens":42,"output_tokens":7}
            }}),
        ),
        (
            6,
            Some(5),
            json!({"role":"user","content":"second prompt","metadata":{"is_user_input":true}}),
        ),
        (
            7,
            Some(6),
            json!({"role":"assistant","content":"interrupted"}),
        ),
    ]
}

const OUTPUT_BYTES: usize = 123_943;
fn insert_tool_outputs(db: &rusqlite::Connection) {
    let output = "x".repeat(OUTPUT_BYTES);
    db.execute(
        "INSERT INTO tool_call_state VALUES ('stored', 'tool-id', ?1, ?2)",
        [
            json!({"title":"Long output","kind":"execute"}).to_string(),
            json!({
                "status":"completed",
                "content":[{"type":"content","content":{"type":"text","text":output}}]
            })
            .to_string(),
        ],
    )
    .unwrap();
    db.execute(
        "INSERT INTO tool_call_state VALUES ('stored', 'shell', NULL, '{\"status\":\"completed\"}')",
        [],
    )
    .unwrap();
}

async fn assert_devin_replay(agent: &AcpAgent) {
    let transcript = agent.read("stored", None).await.unwrap();
    let [user, tool, shell, answer, end, _, interrupted] = transcript.items.as_slice() else {
        panic!("expected two historical turns, one completed");
    };
    assert!(
        matches!(&user.kind, ItemKind::UserMessage { content, .. } if
            matches!(content.as_slice(), [
                ContentBlock::Text { text },
                ContentBlock::Image { data: Some(first), .. },
                ContentBlock::Image { data: Some(second), .. },
            ] if text == "two attachments" && first == "aW1hZ2Ux" && second == "aW1hZ2Uy")
        )
    );
    assert!(matches!(&tool.kind, ItemKind::ToolCall(tool) if
        tool.status == ToolStatus::Completed
            && matches!(tool.content.as_slice(),[arco_proto::ToolContent::Text { text }] if text.len()==OUTPUT_BYTES && text.bytes().all(|b|b==b'x'))
    ));
    assert!(matches!(&shell.kind, ItemKind::ToolCall(tool) if
        tool.input.as_ref().unwrap()["shell_id"] == "job-1"
            && tool.content == [arco_proto::ToolContent::Text { text: "session_id=sess_child".into() }]
    ));
    assert!(
        matches!(&answer.kind, ItemKind::AgentMessage { text, streaming: false }
            if text == "saved response")
    );
    assert_eq!(end.ts, answer.ts);
    assert_eq!(end.turn_id, user.turn_id);
    assert_ne!(end.turn_id, interrupted.turn_id);
    assert!(matches!(
        &end.kind,
        ItemKind::TurnEnd {
            stop_reason: StopReason::EndTurn,
            duration_ms: Some(3000),
            usage: Some(usage),
        } if usage.input == Some(42) && usage.output == Some(7)
    ));
}

pub(super) async fn magpie_interrupted_replay() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "magpie-interrupted".into()];
    let agent = AcpAgent::new("magpie", "Magpie", spec);
    let transcript = agent.read("stored", None).await.unwrap();
    let items = &transcript.items;
    assert_eq!(items.len(), 10);
    for (turn, reason) in items
        .as_chunks::<4>()
        .0
        .iter()
        .zip([StopReason::Cancelled, StopReason::Error])
    {
        assert!(turn[0].turn_id.is_some());
        assert!(turn.iter().all(|item| item.turn_id == turn[0].turn_id));
        assert!(
            matches!(&turn[1].kind, ItemKind::AgentMessage { text, streaming:false }
            if text == "partial response")
        );
        assert!(matches!(&turn[2].kind, ItemKind::Notice { text, .. } if text == "interrupted"));
        assert!(
            matches!(turn[3].kind, ItemKind::TurnEnd { stop_reason, .. } if stop_reason == reason)
        );
    }
    assert_ne!(items[3].turn_id, items[4].turn_id);
    assert_ne!(items[7].turn_id, items[8].turn_id);
    assert!(
        matches!(&items[9].kind, ItemKind::AgentMessage { text, .. } if text.starts_with("[cancelled]"))
    );
    agent.shutdown().await;
}

pub(super) async fn magpie_native_replay() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "magpie-history".into()];
    let agent = AcpAgent::new("magpie", "Magpie", spec);
    let transcript = agent.read("stored", None).await.unwrap();
    // Both turns use the same tool ID. Each keeps its own step, in its own place.
    assert_eq!(transcript.items.len(), 6);
    for (items, turn) in transcript
        .items
        .as_chunks::<3>()
        .0
        .iter()
        .zip(["first", "second"])
    {
        assert!(
            items
                .iter()
                .all(|item| item.turn_id.as_deref() == Some(turn))
        );
        assert_eq!(items[0].id, [turn, "user"].join(":"));
        assert!(matches!(&items[1].kind, ItemKind::ToolCall(call)
            if call.title == turn && call.status == ToolStatus::Completed));
        assert!(matches!(
            items[2].kind,
            ItemKind::TurnEnd {
                stop_reason: StopReason::EndTurn,
                ..
            }
        ));
    }
    assert_ne!(transcript.items[1].id, transcript.items[4].id);
    agent.shutdown().await;
}

pub(super) async fn acp_replay_boundaries() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "replay-boundaries".into()];
    let agent = AcpAgent::new("custom", "Custom", spec);
    let transcript = agent.read("stored", None).await.unwrap();
    let [user, answer, end, second, partial, tool] = transcript.items.as_slice() else {
        panic!("expected completed turn and interrupted replay tail");
    };
    assert_eq!(end.turn_id, user.turn_id);
    assert_eq!(end.turn_id, answer.turn_id);
    assert_eq!(tool.turn_id, second.turn_id);
    assert_eq!(partial.turn_id, second.turn_id);
    assert_eq!(end.ts, None);
    assert_eq!(
        arco_agent_api::drift::drain()
            .into_iter()
            .filter(|line| line
                == "Native format drift: custom ACP sessionUpdate (fixture_future_update)")
            .count(),
        1
    );
    assert!(matches!(
        end.kind,
        ItemKind::TurnEnd {
            stop_reason: StopReason::EndTurn,
            duration_ms: None,
            usage: None,
        }
    ));
    agent.shutdown().await;
}

pub(super) async fn kiro_native_history_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let session = temp.path().join(".kiro/sessions/project/sess_fixture");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::write(
        session.join("session.json"),
        include_str!("../fixtures/kiro_session.json"),
    )
    .unwrap();
    let events: Vec<Value> = include_str!("../fixtures/kiro_messages.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let log = session.join("messages.jsonl");
    let write_log = |events: &[Value]| {
        let text = events
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&log, text).unwrap();
    };
    write_log(&events);
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "kiro-history".into()];
    spec.env.insert(
        if cfg!(windows) { "USERPROFILE" } else { "HOME" }.into(),
        temp.path().as_os_str().to_owned(),
    );
    let agent = AcpAgent::new("kiro", "Kiro", spec);
    let listing = agent.list(None).await.unwrap();
    assert_eq!(listing.sessions[0].created_at, Some(1_795_608_000_250));
    assert_eq!(listing.sessions[0].updated_at, 1_795_608_006_000);
    assert!(listing.sessions[0].internal);
    let transcript = agent.read("sess_fixture", None).await.unwrap();
    let [user, answer, end] = transcript.items.as_slice() else {
        panic!("expected native-backed terminal footer");
    };
    assert_eq!(end.ts, Some(1_795_608_006_000));
    assert_eq!(answer.turn_id, user.turn_id);
    assert_eq!(end.turn_id, user.turn_id);
    assert!(matches!(
        end.kind,
        ItemKind::TurnEnd {
            stop_reason: StopReason::EndTurn,
            duration_ms: Some(4242),
            usage: None,
        }
    ));
    write_log(&events[..3]);
    let interrupted = agent.read("sess_fixture", None).await.unwrap();
    assert_eq!(interrupted.items.len(), 2);

    let mut mismatched = events;
    mismatched[0]["payload"]["content"] = json!("different prompt");
    write_log(&mismatched);
    let unmatched = agent.read("sess_fixture", None).await.unwrap();
    assert_eq!(unmatched.items.len(), 2);
    agent.shutdown().await;
}

pub(super) async fn kiro_native_options_and_steering() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "kiro-native-options".into()];
    let agent = AcpAgent::new("kiro", "Kiro", spec);
    assert!(agent.info().await.capabilities.mid_turn_input);
    assert!(agent.snapshot().unwrap().capabilities.mid_turn_input);
    let desired = BTreeMap::from([("permissionPreset".into(), "allow-all".into())]);
    let cwd = env::current_dir().unwrap();
    let prepared = agent.prepare_options(Some(&cwd), &desired).await.unwrap();
    assert_eq!(
        prepared.options.last().unwrap().current_value,
        "native-default"
    );
    let (sink, events) = mpsc::unbounded_channel();
    let mut start = request(vec![text("cancel")]);
    start.options = desired.clone();
    let session = agent.start(start, sink).await.unwrap();
    check_live_options(&session).await;
    let restored = check_restored_session(&session, &agent, &cwd, desired, events).await;
    assert_eq!(
        restored
            .current_options()
            .unwrap()
            .last()
            .unwrap()
            .current_value,
        "native-default"
    );
    restored.detach().await;
    agent.shutdown().await;
}

async fn check_restored_session(
    session: &Arc<dyn arco_agent_api::Session>,
    agent: &AcpAgent,
    cwd: &std::path::Path,
    desired: BTreeMap<String, String>,
    mut events: mpsc::UnboundedReceiver<SessionEvent>,
) -> Arc<dyn arco_agent_api::Session> {
    let (reason, events) = until_end(&mut events).await;
    assert_eq!(reason, StopReason::Cancelled);
    let messages: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::Item(item) => match &item.kind {
                ItemKind::UserMessage { content, .. } => Some(content.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(
        serde_json::to_value(messages).unwrap(),
        json!([[text("cancel")], [text(PROMPT)]])
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event,
                SessionEvent::Item(item) if matches!(&item.kind, ItemKind::Notice {
                    detail: Some(detail), ..
                } if *detail == json!([text("Cancel this steering")]))
            ))
            .count(),
        1
    );
    session.detach().await;
    agent.read("stored", Some(cwd)).await.unwrap();
    let (sink, _events) = mpsc::unbounded_channel();
    let attached = agent
        .attach_with_options("stored", Some(cwd), desired, sink.clone())
        .await
        .unwrap();
    assert_eq!(
        attached
            .current_options()
            .unwrap()
            .last()
            .unwrap()
            .current_value,
        "allow-all"
    );
    attached.detach().await;

    (agent.attach("stored", Some(cwd), sink).await.unwrap()) as _
}

async fn check_live_options(session: &Arc<dyn arco_agent_api::Session>) {
    assert_eq!(
        session
            .current_options()
            .unwrap()
            .last()
            .unwrap()
            .current_value,
        "allow-all"
    );
    assert_eq!(
        session
            .initial_options()
            .unwrap()
            .options
            .last()
            .unwrap()
            .current_value,
        "native-default"
    );
    assert!(!session.can_send_during_turn(&[text(PROMPT)], true));
    assert!(session.can_send_during_turn(&[text(PROMPT)], false));
    assert!(!session.can_send_during_turn(
        &[
            text(PROMPT),
            ContentBlock::File {
                path: "fixture.txt".into(),
                name: None
            }
        ],
        false
    ));
    let turn = session.steerable_turn().expect("Kiro active turn");
    arco_agent_api::SINGLE_SUBMISSION
        .scope((), session.steer(&turn, vec![text(PROMPT)]))
        .await
        .unwrap();
    let blocked = arco_agent_api::SINGLE_SUBMISSION
        .scope(
            (),
            session.send(vec![text("never merge this managed prompt")]),
        )
        .await
        .unwrap_err();
    assert_eq!(blocked.code, arco_proto::rpc::ErrorCode::Busy);
    println!("Managed steering rejected before write");
    session
        .send(vec![text("Cancel this steering")])
        .await
        .unwrap();
    session.interrupt().await.unwrap();
}
