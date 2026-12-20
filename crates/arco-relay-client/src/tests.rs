use super::*;
use arco_relay_wire::{encode, random_bytes};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

async fn dial_fixture(address: SocketAddr, path: &str, protocol: &str) -> Result<Link> {
    let mut request = format!("ws://{address}{path}").into_client_request()?;
    for (name, value) in [
        ("host", "relay.example"),
        ("x-real-ip", "192.0.2.1"),
        ("sec-websocket-protocol", protocol),
    ] {
        request.headers_mut().insert(name, value.parse()?);
    }
    let (ws, reply) = tokio_tungstenite::connect_async(request).await?;
    assert_eq!(reply.headers()["sec-websocket-protocol"], PROTOCOL);
    Ok(Link(ws, Instant::now()))
}

async fn open(address: SocketAddr, path: &str, first: Control) -> Result<Link> {
    let mut link = dial_fixture(address, path, PROTOCOL).await?;
    link.write(first.encode()).await?;
    Ok(link)
}

#[tokio::test]
async fn control_match_bridge_disconnect() -> Result<()> {
    let tcp = TcpListener::bind("127.0.0.1:0").await?;
    let address = tcp.local_addr()?;
    let slot = random_bytes()?;
    let secret = random_bytes()?;
    let digest = encode(Sha256::digest(secret));
    let route = random_bytes()?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("hosts.toml");
    std::fs::write(&path, format!("{} = '{digest}'", encode(slot)))?;
    let config = arco_relay::Config {
        listen: address,
        management: None,
        public_origin: "https://relay.example".into(),
        web_origins: vec![],
        host_verifiers_file: path,
        max_sockets: 16,
        max_circuits: 6,
    };
    let stop = CancellationToken::new();
    let server = tokio::spawn(arco_relay::serve(tcp, config, stop.clone()));
    assert!(
        dial_fixture(address, "/v2/control", "arco.relay.v2")
            .await
            .is_err()
    );
    assert!(
        dial_fixture(address, REGISTER_PATH, "arco.relay.v2")
            .await
            .is_err()
    );
    let mut text = dial_fixture(address, REGISTER_PATH, PROTOCOL).await?;
    let legacy = serde_json::json!({"type":"register","slot":encode(slot),"secret":encode(secret),"route":encode(route)});
    text.0.send(Message::text(legacy.to_string())).await?;
    assert!(timeout(Duration::from_secs(2), text.next()).await?.is_err());
    let register = || Control::Register {
        slot,
        secret,
        route,
    };
    let mut host = open(address, REGISTER_PATH, register()).await?;
    assert!(matches!(host.control().await?, Control::Registered));
    assert!(
        open(address, REGISTER_PATH, register())
            .await?
            .control()
            .await
            .is_err()
    );
    let purpose = Purpose::Rpc;
    let mut left = open(address, CONNECT_PATH, Control::Connect { route, purpose }).await?;
    let Control::Incoming { id, ticket, .. } = host.control().await? else {
        bail!("missing match")
    };
    let accept = || Control::Accept { id, ticket };
    let mut bad = ticket;
    bad[0] ^= 1;
    assert!(
        open(address, ACCEPT_PATH, Control::Accept { id, ticket: bad })
            .await?
            .control()
            .await
            .is_err()
    );
    let mut right = open(address, ACCEPT_PATH, accept()).await?;
    for link in [&mut left, &mut right] {
        assert!(matches!(link.control().await?,Control::Ready{id:got,..} if got==id));
    }
    assert!(
        open(address, ACCEPT_PATH, accept())
            .await?
            .control()
            .await
            .is_err()
    );
    left.write(vec![1; FRAME]).await?;
    assert_eq!(right.binary().await?.as_ref(), vec![1; FRAME]);
    right.write(vec![2; 42]).await?;
    assert_eq!(left.binary().await?.as_ref(), vec![2; 42]);
    drop(host);
    assert!(
        timeout(Duration::from_secs(2), left.binary())
            .await?
            .is_err()
    );
    assert!(
        timeout(Duration::from_secs(2), right.binary())
            .await?
            .is_err()
    );
    let mut next = open(address, REGISTER_PATH, register()).await?;
    assert!(matches!(next.control().await?, Control::Registered));
    drop(next);
    stop.cancel();
    timeout(Duration::from_secs(2), server).await???;
    Ok(())
}

#[tokio::test]
#[cfg(feature = "test-support")]
async fn cancelled_read_keeps_bulk_deadline_across_priority_reply() -> Result<()> {
    use arco_relay_channel::{generate_keypair, packet::Kind};
    let (secret, host_key) = generate_keypair()?;
    let target = Target {
        origin: "https://relay.example".into(),
        route: arco_relay_wire::random::<24>()?,
        host_key,
    };
    let id = arco_relay_wire::random_bytes()?;
    let mut left = Handshake::initiator(&target, &generate_key()?, &id, None)?;
    let offer = left.write(None)?;
    let (mut right, first) = Handshake::responder(&target, &secret, &id, None, &offer)?;
    right.read(first)?;
    left.read(&right.write(None)?)?;
    let (mut guest, mut host) = (left.split()?, right.split()?);
    host.verify(&guest.auth(&Auth::Confirm {})?)?;
    guest.verify(&host.auth(&Auth::Accepted([3; 16]))?)?;
    let (link, mut peer) = Link::test_pair().await?;
    let mut client = Connection::new(link, guest, "device".into());
    let mut bulk = Vec::new();
    let payload = "x".repeat(3 * FRAGMENT);
    packet::write(&mut bulk, &payload)?;
    packet::finish(&mut bulk, Kind::Reply, 8)?;
    peer.write(host.encode(&bulk, 0)?).await?;
    client.test_wait_readable().await?;
    assert!(
        timeout(Duration::from_millis(25), client.recv_packet())
            .await
            .is_err()
    );
    let times = client.input.times.expect("first fragment accepted");
    let mut small = vec![0x80];
    packet::finish(&mut small, Kind::Reply, 9)?;
    peer.write(host.encode_reply(&small)?).await?;
    assert_eq!(client.recv_packet().await?, (Kind::Reply, 9, vec![0x80]));
    assert_eq!(client.input.times, Some(times));
    for offset in (FRAGMENT..bulk.len()).step_by(FRAGMENT) {
        peer.write(host.encode(&bulk, offset)?).await?;
    }
    let (kind, id, data) = client.recv_packet().await?;
    assert_eq!((kind, id), (Kind::Reply, 8));
    assert_eq!(packet::decode::<String>(&data)?, payload);
    assert!(client.input.times.is_none());
    Ok(())
}

#[tokio::test]
async fn idle_half_open_expires() -> Result<()> {
    let tcp = TcpListener::bind("127.0.0.1:0").await?;
    let address = tcp.local_addr()?;
    let (socket, peer) = tokio::join!(TcpStream::connect(address), tcp.accept());
    let _peer = peer?;
    let ws = Socket::from_raw_socket(
        MaybeTlsStream::Plain(socket?),
        tokio_tungstenite::tungstenite::protocol::Role::Client,
        None,
    )
    .await;
    tokio::time::pause();
    let mut link = Link(ws, Instant::now());
    assert!(
        timeout(Duration::from_secs(66), link.binary())
            .await?
            .is_err()
    );
    Ok(())
}
