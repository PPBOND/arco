//! The conversations of a split window come back with the next start. They are kept beside the
//! drafts, for each computer that this one shows.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Layout {
    columns: Vec<KeptColumn>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct KeptColumn {
    share: f32,
    panes: Vec<KeptPane>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct KeptPane {
    share: f32,
    thread: String,
}

impl Layout {
    fn threads(&self) -> impl Iterator<Item = &String> {
        let panes = self.columns.iter().flat_map(|column| &column.panes);
        panes.map(|pane| &pane.thread)
    }

    /// Whether it can be shown: a few conversations, each once, and shares that are numbers.
    pub(crate) fn valid(&self) -> bool {
        let share = |share: f32| share.is_finite() && share > 0.;
        let threads: std::collections::HashSet<_> = self.threads().collect();
        (2..=4).contains(&threads.len())
            && threads.len() == self.threads().count()
            && threads.iter().all(|thread| thread.contains(':'))
            && self.columns.iter().all(|column| {
                share(column.share)
                    && (1..=2).contains(&column.panes.len())
                    && column.panes.iter().all(|pane| share(pane.share))
            })
    }
}

impl Split {
    /// A conversation that is still to come back, if `last` is none of them. The page of a new
    /// conversation had the focus then, or one that was not open yet.
    pub(crate) fn instead_of(&self, last: &str) -> Option<&String> {
        let returning = self.returning.as_ref();
        let without = returning.filter(|layout| layout.threads().all(|id| id != last));
        without.and_then(|layout| layout.threads().next())
    }
}

impl Conversation {
    /// The conversations on the screen. The page of a new one is no conversation yet.
    fn layout(&self) -> Option<Layout> {
        let split = &self.split;
        if !split.many() {
            return None;
        }
        let thread = |pane: u64| {
            if pane == split.current {
                return Some(&self.selected);
            }
            let mut parked = split.parked.iter();
            parked
                .find(|(id, _)| *id == pane)
                .map(|(_, pane)| &pane.selected)
        };
        let columns = split.grid.shares().filter_map(|(share, cells)| {
            let panes = cells.into_iter().filter_map(|(pane, share)| {
                let thread = thread(pane).filter(|thread| !thread.is_empty())?.clone();
                Some(KeptPane { share, thread })
            });
            let panes: Vec<_> = panes.collect();
            (!panes.is_empty()).then_some(KeptColumn { share, panes })
        });
        let layout = Layout {
            columns: columns.collect(),
        };
        layout.valid().then_some(layout)
    }

    /// The layout to keep, if it changed since the last call. Nothing is kept while the last one
    /// still has to come back.
    pub(crate) fn changed_layout(&mut self) -> Option<Option<Layout>> {
        let idle = !self.split.many() && self.split.kept.is_none();
        if idle || self.split.returning.is_some() {
            return None;
        }
        let layout = self.layout();
        if layout == self.split.kept {
            return None;
        }
        self.split.kept.clone_from(&layout);
        Some(layout)
    }

    #[cfg(test)]
    pub(crate) fn changed_layout_for_test(&self) -> Option<Layout> {
        self.layout()
    }

    pub(crate) fn return_later(&mut self, layout: Option<Layout>) {
        let layout = layout.filter(Layout::valid);
        self.split.kept.clone_from(&layout);
        self.split.returning = layout;
    }

    /// Opens the other conversations of the last run beside the one that was read first. A choice
    /// of the user meanwhile wins.
    pub(crate) fn return_split(&mut self) {
        let Some(layout) = &self.split.returning else {
            return;
        };
        if self.selected.is_empty() && self.generation == 0 || self.opening {
            return;
        }
        // It can have been read more than once by now. Only another conversation is a choice.
        let first = layout.threads().any(|id| *id == self.selected);
        let layout = self.split.returning.take().filter(|_| first);
        let Some(layout) = layout.filter(|_| !self.split.many()) else {
            return;
        };
        let mut open = Vec::new();
        let columns = layout.columns.into_iter().map(|column| {
            let panes = column.panes.into_iter().map(|kept| {
                if kept.thread == self.selected {
                    return (self.split.current, kept.share);
                }
                self.split.given += 1;
                open.push((self.split.given, kept.thread));
                (self.split.given, kept.share)
            });
            (column.share, panes.collect())
        });
        let columns = columns.collect();
        self.split.grid.with_shares(columns);
        for (pane, _) in &open {
            let mut state = Pane::new(*pane);
            state.product.agent.clone_from(&self.product.agent);
            state.product.cwd.clone_from(&self.product.cwd);
            self.split.parked.push((*pane, state));
        }
        for (pane, thread) in open {
            self.with_pane(pane, |view| {
                view.open(thread);
                // One that is gone by now closes its pane.
                view.restoring_thread = true;
            });
        }
        self.product.sidebar.dirty = true;
    }
}
