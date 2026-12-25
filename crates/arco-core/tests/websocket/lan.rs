use super::*;

pub(super) async fn exercise_lan(
    addr: SocketAddr,
    desktop: &mut Client,
    home: &Path,
    marker_port: u16,
) {
    let saved = || -> Value {
        serde_json::from_slice(&fs::read(home.join(".arco/state.json")).unwrap()).unwrap()
    };
    let remembered = || saved()["remote"].clone();
    assert_eq!(
        desktop
            .request(
                "remote.set",
                json!({"enabled": true, "lan": true, "tailscaleServe": true})
            )
            .await["error"]["code"],
        "bad_request"
    );
    let status = desktop
        .call("remote.set", json!({"enabled": true, "lan": true}))
        .await;
    assert_eq!(status["enabled"], true);
    assert_eq!(remembered()["lan"], true);
    let origin = status["lanUrl"].as_str().unwrap().to_owned();
    let lan: SocketAddr = origin.trim_start_matches("http://").parse().unwrap();
    assert_ne!(lan, addr);
    let host = lan.to_string();
    let headers = [("Host", host.as_str()), ("Origin", origin.as_str())];
    check_lan_origin(lan, addr, &host, &headers).await;
    let pairing = desktop.call("remote.createPairing", json!({})).await;
    let code = pairing["code"].as_str().unwrap();
    assert_eq!(pairing["url"], format!("{origin}/#pair={code}"));
    let paired = http(
        lan,
        "POST",
        "/api/auth/pair",
        &headers,
        Some(json!({"code": code, "deviceName": "LAN phone"})),
    )
    .await;
    assert_eq!(paired.status, 200);
    let session = paired.body["session"].as_str().unwrap();
    let mut phone = Client::connect(lan, session, &origin).await;
    assert_eq!(phone.call("app.hello", hello()).await["remoteClient"], true);
    let another = phone.call("remote.createPairing", json!({})).await;
    assert!(another["code"].as_str().is_some_and(|new| new != code));
    let side = phone
        .request(
            "threads.sideChat",
            json!({"threadId": "missing", "chatId": 1, "question": "Why?", "follow": true}),
        )
        .await;
    assert_eq!(side["error"]["code"], "busy", "{side}");
    let close = phone
        .request(
            "threads.closeSideChat",
            json!({"threadId": "missing", "chatId": 1}),
        )
        .await;
    assert!(close["error"].is_null(), "{close}");
    assert_eq!(saved()["lanAddress"], "127.0.0.1");

    assert_failed_switch(desktop, &mut phone, marker_port, &origin, &remembered).await;

    disconnect_lan(addr, desktop, phone, session, lan, &saved).await;

    reopen_lan(desktop, session, &remembered).await;
}

async fn check_lan_origin(lan: SocketAddr, addr: SocketAddr, host: &str, headers: &[(&str, &str)]) {
    for spoofed in ["localhost", "127.0.0.1", &addr.to_string(), "[::1]"] {
        let reply = http(lan, "GET", "/api/health", &[("Host", spoofed)], None).await;
        assert_eq!(reply.status, 403, "{spoofed}");
    }

    assert_eq!(
        http(lan, "GET", "/api/health", headers, None).await.status,
        200
    );
    let https = format!("https://{host}");
    assert_eq!(
        http(
            lan,
            "GET",
            "/api/health",
            &[("Host", host), ("Origin", https.as_str())],
            None
        )
        .await
        .status,
        403
    );
    assert_eq!(
        http(
            lan,
            "POST",
            "/api/auth/local",
            headers,
            Some(json!({"token": "unused"}))
        )
        .await
        .status,
        403
    );
}

async fn assert_failed_switch(
    desktop: &mut Client,
    phone: &mut Client,
    marker_port: u16,
    origin: &str,
    remembered: &impl Fn() -> Value,
) {
    let marker = format!("127.0.0.1:{marker_port}");
    let occupied = std::net::TcpListener::bind(&marker).unwrap();
    let occupier = std::thread::spawn(move || {
        let (mut socket, _) = occupied.accept().unwrap();
        socket.write_all(b"http://127.0.0.1:1").unwrap();
    });
    assert_eq!(
        desktop
            .request(
                "remote.set",
                json!({"enabled": true, "tailscaleServe": true})
            )
            .await["error"]["code"],
        "bad_request"
    );
    occupier.join().unwrap();
    let kept = desktop.call("remote.status", json!({})).await;
    assert_eq!(kept["lanUrl"], origin);
    assert!(kept["tailscale"]["serveUrl"].is_null());
    assert_eq!(remembered()["lan"], true);
    assert_eq!(
        phone.call("remote.status", json!({})).await["enabled"],
        true
    );
}

async fn disconnect_lan(
    addr: SocketAddr,
    desktop: &mut Client,
    mut phone: Client,
    session: &str,
    lan: SocketAddr,
    saved: &impl Fn() -> Value,
) {
    let proxy = "https://lan-proxy.example.test";
    let switched = desktop
        .call("remote.set", json!({"enabled": true, "externalUrl": proxy}))
        .await;
    assert!(switched["lanUrl"].is_null());
    assert!(saved()["lanAddress"].is_null());
    phone.wait_closed().await;
    assert!(TcpStream::connect(lan).await.is_err());
    let bearer = format!("Bearer {session}");
    let over_proxy = [
        ("Host", "lan-proxy.example.test"),
        ("Authorization", bearer.as_str()),
    ];
    assert_eq!(
        http(addr, "GET", "/api/auth/session", &over_proxy, None)
            .await
            .status,
        401,
        "A session paired over the local network must not work through HTTPS"
    );
}

async fn reopen_lan(desktop: &mut Client, session: &str, remembered: &impl Fn() -> Value) {
    let reopened = desktop
        .call("remote.set", json!({"enabled": true, "lan": true}))
        .await;
    let origin = reopened["lanUrl"].as_str().unwrap().to_owned();
    let lan: SocketAddr = origin.trim_start_matches("http://").parse().unwrap();
    let mut phone = Client::connect(lan, session, &origin).await;
    assert_eq!(phone.call("app.hello", hello()).await["remoteClient"], true);
    // The phone turns the access off that it uses itself.
    phone
        .send_request("remote.set", json!({"enabled": false}))
        .await;
    phone.wait_closed().await;
    let stopped = desktop.call("remote.status", json!({})).await;
    assert_eq!(stopped["enabled"], false);
    assert!(stopped["lanUrl"].is_null());
    assert!(remembered().is_null());
    assert!(TcpStream::connect(lan).await.is_err());
    let id = stopped["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|device| device["name"] == "LAN phone")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    desktop
        .call("remote.revokeDevice", json!({"deviceId": id}))
        .await;
}

pub(super) async fn socket_error(addr: SocketAddr, origin: &str) -> u16 {
    match connect_async(ws_request(addr, origin)).await.unwrap_err() {
        tokio_tungstenite::tungstenite::Error::Http(response) => response.status().as_u16(),
        error => panic!("Unexpected WebSocket error: {error}"),
    }
}
