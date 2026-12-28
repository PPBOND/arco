use crate::document::Run;
use cpui::{Font, FontKind, Ui};
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

/// How many rows the worker hands over at once.
const BATCH: usize = 64;
/// Files up to this many rows are highlighted on open.
const EAGER_ROWS: usize = 200;
/// Keep the number of spans drawn for a single long row bounded.
const INLINE_BYTES: usize = 512;
/// Skip the grammar entirely for minified lines, even on the worker.
const MAX_PARSE_BYTES: usize = 4096;
/// The most batches one frame takes, 32,768 rows. Taking one moves its pointer, not its rows.
const FRAME_BATCHES: usize = 512;
/// How long one frame colors rows that the worker has not read yet.
const GUESS_TIME: Duration = Duration::from_millis(4);
/// When to look again for a free worker.
const RETRY: Duration = Duration::from_millis(50);

fn source_render_limit(rows: usize) -> usize {
    if rows <= EAGER_ROWS {
        MAX_PARSE_BYTES
    } else {
        INLINE_BYTES
    }
}

type FontMetrics = (String, u32, u64);

/// Only the maximum and its font travel with a cached patch, never the row caches.
pub(crate) struct DiffWidth {
    metrics: FontMetrics,
    width: f32,
}

#[derive(Default)]
pub(crate) struct CodeView {
    pub(crate) source: SourceRuns,
    diff: HashMap<String, Vec<Run>>,
    widths: HashMap<String, f32>,
    metrics: Option<FontMetrics>,
    pub(crate) width: f32,
    source_measured: bool,
    diff_measured: bool,
    inserted: Vec<String>,
    #[cfg(test)]
    pub(crate) measured_bytes: usize,
}
impl CodeView {
    pub(crate) fn source(&mut self, text: &str, language: &str) {
        *self = Self::default();
        // The source list can draw plain text directly from the original lines.
        if language.is_empty() {
            return;
        }
        let mut count = 0;
        let mut shortest = usize::MAX;
        for line in text.lines() {
            count += 1;
            if !line.is_empty() {
                shortest = shortest.min(line.len());
            }
        }
        // No row can show colors, so there is no parser state to carry forward.
        if shortest > source_render_limit(count) {
            return;
        }
        if count <= EAGER_ROWS {
            let mut syntax = crate::syntax::Code::new(language);
            self.source = SourceRuns {
                language: language.into(),
                rows: text
                    .split_inclusive('\n')
                    .map(|raw| Some(source_line(&mut syntax, raw, MAX_PARSE_BYTES)))
                    .collect(),
                ..Default::default()
            };
            return;
        }
        // Long files draw lines that are not ready yet highlighted on their own, and with cores
        // to spare a worker reads the whole file in order and replaces them. The first frame
        // starts it, as only a frame knows how to wake the window.
        self.source = SourceRuns {
            language: language.into(),
            rows: std::iter::repeat_with(|| None).take(count).collect(),
            reader: if crate::workspace::spare_cores() {
                Reader::Waiting(Arc::new(Progress::new(text)))
            } else {
                Reader::Idle
            },
            ..Default::default()
        };
    }
    pub(crate) fn line(&mut self, text: &str, language: &str) -> &[Run] {
        if !self.diff.contains_key(text) {
            if self.diff.len() >= 512 {
                self.diff.clear();
            }
            self.diff.insert(text.into(), highlight(text, language));
        }
        &self.diff[text]
    }
    fn use_font(&mut self, ui: &Ui<'_>, family: &str, size: f32) {
        let revision = ui.font_system().revision();
        let bits = size.to_bits();
        if self
            .metrics
            .as_ref()
            .is_some_and(|(name, scale, rev)| name == family && *scale == bits && *rev == revision)
        {
            return;
        }
        self.metrics = Some((family.into(), bits, revision));
        self.widths.clear();
        self.width = 0.;
        self.source_measured = false;
        self.diff_measured = false;
    }
    pub(crate) fn measure_at(
        &mut self,
        ui: &Ui<'_>,
        family: &str,
        texts: impl IntoIterator<Item = impl AsRef<str>>,
        size: f32,
    ) {
        self.use_font(ui, family, size);
        self.measure(ui, size, texts);
    }
    fn measure(
        &mut self,
        ui: &Ui<'_>,
        size: f32,
        texts: impl IntoIterator<Item = impl AsRef<str>>,
    ) {
        for text in texts {
            let text = text.as_ref();
            #[cfg(test)]
            {
                self.measured_bytes += text.len();
            }
            let width = if let Some(width) = self.widths.get(text) {
                *width
            } else {
                if self.widths.len() >= 512 {
                    self.widths.clear();
                }
                let width = ui
                    .font_system()
                    .measure(Font::new(FontKind::Mono, size), text)
                    .ceil();
                self.widths.insert(text.into(), width);
                width
            };
            self.width = self.width.max(width);
        }
    }
    pub(crate) fn measure_source(&mut self, ui: &Ui<'_>, family: &str, lines: &[String]) {
        let size = ui.theme().text_size(12.);
        self.use_font(ui, family, size);
        if !self.source_measured {
            self.measure(ui, size, widest(lines.iter().map(String::as_str)));
            self.source_measured = true;
        }
    }
    pub(crate) fn measure_diff(
        &mut self,
        ui: &Ui<'_>,
        family: &str,
        rows: &[arco_proto::rpc::GitReviewRow],
    ) {
        let size = ui.theme().text_size(12.);
        self.use_font(ui, family, size);
        if !self.diff_measured {
            self.measure(ui, size, widest(rows.iter().map(|row| row.text.as_str())));
            self.diff_measured = true;
            self.inserted.clear();
        } else if !self.inserted.is_empty() {
            let inserted = std::mem::take(&mut self.inserted);
            self.measure(ui, size, &inserted);
        }
    }
    pub(crate) fn inserted(&mut self, rows: &[arco_proto::rpc::GitReviewRow]) {
        // The first unwrapped frame measures all rows, including this context.
        if self.diff_measured {
            let candidates = widest(rows.iter().map(|row| row.text.as_str()));
            self.inserted.extend(candidates.map(str::to_owned));
        }
    }
    pub(crate) fn take_diff_width(&mut self) -> Option<DiffWidth> {
        if !self.diff_measured || !self.inserted.is_empty() {
            return None;
        }
        Some(DiffWidth {
            metrics: self.metrics.take()?,
            width: self.width,
        })
    }
    pub(crate) fn restore_diff_width(&mut self, saved: DiffWidth) {
        self.metrics = Some(saved.metrics);
        self.width = saved.width;
        self.diff_measured = true;
    }
}
/// Consecutive rows of a file. Every batch but the last has `BATCH` of them.
type Batch = Vec<Vec<Run>>;

/// Highlights a whole file, with one parser so that comments and strings carry across lines.
/// `take` returns whether to go on.
fn read_in_order(progress: &Progress, language: &str, mut take: impl FnMut(Batch) -> bool) {
    if progress.paused.load(Ordering::Acquire) {
        return;
    }
    let saved = progress.resume.lock().unwrap().take();
    let Cursor {
        mut offset,
        mut syntax,
        mut batch,
    } = match saved {
        Some(saved) => *saved,
        // A failed worker may have sent a prefix without saving its parser. Never replay it.
        None if progress.read.load(Ordering::Acquire) != 0 => return,
        None => Cursor {
            offset: 0,
            syntax: crate::syntax::Code::unbounded(language),
            batch: Vec::with_capacity(BATCH),
        },
    };
    for raw in progress.text[offset..].split_inclusive('\n') {
        // Yield the CPU on a file switch. Keep partial batches private until EOF so row
        // indices still map directly to a batch and offset.
        if progress.paused.load(Ordering::Acquire) {
            *progress.resume.lock().unwrap() = Some(Box::new(Cursor {
                offset,
                syntax,
                batch,
            }));
            return;
        }
        offset += raw.len();
        batch.push(source_line(&mut syntax, raw, INLINE_BYTES));
        if batch.len() == BATCH {
            if !take(std::mem::take(&mut batch)) {
                return;
            }
            batch.reserve(BATCH);
        }
    }
    if !batch.is_empty() {
        take(batch);
    }
}

struct Cursor {
    offset: usize,
    syntax: crate::syntax::Code,
    batch: Batch,
}

/// What the worker and the window tell each other, besides the batches.
///
/// The worker writes `read` and then looks at `wanted`; the window writes `wanted` and then looks
/// at `read`. All of it is `SeqCst`, so one of them always notices a row that is on screen and read.
struct Progress {
    text: Box<str>,
    paused: AtomicBool,
    // Only successive workers touch this state. The UI never waits for a parser.
    resume: Mutex<Option<Box<Cursor>>>,
    /// How many rows the worker has sent.
    read: AtomicUsize,
    /// The first row on screen that the window has no batch for, or `usize::MAX`.
    wanted: AtomicUsize,
}
impl Progress {
    fn new(text: &str) -> Self {
        Self {
            text: text.into(),
            paused: AtomicBool::new(false),
            resume: Mutex::new(None),
            read: AtomicUsize::new(0),
            wanted: AtomicUsize::new(usize::MAX),
        }
    }
}

/// The worker's side: sends the file batch by batch, and wakes the window only when it has read a
/// row that is on screen. The rest waits for the frame that needs it.
fn deliver(language: &str, send: &mpsc::Sender<Batch>, progress: &Progress, waker: &cpui::Waker) {
    let mut read = progress.read.load(Ordering::Acquire);
    read_in_order(progress, language, |batch| {
        read += batch.len();
        // A dropped receiver means another file replaced this one.
        if send.send(batch).is_err() {
            return false;
        }
        progress.read.store(read, Ordering::SeqCst);
        if progress.wanted.load(Ordering::SeqCst) < read
            && progress.wanted.swap(usize::MAX, Ordering::SeqCst) != usize::MAX
        {
            waker.wake();
        }
        true
    });
}

/// Who reads a long file in order.
#[derive(Default)]
enum Reader {
    /// Nobody, or a worker that is done.
    #[default]
    Idle,
    /// A new or paused file, until a frame finds a worker for it.
    Waiting(Arc<Progress>),
    Running(mpsc::Receiver<Batch>, Arc<Progress>),
}

/// The colored rows of a file. Each layout pass calls `begin_frame`, `get` for the rows it draws, and
/// `end_frame`.
#[derive(Default)]
pub(crate) struct SourceRuns {
    language: String,
    /// The rows of a short file, and those of a long one that were drawn before the worker read
    /// them. These are highlighted on their own.
    rows: Vec<Option<Vec<Run>>>,
    /// What the worker has read, from the first row on.
    read: Vec<Batch>,
    reader: Reader,
    frame: Option<Duration>,
    /// The first row of this pass that is not in `read`.
    unread: Option<usize>,
    /// When this frame stops coloring rows on its own.
    guess_until: Option<Instant>,
    /// A visible row still needs its first highlighting pass.
    deferred: bool,
    #[cfg(test)]
    pub(crate) on_demand: usize,
    #[cfg(test)]
    pub(crate) on_demand_time: Duration,
}
impl SourceRuns {
    pub(crate) fn pause(&self) {
        if let Reader::Running(_, progress) = &self.reader {
            progress.wanted.store(usize::MAX, Ordering::SeqCst);
            progress.paused.store(true, Ordering::Release);
        }
    }

    /// A completed worker can still have batches in the channel when the user leaves the file.
    #[cfg(test)]
    pub(crate) fn settled(&self) -> bool {
        match &self.reader {
            Reader::Idle => true,
            Reader::Waiting(_) => false,
            Reader::Running(_, progress) => {
                progress.read.load(Ordering::Acquire) == self.rows.len()
            }
        }
    }

    pub(crate) fn begin_frame(&mut self, frame: Duration, waker: impl FnOnce() -> cpui::Waker) {
        // Layout can change the visible rows without advancing the frame clock.
        self.unread = None;
        self.deferred = false;
        if self.frame.replace(frame) == Some(frame) {
            return;
        }
        self.guess_until = None;
        self.collect_ready();
        self.start(waker);
    }

    fn collect_ready(&mut self) {
        let Reader::Running(ready, progress) = &self.reader else {
            return;
        };
        for _ in 0..FRAME_BATCHES {
            match ready.try_recv() {
                Ok(batch) => self.read.push(batch),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    // Disconnection means every earlier batch and the parser state are ready.
                    self.reader = if progress.paused.load(Ordering::Acquire)
                        && progress.read.load(Ordering::Acquire) < self.rows.len()
                    {
                        Reader::Waiting(progress.clone())
                    } else {
                        Reader::Idle
                    };
                    break;
                }
            }
        }
    }
    fn start(&mut self, waker: impl FnOnce() -> cpui::Waker) {
        let Reader::Waiting(progress) = &self.reader else {
            return;
        };
        let (send, ready) = mpsc::channel();
        progress.paused.store(false, Ordering::Release);
        let language = self.language.clone();
        let (shared, waker) = (Arc::downgrade(progress), waker());
        let work = move || {
            if let Some(shared) = shared.upgrade() {
                deliver(&language, &send, &shared, &waker);
            }
        };
        // A busy pool takes no work. A later frame asks again then.
        if crate::history_load::background(work).is_ok() {
            self.reader = Reader::Running(ready, progress.clone());
        }
    }
    /// The runs of row `i`, or `None` to draw the original line without highlighting.
    pub(crate) fn get(&mut self, i: usize, text: &str) -> Option<&[Run]> {
        if text.len() > source_render_limit(self.rows.len()) {
            return None;
        }
        let row = self.rows.get_mut(i)?;
        if text.is_empty() {
            return Some(&[]);
        }
        let (batch, at) = (i / BATCH, i % BATCH);
        if self.read.get(batch).is_some_and(|rows| at < rows.len()) {
            // The row was drawn on its own before, without what the lines above it opened.
            *row = None;
            return Some(&self.read[batch][at]);
        }
        self.unread = Some(self.unread.map_or(i, |first| first.min(i)));
        if row.is_none() {
            // The first row always gets its colors, so every frame gets further.
            let now = Instant::now();
            let until = *self.guess_until.get_or_insert(now + GUESS_TIME);
            if now >= until {
                self.deferred = true;
                return None;
            }
            *row = Some(highlight(text, &self.language));
            #[cfg(test)]
            {
                self.on_demand += 1;
                self.on_demand_time += now.elapsed();
            }
        }
        row.as_deref()
    }
    /// When the rows of this frame need another one. The worker wakes the window by itself when it
    /// reads one of them later.
    pub(crate) fn end_frame(&self) -> Option<Duration> {
        let unread = self.unread.unwrap_or(usize::MAX);
        let next = match &self.reader {
            Reader::Idle => None,
            Reader::Waiting(_) => self.unread.map(|_| RETRY),
            Reader::Running(_, progress) if progress.paused.load(Ordering::Acquire) => {
                self.unread.map(|_| RETRY)
            }
            Reader::Running(_, progress) => {
                progress.wanted.store(unread, Ordering::SeqCst);
                (progress.read.load(Ordering::SeqCst) > unread).then_some(Duration::ZERO)
            }
        };
        if self.deferred {
            Some(Duration::ZERO)
        } else {
            next
        }
    }
    /// The color of the start of row `i`, once the worker has read it.
    #[cfg(all(test, windows))]
    pub(crate) fn read_role(&self, i: usize) -> Option<u8> {
        self.read.get(i / BATCH)?.get(i % BATCH)?.first()?.role
    }
    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        self.rows.clear();
        self.read.clear();
        self.reader = Reader::Idle;
    }
    /// Milliseconds per line to highlight `lines` one after another on this thread.
    #[cfg(test)]
    pub(crate) fn bulk_ms_per_line(lines: &[String], language: &str) -> f64 {
        let start = std::time::Instant::now();
        for line in lines {
            std::hint::black_box(highlight(line, language));
        }
        start.elapsed().as_secs_f64() * 1000. / lines.len().max(1) as f64
    }
    /// Waits for the background worker, if any, to finish. One that has not started runs here.
    #[cfg(test)]
    pub(crate) fn finish(&mut self) {
        let pending = match std::mem::take(&mut self.reader) {
            Reader::Idle => None,
            Reader::Waiting(progress) => Some(progress),
            Reader::Running(ready, progress) => {
                self.read.extend(ready.iter());
                (progress.read.load(Ordering::Acquire) < self.rows.len()).then_some(progress)
            }
        };
        if let Some(progress) = pending {
            progress.paused.store(false, Ordering::Release);
            read_in_order(&progress, &self.language, |batch| {
                self.read.push(batch);
                true
            });
        }
        for (row, runs) in self.rows.iter_mut().zip(self.read.drain(..).flatten()) {
            *row = Some(runs);
        }
    }
    /// Highlights every row not drawn yet, so a later scroll measures drawing alone.
    #[cfg(test)]
    pub(crate) fn highlight_all(&mut self, lines: &[String]) {
        self.finish();
        for (row, line) in self.rows.iter_mut().zip(lines) {
            row.get_or_insert_with(|| highlight(line, &self.language));
        }
    }
}
// Printable ASCII in a monospace font widens with its length, so the longest
// such line stands for all of them; other lines are measured one by one.
fn widest<'a>(mut texts: impl Iterator<Item = &'a str>) -> impl Iterator<Item = &'a str> {
    let mut longest: Option<&str> = None;
    std::iter::from_fn(move || {
        for text in texts.by_ref() {
            if !text.bytes().all(|b| (0x20..0x7f).contains(&b)) {
                return Some(text);
            }
            if longest.is_none_or(|l| text.len() > l.len()) {
                longest = Some(text);
            }
        }
        longest.take()
    })
}
fn highlight(text: &str, language: &str) -> Vec<Run> {
    if text.len() > INLINE_BYTES {
        return plain(text);
    }
    let mut syntax = crate::syntax::Code::new(language);
    syntax.last_line(&format!("{text}\n"))
}
fn plain(text: &str) -> Vec<Run> {
    vec![Run {
        text: text.into(),
        ..Default::default()
    }]
}
fn source_line(syntax: &mut crate::syntax::Code, raw: &str, render_limit: usize) -> Vec<Run> {
    let text = raw
        .strip_suffix('\n')
        .map_or(raw, |s| s.strip_suffix('\r').unwrap_or(s));
    if text.len() > MAX_PARSE_BYTES {
        // Keep the row index. SourceRuns::get draws the original without copying it here.
        return Vec::new();
    }
    // The grammar expects one LF. Borrow lines that already have it.
    let normalized;
    let input = if raw.len() == text.len() + 1 {
        raw
    } else {
        normalized = format!("{text}\n");
        &normalized
    };
    if text.is_empty() || text.len() > render_limit {
        // Keep the parser in sync even when the view draws the original line.
        syntax.advance_line(input);
        return Vec::new();
    }
    syntax.last_line(input)
}
pub(crate) fn paint(ui: &mut Ui<'_>, runs: &[Run], width: cpui::Sizing) -> cpui::Response {
    paint_inner(ui, runs, None, 20., width)
}
pub(crate) fn paint_at(ui: &mut Ui<'_>, runs: &[Run], size: f32, line_height: f32) {
    paint_inner(ui, runs, Some(size), line_height, cpui::Sizing::FILL);
}
fn paint_inner(
    ui: &mut Ui<'_>,
    runs: &[Run],
    size: Option<f32>,
    line_height: f32,
    width: cpui::Sizing,
) -> cpui::Response {
    let theme = ui.theme();
    let dark = theme.is_dark();
    let paragraph = ui
        .rich_text::<()>(|rich| {
            for run in runs {
                let mut span = rich.text(&run.text);
                if run.italic {
                    span = span.italic();
                }
                if let Some(role) = run.role.and_then(|role| crate::syntax::color(role, dark)) {
                    span.text_color(role);
                }
            }
            if runs.is_empty() {
                rich.text(" ");
            }
        })
        .w(width)
        .font(FontKind::Mono)
        .line_height(line_height)
        .selectable();
    let response = if let Some(size) = size {
        paragraph.text_size(size).response()
    } else {
        paragraph.text_sm().response()
    };
    crate::rich_text::note_text(response);
    response
}

pub(crate) fn theme(ui: &Ui<'_>) -> cpui::Theme {
    let original = ui.theme();
    let mut theme = original;
    theme.control_height_sm = 20. * original.text_scale;
    theme.font_size_sm = original.text_size(12.);
    theme
}

/// CPUI reserves the 10 px vertical bar and a 2 px inset on each side.
pub(crate) const PREVIEW_GUTTER: f32 = 14.;

/// Web's `.file-preview-scrollbar`: shown whenever the content overflows, 10 px down the side and
/// 6 px along the bottom, in the theme's scrollbar colors. Like Web's, it keeps its own strip so
/// that it never covers text.
pub(crate) fn preview_list<'u, 'a>(ui: &'u mut Ui<'a>, count: usize) -> cpui::List<'u, 'a> {
    let palette = crate::assets::current_palette();
    // CPUI can shift an opaque viewport. Never composite a translucent theme twice.
    let background = ui.theme().background;
    let mut style = cpui::Style::column().fill();
    if background.a >= 1. {
        style = style.bg(background);
    }
    ui.list(count)
        .style(style)
        .scrollbar(cpui::Scrollbar::Auto)
        .scrollbar_gutter()
        .scrollbar_thumb(cpui::ScrollbarThumb {
            width: 10.,
            height: 6.,
            radius: 3.,
            color: crate::assets::color(&palette["scrollbarThumb"]),
            hover: crate::assets::color(&palette["scrollbarThumbHover"]),
        })
}

pub(crate) fn copy<'a>(
    lines: impl IntoIterator<Item = &'a str>,
    range: cpui::SelectionRange,
) -> String {
    let mut out = String::new();
    for (index, line) in lines
        .into_iter()
        .enumerate()
        .skip(range.start.order[0] as usize)
        .take((range.end.order[0].saturating_sub(range.start.order[0]) + 1) as usize)
    {
        let bound = |byte: usize| {
            let mut byte = byte.min(line.len());
            while !line.is_char_boundary(byte) {
                byte -= 1;
            }
            byte
        };
        let start = if index as u64 == range.start.order[0] {
            bound(range.start.byte)
        } else {
            0
        };
        let end = if index as u64 == range.end.order[0] {
            bound(range.end.byte)
        } else {
            line.len()
        };
        if index as u64 > range.start.order[0] {
            out.push('\n');
        }
        out.push_str(&line[start.min(end)..end]);
    }
    out
}

// Preserve whole-line shaping for scripts with joining or bidi reordering.
pub(crate) fn independent_pieces(text: &str) -> bool {
    text.chars().all(|c| {
        c.is_ascii()
            || matches!(c,
        '\u{2e80}'..='\u{a4cf}' | '\u{ac00}'..='\u{d7af}' |
        '\u{f900}'..='\u{faff}' | '\u{fe10}'..='\u{fe4f}' |
        '\u{ff00}'..='\u{ffef}' | '\u{20000}'..='\u{323af}')
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn context_width_updates_measure_only_inserted_text_and_font_changes_rescan_once() {
        struct Page {
            code: CodeView,
            rows: Vec<arco_proto::rpc::GitReviewRow>,
        }
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.code.measure_diff(ui, "", &self.rows);
            }
        }
        let row = |text| arco_proto::rpc::GitReviewRow {
            kind: arco_proto::rpc::GitReviewRowKind::Context,
            old_line: None,
            new_line: None,
            text,
        };
        let mut code = CodeView::default();
        code.inserted(&[row("initial".into())]);
        assert!(code.inserted.is_empty());
        let mut d = crate::test_driver::Driver::new(Page {
            code,
            rows: vec![row("initial".into())],
        });
        let mut expected = "initial".len();
        for page in 0..20 {
            let text = format!("new context {page}");
            expected += text.len();
            d.app.rows.insert(0, row("short".into()));
            d.app.rows.insert(0, row(text));
            d.app.code.inserted(&d.app.rows[..2]);
            assert_eq!(d.app.code.inserted.len(), 1);
            d.frame();
            d.frame();
            assert_eq!(d.app.code.measured_bytes, expected);
        }
        let before = d.app.code.measured_bytes;
        let width = d.app.code.width;
        d.ctx.set_system_text_scale(1.5);
        d.frame();
        d.frame();
        // The rescan measures only the longest plain ASCII row, "new context 19".
        assert_eq!(d.app.code.measured_bytes - before, "new context 19".len());
        assert!(d.app.code.width > width);
    }
    #[test]
    fn plain_files_use_the_original_lines_without_a_highlighting_cache() {
        let mut code = CodeView::default();
        for rows in [1, 300] {
            code.source("let n = 1;", "rust");
            code.source(&"a line\n".repeat(rows), "");
            assert!(code.source.rows.is_empty());
            code.source
                .begin_frame(Duration::ZERO, || panic!("plain text needs no worker"));
            assert!(code.source.get(0, "a line").is_none());
            assert_eq!(code.source.end_frame(), None);
        }
    }

    #[test]
    fn files_without_a_colorable_row_skip_the_cache_and_worker() {
        let mut code = CodeView::default();
        let line = "x".repeat(INLINE_BYTES + 1);
        let mut text = format!("{line}{}", "\n".repeat(EAGER_ROWS + 1));
        code.source(&text, "rust");
        assert!(code.source.rows.is_empty());
        code.source
            .begin_frame(Duration::ZERO, || panic!("no row needs colors"));
        assert!(code.source.get(0, &line).is_none());
        assert_eq!(code.source.end_frame(), None);

        let inline = &line[..INLINE_BYTES];
        text.push_str(inline);
        code.source(&text, "rust");
        assert_eq!(code.source.rows.len(), EAGER_ROWS + 2);
        assert!(code.source.get(EAGER_ROWS + 1, inline).is_some());
    }

    #[test]
    fn source_syntax_keeps_multiline_comments_and_copy_uses_original_utf8_offsets() {
        let mut code = CodeView::default();
        code.source("/* comment\ncontinues */\nlet value = 42;\n", "rust");
        verify_source_tokens(&mut code);
        code.source.finish();
        if crate::workspace::spare_cores() {
            let row = code.source.rows[1].as_deref().unwrap();
            assert!(row.iter().any(|run| run.role == Some(1)));
        }
        let widths = widest(["ab", "abcd", "中文", "abc\tx", "abc"].into_iter());
        assert!(widths.eq(["中文", "abc\tx", "abcd"]));
        let range = cpui::SelectionRange {
            start: cpui::SelectionPoint {
                order: [0, 0, 0],
                byte: 3,
            },
            end: cpui::SelectionPoint {
                order: [2, 0, 0],
                byte: 6,
            },
        };
        assert_eq!(
            copy(["中文 alpha", "", "尾行 rest"], range),
            "文 alpha\n\n尾行"
        );
    }

    fn verify_source_tokens(code: &mut crate::code_view::CodeView) {
        assert!(
            code.source.rows[1]
                .as_ref()
                .unwrap()
                .iter()
                .any(|run| run.role == Some(1))
        );
        assert!(
            code.source.rows[2]
                .as_ref()
                .unwrap()
                .iter()
                .any(|run| run.role == Some(2))
        );
        let long: Vec<String> = (0..300)
            .map(|i| format!("let value_{i} = \"{i}\";"))
            .collect();
        let runs = |runs: &[Run]| -> Vec<(String, Option<u8>)> {
            runs.iter()
                .map(|run| (run.text.clone(), run.role))
                .collect()
        };
        let mut lazy = SourceRuns {
            language: "rust".into(),
            rows: std::iter::repeat_with(|| None).take(300).collect(),
            ..Default::default()
        };
        let on_demand = runs(lazy.get(250, &long[250]).unwrap());
        assert_eq!(on_demand, runs(&highlight(&long[250], "rust")));
        assert!(on_demand.iter().any(|(_, role)| role.is_some()));
        assert_eq!(lazy.rows.iter().filter(|row| row.is_some()).count(), 1);
        assert!(lazy.get(300, "").is_none());
        code.source(&long.join("\n"), "rust");
        code.source.finish();
        assert_eq!(
            code.source.rows.iter().all(Option::is_some),
            crate::workspace::spare_cores()
        );
        code.source.highlight_all(&long);
        for (i, line) in long.iter().enumerate() {
            let row = code.source.rows[i].as_deref().unwrap();
            assert_eq!(runs(row), runs(&highlight(line, "rust")));
        }
        let mut commented = vec!["/* comment".to_owned(), "continues */".to_owned()];
        commented.extend(long.iter().cloned());
        assert!(
            highlight(&commented[1], "rust")
                .iter()
                .all(|run| run.role != Some(1))
        );
        code.source(&commented.join("\n"), "rust");
    }

    /// What the worker would run, for a test to run when it wants to.
    struct Work {
        send: mpsc::Sender<Batch>,
        progress: Arc<Progress>,
    }
    impl Work {
        fn run(&self, waker: &cpui::Waker) {
            deliver("rust", &self.send, &self.progress, waker);
        }
    }
    fn inside(i: usize) -> String {
        ["let inside = ", &i.to_string(), ";"].concat()
    }
    /// A file that is one comment from its first line to its last.
    fn long_comment(rows: usize) -> (SourceRuns, Work) {
        let mut lines = vec!["/* opening".to_owned()];
        lines.extend((1..rows).map(inside));
        reading(&lines.join("\n"))
    }
    fn reading(text: &str) -> (SourceRuns, Work) {
        let (send, ready) = mpsc::channel();
        let progress = Arc::new(Progress::new(text));
        let source = SourceRuns {
            language: "rust".into(),
            rows: vec![None; text.lines().count()],
            reader: Reader::Running(ready, progress.clone()),
            ..Default::default()
        };
        (source, Work { send, progress })
    }
    fn counting() -> (cpui::Waker, Arc<AtomicUsize>) {
        let wakes = Arc::new(AtomicUsize::new(0));
        let count = wakes.clone();
        let waker = cpui::Waker::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
        (waker, wakes)
    }
    fn idle() -> cpui::Waker {
        cpui::Waker::new(|| {})
    }
    fn joined(runs: &[Run]) -> String {
        runs.iter().map(|run| run.text.as_str()).collect()
    }

    #[test]
    fn plain_long_rows_still_open_and_close_multiline_comments() {
        let padding = "x".repeat(INLINE_BYTES);
        let text = format!("/*\n{padding} */\r\nlet n = 1;\n/* {padding}\nlet n = 2;");
        let lines: Vec<_> = text.lines().collect();
        let mut code = CodeView::default();
        code.source(&text, "rust");
        assert_eq!(joined(code.source.get(1, lines[1]).unwrap()), lines[1]);

        let (mut source, work) = reading(&format!("{text}\n{}", "\n".repeat(EAGER_ROWS)));
        source.begin_frame(Duration::ZERO, idle);
        assert!(source.get(1, lines[1]).is_none());
        assert!(source.get(5, "").unwrap().is_empty());
        assert_eq!(source.on_demand, 0);
        assert_eq!(source.end_frame(), None);
        let (waker, wakes) = counting();
        work.run(&waker);
        assert_eq!(wakes.load(Ordering::SeqCst), 0);
        source.begin_frame(Duration::from_millis(16), idle);
        for i in [1, 3] {
            assert!(source.read[0][i].is_empty());
            assert!(source.get(i, lines[i]).is_none());
        }
        let rows = &source.read[0];
        for i in [0, 2, 4] {
            assert_eq!(joined(&rows[i]), lines[i]);
        }
        assert!(rows[2].iter().any(|run| run.role == Some(2)));
        assert!(rows[4].iter().any(|run| run.role == Some(1)));
    }

    #[test]
    fn minified_rows_bypass_the_parser_in_both_source_paths() {
        let text = format!("/*{}\r\n", "x".repeat(MAX_PARSE_BYTES));
        let mut code = CodeView::default();
        code.source(&text, "rust");
        assert!(code.source.get(0, text.trim_end()).is_none());
        for limit in [INLINE_BYTES, MAX_PARSE_BYTES] {
            let mut syntax = crate::syntax::Code::new("rust");
            let row = source_line(&mut syntax, &text, limit);
            assert!(row.is_empty());
            let next = source_line(&mut syntax, "let value = 1;", limit);
            assert!(next.iter().any(|run| run.role == Some(2)));
        }
    }

    #[test]
    fn a_missing_resume_point_never_replays_the_colored_prefix() {
        let (mut source, work) = long_comment(BATCH + 1);
        read_in_order(&work.progress, "rust", |batch| {
            work.send.send(batch).unwrap();
            work.progress.read.store(BATCH, Ordering::Release);
            false
        });
        source.pause();
        drop(work);
        source.collect_ready();
        source.finish();
        let next = inside(BATCH);
        assert_eq!(joined(source.get(BATCH, &next).unwrap()), next);
        assert_eq!(source.on_demand, 1);
    }

    #[test]
    fn the_worker_wakes_the_window_once_for_a_row_on_screen_and_colors_it_across_lines() {
        let (mut source, work) = long_comment(1000);
        let (waker, wakes) = counting();
        let line = inside(500);
        source.begin_frame(Duration::ZERO, idle);
        let guess = source.get(500, &line).unwrap();
        assert_eq!(joined(guess), line);
        assert!(guess.iter().all(|run| run.role != Some(1)));
        assert_eq!(source.end_frame(), None, "the worker wakes the window");

        assert!(!source.settled());
        work.run(&waker);
        assert!(source.settled());
        assert_eq!(wakes.load(Ordering::SeqCst), 1, "16 batches, one on screen");
        source.begin_frame(Duration::from_millis(16), idle);
        assert_eq!(source.read.len(), 1000usize.div_ceil(BATCH));
        let row = source.get(500, &line).unwrap();
        // The same text, so a selection keeps its place.
        assert_eq!(joined(row), line);
        assert!(row.iter().all(|run| run.role == Some(1)));
        assert_eq!(source.on_demand, 1);
        assert_eq!(source.end_frame(), None);
    }

    #[test]
    fn resuming_a_partial_batch_keeps_offsets_and_multiline_colors() {
        let first = "/* 开始\r\n";
        let body = format!(
            "{first}{}结束 */\nlet n = 3;",
            "still inside\n".repeat(BATCH - 2)
        );
        let progress = Progress::new(&body);
        let mut syntax = crate::syntax::Code::unbounded("rust");
        let batch = vec![source_line(&mut syntax, first, INLINE_BYTES)];
        *progress.resume.lock().unwrap() = Some(Box::new(Cursor {
            offset: first.len(),
            syntax,
            batch,
        }));
        progress.paused.store(true, Ordering::Release);
        read_in_order(&progress, "rust", |_| {
            panic!("paused reader published a row")
        });
        progress.paused.store(false, Ordering::Release);
        let mut batches = Vec::new();
        read_in_order(&progress, "rust", |batch| {
            batches.push(batch);
            true
        });
        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0].len(), BATCH);
        assert_eq!(joined(&batches[0][0]), "/* 开始");
        let end = &batches[0][BATCH - 1];
        assert_eq!(joined(end), "结束 */");
        assert!(end.iter().all(|run| run.role == Some(1)));
        assert_eq!(batches[1].len(), 1);
        assert!(batches[1][0].iter().any(|run| run.role == Some(2)));
    }

    #[test]
    fn pausing_between_batches_keeps_the_parser_and_the_colored_prefix() {
        let body = [
            "/* 开始\r\n",
            &"still a comment\r\n".repeat(BATCH - 1),
            "结束 */\r\nlet n = 3;",
        ]
        .concat();
        let progress = Arc::new(Progress::new(&body));
        let (send, ready) = mpsc::channel();
        let mut source = SourceRuns {
            language: "rust".into(),
            rows: vec![None; BATCH + 2],
            reader: Reader::Running(ready, progress.clone()),
            ..Default::default()
        };
        read_in_order(&progress, "rust", |batch| {
            assert_eq!(batch.len(), BATCH);
            send.send(batch).unwrap();
            progress.read.store(BATCH, Ordering::Release);
            source.pause();
            true
        });
        drop(send);
        source.collect_ready();
        assert!(matches!(source.reader, Reader::Waiting(_)));
        assert_eq!(source.read.len(), 1);
        assert_eq!(
            joined(source.get(1, "still a comment").unwrap()),
            "still a comment"
        );
        assert_eq!(source.on_demand, 0);
        source.finish();
        let end = source.get(BATCH, "结束 */").unwrap();
        assert_eq!(joined(end), "结束 */");
        assert!(end.iter().all(|run| run.role == Some(1)));
        assert!(
            source
                .get(BATCH + 1, "let n = 3;")
                .unwrap()
                .iter()
                .any(|run| run.role == Some(2))
        );
        assert_eq!(source.on_demand, 0);
    }

    #[test]
    fn rows_read_while_a_frame_draws_are_not_missed_and_a_closed_file_stops_the_worker() {
        let (mut source, work) = long_comment(300);
        let (waker, wakes) = counting();
        source.begin_frame(Duration::ZERO, idle);
        source.get(10, &inside(10)).unwrap();
        work.run(&waker);
        assert_eq!(wakes.load(Ordering::SeqCst), 0);
        assert_eq!(source.end_frame(), Some(Duration::ZERO));
        source.begin_frame(Duration::from_millis(16), idle);
        assert_eq!(source.get(10, &inside(10)).unwrap()[0].role, Some(1));
        assert_eq!(source.end_frame(), None);

        let (mut source, work) = long_comment(300);
        source.begin_frame(Duration::ZERO, idle);
        source.get(10, &inside(10)).unwrap();
        source.end_frame();
        drop(source);
        work.run(&waker);
        assert_eq!(wakes.load(Ordering::SeqCst), 0);
        assert_eq!(work.progress.read.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_frame_takes_a_bounded_number_of_batches_however_many_rows_it_draws() {
        let rows = (FRAME_BATCHES + 1) * BATCH;
        let (mut source, work) = long_comment(rows);
        for _ in 0..=FRAME_BATCHES {
            work.send.send(vec![Vec::new(); BATCH]).unwrap();
        }
        work.progress.read.store(rows, Ordering::SeqCst);
        source.begin_frame(Duration::ZERO, idle);
        assert_eq!(source.read.len(), FRAME_BATCHES);
        for i in 0..100 {
            source.get(i, "drawn").unwrap();
        }
        assert_eq!(source.read.len(), FRAME_BATCHES);
        assert_eq!(source.end_frame(), None, "nothing on screen waits");
        source.get(rows - 1, "last").unwrap();
        assert_eq!(source.end_frame(), Some(Duration::ZERO));
        source.begin_frame(Duration::from_millis(16), idle);
        assert_eq!(source.read.len(), FRAME_BATCHES + 1);
        assert!(source.get(rows - 1, "last").unwrap().is_empty());
        assert_eq!(source.end_frame(), None);
        assert_eq!(source.on_demand, 1);
    }

    #[test]
    fn layout_passes_share_highlight_time_and_ready_batches() {
        let (mut source, work) = long_comment(BATCH + 1);
        source.begin_frame(Duration::ZERO, idle);
        source.get(1, &inside(1)).unwrap();
        assert_eq!(source.end_frame(), None);
        source.guess_until = Some(Instant::now());
        work.send.send(vec![Vec::new(); BATCH]).unwrap();
        work.progress.read.store(BATCH, Ordering::SeqCst);

        source.begin_frame(Duration::ZERO, idle);
        assert!(source.read.is_empty());
        assert!(source.get(BATCH, &inside(BATCH)).is_none());
        assert_eq!(source.on_demand, 1);
        assert_eq!(source.end_frame(), Some(Duration::ZERO));
        assert_eq!(work.progress.wanted.load(Ordering::SeqCst), BATCH);

        source.begin_frame(Duration::from_millis(16), idle);
        assert_eq!(source.read.len(), 1);
        assert!(source.get(BATCH, &inside(BATCH)).is_some());
        assert_eq!(source.end_frame(), None);
    }

    #[test]
    fn rows_beyond_the_time_of_a_frame_show_plain_and_get_their_colors_in_the_next() {
        let mut source = SourceRuns {
            language: "rust".into(),
            rows: vec![None, None],
            ..Default::default()
        };
        source.begin_frame(Duration::ZERO, idle);
        let first = source.get(0, &inside(0)).unwrap();
        assert!(first.iter().any(|run| run.role == Some(2)));
        source.guess_until = Some(Instant::now());
        assert!(source.get(1, &inside(1)).is_none());
        assert!(source.rows[1].is_none());
        assert_eq!(source.on_demand, 1);
        assert_eq!(source.end_frame(), Some(Duration::ZERO));

        source.begin_frame(Duration::from_millis(16), idle);
        source.get(0, &inside(0)).unwrap();
        let late = source.get(1, &inside(1)).unwrap();
        assert_eq!(joined(late), inside(1));
        assert!(late.iter().any(|run| run.role == Some(2)));
        assert_eq!(source.on_demand, 2);
        assert_eq!(source.end_frame(), None);
    }
}
