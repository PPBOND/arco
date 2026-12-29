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
    Ok(Link::new(ws))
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
    text.socket.send(Message::text(legacy.to_string())).await?;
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
    let mut link = Link::new(ws);
    assert!(
        timeout(Duration::from_secs(66), link.binary())
            .await?
            .is_err()
    );
    Ok(())
}

/// Both ends of one circuit over a real relay.
struct Circuit {
    device: Connection,
    host: Connection,
    _files: tempfile::TempDir,
}

/// Passes on `rate` bytes a second. Like a mobile network it takes in at once what comes and holds
/// 256 KiB of it in a queue. The rest waits in the socket of whoever sends.
async fn slow(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    rate: f64,
) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (hold, mut held) = tokio::sync::mpsc::channel::<Vec<u8>>(128);
    let take = async {
        loop {
            let mut part = vec![0; 2048];
            let size = from.read(&mut part).await?;
            part.truncate(size);
            if size == 0 || hold.send(part).await.is_err() {
                return Ok(());
            }
        }
    };
    let pass = async {
        let mut free = Instant::now();
        while let Some(part) = held.recv().await {
            // A timer may fire late. Only a pause of the sender costs time.
            let idle = Instant::now() - Duration::from_millis(100);
            free = free.max(idle) + Duration::from_secs_f64(part.len() as f64 / rate);
            tokio::time::sleep_until(free).await;
            to.write_all(&part).await?;
        }
        Ok(())
    };
    tokio::select! {
        end = take => end,
        end = pass => end,
    }
}

/// A network between a device and the relay that carries `up` and `down` bytes a second.
async fn network(relay: SocketAddr, up: f64, down: f64) -> Result<SocketAddr> {
    let tcp = TcpListener::bind("127.0.0.1:0").await?;
    let address = tcp.local_addr()?;
    tokio::spawn(async move {
        while let Ok((near, _)) = tcp.accept().await {
            tokio::spawn(async move {
                let (from_device, to_device) = near.into_split();
                let (from_relay, to_relay) = TcpStream::connect(relay).await?.into_split();
                tokio::select! {
                    end = slow(from_device, to_relay, up) => end,
                    end = slow(from_relay, to_device, down) => end,
                }
            });
        }
    });
    Ok(address)
}

async fn circuit(up: f64, down: f64) -> Result<Circuit> {
    let tcp = TcpListener::bind("127.0.0.1:0").await?;
    let address = tcp.local_addr()?;
    let (slot, secret, route) = (random_bytes()?, random_bytes()?, random_bytes()?);
    let files = tempfile::tempdir()?;
    let verifiers = files.path().join("hosts.toml");
    let line = format!("{} = '{}'", encode(slot), encode(Sha256::digest(secret)));
    std::fs::write(&verifiers, line)?;
    let config = arco_relay::Config {
        listen: address,
        management: None,
        public_origin: "https://relay.example".into(),
        web_origins: vec![],
        host_verifiers_file: verifiers,
        max_sockets: 16,
        max_circuits: 6,
    };
    tokio::spawn(arco_relay::serve(tcp, config, CancellationToken::new()));
    let register = Control::Register {
        slot,
        secret,
        route,
    };
    let mut control = open(address, REGISTER_PATH, register).await?;
    ensure!(matches!(control.control().await?, Control::Registered));
    let connect = Control::Connect {
        route,
        purpose: Purpose::Rpc,
    };
    let mut near = open(network(address, up, down).await?, CONNECT_PATH, connect).await?;
    let Control::Incoming { id, ticket, .. } = control.control().await? else {
        bail!("missing match")
    };
    let mut far = open(address, ACCEPT_PATH, Control::Accept { id, ticket }).await?;
    for link in [&mut near, &mut far] {
        ensure!(matches!(link.control().await?, Control::Ready { .. }));
    }
    // The relay ends the circuits of a host whose registration does not answer its pings.
    tokio::spawn(async move { while control.control().await.is_ok() {} });
    let (key, host_key) = arco_relay_channel::generate_keypair()?;
    let target = Target {
        origin: "https://relay.example".into(),
        route: encode(route),
        host_key,
    };
    let mut left = Handshake::initiator(&target, &generate_key()?, &id, None)?;
    let offer = left.write(None)?;
    let (mut right, first) = Handshake::responder(&target, &key, &id, None, &offer)?;
    right.read(first)?;
    left.read(&right.write(None)?)?;
    let (mut left, mut right) = (left.split()?, right.split()?);
    right.verify(&left.auth(&Auth::Confirm {})?)?;
    left.verify(&right.auth(&Auth::Accepted([3; 16]))?)?;
    Ok(Circuit {
        device: Connection::new(near, left, "device".into()),
        host: Connection::new(far, right, "device".into()),
        _files: files,
    })
}

const FAST: f64 = 1e9;

/// Sends `size` bytes from one end to the other and a short answer back. The device sends for
/// `up`, else the host.
async fn transfer(mut ends: Circuit, size: usize, up: bool) -> Result<Duration> {
    let mut picture = vec![7; size];
    packet::finish(&mut picture, packet::Kind::Reply, 8)?;
    let mut answer = vec![0x80];
    packet::finish(&mut answer, packet::Kind::Reply, 9)?;
    let (from, to) = if up {
        (&mut ends.device, &mut ends.host)
    } else {
        (&mut ends.host, &mut ends.device)
    };
    let start = Instant::now();
    let sender = async {
        from.send_bytes(&picture).await.context("sending")?;
        from.recv_bytes().await.context("waiting for the answer")
    };
    let receiver = async {
        let got = to.recv_bytes().await.context("receiving")?;
        let took = start.elapsed();
        to.send_bytes(&answer).await?;
        // The end that has nothing to say still answers the relay.
        let _ = timeout(Duration::from_secs(2), to.recv_bytes()).await;
        Ok::<_, anyhow::Error>((got, took))
    };
    let (answered, received) = tokio::join!(sender, receiver);
    eprintln!(
        "ended after {:.1?}: {:?}",
        start.elapsed(),
        received.as_ref().map(|(_, took)| took)
    );
    let (got, took) = received?;
    assert!(got == picture);
    assert_eq!(answered?, answer);
    Ok(took)
}

/// The relay pings each end every 25 seconds and closes the circuit after two pongs in a row that
/// took over ten. A few pictures over a weak mobile network take longer than that, and longer than
/// the two minutes that a message of any size once had.
#[tokio::test]
#[ignore = "takes over two minutes, the relay's heartbeat runs in real time"]
async fn a_long_upload_outlives_the_heartbeat_of_the_relay() -> Result<()> {
    let took = transfer(circuit(8e3, FAST).await?, 1100 * 1024, true).await?;
    assert!(took > Duration::from_secs(130), "{took:?}");
    Ok(())
}

/// The relay's part of this came after 1.1.5: its pings wait behind the data on the way down.
#[tokio::test]
#[ignore = "takes over two minutes and needs a relay that hears more than pongs"]
async fn a_long_download_outlives_the_heartbeat_of_the_relay() -> Result<()> {
    let took = transfer(circuit(FAST, 8e3).await?, 1100 * 1024, false).await?;
    assert!(took > Duration::from_secs(130), "{took:?}");
    Ok(())
}

/// On Linux the sockets hold up to ten megabytes, and a full one takes nothing more until a third
/// is gone. The relay cannot write to the device then, nor read what the host sends, for over ten
/// seconds at a time.
#[tokio::test]
#[ignore = "takes almost three minutes and needs a relay that waits for a slow end"]
async fn a_download_beyond_all_buffers_reaches_the_device() -> Result<()> {
    let took = transfer(circuit(FAST, 1e5).await?, 16 << 20, false).await?;
    assert!(took > Duration::from_secs(160), "{took:?}");
    Ok(())
}

/// A picture that is on its way holds up neither what the other end says nor the answer to it.
#[tokio::test]
async fn both_directions_move_while_a_large_message_goes_out() -> Result<()> {
    let Circuit {
        mut device,
        mut host,
        _files,
    } = circuit(150e3, FAST).await?;
    let picture = vec![7; 450 * 1024];
    let word = |id| {
        let mut word = vec![0x80];
        packet::finish(&mut word, packet::Kind::Reply, id).map(|()| word)
    };
    device.queue(picture.clone())?;
    device.queue(b"next".to_vec())?;
    assert_eq!(device.unsent(), 2);
    let host_side = async {
        for id in 0..5 {
            host.send_bytes(&word(id)?).await?;
        }
        ensure!(host.recv_bytes().await? == picture, "damaged");
        ensure!(host.recv_bytes().await? == b"next", "out of order");
        host.send_bytes(&word(9)?).await
    };
    let start = Instant::now();
    let device_side = async {
        for id in 0..5 {
            ensure!(device.recv_packet().await?.1 == id, "out of order");
        }
        let heard = start.elapsed();
        ensure!(heard < Duration::from_secs(1), "heard after {heard:?}");
        ensure!(device.unsent() == 2 && device.busy(), "already sent");
        ensure!(device.recv_packet().await?.1 == 9, "no answer");
        ensure!(device.unsent() == 0 && !device.busy(), "not sent");
        Ok::<_, anyhow::Error>(start.elapsed())
    };
    let (host_side, took) = tokio::join!(host_side, device_side);
    host_side?;
    // 460 kB at 150 kB/s. A window that is too small would leave the uplink idle.
    let took = took?;
    assert!(took < Duration::from_secs(4), "{took:?}");
    Ok(())
}

#[test]
fn a_large_message_may_take_as_long_as_a_weak_network_needs() {
    let start = Instant::now();
    let after = |size, last| {
        let times = Some((start, start + Duration::from_secs(last)));
        let input = Assembly {
            size,
            times,
            lease: None,
        };
        input.deadline().unwrap() - start
    };
    // Four pictures at 8 KiB/s, still arriving after eight minutes.
    assert!(after(4 << 20, 480) > Duration::from_secs(500));
    // A small one has no reason to, and nothing may stop for longer than a silent link.
    assert_eq!(after(20 << 10, 480), Duration::from_secs(125));
    assert_eq!(after(4 << 20, 0), SILENCE);
}

/// Messages that did not go out whole never reached the other end, and the sender can tell.
#[tokio::test]
async fn a_lost_circuit_tells_what_did_not_go_out() -> Result<()> {
    let Circuit {
        mut device,
        mut host,
        _files,
    } = circuit(150e3, FAST).await?;
    device.queue(b"first".to_vec())?;
    device.queue(vec![7; 3 * 1024 * 1024])?;
    device.queue(b"last".to_vec())?;
    let host_side = async {
        ensure!(host.recv_bytes().await? == b"first", "out of order");
        tokio::time::sleep(Duration::from_millis(300)).await;
        drop(host);
        Ok::<_, anyhow::Error>(())
    };
    let (host_side, end) = tokio::join!(host_side, device.recv_packet());
    host_side?;
    assert!(end.is_err());
    assert_eq!(device.unsent(), 2);
    Ok(())
}
