use super::{SessionEvent, mpsc};
use arco_agent_api::EventConsumer;

const MAX_PARTS: usize = 32;
const MAX_BYTES: usize = 64 * 1024;

/// Merge only adjacent fragments that are already available. A control
/// message or a different item always ends the run, with no flush timer.
pub(in crate::sessions) struct Events {
    rx: mpsc::UnboundedReceiver<SessionEvent>,
    consumer: Option<EventConsumer>,
    next: Option<SessionEvent>,
}

impl Events {
    pub(in crate::sessions) fn new(
        rx: mpsc::UnboundedReceiver<SessionEvent>,
        consumer: Option<EventConsumer>,
    ) -> Self {
        Self {
            rx,
            consumer,
            next: None,
        }
    }

    pub(in crate::sessions) async fn recv(&mut self) -> Option<SessionEvent> {
        let mut first = match self.next.take() {
            Some(event) => event,
            None => self.rx.recv().await?,
        };
        self.consumed(&first);
        if let SessionEvent::TextDelta { item_id, delta } = &mut first {
            for _ in 1..MAX_PARTS {
                if delta.len() >= MAX_BYTES {
                    break;
                }
                let Ok(event) = self.rx.try_recv() else { break };
                if let SessionEvent::TextDelta {
                    item_id: id,
                    delta: tail,
                } = &event
                    && id == item_id
                    && tail.len() <= MAX_BYTES - delta.len()
                {
                    self.consumed(&event);
                    delta.push_str(tail);
                } else {
                    self.next = Some(event);
                    break;
                }
            }
        }
        Some(first)
    }

    fn consumed(&self, event: &SessionEvent) {
        if let Some(consumer) = &self.consumer {
            consumer.consumed(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fragment(id: &str, text: &str) -> SessionEvent {
        SessionEvent::TextDelta {
            item_id: id.into(),
            delta: text.into(),
        }
    }

    #[tokio::test]
    async fn fragments_keep_item_and_control_boundaries() {
        let (tx, rx) = mpsc::unbounded_channel();
        let flow = std::sync::Arc::new(arco_agent_api::EventFlow::default());
        let mut queue = Events::new(rx, Some(flow.consumer()));
        for event in [
            fragment("a", "中"),
            fragment("a", "🙂"),
            fragment("b", "1"),
            SessionEvent::AuthRequired,
            fragment("b", "2"),
        ] {
            flow.send(&tx, event);
        }
        drop(tx);
        for expected in [
            fragment("a", "中🙂"),
            fragment("b", "1"),
            SessionEvent::AuthRequired,
            fragment("b", "2"),
        ] {
            assert_eq!(queue.recv().await, Some(expected));
        }
        assert_eq!(queue.recv().await, None);
    }

    #[tokio::test]
    async fn runs_are_bounded_by_count_and_bytes() {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut queue = Events::new(rx, None);
        for _ in 0..MAX_PARTS + 1 {
            tx.send(fragment("x", "a")).unwrap();
        }
        let large = "b".repeat(MAX_BYTES);
        tx.send(fragment("x", &large)).unwrap();
        assert_eq!(
            queue.recv().await,
            Some(fragment("x", &"a".repeat(MAX_PARTS)))
        );
        assert_eq!(queue.recv().await, Some(fragment("x", "a")));
        assert_eq!(queue.recv().await, Some(fragment("x", &large)));
    }
}
