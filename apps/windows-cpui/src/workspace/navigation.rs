use super::{Conversation, Detail, FileTarget, Pending, Ui, Value, Workspace, json};
use crate::application::WorkspaceRequest;
#[cfg(windows)]
use crate::workspace_watch::Changed;

impl Conversation {
    pub(crate) fn pause_workspace_for_side(&mut self) {
        if self.workspace.open && self.workspace.turn.is_none() {
            self.workspace.side_paused = true;
            #[cfg(windows)]
            {
                self.workspace.watcher = Default::default();
                self.workspace.refresh_pending = false;
                self.workspace.refresh_detail = false;
            }
        }
    }

    pub(super) fn resume_workspace_after_side(&mut self) {
        self.workspace.side_paused = false;
        if let Some((revision, value)) = self.workspace.deferred_trace.take() {
            self.workspace_reply("workspace:trace", revision, value);
        }
    }

    #[cfg(windows)]
    pub(crate) fn watch_workspace(&mut self, ui: &mut Ui<'_>, regained: bool) {
        if !self.workspace.open || self.workspace.turn.is_some() {
            self.workspace.watcher = Default::default();
            self.workspace.refresh_pending = false;
            self.workspace.refresh_detail = false;
            self.workspace.side_paused = false;
            self.workspace.deferred_trace = None;
            return;
        }
        if self.workspace.side_paused
            && (self.side_open() || self.child.visible() || self.product.settings_page.is_some())
        {
            return;
        }
        // An editor in the foreground may be saving the Markdown we are previewing.
        if !self.product.connected || (!ui.window_focused() && !self.workspace.markdown_open()) {
            return;
        }
        let root = self.workspace.status["root"]
            .as_str()
            .unwrap_or(&self.workspace.cwd);
        let unwatched = root.is_empty() && self.workspace.side_paused;
        let remote = self.remote_files();
        let changed = self
            .workspace
            .watcher
            .poll(root, remote, ui)
            .or_else(|| unwatched.then(Changed::everything));
        self.workspace_watch_update(changed, regained);
    }

    #[cfg(windows)]
    pub(super) fn workspace_watch_update(&mut self, changed: Option<Changed>, regained: bool) {
        if self.workspace.side_paused {
            // The new watch reports a change when registration finishes. Read after registration
            // so the catch-up covers everything while the panel was hidden.
            if self.side_open() || changed.is_none() {
                return;
            }
            self.resume_workspace_after_side();
        }
        if let Some(changed) = &changed {
            self.workspace.forget_touched(changed);
            // A build or another file's save leaves the text on show alone.
            if self.workspace.detail_touched(changed) {
                self.workspace.refresh_detail = true;
                self.workspace.file_outdated = true;
            }
        }
        self.workspace.refresh_detail |= regained;
        self.workspace.refresh_pending |= changed.is_some() || regained;
        if !self.workspace.refresh_pending {
            return;
        }
        // Keep the last read in flight useful during a burst of saves. Its
        // reply wakes the next frame and a single refresh picks up the tail.
        if self.product.pending.values().any(|request| match request {
            Pending::Data(
                key @ ("workspace:status" | "workspace:review" | "workspace:file"),
                generation,
                _,
            ) => *generation == self.workspace.request_revision(key),
            Pending::Workspace(WorkspaceRequest::ReviewNote { generation, .. }) => {
                *generation == self.workspace.detail_revision
            }
            _ => false,
        }) {
            return;
        }
        self.workspace.refresh_pending = false;
        self.refresh_workspace_lists();
        if std::mem::take(&mut self.workspace.refresh_detail) {
            self.refresh_shown_detail();
        }
    }
    pub(super) fn status_in_flight(&self) -> bool {
        self.product.pending.values().any(|pending| matches!(pending,
            Pending::Data("workspace:status", generation, _) if *generation == self.workspace.revision))
    }

    pub(crate) fn request_workspace_status(&mut self) {
        if self.workspace.turn.is_some() || self.workspace.cwd.is_empty() || self.status_in_flight()
        {
            return;
        }
        self.workspace_files_status_start();
        self.workspace_fetch(
            "workspace.gitStatus",
            json!({"cwd":self.workspace.cwd}),
            "workspace:status",
        );
    }

    fn refresh_status_if_needed(&mut self) {
        if self.workspace.tab == "files" && self.workspace.detail == Detail::Empty {
            self.workspace.status = Value::Null;
            return;
        }
        #[cfg(windows)]
        if self.status_in_flight() {
            self.workspace.refresh_pending = true;
            return;
        }
        self.request_workspace_status();
    }

    pub(super) fn workspace_fetch(
        &mut self,
        method: &'static str,
        params: Value,
        key: &'static str,
    ) {
        if matches!(key, "workspace:file" | "workspace:review")
            && self.workspace.preparing.is_none()
        {
            self.workspace.saved_notes = 0;
        }
        if key == "workspace:log" {
            self.workspace.log.begin(
                params["start"].as_u64().unwrap_or(0) as usize,
                crate::git_history::Lanes {
                    start: params["laneStart"]
                        .as_u64()
                        .unwrap_or(0)
                        .min(u16::MAX as u64) as u16,
                    count: params["laneCount"].as_u64().unwrap_or(0).min(64) as u16,
                },
            );
        }
        let revision = self.product.revisions.entry(key).or_default();
        *revision += 1;
        let revision = *revision;
        self.rpc(
            method,
            params,
            Pending::Data(key, self.workspace.request_revision(key), revision),
        );
    }
    pub(crate) fn show_workspace(&mut self, tab: &str) {
        let cwd = self
            .product
            .thread
            .as_ref()
            .and_then(|t| t.cwd.clone())
            .unwrap_or_else(|| self.product.cwd.clone());
        self.show_workspace_at(tab, cwd);
    }
    pub(crate) fn show_workspace_at(&mut self, tab: &str, cwd: String) {
        self.panel_picker = false;
        if self.side_open() {
            self.park_side_chat();
        }
        self.close_child();
        let revision = self.workspace.revision + 1;
        let detail_revision = self.workspace.detail_revision + 1;
        if self.workspace.turn.is_some() || cwd != self.workspace.cwd {
            self.workspace = Workspace {
                detail_revision,
                parked_notes: self.workspace.take_notes(),
                ..Workspace::default()
            };
        } else if matches!(self.workspace.detail, Detail::File { .. }) {
            self.ensure_preview_owner();
        } else if self.workspace.preview_thread != self.selected {
            self.sync_preview_owner();
        }
        if self.workspace.tab != tab {
            // The changes sidebar lists files; history uses it for commit details.
            self.workspace.side_hidden = false;
        }
        self.workspace.open = true;
        self.workspace.revision = revision;
        self.workspace.find_pending = false;
        self.workspace.find_error.clear();
        self.workspace.cwd = cwd;
        self.workspace.tab = tab.into();
        self.workspace.error.clear();
        match tab {
            "files" => {
                self.workspace_files_start();
                if self.file_history_open() {
                    self.history(true);
                }
            }
            "changes" => {
                self.request_workspace_status();
                if self.workspace.detail != Detail::WorktreeReview {
                    self.open_known_change();
                }
            }
            "history" | "graph" => {
                self.history(false);
                self.request_workspace_status();
            }
            _ => {}
        }
    }
    pub(super) fn history(&mut self, file: bool) {
        // A scope change supersedes the finder and log, but not status or
        // the directory reads which belong to the same workspace.
        *self
            .product
            .revisions
            .entry("workspace:find-commit")
            .or_default() += 1;
        self.workspace.find_pending = false;
        self.workspace.find_error.clear();
        self.workspace.history_path = file.then(|| {
            self.workspace
                .repo_file_path()
                .unwrap_or_else(|| self.workspace.path.clone())
        });
        self.workspace.log.reset();
        self.workspace.lane = 0;
        self.workspace.graph_vertical = None;
        self.workspace.graph_remainder = 0.;
        self.workspace.graph_reveal = None;
        self.workspace_fetch(
            "workspace.gitLog",
            json!(self.workspace.log_params(0)),
            "workspace:log",
        );
    }
    pub(crate) fn read_file(&mut self, path: String) {
        self.workspace.preview_history = None;
        self.open_file_target(FileTarget::File { path, blame: false });
    }
    pub(super) fn open_file_target(&mut self, target: FileTarget) {
        self.workspace.origin = None;
        if matches!(target, FileTarget::File { .. })
            || self.workspace.preview_thread != self.selected
        {
            self.sync_preview_owner();
        }
        match target {
            FileTarget::File { path, blame } => {
                if self.workspace.status.is_null() {
                    self.request_workspace_status();
                }
                self.workspace
                    .begin_detail(Detail::File { blame }, path, None);
                // Blame needs the current text at once, so only a plain view starts from memory.
                if !blame {
                    self.workspace.restore_file();
                }
                self.request_file_preview();
            }
            FileTarget::Review { path, old } => {
                self.workspace
                    .begin_detail(Detail::WorktreeReview, path, old);
                let mut params = json!({"cwd":self.workspace.cwd,"path":self.workspace.path,"oldPath":self.workspace.old_path});
                // Like the web view, show the last result at once and let the core
                // confirm its snapshot instead of resending unchanged rows.
                if let Some(snapshot) = self.workspace.restore_review() {
                    params["knownSnapshot"] = snapshot;
                }
                self.workspace_fetch("workspace.gitReview", params, "workspace:review");
            }
        }
    }
    pub(super) fn read_diff(&mut self, path: String, old: Option<String>, commit: Option<String>) {
        if let Some(id) = commit {
            if self.workspace.preview_thread != self.selected {
                self.sync_preview_owner();
            }
            self.workspace
                .begin_detail(Detail::CommitDiff(id.clone()), path, old);
            self.workspace_fetch("workspace.gitCommitDiff",json!({"cwd":self.workspace.cwd,"path":self.workspace.path,"oldPath":self.workspace.old_path,"id":id}),"workspace:commit-diff");
        } else {
            self.open_file_target(FileTarget::Review { path, old });
        }
    }
    pub(crate) fn open_commit(&mut self, id: String) {
        if id.is_empty() {
            return;
        }
        if let Some(target) = self.workspace.file_target() {
            self.workspace.origin = Some(target);
        }
        self.workspace
            .begin_detail(Detail::Commit(id.clone()), String::new(), None);
        self.workspace_fetch(
            "workspace.gitCommit",
            json!({"cwd":self.workspace.cwd,"id":id}),
            "workspace:commit",
        );
    }
    pub(super) fn back_detail(&mut self) {
        match self.workspace.detail.clone() {
            Detail::CommitDiff(id) => {
                self.workspace
                    .begin_detail(Detail::Commit(id.clone()), String::new(), None);
                if self.workspace.commit.is_null() {
                    self.workspace_fetch(
                        "workspace.gitCommit",
                        json!({"cwd":self.workspace.cwd,"id":id}),
                        "workspace:commit",
                    );
                }
            }
            Detail::Commit(_) => {
                if let Some(target) = self.workspace.origin.take() {
                    self.open_file_target(target);
                } else {
                    self.workspace
                        .begin_detail(Detail::Empty, String::new(), None);
                }
            }
            Detail::File { .. } | Detail::WorktreeReview => {
                self.workspace
                    .begin_detail(Detail::Empty, String::new(), None);
            }
            _ => {}
        }
    }
    pub(crate) fn refresh_workspace_after_history(&mut self, cwd: &str) {
        if self.workspace.side_paused
            || crate::sidebar::path_key(cwd) != crate::sidebar::path_key(&self.workspace.cwd)
        {
            return;
        }
        self.workspace.recent_files.clear();
        self.workspace_files_invalidate();
        self.refresh_status_if_needed();
        if matches!(
            self.workspace.detail,
            Detail::File { .. } | Detail::WorktreeReview
        ) {
            self.reload_detail();
        }
    }
    /// A turn that ended in the open folder may have changed it, so its file list, Git status
    /// and the file or change shown are read again. A file keeps its view and scroll position
    /// until the new text arrives.
    pub(crate) fn refresh_workspace_after_turn(&mut self, cwd: Option<&str>) {
        let Some(cwd) = cwd else {
            return;
        };
        if !self.workspace.open
            || self.workspace.side_paused
            || crate::sidebar::path_key(cwd) != crate::sidebar::path_key(&self.workspace.cwd)
        {
            return;
        }
        self.refresh_open_workspace();
    }

    pub(super) fn refresh_open_workspace(&mut self) {
        self.refresh_workspace_lists();
        self.refresh_shown_detail();
    }

    fn refresh_workspace_lists(&mut self) {
        self.workspace_files_invalidate();
        self.refresh_status_if_needed();
        if self.file_history_open() || matches!(self.workspace.tab.as_str(), "history" | "graph") {
            self.workspace.log.revalidate();
        }
    }

    fn refresh_shown_detail(&mut self) {
        match self.workspace.detail {
            Detail::File { .. } => {
                self.sync_preview_owner();
                self.request_file_preview();
            }
            Detail::WorktreeReview => self.workspace_fetch("workspace.gitReview",
                json!({"cwd":self.workspace.cwd,"path":self.workspace.path,"oldPath":self.workspace.old_path,
                    "knownSnapshot":self.workspace.review["snapshot"]}), "workspace:review"),
            _ => {}
        }
    }
    pub(super) fn reload_detail(&mut self) {
        match self.workspace.detail.clone() {
            Detail::File { .. } | Detail::WorktreeReview => {
                if let Some(target) = self.workspace.file_target() {
                    // An explicit reload shows nothing from before it.
                    self.workspace.file_outdated = true;
                    self.workspace.forget_current_file();
                    self.open_file_target(target);
                }
            }
            Detail::Commit(id) => self.open_commit(id),
            Detail::CommitDiff(id) => self.read_diff(
                self.workspace.path.clone(),
                self.workspace.old_path.clone(),
                Some(id),
            ),
            Detail::Empty => {}
        }
    }
    pub(super) fn request_blame(&mut self) {
        self.request_blame_range(0, 200);
    }
    // Blame walks history back to where each line began, which can take most of a second in a
    // large, old file. A file the user stays on is blamed in the background, so turning blame on
    // reads the core's cache, or waits only for the rest of a walk already under way.
    pub(super) fn prefetch_blame(&mut self, ui: &mut Ui<'_>) {
        if let Some(wait) = self.prefetch_blame_at(std::time::Instant::now()) {
            ui.request_repaint_after(wait);
        }
    }
    /// Sends the prefetch once it is due; otherwise returns how long to wait.
    pub(super) fn prefetch_blame_at(
        &mut self,
        now: std::time::Instant,
    ) -> Option<std::time::Duration> {
        if self.workspace.side_paused {
            return None;
        }
        let (generation, due) = self.workspace.blame_prefetch?;
        if generation != self.workspace.detail_revision
            || self.workspace.detail != (Detail::File { blame: false })
        {
            self.workspace.blame_prefetch = None;
            return None;
        }
        if due > now {
            return Some(due - now);
        }
        self.workspace.blame_prefetch = None;
        let path = self.workspace.repo_file_path()?;
        // The same lines as the first request of `request_blame`, so it finds them cached.
        self.fetch(
            "workspace.gitBlame",
            json!(arco_proto::rpc::GitBlameParams {
                cwd: self.workspace.cwd.clone(),
                path,
                start_line: 1,
                end_line: 400,
                prefetch: Some(true),
            }),
            "ignore",
        );
        None
    }
    pub(super) fn request_blame_range(&mut self, first: usize, end: usize) {
        if self.workspace.side_paused || self.workspace.detail != (Detail::File { blame: true }) {
            return;
        }
        let Some((start_line, end_line)) =
            self.workspace
                .blame
                .request(first, end, self.workspace.lines.len())
        else {
            return;
        };
        self.rpc(
            "workspace.gitBlame",
            json!(arco_proto::rpc::GitBlameParams {
                cwd: self.workspace.cwd.clone(),
                path: self
                    .workspace
                    .repo_file_path()
                    .unwrap_or_else(|| self.workspace.path.clone()),
                start_line,
                end_line,
                prefetch: None,
            }),
            Pending::Workspace(WorkspaceRequest::Blame {
                generation: self.workspace.detail_revision,
                epoch: self.workspace.blame.epoch,
            }),
        );
    }
    pub(crate) fn blame_reply(&mut self, generation: u64, epoch: u64, value: Value) {
        if generation != self.workspace.detail_revision
            || epoch != self.workspace.blame.epoch
            || self.workspace.detail != (Detail::File { blame: true })
            || !self.ensure_preview_owner()
        {
            return;
        }
        match serde_json::from_value(value) {
            Ok(result) => self
                .workspace
                .blame
                .receive(result, self.workspace.file["review"]["snapshot"].as_str()),
            Err(error) => self.workspace.blame.fail(error.to_string()),
        }
    }
}
