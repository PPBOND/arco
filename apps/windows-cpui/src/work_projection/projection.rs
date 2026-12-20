use super::*;

impl Projection {
    pub(crate) fn cache_bytes(&self, limit: usize) -> Option<usize> {
        let mut budget = crate::hot_sessions::Budget::new(limit);
        budget.add(std::mem::size_of::<Self>())?;
        budget.add(self.pictures.bytes())?;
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
        record.stats.rows = if record.hidden { 0 } else { rows };
        let before = self.records.get(ordinal).cloned();
        if !self.pictures.empty()
            && (before.is_some() || record.user || record.end || record.settled)
        {
            self.pictures.invalidate(ordinal);
        }
        if let Some(old) = before.as_ref().filter(|old| !old.hidden) {
            record.folded = old.folded;
            // A text-only replacement is already in the timeline. It cannot
            // change spans, boundaries or the live marker.
            if record == *old {
                return;
            }
        } else if let Some((_, span)) = self
            .spans
            .floor(ordinal)
            .filter(|(_, span)| span.end >= ordinal)
        {
            record.folded = span.work;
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
        mut record: Metadata,
        ordinal: u64,
        before: Option<crate::work_projection::Metadata>,
    ) {
        if record.hidden {
            record.folded = false;
            self.records.insert(ordinal, record.clone());
            if before.as_ref().is_some_and(|old| !old.hidden) {
                self.repartition(ordinal, None);
            } else {
                self.refresh_containing(ordinal);
            }
        } else if let Some((start, span)) =
            self.spans.floor(ordinal).filter(|(_, s)| s.end >= ordinal)
        {
            if !span.work
                && (span.images != record.image_tool
                    || span.images
                        && (!self.same_turn(start, record.turn.as_deref())
                            || before.as_ref().is_some_and(|old| old.turn != record.turn)))
            {
                self.repartition(ordinal, Some(false));
            } else {
                self.refresh_containing(ordinal);
            }
        } else {
            self.make_span(ordinal, ordinal, record.folded, false);
            self.merge(ordinal);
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
        self.refresh_turn(ordinal);
        let fold =
            record.base || record.settled && self.limit(ordinal).is_some_and(|end| ordinal < end);
        if !record.hidden {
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
            .cloned()
            .filter(|r| r.hidden && r.reasoning && !text.trim().is_empty())
        {
            record.hidden = false;
            record.stats = Totals {
                items: 1,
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
        if !self.pictures.empty() {
            self.pictures.dirty = true;
        }
        if let Some((last, _)) = self.records.floor(u64::MAX) {
            self.refresh_turn(last);
        }
        self.sync_live();
    }

    pub(super) fn bounds(&self, ordinal: u64) -> (u64, u64) {
        let start = self
            .user_boundaries
            .range(..=ordinal)
            .next_back()
            .copied()
            .max(self.end_boundaries.range(..=ordinal).next_back().copied())
            .unwrap_or(0);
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

    pub(crate) fn change_start(&self, end: u64) -> Option<u64> {
        let (first, _) = self.bounds(end);
        let stats = self.records.range(first, end);
        (stats.edits > 0 || stats.additions > 0 || stats.deletions > 0).then_some(first)
    }

    pub(crate) fn belongs_to_turn(&self, ordinal: u64, end: u64) -> bool {
        let turn = |at| self.records.get(at).and_then(|r| r.turn.as_deref());
        !matches!((turn(ordinal), turn(end)), (Some(a), Some(b)) if a != b)
    }

    pub(super) fn limit(&self, ordinal: u64) -> Option<u64> {
        let (start, end) = self.bounds(ordinal);
        let total = self.records.range(start, end);
        if end == u64::MAX && self.running && total.end.is_none() {
            return None;
        }
        Some(total.work?.min(total.answer?))
    }

    pub(super) fn refresh_turn(&mut self, ordinal: u64) {
        let (start, end) = self.bounds(ordinal);
        let limit = self.limit(ordinal);
        let before = self.thresholds.insert(start, limit).flatten();
        self.reclassify(start, end, before, limit);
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
        let limit = self.limit(ordinal);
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
        let singleton_agent = self
            .records
            .get(start)
            .is_some_and(|r| r.agent || r.image_tool);
        self.spans.insert(
            start,
            Span {
                end,
                work,
                images: !work && self.records.get(start).is_some_and(|r| r.image_tool),
                expanded,
                live: false,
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
        span.singleton_agent = self
            .records
            .get(start)
            .is_some_and(|r| r.agent || r.image_tool);
        self.spans.insert(start, span);
    }

    pub(super) fn fold(&mut self, ordinal: u64, folded: bool) {
        let Some(mut record) = self.records.get(ordinal).cloned() else {
            return;
        };
        if record.hidden {
            return;
        }
        if record.folded == folded {
            self.refresh_containing(ordinal);
            return;
        }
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
        let expanded = container.as_ref().is_some_and(|(_, s)| s.expanded);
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
        if let Some(folded) = folded {
            self.make_span(ordinal, ordinal, folded, expanded);
            self.merge(ordinal);
        } else if let Some(left) = ordinal
            .checked_sub(1)
            .and_then(|n| self.spans.floor(n))
            .map(|(n, _)| n)
        {
            self.merge(left);
        }
    }

    pub(super) fn merge(&mut self, ordinal: u64) {
        let Some((mut start, mut span)) = self.spans.floor(ordinal).map(|(n, s)| (n, s.clone()))
        else {
            return;
        };
        if !span.work && !span.images {
            return;
        }
        let turn = |n| self.records.get(n).and_then(|r| r.turn.as_deref());
        let compatible = |n, other: &Span| {
            span.work && other.work || span.images && other.images && turn(n) == turn(ordinal)
        };
        if let Some((left, previous)) = start
            .checked_sub(1)
            .and_then(|n| self.spans.floor(n))
            .filter(|(n, s)| compatible(*n, s))
            .map(|(n, s)| (n, s.clone()))
        {
            self.spans.remove(start);
            self.spans.remove(left);
            span.expanded |= previous.expanded;
            start = left;
        }
        if let Some((right, next)) = self
            .spans
            .next(start)
            .filter(|(n, s)| compatible(*n, s))
            .map(|(n, s)| (n, s.clone()))
        {
            self.spans.remove(right);
            span.end = next.end;
            span.expanded |= next.expanded;
        }
        self.make_span(start, span.end, span.work, span.expanded);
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
                    if record.image_tool {
                        return None;
                    }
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
        for start in [self.live, next].into_iter().flatten() {
            if let Some(mut span) = self.spans.get(start).cloned() {
                span.live = next == Some(start);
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

    pub fn len(&self) -> usize {
        self.spans.total().rows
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
        let raw = if span.images {
            self.records.rows_before(start) + span.skipped() + offset * THUMBS
        } else if span.header() {
            if offset == 0 {
                let stats = if span.live {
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
            indented: span.header() && span.expanded && (!span.live || ordinal != span.end),
            preamble: record.agent && record.folded,
        })
    }

    // Each image tool owns exactly one raw row. Skip hidden records between images.
    pub(crate) fn thumbnails(
        &self,
        ordinal: u64,
    ) -> Option<([Option<u64>; THUMBS], Option<(u64, usize)>)> {
        let (start, span) = self.spans.floor(ordinal)?;
        if !span.images || ordinal > span.end {
            return None;
        }
        let first = self.records.before(ordinal).items;
        let images = std::array::from_fn(|i| {
            self.records
                .at_item(first + i)
                .map(|(n, _)| n)
                .filter(|n| *n <= span.end)
        });
        let toggle = (span.stats.items > THUMBS && (!span.expanded || start == ordinal))
            .then_some((start, span.skipped()));
        Some((images, toggle))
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
        if span.images {
            let offset = self.records.before(ordinal).items - self.records.before(start).items;
            return base + offset.saturating_sub(span.skipped()) / THUMBS;
        }
        if !span.header() {
            base + self.records.rows_before(ordinal) - self.records.rows_before(start) + part
        } else if span.expanded {
            base + 1 + self.records.rows_before(ordinal) - self.records.rows_before(start) + part
        } else if span.live && ordinal == span.end {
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
        self.spans.floor(ordinal).is_some_and(|(start, s)| {
            if s.images {
                self.records.before(ordinal).items >= self.records.before(start).items + s.skipped()
            } else {
                !s.header() || s.expanded || s.live && ordinal == s.end
            }
        })
    }

    pub fn expand(&mut self, ordinal: u64) {
        if let Some((start, mut span)) = self.spans.floor(ordinal).map(|(n, s)| (n, s.clone()))
            && (span.header() || span.images && span.stats.items > THUMBS)
        {
            span.expanded = true;
            self.spans.insert(start, span);
        }
    }

    pub fn toggle(&mut self, start: u64) {
        if let Some(mut span) = self.spans.get(start).cloned()
            && (span.header() || span.images && span.stats.items > THUMBS)
        {
            span.expanded = !span.expanded;
            self.spans.insert(start, span);
        }
    }
}
