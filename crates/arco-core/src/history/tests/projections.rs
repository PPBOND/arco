use super::*;

#[cfg(feature = "codex")]
#[tokio::test]
async fn indexed_codex_history_opens_a_page_and_keeps_its_cursor_until_materialization() {
    let root = tempfile::tempdir().unwrap();
    let native = root.path().join("codex");
    std::fs::create_dir(&native).unwrap();
    let projection = rusqlite::Connection::open(native.join("thread_history_1.sqlite")).unwrap();
    projection
        .execute_batch(
            "CREATE TABLE thread_items (
                thread_id TEXT, rollout_ordinal INTEGER, item_json TEXT, turn_id TEXT,
                started_at_ms INTEGER, created_at_ms INTEGER, completed_at_ms INTEGER,
                PRIMARY KEY (thread_id, rollout_ordinal)
            )",
        )
        .unwrap();
    for ordinal in [9, 19, 29, 39] {
        let item = serde_json::json!({"id": format!("item-{ordinal}"), "type": "agentMessage", "text": format!("Answer {ordinal}")});
        projection
            .execute(
                "INSERT INTO thread_items VALUES ('local', ?1, ?2, 'turn', NULL, 10, NULL)",
                (ordinal, item.to_string()),
            )
            .unwrap();
    }
    drop(projection);
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent = Arc::new(InventoryAgent {
        id: "codex",
        auth: Mutex::new(None),
        initial_usage: None,
        listing: Mutex::new(Ok(SessionPage::default())),
    });
    let registry = Registry::new([agent as Arc<dyn Agent>])
        .unwrap()
        .watch_history("codex", vec![native]);
    let core = Core::new(home, registry);
    check_materialization(core).await
}

#[cfg(feature = "codex")]
async fn check_materialization(core: Arc<crate::service::Core>) {
    use arco_proto::rpc::ThreadItemsParams;
    let summary = crate::service::summary("codex", record("local"));
    let opened = open_indexed_history(&core, &summary).await;
    let found = core
        .find_in_thread(arco_proto::rpc::ThreadFindParams {
            thread_id: summary.id.clone(),
            query: "answer 19".into(),
        })
        .await
        .unwrap();
    assert_eq!(found.matches[0].ordinal, 20);

    let actor = core.thread(&summary.id).await.unwrap();
    let snapshot = actor.snapshot(None);
    assert_eq!(snapshot.items.len(), 4);
    assert!(snapshot.seq > opened.seq + 1);
    let stale = core
        .thread_page(ThreadItemsParams {
            thread_id: summary.id,
            before: opened.items[0].ordinal,
            limit: Some(2),
            defer_terminal_output: None,
            defer_images: None,
            snapshot_seq: Some(opened.seq),
        })
        .await
        .unwrap_err();
    assert_eq!(stale.code, ErrorCode::HistoryChanged);
}

#[cfg(feature = "codex")]
async fn open_indexed_history(
    core: &Arc<crate::service::Core>,
    summary: &arco_proto::ThreadSummary,
) -> arco_proto::rpc::ThreadOpenResult {
    use arco_proto::rpc::ThreadItemsParams;
    core.store
        .mark(summary, None, "indexed:source", "Local")
        .unwrap();
    let usage = ThreadUsage {
        last_turn: Some(arco_proto::TokenUsage {
            context_used: Some(120),
            ..Default::default()
        }),
        ..Default::default()
    };
    core.store
        .remember_history_usage(&summary.id, usage.clone())
        .unwrap();

    let opened = core.open_thread(&summary.id, Some(2)).await.unwrap();
    assert_eq!(opened.usage, usage);
    assert_eq!(
        opened
            .items
            .iter()
            .map(|item| item.ordinal)
            .collect::<Vec<_>>(),
        [30, 40]
    );
    assert!(opened.has_more);
    let older = core
        .thread_page(ThreadItemsParams {
            thread_id: summary.id.clone(),
            before: opened.items[0].ordinal,
            limit: Some(2),
            defer_terminal_output: None,
            defer_images: None,
            snapshot_seq: Some(opened.seq),
        })
        .await
        .unwrap();
    assert_eq!(
        older
            .items
            .iter()
            .map(|item| item.ordinal)
            .collect::<Vec<_>>(),
        [10, 20]
    );
    assert!(!older.has_more);
    opened
}

#[cfg(feature = "codex")]
#[tokio::test]
async fn authoritative_codex_sync_prunes_legacy_catalog_stubs() {
    let root = tempfile::tempdir().unwrap();
    let native = root.path().join("codex");
    std::fs::create_dir(&native).unwrap();
    let state = rusqlite::Connection::open(native.join("state_1.sqlite")).unwrap();
    state
        .execute_batch(
            "CREATE TABLE threads(id, source); INSERT INTO threads VALUES ('local','cli');",
        )
        .unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent = Arc::new(InventoryAgent {
        id: "codex",
        auth: Mutex::new(None),
        initial_usage: None,
        listing: Mutex::new(Err(AgentError::new(
            ErrorCode::AgentUnavailable,
            "list failed",
        ))),
    });
    let registry = Registry::new([agent as Arc<dyn Agent>])
        .unwrap()
        .watch_history("codex", vec![native]);
    let core = Core::new(home, registry);

    for (id, source, origin) in [
        (
            "cloud",
            ThreadSource::Cloud,
            "Codex desktop catalog (cloud)",
        ),
        (
            "remote",
            ThreadSource::Desktop,
            "Codex desktop catalog (remote)",
        ),
    ] {
        let mut stale = record(id);
        stale.source = source;
        stale.origin = Some(origin.into());
        stale.resumable = false;
        let thread = crate::service::summary("codex", stale);
        core.store.mark(&thread, None, "legacy", id).unwrap();
    }
    assert_eq!(core.store.marks("codex").unwrap().len(), 2);
    core.refresh_history().await;
    let marks = core.store.marks("codex").unwrap();
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0].0, "codex:local");
}

#[tokio::test]
async fn prunes_only_after_complete_inventory_and_keeps_sessions_in_memory() {
    for id in ["kiro", "antigravity"] {
        let root = tempfile::tempdir().unwrap();
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let agent = Arc::new(InventoryAgent {
            id,
            auth: Mutex::new(None),
            initial_usage: None,
            listing: Mutex::new(Ok(SessionPage {
                sessions: ["deleted", "in-memory", "remaining"].map(record).to_vec(),
                ..Default::default()
            })),
        });
        let mut registry = Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap();
        if id == "antigravity" {
            registry = registry.watch_history(id, vec![root.path().join("antigravity")]);
        }
        let core = Core::new(home, registry);
        core.refresh_history().await;
        let deleted = format!("{id}:deleted");
        let in_memory = format!("{id}:in-memory");
        let (live, _actor) = core
            .start(ThreadStartParams {
                parent_id: None,
                agent_id: id.into(),
                cwd: root.path().to_string_lossy().into_owned(),
                options: BTreeMap::new(),
                content: Vec::new(),
                client_message_id: None,
                recover_only: None,
            })
            .await
            .unwrap();
        assert_eq!(live.id, in_memory);
        assert!(live.live);

        verify_pruning(agent, &core, &deleted).await;
        let mut events = core.events.subscribe();
        core.refresh_history().await;
        assert!(core.store.get(&deleted).unwrap().is_none());
        assert!(core.store.get(&in_memory).unwrap().is_some());
        assert!(
            core.store
                .get(&format!("{id}:remaining"))
                .unwrap()
                .is_some()
        );
        assert!(std::iter::from_fn(|| events.try_recv().ok()).any(|event| {
                matches!(&*event, ServerEvent::ThreadsRemoved { thread_ids } if thread_ids == std::slice::from_ref(&deleted))
            }));
    }
}

async fn verify_pruning(
    agent: Arc<InventoryAgent>,
    core: &Arc<crate::service::Core>,
    deleted: &str,
) {
    *agent.listing.lock().unwrap() =
        Err(AgentError::new(ErrorCode::AgentUnavailable, "list failed"));
    core.refresh_history().await;
    assert!(core.store.get(deleted).unwrap().is_some());

    *agent.listing.lock().unwrap() = Ok(SessionPage {
        incomplete: true,
        ..Default::default()
    });
    core.refresh_history().await;
    assert!(core.store.get(deleted).unwrap().is_some());

    *agent.listing.lock().unwrap() = Ok(SessionPage {
        sessions: vec![record("remaining")],
        ..Default::default()
    });
}

#[tokio::test]
async fn requested_release_keeps_other_sessions_and_active_calls() {
    let agent = Arc::new(InventoryAgent {
        id: "devin",
        auth: Mutex::new(Some(AuthState::Ok)),
        initial_usage: None,
        listing: Mutex::new(Ok(SessionPage::default())),
    });
    let registry = Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap();
    let active_call = registry.enter("devin", true).await.unwrap();
    registry.request_release("devin");
    registry.release_requested("devin", || false).await;
    assert_eq!(agent.process_auth(), Some(AuthState::Ok));
    drop(active_call);
    registry.release_requested("devin", || true).await;
    assert_eq!(agent.process_auth(), Some(AuthState::Ok));
    registry.release_idle(|_| false, None).await;
    assert_eq!(agent.process_auth(), None);
}

#[tokio::test]
async fn idle_release_preserves_vendor_sign_in_until_auth_error() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent = Arc::new(InventoryAgent {
        id: "devin",
        auth: Mutex::new(Some(AuthState::Ok)),
        initial_usage: None,
        listing: Mutex::new(Ok(SessionPage::default())),
    });
    let registry = Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap();
    let core = Core::new(home, registry);
    assert_eq!(core.agents(false).await[0].auth.state, AuthState::Ok);
    core.registry()
        .release_idle(|_| false, Some(Duration::ZERO))
        .await;
    assert_eq!(agent.process_auth(), None);
    assert_eq!(core.agents(false).await[0].auth.state, AuthState::Ok);
    let error = AgentError::new(ErrorCode::AuthRequired, "sign-in needed");
    assert!(core.auth_result::<()>("devin", Err(error)).await.is_err());
    assert_eq!(core.agents(false).await[0].auth.state, AuthState::Required);
}

#[cfg(feature = "claude")]
#[tokio::test]
async fn claude_pages_have_stable_ordinals_and_reject_stale_cursors() {
    use arco_proto::rpc::ThreadItemsParams;
    use std::io::Write;
    let root = tempfile::tempdir().unwrap();
    let projects = root.path().join("projects");
    let project = projects.join("repo");
    std::fs::create_dir_all(&project).unwrap();
    let id = "01a07c95-7d45-7983-a759-ad414c92947e";
    let path = project.join(format!("{id}.jsonl"));
    let mut file = std::fs::File::create(&path).unwrap();
    for n in 0..150 {
        writeln!(
            file,
            "{}",
            json!({"type":"user","uuid":format!("u{n}"),"message":{"content":"x".repeat(2048)}})
        )
        .unwrap();
        writeln!(file,"{}",json!({"type":"assistant","uuid":format!("a{n}"),"message":{"content":[{"type":"text","text":"ok"}]}})).unwrap();
    }
    file.flush().unwrap();
    let agent = Arc::new(arco_agent_claude::ClaudeAgent::from_spec(None, projects));
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::new([agent as Arc<dyn Agent>]).unwrap());
    let thread = format!("claude:{id}");
    let first = core.open_thread(&thread, Some(7)).await.unwrap();
    assert_eq!(first.items[0].ordinal, 444);
    assert_eq!(first.items.last().unwrap().id, "turn:a149");
    let params = || ThreadItemsParams {
        thread_id: thread.clone(),
        before: 444,
        limit: Some(5),
        snapshot_seq: Some(first.seq),
        defer_terminal_output: None,
        defer_images: None,
    };
    let previous = core.thread_page(params()).await.unwrap();
    assert_eq!(previous.items[0].ordinal, 439);
    writeln!(
        file,
        "{}",
        json!({"type":"user","uuid":"later","message":{"content":"tail"}})
    )
    .unwrap();
    file.flush().unwrap();
    assert_eq!(
        core.thread_page(params()).await.unwrap_err().code,
        ErrorCode::HistoryChanged
    );
    assert_eq!(
        core.open_thread(&thread, Some(1)).await.unwrap().items[0].id,
        "later"
    );
}
