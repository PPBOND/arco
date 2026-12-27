use super::super::{
    DesktopFrame, DesktopReply,
    rpc::{Output, Response},
};
use arco_agent_api::{AgentError, Result};
use arco_proto::{
    Item,
    rpc::{ErrorCode, RelayThreadOpenResult, RpcError, ThreadItemsResult},
};
use arco_relay_channel::{
    LIMIT, PRIORITY_LIMIT,
    packet::{self, Asset, Kind},
};
use arco_relay_client::memory::{Budget, Lease};
use serde::Serialize;
use std::io::{self, Write};

pub(crate) struct Scope {
    budget: Budget,
    id: u64,
    delivery: bool,
}

tokio::task_local! {pub(crate) static LIMITED: Scope;}

pub(crate) async fn scoped<T>(
    budget: Budget,
    id: u64,
    delivery: bool,
    future: impl std::future::Future<Output = T>,
) -> T {
    LIMITED
        .scope(
            Scope {
                budget,
                id,
                delivery,
            },
            future,
        )
        .await
}

/// The quota follows the bytes through the request task, queue and last write.
pub(crate) struct Packet {
    pub(crate) data: Vec<u8>,
    pub(crate) lease: Option<Lease>,
}

struct Writer {
    packet: Packet,
    failure: Option<ErrorCode>,
    headroom: usize,
}

impl Write for Writer {
    #[inline]
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.write_all(bytes)?;
        Ok(bytes.len())
    }

    #[inline]
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        let end = self.packet.data.len() + bytes.len();
        if end > self.packet.data.capacity() {
            self.grow(end)?;
        }
        self.packet.data.extend_from_slice(bytes);
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Writer {
    #[cold]
    fn grow(&mut self, end: usize) -> io::Result<()> {
        let data = &mut self.packet.data;
        if end > LIMIT {
            self.failure = Some(ErrorCode::ResponseTooLarge);
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let hint = if end <= self.headroom {
            self.headroom
        } else {
            end + self.headroom
        };
        let mut capacity = (data.capacity() * 2).max(hint).clamp(128, LIMIT);
        if let Some(lease) = &mut self.packet.lease
            && lease.reserve(capacity).is_err()
        {
            // An allocation hint must not turn a reply that fits into Busy.
            capacity = end;
            if lease.reserve(end).is_err() {
                self.failure = Some(ErrorCode::Busy);
                return Err(io::ErrorKind::WouldBlock.into());
            }
        }
        data.try_reserve_exact(capacity - data.len())
            .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))
    }

    // Serde flatten gives rmp-serde a map of unknown length, which it stages
    // in an unbudgeted Vec. Extend a known named map directly in this buffer.
    fn extend_map(&mut self, base: &impl Serialize, extra: u8) -> anyhow::Result<()> {
        let start = self.packet.data.len();
        // Reserve the two leading bytes of a MessagePack map16. The base's
        // fixmap marker becomes the low byte of the combined entry count.
        self.write_all(&[0xde, 0])?;
        packet::write(self, base)?;
        let marker = &mut self.packet.data[start + 2];
        anyhow::ensure!(
            (0x80..=0x8f).contains(marker),
            "expected a fixed MessagePack map"
        );
        *marker = (*marker & 0x0f) + extra;
        Ok(())
    }

    fn field(&mut self, key: &str, value: &impl Serialize) -> anyhow::Result<()> {
        packet::write(self, &key)?;
        packet::write(self, value)
    }

    fn history(&mut self, items: &[Item], has_more: bool) -> anyhow::Result<()> {
        packet::write(self, &"items")?;
        // array16 covers the 2,000-item page limit.
        self.write_all(&[0xdc])?;
        self.write_all(&u16::try_from(items.len())?.to_be_bytes())?;
        for Item {
            id,
            ordinal,
            ts,
            turn_id,
            kind,
        } in items
        {
            self.extend_map(kind, 4)?;
            self.field("id", id)?;
            self.field("ordinal", ordinal)?;
            self.field("ts", ts)?;
            self.field("turnId", turn_id)?;
        }
        self.field("hasMore", &has_more)
    }
}

fn write_open(out: &mut Writer, page: &RelayThreadOpenResult, id: u64) -> anyhow::Result<()> {
    // Leave room for metadata after a large text field without measuring the page twice.
    out.headroom = 4096;
    let arco_proto::rpc::ThreadOpenResult {
        thread,
        items,
        pending_requests,
        has_more,
        seq,
        options,
        commands,
        usage,
        queue,
    } = &page.snapshot;
    out.extend_map(&page.actions, 9)?;
    out.field("thread", thread)?;
    out.history(items, *has_more)?;
    out.field("seq", seq)?;
    out.field("options", options)?;
    out.field("commands", commands)?;
    out.field("usage", usage)?;
    out.field("queue", queue)?;
    out.field("pendingRequests", pending_requests)?;
    packet::finish(out, Kind::Reply, id)
}

pub(in crate::server) fn open(page: &RelayThreadOpenResult) -> Result<Output> {
    LIMITED.with(|scope| {
        encode(Some(&scope.budget), |out| write_open(out, page, scope.id)).map(Output::Packet)
    })
}

fn encode(
    budget: Option<&Budget>,
    write: impl FnOnce(&mut Writer) -> anyhow::Result<()>,
) -> Result<Packet> {
    let mut writer = Writer {
        packet: Packet {
            data: Vec::new(),
            lease: budget.map(Budget::lease),
        },
        failure: None,
        headroom: 9,
    };
    write(&mut writer).map_err(|e| match writer.failure {
        Some(ErrorCode::Busy) => busy(),
        Some(ErrorCode::ResponseTooLarge) => AgentError::new(
            ErrorCode::ResponseTooLarge,
            "Use a smaller page. For a mutation, check delivery before retrying",
        ),
        _ => crate::internal(e),
    })?;
    Ok(writer.packet)
}

fn busy() -> AgentError {
    AgentError::new(
        ErrorCode::Busy,
        "Relay buffers full. Check delivery before retrying",
    )
}

fn reply(budget: Option<&Budget>, id: u64, kind: Kind, value: &impl Serialize) -> Result<Packet> {
    encode(budget, |out| {
        packet::write(out, value)?;
        packet::finish(out, kind, id)
    })
}

// Only the active writer may use this small slot outside the data quota.
// Queued errors keep their original form until a write is possible.
fn short_error(id: u64, error: &RpcError) -> Option<Packet> {
    if error.message.len() > PRIORITY_LIMIT {
        return None;
    }
    reply(None, id, Kind::Error, error)
        .ok()
        .filter(|p| p.data.len() <= PRIORITY_LIMIT)
}

pub(in crate::server) fn take_priority(response: &mut Response) -> Option<Packet> {
    if let Some(error) = &response.error {
        return short_error(response.id, error);
    }
    match response
        .result
        .take_if(|output| matches!(output, Output::Packet(p) if p.data.len() <= PRIORITY_LIMIT))
    {
        Some(Output::Packet(packet)) => Some(packet),
        _ => None,
    }
}

pub(in crate::server) fn result(value: &impl Serialize) -> Result<Output> {
    LIMITED.with(|scope| {
        reply(Some(&scope.budget), scope.id, Kind::Reply, value)
            .map(Output::Packet)
            .map_err(|error| {
                if scope.delivery {
                    AgentError::new(
                        ErrorCode::DeliveryUnknown,
                        "Could not encode delivery receipt. Check before retrying.",
                    )
                } else {
                    error
                }
            })
    })
}

pub(in crate::server) fn catalog(page: &arco_proto::rpc::ThreadsListResult) -> Result<Output> {
    LIMITED.with(|scope| {
        encode(Some(&scope.budget), |out| {
            packet::write_catalog(out, page, scope.id)
        })
        .map(Output::Packet)
    })
}

pub(in crate::server) fn asset(asset: Asset) -> Result<Output> {
    LIMITED.with(|scope| {
        let data = asset.into_packet(scope.id).map_err(crate::internal)?;
        let mut lease = scope.budget.lease();
        lease.reserve(data.capacity()).map_err(|_| busy())?;
        Ok(Output::Packet(Packet {
            data,
            lease: Some(lease),
        }))
    })
}

/// Deflates a packet for a client that reads such packets. A large one leaves the task of its
/// connection free meanwhile.
pub(in crate::server) async fn shrink(mut packet: Packet) -> std::result::Result<Packet, String> {
    const INLINE: usize = 32 * 1024;
    if packet.data.len() <= INLINE {
        if let Some(small) = packet::deflate(&packet.data) {
            packet.data = small;
        }
        return Ok(packet);
    }
    let data = std::mem::take(&mut packet.data);
    packet.data = tokio::task::spawn_blocking(move || packet::deflate(&data).unwrap_or(data))
        .await
        .map_err(|_| "Encoding failed".to_owned())?;
    Ok(packet)
}

pub(in crate::server) fn frame(
    frame: DesktopFrame,
    budget: Option<&Budget>,
) -> std::result::Result<Packet, String> {
    let reply_frame = match frame {
        DesktopFrame::Event(event) => {
            return encode(budget, |out| packet::write_event(out, &event))
                .map_err(|_| "Oversized event".to_owned());
        }
        DesktopFrame::Reply(reply) => reply,
    };
    let id = reply_frame.id();
    let encoded = match reply_frame {
        DesktopReply::Json(json) => match (json.0.result, json.0.error) {
            (Some(Output::Packet(packet)), None) => return Ok(packet),
            (None, Some(error)) => {
                if let Some(packet) = short_error(id, &error) {
                    return Ok(packet);
                }
                // Losing the original code can make an accepted send look safe to repeat.
                reply(budget, id, Kind::Error, &error).map_err(|_| {
                    AgentError::new(
                        error.code,
                        "Response details unavailable. Check delivery before retrying.",
                    )
                })
            }
            _ => return Err("Invalid relay response".into()),
        },
        DesktopReply::Opened(_, page) => reply(budget, id, Kind::Reply, &page),
        DesktopReply::Items(
            _,
            ThreadItemsResult {
                items,
                has_more,
                seq,
            },
        ) => encode(budget, |out| {
            out.headroom = 4096;
            out.write_all(&[0x82 + u8::from(seq.is_some())])?;
            out.history(&items, has_more)?;
            if let Some(seq) = seq {
                out.field("seq", &seq)?;
            }
            packet::finish(out, Kind::Reply, id)
        }),
    };
    // A small failure reply must still fit when the peer's data quota is full.
    encoded
        .or_else(|error| reply(None, id, Kind::Error, &RpcError::from(error)))
        .map_err(|_| "Encoding failed".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use arco_relay_client::memory::Pool;
    use serde_json::{Value, json};

    fn history_page() -> RelayThreadOpenResult {
        let request =
            json!({"requestId":"req","title":"Approve?","body":{"type":"permission","options":[]}});
        serde_json::from_value(json!({
            "thread":{"id":"test:1","nativeId":"1","agentId":"test","title":"测试","updatedAt":17,
                      "source":"desktop","status":"running","live":true,"resumable":true,"childCount":0,"archived":false},
            "items":[
                {"id":"1","ordinal":1,"type":"user_message","content":[{"type":"text","text":"test"}]},
                {"id":"2","ordinal":2,"type":"agent_message","text":"回答","streaming":true,"turnId":"turn"},
                {"id":"3","ordinal":3,"type":"reasoning","text":"why","streaming":false,"ts":42},
                {"id":"4","ordinal":4,"type":"tool_call","callId":"call","kind":"read","title":"read",
                 "status":"completed","content":[{"type":"text","text":"data"}],"locations":[],"childThreadIds":[]},
                {"id":"5","ordinal":5,"type":"plan","entries":[]},
                {"id":"6","ordinal":6,"type":"request","requestId":"req","title":"Approve?","body":request["body"]},
                {"id":"7","ordinal":7,"type":"notice","level":"warning","text":"notice"},
                {"id":"8","ordinal":8,"type":"turn_end","stopReason":"end_turn"}
            ],
            "seq":97,"hasMore":true,"options":[],"commands":[],"usage":arco_proto::ThreadUsage::default(),
            "incarnation":"inc","turnId":"turn","pendingActions":[
                {"actionId":"action","requestId":"req","request":request,"uncertain":false}
            ]
        })).unwrap()
    }

    #[test]
    fn streamed_history_matches_the_rpc_schema_and_releases_its_budget() {
        let mut page = history_page();
        page.snapshot.pending_requests = vec![page.snapshot.items[5].clone()];
        let budget = Pool::default().device("history");
        let packet = encode(Some(&budget), |out| write_open(out, &page, 52)).unwrap();
        let (kind, id, body) = packet::split(packet.data).unwrap();
        assert_eq!((kind, id), (Kind::Reply, 52));
        assert_eq!(
            packet::decode::<Value>(&body).unwrap(),
            serde_json::to_value(&page).unwrap()
        );
        let decoded: RelayThreadOpenResult = packet::decode(&body).unwrap();
        assert_eq!(decoded.snapshot.items, page.snapshot.items);
        assert_eq!(
            decoded.snapshot.pending_requests,
            page.snapshot.pending_requests
        );
        assert_eq!(decoded.actions.pending_actions[0].action_id, "action");
        drop(packet.lease);
        let earlier = ThreadItemsResult {
            items: page.snapshot.items,
            has_more: true,
            seq: Some(97),
        };
        let expected = serde_json::to_value(&earlier).unwrap();
        let packet = frame(
            DesktopFrame::Reply(DesktopReply::Items(53, earlier)),
            Some(&budget),
        )
        .unwrap();
        let (kind, id, body) = packet::split(packet.data).unwrap();
        assert_eq!((kind, id), (Kind::Reply, 53));
        assert_eq!(packet::decode::<Value>(&body).unwrap(), expected);
        drop(packet.lease);
        budget.lease().reserve(2 * LIMIT).unwrap();
    }

    #[test]
    fn streaming_fails_before_materializing_a_large_item() {
        let budget = Pool::default().device("history");
        let mut held = budget.lease();
        held.reserve(2 * LIMIT - 4096).unwrap();
        let mut page = history_page();
        // Read the wire field count from the small fixture before adding the oversized message.
        let schema = serde_json::to_value(&page).unwrap();
        let fields = u16::try_from(schema.as_object().unwrap().len()).unwrap();
        page.snapshot.items[1].kind = arco_proto::ItemKind::AgentMessage {
            text: "x".repeat(1024 * 1024),
            streaming: false,
        };
        let mut writer = Writer {
            packet: Packet {
                data: Vec::new(),
                lease: Some(budget.lease()),
            },
            failure: None,
            headroom: 9,
        };
        assert!(write_open(&mut writer, &page, 1).is_err());
        assert_eq!(writer.failure, Some(ErrorCode::Busy));
        assert_eq!(writer.packet.data[0], 0xde);
        assert_eq!(&writer.packet.data[1..3], &fields.to_be_bytes());
        assert!(writer.packet.data.capacity() <= 4096);
        drop(writer);
        held.reserve(2 * LIMIT).unwrap();
    }

    #[test]
    fn full_budget_preserves_original_failure_and_id() {
        let budget = Pool::default().device("test");
        let mut held = budget.lease();
        held.reserve(2 * LIMIT).unwrap();
        for code in [
            ErrorCode::DeliveryUnknown,
            ErrorCode::Busy,
            ErrorCode::NotFound,
        ] {
            let response = Response::new(71, Err(AgentError::new(code, "no receipt")));
            let packet = frame(DesktopFrame::reply(response), Some(&budget)).unwrap();
            let (kind, id, bytes) = packet::split(packet.data).unwrap();
            assert_eq!((kind, id), (Kind::Error, 71));
            assert_eq!(packet::decode::<RpcError>(&bytes).unwrap().code, code);
        }
    }

    #[test]
    fn large_control_errors_wait_and_keep_their_code() {
        let budget = Pool::default().device("full");
        let mut held = budget.lease();
        held.reserve(2 * LIMIT).unwrap();
        let error = AgentError::new(ErrorCode::DeliveryUnknown, "x".repeat(PRIORITY_LIMIT));
        let mut response = Response::new(28, Err(error));
        assert!(take_priority(&mut response).is_none());
        assert_eq!(
            response.error.as_ref().unwrap().message.len(),
            PRIORITY_LIMIT
        );
        let packet = frame(DesktopFrame::reply(response), Some(&budget)).unwrap();
        assert!(packet.data.len() <= PRIORITY_LIMIT);
        let (kind, id, body) = packet::split(packet.data).unwrap();
        assert_eq!((kind, id), (Kind::Error, 28));
        assert_eq!(
            packet::decode::<RpcError>(&body).unwrap().code,
            ErrorCode::DeliveryUnknown
        );
    }

    #[test]
    fn packet_budget_follows_reply_until_drop() {
        let budget = Pool::default().device("test");
        let body = "x".repeat(128 * 1024);
        let sample = reply(None, u64::MAX, Kind::Reply, &body).unwrap();
        let capacity = sample.data.capacity();
        assert!(capacity <= body.len() + 32);
        let mut other = budget.lease();
        other.reserve(2 * LIMIT - capacity).unwrap();
        let packet = reply(Some(&budget), u64::MAX, Kind::Reply, &body).unwrap();
        assert!(budget.lease().reserve(1).is_err());
        let (kind, id, bytes) = packet::split(packet.data).unwrap();
        assert_eq!((kind, id), (Kind::Reply, u64::MAX));
        assert_eq!(packet::decode::<String>(&bytes).unwrap(), body);
        drop(packet.lease);
        other.reserve(2 * LIMIT - capacity + 1).unwrap();
        assert_eq!(
            reply(Some(&budget), 1, Kind::Reply, &body)
                .err()
                .unwrap()
                .code,
            ErrorCode::Busy
        );
    }

    #[test]
    fn rejects_oversized_output() {
        let err = encode(None, |out| {
            let block = [0u8; 16384];
            for _ in 0..=LIMIT / block.len() {
                out.write_all(&block)?;
            }
            Ok(())
        })
        .err()
        .unwrap();
        assert_eq!(err.code, ErrorCode::ResponseTooLarge);
    }
}
