use super::*;

pub(super) async fn exercise_external_proxy(
    addr: SocketAddr,
    desktop: &mut Client,
    local_session: &str,
) {
    let origin = "https://proxy.example.test";
    let host = "proxy.example.test";
    let headers = [("Host", host), ("Origin", origin)];
    reject_invalid_origins(desktop).await;
    let previous = desktop.call("remote.createPairing", json!({})).await;
    let status = desktop
        .call(
            "remote.set",
            json!({"enabled": true, "externalUrl": "https://PROXY.example.test:443/"}),
        )
        .await;
    assert_eq!(status["externalUrl"], origin);
    assert!(status["tailscale"]["serveUrl"].is_null());
    assert!(status["pairingExpiresAt"].is_null());
    verify_proxy_isolation(addr, host, origin, &headers, &previous, local_session).await;
    let (device, session) = pair_device(addr, desktop, origin, &headers).await;
    let pending = desktop.call("remote.status", json!({})).await;
    assert_eq!(pending["devices"].as_array().unwrap().len(), 1);
    assert!(pending["pairingExpiresAt"].is_null());
    assert!(pending["devices"][0]["lastSeenAt"].is_null());
    let session = session.as_str();
    let mut remote = Client::connect(addr, session, origin).await;
    let mut params = hello();
    params["devicePlatform"] = json!("ios");
    params["deviceModel"] = json!("iPhone 16 Pro");
    assert_eq!(remote.call("app.hello", params).await["remoteClient"], true);
    let snapshot = desktop.call("remote.status", json!({})).await;
    assert_eq!(snapshot["devices"][0]["platform"], "ios");
    assert_eq!(snapshot["devices"][0]["model"], "iPhone 16 Pro");
    assert_eq!(snapshot["devices"][0]["name"], "Proxy device");
    let status = remote.call("remote.status", json!({})).await;
    assert_eq!(status["devices"].as_array().unwrap().len(), 1);
    assert_eq!(status["devices"][0]["current"], true);
    let connected = status["devices"][0]["lastSeenAt"].as_i64().unwrap();
    assert!(connected >= status["devices"][0]["createdAt"].as_i64().unwrap());
    switch_proxy(addr, desktop, origin, session, connected, remote).await;
    let id = status["devices"][0]["id"].as_str().unwrap();
    desktop
        .call("remote.revokeDevice", json!({"deviceId": id}))
        .await;
    desktop
        .call(
            "remote.set",
            json!({"enabled": true, "externalUrl": origin}),
        )
        .await;
    assert_eq!(
        http(addr, "POST", "/api/auth/pair", &headers, Some(device))
            .await
            .status,
        401
    );
    desktop.call("remote.set", json!({"enabled": false})).await;
}

async fn reject_invalid_origins(desktop: &mut Client) {
    for invalid in [
        "http://proxy.example.test",
        "https://proxy.example.test/subpath",
        "https://proxy.example.test/#fragment",
        "https://proxy.example.test/?query",
        "https://user:password@proxy.example.test",
        "https://localhost.",
        "https://127.1",
        "https://[::ffff:127.0.0.1]",
    ] {
        let params = json!({"enabled": true, "externalUrl": invalid});
        assert_eq!(
            desktop.request("remote.set", params).await["error"]["code"],
            "bad_request",
            "{invalid}"
        );
    }
    assert_eq!(
        desktop.call("remote.status", json!({})).await["tailscale"]["serveUrl"],
        REMOTE_ORIGIN
    );
}

async fn verify_proxy_isolation(
    addr: SocketAddr,
    host: &str,
    origin: &str,
    headers: &[(&str, &str)],
    previous: &Value,
    local_session: &str,
) {
    assert_eq!(socket_error(addr, REMOTE_ORIGIN).await, 403);
    assert_eq!(
        socket_error(addr, "https://proxy.example.test:8443").await,
        403
    );
    assert_eq!(
        http(
            addr,
            "GET",
            "/api/health",
            &[("Host", host), ("Origin", "https://elsewhere.example.test")],
            None
        )
        .await
        .status,
        403
    );
    assert_eq!(
        http(
            addr,
            "POST",
            "/api/auth/pair",
            headers,
            Some(json!({"code": previous["code"], "deviceName": "Old"}))
        )
        .await
        .status,
        401
    );
    assert_eq!(
        http(
            addr,
            "POST",
            "/api/auth/local",
            headers,
            Some(json!({"token": "unused"}))
        )
        .await
        .status,
        403
    );
    let mut wrong = Client::connect(addr, local_session, origin).await;
    assert_eq!(
        wrong.request("app.hello", hello()).await["error"]["code"],
        "unauthorized"
    );
    drop(wrong);
}

async fn pair_device(
    addr: SocketAddr,
    desktop: &mut Client,
    origin: &str,
    headers: &[(&str, &str)],
) -> (Value, String) {
    let pairing = desktop.call("remote.createPairing", json!({})).await;
    let code = pairing["code"].as_str().unwrap();
    assert_eq!(pairing["url"], format!("{origin}/#pair={code}"));
    assert_eq!(
        desktop.call("remote.status", json!({})).await["pairingExpiresAt"],
        pairing["expiresAt"]
    );
    assert_eq!(
        http(
            addr,
            "POST",
            "/api/auth/pair",
            headers,
            Some(json!({"code": code, "deviceName": "Proxy device", "proposedSession": "invalid"})),
        )
        .await
        .status,
        400
    );
    let proposed = format!("{}.{}", "a".repeat(32), "b".repeat(64));
    let device = json!({"code": code, "deviceName": "Proxy device", "proposedSession": proposed});
    let paired = http(
        addr,
        "POST",
        "/api/auth/pair",
        headers,
        Some(device.clone()),
    )
    .await;
    assert_eq!(paired.status, 200);
    assert_eq!(paired.body["session"], proposed);
    let recovered = http(
        addr,
        "POST",
        "/api/auth/pair",
        headers,
        Some(device.clone()),
    )
    .await;
    assert_eq!(recovered.status, 200);
    assert_eq!(recovered.body, paired.body);
    let mut wrong_token = device.clone();
    wrong_token["proposedSession"] = json!(format!("{}.{}", "a".repeat(32), "c".repeat(64)));
    assert_eq!(
        http(addr, "POST", "/api/auth/pair", headers, Some(wrong_token))
            .await
            .status,
        401
    );
    (device, paired.body["session"].as_str().unwrap().to_owned())
}

async fn switch_proxy(
    addr: SocketAddr,
    desktop: &mut Client,
    origin: &str,
    session: &str,
    connected: i64,
    mut remote: Client,
) {
    desktop
        .call(
            "remote.set",
            json!({"enabled": true, "externalUrl": "https://second.example.test:8443"}),
        )
        .await;
    remote.wait_closed().await;
    assert_eq!(socket_error(addr, origin).await, 403);
    let next_tick = UNIX_EPOCH + Duration::from_millis(connected as u64 + 1);
    tokio::time::timeout(Duration::from_secs(5), async {
        while SystemTime::now() < next_tick {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Wall clock did not advance past the first connection");
    let mut remote = Client::connect(addr, session, "https://second.example.test:8443").await;
    assert_eq!(
        remote.call("app.hello", hello()).await["remoteClient"],
        true
    );
    let devices = desktop.call("remote.status", json!({})).await;
    assert_eq!(devices["devices"][0]["model"], "iPhone 16 Pro");
    let reconnected = devices["devices"][0]["lastSeenAt"].as_i64().unwrap();
    assert!(reconnected > connected, "{reconnected} <= {connected}");
    desktop.call("remote.set", json!({"enabled": false})).await;
    remote.wait_closed().await;
    assert_eq!(
        socket_error(addr, "https://second.example.test:8443").await,
        403
    );
}
