use super::*;

pub(super) async fn test_live_model_refresh() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args.push("refresh-live-models".into());
    let agent = CodexAgent::from_spec(Some(spec));
    let (sink, _events) = mpsc::unbounded_channel();
    let session = agent.attach("live-catalog", None, sink).await.unwrap();
    let before = session.current_options().unwrap();
    let offers_new_model = |options: &[arco_proto::ConfigOption]| {
        options.iter().any(|option| {
            option.id == "model"
                && option
                    .choices
                    .iter()
                    .any(|choice| choice.value == "new-model")
        })
    };
    assert!(!offers_new_model(&before));
    assert!(session.set_option("model", "not-advertised").await.is_err());
    assert_eq!(session.current_options().unwrap(), before);
    let error = session
        .set_option("model", "refused-model")
        .await
        .unwrap_err();
    assert!(error.message.contains("Fixture refused"));
    assert_eq!(session.current_options().unwrap(), before);
    let menu = agent.options(None, &BTreeMap::new()).await.unwrap();
    assert!(offers_new_model(&menu.options));
    let updated = session.set_option("model", "new-model").await.unwrap();
    assert!(
        updated
            .iter()
            .any(|o| o.id == "model" && o.current_value == "new-model")
    );
    assert!(
        updated
            .iter()
            .any(|o| o.id == "effort" && o.current_value == "high")
    );
    assert_eq!(
        arco_agent_api::reviewed_access(&before),
        arco_agent_api::reviewed_access(&updated)
    );
    assert!(session.set_option("model", "not-advertised").await.is_err());
    assert_eq!(session.current_options().unwrap(), updated);
    session.detach().await;
    agent.shutdown().await;
    println!("Codex live model refresh fixture passed");
}

pub(super) async fn test_adapter() {
    if !env::args().any(|arg| arg == "managed-steer") {
        test_turn_recovery("recovery").await;
        test_turn_recovery("race").await;
        test_warm_and_parallel_catalog().await;
        test_info_rate_limits().await;
        settings::exercise().await;
    }
    let agent = CodexAgent::new(Some(env::current_exe().unwrap()));
    authenticate(&agent).await;
    check_catalog(&agent).await;
    let cwd = PathBuf::from("scratch");
    let (first, mut events) = start_first(&agent, &cwd).await;
    let (sink, mut other_events) = mpsc::unbounded_channel();
    let second = agent
        .start(
            StartRequest {
                cwd: cwd.clone(),
                options: BTreeMap::new(),
                content: vec![text("other")],
            },
            sink,
        )
        .await
        .unwrap();
    check_event_order(first.as_ref(), second.as_ref(), &mut other_events).await;
    check_start_options(&agent, cwd).await;
    approve_command(first.as_ref(), &mut events).await;
    check_command_output(&mut events).await;
    let refreshed = agent.options(None, &BTreeMap::new()).await.unwrap();
    assert!(
        refreshed
            .options
            .iter()
            .any(|o| o.id == "model" && o.choices.iter().any(|c| c.value == "new-model"))
    );
    assert!(
        first
            .current_options()
            .unwrap()
            .iter()
            .all(|o| o.id != "model" || o.choices.iter().all(|c| c.value != "new-model"))
    );
    let applied = first.set_option("model", "new-model").await.unwrap();
    assert!(
        applied
            .iter()
            .any(|o| o.id == "model" && o.current_value == "new-model")
    );
    assert!(
        applied
            .iter()
            .any(|o| o.id == "approvalPolicy" && o.current_value == "untrusted")
    );
    // The report of the change before arrives ahead of the answer to this one.
    let applied = first.set_option("model", "fixture").await.unwrap();
    assert!(
        applied
            .iter()
            .any(|o| o.id == "model" && o.current_value == "fixture")
    );
    change_options(first.as_ref()).await;
    interrupt_steering(first.as_ref(), &mut events).await;
    verify_saved_thread(&agent).await;
    loop {
        if let SessionEvent::Closed { error } = recv(&mut other_events).await {
            assert!(error.is_some());
            break;
        }
    }
    assert!(agent.info().await.error.is_none());
    agent.shutdown().await;
    println!("Codex app-server fixture passed");
}

async fn authenticate(agent: &CodexAgent) {
    let info = agent.info().await;
    assert_eq!(info.version.as_deref(), Some("0.169.0"));
    assert_eq!(info.auth.state, AuthState::Ok);
    assert_eq!(info.auth.account.as_deref(), Some("ChatGPT Pro"));
    assert_eq!(info.auth.provider.as_deref(), Some("magpie"));
    assert_eq!(info.auth.endpoint.as_deref(), Some("http://127.0.0.1:3425"));
    assert_eq!(info.auth.methods[0].id, "chatgpt");
    assert_eq!(info.auth.email.as_deref(), Some("me@example.test"));
    assert!(info.auth.can_sign_out);

    let sign_in = agent.authenticate("chatgptDeviceCode").await.unwrap();
    let answer = sign_in.answer();
    assert_eq!(answer.code.as_deref(), Some("fake-code"));
    assert_eq!(answer.url.as_deref(), Some("https://example.test/device"));
    // The user gives up, and Codex is told.
    drop(sign_in);

    let sign_in = agent.authenticate("chatgpt").await.unwrap();
    let page = sign_in.answer().url;
    assert_eq!(page.as_deref(), Some("https://example.test/auth"));
    sign_in.wait().await.unwrap();
    let refused = agent.authenticate("chatgpt").await.unwrap();
    let error = refused.wait().await.unwrap_err();
    assert_eq!(error.message, "This workspace is not allowed");
    assert!(agent.authenticate("apiKey").await.is_err());
    assert_eq!(agent.sign_out(None).await.unwrap(), None);
}

async fn check_catalog(agent: &CodexAgent) {
    let options = agent.options(None, &BTreeMap::new()).await.unwrap().options;
    let choices = BTreeMap::from([("model".into(), "alternative".into())]);
    let preview = agent.options(None, &choices).await.unwrap();
    let effort = preview
        .options
        .iter()
        .find(|option| option.id == "effort")
        .unwrap();
    assert_eq!(effort.choices[0].value, "high");
    let speed = preview
        .options
        .iter()
        .find(|option| option.id == "serviceTier")
        .unwrap();
    assert_eq!(speed.current_value, "default");
    assert_eq!(
        speed
            .choices
            .iter()
            .map(|choice| (choice.value.as_str(), choice.name.as_str()))
            .collect::<Vec<_>>(),
        [("default", "Standard"), ("priority", "Fast")]
    );
    assert_eq!(speed.choices[1].description.as_deref(), Some("2x speed"));
    assert!(
        options
            .iter()
            .any(|option| option.id == "model" && option.choices.len() == 2)
    );
    assert!(
        options.iter().all(|option| option.id != "serviceTier"),
        "a model without service tiers offers no speed choice"
    );
    assert!(options.iter().any(|option| option.id == "permissions"
        && option.current_value == ":read-only"
        && option.choices.len() == 2
        && option.choices[0].name == "Read only"));
    assert!(options.iter().any(|option| {
        option.id == "approvalPolicy"
            && option.current_value == "on-request"
            && option
                .choices
                .iter()
                .any(|choice| choice.value == "never" && choice.danger)
    }));
    assert!(
        options
            .iter()
            .any(|option| option.id == "mode" && option.current_value == "default")
    );
}

async fn start_first(
    agent: &CodexAgent,
    cwd: &std::path::Path,
) -> (
    Arc<dyn arco_agent_api::Session>,
    mpsc::UnboundedReceiver<SessionEvent>,
) {
    let (sink, events) = mpsc::unbounded_channel();
    let first = agent
        .start(
            StartRequest {
                cwd: cwd.to_owned(),
                options: BTreeMap::new(),
                content: vec![
                    text(" user text\r\n第二行  "),
                    ContentBlock::Image {
                        mime_type: "image/png".into(),
                        data: None,
                        uri: Some("https://example.invalid/test.png".into()),
                    },
                    ContentBlock::Image {
                        mime_type: "image/png".into(),
                        data: Some("AA==".into()),
                        uri: None,
                    },
                ],
            },
            sink,
        )
        .await
        .unwrap();
    (first, events)
}

async fn check_event_order(
    first: &dyn arco_agent_api::Session,
    second: &dyn arco_agent_api::Session,
    other_events: &mut mpsc::UnboundedReceiver<SessionEvent>,
) {
    let mut order = Vec::new();
    loop {
        match recv(other_events).await {
            SessionEvent::Item(item) if matches!(item.kind, ItemKind::TurnEnd { .. }) => {
                order.push("complete");
                if order.iter().filter(|entry| **entry == "complete").count() == 2 {
                    break;
                }
            }
            SessionEvent::Status(ThreadStatus::Running) => order.push("running"),
            SessionEvent::AfterAnswer(Some(runs)) => {
                assert_eq!(runs, "Stop hook");
                order.push("answered");
            }
            SessionEvent::AfterAnswer(None) => order.push("goes on"),
            _ => {}
        }
    }
    assert_eq!(
        order,
        [
            "complete", "running", "answered", "goes on", "answered", "complete"
        ]
    );
    assert!(!Arc::ptr_eq(&first.wire_log(), &second.wire_log()));
    let raw = first.wire_log().snapshot();
    assert_eq!(raw[0].direction, arco_proto::RawDirection::Spawn);
    for method in ["initialize", "thread/start", "turn/start"] {
        assert!(
            raw.iter()
                .any(|entry| entry.text.contains(&format!("\"method\":\"{method}\"")))
        );
    }
    assert!(
        raw.iter()
            .all(|entry| !entry.text.contains("thread-2") && !entry.text.contains("model/list"))
    );
    assert!(first.wire_log().snapshot().iter().all(|entry| {
        !entry.text.contains("fake-code") && !entry.text.contains("https://example.test/device")
    }));
}

async fn check_start_options(agent: &CodexAgent, cwd: PathBuf) {
    let (sink, _) = mpsc::unbounded_channel();
    let third = agent
        .start(
            StartRequest {
                cwd,
                options: [
                    ("model".into(), "alternative".into()),
                    ("permissions".into(), ":danger-full-access".into()),
                    ("approvalPolicy".into(), "never".into()),
                    ("effort".into(), "high".into()),
                    ("serviceTier".into(), "priority".into()),
                ]
                .into(),
                content: vec![text("third")],
            },
            sink,
        )
        .await
        .unwrap();
    third.detach().await;
    let (sink, _) = mpsc::unbounded_channel();
    let req = StartRequest {
        cwd: PathBuf::from("scratch"),
        options: [
            ("model".into(), "alternative".into()),
            ("permissions".into(), ":danger-full-access".into()),
            ("approvalPolicy".into(), "never".into()),
            ("effort".into(), "high".into()),
            ("serviceTier".into(), "priority".into()),
        ]
        .into(),
        content: vec![text("must never reach turn/start")],
    };
    let refused = arco_agent_api::SINGLE_SUBMISSION
        .scope((), agent.start(req, sink))
        .await;
    assert!(matches!(refused,Err(e) if e.code==arco_proto::rpc::ErrorCode::BadRequest));
    println!("Conflicting Codex start model rejected");
}

async fn approve_command(
    first: &dyn arco_agent_api::Session,
    events: &mut mpsc::UnboundedReceiver<SessionEvent>,
) {
    let mut deltas = Vec::new();
    let mut hook_notices = Vec::new();
    let request = loop {
        match recv(events).await {
            SessionEvent::TextDelta { delta, .. } => deltas.push(delta),
            SessionEvent::Item(item) => {
                if let ItemKind::Notice { text, .. } = &item.kind
                    && text.starts_with("Codex hook ")
                {
                    hook_notices.push(text.clone());
                }
                if let ItemKind::AgentMessage {
                    text,
                    streaming: true,
                } = &item.kind
                {
                    assert!(!text.is_empty());
                    deltas.push(text.clone());
                }
                if let ItemKind::Request(request) = item.kind {
                    break request;
                }
            }
            _ => {}
        }
    };
    assert_eq!(hook_notices, ["Codex hook userPromptSubmit: completed"]);
    assert_eq!(deltas, ["stream", "summary", "\n\nreasoning"]);
    assert_eq!(request.detail.as_deref(), Some("echo approved"));
    assert!(
        matches!(request.body, RequestBody::Permission { options } if options.len() == 2 && options[0].id == "accept")
    );
    assert!(
        first
            .respond(
                &request.request_id,
                RequestResolution::Selected {
                    option_id: "acceptForSession".into()
                }
            )
            .await
            .is_err()
    );
    first
        .respond(
            &request.request_id,
            RequestResolution::Selected {
                option_id: "accept".into(),
            },
        )
        .await
        .unwrap();
}

async fn check_command_output(events: &mut mpsc::UnboundedReceiver<SessionEvent>) {
    let mut running_output = false;
    let mut output_delta = false;
    loop {
        match recv(events).await {
            SessionEvent::TextDelta { item_id, delta } if item_id == "command" => {
                assert_eq!(delta, "\n");
                output_delta = true;
            }
            SessionEvent::Item(item) => {
                if let ItemKind::ToolCall(tool) = item.kind {
                    if tool.kind != ToolKind::Execute {
                        continue;
                    }
                    if tool.status == ToolStatus::Completed {
                        assert!(
                            matches!(&tool.content[0], ToolContent::Terminal { output, .. } if output == "approved\n")
                        );
                        break;
                    }
                    running_output |= matches!(&tool.content[0], ToolContent::Terminal { output, .. } if output == "approved");
                }
            }
            _ => {}
        }
    }
    assert!(running_output && output_delta);
}

async fn change_options(first: &dyn arco_agent_api::Session) {
    let options = first.set_option("approvalPolicy", "never").await.unwrap();
    assert!(
        options
            .iter()
            .any(|option| option.id == "approvalPolicy" && option.current_value == "never")
    );
    assert!(
        options
            .iter()
            .any(|option| option.id == "permissions" && option.current_value == ":read-only")
    );
    assert!(first.set_option("serviceTier", "priority").await.is_err());
    let options = first.set_option("model", "alternative").await.unwrap();
    assert!(
        options
            .iter()
            .any(|option| option.id == "effort" && option.current_value == "high")
    );
    let options = first.set_option("serviceTier", "priority").await.unwrap();
    assert!(
        options
            .iter()
            .any(|option| option.id == "serviceTier" && option.current_value == "priority")
    );
    let options = first.set_option("mode", "plan").await.unwrap();
    assert!(
        options
            .iter()
            .any(|option| option.id == "mode" && option.current_value == "plan")
    );
    assert!(
        options
            .iter()
            .any(|option| option.id == "effort" && option.current_value == "high")
    );
}

async fn interrupt_steering(
    first: &dyn arco_agent_api::Session,
    events: &mut mpsc::UnboundedReceiver<SessionEvent>,
) {
    let blocked = arco_agent_api::SINGLE_SUBMISSION
        .scope(
            (),
            first.send(vec![text("never merge this managed prompt")]),
        )
        .await
        .unwrap_err();
    assert_eq!(blocked.code, arco_proto::rpc::ErrorCode::Busy);
    println!("Managed steering rejected before write");
    let turn = first.steerable_turn().unwrap();
    // Identical wire inputs, including more than the old sixteen-file cache held.
    let mut expected = vec![vec![text("steer exactly")]];
    for i in 0..17 {
        let file = ContentBlock::File {
            path: format!("file-{i}.rs"),
            name: None,
        };
        expected.push(vec![text("steer exactly"), file]);
    }
    for (i, content) in expected.iter().enumerate() {
        if i % 2 == 0 {
            first.send(content.clone()).await.unwrap();
        } else {
            first.steer(&turn, content.clone()).await.unwrap();
        }
    }
    // Codex does not have what it refused, so it can be sent again.
    let refused = first.steer(&turn, vec![text("too late")]).await;
    assert_eq!(refused.unwrap_err().code, arco_proto::rpc::ErrorCode::Busy);
    first.interrupt().await.unwrap();
    let mut merged_usage = false;
    let mut steered = Vec::new();
    loop {
        match recv(events).await {
            SessionEvent::Usage(usage) if usage.rate_limits.len() == 2 => {
                assert_eq!(usage.last_turn.unwrap().input, Some(10));
                assert_eq!(usage.rate_limits[0].used_percent, 7.0);
                assert_eq!(usage.rate_limits[1].used_percent, 32.0);
                merged_usage = true;
            }
            SessionEvent::Item(item) => {
                if matches!(
                    item.kind,
                    ItemKind::TurnEnd {
                        stop_reason: StopReason::Cancelled,
                        ..
                    }
                ) {
                    break;
                }
                if let ItemKind::UserMessage { content, .. } = item.kind {
                    assert_eq!(content, expected[steered.len()]);
                    steered.push(item.id);
                }
            }
            _ => {}
        }
    }
    assert!(merged_usage);
    // It stopped before it took up what it had accepted.
    assert_eq!(steered.len(), expected.len());
    for id in steered {
        loop {
            if let SessionEvent::Unread { item_id } = recv(events).await {
                assert_eq!(item_id, id);
                break;
            }
        }
    }
}

async fn verify_saved_thread(agent: &CodexAgent) {
    let first_page = agent.list(None).await.unwrap();
    assert_eq!(first_page.sessions.len(), 1);
    assert_eq!(first_page.sessions[0].source, ThreadSource::Desktop);
    assert_eq!(first_page.sessions[0].created_at, Some(10_000));
    let second_page = agent.list(first_page.next_cursor).await.unwrap();
    assert_eq!(
        second_page.sessions[0].parent_native_id.as_deref(),
        Some("saved")
    );
    let history = agent.read("saved", None).await.unwrap();
    agent.delete_conversation("delete-fixture").await.unwrap();
    assert_eq!(history.items[0].id, "history-user");
    assert!(
        matches!(&history.items[1].kind, ItemKind::ToolCall(tool) if tool.kind == ToolKind::Edit
            && matches!(&tool.content[0], ToolContent::Diff { new_text: Some(text), unified: None, .. } if text == "added"))
    );
    assert!(
        matches!(&history.items[2].kind, ItemKind::ToolCall(tool) if tool.child_thread_ids == ["codex:child"])
    );
    let (sink, mut forked_events) = mpsc::unbounded_channel();
    let fork = agent.fork("saved", None, Some("history-turn"), sink);
    let forked = ToolServer::offer(Some(tool_server()), fork).await.unwrap();
    assert_eq!(forked.native_id(), "saved-fork");
    let options = forked.current_options().unwrap();
    assert!(
        options
            .iter()
            .any(|option| option.id == arco_proto::CHILD_SESSIONS_OPTION)
    );
    assert!(
        options
            .iter()
            .any(|option| option.id == "permissions" && option.current_value == ":read-only")
    );
    assert!(
        options
            .iter()
            .any(|option| option.id == "approvalPolicy" && option.current_value == "never")
    );
    while recv(&mut forked_events).await != SessionEvent::Title("Forked".into()) {}
    forked.detach().await;
    let (sink, mut resumed_events) = mpsc::unbounded_channel();
    let attach = agent.attach("saved", None, sink);
    let resumed = ToolServer::offer(Some(tool_server()), attach)
        .await
        .unwrap();
    assert_eq!(resumed.native_id(), "saved");
    while recv(&mut resumed_events).await != SessionEvent::Title("Renamed".into()) {}
    let log = resumed.wire_log().snapshot();
    assert!(log.iter().any(|entry| entry.text.contains("<redacted>")));
    let token = tool_server().token;
    assert!(log.iter().all(|entry| !entry.text.contains(&token)));
    resumed.detach().await;
}

pub(super) async fn test_turn_recovery(scenario: &str) {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args.push(scenario.into());
    let agent = CodexAgent::from_spec(Some(spec));
    let (sink, mut events) = mpsc::unbounded_channel();
    let session = agent
        .start(
            StartRequest {
                cwd: PathBuf::from("scratch"),
                options: BTreeMap::new(),
                content: vec![text("first")],
            },
            sink,
        )
        .await
        .unwrap();
    loop {
        match recv(&mut events).await {
            SessionEvent::Title(t) if t == "probe now" => break,
            SessionEvent::Item(item) if matches!(item.kind, ItemKind::TurnEnd { .. }) => {
                panic!("old end escaped")
            }
            SessionEvent::Status(ThreadStatus::Error) => {
                panic!("unverified system error ended a turn")
            }
            _ => {}
        }
    }
    verify_turn_recovery(session, agent, events, scenario).await
}

async fn verify_turn_recovery(
    session: Arc<dyn arco_agent_api::Session>,
    agent: arco_agent_codex::CodexAgent,
    mut events: tokio::sync::mpsc::UnboundedReceiver<arco_agent_api::SessionEvent>,
    scenario: &str,
) {
    assert!(!session.can_send_during_turn(&[], false));
    assert!(session.send(vec![text("blocked")]).await.is_err());
    agent.maintain().await;
    agent.maintain().await;
    let mut answer = false;
    loop {
        match recv(&mut events).await {
            SessionEvent::Item(item) if item.id == "recovered" || item.id == "live" => {
                assert_eq!(
                    item.id,
                    if scenario == "race" {
                        "live"
                    } else {
                        "recovered"
                    }
                );
                answer = true;
            }
            SessionEvent::TurnConfirmed { end_item_id } => {
                assert_eq!(end_item_id, "running:end");
                assert!(answer);
                break;
            }
            _ => {}
        }
    }
    session.send(vec![text("next")]).await.unwrap();
    let mut failed = false;
    let mut details = false;
    loop {
        match recv(&mut events).await {
            SessionEvent::Item(item) => {
                if let ItemKind::Notice { text, .. } = item.kind {
                    details |= text == "native failure";
                } else if matches!(item.kind, ItemKind::TurnEnd { .. }) {
                    assert_eq!(item.turn_id.as_deref(), Some("next"));
                }
            }
            SessionEvent::Status(ThreadStatus::Error) => failed = true,
            SessionEvent::Status(ThreadStatus::Idle) if failed => panic!("error overwritten"),
            SessionEvent::Closed { .. } => break,
            _ => {}
        }
    }
    assert!(failed && details);
    assert!(session.send(vec![text("closed")]).await.is_err());
    agent.shutdown().await;
}

pub(super) async fn test_warm_and_parallel_catalog() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args.push("warm-parallel".into());
    let agent = CodexAgent::from_spec(Some(spec));
    assert!(agent.needs_runtime_warmup());
    tokio::try_join!(agent.warm_runtime(), agent.warm_runtime()).unwrap();
    assert!(!agent.needs_runtime_warmup());
    let selected = BTreeMap::new();
    // The fake server won't answer the first catalog request until it has all five.
    let catalog = tokio::time::timeout(Duration::from_secs(5), agent.options(None, &selected))
        .await
        .expect("Codex catalog reads should overlap")
        .unwrap();
    assert!(
        catalog
            .options
            .iter()
            .any(|option| option.id == "model" && option.choices.len() == 2)
    );
    agent.warm_draft(None, None, &selected).await.unwrap();
    agent.warm_draft(None, None, &selected).await.unwrap();
    let next = agent.options(None, &selected).await.unwrap();
    assert_eq!(next.options, catalog.options);
    agent.shutdown().await;
}

pub(super) async fn test_info_rate_limits() {
    for scenario in [
        "rate-limits-error",
        "rate-limits-empty",
        "rate-limits-refresh",
    ] {
        let mut spec = SpawnSpec::new(env::current_exe().unwrap());
        spec.args.push(scenario.into());
        let agent = CodexAgent::from_spec(Some(spec));
        let first = agent.info().await;
        assert_eq!(
            first.rate_limits,
            [RateLimit {
                label: "Main (5h)".into(),
                used_percent: 7.0,
                resets_at: Some(60_000),
                detail: None,
            }]
        );
        assert!(first.rate_limits_updated_at.is_some_and(|ts| ts > 0));

        let refreshed = agent.info().await;
        assert_eq!(refreshed.auth.state, AuthState::Ok);
        assert_eq!(refreshed.error, None);
        if scenario == "rate-limits-refresh" {
            assert_eq!(
                refreshed
                    .rate_limits
                    .iter()
                    .map(|limit| limit.used_percent)
                    .collect::<Vec<_>>(),
                [0.0, 100.0]
            );
            assert!(refreshed.rate_limits_updated_at >= first.rate_limits_updated_at);
        } else {
            assert!(refreshed.rate_limits.is_empty());
            assert_eq!(refreshed.rate_limits_updated_at, None);
        }
        agent.shutdown().await;
    }
}

pub(super) async fn recv(events: &mut mpsc::UnboundedReceiver<SessionEvent>) -> SessionEvent {
    tokio::time::timeout(Duration::from_secs(10), events.recv())
        .await
        .unwrap()
        .unwrap()
}

pub(super) async fn test_child_activity() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args.push("child-activity".into());
    let agent = CodexAgent::from_spec(Some(spec));
    let (sink, mut events) = mpsc::unbounded_channel();
    let parent = agent.attach("parent", None, sink).await.unwrap();
    assert!(parent.inspect_child("other").await.is_none());
    assert_eq!(
        parent.inspect_child("allowed").await.unwrap().input,
        Some(ChildInput::Direct)
    );
    let child = parent.inspect_child("worker").await.unwrap();
    assert_eq!(child.input, Some(ChildInput::None));
    assert_eq!(child.status, Some(ThreadStatus::Idle));
    assert_eq!(child.model.as_deref(), Some("chosen"));
    assert_eq!(
        child.effort.as_ref().and_then(|e| e.as_deref()),
        Some("persistent")
    );
    let mut observed = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let SessionEvent::ChildState { native_id, state } = event {
            assert_eq!(native_id, "worker");
            observed.push((state.status, state.model, state.effort));
        }
    }
    assert_eq!(
        observed,
        [
            (
                Some(ThreadStatus::Running),
                Some("chosen".into()),
                Some(Some("high".into()))
            ),
            (Some(ThreadStatus::Running), None, None),
            (Some(ThreadStatus::Idle), None, None),
            (None, Some("next".into()), Some(None)),
            (Some(ThreadStatus::Running), None, None),
        ]
    );
    // Only its parent gives this one work. What the user says goes into its mailbox, word for word.
    for led in ["led", "nested"] {
        let seen = parent.inspect_child(led).await.unwrap();
        assert_eq!(seen.input, Some(ChildInput::Relayed), "{led}");
        let hint = ContentBlock::File {
            path: "notes.md".into(),
            name: None,
        };
        let id = parent
            .message_child(led, vec![text("Also check"), hint, text("the README.")])
            .await
            .unwrap();
        assert!(id.starts_with("amsg_") && id.len() == 41, "{id}");
        parent.interrupt_child(led).await.unwrap();
    }
    let picture = ContentBlock::Image {
        mime_type: "image/png".into(),
        data: Some(String::new()),
        uri: None,
    };
    for content in [vec![picture], vec![text(" ")]] {
        assert!(parent.message_child("led", content).await.is_err());
    }
    assert!(
        parent
            .message_child("other", vec![text("Hi")])
            .await
            .is_err()
    );
    assert!(parent.interrupt_child("other").await.is_err());
    follow_children(parent.as_ref(), &mut events).await;
    let (sink, mut worker_events) = mpsc::unbounded_channel();
    let refused = agent
        .attach("worker", None, sink.clone())
        .await
        .err()
        .unwrap();
    assert_eq!(refused.code, arco_proto::rpc::ErrorCode::NotResumable);
    let accepted = agent.attach("allowed", None, sink).await.unwrap();
    while let Ok(event) = worker_events.try_recv() {
        assert!(
            !matches!(event, SessionEvent::Title(_)),
            "resuming must preserve the existing assignment title"
        );
    }
    assert!(
        accepted
            .steer("stale-turn", vec![text("keep draft")])
            .await
            .is_err()
    );
    accepted
        .steer("native-turn", vec![text("direct follow-up")])
        .await
        .unwrap();
    accepted.detach().await;
    parent.detach().await;
    agent.shutdown().await;
    println!("Codex child activity fixture passed");
}

/// Whoever opens a child at work gets what is under way with its beginning, and then each step.
async fn follow_children(
    parent: &dyn arco_agent_api::Session,
    parent_events: &mut mpsc::UnboundedReceiver<SessionEvent>,
) {
    fn told(events: &mut mpsc::UnboundedReceiver<SessionEvent>) -> Vec<String> {
        let mut told = Vec::new();
        while let Ok(event) = events.try_recv() {
            told.push(match event {
                SessionEvent::Item(item) => {
                    let what = match item.kind {
                        ItemKind::AgentMessage { text, streaming } => {
                            ["said ", &text, if streaming { "…" } else { "" }].concat()
                        }
                        ItemKind::ToolCall(call) => {
                            let output: Vec<_> = (call.content.iter())
                                .filter_map(|part| match part {
                                    ToolContent::Terminal { output, .. } => Some(output.as_str()),
                                    _ => None,
                                })
                                .collect();
                            [&format!("{:?} ", call.status), output.concat().trim_end()].concat()
                        }
                        ItemKind::Notice { text, .. } => ["notice ", &text].concat(),
                        ItemKind::Request(request) => format!(
                            "asks {} {:?}",
                            request.detail.unwrap_or_default(),
                            request.resolution
                        ),
                        ItemKind::TurnEnd { stop_reason, .. } => format!("{stop_reason:?}"),
                        kind => panic!("unexpected {kind:?}"),
                    };
                    format!("{}: {what}", item.id)
                }
                SessionEvent::TextDelta { item_id, delta } => {
                    format!("{item_id}: +{}", delta.trim_end())
                }
                SessionEvent::Status(status) => format!("{status:?}"),
                _ => continue,
            });
        }
        told
    }
    // The answer to a request comes after everything that Codex reported before it.
    let reach = async |part: &str| assert!(parent.inspect_child(part).await.is_none());
    let follow = |child: &str| {
        let (sink, events) = mpsc::unbounded_channel();
        parent.follow_child(child, sink).map(|flow| (flow, events))
    };

    assert!(follow("busy").is_none(), "nothing is known of it yet");
    reach("work-begins").await;
    let (_flow, mut busy) = follow("busy").unwrap();
    // What nobody saw before it was complete is in the history.
    let mut under_way = told(&mut busy);
    under_way.sort();
    assert_eq!(
        under_way,
        ["answer: said Hel…", "build: InProgress step one"]
    );

    reach("work-goes-on").await;
    assert_eq!(
        told(&mut busy),
        [
            "answer: +lo",
            "answer: said Hello",
            "build: +two",
            "build: Completed step one\ntwo",
            "startedinner: Completed ",
        ]
    );
    let (_flow, mut inner) = follow("inner").expect("the session at the top runs it too");
    assert_eq!(told(&mut inner), ["inner-answer: said Deep…"]);

    // An answer from before its first turn cannot put a child to rest.
    reach("work-is-given").await;
    for child in ["busy", "fresh"] {
        let answer = parent.inspect_child(child).await.unwrap();
        assert_eq!(answer.status, None, "{child}");
    }
    reach("work-is-done").await;
    let answer = parent.inspect_child("fresh").await.unwrap();
    assert_eq!(answer.status, Some(ThreadStatus::Idle));

    // Nobody has to look at the moment when a child asks something.
    drop(inner);
    reach("work-asks").await;
    let (_flow, mut inner) = follow("inner").unwrap();
    let asked = "work:request:s:child-asks: asks make install";
    let mut waits = told(&mut inner);
    waits.sort();
    assert_eq!(
        waits,
        [
            "inner-answer: said Deep…".to_owned(),
            [asked, " None"].concat()
        ]
    );
    let accept = |child: &'static str| {
        let option_id = "accept".into();
        let resolution = RequestResolution::Selected { option_id };
        parent.respond_child(child, "s:child-asks", resolution)
    };
    assert!(accept("busy").await.is_err(), "that one asked nothing");
    accept("inner").await.unwrap();
    assert!(accept("inner").await.is_err(), "one answer is enough");
    let answered = [asked, r#" Some(Selected { option_id: "accept" })"#].concat();
    assert_eq!(told(&mut inner), [answered, "Running".to_owned()]);

    let (_flow, mut again) = follow("busy").unwrap();
    reach("work-ends").await;
    assert!(told(&mut busy).is_empty(), "somebody else listens now");
    assert_eq!(
        told(&mut again),
        [
            "work:error: notice No more quota",
            "work:end: Error",
            "Error",
            "Running",
        ],
        "its parent can go on with a child that has ended"
    );
    assert!(told(&mut inner).is_empty());
    let mut seen: Vec<_> = std::iter::from_fn(|| parent_events.try_recv().ok())
        .filter_map(|event| match event {
            SessionEvent::ChildState { native_id, state } => Some((native_id, state)),
            _ => None,
        })
        .collect();
    let tasks: Vec<_> = seen
        .iter()
        .filter_map(|(id, state)| Some([id.clone(), state.task.clone()?]))
        .collect();
    seen.dedup_by(|a, b| (&a.0, a.1.status) == (&b.0, b.1.status));
    let states: Vec<_> = seen.iter().map(|(id, s)| (id.as_str(), s.status)).collect();
    // Codex creates a child idle and sets it to work right after that, which is no end.
    assert_eq!(
        states,
        [
            ("busy", Some(ThreadStatus::Running)),
            ("inner", Some(ThreadStatus::Running)),
            ("fresh", Some(ThreadStatus::Running)),
            ("fresh", Some(ThreadStatus::Idle)),
            ("busy", Some(ThreadStatus::Idle)),
        ]
    );
    for child in ["busy", "inner", "fresh"] {
        assert!(tasks.contains(&[child.into(), child.into()]), "{tasks:?}");
    }
    assert!(tasks.iter().all(|[child, task]| child == task), "{tasks:?}");
    assert_eq!(parent.child_turn_id("busy").as_deref(), Some("more"));
    parent.interrupt_child_turn("busy", "more").await.unwrap();
    reach("change-begins").await;
    let turn = parent.child_turn_id("changing").unwrap();
    assert_eq!(turn, "work");
    let stale = parent.interrupt_child_turn("changing", &turn).await;
    assert_eq!(stale.unwrap_err().message, "Stale turn");
    assert_eq!(parent.child_turn_id("changing").as_deref(), Some("next"));
}

pub(super) async fn test_host_child() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args.push("host-child".into());
    let agent = CodexAgent::from_spec(Some(spec));
    let (sink, mut events) = mpsc::unbounded_channel();
    let parent = agent
        .start(
            StartRequest {
                cwd: "scratch".into(),
                content: vec![text("Delegate this task")],
                options: BTreeMap::from([("arcoChildSessions".into(), "enabled".into())]),
            },
            sink,
        )
        .await
        .unwrap();
    let (request, turn, req) = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let SessionEvent::ChildTool {
                request,
                turn,
                call:
                    ChildCall::Start {
                        title,
                        call_id: _,
                        prompt,
                        options,
                        wait,
                    },
            } = events.recv().await.unwrap()
            {
                assert_eq!(title.as_deref(), Some("Verify worker startup"));
                assert_eq!(wait, None, "this call uses a definition without the choice");
                break (
                    request,
                    turn,
                    StartRequest {
                        cwd: "scratch".into(),
                        content: vec![text(&prompt)],
                        options,
                    },
                );
            }
        }
    })
    .await
    .unwrap();
    let (sink, mut child_events) = mpsc::unbounded_channel();
    let child = parent
        .start_child(&turn, req.clone(), sink.clone())
        .await
        .unwrap();
    parent
        .finish_child_request(request, Ok(child.native_id().into()))
        .await;
    let request = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let SessionEvent::ChildTool {
                request,
                turn,
                call: ChildCall::Read { id, wait, .. },
            } = events.recv().await.unwrap()
            {
                assert_eq!((turn.as_str(), id.as_str()), ("turn-1", "codex:host-2"));
                assert!(wait);
                break request;
            }
        }
    })
    .await
    .unwrap();
    parent
        .finish_child_request(request, Ok("report".into()))
        .await;
    child
        .steer("turn-2", vec![text("Keep the patch small")])
        .await
        .unwrap();
    let mut messages = BTreeMap::new();
    let mut saw_tool = false;
    while let Ok(event) = child_events.try_recv() {
        if let SessionEvent::Item(item) = event {
            match item.kind {
                ItemKind::UserMessage { content, .. } => {
                    if let Some(previous) = messages.insert(item.id, content.clone()) {
                        assert_eq!(previous, content, "an echo replaced the task");
                    }
                }
                ItemKind::ToolCall(_) => {
                    assert_eq!(messages.values().next(), Some(&vec![text("Child task")]));
                    saw_tool = true;
                }
                _ => {}
            }
        }
    }
    assert!(saw_tool);
    assert_eq!(messages.len(), 2);
    assert!(
        messages
            .values()
            .any(|v| *v == [text("Keep the patch small")])
    );
    let refused = parent.start_child(&turn, req, sink).await.err().unwrap();
    assert!(refused.message.contains("access"));
    child.detach().await;
    parent.detach().await;
    agent.shutdown().await;
    println!("Host-created Codex child accepted direct steering");
}
