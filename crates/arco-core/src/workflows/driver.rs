//! One waiter per dispatched workflow turn. No global session event subscriber.
use super::*;
use crate::sessions::Thread;
use arco_agent_api::SubmissionReply;
use arco_proto::{ThreadStatus, rpc::WorkflowRemedy};
use engine::Guard;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use tokio::sync::{Notify, mpsc::UnboundedReceiver};

pub(super) struct Job {
    context: bool,
    cancelled: Arc<AtomicBool>,
    wake: Arc<Notify>,
    /// The write reservation of a team message: 3 while it may go out, 4 once the adapter wrote
    /// it, 5 when a stop came first. Adapters claim it right before they write.
    reservation: Arc<AtomicU8>,
    /// Which delivery this is, unique in the process. See `Book::deliveries`.
    delivery: u64,
    /// A receipt of this delivery is still to come; it removes the number when it settles.
    awaits: AtomicBool,
}

impl Default for Job {
    fn default() -> Self {
        static DELIVERIES: AtomicU64 = AtomicU64::new(1);
        Self {
            context: false,
            cancelled: Default::default(),
            wake: Default::default(),
            reservation: Arc::new(AtomicU8::new(3)),
            delivery: DELIVERIES.fetch_add(1, Ordering::Relaxed),
            awaits: AtomicBool::new(false),
        }
    }
}

impl Job {
    pub(super) fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        // A message not yet written stays unwritten.
        let _ = self
            .reservation
            .compare_exchange(3, 5, Ordering::AcqRel, Ordering::Acquire);
        self.wake.notify_one();
    }
}

tokio::task_local! {
    /// Set while a team step's message goes out. Such a message is written now, through the
    /// checked single submission, or not at all: it never waits in the session's queue, where it
    /// would lose its checks and could be completed by an earlier turn.
    pub(crate) static TEAM_WRITE: ();
}

/// Whether the current write belongs to a team step.
pub(crate) fn team_write() -> bool {
    TEAM_WRITE.try_with(|_| ()).is_ok()
}

type Key = (String, String);

/// A receipt the agent will give later for a team message.
type Receipt = Option<UnboundedReceiver<SubmissionReply>>;

enum Update {
    /// The session exists. `true` while the agent has not yet confirmed taking the task.
    Started(String, bool),
    /// The session took the message. `true` while the agent has not yet confirmed it.
    Sent(bool),
    Status(ThreadStatus),
    Idle,
    /// The last answer of the turn, and all of its final answers for a coordinator's plan.
    Completed(
        String,
        Option<String>,
        Option<arco_proto::rpc::TeamEvidence>,
        arco_proto::rpc::WorkflowMetrics,
    ),
    Failed(AgentError),
    /// A team step's settings changed before the write. Nothing was sent.
    Drift(Vec<arco_proto::rpc::WorkflowSettingDrift>),
}

/// A team write refused before anything reached the agent.
enum Refusal {
    Error(AgentError),
    Drift(Vec<arco_proto::rpc::WorkflowSettingDrift>),
}

impl From<AgentError> for Refusal {
    fn from(error: AgentError) -> Self {
        Self::Error(error)
    }
}

/// The live value of `id`, with Codex's two names for its sandbox treated as one.
fn live_value<'o>(
    agent: &str,
    live: &'o [arco_proto::ConfigOption],
    id: &str,
) -> Option<&'o arco_proto::ConfigOption> {
    if let Some(option) = live.iter().find(|o| o.id == id) {
        return Some(option);
    }
    if arco_proto::harness_of(agent) != "codex" {
        return None;
    }
    let other = match id {
        "sandbox" => "permissions",
        "permissions" => "sandbox",
        _ => return None,
    };
    live.iter().find(|o| o.id == other)
}

fn same_value(id: &str, agreed: &str, live: &arco_proto::ConfigOption) -> bool {
    // Only live_value's Codex fallback can return a different option ID.
    // A custom profile named "read-only" is distinct from both built-in spellings.
    let current = live.current_value.as_str();
    match (id, live.id.as_str()) {
        ("sandbox", "permissions") => crate::access::codex_profile(agreed) == Some(current),
        ("permissions", "sandbox") => crate::access::codex_profile(current) == Some(agreed),
        _ => agreed == current,
    }
}

/// The agreed settings that `live` does not hold, and Arco's child tools if they are on. With
/// `strict`, a setting the session does not report counts too: a live session reports what it
/// runs with. Before reattaching, the remembered options may be incomplete, so only values that
/// differ count; the adapter checks the live session again right before it writes.
pub(super) fn drift(
    step: &str,
    guard: &Guard,
    live: &[arco_proto::ConfigOption],
    strict: bool,
) -> Vec<arco_proto::rpc::WorkflowSettingDrift> {
    let mut found = Vec::new();
    for (id, agreed) in &guard.settings {
        if id == arco_proto::CHILD_SESSIONS_OPTION {
            continue;
        }
        match live_value(&guard.agent, live, id) {
            Some(option) if same_value(id, agreed, option) => {}
            Some(option) => found.push(arco_proto::rpc::WorkflowSettingDrift {
                step_id: step.into(),
                setting: option.name.clone(),
                agreed: Some(agreed.clone()),
                current: Some(option.current_value.clone()),
            }),
            None if strict => found.push(arco_proto::rpc::WorkflowSettingDrift {
                step_id: step.into(),
                setting: id.clone(),
                agreed: Some(agreed.clone()),
                current: None,
            }),
            None => {}
        }
    }
    // A missing preview dimension is never consent to a live full-access default.
    // Only the live menu can distinguish the two meanings of Magpie's shared ID.
    if strict && found.is_empty() {
        match harness_of(&guard.agent) {
            "magpie" => {
                let agreed = guard.magpie_full_access
                    && guard
                        .settings
                        .get("mode")
                        .is_some_and(|v| v == "full-access");
                let current = crate::access::magpie_full_access(live);
                let ambiguous = live
                    .iter()
                    .any(|o| o.id == "mode" && o.current_value == "full-access")
                    && crate::access::magpie_full_choice(live).is_none();
                if ambiguous || current != agreed {
                    let label = |full| {
                        if full {
                            "Full Access"
                        } else {
                            "Full Access unconfirmed"
                        }
                    };
                    found.push(arco_proto::rpc::WorkflowSettingDrift {
                        step_id: step.into(),
                        setting: "mode".into(),
                        agreed: Some(label(agreed).into()),
                        current: Some(label(current).into()),
                    });
                }
            }
            "codex"
                if crate::access::Access::of(&guard.agent, live)
                    == Some(crate::access::Access::Everything) =>
            {
                for option in live.iter().filter(|o| {
                    matches!(o.id.as_str(), "sandbox" | "permissions" | "approvalPolicy")
                }) {
                    if !team::covers(&guard.agent, &guard.settings, &option.id) {
                        found.push(arco_proto::rpc::WorkflowSettingDrift {
                            step_id: step.into(),
                            setting: option.name.clone(),
                            agreed: None,
                            current: Some(option.current_value.clone()),
                        });
                    }
                }
            }
            _ => {}
        }
    }
    // Arco's child tools stay off in a team, whatever the session says.
    if let Some(option) = live
        .iter()
        .find(|o| o.id == arco_proto::CHILD_SESSIONS_OPTION)
        && option.current_value != "disabled"
    {
        found.push(arco_proto::rpc::WorkflowSettingDrift {
            step_id: step.into(),
            setting: option.name.clone(),
            agreed: Some("disabled".into()),
            current: Some(option.current_value.clone()),
        });
    }
    found
}

/// What the session must still be before a team message is written to it. Adapters run this
/// right before they write, after any reattachment, and tell a starting session the agreed
/// values once more.
fn team_rule(step: &str, guard: &Guard, core: std::sync::Weak<Core>) -> arco_agent_api::AccessRule {
    let (step, guard) = (step.to_owned(), guard.clone());
    let antigravity = harness_of(&guard.agent) == "antigravity";
    Arc::new(move |live: &[arco_proto::ConfigOption]| {
        // A sign-in can change while ACP starts or reattaches, even when there is no
        // explicit model and therefore no WriteTarget. Never try to repair an identity.
        if antigravity
            && let Err(error) = core
                .upgrade()
                .ok_or_else(|| bad_request("The team is no longer available."))
                .and_then(|core| core.check_identity(&guard, &guard.agent))
        {
            return Some(arco_agent_api::Excess {
                what: error.message,
                change: Vec::new(),
            });
        }
        let found = drift(&step, &guard, live, true);
        let what: Vec<String> = found
            .iter()
            .map(|d| {
                format!(
                    "{}: {} → {}",
                    d.setting,
                    d.agreed.as_deref().unwrap_or("-"),
                    d.current.as_deref().unwrap_or("?")
                )
            })
            .collect();
        if what.is_empty() {
            return None;
        }
        let change = guard
            .settings
            .iter()
            .filter(|(id, value)| {
                // Codex can acknowledge a settings update before it reports the effective
                // sandbox. Do not replace a conflicting start reply with that acknowledgement.
                if harness_of(&guard.agent) == "codex"
                    && matches!(id.as_str(), "permissions" | "sandbox" | "approvalPolicy")
                {
                    return false;
                }
                live_value(&guard.agent, live, id)
                    .is_none_or(|option| !same_value(id, value, option))
            })
            .map(|(id, value)| (id.clone(), value.clone()))
            .collect();
        Some(arco_agent_api::Excess {
            what: what.join(", "),
            change,
        })
    })
}

/// The checks a team message carries to the adapter: the agreed settings, the stop of its job
/// and, where one was agreed, the model.
fn team_trace(
    core: &Arc<Core>,
    step: &str,
    guard: &Guard,
    job: &Job,
) -> Arc<arco_agent_api::SubmissionTrace> {
    let trace = Arc::new(arco_agent_api::SubmissionTrace::default());
    let _ = trace
        .access
        .set(team_rule(step, guard, Arc::downgrade(core)));
    let _ = trace.reservation.set(job.reservation.clone());
    if let Some(model) = guard.settings.get("model") {
        let _ = trace.target.set(arco_agent_api::WriteTarget {
            agent: guard.agent.clone(),
            account: guard.account.clone(),
            model: model.clone(),
        });
    }
    trace
}

/// What an agent that confirms submissions later said right away. `None` means the receipt is
/// still to come; `Some(())` that the message was taken.
fn early_receipt(rx: &mut UnboundedReceiver<SubmissionReply>) -> Result<Option<()>> {
    match rx.try_recv() {
        Ok(SubmissionReply::Received) => Ok(Some(())),
        Ok(SubmissionReply::Rejected) => Err(AgentError::new(
            ErrorCode::BadRequest,
            "The agent refused the message",
        )),
        Ok(SubmissionReply::Unknown) => Err(AgentError::new(
            ErrorCode::DeliveryUnknown,
            "The agent did not confirm the message. Check its history.",
        )),
        // No receipt mechanism, or one that ended without a word: taken.
        Err(_) if rx.is_closed() => Ok(Some(())),
        Err(_) => Ok(None),
    }
}

impl Core {
    pub(super) fn launch(self: &Arc<Self>, book: &mut Book, run: &WorkflowRun, effect: Effect) {
        let step = match &effect {
            Effect::Start { step, .. } | Effect::Send { step, .. } => step,
        };
        let key = (run.id.clone(), step.clone());
        let context = run
            .team
            .as_ref()
            .and_then(|t| t.context_messages)
            .is_some_and(|n| n > 0)
            && (matches!(&effect, Effect::Start { .. })
                || run.steps.iter().any(|s| {
                    s.step_id == *step
                        && s.rounds == 1
                        && s.result.is_none()
                        && s.pending_message.is_some()
                }));
        let job = Arc::new(Job {
            context,
            ..Default::default()
        });
        let check = evidence::Check::for_step(run, step, book, job.cancelled.clone());
        book.deliveries.insert(key.clone(), job.delivery);
        book.jobs.insert(key.clone(), job.clone());
        let core = self.clone();
        tokio::spawn(async move {
            core.drive_step(&key, &job, effect, check).await;
            let mut book = core.workflows.book.lock().unwrap();
            if book
                .jobs
                .get(&key)
                .is_some_and(|old| Arc::ptr_eq(old, &job))
            {
                book.jobs.remove(&key);
                core.workflows.stopped.notify_all();
            }
            // No receipt will come for this delivery: its number goes. One that is watched stays
            // until its receipt, which may come after a stop.
            if !job.awaits.load(Ordering::Acquire)
                && book.deliveries.get(&key) == Some(&job.delivery)
            {
                book.deliveries.remove(&key);
            }
        });
    }

    /// Identity and account of a team step, checked before every task-bearing write.
    fn check_identity(&self, guard: &Guard, agent: &str) -> Result<()> {
        if agent != guard.agent {
            return Err(bad_request(
                "The step's session belongs to another agent. Review the team again.",
            ));
        }
        match self.team_target_account(agent) {
            Some(account) if account == guard.account => Ok(()),
            Some(_) => Err(bad_request(
                "The agent is signed in to another account than the one confirmed for this run.",
            )),
            None => Err(bad_request(
                "The agent is not available or needs to sign in again.",
            )),
        }
    }

    async fn deliver(
        self: &Arc<Self>,
        key: &Key,
        job: &Job,
        effect: Effect,
    ) -> std::result::Result<(Arc<Thread>, usize, Update, Receipt), Refusal> {
        let step = key.1.as_str();
        let mut effect = effect;
        if job.context {
            let core = self.clone();
            let id = key.0.clone();
            effect = tokio::task::spawn_blocking(move || -> Result<Effect> {
                let (Effect::Start { text, .. } | Effect::Send { text, .. }) = &mut effect;
                reports::attach_context(&core.home, &id, text)?;
                Ok(effect)
            })
            .await
            .map_err(internal)??;
        }
        match effect {
            Effect::Start {
                agent,
                cwd,
                mut options,
                text,
                guard,
                ..
            } => {
                if let Some(guard) = &guard {
                    // The settings were resolved when the user confirmed them. Only check them.
                    self.check_identity(guard, &agent)?;
                } else {
                    self.workflow_access(&agent, &cwd, &mut options).await?;
                }
                if job.cancelled() {
                    return Err(bad_request("Step stopped").into());
                }
                // A step is over with its turn. A child that it did not wait for would start another.
                options
                    .entry(arco_proto::CHILD_SESSIONS_OPTION.into())
                    .or_insert_with(|| "disabled".into());
                let params = ThreadStartParams {
                    parent_id: None,
                    agent_id: agent,
                    cwd,
                    options,
                    content: vec![ContentBlock::Text { text }],
                    client_message_id: None,
                    recover_only: None,
                };
                let start = self.start_session_for(params, false, Some(&job.wake), guard.is_some());
                let Some(guard) = guard else {
                    let (summary, actor) = start.await?;
                    return Ok((actor, 0, Update::Started(summary.id, false), None));
                };
                // A team start goes out once and is never replayed after an auth refresh. The
                // adapter checks the started session against the agreed settings before the task
                // is written, and a stop that comes first keeps the task unwritten.
                let trace = team_trace(self, step, &guard, job);
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
                let start = arco_agent_api::SUBMISSION_REPLY.scope(tx, start);
                let start = arco_agent_api::SUBMISSION_TRACE.scope(trace, start);
                let (summary, actor) = TEAM_WRITE.scope((), start).await?;
                match rx.try_recv() {
                    Ok(SubmissionReply::Received) => {
                        Ok((actor, 0, Update::Started(summary.id, false), None))
                    }
                    Err(_) if rx.is_closed() => {
                        Ok((actor, 0, Update::Started(summary.id, false), None))
                    }
                    // Watched once the step records that it waits for it.
                    Err(_) => Ok((actor, 0, Update::Started(summary.id, true), Some(rx))),
                    // The session exists. What the agent said about the task decides the step.
                    Ok(reply) => {
                        self.record(key, Update::Started(summary.id, true)).await;
                        let (core, key, delivery) = (self.clone(), key.clone(), job.delivery);
                        let _ = tokio::task::spawn_blocking(move || {
                            core.take_receipt(&key, delivery, Some(reply))
                        })
                        .await;
                        Err(
                            AgentError::new(ErrorCode::Busy, "The agent did not take the task")
                                .into(),
                        )
                    }
                }
            }
            Effect::Send {
                thread,
                text,
                guard,
                ..
            } => {
                let actor = self.thread(&thread).await?;
                if job.cancelled.load(Ordering::Acquire) {
                    return Err(bad_request("Step stopped").into());
                }
                let Some(guard) = guard else {
                    let first = actor.send_workflow(text, &job.cancelled, &job.wake).await?;
                    return Ok((actor, first, Update::Sent(false), None));
                };
                let agent = actor.workflow_agent();
                self.check_identity(&guard, &agent)?;
                let live = actor.confirmed_options();
                let found = drift(step, &guard, &live, false);
                if !found.is_empty() {
                    return Err(Refusal::Drift(found));
                }
                // The adapter checks the agreed settings and model again after any reattachment,
                // right before it writes. The message goes out once, with no retry after an auth
                // refresh, and never into the session's queue.
                let trace = team_trace(self, step, &guard, job);
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
                let written = Arc::new(Notify::new());
                let send = actor.send_workflow(text, &job.cancelled, &job.wake);
                let send = arco_agent_api::ARCO_MESSAGE.scope(written, send);
                let send = arco_agent_api::SUBMISSION_REPLY.scope(tx, send);
                let send = arco_agent_api::SUBMISSION_TRACE.scope(trace, send);
                let first = TEAM_WRITE.scope((), send).await?;
                let awaiting = early_receipt(&mut rx)?.is_none();
                Ok((actor, first, Update::Sent(awaiting), awaiting.then_some(rx)))
            }
        }
    }

    /// An agent that confirms a message after writing it, as ACP agents do with the reply to a
    /// prompt. A rejection keeps the text for an ordinary retry; an unknown outcome needs the
    /// user to check the agent's history. Either applies only while the step still waits for
    /// that message. Start it after the step recorded that it waits: a reply that comes first
    /// stays in the channel.
    fn watch_receipt(
        self: &Arc<Self>,
        key: &Key,
        delivery: u64,
        mut rx: UnboundedReceiver<SubmissionReply>,
    ) {
        let (core, key) = (self.clone(), key.clone());
        tokio::spawn(async move {
            let reply = rx.recv().await;
            let _ =
                tokio::task::spawn_blocking(move || core.take_receipt(&key, delivery, reply)).await;
        });
    }

    /// Applies the receipt of `delivery`, unless the step has had another message since.
    pub(super) fn take_receipt(
        self: &Arc<Self>,
        key: &Key,
        delivery: u64,
        reply: Option<SubmissionReply>,
    ) {
        let mut book = self.workflows.book.lock().unwrap();
        if book.deliveries.get(key) != Some(&delivery) {
            return;
        }
        // A delivery has one receipt: settled now, whatever it changes.
        book.deliveries.remove(key);
        let Ok(mut run) = self.read_run(&book, &key.0) else {
            return;
        };
        let mut m = Machine::new(&mut run, self.interface_language());
        if !m.receipt(&key.1, reply) {
            return;
        }
        m.refresh();
        let effects = m.effects;
        if let Err(e) = self.commit_run(&mut book, run, effects) {
            self.home
                .log(&format!("Workflow could not save a receipt: {}", e.message));
        }
    }

    async fn drive_step(
        self: &Arc<Self>,
        key: &Key,
        job: &Arc<Job>,
        effect: Effect,
        check: Option<evidence::Check>,
    ) {
        if job.cancelled.load(Ordering::Acquire) {
            return;
        }
        // Only a team's coordinator reads its plan from the whole turn; others take the last answer.
        let whole_turn = key.1 == arco_proto::rpc::TEAM_COORDINATOR
            && matches!(
                &effect,
                Effect::Start { guard: Some(_), .. } | Effect::Send { guard: Some(_), .. }
            );
        let started = std::time::Instant::now();
        let before = if let Some(gate) = &check {
            match gate.before().await {
                Ok(stamp) => stamp,
                Err(error) => {
                    self.record(key, Update::Failed(bad_request(error.message)))
                        .await;
                    return;
                }
            }
        } else {
            None
        };
        let (actor, first, initial, receipt) = match self.deliver(key, job, effect).await {
            Ok(v) => v,
            Err(Refusal::Error(e)) => {
                self.record(key, Update::Failed(e)).await;
                return;
            }
            Err(Refusal::Drift(found)) => {
                self.record(key, Update::Drift(found)).await;
                return;
            }
        };
        actor.watch_workflow_stop(first, &job.cancelled);
        let recorded = self.record(key, initial).await;
        if let Some(rx) = receipt {
            job.awaits.store(true, Ordering::Release);
            self.watch_receipt(key, job.delivery, rx);
        }
        if recorded {
            let mut last = ThreadStatus::Running;
            let mut idle_since = None;
            while !job.cancelled.load(Ordering::Acquire) {
                let (status, answer, usage) = actor.workflow_progress(first, &job.wake);
                if let Some(answer) = answer {
                    let whole = whole_turn.then(|| actor.workflow_turn(first));
                    let proof = if let Some(gate) = &check {
                        tokio::select! {
                            biased;
                            _ = async {while !job.cancelled(){ job.wake.notified().await; }} => return,
                            proof = gate.finish(before) => Some(proof),
                        }
                    } else {
                        None
                    };
                    let metrics = arco_proto::rpc::WorkflowMetrics {
                        elapsed_ms: started.elapsed().as_millis() as u64,
                        input: usage.as_ref().and_then(|v| v.input),
                        output: usage.as_ref().and_then(|v| v.output),
                    };
                    if self
                        .record(key, Update::Completed(answer, whole, proof, metrics))
                        .await
                    {
                        return;
                    }
                    break;
                }
                if status == ThreadStatus::Idle {
                    let deadline =
                        *idle_since.get_or_insert_with(|| tokio::time::Instant::now() + IDLE_CHECK);
                    if tokio::time::Instant::now() >= deadline {
                        if self.record(key, Update::Idle).await {
                            return;
                        }
                        break;
                    }
                    let _ = tokio::time::timeout_at(deadline, job.wake.notified()).await;
                    continue;
                }
                idle_since = None;
                if status != last {
                    if !self.record(key, Update::Status(status)).await {
                        break;
                    }
                    if status == ThreadStatus::Error {
                        return;
                    }
                    last = status;
                }
                job.wake.notified().await;
            }
        }
        // A stop may win while the provider is starting and no thread ID exists yet.
        let failed = match actor.interrupt_workflow(first).await {
            Err(error) => Some(error.message),
            Ok(()) => None,
        };
        let busy = failed.is_none()
            && tokio::time::timeout(IDLE_CHECK, async {
                while actor.workflow_cursor().is_err() {
                    actor.workflow_progress(first, &job.wake);
                    if actor.workflow_cursor().is_ok() {
                        break;
                    }
                    job.wake.notified().await;
                }
            })
            .await
            .is_err();
        if failed.is_some() || busy {
            self.still_running(key, failed).await;
        }
    }

    /// The step's session did not stop. Shown on the step, also when the whole run was stopped:
    /// the session's own stop then ends what goes on.
    async fn still_running(self: &Arc<Self>, key: &Key, error: Option<String>) {
        self.home.log(&format!(
            "Could not stop a workflow step: {}",
            error.as_deref().unwrap_or("still running")
        ));
        let core = self.clone();
        let (run, step) = key.clone();
        let _ = tokio::task::spawn_blocking(move || {
            core.apply(&run, |m| {
                m.still_running(&step, error.as_deref());
                Ok(())
            })
        })
        .await;
    }

    async fn record(self: &Arc<Self>, key: &Key, update: Update) -> bool {
        let core = self.clone();
        let key = key.clone();
        tokio::task::spawn_blocking(move || {
            let linked = match &update {
                Update::Started(id, _) => core.link_step(&key.0, &key.1, id),
                _ => Ok(()),
            };
            let mut book = core.workflows.book.lock().unwrap();
            if book
                .jobs
                .get(&key)
                .is_none_or(|job| job.cancelled.load(Ordering::Acquire))
            {
                let late_send = matches!(update, Update::Sent(false));
                // A slow start can return after stopStep. Keep the ID for resume and archive,
                // but never turn the stopped step back into a running one.
                if let Update::Started(id, awaiting) = update
                    && let Ok(mut run) = core.read_run(&book, &key.0)
                    && run
                        .steps
                        .iter()
                        .any(|s| s.step_id == key.1 && s.thread_id.is_none())
                {
                    Machine::new(&mut run, core.interface_language())
                        .with_reports(&core.home)
                        .started_late(&key.1, id, awaiting);
                    if let Err(e) = core.commit_run(&mut book, run.clone(), Vec::new()) {
                        // Without a file that names the session, only memory keeps Continue from
                        // starting a second one.
                        book.runs.insert(run.id.clone(), PublishedRun::new(run));
                        core.home.log(&format!(
                            "Could not record a stopped session: {}",
                            e.message
                        ));
                    }
                } else if late_send && let Ok(mut run) = core.read_run(&book, &key.0) {
                    // A message the agent confirmed after the step was stopped arrived: Continue
                    // goes on without it and without a confirmation of non-delivery.
                    let mut m =
                        Machine::new(&mut run, core.interface_language()).with_reports(&core.home);
                    if m.sent_late(&key.1) {
                        let _ = core.commit_run(&mut book, run, Vec::new());
                    }
                }
                return false;
            }
            let Some(mut run) = book.runs.get(&key.0).map(|r| r.run().clone()) else {
                return false;
            };
            let step = &key.1;
            let started = match &update {
                Update::Started(id, _) => Some(id.clone()),
                _ => None,
            };
            // The session has the message, or may have it. It never goes out again by itself.
            let spent = match &update {
                Update::Started(..) | Update::Sent(_) => true,
                Update::Failed(e) => !crate::conversation::proven_rejection(e.code),
                _ => false,
            };
            // A completed turn consumed its message, whether or not the completion is saved.
            let consumed = matches!(update, Update::Completed(..));
            // The session exists or took the message, but the agent has yet to confirm it.
            let awaiting = matches!(update, Update::Started(_, true) | Update::Sent(true));
            let mut m = Machine::new(&mut run, core.interface_language()).with_reports(&core.home);
            let terminal = !matches!(
                update,
                Update::Started(..)
                    | Update::Sent(_)
                    | Update::Status(ThreadStatus::Running | ThreadStatus::AwaitingInput)
            );
            match update {
                Update::Started(id, awaiting) => m.started(step, id, awaiting),
                Update::Sent(awaiting) => m.sent(step, awaiting),
                Update::Drift(found) => m.drifted(step, found),
                Update::Status(status) => {
                    m.status(step, status);
                }
                Update::Idle => {
                    let rounds = m
                        .run
                        .steps
                        .iter()
                        .find(|s| s.step_id == *step)
                        .map_or(0, |s| s.rounds);
                    m.idle_timeout(step, rounds);
                }
                Update::Completed(answer, whole, proof, metrics) => {
                    m.checked_turn(
                        step,
                        &answer,
                        whole.as_deref().unwrap_or(&answer),
                        proof,
                        metrics,
                    );
                }
                Update::Failed(e) => m.delivery_failed(step, &e.message, spent),
            }
            if terminal {
                book.jobs.remove(&key);
            }
            m.refresh();
            let effects = m.effects;
            if let Err(e) = linked.and_then(|_| core.commit_run(&mut book, run, effects)) {
                core.home
                    .log(&format!("Workflow could not save progress: {}", e.message));
                core.pause_unsaved(
                    &mut book, &key, started, spent, consumed, awaiting, &e.message,
                );
                return false;
            }
            true
        })
        .await
        .unwrap_or(false)
    }

    /// Pauses a step whose progress was not saved. The transition is dropped and nothing after it
    /// starts, but what the session already took stays known: Continue goes on in that session
    /// instead of delivering the same work again.
    fn pause_unsaved(
        self: &Arc<Self>,
        book: &mut Book,
        key: &Key,
        started: Option<String>,
        spent: bool,
        consumed: bool,
        awaiting: bool,
        error: &str,
    ) {
        let Some(mut run) = book.runs.get(&key.0).map(|r| r.run().clone()) else {
            return;
        };
        let team = run.team.is_some();
        if let Some(step) = run.steps.iter_mut().find(|s| s.step_id == key.1) {
            let started_now = started.is_some();
            if started_now {
                step.thread_id = started;
            }
            // A team keeps an unconfirmed write's text for a retry the user confirms, also when
            // the session exists but the agent has not confirmed the task. A turn that completed
            // had its message, so nothing of it goes out again.
            if consumed || (spent && (!team || (started_now && !awaiting))) {
                step.pending_message = None;
            }
        }
        let mut m = Machine::new(&mut run, self.interface_language());
        if consumed {
            m.delivered(&key.1);
        } else if team
            && spent
            && m.run
                .steps
                .iter()
                .any(|s| s.step_id == key.1 && s.pending_message.is_some())
        {
            m.unknown_delivery(&key.1);
        }
        m.attention(
            &key.1,
            WorkflowRemedy::Continue,
            format!("Could not save progress: {error}"),
        );
        m.refresh();
        // Continue waits until the driver has let go of the session.
        if let Some(job) = book.jobs.get(key) {
            job.cancel();
        }
        // The file can take this although the step before it failed, as when only the link of the
        // session was not saved. Otherwise the run stays in memory, also without an active step.
        if self.commit_run(book, run.clone(), Vec::new()).is_err() {
            run.updated_at = now().max(run.updated_at.saturating_add(1));
            let id = run.id.clone();
            let published = PublishedRun::new(run);
            self.broadcast(published.0.clone());
            book.runs.insert(id, published);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn option(id: &str, value: &str, name: &str) -> arco_proto::ConfigOption {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "category": "mode", "currentValue": value,
            "choices": [{"value": value, "name": name}]
        }))
        .unwrap()
    }

    #[test]
    fn magpie_mode_drift_cannot_be_repaired_by_reapplying_the_same_id() {
        for full in [false, true] {
            let guard = Guard {
                agent: "magpie".into(),
                account: None,
                settings: BTreeMap::from([("mode".into(), "full-access".into())]),
                magpie_full_access: full,
            };
            let rule = team_rule("step", &guard, Default::default());
            assert!(rule(&[option("mode", "full-access", "Unknown grant")]).is_some());
            for (name, live_full) in [("Workspace Access", false), ("Full Access", true)] {
                let live = [option("mode", "full-access", name)];
                let refusal = rule(&live);
                assert_eq!(refusal.is_some(), full != live_full);
                if let Some(refusal) = refusal {
                    assert!(refusal.change.is_empty());
                }
            }
        }
    }

    #[test]
    fn a_missing_dimension_cannot_authorize_full_access_on_start() {
        let mut guard = Guard {
            agent: "magpie".into(),
            account: None,
            settings: BTreeMap::new(),
            magpie_full_access: false,
        };
        let full = option("mode", "full-access", "Full Access");
        assert!(team_rule("step", &guard, Default::default())(&[full]).is_some());
        guard.agent = "codex".into();
        guard
            .settings
            .insert("approvalPolicy".into(), "never".into());
        let live = [
            option("permissions", ":danger-full-access", "Full access"),
            option("approvalPolicy", "never", "Never"),
        ];
        let refusal = team_rule("step", &guard, Default::default())(&live).unwrap();
        assert!(refusal.change.is_empty());
        guard
            .settings
            .insert("permissions".into(), ":read-only".into());
        let refusal = team_rule("step", &guard, Default::default())(&live).unwrap();
        assert!(refusal.change.is_empty());
        guard
            .settings
            .insert("permissions".into(), ":danger-full-access".into());
        assert!(team_rule("step", &guard, Default::default())(&live).is_none());
    }

    #[test]
    fn only_builtin_codex_profiles_match_the_legacy_sandbox() {
        for (id, value, other, alias) in [
            ("permissions", ":read-only", "sandbox", "read-only"),
            ("sandbox", "read-only", "permissions", ":read-only"),
        ] {
            let guard = Guard {
                agent: "codex".into(),
                account: None,
                settings: BTreeMap::from([(id.into(), value.into())]),
                magpie_full_access: false,
            };
            let rule = team_rule("step", &guard, Default::default());
            assert!(rule(&[option(other, alias, "Read only")]).is_none());
            assert!(rule(&[option("permissions", "read-only", "Custom")]).is_some());
        }
    }
}

impl Core {
    /// Reuse the saved brief and the guarded team launch, but give the session
    /// to the conversation's child directory. No workflow run or step link is saved.
    pub(crate) async fn start_specialist(
        self: &Arc<Self>,
        mut params: WorkflowStartParams,
    ) -> Result<arco_proto::ThreadSummary> {
        let Some(WorkflowTask::Team { team }) = params.task.take() else {
            return Err(bad_request("Missing specialist task"));
        };
        let Some(parent) = team
            .origin_thread_id
            .clone()
            .filter(|_| team.specialist_id.is_some())
        else {
            return Err(bad_request("Choose a specialist and a parent conversation"));
        };
        let (mut run, ceiling) = self.prepare_team(params, team).await?;
        let mut machine = Machine::new(&mut run, self.interface_language());
        machine.begin();
        let Some(Effect::Start {
            step,
            agent,
            cwd,
            options,
            text,
            guard: Some(guard),
        }) = machine.effects.pop().filter(|_| machine.effects.is_empty())
        else {
            return Err(bad_request("Expected one specialist"));
        };
        self.recheck_origin(&run, ceiling).await?;
        self.check_identity(&guard, &agent)?;
        let job = Job::default();
        let trace = team_trace(self, &step, &guard, &job);
        let params = ThreadStartParams {
            agent_id: agent,
            parent_id: Some(parent),
            cwd,
            options,
            content: vec![ContentBlock::Text { text }],
            client_message_id: None,
            recover_only: None,
        };
        let start = self.start_session_for(params, false, Some(&job.wake), true);
        let start = arco_agent_api::SUBMISSION_TRACE.scope(trace, start);
        let (summary, _) = TEAM_WRITE.scope((), start).await?;
        Ok(summary)
    }
}
