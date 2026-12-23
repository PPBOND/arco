use super::*;

const HEADERS: [(&str, &str); 2] = [("Host", REMOTE_HOST), ("Origin", REMOTE_ORIGIN)];

pub(super) async fn exercise(
    addr: SocketAddr,
    first: &mut Client,
    second: &mut Client,
    session: &str,
    path: &Path,
    cwd: &Path,
    marker_port: u16,
) -> (String, String) {
    let (before, settings) = enable_remote(addr, first, session).await;
    let (paired_session, pair) = pair_test_device(addr, first, path).await;
    let mut remote = Client::connect(addr, &paired_session, REMOTE_ORIGIN).await;
    let devices = verify_preferences(first, second, &mut remote).await;
    access::restricted_methods(&settings, path, cwd, &mut remote).await;
    access::sign_ins_stay_on_the_computer(first, &mut remote).await;
    access::chosen_projects(path, first, &mut remote).await;
    verify_workspace(cwd, &mut remote, first).await;
    access::revoke_device(
        first,
        devices,
        &mut remote,
        addr,
        &paired_session,
        &HEADERS,
        &pair,
    )
    .await;
    let other_peer = [HEADERS[0], HEADERS[1], ("X-Forwarded-For", "100.64.0.5")];
    assert_eq!(
        http(addr, "POST", "/api/auth/pair", &other_peer, Some(pair))
            .await
            .status,
        401
    );
    let (replacement_session, interrupted_code) =
        interrupt_serve(addr, first, second, path, marker_port).await;
    restore_serve(
        first,
        addr,
        &settings,
        &replacement_session,
        &interrupted_code,
    )
    .await;
    let marker = check_occupied_port(first, marker_port, before, settings).await;
    (replacement_session, marker)
}

async fn enable_remote(addr: SocketAddr, first: &mut Client, session: &str) -> (Value, Value) {
    assert_eq!(
        http(addr, "GET", "/api/health", &HEADERS, None)
            .await
            .status,
        403
    );
    let before = first.call("remote.status", json!({})).await;
    assert_eq!(before["enabled"], false);
    assert_eq!(before["tailscale"]["running"], true);
    assert_eq!(before["tailscale"]["httpsReady"], true);
    let settings = json!({"enabled": true, "tailscaleServe": true});
    let enabled = first.call("remote.set", settings.clone()).await;
    assert_eq!(enabled["tailscale"]["serveUrl"], REMOTE_ORIGIN);
    assert_eq!(
        http(addr, "GET", "/api/health", &HEADERS, None)
            .await
            .status,
        200
    );
    assert_eq!(
        http(
            addr,
            "GET",
            "/api/health",
            &[
                ("Host", REMOTE_HOST),
                ("Origin", "http://arco.example.test:8443")
            ],
            None
        )
        .await
        .status,
        403
    );
    let mut wrong_host = Client::connect(addr, session, REMOTE_ORIGIN).await;
    assert_eq!(
        wrong_host.request("app.hello", hello()).await["error"]["code"],
        "unauthorized"
    );
    (before, settings)
}

async fn pair_test_device(addr: SocketAddr, first: &mut Client, path: &Path) -> (String, Value) {
    let pairing = first.call("remote.createPairing", json!({})).await;
    assert_eq!(
        pairing["url"],
        format!(
            "{REMOTE_ORIGIN}/#pair={}",
            pairing["code"].as_str().unwrap()
        )
    );
    let pair = json!({"code": pairing["code"], "deviceName": "Test device"});
    let paired = http(addr, "POST", "/api/auth/pair", &HEADERS, Some(pair.clone())).await;
    assert_eq!(paired.status, 200);
    let paired_session = paired.body["session"].as_str().unwrap();
    let token = paired_session.split_once('.').unwrap().1;
    let persisted = fs::read_to_string(path.join(".arco/state.json")).unwrap();
    assert!(!persisted.contains(token));
    assert!(persisted.contains("sha256:"));
    assert_eq!(
        http(addr, "POST", "/api/auth/pair", &HEADERS, Some(pair.clone()))
            .await
            .status,
        401
    );
    (paired_session.to_owned(), pair)
}

async fn verify_preferences(first: &mut Client, second: &mut Client, remote: &mut Client) -> Value {
    assert_eq!(
        remote.call("app.hello", hello()).await["remoteClient"],
        true
    );
    let local_settings = first.call("settings.get", json!({})).await;
    let remote_settings = remote.call("settings.get", json!({})).await;
    assert_eq!(
        local_settings["agents"]["fake"]["env"]["CUSTOM"],
        "local-value"
    );
    assert_eq!(remote_settings["agents"]["fake"]["env"]["CUSTOM"], "***");
    assert_eq!(
        remote_settings["customAcpAgents"][0]["env"]["CUSTOM"],
        "***"
    );
    assert_eq!(
        remote_settings["agents"]["fake"]["extraArgs"],
        json!(["--fixture"])
    );
    first
        .call("prefs.set", json!({"prefs": {"theme": "dark"}}))
        .await;
    assert!(remote.call("prefs.get", json!({})).await["prefs"].is_null());
    remote
        .call("prefs.set", json!({"prefs": {"theme": "light"}}))
        .await;
    assert_eq!(
        second.call("prefs.get", json!({})).await["prefs"]["theme"],
        "dark"
    );
    let devices = remote.call("remote.status", json!({})).await;
    assert_eq!(devices["devices"][0]["current"], true);
    assert_eq!(
        remote.call("threads.list", json!({})).await["threads"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    devices
}

async fn verify_workspace(cwd: &Path, remote: &mut Client, first: &mut Client) {
    let file = remote
        .call("workspace.readFile", json!({"cwd": cwd, "path": "file.rs"}))
        .await;
    let mut legacy = file.clone();
    legacy.as_object_mut().unwrap().remove("review");
    assert_eq!(
        legacy,
        json!({"path": "file.rs", "resolvedPath": "file.rs", "sizeBytes": 8,
            "content": {"kind": "text", "text": "sentinel", "language": "rust", "truncated": false}})
    );
    assert_eq!(file["review"]["lastLine"], 1);
    let folder = remote
        .call("workspace.listFiles", json!({"cwd": cwd, "path": ""}))
        .await;
    assert!(
        folder
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["path"] == "file.rs")
    );
    assert_eq!(
        remote
            .request("workspace.listFiles", json!({"cwd": cwd, "path": ".."}))
            .await["error"]["code"],
        "bad_request"
    );
    workspace::repository_paths(cwd, remote).await;
    workspace::review_snapshots(cwd, &file, remote, first).await;
}

async fn interrupt_serve(
    addr: SocketAddr,
    first: &mut Client,
    second: &mut Client,
    path: &Path,
    marker_port: u16,
) -> (String, Value) {
    let replacement = first.call("remote.createPairing", json!({})).await;
    let replacement_device = http(
        addr,
        "POST",
        "/api/auth/pair",
        &HEADERS,
        Some(json!({"code": replacement["code"], "deviceName": "Replacement"})),
    )
    .await;
    assert_eq!(replacement_device.status, 200);
    let replacement_session = replacement_device.body["session"].as_str().unwrap();
    let replacement_id = replacement_session.split_once('.').unwrap().0;
    let mut replacement_client = Client::connect(addr, replacement_session, REMOTE_ORIGIN).await;
    replacement_client.call("app.hello", hello()).await;
    let interrupted_code = first.call("remote.createPairing", json!({})).await;
    let stop_serve = path.join(".arco/stop-serve-fixture");
    fs::write(&stop_serve, []).unwrap();
    drop(
        TcpStream::connect(("127.0.0.1", marker_port))
            .await
            .unwrap(),
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        while stop_serve.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the fake Serve process receives the stop signal");
    replacement_client.wait_closed().await;
    let disabled = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let event = second.recv().await;
            let status = &event["data"]["status"];
            if event["event"] == "remote.updated" && status["enabled"] == false {
                break status.clone();
            }
        }
    })
    .await
    .expect("desktop receives remote status after the Serve process exits");
    assert!(disabled["tailscale"]["serveUrl"].is_null());
    assert_eq!(disabled["devices"][0]["id"], replacement_id);
    assert_eq!(socket_error(addr, REMOTE_ORIGIN).await, 403);
    (replacement_session.to_owned(), interrupted_code)
}

async fn restore_serve(
    first: &mut Client,
    addr: SocketAddr,
    settings: &Value,
    replacement_session: &str,
    interrupted_code: &Value,
) {
    let replacement_id = replacement_session.split_once('.').unwrap().0;
    let restarted = first.call("remote.set", settings.clone()).await;
    assert!(restarted["pairingExpiresAt"].is_null());
    assert_eq!(
        http(
            addr,
            "POST",
            "/api/auth/pair",
            &HEADERS,
            Some(json!({
                "code": interrupted_code["code"], "deviceName": "Interrupted"
            }))
        )
        .await
        .status,
        401
    );
    let mut replacement_client = Client::connect(addr, replacement_session, REMOTE_ORIGIN).await;
    assert_eq!(
        replacement_client.call("app.hello", hello()).await["remoteClient"],
        true
    );
    let status = replacement_client
        .call("remote.revokeDevice", json!({"deviceId": replacement_id}))
        .await;
    assert_eq!(status["devices"], json!([]));
    let close = tokio::time::timeout(Duration::from_secs(2), replacement_client.socket.next())
        .await
        .unwrap();
    assert!(matches!(close, Some(Ok(Message::Close(_)))));
}

async fn check_occupied_port(
    first: &mut Client,
    marker_port: u16,
    before: Value,
    settings: Value,
) -> String {
    let disabled = first
        .call(
            "remote.set",
            json!({"enabled": false, "tailscaleServe": true}),
        )
        .await;
    assert_eq!(disabled, before);
    let marker = format!("127.0.0.1:{marker_port}");
    assert!(std::net::TcpStream::connect(&marker).is_err());
    let occupied = std::net::TcpListener::bind(&marker).unwrap();
    let occupier = std::thread::spawn(move || {
        let (mut socket, _) = occupied.accept().unwrap();
        socket.write_all(b"http://127.0.0.1:1").unwrap();
    });
    assert_eq!(
        first.request("remote.set", settings.clone()).await["error"]["code"],
        "bad_request"
    );
    occupier.join().unwrap();
    assert_eq!(first.call("remote.status", json!({})).await, before);
    first.call("remote.set", settings).await;
    marker
}
