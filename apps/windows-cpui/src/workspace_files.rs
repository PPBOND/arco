use super::*;
use arco_proto::rpc::{FsEntry, FsFindResult, GitFileChange, GitStatusResult};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    time::{Duration, Instant},
};

const PAGE: usize = 200;
const CACHE_DIRECTORIES: usize = 64;
const CACHE_ENTRIES: usize = 20_000;
const READS: usize = 4;

#[derive(Clone, Debug)]
pub(crate) enum Read {
    Directory {
        epoch: u64,
        generation: u64,
        serial: u64,
        path: String,
    },
    Search {
        epoch: u64,
        generation: u64,
        serial: u64,
        query: String,
    },
}
impl Read {
    fn generation(&self) -> u64 {
        match self {
            Self::Directory { generation, .. } | Self::Search { generation, .. } => *generation,
        }
    }
    fn epoch(&self) -> u64 {
        match self {
            Self::Directory { epoch, .. } | Self::Search { epoch, .. } => *epoch,
        }
    }
}

struct Directory {
    entries: Vec<FsEntry>,
    loaded: bool,
    pending: Option<u64>,
    error: String,
    limit: usize,
    used: u64,
}
impl Default for Directory {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            loaded: false,
            pending: None,
            error: String::new(),
            limit: PAGE,
            used: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Kind {
    Directory { open: bool },
    File,
    More,
    Loading,
    Error,
    Empty,
}
#[derive(Clone)]
struct Row {
    path: String,
    name: String,
    depth: usize,
    kind: Kind,
    change: Option<usize>,
}

#[derive(Default)]
struct ChangeNode {
    folders: BTreeMap<String, usize>,
    files: Vec<usize>,
}
#[derive(Default)]
struct Changes {
    files: Vec<GitFileChange>,
    deleted: HashSet<String>,
    nodes: Vec<ChangeNode>,
    open: BTreeSet<String>,
    rows: Vec<Row>,
    parents: Vec<Option<usize>>,
    paths: HashMap<String, usize>,
    is_repo: bool,
    branch: Option<String>,
    ready: bool,
    pending: bool,
    top: Option<usize>,
    dirty: bool,
    error: String,
    selected: String,
    reveal: bool,
}
enum ChangeFrame {
    Node(usize, usize, String, String),
    File(usize, usize),
}
impl Changes {
    fn receive(&mut self, value: &Value) -> Result<(), String> {
        let status = <GitStatusResult as serde::Deserialize>::deserialize(value)
            .map_err(|error| error.to_string())?;
        self.is_repo = status.is_repo;
        self.branch = status.branch;
        self.ready = true;
        self.pending = false;
        self.error.clear();
        if self.files == status.files {
            return Ok(());
        }
        self.files = status.files;
        self.deleted.clear();
        self.nodes = vec![ChangeNode::default()];
        for (index, file) in self.files.iter().enumerate() {
            if file.status == "deleted" {
                self.deleted.insert(file.path.clone());
            }
            let mut parts = file
                .path
                .split(['/', '\\'])
                .filter(|part| !part.is_empty())
                .peekable();
            let mut node = 0;
            while let Some(part) = parts.next() {
                if parts.peek().is_none() {
                    self.nodes[node].files.push(index);
                    break;
                }
                node = if let Some(child) = self.nodes[node].folders.get(part) {
                    *child
                } else {
                    let child = self.nodes.len();
                    self.nodes.push(ChangeNode::default());
                    self.nodes[node].folders.insert(part.into(), child);
                    child
                };
            }
        }
        self.open.retain(|path| {
            let mut node = 0;
            for part in path.split('/') {
                let Some(child) = self.nodes[node].folders.get(part) else {
                    return false;
                };
                node = *child;
            }
            true
        });
        self.dirty = true;
        Ok(())
    }
    fn reveal(&mut self, path: &str) {
        if self.selected != path {
            self.selected = path.into();
            if !self.dirty
                && let Some(index) = self.paths.get(path)
            {
                self.top = Some(index.saturating_sub(2));
                return;
            }
            self.reveal = true;
            self.dirty = true;
        }
    }
    fn rebuild(&mut self) {
        if !self.dirty {
            return;
        }
        self.rows.clear();
        self.paths.clear();
        if self.nodes.is_empty() {
            self.dirty = false;
            return;
        }
        let mut stack = vec![ChangeFrame::Node(0, 0, String::new(), String::new())];
        while let Some(frame) = stack.pop() {
            let (node, depth, prefix, label) = match frame {
                ChangeFrame::Node(node, depth, prefix, label) => (node, depth, prefix, label),
                ChangeFrame::File(index, depth) => {
                    self.push_changed_file(index, depth);
                    continue;
                }
            };
            let Some((node, path)) = self.push_change_folder(node, depth, prefix, label) else {
                continue;
            };
            let nested = depth + usize::from(node != 0);
            for &index in self.nodes[node].files.iter().rev() {
                stack.push(ChangeFrame::File(index, nested));
            }
            for (name, child) in self.nodes[node].folders.iter().rev() {
                stack.push(ChangeFrame::Node(
                    *child,
                    nested,
                    path.clone(),
                    name.clone(),
                ));
            }
        }
        self.parents = parent_positions(&self.rows);
        if self.reveal
            && let Some(index) = self.paths.get(&self.selected)
        {
            self.top = Some(index.saturating_sub(2));
        }
        self.reveal = false;
        self.dirty = false;
    }

    fn push_changed_file(&mut self, index: usize, depth: usize) {
        let file = &self.files[index];
        let name = file
            .path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&file.path)
            .to_owned();
        self.paths.insert(slash(&file.path), self.rows.len());
        self.rows.push(Row {
            path: file.path.clone(),
            name,
            depth,
            kind: Kind::File,
            change: Some(index),
        });
    }

    fn push_change_folder(
        &mut self,
        mut node: usize,
        depth: usize,
        prefix: String,
        mut label: String,
    ) -> Option<(usize, String)> {
        let path = if node == 0 {
            String::new()
        } else {
            while self.nodes[node].files.is_empty() && self.nodes[node].folders.len() == 1 {
                let (name, child) = self.nodes[node].folders.first_key_value().unwrap();
                label.push('/');
                label.push_str(name);
                node = *child;
            }
            let path = if prefix.is_empty() {
                label.clone()
            } else {
                format!("{prefix}/{label}")
            };
            if self.reveal
                && self
                    .selected
                    .strip_prefix(&path)
                    .is_some_and(|rest| rest.starts_with('/'))
            {
                self.open.insert(path.clone());
            }
            let open = self.open.contains(&path);
            self.paths.insert(path.clone(), self.rows.len());
            self.rows.push(Row {
                path: path.clone(),
                name: label,
                depth,
                kind: Kind::Directory { open },
                change: None,
            });
            if !open {
                return None;
            }
            path
        };
        Some((node, path))
    }
}

#[derive(Default)]
pub(crate) struct Browser {
    epoch: u64,
    generation: u64,
    serial: u64,
    clock: u64,
    dirs: HashMap<String, Directory>,
    expanded: BTreeSet<String>,
    rows: Vec<Row>,
    parents: Vec<Option<usize>>,
    paths: HashMap<String, usize>,
    dirty: bool,
    request_dirty: bool,
    selected: String,
    reveal_selected: bool,
    changes: Changes,
    query: String,
    term: String,
    due: Option<Instant>,
    search_serial: Option<u64>,
    search_paths: Vec<String>,
    search_ready: bool,
    search_error: String,
    search_focused: bool,
    focus_search: bool,
    active: usize,
    focus_row: Option<usize>,
    top: Option<usize>,
}

fn raise_active_limit(dir: &mut Directory, selected: &str) {
    if let Some(index) = dir.entries.iter().position(|entry| {
        selected == entry.path
            || entry.is_dir
                && selected
                    .strip_prefix(&entry.path)
                    .is_some_and(|rest| rest.starts_with('/'))
    }) {
        dir.limit = dir.limit.max((index + 1).div_ceil(PAGE) * PAGE);
    }
}
fn row_kind(kind: &Kind) -> u8 {
    match kind {
        Kind::Directory { .. } => 0,
        Kind::File => 1,
        Kind::More => 2,
        Kind::Loading => 3,
        Kind::Error => 4,
        Kind::Empty => 5,
    }
}
fn actionable(row: &Row) -> bool {
    !matches!(row.kind, Kind::Loading | Kind::Empty)
}
fn parent_positions(rows: &[Row]) -> Vec<Option<usize>> {
    let mut result = Vec::with_capacity(rows.len());
    let mut folders = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        result.push(
            row.depth
                .checked_sub(1)
                .and_then(|depth| folders.get(depth).copied()),
        );
        if matches!(row.kind, Kind::Directory { .. }) {
            folders.truncate(row.depth);
            if folders.len() == row.depth {
                folders.push(index);
            }
        }
    }
    result
}
fn slash(path: &str) -> String {
    path.replace('\\', "/")
}
// The selection is normalized on reveal. Git paths can still have Windows separators.
fn selected_path(selected: &str, path: &str) -> bool {
    selected == path
        || (selected.len() == path.len()
            && path.contains('\\')
            && selected
                .bytes()
                .eq(path.bytes().map(|b| if b == b'\\' { b'/' } else { b })))
}
fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}
fn parents(path: &str) -> impl Iterator<Item = &str> {
    std::iter::once("").chain(path.match_indices('/').map(|(index, _)| &path[..index]))
}
fn relative(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && path.as_bytes().get(1) != Some(&b':')
        && !path.contains('\0')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

#[path = "workspace_files/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "workspace_files/browsing.rs"]
mod browsing;
#[path = "workspace_files/requests.rs"]
mod requests;
#[path = "workspace_files/rows.rs"]
mod rows;
#[path = "workspace_files/tree.rs"]
mod tree;
use rows::*;
