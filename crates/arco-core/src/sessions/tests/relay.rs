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
            .respond_guarded(params.clone(), Some((stale.0.clone(), current.1.clone())))
            .await
            .is_err()
    );
    assert!(
        thread
            .respond_guarded(params.clone(), Some((current.0.clone(), stale.1)))
            .await
            .is_err()
    );
    let (a, b) = tokio::join!(
        thread.respond_guarded(params.clone(), Some(current.clone())),
        thread.respond_guarded(params, Some(current))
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
    let waiter = thread.clone().dispatch_response(params, guard);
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
