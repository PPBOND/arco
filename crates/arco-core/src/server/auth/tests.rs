use super::*;
use std::net::Ipv4Addr;

#[test]
fn pairing_limits_each_peer_and_all_peers_until_local_reissue() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let auth = Auth::new();
    auth.enable_remote_proxy("https://arco.example.test")
        .unwrap();
    let authority = "arco.example.test".parse().unwrap();
    let code = auth.create_pairing().unwrap().code;
    let peer = |host| IpAddr::V4(Ipv4Addr::new(100, 64, 0, host));
    let pair = |code: &str, host| {
        auth.exchange(
            &home,
            PairRequest {
                code: code.into(),
                device_name: "Test".into(),
                proposed_session: None,
            },
            peer(host),
            &authority,
            false,
        )
    };
    for host in 1..=u8::try_from(PAIR_GLOBAL_LIMIT / PAIR_PEER_LIMIT).unwrap() {
        for _ in 0..PAIR_PEER_LIMIT {
            let error = pair("incorrect", host).unwrap_err();
            assert_eq!(error.code, ErrorCode::Unauthorized);
        }
        assert!(pair(&code, host).unwrap().is_none());
    }
    assert!(pair(&code, 100).unwrap().is_none());
    let replacement = auth.create_pairing().unwrap().code;
    assert!(pair(&replacement, 1).unwrap().is_some());
}
