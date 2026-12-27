use super::{PageInfo, Row, path_key};
use crate::{Conversation, assets, catalogue::Scope};
use arco_proto::{ThreadSource, ThreadStatus, ThreadSummary};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

const QUICK: &str = "\0quick";
const ARCHIVED: &str = "\0archived";
const FINISHED: &str = "\0finished";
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
    b.pinned.cmp(&a.pinned).then_with(|| latest(a, b))
}
fn latest(a: &&ThreadSummary, b: &&ThreadSummary) -> std::cmp::Ordering {
    let time = b.updated_at.cmp(&a.updated_at);
    time.then_with(|| a.id.cmp(&b.id))
}
// A collapsed page only consumes its first five rows, and those that `always` have a place.
fn order_page(
    list: &mut [&ThreadSummary],
    expanded: bool,
    always: impl Fn(&ThreadSummary) -> bool,
) {
    if list.is_sorted_by(|a, b| recent(a, b).is_le()) {
        return;
    }
    if !expanded && list.len() > PAGE {
        list.select_nth_unstable_by(PAGE, recent);
        if !list[PAGE..].iter().any(|thread| always(thread)) {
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
        && a.after_answer.is_some() == b.after_answer.is_some()
        && a.live == b.live
        && a.child_count == b.child_count
        // A lifted child's context includes its parent's title.
        && (a.child_count == 0 || a.title == b.title)
        && a.source == b.source
        && a.agent_id == b.agent_id
        && a.parent == b.parent
        && a.cwd == b.cwd
        && stub(a) == stub(b)
        && a.unseen_failure_id.is_some() == b.unseen_failure_id.is_some()
        && (a.unseen_failure_id.is_none()
            || crate::child::tells_user(a) == crate::child::tells_user(b))
}
/// The parts of the sidebar. A conversation has its row in one of them. Those that need the user
/// stand above the projects, and all others in their project, also while they work.
pub(crate) mod part {
    /// It waits for an answer, or failed while nobody looked.
    pub const WAITING: u8 = 0;
    pub const PINNED: u8 = 1;
    pub const PROJECT: u8 = 2;
    pub const QUICK: u8 = 3;
    pub const ARCHIVED: u8 = 4;
    /// It finished while nobody looked.
    pub const FINISHED: u8 = 5;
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
        ThreadStatus::Running if thread.after_answer.is_none() => Some(Mark::Running),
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
    /// Those that no row stands for, because the project is folded.
    pub unlisted: Vec<String>,
}

/// The sidebar's rows, and what drawing and updating them needs to know.
pub(crate) struct Built {
    pub rows: Vec<Row>,
    pub expiry: Option<i64>,
    pub peers: HashSet<usize>,
    /// Running child sessions by each session above them, which stands for them while folded.
    pub busy_children: HashMap<String, Vec<String>>,
    /// The part of each conversation that needs the user, by its first session.
    pub lifted: HashMap<String, u8>,
}

struct Group<'a> {
    path: String,
    name: String,
    pinned: bool,
    exists: bool,
    selected: bool,
    latest: i64,
    page: Option<PageInfo>,
    /// Something in it works or needs the user.
    busy: bool,
    running: Vec<&'a str>,
    /// All its conversations, also those with a row above the projects.
    count: usize,
    list: Vec<&'a ThreadSummary>,
    /// What a folded project shows of the list.
    state: Option<Mark>,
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
