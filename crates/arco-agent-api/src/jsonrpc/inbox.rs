//! Admission is charged by wire length. A large reply can occupy the whole
//! budget alone. Requests, notifications and ordered replies share one FIFO.
use super::Incoming;
use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

const WIRE_BYTES: usize = 8 * 1024 * 1024;
const MESSAGES: usize = 512;
type Entry = (Incoming, OwnedSemaphorePermit);

pub(super) struct Sender {
    queue: mpsc::Sender<Entry>,
    available: Arc<Semaphore>,
}

pub struct IncomingMessages(mpsc::Receiver<Entry>);

pub(super) fn channel() -> (Sender, IncomingMessages) {
    let (queue, rx) = mpsc::channel(MESSAGES);
    let available = Arc::new(Semaphore::new(WIRE_BYTES));
    (Sender { queue, available }, IncomingMessages(rx))
}

impl Sender {
    pub(super) async fn send(&self, message: Incoming, bytes: usize) -> bool {
        let charge = bytes.clamp(1, WIRE_BYTES) as u32;
        let Ok(permit) = self.available.clone().acquire_many_owned(charge).await else {
            return false;
        };
        self.queue.send((message, permit)).await.is_ok()
    }
}

impl IncomingMessages {
    pub async fn recv(&mut self) -> Option<Incoming> {
        self.0.recv().await.map(|(message, _)| message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn item(name: &str) -> Incoming {
        Incoming::Notification {
            method: name.into(),
            params: None,
        }
    }

    #[tokio::test]
    async fn oversized_reply_runs_alone_and_receiver_drop_unblocks_admission() {
        let (tx, mut rx) = channel();
        assert!(tx.send(item("first"), WIRE_BYTES + 1).await);
        let next = tx.send(item("second"), 1);
        tokio::pin!(next);
        assert!(
            tokio::time::timeout(Duration::from_millis(1), &mut next)
                .await
                .is_err()
        );
        assert_eq!(rx.recv().await, Some(item("first")));
        assert!(next.await);
        drop(rx);
        assert!(!tx.send(item("late"), WIRE_BYTES).await);
    }
}
