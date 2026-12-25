//! Requests whose answer only the part of the window that asked needs, such as an open dialog.
use super::{Conversation, Pending};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::marker::PhantomData;
use tokio::sync::oneshot::{self, error::TryRecvError};

/// Why the host did not do it, or that nobody knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) code: String,
    pub(crate) message: String,
}

pub(crate) type Reply = oneshot::Sender<Result<Value, Refusal>>;

/// An answer on its way. It arrives with a frame of its own, so nothing has to wake the window.
/// Without anyone left to take it, it goes nowhere.
pub(crate) struct Asked<T> {
    reply: oneshot::Receiver<Result<Value, Refusal>>,
    kind: PhantomData<fn() -> T>,
}

impl<T: DeserializeOwned> Asked<T> {
    pub(crate) fn new() -> (Reply, Self) {
        let (sender, reply) = oneshot::channel();
        let kind = PhantomData;
        (sender, Self { reply, kind })
    }

    /// `None` until the host has answered.
    pub(crate) fn poll(&mut self) -> Option<Result<T, Refusal>> {
        let refused = |code: &str, message: String| Refusal {
            code: code.into(),
            message,
        };
        let reply = match self.reply.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Closed) => Err(refused("delivery_unknown", "Connection lost".into())),
        };
        Some(reply.and_then(|value| {
            serde_json::from_value(value)
                .map_err(|error| refused("invalid_response", error.to_string()))
        }))
    }
}

/// Takes the answer out of a slot that waits for one.
pub(crate) fn answer<T: DeserializeOwned>(
    slot: &mut Option<Asked<T>>,
) -> Option<Result<T, Refusal>> {
    let answer = slot.as_mut()?.poll()?;
    *slot = None;
    Some(answer)
}

impl Conversation {
    pub(crate) fn ask<T: DeserializeOwned>(
        &mut self,
        method: &'static str,
        params: Value,
    ) -> Asked<T> {
        let (reply, asked) = Asked::new();
        self.rpc(method, params, Pending::Asked(reply));
        asked
    }

    /// The host takes every request from here, as from a window of its own. One with an older Arco
    /// keeps its settings, its programs and changes to its repositories to itself.
    pub(crate) fn full_access(&self) -> bool {
        let info = self.product.host.app_info.as_ref();
        info.is_some_and(|info| info.full_access)
    }
}

#[cfg(test)]
#[test]
fn an_answer_comes_once_and_says_what_went_wrong() {
    let (reply, asked) = Asked::<u32>::new();
    let mut slot = Some(asked);
    assert!(answer(&mut slot).is_none() && slot.is_some());
    reply.send(Ok(7.into())).unwrap();
    assert_eq!(answer(&mut slot), Some(Ok(7)));
    assert!(slot.is_none() && answer(&mut slot).is_none());
    let code = |asked: Asked<u32>| answer(&mut Some(asked)).unwrap().unwrap_err().code;
    let (reply, asked) = Asked::new();
    reply.send(Ok("text".into())).unwrap();
    assert_eq!(code(asked), "invalid_response");
    let (_, asked) = Asked::new();
    assert_eq!(code(asked), "delivery_unknown");
}
