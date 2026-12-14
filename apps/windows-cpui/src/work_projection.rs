use arco_proto::{Item, ItemKind, NoticeLevel, ToolKind, ToolStatus};
use std::collections::{BTreeMap, BTreeSet, HashMap};
#[path = "work_index.rs"]
mod index;
pub(crate) use index::Totals;
use index::{Index, Measured};

pub(crate) fn running(thread: Option<&arco_proto::ThreadSummary>) -> bool {
    thread.is_some_and(|t| {
        matches!(
            t.status,
            arco_proto::ThreadStatus::Running | arco_proto::ThreadStatus::AwaitingInput
        )
    })
}

#[derive(Clone)]
pub(crate) struct Metadata {
    stats: Totals,
    turn: Option<String>,
    user: bool,
    end: bool,
    agent: bool,
    settled: bool,
    base: bool,
    folded: bool,
    hidden: bool,
    reasoning: bool,
}
impl Measured for Metadata {
    fn measure(&self) -> Totals {
        self.stats
    }
}
impl Metadata {
    #[cfg(test)]
    pub fn new(item: &Item) -> Self {
        Self::with_requests(item, false, None)
    }
    pub fn with_requests(item: &Item, inline: bool, summary: Option<(u64, u64)>) -> Self {
        let ordinal = item.ordinal;
        let mut r = Self {
            stats: Totals {
                items: 1,
                non_user: Some(ordinal),
                ..Totals::default()
            },
            turn: item.turn_id.clone().filter(|s| !s.is_empty()),
            user: false,
            end: false,
            agent: false,
            settled: false,
            base: false,
            folded: false,
            hidden: false,
            reasoning: false,
        };
        match &item.kind {
            ItemKind::UserMessage { .. } => {
                r.user = true;
                r.stats.non_user = None;
            }
            ItemKind::AgentMessage { text, streaming } => {
                r.agent = true;
                r.hidden = !*streaming && text.trim().is_empty();
                r.settled = !*streaming && !r.hidden;
                if *streaming || !text.trim().is_empty() {
                    r.stats.answer = Some(ordinal)
                }
            }
            ItemKind::Reasoning { text, streaming } => {
                r.reasoning = true;
                r.hidden = !*streaming && text.trim().is_empty();
                r.base = true;
                r.stats.work = Some(ordinal);
            }
            ItemKind::ToolCall(call) => {
                r.base = call.child_thread_ids.is_empty();
                r.stats.work = Some(ordinal);
                r.stats.failed = (call.status == ToolStatus::Failed) as usize;
                match call.kind {
                    ToolKind::Read | ToolKind::Search => r.stats.read = 1,
                    ToolKind::Edit | ToolKind::Delete | ToolKind::Move => {
                        r.stats.edits = 1;
                    }
                    ToolKind::Execute => r.stats.commands = 1,
                    ToolKind::Fetch | ToolKind::Mcp => r.stats.web = 1,
                    _ => {}
                }
                let (added, deleted) =
                    summary.unwrap_or_else(|| crate::tool_diff::counts(&call.content));
                r.stats.additions = added;
                r.stats.deletions = deleted;
            }
            ItemKind::Notice { level, text, .. } => {
                r.base = *level == NoticeLevel::Info
                    || *level == NoticeLevel::Warning
                        && [
                            "unrecognized configuration setting",
                            "Under-development features enabled:",
                            "suppress_unstable_features_warning",
                        ]
                        .iter()
                        .any(|s| text.contains(s))
            }
            ItemKind::Request(request) => {
                r.base = request.resolution.is_some();
                r.hidden = request.resolution.is_none() && !inline;
            }
            ItemKind::TurnEnd { .. } => {
                r.end = true;
                r.stats.end = Some(ordinal);
            }
            _ => {}
        }
        if r.hidden {
            r.stats = Totals::default();
        }
        r.folded = r.base && !r.hidden;
        r
    }
}
#[derive(Clone)]
struct Span {
    end: u64,
    work: bool,
    expanded: bool,
    live: bool,
    stats: Totals,
    last_rows: usize,
    singleton_agent: bool,
}
impl Span {
    fn header(&self) -> bool {
        self.work && (self.stats.items > 1 || self.singleton_agent)
    }
}
impl Measured for Span {
    fn measure(&self) -> Totals {
        let rows = if !self.header() {
            self.stats.rows
        } else if self.expanded {
            1 + self.stats.rows
        } else {
            1 + if self.live { self.last_rows } else { 0 }
        };
        Totals { rows, ..self.stats }
    }
}
#[derive(Clone, Copy)]
struct User;
impl Measured for User {
    fn measure(&self) -> Totals {
        Totals {
            items: 1,
            ..Totals::default()
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub(crate) enum Visible {
    Group {
        ordinal: u64,
        expanded: bool,
        live: bool,
        stats: Totals,
    },
    Item {
        ordinal: u64,
        part: usize,
        indented: bool,
        preamble: bool,
    },
}
impl Visible {
    pub fn key(self) -> (u8, u64, usize) {
        match self {
            Self::Group { ordinal, .. } => (1, ordinal, 0),
            Self::Item { ordinal, part, .. } => (2, ordinal, part),
        }
    }
    pub fn anchor(self) -> (u64, usize) {
        match self {
            Self::Group { ordinal, .. } => (ordinal, usize::MAX),
            Self::Item { ordinal, part, .. } => (ordinal, part),
        }
    }
}
#[derive(Default)]
pub(crate) struct Projection {
    records: Index<Metadata>,
    spans: Index<Span>,
    users: HashMap<String, Index<User>>,
    user_boundaries: BTreeSet<u64>,
    end_boundaries: BTreeSet<u64>,
    candidates: BTreeSet<u64>,
    thresholds: BTreeMap<u64, Option<u64>>,
    running: bool,
    live: Option<u64>,
    #[cfg(test)]
    reclassified: usize,
}
impl Projection {
    pub(crate) fn cache_bytes(&self, limit: usize) -> Option<usize> {
        let mut budget = crate::hot_sessions::Budget::new(limit);
        budget.add(std::mem::size_of::<Self>())?;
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
        if let Some(old) = before.as_ref().filter(|old| !old.hidden) {
            record.folded = old.folded;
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
        if record.hidden {
            record.folded = false;
            self.records.insert(ordinal, record.clone());
            if before.as_ref().is_some_and(|old| !old.hidden) {
                self.repartition(ordinal, None);
            } else {
                self.refresh_containing(ordinal);
            }
        } else if self
            .spans
            .floor(ordinal)
            .is_some_and(|(_, s)| s.end >= ordinal)
        {
            self.refresh_containing(ordinal);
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
    fn bounds(&self, ordinal: u64) -> (u64, u64) {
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
    fn limit(&self, ordinal: u64) -> Option<u64> {
        let (start, end) = self.bounds(ordinal);
        let total = self.records.range(start, end);
        if end == u64::MAX && self.running && total.end.is_none() {
            return None;
        }
        Some(total.work?.min(total.answer?))
    }
    fn refresh_turn(&mut self, ordinal: u64) {
        let (start, end) = self.bounds(ordinal);
        let limit = self.limit(ordinal);
        let before = self.thresholds.insert(start, limit).flatten();
        self.reclassify(start, end, before, limit);
    }
    fn reclassify(&mut self, start: u64, end: u64, before: Option<u64>, limit: Option<u64>) {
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
    fn change_user(&mut self, ordinal: u64, turn: Option<&str>, insert: bool) {
        if let Some(turn) = turn {
            let users = self.users.entry(turn.to_owned()).or_default();
            let before = users.first().map(|(n, _)| n);
            if insert {
                users.insert(ordinal, User);
            } else {
                users.remove(ordinal);
            }
            let after = users.first().map(|(n, _)| n);
            if before != after {
                if let Some(n) = after {
                    self.insert_boundary(n, true);
                }
                if let Some(n) = before {
                    self.remove_boundary(n, true);
                }
            }
        } else if insert {
            self.insert_boundary(ordinal, true);
        } else {
            self.remove_boundary(ordinal, true);
        }
    }
    fn insert_boundary(&mut self, ordinal: u64, user: bool) {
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
    fn remove_boundary(&mut self, ordinal: u64, user: bool) {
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
    fn make_span(&mut self, start: u64, end: u64, work: bool, expanded: bool) {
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
                stats,
                last_rows,
                singleton_agent,
            },
        );
    }
    fn refresh_containing(&mut self, ordinal: u64) {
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
    fn fold(&mut self, ordinal: u64, folded: bool) {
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
    fn repartition(&mut self, ordinal: u64, folded: Option<bool>) {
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
    fn merge(&mut self, ordinal: u64) {
        let Some((mut start, mut span)) = self.spans.floor(ordinal).map(|(n, s)| (n, s.clone()))
        else {
            return;
        };
        if !span.work {
            return;
        }
        if let Some((left, previous)) = start
            .checked_sub(1)
            .and_then(|n| self.spans.floor(n))
            .filter(|(_, s)| s.work)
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
            .filter(|(_, s)| s.work)
            .map(|(n, s)| (n, s.clone()))
        {
            self.spans.remove(right);
            span.end = next.end;
            span.expanded |= next.expanded;
        }
        self.make_span(start, span.end, true, span.expanded);
    }
    fn sync_live(&mut self) {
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
        let raw = if span.header() {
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
                self.records.before(start).rows + offset - 1
            } else {
                self.records.before(span.end).rows + offset - 1
            }
        } else {
            self.records.before(start).rows + offset
        };
        let (ordinal, record, part) = self.records.at_row(raw)?;
        Some(Visible::Item {
            ordinal,
            part,
            indented: span.header() && span.expanded && (!span.live || ordinal != span.end),
            preamble: record.agent && record.folded,
        })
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
        let base = self.spans.before(start).rows;
        if span.header() && part == usize::MAX {
            return base;
        }
        let part = part.min(
            self.records
                .get(ordinal)
                .map_or(0, |r| r.stats.rows.saturating_sub(1)),
        );
        if !span.header() {
            base + self.records.before(ordinal).rows - self.records.before(start).rows + part
        } else if span.expanded {
            base + 1 + self.records.before(ordinal).rows - self.records.before(start).rows + part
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
        self.spans
            .floor(ordinal)
            .is_some_and(|(_, s)| !s.header() || s.expanded || s.live && ordinal == s.end)
    }
    pub fn expand(&mut self, ordinal: u64) {
        if let Some((start, mut span)) = self.spans.floor(ordinal).map(|(n, s)| (n, s.clone()))
            && span.header()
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

#[cfg(test)]
mod tests {
    use super::*;
    use arco_proto::{ContentBlock, StopReason, ToolCall};
    use std::collections::{BTreeMap, HashSet};
    #[test]
    fn retained_metadata_visits_each_node_once_and_stops_at_the_budget_boundary() {
        let mut projection = Projection::default();
        for ordinal in 0..32 {
            projection.set(ordinal, Metadata::new(&agent(ordinal, None)), 1);
        }
        let mut seen = 0;
        assert_eq!(
            projection.records.try_for_each(|_| {
                seen += 1;
                (seen < 3).then_some(())
            }),
            None
        );
        assert_eq!(seen, 3);
        seen = 0;
        assert_eq!(
            projection.records.try_for_each(|_| {
                seen += 1;
                Some(())
            }),
            Some(())
        );
        assert_eq!(seen, 32);
        assert_eq!(projection.cache_bytes(1024), None);
    }
    fn item(n: u64, kind: ItemKind, turn: Option<&str>) -> Item {
        Item {
            id: n.to_string(),
            ordinal: n,
            ts: None,
            turn_id: turn.map(str::to_owned),
            kind,
        }
    }
    fn agent(n: u64, turn: Option<&str>) -> Item {
        item(
            n,
            ItemKind::AgentMessage {
                text: format!("message {n}"),
                streaming: false,
            },
            turn,
        )
    }
    fn user(n: u64, turn: Option<&str>) -> Item {
        item(
            n,
            ItemKind::UserMessage {
                content: vec![ContentBlock::Text {
                    text: "steer".into(),
                }],
            },
            turn,
        )
    }
    fn tool(n: u64, turn: Option<&str>) -> Item {
        item(n,ItemKind::ToolCall(serde_json::from_value::<ToolCall>(serde_json::json!({"callId":n.to_string(),"kind":"execute","title":"fixture","status":"completed","content":[],"locations":[],"childThreadIds":[]})).unwrap()),turn)
    }
    fn end(n: u64) -> Item {
        item(
            n,
            ItemKind::TurnEnd {
                stop_reason: StopReason::EndTurn,
                usage: None,
                duration_ms: None,
            },
            None,
        )
    }
    fn rows(item: &Item) -> usize {
        match &item.kind {
            ItemKind::TurnEnd { .. } => 1,
            ItemKind::AgentMessage { text, streaming }
            | ItemKind::Reasoning { text, streaming }
                if !streaming && text.trim().is_empty() =>
            {
                0
            }
            ItemKind::Request(r) if r.resolution.is_none() => 0,
            _ => 1,
        }
    }
    fn set(p: &mut Projection, item: &Item) {
        p.set(item.ordinal, Metadata::new(item), rows(item));
    }
    fn reference(
        items: &BTreeMap<u64, Item>,
        running: bool,
    ) -> (HashSet<u64>, Vec<(u8, u64, usize)>) {
        let mut turn_ids = HashSet::new();
        let mut turns = Vec::new();
        let mut current = Vec::new();
        for item in items.values().filter(|i| !Metadata::new(i).hidden) {
            if matches!(item.kind, ItemKind::UserMessage { .. }) {
                let opens = item
                    .turn_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .is_none_or(|turn| turn_ids.insert(turn));
                if opens && !current.is_empty() {
                    turns.push(std::mem::take(&mut current));
                }
            }
            current.push(item);
            if matches!(item.kind, ItemKind::TurnEnd { .. }) {
                turns.push(std::mem::take(&mut current));
            }
        }
        if !current.is_empty() {
            turns.push(current)
        }
        let mut preambles = HashSet::new();
        for (s, turn) in turns.iter().enumerate() {
            if running
                && s + 1 == turns.len()
                && !turn
                    .iter()
                    .any(|i| matches!(i.kind, ItemKind::TurnEnd { .. }))
            {
                continue;
            }
            let answer=turn.iter().rposition(|i|matches!(&i.kind,ItemKind::AgentMessage{text,streaming}if *streaming||!text.trim().is_empty()));
            let work = turn.iter().rposition(|i| {
                matches!(i.kind, ItemKind::ToolCall(_) | ItemKind::Reasoning { .. })
            });
            for (at, item) in turn.iter().enumerate() {
                if matches!(
                    item.kind,
                    ItemKind::AgentMessage {
                        streaming: false,
                        ..
                    }
                ) && work.is_some_and(|n| at < n)
                    && answer.is_some_and(|n| at < n)
                {
                    preambles.insert(item.ordinal);
                }
            }
        }
        let fold = |item: &Item| Metadata::new(item).base || preambles.contains(&item.ordinal);
        let mut groups = Vec::<(bool, Vec<&Item>)>::new();
        for item in items.values().filter(|i| !Metadata::new(i).hidden) {
            let work = fold(item);
            if work && groups.last().is_some_and(|g| g.0) {
                groups.last_mut().unwrap().1.push(item)
            } else {
                groups.push((work, vec![item]))
            }
        }
        let mut keys = Vec::new();
        let mut folded = HashSet::new();
        for (index, (work, members)) in groups.iter().enumerate() {
            if *work {
                folded.extend(members.iter().map(|i| i.ordinal));
            }
            let header = *work
                && (members.len() > 1 || matches!(members[0].kind, ItemKind::AgentMessage { .. }));
            let turn = members
                .last()
                .unwrap()
                .turn_id
                .as_deref()
                .filter(|s| !s.is_empty());
            let live = running
                && *work
                && groups[index + 1..].iter().all(|(work, items)| {
                    !*work
                        && items.len() == 1
                        && matches!(items[0].kind, ItemKind::UserMessage { .. })
                        && turn.is_some()
                        && turn == items[0].turn_id.as_deref()
                });
            if header {
                keys.push((1, members[0].ordinal, 0));
                if live {
                    let last = members.last().unwrap();
                    for part in 0..rows(last) {
                        keys.push((2, last.ordinal, part))
                    }
                }
            } else {
                for item in members {
                    for part in 0..rows(item) {
                        keys.push((2, item.ordinal, part))
                    }
                }
            }
        }
        (folded, keys)
    }
    fn check(p: &Projection, items: &BTreeMap<u64, Item>, running: bool) {
        let (folded, keys) = reference(items, running);
        for &ordinal in items.keys() {
            assert_eq!(
                p.records.get(ordinal).unwrap().folded,
                folded.contains(&ordinal),
                "fold mismatch at {ordinal}"
            );
        }
        let actual: Vec<_> = (0..p.len()).map(|row| p.at(row).unwrap().key()).collect();
        assert_eq!(actual, keys);
    }
    #[test]
    fn appends_and_reverse_history_pages_match_the_shipping_turn_and_group_rules() {
        let mut source = Vec::new();
        for turn in 0..20 {
            let n = turn * 10;
            let id = format!("turn{turn}");
            source.extend([
                user(n, Some(&id)),
                agent(n + 1, Some(&id)),
                tool(n + 2, Some(&id)),
                user(n + 3, Some(&id)),
                agent(n + 4, Some(&id)),
                tool(n + 5, Some(&id)),
                agent(n + 6, Some(&id)),
                end(n + 7),
            ]);
        }
        for running in [false, true] {
            for reverse in [false, true] {
                let mut p = Projection::default();
                p.set_running(running);
                let mut map = BTreeMap::new();
                let order: Vec<_> = if reverse {
                    source.iter().rev().collect()
                } else {
                    source.iter().collect()
                };
                for item in order {
                    set(&mut p, item);
                    map.insert(item.ordinal, item.clone());
                    check(&p, &map, running);
                }
            }
        }
    }
    #[test]
    fn prepending_long_same_turn_history_revisits_only_new_candidate_intervals() {
        let mut p = Projection::default();
        let mut map = BTreeMap::new();
        for page in (0..60).rev() {
            for ordinal in page * 500..(page + 1) * 500 {
                let item = if ordinal % 100 == 0 {
                    user(ordinal, Some("shared"))
                } else if ordinal % 3 == 0 {
                    agent(ordinal, Some("shared"))
                } else {
                    tool(ordinal, Some("shared"))
                };
                set(&mut p, &item);
                map.insert(ordinal, item);
            }
        }
        check(&p, &map, false);
        assert!(
            p.reclassified < 30000 * 8,
            "{} candidate visits",
            p.reclassified
        );
        assert!(
            p.len() < 1000,
            "collapsed work should stay grouped: {}",
            p.len()
        );
    }
    #[test]
    fn live_steps_and_same_turn_steers_do_not_hide_the_current_work() {
        let mut p = Projection::default();
        p.set_running(true);
        let mut map = BTreeMap::new();
        for item in [
            user(1, Some("t")),
            tool(2, Some("t")),
            tool(3, Some("t")),
            user(4, Some("t")),
            user(5, Some("t")),
        ] {
            set(&mut p, &item);
            map.insert(item.ordinal, item);
        }
        check(&p, &map, true);
        assert!(p.visible(3));
        assert!(!p.visible(2));
        let outside = user(6, None);
        set(&mut p, &outside);
        map.insert(6, outside);
        check(&p, &map, true);
        assert!(!p.visible(3));
        p.set_running(false);
        check(&p, &map, false);
    }
    #[test]
    fn group_expansion_ranks_rows_without_materializing_a_second_document() {
        let mut p = Projection::default();
        for n in 1..=3 {
            set(&mut p, &tool(n, None));
        }
        assert_eq!(p.len(), 1);
        assert!(!p.visible(2));
        p.expand(2);
        p.rows_changed(2, 30000);
        assert_eq!(p.len(), 30003);
        for row in [0, 1, 2, 1024, 30001, 30002] {
            let visible = p.at(row).unwrap();
            let (n, part) = visible.anchor();
            assert_eq!(p.position(n, part), row);
        }
        assert!(p.visible(2));
        p.toggle(1);
        assert_eq!(p.len(), 1);
        assert_eq!(p.position(2, 20000), 0);
    }
    #[test]
    fn notice_levels_child_tools_and_pending_requests_remain_group_exceptions() {
        let mut p = Projection::default();
        let mut map = BTreeMap::new();
        let mut child = tool(5, None);
        if let ItemKind::ToolCall(c) = &mut child.kind {
            c.child_thread_ids.push("child".into());
        }
        let mut request:arco_proto::InteractionRequest=serde_json::from_value(serde_json::json!({"requestId":"request","title":"Approve","detail":null,"body":{"type":"permission","options":[]},"resolution":null})).unwrap();
        for item in [
            tool(1, None),
            item(
                2,
                ItemKind::Notice {
                    level: NoticeLevel::Info,
                    text: "info".into(),
                    detail: None,
                },
                None,
            ),
            item(
                3,
                ItemKind::Notice {
                    level: NoticeLevel::Warning,
                    text: "real warning".into(),
                    detail: None,
                },
                None,
            ),
            tool(4, None),
            child,
            item(6, ItemKind::Request(request.clone()), None),
            tool(7, None),
            item(
                8,
                ItemKind::Notice {
                    level: NoticeLevel::Warning,
                    text: "Under-development features enabled: fixture".into(),
                    detail: None,
                },
                None,
            ),
            item(
                9,
                ItemKind::Notice {
                    level: NoticeLevel::Error,
                    text: "error".into(),
                    detail: None,
                },
                None,
            ),
        ] {
            set(&mut p, &item);
            map.insert(item.ordinal, item);
        }
        check(&p, &map, false);
        assert!(p.visible(3) && p.visible(5) && p.visible(9));
        request.resolution = Some(arco_proto::RequestResolution::Cancelled);
        let resolved = item(6, ItemKind::Request(request), None);
        set(&mut p, &resolved);
        map.insert(6, resolved);
        check(&p, &map, false);
        assert!(matches!(
            p.at(p.position(6, 0)),
            Some(Visible::Group { ordinal: 6, .. })
        ));
    }
    #[test]
    fn empty_completed_text_and_docked_approvals_do_not_split_visible_work() {
        let mut p = Projection::default();
        p.set_running(true);
        let mut map = BTreeMap::new();
        let pending=item(2,ItemKind::Request(serde_json::from_value(serde_json::json!({"requestId":"r","title":"Approve","body":{"type":"permission","options":[]},"resolution":null})).unwrap()),None);
        for item in [
            tool(1, None),
            pending,
            tool(3, None),
            item(
                4,
                ItemKind::AgentMessage {
                    text: " ".into(),
                    streaming: false,
                },
                None,
            ),
        ] {
            set(&mut p, &item);
            map.insert(item.ordinal, item);
        }
        check(&p, &map, true);
        assert_eq!(p.len(), 2);
        assert!(p.visible(3));
        assert!(!p.visible(2) && !p.visible(4));
        let mut p = Projection::default();
        let mut map = BTreeMap::new();
        for item in [
            agent(1, None),
            item(
                2,
                ItemKind::Reasoning {
                    text: " ".into(),
                    streaming: false,
                },
                None,
            ),
            agent(3, None),
        ] {
            set(&mut p, &item);
            map.insert(item.ordinal, item);
        }
        check(&p, &map, false);
        assert!(!p.records.get(1).unwrap().folded);
        p.text_delta(2, "late detail", 1);
        assert!(!p.records.get(2).unwrap().hidden);
        p.expand(2);
        assert!(p.visible(2));
        assert!(p.records.get(1).unwrap().folded);
    }
    #[test]
    fn hiding_a_group_endpoint_normalizes_live_identity_across_ordinal_gaps() {
        let mut p = Projection::default();
        p.set_running(true);
        for n in [10, 30, 50] {
            set(&mut p, &tool(n, Some("turn")));
        }
        let blank = item(
            50,
            ItemKind::AgentMessage {
                text: " ".into(),
                streaming: false,
            },
            Some("turn"),
        );
        set(&mut p, &blank);
        assert!(matches!(p.at(0), Some(Visible::Group { live: true, .. })));
        assert!(p.visible(30));
        assert!(!p.visible(50));
        let blank = item(
            10,
            ItemKind::Reasoning {
                text: "".into(),
                streaming: false,
            },
            Some("turn"),
        );
        set(&mut p, &blank);
        assert_eq!(p.len(), 1);
        assert!(matches!(p.at(0), Some(Visible::Item { ordinal: 30, .. })));
    }
    #[test]
    fn moving_the_first_steer_does_not_rescan_an_unchanged_older_prefix() {
        let mut p = Projection::default();
        let n = 3000;
        for ordinal in 1..=n {
            set(&mut p, &agent(ordinal, None));
        }
        set(&mut p, &tool(n + 1, None));
        let before = p.reclassified;
        for ordinal in (n + 2..=2 * n).rev() {
            set(&mut p, &user(ordinal, Some("shared")));
        }
        assert!(
            p.reclassified - before < 4 * n as usize,
            "{} extra visits",
            p.reclassified - before
        );
    }
    #[test]
    fn late_stream_snapshots_and_maximum_ordinal_end_close_the_right_turn() {
        let mut p = Projection::default();
        p.set_running(true);
        let mut map = BTreeMap::new();
        for item in [
            user(0, None),
            agent(1, None),
            tool(2, None),
            agent(3, None),
            end(u64::MAX),
        ] {
            set(&mut p, &item);
            map.insert(item.ordinal, item);
        }
        check(&p, &map, true);
        assert!(p.records.get(1).unwrap().folded);
        let streaming = item(
            1,
            ItemKind::AgentMessage {
                text: "still emitting".into(),
                streaming: true,
            },
            None,
        );
        set(&mut p, &streaming);
        map.insert(1, streaming);
        check(&p, &map, true);
        assert!(!p.records.get(1).unwrap().folded);
    }
}

#[cfg(all(test, windows))]
mod render_tests {
    use super::*;
    use cpui::{App, Ui, accesskit::Role};
    use serde_json::json;
    struct Fixture(crate::Conversation);
    impl App for Fixture {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    fn fixture() -> Fixture {
        let mut app = crate::Conversation::default();
        app.product.ready = true;
        app.product.connected = true;
        app.product.prefs = json!({"language":"zh","theme":"light","themeId":"default"});
        let thread:arco_proto::ThreadSummary=serde_json::from_value(json!({"id":"fixture","nativeId":"fixture","agentId":"codex","title":"Fixture","cwd":"C:/fixture","source":"cli","status":"idle","updatedAt":0,"live":false,"resumable":true,"childCount":0,"archived":false})).unwrap();
        app.selected = "fixture".into();
        app.upsert(vec![thread.clone()]);
        app.product.thread = Some(thread);
        Fixture(app)
    }
    fn opened_fixture(items: Vec<Item>, has_more: bool) -> Fixture {
        let mut fixture = fixture();
        let thread = fixture.0.product.thread.clone().unwrap();
        fixture.0.update_model(crate::backend::Update::opened(
            fixture.0.generation,
            arco_proto::rpc::ThreadOpenResult {
                thread,
                items,
                has_more,
                seq: 17,
                options: vec![],
                commands: vec![],
                usage: Default::default(),
                queue: vec![],
            },
        ));
        fixture.0.finish_history_for_test();
        fixture
    }
    fn assert_history_request(
        requests: &mut tokio::sync::mpsc::UnboundedReceiver<crate::backend::Command>,
        generation: u64,
    ) {
        let mut reads = Vec::new();
        while let Ok(request) = requests.try_recv() {
            if let crate::backend::Command::Earlier(generation, thread, before, snapshot_seq) =
                request
            {
                reads.push((generation, thread, before, snapshot_seq));
            }
        }
        assert_eq!(reads, vec![(generation, "fixture".into(), 100, 17)]);
    }
    fn item(n: u64, kind: ItemKind) -> Item {
        Item {
            id: n.to_string(),
            ordinal: n,
            ts: None,
            turn_id: Some("turn".into()),
            kind,
        }
    }
    fn tool(n: u64) -> Item {
        item(n,ItemKind::ToolCall(serde_json::from_value(json!({"callId":n.to_string(),"kind":"execute","title":format!("command {n}"),"status":"completed","content":[],"locations":[],"childThreadIds":[]})).unwrap()))
    }
    fn has(d: &crate::test_driver::Driver<Fixture>, text: &str) -> bool {
        d.nodes()
            .iter()
            .any(|(_, n)| n.value().is_some_and(|v| v.contains(text)))
    }
    #[test]
    fn collapsed_work_search_reveal_and_copy_use_the_same_visible_members() {
        let mut f = fixture();
        for item in [
            item(
                0,
                ItemKind::UserMessage {
                    content: vec![arco_proto::ContentBlock::Text {
                        text: "steer".into(),
                    }],
                },
            ),
            item(
                1,
                ItemKind::AgentMessage {
                    text: "preamble 中文".into(),
                    streaming: false,
                },
            ),
            tool(2),
            item(
                3,
                ItemKind::Reasoning {
                    text: "reason details".into(),
                    streaming: false,
                },
            ),
            item(
                4,
                ItemKind::AgentMessage {
                    text: "final answer".into(),
                    streaming: false,
                },
            ),
        ] {
            f.0.timeline.set(item);
        }
        let mut d = crate::test_driver::Driver::with_size(f, 1000., 720.);
        let label = "已执行 3 步 · 运行 1 条命令";
        assert!(!has(&d, "preamble 中文"));
        assert!(has(&d, "final answer"));
        let range = cpui::SelectionRange {
            start: cpui::SelectionPoint {
                order: [0, 0, 0],
                byte: 0,
            },
            end: cpui::SelectionPoint {
                order: [4, 0, 0],
                byte: usize::MAX,
            },
        };
        assert_eq!(
            d.app.0.timeline.selection_text(range),
            "steer\nfinal answer"
        );
        d.click(Role::Button, label);
        d.frame();
        assert!(has(&d, "preamble 中文"));
        assert_eq!(d.node(Role::Button, label).is_expanded(), Some(true));
        assert_eq!(
            d.app.0.timeline.selection_text(range),
            "steer\npreamble 中文\nfinal answer"
        );
        d.click(Role::Button, "思考 reason details");
        d.frame();
        assert!(has(&d, "reason details"));
        assert_eq!(
            d.app.0.timeline.selection_text(range),
            "steer\npreamble 中文\nreason details\nfinal answer"
        );
        d.app.0.timeline.projection.toggle(1);
        d.frame();
        d.app.0.product.find_results = json!({"matches":[{"ordinal":1}]});
        d.app.0.product.find_at = 0;
        d.app.0.find_target();
        d.frame();
        d.frame();
        assert!(has(&d, "preamble 中文"));
    }
    #[test]
    fn a_search_reveals_a_folded_answer_after_older_history_arrives() {
        let mut f = opened_fixture(
            vec![item(
                100,
                ItemKind::AgentMessage {
                    text: "recent".into(),
                    streaming: false,
                },
            )],
            true,
        );
        let (backend, mut requests) = crate::backend::Backend::recording();
        f.0.backend = Some(backend);
        let mut d = crate::test_driver::Driver::with_size(f, 1000., 720.);
        d.app.0.product.find_results = json!({"matches":[{"ordinal":1}]});
        d.app.0.product.find_at = 0;
        d.app.0.find_target();
        d.frame();
        assert_eq!(d.app.0.find_reveal, Some(1));
        assert!(d.app.0.loading);
        assert_history_request(&mut requests, d.app.0.generation);
        let older = vec![
            item(
                1,
                ItemKind::AgentMessage {
                    text: "older preamble 中文".into(),
                    streaming: false,
                },
            ),
            tool(2),
            item(
                3,
                ItemKind::AgentMessage {
                    text: "older final".into(),
                    streaming: false,
                },
            ),
        ];
        d.app.0.update_model(crate::backend::Update::Earlier(
            d.app.0.generation,
            arco_proto::rpc::ThreadItemsResult {
                items: older,
                has_more: false,
            },
        ));
        d.app.0.finish_history_for_test();
        d.frame();
        d.frame();
        assert!(has(&d, "older preamble 中文"));
        assert!(d.app.0.restore.is_none());
        assert!(d.app.0.find_reveal.is_none());
    }
    #[test]
    fn a_group_header_bookmark_with_a_zero_row_first_member_stops_loading_history() {
        let mut f = fixture();
        let thread = f.0.product.thread.clone().unwrap();
        f.0.bookmarks.insert("fixture".into(), (1, usize::MAX, 0.));
        f.0.open("fixture".into());
        f.0.update_model(crate::backend::Update::opened(
            f.0.generation,
            arco_proto::rpc::ThreadOpenResult {
                thread,
                items: vec![
                    item(
                        1,
                        ItemKind::AgentMessage {
                            text: "".into(),
                            streaming: false,
                        },
                    ),
                    tool(2),
                    item(
                        3,
                        ItemKind::AgentMessage {
                            text: "final".into(),
                            streaming: false,
                        },
                    ),
                ],
                has_more: true,
                seq: 0,
                options: vec![],
                commands: vec![],
                usage: Default::default(),
                queue: vec![],
            },
        ));
        f.0.finish_history_for_test();
        assert!(!f.0.timeline.rows.iter().any(|r| r.ordinal == 1));
        let mut d = crate::test_driver::Driver::with_size(f, 1000., 720.);
        d.frame();
        assert!(d.app.0.restore.is_none());
        assert!(!d.app.0.loading);
        assert!(d.app.0.has_more);
    }
    #[test]
    fn closing_or_replacing_a_search_cancels_its_pending_history_reveal() {
        for close in [true, false] {
            let mut f = opened_fixture(
                vec![item(
                    100,
                    ItemKind::AgentMessage {
                        text: "recent".into(),
                        streaming: false,
                    },
                )],
                true,
            );
            let (backend, mut requests) = crate::backend::Backend::recording();
            f.0.backend = Some(backend);
            f.0.product.find_open = true;
            let mut d = crate::test_driver::Driver::with_size(f, 1000., 720.);
            d.app.0.product.find_results = json!({"matches":[{"ordinal":1}]});
            d.app.0.find_target();
            d.frame();
            assert!(d.app.0.loading);
            assert_history_request(&mut requests, d.app.0.generation);
            if close {
                d.click(Role::Button, "关闭查找");
                d.frame();
            } else {
                d.app.0.product.find = "missing".into();
                d.app.0.submit_find();
                let id = d.app.0.product.next;
                d.app.0.receive_reply(id, json!({"matches":[]}));
            }
            assert!(d.app.0.find_reveal.is_none());
            assert!(d.app.0.restore.is_none());
            let older = vec![
                item(
                    1,
                    ItemKind::AgentMessage {
                        text: "older hidden preamble".into(),
                        streaming: false,
                    },
                ),
                tool(2),
                item(
                    3,
                    ItemKind::AgentMessage {
                        text: "older final".into(),
                        streaming: false,
                    },
                ),
            ];
            d.app.0.update_model(crate::backend::Update::Earlier(
                d.app.0.generation,
                arco_proto::rpc::ThreadItemsResult {
                    items: older,
                    has_more: true,
                },
            ));
            d.app.0.finish_history_for_test();
            d.frame();
            d.frame();
            assert!(!has(&d, "older hidden preamble"), "close={close}");
            assert!(!d.app.0.loading, "close={close}");
            assert!(d.app.0.has_more);
        }
    }
    #[test]
    fn closing_a_search_cancels_its_restore_while_an_event_pin_delays_it() {
        let mut f = fixture();
        f.0.timeline.set(item(
            100,
            ItemKind::AgentMessage {
                text: "recent".into(),
                streaming: false,
            },
        ));
        f.0.has_more = true;
        f.0.product.find_open = true;
        let mut d = crate::test_driver::Driver::with_size(f, 1000., 720.);
        d.app.0.product.find_results = json!({"matches":[{"ordinal":1}]});
        d.app.0.find_target();
        d.frame();
        let older = vec![
            item(
                1,
                ItemKind::AgentMessage {
                    text: "older preamble".into(),
                    streaming: false,
                },
            ),
            tool(2),
            item(
                3,
                ItemKind::AgentMessage {
                    text: "older final".into(),
                    streaming: false,
                },
            ),
        ];
        d.app.0.update_model(crate::backend::Update::Earlier(
            d.app.0.generation,
            arco_proto::rpc::ThreadItemsResult {
                items: older,
                has_more: true,
            },
        ));
        d.app.0.finish_history_for_test();
        d.app.0.bookmarks.insert("fixture".into(), (100, 0, 0.));
        d.app.0.event(
            1,
            arco_proto::ThreadEvent::ItemUpdated {
                item: item(
                    100,
                    ItemKind::AgentMessage {
                        text: "recent update".into(),
                        streaming: false,
                    },
                ),
            },
        );
        assert!(d.app.0.pinned.is_some());
        d.frame();
        assert!(d.app.0.restore.is_some());
        assert_eq!(d.app.0.find_reveal, Some(1));
        d.app.0.close_find();
        assert!(d.app.0.restore.is_none());
        for _ in 0..3 {
            d.frame();
        }
        assert!(d.app.0.find_reveal.is_none());
        assert!(!d.app.0.loading);
    }
    #[test]
    fn queued_messages_and_expanded_commands_fit_the_conversation_column() {
        use crate::{assets, test_driver::Driver};
        use arco_proto::{ContentBlock, QueuedMessage, ToolContent};
        struct Pane(crate::Conversation);
        impl App for Pane {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                assets::set_current(&self.0.product.prefs, ui.theme().is_dark());
                ui.column().fill().children(|ui| self.0.conversation(ui));
            }
        }
        let commands = [
            r#"$ErrorActionPreference = 'Stop'; $installRoot = [IO.Path]::GetFullPath((Join-Path $env:LOCALAPPDATA "Arco\bin"))"#,
            r#"$ErrorActionPreference = 'Stop'; Get-ChildItem -Path $installRoot -Filter "arco*.exe""#,
        ];
        for (width, dark, name) in [
            (1152., false, "queue-light"),
            (880., true, "queue-dark"),
            (390., false, "queue-narrow"),
        ] {
            let mut app = crate::render_tests::conversation_fixture();
            app.timeline = Default::default();
            app.snapshot_ready = true;
            app.product.connected = true;
            app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
            app.product.usage.output_speed = Some(arco_proto::OutputSpeed {
                tokens: 640,
                ms: 10000,
                approximate: true,
                basis: Some(arco_proto::OutputSpeedBasis::TurnAverage),
                elapsed_micros: None,
            });
            app.product.usage.last_turn = Some(arco_proto::TokenUsage {
                input: Some(12000),
                context_window: Some(100000),
                ..Default::default()
            });
            app.product.agents.push(serde_json::from_value(json!({"id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}})).unwrap());
            for (i, command) in commands.iter().enumerate() {
                let mut step = tool(1 + i as u64);
                let ItemKind::ToolCall(call) = &mut step.kind else {
                    unreachable!()
                };
                call.title = command.to_string();
                call.content.push(ToolContent::Terminal {
                    command: Some(command.to_string()),
                    cwd: None,
                    output: "Arco.exe\n".into(),
                    output_deferred: None,
                    exit_code: Some(0),
                });
                app.timeline.set(step);
            }
            app.timeline.set(item(
                3,
                ItemKind::AgentMessage {
                    text: "已找到桌面安装目录，正在核对程序路径。".into(),
                    streaming: false,
                },
            ));
            app.product.queue.push(QueuedMessage {
                id: "queue-one".into(),
                content: vec![ContentBlock::Text {
                    text: "还有上下文都给我配置为 1m，950k 再压缩".into(),
                }],
            });
            if width < 900. {
                app.product.queue.push(QueuedMessage {
                    id: "queue-two".into(),
                    content: vec![
                        ContentBlock::Text {
                            text: "检查日志并保留完整的配置文件和安装记录。".repeat(5),
                        },
                        ContentBlock::File {
                            name: None,
                            path: "C:/work/logs/install.log".into(),
                        },
                    ],
                });
            }
            let (backend, mut recorded) = crate::backend::Backend::recording();
            app.backend = Some(backend);
            let height = if width < 480. { 850. } else { 620. };
            let mut d = Driver {
                r: cpui::Offscreen::with_fonts(
                    width,
                    height,
                    1.,
                    &assets::fonts(&app.product.prefs),
                )
                .unwrap(),
                ctx: cpui::Context::new(cpui::Theme {
                    motion: 0.,
                    ..assets::theme(&app.product.prefs, dark)
                }),
                app: Pane(app),
            };
            for _ in 0..4 {
                d.frame();
            }
            let label = "已执行 2 步 · 运行 2 条命令";
            d.click(Role::Button, label);
            for _ in 0..4 {
                d.frame();
            }
            crate::render_tests::save(&d.r, name);
            let nodes = d.nodes();
            let speed = d.node(Role::Button, "64.0 t/s").bounds().unwrap();
            assert!(
                speed.height() <= 28. && speed.x1 <= width as f64,
                "{speed:?}"
            );
            for (command, label) in commands.iter().zip(["命令 1", "命令 2"]) {
                let button = d.node(Role::Button, command);
                assert!(
                    button
                        .description()
                        .is_some_and(|tip| tip.starts_with(label))
                );
            }
            assert!(!nodes.iter().any(|(_, n)| {
                n.role() != Role::Button
                    && n.value()
                        .or_else(|| n.label())
                        .is_some_and(|v| v.contains("$installRoot"))
            }));
            let [first, second] = commands.map(|c| d.node(Role::Button, c).bounds().unwrap());
            assert!(
                first.height() >= 36. && second.y0 - first.y1 >= 4.,
                "{first:?}, {second:?}"
            );
            let edit = d.node(Role::Button, "退回编辑").bounds().unwrap();
            let steer = d.node(Role::Button, "引导").bounds().unwrap();
            let inset = ((width - 736.) * 0.5).max(20.) as f64;
            assert!(
                edit.x1 < steer.x0 && steer.x1 <= width as f64 - inset,
                "{edit:?} {steer:?}"
            );
            assert!(second.x0 >= inset && second.x1 <= width as f64 - inset);
            d.click(Role::Button, commands[0]);
            for _ in 0..4 {
                d.frame();
            }
            crate::render_tests::save(&d.r, &format!("{name}-detail"));
            assert_eq!(d.node(Role::Button, commands[0]).is_expanded(), Some(true));
            assert!(
                d.nodes()
                    .iter()
                    .any(|(_, n)| n.value() == Some(commands[0]))
            );
            if width == 1152. {
                d.ctx.input.pointer = Some((
                    ((speed.x0 + speed.x1) * 0.5) as f32,
                    ((speed.y0 + speed.y1) * 0.5) as f32,
                ));
                d.frame();
                std::thread::sleep(std::time::Duration::from_millis(550));
            } else {
                d.click(Role::Button, "64.0 t/s");
            }
            for _ in 0..4 {
                d.frame();
            }
            crate::render_tests::save(&d.r, &format!("{name}-speed"));
            let details = d.nodes();
            for text in ["640 tokens", "10.00 s"] {
                let bounds = details
                    .iter()
                    .find_map(|(_, n)| {
                        (n.value() == Some(text) || n.label() == Some(text))
                            .then(|| n.bounds())
                            .flatten()
                    })
                    .expect(text);
                assert!(bounds.x0 >= 0. && bounds.x1 <= width as f64 && bounds.y1 < speed.y0);
            }
            d.ctx.input.pointer = None;
            if width != 1152. {
                d.click(Role::Button, "64.0 t/s");
            }
            for _ in 0..4 {
                d.frame();
            }
            for (button, method) in [
                ("引导", "threads.steerQueued"),
                ("取消", "threads.cancelQueued"),
                ("退回编辑", "threads.editQueued"),
            ] {
                d.click(Role::Button, button);
                let mut sent = false;
                while let Ok(command) = recorded.try_recv() {
                    if let crate::backend::Command::Rpc(_, name, params) = command
                        && name == method
                    {
                        assert_eq!(params["queueId"], "queue-one");
                        assert_eq!(params["threadId"], d.app.0.selected);
                        sent = true;
                    }
                }
                assert!(sent, "missing {method}");
            }
        }
    }

    #[test]
    fn expanded_work_groups_keep_a_virtual_window_and_fit_large_text() {
        let mut f = fixture();
        for n in 1..=2000 {
            f.0.timeline.set(tool(n));
        }
        let mut d = crate::test_driver::Driver::with_size(f, 640., 720.);
        let label = "已执行 2000 步 · 运行 2000 条命令";
        assert!(d.nodes().len() < 180);
        d.ctx.set_text_scale(cpui::TextScale::Fixed(1.5));
        d.frame();
        let bounds = d.node(Role::Button, label).bounds().unwrap();
        assert!(bounds.x0 >= 0. && bounds.x1 <= 640.);
        d.click(Role::Button, label);
        for _ in 0..4 {
            d.frame();
        }
        assert!(d.nodes().len() < 220, "{} nodes", d.nodes().len());
        assert_eq!(d.app.0.timeline.projection.len(), 2001);
        d.app.0.timeline.delta("2000", "new output");
        d.frame();
        assert!(d.nodes().len() < 220);
    }
}
