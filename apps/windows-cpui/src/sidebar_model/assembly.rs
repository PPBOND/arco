use super::*;
#[path = "assembly/rows.rs"]
mod rows;
type Parents = HashMap<String, (String, String)>;
type Threads<'a> = Vec<&'a ThreadSummary>;
type Children<'a> = HashMap<&'a str, Threads<'a>>;

struct Catalog<'a> {
    app: &'a Conversation,
    parents: Parents,
    home: String,
    data: String,
    stats: HashMap<String, ProjectStats<'a>>,
    selected_path: String,
    selected_parent: Option<&'a str>,
    filters: Filters<'a>,
}

struct Filters<'a> {
    archived: bool,
    internal: bool,
    hidden: bool,
    scoped: bool,
    hide_disabled: bool,
    agents: HashSet<&'a str>,
    sources: HashSet<ThreadSource>,
    disabled: HashSet<&'a str>,
}

#[derive(Default)]
struct ProjectStats<'a> {
    running: Vec<&'a str>,
    total: usize,
    loaded: usize,
    has_next: bool,
    unfetched: bool,
    pending: bool,
    failed: bool,
}

#[derive(Default)]
struct Groups<'a> {
    roots: HashMap<String, Threads<'a>>,
    children: Children<'a>,
    attention: Threads<'a>,
    pins: Threads<'a>,
    archived: Threads<'a>,
    workspaces: Vec<Group<'a>>,
    older: Vec<Group<'a>>,
    missing: Vec<Group<'a>>,
    quick: Threads<'a>,
    unknown: Threads<'a>,
    busy_children: HashMap<String, Vec<String>>,
    expiry: Option<i64>,
}

pub(crate) fn build_sidebar(app: &Conversation, now: i64) -> Built {
    let mut catalog = Catalog::new(app);
    let mut groups = catalog.partition();
    catalog.group_projects(&mut groups, now);
    let (rows, peers) = catalog.rows(&groups);
    Built {
        rows,
        expiry: groups.expiry,
        peers,
        busy_children: groups.busy_children,
    }
}

impl<'a> Filters<'a> {
    fn new(app: &'a Conversation) -> Self {
        let prefs = &app.product.prefs;
        let archived = prefs["filters"]["showArchived"] == true;
        let internal = prefs["filters"]["showInternal"] == true;
        let hidden = prefs["filters"]["showHidden"] == true;
        let scoped = prefs["sidebarScope"] == "arco";
        let hide_disabled = prefs["hideDisabledAgentHistory"] != false;
        let agents: HashSet<_> = prefs["filters"]["agentIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let sources: HashSet<ThreadSource> = prefs["filters"]["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| serde_json::from_value(value.clone()).ok())
            .collect();
        let disabled = app.product.disabled_agents();
        Self {
            archived,
            internal,
            hidden,
            scoped,
            hide_disabled,
            agents,
            sources,
            disabled,
        }
    }
    fn accepts(&self, thread: &ThreadSummary) -> bool {
        let Self {
            scoped,
            internal,
            ref agents,
            ref sources,
            hide_disabled,
            ref disabled,
            ..
        } = *self;
        (!scoped || thread.source == ThreadSource::Arco)
            && (agents.is_empty() || agents.contains(thread.agent_id.as_str()))
            && (sources.is_empty() || sources.contains(&thread.source))
            && (!thread.internal || internal || sources.contains(&ThreadSource::Exec))
            && (!stub(thread) || internal)
            && (!hide_disabled
                || !disabled.contains(thread.agent_id.as_str())
                || agents.contains(thread.agent_id.as_str()))
    }
    fn filtered(&self) -> bool {
        self.scoped || !self.agents.is_empty() || !self.sources.is_empty()
    }
}

impl<'a> Catalog<'a> {
    fn new(app: &'a Conversation) -> Self {
        let filters = Filters::new(app);
        let mut parents: HashMap<String, (String, String)> = HashMap::new();
        for (main, key, label) in app.grouped_projects() {
            parents.insert(key.to_owned(), (main.to_owned(), label.to_owned()));
        }
        let stats = project_stats(app, &parents, filters.internal);
        let home = app
            .product
            .host
            .app_info
            .as_ref()
            .map(|info| path_key(&info.home_dir))
            .unwrap_or_default();
        let data = app
            .product
            .host
            .app_info
            .as_ref()
            .map(|info| path_key(&info.data_dir))
            .unwrap_or_default();
        let selected = app.product.thread.as_ref().or_else(|| {
            app.product
                .catalogue
                .ids
                .get(&app.selected)
                .and_then(|&index| app.catalog.get(index))
        });
        let selected_path = path_key(
            selected
                .and_then(|thread| thread.cwd.as_deref())
                .unwrap_or(""),
        );
        let selected_path = parents
            .get(&selected_path)
            .map(|(main, _)| main.clone())
            .unwrap_or(selected_path);
        let selected_parent = selected
            .and_then(|thread| thread.parent.as_ref())
            .map(|parent| parent.thread_id.as_str());
        Self {
            app,
            filters,
            parents,
            stats,
            home,
            data,
            selected_parent,
            selected_path,
        }
    }
    fn quick(&self, key: &str) -> bool {
        let app = self.app;
        !app.project_by_key(key)
            .is_some_and(|project| project.pinned || project.hidden || project.added)
            && quick(key, &self.home, &self.data)
    }
    fn visible(&self, key: &str) -> bool {
        let app = self.app;
        self.filters.hidden
            || !app
                .project_by_key(key)
                .is_some_and(|project| project.hidden)
    }

    fn partition(&mut self) -> Groups<'a> {
        let app = self.app;
        let parents = &self.parents;
        let mut groups = Groups::default();
        let mut seen = HashSet::new();
        // A project can have thousands of sessions with the same raw directory.
        let mut directories = HashMap::new();
        for thread in &app.catalog {
            let raw = thread.cwd.as_deref().unwrap_or("");
            let key = directories
                .entry(raw)
                .or_insert_with(|| {
                    let path = path_key(raw);
                    parents.get(&path).map_or(path, |(main, _)| main.clone())
                })
                .as_str();
            // Project totals count native sessions, even when several share one logical row.
            // The default count excludes archived, internal and child sessions.
            if (self.filters.internal
                || thread.parent.is_none() && !thread.internal && !thread.archived)
                && let Some(stats) = self.stats.get_mut(key)
            {
                stats.loaded += 1;
            }
            if let Some(group) = app.product.continuity.logical.by_id.get(&thread.id) {
                if thread.id != group.active
                    && app.product.catalogue.ids.contains_key(&group.active)
                {
                    continue;
                }
                if !seen.insert(&group.root) {
                    continue;
                }
            }
            // Aggregate at catalogue rebuild time, before child and page
            // folding. Keep running independent of a higher-priority alert.
            if thread.status == ThreadStatus::Running
                && !thread.archived
                && self.filters.accepts(thread)
            {
                if let Some(stats) = self.stats.get_mut(key) {
                    stats.running.push(&thread.id);
                }
                for above in ancestors(app, thread) {
                    groups
                        .busy_children
                        .entry(above.to_owned())
                        .or_default()
                        .push(thread.id.clone());
                }
            }
            if let Some(parent) = &thread.parent {
                groups
                    .children
                    .entry(&parent.thread_id)
                    .or_default()
                    .push(thread);
                continue;
            }
            collect_thread(&mut groups, &self.filters, app, thread, key);
        }
        for list in groups.children.values_mut() {
            list.sort_by(|a, b| {
                b.updated_at
                    .cmp(&a.updated_at)
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        groups.attention.sort_by(|a, b| {
            attention_order(a)
                .cmp(&attention_order(b))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        groups.pins.sort_by(recent);
        groups.archived.sort_by(recent);
        groups
    }

    fn group_projects(&self, groups: &mut Groups<'a>, now: i64) {
        let app = self.app;
        let prefs = &app.product.prefs;
        let selected_parent = self.selected_parent;
        let days = activity_days(prefs);
        let cutoff = (days > 0).then(|| now.saturating_sub(days * DAY));
        for project in &app.product.catalogue.projects {
            let key = path_key(&project.path);
            if !self.visible(&key) || self.quick(&key) || self.parents.contains_key(&key) {
                continue;
            }
            let list = groups.roots.remove(&key).unwrap_or_default();
            let group = self.project_group(project, &key, list);
            self.place_project(
                groups,
                group,
                (now, days, cutoff),
                project.pinned || project.thread_count == 0 && !self.filters.scoped,
            );
        }
        for (key, list) in std::mem::take(&mut groups.roots) {
            if self.quick(&key) {
                groups.quick.extend(list);
            } else if app.project_by_key(&key).is_none() {
                groups.unknown.extend(list);
            }
        }
        order_page(
            &mut groups.quick,
            app.product.sidebar.expanded.contains(QUICK),
            &app.selected,
            selected_parent,
        );
        order_page(
            &mut groups.unknown,
            app.product.sidebar.expanded.contains("\0other"),
            &app.selected,
            selected_parent,
        );
        groups.workspaces.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.latest.cmp(&a.latest))
                .then_with(|| a.path.cmp(&b.path))
        });
        groups
            .older
            .sort_by(|a, b| b.latest.cmp(&a.latest).then_with(|| a.path.cmp(&b.path)));
        groups
            .missing
            .sort_by(|a, b| b.latest.cmp(&a.latest).then_with(|| a.path.cmp(&b.path)));
    }

    fn project_group(
        &self,
        project: &arco_proto::Project,
        key: &str,
        mut list: Threads<'a>,
    ) -> Group<'a> {
        let app = self.app;
        let prefs = &app.product.prefs;
        let selected_parent = self.selected_parent;
        let internal = self.filters.internal;
        order_page(
            &mut list,
            internal || app.product.sidebar.expanded.contains(&project.path),
            &app.selected,
            selected_parent,
        );
        let latest = list
            .iter()
            .map(|thread| thread.updated_at)
            .max()
            .or(if project.thread_count == 0 {
                project.last_activity_at
            } else {
                project.last_root_activity_at
            })
            .unwrap_or(0);
        let selected = key == self.selected_path && !app.selected.is_empty();
        let state = list.iter().filter_map(|thread| mark(thread, prefs)).min();
        let stats = &self.stats[key];
        let count = if stats.unfetched && !self.filters.filtered() {
            stats.total.saturating_sub(stats.loaded)
        } else {
            0
        };
        let page =
            (count > 0 || stats.pending || stats.failed || stats.has_next).then_some(PageInfo {
                count,
                pending: stats.pending,
                failed: stats.failed,
            });
        Group {
            path: project.path.clone(),
            name: project.name.clone(),
            pinned: project.pinned,
            exists: project.exists,
            selected,
            latest,
            page,
            state,
            running: stats.running.clone(),
            list,
        }
    }

    fn place_project(
        &self,
        groups: &mut Groups<'a>,
        group: Group<'a>,
        (now, days, cutoff): (i64, i64, Option<i64>),
        manual: bool,
    ) {
        let selected = group.selected;
        let busy = !group.running.is_empty() || group.state.is_some();
        let latest = group.latest;
        if group.list.is_empty() && !manual && !busy && !selected && group.page.is_none() {
            return;
        }
        if group.pinned || busy || selected {
            groups.workspaces.push(group);
        } else if !group.exists || temporary(&group.path) && !arco_worktree(&group.path, &self.data)
        {
            groups.missing.push(group);
        } else if manual || cutoff.is_none_or(|cutoff| latest == 0 || latest >= cutoff) {
            if days > 0 && latest > 0 {
                let expires = latest.saturating_add(days * DAY).saturating_add(60_000);
                if expires > now {
                    groups.expiry =
                        Some(groups.expiry.map_or(expires, |old: i64| old.min(expires)));
                }
            }
            groups.workspaces.push(group);
        } else {
            groups.older.push(group);
        }
    }
}

/// The sessions above a child session, its parent first.
fn ancestors<'a>(
    app: &'a Conversation,
    thread: &'a ThreadSummary,
) -> impl Iterator<Item = &'a str> {
    let parent = |thread: &'a ThreadSummary| thread.parent.as_ref().map(|p| p.thread_id.as_str());
    std::iter::successors(parent(thread), move |id| {
        let at = *app.product.catalogue.ids.get(*id)?;
        parent(app.catalog.get(at)?)
    })
    // A damaged link can make a loop.
    .take(8)
}

fn project_stats<'a>(
    app: &Conversation,
    parents: &Parents,
    internal: bool,
) -> HashMap<String, ProjectStats<'a>> {
    let mut stats = HashMap::<String, ProjectStats>::new();
    for project in &app.product.catalogue.projects {
        let key = path_key(&project.path);
        let key = parents
            .get(&key)
            .map(|(main, _)| main.clone())
            .unwrap_or(key);
        let entry = stats.entry(key).or_default();
        entry.total += if internal {
            project.thread_count
        } else {
            project.root_thread_count
        } as usize;
        let page = app
            .product
            .catalogue
            .pages
            .get(&Scope::Project(project.path.clone()));
        entry.has_next |= page.is_some_and(|p| p.cursor.is_some());
        entry.pending |= page.is_some_and(|p| p.pending());
        entry.failed |= page.is_some_and(|p| p.failed());
        entry.unfetched |= page.is_none_or(|p| !p.exhausted());
    }
    stats
}

fn collect_thread<'a>(
    groups: &mut Groups<'a>,
    filters: &Filters<'_>,
    app: &Conversation,
    thread: &'a ThreadSummary,
    key: &str,
) {
    let prefs = &app.product.prefs;
    let archived = filters.archived;
    let internal = filters.internal;
    let busy = matches!(
        thread.status,
        ThreadStatus::Running | ThreadStatus::AwaitingInput
    );
    let active = (needs_attention(thread) || prefs["unreadCompleted"][&thread.id] == true)
        && !stub(thread)
        && (busy || archived || !thread.archived)
        && (thread.live || !thread.internal || internal);
    if active {
        groups.attention.push(thread);
    }
    if !filters.accepts(thread)
        || (!filters.hidden && app.project_by_key(key).is_some_and(|p| p.hidden))
    {
        return;
    }
    if thread.archived && !archived {
        groups.archived.push(thread);
        return;
    }
    if thread.pinned && !thread.archived && !active {
        groups.pins.push(thread);
    }
    if let Some(list) = groups.roots.get_mut(key) {
        list.push(thread);
    } else {
        groups.roots.insert(key.to_owned(), vec![thread]);
    }
}
