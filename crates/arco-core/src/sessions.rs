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
use tokio::sync::{Mutex as AsyncMutex, mpsc};

use crate::{Core, bad_request, internal, live_index, not_found, now, page_limit};

const DORMANT_THREADS: usize = 64;
pub(crate) const INLINE_OUTPUT_BYTES: usize = 8 * 1024;

/// Keep the source intact for later expansion. In particular, never clone a large
/// terminal string into a page only to discard it at the transport boundary.
pub(crate) fn page_item(item: &Item) -> Item {
    let ItemKind::ToolCall(tool) = &item.kind else {
        return item.clone();
    };
    if !matches!(
        tool.status,
        ToolStatus::Completed | ToolStatus::Failed | ToolStatus::Cancelled
    ) || !tool
        .content
        .iter()
        .any(|b| matches!(b,ToolContent::Terminal{output,..} if output.len()>INLINE_OUTPUT_BYTES))
    {
        return item.clone();
    }
    let content = tool
        .content
        .iter()
        .map(|block| match block {
            ToolContent::Terminal {
                command,
                cwd,
                output,
                exit_code,
                ..
            } if output.len() > INLINE_OUTPUT_BYTES => ToolContent::Terminal {
                command: command.clone(),
                cwd: cwd.clone(),
                output: String::new(),
                output_deferred: Some(true),
                exit_code: *exit_code,
            },
            other => other.clone(),
        })
        .collect();
    Item {
        id: item.id.clone(),
        ordinal: item.ordinal,
        turn_id: item.turn_id.clone(),
        ts: item.ts,
        kind: ItemKind::ToolCall(ToolCall {
            call_id: tool.call_id.clone(),
            kind: tool.kind,
            name: tool.name.clone(),
            title: tool.title.clone(),
            status: tool.status,
            input: tool.input.clone(),
            output: tool.output.clone(),
            content,
            locations: tool.locations.clone(),
            child_thread_ids: tool.child_thread_ids.clone(),
        }),
    }
}

/// A dormant thread unused for this long is dropped; reopening it reads its history again.
const DORMANT_IDLE: Duration = Duration::from_secs(90);
const DORMANT_BYTES: usize = 16 << 20;
// Account separately for the allocated item slots and the ID index.
const INDEX_ENTRY_BYTES: usize = std::mem::size_of::<(String, usize)>() + 1;
const RETAINED_EVENTS: usize = 256;
const RETAINED_SENDS: usize = 256;
const INDEX_TEXT_IDLE: Duration = Duration::from_millis(500);
static NEXT_FAILURE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn is_active_summary(thread: &ThreadSummary) -> bool {
    matches!(
        thread.status,
        ThreadStatus::Running | ThreadStatus::AwaitingInput
    ) || (thread.status == ThreadStatus::Error && thread.unseen_failure_id.is_some())
}

#[derive(Default)]
pub(crate) struct Sessions(Mutex<HashMap<String, Arc<Thread>>>);

pub(crate) struct Thread {
    operations: AsyncMutex<()>,
    state: Mutex<Timeline>,
    core: Weak<Core>,
    index_writer: Mutex<live_index::Cache>,
    raw_generation: Mutex<u64>,
}

struct SteerQueueGuard<'a>(&'a Thread);

impl Drop for SteerQueueGuard<'_> {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().steering_queue = None;
    }
}

struct Timeline {
    summary: ThreadSummary,
    session: Option<Arc<dyn Session>>,
    generation: u64,
    last_activity: Instant,
    last_access: Instant,
    raw_saved_at: Option<Instant>,
    status: ThreadStatus,
    pending: HashMap<String, usize>,
    queue: VecDeque<QueuedMessage>,
    steering_queue: Option<String>,
    /// A queued message could not be sent, or the session closed with messages queued. The queue
    /// then waits for the user's next send instead of sending on its own.
    queue_held: bool,
    queue_seq: u64,
    accepted_sends: VecDeque<(String, String)>,
    options: Vec<ConfigOption>,
    commands: Vec<SlashCommand>,
    usage: ThreadUsage,
    // Forking needs a stable fallback until the agent returns its own history.
    // Share the whole vector only for that interval; entries remain contiguous.
    items: Arc<Vec<Item>>,
    paged_history: bool,
    by_id: HashMap<String, usize>,
    seq: u64,
    history_since: u64,
    events: VecDeque<Arc<ServerEvent>>,
    children: HashMap<String, Vec<String>>,
    native_children: HashMap<String, Vec<String>>,
    native_user_ids: HashMap<String, String>,
    confirmed_turn_ends: HashSet<String>,
    index_source: u64,
    index_pending: live_index::Pending,
    /// `options` came from the agent's session rather than a cache.
    options_live: bool,
    history_reload_needed: bool,
    side_questions: usize,
    /// A live session added items since the timeline was last built from stored history.
    session_items: bool,
    /// `retained_bytes` for the `(seq, items.len())` it was computed at.
    size_cache: Option<((u64, usize), usize)>,
}

impl Sessions {
    pub(crate) fn get(&self, id: &str) -> Option<Arc<Thread>> {
        self.0.lock().unwrap().get(id).cloned()
    }

    fn forget(&self, id: &str) {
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
        Self::trim(&mut threads, Instant::now(), &unread);
        thread
    }

    /// Drops dormant threads, the least recently used first, so that at most `DORMANT_THREADS`
    /// stay, each used within `DORMANT_IDLE`, together holding at most `DORMANT_BYTES`. A thread
    /// is dormant when it has no session, nobody else holds it, nothing of it is only in memory
    /// and no device still shows its finished turn as unread. Runs at least every 5 seconds from
    /// `maintenance`.
    fn trim(threads: &mut HashMap<String, Arc<Thread>>, now: Instant, unread: &HashSet<String>) {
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
        let mut bytes = 0;
        let kept = dormant
            .iter()
            .rev()
            .take(DORMANT_THREADS)
            .take_while(|(used, id)| {
                if now.saturating_duration_since(*used) >= DORMANT_IDLE {
                    return false;
                }
                bytes += threads[id].state.lock().unwrap().retained_bytes();
                bytes <= DORMANT_BYTES
            })
            .count();
        for (_, id) in dormant.into_iter().rev().skip(kept) {
            threads.remove(&id);
        }
    }

    pub(crate) async fn maintenance(&self, idle: Option<Duration>, unread: &HashSet<String>) {
        let mut tasks = tokio::task::JoinSet::new();
        for thread in self
            .snapshot()
            .into_iter()
            .filter(|thread| thread.is_live())
        {
            tasks.spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(5), thread.maintain(idle)).await;
            });
        }
        while tasks.join_next().await.is_some() {}
        Self::trim(&mut self.0.lock().unwrap(), Instant::now(), unread);
    }

    pub(crate) fn snapshot(&self) -> Vec<Arc<Thread>> {
        self.0.lock().unwrap().values().cloned().collect()
    }

    /// The index writer may still be committing a start, resume or failure.
    /// Select candidates from current state, then check visibility in the catalog.
    pub(crate) fn active_ids(&self) -> Vec<String> {
        self.snapshot()
            .into_iter()
            .filter_map(|actor| {
                let state = actor.state.lock().unwrap();
                is_active_summary(&state.summary).then(|| state.summary.id.clone())
            })
            .collect()
    }

    pub(crate) fn has_live(&self, agent_id: &str) -> bool {
        self.0.lock().unwrap().values().any(|thread| {
            let state = thread.state.lock().unwrap();
            state.summary.agent_id == agent_id && state.session.is_some()
        })
    }

    pub(crate) fn has_active_work(&self) -> bool {
        self.snapshot().into_iter().any(|thread| {
            let busy = thread.state.lock().unwrap().has_work();
            busy || thread.background_processes() > 0
        })
    }

    pub(crate) fn has_open(&self, agent_id: &str) -> bool {
        self.0.lock().unwrap().values().any(|thread| {
            Arc::strong_count(thread) > 1
                && thread.state.lock().unwrap().summary.agent_id == agent_id
        })
    }
}

impl Core {
    pub async fn open_thread(
        self: &Arc<Self>,
        id: &str,
        limit: Option<u32>,
    ) -> Result<ThreadOpenResult> {
        Ok(self.open(id, limit).await?.0)
    }

    pub(crate) async fn open(
        self: &Arc<Self>,
        id: &str,
        limit: Option<u32>,
    ) -> Result<(ThreadOpenResult, Arc<Thread>)> {
        self.open_with_output(id, limit, false).await
    }

    pub(crate) async fn open_with_output(
        self: &Arc<Self>,
        id: &str,
        limit: Option<u32>,
        defer: bool,
    ) -> Result<(ThreadOpenResult, Arc<Thread>)> {
        self.check_thread_visible(id)?;
        let (mut snapshot, thread) = if let Some(paged) = self.open_paged(id, limit, defer).await? {
            paged
        } else {
            let thread = self.thread(id).await.inspect_err(|error| {
                self.home
                    .log(&format!("Opening {id} failed ({:?}): {error}", error.code));
            })?;
            (thread.snapshot_with_page(limit, None, defer), thread)
        };
        if !snapshot.thread.live {
            let (cached, _) = self.cached_thread_options(&snapshot.thread);
            snapshot.options = cached.options;
            snapshot.commands = cached.commands;
        }
        arco_agent_api::normalize_option_danger(&mut snapshot.options);
        Ok((snapshot, thread))
    }

    async fn open_paged(
        self: &Arc<Self>,
        id: &str,
        limit: Option<u32>,
        defer: bool,
    ) -> Result<Option<(ThreadOpenResult, Arc<Thread>)>> {
        if !cfg!(feature = "codex")
            || !id
                .split_once(':')
                .is_some_and(|(agent, _)| crate::history::is_codex(agent))
        {
            return Ok(None);
        }
        let existing = self.sessions.get(id);
        let summary = if let Some(thread) = &existing {
            let state = thread.state.lock().unwrap();
            if !state.paged_history {
                return Ok(None);
            }
            state.summary.clone()
        } else {
            let Some(summary) = self.store.get_catalog(id)? else {
                return Ok(None);
            };
            if summary.status != ThreadStatus::Idle
                || self.registry().get(&summary.agent_id).is_err()
            {
                return Ok(None);
            }
            summary
        };
        let Some(page) = self
            .read_history_page(&summary, u64::MAX, page_limit(limit, 200, 2000), defer)
            .await
        else {
            return Ok(None);
        };
        if page.items.is_empty() {
            return Ok(None);
        }
        let thread = if let Some(thread) = existing {
            thread
        } else {
            let original = summary.clone();
            let mut state = Timeline::new(summary);
            state.set_children(self.store.children(id)?);
            state.usage = self
                .store
                .history_usage(id)
                .ok()
                .flatten()
                .unwrap_or_default();
            let needs_usage = state.usage == ThreadUsage::default();
            state.paged_history = true;
            let candidate = Arc::new(Thread::new(self, state));
            let thread = self.sessions.insert(candidate.clone());
            if needs_usage && Arc::ptr_eq(&candidate, &thread) {
                let core = self.clone();
                let actor = Arc::downgrade(&thread);
                tokio::spawn(async move {
                    let Some(usage) = core.fetch_projection_usage(&original).await else {
                        return;
                    };
                    let Some(actor) = actor.upgrade() else { return };
                    let mut state = actor.state.lock().unwrap();
                    if state.paged_history && state.usage == ThreadUsage::default() {
                        state.usage = usage.clone();
                        state.emit(&core, ThreadEvent::Usage { usage });
                    }
                });
            }
            thread
        };
        Ok(Some((
            thread.snapshot_with_page(limit, Some(page), defer),
            thread,
        )))
    }

    pub(crate) async fn thread_page(
        self: &Arc<Self>,
        params: ThreadItemsParams,
    ) -> Result<ThreadItemsResult> {
        let defer = params.defer_terminal_output == Some(true);
        self.check_thread_visible(&params.thread_id)?;
        if let Some(thread) = self.sessions.get(&params.thread_id) {
            if let Some(page) = thread
                .read_page(
                    params.before,
                    page_limit(params.limit, 200, 2000),
                    params.snapshot_seq,
                    defer,
                )
                .await?
            {
                return Ok(page);
            }
        }
        self.thread(&params.thread_id).await?.items(
            params.before,
            params.limit,
            params.snapshot_seq,
            defer,
        )
    }

    pub(crate) async fn find_in_thread(
        self: &Arc<Self>,
        params: ThreadFindParams,
    ) -> Result<ThreadFindResult> {
        self.check_thread_visible(&params.thread_id)?;
        if let Some(thread) = self.sessions.get(&params.thread_id) {
            let summary = {
                let state = thread.state.lock().unwrap();
                state.paged_history.then(|| state.summary.clone())
            };
            if let Some(summary) = summary {
                if let Some(result) = self.find_history_projection(&summary, &params.query).await {
                    if thread.state.lock().unwrap().paged_history {
                        return Ok(result);
                    }
                }
            }
        }
        let thread = self.thread(&params.thread_id).await?;
        tokio::task::spawn_blocking(move || thread.find(&params.query))
            .await
            .map_err(internal)
    }

    /// The wire log of a live session, or the one saved when it ended. It needs no history, so
    /// it neither starts an agent nor loads a paged conversation in full.
    pub(crate) fn thread_raw(&self, params: ThreadRawParams) -> Result<ThreadRawResult> {
        self.check_thread_visible(&params.thread_id)?;
        split_id(&params.thread_id)?;
        let session = self
            .sessions
            .get(&params.thread_id)
            .and_then(|thread| thread.session());
        Thread::raw_page(self, session, params)
    }

    pub(crate) async fn thread(self: &Arc<Self>, id: &str) -> Result<Arc<Thread>> {
        self.check_thread_visible(id)?;
        if let Some(thread) = self.sessions.get(id) {
            thread.materialize_history().await?;
            if thread.history_reload_needed() {
                thread.retry_history_reload().await?;
            }
            return Ok(thread);
        }
        let (agent_id, native_id) = split_id(id)?;
        let registry = self.registry();
        let agent = registry.get(agent_id)?;
        let store = self.store.clone();
        let key = id.to_owned();
        // The summary comes from the index writer, which a history pass may hold.
        let indexed = tokio::task::spawn_blocking(move || store.get(&key))
            .await
            .map_err(internal)??;
        let unknown = indexed.is_none();
        let summary = indexed.unwrap_or_else(|| {
            let mut summary = new_summary(agent_id, native_id, native_id.into(), None);
            summary.source = ThreadSource::Unknown;
            summary
        });
        let transcript = self
            .user_agent_call_on(&registry, agent_id, || {
                self.read_history_items(&agent, &summary)
            })
            .await?;
        let (cached, _) = self.cached_thread_options(&summary);
        let mut state = Timeline::new(summary);
        state.options = cached.options;
        state.commands = cached.commands;
        state.set_children(self.store.children(id)?);
        if unknown && agent_id != "claude" && !crate::history::is_codex(agent_id) {
            state.summary.resumable = self.agent_info(agent_id).await?.capabilities.resume;
        }
        state.load_items(transcript.items);
        state.merge_history_usage(transcript.usage);
        state.update_status();
        let candidate = Arc::new(Thread::new(self, state));
        let thread = self.sessions.insert(candidate);
        thread.materialize_history().await?;
        Ok(thread)
    }

    pub(crate) async fn start(
        self: &Arc<Self>,
        params: ThreadStartParams,
    ) -> Result<(ThreadSummary, Arc<Thread>)> {
        self.check_agent_enabled(&params.agent_id)?;
        let registry = self.registry();
        let agent = registry.get(&params.agent_id)?;
        let title: String = params
            .content
            .iter()
            .find_map(|block| match block {
                ContentBlock::Text { text } if !text.trim().is_empty() => Some(
                    text.trim()
                        .lines()
                        .next()
                        .unwrap()
                        .chars()
                        .take(100)
                        .collect(),
                ),
                _ => None,
            })
            .unwrap_or_else(|| "New thread".into());
        let cwd = if params.cwd.trim().is_empty() {
            self.home.create_scratch_dir(&title)?
        } else {
            crate::files::directory(Path::new(&params.cwd))?
        };
        let (sink, events) = mpsc::unbounded_channel();
        let session = self
            .user_agent_call_on(&registry, &params.agent_id, || {
                agent.start(
                    StartRequest {
                        cwd: cwd.clone(),
                        content: params.content.clone(),
                        options: params.options.clone(),
                    },
                    sink.clone(),
                )
            })
            .await?;
        drop(sink);
        if session.native_id().is_empty() {
            session.detach().await;
            return Err(internal("Agent returned an empty native session id"));
        }
        let mut summary = new_summary(
            &params.agent_id,
            session.native_id(),
            title,
            Some(cwd.to_string_lossy().into_owned()),
        );
        summary.live = true;
        summary.status = ThreadStatus::Running;
        if let Err(error) = self.home.change_state(|state| {
            let overlay = state.threads.entry(summary.id.clone()).or_default();
            overlay.created_here = true;
            if !params.options.is_empty() {
                overlay.options = params.options;
            }
        }) {
            self.home
                .log(&format!("Could not save thread choices: {error}"));
        }
        if let Some(options) = session.initial_options() {
            if let Err(error) = self
                .remember_initial_options(&params.agent_id, &cwd, options)
                .await
            {
                self.home
                    .log(&format!("Could not cache new session options: {error}"));
            }
        }
        let (cached, _) = self.cached_thread_options(&summary);
        let mut state = Timeline::new(summary.clone());
        match session.current_options() {
            Some(options) => state.set_options(&options),
            None => state.show_options(&cached.options),
        }
        state.commands = cached.commands;
        state.session = Some(session.clone());
        let summary = state.summary.clone();
        let candidate = Arc::new(Thread::new(self, state));
        let thread = self.sessions.insert(candidate.clone());
        if !Arc::ptr_eq(&thread, &candidate) {
            session.detach().await;
            return Err(internal("Agent reused a known native session id"));
        }
        self.thread_changed(summary.clone());
        self.publish_projects();
        thread.request_index(self);
        thread.listen(0, events);
        Ok((self.overlay(summary), thread))
    }

    pub(crate) async fn fork_thread(
        self: &Arc<Self>,
        params: ThreadForkParams,
    ) -> Result<(ThreadSummary, Arc<Thread>)> {
        let source = self.thread(&params.thread_id).await?;
        let (source_summary, source_items, source_commands) = {
            let state = source.state.lock().unwrap();
            if state.active() || !state.pending.is_empty() {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Wait for the current turn to finish before forking",
                ));
            }
            (
                state.summary.clone(),
                state.items.clone(),
                state.commands.clone(),
            )
        };
        if !source_summary.resumable {
            return Err(AgentError::new(
                ErrorCode::NotResumable,
                "Thread is read-only",
            ));
        }
        self.check_agent_enabled(&source_summary.agent_id)?;
        let registry = self.registry();
        let agent = registry.get(&source_summary.agent_id)?;
        let (sink, events) = mpsc::unbounded_channel();
        let session = self
            .user_agent_call_on(&registry, &source_summary.agent_id, || {
                agent.fork(
                    &source_summary.native_id,
                    source_summary.cwd.as_deref().map(Path::new),
                    params.turn_id.as_deref(),
                    sink.clone(),
                )
            })
            .await?;
        drop(sink);
        if session.native_id().is_empty() || session.native_id() == source_summary.native_id {
            session.detach().await;
            return Err(internal("Agent returned an invalid forked session id"));
        }
        let mut summary = new_summary(
            &source_summary.agent_id,
            session.native_id(),
            source_summary.title.clone(),
            source_summary.cwd.clone(),
        );
        summary.model.clone_from(&source_summary.model);
        summary.live = true;
        summary.status = ThreadStatus::Idle;
        self.remember_created_here(&summary.id);
        let native_items = self
            .read_history_items(&agent, &summary)
            .await
            .map(|transcript| transcript.items)
            .unwrap_or_default();
        let mut state = Timeline::new(summary.clone());
        let (cached, _) = self.cached_thread_options(&summary);
        match session.current_options() {
            Some(options) => state.set_options(&options),
            None => state.show_options(&cached.options),
        }
        state.commands = if !source_commands.is_empty() {
            source_commands
        } else {
            cached.commands
        };
        if !native_items.is_empty() {
            for draft in native_items {
                state.item(draft);
            }
        } else {
            let cut = params.turn_id.as_deref();
            for item in source_items.iter() {
                let stop = cut.is_some_and(|target| {
                    matches!(item.kind, ItemKind::TurnEnd { .. })
                        && item.turn_id.as_deref() == Some(target)
                });
                state.item(ItemDraft {
                    id: item.id.clone(),
                    ts: item.ts,
                    turn_id: item.turn_id.clone(),
                    kind: item.kind.clone(),
                });
                if stop {
                    break;
                }
            }
        }
        state.session = Some(session.clone());
        state.update_status();
        let summary = state.summary.clone();
        let candidate = Arc::new(Thread::new(self, state));
        let thread = self.sessions.insert(candidate.clone());
        if !Arc::ptr_eq(&thread, &candidate) {
            session.detach().await;
            return Err(internal("Agent reused a known native session id"));
        }
        self.thread_changed(summary.clone());
        self.publish_projects();
        thread.request_index(self);
        thread.listen(0, events);
        Ok((self.overlay(summary), thread))
    }
}

struct SideQuestion<'thread>(&'thread Thread);

impl Drop for SideQuestion<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        state.side_questions -= 1;
        state.last_activity = Instant::now();
    }
}

impl Thread {
    pub(crate) fn events_after(&self, seq: u64) -> Option<Vec<Arc<ServerEvent>>> {
        let state = self.state.lock().unwrap();
        let count = state.seq.saturating_sub(seq) as usize;
        let start = state.events.len().checked_sub(count)?;
        Some(state.events.iter().skip(start).cloned().collect())
    }

    fn new(core: &Arc<Core>, state: Timeline) -> Self {
        Self {
            operations: AsyncMutex::new(()),
            state: Mutex::new(state),
            core: Arc::downgrade(core),
            index_writer: Mutex::new(live_index::Cache::default()),
            raw_generation: Mutex::new(0),
        }
    }

    fn core(&self) -> Arc<Core> {
        self.core
            .upgrade()
            .expect("core outlives thread operations")
    }

    pub(crate) fn is_live(&self) -> bool {
        self.state.lock().unwrap().session.is_some()
    }

    fn session(&self) -> Option<Arc<dyn Session>> {
        self.state.lock().unwrap().session.clone()
    }

    pub(crate) fn updated_at(&self) -> i64 {
        self.state.lock().unwrap().summary.updated_at
    }

    pub(crate) fn defers_history_index(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.session.is_some() || state.history_reload_needed || state.index_pending.has_body()
    }

    pub(crate) fn history_reload_needed(&self) -> bool {
        self.state.lock().unwrap().history_reload_needed
    }

    pub(crate) fn live_overlay_into(&self, summary: &mut ThreadSummary) {
        let state = self.state.lock().unwrap();
        let live = &state.summary;
        if state.session.is_some() || live.status != ThreadStatus::Idle {
            summary.live = live.live;
            summary.status = live.status;
            summary
                .unseen_failure_id
                .clone_from(&live.unseen_failure_id);
            if live.model.is_some() {
                summary.model.clone_from(&live.model);
            }
            summary.updated_at = summary.updated_at.max(live.updated_at);
        }
    }

    pub(crate) fn flush_index(&self, force: bool) -> Result<crate::storage::Changes> {
        // This lock belongs to blocking writers. Session event and UI paths never acquire it.
        let Some(core) = self.core.upgrade() else {
            return Ok(Default::default());
        };
        let mut cache = self.index_writer.lock().unwrap();
        let (summary, revision, body, summary_changed, options) = {
            let state = self.state.lock().unwrap();
            if core.thread_purged(&state.summary.id) {
                return Ok(Default::default());
            }
            if !state.index_pending.any() {
                return Ok(Default::default());
            }
            let ready = state.index_pending.body_ready(force, INDEX_TEXT_IDLE);
            let body = if ready {
                Some(cache.snapshot(
                    state.index_source,
                    state.paged_history,
                    state.summary.updated_at,
                    &state.items,
                    &state.native_children,
                    &state.index_pending,
                ))
            } else {
                None
            };
            let options = state
                .index_pending
                .options
                .is_some()
                .then(|| state.options.clone());
            (
                state.summary.clone(),
                state.index_pending.revision,
                body,
                state.index_pending.summary.is_some(),
                options,
            )
        };
        if let Some(options) = options {
            core.store.set_thread_options(
                &summary.id,
                core.detected_options_version(&summary.agent_id),
                &options,
            )?;
        }
        let wrote_body = body.is_some();
        let title = core.overlay(summary.clone()).title;
        let changes = if let Some(body) = body {
            core.store
                .index_live(&summary, &body.project(&summary)?, &title)?
        } else {
            if summary_changed {
                core.store.attached(&summary, &title)?;
            }
            Default::default()
        };
        let mut state = self.state.lock().unwrap();
        state.index_pending.committed(revision, wrote_body);
        if state.index_pending.any() {
            core.index_requested.notify_one();
        }
        drop(state);
        if wrote_body {
            cache.committed();
        }
        Ok(changes)
    }

    pub(crate) fn index_readiness(&self) -> (bool, bool) {
        let state = self.state.lock().unwrap();
        (
            state.index_pending.summary.is_some()
                || state.index_pending.options.is_some()
                || state.index_pending.body_ready(false, INDEX_TEXT_IDLE),
            state.index_pending.has_tail(),
        )
    }

    pub(crate) fn refresh_history(&self, mut summary: ThreadSummary, transcript: Transcript) {
        let core = self.core();
        let Ok(children) = core.store.children(&summary.id) else {
            return;
        };
        let mut state = self.state.lock().unwrap();
        if state.session.is_some()
            || state.index_pending.has_body()
            || state.history_reload_needed
            || state.store_behind(&transcript)
        {
            return;
        }
        state.set_children(children);
        if summary.created_at.is_none() {
            summary.created_at = state.summary.created_at;
        }
        let old = state.summary.clone();
        let usage_before = state.usage.clone();
        state.status = summary.status;
        summary.unseen_failure_id.clone_from(&old.unseen_failure_id);
        state.summary = summary;
        if std::mem::take(&mut state.paged_history) || (transcript.store_ids && state.session_items)
        {
            state.rebuild(transcript);
            let thread = core.overlay(state.summary.clone());
            state.emit(&core, ThreadEvent::Summary { thread });
            return;
        }
        // Native indexing has replaced the stored rows. Reconcile IDs from the full
        // timeline on the next live write, including aliases reused by merge_history.
        state.index_source += 1;
        for event in state.merge_history(transcript.items) {
            state.emit(&core, event);
        }
        state.merge_history_usage(transcript.usage);
        if state.usage != usage_before {
            let usage = state.usage.clone();
            state.emit(&core, ThreadEvent::Usage { usage });
        }
        state.update_status();
        if state.summary != old {
            let thread = core.overlay(state.summary.clone());
            state.emit(&core, ThreadEvent::Summary { thread });
        }
    }

    pub(crate) fn refresh_links(&self, summary: &ThreadSummary) {
        let core = self.core();
        let Ok(children) = core.store.children(&summary.id) else {
            return;
        };
        let mut state = self.state.lock().unwrap();
        let summary_changed = state.summary.parent != summary.parent
            || state.summary.child_count != summary.child_count
            || state.summary.internal != summary.internal
            || state.summary.archived != summary.archived;
        state.summary.archived = summary.archived;
        state.summary.parent.clone_from(&summary.parent);
        state.summary.child_count = summary.child_count;
        state.summary.internal = summary.internal;
        if summary_changed {
            let thread = core.overlay(state.summary.clone());
            state.emit(&core, ThreadEvent::Summary { thread });
        }
        let previous = std::mem::take(&mut state.children);
        state.set_children(children);
        if previous == state.children {
            return;
        }
        let Timeline {
            items, children, ..
        } = &mut *state;
        let updated: Vec<_> = Arc::make_mut(items)
            .iter_mut()
            .filter_map(|item| {
                let ItemKind::ToolCall(call) = &mut item.kind else {
                    return None;
                };
                let current = children
                    .get(&call.call_id)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                if current == call.child_thread_ids {
                    return None;
                }
                call.child_thread_ids = current.to_vec();
                Some(item.clone())
            })
            .collect();
        for item in updated {
            state.emit(&core, ThreadEvent::ItemUpdated { item });
        }
    }

    pub(crate) fn snapshot(&self, limit: Option<u32>) -> ThreadOpenResult {
        self.snapshot_with_page(limit, None, false)
    }

    fn snapshot_with_page(
        &self,
        limit: Option<u32>,
        stored: Option<ThreadItemsResult>,
        defer: bool,
    ) -> ThreadOpenResult {
        let mut state = self.state.lock().unwrap();
        state.last_access = Instant::now();
        let page = match stored.filter(|_| state.paged_history) {
            Some(mut page) => {
                for item in &mut page.items {
                    state.decorate(&mut item.kind);
                }
                page
            }
            None => state.page(state.items.len(), limit, defer),
        };
        ThreadOpenResult {
            thread: self.core().overlay(state.summary.clone()),
            items: page.items,
            has_more: page.has_more,
            seq: state.seq,
            options: state.options.clone(),
            commands: state.commands.clone(),
            usage: state.usage.clone(),
            queue: state.queue.iter().cloned().collect(),
        }
    }

    async fn read_page(
        &self,
        before: u64,
        limit: usize,
        snapshot_seq: Option<u64>,
        defer: bool,
    ) -> Result<Option<ThreadItemsResult>> {
        let summary = {
            let mut state = self.state.lock().unwrap();
            state.check_history_seq(snapshot_seq)?;
            if !state.paged_history {
                return Ok(None);
            }
            state.last_access = Instant::now();
            state.summary.clone()
        };
        let Some(mut page) = self
            .core()
            .read_history_page(&summary, before, limit, defer)
            .await
        else {
            return Ok(None);
        };
        let state = self.state.lock().unwrap();
        state.check_history_seq(snapshot_seq)?;
        if !state.paged_history {
            return Ok(None);
        }
        for item in &mut page.items {
            state.decorate(&mut item.kind);
        }
        Ok(Some(page))
    }

    async fn materialize_history(&self) -> Result<()> {
        if !self.state.lock().unwrap().paged_history {
            return Ok(());
        }
        let _operation = self.operations.lock().await;
        let summary = {
            let state = self.state.lock().unwrap();
            if !state.paged_history {
                return Ok(());
            }
            state.summary.clone()
        };
        let core = self.core();
        let registry = core.registry();
        let agent = registry.get(&summary.agent_id)?;
        let transcript = core
            .user_agent_call_on(&registry, &summary.agent_id, || {
                core.read_history_items(&agent, &summary)
            })
            .await?;
        let mut state = self.state.lock().unwrap();
        if std::mem::take(&mut state.paged_history) {
            state.rebuild(transcript);
            let thread = core.overlay(state.summary.clone());
            state.emit(&core, ThreadEvent::Summary { thread });
        }
        Ok(())
    }

    pub(crate) fn items(
        &self,
        before: u64,
        limit: Option<u32>,
        snapshot_seq: Option<u64>,
        defer: bool,
    ) -> Result<ThreadItemsResult> {
        let mut state = self.state.lock().unwrap();
        state.check_history_seq(snapshot_seq)?;
        state.last_access = Instant::now();
        Ok(state.page(
            state.items.partition_point(|item| item.ordinal < before),
            limit,
            defer,
        ))
    }

    pub(crate) fn find(&self, query: &str) -> ThreadFindResult {
        let Some(mut search) = MessageSearch::new(query) else {
            return ThreadFindResult {
                matches: Vec::new(),
            };
        };
        // Searching the texts in place holds the lock for less time than copying them out did.
        let state = self.state.lock().unwrap();
        let matches = state
            .items
            .iter()
            .filter_map(|item| {
                let text = message_text(&item.kind)?;
                search.find(&item.id, item.ordinal, &text)
            })
            .collect();
        ThreadFindResult { matches }
    }

    fn listen(
        self: &Arc<Self>,
        generation: u64,
        mut events: mpsc::UnboundedReceiver<SessionEvent>,
    ) {
        let thread = Arc::downgrade(self);
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                let Some(thread) = thread.upgrade() else {
                    return;
                };
                if event == SessionEvent::AuthRequired {
                    let id = {
                        let state = thread.state.lock().unwrap();
                        if state.generation != generation || state.session.is_none() {
                            return;
                        }
                        state.summary.agent_id.clone()
                    };
                    if let Some(core) = thread.core.upgrade() {
                        core.set_agent_auth(&id, AuthState::Required).await;
                    }
                    continue;
                }
                if thread.core.upgrade().is_none() || !thread.handle(generation, event) {
                    return;
                }
                if thread.ready_to_send() {
                    let thread = thread.clone();
                    tokio::spawn(async move { thread.send_queued().await });
                }
            }
            if let Some(thread) = thread.upgrade() {
                if thread.core.upgrade().is_some() {
                    thread.handle(generation, SessionEvent::Closed { error: None });
                }
            }
        });
    }

    fn handle(&self, generation: u64, event: SessionEvent) -> bool {
        let Some(core) = self.core.upgrade() else {
            return false;
        };
        let mut state = self.state.lock().unwrap();
        if state.generation != generation || state.session.is_none() {
            return false;
        }
        state.last_activity = Instant::now();
        let had_pending = state.index_pending.any();
        let before = state.summary.clone();
        let status_before = state.status;
        let usage_before = state.usage.clone();
        let mut closed_session = None;
        let mut bump_updated = true;
        let event = match event {
            SessionEvent::TurnConfirmed { end_item_id } => {
                if state.confirm_turn_end(end_item_id) {
                    core.publish(ServerEvent::ThreadCompleted {
                        thread: core.overlay(state.summary.clone()),
                    });
                }
                return true;
            }
            SessionEvent::Item(draft) => {
                state.session_items = true;
                if matches!(
                    draft.kind,
                    ItemKind::TurnEnd {
                        stop_reason: StopReason::Cancelled,
                        ..
                    }
                ) {
                    state.cancel_pending(&core, |item| {
                        item.turn_id.is_none() || item.turn_id == draft.turn_id
                    });
                }
                Some(state.item(draft))
            }
            SessionEvent::TextDelta { item_id, delta } => state.delta(item_id, delta),
            SessionEvent::UserMessageAlias { item_id, native_id } => {
                state.native_user_ids.insert(item_id, native_id);
                None
            }
            SessionEvent::Status(status) => {
                state.status = status;
                None
            }
            SessionEvent::ToolOutcome {
                call_id,
                status,
                exit_code,
            } => state.settle_tool(&call_id, status, exit_code),
            SessionEvent::Title(title) => {
                state.summary.title = title;
                state.summary.internal = crate::storage::classified(&state.summary);
                None
            }
            SessionEvent::Model(model) => {
                state.summary.model = model;
                None
            }
            SessionEvent::Options(options) => {
                if state.options_live && state.options == options {
                    return true;
                }
                let changed = state.options != options;
                state.set_options(&options);
                changed.then_some(ThreadEvent::Options { options })
            }
            SessionEvent::Commands(commands) => {
                state.commands.clone_from(&commands);
                Some(ThreadEvent::Commands { commands })
            }
            SessionEvent::Usage(usage) => {
                if !usage.rate_limits.is_empty() {
                    core.record_agent_rate_limits(
                        &state.summary.agent_id,
                        usage.rate_limits.clone(),
                    );
                }
                state.usage = usage;
                None
            }
            SessionEvent::AuthRequired => None,
            SessionEvent::Closed { error } => {
                state.index_pending.request_body();
                let was_active =
                    state.active() || !state.pending.is_empty() || !state.queue.is_empty();
                let shutting_down = core.is_shutting_down();
                closed_session = state.session.take();
                state.summary.live = false;
                state.generation += 1;
                state.queue_held = !state.queue.is_empty();
                state.cancel_pending(&core, |_| true);
                if error.is_some() && was_active && !shutting_down {
                    state.status = ThreadStatus::Error;
                    error.map(|text| state.notice(text))
                } else {
                    if let Some(text) = &error {
                        core.home
                            .log(&format!("Idle session {} closed: {text}", state.summary.id));
                    }
                    state.status = ThreadStatus::Idle;
                    bump_updated = false;
                    None
                }
            }
        };
        if let Some(event) = event {
            state.emit(&core, event);
        }
        if state.usage != usage_before {
            let usage = state.usage.clone();
            state.emit(&core, ThreadEvent::Usage { usage });
        }
        state.update_live_status(status_before);
        if before != state.summary {
            if bump_updated {
                state.changed(&core);
            } else {
                state.changed_without_bump(&core);
            }
        }
        let still_live = state.session.is_some();
        if !had_pending && state.index_pending.any() {
            core.index_requested.notify_one();
        }
        let closed_log = closed_session.map(|session| (state.summary.id.clone(), session));
        drop(state);
        if let Some((id, session)) = closed_log {
            self.persist_log(&core, &id, &session, generation);
        }
        still_live
    }

    async fn attach(self: &Arc<Self>, change: Option<(&str, &str)>) -> Result<Arc<dyn Session>> {
        let summary = {
            let state = self.state.lock().unwrap();
            if let Some(session) = &state.session {
                let Some((id, _)) = change else {
                    return Ok(session.clone());
                };
                if !state.can_release_idle(Duration::ZERO) {
                    return Err(AgentError::new(
                        ErrorCode::Busy,
                        format!("Wait for the current turn to finish before changing {id}"),
                    ));
                }
            }
            state.summary.clone()
        };
        if change.is_some() && self.background_processes() > 0 {
            return Err(AgentError::new(
                ErrorCode::BackgroundWork,
                "Wait for the agent's background processes before restarting the session",
            ));
        }
        if !summary.resumable {
            return Err(AgentError::new(
                ErrorCode::NotResumable,
                "Thread is read-only",
            ));
        }
        let core = self.core();
        core.check_agent_enabled(&summary.agent_id)?;
        let (sink, events) = mpsc::unbounded_channel();
        let registry = core.registry();
        let agent = registry.get(&summary.agent_id)?;
        if change.is_some_and(|(id, _)| agent.resume_option_requires_detach(id)) {
            self.release(false, Some(Duration::ZERO)).await?;
        }
        let mut saved = core.home.read_state(|state| {
            state
                .threads
                .get(&summary.id)
                .map(|overlay| overlay.options.clone())
                .unwrap_or_default()
        });
        if crate::history::is_codex(&summary.agent_id) && saved.contains_key("permissions") {
            saved.remove("sandbox");
        }
        if let Some((id, value)) = change {
            remove_incompatible_option(&summary.id, &mut saved, id);
            saved.insert(id.to_owned(), value.to_owned());
        }
        let (launch, mut choices): (Vec<_>, Vec<_>) = saved
            .into_iter()
            .partition(|(id, _)| agent.resume_option_at_launch(id));
        let launch: BTreeMap<_, _> = launch.into_iter().collect();
        let result = core
            .user_agent_call_on(&registry, &summary.agent_id, || {
                agent.attach_with_options(
                    &summary.native_id,
                    summary.cwd.as_deref().map(Path::new),
                    launch.clone(),
                    sink.clone(),
                )
            })
            .await;
        if let Err(error) = &result {
            if change.is_none() && error.code == ErrorCode::NotResumable {
                let mut state = self.state.lock().unwrap();
                state.summary.resumable = false;
                state.changed(&core);
            }
        }
        let session = result?;
        if session.native_id() != summary.native_id {
            session.detach().await;
            return Err(internal("Agent attached to a different native session"));
        }
        let requested_options = if let Some((id, value)) = change {
            let options = session.current_options().unwrap_or_default();
            if !options
                .iter()
                .any(|option| option.id == id && option.current_value == value)
            {
                session.detach().await;
                return Err(bad_request(format!("Agent did not apply {id}={value}")));
            }
            if let Err(error) = Self::save_option(&core, &summary.id, id, value) {
                session.detach().await;
                return Err(error);
            }
            Some(options)
        } else {
            None
        };
        choices.sort_by_key(|(id, _)| match id.as_str() {
            "model" => 0,
            "mode" | "permissions" | "approvalPolicy" | "sandbox" => 1,
            _ => 2,
        });
        let mut restored = None;
        for (id, value) in choices {
            let options = session.current_options();
            if !options.as_ref().is_some_and(|options| {
                options.iter().any(|option| {
                    option.id == id && option.choices.iter().any(|choice| choice.value == value)
                })
            }) {
                core.home.log(&format!(
                    "Keeping unavailable saved option {id}={value} unapplied on {}",
                    summary.id
                ));
                continue;
            }
            match core
                .user_agent_call_on(&registry, &summary.agent_id, || {
                    session.set_option(&id, &value)
                })
                .await
            {
                Ok(options) => restored = Some(options),
                Err(error) => {
                    core.home.log(&format!(
                        "Skipping unavailable saved option {id}={value} on {}: {error}",
                        summary.id
                    ));
                }
            }
        }
        if let Some(options) = restored {
            let _ = sink.send(SessionEvent::Options(options));
        }
        drop(sink);
        let (previous, previous_generation) = {
            let mut state = self.state.lock().unwrap();
            let previous_generation = state.generation;
            let previous = state.session.replace(session.clone());
            if previous.is_some() {
                state.generation += 1;
            }
            if let Some(options) = requested_options {
                state.set_options(&options);
                state.emit(&core, ThreadEvent::Options { options });
            }
            state.summary.live = true;
            state.last_activity = Instant::now();
            state.raw_saved_at = None;
            state.changed(&core);
            self.listen(state.generation, events);
            (previous, previous_generation)
        };
        if let Some(previous) = previous {
            self.persist_log(&core, &summary.id, &previous, previous_generation);
            previous.detach().await;
        }
        self.request_index(&core);
        Ok(session)
    }

    pub(crate) async fn confirm_send(&self, key: &(String, String)) -> bool {
        let _operation = self.operations.lock().await;
        self.state.lock().unwrap().accepted_sends.contains(key)
    }

    pub(crate) async fn send(
        self: &Arc<Self>,
        content: Vec<ContentBlock>,
        mode: Option<ThreadSendMode>,
        attempt: Option<(String, String)>,
    ) -> Result<bool> {
        let _operation = self.operations.lock().await;
        {
            let state = self.state.lock().unwrap();
            self.core().check_thread_visible(&state.summary.id)?;
        }
        if attempt
            .as_ref()
            .is_some_and(|key| self.state.lock().unwrap().accepted_sends.contains(key))
        {
            return Ok(false);
        }
        let core = self.core();
        let agent_id = self.state.lock().unwrap().summary.agent_id.clone();
        let steer = !matches!(mode, Some(ThreadSendMode::Queue))
            && core
                .agent_info(&agent_id)
                .await?
                .capabilities
                .mid_turn_input;
        let resume_queue = {
            let mut state = self.state.lock().unwrap();
            let awaiting_input = !state.pending.is_empty();
            let active = state.active();
            let can_steer = state.session.as_ref().is_some_and(|session| {
                active && steer && session.can_send_during_turn(&content, awaiting_input)
            });
            let jump_queue = can_steer && matches!(mode, Some(ThreadSendMode::Steer));
            let behind_queue = !state.queue.is_empty() && !jump_queue;
            if state.session.is_some() && active && (behind_queue || !can_steer) {
                state.enqueue(&core, content, attempt)?;
                return Ok(true);
            }
            behind_queue
        };
        let session = self.attach(None).await?;
        if resume_queue {
            self.state
                .lock()
                .unwrap()
                .enqueue(&core, content, attempt)?;
            self.drain_queue(&core).await;
            return Ok(true);
        }
        self.send_now(&core, session, content).await?;
        self.state.lock().unwrap().record_send(attempt);
        Ok(true)
    }

    async fn send_now(
        &self,
        core: &Core,
        session: Arc<dyn Session>,
        content: Vec<ContentBlock>,
    ) -> Result<()> {
        let (generation, was_active) = {
            let mut state = self.state.lock().unwrap();
            state.last_activity = Instant::now();
            let was_active = state.active();
            state.status = ThreadStatus::Running;
            state.update_status();
            state.changed(core);
            (state.generation, was_active)
        };
        let agent_id = self.state.lock().unwrap().summary.agent_id.clone();
        if let Err(error) = core
            .user_agent_call(&agent_id, || session.send(content.clone()))
            .await
        {
            let agent_id = {
                let mut state = self.state.lock().unwrap();
                if generation == state.generation {
                    let status_before = state.status;
                    if !was_active && state.status == ThreadStatus::Running {
                        state.status = ThreadStatus::Error;
                    }
                    let notice = state.notice(error.message.clone());
                    state.emit(core, notice);
                    state.update_live_status(status_before);
                    state.changed(core);
                }
                state.summary.agent_id.clone()
            };
            return core.auth_result(&agent_id, Err(error)).await;
        }
        Ok(())
    }

    fn ready_to_send(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.session.is_some() && !state.active() && !state.queue_held && !state.queue.is_empty()
    }

    async fn send_queued(&self) {
        let _operation = self.operations.lock().await;
        if let Some(core) = self.core.upgrade() {
            self.drain_queue(&core).await;
        }
    }

    /// Sends the next queued message. The agent may have received a message whose delivery is
    /// unknown, so it leaves the queue and is never sent twice; after any other failure it goes
    /// back to the front and the queue is held until the user sends again.
    async fn drain_queue(&self, core: &Core) {
        let (session, queued) = {
            let mut state = self.state.lock().unwrap();
            if state.active() || state.queue_held {
                return;
            }
            let Some(session) = state.session.clone() else {
                return;
            };
            let Some(queued) = state.queue.pop_front() else {
                return;
            };
            state.emit_queue(core);
            (session, queued)
        };
        let Err(error) = self.send_now(core, session, queued.content.clone()).await else {
            return;
        };
        let mut state = self.state.lock().unwrap();
        if error.code != ErrorCode::DeliveryUnknown {
            state.queue.push_front(queued);
            state.emit_queue(core);
        }
        state.queue_held = !state.queue.is_empty();
    }

    pub(crate) fn cancel_queued(&self, queue_id: &str) -> Result<bool> {
        let mut state = self.state.lock().unwrap();
        if state.steering_queue.as_deref() == Some(queue_id) {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "This message is being sent.",
            ));
        }
        Ok(state.remove_queued(&self.core(), queue_id))
    }

    pub(crate) async fn steer_queued(&self, queue_id: &str) -> Result<()> {
        let _operation = self.operations.lock().await;
        let core = self.core();
        let agent_id = self.state.lock().unwrap().summary.agent_id.clone();
        let steer = core
            .agent_info(&agent_id)
            .await?
            .capabilities
            .mid_turn_input;
        let (session, content) = {
            let mut state = self.state.lock().unwrap();
            let Some(entry) = state.queue.iter().find(|item| item.id == queue_id) else {
                return Ok(());
            };
            let Some(session) = state.session.as_ref().filter(|session| {
                steer
                    && state.active()
                    && session.can_send_during_turn(&entry.content, !state.pending.is_empty())
            }) else {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "The current turn cannot receive this message. It remains queued.",
                ));
            };
            let send = (session.clone(), entry.content.clone());
            state.steering_queue = Some(queue_id.to_owned());
            send
        };
        let _queued_steer = SteerQueueGuard(self);
        self.send_now(&core, session, content).await?;
        self.state.lock().unwrap().remove_queued(&core, queue_id);
        Ok(())
    }

    pub(crate) async fn interrupt(&self) -> Result<()> {
        let _operation = self.operations.lock().await;
        let core = self.core();
        let session = {
            let mut state = self.state.lock().unwrap();
            state.clear_queue(&core);
            state.session.clone()
        };
        if let Some(session) = session {
            session.interrupt().await?;
        }
        Ok(())
    }

    pub(crate) async fn set_option(
        self: &Arc<Self>,
        params: ThreadSetOptionParams,
    ) -> Result<OptionsResult> {
        let _operation = self.operations.lock().await;
        let core = self.core();
        let (agent_id, live) = {
            let state = self.state.lock().unwrap();
            (state.summary.agent_id.clone(), state.session.is_some())
        };
        let registry = core.registry();
        let agent = registry.get(&agent_id)?;
        if !agent.resume_option_requires_detach(&params.option_id)
            && (live || !agent.resume_option_at_launch(&params.option_id))
        {
            let session = self.attach(None).await?;
            let result = core
                .user_agent_call_on(&registry, &agent_id, || {
                    session.set_option(&params.option_id, &params.value)
                })
                .await;
            match result {
                Ok(options) => {
                    Self::save_option(&core, &params.thread_id, &params.option_id, &params.value)?;
                    let generation = self.state.lock().unwrap().generation;
                    self.handle(generation, SessionEvent::Options(options.clone()));
                    return Ok(OptionsResult { options });
                }
                Err(error) if agent.retry_option_on_resume(&params.option_id, &error) => {}
                Err(error) => return Err(error),
            }
        }
        self.attach(Some((&params.option_id, &params.value)))
            .await?;
        let options = self.state.lock().unwrap().options.clone();
        Ok(OptionsResult { options })
    }

    fn request_index(&self, core: &Core) {
        if self.state.lock().unwrap().index_pending.any() {
            core.index_requested.notify_one();
        }
    }

    fn save_option(core: &Core, thread_id: &str, id: &str, value: &str) -> Result<()> {
        core.home.change_state(|state| {
            let options = &mut state
                .threads
                .entry(thread_id.to_owned())
                .or_default()
                .options;
            remove_incompatible_option(thread_id, options, id);
            options.insert(id.to_owned(), value.to_owned());
        })
    }

    pub(crate) async fn respond(self: &Arc<Self>, params: ThreadRespondParams) -> Result<()> {
        let _operation = self.operations.lock().await;
        let (session, generation) = {
            let state = self.state.lock().unwrap();
            if !state.pending.contains_key(&params.request_id) {
                return Err(not_found("Request is no longer pending"));
            }
            (
                state
                    .session
                    .clone()
                    .ok_or_else(|| bad_request("Thread is not attached"))?,
                state.generation,
            )
        };
        session
            .respond(&params.request_id, params.resolution.clone())
            .await?;
        let core = self.core();
        {
            let mut state = self.state.lock().unwrap();
            if state.generation == generation {
                if let Some(event) = state.resolve(&params.request_id, params.resolution) {
                    state.emit(&core, event);
                    state.update_status();
                    state.changed(&core);
                }
            }
        }
        if self.ready_to_send() {
            let thread = self.clone();
            tokio::spawn(async move { thread.send_queued().await });
        }
        Ok(())
    }

    pub(crate) fn overlay_changed(&self) -> ThreadSummary {
        let core = self.core();
        let mut state = self.state.lock().unwrap();
        let thread = core.overlay(state.summary.clone());
        state.emit(
            &core,
            ThreadEvent::Summary {
                thread: thread.clone(),
            },
        );
        core.publish(ServerEvent::ThreadsUpserted {
            threads: vec![thread.clone()],
        });
        thread
    }

    pub(crate) fn acknowledge_failure(&self, failure_id: &str) -> ThreadSummary {
        let core = self.core();
        let mut state = self.state.lock().unwrap();
        if state.summary.status == ThreadStatus::Error
            && state.summary.unseen_failure_id.as_deref() == Some(failure_id)
        {
            state.summary.unseen_failure_id = None;
            state.changed_without_bump(&core);
        }
        core.overlay(state.summary.clone())
    }

    pub(crate) async fn detach(&self, force: bool) -> Result<()> {
        let _operation = self.operations.lock().await;
        let background = self.background_processes();
        if !force && background > 0 {
            return Err(AgentError::new(
                ErrorCode::BackgroundWork,
                format!(
                    "{background} background process(es) in this agent runtime are still running"
                ),
            ));
        }
        let agent_id = self.state.lock().unwrap().summary.agent_id.clone();
        self.release(false, None).await?;
        let core = self.core();
        core.registry()
            .release_requested(&agent_id, || core.sessions.has_live(&agent_id))
            .await;
        Ok(())
    }

    pub(crate) async fn rollback(
        &self,
        before_turn_id: &str,
        last_seen_user_message_id: &str,
    ) -> Result<ThreadOpenResult> {
        let _operation = self.operations.lock().await;
        let summary = self.state.lock().unwrap().editable_history()?;
        let core = self.core();
        core.check_agent_enabled(&summary.agent_id)?;
        let registry = core.registry();
        let agent = registry.get(&summary.agent_id)?;
        if !agent.history_edit_capabilities().rollback_conversation {
            return Err(bad_request("Agent does not support conversation rollback"));
        }
        let _history_guard = core.history_edits.write().await;
        self.release(false, Some(Duration::ZERO)).await?;
        let last_seen_native_id = {
            let state = self.state.lock().unwrap();
            state.editable_history()?;
            let latest = state
                .items
                .iter()
                .rfind(|item| matches!(item.kind, ItemKind::UserMessage { .. }));
            if !latest.is_some_and(|item| item.id == last_seen_user_message_id) {
                return Err(bad_request(
                    "The conversation changed. Reopen the message and try again",
                ));
            }
            if state.session.is_some() {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Wait for the agent to become idle before editing history",
                ));
            }
            state
                .native_user_ids
                .get(last_seen_user_message_id)
                .map_or(last_seen_user_message_id, String::as_str)
                .to_owned()
        };
        core.user_agent_call_on(&registry, &summary.agent_id, || {
            agent.rollback_conversation(
                &summary.native_id,
                summary.cwd.as_deref().map(Path::new),
                before_turn_id,
                &last_seen_native_id,
            )
        })
        .await?;
        if let Err(error) = core.home.change_state(|state| {
            state
                .threads
                .entry(summary.id.clone())
                .or_default()
                .history_rolled_back = true;
        }) {
            core.home.log(&format!(
                "Could not record history rollback for {}: {error}",
                summary.id
            ));
        }
        self.reload_after_rollback(&summary).await?;
        Ok(self.snapshot(None))
    }

    async fn retry_history_reload(&self) -> Result<()> {
        let _operation = self.operations.lock().await;
        let summary = {
            let state = self.state.lock().unwrap();
            if !state.history_reload_needed {
                return Ok(());
            }
            state.summary.clone()
        };
        let core = self.core();
        let _history_guard = core.history_edits.write().await;
        self.reload_after_rollback(&summary).await
    }

    async fn reload_after_rollback(&self, summary: &ThreadSummary) -> Result<()> {
        let core = self.core();
        let registry = core.registry();
        let transcript = core
            .user_agent_call_on(&registry, &summary.agent_id, || async {
                let agent = registry.get(&summary.agent_id)?;
                core.read_authoritative_history_items(&agent, summary).await
            })
            .await;
        let mut state = self.state.lock().unwrap();
        if transcript.is_ok() || !state.history_reload_needed {
            state.clear_items();
            let error = match transcript {
                Ok(transcript) => {
                    state.load_items(transcript.items);
                    state.merge_history_usage(transcript.usage);
                    None
                }
                Err(error) => Some(error),
            };
            state.history_reload_needed = error.is_some();
            state.update_status();
            state.index_pending.request_body();
            state.summary.updated_at = state.summary.updated_at.max(now());
            state.events.clear();
            state.seq += 1;
            state.history_since = state.seq;
            state.publish_change(&core);
            core.publish(ServerEvent::AppResync {});
            return error.map_or(Ok(()), Err).map_err(rollback_reload_error);
        }
        transcript.map(|_| ()).map_err(rollback_reload_error)
    }

    /// Runs beside the conversation, so it holds no operation lock while the agent answers.
    pub(crate) async fn side_question(self: &Arc<Self>, question: &str) -> Result<String> {
        let core = self.core();
        let agent_id = self.state.lock().unwrap().summary.agent_id.clone();
        if !core.agent_info(&agent_id).await?.capabilities.side_question {
            return Err(bad_request("Agent does not support side questions"));
        }
        let session = {
            let _operation = self.operations.lock().await;
            let session = self.attach(None).await?;
            self.state.lock().unwrap().side_questions += 1;
            session
        };
        let _pending = SideQuestion(self);
        let registry = core.registry();
        core.user_agent_call_on(&registry, &agent_id, || session.side_question(question))
            .await
    }

    pub(crate) async fn rewind_files(
        self: &Arc<Self>,
        user_message_id: &str,
        dry_run: bool,
        displays_skipped_links: bool,
    ) -> Result<RewindFilesResult> {
        let _operation = self.operations.lock().await;
        let summary = self.state.lock().unwrap().editable_history()?;
        let core = self.core();
        core.check_agent_enabled(&summary.agent_id)?;
        let registry = core.registry();
        let capabilities = registry.get(&summary.agent_id)?.history_edit_capabilities();
        if dry_run && !capabilities.preview_rewind_files {
            return Err(bad_request("Agent does not support file rewind previews"));
        }
        if !dry_run && !capabilities.rewind_files {
            return Err(bad_request("Agent does not support file rewind"));
        }
        let session = self.attach(None).await?;
        let _guard = registry.enter(&summary.agent_id, true).await?;
        let result = session.rewind_files(user_message_id, dry_run).await?;
        if !dry_run && !displays_skipped_links && result.can_rewind && result.skipped_links > 0 {
            let mut state = self.state.lock().unwrap();
            let event = state.notice_with_level(
                NoticeLevel::Warning,
                format!(
                    "File rewind skipped {} files because of links in their paths.",
                    result.skipped_links
                ),
            );
            state.emit(&core, event);
            state.changed(&core);
        }
        Ok(result)
    }

    pub(crate) async fn purge(self: &Arc<Self>) -> Result<()> {
        let _operation = self.operations.lock().await;
        let core = self.core();
        let summary = {
            let state = self.state.lock().unwrap();
            core.check_thread_visible(&state.summary.id)?;
            if !state.can_release_idle(Duration::ZERO) {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Finish the active turn before deleting the conversation",
                ));
            }
            state.summary.clone()
        };
        self.release(false, Some(Duration::ZERO)).await?;
        let _history = core.history_edits.write().await;
        // A spontaneous Closed event may still have an attached row in SQLite.
        // Retire it before the native deletion becomes irreversible.
        let actor = Arc::clone(self);
        let changes = tokio::task::spawn_blocking(move || actor.flush_index(true))
            .await
            .map_err(internal)??;
        core.publish_history(changes);
        let registry = core.registry();
        let agent = registry.get(&summary.agent_id)?;
        let _agent = registry.enter(&summary.agent_id, true).await?;
        agent.delete_conversation(&summary.native_id).await?;
        let actor = Arc::clone(self);
        let core = Arc::clone(&core);
        tokio::task::spawn_blocking(move || {
            let id = summary.id;
            let hidden = core.set_thread_deleted(ThreadSetDeletedParams {
                thread_id: id.clone(),
                deleted: true,
                purge: Some(true),
            });
            let raw = {
                let mut generation = actor.raw_generation.lock().unwrap();
                *generation = u64::MAX;
                core.home.remove_raw(&id)
            };
            let removed = core.store.remove(vec![id.clone()]).map(|changes| {
                core.publish_history(changes);
            });
            core.sessions.forget(&id);
            hidden?;
            raw?;
            removed
        })
        .await
        .map_err(internal)?
    }

    pub(crate) fn background_processes(&self) -> usize {
        let session = self.state.lock().unwrap().session.clone();
        session.map_or(0, |session| session.background_processes())
    }

    async fn release(&self, force: bool, idle: Option<Duration>) -> Result<()> {
        let core = self.core();
        let automatic = idle.is_some_and(|idle| !idle.is_zero());
        let agent_id = {
            let state = self.state.lock().unwrap();
            if state.session.is_none() {
                return Ok(());
            }
            if idle.is_some_and(|idle| !state.can_release_idle(idle)) {
                return Ok(());
            }
            state.summary.agent_id.clone()
        };
        let registry = core.registry();
        let _guard = if registry.get(&agent_id).is_ok() {
            registry.enter(&agent_id, false).await.ok()
        } else {
            None
        };
        let background = self.background_processes();
        if idle.is_some() && background > 0 {
            if automatic {
                return Ok(());
            }
            return Err(AgentError::new(
                ErrorCode::BackgroundWork,
                "Wait for the agent's background processes before editing history",
            ));
        }
        let (session, id, generation) = {
            let mut state = self.state.lock().unwrap();
            if !force && !state.pending.is_empty() {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Thread has unanswered requests",
                ));
            }
            if idle.is_some_and(|idle| !state.can_release_idle(idle)) {
                return Ok(());
            }
            let Some(session) = state.session.take() else {
                return Ok(());
            };
            let generation = state.generation;
            state.generation += 1;
            state.clear_queue(&core);
            state.cancel_pending(&core, |_| true);
            state.summary.live = false;
            state.status = ThreadStatus::Idle;
            state.update_status();
            state.changed_without_bump(&core);
            (session, state.summary.id.clone(), generation)
        };
        let reason = match (force, idle) {
            (true, _) => "shutdown",
            (false, Some(idle)) if idle.is_zero() => "history edit",
            (false, Some(_)) => "idle",
            (false, None) => "user detach",
        };
        core.home.log(&format!(
            "Released {id} ({reason}); {background} background process(es) were running"
        ));
        session.detach().await;
        self.persist_log(&core, &id, &session, generation);
        registry.request_release(&agent_id);
        // An explicit detach or history edit must retire the attached row before
        // callers can refresh history or purge the thread. Shutdown drains all writers.
        if let Some(actor) = core.sessions.get(&id).filter(|_| !force) {
            match tokio::task::spawn_blocking(move || actor.flush_index(true)).await {
                Ok(Ok(changes)) => core.publish_history(changes),
                Ok(Err(error)) => {
                    core.index_requested.notify_one();
                    core.home
                        .log(&format!("Writing detached thread {id}: {error}"));
                }
                Err(error) => return Err(internal(error)),
            }
        }
        Ok(())
    }

    async fn maintain(&self, idle: Option<Duration>) {
        let Ok(_operation) = self.operations.try_lock() else {
            return;
        };
        if let Some(idle) = idle {
            let _ = self.release(false, Some(idle)).await;
        }
        let log = {
            let state = self.state.lock().unwrap();
            state
                .session
                .as_ref()
                .filter(|_| {
                    state
                        .raw_saved_at
                        .is_none_or(|saved| saved < state.last_activity)
                })
                .map(|session| {
                    (
                        session.clone(),
                        state.summary.id.clone(),
                        state.generation,
                        state.last_activity,
                    )
                })
        };
        if let Some((session, id, generation, activity)) = log {
            if self.persist_log(&self.core(), &id, &session, generation) {
                let mut state = self.state.lock().unwrap();
                if state.generation == generation {
                    state.raw_saved_at = Some(activity);
                }
            }
        }
    }

    pub(crate) async fn shutdown(&self) {
        let _operation = self.operations.lock().await;
        let _ = self.release(true, None).await;
    }

    fn raw_page(
        core: &Core,
        session: Option<Arc<dyn Session>>,
        params: ThreadRawParams,
    ) -> Result<ThreadRawResult> {
        let limit = page_limit(params.limit, 500, 5000);
        let (mut entries, cursor, append, retained) = if let Some(session) = session {
            let page = session
                .wire_log()
                .read_page(params.cursor.as_deref(), limit);
            (
                page.entries,
                Some(page.cursor),
                page.append,
                Some(page.retained as u32),
            )
        } else {
            (core.home.read_raw(&params.thread_id)?, None, false, None)
        };
        let prefix_len = if append {
            None
        } else {
            let prefix = raw_prefix_len(&entries);
            entries.drain(
                prefix..prefix.max(entries.len().saturating_sub(limit.saturating_sub(prefix))),
            );
            Some(prefix as u32)
        };
        Ok(ThreadRawResult {
            entries,
            cursor,
            append: Some(append),
            prefix_len,
            retained,
        })
    }

    fn persist_log(
        &self,
        core: &Core,
        id: &str,
        session: &Arc<dyn Session>,
        generation: u64,
    ) -> bool {
        let mut previous = self.raw_generation.lock().unwrap();
        if generation < *previous {
            return true;
        }
        if let Err(error) = core.home.write_raw(id, &session.wire_log().snapshot()) {
            core.home.log(&format!("Wire log write failed: {error}"));
            return false;
        }
        *previous = generation;
        true
    }
}

pub(crate) fn message_text(kind: &ItemKind) -> Option<std::borrow::Cow<'_, str>> {
    use std::borrow::Cow;
    match kind {
        ItemKind::UserMessage { content } => Some(Cow::Owned(
            content
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        )),
        ItemKind::AgentMessage { text, .. } => Some(Cow::Borrowed(text)),
        _ => None,
    }
}

pub(crate) struct MessageSearch {
    finder: memchr::memmem::Finder<'static>,
    ascii: bool,
    /// The needle has no character a JSON writer escapes, so it appears verbatim in the raw JSON
    /// of any message whose text contains it.
    verbatim_in_json: bool,
    folded: Vec<u8>,
}

/// Lowercases `text` into `folded` when only ASCII letters change, which covers CJK and most
/// prose. Returns false when a non-ASCII character has another lowercase form.
fn fold_ascii(text: &str, folded: &mut Vec<u8>) -> bool {
    if !text.is_ascii() {
        let invariant = text.chars().filter(|c| !c.is_ascii()).all(|c| {
            let mut lower = c.to_lowercase();
            lower.next() == Some(c) && lower.next().is_none()
        });
        if !invariant {
            return false;
        }
    }
    folded.clear();
    folded.extend_from_slice(text.as_bytes());
    folded.make_ascii_lowercase();
    true
}

impl MessageSearch {
    pub(crate) fn new(query: &str) -> Option<Self> {
        if query.trim().is_empty() {
            return None;
        }
        let needle = query.to_lowercase();
        Some(Self {
            finder: memchr::memmem::Finder::new(needle.as_bytes()).into_owned(),
            ascii: needle.is_ascii(),
            verbatim_in_json: !needle
                .chars()
                .any(|c| c == '"' || c == '\\' || c == '/' || c.is_control()),
            folded: Vec::new(),
        })
    }

    /// Whether a stored JSON item can hold a match, checked on its raw text so that rows which
    /// cannot match are never parsed. False only when no field of `raw` can contain the needle.
    pub(crate) fn may_match_json(&mut self, raw: &str) -> bool {
        if !self.verbatim_in_json || memchr::memmem::find(raw.as_bytes(), b"\\u").is_some() {
            return true;
        }
        // Reject the common ASCII miss without lowercasing or copying the
        // entire JSON string. Kelvin sign and dotted I need Unicode folding.
        if self.ascii && self.finder.needle().len() <= 32 {
            let needle = self.finder.needle();
            let bytes = raw.as_bytes();
            if (needle.contains(&b'k') && raw.contains('\u{212a}'))
                || (needle.contains(&b'i') && raw.contains('\u{130}'))
            {
                return true;
            }
            let first = needle[0];
            return memchr::memchr2_iter(first, first.to_ascii_uppercase(), bytes).any(|start| {
                bytes
                    .get(start..start + needle.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(needle))
            });
        }
        if !self.fold(raw) {
            return true;
        }
        self.finder.find(&self.folded).is_some()
    }

    /// Lowercases `text` into `folded` as `to_lowercase` would for this needle. An ASCII needle
    /// only matches ASCII, which only ASCII letters and the Kelvin sign and dotted capital I
    /// lowercase to, so other characters need no check; that check cost most of a search
    /// through Chinese text.
    fn fold(&mut self, text: &str) -> bool {
        if !self.ascii {
            return fold_ascii(text, &mut self.folded);
        }
        if text.contains(['\u{212A}', '\u{130}']) {
            return false;
        }
        self.folded.clear();
        self.folded.extend_from_slice(text.as_bytes());
        self.folded.make_ascii_lowercase();
        true
    }

    #[cfg(feature = "codex")]
    pub(crate) fn find_folded(
        &self,
        id: &str,
        ordinal: u64,
        text: &str,
    ) -> Option<ThreadFindMatch> {
        let count = self.finder.find_iter(text.as_bytes()).count();
        Self::result(id, ordinal, count)
    }
    pub(crate) fn find(&mut self, id: &str, ordinal: u64, text: &str) -> Option<ThreadFindMatch> {
        let count = if text.is_ascii() {
            if !self.ascii {
                return None;
            }
            let bytes = text.as_bytes();
            let haystack = if bytes.iter().any(u8::is_ascii_uppercase) {
                self.folded.clear();
                self.folded.extend_from_slice(bytes);
                self.folded.make_ascii_lowercase();
                &self.folded
            } else {
                bytes
            };
            self.finder.find_iter(haystack).count()
        } else if self.fold(text) {
            self.finder.find_iter(&self.folded).count()
        } else {
            self.finder
                .find_iter(text.to_lowercase().as_bytes())
                .count()
        };
        Self::result(id, ordinal, count)
    }

    fn result(id: &str, ordinal: u64, count: usize) -> Option<ThreadFindMatch> {
        (count > 0).then(|| ThreadFindMatch {
            item_id: id.to_owned(),
            ordinal,
            count: u32::try_from(count).unwrap_or(u32::MAX),
        })
    }
}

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

impl Timeline {
    fn confirm_turn_end(&mut self, id: String) -> bool {
        self.by_id.get(&id).is_some_and(|&index| {
            matches!(
                self.items[index].kind,
                ItemKind::TurnEnd {
                    stop_reason: StopReason::EndTurn | StopReason::MaxTokens | StopReason::Refusal,
                    ..
                }
            )
        }) && self.confirmed_turn_ends.insert(id)
    }

    fn settle_tool(
        &mut self,
        call_id: &str,
        status: ToolStatus,
        exit_code: Option<i32>,
    ) -> Option<ThreadEvent> {
        let item = self.items.iter().rfind(|item| {
            matches!(&item.kind, ItemKind::ToolCall(tool)
            if tool.call_id == call_id && tool.status == ToolStatus::InProgress)
        })?;
        let ItemKind::ToolCall(mut tool) = item.kind.clone() else {
            return None;
        };
        tool.status = status;
        if let Some(code) = exit_code {
            for block in &mut tool.content {
                if let ToolContent::Terminal { exit_code, .. } = block {
                    *exit_code = Some(code);
                }
            }
        }
        let draft = ItemDraft {
            id: item.id.clone(),
            ts: item.ts,
            turn_id: item.turn_id.clone(),
            kind: ItemKind::ToolCall(tool),
        };
        Some(self.item(draft))
    }

    fn new(summary: ThreadSummary) -> Self {
        Self {
            status: summary.status,
            summary,
            session: None,
            generation: 0,
            last_activity: Instant::now(),
            last_access: Instant::now(),
            raw_saved_at: None,
            pending: HashMap::new(),
            queue: VecDeque::new(),
            steering_queue: None,
            queue_held: false,
            queue_seq: 0,
            accepted_sends: VecDeque::new(),
            options: Vec::new(),
            commands: Vec::new(),
            usage: ThreadUsage::default(),
            items: Arc::default(),
            paged_history: false,
            by_id: HashMap::new(),
            seq: 0,
            history_since: 0,
            events: VecDeque::new(),
            children: HashMap::new(),
            native_children: HashMap::new(),
            native_user_ids: HashMap::new(),
            confirmed_turn_ends: HashSet::new(),
            index_source: 0,
            index_pending: Default::default(),
            options_live: false,
            history_reload_needed: false,
            side_questions: 0,
            session_items: false,
            size_cache: None,
        }
    }

    fn record_send(&mut self, attempt: Option<(String, String)>) {
        if let Some(key) = attempt {
            if self.accepted_sends.len() == RETAINED_SENDS {
                self.accepted_sends.pop_front();
            }
            self.accepted_sends.push_back(key);
        }
    }

    fn page(&self, end: usize, limit: Option<u32>, defer: bool) -> ThreadItemsResult {
        let start = end.saturating_sub(page_limit(limit, 200, 2000));
        ThreadItemsResult {
            items: if defer {
                self.items[start..end].iter().map(page_item).collect()
            } else {
                self.items[start..end].to_vec()
            },
            has_more: start > 0,
        }
    }

    fn active(&self) -> bool {
        matches!(
            self.status,
            ThreadStatus::Running | ThreadStatus::AwaitingInput
        ) || !self.pending.is_empty()
    }

    /// A running turn, an open request, queued input or a side question still being answered.
    fn has_work(&self) -> bool {
        self.active()
            || !self.queue.is_empty()
            || self.steering_queue.is_some()
            || self.side_questions > 0
    }

    fn editable_history(&self) -> Result<ThreadSummary> {
        if self.has_work() {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Wait for the current turn, queued messages and side questions to finish before editing history",
            ));
        }
        if !self.summary.resumable {
            return Err(AgentError::new(
                ErrorCode::NotResumable,
                "Thread is read-only",
            ));
        }
        Ok(self.summary.clone())
    }

    fn can_release_idle(&self, idle: Duration) -> bool {
        !self.has_work() && self.last_activity.elapsed() >= idle
    }

    /// State that exists only here: queued prompts, an index or options write still to come, or
    /// a failure the user has not seen. Dropping the timeline would lose it.
    fn holds_unsaved(&self) -> bool {
        !self.queue.is_empty()
            || self.steering_queue.is_some()
            || self.side_questions > 0
            || self.index_pending.any()
            || self.summary.unseen_failure_id.is_some()
    }

    /// Count retained allocations, including spare capacity, without serializing
    /// message bodies or command logs under the session registry lock.
    fn retained_bytes(&mut self) -> usize {
        let stamp = (self.seq, self.items.len());
        if let Some((_, bytes)) = self
            .size_cache
            .filter(|(computed_at, _)| *computed_at == stamp)
        {
            return bytes;
        }
        let mut bytes =
            self.items.capacity() * size_of::<Item>() + self.by_id.capacity() * INDEX_ENTRY_BYTES;
        for item in self.items.iter() {
            bytes += item_heap(item) + item.id.len();
            if bytes > DORMANT_BYTES {
                break;
            }
        }
        for event in &self.events {
            if bytes > DORMANT_BYTES {
                break;
            }
            bytes += size_of::<ServerEvent>()
                + match event.as_ref() {
                    ServerEvent::Thread {
                        thread_id, event, ..
                    } => {
                        thread_id.capacity()
                            + match event {
                                ThreadEvent::ItemAdded { item }
                                | ThreadEvent::ItemUpdated { item } => item_heap(item),
                                ThreadEvent::TextDelta { item_id, delta } => {
                                    item_id.capacity() + delta.capacity()
                                }
                                other => json_len(other),
                            }
                    }
                    other => json_len(other),
                };
        }
        self.size_cache = Some((stamp, bytes));
        bytes
    }

    fn set_children(&mut self, children: Vec<(String, ThreadParent)>) {
        self.children.clear();
        for (child, link) in children {
            if let Some(call_id) = link.call_id {
                self.children.entry(call_id).or_default().push(child);
            }
        }
    }

    fn decorate(&self, kind: &mut ItemKind) {
        if let ItemKind::ToolCall(call) = kind {
            call.child_thread_ids = self
                .children
                .get(&call.call_id)
                .cloned()
                .unwrap_or_default();
        }
    }

    fn clear_items(&mut self) {
        self.size_cache = None;
        self.index_source += 1;
        self.index_pending.reset_items();
        if let Some(items) = Arc::get_mut(&mut self.items) {
            items.clear();
        } else {
            self.items = Arc::default();
        }
        self.by_id.clear();
        self.pending.clear();
        self.native_children.clear();
        self.native_user_ids.clear();
        self.confirmed_turn_ends.clear();
        self.usage = ThreadUsage::default();
        self.status = ThreadStatus::Idle;
        self.session_items = false;
    }

    /// A store with its own item IDs has not yet recorded every prompt of the session that just
    /// ended, or the end of its last turn, so replacing the session's items with it would hide
    /// the latest turns.
    fn store_behind(&self, transcript: &Transcript) -> bool {
        /// Prompts, and whether the last one's turn has ended.
        fn progress<'a>(
            kinds: impl DoubleEndedIterator<Item = &'a ItemKind> + Clone,
        ) -> (usize, bool) {
            let prompts = kinds
                .clone()
                .filter(|kind| matches!(kind, ItemKind::UserMessage { .. }))
                .count();
            let ended = kinds
                .rev()
                .take_while(|kind| !matches!(kind, ItemKind::UserMessage { .. }))
                .any(|kind| matches!(kind, ItemKind::TurnEnd { .. }));
            (prompts, ended)
        }
        if !transcript.store_ids || !self.session_items {
            return false;
        }
        let (stored, stored_ended) = progress(transcript.items.iter().map(|draft| &draft.kind));
        let (seen, seen_ended) = progress(self.items.iter().map(|item| &item.kind));
        stored < seen || (stored == seen && seen_ended && !stored_ended)
    }

    /// Replaces the timeline with stored history whose IDs cannot be matched to the session's.
    /// The sequence number it skips makes clients reopen the thread rather than patch it.
    fn rebuild(&mut self, transcript: Transcript) {
        self.clear_items();
        self.load_items(transcript.items);
        self.merge_history_usage(transcript.usage);
        self.update_status();
        self.events.clear();
        self.seq += 1;
        self.history_since = self.seq;
    }

    fn check_history_seq(&self, snapshot: Option<u64>) -> Result<()> {
        if snapshot.is_some_and(|seq| seq < self.history_since) {
            return Err(AgentError::new(
                ErrorCode::HistoryChanged,
                "Reopen the thread before paging",
            ));
        }
        Ok(())
    }

    fn merge_history_usage(&mut self, usage: ThreadUsage) {
        if usage.last_turn.is_some() {
            self.usage.last_turn = usage.last_turn;
        }
        if usage.total.is_some() {
            self.usage.total = usage.total;
        }
    }

    fn merge_history(&mut self, mut drafts: Vec<ItemDraft>) -> Vec<ThreadEvent> {
        if drafts.iter().any(|draft| {
            draft
                .turn_id
                .as_deref()
                .is_some_and(|id| id.starts_with("replay:"))
        }) {
            self.align_acp_replay(&mut drafts);
        }
        self.reuse_live_user_ids(&mut drafts);
        let mut events = Vec::new();
        for mut draft in drafts {
            if let Some(existing) = self.by_id.get(&draft.id).map(|&index| &self.items[index]) {
                draft.ts = draft.ts.or(existing.ts);
                if self.summary.agent_id == "deepseek" {
                    if let (ItemKind::ToolCall(stored), ItemKind::ToolCall(live)) =
                        (&mut draft.kind, &existing.kind)
                    {
                        let mut merged = live.clone();
                        if !matches!(
                            live.status,
                            arco_proto::ToolStatus::Completed | arco_proto::ToolStatus::Failed
                        ) {
                            merged.status = stored.status;
                        }
                        if merged.input.is_none() {
                            merged.input = stored.input.take();
                        }
                        if merged.output.is_none() {
                            merged.output = stored.output.take();
                        }
                        if merged.content.is_empty() {
                            std::mem::swap(&mut merged.content, &mut stored.content);
                        }
                        *stored = merged;
                    }
                }
                if let (
                    ItemKind::TurnEnd {
                        usage, duration_ms, ..
                    },
                    ItemKind::TurnEnd {
                        usage: old_usage,
                        duration_ms: old_duration,
                        ..
                    },
                ) = (&mut draft.kind, &existing.kind)
                {
                    *usage = usage.take().or_else(|| old_usage.clone());
                    *duration_ms = duration_ms.or(*old_duration);
                }
            }
            self.decorate(&mut draft.kind);
            let unchanged = self.by_id.get(&draft.id).is_some_and(|index| {
                let item = &self.items[*index];
                item.kind == draft.kind && item.ts == draft.ts && item.turn_id == draft.turn_id
            });
            if !unchanged {
                events.push(self.apply_item(draft, true, true).unwrap());
            }
        }
        events
    }

    fn reuse_live_user_ids(&self, drafts: &mut [ItemDraft]) {
        if !drafts.iter().any(|draft| {
            matches!(draft.kind, ItemKind::UserMessage { .. })
                && !self.by_id.contains_key(&draft.id)
        }) {
            return;
        }
        #[derive(Default)]
        struct Matches<'a> {
            all: VecDeque<usize>,
            by_turn: HashMap<Option<&'a str>, VecDeque<usize>>,
        }
        fn front(items: &mut VecDeque<usize>, claimed: &HashSet<usize>) -> Option<usize> {
            while items.front().is_some_and(|index| claimed.contains(index)) {
                items.pop_front();
            }
            items.front().copied()
        }
        let history_ids: HashSet<_> = drafts.iter().map(|draft| draft.id.clone()).collect();
        let turns: HashSet<_> = drafts
            .iter()
            .filter_map(|draft| draft.turn_id.clone())
            .collect();
        let mut candidates: HashMap<&[ContentBlock], Matches<'_>> = HashMap::new();
        for (index, item) in self.items.iter().enumerate() {
            if let ItemKind::UserMessage { content } = &item.kind {
                if history_ids.contains(&item.id) {
                    continue;
                }
                let matched = candidates.entry(content).or_default();
                matched.all.push_back(index);
                let turn = item.turn_id.as_deref().filter(|id| turns.contains(*id));
                matched.by_turn.entry(turn).or_default().push_back(index);
            }
        }
        let mut claimed = HashSet::new();
        let mut new_ids = HashSet::new();
        for draft in drafts {
            if self.by_id.contains_key(&draft.id) || new_ids.contains(&draft.id) {
                continue;
            }
            let index = match &draft.kind {
                ItemKind::UserMessage { content } => {
                    candidates.get_mut(content.as_slice()).and_then(|matched| {
                        if let Some(turn) = draft.turn_id.as_deref() {
                            [None, Some(turn)]
                                .into_iter()
                                .filter_map(|key| {
                                    matched
                                        .by_turn
                                        .get_mut(&key)
                                        .and_then(|items| front(items, &claimed))
                                })
                                .min()
                        } else {
                            front(&mut matched.all, &claimed)
                        }
                    })
                }
                _ => None,
            };
            if let Some(index) = index {
                claimed.insert(index);
                let existing = &self.items[index];
                draft.id.clone_from(&existing.id);
                draft.ts = draft.ts.or(existing.ts);
            } else {
                new_ids.insert(draft.id.clone());
            }
        }
    }

    fn matches_deepseek_image_message(&self, stored: &ItemKind, live: &ItemKind) -> bool {
        if self.summary.agent_id != "deepseek" {
            return false;
        }
        let (ItemKind::UserMessage { content: stored }, ItemKind::UserMessage { content: live }) =
            (stored, live)
        else {
            return false;
        };
        stored.len() == live.len()
            && stored.iter().zip(live).all(|(stored, live)| {
                stored == live
                    || matches!((stored, live), (
                ContentBlock::Image { mime_type: stored, data: None, uri: None },
                ContentBlock::Image { mime_type: live, .. }
            ) if stored == live)
            })
    }

    fn align_acp_replay(&self, drafts: &mut Vec<ItemDraft>) {
        let visible = |kind: &ItemKind| {
            matches!(
                kind,
                ItemKind::UserMessage { .. } | ItemKind::AgentMessage { .. }
            )
        };
        let mut messages = HashMap::new();
        let mut turns = HashMap::new();
        let native_ids: HashSet<_> = drafts.iter().map(|draft| draft.id.as_str()).collect();
        for (stored, live) in drafts
            .iter()
            .filter(|draft| visible(&draft.kind))
            .zip(self.items.iter().filter(|item| visible(&item.kind)))
        {
            if stored.id != live.id
                && ((stored.kind != live.kind
                    && !self.matches_deepseek_image_message(&stored.kind, &live.kind))
                    || native_ids.contains(live.id.as_str())
                    || self.by_id.contains_key(&stored.id))
            {
                break;
            }
            messages.insert(stored.id.clone(), live);
            if let (Some(stored_turn), Some(live_turn)) = (&stored.turn_id, &live.turn_id) {
                turns.insert(stored_turn.clone(), live_turn);
            }
        }
        let endings: HashMap<_, _> = self
            .items
            .iter()
            .filter(|item| matches!(item.kind, ItemKind::TurnEnd { .. }))
            .filter_map(|item| Some((item.turn_id.as_ref()?, item)))
            .collect();
        let mut represented_endings = HashSet::new();
        drafts.retain_mut(|draft| {
            if let Some(live) = messages.get(&draft.id) {
                draft.id.clone_from(&live.id);
                draft.ts = draft.ts.or(live.ts);
                if self.matches_deepseek_image_message(&draft.kind, &live.kind) {
                    draft.kind = live.kind.clone();
                }
            }
            if let Some(turn) = draft.turn_id.as_ref().and_then(|id| turns.get(id)) {
                draft.turn_id = Some((*turn).clone());
                if matches!(draft.kind, ItemKind::TurnEnd { .. }) {
                    if !represented_endings.insert(*turn) {
                        return false;
                    }
                    if let Some(live) = endings.get(turn) {
                        draft.id.clone_from(&live.id);
                        if let (
                            ItemKind::TurnEnd {
                                usage,
                                duration_ms,
                                stop_reason,
                            },
                            ItemKind::TurnEnd {
                                usage: old_usage,
                                duration_ms: old_duration,
                                stop_reason: old_reason,
                            },
                        ) = (&mut draft.kind, &live.kind)
                        {
                            *usage = usage.take().or_else(|| old_usage.clone());
                            *duration_ms = duration_ms.or(*old_duration);
                            *stop_reason = *old_reason;
                        }
                        draft.ts = draft.ts.or(live.ts);
                    }
                }
            }
            true
        });
    }

    fn item(&mut self, draft: ItemDraft) -> ThreadEvent {
        self.apply_item(draft, false, true).unwrap()
    }

    fn load_items(&mut self, drafts: Vec<ItemDraft>) {
        Arc::make_mut(&mut self.items).reserve(drafts.len());
        self.by_id.reserve(drafts.len());
        for draft in drafts {
            self.apply_item(draft, false, false);
        }
    }

    fn apply_item(
        &mut self,
        mut draft: ItemDraft,
        from_history: bool,
        emit: bool,
    ) -> Option<ThreadEvent> {
        if let ItemKind::ToolCall(call) = &draft.kind {
            if !call.child_thread_ids.is_empty() {
                self.native_children
                    .insert(call.call_id.clone(), call.child_thread_ids.clone());
            }
        }
        self.decorate(&mut draft.kind);
        let next = self.items.len();
        let index = *self.by_id.entry(draft.id.clone()).or_insert(next);
        let item = Item {
            id: draft.id,
            ordinal: index as u64 + 1,
            ts: draft.ts,
            turn_id: draft.turn_id,
            kind: draft.kind,
        };
        if let ItemKind::TurnEnd {
            stop_reason, usage, ..
        } = &item.kind
        {
            let update_turn_status = !from_history
                || !self.items.get(index + 1..).is_some_and(|later| {
                    later
                        .iter()
                        .any(|later| matches!(later.kind, ItemKind::TurnEnd { .. }))
                });
            if update_turn_status {
                self.status = if *stop_reason == StopReason::Error {
                    ThreadStatus::Error
                } else {
                    ThreadStatus::Idle
                };
                if let Some(usage) = usage {
                    self.usage.last_turn = Some(usage.clone());
                }
            }
        }
        if let ItemKind::Request(request) = &item.kind {
            if request.resolution.is_none() {
                self.pending.insert(request.request_id.clone(), index);
            } else {
                self.pending.remove(&request.request_id);
            }
        }
        let event = emit.then(|| {
            if index == next {
                ThreadEvent::ItemAdded { item: item.clone() }
            } else {
                ThreadEvent::ItemUpdated { item: item.clone() }
            }
        });
        if emit && !from_history {
            self.index_pending.item(index, true);
        }
        if index == next {
            Arc::make_mut(&mut self.items).push(item);
        } else {
            Arc::make_mut(&mut self.items)[index] = item;
        }
        event
    }

    fn delta(&mut self, item_id: String, delta: String) -> Option<ThreadEvent> {
        let index = *self.by_id.get(&item_id)?;
        match &mut Arc::make_mut(&mut self.items)[index].kind {
            ItemKind::AgentMessage { text, .. } => {
                let previous_size = text.len().max(32).ilog2();
                text.push_str(&delta);
                // Checkpoint at doubling sizes while text is arriving, then flush its final tail.
                self.index_pending
                    .item(index, text.len().max(32).ilog2() != previous_size);
            }
            ItemKind::Reasoning { text, .. } => text.push_str(&delta),
            ItemKind::ToolCall(call) => {
                call.append_output(&delta);
                self.index_pending.item(index, false);
            }
            _ => return None,
        }
        Some(ThreadEvent::TextDelta { item_id, delta })
    }

    fn remove_queued(&mut self, core: &Core, queue_id: &str) -> bool {
        let Some(index) = self.queue.iter().position(|entry| entry.id == queue_id) else {
            return false;
        };
        let _ = self.queue.remove(index);
        self.queue_held &= !self.queue.is_empty();
        self.emit_queue(core);
        true
    }

    fn enqueue(
        &mut self,
        core: &Core,
        content: Vec<ContentBlock>,
        attempt: Option<(String, String)>,
    ) -> Result<()> {
        if self.queue.len() >= 32 {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Thread input queue is full",
            ));
        }
        self.queue_seq += 1;
        let id = format!("q:{}", self.queue_seq);
        self.queue.push_back(QueuedMessage { id, content });
        self.queue_held = false;
        self.record_send(attempt);
        self.emit_queue(core);
        Ok(())
    }

    fn clear_queue(&mut self, core: &Core) {
        self.queue_held = false;
        if !self.queue.is_empty() {
            self.queue.clear();
            self.emit_queue(core);
        }
    }

    fn emit_queue(&mut self, core: &Core) {
        let messages = self.queue.iter().cloned().collect();
        self.emit(core, ThreadEvent::Queue { messages });
    }

    fn notice(&mut self, text: String) -> ThreadEvent {
        self.notice_with_level(NoticeLevel::Error, text)
    }

    fn notice_with_level(&mut self, level: NoticeLevel, text: String) -> ThreadEvent {
        self.item(ItemDraft {
            id: format!("arco:notice:{}", self.items.len()),
            ts: Some(now()),
            turn_id: None,
            kind: ItemKind::Notice {
                level,
                text,
                detail: None,
            },
        })
    }

    /// Options the agent's session reported; they are remembered for the thread.
    fn set_options(&mut self, options: &[ConfigOption]) {
        self.show_options(options);
        self.options_live = true;
        self.index_pending.options();
    }

    /// Options shown until the session reports its own.
    fn show_options(&mut self, options: &[ConfigOption]) {
        self.options = options.to_vec();
        if let Some(model) = options
            .iter()
            .find(|option| option.category == ConfigCategory::Model)
        {
            self.summary.model = Some(model.current_value.clone());
        }
    }

    fn resolve(&mut self, id: &str, resolution: RequestResolution) -> Option<ThreadEvent> {
        let item = &mut Arc::make_mut(&mut self.items)[self.pending.remove(id)?];
        if let ItemKind::Request(request) = &mut item.kind {
            request.resolution = Some(resolution);
        }
        if self.pending.is_empty() && self.status == ThreadStatus::AwaitingInput {
            self.status = ThreadStatus::Running;
        }
        Some(ThreadEvent::ItemUpdated { item: item.clone() })
    }

    fn cancel_pending(&mut self, core: &Core, matches: impl Fn(&Item) -> bool) {
        let requests: Vec<_> = self
            .pending
            .iter()
            .filter(|&(_, index)| matches(&self.items[*index]))
            .map(|(id, _)| id.clone())
            .collect();
        for request in requests {
            if let Some(event) = self.resolve(&request, RequestResolution::Cancelled) {
                self.emit(core, event);
            }
        }
    }

    fn update_status(&mut self) {
        if self.status != ThreadStatus::Error {
            self.summary.unseen_failure_id = None;
        }
        self.summary.status = if self.pending.is_empty() {
            self.status
        } else {
            ThreadStatus::AwaitingInput
        };
    }

    fn update_live_status(&mut self, previous: ThreadStatus) {
        if self.status == ThreadStatus::Error && previous != ThreadStatus::Error {
            self.summary.unseen_failure_id = Some(crate::home::secret(16).unwrap_or_else(|_| {
                let next = NEXT_FAILURE.fetch_add(1, Ordering::Relaxed);
                format!("{}:{next}", now())
            }));
        }
        self.update_status();
    }

    fn emit(&mut self, core: &Core, event: ThreadEvent) {
        self.seq += 1;
        let event = Arc::new(ServerEvent::Thread {
            thread_id: self.summary.id.clone(),
            seq: self.seq,
            event,
        });
        if self.events.len() == RETAINED_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(event.clone());
        core.broadcast(event);
    }

    fn changed(&mut self, core: &Core) {
        self.summary.updated_at = self.summary.updated_at.max(now());
        self.changed_without_bump(core);
    }

    fn changed_without_bump(&mut self, core: &Core) {
        self.emit(
            core,
            ThreadEvent::Summary {
                thread: core.overlay(self.summary.clone()),
            },
        );
        self.publish_change(core);
    }

    fn publish_change(&mut self, core: &Core) {
        self.index_pending.summary();
        core.index_requested.notify_one();
        core.publish_thread_change(self.summary.clone());
    }
}

/// A budget estimate, not an allocator census. Keep the serialized-size
/// fallback for infrequent structured metadata, never for large terminal blocks.
pub(crate) fn item_heap(item: &Item) -> usize {
    let optional = |s: &Option<String>| s.as_ref().map_or(0, String::capacity);
    let fields = item.id.capacity() + optional(&item.turn_id);
    fields
        + match &item.kind {
            ItemKind::AgentMessage { text, .. } | ItemKind::Reasoning { text, .. } => {
                text.capacity()
            }
            ItemKind::UserMessage { content } => {
                content.capacity() * size_of::<ContentBlock>()
                    + content
                        .iter()
                        .map(|part| match part {
                            ContentBlock::Text { text } => text.capacity(),
                            ContentBlock::Image {
                                mime_type,
                                data,
                                uri,
                            } => mime_type.capacity() + optional(data) + optional(uri),
                            ContentBlock::File { path, name } => path.capacity() + optional(name),
                        })
                        .sum::<usize>()
            }
            ItemKind::ToolCall(call) => {
                let metadata = |v: &Option<serde_json::Value>| {
                    v.as_ref().map_or(0, |v| match v {
                        serde_json::Value::String(s) => s.capacity(),
                        _ => json_len(v),
                    })
                };
                call.call_id.capacity()
                    + optional(&call.name)
                    + call.title.capacity()
                    + metadata(&call.input)
                    + metadata(&call.output)
                    + call.child_thread_ids.capacity() * size_of::<String>()
                    + call
                        .child_thread_ids
                        .iter()
                        .map(String::capacity)
                        .sum::<usize>()
                    + call.locations.capacity() * size_of::<ToolLocation>()
                    + call
                        .locations
                        .iter()
                        .map(|l| l.path.capacity())
                        .sum::<usize>()
                    + call.content.capacity() * size_of::<ToolContent>()
                    + call
                        .content
                        .iter()
                        .map(|block| match block {
                            ToolContent::Text { text } => text.capacity(),
                            ToolContent::Terminal {
                                command,
                                cwd,
                                output,
                                ..
                            } => optional(command) + optional(cwd) + output.capacity(),
                            ToolContent::Diff {
                                path,
                                old_text,
                                new_text,
                                unified,
                            } => {
                                path.capacity()
                                    + optional(old_text)
                                    + optional(new_text)
                                    + optional(unified)
                            }
                            ToolContent::Image { mime_type, data } => {
                                mime_type.capacity() + data.capacity()
                            }
                        })
                        .sum::<usize>()
            }
            other => json_len(other),
        }
}

fn json_len(value: &impl serde::Serialize) -> usize {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    let _ = serde_json::to_writer(&mut count, value);
    count.0
}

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

fn new_summary(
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
mod tests {
    use super::*;

    fn user(id: &str, turn_id: Option<&str>, text: &str) -> ItemDraft {
        ItemDraft {
            id: id.into(),
            ts: None,
            turn_id: turn_id.map(Into::into),
            kind: ItemKind::UserMessage {
                content: vec![ContentBlock::Text { text: text.into() }],
            },
        }
    }

    fn user_count(state: &Timeline) -> usize {
        state
            .items
            .iter()
            .filter(|item| matches!(item.kind, ItemKind::UserMessage { .. }))
            .count()
    }

    #[test]
    fn deepseek_history_merge_keeps_live_tool_details_and_image_data() {
        let mut state = Timeline::new(new_summary("deepseek", "dsh", "DSH".into(), None));
        let image = |data| ContentBlock::Image {
            mime_type: "image/png".into(),
            data,
            uri: None,
        };
        let request = |id: &str, turn: &str, data| ItemDraft {
            id: id.into(),
            ts: None,
            turn_id: Some(turn.into()),
            kind: ItemKind::UserMessage {
                content: vec![image(data)],
            },
        };
        state.item(request("local-image", "live", Some("live-image".into())));
        let call = arco_proto::ToolCall {
            call_id: "example".into(),
            kind: arco_proto::ToolKind::Edit,
            name: Some("edit".into()),
            title: "Edit the test file".into(),
            status: arco_proto::ToolStatus::Completed,
            input: None,
            output: None,
            content: vec![arco_proto::ToolContent::Text {
                text: "Live detail".into(),
            }],
            locations: vec![arco_proto::ToolLocation {
                path: "test.txt".into(),
                line: Some(1),
            }],
            child_thread_ids: Vec::new(),
        };
        let mut tool = ItemDraft {
            id: "tool:example".into(),
            ts: None,
            turn_id: Some("live".into()),
            kind: ItemKind::ToolCall(call.clone()),
        };
        state.item(tool.clone());
        let ItemKind::ToolCall(stored) = &mut tool.kind else {
            unreachable!()
        };
        stored.kind = arco_proto::ToolKind::Other;
        stored.title = "edit".into();
        stored.status = arco_proto::ToolStatus::Failed;
        stored.locations.clear();
        stored.content.clear();
        tool.turn_id = Some("replay:dsh:1:1".into());
        state.merge_history(vec![
            request("message:user:1", "replay:dsh:1:1", None),
            tool,
        ]);
        assert_eq!(state.items.len(), 2);
        assert_eq!(
            state.items[0].kind,
            request("local-image", "live", Some("live-image".into())).kind
        );
        assert_eq!(state.items[1].kind, ItemKind::ToolCall(call));
    }

    #[test]
    fn store_history_with_its_own_ids_replaces_session_items_once_complete() {
        let mut state = Timeline::new(new_summary("antigravity", "c1", "c1".into(), None));
        let session = |turn: usize, prompt: &str| {
            let turn_id = format!("acp:1:turn:{turn}");
            [
                user(&format!("acp:1:user:{turn}"), Some(&turn_id), prompt),
                assistant(&format!("acp:1:message:{turn}"), Some(&turn_id), "answer"),
                ItemDraft::turn_end(&turn_id, StopReason::EndTurn, None, Some(5), None),
            ]
        };
        let store = |turns: &[&str]| Transcript {
            items: turns
                .iter()
                .enumerate()
                .flat_map(|(index, prompt)| {
                    let turn_id = format!("turn-{index}");
                    [
                        user(&format!("step-{index}"), Some(&turn_id), prompt),
                        assistant(&format!("step-{index}-text"), Some(&turn_id), "answer"),
                        ItemDraft::turn_end(&turn_id, StopReason::EndTurn, None, None, None),
                    ]
                })
                .collect(),
            store_ids: true,
            ..Transcript::default()
        };
        for item in session(1, "first").into_iter().chain(session(2, "second")) {
            state.item(item);
        }
        state.session_items = true;
        let seq = state.seq;

        assert!(state.store_behind(&store(&["first"])));
        assert!(!state.store_behind(&Transcript {
            store_ids: false,
            ..store(&["first"])
        }));
        let mut unanswered = store(&["first", "second"]);
        unanswered.items.truncate(4);
        assert!(
            state.store_behind(&unanswered),
            "the last answer is not stored yet"
        );
        let complete = store(&["first", "second"]);
        assert!(!state.store_behind(&complete));
        state.rebuild(complete.clone());
        assert_eq!(
            state.seq,
            seq + 1,
            "the skipped number makes clients reopen"
        );
        assert!(!state.session_items);
        let ids: Vec<_> = state.items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "step-0",
                "step-0-text",
                "turn-0:end",
                "step-1",
                "step-1-text",
                "turn-1:end"
            ]
        );
        assert_eq!(user_count(&state), 2);
        assert_eq!(state.items[3].turn_id.as_deref(), Some("turn-1"));
        assert!(!state.store_behind(&store(&["first"])));
        assert!(state.merge_history(complete.items).is_empty());
    }
    #[test]
    fn history_user_message_reuses_live_local_id() {
        let mut state = Timeline::new(new_summary("codex", "t1", "t1".into(), None));
        state.item(user("local-user:1", None, "question"));
        state.item(user("local-user:2", None, "second"));
        let events = state.merge_history(vec![
            user("native-1", Some("turn-1"), "question"),
            user("native-2", Some("turn-2"), "second"),
        ]);
        assert_eq!(user_count(&state), 2);
        assert_eq!(events.len(), 2);
        assert!(
            events
                .iter()
                .all(|event| matches!(event, ThreadEvent::ItemUpdated { .. }))
        );
        assert_eq!(state.items[0].id, "local-user:1");
        assert_eq!(state.items[0].turn_id.as_deref(), Some("turn-1"));
    }

    #[test]
    fn identical_history_user_messages_are_each_matched_once() {
        let mut state = Timeline::new(new_summary("codex", "t1", "t1".into(), None));
        state.item(user("local-user:1", None, "again"));
        state.merge_history(vec![
            user("native-1", Some("turn-1"), "again"),
            user("native-2", Some("turn-2"), "again"),
        ]);
        assert_eq!(user_count(&state), 2);
    }

    #[test]
    fn acp_replay_aligns_repeated_turns_by_order_and_keeps_live_completion() {
        let mut state = Timeline::new(new_summary("kiro", "session", "Test".into(), None));
        let items = |prefix: &str, duration_ms| {
            (0..2)
                .flat_map(|index| {
                    let turn = format!("{prefix}:{index}");
                    [
                        user(&format!("{turn}:user"), Some(&turn), "Repeat"),
                        ItemDraft {
                            id: format!("{turn}:answer"),
                            turn_id: Some(turn.clone()),
                            ts: None,
                            kind: ItemKind::AgentMessage {
                                text: "Done".into(),
                                streaming: false,
                            },
                        },
                        ItemDraft::turn_end(&turn, StopReason::EndTurn, None, duration_ms, None),
                    ]
                })
                .collect::<Vec<_>>()
        };
        for item in items("acp:live", Some(42)) {
            state.item(item);
        }
        let mut replay = items("replay:stored", None);
        replay.push(user("external", Some("replay:external"), "New"));
        assert_eq!(state.merge_history(replay.clone()).len(), 1);
        assert!(state.merge_history(replay).is_empty());
        assert_eq!(state.items.len(), 7);
        assert!(matches!(
            state.items[2].kind,
            ItemKind::TurnEnd {
                duration_ms: Some(42),
                ..
            }
        ));
        assert!(matches!(
            state.items[5].kind,
            ItemKind::TurnEnd {
                duration_ms: Some(42),
                ..
            }
        ));
    }

    fn assistant(id: &str, turn_id: Option<&str>, text: &str) -> ItemDraft {
        ItemDraft {
            id: id.into(),
            ts: None,
            turn_id: turn_id.map(Into::into),
            kind: ItemKind::AgentMessage {
                text: text.into(),
                streaming: false,
            },
        }
    }

    #[test]
    fn consecutive_identical_user_messages_stay_deduped_across_rescans() {
        let mut state = Timeline::new(new_summary("codex", "t1", "t1".into(), None));
        state.item(user("local-user:1", None, "ping"));
        state.item(user("local-user:2", None, "ping"));

        let first_rescan = vec![
            user("native-1", Some("turn-1"), "ping"),
            user("native-2", Some("turn-2"), "ping"),
        ];
        assert_eq!(state.merge_history(first_rescan.clone()).len(), 2);
        assert_eq!(user_count(&state), 2);
        assert!(state.merge_history(first_rescan).is_empty());

        let full_rescan = vec![
            user("native-1", Some("turn-1"), "ping"),
            user("native-2", Some("turn-2"), "ping"),
            user("native-3", Some("turn-3"), "ping"),
        ];
        assert_eq!(state.merge_history(full_rescan.clone()).len(), 1);
        assert_eq!(user_count(&state), 3);
        assert!(state.merge_history(full_rescan).is_empty());
    }

    #[test]
    fn steer_consecutive_user_messages_and_synthetic_turn_ids_reconcile() {
        let mut state = Timeline::new(new_summary("codex", "t1", "t1".into(), None));
        state.item(user("local-1", Some("live-turn-1"), "start"));
        state.item(user("local-2", Some("live-turn-1"), "steer"));

        let history = vec![
            user("native-u1", Some("turn-1"), "start"),
            user("native-u2", Some("turn-1"), "steer"),
            assistant("native-a1", Some("turn-1"), "handled both"),
        ];
        let events = state.merge_history(history.clone());
        assert_eq!(events.len(), 3);
        assert_eq!(user_count(&state), 2);
        assert_eq!(state.items.len(), 3);
        assert_eq!(state.items[0].id, "local-1");
        assert_eq!(state.items[1].id, "local-2");
        assert_eq!(state.items[0].turn_id.as_deref(), Some("turn-1"));
        assert_eq!(state.items[1].turn_id.as_deref(), Some("turn-1"));
        assert!(state.merge_history(history).is_empty());
    }

    #[test]
    fn detach_rescan_preserves_live_turn_end_metadata_when_history_omits_it() {
        let mut state = Timeline::new(new_summary("claude", "c1", "c1".into(), None));
        let usage = TokenUsage {
            input: Some(100),
            cached_input: None,
            output: Some(25),
            reasoning: None,
            context_used: Some(125),
            context_window: Some(200_000),
        };
        state.item(ItemDraft {
            id: "u1".into(),
            ts: Some(1000),
            turn_id: Some("t1".into()),
            kind: ItemKind::UserMessage {
                content: vec![ContentBlock::Text { text: "hi".into() }],
            },
        });
        state.item(ItemDraft::turn_end(
            "t1",
            StopReason::EndTurn,
            Some(2000),
            Some(320),
            Some(usage.clone()),
        ));

        let events = state.merge_history(vec![
            user("u1", Some("t1"), "hi"),
            ItemDraft::turn_end("t1", StopReason::EndTurn, None, None, None),
        ]);
        assert!(events.is_empty());
        assert_eq!(state.items[0].ts, Some(1000));
        assert_eq!(state.items[1].ts, Some(2000));
        assert!(matches!(
            &state.items[1].kind,
            ItemKind::TurnEnd {
                duration_ms: Some(320),
                usage: Some(u),
                ..
            } if *u == usage
        ));
    }

    #[test]
    fn updating_earlier_error_turn_end_does_not_overwrite_latest_idle_status() {
        let mut state = Timeline::new(new_summary("codex", "t1", "t1".into(), None));
        state.item(user("u1", Some("t1"), "first"));
        state.item(ItemDraft::turn_end(
            "t1",
            StopReason::Error,
            Some(1000),
            None,
            None,
        ));
        state.item(user("u2", Some("t2"), "second"));
        state.item(ItemDraft::turn_end(
            "t2",
            StopReason::EndTurn,
            Some(2000),
            Some(50),
            None,
        ));
        state.update_status();
        assert_eq!(state.summary.status, ThreadStatus::Idle);

        state.merge_history(vec![
            user("u1", Some("t1"), "first"),
            ItemDraft::turn_end("t1", StopReason::Error, Some(1000), Some(12), None),
            user("u2", Some("t2"), "second"),
            ItemDraft::turn_end("t2", StopReason::EndTurn, Some(2000), Some(50), None),
        ]);
        state.update_status();
        assert_eq!(state.summary.status, ThreadStatus::Idle);
    }

    #[test]
    fn live_reused_turn_end_id_still_marks_thread_idle() {
        let mut state = Timeline::new(new_summary("codex", "t1", "t1".into(), None));
        state.item(ItemDraft::turn_end(
            "end",
            StopReason::EndTurn,
            Some(1000),
            None,
            None,
        ));
        state.item(ItemDraft::turn_end(
            "interrupt",
            StopReason::Cancelled,
            Some(1500),
            None,
            None,
        ));
        state.status = ThreadStatus::Running;
        state.update_status();
        assert_eq!(state.summary.status, ThreadStatus::Running);

        state.item(ItemDraft::turn_end(
            "end",
            StopReason::EndTurn,
            Some(2000),
            Some(40),
            None,
        ));
        state.update_status();
        assert_eq!(state.status, ThreadStatus::Idle);
        assert_eq!(state.summary.status, ThreadStatus::Idle);
    }

    struct QuietSession;

    #[arco_agent_api::async_trait]
    impl Session for QuietSession {
        fn native_id(&self) -> &str {
            "live"
        }
        async fn send(&self, _: Vec<ContentBlock>) -> Result<()> {
            Ok(())
        }
        async fn interrupt(&self) -> Result<()> {
            Ok(())
        }
        async fn set_option(&self, _: &str, _: &str) -> Result<Vec<ConfigOption>> {
            Ok(Vec::new())
        }
        async fn respond(&self, _: &str, _: RequestResolution) -> Result<()> {
            Ok(())
        }
        async fn detach(&self) {}
        fn wire_log(&self) -> Arc<arco_agent_api::WireLog> {
            Arc::new(arco_agent_api::WireLog::default())
        }
    }

    /// A thread whose only item is an agent message of `text_bytes` bytes, last used at `used`.
    fn dormant(id: &str, text_bytes: usize, used: Instant) -> Arc<Thread> {
        let mut state = Timeline::new(new_summary("codex", id, id.into(), None));
        state.load_items(vec![assistant("message", None, &"x".repeat(text_bytes))]);
        state.last_access = used;
        state.last_activity = used;
        Arc::new(Thread {
            operations: AsyncMutex::new(()),
            state: Mutex::new(state),
            core: Weak::new(),
            index_writer: Mutex::new(live_index::Cache::default()),
            raw_generation: Mutex::new(0),
        })
    }

    #[tokio::test]
    async fn active_list_observes_an_unflushed_failure_and_its_acknowledgment() {
        let root = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let core = Core::new(home, crate::registry::Registry::default());
        let mut summary = new_summary("codex", "active", "active".into(), None);
        summary.live = true;
        summary.status = ThreadStatus::Idle;
        core.store.attached(&summary, &summary.title).unwrap();
        let mut state = Timeline::new(summary);
        state.summary.status = ThreadStatus::Error;
        state.summary.unseen_failure_id = Some("failed".into());
        let actor = core.sessions.insert(Arc::new(Thread::new(&core, state)));
        let list = core.active_threads().unwrap();
        assert_eq!(list.threads.len(), 1);
        assert_eq!(list.threads[0].unseen_failure_id.as_deref(), Some("failed"));
        actor.acknowledge_failure("failed");
        assert!(core.active_threads().unwrap().threads.is_empty());
    }

    #[test]
    fn json_filter_never_drops_an_actual_case_folded_match() {
        for (text, query) in [
            ("MiXeD", "mixed"),
            ("Key", "key"),
            ("İ", "i"),
            ("A/B", "a/b"),
            ("Quote \"", "\""),
            ("中文 É", "é"),
            ("123", "2"),
            ("line\nbreak", "line\n"),
            (
                "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            ),
        ] {
            let mut search = MessageSearch::new(query).unwrap();
            assert!(search.find("a", 1, text).is_some());
            assert!(search.may_match_json(&serde_json::to_string(text).unwrap()));
        }
        assert!(
            MessageSearch::new("key")
                .unwrap()
                .may_match_json(r#""\u006bey""#)
        );
    }

    #[test]
    fn fork_snapshot_keeps_its_original_tail_across_delta_and_reload() {
        let actor = dormant("fork", 10, Instant::now());
        let mut state = actor.state.lock().unwrap();
        let snapshot = state.items.clone();
        state.delta("message".into(), "next".into()).unwrap();
        assert_ne!(state.items[0], snapshot[0]);
        let updated = state.items.clone();
        state.clear_items();
        assert!(state.items.is_empty());
        assert_eq!(message_text(&snapshot[0].kind).unwrap(), "xxxxxxxxxx");
        assert_eq!(message_text(&updated[0].kind).unwrap(), "xxxxxxxxxxnext");
    }

    #[test]
    fn deferred_pages_keep_the_source_and_all_other_blocks() {
        let mut state = Timeline::new(new_summary("codex", "id", "test".into(), None));
        let terminal = |n| ToolContent::Terminal {
            command: Some("task".into()),
            cwd: None,
            output: "z".repeat(n),
            output_deferred: None,
            exit_code: Some(0),
        };
        let mut call = ToolCall {
            call_id: "tool".into(),
            kind: ToolKind::Execute,
            name: None,
            title: "task".into(),
            status: ToolStatus::Completed,
            input: None,
            output: None,
            content: vec![
                terminal(8192),
                terminal(8193),
                ToolContent::Text {
                    text: "keep".into(),
                },
            ],
            locations: Vec::new(),
            child_thread_ids: Vec::new(),
        };
        for status in [
            ToolStatus::Completed,
            ToolStatus::Failed,
            ToolStatus::Cancelled,
            ToolStatus::InProgress,
            ToolStatus::Pending,
        ] {
            call.status = status;
            let original = Item {
                id: "id".into(),
                ordinal: 1,
                turn_id: None,
                ts: None,
                kind: ItemKind::ToolCall(call.clone()),
            };
            state.items = Arc::new(vec![original.clone()]);
            let mut expected = original.clone();
            if matches!(
                status,
                ToolStatus::Completed | ToolStatus::Failed | ToolStatus::Cancelled
            ) {
                let ItemKind::ToolCall(t) = &mut expected.kind else {
                    unreachable!()
                };
                let ToolContent::Terminal {
                    output,
                    output_deferred,
                    ..
                } = &mut t.content[1]
                else {
                    unreachable!()
                };
                *output = String::new();
                *output_deferred = Some(true);
            }
            assert_eq!(state.page(1, None, true).items, [expected]);
            assert_eq!(state.page(1, None, false).items, [original]);
        }
    }

    #[test]
    fn retained_size_tracks_capacity_and_same_length_reloads() {
        let actor = dormant("s", 10, Instant::now());
        let mut state = actor.state.lock().unwrap();
        let before = state.retained_bytes();
        state.clear_items();
        state.load_items(vec![assistant("message", None, &"a".repeat(50000))]);
        assert!(state.retained_bytes() > before + 49000);
    }

    fn keyed(threads: Vec<Arc<Thread>>) -> HashMap<String, Arc<Thread>> {
        threads
            .into_iter()
            .map(|thread| {
                let id = thread.state.lock().unwrap().summary.id.clone();
                (id, thread)
            })
            .collect()
    }

    fn sorted_ids(threads: &HashMap<String, Arc<Thread>>) -> Vec<&str> {
        let mut ids: Vec<_> = threads.keys().map(String::as_str).collect();
        ids.sort_unstable();
        ids
    }

    #[tokio::test]
    async fn cancelled_or_rejected_live_index_retries_and_shutdown_flushes_the_tail() {
        let root = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
        let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
        let mut state = Timeline::new(new_summary("queue-fixture", "live", "Live".into(), None));
        state.session = Some(Arc::new(QuietSession));
        state.summary.live = true;
        let id = state.summary.id.clone();
        let thread = core.sessions.insert(Arc::new(Thread::new(&core, state)));
        let db =
            rusqlite::Connection::open(core.home.root().join(crate::storage::INDEX_FILE)).unwrap();
        let bodies = || {
            db.query_row(
                "SELECT count(*) FROM live_messages WHERE thread=?1",
                [&id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
        };
        for key in ["first", "second"] {
            assert!(thread.handle(0, SessionEvent::Item(user(key, None, "same prompt"))));
        }
        thread.flush_index(false).unwrap();
        assert_eq!(bodies(), 2);
        assert!(thread.handle(0, SessionEvent::Item(assistant("answer", None, "word"))));
        db.execute_batch(
            "CREATE TRIGGER fail_body BEFORE INSERT ON live_messages
            BEGIN SELECT RAISE(ABORT,'failed live batch'); END;",
        )
        .unwrap();
        assert!(thread.flush_index(false).is_err());
        assert_eq!(bodies(), 2);
        assert!(thread.index_readiness().0);
        db.execute_batch("DROP TRIGGER fail_body").unwrap();
        let cancelled = arco_agent_api::blocking::Cancellation::default();
        cancelled.cancel();
        assert!(cancelled.scope(|| thread.flush_index(false)).is_err());
        assert!(thread.index_readiness().0);
        thread.flush_index(false).unwrap();
        assert_eq!(bodies(), 3);
        assert!(!thread.index_readiness().0);
        {
            let mut state = thread.state.lock().unwrap();
            state.clear_items();
            state.load_items(vec![assistant("answer", None, "new")]);
            state.index_pending.request_body();
        }
        thread.flush_index(false).unwrap();
        assert_eq!(bodies(), 1);
        assert!(thread.handle(
            0,
            SessionEvent::TextDelta {
                item_id: "answer".into(),
                delta: " tail".into(),
            }
        ));
        assert!(thread.index_readiness().1);
        core.shutdown().await;
        assert!(!thread.state.lock().unwrap().index_pending.any());
        assert!(!core.store.get(&id).unwrap().unwrap().live);
        let hits = db
            .query_row(
                "SELECT count(*) FROM messages WHERE messages MATCH 'tail'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(hits, 1);
    }

    #[test]
    fn incremental_projection_queues_only_changed_bodies_and_preserves_concurrent_writes() {
        let mut state = Timeline::new(new_summary("codex", "live", "Live".into(), None));
        state.load_items(
            (0..4096)
                .map(|i| assistant(&format!("m{i}"), None, "body"))
                .collect(),
        );
        let mut cache = live_index::Cache::default();
        let snapshot = |cache: &mut live_index::Cache, state: &Timeline| {
            cache
                .snapshot(
                    state.index_source,
                    false,
                    state.summary.updated_at,
                    &state.items,
                    &state.native_children,
                    &state.index_pending,
                )
                .project(&state.summary)
                .unwrap()
        };
        let first = snapshot(&mut cache, &state);
        assert!(first.replace);
        assert_eq!(first.messages.len(), 4096);
        cache.committed();
        state.item(assistant("m2000", None, "replacement"));
        state.index_pending.options();
        state.index_pending.summary();
        let revision = state.index_pending.revision;
        let patch = snapshot(&mut cache, &state);
        assert_eq!(patch.messages.len(), 1);
        assert_eq!(patch.messages[0].text, "replacement");
        assert!(!patch.seed && !patch.replace);
        state.item(assistant("m4096", None, "appended"));
        state.index_pending.options();
        state.index_pending.summary();
        state.index_pending.committed(revision, true);
        cache.committed();
        assert!(state.index_pending.summary.is_some() && state.index_pending.options.is_some());
        let patch = snapshot(&mut cache, &state);
        assert_eq!(patch.messages.len(), 1);
        assert_eq!(patch.messages[0].item_id, "m4096");
        let revision = state.index_pending.revision;
        state.index_pending.committed(revision, true);
        assert!(!state.index_pending.any());
    }

    #[test]
    fn trim_drops_dormant_threads_idle_past_the_limit_and_keeps_recent_ones() {
        let base = Instant::now();
        let mut threads = keyed(vec![
            dormant("idle", 10, base),
            dormant("recent", 10, base + Duration::from_secs(20)),
        ]);
        Sessions::trim(
            &mut threads,
            base + Duration::from_secs(25),
            &HashSet::new(),
        );
        assert_eq!(sorted_ids(&threads), ["codex:idle", "codex:recent"]);

        Sessions::trim(
            &mut threads,
            base + DORMANT_IDLE + Duration::from_secs(5),
            &HashSet::new(),
        );
        assert_eq!(sorted_ids(&threads), ["codex:recent"]);
    }

    #[test]
    fn trim_drops_least_recently_used_threads_over_the_byte_budget() {
        let base = Instant::now();
        let size = 7 << 20;
        let oldest = dormant("oldest", size, base);
        assert!(oldest.state.lock().unwrap().retained_bytes() > size);
        let mut threads = keyed(vec![
            oldest,
            dormant("middle", size, base + Duration::from_secs(1)),
            dormant("newest", size, base + Duration::from_secs(2)),
        ]);
        Sessions::trim(&mut threads, base + Duration::from_secs(3), &HashSet::new());
        assert_eq!(sorted_ids(&threads), ["codex:middle", "codex:newest"]);
    }

    #[test]
    fn trim_keeps_at_most_the_dormant_thread_count() {
        let base = Instant::now();
        let mut threads = keyed(
            (0..DORMANT_THREADS + 2)
                .map(|index| {
                    dormant(
                        &format!("t{index:03}"),
                        10,
                        base + Duration::from_millis(index as u64),
                    )
                })
                .collect(),
        );
        Sessions::trim(&mut threads, base + Duration::from_secs(1), &HashSet::new());
        assert_eq!(threads.len(), DORMANT_THREADS);
        assert!(!threads.contains_key("codex:t000"));
        assert!(!threads.contains_key("codex:t001"));
        assert!(threads.contains_key("codex:t002"));
    }

    #[test]
    fn trim_never_drops_live_held_or_unsaved_threads() {
        let base = Instant::now();
        let unsaved: [(&str, fn(&mut Timeline)); 8] = [
            ("live", |state| {
                state.session = Some(Arc::new(QuietSession));
            }),
            ("queued", |state| {
                state.queue.push_back(QueuedMessage {
                    id: "q1".into(),
                    content: Vec::new(),
                });
            }),
            ("steering", |state| state.steering_queue = Some("q1".into())),
            ("side-question", |state| state.side_questions = 1),
            ("index", |state| state.index_pending.request_body()),
            ("text", |state| state.index_pending.item(0, false)),
            ("options", |state| state.index_pending.options()),
            ("failure", |state| {
                state.summary.unseen_failure_id = Some("failure".into());
            }),
        ];
        let held = dormant("held", 10, base);
        let mut threads = keyed(
            unsaved
                .into_iter()
                .map(|(id, change)| {
                    let thread = dormant(id, 10, base);
                    change(&mut thread.state.lock().unwrap());
                    thread
                })
                .chain([held.clone(), dormant("closed", 10, base)])
                .collect(),
        );
        Sessions::trim(
            &mut threads,
            base + Duration::from_secs(3600),
            &HashSet::new(),
        );
        assert_eq!(threads.len(), unsaved.len() + 1);
        assert!(threads.contains_key("codex:held"));
        assert!(!threads.contains_key("codex:closed"));
        for (id, _) in unsaved {
            assert!(
                threads.contains_key(&format!("codex:{id}")),
                "{id} was dropped"
            );
        }

        threads.values().for_each(|thread| {
            let mut state = thread.state.lock().unwrap();
            state.session = None;
            state.queue.clear();
            state.steering_queue = None;
            state.side_questions = 0;
            state.index_pending = Default::default();
            state.summary.unseen_failure_id = None;
        });
        drop(held);
        let released = base + Duration::from_secs(3600);
        Sessions::trim(
            &mut threads,
            released + Duration::from_secs(10),
            &HashSet::new(),
        );
        assert_eq!(
            threads.len(),
            unsaved.len() + 1,
            "idle time starts at release"
        );
        Sessions::trim(&mut threads, released + DORMANT_IDLE, &HashSet::new());
        assert!(threads.is_empty());
    }

    #[test]
    fn trim_keeps_a_finished_thread_until_its_completion_is_seen() {
        let base = Instant::now();
        let mut threads = keyed(vec![dormant("unseen", 10, base), dormant("seen", 10, base)]);
        let unread = HashSet::from(["codex:unseen".to_owned()]);
        Sessions::trim(&mut threads, base + Duration::from_secs(3600), &unread);
        assert_eq!(sorted_ids(&threads), ["codex:unseen"]);
        let seen = base + Duration::from_secs(3600);
        Sessions::trim(
            &mut threads,
            seen + Duration::from_secs(60),
            &HashSet::new(),
        );
        assert_eq!(
            sorted_ids(&threads),
            ["codex:unseen"],
            "idle time starts once the completion is seen"
        );
        Sessions::trim(&mut threads, seen + DORMANT_IDLE, &HashSet::new());
        assert!(threads.is_empty());
    }

    #[test]
    fn a_side_question_counts_as_active_work() {
        let sessions = Sessions::default();
        let thread = dormant("asking", 10, Instant::now());
        sessions
            .0
            .lock()
            .unwrap()
            .insert("codex:asking".into(), thread.clone());
        assert!(!sessions.has_active_work());
        thread.state.lock().unwrap().side_questions = 1;
        assert!(sessions.has_active_work());
        assert!(
            !thread
                .state
                .lock()
                .unwrap()
                .can_release_idle(Duration::ZERO)
        );
    }

    struct RefusingSession;

    #[arco_agent_api::async_trait]
    impl Session for RefusingSession {
        fn native_id(&self) -> &str {
            "queued"
        }
        async fn send(&self, _: Vec<ContentBlock>) -> Result<()> {
            Err(AgentError::new(
                ErrorCode::AgentUnavailable,
                "agent stdin is closed",
            ))
        }
        async fn interrupt(&self) -> Result<()> {
            Ok(())
        }
        async fn set_option(&self, _: &str, _: &str) -> Result<Vec<ConfigOption>> {
            Ok(Vec::new())
        }
        async fn respond(&self, _: &str, _: RequestResolution) -> Result<()> {
            Ok(())
        }
        async fn detach(&self) {}
        fn wire_log(&self) -> Arc<arco_agent_api::WireLog> {
            Arc::new(arco_agent_api::WireLog::default())
        }
    }

    struct QueueAgent;

    #[arco_agent_api::async_trait]
    impl arco_agent_api::Agent for QueueAgent {
        fn id(&self) -> &str {
            "queue-fixture"
        }
        async fn info(&self) -> AgentInfo {
            crate::registry::disabled_info(self.id())
        }
        async fn authenticate(&self, _: &str) -> Result<AuthenticateResult> {
            unreachable!()
        }
        async fn options(
            &self,
            _: Option<&Path>,
            _: &BTreeMap<String, String>,
        ) -> Result<arco_agent_api::AgentOptions> {
            unreachable!()
        }
        async fn list(&self, _: Option<String>) -> Result<arco_agent_api::SessionPage> {
            Ok(arco_agent_api::SessionPage::default())
        }
        async fn read(&self, _: &str, _: Option<&Path>) -> Result<Transcript> {
            Ok(Transcript::default())
        }
        async fn start(
            &self,
            _: StartRequest,
            _: arco_agent_api::EventSink,
        ) -> Result<Arc<dyn Session>> {
            unreachable!()
        }
        async fn attach(
            &self,
            _: &str,
            _: Option<&Path>,
            _: arco_agent_api::EventSink,
        ) -> Result<Arc<dyn Session>> {
            unreachable!()
        }
        async fn shutdown(&self) {}
    }

    #[tokio::test]
    async fn queued_input_survives_a_failed_send_and_a_closed_session() {
        let root = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(QueueAgent);
        let core = Core::new(home, crate::registry::Registry::new([agent]).unwrap());
        let mut state = Timeline::new(new_summary("queue-fixture", "queued", "Q".into(), None));
        state.session = Some(Arc::new(RefusingSession));
        state.summary.live = true;
        let thread = Arc::new(Thread::new(&core, state));
        let content = vec![ContentBlock::Text {
            text: "Later".into(),
        }];
        thread
            .state
            .lock()
            .unwrap()
            .enqueue(&core, content.clone(), None)
            .unwrap();
        assert!(thread.ready_to_send());

        thread.send_queued().await;
        {
            let state = thread.state.lock().unwrap();
            assert_eq!(state.queue.len(), 1, "a failed send keeps the message");
            assert!(state.queue_held);
            assert!(state.has_work());
        }
        assert!(!thread.ready_to_send(), "a held queue waits for the user");

        let generation = thread.state.lock().unwrap().generation;
        thread.handle(
            generation,
            SessionEvent::Closed {
                error: Some("exited".into()),
            },
        );
        let state = thread.state.lock().unwrap();
        assert!(state.session.is_none());
        assert_eq!(state.queue.len(), 1, "a closed session keeps queued input");
        assert_eq!(state.queue[0].content, content);
        assert!(state.queue_held);
    }
}
