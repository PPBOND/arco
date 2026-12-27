use super::*;
use crate::application::WorkspaceRequest;

impl Conversation {
    /// What `workspace.worktrees` said about `cwd`, asked of it or of another worktree.
    pub(crate) fn worktree_info(&self, cwd: &str) -> Option<&WorktreesResult> {
        self.product.worktrees.cache.by_key(&path_key(cwd))
    }

    /// Asks `workspace.worktrees` about the new conversation's folder once, as the original's
    /// `refreshWorktrees`: the sidebar prefetches only its first projects.
    pub(crate) fn ensure_worktrees(&mut self, cwd: &str) {
        if self.worktree_info(cwd).is_none() {
            self.request_worktrees(cwd);
        }
    }

    /// Asks `workspace.worktrees` about `cwd` again; the answer replaces the cached one, which
    /// stays shown meanwhile and also when the question fails.
    pub(crate) fn request_worktrees(&mut self, cwd: &str) {
        if self.shutting_down() {
            return;
        }
        let key = path_key(cwd);
        if self.product.worktrees.pending.contains_key(&key) {
            return;
        }
        self.product
            .worktrees
            .pending
            .insert(key, self.product.next + 1);
        self.rpc(
            "workspace.worktrees",
            json!({"cwd":cwd}),
            Pending::Workspace(WorkspaceRequest::Worktrees(cwd.to_owned())),
        );
    }

    pub(crate) fn finish_worktree_request(&mut self, cwd: &str, id: u64) -> bool {
        let key = path_key(cwd);
        if self.product.worktrees.pending.get(&key) != Some(&id) {
            return false;
        }
        self.product.worktrees.pending.remove(&key);
        true
    }

    /// The new conversation's folder, when it is an existing git repository, not a quick chat
    /// folder.
    pub(super) fn new_conversation_repository(&self) -> Option<&WorktreesResult> {
        let cwd = &self.product.cwd;
        if cwd.is_empty() {
            return None;
        }
        let key = path_key(cwd);
        let project = self.project_by_key(&key);
        if project.is_some_and(|project| !project.exists) {
            return None;
        }
        let info = self.product.host.app_info.as_ref();
        let home = info
            .map(|info| path_key(&info.home_dir))
            .unwrap_or_default();
        let data = info
            .map(|info| path_key(&info.data_dir))
            .unwrap_or_default();
        let explicit =
            project.is_some_and(|project| project.pinned || project.hidden || project.added);
        if !explicit && crate::sidebar::model::quick(cwd, &home, &data) {
            return None;
        }
        self.worktree_info(cwd).filter(|info| info.is_repo)
    }

    /// A worktree can be made here: a repository, on a host that does this for its clients.
    pub(super) fn can_create_worktree(&self) -> bool {
        !self.settings_read_only() && self.new_conversation_repository().is_some()
    }

    /// The next send of the new conversation creates a worktree first.
    pub(crate) fn wants_new_worktree(&self) -> bool {
        self.product.worktrees.draft.new && self.can_create_worktree()
    }

    pub(in crate::chat) fn creating_worktree(&mut self) -> bool {
        let state = &mut self.product.worktrees.draft;
        let Some(id) = state.creating else {
            return false;
        };
        // Opening an existing conversation changes the generation without changing the project.
        if matches!(self.product.pending.get(&id),
            Some(Pending::Workspace(WorkspaceRequest::CreateWorktree { generation, .. }))
                if *generation == self.generation)
        {
            return true;
        }
        state.leave_creation();
        false
    }

    pub(super) fn request_branches(&mut self, again: bool) {
        let cwd = &self.product.cwd;
        let state = &self.product.worktrees.draft;
        let known = state
            .branches
            .as_ref()
            .is_some_and(|(owner, _)| owner == cwd);
        if state
            .branches_pending
            .as_ref()
            .is_some_and(|(owner, _)| owner == cwd)
            || known && !again
        {
            return;
        }
        // A closing window can reject the request before rpc returns.
        self.product.worktrees.draft.branches_pending = Some((cwd.clone(), self.product.next + 1));
        self.rpc(
            "workspace.gitBranches",
            json!({"cwd":cwd}),
            Pending::Workspace(WorkspaceRequest::GitBranches(cwd.clone())),
        );
    }

    pub(crate) fn git_branches_reply(
        &mut self,
        id: u64,
        cwd: String,
        result: Result<Value, String>,
    ) {
        let state = &mut self.product.worktrees.draft;
        if !state
            .branches_pending
            .as_ref()
            .is_some_and(|(owner, request)| owner == &cwd && *request == id)
        {
            return;
        }
        state.branches_pending = None;
        let branches = result.and_then(|value| {
            serde_json::from_value::<GitBranchesResult>(value).map_err(|error| error.to_string())
        });
        state.branches = Some((cwd, branches));
    }

    /// The worktree for the first send in new worktree mode: the one made for this folder and
    /// base by an earlier attempt, or `None` after asking `workspace.createWorktree` for one, when
    /// [`Conversation::worktree_created`] sends again.
    pub(crate) fn new_worktree_path(&mut self) -> Option<String> {
        let cwd = self.product.cwd.clone();
        let state = &mut self.product.worktrees.draft;
        if let Some(created) = state
            .created
            .as_ref()
            .filter(|created| created.cwd == cwd && created.base == state.base)
        {
            return Some(created.path.clone());
        }
        // The number the request below gets. A closing window refuses it before `rpc` returns.
        state.creating = Some(self.product.next + 1);
        state.error = None;
        let base = state.base.clone();
        let mut params = json!({"cwd":cwd});
        if let Some(base) = &state.base {
            params["base"] = json!(base);
        }
        self.rpc(
            "workspace.createWorktree",
            params,
            Pending::Workspace(WorkspaceRequest::CreateWorktree {
                cwd,
                base,
                generation: self.generation,
            }),
        );
        None
    }

    pub(crate) fn worktree_created(
        &mut self,
        id: u64,
        cwd: String,
        base: Option<String>,
        generation: u64,
        result: Result<Value, String>,
    ) {
        let created = result.and_then(|value| {
            serde_json::from_value::<CreateWorktreeResult>(value).map_err(|error| error.to_string())
        });
        if created.is_ok() {
            // The repository has one more worktree: ask again, so that the switcher lists it and
            // the sidebar groups its conversations under the project. A question asked before it
            // existed may still be on its way, so this one is asked regardless.
            self.product.worktrees.pending.remove(&path_key(&cwd));
            self.request_worktrees(&cwd);
        }
        // The page that asked can be closed by now. Its answer then finds another one in the view,
        // whose own creation and first message go on.
        if self.product.worktrees.draft.creating != Some(id) {
            return;
        }
        self.product.worktrees.draft.creating = None;
        if let Ok(created) = &created {
            self.product.worktrees.draft.created = Some(Created {
                cwd: cwd.clone(),
                base: base.clone(),
                path: created.path.clone(),
            });
        }
        if generation != self.generation
            || !self.selected.is_empty()
            || cwd != self.product.cwd
            || !self.product.worktrees.draft.new
            || self.product.worktrees.draft.base != base
        {
            self.product.worktrees.draft.first_send = None;
            return;
        }
        match created {
            Ok(created) => self.finish_first_send(created.path),
            Err(error) => {
                self.product.worktrees.draft.first_send = None;
                self.product.worktrees.draft.error = Some(error);
            }
        }
    }
}
