use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
    time::Instant,
};

use arco_agent_api::{
    AgentError, EventSink, ItemDraft, Result, Session, SessionEvent, WireLog, async_trait,
    jsonrpc::Id, output_speed,
};
use arco_proto::{
    ConfigOption, ContentBlock, ItemKind, RateLimit, RequestResolution, ThreadStatus, ThreadUsage,
    ToolContent, rpc::ErrorCode,
};
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;

use crate::{
    App, bad_request,
    catalog::{Catalog, approval_value},
    interaction::{self, Pending},
    mapping::{self, array, string},
    transport_error, unavailable,
};

#[path = "recovery.rs"]
mod recovery;

pub(crate) struct Live {
    app: Arc<App>,
    id: String,
    sink: EventSink,
    catalog: Catalog,
    state: Mutex<State>,
    operations: AsyncMutex<()>,
    responses: AsyncMutex<()>,
    log: Arc<WireLog>,
}

#[derive(Default)]
struct State {
    closed: bool,
    active: Option<String>,
    recovery: recovery::Recovery,
    failed: bool,
    reported_error: Option<String>,
    last_completed: Option<String>,
    closed_turns: HashSet<String>,
    revision: u64,
    settings_revision: u64,
    counter: u64,
    usage: ThreadUsage,
    usage_turn: Option<String>,
    output_timing: Option<TurnTiming>,
    cancelling: bool,
    selected: BTreeMap<String, String>,
    items: HashMap<String, ItemDraft>,
    reasoning: HashMap<String, BTreeMap<(bool, u64), String>>,
    pending: HashMap<String, Pending>,
    pending_users: VecDeque<String>,
    user_aliases: HashMap<String, String>,
}

struct TurnTiming {
    id: Option<String>,
    started_at: Instant,
    baseline: Option<u64>,
    latest: Option<u64>,
    // Without a pre-turn baseline, only the interval between two reports is known.
    first_report: Option<(u64, Instant)>,
    window: Option<arco_proto::OutputSpeed>,
    ended_at: Option<Instant>,
    valid: bool,
}
impl TurnTiming {
    fn observe(&mut self, total: u64, now: Instant) {
        let previous = self.latest.or(self.baseline);
        if previous.is_some_and(|count| total < count) {
            self.valid = false;
        }
        self.latest = Some(total);
        if !self.valid || self.ended_at.is_some() || previous == Some(total) {
            return;
        }
        let (start, at) = self
            .baseline
            .map(|count| (count, self.started_at))
            .unwrap_or_else(|| *self.first_report.get_or_insert((total, now)));
        self.window = output_speed::sample_delta(
            start,
            total,
            at,
            now,
            arco_proto::OutputSpeedBasis::CounterWindow,
        );
    }

    fn sample(&self) -> Option<arco_proto::OutputSpeed> {
        if !self.valid {
            return None;
        }
        if self.ended_at.is_none() || self.baseline.is_none() {
            return self.window;
        }
        output_speed::sample_delta(
            self.baseline?,
            self.latest?,
            self.started_at,
            self.ended_at?,
            arco_proto::OutputSpeedBasis::TurnAverage,
        )
    }
}
impl State {
    fn begin_output(&mut self, now: Instant, fresh_thread: bool) {
        self.failed = false;
        self.reported_error = None;
        self.recovery.progress(now);
        self.usage.output_speed = None;
        self.output_timing = Some(TurnTiming {
            id: None,
            started_at: now,
            // Only thread/start establishes zero. Resumed and forked threads may
            // have prior output even if no counters have arrived in this session.
            baseline: self
                .usage
                .total
                .as_ref()
                .and_then(|usage| usage.output)
                .or(fresh_thread.then_some(0)),
            first_report: None,
            window: None,
            latest: None,
            ended_at: None,
            valid: true,
        });
    }
    fn time_output(&mut self, method: &str, params: &Value, now: Instant) -> bool {
        match method {
            "turn/started" => {
                let Some(id) = params["turn"]["id"].as_str() else {
                    return true;
                };
                if self.closed_turns.contains(id) || self.last_completed.as_deref() == Some(id) {
                    return false;
                }
                if self.output_timing.as_ref().is_none_or(|timing| {
                    timing.id.as_deref().is_some_and(|previous| previous != id)
                }) {
                    self.begin_output(now, false);
                }
                if let Some(timing) = &mut self.output_timing {
                    timing.id = Some(id.into());
                }
            }
            "thread/tokenUsage/updated" => {
                let turn = params["turnId"].as_str();
                if let Some(timing) = &mut self.output_timing {
                    if turn.is_none() || turn != timing.id.as_deref() {
                        timing.valid = false;
                        self.usage.output_speed = None;
                        return false;
                    }
                    if let Some(total) = params["tokenUsage"]["total"]["outputTokens"].as_u64() {
                        timing.observe(total, now);
                    } else {
                        timing.valid = false;
                    }
                    self.usage.output_speed = timing.sample();
                }
                let usage = &params["tokenUsage"];
                let window = usage["modelContextWindow"].as_u64();
                self.usage.last_turn = mapping::tokens(&usage["last"], window);
                self.usage.total = mapping::tokens(&usage["total"], window);
                self.usage_turn = turn.map(str::to_owned);
            }
            "turn/completed" => {
                let Some(id) = params["turn"]["id"].as_str() else {
                    return true;
                };
                if !self.closed_turns.insert(id.into()) {
                    return false;
                }
                let Some(timing) = &mut self.output_timing else {
                    return true;
                };
                if timing.id.as_deref() != Some(id) {
                    return true;
                }
                timing.ended_at.get_or_insert(now);
                if self.cancelling || params["turn"]["status"] != "completed" {
                    timing.valid = false;
                }
                self.usage.output_speed = timing.sample();
            }
            _ => {}
        }
        true
    }
}

impl Live {
    pub(crate) fn register(
        app: Arc<App>,
        id: String,
        sink: EventSink,
        catalog: Catalog,
    ) -> Result<Arc<Self>> {
        let live = Arc::new(Self {
            app: Arc::clone(&app),
            id: id.clone(),
            sink,
            catalog,
            state: Mutex::default(),
            operations: AsyncMutex::default(),
            responses: AsyncMutex::default(),
            log: app.peer.wire_log().session(&id),
        });
        {
            let mut state = app.state.lock().unwrap();
            if state.closed {
                return Err(unavailable("Codex app-server is closed"));
            }
            if state
                .threads
                .get(&id)
                .and_then(std::sync::Weak::upgrade)
                .is_some()
            {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Codex thread is already attached",
                ));
            }
            state.threads.insert(id, Arc::downgrade(&live));
            if !state.limits.is_empty() {
                live.limits(&mapping::rate_limits(&state.limits));
            }
        }
        let app = Arc::downgrade(&app);
        tokio::spawn(async move {
            if let Some(app) = app.upgrade() {
                let _ = app.refresh_limits().await;
            }
        });
        Ok(live)
    }

    pub(crate) fn hydrate(
        &self,
        response: &Value,
        revision: u64,
        options: &BTreeMap<String, String>,
    ) {
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return;
        }
        let thread = &response["thread"];
        state.selected.clone_from(options);
        for (id, value) in [
            ("model", &response["model"]),
            ("effort", &response["reasoningEffort"]),
            ("serviceTier", &response["serviceTier"]),
            ("mode", &response["collaborationMode"]["mode"]),
        ] {
            if let Some(value) = value.as_str().filter(|_| !options.contains_key(id)) {
                state.selected.insert(id.into(), value.into());
            }
        }
        update_access(&mut state.selected, response, "sandbox");
        if state.revision == revision {
            let turns = response["initialTurnsPage"]["data"]
                .as_array()
                .map_or_else(|| array(&thread["turns"]), Vec::as_slice);
            state.active = turns
                .iter()
                .rev()
                .find(|turn| turn["status"] == "inProgress")
                .and_then(|turn| string(turn, "id"));
            if state.active.is_some() {
                state.recovery.progress(Instant::now());
            }
            self.emit(SessionEvent::Status(status(&state, &thread["status"])));
        }
        if let Some(title) = string(thread, "name").filter(|title| !title.is_empty()) {
            self.emit(SessionEvent::Title(title));
        }
        self.emit(SessionEvent::Model(state.selected.get("model").cloned()));
        self.emit(SessionEvent::Options(self.catalog.options(&state.selected)));
    }

    pub(crate) async fn start_turn(
        &self,
        content: Vec<ContentBlock>,
        input: Value,
        extra: Value,
        mode: Option<&str>,
        fresh_thread: bool,
    ) -> Result<()> {
        arco_agent_api::claim_prompt(self)?;
        let (collaboration, mut local_user) = {
            let mut state = self.state.lock().unwrap();
            check_open(&state)?;
            let collaboration = mode
                .map(|mode| self.catalog.collaboration(mode, &state.selected))
                .transpose()?;
            state.begin_output(Instant::now(), fresh_thread);
            self.emit(SessionEvent::Usage(state.usage.clone()));
            state.cancelling = false;
            let user = Self::reserve_local_user(&mut state, content, None)?;
            self.emit(SessionEvent::Item(user.clone()));
            (collaboration, user)
        };
        let mut params = extra;
        params["threadId"] = json!(self.id);
        params["input"] = input;
        if let Some(collaboration) = collaboration {
            params["collaborationMode"] = collaboration;
        }
        let live = self.app.live(&self.id).map(|live| Arc::downgrade(&live));
        let local_user_id = local_user.id.clone();
        self.app.peer.begin_user_work();
        arco_agent_api::writing_prompt(None);
        let response = self
            .app
            .call_ordered("turn/start", params, move |reply| {
                if let (Ok(reply), Some(live)) = (reply, live.and_then(|live| live.upgrade())) {
                    let turn = &reply["turn"];
                    let mut state = live.state.lock().unwrap();
                    if let Some(id) = string(turn, "id") {
                        if !state.closed && state.pending_users.contains(&local_user.id) {
                            local_user.turn_id = Some(id.clone());
                            live.emit(SessionEvent::Item(local_user));
                        }
                        if !state.closed
                            && state.active.is_none()
                            && state.last_completed.as_deref() != Some(&id)
                            && turn["status"] == "inProgress"
                        {
                            // Some servers acknowledge the turn before sending turn/started.
                            if let Some(timing) = &mut state.output_timing
                                && timing.id.is_none()
                            {
                                timing.id = Some(id.clone());
                            }
                            state.recovery.progress(Instant::now());
                            state.active = Some(id);
                            live.emit(SessionEvent::Status(status(&state, &Value::Null)));
                        }
                    }
                }
            })
            .await;
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                {
                    let mut state = self.state.lock().unwrap();
                    if let Some(timing) = &mut state.output_timing {
                        timing.valid = false;
                    }
                    state.usage.output_speed = None;
                    self.emit(SessionEvent::Usage(state.usage.clone()));
                }
                self.state
                    .lock()
                    .unwrap()
                    .pending_users
                    .retain(|id| *id != local_user_id);
                return Err(error);
            }
        };
        let confirmed_turn = string(&response["turn"], "id")
            .ok_or_else(|| unavailable("Codex returned a turn without an id"))?;
        arco_agent_api::writing_prompt(Some(&confirmed_turn));
        let _ = arco_agent_api::SUBMISSION_REPLY.try_with(|sink| {
            let _ = sink.send(arco_agent_api::SubmissionReply::Received);
        });
        Ok(())
    }

    fn reserve_local_user(
        state: &mut State,
        content: Vec<ContentBlock>,
        turn: Option<&str>,
    ) -> Result<ItemDraft> {
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce)
            .map_err(|error| AgentError::new(ErrorCode::Internal, error.to_string()))?;
        let id = format!("local-user:{:032x}", u128::from_le_bytes(nonce));
        let user = draft(&id, turn, ItemKind::UserMessage { content });
        state.pending_users.push_back(id);
        Ok(user)
    }

    fn emit(&self, event: SessionEvent) {
        let _ = self.sink.send(event);
    }

    pub(crate) fn limits(&self, limits: &[RateLimit]) {
        let mut state = self.state.lock().unwrap();
        if !state.closed && state.usage.rate_limits != limits {
            state.usage.rate_limits = limits.to_vec();
            self.emit(SessionEvent::Usage(state.usage.clone()));
        }
    }

    pub(crate) fn close(&self, error: Option<String>) {
        let mut state = self.state.lock().unwrap();
        if !state.closed {
            state.closed = true;
            state.output_timing = None;
            state.usage.output_speed = None;
            self.emit(SessionEvent::Usage(state.usage.clone()));
            state.active = None;
            for (_, pending) in state.pending.drain() {
                self.emit(SessionEvent::Item(
                    pending.resolved(RequestResolution::Cancelled),
                ));
            }
            state.items.clear();
            state.reasoning.clear();
            self.emit(SessionEvent::Closed { error });
        }
    }

    pub(crate) fn request(&self, id: Id, method: &str, params: &Value) -> bool {
        let Some(mut pending) = Pending::new(id, method, params) else {
            return false;
        };
        let mut state = self.state.lock().unwrap();
        if state.closed || self.sink.is_closed() {
            return false;
        }
        if method == "item/commandExecution/requestApproval"
            && params["command"].is_null()
            && let ItemKind::Request(request) = &mut pending.item.kind
        {
            let item = request
                .call_id
                .as_deref()
                .and_then(|id| state.items.get(id));
            if let Some(ItemDraft {
                kind: ItemKind::ToolCall(tool),
                ..
            }) = item
                && let Some(ToolContent::Terminal {
                    command: Some(command),
                    ..
                }) = tool.content.first()
            {
                request.detail = Some(match request.detail.take() {
                    Some(reason) => format!("{reason}\n\n{command}"),
                    None => command.clone(),
                });
            }
        }
        state.recovery.progress(Instant::now());
        self.emit(SessionEvent::Item(pending.item.clone()));
        state.pending.insert(interaction::key(&pending.id), pending);
        self.emit(SessionEvent::Status(ThreadStatus::AwaitingInput));
        true
    }

    pub(crate) fn notification(&self, method: &str, params: &Value) {
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return;
        }
        let now = Instant::now();
        let turn = params["turnId"].as_str();
        if method == "turn/completed" {
            let end = &params["turn"];
            if let Some(active) = &state.active
                && end["id"].as_str().is_some_and(|id| id != active)
            {
                // Never publish an old end into the live timeline, even transiently:
                // the core drains queued prompts as soon as it receives a TurnEnd.
                if let Some(id) = end["id"].as_str() {
                    state.closed_turns.insert(id.to_owned());
                }
                return;
            }
            if end["id"].as_str().is_none()
                || !matches!(
                    end["status"].as_str(),
                    Some("completed" | "interrupted" | "failed")
                )
            {
                state.recovery.suspect();
                return;
            }
        }
        if !state.time_output(method, params, now) {
            self.emit(SessionEvent::Usage(state.usage.clone()));
            return;
        }
        if method.starts_with("item/") || method == "turn/plan/updated" {
            if turn.is_some_and(|id| {
                state.active.as_deref() != Some(id) && state.closed_turns.contains(id)
            }) {
                return;
            }
            if turn.is_none() || turn == state.active.as_deref() {
                state.recovery.progress(now);
            }
        }
        match method {
            "turn/started" => {
                let Some(id) = string(&params["turn"], "id") else {
                    return;
                };
                state.recovery.progress(now);
                state.failed = false;
                self.emit(SessionEvent::Usage(state.usage.clone()));
                state.revision += 1;
                state.active = Some(id);
                self.emit(SessionEvent::Status(status(&state, &Value::Null)));
            }
            "turn/completed" => self.finish_turn(&mut state, &params["turn"]),
            "thread/status/changed" => {
                let native = &params["status"];
                if state.active.is_some()
                    && matches!(native["type"].as_str(), Some("idle" | "systemError"))
                {
                    // An idle signal can race a new turn or precede its final items.
                    state.recovery.suspect();
                    return;
                }
                self.emit(SessionEvent::Status(status(&state, native)));
            }
            "error" => {
                if turn.is_some() && state.active.as_deref() != turn {
                    return;
                }
                if params["willRetry"] == true {
                    state.recovery.progress(now);
                    self.turn_notice(
                        &mut state,
                        turn,
                        arco_proto::NoticeLevel::Info,
                        "Codex is retrying the request.",
                    );
                } else {
                    state.recovery.suspect();
                    let text = params["error"]["message"].as_str().unwrap_or("Codex error");
                    self.turn_error(&mut state, turn, text);
                }
            }
            "thread/settings/updated" => {
                let settings = &params["threadSettings"];
                state.settings_revision += 1;
                for (id, value) in [
                    ("model", &settings["model"]),
                    ("effort", &settings["effort"]),
                    ("serviceTier", &settings["serviceTier"]),
                    ("mode", &settings["collaborationMode"]["mode"]),
                ] {
                    if let Some(value) = value.as_str() {
                        state.selected.insert(id.into(), value.into());
                    } else if id != "model" && id != "mode" && settings.get(id).is_some() {
                        state.selected.remove(id);
                    }
                }
                update_access(&mut state.selected, settings, "sandboxPolicy");
                self.emit(SessionEvent::Model(state.selected.get("model").cloned()));
                self.emit(SessionEvent::Options(self.catalog.options(&state.selected)));
            }
            "thread/name/updated" => {
                if let Some(name) = string(params, "threadName") {
                    self.emit(SessionEvent::Title(name));
                }
            }
            "thread/tokenUsage/updated" => {
                self.emit(SessionEvent::Usage(state.usage.clone()));
            }
            "item/started" | "item/completed" => {
                self.item_update(&mut state, &params["item"], turn, method == "item/started")
            }
            "item/agentMessage/delta" => self.message_delta(&mut state, params, turn),
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                self.reasoning_delta(
                    &mut state,
                    params,
                    turn,
                    method == "item/reasoning/textDelta",
                );
            }
            "item/commandExecution/outputDelta"
            | "item/fileChange/outputDelta"
            | "item/mcpToolCall/progress" => self.tool_delta(&mut state, params),
            "item/fileChange/patchUpdated" => {
                if let Some(item) = state
                    .items
                    .get_mut(params["itemId"].as_str().unwrap_or_default())
                    && let ItemKind::ToolCall(tool) = &mut item.kind
                {
                    tool.locations = mapping::locations(&params["changes"]);
                    tool.content = mapping::diffs(&params["changes"]);
                    self.emit(SessionEvent::Item(item.clone()));
                }
            }
            "item/plan/delta" => {
                let Some(id) = params["itemId"].as_str() else {
                    return;
                };
                let Some(delta) = params["delta"].as_str() else {
                    return;
                };
                let item = state.items.entry(id.into()).or_insert_with(|| {
                    draft(
                        id,
                        turn,
                        ItemKind::Plan {
                            entries: Vec::new(),
                        },
                    )
                });
                if let ItemKind::Plan { entries } = &mut item.kind {
                    if let Some(entry) = entries.first_mut() {
                        entry.content.push_str(delta);
                    } else {
                        *entries = mapping::plan_text(delta);
                    }
                    self.emit(SessionEvent::Item(item.clone()));
                }
            }
            "turn/plan/updated" => {
                if let Some(turn) = turn {
                    self.emit(SessionEvent::Item(draft(
                        &format!("{turn}:plan"),
                        Some(turn),
                        ItemKind::Plan {
                            entries: mapping::plan_steps(&params["plan"]),
                        },
                    )));
                }
            }
            "serverRequest/resolved" => {
                if let Ok(id) = serde_json::from_value::<Id>(params["requestId"].clone()) {
                    let id = interaction::key(&id);
                    if state
                        .pending
                        .get(&id)
                        .is_some_and(|pending| !pending.responding)
                    {
                        let pending = state.pending.remove(&id).unwrap();
                        self.emit(SessionEvent::Item(
                            pending.resolved(RequestResolution::Cancelled),
                        ));
                        self.emit(SessionEvent::Status(status(&state, &Value::Null)));
                    }
                }
            }
            _ => {
                if let Some(kind) = mapping::notification_notice(method, params) {
                    state.counter += 1;
                    self.emit(SessionEvent::Item(draft(
                        &format!("notice:{}", state.counter),
                        turn,
                        kind,
                    )));
                }
            }
        }
    }

    fn turn_notice(
        &self,
        state: &mut State,
        turn: Option<&str>,
        level: arco_proto::NoticeLevel,
        message: &str,
    ) {
        state.counter += 1;
        self.emit(SessionEvent::Item(draft(
            &format!("notice:{}", state.counter),
            turn,
            mapping::notice(level, message, &Value::Null),
        )));
    }

    fn turn_error(&self, state: &mut State, turn: Option<&str>, message: &str) {
        if state.reported_error.as_deref() != Some(message) {
            state.reported_error = Some(message.to_owned());
            self.turn_notice(state, turn, arco_proto::NoticeLevel::Error, message);
        }
    }

    // Both push notifications and verified recovery use this ordered terminal path.
    fn finish_turn(&self, state: &mut State, turn: &Value) {
        let Some(id) = turn["id"].as_str() else {
            return;
        };
        let confirmed = state.active.as_deref() == Some(id);
        let usage = (state.usage_turn.as_deref() == Some(id))
            .then(|| state.usage.last_turn.clone())
            .flatten();
        let Some(end) = mapping::turn_end(turn, usage) else {
            return;
        };
        state.last_completed = Some(id.to_owned());
        state.failed = turn["status"] == "failed";
        if state.failed
            && let Some(message) = turn["error"]["message"].as_str()
        {
            self.turn_error(state, Some(id), message);
        }
        // A terminal turn cannot still be awaiting one of its own permission replies.
        state.pending.retain(|_, pending| {
            if pending.item.turn_id.as_deref() == Some(id)
                || (confirmed && pending.item.turn_id.is_none())
            {
                self.emit(SessionEvent::Item(
                    pending.clone().resolved(RequestResolution::Cancelled),
                ));
                false
            } else {
                true
            }
        });
        let end_item_id = end.id.clone();
        self.emit(SessionEvent::Item(end));
        if confirmed {
            self.emit(SessionEvent::TurnConfirmed { end_item_id });
        }
        self.emit(SessionEvent::Usage(state.usage.clone()));
        state.revision += 1;
        if confirmed {
            state.active = None;
            state.cancelling = false;
        }
        state
            .items
            .retain(|_, item| item.turn_id.as_deref() != Some(id));
        state.reasoning.retain(|id, _| state.items.contains_key(id));
        self.emit(SessionEvent::Status(status(state, &Value::Null)));
    }

    fn item_update(&self, state: &mut State, raw: &Value, turn: Option<&str>, started: bool) {
        let Some(mut item) = mapping::item(raw, turn, started) else {
            if !started
                && raw["type"] == "agentMessage"
                && let Some(mut item) = raw["id"].as_str().and_then(|id| state.items.remove(id))
                && let ItemKind::AgentMessage { streaming, .. } = &mut item.kind
            {
                *streaming = false;
                self.emit(SessionEvent::Item(item));
            }
            return;
        };
        if matches!(item.kind, ItemKind::UserMessage { .. }) {
            let alias = if let Some(existing) = state.user_aliases.get(&item.id).cloned() {
                Some(existing)
            } else if let Some(local) = state.pending_users.pop_front() {
                state.user_aliases.insert(item.id.clone(), local.clone());
                self.emit(SessionEvent::UserMessageAlias {
                    item_id: local.clone(),
                    native_id: item.id.clone(),
                });
                Some(local)
            } else {
                None
            };
            if let Some(alias) = alias {
                item.id = alias;
            }
        }
        if started {
            if state.items.contains_key(&item.id) {
                return;
            }
            if matches!(item.kind, ItemKind::Reasoning { .. }) {
                let mut parts = BTreeMap::new();
                for (key, full_text) in [("summary", false), ("content", true)] {
                    for (index, part) in array(&raw[key]).iter().enumerate() {
                        if let Some(text) = part.as_str() {
                            parts.insert((full_text, index as u64), text.into());
                        }
                    }
                }
                state.reasoning.insert(item.id.clone(), parts);
            }
            state.items.insert(item.id.clone(), item.clone());
        } else {
            if let Some(previous) = state.items.remove(&item.id) {
                reconcile(&mut item, previous);
            }
            state.reasoning.remove(&item.id);
        }
        self.emit(SessionEvent::Item(item));
    }

    fn message_delta(&self, state: &mut State, params: &Value, turn: Option<&str>) {
        let Some(id) = params["itemId"].as_str() else {
            return;
        };
        let Some(delta) = params["delta"].as_str().filter(|delta| !delta.is_empty()) else {
            return;
        };
        if let Some(item) = state.items.get_mut(id) {
            if let ItemKind::AgentMessage { text, .. } = &mut item.kind {
                text.push_str(delta);
                self.emit(SessionEvent::TextDelta {
                    item_id: id.into(),
                    delta: delta.into(),
                });
            }
        } else {
            let item = draft(
                id,
                turn,
                ItemKind::AgentMessage {
                    text: delta.into(),
                    streaming: true,
                },
            );
            state.items.insert(id.into(), item.clone());
            self.emit(SessionEvent::Item(item));
        }
    }

    fn reasoning_delta(
        &self,
        state: &mut State,
        params: &Value,
        turn: Option<&str>,
        full_text: bool,
    ) {
        let Some(id) = params["itemId"].as_str() else {
            return;
        };
        let Some(delta) = params["delta"].as_str() else {
            return;
        };
        let index = params[if full_text {
            "contentIndex"
        } else {
            "summaryIndex"
        }]
        .as_u64()
        .unwrap_or_default();
        let parts = state.reasoning.entry(id.into()).or_default();
        parts.entry((full_text, index)).or_default().push_str(delta);
        let reasoning = parts
            .values()
            .filter(|part| !part.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n\n");
        let item = self.text_item(state, id, turn, true);
        if let ItemKind::Reasoning { text, .. } = &mut item.kind {
            let suffix = reasoning.strip_prefix(text.as_str()).map(str::to_owned);
            *text = reasoning;
            if let Some(delta) = suffix {
                self.emit(SessionEvent::TextDelta {
                    item_id: id.into(),
                    delta,
                });
            } else {
                self.emit(SessionEvent::Item(item.clone()));
            }
        }
    }

    fn text_item<'a>(
        &self,
        state: &'a mut State,
        id: &str,
        turn: Option<&str>,
        reasoning: bool,
    ) -> &'a mut ItemDraft {
        state.items.entry(id.into()).or_insert_with(|| {
            let kind = if reasoning {
                ItemKind::Reasoning {
                    text: String::new(),
                    streaming: true,
                }
            } else {
                ItemKind::AgentMessage {
                    text: String::new(),
                    streaming: true,
                }
            };
            let item = draft(id, turn, kind);
            self.emit(SessionEvent::Item(item.clone()));
            item
        })
    }

    fn tool_delta(&self, state: &mut State, params: &Value) {
        let id = params["itemId"].as_str().unwrap_or_default();
        let Some(delta) = params["delta"]
            .as_str()
            .or_else(|| params["message"].as_str())
            .filter(|delta| !delta.is_empty())
        else {
            return;
        };
        let Some(item) = state.items.get_mut(id) else {
            return;
        };
        if let ItemKind::ToolCall(tool) = &mut item.kind {
            let (before, after) = tool.append_output(delta);
            // Older browsers see complete checkpoints with a linear total size.
            if before.checked_ilog2() != after.checked_ilog2() {
                self.emit(SessionEvent::Item(item.clone()));
            } else {
                self.emit(SessionEvent::TextDelta {
                    item_id: id.into(),
                    delta: delta.into(),
                });
            }
        }
    }
}

#[async_trait]
impl Session for Live {
    fn native_id(&self) -> &str {
        &self.id
    }

    fn current_options(&self) -> Option<Vec<ConfigOption>> {
        Some(self.catalog.options(&self.state.lock().unwrap().selected))
    }

    fn can_send_during_turn(&self, _: &[ContentBlock], awaiting_input: bool) -> bool {
        !awaiting_input && !self.state.lock().unwrap().recovery.uncertain()
    }

    async fn send(&self, content: Vec<ContentBlock>) -> Result<()> {
        arco_agent_api::preparing_prompt();
        let content = mapping::without_file_hints(content);
        let input = mapping::input(content.clone())?;
        let _operation = self.operations.lock().await;
        let active = {
            let state = self.state.lock().unwrap();
            check_open(&state)?;
            if state.recovery.uncertain() && state.active.is_some() {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Checking the current Codex turn. Wait for the result before steering.",
                ));
            }
            state.active.clone()
        };
        if let Some(turn) = active {
            if arco_agent_api::SINGLE_SUBMISSION.try_with(|_| ()).is_ok() {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Managed input requires a new Codex turn",
                ));
            }
            let local_user = {
                let mut state = self.state.lock().unwrap();
                check_open(&state)?;
                Self::reserve_local_user(&mut state, content, Some(&turn))?
            };
            let local_user_id = local_user.id.clone();
            let live = self.app.live(&self.id).map(|live| Arc::downgrade(&live));
            arco_agent_api::writing_prompt(Some(&turn));
            if let Err(error) = self
                .app
                .call_ordered(
                    "turn/steer",
                    json!({
                        "threadId": self.id, "expectedTurnId": turn, "input": input,
                    }),
                    move |reply| {
                        if let (Ok(_), Some(live)) = (reply, live.and_then(|live| live.upgrade())) {
                            let state = live.state.lock().unwrap();
                            if !state.closed && state.pending_users.contains(&local_user.id) {
                                live.emit(SessionEvent::Item(local_user));
                            }
                        }
                    },
                )
                .await
            {
                self.state
                    .lock()
                    .unwrap()
                    .pending_users
                    .retain(|id| *id != local_user_id);
                return Err(error);
            }
            Ok(())
        } else {
            self.start_turn(content, input, json!({}), None, false)
                .await
        }
    }

    async fn interrupt(&self) -> Result<()> {
        let _operation = self.operations.lock().await;
        let active = {
            let mut state = self.state.lock().unwrap();
            check_open(&state)?;
            state.cancelling = state.active.is_some();
            if let Some(timing) = &mut state.output_timing {
                timing.valid = false;
            }
            state.usage.output_speed = None;
            self.emit(SessionEvent::Usage(state.usage.clone()));
            state.active.clone()
        };
        if let Some(turn) = active
            && let Err(error) = self
                .app
                .call(
                    "turn/interrupt",
                    json!({"threadId": self.id, "turnId": turn}),
                )
                .await
        {
            self.state.lock().unwrap().cancelling = false;
            return Err(error);
        }
        Ok(())
    }

    async fn set_option(&self, option_id: &str, value: &str) -> Result<Vec<ConfigOption>> {
        let _operation = self.operations.lock().await;
        let (mut selected, revision) = {
            let state = self.state.lock().unwrap();
            check_open(&state)?;
            (state.selected.clone(), state.settings_revision)
        };
        self.catalog.validate(option_id, value, &selected)?;
        let mut params = json!({"threadId": self.id});
        match option_id {
            "mode" => params["collaborationMode"] = self.catalog.collaboration(value, &selected)?,
            "approvalPolicy" => params[option_id] = approval_value(value),
            "sandbox" => {
                selected.remove("permissions");
                params["sandboxPolicy"] = match value {
                    "read-only" => json!({"type": "readOnly", "networkAccess": false}),
                    "workspace-write" => json!({
                        "type": "workspaceWrite", "networkAccess": false, "writableRoots": [],
                        "excludeTmpdirEnvVar": false, "excludeSlashTmp": false,
                    }),
                    "danger-full-access" => json!({"type": "dangerFullAccess"}),
                    _ => return Err(bad_request("Unsupported Codex sandbox")),
                };
            }
            "permissions" => {
                selected.remove("sandbox");
                params[option_id] = json!(value);
            }
            _ => params[option_id] = json!(value),
        }
        self.app.call("thread/settings/update", params).await?;
        selected.insert(option_id.into(), value.into());
        if option_id == "model" {
            let options = self.catalog.options(&selected);
            for dependent in ["effort", "serviceTier"] {
                let supported = options.iter().any(|option| {
                    option.id == dependent
                        && option
                            .choices
                            .iter()
                            .any(|choice| choice.value == option.current_value)
                });
                if !supported {
                    selected.remove(dependent);
                }
            }
        }
        let mut state = self.state.lock().unwrap();
        check_open(&state)?;
        if state.settings_revision != revision {
            return Ok(self.catalog.options(&state.selected));
        }
        let options = self.catalog.options(&selected);
        state.selected = selected;
        if option_id == "model" {
            self.emit(SessionEvent::Model(Some(value.into())));
        }
        self.emit(SessionEvent::Options(options.clone()));
        Ok(options)
    }

    async fn respond(&self, request_id: &str, resolution: RequestResolution) -> Result<()> {
        let _response = self.responses.lock().await;
        let (id, payload) = {
            let mut state = self.state.lock().unwrap();
            check_open(&state)?;
            let pending = state.pending.get_mut(request_id).ok_or_else(|| {
                AgentError::new(ErrorCode::NotFound, "Codex request is no longer pending")
            })?;
            let payload = pending.payload(&resolution)?;
            pending.responding = true;
            (pending.id.clone(), payload)
        };
        let reply = self.app.peer.respond(id, Ok(payload)).await;
        let mut state = self.state.lock().unwrap();
        if let Err(error) = reply {
            if let Some(pending) = state.pending.get_mut(request_id) {
                pending.responding = false;
            }
            return Err(transport_error(error));
        }
        if let Some(pending) = state.pending.remove(request_id) {
            self.emit(SessionEvent::Item(pending.resolved(resolution)));
            self.emit(SessionEvent::Status(status(&state, &Value::Null)));
        }
        Ok(())
    }

    async fn detach(&self) {
        let _operation = self.operations.lock().await;
        let _response = self.responses.lock().await;
        if self.state.lock().unwrap().closed {
            return;
        }
        let _ = self
            .app
            .call("thread/unsubscribe", json!({"threadId": self.id}))
            .await;
        let mut app = self.app.state.lock().unwrap();
        if app
            .threads
            .get(&self.id)
            .is_some_and(|live| std::ptr::eq(live.as_ptr(), self))
        {
            app.threads.remove(&self.id);
        }
        self.close(None);
    }

    fn wire_log(&self) -> Arc<WireLog> {
        self.log.clone()
    }

    fn runtime_pid(&self) -> Option<u32> {
        Some(self.app.peer.runtime_pid())
    }

    fn exit_background_count(&self) -> Option<usize> {
        self.app.peer.exit_background_count()
    }

    fn background_processes(&self) -> usize {
        self.app.peer.background_processes()
    }
}

fn update_access(selected: &mut BTreeMap<String, String>, response: &Value, sandbox_key: &str) {
    if let Some(policy) = crate::catalog::choice_id(&response["approvalPolicy"]) {
        selected.insert("approvalPolicy".into(), policy);
    }
    if let Some(profile) = response.get("activePermissionProfile") {
        if let Some(id) = profile["id"].as_str() {
            selected.insert("permissions".into(), id.into());
        } else if profile.is_null() {
            selected.remove("permissions");
        }
    }
    if selected.contains_key("permissions") {
        selected.remove("sandbox");
    } else if let Some(sandbox) = response.get(sandbox_key) {
        let mode = match sandbox["type"].as_str() {
            Some("readOnly") => "read-only",
            Some("workspaceWrite") => "workspace-write",
            Some("dangerFullAccess") => "danger-full-access",
            _ => {
                selected.remove("sandbox");
                return;
            }
        };
        selected.insert("sandbox".into(), mode.into());
    }
}

fn status(state: &State, native: &Value) -> ThreadStatus {
    if !state.pending.is_empty() || !array(&native["activeFlags"]).is_empty() {
        ThreadStatus::AwaitingInput
    } else if state.failed || native["type"] == "systemError" {
        ThreadStatus::Error
    } else if state.active.is_some() || native["type"] == "active" {
        ThreadStatus::Running
    } else {
        ThreadStatus::Idle
    }
}

fn check_open(state: &State) -> Result<()> {
    if state.closed {
        Err(unavailable("Codex session is closed"))
    } else {
        Ok(())
    }
}

fn draft(id: &str, turn: Option<&str>, kind: ItemKind) -> ItemDraft {
    ItemDraft {
        id: id.into(),
        ts: None,
        turn_id: turn.map(str::to_owned),
        kind,
    }
}

fn reconcile(item: &mut ItemDraft, previous: ItemDraft) {
    item.ts = item.ts.or(previous.ts);
    item.turn_id = item.turn_id.take().or(previous.turn_id);
    match (&mut item.kind, previous.kind) {
        (ItemKind::AgentMessage { text, .. }, ItemKind::AgentMessage { text: previous, .. })
        | (ItemKind::Reasoning { text, .. }, ItemKind::Reasoning { text: previous, .. })
            if text.is_empty() =>
        {
            *text = previous;
        }
        (ItemKind::Plan { entries }, ItemKind::Plan { entries: previous })
            if entries.is_empty() =>
        {
            *entries = previous;
        }
        (ItemKind::ToolCall(tool), ItemKind::ToolCall(previous)) => {
            if let (
                Some(ToolContent::Terminal { output, .. }),
                Some(ToolContent::Terminal {
                    output: previous, ..
                }),
            ) = (tool.content.first_mut(), previous.content.first())
            {
                if output.is_empty() {
                    output.clone_from(previous);
                }
            } else {
                if tool.content.is_empty() {
                    tool.content = previous.content;
                }
                if tool.locations.is_empty() {
                    tool.locations = previous.locations;
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod output_timing_tests {
    use super::*;
    use std::time::Duration;
    fn total(s: &mut State, id: &str, tokens: u64, now: Instant) -> bool {
        s.time_output("thread/tokenUsage/updated",&json!({"turnId":id,"tokenUsage":{"last":{"outputTokens":17},"total":{"outputTokens":tokens}}}),now)
    }
    fn start(s: &mut State, id: &str, now: Instant) {
        assert!(s.time_output("turn/started", &json!({"turn":{"id":id}}), now));
    }
    fn end(s: &mut State, id: &str, status: &str, now: Instant) {
        s.time_output(
            "turn/completed",
            &json!({"turn":{"id":id,"status":status}}),
            now,
        );
    }
    #[test]
    fn fresh_thread_reports_first_turn_and_duplicate_counts_do_not_slow_it() {
        let now = Instant::now();
        let mut s = State::default();
        s.begin_output(now, true);
        start(&mut s, "a", now);
        total(&mut s, "a", 120, now + Duration::from_secs(2));
        total(&mut s, "a", 120, now + Duration::from_secs(3));
        assert_eq!(s.usage.output_speed.unwrap().per_second(), Some(60.));
        end(&mut s, "a", "completed", now + Duration::from_secs(4));
        assert_eq!(s.usage.output_speed.unwrap().per_second(), Some(30.));
    }

    #[test]
    fn resumed_thread_counts_only_observed_deltas_and_discards_cancelled_windows() {
        for status in ["completed", "failed", "interrupted"] {
            let now = Instant::now();
            let mut s = State::default();
            start(&mut s, "a", now);
            total(&mut s, "a", 10000, now + Duration::from_secs(1));
            assert!(s.usage.output_speed.is_none());
            total(&mut s, "a", 10100, now + Duration::from_secs(3));
            let window = s.usage.output_speed.unwrap();
            assert_eq!(
                window.basis,
                Some(arco_proto::OutputSpeedBasis::CounterWindow)
            );
            assert_eq!(window.per_second(), Some(50.));
            end(&mut s, "a", status, now + Duration::from_secs(5));
            total(&mut s, "a", 10110, now + Duration::from_secs(6));
            assert_eq!(
                s.usage.output_speed,
                (status == "completed").then_some(window)
            );
        }
    }

    #[test]
    fn turn_rate_pairs_total_counter_difference_with_full_turn_time() {
        let mut s = State::default();
        let now = Instant::now();
        total(&mut s, "previous", 100, now);
        s.begin_output(now, false);
        start(&mut s, "a", now + Duration::from_secs(1));
        total(&mut s, "a", 500, now + Duration::from_secs(9));
        let live = s.usage.output_speed.unwrap();
        assert_eq!(
            live.basis,
            Some(arco_proto::OutputSpeedBasis::CounterWindow)
        );
        assert_eq!((live.tokens, live.ms), (400, 9000));
        end(&mut s, "a", "completed", now + Duration::from_secs(10));
        let speed = s.usage.output_speed.unwrap();
        assert_eq!(speed.tokens, 400);
        assert_eq!(speed.per_second(), Some(40.));
        assert_eq!(speed.basis, Some(arco_proto::OutputSpeedBasis::TurnAverage));
    }
    #[test]
    fn completed_before_usage_keeps_its_original_endpoint_and_repeats_do_not_move_start() {
        let mut s = State::default();
        let now = Instant::now();
        total(&mut s, "previous", 100, now);
        s.begin_output(now, false);
        start(&mut s, "a", now);
        start(&mut s, "a", now + Duration::from_secs(5));
        end(&mut s, "a", "completed", now + Duration::from_secs(10));
        assert!(s.usage.output_speed.is_none());
        total(&mut s, "a", 500, now + Duration::from_secs(20));
        assert_eq!(s.usage.output_speed.unwrap().per_second(), Some(40.));
        end(&mut s, "a", "completed", now + Duration::from_secs(30));
        assert_eq!(s.usage.output_speed.unwrap().per_second(), Some(40.));
    }
    #[test]
    fn old_turn_receipts_cannot_pollute_a_new_baseline_or_resurrect_failed_work() {
        let mut s = State::default();
        let now = Instant::now();
        total(&mut s, "previous", 100, now);
        s.begin_output(now, false);
        start(&mut s, "a", now);
        total(&mut s, "a", 200, now + Duration::from_secs(1));
        end(&mut s, "a", "completed", now + Duration::from_secs(2));
        s.last_completed = Some("a".into());
        s.begin_output(now + Duration::from_secs(3), false);
        start(&mut s, "b", now + Duration::from_secs(3));
        assert!(!total(&mut s, "a", 220, now + Duration::from_secs(4)));
        assert_eq!(s.usage.total.as_ref().unwrap().output, Some(200));
        assert!(!s.time_output(
            "turn/started",
            &json!({"turn":{"id":"a"}}),
            now + Duration::from_secs(4)
        ));
        total(&mut s, "b", 400, now + Duration::from_secs(5));
        end(&mut s, "b", "completed", now + Duration::from_secs(6));
        assert!(s.usage.output_speed.is_none());
        s.begin_output(now + Duration::from_secs(7), false);
        start(&mut s, "c", now + Duration::from_secs(7));
        end(&mut s, "c", "failed", now + Duration::from_secs(8));
        total(&mut s, "c", 500, now + Duration::from_secs(9));
        assert!(s.usage.output_speed.is_none());
    }
    #[test]
    fn a_start_from_more_than_one_closed_turn_ago_cannot_replace_current_work() {
        let now = Instant::now();
        let mut s = State::default();
        total(&mut s, "previous", 100, now);
        for (i, id) in [(0, "a"), (1, "b")] {
            let t = now + Duration::from_secs(i * 3);
            s.begin_output(t, false);
            start(&mut s, id, t);
            total(&mut s, id, 200 + i * 100, t + Duration::from_secs(1));
            end(&mut s, id, "completed", t + Duration::from_secs(2));
            s.last_completed = Some(id.into());
        }
        let t = now + Duration::from_secs(6);
        s.begin_output(t, false);
        start(&mut s, "c", t);
        assert!(!s.time_output(
            "turn/started",
            &json!({"turn":{"id":"a"}}),
            t + Duration::from_secs(1)
        ));
        assert_eq!(s.output_timing.as_ref().unwrap().id.as_deref(), Some("c"));
        total(&mut s, "c", 400, t + Duration::from_secs(1));
        end(&mut s, "c", "completed", t + Duration::from_secs(2));
        assert_eq!(s.usage.output_speed.unwrap().per_second(), Some(50.));
    }
    #[test]
    fn unknown_baselines_counter_resets_and_cancellation_hide_the_rate() {
        let now = Instant::now();
        for case in 0..3 {
            let mut s = State::default();
            if case != 0 {
                total(&mut s, "previous", 100, now);
            }
            s.begin_output(now, false);
            start(&mut s, "a", now);
            total(
                &mut s,
                "a",
                if case == 1 { 50 } else { 200 },
                now + Duration::from_secs(1),
            );
            s.cancelling = case == 2;
            end(&mut s, "a", "completed", now + Duration::from_secs(2));
            total(&mut s, "a", 300, now + Duration::from_secs(3));
            assert!(s.usage.output_speed.is_none(), "case {case}");
        }
    }
}
