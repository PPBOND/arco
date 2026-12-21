use super::*;

pub(super) fn agy_supports_steering(version: &str) -> bool {
    let mut parts = version.trim().trim_start_matches('v').split('.');
    let mut part = || parts.next()?.parse::<u32>().ok();
    matches!((part(), part(), part()), (Some(a), Some(b), Some(c)) if (a,b,c) >= (1,5,15))
}

#[test]
fn agy_steering_needs_a_supported_cli() {
    for version in ["1.5.15", "1.5.30", "1.6.0", "2.0.0"] {
        assert!(agy_supports_steering(version));
    }
    for version in ["", "unknown", "1.5.14", "1.5.15-beta", "1.5"] {
        assert!(!agy_supports_steering(version));
    }
}

impl AcpAgent {
    pub fn new(id: impl Into<String>, name: impl Into<String>, spec: SpawnSpec) -> Self {
        let id = id.into();
        Self {
            steering: false,
            previous_method: (id == "devin").then(|| Arc::new(Mutex::new(None))),
            id,
            name: name.into(),
            spec,
            version: OnceCell::new(),
            runtime: AsyncMutex::new(None),
            directories: Mutex::new(HashMap::new()),
            connection: Mutex::new(Weak::new()),
            quota: None,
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
            spec.cwd = cwd.map(Path::to_owned);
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
                        "elicitation": { "form": {} }
                    },
                    "clientInfo": { "name": "arco", "version": env!("CARGO_PKG_VERSION") }
                }),
            )
            .await;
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
        // Antigravity reports the CLI version in the mandatory ACP handshake.
        // Keep the same per-agent lifetime as the command fallback.
        if self.id == "antigravity"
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
        let kiro_steering = self.id == "kiro" && agent["_meta"]["kiro"].is_object();
        let kiro_presets = kiro_steering
            && array(&agent["_meta"]["kiro"]["extensionMethods"])
                .any(|method| method.as_str() == Some(KIRO_LIST_PRESETS));
        let runtime = Arc::new(Runtime {
            connection,
            prepared: Mutex::new(None),
            auth_probe: OnceCell::new(),
            capabilities: Capabilities {
                image: agent["promptCapabilities"]["image"]
                    .as_bool()
                    .unwrap_or_default(),
                steering: self.steering
                    || (self.id == "antigravity"
                        && initial["agentInfo"]["version"]
                            .as_str()
                            .is_some_and(agy_supports_steering))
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
                quota: self.quota.clone().zip(self.resolved_spec().ok()),
            },
            methods: array(&initial["authMethods"])
                .filter_map(|method| {
                    Some(AuthMethod {
                        id: string(method, "id")?,
                        name: string(method, "name")?,
                        description: string(method, "description"),
                    })
                })
                .collect(),
        });
        *current = Some(Arc::clone(&runtime));
        *self.connection.lock().unwrap() = Arc::downgrade(&runtime.connection);
        Ok(runtime)
    }

    pub(super) fn resolved_spec(&self) -> Result<SpawnSpec> {
        let mut spec = self.spec.clone();
        spec.program = resolve(&self.spec.program).ok_or_else(|| {
            AgentError::new(
                ErrorCode::AgentUnavailable,
                format!("ACP binary not found: {}", self.spec.program.display()),
            )
        })?;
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
        if self.id == "kiro" {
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
        let agent = self.id.clone();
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
                    session_params(&native_id, &cwd),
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
                return Err(session_error(error, &agent, &native_id));
            }
            runtime.close_session(&native_id).await;
            let result = transcript.lock().unwrap().take().unwrap_or_default();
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
                with_permissions(json!({ "cwd": cwd, "mcpServers": [] }), permissions),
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
