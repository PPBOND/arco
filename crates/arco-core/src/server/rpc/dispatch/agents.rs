use super::*;
impl RpcCall<'_> {
    pub(super) async fn agents(self) -> Result<Output> {
        match self.method {
            "agents.list" => self.agents_list().await,
            "agents.refresh" => self.agents_refresh().await,
            "agents.authenticate" => self.agents_authenticate().await,
            "agents.sendSignInCode" => self.agents_send_sign_in_code().await,
            "agents.cancelSignIn" => self.agents_cancel_sign_in().await,
            "agents.signOut" => self.agents_sign_out().await,
            "agents.accountFolders" => self.agents_account_folders().await,
            "agents.add" => self.agents_add().await,
            "agents.remove" => self.agents_remove().await,
            #[cfg(feature = "pi")]
            "agents.connectService" => self.agents_connect_service().await,
            #[cfg(feature = "pi")]
            "agents.disconnectService" => self.agents_disconnect_service().await,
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
    async fn agents_list(self) -> Result<Output> {
        let agents = self.state.core.agents(false).await;
        self.agents_result(agents)
    }

    async fn agents_refresh(self) -> Result<Output> {
        let core = &self.state.core;
        let agents = core.agents(true).await;
        core.forget_cached_options();
        core.request_history_refresh();
        #[cfg(feature = "pi")]
        if !self.client.remote() {
            let core = core.clone();
            tokio::spawn(async move { core.refresh_services().await });
        }
        self.agents_result(agents)
    }

    fn agents_result(self, agents: Vec<arco_proto::AgentInfo>) -> Result<Output> {
        let sign_ins = if self.client.remote() {
            Vec::new()
        } else {
            self.state.core.sign_ins()
        };
        output(AgentsResult { agents, sign_ins })
    }

    async fn agents_send_sign_in_code(self) -> Result<Output> {
        self.client.desktop()?;
        let params = parse(self.params)?;
        self.state.core.send_sign_in_code(&params)?;
        empty()
    }

    async fn agents_cancel_sign_in(self) -> Result<Output> {
        self.client.desktop()?;
        let params: AgentIdParams = parse(self.params)?;
        self.state.core.cancel_sign_in(&params.agent_id);
        empty()
    }

    async fn agents_sign_out(self) -> Result<Output> {
        self.client.desktop()?;
        output(self.state.core.sign_out(parse(self.params)?).await?)
    }

    async fn agents_account_folders(self) -> Result<Output> {
        self.client.desktop()?;
        let _: Empty = parse(self.params)?;
        let folders = off_runtime(&self.state.core, |core| Ok(core.unused_folders())).await?;
        output(AccountFoldersResult { folders })
    }

    async fn agents_add(self) -> Result<Output> {
        self.client.desktop()?;
        output(self.state.core.add_agent(parse(self.params)?).await?)
    }

    async fn agents_remove(self) -> Result<Output> {
        self.client.desktop()?;
        self.state.core.remove_agent(parse(self.params)?).await?;
        empty()
    }

    #[cfg(feature = "pi")]
    async fn agents_connect_service(self) -> Result<Output> {
        self.client.desktop()?;
        output(self.state.core.connect_service(parse(self.params)?).await?)
    }

    #[cfg(feature = "pi")]
    async fn agents_disconnect_service(self) -> Result<Output> {
        self.client.desktop()?;
        let params = parse(self.params)?;
        self.state.core.disconnect_service(params).await?;
        empty()
    }

    async fn agents_authenticate(self) -> Result<Output> {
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

    async fn agents_warm_codex(self) -> Result<Output> {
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

    async fn agents_options(self) -> Result<Output> {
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

    async fn agents_mentions(self) -> Result<Output> {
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

    async fn projects_list(self) -> Result<Output> {
        let Self { state, .. } = self;
        let core = &state.core;
        output(ProjectsResult {
            projects: off_runtime(core, |core| core.projects()).await?,
        })
    }

    async fn projects_add(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let remote = client.remote();
        let params = parse(params)?;
        output(
            off_runtime(core, move |core| {
                if remote {
                    core.add_shared_project(params)
                } else {
                    core.add_project(params)
                }
            })
            .await?,
        )
    }

    async fn projects_remove(self) -> Result<Output> {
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

    async fn projects_update(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params = parse(params)?;
        output(off_runtime(core, move |core| core.update_project(params)).await?)
    }

    async fn projects_archive_threads(self) -> Result<Output> {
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
