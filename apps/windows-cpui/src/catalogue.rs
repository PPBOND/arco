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

#[derive(Default)]
pub struct Page {
    pub pending: bool,
    pub started: bool,
    pub cursor: Option<String>,
    pub revision: u64,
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
    if prefs["sidebarScope"] == "arco" && sources.is_empty() {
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
        if !self.product.ready || !self.product.catalog_loaded || !self.product.connected {
            return;
        }
        let missing: Vec<String> = self.product.prefs["unreadCompleted"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(id, value)| **value == true && !self.product.catalog_ids.contains_key(*id))
            .map(|(id, _)| id.clone())
            .collect();
        if missing.is_empty() {
            return;
        }
        let epoch = self.product.next + 1;
        self.product.revisions.insert("unread", epoch);
        self.lookup_unread(missing, self.product.catalog_clock, epoch);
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
            Pending::Unread {
                requested: ids.into_iter().collect(),
                remaining,
                started,
                epoch,
            },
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
                .catalog_changes
                .get(&thread.id)
                .is_some_and(|&at| {
                    at > started && !self.product.catalog_ids.contains_key(&thread.id)
                })
            {
                found.push(thread);
            } else {
                clear.insert(thread.id);
            }
        }
        self.upsert_page(found, started);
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
                    .catalog_changes
                    .get(&id)
                    .is_some_and(|&at| at > started)
                    && self
                        .product
                        .catalog_ids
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
            Pending::Active {
                started: self.product.catalog_clock,
                request,
            },
        );
    }
    pub(crate) fn project_by_key(&self, key: &str) -> Option<&arco_proto::Project> {
        let projects = &self.product.projects;
        let index = self.product.project_index.get_or_init(|| {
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
        self.product.projects = projects;
        self.product.project_index.take();
        self.product.sidebar_dirty = true;
        self.product.worktrees_queue = crate::sidebar::model::worktree_candidates(
            &self.product.projects,
            self.product.app_info.as_ref(),
        )
        .into_iter()
        .filter(|path| {
            !self.product.worktrees.contains_key(path)
                && !self
                    .product
                    .worktrees_pending
                    .contains_key(&crate::sidebar::path_key(path))
        })
        .collect();
        self.pump_worktrees();
    }
    pub(crate) fn pump_worktrees(&mut self) {
        if !self.product.connected {
            return;
        }
        while self.product.worktrees_pending.len() < 4 {
            let Some(path) = self.product.worktrees_queue.pop_front() else {
                break;
            };
            if !self.product.worktrees.contains_key(&path) {
                self.request_worktrees(&path);
            }
        }
    }
    pub(crate) fn load_project_group(&mut self, path: &str) {
        let root = crate::sidebar::path_key(path);
        let mut paths = std::collections::BTreeSet::from([path.to_owned()]);
        let hidden = self
            .project_by_key(&root)
            .is_some_and(|project| project.hidden);
        if let Some(info) = self.product.worktrees.by_key(&root).filter(|info| {
            info.main_root
                .as_deref()
                .is_some_and(|main| crate::sidebar::path_key(main) == root)
        }) {
            for worktree in &info.worktrees {
                if let Some(project) =
                    self.project_by_key(&crate::sidebar::path_key(&worktree.path))
                    && !project.pinned
                    && project.hidden == hidden
                {
                    paths.insert(project.path.clone());
                }
            }
        }
        let slots = 4usize.saturating_sub(
            self.product
                .pages
                .iter()
                .filter(|(scope, page)| matches!(scope, Scope::Project(_)) && page.pending)
                .count(),
        );
        let scopes: Vec<_> = paths
            .into_iter()
            .map(Scope::Project)
            .filter(|scope| {
                self.product
                    .pages
                    .get(scope)
                    .is_none_or(|page| !page.pending && (!page.started || page.cursor.is_some()))
            })
            .take(slots)
            .collect();
        for scope in scopes {
            self.load_page(scope, false);
        }
    }
    pub(crate) fn load_page(&mut self, scope: Scope, reset: bool) {
        if !self.product.connected {
            return;
        }
        let page = self.product.pages.entry(scope.clone()).or_default();
        if page.pending || !reset && page.started && page.cursor.is_none() {
            return;
        }
        if reset {
            page.cursor = None;
        }
        page.pending = true;
        page.revision = self.product.next + 1;
        let revision = page.revision;
        let query = params(&scope, page.cursor.clone(), &self.product.prefs);
        self.rpc(
            "threads.list",
            json!(query),
            Pending::Page {
                scope,
                revision,
                started: self.product.catalog_clock,
            },
        );
        self.product.sidebar_dirty = true;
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
            .pages
            .get_mut(&scope)
            .filter(|page| page.revision == revision)
        else {
            return;
        };
        page.pending = false;
        match serde_json::from_value::<ThreadsListResult>(value) {
            Ok(result) => {
                page.started = true;
                page.cursor = result.next_cursor;
                self.upsert_page(result.threads, started);
            }
            Err(error) => self.status = error.to_string(),
        }
        self.product.sidebar_dirty = true;
    }
    pub(crate) fn upsert_page(&mut self, threads: Vec<ThreadSummary>, started: u64) {
        let threads = threads
            .into_iter()
            .filter(|thread| {
                self.product
                    .catalog_changes
                    .get(&thread.id)
                    .is_none_or(|&revision| revision <= started)
            })
            .collect();
        self.upsert(threads);
    }
    pub(crate) fn reset_catalogue(&mut self, threads: Vec<ThreadSummary>, started: u64) {
        let page_ids: HashSet<_> = threads.iter().map(|thread| thread.id.as_str()).collect();
        self.catalog.retain(|thread| {
            thread.parent.is_some()
                || thread.id == self.selected
                || thread.live
                || needs_attention(thread)
                || self.product.prefs["unreadCompleted"][&thread.id] == true
                || self
                    .product
                    .catalog_changes
                    .get(&thread.id)
                    .is_some_and(|&revision| revision > started)
                || page_ids.contains(thread.id.as_str())
        });
        self.product.catalog_ids = self
            .catalog
            .iter()
            .enumerate()
            .map(|(at, thread)| (thread.id.clone(), at))
            .collect();
        self.product
            .pages
            .retain(|scope, _| matches!(scope, Scope::Children(_)));
        self.upsert_page(threads, started);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn summary(id: &str, status: ThreadStatus) -> ThreadSummary {
        serde_json::from_value(json!({"id":id,"agentId":"codex","nativeId":id,"title":id,"updatedAt":1,"source":"cli","status":status,"live":false,"resumable":true,"childCount":0,"archived":false})).unwrap()
    }
    #[test]
    fn project_and_child_queries_keep_their_own_cursor_and_scope() {
        let project = params(
            &Scope::Project("C:/work".into()),
            Some("project-next".into()),
            &json!({}),
        );
        assert_eq!(project.project_path.as_deref(), Some("C:/work"));
        assert_eq!(project.cursor.as_deref(), Some("project-next"));
        assert_eq!(project.include_children, Some(false));
        let child = params(
            &Scope::Children("parent".into()),
            Some("child-next".into()),
            &json!({}),
        );
        assert_eq!(child.parent_id.as_deref(), Some("parent"));
        assert_eq!(child.cursor.as_deref(), Some("child-next"));
        assert_eq!(child.include_children, Some(true));
    }
    #[test]
    fn an_old_catalogue_page_cannot_replace_live_metadata_or_restore_a_removal() {
        let mut app = Conversation::default();
        app.upsert(vec![
            summary("changed", ThreadStatus::Running),
            summary("removed", ThreadStatus::Idle),
        ]);
        let started = app.product.catalog_clock;
        let mut current = summary("changed", ThreadStatus::AwaitingInput);
        current.title = "Current title".into();
        app.upsert(vec![current]);
        app.remove_threads(vec!["removed".into()]);
        app.upsert_page(
            vec![
                summary("changed", ThreadStatus::Idle),
                summary("removed", ThreadStatus::Idle),
            ],
            started,
        );
        assert_eq!(app.catalog.len(), 1);
        assert_eq!(app.catalog[0].title, "Current title");
        assert_eq!(app.catalog[0].status, ThreadStatus::AwaitingInput);
    }
    #[test]
    fn first_page_refresh_retains_an_older_active_root() {
        let mut app = Conversation::default();
        app.upsert(vec![
            summary("old-active", ThreadStatus::Running),
            summary("old-idle", ThreadStatus::Idle),
        ]);
        let started = app.product.catalog_clock;
        app.reset_catalogue(vec![summary("recent", ThreadStatus::Idle)], started);
        assert!(app.product.catalog_ids.contains_key("old-active"));
        assert!(!app.product.catalog_ids.contains_key("old-idle"));
        assert!(app.product.catalog_ids.contains_key("recent"));
    }
    #[test]
    fn an_old_active_snapshot_cannot_override_a_change_or_removal() {
        let mut app = Conversation::default();
        app.upsert(vec![
            summary("changed", ThreadStatus::Running),
            summary("removed", ThreadStatus::Running),
        ]);
        app.refresh_active();
        let request = app.product.next;
        let mut current = summary("changed", ThreadStatus::Idle);
        current.title = "Current".into();
        app.upsert(vec![current]);
        app.remove_threads(vec!["removed".into()]);
        app.receive_reply(request,json!({"threads":[summary("changed",ThreadStatus::Running),summary("removed",ThreadStatus::Running)],"nextCursor":null}));
        assert_eq!(app.catalog.len(), 1);
        assert_eq!(app.catalog[0].title, "Current");
        assert_eq!(app.catalog[0].status, ThreadStatus::Idle);
    }
    #[test]
    fn rebuilt_project_pages_do_not_reuse_request_identity() {
        let mut app = Conversation::default();
        app.product.connected = true;
        let scope = Scope::Project("C:/work".into());
        app.load_page(scope.clone(), false);
        let old = app.product.next;
        app.product.pages.clear();
        app.load_page(scope.clone(), false);
        let new = app.product.next;
        assert_ne!(old, new);
        app.receive_reply(new, json!({"threads":[],"nextCursor":"new"}));
        app.receive_reply(old, json!({"threads":[],"nextCursor":"old"}));
        assert_eq!(app.product.pages[&scope].cursor.as_deref(), Some("new"));
        assert!(!app.product.pages[&scope].pending);
    }
    #[test]
    fn persisted_unread_completion_is_looked_up_by_id_even_beyond_the_catalogue() {
        let mut app = Conversation::default();
        app.product.ready = true;
        app.product.connected = true;
        app.product.catalog_loaded = true;
        app.product.prefs = json!({"unreadCompleted":{"older":true,"unindexed":true}});
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.restore_unread();
        let crate::backend::Command::Rpc(id, "threads.lookup", params) =
            commands.try_recv().unwrap()
        else {
            panic!("expected a direct thread lookup")
        };
        assert_eq!(params["threadIds"].as_array().unwrap().len(), 2);
        app.receive_reply(
            id,
            json!({"threads":[summary("older",ThreadStatus::Idle)],"nextCursor":null}),
        );
        assert!(app.product.catalog_ids.contains_key("older"));
        assert_eq!(app.product.prefs["unreadCompleted"]["older"], true);
        assert_eq!(app.product.prefs["unreadCompleted"]["unindexed"], true);
    }
    #[test]
    fn unread_lookup_requests_one_bounded_batch_at_a_time() {
        use arco_proto::rpc::THREAD_LOOKUP_LIMIT;
        let mut app = Conversation::default();
        app.product.ready = true;
        app.product.connected = true;
        app.product.catalog_loaded = true;
        app.product.prefs["unreadCompleted"] = serde_json::Value::Object(
            (0..=THREAD_LOOKUP_LIMIT)
                .map(|n| (format!("u{n}"), json!(true)))
                .collect(),
        );
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.restore_unread();
        let mut seen = HashSet::new();
        for expected in [THREAD_LOOKUP_LIMIT, 1] {
            let crate::backend::Command::Rpc(id, "threads.lookup", params) =
                commands.try_recv().unwrap()
            else {
                panic!("expected lookup")
            };
            assert!(commands.try_recv().is_err());
            let ids = params["threadIds"].as_array().unwrap();
            assert_eq!(ids.len(), expected);
            for id in ids {
                assert!(seen.insert(id.as_str().unwrap().to_owned()));
            }
            app.receive_reply(id, json!({"threads":[],"nextCursor":null}));
        }
        assert_eq!(seen.len(), THREAD_LOOKUP_LIMIT + 1);
    }
    #[test]
    fn a_late_unread_scan_cannot_clear_a_newer_completion() {
        for archived_snapshot in [true, false] {
            let mut app = Conversation::default();
            app.product.ready = true;
            app.product.connected = true;
            app.product.catalog_loaded = true;
            app.product.prefs = json!({"unreadCompleted":{"thread":true}});
            app.restore_unread();
            let request = app.product.next;
            let current = summary("thread", ThreadStatus::Idle);
            app.upsert(vec![current]);
            let mut old = summary("thread", ThreadStatus::Idle);
            old.archived = true;
            app.receive_reply(
                request,
                json!({"threads":if archived_snapshot{vec![old]}else{vec![]},"nextCursor":null}),
            );
            assert_eq!(app.product.prefs["unreadCompleted"]["thread"], true);
            assert!(!app.catalog[0].archived);
        }
    }
    #[test]
    fn initial_catalogue_waits_for_persisted_filters_without_index_events() {
        let mut app = Conversation::default();
        app.refresh();
        assert!(!app.catalog_pending);
        app.fetch("prefs.get", json!({}), "prefs");
        let id = app.product.next;
        app.receive_reply(id,json!({"prefs":{"filters":{"showInternal":true,"sources":["exec"],"agentIds":["b","a","b"]}}}));
        assert!(app.catalog_pending);
        let query = root_params(&app.product.prefs, None);
        assert_eq!(query.include_internal, Some(true));
        assert_eq!(query.sources, Some(vec![arco_proto::ThreadSource::Exec]));
        assert_eq!(query.agent_ids, Some(vec!["a".into(), "b".into()]));
    }
}
