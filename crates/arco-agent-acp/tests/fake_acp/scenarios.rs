use super::*;

pub(super) async fn suites() {
    antigravity_steering().await;
    if env::args().any(|arg| arg == "agy-steer") {
        return;
    }
    if env::args().any(|arg| arg == "managed-steer") {
        return kiro_native_options_and_steering().await;
    }
    devin_history_replay().await;
    acp_replay_boundaries().await;
    magpie_interrupted_replay().await;
    magpie_native_replay().await;
    kiro_native_history_metadata().await;
    kiro_native_options_and_steering().await;
    antigravity_turbo_mode().await;
    magpie_live_permissions().await;
    magpie_steering().await;
    native_quota_command().await;
    cancel_without_reply().await;

    recover_devin_login().await;

    interleaved_messages().await;

    handshake_versions().await;
    dario_catalogue_without_session().await;

    authenticated_session().await;

    redact_spawn_environment().await;

    dynamic_options().await;
    child_tools_come_with_the_session().await;

    reactive_wakeup().await;

    missing_adapter_names_the_installed_cli().await;
    ignore_startup_banner().await;

    println!("ACP fake-agent suites passed");
}

pub(super) const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

async fn magpie_live_permissions() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "magpie".into()];
    let agent = AcpAgent::new("magpie", "Magpie", spec);
    assert!(agent.info().await.capabilities.image_input);
    assert!(!agent.info().await.capabilities.mid_turn_input);
    let catalogue = agent.options_without_session(None).await.unwrap();
    let model = catalogue.options.iter().find(|o| o.id == "model").unwrap();
    assert_eq!(model.choices.len(), 4);
    assert_eq!(model.current_value, "opus");
    for resume in [false, true] {
        let (sink, mut events) = mpsc::unbounded_channel();
        let input = vec![
            text("live mode"),
            ContentBlock::Image {
                mime_type: "image/png".into(),
                data: Some(PNG.into()),
                uri: None,
            },
        ];
        let session = if resume {
            let cwd = env::current_dir().unwrap();
            let session = agent.attach("stored", Some(&cwd), sink).await.unwrap();
            session.send(input).await.unwrap();
            session
        } else {
            agent.start(request(input), sink).await.unwrap()
        };
        let pending = loop {
            if let SessionEvent::Item(item) = events.recv().await.unwrap()
                && let ItemKind::Request(request) = &item.kind
            {
                assert!(request.resolution.is_none());
                break request.request_id.clone();
            }
        };
        let options = session.set_option("mode", "full-access").await.unwrap();
        assert!(
            options
                .iter()
                .any(|o| o.id == "mode" && o.current_value == "full-access")
        );
        let (reason, seen) = until_end(&mut events).await;
        assert_eq!(reason, StopReason::EndTurn);
        let mut resolved = 0;
        let mut image = false;
        for event in seen {
            let SessionEvent::Item(item) = event else {
                continue;
            };
            match &item.kind {
                ItemKind::Request(request) => {
                    assert_eq!(request.request_id, pending);
                    assert_eq!(
                        request.resolution,
                        Some(RequestResolution::Selected {
                            option_id: "allow".into()
                        })
                    );
                    resolved += 1;
                }
                ItemKind::ToolCall(tool) => {
                    image |= matches!(&tool.content[..], [arco_proto::ToolContent::Image { data, .. }] if data==PNG);
                }
                _ => {}
            }
        }
        assert!(image);
        assert_eq!(resolved, 1);
        assert_eq!(
            session
                .respond(&pending, RequestResolution::Cancelled)
                .await
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        session.detach().await;
    }
    agent.shutdown().await;
}

async fn magpie_steering() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "magpie-steering".into()];
    let agent = AcpAgent::new("magpie", "Magpie", spec);
    assert!(agent.info().await.capabilities.mid_turn_input);
    assert!(agent.snapshot().unwrap().capabilities.mid_turn_input);
    for stop in [false, true] {
        let (sink, mut events) = mpsc::unbounded_channel();
        let session = agent
            .start(request(vec![text("working")]), sink)
            .await
            .unwrap();
        let turn = session.steerable_turn().unwrap();
        assert!(!session.can_send_during_turn(&[text("wait")], true));
        session.steer(&turn, vec![text("guide")]).await.unwrap();
        assert_eq!(session.steerable_turn().as_ref(), Some(&turn));
        if stop {
            session.send(vec![text("not read")]).await.unwrap();
            session.interrupt().await.unwrap();
        } else {
            session.send(vec![text("finish")]).await.unwrap();
        }
        let (reason, seen) = until_end(&mut events).await;
        assert_eq!(
            reason,
            if stop {
                StopReason::Cancelled
            } else {
                StopReason::EndTurn
            }
        );
        let users: Vec<_> = seen
            .iter()
            .filter_map(|event| {
                let SessionEvent::Item(item) = event else {
                    return None;
                };
                let ItemKind::UserMessage { content, .. } = &item.kind else {
                    return None;
                };
                assert_eq!(item.turn_id.as_ref(), Some(&turn));
                Some((&item.id, content))
            })
            .collect();
        assert_eq!(users.len(), 3);
        assert_eq!(users[1].1, &[text("guide")]);
        let unread: Vec<_> = seen
            .iter()
            .filter_map(|event| match event {
                SessionEvent::Unread { item_id } => Some(item_id),
                _ => None,
            })
            .collect();
        assert_eq!(unread, if stop { vec![users[2].0] } else { vec![] });
        session.detach().await;
    }
    agent.shutdown().await;
}

async fn antigravity_steering() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "handshake-version".into()];
    let agy = AcpAgent::new("antigravity", "Antigravity", spec);
    assert!(agy.info().await.capabilities.mid_turn_input);
    assert!(agy.snapshot().unwrap().capabilities.mid_turn_input);
    let (sink, mut events) = mpsc::unbounded_channel();
    let session = agy
        .start(request(vec![text("hold first")]), sink)
        .await
        .unwrap();
    let turn = session.steerable_turn().unwrap();
    assert!(!session.can_send_during_turn(&[text("wait")], true));
    let refused = session
        .steer(&turn, vec![text("refused steer")])
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::Busy);
    assert_eq!(session.steerable_turn().as_ref(), Some(&turn));
    assert_eq!(
        session
            .steer("stale", vec![text("never send")])
            .await
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
    arco_agent_api::SINGLE_SUBMISSION
        .scope((), session.steer(&turn, vec![text("second")]))
        .await
        .unwrap();
    assert_eq!(session.steerable_turn().as_ref(), Some(&turn));
    session.send(vec![text("third")]).await.unwrap();
    let (reason, seen) = until_end(&mut events).await;
    assert_eq!(reason, StopReason::EndTurn);
    assert!(session.steerable_turn().is_none());
    let users = seen
        .iter()
        .filter_map(|event| {
            let SessionEvent::Item(item) = event else {
                return None;
            };
            let ItemKind::UserMessage { content, .. } = &item.kind else {
                return None;
            };
            assert_eq!(item.turn_id.as_ref(), Some(&turn));
            Some(content.clone())
        })
        .collect::<Vec<_>>();
    assert_eq!(
        users,
        vec![
            vec![text("hold first")],
            vec![text("second")],
            vec![text("third")]
        ]
    );
    let (sink, mut events) = mpsc::unbounded_channel();
    let session = agy
        .start(request(vec![text("hold first")]), sink)
        .await
        .unwrap();
    let turn = session.steerable_turn().unwrap();
    let result = tokio::select! {
        stopped = session.steer(&turn, vec![text("cancel")]) => stopped,
        _ = session.release_steer_on_stop() => panic!("stop waiter returned early"),
    };
    assert_eq!(result.unwrap_err().code, ErrorCode::DeliveryUnknown);
    session.interrupt().await.unwrap();
    let (reason, seen) = until_end(&mut events).await;
    assert_eq!(reason, StopReason::Cancelled);
    assert_eq!(seen.iter().filter(|e| matches!(e, SessionEvent::Item(i) if matches!(i.kind, ItemKind::UserMessage { .. }))).count(), 1);
    let (sink, mut events) = mpsc::unbounded_channel();
    let session = agy
        .start(request(vec![text("hold first")]), sink)
        .await
        .unwrap();
    stop_takes_no_more_input(&session).await;
    assert_eq!(until_end(&mut events).await.0, StopReason::Cancelled);
    agy.shutdown().await;
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "handshake-version".into()];
    let custom = AcpAgent::new("custom", "Custom", spec).with_mid_turn_input(true);
    let (sink, mut events) = mpsc::unbounded_channel();
    let session = custom
        .start(request(vec![text("hold first")]), sink)
        .await
        .unwrap();
    let turn = session.steerable_turn().unwrap();
    arco_agent_api::SINGLE_SUBMISSION
        .scope((), session.steer(&turn, vec![text("third")]))
        .await
        .unwrap();
    let (reason, _) = until_end(&mut events).await;
    assert_eq!(reason, StopReason::EndTurn);
    custom.shutdown().await;
    println!("Antigravity steering chain passed");
}

/// The agent can take a while to stop, and must not go on with something that comes meanwhile.
async fn stop_takes_no_more_input(session: &Arc<dyn arco_agent_api::Session>) {
    let turn = session.steerable_turn().unwrap();
    session.interrupt().await.unwrap();
    assert_eq!(session.steerable_turn(), None);
    assert!(!session.can_send_during_turn(&[text("never send")], false));
    let late = session.steer(&turn, vec![text("never send")]).await;
    assert_eq!(late.unwrap_err().code, ErrorCode::Busy);
}

async fn cancel_without_reply() {
    let silent = agent("cancel-timeout").with_mid_turn_input(true);
    let (sink, mut events) = mpsc::unbounded_channel();
    let session = silent
        .start(request(vec![text("cancel")]), sink)
        .await
        .unwrap();
    stop_takes_no_more_input(&session).await;
    let (reason, _) = tokio::time::timeout(Duration::from_secs(35), until_end(&mut events))
        .await
        .unwrap();
    assert_eq!(reason, StopReason::Cancelled);
    silent.shutdown().await;
}

async fn recover_devin_login() {
    let failure = agent("startup-failure").info().await.error.unwrap();
    assert!(
        failure.contains("71")
            && failure.contains("duplicate --process-model")
            && failure.contains("failed before initialize"),
        "{failure}"
    );
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "devin".into()];
    spec.env.insert("APPDATA".into(), "".into());
    let devin = AcpAgent::new("devin", "Devin", spec);
    assert_eq!(devin.info().await.auth.state, AuthState::Required);
    assert!(!devin.recover_auth().await.unwrap());
    devin.authenticate("devin-browser").await.unwrap();
    assert_eq!(devin.process_auth(), Some(AuthState::Ok));
    devin.shutdown().await;
    assert_eq!(devin.process_auth(), None);
    let (sink, _) = mpsc::unbounded_channel();
    assert!(
        matches!(devin.attach("stored", None, sink.clone()).await, Err(error) if error.code == ErrorCode::AuthRequired)
    );
    assert!(devin.recover_auth().await.unwrap());
    let recovered = devin.attach("stored", None, sink).await.unwrap();
    recovered.detach().await;
    devin.shutdown().await;
}

async fn dario_catalogue_without_session() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "dario-options".into()];
    let agent = AcpAgent::new("dario", "Dario", spec).with_handshake_version();
    agent
        .warm_draft(None, None, &BTreeMap::new())
        .await
        .unwrap();
    assert!(agent.runtime_running());
    assert!(agent.info().await.error.is_none());
    assert_eq!(agent.process_auth(), Some(AuthState::Ok));
    let catalog = agent.options_without_session(None).await.unwrap();
    assert!(
        catalog
            .options
            .iter()
            .any(|o| o.id == "model" && o.choices.len() == 2)
    );
    assert!(
        catalog
            .options
            .iter()
            .any(|o| o.id == "mode" && o.current_value == "default")
    );
    let entries = agent.wire_log().await.unwrap().snapshot();
    assert!(
        !entries
            .iter()
            .any(|e| e.text.contains("session/new") || e.text.contains("session/prompt"))
    );
    agent.shutdown().await;
    assert_eq!(agent.process_auth(), None);
}

async fn handshake_versions() {
    for (scenario, expected) in [("handshake-version", Some("1.5.30")), ("auth", None)] {
        let mut spec = SpawnSpec::new(env::current_exe().unwrap());
        spec.args = vec!["--agent".into(), scenario.into()];
        let wrapped = AcpAgent::new("dario", "Dario", spec).with_handshake_version();
        let (one, two) = tokio::join!(wrapped.info(), wrapped.info());
        assert!(one.error.is_none());
        assert_eq!(one.version.as_deref(), expected);
        assert_eq!(two.version, one.version);
        assert!(one.auth.account.is_none());
        wrapped.shutdown().await;
    }
    for (scenario, expected) in [("handshake-version", "1.5.30"), ("auth", "fake-acp 1.0")] {
        let mut spec = SpawnSpec::new(env::current_exe().unwrap());
        spec.args = vec!["--agent".into(), scenario.into()];
        let agy = AcpAgent::new("antigravity", "Antigravity", spec);
        let (one, two) = tokio::join!(agy.info(), agy.info());
        assert_eq!(one.version.as_deref(), Some(expected));
        assert_eq!(two.version, one.version);
        assert_eq!(one.auth.email.as_deref(), Some("me@example.test"));
        if scenario == "handshake-version" {
            assert_eq!(one.auth.account.as_deref(), Some("Google AI Pro"));
            agy.authenticate("test").await.unwrap();
            let info = agy.info().await;
            assert_eq!(info.auth.account.as_deref(), Some("Google AI Ultra · 20x"));
            assert_eq!(info.auth.email, one.auth.email);
            let log = agy.wire_log().await.unwrap();
            assert!(
                log.snapshot()
                    .iter()
                    .all(|entry| !entry.text.contains("me@example.test"))
            );
        } else {
            assert!(one.auth.account.is_none());
        }
        agy.shutdown().await;
    }
}

async fn redact_spawn_environment() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "env".into()];
    spec.env
        .insert("ARCO_FAKE_ACP_VALUE".into(), "synthetic secret".into());
    let custom = AcpAgent::new("custom", "Custom ACP", spec);
    assert!(custom.info().await.error.is_none());
    let entries = custom.wire_log().await.unwrap().snapshot();
    let spawn: Value = serde_json::from_str(&entries[0].text).unwrap();
    assert_eq!(spawn["env"]["ARCO_FAKE_ACP_VALUE"], "<redacted>");
    assert!(
        entries
            .iter()
            .any(|entry| entry.text.contains("\"initialize\""))
    );
    assert!(
        entries
            .iter()
            .all(|entry| !entry.text.contains("synthetic secret"))
    );
    custom.shutdown().await;
}

async fn reactive_wakeup() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "reactive-wakeup".into()];
    let reactive = AcpAgent::new("antigravity", "Antigravity", spec);
    let (sink, mut events) = mpsc::unbounded_channel();
    let wake_session = reactive
        .start(request(vec![text("wake-after-end")]), sink)
        .await
        .unwrap();
    let (reason, _) = until_end(&mut events).await;
    assert_eq!(reason, StopReason::EndTurn);

    let (second_reason, seen) = until_end(&mut events).await;
    assert_eq!(second_reason, StopReason::EndTurn);
    assert!(seen.iter().any(|event| matches!(
        event,
        SessionEvent::Item(item)
            if matches!(&item.kind, ItemKind::AgentMessage { text, streaming: false } if text == "1. First item\n2. Second item")
    )));
    let follow = wake_session.send(vec![text("follow-up")]).await;
    assert!(
        follow.is_ok(),
        "unexpected error after reactive wakeup: {follow:?}"
    );
    let (third_reason, _) = until_end(&mut events).await;
    assert_eq!(third_reason, StopReason::EndTurn);
    wake_session.detach().await;
    reactive.shutdown().await;
}

async fn missing_adapter_names_the_installed_cli() {
    // The system shell stands in for an installed CLI whose adapter is missing.
    let agent =
        |cli| AcpAgent::new("pi", "Pi", SpawnSpec::new("arco-missing-acp")).with_adapted_cli(cli);
    let found = agent(if cfg!(windows) { "cmd" } else { "sh" });
    let hint = "Pi is installed, but Arco also needs its ACP adapter. \
                Run: npm install -g arco-missing-acp";
    assert_eq!(found.snapshot().unwrap().error.as_deref(), Some(hint));
    assert_eq!(found.info().await.error.as_deref(), Some(hint));
    let absent = agent("arco-missing-cli").snapshot().unwrap();
    assert!(!absent.installed);
    assert_eq!(
        absent.error.as_deref(),
        Some("ACP binary not found: arco-missing-acp")
    );
}

async fn ignore_startup_banner() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "startup-banner".into()];
    let banner_agent = AcpAgent::new("pi", "Pi", spec);
    let (sink, mut events) = mpsc::unbounded_channel();
    let banner_session = banner_agent
        .start(request(vec![text("hello-pi")]), sink)
        .await
        .unwrap();
    let (banner_reason, banner_seen) = until_end(&mut events).await;
    assert_eq!(banner_reason, StopReason::EndTurn);
    assert!(banner_seen.iter().any(|event| matches!(
        event,
        SessionEvent::Item(item)
            if matches!(&item.kind, ItemKind::AgentMessage { text, streaming: false } if text == "Real pi answer.")
    )));
    assert!(!banner_seen.iter().any(|event| matches!(
        event,
        SessionEvent::Item(item)
            if matches!(&item.kind, ItemKind::AgentMessage { text, .. } if text.contains("pi v1.7.0"))
    )));
    banner_session.detach().await;
    banner_agent.shutdown().await;
}

async fn interleaved_messages() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "devin".into()];
    spec.env.insert("APPDATA".into(), "".into());
    spec.env
        .insert("ARCO_FAKE_DEVIN_LOGGED_IN".into(), "1".into());
    let devin = AcpAgent::new("devin", "Devin", spec);
    assert_eq!(devin.info().await.auth.state, AuthState::Ok);
    assert_eq!(devin.process_auth(), Some(AuthState::Unknown));
    assert!(!devin.recover_auth().await.unwrap());
    assert!(matches!(
        devin.read("stored", None).await,
        Err(error) if error.code == ErrorCode::AuthRequired
    ));
    assert_eq!(devin.info().await.auth.state, AuthState::Required);
    assert!(devin.recover_auth().await.unwrap());
    assert_eq!(devin.process_auth(), Some(AuthState::Ok));
    let transcript = devin.read("stored", None).await.unwrap();
    let messages: Vec<_> = transcript
        .items
        .iter()
        .filter_map(|item| match &item.kind {
            ItemKind::AgentMessage { text, streaming } => {
                assert!(!streaming);
                Some(text.as_str())
            }
            _ => None,
        })
        .collect();
    let expected = [DEVIN_CHUNKS.concat(), "Separate message".into()];
    assert_eq!(messages, expected);
    let (sink, mut events) = mpsc::unbounded_channel();
    let session = devin
        .start(request(vec![text("interleaved")]), sink)
        .await
        .unwrap();
    let (reason, events) = until_end(&mut events).await;
    assert_eq!(reason, StopReason::EndTurn);
    assert_interleaved_messages(&events, expected);
    session.detach().await;
    devin.shutdown().await;
}

fn assert_interleaved_messages(events: &[SessionEvent], expected: [String; 2]) {
    let deltas: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(deltas, DEVIN_CHUNKS[1..]);
    let finalized: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::Item(item) => match &item.kind {
                ItemKind::AgentMessage {
                    text,
                    streaming: false,
                } => Some(text.as_str()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(finalized, expected);
}

async fn authenticated_session() {
    let agent = Arc::new(agent("auth"));
    verify_authentication(&agent).await;
    let (sink, mut events) = mpsc::unbounded_channel();
    let session = agent
        .start(
            request(vec![
                text(PROMPT),
                ContentBlock::Image {
                    mime_type: "image/png".into(),
                    data: Some("AAAA".into()),
                    uri: None,
                },
                ContentBlock::File {
                    path: "hello #.txt".into(),
                    name: None,
                },
            ]),
            sink,
        )
        .await
        .unwrap();
    assert_eq!(session.native_id(), "new-1");
    assert_eq!(
        session.initial_options().unwrap().options[0].current_value,
        "cheap"
    );
    let (reason, seen) = until_end(&mut events).await;
    assert_eq!(reason, StopReason::EndTurn);
    assert!(
        seen.iter()
            .any(|event| matches!(event, SessionEvent::TextDelta { delta, .. } if delta == "K"))
    );
    assert!(
        seen.iter()
            .any(|event| matches!(event, SessionEvent::Usage(usage)
        if usage.last_turn.as_ref().unwrap().context_used == Some(4)
            && usage.output_speed.and_then(|sample| sample.per_second()) == Some(50.)))
    );
    assert!(
        seen.iter()
            .any(|event| matches!(event, SessionEvent::Title(title) if title == "New title"))
    );
    assert!(seen.iter().any(|event| matches!(event, SessionEvent::Item(item) if matches!(&item.kind, ItemKind::AgentMessage { text, streaming: false } if text == "OK"))));
    assert_eq!(
        session.set_option("model", "other").await.unwrap()[0].current_value,
        "other"
    );
    answer_tool_requests(session.as_ref(), &mut events).await;
    verify_session_isolation(&agent, session.as_ref(), &mut events).await;
    session.send(vec![text("crash")]).await.unwrap();
    while !matches!(
        events.recv().await.unwrap(),
        SessionEvent::Closed { error: Some(_) }
    ) {}
    assert_eq!(agent.info().await.auth.state, AuthState::Ok);
    agent.authenticate("test").await.unwrap();
    agent.prepare_options(None, &BTreeMap::new()).await.unwrap();
    agent.shutdown().await;
}

async fn verify_authentication(agent: &AcpAgent) {
    let info = agent.info().await;
    assert_eq!(info.version.as_deref(), Some("fake-acp 1.0"));
    assert_eq!(info.auth.state, AuthState::Ok);
    assert_eq!(info.auth.methods[0].id, "test");
    assert_eq!(
        agent.list(None).await.unwrap().sessions[0].updated_at,
        1_795_392_000_250
    );
    assert_eq!(agent.info().await.auth.state, AuthState::Ok);
    assert!(
        agent
            .options(None, &BTreeMap::new())
            .await
            .unwrap()
            .options
            .is_empty()
    );
    assert_eq!(agent.info().await.auth.state, AuthState::Ok);
    assert_eq!(
        agent
            .prepare_options(None, &BTreeMap::new())
            .await
            .unwrap_err()
            .code,
        ErrorCode::AuthRequired
    );
    assert_eq!(agent.info().await.auth.state, AuthState::Required);
    agent.authenticate("test").await.unwrap();
    assert_eq!(agent.info().await.auth.state, AuthState::Ok);
    let options = agent.prepare_options(None, &BTreeMap::new()).await.unwrap();
    assert_eq!(options.options[0].choices[0].group.as_deref(), Some("Fast"));
    assert_eq!(options.commands[0].name, "help");
    agent.prepare_options(None, &BTreeMap::new()).await.unwrap();
}

async fn answer_tool_requests(
    session: &dyn arco_agent_api::Session,
    events: &mut mpsc::UnboundedReceiver<SessionEvent>,
) {
    session.send(vec![text("Interact")]).await.unwrap();
    let mut tool = Vec::new();
    loop {
        if let SessionEvent::Item(item) = events.recv().await.unwrap() {
            match item.kind {
                ItemKind::Request(request) if request.resolution.is_none() => {
                    let resolution = match request.body {
                        RequestBody::Permission { .. } => {
                            let invalid = RequestResolution::Selected {
                                option_id: "invalid".into(),
                            };
                            assert_eq!(
                                session
                                    .respond(&request.request_id, invalid)
                                    .await
                                    .unwrap_err()
                                    .code,
                                ErrorCode::BadRequest
                            );
                            RequestResolution::Selected {
                                option_id: "once".into(),
                            }
                        }
                        RequestBody::Questions { .. } => RequestResolution::Answered {
                            answers: BTreeMap::from([("confirm".into(), vec!["true".into()])]),
                        },
                    };
                    session
                        .respond(&request.request_id, resolution)
                        .await
                        .unwrap();
                }
                ItemKind::ToolCall(call) => {
                    assert_eq!(item.id, "tool:tool-1");
                    assert_eq!(call.title, "Read file");
                    assert_eq!(call.locations[0].line, Some(1));
                    tool.push(call.status);
                }
                ItemKind::TurnEnd { .. } => break,
                _ => {}
            }
        }
    }
    assert_eq!(
        tool,
        [
            ToolStatus::Pending,
            ToolStatus::InProgress,
            ToolStatus::Completed
        ]
    );
}

async fn verify_session_isolation(
    agent: &AcpAgent,
    session: &dyn arco_agent_api::Session,
    events: &mut mpsc::UnboundedReceiver<SessionEvent>,
) {
    let transcript = agent.read("stored", None).await.unwrap();
    assert_eq!(transcript.items.len(), 2);
    assert!(
        matches!(&transcript.items[1].kind, ItemKind::AgentMessage { text, streaming: false } if text == "old answer")
    );
    let (other_sink, mut other_events) = mpsc::unbounded_channel();
    let attached = agent.attach("stored", None, other_sink).await.unwrap();
    assert!(!Arc::ptr_eq(&session.wire_log(), &attached.wire_log()));
    let log = attached.wire_log().snapshot();
    assert_eq!(log[0].direction, arco_proto::RawDirection::Spawn);
    assert!(
        log.iter()
            .any(|entry| entry.text.contains("\"initialize\""))
    );
    assert!(
        log.iter()
            .any(|entry| entry.text.contains("\"session/resume\""))
    );
    assert!(log.iter().all(|entry| !entry.text.contains("new-1")
        && !entry.text.contains("\"session/list\"")
        && !entry.text.contains("old prompt")));
    assert!(
        std::iter::from_fn(|| other_events.try_recv().ok())
            .all(|event| !matches!(event, SessionEvent::Item(_)))
    );
    attached.send(vec![text("cancel")]).await.unwrap();
    attached.interrupt().await.unwrap();
    let (_, attached_events) = until_end(&mut other_events).await;
    attached.detach().await;

    session.send(vec![text("cancel")]).await.unwrap();
    assert_eq!(
        session.send(vec![text("cancel")]).await.unwrap_err().code,
        ErrorCode::Busy
    );
    session.interrupt().await.unwrap();
    let (reason, original_events) = until_end(events).await;
    assert_eq!(reason, StopReason::Cancelled);
    let user_id = |events: &[SessionEvent]| {
        events
            .iter()
            .find_map(|event| match event {
                SessionEvent::Item(item) if matches!(item.kind, ItemKind::UserMessage { .. }) => {
                    Some(item.id.clone())
                }
                _ => None,
            })
            .unwrap()
    };
    assert_ne!(user_id(&attached_events), user_id(&original_events));
    assert_ne!(user_id(&attached_events), transcript.items[0].id);
}

async fn dynamic_options() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "dynamic-options".into()];
    let dynamic = AcpAgent::new("dynamic", "Dynamic ACP", spec);
    let base = dynamic
        .prepare_options(None, &BTreeMap::new())
        .await
        .unwrap();
    assert_eq!(base.options.len(), 1);
    assert_eq!(base.options[0].current_value, "auto");

    let pro = dynamic
        .prepare_options(None, &BTreeMap::from([("model".into(), "pro".into())]))
        .await
        .unwrap();
    assert!(pro.options.iter().any(|o| o.id == "effortLevel"));

    let (sink, _events) = mpsc::unbounded_channel();
    let rejected = dynamic
        .start(
            StartRequest {
                cwd: env::current_dir().unwrap(),
                content: vec![text("stale-model-must-not-send")],
                options: BTreeMap::from([("model".into(), "retired".into())]),
            },
            sink,
        )
        .await;
    assert!(matches!(rejected, Err(error) if error.code == ErrorCode::BadRequest));
    let log = dynamic.wire_log().await.unwrap().snapshot();
    assert!(
        !log.iter()
            .any(|entry| entry.text.contains("stale-model-must-not-send"))
    );
    reset_model(&dynamic).await;
    ordered_options(&dynamic).await;
    dynamic.shutdown().await;
}

/// The fake checks that only the second session comes with the tools.
async fn child_tools_come_with_the_session() {
    let desktop = |token: &str| {
        Some(arco_agent_api::children::ComputerServer::new(
            ToolServer {
                url: "http://127.0.0.1:4777/api/computer-tools".into(),
                token: token.into(),
            },
            std::sync::Arc::new(()),
        ))
    };
    let agent = agent("child-tools");
    let choice = |options: &[arco_proto::ConfigOption]| {
        let mut options = options.iter();
        let choice = options.find(|option| option.id == CHILD_SESSIONS_OPTION);
        choice.unwrap().current_value.clone()
    };
    let start = async |allow: bool| {
        let mut request = request(vec![text("hi")]);
        let server = ToolServer {
            url: TOOLS.into(),
            token: TOKEN.into(),
        };
        if allow {
            let id = CHILD_SESSIONS_OPTION.into();
            request.options.insert(id, "enabled".into());
        }
        let (sink, mut events) = mpsc::unbounded_channel();
        let start = agent.start(request, sink);
        let session = ToolServer::offer(allow.then_some(server), start);
        let session =
            ToolServer::with_computer(allow.then(|| desktop("acp-fixture")).flatten(), session)
                .await
                .unwrap();
        until_end(&mut events).await;
        let shown = choice(&session.current_options().unwrap());
        session.detach().await;
        shown
    };
    assert_eq!(start(false).await, "disabled");
    assert_eq!(start(true).await, "enabled");
    // The next conversation starts without them.
    assert_eq!(start(false).await, "disabled");
    let log = agent.wire_log().await.unwrap().snapshot();
    assert!(
        log.iter()
            .all(|entry| !entry.text.contains(TOKEN) && !entry.text.contains("acp-fixture"))
    );
    agent.shutdown().await;
    // What was prepared with the tools of a conversation serves this one, and no other.
    let agent = self::agent("child-tools");
    let sessions = async || {
        let log = agent.wire_log().await.unwrap().snapshot();
        let new = log
            .iter()
            .filter(|entry| entry.text.contains("\"session/new\""));
        new.count()
    };
    let server = Some(ToolServer {
        url: TOOLS.into(),
        token: TOKEN.into(),
    });
    agent.info().await;
    // The fake expects the tools with its second session.
    agent.prepare_options(None, &BTreeMap::new()).await.unwrap();
    let none = BTreeMap::new();
    let prepare = agent.prepare_options(None, &none);
    ToolServer::with_computer(
        desktop("acp-fixture"),
        ToolServer::offer(server.clone(), prepare),
    )
    .await
    .unwrap();
    assert_eq!(sessions().await, 2);
    let (sink, mut events) = mpsc::unbounded_channel();
    let start = agent.start(request(vec![text("hi")]), sink);
    let (session, selected) =
        ToolServer::launch(desktop("new-fixture"), ToolServer::offer(server, start)).await;
    let session = session.unwrap();
    assert_eq!(selected.unwrap().server.token, "acp-fixture");
    until_end(&mut events).await;
    assert_eq!(sessions().await, 2);
    // The user is not asked about these tools again, but about one that another server names alike.
    session.send(vec![text("delegate")]).await.unwrap();
    let request = loop {
        if let SessionEvent::Item(item) = events.recv().await.unwrap()
            && let ItemKind::Request(request) = item.kind
        {
            break request;
        }
    };
    assert_eq!(request.title, "other: arco start child");
    let no = RequestResolution::Selected {
        option_id: "no".into(),
    };
    session.respond(&request.request_id, no).await.unwrap();
    until_end(&mut events).await;
    session.detach().await;
    agent.shutdown().await;
}

async fn reset_model(dynamic: &AcpAgent) {
    let (sink, mut events) = mpsc::unbounded_channel();
    let reset_session = dynamic
        .start(
            StartRequest {
                cwd: env::current_dir().unwrap(),
                content: vec![text("hi")],
                options: BTreeMap::new(),
            },
            sink,
        )
        .await
        .unwrap();
    let initial = reset_session.initial_options().unwrap();
    assert_eq!(initial.options.len(), 1);
    assert_eq!(initial.options[0].current_value, "auto");
    let mut final_model = None;
    while let Some(event) = events.recv().await {
        match event {
            SessionEvent::Options(options) => {
                final_model = options
                    .into_iter()
                    .find(|o| o.id == "model")
                    .map(|o| o.current_value);
            }
            SessionEvent::Item(item) if matches!(item.kind, ItemKind::TurnEnd { .. }) => break,
            _ => {}
        }
    }
    assert_eq!(final_model.as_deref(), Some("auto"));
    reset_session.detach().await;
}

async fn ordered_options(dynamic: &AcpAgent) {
    let (sink, mut events) = mpsc::unbounded_channel();
    let ordered = dynamic
        .start(
            StartRequest {
                cwd: env::current_dir().unwrap(),
                content: vec![text("hi")],
                options: BTreeMap::from([
                    ("effortLevel".into(), "high".into()),
                    ("model".into(), "pro".into()),
                ]),
            },
            sink,
        )
        .await
        .unwrap();
    let mut saw_high = false;
    while let Some(event) = events.recv().await {
        match event {
            SessionEvent::Options(options) => {
                if options
                    .iter()
                    .any(|o| o.id == "effortLevel" && o.current_value == "high")
                {
                    saw_high = true;
                }
            }
            SessionEvent::Item(item) if matches!(item.kind, ItemKind::TurnEnd { .. }) => break,
            _ => {}
        }
    }
    assert!(saw_high);
    ordered.detach().await;
}
