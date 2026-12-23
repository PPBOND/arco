//! A conversation in its own Pi process.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

use arco_agent_api::{
    AgentError, AgentOptions, EventSink, ItemDraft, Result, Session, SessionEvent, WireLog,
    async_trait, output_speed, process::SpawnSpec,
};
use arco_proto::{
    ConfigOption, ContentBlock, InteractionRequest, ItemKind, NoticeLevel, OutputSpeedBasis,
    PermissionOption, PermissionOptionKind, Question, QuestionChoice, RequestBody,
    RequestResolution, SlashCommand, StopReason, ThreadStatus, ThreadUsage, TokenUsage, ToolStatus,
    rpc::ErrorCode,
};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, mpsc};

use crate::{
    bad_request,
    items::{self, Calls, Progress},
    options::{self, Model},
    rpc::{self, Report, Rpc},
    string, uuid,
};

const START: Duration = Duration::from_secs(60);
const SETTING: Duration = Duration::from_secs(15);
/// A prompt that an extension takes over can answer only after a dialog. The message counts as
/// sent by then, and a later refusal ends the turn.
const ACCEPT: Duration = Duration::from_secs(10);

pub(crate) enum Launch {
    New,
    Resume(PathBuf),
    Fork(PathBuf),
}

pub(crate) struct PiSession {
    weak: Weak<Self>,
    id: String,
    rpc: Arc<Rpc>,
    sink: Mutex<EventSink>,
    state: Mutex<State>,
    /// One message or setting at a time.
    writes: AsyncMutex<()>,
}

#[derive(Default)]
struct State {
    /// What the user calls the connected model services.
    services: BTreeMap<String, String>,
    models: Vec<Model>,
    model: Option<Model>,
    level: String,
    levels: Vec<String>,
    commands: Vec<SlashCommand>,
    turn: Option<Turn>,
    /// The reply that streams now.
    reply: Option<Reply>,
    calls: Calls,
    dialogs: HashMap<String, Dialog>,
    /// Messages Pi has not shown back yet, oldest first.
    sent: VecDeque<String>,
    notes: usize,
    usage: ThreadUsage,
    closed: Option<String>,
}

struct Turn {
    id: String,
    started: Instant,
    usage: TokenUsage,
    stop: Option<StopReason>,
    error: Option<String>,
    interrupted: bool,
    /// Pi began to work on it.
    running: bool,
}

struct Reply {
    stamp: i64,
    /// The parts already on screen, by their place in the reply.
    parts: HashMap<usize, Part>,
    first: Option<Instant>,
}

impl Reply {
    fn new(stamp: i64) -> Self {
        Self {
            stamp,
            parts: HashMap::new(),
            first: None,
        }
    }
}

struct Part {
    text: String,
    thought: bool,
    done: bool,
}

impl Part {
    fn item(&self, id: String, ts: i64, turn: Option<String>) -> SessionEvent {
        let (text, streaming) = (self.text.clone(), !self.done);
        SessionEvent::Item(ItemDraft {
            id,
            ts: Some(ts),
            turn_id: turn,
            kind: if self.thought {
                ItemKind::Reasoning { text, streaming }
            } else {
                ItemKind::AgentMessage { text, streaming }
            },
        })
    }
}

struct Dialog {
    draft: ItemDraft,
    method: String,
}

impl Dialog {
    fn resolved(mut self, resolution: RequestResolution) -> SessionEvent {
        if let ItemKind::Request(request) = &mut self.draft.kind {
            request.resolution = Some(resolution);
        }
        SessionEvent::Item(self.draft)
    }
}

fn number(value: &Value, key: &str) -> usize {
    value[key].as_u64().unwrap_or_default() as usize
}

/// The words and pictures of a message as Pi takes them.
pub(crate) fn prompt(content: &[ContentBlock]) -> Result<(String, Vec<Value>)> {
    let mut texts = Vec::new();
    let mut images = Vec::new();
    for block in content {
        match block {
            ContentBlock::Text { text } => texts.push(text.as_str()),
            ContentBlock::Image {
                mime_type,
                data: Some(data),
                ..
            } => images.push(json!({"type":"image","data":data,"mimeType":mime_type})),
            ContentBlock::Image { .. } => {
                return Err(bad_request("Pi takes pictures only with their data"));
            }
            ContentBlock::File { .. } => {}
        }
    }
    let text = texts.join("\n\n");
    if text.trim().is_empty() && images.is_empty() {
        return Err(bad_request("The message for Pi is empty"));
    }
    Ok((text, images))
}

impl PiSession {
    pub async fn launch(
        mut spec: SpawnSpec,
        cwd: Option<PathBuf>,
        mode: Launch,
        choices: &BTreeMap<String, String>,
        services: BTreeMap<String, String>,
        sink: EventSink,
    ) -> Result<Arc<Self>> {
        spec.cwd = cwd.or(spec.cwd);
        let own = std::mem::take(&mut spec.args);
        spec.args.extend(["--mode".into(), "rpc".into()]);
        match mode {
            Launch::New => {}
            Launch::Resume(path) => spec.args.extend(["--session".into(), path.into()]),
            Launch::Fork(path) => spec.args.extend(["--fork".into(), path.into()]),
        }
        spec.args.extend(own);
        let (rpc, reports) = Rpc::start(spec).await?;
        let found = rpc.call(json!({"type":"get_state"}), START).await?;
        let id = string(&found, "sessionId")
            .ok_or_else(|| rpc::unavailable("Pi did not name its session"))?
            .to_owned();
        let ask = |command: &str| rpc.call(json!({"type":command}), START);
        let (models, levels, commands, stats) = tokio::join!(
            ask("get_available_models"),
            ask("get_available_thinking_levels"),
            ask("get_commands"),
            ask("get_session_stats"),
        );
        let tokens = stats.map(|stats| items::token_usage(&stats["tokens"]));
        let mut state = State {
            services,
            models: read_models(&models?),
            commands: options::commands(&commands.unwrap_or_default()),
            usage: ThreadUsage {
                total: tokens
                    .ok()
                    .filter(|total| total.output.unwrap_or_default() > 0),
                ..ThreadUsage::default()
            },
            ..State::default()
        };
        state.apply(&found, &levels.unwrap_or_default());
        let session = Arc::new_cyclic(|weak| Self {
            weak: weak.clone(),
            id,
            rpc,
            sink: Mutex::new(sink),
            state: Mutex::new(state),
            writes: AsyncMutex::new(()),
        });
        tokio::spawn(Self::receive(Arc::downgrade(&session), reports));
        // The model decides which thinking levels there are.
        for id in [options::MODEL, options::THINKING] {
            if let Some(value) = choices.get(id) {
                session.choose(id, value).await?;
            }
        }
        if let Some(id) = choices
            .keys()
            .find(|id| ![options::MODEL, options::THINKING].contains(&id.as_str()))
        {
            return Err(bad_request(format!("Unknown Pi option: {id}")));
        }
        session.announce();
        Ok(session)
    }

    fn announce(&self) {
        let state = self.state.lock().unwrap();
        self.emit(SessionEvent::Options(state.options()));
        self.emit(SessionEvent::Commands(state.commands.clone()));
        if let Some(model) = &state.model {
            self.emit(SessionEvent::Model(Some(model.id.clone())));
        }
    }

    pub fn agent_options(&self) -> AgentOptions {
        let state = self.state.lock().unwrap();
        AgentOptions {
            options: state.options(),
            commands: state.commands.clone(),
        }
    }

    /// The providers Pi has credentials for. It lists the models of no other.
    pub fn providers(&self) -> Vec<String> {
        let state = self.state.lock().unwrap();
        let mut providers: Vec<_> = state.models.iter().map(|m| m.provider.clone()).collect();
        providers.sort_unstable();
        providers.dedup();
        providers
    }

    pub fn closed(&self) -> bool {
        self.state.lock().unwrap().closed.is_some()
    }

    /// Gives a session that was started ahead of its first message to the conversation.
    pub fn activate(&self, sink: EventSink, mut held: mpsc::UnboundedReceiver<SessionEvent>) {
        let mut current = self.sink.lock().unwrap();
        while let Ok(event) = held.try_recv() {
            let _ = sink.send(event);
        }
        *current = sink;
    }

    /// Lets Pi write what it still holds before it goes.
    pub async fn finish(&self) {
        self.rpc.process.close_stdin();
        let _ = tokio::time::timeout(Duration::from_secs(5), self.rpc.process.wait()).await;
        let _ = self.rpc.process.stop().await;
    }

    fn emit(&self, event: SessionEvent) {
        let _ = self.sink.lock().unwrap().send(event);
    }

    async fn receive(weak: Weak<Self>, mut reports: mpsc::Receiver<Report>) {
        while let Some(report) = reports.recv().await {
            let Some(session) = weak.upgrade() else {
                return;
            };
            match report {
                Report::Event(record) => session.accept(&record),
                Report::Closed(reason) => session.close(reason),
            }
        }
    }

    fn close(&self, reason: Option<String>) {
        let mut state = self.state.lock().unwrap();
        state.closed = Some(reason.clone().unwrap_or_else(|| "Pi closed".into()));
        let mut events = Vec::new();
        state.finish_reply(None, &mut events);
        state.dismiss_all(&mut events);
        for call in state.calls.abandon() {
            events.push(SessionEvent::Item(call));
        }
        state.turn = None;
        for event in events {
            self.emit(event);
        }
        self.emit(SessionEvent::Closed { error: reason });
    }

    fn accept(&self, record: &Value) {
        let mut events = Vec::new();
        let mut expires = None;
        {
            let mut state = self.state.lock().unwrap();
            state.accept(record, &mut events);
            if record["type"] == "extension_ui_request"
                && let Some(id) = string(record, "id")
                && state.dialogs.contains_key(id)
                && let Some(ms) = record["timeout"].as_u64()
            {
                expires = Some((id.to_owned(), Duration::from_millis(ms)));
            }
            for event in events {
                self.emit(event);
            }
        }
        // Pi answers for the user when the time is up, and says nothing about it.
        if let Some((id, after)) = expires {
            let weak = self.weak.clone();
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                if let Some(session) = weak.upgrade() {
                    session.dismiss(&id);
                }
            });
        }
    }

    fn dismiss(&self, id: &str) {
        let mut state = self.state.lock().unwrap();
        if let Some(dialog) = state.dialogs.remove(id) {
            self.emit(dialog.resolved(RequestResolution::Cancelled));
            self.emit(SessionEvent::Status(state.status()));
        }
    }

    async fn deliver(&self, content: Vec<ContentBlock>, steers: Option<&str>) -> Result<()> {
        arco_agent_api::preparing_prompt();
        let (text, images) = prompt(&content)?;
        let item = format!("user:{}", uuid()?);
        let _writes = self.writes.lock().await;
        arco_agent_api::claim_prompt(self)?;
        let (turn, active) = {
            let mut state = self.state.lock().unwrap();
            if let Some(reason) = &state.closed {
                return Err(rpc::unavailable(reason.clone()));
            }
            let current = state.turn.as_ref().map(|turn| turn.id.clone());
            if steers.is_some() && steers != current.as_deref() {
                return Err(AgentError::new(ErrorCode::Busy, "Pi's turn has ended"));
            }
            let active = current.is_some();
            let turn = current.unwrap_or_else(|| state.begin(item.clone()));
            state.sent.push_back(item.clone());
            state.usage.output_speed = None;
            let draft = ItemDraft {
                id: item.clone(),
                ts: None,
                turn_id: Some(turn.clone()),
                kind: ItemKind::UserMessage { content },
            };
            // Until the agent has it, a suggested answer is only a proposal.
            if arco_agent_api::SUGGESTED_INPUT.try_with(|_| ()).is_ok() {
                self.emit(SessionEvent::SuggestedEcho(draft));
            } else {
                self.emit(SessionEvent::Item(draft));
                self.emit(SessionEvent::Usage(state.usage.clone()));
                self.emit(SessionEvent::Status(state.status()));
            }
            (turn, active)
        };
        self.rpc.process.begin_user_work();
        arco_agent_api::writing_prompt(Some(&turn));
        let compact = options::compact_instructions(&text).filter(|_| !active);
        let command = match compact {
            Some("") => json!({"type":"compact"}),
            Some(instructions) => json!({"type":"compact","customInstructions":instructions}),
            None => {
                let mut command = json!({"type":"prompt","message":text});
                if !images.is_empty() {
                    command["images"] = images.into();
                }
                if active {
                    command["streamingBehavior"] = json!("steer");
                }
                command
            }
        };
        let compacts = compact.is_some();
        let mut reply = match self.rpc.send(command).await {
            Ok(reply) => reply,
            Err(error) => {
                self.refused(&item, &turn, active, &error);
                return Err(error);
            }
        };
        match tokio::time::timeout(ACCEPT, reply.get()).await {
            Ok(Ok(data)) => {
                self.accepted(&item, &turn, active, compacts, &data);
                Ok(())
            }
            Ok(Err(error)) => {
                self.refused(&item, &turn, active, &error);
                Err(error)
            }
            Err(_) => {
                let weak = self.weak.clone();
                tokio::spawn(async move {
                    let result = reply.get().await;
                    let Some(session) = weak.upgrade() else {
                        return;
                    };
                    match result {
                        Ok(data) => session.accepted(&item, &turn, active, compacts, &data),
                        Err(error) => session.refused(&item, &turn, active, &error),
                    }
                });
                Ok(())
            }
        }
    }

    /// A message that no run follows, such as a command of an extension, ends its turn itself.
    fn accepted(&self, item: &str, turn: &str, active: bool, compacts: bool, data: &Value) {
        if !(compacts || data["disposition"] == "handled") {
            return;
        }
        let mut state = self.state.lock().unwrap();
        state.sent.retain(|sent| sent != item);
        let waits = state
            .turn
            .as_ref()
            .is_some_and(|current| current.id == turn && !current.running);
        if waits && !active {
            let mut events = Vec::new();
            state.end_turn(false, &mut events);
            for event in events {
                self.emit(event);
            }
        }
    }

    fn refused(&self, item: &str, turn: &str, active: bool, error: &AgentError) {
        let mut state = self.state.lock().unwrap();
        state.sent.retain(|sent| sent != item);
        let mut events = Vec::new();
        if !active
            && state
                .turn
                .as_ref()
                .is_some_and(|current| current.id == turn)
        {
            if let Some(turn) = &mut state.turn {
                turn.error = Some(error.message.clone());
            }
            state.end_turn(false, &mut events);
        } else if error.code == ErrorCode::AuthRequired {
            events.push(SessionEvent::AuthRequired);
        }
        for event in events {
            self.emit(event);
        }
    }

    async fn choose(&self, id: &str, value: &str) -> Result<()> {
        match id {
            options::MODEL => {
                let current = self.state.lock().unwrap().model.as_ref().map(Model::value);
                if current.as_deref() == Some(value) {
                    return Ok(());
                }
                let (provider, model) = options::model_parts(value)
                    .ok_or_else(|| bad_request(format!("Unknown Pi model: {value}")))?;
                let command = json!({"type":"set_model","provider":provider,"modelId":model});
                self.rpc.call(command, SETTING).await?;
            }
            options::THINKING => {
                if self.state.lock().unwrap().level == value {
                    return Ok(());
                }
                let command = json!({"type":"set_thinking_level","level":value});
                self.rpc.call(command, SETTING).await?;
            }
            _ => return Err(bad_request(format!("Unknown Pi option: {id}"))),
        }
        let ask = |command: &str| self.rpc.call(json!({"type":command}), SETTING);
        let (found, levels) = tokio::join!(ask("get_state"), ask("get_available_thinking_levels"));
        self.state.lock().unwrap().apply(&found?, &levels?);
        Ok(())
    }
}

fn read_models(reply: &Value) -> Vec<Model> {
    let models = reply["models"].as_array().into_iter().flatten();
    models.filter_map(Model::read).collect()
}

impl State {
    fn apply(&mut self, found: &Value, levels: &Value) {
        self.model = Model::read(&found["model"]);
        if let Some(level) = string(found, "thinkingLevel") {
            self.level = level.into();
        }
        let listed = levels["levels"].as_array().into_iter().flatten();
        self.levels = listed
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
    }

    fn options(&self) -> Vec<ConfigOption> {
        let provider = |id: &str| {
            let service = self.services.get(id).map(String::as_str);
            service.unwrap_or(crate::account::name(id)).to_owned()
        };
        let model = self.model.as_ref();
        options::options(&self.models, model, &self.levels, &self.level, provider)
    }

    fn status(&self) -> ThreadStatus {
        if !self.dialogs.is_empty() {
            ThreadStatus::AwaitingInput
        } else if self.turn.is_some() {
            ThreadStatus::Running
        } else {
            ThreadStatus::Idle
        }
    }

    fn begin(&mut self, id: String) -> String {
        self.turn = Some(Turn {
            id: id.clone(),
            started: Instant::now(),
            usage: TokenUsage::default(),
            stop: None,
            error: None,
            interrupted: false,
            running: false,
        });
        id
    }

    fn turn_id(&self) -> Option<String> {
        self.turn.as_ref().map(|turn| turn.id.clone())
    }

    fn note(
        &mut self,
        id: Option<String>,
        level: NoticeLevel,
        text: impl Into<String>,
        detail: Option<Value>,
        events: &mut Vec<SessionEvent>,
    ) {
        let text = text.into();
        if text.trim().is_empty() {
            return;
        }
        self.notes += 1;
        let id = id.unwrap_or_else(|| {
            format!("note:{}:{}", self.turn_id().unwrap_or_default(), self.notes)
        });
        let turn = self.turn_id();
        let item = items::notice(id, None, turn.as_deref(), level, text, detail);
        events.push(SessionEvent::Item(item));
    }

    fn accept(&mut self, record: &Value, events: &mut Vec<SessionEvent>) {
        match string(record, "type") {
            Some("agent_start") => {
                if self.turn.is_none() {
                    self.notes += 1;
                    self.begin(format!("own:{}", self.notes));
                }
                if let Some(turn) = &mut self.turn {
                    turn.running = true;
                }
                events.push(SessionEvent::Status(self.status()));
            }
            Some("message_start") => self.message_start(&record["message"], events),
            Some("message_update") => self.message_update(record, events),
            Some("message_end") => self.message_end(&record["message"], events),
            Some("tool_execution_start") => {
                if let (Some(id), Some(name)) =
                    (string(record, "toolCallId"), string(record, "toolName"))
                {
                    let (turn, input) = (self.turn_id(), Some(&record["args"]));
                    let stamp = self.reply.as_ref().map_or(0, |reply| reply.stamp);
                    let status = ToolStatus::InProgress;
                    let call = self
                        .calls
                        .open(id, name, input, stamp, turn.as_deref(), status);
                    events.push(SessionEvent::Item(call));
                }
            }
            Some("tool_execution_update") => {
                let id = string(record, "toolCallId").unwrap_or_default();
                match self.calls.progress(id, &record["partialResult"]) {
                    Some(Progress::Text { item_id, delta }) => {
                        events.push(SessionEvent::TextDelta { item_id, delta });
                    }
                    Some(Progress::Item(item)) => events.push(SessionEvent::Item(*item)),
                    None => {}
                }
            }
            Some("tool_execution_end") => {
                let id = string(record, "toolCallId").unwrap_or_default();
                let failed = record["isError"] == true;
                if let Some(item) = self.calls.settle(id, &record["result"], failed) {
                    events.push(SessionEvent::Item(item));
                }
            }
            Some("agent_settled") => {
                self.finish_reply(None, events);
                if self.turn.is_some() {
                    self.end_turn(record["aborted"] == true, events);
                }
            }
            Some("compaction_start") => {
                let id = Some(self.compaction_id());
                let text = "Pi is compacting the conversation";
                self.note(id, NoticeLevel::Info, text, None, events);
            }
            Some("compaction_end") => self.compaction_end(record, events),
            Some("auto_retry_start") => {
                let id = Some(format!("retry:{}", self.turn_id().unwrap_or_default()));
                let reason = string(record, "errorMessage").unwrap_or("The request failed");
                let (n, of) = (number(record, "attempt"), number(record, "maxAttempts"));
                let text = format!("{reason} (attempt {n} of {of})");
                self.note(id, NoticeLevel::Warning, text, None, events);
            }
            Some("session_info_changed") => {
                if let Some(name) = string(record, "name").filter(|name| !name.trim().is_empty()) {
                    events.push(SessionEvent::Title(name.into()));
                }
            }
            Some("thinking_level_changed") => {
                if let Some(level) = string(record, "level") {
                    self.level = level.into();
                    events.push(SessionEvent::Options(self.options()));
                }
            }
            Some("extension_ui_request") => self.ask(record, events),
            Some("extension_error") => {
                let error = string(record, "error").unwrap_or("An extension of Pi failed");
                let detail = string(record, "extensionPath").map(|path| json!(path));
                self.note(None, NoticeLevel::Warning, error, detail, events);
            }
            Some(
                "agent_end"
                | "turn_start"
                | "turn_end"
                | "queue_update"
                | "entry_appended"
                | "auto_retry_end"
                | "bash_execution_update"
                | "summarization_retry_scheduled"
                | "summarization_retry_attempt_start"
                | "summarization_retry_finished",
            ) => {}
            kind => arco_agent_api::drift::report("pi", "event", kind),
        }
    }

    fn compaction_id(&self) -> String {
        format!("compact:{}", self.turn_id().unwrap_or_default())
    }

    fn compaction_end(&mut self, record: &Value, events: &mut Vec<SessionEvent>) {
        let id = Some(self.compaction_id());
        let result = &record["result"];
        if result.is_object() {
            let detail = json!({
                "tokensBefore": result["tokensBefore"],
                "tokensAfter": result["estimatedTokensAfter"],
            });
            self.note(
                id,
                NoticeLevel::Info,
                items::COMPACTED,
                Some(detail),
                events,
            );
            if let Some(last) = &mut self.usage.last_turn {
                last.context_used = result["estimatedTokensAfter"].as_u64();
                events.push(SessionEvent::Usage(self.usage.clone()));
            }
            return;
        }
        let text = match string(record, "errorMessage") {
            Some(error) => format!("Pi could not compact the conversation: {error}"),
            None => "Compacting was stopped".into(),
        };
        self.note(id, NoticeLevel::Warning, text, None, events);
    }

    fn message_start(&mut self, message: &Value, events: &mut Vec<SessionEvent>) {
        match string(message, "role") {
            Some("assistant") => {
                self.finish_reply(None, events);
                self.reply = Some(Reply::new(items::stamp(message)));
            }
            Some("user") => {
                let native_id = items::user_id(message);
                if let Some(item_id) = self.sent.pop_front() {
                    events.push(SessionEvent::UserMessageAlias { item_id, native_id });
                    return;
                }
                // An extension can write to the agent in the user's place.
                let content = items::content(&message["content"]);
                if !content.is_empty() {
                    let turn_id = self.turn_id();
                    events.push(SessionEvent::Item(ItemDraft {
                        id: native_id,
                        ts: Some(items::stamp(message)),
                        turn_id,
                        kind: ItemKind::UserMessage { content },
                    }));
                }
            }
            Some("custom") if message["display"] == true => {
                let text = items::text_of(&message["content"]);
                self.note(None, NoticeLevel::Info, text, None, events);
            }
            _ => {}
        }
    }

    fn message_update(&mut self, record: &Value, events: &mut Vec<SessionEvent>) {
        let update = &record["assistantMessageEvent"];
        let turn = self.turn_id();
        let Some(reply) = &mut self.reply else {
            return;
        };
        let index = number(update, "contentIndex");
        let id = items::part_id(reply.stamp, index);
        let kind = string(update, "type").unwrap_or_default();
        match kind {
            "text_delta" | "thinking_delta" => {
                let delta = string(update, "delta").unwrap_or_default();
                if delta.is_empty() {
                    return;
                }
                reply.first.get_or_insert_with(Instant::now);
                if let Some(part) = reply.parts.get_mut(&index) {
                    part.text.push_str(delta);
                    let delta = delta.to_owned();
                    events.push(SessionEvent::TextDelta { item_id: id, delta });
                } else if !delta.trim().is_empty() {
                    // White space alone would show as an empty paragraph.
                    let part = Part {
                        text: delta.into(),
                        thought: kind == "thinking_delta",
                        done: false,
                    };
                    events.push(part.item(id, reply.stamp, turn));
                    reply.parts.insert(index, part);
                }
            }
            "text_end" | "thinking_end" => {
                let text = string(update, "content").unwrap_or_default();
                if !text.trim().is_empty() {
                    let part = Part {
                        text: text.into(),
                        thought: kind == "thinking_end",
                        done: true,
                    };
                    events.push(part.item(id, reply.stamp, turn));
                    reply.parts.insert(index, part);
                }
            }
            "toolcall_start" | "toolcall_end" => {
                reply.first.get_or_insert_with(Instant::now);
                let call = &update["toolCall"];
                let (id, name, input) = if kind == "toolcall_end" {
                    let input = Some(&call["arguments"]);
                    (string(call, "id"), string(call, "name"), input)
                } else {
                    (string(update, "id"), string(update, "toolName"), None)
                };
                let (stamp, status) = (reply.stamp, ToolStatus::Pending);
                if let (Some(id), Some(name)) = (id, name) {
                    let item = self
                        .calls
                        .open(id, name, input, stamp, turn.as_deref(), status);
                    events.push(SessionEvent::Item(item));
                }
            }
            _ => {}
        }
    }

    fn message_end(&mut self, message: &Value, events: &mut Vec<SessionEvent>) {
        if message["role"] != "assistant" {
            return;
        }
        self.finish_reply(Some(message), events);
        let usage = items::token_usage(&message["usage"]);
        let context_used = items::context_used(&message["usage"]);
        let window = self.model.as_ref().and_then(|model| model.context);
        let total = self.usage.total.get_or_insert_with(TokenUsage::default);
        items::add_usage(total, &usage);
        let Some(turn) = &mut self.turn else {
            events.push(SessionEvent::Usage(self.usage.clone()));
            return;
        };
        items::add_usage(&mut turn.usage, &usage);
        turn.usage.context_used = context_used.or(turn.usage.context_used);
        turn.usage.context_window = window;
        self.usage.last_turn = Some(turn.usage.clone());
        turn.stop = match string(message, "stopReason") {
            Some("length") => Some(StopReason::MaxTokens),
            Some("error") => Some(StopReason::Error),
            Some("aborted") => Some(StopReason::Cancelled),
            _ => None,
        };
        // A retry that answers clears the error before it.
        turn.error = string(message, "errorMessage")
            .filter(|_| message["stopReason"] == "error")
            .map(str::to_owned);
        events.push(SessionEvent::Usage(self.usage.clone()));
    }

    /// Closes what the reply still has open: with the finished message, or as it stands.
    fn finish_reply(&mut self, message: Option<&Value>, events: &mut Vec<SessionEvent>) {
        let Some(reply) = self
            .reply
            .take()
            .or_else(|| message.map(|message| Reply::new(items::stamp(message))))
        else {
            return;
        };
        let turn = self.turn_id();
        let Some(message) = message else {
            // The reply broke off. Its text stays, and no longer counts as being written.
            let mut left: Vec<_> = reply.parts.into_iter().filter(|(_, p)| !p.done).collect();
            left.sort_unstable_by_key(|(index, _)| *index);
            for (index, mut part) in left {
                part.done = true;
                let id = items::part_id(reply.stamp, index);
                events.push(part.item(id, reply.stamp, turn.clone()));
            }
            return;
        };
        if let Some(first) = reply.first {
            let tokens = message["usage"]["output"].as_u64().unwrap_or_default();
            let basis = OutputSpeedBasis::TurnAverage;
            let speed = output_speed::sample_delta(0, tokens, first, Instant::now(), basis);
            self.usage.output_speed = speed;
        }
        for item in items::reply(message, turn.as_deref(), &mut self.calls) {
            // Parts that ended before are on screen in their final form.
            let index = item.id.rsplit(':').next().and_then(|n| n.parse().ok());
            let part = index.and_then(|index: usize| reply.parts.get(&index));
            let done = part.is_some_and(|part| part.done);
            if !done || matches!(item.kind, ItemKind::ToolCall(_)) {
                events.push(SessionEvent::Item(item));
            }
        }
    }

    fn end_turn(&mut self, aborted: bool, events: &mut Vec<SessionEvent>) {
        let Some(turn) = self.turn.take() else {
            return;
        };
        for call in self.calls.abandon() {
            events.push(SessionEvent::Item(call));
        }
        self.dismiss_all(events);
        let reason = if turn.interrupted || aborted {
            StopReason::Cancelled
        } else if turn.error.is_some() {
            StopReason::Error
        } else {
            turn.stop.unwrap_or(StopReason::EndTurn)
        };
        let mut signed_out = false;
        if reason == StopReason::Error {
            let error = turn
                .error
                .unwrap_or_else(|| "Pi stopped with an error".into());
            signed_out = rpc::needs_sign_in(&error);
            let id = format!("error:{}", turn.id);
            let level = NoticeLevel::Error;
            let item = items::notice(id, None, Some(&turn.id), level, error, None);
            events.push(SessionEvent::Item(item));
        }
        let took = u64::try_from(turn.started.elapsed().as_millis()).ok();
        let usage = (turn.usage != TokenUsage::default()).then_some(turn.usage);
        let end = ItemDraft::turn_end(&turn.id, reason, None, took, usage);
        let end_item_id = end.id.clone();
        events.push(SessionEvent::Item(end));
        events.push(SessionEvent::TurnConfirmed { end_item_id });
        events.push(SessionEvent::Status(if reason == StopReason::Error {
            ThreadStatus::Error
        } else {
            self.status()
        }));
        if signed_out {
            events.push(SessionEvent::AuthRequired);
        }
    }

    fn dismiss_all(&mut self, events: &mut Vec<SessionEvent>) {
        for (_, dialog) in self.dialogs.drain() {
            events.push(dialog.resolved(RequestResolution::Cancelled));
        }
    }

    /// A question or message of an extension.
    fn ask(&mut self, record: &Value, events: &mut Vec<SessionEvent>) {
        let (Some(id), Some(method)) = (string(record, "id"), string(record, "method")) else {
            return;
        };
        let title = string(record, "title").unwrap_or("Pi");
        let question = |choices: Vec<QuestionChoice>, free: bool| RequestBody::Questions {
            questions: vec![Question {
                id: "value".into(),
                header: None,
                text: title.into(),
                choices,
                multi_select: false,
                allow_free_text: free,
                optional: false,
            }],
        };
        let body = match method {
            "select" => {
                let listed = record["options"].as_array().into_iter().flatten();
                let choices = listed
                    .filter_map(Value::as_str)
                    .map(|label| QuestionChoice {
                        label: label.into(),
                        description: None,
                    });
                question(choices.collect(), false)
            }
            "confirm" => RequestBody::Permission {
                options: [
                    ("yes", "Yes", PermissionOptionKind::AllowOnce),
                    ("no", "No", PermissionOptionKind::RejectOnce),
                ]
                .map(|(id, label, kind)| PermissionOption {
                    id: id.into(),
                    label: label.into(),
                    kind,
                })
                .into(),
            },
            "input" | "editor" => question(Vec::new(), true),
            "notify" => {
                let level = match string(record, "notifyType") {
                    Some("warning") => NoticeLevel::Warning,
                    Some("error") => NoticeLevel::Error,
                    _ => NoticeLevel::Info,
                };
                let text = string(record, "message").unwrap_or_default();
                self.note(None, level, text, None, events);
                return;
            }
            // Status lines, widgets and titles belong to Pi's own terminal.
            _ => return,
        };
        let detail = ["message", "prefill", "placeholder"]
            .into_iter()
            .find_map(|key| string(record, key))
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned);
        let request = InteractionRequest {
            request_id: id.into(),
            call_id: None,
            title: title.into(),
            detail,
            body,
            resolution: None,
        };
        let draft = ItemDraft {
            id: format!("request:{id}"),
            ts: None,
            turn_id: self.turn_id(),
            kind: ItemKind::Request(request),
        };
        events.push(SessionEvent::Item(draft.clone()));
        let method = method.to_owned();
        self.dialogs.insert(id.into(), Dialog { draft, method });
        events.push(SessionEvent::Status(self.status()));
    }
}

impl Dialog {
    fn answer(&self, resolution: &RequestResolution) -> Result<Value> {
        Ok(match resolution {
            RequestResolution::Cancelled => json!({"cancelled":true}),
            RequestResolution::Selected { option_id } if self.method == "confirm" => {
                json!({"confirmed": option_id == "yes"})
            }
            RequestResolution::Answered { answers } if self.method != "confirm" => {
                let value = answers.get("value").and_then(|values| values.first());
                let value = value.ok_or_else(|| bad_request("The answer for Pi is empty"))?;
                json!({"value":value})
            }
            _ => return Err(bad_request("This answer does not fit Pi's question")),
        })
    }
}

#[async_trait]
impl Session for PiSession {
    fn native_id(&self) -> &str {
        &self.id
    }

    fn initial_options(&self) -> Option<AgentOptions> {
        Some(self.agent_options())
    }

    fn current_options(&self) -> Option<Vec<ConfigOption>> {
        Some(self.state.lock().unwrap().options())
    }

    fn has_active_turn(&self) -> bool {
        self.state.lock().unwrap().turn.is_some()
    }

    fn steerable_turn(&self) -> Option<String> {
        let state = self.state.lock().unwrap();
        let turn = state.turn.as_ref()?;
        (state.closed.is_none() && state.dialogs.is_empty() && turn.running && !turn.interrupted)
            .then(|| turn.id.clone())
    }

    async fn steer(&self, turn: &str, content: Vec<ContentBlock>) -> Result<()> {
        self.deliver(content, Some(turn)).await
    }

    async fn send(&self, content: Vec<ContentBlock>) -> Result<()> {
        self.deliver(content, None).await
    }

    async fn interrupt(&self) -> Result<()> {
        if let Some(turn) = &mut self.state.lock().unwrap().turn {
            turn.interrupted = true;
        }
        // Pi would go on with the messages that wait in its queue.
        let _ = self.rpc.call(json!({"type":"clear_queue"}), SETTING).await;
        let stopped = self.rpc.call(json!({"type":"abort"}), SETTING).await;
        if stopped.is_err()
            && let Some(turn) = &mut self.state.lock().unwrap().turn
        {
            turn.interrupted = false;
        }
        stopped.map(drop)
    }

    async fn set_option(&self, option_id: &str, value: &str) -> Result<Vec<ConfigOption>> {
        let _writes = self.writes.lock().await;
        self.choose(option_id, value).await?;
        let state = self.state.lock().unwrap();
        let options = state.options();
        if let Some(model) = state.model.as_ref().filter(|_| option_id == options::MODEL) {
            self.emit(SessionEvent::Model(Some(model.id.clone())));
        }
        self.emit(SessionEvent::Options(options.clone()));
        Ok(options)
    }

    async fn respond(&self, request_id: &str, resolution: RequestResolution) -> Result<()> {
        let (dialog, answer) = {
            let mut state = self.state.lock().unwrap();
            let gone =
                || AgentError::new(ErrorCode::NotFound, "Pi no longer waits for this answer");
            let answer = state.dialogs.get(request_id).ok_or_else(gone)?;
            let answer = answer.answer(&resolution)?;
            (state.dialogs.remove(request_id).ok_or_else(gone)?, answer)
        };
        let sent = self.rpc.answer(request_id, answer).await;
        let mut state = self.state.lock().unwrap();
        if sent.is_ok() {
            self.emit(dialog.resolved(resolution));
        } else if state.closed.is_none() {
            state.dialogs.insert(request_id.into(), dialog);
        }
        self.emit(SessionEvent::Status(state.status()));
        sent
    }

    async fn detach(&self) {
        let _ = self.rpc.process.stop().await;
    }

    fn wire_log(&self) -> Arc<WireLog> {
        self.rpc.process.wire_log()
    }

    fn runtime_pid(&self) -> Option<u32> {
        Some(self.rpc.process.id())
    }

    fn child_launches(&self) -> Vec<(String, i64)> {
        self.rpc.process.child_launches()
    }

    fn exit_background_count(&self) -> Option<usize> {
        self.rpc.process.exit_background_count(false)
    }

    fn background_processes(&self) -> usize {
        self.rpc.process.background_processes()
    }
}
