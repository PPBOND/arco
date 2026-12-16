use super::*;

#[cfg(all(feature = "claude", feature = "codex"))]
#[tokio::test]
async fn mcp_edit_preserves_busy_claude_and_unrelated_codex() {
    use crate::{home::Home, registry::Registry};
    use serde_json::json;
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join("arco"), root.path().into()).unwrap();
    let binary = root.path().join("fixture.exe");
    let config = json!({"agents":{
        "codex":{"enabled":true,"binaryPath":binary,"env":{"CODEX_HOME":root.path()}},
        "claude":{"enabled":true,"binaryPath":binary,"env":{"CLAUDE_CONFIG_DIR":root.path()}}
    }});
    let (settings, ()) = home.update_settings(config, |_, _| Ok(())).unwrap();
    let registry = Registry::from_settings(&settings).unwrap();
    let core = Core::new(home, registry);
    let old = core.registry();
    let patch = || SettingsUpdateParams {
        patch: json!({"agents":{"claude":{"mcpServers":[{"name":"docs","enabled":true,"url":"https://example.invalid/mcp"}]}}}),
    };
    // An in-flight start holds this lease until its thread is registered.
    let lease = old.enter("claude", true).await.unwrap();
    assert_eq!(
        core.update_settings(patch()).await.unwrap_err().code,
        ErrorCode::Busy
    );
    drop(lease);
    let thread = dormant("busy", 10, Instant::now());
    {
        let mut state = thread.state.lock().unwrap();
        state.summary.agent_id = "claude".into();
        state.status = ThreadStatus::Running;
        state.session = Some(Arc::new(QuietSession));
    }
    core.sessions
        .0
        .lock()
        .unwrap()
        .insert("claude:busy".into(), thread.clone());
    assert_eq!(
        core.update_settings(patch()).await.unwrap_err().code,
        ErrorCode::Busy
    );
    assert!(thread.state.lock().unwrap().session.is_some());
    assert!(core.home.settings().agents["claude"].mcp_servers.is_none());
    core.sessions.0.lock().unwrap().remove("claude:busy");
    let native = root.path().join(".claude.json");
    std::fs::write(&native, r#"{"mcpServers":{"Docs":{"command":"local"}}}"#).unwrap();
    assert_eq!(
        core.update_settings(patch()).await.unwrap_err().code,
        ErrorCode::BadRequest
    );
    std::fs::write(&native, "{}").unwrap();
    // Simulate a failing ancillary write without touching a real state file.
    let cache = core.home.root().join("state.json");
    if cache.is_file() {
        std::fs::rename(&cache, root.path().join("old-state.json")).unwrap();
    }
    std::fs::create_dir(&cache).unwrap();
    let unrelated = old.get("codex").unwrap();
    let updated = core.update_settings(patch()).await.unwrap();
    assert_eq!(
        updated.agents["claude"].mcp_servers.as_ref().unwrap().len(),
        1
    );
    assert!(Arc::ptr_eq(
        &unrelated,
        &core.registry().get("codex").unwrap()
    ));
    assert!(!Arc::ptr_eq(
        &old.get("claude").unwrap(),
        &core.registry().get("claude").unwrap()
    ));
    let disk: Settings =
        serde_json::from_slice(&std::fs::read(core.home.root().join("config.json")).unwrap())
            .unwrap();
    assert_eq!(updated.agents, disk.agents);
}

#[cfg(all(windows, feature = "claude"))]
#[test]
fn mcp_rejects_batch_launchers_before_commit() {
    let previous = Settings::default();
    for ext in ["cmd", "BAT", "exe"] {
        let config = serde_json::json!({"enabled":true,"binaryPath":format!("C:/fixture/claude.{ext}"),"mcpServers":[{"name":"test","enabled":true,"command":"fixture"}]});
        let mut current = Settings::default();
        current
            .agents
            .insert("claude".into(), serde_json::from_value(config).unwrap());
        assert_eq!(
            crate::registry::validate_change(&previous, &current).is_ok(),
            ext == "exe"
        );
    }
}

#[test]
fn trim_drops_dormant_threads_idle_past_the_limit_and_keeps_recent_ones() {
    let base = Instant::now();
    let mut threads = keyed(vec![
        dormant("idle", 10, base),
        dormant("recent", 10, base + Duration::from_secs(20)),
    ]);
    Sessions::trim(
        &mut threads,
        base + Duration::from_secs(25),
        &HashSet::new(),
    );
    assert_eq!(sorted_ids(&threads), ["codex:idle", "codex:recent"]);

    Sessions::trim(
        &mut threads,
        base + DORMANT_IDLE + Duration::from_secs(5),
        &HashSet::new(),
    );
    assert_eq!(sorted_ids(&threads), ["codex:recent"]);
}

#[test]
fn trim_drops_least_recently_used_threads_over_the_byte_budget() {
    let base = Instant::now();
    let size = 7 << 20;
    let oldest = dormant("oldest", size, base);
    assert!(oldest.state.lock().unwrap().retained_bytes() > size);
    let mut threads = keyed(vec![
        oldest,
        dormant("middle", size, base + Duration::from_secs(1)),
        dormant("newest", size, base + Duration::from_secs(2)),
    ]);
    Sessions::trim(&mut threads, base + Duration::from_secs(3), &HashSet::new());
    assert_eq!(sorted_ids(&threads), ["codex:middle", "codex:newest"]);
}

#[test]
fn oversized_newest_dormant_thread_does_not_evict_small_ones() {
    let base = Instant::now();
    let mut threads = keyed(vec![
        dormant("a", 80, base),
        dormant("b", 90, base),
        dormant("c", 100, base),
        dormant("huge", DORMANT_BYTES + 1, base + Duration::from_secs(1)),
    ]);
    Sessions::trim(&mut threads, base + Duration::from_secs(2), &HashSet::new());
    assert_eq!(sorted_ids(&threads), ["codex:a", "codex:b", "codex:c"]);
}

#[test]
fn trim_keeps_at_most_the_dormant_thread_count() {
    let base = Instant::now();
    let mut threads = keyed(
        (0..DORMANT_THREADS + 2)
            .map(|index| {
                dormant(
                    &format!("t{index:03}"),
                    10,
                    base + Duration::from_millis(index as u64),
                )
            })
            .collect(),
    );
    Sessions::trim(&mut threads, base + Duration::from_secs(1), &HashSet::new());
    assert_eq!(threads.len(), DORMANT_THREADS);
    assert!(!threads.contains_key("codex:t000"));
    assert!(!threads.contains_key("codex:t001"));
    assert!(threads.contains_key("codex:t002"));
}

#[test]
fn trim_never_drops_live_held_or_unsaved_threads() {
    let base = Instant::now();
    let unsaved = retention_cases();
    let held = dormant("held", 10, base);
    let mut threads = keyed(
        unsaved
            .into_iter()
            .map(|(id, change)| {
                let thread = dormant(id, 10, base);
                change(&mut thread.state.lock().unwrap());
                thread
            })
            .chain([held.clone(), dormant("closed", 10, base)])
            .collect(),
    );
    Sessions::trim(
        &mut threads,
        base + Duration::from_secs(3600),
        &HashSet::new(),
    );
    assert_eq!(threads.len(), unsaved.len() + 1);
    assert!(threads.contains_key("codex:held"));
    assert!(!threads.contains_key("codex:closed"));
    for (id, _) in unsaved {
        assert!(
            threads.contains_key(&format!("codex:{id}")),
            "{id} was dropped"
        );
    }

    threads.values().for_each(|thread| {
        let mut state = thread.state.lock().unwrap();
        state.session = None;
        state.queue.clear();
        state.steering_queue = None;
        state.side_questions = 0;
        state.index_pending = Default::default();
        state.summary.unseen_failure_id = None;
    });
    drop(held);
    let released = base + Duration::from_secs(3600);
    Sessions::trim(
        &mut threads,
        released + Duration::from_secs(10),
        &HashSet::new(),
    );
    assert_eq!(
        threads.len(),
        unsaved.len() + 1,
        "idle time starts at release"
    );
    Sessions::trim(&mut threads, released + DORMANT_IDLE, &HashSet::new());
    assert!(threads.is_empty());
}

type UnsavedCase = (&'static str, fn(&mut Timeline));
fn retention_cases() -> [UnsavedCase; 8] {
    [
        ("live", |state| {
            state.session = Some(Arc::new(QuietSession));
        }),
        ("queued", |state| {
            state.queue.push_back(QueuedMessage {
                id: "q1".into(),
                content: Vec::new(),
            });
        }),
        ("steering", |state| state.steering_queue = Some("q1".into())),
        ("side-question", |state| state.side_questions = 1),
        ("index", |state| state.index_pending.request_body()),
        ("text", |state| state.index_pending.item(0, false)),
        ("options", |state| state.index_pending.options()),
        ("failure", |state| {
            state.summary.unseen_failure_id = Some("failure".into());
        }),
    ]
}

#[test]
fn trim_keeps_a_finished_thread_until_its_completion_is_seen() {
    let base = Instant::now();
    let mut threads = keyed(vec![dormant("unseen", 10, base), dormant("seen", 10, base)]);
    let unread = HashSet::from(["codex:unseen".to_owned()]);
    Sessions::trim(&mut threads, base + Duration::from_secs(3600), &unread);
    assert_eq!(sorted_ids(&threads), ["codex:unseen"]);
    let seen = base + Duration::from_secs(3600);
    Sessions::trim(
        &mut threads,
        seen + Duration::from_secs(60),
        &HashSet::new(),
    );
    assert_eq!(
        sorted_ids(&threads),
        ["codex:unseen"],
        "idle time starts once the completion is seen"
    );
    Sessions::trim(&mut threads, seen + DORMANT_IDLE, &HashSet::new());
    assert!(threads.is_empty());
}

#[cfg(feature = "codex")]
#[test]
fn changing_cli_waits_for_own_turn_requests_and_queued_messages() {
    let sessions = Sessions::default();
    let thread = dormant("busy", 10, Instant::now());
    sessions
        .0
        .lock()
        .unwrap()
        .insert("codex:busy".into(), thread.clone());
    assert!(!sessions.agent_busy("codex"));
    for status in [ThreadStatus::Running, ThreadStatus::AwaitingInput] {
        thread.state.lock().unwrap().status = status;
        assert!(sessions.agent_busy("codex"));
        assert!(!sessions.agent_busy("codex-second"));
    }
    thread.state.lock().unwrap().status = ThreadStatus::Idle;
    thread.state.lock().unwrap().queue.push_back(QueuedMessage {
        id: "held".into(),
        content: vec![],
    });
    assert!(sessions.agent_busy("codex"));
    thread.state.lock().unwrap().queue.clear();
    assert!(!sessions.agent_busy("codex"));
}

#[test]
fn quit_protects_live_turns_until_they_finish() {
    let sessions = Sessions::default();
    let thread = dormant("live", 10, Instant::now());
    sessions
        .0
        .lock()
        .unwrap()
        .insert("codex:live".into(), thread.clone());
    {
        let mut state = thread.state.lock().unwrap();
        state.session = Some(Arc::new(QuietSession));
        state.status = ThreadStatus::Running;
    }
    assert!(matches!(&sessions.exit_work()[..],[ExitWork::Running(name)] if name == "live"));
    thread.state.lock().unwrap().status = ThreadStatus::AwaitingInput;
    assert!(matches!(
        &sessions.exit_work()[..],
        [ExitWork::AwaitingInput(_)]
    ));
    thread.state.lock().unwrap().status = ThreadStatus::Idle;
    assert!(sessions.exit_work().is_empty());
}

#[test]
fn quit_ignores_detached_history_but_preserves_unsent_work() {
    let sessions = Sessions::default();
    let thread = dormant("old", 10, Instant::now());
    sessions
        .0
        .lock()
        .unwrap()
        .insert("old".into(), thread.clone());
    {
        let mut state = thread.state.lock().unwrap();
        state.status = ThreadStatus::AwaitingInput;
        state.pending.insert("stale".into(), 0);
    }
    assert!(sessions.exit_work().is_empty());
    {
        let mut state = thread.state.lock().unwrap();
        state.side_questions = 1;
        state.queue_held = true;
        state.queue.push_back(QueuedMessage {
            id: "queued".into(),
            content: vec![],
        });
    }
    assert!(matches!(
        &sessions.exit_work()[..],
        [ExitWork::Queued(_, 1), ExitWork::SideQuestions(_, 1)]
    ));
}
