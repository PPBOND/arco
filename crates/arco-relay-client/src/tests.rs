use super::*;
use arco_relay_wire::{decode, encode, random};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

async fn open(address: SocketAddr, path: &str, first: Control) -> Result<Link> {
    let mut request = format!("ws://{address}/v2/{path}").into_client_request()?;
    for (name, value) in [
        ("host", "relay.example"),
        ("x-real-ip", "192.0.2.1"),
        ("sec-websocket-protocol", PROTOCOL),
    ] {
        request.headers_mut().insert(name, value.parse()?);
    }
    let (ws, _) = tokio_tungstenite::connect_async(request).await?;
    let mut link = Link(ws, Instant::now());
    link.0
        .send(Message::Text(serde_json::to_string(&first)?.into()))
        .await?;
    Ok(link)
}

#[tokio::test]
async fn control_match_bridge_disconnect() -> Result<()> {
    let tcp = TcpListener::bind("127.0.0.1:0").await?;
    let address = tcp.local_addr()?;
    let slot = random::<16>()?;
    let secret = random::<32>()?;
    let digest = encode(Sha256::digest(decode::<32>(&secret)?));
    let route = random::<24>()?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("hosts.toml");
    std::fs::write(&path, format!("{slot} = '{digest}'"))?;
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
    let register = || Control::Register {
        slot: slot.clone(),
        secret: secret.clone(),
        route: route.clone(),
    };
    let mut host = open(address, "control", register()).await?;
    assert!(matches!(host.control().await?, Control::Registered { .. }));
    assert!(
        open(address, "control", register())
            .await?
            .control()
            .await
            .is_err()
    );
    let purpose = Purpose::Rpc;
    let mut left = open(
        address,
        "connect",
        Control::Connect {
            route: route.clone(),
            purpose,
        },
    )
    .await?;
    let Control::Incoming { id, ticket, .. } = host.control().await? else {
        bail!("missing match")
    };
    let accept = || Control::Accept {
        id: id.clone(),
        ticket: ticket.clone(),
    };
    let mut right = open(address, "accept", accept()).await?;
    for link in [&mut left, &mut right] {
        assert!(matches!(link.control().await?,Control::Ready{id:got,..} if got==id));
    }
    assert!(
        open(address, "accept", accept())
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
    let mut next = open(address, "control", register()).await?;
    assert!(matches!(next.control().await?, Control::Registered { .. }));
    drop(next);
    stop.cancel();
    timeout(Duration::from_secs(2), server).await???;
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
