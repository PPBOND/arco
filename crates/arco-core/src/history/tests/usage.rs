use super::*;

#[tokio::test]
async fn session_usage_persists_and_broadcasts_agent_rate_limits() {
    let root = tempfile::tempdir().unwrap();
    let app_dir = root.path().join(".arco");
    let home = Home::open(app_dir.clone(), root.path().into()).unwrap();
    let limits = vec![RateLimit {
        label: "five_hour".into(),
        used_percent: 42.0,
        resets_at: Some(1_795_392_000_000),
        detail: None,
    }];
    let agent = Arc::new(InventoryAgent {
        id: "claude",
        auth: Mutex::new(None),
        listing: Mutex::new(Ok(SessionPage::default())),
        initial_usage: Some(ThreadUsage {
            rate_limits: limits.clone(),
            ..Default::default()
        }),
    });
    let core = Core::new(
        home,
        Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap(),
    );
    verify_usage_persistence(core, root, agent, limits, app_dir).await
}

async fn verify_usage_persistence(
    core: Arc<crate::service::Core>,
    root: tempfile::TempDir,
    agent: Arc<InventoryAgent>,
    limits: Vec<arco_proto::RateLimit>,
    app_dir: std::path::PathBuf,
) {
    use arco_proto::rpc::ServerEvent;
    assert!(
        core.agent_info("claude")
            .await
            .unwrap()
            .rate_limits
            .is_empty()
    );

    let mut events = core.events.subscribe();
    let (_, _thread) = core
        .start(ThreadStartParams {
            parent_id: None,
            agent_id: "claude".into(),
            cwd: root.path().to_string_lossy().into_owned(),
            options: BTreeMap::new(),
            content: Vec::new(),
            client_message_id: None,
            recover_only: None,
        })
        .await
        .unwrap();
    let updated = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let ServerEvent::AgentChanged { agent } = &*events.recv().await.unwrap() {
                break agent.clone();
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(updated.id, "claude");
    assert_eq!(updated.rate_limits, limits);
    assert!(updated.rate_limits_updated_at.is_some_and(|ts| ts > 0));
    assert_eq!(core.agent_info("claude").await.unwrap(), updated);
    assert!(matches!(
        &*events.try_recv().unwrap(),
        ServerEvent::AgentsUpdated { agents } if agents == std::slice::from_ref(&updated)
    ));
    core.shutdown().await;
    drop(core);

    let home = Home::open(app_dir, root.path().into()).unwrap();
    let reloaded = Core::new(home, Registry::new([agent as Arc<dyn Agent>]).unwrap());
    assert_eq!(reloaded.agent_info("claude").await.unwrap(), updated);
}

#[tokio::test]
async fn external_rate_limits_feed_overrides_reloads_and_falls_back() {
    let root = tempfile::tempdir().unwrap();
    let app_dir = root.path().join(".arco");
    let home = Home::open(app_dir.clone(), root.path().into()).unwrap();
    let codex = Arc::new(InventoryAgent {
        id: "codex",
        auth: Mutex::new(None),
        listing: Mutex::new(Ok(SessionPage::default())),
        initial_usage: None,
    });
    let core = Core::new(home, Registry::new([codex as Arc<dyn Agent>]).unwrap());
    core.record_agent_rate_limits(
        "codex",
        vec![RateLimit {
            label: "codex (5h)".into(),
            used_percent: 40.0,
            resets_at: None,
            detail: None,
        }],
    );
    let initial = core.agents(false).await;
    assert_eq!(initial[0].rate_limits[0].used_percent, 40.0);
    assert!(!initial[0].rate_limits_external);

    let feed_path = app_dir.join("rate-limits.json");
    std::fs::write(
        &feed_path,
        serde_json::json!({
            "version": 1,
            "updatedAt": 1_796_250_000_000i64,
            "agents": {
                "codex": {
                    "source": "Magpie · 2 accounts",
                    "override": true,
                    "limits": [
                        {
                            "label": "5h",
                            "usedPercent": 8.5,
                            "resetsAt": 1_796_255_000_000i64,
                            "detail": "Plus 1: 94% · Plus 2: 89%"
                        }
                    ]
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    verify_rate_updates(core, app_dir, feed_path).await
}

async fn verify_rate_updates(
    core: Arc<crate::service::Core>,
    app_dir: std::path::PathBuf,
    feed_path: std::path::PathBuf,
) {
    let mut events = core.events.subscribe();
    core.reload_external_rate_limits(crate::rate_limits::load(&app_dir).unwrap());
    let broadcasted = match &*events.try_recv().unwrap() {
        arco_proto::rpc::ServerEvent::AgentsUpdated { agents } => agents[0].clone(),
        other => panic!("unexpected event: {other:?}"),
    };
    assert!(broadcasted.rate_limits_external);
    assert_eq!(
        broadcasted.rate_limits_source.as_deref(),
        Some("Magpie · 2 accounts")
    );
    assert_eq!(broadcasted.rate_limits[0].used_percent, 8.5);
    assert_eq!(
        broadcasted.rate_limits[0].detail.as_deref(),
        Some("Plus 1: 94% · Plus 2: 89%")
    );

    // Native updates keep persisting in state.json without clobbering the active override.
    core.record_agent_rate_limits(
        "codex",
        vec![RateLimit {
            label: "codex (5h)".into(),
            used_percent: 75.0,
            resets_at: None,
            detail: None,
        }],
    );
    let during_override = core.agents(false).await;
    assert_eq!(during_override[0].rate_limits[0].used_percent, 8.5);
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));

    // Removing the external feed restores the persisted native snapshot cleanly.
    std::fs::remove_file(&feed_path).unwrap();
    core.reload_external_rate_limits(crate::rate_limits::load(&app_dir).unwrap());
    let after_remove = core.agents(false).await;
    assert!(!after_remove[0].rate_limits_external);
    assert_eq!(after_remove[0].rate_limits_source, None);
    assert_eq!(after_remove[0].rate_limits[0].used_percent, 75.0);
}

#[tokio::test]
async fn empty_rate_limit_probe_keeps_the_persisted_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let app_dir = root.path().join(".arco");
    let home = Home::open(app_dir.clone(), root.path().into()).unwrap();
    let agent = Arc::new(InventoryAgent {
        id: "codex",
        auth: Mutex::new(None),
        listing: Mutex::new(Ok(SessionPage::default())),
        initial_usage: None,
    });
    let core = Core::new(
        home,
        Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap(),
    );
    core.record_agent_rate_limits(
        "codex",
        vec![RateLimit {
            label: "codex (5h)".into(),
            used_percent: 25.0,
            resets_at: None,
            detail: None,
        }],
    );
    let mut events = core.events.subscribe();
    let before_refresh = core.agent_info("codex").await.unwrap();
    assert_eq!(before_refresh.rate_limits[0].used_percent, 25.0);
    assert!(matches!(
        &*events.try_recv().unwrap(),
        arco_proto::rpc::ServerEvent::AgentChanged { agent } if agent == &before_refresh
    ));
    let state_path = app_dir.join("state.json");
    let before = std::fs::read(&state_path).unwrap();
    assert!(agent.info().await.rate_limits.is_empty());
    assert_eq!(core.agents(true).await, [before_refresh]);
    assert_eq!(std::fs::read(state_path).unwrap(), before);
}

#[tokio::test]
async fn old_state_options_are_normalized_in_agent_options_and_thread_open() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent = Arc::new(InventoryAgent {
        id: "kiro",
        auth: Mutex::new(None),
        initial_usage: None,
        listing: Mutex::new(Ok(SessionPage {
            sessions: vec![record("cached")],
            ..Default::default()
        })),
    });
    let registry = Registry::new([agent as Arc<dyn Agent>]).unwrap();
    let core = Core::new(home, registry);
    core.agents(false).await;
    let version = core.detected_options_version("kiro");
    // An agent that reads its options without a session only reuses this directory's entry.
    let scratch = crate::files::normalize(&core.home.scratch_root().unwrap());
    let key = json!(["kiro", version, scratch, {}]).to_string();
    let cached = serde_json::from_value(json!({
        "options": [{
            "id": "mode", "name": "Mode", "category": "mode", "currentValue": "spec",
            "choices": [{"name": "Autonomous", "value": "autonomous"}]
        }],
        "commands": [],
        "needsSession": false
    }))
    .unwrap();
    core.home
        .change_state(|state| state.options.insert(key, cached))
        .unwrap();
    let options = core
        .agent_options(AgentOptionsParams {
            agent_id: "kiro".into(),
            cwd: None,
            selected: None,
            prepare: None,
            thread_id: None,
        })
        .await
        .unwrap();
    assert!(options.options[0].choices[0].danger);
    core.refresh_history().await;
    let open = core.open_thread("kiro:cached", None).await.unwrap();
    assert!(open.options[0].choices[0].danger);
}

#[tokio::test]
async fn idle_threads_only_reuse_current_version_and_model_matched_options() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent = Arc::new(InventoryAgent {
        id: "kiro",
        auth: Mutex::new(None),
        initial_usage: None,
        listing: Mutex::new(Ok(SessionPage {
            sessions: vec![record("idle")],
            ..Default::default()
        })),
    });
    let registry = Registry::new([agent as Arc<dyn Agent>]).unwrap();
    let core = Core::new(home, registry);
    core.agents(false).await;
    core.refresh_history().await;
    let version = core.detected_options_version("kiro");
    assert!(version.is_some());
    let effort = json!({
        "id": "effortLevel", "name": "Effort", "category": "thought_level",
        "currentValue": "medium", "choices": [{"name": "Medium", "value": "medium"}]
    });
    seed_options(&core, &version, &effort);
    assert_eq!(ids(&core).await, ["model=opus", "effortLevel=medium"]);

    core.home
        .change_state(|state| {
            state.options.clear();
            state.options.insert(
                json!(["kiro", "an older build", null, {}]).to_string(),
                entry(json!([model("auto")])),
            );
        })
        .unwrap();
    assert!(ids(&core).await.is_empty());

    // A current catalog for another model cannot certify this model's dependent choices.
    core.home
        .change_state(|state| {
            state.options.clear();
            state.options.insert(
                json!(["kiro", version, null, {}]).to_string(),
                entry(json!([model("auto"), effort])),
            );
        })
        .unwrap();
    assert!(ids(&core).await.is_empty());

    assert_session_options(&core, version.clone(), effort).await;

    // Remembered options outlive a restart, and go away with the thread.
    drop(core);
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let index = crate::storage::Index::open(home.root()).unwrap();
    let stored = index.thread_options("kiro:idle").unwrap().unwrap();
    assert_eq!(stored.version, version);
    assert!(stored.options.is_empty());
    index.remove(vec!["kiro:idle".into()]).unwrap();
    assert!(index.thread_options("kiro:idle").unwrap().is_none());
}

fn seed_options(core: &Core, version: &Option<String>, effort: &serde_json::Value) {
    core.home
        .change_state(|state| {
            state.options.insert(
                json!(["kiro", version, null, {}]).to_string(),
                entry(json!([model("auto")])),
            );
            state.options.insert(
                json!(["kiro", version, "/elsewhere", {"model": "opus"}]).to_string(),
                entry(json!([model("opus"), effort])),
            );
            state
                .threads
                .entry("kiro:idle".into())
                .or_default()
                .options
                .insert("model".into(), "opus".into());
        })
        .unwrap();
}

fn model(current: &str) -> serde_json::Value {
    json!({
        "id": "model", "name": "Model", "category": "model", "currentValue": current,
        "choices": [{"name": "Auto", "value": "auto"}, {"name": "Opus", "value": "opus"}]
    })
}
fn entry(options: serde_json::Value) -> arco_proto::rpc::AgentOptionsResult {
    serde_json::from_value::<arco_proto::rpc::AgentOptionsResult>(
        json!({"options": options, "commands": [], "needsSession": false}),
    )
    .unwrap()
}
async fn ids(core: &Arc<Core>) -> Vec<String> {
    let open = core.open_thread("kiro:idle", None).await.unwrap();
    open.options
        .iter()
        .map(|option| format!("{}={}", option.id, option.current_value))
        .collect::<Vec<_>>()
}
async fn assert_session_options(
    core: &Arc<Core>,
    version: Option<String>,
    effort: serde_json::Value,
) {
    let own: Vec<arco_proto::ConfigOption> =
        serde_json::from_value(json!([model("opus"), effort])).unwrap();
    core.store
        .set_thread_options("kiro:idle", version.clone(), &own)
        .unwrap();
    assert_eq!(ids(core).await, ["model=opus", "effortLevel=medium"]);

    // The session's own report is shown as reported, even where a saved choice differs.
    core.home
        .change_state(|state| {
            let overlay = state.threads.entry("kiro:idle".into()).or_default();
            overlay.options.insert("effortLevel".into(), "high".into());
        })
        .unwrap();
    assert_eq!(ids(core).await, ["model=opus", "effortLevel=medium"]);

    core.store
        .set_thread_options("kiro:idle", Some("an older build".into()), &own)
        .unwrap();
    assert!(ids(core).await.is_empty());
    core.store
        .set_thread_options("kiro:idle", None, &own)
        .unwrap();
    assert!(ids(core).await.is_empty());
    assert_eq!(
        core.home
            .read_state(|state| state.threads["kiro:idle"].options["effortLevel"].clone()),
        "high"
    );

    // An agent that reports no options keeps showing none.
    core.store
        .set_thread_options("kiro:idle", version.clone(), &[])
        .unwrap();
    assert!(ids(core).await.is_empty());
}
