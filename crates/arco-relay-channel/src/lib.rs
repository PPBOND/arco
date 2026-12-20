#![forbid(unsafe_code)]

pub mod packet;
mod record;
pub use record::*;
#[cfg(feature = "wasm")]
mod wasm;

use anyhow::{Context, Result, ensure};
use arco_relay_wire::{Purpose, decode, encode, random};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    pub origin: String,
    pub route: String,
    pub host_key: String,
}
impl Target {
    pub fn validate(&self) -> Result<()> {
        ensure!(origin(&self.origin)? == self.origin, "noncanonical origin");
        decode::<24>(&self.route)?;
        decode::<32>(&self.host_key)?;
        Ok(())
    }
}
pub fn origin(raw: &str) -> Result<String> {
    let url = url::Url::parse(raw)?;
    ensure!(
        url.scheme() == "https"
            && url.host().is_some()
            && raw.is_ascii()
            && !raw.contains(['@', '\\'])
            && raw.bytes().all(|c| c.is_ascii_graphic())
            && raw
                .split_once("://")
                .is_some_and(|(_, s)| !s.strip_suffix('/').unwrap_or(s).contains('/'))
            && url.path() == "/"
            && url.fragment().is_none()
            && url.query().is_none(),
        "invalid relay origin"
    );
    Ok(url.origin().ascii_serialization())
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Invitation {
    v: u8,
    pub origin: String,
    pub route: String,
    pub host_key: String,
    pub invite_id: String,
    psk: String,
    pub expires_at: u64,
}
impl Invitation {
    pub fn create(target: Target, expires_at: u64) -> Result<Self> {
        target.validate()?;
        Ok(Self {
            v: 1,
            origin: target.origin,
            route: target.route,
            host_key: target.host_key,
            invite_id: random::<16>()?,
            psk: random::<32>()?,
            expires_at,
        })
    }
    pub fn package(&self) -> Result<String> {
        let package = format!("ARCO1.{}", encode(serde_json::to_vec(self)?));
        ensure!(package.len() <= 2048, "invitation too large");
        Ok(package)
    }
    pub fn parse(raw: &str) -> Result<Self> {
        ensure!(raw.len() <= 2048, "invitation too large");
        let data =
            arco_relay_wire::unpack(raw.strip_prefix("ARCO1.").context("invalid invitation")?)?;
        let mut inv: Self =
            serde_json::from_slice(&data).map_err(|_| anyhow::anyhow!("invalid invitation"))?;
        #[cfg(target_arch = "wasm32")]
        let now = js_sys::Date::now() as u64;
        #[cfg(not(target_arch = "wasm32"))]
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis() as u64;
        ensure!(
            inv.v == 1 && inv.expires_at > now,
            "expired or unsupported invitation"
        );
        inv.origin = origin(&inv.origin)?;
        inv.target().validate()?;
        decode::<16>(&inv.invite_id)?;
        decode::<32>(&inv.psk)?;
        Ok(inv)
    }
    pub fn target(&self) -> Target {
        Target {
            origin: self.origin.clone(),
            route: self.route.clone(),
            host_key: self.host_key.clone(),
        }
    }
}
#[derive(Clone, Copy)]
#[repr(u8)]
enum Suite {
    ChaCha = 1,
    Aes = 2,
}

impl Suite {
    fn preferred() -> Self {
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("aes") && std::is_x86_feature_detected!("pclmulqdq") {
            return Self::Aes;
        }
        #[cfg(target_arch = "aarch64")]
        if std::arch::is_aarch64_feature_detected!("aes") {
            return Self::Aes;
        }
        Self::ChaCha
    }

    fn builder<'a>(self, pairing: bool) -> Result<snow::Builder<'a>> {
        let name = match (self, pairing) {
            (Self::ChaCha, false) => "Noise_IK_25519_ChaChaPoly_SHA256",
            (Self::ChaCha, true) => "Noise_IKpsk1_25519_ChaChaPoly_SHA256",
            (Self::Aes, false) => "Noise_IK_25519_AESGCM_SHA256",
            (Self::Aes, true) => "Noise_IKpsk1_25519_AESGCM_SHA256",
        };
        #[cfg(target_arch = "wasm32")]
        {
            Ok(snow::Builder::new(name.parse()?))
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            // ring handles AEAD, SHA-256 and randomness. Snow supplies X25519.
            use snow::resolvers::{DefaultResolver, FallbackResolver, RingResolver};
            let resolver = FallbackResolver::new(Box::new(RingResolver), Box::new(DefaultResolver));
            Ok(snow::Builder::with_resolver(
                name.parse()?,
                Box::new(resolver),
            ))
        }
    }
}

pub fn generate_keypair() -> Result<([u8; 32], String)> {
    let keys = Suite::preferred().builder(false)?.generate_keypair()?;
    Ok((
        keys.private.try_into().ok().context("invalid key")?,
        encode(keys.public),
    ))
}

pub fn generate_key() -> Result<[u8; 32]> {
    Ok(generate_keypair()?.0)
}

pub struct Handshake {
    state: snow::HandshakeState,
    selector: Option<u8>,
}

impl Handshake {
    pub fn initiator(
        target: &Target,
        key: &[u8; 32],
        id: &[u8; 16],
        inv: Option<&Invitation>,
    ) -> Result<Self> {
        Self::start(target, key, id, inv, true, Suite::preferred())
    }

    /// Consume the first byte after the optional invitation ID. The prologue
    /// authenticates the selection. Never retry another suite on failure.
    pub fn responder<'a>(
        target: &Target,
        key: &[u8; 32],
        id: &[u8; 16],
        inv: Option<&Invitation>,
        first: &'a [u8],
    ) -> Result<(Self, &'a [u8])> {
        let (&tag, msg) = first.split_first().context("missing cipher suite")?;
        let suite = match tag {
            1 => Suite::ChaCha,
            2 => Suite::Aes,
            _ => anyhow::bail!("unsupported cipher suite"),
        };
        Ok((Self::start(target, key, id, inv, false, suite)?, msg))
    }

    fn start(
        target: &Target,
        key: &[u8; 32],
        id: &[u8; 16],
        inv: Option<&Invitation>,
        initiator: bool,
        suite: Suite,
    ) -> Result<Self> {
        target.validate()?;
        const LABEL: &[u8] = b"arco-relay/v3";
        let mut prologue = Vec::with_capacity(LABEL.len() + 2 + 24 + 16 + 16);
        prologue.extend_from_slice(LABEL);
        prologue.push(suite as u8);
        prologue.push(if inv.is_some() {
            Purpose::Pair
        } else {
            Purpose::Rpc
        } as u8);
        prologue.extend(decode::<24>(&target.route)?);
        prologue.extend_from_slice(id);
        let mut b = suite.builder(inv.is_some())?;
        let psk;
        if let Some(inv) = inv {
            ensure!(&inv.target() == target, "invitation mismatch");
            prologue.extend(decode::<16>(&inv.invite_id)?);
            psk = decode::<32>(&inv.psk)?;
            b = b.psk(1, &psk)?;
        }
        let b = b.local_private_key(key)?.prologue(&prologue)?;
        let state = if initiator {
            b.remote_public_key(&decode::<32>(&target.host_key)?)?
                .build_initiator()?
        } else {
            b.build_responder()?
        };
        Ok(Self {
            state,
            selector: initiator.then_some(suite as u8),
        })
    }

    pub fn write(&mut self, inv: Option<&Invitation>) -> Result<Vec<u8>> {
        let mut buf = vec![0; 1024];
        let mut start = 0;
        if let Some(inv) = inv {
            buf[..16].copy_from_slice(&decode::<16>(&inv.invite_id)?);
            start = 16;
        }
        if let Some(tag) = self.selector.take() {
            buf[start] = tag;
            start += 1;
        }
        let n = self.state.write_message(&[], &mut buf[start..])?;
        buf.truncate(n + start);
        Ok(buf)
    }
    pub fn read(&mut self, bytes: &[u8]) -> Result<()> {
        ensure!(
            bytes.len() <= 1024 && self.state.read_message(bytes, &mut [0; 1024])? == 0,
            "invalid handshake"
        );
        Ok(())
    }
    pub fn peer(&self) -> Result<String> {
        Ok(encode(
            self.state.get_remote_static().context("missing peer")?,
        ))
    }
    pub fn fingerprint(&self) -> String {
        self.state.get_handshake_hash()[..10]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| format!("{:02X}{:02X}", c[0], c[1]))
            .collect::<Vec<_>>()
            .join(" ")
    }
    pub fn split(self) -> Result<Channel> {
        Ok(Channel::new(self.state.into_transport_mode()?))
    }
}
