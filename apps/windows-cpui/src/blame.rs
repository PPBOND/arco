use arco_proto::rpc::{GitBlameRange, GitBlameResult, GitCommitSummary};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    rc::Rc,
};

const BLOCK: u32 = 200;
const KEEP: usize = 40;

#[derive(Default)]
pub(crate) struct Blame {
    blocks: BTreeMap<u32, Vec<Option<Rc<GitBlameRange>>>>,
    commits: HashMap<String, GitCommitSummary>,
    snapshot: String,
    pub(crate) epoch: u64,
    pending: Option<(u32, u32)>,
    center: u32,
    pub(crate) error: String,
    pub(crate) stale: bool,
}
impl Blame {
    pub(crate) fn reset(&mut self) {
        *self = Self {
            epoch: self.epoch + 1,
            ..Self::default()
        };
    }
    pub(crate) fn request(&mut self, first: usize, end: usize, lines: usize) -> Option<(u32, u32)> {
        if end <= first
            || first >= lines
            || self.pending.is_some()
            || self.stale
            || !self.error.is_empty()
        {
            return None;
        }
        let first = first as u32 / BLOCK;
        let last = (end.min(lines) as u32 - 1) / BLOCK;
        self.center = first + (last - first) / 2;
        let low = first.saturating_sub(1);
        let high = (last + 1).min((lines as u32 - 1) / BLOCK);
        let start = (low..=high).find(|block| !self.blocks.contains_key(block))?;
        let stop = (start..=high.min(start + 9))
            .take_while(|block| !self.blocks.contains_key(block))
            .last()?;
        self.pending = Some((start, stop));
        Some((start * BLOCK + 1, (stop + 1) * BLOCK))
    }
    pub(crate) fn receive(&mut self, result: GitBlameResult, file_snapshot: Option<&str>) {
        let Some((first, last)) = self.pending.take() else {
            return;
        };
        if file_snapshot.is_none()
            || result.file_snapshot.as_deref() != file_snapshot
            || result.snapshot.is_empty()
        {
            self.blocks.clear();
            self.commits.clear();
            self.stale = true;
            self.error = "文件已更改，请重新加载预览和 Blame。".into();
            return;
        }
        if self.snapshot != result.snapshot {
            self.blocks.clear();
            self.commits.clear();
            self.snapshot = result.snapshot;
        }
        for block in first..=last {
            self.blocks.insert(block, vec![None; BLOCK as usize]);
        }
        for range in result.ranges {
            let start = range.start_line.saturating_sub(1).max(first * BLOCK);
            let end = range
                .start_line
                .saturating_sub(1)
                .saturating_add(range.line_count)
                .min((last + 1) * BLOCK);
            let range = Rc::new(range);
            for index in start..end {
                self.blocks.get_mut(&(index / BLOCK)).unwrap()[(index % BLOCK) as usize] =
                    Some(range.clone());
            }
        }
        self.trim_blocks(result.commits)
    }

    fn trim_blocks(&mut self, commits: Vec<GitCommitSummary>) {
        while self.blocks.len() > KEEP {
            let low = *self.blocks.first_key_value().unwrap().0;
            let high = *self.blocks.last_key_value().unwrap().0;
            self.blocks
                .remove(&if low.abs_diff(self.center) > high.abs_diff(self.center) {
                    low
                } else {
                    high
                });
        }
        self.commits.extend(
            commits
                .into_iter()
                .map(|commit| (commit.id.clone(), commit)),
        );
        let used: HashSet<&str> = self
            .blocks
            .values()
            .flatten()
            .flatten()
            .filter_map(|r| r.commit.as_deref())
            .collect();
        self.commits.retain(|id, _| used.contains(id.as_str()));
        self.error.clear();
    }
    pub(crate) fn fail(&mut self, error: String) {
        self.pending = None;
        self.error = error;
    }
    pub(crate) fn line(&self, index: usize) -> Option<&GitBlameRange> {
        self.blocks
            .get(&(index as u32 / BLOCK))?
            .get(index % BLOCK as usize)?
            .as_deref()
    }
    /// When the commit was authored, in seconds since the Unix epoch, once its summary arrived.
    pub(crate) fn author_time(&self, commit: &str) -> Option<i64> {
        self.commits.get(commit).map(|commit| commit.author_time)
    }
    pub(crate) fn tooltip(&self, index: usize, path: &str) -> String {
        let Some(range) = self.line(index) else {
            return String::new();
        };
        let location = format!(
            "{}:{}",
            range.source_path.as_deref().unwrap_or(path),
            range.source_line + (index as u32 + 1 - range.start_line)
        );
        match range.commit.as_ref().and_then(|id| self.commits.get(id)) {
            Some(commit) => format!(
                "{}\n{}\n{}\n{}",
                commit.subject, commit.author_name, commit.id, location
            ),
            None => location,
        }
    }
}

/// Upper bounds in days of the age bar's shades, as in the original's GitLens-style bar: changes
/// within 90 days are hot (orange), older ones cold (blue), and each side fades with age.
const AGE_DAYS: [i64; 7] = [1, 7, 30, 90, 180, 365, 730];
const AGE_SHADES: [(u32, f32); 8] = [
    (0xf66a0a, 1.),
    (0xf66a0a, 0.8),
    (0xf66a0a, 0.62),
    (0xf66a0a, 0.45),
    (0x0a60f6, 0.75),
    (0x0a60f6, 0.58),
    (0x0a60f6, 0.42),
    (0x0a60f6, 0.28),
];

/// The age bar's color for a commit authored at `seconds`, seen at `now`, both Unix seconds.
pub(crate) fn age_shade(seconds: i64, now: i64) -> (u32, f32) {
    let days = (now - seconds) / 86_400;
    let level = AGE_DAYS
        .iter()
        .position(|limit| days < *limit)
        .unwrap_or(AGE_DAYS.len());
    AGE_SHADES[level]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn response(start: u32, count: u32, snapshot: &str) -> GitBlameResult {
        serde_json::from_value(json!({"path":"new.rs","snapshot":snapshot,"fileSnapshot":"file","lineCount":30000,
            "ranges":[{"startLine":start,"lineCount":count,"commit":"full-id","sourceLine":41,"sourcePath":"old.rs"}],"commits":[]})).unwrap()
    }
    #[test]
    fn the_age_bar_turns_from_orange_to_blue_after_ninety_days() {
        let day = 86_400;
        let now = 1_000 * day;
        assert_eq!(age_shade(now - 3_600, now), (0xf66a0a, 1.));
        assert_eq!(age_shade(now - 89 * day, now), (0xf66a0a, 0.45));
        assert_eq!(age_shade(now - 90 * day, now), (0x0a60f6, 0.75));
        assert_eq!(age_shade(now - 5_000 * day, now), (0x0a60f6, 0.28));
    }
    #[test]
    fn pages_follow_the_viewport_beyond_two_thousand_and_keep_source_offsets() {
        let mut b = Blame::default();
        assert_eq!(b.request(2500, 2540, 30000), Some((2201, 2800)));
        assert!(b.request(0, 20, 30000).is_none());
        b.receive(response(2201, 600, "head"), Some("file"));
        assert_eq!(b.line(2500).unwrap().commit.as_deref(), Some("full-id"));
        assert_eq!(b.tooltip(2500, "new.rs"), "old.rs:341");
        assert!(b.request(2500, 2540, 30000).is_none());
        assert_eq!(b.request(29000, 29030, 30000), Some((28801, 29400)));
    }
    #[test]
    fn changed_bytes_stop_paging_and_changed_head_replaces_cached_attributions() {
        let mut b = Blame::default();
        b.request(0, 20, 30000);
        b.receive(response(1, 400, "old"), Some("file"));
        b.request(2200, 2220, 30000);
        b.receive(response(2001, 600, "new"), Some("file"));
        assert!(b.line(0).is_none());
        assert!(b.line(2200).is_some());
        b.request(4000, 4020, 30000);
        b.receive(response(3801, 600, "new"), Some("changed"));
        assert!(b.stale && b.line(2200).is_none());
        assert!(b.request(0, 20, 30000).is_none());
        b.reset();
        assert!(!b.stale && b.request(0, 20, 30000).is_some());
    }
    #[test]
    fn cache_and_error_retry_remain_bounded() {
        let mut b = Blame::default();
        for index in (0..30000).step_by(600) {
            if let Some((first, last)) = b.request(index, index + 20, 30000) {
                b.receive(response(first, last - first + 1, "head"), Some("file"));
            }
            assert!(b.blocks.len() <= KEEP);
        }
        b.request(0, 20, 30000).unwrap();
        b.fail("retry".into());
        assert!(b.request(0, 20, 30000).is_none());
        b.error.clear();
        assert!(b.request(0, 20, 30000).is_some());
    }
}
