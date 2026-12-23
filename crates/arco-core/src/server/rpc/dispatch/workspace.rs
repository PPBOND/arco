use super::*;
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
            "workspace.worktrees" => self.workspace_worktrees().await,
            "workspace.gitBranches" => self.workspace_git_branches().await,
            "workspace.createWorktree" => self.workspace_create_worktree().await,
            "workspace.openExternal" => self.workspace_open_external().await,
            _ => unknown(self.method),
        }
    }
    async fn filesystem_list(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: FsListParams = parse(params)?;
        let folders = params.folders == Some(true);
        let path = params
            .path
            .map(PathBuf::from)
            .unwrap_or_else(|| core.home.user_home().to_owned());
        let remote = client.remote();
        output(
            off_runtime(core, move |core| {
                match (remote, folders) {
                    (false, false) => return files::list(&path),
                    (false, true) => return files::folders(&path),
                    (true, true) => return core.list_shared_folders(&path),
                    (true, false) => {}
                }
                let (path, roots) = authorized_directory(core, &path)?;
                let mut result = files::list(&path)?;
                if result
                    .parent
                    .as_ref()
                    .is_some_and(|parent| !in_project(Path::new(parent), &roots))
                {
                    result.parent = None;
                }
                Ok(result)
            })
            .await?,
        )
    }

    async fn filesystem_find(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let mut params: FsFindParams = parse(params)?;
        if client.remote() {
            params.cwd = remote_path(state, Path::new(&params.cwd))
                .await?
                .to_string_lossy()
                .into_owned();
        }
        // Queue on the async side so rapid typing cannot start overlapping walks.
        let mut finder = core.file_finder.clone().lock_owned().await;
        output(
            tokio::task::spawn_blocking(move || finder.find(params))
                .await
                .map_err(internal)??,
        )
    }

    async fn workspace_git_status(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: WorkspacePathParams = parse(params)?;
        let cwd = workspace_cwd(state, client, &params.cwd).await?;
        output(core.git_status(&cwd, client.remote()).await?)
    }

    async fn workspace_git_diff(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: GitDiffParams = parse(params)?;
        let cwd = workspace_cwd(state, client, &params.cwd).await?;
        output(core.git_diff(&cwd, &params.path, client.remote()).await?)
    }

    async fn workspace_git_review(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: GitReviewParams = parse(params)?;
        let cwd = workspace_cwd(state, client, &params.cwd).await?;
        output(core.git_review(&cwd, &params, client.remote()).await?)
    }

    async fn workspace_git_review_context(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: GitReviewContextParams = parse(params)?;
        let cwd = workspace_cwd(state, client, &params.cwd).await?;
        output(
            core.git_review_context(&cwd, &params, client.remote())
                .await?,
        )
    }

    async fn workspace_git_log(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: GitLogParams = parse(params)?;
        let cwd = workspace_cwd(state, client, &params.cwd).await?;
        output(core.git_log(&cwd, params, client.remote()).await?)
    }

    async fn workspace_git_commit(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: GitCommitParams = parse(params)?;
        let cwd = workspace_cwd(state, client, &params.cwd).await?;
        output(core.git_commit(&cwd, params, client.remote()).await?)
    }

    async fn workspace_git_commit_diff(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: GitCommitDiffParams = parse(params)?;
        let cwd = workspace_cwd(state, client, &params.cwd).await?;
        output(core.git_commit_diff(&cwd, params, client.remote()).await?)
    }

    async fn workspace_git_blame(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: GitBlameParams = parse(params)?;
        let cwd = workspace_cwd(state, client, &params.cwd).await?;
        output(core.git_blame(&cwd, params, client.remote()).await?)
    }

    async fn workspace_list_files(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;

        let params: WorkspaceFileParams = parse(params)?;
        let cwd = workspace_cwd(state, client, &params.cwd).await?;
        output(
            tokio::task::spawn_blocking(move || {
                files::workspace_entries(&files::directory(&cwd)?, &params.path)
            })
            .await
            .map_err(internal)??,
        )
    }

    async fn workspace_save_review(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: ReviewSaveParams = parse(params)?;
        let cwd = if params.side != ReviewSide::Source {
            Some(workspace_cwd(state, client, &params.cwd).await?)
        } else {
            None
        };
        output(core.save_review(cwd, params, client.remote()).await?)
    }

    async fn workspace_read_file(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;
        output(
            core.read_workspace_file(parse(params)?, client.remote())
                .await?,
        )
    }

    async fn workspace_download_file(self) -> Result<Output> {
        let params: WorkspaceDownloadParams = parse(self.params)?;
        let root = workspace_cwd(self.state, self.client, &params.cwd).await?;
        let chunk = off_runtime(&self.state.core, move |core| {
            crate::workspace::download_file(&root, &params, &core.private_files())
        })
        .await?;
        output(chunk)
    }

    /// The desktop and paired devices alike: the core holds both to the page's folder and its
    /// private-file guard, since the page's own scripts receive the bytes.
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
        let Self { client, params, .. } = self;

        client.desktop()?;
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

    async fn workspace_worktrees(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: WorkspacePathParams = parse(params)?;
        let cwd = workspace_cwd(state, client, &params.cwd).await?;
        output(core.worktrees(&cwd, client.remote()).await?)
    }

    async fn workspace_git_branches(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: WorkspacePathParams = parse(params)?;
        let cwd = workspace_cwd(state, client, &params.cwd).await?;
        output(core.git_branches(&cwd, client.remote()).await?)
    }

    async fn workspace_create_worktree(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let params: CreateWorktreeParams = parse(params)?;
        let core = core.clone();
        // Finish or clean up the checkout even if the requesting client disconnects.
        output(
            tokio::spawn(async move { core.create_worktree(params).await })
                .await
                .map_err(internal)??,
        )
    }

    async fn workspace_open_external(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        core.open_external(parse(params)?).await?;
        empty()
    }
}
