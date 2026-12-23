//! Child sessions that an agent starts, reads, writes to and stops through Arco's own tools.
use super::{
    Arc, ContentBlock, Core, Duration, ItemKind, NoticeLevel, Result, Session, StopReason, Thread,
    ThreadSendMode, ThreadStartParams, ThreadStatus, ThreadSummary, Timeline, internal,
};
use arco_agent_api::ChildCall;
use std::collections::BTreeMap;
use tokio::{
    sync::{Notify, Semaphore},
    time::Instant,
};

/// How many children one parent can start at once. Waiting for a reply is not counted.
pub(super) const STARTING_CHILDREN: usize = 4;
/// How many children of one parent can work at the same time. Each one spends the user's plan.
const WORKING_CHILDREN: usize = 8;
/// A waiting call checks this often that its parent turn still wants the answer.
const PARENT_CHECK: Duration = Duration::from_secs(5);
/// A session can report idle shortly before the end of its turn arrives.
pub(super) const SETTLE: Duration = Duration::from_secs(3);
/// Codex cuts a tool result at about 10,000 tokens, and a Chinese character can be one.
const REPLY_CHARS: usize = 8000;

/// The tool call that asked for a child. The parent's timeline shows the child on that row.
pub(crate) struct HostedCall {
    pub title: Option<String>,
    pub call_id: String,
}

/// The AGY command line combines model and effort. ACP exposes separate options.
fn agy_model(model: &str) -> Option<(&str, &str)> {
    model.rsplit_once('-').filter(|(_, level)| {
        model.starts_with("gemini-") && matches!(*level, "low" | "medium" | "high" | "xhigh")
    })
}

fn child_target(
    parent: &str,
    options: &mut BTreeMap<String, String>,
    writable: bool,
    preferences: &serde_json::Value,
) -> Result<String> {
    let requested = options.remove("agent");
    let target = match requested.as_deref() {
        None | Some("codex") => parent,
        Some("agy" | "antigravity") => "antigravity",
        Some("dario") => "dario",
        _ => {
            return Err(crate::bad_request(
                "Unknown child agent. Use codex, antigravity or dario",
            ));
        }
    };
    let cross = target != parent;
    if options.iter().any(|(key, value)| {
        value.trim().is_empty()
            || value.len() > 256
            || value.chars().any(char::is_control)
            || !(matches!(key.as_str(), "model" | "effort")
                || cross && key == "mode" && matches!(value.as_str(), "default" | "plan"))
    }) {
        return Err(crate::bad_request("Invalid child model, effort or mode"));
    }
    if !cross {
        return Ok(parent.into());
    }
    if !crate::history::is_codex(parent) {
        return Err(crate::bad_request("Unsupported child agent"));
    }
    if !writable {
        options.insert("mode".into(), "plan".into());
    }
    options
        .entry("mode".into())
        .or_insert_with(|| "default".into());
    let saved = &preferences["agentOptions"][target];
    if !options.contains_key("model")
        && let Some(model) = saved["model"]
            .as_str()
            .or_else(|| saved["options"]["model"].as_str())
            .filter(|m| !m.is_empty())
    {
        options.insert("model".into(), model.to_owned());
    }
    if target == "antigravity" {
        let mut effort = options.remove("effort");
        if let Some(model) = options.get_mut("model")
            && let Some((base, level)) = agy_model(model)
        {
            if effort.as_deref().is_some_and(|v| v != level) {
                return Err(crate::bad_request("Conflicting AGY reasoning efforts"));
            }
            effort = Some(level.to_owned());
            model.truncate(base.len());
        }
        if let Some(effort) = effort {
            options.insert("thought_level".into(), effort);
        }
    }
    let effort_key = if target == "antigravity" {
        "thought_level"
    } else {
        "effort"
    };
    if !options.contains_key(effort_key)
        && let Some(model) = options.get("model")
        && let Some(level) = saved["byModel"][model][effort_key]
            .as_str()
            .filter(|s| !s.is_empty())
    {
        options.insert(effort_key.into(), level.to_owned());
    }
    Ok(target.into())
}

impl Core {
    pub(crate) async fn start_requested_child(
        self: &Arc<Self>,
        owner: Arc<dyn Session>,
        parent: ThreadSummary,
        turn: &str,
        HostedCall { title, call_id }: HostedCall,
        prompt: String,
        mut options: BTreeMap<String, String>,
    ) -> Result<String> {
        let fingerprint =
            crate::sha256_hex(&serde_json::to_vec(&(&title, &prompt, &options)).map_err(internal)?);
        if !options.contains_key("agent")
            && let Some(model) = options.get("model")
            && let Some(agent) = self.agent_for_model(owner.as_ref(), model)
        {
            options.insert("agent".into(), agent.into());
        }
        let target = self.home.read_state(|state| {
            child_target(
                &parent.agent_id,
                &mut options,
                owner.allows_child_edits(turn),
                state.prefs.get("local").unwrap_or(&serde_json::Value::Null),
            )
        })?;
        let target = self.account_for(target);
        self.check_agent_enabled(&target)?;
        let cross = target != parent.agent_id;
        if parent.parent.is_some() || parent.native_id != owner.native_id() {
            return Err(crate::bad_request("Invalid hosted child request"));
        }
        // Claim the native call before submission. A reconnect must not launch a second billed turn.
        let core = self.clone();
        let parent_id = parent.id.clone();
        let turn_key = turn.to_owned();
        let claimant = owner.clone();
        let call = call_id.clone();
        let requested = fingerprint.clone();
        let claim = tokio::task::spawn_blocking(move || {
            core.home.change_state(|state| {
                let overlay = state
                    .threads
                    .get_mut(&parent_id)
                    .filter(|overlay| {
                        overlay.created_here
                            && overlay
                                .options
                                .get(arco_proto::CHILD_SESSIONS_OPTION)
                                .is_some_and(|v| v == "enabled")
                    })
                    .ok_or_else(|| {
                        crate::bad_request("Arco child sessions are not enabled for this parent")
                    })?;
                // Validate under the same writer lock as the claim. Delayed launches from
                // an earlier turn cannot evict a newer turn's deduplication records.
                if !claimant.child_request_current(&turn_key) {
                    return Err(crate::bad_request("The parent turn changed"));
                }
                let (last_turn, calls) = overlay.child_calls.get_or_insert_with(Default::default);
                if *last_turn != turn_key {
                    *last_turn = turn_key;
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
            return Ok(id);
        }
        let parent_key = parent.id.clone();
        let cwd = parent
            .cwd
            .ok_or_else(|| crate::bad_request("The parent has no project"))?;
        let params = ThreadStartParams {
            agent_id: target,
            parent_id: Some(parent.id),
            cwd,
            options,
            content: vec![ContentBlock::Text { text: prompt }],
            client_message_id: None,
            recover_only: None,
        };
        let hosted = Some(HostedCall {
            title,
            call_id: call_id.clone(),
        });
        let agent = params.agent_id.clone();
        let model = params.options.get("model").cloned();
        let started = if cross {
            let plan = params.options["mode"] == "plan";
            let access = vec![format!("mode={}", params.options["mode"])];
            let start = self.start_in_project(params, false, Default::default(), None, hosted);
            arco_agent_api::HOSTED_PARENT
                .scope(
                    (owner.clone(), turn.to_owned(), plan),
                    arco_agent_api::REVIEWED_ACCESS.scope(access, start),
                )
                .await
        } else {
            self.start_in_project(
                params,
                false,
                Default::default(),
                Some((owner.as_ref(), turn)),
                hosted,
            )
            .await
        };
        let (child, _) = started.map_err(|mut error| {
            if let Some(offered) = self.other_models(&agent, owner.as_ref(), model.as_deref()) {
                error
                    .message
                    .push_str(&format!(". {agent} offers {offered}"));
            }
            error
        })?;
        // A lost tool reply must not create a second paid turn.
        let id = child.id.clone();
        let core = self.clone();
        let completed_turn = turn.to_owned();
        tokio::task::spawn_blocking(move || {
            core.home.change_state(|state| {
                if let Some(overlay) = state.threads.get_mut(&parent_key)
                    && overlay.child_calls.as_ref().is_some_and(|(active, calls)| {
                        active == &completed_turn && calls.contains(&call_id)
                    })
                {
                    overlay.child_results.insert(call_id, (fingerprint, id));
                }
            })
        })
        .await
        .map_err(internal)??;
        Ok(child.id)
    }

    /// The models an agent offers when `model` is none of them. An agent often says only that it
    /// did not apply a choice, and these names let the parent correct itself.
    fn other_models(
        &self,
        agent: &str,
        owner: &dyn Session,
        model: Option<&str>,
    ) -> Option<String> {
        let mut catalogues = self.cached_agent_options(agent);
        if crate::history::is_codex(agent) {
            catalogues.extend(owner.current_options());
        }
        let offered: std::collections::BTreeSet<_> = catalogues
            .iter()
            .flatten()
            .filter(|option| option.category == arco_proto::ConfigCategory::Model)
            .flat_map(|option| &option.choices)
            .map(|choice| choice.value.as_str())
            .collect();
        (!offered.is_empty() && !offered.contains(model?))
            .then(|| offered.into_iter().take(40).collect::<Vec<_>>().join(", "))
    }

    /// The agent that a harness runs by itself, or an added one when the user switched that off.
    fn account_for(&self, target: String) -> String {
        if self.check_agent_enabled(&target).is_ok() {
            return target;
        }
        let agents = self.registry();
        let same = |id: &&str| {
            arco_proto::harness_of(id) == target && self.check_agent_enabled(id).is_ok()
        };
        let other = agents.all().map(|agent| agent.id()).find(same);
        other.map_or(target.clone(), str::to_owned)
    }

    /// A conversation keeps the tool definition it was created with, and early ones have no
    /// `agent`. A model that only another child agent offers names that agent.
    fn agent_for_model(&self, owner: &dyn Session, model: &str) -> Option<&'static str> {
        let offers = |options: &[arco_proto::ConfigOption], model: &str| {
            options.iter().any(|option| {
                option.category == arco_proto::ConfigCategory::Model
                    && option.choices.iter().any(|choice| choice.value == model)
            })
        };
        if owner
            .current_options()
            .is_some_and(|own| offers(&own, model))
        {
            return None;
        }
        ["antigravity", "dario"].into_iter().find(|agent| {
            let base = agy_model(model)
                .filter(|_| *agent == "antigravity")
                .map_or(model, |(base, _)| base);
            self.cached_agent_options(agent)
                .iter()
                .any(|options| offers(options, base))
        })
    }

    /// Does what one of the parent's tools asks. Returns the child, and how to answer the call.
    async fn run_child_call(
        self: &Arc<Self>,
        owner: &Arc<dyn Session>,
        parent: ThreadSummary,
        starting: Arc<Semaphore>,
        turn: &str,
        call: ChildCall,
    ) -> Result<(Arc<Thread>, Answer)> {
        let parent_id = parent.id.clone();
        let after = |first: usize, wait: bool| Answer {
            wait,
            first,
            wrote: true,
            tell: (!wait).then(|| parent_id.clone()),
            offset: 0,
        };
        match call {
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
                if self.sessions.working_children(&parent.id) >= WORKING_CHILDREN {
                    return Err(crate::bad_request(format!(
                        "{WORKING_CHILDREN} child sessions are working. Wait for one to end or stop it before starting another"
                    )));
                }
                let own = format!("{}:", parent.agent_id);
                let id = self
                    .start_requested_child(
                        owner.clone(),
                        parent,
                        turn,
                        HostedCall { title, call_id },
                        prompt,
                        options,
                    )
                    .await?;
                let answer = match wait {
                    Some(wait) => after(0, wait),
                    // A definition from before this choice cannot read a reply later. It did not
                    // know other agents either, so only their children answer in the same call.
                    None => Answer {
                        wait: !id.starts_with(&own),
                        wrote: true,
                        ..Answer::default()
                    },
                };
                Ok((self.thread(&id).await?, answer))
            }
            ChildCall::Read { id, wait, offset } => {
                let answer = Answer {
                    wait,
                    offset,
                    ..Answer::default()
                };
                Ok((self.requested_child(&parent.id, &id).await?, answer))
            }
            ChildCall::Message { id, text, wait } => {
                let child = self.requested_child(&parent.id, &id).await?;
                let first = child.write_for_parent(owner, &parent, turn, text).await?;
                Ok((child, after(first, wait)))
            }
            ChildCall::Stop { id } => {
                let child = self.requested_child(&parent.id, &id).await?;
                child.interrupt().await?;
                let answer = Answer {
                    wait: true,
                    ..Answer::default()
                };
                Ok((child, answer))
            }
        }
    }

    /// Only a child that this conversation's own tool call created answers to it.
    async fn requested_child(self: &Arc<Self>, parent: &str, id: &str) -> Result<Arc<Thread>> {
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

impl super::Sessions {
    fn working_children(&self, parent: &str) -> usize {
        let works_for = |child: &Arc<Thread>| {
            let state = child.state.lock().unwrap();
            state.active()
                && (state.summary.parent.as_ref())
                    .is_some_and(|link| link.delegated && link.thread_id == parent)
        };
        self.snapshot()
            .iter()
            .filter(|child| works_for(child))
            .count()
    }
}

/// How one of the parent's calls hears about the child's turn.
#[derive(Default)]
struct Answer {
    wait: bool,
    /// The turn it asks about has its message at this position or later.
    first: usize,
    /// The call wrote to the child, so a turn runs even if the child has not reported it yet.
    wrote: bool,
    /// The conversation to tell when the turn ends, after a call that does not wait for it.
    tell: Option<String>,
    /// Where to go on in a long reply, in characters.
    offset: usize,
}

pub(super) enum ChildTurn {
    Running,
    AwaitingUser,
    /// No turn is active, but its end has not arrived either.
    Settling(ThreadStatus),
    /// With the position of its end among the items.
    Ended(StopReason, usize),
}

impl Timeline {
    /// The newest turn, for a conversation whose message is at position `first` or later.
    pub(super) fn newest_turn(&self, first: usize) -> ChildTurn {
        if self.summary.status == ThreadStatus::AwaitingInput {
            return ChildTurn::AwaitingUser;
        }
        if self.active() || (!self.queue.is_empty() && !self.queue_held) {
            return ChildTurn::Running;
        }
        let last =
            |wanted: fn(&ItemKind) -> bool| self.items.iter().rposition(|item| wanted(&item.kind));
        let asked = last(|kind| matches!(kind, ItemKind::UserMessage { .. }));
        let ended = last(|kind| matches!(kind, ItemKind::TurnEnd { .. }));
        let end =
            ended.filter(|end| asked.map_or(first == 0, |asked| (first..*end).contains(&asked)));
        let Some(end) = end else {
            return ChildTurn::Settling(self.status);
        };
        let ItemKind::TurnEnd { stop_reason, .. } = &self.items[end].kind else {
            unreachable!()
        };
        ChildTurn::Ended(*stop_reason, end)
    }

    /// The last answer of the turn that ended at position `end`.
    fn reply_before(&self, end: usize) -> Option<&str> {
        self.items[..end]
            .iter()
            .rev()
            .take_while(|item| !matches!(item.kind, ItemKind::TurnEnd { .. }))
            .find_map(|item| match &item.kind {
                ItemKind::AgentMessage {
                    text,
                    streaming: false,
                } if !text.trim().is_empty() => Some(text.as_str()),
                _ => None,
            })
    }

    /// The error that the newest turn reported.
    fn turn_error(&self) -> Option<&str> {
        self.items
            .iter()
            .rev()
            .take_while(|item| !matches!(item.kind, ItemKind::UserMessage { .. }))
            .find_map(|item| match &item.kind {
                ItemKind::Notice {
                    level: NoticeLevel::Error,
                    text,
                    ..
                } => Some(text.as_str()),
                _ => None,
            })
    }

    /// What the parent's call gets back.
    fn child_report(&self, turn: &ChildTurn, answer: &Answer) -> Result<String> {
        let status = match turn {
            ChildTurn::Running => "running",
            ChildTurn::Settling(ThreadStatus::Idle | ThreadStatus::Running) if answer.wrote => {
                "running"
            }
            ChildTurn::AwaitingUser => "waiting_for_user",
            ChildTurn::Ended(StopReason::EndTurn, _) => "completed",
            ChildTurn::Ended(StopReason::Cancelled, _) => "stopped",
            ChildTurn::Ended(..) | ChildTurn::Settling(ThreadStatus::Error) => "failed",
            ChildTurn::Settling(_) => "stopped",
        };
        let mut report = serde_json::json!({"id": self.summary.id, "status": status});
        if let ChildTurn::Ended(_, end) = turn
            && let Some(reply) = self.reply_before(*end)
        {
            let at = |chars| reply.char_indices().nth(chars).map(|(at, _)| at);
            let next = answer.offset.saturating_add(REPLY_CHARS);
            let start = at(answer.offset).unwrap_or(reply.len());
            report["reply"] = reply[start..at(next).unwrap_or(reply.len())].into();
            if at(next).is_some() {
                report["next_offset"] = next.into();
            }
        }
        if matches!(status, "failed" | "stopped")
            && let Some(error) = self.turn_error()
        {
            report["error"] = error.into();
        }
        if answer.tell.is_some() && matches!(status, "running" | "waiting_for_user") {
            report["note"] = "Arco tells you when this turn has ended. Do not poll.".into();
        }
        serde_json::to_string(&report).map_err(internal)
    }
}

impl Thread {
    /// Answers one of the parent's child tools from a task of its own, so the parent's events
    /// keep draining. Returns false once another session replaced the parent's.
    pub(super) fn answer_child_tool(
        &self,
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
        tokio::spawn(async move {
            let child = core
                .run_child_call(&session, parent, starting, &turn, call)
                .await;
            // A wait can last a whole turn and must not keep the core alive.
            drop(core);
            let result = match child {
                Ok((child, answer)) => child.answer_parent(session.as_ref(), &turn, answer).await,
                Err(error) => Err(error),
            };
            session.finish_child_request(request, result).await;
        });
        true
    }

    /// Sends a message of the parent's agent and returns its first possible position. The user
    /// can have given this child more access since it started. A parent never acts with more than
    /// its own, so from then on only the user writes to the child.
    async fn write_for_parent(
        self: &Arc<Self>,
        owner: &Arc<dyn Session>,
        parent: &ThreadSummary,
        turn: &str,
        text: String,
    ) -> Result<usize> {
        let session = {
            let _operation = self.operations.lock().await;
            self.attach(None).await?
        };
        let (own_agent, first) = {
            let state = self.state.lock().unwrap();
            (state.summary.agent_id == parent.agent_id, state.items.len())
        };
        let options = session.current_options().unwrap_or_default();
        let access = arco_agent_api::reviewed_access;
        let mode = options
            .iter()
            .find(|option| option.id == "mode")
            .map(|option| option.current_value.as_str());
        let (allowed, plan) = if own_agent {
            let parents = owner.current_options().unwrap_or_default();
            (access(&options) == access(&parents), true)
        } else {
            match mode {
                Some("plan") => (true, true),
                Some("default") => (owner.allows_child_edits(turn), false),
                _ => (false, false),
            }
        };
        if !allowed {
            return Err(crate::bad_request(
                "This child may do more than this conversation may now. Only the user can write to it. Start another child to go on",
            ));
        }
        let scope = (owner.clone(), turn.to_owned(), plan);
        arco_agent_api::HOSTED_PARENT
            .scope(
                scope,
                self.send_from_arco(text, Some(ThreadSendMode::Queue)),
            )
            .await?;
        Ok(first)
    }

    /// Answers the parent's call about this child. Waiting ends with the child's turn, or when
    /// the parent turn that asked is over. The child itself keeps running either way.
    async fn answer_parent(
        &self,
        owner: &dyn Session,
        turn: &str,
        answer: Answer,
    ) -> Result<String> {
        let wake = Arc::new(Notify::new());
        let mut settled_at = None;
        loop {
            let waiting = answer.wait && owner.child_request_current(turn);
            let until = {
                // One lock for the look and what follows from it. A fast turn can end before the
                // caller starts to wait. A second waiter still notices within a check.
                let mut state = self.state.lock().unwrap();
                let newest = state.newest_turn(answer.first);
                let ended = matches!(newest, ChildTurn::Ended(..));
                if waiting || ended {
                    // This call delivers the result, so nobody has to be told about it.
                    state.report_to = None;
                } else if let Some(parent) = &answer.tell {
                    state.report_to = Some((parent.clone(), answer.first));
                }
                if ended || !waiting {
                    let report = state.child_report(&newest, &answer);
                    let id = state.summary.id.clone();
                    drop(state);
                    if ended && let Some(core) = self.core.upgrade() {
                        core.sessions.1.forget_child(&id);
                    }
                    return report;
                }
                state.workflow_waiter = Arc::downgrade(&wake);
                if matches!(newest, ChildTurn::Settling(_)) {
                    let until = *settled_at.get_or_insert_with(|| Instant::now() + SETTLE);
                    if Instant::now() >= until {
                        let answer = Answer {
                            wrote: false,
                            ..answer
                        };
                        return state.child_report(&newest, &answer);
                    }
                    until
                } else {
                    settled_at = None;
                    Instant::now() + PARENT_CHECK
                }
            };
            let _ = tokio::time::timeout_at(until, wake.notified()).await;
        }
    }
}

#[test]
fn hosted_agent_choices_only_carry_model_preferences() {
    let prefs = serde_json::json!({"agentOptions":{"antigravity":{"model":"gemini-4-neon","options":{"mode":"turbo"},"byModel":{"gemini-4-neon":{"thought_level":"high"}}}}});
    let mut opts = BTreeMap::from([("agent".into(), "agy".into())]);
    assert_eq!(
        child_target("codex", &mut opts, false, &prefs).unwrap(),
        "antigravity"
    );
    assert_eq!(opts["model"], "gemini-4-neon");
    assert_eq!(opts["thought_level"], "high");
    assert_eq!(opts["mode"], "plan");
}
