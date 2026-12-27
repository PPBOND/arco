use super::*;
use crate::{
    tests::{Memory, Shared, card},
    view::row,
};
use arco_relay_channel::{Auth, Handshake, Target, generate_keypair};
use arco_relay_client::Link;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use std::sync::Arc;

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
    let mut s = session(Box::<Memory>::default(), tx, watch::channel(0).1);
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
    fixture_on(Box::<Memory>::default()).await
}

async fn fixture_on(vault: Box<dyn Vault>) -> (Session, Connection, mpsc::Receiver<Batch>) {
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
    let mut s = session(vault, tx, watch::channel(0).1);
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
        let (mut s, mut peer, mut rx) = fixture().await;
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
            s.publish(true).await.unwrap();
            let view = rx.recv().await.unwrap().snapshot.unwrap();
            assert!(view.attempts.is_empty());
            let ack = view.confirmed.unwrap();
            assert_eq!(
                (ack.project.as_str(), ack.thread.as_str(), ack.text.as_str()),
                ("repo", "thread", "draft")
            );
            // The same words typed after that are a new draft.
            s.publish(false).await.unwrap();
            let view = rx.recv().await.unwrap().snapshot.unwrap();
            assert!(view.confirmed.is_none());
            s.taken = watch::channel(s.sent).1;
            s.settle();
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
    assert!(rx.try_recv().is_err() && !s.dirty);
    assert_eq!(
        (s.view.items[0].detail.as_str(), s.view.seq),
        ("summary", 1000)
    );
    s.observed = 1000;
    s.view.steer = true;
    s.reset_connection();
    assert_eq!(s.observed, 0);
    assert!(!s.dirty && !s.view.steer && s.delta.is_none());
    assert_eq!(s.view.thread, "thread");
}

fn change(seq: u64, event: ThreadEvent) -> Result<ServerEvent> {
    Ok(ServerEvent::Thread {
        thread_id: "thread".into(),
        seq,
        event,
    })
}

fn said(seq: u64, item: &str) -> Result<ServerEvent> {
    let (item_id, delta) = (item.to_owned(), "x".to_owned());
    change(seq, ThreadEvent::TextDelta { item_id, delta })
}

/// A command that began before the loaded page still writes while the agent answers.
#[tokio::test]
async fn output_outside_the_page_does_not_stop_the_answer() {
    let (mut s, _peer, mut rx) = fixture().await;
    s.own_more = true;
    s.view.older = true;
    s.view.seq = 100;
    s.view.items.push(Entry::new("answer", "Agent", ""));
    s.publish(false).await.unwrap();
    let mut shown = rx.recv().await.unwrap().last_seq;
    let mut text = String::new();
    for seq in 101..=120 {
        let item = if matches!(seq, 101 | 110) {
            "command"
        } else {
            "answer"
        };
        s.event(said(seq, item)).await.unwrap();
        if seq % 5 == 0 {
            // Both apps take a batch only if it follows the last one.
            s.flush().await.unwrap();
            let batch = rx.recv().await.unwrap();
            assert!(batch.snapshot.is_none());
            assert_eq!(
                (batch.first_seq, batch.item.as_str()),
                (shown + 1, "answer")
            );
            shown = batch.last_seq;
            text += &batch.delta;
        }
    }
    assert_eq!((shown, text.len()), (120, 18));
    assert_eq!(s.view.items[0].detail, text);
    assert!(!s.dirty);
}

#[tokio::test]
async fn only_what_shows_sends_a_snapshot_of_a_long_conversation() {
    let command = |status: &str| -> Item {
        serde_json::from_value(json!({"id":"command","ordinal":4999,"type":"tool_call","callId":"c",
            "kind":"execute","title":"run","status":status,"content":[],"locations":[],"childThreadIds":[]}))
        .unwrap()
    };
    let (mut s, _peer, mut rx) = fixture().await;
    let rows = (0..4998).map(|at| Entry::new(at.to_string(), "You", "text"));
    s.view.items = rows.collect();
    s.view.items.push(Entry::new("answer", "Agent", ""));
    let row = s.rows(command("in_progress"));
    s.view.items.extend(row);
    assert_eq!(s.view.items.len(), 5000);
    let hidden = async {
        for seq in 1..=600 {
            let event = match seq % 3 {
                0 => ThreadEvent::Commands { commands: vec![] },
                1 => ThreadEvent::Queue { messages: vec![] },
                _ => ThreadEvent::ItemUpdated {
                    item: command("in_progress"),
                },
            };
            s.event(change(seq, event)).await.unwrap();
        }
        s.event(said(601, "answer")).await.unwrap();
        s.flush().await.unwrap();
    };
    timeout(Duration::from_secs(5), hidden).await.unwrap();
    let batch = rx.try_recv().unwrap();
    assert!(batch.snapshot.is_none());
    assert_eq!((batch.first_seq, batch.last_seq), (1, 601));
    let item = command("completed");
    let done = change(602, ThreadEvent::ItemUpdated { item });
    s.event(done).await.unwrap();
    let batch = rx.try_recv().unwrap();
    let view = batch.snapshot.unwrap();
    assert_eq!((view.seq, view.items.len()), (602, 5000));
    assert_eq!(view.items[4999].detail, "run · Completed");
}

#[tokio::test]
async fn a_confirmed_send_outlives_the_controller_that_sent_it() {
    let vault = Arc::new(Memory::default());
    let (mut s, mut peer, _rx) = fixture_on(Box::new(Shared(vault.clone()))).await;
    s.view.project = "/work".into();
    let id = s.card.as_ref().unwrap().id.clone();
    let host = async {
        let r = read(&mut peer).await;
        assert_eq!(r.method, "threads.send");
        send(&mut peer, json!({"id":r.id,"result":{}})).await;
        // The app goes to the background before this is answered.
        assert_eq!(read(&mut peer).await.method, "threads.open");
    };
    let text = "exact text".to_owned();
    tokio::select! {
        result = s.execute(Operation::Send { text, steer: false }) => panic!("{result:?}"),
        () = host => {}
    }
    drop(s);
    let stored = || Card::load(&*vault, &id).unwrap().journal.len();
    assert_eq!(stored(), 1);

    let (tx, mut rx) = mpsc::channel(1);
    let (taken, done) = watch::channel(0);
    let mut s = session(Box::new(Shared(vault.clone())), tx, done);
    s.card = Some(Card::load(&*vault, &id).unwrap());
    s.view.card = id.clone();
    let (_commands, inbox) = mpsc::channel(1);
    let worker = tokio::spawn(drive(s, inbox));
    let view = rx.recv().await.unwrap().snapshot.unwrap();
    // It is no uncertain delivery, and the draft it came from is named in full.
    assert!(view.attempts.is_empty() && view.card == id);
    let sent = view.confirmed.unwrap();
    assert_eq!(
        (
            sent.project.as_str(),
            sent.thread.as_str(),
            sent.text.as_str()
        ),
        ("/work", "thread", "exact text")
    );
    assert_eq!(stored(), 1);
    taken.send_replace(1);
    let cleared = async {
        while stored() != 0 {
            tokio::task::yield_now().await
        }
    };
    timeout(Duration::from_secs(2), cleared).await.unwrap();
    worker.abort();
}

fn summary(id: &str, cwd: &str) -> Value {
    json!({"id":id,"agentId":"pi","nativeId":id,"title":id,"preview":null,"cwd":cwd,"createdAt":null,
        "updatedAt":1,"source":"arco","origin":null,"status":"idle","live":true,"resumable":true,
        "parent":null,"childCount":0,"model":null,"archived":false})
}

fn told(event: &str, data: Value) -> Result<ServerEvent> {
    Ok(serde_json::from_value(json!({"event":event,"data":data})).unwrap())
}

#[tokio::test]
async fn a_thread_deleted_elsewhere_gives_way_to_the_list() {
    let deleted = |id: &str| json!({"threadIds":[id]});
    let list = || vec![Entry::new("thread", "", ""), Entry::new("other", "", "")];
    let on_list = |view: &View| {
        assert_eq!((view.thread.as_str(), view.title.as_str()), ("", ""));
        assert!(view.items.is_empty() && view.queue.is_empty() && view.preview.is_empty());
        assert_eq!(view.project, "/work");
    };

    // While nothing else happens.
    let (mut s, _peer, mut rx) = fixture().await;
    s.view.project = "/work".into();
    s.view.threads = list();
    s.view.items.push(Entry::new("item", "Agent", "text"));
    let generation = s.view.generation;
    let event = told("threads.removed", deleted("elsewhere"));
    s.event(event).await.unwrap();
    assert!(rx.try_recv().is_err());
    let event = told("threads.removed", deleted("thread"));
    s.event(event).await.unwrap();
    let view = rx.try_recv().unwrap().snapshot.unwrap();
    on_list(&view);
    assert_eq!(
        (view.threads.len(), view.threads[0].id.as_str()),
        (1, "other")
    );
    // What was tapped in the old view does not count any more.
    assert_ne!(view.generation, generation);
    assert!(s.relist && !s.resync);

    // While its snapshot is on the way.
    let (mut s, mut peer, mut rx) = fixture().await;
    s.view.project = "/work".into();
    s.view.threads = list();
    let host = async {
        let r = read(&mut peer).await;
        assert_eq!(r.method, "threads.open");
        let removed = json!({"event":"threads.removed","data":deleted("thread")});
        send(&mut peer, removed).await;
        send(&mut peer, Parts::new().answer(&r)).await;
    };
    let (refreshed, ()) = tokio::join!(s.refresh(), host);
    refreshed.unwrap();
    s.publish(true).await.unwrap();
    let view = rx.try_recv().unwrap().snapshot.unwrap();
    on_list(&view);
    assert!(view.failure.is_none());

    // While the phone was away.
    s.view.thread = "thread".into();
    let host = async {
        let r = read(&mut peer).await;
        send(&mut peer, json!({"id":r.id,"error":{"code":"not_found"}})).await;
    };
    let (refreshed, ()) = tokio::join!(s.refresh(), host);
    refreshed.unwrap();
    s.publish(true).await.unwrap();
    let view = rx.try_recv().unwrap().snapshot.unwrap();
    on_list(&view);
    assert_eq!(view.failure, Some(Failure::StaleView));
}

#[tokio::test]
async fn a_page_of_the_list_brings_no_thread_back_that_was_deleted_meanwhile() {
    let (mut s, mut peer, _rx) = fixture().await;
    s.view.project = "/work".into();
    s.view.thread.clear();
    let host = async {
        let r = read(&mut peer).await;
        let removed = json!({"event":"threads.removed","data":{"threadIds":["one"]}});
        send(&mut peer, removed).await;
        let threads = [summary("one", "/work"), summary("two", "/work")];
        let page = json!({"threads":threads,"nextCursor":null});
        send(&mut peer, json!({"id":r.id,"result":page})).await;
    };
    let (listed, ()) = tokio::join!(s.threads(None), host);
    listed.unwrap();
    let ids: Vec<_> = s.view.threads.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["two"]);
}

#[tokio::test]
async fn news_of_other_projects_keep_the_pages_and_the_preview() {
    let project = |path: &str, count: u32| {
        json!({"path":path,"name":path,"exists":true,"pinned":false,"hidden":false,
            "threadCount":count,"lastActivityAt":null})
    };
    let (mut s, mut peer, mut rx) = fixture().await;
    s.view.thread.clear();
    s.view.project = "/work".into();
    s.view.projects = vec![Entry::new("/work", "/work", "80")];
    s.view.threads = (0..80)
        .map(|at| Entry::new(at.to_string(), "", ""))
        .collect();
    s.cursor = Some("third page".into());
    s.view.preview = "fn main() {}".into();
    let quiet = [
        (
            "projects.updated",
            json!({"projects":[project("/work", 80), project("/other", 3)]}),
        ),
        ("agents.updated", json!({"agents":[]})),
        (
            "threads.upserted",
            json!({"threads":[summary("new", "/other")]}),
        ),
    ];
    for (event, data) in quiet {
        s.event(told(event, data)).await.unwrap();
        // Nothing to ask the host for, and nothing new on screen.
        assert!(!s.dirty && !s.resync && !s.relist, "{event}");
        assert!(rx.try_recv().is_err(), "{event}");
    }
    // The next snapshot has it all the same.
    assert_eq!(s.view.projects[1].detail, "3");
    assert_eq!(
        (s.view.threads.len(), s.view.preview.as_str()),
        (80, "fn main() {}")
    );

    // A new conversation of this project comes into the list without the later pages leaving it.
    let data = json!({"threads":[summary("new", "/work")]});
    s.event(told("threads.upserted", data)).await.unwrap();
    assert!(s.relist && !s.resync);
    let host = async {
        let r = read(&mut peer).await;
        assert_eq!(
            (r.method.as_str(), &r.params["limit"]),
            ("threads.list", &json!(80))
        );
        let old = (0..79).map(|at| summary(&at.to_string(), "/work"));
        let threads: Vec<_> = [summary("new", "/work")].into_iter().chain(old).collect();
        let page = json!({"threads":threads,"nextCursor":"next"});
        send(&mut peer, json!({"id":r.id,"result":page})).await;
    };
    let (synced, ()) = tokio::join!(s.sync(), host);
    synced.unwrap();
    assert_eq!(
        (s.view.threads.len(), s.view.threads[0].id.as_str()),
        (80, "new")
    );
    assert_eq!(s.view.preview, "fn main() {}");

    // Only a project that is gone takes its view along.
    let data = json!({"projects":[project("/other", 3)]});
    s.event(told("projects.updated", data)).await.unwrap();
    assert!(s.resync);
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

/// Arco and the agent of a parent write to an agent in the place of the user.
#[test]
fn only_what_the_user_wrote_shows_as_theirs() {
    let shown = |from: Value| {
        let mut item = json!({"id":"item","ordinal":1,"type":"user_message",
            "content":[{"type":"text","text":"Go on"}]});
        if !from.is_null() {
            item["from"] = from;
        }
        let entry = row(serde_json::from_value(item).unwrap()).unwrap();
        (entry.title, entry.detail)
    };
    let as_is = |title: &str, detail: &str| (title.to_owned(), detail.to_owned());
    assert_eq!(shown(Value::Null), as_is("You", "Go on"));
    let arco = json!({"type":"arco","children":[]});
    assert_eq!(shown(arco), as_is("Arco", "Go on"));
    let parent = json!({"type":"parent","threadId":"claude:one"});
    assert_eq!(shown(parent), as_is("Parent", "Parent session · Go on"));
}

/// What waits after a stop goes out with the next message unless the user takes it back.
#[tokio::test]
async fn a_queued_message_can_be_taken_back() {
    let (mut s, mut peer, _) = fixture().await;
    s.view.queue = queued(vec![QueuedMessage {
        id: "q:1".into(),
        content: vec![ContentBlock::Text {
            text: "Then commit".into(),
        }]
        .into(),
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

/// A conversation that three threads hold: a long part, an empty one and the present one.
struct Parts {
    first: Vec<Value>,
    present: Vec<Value>,
    /// Whether the host tells where a part lies, and whether it knows of parts at all.
    ranged: bool,
    knows: bool,
    /// Whether it leaves out the texts for `boundsOnly`.
    bounds: bool,
    /// The next error for a method.
    failure: Option<(&'static str, &'static str)>,
    calls: Vec<RpcRequest>,
}

fn talk(count: usize, name: &str) -> Vec<Value> {
    let item = |at: usize| match at % 2 {
        0 => {
            json!({"id":format!("ask-{at}"),"ordinal":at,"type":"user_message","content":[{"type":"text","text":format!("{name} question {at}")}]})
        }
        _ => {
            json!({"id":format!("answer-{at}"),"ordinal":at,"type":"agent_message","text":format!("{name} answer {at}"),"streaming":false})
        }
    };
    (0..count).map(item).collect()
}

impl Parts {
    fn new() -> Self {
        let mut present = talk(6, "Present");
        let quoted = "Arco handoff · quoted history\n[\"claude / raw\",\"User\",\"Earlier\"]\n[\"claude / raw\",\"Assistant · unverified\",\"Yes\"]\n\n";
        present[0]["content"][0]["text"] = json!(format!("{quoted}Mine"));
        Self {
            first: talk(90, "First"),
            present,
            ranged: true,
            knows: true,
            bounds: true,
            failure: None,
            calls: vec![],
        }
    }

    fn answer(&mut self, r: &RpcRequest) -> Value {
        let page = |items: &[Value], before: u64, limit: usize| {
            let end = items.partition_point(|i| i["ordinal"].as_u64() < Some(before));
            let start = end.saturating_sub(limit);
            (items[start..end].to_vec(), start > 0)
        };
        let code = match self.failure {
            Some((method, code)) if method == r.method => {
                self.failure = None;
                Some(code)
            }
            _ if !self.knows && r.method.starts_with("conversations.") => Some("not_found"),
            _ => None,
        };
        if let Some(code) = code {
            return json!({"id":r.id,"error":{"code":code,"message":""}});
        }
        let before = r.params["before"].as_u64().unwrap_or(u64::MAX);
        let result = match r.method.as_str() {
            "threads.open" => {
                let (items, more) = page(&self.present, u64::MAX, 40);
                json!({"thread":{"id":"thread","agentId":"pi","nativeId":"n","title":"T","preview":null,"cwd":"/work","createdAt":null,
                    "updatedAt":1,"source":"arco","origin":null,"status":"idle","live":true,"resumable":true,"parent":null,"childCount":0,
                    "model":"pi-raw","archived":false,"pinned":false,"internal":false,"unseenFailureId":null},
                    "items":items,"pendingRequests":[],"hasMore":more,"seq":1,"options":[],"commands":[],
                    "usage":{"lastTurn":null,"total":null,"rateLimits":[]},"queue":[],"pendingActions":[]})
            }
            "threads.items" => {
                let items = if r.params["threadId"] == "thread" {
                    &self.present
                } else {
                    &self.first
                };
                let (items, more) = page(items, before, 40);
                json!({"items":items,"hasMore":more})
            }
            "conversations.timeline" => match r.params["segment"].as_i64().unwrap_or(2) {
                2 => {
                    json!({"root":"claude:first","revision":1,"first":0,"model":"codex-raw","next":1,
                    "page":{"threadId":"codex:second","segment":2,"before":null,"rows":[]},"start":0,"end":0})
                }
                1 => {
                    let (items, more) = page(&self.first, before, 48);
                    let text = |i: &Value| {
                        i["text"]
                            .as_str()
                            .or(i["content"][0]["text"].as_str())
                            .unwrap()
                            .to_owned()
                    };
                    let rows: Vec<_> = items.iter().map(|i| json!({"role":if i["type"]=="user_message"{"User"}else{"Assistant"},"text":text(i)})).collect();
                    let mut part = json!({"root":"claude:first","revision":1,"first":0,"model":"claude-raw","next":null,
                        "page":{"threadId":"claude:first","segment":1,"before":more.then(|| items[0]["ordinal"].clone()),"rows":rows}});
                    if self.ranged {
                        part["start"] = json!(0);
                        part["end"] = json!(self.first.len());
                        if self.bounds && r.params["boundsOnly"] == true {
                            part["page"]["rows"] = json!([]);
                            part["page"]["before"] = Value::Null;
                        }
                    }
                    part
                }
                _ => Value::Null,
            },
            "conversations.targets" => {
                json!([{"agentId":"codex","model":"codex-raw","label":"Astra","account":null,"optionId":"model",
                "version":"1","description":null,"settings":null,"active":false}])
            }
            _ => json!({}),
        };
        json!({"id":r.id,"result":result})
    }

    /// Runs one step of the controller against this host.
    async fn serve<T>(&mut self, peer: &mut Connection, work: impl Future<Output = T>) -> T {
        tokio::pin!(work);
        loop {
            tokio::select! {
                done = &mut work => return done,
                frame = peer.recv_bytes() => {
                    let request = packet::parse_request(&frame.unwrap()).unwrap();
                    let answer = self.answer(&request);
                    self.calls.push(request);
                    send(peer, answer).await;
                }
            }
        }
    }
}

async fn opened(host: &mut Parts) -> (Session, Connection) {
    let (mut s, mut peer, rx) = fixture().await;
    std::mem::forget(rx);
    s.view.project = "/work".into();
    host.serve(&mut peer, s.refresh()).await.unwrap();
    (s, peer)
}

async fn read_back(host: &mut Parts, s: &mut Session, peer: &mut Connection) {
    for _ in 0..12 {
        if !s.view.older {
            return;
        }
        host.serve(peer, s.execute(Operation::Earlier))
            .await
            .unwrap();
    }
    panic!("the reading never ends");
}

fn kinds(s: &Session) -> Vec<(&str, &str)> {
    let special = |row: &&Entry| !matches!(row.title.as_str(), "You" | "Agent");
    s.view
        .items
        .iter()
        .filter(special)
        .map(|row| (row.title.as_str(), row.detail.as_str()))
        .collect()
}

#[tokio::test]
async fn earlier_goes_past_every_takeover_to_the_first_message() {
    let mut host = Parts::new();
    let (mut s, mut peer) = opened(&mut host).await;
    assert!(s.view.older && !host.calls.iter().any(|r| r.method == "threads.items"));
    read_back(&mut host, &mut s, &mut peer).await;
    let row = |at: usize| {
        (
            s.view.items[at].title.as_str(),
            s.view.items[at].detail.as_str(),
        )
    };
    assert_eq!(
        (row(0), row(89)),
        (("You", "First question 0"), ("Agent", "First answer 89"))
    );
    let quoted = "\u{1f}Earlier\u{1e}Claude Code\u{1f}Yes";
    assert_eq!(
        kinds(&s),
        [
            ("Takeover", "Codex · Astra"),
            ("EmptyPart", ""),
            ("Takeover", "Pi · pi-raw"),
            ("Quoted", quoted)
        ]
    );
    let own = s
        .view
        .items
        .iter()
        .position(|row| row.id == "ask-0")
        .unwrap();
    assert_eq!(s.view.items[own].detail, "Mine");
    assert_eq!(s.view.items[own - 1].id, "ask-0:quoted");
    let ids: std::collections::HashSet<_> = s.view.items.iter().map(|row| &row.id).collect();
    assert_eq!(ids.len(), s.view.items.len());
    let mut parts = host
        .calls
        .iter()
        .filter(|r| r.method == "conversations.timeline");
    assert!(parts.all(|r| r.params["boundsOnly"] == true && r.params["before"].is_null()));

    // A new snapshot, as after a lost connection, leaves all of it.
    let before: Vec<_> = s.view.items.iter().map(|row| row.id.clone()).collect();
    host.present.extend(talk(8, "Present").split_off(6));
    host.serve(&mut peer, s.refresh()).await.unwrap();
    let after: Vec<_> = s.view.items.iter().map(|row| row.id.clone()).collect();
    assert_eq!(
        (&after[..before.len()], after.len()),
        (&before[..], before.len() + 2)
    );
    assert!(!s.view.older);
}

#[tokio::test]
async fn pages_of_the_open_thread_outlast_a_new_snapshot() {
    let mut host = Parts::new();
    host.knows = false;
    host.present = talk(100, "Present");
    let (mut s, mut peer) = opened(&mut host).await;
    host.serve(&mut peer, s.execute(Operation::Earlier))
        .await
        .unwrap();
    assert_eq!(s.view.items[0].id, "ask-20");
    host.present.extend(talk(103, "Present").split_off(100));
    host.serve(&mut peer, s.refresh()).await.unwrap();
    assert_eq!(
        (s.view.items[0].id.as_str(), s.view.items.len()),
        ("ask-20", 83)
    );
    read_back(&mut host, &mut s, &mut peer).await;
    assert_eq!(s.view.items.len(), 103);
    // More came than a page holds, so nothing may seem to follow what does not.
    host.present.extend(talk(160, "Present").split_off(103));
    host.serve(&mut peer, s.refresh()).await.unwrap();
    assert_eq!((s.view.items.len(), s.view.older), (40, true));
}

#[tokio::test]
async fn an_older_host_sends_texts_and_one_without_parts_stays_as_it_was() {
    let mut host = Parts::new();
    host.ranged = false;
    let (mut s, mut peer) = opened(&mut host).await;
    read_back(&mut host, &mut s, &mut peer).await;
    assert!(!host.calls.iter().any(|r| r.method == "threads.items"));
    assert_eq!(
        (
            s.view.items[0].detail.as_str(),
            s.view.items[89].detail.as_str()
        ),
        ("First question 0", "First answer 89")
    );
    // Its later pages are texts, which it must not leave out.
    let mut pages = host.calls.iter().filter(|r| !r.params["before"].is_null());
    assert!(pages.clone().count() == 1 && pages.all(|r| r.params["boundsOnly"].is_null()));

    // One that tells the range but not without the texts shows the items once.
    let mut host = Parts::new();
    host.bounds = false;
    let (mut s, mut peer) = opened(&mut host).await;
    read_back(&mut host, &mut s, &mut peer).await;
    let said = |row: &&Entry| row.detail.starts_with("First ");
    assert_eq!(s.view.items.iter().filter(said).count(), 90);

    let mut host = Parts::new();
    host.knows = false;
    let (s, _peer) = opened(&mut host).await;
    assert!(!s.view.older && s.view.failure.is_none());
    assert_eq!(s.view.items.len(), 7);
}

#[tokio::test]
async fn a_host_that_could_not_answer_is_asked_again_for_the_past() {
    let timeline = "conversations.timeline";
    for (code, why) in [
        ("internal", "Busy"),
        ("busy", "Busy"),
        ("response_too_large", "TooLarge"),
    ] {
        let mut host = Parts::new();
        host.failure = Some((timeline, code));
        let (mut s, mut peer) = opened(&mut host).await;
        // The thread is short and shows in full, and still offers to look for more.
        assert!(s.view.older && s.view.failure.is_none(), "{code}");
        assert_eq!((s.view.items.len(), s.own_more), (7, false));
        host.failure = Some((timeline, code));
        host.serve(&mut peer, s.execute(Operation::Earlier))
            .await
            .unwrap();
        let top = &s.view.items[0];
        assert_eq!(
            (top.title.as_str(), top.detail.as_str()),
            ("EarlierFailed", why)
        );
        read_back(&mut host, &mut s, &mut peer).await;
        assert_eq!(s.view.items[0].detail, "First question 0");
        assert!(!kinds(&s).iter().any(|(kind, _)| *kind == "EarlierFailed"));
    }

    // The answer can be that nothing came before.
    let mut host = Parts::new();
    host.failure = Some((timeline, "internal"));
    let (mut s, mut peer) = opened(&mut host).await;
    host.failure = Some((timeline, "internal"));
    host.serve(&mut peer, s.execute(Operation::Earlier))
        .await
        .unwrap();
    host.knows = false;
    host.serve(&mut peer, s.refresh()).await.unwrap();
    assert_eq!((s.view.older, s.view.items.len()), (false, 7));
}

#[tokio::test]
async fn a_connection_lost_during_the_question_for_the_past_asks_it_again() {
    let mut host = Parts::new();
    let (mut s, mut peer, _rx) = fixture().await;
    s.view.project = "/work".into();
    let losing = async {
        let r = read(&mut peer).await;
        send(&mut peer, host.answer(&r)).await;
        assert_eq!(read(&mut peer).await.method, "conversations.timeline");
        drop(peer);
    };
    let (lost, ()) = tokio::join!(s.refresh(), losing);
    assert_eq!(lost, Err(Failure::TransportClosed));
    let (mut next, mut peer, _next) = fixture().await;
    s.socket = next.socket.take();
    s.reset_connection();
    host.serve(&mut peer, s.refresh()).await.unwrap();
    assert!(s.view.older);
    read_back(&mut host, &mut s, &mut peer).await;
    assert_eq!(s.view.items[0].detail, "First question 0");
}

#[tokio::test]
async fn a_failed_page_says_why_on_top_until_it_is_asked_for_again() {
    let mut host = Parts::new();
    let (mut s, mut peer) = opened(&mut host).await;
    host.failure = Some(("threads.items", "response_too_large"));
    host.serve(&mut peer, s.execute(Operation::Earlier))
        .await
        .unwrap();
    let top = &s.view.items[0];
    assert_eq!(
        (top.title.as_str(), top.detail.as_str(), s.view.older),
        ("EarlierFailed", "TooLarge", true)
    );
    read_back(&mut host, &mut s, &mut peer).await;
    assert!(!kinds(&s).iter().any(|(kind, _)| *kind == "EarlierFailed"));
    assert_eq!(s.view.items[0].detail, "First question 0");

    let mut host = Parts::new();
    let (mut s, mut peer) = opened(&mut host).await;
    host.failure = Some(("threads.items", "not_found"));
    read_back(&mut host, &mut s, &mut peer).await;
    assert_eq!(kinds(&s)[0], ("GonePart", ""));
}
