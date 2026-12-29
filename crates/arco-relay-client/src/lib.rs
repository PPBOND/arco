#![forbid(unsafe_code)]

pub use arco_relay_channel::{Invitation, Target, generate_key};
mod flow;
pub mod memory;
pub use arco_relay_channel::packet;
#[cfg(test)]
mod tests;
use anyhow::{Context, Result, anyhow, bail, ensure};
use arco_relay_channel::{Auth, Channel, FRAGMENT, Handshake, LIMIT};
use arco_relay_wire::{
    ACCEPT_PATH, CONNECT_PATH, Control, FRAME, PROTOCOL, Purpose, REGISTER_PATH, decode,
};
use flow::Flow;
use futures_util::{SinkExt, StreamExt};
use std::{
    borrow::Cow,
    collections::VecDeque,
    future::poll_fn,
    task::{Context as Task, Poll, ready},
};
use tokio::{
    net::TcpStream,
    time::{Duration, Instant, timeout, timeout_at},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
const STALL: Duration = Duration::from_secs(10);
const CRYPTO: Duration = Duration::from_secs(5);
/// The relay pings every 25 seconds and closes a circuit whose end is silent for 35 to 60.
const SILENCE: Duration = Duration::from_secs(65);
/// The slowest transfer worth waiting for, in bytes a second: the edge of a mobile network.
const SLOWEST: usize = 4 * 1024;

/// How long a message of this size may take.
fn patience(size: usize) -> Duration {
    Duration::from_secs(120 + (size / SLOWEST) as u64)
}

#[derive(Debug)]
pub struct Untrusted;
impl std::fmt::Display for Untrusted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("relay authentication refused")
    }
}
impl std::error::Error for Untrusted {}

fn tls() -> Result<tokio_tungstenite::Connector> {
    let builder = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?;
    #[cfg(not(target_os = "android"))]
    let verifier = {
        use rustls_platform_verifier::BuilderVerifierExt;
        builder.with_platform_verifier()?
    };
    #[cfg(target_os = "android")]
    let verifier = builder.with_root_certificates(rustls::RootCertStore::from_iter(
        webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
    ));
    Ok(tokio_tungstenite::Connector::Rustls(std::sync::Arc::new(
        verifier.with_no_client_auth(),
    )))
}

pub struct Link {
    socket: Socket,
    heard: Instant,
    flow: Flow,
    /// The socket still holds some of what was written.
    unflushed: bool,
}
impl Link {
    fn new(socket: Socket) -> Self {
        let now = Instant::now();
        Self {
            socket,
            heard: now,
            flow: Flow::new(now),
            unflushed: false,
        }
    }
    /// Loopback-only test fixture. No access to production endpoint selection.
    #[cfg(feature = "test-support")]
    pub async fn test_pair() -> Result<(Self, Self)> {
        use tokio_tungstenite::tungstenite::protocol::Role;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let (a, b) = tokio::join!(
            TcpStream::connect(listener.local_addr()?),
            listener.accept()
        );
        let a = Socket::from_raw_socket(MaybeTlsStream::Plain(a?), Role::Client, None).await;
        let b = Socket::from_raw_socket(MaybeTlsStream::Plain(b?.0), Role::Server, None).await;
        Ok((Self::new(a), Self::new(b)))
    }
    async fn dial(origin: &str, path: &str, first: Control) -> Result<Self> {
        let origin = arco_relay_channel::origin(origin)?;
        let mut request = format!("wss://{}{path}", &origin[8..]).into_client_request()?;
        request
            .headers_mut()
            .insert("sec-websocket-protocol", PROTOCOL.parse()?);
        let config = WebSocketConfig::default()
            .read_buffer_size(FRAME)
            .write_buffer_size(0)
            .max_write_buffer_size(FRAME * 3)
            .max_frame_size(Some(FRAME))
            .max_message_size(Some(FRAME));
        let (socket, response) = tokio_tungstenite::connect_async_tls_with_config(
            request,
            Some(config),
            true,
            Some(tls()?),
        )
        .await
        .map_err(|_| anyhow!("relay connection failed"))?;
        ensure!(
            response
                .headers()
                .get("sec-websocket-protocol")
                .is_some_and(|p| p == PROTOCOL)
                && !response.headers().contains_key("sec-websocket-extensions"),
            "relay protocol mismatch"
        );
        let mut link = Self::new(socket);
        link.write(first.encode()).await?;
        Ok(link)
    }
    async fn next(&mut self) -> Result<Message> {
        loop {
            let message = timeout_at(self.heard + SILENCE, self.socket.next())
                .await?
                .context("relay closed")??;
            self.heard = Instant::now();
            match message {
                Message::Ping(_) => timeout(STALL, self.socket.flush()).await??,
                Message::Pong(_) => (),
                Message::Close(_) => bail!("relay closed"),
                m => return Ok(m),
            }
        }
    }
    pub async fn control(&mut self) -> Result<Control> {
        match self.next().await? {
            Message::Binary(frame) => Control::parse(&frame),
            _ => bail!("expected relay control"),
        }
    }
    pub async fn binary(&mut self) -> Result<tokio_tungstenite::tungstenite::Bytes> {
        match self.next().await? {
            Message::Binary(b) => Ok(b),
            _ => bail!("expected encrypted data"),
        }
    }
    pub async fn write(&mut self, data: Vec<u8>) -> Result<()> {
        timeout(STALL, self.socket.send(Message::Binary(data.into()))).await??;
        Ok(())
    }
    pub async fn register(target: &Target, slot: &str, secret: &str) -> Result<Self> {
        Self::register_timed(target, slot, secret)
            .await
            .map(|(link, _)| link)
    }

    /// Measure the existing Register / Registered exchange, after TLS and WebSocket setup.
    pub async fn register_timed(
        target: &Target,
        slot: &str,
        secret: &str,
    ) -> Result<(Self, Duration)> {
        target.validate()?;
        timeout(STALL, async {
            let mut link = Self::dial(
                &target.origin,
                REGISTER_PATH,
                Control::Register {
                    slot: decode(slot)?,
                    secret: decode(secret)?,
                    route: decode(&target.route)?,
                },
            )
            .await?;
            // dial sets the inactivity clock immediately before sending Register.
            let sent = link.heard;
            ensure!(
                matches!(link.control().await?, Control::Registered),
                "registration rejected"
            );
            let elapsed = sent.elapsed();
            Ok((link, elapsed))
        })
        .await?
    }
    pub async fn accept(
        target: &Target,
        id: [u8; 16],
        ticket: [u8; 32],
        purpose: Purpose,
    ) -> Result<Self> {
        timeout(Duration::from_secs(8), async {
            let mut link = Self::dial(&target.origin, ACCEPT_PATH, Control::Accept { id, ticket }).await?;
            ensure!(
                matches!(link.control().await?, Control::Ready { id: got, purpose: p } if p == purpose && got == id),
                "match failed"
            );
            Ok(link)
        })
        .await?
    }
}

async fn initiate(target: &Target, key: &[u8; 32], inv: Option<&Invitation>) -> Result<Pairing> {
    target.validate()?;
    let purpose = if inv.is_some() {
        Purpose::Pair
    } else {
        Purpose::Rpc
    };
    let (mut link, id) = timeout(Duration::from_secs(18), async {
        let mut link = Link::dial(
            &target.origin,
            CONNECT_PATH,
            Control::Connect {
                route: decode(&target.route)?,
                purpose,
            },
        )
        .await?;
        let Control::Ready { id, purpose: p } = link.control().await? else {
            bail!("match failed")
        };
        ensure!(p == purpose, "purpose mismatch");
        Ok::<_, anyhow::Error>((link, id))
    })
    .await??;
    timeout(CRYPTO, async {
        let mut handshake = Handshake::initiator(target, key, &id, inv)?;
        link.write(handshake.write(inv)?).await?;
        handshake
            .read(&link.binary().await?)
            .map_err(|_| Untrusted)?;
        let fingerprint = handshake.fingerprint();
        let mut channel = handshake.split()?;
        link.write(channel.auth(&Auth::Confirm {})?).await?;
        Ok(Pairing {
            link,
            channel,
            fingerprint,
        })
    })
    .await?
}

pub async fn pair(invitation: Invitation, key: &[u8; 32]) -> Result<Pairing> {
    initiate(&invitation.target(), key, Some(&invitation)).await
}
pub struct Pairing {
    link: Link,
    channel: Channel,
    fingerprint: String,
}
impl Pairing {
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
    pub async fn finish(mut self) -> Result<String> {
        let cipher = timeout(Duration::from_secs(65), self.link.binary()).await??;
        self.channel.verify(&cipher)?.device(true)
    }
}
pub async fn connect(
    target: &Target,
    key: &[u8; 32],
    device_id: Option<&str>,
) -> Result<Connection> {
    let Pairing {
        mut link,
        mut channel,
        ..
    } = initiate(target, key, None).await?;
    let id = channel
        .verify(&timeout(CRYPTO, link.binary()).await??)
        .and_then(|a| a.device(false))
        .map_err(|_| Untrusted)?;
    ensure!(device_id.is_none_or(|expected| id == expected), Untrusted);
    let mut connection = Connection::new(link, channel, id);
    connection.budget = Some(memory::Pool::default().device("host"));
    Ok(connection)
}

pub enum Service {
    Defer,
    Consumed,
    Reply(Vec<u8>, Option<memory::Lease>),
}

pub trait ControlHandler {
    fn handle(
        &mut self,
        message: &[u8],
        can_reply: bool,
    ) -> impl Future<Output = Result<Service>> + Send;
    fn ready_reply(&mut self) -> Option<(Vec<u8>, Option<memory::Lease>)> {
        None
    }
}

/// A message or reply with the memory it holds.
type Held = (Vec<u8>, Option<memory::Lease>);

/// A message on its way out.
struct Outgoing<'a> {
    data: Cow<'a, [u8]>,
    /// What has gone.
    offset: usize,
}
impl<'a> Outgoing<'a> {
    fn new(data: impl Into<Cow<'a, [u8]>>) -> Result<Self> {
        let data = data.into();
        ensure!(
            !data.is_empty() && data.len() <= LIMIT,
            "invalid message size"
        );
        Ok(Self { data, offset: 0 })
    }
    fn unsent(&self) -> bool {
        self.offset < self.data.len()
    }
    fn fragment(&mut self, channel: &mut Channel, flow: &mut Flow) -> Result<Vec<u8>> {
        let cipher = channel.encode(&self.data, self.offset)?;
        self.offset += FRAGMENT;
        flow.wrote(cipher.len(), !self.unsent() && self.data.len() > FRAGMENT);
        Ok(cipher)
    }
}

pub struct Connection {
    pub budget: Option<memory::Budget>,
    input: Assembly,
    /// Messages that came while another one went out, for `recv`.
    arrived: VecDeque<Held>,
    queued: VecDeque<Outgoing<'static>>,
    link: Link,
    channel: Channel,
    device_id: String,
    expires: Instant,
}
impl Connection {
    pub fn new(link: Link, channel: Channel, device_id: String) -> Self {
        let now = Instant::now();
        Self {
            link,
            channel,
            device_id,
            expires: now + Duration::from_secs(86400),
            budget: None,
            arrived: VecDeque::new(),
            queued: VecDeque::new(),
            input: Assembly::default(),
        }
    }
    pub fn device_id(&self) -> &str {
        &self.device_id
    }
    /// When the peer was last heard. A large message counts with every record, so a heartbeat can
    /// tell a busy circuit from a dead one.
    pub fn heard_at(&self) -> Instant {
        self.link.heard
    }
    /// Wait for the loopback fixture's peer to write without draining its receive buffer.
    #[cfg(feature = "test-support")]
    pub async fn test_wait_readable(&self) -> Result<()> {
        let MaybeTlsStream::Plain(tcp) = self.link.socket.get_ref() else {
            bail!("expected plain test socket");
        };
        ensure!(tcp.peek(&mut [0]).await? != 0, "test peer closed");
        Ok(())
    }
    pub async fn send(&mut self, text: &str) -> Result<()> {
        self.send_bytes(&packet::from_json(text)?).await
    }
    /// Hands over a message that goes out while `recv` waits, after those before it. A picture
    /// takes a minute on a weak network, and what the host says meanwhile does not wait for it.
    pub fn queue(&mut self, message: Vec<u8>) -> Result<()> {
        self.queued.push_back(Outgoing::new(message)?);
        Ok(())
    }
    /// How many of the messages handed over last have not gone out whole. The host reads whole
    /// messages only, so none of these reached it if the connection ends now.
    pub fn unsent(&self) -> usize {
        self.queued.len()
    }
    /// The relay has not read all that was handed over. Until then the connection watches the
    /// progress by itself, and anything else it is asked to send waits behind that.
    pub fn busy(&self) -> bool {
        !self.queued.is_empty() || self.link.flow.outstanding()
    }
    /// Sends a message. What arrives meanwhile waits for `recv`.
    pub async fn send_bytes(&mut self, message: &[u8]) -> Result<()> {
        struct Later;
        impl ControlHandler for Later {
            async fn handle(&mut self, _: &[u8], _: bool) -> Result<Service> {
                Ok(Service::Defer)
            }
        }
        self.send_servicing(message, &mut Later).await
    }
    /// A large response must not prevent the host from receiving Stop. There
    /// is still exactly one writer and one Noise state. Only short, independent
    /// replies may pass between full fragments.
    pub async fn send_servicing(
        &mut self,
        message: &[u8],
        accept: &mut impl ControlHandler,
    ) -> Result<()> {
        let mut message = Outgoing::new(message)?;
        let mut reply = None;
        while message.unsent() || reply.is_some() || !self.queued.is_empty() || self.link.unflushed
        {
            if reply.is_none() && self.channel.can_reply() {
                reply = accept.ready_reply();
            }
            let Some(arrived) = self.turn(Some(&mut message), &mut reply).await? else {
                continue;
            };
            // Keep arrival order. Once a normal command waits for recv, so does
            // every control request after it.
            if self.arrived.is_empty() {
                match accept.handle(&arrived, self.channel.can_reply()).await? {
                    Service::Consumed => continue,
                    Service::Reply(data, lease) => {
                        reply = Some((data, lease));
                        continue;
                    }
                    Service::Defer => {}
                }
            }
            let mut lease = self.budget.as_ref().map(memory::Budget::lease);
            if let Some(held) = &mut lease {
                held.reserve(arrived.capacity())?;
            }
            self.arrived.push_back((arrived, lease));
        }
        Ok(())
    }

    /// Moves at most one frame each way once either can move. Always reads, because the relay's
    /// pings and its answers come between the messages. Everything that is under way stays in the
    /// connection, so a caller may stop waiting. A failure ends the connection.
    async fn turn(
        &mut self,
        mut message: Option<&mut Outgoing<'_>>,
        reply: &mut Option<Held>,
    ) -> Result<Option<Vec<u8>>> {
        let deadline = [
            Some(self.link.heard + SILENCE),
            self.link.flow.deadline(self.link.heard),
            self.input.deadline(),
        ];
        let deadline = deadline
            .into_iter()
            .flatten()
            .fold(self.expires, Instant::min);
        let moved = poll_fn(|cx| {
            let wrote = self.poll_write(cx, message.as_deref_mut(), reply)?;
            // The next message may bring another reply, and only one waits at a time.
            let read = match reply {
                Some(_) => Poll::Pending,
                None => self.poll_read(cx),
            };
            match read {
                Poll::Pending if wrote => Poll::Ready(Ok(None)),
                read => read,
            }
        });
        timeout_at(deadline, moved).await?
    }

    /// Whether a frame went out, or the socket got rid of the last ones.
    fn poll_write(
        &mut self,
        cx: &mut Task<'_>,
        message: Option<&mut Outgoing<'_>>,
        reply: &mut Option<Held>,
    ) -> Result<bool> {
        let Link {
            socket,
            flow,
            unflushed,
            ..
        } = &mut self.link;
        if socket.poll_ready_unpin(cx)?.is_pending() {
            return Ok(false);
        }
        let now = Instant::now();
        let waiting = !self.queued.is_empty() || message.as_ref().is_some_and(|m| m.unsent());
        let frame = if let Some(ping) = flow.ask(now) {
            Message::Ping(ping)
        } else if let Some((data, _lease)) = reply.take() {
            let cipher = self.channel.encode_reply(&data)?;
            flow.wrote(cipher.len(), false);
            Message::Binary(cipher.into())
        } else if waiting && flow.open(now) {
            let cipher = if let Some(first) = self.queued.front_mut() {
                let cipher = first.fragment(&mut self.channel, flow)?;
                if !first.unsent() {
                    self.queued.pop_front();
                }
                cipher
            } else {
                let message = message.context("nothing to send")?;
                message.fragment(&mut self.channel, flow)?
            };
            Message::Binary(cipher.into())
        } else {
            if !*unflushed {
                return Ok(false);
            }
            *unflushed = socket.poll_flush_unpin(cx)?.is_pending();
            return Ok(!*unflushed);
        };
        socket.start_send_unpin(frame)?;
        *unflushed = true;
        Ok(true)
    }

    /// Takes in one frame. Returns the message that it completes.
    fn poll_read(&mut self, cx: &mut Task<'_>) -> Poll<Result<Option<Vec<u8>>>> {
        let frame = ready!(self.link.socket.poll_next_unpin(cx)).context("relay closed")??;
        let now = Instant::now();
        self.link.heard = now;
        Poll::Ready(match frame {
            Message::Binary(cipher) => {
                self.input
                    .accept(&mut self.channel, self.budget.as_ref(), &cipher)
            }
            // The socket has the answer ready and sends it with the next frame or flush.
            Message::Ping(_) => {
                self.link.unflushed = true;
                Ok(None)
            }
            Message::Pong(position) => {
                self.link.flow.answer(&position, now);
                Ok(None)
            }
            Message::Close(_) => Err(anyhow!("relay closed")),
            _ => Err(anyhow!("expected encrypted data")),
        })
    }

    pub async fn recv(&mut self) -> Result<String> {
        let (kind, id, body) = self.recv_packet().await?;
        Ok(serde_json::to_string(&packet::value(kind, id, body)?)?)
    }
    /// Receives the next message, and sends what was queued.
    pub async fn recv_bytes(&mut self) -> Result<Vec<u8>> {
        loop {
            if let Some((message, _lease)) = self.arrived.pop_front() {
                return Ok(message);
            }
            if let Some(message) = self.turn(None, &mut None).await? {
                return Ok(message);
            }
        }
    }

    pub async fn recv_packet(&mut self) -> Result<(packet::Kind, u64, Vec<u8>)> {
        packet::split(self.recv_bytes().await?)
    }
}

/// Keep the assembler, the input lease and the deadlines across select cancellation.
#[derive(Default)]
struct Assembly {
    lease: Option<memory::Lease>,
    size: usize,
    /// When the first and the last fragment came.
    times: Option<(Instant, Instant)>,
}
impl Assembly {
    fn deadline(&self) -> Option<Instant> {
        self.times
            .map(|(start, progress)| (progress + SILENCE).min(start + patience(self.size)))
    }
    fn accept(
        &mut self,
        channel: &mut Channel,
        budget: Option<&memory::Budget>,
        cipher: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        if let Some(message) = channel.decode_response(cipher)? {
            if !channel.assembling() {
                *self = Self::default();
            }
            return Ok(Some(message));
        }
        self.size = channel.total();
        if self.times.is_none()
            && let Some(budget) = budget
        {
            let mut lease = budget.lease();
            lease.reserve(channel.assembly_capacity())?;
            self.lease = Some(lease);
        }
        let now = Instant::now();
        self.times.get_or_insert((now, now)).1 = now;
        Ok(None)
    }
}
