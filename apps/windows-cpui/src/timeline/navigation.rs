use super::{Block, Timeline, TrackedSelection, cache, visit_cells};
use arco_proto::{ContentBlock, ItemKind};

impl Timeline {
    pub(crate) fn can_retain_tail(&self) -> bool {
        !self.has_pending_final() && self.unsettled.is_empty() && self.streaming.is_empty()
    }

    // Called only on an outgoing timeline. A failed trim discards the entry.
    pub(crate) fn retain_tail(&mut self, count: usize) -> Option<u64> {
        self.settle();
        if self.has_pending_final() {
            return None;
        }
        let (first, turn) = self.projection.retain_tail(count)?;
        // A stream, a running step or an open request must not vanish with the prefix.
        if self.unsettled.first().is_some_and(|at| *at < first) {
            return None;
        }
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
    /// The page starts at `first`. Earlier entries are pending requests merged into the snapshot.
    pub(crate) fn joins<T>(
        &self,
        first: u64,
        has_more: bool,
        items: &[T],
        key: impl Fn(&T) -> (u64, &str),
    ) -> bool {
        let Some(oldest) = self.oldest else {
            return false;
        };
        if self.provisional || (!has_more && first > oldest) {
            return false;
        }
        let (older, page) = items.split_at(items.partition_point(|item| key(item).0 < first));
        // A request outside the tail can have been answered while disconnected.
        for id in self.requests.keys() {
            let Some(at) = self.ordinal(id) else {
                return false;
            };
            if at < first
                && !older
                    .binary_search_by_key(&at, |item| key(item).0)
                    .is_ok_and(|i| key(&older[i]).1 == id)
            {
                return false;
            }
        }
        let (mut newest, mut here) = (0, 0);
        for &at in self.ids.values() {
            newest = newest.max(at);
            here += usize::from(at >= first);
        }
        let mut overlap = 0;
        for (at, id) in page.iter().map(key) {
            // A rebuilt transcript can move an ID from the retained prefix into the new tail.
            match self.ids.get(id) {
                Some(&previous) if previous == at => overlap += 1,
                None if at > newest => {}
                _ => return false,
            }
        }
        here == overlap && first <= newest.saturating_add(1)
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
    /// Whether `id` is an answer that is still being written at the very end.
    pub(crate) fn streams_last(&self, id: &str) -> bool {
        self.streaming.get(id).is_some_and(|stream| {
            !self.final_messages.contains_key(id) && Some(stream.ordinal) == self.newest_ordinal()
        })
    }
    #[cfg(test)]
    pub(crate) fn parsed_bytes(&self) -> usize {
        self.streaming.values().map(|s| s.parsed_bytes).sum()
    }
    pub fn ordinal(&self, id: &str) -> Option<u64> {
        self.ids.get(id).copied()
    }
    /// A live replacement can be preparing before its first row has an ordinal.
    pub(crate) fn has_item(&self, id: &str) -> bool {
        self.ids.contains_key(id) || self.final_messages.contains_key(id)
    }
    pub(crate) fn accepts_earlier(&self, item: &arco_proto::Item) -> bool {
        // Open includes pending requests even when their rows are on a much older page.
        !self.has_item(&item.id)
            || matches!(&item.kind, ItemKind::Request(resolved)
                if resolved.resolution.is_some()
                && self.requests.get(&item.id).is_some_and(|pending|
                    pending.request_id == resolved.request_id))
    }
    pub(crate) fn has_history(&self) -> bool {
        self.oldest.is_some() || self.has_pending_final()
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
                    let at = (row.ordinal, row.part, &row.block);
                    if Self::copy_cell(at, cell, &range, value, &mut previous, &mut text) {
                        return;
                    }
                    previous = Some((row.ordinal, row.part));
                },
            );
        }
        text
    }

    fn copy_cell(
        (row, part, block): (u64, usize, &Block),
        cell: usize,
        range: &cpui::SelectionRange,
        value: &str,
        previous: &mut Option<(u64, usize)>,
        text: &mut String,
    ) -> bool {
        let order = [row, part as u64, cell as u64];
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
        if let Some(before) = *previous {
            if before == (row, part) {
                text.push(if matches!(block.content(), Block::Answered(_)) {
                    '\n'
                } else {
                    '\t'
                });
            } else if before.0 != row || !block.markup().is_some_and(|layout| layout.join_previous)
            {
                text.push('\n');
            }
        }
        if a == 0
            && b == value.len()
            && let Block::User(source) = block.content()
        {
            text.push_str(source);
        } else {
            text.push_str(&value[a.min(b)..b]);
        }
        false
    }
    /// The same for an answer outside of a timeline, whose blocks are the parts of the row 0.
    pub(crate) fn selected_blocks(blocks: &[Block], range: cpui::SelectionRange) -> String {
        let (mut text, mut scratch) = (String::new(), String::new());
        let mut previous = None;
        let first = range.start.order[1] as usize;
        let end = (range.end.order[1] as usize).saturating_add(1);
        for (part, block) in blocks.iter().enumerate().take(end).skip(first) {
            visit_cells(block, false, &mut scratch, |cell, value| {
                let at = (0, part, block);
                if !Self::copy_cell(at, cell, &range, value, &mut previous, &mut text) {
                    previous = Some((0, part));
                }
            });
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
            Block::User(text) | Block::Live(text) | Block::Formula(text) | Block::Diagram(text) => {
                count(text)
            }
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
