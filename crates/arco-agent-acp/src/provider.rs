use super::*;

#[async_trait]
impl Agent for AcpAgent {
    fn validate_takeover(
        &self,
        content: &[arco_proto::ContentBlock],
        _cwd: &std::path::Path,
        _images: bool,
    ) -> arco_agent_api::Result<()> {
        mapping::prompt(content, _cwd, _images).map(|_| ())
    }

    fn id(&self) -> &str {
        &self.id
    }

    fn snapshot(&self) -> Option<AgentInfo> {
        let spec = self.resolved_spec();
        let installed = spec.is_ok();
        let path = spec
            .ok()
            .map(|spec| spec.program.to_string_lossy().into_owned());
        let runtime = self
            .runtime
            .try_lock()
            .ok()
            .and_then(|current| current.clone());
        let caps = runtime.as_ref().map(|runtime| &runtime.capabilities);
        let steering = caps.map(|caps| caps.steering || caps.kiro_steering);
        Some(AgentInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            kind: AgentKind::Acp,
            installed,
            path,
            folder: self.shown_folder(),
            version: self.version.get().cloned().flatten(),
            auth: AgentAuth::default(),
            capabilities: AgentCapabilities {
                mid_turn_input: steering.unwrap_or_else(|| {
                    let version = self.version.get().and_then(|version| version.as_deref());
                    self.steering || self.dialect.steers(version)
                }),
                history_edit: self.history_edit_capabilities(),
                side_question: caps.is_some_and(|caps| caps.side_question),
                ..AgentCapabilities::default()
            },
            error: (!installed).then(|| self.missing_program()),
            rate_limits: Vec::new(),
            rate_limits_updated_at: None,
            rate_limits_source: None,
            rate_limits_external: false,
        })
    }

    async fn info(&self) -> AgentInfo {
        self.probe_info(QUOTA_MAX_AGE).await
    }

    async fn refresh_info(&self) -> AgentInfo {
        self.probe_info(Duration::ZERO).await
    }

    async fn authenticate(&self, method_id: &str) -> Result<arco_agent_api::SignIn> {
        self.sign_in(method_id).await
    }

    async fn sign_out(&self, _method_id: Option<&str>) -> Result<Option<String>> {
        self.log_out().await.map(|()| None)
    }

    fn process_auth(&self) -> Option<AuthState> {
        if !self.dialect.reports_auth() {
            return None;
        }
        self.connection
            .lock()
            .unwrap()
            .upgrade()
            .filter(|connection| connection.alive())
            .map(|connection| connection.auth_state())
    }

    async fn recover_auth(&self) -> Result<bool> {
        let Some(previous_method) = &self.previous_method else {
            return Ok(false);
        };
        let Some(runtime) = self.runtime.lock().await.clone() else {
            return Ok(false);
        };
        let needs_method = previous_method.lock().unwrap().is_none()
            && runtime.connection.auth_state() == AuthState::Required;
        let fallback = if needs_method
            && runtime
                .methods
                .iter()
                .any(|method| method.id == "devin-browser")
        {
            match self.resolved_spec() {
                Ok(spec) if devin_auth_status(&spec).await.0 == AuthState::Ok => {
                    Some("devin-browser")
                }
                _ => None,
            }
        } else {
            None
        };
        runtime.connection.recover_auth(fallback).await
    }

    fn options_need_session(&self) -> bool {
        true
    }

    async fn options(
        &self,
        cwd: Option<&Path>,
        _selected: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        self.options_without_session(cwd).await
    }

    fn prepare_options_on_cache_miss(&self) -> bool {
        self.dialect.prepares_options()
    }

    async fn warm_draft(
        &self,
        cwd: Option<&Path>,
        _native_id: Option<&str>,
        _options: &BTreeMap<String, String>,
    ) -> Result<()> {
        // session/new writes an empty database. Only negotiate the shared connection.
        if self.dialect.starts_early() && !self.runtime_running() {
            self.runtime(cwd).await?;
        }
        Ok(())
    }

    async fn options_without_session(&self, cwd: Option<&Path>) -> Result<AgentOptions> {
        if self.dialect.lists_options() {
            let cwd = self.cwd(cwd)?;
            let runtime = self.runtime(Some(&cwd)).await?;
            if runtime.capabilities.options {
                return runtime.catalogue(&cwd).await;
            }
            return Ok(AgentOptions::default());
        }
        if !self.dialect.presets_permissions() {
            return Ok(AgentOptions::default());
        }
        let cwd = self.cwd(cwd)?;
        let runtime = self.runtime(Some(&cwd)).await?;
        Ok(AgentOptions {
            options: runtime
                .permission_preset(&cwd, None)
                .await?
                .into_iter()
                .collect(),
            commands: Vec::new(),
        })
    }

    async fn prepare_options(
        &self,
        cwd: Option<&Path>,
        selected: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        let cwd = self.cwd(cwd)?;
        let runtime = self.runtime(Some(&cwd)).await?;
        if self.dialect.lists_options() && selected.is_empty() && runtime.capabilities.options {
            return runtime.catalogue(&cwd).await;
        }
        let _lifecycle = runtime.connection.lifecycle.lock().await;
        let previous = runtime.prepared.lock().unwrap().take();
        let session = match previous {
            Some((created, session))
                if session.cwd == cwd
                    && created.elapsed() < PREPARED_TTL
                    && session.tools.fits() =>
            {
                session
            }
            previous => {
                if let Some((_, session)) = previous {
                    runtime.discard_prepared(session).await;
                }
                let permissions = runtime.permission_preset(&cwd, None).await?;
                self.new_session(&runtime, cwd, None, permissions.as_ref())
                    .await?
            }
        };
        let (allowed, mut selected) = children::take(selected)?;
        selected.remove(KIRO_PERMISSIONS);
        let applied = apply_options(&session, &selected, true).await;
        let mut options = session.options();
        if runtime.capabilities.tool_servers {
            children::show(&mut options.options, allowed);
        }
        *runtime.prepared.lock().unwrap() = Some((Instant::now(), session));
        applied?;
        Ok(options)
    }

    async fn list(&self, cursor: Option<String>) -> Result<SessionPage> {
        if cursor.is_none()
            && let Ok(Some(page)) = self.list_without_runtime().await
        {
            for record in &page.sessions {
                if let Some(cwd) = &record.cwd {
                    self.remember(&record.native_id, cwd);
                }
            }
            return Ok(page);
        }
        let runtime = self.runtime(None).await?;
        self.list_on(&runtime, cursor).await
    }

    async fn list_without_runtime(&self) -> Result<Option<SessionPage>> {
        if self.dialect == Dialect::Devin {
            return devin_history::list(&self.spec).await;
        }
        Ok(None)
    }

    async fn read_without_runtime(&self, native_id: &str) -> Result<Option<Transcript>> {
        if self.dialect == Dialect::Devin {
            return devin_history::read(&self.spec, native_id).await;
        }
        Ok(None)
    }

    async fn read(&self, native_id: &str, cwd: Option<&Path>) -> Result<Transcript> {
        let snapshot = self.read_without_runtime(native_id).await;
        if let Ok(Some(transcript)) = snapshot {
            return Ok(transcript);
        }
        let mut transcript = self.read_replay(native_id, cwd).await.map_err(|error| {
            if let Err(snapshot_error) = snapshot {
                return AgentError::new(
                    error.code,
                    format!("{}; local history: {snapshot_error}", error.message),
                );
            }
            error
        })?;
        if self.dialect == Dialect::Kiro {
            kiro_history::enrich_replay(&self.spec, native_id, &mut transcript).await;
        }
        Ok(transcript)
    }

    async fn start(&self, req: StartRequest, sink: EventSink) -> Result<Arc<dyn Session>> {
        arco_agent_api::preparing_prompt();
        let cwd = self.cwd(Some(&req.cwd))?;
        let runtime = self.runtime(Some(&cwd)).await?;
        mapping::prompt(&req.content, &cwd, runtime.capabilities.image)?;
        let (_, mut choices) = children::take(&req.options)?;
        let permissions = runtime
            .permission_preset(&cwd, choices.remove(KIRO_PERMISSIONS).as_deref())
            .await?;
        let uses_default_permissions = permissions
            .as_ref()
            .is_none_or(|option| option.current_value == KIRO_DEFAULT_PERMISSIONS);
        let (session, reused) = {
            let _lifecycle = runtime.connection.lifecycle.lock().await;
            let previous = runtime.prepared.lock().unwrap().take();
            match previous {
                Some((created, session))
                    if session.cwd == cwd
                        && created.elapsed() < PREPARED_TTL
                        && uses_default_permissions
                        && session.tools.fits() =>
                {
                    session.tools.activate();
                    session.activate(&Value::Null, sink);
                    (session, true)
                }
                previous => {
                    if let Some((_, session)) = previous {
                        runtime.discard_prepared(session).await;
                    }
                    (
                        self.new_session(&runtime, cwd.clone(), Some(sink), permissions.as_ref())
                            .await?,
                        false,
                    )
                }
            }
        };
        session.capture_initial_options();
        self.remember(&session.id, &cwd);
        Self::activate_session(session, choices, reused, runtime, req.content).await
    }

    async fn attach(
        &self,
        native_id: &str,
        cwd: Option<&Path>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        self.attach_with_options(native_id, cwd, BTreeMap::new(), sink)
            .await
    }

    fn resume_option_at_launch(&self, id: &str) -> bool {
        self.dialect.presets_permissions() && id == KIRO_PERMISSIONS
    }

    fn resume_option_requires_detach(&self, id: &str) -> bool {
        self.resume_option_at_launch(id)
    }

    async fn attach_with_options(
        &self,
        native_id: &str,
        cwd: Option<&Path>,
        options: BTreeMap<String, String>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        let runtime = self.runtime(cwd).await?;
        let method = if runtime.capabilities.resume && !runtime.capabilities.kiro_presets {
            "session/resume"
        } else if runtime.capabilities.load {
            "session/load"
        } else {
            return Err(AgentError::new(
                ErrorCode::NotResumable,
                "ACP agent cannot attach sessions",
            ));
        };
        let cwd = self.stored_cwd(&runtime, native_id, cwd).await?;
        let permissions = runtime
            .permission_preset(&cwd, options.get(KIRO_PERMISSIONS).map(String::as_str))
            .await?;
        let _lifecycle = runtime.connection.lifecycle.lock().await;
        let session = AcpSession::new(
            Arc::clone(&runtime.connection),
            native_id.to_owned(),
            cwd.clone(),
            &runtime.capabilities,
            None,
            false,
        );
        // History already belongs to the core. Treating the messages replayed here as live would
        // create a phantom autonomous turn.
        let replaying = self.dialect.replays_while_loading() && method == "session/load";
        if replaying {
            session.set_awaiting_first_prompt(true);
        }
        session.set_permission_preset(permissions.clone());
        runtime.connection.register(native_id, &session)?;
        let live = Arc::downgrade(&session);
        let reply = runtime
            .connection
            .call_ordered(
                method,
                with_permissions(
                    session_params(
                        native_id,
                        &cwd,
                        &runtime.capabilities,
                        self.connector.as_ref(),
                    ),
                    permissions.as_ref(),
                ),
                move |reply| {
                    if let (Ok(value), Some(session)) = (reply, live.upgrade()) {
                        session.activate(value, sink);
                        if replaying {
                            session.set_awaiting_first_prompt(false);
                        }
                    }
                },
            )
            .await;
        runtime.connection.observe_auth(method, &reply);
        if let Err(error) = reply {
            runtime.connection.unregister(native_id);
            return Err(load_error(error, self.dialect, native_id, &cwd));
        }
        self.remember(native_id, &cwd);
        Ok(session)
    }

    async fn fork(
        &self,
        native_id: &str,
        cwd: Option<&Path>,
        turn_id: Option<&str>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        let runtime = self.runtime(cwd).await?;
        if turn_id.is_some() && !runtime.capabilities.magpie_history {
            return Err(AgentError::new(
                ErrorCode::BadRequest,
                "This ACP agent only supports forking the whole session",
            ));
        }
        if !runtime.capabilities.fork {
            return Err(AgentError::new(
                ErrorCode::NotResumable,
                "ACP agent does not support native session forking",
            ));
        }
        let cwd = self.stored_cwd(&runtime, native_id, cwd).await?;
        let _lifecycle = runtime.connection.lifecycle.lock().await;
        let _capture = runtime.connection.capture_new();
        let mut params = session_params(
            native_id,
            &cwd,
            &runtime.capabilities,
            self.connector.as_ref(),
        );
        if let Some(turn) = turn_id {
            params["turnId"] = json!(turn);
        }
        let result = runtime.call("session/fork", params).await?;
        let id = string(&result, "sessionId").ok_or_else(|| {
            AgentError::new(ErrorCode::Internal, "ACP session/fork omitted sessionId")
        })?;
        let session = AcpSession::new(
            Arc::clone(&runtime.connection),
            id.clone(),
            cwd.clone(),
            &runtime.capabilities,
            Some(sink),
            false,
        );
        session.initialize(&result);
        runtime.connection.register(&id, &session)?;
        session.capture_initial_options();
        self.remember(&id, &cwd);
        Ok(session)
    }

    async fn shutdown(&self) {
        let mut current = self.runtime.lock().await;
        if let Some(runtime) = current.take() {
            let prepared = runtime.prepared.lock().unwrap().take();
            if let Some((_, session)) = prepared {
                let _ =
                    tokio::time::timeout(Duration::from_secs(2), runtime.discard_prepared(session))
                        .await;
            }
            runtime.connection.stop().await;
        }
    }

    fn history_edit_capabilities(&self) -> arco_proto::HistoryEditCapabilities {
        let supported = self
            .magpie_history
            .load(std::sync::atomic::Ordering::Acquire);
        arco_proto::HistoryEditCapabilities {
            rollback_conversation: supported,
            rewind_files: supported,
            preview_rewind_files: supported,
            ..Default::default()
        }
    }

    async fn rollback_conversation(
        &self,
        id: &str,
        cwd: Option<&Path>,
        before: &str,
        last: &str,
    ) -> Result<()> {
        let runtime = self.runtime(cwd).await?;
        if !runtime.capabilities.magpie_history {
            return Err(AgentError::new(
                ErrorCode::BadRequest,
                "The agent does not support conversation rollback",
            ));
        }
        let cwd = self.stored_cwd(&runtime, id, cwd).await?;
        let _lifecycle = runtime.connection.lifecycle.lock().await;
        runtime.call("_magpie/session/rollback", json!({"sessionId":id,"cwd":cwd,"beforeTurnId":before,"lastSeenUserMessageId":last})).await?;
        Ok(())
    }

    /// The process signs in itself, and its conversations follow. Only a sign-in in a terminal
    /// needs a new one.
    async fn forget_account(&self) -> bool {
        let runtime = self.runtime.lock().await.clone();
        if let Some(runtime) = runtime {
            runtime.forget_prepared().await;
        }
        self.email.lock().unwrap().take();
        // Its sign-in is a file, which goes only once nothing can write it again.
        self.added
    }

    async fn maintain(&self) {
        let runtime = self.runtime.lock().await.clone();
        if let Some(runtime) = runtime {
            let _lifecycle = runtime.connection.lifecycle.lock().await;
            if let Some(session) = runtime.take_expired_prepared() {
                let _ =
                    tokio::time::timeout(Duration::from_secs(2), runtime.discard_prepared(session))
                        .await;
            }
        }
    }

    fn runtime_running(&self) -> bool {
        self.connection
            .lock()
            .unwrap()
            .upgrade()
            .is_some_and(|connection| connection.alive())
    }

    fn session_watch(&self) -> Option<SessionWatch> {
        match self.dialect {
            Dialect::Kiro => Some(SessionWatch {
                paths: vec![kiro_history::sessions_root(&self.spec)?],
                relevant: |name| name == "session.json",
            }),
            Dialect::Devin => Some(SessionWatch {
                paths: vec![devin_history::store_path(&self.spec)?.parent()?.to_owned()],
                relevant: |name| name.starts_with("sessions.db"),
            }),
            _ => None,
        }
    }
}

impl AcpAgent {
    // Other ACP implementations may report the adapter version instead of the CLI.
    async fn installed_version(&self, spec: Option<&SpawnSpec>) -> Option<String> {
        let spec = spec?;
        self.version
            .get_or_init(|| version(spec.clone()))
            .await
            .clone()
    }
}

impl AcpAgent {
    async fn activate_session(
        session: Arc<crate::session::AcpSession>,
        choices: std::collections::BTreeMap<String, String>,
        reused: bool,
        runtime: Arc<Runtime>,
        content: Vec<arco_proto::ContentBlock>,
    ) -> Result<Arc<dyn Session>> {
        let applied = apply_options(&session, &choices, reused)
            .await
            .and_then(|()| {
                let current = session.options().options;
                if let Some((id, value)) = choices.iter().find(|(id, value)| {
                    !current
                        .iter()
                        .any(|option| option.id == **id && option.current_value == **value)
                }) {
                    return Err(AgentError::new(
                        ErrorCode::BadRequest,
                        format!("The agent did not apply {id}={value}. Load the available options and try again"),
                    ));
                }
                Ok(())
            });
        match applied {
            Ok(()) => {}
            Err(error) => {
                // Prompt has not been sent yet; clean up the empty native session when supported.
                let _lifecycle = runtime.connection.lifecycle.lock().await;
                runtime.discard_prepared(session).await;
                return Err(error);
            }
        }
        if let Err(error) = arco_agent_api::settle_access(session.as_ref()).await {
            session.detach().await;
            return Err(error);
        }
        if let Err(error) = session.send(content).await {
            session.detach().await;
            return Err(error);
        }
        Ok(session)
    }
}

impl AcpAgent {
    async fn probe_info(&self, quota_max_age: Duration) -> AgentInfo {
        let spec = self.resolved_spec();
        let installed = spec.is_ok();
        let path = spec
            .as_ref()
            .ok()
            .map(|spec| spec.program.to_string_lossy().into_owned());
        let version = self.installed_version(spec.as_ref().ok());
        let probes = async {
            let auth = match &spec {
                Ok(spec) if self.dialect.signs_in_per_process() => devin_auth_status(spec).await,
                _ => (AuthState::Unknown, None),
            };
            let quota = async {
                match (&self.quota, &spec) {
                    (Some(reader), Ok(spec)) => {
                        reader.read(&self.command(spec), quota_max_age).await
                    }
                    _ => None,
                }
            };
            let identity = self.read_identity(spec.as_ref().ok());
            let (runtime, quota, identity) = tokio::join!(self.runtime(None), quota, identity);
            let auth = AgentAuth {
                state: identity.as_ref().map_or(auth.0, |(state, _)| *state),
                account: auth.1,
                email: identity.and_then(|(_, email)| email),
                ..AgentAuth::default()
            };
            (auth, runtime, quota)
        };
        let (version, (auth, runtime, quota)) = if self.handshake_version_only {
            let result = probes.await;
            (self.version.get().cloned().flatten(), result)
        } else if self.dialect.handshake_version() {
            let result = probes.await;
            (version.await, result)
        } else {
            tokio::join!(version, probes)
        };
        let (rate_limits, rate_limits_updated_at) =
            quota.map_or((Vec::new(), None), |(limits, at)| (limits, Some(at)));
        let info = AgentInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            kind: AgentKind::Acp,
            installed,
            path,
            folder: self.shown_folder(),
            version,
            auth,
            capabilities: AgentCapabilities::default(),
            error: None,
            rate_limits,
            rate_limits_updated_at,
            rate_limits_source: None,
            rate_limits_external: false,
        };
        let mut info = self.provider_info(runtime, info).await;
        self.remember_email(&mut info.auth);
        info
    }

    async fn provider_info(&self, runtime: Result<Arc<Runtime>>, mut info: AgentInfo) -> AgentInfo {
        match runtime {
            Ok(runtime) => {
                let caps = &runtime.capabilities;
                info.capabilities = AgentCapabilities {
                    image_input: caps.image,
                    mid_turn_input: caps.steering || caps.kiro_steering,
                    resume: caps.load || caps.resume,
                    list_sessions: caps.list,
                    fork: arco_proto::ForkCapabilities {
                        whole: caps.fork,
                        at_turn: caps.fork && caps.magpie_history,
                    },
                    history_edit: self.history_edit_capabilities(),
                    side_question: caps.side_question,
                    mention_targets: false,
                };
                info.auth.methods.clone_from(&runtime.methods);
                self.read_auth_status(&runtime, &mut info.auth).await;
                if !self.dialect.signs_in_per_process()
                    && caps.list
                    && runtime.connection.auth_state() == AuthState::Unknown
                {
                    runtime
                        .auth_probe
                        .get_or_init(|| async {
                            let result = tokio::time::timeout(
                                Duration::from_secs(5),
                                runtime.connection.call("session/list", json!({})),
                            )
                            .await;
                            if let Ok(reply) = result {
                                runtime.connection.observe_auth("session/list", &reply);
                            }
                        })
                        .await;
                }
                let process_auth = runtime.connection.auth_state();
                if process_auth != AuthState::Unknown
                    && !(self.dialect == Dialect::Antigravity
                        && info.auth.state == AuthState::Required)
                {
                    info.auth.state = process_auth;
                }
                if self.dialect == Dialect::Antigravity {
                    if info.auth.state == AuthState::Required {
                        info.auth.email = None;
                        info.auth.account = None;
                    } else if let Some(plan) = runtime.connection.account_plan() {
                        // The quota card uses this label. Only the separate email identifies
                        // the current sign-in for team launches.
                        info.auth.account = Some(plan);
                    }
                }
                info.auth.can_sign_out = caps.logout && info.auth.state == AuthState::Ok;
            }
            Err(error) => info.error = Some(error.message),
        }
        info
    }
}

impl AcpAgent {
    pub fn with_connector(mut self, connector: Option<arco_proto::rpc::McpServer>) -> Self {
        self.connector = connector;
        self
    }
}

/// ACP stdio is independent of the optional HTTP transport for child tools.
pub(super) fn tool_servers(
    capabilities: &Capabilities,
    connector: Option<&arco_proto::rpc::McpServer>,
) -> Value {
    let mut servers = Vec::new();
    if let Some(server) = connector.filter(|s| s.enabled) {
        servers.push(
            json!({"name":server.name, "command":server.command, "args":server.args, "env":[]}),
        );
    }
    if let Some(server) = ToolServer::computer() {
        if capabilities.tool_servers {
            servers.push(
                json!({"type":"http","name":ToolServer::COMPUTER_NAME,"url":server.url,
                "headers":[{"name":"Authorization","value":server.authorization()}]}),
            );
        } else if let Ok(exe) = std::env::current_exe() {
            servers.push(json!({"name":ToolServer::COMPUTER_NAME,"command":exe,
                "args":["--computer-mcp",server.url],
                "env":[{"name":ToolServer::COMPUTER_TOKEN,"value":server.token}]}));
        }
    }
    if let Some(server) = ToolServer::offered().filter(|_| capabilities.tool_servers) {
        servers.push(json!({
            "type": "http", "name": ToolServer::NAME, "url": server.url,
            "headers": [{"name": "Authorization", "value": server.authorization()}],
        }));
    }
    Value::Array(servers)
}

pub(super) fn session_params(
    id: &str,
    cwd: &Path,
    capabilities: &Capabilities,
    connector: Option<&arco_proto::rpc::McpServer>,
) -> Value {
    json!({ "sessionId": id, "cwd": cwd, "mcpServers": tool_servers(capabilities, connector) })
}

#[tokio::test]
async fn computer_use_prefers_http_and_preserves_stdio_connectors() {
    let local = arco_proto::rpc::McpServer {
        name: "hindsight-vm".into(),
        command: "python".into(),
        enabled: true,
        ..Default::default()
    };
    let computer = ToolServer {
        url: "http://127.0.0.1:4777/api/computer-tools".into(),
        token: "test-token".into(),
    };
    ToolServer::with_computer(
        Some(children::ComputerServer::new(computer, Arc::new(()))),
        async {
            let mut caps = Capabilities::default();
            let servers = tool_servers(&caps, Some(&local));
            assert_eq!(servers[0]["name"], "hindsight-vm");
            assert_eq!(servers[1]["args"][0], "--computer-mcp");
            assert_eq!(servers[1]["env"][0]["value"], "test-token");
            assert!(!servers[1]["args"].to_string().contains("test-token"));
            caps.tool_servers = true;
            let params = session_params("existing", Path::new("."), &caps, Some(&local));
            assert_eq!(params["mcpServers"][1]["type"], "http");
            assert_eq!(
                params["mcpServers"][1]["headers"][0]["value"],
                "Bearer test-token"
            );
            assert!(ToolServer::offered().is_none());
        },
    )
    .await;
}

#[test]
fn the_selected_stdio_connector_does_not_require_http_or_child_tools() {
    let caps = Capabilities::default();
    let mut server = arco_proto::rpc::McpServer {
        name: "hindsight-vm".into(),
        enabled: true,
        command: "python".into(),
        args: vec!["-I".into(), "-B".into(), "connect.py".into()],
        ..Default::default()
    };
    let servers = json!([{"name":"hindsight-vm","command":"python","args":["-I","-B","connect.py"],"env":[]}]);
    assert_eq!(tool_servers(&caps, Some(&server)), servers);
    assert_eq!(
        session_params("session", Path::new("."), &caps, Some(&server))["mcpServers"],
        servers
    );
    server.enabled = false;
    assert_eq!(tool_servers(&caps, Some(&server)), json!([]));
    assert_eq!(tool_servers(&caps, None), json!([]));
}

pub(super) fn with_permissions(mut params: Value, permissions: Option<&ConfigOption>) -> Value {
    if let Some(option) =
        permissions.filter(|option| option.current_value != KIRO_DEFAULT_PERMISSIONS)
    {
        params["_meta"] = json!({ "kiro": { "policyPreset": [option.current_value] } });
    }
    params
}
