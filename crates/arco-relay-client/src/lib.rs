#![forbid(unsafe_code)]

pub use arco_relay_channel::{Invitation, Target, generate_key};
pub mod memory;
#[cfg(test)]
mod tests;
use anyhow::{Context, Result, bail, ensure};
use arco_relay_channel::{Auth, Channel, FRAGMENT, Handshake, LIMIT};
use arco_relay_wire::{Control, FRAME, PROTOCOL, Purpose};
use futures_util::{SinkExt, StreamExt};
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

pub struct Link(Socket, Instant);
impl Link {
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
        Ok((Self(a, Instant::now()), Self(b, Instant::now())))
    }
    async fn dial(origin: &str, path: &str, first: Control) -> Result<Self> {
        let origin = arco_relay_channel::origin(origin)?;
        let mut request = format!("wss://{}/v2/{path}", &origin[8..]).into_client_request()?;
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
        .map_err(|_| anyhow::anyhow!("relay connection failed"))?;
        ensure!(
            response
                .headers()
                .get("sec-websocket-protocol")
                .is_some_and(|p| p == PROTOCOL)
                && !response.headers().contains_key("sec-websocket-extensions"),
            "relay protocol mismatch"
        );
        let mut link = Self(socket, Instant::now());
        link.0
            .send(Message::Text(serde_json::to_string(&first)?.into()))
            .await?;
        Ok(link)
    }
    async fn next(&mut self) -> Result<Message> {
        loop {
            let message = timeout_at(self.1 + Duration::from_secs(65), self.0.next())
                .await?
                .context("relay closed")??;
            self.1 = Instant::now();
            match message {
                Message::Ping(_) => timeout(STALL, self.0.flush()).await??,
                Message::Pong(_) => (),
                Message::Close(_) => bail!("relay closed"),
                m => return Ok(m),
            }
        }
    }
    pub async fn control(&mut self) -> Result<Control> {
        match self.next().await? {
            Message::Text(t) => Control::parse(&t),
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
        timeout(STALL, self.0.send(Message::Binary(data.into()))).await??;
        Ok(())
    }
    pub async fn register(target: &Target, slot: String, secret: String) -> Result<Self> {
        Self::register_timed(target, slot, secret)
            .await
            .map(|(link, _)| link)
    }

    /// Measure the existing Register / Registered exchange, after TLS and WebSocket setup.
    pub async fn register_timed(
        target: &Target,
        slot: String,
        secret: String,
    ) -> Result<(Self, Duration)> {
        target.validate()?;
        timeout(STALL, async {
            let mut link = Self::dial(
                &target.origin,
                "control",
                Control::Register {
                    slot,
                    secret,
                    route: target.route.clone(),
                },
            )
            .await?;
            // dial sets the inactivity clock immediately before sending Register.
            let sent = link.1;
            ensure!(
                matches!(link.control().await?, Control::Registered { .. }),
                "registration rejected"
            );
            let elapsed = sent.elapsed();
            Ok((link, elapsed))
        })
        .await?
    }
    pub async fn accept(
        target: &Target,
        id: &str,
        ticket: String,
        purpose: Purpose,
    ) -> Result<Self> {
        timeout(Duration::from_secs(8),async{
            let mut link=Self::dial(&target.origin,"accept",Control::Accept{id:id.into(),ticket}).await?;
            ensure!(matches!(link.control().await?,Control::Ready{id:got,purpose:p} if p==purpose && got==id),"match failed");
            Ok(link)
        }).await?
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
            "connect",
            Control::Connect {
                route: target.route.clone(),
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
    Ok(Connection::new(link, channel, id))
}

pub struct Connection {
    pub budget: Option<memory::Budget>,
    input: Option<memory::Lease>,
    link: Link,
    channel: Channel,
    device_id: String,
    expires: Instant,
    started: Option<Instant>,
    progress: Instant,
}
impl Connection {
    pub fn new(link: Link, channel: Channel, device_id: String) -> Self {
        let now = Instant::now();
        Self {
            link,
            channel,
            device_id,
            expires: now + Duration::from_secs(86400),
            started: None,
            budget: None,
            input: None,
            progress: now,
        }
    }
    pub fn device_id(&self) -> &str {
        &self.device_id
    }
    pub async fn send(&mut self, text: &str) -> Result<()> {
        ensure!(
            !text.is_empty() && text.len() <= LIMIT,
            "invalid message size"
        );
        timeout_at(
            self.expires.min(Instant::now() + Duration::from_secs(120)),
            async {
                for offset in (0..text.len()).step_by(FRAGMENT) {
                    self.link
                        .write(self.channel.encode(text.as_bytes(), offset)?)
                        .await?;
                }
                Ok(())
            },
        )
        .await?
    }
    // Keep the assembler and deadlines on the connection across select! cancellation.
    pub async fn recv(&mut self) -> Result<String> {
        loop {
            let deadline = self.started.map_or(self.expires, |start| {
                self.expires
                    .min(self.progress + STALL)
                    .min(start + Duration::from_secs(120))
            });
            let cipher = timeout_at(deadline, self.link.binary()).await??;
            if let Some(message) = self.channel.decode(&cipher)? {
                self.started = None;
                self.input = None;
                return Ok(message);
            }
            if self.started.is_none()
                && let Some(budget) = &self.budget
            {
                let mut lease = budget.lease();
                lease.reserve(self.channel.total())?;
                self.input = Some(lease);
            }
            self.progress = Instant::now();
            self.started.get_or_insert(self.progress);
        }
    }
}
