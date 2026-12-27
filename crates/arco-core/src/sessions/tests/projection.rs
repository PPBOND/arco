use super::*;

#[test]
fn updating_earlier_error_turn_end_does_not_overwrite_latest_idle_status() {
    let mut state = Timeline::new(new_summary("codex", "t1", "t1".into(), None));
    state.item(user("u1", Some("t1"), "first"));
    state.item(ItemDraft::turn_end(
        "t1",
        StopReason::Error,
        Some(1000),
        None,
        None,
    ));
    state.item(user("u2", Some("t2"), "second"));
    state.item(ItemDraft::turn_end(
        "t2",
        StopReason::EndTurn,
        Some(2000),
        Some(50),
        None,
    ));
    state.update_status();
    assert_eq!(state.summary.status, ThreadStatus::Idle);

    state.merge_history(vec![
        user("u1", Some("t1"), "first"),
        ItemDraft::turn_end("t1", StopReason::Error, Some(1000), Some(12), None),
        user("u2", Some("t2"), "second"),
        ItemDraft::turn_end("t2", StopReason::EndTurn, Some(2000), Some(50), None),
    ]);
    state.update_status();
    assert_eq!(state.summary.status, ThreadStatus::Idle);
}

#[test]
fn live_reused_turn_end_id_still_marks_thread_idle() {
    let mut state = Timeline::new(new_summary("codex", "t1", "t1".into(), None));
    state.item(ItemDraft::turn_end(
        "end",
        StopReason::EndTurn,
        Some(1000),
        None,
        None,
    ));
    state.item(ItemDraft::turn_end(
        "interrupt",
        StopReason::Cancelled,
        Some(1500),
        None,
        None,
    ));
    state.status = ThreadStatus::Running;
    state.update_status();
    assert_eq!(state.summary.status, ThreadStatus::Running);

    state.item(ItemDraft::turn_end(
        "end",
        StopReason::EndTurn,
        Some(2000),
        Some(40),
        None,
    ));
    state.update_status();
    assert_eq!(state.status, ThreadStatus::Idle);
    assert_eq!(state.summary.status, ThreadStatus::Idle);
}

#[tokio::test]
async fn active_list_observes_an_unflushed_failure_and_its_acknowledgment() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, crate::registry::Registry::default());
    let mut summary = new_summary("codex", "active", "active".into(), None);
    summary.live = true;
    summary.status = ThreadStatus::Idle;
    core.store.attached(&summary, &summary.title).unwrap();
    let mut state = Timeline::new(summary);
    state.summary.status = ThreadStatus::Error;
    state.summary.unseen_failure_id = Some("failed".into());
    let actor = core.sessions.insert(Arc::new(Thread::new(&core, state)));
    let list = core.active_threads().unwrap();
    assert_eq!(list.threads.len(), 1);
    assert_eq!(list.threads[0].unseen_failure_id.as_deref(), Some("failed"));
    actor.acknowledge_failure("failed");
    assert!(core.active_threads().unwrap().threads.is_empty());
}

#[test]
fn json_filter_never_drops_an_actual_case_folded_match() {
    for (text, query) in [
        ("MiXeD", "mixed"),
        ("Key", "key"),
        ("İ", "i"),
        ("A/B", "a/b"),
        ("Quote \"", "\""),
        ("中文 É", "é"),
        ("123", "2"),
        ("line\nbreak", "line\n"),
        (
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ),
    ] {
        let mut search = MessageSearch::new(query).unwrap();
        assert!(search.find("a", 1, text).is_some());
        assert!(search.may_match_json(&serde_json::to_string(text).unwrap()));
    }
    assert!(
        MessageSearch::new("key")
            .unwrap()
            .may_match_json(r#""\u006bey""#)
    );
}

fn streaming_answer(id: &str, turn: Option<&str>, text: &str) -> ItemDraft {
    let mut draft = assistant(id, turn, text);
    if let ItemKind::AgentMessage { streaming, .. } = &mut draft.kind {
        *streaming = true;
    }
    draft
}

#[test]
fn late_answer_text_replaces_the_closed_stream_on_all_clients() {
    let mut state = Timeline::new(new_summary("codex", "test", "Test".into(), None));
    state.item(streaming_answer("a", Some("t1"), "first"));
    assert!(matches!(
        state.delta("a".into(), " part".into()),
        Some(ThreadEvent::TextDelta { .. })
    ));
    state.item(assistant("a", Some("t1"), "first part"));
    let Some(ThreadEvent::ItemUpdated { item }) = state.delta("a".into(), " 末尾".into()) else {
        panic!("clients have discarded the streaming parser");
    };
    assert_eq!(item, state.items[0]);
    assert_eq!(message_text(&item.kind).unwrap(), "first part 末尾");
}

#[test]
fn fork_snapshot_keeps_its_original_tail_across_delta_and_reload() {
    let actor = dormant("fork", 10, Instant::now());
    let mut state = actor.state.lock().unwrap();
    let snapshot = state.items.clone();
    state.delta("message".into(), "next".into()).unwrap();
    assert_ne!(state.items[0], snapshot[0]);
    let updated = state.items.clone();
    state.clear_items();
    assert!(state.items.is_empty());
    assert_eq!(message_text(&snapshot[0].kind).unwrap(), "xxxxxxxxxx");
    assert_eq!(message_text(&updated[0].kind).unwrap(), "xxxxxxxxxxnext");
}

#[test]
fn deferred_pages_keep_the_source_and_all_other_blocks() {
    let mut state = Timeline::new(new_summary("codex", "id", "test".into(), None));
    let mut call = deferred_tool();
    for status in [
        ToolStatus::Completed,
        ToolStatus::Failed,
        ToolStatus::Cancelled,
        ToolStatus::InProgress,
        ToolStatus::Pending,
    ] {
        call.status = status;
        let original = Item {
            id: "id".into(),
            ordinal: 1,
            turn_id: None,
            ts: None,
            kind: ItemKind::ToolCall(call.clone()),
        };
        state.items = Arc::new(vec![original.clone()]);
        let mut expected = original.clone();
        if matches!(
            status,
            ToolStatus::Completed | ToolStatus::Failed | ToolStatus::Cancelled
        ) {
            let ItemKind::ToolCall(t) = &mut expected.kind else {
                unreachable!()
            };
            let ToolContent::Terminal {
                output,
                output_deferred,
                ..
            } = &mut t.content[1]
            else {
                unreachable!()
            };
            *output = String::new();
            *output_deferred = Some(true);
        }
        assert_eq!(state.page(1, None, true).items, [expected]);
        let mut summary = original.clone();
        let ItemKind::ToolCall(tool) = &mut summary.kind else {
            unreachable!()
        };
        tool.content.clear();
        let mode = crate::transcript::page::ToolOutput::Summary;
        assert_eq!(state.page(1, None, mode).items, [summary]);
        assert_eq!(state.page(1, None, false).items, [original]);
    }
}

fn deferred_tool() -> arco_proto::ToolCall {
    let terminal = |n| ToolContent::Terminal {
        command: Some("task".into()),
        cwd: None,
        output: "z".repeat(n),
        output_deferred: None,
        exit_code: Some(0),
    };

    ToolCall {
        call_id: "tool".into(),
        kind: ToolKind::Execute,
        name: None,
        title: "task".into(),
        status: ToolStatus::Completed,
        input: None,
        output: None,
        content: vec![
            terminal(8192),
            terminal(8193),
            ToolContent::Text {
                text: "keep".into(),
            },
        ],
        locations: Vec::new(),
        child_thread_ids: Vec::new(),
    }
}

#[test]
fn retained_size_tracks_capacity_and_same_length_reloads() {
    let actor = dormant("s", 10, Instant::now());
    let mut state = actor.state.lock().unwrap();
    let before = state.retained_bytes();
    state.clear_items();
    state.load_items(vec![assistant("message", None, &"a".repeat(50000))]);
    assert!(state.retained_bytes() > before + 49000);
}

#[tokio::test]
async fn cancelled_or_rejected_live_index_retries_and_shutdown_flushes_the_tail() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    let mut state = Timeline::new(new_summary("queue-fixture", "live", "Live".into(), None));
    state.session = Some(Arc::new(QuietSession));
    state.summary.live = true;
    let id = state.summary.id.clone();
    let thread = core.sessions.insert(Arc::new(Thread::new(&core, state)));
    let db = rusqlite::Connection::open(core.home.root().join(crate::storage::INDEX_FILE)).unwrap();
    let bodies = || {
        db.query_row(
            "SELECT count(*) FROM live_messages WHERE thread=?1",
            [&id],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    for key in ["first", "second"] {
        assert!(thread.handle(0, SessionEvent::Item(user(key, None, "same prompt"))));
    }
    thread.flush_index(false).unwrap();
    assert_eq!(bodies(), 2);
    assert!(thread.handle(0, SessionEvent::Item(assistant("answer", None, "word"))));
    db.execute_batch(
        "CREATE TRIGGER fail_body BEFORE INSERT ON live_messages
            BEGIN SELECT RAISE(ABORT,'failed live batch'); END;",
    )
    .unwrap();
    assert!(thread.flush_index(false).is_err());
    assert_eq!(bodies(), 2);
    assert!(thread.index_readiness().0);
    db.execute_batch("DROP TRIGGER fail_body").unwrap();
    let cancelled = arco_agent_api::blocking::Cancellation::default();
    cancelled.cancel();
    assert!(cancelled.scope(|| thread.flush_index(false)).is_err());
    assert!(thread.index_readiness().0);
    thread.flush_index(false).unwrap();
    assert_eq!(bodies(), 3);
    assert!(!thread.index_readiness().0);
    {
        let mut state = thread.state.lock().unwrap();
        state.clear_items();
        state.load_items(vec![streaming_answer("answer", None, "new")]);
        state.index_pending.request_body();
    }
    thread.flush_index(false).unwrap();
    assert_eq!(bodies(), 1);
    update_live_index(&thread, &core).await;
    assert!(!thread.state.lock().unwrap().index_pending.any());
    verify_index_recovery(core, id, db)
}

async fn update_live_index(
    thread: &Arc<crate::sessions::Thread>,
    core: &Arc<crate::service::Core>,
) {
    assert!(thread.handle(
        0,
        SessionEvent::TextDelta {
            item_id: "answer".into(),
            delta: " tail".into(),
        }
    ));
    assert!(thread.index_readiness().1);
    core.shutdown().await;
}

fn verify_index_recovery(core: Arc<Core>, id: String, db: rusqlite::Connection) {
    assert!(!core.store.get(&id).unwrap().unwrap().live);
    let hits = db
        .query_row(
            "SELECT count(*) FROM messages WHERE messages MATCH 'tail'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap();
    assert_eq!(hits, 1);
}

#[test]
fn incremental_projection_queues_only_changed_bodies_and_preserves_concurrent_writes() {
    let mut state = Timeline::new(new_summary("codex", "live", "Live".into(), None));
    state.load_items(
        (0..4096)
            .map(|i| assistant(&format!("m{i}"), None, "body"))
            .collect(),
    );
    let mut cache = live_index::Cache::default();
    let snapshot = |cache: &mut live_index::Cache, state: &Timeline| {
        cache
            .snapshot(
                state.index_source,
                false,
                state.summary.updated_at,
                &state.items,
                &state.native_children,
                &state.index_pending,
            )
            .project(&state.summary)
            .unwrap()
    };
    let first = snapshot(&mut cache, &state);
    assert!(first.replace);
    assert_eq!(first.messages.len(), 4096);
    cache.committed();
    state.item(assistant("m2000", None, "replacement"));
    state.index_pending.options();
    state.index_pending.summary();
    let revision = state.index_pending.revision;
    let patch = snapshot(&mut cache, &state);
    assert_eq!(patch.messages.len(), 1);
    assert_eq!(patch.messages[0].text, "replacement");
    assert!(!patch.seed && !patch.replace);
    state.item(assistant("m4096", None, "appended"));
    state.index_pending.options();
    state.index_pending.summary();
    state.index_pending.committed(revision, true);
    cache.committed();
    assert!(state.index_pending.summary.is_some() && state.index_pending.options.is_some());
    let patch = snapshot(&mut cache, &state);
    assert_eq!(patch.messages.len(), 1);
    assert_eq!(patch.messages[0].item_id, "m4096");
    let revision = state.index_pending.revision;
    state.index_pending.committed(revision, true);
    assert!(!state.index_pending.any());
}
