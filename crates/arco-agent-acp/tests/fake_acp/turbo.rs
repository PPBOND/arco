use super::*;

pub(super) async fn antigravity_turbo_mode() {
    let agent = turbo_agent().await;

    let (sink, mut events) = mpsc::unbounded_channel();
    let session = agent
        .start(
            StartRequest {
                cwd: env::current_dir().unwrap(),
                content: vec![text("turbo-auto")],
                options: BTreeMap::from([("mode".into(), "turbo".into())]),
            },
            sink,
        )
        .await
        .unwrap();
    assert_eq!(
        session
            .current_options()
            .unwrap()
            .iter()
            .find(|option| option.id == "mode")
            .unwrap()
            .current_value,
        "turbo"
    );
    let (reason, seen) = until_end(&mut events).await;
    assert_eq!(reason, StopReason::EndTurn);
    assert!(!seen
        .iter()
        .any(|event| matches!(event, SessionEvent::Item(item) if matches!(item.kind, ItemKind::Request(_)))));

    verify_turbo_request(&session, &mut events).await;

    verify_model_change(&session).await;
    let (reason, _) = until_end(&mut events).await;
    assert_eq!(reason, StopReason::EndTurn);
    check_turbo_default(&session, &mut events).await;
    let (reason, _) = until_end(&mut events).await;
    assert_eq!(reason, StopReason::EndTurn);

    session.detach().await;
    agent.shutdown().await;
}

async fn check_turbo_default(
    session: &Arc<dyn arco_agent_api::Session>,
    events: &mut tokio::sync::mpsc::UnboundedReceiver<arco_agent_api::SessionEvent>,
) {
    assert_eq!(
        session
            .current_options()
            .unwrap()
            .iter()
            .find(|option| option.id == "mode")
            .unwrap()
            .current_value,
        "plan"
    );

    let after_turbo = session.set_option("mode", "turbo").await.unwrap();
    assert_eq!(
        after_turbo
            .iter()
            .find(|option| option.id == "mode")
            .unwrap()
            .current_value,
        "turbo"
    );
    let after_default = session.set_option("mode", "default").await.unwrap();
    assert_eq!(
        after_default
            .iter()
            .find(|option| option.id == "mode")
            .unwrap()
            .current_value,
        "default"
    );

    session.send(vec![text("pending-perm")]).await.unwrap();
    let mut pending = false;
    while let Some(event) = events.recv().await {
        if let SessionEvent::Item(item) = event
            && matches!(item.kind, ItemKind::Request(ref request) if request.resolution.is_none())
        {
            pending = true;
            break;
        }
    }
    assert!(pending);
    let after_re_turbo = session.set_option("mode", "turbo").await.unwrap();
    assert_eq!(
        after_re_turbo
            .iter()
            .find(|option| option.id == "mode")
            .unwrap()
            .current_value,
        "turbo"
    );
}

async fn verify_turbo_request(
    session: &Arc<dyn arco_agent_api::Session>,
    events: &mut tokio::sync::mpsc::UnboundedReceiver<arco_agent_api::SessionEvent>,
) {
    session.send(vec![text("turbo-question")]).await.unwrap();
    let mut answered = false;
    loop {
        if let SessionEvent::Item(item) = events.recv().await.unwrap() {
            match item.kind {
                ItemKind::Request(request) if request.resolution.is_none() => {
                    assert!(matches!(request.body, RequestBody::Permission { .. }));
                    session
                        .respond(
                            &request.request_id,
                            RequestResolution::Selected {
                                option_id: "b".into(),
                            },
                        )
                        .await
                        .unwrap();
                    answered = true;
                }
                ItemKind::TurnEnd { .. } => break,
                _ => {}
            }
        }
    }
    assert!(answered);

    session.send(vec![text("turbo-elicitation")]).await.unwrap();
    let mut elicited = false;
    loop {
        if let SessionEvent::Item(item) = events.recv().await.unwrap() {
            match item.kind {
                ItemKind::Request(request) if request.resolution.is_none() => {
                    assert!(matches!(request.body, RequestBody::Questions { .. }));
                    session
                        .respond(
                            &request.request_id,
                            RequestResolution::Answered {
                                answers: BTreeMap::from([("confirm".into(), vec!["true".into()])]),
                            },
                        )
                        .await
                        .unwrap();
                    elicited = true;
                }
                ItemKind::TurnEnd { .. } => break,
                _ => {}
            }
        }
    }
    assert!(elicited);
}

async fn turbo_agent() -> arco_agent_acp::AcpAgent {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "antigravity-turbo".into()];
    let agent = AcpAgent::new("antigravity", "Antigravity", spec);
    let selected = BTreeMap::new();
    agent.warm_draft(None, None, &selected).await.unwrap();
    assert!(agent.runtime_running());
    let connection = agent.wire_log().await.unwrap();
    agent.warm_draft(None, None, &selected).await.unwrap();
    assert!(
        connection.snapshot().iter().all(|row| {
            !row.text.contains("session/new") && !row.text.contains("session/prompt")
        })
    );
    assert!(std::sync::Arc::ptr_eq(
        &connection,
        &agent.wire_log().await.unwrap()
    ));
    let prepared = agent.prepare_options(None, &BTreeMap::new()).await.unwrap();
    let mode = prepared
        .options
        .iter()
        .find(|option| option.id == "mode")
        .unwrap();
    assert_eq!(mode.current_value, "auto");
    let turbo = mode
        .choices
        .iter()
        .find(|choice| choice.value == "turbo")
        .unwrap();
    assert!(turbo.danger);
    agent
}

async fn verify_model_change(session: &Arc<dyn arco_agent_api::Session>) {
    let after_model = session.set_option("model", "other").await.unwrap();
    assert_eq!(
        after_model
            .iter()
            .find(|option| option.id == "model")
            .unwrap()
            .current_value,
        "other"
    );
    assert_eq!(
        after_model
            .iter()
            .find(|option| option.id == "mode")
            .unwrap()
            .current_value,
        "turbo"
    );

    session.send(vec![text("switch-to-plan")]).await.unwrap();
}

/// A preset's quota command reports limits in the agent info and again after each turn; an agent
/// without one reports none.
pub(super) async fn native_quota_command() {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args = vec!["--agent".into(), "dynamic-options".into()];
    #[cfg(windows)]
    spec.env
        .insert("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "false".into());
    let plain = AcpAgent::new("plain", "Plain ACP", spec.clone());
    assert!(plain.info().await.rate_limits.is_empty());
    plain.shutdown().await;

    let folder = tempfile::tempdir().unwrap();
    let remaining = folder.path().join("remaining");
    std::fs::write(&remaining, "0.25").unwrap();
    spec.env.insert(
        "ARCO_FAKE_QUOTA_REMAINING_FILE".into(),
        remaining.as_os_str().to_owned(),
    );
    let agent = AcpAgent::new("quota", "Quota ACP", spec).with_quota(QuotaCommand::ANTIGRAVITY);
    let info = agent.info().await;
    let labels: Vec<_> = info
        .rate_limits
        .iter()
        .map(|limit| (limit.label.as_str(), limit.used_percent.round() as i64))
        .collect();
    assert_eq!(labels, [("Fake Models (5h)", 75), ("Fake Models (7d)", 10)]);
    assert!(info.rate_limits_updated_at.is_some());
    std::fs::write(&remaining, "0.5").unwrap();
    assert_eq!(agent.info().await.rate_limits, info.rate_limits);
    let refreshed = agent.refresh_info().await;
    assert_eq!(refreshed.rate_limits[0].used_percent, 50.);

    let (sink, mut events) = mpsc::unbounded_channel();
    let session = agent.start(request(vec![text("hi")]), sink).await.unwrap();
    until_end(&mut events).await;
    let usage = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let SessionEvent::Usage(usage) = events.recv().await.unwrap()
                && !usage.rate_limits.is_empty()
            {
                return usage;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(usage.rate_limits, refreshed.rate_limits);
    session.detach().await;
    agent.shutdown().await;
}
