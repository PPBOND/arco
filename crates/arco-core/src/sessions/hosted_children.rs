//! Child sessions that an agent starts, reads, writes to and stops through Arco's own tools.
use super::child_access::{Caller, effort_key};
use super::child_choices::{child_options, dropped, instead, native, usual_model};
use super::child_manage::speed;
use super::child_reports::{Look, Notice, SETTLE, Stage, Turn};
use super::inbox::Words;
use super::{
    Arc, ChildTurnResult, ConfigCategory, ContentBlock, Core, Duration, ItemKind, Mutex,
    NoticeLevel, Result, Session, StopReason, Thread, ThreadStartParams, ThreadStatus,
    ThreadSummary, Timeline, internal,
};
use arco_agent_api::{ChildCall, ChildDelivery, children};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use tokio::{
    sync::{Notify, Semaphore},
    time::Instant,
};

/// How many children one parent can start at once. Waiting for a reply is not counted.
pub(super) const STARTING_CHILDREN: usize = 4;
/// A waiting call checks this often that its parent turn still wants the answer.
const PARENT_CHECK: Duration = Duration::from_secs(5);
/// Codex cuts a tool result at about 10,000 tokens, and a Chinese character can be one.
const PART_CHARS: usize = 8000;
/// Pi takes the middle out of a result of more than 20 KB.
const PART_BYTES: usize = 18_000;
/// A text of this length is more than a word on the next step. Of 2,000 such notes that Codex and
/// AGY wrote between two tools, none had more than 500 characters.
const LONGEST_NOTE: usize = 600;

pub(super) fn turned_off() -> arco_agent_api::AgentError {
    crate::bad_request("The user has turned off child sessions here")
}

/// The tool call that asked for a child. The parent's timeline shows the child on that row.
pub(crate) struct HostedCall {
    pub title: Option<String>,
    pub call_id: String,
}

/// How a call goes on after Arco did what it asks.
pub(super) enum Outcome {
    Text(String),
    /// The child answers, maybe only when its turn ends.
    Child(Arc<Thread>, Answer),
}

impl Outcome {
    pub async fn text(self, caller: &Caller) -> Result<String> {
        match self {
            Self::Text(text) => Ok(text),
            Self::Child(child, answer) => child.answer_parent(caller, answer).await,
        }
    }
}

impl Core {
    pub(crate) async fn start_requested_child(
        self: &Arc<Self>,
        caller: Caller,
        parent: ThreadSummary,
        HostedCall { title, call_id }: HostedCall,
        prompt: String,
        mut chosen: BTreeMap<String, String>,
    ) -> Result<(String, Option<String>)> {
        let fingerprint =
            crate::sha256_hex(&serde_json::to_vec(&(&title, &prompt, &chosen)).map_err(internal)?);
        // `child_manage` takes care of these.
        chosen.remove(children::REPLACES);
        let speed = chosen.remove(children::SPEED);
        let mut place = BTreeMap::new();
        place.extend(chosen.remove_entry(children::WORKTREE));
        if chosen.iter().any(|(key, value)| {
            value.trim().is_empty()
                || value.len() > 256
                || value.chars().any(char::is_control)
                || !(matches!(key.as_str(), "agent" | "model" | "effort")
                    || key == "mode" && matches!(value.as_str(), "default" | "plan"))
        }) {
            return Err(crate::bad_request("Invalid child model, effort or mode"));
        }
        let target = self.child_target(&parent, &caller, &mut chosen)?;
        self.check_agent_enabled(&target)?;
        let own = target == parent.agent_id && caller.starts_its_own();
        let plan = chosen.remove("mode").as_deref() == Some("plan");
        let (model, effort) = (chosen.remove("model"), chosen.remove("effort"));
        let named = [model.is_some(), effort.is_some()];
        let cwd = parent.cwd.as_deref();
        let session = own.then_some(caller.session.as_ref());
        let mut catalogues = if named.contains(&true) || speed.is_some() {
            self.child_catalogues(&target, session, cwd).await
        } else {
            self.cached_agent_options(&target)
        };
        let usual = self.home.read_state(|state| {
            let preferences = state.prefs.get("local").filter(|_| !own);
            usual_model(preferences.unwrap_or(&Value::Null), &target)
        });
        let choose = |catalogues: &[_]| {
            let (model, effort) = (model.clone(), effort.clone());
            native(&target, catalogues, model, effort, usual.clone())
        };
        let mut choice = choose(&catalogues);
        // What Arco knows can be from an earlier version of the agent.
        if choice.is_err()
            && let Some(now) = self.offered_now(&target, cwd).await
        {
            catalogues.insert(0, now);
            choice = choose(&catalogues);
        }
        let choice = choice?;
        let mut options = if own {
            let mode = plan.then(|| ("mode".to_owned(), "plan".to_owned()));
            let model = choice.0.map(|model| ("model".into(), model));
            let effort = choice.1.map(|effort| ("effort".into(), effort));
            mode.into_iter().chain(model).chain(effort).collect()
        } else {
            // The planning mode of most agents asks the user about each step. The task itself says
            // what the child may not change.
            let access = caller.access();
            self.home.read_state(|state| {
                let preferences = state.prefs.get("local").unwrap_or(&Value::Null);
                child_options(&target, choice, access, &catalogues, preferences)
            })?
        };
        if let Some(speed) = speed {
            options.extend(speed::native(&target, &catalogues, &options, &speed)?);
        }
        if parent.parent.is_some() || parent.native_id != caller.session.native_id() {
            return Err(crate::bad_request(
                "A child session cannot start children of its own",
            ));
        }
        // Claim the native call before submission. A reconnect must not launch a second billed turn.
        let by_default = self.child_sessions(&BTreeMap::new())?;
        let core = self.clone();
        let parent_id = parent.id.clone();
        let claimant = caller.clone();
        let call = call_id.clone();
        let requested = fingerprint.clone();
        let claim = tokio::task::spawn_blocking(move || {
            core.home.change_state(|state| {
                // One that was begun in another program has no entry yet.
                let options = state.threads.get(&parent_id).map(|own| &own.options);
                let chosen = options.and_then(|own| own.get(arco_proto::CHILD_SESSIONS_OPTION));
                if !chosen.map_or(by_default, |value| value == "enabled") {
                    return Err(turned_off());
                }
                // Validate under the same writer lock as the claim. Delayed launches from
                // an earlier turn cannot evict a newer turn's deduplication records.
                if !claimant.waits() {
                    return Err(crate::bad_request("The parent turn changed"));
                }
                let overlay = state.threads.entry(parent_id).or_default();
                let turn = claimant.turn_key();
                let (last_turn, calls) = overlay.child_calls.get_or_insert_with(Default::default);
                if last_turn != turn {
                    turn.clone_into(last_turn);
                    calls.clear();
                    overlay.child_results.clear();
                }
                if let Some((key, id)) = overlay.child_results.get(&call)
                    && *key == requested
                {
                    return Ok(Some(id.clone()));
                }
                if calls.len() >= 256 || !calls.insert(call) {
                    return Err(crate::bad_request(
                        "Child request already handled or turn limit reached",
                    ));
                }
                Ok(None)
            })
        })
        .await
        .map_err(internal)??;
        if let Some(id) = claim? {
            self.check_thread_visible(&id)?;
            return Ok((id, None));
        }
        let parent_key = parent.id.clone();
        let beside = parent.cwd.as_deref();
        let folder = self.child_folder(&caller, beside, &mut place).await?;
        let cwd = folder.as_ref().map(|folder| folder.cwd.clone());
        let cwd = cwd
            .or(parent.cwd)
            .ok_or_else(|| crate::bad_request("The parent has no project"))?;
        let params = ThreadStartParams {
            agent_id: target.clone(),
            parent_id: Some(parent.id),
            cwd,
            options,
            content: vec![ContentBlock::Text { text: prompt }],
            client_message_id: None,
            recover_only: None,
        };
        let hosted = HostedCall {
            title,
            call_id: call_id.clone(),
        };
        let hosted = Some((hosted, folder.clone()));
        let options = params.options.clone();
        let start = async {
            if own {
                let owner = Some((caller.session.as_ref(), caller.turn_key()));
                self.start_in_project(params, false, Default::default(), owner, hosted)
                    .await
            } else {
                let start = self.start_in_project(params, false, Default::default(), None, hosted);
                caller.clone().vouch(target.clone(), start).await
            }
        };
        // This tells a start that failed before the agent got the task from one that may go on.
        let trace = Arc::<arco_agent_api::SubmissionTrace>::default();
        let started = arco_agent_api::SUBMISSION_TRACE.scope(trace, start).await;
        if let (Err(error), Some(folder)) = (&started, folder) {
            folder.give_up(error).await;
        }
        let (child, _) = started.map_err(|mut error| {
            if let Some(offered) = instead(&target, &catalogues, &options) {
                error.message.push_str(&format!(". {offered}"));
            }
            error
        })?;
        if let Some(parent) = self.sessions.get(&parent_key) {
            let mut state = parent.state.lock().unwrap();
            state.family.children.insert(child.id.clone());
        }
        let mut note = self.sessions.get(&child.id).and_then(|started| {
            let runs = started.confirmed_options();
            let keys = ["model".to_owned(), effort_key(&target, &runs)];
            let keys = keys.into_iter().zip(named).filter(|(_, named)| *named);
            let chosen =
                keys.filter_map(|(key, _)| Some((key.clone(), options.get(&key)?.clone())));
            dropped(&chosen.collect(), &runs)
        });
        if plan && !own {
            let told = "It runs with the access of this conversation and not in plan mode, which would ask the user about each step. If it may change nothing, tell it so.";
            note = Some(note.map_or_else(|| told.into(), |note| [&note, told].join(" ")));
        }
        // A lost tool reply must not create a second paid turn.
        let id = child.id.clone();
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            core.home.change_state(|state| {
                if let Some(overlay) = state.threads.get_mut(&parent_key)
                    && overlay.child_calls.as_ref().is_some_and(|(active, calls)| {
                        active == caller.turn_key() && calls.contains(&call_id)
                    })
                {
                    overlay.child_results.insert(call_id, (fingerprint, id));
                }
            })
        })
        .await
        .map_err(internal)??;
        Ok((child.id, note))
    }

    /// The agent that a call means. A user who names only a model means the agent that has it.
    fn child_target(
        &self,
        parent: &ThreadSummary,
        caller: &Caller,
        chosen: &mut BTreeMap<String, String>,
    ) -> Result<String> {
        let owner =
            |model: &str| self.agent_for_model(&parent.agent_id, caller.session.as_ref(), model);
        let Some(named) = chosen.remove("agent") else {
            let agent = chosen.get("model").and_then(|model| owner(model));
            return self.child_agent(&parent.agent_id, agent.as_deref());
        };
        let mut agent = self.child_agent(&parent.agent_id, Some(&named));
        // Some agents hand over all that the user wrote: `@Codex (model, effort)`.
        if agent.is_err()
            && let Some((name, said)) = named.strip_suffix(')').and_then(|n| n.rsplit_once('('))
        {
            agent = self.child_agent(&parent.agent_id, Some(name));
            if agent.is_ok() {
                let said = said.split(',').map(str::trim);
                for (key, value) in ["model", "effort"].into_iter().zip(said) {
                    if !value.is_empty() {
                        chosen.entry(key.into()).or_insert_with(|| value.into());
                    }
                }
                return agent;
            }
        }
        let named = named.trim_start_matches('@');
        if agent.is_err()
            && !chosen.contains_key("model")
            && let Some(agent) = owner(named)
        {
            chosen.insert("model".into(), named.into());
            return Ok(agent);
        }
        agent
    }

    /// Does what one of the parent's tools asks.
    pub(super) async fn run_child_call(
        self: &Arc<Self>,
        caller: &Caller,
        parent: ThreadSummary,
        starting: Arc<Semaphore>,
        call: ChildCall,
    ) -> Result<Outcome> {
        let (child, answer) = match call {
            ChildCall::Start {
                title,
                call_id,
                prompt,
                options,
                wait,
            } => {
                let _permit = starting
                    .try_acquire_owned()
                    .map_err(|_| crate::bad_request("Other child sessions are starting"))?;
                let own = format!("{}:", parent.agent_id);
                let (id, note) = self
                    .start_requested_child(
                        caller.clone(),
                        parent,
                        HostedCall { title, call_id },
                        prompt,
                        options,
                    )
                    .await?;
                // Codex keeps the definition of a tool with the conversation. One from before this
                // choice cannot read a reply later. It did not know other agents either, so only
                // their children answer in the same call.
                let wait = wait.or((!caller.starts_its_own()).then_some(false));
                let waits = wait.unwrap_or_else(|| !id.starts_with(&own));
                let child = self.thread(&id).await?;
                let task = Stage::Sent {
                    at: 0,
                    joined: false,
                };
                let ask = child.ask(false, wait == Some(false), task);
                let answer = Answer {
                    started: true,
                    note,
                    ..Answer::about(About::Ask(ask), waits)
                };
                (child, answer)
            }
            ChildCall::Read {
                id,
                wait,
                offset,
                turn,
            } => {
                let child = self.requested_child(&parent.id, &id).await?;
                let answer = Answer {
                    offset,
                    ..Answer::about(About::Turn(turn), wait)
                };
                (child, answer)
            }
            ChildCall::Message {
                id,
                text,
                wait,
                delivery,
                report,
            } => {
                let child = self.requested_child(&parent.id, &id).await?;
                let ask = child
                    .write_for_parent(caller, text, delivery, report)
                    .await?;
                if !wait && report {
                    child.tell_of(ask);
                }
                let mut answer = Answer::about(About::Ask(ask), wait);
                answer.report = report;
                (child, answer)
            }
            ChildCall::Agents { agent } => {
                let agents = self.list_child_agents(&parent, agent.as_deref()).await?;
                return Ok(Outcome::Text(agents));
            }
            // `child_manage` answers these.
            ChildCall::Stop { .. } | ChildCall::List { .. } | ChildCall::Archive { .. } => {
                return Err(crate::bad_request("Unknown child tool"));
            }
        };
        Ok(Outcome::Child(child, answer))
    }

    /// Only a child that this conversation's own tool call created answers to it.
    pub(super) async fn requested_child(
        self: &Arc<Self>,
        parent: &str,
        id: &str,
    ) -> Result<Arc<Thread>> {
        let own = self.home.read_state(|state| {
            state.threads.get(id).is_some_and(|child| {
                child.delegated_call.is_some() && child.delegated_parent.as_deref() == Some(parent)
            })
        });
        if !own {
            return Err(crate::bad_request(
                "This conversation did not start that child session",
            ));
        }
        self.thread(id).await
    }
}

/// What a call wants to know of a child.
enum About {
    /// The answer to this question.
    Ask(u64),
    /// A turn, counted from 1. Without a number it is the oldest that the parent has not read, or
    /// else the one that runs, or the latest.
    Turn(Option<u32>),
    /// What was there when the child was stopped.
    Stopped,
}

/// How one of the parent's calls hears about the child.
pub(super) struct Answer {
    about: About,
    wait: bool,
    report: bool,
    /// Where to go on in a long text, in characters.
    offset: usize,
    /// The call started the child, so its parent does not know yet what it runs on.
    started: bool,
    /// What else the parent has to know of the start.
    note: Option<String>,
}

impl Answer {
    fn about(about: About, wait: bool) -> Self {
        Self {
            about,
            wait,
            report: true,
            offset: 0,
            started: false,
            note: None,
        }
    }

    /// Waits for the end of a turn that is being stopped, and tells what was there.
    pub(super) fn stopped() -> Self {
        Self::about(About::Stopped, true)
    }

    /// The call was answered already, so a message tells the parent of the end.
    pub(super) fn leave_to_news(&self, child: &Arc<Thread>) {
        if self.report
            && let About::Ask(ask) = self.about
        {
            child.tell_of(ask);
        }
    }
}

enum Progress {
    /// This turn, counted from 1, is over.
    Over(u32),
    Running,
    AwaitingUser,
    /// Nothing runs, but what ends or begins a turn can still be on its way.
    Settling,
    /// The child never got the message.
    Lost(String),
}

/// As much of what a child wrote in a turn as fits in one result.
#[derive(Default)]
struct Part {
    reply: Option<String>,
    earlier: Vec<String>,
    /// Where the rest begins, and how many characters it has.
    rest: Option<(usize, usize)>,
}

impl Part {
    /// `texts` has the last one first, and then those before it from the oldest on.
    fn of(texts: &[&str], offset: usize) -> Self {
        let mut part = Self::default();
        let (mut chars, mut bytes) = (PART_CHARS, PART_BYTES);
        let mut before = 0;
        for (n, text) in texts.iter().enumerate() {
            let length = text.chars().count();
            let skipped = offset.saturating_sub(before).min(length);
            if (skipped < length || n == 0 && offset == 0) && chars > 0 {
                let fits = |(at, c): &(usize, char)| {
                    let next = c.len_utf8();
                    let room = *at < chars && next <= bytes;
                    bytes = bytes.saturating_sub(if room { next } else { bytes });
                    room
                };
                let piece: String = text
                    .chars()
                    .skip(skipped)
                    .enumerate()
                    .take_while(fits)
                    .map(|(_, c)| c)
                    .collect();
                let taken = piece.chars().count();
                if n == 0 {
                    part.reply = Some(piece);
                } else if taken > 0 {
                    part.earlier.push(piece);
                }
                chars = if skipped + taken < length {
                    let at = before + skipped + taken;
                    let all: usize = texts.iter().map(|text| text.chars().count()).sum();
                    part.rest = Some((at, all - at));
                    0
                } else {
                    chars - taken
                };
            } else if chars == 0 && part.rest.is_none() && length > 0 {
                let all: usize = texts.iter().map(|text| text.chars().count()).sum();
                part.rest = Some((before, all - before));
            }
            before += length;
        }
        part
    }
}

impl Timeline {
    /// The start of the next turn, for one that nobody asked this child for.
    fn running_since(&self) -> usize {
        self.turn_start()
    }

    fn progress(&self, answer: &Answer) -> Result<Progress> {
        let awaiting = self.summary.status == ThreadStatus::AwaitingInput;
        let now = || match () {
            () if awaiting => Progress::AwaitingUser,
            () if self.active() => Progress::Running,
            () => Progress::Settling,
        };
        let ask = |id: u64| match self.asks.get(id).map(|ask| &ask.stage) {
            Some(Stage::Answered { turn, .. }) => Progress::Over(*turn),
            Some(Stage::Lost(why)) => Progress::Lost(why.clone()),
            Some(Stage::Waiting) if !awaiting => Progress::Running,
            _ => now(),
        };
        let latest = || match now() {
            Progress::Settling => match self.ended_turns() {
                0 => Progress::Settling,
                turns => Progress::Over(turns),
            },
            progress => progress,
        };
        Ok(match answer.about {
            About::Ask(id) => ask(id),
            About::Turn(Some(turn)) => match self.ended_turns() {
                ended if turn <= ended => Progress::Over(turn),
                ended if turn == ended + 1 && self.active() => now(),
                ended => {
                    return Err(crate::bad_request(format!(
                        "This child has had {ended} turns so far"
                    )));
                }
            },
            About::Turn(None) => {
                let last_read = self.asks.last_read.filter(|_| answer.offset > 0);
                let ended = last_read.or_else(|| self.asks.unread.first().copied());
                let late = self.asks.on_its_way().is_some() && !self.active();
                match (ended, self.asks.open()) {
                    // The parent wrote something when this turn ended, and it shows in a moment
                    // whether the child takes that up.
                    (Some(_), _) if late && answer.wait && answer.offset == 0 => Progress::Settling,
                    (Some(turn), _) => Progress::Over(turn),
                    (None, Some(id)) => ask(id),
                    (None, None) => latest(),
                }
            }
            About::Stopped => match self.asks.open() {
                Some(id) => ask(id),
                None => latest(),
            },
        })
    }

    /// What the child wrote in a turn: its last text first, and then those before it that are more
    /// than a word on the next step. That is what it ended a piece of work with, or what is long.
    pub(super) fn texts(&self, turn: &Turn) -> Vec<&str> {
        let mut texts = Vec::new();
        let mut went_on = false;
        for item in self.items[turn.items.clone()].iter().rev() {
            match &item.kind {
                ItemKind::AgentMessage {
                    text,
                    streaming: false,
                } if !text.trim().is_empty() => {
                    let long = || text.chars().nth(LONGEST_NOTE).is_some();
                    if texts.is_empty() || !went_on || long() {
                        texts.push(text.as_str());
                    }
                }
                // What stands before a message was the answer to the one before that.
                ItemKind::UserMessage { .. } => went_on = false,
                ItemKind::ToolCall(_) | ItemKind::Reasoning { .. } => went_on = true,
                _ => {}
            }
        }
        if let Some((_, earlier)) = texts.split_first_mut() {
            earlier.reverse();
        }
        texts
    }

    /// The error that was reported from the start of a turn on, up to the next one.
    fn error_of(&self, turn: &Turn) -> Option<&str> {
        let from = &self.items[turn.items.start..];
        let next = from
            .iter()
            .skip(turn.items.len() + 1)
            .position(|item| matches!(item.kind, ItemKind::UserMessage { .. }));
        let until = next.map_or(from.len(), |next| turn.items.len() + 1 + next);
        from[..until]
            .iter()
            .rev()
            .find_map(|item| match &item.kind {
                ItemKind::Notice {
                    level: NoticeLevel::Error,
                    text,
                    ..
                } => Some(text.as_str()),
                _ => None,
            })
    }

    /// Adds what the child runs on, and how full its context is.
    fn describe_run(&self, report: &mut Value, usage: bool) {
        for (name, category) in [
            ("model", ConfigCategory::Model),
            ("effort", ConfigCategory::ThoughtLevel),
        ] {
            let option = self.options.iter().find(|one| one.category == category);
            if let Some(option) = option.filter(|option| !option.current_value.is_empty()) {
                report[name] = option.current_value.as_str().into();
            }
        }
        if let Some(last) = self.usage.last_turn.as_ref().filter(|_| usage) {
            // Claude reads far more than its context in a turn. For others this is the best there is.
            let input = last
                .input
                .filter(|_| !crate::history::is_claude(&self.summary.agent_id));
            if let Some(used) = last.context_used.or(input) {
                report["context_used"] = used.into();
            }
            if let Some(window) = last.context_window {
                report["context_window"] = window.into();
            }
        }
    }

    /// What the parent's call gets back.
    fn child_report(&self, progress: &Progress, answer: &Answer) -> Result<String> {
        let mut notes: Vec<String> = answer.note.iter().cloned().collect();
        let mut report = json!({"id": self.summary.id});
        if let Progress::Over(number) = progress {
            self.report_turn(&mut report, *number, answer, &mut notes);
        } else {
            report["status"] = match progress {
                Progress::AwaitingUser => "waiting_for_user",
                _ => "running",
            }
            .into();
            self.report_wait(&mut report, answer, &mut notes);
        }
        if !notes.is_empty() {
            report["note"] = notes.join(" ").into();
        }
        serde_json::to_string(&report).map_err(internal)
    }

    fn report_turn(
        &self,
        report: &mut Value,
        number: u32,
        answer: &Answer,
        notes: &mut Vec<String>,
    ) {
        let mut turns = self.turns();
        let ended = self.ended_in(&turns);
        // What Arco saw goes before the agent's own history, which is all that there is of the
        // turns before the last one.
        let seen = (self.summary.last_turn.as_ref()).filter(|_| number >= ended);
        if let (Some(turn), Some(seen)) = (turns.last_mut(), seen) {
            turn.end = Some(seen.stop_reason);
        }
        // A child can break off before it shows anything.
        let nothing = Turn {
            items: self.items.len()..self.items.len(),
            end: None,
        };
        let turn = turns.get(number as usize - 1).unwrap_or(&nothing);
        let result = turn.result(self.status);
        report["status"] = match result {
            ChildTurnResult::Ended => "completed",
            ChildTurnResult::Stopped => "stopped",
            ChildTurnResult::Failed => "failed",
        }
        .into();
        report["turn"] = number.into();
        report["turns"] = ended.max(number).into();
        if answer.offset == 0 {
            self.describe_run(report, true);
        }
        let part = Part::of(&self.texts(turn), answer.offset);
        if let Some(reply) = part.reply {
            report["reply"] = reply.into();
        }
        if !part.earlier.is_empty() {
            report["earlier"] = part.earlier.into();
        }
        if let Some((next, left)) = part.rest {
            report["next_offset"] = next.into();
            report["remaining_chars"] = left.into();
        }
        let error = self.error_of(turn);
        let error = error.or_else(|| seen?.error.as_deref());
        if result != ChildTurnResult::Ended
            && let Some(error) = error
        {
            report["error"] = error.into();
        }
        // Neither is an error, so nothing else says that the parent need not begin again.
        match turn.end {
            Some(StopReason::MaxTokens) => notes.push(
                "The child ran into a limit, so this reply is cut short. It goes on if you write to it."
                    .into(),
            ),
            Some(StopReason::Refusal) => {
                notes.push("The model of the child refused to answer this.".into());
            }
            _ => {}
        }
        let unread: Vec<_> = (self.asks.unread.iter())
            .filter(|unread| **unread != number)
            .copied()
            .collect();
        if !unread.is_empty() {
            report["unread_turns"] = unread.into();
            notes.push("Read again for the next turn that you have not read.".into());
        }
        if self.asks.passed_over(number) {
            notes.push(
                "The child ended this turn without taking up the message that you wrote during it."
                    .into(),
            );
        } else if let Some(ask) = self.asks.on_its_way().and_then(|id| self.asks.get(id)) {
            let note = if ask.tell() {
                "The child has a later message of yours as well. Arco wakes you when it is done with that."
            } else {
                "The child has a later message of yours as well."
            };
            notes.push(note.into());
        }
        if let Some(why) = self.asks.lost() {
            notes.push(format!("Your last message never reached the child: {why}"));
        }
    }

    fn report_wait(&self, report: &mut Value, answer: &Answer, notes: &mut Vec<String>) {
        if self.active() {
            report["turn"] = (self.ended_turns() + 1).into();
        }
        if answer.started {
            self.describe_run(report, false);
        }
        let ask = match answer.about {
            About::Ask(id) => Some(id),
            About::Turn(_) => self.asks.open(),
            About::Stopped => None,
        };
        let asked = ask.and_then(|id| self.asks.get(id));
        if let (Some(ask), About::Ask(id), false) = (asked, &answer.about, answer.started) {
            let how = match &ask.stage {
                _ if self.asks.unconfirmed == Some(*id) => {
                    notes.push(
                        "The child did not confirm the message. It may have it, so look at its reply before you write again."
                            .into(),
                    );
                    "not_confirmed"
                }
                Stage::Waiting if self.inbox.queued_for_next_turn(*id) => "queued",
                Stage::Waiting => {
                    notes.push(
                        "The child cannot take the message now. Arco hands it over as soon as it can."
                            .into(),
                    );
                    "waiting"
                }
                Stage::Sent { joined: true, .. } => "joined_running_turn",
                _ => "started_new_turn",
            };
            report["message"] = how.into();
        }
        if answer.report && (answer.wait || asked.is_some_and(|ask| ask.tell())) {
            notes.push(
                "Arco wakes you when there is an answer. Do not poll: go on with other work or end your turn."
                    .into(),
            );
        }
    }
}

/// Sees to it that the parent hears of the answer even if nobody waits for it any more, for example
/// because its client gave up on the call.
struct Promise<'a> {
    child: &'a Arc<Thread>,
    /// The question whose answer the call is there for.
    ask: Option<u64>,
}

impl Drop for Promise<'_> {
    fn drop(&mut self) {
        if let Some(ask) = self.ask {
            self.child.tell_of(ask);
        }
    }
}

impl Thread {
    /// Answers one of the parent's child tools from a task of its own, so the parent's events
    /// keep draining. Returns false once another session replaced the parent's.
    pub(super) fn answer_child_tool(
        self: &Arc<Self>,
        generation: u64,
        starting: &Arc<Semaphore>,
        request: arco_agent_api::jsonrpc::Id,
        turn: String,
        call: ChildCall,
    ) -> bool {
        let owner = {
            let state = self.state.lock().unwrap();
            let session = state.session.clone();
            session
                .filter(|_| state.generation == generation)
                .map(|session| (session, state.summary.clone()))
        };
        let (Some((session, parent)), Some(core)) = (owner, self.core.upgrade()) else {
            return false;
        };
        let starting = starting.clone();
        let caller = Caller::named(session.clone(), self, &turn);
        let asked = Instant::now();
        tokio::spawn(async move {
            let called = core.child_call(&caller, parent, starting, call).await;
            // A wait can last a whole turn and must not keep the core alive.
            drop(core);
            let result = match called {
                Ok(called) => called.answer(&caller, asked).await,
                Err(error) => Err(error),
            };
            session.finish_child_request(request, result).await;
        });
        true
    }

    /// Hands a message of the parent's agent to this child, and returns the question that it is.
    async fn write_for_parent(
        self: &Arc<Self>,
        caller: &Caller,
        text: String,
        delivery: ChildDelivery,
        report: bool,
    ) -> Result<u64> {
        // Whoever holds this lock can wait for the child to confirm another message.
        let session = match self.session() {
            Some(session) => session,
            None => {
                let _operation = self.operations.lock().await;
                self.attach(None).await?
            }
        };
        let agent = self.state.lock().unwrap().summary.agent_id.clone();
        let asking = Arc::new(Mutex::new(None));
        let vouch = caller.clone().vouch_for(agent, asking.clone());
        vouch(session.as_ref())?;
        let interrupt = delivery == ChildDelivery::Interrupt;
        // The delivery loop takes this lock before choosing a letter. Keep it until the
        // replacement is first in the inbox, even if the stop already woke that loop.
        let operation = if interrupt {
            let operation = self.lock_for_stop(None).await?;
            self.cut_short(session.as_ref()).await?;
            Some(operation)
        } else {
            None
        };
        let ask = {
            let mut state = self.state.lock().unwrap();
            let notice = if report {
                Notice::Pending
            } else {
                Notice::Silent
            };
            let ask = state.asks.add(true, notice, Stage::Waiting);
            let next_turn = delivery == ChildDelivery::NextTurn;
            state.inbox.enqueue_words(
                Words {
                    ask,
                    text,
                    vouch,
                    next_turn,
                },
                interrupt,
            );
            ask
        };
        drop(operation);
        if interrupt {
            self.wait_until(|state| {
                !state.active()
                    || !matches!(state.asks.get(ask).map(|a| &a.stage), Some(Stage::Waiting))
            })
            .await;
        }
        self.deliver_words().await;
        if interrupt {
            self.wait_until(|state| {
                let stage = state.asks.get(ask).map(|ask| &ask.stage);
                !matches!(stage, Some(Stage::Waiting))
            })
            .await;
        }
        // From here on the message goes by what the parent could do when it wrote it.
        asking.lock().unwrap().take();
        let mut state = self.state.lock().unwrap();
        if let Some(Stage::Lost(why)) = state.asks.get(ask).map(|ask| ask.stage.clone()) {
            state.asks.remove(ask);
            return Err(crate::bad_request(why));
        }
        Ok(ask)
    }

    /// Waits a moment until this holds.
    async fn wait_until(&self, holds: impl Fn(&Timeline) -> bool) {
        let until = Instant::now() + SETTLE;
        loop {
            let changed = self.state.lock().unwrap().asks.changed.clone();
            let notified = changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if holds(&self.state.lock().unwrap())
                || tokio::time::timeout_at(until, notified).await.is_err()
            {
                return;
            }
        }
    }

    /// Ends the running turn for a message that its parent wants taken up first. What the user
    /// queued stays.
    async fn cut_short(self: &Arc<Self>, session: &dyn Session) -> Result<()> {
        let (generation, number, asked, turn) = {
            let mut state = self.state.lock().unwrap();
            let Some(number) = state.begin_parent_stop() else {
                return Ok(());
            };
            (
                state.generation,
                number,
                state.asks.take_sent(),
                state.relay.turn.take(),
            )
        };
        let stopped = session.interrupt().await;
        {
            let mut state = self.state.lock().unwrap();
            state.finish_parent_stop(number, stopped.is_ok());
            if stopped.is_err() {
                state.asks.restore(asked);
                // An autonomous turn can start before the refusal arrives.
                if state.generation == generation
                    && state.active()
                    && state.relay.turn.is_none()
                    && state.ended_turns() + 1 == number
                {
                    state.relay.turn = turn;
                }
            }
        }
        self.settle_asks(Look::Event);
        stopped
    }

    /// The user stopped this conversation, or its parent did. Its children go on, but do not begin
    /// turns here. What its parent wrote and it did not take yet ends with the running turn.
    pub(super) fn rest(self: &Arc<Self>) {
        self.cancel_starts();
        {
            let mut state = self.state.lock().unwrap();
            state.quiet_native_children();
            state.inbox.rest();
            state.asks.stop_messages();
            let at = state.items.len();
            for words in state.inbox.take_words() {
                let joined = true;
                state.asks.set(words.ask, Stage::Sent { at, joined });
            }
        }
        self.settle_asks(Look::Event);
        self.save_family();
    }

    /// Answers the parent's call about this child. Waiting ends with the child's turn, or when
    /// the parent turn that asked is over. The child itself keeps running either way.
    pub(super) async fn answer_parent(
        self: &Arc<Self>,
        caller: &Caller,
        answer: Answer,
    ) -> Result<String> {
        self.state.lock().unwrap().recount();
        // While somebody waits, the user is not offered an answer of their own.
        let wake = Arc::new(Notify::new());
        let mut promise = Promise {
            child: self,
            ask: match answer.about {
                About::Ask(id) if answer.wait && answer.report => Some(id),
                _ => None,
            },
        };
        let gives_up = caller.patience.map(|patience| Instant::now() + patience);
        let mut settled_at = None;
        loop {
            let changed = self.state.lock().unwrap().asks.changed.clone();
            let notified = changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let late = gives_up.is_some_and(|at| Instant::now() >= at);
            // Nobody takes the answer then, so the parent has not read anything.
            let gone = caller.is_gone();
            let waiting = answer.wait && !late && !gone && caller.waits();
            let mut save = false;
            let report = {
                let mut state = self.state.lock().unwrap();
                let mut progress = state.progress(&answer)?;
                if matches!(progress, Progress::Settling) {
                    let since = *settled_at.get_or_insert_with(Instant::now);
                    // The questions settle by then. Without one there may be nothing to come.
                    if since.elapsed() > SETTLE + Duration::from_secs(1) {
                        progress = Progress::Over(state.ended_turns().max(1));
                    }
                } else {
                    settled_at = None;
                }
                if let Progress::Lost(why) = progress {
                    promise.ask = None;
                    return Err(crate::bad_request(why));
                }
                if let Progress::Over(turn) = progress
                    && !gone
                {
                    promise.ask = None;
                    let report = state.child_report(&progress, &answer);
                    let named = state.asks.unread.clone();
                    drop(state);
                    self.turn_was_read(turn, &named);
                    return report;
                }
                if answer.wait
                    && matches!(answer.about, About::Turn(_))
                    && !matches!(progress, Progress::Over(_))
                {
                    let (ask, changed) = state.watched();
                    promise.ask = Some(ask);
                    save = changed;
                }
                if waiting {
                    state.workflow_waiter = Arc::downgrade(&wake);
                    None
                } else {
                    Some(state.child_report(&progress, &answer))
                }
            };
            if save {
                self.save_family();
            }
            if let Some(report) = report {
                return report;
            }
            let check = Instant::now() + PARENT_CHECK.min(SETTLE);
            let until = gives_up.map_or(check, |at| at.min(check));
            tokio::select! {
                _ = tokio::time::timeout_at(until, notified) => {}
                () = caller.gone() => {}
            }
        }
    }
}

impl Timeline {
    /// The question that the running turn is about, also if only the user asked for that turn.
    fn watched(&mut self) -> (u64, bool) {
        self.asks.watch_open().unwrap_or_else(|| {
            let running = Stage::Sent {
                at: self.running_since(),
                joined: false,
            };
            (self.asks.add(false, Notice::Pending, running), true)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_never_holds_more_than_an_agent_takes() {
        let whole = |texts: &[&str]| {
            let (mut reply, mut earlier) = (String::new(), String::new());
            let mut offset = 0;
            loop {
                let part = Part::of(texts, offset);
                let taken = part.reply.iter().chain(&part.earlier);
                let (chars, bytes) = taken.fold((0, 0), |(chars, bytes), text| {
                    (chars + text.chars().count(), bytes + text.len())
                });
                assert!(chars <= PART_CHARS && bytes <= PART_BYTES);
                reply.extend(part.reply);
                earlier.extend(part.earlier);
                let Some((next, left)) = part.rest else {
                    return (reply, earlier);
                };
                let all: usize = texts.iter().map(|text| text.chars().count()).sum();
                assert!(next > offset && next + left == all);
                offset = next;
            }
        };
        let long = "长".repeat(20_001);
        let latin = "word ".repeat(4000);
        for texts in [
            vec!["Done."],
            vec!["Done.", &long],
            vec![&long, "a", &latin, "b"],
            vec![&latin, &long],
        ] {
            let (reply, earlier) = whole(&texts);
            assert_eq!(reply, texts[0]);
            assert_eq!(earlier, texts[1..].concat());
        }
        let nothing = Part::of(&[], 0);
        assert!(nothing.reply.is_none() && nothing.rest.is_none());
        let beyond = Part::of(&["Done."], 99);
        assert!(beyond.reply.is_none() && beyond.rest.is_none());
    }
}
