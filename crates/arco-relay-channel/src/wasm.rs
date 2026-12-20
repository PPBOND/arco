use super::*;
use arco_relay_wire::Control;
use wasm_bindgen::prelude::*;

fn failed(_: impl std::fmt::Debug) -> JsError {
    JsError::new("invalid relay message or state")
}

/// Read once at worker startup so the browser uses the native transport contract.
#[wasm_bindgen]
pub fn relay_transport() -> Result<JsValue, JsError> {
    use arco_relay_wire::{CONNECT_PATH, FRAME, PROTOCOL};
    serde_wasm_bindgen::to_value(&(PROTOCOL, CONNECT_PATH, FRAME)).map_err(failed)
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
    outbound: std::collections::VecDeque<(Vec<u8>, usize)>,
    queued: usize,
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
            outbound: Default::default(),
            queued: 0,
        })
    }
    pub fn connect(&self) -> Result<Vec<u8>, JsError> {
        Ok(Control::Connect {
            route: decode(&self.target.route).map_err(failed)?,
            purpose: self.purpose,
        }
        .encode())
    }
    pub fn ready(&mut self, frame: &[u8]) -> Result<Vec<u8>, JsError> {
        let Control::Ready { id, purpose } = Control::parse(frame).map_err(failed)? else {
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
    pub fn enqueue(&mut self, request: JsValue) -> Result<bool, JsError> {
        if !self.active || self.outbound.len() >= 32 {
            return Err(failed(()));
        }
        let req: arco_proto::rpc::RpcRequest =
            serde_wasm_bindgen::from_value(request).map_err(failed)?;
        let bytes = packet::request(req.id, &req.method, &req.params).map_err(failed)?;
        if self.queued + bytes.len() > 2 * LIMIT {
            return Err(failed(()));
        }
        self.queued += bytes.len();
        self.outbound.push_back((bytes, 0));
        Ok(self.outbound.len() == 1)
    }
    pub fn at_boundary(&self) -> bool {
        self.outbound.front().is_none_or(|(_, offset)| *offset == 0)
    }
    pub fn next_fragment(&mut self) -> Result<Option<Vec<u8>>, JsError> {
        let Some((text, offset)) = self.outbound.front_mut() else {
            return Ok(None);
        };
        let channel = self.channel.as_mut().ok_or_else(|| failed(()))?;
        let bytes = channel.encode(text, *offset).map_err(failed)?;
        *offset += FRAGMENT;
        if *offset >= text.len() {
            self.queued -= text.len();
            self.outbound.pop_front();
        }
        Ok(Some(bytes))
    }
    pub fn assembling(&self) -> bool {
        self.channel.as_ref().is_some_and(Channel::assembling)
    }
    pub fn decode(&mut self, cipher: &[u8]) -> Result<JsValue, JsError> {
        if !self.active {
            return Err(failed(()));
        }
        let Some(bytes) = self
            .channel
            .as_mut()
            .ok_or_else(|| failed(()))?
            .decode_response(cipher)
            .map_err(failed)?
        else {
            return Ok(JsValue::UNDEFINED);
        };
        let (kind, id, body) = packet::split(bytes).map_err(failed)?;
        let value = packet::value(kind, id, body).map_err(failed)?;
        value
            .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
            .map_err(failed)
    }
}
