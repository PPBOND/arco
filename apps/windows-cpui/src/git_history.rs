//! Bounded absolute history pages. A repository walk may be much larger than
//! the retained pages or visible graph lanes.
use arco_proto::rpc::GitLogScope;
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) const PAGE: usize = 100;
const KEEP: usize = 30;
pub(crate) const ROW: f32 = 28.;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Lanes {
    pub start: u16,
    pub count: u16,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn page(history: &mut History, start: usize) {
        history.begin(start, Lanes::default());
        history.receive(json!({"snapshot":"fixed","start":start,"loaded":start+PAGE,"complete":false,"commits":(start..start+PAGE).map(|n|json!({"id":n})).collect::<Vec<_>>(),"graph":[]}));
    }
    #[test]
    fn empty_history_checks_for_the_first_commit_after_refresh() {
        let mut log = History::default();
        let lanes = Lanes::default();
        log.begin(0, lanes);
        log.receive(json!({"snapshot":"empty","start":0,"complete":true,"loaded":0,"commits":[]}));
        assert!(log.wanted(lanes).is_none());
        log.revalidate();
        assert_eq!(log.wanted(lanes).unwrap().0, 0);
    }
    #[test]
    fn a_restarted_walk_keeps_known_rows_until_the_snapshot_changes() {
        let mut log = History::default();
        let lanes = Lanes::default();
        page(&mut log, 0);
        assert_eq!(log.count(), PAGE + 1);
        log.begin(PAGE, lanes);
        log.receive(json!({"snapshot":"fixed","start":PAGE,"loaded":PAGE+1,
            "complete":true,"commits":[{"id":"last"}]}));
        log.first = PAGE;
        log.end = PAGE + 1;
        log.revalidate();
        log.begin(PAGE, lanes);
        log.receive(json!({"snapshot":"fixed","start":PAGE,"loaded":3,
            "complete":false,"commits":[]}));
        assert!(log.complete);
        assert_eq!(log.count(), PAGE + 1);
        assert_eq!(log.row(PAGE).unwrap().0["id"], "last");
        assert_eq!(log.wanted(lanes).unwrap().0, PAGE);

        log.begin(PAGE, lanes);
        log.receive(json!({"snapshot":"new","start":PAGE,"loaded":3,
            "complete":false,"commits":[]}));
        assert_eq!(log.count(), 4);
        assert!(log.row(PAGE).is_none());
    }
    #[test]
    fn replacing_or_evicting_the_widest_page_shrinks_the_graph() {
        let mut log = History::default();
        for (snapshot, width) in [("old", 80), ("fixed", 12)] {
            log.begin(0, Lanes::default());
            log.receive(json!({"snapshot":snapshot,"start":0,"loaded":1,
                "commits":[{"id":0}],"graph":[{"width":width}]}));
            assert_eq!(log.widest, width);
        }
        for start in (PAGE..=KEEP * PAGE).step_by(PAGE) {
            log.first = start;
            log.end = start + 20;
            page(&mut log, start);
        }
        assert_eq!(log.widest, 1);
    }
    #[test]
    fn cache_retains_at_most_thirty_pages_and_refetches_evicted_positions() {
        let mut history = History::default();
        for start in (0..PAGE * 50).step_by(PAGE) {
            history.first = start;
            history.end = start + 20;
            page(&mut history, start);
        }
        assert_eq!(history.pages.len(), KEEP);
        assert!(history.row(0).is_none());
        assert_eq!(history.row(4900).unwrap().0["id"], 4900);
        history.first = 0;
        history.end = 20;
        assert_eq!(history.wanted(Lanes::default()).unwrap().0, 0);
        page(&mut history, 0);
        assert_eq!(history.pages.len(), KEEP);
        assert_eq!(history.row(0).unwrap().0["id"], 0);
    }
    #[test]
    fn refresh_discards_a_pending_old_stamp_and_retry_has_no_busy_loop() {
        let mut history = History::default();
        page(&mut history, 0);
        history.begin(100, Lanes::default());
        history.revalidate();
        history.receive(json!({"snapshot":"stale","start":100,"loaded":200,"commits":[]}));
        assert_eq!(history.snapshot.as_deref(), Some("fixed"));
        assert!(history.row(100).is_none());
        assert_eq!(history.wanted(Lanes::default()).unwrap().0, 0);
        history.begin(0, Lanes::default());
        history.fail("offline".into());
        assert!(history.wanted(Lanes::default()).is_none());
        history.revalidate();
        assert!(history.wanted(Lanes::default()).is_some());
    }
    #[test]
    fn refresh_discards_an_old_failure_without_blocking_the_new_page() {
        let mut history = History::default();
        page(&mut history, 0);
        history.begin(100, Lanes::default());
        history.revalidate();
        assert!(history.wanted(Lanes::default()).is_none());

        history.fail("stale offline error".into());

        assert!(history.pending.is_none());
        assert!(history.error.is_empty());
        assert_eq!(history.snapshot.as_deref(), Some("fixed"));
        assert_eq!(history.row(0).unwrap().0["id"], 0);
        assert_eq!(history.wanted(Lanes::default()).unwrap().0, 0);
        page(&mut history, 0);
        assert!(history.error.is_empty());
        assert_eq!(history.row(0).unwrap().0["id"], 0);
    }
    #[test]
    fn graph_lane_coverage_and_mismatched_page_are_revalidated() {
        assert!(
            Lanes {
                start: 32,
                count: 64
            }
            .covers(Lanes {
                start: 80,
                count: 14
            })
        );
        assert!(
            !Lanes {
                start: 0,
                count: 64
            }
            .covers(Lanes {
                start: 80,
                count: 14
            })
        );
        let mut history = History::default();
        page(&mut history, 0);
        let lanes = Lanes {
            start: 80,
            count: 14,
        };
        assert_eq!(history.wanted(lanes).unwrap().0, 0);
        history.begin(100, Lanes::default());
        history.receive(json!({"snapshot":"fixed","start":200,"loaded":300,"commits":[]}));
        assert!(!history.error.is_empty());
        assert!(history.row(200).is_none());
    }
}
impl Lanes {
    pub fn covers(self, other: Self) -> bool {
        other.count == 0
            || (self.start <= other.start
                && self.start as u32 + self.count as u32 >= other.start as u32 + other.count as u32)
    }
    pub fn request(shown: Self, widest: u16) -> Self {
        if shown.count == 0 {
            return Self::default();
        }
        let center = shown.start.saturating_add(shown.count / 2);
        Self {
            start: center.saturating_sub(32).min(widest.saturating_sub(64)),
            count: 64,
        }
    }
}
struct Page {
    commits: Vec<Value>,
    graph: Vec<Value>,
    widest: u16,
    full: bool,
    stamp: u64,
    lanes: Lanes,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct Request {
    pub start: usize,
    pub stamp: u64,
    pub lanes: Lanes,
}
pub(crate) struct History {
    pub scope: GitLogScope,
    pub query: String,
    pub snapshot: Option<String>,
    pages: BTreeMap<usize, Page>,
    pub loaded: usize,
    pub complete: bool,
    pub truncated: bool,
    pub error: String,
    pub pending: Option<Request>,
    pub first: usize,
    pub end: usize,
    pub top: Option<usize>,
    pub focus: Option<usize>,
    pub widest: u16,
    stamp: u64,
}
impl Default for History {
    fn default() -> Self {
        Self {
            scope: GitLogScope::Head,
            query: String::new(),
            snapshot: None,
            pages: BTreeMap::new(),
            loaded: 0,
            complete: false,
            truncated: false,
            error: String::new(),
            pending: None,
            first: 0,
            end: PAGE,
            top: Some(0),
            focus: None,
            widest: 1,
            stamp: 0,
        }
    }
}
impl History {
    pub fn reset(&mut self) {
        let scope = self.scope;
        let query = std::mem::take(&mut self.query);
        *self = Self::default();
        self.scope = scope;
        self.query = query;
    }
    pub fn revalidate(&mut self) {
        self.stamp = self.stamp.wrapping_add(1);
        self.error.clear();
    }
    pub fn count(&self) -> usize {
        if self.complete {
            self.loaded
        } else {
            // Only the first unloaded row shows loading or retry controls.
            self.loaded.saturating_add(1)
        }
    }
    pub fn row(&self, index: usize) -> Option<(&Value, Option<&Value>)> {
        let page = self.pages.get(&(index / PAGE))?;
        let offset = index % PAGE;
        Some((page.commits.get(offset)?, page.graph.get(offset)))
    }
    pub fn begin(&mut self, start: usize, lanes: Lanes) {
        self.pending = Some(Request {
            start,
            stamp: self.stamp,
            lanes,
        });
        self.error.clear();
    }
    pub fn fail(&mut self, error: String) {
        let Some(request) = self.pending.take() else {
            return;
        };
        if request.stamp != self.stamp {
            return;
        }
        self.error = error;
    }
    pub fn wanted(&self, shown: Lanes) -> Option<(usize, Lanes)> {
        if self.pending.is_some() || !self.error.is_empty() {
            return None;
        }
        // An empty history has no visible row to trigger normal paging.
        if self.complete
            && self.loaded == 0
            && self
                .pages
                .get(&0)
                .is_none_or(|page| page.stamp != self.stamp)
        {
            return Some((0, Lanes::request(shown, self.widest)));
        }
        let end = if self.complete {
            self.end.min(self.loaded)
        } else {
            self.end
        };
        for page in self.first / PAGE..end.max(self.first + 1).div_ceil(PAGE) {
            if self.complete && page * PAGE >= self.loaded {
                break;
            }
            let ready = self.pages.get(&page).is_some_and(|entry| {
                entry.full && entry.stamp == self.stamp && entry.lanes.covers(shown)
            });
            if !ready {
                return Some((page * PAGE, Lanes::request(shown, self.widest)));
            }
        }
        if !self.complete && self.end.saturating_add(PAGE / 2) >= self.loaded {
            Some((
                self.loaded / PAGE * PAGE,
                Lanes::request(shown, self.widest),
            ))
        } else {
            None
        }
    }
    pub fn receive(&mut self, mut result: Value) {
        let Some(request) = self.pending.take() else {
            return;
        };
        if request.stamp != self.stamp {
            return;
        }
        let start = result["start"].as_u64().unwrap_or(0) as usize;
        let Some(snapshot) = result["snapshot"]
            .as_str()
            .filter(|value| !value.is_empty())
        else {
            self.error = "The history response has no snapshot.".into();
            return;
        };
        if start != request.start || !start.is_multiple_of(PAGE) {
            self.error = "The history response does not match its requested page.".into();
            return;
        }
        let changed = self.snapshot.as_deref() != Some(snapshot);
        if changed {
            self.pages.clear();
            self.snapshot = Some(snapshot.to_owned());
        }
        // An idle core walk can restart from zero under the same snapshot.
        let loaded = result["loaded"].as_u64().unwrap_or(0) as usize;
        let complete = result["complete"] == true;
        if changed || complete || loaded > self.loaded {
            self.loaded = loaded;
            self.complete = complete;
            self.truncated = result["truncated"] == true;
        }
        let commits = match result["commits"].take() {
            Value::Array(items) => items,
            _ => Vec::new(),
        };
        if !complete
            && self
                .pages
                .get(&(start / PAGE))
                .is_some_and(|page| page.commits.len() > commits.len())
        {
            return;
        }
        let graph = match result["graph"].take() {
            Value::Array(items) => items,
            _ => Vec::new(),
        };
        let widest = graph
            .iter()
            .filter_map(|row| row["width"].as_u64())
            .max()
            .unwrap_or(1)
            .clamp(1, u16::MAX as u64) as u16;
        let full = commits.len() >= PAGE || (self.complete && start + commits.len() >= self.loaded);
        self.pages.insert(
            start / PAGE,
            Page {
                commits,
                graph,
                widest,
                full,
                stamp: request.stamp,
                lanes: request.lanes,
            },
        );
        self.center_window()
    }

    fn center_window(&mut self) {
        let center = (self.first + self.end) / 2 / PAGE;
        while self.pages.len() > KEEP {
            let farthest = self
                .pages
                .keys()
                .copied()
                .max_by_key(|page| page.abs_diff(center))
                .unwrap();
            self.pages.remove(&farthest);
        }
        self.widest = self
            .pages
            .values()
            .map(|page| page.widest)
            .max()
            .unwrap_or(1);
    }
}
