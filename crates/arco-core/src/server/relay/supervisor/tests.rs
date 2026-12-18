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
async fn relay_pair_recover_authorize_and_revoke() -> Result<()> {
    let (_dir, server, generation, target) = fixture().await?;
    let state = server.state.clone();
    let device = generate_key()?;
    let inv = invite(&state)?;
    let id = random::<16>()?;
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
    let _ = channel.auth(&Auth::Paired {
        device_id: device_id.clone(),
    })?;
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
    let id = random::<16>()?;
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
    host.write(channel.auth(&Auth::Accepted {
        device_id: device_id.clone(),
        parent_id: random::<16>()?,
    })?)
    .await?;
    assert_eq!(
        remote.verify(&client.binary().await?)?.device(false)?,
        device_id
    );
    let principal = auth::Client::Relay(Principal {
        generation: next.clone(),
        id: device_id.clone(),
        peer: peer.clone(),
    });
    let mut transport = Connection::new(host, channel, device_id.clone());
    let mut client = Connection::new(client, remote, device_id.clone());
    // A control is consumed while the multi-fragment transfer is in progress.
    // A subsequent ordinary command must be retained, exactly once.
    let large = "x".repeat(8 * 1024 * 1024);
    let (seen, ready) = tokio::sync::oneshot::channel();
    let mut seen = Some(seen);
    let send = transport.send_servicing(&large, |s| {
        if s == "stop" {
            seen.take().unwrap().send(()).unwrap();
            true
        } else {
            false
        }
    });
    let controller = async {
        client.send("stop").await?;
        client.send("ordinary").await?;
        // Withhold reads until the reverse direction was actually serviced.
        timeout(Duration::from_secs(5), ready).await??;
        client.recv().await
    };
    let ((), body) = tokio::try_join!(send, controller)?;
    assert_eq!(body, large);
    assert_eq!(transport.recv().await?, "ordinary");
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
        json!({"clientName":"arco-mobile/1","devicePlatform":"android","deviceModel":"Pixel 9","protocolVersion":arco_proto::PROTOCOL_VERSION}),
    )
    .await?;
    assert_eq!(hello["result"]["remoteClient"], true);
    assert_eq!(hello["result"]["relayActionsV1"], true);
    let status = call(&mut client, 2, "remote.status", json!({})).await?;
    assert_eq!(status["result"]["devices"][0]["id"], device_id);
    assert_eq!(status["result"]["devices"][0]["platform"], "android");
    assert_eq!(status["result"]["devices"][0]["model"], "Pixel 9");
    let saved = Profile::load(state.core.home.root(), "fixture")?;
    assert_eq!(saved.grants[0].device.model.as_deref(), Some("Pixel 9"));
    assert!(saved.grants[0].device.last_seen_at.is_some());
    assert!(status["result"].get("relayProfileId").is_none());
    assert!(status["result"].get("relayOrigin").is_none());
    assert!(status["result"].get("relaySavedId").is_none());
    for method in [
        "remote.set",
        "remote.checkRelay",
        "remote.configureRelay",
        "remote.createRelayInvitation",
        "remote.answerRelayPairing",
    ] {
        assert_eq!(
            call(&mut client, 3, method, json!({})).await?["error"]["code"],
            "unauthorized"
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
async fn relay_hello_rejects_local_credentials_before_dispatch() -> Result<()> {
    let (_dir, server, generation, _) = fixture().await?;
    let state = &server.state;
    let id = format!("relay:{}", random::<16>()?);
    let peer = random::<32>()?;
    {
        let mut guard = state.auth.relay.active.lock().unwrap();
        guard.as_mut().unwrap().profile.grants.push(Grant {
            peer: peer.clone(),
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
    }
    let principal = auth::Client::Relay(Principal {
        generation,
        id,
        peer,
    });
    assert!(principal.valid(state));
    let (tx, incoming) = tokio::sync::mpsc::channel(1);
    let (outgoing, mut rx) = tokio::sync::mpsc::channel(1);
    let mut socket = Socket::Local { incoming, outgoing };
    tx.send(json!({"id":1,"method":"app.hello","params":{"clientName":"test","protocolVersion":arco_proto::PROTOCOL_VERSION,"session":state.core.home.new_process_session()?}}).to_string()).await?;
    assert!(hello(&mut socket, state, &principal).await.is_err());
    assert!(rx.try_recv().is_err());
    Ok(())
}

#[tokio::test]
async fn relay_replacement_during_confirmation_invalidates_both_old_steps() -> Result<()> {
    let (_dir, server, generation, target) = fixture().await?;
    let state = server.state.clone();
    let inv = invite(&state)?;
    let id = random::<16>()?;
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
