//! Lane layout for the commit graph.
//!
//! Rows arrive children first. Each lane waits for one commit; a parent waited for by a lane is
//! joined instead of getting a second lane, so lines never run in parallel for the same commit.
//! Lanes are found through an index of waited commits and a set of free lanes, so placing a row
//! costs the same however many branches are open. The layout keeps a copy of the lanes every
//! `CHECKPOINT` rows, so drawing any visible window replays at most `CHECKPOINT` rows, and a row
//! is drawn only for the lanes the client shows.

use std::{
    collections::{BTreeSet, HashMap},
    ops::Range,
};

use arco_proto::rpc::{GitGraphLine, GitGraphPart, GitGraphRow};
use gix::ObjectId;

const CHECKPOINT: usize = 256;

#[derive(Default)]
struct Lanes {
    /// The commit each lane waits for, with the lane's colour.
    waiting: Vec<Option<(ObjectId, u16)>>,
    /// The lane waiting for each commit.
    lane_of: HashMap<ObjectId, usize>,
    /// Empty lanes below `waiting.len()`.
    free: BTreeSet<usize>,
    next_color: u16,
}

/// What a checkpoint keeps of `Lanes`; the indexes are rebuilt when it is replayed.
struct Checkpoint {
    waiting: Vec<Option<(ObjectId, u16)>>,
    next_color: u16,
}

impl Lanes {
    fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            waiting: self.waiting.clone(),
            next_color: self.next_color,
        }
    }

    fn restore(checkpoint: &Checkpoint) -> Self {
        let mut lanes = Self {
            waiting: checkpoint.waiting.clone(),
            next_color: checkpoint.next_color,
            ..Self::default()
        };
        for (lane, waiting) in lanes.waiting.iter().enumerate() {
            match waiting {
                Some((id, _)) => {
                    lanes.lane_of.insert(*id, lane);
                }
                None => {
                    lanes.free.insert(lane);
                }
            }
        }
        lanes
    }

    fn new_color(&mut self) -> u16 {
        let color = self.next_color;
        self.next_color = self.next_color.wrapping_add(1);
        color
    }

    /// The leftmost empty lane, opening a new one when all are taken.
    fn free_lane(&mut self) -> usize {
        self.free.pop_first().unwrap_or_else(|| {
            self.waiting.push(None);
            self.waiting.len() - 1
        })
    }

    fn wait(&mut self, lane: usize, id: ObjectId, color: u16) {
        self.free.remove(&lane);
        self.waiting[lane] = Some((id, color));
        self.lane_of.insert(id, lane);
    }

    fn release(&mut self, lane: usize) {
        if let Some((id, _)) = self.waiting[lane].take() {
            self.lane_of.remove(&id);
        }
        self.free.insert(lane);
    }

    /// Places one commit and, when `window` is given, returns its row with the lines that cross
    /// those lanes.
    fn place(
        &mut self,
        id: &ObjectId,
        parents: &[ObjectId],
        window: Option<&Range<usize>>,
    ) -> Option<GitGraphRow> {
        let width_before = self.waiting.len();
        let mut lines = Vec::new();
        if let Some(window) = window {
            let shown = self.waiting.iter().enumerate();
            for (lane, waiting) in shown.take(window.end).skip(window.start) {
                if let Some((waiting, color)) = *waiting {
                    let part = if waiting == *id {
                        GitGraphPart::Top
                    } else {
                        GitGraphPart::Through
                    };
                    lines.push(GitGraphLine {
                        part,
                        from: lane as u16,
                        to: lane as u16,
                        color,
                    });
                }
            }
        }
        self.assign_lanes(id, parents, width_before, lines, window)
    }

    fn assign_lanes(
        &mut self,
        id: &ObjectId,
        parents: &[ObjectId],
        width_before: usize,
        mut lines: Vec<arco_proto::rpc::GitGraphLine>,
        window: Option<&Range<usize>>,
    ) -> Option<GitGraphRow> {
        let (lane, color) = match self.lane_of.get(id) {
            Some(&lane) => (lane, self.waiting[lane].expect("waiting lane").1),
            None => {
                let lane = self.free_lane();
                (lane, self.new_color())
            }
        };
        self.release(lane);
        let mut bottom = Vec::with_capacity(parents.len());
        for (index, parent) in parents.iter().enumerate() {
            let target = match self.lane_of.get(parent) {
                Some(&existing) => existing,
                None => {
                    let target = if index == 0 { lane } else { self.free_lane() };
                    let color = if index == 0 { color } else { self.new_color() };
                    self.wait(target, *parent, color);
                    target
                }
            };
            bottom.push(target);
        }
        let width = self.waiting.len().max(lane + 1).max(width_before);
        while self.waiting.last().is_some_and(Option::is_none) {
            self.waiting.pop();
            self.free.remove(&self.waiting.len());
        }
        let window = window?;
        for target in bottom {
            let (low, high) = (lane.min(target), lane.max(target));
            if high < window.start || low >= window.end {
                continue;
            }
            let line_color = self.waiting[target].map_or(color, |(_, color)| color);
            lines.push(GitGraphLine {
                part: GitGraphPart::Bottom,
                from: lane as u16,
                to: target as u16,
                color: line_color,
            });
        }
        Some(GitGraphRow {
            lane: lane as u16,
            color,
            width: width as u16,
            lines,
        })
    }
}

#[derive(Default)]
pub(super) struct Layout {
    lanes: Lanes,
    checkpoints: Vec<Checkpoint>,
    placed: usize,
}

impl Layout {
    /// Records the next row; rows must be added in order.
    pub(super) fn push(&mut self, id: &ObjectId, parents: &[ObjectId]) {
        if self.placed.is_multiple_of(CHECKPOINT) {
            self.checkpoints.push(self.lanes.checkpoint());
        }
        self.lanes.place(id, parents, None);
        self.placed += 1;
    }

    /// Draws rows `start..end` of those already pushed, with the lines that cross `window`.
    /// `row(i)` returns row `i`'s commit and parents.
    pub(super) fn rows<'a>(
        &self,
        start: usize,
        end: usize,
        window: Range<usize>,
        row: impl Fn(usize) -> (&'a ObjectId, &'a [ObjectId]),
    ) -> Vec<GitGraphRow> {
        let end = end.min(self.placed);
        if start >= end {
            return Vec::new();
        }
        let checkpoint = start / CHECKPOINT;
        let mut lanes = Lanes::restore(&self.checkpoints[checkpoint]);
        let mut out = Vec::with_capacity(end - start);
        for index in checkpoint * CHECKPOINT..end {
            let (id, parents) = row(index);
            let drawn = (index >= start).then_some(&window);
            if let Some(drawn) = lanes.place(id, parents, drawn) {
                out.push(drawn);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Range<usize> = 0..usize::MAX;

    fn id(n: u8) -> ObjectId {
        ObjectId::from_bytes_or_panic(&[n; 20])
    }

    fn layout(rows: &[(u8, &[u8])]) -> Vec<GitGraphRow> {
        let rows: Vec<(ObjectId, Vec<ObjectId>)> = rows
            .iter()
            .map(|(commit, parents)| (id(*commit), parents.iter().map(|p| id(*p)).collect()))
            .collect();
        let mut layout = Layout::default();
        for (commit, parents) in &rows {
            layout.push(commit, parents);
        }
        layout.rows(0, rows.len(), ALL, |index| {
            (&rows[index].0, rows[index].1.as_slice())
        })
    }

    fn line(part: GitGraphPart, from: u16, to: u16) -> (GitGraphPart, u16, u16) {
        (part, from, to)
    }

    fn shape(row: &GitGraphRow) -> Vec<(GitGraphPart, u16, u16)> {
        row.lines
            .iter()
            .map(|line| (line.part, line.from, line.to))
            .collect()
    }

    #[test]
    fn merge_branches_out_and_joins_back() {
        use GitGraphPart::{Bottom, Through, Top};
        // 4 merges 3 (first parent) and 2; both come from 1.
        let rows = layout(&[(4, &[3, 2]), (3, &[1]), (2, &[1]), (1, &[])]);
        assert_eq!((rows[0].lane, rows[0].width), (0, 2));
        assert_eq!(shape(&rows[0]), [line(Bottom, 0, 0), line(Bottom, 0, 1)]);
        assert_eq!(rows[1].lane, 0);
        assert_eq!(
            shape(&rows[1]),
            [line(Top, 0, 0), line(Through, 1, 1), line(Bottom, 0, 0)]
        );
        // 2 sits on lane 1 and joins lane 0, which already waits for 1.
        assert_eq!(rows[2].lane, 1);
        assert_eq!(
            shape(&rows[2]),
            [line(Through, 0, 0), line(Top, 1, 1), line(Bottom, 1, 0)]
        );
        assert_eq!((rows[3].lane, rows[3].width), (0, 1));
        assert_eq!(shape(&rows[3]), [line(Top, 0, 0)]);
        assert_eq!(rows[0].color, rows[1].color);
        assert_ne!(rows[0].color, rows[2].color);
    }

    #[test]
    fn unrelated_tips_reuse_free_lanes() {
        // Two roots: 2 ends its lane, so 1 (a new tip) takes lane 0 again.
        let rows = layout(&[(3, &[2]), (2, &[]), (1, &[])]);
        assert_eq!(
            rows.iter().map(|row| row.lane).collect::<Vec<_>>(),
            [0, 0, 0]
        );
        assert!(rows[2].lines.is_empty());
    }

    #[test]
    fn any_window_matches_a_full_replay() {
        // A long chain with a side branch every 7 commits crosses several checkpoints.
        let count = CHECKPOINT * 3 + 17;
        let ids: Vec<ObjectId> = (0..count)
            .map(|n| {
                let mut bytes = [0u8; 20];
                bytes[..8].copy_from_slice(&(n as u64).to_be_bytes());
                ObjectId::from_bytes_or_panic(&bytes)
            })
            .collect();
        let mut rows = Vec::new();
        for n in 0..count {
            let mut parents = Vec::new();
            if n + 1 < count {
                parents.push(ids[n + 1]);
            }
            if n % 7 == 0 && n + 3 < count {
                parents.push(ids[n + 3]);
            }
            rows.push((ids[n], parents));
        }
        let mut layout = Layout::default();
        for (commit, parents) in &rows {
            layout.push(commit, parents);
        }
        let row = |index: usize| (&rows[index].0, rows[index].1.as_slice());
        let full = layout.rows(0, count, ALL, row);
        for start in [
            0,
            1,
            CHECKPOINT - 1,
            CHECKPOINT,
            CHECKPOINT * 2 + 5,
            count - 3,
        ] {
            assert_eq!(
                layout.rows(start, start + 40, ALL, row),
                full[start..(start + 40).min(count)]
            );
        }
    }

    fn numbered(n: usize) -> ObjectId {
        let mut bytes = [0u8; 20];
        bytes[..8].copy_from_slice(&(n as u64).to_be_bytes());
        ObjectId::from_bytes_or_panic(&bytes)
    }

    #[test]
    fn a_lane_window_keeps_only_the_lines_that_cross_it() {
        // 300 side branches merged one by one into main, each branching from the same base, so
        // about 300 lanes are open at once.
        let sides = 300;
        let base = numbered(0);
        let mut rows: Vec<(ObjectId, Vec<ObjectId>)> = Vec::new();
        for n in 0..sides {
            let merge = numbered(1_000 + n);
            let next = if n + 1 < sides {
                numbered(1_000 + n + 1)
            } else {
                base
            };
            rows.push((merge, vec![next, numbered(2_000 + n)]));
        }
        for n in 0..sides {
            rows.push((numbered(2_000 + n), vec![base]));
        }
        rows.push((base, Vec::new()));
        let mut layout = Layout::default();
        for (commit, parents) in &rows {
            layout.push(commit, parents);
        }
        let row = |index: usize| (&rows[index].0, rows[index].1.as_slice());
        let full = layout.rows(0, rows.len(), ALL, row);
        assert!(full.iter().map(|row| row.width).max().unwrap() >= sides as u16);
        for window in [0..16, 40..56, 290..306] {
            let windowed = layout.rows(0, rows.len(), window.clone(), row);
            for (part, all) in windowed.iter().zip(&full) {
                let crossing: Vec<_> = all
                    .lines
                    .iter()
                    .filter(|line| {
                        let (low, high) = (line.from.min(line.to), line.from.max(line.to));
                        (high as usize) >= window.start && (low as usize) < window.end
                    })
                    .copied()
                    .collect();
                assert_eq!(part.lines, crossing);
                assert_eq!((part.lane, part.width), (all.lane, all.width));
                // A row costs the lanes shown plus its own parents, not the open branches.
                assert!(part.lines.len() <= window.len() + 3);
            }
        }
    }
}
