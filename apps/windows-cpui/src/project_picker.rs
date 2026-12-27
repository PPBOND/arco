//! The project folder of a new conversation: quick chat or a searchable workspace folder, as the
//! original `ProjectPicker`.

use crate::{
    Conversation, assets,
    sidebar::{model, path_key},
};
use arco_proto::{Project, rpc::AppInfo};
use cpui::{Color, Font, FontWeight, Key, Response, Ui};
use serde_json::json;

#[path = "branch_panel.rs"]
pub(crate) mod branch_panel;

const DAY: i64 = 86_400_000;
/// The original's `w-[min(24rem,calc(100vw-2rem))]` and `max-h-[22rem]`.
const WIDTH: f32 = 384.;
const MAX_HEIGHT: f32 = 352.;
/// A one-line row, a two-line project row, a separator with its margins and a group label.
const QUICK_ROW: f32 = 32.;
const PROJECT_ROW: f32 = 48.;
const SEPARATOR_ROW: f32 = 9.;
const LABEL_ROW: f32 = 26.;
/// The search field with its rule, the list's padding, and the footer with its rule.
const SEARCH: f32 = 37.;
const LIST_PADDING: f32 = 8.;
const FOOTER: f32 = 41.;
const PROJECT_NAME_MAX: f32 = 144.;
const BRANCH_NAME_MAX: f32 = 192.;
/// The key of the folder dialog that adds a project.
const ADD_FOLDER: &str = "add-project-folder";

/// A project the picker lists, with what its rows and search need, made once when it opens.
pub(crate) struct Candidate {
    path: String,
    name: String,
    tilde: String,
    /// Lowercase name, path and `~` path, matched against each search term.
    hay: String,
    pinned: bool,
    /// Pinned, current, without threads, or active within the sidebar's activity window.
    recent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Entry {
    Quick,
    Separator,
    /// The "Older projects (n)" label.
    Older(usize),
    Project(usize),
}

impl Entry {
    fn height(self) -> f32 {
        match self {
            Entry::Quick => QUICK_ROW,
            Entry::Separator => SEPARATOR_ROW,
            Entry::Older(_) => LABEL_ROW,
            Entry::Project(_) => PROJECT_ROW,
        }
    }
    fn selectable(self) -> bool {
        matches!(self, Entry::Quick | Entry::Project(_))
    }
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) branch_panel: Option<Box<branch_panel::Panel>>,
    pub(crate) open: bool,
    query: String,
    /// The query `entries` were built for; `None` rebuilds them.
    built: Option<String>,
    candidates: Vec<Candidate>,
    entries: Vec<Entry>,
    /// The highlighted entry, moved by the arrows and the pointer and chosen by Enter.
    active: Option<usize>,
    focus: bool,
    reveal: bool,
    pointer: Option<(f32, f32)>,
    /// Last frame's search field, which takes the arrows before the field sees them.
    input: Option<Response>,
}

pub(crate) fn tilde(path: &str, home: &str) -> String {
    let base = home.trim_end_matches(['/', '\\']);
    if !home.is_empty()
        && let Some((prefix, rest)) = path.split_at_checked(base.len())
        && prefix.eq_ignore_ascii_case(base)
        && (rest.is_empty() || rest.starts_with(['/', '\\']))
    {
        format!("~{rest}")
    } else {
        path.to_owned()
    }
}

fn basename(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
}

fn activity_at(project: &Project) -> Option<i64> {
    if project.thread_count == 0 {
        project.last_activity_at
    } else {
        project.last_root_activity_at
    }
}

/// The projects a new conversation can start in, pinned first and then by activity, as the
/// original's `visibleProjects`: existing, shown, and neither scratch, temporary, a quick chat
/// folder nor a worktree Arco made (that one is reached through its repository).
pub(crate) fn candidates(
    projects: &[Project],
    info: Option<&AppInfo>,
    cwd: &str,
    days: i64,
    now: i64,
) -> Vec<Candidate> {
    let home = info.map(|info| info.home_dir.as_str()).unwrap_or("");
    let data = info.map(|info| info.data_dir.as_str()).unwrap_or("");
    let (home_key, data_key) = (path_key(home), path_key(data));
    let cwd = path_key(cwd);
    let cutoff = (days > 0).then(|| now.saturating_sub(days * DAY));
    let mut list: Vec<_> = projects
        .iter()
        .filter(|project| {
            let explicit = project.pinned || project.hidden || project.added;
            project.exists
                && !project.hidden
                && !model::temporary(&project.path)
                && !model::arco_worktree(&project.path, data)
                && (explicit || !model::quick(&project.path, &home_key, &data_key))
        })
        .collect();
    list.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| {
                activity_at(b)
                    .unwrap_or(0)
                    .cmp(&activity_at(a).unwrap_or(0))
            })
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.path.cmp(&b.path))
    });
    list.into_iter()
        .map(|project| {
            let tilde = tilde(&project.path, home);
            let recent = project.pinned
                || path_key(&project.path) == cwd
                || project.thread_count == 0
                || cutoff.is_none_or(|cutoff| activity_at(project).is_some_and(|at| at >= cutoff));
            Candidate {
                hay: format!("{} {} {}", project.name, project.path, tilde).to_lowercase(),
                path: project.path.clone(),
                name: project.name.clone(),
                tilde,
                pinned: project.pinned,
                recent,
            }
        })
        .collect()
}

/// The rows for `query`: every term must appear in a project's name or path. Without a query,
/// quick chat, the recent projects and then the older ones under their label.
pub(crate) fn entries(candidates: &[Candidate], query: &str, quick_label: &str) -> Vec<Entry> {
    let query = query.trim().to_lowercase();
    let terms: Vec<_> = query.split_whitespace().collect();
    let mut out = Vec::new();
    if !terms.is_empty() {
        let quick = format!("{quick_label} quick scratch").to_lowercase();
        let quick = terms.iter().all(|term| quick.contains(term));
        if quick {
            out.push(Entry::Quick);
        }
        let mut first = true;
        for (index, candidate) in candidates.iter().enumerate() {
            if terms.iter().all(|term| candidate.hay.contains(term)) {
                if first && quick {
                    out.push(Entry::Separator);
                }
                first = false;
                out.push(Entry::Project(index));
            }
        }
        return out;
    }
    out.push(Entry::Quick);
    let older = candidates
        .iter()
        .filter(|candidate| !candidate.recent)
        .count();
    if older < candidates.len() {
        out.push(Entry::Separator);
        out.extend(
            (0..candidates.len())
                .filter(|&index| candidates[index].recent)
                .map(Entry::Project),
        );
    }
    if older > 0 {
        out.push(Entry::Separator);
        out.push(Entry::Older(older));
        out.extend(
            (0..candidates.len())
                .filter(|&index| !candidates[index].recent)
                .map(Entry::Project),
        );
    }
    out
}

fn step(entries: &[Entry], from: Option<usize>, forward: bool) -> Option<usize> {
    let count = entries.len();
    let start = match (from, forward) {
        (Some(index), true) => index + 1,
        (Some(index), false) => index + count - 1,
        (None, true) => 0,
        (None, false) => count.wrapping_sub(1),
    };
    (0..count)
        .map(|offset| {
            if forward {
                (start + offset) % count
            } else {
                (start + count - offset) % count
            }
        })
        .find(|&index| entries[index].selectable())
}

/// The composer control colors: the original's `composerControlClass`.
struct Look {
    hover: Color,
    border: Color,
    foreground: Color,
    muted: Color,
    size: f32,
}

fn look(ui: &Ui<'_>) -> Look {
    let theme = ui.theme();
    Look {
        hover: assets::color(&assets::current_palette()["accent"]),
        border: theme.border.alpha(0.7),
        foreground: theme.foreground,
        muted: theme.muted_foreground,
        size: theme.font_size,
    }
}

#[derive(Clone, Copy)]
enum PlaceAction {
    Files,
    Folder,
    Editor,
    Terminal,
    CopyPath,
    History,
    Changes,
}

#[path = "project_picker/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "project_picker/menu.rs"]
mod menu;
#[path = "project_picker/places.rs"]
mod places;
#[path = "project_picker/selection.rs"]
mod selection;
use places::*;
