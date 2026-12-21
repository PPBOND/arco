use super::*;
use arco_proto::rpc::RelayInterruptParams;

fn fixture() -> (tempfile::TempDir, Arc<Core>, Arc<Thread>) {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(
        home,
        crate::registry::Registry::new([Arc::new(QueueAgent) as Arc<dyn arco_agent_api::Agent>])
            .unwrap(),
    );
    let mut state = Timeline::new(new_summary("queue-fixture", "live", "Test".into(), None));
    state.status = ThreadStatus::Running;
    state.session = Some(Arc::new(QuietSession));
    state.relay.attach(true);
    let thread = Arc::new(Thread::new(&core, state));
    (root, core, thread)
}
fn turn(thread: &Thread) -> RelayInterruptParams {
    let actions = thread.relay_actions().unwrap();
    RelayInterruptParams {
        thread_id: thread.state.lock().unwrap().summary.id.clone(),
        incarnation: actions.incarnation.unwrap(),
        turn_id: actions.turn_id.unwrap(),
    }
}

#[tokio::test]
async fn stop_and_send_prioritizes_only_the_confirmed_queue_entry() {
    for managed in [false, true] {
        let (_root, core, thread) = fixture();
        let stale = turn(&thread);
        {
            let mut state = thread.state.lock().unwrap();
            state.managed = managed;
            state.relay.start();
            for body in ["first", "second", "third"] {
                state
                    .enqueue(
                        &core,
                        vec![ContentBlock::Text { text: body.into() }],
                        Some(("device".into(), body.into())),
                    )
                    .unwrap();
            }
        }
        let current = turn(&thread);
        assert!(
            thread
                .stop_and_send_queued("q:2", "device", Some(&stale))
                .await
                .is_err()
        );
        assert!(
            thread
                .stop_and_send_queued("q:2", "other", Some(&current))
                .await
                .is_err()
        );
        thread
            .stop_and_send_queued("q:2", "device", Some(&current))
            .await
            .unwrap();
        assert!(
            thread
                .stop_and_send_queued("q:1", "device", Some(&current))
                .await
                .is_err()
        );
        let mut state = thread.state.lock().unwrap();
        assert_eq!(
            state
                .queue
                .iter()
                .map(|e| e.id.as_str())
                .collect::<Vec<_>>(),
            ["q:2", "q:1", "q:3"]
        );
        assert!(!state.ready_to_send());
        state.status = ThreadStatus::Idle;
        assert!(state.ready_to_send());
    }
}

#[tokio::test]
async fn relay_stop_holds_managed_queue_and_clears_unmanaged_only_for_current_turn() {
    for managed in [false, true] {
        let (_root, core, thread) = fixture();
        let stale = turn(&thread);
        {
            let mut state = thread.state.lock().unwrap();
            state.managed = managed;
            state.relay.start();
            state
                .enqueue(
                    &core,
                    vec![ContentBlock::Text {
                        text: "queued".into(),
                    }],
                    None,
                )
                .unwrap();
        }
        if managed {
            thread.reservation.store(1, Ordering::Release)
        }
        assert!(thread.interrupt_relay(stale).await.is_err());
        assert_eq!(
            thread.reservation.load(Ordering::Acquire),
            u8::from(managed)
        );
        assert_eq!(thread.state.lock().unwrap().queue.len(), 1);
        let valid = turn(&thread);
        thread.interrupt_relay(valid.clone()).await.unwrap();
        assert!(thread.interrupt_relay(valid).await.is_err());
        let state = thread.state.lock().unwrap();
        assert_eq!(state.queue.len(), usize::from(managed));
        assert_eq!(state.queue_held, managed);
        assert_eq!(
            thread.reservation.load(Ordering::Acquire),
            if managed { 2 } else { 0 }
        );
    }
}

#[tokio::test]
async fn relay_approval_reuse_and_concurrency() {
    let (_root, _core, thread) = fixture();
    let request = approval_request();
    thread.state.lock().unwrap().item(request.clone());
    let guard = || {
        let actions = thread.relay_actions().unwrap();
        (
            actions.incarnation.unwrap(),
            actions.pending_actions[0].action_id.clone(),
        )
    };
    let params = ThreadRespondParams {
        thread_id: "queue-fixture:live".into(),
        request_id: "71".into(),
        resolution: RequestResolution::Cancelled,
    };
    let stale = guard();
    {
        let mut state = thread.state.lock().unwrap();
        state.generation += 1;
        state.session = Some(Arc::new(QuietSession));
        state.relay.attach(true);
        state.item(request);
    }
    let current = guard();
    assert!(
        thread
            .respond_guarded(
                params.clone(),
                Some((stale.0.clone(), current.1.clone())),
                "phone"
            )
            .await
            .is_err()
    );
    assert!(
        thread
            .respond_guarded(params.clone(), Some((current.0.clone(), stale.1)), "phone")
            .await
            .is_err()
    );
    let (a, b) = tokio::join!(
        thread.respond_guarded(params.clone(), Some(current.clone()), "phone"),
        thread.respond_guarded(params, Some(current), "phone")
    );
    assert_ne!(a.is_ok(), b.is_ok());
    assert!(thread.relay_actions().unwrap().pending_actions.is_empty());
}

fn approval_request() -> ItemDraft {
    ItemDraft {
        id: "approval".into(),
        ts: None,
        turn_id: None,
        kind: ItemKind::Request(arco_proto::InteractionRequest {
            request_id: "71".into(),
            call_id: None,
            title: "Approve".into(),
            detail: None,
            body: arco_proto::RequestBody::Permission { options: vec![] },
            resolution: None,
        }),
    }
}

#[tokio::test]
async fn snapshots_keep_all_pending_requests_separate_from_the_history_page() {
    let (_root, _core, thread) = fixture();
    {
        let mut state = thread.state.lock().unwrap();
        for id in ["first", "second", "resolved"] {
            let mut draft = approval_request();
            draft.id = id.into();
            let ItemKind::Request(request) = &mut draft.kind else {
                unreachable!()
            };
            request.request_id = format!("codex:async:{id}");
            if id == "resolved" {
                request.resolution = Some(RequestResolution::Cancelled);
            }
            state.item(draft);
        }
        for index in 0..60 {
            state.item(assistant(&format!("later-{index}"), None, "Still working"));
        }
        let mut recent = approval_request();
        recent.id = "recent".into();
        state.item(recent);
    }
    for limit in [12, 50] {
        let snapshot = thread.snapshot(Some(limit));
        assert_eq!(snapshot.items.len(), limit as usize);
        assert!(snapshot.has_more);
        assert!(!snapshot.items.iter().any(|item| item.id == "first"));
        assert_eq!(
            snapshot
                .pending_requests
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["first", "second", "recent"]
        );
        let before = snapshot.items[0].ordinal;
        let previous = thread
            .items(before, Some(limit), Some(snapshot.seq), false)
            .unwrap();
        assert_eq!(previous.items.last().unwrap().ordinal + 1, before);
    }
    {
        let mut state = thread.state.lock().unwrap();
        let _ = state.resolve("codex:async:first", RequestResolution::Cancelled);
    }
    assert_eq!(thread.snapshot(Some(12)).pending_requests.len(), 2);
}

#[cfg(feature = "codex")]
#[tokio::test]
async fn async_question_survives_replay_and_can_only_be_dismissed_once() {
    let (_root, _core, thread) = fixture();
    let mut draft = approval_request();
    let ItemKind::Request(r) = &mut draft.kind else {
        unreachable!()
    };
    r.request_id = "codex:async:call_1".into();
    r.call_id = Some("call_1".into());
    r.body = RequestBody::Questions {
        questions: vec![Question {
            id: "0".into(),
            header: None,
            text: "Which?".into(),
            choices: vec![],
            allow_free_text: true,
            multi_select: false,
            optional: false,
        }],
    };
    let request_id = r.request_id.clone();
    draft.id = "call_1".into();
    let history = assistant("call_1", None, "Which?");
    {
        let mut state = thread.state.lock().unwrap();
        state.summary = new_summary("codex", "live", "Test".into(), None);
        state.item(draft);
        state.update_status();
        assert_eq!(state.summary.status, ThreadStatus::AwaitingInput);
        assert!(!state.blocking_input());
        assert!(state.merge_history(vec![history.clone()]).is_empty());
        state.status = ThreadStatus::Idle;
        state.update_status();
        assert!(!state.active() && state.has_work());
    }
    let actions = thread.relay_actions().unwrap();
    let guard = (
        actions.incarnation.unwrap(),
        actions.pending_actions[0].action_id.clone(),
    );
    let params = ThreadRespondParams {
        thread_id: "codex:live".into(),
        request_id,
        resolution: RequestResolution::Cancelled,
    };
    let (a, b) = tokio::join!(
        thread.respond_guarded(params.clone(), Some(guard), "phone"),
        thread.respond_guarded(params, None, "local")
    );
    assert_ne!(a.is_ok(), b.is_ok());
    assert!(thread.relay_actions().unwrap().pending_actions.is_empty());
    let mut state = thread.state.lock().unwrap();
    assert!(state.merge_history(vec![history]).is_empty());
    assert!(!state.has_work());
    assert_eq!(user_count(&state), 0);
}

#[tokio::test]
async fn relay_approval_survives_disconnected_waiter() {
    let (_root, _core, thread) = fixture();
    thread.state.lock().unwrap().item(approval_request());
    let actions = thread.relay_actions().unwrap();
    let params = ThreadRespondParams {
        thread_id: "queue-fixture:live".into(),
        request_id: "71".into(),
        resolution: RequestResolution::Cancelled,
    };
    let guard = Some((
        actions.incarnation.unwrap(),
        actions.pending_actions[0].action_id.clone(),
    ));
    let lock = thread.operations.lock().await;
    let waiter = thread
        .clone()
        .dispatch_response(params, guard, "phone".into());
    drop(waiter);
    drop(lock);
    tokio::time::timeout(Duration::from_secs(2), async {
        while !thread.relay_actions().unwrap().pending_actions.is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
