use super::*;
use crate::application::WorkspaceRequest;
use crate::instance::ScopedKey;

impl Conversation {
    pub(crate) fn workspace_files_start(&mut self) {
        self.workspace.files.start(self.workspace.revision);
        if !self.workspace.cwd.is_empty() {
            // Directory browsing doesn't need a repository scan.
            self.workspace.files.changes.pending = false;
            if matches!(
                self.workspace.detail,
                Detail::File { .. } | Detail::WorktreeReview
            ) {
                self.request_workspace_status();
            }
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

    pub(super) fn workspace_files_requests(&mut self) {
        self.workspace.files.rebuild();
        for read in self.workspace.files.requests() {
            let Read::Directory { path, .. } = &read else {
                continue;
            };
            self.rpc(
                "workspace.listFiles",
                json!({"cwd":self.workspace.cwd,"path":path}),
                Pending::Workspace(WorkspaceRequest::WorkspaceFiles {
                    cwd: self.workspace.cwd.clone(),
                    read,
                }),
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
        if self.workspace.side_paused {
            return;
        }
        if self.workspace.tab == "changes"
            && matches!(
                self.workspace.detail,
                Detail::Empty | Detail::WorktreeReview
            )
        {
            let files = &self.workspace.files.changes.files;
            if let Some(file) = files.iter().find(|file| file.path == self.workspace.path) {
                if file.old_path != self.workspace.old_path {
                    // The destination can survive an unstage or a different rename.
                    // Keep any draft, but never attach it to a different source.
                    let old = file.old_path.clone();
                    self.workspace.old_path = old;
                    self.workspace.detail_revision += 1;
                    self.workspace.note_blocked = self.workspace.selection.is_some();
                    self.workspace.context_pending = false;
                    self.workspace.context_rows = 0;
                    self.workspace.patch = Default::default();
                    self.workspace.review = Value::Null;
                    self.workspace.gaps.clear();
                    self.workspace.note_marks = Default::default();
                    self.workspace.error.clear();
                    self.workspace_fetch("workspace.gitReview",
                        json!({"cwd":self.workspace.cwd,"path":self.workspace.path,"oldPath":self.workspace.old_path}),
                        "workspace:review");
                }
            } else {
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
        ui.scoped_key(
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

    pub(super) fn changed_files_header(&mut self, ui: &mut Ui<'_>) {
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
            if self.workspace.cwd.is_empty() {
                ui.text(assets::t("changes.noFolder")).text_sm().muted();
            } else if !changes.error.is_empty() && self.workspace.side_hidden {
                ui.text(&changes.error).text_sm().w_fill().selectable();
            } else if !changes.ready && changes.error.is_empty() {
                crate::activity::loading(ui, 16.);
            } else if changes.error.is_empty() && !changes.is_repo {
                ui.text(assets::t("git.notRepo")).text_size(14.).muted();
            } else if changes.error.is_empty() && changes.files.is_empty() {
                ui.text(assets::t("changes.clean")).text_size(14.).muted();
            }
        });
    }
}
