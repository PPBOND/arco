use super::*;
#[path = "assembly/rows.rs"]
mod rows;
type Parents = HashMap<String, (String, String)>;
type Threads<'a> = Vec<&'a ThreadSummary>;
type Children<'a> = HashMap<&'a str, Threads<'a>>;

fn project_key(parents: &Parents, path: &str) -> String {
    let key = path_key(path);
    parents.get(&key).map_or(key, |(main, _)| main.clone())
}

struct Catalog<'a> {
    app: &'a Conversation,
    parents: Parents,
    home: String,
    data: String,
    stats: HashMap<String, ProjectStats<'a>>,
    /// The open sessions, each with the project that unfolds for it.
    selected: Vec<(&'a str, String)>,
    selected_parents: Vec<&'a str>,
    /// The first session of each open conversation.
    open: Vec<&'a str>,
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
    waiting: Threads<'a>,
    finished: Threads<'a>,
    pins: Threads<'a>,
    /// The conversations with a row above the projects. They have none below.
    above: HashSet<&'a str>,
    archived: Threads<'a>,
    workspaces: Vec<Group<'a>>,
    older: Vec<Group<'a>>,
    missing: Vec<Group<'a>>,
    quick: Threads<'a>,
    unknown: Threads<'a>,
    busy_children: HashMap<String, Vec<String>>,
    expiry: Option<i64>,
}

impl Conversation {
    pub(crate) fn sidebar_target(&self) -> &str {
        if self.child.id.is_empty() {
            &self.selected
        } else {
            &self.child.id
        }
    }

    pub(crate) fn locate_session(&mut self, id: &str) {
        if id.is_empty() {
            return;
        }
        if self.product.prefs["sidebarCollapsed"] == true {
            self.pref("sidebarCollapsed", false.into());
        }
        self.product.sidebar.reveal = Some(id.to_owned());
        self.product.sidebar.dirty = true;
    }

    // A card can open before the child or its ancestors arrive in the catalogue.
    pub(crate) fn prepare_session_location(&mut self) {
        let Some(id) = self.product.sidebar.reveal.as_deref() else {
            return;
        };
        if self.sidebar_target() != id && !self.has_open(id) {
            self.product.sidebar.reveal = None;
            return;
        }
        let routes = &self.product.continuity.logical;
        let dest = routes.active(id);
        let ids = &self.product.catalogue.ids;
        let Some(thread) = ids
            .get(dest)
            .or_else(|| ids.get(id))
            .and_then(|i| self.catalog.get(*i))
        else {
            return;
        };
        let mut root = thread;
        let mut parents = Vec::new();
        for (parent, summary) in ancestors(self, thread) {
            parents.push(parent.to_owned());
            if let Some(summary) = summary {
                root = summary;
            }
        }
        let key = path_key(root.cwd.as_deref().unwrap_or(""));
        let project = self
            .grouped_projects()
            .find(|(_, member, _)| *member == key)
            .map(|(main, _, _)| main)
            .unwrap_or(&key);
        let path = self.project_by_key(project).map(|p| p.path.clone());
        let section = if root.archived {
            Some("archived".to_owned())
        } else if root.internal {
            path.as_ref().map(|p| format!("auto:{p}"))
        } else if path.is_none() {
            Some("missing".to_owned())
        } else {
            None
        };
        self.product.sidebar.lifted.remove(routes.root(id));
        self.product.sidebar.children_open.extend(parents);
        if let Some(path) = path {
            let open = &self.product.prefs["projectExpanded"];
            if open[&path]
                .as_bool()
                .or_else(|| open[path_key(&path)].as_bool())
                == Some(false)
            {
                let mut map = open.as_object().cloned().unwrap_or_default();
                map.insert(path, true.into());
                self.pref("projectExpanded", Value::Object(map));
            }
        }
        if let Some(section) = section
            && self.product.prefs["sidebarGroupsOpen"][&section] != true
        {
            let mut map = self.product.prefs["sidebarGroupsOpen"]
                .as_object()
                .cloned()
                .unwrap_or_default();
            map.insert(section, true.into());
            self.pref("sidebarGroupsOpen", Value::Object(map));
        }
    }
}

pub(crate) fn build_sidebar(app: &Conversation, now: i64) -> Built {
    let mut catalog = Catalog::new(app);
    let mut groups = catalog.partition();
    catalog.group_projects(&mut groups, now);
    let (rows, peers) = catalog.rows(&groups);
    let routes = &app.product.continuity.logical;
    let lifted = [
        (&groups.waiting, part::WAITING),
        (&groups.finished, part::FINISHED),
    ];
    let lifted = lifted.into_iter().flat_map(|(list, part)| {
        let ids = list.iter().map(|thread| routes.root(&thread.id));
        ids.map(move |id| (id.to_owned(), part))
    });
    let lifted = lifted.collect();
    Built {
        rows,
        expiry: groups.expiry,
        peers,
        busy_children: groups.busy_children,
        lifted,
    }
}

/// What works has a row, whatever is filtered, archived or hidden: the user has to see it and to be
/// able to stop it.
fn works(thread: &ThreadSummary) -> bool {
    thread.status == ThreadStatus::Running && (!thread.internal || thread.live)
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
        works(thread)
            || (!scoped || thread.source == ThreadSource::Arco)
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
        let mut selected = Vec::new();
        let mut selected_parents = Vec::new();
        let mut open = Vec::new();
        let preview = (!app.child.id.is_empty()).then_some((app.child.id.as_str(), None));
        for (session, thread) in app.open_sessions().chain(preview) {
            let listed = app.product.catalogue.ids.get(session);
            let thread = thread.or_else(|| app.catalog.get(*listed?));
            let mut root = thread;
            if let Some(thread) = thread {
                for (id, parent) in ancestors(app, thread) {
                    selected_parents.push(id);
                    root = parent.or(root);
                }
            }
            let path = root.and_then(|t| t.cwd.as_deref()).unwrap_or("");
            selected.push((session, project_key(&parents, path)));
            open.push(app.product.continuity.logical.root(session));
        }
        Self {
            open,
            app,
            filters,
            parents,
            stats,
            home,
            data,
            selected,
            selected_parents,
        }
    }
    fn quick(&self, key: &str) -> bool {
        let app = self.app;
        !app.project_by_key(key)
            .is_some_and(|project| project.pinned || project.hidden || project.added)
            && quick(key, &self.home, &self.data)
    }
    /// The part above the projects for a conversation that needs the user. `works` says that a
    /// session below it runs, so it is not done yet.
    fn needs_user(&self, thread: &ThreadSummary, works: bool) -> Option<u8> {
        let Filters {
            archived, internal, ..
        } = self.filters;
        // Whoever asks gets an answer: Codex counts its own sub-agents as internal.
        let asks = thread.status == ThreadStatus::AwaitingInput;
        let put_away = thread.archived && !archived || thread.internal && !internal && !thread.live;
        if stub(thread) || put_away && !asks {
            return None;
        }
        let prefs = &self.app.product.prefs;
        let unread = prefs["unreadCompleted"][&thread.id] == true;
        match mark(thread, prefs)? {
            // An answer has to come from the user, whoever started the session.
            Mark::Input => Some(part::WAITING),
            Mark::Error if crate::child::tells_user(thread) => Some(part::WAITING),
            // The parent can have gone on with a child whose reply to the user is still unread.
            Mark::Error | Mark::Unread
                if unread && crate::child::keeps_unread(thread) && !works =>
            {
                Some(part::FINISHED)
            }
            _ => None,
        }
    }
    /// The part above the projects that lists a conversation, if one does. The open one keeps its
    /// place, so that no row moves under the pointer. It leaves once it works again or is archived.
    fn part_above(&self, thread: &ThreadSummary, works: bool) -> Option<u8> {
        let root = self.app.product.continuity.logical.root(&thread.id);
        if !self.open.contains(&root) {
            return self.needs_user(thread, works);
        }
        let works = mark(thread, &self.app.product.prefs) == Some(Mark::Running);
        let put_away = thread.archived && !self.filters.archived;
        let opened_in = self.app.product.sidebar.lifted.get(root).copied();
        opened_in.filter(|_| !works && !put_away)
    }
    /// What a conversation belongs to, for a row that does not stand there.
    fn home(&self, thread: &ThreadSummary) -> Option<String> {
        let app = self.app;
        if let Some(parent) = &thread.parent {
            let at = *app.product.catalogue.ids.get(&parent.thread_id)?;
            return Some(app.title_owner(app.catalog.get(at)?).title.clone());
        }
        let cwd = thread.cwd.as_deref().unwrap_or("");
        let key = path_key(cwd);
        let main = self.parents.get(&key).map(|(main, _)| main.as_str());
        if self.quick(main.unwrap_or(&key)) {
            return Some(assets::text(&app.product.prefs, "sidebar.quickChats"));
        }
        let name = app.folder_name(main.unwrap_or(cwd));
        (!name.is_empty()).then(|| name.to_owned())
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
        let children_open = &app.product.sidebar.children_open;
        let mut groups = Groups::default();
        let mut notable = Vec::new();
        let mut seen = HashSet::new();
        // A project can have thousands of sessions with the same raw directory.
        let mut directories = HashMap::new();
        for thread in &app.catalog {
            let raw = thread.cwd.as_deref().unwrap_or("");
            let key = directories
                .entry(raw)
                .or_insert_with(|| project_key(parents, raw))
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
            if thread.status == ThreadStatus::Running && thread.after_answer.is_none() {
                let mut root = thread;
                for (above, parent) in ancestors(app, thread) {
                    root = parent.unwrap_or(root);
                    let busy = groups.busy_children.entry(above.to_owned());
                    busy.or_default().push(thread.id.clone());
                }
                // A child can have its own worktree, but its row belongs to its parent.
                let owner = (root.cwd != thread.cwd)
                    .then(|| project_key(parents, root.cwd.as_deref().unwrap_or("")));
                // Codex counts its own sub-agents as internal, but not the conversation that has them.
                if self.filters.accepts(root)
                    && let Some(stats) = self.stats.get_mut(owner.as_deref().unwrap_or(key))
                {
                    stats.running.push(&thread.id);
                }
            }
            let root = app.product.continuity.logical.root(&thread.id);
            if self.open.contains(&root) || self.needs_user(thread, false).is_some() {
                notable.push(thread);
            }
            if let Some(parent) = &thread.parent {
                if children_open.contains(&parent.thread_id) {
                    groups
                        .children
                        .entry(&parent.thread_id)
                        .or_default()
                        .push(thread);
                }
                continue;
            }
            collect_thread(&mut groups, &self.filters, app, thread, key);
        }
        for list in groups.children.values_mut() {
            list.sort_by(latest);
        }
        self.lift(&mut groups, notable);
        groups.pins.sort_by(recent);
        groups.archived.sort_by(recent);
        groups
    }

    /// Takes the conversations that stand above the projects out of the lists below.
    fn lift(&mut self, groups: &mut Groups<'a>, notable: Threads<'a>) {
        for thread in notable {
            let works = groups.busy_children.contains_key(&thread.id);
            match self.part_above(thread, works) {
                Some(part::WAITING) => groups.waiting.push(thread),
                Some(_) => groups.finished.push(thread),
                None => continue,
            }
            groups.above.insert(&thread.id);
        }
        // An agent that waits for an answer cannot go on without it.
        let fails = |thread: &ThreadSummary| thread.status != ThreadStatus::AwaitingInput;
        groups
            .waiting
            .sort_by(|a, b| fails(a).cmp(&fails(b)).then_with(|| latest(a, b)));
        groups.finished.sort_by(latest);
        let above = &mut groups.above;
        groups.archived.retain(|t| !above.contains(t.id.as_str()));
        groups.pins.retain(|t| !above.contains(t.id.as_str()));
        above.extend(groups.pins.iter().map(|thread| thread.id.as_str()));
        // The project of such a one has no row to unfold for.
        self.selected
            .retain(|(session, _)| !above.contains(session));
    }

    fn group_projects(&self, groups: &mut Groups<'a>, now: i64) {
        let app = self.app;
        let prefs = &app.product.prefs;
        let days = activity_days(prefs);
        let cutoff = (days > 0).then(|| now.saturating_sub(days * DAY));
        for project in &app.product.catalogue.projects {
            let key = path_key(&project.path);
            if self.quick(&key) || self.parents.contains_key(&key) {
                continue;
            }
            let list = groups.roots.remove(&key).unwrap_or_default();
            // A hidden project shows while something works in it.
            if !self.visible(&key) && list.is_empty() {
                continue;
            }
            let group = self.project_group(project, &key, list, groups);
            self.place_project(
                groups,
                group,
                (now, days, cutoff),
                project.pinned || project.thread_count == 0 && !self.filters.scoped,
            );
        }
        for (key, mut list) in std::mem::take(&mut groups.roots) {
            list.retain(|thread| !groups.above.contains(thread.id.as_str()));
            if self.quick(&key) {
                groups.quick.extend(list);
            } else if app.project_by_key(&key).is_none() {
                groups.unknown.extend(list);
            }
        }
        let expanded = &app.product.sidebar.expanded;
        let busy = &groups.busy_children;
        order_page(&mut groups.quick, expanded.contains(QUICK), |thread| {
            self.always_listed(thread, busy)
        });
        order_page(&mut groups.unknown, expanded.contains("\0other"), |t| {
            self.always_listed(t, busy)
        });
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

    /// Whether a child is archived and so has no row below its parent. The list of all children
    /// still has it.
    fn put_away(&self, child: &ThreadSummary) -> bool {
        child.archived && !self.filters.archived && !works(child) && !self.app.has_open(&child.id)
    }

    /// Whether a short list shows a conversation however old it is: it works, or it is open.
    fn always_listed(
        &self,
        thread: &ThreadSummary,
        busy_children: &HashMap<String, Vec<String>>,
    ) -> bool {
        thread.status == ThreadStatus::Running
            || busy_children.contains_key(&thread.id)
            || self.app.has_open(&thread.id)
            || self.selected_parents.contains(&thread.id.as_str())
    }

    fn project_group(
        &self,
        project: &arco_proto::Project,
        key: &str,
        mut list: Threads<'a>,
        groups: &Groups<'a>,
    ) -> Group<'a> {
        let app = self.app;
        let prefs = &app.product.prefs;
        let internal = self.filters.internal;
        // A row above the projects changes neither the place of its project nor the count.
        let count = list.len();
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
        let selected = self.selected.iter().any(|(_, path)| path == key);
        let stats = &self.stats[key];
        let busy =
            !stats.running.is_empty() || list.iter().any(|thread| mark(thread, prefs).is_some());
        list.retain(|thread| !groups.above.contains(thread.id.as_str()));
        order_page(
            &mut list,
            internal || app.product.sidebar.expanded.contains(&project.path),
            |thread| self.always_listed(thread, &groups.busy_children),
        );
        let state = list.iter().filter_map(|thread| mark(thread, prefs)).min();
        let unfetched = if stats.unfetched && !self.filters.filtered() {
            stats.total.saturating_sub(stats.loaded)
        } else {
            0
        };
        let page = (unfetched > 0 || stats.pending || stats.failed || stats.has_next).then_some(
            PageInfo {
                count: unfetched,
                pending: stats.pending,
                failed: stats.failed,
            },
        );
        Group {
            path: project.path.clone(),
            name: project.name.clone(),
            pinned: project.pinned,
            exists: project.exists,
            selected,
            latest,
            page,
            busy,
            running: stats.running.clone(),
            count,
            list,
            state,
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
        let busy = group.busy;
        let latest = group.latest;
        if group.count == 0 && !manual && !busy && !selected && group.page.is_none() {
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

/// The sessions above a child, including the last link even if its summary has not arrived.
fn ancestors<'a>(
    app: &'a Conversation,
    thread: &'a ThreadSummary,
) -> impl Iterator<Item = (&'a str, Option<&'a ThreadSummary>)> {
    let ids = &app.product.catalogue.ids;
    let mut next = thread.parent.as_ref();
    std::iter::from_fn(move || {
        let id = next?.thread_id.as_str();
        let parent = ids.get(id).and_then(|&at| app.catalog.get(at));
        next = parent.and_then(|t| t.parent.as_ref());
        Some((id, parent))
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
        let key = project_key(parents, &project.path);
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
    let hidden = !filters.hidden && app.project_by_key(key).is_some_and(|p| p.hidden);
    if !filters.accepts(thread) || hidden && !works(thread) {
        return;
    }
    if thread.archived && !filters.archived && !works(thread) {
        groups.archived.push(thread);
        return;
    }
    if thread.pinned && !thread.archived {
        groups.pins.push(thread);
    }
    if let Some(list) = groups.roots.get_mut(key) {
        list.push(thread);
    } else {
        groups.roots.insert(key.to_owned(), vec![thread]);
    }
}
