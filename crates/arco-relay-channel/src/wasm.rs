use super::*;
use arco_relay_wire::Control;
use wasm_bindgen::prelude::*;

fn failed(_: impl std::fmt::Debug) -> JsError {
    JsError::new("invalid relay message or state")
}
#[wasm_bindgen]
pub fn generate_key() -> Result<Vec<u8>, JsError> {
    Ok(super::generate_key().map_err(failed)?.to_vec())
}
#[wasm_bindgen]
pub fn parse_invitation(raw: &str) -> Result<String, JsError> {
    serde_json::to_string(&Invitation::parse(raw).map_err(failed)?.target()).map_err(failed)
}

#[wasm_bindgen]
pub struct RelayChannel {
    outbound: Option<(String, usize)>,
    target: Target,
    key: [u8; 32],
    inv: Option<Invitation>,
    purpose: Purpose,
    pending: Option<Handshake>,
    channel: Option<Channel>,
    fingerprint: String,
    active: bool,
}
#[wasm_bindgen]
impl RelayChannel {
    #[wasm_bindgen(constructor)]
    pub fn new(target: &str, key: &[u8], invitation: Option<String>) -> Result<Self, JsError> {
        let target: Target = serde_json::from_str(target).map_err(failed)?;
        target.validate().map_err(failed)?;
        let inv = invitation
            .as_deref()
            .map(Invitation::parse)
            .transpose()
            .map_err(failed)?;
        let purpose = if inv.is_some() {
            Purpose::Pair
        } else {
            Purpose::Rpc
        };
        Ok(Self {
            target,
            key: key.try_into().map_err(failed)?,
            inv,
            purpose,
            pending: None,
            channel: None,
            fingerprint: String::new(),
            active: false,
            outbound: None,
        })
    }
    pub fn connect(&self) -> Result<String, JsError> {
        serde_json::to_string(&Control::Connect {
            route: self.target.route.clone(),
            purpose: self.purpose,
        })
        .map_err(failed)
    }
    pub fn ready(&mut self, text: &str) -> Result<Vec<u8>, JsError> {
        let Control::Ready { id, purpose } = Control::parse(text).map_err(failed)? else {
            return Err(failed(()));
        };
        if purpose != self.purpose || self.pending.is_some() || self.channel.is_some() {
            return Err(failed(()));
        }
        let mut h = Handshake::initiator(&self.target, &self.key, &id, self.inv.as_ref())
            .map_err(failed)?;
        let data = h.write(self.inv.take().as_ref()).map_err(failed)?;
        self.pending = Some(h);
        Ok(data)
    }
    pub fn handshake(&mut self, cipher: &[u8]) -> Result<Vec<u8>, JsError> {
        let mut h = self.pending.take().ok_or_else(|| failed(()))?;
        h.read(cipher).map_err(failed)?;
        self.fingerprint = h.fingerprint();
        let mut channel = h.split().map_err(failed)?;
        let confirm = channel.auth(&Auth::Confirm {}).map_err(failed)?;
        self.channel = Some(channel);
        Ok(confirm)
    }
    pub fn fingerprint(&self) -> String {
        self.fingerprint.clone()
    }
    pub fn accept(&mut self, cipher: &[u8]) -> Result<String, JsError> {
        let pair = self.purpose == Purpose::Pair;
        let id = self
            .channel
            .as_mut()
            .ok_or_else(|| failed(()))?
            .verify(cipher)
            .and_then(|a| a.device(pair))
            .map_err(failed)?;
        self.active = !pair;
        Ok(id)
    }
    pub fn start_encode(&mut self, text: String) -> Result<(), JsError> {
        if !self.active || self.outbound.is_some() || text.is_empty() || text.len() > LIMIT {
            return Err(failed(()));
        }
        self.outbound = Some((text, 0));
        Ok(())
    }
    pub fn next_fragment(&mut self) -> Result<Option<Vec<u8>>, JsError> {
        let Some((text, offset)) = self.outbound.as_mut() else {
            return Ok(None);
        };
        let channel = self.channel.as_mut().ok_or_else(|| failed(()))?;
        let bytes = channel.encode(text.as_bytes(), *offset).map_err(failed)?;
        *offset += FRAGMENT;
        if *offset >= text.len() {
            self.outbound = None;
        }
        Ok(Some(bytes))
    }
    pub fn encode(&mut self, text: &str) -> Result<js_sys::Array, JsError> {
        if !self.active || self.outbound.is_some() || text.is_empty() {
            return Err(failed(()));
        }
        let channel = self.channel.as_mut().ok_or_else(|| failed(()))?;
        let output = js_sys::Array::new();
        for offset in (0..text.len()).step_by(FRAGMENT) {
            let bytes = channel.encode(text.as_bytes(), offset).map_err(failed)?;
            output.push(&js_sys::Uint8Array::from(bytes.as_slice()));
        }
        Ok(output)
    }
    pub fn decode(&mut self, cipher: &[u8]) -> Result<Option<String>, JsError> {
        if !self.active {
            return Err(failed(()));
        }
        self.channel
            .as_mut()
            .ok_or_else(|| failed(()))?
            .decode(cipher)
            .map_err(failed)
    }
}
