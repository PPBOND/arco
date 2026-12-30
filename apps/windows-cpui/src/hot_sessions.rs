use crate::{
    application::ToolLoad, backend::Deltas, continuity::Past, reading::Place, timeline::Timeline,
    work_log::Disclosure,
};
use arco_proto::{
    ConfigOption, ContentBlock, QueuedMessage, SlashCommand, ThreadEvent, ThreadSummary,
    ThreadUsage,
};
use std::{
    collections::{HashMap, VecDeque},
    mem::size_of,
    time::{Duration, Instant},
};

/// How much text of an open answer waits in a kept session, a quarter of what one merged run can
/// bring to an open one. After more than that the session is read again.
const TAIL_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DirtyReason {
    ContentChanged,
    SequenceGap,
    Disconnected,
    Resync,
}

#[derive(Default)]
pub(crate) struct State {
    pub timeline: Timeline,
    pub past: Past,
    pub thread: Option<ThreadSummary>,
    pub options: Vec<ConfigOption>,
    pub commands: Vec<SlashCommand>,
    pub queue: Vec<QueuedMessage>,
    pub usage: ThreadUsage,
    pub seq: u64,
    pub snapshot_seq: u64,
    pub history_before: Option<u64>,
    pub has_more: bool,
    pub tool_loads: HashMap<String, ToolLoad>,
    pub tool_disclosures: HashMap<String, Disclosure>,
    pub dirty: Option<DirtyReason>,
    pub tail_anchor: Option<Place>,
    /// The item that is still being written at the end, and its text since the session was put
    /// away. Nothing parses it before the session opens again.
    pub tail: Option<(String, String)>,
}

impl State {
    fn trim_to_page(&mut self, anchor: Option<Place>) -> Option<()> {
        if self.dirty.is_some() {
            return None;
        }
        // Later updates may have affected the omitted prefix, and what is under way can change
        // out of sight. Such a page only shows until a fresh snapshot takes its place.
        let confirmed = self.seq == self.snapshot_seq && self.timeline.can_retain_tail();
        let first = self.timeline.retain_tail(50)?;
        if !confirmed {
            self.mark_dirty(DirtyReason::Resync);
        }
        self.history_before = Some(first);
        self.has_more = true;
        let here = |at| self.timeline.projection.contains(at);
        self.tail_anchor = anchor.filter(|place| place.ordinal().is_some_and(here));
        self.tool_loads
            .retain(|id, _| self.timeline.tools.contains_key(id));
        self.tool_disclosures
            .retain(|id, _| self.timeline.tools.contains_key(id));
        Some(())
    }

    pub(crate) fn mark_dirty(&mut self, reason: DirtyReason) {
        self.dirty.get_or_insert(reason);
        // Matching IDs on the next page cannot validate edits to an older cached item.
        self.timeline.provisional = true;
    }

    fn event(&mut self, event: ThreadEvent, metadata: usize, limit: usize) -> Option<usize> {
        match event {
            // Token and status updates leave the catalogue, queue and tool maps untouched.
            ThreadEvent::Summary { thread } => {
                let base = metadata - self.summary_bytes(metadata)?;
                self.thread = Some(thread);
                return Some(base + self.summary_bytes(limit.checked_sub(base)?)?);
            }
            ThreadEvent::Usage { usage } => {
                let base = metadata - self.usage_bytes(metadata)?;
                self.usage = usage;
                return Some(base + self.usage_bytes(limit.checked_sub(base)?)?);
            }
            ThreadEvent::Options { options } => self.options = options,
            ThreadEvent::Commands { commands } => self.commands = commands,
            ThreadEvent::Queue { messages } => self.queue = messages,
            ThreadEvent::TextDelta { item_id, delta } => {
                self.append(item_id, delta);
                return Some(metadata);
            }
            ThreadEvent::ItemAdded { .. } | ThreadEvent::ItemUpdated { .. } => {
                self.mark_dirty(DirtyReason::ContentChanged);
                return Some(metadata);
            }
        }
        self.metadata_bytes(limit)
    }

    /// Takes a merged run as its single events would be taken, without splitting it up again.
    fn deltas(&mut self, mut run: Deltas) {
        let last = run.last();
        if last <= self.seq {
            return;
        }
        if self.seq.saturating_add(1) < run.first {
            self.mark_dirty(DirtyReason::SequenceGap);
        }
        let previous = std::mem::replace(&mut self.seq, last);
        if self.dirty.is_some() {
            return;
        }
        let text = if previous >= run.first {
            run.text
                .split_off(run.ends[(previous - run.first) as usize])
        } else {
            run.text
        };
        self.append(run.item, text);
    }

    /// Keeps text that only extends the open answer at the end. Anything else needs a new snapshot.
    fn append(&mut self, item: String, delta: String) {
        if self.dirty.is_some() {
            return;
        }
        match &mut self.tail {
            Some((id, text))
                if *id == item && text.len().saturating_add(delta.len()) <= TAIL_BYTES =>
            {
                text.push_str(&delta);
            }
            None if delta.len() <= TAIL_BYTES && self.timeline.streams_last(&item) => {
                self.tail = Some((item, delta));
            }
            _ => self.mark_dirty(DirtyReason::ContentChanged),
        }
    }

    fn tail_bytes(&self) -> usize {
        let Some((item, text)) = &self.tail else {
            return 0;
        };
        item.capacity().saturating_add(text.capacity())
    }

    /// A dirty page stays provisional until the new snapshot replaces it.
    fn catch_up(&mut self) {
        if let Some((item, text)) = self.tail.take()
            && self.dirty.is_none()
        {
            if self.timeline.streams_last(&item) {
                self.timeline.catch_up(item, text);
            } else {
                self.mark_dirty(DirtyReason::ContentChanged);
            }
        }
    }

    fn summary_bytes(&self, limit: usize) -> Option<usize> {
        let mut budget = Budget::new(limit);
        if let Some(thread) = &self.thread {
            budget.add(size_of::<ThreadSummary>())?;
            for text in [
                &thread.id,
                &thread.agent_id,
                &thread.native_id,
                &thread.title,
            ] {
                budget.string(text)?;
            }
            for text in [
                &thread.preview,
                &thread.cwd,
                &thread.origin,
                &thread.model,
                &thread.unseen_failure_id,
                &thread.after_answer,
            ]
            .into_iter()
            .flatten()
            {
                budget.string(text)?;
            }
            if let Some(turn) = &thread.last_turn
                && let Some(error) = &turn.error
            {
                budget.string(error)?;
            }
            if let Some(parent) = &thread.parent {
                budget.string(&parent.thread_id)?;
                if let Some(call) = &parent.call_id {
                    budget.string(call)?;
                }
            }
        }
        Some(budget.finish())
    }

    fn usage_bytes(&self, limit: usize) -> Option<usize> {
        let mut budget = Budget::new(limit);
        budget.add(
            self.usage
                .rate_limits
                .capacity()
                .checked_mul(size_of::<arco_proto::RateLimit>())?,
        )?;
        for rate in &self.usage.rate_limits {
            budget.string(&rate.label)?;
            if let Some(detail) = &rate.detail {
                budget.string(detail)?;
            }
        }
        Some(budget.finish())
    }

    fn metadata_bytes(&self, limit: usize) -> Option<usize> {
        let mut budget = Budget::new(limit);
        budget.add(size_of::<Self>())?;
        budget.add(self.past.bytes())?;
        budget.add(self.summary_bytes(budget.remaining())?)?;
        budget.add(self.usage_bytes(budget.remaining())?)?;
        self.count_options(&mut budget)?;
        budget.add(
            self.queue
                .capacity()
                .checked_mul(size_of::<QueuedMessage>())?,
        )?;
        for message in &self.queue {
            budget.string(&message.id)?;
            budget.add(
                message
                    .content
                    .capacity()
                    .checked_mul(size_of::<ContentBlock>())?,
            )?;
            for block in message.content.iter() {
                content_bytes(&mut budget, block)?;
            }
        }
        budget.add(
            self.tool_loads
                .capacity()
                .checked_mul(size_of::<(String, ToolLoad)>() + 32)?,
        )?;
        for (id, load) in &self.tool_loads {
            budget.string(id)?;
            if let ToolLoad::Failed(error) = load {
                budget.string(error)?;
            }
        }
        budget.add(
            self.tool_disclosures
                .capacity()
                .checked_mul(size_of::<(String, Disclosure)>() + 32)?,
        )?;
        for id in self.tool_disclosures.keys() {
            budget.string(id)?;
        }
        Some(budget.finish())
    }

    fn count_options(&self, budget: &mut Budget) -> Option<()> {
        budget.add(
            self.options
                .capacity()
                .checked_mul(size_of::<ConfigOption>())?,
        )?;
        for option in &self.options {
            for text in [&option.id, &option.name, &option.current_value] {
                budget.string(text)?;
            }
            if let Some(text) = &option.description {
                budget.string(text)?;
            }
            budget.add(
                option
                    .choices
                    .capacity()
                    .checked_mul(size_of::<arco_proto::ConfigChoice>())?,
            )?;
            for choice in &option.choices {
                budget.string(&choice.value)?;
                budget.string(&choice.name)?;
                for text in [&choice.description, &choice.group].into_iter().flatten() {
                    budget.string(text)?;
                }
            }
        }
        budget.add(
            self.commands
                .capacity()
                .checked_mul(size_of::<SlashCommand>())?,
        )?;
        for command in &self.commands {
            budget.string(&command.name)?;
            for text in [&command.description, &command.input_hint]
                .into_iter()
                .flatten()
            {
                budget.string(text)?;
            }
        }
        Some(())
    }
}

fn content_bytes(budget: &mut Budget, block: &ContentBlock) -> Option<()> {
    match block {
        ContentBlock::Text { text } => budget.string(text)?,
        ContentBlock::Image {
            mime_type,
            data,
            uri,
        } => {
            budget.string(mime_type)?;
            for text in [data, uri].into_iter().flatten() {
                budget.string(text)?;
            }
        }
        ContentBlock::File { path, name } => {
            budget.string(path)?;
            if let Some(name) = name {
                budget.string(name)?;
            }
        }
    }
    Some(())
}

pub(crate) struct Budget {
    limit: usize,
    bytes: usize,
}

impl Budget {
    pub(crate) fn new(limit: usize) -> Self {
        Self { limit, bytes: 0 }
    }

    pub(crate) fn add(&mut self, bytes: usize) -> Option<()> {
        self.bytes = self.bytes.checked_add(bytes)?;
        (self.bytes <= self.limit).then_some(())
    }

    pub(crate) fn string(&mut self, text: &String) -> Option<()> {
        self.add(text.capacity())
    }

    pub(crate) fn remaining(&self) -> usize {
        self.limit.saturating_sub(self.bytes)
    }

    pub(crate) fn finish(self) -> usize {
        self.bytes
    }
}

struct Entry {
    id: String,
    state: State,
    expires: Option<Instant>,
    timeline_bytes: usize,
    metadata_bytes: usize,
    items: usize,
    rows: usize,
}

impl Entry {
    fn trim_to_page(&mut self, limit: usize) -> Option<()> {
        self.state.trim_to_page(self.state.tail_anchor)?;
        self.timeline_bytes = self.state.timeline.cache_bytes(limit)?;
        self.metadata_bytes = self
            .state
            .metadata_bytes(limit.checked_sub(self.timeline_bytes)?)?;
        self.items = self.state.timeline.item_count();
        self.rows = self.state.timeline.rows.len();
        Some(())
    }

    fn bytes(&self) -> usize {
        self.timeline_bytes
            .saturating_add(self.metadata_bytes)
            .saturating_add(self.state.tail_bytes())
            .saturating_add(size_of::<Self>())
            .saturating_add(self.id.capacity())
    }
}

#[derive(Clone, Copy)]
struct Limits {
    count: usize,
    ttl: Option<Duration>,
    items: usize,
    rows: usize,
    bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            // These are shared limits across all retained conversations.
            count: 16,
            ttl: Some(Duration::from_secs(600)),
            items: 2400,
            rows: 16_384,
            bytes: 32 * 1024 * 1024,
        }
    }
}

#[derive(Default)]
pub(crate) struct Cache {
    entries: VecDeque<Entry>,
    limits: Limits,
    /// How often an update looked for its session.
    #[cfg(test)]
    lookups: usize,
    /// Full items delivered by sequence alone.
    #[cfg(test)]
    sequence_only: usize,
}

impl Cache {
    /// Remote rows remain subscribed within the existing LRU and aggregate memory budgets.
    /// Disconnect and host changes still invalidate the replica.
    pub(crate) fn set_remote(&mut self, remote: bool) {
        self.limits.ttl = if remote { None } else { Limits::default().ttl };
    }

    pub(crate) fn compact(&self, state: &mut State, anchor: Option<Place>) -> Option<()> {
        // Bound per-switch measurement work even with a larger total cache.
        if state.timeline.item_count() <= self.limits.items.min(600)
            && state.timeline.rows.len() <= self.limits.rows.min(4096)
        {
            return Some(());
        }
        state.trim_to_page(anchor)
    }

    pub(crate) fn put(&mut self, id: String, mut state: State, now: Instant) -> Vec<String> {
        // A queued expansion must not grow a parked timeline after it has been measured.
        state.timeline.cancel_code_expansion();
        let mut evicted = self.expire(now);
        evicted.retain(|expired| expired != &id);
        self.remove(&id);
        state
            .tool_loads
            .retain(|_, load| !matches!(load, ToolLoad::Loading));
        let items = state.timeline.item_count();
        let rows = state.timeline.rows.len();
        let measured = (!state.timeline.has_pending_final()
            && items <= self.limits.items
            && rows <= self.limits.rows)
            .then(|| {
                let limit = self
                    .limits
                    .bytes
                    .checked_sub(size_of::<Entry>())?
                    .checked_sub(id.capacity())?;
                let timeline_bytes = state.timeline.cache_bytes(limit)?;
                let metadata_bytes = state.metadata_bytes(limit.checked_sub(timeline_bytes)?)?;
                Some((timeline_bytes, metadata_bytes))
            })
            .flatten();
        let Some((timeline_bytes, metadata_bytes)) = measured else {
            evicted.push(id);
            return evicted;
        };
        self.entries.push_back(Entry {
            id,
            state,
            expires: self.limits.ttl.map(|ttl| now + ttl),
            timeline_bytes,
            metadata_bytes,
            items,
            rows,
        });
        evicted.extend(self.trim());
        evicted
    }

    pub(crate) fn take(&mut self, id: &str, now: Instant) -> (Option<State>, Vec<String>) {
        let evicted = self.expire(now);
        let mut state = self.remove(id);
        if let Some(state) = &mut state {
            state.catch_up();
        }
        (state, evicted)
    }

    pub(crate) fn remove(&mut self, id: &str) -> Option<State> {
        let position = self.entries.iter().position(|entry| entry.id == id)?;
        self.entries.remove(position).map(|entry| entry.state)
    }

    pub(crate) fn clear(&mut self) -> Vec<String> {
        self.entries.drain(..).map(|entry| entry.id).collect()
    }

    pub(crate) fn ids(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.id.as_str())
    }

    pub(crate) fn next_expiry(&self) -> Option<Instant> {
        self.entries.iter().filter_map(|entry| entry.expires).min()
    }

    pub(crate) fn expire(&mut self, now: Instant) -> Vec<String> {
        let mut evicted = Vec::new();
        self.entries.retain(|entry| {
            if entry.expires.is_some_and(|at| now >= at) {
                evicted.push(entry.id.clone());
                false
            } else {
                true
            }
        });
        evicted
    }

    fn lookup(&mut self, id: &str) -> Option<usize> {
        #[cfg(test)]
        {
            self.lookups += 1;
        }
        self.entries.iter().position(|entry| entry.id == id)
    }

    /// Takes a merged run of text with a single lookup.
    pub(crate) fn deltas(&mut self, run: Deltas) -> Vec<String> {
        let Some(at) = self.lookup(&run.thread) else {
            return Vec::new();
        };
        let entry = &mut self.entries[at];
        let before = entry.state.tail_bytes();
        entry.state.deltas(run);
        if entry.state.tail_bytes() <= before {
            return Vec::new();
        }
        let bytes = entry.bytes();
        self.trim_growth(at, bytes)
    }

    fn advance(&mut self, id: &str, seq: u64) -> Option<usize> {
        let at = self.lookup(id)?;
        let entry = &mut self.entries[at];
        if seq <= entry.state.seq {
            return None;
        }
        if entry.state.seq.checked_add(1) != Some(seq) {
            entry.state.mark_dirty(DirtyReason::SequenceGap);
        }
        entry.state.seq = seq;
        Some(at)
    }

    pub(crate) fn item_changed(&mut self, id: &str, seq: u64) {
        #[cfg(test)]
        {
            self.sequence_only += 1;
        }
        if let Some(at) = self.advance(id, seq) {
            self.entries[at]
                .state
                .mark_dirty(DirtyReason::ContentChanged);
        }
    }

    pub(crate) fn event(&mut self, id: &str, seq: u64, event: ThreadEvent) -> Vec<String> {
        let Some(at) = self.advance(id, seq) else {
            return Vec::new();
        };
        let entry = &mut self.entries[at];
        let before = entry.bytes();
        let fixed = before - entry.metadata_bytes;
        let limit = self.limits.bytes.saturating_sub(fixed);
        let Some(bytes) = entry.state.event(event, entry.metadata_bytes, limit) else {
            return vec![self.entries.remove(at).unwrap().id];
        };
        entry.metadata_bytes = bytes;
        let after = entry.bytes();
        if after <= before {
            return Vec::new();
        }
        self.trim_growth(at, after)
    }

    // Inactive events change neither row nor item counts. Only a larger allocation can overflow.
    fn trim_growth(&mut self, at: usize, bytes: usize) -> Vec<String> {
        if bytes > self.limits.bytes {
            return vec![self.entries.remove(at).unwrap().id];
        }
        if self.entries.len() == 1 {
            return Vec::new();
        }
        self.trim()
    }

    pub(crate) fn invalidate_agent(&mut self, agent: &str) {
        for entry in &mut self.entries {
            if entry
                .state
                .thread
                .as_ref()
                .is_some_and(|s| s.agent_id == agent)
            {
                entry.state.commands.clear();
                entry.state.options.clear();
                entry.metadata_bytes = entry
                    .state
                    .metadata_bytes(entry.metadata_bytes)
                    .expect("clearing options and commands cannot grow metadata");
                entry.state.mark_dirty(DirtyReason::ContentChanged);
            }
        }
    }

    pub(crate) fn mark_all_dirty(&mut self, reason: DirtyReason) {
        for entry in &mut self.entries {
            entry.state.mark_dirty(reason);
        }
    }

    pub(crate) fn mark_dirty(&mut self, id: &str, reason: DirtyReason) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
            entry.state.mark_dirty(reason);
        }
    }

    fn trim(&mut self) -> Vec<String> {
        let mut evicted = Vec::new();
        loop {
            let (items, rows, bytes) =
                self.entries
                    .iter()
                    .fold((0usize, 0usize, 0usize), |sum, entry| {
                        (
                            sum.0.saturating_add(entry.items),
                            sum.1.saturating_add(entry.rows),
                            sum.2.saturating_add(entry.bytes()),
                        )
                    });
            if self.entries.len() <= self.limits.count
                && items <= self.limits.items
                && rows <= self.limits.rows
                && bytes <= self.limits.bytes
            {
                break;
            }
            // Prefer discarding older pages to losing an entire subscription.
            // A failed trim may have consumed indexes, so evict it immediately.
            if self.entries.len() <= self.limits.count
                && let Some(at) = self.entries.iter().position(|entry| {
                    entry.items > 50
                        && entry.state.dirty.is_none()
                        && entry.state.seq == entry.state.snapshot_seq
                        && entry.state.timeline.can_retain_tail()
                })
            {
                if self.entries[at].trim_to_page(self.limits.bytes).is_none() {
                    evicted.push(self.entries.remove(at).unwrap().id);
                }
                continue;
            }
            let Some(entry) = self.entries.pop_front() else {
                break;
            };
            evicted.push(entry.id);
        }
        evicted
    }
}

#[path = "hot_sessions/tests.rs"]
#[cfg(test)]
mod tests;
