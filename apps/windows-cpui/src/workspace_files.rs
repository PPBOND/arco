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
    fn receive(&mut self, value: Value) -> Result<(), String> {
        let status: GitStatusResult =
            serde_json::from_value(value).map_err(|error| error.to_string())?;
        self.files = status.files;
        self.is_repo = status.is_repo;
        self.branch = status.branch;
        self.ready = true;
        self.pending = false;
        self.error.clear();
        self.nodes = vec![ChangeNode::default()];
        for (index, file) in self.files.iter().enumerate() {
            let path = slash(&file.path);
            let mut parts = path.split('/').filter(|part| !part.is_empty()).peekable();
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
            let ChangeFrame::Node(mut node, depth, prefix, mut label) = frame else {
                let ChangeFrame::File(index, depth) = frame else {
                    unreachable!()
                };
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
                continue;
            };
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
                    continue;
                }
                path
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
impl Browser {
    pub(crate) fn status_pending(&self) -> bool {
        self.changes.pending
    }
    fn start(&mut self, epoch: u64) {
        let changes = std::mem::take(&mut self.changes);
        let generation = self.generation + 1;
        *self = Self {
            epoch,
            generation,
            changes,
            focus_search: true,
            dirty: true,
            ..Default::default()
        };
        self.expanded.insert(String::new());
        self.dirs.insert(String::new(), Directory::default());
    }
    fn reveal(&mut self, path: &str) {
        if path == self.selected {
            return;
        }
        let path = slash(path);
        if path == self.selected {
            return;
        }
        self.selected = path.clone();
        self.changes.reveal(&path);
        if relative(&path) {
            if !self.dirty
                && let Some(index) = self.paths.get(&path)
            {
                self.top = Some(index.saturating_sub(2));
                self.reveal_selected = false;
                return;
            }
            self.reveal_selected = true;
            self.dirty = true;
            for parent in parents(&path) {
                if let Some(dir) = self.dirs.get_mut(parent) {
                    raise_active_limit(dir, &path);
                }
                self.expanded.insert(parent.into());
            }
        }
    }
    fn rebuild(&mut self) {
        if !self.dirty {
            return;
        }
        self.rows.clear();
        self.paths.clear();
        enum Frame {
            Directory(String, usize, bool),
            Entry(FsEntry, usize),
            More(String, usize),
        }
        let mut stack = vec![Frame::Directory(String::new(), 0, true)];
        while let Some(frame) = stack.pop() {
            let (path, depth, root) = match frame {
                Frame::Directory(path, depth, root) => (path, depth, root),
                Frame::More(path, depth) => {
                    self.rows.push(Row {
                        path,
                        name: assets::t("files.more").to_owned(),
                        depth,
                        kind: Kind::More,
                        change: None,
                    });
                    continue;
                }
                Frame::Entry(entry, depth) => {
                    if entry.is_dir {
                        stack.push(Frame::Directory(entry.path, depth, false));
                    } else {
                        self.paths.insert(entry.path.clone(), self.rows.len());
                        self.rows.push(Row {
                            path: entry.path,
                            name: entry.name,
                            depth,
                            kind: Kind::File,
                            change: None,
                        });
                    }
                    continue;
                }
            };
            if !root {
                let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
                let open = self.expanded.contains(&path);
                self.paths.insert(path.clone(), self.rows.len());
                self.rows.push(Row {
                    path: path.clone(),
                    name,
                    depth,
                    kind: Kind::Directory { open },
                    change: None,
                });
                if !open {
                    continue;
                }
            }
            let nested = depth + usize::from(!root);
            let Some(dir) = self.dirs.get(&path) else {
                self.rows.push(Row {
                    path,
                    name: assets::t("common.loading").to_owned(),
                    depth: nested,
                    kind: Kind::Loading,
                    change: None,
                });
                continue;
            };
            if !dir.error.is_empty() {
                self.rows.push(Row {
                    path,
                    name: dir.error.clone(),
                    depth: nested,
                    kind: Kind::Error,
                    change: None,
                });
            } else if !dir.loaded {
                self.rows.push(Row {
                    path,
                    name: assets::t("common.loading").to_owned(),
                    depth: nested,
                    kind: Kind::Loading,
                    change: None,
                });
            } else {
                if dir.entries.is_empty() {
                    self.rows.push(Row {
                        path: path.clone(),
                        name: assets::t("files.empty").to_owned(),
                        depth: nested,
                        kind: Kind::Empty,
                        change: None,
                    });
                }
                if dir.entries.len() > dir.limit {
                    stack.push(Frame::More(path, nested));
                }
                for entry in dir.entries.iter().take(dir.limit).rev() {
                    stack.push(Frame::Entry(entry.clone(), nested));
                }
            }
        }
        self.parents = parent_positions(&self.rows);
        if self.reveal_selected
            && let Some(index) = self.paths.get(&self.selected)
        {
            self.top = Some(index.saturating_sub(2));
            self.reveal_selected = false;
        }
        self.dirty = false;
        self.request_dirty = true;
    }
    fn visible(&self, path: &str) -> bool {
        self.expanded.contains(path) && parents(path).all(|path| self.expanded.contains(path))
    }
    fn prune(&mut self) {
        let mut entries: usize = self.dirs.values().map(|dir| dir.entries.len()).sum();
        let mut candidates: Vec<_> = self
            .dirs
            .iter()
            .filter(|(path, dir)| dir.pending.is_none() && !self.visible(path))
            .map(|(path, dir)| (dir.used, path.clone(), dir.entries.len()))
            .collect();
        candidates.sort_unstable();
        for (_, path, count) in candidates {
            if self.dirs.len() <= CACHE_DIRECTORIES && entries <= CACHE_ENTRIES {
                break;
            }
            self.dirs.remove(&path);
            entries -= count;
        }
    }
    fn requests(&mut self) -> Vec<Read> {
        if !std::mem::take(&mut self.request_dirty) {
            return Vec::new();
        }
        let pending = self
            .dirs
            .values()
            .filter(|dir| dir.pending.is_some())
            .count();
        let mut result = Vec::new();
        let mut paths = Vec::new();
        if self.expanded.contains("") {
            paths.push(String::new());
        }
        paths.extend(
            self.rows
                .iter()
                .filter(|row| matches!(row.kind, Kind::Directory { open: true }))
                .map(|row| row.path.clone()),
        );
        for path in paths {
            if result.len() + pending >= READS {
                break;
            }
            let dir = self.dirs.entry(path.clone()).or_default();
            if dir.loaded || dir.pending.is_some() || !dir.error.is_empty() {
                continue;
            }
            self.serial += 1;
            self.clock += 1;
            dir.pending = Some(self.serial);
            dir.used = self.clock;
            result.push(Read::Directory {
                epoch: self.epoch,
                generation: self.generation,
                serial: self.serial,
                path,
            });
        }
        result
    }
    fn receive(&mut self, read: Read, result: Result<Value, String>) {
        if self.epoch != read.epoch() || self.generation != read.generation() {
            return;
        }
        match read {
            Read::Directory { serial, path, .. } => {
                let Some(dir) = self
                    .dirs
                    .get_mut(&path)
                    .filter(|dir| dir.pending == Some(serial))
                else {
                    return;
                };
                dir.pending = None;
                let result = result.and_then(|value| {
                    serde_json::from_value::<Vec<FsEntry>>(value).map_err(|error| error.to_string())
                });
                match result {
                    Ok(entries) => {
                        let mut entries: Vec<_> = entries
                            .into_iter()
                            .map(|mut entry| {
                                entry.path = slash(&entry.path);
                                entry
                            })
                            .collect();
                        let mut seen = HashSet::new();
                        if entries.iter().any(|entry| {
                            !relative(&entry.path)
                                || parent(&entry.path) != path
                                || !seen.insert(entry.path.clone())
                        }) {
                            dir.error =
                                "The directory response does not match the requested path.".into();
                        } else {
                            entries.sort_by_cached_key(|entry| {
                                (!entry.is_dir, entry.name.to_lowercase(), entry.name.clone())
                            });
                            dir.entries = entries;
                            raise_active_limit(dir, &self.selected);
                            dir.loaded = true;
                            dir.error.clear();
                        }
                    }
                    Err(error) => dir.error = error,
                }
                self.dirty = true;
            }
            Read::Search { serial, query, .. } => {
                if self.search_serial != Some(serial) || self.term != query {
                    return;
                }
                self.search_serial = None;
                self.search_ready = true;
                match result.and_then(|value| {
                    serde_json::from_value::<FsFindResult>(value).map_err(|error| error.to_string())
                }) {
                    Ok(found) => {
                        self.search_paths = found
                            .paths
                            .into_iter()
                            .map(|path| slash(&path))
                            .filter(|path| relative(path))
                            .take(100)
                            .collect();
                        self.search_error.clear();
                    }
                    Err(error) => {
                        self.search_paths.clear();
                        self.search_error = error;
                    }
                }
                self.active = self.active.min(self.search_paths.len().saturating_sub(1));
            }
        }
    }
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

impl Conversation {
    pub(crate) fn workspace_files_start(&mut self) {
        self.workspace.files.start(self.workspace.revision);
        if !self.workspace.cwd.is_empty() {
            self.workspace_files_status_start();
            self.workspace_fetch(
                "workspace.gitStatus",
                json!({"cwd":self.workspace.cwd}),
                "workspace:status",
            );
            self.workspace_files_requests();
        }
    }
    pub(crate) fn workspace_files_invalidate(&mut self) {
        let browser = &mut self.workspace.files;
        browser.epoch = self.workspace.revision;
        browser.generation += 1;
        for directory in browser.dirs.values_mut() {
            directory.loaded = false;
            directory.pending = None;
            directory.error.clear();
        }
        browser.search_serial = None;
        browser.search_ready = false;
        browser.search_paths.clear();
        browser.search_error.clear();
        browser.due = (!browser.term.is_empty()).then(Instant::now);
        browser.dirty = true;
    }
    fn workspace_files_requests(&mut self) {
        self.workspace.files.rebuild();
        for read in self.workspace.files.requests() {
            let Read::Directory { path, .. } = &read else {
                continue;
            };
            self.rpc(
                "workspace.listFiles",
                json!({"cwd":self.workspace.cwd,"path":path}),
                Pending::WorkspaceFiles {
                    cwd: self.workspace.cwd.clone(),
                    read,
                },
            );
        }
    }
    pub(crate) fn workspace_files_reply(
        &mut self,
        cwd: &str,
        read: Read,
        result: Result<Value, String>,
    ) {
        if cwd != self.workspace.cwd || read.epoch() != self.workspace.revision {
            return;
        }
        self.workspace.files.receive(read, result);
        self.workspace.files.rebuild();
        self.workspace.files.prune();
    }
    pub(crate) fn workspace_files_status_start(&mut self) {
        self.workspace.files.changes.pending = true;
        self.workspace.files.changes.error.clear();
    }
    // The changes tab always shows a worktree diff, like the web Git workspace.
    // A status from an earlier visit picks the file at once; the fresh status
    // reply only switches files when that one is no longer changed.
    pub(crate) fn open_known_change(&mut self) {
        let files = &self.workspace.files.changes.files;
        let target = files
            .iter()
            .find(|file| file.path == self.workspace.path)
            .or(files.first())
            .map(|file| (file.path.clone(), file.old_path.clone()));
        if let Some((path, old)) = target {
            self.read_diff(path, old, None);
        } else if self.workspace.detail != Detail::Empty {
            self.workspace
                .begin_detail(Detail::Empty, String::new(), None);
        }
    }
    pub(crate) fn workspace_files_status_failed(&mut self, message: String) {
        let changes = &mut self.workspace.files.changes;
        changes.pending = false;
        changes.ready = true;
        changes.error = message;
    }
    pub(crate) fn workspace_files_status(&mut self) {
        let result = self
            .workspace
            .files
            .changes
            .receive(self.workspace.status.clone());
        if let Err(error) = result {
            self.workspace_files_status_failed(error);
            return;
        }
        self.workspace
            .files
            .changes
            .reveal(&slash(&self.workspace.path));
        self.workspace.files.changes.rebuild();
        if self.workspace.tab == "changes"
            && matches!(
                self.workspace.detail,
                Detail::Empty | Detail::WorktreeReview
            )
        {
            let files = &self.workspace.files.changes.files;
            if !files.iter().any(|file| file.path == self.workspace.path) {
                let target = files
                    .first()
                    .map(|file| (file.path.clone(), file.old_path.clone()));
                if let Some((path, old)) = target {
                    self.read_diff(path, old, None);
                } else if self.workspace.detail == Detail::WorktreeReview {
                    self.workspace
                        .begin_detail(Detail::Empty, String::new(), None);
                }
            }
        }
    }
    pub(crate) fn workspace_files_ui(&mut self, ui: &mut Ui<'_>) {
        if self.workspace.cwd.is_empty() {
            ui.text(assets::t("changes.noFolder"))
                .text_sm()
                .muted()
                .w_fill();
            return;
        }
        let changes = self.workspace.tab == "changes";
        let selected = if matches!(self.workspace.detail, Detail::File { .. }) {
            self.workspace.file["path"]
                .as_str()
                .unwrap_or(&self.workspace.path)
        } else {
            &self.workspace.path
        };
        self.workspace.files.reveal(selected);
        if changes {
            self.workspace.files.changes.rebuild();
        } else {
            self.workspace.files.rebuild();
        }
        ui.global_key(
            if changes {
                "changed-files-browser"
            } else {
                "workspace-files-browser"
            },
            |ui| {
                // Web: a `border-b px-3 py-2` header above a `p-2` list.
                ui.column().fill().gap(0).children(|ui| {
                    ui.column().w_fill().px(12).py(8).gap(4).children(|ui| {
                        if changes {
                            self.changed_files_header(ui);
                        } else {
                            self.files_search_ui(ui);
                        }
                    });
                    ui.separator();
                    ui.column().fill().p(8).gap(4).children(|ui| {
                        if !changes && !self.workspace.files.term.is_empty() {
                            self.files_search_results(ui);
                        } else {
                            self.files_tree_rows(ui, changes);
                        }
                    });
                });
            },
        );
        if !changes {
            self.workspace_files_requests();
        }
    }
    fn changed_files_header(&mut self, ui: &mut Ui<'_>) {
        let changes = &self.workspace.files.changes;
        ui.text(assets::t("changes.workingTree").replace("{n}", &changes.files.len().to_string()))
            .text_sm()
            .font_weight(cpui::FontWeight::MEDIUM)
            .w_fill();
        if !changes.error.is_empty() {
            ui.text(&changes.error).text_sm().w_fill().selectable();
        }
    }
    // Web: the diff area says the tree is clean (`p-6 text-center text-sm`) or
    // shows a spinner until the first status arrives. Branch and refresh live in
    // the panel header.
    pub(crate) fn changes_empty_ui(&mut self, ui: &mut Ui<'_>) {
        let changes = &self.workspace.files.changes;
        ui.column().w_fill().p(24).items_center().children(|ui| {
            if !changes.ready && changes.error.is_empty() {
                ui.spinner().size(16);
            } else if changes.error.is_empty() && !changes.is_repo {
                ui.text(assets::t("git.notRepo")).text_size(14.).muted();
            } else if changes.error.is_empty() && changes.files.is_empty() {
                ui.text(assets::t("changes.clean")).text_size(14.).muted();
            }
        });
    }
    fn files_search_ui(&mut self, ui: &mut Ui<'_>) {
        let browser = &mut self.workspace.files;
        let mut open = None;
        let mut refresh = false;
        let expected_term = browser.term.clone();
        if browser.search_focused
            && ui.input().preedit.is_empty()
            && !browser.search_paths.is_empty()
            && browser.search_ready
        {
            if ui.take_key(cpui::Key::Down) {
                browser.active = (browser.active + 1).min(browser.search_paths.len() - 1);
                browser.top = Some(browser.active.saturating_sub(2));
            }
            if ui.take_key(cpui::Key::Up) {
                browser.active = browser.active.saturating_sub(1);
                browser.top = Some(browser.active.saturating_sub(2));
            }
            if ui.take_key(cpui::Key::Enter) {
                open = browser.search_paths.get(browser.active).cloned();
            }
        }
        // Web: a search icon, an unframed `text-sm` input and the Ctrl+P hint while
        // no file is open.
        let shortcut = !matches!(self.workspace.detail, Detail::File { .. });
        let (_, bar) = ui
            .row()
            .w_fill()
            .gap(8)
            .items_center()
            .children_with_response(|ui| {
                let muted = ui.theme().muted_foreground;
                let icon = assets::icon_color_at(ui, "search", false, muted, 16.);
                ui.image(&icon).size(16, 16);
                let response = ui
                    .text_input(&mut browser.query)
                    .unframed()
                    .max_length(256)
                    .w_fill()
                    .placeholder(assets::t("files.find"))
                    .aria_label(assets::t("files.find"))
                    .response();
                browser.search_focused = response.focused();
                if browser.focus_search {
                    ui.focus(&response);
                    browser.focus_search = false;
                }
                if !browser.query.is_empty() {
                    // Web has no clear button; at 20px it fits the row without growing it.
                    let mut theme = ui.theme();
                    theme.control_height_sm = 20.;
                    if ui.with_theme(theme, |ui| {
                        assets::button(ui, "x", assets::t("common.close"))
                    }) {
                        browser.query.clear();
                        ui.focus(&response);
                    }
                } else if shortcut {
                    ui.text("Ctrl+P").mono().text_size(11.).muted();
                }
            });
        ui.context_menu(&bar).children(|ui| {
            if assets::context_action(ui, "refresh-cw", assets::t("changes.refresh"), true, false) {
                refresh = true;
            }
            if assets::context_action(ui, "folder", assets::t("files.title"), true, false) {
                browser.expanded.clear();
                browser.expanded.insert(String::new());
                browser.query.clear();
                browser.dirty = true;
                browser.top = Some(0);
            }
        });
        let term = browser.query.trim().to_owned();
        if term != expected_term {
            open = None;
        }
        if term != browser.term {
            browser.term = term;
            browser.serial += 1;
            browser.search_serial = None;
            browser.search_ready = false;
            browser.search_paths.clear();
            browser.search_error.clear();
            browser.active = 0;
            browser.top = Some(0);
            browser.due =
                (!browser.term.is_empty()).then(|| Instant::now() + Duration::from_millis(45));
        }
        let request = if browser.due.is_some_and(|due| Instant::now() >= due) {
            browser.due = None;
            browser.serial += 1;
            browser.search_serial = Some(browser.serial);
            Some(Read::Search {
                epoch: browser.epoch,
                generation: browser.generation,
                serial: browser.serial,
                query: browser.term.clone(),
            })
        } else {
            None
        };
        if let Some(due) = browser.due {
            ui.request_repaint_after(due.saturating_duration_since(Instant::now()));
        }
        if let Some(read) = request {
            let Read::Search { query, .. } = &read else {
                unreachable!()
            };
            self.rpc(
                "fs.find",
                json!({"cwd":self.workspace.cwd,"query":query,"limit":100,"filesOnly":true}),
                Pending::WorkspaceFiles {
                    cwd: self.workspace.cwd.clone(),
                    read,
                },
            );
        }
        if let Some(path) = open {
            self.files_open(path, None);
        }
        if refresh {
            self.workspace_files_start();
        }
    }
    fn files_search_results(&mut self, ui: &mut Ui<'_>) {
        let browser = &mut self.workspace.files;
        // Web: a centered 16px spinner (`mx-auto my-4`), and `px-2 py-4 text-xs` messages.
        if !browser.search_ready {
            ui.row().w_fill().py(16).justify_center().children(|ui| {
                ui.spinner().size(16);
            });
        }
        if !browser.search_error.is_empty() {
            let error = assets::color(&assets::current_palette()["destructiveForeground"]);
            ui.column().w_fill().px(8).py(16).gap(8).children(|ui| {
                ui.text(&browser.search_error)
                    .text_sm()
                    .text_color(error)
                    .w_fill()
                    .selectable();
                if ui.button(assets::t("common.retry")).small().clicked() {
                    browser.search_error.clear();
                    browser.search_ready = false;
                    browser.due = Some(Instant::now());
                }
            });
        } else if browser.search_ready && browser.search_paths.is_empty() {
            ui.row().w_fill().px(8).py(16).children(|ui| {
                ui.text(assets::t("files.noMatches"))
                    .text_sm()
                    .muted()
                    .w_fill();
            });
        }
        let top = browser.top.take();
        let mut open = None;
        let list = ui
            .list(browser.search_paths.len())
            .row_height(48)
            .fill()
            .row_key(|index| &browser.search_paths[index])
            .show(|ui, index| {
                let path = &browser.search_paths[index];
                if file_result(ui, path, &browser.term, browser.active == index).clicked() {
                    open = Some(path.clone());
                }
            });
        if let Some(top) = top {
            ui.set_top_row(&list, top, 0.);
        }
        if let Some(path) = open {
            self.files_open(path, None);
        }
    }
    fn files_tree_rows(&mut self, ui: &mut Ui<'_>, changes: bool) {
        let browser = &self.workspace.files;
        let rows = if changes {
            &browser.changes.rows
        } else {
            &browser.rows
        };
        let mut action = None;
        let mut movement = None;
        let mut focused = false;
        let focus = browser.focus_row;
        let top = if changes {
            browser.changes.top
        } else {
            browser.top
        };
        let list = ui
            .list(rows.len())
            .estimated_row_height(if changes { 28 } else { 32 })
            .fill()
            .row_key(|index| (&rows[index].path, row_kind(&rows[index].kind)))
            .show(|ui, index| {
                let row = &rows[index];
                let change = row
                    .change
                    .and_then(|index| browser.changes.files.get(index));
                let response = file_row(
                    ui,
                    row,
                    selected_path(&browser.selected, &row.path),
                    change,
                    changes,
                );
                if response.clicked() {
                    action = Some(row.clone());
                }
                if focus == Some(index) {
                    ui.focus(&response);
                    ui.scroll_into_view(&response);
                    focused = true;
                }
                if ui.is_focused(&response) && ui.input().preedit.is_empty() {
                    if ui.take_key(cpui::Key::Down) {
                        movement = (index + 1..rows.len()).find(|index| actionable(&rows[*index]));
                    }
                    if ui.take_key(cpui::Key::Up) {
                        movement = (0..index).rev().find(|index| actionable(&rows[*index]));
                    }
                    if ui.take_key(cpui::Key::Home) {
                        movement = rows.iter().position(actionable);
                    }
                    if ui.take_key(cpui::Key::End) {
                        movement = rows.iter().rposition(actionable);
                    }
                    if ui.take_key(cpui::Key::Right)
                        && let Kind::Directory { open } = row.kind
                    {
                        if open {
                            movement = rows
                                .get(index + 1)
                                .filter(|next| next.depth > row.depth && actionable(next))
                                .map(|_| index + 1);
                        } else {
                            action = Some(row.clone());
                        }
                    }
                    if ui.take_key(cpui::Key::Left) {
                        if matches!(row.kind, Kind::Directory { open: true }) {
                            action = Some(row.clone());
                        } else {
                            movement = if changes {
                                browser.changes.parents[index]
                            } else {
                                browser.parents[index]
                            };
                        }
                    }
                }
            });
        if let Some(top) = top {
            ui.set_top_row(&list, top, 0.);
        }
        if changes {
            self.workspace.files.changes.top = None;
        } else {
            self.workspace.files.top = None;
        }
        if focused {
            self.workspace.files.focus_row = None;
        }
        if let Some(index) = movement {
            self.workspace.files.focus_row = Some(index);
            let top = Some(index.saturating_sub(2));
            if changes {
                self.workspace.files.changes.top = top;
            } else {
                self.workspace.files.top = top;
            }
            ui.request_repaint_after(Duration::ZERO);
        }
        if let Some(row) = action {
            match row.kind {
                Kind::Directory { open } => {
                    let browser = &mut self.workspace.files;
                    let folders = if changes {
                        &mut browser.changes.open
                    } else {
                        &mut browser.expanded
                    };
                    if open {
                        folders.remove(&row.path);
                    } else {
                        folders.insert(row.path.clone());
                    }
                    if changes {
                        browser.changes.dirty = true;
                    } else {
                        browser.clock += 1;
                        if let Some(dir) = browser.dirs.get_mut(&row.path) {
                            dir.used = browser.clock;
                        }
                        browser.dirty = true;
                        browser.prune();
                    }
                }
                Kind::File => {
                    let old = row
                        .change
                        .and_then(|index| self.workspace.files.changes.files.get(index))
                        .and_then(|file| file.old_path.clone());
                    self.files_open(row.path, if changes { Some(old) } else { None });
                }
                Kind::More => {
                    if let Some(dir) = self.workspace.files.dirs.get_mut(&row.path) {
                        dir.limit = dir.limit.saturating_add(PAGE);
                        self.workspace.files.dirty = true;
                    }
                }
                Kind::Error => {
                    if let Some(dir) = self.workspace.files.dirs.get_mut(&row.path) {
                        dir.error.clear();
                        dir.loaded = false;
                        self.workspace.files.dirty = true;
                    }
                }
                _ => {}
            }
        }
    }
    fn files_open(&mut self, path: String, change: Option<Option<String>>) {
        self.workspace.files.query.clear();
        self.workspace.files.term.clear();
        self.workspace.files.due = None;
        self.workspace.files.search_serial = None;
        self.workspace.files.reveal(&path);
        if let Some(old) = change {
            self.read_diff(path, old, None);
        } else {
            self.read_file(path);
        }
    }
}

fn file_result(ui: &mut Ui<'_>, path: &str, query: &str, selected: bool) -> cpui::Response {
    let (folder, name) = path.rsplit_once('/').unwrap_or((".", path));
    let theme = ui.theme();
    let response = ui.action_row(path, Some(selected), |ui, response| {
        let fill = if selected {
            theme
                .background
                .mix(theme.accent, if theme.is_dark() { 0.24 } else { 0.10 })
        } else if response.hovered() {
            theme.muted
        } else {
            theme.muted.alpha(0.)
        };
        ui.row()
            .w_fill()
            .h(46)
            .px(9)
            .gap(9)
            .items_center()
            .rounded(8)
            .bg(fill)
            .children(|ui| {
                let icon = assets::file_icon(ui, path, 16., 0.).unwrap_or_else(|| {
                    assets::icon_color_at(ui, "file", false, theme.muted_foreground, 16.)
                });
                ui.image(&icon).size(16, 16);
                ui.column().w_fill().justify_center().gap(2).children(|ui| {
                    let term = query.rsplit(['/', '\\']).next().unwrap_or(query);
                    crate::search::matched_label(ui, name, term, 13.);
                    ui.text(folder).text_size(11.).muted().w_fill().truncate();
                });
            });
    });
    ui.tooltip(&response, path);
    response
}

fn file_row(
    ui: &mut Ui<'_>,
    row: &Row,
    selected: bool,
    change: Option<&GitFileChange>,
    changes: bool,
) -> cpui::Response {
    // Web rows: files are h-8 px-2 gap-2 with nesting `ms-3 border-s ps-1` (17px a level);
    // changed files are h-7 px-1.5 gap-1.5 with `ms-3 border-s ps-0.5` (15px a level).
    let (height, step, pad, gap) = if changes {
        (28., 15., 6., 6.)
    } else {
        (32., 17., 8., 8.)
    };
    // Web folder placeholders: a 16px spinner with `my-4`, and an error as `px-2 py-3 space-y-2`
    // text over an xs outline retry button.
    let height = match row.kind {
        Kind::Loading => 48.,
        Kind::Error => 72.,
        _ => height,
    };
    let label = match row.kind {
        Kind::More => assets::t("files.more"),
        Kind::Loading => assets::t("common.loading"),
        Kind::Empty => assets::t("files.empty"),
        _ => row.name.as_str(),
    };
    let draw =
        |ui: &mut Ui<'_>, response: &cpui::Response| {
            let theme = ui.theme();
            let palette = assets::current_palette();
            let indent = (row.depth as f32 * step).min((ui.available_width() - 84.).max(0.));
            ui.row()
                .w_fill()
                .h(height)
                .gap(0)
                .items_center()
                .children(|ui| {
                    if indent > 0. {
                        ui.canvas(indent, height).paint(|p| {
                            for level in 0..row.depth {
                                let x = level as f32 * step + 12.5;
                                if x >= indent {
                                    break;
                                }
                                p.line((x, 0.), (x, height), 1., theme.border);
                            }
                        });
                    }
                    if row.kind == Kind::Loading {
                        ui.row().w_fill().h(height).center().children(|ui| {
                            ui.spinner().size(16);
                        });
                        return;
                    }
                    if row.kind == Kind::Error {
                        // The whole row is the retry control, so the button is only drawn.
                        let retry = if response.hovered() {
                            assets::color(&palette["accent"]).alpha(0.5)
                        } else {
                            theme.surface
                        };
                        ui.column()
                            .w_fill()
                            .h(height)
                            .px(pad)
                            .gap(8)
                            .justify_center()
                            .children(|ui| {
                                ui.text(label)
                                    .text_sm()
                                    .text_color(assets::color(&palette["destructiveForeground"]))
                                    .truncate()
                                    .w_fill();
                                ui.row()
                                    .h(24)
                                    .px(7)
                                    .items_center()
                                    .rounded(theme.radius_sm)
                                    .border(1, theme.border_strong)
                                    .bg(retry)
                                    .children(|ui| {
                                        ui.text(assets::t("common.retry")).text_sm();
                                    });
                            });
                        return;
                    }
                    if matches!(row.kind, Kind::Empty | Kind::More) {
                        ui.row()
                            .w_fill()
                            .h(height)
                            .px(pad)
                            .gap(gap)
                            .items_center()
                            .children(|ui| {
                                ui.text(label).text_sm().muted().truncate().w_fill();
                            });
                        return;
                    }
                    // Web marks the open file with the neutral `bg-accent`, never the primary colour.
                    let accent = assets::color(&palette["accent"]);
                    let fill = if selected {
                        accent
                    } else if response.hovered() {
                        accent.alpha(if changes { 1. } else { 0.6 })
                    } else {
                        accent.alpha(0.)
                    };
                    ui.row()
                        .w_fill()
                        .h(height)
                        .px(pad)
                        .gap(gap)
                        .items_center()
                        .rounded(theme.radius_sm)
                        .bg(fill)
                        .children(|ui| {
                            if let Kind::Directory { open } = row.kind {
                                let arrow = assets::icon_color_at(
                                    ui,
                                    if open {
                                        "chevron-down"
                                    } else {
                                        "chevron-right"
                                    },
                                    false,
                                    theme.muted_foreground,
                                    12.,
                                );
                                ui.image(&arrow).size(12, 12);
                            } else if change.is_none() && !changes {
                                // Web indents tree files by `ps-6`: 24px against the folder's 8px
                                // padding. Search results keep the plain row padding.
                                ui.text("").w(24. - pad - gap);
                            }
                            if let Some(file) = change {
                                let (status, color) = match file.status.as_str() {
                                    "added" => ("A", "successForeground"),
                                    "untracked" => ("U", "successForeground"),
                                    "deleted" => ("D", "errorForeground"),
                                    "renamed" => ("R", "infoForeground"),
                                    "modified" | "replaced" => ("M", "warningForeground"),
                                    _ => ("?", "mutedForeground"),
                                };
                                ui.text(status)
                                    .text_sm()
                                    .mono()
                                    .font_weight(cpui::FontWeight::SEMIBOLD)
                                    .text_color(assets::color(&palette[color]))
                                    .w(12);
                            } else {
                                let icon = assets::icon_color_at(
                                    ui,
                                    if matches!(row.kind, Kind::Directory { .. }) {
                                        "folder"
                                    } else {
                                        "file"
                                    },
                                    false,
                                    theme.muted_foreground,
                                    14.,
                                );
                                ui.image(&icon).size(14, 14);
                            }
                            {
                                let name = ui.text(&row.name).text_sm().truncate().w_fill();
                                if changes && row.kind == Kind::File {
                                    name.mono();
                                }
                            }
                            if let Some(file) = change {
                                if let Some(count) = file.additions.filter(|count| *count > 0) {
                                    ui.text(format!("+{count}")).text_sm().mono().text_color(
                                        assets::color(&palette["diffAdditionForeground"]),
                                    );
                                }
                                if let Some(count) = file.deletions.filter(|count| *count > 0) {
                                    ui.text(format!("−{count}")).text_sm().mono().text_color(
                                        assets::color(&palette["diffDeletionForeground"]),
                                    );
                                }
                            }
                        });
                });
        };
    let response = match row.kind {
        Kind::Directory { open } => ui.disclosure_row(label, Some(open), draw),
        Kind::Loading | Kind::Empty => ui.disclosure_row(label, None, draw),
        Kind::File => ui.action_row(label, Some(selected), draw),
        _ => ui.action_row(label, None, draw),
    };
    let tooltip = change
        .and_then(|file| file.old_path.as_ref())
        .map_or_else(|| row.path.clone(), |old| format!("{old} → {}", row.path));
    ui.tooltip(
        &response,
        if matches!(row.kind, Kind::Error) {
            &row.name
        } else {
            &tooltip
        },
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_selection_matches_normalized_paths() {
        for path in [
            "",
            "main.rs",
            "src/子目录/main.rs",
            r"src\子目录/main.rs",
            "src/main.RS",
        ] {
            for selected in ["", "main.rs", "src/子目录/main.rs", "src/main.rs"] {
                assert_eq!(selected_path(selected, path), selected == slash(path));
            }
        }
    }
    fn entry(name: &str, path: &str, directory: bool) -> Value {
        json!({"name":name,"path":path,"isDir":directory})
    }
    fn root(browser: &mut Browser, entries: Value) {
        browser.rebuild();
        let read = browser.requests().pop().expect("root request");
        browser.receive(read, Ok(entries));
        browser.rebuild();
    }
    #[test]
    fn directory_pages_keep_folders_before_files_and_reveal_a_selected_later_page() {
        let mut browser = Browser::default();
        browser.start(10);
        let mut entries = (0..300)
            .map(|i| entry(&format!("f{i:04}"), &format!("f{i:04}"), false))
            .collect::<Vec<_>>();
        entries.push(entry("folder", "folder", true));
        root(&mut browser, json!(entries));
        assert_eq!(browser.rows[0].path, "folder");
        assert_eq!(browser.rows.last().unwrap().kind, Kind::More);
        assert_eq!(
            browser
                .rows
                .iter()
                .filter(|row| row.kind == Kind::File)
                .count(),
            PAGE - 1
        );
        browser.reveal("f0299");
        browser.rebuild();
        assert!(browser.paths.contains_key("f0299"));
        assert!(browser.rows.iter().all(|row| row.kind != Kind::More));
        assert!(browser.top.is_some());
    }
    #[test]
    fn selecting_visible_files_reuses_both_trees_and_scrolls_each_to_its_own_row() {
        let mut browser = Browser::default();
        browser.start(10);
        let entries = (0..20)
            .map(|i| {
                let name = format!("f{i:02}");
                entry(&name, &name, false)
            })
            .collect::<Vec<_>>();
        root(&mut browser, json!(entries));
        browser
            .changes
            .receive(json!({
                "isRepo":true,"root":"C:/repo","branch":"main","dirty":true,
                "files":[
                    {"path":"f10","status":"modified","additions":1,"deletions":0},
                    {"path":"f19","status":"modified","additions":1,"deletions":0}
                ]
            }))
            .unwrap();
        browser.changes.rebuild();
        for (path, top) in [("f19", 17), ("f10", 8)] {
            browser.reveal(path);
            assert!(!browser.dirty && !browser.changes.dirty);
            assert_eq!(browser.top, Some(top));
            assert_eq!(browser.changes.top, Some(0));
        }
        browser.dirty = true;
        browser.changes.dirty = true;
        browser.reveal("f19");
        assert!(browser.reveal_selected && browser.changes.reveal);
    }
    #[test]
    fn lazy_directory_reads_are_bounded_and_do_not_rescan_when_nothing_changed() {
        let mut browser = Browser::default();
        browser.start(1);
        root(
            &mut browser,
            json!(
                (0..8)
                    .map(|i| entry(&format!("d{i}"), &format!("d{i}"), true))
                    .collect::<Vec<_>>()
            ),
        );
        for i in 0..8 {
            browser.expanded.insert(format!("d{i}"));
        }
        browser.dirty = true;
        browser.rebuild();
        let reads = browser.requests();
        assert_eq!(reads.len(), READS);
        assert!(browser.requests().is_empty());
        browser.receive(reads[0].clone(), Ok(json!([])));
        browser.rebuild();
        assert_eq!(browser.requests().len(), 1);
    }
    #[test]
    fn refreshing_the_same_workspace_rejects_an_old_directory_result() {
        let mut browser = Browser::default();
        browser.start(7);
        browser.rebuild();
        let old = browser.requests().pop().unwrap();
        browser.start(7);
        browser.rebuild();
        let current = browser.requests().pop().unwrap();
        browser.receive(old, Ok(json!([entry("old", "old", false)])));
        assert!(!browser.dirs[""].loaded);
        browser.receive(current, Ok(json!([entry("current", "current", false)])));
        browser.rebuild();
        assert_eq!(browser.rows[0].path, "current");
    }
    #[test]
    fn mismatched_directory_entries_require_explicit_retry_without_a_busy_loop() {
        let mut browser = Browser::default();
        browser.start(1);
        root(&mut browser, json!([entry("escape", "../escape", false)]));
        assert!(!browser.dirs[""].loaded);
        assert!(!browser.dirs[""].error.is_empty());
        assert!(browser.requests().is_empty());
        assert!(browser.rows.iter().any(|row| row.kind == Kind::Error));
        browser.dirs.get_mut("").unwrap().error.clear();
        browser.dirty = true;
        browser.rebuild();
        assert_eq!(browser.requests().len(), 1);
    }
    #[cfg(windows)]
    #[test]
    fn search_files_show_basename_and_path_in_both_themes() {
        struct Page(bool);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let prefs = json!({"themeId":"default","language":"zh"});
                assets::set_current(&prefs, self.0);
                let theme = assets::theme(&prefs, self.0);
                ui.with_theme(theme, |ui| {
                    ui.column()
                        .fill()
                        .p(8)
                        .gap(2)
                        .bg(theme.background)
                        .children(|ui| {
                            for (i, path) in [
                                "src/storage/nas.rs",
                                "deploy/dev/nas.conf",
                                "config/网络服务/nas.yaml",
                                "tests/integration/remote/nas_check.rs",
                            ]
                            .iter()
                            .enumerate()
                            {
                                file_result(ui, path, "nas", i == 0);
                            }
                        });
                });
            }
        }
        for dark in [false, true] {
            let mut d = crate::test_driver::Driver::with_size(Page(dark), 325., 220.);
            for _ in 0..3 {
                d.frame();
            }
            crate::render_tests::save(&d.r, if dark { "files-dark" } else { "files-light" });
            assert!(
                d.node(cpui::accesskit::Role::Button, "src/storage/nas.rs")
                    .bounds()
                    .unwrap()
                    .height()
                    >= 46.
            );
        }
    }

    #[test]
    fn search_receipts_preserve_the_newer_query_and_its_pending_state() {
        let mut browser = Browser::default();
        browser.start(5);
        browser.term = "new".into();
        browser.search_serial = Some(20);
        let old = Read::Search {
            epoch: 5,
            generation: browser.generation,
            serial: 19,
            query: "old".into(),
        };
        browser.receive(old, Err("late failure".into()));
        assert_eq!(browser.search_serial, Some(20));
        assert!(browser.search_error.is_empty());
        let new = Read::Search {
            epoch: 5,
            generation: browser.generation,
            serial: 20,
            query: "new".into(),
        };
        browser.receive(new, Ok(json!({"paths":["src/new.rs","../invalid"]})));
        assert_eq!(browser.search_paths, ["src/new.rs"]);
        assert!(browser.search_ready);
    }
    #[test]
    fn collapsed_directory_cache_is_bounded_without_evicting_the_working_set() {
        let mut browser = Browser::default();
        browser.start(1);
        browser.expanded.insert("visible".into());
        browser.dirs.insert(
            "visible".into(),
            Directory {
                loaded: true,
                ..Default::default()
            },
        );
        for i in 0..100 {
            browser.dirs.insert(
                format!("d{i:03}"),
                Directory {
                    used: i,
                    loaded: true,
                    ..Default::default()
                },
            );
        }
        browser.prune();
        assert_eq!(browser.dirs.len(), CACHE_DIRECTORIES);
        assert!(browser.dirs.contains_key("visible"));
        assert!(browser.dirs.contains_key(""));
        for i in 0..100 {
            let path = format!("open{i:03}");
            browser.expanded.insert(path.clone());
            browser.dirs.insert(path, Directory::default());
        }
        browser.prune();
        assert!((0..100).all(|i| browser.dirs.contains_key(&format!("open{i:03}"))));
    }
    #[test]
    fn changed_files_compact_deep_paths_without_recursion_or_copied_prefix_nodes() {
        let mut changes = Changes::default();
        let prefix = std::iter::repeat_n("nested", 2000)
            .collect::<Vec<_>>()
            .join("/");
        let path = format!("{prefix}/file.rs");
        changes.receive(json!({"isRepo":true,"root":"C:/repo","branch":"main","dirty":true,"files":[{"path":path,"status":"renamed","oldPath":"old.rs","additions":2,"deletions":1}]})).unwrap();
        changes.reveal(&path);
        changes.rebuild();
        assert_eq!(changes.nodes.len(), 2001);
        assert_eq!(changes.rows.len(), 2);
        assert_eq!(changes.rows[0].name, prefix);
        assert_eq!(changes.rows[1].path, path);
        assert_eq!(changes.parents, [None, Some(0)]);
        assert_eq!(changes.files[0].old_path.as_deref(), Some("old.rs"));
    }
    #[test]
    fn the_changes_tab_replaces_an_open_file_with_a_known_diff_at_once() {
        let mut app = Conversation::default();
        app.workspace.cwd = "C:/repo".into();
        app.workspace.status = json!({"isRepo":true,"root":"C:/repo","branch":"main","dirty":true,"files":[
            {"path":"a.rs","status":"modified","additions":1,"deletions":0},
            {"path":"b.rs","status":"modified","additions":1,"deletions":0}]});
        app.workspace_files_status();
        app.read_file("b.rs".into());
        app.show_workspace_at("changes", "C:/repo".into());
        assert_eq!(app.workspace.detail, Detail::WorktreeReview);
        assert_eq!(app.workspace.path, "b.rs");
        app.read_file("c.rs".into());
        app.show_workspace_at("changes", "C:/repo".into());
        assert_eq!(app.workspace.path, "a.rs");
        let mut empty = Conversation::default();
        empty.workspace.cwd = "C:/repo".into();
        empty.read_file("c.rs".into());
        empty.show_workspace_at("changes", "C:/repo".into());
        assert_eq!(empty.workspace.detail, Detail::Empty);
    }
    #[test]
    fn a_compacted_child_navigates_left_to_its_displayed_parent() {
        let mut changes = Changes::default();
        changes
            .receive(
                json!({"isRepo":true,"root":"C:/repo","branch":null,"dirty":true,"files":[
            {"path":"a/b/root.rs","status":"modified","additions":null,"deletions":null},
            {"path":"a/b/x/y/child.rs","status":"added","additions":1,"deletions":0}]}),
            )
            .unwrap();
        changes.reveal("a/b/x/y/child.rs");
        changes.rebuild();
        assert_eq!(
            changes
                .rows
                .iter()
                .map(|row| row.name.as_str())
                .collect::<Vec<_>>(),
            ["a/b", "x/y", "child.rs", "root.rs"]
        );
        assert_eq!(changes.parents, [None, Some(0), Some(1), Some(0)]);
    }
    #[cfg(windows)]
    #[test]
    fn tree_selection_uses_the_neutral_accent_and_nesting_draws_a_guide_in_light_and_dark() {
        struct Page(bool);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let prefs = json!({"themeId":"default"});
                assets::set_current(&prefs, self.0);
                let theme = assets::theme(&prefs, self.0);
                ui.with_theme(theme, |ui| {
                    ui.column()
                        .fill()
                        .gap(0)
                        .bg(theme.background)
                        .children(|ui| {
                            for (name, selected) in [("open.rs", true), ("other.rs", false)] {
                                let row = Row {
                                    path: format!("src/{name}"),
                                    name: name.into(),
                                    depth: 1,
                                    kind: Kind::File,
                                    change: None,
                                };
                                file_row(ui, &row, selected, None, false);
                            }
                        });
                });
            }
        }
        let near = |pixel: u32, color: cpui::Color| {
            let channels = [(pixel >> 16) & 255, (pixel >> 8) & 255, pixel & 255];
            channels
                .iter()
                .zip([color.r, color.g, color.b])
                .all(|(&have, want)| (have as f32 - want * 255.).abs() <= 2.)
        };
        for dark in [false, true] {
            let mut d = crate::test_driver::Driver::with_size(Page(dark), 320., 120.);
            d.frame();
            let theme = assets::theme(&json!({"themeId":"default"}), dark);
            let accent = assets::color(&assets::current_palette()["accent"]);
            let image = d.r.snapshot();
            let pixel = |name: &str, x: f64| {
                let bounds = d
                    .node(cpui::accesskit::Role::Button, name)
                    .bounds()
                    .unwrap();
                let y = ((bounds.y0 + bounds.y1) / 2.) as usize;
                let x = if x < 0. { bounds.x1 + x } else { bounds.x0 + x };
                image.pixels[y * image.width as usize + x as usize]
            };
            let selected = pixel("open.rs", -4.);
            assert!(
                near(selected, accent) && !near(selected, theme.accent),
                "dark={dark}: the open file must use Web's neutral bg-accent, not the primary colour: {selected:08x}"
            );
            assert!(
                near(pixel("other.rs", -4.), theme.background),
                "dark={dark}: other rows stay on the panel background"
            );
            assert!(
                near(pixel("other.rs", 12.), theme.border),
                "dark={dark}: a nested row shows Web's border-s guide at 12px"
            );
        }
    }
}
