use super::*;
impl RpcCall<'_> {
    pub(super) async fn agents(self) -> Result<Box<RawValue>> {
        match self.method {
            "agents.list" => self.agents_list().await,
            "agents.refresh" => self.agents_refresh().await,
            "agents.authenticate" => self.agents_authenticate().await,
            "agents.warmCodex" => self.agents_warm_codex().await,
            "agents.options" => self.agents_options().await,
            "agents.mentions" => self.agents_mentions().await,
            "projects.list" => self.projects_list().await,
            "projects.add" => self.projects_add().await,
            "projects.remove" => self.projects_remove().await,
            "projects.update" => self.projects_update().await,
            "projects.archiveThreads" => self.projects_archive_threads().await,
            _ => unknown(self.method),
        }
    }
    async fn agents_list(self) -> Result<Box<RawValue>> {
        let Self { state, .. } = self;
        let core = &state.core;
        output(AgentsResult {
            agents: core.agents(false).await,
        })
    }

    async fn agents_refresh(self) -> Result<Box<RawValue>> {
        let Self { state, .. } = self;
        let core = &state.core;

        let agents = core.agents(true).await;
        core.forget_cached_options();
        core.request_history_refresh();
        output(AgentsResult { agents })
    }

    async fn agents_authenticate(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        output(core.authenticate(parse(params)?).await?)
    }

    async fn agents_warm_codex(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let _: Empty = parse(params)?;
        core.warm_codex().await?;
        empty()
    }

    async fn agents_options(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let mut params: AgentOptionsParams = parse(params)?;
        if client.remote() {
            params.cwd = match params
                .cwd
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(cwd) => Some(checked_cwd(state, cwd).await?),
                None => None,
            };
        }
        output(core.agent_options(params).await?)
    }

    async fn agents_mentions(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let mut params: AgentMentionsParams = parse(params)?;
        if client.remote() {
            params.cwd = checked_cwd(state, &params.cwd).await?;
        }
        output(core.agent_mentions(params).await?)
    }

    async fn projects_list(self) -> Result<Box<RawValue>> {
        let Self { state, .. } = self;
        let core = &state.core;
        output(ProjectsResult {
            projects: off_runtime(core, |core| core.projects()).await?,
        })
    }

    async fn projects_add(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let params = parse(params)?;
        output(off_runtime(core, move |core| core.add_project(params)).await?)
    }

    async fn projects_remove(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let params = parse(params)?;
        off_runtime(core, move |core| core.remove_project(params)).await?;
        empty()
    }

    async fn projects_update(self) -> Result<Box<RawValue>> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params = parse(params)?;
        output(off_runtime(core, move |core| core.update_project(params)).await?)
    }

    async fn projects_archive_threads(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        if client.remote() && core.home.read_state(|s| !s.provisional.is_empty()) {
            return Err(crate::conversation::busy());
        }
        let params = parse(params)?;
        let core = state.core.clone();
        output(
            tokio::task::spawn_blocking(move || core.archive_project_threads(params))
                .await
                .map_err(internal)??,
        )
    }
}
