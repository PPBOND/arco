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
mod overlap;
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
/// How many buffered items are prepared in one job. What is prepared stays in memory until it
/// applies, a frame's share at a time.
const REPLAY_ITEMS: usize = 32;
// Every piece of text is an event of its own here, and a slow computer takes a while to answer.
pub(crate) const PENDING_EVENTS: usize = 4096;
pub(crate) const PENDING_BYTES: usize = 4 * 1024 * 1024;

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
type PreparedPage = Result<VecDeque<Chunk>, String>;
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

struct PageResult {
    // Each worker owns a distinct slot. The queue transfers its last Arc to
    // the last dispatched chunk. No observer may keep an extra strong handle.
    slots: Vec<Mutex<Option<Chunk>>>,
    result: oneshot::Sender<PreparedPage>,
    cancelled: Arc<AtomicBool>,
    waker: Option<Waker>,
    started: Instant,
}

impl PageResult {
    fn finish(self: Arc<Self>, index: usize, prepared: Option<Chunk>) {
        if self.cancelled.load(Ordering::Acquire) {
            return;
        }
        if let Some(chunk) = prepared {
            // Syntax state is Send but not Sync. Each slot has exactly one
            // writer, and the final reader consumes the slots without locking.
            let mut slot = self.slots[index].try_lock().expect("unique chunk writer");
            debug_assert!(slot.is_none());
            *slot = Some(chunk);
        }
        // Every non-cancelled dispatch consumes its handle here, including a
        // failed preparation. Exactly one worker owns the completed page.
        let Some(complete) = Arc::into_inner(self) else {
            return;
        };
        let result = take_chunks(complete.slots);
        if complete.cancelled.load(Ordering::Acquire) {
            return;
        }
        if std::env::var_os("CPUI_TRACE").is_some() {
            eprintln!(
                "arco-ui: phase=history-prepare end elapsed_ms={:.3}",
                complete.started.elapsed().as_secs_f64() * 1000.
            );
        }
        if complete.result.send(result).is_ok()
            && let Some(waker) = &complete.waker
        {
            waker.wake();
        }
    }
}

fn preparation_error() -> String {
    "History preparation failed; retry opening the conversation".to_owned()
}

// Transfer just the queue headers. Keep each worker's allocation until
// its last row is consumed. A failed slot still rejects the entire page.
fn take_chunks(slots: Vec<Mutex<Option<Chunk>>>) -> PreparedPage {
    let mut chunks = VecDeque::with_capacity(slots.len());
    for slot in slots {
        let chunk = slot
            .into_inner()
            .unwrap_or_else(|e| e.into_inner())
            .ok_or_else(preparation_error)?;
        if !chunk.is_empty() {
            chunks.push_back(chunk);
        }
    }
    Ok(chunks)
}

type BackgroundTask = Box<dyn FnOnce() + Send>;

// A queued page already owns its items and completion. Move that work out of
// the queue without allocating another closure for each chunk under the lock.
enum Task {
    Page(Vec<Item>, usize, Arc<PageResult>),
    Discard(PageParts),
    Background(BackgroundTask),
}

impl Task {
    fn run(self) {
        match self {
            Self::Page(items, index, target) => {
                let prepared = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    prepare_items(items, &target.cancelled)
                }))
                .ok()
                .flatten();
                target.finish(index, prepared);
            }
            Self::Discard(page) => drop(page),
            Self::Background(task) => task(),
        }
    }
}
#[derive(Default)]
struct Queue {
    preparing: usize,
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
                        let task = {
                            let (queue, ready) = &*shared;
                            let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
                            loop {
                                if let Some(mut page) = queue.pages.pop_front() {
                                    if page.shared.cancelled.load(Ordering::Acquire) {
                                        break Task::Discard(page);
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
                                    break Task::Page(items, index, target);
                                }
                                if let Some(task) = queue.tasks.pop_front() {
                                    break Task::Background(task);
                                }
                                queue = ready.wait(queue).unwrap_or_else(|e| e.into_inner());
                            }
                        };
                        let _ =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| task.run()));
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
        // Reserve a position before splitting. Destructors, allocations and
        // item moves must not hold up workers dispatching another page.
        {
            let mut discarded = [const { None }; QUEUED];
            let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
            for i in (0..q.pages.len()).rev() {
                if q.pages[i].shared.cancelled.load(Ordering::Acquire) {
                    discarded[i] = q.pages.remove(i);
                }
            }
            if q.pages.len() + q.preparing >= QUEUED {
                return Err(job);
            }
            q.preparing += 1;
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
        let total = items.len();
        let chunk_size = total.div_ceil(parts);
        let mut chunks = VecDeque::with_capacity(parts);
        while items.len() > chunk_size {
            chunks.push_front(items.split_off(items.len() - chunk_size));
        }
        chunks.push_front(items);
        let count = chunks.len();
        let shared = Arc::new(PageResult {
            slots: (0..count).map(|_| Mutex::new(None)).collect(),
            result,
            cancelled,
            waker,
            started: Instant::now(),
        });
        let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
        queue.preparing -= 1;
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
        let mut repeats = Vec::new();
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
            if let Some(previous) = previous {
                repeats.push((at, previous));
            }
        }
        repeats
    };
    let mut prepared: VecDeque<PreparedItem> = VecDeque::with_capacity(items.len());
    let mut repeats = repeats.into_iter().peekable();
    for (at, item) in items.into_iter().enumerate() {
        if cancelled.load(Ordering::Acquire) {
            return None;
        }
        let rows = match repeats.next_if(|&(row, _)| row == at) {
            Some((_, index)) => prepared[index].prepared.copy_answer(),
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

fn json_bytes(value: &impl serde::Serialize) -> Option<usize> {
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
    serde_json::to_writer(&mut count, value).ok()?;
    Some(count.0)
}

struct Buffered {
    first: u64,
    event: ThreadEvent,
    // Only merged text needs offsets. A single event has no extra allocation.
    ends: Vec<usize>,
    bytes: usize,
}

impl Buffered {
    fn count(&self) -> usize {
        self.ends.len().max(1)
    }

    fn last(&self) -> u64 {
        self.first + (self.count() - 1) as u64
    }

    fn charge(&self) -> Option<usize> {
        if let ThreadEvent::TextDelta { item_id, delta } = &self.event
            && self.ends.len() > 1
        {
            // JSON escapes concatenate. Count the quoted strings without their two quotes.
            let empty = ThreadEvent::TextDelta {
                item_id: String::new(),
                delta: String::new(),
            };
            let header = json_bytes(&empty)? + json_bytes(item_id)? - 2;
            return header
                .checked_mul(self.count())?
                .checked_add(json_bytes(delta)? - 2);
        }
        json_bytes(&self.event)
    }

    // The caller has already ruled out complete coverage.
    fn trim(&mut self, through: u64) {
        if through < self.first {
            return;
        }
        let ThreadEvent::TextDelta { delta, .. } = &mut self.event else {
            unreachable!()
        };
        let (skip, start) = overlap::covered_prefix(self.first, &self.ends, through);
        self.first = through + 1;
        self.ends.drain(..skip);
        if start != 0 {
            // A short suffix must not pin an uncharged prefix throughout preparation.
            *delta = delta.split_off(start);
            for end in &mut self.ends {
                *end -= start;
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct PendingEvents {
    events: VecDeque<Buffered>,
    // Main keeps its charge when the queue moves to a replay batch.
    count: usize,
    pub(crate) bytes: usize,
    pub(crate) resync: bool,
}

impl PendingEvents {
    pub(crate) fn is_empty(&self) -> bool {
        self.count == 0
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.count
    }

    pub(crate) fn push(&mut self, first: u64, event: ThreadEvent) {
        self.enqueue(Buffered {
            first,
            event,
            ends: Vec::new(),
            bytes: 0,
        });
    }

    pub(crate) fn deltas(&mut self, run: crate::backend::Deltas, through: u64) {
        if self.resync || run.last() <= through {
            return;
        }
        let mut entry = Buffered {
            first: run.first,
            event: ThreadEvent::TextDelta {
                item_id: run.item,
                delta: run.text,
            },
            ends: run.ends,
            bytes: 0,
        };
        entry.trim(through);
        self.enqueue(entry);
    }

    fn enqueue(&mut self, mut entry: Buffered) {
        if self.resync {
            return;
        }
        if self.count + entry.count() <= PENDING_EVENTS
            && let Some(bytes) = entry.charge()
            && self.bytes.saturating_add(bytes) <= PENDING_BYTES
        {
            self.count += entry.count();
            self.bytes += bytes;
            entry.bytes = bytes;
            self.events.push_back(entry);
        } else {
            self.clear();
            self.resync = true;
        }
    }

    pub(crate) fn clear(&mut self) {
        self.events.clear();
        self.count = 0;
        self.bytes = 0;
        self.resync = false;
    }

    fn release(&mut self, count: usize, bytes: usize) {
        self.count = self.count.saturating_sub(count);
        self.bytes = self.bytes.saturating_sub(bytes);
    }

    pub(crate) fn cover(
        &mut self,
        lane: Lane,
        seq: u64,
        before: Option<u64>,
        timeline: &mut timeline::Timeline,
    ) {
        let mut covered = |entry: &mut Buffered| {
            if entry.first > seq {
                return false;
            }
            // A covered edit can still invalidate rows outside the returned page.
            if !timeline.provisional
                && let Some(first) = before
            {
                let id = match &entry.event {
                    ThreadEvent::ItemAdded { item } | ThreadEvent::ItemUpdated { item } => {
                        Some(&item.id)
                    }
                    ThreadEvent::TextDelta { item_id, .. } => Some(item_id),
                    _ => None,
                };
                timeline.provisional = id
                    .and_then(|id| timeline.ordinal(id))
                    .is_some_and(|at| at < first);
            }
            self.count -= entry.count();
            self.bytes -= entry.bytes;
            if entry.last() <= seq {
                return true;
            }
            entry.trim(seq);
            entry.bytes = entry.charge().expect("a suffix fits the original charge");
            self.count += entry.count();
            self.bytes += entry.bytes;
            false
        };
        match lane {
            Lane::Main => while self.events.pop_front_if(&mut covered).is_some() {},
            Lane::Child => self.events.retain_mut(|event| !covered(event)),
        }
    }
}

struct Batch {
    generation: u64,
    kind: Kind,
    cancelled: Arc<AtomicBool>,
    waiting: Option<Job>,
    result: oneshot::Receiver<PreparedPage>,
    ready: Option<VecDeque<Chunk>>,
    replay: VecDeque<Buffered>,
    /// The number and the byte charge of each event that is being prepared or waits to apply.
    replaying: VecDeque<(u64, usize)>,
    staged: Option<timeline::Timeline>,
    /// Publish the backwards cursor only when the whole page has reached the timeline.
    cursor: Option<(Option<u64>, bool)>,
    /// The newest item before a page is read again, and the revision of the content then.
    known: Option<(Option<u64>, u64)>,
}
impl Drop for Batch {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(crate) struct History {
    pub(crate) show_loading_at: Option<Instant>,
    lanes: [Option<Batch>; 2],
    earlier: [overlap::Earlier; 2],
    due: Option<Instant>,
    next_lane: usize,
    /// Why an earlier page did not load. The reader tries again.
    pub(crate) failed: Option<String>,
}
impl History {
    pub(crate) fn earlier(&mut self, lane: Lane) -> &mut overlap::Earlier {
        &mut self.earlier[lane.index()]
    }

    fn begin(&mut self, lane: Lane, generation: u64, kind: Kind, items: Vec<Item>) -> &mut Batch {
        self.install(lane, generation, kind, PageWork::new(items))
    }

    fn install(&mut self, lane: Lane, generation: u64, kind: Kind, work: PageWork) -> &mut Batch {
        self.due = None;
        self.lanes[lane.index()].insert(Batch {
            generation,
            kind,
            cancelled: work.cancelled,
            result: work.result,
            waiting: work.waiting,
            ready: work.empty.then(VecDeque::new),
            replay: VecDeque::new(),
            replaying: VecDeque::new(),
            staged: None,
            cursor: None,
            known: None,
        })
    }
    pub(crate) fn cancel(&mut self, lane: Lane) {
        self.lanes[lane.index()] = None;
        self.earlier[lane.index()].reset();
    }
    pub(crate) fn active(&self, lane: Lane) -> bool {
        self.lanes[lane.index()].is_some()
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

/// Older history starts loading this many screens before the reader reaches it, and at least this
/// far. Someone who scrolls fast is at the top before a page has come over a shorter way.
const SCREENS: f32 = 3.;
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
    short_page: bool,
    measuring_before: Option<u64>,
    fill_before: Option<u64>,
    fills: u8,
}

impl Upward {
    const AUTO_PAGES: u8 = 2;

    /// Once the reader navigates, only their input may request more history.
    /// The next conversation generation starts with a fresh budget.
    pub(crate) fn stop_filling(&mut self) {
        self.fills = Self::AUTO_PAGES;
    }

    /// A folded tool group can make a full page shorter than the viewport.
    /// Read at most two pages without input, once per advancing cursor. The
    /// normal scrolling path stays available after an error or the limit.
    pub(crate) fn fill_short_page(&mut self, before: Option<u64>, repaint: impl FnOnce()) -> bool {
        let Some(before) = before else { return false };
        if !self.short_page
            || self.fills >= Self::AUTO_PAGES
            || self.fill_before.is_some_and(|last| before >= last)
        {
            return false;
        }
        // Metrics describe the last layout. After prepending a page they may
        // still describe the shorter list, so confirm on the next pass.
        if self.measuring_before.replace(before) != Some(before) {
            repaint();
            return false;
        }
        self.fills += 1;
        self.fill_before = Some(before);
        true
    }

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
        up && offset <= (viewport * SCREENS).max(AUTO_LOAD)
            && self.until.is_some_and(|until| now <= until)
    }
}

#[cfg(test)]
#[path = "history_load_tests.rs"]
mod tests;

#[path = "history_load/application.rs"]
mod application;
