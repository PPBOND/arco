use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::{Arc, atomic::Ordering},
    time::{Duration, UNIX_EPOCH},
};

use arco_agent_api::{Agent, Result, SessionRecord, Transcript};
use arco_proto::{
    ThreadSummary,
    rpc::{ErrorCode, ServerEvent, ThreadItemsResult},
};
use notify::{EventKind, RecursiveMode, Watcher};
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
pub(crate) use native::ReadCache;
#[cfg(all(test, feature = "codex"))]
pub(crate) use native::codex::tests::bytes_read;
#[cfg(feature = "codex")]
pub(crate) mod tail;
#[cfg(feature = "codex")]
pub(crate) use native::{ProjectionCache, kept_settings, thread_home};

#[cfg(all(
    test,
    feature = "claude",
    feature = "codex",
    feature = "antigravity-store"
))]
mod corpus;

pub(crate) type Mark = (String, Option<String>, Option<String>);

pub(crate) fn is_codex(id: &str) -> bool {
    arco_proto::harness_of(id) == "codex"
}

pub(crate) fn is_claude(id: &str) -> bool {
    arco_proto::harness_of(id) == "claude"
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

mod batch_size;
use batch_size::transcript_bytes;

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

/// Leaving a protocol-only agent alone while nobody looks at Arco is the point: a listing can
/// launch the agent, and agents write their own logs and caches when they start.
const FALLBACK_SCAN: Duration = Duration::from_secs(60);
const PROTOCOL_REVISIT: Duration = Duration::from_secs(10 * 60);
const PROTOCOL_ON_RETURN: Duration = Duration::from_secs(2 * 60);
const PROTOCOL_GAP: Duration = Duration::from_secs(60);
const RETRY_FIRST: Duration = Duration::from_secs(60);
const RETRY_MAX: Duration = Duration::from_secs(30 * 60);
/// A session that keeps writing its transcript would otherwise start a scan every 350 ms, each
/// re-reading the whole transcript. A file change waits five times the last scan's cost from its
/// start, so change-driven scans take at most a fifth of one core per agent. The last change is
/// still picked up once its wait ends.
const CHANGE_GAP_FACTOR: u32 = 5;
const CHANGE_GAP_MIN: Duration = Duration::from_secs(2);
const CHANGE_GAP_MAX: Duration = Duration::from_secs(30);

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
    empty: Vec<(String, String)>,
    loads: Vec<(String, Load)>,
    offline: Option<bool>,
}

/// A transcript that the agent itself loaded. Some agents then report the session as updated, so
/// the next listing asks for the same transcript again, and again after that.
struct Load {
    digest: u64,
    began: i64,
    ended: i64,
    /// The load before this one returned the same messages.
    repeated: bool,
}

impl Load {
    fn new(transcript: &Transcript, began: i64) -> Self {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut digest = DefaultHasher::new();
        transcript.items.len().hash(&mut digest);
        for item in &transcript.items {
            crate::transcript::message_text(&item.kind).hash(&mut digest);
        }
        Self {
            digest: digest.finish(),
            began,
            ended: now(),
            repeated: false,
        }
    }

    /// Whether loading the session is what updated it. Agents can round the time to a second.
    fn explains(&self, updated_at: i64) -> bool {
        self.repeated && (self.began - 1000..=self.ended + 1000).contains(&updated_at)
    }
}

/// After this time without activity, what an agent says about a conversation no longer changes how
/// its transcript is read.
const SETTLED: i64 = 60 * 60 * 1000;

/// How long a conversation that had nothing to read is left alone.
const EMPTY_FOR: Duration = Duration::from_secs(10 * 60);

/// What earlier rounds learned from reading one agent's transcripts.
#[derive(Default)]
struct PastReads {
    /// Transcripts that failed to index at this content mark; retried after it changes.
    failed: HashMap<String, String>,
    /// Conversations that Codex still lists, without a file or an item to read at this mark, and
    /// when that was. The place where they were can have been missing for a moment.
    empty: HashMap<String, (String, Instant)>,
    loads: HashMap<String, Load>,
}

impl PastReads {
    fn record(&mut self, synced: &mut Synced) {
        self.failed.extend(synced.failures.drain(..));
        let now = Instant::now();
        self.empty.retain(|_, (_, read)| now - *read < EMPTY_FOR);
        let empty = synced.empty.drain(..);
        self.empty.extend(empty.map(|(id, mark)| (id, (mark, now))));
        for (id, mut load) in synced.loads.drain(..) {
            load.repeated = self
                .loads
                .get(&id)
                .is_some_and(|previous| previous.digest == load.digest);
            self.loads.insert(id, load);
        }
    }

    /// Whether another read at this mark brings nothing new. An agent that runs can have more.
    fn spent(&self, id: &str, mark: &str, round: &Synced) -> bool {
        let empty = |(at, read): &(String, Instant)| at == mark && read.elapsed() < EMPTY_FOR;
        self.failed.get(id).is_some_and(|at| at == mark)
            || !round.protocol && self.empty.get(id).is_some_and(empty)
    }
}

#[derive(Default)]
struct WatchState {
    epoch: u64,
    queue: Vec<(ThreadSummary, String)>,
    queue_protocol: bool,
    queue_explicit: bool,
    scanned: usize,
    total: usize,
    past: PastReads,
    last_scan: Option<Instant>,
    /// How long the last scan took, including the indexing it drained.
    last_cost: Duration,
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
        let change_due = input.requested
            && (self.last_scan.is_none() || (input.disk_store && input.visible))
            && self.change_ready_at().is_none_or(|ready| now >= ready);
        if change_due || protocol || fallback_due {
            Step::Scan { protocol }
        } else {
            Step::Idle
        }
    }

    /// The earliest time a file change may start the next scan.
    fn change_ready_at(&self) -> Option<Instant> {
        let gap = (self.last_cost * CHANGE_GAP_FACTOR).clamp(CHANGE_GAP_MIN, CHANGE_GAP_MAX);
        self.last_scan.map(|last| last + gap)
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

mod ingest;
#[cfg(feature = "acp")]
mod kept;
mod publish;
mod read;
mod scan;
mod watch;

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
    let mut mark = Fingerprint::new("history.record.v2");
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

/// A run without an interface ends at the first tool that needs permission. In a session with
/// one, the user made that decision and nothing failed.
pub(crate) fn stopped_by_refusal(thread: &ThreadSummary, transcript: &Transcript) -> bool {
    transcript.refused && thread.source == arco_proto::ThreadSource::Exec
}

/// Says in a mark that Arco made the title from the name that the agent gave. The number is that of
/// the wording: another one needs a new line in the list, and no transcript has to be read again.
const WORDED: &str = ":worded-";
#[cfg(feature = "codex")]
const WORDING: &str = ":worded-3";

/// A mark without what it says about the wording of the title.
fn unworded(mark: &str) -> Cow<'_, str> {
    let Some((before, after)) = mark.split_once(WORDED) else {
        return mark.into();
    };
    let after = after.trim_start_matches(|c: char| c.is_ascii_digit());
    [before, after].concat().into()
}

/// Whether what was indexed at one mark is also the transcript at the other.
fn same_transcript(indexed: &str, mark: &str) -> bool {
    indexed == mark || unworded(indexed) == unworded(mark)
}

fn native_mark(raw: &str) -> String {
    #[cfg(feature = "codex")]
    if raw.contains(WORDING) {
        return native_mark(&unworded(raw)) + WORDING;
    }
    let mut value = Fingerprint::new("history.native.v2");
    value.field(raw.as_bytes());
    let mark = marked_fingerprint(value, raw.contains(":compressed"));
    if raw.starts_with("seconds:") {
        format!("seconds:{mark}")
    } else {
        mark
    }
}

fn combined_mark(record: &str, file: &str) -> String {
    let mut value = Fingerprint::new("history.combined.v1");
    value.field(record.as_bytes());
    value.field(file.as_bytes());
    let mark = marked_fingerprint(value, file.ends_with(":compressed"));
    if file.starts_with("seconds:") {
        format!("seconds:{mark}")
    } else {
        mark
    }
}

/// The mark of a conversation in a file whose agent is also asked about it. The answers, such as
/// whether it can go on, differ before and after the agent runs and leave the transcript as it is.
/// So the second part covers only the file and what a transcript is indexed with.
fn file_first_mark(record: &str, thread: &ThreadSummary, file: &str) -> String {
    let mut value = Fingerprint::new("history.transcript.v1");
    value.field(file.as_bytes());
    serde_json::to_writer(&mut value, &(&thread.source, &thread.cwd))
        .expect("History metadata serializes into an infallible digest writer");
    format!("{}+{}", combined_mark(record, file), value.finish())
}

/// The part of a mark that tells whether a transcript has to be read again.
fn transcript_mark(mark: &str) -> &str {
    mark.split_once('+')
        .map_or(mark, |(_, transcript)| transcript)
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
    match arco_proto::harness_of(id) {
        "claude" => {
            name.ends_with(".jsonl") || name.ends_with(".meta.json") || path.extension().is_none()
        }
        "codex" => {
            !name.ends_with("-shm")
                && (name.starts_with("state_")
                    || name.starts_with("thread_history_")
                    || name.starts_with("rollout-")
                    || name.starts_with("codex.db")
                    || name.starts_with("codex-dev.db"))
        }
        "pi" => name.ends_with(".jsonl") || path.extension().is_none(),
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
    metadata_mark(&fs::metadata(path).ok()?)
}

fn metadata_mark(metadata: &fs::Metadata) -> Option<String> {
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
mod tests;
