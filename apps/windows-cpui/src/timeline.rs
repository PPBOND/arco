use crate::document::{Block, blocks, markdown};
use arco_proto::{Item, ItemKind};
use imbl::Vector;
use std::collections::HashMap;
#[path = "timeline_cache.rs"]
pub(crate) mod cache;

pub(crate) struct Prepared {
    blocks: Vec<crate::document::PreparedBlock>,
    stream: Option<Stream>,
    tool_summary: Option<(u64, u64)>,
    user_spans: Vec<(usize, usize, Vec<crate::user_message::Span>)>,
}

impl Prepared {
    pub(crate) fn copy_answer(&self) -> Self {
        debug_assert!(
            self.stream.is_none() && self.tool_summary.is_none() && self.user_spans.is_empty()
        );
        Self {
            blocks: self.blocks.clone(),
            stream: None,
            tool_summary: None,
            user_spans: Vec::new(),
        }
    }
}

pub(crate) fn prepare_history(item: &Item) -> Prepared {
    if matches!(
        item.kind,
        ItemKind::AgentMessage {
            streaming: true,
            ..
        }
    ) {
        let mut timeline = Timeline::default();
        timeline.set(item.clone());
        let stream = timeline.streaming.remove(&item.id);
        let blocks = timeline
            .rows
            .into_iter()
            .map(|row| detach(row.block))
            .collect();
        Prepared {
            blocks,
            stream,
            tool_summary: None,
            user_spans: Vec::new(),
        }
    } else if let ItemKind::ToolCall(call) = &item.kind {
        Prepared {
            blocks: Vec::new(),
            stream: None,
            tool_summary: Some(crate::tool_diff::counts(&call.content)),
            user_spans: Vec::new(),
        }
    } else {
        let blocks = match &item.kind {
            ItemKind::AgentMessage { text, .. } => crate::document::prepare_answer(text),
            kind => crate::document::prepare(kind.clone()),
        };
        let mut user_spans = Vec::new();
        if matches!(item.kind, ItemKind::UserMessage { .. }) {
            for (part, block) in blocks.iter().enumerate() {
                if let Block::User(text) = block {
                    user_spans.push((part, text.len(), crate::user_message::spans(text)));
                }
            }
        }
        Prepared {
            blocks,
            stream: None,
            tool_summary: None,
            user_spans,
        }
    }
}

fn detach(block: Block) -> crate::document::PreparedBlock {
    match block {
        Block::Markup { layout, block } => Block::Markup {
            layout,
            block: Box::new(detach(*block)),
        },
        Block::Image(image) => {
            let image = std::rc::Rc::try_unwrap(image)
                .unwrap_or_else(|_| unreachable!("an unshown prepared image has one owner"))
                .into_inner();
            let crate::document::Picture::Encoded { mime, data } = image else {
                unreachable!("history preparation never decodes images")
            };
            Block::Image((mime, data))
        }
        Block::Paragraph(runs, size) => Block::Paragraph(runs, size),
        Block::User(text) => Block::User(text),
        Block::Answered(rows) => Block::Answered(rows),
        Block::CodeHeader(language, text) => Block::CodeHeader(language, text),
        Block::Highlighted(runs) => Block::Highlighted(runs),
        Block::CodeFold(hidden) => Block::CodeFold(hidden),
        Block::CodeEnd => Block::CodeEnd,
        Block::Rule => Block::Rule,
        Block::TurnEnd => Block::TurnEnd,
        Block::Thought(text) => Block::Thought(text),
        Block::Table(cells, header) => Block::Table(cells, header),
        Block::Formula(text) => Block::Formula(text),
        Block::InlineImage { path, alt } => Block::InlineImage { path, alt },
        Block::Tool(text) => Block::Tool(text),
        Block::Request(text) => Block::Request(text),
        Block::Note(text) => Block::Note(text),
        Block::Notice(level, text) => Block::Notice(level, text),
        Block::Live(text) => Block::Live(text),
    }
}

#[derive(Clone)]
pub struct Row {
    pub ordinal: u64,
    pub part: usize,
    pub block: Block,
}

#[derive(Default)]
pub struct Timeline {
    final_messages: std::collections::BTreeMap<String, FinalMessage>,
    pub tool_revision: u64,
    pub(crate) actions: crate::history_actions::Index,
    pub inline_requests: bool,
    pub rows: Vector<Row>,
    ids: HashMap<String, u64>,
    streaming: HashMap<String, Stream>,
    pub oldest: Option<u64>,
    pub requests: HashMap<String, arco_proto::InteractionRequest>,
    pub tools: HashMap<String, crate::tool_log::Tool>,
    pub tool_rows: Vector<(u64, String)>,
    pub last_end: Option<u64>,
    /// Items still streaming, running or waiting for an answer, by ordinal.
    unsettled: std::collections::BTreeSet<u64>,
    /// When each user message was sent, in Unix milliseconds, by ordinal.
    user_times: std::collections::BTreeMap<u64, i64>,
    pub projection: crate::work_projection::Projection,
    pub thoughts: HashMap<String, crate::reasoning::Thought>,
    pub thought_rows: Vector<(u64, String)>,
    pub(crate) user_folds: crate::user_message::Folds,
    pub(crate) rail: crate::rail::Rail,
    /// Counts content arriving at the end, not older pages, for the unseen dot on jump.
    pub(crate) live_revision: u64,
    /// Open code blocks by item and fence index, independent of earlier folds.
    code_open: std::collections::HashSet<(u64, usize)>,
    selection: Option<TrackedSelection>,
    selection_snapshot: Option<(cpui::SelectionRange, String)>,
    selection_detach: Option<cpui::SelectionRange>,
    #[cfg(test)]
    selection_snapshot_builds: usize,
}

struct FinalMessage {
    item: std::sync::Arc<Item>,
    ready: Option<std::sync::mpsc::Receiver<Prepared>>,
    suffix: String,
}

// Bound the decision itself. Counting a large two-sided diff needs line
// alignment, even if its card is collapsed and the output is never opened.
fn defer_tool_summary(call: &arco_proto::ToolCall) -> bool {
    if call.content.len() > 64 {
        return true;
    }
    let mut remaining = 8192usize;
    for part in &call.content {
        if let arco_proto::ToolContent::Diff {
            old_text,
            new_text,
            unified,
            ..
        } = part
        {
            for text in [old_text, new_text, unified].into_iter().flatten() {
                remaining = remaining.saturating_sub(text.len());
                if remaining == 0 {
                    return true;
                }
            }
        }
    }
    false
}

#[derive(Clone, Copy)]
struct TrackedSelection {
    observed: cpui::SelectionRange,
    current: Option<cpui::SelectionRange>,
}

#[derive(Default)]
struct Stream {
    part: usize,
    fence: Option<(u8, usize)>,
    syntax: Option<crate::syntax::Code>,
    header: Option<usize>,
    start: usize,
    buffer: String,
    next_parse: usize,
    table: Option<String>,
    table_layout: Option<crate::document_table::RowLayout>,
    container: Option<Container>,
    container_tail: crate::document::stream::Context,
    tail_raw: String,
    container_header: Option<usize>,
    code_pending_len: usize,
    physical_continuation: bool,
    table_fragments: bool,
    #[cfg(test)]
    parsed_bytes: usize,
    #[cfg(test)]
    tail_parsed_bytes: usize,
}

#[derive(Default)]
struct Container {
    blank: bool,
    fence: Option<(u8, usize)>,
}

pub(crate) fn raw_position(rows: &Vector<Row>, ordinal: u64, part: usize) -> usize {
    let (mut low, mut high) = (0, rows.len());
    while low < high {
        let middle = low + (high - low) / 2;
        if rows[middle].ordinal < ordinal {
            low = middle + 1
        } else {
            high = middle
        }
    }
    low.saturating_add(if part == usize::MAX { 0 } else { part })
        .min(rows.len().saturating_sub(1))
}

fn affects_selection(selection: &Option<TrackedSelection>, ordinal: u64, part: usize) -> bool {
    selection
        .and_then(|selection| selection.current)
        .is_some_and(|range| {
            [range.start, range.end]
                .iter()
                .any(|point| point.order[0] == ordinal && point.order[1] >= part as u64)
        })
}

fn selected_rows(
    selection: &Option<TrackedSelection>,
    rows: &Vector<Row>,
    start: usize,
    end: usize,
) -> Option<Vec<Row>> {
    let range = selection.as_ref()?.current?;
    let row = rows.get(start).filter(|_| start < end)?;
    if !affects_selection(selection, row.ordinal, row.part) {
        return None;
    }
    let last = &rows[end - 1];
    let inside = [range.start, range.end].iter().any(|point| {
        point.order[0] == row.ordinal
            && (row.part as u64..=last.part as u64).contains(&point.order[1])
    });
    Some(if inside {
        (start..end).map(|at| rows[at].clone()).collect()
    } else {
        [row, last]
            .iter()
            .map(|row| Row {
                ordinal: row.ordinal,
                part: row.part,
                block: Block::Live(String::new()),
            })
            .collect()
    })
}

// A single run borrows its source. Multi-span cells reuse one buffer per
// selection traversal, including when Markdown changes the selection anchors.
fn visit_cells(
    block: &Block,
    thought: bool,
    scratch: &mut String,
    mut visit: impl FnMut(usize, &str),
) {
    let mut runs = |index, spans: &[crate::document::Run]| {
        if let [only] = spans {
            visit(index, &only.text);
        } else {
            scratch.clear();
            scratch.extend(spans.iter().map(|span| span.text.as_str()));
            visit(index, scratch);
        }
    };
    match block.content() {
        Block::Paragraph(text, _) => runs(0, text),
        Block::Highlighted(text) => runs(0, text),
        Block::Table(cells, _) => {
            for (index, cell) in cells.iter().enumerate() {
                runs(index, cell);
            }
        }
        Block::Live(text) => visit(0, text.trim_end_matches(['\r', '\n'])),
        Block::User(text) => visit(0, &crate::user_message::visible_text(text)),
        Block::Answered(rows) => {
            for (i, row) in rows.iter().enumerate() {
                if !row.question.is_empty() {
                    visit(i * 2, &row.question);
                }
                visit(i * 2 + 1, &row.answer);
            }
        }
        Block::Note(text) | Block::Formula(text) => visit(0, text),
        Block::Notice(_, text) => visit(0, &crate::single_line(text)),
        Block::Thought(text) if thought => visit(0, text),
        _ => {}
    }
}

struct SelectionCells {
    text: String,
    cells: Vec<(cpui::SelectionPoint, usize, usize)>,
}
impl SelectionCells {
    fn new<'a>(rows: impl Iterator<Item = &'a Row>) -> Self {
        let mut result = Self {
            text: String::new(),
            cells: Vec::new(),
        };
        let mut scratch = String::new();
        let mut previous = None;
        for row in rows {
            visit_cells(&row.block, false, &mut scratch, |cell, text| {
                if let Some((ordinal, part)) = previous {
                    if (ordinal, part) == (row.ordinal, row.part) {
                        result
                            .text
                            .push(if matches!(row.block.content(), Block::Answered(_)) {
                                '\n'
                            } else {
                                '\t'
                            });
                    } else if ordinal != row.ordinal
                        || !row
                            .block
                            .markup()
                            .is_some_and(|layout| layout.join_previous)
                    {
                        result.text.push('\n');
                    }
                }
                let start = result.text.len();
                result.text.push_str(text);
                result.cells.push((
                    cpui::SelectionPoint {
                        order: [row.ordinal, row.part as u64, cell as u64],
                        byte: 0,
                    },
                    start,
                    text.len(),
                ));
                previous = Some((row.ordinal, row.part));
            });
        }
        result
    }
    fn offset(&self, point: cpui::SelectionPoint) -> Option<usize> {
        let (_, start, len) = self
            .cells
            .iter()
            .find(|(cell, _, _)| cell.order == point.order)?;
        let mut offset = start + point.byte.min(*len);
        while !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        Some(offset)
    }
    fn point(&self, offset: usize, end: bool) -> Option<cpui::SelectionPoint> {
        let &(mut point, start, len) = if end {
            self.cells
                .iter()
                .rev()
                .find(|(_, start, _)| *start <= offset)
        } else {
            self.cells
                .iter()
                .find(|(_, start, len)| offset <= start + len)
        }?;
        point.byte = offset.saturating_sub(start).min(len);
        while !self.text.is_char_boundary(start + point.byte) {
            point.byte -= 1;
        }
        Some(point)
    }
}

fn matching_selection(old: &str, new: &str, start: usize, end: usize) -> Option<usize> {
    if new.starts_with(old) {
        return Some(start);
    }
    let needle = &old[start..end];
    if needle.is_empty() {
        return (start == old.len()).then_some(new.len());
    }
    let at = new.find(needle)?;
    let next = at + needle.chars().next()?.len_utf8();
    (!new[next..].contains(needle)).then_some(at)
}

fn remap_selection(
    selection: &mut Option<TrackedSelection>,
    old: &[Row],
    rows: &Vector<Row>,
    start: usize,
    end: usize,
) {
    let Some(first) = old.first() else {
        return;
    };
    if !affects_selection(selection, first.ordinal, first.part) {
        return;
    }
    let Some(tracked) = selection.as_mut() else {
        return;
    };
    let Some(mut range) = tracked.current else {
        return;
    };
    let old_end = old.last().unwrap().part + 1;
    let new_end = if end > start {
        rows[end - 1].part + 1
    } else {
        first.part
    };
    let inside = |point: cpui::SelectionPoint| {
        point.order[0] == first.ordinal
            && (first.part as u64..old_end as u64).contains(&point.order[1])
    };
    let mapped = if inside(range.start) || inside(range.end) {
        let old = SelectionCells::new(old.iter());
        let new = SelectionCells::new((start..end).map(|at| &rows[at]));
        let start = if inside(range.start) {
            old.offset(range.start)
        } else {
            Some(0)
        };
        let end = if inside(range.end) {
            old.offset(range.end)
        } else {
            Some(old.text.len())
        };
        start.zip(end).and_then(|(start, end)| {
            let at = matching_selection(&old.text, &new.text, start, end)?;
            Some((new.point(at, false)?, new.point(at + end - start, true)?))
        })
    } else {
        None
    };
    if (inside(range.start) || inside(range.end)) && mapped.is_none() {
        tracked.current = None;
        return;
    }
    for (point, end) in [(&mut range.start, false), (&mut range.end, true)] {
        if inside(*point) {
            *point = if end {
                mapped.unwrap().1
            } else {
                mapped.unwrap().0
            };
        } else if point.order[0] == first.ordinal && point.order[1] >= old_end as u64 {
            point.order[1] = (point.order[1] as usize - old_end + new_end) as u64;
        }
    }
    tracked.current = Some(range);
}

impl Timeline {
    pub(crate) fn cache_bytes(&self, limit: usize) -> Option<usize> {
        let extra = self.user_folds.cache_bytes(limit)?;
        cache::estimate(self, limit - extra)?.checked_add(extra)
    }
    pub(crate) fn item_count(&self) -> usize {
        self.ids.len()
    }
    /// True only when a live rewrite detached the selection from its text.
    pub(crate) fn sync_document_selection(
        &mut self,
        ui: &mut cpui::Ui<'_>,
        group: impl std::hash::Hash + Copy,
    ) -> bool {
        let selection = ui.document_selection(group);
        let copying = ui.take_selection_copy(group);
        if let Some(detached) = self.selection_detach.take()
            && selection.is_some_and(|(range, _)| range == detached)
        {
            if let Some(copy) = copying.and_then(|range| {
                self.selection_snapshot
                    .as_ref()
                    .filter(|(saved, _)| *saved == range)
                    .map(|(_, text)| text.clone())
            }) {
                ui.copy_text(copy);
            }
            self.selection = None;
            ui.clear_document_selection(group);
            return true;
        }
        let (mapped, copy) = self.selection_update(selection, copying);
        if let Some(mapped) = mapped {
            if let Some(range) = mapped {
                ui.set_document_selection(group, range);
            } else if copying.is_none() {
                self.selection_detach = selection.map(|(range, _)| range);
                ui.request_repaint_after(std::time::Duration::ZERO);
            } else {
                ui.clear_document_selection(group);
            }
        }
        if let Some(copy) = copy {
            ui.copy_text(copy);
        }
        mapped == Some(None) && copying.is_some()
    }
    fn selection_update(
        &mut self,
        selection: Option<(cpui::SelectionRange, bool)>,
        copying: Option<cpui::SelectionRange>,
    ) -> (Option<Option<cpui::SelectionRange>>, Option<String>) {
        if selection.is_some_and(|(_, dragging)| dragging) {
            self.selection_snapshot = None;
        }
        let previous_copy = copying.and_then(|range| {
            self.selection_snapshot
                .as_ref()
                .filter(|(saved, _)| {
                    *saved == range && !selection.is_some_and(|(_, dragging)| dragging)
                })
                .map(|(_, text)| text.clone())
        });
        let observed = selection.map(|(range, _)| range);
        let mapped = self.track_selection(observed);
        if let Some(Some(range)) = mapped {
            if let Some((saved, _)) = &mut self.selection_snapshot
                && Some(*saved) == observed
            {
                *saved = range;
            }
        } else if mapped.is_none() {
            match selection {
                Some((range, false)) => {
                    if self
                        .selection_snapshot
                        .as_ref()
                        .is_none_or(|(saved, _)| *saved != range)
                    {
                        self.selection_snapshot = Some((range, self.selection_text(range)));
                        #[cfg(test)]
                        {
                            self.selection_snapshot_builds += 1;
                        }
                    }
                }
                _ => self.selection_snapshot = None,
            }
        }
        let copy = previous_copy.or_else(|| {
            copying.and_then(|range| {
                let effective = mapped.flatten().unwrap_or(range);
                self.selection_snapshot
                    .as_ref()
                    .filter(|(saved, _)| *saved == effective)
                    .map(|(_, text)| text.clone())
                    .or_else(|| mapped.is_none().then(|| self.selection_text(range)))
            })
        });
        (mapped, copy)
    }
    pub(crate) fn track_selection(
        &mut self,
        range: Option<cpui::SelectionRange>,
    ) -> Option<Option<cpui::SelectionRange>> {
        if let Some(selection) = &mut self.selection
            && Some(selection.observed) == range
        {
            if selection.current != range {
                let current = selection.current;
                if let Some(current) = current {
                    selection.observed = current;
                } else {
                    self.selection = None;
                }
                return Some(current);
            }
        } else {
            self.selection = range.map(|range| TrackedSelection {
                observed: range,
                current: Some(range),
            });
        }
        None
    }
    fn tail_start(&self) -> u64 {
        self.last_end.map_or(0, |end| end + 1)
    }
    /// Whether the turn after the last end already shows something in progress, so a running
    /// thread needs no separate working row.
    pub(crate) fn live_tail(&self) -> bool {
        self.unsettled.range(self.tail_start()..).next().is_some()
    }
    /// When the current turn's first message was sent, in Unix milliseconds.
    pub(crate) fn turn_sent(&self) -> Option<i64> {
        self.user_times
            .range(self.tail_start()..)
            .next()
            .map(|(_, ts)| *ts)
    }
    pub(crate) fn has_stream(&self, id: &str) -> bool {
        self.streaming.contains_key(id)
    }
    #[cfg(test)]
    pub(crate) fn parsed_bytes(&self) -> usize {
        self.streaming.values().map(|s| s.parsed_bytes).sum()
    }
    pub fn ordinal(&self, id: &str) -> Option<u64> {
        self.ids.get(id).copied()
    }
    pub fn selection_text(&self, range: cpui::SelectionRange) -> String {
        let mut text = String::new();
        let mut scratch = String::new();
        let mut previous = None;
        let start = self.position(range.start.order[0], range.start.order[1] as usize);
        for row in (start..self.rows.len()).map(|at| &self.rows[at]) {
            if row.ordinal > range.end.order[0] {
                break;
            }
            if !self.projection.visible(row.ordinal) {
                continue;
            }
            if matches!(row.block.content(), Block::Thought(_))
                && row.ordinal <= range.end.order[0]
                && let Ok(at) = self
                    .thought_rows
                    .binary_search_by(|(ordinal, _)| ordinal.cmp(&row.ordinal))
            {
                let thought = &self.thoughts[&self.thought_rows[at].1];
                if thought.expanded {
                    let value = thought.selection_text(range, row.ordinal);
                    if previous.is_some() {
                        text.push('\n');
                    }
                    text.push_str(&value);
                    previous = Some((row.ordinal, row.part));
                }
                continue;
            }
            if [row.ordinal, row.part as u64, 0] > range.end.order {
                break;
            }
            visit_cells(
                &row.block,
                range.start.order[0] == row.ordinal || range.end.order[0] == row.ordinal,
                &mut scratch,
                |cell, value| {
                    let order = [row.ordinal, row.part as u64, cell as u64];
                    if order < range.start.order || order > range.end.order {
                        return;
                    }
                    let bound = |n: usize| {
                        let mut n = n.min(value.len());
                        while !value.is_char_boundary(n) {
                            n -= 1;
                        }
                        n
                    };
                    let a = if order == range.start.order {
                        bound(range.start.byte)
                    } else {
                        0
                    };
                    let b = if order == range.end.order {
                        bound(range.end.byte)
                    } else {
                        value.len()
                    };
                    if let Some((ordinal, part)) = previous {
                        if (ordinal, part) == (row.ordinal, row.part) {
                            text.push(if matches!(row.block.content(), Block::Answered(_)) {
                                '\n'
                            } else {
                                '\t'
                            });
                        } else if ordinal != row.ordinal
                            || !row
                                .block
                                .markup()
                                .is_some_and(|layout| layout.join_previous)
                        {
                            text.push('\n');
                        }
                    }
                    if a == 0
                        && b == value.len()
                        && let Block::User(source) = row.block.content()
                    {
                        text.push_str(source);
                    } else {
                        text.push_str(&value[a.min(b)..b]);
                    }
                    previous = Some((row.ordinal, row.part));
                },
            );
        }
        text
    }
    pub fn position(&self, ordinal: u64, part: usize) -> usize {
        self.bound(ordinal, false)
            .saturating_add(
                if self
                    .thought_rows
                    .binary_search_by(|(other, _)| other.cmp(&ordinal))
                    .is_ok()
                {
                    0
                } else {
                    part
                },
            )
            .min(self.rows.len().saturating_sub(1))
    }
    fn bound(&self, ordinal: u64, inclusive: bool) -> usize {
        let (mut lo, mut hi) = (0, self.rows.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let other = self.rows[mid].ordinal;
            if other < ordinal || (inclusive && other == ordinal) {
                lo = mid + 1
            } else {
                hi = mid
            }
        }
        lo
    }

    /// The part of the message at `ordinal` that shows the `occurrence`-th match of `query`,
    /// matched without case as find does, opening a folded code block that hides it. The first
    /// part when the message is not loaded or its rendered text holds fewer matches.
    pub(crate) fn find_part(&mut self, ordinal: u64, query: &str, mut occurrence: usize) -> usize {
        let query = query.to_lowercase();
        if query.is_empty() {
            return 0;
        }
        let count = |text: &str| text.to_lowercase().matches(query.as_str()).count();
        let mut scratch = String::new();
        let mut count_runs = |runs: &[crate::document::Run]| {
            if let [run] = runs {
                return count(&run.text);
            }
            scratch.clear();
            scratch.extend(runs.iter().map(|r| r.text.as_str()));
            count(&scratch)
        };
        let end = self.bound(ordinal, true);
        let mut at = self.bound(ordinal, false);
        while at < end {
            let row = &self.rows[at];
            let part = row.part;
            if let Block::CodeHeader(_, text) = row.block.content() {
                let mut target = None;
                for (index, text) in text.split_inclusive('\n').enumerate() {
                    let found = count(text);
                    if occurrence < found {
                        target = Some(part + 1 + index);
                        break;
                    }
                    occurrence -= found;
                }
                at += 1;
                while at < end {
                    let row = &self.rows[at];
                    match (row.block.content(), target) {
                        (Block::CodeFold(hidden), Some(target))
                            if *hidden > 0 && target >= row.part =>
                        {
                            self.toggle_code(ordinal, row.part);
                            return target;
                        }
                        (Block::Highlighted(_) | Block::CodeEnd | Block::CodeFold(_), _) => {}
                        _ => break,
                    }
                    at += 1;
                }
                if let Some(target) = target {
                    return target;
                }
                continue;
            }
            let found = match row.block.content() {
                Block::Paragraph(runs, _) => count_runs(runs),
                Block::Highlighted(runs) => count_runs(runs),
                Block::Table(cells, _) => cells.iter().map(|runs| count_runs(runs)).sum(),
                Block::User(text) | Block::Live(text) => count(text),
                Block::Answered(rows) => rows
                    .iter()
                    .map(|r| count(&r.question) + count(&r.answer))
                    .sum(),
                _ => 0,
            };
            if occurrence < found {
                return part;
            }
            occurrence -= found;
            at += 1;
        }
        0
    }

    pub fn set(&mut self, item: Item) {
        self.final_messages.remove(&item.id);
        self.set_inner(item, None);
    }

    pub(crate) fn set_live(&mut self, item: Item) {
        let defer = match &item.kind {
            ItemKind::AgentMessage {
                text,
                streaming: false,
            } => text.len() >= 4096,
            ItemKind::ToolCall(call) => defer_tool_summary(call),
            _ => false,
        };
        if defer {
            self.final_messages.insert(
                item.id.clone(),
                FinalMessage {
                    item: std::sync::Arc::new(item),
                    ready: None,
                    suffix: String::new(),
                },
            );
        } else {
            self.set(item);
        }
    }

    pub(crate) fn has_pending_final(&self) -> bool {
        !self.final_messages.is_empty()
    }

    pub(crate) fn poll_final_messages(&mut self, waker: &cpui::Waker) -> bool {
        use std::sync::{Arc, mpsc};
        let mut finished = None;
        let mut retry = false;
        for (id, pending) in &mut self.final_messages {
            if let Some(receiver) = &pending.ready {
                match receiver.try_recv() {
                    Ok(prepared) => {
                        finished = Some((id.clone(), prepared));
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => continue,
                    Err(mpsc::TryRecvError::Disconnected) => pending.ready = None,
                }
            }
            if !pending.suffix.is_empty()
                && matches!(pending.item.kind, ItemKind::AgentMessage { .. })
                && let ItemKind::AgentMessage { text, .. } =
                    &mut Arc::make_mut(&mut pending.item).kind
            {
                text.push_str(&pending.suffix);
                pending.suffix.clear();
            }
            let (send, receiver) = mpsc::channel();
            let item = Arc::downgrade(&pending.item);
            let waker = waker.clone();
            if crate::history_load::background(move || {
                if let Some(item) = item.upgrade() {
                    let result = prepare_history(&item);
                    drop(item);
                    let _ = send.send(result);
                    waker.wake();
                }
            })
            .is_ok()
            {
                pending.ready = Some(receiver);
            } else {
                retry = true;
                break;
            }
        }
        if let Some((id, prepared)) = finished {
            let pending = self.final_messages.remove(&id).unwrap();
            let mut item = Arc::unwrap_or_clone(pending.item);
            if !pending.suffix.is_empty()
                && let ItemKind::AgentMessage { text, .. } = &mut item.kind
            {
                text.push_str(&pending.suffix);
                self.set_live(item);
            } else {
                // Text output cannot change the diff counts. Merge it once,
                // including deltas received before the worker was scheduled.
                if !pending.suffix.is_empty()
                    && let ItemKind::ToolCall(call) = &mut item.kind
                {
                    call.append_output(&pending.suffix);
                }
                self.set_history(item, prepared);
            }
            retry |= !self.final_messages.is_empty();
        }
        retry
    }

    pub(crate) fn set_history(&mut self, item: Item, prepared: Prepared) {
        self.final_messages.remove(&item.id);
        self.set_inner(item, Some(prepared));
    }

    fn set_inner(&mut self, item: Item, mut prepared: Option<Prepared>) {
        if prepared.is_none()
            && let ItemKind::AgentMessage {
                text,
                streaming: false,
            } = &item.kind
            && text.len() >= 1024
        {
            prepared = Some(prepare_history(&item));
        }
        self.actions.set_prepared(
            &item,
            prepared
                .as_ref()
                .map(|p| p.blocks.as_slice())
                .unwrap_or_default(),
        );
        self.rail.set(&item);
        if self
            .rows
            .back()
            .is_none_or(|row| row.ordinal <= item.ordinal)
        {
            self.live_revision += 1;
        }
        let tool_summary = if let ItemKind::ToolCall(call) = &item.kind {
            Some(
                prepared
                    .as_ref()
                    .and_then(|p| p.tool_summary)
                    .unwrap_or_else(|| crate::tool_diff::counts(&call.content)),
            )
        } else {
            None
        };
        let metadata = crate::work_projection::Metadata::with_requests(
            &item,
            self.inline_requests,
            tool_summary,
        );
        match &item.kind {
            ItemKind::Request(request) if request.resolution.is_none() => {
                self.requests.insert(item.id.clone(), request.clone());
            }
            _ => {
                self.requests.remove(&item.id);
            }
        }
        let ordinal = item.ordinal;
        if matches!(&item.kind, ItemKind::TurnEnd { .. }) {
            self.last_end = Some(self.last_end.map_or(ordinal, |old| old.max(ordinal)));
        }
        self.oldest = Some(self.oldest.map_or(ordinal, |n| n.min(ordinal)));
        let unsettled = match &item.kind {
            ItemKind::AgentMessage { streaming, .. } | ItemKind::Reasoning { streaming, .. } => {
                *streaming
            }
            ItemKind::ToolCall(call) => matches!(
                call.status,
                arco_proto::ToolStatus::InProgress | arco_proto::ToolStatus::Pending
            ),
            ItemKind::Request(request) => request.resolution.is_none(),
            _ => false,
        };
        if unsettled {
            self.unsettled.insert(ordinal);
        } else {
            self.unsettled.remove(&ordinal);
        }
        if let (ItemKind::UserMessage { .. }, Some(ts)) = (&item.kind, item.ts) {
            self.user_times.insert(ordinal, ts);
        }
        self.streaming.remove(&item.id);
        let previous = self.ids.insert(item.id.clone(), ordinal);
        let (start, end) = if self.rows.back().is_none_or(|r| r.ordinal < ordinal) {
            (self.rows.len(), self.rows.len())
        } else {
            (self.bound(ordinal, false), self.bound(ordinal, true))
        };
        if start < end {
            self.user_folds.invalidate(
                ordinal,
                if matches!(&item.kind, ItemKind::UserMessage { .. }) {
                    end - start
                } else {
                    0
                },
            );
        }
        if let Some(prepared) = &mut prepared {
            for (part, bytes, spans) in prepared.user_spans.drain(..) {
                self.user_folds.install((ordinal, part), bytes, spans);
            }
        }
        let selected = selected_rows(&self.selection, &self.rows, start, end);
        let mut selection = self.selection.take();
        let suffix = self.rows.split_off(end);
        self.rows.truncate(start);
        match item.kind {
            ItemKind::Request(request) if self.inline_requests && request.resolution.is_none() => {
                self.rows.push_back(Row {
                    ordinal,
                    part: 0,
                    block: Block::Request(item.id),
                });
                self.rows.append(suffix);
            }
            // Localized here, on the window's thread: history pages are prepared elsewhere.
            ItemKind::Request(request) if request.resolution.is_some() => {
                self.rows.push_back(Row {
                    ordinal,
                    part: 0,
                    block: Block::Note(crate::document::resolved_request(&request)),
                });
                self.rows.append(suffix);
            }
            ItemKind::Reasoning { text, streaming } => {
                if !self.thoughts.contains_key(&item.id) {
                    let at = self
                        .thought_rows
                        .binary_search_by(|(other, _)| other.cmp(&ordinal))
                        .unwrap_or_else(|at| at);
                    self.thought_rows.insert(at, (ordinal, item.id.clone()));
                }
                if let Some(thought) = self.thoughts.get_mut(&item.id) {
                    thought.update(text, streaming, item.ts);
                } else {
                    self.thoughts.insert(
                        item.id,
                        crate::reasoning::Thought::new(text, streaming, item.ts),
                    );
                }
                self.rows.push_back(Row {
                    ordinal,
                    part: 0,
                    block: Block::Thought(String::new()),
                });
                self.rows.append(suffix);
            }
            ItemKind::ToolCall(call) => {
                self.tool_revision += 1;
                if !self.tools.contains_key(&item.id) {
                    let at = self
                        .tool_rows
                        .binary_search_by(|(other, _)| other.cmp(&ordinal))
                        .unwrap_or_else(|at| at);
                    self.tool_rows.insert(at, (ordinal, item.id.clone()));
                }
                let title = call.title.clone();
                let revision = self.tools.get(&item.id).map_or(0, |tool| tool.revision + 1);
                let mut tool = crate::tool_log::Tool::with_summary(call, tool_summary.unwrap());
                tool.revision = revision;
                tool.clock = item.ts.filter(|ts| *ts != 0).map(crate::tool_log::clock);
                self.tools.insert(item.id, tool);
                self.rows.push_back(Row {
                    ordinal,
                    part: 0,
                    block: Block::Tool(title),
                });
                self.rows.append(suffix);
            }
            ItemKind::AgentMessage {
                text,
                streaming: true,
            } => {
                if let Some(Prepared {
                    blocks,
                    stream: Some(stream),
                    ..
                }) = prepared
                {
                    self.streaming.insert(item.id.clone(), stream);
                    self.rows
                        .extend(blocks.into_iter().enumerate().map(|(part, block)| Row {
                            ordinal,
                            part,
                            block: crate::document::localize(block),
                        }));
                    self.rows.append(suffix);
                } else {
                    self.streaming.insert(item.id.clone(), Stream::default());
                    self.rows.push_back(Row {
                        ordinal,
                        part: 0,
                        block: Block::Live(String::new()),
                    });
                    self.rows.append(suffix);
                    self.stream_delta(&item.id, &text);
                }
            }
            kind => {
                let answer = matches!(kind, ItemKind::AgentMessage { .. });
                let mut parts: Vec<Block> = prepared
                    .map(|p| {
                        p.blocks
                            .into_iter()
                            .map(crate::document::localize)
                            .collect()
                    })
                    .unwrap_or_else(|| blocks(kind));
                if answer {
                    let open = &self.code_open;
                    crate::document::fold_code(&mut parts, |index| {
                        open.contains(&(ordinal, index))
                    });
                }
                self.rows
                    .extend(parts.into_iter().enumerate().map(|(part, block)| Row {
                        ordinal,
                        part,
                        block,
                    }));
                self.rows.append(suffix);
            }
        }
        debug_assert!(previous.is_none_or(|old| old == ordinal));
        if let Some(selected) = selected {
            let end = self.bound(ordinal, true);
            remap_selection(&mut selection, &selected, &self.rows, start, end);
        }
        self.selection = selection;
        self.projection.set(
            ordinal,
            metadata,
            self.bound(ordinal, true) - self.bound(ordinal, false),
        );
    }

    /// Opens or folds the long code block whose control is the item's row `part`; only that
    /// item's rows are rebuilt.
    pub(crate) fn toggle_code(&mut self, ordinal: u64, part: usize) {
        let (start, end) = (self.bound(ordinal, false), self.bound(ordinal, true));
        if start + part >= end {
            return;
        }
        let selected = selected_rows(&self.selection, &self.rows, start, end);
        let suffix = self.rows.split_off(end);
        self.user_folds.invalidate(ordinal, 0);
        let mut blocks: Vec<Block> = self
            .rows
            .split_off(start)
            .into_iter()
            .map(|row| row.block)
            .collect();
        if let Some(header) = crate::document::toggle_code(&mut blocks, part) {
            let index = blocks[..header]
                .iter()
                .filter(|block| matches!(block.content(), Block::CodeHeader(..)))
                .count();
            if !self.code_open.remove(&(ordinal, index)) {
                self.code_open.insert((ordinal, index));
            }
        }
        let rows = blocks.len();
        self.rows
            .extend(blocks.into_iter().enumerate().map(|(part, block)| Row {
                ordinal,
                part,
                block,
            }));
        self.rows.append(suffix);
        if let Some(old) = selected {
            remap_selection(&mut self.selection, &old, &self.rows, start, start + rows);
        }
        self.projection.rows_changed(ordinal, rows);
    }

    pub fn delta(&mut self, id: &str, delta: &str) {
        if let Some(pending) = self.final_messages.get_mut(id) {
            pending.suffix.push_str(delta);
            return;
        }
        self.live_revision += 1;
        if let Some(call) = self.tools.get_mut(id) {
            call.append_output(delta);
            return;
        }
        if let Some(thought) = self.thoughts.get_mut(id) {
            thought.delta(delta);
            if let Some(ordinal) = self.ids.get(id).copied() {
                self.projection.text_delta(ordinal, delta, 1);
            }
            return;
        }
        let accepted = self.stream_delta(id, delta);
        if accepted != 0 {
            self.actions.delta(id, &delta[..accepted]);
        }
    }
    fn stream_delta(&mut self, id: &str, delta: &str) -> usize {
        let Some(&ordinal) = self.ids.get(id) else {
            return 0;
        };
        let first = if let Some(last) = self.rows.back().filter(|row| row.ordinal == ordinal) {
            self.rows.len() - 1 - last.part
        } else {
            self.bound(ordinal, false)
        };
        let Some(state) = self.streaming.get_mut(id) else {
            return 0;
        };
        let mut pos = first + state.part;
        let previous_part = state.part;
        let mut accepted = 0;
        for line in delta.split_inclusive('\n') {
            let mut remaining = line;
            while !remaining.is_empty() {
                let continued = state.physical_continuation;
                let tail = &mut state.tail_raw;
                // Bound the layout of a single unfinished line during an unbroken stream.
                let room = 4096usize.saturating_sub(tail.len());
                let mut end = remaining.len().min(room);
                while !remaining.is_char_boundary(end) {
                    end -= 1
                }
                let chunk = &remaining[..end];
                tail.push_str(chunk);
                accepted += chunk.len();
                remaining = &remaining[end..];
                let complete = tail.ends_with('\n') || !remaining.is_empty() || tail.len() >= 4096;
                let text = complete.then(|| std::mem::take(tail));
                if let Some(Block::CodeHeader(_, code)) = state
                    .header
                    .and_then(|part| self.rows.get_mut(first + part))
                    .map(|row| row.block.content_mut())
                {
                    code.push_str(chunk);
                }
                let current_raw = text.as_deref().unwrap_or(&state.tail_raw);
                if let Some(Block::CodeHeader(_, code)) = state
                    .container_header
                    .and_then(|part| self.rows.get_mut(first + part))
                    .map(|row| row.block.content_mut())
                {
                    let body = if continued && state.container_tail.in_code() {
                        Some(current_raw)
                    } else {
                        state.container_tail.code_body(current_raw)
                    };
                    if let Some(body) = body {
                        code.push_str(body.get(state.code_pending_len..).unwrap_or(""));
                        state.code_pending_len = body.len();
                    } else if state.code_pending_len != 0 {
                        code.truncate(code.len().saturating_sub(state.code_pending_len));
                        state.code_pending_len = 0;
                    }
                }
                if complete {
                    state.code_pending_len = 0;
                }
                let Some(text) = text else {
                    let previous = selected_rows(&self.selection, &self.rows, pos, pos + 1);
                    let (block, work) = if state.table_fragments {
                        (
                            state
                                .container_tail
                                .literal_fragment(&state.tail_raw, continued),
                            0,
                        )
                    } else if continued {
                        state.container_tail.preview_fragment(&state.tail_raw)
                    } else {
                        state.container_tail.preview(&state.tail_raw)
                    };
                    #[cfg(test)]
                    {
                        state.tail_parsed_bytes += work;
                    }
                    #[cfg(not(test))]
                    let _ = work;
                    self.rows.get_mut(pos).unwrap().block = block;
                    if let Some(previous) = previous {
                        remap_selection(&mut self.selection, &previous, &self.rows, pos, pos + 1);
                    }
                    break;
                };
                let line = text.strip_suffix('\n').unwrap_or(&text);
                if !text.ends_with('\n') && state.container_tail.in_table() {
                    state.table_fragments = true;
                }
                let fence = line.trim_start();
                let raw_marker = fence
                    .as_bytes()
                    .first()
                    .filter(|&&b| b == b'`' || b == b'~')
                    .copied()
                    .map(|b| (b, fence.bytes().take_while(|c| *c == b).count()))
                    .filter(|(_, n)| *n >= 3 && !continued);
                let replaced = self.rows.remove(pos);
                let mut replacement_start = pos;
                let mut extra_replaced = None;
                let mut mapped_buffer = false;
                if state.fence.is_none() && !continued {
                    let prefix = crate::document::container_prefix(line);
                    let close = state.container.as_ref().is_some_and(|container| {
                        container.fence.is_none()
                            && !prefix
                            && !line.trim().is_empty()
                            && !(line.starts_with(' ') || line.starts_with('\t'))
                            && (container.blank || raw_marker.is_some())
                    });
                    if close {
                        Self::flush_stream(
                            &mut self.rows,
                            first,
                            &mut pos,
                            state,
                            true,
                            &mut self.selection,
                            &replaced,
                        );
                        state.container = None;
                        state.container_tail = Default::default();
                        mapped_buffer = true;
                        replacement_start = pos;
                    }
                    if prefix {
                        state.container.get_or_insert_with(Container::default);
                    }
                    if let Some(container) = &mut state.container {
                        let marker = crate::document::container_fence(line);
                        match (container.fence, marker) {
                            (Some((kind, length)), Some((close, count, true)))
                                if kind == close && count >= length =>
                            {
                                container.fence = None
                            }
                            (None, Some((kind, count, _))) => container.fence = Some((kind, count)),
                            _ => {}
                        }
                        container.blank =
                            container.fence.is_none() && crate::document::container_blank(line);
                    }
                }
                let marker = if state.container.is_some() {
                    None
                } else {
                    raw_marker
                };
                let parts = match (state.fence, marker) {
                    (Some((b, n)), Some((close, count)))
                        if b == close && count >= n && fence[count..].trim().is_empty() =>
                    {
                        if let Some(Block::CodeHeader(_, code)) = state
                            .header
                            .and_then(|part| self.rows.get_mut(first + part))
                            .map(|row| row.block.content_mut())
                        {
                            code.truncate(code.len().saturating_sub(text.len()));
                        }
                        state.fence = None;
                        state.syntax = None;
                        state.header = None;
                        vec![Block::CodeEnd]
                    }
                    (None, Some(key)) => {
                        mapped_buffer = !state.buffer.is_empty();
                        Self::flush_stream(
                            &mut self.rows,
                            first,
                            &mut pos,
                            state,
                            true,
                            &mut self.selection,
                            &replaced,
                        );
                        state.table = None;
                        state.table_layout = None;
                        state.fence = Some(key);
                        let language = fence[key.1..]
                            .split_whitespace()
                            .next()
                            .unwrap_or("")
                            .to_owned();
                        state.syntax = Some(crate::syntax::Code::new(&language));
                        state.header = Some(state.part);
                        vec![Block::CodeHeader(language, String::new())]
                    }
                    (Some(_), _) => state.syntax.as_mut().unwrap().lines(&text),
                    (None, _) => {
                        if let Some(header) = &state.table {
                            let source = format!("{header}{text}");
                            #[cfg(test)]
                            {
                                state.parsed_bytes += source.len();
                            }
                            let mut parsed = markdown(&source);
                            let body = parsed.iter().position(|block| {
                                matches!(block.content(), Block::Table(_, false))
                            });
                            if let Some(body) = body.filter(|body| {
                                !line.trim().is_empty()
                                    && parsed[..*body]
                                        .iter()
                                        .filter(|block| {
                                            !matches!(block.content(), Block::InlineImage { .. })
                                        })
                                        .all(|block| {
                                            matches!(block.content(), Block::Table(_, true))
                                        })
                                    && parsed[body + 1..].iter().all(|block| {
                                        matches!(block.content(), Block::InlineImage { .. })
                                    })
                            }) {
                                parsed.drain(..body);
                                if let Some(layout) = &state.table_layout {
                                    crate::document_table::append(layout, &mut parsed);
                                }
                                parsed
                            } else {
                                state.table = None;
                                state.table_layout = None;
                                state.buffer.push_str(&text);
                                Self::flush_stream(
                                    &mut self.rows,
                                    first,
                                    &mut pos,
                                    state,
                                    line.trim().is_empty(),
                                    &mut self.selection,
                                    &replaced,
                                );
                                mapped_buffer = true;
                                Vec::new()
                            }
                        } else {
                            state.buffer.push_str(&text);
                            let boundary = state.container.is_none()
                                && (line.trim().is_empty() || state.buffer.len() >= 65536);
                            if boundary
                                || state.buffer.len() >= state.next_parse
                                    && (!state.table_fragments || text.ends_with('\n'))
                            {
                                Self::flush_stream(
                                    &mut self.rows,
                                    first,
                                    &mut pos,
                                    state,
                                    boundary,
                                    &mut self.selection,
                                    &replaced,
                                );
                                mapped_buffer = true;
                            } else {
                                let parts = if state.table_fragments {
                                    vec![state.container_tail.literal_fragment(&text, continued)]
                                } else if state.container.is_some() {
                                    (if continued {
                                        state.container_tail.fragment(&text)
                                    } else {
                                        state.container_tail.project(&text)
                                    })
                                    .map(|(blocks, work, replace)| {
                                        #[cfg(test)]
                                        {
                                            state.tail_parsed_bytes += work;
                                        }
                                        #[cfg(not(test))]
                                        let _ = work;
                                        if replace && pos > first + state.start {
                                            let previous = self.rows.remove(pos - 1);
                                            pos -= 1;
                                            state.part -= 1;
                                            replacement_start = pos;
                                            extra_replaced = Some(previous);
                                        }
                                        blocks
                                    })
                                    .unwrap_or_else(|| {
                                        let (blocks, capture) =
                                            crate::document::markdown_stream(&text);
                                        state.container_tail = capture.finish(&blocks);
                                        #[cfg(test)]
                                        {
                                            state.tail_parsed_bytes += text.len();
                                        }
                                        blocks
                                    })
                                } else {
                                    vec![Block::Live(line.to_owned())]
                                };
                                for (index, mut block) in parts.into_iter().enumerate() {
                                    if continued && index == 0 {
                                        block.ensure_markup().join_previous = true;
                                    }
                                    if matches!(block.content(), Block::CodeHeader(..)) {
                                        state.container_header = Some(state.part);
                                    }
                                    self.rows.insert(
                                        pos,
                                        Row {
                                            ordinal,
                                            part: state.part,
                                            block,
                                        },
                                    );
                                    state.part += 1;
                                    pos += 1;
                                }
                            }
                            Vec::new()
                        }
                    }
                };
                for (index, mut block) in parts.into_iter().enumerate() {
                    if continued && index == 0 {
                        block.ensure_markup().join_previous = true;
                    }
                    self.rows.insert(
                        pos,
                        Row {
                            ordinal,
                            part: state.part,
                            block,
                        },
                    );
                    state.part += 1;
                    pos += 1;
                }
                if !mapped_buffer && self.selection.is_some() {
                    let replaced = extra_replaced
                        .into_iter()
                        .chain(std::iter::once(replaced))
                        .collect::<Vec<_>>();
                    remap_selection(
                        &mut self.selection,
                        &replaced,
                        &self.rows,
                        replacement_start,
                        pos,
                    );
                }
                if state.fence.is_some() || marker.is_some() || state.table.is_some() {
                    state.start = state.part;
                }
                self.rows.insert(
                    pos,
                    Row {
                        ordinal,
                        part: state.part,
                        block: Block::Live(String::new()),
                    },
                );
                state.physical_continuation = !text.ends_with('\n');
                if text.ends_with('\n') {
                    state.table_fragments = false;
                }
            }
        }
        if state.part != previous_part {
            self.projection.rows_changed(ordinal, state.part + 1);
        }
        accepted
    }
    fn flush_stream(
        rows: &mut Vector<Row>,
        first: usize,
        pos: &mut usize,
        state: &mut Stream,
        boundary: bool,
        selection: &mut Option<TrackedSelection>,
        tail: &Row,
    ) {
        if state.buffer.is_empty() {
            return;
        }
        let ordinal = tail.ordinal;
        #[cfg(test)]
        {
            state.parsed_bytes += state.buffer.len();
        }
        let blocks = if state.container.is_some() {
            let (blocks, capture) = crate::document::markdown_stream(&state.buffer);
            state.container_tail = capture.finish(&blocks);
            blocks
        } else {
            markdown(&state.buffer)
        };
        let table = state.container.is_none()
            && blocks
                .iter()
                .any(|block| matches!(block.content(), Block::Table(_, true)));
        let table_layout = blocks.iter().rev().find_map(crate::document_table::layout);
        let start = first + state.start;
        let mut selected = selected_rows(selection, rows, start, *pos);
        if selected.is_none() && affects_selection(selection, tail.ordinal, state.start) {
            selected = Some(Vec::new());
        }
        if let Some(selected) = &mut selected {
            selected.push(tail.clone());
        }
        let suffix = (*pos < rows.len()).then(|| rows.split_off(*pos));
        rows.truncate(start);
        state.part = state.start;
        state.container_header = None;
        for block in blocks {
            if matches!(block.content(), Block::CodeHeader(..)) {
                state.container_header = Some(state.part);
            }
            rows.push_back(Row {
                ordinal,
                part: state.part,
                block,
            });
            state.part += 1;
        }
        *pos = rows.len();
        if let Some(suffix) = suffix {
            rows.append(suffix);
        }
        if let Some(selected) = selected {
            remap_selection(selection, &selected, rows, start, *pos);
        }
        if table {
            state.table_layout = table_layout;
            #[cfg(test)]
            {
                state.parsed_bytes += state.buffer.len();
            }
            state.table = pulldown_cmark::Parser::new_ext(
                &state.buffer,
                pulldown_cmark::Options::ENABLE_TABLES,
            )
            .into_offset_iter()
            .find_map(|(event, range)| {
                (range.end >= state.buffer.trim_end().len()
                    && matches!(
                        event,
                        pulldown_cmark::Event::Start(pulldown_cmark::Tag::Table(_))
                    ))
                .then(|| {
                    state.buffer[range.start..]
                        .split_inclusive('\n')
                        .take(2)
                        .collect::<String>()
                })
            })
            .filter(|header| header.len() <= 4096);
            if state.table.is_none() {
                state.table_layout = None;
            }
        }
        if boundary || state.table.is_some() {
            state.buffer.clear();
            state.next_parse = 0;
            state.start = state.part;
            if boundary {
                state.table = None;
                state.table_layout = None;
            }
        } else {
            // Geometric reparsing keeps the total parsed bytes linear in the stream.
            state.next_parse = state.buffer.len().saturating_mul(2).max(128);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn range(start: [u64; 3], a: usize, end: [u64; 3], b: usize) -> cpui::SelectionRange {
        cpui::SelectionRange {
            start: cpui::SelectionPoint {
                order: start,
                byte: a,
            },
            end: cpui::SelectionPoint {
                order: end,
                byte: b,
            },
        }
    }
    fn item(n: u64, streaming: bool, text: &str) -> Item {
        Item {
            id: n.to_string(),
            ordinal: n,
            ts: None,
            turn_id: None,
            kind: ItemKind::AgentMessage {
                text: text.into(),
                streaming,
            },
        }
    }
    fn structured_signature(block: &Block) -> String {
        let mut result = String::new();
        if let Some(layout) = block.markup() {
            for indent in &layout.path {
                result.push_str(&match indent {
                    crate::document::Indent::Quote { .. } => "quote/".into(),
                    crate::document::Indent::List { ordered, item, .. } => {
                        format!("list:{ordered}:{item}/")
                    }
                });
            }
            result.push_str(&format!("{:?}:", layout.markers));
        }
        let text = |runs: &[crate::document::Run]| {
            runs.iter().map(|run| run.text.as_str()).collect::<String>()
        };
        result.push_str(&match block.content() {
            Block::Paragraph(runs, size) => format!("p:{size}:{}", text(runs)),
            Block::CodeHeader(language, code) => format!("code:{language}:{code}"),
            Block::Highlighted(runs) => format!("highlight:{}", text(runs)),
            Block::CodeEnd => "end".into(),
            Block::Table(cells, header) => format!(
                "table:{header}:{}",
                cells
                    .iter()
                    .map(|runs| text(runs))
                    .collect::<Vec<_>>()
                    .join("\t")
            ),
            Block::Live(text) => format!("live:{text}"),
            _ => panic!("Unexpected structured fixture block"),
        });
        result
    }

    #[test]
    fn long_streamed_lists_keep_numbering_and_nested_context_with_a_linear_parse_budget() {
        let mut source = String::from("100. First ordered\n");
        for _ in 0..2500 {
            source.push_str("     continuation 中文 remains in this ordered item\n");
        }
        source.push_str("\n101. Second ordered\n     - Nested bullet\n       - Deep bullet\n\nOutside after list\n\n");
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, ""));
        for line in source.split_inclusive('\n') {
            let split = line
                .char_indices()
                .nth(3)
                .map_or(line.len(), |(index, _)| index);
            timeline.delta("1", &line[..split]);
            timeline.delta("1", &line[split..]);
        }
        assert!(timeline.streaming["1"].parsed_bytes <= source.len() * 5);
        let actual: Vec<_> = timeline
            .rows
            .iter()
            .filter(|row| !matches!(row.block.content(), Block::Live(text) if text.is_empty()))
            .map(|row| structured_signature(&row.block))
            .collect();
        let expected: Vec<_> = markdown(&source).iter().map(structured_signature).collect();
        assert_eq!(actual, expected);
        assert!(
            timeline
                .rows
                .iter()
                .map(|row| row.part)
                .eq(0..timeline.rows.len())
        );
    }

    #[test]
    fn streamed_quote_and_list_tables_keep_container_structure_and_following_paragraphs() {
        for source in [
            "> Opening quote\n>\n> | A | B |\n> | --- | --- |\n> | first | last |\n>\n> Between tables\n>\n> | C | D |\n> | --- | --- |\n> | next | final |\n>\n> Following quote paragraph\n\nOutside\n\n",
            "1. Opening list\n\n   | A | B |\n   | --- | --- |\n   | first | last |\n\n   Following list paragraph\n\n2. Second list\n\nOutside\n\n",
            "> 1. Opening nested item\n>\n>    ```rust\n>    let value = 1;\n>    ```\n>\n>    | A | B |\n>    | --- | --- |\n>    | first | last |\n>\n>    Following nested paragraph\n\nOutside\n\n",
        ] {
            let mut timeline = Timeline::default();
            timeline.set(item(1, true, ""));
            for line in source.split_inclusive('\n') {
                for chunk in line.as_bytes().chunks(3) {
                    timeline.delta("1", std::str::from_utf8(chunk).unwrap());
                }
                if timeline.streaming["1"].container.is_some() {
                    assert!(
                        timeline.streaming["1"].table.is_none(),
                        "A container must not use the top-level header-only fast path"
                    );
                }
            }
            let actual: Vec<_> = timeline
                .rows
                .iter()
                .filter(|row| !matches!(row.block.content(), Block::Live(text) if text.is_empty()))
                .map(|row| structured_signature(&row.block))
                .collect();
            let expected: Vec<_> = markdown(source).iter().map(structured_signature).collect();
            assert_eq!(actual, expected, "{source}");
            assert!(timeline.streaming["1"].parsed_bytes <= source.len() * 6);
            timeline.set(item(1, false, source));
            assert_eq!(
                timeline
                    .rows
                    .iter()
                    .map(|row| structured_signature(&row.block))
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }

    #[test]
    fn released_softbreak_selection_maps_the_original_prefix_without_jumping_to_repeated_text() {
        for repeated in [false, true] {
            let mut timeline = Timeline::default();
            timeline.set(item(1, true, ""));
            timeline.delta("1", "alpha\n");
            timeline.delta("1", "beta");
            let selected = range([1, 0, 0], 0, [1, 1, 0], 4);
            timeline.selection_update(Some((selected, false)), None);
            assert_eq!(
                timeline.selection_snapshot.as_ref().unwrap().1,
                "alpha\nbeta"
            );
            let source = if repeated {
                "alpha\nbeta\n\nalpha\nbeta"
            } else {
                "alpha\nbeta"
            };
            timeline.set(item(1, false, source));
            let (mapped, copied) =
                timeline.selection_update(Some((selected, false)), Some(selected));
            // The canonical form now contains the same newline as the live text.
            // The selection must stay on the first occurrence even with a repeated suffix.
            assert_eq!(mapped, Some(Some(range([1, 0, 0], 0, [1, 0, 0], 10))));
            assert_eq!(copied.as_deref(), Some("alpha\nbeta"));
            assert_eq!(timeline.selection_snapshot_builds, 1);
        }
    }

    #[test]
    fn structured_list_and_quoted_table_selection_uses_only_body_utf8_bytes() {
        let mut timeline = Timeline::default();
        timeline.set(item(1, false, "100. 中文 body\n101. Last body\n\n> | Left | Right |\n> | --- | --- |\n> | first | last |\n"));
        let body = timeline
            .rows
            .iter()
            .find(|row| matches!(row.block.content(), Block::Table(_, false)))
            .unwrap()
            .part as u64;
        let selected = range([1, 0, 0], 3, [1, body, 1], 4);
        assert_eq!(
            timeline.selection_text(selected),
            "文 body\nLast body\nLeft\tRight\nfirst\tlast"
        );
    }

    #[test]
    fn container_tail_projects_numbering_quotes_code_and_tables_before_the_next_canonical_parse() {
        let seed = format!("3. {}\n", "seed ".repeat(40));
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, &seed));
        timeline.streaming.get_mut("1").unwrap().next_parse = usize::MAX;
        let canonical = timeline.streaming["1"].parsed_bytes;
        timeline.delta("1", "99. **Second 中文**\n");
        let row = timeline.rows.iter().find(|row| matches!(row.block.content(), Block::Paragraph(runs, _) if runs.iter().any(|run| run.text == "Second 中文"))).unwrap();
        assert_eq!(
            row.block.markup().unwrap().markers[0].kind,
            crate::document::MarkerKind::Ordered(4)
        );
        assert!(
            matches!(row.block.content(), Block::Paragraph(runs, _) if runs.iter().all(|run| run.bold))
        );
        timeline.delta("1", "   - Nested\n     continuation 中文\n");
        assert!(
            timeline
                .rows
                .iter()
                .any(|row| row
                    .block
                    .markup()
                    .is_some_and(|layout| layout.path.len() == 2
                        && layout.markers.iter().any(
                            |marker| marker.kind == crate::document::MarkerKind::Bullet(false)
                        )))
        );
        assert_eq!(timeline.streaming["1"].parsed_bytes, canonical);

        let seed = format!("> {}\n", "seed ".repeat(40));
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, &seed));
        timeline.streaming.get_mut("1").unwrap().next_parse = usize::MAX;
        let canonical = timeline.streaming["1"].parsed_bytes;
        for delta in [
            "> **Quoted 中文**\n",
            ">\n",
            "> ```rust\n",
            "> let value = ",
            "1;\n",
            "> ```\n",
            ">\n",
            "> | Left | Right |\n",
            "> | --- | --- |\n",
            "> | first | last |\n",
        ] {
            timeline.delta("1", delta);
        }
        assert!(timeline.rows.iter().any(|row| matches!(row.block.content(), Block::CodeHeader(language, code) if language == "rust" && code == "let value = 1;\n")));
        assert!(timeline.rows.iter().any(|row| matches!(row.block.content(), Block::Highlighted(runs) if runs.iter().any(|run| run.role.is_some_and(|role| role > 0)))));
        assert_eq!(
            timeline
                .rows
                .iter()
                .filter(|row| matches!(row.block.content(), Block::CodeEnd))
                .count(),
            1
        );
        assert_eq!(
            timeline
                .rows
                .iter()
                .filter(|row| matches!(row.block.content(), Block::Table(..)))
                .count(),
            2
        );
        assert!(
            timeline
                .rows
                .iter()
                .filter(|row| !matches!(row.block.content(), Block::Live(text) if text.is_empty()))
                .all(|row| row.block.markup().is_some_and(|layout| matches!(
                    layout.path.first(),
                    Some(crate::document::Indent::Quote { .. })
                )))
        );
        assert!(!timeline.rows.iter().any(|row| matches!(row.block.content(), Block::Live(text) if text.contains('>') || text.contains("```"))));
        assert_eq!(timeline.streaming["1"].parsed_bytes, canonical);
        let last = timeline
            .rows
            .iter()
            .rev()
            .find_map(|row| crate::document_table::layout(&row.block))
            .unwrap();
        timeline.delta("1", ">\n> outside | prose\n");
        assert!(timeline.rows.iter().any(|row| matches!(row.block.content(), Block::Paragraph(runs, _) if runs.iter().any(|run| run.text == "outside | prose"))));
        assert!(!timeline.rows.iter().any(|row| matches!(row.block.content(), Block::Table(cells, _) if cells.iter().flatten().any(|run| run.text.contains("outside")))));
        assert!(last.is_last());
    }

    #[test]
    fn bounded_partial_container_projection_preserves_raw_chunks_and_frozen_utf8_copy() {
        let seed = format!("> {}\n", "seed ".repeat(40));
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, &seed));
        timeline.streaming.get_mut("1").unwrap().next_parse = usize::MAX;
        for delta in ["> `", "中文", " target"] {
            timeline.delta("1", delta);
        }
        let row = timeline.rows.back().unwrap();
        let part = row.part as u64;
        assert!(row.block.markup().is_some());
        let text: String = match row.block.content() {
            Block::Paragraph(runs, _) => runs.iter().map(|run| run.text.as_str()).collect(),
            _ => panic!("Partial quote should use the same parser"),
        };
        let start = text.find("中文").unwrap();
        let selected = range([1, part, 0], start, [1, part, 0], text.len());
        timeline.selection_update(Some((selected, false)), None);
        timeline.delta("1", "`\n");
        let (_, copied) = timeline.selection_update(Some((selected, false)), Some(selected));
        assert_eq!(copied.as_deref(), Some("中文 target"));
        assert!(
            timeline.streaming["1"]
                .buffer
                .ends_with("> `中文 target`\n")
        );
        assert!(timeline.streaming["1"].tail_raw.is_empty());
        let canonical = timeline.streaming["1"].parsed_bytes;
        let updates = 128;
        let before = timeline.streaming["1"].tail_parsed_bytes;
        for _ in 0..updates {
            timeline.delta("1", "> x\n");
        }
        assert_eq!(timeline.streaming["1"].parsed_bytes, canonical);
        assert!(timeline.streaming["1"].tail_parsed_bytes - before <= updates * 24_576);
    }

    #[test]
    fn forced_utf8_container_fragments_keep_one_physical_code_line_and_exact_copy_before_canonical_reparse()
     {
        let seed = format!("> {}\n> ```rust\n", "seed ".repeat(40));
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, &seed));
        timeline.streaming.get_mut("1").unwrap().next_parse = usize::MAX;
        let parsed = timeline.streaming["1"].parsed_bytes;
        let prefix = format!("> {}", "a".repeat(4093));
        assert_eq!(prefix.len(), 4095);
        timeline.delta("1", &prefix);
        timeline.delta("1", "中文");
        timeline.delta("1", "```still the same physical line\n");
        let expected = format!("{}中文```still the same physical line\n", "a".repeat(4093));
        let header = timeline
            .rows
            .iter()
            .find(|row| matches!(row.block.content(), Block::CodeHeader(..)))
            .unwrap();
        assert!(matches!(header.block.content(), Block::CodeHeader(_, text) if text == &expected));
        assert_eq!(timeline.streaming["1"].parsed_bytes, parsed);
        assert_eq!(
            timeline
                .rows
                .iter()
                .filter(|row| matches!(row.block.content(), Block::CodeEnd))
                .count(),
            0
        );
        let code: Vec<_> = timeline
            .rows
            .iter()
            .filter(|row| matches!(row.block.content(), Block::Highlighted(..)))
            .collect();
        assert!(code.len() >= 2);
        assert!(
            code.iter()
                .all(|row| row.block.markup().is_some_and(|layout| matches!(
                    layout.path.first(),
                    Some(crate::document::Indent::Quote { .. })
                )))
        );
        let selected = range(
            [1, code[0].part as u64, 0],
            0,
            [1, code.last().unwrap().part as u64, 0],
            usize::MAX,
        );
        assert_eq!(
            timeline.selection_text(selected),
            expected.trim_end_matches('\n')
        );
        assert!(
            timeline.streaming["1"]
                .buffer
                .ends_with(&format!("{prefix}中文```still the same physical line\n"))
        );
    }

    #[test]
    fn a_table_candidate_cannot_replace_intro_text_in_a_canonical_multi_line_paragraph() {
        let mut source = String::from("> intro must survive\n> | ");
        source.push_str(&"long header ".repeat(30));
        source.push_str("| B |\n");
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, &source));
        timeline.streaming.get_mut("1").unwrap().next_parse = usize::MAX;
        timeline.delta("1", "> | --- | --- |\n");
        assert!(timeline.rows.iter().any(|row| matches!(row.block.content(), Block::Paragraph(runs, _) if runs.iter().any(|run| run.text.contains("intro must survive")))));
    }

    #[test]
    fn forced_table_cell_fragments_keep_exact_text_without_committing_synthetic_rows_or_tabs() {
        let seed = format!("> {}\n> | A | B |\n> | --- | --- |\n", "seed ".repeat(40));
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, &seed));
        timeline.streaming.get_mut("1").unwrap().next_parse = usize::MAX;
        let parsed = timeline.streaming["1"].parsed_bytes;
        timeline.delta("1", &format!("> | {}中文 | tail |\n", "a".repeat(6000)));
        assert_eq!(timeline.streaming["1"].parsed_bytes, parsed);
        assert!(
            !timeline
                .rows
                .iter()
                .any(|row| matches!(row.block.content(), Block::Table(_, false)))
        );
        let fragments: Vec<_> = timeline
            .rows
            .iter()
            .filter(|row| matches!(row.block.content(), Block::Live(text) if !text.is_empty()))
            .collect();
        assert!(fragments.len() >= 2);
        let last = fragments.last().unwrap();
        let Block::Live(text) = last.block.content() else {
            unreachable!()
        };
        let end = text.find(" | tail").unwrap();
        let selected = range(
            [1, fragments[0].part as u64, 0],
            2,
            [1, last.part as u64, 0],
            end,
        );
        assert_eq!(
            timeline.selection_text(selected),
            format!("{}中文", "a".repeat(6000))
        );
        assert!(
            timeline.streaming["1"]
                .buffer
                .ends_with(&format!("> | {}中文 | tail |\n", "a".repeat(6000)))
        );
        timeline.delta("1", "> | short | row |\n");
        assert_eq!(timeline.streaming["1"].parsed_bytes, parsed);
        let rows: Vec<_> = timeline
            .rows
            .iter()
            .filter(|row| matches!(row.block.content(), Block::Table(_, false)))
            .collect();
        assert_eq!(rows.len(), 1);
        assert!(
            matches!(rows[0].block.content(), Block::Table(cells, false) if cells[0].iter().map(|run| run.text.as_str()).collect::<String>() == "short")
        );
        assert!(
            crate::document_table::layout(&rows[0].block)
                .unwrap()
                .is_last()
        );
    }
    #[test]
    fn resolved_history_does_not_accumulate_in_the_pending_request_index() {
        let mut timeline = Timeline {
            inline_requests: true,
            ..Default::default()
        };
        for ordinal in 0..1000 {
            let mut request = item(ordinal, false, "");
            request.kind = ItemKind::Request(serde_json::from_value(serde_json::json!({"requestId":ordinal.to_string(),"title":"approval","body":{"type":"permission","options":[]},"resolution":{"type":"cancelled"}})).unwrap());
            timeline.set(request);
        }
        assert!(timeline.requests.is_empty());
        let mut request = item(1000, false, "");
        request.kind = ItemKind::Request(serde_json::from_value(serde_json::json!({"requestId":"pending","title":"approval","body":{"type":"permission","options":[]},"resolution":null})).unwrap());
        timeline.set(request.clone());
        assert_eq!(timeline.requests.len(), 1);
        assert!(matches!(
            timeline.rows.back().unwrap().block,
            Block::Request(_)
        ));
        if let ItemKind::Request(request) = &mut request.kind {
            request.resolution = Some(arco_proto::RequestResolution::Cancelled);
        }
        timeline.set(request);
        assert!(timeline.requests.is_empty());
        assert!(
            matches!(&timeline.rows.back().unwrap().block, Block::Note(text) if text == "approval · Cancelled")
        );
    }
    #[test]
    fn only_the_streamed_line_the_text_arrives_at_keeps_the_caret() {
        use crate::CodeLine;
        let live = |text: &str| Block::Live(text.into());
        let line = |previous: Option<&str>, current: &str, next: Option<&str>| {
            let (previous, next) = (previous.map(live), next.map(live));
            CodeLine::of(previous.as_ref(), &live(current), next.as_ref(), None)
        };
        assert!(line(None, "alpha\n", Some("b\n")) == CodeLine::Quiet);
        assert!(line(Some("alpha\n"), "b\n", Some("")) == CodeLine::Quiet);
        assert!(line(Some("b\n"), "", None) == CodeLine::Last);
        assert!(line(None, "Hel", Some("")) == CodeLine::Last);
        assert!(line(Some("Hel"), "", None) == CodeLine::Quiet);
    }
    #[test]
    fn find_skips_previous_code_bodies_once_and_opens_only_the_matching_fold() {
        let mut timeline = Timeline::default();
        timeline.set(item(1, false, &"earlier\n\n".repeat(256)));
        let fence = format!("```text\n{}match\n```\n\n", "body\n".repeat(30));
        timeline.set(item(2, false, &format!("{}after match", fence.repeat(64))));
        let part = timeline.find_part(2, "match", 63);
        let point = [2, part as u64, 0];
        assert_eq!(timeline.selection_text(range(point, 0, point, 5)), "match");
        assert_eq!(
            timeline
                .rows
                .iter()
                .filter(|row| matches!(row.block.content(), Block::CodeFold(0)))
                .count(),
            1
        );
        let after = timeline.find_part(2, "match", 64);
        assert!(after > part);
        let point = [2, after as u64, 0];
        assert_eq!(
            timeline.selection_text(range(point, 0, point, 11)),
            "after match"
        );
    }

    #[test]
    fn opening_earlier_code_preserves_later_folds_across_final_snapshots() {
        let mut t = Timeline::default();
        let short = "```text\nshort\n```\n\n";
        let long = format!("```text\n{}match\n```\n\n", "body\n".repeat(30));
        let source = format!("{short}{long}{short}{long}{long}");
        t.set(item(1, false, &source));
        t.find_part(1, "match", 2);
        t.find_part(1, "match", 0);
        t.set(item(1, false, &source));
        let expanded: Vec<_> = t
            .rows
            .iter()
            .filter_map(|row| match row.block.content() {
                Block::CodeFold(hidden) => Some(*hidden == 0),
                _ => None,
            })
            .collect();
        assert_eq!(expanded, [true, false, true]);
    }

    #[test]
    fn find_parts_follow_each_occurrence_and_open_folded_code() {
        let mut timeline = Timeline::default();
        let code: String = (0..30)
            .map(|line| {
                if line == 25 {
                    "let beta = 1;\n".to_owned()
                } else {
                    format!("line {line}\n")
                }
            })
            .collect();
        timeline.set(item(
            1,
            false,
            &format!("Beta and beta.\n\nNo match.\n\n```rust\n{code}```\n"),
        ));
        assert_eq!(timeline.find_part(1, "BETA", 0), 0);
        assert_eq!(timeline.find_part(1, "beta", 1), 0);
        let part = timeline.find_part(1, "beta", 2);
        assert!(matches!(
            timeline.rows[part].block.content(),
            Block::Highlighted(runs)
                if runs.iter().map(|run| run.text.as_str()).collect::<String>() == "let beta = 1;"
        ));
        assert_eq!(timeline.find_part(1, "beta", 3), 0);
        assert_eq!(timeline.find_part(2, "beta", 0), 0);
    }
    #[test]
    fn a_final_image_preview_moves_the_selection_to_its_actual_text_row() {
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, ""));
        for delta in ["intro\n", "![art](a.png)\n", "target line"] {
            timeline.delta("1", delta);
        }
        let selected = range([1, 2, 0], 0, [1, 2, 0], 6);
        assert_eq!(timeline.selection_text(selected), "target");
        timeline.track_selection(Some(selected));
        timeline.set(item(1, false, "intro\n![art](a.png)\ntarget line"));
        let mapped = timeline.track_selection(Some(selected)).unwrap().unwrap();
        assert_eq!(mapped.start.order, [1, 0, 0]);
        assert_eq!(mapped.start.byte, 10);
        assert_eq!(timeline.selection_text(mapped), "target");
        assert_eq!(timeline.track_selection(Some(mapped)), None);
    }
    #[test]
    fn completing_the_selected_current_tail_preserves_its_preexisting_byte_offsets() {
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, ""));
        timeline.delta("1", "prefix target");
        let selected = range([1, 0, 0], 7, [1, 0, 0], 13);
        assert_eq!(timeline.selection_text(selected), "target");
        timeline.track_selection(Some(selected));
        timeline.delta("1", "\n");
        let mapped = timeline
            .track_selection(Some(selected))
            .flatten()
            .unwrap_or(selected);
        assert_eq!(timeline.selection_text(mapped), "target");
        assert_ne!(mapped.start, mapped.end);
    }
    #[test]
    fn a_selected_utf8_tail_survives_a_zero_byte_chunk_at_the_4096_byte_limit() {
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, ""));
        let prefix = format!("{} 中文 target", "x".repeat(4081));
        assert_eq!(prefix.len(), 4095);
        timeline.delta("1", &prefix);
        let selected = range([1, 0, 0], 4082, [1, 0, 0], 4095);
        assert_eq!(timeline.selection_text(selected), "中文 target");
        timeline.track_selection(Some(selected));
        timeline.delta("1", "中");
        let mapped = timeline
            .track_selection(Some(selected))
            .flatten()
            .unwrap_or(selected);
        assert_eq!(timeline.selection_text(mapped), "中文 target");
        assert_ne!(mapped.start, mapped.end);
        assert!(
            matches!(timeline.rows.back().unwrap().block.content(), Block::Live(text) if text == "中")
        );
        timeline.set(item(1, false, &format!("{prefix}中")));
        let mapped = timeline
            .track_selection(Some(mapped))
            .flatten()
            .unwrap_or(mapped);
        assert_eq!(timeline.selection_text(mapped), "中文 target");
    }
    #[test]
    fn reparsing_live_markdown_maps_utf8_bytes_without_reusing_raw_marker_offsets() {
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, ""));
        timeline.delta("1", "intro\n");
        timeline.delta("1", "**bold** 中文 target\n");
        let selected = range([1, 1, 0], 9, [1, 1, 0], 22);
        assert_eq!(timeline.selection_text(selected), "中文 target");
        timeline.track_selection(Some(selected));
        timeline.delta("1", "\n");
        let mapped = timeline.track_selection(Some(selected)).unwrap().unwrap();
        assert_eq!(mapped.start.byte, 11);
        assert_eq!(timeline.selection_text(mapped), "中文 target");
        timeline.set(item(1, false, "intro\n**bold** 中文 target\n\n"));
        let mapped = timeline
            .track_selection(Some(mapped))
            .flatten()
            .unwrap_or(mapped);
        assert_eq!(timeline.selection_text(mapped), "中文 target");
    }
    #[test]
    fn a_cross_code_and_table_selection_survives_the_identical_final_snapshot() {
        let source =
            "lead\n\n```rust\nlet 中文 = 1;\n```\n\n| A | B |\n| --- | --- |\n| first | last |\n\n";
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, ""));
        for line in source.split_inclusive('\n') {
            timeline.delta("1", line);
        }
        let code = timeline.rows.iter().find(|row| matches!(row.block.content(),Block::Highlighted(runs) if runs.iter().any(|run|run.text.contains("中文")))).unwrap().part as u64;
        let table = timeline
            .rows
            .iter()
            .find(|row| matches!(row.block.content(), Block::Table(_, false)))
            .unwrap()
            .part as u64;
        let selected = range([1, code, 0], 4, [1, table, 1], 4);
        let expected = timeline.selection_text(selected);
        assert!(expected.contains("中文 = 1;\nA\tB\nfirst\tlast"));
        timeline.track_selection(Some(selected));
        timeline.set(item(1, false, source));
        let mapped = timeline
            .track_selection(Some(selected))
            .flatten()
            .unwrap_or(selected);
        assert_eq!(timeline.selection_text(mapped), expected);
    }
    #[test]
    fn ambiguous_repartition_detaches_instead_of_selecting_a_different_occurrence() {
        assert_eq!(
            matching_selection("`target`", "target\n`target`", 1, 7),
            None
        );
        assert_eq!(matching_selection("`aa`", "aaa", 1, 3), None);
        assert_eq!(
            matching_selection("`target`", "`target`\ntarget", 1, 7),
            Some(1)
        );
        assert_eq!(
            matching_selection("old target old", "new target new target new", 4, 10),
            None
        );
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, ""));
        timeline.delta("1", "**changing\n");
        let selected = range([1, 0, 0], 0, [1, 0, 0], 2);
        timeline.track_selection(Some(selected));
        timeline.delta("1", "text**\n\n");
        assert_eq!(timeline.track_selection(Some(selected)), Some(None));
    }
    #[test]
    fn a_pending_cross_message_copy_uses_its_completed_gesture_snapshot_after_detachment() {
        let mut timeline = Timeline::default();
        let mut first = item(1, false, "");
        first.kind = ItemKind::UserMessage {
            content: vec![arco_proto::ContentBlock::Text {
                text: "first original".into(),
            }],
        };
        timeline.set(first.clone());
        timeline.set(item(2, false, "second original"));
        let selected = range([1, 0, 0], 0, [2, 0, 0], 15);
        assert_eq!(
            timeline.selection_update(Some((selected, false)), None),
            (None, None)
        );
        assert_eq!(timeline.selection_snapshot_builds, 1);
        first.kind = ItemKind::UserMessage {
            content: vec![arco_proto::ContentBlock::Text {
                text: "first replacement".into(),
            }],
        };
        timeline.set(first);
        let (mapped, copied) = timeline.selection_update(Some((selected, false)), Some(selected));
        assert_eq!(mapped, Some(None));
        assert_eq!(copied.as_deref(), Some("first original\nsecond original"));
        assert_eq!(timeline.selection_snapshot_builds, 1);
    }
    #[test]
    fn completed_selection_snapshots_are_not_rebuilt_during_drag_append_or_programmatic_remap() {
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, ""));
        for delta in ["intro\n", "![art](a.png)\n", "target line"] {
            timeline.delta("1", delta);
        }
        let selected = range([1, 2, 0], 0, [1, 2, 0], 6);
        for _ in 0..32 {
            timeline.selection_update(Some((selected, true)), None);
        }
        assert_eq!(timeline.selection_snapshot_builds, 0);
        timeline.selection_update(Some((selected, false)), None);
        let pointer = timeline.selection_snapshot.as_ref().unwrap().1.as_ptr();
        for _ in 0..32 {
            timeline.delta("1", " append");
            timeline.selection_update(Some((selected, false)), None);
        }
        assert_eq!(timeline.selection_snapshot_builds, 1);
        timeline.set(item(
            1,
            false,
            &format!("intro\n![art](a.png)\ntarget line{}", " append".repeat(32)),
        ));
        let (mapped, copy) = timeline.selection_update(Some((selected, false)), Some(selected));
        let mapped = mapped.unwrap().unwrap();
        assert_eq!(mapped.start.order, [1, 0, 0]);
        assert_eq!(mapped.start.byte, 10);
        assert_eq!(copy.as_deref(), Some("target"));
        assert_eq!(
            timeline.selection_snapshot.as_ref().unwrap().1.as_ptr(),
            pointer
        );
        timeline.selection_update(Some((mapped, false)), None);
        assert_eq!(timeline.selection_snapshot_builds, 1);
    }
    #[cfg(windows)]
    #[test]
    fn the_shared_document_hook_copies_the_old_cross_message_text_before_clearing_a_failed_map() {
        struct Page {
            timeline: Timeline,
            first: String,
            first_rect: cpui::Rect,
            last_rect: cpui::Rect,
        }
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                ui.column().p(20).gap(12).children(|ui| {
                    ui.selection_block("copy-regression", [1, 0, 0], |ui| {
                        self.first_rect =
                            ui.text(&self.first).w(320).selectable().response().rect();
                    });
                    ui.selection_block("copy-regression", [2, 0, 0], |ui| {
                        self.last_rect = ui
                            .text("second original")
                            .w(320)
                            .selectable()
                            .response()
                            .rect();
                    });
                });
                self.timeline.sync_document_selection(ui, "copy-regression");
            }
        }
        let mut timeline = Timeline::default();
        let mut first = item(1, false, "");
        first.kind = ItemKind::UserMessage {
            content: vec![arco_proto::ContentBlock::Text {
                text: "first original".into(),
            }],
        };
        timeline.set(first.clone());
        timeline.set(item(2, false, "second original"));
        let mut driver = crate::test_driver::Driver::new(Page {
            timeline,
            first: "first original".into(),
            first_rect: cpui::Rect::new(0., 0., 0., 0.),
            last_rect: cpui::Rect::new(0., 0., 0., 0.),
        });
        let start = driver.app.first_rect;
        let end = driver.app.last_rect;
        driver.ctx.input.pointer = Some((start.x + 0.1, start.y + start.h / 2.));
        (driver.ctx.input.pressed, driver.ctx.input.down) = (true, true);
        driver.frame();
        driver.ctx.input.pointer = Some((end.x + end.w + 20., end.y + end.h / 2.));
        driver.frame();
        (driver.ctx.input.released, driver.ctx.input.down) = (true, false);
        driver.frame();
        assert_eq!(
            driver.app.timeline.selection_snapshot.as_ref().unwrap().1,
            "first original\nsecond original"
        );
        driver.app.first = "first replacement".into();
        first.kind = ItemKind::UserMessage {
            content: vec![arco_proto::ContentBlock::Text {
                text: driver.app.first.clone(),
            }],
        };
        driver.app.timeline.set(first);
        driver.ctx.input.keys.push(cpui::Key::Copy);
        let first_copy = driver.frame().clipboard;
        let second_copy = driver.frame().clipboard;
        assert_eq!(
            first_copy.or(second_copy).as_deref(),
            Some("first original\nsecond original")
        );
        assert_eq!(driver.frame().clipboard, None);
    }
    #[test]
    fn prepend_and_interleaved_deltas_keep_stable_older_keys() {
        let mut t = Timeline::default();
        t.set(item(9, true, ""));
        t.set(item(10, true, ""));
        t.delta("9", "**first**\n");
        t.set(item(3, false, "history"));
        t.delta("10", "独");
        t.delta("9", &"中".repeat(3000));
        t.delta("10", "立");
        assert!(t.rows.iter().map(|r| (r.ordinal, r.part)).is_sorted());
        assert!(matches!(&t.rows.back().unwrap().block,Block::Live(v) if v=="独立"));
        t.set(item(9, false, "completed"));
        assert_eq!(t.rows.len(), 3);
        assert_eq!((t.rows[0].ordinal, t.rows[0].part), (3, 0));
    }
    #[test]
    fn copying_across_markdown_and_code_preserves_utf8_without_fence_controls() {
        let mut timeline = Timeline::default();
        timeline.set(item(1, false, "中文 alpha"));
        timeline.set(item(2, false, "```rust\nlet n = 2;\n```"));
        let range = cpui::SelectionRange {
            start: cpui::SelectionPoint {
                order: [1, 0, 0],
                byte: 3,
            },
            end: cpui::SelectionPoint {
                order: [2, 1, 0],
                byte: 3,
            },
        };
        assert_eq!(timeline.selection_text(range), "文 alpha\nlet");
    }
    #[test]
    fn streamed_blocks_keep_cross_line_markdown_context_before_the_final_snapshot() {
        let mut t = Timeline::default();
        t.set(item(1, true, ""));
        for delta in [
            "**中文\n",
            "second**\n",
            "\n",
            "$$\n",
            "x^2 +\n",
            "y^2\n",
            "$$\n",
            "\n",
        ] {
            t.delta("1", delta);
        }
        assert!(t.rows.iter().any(|r| matches!(r.block.content(),Block::Paragraph(runs,_) if runs.iter().any(|run| run.bold && run.text.contains("second")))));
        assert!(t.rows.iter().any(
            |r| matches!(r.block.content(),Block::Formula(src) if src.contains("x^2") && src.contains("y^2"))
        ));
        assert!(t.rows.iter().map(|r| r.part).eq(0..t.rows.len()));
    }
    #[test]
    fn streamed_tables_and_code_rows_render_incrementally_with_copy_and_highlighting() {
        let mut t = Timeline::default();
        t.set(item(1, true, ""));
        for delta in [
            "| one | two |\n",
            "| --- | --- |\n",
            "| **value** | $x$ |\n",
            "\n",
            "```rust\n",
            "let value = 42;\n",
            "```\n",
        ] {
            t.delta("1", delta);
        }
        assert!(
            t.rows
                .iter()
                .any(|r| matches!(r.block.content(),Block::Table(cells,true) if cells.len()==2))
        );
        assert!(t.rows.iter().any(|r| matches!(r.block.content(),Block::Table(cells,false) if cells[0].iter().any(|r| r.bold) && cells[1].iter().any(|r| r.math))));
        assert!(t.rows.iter().any(|r| matches!(r.block.content(),Block::CodeHeader(lang,text) if lang=="rust" && text=="let value = 42;\n")));
        assert!(t.rows.iter().any(|r| matches!(r.block.content(),Block::Highlighted(runs) if runs.iter().any(|run| run.role.is_some_and(|role| role>0)))));
        assert!(
            t.rows
                .iter()
                .any(|r| matches!(r.block.content(), Block::CodeEnd))
        );
    }
    #[test]
    fn prepared_user_markdown_copies_whole_source_and_partial_rendered_utf8() {
        let mut message = item(1, false, "");
        let source = "See [文档](https://example.com) and `代码`";
        message.kind = ItemKind::UserMessage {
            content: vec![arco_proto::ContentBlock::Text {
                text: source.into(),
            }],
        };
        let prepared = prepare_history(&message);
        assert_eq!(prepared.user_spans[0].2.len(), 2);
        let mut timeline = Timeline::default();
        timeline.set_history(message, prepared);
        let copy = |a, b| timeline.selection_text(range([1, 0, 0], a, [1, 0, 0], b));
        assert_eq!(copy(4, "See 文档".len()), "文档");
        assert_eq!(copy("See 文档 and ".len(), usize::MAX), "代码");
        assert_eq!(copy(0, "See 文档 and 代码".len()), source);
    }

    #[test]
    fn prepared_final_preserves_selection_after_a_fold_and_replacement() {
        let source = format!(
            "```text\n{}```\n\nunique target\n\n{}",
            "line\n".repeat(120),
            "body ".repeat(1000)
        );
        let mut timeline = Timeline::default();
        timeline.set(item(1, false, &source));
        let target = timeline.find_part(1, "unique target", 0);
        let selected = range([1, target as u64, 0], 0, [1, target as u64, 0], 13);
        timeline.track_selection(Some(selected));
        let control = timeline
            .rows
            .iter()
            .find(|row| matches!(row.block.content(), Block::CodeFold(_)))
            .unwrap()
            .part;
        timeline.toggle_code(1, control);
        let expanded = timeline.track_selection(Some(selected)).unwrap().unwrap();
        assert_eq!(timeline.selection_text(expanded), "unique target");
        timeline.set_live(item(1, false, &source));
        let waker = cpui::Waker::new(|| {});
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while timeline.has_pending_final() {
            assert!(std::time::Instant::now() < deadline);
            timeline.poll_final_messages(&waker);
            std::thread::yield_now();
        }
        assert!(
            timeline
                .rows
                .iter()
                .any(|row| matches!(row.block.content(), Block::CodeFold(0)))
        );
        assert_eq!(timeline.track_selection(Some(expanded)), None);
        assert_eq!(timeline.selection_text(expanded), "unique target");
    }

    #[test]
    fn live_tool_summary_runs_off_thread_and_keeps_output_during_alignment() {
        use arco_proto::ToolContent;
        let mut timeline = Timeline::default();
        let waker = cpui::Waker::new(|| {});
        let mut call: arco_proto::ToolCall = serde_json::from_value(serde_json::json!({
            "callId":"1", "kind":"execute", "title":"fixture", "status":"completed",
            "content":[], "locations":[], "childThreadIds":[]
        }))
        .unwrap();
        assert!(!defer_tool_summary(&call));
        call.content.push(ToolContent::Diff {
            path: "file".into(),
            old_text: Some("before\n".repeat(1200)),
            new_text: Some("after\n".repeat(1200)),
            unified: None,
        });
        let mut update = item(1, false, "");
        update.kind = ItemKind::ToolCall(call);
        timeline.set_live(update.clone());
        assert!(timeline.has_pending_final());
        timeline.delta("1", "early ");
        timeline.poll_final_messages(&waker);
        timeline.delta("1", "late");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while timeline.has_pending_final() {
            assert!(std::time::Instant::now() < deadline);
            timeline.poll_final_messages(&waker);
            std::thread::yield_now();
        }
        let tool = &timeline.tools["1"];
        assert_eq!(tool.summary(), (1200, 1200));
        assert!(
            matches!(tool.call.content.last(), Some(ToolContent::Text { text }) if text == "early late")
        );
        timeline.set_live(update);
        timeline.poll_final_messages(&waker);
        timeline.set_live(item(1, false, "newer"));
        assert!(!timeline.has_pending_final());
    }

    #[test]
    fn large_final_messages_keep_the_stream_until_ready_and_discard_stale_results() {
        let mut timeline = Timeline::default();
        let waker = cpui::Waker::new(|| {});
        timeline.set(item(1, true, "still visible"));
        timeline.set_live(item(1, false, &"old ".repeat(2000)));
        timeline.poll_final_messages(&waker);
        assert!(timeline.has_stream("1"));
        timeline.set_live(item(1, false, &"replacement ".repeat(500)));
        timeline.poll_final_messages(&waker);
        timeline.delta("1", "suffix");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while timeline.has_pending_final() {
            assert!(std::time::Instant::now() < deadline);
            timeline.poll_final_messages(&waker);
            std::thread::yield_now();
        }
        assert!(!timeline.has_stream("1"));
        let final_text = timeline.selection_text(range([1, 0, 0], 0, [1, 1, 0], 0));
        assert_eq!(final_text, "replacement ".repeat(500) + "suffix");
        timeline.set_live(item(1, false, &"obsolete ".repeat(750)));
        timeline.poll_final_messages(&waker);
        let newer = item(1, false, "fresh");
        let parsed = prepare_history(&newer);
        timeline.set_history(newer, parsed);
        assert!(!timeline.has_pending_final());
        assert_eq!(
            timeline.selection_text(range([1, 0, 0], 0, [1, 1, 0], 0)),
            "fresh"
        );
    }

    #[test]
    fn prepared_stream_and_interleaved_tail_keep_projection_in_sync_after_reparse() {
        let mut t = Timeline::default();
        let first = item(2, true, "- first\n- next");
        let prepared = prepare_history(&first);
        t.set_history(first, prepared);
        t.set(item(3, true, "last"));
        t.set(item(1, false, &"older\n\n".repeat(128)));
        let more = "- more\n".repeat(256);
        for (id, text) in [
            ("2", " item\n"),
            ("3", " line\n\n"),
            ("2", more.as_str()),
            ("3", "tail"),
            ("2", "\nparagraph\n\n"),
        ] {
            t.delta(id, text);
            assert_eq!(t.projection.len(), t.rows.len());
            for (at, row) in t.rows.iter().enumerate() {
                assert_eq!(t.projection.position(row.ordinal, row.part), at);
            }
        }
        assert!(
            matches!(t.rows.back().unwrap().block.content(), Block::Live(text) if text == "tail")
        );
    }

    #[test]
    fn long_streams_parse_a_linear_byte_budget_and_preserve_other_item_keys() {
        let mut t = Timeline::default();
        t.set(item(1, false, "older"));
        t.set(item(2, true, ""));
        t.set(item(3, true, ""));
        let line = "paragraph continues across this line 中文\n";
        for _ in 0..3000 {
            t.delta("2", line);
        }
        t.delta("2", "\n");
        let parsed = t.streaming["2"].parsed_bytes;
        assert!(parsed <= line.len() * 3000 * 5, "parsed {parsed} bytes");
        t.delta("3", "other");
        assert!(matches!(&t.rows[0].block, Block::Paragraph(..)));
        assert!(matches!(&t.rows.back().unwrap().block,Block::Live(text) if text=="other"));
        assert!(t.rows.iter().map(|r| (r.ordinal, r.part)).is_sorted());
    }
    #[test]
    fn a_heading_before_a_table_does_not_change_its_header_or_drop_following_blocks() {
        for following in ["unique-cell\n", "# Next | Section\n", "> quote | text\n"] {
            let mut t = Timeline::default();
            t.set(item(1, true, ""));
            t.delta("1", "# Heading\n| A | B |\n| --- | --- |\n");
            for _ in 0..20 {
                t.delta("1", "| bar | baz |\n");
            }
            assert!(t.streaming["1"].table.is_some());
            t.delta("1", following);
            t.delta("1", "\n");
            let expected = if following == "unique-cell\n" {
                "unique-cell"
            } else if following.starts_with('#') {
                "Next | Section"
            } else {
                "quote | text"
            };
            assert!(
                t.rows.iter().any(|row| match row.block.content() {
                    Block::Table(cells, false) =>
                        cells.iter().flatten().any(|run| run.text == expected),
                    Block::Paragraph(runs, _) if following != "unique-cell\n" =>
                        runs.iter().any(|run| run.text == expected),
                    _ => false,
                }),
                "lost {following:?}"
            );
            assert!(!t.rows.iter().any(
                |row| matches!(row.block.content(),Block::Live(text) if text.contains(expected))
            ));
        }
    }
    #[test]
    fn copying_an_incomplete_code_line_includes_it_once_and_excludes_the_closing_fence() {
        let mut t = Timeline::default();
        t.set(item(1, true, "```rust\n"));
        t.delta("1", "let val");
        t.delta("1", "ue = 42;");
        assert!(matches!(&t.rows[0].block,Block::CodeHeader(_,text) if text=="let value = 42;"));
        t.delta("1", "\n");
        t.delta("1", "```\n");
        assert!(matches!(&t.rows[0].block,Block::CodeHeader(_,text) if text=="let value = 42;\n"));
    }
    #[test]
    fn a_completed_table_cannot_capture_later_prose_with_a_pipe() {
        let mut t = Timeline::default();
        t.set(item(1, true, "| A | B |\n| - | - |\n# End\n"));
        t.delta("1", &format!("{}\n", "prose ".repeat(30)));
        t.delta("1", "outside | prose\n\n");
        assert!(t.rows.iter().any(|row| matches!(row.block.content(),Block::Paragraph(runs,_) if runs.iter().any(|run| run.text.contains("outside | prose")))));
        assert!(!t.rows.iter().any(|row| matches!(row.block.content(),Block::Table(cells,false) if cells.iter().flatten().any(|run| run.text.contains("outside")))));
    }
    #[test]
    fn streamed_table_image_previews_keep_the_body_row_and_following_rows() {
        let mut t = Timeline::default();
        t.set(item(1, true, "| A | B |\n| --- | --- |\n"));
        for _ in 0..20 {
            t.delta("1", "| bar | baz |\n");
        }
        t.delta("1", "| left ![art](a.png) right | next |\n");
        assert!(t.streaming["1"].table.is_some());
        t.delta("1", "| last | row |\n");
        assert!(t.rows.iter().any(|row|matches!(row.block.content(),Block::Table(cells,false) if cells[0].iter().map(|run|run.text.as_str()).collect::<String>()=="left art right")));
        assert!(t.rows.iter().any(
            |row| matches!(row.block.content(),Block::InlineImage {path,..} if path=="a.png")
        ));
        assert!(t.rows.iter().any(|row|matches!(row.block.content(),Block::Table(cells,false) if cells[0].iter().any(|run|run.text=="last"))));
    }
    #[test]
    fn tool_updates_and_history_pages_keep_one_ordered_metadata_row() {
        let mut timeline = Timeline::default();
        for ordinal in (0..1000).rev().chain(0..1000) {
            let mut item = item(ordinal, false, "");
            item.kind = ItemKind::ToolCall(serde_json::from_value(serde_json::json!({"callId":ordinal.to_string(),"kind":"execute","title":"fixture","status":"completed","content":[],"locations":[],"childThreadIds":[]})).unwrap());
            timeline.set(item);
        }
        assert_eq!(timeline.tools.len(), 1000);
        assert_eq!(timeline.tool_rows.len(), 1000);
        assert!(
            timeline
                .tool_rows
                .iter()
                .map(|(ordinal, _)| *ordinal)
                .eq(0..1000)
        );
        timeline.delta("999", "new output\n");
        assert!(
            matches!(&timeline.tools["999"].call.content[0],arco_proto::ToolContent::Text{text} if text=="new output\n")
        );
    }
}
