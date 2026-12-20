use anyhow::{Result, bail, ensure};
use arco_relay_wire::FRAME;
use serde::{Deserialize, Serialize};

pub use arco_relay_wire::PAYLOAD as FRAGMENT;
pub const LIMIT: usize = 32 * 1024 * 1024;
// Priority replies are an endpoint convention inside opaque relay frames.
pub const PRIORITY_LIMIT: usize = 4 * 1024;
const _: () = assert!(PRIORITY_LIMIT < FRAGMENT);
const TAG: usize = 16;
const PREFIX: usize = 4;
const AUTH_LIMIT: usize = 1024;
#[cfg(test)]
mod tests;

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Auth {
    Confirm {},
    Paired {
        device_id: String,
    },
    Accepted {
        device_id: String,
        parent_id: String,
    },
    Error {},
}
impl Auth {
    pub fn device(self, pair: bool) -> Result<String> {
        match self {
            Self::Paired { device_id } if pair => Ok(device_id),
            Self::Accepted {
                device_id,
                parent_id,
            } if !pair => {
                arco_relay_wire::decode::<16>(&parent_id)?;
                Ok(device_id)
            }
            _ => bail!("authentication denied"),
        }
    }
}

/// One ordered WebSocket per Noise session. The AEAD counter authenticates
/// record order. The first record in each direction is reserved for auth.
/// Only the first record of a multi-record message has a length prefix.
pub struct Channel {
    noise: snow::TransportState,
    sending: Option<(usize, usize)>,
    total: usize,
    input: Vec<u8>,
}

impl Channel {
    pub(super) fn new(noise: snow::TransportState) -> Self {
        Self {
            noise,
            sending: None,
            total: 0,
            input: Vec::new(),
        }
    }

    pub fn total(&self) -> usize {
        self.total
    }
    pub fn assembly_capacity(&self) -> usize {
        self.total + TAG
    }

    pub fn assembling(&self) -> bool {
        !self.input.is_empty()
    }

    // With more than one fragment left, the next ordinary record must be full.
    // A short authenticated response can therefore pass without a second buffer
    // for the bulk transfer or a change to the last fragment's interpretation.
    pub fn can_reply(&self) -> bool {
        self.sending
            .is_some_and(|(size, offset)| size - offset > FRAGMENT)
    }

    pub fn encode_reply(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        self.ready()?;
        ensure!(
            self.can_reply() && self.noise.sending_nonce() < u32::MAX as u64,
            "unexpected reply"
        );
        check_priority(data)?;
        self.seal(data)
    }

    pub fn decode_response(&mut self, cipher: &[u8]) -> Result<Option<Vec<u8>>> {
        if self.assembling()
            && self.total - self.input.len() > FRAGMENT
            && cipher.len() <= PRIORITY_LIMIT + TAG
        {
            self.ready()?;
            ensure!(
                cipher.len() > TAG && self.noise.receiving_nonce() < u32::MAX as u64,
                "invalid reply"
            );
            let mut plain = vec![0; cipher.len()];
            let n = self.noise.read_message(cipher, &mut plain)?;
            plain.truncate(n);
            check_priority(&plain)?;
            return Ok(Some(plain));
        }
        self.decode_bytes(cipher)
    }

    pub fn auth(&mut self, msg: &Auth) -> Result<Vec<u8>> {
        ensure!(self.noise.sending_nonce() == 0, "already authenticated");
        let data = serde_json::to_vec(msg)?;
        ensure!(data.len() <= AUTH_LIMIT, "oversized auth record");
        self.seal(&data)
    }

    pub fn verify(&mut self, cipher: &[u8]) -> Result<Auth> {
        ensure!(self.noise.receiving_nonce() == 0, "already authenticated");
        ensure!(
            (TAG + 1..=AUTH_LIMIT + TAG).contains(&cipher.len()),
            "invalid auth record"
        );
        let mut plain = [0; AUTH_LIMIT + TAG];
        let n = self.noise.read_message(cipher, &mut plain)?;
        Ok(serde_json::from_slice(&plain[..n])?)
    }

    fn seal(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        let mut cipher = vec![0; data.len() + TAG];
        self.noise.write_message(data, &mut cipher)?;
        Ok(cipher)
    }

    pub fn encode(&mut self, data: &[u8], offset: usize) -> Result<Vec<u8>> {
        self.ready()?;
        ensure!(
            self.noise.sending_nonce() < u32::MAX as u64,
            "renew session"
        );
        ensure!(
            !data.is_empty() && data.len() <= LIMIT && offset < data.len(),
            "invalid message size"
        );
        ensure!(
            match self.sending {
                None => offset == 0,
                Some(expected) => expected == (data.len(), offset),
            },
            "unexpected fragment"
        );
        let end = (offset + FRAGMENT).min(data.len());
        let cipher = if offset == 0 && end < data.len() {
            self.first_fragment(data)?
        } else {
            self.seal(&data[offset..end])?
        };
        self.sending = (end < data.len()).then_some((data.len(), end));
        Ok(cipher)
    }

    #[inline(never)]
    fn first_fragment(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        let mut buf = [0; FRAGMENT + PREFIX];
        buf[..PREFIX].copy_from_slice(&(data.len() as u32).to_be_bytes());
        buf[PREFIX..].copy_from_slice(&data[..FRAGMENT]);
        self.seal(&buf)
    }

    fn ready(&self) -> Result<()> {
        ensure!(
            self.noise.sending_nonce() != 0 && self.noise.receiving_nonce() != 0,
            "authentication required"
        );
        Ok(())
    }

    /// Any error is terminal. The caller must discard the connection.
    pub fn decode(&mut self, cipher: &[u8]) -> Result<Option<String>> {
        self.decode_bytes(cipher)?
            .map(|bytes| String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("invalid UTF-8")))
            .transpose()
    }

    pub fn decode_bytes(&mut self, cipher: &[u8]) -> Result<Option<Vec<u8>>> {
        self.ready()?;
        ensure!(
            self.noise.receiving_nonce() < u32::MAX as u64,
            "renew session"
        );
        ensure!((TAG + 1..=FRAME).contains(&cipher.len()), "invalid frame");
        if self.input.is_empty() {
            // The full wire size is reserved for the length-prefixed first
            // fragment. Authenticate its length before reserving any more RAM.
            ensure!(
                cipher.len() <= FRAGMENT + TAG || cipher.len() == FRAME,
                "invalid record size"
            );
            let mut plain = vec![0; cipher.len()];
            let n = self.noise.read_message(cipher, &mut plain)?;
            if cipher.len() != FRAME {
                plain.truncate(n);
                self.total = n;
                return Ok(Some(plain));
            }
            self.total = u32::from_be_bytes(plain[..PREFIX].try_into().unwrap()) as usize;
            ensure!(
                (FRAGMENT + 1..=LIMIT).contains(&self.total),
                "invalid logical size"
            );
            plain.copy_within(PREFIX..n, 0);
            plain.truncate(FRAGMENT);
            self.input = plain;
            return Ok(None);
        }

        let offset = self.input.len();
        let remaining = self.total - offset;
        ensure!(
            cipher.len() == remaining.min(FRAGMENT) + TAG,
            "unexpected fragment size"
        );
        // Give ring space for the authentication tag so it can open in place.
        let required = offset + cipher.len();
        if self.input.capacity() < required {
            // The authenticated length has passed admission before fragment two.
            // Grow once instead of moving the assembled prefix at every doubling.
            self.input.try_reserve_exact(self.total + TAG - offset)?;
        }
        self.input.resize(required, 0);
        let n = self.noise.read_message(cipher, &mut self.input[offset..])?;
        self.input.truncate(offset + n);
        if self.input.len() < self.total {
            return Ok(None);
        }
        Ok(Some(std::mem::take(&mut self.input)))
    }
}

fn check_priority(data: &[u8]) -> Result<()> {
    ensure!(
        (10..=PRIORITY_LIMIT).contains(&data.len())
            && data
                .last()
                .is_some_and(|&kind| kind == crate::packet::Kind::Reply as u8
                    || kind == crate::packet::Kind::Error as u8),
        "expected small RPC reply"
    );
    Ok(())
}
