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

    fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        for column in &mut self.columns {
            column.panes.retain(|pane| keep(&pane.thread));
        }
        self.columns.retain(|column| !column.panes.is_empty());
    }

    /// Whether it can be shown: a few conversations, each once, and shares that are numbers.
    pub(crate) fn valid(&self) -> bool {
        let share = |share: f32| share.is_finite() && share > 0.;
        let threads: std::collections::HashSet<_> = self.threads().collect();
        (2..=grid::MOST).contains(&threads.len())
            && threads.len() == self.threads().count()
            && threads.iter().all(|thread| {
                thread.split_once(':').is_some_and(|(agent, native)| {
                    !agent.is_empty() && !native.is_empty() && !thread.chars().any(char::is_control)
                })
            })
            && self.columns.iter().all(|column| {
                share(column.share)
                    && (1..=2).contains(&column.panes.len())
                    && column.panes.iter().all(|pane| share(pane.share))
            })
    }
}

impl Split {
    pub(crate) fn returning_threads(&self) -> impl Iterator<Item = &String> {
        self.returning.iter().flat_map(Layout::threads)
    }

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
    fn split_columns(&self) -> impl Iterator<Item = (f32, impl Iterator<Item = (f32, &String)>)> {
        let split = &self.split;
        let thread = move |pane: u64| {
            if pane == split.current {
                return Some(&self.selected);
            }
            let mut parked = split.parked.iter();
            parked
                .find(|(id, _)| *id == pane)
                .map(|(_, pane)| &pane.selected)
        };
        split.grid.shares().filter_map(move |(share, cells)| {
            let panes = cells.filter_map(move |(pane, share)| {
                let thread = thread(pane).filter(|thread| !thread.is_empty())?;
                Some((share, thread))
            });
            let mut panes = panes.peekable();
            panes.peek()?;
            Some((share, panes))
        })
    }

    fn layout(&self) -> Option<Layout> {
        if !self.split.many() {
            return None;
        }
        let columns = self.split_columns().map(|(share, panes)| {
            let panes = panes.map(|(share, thread)| KeptPane {
                share,
                thread: thread.clone(),
            });
            KeptColumn {
                share,
                panes: panes.collect(),
            }
        });
        let layout = Layout {
            columns: columns.collect(),
        };
        layout.valid().then_some(layout)
    }

    /// The layout to keep, if it changed since the last call. Nothing is kept while the last one
    /// still has to come back.
    pub(crate) fn changed_layout(&mut self) -> Option<Option<Layout>> {
        if self.split.returning.is_some() {
            return None;
        }
        // Polled every frame. Compare borrowed IDs before building a snapshot for the writer.
        if let Some(kept) = &self.split.kept {
            let mut columns = kept.columns.iter();
            let same = self.split_columns().all(|(share, panes)| {
                columns.next().is_some_and(|column| {
                    share == column.share
                        && panes.eq(column.panes.iter().map(|pane| (pane.share, &pane.thread)))
                })
            });
            if same && columns.next().is_none() {
                return None;
            }
        } else if !self.split.many() || self.open_sessions().nth(1).is_none() {
            return None;
        }
        let layout = self.layout();
        if layout.is_none() && self.split.kept.is_none() {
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

    /// The first conversation can be gone before the other panes even exist.
    pub(super) fn remove_from_returning(&mut self, removed: &std::collections::HashSet<String>) {
        if self.split.many() {
            return;
        }
        let Some(layout) = &mut self.split.returning else {
            return;
        };
        layout.retain(|thread| !removed.contains(thread));
        if self.restoring_thread && removed.contains(&self.selected) {
            let next = layout.threads().next().cloned();
            if let Some(next) = next {
                self.open(next);
                self.restoring_thread = true;
            }
        }
    }

    /// Opens the other conversations of the last run beside the one that was read first. A choice
    /// of the user meanwhile wins.
    pub(crate) fn return_split(&mut self) {
        if self.selected.is_empty() && self.generation == 0 || self.opening {
            return;
        }
        let Some(mut layout) = self.split.returning.take().filter(|_| !self.split.many()) else {
            return;
        };
        // The first open can resolve to a newer session. Count the same conversations as open().
        let routes = &self.product.continuity.logical;
        let focused = routes.root(&self.selected);
        let mut roots = std::collections::HashSet::new();
        layout.retain(|thread| roots.insert(routes.root(thread).to_owned()));
        if roots.len() < 2 || !roots.contains(focused) {
            return;
        }
        let mut open = Vec::new();
        let columns = layout.columns.into_iter().map(|column| {
            let panes = column.panes.into_iter().map(|kept| {
                if routes.root(&kept.thread) == focused {
                    return (self.split.current, kept.share);
                }
                self.split.given += 1;
                let thread = match routes.by_id.get(&kept.thread) {
                    Some(group) => group.active.clone(),
                    None => kept.thread,
                };
                open.push((self.split.given, thread));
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
