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
    stats: HashMap<String, ProjectStats>,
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
struct ProjectStats {
    total: usize,
    loaded: usize,
    has_next: bool,
    unfetched: bool,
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
    expiry: Option<i64>,
}

pub(crate) fn build_sidebar(
    app: &Conversation,
    now: i64,
) -> (Vec<Row>, Option<i64>, HashSet<usize>) {
    let mut catalog = Catalog::new(app);
    let mut groups = catalog.partition();
    catalog.group_projects(&mut groups, now);
    let (rows, peers) = catalog.rows(&groups);
    (rows, groups.expiry, peers)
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
        for (main, key, label) in app.product.worktrees.cache.members() {
            let Some(root) = app.project_by_key(main) else {
                continue;
            };
            if key != main
                && !app
                    .project_by_key(key)
                    .is_some_and(|project| project.pinned || project.hidden != root.hidden)
            {
                parents.insert(key.to_owned(), (main.to_owned(), label.to_owned()));
            }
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
            if let Some(parent) = &thread.parent {
                groups
                    .children
                    .entry(&parent.thread_id)
                    .or_default()
                    .push(thread);
                continue;
            }
            let raw = thread.cwd.as_deref().unwrap_or("");
            let key = directories
                .entry(raw)
                .or_insert_with(|| {
                    let path = path_key(raw);
                    parents.get(&path).map_or(path, |(main, _)| main.clone())
                })
                .as_str();
            if let Some(stats) = self.stats.get_mut(key) {
                stats.loaded += 1;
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
                &key,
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
        let total = self.stats[key].total;
        Group {
            path: project.path.clone(),
            name: project.name.clone(),
            pinned: project.pinned,
            exists: project.exists,
            selected,
            latest,
            total,
            state,
            list,
        }
    }

    fn place_project(
        &self,
        groups: &mut Groups<'a>,
        group: Group<'a>,
        key: &str,
        (now, days, cutoff): (i64, i64, Option<i64>),
        manual: bool,
    ) {
        let selected = group.selected;
        let busy = group.state.is_some();
        let latest = group.latest;
        let stats = &self.stats[key];
        let remote = !self.filters.filtered() && stats.unfetched && group.total > stats.loaded;
        if group.list.is_empty() && !manual && !busy && !selected && !remote {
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

fn project_stats(
    app: &Conversation,
    parents: &Parents,
    internal: bool,
) -> HashMap<String, ProjectStats> {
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
        entry.unfetched |= page.is_none_or(|p| !p.started || p.cursor.is_some());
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
