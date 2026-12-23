use super::{PageInfo, Row, path_key};
use crate::{
    Conversation, assets,
    catalogue::{Scope, needs_attention},
};
use arco_proto::{ThreadSource, ThreadStatus, ThreadSummary};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

const QUICK: &str = "\0quick";
const ARCHIVED: &str = "\0archived";
const PAGE: usize = 5;
const DAY: i64 = 86_400_000;

/// A worktree `workspace.createWorktree` made: `<data dir>/worktrees/<id>/<repository>`. It is a
/// checkout of a real project, grouped under that project, never a scratch folder.
pub(crate) fn arco_worktree(path: &str, data: &str) -> bool {
    let key = path_key(path);
    let parts: Vec<_> = key.split('/').collect();
    let data = path_key(data);
    let inside_data = !data.is_empty() && key.starts_with(&(data + "/worktrees/"));
    inside_data
        || parts
            .windows(2)
            .any(|pair| matches!(pair, [".arco", "worktrees"]))
}
pub(crate) fn temporary(path: &str) -> bool {
    let key = path_key(path);
    let parts: Vec<_> = key.split('/').collect();
    let name = parts.last().copied().unwrap_or("");
    name.starts_with("tmp.")
        || name.starts_with("scratch-")
        || name.starts_with("temp-")
        || parts.iter().enumerate().any(|(index, part)| match *part {
            ".orchestra" | "temp" => true,
            ".arco" => parts.get(index + 1) != Some(&"worktrees"),
            _ => false,
        })
        || key.starts_with("/tmp/")
        || key == "/tmp"
        || key.starts_with("/private/tmp/")
        || key.starts_with("/var/folders/")
}
pub(crate) fn quick(path: &str, home: &str, data: &str) -> bool {
    let key = path_key(path);
    if key.is_empty() || !home.is_empty() && key == home {
        return true;
    }
    let scratch = format!("{data}/scratch");
    if !data.is_empty() && (key == scratch || key.starts_with(&(scratch + "/"))) {
        return true;
    }
    let parts: Vec<_> = key.split('/').collect();
    parts.windows(2).any(|pair| {
        matches!(
            (pair[0], pair[1]),
            (".arco", "scratch") | (".codex", "worktrees")
        )
    }) || key.contains("claude-data/") && parts.contains(&"scratch-workspaces")
        || parts.windows(3).any(|part| {
            part[0] == "documents"
                && part[1] == "codex"
                && part[2].len() == 10
                && part[2].bytes().enumerate().all(|(i, b)| {
                    if i == 4 || i == 7 {
                        b == b'-'
                    } else {
                        b.is_ascii_digit()
                    }
                })
        })
}
pub(crate) fn worktree_candidates(
    projects: &[arco_proto::Project],
    info: Option<&arco_proto::rpc::AppInfo>,
) -> Vec<String> {
    let explicit: HashSet<_> = projects
        .iter()
        .filter(|project| project.pinned || project.hidden || project.added)
        .map(|project| path_key(&project.path))
        .collect();
    let home = info
        .map(|info| path_key(&info.home_dir))
        .unwrap_or_default();
    let data = info
        .map(|info| path_key(&info.data_dir))
        .unwrap_or_default();
    projects
        .iter()
        .filter(|project| project.exists && !project.hidden)
        .filter(|project| {
            let key = path_key(&project.path);
            explicit.contains(&key) || !quick(&key, &home, &data)
        })
        .take(24)
        .map(|project| project.path.clone())
        .collect()
}
fn recent(a: &&ThreadSummary, b: &&ThreadSummary) -> std::cmp::Ordering {
    b.pinned
        .cmp(&a.pinned)
        .then_with(|| b.updated_at.cmp(&a.updated_at))
        .then_with(|| a.id.cmp(&b.id))
}
// A collapsed page only consumes its first five rows. Include a selected
// root (or the parent of a selected child) even when it is much older.
fn order_page(list: &mut [&ThreadSummary], expanded: bool, selected: &str, parent: Option<&str>) {
    if list.is_sorted_by(|a, b| recent(a, b).is_le()) {
        return;
    }
    if !expanded && list.len() > PAGE {
        list.select_nth_unstable_by(PAGE, recent);
        if !list[PAGE..]
            .iter()
            .any(|t| t.id == selected || Some(t.id.as_str()) == parent)
        {
            list[..PAGE].sort_unstable_by(recent);
            return;
        }
    }
    list.sort_unstable_by(recent);
}

// These fields determine row membership, order, project badges and child paging.
pub(crate) fn same_placement(a: &ThreadSummary, b: &ThreadSummary) -> bool {
    a.updated_at == b.updated_at
        && a.status == b.status
        && a.pinned == b.pinned
        && a.archived == b.archived
        && a.internal == b.internal
        && a.live == b.live
        && a.child_count == b.child_count
        && a.source == b.source
        && a.agent_id == b.agent_id
        && a.parent == b.parent
        && a.cwd == b.cwd
        && stub(a) == stub(b)
        && a.unseen_failure_id.is_some() == b.unseen_failure_id.is_some()
}
fn attention_order(thread: &ThreadSummary) -> u8 {
    match thread.status {
        ThreadStatus::AwaitingInput => 0,
        ThreadStatus::Error => 1,
        ThreadStatus::Running => 2,
        _ => 9,
    }
}
/// The state a sidebar row marks, most urgent first; a collapsed project shows its most urgent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Mark {
    Input,
    Error,
    Running,
    Unread,
}
pub(crate) fn mark(thread: &ThreadSummary, prefs: &Value) -> Option<Mark> {
    match thread.status {
        ThreadStatus::AwaitingInput => Some(Mark::Input),
        ThreadStatus::Error if thread.unseen_failure_id.is_some() => Some(Mark::Error),
        ThreadStatus::Running => Some(Mark::Running),
        _ => (prefs["unreadCompleted"][&thread.id] == true).then_some(Mark::Unread),
    }
}
pub(crate) fn stub(thread: &ThreadSummary) -> bool {
    thread
        .origin
        .as_deref()
        .is_some_and(|origin| origin.starts_with("Codex desktop catalog ("))
}

/// The conversations that run in a project.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Running {
    pub any: bool,
    /// Those that no row below the project stands for: it is folded, or lists only its newest.
    pub unlisted: Vec<String>,
}

/// The sidebar's rows, and what drawing and updating them needs to know.
pub(crate) struct Built {
    pub rows: Vec<Row>,
    pub expiry: Option<i64>,
    pub peers: HashSet<usize>,
    /// Running child sessions by each session above them, which stands for them while folded.
    pub busy_children: HashMap<String, Vec<String>>,
}

struct Group<'a> {
    path: String,
    name: String,
    pinned: bool,
    exists: bool,
    selected: bool,
    latest: i64,
    page: Option<PageInfo>,
    state: Option<Mark>,
    running: Vec<&'a str>,
    list: Vec<&'a ThreadSummary>,
}

fn push_thread(
    out: &mut Vec<Row>,
    thread: &ThreadSummary,
    slot: u8,
    children: &HashMap<&str, Vec<&ThreadSummary>>,
    parents: &HashMap<String, (String, String)>,
    project_nested: bool,
    app: &Conversation,
) {
    enum Visit<'a> {
        Thread(&'a ThreadSummary, usize),
        More(&'a str, PageInfo),
    }
    let mut stack = vec![Visit::Thread(thread, 0)];
    let mut seen = HashSet::new();
    while let Some(visit) = stack.pop() {
        match visit {
            Visit::Thread(thread, depth) => {
                if !seen.insert(thread.id.as_str()) {
                    continue;
                }
                push_thread_row(out, thread, depth, slot, parents, project_nested);
                if !app.product.sidebar.children_open.contains(&thread.id) {
                    continue;
                }
                let list = children
                    .get(thread.id.as_str())
                    .map_or(&[][..], Vec::as_slice);
                let scope = Scope::Children(thread.id.clone());
                let page = app.product.catalogue.pages.get(&scope);
                let remaining = (thread.child_count as usize).saturating_sub(list.len());
                let pending = page.is_some_and(|p| p.pending());
                let failed = page.is_some_and(|p| p.failed());
                let show_more = failed
                    || pending && !list.is_empty()
                    || page.is_some_and(|p| p.cursor.is_some())
                    || page.is_none() && remaining > 0;
                if show_more {
                    stack.push(Visit::More(
                        &thread.id,
                        PageInfo {
                            count: remaining,
                            pending,
                            failed,
                        },
                    ));
                }
                if list.is_empty() && !show_more {
                    push_empty_children(out, thread, slot, app, pending);
                }
                for child in list.iter().rev() {
                    stack.push(Visit::Thread(child, depth + 1));
                }
            }
            Visit::More(parent, count) => out.push(Row::Remote(
                Scope::Children(parent.into()),
                count,
                slot,
                project_nested,
            )),
        }
    }
}

fn push_thread_row(
    out: &mut Vec<Row>,
    thread: &ThreadSummary,
    depth: usize,
    slot: u8,
    parents: &HashMap<String, (String, String)>,
    project_nested: bool,
) {
    let context = parents
        .get(&path_key(thread.cwd.as_deref().unwrap_or("")))
        .map(|(_, label)| label.clone());
    out.push(Row::Thread(
        Box::new(thread.clone()),
        depth,
        slot,
        context,
        project_nested,
    ));
}

fn push_empty_children(
    out: &mut Vec<Row>,
    thread: &ThreadSummary,
    slot: u8,
    app: &Conversation,
    loading: bool,
) {
    out.push(Row::Empty(
        format!("children:{}:{slot}", thread.id),
        assets::text(
            &app.product.prefs,
            if loading {
                "common.loading"
            } else {
                "drawer.noChildren"
            },
        ),
        true,
    ));
}
/// The sidebar's activity window in days; `0` keeps every project recent.
pub(crate) fn activity_days(prefs: &Value) -> i64 {
    prefs["sidebarActivityDays"]
        .as_f64()
        .filter(|days| *days >= 0.)
        .unwrap_or(14.)
        .round()
        .min(3650.) as i64
}
fn section_open(prefs: &Value, key: &str, selected: bool) -> bool {
    prefs["sidebarGroupsOpen"][key]
        .as_bool()
        .unwrap_or(selected)
}

#[cfg(test)]
fn build(app: &Conversation, now: i64) -> (Vec<Row>, Option<i64>) {
    let built = build_sidebar(app, now);
    (built.rows, built.expiry)
}

#[path = "sidebar_model/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "sidebar_model/assembly.rs"]
mod assembly;
pub(super) use assembly::build_sidebar;
