use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock},
    time::{Duration, Instant},
};

use arco_agent_api::{Result, session_is_internal};
use arco_proto::{
    LastTurn, StopReason, ThreadParent, ThreadSource, ThreadStatus, ThreadSummary, rpc::SearchHit,
};
use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, Row, Transaction, TransactionBehavior,
    params,
};

use crate::{
    history::Mark,
    internal,
    links::{self, Call, IndexedMessage, Projection},
};

pub(crate) const INDEX_FILE: &str = "index-v7.db";

#[derive(serde::Deserialize, serde::Serialize)]
pub(crate) struct StoredThreadOptions {
    #[serde(default)]
    pub version: Option<String>,
    pub options: Vec<arco_proto::ConfigOption>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum StoredThreadOptionsValue {
    Versioned(StoredThreadOptions),
    Unversioned(Vec<arco_proto::ConfigOption>),
}
#[path = "storage/index_files.rs"]
mod index_files;
use index_files::INDEX_FILES;

const SCHEMA: &str = include_str!("storage/schema.sql");

// A generated "title" can contain a megabyte of workflow instructions.
// Bound only this preview index, never the authoritative full-text query.
const TITLE_PREVIEW_CHARS: usize = 512;

fn initialize_search(conn: &mut Connection) -> rusqlite::Result<()> {
    if !conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='search_titles')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS search_titles USING fts5(title,prefix='1 2 3');",
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO search_titles(rowid,title)
             SELECT rowid,substr(title,1,?1) FROM messages WHERE rowid<0",
            [TITLE_PREVIEW_CHARS],
        )?;
        tx.commit()?;
    }
    Ok(())
}

fn startup_phase(phase: &str, started: Instant) {
    static TRACE: OnceLock<bool> = OnceLock::new();
    if *TRACE.get_or_init(|| std::env::var_os("CPUI_TRACE").is_some()) {
        eprintln!(
            "arco-core: startup phase={phase} elapsed_ms={:.3} sqlite={}",
            started.elapsed().as_secs_f64() * 1000.,
            rusqlite::version()
        );
    }
}

const SUMMARY: &str = "coalesce((SELECT json_set(summary,'$.archived',json(iif(t.archived,'true','false'))) FROM attached WHERE id=t.id),t.summary), l.data,
    (SELECT count(*) FROM links WHERE parent=t.id), t.internal";
const CATALOG_SUMMARY: &str =
    "t.summary, l.data, (SELECT count(*) FROM links WHERE parent=t.id), t.internal";
const JOIN: &str = "threads t LEFT JOIN links l ON l.child=t.id";
// Keep both suffix checks in sync with `arco_proto::harness_of`. An unrelated custom agent can
// also have a name starting with "codex-".
macro_rules! added_codex_sql {
    () => {
        "(t.agent GLOB 'codex-????????????????' AND substr(t.agent,7) NOT GLOB '*[^0-9a-f]*')"
    };
}
macro_rules! added_claude_sql {
    () => {
        "(t.agent GLOB 'claude-????????????????' AND substr(t.agent,8) NOT GLOB '*[^0-9a-f]*')"
    };
}
const VISIBLE_HISTORY: &str = concat!(
    "NOT ((t.agent='codex' OR ",
    added_codex_sql!(),
    ") AND (t.source='cloud'
    OR coalesce(t.summary->>'origin','') IN
        ('chatgpt','Codex desktop catalog (cloud)','Codex desktop catalog (remote)')))"
);
/// A Codex desktop catalog entry with no transcript of its own; listed with automated sessions.
const CATALOG_STUB: &str = "coalesce(t.summary->>'origin','') = 'Codex desktop catalog (local)'";
/// The list of projects counts all threads again after every change, and every client that connects
/// asks for the failures. This way both go without reading all summaries.
fn index_summaries(conn: &Connection) -> rusqlite::Result<()> {
    let created = conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS threads_projects
         ON threads(cwd, id, agent, source, updated, archived, internal, summary->>'origin')
         WHERE cwd IS NOT NULL;
         CREATE INDEX IF NOT EXISTS threads_failed ON threads(id)
         WHERE summary->>'unseenFailureId' IS NOT NULL",
    );
    match created {
        // A summary that is no JSON prevents it, and must not take the whole index with it.
        Err(rusqlite::Error::SqliteFailure(error, _)) if error.code == ErrorCode::Unknown => Ok(()),
        created => created,
    }
}
const EFFECTIVE_ARCHIVED: &str = "CASE
    WHEN o.value->>'archived' = 1 AND o.value->>'archived_at' IS NOT NULL AND t.updated > (o.value->>'archived_at') THEN t.archived
    ELSE coalesce(o.value->>'archived', t.archived)
END";

#[derive(Default)]
pub(crate) struct Changes {
    pub upserted: Vec<ThreadSummary>,
    pub removed: Vec<String>,
}

/// Links of one transaction, recomputed once after all of its writes. A parent that calls an
/// agent can link any child of that agent; relinking those children after every parent of a
/// batch made the batch cost parents times children.
#[derive(Default)]
struct Relinks {
    pending: HashSet<String>,
    /// Each written thread's summary and parent before its first write, and whether any of its
    /// writes changed its calls.
    written: HashMap<String, (Option<ThreadSummary>, Option<ThreadParent>, bool)>,
}

impl Relinks {
    fn finish(self, tx: &Transaction<'_>, workspace_reads: bool) -> Result<Changes> {
        let mut published = HashSet::new();
        for id in &self.pending {
            arco_agent_api::blocking::check()?;
            relink(tx, id, &mut published, workspace_reads).map_err(internal)?;
        }
        // A child rejected because linking it would close a cycle through a written thread may
        // be acceptable once that thread's own parent changes.
        for (id, (_, link, calls_changed)) in &self.written {
            if !calls_changed && parent(tx, id).map_err(internal)? != *link {
                for child in dependents(tx, id)? {
                    relink(tx, &child, &mut published, workspace_reads).map_err(internal)?;
                }
            }
        }
        let mut upserted = Vec::new();
        for id in self
            .written
            .keys()
            .filter(|id| !published.contains(*id))
            .chain(published.iter())
        {
            arco_agent_api::blocking::check()?;
            let current = get(tx, id)?;
            let unchanged = self.written.get(id).map(|(old, ..)| old);
            // Moving a child to a different call can leave the count and summary unchanged.
            if !published.contains(id) && unchanged == Some(&current) {
                continue;
            }
            upserted.extend(current);
        }
        Ok(Changes {
            upserted,
            removed: Vec::new(),
        })
    }
}

/// Listed metadata for one thread, written by [`Index::mark_many`].
pub(crate) struct NativeMark {
    pub thread: ThreadSummary,
    pub hint: Option<String>,
    pub mark: String,
    pub title: String,
    /// The index has the transcript as it is at this mark.
    pub indexed: bool,
}

/// One read transcript, written by [`Index::index_histories`].
pub(crate) struct IndexedHistory {
    pub thread: ThreadSummary,
    pub mark: String,
    pub projection: Projection,
    pub usage: arco_proto::ThreadUsage,
    pub title: String,
}

#[derive(Default, serde::Serialize)]
pub(crate) struct Filter<'a> {
    pub cwd: Option<&'a str>,
    pub agents: Option<&'a [String]>,
    pub sources: Option<&'a [arco_proto::ThreadSource]>,
    pub parent: Option<&'a str>,
    pub children: bool,
    pub archived: bool,
    pub include_internal: bool,
    pub cursor: Option<(i64, String)>,
}

#[derive(Clone, Copy)]
pub(crate) struct SearchScope<'a> {
    pub agent: Option<&'a str>,
    pub parent: Option<&'a str>,
    pub include_internal: bool,
    pub titles_only: bool,
    pub interactive: bool,
    pub post_filter: bool,
}

/// The fourth field is the list predicate, `VISIBLE_HISTORY` narrowed to the registered
/// profiles; the last remembers the message rows of recently indexed threads.
pub(crate) struct Index(
    Mutex<Connection>,
    bool,
    Option<IndexReaders>,
    RwLock<Arc<str>>,
    MessageDigests,
);

struct IndexReaders {
    foreground: ReadConnection,
    search: ReadConnection,
    results: Mutex<SearchCache>,
}

#[derive(Default)]
struct SearchCache {
    version: i64,
    overlays: String,
    /// The list predicate the cached pages were ranked under.
    history: String,
    recent: std::collections::VecDeque<CachedSearch>,
}
struct CachedSearch {
    query: String,
    limit: usize,
    agent: Option<String>,
    parent: Option<String>,
    internal: bool,
    titles_only: bool,
    hits: Vec<CachedHit>,
    at: Instant,
}
struct CachedHit {
    row_id: i64,
    thread: Arc<ThreadSummary>,
    item_id: Option<String>,
    snippet: String,
}
impl CachedHit {
    fn to_hit(&self) -> SearchHit {
        SearchHit {
            thread: (*self.thread).clone(),
            item_id: self.item_id.clone(),
            snippet: self.snippet.clone(),
        }
    }
}
impl SearchCache {
    fn lookup(
        &mut self,
        version: i64,
        overlays: &str,
        history: &str,
        query: &str,
        limit: usize,
        scope: SearchScope<'_>,
    ) -> Option<&mut [CachedHit]> {
        if self.version != version || self.overlays != overlays || self.history != history {
            self.recent.clear();
            self.version = version;
            self.overlays = overlays.to_owned();
            self.history = history.to_owned();
        }
        self.recent
            .retain(|entry| entry.at.elapsed() < Duration::from_secs(15));
        self.recent
            .iter_mut()
            .find(|e| {
                // Extending a single ASCII token cannot create a match.
                // Never narrow a truncated nonempty page or a parsed phrase.
                let empty_prefix = e.hits.is_empty()
                    && !e.query.is_empty()
                    && query.starts_with(&e.query)
                    && query.bytes().all(|b| b.is_ascii_alphanumeric());
                (empty_prefix || (e.query == query && e.limit >= limit))
                    && e.titles_only == scope.titles_only
                    && e.agent.as_deref() == scope.agent
                    && e.parent.as_deref() == scope.parent
                    && e.internal == scope.include_internal
            })
            .map(|e| e.hits.as_mut_slice())
    }
    fn remember(
        &mut self,
        query: &str,
        limit: usize,
        scope: SearchScope<'_>,
        hits: &[SearchHit],
        ids: &[i64],
    ) {
        if hits
            .iter()
            .map(|h| {
                h.snippet.len()
                    + h.thread.title.len()
                    + h.thread.id.len()
                    + h.thread.cwd.as_ref().map_or(0, String::len)
            })
            .sum::<usize>()
            > 128 * 1024
        {
            return;
        }
        self.recent.truncate(7);
        // Successive prefixes often hit the same threads. Share only identical
        // summaries from the previous result, never the query-specific marks.
        let previous: HashMap<_, _> = self
            .recent
            .front()
            .into_iter()
            .flat_map(|entry| &entry.hits)
            .map(|hit| (hit.thread.id.as_str(), &hit.thread))
            .collect();
        let hits = hits
            .iter()
            .zip(ids)
            .map(|(hit, &row_id)| {
                let thread = previous
                    .get(hit.thread.id.as_str())
                    .copied()
                    .filter(|prior| prior.as_ref() == &hit.thread)
                    .cloned()
                    .unwrap_or_else(|| Arc::new(hit.thread.clone()));
                CachedHit {
                    row_id,
                    thread,
                    item_id: hit.item_id.clone(),
                    snippet: hit.snippet.clone(),
                }
            })
            .collect();
        self.recent.push_front(CachedSearch {
            query: query.into(),
            limit,
            agent: scope.agent.map(str::to_owned),
            parent: scope.parent.map(str::to_owned),
            internal: scope.include_internal,
            titles_only: scope.titles_only,
            hits,
            at: Instant::now(),
        });
    }
}

struct ReadConnection {
    path: PathBuf,
    connection: OnceLock<Mutex<Connection>>,
    retry_at: Mutex<Option<Instant>>,
}

impl ReadConnection {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            connection: OnceLock::new(),
            retry_at: Mutex::new(None),
        }
    }

    fn connection(&self) -> Option<&Mutex<Connection>> {
        if let Some(connection) = self.connection.get() {
            return Some(connection);
        }
        let mut retry_at = self.retry_at.lock().unwrap();
        if let Some(connection) = self.connection.get() {
            return Some(connection);
        }
        if retry_at.is_some_and(|deadline| Instant::now() < deadline) {
            return None;
        }
        let opened = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .and_then(|connection| {
            let mut connection = connection;
            connection.progress_handler(1000, Some(arco_agent_api::blocking::cancelled))?;
            connection.busy_timeout(Duration::from_secs(5))?;
            Ok(connection)
        });
        match opened {
            Ok(connection) => Some(self.connection.get_or_init(|| Mutex::new(connection))),
            Err(error) => {
                if retry_at.is_none() {
                    eprintln!("Arco could not open a read-only index connection: {error}");
                }
                *retry_at = Some(Instant::now() + Duration::from_secs(5));
                None
            }
        }
    }
}

pub(crate) struct ProjectActivity {
    pub path: String,
    pub thread_count: u32,
    pub last_activity_at: i64,
    pub root_thread_count: u32,
    pub last_root_activity_at: Option<i64>,
}

mod catalogue;
mod indexing;
mod search;

impl Index {
    pub fn temporary() -> Self {
        let mut conn = Connection::open_in_memory().expect("open temporary index");
        conn.progress_handler(1000, Some(arco_agent_api::blocking::cancelled))
            .expect("set index cancellation");
        conn.execute_batch(SCHEMA)
            .expect("initialize temporary index");
        index_summaries(&conn).expect("index summaries");
        initialize_search(&mut conn).expect("initialize title index");
        Self(
            Mutex::new(conn),
            true,
            None,
            RwLock::new(VISIBLE_HISTORY.into()),
            MessageDigests::default(),
        )
    }

    #[cfg(all(
        test,
        feature = "claude",
        feature = "codex",
        feature = "antigravity-store"
    ))]
    pub fn suppress_workspace_reads(&mut self) {
        self.1 = false;
    }

    pub fn open(root: &Path) -> Result<Self> {
        index_files::validate(root)?;
        let path = root.join(INDEX_FILE);
        let open = || -> Result<_> {
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .mode(0o600)
                    .open(&path)
                    .map_err(internal)?;
            }
            Ok(())
        };
        let connect = || {
            let started = Instant::now();
            let mut conn = Connection::open(&path)?;
            conn.progress_handler(1000, Some(arco_agent_api::blocking::cancelled))?;
            conn.busy_timeout(Duration::from_secs(5))?;
            startup_phase("index.connect", started);
            let started = Instant::now();
            conn.execute_batch(SCHEMA)?;
            index_summaries(&conn)?;
            initialize_search(&mut conn)?;
            startup_phase("index.schema", started);
            Ok(conn)
        };
        open()?;
        let conn = match connect() {
            Err(rusqlite::Error::SqliteFailure(error, _))
                if matches!(
                    error.code,
                    ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase
                ) =>
            {
                for name in INDEX_FILES {
                    match fs::remove_file(root.join(name)) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(internal(error)),
                    }
                }
                open()?;
                connect().map_err(internal)?
            }
            other => other.map_err(internal)?,
        };
        Ok(Self(
            Mutex::new(conn),
            true,
            Some(IndexReaders {
                foreground: ReadConnection::new(path.clone()),
                search: ReadConnection::new(path),
                results: Mutex::default(),
            }),
            RwLock::new(VISIBLE_HISTORY.into()),
            MessageDigests::default(),
        ))
    }

    /// Hide the sessions of added agents missing from `registered`. One leaves the registry when
    /// the user removes it or when its folder is gone or becomes the harness's own, and its
    /// sessions can no longer be opened. The rows stay for its return. Returns whether lists
    /// changed. Every inlined ID passes `is_added_agent`, so its folder part is hex digits.
    pub(crate) fn list_added_agents<'a>(
        &self,
        registered: impl IntoIterator<Item = &'a str>,
    ) -> bool {
        let ids: Vec<String> = registered
            .into_iter()
            .filter(|id| arco_proto::is_added_agent(id))
            .map(|id| format!("'{id}'"))
            .collect();
        let visible = format!(
            "{VISIBLE_HISTORY} AND NOT (({} OR {}) AND t.agent NOT IN ({}))",
            added_codex_sql!(),
            added_claude_sql!(),
            ids.join(",")
        );
        let mut current = self.3.write().unwrap();
        if **current == *visible {
            return false;
        }
        *current = visible.into();
        true
    }

    fn visible_history(&self) -> Arc<str> {
        self.3.read().unwrap().clone()
    }

    fn foreground(&self) -> MutexGuard<'_, Connection> {
        // Opening a session should not wait for a history indexing or full-text search transaction.
        self.2
            .as_ref()
            .and_then(|readers| readers.foreground.connection())
            .unwrap_or(&self.0)
            .lock()
            .unwrap()
    }
}

mod queries;
use queries::{cancellable_transaction, search_snippets, stored_history_usage};

pub(crate) fn classified(thread: &ThreadSummary) -> bool {
    thread.internal
        || session_is_internal(
            arco_proto::harness_of(&thread.agent_id),
            thread.source,
            thread.origin.as_deref(),
            &thread.title,
            thread.preview.as_deref(),
        )
}

fn save(
    conn: &Connection,
    thread: &ThreadSummary,
    internal_flag: bool,
    refused: bool,
) -> Result<()> {
    let mut summary = thread.clone();
    summary.internal = internal_flag;
    // Live/active states are ephemeral to the current run and live in the `attached` table.
    let turn_runs = matches!(
        thread.status,
        ThreadStatus::Running | ThreadStatus::AwaitingInput
    );
    if thread.live && turn_runs && thread.parent.as_ref().is_some_and(|p| p.delegated) {
        // What has become of this turn if Arco ends before it does.
        summary.last_turn = Some(LastTurn {
            stop_reason: StopReason::Cancelled,
            ended_at: thread.updated_at,
            error: None,
            for_user: false,
        });
    }
    summary.live = false;
    summary.parent_led = false;
    summary.after_answer = None;
    if summary.can_accept_direct_input.take().is_some() {
        // A runtime grant expires with the observed worker. Rediscover it on the next open.
        summary.resumable = false;
    }
    // An error does last: one that Arco saw, until the next turn, and a run that its own history
    // shows as stopped.
    summary.status = if refused || summary.failed() {
        ThreadStatus::Error
    } else {
        summary.unseen_failure_id = None;
        ThreadStatus::Idle
    };
    summary.parent = summary.parent.filter(|p| p.delegated);
    summary.child_count = 0;
    conn.execute(
        "INSERT INTO threads(id,agent,cwd,source,updated,archived,summary,internal)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(id) DO UPDATE SET
         cwd=excluded.cwd,source=excluded.source,updated=excluded.updated,archived=excluded.archived,
         summary=excluded.summary,internal=excluded.internal
         WHERE summary<>excluded.summary OR internal<>excluded.internal",
        params![thread.id, thread.agent_id, thread.cwd, json(&thread.source)?.trim_matches('"'),
            thread.updated_at, thread.archived, json(&summary)?, internal_flag],
    ).map_err(internal)?;
    Ok(())
}

fn parent(conn: &Connection, id: &str) -> rusqlite::Result<Option<ThreadParent>> {
    conn.query_row("SELECT data FROM links WHERE child=?1", [id], |row| {
        decode(row, 0)
    })
    .optional()
}

mod relationships;
use relationships::{dependents, patch_calls, reconcile_calls, relink};

mod messages;
use messages::{
    MessageDigests, delete_thread_messages, patch_messages, set_title, update_messages,
};

const RECENCY_MS: i64 = 14 * 24 * 60 * 60 * 1000;
const ARCHIVED_WEIGHT: &str = "0.5";

mod fts;
use fts::{match_expression, merge_adjacent_marks, tokenize, tokenize_into};

fn get(conn: &Connection, id: &str) -> Result<Option<ThreadSummary>> {
    get_summary(conn, id, SUMMARY)
}

fn get_summary(conn: &Connection, id: &str, summary: &str) -> Result<Option<ThreadSummary>> {
    conn.query_row(
        &format!("SELECT {summary} FROM {JOIN} WHERE t.id=?1 AND {VISIBLE_HISTORY}"),
        [id],
        row_summary,
    )
    .optional()
    .map_err(internal)
}

fn collect<T>(
    stmt: &mut rusqlite::Statement<'_>,
    params: impl rusqlite::Params,
    map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut values = Vec::new();
    for value in stmt.query_map(params, map).map_err(internal)? {
        arco_agent_api::blocking::check()?;
        values.push(value.map_err(internal)?);
    }
    Ok(values)
}

fn row_summary(row: &Row<'_>) -> rusqlite::Result<ThreadSummary> {
    let mut summary: ThreadSummary = decode(row, 0)?;
    summary.parent = None;
    if row.get_ref(1)?.as_str_or_null()?.is_some() {
        summary.parent = Some(decode(row, 1)?);
    }
    summary.child_count = row.get(2)?;
    summary.internal = row.get(3)?;
    Ok(summary)
}

fn decode<T: serde::de::DeserializeOwned>(row: &Row<'_>, column: usize) -> rusqlite::Result<T> {
    serde_json::from_str(row.get_ref(column)?.as_str()?).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn json(value: &impl serde::Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(internal)
}

#[cfg(test)]
mod tests;
