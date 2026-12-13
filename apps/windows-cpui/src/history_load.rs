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
type ResultSlot = Arc<Mutex<Option<Result<VecDeque<PreparedItem>, String>>>>;
struct Job {
    items: Vec<Item>,
    cancelled: Arc<AtomicBool>,
    result: ResultSlot,
    waker: Option<Waker>,
}
struct PageParts {
    chunks: VecDeque<Vec<Item>>,
    next: usize,
    shared: Arc<PageResult>,
}

struct PageResult {
    slots: Mutex<(usize, Vec<Option<VecDeque<PreparedItem>>>)>,
    cancelled: Arc<AtomicBool>,
    result: ResultSlot,
    waker: Option<Waker>,
    started: Instant,
}

impl PageResult {
    fn finish(&self, index: usize, prepared: Option<VecDeque<PreparedItem>>) {
        if self.cancelled.load(Ordering::Acquire) {
            return;
        }
        let parts = {
            let mut state = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            state.1[index] = prepared;
            state.0 -= 1;
            if state.0 != 0 {
                return;
            }
            std::mem::take(&mut state.1)
        };
        let mut page = VecDeque::new();
        let result = parts
            .into_iter()
            .try_for_each(|part| {
                let mut part = part.ok_or_else(|| {
                    "History preparation failed; retry opening the conversation".to_owned()
                })?;
                page.append(&mut part);
                Ok(())
            })
            .map(|()| page);
        if self.cancelled.load(Ordering::Acquire) {
            return;
        }
        if std::env::var_os("CPUI_TRACE").is_some() {
            eprintln!(
                "arco-ui: phase=history-prepare end elapsed_ms={:.3}",
                self.started.elapsed().as_secs_f64() * 1000.
            );
        }
        *self.result.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
        if let Some(waker) = &self.waker {
            waker.wake();
        }
    }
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
                                    let target = page.shared.clone();
                                    if !page.chunks.is_empty() {
                                        page.next += 1;
                                        queue.pages.push_back(page);
                                    }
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
            slots: Mutex::new((count, (0..count).map(|_| None).collect())),
            cancelled,
            result,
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
    let pool = pool();
    if pool.workers == 0 {
        // A failed OS thread allocation is permanent for this pool. Keep final
        // messages and disclosure usable instead of requesting frames forever.
        task();
        return Ok(());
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
    result: ResultSlot,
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
        self.cancel(lane);
        let cancelled = Arc::new(AtomicBool::new(false));
        let result = Arc::new(Mutex::new(None));
        let empty = items.is_empty();
        self.lanes[lane.index()] = Some(Batch {
            generation,
            kind,
            cancelled: cancelled.clone(),
            result: result.clone(),
            waiting: (!empty).then_some(Job {
                items,
                cancelled,
                result,
                waker: None,
            }),
            ready: empty.then(VecDeque::new),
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
            if let Some(result) = batch
                .result
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                batch.ready = Some(result?);
            }
        }
        Ok(batch.ready.is_some())
    }
}

impl Conversation {
    pub(crate) fn cancel_main_history(&mut self) {
        self.history.cancel(Lane::Main);
        self.history.main_pending_bytes = 0;
        self.history.main_resync = false;
    }
    pub(crate) fn buffer_history_event(&mut self, seq: u64, event: ThreadEvent) {
        if self.history.main_resync {
            return;
        }
        let replay = self.history.lanes[Lane::Main.index()]
            .as_ref()
            .map_or(0, |batch| {
                batch.replay.len() + usize::from(batch.replay_seq.is_some())
            });
        let bytes = event_bytes(&event);
        if self.pending.len() + replay >= PENDING_EVENTS
            || bytes.is_none_or(|bytes| {
                self.history.main_pending_bytes.saturating_add(bytes) > PENDING_BYTES
            })
        {
            self.pending.clear();
            self.history.main_resync = true;
            return;
        }
        self.history.main_pending_bytes += bytes.unwrap();
        self.pending.push((seq, event));
    }
    pub(crate) fn history_event_buffering(&self) -> bool {
        !self.history.replaying(Lane::Main) && (self.opening || self.history.active(Lane::Main))
    }
    pub(crate) fn begin_history_open(&mut self, generation: u64, mut open: ThreadOpenResult) {
        if generation != self.generation {
            return;
        }
        if self.history.main_resync {
            self.reopen();
            return;
        }
        self.opening = true;
        self.snapshot_ready = false;
        self.open_error = None;
        self.has_more = open.has_more;
        self.seq = open.seq;
        self.snapshot_seq = open.seq;
        self.history_before = open.items.iter().map(|item| item.ordinal).min();
        self.product.thread = Some(open.thread);
        self.product.sidebar_dirty = true;
        self.product.replace_options(open.options);
        self.product.commands = open.commands;
        self.invalidate_completions();
        self.product.queue = open.queue;
        self.product.usage = open.usage;
        self.product.tool_loads.clear();
        if self.product.options.is_empty() {
            self.load_options(false);
        }
        self.history.begin(
            Lane::Main,
            generation,
            Kind::Open,
            std::mem::take(&mut open.items),
        );
        if self.timeline.oldest.is_some() {
            let mut staged = timeline::Timeline::default();
            staged
                .projection
                .set_running(crate::work_projection::running(
                    self.product.thread.as_ref(),
                ));
            self.history.lanes[Lane::Main.index()]
                .as_mut()
                .unwrap()
                .staged = Some(staged);
        }
    }
    pub(crate) fn begin_history_earlier(&mut self, generation: u64, page: ThreadItemsResult) {
        if generation != self.generation {
            return;
        }
        self.loading = true;
        self.has_more = page.has_more && !page.items.is_empty();
        if let Some(before) = page.items.iter().map(|item| item.ordinal).min() {
            self.history_before = Some(before);
        }
        self.history
            .begin(Lane::Main, generation, Kind::Earlier, page.items);
    }
    pub(crate) fn start_child_history(&mut self, epoch: u64, kind: Kind, items: Vec<Item>) {
        self.history.begin(Lane::Child, epoch, kind, items);
    }
    pub(crate) fn poll_history(&mut self, waker: Waker) -> Option<Duration> {
        let main = self.timeline.poll_final_messages(&waker);
        let child = self.poll_child_final(&waker);
        let delay = self.poll_history_with_clock(waker, Instant::now);
        if main || child {
            Some(delay.unwrap_or(APPLY_PAUSE).min(APPLY_PAUSE))
        } else {
            delay
        }
    }
    #[cfg(test)]
    pub(crate) fn finish_history_for_test(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.history.lanes.iter().any(Option::is_some) {
            assert!(
                Instant::now() < deadline,
                "history preparation did not complete"
            );
            self.poll_history(Waker::new(|| {}));
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    pub(crate) fn poll_history_with_clock(
        &mut self,
        waker: Waker,
        mut now: impl FnMut() -> Instant,
    ) -> Option<Duration> {
        if self.shutting_down() {
            self.cancel_main_history();
            self.history.cancel(Lane::Child);
            return None;
        }
        if self.history.main_resync {
            self.reopen();
        }
        if !self.history.lanes.iter().any(Option::is_some) {
            return None;
        }
        let started = now();
        if let Some(due) = self.history.due.filter(|due| started < *due) {
            return Some(due - started);
        }
        // Both lanes are idle once each was visited without progress: empty, or waiting for the
        // worker, which wakes the app when it is done.
        let mut idle = 0;
        let mut applied = false;
        let mut spent = false;
        while idle < 2 {
            if applied && now().saturating_duration_since(started) >= APPLY_TIME {
                spent = true;
                break;
            }
            let lane = if self.history.next_lane == 0 {
                Lane::Main
            } else {
                Lane::Child
            };
            self.history.next_lane ^= 1;
            let Some(generation) = self.history.lanes[lane.index()]
                .as_ref()
                .map(|batch| batch.generation)
            else {
                idle += 1;
                continue;
            };
            let current = match lane {
                Lane::Main => generation == self.generation,
                Lane::Child => self.child_history_current(generation),
            };
            if !current {
                self.history.cancel(lane);
                continue;
            }
            match self.history.prepare(lane, &waker) {
                Ok(false) => {
                    idle += 1;
                    continue;
                }
                Err(error) => {
                    let kind = self.history.lanes[lane.index()].as_ref().unwrap().kind;
                    self.history.cancel(lane);
                    match lane {
                        Lane::Main => {
                            self.loading = false;
                            if kind == Kind::Open {
                                self.opening = false;
                                self.open_error = Some(error.clone());
                                self.pending.clear();
                            } else {
                                self.reopen();
                            }
                            self.history.main_pending_bytes = 0;
                            self.status = error;
                        }
                        Lane::Child => self.child_history_failed(kind, error),
                    }
                    continue;
                }
                Ok(true) => {}
            }
            idle = 0;
            applied = true;
            let item = self.history.lanes[lane.index()]
                .as_mut()
                .unwrap()
                .ready
                .as_mut()
                .unwrap()
                .pop_front();
            if let Some(PreparedItem { item, prepared }) = item {
                let batch = self.history.lanes[lane.index()].as_mut().unwrap();
                let replay_seq = batch.replay_seq.take();
                let replay_bytes = std::mem::take(&mut batch.replay_bytes);
                if lane == Lane::Main && replay_seq.is_some() {
                    self.history.main_pending_bytes =
                        self.history.main_pending_bytes.saturating_sub(replay_bytes);
                }
                match lane {
                    Lane::Main => {
                        if let Some(seq) = replay_seq {
                            if seq <= self.seq {
                                continue;
                            }
                            if seq != self.seq + 1 {
                                self.reopen();
                                continue;
                            }
                            self.seq = seq;
                            self.product.raw.dirty = true;
                            if self.pinned.is_none() {
                                self.pinned = self
                                    .bookmarks
                                    .get(&self.selected)
                                    .copied()
                                    .map(|bookmark| (bookmark, 2));
                            }
                        }
                        if matches!(&item.kind, arco_proto::ItemKind::Request(request) if request.resolution.is_some())
                        {
                            self.product
                                .question_drafts
                                .remove(&(self.selected.clone(), item.id.clone()));
                        }
                        let target = self.history.lanes[Lane::Main.index()]
                            .as_mut()
                            .and_then(|batch| batch.staged.as_mut())
                            .unwrap_or(&mut self.timeline);
                        target
                            .projection
                            .set_running(crate::work_projection::running(
                                self.product.thread.as_ref(),
                            ));
                        target.set_history(item, prepared);
                    }
                    Lane::Child => self.child_apply_history_item(replay_seq, item, prepared),
                }
            } else {
                if lane == Lane::Main
                    && let Some(staged) = self.history.lanes[Lane::Main.index()]
                        .as_mut()
                        .and_then(|batch| batch.staged.take())
                {
                    self.timeline = staged;
                }
                if self.history.lanes[lane.index()]
                    .as_ref()
                    .unwrap()
                    .replay
                    .is_empty()
                {
                    let pending = match lane {
                        Lane::Main => std::mem::take(&mut self.pending),
                        Lane::Child => self.take_child_history_events(),
                    };
                    if let Some(batch) = &mut self.history.lanes[lane.index()] {
                        batch.replay.extend(pending);
                    }
                }
                let event = self.history.lanes[lane.index()]
                    .as_mut()
                    .and_then(|batch| batch.replay.pop_front());
                if let Some((seq, event)) = event {
                    let bytes = event_bytes(&event).unwrap_or(PENDING_BYTES);
                    if let ThreadEvent::ItemAdded { item } | ThreadEvent::ItemUpdated { item } =
                        event
                    {
                        let batch = self.history.lanes[lane.index()].as_mut().unwrap();
                        let result = Arc::new(Mutex::new(None));
                        batch.result = result.clone();
                        batch.waiting = Some(Job {
                            items: vec![item],
                            cancelled: batch.cancelled.clone(),
                            result,
                            waker: None,
                        });
                        batch.ready = None;
                        batch.replay_seq = Some(seq);
                        batch.replay_bytes = bytes;
                        continue;
                    }
                    if lane == Lane::Main {
                        self.history.main_pending_bytes =
                            self.history.main_pending_bytes.saturating_sub(bytes);
                    }
                    self.history.replaying = Some(lane);
                    match lane {
                        Lane::Main => self.event(seq, event),
                        Lane::Child => self.replay_child_history_event(seq, event),
                    }
                    self.history.replaying = None;
                } else if let Some(batch) = self.history.lanes[lane.index()].take() {
                    match lane {
                        Lane::Main => {
                            if batch.kind == Kind::Open {
                                self.opening = false;
                                self.snapshot_ready = true;
                                self.resolve_search_jump();
                            } else {
                                self.loading = false;
                            }
                        }
                        Lane::Child => self.child_history_finished(batch.kind),
                    }
                }
            }
        }
        let queued = self
            .history
            .lanes
            .iter()
            .flatten()
            .any(|batch| batch.waiting.is_some());
        if queued || (spent && self.history.lanes.iter().any(Option::is_some)) {
            let due = now() + APPLY_PAUSE;
            self.history.due = Some(due);
            if let Some(backend) = &mut self.backend {
                backend.defer_updates(due);
            }
            Some(APPLY_PAUSE)
        } else {
            self.history.due = None;
            None
        }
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
