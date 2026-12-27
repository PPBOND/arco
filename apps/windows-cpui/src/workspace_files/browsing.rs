use super::*;
enum Frame<'a> {
    Directory(&'a str, usize, bool),
    Entry(&'a FsEntry, usize),
    More(&'a str, usize),
}
fn enqueue_directory<'a>(
    stack: &mut Vec<Frame<'a>>,
    rows: &mut Vec<Row>,
    dir: Option<&'a Directory>,
    path: &'a str,
    nested: usize,
) {
    let placeholder = |name: &str, kind| Row {
        path: path.to_owned(),
        depth: nested,
        kind,
        name: name.to_owned(),
        change: None,
    };
    let Some(dir) = dir else {
        rows.push(placeholder(assets::t("common.loading"), Kind::Loading));
        return;
    };
    if !dir.error.is_empty() {
        rows.push(placeholder(&dir.error, Kind::Error));
    } else if !dir.loaded {
        rows.push(placeholder(assets::t("common.loading"), Kind::Loading));
    } else if dir.entries.is_empty() {
        rows.push(placeholder(assets::t("files.empty"), Kind::Empty));
    } else {
        if dir.entries.len() > dir.limit {
            stack.push(Frame::More(path, nested));
        }
        for entry in dir.entries.iter().take(dir.limit).rev() {
            stack.push(Frame::Entry(entry, nested));
        }
    }
}

impl Browser {
    pub(crate) fn status_pending(&self) -> bool {
        self.changes.pending
    }

    pub(in crate::workspace) fn deleted(&self, path: &str) -> bool {
        self.changes.deleted.contains(path)
    }

    pub(super) fn start(&mut self, epoch: u64) {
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

    pub(super) fn reveal(&mut self, path: &str) {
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

    pub(super) fn rebuild(&mut self) {
        if !self.dirty {
            return;
        }
        self.rows.clear();
        self.paths.clear();
        let mut stack = vec![Frame::Directory("", 0, true)];
        while let Some(frame) = stack.pop() {
            match frame {
                Frame::Directory(path, depth, root) => {
                    if !root {
                        let open = self.expanded.contains(path);
                        self.paths.insert(path.to_owned(), self.rows.len());
                        self.rows.push(Row {
                            path: path.to_owned(),
                            name: path.rsplit('/').next().unwrap_or(path).to_owned(),
                            depth,
                            kind: Kind::Directory { open },
                            change: None,
                        });
                        if !open {
                            continue;
                        }
                    }
                    enqueue_directory(
                        &mut stack,
                        &mut self.rows,
                        self.dirs.get(path),
                        path,
                        depth + usize::from(!root),
                    );
                }
                Frame::Entry(entry, depth) if entry.is_dir => {
                    stack.push(Frame::Directory(&entry.path, depth, false))
                }
                Frame::Entry(entry, depth) => {
                    self.paths.insert(entry.path.clone(), self.rows.len());
                    self.rows.push(Row {
                        path: entry.path.clone(),
                        name: entry.name.clone(),
                        depth,
                        kind: Kind::File,
                        change: None,
                    });
                }
                Frame::More(path, depth) => {
                    self.rows.push(Row {
                        path: path.to_owned(),
                        name: assets::t("files.more").to_owned(),
                        depth,
                        kind: Kind::More,
                        change: None,
                    });
                }
            }
        }
        self.finish_rebuild();
    }

    fn finish_rebuild(&mut self) {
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

    pub(super) fn visible(&self, path: &str) -> bool {
        self.expanded.contains(path) && parents(path).all(|path| self.expanded.contains(path))
    }

    pub(super) fn prune(&mut self) {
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

    pub(super) fn requests(&mut self) -> Vec<Read> {
        if !std::mem::take(&mut self.request_dirty) {
            return Vec::new();
        }
        let pending = self
            .dirs
            .values()
            .filter(|dir| dir.pending.is_some())
            .count();
        let mut result = Vec::new();
        let root = self.expanded.contains("").then_some("");
        let open = self.rows.iter().filter_map(|row| {
            matches!(row.kind, Kind::Directory { open: true }).then_some(row.path.as_str())
        });
        for path in root.into_iter().chain(open) {
            if result.len() + pending >= READS {
                break;
            }
            if self
                .dirs
                .get(path)
                .is_some_and(|dir| dir.loaded || dir.pending.is_some() || !dir.error.is_empty())
            {
                continue;
            }
            let dir = self.dirs.entry(path.to_owned()).or_default();
            self.serial += 1;
            self.clock += 1;
            dir.pending = Some(self.serial);
            dir.used = self.clock;
            result.push(Read::Directory {
                epoch: self.epoch,
                generation: self.generation,
                serial: self.serial,
                path: path.to_owned(),
            });
        }
        result
    }

    pub(super) fn receive(&mut self, read: Read, result: Result<Value, String>) {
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
                    Ok(mut entries) => {
                        for entry in &mut entries {
                            if entry.path.contains('\\') {
                                entry.path = slash(&entry.path);
                            }
                        }
                        let mut seen = HashSet::new();
                        if entries.iter().any(|entry| {
                            !relative(&entry.path)
                                || parent(&entry.path) != path
                                || !seen.insert(entry.path.as_str())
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
                self.receive_search(result);
            }
        }
    }

    fn receive_search(&mut self, result: Result<Value, String>) {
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
