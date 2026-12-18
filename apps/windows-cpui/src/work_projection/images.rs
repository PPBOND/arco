use super::Projection;
use std::{
    collections::{BTreeMap, BTreeSet},
    hash::{DefaultHasher, Hasher},
    sync::Arc,
};

const GRID: usize = 24;
const CELLS: usize = GRID * GRID * 4;
const LIMIT: usize = 128;

/// Only the decoder reads pixels. Compare equal-size images exactly. A tool
/// checking a smaller export can also match an original by tile averages.
pub struct Signature {
    size: (u32, u32),
    hash: u64,
    tiles: Option<Box<[u8; CELLS]>>,
}

impl Signature {
    pub(crate) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>() + if self.tiles.is_some() { CELLS } else { 0 }
    }
    pub(crate) fn pixel_hash(bitmap: &cpui::Bitmap) -> u64 {
        let mut hasher = DefaultHasher::new();
        hasher.write(bitmap.rgba());
        hasher.finish()
    }
    pub(crate) fn same_hash(&self, hash: u64) -> bool {
        self.hash == hash
    }
    pub(crate) fn with_hash(bitmap: &cpui::Bitmap, hash: u64) -> Self {
        let (w, h) = bitmap.size();
        let pixels = bitmap.rgba();
        let tiles = (w.min(h) >= 96 && w as u64 * h as u64 <= 8_000_000).then(|| {
            let mut out = Box::new([0; CELLS]);
            let edge = |i, n: u32| (i * n as usize + GRID / 2) / GRID;
            for y in 0..GRID {
                let (top, bottom) = (edge(y, h), edge(y + 1, h));
                for x in 0..GRID {
                    let (left, right) = (edge(x, w), edge(x + 1, w));
                    let mut sum = [0u32; 4];
                    for row in top..bottom {
                        let offset = row * w as usize;
                        for pixel in
                            pixels[(offset + left) * 4..(offset + right) * 4].chunks_exact(4)
                        {
                            for i in 0..4 {
                                sum[i] += pixel[i] as u32;
                            }
                        }
                    }
                    let count = ((bottom - top) * (right - left)) as u32;
                    for i in 0..4 {
                        out[(y * GRID + x) * 4 + i] = ((sum[i] + count / 2) / count) as u8;
                    }
                }
            }
            out
        });
        Self {
            size: (w, h),
            hash,
            tiles,
        }
    }

    fn matches(&self, original: &Self, smaller_view: bool) -> bool {
        if self.size == original.size {
            return self.hash == original.hash;
        }
        let (w, h) = self.size;
        let (ow, oh) = original.size;
        if !smaller_view
            || w >= ow
            || h >= oh
            || (w as u64 * oh as u64).abs_diff(h as u64 * ow as u64) > ow.max(oh) as u64
        {
            return false;
        }
        let (Some(a), Some(b)) = (&self.tiles, &original.tiles) else {
            return false;
        };
        let mut total = 0;
        for (a, b) in a.iter().zip(b.iter()) {
            let delta = a.abs_diff(*b);
            total += delta as usize;
            if delta > 5 || total > CELLS / 2 {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    View,
    Generated,
    Reply,
}

pub(crate) struct Observation {
    pub row: (u64, usize),
    pub kind: Kind,
    pub signature: Option<Arc<Signature>>,
}

#[derive(Default)]
pub(super) struct Index {
    pub(super) known: BTreeMap<(u64, usize), (Kind, Arc<Signature>)>,
    pub(super) folded: BTreeSet<u64>,
    pub(super) dirty: bool,
}

impl Index {
    pub(super) fn bytes(&self) -> usize {
        self.known.len() * (CELLS + 256)
    }
    pub(super) fn empty(&self) -> bool {
        self.known.is_empty() && self.folded.is_empty()
    }
    pub(super) fn invalidate(&mut self, ordinal: u64) {
        while let Some((&key, _)) = self
            .known
            .range((ordinal, 0)..=(ordinal, usize::MAX))
            .next()
        {
            self.known.remove(&key);
        }
        self.dirty = true;
    }

    fn observe(&mut self, observation: Observation) {
        let Observation {
            row,
            kind,
            signature,
        } = observation;
        let Some(mark) = signature else {
            self.dirty |= self.known.remove(&row).is_some();
            return;
        };
        if self
            .known
            .get(&row)
            .is_some_and(|(k, s)| *k == kind && Arc::ptr_eq(s, &mark))
        {
            return;
        }
        self.known.insert(row, (kind, mark));
        if self.known.len() > LIMIT {
            // Bound even a single very long gallery. Forgetting a match can
            // only reveal a tool again, never lose the original.
            let first = self.known.first_key_value().unwrap().0.0;
            let last = self.known.last_key_value().unwrap().0.0;
            if row.0 - first > last - row.0 {
                self.known.pop_first();
            } else {
                self.known.pop_last();
            }
        }
        self.dirty = true;
    }
}

impl Projection {
    /// Apply after list painting, when row numbers are no longer borrowed.
    /// Keep matches in this timeline only, across viewport and cache eviction.
    pub(crate) fn reconcile_images(&mut self, seen: &mut Vec<Observation>) -> bool {
        for observation in seen.drain(..) {
            self.pictures.observe(observation);
        }
        if !std::mem::take(&mut self.pictures.dirty) {
            return false;
        }
        let mut folded = BTreeSet::new();
        for (&(ordinal, _), (kind, sig)) in &self.pictures.known {
            if *kind == Kind::Reply {
                continue;
            }
            let (start, end) = self.bounds(ordinal);
            let candidates = self.pictures.known.range((start, 0)..=(end, usize::MAX));
            for (&(other, _), (priority, original)) in candidates {
                if priority < kind || priority == kind && other >= ordinal {
                    continue;
                }
                if *priority == Kind::Reply
                    && !self
                        .records
                        .get(other)
                        .is_some_and(|r| r.settled && !r.folded)
                {
                    continue;
                }
                if sig.matches(original, *kind == Kind::View && *priority != Kind::View) {
                    folded.insert(ordinal);
                    break;
                }
            }
        }
        let previous = std::mem::replace(&mut self.pictures.folded, folded);
        let changes: Vec<_> = previous
            .symmetric_difference(&self.pictures.folded)
            .copied()
            .collect();
        if changes.is_empty() {
            return false;
        }
        for ordinal in changes {
            if self.records.get(ordinal).is_some_and(|r| r.image_tool) {
                self.fold(ordinal, self.pictures.folded.contains(&ordinal));
            }
        }
        self.sync_live();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_projection::Metadata;
    use arco_proto::{Item, ItemKind};

    fn mark(size: u32, blue: u8) -> Arc<Signature> {
        let bitmap = cpui::Bitmap::from_rgba(
            size,
            size,
            [10, 40, blue, 255].repeat((size * size) as usize),
        )
        .unwrap();
        Arc::new(Signature::with_hash(
            &bitmap,
            Signature::pixel_hash(&bitmap),
        ))
    }

    #[test]
    fn only_smaller_inspections_qualify_for_resized_matching() {
        let full = mark(192, 90);
        assert!(mark(96, 90).matches(&full, true));
        assert!(!mark(96, 90).matches(&full, false));
        assert!(!mark(192, 91).matches(&full, true));
        assert!(!mark(96, 200).matches(&full, true));
    }

    #[test]
    fn matching_is_scoped_to_a_prompt_and_reversible_after_paging() {
        let mut p = Projection::default();
        let record = |ordinal, kind| {
            Metadata::new(&Item {
                ordinal,
                id: ordinal.to_string(),
                ts: None,
                turn_id: Some("reused".into()),
                kind,
            })
        };
        let agent = || ItemKind::AgentMessage {
            text: "a".into(),
            streaming: false,
        };
        let mut tool = record(1, agent());
        tool.agent = false;
        tool.settled = false;
        tool.image_tool = true;
        tool.stats.answer = None;
        p.set(1, tool, 1);
        p.set(3, record(3, agent()), 1);
        let sig = mark(100, 90);
        let seen = |n, kind| Observation {
            row: (n, 0),
            kind,
            signature: Some(sig.clone()),
        };
        assert!(p.reconcile_images(&mut vec![seen(3, Kind::Reply), seen(1, Kind::Generated)]));
        assert!(p.pictures.folded.contains(&1));
        assert!(!p.reconcile_images(&mut vec![seen(3, Kind::Reply)]));
        p.set(2, record(2, ItemKind::UserMessage { content: vec![] }), 1);
        assert!(p.reconcile_images(&mut vec![]));
        assert!(p.pictures.folded.is_empty());
    }

    #[test]
    fn fingerprints_have_a_hard_limit_and_do_not_retain_pixels() {
        let mut index = Index::default();
        let signature = mark(100, 60);
        for ordinal in 0..500 {
            index.observe(Observation {
                row: (ordinal, 0),
                kind: Kind::Reply,
                signature: Some(signature.clone()),
            });
        }
        assert_eq!(index.known.len(), LIMIT);
        assert!(index.bytes() < 350_000);
    }
}
