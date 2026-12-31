use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::Path,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use arco_agent_api::{
    AgentError, ItemDraft, Result, Session, SessionEvent, StartRequest, Transcript,
};
use arco_proto::{rpc::*, *};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex as AsyncMutex, mpsc};

use crate::{Core, bad_request, internal, live_index, not_found, now, page_limit};

pub(crate) mod side_chat;

const DORMANT_THREADS: usize = 64;

use crate::transcript::{
    budget::item_heap,
    handoff::{handoff_item, project_handoff},
    message_text,
    page::page_item,
    search::MessageSearch,
};

// Codex signals Received synchronously. Leave asynchronous ACP responses
// with the existing listener, including its rejection notification path.
fn take_ready_reply(
    slot: &mut Option<tokio::sync::mpsc::UnboundedReceiver<arco_agent_api::SubmissionReply>>,
    id: &str,
) -> Option<Option<arco_agent_api::SubmissionReply>> {
    let rx = slot.as_mut()?;
    if !rx.is_closed() {
        return None;
    }
    if !rx.is_empty()
        && !id
            .split_once(':')
            .is_some_and(|(agent, _)| crate::history::is_codex(agent))
    {
        return None;
    }
    let reply = rx.try_recv().ok();
    *slot = None;
    Some(reply)
}

/// A dormant thread unused for this long is dropped; reopening it reads its history again.
const DORMANT_IDLE: Duration = Duration::from_secs(90);
const DORMANT_BYTES: usize = 16 << 20;
// Account separately for the allocated item slots and the ID index.
const INDEX_ENTRY_BYTES: usize = std::mem::size_of::<(String, usize)>() + 1;
const RETAINED_EVENTS: usize = 256;
/// They cover the moment between a client's snapshot and its subscription, so a few pictures are
/// enough.
const RETAINED_EVENT_BYTES: usize = 8 << 20;
const RETAINED_SENDS: usize = 256;
const INDEX_TEXT_IDLE: Duration = Duration::from_millis(500);
static NEXT_FAILURE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn is_active_summary(thread: &ThreadSummary) -> bool {
    matches!(
        thread.status,
        ThreadStatus::Running | ThreadStatus::AwaitingInput
    ) || (thread.status == ThreadStatus::Error && thread.unseen_failure_id.is_some())
}

/// Whether a child session needs the user and not its parent: it asks something, or a turn failed
/// that the user began.
pub(crate) fn needs_user(child: &ThreadSummary) -> bool {
    let began = child.last_turn.as_ref().is_some_and(|turn| turn.for_user);
    let own = |parent: &ThreadParent| parent.delegated && (parent.call_id.is_none() || began);
    child.status == ThreadStatus::AwaitingInput
        || child.unseen_failure_id.is_some() && child.parent.as_ref().is_some_and(own)
}

/// A snapshot for explicit desktop quit. Never include command lines, message
/// bodies, credentials or paths in process descriptions.
#[derive(Debug, PartialEq, Eq)]
pub enum ExitWork {
    Running(String),
    AwaitingInput(String),
    Queued(String, usize),
    SideQuestions(String, usize),
    Background {
        agent: String,
        pid: Option<u32>,
        count: Option<usize>,
    },
}

#[derive(Default)]
pub(crate) struct Sessions(Mutex<HashMap<String, Arc<Thread>>>);

pub(crate) struct Thread {
    pub(crate) operations: AsyncMutex<()>,
    pub(crate) route_gate: tokio::sync::RwLock<()>,
    pub(crate) reservation: Arc<std::sync::atomic::AtomicU8>,
    pub(crate) cancel_route: tokio::sync::watch::Sender<u64>,
    state: Mutex<Timeline>,
    core: Weak<Core>,
    index_writer: Mutex<live_index::Cache>,
    raw_save: Arc<Mutex<crate::home::RawSave>>,
}

struct SteerQueueGuard<'a>(&'a Thread);

impl Drop for SteerQueueGuard<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        state.steering_queue = None;
        state.wake_route_if_ready();
    }
}

struct Timeline {
    route_waiter: Weak<tokio::sync::Notify>,
    relay: relay_actions::Guards,
    summary: ThreadSummary,
    session: Option<Arc<dyn Session>>,
    generation: u64,
    last_activity: Instant,
    last_access: Instant,
    raw_saved_at: Option<Instant>,
    status: ThreadStatus,
    pending: HashMap<String, usize>,
    suggested_reply: Option<String>,
    suggested_answer: Option<RequestResolution>,
    suggestion_progress: bool,
    no_suggestion: HashSet<String>,
    subscribers: usize,
    queue: VecDeque<QueuedMessage>,
    managed: bool,
    queue_ops: HashMap<String, i64>,
    steering_queue: Option<String>,
    /// A queued message could not be sent, or the session closed with messages queued. The queue
    /// then waits for the user's next send instead of sending on its own.
    queue_held: bool,
    queue_stopped: bool,
    /// The conversation was stopped, which holds the queue as well. What the user sends next goes
    /// before it then, and nothing else has to wait for it.
    queue_rests: bool,
    /// What the user said during a turn, and whether they stopped it.
    guidance: queue::Guidance,
    queue_seq: u64,
    accepted_sends: VecDeque<(String, String)>,
    options: Vec<ConfigOption>,
    commands: Vec<SlashCommand>,
    usage: ThreadUsage,
    // Forking needs a stable fallback until the agent returns its own history.
    // Share the whole vector only for that interval; entries remain contiguous.
    items: Arc<Vec<Item>>,
    paged_history: bool,
    /// `items` come from the copy Arco kept; the agent has not said yet what changed since.
    unconfirmed: bool,
    history_view: Option<Arc<dyn arco_agent_api::HistoryView>>,
    by_id: HashMap<String, usize>,
    seq: u64,
    history_since: u64,
    events: recent_events::RecentEvents,
    children: HashMap<String, Vec<String>>,
    child_activity: HashMap<String, child_activity::Activity>,
    /// Children that ended during the running turn, with the position of the item before that.
    unread_children: Vec<(String, ChildTurnResult, usize)>,
    /// Messages that a child was given and that its own history does not hold yet.
    passed_on: Vec<String>,
    /// Set while the session of its parent tells this conversation what the child does.
    following: Option<follow::Following>,
    /// Whether this session may start children. Without a session it says nothing.
    child_tools: child_tools::Allowance,
    /// Who started this conversation, and which ones it started.
    family: family::Family,
    /// What the agent of the parent asked of this conversation.
    asks: child_reports::Asks,
    /// What Arco itself has to say here. The user's own messages wait in `queue`.
    inbox: inbox::Inbox,
    native_children: HashMap<String, Vec<String>>,
    native_user_ids: HashMap<String, String>,
    confirmed_turn_ends: HashSet<String>,
    workflow_waiter: Weak<tokio::sync::Notify>,
    index_source: u64,
    index_pending: live_index::Pending,
    /// `options` came from the agent's session rather than a cache.
    options_live: bool,
    /// Options that the session reported with another value, until the saved choices follow.
    changed_options: Vec<String>,
    /// The access that held before the session began to plan.
    before_plan: Option<String>,
    /// The user answered a request of the session since its options last changed.
    user_resolved: bool,
    /// The option that left a plan with the session's last change of options.
    left_plan: Option<String>,
    history_reload_needed: bool,
    side_questions: usize,
    /// A live session added items since the timeline was last built from stored history.
    session_items: bool,
    /// `retained_bytes` for the `(seq, items.len())` it was computed at.
    size_cache: Option<((u64, usize), usize)>,
}

mod child_access;
#[cfg(test)]
pub(crate) use child_access::Caller;
mod child_activity;
mod child_choices;
mod child_manage;
mod child_news;
#[cfg(test)]
use child_news::ChildNews;
pub(crate) use child_news::KeptNews;
mod child_reports;
mod child_tools;
mod computer;
pub(crate) use child_tools::{ChildTools, PATH as CHILD_TOOLS_PATH};
mod family;
mod hosted_children;
mod inbox;
pub(crate) mod last_turn;
mod native_children;
#[cfg(test)]
pub(crate) use hosted_children::HostedCall;
mod relay_actions;

impl Sessions {
    pub(crate) fn get(&self, id: &str) -> Option<Arc<Thread>> {
        self.0.lock().unwrap().get(id).cloned()
    }

    pub(crate) fn forget(&self, id: &str) {
        self.0.lock().unwrap().remove(id);
    }

    fn insert(&self, thread: Arc<Thread>) -> Arc<Thread> {
        let unread = thread
            .core
            .upgrade()
            .map(|core| core.unread_completed())
            .unwrap_or_default();
        let id = thread.state.lock().unwrap().summary.id.clone();
        let mut threads = self.0.lock().unwrap();
        let thread = threads.entry(id).or_insert(thread).clone();
        let evicted = Self::trim(&mut threads, Instant::now(), &unread);
        drop(threads);
        drop(evicted);
        thread.check_failure();
        thread
    }

    /// Drops dormant threads, the least recently used first, so that at most `DORMANT_THREADS`
    /// stay, each used within `DORMANT_IDLE`, together holding at most `DORMANT_BYTES`. A thread
    /// is dormant when it has no session, nobody else holds it, nothing of it is only in memory
    /// and no device still shows its finished turn as unread. Runs at least every 5 seconds from
    /// `maintenance`.
    fn trim(
        threads: &mut HashMap<String, Arc<Thread>>,
        now: Instant,
        unread: &HashSet<String>,
    ) -> Vec<Arc<Thread>> {
        let mut evicted = Vec::new();
        let mut dormant = Vec::new();
        for (id, thread) in threads.iter() {
            let mut state = thread.state.lock().unwrap();
            if Arc::strong_count(thread) > 1
                || state.session.is_some()
                || state.holds_unsaved()
                || unread.contains(id)
            {
                // In use until now, so a thread a client just closed gets the full idle time.
                state.last_access = now;
            } else {
                dormant.push((state.last_access.max(state.last_activity), id.clone()));
            }
        }
        dormant.sort_unstable();
        let mut remaining = DORMANT_BYTES;
        let mut kept = 0;
        for (used, id) in dormant.into_iter().rev() {
            if kept < DORMANT_THREADS && now.saturating_duration_since(used) < DORMANT_IDLE {
                let bytes = threads[&id].state.lock().unwrap().retained_bytes();
                // A thread too large to cache on its own must not flush the LRU.
                if bytes <= remaining {
                    remaining -= bytes;
                    kept += 1;
                    continue;
                }
                if bytes <= DORMANT_BYTES {
                    // Preserve strict recency among individually eligible threads.
                    kept = DORMANT_THREADS;
                }
            }
            evicted.extend(threads.remove(&id));
        }
        evicted
    }

    pub(crate) async fn maintenance(&self, idle: Option<Duration>, core: &Core) {
        let actors = self.snapshot();
        if actors.is_empty() {
            return;
        }
        let mut tasks = tokio::task::JoinSet::new();
        for thread in actors.into_iter().filter(|thread| thread.is_live()) {
            tasks.spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(5), thread.maintain(idle)).await;
            });
        }
        while tasks.join_next().await.is_some() {}
        let unread = core.unread_completed();
        let evicted = {
            let mut threads = self.0.lock().unwrap();
            Self::trim(&mut threads, Instant::now(), &unread)
        };
        drop(evicted);
    }

    pub(crate) fn snapshot(&self) -> Vec<Arc<Thread>> {
        self.0.lock().unwrap().values().cloned().collect()
    }

    /// The index writer may still be committing a start, resume or failure.
    /// Select candidates from current state, then check visibility in the catalog.
    pub(crate) fn active_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        for actor in self.snapshot() {
            let state = actor.state.lock().unwrap();
            if is_active_summary(&state.summary) {
                ids.push(state.summary.id.clone());
            }
            // The agent runs these in this session, so they have none of their own.
            let agent = state.summary.agent_id.as_str();
            let children = state.working_children().into_iter();
            ids.extend(children.map(|child| [agent, ":", &child].concat()));
        }
        ids
    }

    pub(crate) fn forget_cli_options(&self, id: &str) {
        for thread in self.snapshot() {
            let mut state = thread.state.lock().unwrap();
            if state.summary.agent_id == id && state.session.is_none() {
                state.options.clear();
                state.options_live = false;
                state.commands.clear();
            }
        }
    }

    pub(crate) fn agent_busy(&self, id: &str) -> bool {
        self.snapshot().into_iter().any(|thread| {
            let state = thread.state.lock().unwrap();
            if state.summary.agent_id != id {
                return false;
            }
            if state.is_busy()
                || thread.reservation.load(Ordering::Acquire) != 0
                || thread.operations.try_lock().is_err()
            {
                return true;
            }
            let live = state.session.is_some();
            drop(state);
            live && thread.background_work() > 0
        })
    }

    pub(crate) async fn prepare_cli_switch(&self, id: &str) -> Result<bool> {
        let threads = self.snapshot();
        let mut idle = Vec::new();
        for thread in &threads {
            {
                let state = thread.state.lock().unwrap();
                if state.summary.agent_id != id {
                    continue;
                }
                if state.is_busy() || thread.reservation.load(Ordering::Acquire) != 0 {
                    return Ok(false);
                }
                if state.session.is_none() {
                    continue;
                }
            }
            let Ok(operation) = thread.operations.try_lock() else {
                return Ok(false);
            };
            if thread.background_work() > 0 {
                return Ok(false);
            }
            idle.push((thread, operation));
        }
        for (thread, _guard) in idle {
            thread
                .release_inner(
                    false,
                    Some(Duration::ZERO),
                    lifecycle::Leftover::KeepWork,
                    "CLI switch",
                )
                .await?;
        }
        Ok(!self.has_live(id))
    }

    /// Ends the conversations of an agent that have nothing left to do. The next message starts
    /// each of them again.
    pub(crate) async fn release_idle(&self, id: &str) {
        for thread in self.snapshot() {
            if thread.state.lock().unwrap().summary.agent_id != id {
                continue;
            }
            let Ok(_operation) = thread.operations.try_lock() else {
                continue;
            };
            // One with work in the background stays, and says so in its own time.
            let keep = lifecycle::Leftover::KeepWork;
            let _ = thread
                .release_inner(false, Some(Duration::ZERO), keep, "account change")
                .await;
        }
    }

    pub(crate) fn has_live(&self, agent_id: &str) -> bool {
        self.0.lock().unwrap().iter().any(|(id, thread)| {
            id.split_once(':')
                .is_some_and(|(agent, _)| agent == agent_id)
                && thread.state.lock().unwrap().session.is_some()
        })
    }

    pub(crate) fn routing_busy(&self) -> bool {
        self.snapshot().into_iter().any(|thread| {
            thread.reservation.load(Ordering::Acquire) != 0
                || thread.route_gate.try_write().is_err()
                || thread.operations.try_lock().is_err()
        })
    }

    pub(crate) fn exit_work(&self) -> Vec<ExitWork> {
        let mut work = Vec::new();
        let mut seen = HashSet::new();
        for thread in self.snapshot() {
            let (session, agent) = {
                let state = thread.state.lock().unwrap();
                state.collect_exit_work(&mut work);
                let Some(session) = &state.session else {
                    continue;
                };
                (session.clone(), state.summary.agent_id.clone())
            };
            // Codex and ACP can have many sessions attached to the same runtime.
            // Inspect its job only once, outside all session locks.
            let pid = session.runtime_pid();
            if pid.is_some_and(|id| !seen.insert(id)) {
                continue;
            }
            let count = session.exit_background_count();
            if count != Some(0) {
                work.push(ExitWork::Background { agent, pid, count });
            }
        }
        work
    }

    pub(crate) fn has_active_work(&self) -> bool {
        self.snapshot().into_iter().any(|thread| {
            let busy = thread.state.lock().unwrap().has_work();
            busy || thread.background_processes() > 0
        })
    }

    pub(crate) fn has_open(&self, agent_id: &str) -> bool {
        self.0.lock().unwrap().iter().any(|(id, thread)| {
            Arc::strong_count(thread) > 1
                && id
                    .split_once(':')
                    .is_some_and(|(agent, _)| agent == agent_id)
        })
    }
}

mod creation;
mod opening;

struct SideQuestion<'thread>(&'thread Thread);

impl Drop for SideQuestion<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        state.side_questions -= 1;
        state.wake_route_if_ready();
        state.last_activity = Instant::now();
    }
}

mod attachment;
mod choices;
mod controls;
mod events;
mod follow;
mod indexing;
mod lifecycle;
mod paging;
mod queue;
mod recent_events;
mod rollback;
mod snapshot;
mod submission;
mod takeover;
mod wire_log;

fn raw_prefix_len(entries: &[RawEntry]) -> usize {
    if !entries
        .first()
        .is_some_and(|entry| entry.direction == RawDirection::Spawn)
    {
        return 0;
    }
    let mut prefix = 1;
    let mut initialize = None;
    for entry in entries.iter().skip(1).take(3) {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&entry.text) else {
            break;
        };
        match value["method"].as_str() {
            Some("initialize") => initialize = value.get("id").cloned(),
            Some("initialized") => {}
            None if initialize.as_ref().is_some_and(|id| id == &value["id"]) => {}
            _ => break,
        }
        prefix += 1;
    }
    prefix
}

mod replay;
mod retention;
mod updates;

fn split_id(id: &str) -> Result<(&str, &str)> {
    id.split_once(':')
        .filter(|(agent, native)| !agent.is_empty() && !native.is_empty())
        .ok_or_else(|| bad_request("Expected a thread id of the form agent:native-id"))
}

fn remove_incompatible_option(thread_id: &str, options: &mut BTreeMap<String, String>, id: &str) {
    if !thread_id
        .split_once(':')
        .is_some_and(|(agent, _)| crate::history::is_codex(agent))
    {
        return;
    }
    match id {
        "permissions" => options.remove("sandbox"),
        "sandbox" => options.remove("permissions"),
        _ => None,
    };
}

fn rollback_reload_error(error: AgentError) -> AgentError {
    AgentError::new(
        ErrorCode::DeliveryUnknown,
        format!(
            "Conversation was rolled back, but history reload failed: {}",
            error.message
        ),
    )
}

pub(crate) fn new_summary(
    agent_id: &str,
    native_id: &str,
    title: String,
    cwd: Option<String>,
) -> ThreadSummary {
    let timestamp = now();
    let mut summary = ThreadSummary {
        id: format!("{agent_id}:{native_id}"),
        agent_id: agent_id.into(),
        native_id: native_id.into(),
        title,
        preview: None,
        cwd,
        created_at: Some(timestamp),
        updated_at: timestamp,
        source: ThreadSource::Arco,
        origin: None,
        status: ThreadStatus::Idle,
        unseen_failure_id: None,
        can_accept_direct_input: None,
        parent_led: false,
        after_answer: None,
        last_turn: None,
        live: false,
        resumable: true,
        parent: None,
        child_count: 0,
        model: None,
        archived: false,
        pinned: false,
        internal: false,
    };
    summary.internal = crate::storage::classified(&summary);
    summary
}

#[cfg(test)]
impl Sessions {
    pub(crate) fn insert_test_status(&self, core: &Arc<Core>, id: &str, status: ThreadStatus) {
        let mut summary = new_summary("codex", id, id.into(), None);
        summary.status = status;
        let state = Timeline::new(summary);
        self.insert(Arc::new(Thread::new(core, state)));
    }
}

#[cfg(test)]
#[path = "option_restore_tests.rs"]
mod option_restore_tests;

#[cfg(test)]
mod tests;
