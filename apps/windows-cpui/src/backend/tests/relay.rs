use super::*;
use arco_proto::{
    InteractionRequest, RequestBody,
    rpc::{RelayActions, RelayPendingAction},
};

fn guards(turn: Option<&str>, request: Option<&str>, uncertain: bool) -> Value {
    let pending_actions = request
        .map(|id| RelayPendingAction {
            action_id: format!("action-{id}"),
            request_id: id.into(),
            request: InteractionRequest {
                request_id: id.into(),
                call_id: None,
                title: "Run the tests?".into(),
                detail: None,
                body: RequestBody::Permission {
                    options: vec![arco_proto::PermissionOption {
                        id: "allow".into(),
                        label: "Allow".into(),
                        kind: arco_proto::PermissionOptionKind::AllowOnce,
                    }],
                },
                resolution: None,
            },
            uncertain,
        })
        .into_iter()
        .collect();
    serde_json::to_value(RelayActions {
        incarnation: Some("incarnation-7".into()),
        turn_id: turn.map(str::to_owned),
        pending_actions,
    })
    .unwrap()
}

async fn rejected(driver: &ChannelDriver) -> (u64, String, String) {
    match driver.update().await {
        Update::Rejected(id, code, message) => (id, code, message),
        _ => panic!("expected a rejected action"),
    }
}

#[tokio::test]
async fn relay_answers_carry_the_guard_of_the_pending_occurrence() {
    let mut driver = ChannelDriver::relay();
    let answer = json!({
        "threadId": "thread-1", "requestId": "request-1",
        "resolution": {"type": "selected", "optionId": "allow"}
    });
    driver
        .commands
        .send(Command::Rpc(41, "threads.respond", answer.clone()))
        .unwrap();
    let read = driver.request().await;
    assert_eq!(read["method"], "threads.relayActions");
    assert_eq!(read["params"], json!({"threadId": "thread-1"}));
    driver.reply(
        read["id"].as_u64().unwrap(),
        guards(None, Some("request-1"), false),
    );
    let sent = driver.request().await;
    assert_eq!(sent["method"], "threads.respond");
    let mut expected = answer;
    expected["incarnation"] = json!("incarnation-7");
    expected["actionId"] = json!("action-request-1");
    assert_eq!(sent["params"], expected);
    driver.reply(sent["id"].as_u64().unwrap(), json!({}));
    assert!(matches!(driver.update().await, Update::Reply(41, _)));
    driver.finish().await;
}

#[tokio::test]
async fn relay_stop_and_send_preserves_the_queue_id_and_turn_guard() {
    let mut driver = ChannelDriver::relay();
    let params = json!({"threadId":"thread-1","queueId":"q-5","stopAndSend":true});
    driver
        .commands
        .send(Command::Rpc(53, "threads.steerQueued", params))
        .unwrap();
    let read = driver.request().await;
    assert_eq!(read["method"], "threads.relayActions");
    driver.reply(
        read["id"].as_u64().unwrap(),
        guards(Some("turn-3"), None, false),
    );
    let sent = driver.request().await;
    assert_eq!(sent["method"], "threads.steerQueued");
    assert_eq!(
        sent["params"],
        json!({"threadId":"thread-1","queueId":"q-5","stopAndSend":true,
        "incarnation":"incarnation-7","turnId":"turn-3"})
    );
    driver.reply(sent["id"].as_u64().unwrap(), json!({}));
    assert!(matches!(driver.update().await, Update::Reply(53, _)));
    driver.finish().await;
}

#[tokio::test]
async fn relay_stop_binds_the_running_turn_and_refuses_an_ended_one() {
    let mut driver = ChannelDriver::relay();
    let stop = json!({"threadId": "thread-1"});
    driver
        .commands
        .send(Command::Rpc(51, "threads.interrupt", stop.clone()))
        .unwrap();
    let read = driver.request().await;
    driver.reply(
        read["id"].as_u64().unwrap(),
        guards(Some("turn-3"), None, false),
    );
    let sent = driver.request().await;
    assert_eq!(sent["method"], "threads.interrupt");
    assert_eq!(
        sent["params"],
        json!({"threadId": "thread-1", "incarnation": "incarnation-7", "turnId": "turn-3"})
    );
    driver.reply(sent["id"].as_u64().unwrap(), json!({}));
    assert!(matches!(driver.update().await, Update::Reply(51, _)));

    driver
        .commands
        .send(Command::Rpc(52, "threads.interrupt", stop))
        .unwrap();
    let read = driver.request().await;
    driver.reply(read["id"].as_u64().unwrap(), guards(None, None, false));
    let (id, code, message) = rejected(&driver).await;
    assert_eq!((id, code.as_str()), (52, "stale_view"));
    assert_eq!(message, STALE_TURN);
    driver.finish().await;
}

#[tokio::test]
async fn relay_never_answers_a_replaced_or_possibly_applied_request() {
    let mut driver = ChannelDriver::relay();
    for (id, pending, uncertain) in [
        (61, Some("another-request"), false),
        (62, Some("request-1"), true),
        (63, None, false),
    ] {
        driver
            .commands
            .send(Command::Rpc(
                id,
                "threads.respond",
                json!({"threadId": "thread-1", "requestId": "request-1", "resolution": {"type": "cancelled"}}),
            ))
            .unwrap();
        let read = driver.request().await;
        assert_eq!(read["method"], "threads.relayActions");
        driver.reply(
            read["id"].as_u64().unwrap(),
            guards(None, pending, uncertain),
        );
        let (rejected_id, code, message) = rejected(&driver).await;
        assert_eq!((rejected_id, code.as_str()), (id, "stale_view"));
        assert_eq!(message, STALE_REQUEST);
    }
    // A guard read the host refuses fails the answer with the host's reason.
    driver
        .commands
        .send(Command::Rpc(
            64,
            "threads.respond",
            json!({"threadId": "private", "requestId": "request-1", "resolution": {"type": "cancelled"}}),
        ))
        .unwrap();
    let read = driver.request().await;
    driver
        .replies
        .send(Message::Text(
            json!({"id": read["id"], "error": {"code": "not_found", "message": "Unknown thread"}})
                .to_string()
                .into(),
        ))
        .unwrap();
    let (id, code, _) = rejected(&driver).await;
    assert_eq!((id, code.as_str()), (64, "not_found"));
    driver.finish().await;
}

#[tokio::test]
async fn relay_self_revocation_names_the_authenticated_device() {
    let mut driver = ChannelDriver::relay();
    driver
        .commands
        .send(Command::Rpc(71, "remote.revokeDevice", json!({})))
        .unwrap();
    let sent = driver.request().await;
    assert_eq!(sent["method"], "remote.revokeDevice");
    assert_eq!(sent["params"], json!({"deviceId": "device-1"}));
    driver.reply(sent["id"].as_u64().unwrap(), json!({}));
    assert!(matches!(driver.update().await, Update::Reply(71, _)));
    driver.finish().await;
}

#[tokio::test]
async fn direct_transports_send_answers_and_stop_unchanged() {
    let mut driver = ChannelDriver::new();
    let answer = json!({
        "threadId": "thread-1", "requestId": "request-1", "resolution": {"type": "cancelled"}
    });
    driver
        .commands
        .send(Command::Rpc(81, "threads.respond", answer.clone()))
        .unwrap();
    let sent = driver.request().await;
    assert_eq!(sent["method"], "threads.respond");
    assert_eq!(sent["params"], answer);
    driver
        .commands
        .send(Command::Rpc(82, "remote.revokeDevice", json!({})))
        .unwrap();
    let sent = driver.request().await;
    assert_eq!(sent["params"], json!({}));
    driver.finish().await;
}

fn thread_event(thread: &str, seq: u64, event: arco_proto::ThreadEvent) -> Message {
    let event = ServerEvent::Thread {
        thread_id: thread.into(),
        seq,
        event,
    };
    Message::Text(serde_json::to_string(&event).unwrap().into())
}

fn approval(id: &str) -> arco_proto::ThreadEvent {
    arco_proto::ThreadEvent::ItemAdded {
        item: arco_proto::Item {
            id: format!("item-{id}"),
            ordinal: 9,
            ts: None,
            turn_id: None,
            kind: arco_proto::ItemKind::Request(InteractionRequest {
                request_id: id.into(),
                call_id: None,
                title: "Run the tests?".into(),
                detail: None,
                body: RequestBody::Permission { options: vec![] },
                resolution: None,
            }),
        },
    }
}

fn summary(status: &str) -> arco_proto::ThreadEvent {
    let mut thread = open_snapshot("thread-1")["thread"].clone();
    thread["status"] = json!(status);
    arco_proto::ThreadEvent::Summary {
        thread: serde_json::from_value(thread).unwrap(),
    }
}

async fn replied(driver: &ChannelDriver, expected: u64) {
    loop {
        match driver.update().await {
            Update::Reply(id, _) if id == expected => return,
            Update::Event(_) => {}
            _ => panic!("expected the reply to {expected}"),
        }
    }
}

async fn subscribed_relay() -> ChannelDriver {
    let mut driver = ChannelDriver::relay();
    driver.subscriptions(&["thread-1"]);
    driver
        .commands
        .send(Command::Rpc(0, "app.ping", json!({})))
        .unwrap();
    let ping = driver.request().await;
    driver.reply(ping["id"].as_u64().unwrap(), json!({}));
    replied(&driver, 0).await;
    driver
}

#[tokio::test]
async fn a_closed_relay_subscription_ignores_late_events_and_guard_reads() {
    let mut driver = subscribed_relay().await;
    driver
        .replies
        .send(thread_event("thread-1", 3, summary("running")))
        .unwrap();
    let old = driver.request().await;
    assert_eq!(old["method"], "threads.relayActions");
    assert!(matches!(driver.update().await, Update::Event(_)));
    driver.subscriptions(&[]);
    assert_eq!(driver.request().await["method"], "threads.close");
    driver
        .replies
        .send(thread_event("thread-1", 4, approval("request-1")))
        .unwrap();
    assert!(matches!(driver.update().await, Update::Event(_)));
    driver.subscriptions(&["thread-1"]);
    driver
        .commands
        .send(Command::Open(1, "thread-1".into()))
        .unwrap();
    let open = driver.request().await;
    assert_eq!(open["method"], "threads.open");
    let mut snapshot = open_snapshot("thread-1");
    snapshot["incarnation"] = json!("current");
    snapshot["turnId"] = json!("new-turn");
    snapshot["pendingActions"] = json!([]);
    driver.reply(open["id"].as_u64().unwrap(), snapshot);
    assert!(matches!(driver.update().await, Update::Opened(1, _)));
    driver.reply(
        old["id"].as_u64().unwrap(),
        guards(Some("old-turn"), None, false),
    );
    driver
        .replies
        .send(thread_event("thread-1", 5, summary("running")))
        .unwrap();
    assert!(matches!(driver.update().await, Update::Event(_)));
    driver
        .commands
        .send(Command::Rpc(
            2,
            "threads.interrupt",
            json!({"threadId":"thread-1"}),
        ))
        .unwrap();
    let stop = driver.request().await;
    assert_eq!(stop["method"], "threads.interrupt");
    assert_eq!(stop["params"]["turnId"], "new-turn");
    driver.finish().await;
}

#[tokio::test]
async fn relay_answers_leave_in_one_round_trip_once_the_approval_is_read_ahead() {
    let mut driver = subscribed_relay().await;
    driver
        .replies
        .send(thread_event("thread-1", 3, approval("request-1")))
        .unwrap();
    let ahead = driver.request().await;
    assert_eq!(ahead["method"], "threads.relayActions");
    driver.reply(
        ahead["id"].as_u64().unwrap(),
        guards(None, Some("request-1"), false),
    );
    // The read ahead's reply reaches no view.
    driver
        .commands
        .send(Command::Rpc(1, "app.ping", json!({})))
        .unwrap();
    let ping = driver.request().await;
    assert_eq!(ping["method"], "app.ping");
    driver.reply(ping["id"].as_u64().unwrap(), json!({}));
    replied(&driver, 1).await;
    let answer = json!({
        "threadId": "thread-1", "requestId": "request-1",
        "resolution": {"type": "selected", "optionId": "allow"}
    });
    driver
        .commands
        .send(Command::Rpc(42, "threads.respond", answer.clone()))
        .unwrap();
    let sent = driver.request().await;
    assert_eq!(sent["method"], "threads.respond");
    let mut expected = answer;
    expected["incarnation"] = json!("incarnation-7");
    expected["actionId"] = json!("action-request-1");
    assert_eq!(sent["params"], expected);
    driver.reply(sent["id"].as_u64().unwrap(), json!({}));
    replied(&driver, 42).await;
    driver.finish().await;
}

#[tokio::test]
async fn relay_never_rebinds_a_refused_approval_or_stop() {
    for (method, identity) in [
        ("threads.respond", "incarnation"),
        ("threads.respond", "actionId"),
        ("threads.interrupt", "incarnation"),
        ("threads.interrupt", "turnId"),
    ] {
        let mut driver = subscribed_relay().await;
        driver
            .replies
            .send(thread_event("thread-1", 3, summary("running")))
            .unwrap();
        let ahead = driver.request().await;
        driver.reply(
            ahead["id"].as_u64().unwrap(),
            guards(Some("turn-1"), Some("request-1"), false),
        );
        driver
            .commands
            .send(Command::Rpc(1, "app.ping", json!({})))
            .unwrap();
        let ping = driver.request().await;
        driver.reply(ping["id"].as_u64().unwrap(), json!({}));
        replied(&driver, 1).await;
        driver
            .commands
            .send(Command::Rpc(
                52,
                method,
                json!({"threadId": "thread-1", "requestId":"request-1",
                "resolution":{"type":"selected","optionId":"allow"}}),
            ))
            .unwrap();
        let first = driver.request().await;
        assert_eq!(first["method"], method);
        assert_eq!(first["params"]["incarnation"], "incarnation-7");
        let reason = if identity == "incarnation" {
            "Session replaced"
        } else if method == "threads.respond" {
            "Stale or uncertain approval"
        } else {
            "Stale turn"
        };
        driver
            .replies
            .send(Message::Text(
                json!({"id": first["id"], "error": {"code": "bad_request", "message": reason}})
                    .to_string()
                    .into(),
            ))
            .unwrap();
        let read = driver.request().await;
        assert_eq!(read["method"], "threads.relayActions");
        let mut replacement = guards(Some("turn-1"), Some("request-1"), false);
        if identity == "actionId" {
            replacement["pendingActions"][0]["actionId"] = json!("new-action");
        } else {
            replacement[identity] = json!("new-identity");
        }
        driver.reply(read["id"].as_u64().unwrap(), replacement);
        let (id, code, message) = rejected(&driver).await;
        assert_eq!((id, code.as_str()), (52, "stale_view"));
        assert_eq!(
            message,
            if method == "threads.respond" {
                STALE_REQUEST
            } else {
                STALE_TURN
            }
        );
        // A barrier proves the old decision did not produce another write.
        driver
            .commands
            .send(Command::Rpc(2, "app.ping", json!({})))
            .unwrap();
        let ping = driver.request().await;
        assert_eq!(ping["method"], "app.ping");
        driver.reply(ping["id"].as_u64().unwrap(), json!({}));
        replied(&driver, 2).await;
        // A fresh user action may use the refreshed occurrence.
        driver
            .commands
            .send(Command::Rpc(
                53,
                method,
                json!({"threadId":"thread-1", "requestId":"request-1",
        "resolution":{"type":"selected","optionId":"allow"}}),
            ))
            .unwrap();
        let fresh = driver.request().await;
        assert_eq!(fresh["method"], method);
        assert_eq!(
            fresh["params"][identity],
            if identity == "actionId" {
                json!("new-action")
            } else {
                json!("new-identity")
            }
        );
        driver.reply(fresh["id"].as_u64().unwrap(), json!({}));
        replied(&driver, 53).await;
        driver.finish().await;
    }
}

#[tokio::test]
async fn relay_reads_guards_ahead_only_when_a_turn_starts_or_ends() {
    let mut driver = subscribed_relay().await;
    driver
        .replies
        .send(thread_event("thread-1", 3, summary("running")))
        .unwrap();
    let ahead = driver.request().await;
    assert_eq!(ahead["method"], "threads.relayActions");
    driver.reply(
        ahead["id"].as_u64().unwrap(),
        guards(Some("turn-1"), None, false),
    );
    // A new timestamp or title with the same status reads nothing.
    for seq in 4..7 {
        driver
            .replies
            .send(thread_event("thread-1", seq, summary("running")))
            .unwrap();
    }
    driver
        .commands
        .send(Command::Rpc(1, "app.ping", json!({})))
        .unwrap();
    assert_eq!(driver.request().await["method"], "app.ping");
    driver
        .replies
        .send(thread_event("thread-1", 7, summary("idle")))
        .unwrap();
    assert_eq!(driver.request().await["method"], "threads.relayActions");
    driver.finish().await;
}

#[tokio::test]
async fn pages_from_another_computer_leave_images_out_and_one_whole_item_does_not() {
    let mut driver = ChannelDriver::relay();
    driver.subscriptions(&["A"]);
    driver.commands.send(Command::Open(1, "A".into())).unwrap();
    let open = driver.request().await;
    assert_eq!(open["params"]["limit"], REMOTE_OPEN_PAGE_LIMIT);
    assert_eq!(open["params"]["deferImages"], true);
    let older = json!({"threadId": "A", "before": 9, "limit": 200, "deferTerminalOutput": true});
    let whole = json!({"threadId": "A", "before": 9, "limit": 1});
    for (id, params, deferred) in [(5, older, json!(true)), (6, whole, Value::Null)] {
        driver
            .commands
            .send(Command::Rpc(id, "threads.items", params))
            .unwrap();
        let sent = driver.request().await;
        assert_eq!(sent["method"], "threads.items");
        assert_eq!(sent["params"]["deferImages"], deferred);
    }
    driver.finish().await;
}
