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
    lines: Lines,
}
impl RawEntry {
    fn new(key: u64, entry: arco_proto::RawEntry) -> Self {
        Self {
            key,
            clock: clock(entry.ts),
            lines: Lines::new(&entry.text),
            entry,
        }
    }
    pub(crate) fn show(&self, ui: &mut Ui<'_>, group: impl std::hash::Hash) {
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(&self.clock).mono().text_size(11.5).muted();
            ui.badge(assets::t(direction_key(self.entry.direction)));
        });
        self.lines.show(ui, &self.entry.text, group);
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
impl Raw {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
    pub(crate) fn receive(&mut self, result: arco_proto::rpc::ThreadRawResult) {
        self.loading = false;
        let budget = result.retained.unwrap_or(RAW_LIMIT).min(RAW_LIMIT) as usize;
        let append = result.append == Some(true) && !self.entries.is_empty();
        let mut additions = result.entries;
        if !append {
            self.prefix = result
                .prefix_len
                .unwrap_or(0)
                .min(RAW_LIMIT)
                .min(additions.len() as u32) as usize;
            self.entries.clear();
            let budget = budget.max(self.prefix);
            let drop_end = additions
                .len()
                .saturating_sub(budget)
                .saturating_add(self.prefix);
            if drop_end > self.prefix {
                additions.drain(self.prefix..drop_end);
            }
        } else {
            let budget = budget.max(self.prefix);
            let skip = additions.len().saturating_sub(budget - self.prefix);
            additions.drain(..skip);
            let keep = self
                .prefix
                .max((self.entries.len() + self.prefix + additions.len()).saturating_sub(budget))
                .min(self.entries.len());
            self.entries.drain(self.prefix..keep);
        }
        self.entries.extend(additions.into_iter().map(|entry| {
            self.next += 1;
            RawEntry::new(self.next, entry)
        }));
        self.cursor = result.cursor;
        self.filter_rows();
    }
    fn filter_rows(&mut self) {
        self.shown = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                self.filter
                    .is_none_or(|direction| direction == entry.entry.direction)
            })
            .map(|(i, _)| i)
            .collect();
    }
    pub(crate) fn controls(&mut self, ui: &mut Ui<'_>) {
        use arco_proto::RawDirection::*;
        ui.row()
            .w_fill()
            .gap(8)
            .flex_wrap()
            .items_center()
            .children(|ui| {
                if ui
                    .segmented(&mut self.filter)
                    .small()
                    .aria_label(assets::t("raw.title"))
                    .children(|group| {
                        group.item(None, assets::t("raw.filterAll"));
                        for direction in [Spawn, Sent, Received, Stderr] {
                            group.item(Some(direction), assets::t(direction_key(direction)));
                        }
                    })
                {
                    self.filter_rows();
                }
                ui.spacer();
                if ui
                    .button(assets::t("raw.copyAll"))
                    .ghost()
                    .small()
                    .disabled(self.shown.is_empty())
                    .clicked()
                {
                    ui.copy_text(
                        self.shown
                            .iter()
                            .map(|&i| {
                                serde_json::to_string(&self.entries[i].entry).unwrap_or_default()
                            })
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
                }
            });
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
        ui.list(self.rows.len())
            .estimated_row_height(22)
            .h((self.rows.len() as f32 * 22.).min(320.))
            .row_key(|i| i)
            .show(|ui, i| {
                ui.selection_block((&group, "log-text", self.epoch), [i as u64, 0, 0], |ui| {
                    ui.text(text[self.rows[i].clone()].trim_end_matches('\r'))
                        .mono()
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
    pub(crate) fn show(&self, ui: &mut Ui<'_>, group: impl std::hash::Hash) {
        self.lines.show(ui, &self.text, group);
    }
}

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
fn prepare_content(content: &mut ToolContent) -> View {
    let bytes = match content {
        ToolContent::Text { text } => text.len(),
        ToolContent::Terminal { output, .. } => output.len(),
        ToolContent::Diff {
            old_text,
            new_text,
            unified,
            ..
        } => [old_text, new_text, unified]
            .iter()
            .filter_map(|s| s.as_deref())
            .map(str::len)
            .sum(),
        ToolContent::Image { mime_type, data } => {
            return View::Image(Rc::new(RefCell::new(Picture::Encoded {
                mime: mime_type.clone(),
                data: std::mem::take(data),
            })));
        }
    };
    if bytes >= 8192 {
        View::Pending(Preparation::new(content.clone()))
    } else {
        PreparedView::build(content).finish(content)
    }
}

type RawPair<T> = (Option<T>, Option<T>);
fn formatted(value: &Option<serde_json::Value>) -> Option<Text> {
    value
        .as_ref()
        .and_then(|v| serde_json::to_string_pretty(v).ok())
        .map(Text::new)
}
fn format_raw(values: &RawPair<serde_json::Value>) -> RawPair<Text> {
    (formatted(&values.0), formatted(&values.1))
}

fn small_raw(call: &ToolCall) -> bool {
    use serde_json::Value;
    fn fits(v: &Value, depth: usize, left: &mut usize) -> bool {
        if depth > 8 || *left < 32 {
            return false;
        }
        *left -= 32;
        match v {
            Value::String(text) => {
                *left = left.saturating_sub(text.len());
                *left > 0
            }
            Value::Array(values) => values.iter().all(|v| fits(v, depth + 1, left)),
            Value::Object(values) => values.iter().all(|(name, v)| {
                *left = left.saturating_sub(name.len());
                fits(v, depth + 1, left)
            }),
            _ => true,
        }
    }
    let mut left = 4096;
    call.input
        .iter()
        .chain(&call.output)
        .all(|v| fits(v, 0, &mut left))
}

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
    pub picture: Option<Rc<RefCell<Picture>>>,
    pub open_file: Option<String>,
}

pub(crate) struct Tool {
    pub call: ToolCall,
    pub revision: u64,
    pub clock: Option<String>,
    view: Option<Views>,
    summary: std::cell::OnceCell<(u64, u64)>,
    caption: std::cell::OnceCell<String>,
}
struct Views {
    id: u64,
    raw: Option<RawPair<Text>>,
    raw_pending: Option<Preparation<RawPair<serde_json::Value>, RawPair<Text>>>,
    content: HashMap<usize, View>,
    budget: PreparationBudget,
}
impl Views {
    fn part(&mut self, i: usize, content: &mut ToolContent) -> &mut View {
        self.content
            .entry(i)
            .or_insert_with(|| prepare_content(content))
    }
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
impl Tool {
    pub(crate) fn cache_bytes(&self, limit: usize) -> Option<usize> {
        if self.view.is_some() {
            return None;
        }
        let mut budget = crate::hot_sessions::Budget::new(limit);
        budget.add(std::mem::size_of::<Self>())?;
        crate::timeline::cache::tool_call(&mut budget, &self.call)?;
        if let Some(clock) = &self.clock {
            budget.string(clock)?;
        }
        if let Some(caption) = self.caption.get() {
            budget.string(caption)?;
        }
        Some(budget.finish())
    }
    pub(crate) fn new(call: ToolCall) -> Self {
        Self {
            call,
            revision: 0,
            clock: None,
            view: None,
            summary: std::cell::OnceCell::new(),
            caption: std::cell::OnceCell::new(),
        }
    }
    pub(crate) fn with_summary(call: ToolCall, summary: (u64, u64)) -> Self {
        Self {
            summary: std::cell::OnceCell::from(summary),
            ..Self::new(call)
        }
    }
    pub fn summary(&self) -> (u64, u64) {
        *self
            .summary
            .get_or_init(|| crate::tool_diff::counts(&self.call.content))
    }
    pub fn caption(&self) -> &str {
        self.caption
            .get_or_init(|| crate::tool_terminal::caption(&self.call))
    }
    fn prepare(&mut self) {
        static NEXT_VIEW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.view.get_or_insert_with(|| Views {
            id: NEXT_VIEW.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            raw: None,
            raw_pending: None,
            content: HashMap::new(),
            budget: PreparationBudget::default(),
        });
    }
    pub(crate) fn append_output(&mut self, delta: &str) {
        self.revision += 1;
        let (before, _) = self.call.append_output(delta);
        let Some(view) = &mut self.view else {
            return;
        };
        let i = if matches!(
            self.call.content.first(),
            Some(ToolContent::Terminal { .. })
        ) {
            0
        } else {
            self.call.content.len() - 1
        };
        let Some(view) = view.content.get_mut(&i) else {
            return;
        };
        match (view, &self.call.content[i]) {
            (View::Text(lines), ToolContent::Text { text }) => lines.append(text, before),
            (View::Terminal(terminal), ToolContent::Terminal { output, .. }) => {
                terminal.append(output, before)
            }
            _ => {}
        }
    }
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui<'_>,
        group: impl std::hash::Hash,
        options: Options<'_>,
    ) -> ShowResult {
        self.show_content(ui, group, true, options)
    }
    pub(crate) fn show_content(
        &mut self,
        ui: &mut Ui<'_>,
        group: impl std::hash::Hash,
        raw: bool,
        options: Options<'_>,
    ) -> ShowResult {
        self.prepare();
        let view = self.view.as_mut().unwrap();
        if raw && view.raw.is_none() {
            if view.raw_pending.is_none() && small_raw(&self.call) {
                view.raw = Some((formatted(&self.call.input), formatted(&self.call.output)));
            } else {
                let pending = view.raw_pending.get_or_insert_with(|| {
                    Preparation::new((self.call.input.clone(), self.call.output.clone()))
                });
                if let Some(text) = pending.poll(ui, format_raw) {
                    view.raw = Some(text);
                    view.raw_pending = None;
                }
            }
        }
        if raw && let Some((input, output)) = &view.raw {
            if let Some(input) = input {
                ui.text(assets::t("item.input")).text_sm().muted();
                ui.key("input", |ui| input.show(ui, (&group, "input", view.id)));
            }
            if let Some(output) = output {
                ui.text(assets::t("item.output")).text_sm().muted();
                ui.key("output", |ui| output.show(ui, (&group, "output", view.id)));
            }
        }
        let mut result = ShowResult::default();
        let count = self.call.content.len();
        let id = view.id;
        let mut paint = |ui: &mut Ui<'_>, i: usize| {
            if !view.content.contains_key(&i) && !view.budget.admit(ui.elapsed()) {
                ui.text(assets::t("common.loading")).text_sm().muted();
                ui.request_repaint();
                return;
            }
            let content = view.part(i, &mut self.call.content[i]);
            if let View::Pending(pending) = content
                && let Some(prepared) = pending.poll(ui, PreparedView::build)
            {
                *content = prepared.finish(&self.call.content[i]);
            }
            ui.key(i, |ui| match content {
                View::Pending(_) => {
                    ui.text(assets::t("common.loading")).text_sm().muted();
                }
                View::Text(lines) => {
                    let text = match &self.call.content[i] {
                        ToolContent::Text { text } | ToolContent::Terminal { output: text, .. } => {
                            text
                        }
                        _ => unreachable!(),
                    };
                    lines.show(ui, text, (&group, "content", i, id));
                }
                View::Terminal(terminal) => {
                    if let ToolContent::Terminal {
                        output, exit_code, ..
                    } = &self.call.content[i]
                    {
                        terminal.show(
                            ui,
                            output,
                            *exit_code,
                            options.running,
                            options.surface,
                            (&group, "content", i, id),
                        );
                    }
                }
                View::Diff(diff) => {
                    if diff.show(ui, (&group, "content", i, id), options) {
                        if let ToolContent::Diff { path, .. } = &self.call.content[i] {
                            result.open_file = Some(path.clone());
                        }
                    }
                }
                View::Image(image) => {
                    if crate::draw_picture(ui, image, false, 160., Some(224.)) {
                        result.picture = Some(image.clone());
                    }
                }
            });
        };
        if count <= INLINE_PARTS {
            for i in 0..count {
                paint(ui, i);
            }
        } else {
            ui.list(count)
                .h(420)
                .estimated_row_height(112)
                .row_key(|i| (id, i))
                .show(|ui, i| {
                    ui.column()
                        .w(cpui::Sizing::Percent(1.))
                        .pb(8)
                        .children(|ui| paint(ui, i));
                });
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_segmentation::UnicodeSegmentation;
    #[cfg(windows)]
    #[test]
    fn multipart_view_does_not_prepare_the_whole_tool_after_repeated_frames() {
        struct Page(Tool);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                ui.column().w_fill().children(|ui| {
                    self.0.show_content(
                        ui,
                        "large tool",
                        false,
                        Options {
                            cwd: "",
                            wrap: false,
                            connected: false,
                            running: false,
                            surface: Surface::Inline,
                        },
                    );
                });
            }
        }
        let mut call: ToolCall = serde_json::from_value(serde_json::json!({
            "callId":"large","kind":"execute","title":"command","status":"completed",
            "content":[],"locations":[],"childThreadIds":[]
        }))
        .unwrap();
        call.content.extend((0..1024).map(|i| ToolContent::Text {
            text: format!("line {i}"),
        }));
        let mut d = crate::test_driver::Driver::with_size(Page(Tool::new(call)), 560., 520.);
        for _ in 0..40 {
            d.frame();
        }
        let views = &d.app.0.view.as_ref().unwrap().content;
        assert!(views.contains_key(&0));
        assert!(views.len() < 100, "{} parts were prepared", views.len());
        d.app.0.append_output(" tail");
        assert!(
            matches!(&d.app.0.call.content[1023], ToolContent::Text { text } if text == "line 1023 tail")
        );
    }

    #[test]
    fn opening_many_tool_parts_is_bounded_and_keeps_late_output() {
        let mut call: ToolCall = serde_json::from_value(serde_json::json!({
            "callId":"large","kind":"execute","title":"command","status":"completed",
            "content":[],"locations":[],"childThreadIds":[]
        }))
        .unwrap();
        let output = "line\n".repeat(4000);
        call.content.push(ToolContent::Terminal {
            command: None,
            cwd: None,
            output: output.clone(),
            output_deferred: None,
            exit_code: None,
        });
        call.content.push(ToolContent::Diff {
            path: "a.txt".into(),
            old_text: None,
            new_text: Some(output.clone()),
            unified: None,
        });
        call.content.extend((0..30).map(|_| ToolContent::Text {
            text: "body".into(),
        }));
        let mut tool = Tool::new(call);
        tool.prepare();
        let views = tool.view.as_mut().unwrap();
        assert!(views.content.is_empty());
        let View::Pending(pending) = views.part(0, &mut tool.call.content[0]) else {
            panic!("large terminal must be deferred")
        };
        let prepared = PreparedView::build(&pending.input);
        assert!(matches!(
            views.part(1, &mut tool.call.content[1]),
            View::Pending(_)
        ));
        tool.append_output("尾行");
        let View::Terminal(terminal) = prepared.finish(&tool.call.content[0]) else {
            panic!()
        };
        assert_eq!(terminal.lines.rows, Lines::new(&(output + "尾行")).rows);
        tool.prepare();
        let views = tool.view.as_mut().unwrap();
        assert_eq!(views.content.len(), 2);
        views.part(31, &mut tool.call.content[31]);
        assert_eq!(views.content.len(), 3);
        assert!(!views.content.contains_key(&30));
    }
    #[test]
    fn prepared_tool_views_are_not_admitted_to_the_session_cache_or_modified_by_estimation() {
        let call: ToolCall = serde_json::from_value(serde_json::json!({"callId":"cache-tool","kind":"execute","title":"Command","status":"completed","content":[{"type":"text","text":"retained output"}],"locations":[],"childThreadIds":[]})).unwrap();
        let mut tool = Tool::new(call.clone());
        assert!(tool.cache_bytes(1024 * 1024).is_some());
        tool.prepare();
        assert_eq!(tool.cache_bytes(1024 * 1024), None);
        assert_eq!(tool.call, call);
        assert!(tool.view.is_some());
    }
    #[test]
    fn persistent_grapheme_state_scans_linear_regional_and_combining_deltas() {
        for scalar in ["🇨", "\u{301}"] {
            let mut text = if scalar == "\u{301}" {
                "e".into()
            } else {
                String::new()
            };
            let mut lines = Lines::new(&text);
            for _ in 0..10000 {
                let before = text.len();
                text.push_str(scalar);
                lines.append(&text, before);
            }
            for delta in [
                "A", "🇨", "🇳", "\r", "\n", "क", "्", "क", "👩", "\u{200d}", "💻",
            ] {
                let before = text.len();
                text.push_str(delta);
                lines.append(&text, before);
            }
            assert!(lines.boundary_calls < 30050, "{}", lines.boundary_calls);
            assert_eq!(lines.cursor.cur_cursor(), text.len());
            assert_eq!(
                lines.pending,
                text.grapheme_indices(true).next_back().unwrap().0
            );
            assert_eq!(
                lines
                    .rows
                    .iter()
                    .map(|r| &text[r.clone()])
                    .collect::<String>(),
                text.replace('\n', "")
            );
        }
    }
    #[test]
    fn newline_at_soft_limit_does_not_create_an_extra_empty_row() {
        for count in [4095usize, 4096, 4097] {
            for deltas in [vec!["\n"], vec!["\r\n"], vec!["\r", "\n"]] {
                let mut text = "a".repeat(count);
                let mut lines = Lines::new(&text);
                for delta in deltas {
                    let before = text.len();
                    text.push_str(delta);
                    lines.append(&text, before);
                }
                assert_eq!(
                    lines.rows.len(),
                    count.div_ceil(4096) + 1,
                    "{count}: {:?}",
                    lines.rows
                );
                assert_eq!(lines.rows.iter().filter(|r| r.is_empty()).count(), 1);
                assert_eq!(
                    lines.copy(
                        &text,
                        cpui::SelectionRange {
                            start: cpui::SelectionPoint {
                                order: [0, 0, 0],
                                byte: 0
                            },
                            end: cpui::SelectionPoint {
                                order: [(lines.rows.len() - 1) as u64, 0, 0],
                                byte: 100
                            }
                        }
                    ),
                    text
                );
            }
        }
    }
    #[test]
    fn complex_text_merges_soft_rows_once_and_changes_the_selection_epoch() {
        let mut text = "a".repeat(20000);
        let mut lines = Lines::new(&text);
        assert!(lines.rows.len() > 1);
        let before = text.len();
        text.push_str("\u{202e}אבג");
        lines.append(&text, before);
        assert_eq!(lines.rows, vec![0..text.len()]);
        assert_eq!(lines.epoch, 1);
        let before = text.len();
        text.push_str("\u{202c}\nnext");
        lines.append(&text, before);
        assert_eq!(lines.epoch, 1);
        assert_eq!(lines.rows.len(), 2);
    }
    #[test]
    fn partial_copy_crosses_real_and_soft_rows_without_changing_newlines() {
        let text = format!("head\n{}\r\ntail", "中".repeat(3000));
        let lines = Lines::new(&text);
        let range = cpui::SelectionRange {
            start: cpui::SelectionPoint {
                order: [0, 0, 0],
                byte: 1,
            },
            end: cpui::SelectionPoint {
                order: [(lines.rows.len() - 1) as u64, 0, 0],
                byte: 3,
            },
        };
        assert_eq!(lines.copy(&text, range), &text[1..text.len() - 1]);
        let range = cpui::SelectionRange {
            start: cpui::SelectionPoint {
                order: [1, 0, 0],
                byte: 1,
            },
            end: cpui::SelectionPoint {
                order: [1, 0, 0],
                byte: 7,
            },
        };
        assert_eq!(lines.copy(&text, range), "中中");
    }
    #[test]
    fn raw_cursor_windows_keep_launch_metadata_and_stable_retained_keys() {
        use arco_proto::{RawDirection, rpc::ThreadRawResult};
        let entries = |range: Range<u32>| {
            range
                .map(|n| arco_proto::RawEntry {
                    ts: i64::from(n),
                    direction: if n < 2 {
                        RawDirection::Spawn
                    } else {
                        RawDirection::Sent
                    },
                    text: n.to_string(),
                })
                .collect()
        };
        let mut raw = Raw::default();
        raw.receive(ThreadRawResult {
            entries: entries(0..2500),
            cursor: Some("first".into()),
            append: Some(false),
            prefix_len: Some(2),
            retained: Some(2000),
        });
        assert_eq!(raw.entries.len(), 2000);
        assert_eq!(raw.entries[0].entry.text, "0");
        assert_eq!(raw.entries[1].entry.ts, 1);
        assert_eq!(raw.entries[2].entry.text, "502");
        let prefix = [raw.entries[0].key, raw.entries[1].key];
        let retained = raw.entries.last().unwrap().key;
        raw.receive(ThreadRawResult {
            entries: entries(2500..2520),
            cursor: Some("next".into()),
            append: Some(true),
            prefix_len: None,
            retained: Some(2000),
        });
        assert_eq!(raw.entries.len(), 2000);
        assert_eq!([raw.entries[0].key, raw.entries[1].key], prefix);
        assert!(
            raw.entries
                .iter()
                .any(|entry| entry.key == retained && entry.entry.text == "2499")
        );
        assert_eq!(raw.entries.last().unwrap().entry.text, "2519");
        assert_eq!(raw.cursor.as_deref(), Some("next"));
        raw.filter = Some(RawDirection::Spawn);
        raw.filter_rows();
        assert_eq!(raw.shown, [0, 1]);
        raw.clear();
        assert!(raw.entries.is_empty() && raw.cursor.is_none() && raw.filter.is_none());
    }
    #[test]
    fn incremental_rows_preserve_utf8_and_all_long_output() {
        let mut text = String::new();
        let mut lines = Lines::default();
        for delta in ["first\r\n", &"中".repeat(5000), "\nlast", " tail\n"] {
            let before = text.len();
            text.push_str(delta);
            lines.append(&text, before);
        }
        let spans: Vec<_> = lines
            .rows
            .iter()
            .map(|range| &text[range.clone()])
            .collect();
        assert_eq!(spans.concat(), text.replace('\n', ""));
        assert!(lines.rows.iter().all(|r| r.len() <= 4096));
        assert_eq!(spans.last(), Some(&""));
        assert_eq!(spans[0], "first\r");
    }
    #[test]
    fn both_protocol_output_shapes_extend_only_the_current_index() {
        for content in [
            vec![serde_json::json!({"type":"terminal","output":"first\n"})],
            vec![],
        ] {
            let call: ToolCall = serde_json::from_value(serde_json::json!({"callId":"tool","kind":"execute","title":"fixture","status":"in_progress","content":content,"locations":[],"childThreadIds":[]})).unwrap();
            let mut tool = Tool::new(call);
            tool.append_output("中\n");
            assert!(tool.view.is_none());
            tool.prepare();
            let index = tool.call.content.len() - 1;
            tool.view
                .as_mut()
                .unwrap()
                .part(index, &mut tool.call.content[index]);
            tool.append_output("last");
            let lines = match tool.view.as_ref().unwrap().content.get(&index).unwrap() {
                View::Text(lines) => lines,
                View::Terminal(terminal) => &terminal.lines,
                _ => panic!("text output"),
            };
            let text = match tool.call.content.last().unwrap() {
                ToolContent::Terminal { output, .. } => output,
                ToolContent::Text { text } => text,
                _ => unreachable!(),
            };
            assert!(text.ends_with("中\nlast"));
            assert_eq!(&text[lines.rows.last().unwrap().clone()], "last");
        }
    }
    #[test]
    fn streamed_clusters_keep_their_source_rows_and_crlf_is_not_duplicated() {
        for (prefix, deltas) in [
            (
                format!("{}e", "a".repeat(4095)),
                vec!["\u{301}", "X\r", "\nlast"],
            ),
            (
                format!("{}👩", "a".repeat(4095)),
                vec!["\u{200d}", "💻", "\nlast"],
            ),
        ] {
            let mut text = prefix;
            let mut lines = Lines::new(&text);
            let old_starts: Vec<_> = lines.rows.iter().map(|r| r.start).collect();
            for delta in deltas {
                let before = text.len();
                text.push_str(delta);
                lines.append(&text, before);
                assert!(
                    old_starts
                        .iter()
                        .zip(&lines.rows)
                        .all(|(a, r)| *a == r.start)
                );
            }
            assert_eq!(
                lines
                    .rows
                    .iter()
                    .map(|r| &text[r.clone()])
                    .collect::<String>(),
                text.replace('\n', "")
            );
            assert!(
                !lines
                    .rows
                    .iter()
                    .any(|r| text[r.clone()].starts_with('\u{301}')
                        || text[r.clone()].starts_with('\u{200d}'))
            );
            assert_eq!(
                lines.copy(
                    &text,
                    cpui::SelectionRange {
                        start: cpui::SelectionPoint {
                            order: [0, 0, 0],
                            byte: 0
                        },
                        end: cpui::SelectionPoint {
                            order: [(lines.rows.len() - 1) as u64, 0, 0],
                            byte: 100
                        }
                    }
                ),
                text
            );
        }
    }
    #[test]
    fn a_large_output_builds_only_visible_text_rows() {
        struct Log(Text);
        impl cpui::App for Log {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.show(ui, "fixture-log");
            }
        }
        let mut log = Log(Text::new("fixture output\n".repeat(30_000)));
        let mut target = cpui::Offscreen::new(600., 400., 1.).unwrap();
        let mut context = cpui::Context::new(cpui::Theme::light());
        for _ in 0..4 {
            context.frame(&mut target, &mut log);
        }
        assert_eq!(log.0.lines.rows.len(), 30_001);
        assert_eq!(log.0.text.len(), 15 * 30_000);
        assert!(context.accessibility().nodes.len() < 128);
    }
}
