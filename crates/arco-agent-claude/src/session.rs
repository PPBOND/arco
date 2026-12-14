use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

use arco_agent_api::{
    AgentError, AgentOptions, EventSink, ItemDraft, Result, Session, SessionEvent, WireLog,
    async_trait, output_speed,
    process::{Process, SpawnSpec, Stdout},
};
use arco_proto::{
    ConfigCategory, ConfigChoice, ConfigOption, ContentBlock, InteractionRequest, ItemKind,
    NoticeLevel, PermissionOption, PermissionOptionKind, Question, QuestionChoice, RateLimit,
    RequestBody, RequestResolution, SlashCommand, StopReason, ThreadStatus, ThreadUsage,
    TokenUsage,
    rpc::{ErrorCode, RewindFilesResult},
};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, oneshot};

use crate::{bad_request, events::Timeline, history, io_error, string, uuid};

const DISABLE_CHECKPOINTING: &str = "CLAUDE_CODE_DISABLE_FILE_CHECKPOINTING";
const ENABLE_CHECKPOINTING: &str = "CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING";

pub(crate) struct ClaudeSession {
    id: String,
    process: Process,
    sink: Mutex<EventSink>,
    state: Mutex<State>,
    writes: AsyncMutex<()>,
}

#[derive(Default)]
struct State {
    timeline: Timeline,
    prompts: VecDeque<String>,
    interrupted: bool,
    closed: bool,
    close_error: Option<String>,
    controls: HashMap<String, oneshot::Sender<Result<Value>>>,
    permissions: HashMap<String, Permission>,
    initialize: Value,
    model: String,
    mode: String,
    effort: String,
    speed: String,
    commands: Vec<SlashCommand>,
    usage: ThreadUsage,
    last_request: Option<TokenUsage>,
    model_counters: BTreeMap<String, TokenUsage>,
    managed_prompts: HashSet<String>,
    counter_gap: bool,
    request_timing: Option<RequestTiming>,
    output_messages: HashSet<String>,
}

struct RequestTiming {
    turn: String,
    started_at: Instant,
    start_tokens: Option<u64>,
    last: Option<(u64, Instant)>,
    valid: bool,
}

fn main_lane(row: &Value) -> bool {
    row["parent_tool_use_id"].is_null() && row["agent_id"].is_null()
}

struct Permission {
    request: InteractionRequest,
    input: Value,
    suggestions: Vec<Value>,
    draft: ItemDraft,
}

pub(crate) enum LaunchMode {
    New,
    Resume,
    Fork {
        source_id: String,
        at_message_id: Option<String>,
    },
}

impl ClaudeSession {
    pub fn launch(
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
                spec.args.push((&id).into());
            }
            LaunchMode::Resume => {
                spec.args.push("--resume".into());
                spec.args.push((&id).into());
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
                spec.args.push((&id).into());
            }
        }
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
                _ => return Err(bad_request(format!("Unknown Claude option: {key}"))),
            };
            spec.args.push(flag.into());
            spec.args.push(value.into());
        }
        spec.args.extend(extra_args);
        let (process, stdout) = Process::spawn(spec, Arc::new(WireLog::default()))
            .map_err(|error| AgentError::new(ErrorCode::AgentUnavailable, error.to_string()))?;
        let state = State {
            model: choices
                .get("model")
                .cloned()
                .unwrap_or_else(|| "default".into()),
            mode: choices.get("mode").cloned().unwrap_or_default(),
            effort: choices.get("effort").cloned().unwrap_or_default(),
            speed: choices.get("speed").cloned().unwrap_or_default(),
            ..State::default()
        };
        let session = Arc::new(Self {
            id,
            process,
            sink: Mutex::new(sink),
            state: Mutex::new(state),
            writes: AsyncMutex::new(()),
        });
        tokio::spawn(Self::receive(Arc::downgrade(&session), stdout));
        Ok(session)
    }

    pub async fn initialize(&self) -> Result<()> {
        let reply = self
            .control(json!({"subtype":"initialize"}), Duration::from_secs(60))
            .await?;
        let speed = {
            let mut state = self.state.lock().unwrap();
            if let Some(mode) = string(&reply, "current_permission_mode") {
                state.mode = mode.into();
            }
            state.commands = slash_commands(&reply["commands"]);
            state.initialize = reply;
            (!state.speed.is_empty()).then(|| state.speed.clone())
        };
        // Claude has no launch flag for fast mode other than `--settings`, which Arco never passes.
        if let Some(speed) = speed {
            let applied = self
                .control(
                    json!({"subtype":"apply_flag_settings","settings":{"fastMode":fast(&speed)?}}),
                    Duration::from_secs(15),
                )
                .await;
            if let Err(error) = applied
                && !error.message.starts_with("Unsupported control request")
            {
                return Err(error);
            }
        }
        let state = self.state.lock().unwrap();
        self.emit(SessionEvent::Options(state.options()));
        self.emit(SessionEvent::Commands(state.commands.clone()));
        Ok(())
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

    async fn write(&self, value: Value) -> Result<()> {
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

    async fn control(&self, request: Value, deadline: Duration) -> Result<Value> {
        let id = uuid()?;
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
        tokio::time::timeout(deadline, operation)
            .await
            .map_err(|_| {
                AgentError::new(
                    ErrorCode::AgentUnavailable,
                    format!("Claude did not answer {}", request["subtype"]),
                )
            })?
    }

    async fn receive(weak: Weak<Self>, mut stdout: Stdout) {
        let mut failure = None;
        while let Some(line) = stdout.recv().await {
            let Some(session) = weak.upgrade() else {
                return;
            };
            match line {
                Ok(line) => {
                    if let Ok(row) = serde_json::from_str(&line) {
                        session.accept(&row).await;
                    }
                }
                Err(error) => {
                    failure = Some(error.to_string());
                    break;
                }
            }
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

    async fn accept(&self, row: &Value) {
        let mut events = Vec::new();
        let mut unsupported = None;
        {
            let mut state = self.state.lock().unwrap();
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
                            state.permission(id, request, &mut events);
                        } else {
                            unsupported = Some(id);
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
                Some("assistant" | "user") => {
                    if row["type"] == "user" && main_lane(row) {
                        state.request_timing = None;
                        state.usage.output_speed = None;
                        events.push(SessionEvent::Usage(state.usage.clone()));
                    }
                    if row["type"] == "assistant"
                        && main_lane(row)
                        && row["message"]["usage"].is_object()
                    {
                        let usage = token_usage(&row["message"]["usage"]);
                        if usage.input.is_some() {
                            state.last_request = Some(usage);
                        }
                    }
                    state.match_prompt(row);
                    state
                        .timeline
                        .message(row, string(row, "parent_tool_use_id"), &mut events);
                }
                Some("stream_event") => {
                    state.time_output(row, Instant::now(), &mut events);
                    state.match_prompt(row);
                    state.timeline.stream(row, &mut events);
                }
                Some("result") => state.result(row, &mut events),
                Some("system") => match string(row, "subtype") {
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
                            let commands = slash_commands(&row["slash_commands"])
                                .into_iter()
                                .map(|command| {
                                    state
                                        .commands
                                        .iter()
                                        .find(|known| known.name == command.name)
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
                    _ => state
                        .timeline
                        .notice(row, string(row, "parent_tool_use_id"), &mut events),
                },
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

    fn emit(&self, event: SessionEvent) {
        let _ = self.sink.lock().unwrap().send(event);
    }
}

struct ControlWait<'session> {
    session: &'session ClaudeSession,
    id: String,
}

impl Drop for ControlWait<'_> {
    fn drop(&mut self) {
        self.session.state.lock().unwrap().controls.remove(&self.id);
    }
}

#[async_trait]
impl Session for ClaudeSession {
    fn native_id(&self) -> &str {
        &self.id
    }

    fn current_options(&self) -> Option<Vec<ConfigOption>> {
        Some(self.state.lock().unwrap().options())
    }

    async fn send(&self, content: Vec<ContentBlock>) -> Result<()> {
        arco_agent_api::preparing_prompt();
        let blocks = prompt_blocks(&content)?;
        let id = uuid()?;
        let _writes = self.writes.lock().await;
        arco_agent_api::claim_prompt(self)?;
        {
            let mut state = self.state.lock().unwrap();
            if state.closed {
                return Err(AgentError::new(
                    ErrorCode::AgentUnavailable,
                    "Claude process closed",
                ));
            }
            let active = state.timeline.turn.clone();
            state.request_timing = None;
            state.usage.output_speed = None;
            if arco_agent_api::SINGLE_SUBMISSION.try_with(|_| ()).is_ok() {
                state.managed_prompts.insert(id.clone());
            }
            if state.prompts.is_empty() {
                state.last_request = None;
            }
            state.prompts.push_back(id.clone());
            let mut events = vec![SessionEvent::Usage(state.usage.clone())];
            state.timeline.user(&id, content, &mut events);
            state.timeline.turn = state.prompts.front().cloned().or(active);
            for event in events {
                self.emit(event);
            }
            self.emit(SessionEvent::Status(state.status()));
        }
        self.process.begin_user_work();
        arco_agent_api::writing_prompt(Some(&id));
        let sent = self
            .write(json!({
                "type":"user","uuid":id,"session_id":self.id,"parent_tool_use_id":null,
                "message":{"role":"user","content":blocks}
            }))
            .await;
        if sent.is_err() {
            let mut state = self.state.lock().unwrap();
            state.request_timing = None;
            state.usage.output_speed = None;
            self.emit(SessionEvent::Usage(state.usage.clone()));
            state.managed_prompts.remove(&id);
            state.prompts.retain(|prompt| *prompt != id);
            state.timeline.turn = state.prompts.front().cloned();
            self.emit(SessionEvent::Status(ThreadStatus::Error));
        }
        sent
    }

    async fn interrupt(&self) -> Result<()> {
        {
            let mut state = self.state.lock().unwrap();
            state.interrupted = !state.prompts.is_empty();
            state.request_timing = None;
            state.usage.output_speed = None;
            self.emit(SessionEvent::Usage(state.usage.clone()));
        }
        if let Err(error) = self
            .control(json!({"subtype":"interrupt"}), Duration::from_secs(15))
            .await
        {
            self.state.lock().unwrap().interrupted = false;
            return Err(error);
        }
        Ok(())
    }

    async fn set_option(&self, option_id: &str, value: &str) -> Result<Vec<ConfigOption>> {
        if value.is_empty() {
            return Err(bad_request("Claude option value cannot be empty"));
        }
        let _writes = self.writes.lock().await;
        let request = match option_id {
            "model" => json!({"subtype":"set_model","model":value}),
            "mode" => json!({"subtype":"set_permission_mode","mode":value}),
            "effort" => {
                let state = self.state.lock().unwrap();
                if state.status() != ThreadStatus::Idle {
                    return Err(AgentError::new(
                        ErrorCode::Busy,
                        "Wait for the current turn to finish before changing effort",
                    ));
                }
                if !state.options().iter().any(|option| {
                    option.id == "effort"
                        && option.choices.iter().any(|choice| choice.value == value)
                }) {
                    return Err(bad_request(
                        "Effort level is unavailable for the current model",
                    ));
                }
                json!({"subtype":"apply_flag_settings","settings":{"effortLevel":value}})
            }
            "speed" => {
                let state = self.state.lock().unwrap();
                if state.status() != ThreadStatus::Idle {
                    return Err(AgentError::new(
                        ErrorCode::Busy,
                        "Wait for the current turn to finish before changing speed",
                    ));
                }
                if !state.options().iter().any(|option| option.id == "speed") {
                    return Err(bad_request(
                        "Fast mode is unavailable for the current model",
                    ));
                }
                json!({"subtype":"apply_flag_settings","settings":{"fastMode":fast(value)?}})
            }
            _ => return Err(bad_request(format!("Unknown Claude option: {option_id}"))),
        };
        self.control(request, Duration::from_secs(15)).await?;
        let mut state = self.state.lock().unwrap();
        match option_id {
            "model" => {
                value.clone_into(&mut state.model);
                self.emit(SessionEvent::Model(Some(value.to_owned())));
            }
            "mode" => value.clone_into(&mut state.mode),
            "effort" => value.clone_into(&mut state.effort),
            "speed" => value.clone_into(&mut state.speed),
            _ => unreachable!(),
        }
        let options = state.options();
        self.emit(SessionEvent::Options(options.clone()));
        Ok(options)
    }

    async fn respond(&self, request_id: &str, resolution: RequestResolution) -> Result<()> {
        let _writes = self.writes.lock().await;
        let (permission, answer) = {
            let mut state = self.state.lock().unwrap();
            let permission = state.permissions.get(request_id).ok_or_else(|| {
                AgentError::new(
                    ErrorCode::NotFound,
                    "Claude permission request is no longer pending",
                )
            })?;
            let answer = permission.answer(&resolution)?;
            (state.permissions.remove(request_id).unwrap(), answer)
        };
        let sent = self
            .write(json!({"type":"control_response","response":{
                "subtype":"success","request_id":request_id,"response":answer
            }}))
            .await;
        let mut state = self.state.lock().unwrap();
        if sent.is_ok() {
            self.emit(resolved(permission, resolution));
            self.emit(SessionEvent::Status(state.status()));
        } else if !state.closed && !state.prompts.is_empty() {
            state.permissions.insert(request_id.into(), permission);
        }
        sent
    }

    async fn rewind_files(
        &self,
        user_message_id: &str,
        dry_run: bool,
    ) -> Result<RewindFilesResult> {
        history::validate_id(user_message_id)
            .map_err(|_| bad_request("Invalid Claude user-message UUID"))?;
        let _writes = self.writes.lock().await;
        if self.state.lock().unwrap().status() != ThreadStatus::Idle {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Wait for the current turn to finish before rewinding files",
            ));
        }
        let reply = self
            .control(
                json!({"subtype":"rewind_files","user_message_id":user_message_id,"dry_run":dry_run}),
                Duration::from_secs(30),
            )
            .await?;
        // A real rewind has already changed the files when Claude answers, so only `canRewind`
        // decides the outcome and a detail field Arco cannot read is dropped, not reported.
        let can_rewind = reply
            .get("canRewind")
            .and_then(Value::as_bool)
            .ok_or_else(|| AgentError::new(ErrorCode::Internal, "Invalid Claude rewind result"))?;
        let files_changed = reply
            .get("filesChanged")
            .and_then(Value::as_array)
            .map(|files| {
                files
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        Ok(RewindFilesResult {
            can_rewind,
            dry_run,
            error: string(&reply, "error").map(str::to_owned),
            files_changed,
            insertions: reply.get("insertions").and_then(Value::as_u64),
            deletions: reply.get("deletions").and_then(Value::as_u64),
            skipped_links: reply
                .get("skippedLinks")
                .and_then(|links| {
                    links
                        .as_u64()
                        .or_else(|| links.as_array().map(|paths| paths.len() as u64))
                })
                .unwrap_or_default(),
        })
    }

    async fn side_question(&self, question: &str) -> Result<String> {
        let request = json!({"subtype":"side_question","question":question});
        let reply = self.control(request, Duration::from_secs(12 * 60)).await?;
        string(&reply, "response")
            .map(str::to_owned)
            .ok_or_else(|| AgentError::new(ErrorCode::Internal, "Claude Code gave no answer"))
    }

    async fn detach(&self) {
        let _ = self.process.stop().await;
    }

    fn wire_log(&self) -> Arc<WireLog> {
        self.process.wire_log()
    }

    fn runtime_pid(&self) -> Option<u32> {
        Some(self.process.id())
    }

    fn exit_background_count(&self) -> Option<usize> {
        self.process.exit_background_count(false)
    }

    fn background_processes(&self) -> usize {
        self.process.background_processes()
    }
}

impl State {
    fn status(&self) -> ThreadStatus {
        if !self.permissions.is_empty() {
            ThreadStatus::AwaitingInput
        } else if !self.prompts.is_empty() {
            ThreadStatus::Running
        } else {
            ThreadStatus::Idle
        }
    }

    fn match_prompt(&mut self, row: &Value) {
        if !row["parent_tool_use_id"].is_null() {
            return;
        }
        let id = if row["type"] == "user" && row["isReplay"] == true {
            string(row, "uuid")
        } else {
            string(row, "user_message_uuid")
        };
        if let Some(index) = id.and_then(|id| self.prompts.iter().position(|prompt| prompt == id)) {
            self.prompts.drain(1..index + 1);
        }
    }

    fn options(&self) -> Vec<ConfigOption> {
        self.options_for(&BTreeMap::new())
    }

    /// Claude says why fast mode cannot serve. Choosing Fast supplies the SDK opt-in, and a pending
    /// check may still pass; any other reason blocks it.
    fn fast_mode_possible(&self) -> bool {
        self.fast_mode_block().is_none()
    }

    fn fast_mode_block(&self) -> Option<&str> {
        self.initialize["fast_mode_disabled_reason"]
            .as_str()
            .filter(|reason| !matches!(*reason, "sdk_opt_in_required" | "pending"))
    }

    fn fast_mode_report(&self) -> (Value, Value) {
        (
            self.initialize["fast_mode_state"].clone(),
            self.initialize["fast_mode_disabled_reason"].clone(),
        )
    }

    fn options_for(&self, selected: &BTreeMap<String, String>) -> Vec<ConfigOption> {
        let current_model = selected.get("model").unwrap_or(&self.model);
        let mode = selected.get("mode").unwrap_or(&self.mode);
        let mut options = Vec::new();
        let models = self.initialize["models"].as_array();
        if let Some(models) = models {
            let alias = default_alias(models);
            let shown_model = shown_model(models, current_model, alias);
            let choices = models
                .iter()
                .filter_map(|model| {
                    let value = string(model, "value")?;
                    if alias.is_some() && value == "default" {
                        return None;
                    }
                    Some(ConfigChoice {
                        value: value.into(),
                        name: model_name(model, value),
                        description: string(model, "description").map(str::to_owned),
                        group: None,
                        danger: false,
                    })
                })
                .collect();
            options.push(option(
                "model",
                "Model",
                ConfigCategory::Model,
                shown_model,
                choices,
            ));
            let model = models
                .iter()
                .find(|model| model["value"] == *current_model)
                .or_else(|| {
                    models
                        .iter()
                        .find(|model| model["resolvedModel"] == *current_model)
                });
            let levels = model.and_then(|model| model["supportedEffortLevels"].as_array());
            if let Some(levels) = levels.filter(|levels| !levels.is_empty()) {
                let current = selected.get("effort").unwrap_or(&self.effort);
                let default = model.and_then(|model| model["defaultEffortLevel"].as_str());
                let effort_value = levels
                    .iter()
                    .find(|level| level.as_str() == Some(current))
                    .and_then(Value::as_str)
                    .or(default)
                    .unwrap_or("default");
                let mut choices: Vec<_> = levels
                    .iter()
                    .filter_map(Value::as_str)
                    .map(choice)
                    .collect();
                if !choices.iter().any(|choice| choice.value == effort_value) {
                    choices.insert(0, choice(effort_value));
                }
                options.push(option(
                    "effort",
                    "Effort",
                    ConfigCategory::ThoughtLevel,
                    effort_value,
                    choices,
                ));
            }
            let current = selected
                .get("speed")
                .or(Some(&self.speed).filter(|speed| !speed.is_empty()))
                .map(String::as_str)
                .unwrap_or(if self.initialize["fast_mode_state"] == "on" {
                    "fast"
                } else {
                    "standard"
                });
            if model.is_some_and(|model| model["supportsFastMode"] == true)
                && (current == "fast" || self.fast_mode_possible())
            {
                options.push(option(
                    "speed",
                    "Speed",
                    ConfigCategory::Other,
                    current,
                    vec![
                        named("standard", "Standard"),
                        ConfigChoice {
                            description: self.fast_mode_block().map(|reason| {
                                format!("Claude Code reports fast mode is unavailable ({reason})")
                            }),
                            ..named("fast", "Fast")
                        },
                    ],
                ));
            }
        }
        if !mode.is_empty() {
            // The five levels every agent shares, worded alike; Manual and Don't ask stay off the
            // list unless the session already runs in one of them.
            let modes = [
                (
                    "default",
                    "Default",
                    Some("Pause for confirmation before edits and commands"),
                ),
                ("manual", "Manual", None),
                (
                    "acceptEdits",
                    "Accept edits",
                    Some("Write files automatically; still ask before commands"),
                ),
                (
                    "plan",
                    "Plan",
                    Some("Read and plan; change nothing until the plan is approved"),
                ),
                ("dontAsk", "Don't ask", None),
                (
                    "auto",
                    "Auto",
                    Some("Approve routine actions automatically; ask for risky ones"),
                ),
                (
                    "bypassPermissions",
                    "Bypass permissions",
                    Some("Run all edits and commands without asking"),
                ),
            ];
            let choices = modes
                .into_iter()
                .filter(|(value, _, description)| description.is_some() || *value == mode)
                .map(|(value, name, description)| ConfigChoice {
                    description: description.map(str::to_owned),
                    ..named(value, name)
                })
                .collect();
            options.push(option(
                "mode",
                "Permission mode",
                ConfigCategory::Mode,
                mode,
                choices,
            ));
        }
        arco_agent_api::normalize_option_danger(&mut options);
        options
    }

    fn permission(&mut self, id: &str, source: &Value, events: &mut Vec<SessionEvent>) {
        let tool = string(source, "tool_name").unwrap_or("Tool");
        let input = source.get("input").cloned().unwrap_or_else(|| json!({}));
        let suggestions = source["permission_suggestions"]
            .as_array()
            .filter(|suggestions| {
                !suggestions.is_empty() && source["suppress_always_allow_rule"] != true
            })
            .cloned()
            .unwrap_or_default();
        let is_question = tool == "AskUserQuestion";
        let is_plan = matches!(tool, "ExitPlanMode" | "EnterPlanMode");
        let title = match tool {
            "AskUserQuestion" => "Claude needs an answer".to_owned(),
            "ExitPlanMode" => "Approve Claude's plan".to_owned(),
            "EnterPlanMode" => "Allow Claude to enter plan mode".to_owned(),
            _ => format!("Allow {tool}?"),
        };
        let detail = if is_question {
            string(source, "decision_reason").map(str::to_owned)
        } else {
            let payload = ["plan", "command", "file_path"]
                .into_iter()
                .find_map(|key| string(&input, key))
                .map(str::to_owned)
                .unwrap_or_else(|| input.to_string());
            Some(
                match string(source, "decision_reason").or_else(|| string(source, "blocked_path")) {
                    Some(reason) => format!("{reason}\n\n{payload}"),
                    None => payload,
                },
            )
        };
        let body = if is_question {
            let questions = input["questions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|question| {
                    let text = string(question, "question")?;
                    Some(Question {
                        id: text.into(),
                        header: string(question, "header").map(str::to_owned),
                        text: text.into(),
                        choices: question["options"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|option| {
                                Some(QuestionChoice {
                                    label: string(option, "label")?.into(),
                                    description: string(option, "description").map(str::to_owned),
                                })
                            })
                            .collect(),
                        multi_select: question["multiSelect"] == true,
                        allow_free_text: true,
                    })
                })
                .collect();
            RequestBody::Questions { questions }
        } else {
            let mut options = vec![permission_option(
                "allow",
                if is_plan { "Approve" } else { "Allow once" },
                PermissionOptionKind::AllowOnce,
            )];
            if !suggestions.is_empty() {
                options.push(permission_option(
                    "always",
                    "Always allow (Claude's suggested rules)",
                    PermissionOptionKind::AllowAlways,
                ));
            }
            options.push(permission_option(
                "deny",
                "Deny",
                PermissionOptionKind::RejectOnce,
            ));
            RequestBody::Permission { options }
        };
        let request = InteractionRequest {
            request_id: id.into(),
            call_id: string(source, "tool_use_id").map(str::to_owned),
            title,
            detail,
            body,
            resolution: None,
        };
        let draft = self.timeline.draft(
            format!("request:{id}"),
            None,
            ItemKind::Request(request.clone()),
        );
        self.permissions.insert(
            id.into(),
            Permission {
                request,
                input,
                suggestions,
                draft: draft.clone(),
            },
        );
        events.push(SessionEvent::Item(draft));
        events.push(SessionEvent::Status(ThreadStatus::AwaitingInput));
    }

    fn cancel_permissions(&mut self, events: &mut Vec<SessionEvent>) {
        for (_, permission) in self.permissions.drain() {
            events.push(resolved(permission, RequestResolution::Cancelled));
        }
    }

    fn time_output(&mut self, row: &Value, now: Instant, events: &mut Vec<SessionEvent>) {
        if !main_lane(row) {
            return;
        }
        let event = &row["event"];
        match string(event, "type") {
            Some("message_start") => {
                self.usage.output_speed = None;
                events.push(SessionEvent::Usage(self.usage.clone()));
                let Some(id) = event["message"]["id"].as_str().filter(|id| !id.is_empty()) else {
                    self.request_timing = None;
                    return;
                };
                if !self.output_messages.insert(id.into()) {
                    self.request_timing = None;
                    return;
                }
                let Some(turn) = self.prompts.front().cloned().filter(|_| !self.interrupted) else {
                    self.request_timing = None;
                    return;
                };
                self.last_request = Some(token_usage(&event["message"]["usage"]));
                let valid = self.request_timing.is_none();
                self.request_timing = Some(RequestTiming {
                    turn,
                    started_at: now,
                    start_tokens: event["message"]["usage"]["output_tokens"].as_u64(),
                    last: None,
                    valid,
                });
            }
            Some("message_delta") => {
                if let (Some(request), Some(output)) = (
                    &mut self.last_request,
                    event["usage"]["output_tokens"].as_u64(),
                ) {
                    request.output = Some(output);
                }
                if let (Some(timing), Some(tokens)) = (
                    &mut self.request_timing,
                    event["usage"]["output_tokens"].as_u64(),
                ) {
                    let previous = timing.last.map(|p| p.0).or(timing.start_tokens);
                    if now < timing.started_at
                        || timing.last.is_some_and(|(_, at)| now < at)
                        || previous.is_some_and(|previous| tokens < previous)
                    {
                        timing.valid = false;
                    } else if previous.is_some_and(|previous| tokens > previous)
                        && now >= timing.started_at
                    {
                        if timing.last.is_some_and(|(_, at)| now < at) {
                            timing.valid = false;
                        } else {
                            timing.last = Some((tokens, now));
                        }
                    }
                }
            }
            Some("message_stop") => {
                self.usage.output_speed = self.request_timing.take().and_then(|timing| {
                    if self.interrupted
                        || !timing.valid
                        || self.prompts.front() != Some(&timing.turn)
                    {
                        return None;
                    }
                    let (tokens, ended) = timing.last?;
                    output_speed::sample_delta(
                        timing.start_tokens?,
                        tokens,
                        timing.started_at,
                        ended,
                        arco_proto::OutputSpeedBasis::CounterWindow,
                    )
                });
                events.push(SessionEvent::Usage(self.usage.clone()));
            }
            Some("error") => {
                self.request_timing = None;
                self.usage.output_speed = None;
                events.push(SessionEvent::Usage(self.usage.clone()));
            }
            _ => {}
        }
    }

    fn model_deltas(&mut self, raw: &Value) -> (Option<TokenUsage>, BTreeMap<String, TokenUsage>) {
        let Some(models) = raw.as_object().filter(|m| !m.is_empty()) else {
            self.counter_gap = true;
            return (None, BTreeMap::new());
        };
        // The first sample can include the entire resumed session.
        let first = self.model_counters.is_empty();
        let mut total = TokenUsage::default();
        let mut deltas = BTreeMap::new();
        for (name, model) in models {
            let read = model["cacheReadInputTokens"].as_u64();
            let usage = TokenUsage {
                input: add_tokens(
                    add_tokens(model["inputTokens"].as_u64(), read),
                    model["cacheCreationInputTokens"].as_u64(),
                ),
                cached_input: read,
                output: model["outputTokens"].as_u64(),
                reasoning: model["thinkingTokens"].as_u64(),
                ..Default::default()
            };
            total = accumulate_usage(&total, &usage);
            let previous = self.model_counters.insert(name.clone(), usage.clone());
            let diff = |now: Option<u64>, old: Option<u64>| {
                now.and_then(|n| n.checked_sub(old.unwrap_or(0)))
            };
            let prior = previous.unwrap_or_default();
            let delta = TokenUsage {
                input: diff(usage.input, prior.input),
                output: diff(usage.output, prior.output),
                cached_input: diff(usage.cached_input, prior.cached_input),
                reasoning: diff(usage.reasoning, prior.reasoning),
                ..Default::default()
            };
            if delta.input.is_none() || delta.output.is_none() {
                self.counter_gap = true;
            }
            deltas.insert(name.clone(), delta);
        }
        if std::mem::take(&mut self.counter_gap) || first {
            deltas.clear();
        }
        (Some(total), deltas)
    }

    fn result(&mut self, row: &Value, events: &mut Vec<SessionEvent>) {
        self.request_timing = None;
        let managed = self
            .prompts
            .front()
            .is_some_and(|id| self.managed_prompts.remove(id));
        let confirmed = !self.prompts.is_empty()
            && (row["subtype"] == "success"
                || managed
                    && row["usage"]["output_tokens"]
                        .as_u64()
                        .is_some_and(|n| n > 0));
        if let Some(state) = row.get("fast_mode_state").filter(|state| state.is_string()) {
            let fast_before = self.fast_mode_report();
            self.initialize["fast_mode_state"] = state.clone();
            self.initialize["fast_mode_disabled_reason"] = row["fast_mode_disabled_reason"].clone();
            if self.fast_mode_report() != fast_before {
                events.push(SessionEvent::Options(self.options()));
            }
        }
        self.timeline.finish_streams(events);
        self.cancel_permissions(events);
        let error = row["is_error"] == true
            || string(row, "subtype").is_some_and(|kind| kind.starts_with("error"));
        let interrupted = self.timeline.take_interrupted();
        let cancelled = std::mem::take(&mut self.interrupted)
            || interrupted
            || row["stop_reason"] == "cancelled";
        if cancelled || error {
            self.usage.output_speed = None;
            events.push(SessionEvent::Usage(self.usage.clone()));
        }
        let reason = if cancelled {
            StopReason::Cancelled
        } else {
            match string(row, "stop_reason") {
                Some("max_tokens" | "model_context_window_exceeded") => StopReason::MaxTokens,
                Some("refusal") => StopReason::Refusal,
                _ if error => StopReason::Error,
                _ => StopReason::EndTurn,
            }
        };
        let mut usage_this_turn = row["usage"].as_object().map(|_| token_usage(&row["usage"]));
        if let Some(last) = &mut usage_this_turn {
            last.context_used = self
                .last_request
                .take()
                .and_then(|u| u.input.map(|n| n.saturating_add(u.output.unwrap_or(0))));
        }
        let (total, breakdown) = self.model_deltas(&row["modelUsage"]);
        if total.is_some() || usage_this_turn.is_some() {
            self.usage.total = total.or_else(|| {
                let turn = usage_this_turn.as_ref()?;
                Some(accumulate_usage(
                    self.usage.total.as_ref().unwrap_or(&TokenUsage::default()),
                    turn,
                ))
            });
            if usage_this_turn.is_some() {
                self.usage.last_turn.clone_from(&usage_this_turn);
            }
            events.push(SessionEvent::Usage(self.usage.clone()));
        }
        let assistant_uuid = self.timeline.take_last_assistant_uuid();
        let id = string(row, "uuid")
            .or(self.timeline.turn.as_deref())
            .unwrap_or("claude");
        if error && !cancelled {
            let errors = row["errors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>();
            let text = if errors.is_empty() {
                string(row, "result")
                    .unwrap_or("Claude Code turn failed")
                    .into()
            } else {
                errors.join("\n")
            };
            events.push(SessionEvent::Item(self.timeline.draft(
                format!("error:{id}"),
                None,
                ItemKind::Notice {
                    level: NoticeLevel::Error,
                    text,
                    detail: None,
                },
            )));
        }
        let turn = assistant_uuid
            .as_deref()
            .or_else(|| self.timeline.turn.as_deref().filter(|_| cancelled))
            .unwrap_or(id);
        let mut turn_end = self.timeline.draft(
            format!("turn:{turn}"),
            None,
            ItemKind::TurnEnd {
                stop_reason: reason,
                usage: usage_this_turn,
                duration_ms: row["duration_ms"].as_u64(),
            },
        );
        turn_end.turn_id = assistant_uuid.or_else(|| self.timeline.turn.clone());
        let end_item_id = turn_end.id.clone();
        if managed {
            events.push(SessionEvent::TurnBreakdown {
                prompt: self.prompts.front().cloned().unwrap_or_default(),
                turn: turn_end
                    .turn_id
                    .clone()
                    .unwrap_or_else(|| turn_end.id.clone()),
                models: breakdown,
            });
        }
        events.push(SessionEvent::Item(turn_end));
        if confirmed {
            events.push(SessionEvent::TurnConfirmed { end_item_id });
        }
        self.prompts.pop_front();
        self.timeline.turn = self.prompts.front().cloned();
        events.push(SessionEvent::Status(
            if error && !cancelled && self.prompts.is_empty() {
                ThreadStatus::Error
            } else {
                self.status()
            },
        ));
    }

    fn rate_limit(&mut self, row: &Value, events: &mut Vec<SessionEvent>) {
        let rate = &row["rate_limit_info"];
        let windows: Vec<(&str, &Value)> = match rate["unifiedWindows"].as_object() {
            Some(windows) => windows
                .iter()
                .map(|(label, window)| (label.as_str(), window))
                .collect(),
            None => string(rate, "rateLimitType")
                .map(|label| vec![(label, rate)])
                .unwrap_or_default(),
        };
        let mut changed = false;
        for (label, window) in windows {
            let Some(used_percent) = window["utilization"]
                .as_f64()
                .map(|fraction| fraction.clamp(0.0, 1.0) * 100.0)
                .or_else(|| (window["status"] == "rejected").then_some(100.0))
            else {
                continue;
            };
            self.usage.rate_limits.retain(|entry| entry.label != label);
            self.usage.rate_limits.push(RateLimit {
                label: label.into(),
                used_percent,
                resets_at: window["resetsAt"]
                    .as_i64()
                    .map(|seconds| seconds.saturating_mul(1000)),
                detail: None,
            });
            changed = true;
        }
        if changed {
            events.push(SessionEvent::Usage(self.usage.clone()));
        } else {
            let shape = match rate.get("unifiedWindows") {
                Some(windows) if windows.is_object() => "unifiedWindows",
                Some(_) => "invalid-unifiedWindows",
                None if rate.is_object() => "legacy",
                None => "missing-rate-limit-info",
            };
            arco_agent_api::drift::report("claude", "rate_limit_event", Some(shape));
        }
    }
}

impl Permission {
    fn answer(&self, resolution: &RequestResolution) -> Result<Value> {
        let tool_id = &self.request.call_id;
        if matches!(resolution, RequestResolution::Cancelled) {
            return Ok(
                json!({"behavior":"deny","message":"Cancelled by user","toolUseID":tool_id}),
            );
        }
        match (&self.request.body, resolution) {
            (RequestBody::Permission { options }, RequestResolution::Selected { option_id }) => {
                let selected = options
                    .iter()
                    .find(|option| &option.id == option_id)
                    .ok_or_else(|| bad_request("Unknown Claude permission option"))?;
                match selected.kind {
                    PermissionOptionKind::AllowOnce | PermissionOptionKind::AllowAlways => {
                        let mut response = json!({"behavior":"allow","updatedInput":self.input,"toolUseID":tool_id});
                        if selected.kind == PermissionOptionKind::AllowAlways {
                            response["updatedPermissions"] = json!(self.suggestions);
                        }
                        Ok(response)
                    }
                    _ => Ok(
                        json!({"behavior":"deny","message":"Denied by user","toolUseID":tool_id}),
                    ),
                }
            }
            (RequestBody::Questions { questions }, RequestResolution::Answered { answers }) => {
                let mut input = self.input.as_object().cloned().unwrap_or_default();
                let mut output = serde_json::Map::new();
                for question in questions {
                    let values = answers
                        .get(&question.id)
                        .filter(|values| {
                            !values.is_empty() && (question.multi_select || values.len() == 1)
                        })
                        .ok_or_else(|| {
                            bad_request(format!("Missing or invalid answer for {}", question.text))
                        })?;
                    output.insert(question.text.clone(), json!(values.join(", ")));
                }
                input.insert("answers".into(), Value::Object(output));
                Ok(json!({"behavior":"allow","updatedInput":input,"toolUseID":tool_id}))
            }
            _ => Err(bad_request(
                "Resolution does not match Claude permission request",
            )),
        }
    }
}

fn resolved(mut permission: Permission, resolution: RequestResolution) -> SessionEvent {
    permission.request.resolution = Some(resolution);
    permission.draft.kind = ItemKind::Request(permission.request);
    SessionEvent::Item(permission.draft)
}

fn permission_option(id: &str, label: &str, kind: PermissionOptionKind) -> PermissionOption {
    PermissionOption {
        id: id.into(),
        label: label.into(),
        kind,
    }
}

fn control_error(response: &Value) -> AgentError {
    let text = string(response, "error").unwrap_or("Claude rejected the control request");
    let lower = text.to_ascii_lowercase();
    let code = if lower.contains("not logged in") || lower.contains("authentication required") {
        ErrorCode::AuthRequired
    } else {
        ErrorCode::BadRequest
    };
    AgentError::new(code, text)
}

pub(crate) fn prompt_blocks(content: &[ContentBlock]) -> Result<Vec<Value>> {
    if content.is_empty() {
        return Err(bad_request("Claude prompt has no content"));
    }
    content
        .iter()
        .filter(|block| !matches!(block, ContentBlock::File { .. }))
        .map(|block| match block {
            ContentBlock::Text { text } => Ok(json!({"type":"text","text":text})),
            ContentBlock::Image {
                mime_type,
                data: Some(data),
                ..
            } => Ok(json!({
                "type":"image","source":{"type":"base64","media_type":mime_type,"data":data}
            })),
            ContentBlock::Image { uri: Some(uri), .. }
                if uri.starts_with("https://") || uri.starts_with("http://") =>
            {
                Ok(json!({
                    "type":"image","source":{"type":"url","url":uri}
                }))
            }
            ContentBlock::Image { .. } => Err(bad_request(
                "Claude images require base64 data or an HTTP URL",
            )),
            ContentBlock::File { .. } => unreachable!(),
        })
        .collect()
}

fn slash_commands(value: &Value) -> Vec<SlashCommand> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|command| {
            Some(SlashCommand {
                name: string(command, "name")
                    .or_else(|| command.as_str())?
                    .trim_start_matches('/')
                    .into(),
                description: string(command, "description").map(str::to_owned),
                input_hint: string(command, "argumentHint").map(str::to_owned),
            })
        })
        .collect()
}

/// The `fastMode` setting for a speed choice.
fn fast(speed: &str) -> Result<bool> {
    match speed {
        "fast" => Ok(true),
        "standard" => Ok(false),
        _ => Err(bad_request("Unknown Claude speed")),
    }
}

/// Claude Code calls its default "Default (recommended)" and says which model that is only in
/// the description, "Use the default model (currently Opus 5.5) · …"; naming the model keeps
/// the composer from showing just "Default".
fn model_name(model: &Value, value: &str) -> String {
    let display = string(model, "displayName").unwrap_or(value);
    let current = string(model, "resolvedModel")
        .and_then(model_family)
        .or_else(|| {
            let text = string(model, "description")?;
            let (current, _) = text.split_once("(currently ")?.1.split_once(')')?;
            Some(current.trim().to_owned()).filter(|current| !current.is_empty())
        });
    match current {
        Some(model) if value == "default" || display.starts_with("Default") => {
            format!("{model} (default)")
        }
        _ => display.to_owned(),
    }
}

/// Claude Code lists its default beside the alias that names the same model ("default" and
/// "opus" both resolve to claude-opus-5-5); the alias stands for it so the menu shows one row.
fn default_alias(models: &[Value]) -> Option<&str> {
    let default = models.iter().find(|model| model["value"] == "default")?;
    let resolved = string(default, "resolvedModel")?;
    models
        .iter()
        .filter(|model| model["value"] != "default")
        .find(|model| string(model, "resolvedModel") == Some(resolved))
        .and_then(|model| string(model, "value"))
}

/// The listed value the session's model is: itself when listed, else the entry it resolves
/// to, with the default shown as its alias.
fn shown_model<'a>(models: &'a [Value], current: &'a str, alias: Option<&'a str>) -> &'a str {
    let listed = if models.iter().any(|model| model["value"] == current) {
        Some(current)
    } else {
        models
            .iter()
            .filter(|model| string(model, "resolvedModel") == Some(current))
            .filter_map(|model| string(model, "value"))
            .min_by_key(|value| *value == "default")
    };
    match (listed, alias) {
        (Some("default"), Some(alias)) => alias,
        (Some(listed), _) => listed,
        (None, _) => current,
    }
}

/// "claude-opus-5-5[1m]" reads "Opus 5.5".
fn model_family(id: &str) -> Option<String> {
    let id = id.split('[').next()?.strip_prefix("claude-")?;
    let mut parts = id.split('-');
    let family = parts.next().filter(|family| !family.is_empty())?;
    let version: Vec<_> = parts
        .take_while(|part| part.len() <= 2 && part.chars().all(|c| c.is_ascii_digit()))
        .collect();
    let mut letters = family.chars();
    let name: String = letters.next()?.to_uppercase().chain(letters).collect();
    Some(if version.is_empty() {
        name
    } else {
        format!("{name} {}", version.join("."))
    })
}

fn named(value: &str, name: &str) -> ConfigChoice {
    ConfigChoice {
        name: name.into(),
        ..choice(value)
    }
}

fn choice(value: &str) -> ConfigChoice {
    ConfigChoice {
        value: value.into(),
        name: value.into(),
        description: None,
        group: None,
        danger: false,
    }
}

fn option(
    id: &str,
    name: &str,
    category: ConfigCategory,
    current: &str,
    choices: Vec<ConfigChoice>,
) -> ConfigOption {
    ConfigOption {
        id: id.into(),
        name: name.into(),
        description: None,
        category,
        current_value: current.into(),
        choices,
    }
}

pub(crate) fn token_usage(value: &Value) -> TokenUsage {
    let input = value["input_tokens"].as_u64();
    let created = value["cache_creation_input_tokens"].as_u64();
    let cached = value["cache_read_input_tokens"].as_u64();
    TokenUsage {
        input: add_tokens(add_tokens(input, created), cached),
        cached_input: cached,
        output: value["output_tokens"].as_u64(),
        ..TokenUsage::default()
    }
}

pub(crate) fn accumulate_usage(total: &TokenUsage, additional: &TokenUsage) -> TokenUsage {
    TokenUsage {
        input: add_tokens(total.input, additional.input),
        cached_input: add_tokens(total.cached_input, additional.cached_input),
        output: add_tokens(total.output, additional.output),
        reasoning: add_tokens(total.reasoning, additional.reasoning),
        ..TokenUsage::default()
    }
}

pub(crate) fn add_tokens(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.saturating_add(right)),
        _ => left.or(right),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_default_model_shows_as_the_alias_of_the_same_model() {
        let models = |state: &State| {
            let option = state
                .options()
                .into_iter()
                .find(|option| option.id == "model")
                .unwrap();
            let values: Vec<_> = option.choices.into_iter().map(|c| c.value).collect();
            (option.current_value, values)
        };
        let mut state = State {
            model: "default".into(),
            initialize: serde_json::json!({"models": [
                {"value": "default", "displayName": "Default (recommended)",
                    "resolvedModel": "claude-opus-5-5"},
                {"value": "opus", "displayName": "Opus", "resolvedModel": "claude-opus-5-5"},
                {"value": "sonnet", "displayName": "Sonnet", "resolvedModel": "claude-sonnet-5-5"},
            ]}),
            ..State::default()
        };
        assert_eq!(
            models(&state),
            ("opus".into(), vec!["opus".into(), "sonnet".into()])
        );
        state.model = "claude-opus-5-5".into();
        assert_eq!(
            models(&state).0,
            "opus",
            "the model Claude reports at start"
        );
        state.model = "sonnet".into();
        assert_eq!(models(&state).0, "sonnet");
        state.initialize["models"][1]["resolvedModel"] = "claude-opus-5-1".into();
        state.model = "default".into();
        assert_eq!(
            models(&state),
            (
                "default".into(),
                vec!["default".into(), "opus".into(), "sonnet".into()]
            ),
            "a default no alias names stays listed"
        );
    }

    #[test]
    fn the_default_model_is_named_by_the_model_it_currently_uses() {
        let resolved = json!({"value":"default","displayName":"Default (recommended)",
            "resolvedModel":"claude-opus-5-5[1m]","description":"Most capable"});
        assert_eq!(model_name(&resolved, "default"), "Opus 5.5 (default)");
        assert_eq!(
            model_family("claude-sonnet-4-5-20250929").unwrap(),
            "Sonnet 4.5"
        );
        assert_eq!(model_family("gpt-5"), None);
        let model_name = |value, display: Option<&str>, description: Option<&str>| {
            let model = json!({"value":value,"displayName":display,"description":description});
            model_name(&model, value)
        };
        let described = Some("Use the default model (currently Opus 5.5) · $5/$25 per Mtok");
        let name = model_name("default", Some("Default (recommended)"), described);
        assert_eq!(name, "Opus 5.5 (default)");
        let name = model_name(
            "default",
            Some("Default (recommended)"),
            Some("Org default"),
        );
        assert_eq!(name, "Default (recommended)");
        assert_eq!(model_name("sonnet", Some("Sonnet"), described), "Sonnet");
        assert_eq!(model_name("haiku", None, None), "haiku");
    }
    fn timed(s: &mut State, event: Value, now: Instant) {
        s.time_output(
            &json!({"type":"stream_event","event":event}),
            now,
            &mut Vec::new(),
        );
    }
    fn begin(s: &mut State, count: Option<u64>, now: Instant) {
        timed(
            s,
            json!({"type":"message_start","message":{"id":format!("message-{}",s.output_messages.len()),"usage":{"output_tokens":count}}}),
            now,
        );
    }
    #[test]
    fn managed_result_uses_child_deltas_and_last_main_context_only() {
        let mut s = State::default();
        let mut events = Vec::new();
        for (id, total) in [("t1", 10), ("t2", 20)] {
            s.prompts.push_back(id.into());
            s.managed_prompts.insert(id.into());
            s.last_request = Some(TokenUsage {
                input: Some(4),
                output: Some(1),
                ..Default::default()
            });
            events.clear();
            s.result(&json!({"subtype":"success","usage":{"input_tokens":9,"output_tokens":2},
                "modelUsage":{"main":{"inputTokens":total,"outputTokens":total/5},
                "child":{"inputTokens":total*2,"cacheReadInputTokens":total,"outputTokens":total/2}}}),&mut events);
            assert_eq!(s.usage.last_turn.as_ref().unwrap().context_used, Some(5));

            let models = events
                .iter()
                .find_map(|e| match e {
                    SessionEvent::TurnBreakdown { models, .. } => Some(models),
                    _ => None,
                })
                .unwrap();
            if id == "t1" {
                assert!(models.is_empty());
                continue;
            }
            assert_eq!(models["child"].input, Some(30));
            assert_eq!(models["child"].output, Some(5));
            assert_eq!(models["main"].input, Some(10));
        }
        let (_, delta) = s.model_deltas(&json!({"main":{"inputTokens":1,"outputTokens":1}}));
        assert!(delta.is_empty());
        let (_, delta) = s.model_deltas(&json!({"main":{"inputTokens":3,"outputTokens":2}}));
        assert_eq!(delta["main"].input, Some(2));
    }
    #[test]
    fn output_on_error_only_confirms_managed_prompts() {
        for managed in [false, true] {
            let mut s = State::default();
            s.prompts.push_back("id".into());
            if managed {
                s.managed_prompts.insert("id".into());
            }
            let mut events = Vec::new();
            s.result(
                &json!({"subtype":"error","usage":{"output_tokens":8}}),
                &mut events,
            );
            assert_eq!(
                events
                    .iter()
                    .any(|e| matches!(e, SessionEvent::TurnConfirmed { .. })),
                managed
            );
        }
    }
    #[test]
    fn output_counter_subtracts_initial_usage_and_ignores_duplicate_metadata_tail() {
        let mut s = State::default();
        s.prompts.push_back("turn".into());
        let now = Instant::now();
        begin(&mut s, Some(17), now);
        timed(
            &mut s,
            json!({"type":"message_delta","usage":{"output_tokens":117}}),
            now + Duration::from_secs(2),
        );
        timed(
            &mut s,
            json!({"type":"message_delta","usage":{"output_tokens":117}}),
            now + Duration::from_secs(8),
        );
        timed(
            &mut s,
            json!({"type":"message_stop"}),
            now + Duration::from_secs(12),
        );
        let speed = s.usage.output_speed.unwrap();
        assert_eq!((speed.tokens, speed.per_second()), (100, Some(50.)));
        assert_eq!(
            speed.basis,
            Some(arco_proto::OutputSpeedBasis::CounterWindow)
        );
        begin(&mut s, Some(7), now + Duration::from_secs(20));
        assert!(s.usage.output_speed.is_none());
        timed(
            &mut s,
            json!({"type":"message_delta","usage":{"output_tokens":57}}),
            now + Duration::from_secs(22),
        );
        timed(
            &mut s,
            json!({"type":"message_stop"}),
            now + Duration::from_secs(25),
        );
        assert_eq!(s.usage.output_speed.unwrap().per_second(), Some(25.));
    }
    #[test]
    fn starts_seen_while_cancelled_cannot_be_replayed_in_the_next_turn() {
        let now = Instant::now();
        let mut s = State::default();
        s.prompts.push_back("a".into());
        s.interrupted = true;
        let start = json!({"type":"message_start","message":{"id":"cancelled-message","usage":{"output_tokens":17}}});
        timed(&mut s, start.clone(), now);
        assert!(s.request_timing.is_none());
        s.prompts.pop_front();
        s.prompts.push_back("b".into());
        s.interrupted = false;
        timed(&mut s, start, now + Duration::from_secs(1));
        timed(
            &mut s,
            json!({"type":"message_delta","usage":{"output_tokens":117}}),
            now + Duration::from_secs(2),
        );
        timed(
            &mut s,
            json!({"type":"message_stop"}),
            now + Duration::from_secs(3),
        );
        assert!(s.usage.output_speed.is_none());
    }
    #[test]
    fn completed_message_replay_cannot_create_a_new_fast_sample() {
        let mut s = State::default();
        s.prompts.push_back("turn".into());
        let now = Instant::now();
        let start = json!({"type":"message_start","message":{"id":"replayed","usage":{"output_tokens":17}}});
        for (a, b) in [(0, 2), (10, 11)] {
            timed(&mut s, start.clone(), now + Duration::from_secs(a));
            timed(
                &mut s,
                json!({"type":"message_delta","usage":{"output_tokens":117}}),
                now + Duration::from_secs(b),
            );
            timed(
                &mut s,
                json!({"type":"message_stop"}),
                now + Duration::from_secs(b),
            );
            if a == 0 {
                assert_eq!(s.usage.output_speed.unwrap().per_second(), Some(50.));
            } else {
                assert!(s.usage.output_speed.is_none());
            }
        }
    }
    #[test]
    fn unknown_or_regressing_counters_and_overlapping_starts_are_not_guessed() {
        let now = Instant::now();
        for case in 0..3 {
            let mut s = State::default();
            s.prompts.push_back("turn".into());
            begin(&mut s, (case != 0).then_some(17), now);
            if case == 2 {
                begin(&mut s, Some(17), now + Duration::from_secs(1));
            }
            if case == 1 {
                timed(
                    &mut s,
                    json!({"type":"message_delta","usage":{"output_tokens":10}}),
                    now + Duration::from_secs(1),
                );
            }
            timed(
                &mut s,
                json!({"type":"message_delta","usage":{"output_tokens":117}}),
                now + Duration::from_secs(2),
            );
            timed(
                &mut s,
                json!({"type":"message_stop"}),
                now + Duration::from_secs(3),
            );
            assert!(s.usage.output_speed.is_none(), "case {case}");
        }
    }
    #[test]
    fn child_lane_counters_and_late_stops_cannot_cross_turn_ownership() {
        let mut s = State::default();
        s.prompts.push_back("a".into());
        let now = Instant::now();
        begin(&mut s, Some(1), now);
        s.time_output(&json!({"parent_tool_use_id":"tool","event":{"type":"message_delta","usage":{"output_tokens":9999}}}),now+Duration::from_secs(1),&mut Vec::new());
        timed(
            &mut s,
            json!({"type":"message_delta","usage":{"output_tokens":101}}),
            now + Duration::from_secs(2),
        );
        s.prompts.pop_front();
        s.prompts.push_back("b".into());
        timed(
            &mut s,
            json!({"type":"message_stop"}),
            now + Duration::from_secs(3),
        );
        assert!(s.usage.output_speed.is_none());
        begin(&mut s, Some(1), now + Duration::from_secs(4));
        s.interrupted = true;
        timed(
            &mut s,
            json!({"type":"message_delta","usage":{"output_tokens":101}}),
            now + Duration::from_secs(5),
        );
        timed(
            &mut s,
            json!({"type":"message_stop"}),
            now + Duration::from_secs(6),
        );
        assert!(s.usage.output_speed.is_none());
    }

    #[test]
    fn rate_limit_reads_every_unified_window() {
        let row = serde_json::from_str(include_str!("../tests/fixtures/rate_limit.json")).unwrap();
        let mut state = State::default();
        let mut events = Vec::new();
        state.rate_limit(&row, &mut events);
        assert_eq!(events.len(), 1);
        let limits: Vec<_> = state
            .usage
            .rate_limits
            .iter()
            .map(|limit| {
                (
                    limit.label.as_str(),
                    limit.used_percent.round() as i64,
                    limit.resets_at,
                )
            })
            .collect();
        assert_eq!(
            limits,
            [
                ("five_hour", 18, Some(1_800_000_000_000)),
                ("seven_day", 74, Some(1_800_604_800_000))
            ]
        );
    }

    #[test]
    fn speed_follows_the_model_and_claudes_fast_mode_report() {
        let speed = |state: &State, selected: &[(&str, &str)]| {
            let selected = selected
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect();
            state
                .options_for(&selected)
                .into_iter()
                .find(|option| option.id == "speed")
                .map(|option| {
                    let names: Vec<_> = option.choices.iter().map(|c| c.name.clone()).collect();
                    (option.current_value, names)
                })
        };
        let mut state = State {
            model: "default".into(),
            initialize: serde_json::json!({
                "models": [
                    {"value": "default", "supportsFastMode": true},
                    {"value": "haiku"},
                ],
                "fast_mode_state": "off",
                "fast_mode_disabled_reason": "sdk_opt_in_required",
            }),
            ..State::default()
        };
        assert_eq!(
            speed(&state, &[]),
            Some(("standard".into(), vec!["Standard".into(), "Fast".into()]))
        );
        assert_eq!(speed(&state, &[("speed", "fast")]).unwrap().0, "fast");
        assert_eq!(speed(&state, &[("model", "haiku")]), None);
        state.initialize["fast_mode_disabled_reason"] = "extra_usage_disabled".into();
        assert_eq!(speed(&state, &[]), None);
        state.speed = "fast".into();
        assert_eq!(
            speed(&state, &[]).unwrap().0,
            "fast",
            "a chosen Fast can be turned off"
        );
        let fast_choice = state
            .options()
            .into_iter()
            .find(|option| option.id == "speed")
            .unwrap()
            .choices
            .remove(1);
        assert_eq!(
            fast_choice.description.as_deref(),
            Some("Claude Code reports fast mode is unavailable (extra_usage_disabled)")
        );
        let mut events = Vec::new();
        state.result(
            &serde_json::json!({"type": "result", "subtype": "success", "fast_mode_state": "on"}),
            &mut events,
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, SessionEvent::Options(options)
            if options.iter().any(|option| option.id == "speed"
                && option.choices[1].description.is_none())))
        );
        state.speed.clear();
        state.initialize["fast_mode_disabled_reason"] = serde_json::Value::Null;
        state.initialize["fast_mode_state"] = "on".into();
        assert_eq!(speed(&state, &[]).unwrap().0, "fast");
        assert!(fast("fast").unwrap());
        assert!(!fast("standard").unwrap());
        assert!(fast("max").is_err());
    }
    #[test]
    fn unusable_rate_reports_each_window_shape_once() {
        let mut state = State::default();
        let mut events = Vec::new();
        for _ in 0..2 {
            for info in [
                serde_json::json!({"unifiedWindows":{"five_hour":{"utilization":"0.3"}}}),
                serde_json::json!({"unifiedWindows":[]}),
            ] {
                state.rate_limit(&serde_json::json!({"rate_limit_info":info}), &mut events);
            }
        }
        assert!(events.is_empty());
        let diagnostics = arco_agent_api::drift::drain();
        for shape in ["unifiedWindows", "invalid-unifiedWindows"] {
            let expected = format!("Native format drift: claude rate_limit_event ({shape})");
            assert_eq!(
                diagnostics
                    .iter()
                    .filter(|entry| **entry == expected)
                    .count(),
                1
            );
        }
    }
}
