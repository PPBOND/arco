use super::*;
use crate::server::Server;
use arco_relay_channel::{Target, generate_key};
use serde_json::{Value, json};

async fn fixture() -> Result<(tempfile::TempDir, Server, Arc<()>, Target)> {
    let dir = tempfile::tempdir()?;
    let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into())?;
    let registry = crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new())?;
    let server = Server::bind(crate::Core::new(home, registry), Some(0)).await?;
    let state = &server.state;
    let relay = &state.auth.relay;
    relay.configure(
        state,
        ConfigureRelayParams {
            profile_id: "fixture".into(),
            origin: "https://relay.example".into(),
            slot: random::<16>()?,
            secret: random::<32>()?,
        },
    )?;
    relay.activate(state, Some("fixture"))?;
    let (generation, target) = {
        let mut guard = relay.active.lock().unwrap();
        let active = guard.as_mut().unwrap();
        active.online = true;
        active.registration_ms = Some(68);
        (active.generation.clone(), active.profile.target.clone())
    };
    Ok((dir, server, generation, target))
}
fn invite(state: &HttpState) -> Result<Invitation> {
    Invitation::parse(
        &state
            .auth
            .relay
            .invite(
                state,
                RelayProfile {
                    profile_id: "fixture".into(),
                },
            )?
            .url,
    )
}

async fn call(link: &mut Connection, id: u64, method: &str, params: Value) -> Result<Value> {
    link.send(&json!({"id":id,"method":method,"params":params}).to_string())
        .await?;
    loop {
        let value: Value =
            serde_json::from_str(&timeout(Duration::from_secs(3), link.recv()).await??)?;
        if value["id"] == id {
            return Ok(value);
        }
    }
}

#[tokio::test]
async fn relay_saved_settings_and_rotation_preserve_identity() -> Result<()> {
    let (dir, server, generation, target) = fixture().await?;
    let state = &server.state;
    let relay = &state.auth.relay;
    let local = auth::Client::Local {
        token_hash: String::new(),
    };
    let profile = Profile::load(state.core.home.root(), "fixture")?;
    let mut params = ConfigureRelayParams {
        profile_id: profile.id.clone(),
        origin: profile.target.origin.clone(),
        slot: profile.slot.clone(),
        secret: profile.secret.clone(),
    };
    // The active registration already owns this slot. Do not open another socket.
    relay.check(params.clone()).await?;
    relay.configure(state, params.clone())?;
    assert!(Arc::ptr_eq(
        &relay.active.lock().unwrap().as_ref().unwrap().generation,
        &generation
    ));
    let mut invalid = params.clone();
    invalid.secret.clear();
    assert!(relay.check(invalid.clone()).await.is_err());
    assert!(relay.configure(state, invalid).is_err());
    assert!(auth::status(state, Some(&local)).relay_online);
    assert_eq!(
        auth::status(state, Some(&local)).relay_registration_ms,
        Some(68)
    );
    assert_eq!(auth::status(state, None).relay_registration_ms, None);
    assert!(Profile::load(state.core.home.root(), "fixture")?.secret == params.secret);
    params.slot = random::<16>()?;
    params.secret = random::<32>()?;
    relay.configure(state, params.clone())?;
    assert_eq!(
        auth::status(state, Some(&local)).relay_registration_ms,
        None
    );
    let updated = Profile::load(state.core.home.root(), "fixture")?;
    assert!(updated.target == target && updated.key == profile.key);
    assert!(updated.slot == params.slot && updated.secret == params.secret);
    for request in [
        json!({"enabled":true,"relayProfileId":"fixture"}),
        json!({"enabled":false}),
    ] {
        state
            .auth
            .change(state, serde_json::from_value(request)?)
            .await?;
    }
    drop(server);
    let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into())?;
    let registry = crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new())?;
    let server = Server::bind(crate::Core::new(home, registry), Some(0)).await?;
    let state = &server.state;
    let status = auth::status(state, Some(&local));
    assert!(!status.enabled && status.relay_profile_id.is_none());
    assert_eq!(status.relay_saved_id.as_deref(), Some("fixture"));
    assert_eq!(status.relay_origin, Some(target.origin));
    let json = serde_json::to_string(&status)?;
    assert!(!json.contains(&updated.secret) && !json.contains(&updated.slot));
    assert!(auth::status(state, None).relay_origin.is_none());
    Ok(())
}

#[tokio::test]
async fn configured_relay_resumes_at_each_launch_until_stopped() -> Result<()> {
    let (dir, mut server, _, _) = fixture().await?;
    let state = &server.state;
    assert!(!state.core.home.settings().remote_resume);
    assert_eq!(state.core.home.settings().relay_resume, None);
    state
        .auth
        .change(
            state,
            serde_json::from_value(json!({"enabled":true,"relayProfileId":"fixture"}))?,
        )
        .await?;

    let launch = async || -> Result<Server> {
        let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into())?;
        let registry =
            crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new())?;
        let server = Server::bind(crate::Core::new(home, registry), Some(0)).await?;
        assert!(!server.state.core.home.settings().remote_resume);
        assert_eq!(server.state.core.home.settings().relay_resume, Some(true));
        server.state.auth.resume(&server.state).await;
        Ok(server)
    };
    for _ in 0..2 {
        drop(server);
        server = launch().await?;
        assert!(server.state.auth.relay.active());
    }

    let state = &server.state;
    state
        .auth
        .change(state, serde_json::from_value(json!({"enabled":false}))?)
        .await?;
    drop(server);
    let server = launch().await?;
    assert!(!server.state.auth.relay.active());
    Ok(())
}

#[tokio::test]
async fn serving_a_reopened_home_contacts_the_relay_without_a_client() -> Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let (dir, server, _, _) = fixture().await?;
    let state = &server.state;
    state.auth.relay.configure(
        state,
        ConfigureRelayParams {
            profile_id: "loopback".into(),
            origin: format!("https://{}", listener.local_addr()?),
            slot: random::<16>()?,
            secret: random::<32>()?,
        },
    )?;
    state
        .auth
        .change(
            state,
            serde_json::from_value(json!({"enabled":true,"relayProfileId":"loopback"}))?,
        )
        .await?;
    drop(server);
    let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into())?;
    let registry = crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new())?;
    let server = Server::bind(crate::Core::new(home, registry), Some(0)).await?;
    // Only the real startup task can initiate this connection.
    let (stop, shutdown) = tokio::sync::oneshot::channel();
    let serving = tokio::spawn(server.serve(async {
        let _ = shutdown.await;
    }));
    let attempted = timeout(Duration::from_secs(10), listener.accept()).await;
    let _ = stop.send(());
    serving.await??;
    attempted??;
    Ok(())
}

#[tokio::test]
async fn explicit_relay_opt_out_survives_connect_and_global_resume() -> Result<()> {
    let (dir, server, _, _) = fixture().await?;
    let state = &server.state;
    state
        .core
        .update_settings(arco_proto::rpc::SettingsUpdateParams {
            patch: json!({"remoteResume":true, "relayResume":false}),
        })
        .await?;
    state
        .auth
        .change(
            state,
            serde_json::from_value(json!({"enabled":true,"relayProfileId":"fixture"}))?,
        )
        .await?;
    drop(server);
    let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into())?;
    let registry = crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new())?;
    let server = Server::bind(crate::Core::new(home, registry), Some(0)).await?;
    server.state.auth.resume(&server.state).await;
    assert!(!server.state.auth.relay.active());
    Ok(())
}

#[tokio::test]
async fn relay_pair_recover_authorize_and_revoke() -> Result<()> {
    paired_session(Scenario::Normal).await
}

#[tokio::test]
#[ignore = "mixed-load RPC timing with a deliberately slow reader"]
async fn measure_relay_control_during_large_reply() -> Result<()> {
    paired_session(Scenario::Measure).await
}

#[tokio::test]
async fn relay_hello_rejects_local_credentials_before_dispatch() -> Result<()> {
    paired_session(Scenario::LocalCredential).await
}

#[tokio::test]
async fn short_control_error_passes_an_in_progress_reply() -> Result<()> {
    paired_session(Scenario::ControlError).await
}

#[tokio::test]
async fn a_content_circuit_reads_without_events_or_actions() -> Result<()> {
    paired_session(Scenario::Content).await
}

enum Scenario {
    Normal,
    Measure,
    LocalCredential,
    ControlError,
    Content,
}

async fn paired_session(scenario: Scenario) -> Result<()> {
    let (_dir, server, generation, target) = fixture().await?;
    let state = server.state.clone();
    let device = generate_key()?;
    let inv = invite(&state)?;
    let id = arco_relay_wire::random_bytes()?;
    let (mut client, host) = Link::test_pair().await?;
    let mut h = Handshake::initiator(&target, &device, &id, Some(&inv))?;
    client.write(h.write(Some(&inv))?).await?;
    let device_side = async {
        h.read(&client.binary().await?)?;
        let fingerprint = h.fingerprint();
        let mut channel = h.split()?;
        client.write(channel.auth(&Auth::Confirm {})?).await?;
        Ok::<_, anyhow::Error>((fingerprint, channel))
    };
    let ((mut host, mut channel, peer, claim), (fingerprint, _)) = tokio::try_join!(
        authenticate(&state, host, &id, &generation, Purpose::Pair),
        device_side
    )?;
    let local = auth::Client::Local {
        token_hash: String::new(),
    };
    let request = auth::status(&state, Some(&local)).relay_pairing.unwrap();
    assert_eq!(request.fingerprint, fingerprint);
    assert!(lookup(&state, &generation, &peer).is_none());
    state.auth.relay.answer(
        &state,
        AnswerRelayPairingParams {
            invitation_id: request.invitation_id,
            allow: true,
        },
    )?;
    let device_id = approve(&state, &generation, claim.unwrap(), &mut host).await?;
    // Simulate losing the pairing ACK, then reconnect using only the pending key.
    let _ = channel.auth(&Auth::Paired(Auth::device_bytes(&device_id)?))?;
    drop(host);
    // Rotate the registration credentials between pairing and reconnect.
    state.auth.relay.configure(
        &state,
        ConfigureRelayParams {
            profile_id: "fixture".into(),
            origin: target.origin.clone(),
            slot: random::<16>()?,
            secret: random::<32>()?,
        },
    )?;
    state.auth.relay.activate(&state, None)?;
    state.auth.relay.activate(&state, Some("fixture"))?;
    let next = {
        let mut guard = state.auth.relay.active.lock().unwrap();
        let a = guard.as_mut().unwrap();
        a.online = true;
        a.generation.clone()
    };
    assert!(lookup(&state, &generation, &peer).is_none());
    let id = arco_relay_wire::random_bytes()?;
    let (mut client, host) = Link::test_pair().await?;
    let mut h = Handshake::initiator(&target, &device, &id, None)?;
    client.write(h.write(None)?).await?;
    let device_side = async {
        h.read(&client.binary().await?)?;
        let mut channel = h.split()?;
        client.write(channel.auth(&Auth::Confirm {})?).await?;
        Ok::<_, anyhow::Error>(channel)
    };
    let ((mut host, mut channel, peer, None), mut remote) = tokio::try_join!(
        authenticate(&state, host, &id, &next, Purpose::Rpc),
        device_side
    )?
    else {
        bail!("unexpected claim")
    };
    assert_eq!(lookup(&state, &next, &peer), Some(device_id.clone()));
    host.write(channel.auth(&Auth::Accepted(Auth::device_bytes(&device_id)?))?)
        .await?;
    assert_eq!(
        remote.verify(&client.binary().await?)?.device(false)?,
        device_id
    );
    let budget = state.auth.relay.memory.device(&device_id);
    let principal = auth::Client::Relay(Principal {
        generation: next,
        id: device_id.clone(),
        peer,
        budget: budget.clone(),
    });
    let mut transport = Connection::new(host, channel, device_id.clone());
    transport.budget = Some(budget);
    let mut client = Connection::new(client, remote, device_id.clone());
    if matches!(scenario, Scenario::LocalCredential) {
        let params = json!({
            "clientName":"test", "protocolVersion":arco_proto::PROTOCOL_VERSION,
            "session":state.core.home.new_process_session()?
        });
        let request = arco_relay_client::packet::request(1, "app.hello", &params)?;
        client.send_bytes(&request).await?;
        assert!(principal.valid(&state));
        let mut socket = Socket::Relay(Box::new(transport));
        let error = hello(&mut socket, &state, &principal)
            .await
            .err()
            .context("accepted local credentials")?;
        assert_eq!(error.to_string(), "invalid hello");
        drop(socket);
        assert!(
            timeout(Duration::from_secs(2), client.recv_packet())
                .await?
                .is_err()
        );
        return Ok(());
    }
    // A control is consumed while the multi-fragment transfer is in progress.
    // A subsequent ordinary command must be retained, exactly once.
    let large = "x".repeat(8 * 1024 * 1024);
    let (seen, ready) = tokio::sync::oneshot::channel();
    struct Stop(Option<tokio::sync::oneshot::Sender<()>>);
    impl arco_relay_client::ControlHandler for Stop {
        async fn handle(&mut self, s: &[u8], _: bool) -> Result<arco_relay_client::Service> {
            if s == b"stop" {
                self.0.take().unwrap().send(()).unwrap();
                Ok(arco_relay_client::Service::Consumed)
            } else {
                Ok(arco_relay_client::Service::Defer)
            }
        }
    }
    let mut stop = Stop(Some(seen));
    let send = transport.send_servicing(large.as_bytes(), &mut stop);
    let controller = async {
        client.send_bytes(b"stop").await?;
        client.send_bytes(b"ordinary").await?;
        // Withhold reads until the reverse direction was actually serviced.
        timeout(Duration::from_secs(5), ready).await??;
        client.recv_bytes().await
    };
    let ((), body) = tokio::try_join!(send, controller)?;
    assert_eq!(body, large.as_bytes());
    assert_eq!(transport.recv_bytes().await?, b"ordinary");
    let mut socket = Socket::Relay(Box::new(transport));
    let task = tokio::spawn({
        let state = state.clone();
        async move {
            let connection = hello(&mut socket, &state, &principal).await?;
            authenticated(socket, state, connection, principal).await;
            Ok::<_, anyhow::Error>(())
        }
    });
    let hello = call(
        &mut client,
        1,
        "app.hello",
        json!({"clientName":"arco-mobile/1","devicePlatform":"android","deviceModel":"Pixel 9",
            "protocolVersion":arco_proto::PROTOCOL_VERSION,
            "contentOnly":matches!(scenario, Scenario::Content),
            "toolSummaries":matches!(scenario, Scenario::Normal),
            "deflate":matches!(scenario, Scenario::Normal)}),
    )
    .await?;
    assert_eq!(hello["result"]["remoteClient"], true);
    assert_eq!(hello["result"]["relayActionsV1"], true);
    assert_eq!(hello["result"]["contentConnections"], true);
    if matches!(scenario, Scenario::Content) {
        use arco_relay_client::packet::{self, Kind};
        for (id, method) in [
            (2, "threads.list"),
            (3, "threads.open"),
            (4, "threads.send"),
            (5, "threads.interrupt"),
            (6, "app.presence"),
            (7, "prefs.get"),
        ] {
            let refused = call(&mut client, id, method, json!({"visible":true})).await?;
            assert_eq!(refused["error"]["code"], "bad_request", "{method}");
        }
        assert!(!state.core.presence.snapshot().0);
        let page = _dir.path().join("page");
        std::fs::create_dir(&page)?;
        std::fs::write(page.join("icon.png"), vec![0xfd; 300_000])?;
        for id in 10..14 {
            for _ in 0..4 {
                state.core.publish(ServerEvent::AppResync {});
            }
            let read = json!({"root":page,"path":"icon.png","offset":0});
            client
                .send_bytes(&packet::request(id, "workspace.readAsset", &read)?)
                .await?;
            // The answer is the next packet, whatever the core announced meanwhile.
            let (kind, answered, body) =
                timeout(Duration::from_secs(5), client.recv_packet()).await??;
            assert_eq!((kind, answered), (Kind::Asset, id));
            assert_eq!(packet::Asset::parse(body)?.data.len(), 300_000);
        }
        auth::revoke(&state, &local, &device_id)?;
        timeout(Duration::from_secs(3), task).await???;
        return Ok(());
    }
    let status = call(&mut client, 2, "remote.status", json!({})).await?;
    if matches!(scenario, Scenario::Normal) {
        use arco_relay_client::packet;
        // Another circuit of the same device can occupy the entire response budget.
        let mut held = state.auth.relay.memory.device(&device_id).lease();
        held.reserve(2 * arco_relay_channel::LIMIT)?;
        let busy = call(&mut client, 14, "app.ping", json!({})).await?;
        assert_eq!(busy["error"]["code"], "busy");
        drop(held);

        // This client said that it reads deflated packets, so repeated words take little room.
        let words = "the same words ".repeat(4096);
        state.core.prefs_set(&device_id, json!({"fixture":words}))?;
        client
            .send_bytes(&packet::request(15, "prefs.get", &json!({}))?)
            .await?;
        let wire = timeout(Duration::from_secs(5), client.recv_bytes()).await??;
        assert!(wire.len() * 50 < words.len(), "{} bytes", wire.len());
        let (kind, id, body) = packet::split(wire)?;
        assert_eq!((kind, id), (packet::Kind::Reply, 15));
        assert!(packet::decode::<Value>(&body)?["prefs"]["fixture"] == words);
        state.core.sessions.insert_test_status(
            &state.core,
            "cards",
            arco_proto::ThreadStatus::Idle,
        );
        let opened = call(
            &mut client,
            16,
            "threads.open",
            json!({"threadId":"codex:cards"}),
        )
        .await?;
        let seq = opened["result"]["seq"].as_u64().context("missing open")?;
        for (i, event) in [
            json!({"type":"item_added","item":{"id":"t","ordinal":1,"type":"tool_call",
                "callId":"c","kind":"read","title":"read","status":"completed","output":words,
                "content":[{"type":"text","text":words}],"locations":[],"childThreadIds":[]}}),
            json!({"type":"text_delta","itemId":"t","delta":words}),
        ]
        .into_iter()
        .enumerate()
        {
            let number = seq + 1 + i as u64;
            state.core.publish(ServerEvent::Thread {
                thread_id: "codex:cards".into(),
                seq: number,
                event: serde_json::from_value(event)?,
            });
            let change = loop {
                let (kind, id, body) =
                    timeout(Duration::from_secs(5), client.recv_packet()).await??;
                let msg = packet::value(kind, id, body)?;
                if msg["event"] == "thread.event" {
                    assert_eq!(msg["data"]["seq"], number);
                    break msg["data"]["event"].clone();
                }
            };
            if i == 0 {
                assert_eq!(change["item"]["title"], "read");
                assert_eq!(change["item"]["content"], json!([]));
                assert!(change["item"]["output"].is_null());
            } else {
                assert_eq!(change, json!({"type":"text_delta","itemId":"t","delta":""}));
            }
        }
        let active = call(&mut client, 6, "threads.active", json!({})).await?;
        assert!(active["result"]["threads"].is_array());
        let catalog = call(&mut client, 7, "threads.list", json!({"limit":10})).await?;
        assert!(catalog["result"]["threads"].is_array());
        let page = _dir.path().join("public");
        std::fs::create_dir(&page)?;
        let bytes = vec![0xfd; 2 * 1024 * 1024];
        std::fs::write(page.join("icon.png"), &bytes)?;
        client
            .send_bytes(&arco_relay_client::packet::request(
                8,
                "workspace.readAsset",
                &json!({"root":page,"path":"icon.png","offset":0}),
            )?)
            .await?;
        let (kind, id, body) = timeout(Duration::from_secs(5), client.recv_packet()).await??;
        assert_eq!((kind, id), (arco_relay_client::packet::Kind::Asset, 8));
        let asset = arco_relay_client::packet::Asset::parse(body)?;
        assert_eq!(asset.data.len(), bytes.len());
        assert!(asset.data == bytes);
        let blocked = call(
            &mut client,
            9,
            "workspace.readAsset",
            json!({"root":page,"path":"../outside.png"}),
        )
        .await?;
        assert!(blocked.get("error").is_some());
        // A download names any folder, unlike the assets of a page.
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        std::fs::write(page.join("release.zip"), &bytes)?;
        let mut request = json!({"cwd":page, "path":"release.zip", "offset":0, "snapshot":null});
        let mut downloaded = Vec::new();
        for id in 92..94 {
            let reply = call(&mut client, id, "workspace.downloadFile", request.clone()).await?;
            let result = &reply["result"];
            assert_eq!(result["offset"], downloaded.len() as u64);
            assert_eq!(result["sizeBytes"], bytes.len() as u64);
            downloaded.extend(STANDARD.decode(result["base64"].as_str().unwrap())?);
            request["offset"] = json!(downloaded.len());
            request["snapshot"] = result["snapshot"].clone();
        }
        assert!(downloaded == bytes);
    }
    assert_eq!(status["result"]["devices"][0]["id"], device_id);
    assert_eq!(status["result"]["devices"][0]["platform"], "android");
    assert_eq!(status["result"]["devices"][0]["model"], "Pixel 9");
    let saved = Profile::load(state.core.home.root(), "fixture")?;
    assert_eq!(saved.grants[0].device.model.as_deref(), Some("Pixel 9"));
    assert!(saved.grants[0].device.last_seen_at.is_some());
    // What the desktop sees of the relay, so that the device can manage it as well.
    assert_eq!(status["result"]["relayProfileId"], "fixture");
    assert!(status["result"]["relayOrigin"].is_string());
    if matches!(scenario, Scenario::ControlError) {
        use arco_relay_channel::packet::{self, Kind};
        let payload = "x".repeat(8 * 1024 * 1024);
        state
            .core
            .prefs_set(&device_id, json!({"fixture":payload}))?;
        client
            .send_bytes(&packet::request(13, "prefs.get", &json!({}))?)
            .await?;
        timeout(Duration::from_secs(5), client.test_wait_readable()).await??;
        client
            .send_bytes(&packet::request(14, "threads.relayActions", &json!({}))?)
            .await?;
        let (kind, id, body) = timeout(Duration::from_secs(5), client.recv_packet()).await??;
        assert_eq!((kind, id), (Kind::Error, 14));
        assert_eq!(packet::decode::<Value>(&body)?["code"], "bad_request");
        let (kind, id, body) = timeout(Duration::from_secs(5), client.recv_packet()).await??;
        assert_eq!((kind, id), (Kind::Reply, 13));
        assert!(packet::decode::<Value>(&body)?["prefs"]["fixture"] == payload);
    }
    if matches!(scenario, Scenario::Measure) {
        let idle = Instant::now();
        let idle_reply = call(&mut client, 10, "app.presence", json!({"visible":true})).await?;
        let idle_time = idle.elapsed();
        ensure!(idle_reply.get("result").is_some(), "idle presence failed");
        let size = 8 * 1024 * 1024;
        state
            .core
            .prefs_set(&device_id, json!({"fixture":"x".repeat(size)}))?;
        for pause_ms in [0, 150] {
            client
                .send(r#"{"id":11,"method":"prefs.get","params":{}}"#)
                .await?;
            timeout(Duration::from_secs(15), client.test_wait_readable()).await??;
            let start = Instant::now();
            client
                .send(r#"{"id":12,"method":"app.presence","params":{"visible":true}}"#)
                .await?;
            if pause_ms != 0 {
                sleep(Duration::from_millis(pause_ms)).await;
            }
            let mut bulk = None;
            let mut control = None;
            while bulk.is_none() || control.is_none() {
                let (kind, id, bytes) =
                    timeout(Duration::from_secs(15), client.recv_packet()).await??;
                let elapsed = start.elapsed();
                if kind != arco_relay_client::packet::Kind::Reply {
                    continue;
                }
                if id == 11 {
                    ensure!(bulk.replace(bytes).is_none(), "duplicate bulk reply");
                } else if id == 12 {
                    ensure!(
                        control.replace((bytes, elapsed)).is_none(),
                        "duplicate presence reply"
                    );
                }
            }
            let (reply, control_time) = control.unwrap();
            let bulk: Value = arco_relay_client::packet::decode(&bulk.unwrap())?;
            ensure!(
                bulk["prefs"]["fixture"].as_str().map(str::len) == Some(size),
                "incorrect bulk reply"
            );
            ensure!(
                arco_relay_client::packet::decode::<Value>(&reply)? == json!({}),
                "incorrect presence reply"
            );
            eprintln!(
                "idle_presence_us={} mixed_presence_us={} reader_pause_ms={pause_ms}",
                idle_time.as_micros(),
                control_time.as_micros()
            );
        }
    }
    for method in [
        "remote.set",
        "remote.checkRelay",
        "remote.configureRelay",
        "remote.createRelayInvitation",
        "remote.answerRelayPairing",
        "conversations.targets",
        "conversations.preview",
        "settings.update",
        "agents.setMcpKeys",
        "workspace.applyTurnChanges",
    ] {
        // Allowed like on the desktop, which has to say what to do as well.
        assert_eq!(
            call(&mut client, 3, method, json!({})).await?["error"]["code"],
            "bad_request",
            "{method}"
        );
    }
    auth::revoke(&state, &local, &device_id)?;
    timeout(Duration::from_secs(3), task).await???;
    assert!(
        Profile::load(state.core.home.root(), "fixture")?
            .grants
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn relay_failed_revoke_blocks_reactivation_until_repaired() -> Result<()> {
    let (_dir, server, _, _) = fixture().await?;
    let state = &server.state;
    let relay = &state.auth.relay;
    let id = format!("relay:{}", random::<16>()?);
    {
        let mut guard = relay.active.lock().unwrap();
        let active = guard.as_mut().unwrap();
        active.profile.grants.push(Grant {
            peer: random::<32>()?,
            device: RemoteDevice {
                platform: None,
                model: None,
                id: id.clone(),
                name: "fixture".into(),
                current: false,
                created_at: now(),
                last_seen_at: None,
            },
        });
        active.profile.save(state.core.home.root())?;
    }
    let file = state.core.home.root().join("relay-v1/profile-fixture.bin");
    let saved = file.with_extension("saved");
    // Simulate failure of atomic replacement inside the disposable test profile.
    std::fs::rename(&file, &saved)?;
    std::fs::create_dir(&file)?;
    assert!(relay.revoke(state, &id).is_err());
    assert!(!relay.active());
    assert!(relay.activate(state, Some("fixture")).is_err());
    assert!(!relay.active());
    std::fs::remove_dir(&file)?;
    std::fs::rename(saved, &file)?;
    relay.activate(state, Some("fixture"))?;
    assert!(
        Profile::load(state.core.home.root(), "fixture")?
            .grants
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn relay_replacement_during_confirmation_invalidates_both_old_steps() -> Result<()> {
    let (_dir, server, generation, target) = fixture().await?;
    let state = server.state.clone();
    let inv = invite(&state)?;
    let id = arco_relay_wire::random_bytes()?;
    let (mut client, host) = Link::test_pair().await?;
    let mut h = Handshake::initiator(&target, &generate_key()?, &id, Some(&inv))?;
    client.write(h.write(Some(&inv))?).await?;
    let device_side = async {
        h.read(&client.binary().await?)?;
        let new = invite(&state)?;
        // The new claimant consumed the new invitation while the old peer was paused.
        {
            let mut guard = state.auth.relay.active.lock().unwrap();
            let a = guard.as_mut().unwrap();
            a.invitation = None;
            a.claimed = Some(new.invite_id);
        }
        client.write(h.split()?.auth(&Auth::Confirm {})?).await
    };
    let (old, device) = tokio::join!(
        authenticate(&state, host, &id, &generation, Purpose::Pair),
        device_side
    );
    device?;
    assert!(old.is_err());
    assert!(
        state
            .auth
            .relay
            .active
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .pending
            .is_none()
    );
    Ok(())
}
