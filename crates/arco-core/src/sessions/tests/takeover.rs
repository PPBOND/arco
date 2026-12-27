use super::*;

#[tokio::test]
async fn meter_snapshot_skips_attachments_queue_commands_and_catalogues() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(
        home,
        crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
    );
    let mut state = Timeline::new(new_summary("codex", "meter", "title".into(), None));
    state.item(user("user", Some("turn"), &"x".repeat(1024 * 1024)));
    let first = state.items.last().unwrap().ordinal + 1;
    for _ in 0..32 {
        state
            .enqueue(
                &core,
                vec![ContentBlock::Text {
                    text: "queued".repeat(1000),
                }],
                None,
            )
            .unwrap();
    }
    let seq = state.seq;
    state.usage.last_turn = Some(arco_proto::TokenUsage {
        context_used: Some(41),
        ..Default::default()
    });
    let thread = Thread::new(&core, state);
    let header = thread.header();
    assert!(header.queued);
    assert_eq!(header.seq, seq);
    assert_eq!(header.next_ordinal, first);
    assert_eq!(header.last_turn.unwrap().context_used, Some(41));
    assert_eq!(header.thread.title, "title");
    let (small, before) = thread.meter_snapshot(8, false);
    assert_eq!(before, first);
    assert!(small.items.is_empty() && small.commands.is_empty() && small.queue.is_empty());
    assert_eq!(thread.state.lock().unwrap().queue.len(), 32);
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tx.send(arco_agent_api::SubmissionReply::Received).unwrap();
    drop(tx);
    let mut slot = Some(rx);
    assert_eq!(
        take_ready_reply(&mut slot, "codex:meter"),
        Some(Some(arco_agent_api::SubmissionReply::Received))
    );
    assert!(slot.is_none());
}

#[tokio::test]
async fn takeover_races_never_enqueue_or_lose_custody() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    let mut state = Timeline::new(new_summary("queue-fixture", "target", "T".into(), None));
    state.session = Some(Arc::new(QuietSession));
    let thread = core.sessions.insert(Arc::new(Thread::new(&core, state)));
    assert!(thread.route_ready());
    thread.reservation.store(1, Ordering::Release);
    let drain = thread.operations.lock().await;
    assert!(!thread.claim_route());
    assert!(core.sessions.routing_busy());
    drop(drain);
    verify_route_race(&thread).await;
    let body = vec![ContentBlock::Text {
        text: "private".into(),
    }];
    thread.state.lock().unwrap().status = ThreadStatus::Running;
    assert_eq!(
        thread
            .send_inner(body.clone(), Some(ThreadSendMode::Queue), None, true)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
    {
        let mut s = thread.state.lock().unwrap();
        assert!(s.queue.is_empty());
        s.status = ThreadStatus::Idle;
        s.managed = true;
        s.enqueue(&core, body.clone(), None).unwrap();
        s.queue_ops.insert("q:1".into(), 77);
    }
    assert_eq!(
        thread
            .send_inner(body.clone(), None, None, true)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
    assert_eq!(thread.detach(true).await.unwrap_err().code, ErrorCode::Busy);
    thread
        .dispatch_content(body, Some(ThreadSendMode::Queue), None)
        .await
        .unwrap();
    let s = thread.state.lock().unwrap();
    assert_eq!(s.queue.len(), 2);
    assert_eq!(s.queue.front().unwrap().id, "q:1");
    assert!(!s.queue_held);
}

async fn verify_route_race(thread: &Arc<crate::sessions::Thread>) {
    assert!(thread.claim_route());
    let trace = Arc::new(arco_agent_api::SubmissionTrace::default());
    trace.reservation.set(thread.reservation.clone()).unwrap();
    arco_agent_api::SUBMISSION_TRACE
        .scope(trace, async {
            assert!(thread.cancel_takeover());
            assert!(arco_agent_api::claim_prompt(&QuietSession).is_err());
            thread.reservation.store(1, Ordering::Release);
            assert!(thread.claim_route());
            arco_agent_api::claim_prompt(&QuietSession).unwrap();
            assert!(!thread.cancel_takeover());
            assert!(arco_agent_api::claim_prompt(&QuietSession).is_err());
        })
        .await;
    thread.reservation.store(0, Ordering::Release);
}

#[tokio::test]
async fn native_queue_edits_are_immediate_during_a_slow_steer() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    let mut state = Timeline::new(new_summary("queue-fixture", "steer", "Q".into(), None));
    for text in ["sending", "editable"] {
        state
            .enqueue(&core, vec![ContentBlock::Text { text: text.into() }], None)
            .unwrap();
    }
    state.steering_queue = Some("q:1".into());
    let thread = Arc::new(Thread::new(&core, state));
    let _slow_send = thread.operations.lock().await;
    tokio::time::timeout(Duration::from_millis(250), async {
        assert_eq!(
            thread.cancel_queued("q:1").await.unwrap_err().code,
            ErrorCode::Busy
        );
        assert!(thread.cancel_queued("q:2").await.unwrap());
    })
    .await
    .unwrap();
    assert_eq!(thread.state.lock().unwrap().queue.len(), 1);
}

#[tokio::test]
async fn empty_policy_does_not_enroll_and_managed_steer_explains_queueing() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    let mut state = Timeline::new(new_summary("queue-fixture", "idle", "Q".into(), None));
    let id = state.summary.id.clone();
    state.session = Some(Arc::new(QuietSession));
    let thread = core.sessions.insert(Arc::new(Thread::new(&core, state)));
    for empty in [Some(0), None] {
        core.set_policy(arco_proto::conversation::Policy {
            thread_id: id.clone(),
            limit: empty,
            warning: empty,
            reset: true,
        })
        .await
        .unwrap();
        assert!(!core.managed_thread(&id));
        assert!(!core.home.root().join("conversations.sqlite3").exists());
    }
    {
        let mut state = thread.state.lock().unwrap();
        state.managed = true;
        state.status = ThreadStatus::Running;
    }
    thread
        .dispatch_content(
            vec![ContentBlock::Text {
                text: "follow up".into(),
            }],
            Some(ThreadSendMode::Steer),
            None,
        )
        .await
        .unwrap();
    let state = thread.state.lock().unwrap();
    assert_eq!(state.queue.len(), 1);
    assert!(state.items.iter().any(|item|matches!(&item.kind,ItemKind::Notice{level:NoticeLevel::Info,text,..} if text.contains("next turn"))));
}

#[tokio::test]
async fn workflow_dispatch_and_completion_are_bound_to_the_first_turn() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    let mut state = Timeline::new(new_summary("queue-fixture", "live", "Test".into(), None));
    state.session = Some(Arc::new(QuietSession));
    state.summary.live = true;
    let thread = Arc::new(Thread::new(&core, state));
    let operation = thread.operations.lock().await;
    let actor = thread.clone();
    let competing = tokio::spawn(async move {
        actor
            .send_workflow(
                "step".into(),
                &std::sync::atomic::AtomicBool::new(false),
                &Arc::new(tokio::sync::Notify::new()),
            )
            .await
    });
    tokio::task::yield_now().await;
    thread.state.lock().unwrap().status = ThreadStatus::Running;
    drop(operation);
    assert_eq!(competing.await.unwrap().unwrap_err().code, ErrorCode::Busy);
    assert!(thread.snapshot(Some(1)).queue.is_empty());
    let wake = Arc::new(tokio::sync::Notify::new());
    let end = |id: &str| ItemDraft {
        id: format!("{id}:end"),
        turn_id: Some(id.into()),
        ts: None,
        kind: ItemKind::TurnEnd {
            stop_reason: StopReason::EndTurn,
            usage: None,
            duration_ms: None,
        },
    };
    {
        let mut state = thread.state.lock().unwrap();
        state.item(assistant("first", Some("step"), "step answer"));
        state.item(assistant("stray", Some("other"), "unrelated"));
        state.item(end("step"));
        state.item(assistant("second", Some("manual"), "manual answer"));
        state.item(end("manual"));
        assert!(state.confirm_turn_end("manual:end".into()));
    }
    assert!(thread.workflow_progress(0, &wake).1.is_none());
    assert!(
        thread
            .state
            .lock()
            .unwrap()
            .confirm_turn_end("step:end".into())
    );
    assert_eq!(
        thread.workflow_progress(0, &wake).1.as_deref(),
        Some("step answer")
    );
    let first = {
        let mut state = thread.state.lock().unwrap();
        state.summary.agent_id = "claude".into();
        let first = state.items.len();
        state.item(assistant(
            "claude-message",
            Some("request-id"),
            "Claude answer",
        ));
        state.item(end("assistant-uuid"));
        assert!(state.confirm_turn_end("assistant-uuid:end".into()));
        first
    };
    assert_eq!(
        thread.workflow_progress(first, &wake).1.as_deref(),
        Some("Claude answer")
    );
}

#[tokio::test]
async fn stopped_managed_queue_allows_desktop_control_and_resume() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    let mut state = Timeline::new(new_summary("queue-fixture", "source", "A".into(), None));
    state.managed = true;
    state
        .enqueue(
            &core,
            vec![ContentBlock::Text {
                text: "queued".into(),
            }],
            Some(("paired".into(), "r".into())),
        )
        .unwrap();
    let thread = Arc::new(Thread::new(&core, state));
    thread.reservation.store(1, Ordering::Release);
    thread.interrupt().await.unwrap();
    assert_eq!(thread.reservation.load(Ordering::Acquire), 2);
    assert!(thread.queue_blocked());
    assert!(thread.resume_stopped().await.is_err());
    assert!(thread.resume_takeover().await.is_err());
    assert_eq!(thread.reservation.load(Ordering::Acquire), 2);
    assert!(thread.queue_blocked());
    assert!(thread.cancel_queued("q:1").await.unwrap());
    thread.resume_takeover().await.unwrap();
    assert_eq!(thread.reservation.load(Ordering::Acquire), 1);
    thread.reset_management();
    assert!(!thread.state.lock().unwrap().managed);
}

#[tokio::test]
async fn takeover_resume_parks_the_old_body_without_draining_it() {
    let folder = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(folder.path().join(".arco"), folder.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    let mut state = Timeline::new(new_summary("queue-fixture", "queued", "Q".into(), None));
    let id = state.summary.id.clone();
    state.session = Some(Arc::new(RefusingSession));
    state.summary.live = true;
    let thread = core.sessions.insert(Arc::new(Thread::new(&core, state)));
    core.set_policy(arco_proto::conversation::Policy {
        thread_id: id.clone(),
        limit: Some(1000000),
        warning: None,
        reset: false,
    })
    .await
    .unwrap();
    let body = vec![ContentBlock::Text {
        text: "  first\r\n".into(),
    }];
    let key = ("local".to_owned(), "held".to_owned());
    let (seq, _) = core
        .admit_native(thread.meter_snapshot(1, false), &body, Some(&key), false)
        .await
        .unwrap()
        .unwrap();
    core.settle_native(seq, &Ok(true), true, None, None, None)
        .await
        .unwrap();
    {
        let mut state = thread.state.lock().unwrap();
        state.managed = true;
        state.enqueue(&core, body.clone(), Some(key)).unwrap();
        state.queue_ops.insert("q:1".into(), seq);
    }
    thread.reservation.store(1, Ordering::Release);
    thread.interrupt().await.unwrap();
    thread.resume_takeover().await.unwrap();
    assert!(thread.route_ready());
    assert_eq!(
        core.recover_entry(id.clone(), seq, false).await.unwrap(),
        body
    );
    core.recover_entry(id, seq, true).await.unwrap();
}

#[tokio::test]
async fn takeover_gate_separates_native_send_and_stop() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    let state = Timeline::new(new_summary("queue-fixture", "source", "A".into(), None));
    let thread = Arc::new(Thread::new(&core, state));
    let _reservation = thread.route_gate.write().await;
    let stopped = thread.cancel_route.subscribe();
    let body = vec![ContentBlock::Text {
        text: "  unchanged  ".into(),
    }];
    let error = thread.send(body, None, None).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Busy);
    thread.interrupt().await.unwrap();
    assert!(stopped.has_changed().unwrap());
    assert!(thread.route_ready());
}

#[tokio::test]
async fn queued_input_survives_a_failed_send_and_a_closed_session() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    let mut state = Timeline::new(new_summary("queue-fixture", "queued", "Q".into(), None));
    state.session = Some(Arc::new(RefusingSession));
    state.summary.live = true;
    let thread = Arc::new(Thread::new(&core, state));
    let content = vec![ContentBlock::Text {
        text: "Later".into(),
    }];
    thread
        .state
        .lock()
        .unwrap()
        .enqueue(&core, content.clone(), None)
        .unwrap();
    assert!(thread.ready_to_send());

    thread.send_queued().await;
    {
        let state = thread.state.lock().unwrap();
        assert_eq!(state.queue.len(), 1, "a failed send keeps the message");
        assert!(state.queue_held);
        assert!(state.has_work());
    }
    assert!(!thread.ready_to_send(), "a held queue waits for the user");

    let generation = thread.state.lock().unwrap().generation;
    thread.handle(
        generation,
        SessionEvent::Closed {
            error: Some("exited".into()),
        },
    );
    let state = thread.state.lock().unwrap();
    assert!(state.session.is_none());
    assert_eq!(state.queue.len(), 1, "a closed session keeps queued input");
    assert_eq!(*state.queue[0].content, content);
    assert!(state.queue_held);
}

/// The queue and the receipt of a message change together or not at all.
#[tokio::test]
async fn a_queued_message_stays_until_its_receipt_is_cancelled() {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
    let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
    let mut state = Timeline::new(new_summary("queue-fixture", "queued", "Q".into(), None));
    let id = state.summary.id.clone();
    state.session = Some(Arc::new(RefusingSession));
    state.summary.live = true;
    let thread = core.sessions.insert(Arc::new(Thread::new(&core, state)));
    core.set_policy(arco_proto::conversation::Policy {
        thread_id: id,
        limit: Some(1_000_000),
        warning: None,
        reset: false,
    })
    .await
    .unwrap();
    let body = |text: &str| vec![ContentBlock::Text { text: text.into() }];
    let key = ("local".to_owned(), "first".to_owned());
    let (seq, _) = core
        .admit_native(
            thread.meter_snapshot(1, false),
            &body("first"),
            Some(&key),
            false,
        )
        .await
        .unwrap()
        .unwrap();
    core.settle_native(seq, &Ok(true), true, None, None, None)
        .await
        .unwrap();
    {
        let mut state = thread.state.lock().unwrap();
        state.managed = true;
        state.enqueue(&core, body("first"), Some(key)).unwrap();
        state.queue_ops.insert("q:1".into(), seq);
        state.enqueue(&core, body("second"), None).unwrap();
    }
    let ledger =
        rusqlite::Connection::open(core.home.root().join("conversations.sqlite3")).unwrap();
    ledger.busy_timeout(Duration::from_secs(5)).unwrap();
    let phase = || {
        let phase = "SELECT phase FROM operation WHERE seq=?1";
        ledger
            .query_row(phase, [seq], |row| row.get::<_, String>(0))
            .unwrap()
    };
    ledger
        .execute_batch(
            "CREATE TRIGGER fail_cancel BEFORE UPDATE OF phase ON operation
                WHEN NEW.phase='cancelled' BEGIN SELECT RAISE(ABORT,'disk fault'); END;",
        )
        .unwrap();
    let before = thread.snapshot(Some(1));
    assert!(thread.cancel_queued("q:1").await.is_err());
    let after = thread.snapshot(Some(1));
    assert_eq!((after.seq, &after.queue), (before.seq, &before.queue));
    assert_eq!(*after.queue[0].content, body("first"));
    assert_eq!(thread.state.lock().unwrap().queue_ops["q:1"], seq);
    assert_eq!(phase(), "queued");

    ledger.execute_batch("DROP TRIGGER fail_cancel").unwrap();
    assert!(thread.cancel_queued("q:1").await.unwrap());
    assert_eq!(phase(), "cancelled");
    let after = thread.snapshot(Some(1)).queue;
    assert_eq!(after, before.queue[1..]);
    assert!(thread.state.lock().unwrap().queue_ops.is_empty());
    assert!(!thread.cancel_queued("q:1").await.unwrap());
}
