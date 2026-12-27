//! Mermaid diagrams in settled answers. Each diagram is laid out and drawn on one background
//! thread: the layout takes about a millisecond and its size comes back first, so the answer can
//! keep the diagram's room; drawing its text takes longer. The UI thread only looks up finished
//! bitmaps. A diagram is drawn at the size it is shown, so that scrolling it into view copies its
//! pixels instead of averaging a larger bitmap down each time. Only the rows on screen ask for a
//! diagram, and the bitmaps drawn longest ago go first once the cache passes its budget.

use cpui::{Bitmap, Ui, Waker};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{
        Arc, OnceLock, Weak,
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    },
    time::{Duration, Instant},
};

/// A longer fence stays code: layout time grows with the graph, and the thread is shared.
pub(crate) const MAX_SOURCE: usize = 16 * 1024;
/// Bitmaps kept for diagrams that went off screen. One wide diagram at 150% is a few megabytes.
const BUDGET: usize = 24 * 1024 * 1024;
const ENTRIES: usize = 48;
/// The most pixels one diagram is drawn with; a larger one is drawn at a lower scale.
const MAX_PIXELS: f32 = 4. * 1024. * 1024.;
const MAX_SIDE: f32 = 8192.;
/// Jobs waiting for the thread besides the one it is drawing.
const QUEUED: usize = 2;
/// A queued diagram no row has asked for this long has scrolled away; dropping it lets the
/// thread skip it.
const UNSEEN: Duration = Duration::from_millis(250);
const RETRY: Duration = Duration::from_millis(60);
/// Widths a diagram is fitted to, in device pixels, so resizing the window redraws it only at
/// these steps.
const WIDTH_STEP: f32 = 32.;

/// What a row draws for a diagram.
pub(crate) enum Shown {
    /// Not drawn yet. `size` is the logical size it will be shown at, once laid out; `retry` asks
    /// for another frame because the thread was busy.
    Pending {
        size: Option<(f32, f32)>,
        retry: bool,
    },
    /// The bitmap and the logical size that shows it pixel for pixel. A bitmap drawn for another
    /// width stands in while the diagram is drawn again, and may be wider than the room.
    Ready {
        bitmap: Bitmap,
        width: f32,
        height: f32,
    },
    /// The source is not a diagram this renderer can draw; the row shows it as code.
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Style {
    dark: bool,
    /// Device pixels per logical pixel, in hundredths.
    scale: u32,
    /// The widest the diagram may be drawn, in device pixels.
    width: u32,
}

impl Style {
    fn scale(self) -> f32 {
        self.scale as f32 / 100.
    }
    fn logical(self, bitmap: &Bitmap) -> (f32, f32) {
        let (w, h) = bitmap.size();
        (w as f32 / self.scale(), h as f32 / self.scale())
    }
}

enum Reply {
    Size(f32, f32),
    Done(Option<Bitmap>),
}

enum State {
    Queued {
        replies: Receiver<Reply>,
        size: Option<(f32, f32)>,
        /// Only a sole viewer can cancel this job on resize. Shared jobs expire when unseen.
        owner: Option<u64>,
        /// Dropping the entry drops this, which tells the thread to skip a job not started.
        _alive: Arc<()>,
    },
    Ready(Bitmap),
    Failed,
}

struct Entry {
    style: Style,
    state: State,
    used: u64,
    seen: Instant,
}

impl Entry {
    fn bytes(&self) -> usize {
        match &self.state {
            State::Ready(bitmap) => {
                let (w, h) = bitmap.size();
                w as usize * h as usize * 4
            }
            _ => 0,
        }
    }
}

#[derive(Default)]
struct Cache {
    /// Entries by source, so a lookup allocates nothing.
    entries: HashMap<Arc<str>, Vec<Entry>>,
    clock: u64,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

/// The diagram for `source` in the window's current theme and scale, at most `room` logical
/// pixels wide.
pub(crate) fn get(ui: &mut Ui<'_>, source: &str, room: f32) -> Shown {
    let background = ui.theme().background;
    let luminance = 0.2126 * background.r + 0.7152 * background.g + 0.0722 * background.b;
    let scale = ((ui.scale_factor() * ui.zoom()).clamp(0.5, 4.) * 100.).round() as u32;
    let device = room.max(0.) * scale as f32 / 100.;
    let style = Style {
        dark: luminance < 0.5,
        scale,
        width: ((device / WIDTH_STEP).floor() * WIDTH_STEP).max(WIDTH_STEP) as u32,
    };
    CACHE.with_borrow_mut(|cache| {
        // The first lookup gives this row an identity independent of the source and pane width.
        let row = ui.local("diagram-row", || cache.clock);
        let shown = cache.get(source, style, row, || ui.waker());
        if let Shown::Pending { retry: true, .. } = shown {
            ui.request_repaint_after(RETRY);
        }
        cache.or_previous(source, style, shown)
    })
}

impl Cache {
    fn get(
        &mut self,
        source: &str,
        style: Style,
        row: u64,
        waker: impl FnOnce() -> Waker,
    ) -> Shown {
        self.clock += 1;
        let now = Instant::now();
        if let Some(entry) = self
            .entries
            .get_mut(source)
            .and_then(|entries| entries.iter_mut().find(|entry| entry.style == style))
        {
            entry.used = self.clock;
            entry.seen = now;
            let State::Queued { owner, .. } = &mut entry.state else {
                return entry.shown();
            };
            if *owner != Some(row) {
                *owner = None;
            }
            let shown = entry.poll();
            if matches!(shown, Shown::Ready { .. }) {
                self.prune();
            }
            return shown;
        }
        self.forget_unseen(now);
        let alive = Arc::new(());
        let (sender, replies) = mpsc::sync_channel(2);
        let source = Arc::<str>::from(source);
        let job = Job {
            source: source.clone(),
            style,
            alive: Arc::downgrade(&alive),
            replies: sender,
            waker: waker(),
        };
        match submit(job) {
            Ok(()) => {}
            Err(Rejected::Busy) => {
                return Shown::Pending {
                    size: None,
                    retry: true,
                };
            }
            Err(Rejected::Stopped) => return Shown::Failed,
        }
        let entries = self.entries.entry(source).or_default();
        entries.retain(
            |entry| !matches!(entry.state, State::Queued { owner: Some(id), .. } if id == row),
        );
        entries.push(Entry {
            style,
            state: State::Queued {
                replies,
                size: None,
                owner: Some(row),
                _alive: alive,
            },
            used: self.clock,
            seen: now,
        });
        self.prune();
        Shown::Pending {
            size: None,
            retry: false,
        }
    }

    /// While a diagram is drawn for a new width, the one drawn for another width in the same theme
    /// and scale stands in, so resizing the window does not blank it.
    fn or_previous(&self, source: &str, style: Style, shown: Shown) -> Shown {
        if !matches!(shown, Shown::Pending { .. }) {
            return shown;
        }
        let previous = self.entries.get(source).and_then(|entries| {
            entries.iter().find_map(|entry| match &entry.state {
                State::Ready(bitmap)
                    if entry.style.dark == style.dark && entry.style.scale == style.scale =>
                {
                    Some((bitmap, entry.style))
                }
                _ => None,
            })
        });
        match previous {
            Some((bitmap, drawn)) => {
                let (width, height) = drawn.logical(bitmap);
                Shown::Ready {
                    bitmap: bitmap.clone(),
                    width,
                    height,
                }
            }
            None => shown,
        }
    }

    /// Drops queued diagrams that no row asked for lately, so the ones on screen go next.
    fn forget_unseen(&mut self, now: Instant) {
        for entries in self.entries.values_mut() {
            entries.retain(|entry| {
                !matches!(entry.state, State::Queued { .. })
                    || now.duration_since(entry.seen) < UNSEEN
            });
        }
        self.entries.retain(|_, entries| !entries.is_empty());
    }

    /// Keeps the cache within its budget by dropping the diagram used longest ago, but never the
    /// one just used.
    fn prune(&mut self) {
        loop {
            let (count, bytes) = self
                .entries
                .values()
                .flatten()
                .fold((0, 0), |(n, b), e| (n + 1, b + e.bytes()));
            if count <= ENTRIES && bytes <= BUDGET {
                return;
            }
            let oldest = self
                .entries
                .iter()
                .flat_map(|(source, entries)| {
                    entries
                        .iter()
                        .map(move |entry| (entry.used, source, entry.style))
                })
                .filter(|(used, ..)| *used != self.clock)
                .min_by_key(|(used, ..)| *used)
                .map(|(_, source, style)| (source.clone(), style));
            let Some((source, style)) = oldest else {
                return;
            };
            if let Some(entries) = self.entries.get_mut(&source) {
                entries.retain(|entry| entry.style != style);
                if entries.is_empty() {
                    self.entries.remove(&source);
                }
            }
        }
    }

    #[cfg(test)]
    fn bytes(&self) -> usize {
        self.entries.values().flatten().map(Entry::bytes).sum()
    }
}

impl Entry {
    fn poll(&mut self) -> Shown {
        let next = match &mut self.state {
            State::Queued { replies, size, .. } => loop {
                match replies.try_recv() {
                    Ok(Reply::Size(width, height)) => *size = Some((width, height)),
                    Ok(Reply::Done(Some(bitmap))) => break State::Ready(bitmap),
                    Ok(Reply::Done(None)) | Err(TryRecvError::Disconnected) => break State::Failed,
                    Err(TryRecvError::Empty) => {
                        return Shown::Pending {
                            size: *size,
                            retry: false,
                        };
                    }
                }
            },
            _ => return self.shown(),
        };
        self.state = next;
        self.shown()
    }

    fn shown(&self) -> Shown {
        match &self.state {
            State::Ready(bitmap) => {
                let (width, height) = self.style.logical(bitmap);
                Shown::Ready {
                    bitmap: bitmap.clone(),
                    width,
                    height,
                }
            }
            State::Failed => Shown::Failed,
            State::Queued { size, .. } => Shown::Pending {
                size: *size,
                retry: false,
            },
        }
    }
}

struct Job {
    source: Arc<str>,
    style: Style,
    alive: Weak<()>,
    replies: SyncSender<Reply>,
    waker: Waker,
}

enum Rejected {
    Busy,
    Stopped,
}

fn submit(job: Job) -> Result<(), Rejected> {
    static THREAD: OnceLock<Option<SyncSender<Job>>> = OnceLock::new();
    let sender = THREAD.get_or_init(|| {
        let (sender, jobs) = mpsc::sync_channel::<Job>(QUEUED);
        std::thread::Builder::new()
            .name("arco-diagram".into())
            .spawn(move || work(jobs))
            .ok()
            .map(|_| sender)
    });
    let Some(sender) = sender else {
        return Err(Rejected::Stopped);
    };
    match sender.try_send(job) {
        Ok(()) => Ok(()),
        Err(TrySendError::Full(_)) => Err(Rejected::Busy),
        Err(TrySendError::Disconnected(_)) => Err(Rejected::Stopped),
    }
}

fn work(jobs: Receiver<Job>) {
    let mut fonts = None;
    while let Ok(job) = jobs.recv() {
        if job.alive.strong_count() == 0 {
            continue;
        }
        let bitmap =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw(&job, &mut fonts)))
                .ok()
                .flatten();
        if job.replies.try_send(Reply::Done(bitmap)).is_ok() {
            job.waker.wake();
        }
    }
}

fn draw(job: &Job, fonts: &mut Option<Arc<resvg::usvg::fontdb::Database>>) -> Option<Bitmap> {
    let mut theme = if job.style.dark {
        mermaid_svg::Theme::dark()
    } else {
        mermaid_svg::Theme::default_theme()
    };
    // A fixed size, not the responsive 100% width, which has no box to resolve against here.
    theme.responsive = false;
    let svg = mermaid_svg::render_with(&job.source, &theme).ok()?;
    let options = resvg::usvg::Options {
        fontdb: fonts.get_or_insert_with(load_fonts).clone(),
        ..Default::default()
    };
    let tree = resvg::usvg::Tree::from_str(&svg, &options).ok()?;
    let (width, height) = (tree.size().width(), tree.size().height());
    if !(width >= 1. && height >= 1.) {
        return None;
    }
    // Device pixels per SVG pixel: the window's scale, less for a diagram wider than the answer
    // or one too large to keep.
    let scale = job.style.scale();
    let fit = scale
        .min(job.style.width as f32 / width)
        .min((MAX_PIXELS / (width * height)).sqrt())
        .min(MAX_SIDE / width)
        .min(MAX_SIDE / height);
    let (w, h) = (
        (width * fit).floor().max(1.) as u32,
        (height * fit).floor().max(1.) as u32,
    );
    job.replies
        .try_send(Reply::Size(w as f32 / scale, h as f32 / scale))
        .ok()?;
    job.waker.wake();
    if job.alive.strong_count() == 0 {
        return None;
    }
    let mut pixels = resvg::tiny_skia::Pixmap::new(w, h)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(w as f32 / width, h as f32 / height),
        &mut pixels.as_mut(),
    );
    Bitmap::from_rgba(w, h, crate::assets::straight_rgba(pixels))
}

/// Text in diagrams uses the interface's Latin and Chinese faces. Loading these few files takes
/// milliseconds; scanning every installed font took 1.7 seconds on the reference machine.
fn load_fonts() -> Arc<resvg::usvg::fontdb::Database> {
    let mut fonts = resvg::usvg::fontdb::Database::new();
    if let Some(root) = std::env::var_os("WINDIR") {
        let folder = std::path::Path::new(&root).join("Fonts");
        for name in [
            "segoeui.ttf",
            "segoeuib.ttf",
            "msyh.ttc",
            "msyhbd.ttc",
            "seguisym.ttf",
        ] {
            let _ = fonts.load_font_file(folder.join(name));
        }
    }
    if fonts.is_empty() {
        fonts.load_system_fonts();
    } else {
        fonts.set_sans_serif_family("Segoe UI");
    }
    Arc::new(fonts)
}

/// Diagrams on screen still being laid out or drawn, and the bytes of the drawn ones, for
/// measurements.
#[cfg(test)]
pub(crate) fn census() -> (usize, usize) {
    CACHE.with(|cache| {
        let cache = cache.borrow();
        let pending = cache
            .entries
            .values()
            .flatten()
            .filter(|entry| {
                matches!(entry.state, State::Queued { .. }) && entry.seen.elapsed() < UNSEEN
            })
            .count();
        (pending, cache.bytes())
    })
}

#[cfg(test)]
#[path = "diagrams/tests.rs"]
mod tests;
