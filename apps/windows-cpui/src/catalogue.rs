use crate::application::CatalogueRequest;
use crate::{Conversation, application::Pending};
use arco_proto::{
    ThreadStatus, ThreadSummary,
    rpc::{ThreadsListParams, ThreadsListResult},
};
use serde_json::json;
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    Project(String),
    Children(String),
}

const PROJECT_READS: usize = 4;

fn lookup_batch(ids: &mut Vec<String>) -> Vec<String> {
    let limit = arco_proto::rpc::THREAD_LOOKUP_LIMIT;
    if ids.len() <= limit {
        std::mem::take(ids)
    } else {
        ids.split_off(ids.len() - limit)
    }
}

#[derive(Default)]
pub(crate) struct Refresh {
    pub threads: Vec<ThreadSummary>,
    pub pages: usize,
    pub cursor: Option<String>,
    pub started: u64,
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PageStatus {
    #[default]
    Idle,
    Queued,
    Loading(u64),
    Ready,
    Failed,
}

#[derive(Default)]
pub struct Page {
    pub(crate) depth: usize,
    pub(crate) refresh: Option<Refresh>,
    pub(crate) status: PageStatus,
    pub(crate) cursor: Option<String>,
    pub(crate) overlap: u8,
}

impl Page {
    pub(crate) fn pending(&self) -> bool {
        matches!(self.status, PageStatus::Queued | PageStatus::Loading(_))
    }
    pub(crate) fn failed(&self) -> bool {
        self.status == PageStatus::Failed
    }
    pub(crate) fn exhausted(&self) -> bool {
        self.status == PageStatus::Ready && self.cursor.is_none()
    }
    pub(crate) fn complete(&mut self, revision: u64, success: bool) -> bool {
        if self.status != PageStatus::Loading(revision) {
            return false;
        }
        self.status = if success {
            PageStatus::Ready
        } else {
            if self.refresh.is_some() {
                self.refresh = Some(Refresh::default());
            }
            PageStatus::Failed
        };
        true
    }
}

pub fn needs_attention(thread: &ThreadSummary) -> bool {
    matches!(
        thread.status,
        ThreadStatus::Running | ThreadStatus::AwaitingInput
    ) || thread.status == ThreadStatus::Error && thread.unseen_failure_id.is_some()
}

pub fn root_params(prefs: &serde_json::Value, cursor: Option<String>) -> ThreadsListParams {
    let agents: Vec<String> = prefs["filters"]["agentIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| {
            value
                .as_str()
                .filter(|id| !id.trim().is_empty())
                .map(str::to_owned)
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut sources: Vec<arco_proto::ThreadSource> = prefs["filters"]["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| serde_json::from_value(value.clone()).ok())
        .collect();
    if matches!(
        prefs["sidebarScope"].as_str(),
        Some("arco" | "verre" | "vetro")
    ) && sources.is_empty()
    {
        sources.push(arco_proto::ThreadSource::Arco);
    }
    ThreadsListParams {
        agent_ids: (!agents.is_empty()).then_some(agents),
        include_internal: Some(
            prefs["filters"]["showInternal"] == true
                || sources.contains(&arco_proto::ThreadSource::Exec),
        ),
        sources: (!sources.is_empty()).then_some(sources),
        include_children: Some(false),
        include_archived: Some(true),
        limit: Some(500),
        cursor,
        ..Default::default()
    }
}
fn params(scope: &Scope, cursor: Option<String>, prefs: &serde_json::Value) -> ThreadsListParams {
    let mut query = match scope {
        Scope::Project(_) => root_params(prefs, cursor.clone()),
        Scope::Children(_) => ThreadsListParams {
            include_internal: Some(true),
            include_archived: Some(true),
            ..Default::default()
        },
    };
    query.project_path = match scope {
        Scope::Project(path) => Some(path.clone()),
        _ => None,
    };
    query.parent_id = match scope {
        Scope::Children(id) => Some(id.clone()),
        _ => None,
    };
    query.include_children = Some(matches!(scope, Scope::Children(_)));
    query.limit = Some(200);
    query.cursor = cursor;
    query
}

impl Conversation {
    pub(crate) fn ensure_linked_children(&mut self, item: &arco_proto::Item) {
        let arco_proto::ItemKind::ToolCall(call) = &item.kind else {
            return;
        };
        if !self.product.connected || self.selected.is_empty()
            || !call.child_thread_ids.iter().any(|id| !self.product.catalogue.ids.contains_key(id))
            || self.product.pending.values().any(|p| matches!(p, Pending::Catalogue(
                CatalogueRequest::LinkedChildren { generation, .. }) if *generation == self.generation))
        {
            return;
        }
        self.read_linked_children(None, self.product.catalogue.clock);
    }

    /// The end of a child can get lost with the connection, and the lists that are read again then
    /// have no children. So one that seems to work is asked for when its parent opens.
    pub(crate) fn check_children(&mut self) {
        if self.child_in_hand().is_some() {
            self.read_linked_children(None, self.product.catalogue.clock);
        }
    }

    fn read_linked_children(&mut self, cursor: Option<String>, started: u64) {
        // An older host lets paired computers list a parent's children but not use threads.lookup.
        let query = params(
            &Scope::Children(self.selected.clone()),
            cursor.clone(),
            &self.product.prefs,
        );
        self.rpc(
            "threads.list",
            json!(query),
            Pending::Catalogue(CatalogueRequest::LinkedChildren {
                generation: self.generation,
                started,
                cursor,
            }),
        );
    }

    pub(crate) fn receive_linked_children(
        &mut self,
        generation: u64,
        started: u64,
        cursor: Option<String>,
        value: serde_json::Value,
    ) {
        if generation != self.generation || !self.product.connected {
            return;
        }
        let Ok(page) = serde_json::from_value::<ThreadsListResult>(value) else {
            return;
        };
        self.upsert_page(page.threads, started);
        if page.next_cursor.is_some() && page.next_cursor != cursor {
            self.read_linked_children(page.next_cursor, started);
        }
    }

    pub(crate) fn restore_unread(&mut self) {
        if !self.product.ready || !self.product.catalogue.loaded || !self.product.connected {
            return;
        }
        let missing: Vec<String> = self.product.prefs["unreadCompleted"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(id, value)| **value == true && !self.product.catalogue.ids.contains_key(*id))
            .map(|(id, _)| id.clone())
            .collect();
        if missing.is_empty() {
            return;
        }
        let epoch = self.product.next + 1;
        self.product.revisions.insert("unread", epoch);
        self.lookup_unread(missing, self.product.catalogue.clock, epoch);
    }
    fn lookup_unread(&mut self, mut remaining: Vec<String>, started: u64, epoch: u64) {
        let ids = lookup_batch(&mut remaining);
        let params = json!({"threadIds":ids});
        self.rpc(
            "threads.lookup",
            params,
            Pending::Catalogue(CatalogueRequest::Unread {
                requested: ids.into_iter().collect(),
                remaining,
                started,
                epoch,
            }),
        );
    }
    pub(crate) fn receive_unread(
        &mut self,
        requested: HashSet<String>,
        remaining: Vec<String>,
        started: u64,
        epoch: u64,
        value: serde_json::Value,
    ) {
        if self.product.revisions.get("unread") != Some(&epoch) {
            return;
        }
        let Ok(mut result) = serde_json::from_value::<ThreadsListResult>(value) else {
            return;
        };
        // A missing index entry says nothing about the unread mark. A newer update or
        // removal has already reconciled its own mark.
        result.threads.retain(|thread| {
            if !requested.contains(&thread.id)
                || self.product.prefs["unreadCompleted"][&thread.id] != true
            {
                return false;
            }
            if thread.archived || !crate::child::keeps_unread(thread) {
                if self
                    .product
                    .catalogue
                    .changes
                    .get(&thread.id)
                    .is_none_or(|&at| at <= started)
                {
                    self.clear_unread(&thread.id);
                }
                return false;
            }
            true
        });
        self.upsert_page(result.threads, started);
        if !remaining.is_empty() {
            self.lookup_unread(remaining, started, epoch);
        }
    }
    /// Asks for each conversation that seems to work. What ended while no events came can be in
    /// none of the lists: they have no children, and the filter leaves others out.
    fn check_working(&mut self) {
        let working = self.catalog.iter().filter(|thread| needs_attention(thread));
        let mut ids: Vec<_> = working.map(|thread| thread.id.clone()).collect();
        while !ids.is_empty() {
            let requested = lookup_batch(&mut ids);
            self.rpc(
                "threads.lookup",
                json!({"threadIds":requested}),
                Pending::Catalogue(CatalogueRequest::Working {
                    requested,
                    started: self.product.catalogue.clock,
                }),
            );
        }
    }
    pub(crate) fn receive_working(
        &mut self,
        mut requested: Vec<String>,
        started: u64,
        value: serde_json::Value,
    ) {
        let Ok(page) = serde_json::from_value::<ThreadsListResult>(value) else {
            return;
        };
        // Lookup also omits temporarily unavailable records. Leave open panels to
        // their own reads and keep unread results until a confirmed removal.
        let found: HashSet<_> = page
            .threads
            .iter()
            .map(|thread| thread.id.as_str())
            .collect();
        requested.retain(|id| {
            let changed = self.product.catalogue.changes.get(id);
            !found.contains(id.as_str())
                && changed.is_none_or(|&at| at <= started)
                && self.product.prefs["unreadCompleted"][id] != true
                && !self.is_open(id)
                && !std::iter::once(&self.child)
                    .chain(self.split.others().map(|pane| &pane.child))
                    .any(|panel| panel.id == *id || panel.list.as_ref() == Some(id))
        });
        #[cfg(windows)]
        requested.retain(|id| !self.browser_uses_thread(id));
        if !requested.is_empty() {
            self.prune_threads(requested);
        }
        self.upsert_page(page.threads, started);
    }
    pub(crate) fn refresh_active(&mut self) {
        // An older lookup arriving first would advance the clock past the new snapshot.
        self.product.pending.retain(|_, request| {
            !matches!(
                request,
                Pending::Catalogue(CatalogueRequest::Working { .. })
            )
        });
        self.check_working();
        let request = self.product.next + 1;
        self.product.revisions.insert("active", request);
        self.rpc(
            "threads.active",
            json!({}),
            Pending::Catalogue(CatalogueRequest::Active {
                started: self.product.catalogue.clock,
                request,
            }),
        );
    }
    pub(crate) fn project_by_key(&self, key: &str) -> Option<&arco_proto::Project> {
        let projects = &self.product.catalogue.projects;
        let index = self.product.catalogue.project_index.get_or_init(|| {
            let mut index = HashMap::with_capacity(projects.len());
            for (position, project) in projects.iter().enumerate() {
                index
                    .entry(crate::sidebar::path_key(&project.path))
                    .or_insert(position);
            }
            index
        });
        index.get(key).and_then(|&position| projects.get(position))
    }
    pub(crate) fn replace_projects(&mut self, projects: Vec<arco_proto::Project>) {
        self.product.catalogue.projects = projects;
        self.product.catalogue.project_index.take();
        self.product.sidebar.dirty = true;
        self.product.worktrees.queue = crate::sidebar::model::worktree_candidates(
            &self.product.catalogue.projects,
            self.product.host.app_info.as_ref(),
        )
        .into_iter()
        .filter(|path| {
            !self.product.worktrees.cache.contains_key(path)
                && !self
                    .product
                    .worktrees
                    .pending
                    .contains_key(&crate::sidebar::path_key(path))
        })
        .collect();
        self.pump_worktrees();
    }
    pub(crate) fn pump_worktrees(&mut self) {
        if !self.product.connected {
            return;
        }
        while self.product.worktrees.pending.len() < 4 {
            let Some(path) = self.product.worktrees.queue.pop_front() else {
                break;
            };
            if !self.product.worktrees.cache.contains_key(&path) {
                self.request_worktrees(&path);
            }
        }
    }
    // Use exactly the same checkout and subfolder membership as sidebar assembly.
    pub(crate) fn grouped_projects(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        self.product
            .worktrees
            .cache
            .members()
            .filter(|&(main, key, _)| {
                key != main
                    && self.project_by_key(main).is_some_and(|root| {
                        !self
                            .project_by_key(key)
                            .is_some_and(|project| project.pinned || project.hidden != root.hidden)
                    })
            })
    }

    // A first-page refresh can race a user-initiated read. Only a different
    // query invalidates the outstanding project cursors.
    pub(crate) fn sync_project_filter(&mut self) {
        let filter = json!(root_params(&self.product.prefs, None));
        let catalog = &mut self.product.catalogue;
        if catalog.project_filter.as_ref() != Some(&filter) {
            catalog.project_filter = Some(filter);
            catalog.project_queue.clear();
            let old = catalog.pages.len();
            catalog
                .pages
                .retain(|scope, _| matches!(scope, Scope::Children(_)));
            self.product.sidebar.dirty |= old != catalog.pages.len();
        }
    }

    pub(crate) fn load_project_group(&mut self, path: &str) {
        if !self.product.connected {
            return;
        }
        self.sync_project_filter();
        let root = crate::sidebar::path_key(path);
        let mut paths = BTreeSet::from([path.to_owned()]);
        for (main, key, _) in self.grouped_projects() {
            if main == root
                && let Some(project) = self.project_by_key(key)
            {
                paths.insert(project.path.clone());
            }
        }
        let catalogue = &mut self.product.catalogue;
        let mut scopes: Vec<_> = paths
            .into_iter()
            .map(Scope::Project)
            .filter(|scope| {
                catalogue
                    .pages
                    .get(scope)
                    .is_none_or(|page| !page.pending() && !page.exhausted())
            })
            .collect();
        // Visit unrequested folders before continuing a large checkout.
        scopes.sort_by_key(|scope| {
            catalogue.pages.get(scope).map_or((true, false), |p| {
                (!p.failed(), p.status == PageStatus::Ready)
            })
        });
        for scope in scopes {
            let page = catalogue.pages.entry(scope.clone()).or_default();
            if let Some(window) = &mut page.refresh {
                window.started = catalogue.clock;
            }
            page.status = PageStatus::Queued;
            page.overlap = 0;
            catalogue.project_queue.push_back(scope);
        }
        self.product.sidebar.dirty = true;
        self.pump_project_pages();
    }

    pub(crate) fn refresh_project_pages(&mut self) {
        let state = &mut self.product.catalogue;
        state.project_queue.clear();
        for (scope, page) in &mut state.pages {
            if !matches!(scope, Scope::Project(_)) || page.status == PageStatus::Idle {
                continue;
            }
            // Keep the previous window and cursor usable until its replacement is complete.
            if page.pending() && page.refresh.is_none() {
                page.depth += 1;
            }
            page.refresh = Some(Refresh {
                started: state.clock,
                ..Default::default()
            });
            page.status = PageStatus::Queued;
            state.project_queue.push_back(scope.clone());
        }
        self.pump_project_pages();
    }

    pub(crate) fn pump_project_pages(&mut self) {
        if !self.product.connected || self.product.catalogue.project_queue.is_empty() {
            return;
        }
        // Only count live RPCs, not the entire set of previously visited folders.
        let running = self
            .product
            .pending
            .values()
            .filter(|request| {
                matches!(
                    request,
                    Pending::Catalogue(CatalogueRequest::Page {
                        scope: Scope::Project(_),
                        ..
                    })
                )
            })
            .count();
        for _ in running..PROJECT_READS {
            let Some(scope) = self.product.catalogue.project_queue.pop_front() else {
                break;
            };
            let Some(page) = self.product.catalogue.pages.get_mut(&scope) else {
                continue;
            };
            if page.status != PageStatus::Queued {
                continue;
            }
            page.status = PageStatus::Idle;
            self.load_page(scope, false);
        }
    }

    pub(crate) fn load_page(&mut self, scope: Scope, reset: bool) {
        if !self.product.connected {
            return;
        }
        let page = self
            .product
            .catalogue
            .pages
            .entry(scope.clone())
            .or_default();
        if page.pending() || !reset && page.exhausted() {
            return;
        }
        if reset {
            page.overlap = 0;
            page.cursor = None;
        }
        let revision = self.product.next + 1;
        page.status = PageStatus::Loading(revision);
        let cursor = if let Some(window) = &page.refresh {
            window.cursor.clone()
        } else {
            page.cursor.clone()
        };
        let query = params(&scope, cursor, &self.product.prefs);
        self.rpc(
            "threads.list",
            json!(query),
            Pending::Catalogue(CatalogueRequest::Page {
                scope,
                revision,
                started: self.product.catalogue.clock,
            }),
        );
        self.product.sidebar.dirty = true;
    }
    pub(crate) fn receive_page(
        &mut self,
        scope: Scope,
        revision: u64,
        started: u64,
        value: serde_json::Value,
    ) {
        let Some(page) = self
            .product
            .catalogue
            .pages
            .get_mut(&scope)
            .filter(|page| page.status == PageStatus::Loading(revision))
        else {
            self.pump_project_pages();
            return;
        };
        let result = serde_json::from_value::<ThreadsListResult>(value);
        page.complete(revision, result.is_ok());
        match result {
            Ok(result) if page.refresh.is_some() => {
                let mut window = page.refresh.take().unwrap();
                window.pages += 1;
                window.threads.extend(result.threads);
                if result.next_cursor.is_some() && window.cursor == result.next_cursor {
                    page.status = PageStatus::Failed;
                    page.refresh = Some(Refresh::default());
                } else if window.pages < page.depth && result.next_cursor.is_some() {
                    window.cursor = result.next_cursor;
                    page.refresh = Some(window);
                    page.status = PageStatus::Idle;
                    self.load_page(scope, false);
                    return;
                } else {
                    page.cursor = result.next_cursor;
                    page.overlap = 0;
                    page.depth = window.pages;
                    if let Scope::Project(path) = scope {
                        let ids: HashSet<_> =
                            window.threads.iter().map(|t| t.id.as_str()).collect();
                        let previous = self.catalog.len();
                        self.catalog.retain(|t| {
                            t.cwd.as_deref() != Some(path.as_str())
                                || t.parent.is_some()
                                || ids.contains(t.id.as_str())
                                || t.id == self.selected
                                || self.split.elsewhere(&t.id)
                                || t.live
                                || needs_attention(t)
                                || self.product.prefs["unreadCompleted"][&t.id] == true
                                || self
                                    .product
                                    .catalogue
                                    .changes
                                    .get(&t.id)
                                    .is_some_and(|&at| at > window.started)
                        });
                        self.reindex_after_removal(previous);
                    }
                    self.upsert_page(window.threads, window.started);
                }
            }
            Ok(result) => {
                page.depth += 1;
                // The global list and the group start at different cursors. A project
                // page can consist entirely of rows that were already in the global list.
                let repeated = result.next_cursor.is_some() && page.cursor == result.next_cursor;
                let overlap = result.next_cursor.is_some()
                    && !result.threads.is_empty()
                    && result
                        .threads
                        .iter()
                        .all(|t| self.product.catalogue.ids.contains_key(&t.id));
                page.cursor = result.next_cursor.filter(|_| !repeated);
                let advance = overlap && !repeated && page.overlap < 3 && self.product.connected;
                if advance {
                    page.overlap += 1;
                } else {
                    page.overlap = 0;
                }
                self.upsert_page(result.threads, started);
                if advance {
                    self.load_page(scope, false);
                }
            }
            Err(error) => {
                self.report(error.to_string());
            }
        }
        self.product.sidebar.dirty = true;
        self.pump_project_pages();
    }
    pub(crate) fn upsert_page(&mut self, threads: Vec<ThreadSummary>, started: u64) {
        let threads = threads
            .into_iter()
            .filter(|thread| {
                self.product
                    .catalogue
                    .changes
                    .get(&thread.id)
                    .is_none_or(|&revision| revision <= started)
            })
            .collect();
        self.upsert(threads);
    }
    pub(crate) fn reset_catalogue(&mut self, threads: Vec<ThreadSummary>, started: u64) {
        self.sync_project_filter();
        let paged: HashSet<_> = self
            .product
            .catalogue
            .pages
            .iter()
            .filter_map(|(scope, page)| match scope {
                Scope::Project(path) if page.status != PageStatus::Idle => Some(path.as_str()),
                _ => None,
            })
            .collect();
        let page_ids: HashSet<_> = threads.iter().map(|thread| thread.id.as_str()).collect();
        let previous_len = self.catalog.len();
        self.catalog.retain(|thread| {
            thread.parent.is_some()
                || thread
                    .cwd
                    .as_deref()
                    .is_some_and(|path| paged.contains(path))
                || thread.id == self.selected
                || self.split.elsewhere(&thread.id)
                || thread.live
                || needs_attention(thread)
                || self.product.prefs["unreadCompleted"][&thread.id] == true
                || self
                    .product
                    .catalogue
                    .changes
                    .get(&thread.id)
                    .is_some_and(|&revision| revision > started)
                || page_ids.contains(thread.id.as_str())
        });
        self.reindex_after_removal(previous_len);
        let pages = &mut self.product.catalogue.pages;
        let old_pages = pages.len();
        pages.retain(|scope, page| {
            page.status != PageStatus::Idle || matches!(scope, Scope::Children(_))
        });
        self.product.sidebar.dirty |= pages.len() != old_pages;
        self.upsert_page(threads, started);
    }

    fn reindex_after_removal(&mut self, previous_len: usize) {
        if self.catalog.len() != previous_len {
            self.product.catalogue.ids = self
                .catalog
                .iter()
                .enumerate()
                .map(|(at, thread)| (thread.id.clone(), at))
                .collect();
            self.product.sidebar.dirty = true;
        }
    }
}

#[cfg(test)]
mod tests;
