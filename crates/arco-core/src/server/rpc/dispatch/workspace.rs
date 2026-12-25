use super::*;
use crate::workspace::branch_card;
impl RpcCall<'_> {
    pub(super) async fn workspace(self) -> Result<Output> {
        match self.method {
            "fs.list" => self.filesystem_list().await,
            "fs.find" => self.filesystem_find().await,
            "workspace.gitStatus" => self.workspace_git_status().await,
            "workspace.gitDiff" => self.workspace_git_diff().await,
            "workspace.gitReview" => self.workspace_git_review().await,
            "workspace.gitReviewContext" => self.workspace_git_review_context().await,
            "workspace.gitLog" => self.workspace_git_log().await,
            "workspace.gitCommit" => self.workspace_git_commit().await,
            "workspace.gitCommitDiff" => self.workspace_git_commit_diff().await,
            "workspace.gitBlame" => self.workspace_git_blame().await,
            "workspace.listFiles" => self.workspace_list_files().await,
            "workspace.saveReview" => self.workspace_save_review().await,
            "workspace.readFile" => self.workspace_read_file().await,
            "workspace.downloadFile" => self.workspace_download_file().await,
            "workspace.readAsset" => self.workspace_read_asset().await,
            "workspace.inlineImage" => self.workspace_inline_image().await,
            "workspace.imageSizes" => self.workspace_image_sizes().await,
            "workspace.worktrees" => self.workspace_worktrees().await,
            "workspace.gitBranches" => self.workspace_git_branches().await,
            "workspace.createWorktree" => self.workspace_create_worktree().await,
            "workspace.openExternal" => self.workspace_open_external().await,
            "workspace.branch" => self.workspace_branch().await,
            "workspace.branchCommits" => self.workspace_branch_commits().await,
            "workspace.branchRequest" => self.workspace_branch_request().await,
            "workspace.repository" => self.workspace_repository().await,
            "workspace.applyTurnChanges" => self.workspace_apply_turn_changes().await,
            _ => unknown(self.method),
        }
    }
    async fn filesystem_list(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: FsListParams = parse(params)?;
        let folders = params.folders == Some(true);
        let path = params
            .path
            .map(PathBuf::from)
            .unwrap_or_else(|| core.home.user_home().to_owned());
        output(
            off_runtime(core, move |_| {
                if folders {
                    files::folders(&path)
                } else {
                    files::list(&path)
                }
            })
            .await?,
        )
    }

    async fn filesystem_find(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: FsFindParams = parse(params)?;
        // Queue on the async side so rapid typing cannot start overlapping walks.
        let mut finder = core.file_finder.clone().lock_owned().await;
        output(
            tokio::task::spawn_blocking(move || finder.find(params))
                .await
                .map_err(internal)??,
        )
    }

    async fn workspace_git_status(self) -> Result<Output> {
        let Self { params, .. } = self;

        let params: WorkspacePathParams = parse(params)?;
        let cwd = PathBuf::from(&params.cwd);
        output(crate::workspace::git_status(&cwd).await?)
    }

    async fn workspace_git_diff(self) -> Result<Output> {
        let Self { params, .. } = self;

        let params: GitDiffParams = parse(params)?;
        let cwd = PathBuf::from(&params.cwd);
        output(crate::workspace::git_diff(&cwd, &params.path).await?)
    }

    async fn workspace_git_review(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: GitReviewParams = parse(params)?;
        let cwd = PathBuf::from(&params.cwd);
        output(core.git_review(&cwd, &params).await?)
    }

    async fn workspace_git_review_context(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: GitReviewContextParams = parse(params)?;
        let cwd = PathBuf::from(&params.cwd);
        output(core.git_review_context(&cwd, &params).await?)
    }

    async fn workspace_git_log(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: GitLogParams = parse(params)?;
        let cwd = PathBuf::from(&params.cwd);
        output(core.git_log(&cwd, params).await?)
    }

    async fn workspace_git_commit(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: GitCommitParams = parse(params)?;
        let cwd = PathBuf::from(&params.cwd);
        output(core.git_commit(&cwd, params).await?)
    }

    async fn workspace_git_commit_diff(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: GitCommitDiffParams = parse(params)?;
        let cwd = PathBuf::from(&params.cwd);
        output(core.git_commit_diff(&cwd, params).await?)
    }

    async fn workspace_git_blame(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: GitBlameParams = parse(params)?;
        let cwd = PathBuf::from(&params.cwd);
        output(core.git_blame(&cwd, params).await?)
    }

    async fn workspace_list_files(self) -> Result<Output> {
        let Self { params, .. } = self;

        let params: WorkspaceFileParams = parse(params)?;
        let cwd = PathBuf::from(&params.cwd);
        output(
            tokio::task::spawn_blocking(move || {
                files::workspace_entries(&files::directory(&cwd)?, &params.path)
            })
            .await
            .map_err(internal)??,
        )
    }

    async fn workspace_save_review(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: ReviewSaveParams = parse(params)?;
        let cwd = if params.side != ReviewSide::Source {
            Some(PathBuf::from(&params.cwd))
        } else {
            None
        };
        output(core.save_review(cwd, params).await?)
    }

    async fn workspace_read_file(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;
        output(core.read_workspace_file(parse(params)?).await?)
    }

    async fn workspace_download_file(self) -> Result<Output> {
        let params: WorkspaceDownloadParams = parse(self.params)?;
        let chunk = off_runtime(&self.state.core, move |_| {
            crate::workspace::download_file(Path::new(&params.cwd), &params)
        })
        .await?;
        output(chunk)
    }

    /// The page's own scripts receive the bytes, so the core holds every client to the page's
    /// folder and keeps sign-ins out.
    async fn workspace_read_asset(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let params: WorkspaceAssetParams = parse(params)?;
        if matches!(self.client, Client::Relay(_)) {
            let asset = off_runtime(&state.core, move |core| {
                crate::workspace::read_asset_bytes(
                    Path::new(&params.root),
                    &params.path,
                    params.offset.unwrap_or_default(),
                    &core.private_files(),
                )
            })
            .await?;
            return crate::server::relay::encoding::asset(asset);
        }
        output(state.core.read_workspace_asset(params).await?)
    }

    async fn workspace_inline_image(self) -> Result<Output> {
        let Self { params, .. } = self;

        let params: WorkspaceFileParams = parse(params)?;
        let _permit = match params.edge {
            Some(_) => Some(crate::workspace::scaling().await?),
            None => None,
        };
        output(
            tokio::task::spawn_blocking(move || {
                crate::workspace::inline_image(Path::new(&params.cwd), &params.path, params.edge)
            })
            .await
            .map_err(internal)??,
        )
    }

    async fn workspace_image_sizes(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let params = parse(params)?;
        // Another device shows copies in the size it needs them.
        output(state.core.image_sizes(params, client.remote()).await?)
    }

    async fn workspace_worktrees(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: WorkspacePathParams = parse(params)?;
        let cwd = PathBuf::from(&params.cwd);
        output(core.worktrees(&cwd).await?)
    }

    async fn workspace_git_branches(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: WorkspacePathParams = parse(params)?;
        let cwd = PathBuf::from(&params.cwd);
        output(core.git_branches(&cwd).await?)
    }

    async fn workspace_branch(self) -> Result<Output> {
        let params: WorkspacePathParams = parse(self.params)?;
        output(branch_card::overview(Path::new(&params.cwd)).await?)
    }

    async fn workspace_branch_commits(self) -> Result<Output> {
        let params: BranchCommitsParams = parse(self.params)?;
        let commits = branch_card::commits(Path::new(&params.cwd), &params.range).await?;
        output(BranchCommitsResult { commits })
    }

    async fn workspace_branch_request(self) -> Result<Output> {
        let params: WorkspacePathParams = parse(self.params)?;
        output(branch_card::request(Path::new(&params.cwd)).await?)
    }

    async fn workspace_repository(self) -> Result<Output> {
        let params: WorkspacePathParams = parse(self.params)?;
        output(crate::workspace::repository_state(params.cwd).await?)
    }

    /// Runs to its end on a thread of its own even if the requesting client disconnects.
    async fn workspace_apply_turn_changes(self) -> Result<Output> {
        output(crate::workspace::apply_turn_changes(parse(self.params)?).await?)
    }

    async fn workspace_create_worktree(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let params: CreateWorktreeParams = parse(params)?;
        let core = state.core.clone();
        // Finish or clean up the checkout even if the requesting client disconnects.
        output(
            tokio::spawn(async move { core.create_worktree(params).await })
                .await
                .map_err(internal)??,
        )
    }

    async fn workspace_open_external(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        core.open_external(parse(params)?).await?;
        empty()
    }
}
