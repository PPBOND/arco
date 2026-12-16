use crate::{Conversation, timeline};
use arco_proto::{
    Item, ThreadEvent,
    rpc::{ThreadItemsResult, ThreadOpenResult},
};
use cpui::Waker;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

mod opening;
mod scroll_input;
pub(crate) use opening::Opening;
use opening::PageWork;
pub(crate) use scroll_input::ScrollInput;

fn worker_count(available_cpus: usize) -> usize {
    if available_cpus < 6 { 2 } else { 3 }
}

fn available_cpus() -> usize {
    let reported = std::thread::available_parallelism().map_or(1, usize::from);
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessAffinityMask};
        let (mut allowed, mut system) = (0usize, 0usize);
        // Windows can report the full processor group for a restricted process.
        // Both masks are local outputs and the pseudo-handle needs no close.
        let result =
            unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut allowed, &mut system) };
        if result.is_ok() && allowed != 0 {
            return reported.min(allowed.count_ones() as usize);
        }
    }
    reported
}
const QUEUED: usize = 2;
const APPLY_TIME: Duration = Duration::from_millis(4);
const APPLY_PAUSE: Duration = Duration::from_millis(8);
const PENDING_EVENTS: usize = 512;
const PENDING_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lane {
    Main,
    Child,
}
impl Lane {
    fn index(self) -> usize {
        match self {
            Self::Main => 0,
            Self::Child => 1,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Open,
    Earlier,
}

struct PreparedItem {
    item: Item,
    prepared: timeline::Prepared,
}
type Chunk = VecDeque<PreparedItem>;
type PreparedPage = Result<Chunk, String>;
struct Job {
    items: Vec<Item>,
    cancelled: Arc<AtomicBool>,
    result: oneshot::Sender<PreparedPage>,
    waker: Option<Waker>,
}
struct PageParts {
    chunks: VecDeque<Vec<Item>>,
    next: usize,
    shared: Arc<PageResult>,
}

struct PendingChunks {
    slots: Vec<Option<Chunk>>,
    remaining: usize,
    result: oneshot::Sender<PreparedPage>,
}

struct PageResult {
    // Only workers acquire this lock. The last completion takes the entire
    // batch, then assembles it and wakes the UI outside the critical section.
    pending: Mutex<Option<PendingChunks>>,
    cancelled: Arc<AtomicBool>,
    waker: Option<Waker>,
    started: Instant,
}

impl PageResult {
    fn finish(&self, index: usize, prepared: Option<Chunk>) {
        if self.cancelled.load(Ordering::Acquire) {
            return;
        }
        let complete = {
            let mut guard = self.pending.lock().unwrap_or_else(|err| err.into_inner());
            let batch = guard.as_mut().expect("one completion per chunk");
            batch.slots[index] = prepared;
            batch.remaining -= 1;
            if batch.remaining != 0 {
                return;
            }
            guard.take().unwrap()
        };
        let result = join_chunks(complete.slots);
        if self.cancelled.load(Ordering::Acquire) {
            return;
        }
        if std::env::var_os("CPUI_TRACE").is_some() {
            eprintln!(
                "arco-ui: phase=history-prepare end elapsed_ms={:.3}",
                self.started.elapsed().as_secs_f64() * 1000.
            );
        }
        if complete.result.send(result).is_ok()
            && let Some(waker) = &self.waker
        {
            waker.wake();
        }
    }
}

fn preparation_error() -> String {
    "History preparation failed; retry opening the conversation".to_owned()
}

fn join_chunks(slots: Vec<Option<Chunk>>) -> PreparedPage {
    let mut chunks = slots.into_iter();
    let mut page = chunks.next().flatten().ok_or_else(preparation_error)?;
    page.reserve(chunks.as_slice().iter().flatten().map(VecDeque::len).sum());
    for chunk in chunks {
        page.append(&mut chunk.ok_or_else(preparation_error)?);
    }
    Ok(page)
}

type BackgroundTask = Box<dyn FnOnce() + Send>;
#[derive(Default)]
struct Queue {
    pages: VecDeque<PageParts>,
    tasks: VecDeque<BackgroundTask>,
}
struct Pool {
    shared: Arc<(Mutex<Queue>, Condvar)>,
    workers: usize,
}
impl Pool {
    fn new(requested: usize) -> Self {
        let shared = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let mut workers = 0;
        for index in 0..requested {
            let shared = shared.clone();
            if std::thread::Builder::new()
                .name(format!("arco-history-{index}"))
                .spawn(move || {
                    loop {
                        let task: BackgroundTask = {
                            let (queue, ready) = &*shared;
                            let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
                            loop {
                                if let Some(mut page) = queue.pages.pop_front() {
                                    if page.shared.cancelled.load(Ordering::Acquire) {
                                        continue;
                                    }
                                    let items = page.chunks.pop_front().expect("non-empty page");
                                    let index = page.next;
                                    // Transfer ownership on the last dispatch to avoid a clone.
                                    let target = if page.chunks.is_empty() {
                                        page.shared
                                    } else {
                                        let target = page.shared.clone();
                                        page.next += 1;
                                        queue.pages.push_back(page);
                                        target
                                    };
                                    break Box::new(move || {
                                        let prepared =
                                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                                                || prepare_items(items, &target.cancelled),
                                            ))
                                            .ok()
                                            .flatten();
                                        target.finish(index, prepared);
                                    }) as BackgroundTask;
                                }
                                if let Some(task) = queue.tasks.pop_front() {
                                    break task;
                                }
                                queue = ready.wait(queue).unwrap_or_else(|e| e.into_inner());
                            }
                        };
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(task));
                    }
                })
                .is_ok()
            {
                workers += 1;
            }
        }
        Self { shared, workers }
    }

    fn submit(&self, job: Job) -> Result<(), Job> {
        let (queue, ready) = &*self.shared;
        let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
        queue
            .pages
            .retain(|page| !page.shared.cancelled.load(Ordering::Acquire));
        if queue.pages.len() >= QUEUED {
            return Err(job);
        }
        let Job {
            mut items,
            cancelled,
            result,
            waker,
        } = job;
        // Give each worker several chances to help with a page whose code
        // fences or tables are concentrated in just one section.
        let parts = (self.workers * 4)
            .min(items.len().div_ceil(24).max(self.workers))
            .min(items.len() / 4)
            .max(1);
        let chunk_size = items.len().div_ceil(parts);
        let mut chunks = VecDeque::with_capacity(parts);
        while items.len() > chunk_size {
            chunks.push_front(items.split_off(items.len() - chunk_size));
        }
        chunks.push_front(items);
        let count = chunks.len();
        let shared = Arc::new(PageResult {
            pending: Mutex::new(Some(PendingChunks {
                slots: (0..count).map(|_| None).collect(),
                remaining: count,
                result,
            })),
            cancelled,
            waker,
            started: Instant::now(),
        });
        queue.pages.push_back(PageParts {
            chunks,
            next: 0,
            shared,
        });
        drop(queue);
        if count == 1 {
            ready.notify_one();
        } else {
            ready.notify_all();
        }
        Ok(())
    }
}
fn prepare_items(items: Vec<Item>, cancelled: &AtomicBool) -> Option<VecDeque<PreparedItem>> {
    // Replies can repeat in agent logs. Borrow keys only for this chunk. No
    // text, parsing state, or per-session data survives in the worker pool.
    let repeats = {
        let mut seen = std::collections::HashMap::new();
        let mut repeats = Vec::with_capacity(items.len());
        for (at, item) in items.iter().enumerate() {
            if cancelled.load(Ordering::Acquire) {
                return None;
            }
            let previous = match &item.kind {
                arco_proto::ItemKind::AgentMessage {
                    text,
                    streaming: false,
                } if (32..=65536).contains(&text.len()) => seen.insert(text.as_str(), at),
                _ => None,
            };
            repeats.push(previous);
        }
        repeats
    };
    let mut prepared: VecDeque<PreparedItem> = VecDeque::with_capacity(items.len());
    for (item, previous) in items.into_iter().zip(repeats) {
        if cancelled.load(Ordering::Acquire) {
            return None;
        }
        let rows = match previous {
            Some(index) => prepared[index].prepared.copy_answer(),
            None => timeline::prepare_history(&item),
        };
        prepared.push_back(PreparedItem {
            item,
            prepared: rows,
        });
    }
    Some(prepared)
}
fn pool() -> &'static Pool {
    static POOL: OnceLock<Pool> = OnceLock::new();
    POOL.get_or_init(|| Pool::new(worker_count(available_cpus())))
}

pub(crate) fn background<F: FnOnce() + Send + 'static>(task: F) -> Result<(), F> {
    if pool().workers == 0 {
        // A failed OS thread allocation is permanent for this pool. Keep final
        // messages and disclosure usable instead of requesting frames forever.
        task();
        return Ok(());
    }
    try_background(task)
}

/// Optional work can fall back to the live view without blocking the UI.
pub(crate) fn try_background<F: FnOnce() + Send + 'static>(task: F) -> Result<(), F> {
    let pool = pool();
    if pool.workers == 0 {
        return Err(task);
    }
    let (queue, ready) = &*pool.shared;
    let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
    if queue.tasks.len() >= 8 {
        return Err(task);
    }
    queue.tasks.push_back(Box::new(task));
    ready.notify_one();
    Ok(())
}

fn event_bytes(event: &ThreadEvent) -> Option<usize> {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.saturating_add(bytes.len());
            if self.0 > PENDING_BYTES {
                return Err(std::io::ErrorKind::FileTooLarge.into());
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, event).ok()?;
    Some(count.0)
}

struct Batch {
    generation: u64,
    kind: Kind,
    cancelled: Arc<AtomicBool>,
    waiting: Option<Job>,
    result: oneshot::Receiver<PreparedPage>,
    ready: Option<VecDeque<PreparedItem>>,
    replay: VecDeque<(u64, ThreadEvent)>,
    replay_seq: Option<u64>,
    replay_bytes: usize,
    staged: Option<timeline::Timeline>,
}
impl Drop for Batch {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(crate) struct History {
    lanes: [Option<Batch>; 2],
    replaying: Option<Lane>,
    due: Option<Instant>,
    next_lane: usize,
    main_pending_bytes: usize,
    main_resync: bool,
}
impl History {
    fn begin(&mut self, lane: Lane, generation: u64, kind: Kind, items: Vec<Item>) {
        self.install(lane, generation, kind, PageWork::new(items));
    }

    fn install(&mut self, lane: Lane, generation: u64, kind: Kind, work: PageWork) {
        self.cancel(lane);
        self.lanes[lane.index()] = Some(Batch {
            generation,
            kind,
            cancelled: work.cancelled,
            result: work.result,
            waiting: work.waiting,
            ready: work.empty.then(VecDeque::new),
            replay: VecDeque::new(),
            replay_seq: None,
            replay_bytes: 0,
            staged: None,
        });
        self.due = None;
    }
    pub(crate) fn cancel(&mut self, lane: Lane) {
        self.lanes[lane.index()] = None;
    }
    pub(crate) fn active(&self, lane: Lane) -> bool {
        self.lanes[lane.index()].is_some()
    }
    pub(crate) fn replaying(&self, lane: Lane) -> bool {
        self.replaying == Some(lane)
    }
    fn prepare(&mut self, lane: Lane, waker: &Waker) -> Result<bool, String> {
        let Some(batch) = &mut self.lanes[lane.index()] else {
            return Ok(false);
        };
        if let Some(mut job) = batch.waiting.take() {
            let pool = pool();
            if pool.workers == 0 {
                return Err("Could not start history preparation worker".into());
            }
            job.waker = Some(waker.clone());
            if let Err(job) = pool.submit(job) {
                batch.waiting = Some(job);
            }
        }
        if batch.ready.is_none() {
            match batch.result.try_recv() {
                Ok(result) => batch.ready = Some(result?),
                Err(oneshot::error::TryRecvError::Empty) => return Ok(false),
                Err(oneshot::error::TryRecvError::Closed) => {
                    return Err("History worker stopped before publishing a page".into());
                }
            }
        }
        Ok(batch.ready.is_some())
    }
}

/// The row above a partly loaded history: a spinner while the previous page loads, otherwise
/// blank, as scrolling up into it loads that page.
pub(crate) fn older_row(ui: &mut cpui::Ui<'_>, loading: bool) {
    ui.row()
        .w_fill()
        .h(32)
        .justify_center()
        .items_center()
        .children(|ui| {
            if loading {
                ui.spinner().size(14.);
            }
        });
}

/// Older history starts loading this far (or one screen, if taller) before the reader reaches
/// it, as in the original timeline.
const AUTO_LOAD: f32 = 600.;
/// How long upward input counts as intent to read further back: a wheel's glide outlasts it.
const INTENT: Duration = Duration::from_millis(320);

/// Whether the reader is moving up into older history by any means: the wheel, the scrollbar, the
/// keyboard or a touch drag. The list also moves on its own, when a page is added above or rows
/// are measured, so only a move up soon after input counts, as in the original timeline.
#[derive(Default)]
pub(crate) struct Upward {
    generation: u64,
    offset: Option<f32>,
    until: Option<Instant>,
}

impl Upward {
    /// Takes this frame's scroll `offset` and `viewport` of the list of `generation`, and
    /// whether there was input that can scroll; returns whether to load the previous page.
    pub(crate) fn reached(
        &mut self,
        generation: u64,
        metrics: Option<(f32, f32)>,
        input: bool,
        now: Instant,
    ) -> bool {
        if self.generation != generation {
            *self = Self {
                generation,
                ..Self::default()
            };
        }
        if input {
            self.until = Some(now + INTENT);
        }
        let Some((offset, viewport)) = metrics else {
            return false;
        };
        let up = self
            .offset
            .replace(offset)
            .is_some_and(|previous| offset < previous - 0.5);
        up && offset <= viewport.max(AUTO_LOAD) && self.until.is_some_and(|until| now <= until)
    }
}

#[cfg(test)]
#[path = "history_load_tests.rs"]
mod tests;

#[path = "history_load/application.rs"]
mod application;
