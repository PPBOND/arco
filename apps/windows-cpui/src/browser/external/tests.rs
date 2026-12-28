use super::*;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Notify,
    time::{timeout, timeout_at},
};
use tokio_tungstenite::tungstenite::Message;

#[test]
fn external_pages_exclude_private_urls_and_previews() {
    assert_eq!(
        page_url("http://localhost:3000").unwrap(),
        "http://localhost:3000/"
    );
    for input in [
        "file:///D:/test.html",
        "https://name:pass@example.org",
        "https://arco-preview.abc.localhost/",
        "http://ARCO-PREVIEW.abc.localhost",
        "http://localhost/#token=test",
        "http://localhost/?code=SKU",
        "https://example.org/?%61ccess_token=test",
        "--user-data-dir=D:/test",
    ] {
        assert!(page_url(input).is_err(), "{input}");
    }
}

#[test]
fn external_completion_requires_the_window_worker_to_finish() {
    let (target, finish) = External::test_window();
    assert!(target.error().is_some());
    target.reset();
    assert!(!target.finished());
    let before = External::completion_revision();
    finish();
    assert!(External::completion_revision() > before);
    assert!(target.finished());
}

#[test]
fn external_shutdown_waits_for_delayed_profile_removal() {
    use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt, sync::mpsc};

    let profile = tempfile::tempdir().unwrap();
    let path = profile.path().to_owned();
    let held = OpenOptions::new()
        .create_new(true)
        .write(true)
        .share_mode(0)
        .open(path.join("held"))
        .unwrap();
    let (started, cleaning) = mpsc::channel();
    let (wake, finished) = mpsc::channel();
    let target = External::spawn(
        BrowserKind::Chrome,
        Waker::new(move || wake.send(()).unwrap()),
        move |_, _, cancelled| {
            assert!(cancelled.blocking_recv().is_err());
            started.send(()).unwrap();
            launch::remove_profile(profile)
        },
    )
    .unwrap();
    let mut app = crate::Conversation::default();
    let browser = app.reveal_browser();
    browser.add(None);
    browser.tabs[0].external = Some(target);
    app.request_shutdown();
    cleaning.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(!app.poll_shutdown());
    assert!(matches!(app.shutdown, crate::Shutdown::FinalDrafts(_)));
    assert_eq!(
        finished.recv_timeout(Duration::from_millis(50)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    assert!(!app.poll_shutdown(), "quit before the profile was removed");
    assert!(path.is_dir());
    drop(held);
    finished.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(!path.try_exists().unwrap());
    assert!(app.poll_shutdown());
}

#[test]
fn external_port_file_only_names_a_browser_on_loopback() {
    let path = "/devtools/browser/6c7d2e29-cd9b-42fe-9e75-5de935a748c3";
    assert_eq!(
        launch::endpoint(&format!("51600\r\n{path}")),
        Some((51600, path))
    );
    for data in [
        format!("0\n{path}"),
        format!("localhost:1234\n{path}"),
        format!("1234\n{path}?extra"),
        format!("1234\n{path}\nextra"),
        format!("1234\n{}", path.replace("/browser/", "/page/")),
    ] {
        assert!(launch::endpoint(&data).is_none());
    }
}

#[test]
fn external_operations_cannot_select_a_context_or_debug_endpoint() {
    for (method, params) in [
        ("Target.attachToTarget", json!({})),
        ("Page.navigate", json!({})),
        ("Runtime.enable", json!({})),
        ("Network.enable", json!({"maxPostDataSize":1})),
        (
            "Runtime.evaluate",
            json!({"expression":"1","returnByValue":true,"contextId":1}),
        ),
        (
            "Emulation.setTouchEmulationEnabled",
            json!({"enabled":true,"sessionId":"other"}),
        ),
    ] {
        assert!(!cdp::allowed(method, &params));
    }
    assert!(cdp::allowed("Network.disable", &json!({})));
    assert!(cdp::allowed(
        "Emulation.setTouchEmulationEnabled",
        &json!({"enabled":true})
    ));
}

async fn request(target: &External, method: &'static str, params: Value) -> Result<Value, String> {
    let (send, reply) = oneshot::channel();
    assert!(target.call(method, params, move |result| {
        let _ = send.send(result);
    }));
    timeout(Duration::from_secs(10), reply)
        .await
        .unwrap()
        .unwrap()
}

async fn round_trip(kind: BrowserKind) {
    use crate::browser::cdp::Domain;
    async fn counts(target: &External, domain: Domain) -> Value {
        let (send, reply) = oneshot::channel();
        assert!(target.monitor(domain, None, send));
        let value = timeout(Duration::from_secs(5), reply)
            .await
            .unwrap()
            .unwrap();
        serde_json::from_str(&value).unwrap()
    }
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let resume = Arc::new(Notify::new());
    let restore = resume.clone();
    let server = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let restore = restore.clone();
            tokio::spawn(async move {
                let mut buf = [0; 4096];
                if socket.read(&mut buf).await.is_ok_and(|n| n > 0) {
                    if buf.starts_with(b"GET /resume ") {
                        restore.notified().await;
                    }
                    let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<!doctype html><title>Arco fixture</title><input>").await;
                }
            });
        }
    });
    let wake = Arc::new(Notify::new());
    let ready = wake.clone();
    let mut target = External::launch(kind, &url, Waker::new(move || ready.notify_one())).unwrap();
    let worker = target.worker.take().unwrap();
    let epoch = target.epoch();
    let wait_for = |expected: String| {
        let target = &target;
        let wake = &wake;
        async move {
            timeout(Duration::from_secs(25), async {
                while target.url().as_ref() != Some(&expected) {
                    assert!(!target.finished(), "{:?}", target.error());
                    wake.notified().await;
                }
            })
            .await
            .unwrap();
        }
    };
    wait_for(url.clone()).await;
    let generation = epoch.load(Ordering::Acquire);
    let result = request(
        &target,
        "Runtime.evaluate",
        json!({"expression":"document.title", "returnByValue":true}),
    )
    .await
    .unwrap();
    assert_eq!(result["result"]["value"], "Arco fixture");
    assert!(result.get("id").is_none());
    assert_eq!(counts(&target, Domain::Network).await["enabled"], true);
    assert_eq!(counts(&target, Domain::Console).await["enabled"], true);
    let response = request(
        &target,
        "Runtime.evaluate",
        json!({
            "expression":"console.warn('fixture only'); fetch('/test').then(r => r.status)",
            "awaitPromise":true, "returnByValue":true
        }),
    )
    .await
    .unwrap();
    assert_eq!(response["result"]["value"], 200);
    let traffic = counts(&target, Domain::Network).await;
    assert!(
        traffic["recent"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["status"] == 200)
    );
    let console = counts(&target, Domain::Console).await;
    assert!(console["warnings"].as_u64().unwrap() > 0);
    assert!(!console.to_string().contains("fixture only"));
    target.reset();
    assert_eq!(counts(&target, Domain::Console).await["total"], 0);
    let stale = request(&target, "Runtime.evaluate", json!({
        "expression":"new Promise(done => { history.pushState({}, '', '#next'); setTimeout(() => done(1), 100); })",
        "awaitPromise":true, "returnByValue":true
    })).await;
    assert!(stale.is_err());
    wait_for(format!("{url}#next")).await;
    assert!(epoch.load(Ordering::Acquire) > generation);
    let generation = epoch.load(Ordering::Acquire);
    let stale = request(&target, "Runtime.evaluate", json!({
        "expression":"document.querySelector('input').value = 'draft'; history.pushState({}, '', '?code=SKU'); fetch('/resume').then(() => history.replaceState({}, '', '/#restored'))",
        "awaitPromise":true, "returnByValue":true
    })).await;
    assert!(stale.is_err());
    timeout(Duration::from_secs(5), async {
        while target.error().is_none() {
            wake.notified().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(target.error(), Some(message(INVALID)));
    assert!(epoch.load(Ordering::Acquire) > generation);
    assert!(!target.finished());
    assert!(target.url().is_none());
    assert!(!target.call("Network.enable", json!({}), |_| panic!("unpairable page")));
    resume.notify_one();
    wait_for(format!("{url}#restored")).await;
    assert_eq!(target.error(), None);
    let restored = request(
        &target,
        "Runtime.evaluate",
        json!({
            "expression":"document.querySelector('input').value", "returnByValue":true
        }),
    )
    .await
    .unwrap();
    assert_eq!(restored["result"]["value"], "draft");
    // Exercise the same lifetime boundary as closing Arco to the tray. The temporary
    // browser must still own the same document when Arco is shown again.
    let mut app = crate::Conversation::default();
    let browser = app.reveal_browser();
    browser.add(None);
    browser.tabs[0].external = Some(target);
    browser.used();
    app.park_browsers_for_tray();
    assert!(app.has_external_window());
    let target = app.browser.as_ref().unwrap().tabs[0]
        .external
        .as_ref()
        .unwrap();
    let kept = request(
        target,
        "Runtime.evaluate",
        json!({
            "expression":"document.querySelector('input').value", "returnByValue":true
        }),
    )
    .await
    .unwrap();
    assert_eq!(kept["result"]["value"], "draft");
    let before_close = epoch.load(Ordering::Acquire);
    app.close_browser();
    assert!(epoch.load(Ordering::Acquire) > before_close);
    assert!(
        worker.join().unwrap(),
        "browser exit or profile removal failed"
    );
    server.abort();
}

#[tokio::test]
#[ignore = "opens a visible temporary Chrome window on Windows"]
async fn external_chrome_round_trip_and_close() {
    round_trip(BrowserKind::Chrome).await;
}

#[tokio::test]
#[ignore = "opens a visible temporary Edge window on Windows"]
async fn external_edge_round_trip_and_close() {
    round_trip(BrowserKind::Edge).await;
}

async fn loopback(state: &Shared) -> (cdp::Session<'_>, cdp::Socket) {
    use tokio_tungstenite::tungstenite::protocol::Role;

    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let (client, server) = tokio::join!(
        TcpStream::connect(listener.local_addr().unwrap()),
        listener.accept()
    );
    let socket = cdp::Socket::from_raw_socket(client.unwrap(), Role::Client, None).await;
    let peer = cdp::Socket::from_raw_socket(server.unwrap().0, Role::Server, None).await;
    state.ready("https://fixture.invalid/".into());
    (cdp::test_page(socket, state), peer)
}

async fn next_command(peer: &mut cdp::Socket) -> Value {
    let packet = peer.next().await.unwrap().unwrap();
    serde_json::from_str(packet.to_text().unwrap()).unwrap()
}

#[tokio::test]
async fn external_failed_initial_navigation_recovers_on_manual_reload_without_replay() {
    let (mut target, _) = External::test_window();
    let (sender, queue) = mpsc::channel(2);
    target.sender = sender;
    let wake = Arc::new(Notify::new());
    let ready = wake.clone();
    target.shared = Arc::new(Shared::new(Waker::new(move || ready.notify_one())));
    let (session, mut peer) = loopback(&target.shared).await;
    let url = target.url().unwrap();
    let check = async {
        assert_eq!(next_command(&mut peer).await["method"], "Page.navigate");
        let (send, stale) = oneshot::channel();
        assert!(target.call("Network.enable", json!({}), move |r| send.send(r).unwrap()));
        peer.send(Message::text(
            r#"{"id":1,"result":{"errorText":"net::ERR_INTERNET_DISCONNECTED"}}"#,
        ))
        .await
        .unwrap();
        assert_eq!(stale.await.unwrap().unwrap_err(), CHANGED);
        assert_eq!(target.error(), Some(message(LOAD_FAILED)));
        assert!(target.url().is_none());
        assert!(!target.call("Network.enable", json!({}), |_| panic!("failed document")));

        for (method, params) in [
            ("Runtime.executionContextsCleared", json!({})),
            ("Page.frameStartedLoading", json!({"frameId":"root"})),
            (
                "Page.frameNavigated",
                json!({"frame":{"id":"root","url":url}}),
            ),
            (
                "Runtime.executionContextCreated",
                json!({"context":{
                    "uniqueId":"reloaded","auxData":{"frameId":"root","isDefault":true}
                }}),
            ),
            (
                "Runtime.executionContextCreated",
                json!({"context":{
                    "name":"ArcoVisibility","id":7,"auxData":{"frameId":"root","isDefault":false}
                }}),
            ),
            (
                "Runtime.bindingCalled",
                json!({"name":"arcoVisibility","executionContextId":7,"payload":"visible"}),
            ),
            ("Page.frameStoppedLoading", json!({"frameId":"root"})),
        ] {
            peer.send(Message::text(
                json!({"method":method,"params":params}).to_string(),
            ))
            .await
            .unwrap();
        }
        while target.url().is_none() {
            wake.notified().await;
        }
        assert_eq!(target.url().as_ref(), Some(&url));
        assert_eq!(target.error(), None);
        let (send, reply) = oneshot::channel();
        assert!(target.call(
            "Runtime.evaluate",
            json!({"expression":"1","returnByValue":true}),
            move |r| send.send(r).unwrap()
        ));
        let command = next_command(&mut peer).await;
        assert_eq!(command["id"], 2);
        assert_eq!(command["method"], "Runtime.evaluate");
        assert_eq!(command["params"]["uniqueContextId"], "reloaded");
        peer.send(Message::text(r#"{"id":2,"result":{}}"#))
            .await
            .unwrap();
        reply.await.unwrap().unwrap();
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    tokio::select! {
        _ = session.serve(&url, deadline, queue) => panic!("navigation ended the window"),
        result = timeout_at(deadline, check) => result.unwrap(),
    }
}

#[tokio::test]
async fn external_network_rejection_keeps_console_and_control() {
    use crate::browser::cdp::Domain;

    let (mut target, _) = External::test_window();
    let (sender, queue) = mpsc::channel(2);
    target.sender = sender;
    let (session, mut peer) = loopback(&target.shared).await;
    let url = target.url().unwrap();
    let check = async {
        assert_eq!(next_command(&mut peer).await["method"], "Page.navigate");
        peer.send(Message::text(r#"{"id":1,"result":{}}"#))
            .await
            .unwrap();
        let (send, _) = oneshot::channel();
        assert!(target.monitor(Domain::Console, None, send));
        let (send, reply) = oneshot::channel();
        assert!(target.monitor(Domain::Network, None, send));
        assert_eq!(next_command(&mut peer).await["method"], "Network.enable");
        peer.send(Message::text(r#"{"method":"Runtime.consoleAPICalled","params":{"type":"warning","timestamp":4000000000000}}"#)).await.unwrap();
        peer.send(Message::text(r#"{"id":2,"error":{"code":-32601}}"#))
            .await
            .unwrap();
        assert!(reply.await.unwrap().contains("unavailable"));
        let (send, reply) = oneshot::channel();
        assert!(target.monitor(Domain::Console, None, send));
        let counts: Value = serde_json::from_str(&reply.await.unwrap()).unwrap();
        assert_eq!(counts["warnings"], 1);
        let (send, _) = oneshot::channel();
        assert!(target.monitor(Domain::Network, None, send));
        assert_eq!(next_command(&mut peer).await["method"], "Network.enable");
        drop(peer);
        target.sender.closed().await;
        assert_eq!(target.error(), Some(message(DISCONNECTED)));
        assert!(!target.finished());
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    tokio::select! {
        _ = session.serve(&url, deadline, queue) => panic!("disconnect ended the window"),
        result = timeout_at(deadline, check) => result.unwrap(),
    }
}

#[tokio::test]
async fn external_command_and_cleanup_timeouts_keep_window_without_replay() {
    for cleanup in [false, true] {
        let (mut target, _) = External::test_window();
        let (sender, queue) = mpsc::channel(2);
        target.sender = sender;
        let (session, mut peer) = loopback(&target.shared).await;
        let url = target.url().unwrap();
        let generation = target.observed.get();
        let check = async {
            assert_eq!(next_command(&mut peer).await["method"], "Page.navigate");
            peer.send(Message::text(r#"{"id":1,"result":{}}"#))
                .await
                .unwrap();
            if cleanup {
                let (send, reply) = oneshot::channel();
                assert!(target.call("Network.enable", json!({}), move |r| send.send(r).unwrap()));
                assert_eq!(next_command(&mut peer).await["method"], "Network.enable");
                peer.send(Message::text(r#"{"id":2,"result":{}}"#))
                    .await
                    .unwrap();
                reply.await.unwrap().unwrap();
                target.reset();
                assert_eq!(next_command(&mut peer).await["method"], "Network.disable");
            } else {
                let (send, reply) = oneshot::channel();
                let call = Call {
                    generation,
                    ownership: target.shared.ownership.load(Ordering::Acquire),
                    deadline: Instant::now() + Duration::from_millis(500),
                    method: "Runtime.evaluate",
                    params: json!({"expression":"1","returnByValue":true}),
                    reply: Some(Box::new(move |r| send.send(r).unwrap())),
                };
                assert!(target.sender.try_send(call).is_ok());
                assert_eq!(next_command(&mut peer).await["method"], "Runtime.evaluate");
                let (send, queued) = oneshot::channel();
                assert!(target.call("Network.enable", json!({}), move |r| send.send(r).unwrap()));
                assert_eq!(reply.await.unwrap().unwrap_err(), TIMED_OUT.1);
                assert_eq!(queued.await.unwrap().unwrap_err(), CHANGED);
            }
            assert!(!matches!(peer.next().await, Some(Ok(Message::Text(_)))));
            assert_eq!(target.error(), Some(message(TIMED_OUT)));
            assert!(!target.finished());
            assert!(target.epoch().load(Ordering::Acquire) > generation);
            assert!(target.url().is_none());
            assert!(!target.call("Network.enable", json!({}), |_| panic!("control ended")));
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        tokio::select! {
            _ = session.serve(&url, deadline, queue) => panic!("timeout ended the window"),
            result = timeout_at(deadline, check) => result.unwrap(),
        }
    }
}
