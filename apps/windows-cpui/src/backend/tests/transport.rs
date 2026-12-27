use super::*;

#[tokio::test]
async fn oversized_submission_is_not_sent_and_preserves_other_receipts() {
    let mut driver = ChannelDriver::new();
    driver
        .commands
        .send(Command::Rpc(1, "threads.send", json!({})))
        .unwrap();
    let first = driver.request().await;
    let body = Value::String("x".repeat(32 * 1024 * 1024));
    let mut params = json!({"content":[{"type":"image"}]});
    params["content"][0]["data"] = body;
    driver
        .commands
        .send(Command::Submission(2, "threads.send", Arc::new(params)))
        .unwrap();
    assert!(matches!(driver.update().await, Update::Rejected(2, code, _) if code == "not_sent"));
    assert!(driver.requests.try_recv().is_err());
    driver.reply(first["id"].as_u64().unwrap(), json!({"accepted":true}));
    assert!(matches!(driver.update().await, Update::Reply(1, value) if value["accepted"] == true));
    driver.finish().await;
}

#[tokio::test]
async fn a_cancelled_page_post_still_settles_on_disconnect() {
    let (tx, updates) = mail::channel();
    let mailbox = Mailbox {
        tx,
        scheduled: Arc::new(AtomicBool::new(false)),
        waker: Waker::new(|| {}),
    };
    let (_, incoming) = queue::unbounded_channel();
    let (outgoing, _) = queue::unbounded_channel();
    let mut client = Client::new(Socket::Channel { incoming, outgoing }, &mailbox);
    let page = || ThreadItemsResult {
        seq: None,
        items: vec![],
        has_more: true,
    };
    mailbox.post(Update::Earlier(1, page())).await;
    let mut pending =
        client::PendingRequests::from([(7, (Command::Earlier(2, "B".into(), 9, 5), None))]);
    {
        let reply = Received::Reply(Reply::Desktop(DesktopReply::Items(7, page())));
        let post = client.route_packet(reply, &mut pending);
        tokio::pin!(post);
        assert!(futures_util::poll!(&mut post).is_pending());
    }
    assert!(matches!(updates.try_recv(), Ok(Update::Earlier(1, _))));
    let (command, _) = pending
        .remove(&7)
        .expect("the lost circuit still owes a result");
    reject(&mailbox, &command, "delivery_unknown", "lost").await;
    assert!(matches!(
        updates.try_recv(),
        Ok(Update::ThreadFailed(2, ..))
    ));
    assert!(updates.try_recv().is_err());
}

#[tokio::test]
async fn full_transport_defers_only_the_first_side_chat_request() {
    let mut driver = ChannelDriver::new();
    for id in 1..=32 {
        driver
            .commands
            .send(Command::Rpc(id, "slow", json!({})))
            .unwrap();
        assert_eq!(driver.request().await["id"], id);
    }
    for (id, existing) in [(33, false), (34, true)] {
        driver
            .commands
            .send(Command::Rpc(
                id,
                "threads.sideChat",
                json!({"requireExisting":existing}),
            ))
            .unwrap();
    }
    assert!(matches!(
        driver.update().await,
        Update::SideChatOpenDeferred(33)
    ));
    assert!(matches!(driver.update().await,Update::SideChatRejected(34,code,_) if code=="busy"));
    assert!(driver.requests.try_recv().is_err());
    driver
        .commands
        .send(Command::Rpc(
            35,
            "threads.interrupt",
            json!({"threadId":"one"}),
        ))
        .unwrap();
    assert_eq!(driver.request().await["method"], "threads.interrupt");
    driver
        .commands
        .send(Command::Rpc(
            36,
            "threads.interrupt",
            json!({"threadId":"two"}),
        ))
        .unwrap();
    assert!(matches!(driver.update().await, Update::Rejected(36, code, _) if code=="busy"));
    driver.finish().await;
}

#[tokio::test]
async fn mailbox_posts_stay_coalesced_while_a_batch_is_deferred() {
    use std::sync::atomic::AtomicUsize;

    let (tx, rx) = mail::channel();
    let mut backend = Backend::with_updates([]);
    backend.rx = rx;
    let wakes = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&wakes);
    let mailbox = Mailbox {
        tx,
        scheduled: Arc::clone(&backend.scheduled),
        waker: Waker::new(move || {
            observed.fetch_add(1, Ordering::SeqCst);
        }),
    };
    let now = Instant::now();
    mailbox.post(Update::Failed("first".into())).await;
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    assert!(backend.begin_drain(now));
    assert!(matches!(backend.next_update(), Some(Update::Failed(s)) if s == "first"));
    backend.defer_updates(now + std::time::Duration::from_millis(8));
    mailbox.post(Update::Failed("second".into())).await;
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    assert!(!backend.begin_drain(now));
    assert!(backend.begin_drain(now + std::time::Duration::from_millis(8)));
    assert!(matches!(backend.next_update(), Some(Update::Failed(s)) if s == "second"));
    assert!(backend.next_update().is_none());
    mailbox.post(Update::Failed("after-empty".into())).await;
    assert_eq!(wakes.load(Ordering::SeqCst), 2);
    assert!(backend.begin_drain(now + std::time::Duration::from_millis(8)));
    assert!(matches!(backend.next_update(), Some(Update::Failed(s)) if s == "after-empty"));
    assert!(backend.next_update().is_none());
}

#[tokio::test]
async fn deferred_resume_coalesces_deadlines_and_wakes_only_once_per_deadline() {
    use std::time::Duration;

    let (resume, resuming) = watch::channel(None);
    let (wakes, mut observed) = queue::unbounded_channel();
    let waker = Waker::new(move || {
        let _ = wakes.send(Instant::now());
    });
    let task = tokio::spawn(async move { resume_updates(resuming, &waker).await });
    let later = Instant::now() + Duration::from_secs(60);
    resume.send_replace(Some(later));
    tokio::task::yield_now().await;
    let earlier = Instant::now() + Duration::from_millis(10);
    resume.send_replace(Some(earlier));
    let woke = tokio::time::timeout(Duration::from_secs(1), observed.recv())
        .await
        .expect("the replacement deadline must wake")
        .expect("the scheduler remains alive");
    assert!(woke >= earlier && woke < later);
    assert!(
        tokio::time::timeout(Duration::from_millis(20), observed.recv())
            .await
            .is_err()
    );
    resume.send_replace(Some(Instant::now() + Duration::from_secs(60)));
    drop(resume);
    tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .expect("closing the continuation channel cancels its timer")
        .expect("the scheduler exits normally");
}

#[tokio::test]
async fn closed_desktop_watches_park_without_polling() {
    let (sender, receiver) = tokio::sync::watch::channel(0u32);
    let mut watch = Some(receiver);
    sender.send(7).unwrap();
    assert_eq!(watch_change(&mut watch).await, 7);
    drop(sender);
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(1),
            watch_change(&mut watch)
        )
        .await
        .is_err()
    );
    assert!(watch.is_none());
    let (sender, receiver) = tokio::sync::broadcast::channel(1);
    let mut notifications = Some(receiver);
    for n in 0..3 {
        sender
            .send(arco_proto::rpc::NotifyParams {
                title: n.to_string(),
                body: String::new(),
                thread_id: None,
            })
            .unwrap();
    }
    assert_eq!(next_notification(&mut notifications).await.title, "2");
    drop(sender);
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(1),
            next_notification(&mut notifications)
        )
        .await
        .is_err()
    );
    assert!(notifications.is_none());
}

#[test]
fn desktop_endpoints_do_not_forward_url_credentials_queries_or_fragments() {
    let (auth, socket, token) =
        api_urls("https://name:password@localhost:8443/ignored?private=value#token=fixture")
            .unwrap();
    assert_eq!(auth, "https://localhost:8443/api/auth/local");
    assert_eq!(socket, "wss://localhost:8443/api/ws");
    assert_eq!(token, "fixture");
    for url in [
        "file:///local#token=fixture",
        "http://localhost/",
        "http://localhost/#token=",
    ] {
        assert!(api_urls(url).is_err());
    }
}

#[tokio::test]
async fn reconnect_reauthenticates_without_replaying_an_unconfirmed_send() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let mut sends = 0;
        for round in 0..2 {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            for _ in 0..2 {
                let packet = socket.next().await.unwrap().unwrap();
                let request: Value = serde_json::from_str(packet.to_text().unwrap()).unwrap();
                let result = if request["method"] == "app.hello" {
                    json!({"version":"fixture","protocolVersion":1,"platform":"windows","hostname":"fixture","homeDir":"C:/fixture","dataDir":"C:/fixture/data","remoteClient":false})
                } else {
                    json!({})
                };
                socket
                    .send(Message::Text(
                        json!({"id":request["id"],"result":result})
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
            }
            if round == 0 {
                let lookup = socket.next().await.unwrap().unwrap();
                let lookup: Value = serde_json::from_str(lookup.to_text().unwrap()).unwrap();
                assert_eq!(lookup["method"], "conversations.bindings");
                let packet = socket.next().await.unwrap().unwrap();
                let request: Value = serde_json::from_str(packet.to_text().unwrap()).unwrap();
                assert_eq!(request["method"], "threads.send");
                sends += 1;
                socket.send(Message::Close(None)).await.unwrap();
            } else {
                while let Some(Ok(packet)) = socket.next().await {
                    if packet.is_text() {
                        let request: Value =
                            serde_json::from_str(packet.to_text().unwrap()).unwrap();
                        if request["method"] == "threads.send" {
                            sends += 1;
                        }
                    }
                }
            }
        }
        sends
    });
    check_reconnect(&address).await;
    assert_eq!(server.await.unwrap(), 1);
}

async fn check_reconnect(address: &std::net::SocketAddr) {
    let (commands, mut rx) = queue::unbounded_channel();
    let (updates, received) = mail::channel();
    let mailbox = Mailbox {
        tx: updates,
        scheduled: Arc::new(AtomicBool::new(false)),
        waker: Waker::new(|| {}),
    };
    let observe = async move {
        let (mut connected, mut unknown) = (0, false);
        let mut lookup_lost = false;
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while connected < 2 || !unknown || !lookup_lost {
                for update in received.try_iter() {
                    match update {
                        Update::Connected(_) => {
                            connected += 1;
                            if connected == 1 {
                                commands
                                    .send(Command::Rpc(98, "conversations.bindings", json!({})))
                                    .unwrap();
                                commands
                                    .send(Command::Rpc(
                                        99,
                                        "threads.send",
                                        json!({"clientMessageId":"original-receipt"}),
                                    ))
                                    .unwrap();
                            }
                        }
                        Update::Rejected(98, code, _) => {
                            lookup_lost = code == "lookup_disconnected"
                        }
                        Update::Rejected(99, code, _) => unknown = code == "delivery_unknown",
                        _ => {}
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        drop(commands);
    };
    let url = format!("ws://{address}");
    let (result, ()) = tokio::join!(
        connections(
            Endpoint::Web(url, json!("fixture-session")),
            &mut rx,
            &mailbox,
            true
        ),
        observe
    );
    result.unwrap();
}

#[tokio::test]
async fn slow_requests_do_not_block_later_replies_or_events() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        let mut requests = Vec::new();
        for _ in 0..2 {
            let packet = socket.next().await.unwrap().unwrap();
            requests.push(serde_json::from_str::<Value>(packet.to_text().unwrap()).unwrap());
        }
        socket
            .send(Message::Text(
                json!({"id":requests[1]["id"],"result":{"fast":true}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        socket
            .send(Message::Text(
                json!({"event":"app.resync","data":{}}).to_string().into(),
            ))
            .await
            .unwrap();
        socket
            .send(Message::Text(
                json!({"id":requests[0]["id"],"result":{"slow":true}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let _ = socket.next().await;
    });
    check_concurrent_requests(&address).await;
    server.await.unwrap();
}

async fn check_concurrent_requests(address: &std::net::SocketAddr) {
    let (tx, mut rx) = queue::unbounded_channel();
    let (updates, received) = mail::channel();
    let mailbox = Mailbox {
        tx: updates,
        scheduled: Arc::new(AtomicBool::new(false)),
        waker: Waker::new(|| {}),
    };
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{address}"))
        .await
        .unwrap();
    let mut client = Client::new(Socket::Web(Box::new(socket)), &mailbox);
    tx.send(Command::Rpc(11, "slow", json!({}))).unwrap();
    tx.send(Command::Rpc(22, "fast", json!({}))).unwrap();
    let observe = async move {
        let (mut replies, mut event) = (Vec::new(), false);
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while replies.len() < 2 || !event {
                for update in received.try_iter() {
                    match update {
                        Update::Reply(id, _) => replies.push(id),
                        Update::Event(value) if matches!(&*value, ServerEvent::AppResync {}) => {
                            event = true
                        }
                        _ => {}
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(replies, vec![22, 11]);
        drop(tx);
    };
    let (result, ()) = tokio::join!(client.serve(&mut rx), observe);
    result.unwrap();
    drop(client);
}

#[tokio::test]
#[ignore = "same-host file read timing with and without a known preview"]
async fn perf_confirmed_preview() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let home = arco_core::home::Home::open(cwd.join(".arco"), cwd.to_owned()).unwrap();
    let core = Core::new(home, arco_core::registry::Registry::default());
    let server = arco_core::server::Server::bind(core, Some(0))
        .await
        .unwrap();
    let (socket, session) = Endpoint::Desktop(server.desktop_connector().unwrap())
        .connect()
        .await
        .unwrap();
    let (tx, _updates) = mail::channel();
    let mailbox = Mailbox {
        tx,
        scheduled: Arc::new(AtomicBool::new(false)),
        waker: Waker::new(|| {}),
    };
    let mut client = Client::new(socket, &mailbox);
    client
        .call(
            "app.hello",
            json!({"clientName":"Arco","protocolVersion":1,"session":session}),
        )
        .await
        .unwrap();
    for length in [4096, 256 * 1024] {
        let text = "x".repeat(length);
        std::fs::write(cwd.join("sample.rs"), &text).unwrap();
        let plain = json!({"cwd":cwd,"path":"sample.rs"});
        let mut known = plain.clone();
        let original: Value = client
            .call("workspace.readFile", plain.clone())
            .await
            .unwrap()
            .result()
            .unwrap();
        known["knownSnapshot"] = original["review"]["snapshot"].clone();
        assert!(known["knownSnapshot"].is_string());
        let mut samples = [Vec::new(), Vec::new()];
        let mut bytes = [0; 2];
        for n in 0..24 {
            for i in [n % 2, 1 - n % 2] {
                let params = [&plain, &known][i];
                let request = params.clone();
                let start = Instant::now();
                let reply: Value = client
                    .call("workspace.readFile", request)
                    .await
                    .unwrap()
                    .result()
                    .unwrap();
                let elapsed = start.elapsed().as_nanos();
                if n >= 4 {
                    samples[i].push(elapsed);
                }
                assert_eq!(reply["review"]["snapshot"], known["knownSnapshot"]);
                assert_eq!(reply["review"]["textOmitted"] == true, i == 1);
                assert_eq!(reply["content"]["text"], if i == 1 { "" } else { &text });
                bytes[i] = serde_json::to_vec(params).unwrap().len()
                    + serde_json::to_vec(&reply).unwrap().len();
            }
        }
        println!(
            "PREVIEW {}",
            json!({"length":length,"json_bytes":bytes,"latency_ns":samples})
        );
    }
}

#[tokio::test]
async fn in_process_core_delivers_typed_replies_errors_and_events() {
    let directory = std::env::temp_dir().join(format!(
        "arco-native-desktop-frames-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let home = arco_core::home::Home::open(directory.join(".arco"), directory.clone()).unwrap();
    let core = Core::new(home, arco_core::registry::Registry::default());
    check_desktop_delivery(core).await;
    let _ = std::fs::remove_dir_all(directory);
}

async fn check_desktop_delivery(core: Arc<arco_core::Core>) {
    use std::time::Duration;
    let server = arco_core::server::Server::bind(core.clone(), Some(0))
        .await
        .unwrap();
    let connector = server.desktop_connector().unwrap();
    let (commands, mut rx) = queue::unbounded_channel();
    let (updates, received) = mail::channel();
    let mailbox = Mailbox {
        tx: updates,
        scheduled: Arc::new(AtomicBool::new(false)),
        waker: Waker::new(|| {}),
    };
    let navigator = core.clone();
    let observe = async move {
        let (mut connected, mut projects, mut rejected, mut navigated) = (false, None, None, false);
        tokio::time::timeout(Duration::from_secs(5), async {
                while !(connected && projects.is_some() && rejected.is_some() && navigated) {
                    for update in received.try_iter() {
                        match update {
                            Update::DesktopReady(info, prefs) => {
                                assert!(!info.remote_client);
                                assert!(prefs.get("prefs").is_some());
                                assert!(!connected, "duplicate initial connection");
                                connected = true;
                                commands
                                    .send(Command::Rpc(1, "projects.list", json!({})))
                                    .unwrap();
                                commands
                                    .send(Command::Rpc(2, "threads.close", json!({})))
                                    .unwrap();
                                navigator.emit_navigate("typed".into());
                            }
                            Update::Reply(1, value) => projects = Some(value),
                            Update::Rejected(2, code, _) => rejected = Some(code),
                            Update::Event(value) if matches!(&*value, ServerEvent::AppNavigate { thread_id } if thread_id == "typed") => navigated = true,
                            _ => {}
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .expect("the in-process core answers and broadcasts without JSON frames");
        assert_eq!(projects.unwrap()["projects"], json!([]));
        assert_eq!(rejected.as_deref(), Some("bad_request"));
        drop(commands);
    };
    let (result, ()) = tokio::join!(
        connections(Endpoint::Desktop(connector), &mut rx, &mailbox, true),
        observe
    );
    result.unwrap();
    drop(server);
    drop(core);
}

#[tokio::test]
async fn typed_desktop_history_reaches_updates_as_the_same_values() {
    let snapshot: ThreadOpenResult = serde_json::from_value(open_snapshot("A")).unwrap();
    let page = ThreadItemsResult {
        seq: None,
        items: snapshot.items.clone(),
        has_more: true,
    };
    let (incoming_tx, incoming) = queue::unbounded_channel();
    let (outgoing, _requests) = queue::unbounded_channel();
    let (updates, received) = mail::channel();
    let mailbox = Mailbox {
        tx: updates,
        scheduled: Arc::new(AtomicBool::new(false)),
        waker: Waker::new(|| {}),
    };
    let client = Client::new(Socket::Channel { incoming, outgoing }, &mailbox);
    let opened = Reply::Desktop(DesktopReply::Opened(1, Box::new(snapshot.clone())));
    assert_eq!(opened.id(), Some(1));
    assert!(opened.error().is_none());
    assert_eq!(opened.opened_thread().as_deref(), Some("A"));
    client
        .reply(&Command::Open(5, "A".into()), opened)
        .await
        .unwrap();
    let Ok(Update::Opened(5, delivered)) = received.try_recv() else {
        panic!("the typed snapshot becomes the open update");
    };
    assert_eq!(
        serde_json::to_value(delivered.into_snapshot().await).unwrap(),
        serde_json::to_value(&snapshot).unwrap()
    );
    assert_earlier_page(page, &client, &received).await;
    let child = Reply::Desktop(DesktopReply::Opened(3, Box::new(snapshot.clone())));
    client
        .reply(
            &Command::Rpc(9, "threads.open", json!({"threadId":"A"})),
            child,
        )
        .await
        .unwrap();
    let Ok(Update::History(9, HistoryReply::Opened(value))) = received.try_recv() else {
        panic!("a child snapshot should arrive as typed data");
    };
    assert_eq!(
        serde_json::to_value(value).unwrap(),
        serde_json::to_value(&snapshot).unwrap()
    );
    let page = ThreadItemsResult {
        seq: None,
        items: snapshot.items,
        has_more: false,
    };
    client
        .reply(
            &Command::Rpc(10, "threads.items", json!({})),
            Reply::Desktop(DesktopReply::Items(4, page.clone())),
        )
        .await
        .unwrap();
    let Ok(Update::History(10, HistoryReply::Items(value))) = received.try_recv() else {
        panic!("an omitted item should arrive as typed data");
    };
    assert_eq!(value.items, page.items);
    assert_eq!(value.has_more, page.has_more);
    drop(incoming_tx);
}

async fn assert_earlier_page(
    page: arco_proto::rpc::ThreadItemsResult,
    client: &crate::backend::Client<'_>,
    received: &crate::backend::mail::Receiver,
) {
    let earlier = Reply::Desktop(DesktopReply::Items(2, page.clone()));
    assert_eq!(earlier.id(), Some(2));
    assert!(earlier.opened_thread().is_none());
    client
        .reply(&Command::Earlier(5, "A".into(), 1, 7), earlier)
        .await
        .unwrap();
    let Ok(Update::Earlier(5, delivered)) = received.try_recv() else {
        panic!("the typed page becomes the earlier update");
    };
    assert_eq!(
        serde_json::to_value(&delivered).unwrap(),
        serde_json::to_value(&page).unwrap()
    );
}

/// A send the window hands over after the connection dropped, before it has read the
/// disconnect, never goes out on the next connection.
#[tokio::test]
async fn a_send_handed_over_after_a_disconnect_is_not_sent_on_the_next_connection() {
    use std::time::Duration;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (commands, mut rx) = queue::unbounded_channel();
    let during_handshake = commands.downgrade();
    let server = tokio::spawn(async move {
        let mut sends = 0;
        for round in 0..2 {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            for _ in 0..2 {
                let packet = socket.next().await.unwrap().unwrap();
                let request: Value = serde_json::from_str(packet.to_text().unwrap()).unwrap();
                let result = if request["method"] == "app.hello" {
                    if round == 1 {
                        during_handshake
                            .upgrade()
                            .unwrap()
                            .send(Command::Rpc(
                                78,
                                "threads.send",
                                json!({"clientMessageId":"during-hello"}),
                            ))
                            .unwrap();
                    }
                    json!({"version":"fixture","protocolVersion":1,"platform":"windows","hostname":"fixture","homeDir":"C:/fixture","dataDir":"C:/fixture/data","remoteClient":false})
                } else {
                    json!({})
                };
                socket
                    .send(Message::Text(
                        json!({"id":request["id"],"result":result})
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
            }
            if round == 0 {
                socket.send(Message::Close(None)).await.unwrap();
            } else {
                while let Some(Ok(packet)) = socket.next().await {
                    if packet.is_text() {
                        let request: Value =
                            serde_json::from_str(packet.to_text().unwrap()).unwrap();
                        if request["method"] == "threads.send" {
                            sends += 1;
                        }
                    }
                }
            }
        }
        sends
    });
    let (updates, received) = mail::channel();
    let mailbox = Mailbox {
        tx: updates,
        scheduled: Arc::new(AtomicBool::new(false)),
        waker: Waker::new(|| {}),
    };
    let observe = async move {
        let (mut connected, mut rejected) = (0, Vec::new());
        tokio::time::timeout(Duration::from_secs(5), async {
            while connected < 2 {
                for update in received.try_iter() {
                    match update {
                        Update::Connected(_) => connected += 1,
                        Update::Disconnected(_) => {
                            // After the drain at the disconnect, as a window that has not read it.
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            commands
                                .send(Command::Rpc(
                                    77,
                                    "threads.send",
                                    json!({"clientMessageId":"held-receipt"}),
                                ))
                                .unwrap();
                        }
                        Update::Rejected(id, code, _) => {
                            assert_eq!(code, "not_sent");
                            rejected.push(id);
                        }
                        _ => {}
                    }
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        drop(commands);
        rejected
    };
    let url = format!("ws://{address}");
    let (result, rejected) = tokio::join!(
        connections(
            Endpoint::Web(url, json!("fixture-session")),
            &mut rx,
            &mailbox,
            true
        ),
        observe
    );
    result.unwrap();
    assert_eq!(rejected, [77, 78]);
    assert_eq!(server.await.unwrap(), 0);
}

#[cfg(windows)]
#[test]
fn hidden_mailbox_parks_until_work_without_sliding_its_deadline() {
    use std::time::Duration;
    let mut backend = Backend::with_updates([]);
    let (timer, mut schedule) = watch::channel(None);
    backend.resume = Some(timer);
    let now = Instant::now();
    let at = now + Duration::from_millis(250);
    backend.defer_updates(at);
    assert!(!schedule.has_changed().unwrap());
    backend.scheduled.store(true, Ordering::Release);
    assert!(!backend.ready_to_drain(now));
    assert!(!backend.begin_drain(now));
    assert_eq!(*schedule.borrow_and_update(), Some(at));
    assert!(!backend.begin_drain(now + Duration::from_millis(200)));
    assert!(!schedule.has_changed().unwrap());
    assert!(backend.ready_to_drain(at));
    backend.resume_foreground();
    assert!(backend.ready_to_drain(now));
    assert!(schedule.borrow().is_none());
}

#[test]
fn wire_replies_decode_the_original_utf8_range_with_guards_and_nulls() {
    let text = r#"{"extra":"你好","result": {"thread":{"id":"abc"},"incarnation":"once","turnId":null,"pendingActions":[],"answer":"a\"文"} , "id":42}"#;
    let Received::Reply(reply) = WireReply::parse(text.into()).unwrap() else {
        panic!()
    };
    assert_eq!(reply.id(), Some(42));
    assert_eq!(reply.opened_thread().as_deref(), Some("abc"));
    assert_eq!(
        reply.relay_actions().unwrap().incarnation.as_deref(),
        Some("once")
    );
    assert_eq!(reply.result::<Value>().unwrap()["answer"], "a\"文");
    let Received::Reply(reply) = WireReply::parse(r#"{"id":1,"result":null}"#.into()).unwrap()
    else {
        panic!()
    };
    assert!(reply.result::<Value>().unwrap().is_null());
}
