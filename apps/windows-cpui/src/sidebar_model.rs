use super::{Row, path_key};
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
            .any(|pair| matches!(pair, [".arco" | ".verre" | ".vetro", "worktrees"]))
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
            ".arco" | ".verre" | ".vetro" => parts.get(index + 1) != Some(&"worktrees"),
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
            (".arco" | ".verre" | ".vetro", "scratch") | (".codex", "worktrees")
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

struct Group<'a> {
    path: String,
    name: String,
    pinned: bool,
    exists: bool,
    selected: bool,
    latest: i64,
    total: usize,
    state: Option<Mark>,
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
        More(&'a str, usize),
    }
    let mut stack = vec![Visit::Thread(thread, 0)];
    let mut seen = HashSet::new();
    while let Some(visit) = stack.pop() {
        match visit {
            Visit::Thread(thread, depth) => {
                if !seen.insert(thread.id.as_str()) {
                    continue;
                }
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
                if !app.product.children_open.contains(&thread.id) {
                    continue;
                }
                let list = children
                    .get(thread.id.as_str())
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let scope = Scope::Children(thread.id.clone());
                let page = app.product.pages.get(&scope);
                if page.is_some_and(|page| page.cursor.is_some())
                    || page.is_none() && thread.child_count as usize > list.len()
                {
                    stack.push(Visit::More(
                        &thread.id,
                        (thread.child_count as usize).saturating_sub(list.len()),
                    ));
                }
                if list.is_empty() {
                    out.push(Row::Empty(
                        format!("children:{}:{slot}", thread.id),
                        assets::text(
                            &app.product.prefs,
                            if page.is_some_and(|page| page.pending) {
                                "common.loading"
                            } else {
                                "drawer.noChildren"
                            },
                        ),
                        true,
                    ));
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

pub(super) fn build(app: &Conversation, now: i64) -> (Vec<Row>, Option<i64>) {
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
    let filtering = !agents.is_empty() || !sources.is_empty();
    let disabled = app.product.disabled_agents();
    let base = |thread: &ThreadSummary| {
        (!scoped || thread.source == ThreadSource::Arco)
            && (agents.is_empty() || agents.contains(thread.agent_id.as_str()))
            && (sources.is_empty() || sources.contains(&thread.source))
            && (!thread.internal || internal || sources.contains(&ThreadSource::Exec))
            && (!stub(thread) || internal)
            && (!hide_disabled
                || !disabled.contains(thread.agent_id.as_str())
                || agents.contains(thread.agent_id.as_str()))
    };
    let mut parents: HashMap<String, (String, String)> = HashMap::new();
    for (main, key, label) in app.product.worktrees.members() {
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
    let mut totals: HashMap<String, usize> = HashMap::new();
    let mut members: HashMap<String, Vec<&str>> = HashMap::new();
    for project in &app.product.projects {
        let key = path_key(&project.path);
        let key = parents
            .get(&key)
            .map(|(main, _)| main.clone())
            .unwrap_or(key);
        *totals.entry(key.clone()).or_default() += if internal {
            project.thread_count
        } else {
            project.root_thread_count
        } as usize;
        members.entry(key).or_default().push(&project.path);
    }
    let home = app
        .product
        .app_info
        .as_ref()
        .map(|info| path_key(&info.home_dir))
        .unwrap_or_default();
    let data = app
        .product
        .app_info
        .as_ref()
        .map(|info| path_key(&info.data_dir))
        .unwrap_or_default();
    let is_quick = |key: &str| {
        !app.project_by_key(key)
            .is_some_and(|project| project.pinned || project.hidden || project.added)
            && quick(key, &home, &data)
    };
    let visible = |key: &str| {
        hidden
            || !app
                .project_by_key(key)
                .is_some_and(|project| project.hidden)
    };
    let mut groups: HashMap<String, Vec<&ThreadSummary>> = HashMap::new();
    let mut loaded: HashMap<String, usize> = HashMap::new();
    let mut children: HashMap<&str, Vec<&ThreadSummary>> = HashMap::new();
    let mut attention = Vec::new();
    let mut pins = Vec::new();
    let mut archived_rows = Vec::new();
    let mut seen = HashSet::new();
    for thread in &app.catalog {
        if let Some(group) = app.product.logical.by_id.get(&thread.id) {
            if thread.id != group.active && app.product.catalog_ids.contains_key(&group.active) {
                continue;
            }
            if !seen.insert(&group.root) {
                continue;
            }
        }
        if let Some(parent) = &thread.parent {
            children.entry(&parent.thread_id).or_default().push(thread);
            continue;
        }
        let key = path_key(thread.cwd.as_deref().unwrap_or(""));
        let key = parents
            .get(&key)
            .map(|(main, _)| main.clone())
            .unwrap_or(key);
        *loaded.entry(key.clone()).or_default() += 1;
        let busy = matches!(
            thread.status,
            ThreadStatus::Running | ThreadStatus::AwaitingInput
        );
        let active = (needs_attention(thread) || prefs["unreadCompleted"][&thread.id] == true)
            && !stub(thread)
            && (busy || archived || !thread.archived)
            && (thread.live || !thread.internal || internal);
        if active {
            attention.push(thread);
        }
        if !base(thread) {
            continue;
        }
        if thread.archived && !archived && visible(&key) {
            archived_rows.push(thread);
        }
        if thread.archived && !archived {
            continue;
        }
        if !visible(&key) {
            continue;
        }
        if thread.pinned && !thread.archived && !active {
            pins.push(thread);
        }
        groups.entry(key).or_default().push(thread);
    }
    for list in groups.values_mut() {
        list.sort_by(recent);
    }
    for list in children.values_mut() {
        list.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.id.cmp(&b.id))
        });
    }
    attention.sort_by(|a, b| {
        attention_order(a)
            .cmp(&attention_order(b))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    pins.sort_by(recent);
    archived_rows.sort_by(recent);
    let selected = app.product.thread.as_ref().or_else(|| {
        app.product
            .catalog_ids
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
    let mut workspaces = Vec::new();
    let mut older = Vec::new();
    let mut missing = Vec::new();
    let mut quick_rows = Vec::new();
    let mut unknown = Vec::new();
    let days = activity_days(prefs);
    let cutoff = (days > 0).then(|| now.saturating_sub(days * DAY));
    let mut expiry = None;
    for project in &app.product.projects {
        let key = path_key(&project.path);
        if !visible(&key) || is_quick(&key) || parents.contains_key(&key) {
            continue;
        }
        let list = groups.remove(&key).unwrap_or_default();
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
        let selected = key == selected_path && !app.selected.is_empty();
        let state = list.iter().filter_map(|thread| mark(thread, prefs)).min();
        let busy = state.is_some();
        let total = totals.get(&key).copied().unwrap_or(0);
        let manual = project.pinned || project.thread_count == 0 && !scoped;
        let group = Group {
            path: project.path.clone(),
            name: project.name.clone(),
            pinned: project.pinned,
            exists: project.exists,
            selected,
            latest,
            total,
            state,
            list,
        };
        let exhausted = members.get(&key).is_some_and(|paths| {
            paths.iter().all(|path| {
                app.product
                    .pages
                    .get(&Scope::Project((*path).to_owned()))
                    .is_some_and(|page| page.started && page.cursor.is_none())
            })
        });
        let remote =
            !filtering && !scoped && !exhausted && total > loaded.get(&key).copied().unwrap_or(0);
        if group.list.is_empty() && !manual && !busy && !selected && !remote {
            continue;
        }
        if project.pinned || busy || selected {
            workspaces.push(group);
        } else if !project.exists
            || temporary(&project.path) && !arco_worktree(&project.path, &data)
        {
            missing.push(group);
        } else if manual || cutoff.is_none_or(|cutoff| latest == 0 || latest >= cutoff) {
            if days > 0 && latest > 0 {
                let expires = latest.saturating_add(days * DAY).saturating_add(60_000);
                if expires > now {
                    expiry = Some(expiry.map_or(expires, |old: i64| old.min(expires)));
                }
            }
            workspaces.push(group);
        } else {
            older.push(group);
        }
    }
    for (key, list) in groups {
        if is_quick(&key) {
            quick_rows.extend(list);
        } else if app.project_by_key(&key).is_none() {
            unknown.extend(list);
        }
    }
    quick_rows.sort_by(recent);
    unknown.sort_by(recent);
    workspaces.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| b.latest.cmp(&a.latest))
            .then_with(|| a.path.cmp(&b.path))
    });
    older.sort_by(|a, b| b.latest.cmp(&a.latest).then_with(|| a.path.cmp(&b.path)));
    missing.sort_by(|a, b| b.latest.cmp(&a.latest).then_with(|| a.path.cmp(&b.path)));
    let mut out = Vec::new();
    if !attention.is_empty() {
        out.push(Row::Heading(assets::text(prefs, "sidebar.active")));
        for thread in attention {
            push_thread(&mut out, thread, 0, &children, &parents, false, app);
        }
    }
    if !pins.is_empty() {
        out.push(Row::Heading(assets::text(prefs, "thread.pinned")));
        for thread in pins {
            push_thread(&mut out, thread, 1, &children, &parents, false, app);
        }
    }
    let flat =
        |out: &mut Vec<Row>, list: &[&ThreadSummary], key: &str, slot: u8, project_nested: bool| {
            let expanded = app.product.expanded.contains(key);
            let selected = list
                .iter()
                .position(|thread| {
                    thread.id == app.selected || Some(thread.id.as_str()) == selected_parent
                })
                .map_or(0, |index| index + 1);
            let limit = if expanded {
                list.len()
            } else {
                PAGE.max(selected)
            };
            for thread in list.iter().take(limit) {
                push_thread(out, thread, slot, &children, &parents, project_nested, app);
            }
            if list.len() > limit || expanded {
                out.push(Row::More(
                    key.into(),
                    list.len().saturating_sub(limit),
                    project_nested,
                    None,
                ));
            }
        };
    let quick_section = |out: &mut Vec<Row>| {
        if !quick_rows.is_empty() {
            out.push(Row::Heading(assets::text(prefs, "sidebar.quickChats")));
            flat(out, &quick_rows, QUICK, 3, false);
        }
    };
    let add_group = |out: &mut Vec<Row>, group: &Group<'_>, default_open: bool| {
        let key = path_key(&group.path);
        let open = prefs["projectExpanded"][&group.path]
            .as_bool()
            .or_else(|| prefs["projectExpanded"][&key].as_bool())
            .unwrap_or(default_open);
        out.push(Row::Project(
            group.path.clone(),
            group.name.clone(),
            open,
            group.list.len(),
            group.state,
        ));
        if !open {
            return;
        }
        let automated: Vec<_> = group
            .list
            .iter()
            .copied()
            .filter(|thread| thread.internal && internal)
            .collect();
        let normal: Vec<_> = group
            .list
            .iter()
            .copied()
            .filter(|thread| !internal || !thread.internal)
            .collect();
        if group.list.is_empty() {
            out.push(Row::Empty(
                group.path.clone(),
                assets::text(
                    prefs,
                    if group.exists {
                        "sidebar.noThreads"
                    } else {
                        "sidebar.missing"
                    },
                ),
                false,
            ));
        }
        flat(out, &normal, &group.path, 2, true);
        let scope = Scope::Project(group.path.clone());
        let has_next = members.get(&key).is_some_and(|paths| {
            paths.iter().any(|path| {
                app.product
                    .pages
                    .get(&Scope::Project((*path).to_owned()))
                    .is_some_and(|page| page.cursor.is_some())
            })
        });
        let exhausted = members.get(&key).is_some_and(|paths| {
            paths.iter().all(|path| {
                app.product
                    .pages
                    .get(&Scope::Project((*path).to_owned()))
                    .is_some_and(|page| page.started && page.cursor.is_none())
            })
        });
        let remote = if filtering || scoped || exhausted {
            0
        } else {
            group
                .total
                .saturating_sub(loaded.get(&key).copied().unwrap_or(0))
        };
        if remote > 0 || has_next {
            // Project expansion and project paging are independent actions on
            // the same row. Child pagination always belongs to its own thread.
            if let Some(Row::More(path, _, true, next)) = out.last_mut()
                && *path == group.path
            {
                *next = Some((scope, remote));
            } else {
                out.push(Row::Remote(scope, remote, 2, true));
            }
        }
        if !automated.is_empty() {
            let id = format!("auto:{}", group.path);
            let open = section_open(
                prefs,
                &id,
                automated.iter().any(|thread| thread.id == app.selected),
            );
            out.push(Row::Section(
                id,
                assets::text(prefs, "sidebar.automated"),
                automated.len(),
                open,
            ));
            if open {
                for thread in automated {
                    push_thread(out, thread, 2, &children, &parents, true, app);
                }
            }
        }
    };
    let projects_section = |out: &mut Vec<Row>| {
        out.push(Row::Heading(assets::text(prefs, "sidebar.projects")));
        let any_expanded = workspaces.iter().any(|group| {
            group.pinned
                || group.selected
                || group.list.iter().any(|thread| {
                    matches!(
                        thread.status,
                        ThreadStatus::Running | ThreadStatus::AwaitingInput
                    )
                })
        });
        for (index, group) in workspaces.iter().enumerate() {
            add_group(
                out,
                group,
                group.pinned
                    || group.selected
                    || group.list.iter().any(|thread| {
                        matches!(
                            thread.status,
                            ThreadStatus::Running | ThreadStatus::AwaitingInput
                        )
                    })
                    || !any_expanded && index == 0,
            );
        }
        for (key, label, list) in [
            ("older", "sidebar.olderProjects", &older),
            ("missing", "sidebar.missingFolders", &missing),
        ] {
            let count = list.len()
                + if key == "missing" && !unknown.is_empty() {
                    1
                } else {
                    0
                };
            if count == 0 {
                continue;
            }
            let open = section_open(prefs, key, false);
            out.push(Row::Section(
                key.into(),
                assets::text(prefs, label),
                count,
                open,
            ));
            if open {
                for group in list {
                    add_group(out, group, false);
                }
                if key == "missing" && !unknown.is_empty() {
                    out.push(Row::Heading(assets::text(prefs, "sidebar.other")));
                    flat(out, &unknown, "\0other", 2, false);
                }
            }
        }
        if workspaces.is_empty() && older.is_empty() && missing.is_empty() && unknown.is_empty() {
            out.push(Row::Empty(
                "projects".into(),
                assets::text(
                    prefs,
                    if filtering || scoped {
                        "sidebar.noMatches"
                    } else {
                        "sidebar.noProjects"
                    },
                ),
                false,
            ));
        }
    };
    if prefs["sidebarOrder"] == "quickChats" {
        quick_section(&mut out);
        projects_section(&mut out);
    } else {
        projects_section(&mut out);
        quick_section(&mut out);
    }
    if !archived_rows.is_empty() {
        let open = section_open(
            prefs,
            "archived",
            archived_rows.iter().any(|thread| thread.id == app.selected),
        );
        out.push(Row::Section(
            "archived".into(),
            assets::text(prefs, "sidebar.archived"),
            archived_rows.len(),
            open,
        ));
        if open {
            flat(&mut out, &archived_rows, ARCHIVED, 4, false);
        }
    }
    if app.product.catalog_cursor.is_some() {
        out.push(Row::LoadOlder);
    }
    (out, expiry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use arco_proto::{LinkConfidence, Project, ThreadParent};
    use serde_json::json;
    fn thread(id: &str, cwd: Option<&str>, at: i64) -> ThreadSummary {
        serde_json::from_value(json!({"id":id,"agentId":"a","nativeId":id,"title":id,"cwd":cwd,"updatedAt":at,"source":"cli","status":"idle","live":false,"resumable":true,"childCount":0,"archived":false})).unwrap()
    }
    fn project(path: &str, count: u32, at: i64) -> Project {
        Project {
            path: path.into(),
            name: path.rsplit('/').next().unwrap_or(path).into(),
            exists: true,
            pinned: false,
            hidden: false,
            added: true,
            thread_count: count,
            root_thread_count: count,
            last_activity_at: Some(at),
            last_root_activity_at: Some(at),
        }
    }
    fn has(rows: &[Row], id: &str, slot: u8) -> bool {
        rows.iter()
            .any(|row| matches!(row,Row::Thread(thread,_,at,_,_) if thread.id==id&&*at==slot))
    }
    #[test]
    fn marks_rank_input_before_failure_running_and_unread_and_collapsed_projects_carry_the_first() {
        let now = 30 * DAY;
        let prefs = json!({"unreadCompleted":{"unread":true,"running":true}});
        let mut running = thread("running", Some("C:/work"), now);
        running.status = ThreadStatus::Running;
        let mut failed = thread("failed", Some("C:/work"), now);
        failed.status = ThreadStatus::Error;
        let mut seen = failed.clone();
        seen.id = "seen".into();
        failed.unseen_failure_id = Some("turn".into());
        let mut input = thread("input", Some("C:/work"), now);
        input.status = ThreadStatus::AwaitingInput;
        let unread = thread("unread", Some("C:/work"), now);
        assert_eq!(mark(&running, &prefs), Some(Mark::Running));
        assert_eq!(mark(&failed, &prefs), Some(Mark::Error));
        assert_eq!(mark(&seen, &prefs), None);
        assert_eq!(mark(&input, &prefs), Some(Mark::Input));
        assert_eq!(mark(&unread, &prefs), Some(Mark::Unread));
        assert_eq!(mark(&thread("idle", None, now), &prefs), None);
        let mut app = Conversation::default();
        app.product.prefs = json!({"language":"en","projectExpanded":{"C:/work":false}});
        app.product.projects = vec![project("C:/work", 2, now)];
        app.upsert(vec![running, failed]);
        let (rows, _) = build(&app, now);
        assert!(rows.iter().any(|row| matches!(
            row,
            Row::Project(path, _, false, _, Some(Mark::Error)) if path == "C:/work"
        )));
    }
    #[test]
    fn search_results_name_their_project_and_age_without_a_path() {
        let now = 30 * DAY;
        let mut app = Conversation::default();
        app.product.prefs = json!({"language":"en"});
        let mut named = project("C:/Work/repo", 1, now);
        named.name = "Repo".into();
        app.product.projects = vec![named];
        let known = thread("known", Some("c:\\work\\repo\\"), now - DAY);
        assert_eq!(app.search_meta(&known, now), "Repo · 1d");
        let unknown = thread("unknown", Some("D:/other/app/"), 0);
        assert_eq!(app.search_meta(&unknown, now), "app");
        assert_eq!(app.search_meta(&thread("bare", None, 0), now), "");
    }
    #[test]
    fn replacing_projects_invalidates_paths_names_and_positions_together() {
        let mut app = Conversation::default();
        let mut first = project("C:/Work/One", 1, 1);
        first.name = "Original".into();
        let duplicate = project("c:/work/one/", 1, 1);
        app.replace_projects(vec![first, duplicate, project("D:/old", 1, 1)]);
        let known = thread("t", Some(r"\\?\C:\work\ONE\"), 0);
        assert_eq!(app.search_meta(&known, 0), "Original");
        app.product.sidebar_dirty = false;
        let mut renamed = project("C:/Work/One", 1, 1);
        renamed.name = "Renamed".into();
        app.replace_projects(vec![project("D:/new", 1, 1), renamed]);
        assert!(app.product.sidebar_dirty);
        assert_eq!(app.search_meta(&known, 0), "Renamed");
        assert!(app.project_by_key("d:/old").is_none());
        assert_eq!(app.project_by_key("d:/new").unwrap().name, "new");
        app.replace_projects(Vec::new());
        assert_eq!(app.search_meta(&known, 0), "ONE");
    }
    #[test]
    fn project_nesting_is_attached_to_each_displayed_row_instead_of_its_cwd() {
        let now = 30 * DAY;
        let mut app = Conversation::default();
        app.product.prefs = json!({"language":"en","projectExpanded":{"C:/work":true},"sidebarGroupsOpen":{"missing":true}});
        app.product.projects = vec![project("C:/work", 12, now)];
        let mut active = thread("active", Some("C:/work"), now);
        active.status = ThreadStatus::Running;
        let mut pinned = thread("pinned", Some("C:/work"), now);
        pinned.pinned = true;
        let mut parent = thread("parent", Some("C:/work"), now);
        parent.child_count = 2;
        let mut child = thread("child", Some("C:/work"), now);
        child.parent = Some(ThreadParent {
            thread_id: "parent".into(),
            call_id: None,
            confidence: LinkConfidence::Exact,
        });
        app.upsert(vec![
            active,
            pinned,
            parent,
            child,
            thread("quick", None, now),
            thread("ungrouped", Some("C:/outside"), now),
        ]);
        app.upsert(
            (0..6)
                .map(|id| thread(&format!("older-{id}"), Some("C:/work"), now - id - 1))
                .collect(),
        );
        app.product.children_open.insert("parent".into());
        let (rows, _) = build(&app, now);
        let nested = |id: &str, slot: u8| {
            rows.iter().find_map(|row| match row {
                Row::Thread(thread, depth, at, _, nested) if thread.id == id && *at == slot => {
                    Some((*depth, *nested))
                }
                _ => None,
            })
        };
        assert_eq!(nested("active", 0), Some((0, false)));
        assert_eq!(nested("active", 2), Some((0, true)));
        assert_eq!(nested("pinned", 1), Some((0, false)));
        assert_eq!(nested("pinned", 2), Some((0, true)));
        assert_eq!(nested("parent", 2), Some((0, true)));
        assert_eq!(nested("child", 2), Some((1, true)));
        assert_eq!(nested("quick", 3), Some((0, false)));
        assert_eq!(nested("ungrouped", 2), Some((0, false)));
        assert!(
            rows.iter()
                .any(|row| matches!(row, Row::More(path, _, true, Some(_)) if path == "C:/work"))
        );
        assert!(!rows.iter().any(
            |row| matches!(row, Row::Remote(Scope::Project(path), _, _, true) if path == "C:/work")
        ));
        assert!(rows.iter().any(
            |row| matches!(row, Row::Remote(Scope::Children(path), _, _, true) if path == "parent")
        ));
    }
    #[test]
    fn an_active_root_beyond_the_history_page_remains_visible() {
        let now = 30 * DAY;
        let mut app = Conversation::default();
        app.product.prefs = json!({"language":"en"});
        app.product.projects = vec![project("C:/work", 1000, now)];
        let mut active = thread("old-active", Some("C:/work"), 1);
        active.status = ThreadStatus::Running;
        app.refresh_active();
        app.receive_reply(
            app.product.next,
            json!({"threads":[active],"nextCursor":null}),
        );
        app.update_model(crate::backend::Update::More(
            (0..500)
                .map(|id| thread(&format!("recent-{id}"), Some("C:/work"), now - id))
                .collect(),
            Some("next".into()),
            true,
        ));
        let (rows, _) = build(&app, now);
        assert!(has(&rows, "old-active", 0));
        assert!(rows.iter().any(|row| matches!(
            row,
            Row::More(_, _, true, Some(_)) | Row::Remote(Scope::Project(_), _, _, _)
        )));
    }
    #[test]
    fn scope_order_activity_and_disabled_history_affect_actual_rows() {
        let now = 30 * DAY;
        let mut app = Conversation::default();
        app.product.prefs = json!({"language":"en"});
        app.product.projects = vec![project("C:/work", 1, now), project("C:/old", 1, 1)];
        app.upsert(vec![
            thread("project", Some("C:/work"), now),
            thread("old", Some("C:/old"), 1),
            thread("quick", None, now),
        ]);
        let (rows, _) = build(&app, now);
        assert!(
            rows.iter()
                .any(|row| matches!(row,Row::Section(key,_,_,_) if key=="older"))
        );
        let projects = rows
            .iter()
            .position(|row| matches!(row,Row::Heading(label) if label=="Projects"))
            .unwrap();
        let quick = rows
            .iter()
            .position(|row| matches!(row,Row::Heading(label) if label=="Quick chats"))
            .unwrap();
        assert!(projects < quick);
        app.product.prefs["sidebarOrder"] = json!("quickChats");
        app.product.prefs["sidebarActivityDays"] = json!(0);
        let (rows, _) = build(&app, now);
        assert!(
            !rows
                .iter()
                .any(|row| matches!(row,Row::Section(key,_,_,_) if key=="older"))
        );
        assert!(matches!(&rows[0],Row::Heading(label) if label=="Quick chats"));
        app.product.settings = json!({"agents":{"a":{"enabled":false}}});
        let (rows, _) = build(&app, now);
        assert!(!has(&rows, "project", 2));
        app.product.prefs["filters"] = json!({"agentIds":["a"]});
        let (rows, _) = build(&app, now);
        assert!(has(&rows, "project", 2));
    }
    #[test]
    fn logical_sidebar_keeps_one_root_across_a_b_a_and_rejects_stale_routes() {
        let mut app = Conversation::default();
        let now = 30 * DAY;
        app.product.projects = vec![project("C:/work", 2, now)];
        app.upsert(vec![
            thread("a", Some("C:/work"), now - 1),
            thread("b", Some("C:/work"), now),
        ]);
        let binding = |active: &str, revision| arco_proto::conversation::Binding {
            root: "a".into(),
            active: active.into(),
            revision,
            members: vec!["a".into(), "b".into()],
        };
        app.product.logical.apply(binding("b", 1));
        let (rows, _) = build(&app, now);
        assert!(has(&rows, "b", 2));
        assert!(!has(&rows, "a", 2));
        assert_eq!(app.product.logical.root("b"), "a");
        app.product.logical.apply(binding("a", 2));
        app.product.logical.apply(binding("b", 1));
        let (rows, _) = build(&app, now);
        assert!(has(&rows, "a", 2));
        assert!(!has(&rows, "b", 2));
    }
    #[test]
    fn active_pinned_and_project_copies_have_distinct_row_keys() {
        let now = 30 * DAY;
        let mut app = Conversation::default();
        app.product.projects = vec![project("C:/work", 2, now)];
        let mut active = thread("active", Some("C:/work"), now);
        active.status = ThreadStatus::AwaitingInput;
        let mut pinned = thread("pinned", Some("C:/work"), now);
        pinned.pinned = true;
        app.upsert(vec![active, pinned]);
        let (rows, _) = build(&app, now);
        assert!(has(&rows, "active", 0));
        assert!(has(&rows, "active", 2));
        assert!(has(&rows, "pinned", 1));
        assert!(has(&rows, "pinned", 2));
        let keys: HashSet<_> = rows.iter().map(Row::key).collect();
        assert_eq!(keys.len(), rows.len());
    }
    #[test]
    fn older_children_are_nested_and_offer_the_remaining_page() {
        let now = 30 * DAY;
        let mut app = Conversation::default();
        app.product.projects = vec![project("C:/work", 1, now)];
        let mut parent = thread("parent", Some("C:/work"), now);
        parent.child_count = 250;
        let mut child = thread("old-child", Some("C:/work"), 1);
        child.parent = Some(ThreadParent {
            thread_id: "parent".into(),
            call_id: None,
            confidence: LinkConfidence::Exact,
        });
        app.upsert(vec![parent, child]);
        app.product.children_open.insert("parent".into());
        app.product.pages.insert(
            Scope::Children("parent".into()),
            crate::catalogue::Page {
                started: true,
                cursor: Some("next".into()),
                ..Default::default()
            },
        );
        let (rows, _) = build(&app, now);
        assert!(
            rows.iter()
                .any(|row| matches!(row,Row::Thread(thread,1,2,_,true) if thread.id=="old-child"))
        );
        assert!(
            rows.iter()
                .any(|row| matches!(row,Row::Remote(Scope::Children(id),_,2,true) if id=="parent"))
        );
    }
    #[test]
    fn quick_chat_and_temporary_paths_keep_the_original_classification() {
        assert!(quick("C:/Users/a/Documents/Codex/2026-12-08/work", "", ""));
        assert!(quick("C:/Users/a/.codex/worktrees/abc", "", ""));
        assert!(quick("C:/data/scratch/session", "", "c:/data"));
        assert!(!quick("C:/data/scratchpad", "", "c:/data"));
        assert!(temporary(r"\\?\C:\work\.orchestra\run"));
        assert_eq!(path_key(r"\\?\C:\WORK\"), "c:/work");
    }
    #[test]
    fn changing_the_selected_thread_invalidates_the_cached_project_classification() {
        let path = "C:/work/.orchestra/run";
        let mut app = Conversation::default();
        app.product.prefs = json!({"language":"en","hideDisabledAgentHistory":false});
        app.product.catalog_loaded = true;
        app.product.projects = vec![project(path, 1, 1)];
        app.upsert(vec![thread("fixture", Some(path), 1)]);
        app.rebuild_sidebar();
        let main = |app: &Conversation| {
            app.product
                .sidebar
                .iter()
                .any(|row| matches!(row,Row::Project(p,..) if p==path))
        };
        assert!(!main(&app));
        app.open("fixture".into());
        app.rebuild_sidebar();
        assert!(main(&app));
        app.new_thread(None);
        app.rebuild_sidebar();
        assert!(!main(&app));
    }
    #[test]
    fn worktrees_group_under_the_main_project_unless_explicitly_pinned() {
        let now = 30 * DAY;
        let mut app = Conversation::default();
        app.product.projects = vec![
            project("C:/repo", 1, now),
            project("C:/repo-worktrees/feature", 250, now),
        ];
        app.upsert(vec![thread(
            "branch-root",
            Some("C:/repo-worktrees/feature"),
            now,
        )]);
        app.product.worktrees.replace(
            "C:/repo-worktrees/feature",
            0,
            arco_proto::rpc::WorktreesResult {
                is_repo: true,
                main_root: Some("C:/repo".into()),
                worktrees: vec![arco_proto::rpc::WorktreeInfo {
                    path: "C:/repo-worktrees/feature".into(),
                    branch: Some("feature".into()),
                    head: None,
                    is_main: false,
                    is_current: true,
                    detached: false,
                }],
            },
        );
        let (rows, _) = build(&app, now);
        assert!(
            rows.iter()
                .any(|row| matches!(row,Row::Project(path,..) if path=="C:/repo"))
        );
        assert!(
            !rows.iter().any(
                |row| matches!(row,Row::Project(path,..) if path=="C:/repo-worktrees/feature")
            )
        );
        assert!(rows.iter().any(|row|matches!(row,Row::Thread(thread,_,2,Some(label),true) if thread.id=="branch-root"&&label=="feature")));
        app.product.projects[1].pinned = true;
        let (rows, _) = build(&app, now);
        assert!(
            rows.iter().any(
                |row| matches!(row,Row::Project(path,..) if path=="C:/repo-worktrees/feature")
            )
        );
    }
    #[test]
    fn arco_worktrees_group_under_their_repository_instead_of_scratch_or_temporary_folders() {
        let now = 30 * DAY;
        let worktree = "C:/Users/a/.arco/worktrees/3f2a/repo";
        let custom = "D:/state/.orchestra/home/worktrees/0b1c/repo";
        assert!(!temporary(worktree));
        assert!(temporary("C:/Users/a/.arco/scratch/session"));
        assert!(temporary("C:/Users/a/.arco/other"));
        assert!(!quick(worktree, "c:/users/a", "c:/users/a/.arco"));
        assert!(arco_worktree(worktree, ""));
        assert!(arco_worktree(custom, "D:/state/.orchestra/home"));
        assert!(!arco_worktree(
            "C:/repo-worktrees/feature",
            "C:/Users/a/.arco"
        ));
        assert_eq!(
            worktree_candidates(&[project(worktree, 1, now)], None),
            vec![worktree.to_owned()]
        );
        let mut app = Conversation::default();
        app.product.prefs = json!({"language":"en","sidebarGroupsOpen":{"missing":true}});
        app.product.app_info = Some(arco_proto::rpc::AppInfo {
            version: String::new(),
            protocol_version: 0,
            platform: "windows".into(),
            hostname: String::new(),
            home_dir: "D:/state".into(),
            data_dir: "D:/state/.orchestra/home".into(),
            remote_client: false,
        });
        let mut new = project(worktree, 1, now);
        new.added = false;
        let mut other = project(custom, 1, now);
        other.added = false;
        app.product.projects = vec![project("C:/repo", 1, now), new, other];
        app.upsert(vec![
            thread("in-main", Some("C:/repo"), now),
            thread("in-worktree", Some(worktree), now),
            thread("in-custom", Some(custom), now),
        ]);
        let is_section = |rows: &[Row], path: &str| {
            let mut section = "";
            for row in rows {
                match row {
                    Row::Section(key, ..) => section = key.as_str(),
                    Row::Heading(_) => section = "",
                    Row::Project(at, ..) if at == path => return Some(section.to_owned()),
                    _ => {}
                }
            }
            None
        };
        // Before `workspace.worktrees` answers, both are ordinary projects, not scratch folders.
        let (rows, _) = build(&app, now);
        assert_eq!(is_section(&rows, worktree).as_deref(), Some(""));
        assert_eq!(is_section(&rows, custom).as_deref(), Some(""));
        assert!(!has(&rows, "in-worktree", 3));
        app.product.worktrees.replace(
            worktree,
            0,
            arco_proto::rpc::WorktreesResult {
                is_repo: true,
                main_root: Some("C:/repo".into()),
                worktrees: [worktree, custom]
                    .into_iter()
                    .map(|path| arco_proto::rpc::WorktreeInfo {
                        path: path.into(),
                        branch: None,
                        head: Some("0123459".into()),
                        is_main: false,
                        is_current: path == worktree,
                        detached: true,
                    })
                    .collect(),
            },
        );
        let (rows, _) = build(&app, now);
        assert!(
            rows.iter()
                .any(|row| matches!(row,Row::Project(path,..) if path=="C:/repo"))
        );
        assert_eq!(is_section(&rows, worktree), None);
        assert_eq!(is_section(&rows, custom), None);
        for id in ["in-worktree", "in-custom"] {
            assert!(
                rows.iter().any(|row| matches!(row,Row::Thread(thread,_,2,Some(label),true) if thread.id==id&&label=="repo")),
                "{id}"
            );
        }
    }
    #[test]
    fn quick_chats_do_not_exhaust_the_worktree_prefetch_candidates() {
        let mut projects: Vec<_> = (0..24)
            .map(|id| {
                let mut project = project(&format!("C:/Users/a/.arco/scratch/session-{id}"), 1, 1);
                project.added = false;
                project
            })
            .collect();
        projects.push(project("C:/repo", 1, 1));
        assert_eq!(
            worktree_candidates(&projects, None),
            vec!["C:/repo".to_owned()]
        );
    }
}
