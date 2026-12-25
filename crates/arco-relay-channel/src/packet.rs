//! Binary RPC inside authenticated records. The final byte selects the body;
//! replies have the little-endian request ID immediately before it. Appending
//! this trailer lets each endpoint retain its own asset allocation.
use super::LIMIT;
use anyhow::{Result, bail, ensure};
use arco_proto::{
    ThreadEvent,
    rpc::{RpcRequest, ServerEvent},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::io::Write;

pub const ASSET_LIMIT: usize = 2 * 1024 * 1024;
const REQUEST: u8 = 0;
const PRESENCE: u8 = 6;
const PING: u8 = 7;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[repr(u8)]
pub enum Kind {
    Reply = 1,
    Error = 2,
    Event = 3,
    Asset = 4,
    Delta = 5,
    Catalog = 8,
}
/// Wraps another packet in raw deflate, for a client whose hello says that it reads one.
const DEFLATED: u8 = 9;

pub fn write(out: &mut impl Write, value: &impl Serialize) -> Result<()> {
    value.serialize(&mut rmp_serde::Serializer::new(out).with_struct_map())?;
    Ok(())
}

pub fn write_catalog(
    out: &mut impl Write,
    page: &arco_proto::rpc::ThreadsListResult,
    id: u64,
) -> Result<()> {
    if page.threads.iter().any(|t| {
        t.can_accept_direct_input.is_some()
            || t.parent_led
            || t.after_answer.is_some()
            || t.last_turn.is_some()
    }) {
        // Older v3 peers know the fixed-width catalogue. Their generic reply reader also
        // accepts named maps and carries the additional field without a protocol upgrade.
        write(&mut *out, page)?;
        return finish(out, Kind::Reply, id);
    }
    // Keep the original compact layout for ordinary catalogue pages.
    page.serialize(&mut rmp_serde::Serializer::new(&mut *out))?;
    finish(out, Kind::Catalog, id)
}

pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let mut reader = rmp_serde::Deserializer::from_read_ref(bytes);
    reader.set_max_depth(128);
    Ok(serde::Deserialize::deserialize(&mut reader)?)
}

pub fn from_json(text: &str) -> Result<Vec<u8>> {
    let req: RpcRequest = serde_json::from_str(text)?;
    request(req.id, &req.method, &req.params)
}

pub fn request(id: u64, method: &str, params: &Value) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(128);
    if method == "app.presence"
        && let Some(map) = params.as_object()
        && map.len() == 1
        && let Some(visible) = params["visible"].as_bool()
    {
        out.push(visible.into());
        out.extend_from_slice(&id.to_le_bytes());
        out.push(PRESENCE);
    } else if method == "app.ping" && params.as_object().is_some_and(|v| v.is_empty()) {
        out.extend_from_slice(&id.to_le_bytes());
        out.push(PING);
    } else {
        write(&mut out, &(method, params))?;
        out.extend_from_slice(&id.to_le_bytes());
        out.push(REQUEST);
    }
    ensure!(out.len() <= LIMIT, "request too large");
    Ok(out)
}

fn trailer(bytes: &[u8]) -> Result<(u8, u64, &[u8])> {
    ensure!((9..=LIMIT).contains(&bytes.len()), "invalid RPC size");
    let (body, tail) = bytes.split_at(bytes.len() - 9);
    Ok((tail[8], u64::from_le_bytes(tail[..8].try_into()?), body))
}

pub fn parse_request(bytes: &[u8]) -> Result<RpcRequest> {
    let (kind, id, body) = trailer(bytes)?;
    let (method, params) = match kind {
        PRESENCE if matches!(body, [0] | [1]) => {
            ("app.presence".into(), json!({"visible":body[0]!=0}))
        }
        PING if body.is_empty() => ("app.ping".into(), json!({})),
        REQUEST => {
            let mut reader = rmp_serde::Deserializer::new(std::io::Cursor::new(body));
            reader.set_max_depth(128);
            let pair = <(String, Value) as serde::Deserialize>::deserialize(&mut reader)?;
            ensure!(reader.position() == body.len() as u64, "trailing RPC input");
            pair
        }
        _ => bail!("invalid RPC request"),
    };
    Ok(RpcRequest { id, method, params })
}

pub fn finish(out: &mut impl Write, kind: Kind, id: u64) -> Result<()> {
    out.write_all(&id.to_le_bytes())?;
    out.write_all(&[kind as u8])?;
    Ok(())
}

/// The packet in raw deflate, when that makes it clearly smaller. A conversation is mostly text and
/// takes a fraction of its size on the way. Assets are compressed already.
#[cfg(not(target_arch = "wasm32"))]
pub fn deflate(packet: &[u8]) -> Option<Vec<u8>> {
    const OVER: usize = 1024;
    const LEVEL: u8 = 3;
    if packet.len() <= OVER || packet.last() == Some(&(Kind::Asset as u8)) {
        return None;
    }
    let mut out = miniz_oxide::deflate::compress_to_vec(packet, LEVEL);
    if out.len() + 9 > packet.len() / 10 * 9 {
        return None;
    }
    wrap(&mut out);
    Some(out)
}

/// The packet inside has the request ID, so the wrapper has none.
#[cfg(not(target_arch = "wasm32"))]
fn wrap(deflated: &mut Vec<u8>) {
    deflated.extend_from_slice(&0_u64.to_le_bytes());
    deflated.push(DEFLATED);
}

fn inflate(bytes: Vec<u8>) -> Result<Vec<u8>> {
    let (tag, _, body) = trailer(&bytes)?;
    if tag != DEFLATED {
        return Ok(bytes);
    }
    let packet = miniz_oxide::inflate::decompress_to_vec_with_limit(body, LIMIT)
        .map_err(|_| anyhow::anyhow!("invalid compressed RPC"))?;
    ensure!(packet.last() != Some(&DEFLATED), "nested compressed RPC");
    Ok(packet)
}

pub fn split(bytes: Vec<u8>) -> Result<(Kind, u64, Vec<u8>)> {
    let mut bytes = inflate(bytes)?;
    let (tag, id, body) = trailer(&bytes)?;
    let kind = match tag {
        1 => Kind::Reply,
        2 => Kind::Error,
        3 if id == 0 => Kind::Event,
        4 => Kind::Asset,
        5 => Kind::Delta,
        8 => Kind::Catalog,
        _ => bail!("invalid RPC response"),
    };
    ensure!(!body.is_empty(), "missing RPC body");
    bytes.truncate(body.len());
    Ok((kind, id, bytes))
}

pub fn write_event(out: &mut impl Write, event: &ServerEvent) -> Result<()> {
    if let ServerEvent::Thread {
        thread_id,
        seq,
        event: ThreadEvent::TextDelta { item_id, delta },
    } = event
    {
        for field in [thread_id, item_id, delta] {
            out.write_all(&u32::try_from(field.len())?.to_le_bytes())?;
            out.write_all(field.as_bytes())?;
        }
        finish(out, Kind::Delta, *seq)
    } else {
        write(out, event)?;
        finish(out, Kind::Event, 0)
    }
}

pub fn event(kind: Kind, seq: u64, body: &[u8]) -> Result<ServerEvent> {
    if kind == Kind::Event {
        return decode(body);
    }
    ensure!(kind == Kind::Delta, "expected event");
    let (thread_id, item_id, delta) = delta_fields(body)?;
    Ok(ServerEvent::Thread {
        thread_id: thread_id.to_owned(),
        seq,
        event: ThreadEvent::TextDelta {
            item_id: item_id.to_owned(),
            delta: delta.to_owned(),
        },
    })
}

fn delta_fields(mut body: &[u8]) -> Result<(&str, &str, &str)> {
    fn field<'a>(buf: &mut &'a [u8]) -> Result<&'a str> {
        let Some((len, rest)) = buf.split_at_checked(4) else {
            bail!("missing field size")
        };
        let Some((s, tail)) = rest.split_at_checked(u32::from_le_bytes(len.try_into()?) as usize)
        else {
            bail!("short field")
        };
        *buf = tail;
        Ok(std::str::from_utf8(s)?)
    }
    let thread_id = field(&mut body)?;
    let item_id = field(&mut body)?;
    let delta = field(&mut body)?;
    ensure!(body.is_empty(), "trailing delta bytes");
    Ok((thread_id, item_id, delta))
}

#[derive(Debug, PartialEq)]
pub struct Asset {
    pub data: Vec<u8>,
    pub mime_type: String,
    pub size_bytes: u64,
}

impl Asset {
    pub fn into_packet(mut self, id: u64) -> Result<Vec<u8>> {
        ensure!(self.data.len() <= ASSET_LIMIT, "oversized asset");
        let len = u8::try_from(self.mime_type.len())?;
        self.data.extend_from_slice(self.mime_type.as_bytes());
        self.data.push(len);
        self.data.extend_from_slice(&self.size_bytes.to_le_bytes());
        finish(&mut self.data, Kind::Asset, id)?;
        Ok(self.data)
    }

    pub fn parse(mut data: Vec<u8>) -> Result<Self> {
        ensure!(data.len() >= 9, "missing asset metadata");
        let end = data.len() - 8;
        let size_bytes = u64::from_le_bytes(data[end..].try_into()?);
        let mime_len = data[end - 1] as usize;
        ensure!(mime_len > 0 && end > mime_len, "invalid asset type");
        let start = end - 1 - mime_len;
        ensure!(
            start <= ASSET_LIMIT && start as u64 <= size_bytes && size_bytes <= 64 * 1024 * 1024,
            "invalid asset size"
        );
        let mime_type = std::str::from_utf8(&data[start..end - 1])?.to_owned();
        data.truncate(start);
        Ok(Self {
            data,
            mime_type,
            size_bytes,
        })
    }
}

pub fn value(kind: Kind, id: u64, body: Vec<u8>) -> Result<Value> {
    match kind {
        Kind::Catalog => {
            let page: arco_proto::rpc::ThreadsListResult = decode(&body)?;
            Ok(json!({"id":id, "result":page}))
        }
        Kind::Event => decode(&body),
        Kind::Delta => {
            // The Web bridge needs only these fields. Pulling every typed
            // ServerEvent serializer into WASM adds megabytes of code.
            let (thread_id, item_id, delta) = delta_fields(&body)?;
            Ok(
                json!({"event":"thread.event","data":{"threadId":thread_id,"seq":id,
                "event":{"type":"text_delta","itemId":item_id,"delta":delta}}}),
            )
        }
        Kind::Reply | Kind::Error => {
            let mut result = json!({"id":id});
            result[if kind == Kind::Reply {
                "result"
            } else {
                "error"
            }] = decode(&body)?;
            Ok(result)
        }
        Kind::Asset => {
            use base64::{Engine, engine::general_purpose::STANDARD};
            let asset = Asset::parse(body)?;
            Ok(
                json!({"id":id,"result":{"mimeType":asset.mime_type,"base64":STANDARD.encode(asset.data),"sizeBytes":asset.size_bytes}}),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_round_trip_preserves_params_and_rejects_truncation() -> Result<()> {
        for (method, params) in [
            (
                "app.hello",
                json!({"clientName":"test","protocolVersion":1}),
            ),
            ("app.ping", json!({})),
            ("app.presence", json!({"visible":false})),
            ("app.presence", json!({"visible":true,"threadId":"private"})),
            (
                "threads.send",
                json!({"content":["你好","\n"],"recoverOnly":true,"secret":null}),
            ),
        ] {
            let bytes = request(u64::MAX, method, &params)?;
            let req = parse_request(&bytes)?;
            assert_eq!(req.method, method);
            assert_eq!(req.params, params);
            assert_eq!(req.id, u64::MAX);
            assert!(parse_request(&bytes[..8]).is_err());
        }
        assert!(parse_request(b"{\"id\":123,\"method\":\"app.ping\"}").is_err());
        let mut malformed = request(7, "threads.list", &json!({}))?;
        malformed.insert(malformed.len() - 9, 0);
        assert!(parse_request(&malformed).is_err());
        Ok(())
    }

    #[test]
    fn catalog_preserves_parent_and_empty_optional_fields() -> Result<()> {
        let page: arco_proto::rpc::ThreadsListResult = serde_json::from_value(json!({
            "threads":[{"id":"test:1","nativeId":"1","agentId":"test","title":"测试","updatedAt":17,
                "source":"desktop","status":"running","live":true,"resumable":true,
                "childCount":0,"archived":false,"parent":{"threadId":"test:2","confidence":"exact","delegated":true}}],
            "nextCursor":"next"
        }))?;
        let mut encoded = Vec::new();
        write_catalog(&mut encoded, &page, 42)?;
        let (kind, id, body) = split(encoded)?;
        assert_eq!(kind, Kind::Catalog);
        assert_eq!(value(kind, id, body)?, json!({"id":42,"result":page}));
        // The compact layout has no names, so a page with a later field takes the other one.
        let later: [fn(&mut arco_proto::ThreadSummary); 3] = [
            |thread| thread.can_accept_direct_input = Some(false),
            |thread| thread.after_answer = Some("Stop hook".into()),
            |thread| {
                thread.last_turn = Some(arco_proto::LastTurn {
                    stop_reason: arco_proto::StopReason::Cancelled,
                    ended_at: 17,
                    error: None,
                    for_user: false,
                });
            },
        ];
        for later in later {
            let mut page = page.clone();
            later(&mut page.threads[0]);
            let mut bytes = Vec::new();
            write_catalog(&mut bytes, &page, 43)?;
            let (kind, id, body) = split(bytes)?;
            assert_eq!(kind, Kind::Reply);
            assert_eq!(value(kind, id, body)?, json!({"id":43,"result":page}));
        }
        Ok(())
    }

    #[test]
    fn asset_keeps_allocation_and_checks_metadata() -> Result<()> {
        let mut data = Vec::with_capacity(ASSET_LIMIT + 64);
        data.resize(ASSET_LIMIT, 0xff);
        let ptr = data.as_ptr();
        let file = Asset {
            mime_type: "image/png".into(),
            size_bytes: ASSET_LIMIT as u64,
            data,
        };
        let (kind, id, body) = split(file.into_packet(12)?)?;
        assert_eq!((kind, id), (Kind::Asset, 12));
        let read = Asset::parse(body)?;
        assert_eq!(read.data.as_ptr(), ptr);
        assert_eq!(read.data.len(), ASSET_LIMIT);
        assert_eq!(read.mime_type, "image/png");
        assert!(Asset::parse(vec![0; 8]).is_err());
        assert!(Asset::parse(vec![0xff; 10]).is_err());
        Ok(())
    }

    #[test]
    fn event_round_trip_retains_sequence_and_text() -> Result<()> {
        for original in [
            ServerEvent::AppResync {},
            ServerEvent::Thread {
                thread_id: "a".into(),
                seq: u64::MAX,
                event: ThreadEvent::TextDelta {
                    item_id: "id".into(),
                    delta: "你好\n".into(),
                },
            },
        ] {
            let mut data = Vec::new();
            write_event(&mut data, &original)?;
            let (kind, seq, body) = split(data)?;
            assert_eq!(
                serde_json::to_value(event(kind, seq, &body)?)?,
                serde_json::to_value(original)?
            );
            if kind == Kind::Delta {
                assert!(event(kind, seq, &body[..body.len() - 1]).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn text_travels_deflated_and_a_bad_packet_is_refused() -> Result<()> {
        let mut plain = Vec::new();
        let text = "The same words come back in every line of a conversation. ".repeat(200);
        write(&mut plain, &text)?;
        finish(&mut plain, Kind::Reply, 7)?;
        let small = deflate(&plain).unwrap();
        assert!(small.len() * 8 < plain.len(), "{}", small.len());
        let (kind, id, body) = split(small.clone())?;
        assert_eq!((kind, id, decode::<String>(&body)?), (Kind::Reply, 7, text));
        // An asset, a short reply and what does not shrink stay as they are.
        let mut asset = vec![0; 4096];
        finish(&mut asset, Kind::Asset, 7)?;
        assert!(deflate(&asset).is_none());
        assert!(deflate(&plain[plain.len() - 600..]).is_none());
        let mut state = 1_u64;
        let mut noise: Vec<u8> = std::iter::repeat_with(|| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            (state >> 56) as u8
        })
        .take(4096)
        .collect();
        finish(&mut noise, Kind::Reply, 7)?;
        assert!(deflate(&noise).is_none());
        for i in 0..32 {
            let mut packet = noise[..i * 103].to_vec();
            packet.resize(packet.len() + 3000, i as u8);
            finish(&mut packet, Kind::Reply, i as u64)?;
            assert_eq!(split(deflate(&packet).unwrap())?, split(packet)?);
        }

        let mut nested = miniz_oxide::deflate::compress_to_vec(&small, 3);
        wrap(&mut nested);
        assert!(split(nested).is_err());
        let mut bomb = miniz_oxide::deflate::compress_to_vec(&vec![0; LIMIT + 1], 9);
        wrap(&mut bomb);
        assert!(split(bomb).is_err());
        let mut torn = small;
        torn.drain(20..60);
        assert!(split(torn).is_err());
        Ok(())
    }
}
