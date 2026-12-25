use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};

fn setup() -> Setup {
    Setup {
        address: "relay.example.org:50000".into(),
        key: arco_relay_wire::encode_access_key(
            &URL_SAFE_NO_PAD.encode([1; 16]),
            &URL_SAFE_NO_PAD.encode([2; 32]),
        )
        .unwrap(),
        ..Setup::default()
    }
}

#[test]
fn relay_two_fields_accept_only_https_and_access_keys() {
    let mut form = setup();
    let status = json!({"relaySavedId":"existing","relayOrigin":"https://relay.example.org:50000"});
    let (_, params, _) = form.check(&status).unwrap();
    assert_eq!(params["origin"], status["relayOrigin"]);
    assert_eq!(params["profileId"], "existing");
    assert!(form.key.is_empty());
    let mut changed = setup();
    changed.address = "https://other.example.org".into();
    assert_ne!(changed.check(&status).unwrap().1["profileId"], "existing");
    for bad in [
        "http://example.org",
        "https://example.org/path",
        "a@b",
        "x?test",
        "a:0",
        "a\\b",
        "a:65536",
    ] {
        assert!(relay_origin(bad).is_none());
    }
    let mut wrong = setup();
    wrong.key = "ARCO1.example".into();
    assert!(wrong.check(&status).is_none());
}

fn host() -> Conversation {
    let mut app = Conversation::default();
    app.product.settings_page = Some("remote".into());
    app.product.host.app_info = Some(arco_proto::rpc::AppInfo {
        remote_client: false,
        full_access: true,
        content_connections: false,
        relay_actions_v1: false,
        version: "1".into(),
        protocol_version: 1,
        hostname: "sample".into(),
        platform: "windows".into(),
        home_dir: String::new(),
        data_dir: String::new(),
    });
    app
}

#[test]
fn relay_invitation_is_scoped_to_the_online_host_and_expires() {
    let mut panel = Panel::default();
    let online = json!({"relayOnline": true});
    panel.sample_invitation("studio");
    panel.sync_invitation("studio", &online);
    panel.qr = bitmap(panel.offer["url"].as_str().unwrap());
    assert!(panel.qr.is_some());
    panel.offer["expiresAt"] = json!(now() - 1);
    panel.sync_invitation("studio", &online);
    assert!(panel.invites.expired && panel.offer.is_null() && panel.qr.is_none());
    for (profile, status) in [
        ("other", online),
        ("studio", json!({"relayOnline":false})),
        (
            "studio",
            json!({"relayOnline":true,"relayPairing":{"invitationId":"claimed"}}),
        ),
    ] {
        panel.sample_invitation("studio");
        panel.sync_invitation(profile, &status);
        assert!(panel.offer.is_null() && panel.invites.profile.is_none());
    }
}

#[test]
fn relay_add_device_ignores_duplicate_requests_and_late_replies() {
    let mut app = host();
    app.product.host.remote = json!({"relayProfileId":"studio","relayOnline":true});
    app.start_add_device();
    let old = app.product.next;
    assert!(app.pairing_busy("relayInvitation"));
    app.start_add_device();
    assert_eq!(app.product.next, old);
    app.leave_add_device();
    app.start_add_device();
    let current = app.product.next;
    assert_ne!(old, current);
    let reply = json!({"url":"ARCO1.test","expiresAt":now() + 60_000});
    app.receive_reply(old, reply.clone());
    assert!(app.relay.offer.is_null());
    app.receive_reply(current, reply.clone());
    assert_eq!(app.relay.offer, reply);
    app.leave_add_device();
    assert!(app.relay.offer.is_null());
}

#[test]
fn relay_direct_pairing_rejects_stale_links_after_changing_endpoints() {
    let mut app = host();
    let expires = now() + 60_000;
    app.product.host.remote = json!({"lanUrl":"http://192.0.2.1","pairingExpiresAt":expires});
    app.product.host.pairing = json!({"url":"http://192.0.2.1/#pair=test","expiresAt":expires});
    assert!(!app.needs_direct_pairing());
    app.product.host.remote["lanUrl"] = json!("http://192.0.2.10");
    assert!(app.needs_direct_pairing());
    app.start_add_device();
    let request = app.product.next;
    assert!(app.pairing_busy("pairing"));
    app.clear_direct_pairing();
    app.product.host.remote = json!({"relayOnline":true,"relayProfileId":"studio"});
    app.receive_reply(
        request,
        json!({"url":"http://192.0.2.10/#pair=test","expiresAt":expires}),
    );
    assert!(app.product.host.pairing.is_null());
    app.relay.sample_invitation("studio");
    app.clear_relay_invitation();
    assert!(app.relay.offer.is_null());
}

#[test]
fn relay_only_current_confirmed_setup_can_enable_access() {
    let mut app = host();
    let submit = |app: &mut Conversation| {
        app.relay.setup = setup();
        let (method, params, key) = app.relay.setup.check(&app.product.host.remote).unwrap();
        app.fetch(method, params, key);
        app.product.next
    };
    app.product.host.remote =
        json!({"relaySavedId":"existing","relayOrigin":"https://relay.example.org:50000"});
    let saved = json!({"profileId":"existing"});
    let old = submit(&mut app);
    app.cancel_relay_setup();
    let current = submit(&mut app);
    app.receive_reply(old, saved.clone());
    assert_eq!(app.product.next, current);
    app.receive_reply(current, json!({"profileId":"different"}));
    assert_eq!(app.product.next, current);
    let leaving = submit(&mut app);
    app.product.settings_page = None;
    app.receive_reply(leaving, saved.clone());
    assert_eq!(app.product.next, leaving);
    app.product.settings_page = Some("remote".into());
    let accepted = submit(&mut app);
    app.receive_reply(accepted, saved.clone());
    app.receive_reply(accepted + 1, saved);
    assert_eq!(app.product.next, accepted + 2);
    assert_eq!(app.product.revisions.get("remote"), Some(&1));
}
