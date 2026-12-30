use crate::{assets, document::Picture};
use arco_proto::{ToolCall, ToolContent};
use cpui::Ui;
use std::{
    cell::RefCell,
    collections::HashMap,
    ops::Range,
    rc::Rc,
    sync::{Arc, mpsc},
};
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

pub(crate) const RAW_LIMIT: u32 = 2000;

pub(crate) struct RawEntry {
    pub key: u64,
    pub entry: arco_proto::RawEntry,
    clock: String,
    lines: std::cell::OnceCell<Lines>,
}
impl RawEntry {
    fn new(key: u64, entry: arco_proto::RawEntry) -> Self {
        Self {
            key,
            clock: clock(entry.ts),
            lines: Default::default(),
            entry,
        }
    }
    pub(crate) fn show(&self, ui: &mut Ui<'_>, group: impl std::hash::Hash) {
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(&self.clock).mono().text_size(11.5).muted();
            ui.badge(assets::t(direction_key(self.entry.direction)));
        });
        self.lines().show(ui, &self.entry.text, group);
    }
    fn lines(&self) -> &Lines {
        self.lines.get_or_init(|| Lines::new(&self.entry.text))
    }
}
fn direction_key(direction: arco_proto::RawDirection) -> &'static str {
    use arco_proto::RawDirection::*;
    match direction {
        Spawn => "raw.dir.spawn",
        Sent => "raw.dir.sent",
        Received => "raw.dir.received",
        Stderr => "raw.dir.stderr",
    }
}
pub(crate) fn clock(ts: i64) -> String {
    #[cfg(windows)]
    if let Some(local) = local_time(ts) {
        return format!(
            "{:02}:{:02}:{:02}",
            local.wHour, local.wMinute, local.wSecond
        );
    }
    ts.to_string()
}
#[cfg(windows)]
pub(crate) fn local_time(ts: i64) -> Option<windows::Win32::Foundation::SYSTEMTIME> {
    if let Some(ticks) = ts
        .checked_mul(10_000)
        .and_then(|n| n.checked_add(116_444_736_000_000_000))
        .and_then(|n| u64::try_from(n).ok())
    {
        use windows::Win32::{
            Foundation::{FILETIME, SYSTEMTIME},
            System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
        };
        let file = FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
        if unsafe {
            FileTimeToSystemTime(&file, &mut utc).is_ok()
                && SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_ok()
        } {
            return Some(local);
        }
    }
    None
}

pub(crate) struct Raw {
    pub entries: Vec<RawEntry>,
    pub shown: Vec<usize>,
    pub filter: Option<arco_proto::RawDirection>,
    pub cursor: Option<String>,
    pub loading: bool,
    pub dirty: bool,
    pub last_fetch: Option<std::time::Instant>,
    prefix: usize,
    next: u64,
}
impl Default for Raw {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            shown: Vec::new(),
            filter: None,
            cursor: None,
            loading: false,
            dirty: true,
            last_fetch: None,
            prefix: 0,
            next: 0,
        }
    }
}

pub(super) struct Lines {
    pub(super) rows: Vec<Range<usize>>,
    pub(super) epoch: u64,
    cursor: GraphemeCursor,
    pending: usize,
    pending_row: Option<usize>,
    pending_newline: bool,
    displayed: usize,
    logical_row: usize,
    newlines: usize,
    independent: bool,
    #[cfg(test)]
    boundary_calls: usize,
}
impl Default for Lines {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            epoch: 0,
            cursor: GraphemeCursor::new(0, usize::MAX, true),
            pending: 0,
            pending_row: None,
            pending_newline: false,
            displayed: 0,
            logical_row: 0,
            newlines: 0,
            independent: true,
            #[cfg(test)]
            boundary_calls: 0,
        }
    }
}
impl Lines {
    pub(super) fn new(text: &str) -> Self {
        let mut lines = Self::default();
        lines.append(text, 0);
        lines
    }
    pub(super) fn append(&mut self, text: &str, before: usize) {
        if text.len() == before {
            return;
        }
        if self.rows.is_empty() {
            self.rows.push(0..0);
        }
        loop {
            #[cfg(test)]
            {
                self.boundary_calls += 1;
            }
            match self.cursor.next_boundary(text, 0) {
                Ok(Some(end)) => {
                    self.extend_cluster(text, end);
                    self.pending = end;
                    self.pending_row = None;
                    self.pending_newline = false;
                }
                Err(GraphemeIncomplete::NextChunk) | Ok(None) => break,
                Err(GraphemeIncomplete::PreContext(at)) => {
                    self.cursor.provide_context(&text[..at], 0)
                }
                Err(error) => unreachable!("contiguous forward grapheme stream: {error:?}"),
            }
        }
        // The actual tail is visible without declaring it a final Unicode boundary.
        if self.pending < text.len() {
            self.extend_cluster(text, text.len());
        }
    }
    fn extend_cluster(&mut self, text: &str, end: usize) {
        if self.pending_newline {
            return;
        }
        let start = self.pending;
        let added = self.displayed.max(start).min(end);
        if self.independent && !crate::code_view::independent_pieces(&text[added..end]) {
            self.independent = false;
            if self.rows.len() > self.logical_row + 1 {
                self.rows.truncate(self.logical_row + 1);
                self.pending_row = self.pending_row.map(|_| self.logical_row);
                self.epoch += 1;
            }
        }
        let tail = self.rows.last_mut().unwrap();
        let cluster = &text[start..end];
        let newline = cluster.ends_with('\n');
        if self.pending_row.is_none()
            && self.independent
            && start > tail.start
            && !newline
            && cluster != "\r"
            && end - tail.start > 4096
        {
            self.rows.push(start..start);
        }
        let row = self.pending_row.unwrap_or(self.rows.len() - 1);
        if newline {
            self.newlines += 1;
            self.rows[row].end = end - 1;
            self.rows.push(end..end);
            self.logical_row = self.rows.len() - 1;
            self.independent = true;
            self.pending_newline = true;
        } else {
            self.rows[row].end = end;
        }
        self.pending_row = Some(row);
        self.displayed = self.displayed.max(end);
    }
    pub(super) fn copy(&self, text: &str, range: cpui::SelectionRange) -> String {
        let offset = |point: cpui::SelectionPoint| {
            let row = &self.rows[(point.order[0] as usize).min(self.rows.len() - 1)];
            let mut byte = row.start + point.byte.min(row.len());
            while !text.is_char_boundary(byte) {
                byte -= 1;
            }
            byte
        };
        if self.rows.is_empty() {
            return String::new();
        }
        let start = offset(range.start);
        let end = offset(range.end);
        text[start.min(end)..end.max(start)].to_owned()
    }
    fn show(&self, ui: &mut Ui<'_>, text: &str, group: impl std::hash::Hash) {
        if self.rows.is_empty() {
            return;
        }
        ui.row().w_fill().justify_end().children(|ui| {
            if assets::button(ui, "copy", assets::t("common.copy")) {
                ui.copy_text(text);
            }
        });
        self.show_rows(ui, text, group);
    }

    fn show_rows(&self, ui: &mut Ui<'_>, text: &str, group: impl std::hash::Hash) {
        ui.list(self.rows.len())
            .estimated_row_height(22)
            .h((self.rows.len() as f32 * 22.).min(320.))
            .row_key(|i| i)
            .show(|ui, i| {
                ui.selection_block((&group, "log-text", self.epoch), [i as u64, 0, 0], |ui| {
                    ui.text(text[self.rows[i].clone()].trim_end_matches('\r'))
                        .mono()
                        .text_size(13.)
                        .line_height(22.)
                        .w(cpui::Sizing::Percent(1.))
                        .selectable();
                });
            });
        if let Some(range) = ui.take_selection_copy((&group, "log-text", self.epoch)) {
            ui.copy_text(self.copy(text, range));
        }
    }
}

pub(crate) struct Text {
    text: String,
    lines: Lines,
}
impl Text {
    pub(crate) fn new(text: String) -> Self {
        Self {
            lines: Lines::new(&text),
            text,
        }
    }
    #[cfg(test)]
    pub(crate) fn show(&self, ui: &mut Ui<'_>, group: impl std::hash::Hash) {
        self.lines.show(ui, &self.text, group);
    }

    pub(crate) fn show_section(&self, ui: &mut Ui<'_>, label: &str, group: impl std::hash::Hash) {
        let theme = ui.theme();
        ui.column()
            .w_fill()
            .rounded(7)
            .border(1, theme.border)
            .bg(theme.background.mix(theme.muted, 0.45))
            .children(|ui| {
                ui.row().w_fill().px(8).items_center().children(|ui| {
                    ui.text(label).text_sm().muted().w_fill();
                    if assets::button(ui, "copy", assets::t("common.copy")) {
                        ui.copy_text(&self.text);
                    }
                });
                ui.separator();
                ui.column().w_fill().px(8).py(4).children(|ui| {
                    self.lines.show_rows(ui, &self.text, group);
                });
            });
    }
}

mod shell;

enum View {
    Pending(Preparation<ToolContent, PreparedView>),
    Text(Lines),
    Terminal(Box<crate::tool_terminal::Terminal>),
    Diff(Box<crate::tool_panel::Diff>),
    Image(Rc<RefCell<Picture>>),
}

// A saturated pool retains one snapshot. Dropping the view cancels queued work.
struct Preparation<I, O> {
    input: Arc<I>,
    receiver: Option<mpsc::Receiver<O>>,
}
impl<I: Send + Sync + 'static, O: Send + 'static> Preparation<I, O> {
    fn new(input: I) -> Self {
        Self {
            input: Arc::new(input),
            receiver: None,
        }
    }
    fn poll(&mut self, ui: &mut Ui<'_>, build: fn(&I) -> O) -> Option<O> {
        if let Some(rx) = &self.receiver {
            match rx.try_recv() {
                Ok(result) => return Some(result),
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => self.receiver = None,
            }
        }
        let input = Arc::downgrade(&self.input);
        let waker = ui.waker().clone();
        let (tx, rx) = mpsc::channel();
        if crate::history_load::background(move || {
            if let Some(input) = input.upgrade() {
                let _ = tx.send(build(&input));
                waker.wake();
            }
        })
        .is_ok()
        {
            self.receiver = Some(rx);
        } else {
            ui.request_repaint_after(std::time::Duration::from_millis(16));
        }
        None
    }
}

enum PreparedView {
    Text(Lines, usize),
    Terminal(Box<crate::tool_terminal::Terminal>, usize),
    Diff(Box<crate::tool_panel::Diff>),
}
impl PreparedView {
    fn build(content: &ToolContent) -> Self {
        match content {
            ToolContent::Text { text } => Self::Text(Lines::new(text), text.len()),
            ToolContent::Terminal {
                command, output, ..
            } => Self::Terminal(
                Box::new(crate::tool_terminal::Terminal::new(
                    command.as_deref(),
                    output,
                )),
                output.len(),
            ),
            ToolContent::Diff { .. } => {
                let mut diff = crate::tool_panel::Diff::new(content);
                diff.prepare_wrap();
                Self::Diff(Box::new(diff))
            }
            ToolContent::Image { .. } => unreachable!(),
        }
    }
    fn finish(self, current: &ToolContent) -> View {
        match (self, current) {
            (Self::Text(mut lines, before), ToolContent::Text { text }) => {
                lines.append(text, before);
                View::Text(lines)
            }
            (Self::Terminal(mut terminal, before), ToolContent::Terminal { output, .. }) => {
                terminal.append(output, before);
                View::Terminal(terminal)
            }
            (Self::Diff(diff), ToolContent::Diff { .. }) => View::Diff(diff),
            _ => unreachable!(),
        }
    }
}

type RawPair<T> = (Option<T>, Option<T>);

#[derive(Clone, Copy)]
#[repr(usize)]
pub(crate) enum Surface {
    Inline,
    Raw,
}
#[derive(Clone, Copy)]
pub(crate) struct Options<'a> {
    pub cwd: &'a str,
    pub wrap: bool,
    pub connected: bool,
    pub running: bool,
    pub surface: Surface,
}
#[derive(Default)]
pub(crate) struct ShowResult {
    pub picture: Option<crate::inline_images::Opening>,
    pub open_file: Option<String>,
}

pub(crate) struct Tool {
    pub call: ToolCall,
    pub revision: u64,
    pub started: Option<i64>,
    pub clock: Option<String>,
    pub duration: Option<String>,
    /// The picture that an image tool carries itself instead of naming a file.
    pub picture: Option<Rc<RefCell<Picture>>>,
    view: Option<Views>,
    summary: std::cell::OnceCell<crate::tool_diff::Summary>,
    caption: std::cell::OnceCell<String>,
    line: std::cell::OnceCell<String>,
}
struct Views {
    id: u64,
    raw: Option<RawPair<Text>>,
    raw_pending: Option<Preparation<RawPair<serde_json::Value>, RawPair<Text>>>,
    content: HashMap<usize, View>,
    budget: PreparationBudget,
}

const INLINE_PARTS: usize = 4;
#[derive(Default)]
struct PreparationBudget {
    frame: Option<std::time::Duration>,
    started: Option<std::time::Instant>,
    count: usize,
}
impl PreparationBudget {
    fn admit(&mut self, frame: std::time::Duration) -> bool {
        if self.frame != Some(frame) {
            self.frame = Some(frame);
            self.started = Some(std::time::Instant::now());
            self.count = 0;
        }
        if self.count >= INLINE_PARTS
            || self.count > 0
                && self.started.unwrap().elapsed() >= std::time::Duration::from_millis(2)
        {
            return false;
        }
        self.count += 1;
        true
    }
}

#[path = "tool_log/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "tool_log/preparation.rs"]
mod preparation;
#[path = "tool_log/raw_view.rs"]
mod raw_view;
use preparation::*;
#[path = "tool_log/viewer.rs"]
mod viewer;
