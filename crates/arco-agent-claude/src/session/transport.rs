use super::*;

/// The longest that a few words of a child wait for more before they show.
pub(super) const TEXT_DELAY: Duration = Duration::from_millis(250);

/// cmd.exe cannot transport JSON quotes. Pass a private file containing
/// environment references only, and keep it until the CLI has exited.
pub(super) struct BatchConfig(PathBuf);

impl Drop for BatchConfig {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn batch_config(spec: &mut SpawnSpec, config: &Value) -> Result<Option<BatchConfig>> {
    if !cfg!(windows)
        || !spec
            .program
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
    {
        return Ok(None);
    }
    let root = std::env::var_os("ARCO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|h| h.join(".arco")))
        .ok_or_else(|| bad_request("Missing Arco home"))?;
    let dir = std::path::absolute(root).map_err(io_error)?.join("mcp");
    std::fs::create_dir_all(&dir).map_err(io_error)?;
    let path = dir.join(format!("session-{}.json", uuid()?));
    let mut file = std::fs::File::create_new(&path).map_err(io_error)?;
    let guard = BatchConfig(path);
    use std::io::Write;
    file.write_all(config.to_string().as_bytes())
        .map_err(io_error)?;
    spec.args
        .extend(["--mcp-config".into(), guard.0.clone().into_os_string()]);
    Ok(Some(guard))
}

impl ClaudeSession {
    pub async fn launch(
        mut spec: SpawnSpec,
        id: String,
        cwd: Option<PathBuf>,
        mode: LaunchMode,
        choices: BTreeMap<String, String>,
        sink: EventSink,
    ) -> Result<Arc<Self>> {
        spec.cwd = cwd.or(spec.cwd);
        let disable_set = spec.env.keys().any(|key| {
            if cfg!(windows) {
                key.eq_ignore_ascii_case(DISABLE_CHECKPOINTING)
            } else {
                key == DISABLE_CHECKPOINTING
            }
        });
        if !disable_set && std::env::var_os(DISABLE_CHECKPOINTING).is_none() {
            spec.env.insert(ENABLE_CHECKPOINTING.into(), "true".into());
        }
        let extra_args = std::mem::take(&mut spec.args);
        if let Some((node, script)) = arco_agent_api::detection::npm_script(&spec.program) {
            spec.program = node;
            spec.args.push(script.into());
        }
        Self::configure_launch(&mut spec, &mode, &id);
        Self::spawn_session(choices, spec, extra_args, id, sink).await
    }

    async fn spawn_session(
        choices: BTreeMap<String, String>,
        mut spec: SpawnSpec,
        extra_args: Vec<std::ffi::OsString>,
        id: String,
        sink: EventSink,
    ) -> Result<Arc<Self>> {
        let (_, choices) = children::take(&choices)?;
        for (key, value) in &choices {
            if value.is_empty() || value.starts_with('-') {
                return Err(bad_request(format!(
                    "Invalid Claude option value for {key}"
                )));
            }
            let (flag, value) = match key.as_str() {
                "model" => ("--model", value.clone()),
                "mode" => ("--permission-mode", value.clone()),
                "effort" => ("--effort", value.clone()),
                "speed" => {
                    fast(value)?;
                    continue;
                }
                "ultracode" => {
                    ultracode(value)?;
                    continue;
                }
                _ => return Err(bad_request(format!("Unknown Claude option: {key}"))),
            };
            spec.args.push(flag.into());
            spec.args.push(value.into());
        }
        let tools = ToolServer::offered();
        let mut config = json!({"mcpServers":{}});
        for (name, variable, server) in [
            (
                ToolServer::COMPUTER_NAME,
                ToolServer::COMPUTER_TOKEN,
                ToolServer::computer(),
            ),
            (ToolServer::NAME, ToolServer::TOKEN, tools.clone()),
        ] {
            let Some(server) = server else { continue };
            let token = format!("Bearer ${{{variable}}}");
            config["mcpServers"][name] =
                json!({"type":"http","url":server.url,"headers":{"Authorization":token}});
            spec.env.insert(variable.into(), server.token.into());
        }
        // Claude may discover desktop tools on demand. Only child tools are
        // always loaded and pre-approved by the user's child-session choice.
        if tools.is_some() {
            config["mcpServers"][ToolServer::NAME]["alwaysLoad"] = json!(true);
        }
        let mut batch_config_file = None;
        if config["mcpServers"]
            .as_object()
            .is_some_and(|s| !s.is_empty())
        {
            batch_config_file = batch_config(&mut spec, &config)?;
            if batch_config_file.is_none() {
                spec.args.push(format!("--mcp-config={config}").into());
            }
        }
        if tools.is_some() {
            spec.args
                .push(format!("--allowedTools=mcp__{}", ToolServer::NAME).into());
        }
        spec.args.extend(extra_args);
        let (process, stdout) = Process::start(
            spec,
            Arc::new(WireLog::default().with_filter(main_wire_line)),
        )
        .await
        .map_err(|error| AgentError::new(ErrorCode::AgentUnavailable, error.to_string()))?;
        let state = State {
            model: choices
                .get("model")
                .cloned()
                .unwrap_or_else(|| "default".into()),
            mode: choices.get("mode").cloned().unwrap_or_default(),
            effort: choices.get("effort").cloned().unwrap_or_default(),
            speed: choices.get("speed").cloned().unwrap_or_default(),
            ultracode: choices.get("ultracode").map(|v| ultracode(v)).transpose()?,
            child_tools: tools.is_some(),
            ..State::default()
        };
        let session = Arc::new_cyclic(|weak| Self {
            weak: weak.clone(),
            id,
            process,
            _batch_config: batch_config_file,
            sink: Mutex::new(sink),
            state: Mutex::new(state),
            writes: AsyncMutex::new(()),
        });
        tokio::spawn(Self::receive(Arc::downgrade(&session), stdout));
        Ok(session)
    }

    fn configure_launch(spec: &mut SpawnSpec, mode: &LaunchMode, id: &str) {
        spec.args.extend(
            [
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--include-partial-messages",
                "--permission-prompts",
                "host",
                "--permission-prompt-tool=stdio",
                "--allow-dangerously-skip-permissions",
                "--include-hook-events",
                "--replay-user-messages",
                "--forward-subagent-text",
            ]
            .into_iter()
            .map(Into::into),
        );
        match mode {
            LaunchMode::New => {
                spec.args.push("--session-id".into());
                spec.args.push((id).into());
            }
            LaunchMode::Resume => {
                spec.args.push("--resume".into());
                spec.args.push((id).into());
            }
            LaunchMode::Fork {
                source_id,
                at_message_id,
            } => {
                spec.args.push("--resume".into());
                spec.args.push(source_id.into());
                spec.args.push("--fork-session".into());
                if let Some(message_id) = at_message_id {
                    spec.args.push("--resume-session-at".into());
                    spec.args.push(message_id.into());
                }
                spec.args.push("--session-id".into());
                spec.args.push((id).into());
            }
        }
    }

    pub async fn initialize(&self) -> Result<()> {
        let reply = self
            .control(json!({"subtype":"initialize"}), Duration::from_secs(60))
            .await?;
        let settings = self.read_settings().await;
        let flags = {
            let mut state = self.state.lock().unwrap();
            if let Some(mode) = string(&reply, "current_permission_mode") {
                state.mode = mode.into();
            }
            state.commands = slash_commands(&reply["commands"]);
            state.initialize = reply;
            let requested = state.ultracode.take();
            state.apply_settings(&settings);
            if requested.is_some() && state.ultracode.is_none() {
                return Err(bad_request(
                    "Ultracode is unavailable in this Claude Code version",
                ));
            }
            if let Some(enabled) = requested {
                state.ultracode = Some(enabled);
            }
            let mut flags = json!({});
            if !state.speed.is_empty() {
                flags["fastMode"] = json!(fast(&state.speed)?);
            }
            if (requested.is_some() || !state.speed.is_empty())
                && let Some(enabled) = state.ultracode
            {
                flags["ultracode"] = json!(enabled);
            }
            flags
        };
        if flags != json!({}) {
            self.control(
                json!({"subtype":"apply_flag_settings","settings":flags}),
                Duration::from_secs(15),
            )
            .await?;
        }
        let state = self.state.lock().unwrap();
        self.emit(SessionEvent::Options(state.options()));
        self.emit(SessionEvent::Commands(state.commands.clone()));
        Ok(())
    }

    pub(super) async fn read_settings(&self) -> Value {
        let Ok(id) = uuid() else { return Value::Null };
        self.control_with_id(
            format!("{SETTINGS_PREFIX}{id}"),
            json!({"subtype":"get_settings"}),
            Some(Duration::from_secs(2)),
        )
        .await
        .unwrap_or_default()
    }

    /// Removes `target` and everything after it from the conversation. Claude refuses the request
    /// unless it names the newest user row.
    pub async fn rewind_conversation(&self, target: &str, newest: &[String]) -> Result<()> {
        let _writes = self.writes.lock().await;
        let mut refusal = "the message is not in the conversation".to_owned();
        for seen in newest {
            let reply = self
                .control(
                    json!({
                        "subtype":"rewind_conversation",
                        "target_message_uuid":target,
                        "last_seen_user_message_uuid":seen,
                    }),
                    Duration::from_secs(30),
                )
                .await
                .map_err(|error| {
                    if error.message.starts_with("Unsupported control request") {
                        bad_request(
                            "This Claude Code version cannot edit earlier messages. Update Claude Code and try again.",
                        )
                    } else {
                        error
                    }
                })?;
            if reply["rewound"] == true {
                return Ok(());
            }
            if let Some(error) = string(&reply, "error") {
                error.clone_into(&mut refusal);
            }
            if !matches!(
                string(&reply, "reason"),
                Some("stale_target" | "unseen_later_turn")
            ) {
                break;
            }
        }
        Err(bad_request(format!(
            "Claude Code could not go back to this message: {refusal}"
        )))
    }

    /// Lets Claude exit on its own so that it saves pending records first.
    pub async fn finish(&self) {
        self.process.close_stdin();
        let _ = tokio::time::timeout(Duration::from_secs(10), self.process.wait()).await;
        let _ = self.process.stop().await;
    }

    pub fn metadata(&self, selected: &BTreeMap<String, String>) -> (Value, AgentOptions) {
        let state = self.state.lock().unwrap();
        (
            json!({
                "claude_code_version": state.initialize["claude_code_version"],
                "account": {
                    "subscriptionType": state.initialize["account"]["subscriptionType"],
                    "apiProvider": state.initialize["account"]["apiProvider"],
                },
            }),
            AgentOptions {
                options: state.options_for(selected),
                commands: state.commands.clone(),
            },
        )
    }

    pub(super) async fn write(&self, value: Value) -> Result<()> {
        match self.process.send_line(value.to_string()).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => {
                // The first control write can lose a race with a startup failure.
                // Reuse the bounded, redacted stderr tail from the exit path.
                let detail = self.process.exit_detail().await;
                if detail.is_empty() {
                    Err(io_error(error))
                } else {
                    Err(AgentError::new(
                        ErrorCode::AgentUnavailable,
                        format!("Claude process closed{detail}"),
                    ))
                }
            }
            Err(error) => Err(io_error(error)),
        }
    }

    pub(super) async fn control(&self, request: Value, deadline: Duration) -> Result<Value> {
        self.control_with_id(uuid()?, request, Some(deadline)).await
    }

    pub(super) async fn control_with_id(
        &self,
        id: String,
        request: Value,
        deadline: Option<Duration>,
    ) -> Result<Value> {
        let (sender, receiver) = oneshot::channel();
        {
            let mut state = self.state.lock().unwrap();
            if state.closed {
                let message = state
                    .close_error
                    .clone()
                    .unwrap_or_else(|| "Claude process closed".into());
                return Err(AgentError::new(ErrorCode::AgentUnavailable, message));
            }
            state.controls.insert(id.clone(), sender);
        }
        let pending = ControlWait { session: self, id };
        let operation = async {
            if pending.id.starts_with(SIDE_CONTROL_PREFIX) {
                arco_agent_api::writing_prompt(None);
            }
            self.write(json!({"type":"control_request","request_id":pending.id,"request":request}))
                .await?;
            receiver.await.map_err(|_| {
                let detail = self
                    .state
                    .lock()
                    .unwrap()
                    .close_error
                    .clone()
                    .unwrap_or_else(|| "Claude process closed".into());
                AgentError::new(ErrorCode::AgentUnavailable, detail)
            })?
        };
        let Some(deadline) = deadline else {
            return operation.await;
        };
        tokio::time::timeout(deadline, operation)
            .await
            .map_err(|_| {
                AgentError::new(
                    ErrorCode::AgentUnavailable,
                    format!("Claude did not answer {}", request["subtype"]),
                )
            })?
    }

    pub(super) async fn receive(weak: Weak<Self>, mut stdout: Stdout) {
        let mut failure = None;
        let mut due: Option<Instant> = None;
        loop {
            let line = match due {
                Some(due) => tokio::time::timeout_at(due.into(), stdout.recv()).await,
                None => Ok(stdout.recv().await),
            };
            if matches!(line, Ok(None)) {
                break;
            }
            let Some(session) = weak.upgrade() else {
                return;
            };
            match line {
                Ok(Some(Ok(line))) => {
                    if let Ok(row) = serde_json::from_str(&line) {
                        session.accept(&row).await;
                    }
                }
                Ok(Some(Err(error))) => {
                    failure = Some(error.to_string());
                    break;
                }
                // Claude is silent, and what its children wrote before that is due.
                Ok(None) | Err(_) => {}
            }
            due = session.show_late_text(due);
        }
        if let Some(session) = weak.upgrade() {
            if failure.is_none() {
                let detail = session.process.exit_detail().await;
                if !detail.is_empty() {
                    failure = Some(format!("Claude process closed{detail}"));
                } else {
                    failure = match session.process.stop().await {
                        Ok(status) if status.success() => None,
                        Ok(status) => Some(format!("Claude Code exited with {status}")),
                        Err(error) => Some(error.to_string()),
                    };
                }
            }
            let pending_controls = {
                let mut state = session.state.lock().unwrap();
                state.closed = true;
                state.close_error.clone_from(&failure);
                std::mem::take(&mut state.controls)
            };
            let close_message = failure
                .clone()
                .unwrap_or_else(|| "Claude process closed".into());
            for (_, sender) in pending_controls {
                let _ = sender.send(Err(AgentError::new(
                    ErrorCode::AgentUnavailable,
                    close_message.clone(),
                )));
            }
            let mut state = session.state.lock().unwrap();
            let mut events = Vec::new();
            state.request_timing = None;
            state.usage.output_speed = None;
            events.push(SessionEvent::Usage(state.usage.clone()));
            state.timeline.finish_streams(&mut events);
            state.cancel_permissions(&mut events);
            drop(state);
            for event in events {
                session.emit(event);
            }
            session.emit(SessionEvent::Closed { error: failure });
        }
    }

    fn show_late_text(&self, due: Option<Instant>) -> Option<Instant> {
        let mut events = Vec::new();
        let mut state = self.state.lock().unwrap();
        let due = state.late_text(due, Instant::now(), &mut events);
        for event in events {
            self.emit(event);
        }
        due
    }

    pub(super) async fn accept(&self, row: &Value) {
        let mut events = Vec::new();
        let mut unsupported = None;
        {
            let mut state = self.state.lock().unwrap();
            state.timeline.before(row, &mut events);
            match string(row, "type") {
                Some("control_response" | "control_request" | "control_cancel_request") => {
                    unsupported = Self::apply_control(&mut state, row, &mut events)
                }
                Some("assistant" | "user") => {
                    Self::apply_message(&mut state, row, &mut events);
                }
                Some("stream_event") => {
                    state.time_output(row, Instant::now(), &mut events);
                    state.match_prompt(row);
                    state.timeline.stream(row, &mut events);
                }
                Some("result") => state.result(row, &mut events),
                Some("system") => Self::apply_system(&mut state, row, &mut events),
                Some("rate_limit_event") => state.rate_limit(row, &mut events),
                Some("auth_status") if row["error"].is_string() => {
                    events.push(SessionEvent::Status(ThreadStatus::Error));
                    let ids: Vec<_> = state.controls.drain().map(|(_, sender)| sender).collect();
                    for reply in ids {
                        let _ = reply.send(Err(AgentError::new(
                            ErrorCode::AuthRequired,
                            "Claude Code requires authentication",
                        )));
                    }
                }
                Some("auth_status" | "keep_alive") => {}
                kind => arco_agent_api::drift::report("claude", "stream row", kind),
            }
            for event in events {
                self.emit(event);
            }
        }
        if let Some(id) = unsupported {
            let _ = self
                .write(json!({"type":"control_response","response":{
                    "subtype":"error","request_id":id,"error":"Unsupported host control request"
                }}))
                .await;
        }
    }

    fn apply_control<'a>(
        state: &mut State,
        row: &'a Value,
        events: &mut Vec<SessionEvent>,
    ) -> Option<&'a str> {
        match string(row, "type") {
            Some("control_response") => {
                let response = &row["response"];
                if let Some(sender) =
                    string(response, "request_id").and_then(|id| state.controls.remove(id))
                {
                    let result = if response["subtype"] == "success" {
                        Ok(response["response"].clone())
                    } else {
                        Err(control_error(response))
                    };
                    let _ = sender.send(result);
                }
            }
            Some("control_request") => {
                let request = &row["request"];
                if let Some(id) = string(row, "request_id") {
                    if request["subtype"] == "can_use_tool" {
                        state.permission(id, request, events);
                    } else {
                        return Some(id);
                    }
                }
            }
            Some("control_cancel_request") => {
                if let Some(permission) =
                    string(row, "request_id").and_then(|id| state.permissions.remove(id))
                {
                    events.push(resolved(permission, RequestResolution::Cancelled));
                    events.push(SessionEvent::Status(state.status()));
                }
            }
            _ => unreachable!("only control messages enter this handler"),
        }
        None
    }

    fn apply_message(state: &mut State, row: &Value, events: &mut Vec<SessionEvent>) {
        if row["type"] == "user" && main_lane(row) {
            state.request_timing = None;
            state.usage.output_speed = None;
            events.push(SessionEvent::Usage(state.usage.clone()));
        }
        if row["type"] == "assistant" && main_lane(row) && row["message"]["usage"].is_object() {
            let usage = token_usage(&row["message"]["usage"]);
            if usage.input.is_some() {
                state.last_request = Some(usage);
            }
        }
        state.match_prompt(row);
        state
            .timeline
            .message(row, string(row, "parent_tool_use_id"), events);
    }

    pub(super) fn apply_system(state: &mut State, row: &Value, events: &mut Vec<SessionEvent>) {
        // Claude leaves its plan mode in the middle of a turn, when the user approves the plan.
        if row["subtype"] == "status"
            && let Some(mode) = string(row, "permissionMode").filter(|mode| *mode != state.mode)
        {
            state.mode = mode.into();
            events.push(SessionEvent::Options(state.options()));
        }
        match string(row, "subtype") {
            Some("init") => {
                if let Some(model) = string(row, "model") {
                    if state.model == "default" {
                        state.model = model.into();
                    }
                    events.push(SessionEvent::Model(Some(model.into())));
                }
                if let Some(mode) = string(row, "permissionMode") {
                    state.mode = mode.into();
                }
                if row["slash_commands"].is_array() {
                    let mut known = HashMap::with_capacity(state.commands.len());
                    for command in &state.commands {
                        known.entry(command.name.as_str()).or_insert(command);
                    }
                    let commands = slash_commands(&row["slash_commands"])
                        .into_iter()
                        .map(|command| {
                            known
                                .get(command.name.as_str())
                                .copied()
                                .cloned()
                                .unwrap_or(command)
                        })
                        .collect::<Vec<_>>();
                    if commands != state.commands {
                        state.commands = commands;
                        events.push(SessionEvent::Commands(state.commands.clone()));
                    }
                }
                events.push(SessionEvent::Options(state.options()));
            }
            Some("commands_changed") => {
                state.commands = slash_commands(&row["commands"]);
                events.push(SessionEvent::Commands(state.commands.clone()));
            }
            // Claude Code runs these once the model has nothing more to do.
            Some("hook_started") if main_lane(row) && row["hook_event"] == "Stop" => {
                events.push(SessionEvent::AfterAnswer(Some("Stop hook".into())));
            }
            subtype => {
                if subtype == Some("hook_response") && Self::sends_back(row) {
                    events.push(SessionEvent::AfterAnswer(None));
                }
                state
                    .timeline
                    .notice(row, string(row, "parent_tool_use_id"), events);
            }
        }
    }

    /// Whether a Stop hook has the agent go on.
    fn sends_back(row: &Value) -> bool {
        main_lane(row)
            && row["hook_event"] == "Stop"
            && (row["exit_code"] == 2
                || string(row, "stdout")
                    .and_then(|reply| serde_json::from_str::<Value>(reply).ok())
                    .is_some_and(|reply| reply["decision"] == "block"))
    }

    pub fn closed(&self) -> bool {
        self.state.lock().unwrap().closed
    }

    pub fn activate(
        &self,
        sink: EventSink,
        mut buffered: tokio::sync::mpsc::UnboundedReceiver<SessionEvent>,
    ) {
        let mut current = self.sink.lock().unwrap();
        // Preserve initialize events in order before new output can reach the real thread.
        while let Ok(event) = buffered.try_recv() {
            let _ = sink.send(event);
        }
        *current = sink;
    }

    pub(super) fn emit(&self, event: SessionEvent) {
        let _ = self.sink.lock().unwrap().send(event);
    }
}

impl State {
    /// Shows what children wrote once it has waited for [`TEXT_DELAY`], whether or not Claude goes
    /// on. Returns when to look again.
    pub(super) fn late_text(
        &mut self,
        due: Option<Instant>,
        now: Instant,
        events: &mut Vec<SessionEvent>,
    ) -> Option<Instant> {
        if !self.timeline.text_waits() {
            return None;
        }
        let due = due.unwrap_or(now + TEXT_DELAY);
        if now < due {
            return Some(due);
        }
        self.timeline.show_text(events);
        None
    }
}
