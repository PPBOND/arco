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
    let registry = Registry::from_settings(&settings, std::path::Path::new("")).unwrap();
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

#[cfg(all(feature = "claude", feature = "codex"))]
#[tokio::test]
async fn an_mcp_key_restarts_the_agents_that_use_the_server() {
    use crate::{home::Home, registry::Registry};
    use arco_proto::rpc::McpKeysParams;
    use serde_json::json;
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join("arco"), root.path().into()).unwrap();
    let binary = root.path().join("fixture.exe");
    let config = json!({"agents":{
        "codex":{"enabled":true,"binaryPath":binary,"env":{"CODEX_HOME":root.path()},
            "mcpServers":[{"name":"Docs","enabled":true,"command":"docs","envVars":["DOCS_KEY"]}]},
        "claude":{"enabled":true,"binaryPath":binary,"env":{"CLAUDE_CONFIG_DIR":root.path()},
            "mcpServers":[{"name":"docs","enabled":false,"command":"docs","envVars":["DOCS_KEY"]}]}
    }});
    let (settings, ()) = home.update_settings(config, |_, _| Ok(())).unwrap();
    let data = home.root().to_owned();
    let registry = Registry::from_settings(&settings, &data).unwrap();
    let core = Core::new(home, registry);
    let set = |server: &str, key: &str| {
        core.set_mcp_keys(McpKeysParams {
            server: server.into(),
            keys: [("DOCS_KEY".to_owned(), key.to_owned())].into(),
        })
    };
    let kept = || crate::mcp::stored_key(&data, "docs", "DOCS_KEY");
    let same = |old: &Registry, agent: &str| {
        Arc::ptr_eq(
            &old.get(agent).unwrap(),
            &core.registry().get(agent).unwrap(),
        )
    };
    // Nobody uses this one, so nobody starts again.
    let old = core.registry();
    set("other", "one").await.unwrap();
    assert!(same(&old, "codex") && same(&old, "claude"));
    let result = set("docs", " two ").await.unwrap();
    assert_eq!(result.stored["docs"], ["DOCS_KEY"]);
    assert_eq!(result.stored["other"], ["DOCS_KEY"]);
    assert_eq!(kept().as_deref(), Some("two"));
    // It is switched off for Claude Code.
    assert!(!same(&old, "codex") && same(&old, "claude"));
    // An agent that works keeps running on the key it has, and so does the next start.
    let busy = core.registry();
    let lease = busy.enter("codex", true).await.unwrap();
    assert_eq!(
        set("docs", "three").await.unwrap_err().code,
        ErrorCode::Busy
    );
    assert_eq!(kept().as_deref(), Some("two"));
    drop(lease);
    assert!(!set("docs", "").await.unwrap().stored.contains_key("docs"));
    assert_eq!(kept(), None);
    // The settings, which clients read, never had the key.
    let config = std::fs::read_to_string(data.join("config.json")).unwrap();
    assert!(config.contains("DOCS_KEY") && !config.contains("two"));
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
fn retention_cases() -> [UnsavedCase; 7] {
    [
        ("live", |state| {
            state.session = Some(Arc::new(QuietSession));
        }),
        ("queued", |state| {
            state.queue.push_back(QueuedMessage {
                id: "q1".into(),
                content: Default::default(),
            });
        }),
        ("steering", |state| state.steering_queue = Some("q1".into())),
        ("side-question", |state| state.side_questions = 1),
        ("index", |state| state.index_pending.request_body()),
        ("text", |state| state.index_pending.item(0, false)),
        ("options", |state| state.index_pending.options()),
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
        content: Default::default(),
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
            content: Default::default(),
        });
    }
    assert!(matches!(
        &sessions.exit_work()[..],
        [ExitWork::Queued(_, 1), ExitWork::SideQuestions(_, 1)]
    ));
}

/// A session whose agent left processes running beside its own helper, as Codex does with MCP
/// servers.
struct LeftBehind(usize);

#[arco_agent_api::async_trait]
impl Session for LeftBehind {
    fn native_id(&self) -> &str {
        "left"
    }
    async fn send(&self, _: Vec<ContentBlock>) -> Result<()> {
        Ok(())
    }
    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }
    async fn set_option(&self, _: &str, _: &str) -> Result<Vec<ConfigOption>> {
        Ok(Vec::new())
    }
    async fn respond(&self, _: &str, _: RequestResolution) -> Result<()> {
        Ok(())
    }
    async fn detach(&self) {}
    fn background_processes(&self) -> usize {
        self.0 + 1
    }
    fn exit_background_count(&self) -> Option<usize> {
        Some(self.0)
    }
    fn wire_log(&self) -> Arc<arco_agent_api::WireLog> {
        Arc::new(arco_agent_api::WireLog::default())
    }
}

#[tokio::test]
async fn leftover_processes_stop_a_deletion_or_rollback_until_the_user_goes_on() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    let open = |id: &str, work| {
        let mut state = Timeline::new(new_summary("queue-fixture", id, "T".into(), None));
        state.session = Some(Arc::new(LeftBehind(work)));
        core.sessions.insert(Arc::new(Thread::new(&core, state)))
    };
    let live = |thread: &Thread| thread.state.lock().unwrap().session.is_some();

    let deleted = open("deleted", 2);
    let refused = deleted.purge(false).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::BackgroundWork);
    assert!(refused.message.starts_with("2 background process(es)"));
    assert!(live(&deleted), "the session goes on after a refusal");
    // This agent has no deletion of its own, so its refusal is what follows the release.
    let unsupported = deleted.purge(true).await.unwrap_err();
    assert_eq!(unsupported.code, ErrorCode::NotResumable);
    assert!(!live(&deleted));

    let rewound = open("rewound", 1);
    let refused = rewound.rollback("turn", "gone", false).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::BackgroundWork);
    assert!(live(&rewound));
    let changed = rewound.rollback("turn", "gone", true).await.unwrap_err();
    assert!(changed.message.starts_with("The conversation changed"));
    assert!(!live(&rewound));

    // The helper that belongs to the CLI is nothing to ask about.
    let quiet = open("quiet", 0);
    let unsupported = quiet.purge(false).await.unwrap_err();
    assert_eq!(unsupported.code, ErrorCode::NotResumable);
    assert!(!live(&quiet));

    // Another account ends only what has nothing left to do.
    let [idle, left, running] = [("idle", 0), ("left", 1), ("running", 0)].map(|(id, work)| {
        let thread = open(id, work);
        if id == "running" {
            thread.state.lock().unwrap().status = ThreadStatus::Running;
        }
        thread
    });
    core.sessions.release_idle("another-agent").await;
    assert!(live(&idle));
    core.sessions.release_idle("queue-fixture").await;
    assert_eq!(
        [&idle, &left, &running].map(|t| live(t)),
        [false, true, true]
    );
}

#[tokio::test]
async fn an_image_left_out_of_a_page_reads_on_its_own_in_the_size_shown() {
    use arco_proto::rpc::{FilePreviewContent, ThreadImageParams};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_fn(900, 600, |x, y| {
        image::Rgb([(x ^ y) as u8, x as u8, y as u8])
    })
    .write_to(&mut png, image::ImageFormat::Png)
    .unwrap();
    let mut state = Timeline::new(new_summary("queue-fixture", "shot", "T".into(), None));
    let mut message = user("u", None, "look");
    let ItemKind::UserMessage { content, .. } = &mut message.kind else {
        unreachable!()
    };
    content.push(ContentBlock::Image {
        mime_type: "image/png".into(),
        data: Some(STANDARD.encode(png.into_inner())),
        uri: None,
    });
    state.load_items(vec![message]);
    let ordinal = state.items[0].ordinal;
    core.sessions.insert(Arc::new(Thread::new(&core, state)));
    let read = |ordinal, index, edge| {
        core.read_thread_image(ThreadImageParams {
            thread_id: "queue-fixture:shot".into(),
            ordinal,
            index,
            edge,
        })
    };
    let FilePreviewContent::Image {
        mime_type,
        base64,
        full_size,
    } = read(ordinal, 1, Some(300)).await.unwrap()
    else {
        panic!("expected an image")
    };
    assert_eq!(
        (mime_type.as_str(), full_size),
        ("image/jpeg", Some((900, 600)))
    );
    let shown = image::load_from_memory(&STANDARD.decode(base64).unwrap()).unwrap();
    assert_eq!((shown.width(), shown.height()), (300, 200));
    for (ordinal, index) in [(ordinal, 0), (ordinal, 7), (ordinal + 1, 1)] {
        assert_eq!(
            read(ordinal, index, None).await.unwrap_err().code,
            ErrorCode::NotFound
        );
    }
}

/// Whether these are the same messages, and not copies that hold their pictures once more.
fn shares<'a>(
    one: impl IntoIterator<Item = &'a QueuedMessage>,
    other: impl IntoIterator<Item = &'a QueuedMessage>,
) -> bool {
    let content = |message: &'a QueuedMessage| Arc::as_ptr(&message.content);
    one.into_iter()
        .map(content)
        .eq(other.into_iter().map(content))
}

#[tokio::test]
async fn every_view_of_the_queue_shares_its_messages() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    let mut state = Timeline::new(new_summary("queue-fixture", "queued", "Q".into(), None));
    state.session = Some(Arc::new(RefusingSession));
    state.summary.live = true;
    let body = |text: &str| vec![ContentBlock::Text { text: text.into() }];
    for text in ["first", "second", "third"] {
        state.enqueue(&core, body(text), None).unwrap();
    }
    let thread = Arc::new(Thread::new(&core, state));
    let queue = || thread.state.lock().unwrap().queue.clone();
    let opened = thread.snapshot(None).queue;
    assert!(shares(&opened, &queue()));
    let events = thread.events_after(0).unwrap();
    assert_eq!(events.len(), 3);
    for (at, event) in events.iter().enumerate() {
        let ServerEvent::Thread {
            event: ThreadEvent::Queue { messages },
            ..
        } = &**event
        else {
            panic!("{event:?}")
        };
        assert!(shares(messages, &opened[..=at]));
    }

    // The agent gets a copy of its own, and the message that it refused is still the same one.
    thread.send_queued().await;
    assert!(thread.queue_blocked());
    assert!(shares(&opened, &queue()));

    // Taking one back changes neither the others nor what a client already has.
    assert!(thread.cancel_queued("q:2").await.unwrap());
    assert!(shares([&opened[0], &opened[2]], &queue()));
    assert_eq!(*opened[1].content, body("second"));
}

/// Every change of the queue tells clients the whole queue. Without a limit, 32 messages with a
/// picture of 1 MiB each would count as 528 MiB, and the pictures would stay after they were sent.
#[tokio::test]
async fn what_clients_can_catch_up_on_does_not_grow_with_the_pictures_in_the_queue() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    for count in [8, 16, 32] {
        let mut state = Timeline::new(new_summary("queue-fixture", "live", "T".into(), None));
        let contents: Vec<_> = (0..count)
            .map(|at| {
                vec![ContentBlock::Image {
                    mime_type: "image/png".into(),
                    data: Some(char::from(b'A' + at).to_string().repeat(1 << 20)),
                    uri: None,
                }]
            })
            .collect();
        for content in &contents {
            state.enqueue(&core, content.clone(), None).unwrap();
            assert!(state.events.bytes() <= RETAINED_EVENT_BYTES);
        }
        let thread = Arc::new(Thread::new(&core, state));
        // A client that is behind opens the conversation again and has every picture then.
        assert!(thread.events_after(0).is_none());
        let opened = thread.snapshot(None);
        let whole = opened.queue.iter().map(|q| &*q.content).eq(&contents);
        assert!(whole, "{count} messages");
        assert!(shares(&opened.queue, &thread.state.lock().unwrap().queue));
        assert!(thread.events_after(opened.seq).unwrap().is_empty());
        let usage = ThreadUsage::default();
        let event = ThreadEvent::Usage { usage };
        thread.state.lock().unwrap().emit(&core, event);
        assert_eq!(thread.events_after(opened.seq).unwrap().len(), 1);
        assert!(thread.events_after(opened.seq - 1).is_none());

        // The user takes one back while a client opens the conversation. That client catches up if
        // the rest is small enough, and opens it again otherwise.
        let known = thread.snapshot(None);
        assert!(thread.cancel_queued("q:1").await.unwrap());
        let missed = thread.events_after(known.seq);
        assert_eq!(missed.map(|events| events.len()), (count == 8).then_some(1));
        assert!(thread.state.lock().unwrap().events.bytes() <= RETAINED_EVENT_BYTES);
        assert!(shares(&thread.snapshot(None).queue, &known.queue[1..]));
        assert!(*known.queue[0].content == contents[0]);
    }
}

#[tokio::test]
async fn small_events_stay_up_to_their_number() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    let mut state = Timeline::new(new_summary("queue-fixture", "live", "T".into(), None));
    for _ in 0..RETAINED_EVENTS + 44 {
        let usage = ThreadUsage::default();
        state.emit(&core, ThreadEvent::Usage { usage });
    }
    let latest = state.seq;
    let thread = Thread::new(&core, state);
    let oldest = latest - RETAINED_EVENTS as u64;
    let events = thread.events_after(oldest).unwrap();
    let seqs = events.iter().map(|event| match &**event {
        ServerEvent::Thread { seq, .. } => *seq,
        other => panic!("{other:?}"),
    });
    assert!(seqs.eq(oldest + 1..=latest));
    assert!(thread.events_after(oldest - 1).is_none());
}
