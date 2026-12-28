//! A page and the subscription can arrive in either order. Only the returned items
//! advance to the page's sequence. Other items keep consuming the live stream.
use super::{
    PENDING_BYTES, PENDING_EVENTS, ThreadItemsResult,
    timeline::{Prepared, Timeline},
};
use crate::backend::Deltas;
use arco_proto::{Item, ItemKind};
use std::collections::HashMap;

// Number of covered events and their UTF-8 byte length, including empty deltas.
pub(super) fn covered_prefix(first: u64, ends: &[usize], through: u64) -> (usize, usize) {
    if through < first {
        return (0, 0);
    }
    let covered = (through - first) as usize;
    (covered + 1, ends[covered])
}

#[derive(Default)]
pub(crate) struct Earlier {
    through: u64,
    covered: HashMap<String, u64>,
    covered_bytes: usize,
    pending: Pending,
}

#[derive(Default)]
struct Pending {
    missed: HashMap<String, Text>,
    count: usize,
    bytes: usize,
}

#[derive(Default)]
struct Text {
    body: String,
    ends: Vec<(u64, usize)>,
}

impl Earlier {
    pub(super) fn reset(&mut self) {
        if self.through != 0 || self.pending.count != 0 {
            *self = Self::default();
        }
    }

    pub(crate) fn ahead(&self, seq: u64) -> bool {
        self.through > seq
    }

    fn covered_through(&mut self, id: &str, seq: u64) -> u64 {
        if self.through == 0 {
            return 0;
        }
        let covered = self.covered.get(id).copied().unwrap_or_default();
        if seq >= self.through {
            self.covered = HashMap::new();
            self.covered_bytes = 0;
            self.through = 0;
        }
        covered
    }

    pub(crate) fn covers(&mut self, id: &str, seq: u64) -> bool {
        seq <= self.covered_through(id, seq)
    }

    pub(crate) fn delta(
        &mut self,
        timeline: &mut Timeline,
        loading: bool,
        seq: u64,
        id: &str,
        delta: &str,
    ) -> bool {
        if self.covers(id, seq) {
            return true;
        }
        if loading && !timeline.has_item(id) {
            return self.pending.push(id, seq, delta, 0, &[delta.len()]);
        }
        timeline.receive(id, delta);
        true
    }

    // Check the stream for gaps before skipping any events covered for this item alone.
    pub(crate) fn deltas(
        &mut self,
        timeline: &mut Timeline,
        loading: bool,
        live: u64,
        run: &Deltas,
    ) -> bool {
        if live.saturating_add(1) < run.first {
            return false;
        }
        let through = live.max(self.covered_through(&run.item, run.last()));
        if through >= run.last() {
            return true;
        }
        let (skip, start) = covered_prefix(run.first, &run.ends, through);
        if loading && !timeline.has_item(&run.item) {
            // The reply can cut this run in two. Keep byte offsets, not a string per token.
            return self
                .pending
                .push(&run.item, through + 1, &run.text, start, &run.ends[skip..]);
        }
        timeline.receive(&run.item, &run.text[start..]);
        true
    }

    pub(crate) fn finish_read(&mut self) {
        // A failed next request must not forget coverage from an installed page.
        if self.pending.count != 0 {
            self.pending = Pending::default();
        }
    }

    pub(crate) fn reconcile(
        &mut self,
        loaded: &Timeline,
        live: u64,
        page: &mut ThreadItemsResult,
    ) -> bool {
        let mut missed = std::mem::take(&mut self.pending).missed;
        // The subscription may have caught up entirely through non-item events.
        if self.through != 0 && !self.ahead(live) {
            *self = Self::default();
        }
        page.items.retain_mut(|item| {
            // A full live replacement can overtake the response, including a resolved request.
            if !loaded.accepts_earlier(item) {
                return false;
            }
            // Without a sequence an old host's page is authoritative until the reply.
            if let Some(seq) = page.seq
                && let Some(text) = missed.remove(&item.id)
                && let Some(delta) = text.after(seq)
            {
                match &mut item.kind {
                    ItemKind::AgentMessage { text, .. } | ItemKind::Reasoning { text, .. } => {
                        text.push_str(delta)
                    }
                    ItemKind::ToolCall(call) => {
                        call.append_output(delta);
                    }
                    _ => {}
                }
            }
            true
        });
        if let Some(seq) = page.seq.filter(|&seq| seq > live) {
            for item in &page.items {
                self.covered_bytes = self.covered_bytes.saturating_add(item.id.len());
                if self.covered.len() >= PENDING_EVENTS || self.covered_bytes > PENDING_BYTES {
                    return false;
                }
                self.through = seq.max(self.through);
                self.covered.insert(item.id.clone(), seq);
            }
        }
        // Insert from the near edge unless revisions or overlaps need wire order.
        if let (Some(last), Some(oldest)) = (page.items.last(), loaded.oldest)
            && last.ordinal < oldest
            && page
                .items
                .windows(2)
                .all(|pair| pair[0].ordinal < pair[1].ordinal)
        {
            page.items.reverse();
        }
        true
    }

    // Only traffic since the reply remains. The worker prepared the page without this suffix.
    pub(crate) fn apply(&mut self, target: &mut Timeline, item: Item, prepared: Prepared) {
        let suffix = self.pending.missed.remove_entry(&item.id);
        target.set_history(item, prepared);
        if let Some((id, text)) = suffix {
            target.delta(&id, &text.body);
        }
    }
}

impl Pending {
    fn push(&mut self, id: &str, first: u64, body: &str, start: usize, ends: &[usize]) -> bool {
        self.bytes = self
            .bytes
            .saturating_add(body.len() - start)
            .saturating_add(id.len());
        self.count += ends.len();
        if self.count > PENDING_EVENTS || self.bytes > PENDING_BYTES {
            return false;
        }
        let text = match self.missed.get_mut(id) {
            Some(text) => text,
            None => self.missed.entry(id.to_owned()).or_default(),
        };
        let base = text.body.len();
        text.body.push_str(&body[start..]);
        text.ends.extend(
            ends.iter()
                .enumerate()
                .map(|(i, end)| (first + i as u64, base + (end - start))),
        );
        true
    }
}

impl Text {
    fn after(&self, seq: u64) -> Option<&str> {
        let covered = self.ends.partition_point(|&(at, _)| at <= seq);
        let start = if covered == 0 {
            0
        } else {
            self.ends[covered - 1].1
        };
        (start < self.body.len()).then(|| &self.body[start..])
    }
}
