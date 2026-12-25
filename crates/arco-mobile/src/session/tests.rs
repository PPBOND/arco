use super::*;
use crate::tests::{Memory, card};
use arco_relay_channel::{Auth, Handshake, Target, generate_keypair};
use arco_relay_client::Link;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

#[test]
fn fresh_invites_reuse_pending_pairing_identity_without_replacing_confirmed_cards() {
    let (_, public) = generate_keypair().unwrap();
    let target = Target {
        origin: "https://example.org".into(),
        route: URL_SAFE_NO_PAD.encode([1; 24]),
        host_key: public,
    };
    let offer = Invitation::create(target.clone(), u64::MAX).unwrap();
    let (tx, _rx) = mpsc::channel(1);
    let mut s = session(Box::<Memory>::default(), tx);
    let mut pending = s.pairing_card(&offer).unwrap();
    pending.name = "Work computer".into();
    pending.save(&*s.vault).unwrap();
    let stored = s.vault.load(pending.id.clone()).unwrap();

    // A cancelled controller and a lost pairing reply both leave the saved identity pending.
    s.catalog().unwrap();
    assert!(s.view.hosts[0].detail.starts_with("Pending"));
    let mut fresh = target.clone();
    fresh.route = URL_SAFE_NO_PAD.encode([2; 24]);
    let offer = Invitation::create(fresh.clone(), u64::MAX).unwrap();
    let retry = s.pairing_card(&offer).unwrap();
    assert_eq!(retry.id, pending.id);
    assert_eq!(retry.key, pending.key);
    assert_eq!(retry.name, "Work computer");
    assert!(retry.target == fresh);
    assert!(retry.device.is_none());
    assert_eq!(s.vault.load(pending.id.clone()).unwrap(), stored);

    fresh.origin = "https://other.example.org".into();
    let other = Invitation::create(fresh, u64::MAX).unwrap();
    assert_ne!(s.pairing_card(&other).unwrap().id, pending.id);
    let mut other_host = target;
    other_host.host_key = generate_keypair().unwrap().1;
    let other = Invitation::create(other_host, u64::MAX).unwrap();
    assert_ne!(s.pairing_card(&other).unwrap().id, pending.id);
    pending.device = Some("confirmed-device".into());
    pending.save(&*s.vault).unwrap();
    assert!(matches!(
        s.pairing_card(&offer),
        Err(Failure::DuplicateHost)
    ));
    assert_eq!(
        Card::load(&*s.vault, &pending.id)
            .unwrap()
            .device
            .as_deref(),
        Some("confirmed-device")
    );
}

// Encrypted loopback peers exercise real WebSocket framing and RPC dispatch
// without a TLS bypass or production route.
async fn fixture() -> (Session, Connection, mpsc::Receiver<Batch>) {
    let (host_key, public) = generate_keypair().unwrap();
    let target = Target {
        origin: "https://example.org".into(),
        route: URL_SAFE_NO_PAD.encode([1; 24]),
        host_key: public,
    };
    let id = [2; 16];
    let mut initiator =
        Handshake::initiator(&target, &generate_keypair().unwrap().0, &id, None).unwrap();
    let first = initiator.write(None).unwrap();
    let (mut responder, msg) = Handshake::responder(&target, &host_key, &id, None, &first).unwrap();
    responder.read(msg).unwrap();
    initiator.read(&responder.write(None).unwrap()).unwrap();
    let (a, b) = Link::test_pair().await.unwrap();
    let mut client = initiator.split().unwrap();
    let mut host = responder.split().unwrap();
    host.verify(&client.auth(&Auth::Confirm {}).unwrap())
        .unwrap();
    client
        .verify(&host.auth(&Auth::Accepted([3; 16])).unwrap())
        .unwrap();
    let socket = Connection::new(a, client, "dev".into());
    let peer = Connection::new(b, host, "dev".into());
    let (tx, rx) = mpsc::channel(1);
    let mut s = session(Box::<Memory>::default(), tx);
    s.socket = Some(socket);
    s.card = Some(card());
    s.view.thread = "thread".into();
    s.thread_accepts_input = true;
    s.view.online = true;
    (s, peer, rx)
}

async fn read(peer: &mut Connection) -> RpcRequest {
    packet::parse_request(
        &timeout(Duration::from_secs(2), peer.recv_bytes())
            .await
            .unwrap()
            .unwrap(),
    )
    .unwrap()
}

async fn send(peer: &mut Connection, value: Value) {
    let mut data = Vec::new();
    if let Some(id) = value["id"].as_u64() {
        let (kind, body) = if let Some(error) = value.get("error") {
            (packet::Kind::Error, error)
        } else {
            (packet::Kind::Reply, &value["result"])
        };
        packet::write(&mut data, body).unwrap();
        packet::finish(&mut data, kind, id).unwrap();
    } else {
        packet::write_event(&mut data, &serde_json::from_value(value).unwrap()).unwrap();
    }
    peer.send_bytes(&data).await.unwrap();
}

#[tokio::test]
async fn app_resync_during_read_invalidates_preview_and_refreshes_membership() {
    let (mut s, mut peer, _) = fixture().await;
    s.view.project = "/removed".into();
    s.view.preview = "stale preview".into();
    let host = async {
        for method in ["app.ping", "projects.list", "agents.list"] {
            let r = read(&mut peer).await;
            assert_eq!(r.method, method);
            if method == "app.ping" {
                send(&mut peer, json!({"event":"app.resync","data":{}})).await;
            }
            send(
                &mut peer,
                json!({"id":r.id,"result":{"projects":[],"agents":[]}}),
            )
            .await;
        }
    };
    let controller = async {
        s.rpc::<Value>("app.ping", json!({})).await.unwrap();
        assert!(s.resync);
        s.sync().await.unwrap();
        assert!(s.view.preview.is_empty() && s.view.thread.is_empty() && s.view.project.is_empty());
    };
    tokio::join!(controller, host);
}

#[tokio::test]
async fn ack_loss_preserves_receipt_and_recovery_never_replays_mutation() {
    let (mut s, mut peer, _) = fixture().await;
    let host = async move { read(&mut peer).await };
    let (result, original) = tokio::join!(
        s.execute(Operation::Send {
            text: "exact text".into(),
            steer: false
        }),
        host
    );
    assert_eq!(result, Err(Failure::TransportClosed));
    let id = s.card.as_ref().unwrap().journal[0].id.clone();
    assert_eq!(original.params["clientMessageId"], id);
    let (mut second, mut peer, _) = fixture().await;
    second.card = s.card.take();
    let host = async move {
        let r = read(&mut peer).await;
        assert_eq!(r.params["content"], original.params["content"]);
        assert_eq!(
            r.params["clientMessageId"],
            original.params["clientMessageId"]
        );
        assert_eq!(r.params["recoverOnly"], true);
        send(
            &mut peer,
            json!({"id":r.id,"error":{"code":"delivery_unknown"}}),
        )
        .await;
    };
    let (result, _) = tokio::join!(second.execute(Operation::Recover { id }), host);
    assert_eq!(result, Err(Failure::DeliveryUnknown));
    assert_eq!(second.card.unwrap().journal.len(), 1);
}

#[tokio::test]
async fn deltas_require_same_thread_and_contiguous_sequence() {
    let (mut s, _peer, mut rx) = fixture().await;
    s.view.items.push(Entry::new("item", "Agent", ""));
    for (id, seq) in [
        ("other", 1),
        ("thread", 1),
        ("thread", 2),
        ("thread", 2),
        ("thread", 4),
    ] {
        s.event(Ok(ServerEvent::Thread {
            thread_id: id.into(),
            seq,
            event: ThreadEvent::TextDelta {
                item_id: "item".into(),
                delta: "x".into(),
            },
        }))
        .await
        .unwrap();
    }
    s.flush().await.unwrap();
    let batch = rx.recv().await.unwrap();
    assert_eq!(
        (batch.first_seq, batch.last_seq, batch.delta.as_str()),
        (1, 2, "xx")
    );
    assert!(s.dirty);
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn uncertain_errors_keep_the_original_id_and_recovery_only_confirms() {
    for code in ["busy", "internal", "response_too_large"] {
        let (mut s, mut peer, _rx) = fixture().await;
        s.view.project = "repo".into();
        let host = async {
            let first = read(&mut peer).await;
            send(&mut peer, json!({"id":first.id,"error":{"code":code}})).await;
            let retry = read(&mut peer).await;
            assert_eq!(
                first.params["clientMessageId"],
                retry.params["clientMessageId"]
            );
            assert_eq!(retry.params["recoverOnly"], true);
            send(&mut peer, json!({"id":retry.id,"result":{}})).await;
        };
        let client = async {
            assert_eq!(
                s.execute(Operation::Send {
                    text: "draft".into(),
                    steer: false
                })
                .await,
                Err(Failure::DeliveryUnknown)
            );
            let id = s.card.as_ref().unwrap().journal[0].id.clone();
            s.view.project.clear();
            s.view.thread.clear();
            s.execute(Operation::Recover { id }).await.unwrap();
            let ack = s.view.confirmed.unwrap();
            assert_eq!(
                (ack.project.as_str(), ack.thread.as_str(), ack.text.as_str()),
                ("repo", "thread", "draft")
            );
            assert!(s.card.unwrap().journal.is_empty());
        };
        tokio::join!(host, client);
    }
}

#[tokio::test]
async fn tool_deltas_advance_without_reopening_and_resume_discards_old_watermark() {
    let (mut s, _peer, mut rx) = fixture().await;
    s.view.items.push(Entry::new("tool", "Tool", "summary"));
    for seq in 1..=1000 {
        s.event(Ok(ServerEvent::Thread {
            thread_id: "thread".into(),
            seq,
            event: ThreadEvent::TextDelta {
                item_id: "tool".into(),
                delta: "text".into(),
            },
        }))
        .await
        .unwrap();
    }
    s.flush().await.unwrap();
    let batch = rx.recv().await.unwrap();
    assert_eq!((batch.first_seq, batch.last_seq), (1, 1000));
    assert!(batch.delta.is_empty() && !s.dirty);
    assert_eq!(s.view.items[0].detail, "summary");
    s.observed = 1000;
    s.view.steer = true;
    s.reset_connection();
    assert_eq!(s.observed, 0);
    assert!(!s.dirty && !s.view.steer && s.delta.is_none());
    assert_eq!(s.view.thread, "thread");
}

#[tokio::test]
async fn suggested_reply_appears_only_as_a_dismissible_action() {
    let (mut session, _peer, _rx) = fixture().await;
    let item:Item=serde_json::from_value(json!({"id":"item","ordinal":1,"type":"request","requestId":"arco:suggested-reply:test","title":"Choose one",
        "body":{"type":"questions","questions":[{"id":"reply","text":"Choose one","multiSelect":false,"allowFreeText":true,"choices":[{"label":"A"},{"label":"B"}]}]}})).unwrap();
    assert!(row(item.clone()).is_none());
    let ItemKind::Request(mut request) = item.kind else {
        panic!()
    };
    session.actions(RelayActions {
        incarnation: Some("host".into()),
        turn_id: None,
        pending_actions: vec![RelayPendingAction {
            action_id: "a".into(),
            request_id: request.request_id.clone(),
            request: request.clone(),
            uncertain: false,
        }],
    });
    assert!(session.view.approvals[0].suggested);
    assert_eq!(session.view.approvals[0].questions[0].text, "Choose one");
    request.request_id = "native".into();
    assert!(!Approval::from_request("b".into(), request).suggested);
}

/// What waits after a stop goes out with the next message unless the user takes it back.
#[tokio::test]
async fn a_queued_message_can_be_taken_back() {
    let (mut s, mut peer, _) = fixture().await;
    s.view.queue = queued(vec![QueuedMessage {
        id: "q:1".into(),
        content: vec![ContentBlock::Text {
            text: "Then commit".into(),
        }],
    }]);
    assert_eq!(s.view.queue[0].detail, "Then commit");
    let gone = Operation::CancelQueued { id: "q:2".into() };
    assert!(matches!(s.execute(gone).await, Err(Failure::StaleView)));
    let host = async {
        let r = read(&mut peer).await;
        assert_eq!(r.method, "threads.cancelQueued");
        assert_eq!(r.params, json!({"threadId":"thread","queueId":"q:1"}));
        send(&mut peer, json!({"id":r.id,"result":{}})).await;
    };
    let cancel = Operation::CancelQueued { id: "q:1".into() };
    let (cancelled, ()) = tokio::join!(s.execute(cancel), host);
    cancelled.unwrap();
}

#[tokio::test]
async fn steering_is_derived_from_current_actions() {
    let (mut s, _peer, _rx) = fixture().await;
    s.mid_turn.push("demo".into());
    s.thread_agent = "demo".into();
    let action = |turn| RelayActions {
        turn_id: turn,
        incarnation: Some("instance".into()),
        pending_actions: vec![],
    };
    s.actions(action(Some("turn".into())));
    assert!(s.view.steer);
    s.actions(action(None));
    assert!(!s.view.steer);
    s.actions(action(Some("next".into())));
    s.reset_thread();
    assert!(!s.view.steer);
}
