use super::{ServerEvent, Update};
use arco_proto::ThreadEvent;
use std::{
    collections::VecDeque,
    io::{self, Write},
    sync::{Arc, Mutex, mpsc},
};
use tokio::sync::Notify;

const MAX_ENTRIES: usize = 256;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const CONTROL_ENTRIES: usize = 32;
const CONTROL_BYTES: usize = 512 * 1024;
const MAX_RUN: usize = 64;

pub struct Deltas {
    pub thread: String,
    pub item: String,
    pub first: u64,
    pub text: String,
    /// UTF-8 byte offset after each constituent event. Snapshots can fall inside a run.
    pub ends: Vec<usize>,
}

impl Deltas {
    pub fn last(&self) -> u64 {
        self.first + (self.ends.len() - 1) as u64
    }
    fn append(&mut self, thread: &str, item: &str, seq: u64, text: &str) -> bool {
        if self.thread != thread
            || self.item != item
            || self.last().checked_add(1) != Some(seq)
            || self.ends.len() >= MAX_RUN
            || self.text.len().saturating_add(text.len()) > 64 * 1024
        {
            return false;
        }
        self.text.push_str(text);
        self.ends.push(self.text.len());
        true
    }
}

// Count structured payloads without allocating a serialized copy. The high-volume
// text path is O(1), and a history snapshot takes an exclusive budget without a scan.
fn payload_size<T: serde::Serialize>(value: &T) -> usize {
    struct Size(usize);
    impl Write for Size {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 = self.0.saturating_add(bytes.len());
            if self.0 >= MAX_BYTES {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut size = Size(0);
    if serde_json::to_writer(&mut size, value).is_err() {
        MAX_BYTES
    } else {
        size.0
    }
}

fn weight(update: &Update) -> usize {
    let bytes = match update {
        Update::Event(event) => match event.as_ref() {
            ServerEvent::Thread {
                thread_id,
                event: ThreadEvent::TextDelta { item_id, delta },
                ..
            } => thread_id
                .len()
                .saturating_add(item_id.len())
                .saturating_add(delta.len()),
            other => payload_size(other),
        },
        Update::Opened(..) | Update::Earlier(..) => MAX_BYTES,
        Update::More(threads, cursor, _) => payload_size(&(threads, cursor)),
        Update::Connected(info) => payload_size(info),
        Update::Notify(info) => payload_size(info),
        Update::Reply(_, value) => payload_size(value),
        Update::Rejected(_, code, msg) | Update::ThreadFailed(_, code, msg) => {
            code.len().saturating_add(msg.len())
        }
        Update::Failed(msg) | Update::Disconnected(msg) | Update::Stopped(msg) => msg.len(),
        Update::Language(lang) => lang.as_ref().map_or(0, String::len),
        Update::Badge(_) | Update::Core(..) => 0,
        Update::Deltas(run) => run.text.len(),
    };
    bytes
        .saturating_add(std::mem::size_of::<Update>())
        .min(MAX_BYTES)
}

#[derive(Default)]
struct State {
    entries: VecDeque<(Update, usize)>,
    bytes: usize,
    resync: bool,
    closed: bool,
}
#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    room: Notify,
}
pub(super) struct Sender(Arc<Shared>);
pub(super) struct Receiver(Arc<Shared>);

pub(super) fn channel() -> (Sender, Receiver) {
    let shared = Arc::new(Shared::default());
    (Sender(shared.clone()), Receiver(shared))
}

impl Sender {
    // Returns None when a reliable result must wait asynchronously for room.
    fn push(&self, update: &mut Option<Update>, cost: usize) -> Option<bool> {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed {
            return Some(false);
        }
        if let Some(Update::Event(event)) = update.as_ref()
            && let ServerEvent::Thread {
                thread_id,
                seq,
                event: ThreadEvent::TextDelta { item_id, delta },
            } = event.as_ref()
        {
            if state.resync {
                return Some(false);
            }
            if state.entries.len() >= MAX_ENTRIES - CONTROL_ENTRIES
                || state.bytes.saturating_add(cost) > MAX_BYTES - CONTROL_BYTES
            {
                state.resync = true;
                state
                    .entries
                    .push_back((Update::event(ServerEvent::AppResync {}), 0));
                return Some(true);
            }
            if let Some((Update::Deltas(run), charge)) = state.entries.back_mut()
                && run.append(thread_id, item_id, *seq, delta)
            {
                // Charge for retained text and offsets, not for discarded duplicate IDs.
                let extra = delta.len() + std::mem::size_of::<usize>();
                *charge += extra;
                state.bytes += extra;
                return Some(true);
            }
            let Some(Update::Event(event)) = update.take() else {
                unreachable!()
            };
            let ServerEvent::Thread {
                thread_id,
                seq,
                event: ThreadEvent::TextDelta { item_id, delta },
            } = Arc::unwrap_or_clone(event)
            else {
                unreachable!()
            };
            let ends = vec![delta.len()];
            state.entries.push_back((
                Update::Deltas(Deltas {
                    thread: thread_id,
                    item: item_id,
                    first: seq,
                    text: delta,
                    ends,
                }),
                cost,
            ));
        } else {
            // Reserve one marker slot even when all queued events are reliable.
            if state.entries.len() >= MAX_ENTRIES - 1
                || (!state.entries.is_empty() && state.bytes.saturating_add(cost) > MAX_BYTES)
            {
                return None;
            }
            state.entries.push_back((update.take().unwrap(), cost));
        }
        state.bytes += cost;
        Some(true)
    }
    pub(super) async fn send(&self, update: Update) -> bool {
        let cost = weight(&update);
        let mut update = Some(update);
        loop {
            let room = self.0.room.notified();
            tokio::pin!(room);
            room.as_mut().enable();
            if let Some(sent) = self.push(&mut update, cost) {
                return sent;
            }
            room.await;
        }
    }
    pub(super) fn startup_error(&self, error: String) -> bool {
        let update = Update::Stopped(error);
        let cost = weight(&update);
        // The runtime could not start. Its transport has never posted an update.
        self.push(&mut Some(update), cost).unwrap_or(false)
    }
    #[cfg(test)]
    pub(super) fn prime(&self, update: Update) {
        self.0.state.lock().unwrap().entries.push_back((update, 0));
    }
}
impl Receiver {
    pub(super) fn try_recv(&self) -> Result<Update, mpsc::TryRecvError> {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some((update, cost)) = state.entries.pop_front() else {
            return Err(mpsc::TryRecvError::Empty);
        };
        state.bytes -= cost;
        if cost == 0
            && matches!(&update, Update::Event(event) if matches!(event.as_ref(), ServerEvent::AppResync {}))
        {
            state.resync = false;
        }
        drop(state);
        self.0.room.notify_waiters();
        match update {
            Update::Deltas(run) if run.ends.len() == 1 => Ok(Update::event(ServerEvent::Thread {
                thread_id: run.thread,
                seq: run.first,
                event: ThreadEvent::TextDelta {
                    item_id: run.item,
                    delta: run.text,
                },
            })),
            update => Ok(update),
        }
    }
    pub(super) fn close(&self) {
        self.0
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .closed = true;
        self.0.room.notify_waiters();
    }
    #[cfg(test)]
    pub(super) fn try_iter(&self) -> impl Iterator<Item = Update> + '_ {
        std::iter::from_fn(|| self.try_recv().ok())
    }
}
impl Drop for Receiver {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn delta(seq: u64, text: &str) -> Update {
        Update::event(ServerEvent::Thread {
            thread_id: "t".into(),
            seq,
            event: ThreadEvent::TextDelta {
                item_id: "i".into(),
                delta: text.into(),
            },
        })
    }
    #[tokio::test]
    async fn adjacent_deltas_preserve_utf8_boundaries_and_receipt_order() {
        let (tx, rx) = channel();
        for (seq, text) in [(7, "中"), (8, "🙂"), (9, "!")] {
            assert!(tx.send(delta(seq, text)).await);
        }
        assert!(tx.send(Update::Reply(12, serde_json::json!(true))).await);
        assert!(tx.send(delta(10, "tail")).await);
        let Update::Deltas(run) = rx.try_recv().unwrap() else {
            panic!("expected a run")
        };
        assert_eq!((run.first, run.last()), (7, 9));
        assert_eq!(run.ends, [3, 7, 8]);
        assert_eq!(run.text, "中🙂!");
        assert!(matches!(rx.try_recv(), Ok(Update::Reply(12, _))));
        assert!(matches!(
            rx.try_recv(),
            Ok(Update::Event(event)) if matches!(event.as_ref(), ServerEvent::Thread { seq: 10, .. })
        ));
    }
    #[tokio::test]
    async fn delta_overflow_posts_one_resync_and_preserves_reliable_updates() {
        let (tx, rx) = channel();
        let large = "x".repeat(MAX_BYTES);
        assert!(tx.send(delta(1, &large)).await);
        for seq in 2..100 {
            assert!(!tx.send(delta(seq, "delta")).await);
        }
        assert!(
            tx.send(Update::Reply(4, serde_json::json!("accepted")))
                .await
        );
        assert!(matches!(
            rx.try_recv(),
            Ok(Update::Event(event)) if matches!(event.as_ref(), ServerEvent::AppResync {})
        ));
        assert!(matches!(rx.try_recv(), Ok(Update::Reply(4, _))));
        assert!(rx.try_recv().is_err());
        assert!(tx.send(delta(100, "next")).await);
        assert!(matches!(
            rx.try_recv(),
            Ok(Update::Event(event)) if matches!(event.as_ref(), ServerEvent::Thread { seq: 100, .. })
        ));
    }
    #[tokio::test]
    async fn full_reliable_queue_wakes_async_sender_and_shutdown_releases_it() {
        use std::time::Duration;
        let (tx, rx) = channel();
        let tx = Arc::new(tx);
        for id in 0..MAX_ENTRIES - 1 {
            assert!(
                tx.send(Update::Reply(id as u64, serde_json::Value::Null))
                    .await
            );
        }
        let push = |id| {
            let tx = tx.clone();
            tokio::spawn(async move { tx.send(Update::Reply(id, serde_json::Value::Null)).await })
        };
        let mut next = push(500);
        assert!(
            tokio::time::timeout(Duration::from_millis(10), &mut next)
                .await
                .is_err()
        );
        assert!(matches!(rx.try_recv(), Ok(Update::Reply(0, _))));
        assert!(next.await.unwrap());
        let waiting = push(501);
        rx.close();
        assert!(!waiting.await.unwrap());
    }
}
