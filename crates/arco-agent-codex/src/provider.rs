use super::*;

#[async_trait]
impl Agent for CodexAgent {
    fn validate_takeover(
        &self,
        content: &[arco_proto::ContentBlock],
        _cwd: &std::path::Path,
        _images: bool,
    ) -> arco_agent_api::Result<()> {
        mapping::input(content.to_vec()).map(|_| ())
    }

    fn id(&self) -> &str {
        &self.id
    }

    fn snapshot(&self) -> Option<AgentInfo> {
        let installed = self
            .spec
            .as_ref()
            .is_some_and(|spec| spec.program.is_file());
        Some(AgentInfo {
            id: self.id().into(),
            name: self.name.clone(),
            kind: AgentKind::Codex,
            installed,
            path: self
                .spec
                .as_ref()
                .map(|spec| mapping::display_path(&spec.program.to_string_lossy())),
            version: None,
            folder: self.folder(),
            auth: AgentAuth::default(),
            capabilities: AgentCapabilities {
                image_input: true,
                mid_turn_input: true,
                resume: true,
                list_sessions: true,
                fork: arco_proto::ForkCapabilities {
                    whole: true,
                    at_turn: true,
                },
                history_edit: self.history_edit_capabilities(),
                side_question: false,
                mention_targets: true,
            },
            error: (!installed).then(|| "Codex executable not found".into()),
            rate_limits: Vec::new(),
            rate_limits_updated_at: None,
            rate_limits_source: None,
            rate_limits_external: false,
        })
    }

    async fn info(&self) -> AgentInfo {
        let mut info = self.snapshot().unwrap();
        info.error = None;
        match self.app().await {
            Ok(app) => {
                info.version = app.version.get().cloned();
                let (account, config, limits, requirements) = tokio::join!(
                    app.call("account/read", json!({ "refreshToken": false })),
                    app.call("config/read", json!({})),
                    app.refresh_limits(),
                    app.requirements(),
                );
                if let Some((limits, observed_at)) = limits {
                    info.rate_limits = limits;
                    info.rate_limits_updated_at = Some(observed_at);
                }
                let config = config.ok();
                info.auth = account_info(account.as_ref().ok(), config.as_ref());
                match account {
                    Ok(_) => info.auth.methods = auth_methods(&requirements),
                    Err(error) if error.code == ErrorCode::AuthRequired => {
                        info.auth.state = AuthState::Required;
                        info.auth.methods = auth_methods(&requirements);
                    }
                    Err(error) => info.error = Some(error.message),
                }
            }
            Err(error) if error.code == ErrorCode::AuthRequired => {
                info.auth.state = AuthState::Required;
            }
            Err(error) => info.error = Some(error.message),
        }
        info
    }

    async fn authenticate(&self, method_id: &str) -> Result<SignIn> {
        let app = self.app().await?;
        if !auth_methods(&app.requirements().await)
            .iter()
            .any(|method| method.id == method_id)
        {
            return Err(bad_request("Unsupported Codex sign-in method"));
        }
        app.sign_in(method_id).await
    }

    async fn sign_out(&self, _method_id: Option<&str>) -> Result<Option<String>> {
        self.app().await?.call("account/logout", json!({})).await?;
        Ok(None)
    }

    /// The app server signs in itself, and its threads follow.
    async fn forget_account(&self) -> bool {
        let apps: Vec<_> = self.apps.lock().await.values().cloned().collect();
        for app in apps {
            app.prepared_models.lock().await.take();
        }
        false
    }

    fn needs_runtime_warmup(&self) -> bool {
        self.apps.try_lock().is_ok_and(|apps| {
            apps.get(&None)
                .is_none_or(|app| app.state.try_lock().is_ok_and(|state| state.closed))
        })
    }

    async fn warm_runtime(&self) -> Result<()> {
        self.app().await.map(drop)
    }

    async fn warm_draft(
        &self,
        _cwd: Option<&Path>,
        native_id: Option<&str>,
        _options: &BTreeMap<String, String>,
    ) -> Result<()> {
        let app = match native_id {
            Some(id) => self.app_for(id).await?,
            None => self.app().await?,
        };
        // Only prefetch the model list. Read permissions and project settings at send time.
        let mut models = app.prepared_models.lock().await;
        if models
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() >= MODEL_TTL)
        {
            let list = catalog::pages(&app, "model/list", json!({})).await?;
            *models = Some((std::time::Instant::now(), list));
        }
        Ok(())
    }

    async fn options(
        &self,
        cwd: Option<&Path>,
        selected: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        let app = self.app().await?;
        let catalog = catalog::Catalog::load(&app, cwd).await?;
        let mut options = catalog.options(&catalog.starting(selected));
        options.push(arco_agent_api::children::option(
            arco_agent_api::children::allowed(selected).unwrap_or_default(),
        ));
        Ok(AgentOptions {
            options,
            commands: Vec::new(),
        })
    }

    fn defaults_revision(&self) -> Option<String> {
        arco_agent_api::file_revision(&self.folder.as_ref()?.join("config.toml"))
    }

    fn keeps_settings(&self) -> bool {
        true
    }

    async fn mentions(&self, cwd: &Path) -> Result<Vec<MentionTarget>> {
        let result = self
            .app()
            .await?
            .call("skills/list", json!({ "cwds": [cwd] }))
            .await?;
        Ok(mapping::skill_mentions(&result))
    }

    async fn list(&self, cursor: Option<String>) -> Result<SessionPage> {
        let mut params = json!({
            "limit": 50,
            "sourceKinds": SOURCE_KINDS,
            "modelProviders": [],
            "useStateDbOnly": true,
        });
        if let Some(cursor) = cursor {
            params["cursor"] = json!(cursor);
        }
        let result = self.app().await?.call("thread/list", params).await?;
        Ok(SessionPage {
            incomplete: false,
            sessions: mapping::array(&result["data"])
                .iter()
                .filter(|thread| thread["ephemeral"] != true)
                .filter_map(mapping::record)
                .collect(),
            next_cursor: mapping::string(&result, "nextCursor"),
        })
    }

    async fn read(&self, native_id: &str, _cwd: Option<&Path>) -> Result<Transcript> {
        let app = self.app_for(native_id).await?;
        match app.transcript(native_id).await {
            Err(error) if needs_thread_read(&error, native_id) => {
                let response = app
                    .call(
                        "thread/read",
                        json!({ "threadId": native_id, "includeTurns": true }),
                    )
                    .await?;
                Ok(mapping::transcript(&response["thread"]))
            }
            result => result,
        }
    }

    async fn start(&self, req: StartRequest, sink: EventSink) -> Result<Arc<dyn Session>> {
        arco_agent_api::preparing_prompt();
        App::start_conversation(self.app().await?, req, sink, None).await
    }

    async fn attach(
        &self,
        native_id: &str,
        cwd: Option<&Path>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        let app = self.app_for(native_id).await?;
        let catalog = catalog::Catalog::load(&app, cwd).await?;
        let live = Live::register(Arc::clone(&app), native_id.to_owned(), sink, catalog, true)?;
        match app.resume(native_id, true).await {
            Ok(response) => {
                let thread = &response["thread"];
                let native_worker = thread["parentThreadId"].is_string()
                    || thread["source"]["subagent"]["thread_spawn"]["parent_thread_id"].is_string()
                    || thread["source"]["subAgent"]["threadSpawn"]["parentThreadId"].is_string();
                if !thread["canAcceptDirectInput"]
                    .as_bool()
                    .unwrap_or(!native_worker)
                {
                    live.detach().await;
                    return Err(AgentError::new(
                        ErrorCode::NotResumable,
                        "Native Codex workers do not accept direct input",
                    ));
                }
                live.hydrate(&response, 0, &BTreeMap::new())?;
                Ok(live)
            }
            Err(error) => {
                live.detach().await;
                Err(error)
            }
        }
    }

    async fn fork(
        &self,
        native_id: &str,
        cwd: Option<&Path>,
        turn_id: Option<&str>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        let app = self.app_for(native_id).await?;
        let catalog = catalog::Catalog::load(&app, cwd).await?;
        let mut params = json!({
            "threadId": native_id,
            "excludeTurns": true,
        });
        if let Some(turn_id) = turn_id {
            params["lastTurnId"] = json!(turn_id);
        }
        if let Some(cwd) = cwd {
            params["cwd"] = json!(cwd.to_string_lossy());
        }
        crate::runtime::offer_tools(&mut params);
        let response = app.call("thread/fork", params).await?;
        let id = mapping::string(&response["thread"], "id")
            .ok_or_else(|| unavailable("Codex returned a forked thread without an id"))?;
        let live = Live::register(app, id, sink, catalog, false)?;
        live.hydrate(&response, 0, &BTreeMap::new())?;
        Ok(live)
    }

    async fn fork_side_chat(&self, source: SideChatSource<'_>) -> Result<Arc<dyn SideChat>> {
        let home = self.thread_home(source.native_id).await?;
        let app = self.apps.lock().await.get(&home)
            .filter(|app| !app.state.lock().unwrap().closed).cloned()
            .ok_or_else(|| unavailable("Start or resume a conversation on this Codex profile before using its side chat"))?;
        app.fork_side_chat(source, Default::default(), false).await
    }

    fn history_edit_capabilities(&self) -> HistoryEditCapabilities {
        HistoryEditCapabilities {
            rollback_conversation: true,
            delete_conversation: Some(true),
            ..Default::default()
        }
    }

    async fn delete_conversation(&self, native_id: &str) -> Result<()> {
        self.app_for(native_id)
            .await?
            .call("thread/delete", json!({"threadId": native_id}))
            .await?;
        Ok(())
    }

    async fn rollback_conversation(
        &self,
        native_id: &str,
        _cwd: Option<&Path>,
        before_turn_id: &str,
        last_seen_user_message_id: &str,
    ) -> Result<()> {
        if before_turn_id.trim().is_empty() {
            return Err(bad_request("Codex rollback requires a turn ID"));
        }
        let app = self.app_for(native_id).await?;
        if app.live(native_id).is_some() {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Detach the Codex thread before rolling it back",
            ));
        }
        app.resume(native_id, false).await?;
        let result = async {
            let transcript = app.transcript(native_id).await?;
            let latest = transcript
                .items
                .iter()
                .rfind(|item| matches!(item.kind, ItemKind::UserMessage { .. }));
            if !latest.is_some_and(|item| item.id == last_seen_user_message_id) {
                return Err(bad_request(
                    "The conversation changed. Reopen the message and try again",
                ));
            }
            app.call(
                "thread/revert",
                json!({"threadId": native_id, "beforeTurnId": before_turn_id}),
            )
            .await
        }
        .await;
        let _ = app
            .call("thread/unsubscribe", json!({"threadId": native_id}))
            .await;
        result.map(|_| ()).map_err(|error| {
            AgentError::new(
                error.code,
                format!("Codex thread/revert: {}", error.message),
            )
        })
    }

    async fn maintain(&self) {
        // The existing maintenance tick never waits for a provider response.
        let Ok(apps) = self.apps.try_lock() else {
            return;
        };
        for app in apps.values() {
            let Ok(state) = app.state.try_lock() else {
                continue;
            };
            for live in state.threads.values().filter_map(Weak::upgrade) {
                live.check_silent_turn();
            }
        }
    }

    async fn shutdown(&self) {
        let mut apps = self.apps.lock().await;
        for (_, app) in apps.drain() {
            app.close(None);
            let _ = app.peer.stop().await;
        }
    }
}

impl App {
    pub(crate) async fn start_conversation(
        app: Arc<Self>,
        req: StartRequest,
        sink: EventSink,
        parent: Option<(&Live, &str, Value)>,
    ) -> Result<Arc<dyn Session>> {
        let content = mapping::without_file_hints(req.content);
        let input = mapping::input(content.clone())?;
        let catalog = catalog::Catalog::load(&app, Some(&req.cwd)).await?;
        let (mut params, turn_options) = catalog.start_params(&req.cwd, &req.options)?;
        if let Some((_, _, policy)) = &parent {
            params["approvalsReviewer"] = policy["approvalsReviewer"].clone();
            let environments = crate::session::child_environments(policy, &req.cwd);
            if !environments.is_null() {
                params["environments"] = environments;
            }
            params["runtimeWorkspaceRoots"] = crate::session::child_roots(policy, &req.cwd);
            params["modelProvider"] = policy["modelProvider"].clone();
        }
        let response = app.call("thread/start", params).await?;
        let id = mapping::string(&response["thread"], "id")
            .ok_or_else(|| unavailable("Codex returned a thread without an id"))?;
        let live = Live::register(app, id, sink, catalog, false)?;
        if arco_agent_api::SINGLE_SUBMISSION.try_with(|_| ()).is_ok()
            && req.options.get("model").is_some_and(|model| {
                [
                    response["model"].as_str(),
                    response["thread"]["model"].as_str(),
                ]
                .into_iter()
                .flatten()
                .any(|actual| !actual.is_empty() && actual != model)
            })
        {
            live.detach().await;
            return Err(AgentError::new(
                arco_proto::rpc::ErrorCode::BadRequest,
                "Codex started a different model. Review the destination again.",
            ));
        }
        if let Some((parent, turn, expected)) = parent
            && (!parent.child_policy_matches(turn, &expected)
                || !crate::session::has_access_of(&expected, &response, &req.cwd)
                || req
                    .options
                    .get("model")
                    .is_some_and(|model| response["model"].as_str() != Some(model)))
        {
            live.detach().await;
            return Err(bad_request(
                "Codex could not confirm the parent access and requested child model",
            ));
        }
        live.hydrate(&response, 0, &req.options)?;
        if let Err(error) = arco_agent_api::settle_access(live.as_ref()).await {
            live.detach().await;
            return Err(error);
        }
        if let Err(error) = live
            .start_turn(
                content,
                input,
                turn_options,
                req.options.get("mode").map(String::as_str),
                true,
            )
            .await
        {
            live.detach().await;
            return Err(error);
        }
        Ok(live)
    }
}
