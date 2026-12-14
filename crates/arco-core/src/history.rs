use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::{Arc, atomic::Ordering},
    time::{Duration, UNIX_EPOCH},
};

use arco_agent_api::{Agent, Result, SessionRecord, Transcript};
use arco_proto::{
    ContentBlock, ItemKind, ThreadSummary, ToolContent,
    rpc::{ErrorCode, ServerEvent, ThreadItemsResult},
};
use notify::{EventKind, RecursiveMode, Watcher};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::{
    sync::mpsc,
    task::JoinSet,
    time::{self, Instant},
};

use crate::{
    Core, internal,
    links::Projection,
    now,
    registry::Registry,
    service::summary,
    storage::{Changes, IndexedHistory, NativeMark},
};

mod native;
#[cfg(feature = "codex")]
pub(crate) use native::{ProjectionCache, thread_home};

#[cfg(all(
    test,
    feature = "claude",
    feature = "codex",
    feature = "antigravity-store"
))]
mod corpus;

pub(crate) type Mark = (String, Option<String>, Option<String>);

pub(crate) fn is_codex(id: &str) -> bool {
    id == "codex" || crate::registry::is_codex_profile(id)
}

#[cfg(feature = "codex")]
type CodexLocation = (std::path::PathBuf, Option<Vec<std::path::PathBuf>>);

#[cfg(feature = "codex")]
pub(crate) struct CodexRollouts {
    roots: Vec<std::path::PathBuf>,
    sources: HashMap<String, usize>,
    paths: HashMap<String, Vec<std::path::PathBuf>>,
}

struct Entry {
    thread: ThreadSummary,
    hint: Option<String>,
    mark: String,
}

struct Listed {
    entry: Entry,
    /// The mark of the transcript already indexed for this thread.
    indexed: Option<String>,
    /// Whether the listed metadata differs from the stored mark.
    changed: bool,
}

/// Transcripts read and waiting to be written in one transaction.
#[derive(Default)]
struct ReadBatch {
    histories: Vec<(ThreadSummary, String, Transcript)>,
    items: usize,
    /// Estimated by `transcript_bytes` as each transcript joins the batch.
    bytes: usize,
}

/// Approximate memory of a transcript: a fixed cost per item plus the text it carries. Only
/// string lengths are summed, so the cost grows with the number of fields, not with their size.
fn transcript_bytes(transcript: &Transcript) -> usize {
    transcript
        .items
        .iter()
        .map(|item| ITEM_BYTES + item.id.len() + item_text_bytes(&item.kind))
        .sum()
}

fn item_text_bytes(kind: &ItemKind) -> usize {
    match kind {
        ItemKind::UserMessage { content } => content.iter().map(block_bytes).sum(),
        ItemKind::AgentMessage { text, .. } | ItemKind::Reasoning { text, .. } => text.len(),
        ItemKind::ToolCall(call) => {
            let content: usize = call.content.iter().map(tool_content_bytes).sum();
            call.title.len()
                + call.input.as_ref().map_or(0, value_bytes)
                + call.output.as_ref().map_or(0, value_bytes)
                + content
        }
        ItemKind::Plan { entries } => entries.iter().map(|entry| entry.content.len()).sum(),
        ItemKind::Notice { text, detail, .. } => {
            text.len() + detail.as_ref().map_or(0, value_bytes)
        }
        ItemKind::Request(_) | ItemKind::TurnEnd { .. } => 0,
    }
}

fn block_bytes(block: &ContentBlock) -> usize {
    match block {
        ContentBlock::Text { text } => text.len(),
        ContentBlock::Image { data, uri, .. } => {
            data.as_ref().map_or(0, String::len) + uri.as_ref().map_or(0, String::len)
        }
        ContentBlock::File { path, .. } => path.len(),
    }
}

fn tool_content_bytes(content: &ToolContent) -> usize {
    let len = |text: &Option<String>| text.as_ref().map_or(0, String::len);
    match content {
        ToolContent::Text { text } => text.len(),
        ToolContent::Diff {
            path,
            old_text,
            new_text,
            unified,
        } => path.len() + len(old_text) + len(new_text) + len(unified),
        ToolContent::Terminal { output, .. } => output.len(),
        ToolContent::Image { data, .. } => data.len(),
    }
}

fn value_bytes(value: &Value) -> usize {
    match value {
        Value::String(text) => text.len(),
        Value::Array(values) => values.iter().map(value_bytes).sum(),
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| key.len() + value_bytes(value))
            .sum(),
        _ => 8,
    }
}

type QueuedRead = std::result::Result<Result<Option<Transcript>>, time::error::Elapsed>;

/// Listed threads are marked in batches: the first fills the sidebar quickly, later ones share
/// one transaction among more threads.
const FIRST_MARK_BATCH: usize = 32;
const MARK_BATCH: usize = 128;
/// Read transcripts are written once this many threads or items wait.
const BATCH_THREADS: usize = 64;
const BATCH_ITEMS: usize = 2048;
/// Or once their estimated size reaches 8 MiB; such a batch is written without read-ahead.
const BATCH_BYTES: usize = 8 << 20;
/// Estimated memory of one item besides its text, for `transcript_bytes`.
const ITEM_BYTES: usize = 256;

/// Leaving a protocol-only agent alone while nobody looks at Arco is the point: a listing can
/// launch the agent, and agents write their own logs and caches when they start.
const FALLBACK_SCAN: Duration = Duration::from_secs(60);
const PROTOCOL_REVISIT: Duration = Duration::from_secs(10 * 60);
const PROTOCOL_ON_RETURN: Duration = Duration::from_secs(2 * 60);
const PROTOCOL_GAP: Duration = Duration::from_secs(60);
const RETRY_FIRST: Duration = Duration::from_secs(60);
const RETRY_MAX: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
struct Synced {
    total: usize,
    scanned: usize,
    indexed: usize,
    failed: usize,
    queue: Vec<(ThreadSummary, String)>,
    protocol: bool,
    explicit: bool,
    protocol_error: Option<arco_agent_api::AgentError>,
    failures: Vec<(String, String)>,
    offline: Option<bool>,
}

#[derive(Default)]
struct WatchState {
    epoch: u64,
    queue: Vec<(ThreadSummary, String)>,
    queue_protocol: bool,
    queue_explicit: bool,
    scanned: usize,
    total: usize,
    /// Transcripts that failed to index at this content mark; retried after it changes.
    failed: HashMap<String, String>,
    last_scan: Option<Instant>,
    last_protocol: Option<Instant>,
    session_change: Option<Instant>,
    retry_at: Option<Instant>,
    retry_delay: Duration,
    last_error: Option<String>,
    /// Whether the agent's sessions can be listed from disk without asking it.
    offline: Option<bool>,
}

struct WatchInput {
    disk_store: bool,
    /// Whether the agent binary was found. Without it the agent is never asked, but sessions it
    /// left on disk are still read.
    installed: bool,
    fully_watched: bool,
    requested: bool,
    explicit: bool,
    runtime_running: bool,
    visible: bool,
    returned_at: Option<Instant>,
    has_open: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Idle,
    Drain { protocol: bool },
    Scan { protocol: bool },
}

impl WatchState {
    fn step(&self, input: &WatchInput, now: Instant) -> Step {
        if !input.installed && !input.disk_store {
            return Step::Idle;
        }
        let protocol = self.protocol_due(input, now);
        if input.explicit {
            return Step::Scan { protocol };
        }
        if !self.queue.is_empty() {
            let protocol =
                self.queue_protocol && input.installed && (input.visible || self.queue_explicit);
            if protocol || !self.queue_protocol || input.disk_store {
                return Step::Drain { protocol };
            }
            return Step::Idle;
        }
        let fallback = if input.fully_watched || !input.visible {
            FALLBACK_SCAN
        } else {
            Duration::from_secs(5)
        };
        let fallback_due = input.disk_store && self.last_scan.is_none_or(|at| now - at >= fallback);
        // Nobody sees the sidebar or search, so the fallback scan picks up changes soon enough.
        let change_due =
            input.requested && (self.last_scan.is_none() || (input.disk_store && input.visible));
        if change_due || protocol || fallback_due {
            Step::Scan { protocol }
        } else {
            Step::Idle
        }
    }

    /// Whether this round may ask the agent itself (and so possibly launch it).
    fn protocol_due(&self, input: &WatchInput, now: Instant) -> bool {
        if !input.installed {
            return false;
        }
        if input.explicit {
            return true;
        }
        if !input.visible || self.retry_at.is_some_and(|at| now < at) {
            return false;
        }
        let since = |gap: Duration| self.last_protocol.is_none_or(|last| now - last >= gap);
        if input.runtime_running && since(PROTOCOL_GAP) {
            return true;
        }
        if input.disk_store {
            // Read from disk first; ask only about a store its files turned out not to list.
            return self.offline == Some(false)
                && (input.requested || self.last_protocol.is_none());
        }
        let Some(last) = self.last_protocol else {
            return true;
        };
        since(PROTOCOL_REVISIT)
            || (self.session_change.is_some_and(|at| at > last) && since(PROTOCOL_GAP))
            || (input.has_open && since(PROTOCOL_GAP))
            || (input.returned_at.is_some_and(|at| at > last) && since(PROTOCOL_ON_RETURN))
    }

    fn succeeded(&mut self, protocol: bool) {
        self.last_error = None;
        if protocol {
            self.retry_at = None;
            self.retry_delay = Duration::ZERO;
        }
    }

    /// Returns whether the message is new and worth logging.
    fn failed_with(&mut self, protocol: bool, message: &str, now: Instant) -> bool {
        if protocol {
            self.retry_delay = (self.retry_delay * 2).clamp(RETRY_FIRST, RETRY_MAX);
            self.retry_at = Some(now + self.retry_delay);
        }
        if self.last_error.as_deref() == Some(message) {
            return false;
        }
        self.last_error = Some(message.to_owned());
        true
    }
}

impl Core {
    pub(crate) async fn history_worker(self: Arc<Self>) {
        let mut workers = JoinSet::new();
        workers.spawn(self.clone().live_index_worker());
        let mut changed = self.registry_changed.subscribe();
        loop {
            let registry = self.registry();
            let mut jobs = JoinSet::new();
            for agent in registry.all().cloned() {
                let core = self.clone();
                let registry = registry.clone();
                jobs.spawn(async move { core.watch_agent(&registry, agent).await });
            }
            loop {
                tokio::select! {
                    _ = changed.changed() => break,
                    Some(job) = jobs.join_next(), if !jobs.is_empty() => {
                        if let Err(error) = job {
                            self.home.log(&format!("History worker stopped: {error}"));
                        }
                    }
                }
            }
            jobs.shutdown().await;
        }
    }

    async fn watch_agent(&self, registry: &Registry, agent: Arc<dyn Agent>) {
        let id = agent.id();
        let paths = registry.history_paths.get(id).cloned().unwrap_or_default();
        let sessions = agent.session_watch();
        let disk_store = !paths.is_empty() || (id == "devin" && sessions.is_some());
        let mut watch_paths: Vec<_> = if id == "deepseek" {
            paths
                .iter()
                .flat_map(|root| [root.join("sessions"), root.join("storages")])
                .collect()
        } else {
            paths.clone()
        };
        watch_paths.extend(
            sessions
                .iter()
                .flat_map(|watch| watch.paths.iter().cloned()),
        );
        let (wake, mut changed) = mpsc::channel(1);
        let agent_id = id.to_owned();
        let session_file = sessions.as_ref().map(|watch| watch.relevant);
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if event.is_err()
                    || event.is_ok_and(|event| {
                        !matches!(event.kind, EventKind::Access(_))
                            && event.paths.iter().any(|path| {
                                (disk_store && relevant(&agent_id, path))
                                    || session_file.is_some_and(|relevant| {
                                        file_name(path).is_some_and(|name| {
                                            !name.ends_with("-shm") && relevant(name)
                                        })
                                    })
                            })
                    })
                {
                    let _ = wake.try_send(());
                }
            })
            .ok();
        let mut watched = HashSet::new();
        let mut state = WatchState::default();
        let mut installed = agent.snapshot().is_none_or(|info| info.installed);
        let mut requested = true;
        loop {
            if let Some(watcher) = &mut watcher {
                for path in &watch_paths {
                    if !path.exists() && watched.remove(path) {
                        let _ = watcher.unwatch(path);
                    }
                    if !watched.contains(path)
                        && watcher.watch(path, RecursiveMode::Recursive).is_ok()
                    {
                        watched.insert(path.clone());
                    }
                }
            }
            let epoch = self.history_epoch.load(Ordering::Acquire);
            let explicit = epoch != state.epoch;
            if explicit {
                state.epoch = epoch;
                state.failed.clear();
                installed = agent.snapshot().is_none_or(|info| info.installed);
            }
            let mut interval = Duration::from_secs(3);
            if self.check_agent_enabled(id).is_ok() {
                let (visible, returned_at) = self.presence.snapshot();
                let input = WatchInput {
                    disk_store,
                    installed,
                    fully_watched: watcher.is_some() && watched.len() == watch_paths.len(),
                    requested,
                    explicit,
                    runtime_running: visible && agent.runtime_running(),
                    visible,
                    returned_at,
                    has_open: visible && !disk_store && self.sessions.has_open(id),
                };
                let step = state.step(&input, Instant::now());
                let worked = step != Step::Idle;
                match step {
                    Step::Idle => {}
                    Step::Drain { protocol } => {
                        self.drain_watched(registry, &agent, &mut state, protocol)
                            .await;
                    }
                    Step::Scan { protocol } => {
                        requested = false;
                        self.scan_watched(registry, &agent, &mut state, protocol, explicit)
                            .await;
                    }
                }
                if worked && !state.queue.is_empty() {
                    interval = Duration::from_millis(250);
                }
            }
            tokio::select! {
                _ = time::sleep(interval) => {},
                _ = self.history_requested.notified() => {},
                Some(()) = changed.recv() => {
                    time::sleep(Duration::from_millis(350)).await;
                    while changed.try_recv().is_ok() {}
                    requested = true;
                    state.session_change = Some(Instant::now());
                },
            }
        }
    }

    async fn scan_watched(
        &self,
        registry: &Registry,
        agent: &Arc<dyn Agent>,
        state: &mut WatchState,
        protocol: bool,
        explicit: bool,
    ) {
        let id = agent.id();
        let started = Instant::now();
        state.last_scan = Some(started);
        if protocol {
            state.last_protocol = Some(started);
        }
        let result = match self
            .scan(registry, agent, protocol, explicit, &state.failed)
            .await
        {
            Ok(mut synced) => {
                let result = self
                    .drain(registry, agent, &mut synced, Some(Duration::from_secs(3)))
                    .await;
                state.queue = std::mem::take(&mut synced.queue);
                state.queue_protocol = synced.protocol;
                state.queue_explicit = synced.explicit;
                state.scanned = synced.scanned;
                state.total = synced.total;
                state.offline = synced.offline.or(state.offline);
                state.failed.extend(synced.failures.drain(..));
                if (synced.indexed > 0 && state.queue.is_empty()) || synced.failed > 0 {
                    self.home.log(&format!(
                        "History {id}: {} sessions, {} transcripts indexed, {} failed ({:.2?})",
                        synced.total,
                        synced.indexed,
                        synced.failed,
                        started.elapsed()
                    ));
                }
                result.and(synced.protocol_error.map_or(Ok(()), Err))
            }
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => state.succeeded(protocol),
            Err(error) => {
                let message = format!("History refresh for {id}: {error}");
                if state.failed_with(protocol, &message, Instant::now()) {
                    self.home.log(&message);
                }
            }
        }
    }

    async fn drain_watched(
        &self,
        registry: &Registry,
        agent: &Arc<dyn Agent>,
        state: &mut WatchState,
        protocol: bool,
    ) {
        let mut synced = Synced {
            total: state.total,
            scanned: state.scanned,
            queue: std::mem::take(&mut state.queue),
            protocol,
            explicit: state.queue_explicit,
            ..Synced::default()
        };
        let started = Instant::now();
        let result = self
            .drain(registry, agent, &mut synced, Some(Duration::from_secs(3)))
            .await;
        state.queue = std::mem::take(&mut synced.queue);
        state.scanned = synced.scanned;
        state.failed.extend(synced.failures.drain(..));
        if state.queue.is_empty() && (synced.indexed > 0 || synced.failed > 0) {
            self.home.log(&format!(
                "History {}: {} sessions, {} transcripts indexed, {} failed ({:.2?})",
                agent.id(),
                synced.total,
                synced.indexed,
                synced.failed,
                started.elapsed()
            ));
        }
        if let Err(error) = result {
            let message = format!("History refresh for {}: {error}", agent.id());
            if state.failed_with(false, &message, Instant::now()) {
                self.home.log(&message);
            }
        }
    }

    pub async fn refresh_history(self: &Arc<Self>) {
        let mut jobs = JoinSet::new();
        let registry = self.registry();
        for agent in registry.all() {
            let core = self.clone();
            let agent = Arc::clone(agent);
            let registry = registry.clone();
            jobs.spawn(async move { core.sync_agent(&registry, &agent).await });
        }
        while jobs.join_next().await.is_some() {}
        self.log_native_drift();
    }

    async fn sync_agent(&self, registry: &Registry, agent: &Arc<dyn Agent>) {
        if self.check_agent_enabled(agent.id()).is_err() {
            return;
        }
        let started = Instant::now();
        let installed = agent.snapshot().is_none_or(|info| info.installed);
        let result = match self
            .scan(registry, agent, installed, true, &HashMap::new())
            .await
        {
            Ok(mut synced) => self
                .drain(registry, agent, &mut synced, None)
                .await
                .map(|()| synced),
            Err(error) => Err(error),
        };
        match result {
            Ok(synced) => {
                if synced.indexed > 0 || synced.failed > 0 {
                    self.home.log(&format!(
                        "History {}: {} sessions, {} transcripts indexed, {} failed ({:.2?})",
                        agent.id(),
                        synced.total,
                        synced.indexed,
                        synced.failed,
                        started.elapsed()
                    ));
                }
            }
            Err(error) => self
                .home
                .log(&format!("History refresh for {}: {error}", agent.id())),
        }
    }

    /// Lists one agent's sessions, updates changed summaries and returns the transcripts that need
    /// indexing, open threads first. `protocol` allows asking the agent itself.
    async fn scan(
        &self,
        registry: &Registry,
        agent: &Arc<dyn Agent>,
        protocol: bool,
        explicit: bool,
        failed_before: &HashMap<String, String>,
    ) -> Result<Synced> {
        let id = agent.id();
        let store = self.store.clone();
        let agent_id = id.to_owned();
        let stored = blocking(job("marks", id, None), move || store.marks(&agent_id)).await?;
        let mut known: HashMap<_, _> = stored
            .into_iter()
            .map(|(id, mark, indexed)| (id, (mark, indexed)))
            .collect();
        let paths = registry.history_paths.get(id).cloned().unwrap_or_default();
        let roots = paths.clone();
        let agent_id = id.to_owned();
        let inventory = blocking(job("inventory", id, None), move || {
            native::inventory(&agent_id, &roots)
        })
        .await?;
        for error in &inventory.errors {
            self.home.log(&format!("History {id}: {error}"));
        }
        let disk_complete = inventory.errors.is_empty();
        let protocol = protocol && (explicit || self.presence.snapshot().0);
        let mut protocol_error = None;
        let mut offline = (inventory.authoritative || !inventory.files.is_empty()).then_some(true);
        let (list, authoritative) = if inventory.authoritative {
            (Vec::new(), disk_complete)
        } else if !protocol {
            let page = agent.list_without_runtime().await?;
            offline = Some(offline.is_some() || page.is_some());
            page.map_or_else(
                || (Vec::new(), false),
                |page| {
                    let complete = id == "antigravity"
                        && inventory.antigravity_disk_scanned
                        && disk_complete
                        && !page.incomplete
                        && page.next_cursor.is_none();
                    (page.sessions, complete)
                },
            )
        } else {
            let result = {
                let _guard = registry.enter(id, false).await?;
                time::timeout(Duration::from_secs(30), list(agent)).await
            };
            match result {
                Ok(Ok((list, complete))) => (
                    list,
                    complete
                        && disk_complete
                        && if id == "antigravity" {
                            inventory.antigravity_disk_scanned
                        } else {
                            inventory.files.is_empty()
                                && !is_codex(id)
                                && !matches!(id, "claude" | "deepseek")
                        },
                ),
                Ok(Err(error)) => {
                    if error.code == ErrorCode::AuthRequired {
                        self.set_agent_auth(id, arco_proto::AuthState::Required)
                            .await;
                    }
                    if inventory.files.is_empty() && id != "deepseek" {
                        return Err(error);
                    }
                    protocol_error = Some(error);
                    (Vec::new(), false)
                }
                Err(error) if inventory.files.is_empty() && id != "deepseek" => {
                    return Err(internal(error));
                }
                Err(error) => {
                    protocol_error = Some(internal(error));
                    (Vec::new(), false)
                }
            }
        };
        #[cfg(feature = "codex")]
        if is_codex(id) && !paths.is_empty() {
            let mut by_id: HashMap<_, _> = inventory
                .files
                .iter()
                .map(|(id, file)| (id.clone(), file.paths.clone()))
                .collect();
            for record in &list {
                by_id.entry(record.native_id.clone()).or_default();
            }
            let mut cache = self.codex_rollouts.write().unwrap();
            cache.retain(|agent, _| registry.history_paths.contains_key(agent));
            cache.insert(
                id.to_owned(),
                CodexRollouts {
                    roots: paths.clone(),
                    sources: inventory.codex_sources,
                    paths: by_id,
                },
            );
        }
        let mut entries = HashMap::new();
        for record in list {
            if id == "deepseek"
                && record.title == record.native_id
                && !inventory.files.contains_key(&record.native_id)
            {
                let thread_id = format!("{id}:{}", record.native_id);
                if self
                    .store
                    .get(&thread_id)?
                    .is_some_and(|saved| saved.title != saved.native_id)
                {
                    continue;
                }
            }
            let mark = record_mark(&record);
            insert(&mut entries, id, record, false, mark);
        }
        let total = entries.len()
            + inventory
                .files
                .keys()
                .filter(|native| !entries.contains_key(&format!("{id}:{native}")))
                .count();
        let mut synced = Synced {
            total,
            protocol,
            explicit,
            protocol_error,
            offline,
            ..Synced::default()
        };
        let mut changes = Changes::default();
        let mut unindexed = Vec::new();
        for (native_id, file) in inventory.files {
            let thread_id = format!("{id}:{native_id}");
            let fallback = if id == "deepseek" {
                let fallback = entries.remove(&thread_id);
                if known
                    .get(&thread_id)
                    .and_then(|(mark, _)| mark.as_deref())
                    .is_some_and(|mark| {
                        mark.strip_prefix("unreadable:").is_some_and(|mark| {
                            mark == file.mark
                                || mark.strip_suffix("|arco") == Some(file.mark.as_str())
                        })
                    })
                {
                    synced.scanned += 1;
                    continue;
                }
                if self
                    .sessions
                    .get(&thread_id)
                    .is_some_and(|thread| thread.is_live())
                {
                    synced.scanned += 1;
                    continue;
                }
                fallback
            } else {
                None
            };
            if id == "antigravity" && !entries.contains_key(&thread_id) {
                known.remove(&thread_id);
            }
            if let Some(entry) = entries.get_mut(&thread_id) {
                entry.thread.internal |= file.record.as_ref().is_some_and(|record| {
                    record.internal && record.origin.as_deref() != Some("history projection")
                });
                entry.mark = combined_mark(&entry.mark, &file.mark);
            } else if let Some(record) = file.record {
                insert(&mut entries, id, record, file.archived, file.mark);
            } else if known.get(&thread_id).is_some_and(|(mark, _)| {
                mark.as_deref().is_some_and(|mark| {
                    mark == file.mark || mark.strip_suffix("|arco") == Some(file.mark.as_str())
                })
            }) {
                let (mark, indexed) = known.remove(&thread_id).unwrap_or_default();
                let mark = mark.unwrap_or(file.mark);
                if indexed.as_ref() == Some(&mark) || failed_before.get(&thread_id) == Some(&mark) {
                    synced.scanned += 1;
                } else {
                    unindexed.push((thread_id, mark));
                }
            } else if !file.paths.is_empty() {
                let source = id.to_owned();
                let mark = file.mark;
                let paths = file.paths;
                match blocking(job("metadata", id, Some(&thread_id)), move || {
                    native::file_record(&source, &paths, native_id)
                })
                .await
                {
                    Ok(Some(record)) => insert(&mut entries, id, record, file.archived, mark),
                    Ok(None) => {}
                    Err(error) if id == "deepseek" => {
                        synced.failed += 1;
                        if synced.failed <= 3 {
                            self.home
                                .log(&format!("Reading {thread_id} metadata: {error}"));
                        }
                        let failed_mark = format!("unreadable:{mark}");
                        if let Some(thread) = self.store.get(&thread_id)? {
                            entries.insert(
                                thread_id,
                                Entry {
                                    thread,
                                    hint: None,
                                    mark: failed_mark,
                                },
                            );
                        } else if let Some(mut fallback) = fallback {
                            fallback.mark = failed_mark;
                            entries.insert(thread_id, fallback);
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        if !unindexed.is_empty() {
            // Summaries of known transcripts that still need indexing, read in one pass on the
            // blocking pool: each read waits for the index writer.
            let store = self.store.clone();
            synced.queue.extend(
                blocking(job("unindexed", id, None), move || {
                    let mut queued = Vec::with_capacity(unindexed.len());
                    for (thread_id, mark) in unindexed {
                        if let Some(thread) = store.get(&thread_id)? {
                            queued.push((thread, mark));
                        }
                    }
                    Ok(queued)
                })
                .await?,
            );
        }
        let mut entries: Vec<_> = entries.into_values().collect();
        entries.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.thread.updated_at));
        let can_purge = agent.history_edit_capabilities().delete_conversation == Some(true);
        let mut listed = Vec::with_capacity(entries.len());
        for mut entry in entries {
            if self.created_here(&entry.thread.id) {
                entry.thread.source = arco_proto::ThreadSource::Arco;
                entry.thread.internal = false;
                entry.mark.push_str("|arco");
            }
            let (mark, indexed) = known.remove(&entry.thread.id).unwrap_or_default();
            listed.push(Listed {
                changed: mark.as_ref() != Some(&entry.mark),
                entry,
                indexed,
            });
        }
        let purged = self
            .mark_listed(id, can_purge, &listed, &mut changes)
            .await?;
        for Listed { entry, indexed, .. } in listed {
            if purged.contains(&entry.thread.id)
                || entry.mark.starts_with("unreadable:")
                || indexed.as_ref() == Some(&entry.mark)
                || failed_before.get(&entry.thread.id) == Some(&entry.mark)
            {
                synced.scanned += 1;
            } else {
                synced.queue.push((entry.thread, entry.mark));
            }
        }
        if authoritative && !known.is_empty() {
            let store = self.store.clone();
            let removed: Vec<_> = known
                .into_keys()
                .filter(|id| self.sessions.get(id).is_none())
                .collect();
            if !removed.is_empty() {
                let removed =
                    blocking(job("remove", id, None), move || store.remove(removed)).await?;
                changes.upserted.extend(removed.upserted);
                changes.removed.extend(removed.removed);
            }
        }
        #[cfg(feature = "acp")]
        if let Some(root) = paths.first().filter(|_| id == "deepseek").cloned() {
            let store = self.store.clone();
            let archive_changes = blocking(job("archive", id, None), move || {
                native::deepseek::archives(&root).map_or_else(
                    || Ok(Vec::new()),
                    |archived| store.sync_deepseek_archive(&archived),
                )
            })
            .await?;
            let changed_ids: HashSet<_> = archive_changes
                .iter()
                .map(|summary| summary.id.as_str())
                .collect();
            changes
                .upserted
                .retain(|summary| !changed_ids.contains(summary.id.as_str()));
            changes.upserted.extend(archive_changes);
        }
        self.publish_history(changes);
        synced.queue.sort_by_cached_key(|(thread, _)| {
            (self.sessions.get(&thread.id).is_some(), thread.updated_at)
        });
        Ok(synced)
    }

    /// Writes changed listings in batches and publishes each batch. Returns the purged threads
    /// that were skipped.
    async fn mark_listed(
        &self,
        id: &str,
        can_purge: bool,
        listed: &[Listed],
        changes: &mut Changes,
    ) -> Result<HashSet<String>> {
        let mut purged = HashSet::new();
        // Collected first: an iterator adapter held across an await makes the future not `Send`.
        let changed: Vec<&Entry> = listed
            .iter()
            .filter(|listed| listed.changed)
            .map(|listed| &listed.entry)
            .collect();
        let mut size = FIRST_MARK_BATCH;
        let mut start = 0;
        while start < changed.len() {
            let _history_guard = if can_purge {
                Some(self.history_edits.read().await)
            } else {
                None
            };
            let end = changed.len().min(start + size);
            let mut marks = Vec::with_capacity(end - start);
            for entry in &changed[start..end] {
                if can_purge && self.thread_purged(&entry.thread.id) {
                    purged.insert(entry.thread.id.clone());
                    continue;
                }
                marks.push(NativeMark {
                    thread: entry.thread.clone(),
                    hint: entry.hint.clone(),
                    mark: entry.mark.clone(),
                    title: self.overlay(entry.thread.clone()).title,
                });
            }
            start = end;
            size = MARK_BATCH;
            if marks.is_empty() {
                continue;
            }
            let store = self.store.clone();
            let updated = blocking(job("mark", id, None), move || store.mark_many(&marks)).await?;
            changes.upserted.extend(updated.upserted);
            if id != "deepseek" {
                self.publish_history(std::mem::take(changes));
            }
        }
        Ok(purged)
    }

    /// Indexes queued transcripts until `budget` runs out; the rest stays in `synced.queue`.
    /// Small transcripts are written together, and the next transcript is read while a batch is
    /// written.
    async fn drain(
        &self,
        registry: &Registry,
        agent: &Arc<dyn Agent>,
        synced: &mut Synced,
        budget: Option<Duration>,
    ) -> Result<()> {
        let id = agent.id();
        let capabilities = agent.history_edit_capabilities();
        let can_purge = capabilities.delete_conversation == Some(true);
        let guarded = can_purge || capabilities.rollback_conversation;
        if synced.queue.is_empty() {
            self.progress(id, synced.total, synced.total, true);
            return Ok(());
        }
        self.progress(id, synced.scanned, synced.total, false);
        let started = Instant::now();
        let mut first = true;
        let mut reported = synced.scanned;
        // Kept from one thread to the next while no history edit waits, so a transcript read
        // ahead is written under the same guard it was read under.
        let mut history_guard: Option<tokio::sync::RwLockReadGuard<'_, ()>> = None;
        let mut prefetched: Option<(String, QueuedRead)> = None;
        let mut batch = ReadBatch::default();
        while !synced.queue.is_empty() {
            if !first && budget.is_some_and(|budget| started.elapsed() >= budget) {
                self.write_batch(id, &mut batch, synced).await?;
                self.progress(id, synced.scanned, synced.total, false);
                return Ok(());
            }
            if synced.protocol && !synced.explicit && !self.presence.snapshot().0 {
                return self.write_batch(id, &mut batch, synced).await;
            }
            first = false;
            if guarded {
                let kept = history_guard
                    .as_ref()
                    .and_then(|_| self.history_edits.try_read().ok());
                if let Some(guard) = kept {
                    history_guard = Some(guard);
                } else {
                    // An edit waits: finish what was read under the current guard, then let it run.
                    self.write_batch(id, &mut batch, synced).await?;
                    prefetched = None;
                    drop(history_guard.take());
                    history_guard = Some(self.history_edits.read().await);
                }
            }
            let (thread, mark) = synced.queue.pop().unwrap();
            if self.skips_indexing(can_purge, &thread.id) {
                synced.scanned += 1;
                continue;
            }
            let read = match prefetched.take() {
                Some((read_id, read)) if read_id == thread.id => read,
                _ => {
                    self.read_queued(registry, agent, &thread, synced.protocol)
                        .await?
                }
            };
            match read {
                Ok(Ok(Some(transcript))) => {
                    batch.items += transcript.items.len();
                    batch.bytes += transcript_bytes(&transcript);
                    batch.histories.push((thread, mark, transcript));
                }
                Ok(Ok(None)) => synced.scanned += 1,
                Ok(Err(error)) if id == "devin" && error.code == ErrorCode::AuthRequired => {
                    self.set_agent_auth(id, arco_proto::AuthState::Required)
                        .await;
                    synced.queue.clear();
                    break;
                }
                Ok(Err(error)) => {
                    synced.failed += 1;
                    if synced.failed <= 3 {
                        self.home.log(&format!(
                            "Indexing {} failed ({:?}): {error}",
                            thread.id, error.code
                        ));
                    }
                    synced.failures.push((thread.id.clone(), mark));
                    synced.scanned += 1;
                }
                Err(_) => {
                    synced.failed += 1;
                    synced.failures.push((thread.id.clone(), mark));
                    synced.scanned += 1;
                }
            }
            if batch.histories.len() >= BATCH_THREADS
                || batch.items >= BATCH_ITEMS
                || batch.bytes >= BATCH_BYTES
                || synced.queue.is_empty()
            {
                // Only disk reads are read ahead; a protocol read asks the agent itself. A batch
                // over the byte budget is written first, so it is never held beside another
                // transcript of unknown size.
                let read_ahead = !synced.protocol && batch.bytes < BATCH_BYTES;
                let next = synced
                    .queue
                    .last()
                    .map(|(next, _)| next)
                    .filter(|next| read_ahead && !self.skips_indexing(can_purge, &next.id))
                    .cloned();
                match next {
                    Some(next) => {
                        let (written, read) = tokio::join!(
                            self.write_batch(id, &mut batch, synced),
                            self.read_queued(registry, agent, &next, false),
                        );
                        written?;
                        prefetched = Some((next.id, read?));
                    }
                    None => self.write_batch(id, &mut batch, synced).await?,
                }
            }
            if synced.scanned >= reported + 16 {
                reported = synced.scanned;
                self.progress(id, synced.scanned, synced.total, false);
            }
            tokio::task::yield_now().await;
        }
        self.write_batch(id, &mut batch, synced).await?;
        self.progress(id, synced.total, synced.total, true);
        Ok(())
    }

    fn skips_indexing(&self, can_purge: bool, id: &str) -> bool {
        (can_purge && self.thread_purged(id))
            || self
                .sessions
                .get(id)
                .is_some_and(|thread| thread.defers_history_index())
    }

    async fn read_queued(
        &self,
        registry: &Registry,
        agent: &Arc<dyn Agent>,
        thread: &ThreadSummary,
        protocol: bool,
    ) -> Result<QueuedRead> {
        let _guard = if protocol {
            Some(registry.enter(agent.id(), false).await?)
        } else {
            None
        };
        Ok(time::timeout(
            Duration::from_secs(30),
            self.read_for_index(agent, thread, protocol),
        )
        .await)
    }

    /// Writes every transcript of the batch in one transaction, then publishes the changes.
    async fn write_batch(
        &self,
        id: &str,
        batch: &mut ReadBatch,
        synced: &mut Synced,
    ) -> Result<()> {
        if batch.histories.is_empty() {
            return Ok(());
        }
        let ReadBatch { histories, .. } = std::mem::take(batch);
        let count = histories.len();
        // Only an open thread takes its transcript once indexed; the others are dropped as soon
        // as they are projected, so the batch is not held twice.
        let prepared: Vec<_> = histories
            .iter()
            .map(|(thread, _, _)| {
                let open = self.sessions.get(&thread.id).is_some();
                (self.overlay(thread.clone()).title, open)
            })
            .collect();
        let store = self.store.clone();
        let (changes, refreshed) = blocking(job("index", id, None), move || {
            let mut indexed = Vec::with_capacity(histories.len());
            let mut refreshed = Vec::new();
            for ((thread, mark, transcript), (title, open)) in histories.into_iter().zip(prepared) {
                let projection = Projection::try_from_history(&thread, &transcript.items)?;
                let usage = transcript.usage.clone();
                if open {
                    refreshed.push((thread.clone(), transcript));
                }
                indexed.push(IndexedHistory {
                    thread,
                    mark,
                    projection,
                    usage,
                    title,
                });
            }
            let changes = store.index_histories(&indexed)?;
            Ok((changes, refreshed))
        })
        .await?;
        for (thread, transcript) in refreshed {
            if let Some(actor) = self.sessions.get(&thread.id) {
                actor.refresh_history(self.store.get(&thread.id)?.unwrap_or(thread), transcript);
            }
        }
        self.publish_history(changes);
        synced.indexed += count;
        synced.scanned += count;
        Ok(())
    }

    async fn read_for_index(
        &self,
        agent: &Arc<dyn Agent>,
        summary: &ThreadSummary,
        allow_protocol: bool,
    ) -> Result<Option<Transcript>> {
        arco_agent_api::blocking::context(
            job("read-for-index", agent.id(), Some(&summary.id)),
            self.read_index_inner(agent, summary, allow_protocol),
        )
        .await
    }

    async fn read_index_inner(
        &self,
        agent: &Arc<dyn Agent>,
        summary: &ThreadSummary,
        allow_protocol: bool,
    ) -> Result<Option<Transcript>> {
        #[cfg(feature = "acp")]
        if agent.id() == "deepseek" {
            let snapshot = self.read_deepseek_store(summary).await;
            if matches!(snapshot, Ok(Some(_))) || !allow_protocol {
                return snapshot;
            }
            return match self.read_authoritative_history_items(agent, summary).await {
                Ok(transcript) => Ok(Some(transcript)),
                Err(error) if error.code == ErrorCode::NotResumable => snapshot,
                Err(error) => Err(error),
            };
        }
        if agent.id() == "devin" && agent.process_auth() != Some(arco_proto::AuthState::Ok) {
            return agent.read_without_runtime(&summary.native_id).await;
        }
        if agent.id() == "claude" {
            return agent.read_without_runtime(&summary.native_id).await;
        }
        if allow_protocol {
            return self.read_history_items(agent, summary).await.map(Some);
        }
        if self.history_rolled_back(summary) {
            return Ok(None);
        }
        #[cfg(feature = "codex")]
        if is_codex(agent.id()) {
            if summary
                .origin
                .as_deref()
                .is_some_and(|origin| origin.starts_with("Codex desktop catalog ("))
            {
                return Ok(Some(Transcript::default()));
            }
            return self.read_codex_store(summary).await;
        }
        agent.read_without_runtime(&summary.native_id).await
    }

    #[cfg(feature = "acp")]
    async fn read_deepseek_store(&self, summary: &ThreadSummary) -> Result<Option<Transcript>> {
        if summary.agent_id != "deepseek" {
            return Ok(None);
        }
        let Some(root) = self
            .registry()
            .history_paths
            .get("deepseek")
            .and_then(|paths| paths.first())
            .cloned()
        else {
            return Ok(None);
        };
        let id = summary.native_id.clone();
        let cwd = summary.cwd.clone();
        blocking(job("read", "deepseek", Some(&summary.id)), move || {
            native::deepseek::read(&root, &id, cwd.as_deref().map(Path::new))
        })
        .await
    }

    #[cfg(feature = "codex")]
    async fn codex_location(&self, summary: &ThreadSummary) -> Result<Option<CodexLocation>> {
        let agent = summary.agent_id.as_str();
        let id = summary.native_id.as_str();
        let registry = self.registry();
        let Some(roots) = registry
            .history_paths
            .get(agent)
            .filter(|roots| !roots.is_empty())
        else {
            return Ok(None);
        };
        {
            let cache = self.codex_rollouts.read().unwrap();
            if let Some(cache) = cache.get(agent).filter(|cache| cache.roots == *roots)
                && let Some(parts) = cache.paths.get(id)
            {
                let index = cache.sources.get(id).copied().unwrap_or(0);
                return Ok(Some((roots[index].clone(), Some(parts.clone()))));
            }
        }
        let mut root = roots[0].clone();
        if roots.len() > 1 {
            let homes = roots.clone();
            let native_id = id.to_owned();
            if let Some(owner) = blocking_history(
                self.history_reads.clone(),
                job("locate", agent, Some(id)),
                move || thread_home(&homes, &native_id),
            )
            .await?
            {
                root = owner;
            }
        }
        Ok(Some((root, None)))
    }

    #[cfg(feature = "codex")]
    async fn read_codex_store(&self, summary: &ThreadSummary) -> Result<Option<Transcript>> {
        let Some((root, paths)) = self.codex_location(summary).await? else {
            return Ok(None);
        };
        let id = summary.native_id.clone();
        let profile = crate::registry::is_codex_profile(&summary.agent_id);
        blocking_history(
            self.history_reads.clone(),
            job("read", &summary.agent_id, Some(&id)),
            move || native::codex_fallback(&root, &id, paths, profile),
        )
        .await
    }

    #[cfg(feature = "codex")]
    async fn history_projection(&self, summary: &ThreadSummary) -> Option<CodexLocation> {
        if !is_codex(&summary.agent_id) || summary.live || self.history_rolled_back(summary) {
            return None;
        }
        let (root, parts) = self.codex_location(summary).await.ok()??;
        let compressed = parts.as_ref().map(|paths| {
            paths
                .iter()
                .any(|path| path.extension().is_some_and(|ext| ext == "zst"))
        });
        let compressed = compressed.or_else(|| {
            self.store
                .history_mark(&summary.id)
                .ok()
                .flatten()
                .map(|mark| mark.contains(":compressed"))
        });
        (compressed == Some(false)).then_some((root, parts))
    }

    pub(crate) async fn read_history_page(
        &self,
        summary: &ThreadSummary,
        before: u64,
        limit: usize,
        defer: bool,
    ) -> Option<ThreadItemsResult> {
        #[cfg(feature = "codex")]
        {
            let (root, _) = self.history_projection(summary).await?;
            let id = summary.native_id.clone();
            let cache = self.projections.clone();
            blocking_history(
                self.history_reads.clone(),
                job("page", &summary.agent_id, Some(&summary.id)),
                move || cache.page(&root, &id, before, limit, defer),
            )
            .await
            .ok()
            .flatten()
        }
        #[cfg(not(feature = "codex"))]
        {
            let _ = (summary, before, limit, defer);
            None
        }
    }

    pub(crate) async fn find_history_projection(
        &self,
        summary: &ThreadSummary,
        query: &str,
    ) -> Option<arco_proto::rpc::ThreadFindResult> {
        #[cfg(feature = "codex")]
        {
            let (root, _) = self.history_projection(summary).await?;
            let id = summary.native_id.clone();
            let query = query.to_owned();
            let cache = self.projections.clone();
            blocking_history(
                self.history_reads.clone(),
                job("find", &summary.agent_id, Some(&summary.id)),
                move || cache.find(&root, &id, &query),
            )
            .await
            .ok()
            .flatten()
        }
        #[cfg(not(feature = "codex"))]
        {
            let _ = (summary, query);
            None
        }
    }

    pub(crate) async fn fetch_projection_usage(
        &self,
        summary: &ThreadSummary,
    ) -> Option<arco_proto::ThreadUsage> {
        #[cfg(feature = "codex")]
        {
            let (root, parts) = self.history_projection(summary).await?;
            let native_id = summary.native_id.clone();
            let profile = crate::registry::is_codex_profile(&summary.agent_id);
            let usage = blocking_history(
                self.history_reads.clone(),
                job("usage", &summary.agent_id, Some(&summary.id)),
                move || native::codex_usage(&root, &native_id, parts, profile),
            )
            .await
            .ok()?;
            if usage == arco_proto::ThreadUsage::default() {
                return None;
            }
            let _history_guard = self.history_edits.read().await;
            if self.thread_purged(&summary.id) {
                return None;
            }
            let store = self.store.clone();
            let id = summary.id.clone();
            blocking(
                job("remember-usage", &summary.agent_id, Some(&summary.id)),
                move || store.remember_history_usage(&id, usage),
            )
            .await
            .ok()
        }
        #[cfg(not(feature = "codex"))]
        {
            let _ = summary;
            None
        }
    }

    pub(crate) async fn read_history_items(
        &self,
        agent: &Arc<dyn Agent>,
        summary: &ThreadSummary,
    ) -> Result<Transcript> {
        if self.history_rolled_back(summary) {
            return self.read_authoritative_history_items(agent, summary).await;
        }
        #[cfg(feature = "acp")]
        if summary.agent_id == "deepseek" {
            let snapshot = self.read_deepseek_store(summary).await;
            if let Ok(Some(transcript)) = snapshot {
                return Ok(transcript);
            }
            return match self.read_authoritative_history_items(agent, summary).await {
                Err(error) if summary.resumable && error.code == ErrorCode::NotResumable => {
                    if let Err(error) = snapshot {
                        self.home
                            .log(&format!("Reading {} history: {error}", summary.id));
                    }
                    Ok(native::deepseek::unavailable())
                }
                result => result,
            };
        }
        if is_codex(agent.id())
            && summary
                .origin
                .as_deref()
                .is_some_and(|origin| origin.starts_with("Codex desktop catalog ("))
        {
            return Ok(Transcript::default());
        }
        #[cfg(feature = "codex")]
        let local = if is_codex(agent.id()) && !summary.live {
            match self.read_codex_store(summary).await {
                Ok(Some(transcript)) => return Ok(transcript),
                result => result,
            }
        } else {
            Ok(None)
        };
        let result = self.read_authoritative_history_items(agent, summary).await;
        #[cfg(feature = "codex")]
        if is_codex(agent.id())
            && result
                .as_ref()
                .map_or(true, |transcript| transcript.items.is_empty())
        {
            let local = if summary.live {
                self.read_codex_store(summary).await
            } else {
                local
            };
            if let Some(transcript) = local? {
                return Ok(transcript);
            }
        }
        result
    }

    fn history_rolled_back(&self, summary: &ThreadSummary) -> bool {
        self.home.read_state(|state| {
            state
                .threads
                .get(&summary.id)
                .is_some_and(|overlay| overlay.history_rolled_back)
        })
    }

    pub(crate) async fn read_authoritative_history_items(
        &self,
        agent: &Arc<dyn Agent>,
        summary: &ThreadSummary,
    ) -> Result<Transcript> {
        let read = arco_agent_api::blocking::context(
            job("native-read", agent.id(), Some(&summary.id)),
            agent.read(&summary.native_id, summary.cwd.as_deref().map(Path::new)),
        );
        if is_codex(agent.id()) {
            time::timeout(Duration::from_secs(8), read)
                .await
                .map_err(internal)
                .and_then(std::convert::identity)
        } else {
            read.await
        }
    }

    async fn live_index_worker(self: Arc<Self>) {
        loop {
            self.index_requested.notified().await;
            time::sleep(Duration::from_millis(500)).await;
            let mut waiting_for_text = false;
            let mut failed = false;
            for actor in self.sessions.snapshot() {
                let (ready, pending_text) = actor.index_readiness();
                waiting_for_text |= pending_text;
                if !ready {
                    continue;
                }
                let _history_guard = self.history_edits.read().await;
                match blocking(job("live-index", "live", None), move || {
                    actor.flush_index(false)
                })
                .await
                {
                    Ok(changes) => self.publish_history(changes),
                    Err(error) => {
                        failed = true;
                        self.home.log(&format!("Indexing live history: {error}"));
                    }
                }
            }
            if failed {
                time::sleep(Duration::from_secs(5)).await;
            }
            if waiting_for_text || failed {
                self.index_requested.notify_one();
            }
            if self
                .project_refresh_requested
                .swap(false, std::sync::atomic::Ordering::AcqRel)
            {
                let core = self.clone();
                let _ = blocking(job("projects", "all", None), move || {
                    core.publish_projects();
                    Ok(())
                })
                .await;
            }
        }
    }

    fn progress(&self, id: &str, scanned: usize, total: usize, done: bool) {
        self.publish(ServerEvent::IndexProgress {
            agent_id: id.into(),
            scanned: scanned.try_into().unwrap_or(u32::MAX),
            total: total.try_into().unwrap_or(u32::MAX),
            done,
        });
    }

    pub(crate) fn publish_history(&self, changes: Changes) {
        if changes.upserted.is_empty() && changes.removed.is_empty() {
            return;
        }
        let mut upserted = Vec::new();
        let mut projects = !changes.removed.is_empty();
        for summary in changes.upserted {
            if let Some(actor) = self.sessions.get(&summary.id) {
                actor.refresh_links(&summary);
            }
            projects |= summary.cwd.is_some();
            upserted.push(self.overlay_with_live(summary));
        }
        let mut upserted = upserted.into_iter();
        loop {
            let threads: Vec<_> = upserted.by_ref().take(32).collect();
            if threads.is_empty() {
                break;
            }
            self.publish(ServerEvent::ThreadsUpserted { threads });
        }
        if !changes.removed.is_empty() {
            self.publish(ServerEvent::ThreadsRemoved {
                thread_ids: changes.removed,
            });
        }
        if projects {
            self.request_project_refresh();
        }
    }
}

async fn list(agent: &Arc<dyn Agent>) -> Result<(Vec<SessionRecord>, bool)> {
    let mut records = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor = None;
    let mut complete = true;
    loop {
        let page = agent.list(cursor).await?;
        complete &= !page.incomplete;
        records.extend(
            page.sessions
                .into_iter()
                .filter(|record| !record.native_id.is_empty()),
        );
        let Some(next) = page.next_cursor else {
            return Ok((records, complete));
        };
        if !seen.insert(next.clone()) {
            return Err(internal("Agent returned a repeated history cursor"));
        }
        cursor = Some(next);
    }
}

fn job(operation: &'static str, agent: &str, thread: Option<&str>) -> String {
    let agent = if agent.len() <= 64
        && agent
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    {
        agent
    } else {
        "custom"
    };
    let thread = thread
        .map(|id| crate::sha256_hex(id.as_bytes()))
        .unwrap_or_else(|| "none".into());
    format!("core.history.{operation} agent={agent} thread_sha256={thread}")
}

async fn blocking<T: Send + 'static>(
    operation: String,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    arco_agent_api::blocking::run(operation, work).await
}

#[cfg(feature = "codex")]
async fn blocking_history<T: Send + 'static>(
    gate: Arc<tokio::sync::Semaphore>,
    operation: String,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let permit = gate.acquire_owned().await.map_err(internal)?;
    blocking(operation, move || {
        // A cancelled reader must not release capacity while SQLite is still running.
        let _permit = permit;
        work()
    })
    .await
}

fn insert(
    entries: &mut HashMap<String, Entry>,
    id: &str,
    record: SessionRecord,
    archived: bool,
    mark: String,
) {
    let hint = record.parent_native_id.as_ref().map(|parent| {
        if parent.contains(':') {
            parent.clone()
        } else {
            format!("{id}:{parent}")
        }
    });
    let mut thread = summary(id, record);
    thread.archived = archived;
    entries.insert(thread.id.clone(), Entry { thread, hint, mark });
}

fn record_mark(record: &SessionRecord) -> String {
    let mut mark = Fingerprint::new("history.record.v1");
    serde_json::to_writer(
        &mut mark,
        &(
            record.updated_at,
            record.created_at,
            &record.title,
            &record.source,
            &record.origin,
            record
                .cwd
                .as_ref()
                .map(|path| path.as_os_str().as_encoded_bytes()),
            record.resumable,
            &record.parent_native_id,
            &record.model,
            &record.preview,
            record.internal,
        ),
    )
    .expect("History metadata serializes into an infallible digest writer");
    mark.finish()
}

struct Fingerprint {
    digest: Sha256,
    #[cfg(test)]
    bytes: usize,
    #[cfg(test)]
    writes: usize,
}

impl Fingerprint {
    fn new(domain: &str) -> Self {
        let mut value = Self {
            digest: Sha256::new(),
            #[cfg(test)]
            bytes: 0,
            #[cfg(test)]
            writes: 0,
        };
        value.field(domain.as_bytes());
        value
    }

    fn field(&mut self, bytes: &[u8]) {
        use std::io::Write;
        self.write_all(&(bytes.len() as u64).to_le_bytes()).unwrap();
        self.write_all(bytes).unwrap();
    }

    fn finish(self) -> String {
        faster_hex::hex_string(&self.digest.finalize())
    }
}

impl std::io::Write for Fingerprint {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.digest.update(bytes);
        #[cfg(test)]
        {
            self.bytes += bytes.len();
            self.writes += 1;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn native_mark(raw: &str) -> String {
    let mut value = Fingerprint::new("history.native.v1");
    value.field(raw.as_bytes());
    marked_fingerprint(value, raw.contains(":compressed"))
}

fn combined_mark(record: &str, file: &str) -> String {
    let mut value = Fingerprint::new("history.combined.v1");
    value.field(record.as_bytes());
    value.field(file.as_bytes());
    marked_fingerprint(value, file.ends_with(":compressed"))
}

fn marked_fingerprint(value: Fingerprint, compressed: bool) -> String {
    let mut mark = value.finish();
    if compressed {
        mark.push_str(":compressed");
    }
    mark
}

fn file_name(path: &Path) -> Option<&str> {
    path.file_name().and_then(|name| name.to_str())
}

fn relevant(id: &str, path: &Path) -> bool {
    let name = file_name(path).unwrap_or_default();
    if name.ends_with("-shm") {
        return false;
    }
    match id {
        "claude" => {
            name.ends_with(".jsonl") || name.ends_with(".meta.json") || path.extension().is_none()
        }
        id if is_codex(id) => {
            !name.ends_with("-shm")
                && (name.starts_with("state_")
                    || name.starts_with("thread_history_")
                    || name.starts_with("rollout-")
                    || name.starts_with("codex.db")
                    || name.starts_with("codex-dev.db"))
        }
        "deepseek" => {
            name == "workspace.json" || name.ends_with(".jsonl") || name.ends_with(".jsonl.zstd")
        }
        "antigravity" => {
            name.ends_with(".db") || name.ends_with(".db-wal") || name.ends_with(".jsonl")
        }
        _ => true,
    }
}

fn file_mark(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(format!(":{}:{}", modified.as_nanos(), metadata.len()))
}

fn modified_ms(path: &Path) -> i64 {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or_else(now, |time| time.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, sync::Mutex};

    use arco_agent_api::{
        AgentError, AgentOptions, EventSink, Session, SessionEvent, SessionPage, StartRequest,
        WireLog, async_trait,
    };
    use arco_proto::{
        AgentInfo, AuthState, ConfigOption, ContentBlock, RateLimit, RequestResolution,
        ThreadSource, ThreadStatus, ThreadUsage,
        rpc::{
            AgentOptionsParams, AuthenticateResult, SearchParams, ThreadStartParams,
            ThreadsListParams,
        },
    };
    use serde_json::json;

    use super::*;
    use crate::home::Home;

    #[cfg(feature = "codex")]
    #[tokio::test]
    async fn cancelled_page_readers_hold_capacity_until_blocking_work_finishes() {
        let gate = Arc::new(tokio::sync::Semaphore::new(2));
        let (started, mut starts) = mpsc::unbounded_channel();
        let mut releases = Vec::new();
        let mut readers = Vec::new();
        for index in 0..2 {
            let (release, wait) = std::sync::mpsc::channel::<()>();
            releases.push(release);
            let gate = gate.clone();
            let started = started.clone();
            readers.push(tokio::spawn(blocking_history(
                gate,
                job("test-reader", "codex", None),
                move || {
                    started.send(index).unwrap();
                    let _ = wait.recv();
                    Ok(())
                },
            )));
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            for _ in 0..2 {
                starts.recv().await.unwrap();
            }
        })
        .await
        .unwrap();
        for reader in readers {
            reader.abort();
            assert!(reader.await.unwrap_err().is_cancelled());
        }
        assert_eq!(gate.available_permits(), 0);
        let third = tokio::spawn(blocking_history(
            gate.clone(),
            job("test-reader", "codex", None),
            move || {
                started.send(2).unwrap();
                Ok(42)
            },
        ));
        assert!(
            tokio::time::timeout(Duration::from_millis(50), starts.recv())
                .await
                .is_err()
        );
        drop(releases);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), third)
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            42
        );
        let finished =
            tokio::time::timeout(Duration::from_secs(5), gate.clone().acquire_many_owned(2))
                .await
                .unwrap()
                .unwrap();
        drop(finished);
        assert_eq!(gate.available_permits(), 2);
    }

    #[cfg(feature = "codex")]
    #[tokio::test]
    async fn cancelling_a_cooperative_history_reader_releases_capacity_after_actual_exit() {
        let gate = Arc::new(tokio::sync::Semaphore::new(1));
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let exited = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let finished = exited.clone();
        let reader = tokio::spawn(blocking_history(
            gate.clone(),
            job("cancel-reader", "codex", None),
            move || {
                let _ = started_tx.send(());
                while arco_agent_api::blocking::check().is_ok() {
                    std::thread::yield_now();
                }
                finished.store(true, Ordering::Release);
                arco_agent_api::blocking::check()
            },
        ));
        started_rx.await.unwrap();
        reader.abort();
        assert!(reader.await.unwrap_err().is_cancelled());
        let permit = tokio::time::timeout(Duration::from_secs(5), gate.clone().acquire_owned())
            .await
            .unwrap()
            .unwrap();
        assert!(exited.load(Ordering::Acquire));
        drop(permit);
        assert_eq!(
            blocking_history(gate, job("next-reader", "codex", None), || Ok(42))
                .await
                .unwrap(),
            42
        );
    }

    #[test]
    fn native_history_watch_ignores_sqlite_shared_memory_but_keeps_wal_changes() {
        for name in [
            "state_5.sqlite",
            "state_5.sqlite-wal",
            "thread_history_1.sqlite-wal",
            "rollout-2026-12-04.jsonl",
        ] {
            assert!(relevant("codex", Path::new(name)), "{name}");
        }
        for name in [
            "state_5.sqlite-shm",
            "thread_history_1.sqlite-shm",
            "codex.db-shm",
        ] {
            assert!(!relevant("codex", Path::new(name)), "{name}");
        }
    }

    struct InventoryAgent {
        id: &'static str,
        auth: Mutex<Option<AuthState>>,
        listing: Mutex<Result<SessionPage>>,
        initial_usage: Option<ThreadUsage>,
    }

    #[async_trait]
    impl Agent for InventoryAgent {
        fn id(&self) -> &str {
            self.id
        }

        async fn info(&self) -> AgentInfo {
            let mut info = crate::registry::disabled_info(self.id);
            info.installed = true;
            info.auth.state = self.process_auth().unwrap_or(AuthState::Ok);
            info
        }

        fn process_auth(&self) -> Option<AuthState> {
            *self.auth.lock().unwrap()
        }

        async fn authenticate(&self, _: &str) -> Result<AuthenticateResult> {
            unreachable!()
        }

        async fn options(
            &self,
            _: Option<&Path>,
            _: &BTreeMap<String, String>,
        ) -> Result<AgentOptions> {
            unreachable!()
        }

        async fn list(&self, _: Option<String>) -> Result<SessionPage> {
            self.listing.lock().unwrap().clone()
        }

        async fn list_without_runtime(&self) -> Result<Option<SessionPage>> {
            Ok((self.id == "antigravity").then(SessionPage::default))
        }

        async fn delete_conversation(&self, native_id: &str) -> Result<()> {
            let mut listing = self.listing.lock().unwrap();
            let page = listing.as_mut().map_err(|error| error.clone())?;
            page.sessions.retain(|record| record.native_id != native_id);
            Ok(())
        }

        fn history_edit_capabilities(&self) -> arco_proto::HistoryEditCapabilities {
            arco_proto::HistoryEditCapabilities {
                delete_conversation: (self.id == "codex").then_some(true),
                ..Default::default()
            }
        }

        async fn read(&self, _: &str, _: Option<&Path>) -> Result<Transcript> {
            if self.id == "deepseek" {
                return Err(AgentError::new(
                    ErrorCode::NotResumable,
                    "ACP agent does not support history replay",
                ));
            }
            Ok(Transcript::default())
        }

        async fn start(&self, _: StartRequest, sink: EventSink) -> Result<Arc<dyn Session>> {
            if let Some(usage) = &self.initial_usage {
                sink.send(SessionEvent::Usage(usage.clone())).unwrap();
            }
            Ok(Arc::new(LiveSession("in-memory".into(), sink)))
        }

        async fn attach(
            &self,
            native_id: &str,
            _: Option<&Path>,
            sink: EventSink,
        ) -> Result<Arc<dyn Session>> {
            assert_eq!(self.id, "deepseek");
            Ok(Arc::new(LiveSession(native_id.into(), sink)))
        }

        async fn shutdown(&self) {
            *self.auth.lock().unwrap() = None;
        }
    }

    struct LiveSession(String, EventSink);

    #[async_trait]
    impl Session for LiveSession {
        fn native_id(&self) -> &str {
            &self.0
        }

        async fn send(&self, _: Vec<ContentBlock>) -> Result<()> {
            self.1
                .send(SessionEvent::Status(ThreadStatus::Idle))
                .unwrap();
            Ok(())
        }

        async fn interrupt(&self) -> Result<()> {
            unreachable!()
        }

        async fn set_option(&self, _: &str, _: &str) -> Result<Vec<ConfigOption>> {
            unreachable!()
        }

        async fn respond(&self, _: &str, _: RequestResolution) -> Result<()> {
            unreachable!()
        }

        async fn detach(&self) {}

        fn wire_log(&self) -> Arc<WireLog> {
            Arc::new(WireLog::new(1024))
        }
    }

    fn record(id: &str) -> SessionRecord {
        SessionRecord {
            native_id: id.into(),
            title: id.into(),
            preview: None,
            cwd: None,
            created_at: None,
            updated_at: 1,
            source: ThreadSource::Cli,
            origin: None,
            model: None,
            resumable: true,
            parent_native_id: None,
            internal: false,
        }
    }

    #[test]
    fn record_fingerprints_are_fixed_size_and_detect_every_change_bearing_field() {
        let original = record("same-id");
        let mark = record_mark(&original);
        assert_eq!(mark.len(), 64);
        assert!(
            mark.bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        );
        assert_eq!(mark, record_mark(&original.clone()));
        let mut variants = vec![original.clone(); 11];
        variants[0].updated_at += 1;
        variants[1].created_at = Some(0);
        variants[2].title.push_str(" changed");
        variants[3].source = ThreadSource::Exec;
        variants[4].origin = Some("other origin".into());
        variants[5].cwd = Some("another/path".into());
        variants[6].resumable = false;
        variants[7].parent_native_id = Some("parent".into());
        variants[8].model = Some("model".into());
        variants[9].preview = Some("preview".into());
        variants[10].internal = true;
        for (index, changed) in variants.into_iter().enumerate() {
            let next = record_mark(&changed);
            assert_eq!(next.len(), 64);
            assert_ne!(mark, next, "field {index}");
        }
        let mut huge = original;
        huge.title = "large metadata \"中文\"\\\n".repeat(100_000);
        assert!(huge.title.len() > 2 * 1024 * 1024);
        let huge_mark = record_mark(&huge);
        assert_eq!(huge_mark.len(), 64);
        assert_eq!(huge_mark, record_mark(&huge));
        huge.title.push('x');
        assert_ne!(record_mark(&huge), huge_mark);
    }

    #[test]
    fn streamed_fingerprints_frame_fields_and_keep_linear_work_with_large_sidechains() {
        use std::io::Write;
        let fields = |domain, first: &[u8], second: &[u8]| {
            let mut mark = Fingerprint::new(domain);
            mark.field(first);
            mark.field(second);
            mark.finish()
        };
        assert_ne!(fields("a", b"ab", b"c"), fields("a", b"a", b"bc"));
        assert_ne!(fields("a", b"ab", b"c"), fields("b", b"ab", b"c"));
        let mut whole = Fingerprint::new("stream");
        whole.write_all(b"same bytes").unwrap();
        let mut chunks = Fingerprint::new("stream");
        for chunk in [b"same".as_slice(), b" ", b"bytes"] {
            chunks.write_all(chunk).unwrap();
        }
        assert_eq!(whole.finish(), chunks.finish());
        let large = |count: u64| {
            let mut mark = Fingerprint::new("history.claude-sidechains.v1");
            let payload = [b'x'; 256];
            for index in 0..count {
                mark.field(&index.to_le_bytes());
                mark.field(&payload);
            }
            assert!(
                std::mem::size_of_val(&mark) <= 256,
                "Digest state does not grow with input"
            );
            mark
        };
        let once = large(8192);
        let twice = large(16384);
        let initial = Fingerprint::new("history.claude-sidechains.v1");
        assert!(once.bytes > 2 * 1024 * 1024);
        assert_eq!(
            twice.bytes - initial.bytes,
            2 * (once.bytes - initial.bytes)
        );
        assert_eq!(
            twice.writes - initial.writes,
            2 * (once.writes - initial.writes)
        );
        assert_eq!(once.finish().len(), 64);
        assert_eq!(twice.finish().len(), 64);
    }

    #[tokio::test]
    async fn fingerprint_marks_share_failure_cache_and_indexed_equality_without_reindexing() {
        let root = tempfile::tempdir().unwrap();
        let agent = CountingAgent::new("kiro", vec![record("fingerprint")]);
        agent.read_error.store(true, Ordering::SeqCst);
        let erased: Arc<dyn Agent> = agent.clone();
        let registry = Registry::new([erased.clone()]).unwrap();
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let core = Core::new(home, registry);
        let registry = core.registry();
        core.remember_created_here("kiro:fingerprint");
        let mut first = core
            .scan(&registry, &erased, true, true, &HashMap::new())
            .await
            .unwrap();
        assert_eq!(first.queue.len(), 1);
        let original = first.queue[0].1.clone();
        assert_eq!(original.strip_suffix("|arco").unwrap().len(), 64);
        core.drain(&registry, &erased, &mut first, None)
            .await
            .unwrap();
        assert_eq!((agent.reads(), first.failed), (1, 1));
        let failed: HashMap<_, _> = first.failures.into_iter().collect();
        assert_eq!(failed["kiro:fingerprint"], original);
        let same = core
            .scan(&registry, &erased, true, true, &failed)
            .await
            .unwrap();
        assert!(same.queue.is_empty());
        assert_eq!(agent.reads(), 1);
        agent.listing.lock().unwrap()[0].title.push_str(" changed");
        agent.read_error.store(false, Ordering::SeqCst);
        let mut changed = core
            .scan(&registry, &erased, true, true, &failed)
            .await
            .unwrap();
        assert_eq!(changed.queue.len(), 1);
        let next = changed.queue[0].1.clone();
        assert_ne!(original, next);
        core.drain(&registry, &erased, &mut changed, None)
            .await
            .unwrap();
        assert_eq!((agent.reads(), changed.indexed), (2, 1));
        let stored = core.store.marks("kiro").unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].1.as_deref(), Some(next.as_str()));
        assert_eq!(stored[0].2, stored[0].1);
        let again = core
            .scan(&registry, &erased, true, true, &failed)
            .await
            .unwrap();
        assert!(again.queue.is_empty());
        assert_eq!(agent.reads(), 2);
        assert_eq!(
            core.store.get("kiro:fingerprint").unwrap().unwrap().source,
            ThreadSource::Arco
        );
    }

    #[cfg(feature = "codex")]
    #[tokio::test]
    async fn compact_compressed_marks_keep_projection_fallback_and_status_tags() {
        let root = tempfile::tempdir().unwrap();
        let native = root.path().join("codex");
        fs::create_dir(&native).unwrap();
        let agent = CountingAgent::new("codex", Vec::new());
        let registry = Registry::new([agent as Arc<dyn Agent>])
            .unwrap()
            .watch_history("codex", vec![native.clone()]);
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let core = Core::new(home, registry);
        let thread = summary("codex", record("compressed"));
        let plain = native_mark("plain source");
        core.store
            .mark(&thread, None, &plain, &thread.title)
            .unwrap();
        assert_eq!(core.history_projection(&thread).await, Some((native, None)));
        let compressed = combined_mark(
            &record_mark(&record("compressed")),
            &native_mark("source:compressed:spawn-activity"),
        );
        assert_eq!(compressed.strip_suffix(":compressed").unwrap().len(), 64);
        core.store
            .mark(&thread, None, &format!("{compressed}|arco"), &thread.title)
            .unwrap();
        assert!(core.history_projection(&thread).await.is_none());
        let unreadable = format!("unreadable:{compressed}|arco");
        assert!(unreadable.starts_with("unreadable:"));
        assert_eq!(
            unreadable
                .strip_prefix("unreadable:")
                .unwrap()
                .strip_suffix("|arco"),
            Some(compressed.as_str())
        );
        assert!(unreadable.len() <= 92);
    }

    #[cfg(feature = "acp")]
    #[tokio::test]
    async fn compact_unreadable_native_marks_retry_only_after_source_change() {
        let root = tempfile::tempdir().unwrap();
        let native = root.path().join("dsh");
        let id = "session-00000000-0000-4000-8000-000000000009";
        let log = native
            .join("sessions/project")
            .join(id)
            .join("session.v4.jsonl.zstd");
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        fs::write(&log, b"invalid compressed frame").unwrap();
        let agent: Arc<dyn Agent> = Arc::new(InventoryAgent {
            id: "deepseek",
            auth: Mutex::new(None),
            listing: Mutex::new(Ok(SessionPage {
                sessions: vec![record(id)],
                ..Default::default()
            })),
            initial_usage: None,
        });
        let registry = Registry::new([agent.clone()])
            .unwrap()
            .watch_history("deepseek", vec![native]);
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let core = Core::new(home, registry);
        let registry = core.registry();
        let thread_id = format!("deepseek:{id}");
        core.remember_created_here(&thread_id);
        let broken = core
            .scan(&registry, &agent, true, true, &HashMap::new())
            .await
            .unwrap();
        assert_eq!(broken.failed, 1);
        assert!(broken.queue.is_empty());
        let first = core.store.history_mark(&thread_id).unwrap().unwrap();
        assert_eq!(
            first
                .strip_prefix("unreadable:")
                .unwrap()
                .strip_suffix("|arco")
                .unwrap()
                .len(),
            64
        );
        let same = core
            .scan(&registry, &agent, true, true, &HashMap::new())
            .await
            .unwrap();
        assert_eq!(same.failed, 0);
        assert!(same.queue.is_empty());
        assert_eq!(core.store.history_mark(&thread_id).unwrap().unwrap(), first);
        let header =
            json!({"type":"session","version":4,"id":id,"cwd":root.path(),"createdAt":999});
        fs::write(
            &log,
            zstd::encode_all(format!("{header}\n").as_bytes(), 1).unwrap(),
        )
        .unwrap();
        let fixed = core
            .scan(&registry, &agent, true, true, &HashMap::new())
            .await
            .unwrap();
        assert_eq!(fixed.failed, 0);
        assert_eq!(fixed.queue.len(), 1);
        assert_ne!(fixed.queue[0].1, first);
        assert!(!fixed.queue[0].1.starts_with("unreadable:"));
        assert_eq!(fixed.queue[0].1.strip_suffix("|arco").unwrap().len(), 64);
    }

    #[tokio::test]
    async fn purge_cleans_local_records_only_after_the_agent_deletes_the_session() {
        use arco_proto::{RawDirection, RawEntry, rpc::ThreadSetDeletedParams};

        let root = tempfile::tempdir().unwrap();
        let agent = Arc::new(InventoryAgent {
            id: "codex",
            auth: Mutex::new(None),
            listing: Mutex::new(Err(internal("Native deletion failed"))),
            initial_usage: None,
        });
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let registry = Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap();
        let core = Core::new(home, registry);
        let native = record("purge-fixture");
        let thread = summary("codex", native.clone());
        core.store
            .mark(&thread, None, "mark", &thread.title)
            .unwrap();
        core.home
            .write_raw(
                &thread.id,
                &[RawEntry {
                    ts: 0,
                    direction: RawDirection::Received,
                    text: "fixture log".into(),
                }],
            )
            .unwrap();
        let actor = core.thread(&thread.id).await.unwrap();

        assert!(actor.purge().await.is_err());
        assert!(!core.thread_deleted(&thread.id));
        assert_eq!(core.home.read_raw(&thread.id).unwrap().len(), 1);

        *agent.listing.lock().unwrap() = Ok(SessionPage {
            sessions: vec![native],
            ..Default::default()
        });
        actor.purge().await.unwrap();
        assert!(agent.list(None).await.unwrap().sessions.is_empty());
        assert!(core.store.get(&thread.id).unwrap().is_none());
        assert!(core.home.read_raw(&thread.id).unwrap().is_empty());
        assert!(core.sessions.get(&thread.id).is_none());

        *agent.listing.lock().unwrap() = Ok(SessionPage {
            sessions: vec![record("purge-fixture")],
            ..Default::default()
        });
        core.refresh_history().await;
        core.thread_changed(thread.clone());
        assert!(core.store.get(&thread.id).unwrap().is_none());

        core.store
            .mark(&thread, None, "stale", &thread.title)
            .unwrap();
        assert!(
            core.set_thread_deleted(ThreadSetDeletedParams {
                thread_id: thread.id,
                deleted: false,
                purge: None,
            })
            .is_err()
        );
    }

    #[cfg(feature = "acp")]
    #[tokio::test]
    async fn deepseek_history_search_and_archive_work_without_acp_replay() {
        const FIRST: &str = "session-00000000-0000-4000-8000-000000000001";
        const SECOND: &str = "session-00000000-0000-4000-8000-000000000002";
        const BROKEN: &str = "session-00000000-0000-4000-8000-000000000003";

        let root = tempfile::tempdir().unwrap();
        let dsh = root.path().join(".dsh");
        let workspace = dsh.join("storages/workspace.json");
        fs::create_dir_all(workspace.parent().unwrap()).unwrap();
        let project = root.path().join("workspace");
        fs::create_dir(&project).unwrap();

        let log = |id: &str| {
            let path = dsh
                .join("sessions/project")
                .join(id)
                .join("session.v4.jsonl.zstd");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            path
        };
        let rows = [
            json!({"type":"turn/start","time":1000,"data":{"turn":1}}),
            json!({"type":"user/message","time":1001,"data":{"id":"user-1","source":{"kind":"user"},"content":[{"type":"text","text":"A searchable question"}]}}),
            json!({"type":"user/message","time":1002,"data":{"source":{"kind":"runtime-context"},"content":[{"type":"text","text":"Private runtime snapshot"}]}}),
            json!({"type":"assistant/message","time":1003,"data":{"message":{"id":"assistant-1","content":[{"type":"reasoning","text":"A hidden thought"},{"type":"text","text":"A searchable answer"}]}}}),
            json!({"type":"session/title","time":1004,"data":{"title":"Native DSH title"}}),
            json!({"type":"turn/end","time":1005,"data":{"turn":1,"reason":{"kind":"completed"}}}),
        ];
        for id in [FIRST, SECOND] {
            let header =
                json!({"type":"session","version":4,"id":id,"cwd":project,"createdAt":999});
            let mut bytes = Vec::new();
            for row in std::iter::once(&header).chain(&rows) {
                let line = format!("{row}\n");
                if id == FIRST {
                    bytes.extend(zstd::encode_all(line.as_bytes(), 1).unwrap());
                } else {
                    bytes.extend_from_slice(line.as_bytes());
                    if row["type"] == "user/message" {
                        bytes.extend_from_slice(b"corrupt row\n");
                    }
                }
            }
            let path = log(id);
            if id == FIRST {
                let mut tail =
                    zstd::encode_all(b"{\"type\":\"incomplete\"}\n".as_slice(), 1).unwrap();
                tail.truncate(tail.len() - 4);
                bytes.extend(tail);
                fs::write(path, bytes).unwrap();
            } else {
                bytes.extend_from_slice(b"{\"type\":\"torn row");
                fs::write(path.with_file_name("session.v4.jsonl"), bytes).unwrap();
            }
        }
        fs::write(log(BROKEN), b"bad compressed frame").unwrap();
        let set_archived = |ids: &[&str]| {
            fs::write(
                &workspace,
                json!({"global":{"archivedSessionIds":ids}}).to_string(),
            )
            .unwrap();
        };
        set_archived(&[SECOND]);
        let agent = Arc::new(InventoryAgent {
            id: "deepseek",
            auth: Mutex::new(None),
            listing: Mutex::new(Ok(SessionPage {
                sessions: [FIRST, SECOND, BROKEN]
                    .into_iter()
                    .map(|id| {
                        let mut entry = record(id);
                        entry.cwd = Some(project.clone());
                        entry
                    })
                    .collect(),
                ..SessionPage::default()
            })),
            initial_usage: None,
        });
        let registry = Registry::new([agent as Arc<dyn Agent>])
            .unwrap()
            .watch_history("deepseek", vec![dsh.clone()]);
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let core = Core::new(home, registry);
        core.refresh_history().await;
        let first = format!("deepseek:{FIRST}");
        let second = format!("deepseek:{SECOND}");
        let (snapshot, actor) = core.open(&first, None).await.unwrap();
        assert_eq!(snapshot.thread.title, "Native DSH title");
        assert_eq!(snapshot.thread.updated_at, 1005);
        assert!(snapshot.thread.resumable);
        assert_eq!(snapshot.items.len(), 5);
        assert_eq!(snapshot.items[1].id, "message:thought:assistant-1");
        assert_eq!(snapshot.items[2].id, "message:agent:assistant-1");
        assert!(matches!(
            snapshot.items[4].kind,
            arco_proto::ItemKind::Notice { .. }
        ));
        let (plain, _) = core.open(&second, None).await.unwrap();
        assert_eq!(plain.items[2].id, "message:agent:assistant-1");
        assert!(matches!(
            plain.items[4].kind,
            arco_proto::ItemKind::Notice { .. }
        ));
        let search = |query: &str| {
            core.search(SearchParams {
                interactive: None,
                titles_only: None,
                query: query.into(),
                limit: None,
                include_hidden: None,
                include_internal: None,
            })
            .unwrap()
            .hits
        };
        assert_eq!(search("searchable answer")[0].thread.id, first);
        assert!(search("hidden thought").is_empty());
        assert!(search("Private runtime snapshot").is_empty());
        assert!(core.store.get(&second).unwrap().unwrap().archived);
        assert!(
            core.store
                .get(&format!("deepseek:{BROKEN}"))
                .unwrap()
                .is_some()
        );

        let (broken, _) = core
            .open(&format!("deepseek:{BROKEN}"), None)
            .await
            .unwrap();
        assert!(matches!(
            broken.items[0].kind,
            arco_proto::ItemKind::Notice { .. }
        ));
        assert!(broken.thread.resumable);

        fs::write(&workspace, b"invalid JSON").unwrap();
        core.refresh_history().await;
        assert!(core.store.get(&second).unwrap().unwrap().archived);

        core.update_thread(arco_proto::rpc::ThreadUpdateParams {
            thread_id: first.clone(),
            title: Some("My title".into()),
            archived: Some(false),
            pinned: None,
        })
        .unwrap();
        set_archived(&[FIRST]);
        core.refresh_history().await;
        let thread = core.store.get(&first).unwrap().unwrap();
        assert!(thread.archived);
        let effective = core.overlay(thread);
        assert!(!effective.archived);
        assert_eq!(effective.title, "My title");
        assert!(!core.store.get(&second).unwrap().unwrap().archived);
        assert_eq!(search("searchable answer").len(), 2);

        actor
            .send(
                vec![ContentBlock::Text {
                    text: "Continue".into(),
                }],
                None,
                None,
            )
            .await
            .unwrap();
        assert!(actor.is_live());
        let updated =
            json!({"type":"session/title","time":1006,"data":{"title":"Refreshed DSH title"}});
        let header = json!({"type":"session","version":4,"id":FIRST,"cwd":project,"createdAt":999});
        let updated_rows = std::iter::once(&header)
            .chain(&rows)
            .chain(std::iter::once(&updated))
            .map(|row| format!("{row}\n"))
            .collect::<String>();
        fs::write(
            log(FIRST),
            zstd::encode_all(updated_rows.as_bytes(), 1).unwrap(),
        )
        .unwrap();
        core.refresh_history().await;
        assert_eq!(
            core.store.get(&first).unwrap().unwrap().title,
            "Native DSH title"
        );
        tokio::time::timeout(Duration::from_secs(2), async {
            while actor.snapshot(None).thread.status == ThreadStatus::Running {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        actor.detach(true).await.unwrap();
        core.refresh_history().await;
        assert_eq!(
            core.store.get(&first).unwrap().unwrap().title,
            "Refreshed DSH title"
        );

        fs::write(
            log(FIRST).with_file_name("session.v5.jsonl"),
            b"unsupported version",
        )
        .unwrap();
        core.refresh_history().await;
        assert_eq!(
            core.store.get(&first).unwrap().unwrap().title,
            "Refreshed DSH title"
        );
        assert_eq!(search("searchable answer").len(), 2);
    }

    #[tokio::test]
    async fn live_status_survives_stale_index_rows_and_history_publication() {
        let root = tempfile::tempdir().unwrap();
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let agent = Arc::new(InventoryAgent {
            id: "kiro",
            auth: Mutex::new(None),
            listing: Mutex::new(Ok(SessionPage::default())),
            initial_usage: None,
        });
        let core = Core::new(home, Registry::new([agent as Arc<dyn Agent>]).unwrap());
        let (live, _actor) = core
            .start(ThreadStartParams {
                agent_id: "kiro".into(),
                cwd: root.path().to_string_lossy().into_owned(),
                options: BTreeMap::new(),
                content: Vec::new(),
                client_message_id: None,
                recover_only: None,
            })
            .await
            .unwrap();
        let mut stale = summary("kiro", record("in-memory"));
        core.store.attached(&stale, &stale.title).unwrap();
        stale.title = "Indexed session".into();
        let changes = core
            .store
            .mark(&stale, None, "new history", &stale.title)
            .unwrap();
        let saved = core.store.get(&live.id).unwrap().unwrap();
        assert!(!saved.live);
        assert_eq!(saved.status, ThreadStatus::Idle);
        assert!(saved.updated_at < live.updated_at);

        let listed = core.threads(ThreadsListParams::default()).unwrap().threads;
        let indexed = core.indexed_thread(&live.id).unwrap().unwrap();
        let hits = core
            .search(SearchParams {
                interactive: None,
                titles_only: None,
                query: stale.title.clone(),
                limit: None,
                include_hidden: None,
                include_internal: None,
            })
            .unwrap()
            .hits;
        let mut events = core.events.subscribe();
        core.publish_history(changes);
        let event = events.try_recv().unwrap();
        let ServerEvent::ThreadsUpserted { threads } = &*event else {
            panic!("Expected an upsert, got {event:?}");
        };
        for thread in [&listed[0], &indexed, &hits[0].thread, &threads[0]] {
            assert_eq!(thread.id, live.id);
            assert_eq!(thread.title, stale.title);
            assert_eq!(thread.updated_at, live.updated_at);
            assert_eq!(thread.status, ThreadStatus::Running);
            assert!(thread.live);
        }
    }

    #[cfg(feature = "codex")]
    #[tokio::test]
    async fn codex_profiles_keep_identical_native_ids_in_their_own_history() {
        let root = tempfile::tempdir().unwrap();
        let profiles = [("codex", "first"), ("codex-0123456789abcdef", "second")];
        let agents = profiles.map(|(id, _)| {
            Arc::new(InventoryAgent {
                id,
                auth: Mutex::new(None),
                initial_usage: None,
                listing: Mutex::new(Err(internal("native history must not require a runtime"))),
            }) as Arc<dyn Agent>
        });
        let mut registry = Registry::new(agents).unwrap();
        for (id, text) in profiles {
            let native = root.path().join(text);
            fs::create_dir(&native).unwrap();
            let state = rusqlite::Connection::open(native.join("state_1.sqlite")).unwrap();
            state
                .execute_batch(
                    "CREATE TABLE threads(id, source);
                 INSERT INTO threads VALUES ('same', 'cli');",
                )
                .unwrap();
            let db = rusqlite::Connection::open(native.join("thread_history_1.sqlite")).unwrap();
            db.execute_batch(
                "CREATE TABLE thread_history_projection_state(thread_id, next_rollout_ordinal);
                 INSERT INTO thread_history_projection_state VALUES ('same', 1);
                 CREATE TABLE thread_items(thread_id, rollout_ordinal, item_json, turn_id,
                    started_at_ms, created_at_ms, completed_at_ms);",
            )
            .unwrap();
            let item = json!({"id":text, "type":"agentMessage", "text":text});
            db.execute(
                "INSERT INTO thread_items VALUES ('same', 0, ?1, 'turn', NULL, 10, NULL)",
                [item.to_string()],
            )
            .unwrap();
            registry = registry.watch_history(id, vec![native]);
        }
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let core = Core::new(home, registry);
        core.refresh_history().await;
        for (id, text) in profiles {
            let thread = core.store.get(&format!("{id}:same")).unwrap().unwrap();
            assert_eq!(thread.agent_id, id);
            let (owner, cached) = core.codex_location(&thread).await.unwrap().unwrap();
            assert_eq!(owner, root.path().join(text));
            assert_eq!(cached, Some(Vec::new()));
            let page = core
                .read_history_page(&thread, u64::MAX, 1, false)
                .await
                .unwrap();
            assert_eq!(page.items[0].id, text);
            let hits = core.find_history_projection(&thread, text).await.unwrap();
            assert_eq!(hits.matches.len(), 1);
            let agent = core.registry().get(id).unwrap();
            let local = core
                .read_for_index(&agent, &thread, false)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(local.items[0].id, text);
        }
    }

    #[cfg(feature = "codex")]
    #[tokio::test]
    async fn indexed_codex_history_opens_a_page_and_keeps_its_cursor_until_materialization() {
        use arco_proto::rpc::{ThreadFindParams, ThreadItemsParams};

        let root = tempfile::tempdir().unwrap();
        let native = root.path().join("codex");
        std::fs::create_dir(&native).unwrap();
        let projection =
            rusqlite::Connection::open(native.join("thread_history_1.sqlite")).unwrap();
        projection
            .execute_batch(
                "CREATE TABLE thread_items (
                thread_id TEXT, rollout_ordinal INTEGER, item_json TEXT, turn_id TEXT,
                started_at_ms INTEGER, created_at_ms INTEGER, completed_at_ms INTEGER,
                PRIMARY KEY (thread_id, rollout_ordinal)
            )",
            )
            .unwrap();
        for ordinal in [9, 19, 29, 39] {
            let item = serde_json::json!({"id": format!("item-{ordinal}"), "type": "agentMessage", "text": format!("Answer {ordinal}")});
            projection
                .execute(
                    "INSERT INTO thread_items VALUES ('local', ?1, ?2, 'turn', NULL, 10, NULL)",
                    (ordinal, item.to_string()),
                )
                .unwrap();
        }
        drop(projection);
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let agent = Arc::new(InventoryAgent {
            id: "codex",
            auth: Mutex::new(None),
            initial_usage: None,
            listing: Mutex::new(Ok(SessionPage::default())),
        });
        let registry = Registry::new([agent as Arc<dyn Agent>])
            .unwrap()
            .watch_history("codex", vec![native]);
        let core = Core::new(home, registry);
        let summary = crate::service::summary("codex", record("local"));
        core.store
            .mark(&summary, None, "indexed:source", "Local")
            .unwrap();
        let usage = ThreadUsage {
            last_turn: Some(arco_proto::TokenUsage {
                context_used: Some(120),
                ..Default::default()
            }),
            ..Default::default()
        };
        core.store
            .remember_history_usage(&summary.id, usage.clone())
            .unwrap();

        let opened = core.open_thread(&summary.id, Some(2)).await.unwrap();
        assert_eq!(opened.usage, usage);
        assert_eq!(
            opened
                .items
                .iter()
                .map(|item| item.ordinal)
                .collect::<Vec<_>>(),
            [30, 40]
        );
        assert!(opened.has_more);
        let older = core
            .thread_page(ThreadItemsParams {
                thread_id: summary.id.clone(),
                before: opened.items[0].ordinal,
                limit: Some(2),
                defer_terminal_output: None,
                snapshot_seq: Some(opened.seq),
            })
            .await
            .unwrap();
        assert_eq!(
            older
                .items
                .iter()
                .map(|item| item.ordinal)
                .collect::<Vec<_>>(),
            [10, 20]
        );
        assert!(!older.has_more);
        let found = core
            .find_in_thread(ThreadFindParams {
                thread_id: summary.id.clone(),
                query: "answer 19".into(),
            })
            .await
            .unwrap();
        assert_eq!(found.matches[0].ordinal, 20);

        let actor = core.thread(&summary.id).await.unwrap();
        let snapshot = actor.snapshot(None);
        assert_eq!(snapshot.items.len(), 4);
        assert!(snapshot.seq > opened.seq + 1);
        let stale = core
            .thread_page(ThreadItemsParams {
                thread_id: summary.id,
                before: opened.items[0].ordinal,
                limit: Some(2),
                defer_terminal_output: None,
                snapshot_seq: Some(opened.seq),
            })
            .await
            .unwrap_err();
        assert_eq!(stale.code, ErrorCode::HistoryChanged);
    }

    #[cfg(feature = "codex")]
    #[tokio::test]
    async fn authoritative_codex_sync_prunes_legacy_catalog_stubs() {
        let root = tempfile::tempdir().unwrap();
        let native = root.path().join("codex");
        std::fs::create_dir(&native).unwrap();
        let state = rusqlite::Connection::open(native.join("state_1.sqlite")).unwrap();
        state
            .execute_batch(
                "CREATE TABLE threads(id, source); INSERT INTO threads VALUES ('local','cli');",
            )
            .unwrap();
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let agent = Arc::new(InventoryAgent {
            id: "codex",
            auth: Mutex::new(None),
            initial_usage: None,
            listing: Mutex::new(Err(AgentError::new(
                ErrorCode::AgentUnavailable,
                "list failed",
            ))),
        });
        let registry = Registry::new([agent as Arc<dyn Agent>])
            .unwrap()
            .watch_history("codex", vec![native]);
        let core = Core::new(home, registry);

        for (id, source, origin) in [
            (
                "cloud",
                ThreadSource::Cloud,
                "Codex desktop catalog (cloud)",
            ),
            (
                "remote",
                ThreadSource::Desktop,
                "Codex desktop catalog (remote)",
            ),
        ] {
            let mut stale = record(id);
            stale.source = source;
            stale.origin = Some(origin.into());
            stale.resumable = false;
            let thread = crate::service::summary("codex", stale);
            core.store.mark(&thread, None, "legacy", id).unwrap();
        }
        assert_eq!(core.store.marks("codex").unwrap().len(), 2);
        core.refresh_history().await;
        let marks = core.store.marks("codex").unwrap();
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].0, "codex:local");
    }

    #[tokio::test]
    async fn prunes_only_after_complete_inventory_and_keeps_sessions_in_memory() {
        for id in ["kiro", "antigravity"] {
            let root = tempfile::tempdir().unwrap();
            let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
            let agent = Arc::new(InventoryAgent {
                id,
                auth: Mutex::new(None),
                initial_usage: None,
                listing: Mutex::new(Ok(SessionPage {
                    sessions: ["deleted", "in-memory", "remaining"].map(record).to_vec(),
                    ..Default::default()
                })),
            });
            let mut registry = Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap();
            if id == "antigravity" {
                registry = registry.watch_history(id, vec![root.path().join("antigravity")]);
            }
            let core = Core::new(home, registry);
            core.refresh_history().await;
            let deleted = format!("{id}:deleted");
            let in_memory = format!("{id}:in-memory");
            let (live, _actor) = core
                .start(ThreadStartParams {
                    agent_id: id.into(),
                    cwd: root.path().to_string_lossy().into_owned(),
                    options: BTreeMap::new(),
                    content: Vec::new(),
                    client_message_id: None,
                    recover_only: None,
                })
                .await
                .unwrap();
            assert_eq!(live.id, in_memory);
            assert!(live.live);

            *agent.listing.lock().unwrap() =
                Err(AgentError::new(ErrorCode::AgentUnavailable, "list failed"));
            core.refresh_history().await;
            assert!(core.store.get(&deleted).unwrap().is_some());

            *agent.listing.lock().unwrap() = Ok(SessionPage {
                incomplete: true,
                ..Default::default()
            });
            core.refresh_history().await;
            assert!(core.store.get(&deleted).unwrap().is_some());

            *agent.listing.lock().unwrap() = Ok(SessionPage {
                sessions: vec![record("remaining")],
                ..Default::default()
            });
            let mut events = core.events.subscribe();
            core.refresh_history().await;
            assert!(core.store.get(&deleted).unwrap().is_none());
            assert!(core.store.get(&in_memory).unwrap().is_some());
            assert!(
                core.store
                    .get(&format!("{id}:remaining"))
                    .unwrap()
                    .is_some()
            );
            assert!(std::iter::from_fn(|| events.try_recv().ok()).any(|event| {
                matches!(&*event, ServerEvent::ThreadsRemoved { thread_ids } if thread_ids == std::slice::from_ref(&deleted))
            }));
        }
    }

    #[tokio::test]
    async fn requested_release_keeps_other_sessions_and_active_calls() {
        let agent = Arc::new(InventoryAgent {
            id: "devin",
            auth: Mutex::new(Some(AuthState::Ok)),
            initial_usage: None,
            listing: Mutex::new(Ok(SessionPage::default())),
        });
        let registry = Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap();
        let active_call = registry.enter("devin", true).await.unwrap();
        registry.request_release("devin");
        registry.release_requested("devin", || false).await;
        assert_eq!(agent.process_auth(), Some(AuthState::Ok));
        drop(active_call);
        registry.release_requested("devin", || true).await;
        assert_eq!(agent.process_auth(), Some(AuthState::Ok));
        registry.release_idle(|_| false, None).await;
        assert_eq!(agent.process_auth(), None);
    }

    #[tokio::test]
    async fn idle_release_preserves_vendor_sign_in_until_auth_error() {
        let root = tempfile::tempdir().unwrap();
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let agent = Arc::new(InventoryAgent {
            id: "devin",
            auth: Mutex::new(Some(AuthState::Ok)),
            initial_usage: None,
            listing: Mutex::new(Ok(SessionPage::default())),
        });
        let registry = Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap();
        let core = Core::new(home, registry);
        assert_eq!(core.agents(false).await[0].auth.state, AuthState::Ok);
        core.registry()
            .release_idle(|_| false, Some(Duration::ZERO))
            .await;
        assert_eq!(agent.process_auth(), None);
        assert_eq!(core.agents(false).await[0].auth.state, AuthState::Ok);
        let error = AgentError::new(ErrorCode::AuthRequired, "sign-in needed");
        assert!(core.auth_result::<()>("devin", Err(error)).await.is_err());
        assert_eq!(core.agents(false).await[0].auth.state, AuthState::Required);
    }

    #[tokio::test]
    async fn session_usage_persists_and_broadcasts_agent_rate_limits() {
        use arco_proto::rpc::ServerEvent;

        let root = tempfile::tempdir().unwrap();
        let app_dir = root.path().join(".arco");
        let home = Home::open(app_dir.clone(), root.path().into()).unwrap();
        let limits = vec![RateLimit {
            label: "five_hour".into(),
            used_percent: 42.0,
            resets_at: Some(1_795_392_000_000),
            detail: None,
        }];
        let agent = Arc::new(InventoryAgent {
            id: "claude",
            auth: Mutex::new(None),
            listing: Mutex::new(Ok(SessionPage::default())),
            initial_usage: Some(ThreadUsage {
                rate_limits: limits.clone(),
                ..Default::default()
            }),
        });
        let core = Core::new(
            home,
            Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap(),
        );
        assert!(
            core.agent_info("claude")
                .await
                .unwrap()
                .rate_limits
                .is_empty()
        );

        let mut events = core.events.subscribe();
        let (_, _thread) = core
            .start(ThreadStartParams {
                agent_id: "claude".into(),
                cwd: root.path().to_string_lossy().into_owned(),
                options: BTreeMap::new(),
                content: Vec::new(),
                client_message_id: None,
                recover_only: None,
            })
            .await
            .unwrap();
        let updated = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let ServerEvent::AgentChanged { agent } = &*events.recv().await.unwrap() {
                    break agent.clone();
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(updated.id, "claude");
        assert_eq!(updated.rate_limits, limits);
        assert!(updated.rate_limits_updated_at.is_some_and(|ts| ts > 0));
        assert_eq!(core.agent_info("claude").await.unwrap(), updated);
        assert!(matches!(
            &*events.try_recv().unwrap(),
            ServerEvent::AgentsUpdated { agents } if agents == std::slice::from_ref(&updated)
        ));
        core.shutdown().await;
        drop(core);

        let home = Home::open(app_dir, root.path().into()).unwrap();
        let reloaded = Core::new(home, Registry::new([agent as Arc<dyn Agent>]).unwrap());
        assert_eq!(reloaded.agent_info("claude").await.unwrap(), updated);
    }

    #[tokio::test]
    async fn external_rate_limits_feed_overrides_reloads_and_falls_back() {
        let root = tempfile::tempdir().unwrap();
        let app_dir = root.path().join(".arco");
        let home = Home::open(app_dir.clone(), root.path().into()).unwrap();
        let codex = Arc::new(InventoryAgent {
            id: "codex",
            auth: Mutex::new(None),
            listing: Mutex::new(Ok(SessionPage::default())),
            initial_usage: None,
        });
        let core = Core::new(home, Registry::new([codex as Arc<dyn Agent>]).unwrap());
        core.record_agent_rate_limits(
            "codex",
            vec![RateLimit {
                label: "codex (5h)".into(),
                used_percent: 40.0,
                resets_at: None,
                detail: None,
            }],
        );
        let initial = core.agents(false).await;
        assert_eq!(initial[0].rate_limits[0].used_percent, 40.0);
        assert!(!initial[0].rate_limits_external);

        let feed_path = app_dir.join("rate-limits.json");
        std::fs::write(
            &feed_path,
            serde_json::json!({
                "version": 1,
                "updatedAt": 1_796_250_000_000i64,
                "agents": {
                    "codex": {
                        "source": "Magpie · 2 accounts",
                        "override": true,
                        "limits": [
                            {
                                "label": "5h",
                                "usedPercent": 8.5,
                                "resetsAt": 1_796_255_000_000i64,
                                "detail": "Plus 1: 94% · Plus 2: 89%"
                            }
                        ]
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        let mut events = core.events.subscribe();
        core.reload_external_rate_limits(crate::rate_limits::load(&app_dir).unwrap());
        let broadcasted = match &*events.try_recv().unwrap() {
            arco_proto::rpc::ServerEvent::AgentsUpdated { agents } => agents[0].clone(),
            other => panic!("unexpected event: {other:?}"),
        };
        assert!(broadcasted.rate_limits_external);
        assert_eq!(
            broadcasted.rate_limits_source.as_deref(),
            Some("Magpie · 2 accounts")
        );
        assert_eq!(broadcasted.rate_limits[0].used_percent, 8.5);
        assert_eq!(
            broadcasted.rate_limits[0].detail.as_deref(),
            Some("Plus 1: 94% · Plus 2: 89%")
        );

        // Native updates keep persisting in state.json without clobbering the active override.
        core.record_agent_rate_limits(
            "codex",
            vec![RateLimit {
                label: "codex (5h)".into(),
                used_percent: 75.0,
                resets_at: None,
                detail: None,
            }],
        );
        let during_override = core.agents(false).await;
        assert_eq!(during_override[0].rate_limits[0].used_percent, 8.5);

        // Removing the external feed restores the persisted native snapshot cleanly.
        std::fs::remove_file(&feed_path).unwrap();
        core.reload_external_rate_limits(crate::rate_limits::load(&app_dir).unwrap());
        let after_remove = core.agents(false).await;
        assert!(!after_remove[0].rate_limits_external);
        assert_eq!(after_remove[0].rate_limits_source, None);
        assert_eq!(after_remove[0].rate_limits[0].used_percent, 75.0);
    }

    #[tokio::test]
    async fn empty_rate_limit_probe_keeps_the_persisted_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let app_dir = root.path().join(".arco");
        let home = Home::open(app_dir.clone(), root.path().into()).unwrap();
        let agent = Arc::new(InventoryAgent {
            id: "codex",
            auth: Mutex::new(None),
            listing: Mutex::new(Ok(SessionPage::default())),
            initial_usage: None,
        });
        let core = Core::new(
            home,
            Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap(),
        );
        core.record_agent_rate_limits(
            "codex",
            vec![RateLimit {
                label: "codex (5h)".into(),
                used_percent: 25.0,
                resets_at: None,
                detail: None,
            }],
        );
        let mut events = core.events.subscribe();
        let before_refresh = core.agent_info("codex").await.unwrap();
        assert_eq!(before_refresh.rate_limits[0].used_percent, 25.0);
        assert!(matches!(
            &*events.try_recv().unwrap(),
            arco_proto::rpc::ServerEvent::AgentChanged { agent } if agent == &before_refresh
        ));
        let state_path = app_dir.join("state.json");
        let before = std::fs::read(&state_path).unwrap();
        assert!(agent.info().await.rate_limits.is_empty());
        assert_eq!(core.agents(true).await, [before_refresh]);
        assert_eq!(std::fs::read(state_path).unwrap(), before);
    }

    #[tokio::test]
    async fn old_state_options_are_normalized_in_agent_options_and_thread_open() {
        let root = tempfile::tempdir().unwrap();
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let agent = Arc::new(InventoryAgent {
            id: "kiro",
            auth: Mutex::new(None),
            initial_usage: None,
            listing: Mutex::new(Ok(SessionPage {
                sessions: vec![record("cached")],
                ..Default::default()
            })),
        });
        let registry = Registry::new([agent as Arc<dyn Agent>]).unwrap();
        let core = Core::new(home, registry);
        core.agents(false).await;
        let version = core.detected_options_version("kiro");
        // An agent that reads its options without a session only reuses this directory's entry.
        let scratch = crate::files::normalize(&core.home.scratch_root().unwrap());
        let key = json!(["kiro", version, scratch, {}]).to_string();
        let cached = serde_json::from_value(json!({
            "options": [{
                "id": "mode", "name": "Mode", "category": "mode", "currentValue": "spec",
                "choices": [{"name": "Autonomous", "value": "autonomous"}]
            }],
            "commands": [],
            "needsSession": false
        }))
        .unwrap();
        core.home
            .change_state(|state| state.options.insert(key, cached))
            .unwrap();
        let options = core
            .agent_options(AgentOptionsParams {
                agent_id: "kiro".into(),
                cwd: None,
                selected: None,
                prepare: None,
            })
            .await
            .unwrap();
        assert!(options.options[0].choices[0].danger);
        core.refresh_history().await;
        let open = core.open_thread("kiro:cached", None).await.unwrap();
        assert!(open.options[0].choices[0].danger);
    }

    #[tokio::test]
    async fn idle_threads_only_reuse_current_version_and_model_matched_options() {
        let root = tempfile::tempdir().unwrap();
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let agent = Arc::new(InventoryAgent {
            id: "kiro",
            auth: Mutex::new(None),
            initial_usage: None,
            listing: Mutex::new(Ok(SessionPage {
                sessions: vec![record("idle")],
                ..Default::default()
            })),
        });
        let registry = Registry::new([agent as Arc<dyn Agent>]).unwrap();
        let core = Core::new(home, registry);
        core.agents(false).await;
        core.refresh_history().await;
        let version = core.detected_options_version("kiro");
        assert!(version.is_some());
        let model = |current: &str| {
            json!({
                "id": "model", "name": "Model", "category": "model", "currentValue": current,
                "choices": [{"name": "Auto", "value": "auto"}, {"name": "Opus", "value": "opus"}]
            })
        };
        let effort = json!({
            "id": "effortLevel", "name": "Effort", "category": "thought_level",
            "currentValue": "medium", "choices": [{"name": "Medium", "value": "medium"}]
        });
        let entry = |options: serde_json::Value| {
            serde_json::from_value::<arco_proto::rpc::AgentOptionsResult>(
                json!({"options": options, "commands": [], "needsSession": false}),
            )
            .unwrap()
        };
        let ids = |core: &Arc<Core>| {
            let core = core.clone();
            async move {
                let open = core.open_thread("kiro:idle", None).await.unwrap();
                open.options
                    .iter()
                    .map(|option| format!("{}={}", option.id, option.current_value))
                    .collect::<Vec<_>>()
            }
        };
        core.home
            .change_state(|state| {
                state.options.insert(
                    json!(["kiro", version, null, {}]).to_string(),
                    entry(json!([model("auto")])),
                );
                state.options.insert(
                    json!(["kiro", version, "/elsewhere", {"model": "opus"}]).to_string(),
                    entry(json!([model("opus"), effort])),
                );
                state
                    .threads
                    .entry("kiro:idle".into())
                    .or_default()
                    .options
                    .insert("model".into(), "opus".into());
            })
            .unwrap();
        assert_eq!(ids(&core).await, ["model=opus", "effortLevel=medium"]);

        core.home
            .change_state(|state| {
                state.options.clear();
                state.options.insert(
                    json!(["kiro", "an older build", null, {}]).to_string(),
                    entry(json!([model("auto")])),
                );
            })
            .unwrap();
        assert!(ids(&core).await.is_empty());

        // A current catalog for another model cannot certify this model's dependent choices.
        core.home
            .change_state(|state| {
                state.options.clear();
                state.options.insert(
                    json!(["kiro", version, null, {}]).to_string(),
                    entry(json!([model("auto"), effort])),
                );
            })
            .unwrap();
        assert!(ids(&core).await.is_empty());

        let own: Vec<arco_proto::ConfigOption> =
            serde_json::from_value(json!([model("opus"), effort])).unwrap();
        core.store
            .set_thread_options("kiro:idle", version.clone(), &own)
            .unwrap();
        assert_eq!(ids(&core).await, ["model=opus", "effortLevel=medium"]);

        // The session's own report is shown as reported, even where a saved choice differs.
        core.home
            .change_state(|state| {
                let overlay = state.threads.entry("kiro:idle".into()).or_default();
                overlay.options.insert("effortLevel".into(), "high".into());
            })
            .unwrap();
        assert_eq!(ids(&core).await, ["model=opus", "effortLevel=medium"]);

        core.store
            .set_thread_options("kiro:idle", Some("an older build".into()), &own)
            .unwrap();
        assert!(ids(&core).await.is_empty());
        core.store
            .set_thread_options("kiro:idle", None, &own)
            .unwrap();
        assert!(ids(&core).await.is_empty());
        assert_eq!(
            core.home
                .read_state(|state| state.threads["kiro:idle"].options["effortLevel"].clone()),
            "high"
        );

        // An agent that reports no options keeps showing none.
        core.store
            .set_thread_options("kiro:idle", version.clone(), &[])
            .unwrap();
        assert!(ids(&core).await.is_empty());

        // Remembered options outlive a restart, and go away with the thread.
        drop(core);
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let index = crate::storage::Index::open(home.root()).unwrap();
        let stored = index.thread_options("kiro:idle").unwrap().unwrap();
        assert_eq!(stored.version, version);
        assert!(stored.options.is_empty());
        index.remove(vec!["kiro:idle".into()]).unwrap();
        assert!(index.thread_options("kiro:idle").unwrap().is_none());
    }

    fn input() -> WatchInput {
        WatchInput {
            disk_store: false,
            installed: true,
            fully_watched: true,
            requested: false,
            explicit: false,
            runtime_running: false,
            visible: false,
            returned_at: None,
            has_open: false,
        }
    }

    #[test]
    fn missing_binaries_are_never_asked_but_their_files_are_read() {
        let start = Instant::now();
        let state = WatchState::default();
        let missing = WatchInput {
            installed: false,
            explicit: true,
            requested: true,
            visible: true,
            runtime_running: true,
            ..input()
        };
        assert_eq!(state.step(&missing, start), Step::Idle);
        let on_disk = WatchInput {
            disk_store: true,
            ..missing
        };
        assert_eq!(state.step(&on_disk, start), Step::Scan { protocol: false });
    }

    #[test]
    fn protocol_polls_wait_for_someone_looking() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut state = WatchState::default();
        for disk_store in [false, true] {
            for runtime_running in [false, true] {
                let hidden = WatchInput {
                    disk_store,
                    runtime_running,
                    requested: true,
                    ..input()
                };
                assert!(
                    !state.protocol_due(&hidden, start),
                    "starting up hidden asks nobody"
                );
                let looking = WatchInput {
                    visible: true,
                    ..hidden
                };
                assert_eq!(
                    state.protocol_due(&looking, start),
                    !disk_store || runtime_running,
                    "first look, unless the disk can answer"
                );
            }
        }
        state.last_protocol = Some(start);
        state.last_scan = Some(start);
        for disk_store in [false, true] {
            for runtime_running in [false, true] {
                let hidden = WatchInput {
                    disk_store,
                    runtime_running,
                    has_open: true,
                    returned_at: Some(at(1)),
                    ..input()
                };
                assert!(!hidden.visible);
                assert!(!state.protocol_due(&hidden, at(24 * 3600)));
            }
        }
        let visible = WatchInput {
            visible: true,
            ..input()
        };
        assert!(!state.protocol_due(&visible, at(599)));
        assert!(state.protocol_due(&visible, at(600)), "slow revisit");
        let disk = WatchInput {
            disk_store: true,
            ..visible
        };
        assert!(
            !state.protocol_due(&disk, at(24 * 3600)),
            "disk stores list from disk"
        );
        let running = WatchInput {
            runtime_running: true,
            ..disk
        };
        assert!(!state.protocol_due(&running, at(59)));
        assert!(
            state.protocol_due(&running, at(60)),
            "a running agent is cheap to ask"
        );

        state.session_change = Some(at(10));
        assert!(!state.protocol_due(&visible, at(59)));
        assert!(
            state.protocol_due(&visible, at(60)),
            "its session folder changed"
        );
        state.session_change = Some(start - Duration::from_secs(1));
        assert!(
            !state.protocol_due(&visible, at(60)),
            "a change it already saw"
        );
        state.session_change = None;

        let open = WatchInput {
            has_open: true,
            ..visible
        };
        assert!(
            state.protocol_due(&open, at(60)),
            "an open thread stays fresh"
        );
        let returned = WatchInput {
            returned_at: Some(at(30)),
            ..visible
        };
        assert!(!state.protocol_due(&returned, at(119)));
        assert!(state.protocol_due(&returned, at(120)), "someone came back");
        let earlier = WatchInput {
            returned_at: Some(start - Duration::from_secs(1)),
            ..visible
        };
        assert!(!state.protocol_due(&earlier, at(120)));

        let explicit = WatchInput {
            explicit: true,
            ..input()
        };
        state.retry_at = Some(at(3600));
        assert!(state.protocol_due(&explicit, at(1)), "the user asked");
        assert!(!state.protocol_due(&visible, at(3599)), "backing off");
        assert!(state.protocol_due(&visible, at(3600)));
    }

    #[test]
    fn scans_follow_changes_and_fall_back_slowly() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut state = WatchState {
            last_protocol: Some(start),
            last_scan: Some(start),
            ..WatchState::default()
        };
        let protocol_only = input();
        assert_eq!(state.step(&protocol_only, at(3600)), Step::Idle);
        let changed = WatchInput {
            requested: true,
            visible: true,
            ..input()
        };
        assert_eq!(state.step(&changed, at(1)), Step::Idle);
        let watched = WatchInput {
            disk_store: true,
            ..input()
        };
        assert_eq!(state.step(&watched, at(59)), Step::Idle);
        assert_eq!(state.step(&watched, at(60)), Step::Scan { protocol: false });

        // Nobody looks: changes wait for the fallback scan instead of re-reading on every write.
        let written = WatchInput {
            requested: true,
            ..watched
        };
        assert_eq!(state.step(&written, at(5)), Step::Idle);
        assert_eq!(state.step(&written, at(60)), Step::Scan { protocol: false });
        let seen = WatchInput {
            visible: true,
            ..written
        };
        assert_eq!(state.step(&seen, at(5)), Step::Scan { protocol: false });
        let refreshed = WatchInput {
            explicit: true,
            ..written
        };
        assert_eq!(state.step(&refreshed, at(5)), Step::Scan { protocol: true });
        let first = WatchState::default();
        assert_eq!(
            first.step(
                &WatchInput {
                    requested: true,
                    ..protocol_only
                },
                at(0)
            ),
            Step::Scan { protocol: false },
            "the first scan reads what it can without asking"
        );
        let unwatched = WatchInput {
            fully_watched: false,
            ..watched
        };
        assert_eq!(state.step(&unwatched, at(5)), Step::Idle);
        assert_eq!(
            state.step(
                &WatchInput {
                    visible: true,
                    ..unwatched
                },
                at(5)
            ),
            Step::Scan { protocol: false }
        );
        state
            .queue
            .push((summary("kiro", record("queued")), "mark".into()));
        assert_eq!(
            state.step(&protocol_only, at(1)),
            Step::Drain { protocol: false }
        );
        state.queue_protocol = true;
        let looking = WatchInput {
            visible: true,
            ..input()
        };
        assert_eq!(state.step(&looking, at(1)), Step::Drain { protocol: true });
        assert_eq!(
            state.step(&protocol_only, at(1)),
            Step::Idle,
            "protocol-only work pauses while hidden"
        );
        state.queue_explicit = true;
        assert_eq!(
            state.step(&protocol_only, at(1)),
            Step::Drain { protocol: true }
        );
        state.queue_explicit = false;
        state.queue_protocol = false;
        assert_eq!(state.step(&seen, at(1)), Step::Drain { protocol: false });

        // Files changed that only the agent itself can list.
        let disk_changed = WatchInput {
            requested: true,
            visible: true,
            ..watched
        };
        state.queue.clear();
        assert_eq!(
            state.step(&disk_changed, at(1)),
            Step::Scan { protocol: false },
            "read from disk until the files turn out not to list everything"
        );
        state.offline = Some(false);
        assert_eq!(
            state.step(&disk_changed, at(1)),
            Step::Scan { protocol: true }
        );
        assert_eq!(
            state.step(
                &WatchInput {
                    visible: false,
                    ..disk_changed
                },
                at(1)
            ),
            Step::Idle,
            "nobody looks"
        );
        state.offline = Some(true);
        assert_eq!(
            state.step(&disk_changed, at(1)),
            Step::Scan { protocol: false }
        );
    }

    #[test]
    fn failures_back_off_and_log_once() {
        let now = Instant::now();
        let mut state = WatchState::default();
        assert!(state.failed_with(true, "ACP binary not found", now));
        assert_eq!(state.retry_at, Some(now + RETRY_FIRST));
        assert!(!state.failed_with(true, "ACP binary not found", now));
        assert_eq!(state.retry_at, Some(now + RETRY_FIRST * 2));
        for _ in 0..10 {
            state.failed_with(true, "ACP binary not found", now);
        }
        assert_eq!(state.retry_at, Some(now + RETRY_MAX));
        assert!(
            state.failed_with(true, "signed out", now),
            "a different error is new"
        );
        state.succeeded(true);
        assert_eq!(state.retry_at, None);
        assert!(
            state.failed_with(true, "signed out", now),
            "logged again after recovering"
        );
        assert_eq!(state.retry_at, Some(now + RETRY_FIRST));
        assert!(state.failed_with(false, "inventory", now));
        assert_eq!(
            state.retry_at,
            Some(now + RETRY_FIRST),
            "disk errors do not delay asking"
        );
    }

    struct CountingAgent {
        id: &'static str,
        listing: Mutex<Vec<SessionRecord>>,
        listed: std::sync::atomic::AtomicUsize,
        reads: std::sync::atomic::AtomicUsize,
        read_error: std::sync::atomic::AtomicBool,
    }

    impl CountingAgent {
        fn new(id: &'static str, records: Vec<SessionRecord>) -> Arc<Self> {
            Arc::new(Self {
                id,
                listing: Mutex::new(records),
                listed: Default::default(),
                reads: Default::default(),
                read_error: Default::default(),
            })
        }

        fn listed(&self) -> usize {
            self.listed.load(Ordering::SeqCst)
        }

        fn reads(&self) -> usize {
            self.reads.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl Agent for CountingAgent {
        fn id(&self) -> &str {
            self.id
        }

        async fn info(&self) -> AgentInfo {
            let mut info = crate::registry::disabled_info(self.id);
            info.installed = true;
            info
        }

        async fn authenticate(&self, _: &str) -> Result<AuthenticateResult> {
            unreachable!()
        }

        async fn options(
            &self,
            _: Option<&Path>,
            _: &BTreeMap<String, String>,
        ) -> Result<AgentOptions> {
            unreachable!()
        }

        async fn list(&self, _: Option<String>) -> Result<SessionPage> {
            self.listed.fetch_add(1, Ordering::SeqCst);
            Ok(SessionPage {
                sessions: self.listing.lock().unwrap().clone(),
                ..SessionPage::default()
            })
        }

        async fn list_without_runtime(&self) -> Result<Option<SessionPage>> {
            Ok((self.id == "antigravity").then(|| SessionPage {
                sessions: self.listing.lock().unwrap().clone(),
                ..SessionPage::default()
            }))
        }

        async fn read(&self, _: &str, _: Option<&Path>) -> Result<Transcript> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            if self.read_error.load(Ordering::SeqCst) {
                return Err(internal("Controlled history read failure"));
            }
            Ok(Transcript::default())
        }

        async fn start(&self, _: StartRequest, _: EventSink) -> Result<Arc<dyn Session>> {
            unreachable!()
        }

        async fn attach(
            &self,
            _: &str,
            _: Option<&Path>,
            _: EventSink,
        ) -> Result<Arc<dyn Session>> {
            unreachable!()
        }

        async fn shutdown(&self) {}
    }

    #[cfg(feature = "antigravity-store")]
    #[tokio::test(start_paused = true)]
    async fn idle_history_work_stops_when_nothing_changes() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("antigravity-cli");
        fs::create_dir_all(store.join("conversations")).unwrap();
        fs::write(store.join("conversations/conversation.db"), b"db").unwrap();
        let disk = CountingAgent::new("antigravity", vec![record("conversation")]);
        let protocol = CountingAgent::new("kiro", vec![record("session")]);
        let registry = Registry::new([
            disk.clone() as Arc<dyn Agent>,
            protocol.clone() as Arc<dyn Agent>,
        ])
        .unwrap()
        .watch_history("antigravity", vec![store]);
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let core = Core::new(home, registry);
        tokio::spawn(core.clone().history_worker());

        time::sleep(Duration::from_secs(2 * 3600)).await;
        assert_eq!(disk.listed(), 0, "read from disk");
        assert_eq!(protocol.listed(), 0, "nobody looks, so nobody is asked");
        assert!(
            core.store
                .get("antigravity:conversation")
                .unwrap()
                .is_some()
        );
        assert_eq!(
            disk.reads() + protocol.reads(),
            0,
            "nothing started to read"
        );

        let window = core.presence_join();
        core.set_presence(window.id(), true);
        time::sleep(Duration::from_secs(10)).await;
        assert_eq!(protocol.listed(), 1, "asked once a window is on screen");
        assert_eq!(protocol.reads(), 1);
        time::sleep(Duration::from_secs(9 * 60)).await;
        assert_eq!(protocol.listed(), 1);
        time::sleep(Duration::from_secs(60)).await;
        assert_eq!(protocol.listed(), 2, "slow revisit while visible");
        assert_eq!(disk.listed(), 0, "a disk store never needs the agent");

        core.set_presence(window.id(), false);
        time::sleep(Duration::from_secs(3600)).await;
        assert_eq!(protocol.listed(), 2);
        assert_eq!(disk.reads() + protocol.reads(), 1, "nothing indexed twice");

        core.request_history_refresh();
        time::sleep(Duration::from_secs(10)).await;
        assert_eq!(disk.listed(), 1, "an explicit refresh asks every agent");
        assert_eq!(protocol.listed(), 3);
    }

    #[tokio::test]
    async fn cold_scan_marks_threads_in_batches_and_indexes_every_one() {
        let root = tempfile::tempdir().unwrap();
        let records = (0..100).map(|index| record(&format!("cold-{index:03}")));
        let agent = CountingAgent::new("kiro", records.collect());
        let erased: Arc<dyn Agent> = agent.clone();
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let core = Core::new(home, Registry::new([erased.clone()]).unwrap());
        let registry = core.registry();
        let mut events = core.events.subscribe();
        let mut synced = core
            .scan(&registry, &erased, true, true, &HashMap::new())
            .await
            .unwrap();
        let mut published = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let ServerEvent::ThreadsUpserted { threads } = &*event {
                published.push(
                    threads
                        .iter()
                        .map(|thread| thread.id.clone())
                        .collect::<Vec<_>>(),
                );
            }
        }
        assert_eq!(
            published[0].len(),
            FIRST_MARK_BATCH,
            "the first batch fills the sidebar"
        );
        let published: HashSet<_> = published.into_iter().flatten().collect();
        let expected: HashSet<_> = (0..100)
            .map(|index| format!("kiro:cold-{index:03}"))
            .collect();
        assert_eq!(published, expected);
        assert_eq!(synced.queue.len(), 100);
        let marks = core.store.marks("kiro").unwrap();
        assert_eq!(marks.len(), 100);
        assert!(
            marks
                .iter()
                .all(|(_, mark, indexed)| mark.is_some() && indexed.is_none())
        );

        core.drain(&registry, &erased, &mut synced, None)
            .await
            .unwrap();
        assert_eq!((synced.indexed, synced.scanned), (100, 100));
        assert_eq!(agent.reads(), 100);
        assert!(synced.queue.is_empty());
        assert!(
            core.store
                .marks("kiro")
                .unwrap()
                .iter()
                .all(|(_, mark, indexed)| mark.is_some() && indexed == mark)
        );
        let again = core
            .scan(&registry, &erased, true, true, &HashMap::new())
            .await
            .unwrap();
        assert!(again.queue.is_empty());
        assert_eq!(agent.reads(), 100);
    }

    /// Reads transcripts from disk only, sized per thread, and can hold one read.
    struct OfflineAgent {
        rollback: bool,
        /// Item count and extra text bytes per item of each thread's transcript.
        bodies: HashMap<String, (usize, usize)>,
        reads: Mutex<Vec<String>>,
        /// Once set, the number of indexed threads is noted as each read starts.
        index: std::sync::OnceLock<Arc<crate::storage::Index>>,
        indexed_at_read: Mutex<Vec<usize>>,
        started: mpsc::UnboundedSender<String>,
        held: Mutex<Option<(String, tokio::sync::oneshot::Receiver<()>)>>,
    }

    impl OfflineAgent {
        fn reads(&self) -> Vec<String> {
            self.reads.lock().unwrap().clone()
        }

        fn indexed_at_read(&self) -> Vec<usize> {
            self.indexed_at_read.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl Agent for OfflineAgent {
        fn id(&self) -> &str {
            "kiro"
        }

        async fn info(&self) -> AgentInfo {
            let mut info = crate::registry::disabled_info("kiro");
            info.installed = true;
            info
        }

        async fn authenticate(&self, _: &str) -> Result<AuthenticateResult> {
            unreachable!()
        }

        async fn options(
            &self,
            _: Option<&Path>,
            _: &BTreeMap<String, String>,
        ) -> Result<AgentOptions> {
            unreachable!()
        }

        async fn list(&self, _: Option<String>) -> Result<SessionPage> {
            unreachable!()
        }

        async fn read(&self, _: &str, _: Option<&Path>) -> Result<Transcript> {
            unreachable!()
        }

        async fn read_without_runtime(&self, native_id: &str) -> Result<Option<Transcript>> {
            self.reads.lock().unwrap().push(native_id.into());
            if let Some(index) = self.index.get() {
                let marks = index.marks("kiro").unwrap();
                let indexed = marks.iter().filter(|(_, _, done)| done.is_some()).count();
                self.indexed_at_read.lock().unwrap().push(indexed);
            }
            let _ = self.started.send(native_id.into());
            let held = {
                let mut held = self.held.lock().unwrap();
                if held.as_ref().is_some_and(|(id, _)| id == native_id) {
                    held.take()
                } else {
                    None
                }
            };
            if let Some((_, release)) = held {
                let _ = release.await;
            }
            let (count, extra) = self.bodies[native_id];
            let items = (0..count)
                .map(|index| arco_agent_api::ItemDraft {
                    id: format!("{native_id}:{index}"),
                    ts: None,
                    turn_id: None,
                    kind: arco_proto::ItemKind::AgentMessage {
                        text: format!("offline body {native_id}{}", "x".repeat(extra)),
                        streaming: false,
                    },
                })
                .collect();
            Ok(Some(Transcript {
                items,
                ..Transcript::default()
            }))
        }

        fn history_edit_capabilities(&self) -> arco_proto::HistoryEditCapabilities {
            arco_proto::HistoryEditCapabilities {
                rollback_conversation: self.rollback,
                ..Default::default()
            }
        }

        async fn start(&self, _: StartRequest, _: EventSink) -> Result<Arc<dyn Session>> {
            unreachable!()
        }

        async fn attach(
            &self,
            _: &str,
            _: Option<&Path>,
            _: EventSink,
        ) -> Result<Arc<dyn Session>> {
            unreachable!()
        }

        async fn shutdown(&self) {}
    }

    type OfflineDrain = (
        tempfile::TempDir,
        Arc<Core>,
        Arc<OfflineAgent>,
        mpsc::UnboundedReceiver<String>,
        Synced,
    );

    /// Three listed threads with a full batch of items each, queued so that "first" is indexed
    /// first, then "second" and "third".
    fn offline_drain(rollback: bool) -> OfflineDrain {
        let threads = ["first", "second", "third"].map(|id| (id.to_owned(), (BATCH_ITEMS, 0)));
        offline_queue(rollback, threads.to_vec())
    }

    /// Listed threads with their item count and extra text bytes per item, indexed in order.
    fn offline_queue(rollback: bool, threads: Vec<(String, (usize, usize))>) -> OfflineDrain {
        let root = tempfile::tempdir().unwrap();
        let (started, reads) = mpsc::unbounded_channel();
        let agent = Arc::new(OfflineAgent {
            rollback,
            bodies: threads.iter().cloned().collect(),
            reads: Mutex::default(),
            index: std::sync::OnceLock::new(),
            indexed_at_read: Mutex::default(),
            started,
            held: Mutex::default(),
        });
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let core = Core::new(
            home,
            Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap(),
        );
        let mut queue = Vec::new();
        for (id, _) in threads.iter().rev() {
            let thread = summary("kiro", record(id));
            core.store
                .mark(&thread, None, "listed", &thread.title)
                .unwrap();
            queue.push((thread, "listed".to_owned()));
        }
        let synced = Synced {
            total: queue.len(),
            queue,
            ..Synced::default()
        };
        (root, core, agent, reads, synced)
    }

    fn indexed_mark(marks: &[Mark], native: &str) -> Option<String> {
        marks
            .iter()
            .find(|(id, _, _)| id.strip_prefix("kiro:") == Some(native))
            .and_then(|(_, _, indexed)| indexed.clone())
    }

    #[tokio::test]
    async fn budget_stops_after_a_batch_and_keeps_the_transcript_read_ahead_queued() {
        let (_root, core, agent, _reads, mut synced) = offline_drain(false);
        let registry = core.registry();
        let erased: Arc<dyn Agent> = agent.clone();
        core.drain(&registry, &erased, &mut synced, Some(Duration::ZERO))
            .await
            .unwrap();
        assert_eq!((synced.indexed, synced.scanned), (1, 1));
        assert_eq!(agent.reads(), ["first", "second"]);
        let queued: Vec<_> = synced
            .queue
            .iter()
            .map(|(thread, _)| thread.native_id.as_str())
            .collect();
        assert_eq!(
            queued,
            ["third", "second"],
            "the read-ahead thread stays queued"
        );
        let marks = core.store.marks("kiro").unwrap();
        assert_eq!(indexed_mark(&marks, "first").as_deref(), Some("listed"));
        assert_eq!(indexed_mark(&marks, "second"), None);
        assert_eq!(indexed_mark(&marks, "third"), None);

        core.drain(&registry, &erased, &mut synced, None)
            .await
            .unwrap();
        assert_eq!((synced.indexed, synced.scanned), (3, 3));
        assert_eq!(agent.reads(), ["first", "second", "second", "third"]);
        assert!(synced.queue.is_empty());
        let marks = core.store.marks("kiro").unwrap();
        for native in ["first", "second", "third"] {
            assert_eq!(indexed_mark(&marks, native).as_deref(), Some("listed"));
        }
        let everything = crate::storage::SearchScope {
            titles_only: false,
            interactive: false,
            post_filter: false,
            agent: None,
            parent: None,
            include_internal: true,
        };
        let mut hits: Vec<_> = core
            .store
            .search("offline", 10, "{}", everything, |_| true)
            .unwrap()
            .into_iter()
            .map(|hit| hit.thread.native_id)
            .collect();
        hits.sort();
        assert_eq!(hits, ["first", "second", "third"]);
    }

    #[tokio::test]
    async fn waiting_history_edit_discards_the_read_ahead_and_runs_before_it_is_written() {
        let (_root, core, agent, mut reads, synced) = offline_drain(true);
        let (release, held) = tokio::sync::oneshot::channel();
        *agent.held.lock().unwrap() = Some(("second".into(), held));
        let drain = {
            let core = core.clone();
            let erased: Arc<dyn Agent> = agent.clone();
            let mut synced = synced;
            tokio::spawn(async move {
                let registry = core.registry();
                core.drain(&registry, &erased, &mut synced, None)
                    .await
                    .map(|()| synced)
            })
        };
        // "first" is written while "second" is read ahead and held.
        assert_eq!(reads.recv().await.as_deref(), Some("first"));
        assert_eq!(reads.recv().await.as_deref(), Some("second"));
        let edit = {
            let core = core.clone();
            tokio::spawn(async move {
                let _edit = core.history_edits.write().await;
                core.store.marks("kiro").unwrap()
            })
        };
        time::timeout(Duration::from_secs(5), async {
            while core.history_edits.try_read().is_ok() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        release.send(()).unwrap();
        let during_edit = time::timeout(Duration::from_secs(5), edit)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            indexed_mark(&during_edit, "first").as_deref(),
            Some("listed")
        );
        assert_eq!(
            indexed_mark(&during_edit, "second"),
            None,
            "a read-ahead is not written once an edit waits"
        );
        let synced = time::timeout(Duration::from_secs(5), drain)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!((synced.indexed, synced.scanned), (3, 3));
        assert_eq!(agent.reads(), ["first", "second", "second", "third"]);
        let marks = core.store.marks("kiro").unwrap();
        for native in ["first", "second", "third"] {
            assert_eq!(indexed_mark(&marks, native).as_deref(), Some("listed"));
        }
    }

    /// Drains `threads` in order and returns how many were indexed as each read started.
    async fn indexed_at_each_read(threads: Vec<(String, (usize, usize))>) -> Vec<usize> {
        let count = threads.len();
        let (_root, core, agent, _reads, mut synced) = offline_queue(false, threads);
        assert!(agent.index.set(core.store.clone()).is_ok());
        let registry = core.registry();
        let erased: Arc<dyn Agent> = agent.clone();
        core.drain(&registry, &erased, &mut synced, None)
            .await
            .unwrap();
        assert_eq!((synced.indexed, synced.scanned), (count, count));
        assert_eq!(agent.reads().len(), count, "every transcript is read once");
        agent.indexed_at_read()
    }

    #[tokio::test]
    async fn transcripts_are_written_once_they_reach_the_byte_budget() {
        // Three transcripts of one 3 MiB item pass 8 MiB far below 64 threads or 2,048 items,
        // and the fourth is read only after they are written.
        let threads = (1..=5).map(|index| (format!("large-{index}"), (1, 3 << 20)));
        let seen = indexed_at_each_read(threads.collect()).await;
        assert_eq!(seen, [0, 0, 0, 3, 3]);
    }

    #[tokio::test]
    async fn small_transcripts_are_still_written_by_thread_count() {
        let threads = (0..70).map(|index| (format!("small-{index:02}"), (1, 0)));
        let seen = indexed_at_each_read(threads.collect()).await;
        assert!(
            seen[..BATCH_THREADS].iter().all(|&indexed| indexed == 0),
            "{seen:?}"
        );
        // The 65th is read ahead while the first 64 are written; the rest start after them.
        assert_eq!(&seen[BATCH_THREADS + 1..], [BATCH_THREADS; 5]);
    }

    #[tokio::test]
    async fn an_oversized_transcript_is_written_alone_without_read_ahead() {
        let threads = [("oversized", BATCH_BYTES), ("next", 0), ("last", 0)];
        let threads = threads.map(|(id, extra)| (id.to_owned(), (1, extra)));
        let seen = indexed_at_each_read(threads.to_vec()).await;
        assert_eq!(seen, [0, 1, 1], "written before the next read, without it");
    }

    #[test]
    fn transcript_size_counts_tool_output_and_a_fixed_cost_per_item() {
        let output = "y".repeat(1 << 20);
        let call = arco_proto::ToolCall {
            call_id: "call".into(),
            kind: arco_proto::ToolKind::Execute,
            name: None,
            title: "run".into(),
            status: arco_proto::ToolStatus::Completed,
            input: Some(json!({ "command": "ls" })),
            output: Some(json!({ "stdout": output.clone() })),
            content: vec![ToolContent::Terminal {
                command: None,
                cwd: None,
                output,
                output_deferred: None,
                exit_code: Some(0),
            }],
            locations: Vec::new(),
            child_thread_ids: Vec::new(),
        };
        let transcript = Transcript {
            items: vec![arco_agent_api::ItemDraft {
                id: "1".into(),
                ts: None,
                turn_id: None,
                kind: ItemKind::ToolCall(call),
            }],
            ..Transcript::default()
        };
        // The id, the title, `command` with `ls`, `stdout` with its text, and the terminal text.
        let text = 1 + 3 + 9 + 6 + (1 << 20) + (1 << 20);
        assert_eq!(transcript_bytes(&transcript), ITEM_BYTES + text);
    }
}
