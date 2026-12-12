use crate::{application::ToolLoad, timeline::Timeline, work_log::Disclosure};
use arco_proto::{
    ConfigOption, ContentBlock, QueuedMessage, SlashCommand, ThreadEvent, ThreadSummary,
    ThreadUsage,
};
use std::{
    collections::{HashMap, VecDeque},
    mem::size_of,
    time::{Duration, Instant},
};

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
}

impl State {
    pub(crate) fn mark_dirty(&mut self, reason: DirtyReason) {
        self.dirty.get_or_insert(reason);
    }

    fn event(&mut self, seq: u64, event: ThreadEvent) -> bool {
        if seq <= self.seq {
            return false;
        }
        if self.seq.checked_add(1) != Some(seq) {
            self.mark_dirty(DirtyReason::SequenceGap);
        }
        self.seq = seq;
        match event {
            ThreadEvent::Summary { thread } => self.thread = Some(thread),
            ThreadEvent::Options { options } => self.options = options,
            ThreadEvent::Commands { commands } => self.commands = commands,
            ThreadEvent::Usage { usage } => self.usage = usage,
            ThreadEvent::Queue { messages } => self.queue = messages,
            ThreadEvent::ItemAdded { .. }
            | ThreadEvent::ItemUpdated { .. }
            | ThreadEvent::TextDelta { .. } => {
                self.mark_dirty(DirtyReason::ContentChanged);
                return false;
            }
        }
        true
    }

    fn metadata_bytes(&self, limit: usize) -> Option<usize> {
        let mut budget = Budget::new(limit);
        budget.add(size_of::<Self>())?;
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
            ]
            .into_iter()
            .flatten()
            {
                budget.string(text)?;
            }
            if let Some(parent) = &thread.parent {
                budget.string(&parent.thread_id)?;
                if let Some(call) = &parent.call_id {
                    budget.string(call)?;
                }
            }
        }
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
            for block in &message.content {
                content_bytes(&mut budget, block)?;
            }
        }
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
    expires: Instant,
    timeline_bytes: usize,
    metadata_bytes: usize,
    items: usize,
    rows: usize,
}

impl Entry {
    fn bytes(&self) -> usize {
        self.timeline_bytes
            .saturating_add(self.metadata_bytes)
            .saturating_add(size_of::<Self>())
            .saturating_add(self.id.capacity())
    }
}

#[derive(Clone, Copy)]
struct Limits {
    count: usize,
    ttl: Duration,
    items: usize,
    rows: usize,
    bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            count: 3,
            ttl: Duration::from_secs(30),
            items: 600,
            rows: 4096,
            bytes: 8 * 1024 * 1024,
        }
    }
}

#[derive(Default)]
pub(crate) struct Cache {
    entries: VecDeque<Entry>,
    limits: Limits,
}

impl Cache {
    pub(crate) fn put(&mut self, id: String, mut state: State, now: Instant) -> Vec<String> {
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
            expires: now + self.limits.ttl,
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
        (self.remove(id), evicted)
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
        self.entries.iter().map(|entry| entry.expires).min()
    }

    pub(crate) fn expire(&mut self, now: Instant) -> Vec<String> {
        let mut evicted = Vec::new();
        self.entries.retain(|entry| {
            if now >= entry.expires {
                evicted.push(entry.id.clone());
                false
            } else {
                true
            }
        });
        evicted
    }

    pub(crate) fn event(&mut self, id: &str, seq: u64, event: ThreadEvent) -> Vec<String> {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return Vec::new();
        };
        if entry.state.event(seq, event) {
            let Some(bytes) = entry.state.metadata_bytes(
                self.limits
                    .bytes
                    .saturating_sub(entry.timeline_bytes)
                    .saturating_sub(size_of::<Entry>())
                    .saturating_sub(entry.id.capacity()),
            ) else {
                self.remove(id);
                return vec![id.to_owned()];
            };
            entry.metadata_bytes = bytes;
        }
        self.trim()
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
            let Some(entry) = self.entries.pop_front() else {
                break;
            };
            evicted.push(entry.id);
        }
        evicted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Block, Picture};
    use arco_proto::{ContentBlock, Item, ItemKind};
    use std::{cell::RefCell, rc::Rc};

    fn state(items: usize) -> State {
        let mut state = State {
            seq: 37,
            snapshot_seq: 31,
            history_before: Some(9),
            has_more: true,
            ..Default::default()
        };
        for ordinal in 0..items as u64 {
            state.timeline.set(Item {
                id: ordinal.to_string(),
                ordinal,
                ts: None,
                turn_id: None,
                kind: ItemKind::UserMessage {
                    content: vec![ContentBlock::Text {
                        text: format!("Prepared 中文 item {ordinal}"),
                    }],
                },
            });
        }
        state
    }

    #[test]
    fn idle_round_trip_moves_prepared_rows_and_image_identity_without_repreparing() {
        let now = Instant::now();
        let mut cache = Cache::default();
        let image = Rc::new(RefCell::new(Picture::Still(
            cpui::Bitmap::from_rgba(1, 1, vec![0; 4]).unwrap(),
        )));
        let mut a = state(1);
        a.timeline.rows.push_back(crate::timeline::Row {
            ordinal: 8,
            part: 0,
            block: Block::Image(image.clone()),
        });
        a.tool_disclosures.insert(
            "tool".into(),
            Disclosure {
                expanded: true,
                raw: true,
            },
        );
        assert!(cache.put("A".into(), a, now).is_empty());
        assert!(cache.put("B".into(), state(1), now).is_empty());
        let (a, evicted) = cache.take("A", now + Duration::from_secs(1));
        assert!(evicted.is_empty());
        let a = a.unwrap();
        assert_eq!(
            (a.seq, a.snapshot_seq, a.history_before, a.has_more),
            (37, 31, Some(9), true)
        );
        let Block::Image(restored) = &a.timeline.rows[1].block else {
            panic!("prepared image was replaced")
        };
        assert!(Rc::ptr_eq(restored, &image));
        assert_eq!(Rc::strong_count(&image), 2);
        assert!(a.tool_disclosures["tool"].expanded);
        assert!(a.tool_disclosures["tool"].raw);
        assert_eq!(cache.ids().collect::<Vec<_>>(), ["B"]);
        assert!(a.dirty.is_none());
    }

    #[test]
    fn inactive_lru_and_exact_ttl_expire_without_background_event_renewal() {
        let now = Instant::now();
        let mut cache = Cache::default();
        for (index, id) in ["A", "B", "C"].into_iter().enumerate() {
            assert!(
                cache
                    .put(id.into(), state(1), now + Duration::from_secs(index as u64))
                    .is_empty()
            );
        }
        assert_eq!(cache.put("D".into(), state(1), now), ["A"]);
        let expiry = cache.next_expiry();
        assert!(
            cache
                .event(
                    "B",
                    38,
                    ThreadEvent::Usage {
                        usage: Default::default()
                    }
                )
                .is_empty()
        );
        assert_eq!(cache.next_expiry(), expiry);
        let (missing, expired) = cache.take("D", now + Duration::from_secs(30));
        assert!(missing.is_none());
        assert_eq!(expired, ["D"]);
        assert_eq!(cache.ids().collect::<Vec<_>>(), ["B", "C"]);
        let b = cache.take("B", now + Duration::from_secs(30)).0.unwrap();
        assert!(
            cache
                .put("B".into(), b, now + Duration::from_secs(30))
                .is_empty()
        );
        assert_eq!(cache.ids().collect::<Vec<_>>(), ["C", "B"]);
        assert_eq!(cache.clear(), ["C", "B"]);
        assert_eq!(cache.next_expiry(), None);
    }

    #[test]
    fn aggregate_item_and_row_budgets_evict_oldest_and_reject_oversized_entries() {
        let now = Instant::now();
        let mut cache = Cache::default();
        cache.limits.items = 3;
        assert!(cache.put("A".into(), state(2), now).is_empty());
        assert_eq!(cache.put("B".into(), state(2), now), ["A"]);
        assert_eq!(cache.put("large".into(), state(4), now), ["large"]);
        cache.limits.rows = 1;
        assert_eq!(cache.put("wide".into(), state(2), now), ["wide"]);
        assert_eq!(cache.ids().collect::<Vec<_>>(), ["B"]);
    }

    #[test]
    fn content_events_dirty_without_parsing_and_metadata_updates_never_clear_the_reason() {
        let now = Instant::now();
        let mut cache = Cache::default();
        cache.put("A".into(), state(1), now);
        cache.event(
            "A",
            38,
            ThreadEvent::TextDelta {
                item_id: "0".into(),
                delta: "append **not parsed while inactive**".into(),
            },
        );
        cache.event(
            "A",
            39,
            ThreadEvent::Queue {
                messages: vec![QueuedMessage {
                    id: "queued".into(),
                    content: vec![ContentBlock::Text {
                        text: "retained queue".into(),
                    }],
                }],
            },
        );
        let a = cache.take("A", now).0.unwrap();
        assert_eq!(a.seq, 39);
        assert_eq!(a.dirty, Some(DirtyReason::ContentChanged));
        assert_eq!(a.queue[0].id, "queued");
        assert!(
            matches!(&a.timeline.rows[0].block, Block::User(text) if text == "Prepared 中文 item 0")
        );
        assert_eq!(a.timeline.item_count(), 1);
    }

    #[test]
    fn duplicate_events_and_other_sessions_cannot_dirty_or_overwrite_a_cached_snapshot() {
        let now = Instant::now();
        let mut cache = Cache::default();
        cache.put("A".into(), state(1), now);
        cache.event(
            "A",
            37,
            ThreadEvent::TextDelta {
                item_id: "0".into(),
                delta: "duplicate".into(),
            },
        );
        cache.event(
            "B",
            90,
            ThreadEvent::TextDelta {
                item_id: "0".into(),
                delta: "other thread".into(),
            },
        );
        let a = cache.take("A", now).0.unwrap();
        assert!(a.dirty.is_none());
        assert_eq!(a.seq, 37);
        cache.put("A".into(), a, now);
        cache.event(
            "A",
            40,
            ThreadEvent::Usage {
                usage: Default::default(),
            },
        );
        cache.mark_all_dirty(DirtyReason::Resync);
        let a = cache.take("A", now).0.unwrap();
        assert_eq!(a.dirty, Some(DirtyReason::SequenceGap));
        assert_eq!(a.seq, 40);
    }

    #[test]
    fn byte_budget_includes_images_and_growing_metadata_and_returns_subscription_evictions() {
        let now = Instant::now();
        let mut cache = Cache::default();
        assert!(cache.put("A".into(), state(1), now).is_empty());
        cache.limits.bytes = 16 * 1024;
        let result = cache.event(
            "A",
            38,
            ThreadEvent::Queue {
                messages: vec![QueuedMessage {
                    id: "large".into(),
                    content: vec![ContentBlock::Text {
                        text: "x".repeat(20 * 1024),
                    }],
                }],
            },
        );
        assert_eq!(result, ["A"]);
        let mut image = state(0);
        image.timeline.rows.push_back(crate::timeline::Row {
            ordinal: 0,
            part: 0,
            block: Block::Image(Rc::new(RefCell::new(Picture::Still(
                cpui::Bitmap::from_rgba(50, 100, vec![0; 20_000]).unwrap(),
            )))),
        });
        assert_eq!(cache.put("image".into(), image, now), ["image"]);
        assert!(cache.ids().next().is_none());
        assert_eq!(cache.next_expiry(), None);
        for size in [1024, 20 * 1024] {
            let mut encoded = state(0);
            encoded.timeline.rows.push_back(crate::timeline::Row {
                ordinal: 0,
                part: 0,
                block: Block::Image(Rc::new(RefCell::new(Picture::Encoded {
                    mime: "image/png".into(),
                    data: "A".repeat(size),
                }))),
            });
            let evicted = cache.put("encoded".into(), encoded, now);
            assert_eq!(evicted.is_empty(), size == 1024);
        }
    }

    #[test]
    fn aggregate_bytes_and_replacements_keep_only_current_subscription_ids() {
        let now = Instant::now();
        let mut cache = Cache::default();
        cache.put("A".into(), state(1), now);
        let one = cache.entries[0].bytes();
        cache.limits.bytes = one * 2 - 1;
        assert_eq!(cache.put("B".into(), state(1), now), ["A"]);
        let mut b = state(1);
        b.tool_loads.insert("pending".into(), ToolLoad::Loading);
        b.tool_loads
            .insert("failed".into(), ToolLoad::Failed("retry".into()));
        cache.limits.bytes = 8 * 1024 * 1024;
        assert!(
            cache
                .put("B".into(), b, now + Duration::from_secs(30))
                .is_empty()
        );
        assert_eq!(cache.ids().collect::<Vec<_>>(), ["B"]);
        cache.mark_dirty("missing", DirtyReason::Disconnected);
        cache.mark_dirty("B", DirtyReason::Disconnected);
        let b = cache.take("B", now + Duration::from_secs(31)).0.unwrap();
        assert!(!b.tool_loads.contains_key("pending"));
        assert!(matches!(b.tool_loads["failed"], ToolLoad::Failed(_)));
        assert_eq!(b.dirty, Some(DirtyReason::Disconnected));
    }
}
