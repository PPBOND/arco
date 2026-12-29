use super::*;

impl Projection {
    pub(crate) fn cache_bytes(&self, limit: usize) -> Option<usize> {
        let mut budget = crate::hot_sessions::Budget::new(limit);
        budget.add(std::mem::size_of::<Self>())?;
        budget.add(self.pictures.len().checked_mul(16)?)?;
        budget.add(self.child_activity.capacity().checked_mul(64)?)?;
        for id in self.child_activity.keys() {
            budget.string(id)?;
        }
        self.records.try_for_each(|record| {
            budget.add(2048)?;
            if let Some(turn) = &record.turn {
                budget.string(turn)?;
            }
            Some(())
        })?;
        budget.add(
            self.users
                .capacity()
                .checked_mul(std::mem::size_of::<(String, Index<User>)>() + 32)?,
        )?;
        for turn in self.users.keys() {
            budget.string(turn)?;
        }
        Some(budget.finish())
    }

    pub fn set(&mut self, ordinal: u64, mut record: Metadata, rows: usize) {
        // An echoed answer or a Markdown reference definition may produce no rows.
        // Keep the ordinal for pagination, but only explicit turn boundaries can stand alone.
        record.hidden |= rows == 0 && !record.user && !record.end;
        let before = self.records.get(ordinal);
        if record.hidden {
            record.stats = Totals::default();
            record.settled = false;
            record.folded = false;
        } else {
            record.stats.rows = rows;
            record.folded = if let Some(old) = before.filter(|old| !old.hidden) {
                old.folded
            } else if let Some((_, span)) =
                self.spans.floor(ordinal).filter(|(_, s)| s.end >= ordinal)
            {
                span.work
            } else {
                record.base
            };
        }
        // A text-only replacement is already in the timeline.
        if before == Some(&record) {
            return;
        }
        let before = before.cloned();
        if record.stats.images > 0 {
            self.pictures.insert(ordinal);
        } else {
            self.pictures.remove(&ordinal);
        }
        self.records.insert(ordinal, record.clone());
        if record.settled {
            self.candidates.insert(ordinal);
        } else {
            self.candidates.remove(&ordinal);
        }
        self.update_folding(record, ordinal, before)
    }

    pub(crate) fn same_turn(&self, ordinal: u64, turn: Option<&str>) -> bool {
        self.records
            .get(ordinal)
            .is_some_and(|r| r.turn.as_deref() == turn)
    }

    fn update_folding(
        &mut self,
        record: Metadata,
        ordinal: u64,
        before: Option<crate::work_projection::Metadata>,
    ) {
        if record.hidden {
            if before.as_ref().is_some_and(|old| !old.hidden) {
                self.repartition(ordinal, None);
            }
        } else if self
            .spans
            .floor(ordinal)
            .is_some_and(|(_, span)| span.end >= ordinal)
        {
            self.refresh_containing(ordinal);
        } else {
            self.insert_span(ordinal, Some(record.folded), false);
        }
        let user_changed = before
            .as_ref()
            .is_none_or(|old| old.user != record.user || old.turn != record.turn);
        if user_changed {
            if let Some(old) = before.as_ref().filter(|r| r.user) {
                self.change_user(ordinal, old.turn.as_deref(), false);
            }
            if record.user {
                self.change_user(ordinal, record.turn.as_deref(), true);
            }
        }
        if before.as_ref().is_some_and(|r| r.end)
            && !record.end
            && let Some(boundary) = ordinal.checked_add(1)
        {
            self.remove_boundary(boundary, false);
        }
        if record.end
            && !before.as_ref().is_some_and(|r| r.end)
            && let Some(boundary) = ordinal.checked_add(1)
        {
            self.insert_boundary(boundary, false);
        }
        let limit = self.refresh_turn(ordinal);
        if !record.hidden {
            let fold = record.base || record.settled && limit.is_some_and(|end| ordinal < end);
            self.fold(ordinal, fold);
        }
        self.sync_live();
    }

    pub fn rows_changed(&mut self, ordinal: u64, rows: usize) {
        let Some(mut record) = self.records.get(ordinal).cloned() else {
            return;
        };
        let rows = if record.hidden { 0 } else { rows };
        if record.stats.rows == rows {
            return;
        }
        record.stats.rows = rows;
        self.records.insert(ordinal, record);
        self.refresh_containing(ordinal);
    }

    pub fn text_delta(&mut self, ordinal: u64, text: &str, rows: usize) {
        if let Some(mut record) = self
            .records
            .get(ordinal)
            .filter(|r| r.hidden && r.reasoning && !text.trim().is_empty())
            .cloned()
        {
            record.hidden = false;
            record.stats = Totals {
                items: 1,
                thoughts: 1,
                work: Some(ordinal),
                non_user: Some(ordinal),
                ..Totals::default()
            };
            self.set(ordinal, record, rows);
        }
    }

    /// History can still contain an unfinished snapshot after an interruption.
    /// Never restart its animation when a later turn begins.
    pub(crate) fn current_output(&self, ordinal: u64) -> bool {
        self.running
            && self.records.total().non_user == Some(ordinal)
            && self
                .user_boundaries
                .last()
                .is_none_or(|&user| user <= ordinal)
    }

    pub fn set_running(&mut self, running: bool) {
        if self.running == running {
            return;
        }
        self.running = running;
        if let Some((last, _)) = self.records.floor(u64::MAX) {
            self.refresh_turn(last);
        }
        self.sync_live();
    }

    /// Whether the line above the composer shows the step under way.
    pub(crate) fn set_aside(&mut self, aside: bool) {
        if self.aside != aside {
            self.aside = aside;
            self.sync_live();
        }
    }

    fn start(&self, ordinal: u64) -> u64 {
        self.user_boundaries
            .range(..=ordinal)
            .next_back()
            .copied()
            .max(self.end_boundaries.range(..=ordinal).next_back().copied())
            .unwrap_or(0)
    }

    pub(super) fn bounds(&self, ordinal: u64) -> (u64, u64) {
        let start = self.start(ordinal);
        let next = self
            .user_boundaries
            .range((
                std::ops::Bound::Excluded(ordinal),
                std::ops::Bound::Unbounded,
            ))
            .next()
            .copied()
            .into_iter()
            .chain(
                self.end_boundaries
                    .range((
                        std::ops::Bound::Excluded(ordinal),
                        std::ops::Bound::Unbounded,
                    ))
                    .next()
                    .copied(),
            )
            .min();
        (start, next.map_or(u64::MAX, |n| n - 1))
    }

    pub(crate) fn change_scope(&self, end: u64) -> Option<(u64, Option<&str>)> {
        let all = self.records.total();
        if all.edits == 0 && all.additions == 0 && all.deletions == 0 {
            return None;
        }
        let first = self.start(end);
        let stats = self.records.range(first, end);
        (stats.edits > 0 || stats.additions > 0 || stats.deletions > 0)
            .then(|| (first, self.records.get(end).and_then(|r| r.turn.as_deref())))
    }

    pub(crate) fn belongs_to_turn(&self, ordinal: u64, end: u64) -> bool {
        let turn = |at| self.records.get(at).and_then(|r| r.turn.as_deref());
        !matches!((turn(ordinal), turn(end)), (Some(a), Some(b)) if a != b)
    }

    fn limit(&self, start: u64, end: u64) -> Option<u64> {
        let total = self.records.range(start, end);
        if end == u64::MAX && self.running && total.end.is_none() {
            return None;
        }
        Some(total.work?.min(total.answer?))
    }

    fn refresh_turn(&mut self, ordinal: u64) -> Option<u64> {
        let (start, end) = self.bounds(ordinal);
        let limit = self.limit(start, end);
        let before = self.thresholds.insert(start, limit).flatten();
        self.reclassify(start, end, before, limit);
        limit
    }

    pub(super) fn reclassify(
        &mut self,
        start: u64,
        end: u64,
        before: Option<u64>,
        limit: Option<u64>,
    ) {
        if before == limit {
            return;
        }
        let low = before.unwrap_or(0).min(limit.unwrap_or(0)).max(start);
        let high = before.unwrap_or(0).max(limit.unwrap_or(0));
        if low >= high {
            return;
        }
        let changed: Vec<_> = self
            .candidates
            .range(low..high)
            .copied()
            .take_while(|n| *n <= end)
            .collect();
        for n in changed {
            #[cfg(test)]
            {
                self.reclassified += 1;
            }
            self.fold(n, limit.is_some_and(|limit| n < limit));
        }
    }

    pub(super) fn change_user(&mut self, ordinal: u64, turn: Option<&str>, insert: bool) {
        // Turn IDs track live steering, but history can reuse one ID across
        // multiple prompts. Never fold an answer across a user-visible prompt.
        if let Some(turn) = turn {
            if insert {
                self.users
                    .entry(turn.to_owned())
                    .or_default()
                    .insert(ordinal, User);
            } else if let Some(users) = self.users.get_mut(turn) {
                users.remove(ordinal);
                if users.first().is_none() {
                    self.users.remove(turn);
                }
            }
        }
        if insert {
            self.insert_boundary(ordinal, true);
        } else {
            self.remove_boundary(ordinal, true);
        }
    }

    pub(super) fn insert_boundary(&mut self, ordinal: u64, user: bool) {
        let (old_start, _) = self.bounds(ordinal);
        let previous = self.thresholds.get(&old_start).copied().flatten();
        let changed = if user {
            self.user_boundaries.insert(ordinal)
        } else {
            self.end_boundaries.insert(ordinal)
        };
        if !changed || old_start == ordinal {
            return;
        }
        self.thresholds.entry(ordinal).or_insert(previous);
        self.refresh_turn(ordinal);
        if let Some(left) = ordinal.checked_sub(1) {
            self.refresh_turn(left);
        }
    }

    pub(super) fn remove_boundary(&mut self, ordinal: u64, user: bool) {
        let right_before = self.thresholds.get(&ordinal).copied().flatten();
        let left_before = ordinal
            .checked_sub(1)
            .map(|n| self.bounds(n).0)
            .and_then(|start| self.thresholds.get(&start))
            .copied()
            .flatten();
        let changed = if user {
            self.user_boundaries.remove(&ordinal)
        } else {
            self.end_boundaries.remove(&ordinal)
        };
        if !changed
            || self.user_boundaries.contains(&ordinal)
            || self.end_boundaries.contains(&ordinal)
        {
            return;
        }
        let (start, end) = self.bounds(ordinal);
        let limit = self.limit(start, end);
        self.thresholds.remove(&ordinal);
        self.thresholds.insert(start, limit);
        if let Some(left_end) = ordinal.checked_sub(1) {
            self.reclassify(start, left_end, left_before, limit);
        }
        self.reclassify(ordinal, end, right_before, limit);
    }

    pub(super) fn make_span(&mut self, start: u64, end: u64, work: bool, expanded: bool) {
        let stats = self.records.range(start, end);
        if stats.items == 0 {
            return;
        }
        let before = self.records.before(start).items;
        let start = self.records.at_item(before).unwrap().0;
        let end = self.records.at_item(before + stats.items - 1).unwrap().0;
        let last_rows = self.records.get(end).map_or(0, |r| r.stats.rows);
        let singleton_agent = self.records.get(start).is_some_and(|r| r.agent);
        self.spans.insert(
            start,
            Span {
                end,
                work,
                expanded,
                live: false,
                tail: false,
                carried: false,
                stats,
                last_rows,
                singleton_agent,
            },
        );
    }

    pub(super) fn refresh_containing(&mut self, ordinal: u64) {
        let Some((start, mut span)) = self
            .spans
            .floor(ordinal)
            .filter(|(_, s)| s.end >= ordinal)
            .map(|(n, s)| (n, s.clone()))
        else {
            return;
        };
        span.stats = self.records.range(start, span.end);
        span.last_rows = self
            .records
            .floor(span.end)
            .map_or(0, |(_, r)| r.stats.rows);
        span.singleton_agent = self.records.get(start).is_some_and(|r| r.agent);
        self.spans.insert(start, span);
    }

    pub(super) fn fold(&mut self, ordinal: u64, folded: bool) {
        let Some(record) = self.records.get(ordinal) else {
            return;
        };
        if record.hidden || record.folded == folded {
            return;
        }
        let mut record = record.clone();
        record.folded = folded;
        self.records.insert(ordinal, record);
        self.repartition(ordinal, Some(folded));
    }

    pub(super) fn repartition(&mut self, ordinal: u64, folded: Option<bool>) {
        let container = self
            .spans
            .floor(ordinal)
            .filter(|(_, s)| s.end >= ordinal)
            .map(|(n, s)| (n, s.clone()));
        let expanded = folded.is_some() && container.as_ref().is_some_and(|(_, s)| s.expanded);
        if let Some((start, span)) = container {
            self.spans.remove(start);
            if start < ordinal {
                self.make_span(start, ordinal - 1, span.work, span.expanded);
            }
            if ordinal < span.end {
                let next = self.records.before(ordinal).items
                    + self.records.get(ordinal).map_or(0, |r| r.stats.items);
                if let Some((next, _)) = self.records.at_item(next).filter(|(n, _)| *n <= span.end)
                {
                    self.make_span(next, span.end, span.work, span.expanded);
                }
            }
        }
        self.insert_span(ordinal, folded, expanded);
    }

    // Build the final group once. A hidden item only joins two existing groups.
    fn insert_span(&mut self, ordinal: u64, folded: Option<bool>, mut expanded: bool) {
        if folded == Some(false) {
            self.make_span(ordinal, ordinal, false, expanded);
            return;
        }
        let (mut start, mut end) = (ordinal, ordinal);
        if let Some((left, previous)) = self.spans.floor(ordinal).filter(|(_, s)| s.work) {
            start = left;
            expanded |= previous.expanded;
        } else if folded.is_none() {
            return;
        }
        if let Some((right, next)) = self.spans.next(ordinal).filter(|(_, s)| s.work) {
            end = next.end;
            expanded |= next.expanded;
            self.spans.remove(right);
        } else if folded.is_none() {
            return;
        }
        self.make_span(start, end, true, expanded);
    }

    pub(super) fn sync_live(&mut self) {
        let next = if self.running {
            self.records
                .total()
                .non_user
                .and_then(|last| self.spans.floor(last))
                .filter(|(_, s)| s.work)
                .and_then(|(start, s)| {
                    let record = self.records.get(s.end)?;
                    let suffix = s
                        .end
                        .checked_add(1)
                        .map_or(0, |n| self.records.range(n, u64::MAX).items);
                    let matching = record
                        .turn
                        .as_ref()
                        .and_then(|turn| self.users.get(turn))
                        .map_or(0, |users| {
                            s.end
                                .checked_add(1)
                                .map_or(0, |n| users.range(n, u64::MAX).items)
                        });
                    (suffix == 0 || record.turn.is_some() && suffix == matching).then_some(start)
                })
        } else {
            None
        };
        let previous = self.live.filter(|&start| Some(start) != next);
        for start in [previous, next].into_iter().flatten() {
            if let Some(mut span) = self.spans.get(start).cloned() {
                span.live = next == Some(start);
                span.tail = span.live && !self.aside;
                span.carried = span.live
                    && self.aside
                    && self.records.get(span.end).is_some_and(|last| last.busy);
                self.spans.insert(start, span);
            }
        }
        self.live = next;
    }

    pub fn contains(&self, ordinal: u64) -> bool {
        self.records.get(ordinal).is_some()
    }

    pub(crate) fn is_user(&self, ordinal: u64) -> bool {
        self.records.get(ordinal).is_some_and(|record| record.user)
    }

    pub(crate) fn is_agent(&self, ordinal: u64) -> bool {
        self.records.get(ordinal).is_some_and(|record| record.agent)
    }

    pub fn len(&self) -> usize {
        self.spans.total().rows
    }

    /// CPUI asks for the keys of a window of rows before drawing those same
    /// rows. Share the lookups only for this pass, while the projection is
    /// borrowed. A larger window or a jump can evict entries without growing it.
    pub(crate) fn visible_rows(&self) -> impl Fn(usize) -> Visible + '_ {
        use std::cell::Cell;
        let slots = [const { Cell::new(None::<(usize, Visible)>) }; 64];
        move |index: usize| {
            let slot = &slots[index % slots.len()];
            if let Some((at, row)) = slot.get()
                && at == index
            {
                return row;
            }
            let row = self.at(index).expect("row in projection");
            slot.set(Some((index, row)));
            row
        }
    }

    pub fn at(&self, row: usize) -> Option<Visible> {
        let (start, span, offset) = self.spans.at_row(row)?;
        if start == span.end && !span.header() {
            // All parts belong to this item. A folded agent would be a header.
            return Some(Visible::Item {
                ordinal: start,
                part: offset,
                indented: false,
                preamble: false,
            });
        }
        let raw = if span.header() {
            if offset == 0 {
                let stats = if span.tail || span.carried {
                    span.end
                        .checked_sub(1)
                        .map_or(Totals::default(), |end| self.records.range(start, end))
                } else {
                    span.stats
                };
                return Some(Visible::Group {
                    ordinal: start,
                    expanded: span.expanded,
                    live: span.live,
                    stats,
                });
            }
            if span.expanded {
                self.records.rows_before(start) + offset - 1
            } else {
                self.records.rows_before(span.end) + offset - 1
            }
        } else {
            self.records.rows_before(start) + offset
        };
        let (ordinal, record, part) = self.records.at_row(raw)?;
        Some(Visible::Item {
            ordinal,
            part,
            indented: span.header() && span.expanded && (!span.tail || ordinal != span.end),
            preamble: record.agent && record.folded,
        })
    }

    /// The steps that the summary of the group at `start` counts. The last one of a running group
    /// shows on its own.
    pub(crate) fn summarized(&self, start: u64) -> std::ops::Range<u64> {
        let end = self.spans.get(start).map_or(start, |span| {
            if span.tail || span.carried {
                span.end
            } else {
                span.end.saturating_add(1)
            }
        });
        start..end
    }

    /// The steps with a picture in the group that starts at `start`, newest first.
    pub(crate) fn pictures(&self, start: u64) -> impl Iterator<Item = u64> + '_ {
        self.pictures.range(self.summarized(start)).rev().copied()
    }

    pub(crate) fn last_work(&self) -> Option<u64> {
        self.records.total().work
    }

    // Count only commands in this work group, even when earlier rows are offscreen.
    pub fn command_number(&self, ordinal: u64) -> Option<usize> {
        let (start, span) = self.spans.floor(ordinal)?;
        (span.header() && span.expanded && span.stats.commands > 1)
            .then(|| self.records.range(start, ordinal).commands)
    }

    pub fn position(&self, ordinal: u64, part: usize) -> usize {
        let Some((start, span)) = self.spans.floor(ordinal) else {
            return 0;
        };
        let base = self.spans.rows_before(start);
        if span.header() && part == usize::MAX {
            return base;
        }
        let part = part.min(
            self.records
                .get(ordinal)
                .map_or(0, |r| r.stats.rows.saturating_sub(1)),
        );
        if !span.header() {
            base + self.records.rows_before(ordinal) - self.records.rows_before(start) + part
        } else if span.expanded {
            base + 1 + self.records.rows_before(ordinal) - self.records.rows_before(start) + part
        } else if span.tail && ordinal == span.end {
            base + 1 + part
        } else {
            base
        }
    }

    pub(crate) fn is_preamble(&self, ordinal: u64) -> bool {
        self.records
            .get(ordinal)
            .is_some_and(|record| record.agent && record.folded)
    }

    pub fn visible(&self, ordinal: u64) -> bool {
        if self.records.get(ordinal).is_some_and(|r| r.hidden) {
            return false;
        }
        self.spans.floor(ordinal).is_some_and(|(_, s)| {
            s.expanded
                || if s.header() {
                    s.tail && ordinal == s.end
                } else {
                    !s.carried
                }
        })
    }

    pub fn expand(&mut self, ordinal: u64) {
        if let Some((start, mut span)) = self.spans.floor(ordinal).map(|(n, s)| (n, s.clone()))
            && (span.header() || span.carried)
        {
            span.expanded = true;
            self.spans.insert(start, span);
        }
    }

    pub fn toggle(&mut self, start: u64) {
        if let Some(mut span) = self.spans.get(start).cloned()
            && span.header()
        {
            span.expanded = !span.expanded;
            self.spans.insert(start, span);
        }
    }
}
