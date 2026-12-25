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
            "agents.signInCallback" => output(
                self.state
                    .core
                    .sign_in_callback(parse(self.params)?)
                    .await?,
            ),
            "agents.accountFolders" => self.agents_account_folders().await,
            "agents.add" => self.agents_add().await,
            "agents.remove" => self.agents_remove().await,
            #[cfg(feature = "pi")]
            "agents.connectService" => self.agents_connect_service().await,
            #[cfg(feature = "pi")]
            "agents.disconnectService" => self.agents_disconnect_service().await,
            #[cfg(any(feature = "claude", feature = "codex"))]
            "agents.mcpKeys" => self.agents_mcp_keys(),
            #[cfg(any(feature = "claude", feature = "codex"))]
            "agents.setMcpKeys" => self.agents_set_mcp_keys().await,
            #[cfg(all(feature = "claude", feature = "codex"))]
            "agents.mcpHost"
            | "agents.checkMcp"
            | "agents.mcpAccount"
            | "agents.mcpSignIn"
            | "agents.mcpSignInEnd"
            | "agents.cancelMcpSignIn"
            | "agents.mcpSignOut" => self.agents_mcp().await,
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
        {
            let core = core.clone();
            tokio::spawn(async move { core.refresh_services().await });
        }
        self.agents_result(agents)
    }

    fn agents_result(self, agents: Vec<arco_proto::AgentInfo>) -> Result<Output> {
        let sign_ins = self.state.core.sign_ins();
        output(AgentsResult { agents, sign_ins })
    }

    async fn agents_send_sign_in_code(self) -> Result<Output> {
        let params = parse(self.params)?;
        self.state.core.send_sign_in_code(&params)?;
        empty()
    }

    async fn agents_cancel_sign_in(self) -> Result<Output> {
        let params: AgentIdParams = parse(self.params)?;
        self.state.core.cancel_sign_in(&params.agent_id);
        empty()
    }

    async fn agents_sign_out(self) -> Result<Output> {
        let (core, params) = (self.state.core.clone(), parse(self.params)?);
        output(finish(async move { core.sign_out(params).await }).await?)
    }

    async fn agents_account_folders(self) -> Result<Output> {
        let _: Empty = parse(self.params)?;
        let folders = off_runtime(&self.state.core, |core| Ok(core.unused_folders())).await?;
        output(AccountFoldersResult { folders })
    }

    async fn agents_add(self) -> Result<Output> {
        let (core, params) = (self.state.core.clone(), parse(self.params)?);
        output(finish(async move { core.add_agent(params).await }).await?)
    }

    async fn agents_remove(self) -> Result<Output> {
        let (core, params) = (self.state.core.clone(), parse(self.params)?);
        finish(async move { core.remove_agent(params).await }).await?;
        empty()
    }

    #[cfg(feature = "pi")]
    async fn agents_connect_service(self) -> Result<Output> {
        let (core, params) = (self.state.core.clone(), parse(self.params)?);
        output(finish(async move { core.connect_service(params).await }).await?)
    }

    #[cfg(feature = "pi")]
    async fn agents_disconnect_service(self) -> Result<Output> {
        let (core, params) = (self.state.core.clone(), parse(self.params)?);
        finish(async move { core.disconnect_service(params).await }).await?;
        empty()
    }

    #[cfg(any(feature = "claude", feature = "codex"))]
    fn agents_mcp_keys(self) -> Result<Output> {
        let _: Empty = parse(self.params)?;
        output(self.state.core.mcp_keys())
    }

    #[cfg(any(feature = "claude", feature = "codex"))]
    async fn agents_set_mcp_keys(self) -> Result<Output> {
        let (core, params) = (self.state.core.clone(), parse(self.params)?);
        output(finish(async move { core.set_mcp_keys(params).await }).await?)
    }

    /// What starts a program goes on to its end even if the client leaves, so that nothing of it is
    /// left behind.
    #[cfg(all(feature = "claude", feature = "codex"))]
    async fn agents_mcp(self) -> Result<Output> {
        let (core, params) = (self.state.core.clone(), self.params);
        match self.method {
            "agents.mcpHost" => {
                let _: Empty = parse(params)?;
                output(core.mcp_host().await?)
            }
            "agents.checkMcp" => {
                let params = parse(params)?;
                output(finish(async move { core.check_mcp(params).await }).await?)
            }
            "agents.mcpAccount" => {
                let params = parse(params)?;
                output(finish(async move { core.mcp_account(params).await }).await?)
            }
            "agents.mcpSignIn" => {
                let params = parse(params)?;
                output(finish(async move { core.mcp_sign_in(params).await }).await?)
            }
            "agents.mcpSignInEnd" => {
                let McpSignInParams { id } = parse(params)?;
                output(core.mcp_sign_in_end(&id).await?)
            }
            "agents.cancelMcpSignIn" => {
                let McpSignInParams { id } = parse(params)?;
                core.cancel_mcp_sign_in(&id);
                empty()
            }
            "agents.mcpSignOut" => {
                let params = parse(params)?;
                output(finish(async move { core.mcp_sign_out(params).await }).await?)
            }
            _ => unknown(self.method),
        }
    }

    async fn agents_authenticate(self) -> Result<Output> {
        let elsewhere = self.client.remote();
        let params = parse(self.params)?;
        output(self.state.core.authenticate(params, elsewhere).await?)
    }

    async fn agents_warm_codex(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let _: Empty = parse(params)?;
        core.warm_codex().await?;
        empty()
    }

    async fn agents_options(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let mut params: AgentOptionsParams = parse(params)?;
        let thread = params.thread_id.take();
        let options = core.agent_options(params).await?;
        output(match thread {
            Some(id) => core.with_thread_values(id, options).await?,
            None => options,
        })
    }

    async fn agents_mentions(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        output(core.agent_mentions(parse(params)?).await?)
    }

    async fn projects_list(self) -> Result<Output> {
        let Self { state, .. } = self;
        let core = &state.core;
        output(ProjectsResult {
            projects: off_runtime(core, |core| core.projects()).await?,
        })
    }

    async fn projects_add(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params = parse(params)?;
        output(off_runtime(core, move |core| core.add_project(params)).await?)
    }

    async fn projects_remove(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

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
        let Self { state, params, .. } = self;
        let params = parse(params)?;
        let core = state.core.clone();
        output(
            tokio::task::spawn_blocking(move || core.archive_project_threads(params))
                .await
                .map_err(internal)??,
        )
    }
}
