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
        let ids = remaining.split_off(
            remaining
                .len()
                .saturating_sub(arco_proto::rpc::THREAD_LOOKUP_LIMIT),
        );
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
        let Ok(result) = serde_json::from_value::<ThreadsListResult>(value) else {
            return;
        };
        let mut found = Vec::new();
        let mut clear = HashSet::new();
        for thread in result.threads {
            if !requested.contains(&thread.id)
                || self.product.prefs["unreadCompleted"][&thread.id] != true
            {
                continue;
            }
            if thread.archived || thread.parent.is_some() {
                clear.insert(thread.id);
            } else if !self
                .product
                .catalogue
                .changes
                .get(&thread.id)
                .is_some_and(|&at| {
                    at > started && !self.product.catalogue.ids.contains_key(&thread.id)
                })
            {
                found.push(thread);
            } else {
                clear.insert(thread.id);
            }
        }
        self.upsert_page(found, started);
        self.reconcile_unread(clear, started, remaining, epoch)
    }

    fn reconcile_unread(
        &mut self,
        clear: HashSet<String>,
        started: u64,
        remaining: Vec<String>,
        epoch: u64,
    ) {
        // An index rebuild may temporarily omit a valid ID. Only a returned
        // summary or a newer catalogue event can establish its disposition.
        if !clear.is_empty() {
            let mut unread = self.product.prefs["unreadCompleted"]
                .as_object()
                .cloned()
                .unwrap_or_default();
            for id in clear {
                if self
                    .product
                    .catalogue
                    .changes
                    .get(&id)
                    .is_some_and(|&at| at > started)
                    && self
                        .product
                        .catalogue
                        .ids
                        .get(&id)
                        .and_then(|&index| self.catalog.get(index))
                        .is_some_and(|thread| !thread.archived && thread.parent.is_none())
                {
                    continue;
                }
                unread.remove(&id);
            }
            self.pref("unreadCompleted", json!(unread));
        }
        if !remaining.is_empty() {
            self.lookup_unread(remaining, started, epoch);
        }
    }
    pub(crate) fn refresh_active(&mut self) {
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
    fn sync_project_filter(&mut self) {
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
            page.status = PageStatus::Queued;
            page.overlap = 0;
            catalogue.project_queue.push_back(scope);
        }
        self.product.sidebar.dirty = true;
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
        let query = params(&scope, page.cursor.clone(), &self.product.prefs);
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
            Ok(result) => {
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
        let pending: HashSet<_> = self
            .product
            .catalogue
            .pages
            .iter()
            .filter_map(|(scope, page)| match scope {
                Scope::Project(path) if page.pending() => Some(path.as_str()),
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
                    .is_some_and(|path| pending.contains(path))
                || thread.id == self.selected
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
        // Retain preserves order. Only removals invalidate existing row positions.
        if self.catalog.len() != previous_len {
            self.product.catalogue.ids = self
                .catalog
                .iter()
                .enumerate()
                .map(|(at, thread)| (thread.id.clone(), at))
                .collect();
            self.product.sidebar.dirty = true;
        }
        let pages = &mut self.product.catalogue.pages;
        let old_pages = pages.len();
        pages.retain(|scope, page| page.pending() || matches!(scope, Scope::Children(_)));
        self.product.sidebar.dirty |= pages.len() != old_pages;
        self.upsert_page(threads, started);
    }
}

#[cfg(test)]
mod tests;
