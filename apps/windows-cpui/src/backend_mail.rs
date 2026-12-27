use super::{ServerEvent, Update};
use arco_proto::ThreadEvent;
use std::{
    collections::VecDeque,
    io::{self, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use tokio::sync::Notify;

const MAX_ENTRIES: usize = 256;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const CONTROL_ENTRIES: usize = 32;
const CONTROL_BYTES: usize = 512 * 1024;
const MAX_RUN: usize = 64;

#[derive(Clone)]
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
// text path is O(1). One snapshot can be in flight independently of the byte
// budget for events replayed immediately after that snapshot.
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
        Update::Opened(..) | Update::Earlier(..) => return 0,
        Update::More(threads, cursor, _) => payload_size(&(threads, cursor)),
        Update::Connected(info) => payload_size(info),
        Update::DesktopReady(info, prefs) => payload_size(&(info, prefs)),
        Update::Notify(info) => payload_size(info),
        Update::Reply(_, value) => payload_size(value),
        Update::History(_, value) => payload_size(value),
        #[cfg(windows)]
        Update::Asset(_, asset) => asset
            .data
            .capacity()
            .saturating_add(asset.mime_type.capacity()),
        Update::Rejected(_, code, msg)
        | Update::ThreadFailed(_, code, msg)
        | Update::SideChatRejected(_, code, msg) => code.len().saturating_add(msg.len()),
        Update::Failed(msg) | Update::Disconnected(msg) | Update::Stopped(msg) => msg.len(),
        Update::Language(lang) => lang.as_ref().map_or(0, String::len),
        Update::Badge(_) | Update::Core(..) | Update::SideChatOpenDeferred(_) => 0,
        #[cfg(windows)]
        Update::Computer(_) => 0,
        Update::Deltas(run) => run.text.len(),
    };
    bytes
        .saturating_add(std::mem::size_of::<Update>())
        .min(MAX_BYTES)
}

#[derive(Default)]
struct State {
    entries: VecDeque<(Update, usize)>,
    disconnects: usize,
    page_queued: bool,
    bytes: usize,
    /// How much of it is text that arrives in pieces, and its bytes. Only that can be dropped, so
    /// the large output of a tool must not count against it.
    text: (usize, usize),
    resync: bool,
    closed: bool,
}
#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    // Only change this hint under the queue lock, including when publishing a
    // resync marker. A frame with no incoming work can skip the lock entirely.
    readable: AtomicBool,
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
        if matches!(update, Some(Update::Opened(..) | Update::Earlier(..))) {
            if state.page_queued || state.entries.len() >= MAX_ENTRIES - 1 {
                return None;
            }
            state.page_queued = true;
            state.entries.push_back((update.take().unwrap(), 0));
        } else if let Some(Update::Event(event)) = update.as_ref()
            && let ServerEvent::Thread {
                thread_id,
                seq,
                event: ThreadEvent::TextDelta { item_id, delta },
            } = event.as_ref()
        {
            if state.resync {
                return Some(false);
            }
            if state.text.0 >= MAX_ENTRIES - CONTROL_ENTRIES
                || state.text.1.saturating_add(cost) > MAX_BYTES - CONTROL_BYTES
            {
                state.resync = true;
                state
                    .entries
                    .push_back((Update::event(ServerEvent::AppResync {}), 0));
                self.0.readable.store(true, Ordering::Release);
                return Some(true);
            }
            if let Some((Update::Deltas(run), charge)) = state.entries.back_mut()
                && run.append(thread_id, item_id, *seq, delta)
            {
                // Charge for retained text and offsets, not for discarded duplicate IDs.
                let extra = delta.len() + std::mem::size_of::<usize>();
                *charge += extra;
                state.bytes += extra;
                state.text.1 += extra;
                return Some(true);
            }
            let Some(Update::Event(event)) = update.take() else {
                unreachable!()
            };
            Self::queue_thread_event(event, &mut state, cost);
            state.text.0 += 1;
            state.text.1 += cost;
        } else {
            // Reserve one marker slot even when all queued events are reliable.
            if state.entries.len() >= MAX_ENTRIES - 1
                || (!state.entries.is_empty() && state.bytes.saturating_add(cost) > MAX_BYTES)
            {
                return None;
            }
            if matches!(update, Some(Update::Disconnected(_))) {
                state.disconnects += 1;
            }
            state.entries.push_back((update.take().unwrap(), cost));
        }
        state.bytes += cost;
        if state.entries.len() == 1 {
            self.0.readable.store(true, Ordering::Release);
        }
        Some(true)
    }

    fn queue_thread_event(
        event: Arc<arco_proto::rpc::ServerEvent>,
        state: &mut State,
        cost: usize,
    ) {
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
    }
    pub(super) async fn send(&self, update: Update) -> bool {
        let cost = weight(&update);
        let mut update = Some(update);
        if let Some(sent) = self.push(&mut update, cost) {
            return sent;
        }
        // Subscribe before retrying on a full queue to avoid missing a pop.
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

    // A window behind on updates can still issue commands for the previous connection.
    pub(super) async fn wait_for_disconnect(&self) {
        loop {
            let room = self.0.room.notified();
            {
                let state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
                if state.closed || state.disconnects == 0 {
                    return;
                }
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
        let mut state = self.0.state.lock().unwrap();
        if matches!(update, Update::Disconnected(_)) {
            state.disconnects += 1;
        }
        state.entries.push_back((update, 0));
        self.0.readable.store(true, Ordering::Release);
    }
}
impl Receiver {
    pub(super) fn try_recv(&self) -> Result<Update, mpsc::TryRecvError> {
        if !self.0.readable.load(Ordering::Acquire) {
            return Err(mpsc::TryRecvError::Empty);
        }
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some((update, cost)) = state.entries.pop_front() else {
            return Err(mpsc::TryRecvError::Empty);
        };
        state.bytes -= cost;
        if matches!(update, Update::Deltas(_)) {
            state.text.0 -= 1;
            state.text.1 -= cost;
        }
        if matches!(update, Update::Opened(..) | Update::Earlier(..)) {
            state.page_queued = false;
        }
        if matches!(update, Update::Disconnected(_)) {
            state.disconnects -= 1;
        }
        if state.entries.is_empty() {
            self.0.readable.store(false, Ordering::Release);
        }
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
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn perf_native_secondary_page() {
        use crate::backend::HistoryReply;
        use arco_proto::{Item, ItemKind, rpc::ThreadItemsResult};
        let page=ThreadItemsResult{seq:None,has_more:true,items:(0..200).map(|ordinal|Item{
            ordinal,id:ordinal.to_string(),ts:None,turn_id:Some("turn".into()),
            kind:ItemKind::ToolCall(serde_json::from_value(serde_json::json!({"callId":"tool","kind":"execute","title":"exec","status":"completed","content":[{"type":"terminal","output":"a".repeat(512)}],"locations":[],"childThreadIds":[]})).unwrap())
        }).collect()};
        let expected = weight(&Update::Reply(0, serde_json::to_value(&page).unwrap()));
        crate::conversation_perf_tests::compare("secondary_page", |fast| {
            let input = page.clone();
            let start = std::time::Instant::now();
            let update = if fast {
                Update::History(7, HistoryReply::Items(input))
            } else {
                Update::Reply(
                    7,
                    serde_json::from_value(serde_json::to_value(input).unwrap()).unwrap(),
                )
            };
            let bytes = weight(&update);
            let result: ThreadItemsResult = match update {
                Update::Reply(_, value) => serde_json::from_value(value).unwrap(),
                Update::History(_, page) => page.items().unwrap(),
                _ => unreachable!(),
            };
            let elapsed = start.elapsed();
            assert_eq!(bytes, expected);
            assert_eq!(result.items, page.items);
            assert_eq!(result.has_more, page.has_more);
            elapsed
        });
    }
    #[test]
    fn secondary_pages_keep_the_json_charge_including_escaped_images_and_the_cap() {
        use crate::backend::HistoryReply;
        use arco_proto::{ContentBlock, Item, ItemKind, rpc::ThreadItemsResult};
        let mut seed = 7u32;
        let mut page = ThreadItemsResult {
            seq: None,
            items: vec![],
            has_more: true,
        };
        for ordinal in 0..24 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let data = if ordinal == 23 {
                "x".repeat(MAX_BYTES)
            } else {
                "中\n\t\"".repeat(seed as usize % 100)
            };
            page.items.push(Item {
                id: ordinal.to_string(),
                ordinal,
                turn_id: None,
                ts: None,
                kind: ItemKind::user(vec![ContentBlock::Image {
                    mime_type: "image/png".into(),
                    data: Some(data),
                    uri: None,
                }]),
            });
            let json = serde_json::to_value(&page).unwrap();
            let typed = Update::History(1, HistoryReply::Items(page.clone()));
            assert_eq!(weight(&typed), weight(&Update::Reply(1, json)));
        }
    }
    #[test]
    fn empty_poll_does_not_wait_for_the_queue_lock() {
        let (tx, rx) = channel();
        std::thread::scope(|scope| {
            let guard = tx.0.state.lock().unwrap();
            let (done, wait) = mpsc::channel();
            let reader = &rx;
            scope.spawn(move || {
                done.send(matches!(reader.try_recv(), Err(mpsc::TryRecvError::Empty)))
                    .unwrap()
            });
            let polled = wait.recv_timeout(std::time::Duration::from_secs(3));
            drop(guard);
            assert!(polled.unwrap());
        });
        tx.prime(Update::Stopped("closed".into()));
        assert!(matches!(rx.try_recv(), Ok(Update::Stopped(_))));
        assert!(!tx.0.readable.load(Ordering::Acquire));
    }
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
    async fn opening_does_not_force_a_resync_for_one_byte() {
        let app = crate::render_tests::conversation_fixture();
        let open = arco_proto::rpc::ThreadOpenResult {
            thread: app.product.thread.clone().unwrap(),
            items: vec![],
            has_more: false,
            seq: 1,
            options: vec![],
            commands: vec![],
            queue: vec![],
            pending_requests: vec![],
            usage: Default::default(),
        };
        let (tx, rx) = channel();
        assert!(tx.send(Update::opened(1, open)).await);
        assert!(tx.send(delta(2, "a")).await);
        assert!(matches!(rx.try_recv(), Ok(Update::Opened(1, _))));
        assert!(
            matches!(rx.try_recv(), Ok(Update::Event(event)) if matches!(event.as_ref(), ServerEvent::Thread { seq: 2, .. }))
        );
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn queued_page_leaves_room_for_replay_and_limits_concurrent_pages() {
        use arco_proto::rpc::ThreadItemsResult;
        let (tx, rx) = channel();
        let page = |id| {
            Update::Earlier(
                id,
                ThreadItemsResult {
                    seq: None,
                    items: vec![],
                    has_more: true,
                },
            )
        };
        assert!(tx.send(page(1)).await);
        assert!(tx.send(delta(2, "a")).await);
        assert!(tx.send(delta(3, "中")).await);
        assert!(tx.send(Update::Badge(7)).await);
        let mut second = Some(page(2));
        assert_eq!(tx.push(&mut second, 0), None);
        assert!(matches!(rx.try_recv(), Ok(Update::Earlier(1, _))));
        assert_eq!(tx.push(&mut second, 0), Some(true));
        let Update::Deltas(run) = rx.try_recv().unwrap() else {
            panic!("missing replay")
        };
        assert_eq!((run.first, run.last(), run.text.as_str()), (2, 3, "a中"));
        assert!(matches!(rx.try_recv(), Ok(Update::Badge(7))));
        assert!(matches!(rx.try_recv(), Ok(Update::Earlier(2, _))));
        assert!(rx.try_recv().is_err());
        let state = tx.0.state.lock().unwrap();
        assert!(!state.page_queued && !state.resync && state.bytes == 0);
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
    async fn the_large_output_of_a_tool_does_not_drop_the_text_after_it() {
        let (tx, rx) = channel();
        let output = serde_json::json!("x".repeat(MAX_BYTES - CONTROL_BYTES));
        assert!(tx.send(Update::Reply(1, output)).await);
        assert!(tx.send(delta(1, "text")).await);
        assert!(matches!(rx.try_recv(), Ok(Update::Reply(1, _))));
        assert!(matches!(
            rx.try_recv(),
            Ok(Update::Event(event)) if matches!(event.as_ref(), ServerEvent::Thread { seq: 1, .. })
        ));
        assert_eq!(tx.0.state.lock().unwrap().text, (0, 0));
    }
    #[tokio::test]
    async fn reconnect_waits_for_the_last_disconnect_or_mailbox_close() {
        let (tx, rx) = channel();
        for _ in 0..2 {
            assert!(tx.send(Update::Disconnected("lost".into())).await);
        }
        let ready = tx.wait_for_disconnect();
        tokio::pin!(ready);
        assert!(futures_util::poll!(&mut ready).is_pending());
        assert!(matches!(rx.try_recv(), Ok(Update::Disconnected(_))));
        assert!(futures_util::poll!(&mut ready).is_pending());
        assert!(matches!(rx.try_recv(), Ok(Update::Disconnected(_))));
        assert!(futures_util::poll!(&mut ready).is_ready());

        assert!(tx.send(Update::Disconnected("lost".into())).await);
        let waiting = tx.wait_for_disconnect();
        tokio::pin!(waiting);
        assert!(futures_util::poll!(&mut waiting).is_pending());
        rx.close();
        assert!(futures_util::poll!(&mut waiting).is_ready());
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
