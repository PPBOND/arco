use super::{Block, Timeline, TrackedSelection, cache, visit_cells};
use arco_proto::{ContentBlock, ItemKind};

impl Timeline {
    pub(crate) fn can_retain_tail(&self) -> bool {
        !self.has_pending_final() && self.unsettled.is_empty() && self.streaming.is_empty()
    }

    // Called only on an outgoing timeline. A failed trim discards the entry.
    pub(crate) fn retain_tail(&mut self, count: usize) -> Option<u64> {
        self.settle();
        if !self.can_retain_tail() {
            return None;
        }
        let (first, turn) = self.projection.retain_tail(count)?;
        self.ids.retain(|_, at| *at >= first);
        if self.ids.len() != count || self.oldest.is_none_or(|at| at >= first) {
            return None;
        }
        self.ids.shrink_to_fit();
        self.oldest = Some(first);
        self.rows = self.rows.split_off(self.bound(first, false));
        self.last_end = self.last_end.filter(|&at| at >= first);
        self.user_times = self.user_times.split_off(&first);
        self.actions.retain_from(first, turn);
        self.user_folds.retain_from(first);
        self.rail.retain_from(first);
        self.code_open.retain(|(at, _)| *at >= first);
        self.code_open.shrink_to_fit();
        self.tools.retain(|id, _| self.ids.contains_key(id));
        self.tools.shrink_to_fit();
        self.thoughts.retain(|id, _| self.ids.contains_key(id));
        self.thoughts.shrink_to_fit();
        for rows in [&mut self.tool_rows, &mut self.thought_rows] {
            if rows.front().is_some_and(|(at, _)| *at < first) {
                let start = rows
                    .binary_search_by(|(at, _)| at.cmp(&first))
                    .unwrap_or_else(|at| at);
                *rows = rows.split_off(start);
            }
        }
        self.selection = None;
        self.selection_snapshot = None;
        self.selection_detach = None;
        Some(first)
    }

    pub(crate) fn cache_bytes(&mut self, limit: usize) -> Option<usize> {
        let extra = self.user_folds.cache_bytes(limit)?;
        cache::estimate(self, limit - extra)?.checked_add(extra)
    }
    pub(crate) fn item_count(&self) -> usize {
        self.ids.len()
    }
    pub(crate) fn newest_ordinal(&self) -> Option<u64> {
        self.rows.back().map(|row| row.ordinal)
    }
    /// The agent's copy of a sent message: the first user message newer than `after` whose
    /// original content `carries` accepts, so another sender's message does not count. The
    /// content comes from the action index, not from the rendered rows, which split it.
    pub(crate) fn echo_of(
        &self,
        after: Option<u64>,
        carries: impl Fn(&[ContentBlock]) -> bool,
    ) -> Option<u64> {
        self.actions
            .users_after(after)
            .find(
                |item| matches!(&item.kind, ItemKind::UserMessage { content, .. } if carries(content)),
            )
            .map(|item| item.ordinal)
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
    pub(super) fn selection_update(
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
    pub(super) fn note_step(&mut self, ordinal: u64, ts: i64) {
        let from = self.tail_start();
        let earlier = |(first, _)| first >= from && first <= ordinal;
        if ordinal >= from && !self.first_step.is_some_and(earlier) {
            self.first_step = Some((ordinal, ts));
        }
    }
    /// When the current turn began, in Unix milliseconds: with its first message, or for a child
    /// that only its parent sets to work, which is `led`, with its first step.
    pub(crate) fn turn_began(&self, led: bool) -> Option<i64> {
        let from = self.tail_start();
        let sent = self.user_times.range(from..).next().map(|(_, ts)| *ts);
        let step = self.first_step.filter(|(first, _)| *first >= from);
        let step = step.map(|(_, ts)| ts);
        if led { step.or(sent) } else { sent.or(step) }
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
                    if Self::copy_cell(row, cell, &range, value, &mut previous, &mut text) {
                        return;
                    }
                    previous = Some((row.ordinal, row.part));
                },
            );
        }
        text
    }

    fn copy_cell(
        row: &crate::timeline::Row,
        cell: usize,
        range: &cpui::SelectionRange,
        value: &str,
        previous: &mut Option<(u64, usize)>,
        text: &mut String,
    ) -> bool {
        let order = [row.ordinal, row.part as u64, cell as u64];
        if order < range.start.order || order > range.end.order {
            return true;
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
        if let Some((ordinal, part)) = *previous {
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
        false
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
    pub(super) fn bound(&self, ordinal: u64, inclusive: bool) -> usize {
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
        let mut scratch = String::new();
        let end = self.bound(ordinal, true);
        let mut at = self.bound(ordinal, false);
        while at < end {
            let row = &self.rows[at];
            let part = row.part;
            if let Block::CodeHeader(_, text) = row.block.content() {
                let target = Self::find_code_line(text, part, &query, &mut occurrence);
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
            let found = Self::block_matches(row.block.content(), &query, &mut scratch);
            if occurrence < found {
                return part;
            }
            occurrence -= found;
            at += 1;
        }
        0
    }

    fn block_matches(block: &Block, query: &str, scratch: &mut String) -> usize {
        let count = |text: &str| text.to_lowercase().matches(query).count();
        let mut count_runs = |runs: &[crate::document::Run]| {
            if let [run] = runs {
                return count(&run.text);
            }
            scratch.clear();
            scratch.extend(runs.iter().map(|r| r.text.as_str()));
            count(scratch)
        };
        match block {
            Block::Paragraph(runs, _) => count_runs(runs),
            Block::Highlighted(runs) => count_runs(runs),
            Block::Table(cells, _) => cells.iter().map(|runs| count_runs(runs)).sum(),
            Block::User(text) | Block::Live(text) => count(text),
            Block::Answered(rows) => rows
                .iter()
                .map(|r| count(&r.question) + count(&r.answer))
                .sum(),
            _ => 0,
        }
    }

    fn find_code_line(
        text: &str,
        part: usize,
        query: &str,
        occurrence: &mut usize,
    ) -> Option<usize> {
        let mut target = None;
        for (index, text) in text.split_inclusive('\n').enumerate() {
            let found = text.to_lowercase().matches(query).count();
            if *occurrence < found {
                target = Some(part + 1 + index);
                break;
            }
            *occurrence -= found;
        }
        target
    }
}
