//! The adapter emits synchronously (often under a lock). Its async dispatcher
//! may pause between notifications, but only after the core is listening.
use super::{ChildCall, EventSink, ItemKind, SessionEvent};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio::sync::Notify;

const HIGH_WATER: usize = 4 * 1024 * 1024;
const LOW_WATER: usize = HIGH_WATER / 2;

#[derive(Default)]
pub struct EventFlow {
    queued: AtomicUsize,
    listening: AtomicBool,
    room: Notify,
}

pub struct EventConsumer(Arc<EventFlow>);

// Charge streaming payloads without serializing items or looking at the
// accumulated transcript. Small events also pay for their queue slot.
fn charge(event: &SessionEvent) -> usize {
    let bytes = match event {
        SessionEvent::ChildTool { call, .. } => match call {
            ChildCall::Start { prompt, .. } => prompt.len(),
            ChildCall::Message { text, .. } => text.len(),
            ChildCall::Read { id, .. } | ChildCall::Stop { id, .. } => id.len(),
            ChildCall::Agents { agent } => agent.as_ref().map_or(0, String::len),
            ChildCall::List { .. } => 0,
            ChildCall::Archive { ids, except, .. } => {
                ids.iter().chain(except).map(String::len).sum()
            }
        },
        SessionEvent::TextDelta { item_id, delta } => item_id.len() + delta.len(),
        SessionEvent::Item(item) | SessionEvent::SuggestedEcho(item) => match &item.kind {
            ItemKind::AgentMessage { text, .. } | ItemKind::Reasoning { text, .. } => text.len(),
            ItemKind::ToolCall(call) => call
                .content
                .iter()
                .map(|block| match block {
                    arco_proto::ToolContent::Terminal { output, .. } => output.len(),
                    arco_proto::ToolContent::Text { text } => text.len(),
                    _ => 0,
                })
                .sum(),
            _ => 0,
        },
        _ => 0,
    };
    bytes.saturating_add(size_of::<SessionEvent>())
}

impl EventFlow {
    pub fn send(&self, sink: &EventSink, event: SessionEvent) {
        let bytes = charge(&event);
        self.queued.fetch_add(bytes, Ordering::Relaxed);
        if sink.send(event).is_err() {
            self.release(bytes);
        }
    }

    pub fn consumer(self: &Arc<Self>) -> EventConsumer {
        self.listening.store(true, Ordering::Release);
        EventConsumer(self.clone())
    }

    pub fn congested(&self) -> bool {
        self.queued.load(Ordering::Relaxed) >= HIGH_WATER && self.listening.load(Ordering::Acquire)
    }

    pub async fn wait_for_room(&self) {
        loop {
            let room = self.room.notified();
            tokio::pin!(room);
            room.as_mut().enable();
            if !self.listening.load(Ordering::Acquire)
                || self.queued.load(Ordering::Acquire) <= LOW_WATER
            {
                return;
            }
            room.await;
        }
    }

    fn release(&self, bytes: usize) {
        // An attachment retry can reuse a channel containing messages
        // from a previous adapter. Never wrap an accounting counter.
        let before = self
            .queued
            .try_update(Ordering::AcqRel, Ordering::Relaxed, |used| {
                Some(used.saturating_sub(bytes))
            })
            .unwrap();
        if before > LOW_WATER && before.saturating_sub(bytes) <= LOW_WATER {
            self.room.notify_waiters();
        }
    }
}

impl EventConsumer {
    pub fn consumed(&self, event: &SessionEvent) {
        self.0.release(charge(event));
    }
}

impl Drop for EventConsumer {
    fn drop(&mut self) {
        self.0.listening.store(false, Ordering::Release);
        self.0.room.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn pressure_waits_only_with_an_active_consumer() {
        let flow = Arc::new(EventFlow::default());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let send = || {
            flow.send(
                &tx,
                SessionEvent::TextDelta {
                    item_id: "x".into(),
                    delta: "x".repeat(HIGH_WATER),
                },
            )
        };
        send();
        assert!(!flow.congested());
        let consumer = flow.consumer();
        assert!(flow.congested());
        let wait = flow.wait_for_room();
        tokio::pin!(wait);
        let limit = std::time::Duration::from_millis(20);
        assert!(tokio::time::timeout(limit, &mut wait).await.is_err());
        consumer.consumed(&rx.recv().await.unwrap());
        tokio::time::timeout(limit, wait).await.unwrap();
        assert_eq!(flow.queued.load(Ordering::Relaxed), 0);
        send();
        drop(consumer);
        tokio::time::timeout(limit, flow.wait_for_room())
            .await
            .unwrap();
    }
}
