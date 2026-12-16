use super::super::{DesktopFrame, DesktopReply, TypedReply};
use arco_agent_api::{AgentError, Result};
use arco_proto::rpc::ErrorCode;
use arco_relay_channel::LIMIT;
use arco_relay_client::memory::{Budget, Lease};
use serde::Serialize;
use serde_json::value::RawValue;
use std::cell::RefCell;
use std::io::{self, Write};

// Only relay RPC tasks opt into the cap. Local and direct transports keep their
// existing serializer and their in-process representation of history.
tokio::task_local! {pub(crate) static LIMITED: RefCell<Option<Lease>>;}

pub(crate) async fn scoped<T>(budget: Budget, future: impl std::future::Future<Output = T>) -> T {
    LIMITED
        .scope(RefCell::new(Some(budget.lease())), future)
        .await
}

pub(crate) fn take() -> Option<Lease> {
    LIMITED.try_with(|cell| cell.take()).ok().flatten()
}

struct Bounded {
    bytes: Vec<u8>,
    limit: usize,
    lease: Option<Lease>,
}
impl Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.bytes.len() {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let end = self.bytes.len() + bytes.len();
        if self.bytes.capacity() < end {
            let capacity = (self.bytes.capacity() * 2)
                .max(end)
                .max(1024)
                .min(self.limit);
            if let Some(lease) = &mut self.lease {
                lease
                    .reserve(capacity)
                    .map_err(|_| io::ErrorKind::WouldBlock)?;
            }
            self.bytes
                .try_reserve_exact(capacity - self.bytes.len())
                .map_err(|_| io::ErrorKind::OutOfMemory)?;
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode(
    value: &impl Serialize,
    limit: usize,
    lease: Option<Lease>,
) -> Result<(String, Option<Lease>)> {
    let mut out = Bounded {
        bytes: Vec::new(),
        limit,
        lease,
    };
    serde_json::to_writer(&mut out, value).map_err(|e| {
        if e.io_error_kind() == Some(io::ErrorKind::WouldBlock) {
            AgentError::new(
                ErrorCode::Busy,
                "Relay buffers full. Check delivery before retrying",
            )
        } else if e.io_error_kind() == Some(io::ErrorKind::FileTooLarge) {
            AgentError::new(
                ErrorCode::ResponseTooLarge,
                "Use a smaller page. For a mutation, check delivery before retrying",
            )
        } else {
            crate::internal(e)
        }
    })?;
    Ok((
        String::from_utf8(out.bytes).map_err(crate::internal)?,
        out.lease,
    ))
}
pub(crate) fn result(value: &impl Serialize) -> Result<Box<RawValue>> {
    // Reserve enough space for the request ID and reply envelope.
    let (text, lease) = encode(value, LIMIT - 64, take())?;
    let _ = LIMITED.try_with(|cell| cell.replace(lease));
    RawValue::from_string(text).map_err(crate::internal)
}
pub(crate) fn frame(
    frame: &DesktopFrame,
    budget: Option<&Budget>,
) -> std::result::Result<(String, Option<Lease>), String> {
    let lease = budget.map(Budget::lease);
    let encoded = match frame {
        DesktopFrame::Reply(DesktopReply::Json(reply)) => encode(&reply.0, LIMIT, lease),
        DesktopFrame::Reply(DesktopReply::Opened(id, page)) => encode(
            &TypedReply {
                id: *id,
                result: page,
            },
            LIMIT,
            lease,
        ),
        DesktopFrame::Reply(DesktopReply::Items(id, page)) => encode(
            &TypedReply {
                id: *id,
                result: page,
            },
            LIMIT,
            lease,
        ),
        DesktopFrame::Event(event) => encode(&**event, LIMIT, lease),
    };
    match (frame, encoded) {
        (_, Ok(text)) => Ok(text),
        (DesktopFrame::Reply(reply), Err(error)) => {
            let error = if matches!(reply,DesktopReply::Json(json) if json.0.delivery) {
                AgentError::new(
                    ErrorCode::DeliveryUnknown,
                    "Could not encode delivery receipt. Check before retrying.",
                )
            } else {
                error
            };
            DesktopFrame::reply(super::super::rpc::Response::new(reply.id(), Err(error)))
                .text()
                .map(|text| (text, None))
                .map_err(|_| "Encoding failed".into())
        }
        // Dropping an event would hide a sequence gap. Close and resync.
        (_, Err(_)) => Err("Oversized event".into()),
    }
}

#[test]
fn relay_serializer_limits_escaped_bytes() {
    assert_eq!(encode(&"\n", 4, None).unwrap().0, "\"\\n\"");
    assert_eq!(
        encode(&"\n", 3, None).err().unwrap().code,
        ErrorCode::ResponseTooLarge
    );
}
