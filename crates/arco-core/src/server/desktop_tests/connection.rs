use super::*;

#[tokio::test]
async fn superseded_history_reads_release_request_capacity_without_tcp() {
    let (started, mut starts) = mpsc::unbounded_channel();
    let agent = Arc::new(BlockedHistory {
        started,
        gate: tokio::sync::Semaphore::new(0),
        transcript: Transcript::default(),
    });
    let registry = crate::registry::Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap();
    let (_root, state, _stop) = fixture_with_registry(registry);
    let mut connection = DesktopConnector::new(state.clone()).unwrap().connect();
    hello(&mut connection).await;
    let sender = connection.requests.clone();
    let producer_state = state.clone();
    let producer = tokio::spawn(async move {
        supersede_reads(&sender, &mut starts).await;
        sender
            .send(json!({"id":2000,"method":"projects.list","params":{}}).to_string())
            .await
            .unwrap();
        sender
            .send(
                json!({"id":2001,"method":"prefs.set","params":{"prefs":{"language":"zh"}}})
                    .to_string(),
            )
            .await
            .unwrap();
        producer_state.core.publish(ServerEvent::ProjectsUpdated {
            projects: Vec::new(),
        });
        agent.gate.add_permits(1);
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        assert_reply_order(&mut connection).await;
        producer.await.unwrap();
    })
    .await
    .expect("switching history never leaves 32 obsolete reads occupying the RPC limit");
    assert!(state.core.sessions.get("blocked:0").is_none());
    assert!(state.core.sessions.get("blocked:63").is_some());
    assert_eq!(state.core.home.prefs("local")["language"], "zh");
}

async fn supersede_reads(
    sender: &mpsc::Sender<String>,
    starts: &mut mpsc::UnboundedReceiver<String>,
) {
    for index in 0..128_u64 {
        if index > 0 && index % 2 == 0 {
            sender
                .send(
                    json!({
                        "id":1000+index,"method":"threads.close",
                        "params":{"threadId":format!("blocked:{}",index/2-1)}
                    })
                    .to_string(),
                )
                .await
                .unwrap();
        }
        sender
            .send(
                json!({
                    "id":2+index,"method":"threads.open",
                    "params":{"threadId":format!("blocked:{}",index/2),"limit":200}
                })
                .to_string(),
            )
            .await
            .unwrap();
        assert_eq!(starts.recv().await.unwrap(), (index / 2).to_string());
    }
}

async fn assert_reply_order(connection: &mut DesktopConnection) {
    let mut replies = HashSet::new();
    let mut received_event = false;
    while replies.len() < 193 || !received_event {
        let response = json_of(connection.recv().await.unwrap());
        let Some(id) = response["id"].as_u64() else {
            received_event |= response["event"] == "projects.updated";
            continue;
        };
        assert!(
            replies.insert(id),
            "each request receives exactly one reply: {id}"
        );
        if (2..129).contains(&id) {
            assert_eq!(response["error"]["code"], "busy");
            assert_eq!(
                response["error"]["message"],
                "The history read was superseded"
            );
        } else {
            assert!(response.get("error").is_none(), "{response}");
            if id == 129 {
                assert_eq!(response["result"]["thread"]["id"], "blocked:63");
            }
        }
    }
}

#[tokio::test]
async fn closing_or_reopening_keeps_the_rollback_reply_without_tcp() {
    let (started, mut starts) = mpsc::unbounded_channel();
    let agent = Arc::new(BlockedHistory {
        started,
        gate: tokio::sync::Semaphore::new(0),
        transcript: Transcript::default(),
    });
    let registry = crate::registry::Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap();
    let (_root, state, _stop) = fixture_with_registry(registry);
    let mut connection = DesktopConnector::new(state).unwrap().connect();
    hello(&mut connection).await;
    connection.send(json!({
            "id":2,"method":"threads.rollback","params":{
                "threadId":"blocked:rollback","beforeTurnId":"turn","lastSeenUserMessageId":"message"
            }
        }).to_string()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), starts.recv())
        .await
        .unwrap()
        .unwrap();
    let closed = request(
        &mut connection,
        3,
        "threads.close",
        json!({"threadId":"blocked:rollback"}),
    )
    .await;
    assert!(closed.get("error").is_none());
    connection
        .send(
            json!({
                "id":4,"method":"threads.open","params":{"threadId":"blocked:rollback"}
            })
            .to_string(),
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), starts.recv())
        .await
        .unwrap()
        .unwrap();
    agent.gate.add_permits(2);
    tokio::time::timeout(Duration::from_secs(5), async {
            let mut replies = HashSet::new();
            while replies.len() < 2 {
                let response = json_of(connection.recv().await.unwrap());
                let Some(id) = response["id"].as_u64() else { continue };
                assert!(replies.insert(id));
                match id {
                    2 => {
                        assert_eq!(response["error"]["code"], "bad_request");
                        assert_eq!(response["error"]["message"], "Agent does not support conversation rollback");
                    }
                    4 => assert!(response.get("error").is_none()),
                    _ => panic!("unexpected reply: {response}"),
                }
            }
        }).await.expect("the original mutation request retains its own completion reply after a close and a newer open");
}

#[tokio::test]
async fn desktop_connection_authenticates_and_cleans_presence_without_tcp() {
    let (_root, state, _stop) = fixture();
    let connector = DesktopConnector::new(state.clone()).unwrap();
    let mut connection = connector.connect();
    let rejected = request(&mut connection, 0, "app.ping", json!({})).await;
    assert_eq!(rejected["error"]["code"], "unauthorized");
    hello(&mut connection).await;
    let visible = request(&mut connection, 2, "app.presence", json!({"visible":true})).await;
    assert!(visible.get("error").is_none());
    assert!(state.core.presence.snapshot().0);
    let projects = request(&mut connection, 3, "projects.list", json!({})).await;
    assert_eq!(projects["result"]["projects"], json!([]));
    let prefs = request(
        &mut connection,
        4,
        "prefs.set",
        json!({"prefs":{"language":"zh"}}),
    )
    .await;
    assert!(prefs.get("error").is_none());
    assert_eq!(state.core.home.prefs("local")["language"], "zh");
    let mut tap = state.core.events.subscribe();
    state.core.publish(ServerEvent::ProjectsUpdated {
        projects: Vec::new(),
    });
    let published = tap.recv().await.unwrap();
    let frame = tokio::time::timeout(Duration::from_secs(5), connection.recv())
        .await
        .unwrap()
        .unwrap();
    let DesktopFrame::Event(event) = frame else {
        panic!("the desktop receives the broadcast event, not a reply");
    };
    assert!(
        Arc::ptr_eq(&event, &published),
        "the desktop shares the broadcast allocation instead of a JSON round trip"
    );
    drop(connection);
    tokio::time::timeout(Duration::from_secs(5), async {
        while state.core.presence.snapshot().0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("dropping the desktop connection releases presence");
}

#[tokio::test]
async fn desktop_reconnections_share_start_receipts_without_tcp() {
    let (_root, state, _stop) = fixture();
    let connector = DesktopConnector::new(state).unwrap();
    let mut first = connector.connect();
    hello(&mut first).await;
    let params = json!({
        "agentId":"missing-test-agent", "cwd":"", "content":[{"type":"text","text":"test"}],
        "clientMessageId":"desktop-receipt-test"
    });
    let rejected = request(&mut first, 2, "threads.start", params.clone()).await;
    assert!(rejected["error"]["code"].is_string());
    assert_ne!(rejected["error"]["code"], "delivery_unknown");
    drop(first);
    let mut second = connector.clone().connect();
    hello(&mut second).await;
    let mut params = params;
    params["recoverOnly"] = true.into();
    let recovered = request(&mut second, 2, "threads.start", params).await;
    assert_eq!(recovered["error"], rejected["error"]);
}

#[tokio::test]
async fn desktop_rejects_oversized_requests_without_poisoning_the_connection() {
    let (_root, state, _stop) = fixture();
    let connector = DesktopConnector::new(state).unwrap();
    let mut connection = connector.connect();
    hello(&mut connection).await;
    assert!(
        connection
            .send("x".repeat(MAX_MESSAGE_BYTES + 1))
            .await
            .is_err()
    );
    let projects = request(&mut connection, 2, "projects.list", json!({})).await;
    assert_eq!(projects["result"]["projects"], json!([]));
}

#[tokio::test]
async fn blocked_desktop_requests_keep_control_and_events_live_at_the_concurrency_limit() {
    let (_root, state, _stop) = fixture();
    let (started, mut starts) = mpsc::unbounded_channel();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    state.core.set_updater(Arc::new(BlockedUpdater {
        started,
        gate: gate.clone(),
    }));
    let connector = DesktopConnector::new(state.clone()).unwrap();
    let mut connection = connector.connect();
    hello(&mut connection).await;
    for id in 2..34 {
        connection
            .send(json!({"id":id,"method":"app.checkUpdate","params":{}}).to_string())
            .await
            .unwrap();
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        for _ in 0..32 {
            starts.recv().await.unwrap();
        }
    })
    .await
    .expect("all 32 real RPC futures start while the updater remains blocked");
    let busy = request(&mut connection, 40, "projects.list", json!({})).await;
    assert_eq!(busy["error"]["code"], "busy");
    // Even when all normal slots are occupied, control requests reach parameter checks.
    for (id, method) in [(43, "threads.interrupt"), (44, "threads.respond")] {
        let reply = request(&mut connection, id, method, json!({})).await;
        assert_eq!(reply["error"]["code"], "bad_request", "{reply}");
    }
    let prefs = request(
        &mut connection,
        41,
        "prefs.set",
        json!({"prefs":{"language":"zh"}}),
    )
    .await;
    assert!(prefs.get("error").is_none());
    assert_eq!(state.core.home.prefs("local")["language"], "zh");
    state.core.publish(ServerEvent::ProjectsUpdated {
        projects: Vec::new(),
    });
    let event = tokio::time::timeout(Duration::from_secs(5), connection.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(json_of(event)["event"], "projects.updated");
    gate.add_permits(32);
    assert_released_replies(&mut connection).await;
    let projects = request(&mut connection, 42, "projects.list", json!({})).await;
    assert_eq!(projects["result"]["projects"], json!([]));
}

async fn assert_released_replies(connection: &mut DesktopConnection) {
    let replies = tokio::time::timeout(Duration::from_secs(5), async {
        let mut replies = std::collections::HashSet::new();
        while replies.len() < 32 {
            let response = json_of(connection.recv().await.unwrap());
            let id = response["id"].as_u64().unwrap();
            assert!((2..34).contains(&id));
            assert!(response.get("error").is_none());
            assert!(replies.insert(id), "a completed request is delivered once");
        }
        replies
    })
    .await
    .expect("releasing the updater completes every held RPC");
    assert_eq!(replies.len(), 32);
}

#[tokio::test]
async fn invalidating_a_local_session_closes_other_desktop_connections() {
    let (_root, state, _stop) = fixture();
    let connector = DesktopConnector::new(state.clone()).unwrap();
    let mut victim = connector.connect();
    hello(&mut victim).await;
    request(&mut victim, 2, "app.presence", json!({"visible":true})).await;
    assert!(state.core.presence.snapshot().0);
    let mut revoker = connector.connect();
    hello(&mut revoker).await;
    let revoked = request(
        &mut revoker,
        2,
        "remote.revokeDevice",
        json!({"deviceId":"local"}),
    )
    .await;
    assert!(revoked.get("error").is_none());
    tokio::time::timeout(Duration::from_secs(5), async {
        while victim.recv().await.is_some() {}
    })
    .await
    .expect("local-session revocation reaches every in-process connection");
    assert!(!state.core.presence.snapshot().0);
}

#[tokio::test]
async fn stopping_the_core_cancels_a_backpressured_desktop_sender() {
    let (_root, state, stop) = fixture();
    let connector = DesktopConnector::new(state.clone()).unwrap();
    let mut connection = connector.connect();
    hello(&mut connection).await;
    request(&mut connection, 2, "app.presence", json!({"visible":true})).await;
    for _ in 0..100 {
        state.core.publish(ServerEvent::ProjectsUpdated {
            projects: Vec::new(),
        });
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        while connection.responses.len() != 64 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the bounded output channel fills without a consumer");
    stop.send_replace(true);
    tokio::time::timeout(Duration::from_secs(5), async {
        while state.core.presence.snapshot().0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("shutdown must release presence before the consumer drains its full channel");
    let mut remaining = 0;
    while connection.recv().await.is_some() {
        remaining += 1;
    }
    assert_eq!(remaining, 64);
    assert!(connection.send("{}".into()).await.is_err());
}

#[tokio::test]
async fn preference_writes_keep_read_barriers_while_ping_and_stop_bypass_storage() {
    let (_root, state, _stop) = fixture();
    let mut socket = DesktopConnector::new(state.clone()).unwrap().connect();
    hello(&mut socket).await;
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let core = state.core.clone();
    let lock = tokio::task::spawn_blocking(move || {
        core.home.change_state(|_| {
            entered.send(()).unwrap();
            held.recv_timeout(Duration::from_secs(10)).unwrap();
        })
    });
    waiting.await.unwrap();
    for (id, method, params) in [
        (2, "prefs.set", json!({"prefs":{"width":1}})),
        (3, "prefs.get", json!({})),
        (4, "prefs.set", json!({"prefs":{"width":2}})),
        (5, "prefs.get", json!({})),
        (6, "app.ping", json!({})),
        (7, "threads.interrupt", json!({})),
    ] {
        socket
            .send(json!({"id":id,"method":method,"params":params}).to_string())
            .await
            .unwrap();
    }
    let mut early = HashSet::new();
    for _ in 0..2 {
        let reply = json_of(
            tokio::time::timeout(Duration::from_secs(3), socket.recv())
                .await
                .unwrap()
                .unwrap(),
        );
        early.insert(reply["id"].as_u64().unwrap());
    }
    assert_eq!(early, HashSet::from([6, 7]));
    release.send(()).unwrap();
    lock.await.unwrap().unwrap();
    for id in 2..=5 {
        let reply = json_of(
            tokio::time::timeout(Duration::from_secs(5), socket.recv())
                .await
                .unwrap()
                .unwrap(),
        );
        assert_eq!(reply["id"], id);
        assert!(reply.get("error").is_none());
        if id % 2 == 1 {
            assert_eq!(reply["result"]["prefs"]["width"], id / 2);
        }
    }
}

#[tokio::test]
async fn remote_access_comes_back_once_after_an_update_that_another_device_asked_for() {
    let (_root, state, _stop) = fixture();
    let on = json!({"enabled": true, "externalUrl": "https://arco.example.test"});
    let on = serde_json::from_value(on).unwrap();
    state.auth.change(&state, on).await.unwrap();
    let origin = "arco.example.test".parse().unwrap();
    let launched = async || {
        let auth = auth::Auth::new();
        auth.resume(&state).await;
        auth.allows(&origin, false)
    };

    assert!(!launched().await, "it does not resume unless the user asks");
    state.core.keep_remote_access().unwrap();
    assert!(
        launched().await,
        "the device that updated Arco gets back in"
    );
    assert!(!launched().await, "that counted for one launch");

    state.core.keep_remote_access().unwrap();
    state.core.home.forget_remote_return().unwrap();
    assert!(!launched().await, "the update never restarted Arco");
}
