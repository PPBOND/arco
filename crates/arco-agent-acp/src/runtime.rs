use super::*;

fn cli_installed(cli: &str) -> bool {
    let names = if cfg!(windows) {
        [".exe", ".cmd", ".bat"]
            .map(|ext| format!("{cli}{ext}"))
            .to_vec()
    } else {
        vec![cli.to_owned()]
    };
    arco_agent_api::detection::path_index()
        .find(&names)
        .is_some()
}

impl AcpAgent {
    pub fn new(id: impl Into<String>, name: impl Into<String>, spec: SpawnSpec) -> Self {
        let id = id.into();
        let dialect = Dialect::of(&id);
        Self {
            steering: false,
            magpie_history: false.into(),
            handshake_version_only: false,
            adapted_cli: None,
            previous_method: dialect
                .signs_in_per_process()
                .then(|| Arc::new(Mutex::new(None))),
            id,
            dialect,
            name: name.into(),
            spec,
            connector: None,
            version: OnceCell::new(),
            runtime: AsyncMutex::new(None),
            directories: Mutex::new(HashMap::new()),
            connection: Mutex::new(Weak::new()),
            quota: None,
            folder: None,
            added: false,
            email: Mutex::default(),
        }
    }

    pub fn antigravity() -> Self {
        Self::new("antigravity", "Antigravity", standard_spec("agy"))
            .with_quota(QuotaCommand::ANTIGRAVITY)
    }

    pub fn devin() -> Self {
        let mut spec = standard_spec("devin");
        spec.args
            .extend(["--process-model".into(), "in-process".into()]);
        Self::new("devin", "Devin", spec)
    }

    pub fn with_mid_turn_input(mut self, enabled: bool) -> Self {
        self.steering = enabled;
        self
    }

    /// A script launcher would report its interpreter's version for `--version`.
    pub fn with_handshake_version(mut self) -> Self {
        self.handshake_version_only = true;
        self
    }

    /// The configured program is a separate ACP adapter for this CLI, installed from npm.
    pub fn with_adapted_cli(mut self, cli: &'static str) -> Self {
        self.adapted_cli = Some(cli);
        self
    }

    /// An installed CLI without its adapter would otherwise look like a failed detection.
    pub(super) fn missing_program(&self) -> String {
        let program = self.spec.program.display();
        match self.adapted_cli {
            Some(cli) if cli_installed(cli) => format!(
                "{} is installed, but Arco also needs its ACP adapter. Run: npm install -g {program}",
                self.name
            ),
            _ => format!("ACP binary not found: {program}"),
        }
    }

    /// The folder of the account that `spec` runs with. `added` is an agent beside the one that
    /// the harness has by itself.
    pub fn with_folder(mut self, folder: PathBuf, added: bool) -> Self {
        self.folder = Some(folder);
        self.added = added;
        self
    }

    /// The agent reports account quota through its own command; ACP has no quota message.
    pub fn with_quota(mut self, command: QuotaCommand) -> Self {
        self.quota = Some(quota::QuotaReader::new(command));
        self
    }

    pub async fn wire_log(&self) -> Option<Arc<WireLog>> {
        self.runtime
            .lock()
            .await
            .as_ref()
            .map(|runtime| runtime.connection.log())
    }

    pub(super) async fn runtime(&self, cwd: Option<&Path>) -> Result<Arc<Runtime>> {
        let mut current = self.runtime.lock().await;
        if let Some(runtime) = current
            .as_ref()
            .filter(|runtime| runtime.connection.alive())
        {
            return Ok(Arc::clone(runtime));
        }
        *current = None;
        let mut spec = self.resolved_spec()?;
        if spec.cwd.is_none() {
            // A missing folder would fail the start and blame the program.
            spec.cwd = cwd.filter(|cwd| cwd.is_dir()).map(Path::to_owned);
        }
        let connection =
            Connection::spawn(spec, self.previous_method.clone(), self.id.clone()).await?;
        let initial = connection
            .call(
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientCapabilities": {
                        "fs": { "readTextFile": false, "writeTextFile": false },
                        "terminal": false,
                        "auth": { "terminal": true },
                        "elicitation": { "form": {} }
                    },
                    "clientInfo": { "name": "arco", "version": env!("CARGO_PKG_VERSION") }
                }),
            )
            .await;
        connection.observe_auth("initialize", &initial);
        let initial = match initial {
            Ok(initial) => initial,
            Err(error) => return Err(connection.startup_error(error).await),
        };
        if initial["protocolVersion"].as_u64() != Some(1) {
            return Err(AgentError::new(
                ErrorCode::AgentUnavailable,
                "Agent did not negotiate ACP v1",
            ));
        }
        if (self.dialect.handshake_version() || self.handshake_version_only)
            && let Some(version) = initial["agentInfo"]["version"]
                .as_str()
                .map(str::trim)
                .filter(|value| {
                    !value.is_empty() && value.len() <= 128 && !value.contains(char::is_control)
                })
        {
            let _ = self.version.set(Some(version.to_owned()));
        }
        self.register_runtime(initial, connection, current)
    }

    fn register_runtime(
        &self,
        initial: Value,
        connection: Arc<crate::wire::Connection>,
        mut current: tokio::sync::MutexGuard<'_, Option<Arc<Runtime>>>,
    ) -> Result<Arc<Runtime>> {
        let agent = &initial["agentCapabilities"];
        let session = &agent["sessionCapabilities"];
        let supports = |key: &str| session[key].is_object() || session[key].as_bool() == Some(true);
        let magpie = self.dialect == Dialect::Magpie;
        let magpie_history = magpie && session["_meta"]["arco.dev/historyEdit"] == true;
        self.magpie_history
            .store(magpie_history, std::sync::atomic::Ordering::Release);
        let kiro_steering = self.dialect == Dialect::Kiro && agent["_meta"]["kiro"].is_object();
        let kiro_presets = kiro_steering
            && array(&agent["_meta"]["kiro"]["extensionMethods"])
                .any(|method| method.as_str() == Some(KIRO_LIST_PRESETS));
        let (methods, terminal_logins) = account::methods(&initial, self.dialect);
        let runtime = Arc::new(Runtime {
            connection,
            prepared: Mutex::new(None),
            auth_probe: OnceCell::new(),
            capabilities: Capabilities {
                options: supports("options"),
                image: agent["promptCapabilities"]["image"]
                    .as_bool()
                    .unwrap_or_default(),
                steering: self.steering
                    || self
                        .dialect
                        .steers(initial["agentInfo"]["version"].as_str())
                    || agent["promptCapabilities"]["midTurnInput"]
                        .as_bool()
                        .unwrap_or_default()
                    || agent["_meta"]["cognition.ai/midTurnPrompts"].as_bool() == Some(true),
                kiro_steering,
                kiro_presets,
                load: agent["loadSession"].as_bool().unwrap_or_default(),
                resume: supports("resume"),
                list: supports("list"),
                close: supports("close"),
                delete: supports("delete"),
                fork: supports("fork"),
                magpie_history,
                side_question: magpie && session["_meta"]["arco.dev/sideQuestion"] == true,
                logout: agent["auth"]["logout"].is_object(),
                auth_status: agent["auth"]["status"].is_object(),
                tool_servers: agent["mcpCapabilities"]["http"].as_bool() == Some(true),
                quota: self.quota.clone().zip(self.resolved_spec().ok()),
            },
            methods,
            terminal_logins,
        });
        *current = Some(Arc::clone(&runtime));
        *self.connection.lock().unwrap() = Arc::downgrade(&runtime.connection);
        Ok(runtime)
    }

    pub(super) fn resolved_spec(&self) -> Result<SpawnSpec> {
        let mut spec = self.spec.clone();
        spec.program = resolve(&self.spec.program)
            .ok_or_else(|| AgentError::new(ErrorCode::AgentUnavailable, self.missing_program()))?;
        Ok(spec)
    }

    pub(super) fn cwd(&self, cwd: Option<&Path>) -> Result<PathBuf> {
        let cwd = cwd
            .or(self.spec.cwd.as_deref())
            .unwrap_or_else(|| Path::new("."));
        std::path::absolute(cwd)
            .map_err(|error| AgentError::new(ErrorCode::BadRequest, error.to_string()))
    }

    pub(super) fn remember(&self, id: &str, cwd: &Path) {
        self.directories
            .lock()
            .unwrap()
            .insert(id.to_owned(), cwd.to_owned());
    }

    pub(super) async fn stored_cwd(
        &self,
        runtime: &Runtime,
        id: &str,
        cwd: Option<&Path>,
    ) -> Result<PathBuf> {
        if cwd.is_some() {
            return self.cwd(cwd);
        }
        let known = self.directories.lock().unwrap().get(id).cloned();
        if let Some(known) = known {
            return self.cwd(Some(&known));
        }
        if runtime.capabilities.list {
            let mut cursor = None;
            let mut visited = std::collections::HashSet::new();
            loop {
                let page = self.list_on(runtime, cursor).await?;
                if let Some(record) = page
                    .sessions
                    .into_iter()
                    .find(|record| record.native_id == id)
                {
                    return self.cwd(record.cwd.as_deref());
                }
                cursor = page.next_cursor;
                if !cursor
                    .as_ref()
                    .is_some_and(|cursor| visited.insert(cursor.clone()))
                {
                    break;
                }
            }
        }
        self.cwd(None)
    }

    pub(super) async fn list_on(
        &self,
        runtime: &Runtime,
        cursor: Option<String>,
    ) -> Result<SessionPage> {
        if !runtime.capabilities.list {
            return Ok(SessionPage {
                incomplete: true,
                ..Default::default()
            });
        }
        let params = cursor.map_or_else(|| json!({}), |cursor| json!({ "cursor": cursor }));
        let result = runtime.call("session/list", params).await?;
        let prepared = runtime
            .prepared
            .lock()
            .unwrap()
            .as_ref()
            .map(|(_, session)| session.id.clone());
        let mut sessions = array(&result["sessions"])
            .filter(|session| {
                session["sessionId"].as_str() != prepared.as_deref() || prepared.is_none()
            })
            .filter_map(|session| {
                mapping::record(
                    &self.id,
                    session,
                    runtime.capabilities.load || runtime.capabilities.resume,
                )
            })
            .collect::<Vec<_>>();
        if self.dialect == Dialect::Kiro {
            kiro_history::enrich_inventory(&self.spec, &mut sessions).await;
        }
        for record in &sessions {
            if let Some(cwd) = &record.cwd {
                self.remember(&record.native_id, cwd);
            }
        }
        Ok(SessionPage {
            sessions,
            next_cursor: string(&result, "nextCursor").filter(|cursor| !cursor.is_empty()),
            incomplete: result["sessions"].as_array().is_none_or(|sessions| {
                sessions
                    .iter()
                    .any(|session| session["sessionId"].as_str().is_none_or(str::is_empty))
            }),
        })
    }

    pub(super) async fn read_replay(
        &self,
        native_id: &str,
        cwd: Option<&Path>,
    ) -> Result<Transcript> {
        let runtime = self.runtime(cwd).await?;
        if !runtime.capabilities.load {
            return Err(AgentError::new(
                ErrorCode::NotResumable,
                "ACP agent does not support history replay",
            ));
        }
        let cwd = self.stored_cwd(&runtime, native_id, cwd).await?;
        let dialect = self.dialect;
        let native_id = native_id.to_owned();
        // A task owns the load, so a reader that stops waiting still closes what it loaded.
        tokio::spawn(async move {
            let _lifecycle = runtime.connection.lifecycle.lock().await;
            let session = AcpSession::new(
                Arc::clone(&runtime.connection),
                native_id.clone(),
                cwd.clone(),
                &runtime.capabilities,
                None,
                true,
            );
            runtime.connection.register(&native_id, &session)?;
            let transcript = Arc::new(Mutex::new(None));
            let replay = Arc::clone(&transcript);
            let capture = Arc::downgrade(&session);
            let reply = runtime
                .connection
                .call_ordered(
                    "session/load",
                    // Reading history must not start a user's MCP connector.
                    session_params(&native_id, &cwd, &runtime.capabilities, None),
                    move |reply| {
                        if reply.is_ok()
                            && let Some(session) = capture.upgrade()
                        {
                            *replay.lock().unwrap() = Some(session.take_replay());
                        }
                    },
                )
                .await;
            runtime.connection.observe_auth("session/load", &reply);
            if let Err(error) = reply {
                runtime.connection.unregister(&native_id);
                return Err(load_error(error, dialect, &native_id, &cwd));
            }
            runtime.close_session(&native_id).await;
            let mut result = transcript.lock().unwrap().take().unwrap_or_default();
            result.replayed = true;
            Ok::<_, AgentError>(result)
        })
        .await
        .map_err(|error| AgentError::new(ErrorCode::Internal, error.to_string()))?
    }

    pub(super) async fn new_session(
        &self,
        runtime: &Runtime,
        cwd: PathBuf,
        sink: Option<EventSink>,
        permissions: Option<&ConfigOption>,
    ) -> Result<Arc<AcpSession>> {
        let _capture = runtime.connection.capture_new();
        let result = runtime
            .call(
                "session/new",
                with_permissions(
                    json!({ "cwd": cwd, "mcpServers": tool_servers(&runtime.capabilities, self.connector.as_ref()) }),
                    permissions,
                ),
            )
            .await?;
        let id = string(&result, "sessionId").ok_or_else(|| {
            AgentError::new(ErrorCode::Internal, "ACP session/new omitted sessionId")
        })?;
        let session = AcpSession::new(
            Arc::clone(&runtime.connection),
            id.clone(),
            cwd,
            &runtime.capabilities,
            sink,
            false,
        );
        session.set_awaiting_first_prompt(true);
        session.set_permission_preset(permissions.cloned());
        session.initialize(&result);
        runtime.connection.register(&id, &session)?;
        session.capture_initial_options();
        Ok(session)
    }
}

impl Runtime {
    pub(super) async fn catalogue(&self, cwd: &Path) -> Result<AgentOptions> {
        let result = self.call("session/options", json!({"cwd":cwd})).await?;
        let mut config = mapping::Config::default();
        config.update(&result);
        let mut options = config.options();
        if self.capabilities.tool_servers {
            children::show(&mut options, false);
        }
        Ok(AgentOptions {
            options,
            commands: Vec::new(),
        })
    }

    pub(super) async fn permission_preset(
        &self,
        cwd: &Path,
        selected: Option<&str>,
    ) -> Result<Option<ConfigOption>> {
        let selected = selected.unwrap_or(KIRO_DEFAULT_PERMISSIONS);
        let presets = if self.capabilities.kiro_presets {
            self.call(KIRO_LIST_PRESETS, json!({ "cwd": cwd }))
                .await
                .ok()
        } else {
            None
        };
        let Some(allow_all) = presets.as_ref().and_then(|presets| {
            array(&presets["presets"]).find(|preset| preset["id"].as_str() == Some(KIRO_ALLOW_ALL))
        }) else {
            return if selected == KIRO_DEFAULT_PERMISSIONS {
                Ok(None)
            } else {
                Err(AgentError::new(
                    ErrorCode::BadRequest,
                    "This Kiro runtime does not offer the selected permission preset",
                ))
            };
        };
        if !matches!(selected, KIRO_DEFAULT_PERMISSIONS | KIRO_ALLOW_ALL) {
            return Err(AgentError::new(
                ErrorCode::BadRequest,
                "Unknown Kiro permission preset",
            ));
        }
        Ok(Some(ConfigOption {
            id: KIRO_PERMISSIONS.into(),
            name: "Permissions".into(),
            description: Some("Tool approval policy for this Kiro session".into()),
            category: ConfigCategory::Mode,
            current_value: selected.to_owned(),
            choices: vec![
                ConfigChoice {
                    value: KIRO_DEFAULT_PERMISSIONS.into(),
                    name: "Kiro defaults".into(),
                    description: Some("Use Kiro's configured permission rules".into()),
                    group: None,
                    danger: false,
                },
                ConfigChoice {
                    value: KIRO_ALLOW_ALL.into(),
                    name: string(allow_all, "name").unwrap_or_else(|| "Allow all".into()),
                    description: string(allow_all, "description"),
                    group: None,
                    danger: true,
                },
            ],
        }))
    }

    pub(super) async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let result = self.connection.call(method, params).await;
        self.connection.observe_auth(method, &result);
        result.map_err(agent_error)
    }

    pub(super) async fn close_session(&self, id: &str) {
        if self.capabilities.close {
            let _ = self.call("session/close", json!({ "sessionId": id })).await;
        }
        self.connection.unregister(id);
    }

    pub(super) async fn discard_prepared(&self, session: Arc<AcpSession>) {
        self.close_session(&session.id).await;
        if self.capabilities.delete {
            let _ = self
                .call("session/delete", json!({ "sessionId": session.id }))
                .await;
        }
    }

    /// Ends the session that waits for a first message.
    pub(super) async fn forget_prepared(&self) {
        let _lifecycle = self.connection.lifecycle.lock().await;
        let prepared = self.prepared.lock().unwrap().take();
        if let Some((_, session)) = prepared {
            let _ =
                tokio::time::timeout(Duration::from_secs(2), self.discard_prepared(session)).await;
        }
    }

    pub(super) fn take_expired_prepared(&self) -> Option<Arc<AcpSession>> {
        let mut prepared = self.prepared.lock().unwrap();
        if prepared
            .as_ref()
            .is_some_and(|(created, _)| created.elapsed() >= PREPARED_TTL)
        {
            return prepared.take().map(|(_, session)| session);
        }
        None
    }
}
