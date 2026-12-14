use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant},
};

use arco_agent_api::{Result, session_is_internal};
use arco_proto::{ThreadParent, ThreadSource, ThreadStatus, ThreadSummary, rpc::SearchHit};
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
const INDEX_FILES: [&str; 4] = [
    INDEX_FILE,
    "index-v7.db-wal",
    "index-v7.db-shm",
    "index-v7.db-journal",
];

const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA temp_store = MEMORY;
CREATE TEMP TABLE IF NOT EXISTS attached (id TEXT PRIMARY KEY, summary TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS threads (
    id TEXT PRIMARY KEY, agent TEXT NOT NULL, cwd TEXT, source TEXT NOT NULL,
    updated INTEGER NOT NULL, archived INTEGER NOT NULL, summary TEXT NOT NULL,
    hint TEXT, mark TEXT, prompt TEXT, indexed TEXT, internal INTEGER NOT NULL DEFAULT 0,
    first_message INTEGER, last_message INTEGER
);
CREATE INDEX IF NOT EXISTS threads_message_range ON threads(last_message,first_message)
    WHERE last_message IS NOT NULL;
CREATE INDEX IF NOT EXISTS threads_agent ON threads(agent);
CREATE INDEX IF NOT EXISTS threads_updated ON threads(updated DESC, id);
CREATE INDEX IF NOT EXISTS threads_hint ON threads(hint);
CREATE INDEX IF NOT EXISTS threads_source ON threads(agent, source);
CREATE INDEX IF NOT EXISTS threads_untyped_id ON threads(':' || lower(substr(id,instr(id,':')+1)));
-- Launch windows match children to calls by time; these keep linking from parsing every row's
-- JSON once per relinked thread.
CREATE INDEX IF NOT EXISTS threads_agent_created ON threads(agent, summary->>'createdAt')
    WHERE source IN ('exec','unknown');
CREATE INDEX IF NOT EXISTS threads_created ON threads(summary->>'createdAt')
    WHERE source IN ('exec','unknown');
CREATE TABLE IF NOT EXISTS calls (
    parent TEXT NOT NULL, call TEXT NOT NULL, target TEXT, evidence TEXT NOT NULL,
    PRIMARY KEY(parent, call)
);
CREATE INDEX IF NOT EXISTS calls_target ON calls(target);
CREATE INDEX IF NOT EXISTS calls_stable_id ON calls(parent, evidence->>'id');
CREATE INDEX IF NOT EXISTS calls_start ON calls(target, evidence->>'start');
CREATE TABLE IF NOT EXISTS call_sessions (
    child TEXT NOT NULL, parent TEXT NOT NULL, call TEXT NOT NULL,
    PRIMARY KEY(child,parent,call)
);
CREATE INDEX IF NOT EXISTS call_sessions_parent_key ON call_sessions(parent,call);
CREATE TABLE IF NOT EXISTS links (child TEXT PRIMARY KEY, parent TEXT NOT NULL, data TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS links_parent ON links(parent);
-- Title rows are -threads.rowid. Native history uses a contiguous range of
-- positive rows. Live edits use per-item mappings instead of moving that range.
CREATE VIRTUAL TABLE IF NOT EXISTS messages USING fts5(thread UNINDEXED, title, body);
CREATE TABLE IF NOT EXISTS message_items (row_id INTEGER PRIMARY KEY, item TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS live_messages (row_id INTEGER PRIMARY KEY, thread TEXT NOT NULL, item TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS live_message_item ON live_messages(thread,item);
CREATE TABLE IF NOT EXISTS thread_options (thread TEXT PRIMARY KEY, options TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS thread_usage (thread TEXT PRIMARY KEY, usage TEXT NOT NULL);
";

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
// Keep the suffix check in sync with registry::is_codex_profile. Unrelated custom
// agents can also have a name starting with "codex-".
const VISIBLE_HISTORY: &str = "NOT ((t.agent='codex' OR
    (t.agent GLOB 'codex-????????????????' AND substr(t.agent,7) NOT GLOB '*[^0-9a-f]*'))
    AND (t.source='cloud'
    OR coalesce(t.summary->>'origin','') IN
        ('chatgpt','Codex desktop catalog (cloud)','Codex desktop catalog (remote)')))";
/// A Codex desktop catalog entry with no transcript of its own; listed with automated sessions.
const CATALOG_STUB: &str = "coalesce(t.summary->>'origin','') = 'Codex desktop catalog (local)'";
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
        let mut published: HashSet<String> = self.written.keys().cloned().collect();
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
        for id in published {
            arco_agent_api::blocking::check()?;
            let current = get(tx, &id)?;
            let unchanged = self.written.get(&id).map(|(old, ..)| old);
            if unchanged == Some(&current) {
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

pub(crate) struct Index(Mutex<Connection>, bool, Option<IndexReaders>);

struct IndexReaders {
    foreground: ReadConnection,
    search: ReadConnection,
    results: Mutex<SearchCache>,
}

#[derive(Default)]
struct SearchCache {
    version: i64,
    overlays: String,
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
        query: &str,
        limit: usize,
        scope: SearchScope<'_>,
    ) -> Option<&mut [CachedHit]> {
        if self.version != version || self.overlays != overlays {
            self.recent.clear();
            self.version = version;
            self.overlays = overlays.to_owned();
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

impl Index {
    pub fn temporary() -> Self {
        let mut conn = Connection::open_in_memory().expect("open temporary index");
        conn.progress_handler(1000, Some(arco_agent_api::blocking::cancelled))
            .expect("set index cancellation");
        conn.execute_batch(SCHEMA)
            .expect("initialize temporary index");
        initialize_search(&mut conn).expect("initialize title index");
        Self(Mutex::new(conn), true, None)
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
        for name in INDEX_FILES {
            let path = root.join(name);
            if let Ok(metadata) = fs::symlink_metadata(&path)
                && (metadata.file_type().is_symlink()
                    || fs::canonicalize(&path).map_err(internal)?
                        != fs::canonicalize(root).map_err(internal)?.join(name))
            {
                return Err(internal("Index file redirects outside its location"));
            }
        }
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
        ))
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

    pub fn get(&self, id: &str) -> Result<Option<ThreadSummary>> {
        get(&self.0.lock().unwrap(), id)
    }

    /// Durable summary for a thread without an in-memory session.
    pub fn get_catalog(&self, id: &str) -> Result<Option<ThreadSummary>> {
        get_summary(&self.foreground(), id, CATALOG_SUMMARY)
    }

    pub fn lookup_catalog(&self, ids: &[String]) -> Result<Vec<ThreadSummary>> {
        let conn = self.foreground();
        let mut stmt = conn
            .prepare_cached(&format!(
                "SELECT {CATALOG_SUMMARY} FROM {JOIN}
             WHERE t.id IN (SELECT value FROM json_each(?1)) AND {VISIBLE_HISTORY}
             ORDER BY t.updated DESC, t.id"
            ))
            .map_err(internal)?;
        collect(&mut stmt, [json(&ids)?], row_summary)
    }

    #[cfg(feature = "codex")]
    pub fn history_mark(&self, id: &str) -> Result<Option<String>> {
        self.foreground()
            .query_row("SELECT mark FROM threads WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .optional()
            .map(Option::flatten)
            .map_err(internal)
    }

    #[cfg(feature = "codex")]
    pub(crate) fn forget_cli_options(&self, agent: &str) -> Result<()> {
        // A profile's thread IDs are prefixed by its exact agent ID and a colon.
        self.0
            .lock()
            .unwrap()
            .execute(
                "DELETE FROM thread_options WHERE thread >= ?1 AND thread < ?2",
                params![format!("{agent}:"), format!("{agent};")],
            )
            .map_err(internal)?;
        Ok(())
    }

    /// The options a thread's live session last reported, shown while no agent runs for it.
    pub(crate) fn thread_options(&self, id: &str) -> Result<Option<StoredThreadOptions>> {
        let conn = self.foreground();
        let data: Option<String> = conn
            .query_row(
                "SELECT options FROM thread_options WHERE thread=?1",
                [id],
                |row| row.get(0),
            )
            .optional()
            .map_err(internal)?;
        Ok(data.and_then(|data| {
            match serde_json::from_str::<StoredThreadOptionsValue>(&data).ok()? {
                StoredThreadOptionsValue::Versioned(options) => Some(options),
                StoredThreadOptionsValue::Unversioned(options) => Some(StoredThreadOptions {
                    version: None,
                    options,
                }),
            }
        }))
    }

    /// Records the options a thread's session reported. An empty list is kept: the agent said it
    /// has no options, which must not fall back to an older cached set.
    pub(crate) fn set_thread_options(
        &self,
        id: &str,
        version: Option<String>,
        options: &[arco_proto::ConfigOption],
    ) -> Result<()> {
        self.0
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO thread_options(thread,options) VALUES (?1,?2)
                 ON CONFLICT(thread) DO UPDATE SET options=excluded.options
                 WHERE options<>excluded.options",
                params![
                    id,
                    json(&StoredThreadOptions {
                        version,
                        options: options.to_vec()
                    })?
                ],
            )
            .map_err(internal)?;
        Ok(())
    }

    /// Same root scope as the unfiltered, non-archived desktop thread list.
    /// Count IDs only when the desktop explicitly requests coverage.
    pub(crate) fn root_coverage(
        &self,
        overlays: &str,
        members: &std::collections::HashSet<String>,
    ) -> Result<(u64, u64)> {
        let conn = self.foreground();
        let mut query = conn
            .prepare_cached(&format!(
                "WITH overlay AS MATERIALIZED (SELECT key,value FROM json_each(?1))
             SELECT t.id FROM {JOIN} LEFT JOIN overlay o ON o.key=t.id
             WHERE l.parent IS NULL AND t.internal=0 AND {VISIBLE_HISTORY}
               AND NOT ({CATALOG_STUB}) AND NOT ({EFFECTIVE_ARCHIVED})
               AND NOT coalesce(o.value->>'deleted',0)"
            ))
            .map_err(internal)?;
        let mut rows = query.query([overlays]).map_err(internal)?;
        let (mut managed, mut visible) = (0, 0);
        while let Some(row) = rows.next().map_err(internal)? {
            visible += 1;
            if members.contains(&row.get::<_, String>(0).map_err(internal)?) {
                managed += 1;
            }
        }
        Ok((managed, visible))
    }

    pub fn projects(&self, overlays: &str) -> Result<Vec<ProjectActivity>> {
        let conn = self.0.lock().unwrap();
        let mut stmt = conn
            .prepare_cached(&format!(
                "WITH overlay AS MATERIALIZED (SELECT key, value FROM json_each(?1)),
                    project_threads AS (
                SELECT t.cwd, t.updated, l.child IS NULL AND t.internal=0
                    AND NOT ({EFFECTIVE_ARCHIVED}) AS root
                FROM threads t LEFT JOIN links l ON l.child=t.id
                LEFT JOIN overlay o ON o.key=t.id
                WHERE t.cwd IS NOT NULL AND {VISIBLE_HISTORY}
                  AND NOT coalesce(o.value->>'deleted', 0)
            )
            SELECT cwd, count(*), max(updated), count(*) FILTER (WHERE root),
                   max(updated) FILTER (WHERE root) FROM project_threads GROUP BY cwd",
            ))
            .map_err(internal)?;
        collect(&mut stmt, [overlays], |row| {
            Ok(ProjectActivity {
                path: row.get(0)?,
                thread_count: row.get(1)?,
                last_activity_at: row.get(2)?,
                root_thread_count: row.get(3)?,
                last_root_activity_at: row.get(4)?,
            })
        })
    }

    pub fn list(
        &self,
        filter: &Filter<'_>,
        limit: usize,
        overlays: &str,
    ) -> Result<Vec<ThreadSummary>> {
        let conn = self.0.lock().unwrap();
        let mut stmt = conn.prepare_cached(&format!(
            "WITH f AS (SELECT ?1 AS v), overlay AS MATERIALIZED (SELECT key, value FROM json_each(?2))
             SELECT {SUMMARY} FROM {JOIN} CROSS JOIN f LEFT JOIN overlay o ON o.key=t.id
             WHERE (f.v->>'archived' OR NOT ({EFFECTIVE_ARCHIVED}))
               AND (f.v->>'cwd' IS NULL OR t.cwd=f.v->>'cwd')
               AND (f.v->>'agents' IS NULL OR t.agent IN (SELECT value FROM json_each(f.v,'$.agents')))
               AND (f.v->>'sources' IS NULL OR t.source IN (SELECT value FROM json_each(f.v,'$.sources')))
               AND (t.internal=0 OR f.v->>'include_internal' OR f.v->>'parent' IS NOT NULL
                    OR 'exec' IN (SELECT value FROM json_each(f.v,'$.sources')))
               AND {VISIBLE_HISTORY}
               AND NOT coalesce(o.value->>'deleted', 0)
               AND (NOT {CATALOG_STUB} OR f.v->>'include_internal')
               AND (CASE WHEN f.v->>'parent' IS NOT NULL THEN l.parent=f.v->>'parent'
                    ELSE f.v->>'children' OR l.parent IS NULL END)
               AND (f.v->>'cursor' IS NULL OR t.updated < f.v->>'$.cursor[0]'
                    OR (t.updated=f.v->>'$.cursor[0]' AND t.id>f.v->>'$.cursor[1]'))
             ORDER BY t.updated DESC, t.id LIMIT ?3"
        )).map_err(internal)?;
        collect(
            &mut stmt,
            params![json(filter)?, overlays, limit as i64],
            row_summary,
        )
    }

    pub fn sync_deepseek_archive(&self, archived: &HashSet<String>) -> Result<Vec<ThreadSummary>> {
        let mut conn = self.0.lock().unwrap();
        cancellable_transaction(&mut conn, |tx| {
            let rows = {
                let mut stmt = tx
                    .prepare_cached("SELECT id, archived FROM threads WHERE agent='deepseek'")
                    .map_err(internal)?;
                collect(&mut stmt, [], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
                })?
            };
            let mut changed = Vec::new();
            for (id, was_archived) in rows {
                arco_agent_api::blocking::check()?;
                let is_archived = archived.contains(id.strip_prefix("deepseek:").unwrap_or(&id));
                if is_archived == was_archived {
                    continue;
                }
                tx.execute(
                "UPDATE threads SET archived=?2, summary=json_set(summary,'$.archived',json(?3)) WHERE id=?1",
                params![id, is_archived, if is_archived { "true" } else { "false" }],
            ).map_err(internal)?;
                if let Some(summary) = get(tx, &id)? {
                    changed.push(summary);
                }
            }
            Ok(changed)
        })
    }

    pub fn marks(&self, agent: &str) -> Result<Vec<Mark>> {
        let conn = self.0.lock().unwrap();
        let mut stmt = conn
            .prepare_cached("SELECT id, mark, indexed FROM threads WHERE agent=?1")
            .map_err(internal)?;
        collect(&mut stmt, [agent], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
    }

    #[cfg(test)]
    pub fn mark(
        &self,
        thread: &ThreadSummary,
        hint: Option<&str>,
        mark: &str,
        title: &str,
    ) -> Result<Changes> {
        self.change(thread, Some((hint, mark)), None, title)
    }

    /// Records listed metadata for many threads in one transaction; nothing is kept if it fails.
    pub fn mark_many(&self, marks: &[NativeMark]) -> Result<Changes> {
        self.batch(|tx| {
            let mut relinks = Relinks::default();
            for mark in marks {
                let native = Some((mark.hint.as_deref(), mark.mark.as_str()));
                self.write(tx, &mark.thread, native, None, &mark.title, &mut relinks)?;
            }
            relinks.finish(tx, self.1)
        })
    }

    /// Replaces the indexed transcripts of many threads in one transaction.
    pub fn index_histories(&self, histories: &[IndexedHistory]) -> Result<Changes> {
        self.batch(|tx| {
            let mut relinks = Relinks::default();
            for history in histories {
                let usage =
                    (history.usage != arco_proto::ThreadUsage::default()).then_some(&history.usage);
                let projection = Some((Some(history.mark.as_str()), &history.projection, usage));
                let title = &history.title;
                self.write(tx, &history.thread, None, projection, title, &mut relinks)?;
            }
            relinks.finish(tx, self.1)
        })
    }

    #[cfg(test)]
    pub fn index(
        &self,
        thread: &ThreadSummary,
        mark: Option<&str>,
        projection: &Projection,
        title: &str,
    ) -> Result<Changes> {
        self.change(thread, None, Some((mark, projection, None)), title)
    }

    pub(crate) fn index_live(
        &self,
        thread: &ThreadSummary,
        delta: &crate::live_index::Delta,
        title: &str,
    ) -> Result<Changes> {
        self.batch(|tx| {
            let mut relinks = Relinks::default();
            self.write(tx, thread, None, None, title, &mut relinks)?;
            let id = &thread.id;
            patch_messages(tx, id, delta)?;
            if delta.replace || !delta.call_ids.is_empty() {
                patch_calls(tx, id, delta, &mut relinks)?;
            }
            relinks.finish(tx, self.1)
        })
    }

    #[cfg(test)]
    pub fn index_history(
        &self,
        thread: &ThreadSummary,
        mark: &str,
        projection: &Projection,
        usage: &arco_proto::ThreadUsage,
        title: &str,
    ) -> Result<Changes> {
        let usage = (*usage != arco_proto::ThreadUsage::default()).then_some(usage);
        self.change(thread, None, Some((Some(mark), projection, usage)), title)
    }

    pub fn history_usage(&self, id: &str) -> Result<Option<arco_proto::ThreadUsage>> {
        let conn = self.foreground();
        stored_history_usage(&conn, id)
    }

    pub fn remember_history_usage(
        &self,
        id: &str,
        usage: arco_proto::ThreadUsage,
    ) -> Result<arco_proto::ThreadUsage> {
        let conn = self.0.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO thread_usage SELECT id,?2 FROM threads WHERE id=?1",
            params![id, json(&usage)?],
        )
        .map_err(internal)?;
        Ok(stored_history_usage(&conn, id)?.unwrap_or(usage))
    }

    pub fn attached(&self, thread: &ThreadSummary, title: &str) -> Result<()> {
        self.change(thread, None, None, title).map(drop)
    }

    fn change(
        &self,
        thread: &ThreadSummary,
        native: Option<(Option<&str>, &str)>,
        projection: Option<(Option<&str>, &Projection, Option<&arco_proto::ThreadUsage>)>,
        title: &str,
    ) -> Result<Changes> {
        self.batch(|tx| {
            let mut relinks = Relinks::default();
            self.write(tx, thread, native, projection, title, &mut relinks)?;
            relinks.finish(tx, self.1)
        })
    }

    fn batch<T>(&self, work: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        arco_agent_api::blocking::check()?;
        let mut conn = self.0.lock().unwrap();
        arco_agent_api::blocking::check()?;
        cancellable_transaction(&mut conn, work)
    }

    fn write(
        &self,
        tx: &Transaction<'_>,
        thread: &ThreadSummary,
        native: Option<(Option<&str>, &str)>,
        projection: Option<(Option<&str>, &Projection, Option<&arco_proto::ThreadUsage>)>,
        title: &str,
        relinks: &mut Relinks,
    ) -> Result<()> {
        let old = get(tx, &thread.id)?;
        if !relinks.written.contains_key(&thread.id) {
            let link = parent(tx, &thread.id).map_err(internal)?;
            relinks
                .written
                .insert(thread.id.clone(), (old.clone(), link, false));
        }
        relinks.pending.insert(thread.id.clone());
        let chosen = match (&old, native, projection) {
            (Some(old), Some(_), _) if old.live => old,
            (Some(old), None, Some(_)) => old,
            _ => thread,
        };
        let deepseek = old
            .as_ref()
            .filter(|old| thread.agent_id == "deepseek" && old.archived != chosen.archived)
            .map(|old| {
                let mut summary = chosen.clone();
                summary.archived = old.archived;
                summary
            });
        let chosen = deepseek.as_ref().unwrap_or(chosen);
        let new_calls = projection
            .filter(|(mark, _, _)| mark.is_none() || !chosen.live)
            .map(|(_, projection, _)| call_rows(&projection.calls))
            .transpose()?;
        // Re-projecting an unchanged transcript leaves every link as it was; skipping the relink
        // keeps bulk reindexing from rescanning all possible children of each parent. A workspace
        // file a call fed to a child is read again when that child relinks itself; rereading it
        // for every parent reindex made the rebuild as slow as before.
        let calls_changed = match &new_calls {
            Some(rows) => *rows != stored_call_rows(tx, &thread.id)?,
            None => false,
        };
        if calls_changed
            || old
                .as_ref()
                .is_none_or(|old| old.created_at != chosen.created_at)
        {
            relinks.pending.extend(dependents(tx, &thread.id)?);
        }
        let internal_flag = chosen.source != ThreadSource::Arco
            && (classified(chosen)
                || (chosen.live && (classified(thread) || old.as_ref().is_some_and(classified))));
        save(tx, chosen, internal_flag)?;
        if native.is_none() && projection.is_none() {
            if thread.live {
                tx.execute(
                    "INSERT OR REPLACE INTO attached VALUES (?1,?2)",
                    params![thread.id, json(thread)?],
                )
                .map_err(internal)?;
            } else {
                tx.execute("DELETE FROM attached WHERE id=?1", [&thread.id])
                    .map_err(internal)?;
            }
        }
        if let Some((hint, mark)) = native {
            tx.execute(
                "UPDATE threads SET hint=?2, mark=?3 WHERE id=?1",
                params![thread.id, hint, mark],
            )
            .map_err(internal)?;
        }
        if let Some((mark, projection, usage)) = projection
            && (mark.is_none() || !chosen.live)
        {
            tx.execute(
                "UPDATE threads SET prompt=?2, indexed=?3 WHERE id=?1",
                params![thread.id, projection.prompt, mark],
            )
            .map_err(internal)?;
            replace_messages(tx, &thread.id, &projection.messages)?;
            if let Some(usage) = usage {
                tx.execute(
                    "INSERT OR REPLACE INTO thread_usage VALUES (?1,?2)",
                    params![thread.id, json(usage)?],
                )
                .map_err(internal)?;
            }
            if let Some(rows) = new_calls.as_ref().filter(|_| calls_changed) {
                tx.execute("DELETE FROM calls WHERE parent=?1", [&thread.id])
                    .map_err(internal)?;
                tx.execute("DELETE FROM call_sessions WHERE parent=?1", [&thread.id])
                    .map_err(internal)?;
                for (key, target, evidence) in &rows.calls {
                    arco_agent_api::blocking::check()?;
                    tx.execute(
                        "INSERT INTO calls VALUES (?1,?2,?3,?4)",
                        params![thread.id, key, target, evidence],
                    )
                    .map_err(internal)?;
                }
                for (child, key) in &rows.sessions {
                    arco_agent_api::blocking::check()?;
                    tx.execute(
                        "INSERT OR IGNORE INTO call_sessions VALUES (?1,?2,?3)",
                        params![child, thread.id, key],
                    )
                    .map_err(internal)?;
                }
                relinks.pending.extend(dependents(tx, &thread.id)?);
            }
        }
        if calls_changed {
            relinks.written.get_mut(&thread.id).unwrap().2 = true;
        }
        set_title(tx, &thread.id, title)
    }

    pub fn remove(&self, ids: Vec<String>) -> Result<Changes> {
        let mut conn = self.0.lock().unwrap();
        cancellable_transaction(&mut conn, |tx| {
            let mut changes = Changes::default();
            let mut affected = HashSet::new();
            let mut published = HashSet::new();
            for id in ids {
                arco_agent_api::blocking::check()?;
                if get(tx, &id)?.is_some_and(|summary| summary.live) {
                    continue;
                }
                affected.extend(dependents(tx, &id)?);
                published.extend(
                    parent(tx, &id)
                        .map_err(internal)?
                        .map(|value| value.thread_id),
                );
                delete_thread_messages(tx, &id)?;
                for sql in [
                    "DELETE FROM threads WHERE id=?1",
                    "DELETE FROM calls WHERE parent=?1",
                    "DELETE FROM call_sessions WHERE parent=?1",
                    "DELETE FROM links WHERE child=?1 OR parent=?1",
                    "DELETE FROM thread_options WHERE thread=?1",
                    "DELETE FROM thread_usage WHERE thread=?1",
                ] {
                    tx.execute(sql, [&id]).map_err(internal)?;
                }
                changes.removed.push(id);
            }
            for id in affected {
                arco_agent_api::blocking::check()?;
                relink(tx, &id, &mut published, self.1).map_err(internal)?;
            }
            for id in published {
                arco_agent_api::blocking::check()?;
                changes.upserted.extend(get(tx, &id)?);
            }
            Ok(changes)
        })
    }

    pub fn created_in_arco(&self) -> Result<Vec<String>> {
        let conn = self.0.lock().unwrap();
        let mut stmt = conn
            .prepare_cached("SELECT id FROM threads WHERE source='arco'")
            .map_err(internal)?;
        collect(&mut stmt, [], |row| row.get(0))
    }

    pub fn links(&self) -> Result<Vec<(String, ThreadParent)>> {
        let conn = self.0.lock().unwrap();
        let mut stmt = conn
            .prepare_cached("SELECT child, data FROM links ORDER BY child")
            .map_err(internal)?;
        collect(&mut stmt, [], |row| Ok((row.get(0)?, decode(row, 1)?)))
    }

    pub fn rename(&self, id: &str, title: &str) -> Result<()> {
        let mut conn = self.0.lock().unwrap();
        let tx = conn.transaction().map_err(internal)?;
        set_title(&tx, id, title)?;
        tx.commit().map_err(internal)
    }

    pub fn children(&self, id: &str) -> Result<Vec<(String, ThreadParent)>> {
        let conn = self.foreground();
        let mut stmt = conn
            .prepare_cached("SELECT child, data FROM links WHERE parent=?1 ORDER BY child")
            .map_err(internal)?;
        collect(&mut stmt, [id], |row| Ok((row.get(0)?, decode(row, 1)?)))
    }

    pub fn search(
        &self,
        query: &str,
        limit: usize,
        overlays: &str,
        scope: SearchScope<'_>,
        mut visible: impl FnMut(&ThreadSummary) -> bool,
    ) -> Result<Vec<SearchHit>> {
        let Some(expression) = match_expression(query) else {
            return Ok(Vec::new());
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as i64);
        let reader = self
            .2
            .as_ref()
            .and_then(|readers| readers.search.connection());
        arco_agent_api::blocking::check()?;
        let guard = reader.unwrap_or(&self.0).lock().unwrap();
        arco_agent_api::blocking::check()?;
        // Ranking and excerpts must see the same WAL snapshot, even after the
        // ranking cursor reaches SQLITE_DONE and a writer reuses a row id.
        let conn = guard.unchecked_transaction().map_err(internal)?;
        // data_version is meaningful only on the same dedicated reader. Never
        // cache on the fallback writer (its own commits do not bump that value).
        let cache = if reader.is_some()
            && overlays.len() <= 256 * 1024
            && query.len() <= 1024
            && limit <= 100
        {
            self.2.as_ref().and_then(|r| {
                conn.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))
                    .ok()
                    .map(|v| (&r.results, v))
            })
        } else {
            None
        };
        // Rank once for scrolling. Only hydrate the requested prefix.
        let ranked = if scope.interactive && !scope.titles_only && cache.is_some() {
            limit.max(100)
        } else {
            limit
        };
        if let Some((store, version)) = cache {
            let mut results = store.lock().unwrap();
            if let Some(hits) = results.lookup(version, overlays, query, limit, scope) {
                let count = limit.min(hits.len());
                let page = &mut hits[..count];
                if page.iter().all(|h| visible(&h.thread)) {
                    let pending: Vec<_> = page
                        .iter()
                        .filter(|h| h.snippet.is_empty())
                        .map(|h| h.row_id)
                        .collect();
                    if !pending.is_empty() {
                        let mut snippets =
                            search_snippets(&conn, &expression, &pending, scope.titles_only)?;
                        for hit in page.iter_mut().filter(|h| h.snippet.is_empty()) {
                            hit.snippet = snippets
                                .remove(&hit.row_id)
                                .ok_or_else(|| internal("Missing cached excerpt"))?;
                        }
                    }
                    return Ok(page.iter().map(CachedHit::to_hit).collect());
                }
            }
        }
        let summary = if reader.is_some() {
            // Core overlays the live status after the WAL read completes.
            CATALOG_SUMMARY
        } else {
            SUMMARY
        };
        // A title is unique and has a negative rowid. One grouping pass keeps
        // its score and the best body hit. SQLite takes the bare row_id from
        // the sole min() aggregate. Use that same body for the snippet and jump.
        // Only inspect title text after reduction, never once per matching message.
        // Reading messages.thread would load the entire FTS content row for
        // every match, including multi-megabyte bodies. Resolve ownership from
        // the live map or the disjoint, indexed durable ranges instead.
        let candidates = if scope.titles_only {
            "best AS (
                SELECT -rowid AS owner, rowid AS row_id, NULL AS body_score, rowid AS title_id,
                       bm25(search_titles, 3.0) AS title_score
                FROM search_titles WHERE search_titles MATCH ?1
             )"
        } else {
            "hits AS MATERIALIZED (
                SELECT CASE WHEN messages.rowid<0 THEN -messages.rowid
                    ELSE coalesce((SELECT t.rowid FROM live_messages m JOIN threads t ON t.id=m.thread WHERE m.row_id=messages.rowid),
                        (SELECT rowid FROM threads WHERE last_message>=messages.rowid AND first_message<=messages.rowid
                         ORDER BY last_message LIMIT 1)) END AS owner,
                    messages.rowid AS row_id, bm25(messages, 0.0, 3.0, 1.0) AS score
                FROM messages WHERE messages MATCH ?1
             ), best AS (
                SELECT owner, row_id, min(score) FILTER (WHERE row_id>0) AS body_score,
                       sum(row_id) FILTER (WHERE row_id<0) AS title_id,
                       sum(score) FILTER (WHERE row_id<0) AS title_score
                FROM hits GROUP BY owner
             )"
        };
        let mut stmt = conn
            .prepare_cached(&format!(
                "WITH overlay AS MATERIALIZED (SELECT key, value FROM json_each(?2)), {candidates}
             SELECT {summary}, coalesce(targets.row_id,best.title_id), targets.item
             FROM best JOIN threads t ON t.rowid=best.owner
             LEFT JOIN message_items targets ON targets.row_id=best.row_id
             LEFT JOIN messages title_hit ON title_hit.rowid=best.title_id
             LEFT JOIN links l ON l.child=t.id
             LEFT JOIN overlay o ON o.key=t.id
             WHERE (?3 IS NULL OR t.agent=?3) AND (?4 IS NULL OR l.parent=?4)
             AND (?6 OR ((t.internal=0 OR ?4 IS NOT NULL) AND NOT {CATALOG_STUB}))
             AND {VISIBLE_HISTORY}
             AND NOT coalesce(o.value->>'deleted', 0)
             ORDER BY CASE
                WHEN best.title_id IS NULL THEN 5
                WHEN trim(title_hit.title)=?7 COLLATE NOCASE THEN 0
                WHEN instr(lower(trim(title_hit.title)),?7)=1 THEN
                  CASE WHEN substr(trim(title_hit.title),length(?7)+1,1) GLOB '[A-Za-z0-9]' THEN 3 ELSE 1 END
                WHEN instr(lower(title_hit.title),?7)>1
                  AND substr(title_hit.title,instr(lower(title_hit.title),?7)-1,1) NOT GLOB '[A-Za-z0-9]'
                  AND substr(title_hit.title,instr(lower(title_hit.title),?7)+length(?7),1) NOT GLOB '[A-Za-z0-9]' THEN 2
                ELSE 4 END,
                coalesce(best.title_score,best.body_score) * (1.0 + {RECENCY_MS}.0 / ({RECENCY_MS}.0 + max(0, ?5 - t.updated)))
                 * (CASE WHEN {EFFECTIVE_ARCHIVED} THEN {ARCHIVED_WEIGHT} ELSE 1.0 END),
                 t.updated DESC, t.id LIMIT ?8"
            ))
            .map_err(internal)?;
        let mut rows = stmt
            .query(params![
                &expression,
                overlays,
                scope.agent,
                scope.parent,
                now,
                scope.include_internal,
                tokenize(query.trim().trim_matches('"')).to_ascii_lowercase(),
                // Keep pulling until K visible rows when visibility is decided in Rust.
                if scope.post_filter { -1 } else { ranked as i64 }
            ])
            .map_err(internal)?;
        let mut hits = Vec::new();
        let mut ids = Vec::new();
        let mut filtered = false;
        while hits.len() < ranked {
            let Some(row) = rows.next().map_err(internal)? else {
                break;
            };
            let thread = row_summary(row).map_err(internal)?;
            if visible(&thread) {
                ids.push(row.get(4).map_err(internal)?);
                hits.push(SearchHit {
                    thread,
                    item_id: row.get(5).map_err(internal)?,
                    snippet: String::new(),
                });
            } else {
                filtered = true;
            }
        }
        drop(rows);
        let page = &ids[..limit.min(ids.len())];
        let mut snippets = search_snippets(&conn, &expression, page, scope.titles_only)?;
        for (hit, id) in hits.iter_mut().zip(page) {
            hit.snippet = snippets
                .remove(id)
                .ok_or_else(|| internal("Missing search excerpt"))?;
        }
        // A filtered result is incomplete for clients with wider visibility.
        if !filtered && let Some((store, _)) = cache {
            store
                .lock()
                .unwrap()
                .remember(query, ranked, scope, &hits, &ids);
        }
        hits.truncate(limit);
        Ok(hits)
    }
}

fn search_snippets(
    conn: &Connection,
    expression: &str,
    ids: &[i64],
    titles: bool,
) -> Result<HashMap<i64, String>> {
    let mut snippets = HashMap::with_capacity(ids.len());
    if ids.is_empty() {
        return Ok(snippets);
    }
    arco_agent_api::blocking::check()?;
    let table = if titles { "search_titles" } else { "messages" };
    // Unary + is intentional. A plain rowid IN causes SQLite to restart
    // the prefix vocabulary scan once per result. For exact tokens and
    // very small pages, direct seeks avoid walking a long posting list.
    let batch = ids.len() > 2 && expression.contains("\"*");
    let filter = if batch {
        "+rowid IN (SELECT value FROM json_each(?2))"
    } else {
        "rowid=?2"
    };
    let mut stmt = conn
        .prepare_cached(&format!(
            "SELECT rowid,snippet({table},-1,char(2),char(3),' … ',24)
         FROM {table} WHERE {table} MATCH ?1 AND {filter}"
        ))
        .map_err(internal)?;
    let mut add = |row: &Row<'_>| -> rusqlite::Result<()> {
        let snippet: String = row.get(1)?;
        snippets.insert(
            row.get(0)?,
            merge_adjacent_marks(&snippet.replace('\u{1}', ""))
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('\u{2}', "<mark>")
                .replace('\u{3}', "</mark>"),
        );
        Ok(())
    };
    if batch {
        let mut rows = stmt
            .query(params![
                expression,
                serde_json::to_string(ids).map_err(internal)?
            ])
            .map_err(internal)?;
        while let Some(row) = rows.next().map_err(internal)? {
            add(row).map_err(internal)?;
        }
    } else {
        for id in ids {
            stmt.query_row(params![expression, id], &mut add)
                .map_err(internal)?;
        }
    }
    if snippets.len() != ids.len() {
        return Err(internal("Incomplete search excerpts"));
    }
    Ok(snippets)
}

fn stored_history_usage(conn: &Connection, id: &str) -> Result<Option<arco_proto::ThreadUsage>> {
    conn.query_row(
        "SELECT usage FROM thread_usage WHERE thread=?1",
        [id],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .map_err(internal)?
    .map(|value| serde_json::from_str(&value).map_err(internal))
    .transpose()
}

fn cancellable_transaction<T>(
    conn: &mut Connection,
    work: impl FnOnce(&Transaction<'_>) -> Result<T>,
) -> Result<T> {
    arco_agent_api::blocking::check()?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(internal)?;
    let result = work(&tx).and_then(|value| {
        arco_agent_api::blocking::check()?;
        tx.execute_batch("COMMIT").map_err(internal)?;
        Ok(value)
    });
    if tx.is_autocommit() {
        drop(tx);
    } else {
        // Cancellation must not interrupt the rollback that releases this connection.
        arco_agent_api::blocking::Cancellation::default()
            .scope(|| tx.rollback())
            .map_err(internal)?;
    }
    result
}

pub(crate) fn classified(thread: &ThreadSummary) -> bool {
    let agent = if crate::registry::is_codex_profile(&thread.agent_id) {
        "codex"
    } else {
        &thread.agent_id
    };
    thread.internal
        || session_is_internal(
            agent,
            thread.source,
            thread.origin.as_deref(),
            &thread.title,
            thread.preview.as_deref(),
        )
}

fn save(conn: &Connection, thread: &ThreadSummary, internal_flag: bool) -> Result<()> {
    let mut summary = thread.clone();
    summary.internal = internal_flag;
    // Live/active/error states are ephemeral to the current run and live in the `attached` table.
    summary.live = false;
    summary.status = ThreadStatus::Idle;
    summary.unseen_failure_id = None;
    summary.parent = None;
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

/// The `calls` and `call_sessions` rows one parent's projection stores, in a stable order.
#[derive(PartialEq, Eq)]
struct CallRows {
    calls: Vec<(String, Option<String>, String)>,
    sessions: Vec<(String, String)>,
}

fn call_rows(calls: &[Call]) -> Result<CallRows> {
    let mut rows = CallRows {
        calls: Vec::new(),
        sessions: Vec::new(),
    };
    for call in calls {
        arco_agent_api::blocking::check()?;
        let evidence = json(call)?;
        let targets = call.targets.iter().map(|target| Some(target.as_str()));
        for target in call
            .targets
            .is_empty()
            .then_some(None)
            .into_iter()
            .chain(targets)
        {
            let prefix = target.unwrap_or_default();
            let key = format!("{prefix}:{}", call.id);
            rows.sessions.extend(
                call.ids
                    .iter()
                    .map(|child| (format!("{prefix}:{child}"), key.clone())),
            );
            rows.calls
                .push((key, target.map(str::to_owned), evidence.clone()));
        }
    }
    rows.calls.sort();
    rows.sessions.sort();
    rows.sessions.dedup();
    Ok(rows)
}

fn stored_call_rows(conn: &Connection, parent: &str) -> Result<CallRows> {
    let mut calls = conn
        .prepare_cached("SELECT call, target, evidence FROM calls WHERE parent=?1")
        .map_err(internal)?;
    let mut calls = collect(&mut calls, [parent], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })?;
    let mut sessions = conn
        .prepare_cached("SELECT child, call FROM call_sessions WHERE parent=?1")
        .map_err(internal)?;
    let mut sessions = collect(&mut sessions, [parent], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    calls.sort();
    sessions.sort();
    Ok(CallRows { calls, sessions })
}

// Visit the old and new evidence of one call. An ambiguous link can become
// unique when a call disappears, so looking up already linked children alone
// would leave missing links. The predicates mirror links::score.
const CALL_DEPENDENTS: &str = "
    SELECT t.id FROM json_each(?2,'$.ids') entry CROSS JOIN threads t
        WHERE ':' || lower(substr(t.id,instr(t.id,':')+1)) = ':' || lower(entry.value)
    UNION SELECT id FROM threads WHERE hint=?1
    UNION SELECT id FROM threads WHERE agent=?3 AND source IN ('exec','unknown')
        AND summary->>'createdAt' >= coalesce(?2->>'start', -9223372036854775808)
    UNION SELECT id FROM threads WHERE agent=?3 AND source IN ('exec','unknown')
        AND summary->>'createdAt' IS NULL
    UNION SELECT id FROM threads WHERE ?3 IS NULL AND ?2->>'launch'
        AND source IN ('exec','unknown')
        AND summary->>'createdAt' BETWEEN ?2->>'start' AND (?2->>'start') + ?4";

fn patch_calls(
    conn: &Connection,
    id: &str,
    delta: &crate::live_index::Delta,
    relinks: &mut Relinks,
) -> Result<()> {
    let new = call_rows(&delta.calls)?;
    let old = if delta.replace {
        stored_call_rows(conn, id)?.calls
    } else {
        let mut lookup = conn
            .prepare_cached(
                "SELECT call,target,evidence FROM calls WHERE parent=?1 AND evidence->>'id'=?2",
            )
            .map_err(internal)?;
        let mut rows = Vec::new();
        for call in &delta.call_ids {
            rows.extend(collect(&mut lookup, params![id, call], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?);
        }
        rows.sort();
        rows
    };
    if old == new.calls {
        return Ok(());
    }
    if delta.replace {
        relinks.pending.extend(dependents(conn, id)?);
        relinks.written.get_mut(id).unwrap().2 = true;
    } else {
        let mut children = conn.prepare_cached(CALL_DEPENDENTS).map_err(internal)?;
        for (_, target, evidence) in old.iter().chain(&new.calls) {
            relinks.pending.extend(collect(
                &mut children,
                params![id, evidence, target, links::LAUNCH_WINDOW],
                |row| row.get::<_, String>(0),
            )?);
        }
    }
    for (key, ..) in old {
        arco_agent_api::blocking::check()?;
        for sql in [
            "DELETE FROM call_sessions WHERE parent=?1 AND call=?2",
            "DELETE FROM calls WHERE parent=?1 AND call=?2",
        ] {
            conn.prepare_cached(sql)
                .map_err(internal)?
                .execute(params![id, key])
                .map_err(internal)?;
        }
    }
    for (key, target, evidence) in new.calls {
        arco_agent_api::blocking::check()?;
        conn.prepare_cached("INSERT INTO calls VALUES (?1,?2,?3,?4)")
            .map_err(internal)?
            .execute(params![id, key, target, evidence])
            .map_err(internal)?;
    }
    for (child, key) in new.sessions {
        arco_agent_api::blocking::check()?;
        conn.prepare_cached("INSERT INTO call_sessions VALUES (?1,?2,?3)")
            .map_err(internal)?
            .execute(params![child, id, key])
            .map_err(internal)?;
    }
    if delta.replace {
        relinks.pending.extend(dependents(conn, id)?);
    }
    Ok(())
}

/// Threads whose link may change when the calls of thread `?1` change. A call never links a
/// child created before the call started, so a target's children start at its earliest call
/// (a call without a start counts as 0). The launch window is walked from the parent's calls,
/// so each call is one `threads_created` range lookup.
const DEPENDENTS: &str = "SELECT child FROM links WHERE parent=?1 UNION
    SELECT id FROM threads WHERE hint=?1 UNION
    SELECT child FROM call_sessions WHERE parent=?1 UNION
    SELECT t.id FROM threads t JOIN call_sessions s
      ON s.child=':' || lower(substr(t.id,instr(t.id,':')+1))
      WHERE s.parent=?1 AND s.child LIKE ':%' UNION
    SELECT t.id FROM (SELECT target, min(coalesce(evidence->>'start', 0)) AS start
        FROM calls WHERE parent=?1 AND target IS NOT NULL GROUP BY target) c
      JOIN threads t ON t.agent=c.target WHERE t.source IN ('exec','unknown')
      AND coalesce(t.summary->>'createdAt' >= c.start, 1) UNION
    SELECT t.id FROM calls c CROSS JOIN threads t
      WHERE c.parent=?1 AND c.target IS NULL AND c.evidence->>'launch'
      AND t.source IN ('exec','unknown')
      AND t.summary->>'createdAt' BETWEEN c.evidence->>'start'
      AND c.evidence->>'start' + ?2";

/// Calls that may have launched thread `?1`: aimed at its agent (`?2`), at its hinted parent
/// (`?3`), naming its untyped id (`?4`), or starting at most `?6` ms before it was created
/// (`?5`). One indexed lookup per kind; a single OR made SQLite visit every untargeted call and
/// parse its evidence for each relinked child.
const LINK_CANDIDATES: &str = "SELECT DISTINCT c.parent,c.evidence FROM (
      SELECT rowid FROM calls WHERE target=?2
      UNION SELECT rowid FROM calls WHERE target IS NOT NULL AND parent=?3
      UNION SELECT c.rowid FROM call_sessions s
        JOIN calls c ON c.parent=s.parent AND c.call=s.call
        WHERE s.child=?4 AND c.target IS NULL
      UNION SELECT rowid FROM calls WHERE target IS NULL AND evidence->>'launch'
        AND evidence->>'start' BETWEEN ?5 - ?6 AND ?5
    ) m JOIN calls c ON c.rowid=m.rowid JOIN threads p ON p.id=c.parent
    WHERE c.parent<>?1";

fn dependents(conn: &Connection, id: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare_cached(DEPENDENTS).map_err(internal)?;
    collect(&mut stmt, params![id, links::LAUNCH_WINDOW], |row| {
        row.get(0)
    })
}

fn relink(
    tx: &Transaction<'_>,
    id: &str,
    changed: &mut HashSet<String>,
    workspace_reads: bool,
) -> rusqlite::Result<()> {
    let Some((summary, hint, prompt)) = tx
        .query_row(
            "SELECT t.summary,h.id,t.prompt,t.internal FROM threads t
             LEFT JOIN threads h ON h.id=t.hint AND h.id<>t.id WHERE t.id=?1",
            [id],
            |row| {
                let mut summary = decode::<ThreadSummary>(row, 0)?;
                summary.internal = row.get(3)?;
                Ok((
                    summary,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(());
    };
    let old = parent(tx, id)?;
    let untyped = format!(":{}", summary.native_id.to_ascii_lowercase());
    let known_exact: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM call_sessions WHERE child IN (?1,?2))",
        params![id, untyped],
        |row| row.get(0),
    )?;
    let matching = if known_exact || hint.is_some() || links::eligible(&summary) {
        let mut stmt = tx.prepare_cached(LINK_CANDIDATES)?;
        let calls = stmt.query_map(
            params![
                id,
                summary.agent_id,
                hint,
                untyped,
                summary.created_at,
                links::LAUNCH_WINDOW
            ],
            |row| Ok((row.get::<_, String>(0)?, decode::<Call>(row, 1)?)),
        )?;
        let mut best = links::Matcher::new(&summary, hint.as_deref(), prompt.as_deref());
        for call in calls {
            let (parent, call) = call?;
            best.consider_with_workspace_reads(parent, &call, workspace_reads);
        }
        best.finish()
    } else {
        None
    };
    let mut ancestor = matching.as_ref().map(|link| link.thread_id.clone());
    let mut visited = HashSet::from([id.to_owned()]);
    let mut cycle = false;
    while let Some(next) = ancestor {
        if !visited.insert(next.clone()) {
            cycle = true;
            break;
        }
        ancestor = parent(tx, &next)?.map(|link| link.thread_id);
    }
    let matching = matching.filter(|_| !cycle);
    if old != matching {
        changed.insert(id.into());
        changed.extend(old.map(|link| link.thread_id));
        if let Some(link) = matching {
            let data = serde_json::to_string(&link)
                .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
            tx.execute(
                "INSERT OR REPLACE INTO links VALUES (?1,?2,?3)",
                params![id, link.thread_id, data],
            )?;
            changed.insert(link.thread_id);
        } else {
            tx.execute("DELETE FROM links WHERE child=?1", [id])?;
        }
    }
    Ok(())
}

fn message_range(conn: &Connection, id: &str) -> Result<Option<(i64, i64)>> {
    conn.query_row(
        "SELECT first_message, last_message FROM threads WHERE id=?1",
        [id],
        |row| {
            Ok(row
                .get::<_, Option<i64>>(0)?
                .zip(row.get::<_, Option<i64>>(1)?))
        },
    )
    .optional()
    .map(Option::flatten)
    .map_err(internal)
}

fn delete_message_range(conn: &Connection, (first, last): (i64, i64)) -> Result<()> {
    conn.execute(
        "DELETE FROM messages WHERE rowid BETWEEN ?1 AND ?2",
        [first, last],
    )
    .map_err(internal)?;
    conn.execute(
        "DELETE FROM message_items WHERE row_id BETWEEN ?1 AND ?2",
        [first, last],
    )
    .map_err(internal)?;
    Ok(())
}

/// Deletes a thread's title and message rows; runs before its `threads` row goes.
fn delete_thread_messages(conn: &Connection, id: &str) -> Result<()> {
    clear_live_messages(conn, id)?;
    if let Some(range) = message_range(conn, id)? {
        delete_message_range(conn, range)?;
    }
    conn.execute(
        "DELETE FROM search_titles WHERE rowid=(SELECT -rowid FROM threads WHERE id=?1)",
        [id],
    )
    .map_err(internal)?;
    conn.execute(
        "DELETE FROM messages WHERE rowid=(SELECT -rowid FROM threads WHERE id=?1)",
        [id],
    )
    .map_err(internal)?;
    Ok(())
}

fn last_message_id(conn: &Connection) -> Result<i64> {
    conn.query_row(
        "SELECT max(0, coalesce((SELECT max(rowid) FROM messages),0),
                coalesce((SELECT max(row_id) FROM message_items),0))",
        [],
        |row| row.get(0),
    )
    .map_err(internal)
}

fn replace_messages(conn: &Connection, id: &str, messages: &[IndexedMessage]) -> Result<()> {
    clear_live_messages(conn, id)?;
    if let Some(range) = message_range(conn, id)? {
        delete_message_range(conn, range)?;
    }
    let last = last_message_id(conn)?;
    let mut insert_message = conn
        .prepare_cached("INSERT INTO messages(rowid,thread,body) VALUES (?1,?2,?3)")
        .map_err(internal)?;
    let mut insert_item = conn
        .prepare_cached("INSERT INTO message_items(row_id,item) VALUES (?1,?2)")
        .map_err(internal)?;
    let mut text = String::new();
    let mut row_id = last;
    for message in messages {
        row_id += 1;
        tokenize_into(&message.text, &mut text);
        arco_agent_api::blocking::check()?;
        insert_message
            .execute(params![row_id, id, text])
            .map_err(internal)?;
        insert_item
            .execute(params![row_id, message.item_id])
            .map_err(internal)?;
    }
    let range = (row_id > last).then_some((last + 1, row_id));
    conn.execute(
        "UPDATE threads SET first_message=?2, last_message=?3 WHERE id=?1",
        params![id, range.map(|range| range.0), range.map(|range| range.1)],
    )
    .map_err(internal)?;
    Ok(())
}

fn patch_messages(conn: &Connection, id: &str, delta: &crate::live_index::Delta) -> Result<()> {
    let durable = message_range(conn, id)?;
    if delta.replace {
        clear_live_messages(conn, id)?;
        if let Some(range) = durable {
            delete_message_range(conn, range)?;
        }
    } else if let Some((first, last)) = durable {
        // A partially loaded timeline must preserve the unread prefix.
        conn.execute(
            "INSERT INTO live_messages SELECT row_id,?1,item FROM message_items
             WHERE row_id BETWEEN ?2 AND ?3",
            params![id, first, last],
        )
        .map_err(internal)?;
    }
    if let Some(prompt) = &delta.prompt {
        conn.execute(
            "UPDATE threads SET prompt=CASE WHEN ?3 THEN coalesce(prompt,?2) ELSE ?2 END WHERE id=?1",
            params![id, prompt, delta.partial],
        ).map_err(internal)?;
    }
    if delta.seed || durable.is_some() {
        conn.execute(
            "UPDATE threads SET first_message=NULL,last_message=NULL,indexed=NULL WHERE id=?1",
            [id],
        )
        .map_err(internal)?;
    } else {
        conn.execute(
            "UPDATE threads SET indexed=NULL WHERE id=?1 AND indexed IS NOT NULL",
            [id],
        )
        .map_err(internal)?;
    }
    let mut encoded = String::new();
    let mut row = last_message_id(conn)?;
    for message in &delta.messages {
        arco_agent_api::blocking::check()?;
        if !delta.replace {
            for sql in [
                "DELETE FROM messages WHERE rowid IN (SELECT row_id FROM live_messages WHERE thread=?1 AND item=?2)",
                "DELETE FROM message_items WHERE row_id IN (SELECT row_id FROM live_messages WHERE thread=?1 AND item=?2)",
                "DELETE FROM live_messages WHERE thread=?1 AND item=?2",
            ] {
                conn.prepare_cached(sql)
                    .map_err(internal)?
                    .execute(params![id, message.item_id])
                    .map_err(internal)?;
            }
        }
        if message.text.trim().is_empty() {
            continue;
        }
        tokenize_into(&message.text, &mut encoded);
        row += 1;
        conn.prepare_cached("INSERT INTO messages(rowid,thread,body) VALUES (?1,?2,?3)")
            .map_err(internal)?
            .execute(params![row, id, encoded])
            .map_err(internal)?;
        conn.prepare_cached("INSERT INTO message_items(row_id,item) VALUES (?1,?2)")
            .map_err(internal)?
            .execute(params![row, message.item_id])
            .map_err(internal)?;
        conn.prepare_cached("INSERT INTO live_messages VALUES (?1,?2,?3)")
            .map_err(internal)?
            .execute(params![row, id, message.item_id])
            .map_err(internal)?;
    }
    Ok(())
}

fn clear_live_messages(conn: &Connection, id: &str) -> Result<()> {
    for sql in [
        "DELETE FROM messages WHERE rowid IN (SELECT row_id FROM live_messages WHERE thread=?1)",
        "DELETE FROM message_items WHERE row_id IN (SELECT row_id FROM live_messages WHERE thread=?1)",
        "DELETE FROM live_messages WHERE thread=?1",
    ] {
        conn.prepare_cached(sql)
            .map_err(internal)?
            .execute([id])
            .map_err(internal)?;
    }
    Ok(())
}

fn set_title(conn: &Connection, id: &str, title: &str) -> Result<()> {
    let row: i64 = conn
        .query_row("SELECT -rowid FROM threads WHERE id=?1", [id], |row| {
            row.get(0)
        })
        .map_err(internal)?;
    let title = tokenize(title);
    let old: Option<String> = conn
        .query_row("SELECT title FROM messages WHERE rowid=?1", [row], |row| {
            row.get(0)
        })
        .optional()
        .map_err(internal)?;
    if old.as_ref() != Some(&title) {
        conn.execute(
            "INSERT OR REPLACE INTO search_titles(rowid,title) VALUES (?1,substr(?2,1,?3))",
            params![row, title, TITLE_PREVIEW_CHARS],
        )
        .map_err(internal)?;
        conn.execute(
            "INSERT OR REPLACE INTO messages(rowid,thread,title) VALUES (?1,?2,?3)",
            params![row, id, title],
        )
        .map_err(internal)?;
    }
    Ok(())
}

const RECENCY_MS: i64 = 14 * 24 * 60 * 60 * 1000;
const ARCHIVED_WEIGHT: &str = "0.5";

/// Every term must match, each from the start of a word, so results follow typing. Quoted text
/// is one exact phrase. CJK text is indexed per character and needs no prefix.
fn match_expression(query: &str) -> Option<String> {
    let mut terms: Vec<(String, bool)> = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for character in query.chars() {
        if character == '"' || (character.is_whitespace() && !quoted) {
            if !current.is_empty() {
                terms.push((std::mem::take(&mut current), quoted));
            }
            if character == '"' {
                quoted = !quoted;
            }
        } else {
            current.push(character);
        }
    }
    let open_phrase = quoted && !current.is_empty();
    if !current.is_empty() {
        terms.push((current, quoted));
    }
    terms.retain(|(text, _)| text.chars().any(char::is_alphanumeric));
    let last = terms.len().checked_sub(1)?;
    let parts: Vec<String> = terms
        .iter()
        .enumerate()
        .map(|(index, (text, quoted))| {
            let phrase = format!("\"{}\"", tokenize(text).replace('"', "\"\""));
            let typing = !quoted || (index == last && open_phrase);
            let word_end = text
                .chars()
                .last()
                .is_some_and(|character| character.is_alphanumeric() && !is_cjk(character));
            if typing && word_end {
                format!("{phrase}*")
            } else {
                phrase
            }
        })
        .collect();
    Some(parts.join(" AND "))
}

fn is_cjk(character: char) -> bool {
    matches!(character as u32, 0x3040..=0x30ff | 0x3400..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af)
}

fn tokenize(text: &str) -> String {
    let mut result = String::new();
    tokenize_into(text, &mut result);
    result
}

fn tokenize_into(text: &str, result: &mut String) {
    result.clear();
    result.reserve(text.len());
    for (index, character) in text.chars().enumerate() {
        if index % 1024 == 0 && arco_agent_api::blocking::cancelled() {
            result.clear();
            return;
        }
        let cjk = is_cjk(character);
        if cjk {
            result.push('\u{1}');
        }
        result.push(if matches!(character, '\u{1}'..='\u{3}') {
            ' '
        } else {
            character
        });
        if cjk {
            result.push('\u{1}');
        }
    }
}

/// FTS marks each matched token on its own, so a phrase typed as several words comes back as
/// separate marks with only spaces or CJK joiners between them. Joins those runs into one mark.
fn merge_adjacent_marks(snippet: &str) -> String {
    let mut merged = String::with_capacity(snippet.len());
    let mut rest = snippet;
    while let Some(end) = rest.find('\u{3}') {
        merged.push_str(&rest[..end]);
        let after = &rest[end + '\u{3}'.len_utf8()..];
        let gap = after.len() - after.trim_start_matches([' ', '\u{1}']).len();
        if after[gap..].starts_with('\u{2}') {
            merged.push_str(&after[..gap]);
            rest = &after[gap + '\u{2}'.len_utf8()..];
        } else {
            merged.push('\u{3}');
            rest = after;
        }
    }
    merged.push_str(rest);
    merged
}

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
mod tests {
    use super::*;
    use arco_proto::ThreadSource;

    const EVERYTHING: SearchScope<'static> = SearchScope {
        agent: None,
        parent: None,
        include_internal: true,
        titles_only: false,
        interactive: false,
        post_filter: true,
    };

    #[test]
    fn thread_option_reports_certify_versions_without_rewriting_unversioned_rows() {
        let root = tempfile::tempdir().unwrap();
        let index = Index::open(root.path()).unwrap();
        let legacy = r#"[{"id":"serviceTier","name":"Speed","category":"other","currentValue":"ultrafast","choices":[{"name":"Ultra fast","value":"ultrafast"}]}]"#;
        index
            .0
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO thread_options VALUES (?1,?2)",
                params!["codex:legacy", legacy],
            )
            .unwrap();
        let stored = index.thread_options("codex:legacy").unwrap().unwrap();
        assert!(stored.version.is_none());
        assert_eq!(stored.options[0].current_value, "ultrafast");
        assert_eq!(
            index
                .foreground()
                .query_row(
                    "SELECT options FROM thread_options WHERE thread=?1",
                    ["codex:legacy"],
                    |row| row.get::<_, String>(0),
                )
                .unwrap(),
            legacy
        );
        let version = Some("0.175.0 arco/current".into());
        index
            .set_thread_options("codex:legacy", version.clone(), &stored.options)
            .unwrap();
        let stored = index.thread_options("codex:legacy").unwrap().unwrap();
        assert_eq!(stored.version, version);
        assert_eq!(stored.options[0].choices[0].value, "ultrafast");
        index
            .set_thread_options("codex:empty", version.clone(), &[])
            .unwrap();
        drop(index);
        let reopened = Index::open(root.path()).unwrap();
        let stored = reopened.thread_options("codex:empty").unwrap().unwrap();
        assert_eq!(stored.version, version);
        assert!(stored.options.is_empty());
    }

    #[test]
    fn cancellation_during_replacement_rolls_back_text_targets_usage_and_indexed_mark() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let index = Index::temporary();
        let thread = crate::service::summary(
            "codex",
            arco_agent_api::SessionRecord {
                native_id: "cancel-replacement".into(),
                title: "Original".into(),
                preview: None,
                cwd: None,
                created_at: None,
                updated_at: 10,
                source: ThreadSource::Cli,
                origin: None,
                model: None,
                resumable: true,
                parent_native_id: None,
                internal: false,
            },
        );
        let projection = |prefix: &str| Projection {
            messages: (0..4)
                .map(|index| IndexedMessage {
                    item_id: format!("{prefix}:{index}"),
                    text: format!("{prefix} wording {index}"),
                })
                .collect(),
            ..Projection::default()
        };
        let usage = arco_proto::ThreadUsage {
            total: Some(arco_proto::TokenUsage {
                output: Some(7),
                ..Default::default()
            }),
            ..Default::default()
        };
        index
            .mark(&thread, None, "native-mark", "Original")
            .unwrap();
        index
            .index_history(
                &thread,
                "old-indexed",
                &projection("beforebody"),
                &usage,
                "Original",
            )
            .unwrap();
        let old_marks = index.marks("codex").unwrap();
        let old_summary = index.get(&thread.id).unwrap();
        let old_usage = index.history_usage(&thread.id).unwrap();
        let token = arco_agent_api::blocking::Cancellation::default();
        let cancelled = token.clone();
        let inserted = Arc::new(AtomicUsize::new(0));
        let seen = inserted.clone();
        index
            .0
            .lock()
            .unwrap()
            .update_hook(Some(
                move |action: rusqlite::hooks::Action, _: &str, table: &str, _: i64| {
                    if action == rusqlite::hooks::Action::SQLITE_INSERT && table == "message_items"
                    {
                        seen.fetch_add(1, Ordering::Relaxed);
                        cancelled.cancel();
                    }
                },
            ))
            .unwrap();
        let next_usage = arco_proto::ThreadUsage {
            total: Some(arco_proto::TokenUsage {
                output: Some(99),
                ..Default::default()
            }),
            ..Default::default()
        };
        let result = token.scope(|| {
            index.index_history(
                &thread,
                "cancelled-indexed",
                &projection("replacement"),
                &next_usage,
                "Changed",
            )
        });
        assert!(result.is_err());
        assert_eq!(
            inserted.load(Ordering::Relaxed),
            1,
            "cancel only after one actual new mapping was written"
        );
        index
            .0
            .lock()
            .unwrap()
            .update_hook(None::<fn(rusqlite::hooks::Action, &str, &str, i64)>)
            .unwrap();
        assert_eq!(index.marks("codex").unwrap(), old_marks);
        assert_eq!(index.get(&thread.id).unwrap(), old_summary);
        assert_eq!(index.history_usage(&thread.id).unwrap(), old_usage);
        assert!(
            index
                .search("replacement", 10, "{}", EVERYTHING, |_| true)
                .unwrap()
                .is_empty()
        );
        let hits = index
            .search("beforebody", 10, "{}", EVERYTHING, |_| true)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits.iter().all(|hit| {
            hit.item_id
                .as_ref()
                .is_some_and(|id| id.starts_with("beforebody:"))
        }));
        let conn = index.0.lock().unwrap();
        assert!(conn.is_autocommit());
        assert_eq!(
            conn.query_row("SELECT count(*) FROM message_items", [], |row| row
                .get::<_, u32>(0))
                .unwrap(),
            4
        );
        assert_eq!(range_rows(&conn, &thread.id), 4);
        assert_eq!(conn.query_row("SELECT count(*) FROM messages WHERE thread=?1 AND rowid>0 AND body LIKE '%beforebody%'", [&thread.id], |row| row.get::<_, u32>(0)).unwrap(), 4);
        drop(conn);
        index
            .index_history(
                &thread,
                "next-indexed",
                &projection("next"),
                &usage,
                "Original",
            )
            .unwrap();
        assert_eq!(
            index.marks("codex").unwrap()[0].2.as_deref(),
            Some("next-indexed")
        );
    }

    #[tokio::test]
    async fn cancellation_interrupts_a_running_sqlite_step_and_keeps_connection_reusable() {
        let index = std::sync::Arc::new(Index::temporary());
        let worker_index = index.clone();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (ended_tx, ended_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(arco_agent_api::blocking::run(
            "test.sqlite-step",
            move || {
                let mut conn = worker_index.0.lock().unwrap();
                let mut started = Some(started_tx);
                conn.progress_handler(
                    1000,
                    Some(move || {
                        if let Some(started) = started.take() {
                            let _ = started.send(());
                        }
                        arco_agent_api::blocking::cancelled()
                    }),
                )
                .map_err(internal)?;
                let result = conn.query_row("WITH RECURSIVE work(n) AS (VALUES(0) UNION ALL SELECT n+1 FROM work WHERE n<1000000000) SELECT sum(n) FROM work", [], |row| row.get::<_, i64>(0));
                let code = result
                    .as_ref()
                    .err()
                    .and_then(|error| error.sqlite_error_code());
                let _ = ended_tx.send(code);
                result.map_err(internal)
            },
        ));
        tokio::time::timeout(Duration::from_secs(5), started_rx)
            .await
            .unwrap()
            .unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        let code = tokio::time::timeout(Duration::from_secs(5), ended_rx)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(code, Some(rusqlite::ErrorCode::OperationInterrupted));
        let mut conn = index.0.lock().unwrap();
        assert!(conn.is_autocommit());
        assert_eq!(conn.query_row("WITH RECURSIVE work(n) AS (VALUES(0) UNION ALL SELECT n+1 FROM work WHERE n<10000) SELECT sum(n) FROM work", [], |row| row.get::<_, i64>(0)).unwrap(), 50005000);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        tx.execute("INSERT INTO thread_usage VALUES('after-cancel','{}')", [])
            .unwrap();
        tx.commit().unwrap();
        assert!(conn.is_autocommit());
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM thread_usage WHERE thread='after-cancel'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
    }

    #[test]
    fn wal_foreground_reads_use_the_committed_snapshot_during_a_write() {
        let root = tempfile::tempdir().unwrap();
        let index = Index::open(root.path()).unwrap();
        let thread = crate::service::summary(
            "codex",
            arco_agent_api::SessionRecord {
                native_id: "wal-search".into(),
                title: "Committed needle".into(),
                source: ThreadSource::Cli,
                preview: None,
                cwd: None,
                created_at: None,
                updated_at: 1,
                origin: None,
                model: None,
                resumable: true,
                parent_native_id: None,
                internal: false,
            },
        );
        index.mark(&thread, None, "initial", &thread.title).unwrap();
        std::thread::scope(|scope| {
            let mut writer = index.0.lock().unwrap();
            let tx = writer
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            tx.execute(
                "UPDATE messages SET title='uncommitted' WHERE thread=?1",
                [&thread.id],
            )
            .unwrap();
            tx.execute(
                "UPDATE threads SET summary=json_set(summary,'$.title','uncommitted'), mark='uncommitted' WHERE id=?1",
                [&thread.id],
            )
            .unwrap();
            let (send, read) = std::sync::mpsc::channel();
            let index = &index;
            let id = &thread.id;
            scope.spawn(move || {
                let hits = index
                    .search("needle", 1, "{}", EVERYTHING, |_| true)
                    .unwrap();
                let summary = index.get_catalog(id).unwrap().unwrap();
                let children = index.children(id).unwrap();
                let options = index.thread_options(id).unwrap();
                let usage = index.history_usage(id).unwrap();
                #[cfg(feature = "codex")]
                assert_eq!(index.history_mark(id).unwrap().as_deref(), Some("initial"));
                assert_eq!(summary.title, "Committed needle");
                let _ = send.send((hits, children, options, usage));
            });
            let result = read.recv_timeout(Duration::from_secs(5));
            drop(tx);
            drop(writer);
            let (hits, children, options, usage) =
                result.expect("read must complete while the writer holds its lock");
            assert_eq!(hits[0].thread.id, thread.id);
            assert!(children.is_empty());
            assert!(options.is_none());
            assert!(usage.is_none());
        });
    }

    #[test]
    fn current_generation_leaves_legacy_index_and_user_state_untouched() {
        let root = tempfile::tempdir().unwrap();
        let names = [
            "index.db",
            "index.db-wal",
            "index.db-shm",
            "index.db-journal",
            "config.json",
            "state.json",
        ];
        let snapshots: Vec<_> = names
            .iter()
            .map(|name| {
                let bytes = format!("preserved {name}; not a SQLite database").into_bytes();
                fs::write(root.path().join(name), &bytes).unwrap();
                (*name, bytes)
            })
            .collect();
        let index = Index::open(root.path()).unwrap();
        assert!(root.path().join(INDEX_FILE).is_file());
        assert!(index.list(&Filter::default(), 10, "{}").unwrap().is_empty());
        assert!(
            index
                .search("preserved", 10, "{}", EVERYTHING, |_| true)
                .unwrap()
                .is_empty()
        );
        drop(index);
        for (name, bytes) in snapshots {
            assert_eq!(fs::read(root.path().join(name)).unwrap(), bytes);
        }
    }

    #[test]
    fn excludes_legacy_codex_web_and_remote_stubs_from_lists_and_search() {
        let root = tempfile::tempdir().unwrap();
        let index = Index::open(root.path()).unwrap();
        let put = |agent: &str, id: &str, source: ThreadSource, origin: Option<&str>| {
            let summary = crate::service::summary(
                agent,
                arco_agent_api::SessionRecord {
                    native_id: id.into(),
                    title: format!("History {id}"),
                    preview: None,
                    cwd: None,
                    created_at: None,
                    updated_at: 100,
                    source,
                    origin: origin.map(str::to_owned),
                    model: None,
                    resumable: origin.is_none(),
                    parent_native_id: None,
                    internal: false,
                },
            );
            index.mark(&summary, None, id, &summary.title).unwrap();
        };
        put("codex", "local-quick", ThreadSource::Desktop, None);
        put(
            "codex-0123456789abcdef",
            "profile-web",
            ThreadSource::Cloud,
            None,
        );
        put(
            "codex-0123456789abcdef",
            "profile-remote",
            ThreadSource::Desktop,
            Some("Codex desktop catalog (remote)"),
        );
        put(
            "codex-0123456789abcdeg",
            "custom-cloud",
            ThreadSource::Cloud,
            None,
        );
        put("antigravity", "coding-cloud", ThreadSource::Cloud, None);
        put(
            "codex",
            "local-catalog",
            ThreadSource::Desktop,
            Some("Codex desktop catalog (local)"),
        );
        put(
            "codex",
            "cloud-stub",
            ThreadSource::Cloud,
            Some("Codex desktop catalog (cloud)"),
        );
        put(
            "codex",
            "remote-stub",
            ThreadSource::Desktop,
            Some("Codex desktop catalog (remote)"),
        );
        put(
            "codex",
            "web-thread",
            ThreadSource::Unknown,
            Some("chatgpt"),
        );

        let default_ids: Vec<_> = index
            .list(&Filter::default(), 50, "{}")
            .unwrap()
            .into_iter()
            .map(|t| t.native_id)
            .collect();
        assert_eq!(
            default_ids,
            vec!["coding-cloud", "custom-cloud", "local-quick"]
        );

        let cloud_sources = [ThreadSource::Cloud];
        let cloud_ids: Vec<_> = index
            .list(
                &Filter {
                    sources: Some(&cloud_sources),
                    include_internal: true,
                    ..Default::default()
                },
                50,
                "{}",
            )
            .unwrap()
            .into_iter()
            .map(|t| t.native_id)
            .collect();
        assert_eq!(cloud_ids, vec!["coding-cloud", "custom-cloud"]);

        let all_ids: Vec<_> = index
            .list(
                &Filter {
                    include_internal: true,
                    ..Default::default()
                },
                50,
                "{}",
            )
            .unwrap()
            .into_iter()
            .map(|t| t.native_id)
            .collect();
        assert_eq!(
            all_ids,
            vec![
                "coding-cloud",
                "custom-cloud",
                "local-catalog",
                "local-quick"
            ]
        );

        let mut search_ids: Vec<_> = index
            .search("History", 50, "{}", EVERYTHING, |_| true)
            .unwrap()
            .into_iter()
            .map(|hit| hit.thread.native_id)
            .collect();
        search_ids.sort();
        assert_eq!(search_ids, all_ids);
    }

    #[test]
    fn current_generation_reopens_committed_idle_snapshots_and_item_ids() {
        let root = tempfile::tempdir().unwrap();
        let index = Index::open(root.path()).unwrap();
        let mut thread = crate::service::summary(
            "codex",
            arco_agent_api::SessionRecord {
                native_id: "current".into(),
                title: "Current conversation".into(),
                preview: None,
                cwd: None,
                created_at: None,
                updated_at: 42,
                source: ThreadSource::Cli,
                origin: None,
                model: None,
                resumable: true,
                parent_native_id: None,
                internal: false,
            },
        );
        index
            .index(
                &thread,
                Some("current-mark"),
                &Projection {
                    messages: vec![IndexedMessage {
                        item_id: "current:item".into(),
                        text: "retained needle".into(),
                    }],
                    ..Projection::default()
                },
                &thread.title,
            )
            .unwrap();
        thread.status = ThreadStatus::Running;
        thread.live = true;
        index.attached(&thread, &thread.title).unwrap();
        assert_eq!(
            index.get(&thread.id).unwrap().unwrap().status,
            ThreadStatus::Running
        );
        drop(index);
        let reopened = Index::open(root.path()).unwrap();
        let loaded = reopened.get(&thread.id).unwrap().unwrap();
        assert_eq!(loaded.status, ThreadStatus::Idle);
        assert!(!loaded.live);
        assert_eq!(
            reopened.marks("codex").unwrap(),
            [(thread.id, None, Some("current-mark".into()))]
        );
        let hits = reopened
            .search("needle", 10, "{}", EVERYTHING, |_| true)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].item_id.as_deref(), Some("current:item"));
    }

    #[test]
    fn corrupt_current_generation_is_rebuilt_without_touching_legacy_files() {
        let root = tempfile::tempdir().unwrap();
        let legacy = b"preserved legacy index";
        fs::write(root.path().join("index.db"), legacy).unwrap();
        fs::write(root.path().join(INDEX_FILE), b"not a SQLite database").unwrap();
        let index = Index::open(root.path()).unwrap();
        assert!(index.list(&Filter::default(), 10, "{}").unwrap().is_empty());
        drop(index);
        let reopened = Connection::open(root.path().join(INDEX_FILE)).unwrap();
        assert_eq!(
            reopened
                .query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
        assert_eq!(fs::read(root.path().join("index.db")).unwrap(), legacy);
    }

    #[test]
    fn reopening_current_generation_performs_no_data_reconciliation() {
        let root = tempfile::tempdir().unwrap();
        let index = Index::open(root.path()).unwrap();
        {
            let conn = index.0.lock().unwrap();
            conn.execute_batch(
                "INSERT INTO message_items VALUES (99,'retained-item');
                 INSERT INTO thread_options VALUES ('orphan','[]');
                 INSERT INTO thread_usage VALUES ('orphan','{}');
                 CREATE TRIGGER no_item_reconcile BEFORE DELETE ON message_items BEGIN
                     SELECT RAISE(ABORT,'startup must not reconcile item mappings'); END;
                 CREATE TRIGGER no_options_reconcile BEFORE DELETE ON thread_options BEGIN
                     SELECT RAISE(ABORT,'startup must not reconcile remembered options'); END;
                 CREATE TRIGGER no_usage_reconcile BEFORE DELETE ON thread_usage BEGIN
                     SELECT RAISE(ABORT,'startup must not reconcile remembered usage'); END;
                 CREATE TRIGGER no_marks_reconcile BEFORE UPDATE ON threads BEGIN
                     SELECT RAISE(ABORT,'startup must not reconcile thread marks'); END;",
            )
            .unwrap();
        }
        drop(index);
        let reopened = Index::open(root.path()).unwrap();
        let conn = reopened.0.lock().unwrap();
        assert_eq!(conn.total_changes(), 0);
        assert_eq!(
            conn.query_row(
                "SELECT item FROM message_items WHERE row_id=99",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "retained-item"
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM thread_options", [], |row| row
                .get::<_, u32>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM thread_usage", [], |row| row
                .get::<_, u32>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn builds_match_expressions_for_typing() {
        let cjk = |text: &str| format!("\"{}\"", tokenize(text));
        assert_eq!(match_expression("timel").as_deref(), Some("\"timel\"*"));
        assert_eq!(
            match_expression("scroll  jitter").as_deref(),
            Some("\"scroll\"* AND \"jitter\"*")
        );
        assert_eq!(
            match_expression("\"exact phrase\" next").as_deref(),
            Some("\"exact phrase\" AND \"next\"*")
        );
        assert_eq!(
            match_expression("\"open phras").as_deref(),
            Some("\"open phras\"*")
        );
        assert_eq!(
            match_expression("滚动").as_deref(),
            Some(cjk("滚动").as_str())
        );
        assert_eq!(
            match_expression("滚动 bar").as_deref(),
            Some(format!("{} AND \"bar\"*", cjk("滚动")).as_str())
        );
        assert_eq!(
            match_expression("say \"hi\"").as_deref(),
            Some("\"say\"* AND \"hi\"")
        );
        assert_eq!(match_expression("  -- ").as_deref(), None);
    }

    #[test]
    fn search_matches_prefixes_all_terms_and_returns_the_message() {
        let root = tempfile::tempdir().unwrap();
        let index = Index::open(root.path()).unwrap();
        let make = |native: &str, title: &str, updated: i64| {
            crate::service::summary(
                "codex",
                arco_agent_api::SessionRecord {
                    native_id: native.into(),
                    title: title.into(),
                    preview: None,
                    cwd: None,
                    created_at: None,
                    updated_at: updated,
                    source: ThreadSource::Cli,
                    origin: None,
                    model: None,
                    resumable: true,
                    parent_native_id: None,
                    internal: false,
                },
            )
        };
        let message = |item: &str, text: &str| IndexedMessage {
            item_id: item.into(),
            text: text.into(),
        };
        let first = make("first", "Unrelated title", 10);
        index
            .index(
                &first,
                Some("m"),
                &Projection {
                    messages: vec![
                        message("first:a", "The timeline jitters at the bottom"),
                        message("first:b", "滚动条在抖动"),
                    ],
                    ..Projection::default()
                },
                &first.title,
            )
            .unwrap();
        let second = make("second", "Timeline notes", 20);
        index
            .index(
                &second,
                Some("m"),
                &Projection {
                    messages: vec![message("second:a", "Nothing about scrolling timelines")],
                    ..Projection::default()
                },
                &second.title,
            )
            .unwrap();
        let search = |query: &str| {
            index
                .search(query, 10, "{}", EVERYTHING, |_| true)
                .unwrap()
                .into_iter()
                .map(|hit| (hit.thread.id, hit.item_id))
                .collect::<Vec<_>>()
        };

        assert_eq!(
            search("timel"),
            [
                ("codex:second".to_string(), Some("second:a".to_string())),
                ("codex:first".to_string(), Some("first:a".to_string())),
            ]
        );
        assert_eq!(
            search("bott jitt"),
            [("codex:first".to_string(), Some("first:a".to_string()))]
        );
        assert!(search("bottom scrolling").is_empty());
        assert_eq!(
            search("抖动"),
            [("codex:first".to_string(), Some("first:b".to_string()))]
        );
        assert!(search("\"bottom timeline\"").is_empty());
        // The concrete title must outrank newer conversations that repeat the
        // word in a log. Keep the original body target even on a title hit.
        for (id, title, body, updated) in [
            ("setup", "nas的设置", "配置 NAS 服务器", 1),
            ("noise", "Check CI", &"NAS ".repeat(40)[..], i64::MAX / 2),
            ("exact", "NAS", "Other", 1),
            ("prefix", "nasty", "Other", 100),
            ("inside", "配置 NAS 服务器", "Other", 1),
        ] {
            let t = make(id, title, updated);
            index
                .index(
                    &t,
                    Some("m"),
                    &Projection {
                        messages: vec![message(id, body)],
                        ..Projection::default()
                    },
                    title,
                )
                .unwrap();
        }
        let interactive = SearchScope {
            interactive: true,
            post_filter: false,
            ..EVERYTHING
        };
        let preview = index
            .search(
                "Nas",
                5,
                "{}",
                SearchScope {
                    titles_only: true,
                    ..interactive
                },
                |_| true,
            )
            .unwrap();
        assert_eq!(preview.len(), 4);
        assert_eq!(preview[0].thread.native_id, "exact");
        assert!(
            preview
                .iter()
                .all(|h| h.item_id.is_none() && h.snippet.contains("<mark>"))
        );
        let page = index.search("Nas", 1, "{}", interactive, |_| true).unwrap();
        assert_eq!(page.len(), 1);
        {
            let cache = index.2.as_ref().unwrap().results.lock().unwrap();
            let ranked = &cache.recent.front().unwrap().hits;
            assert_eq!(ranked.len(), 5);
            assert!(ranked[1..].iter().all(|hit| hit.snippet.is_empty()));
        }
        let hits = index.search("Nas", 5, "{}", EVERYTHING, |_| true).unwrap();
        assert_eq!(
            hits.iter()
                .map(|h| h.thread.native_id.as_str())
                .collect::<Vec<_>>(),
            ["exact", "setup", "inside", "prefix", "noise"]
        );
        assert_eq!(
            index
                .search("Nas", 5, "{}", EVERYTHING, |t| t.native_id != "exact")
                .unwrap()[0]
                .thread
                .native_id,
            "setup"
        );
        assert_eq!(
            index.search("Nas", 5, "{}", EVERYTHING, |_| true).unwrap()[0]
                .thread
                .native_id,
            "exact"
        );
        index.rename("codex:exact", "Other title").unwrap();
        assert_eq!(
            index.search("Nas", 5, "{}", EVERYTHING, |_| true).unwrap()[0]
                .thread
                .native_id,
            "setup"
        );
        assert_eq!(hits[0].item_id, None);
        assert!(hits.iter().all(|h| h.snippet.contains("<mark>")));
        let preview = index
            .search(
                "Nas",
                5,
                "{}",
                SearchScope {
                    titles_only: true,
                    ..interactive
                },
                |_| true,
            )
            .unwrap();
        assert_eq!(preview.len(), 3);
        assert!(preview.iter().all(|h| h.thread.native_id != "exact"));
        assert_eq!(hits[1].item_id.as_deref(), Some("setup"));
        assert!(hits[1].snippet.contains("<mark>NAS</mark>"));
        assert_eq!(
            index
                .search("nas", 1, "{}", EVERYTHING, |t| t.native_id != "exact")
                .unwrap()[0]
                .thread
                .native_id,
            "setup"
        );
        assert!(!search("\"nas\"").iter().any(|(id, _)| id == "codex:prefix"));
    }

    #[test]
    fn reindexing_unchanged_calls_keeps_links_without_relinking_children() {
        let index = Index::temporary();
        let make = |native: &str, source: ThreadSource, created: i64| {
            crate::service::summary(
                "codex",
                arco_agent_api::SessionRecord {
                    native_id: native.into(),
                    title: native.into(),
                    preview: None,
                    cwd: None,
                    created_at: Some(created),
                    updated_at: created,
                    source,
                    origin: None,
                    model: None,
                    resumable: true,
                    parent_native_id: None,
                    internal: false,
                },
            )
        };
        let parent = make("parent", ThreadSource::Cli, 10);
        let child = make("child", ThreadSource::Exec, 20);
        index.mark(&child, None, "child-mark", "child").unwrap();
        let call: Call = serde_json::from_value(serde_json::json!({
            "id": "spawn", "targets": ["codex"], "ids": ["child"],
            "command": "codex exec", "cwd": null, "start": 15, "end": null
        }))
        .unwrap();
        let projection = |calls: Vec<Call>| Projection {
            calls,
            ..Projection::default()
        };
        index
            .index(
                &parent,
                Some("p1"),
                &projection(vec![call.clone()]),
                "parent",
            )
            .unwrap();
        let linked = || {
            index
                .links()
                .unwrap()
                .into_iter()
                .map(|(child, link)| (child, link.thread_id))
                .collect::<Vec<_>>()
        };
        assert_eq!(linked(), [("codex:child".into(), "codex:parent".into())]);

        let changes = index
            .index(
                &parent,
                Some("p2"),
                &projection(vec![call.clone()]),
                "parent",
            )
            .unwrap();
        assert!(
            changes
                .upserted
                .iter()
                .all(|thread| thread.id != "codex:child")
        );
        assert_eq!(linked(), [("codex:child".into(), "codex:parent".into())]);
        // Proof that unchanged calls skip the children: a link removed behind the index's back
        // stays removed, where relinking would have restored it.
        index
            .0
            .lock()
            .unwrap()
            .execute("DELETE FROM links", [])
            .unwrap();
        index
            .index(&parent, Some("p3"), &projection(vec![call]), "parent")
            .unwrap();
        assert!(linked().is_empty());
        index.mark(&child, None, "child-mark-2", "child").unwrap();
        assert_eq!(linked(), [("codex:child".into(), "codex:parent".into())]);

        let changes = index
            .index(&parent, Some("p4"), &projection(Vec::new()), "parent")
            .unwrap();
        assert!(
            changes
                .upserted
                .iter()
                .any(|thread| thread.id == "codex:child")
        );
        assert!(linked().is_empty());
    }

    #[test]
    fn launch_windows_and_named_children_link_in_any_write_order_or_batch() {
        let make = |native: &str, source: ThreadSource, created: i64| {
            crate::service::summary(
                "codex",
                arco_agent_api::SessionRecord {
                    native_id: native.into(),
                    title: native.into(),
                    preview: None,
                    cwd: Some("/work".into()),
                    created_at: Some(created),
                    updated_at: created,
                    source,
                    origin: None,
                    model: None,
                    resumable: true,
                    parent_native_id: None,
                    internal: false,
                },
            )
        };
        let (start, window) = (1_000_000, links::LAUNCH_WINDOW);
        let parent = make("parent", ThreadSource::Cli, 1);
        let children = [
            make("early", ThreadSource::Exec, start - 1),
            make("first", ThreadSource::Exec, start),
            make("last", ThreadSource::Unknown, start + window),
            make("late", ThreadSource::Exec, start + window + 1),
            make("Named", ThreadSource::Exec, start + 10 * window),
        ];
        let cwd = &parent.cwd;
        let calls: Vec<Call> = serde_json::from_value(serde_json::json!([
            { "id": "run", "targets": [], "ids": [], "command": "tool", "cwd": cwd,
              "start": start, "end": null, "launch": true },
            { "id": "named", "targets": [], "ids": ["named"], "command": "tool",
              "cwd": "/elsewhere", "start": start, "end": null },
            { "id": "spawn", "targets": ["codex"], "ids": [], "command": "codex exec",
              "cwd": "/elsewhere", "start": start + 5 * window, "end": null },
        ]))
        .unwrap();
        let projection = Projection {
            calls,
            ..Projection::default()
        };
        use arco_proto::LinkConfidence::{Exact, Heuristic};
        let expected = vec![
            ("codex:Named".to_string(), Exact),
            ("codex:first".to_string(), Heuristic),
            ("codex:last".to_string(), Heuristic),
        ];
        let linked = |index: &Index| {
            let mut links: Vec<_> = index
                .links()
                .unwrap()
                .into_iter()
                .map(|(child, link)| {
                    assert_eq!(link.thread_id, "codex:parent");
                    (child, link.confidence)
                })
                .collect();
            links.sort_by(|left, right| left.0.cmp(&right.0));
            links
        };
        let mark_children = |index: &Index| {
            for child in &children {
                index.mark(child, None, "mark", &child.title).unwrap();
            }
        };

        let children_first = Index::temporary();
        mark_children(&children_first);
        children_first
            .index(&parent, None, &projection, "parent")
            .unwrap();
        assert_eq!(linked(&children_first), expected);

        let parent_first = Index::temporary();
        parent_first
            .index(&parent, None, &projection, "parent")
            .unwrap();
        mark_children(&parent_first);
        assert_eq!(linked(&parent_first), expected);

        let history = |thread: &ThreadSummary, projection: &Projection| IndexedHistory {
            thread: thread.clone(),
            mark: "indexed".into(),
            projection: Projection {
                calls: projection.calls.clone(),
                ..Projection::default()
            },
            usage: arco_proto::ThreadUsage::default(),
            title: thread.title.clone(),
        };
        let mut histories: Vec<_> = children
            .iter()
            .map(|child| history(child, &Projection::default()))
            .collect();
        histories.push(history(&parent, &projection));
        for _ in 0..2 {
            let batched = Index::temporary();
            let changes = batched.index_histories(&histories).unwrap();
            assert_eq!(linked(&batched), expected);
            let mut published: Vec<_> = changes.upserted.iter().map(|t| t.id.as_str()).collect();
            published.sort_unstable();
            assert_eq!(published.len(), children.len() + 1, "{published:?}");
            histories.reverse();
        }

        let conn = parent_first.0.lock().unwrap();
        // The targeted call starts after `early`, `first`, `last` and `late` were created: only
        // the children it can link, or that are linked already, depend on it.
        let mut affected = dependents(&conn, "codex:parent").unwrap();
        affected.sort();
        let expected_affected = [":named", "codex:Named", "codex:first", "codex:last"];
        assert_eq!(affected, expected_affected);
        let plan = |sql: &str, params: &[&dyn rusqlite::ToSql]| {
            let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let rows = stmt.query_map(params, |row| row.get::<_, String>(3));
            let rows: rusqlite::Result<Vec<_>> = rows.unwrap().collect();
            rows.unwrap().join("\n")
        };
        let dependents = plan(DEPENDENTS, &[&"codex:parent", &window]);
        assert!(dependents.contains("threads_created"), "{dependents}");
        let hint: Option<&str> = None;
        let child = ["codex:first", "codex", ":first"];
        let candidates = plan(
            LINK_CANDIDATES,
            &[&child[0], &child[1], &hint, &child[2], &start, &window],
        );
        assert!(candidates.contains("calls_start"), "{candidates}");
    }

    #[test]
    fn adjacent_marks_join_into_one() {
        let marked = |text: &str| text.replace('[', "\u{2}").replace(']', "\u{3}");
        assert_eq!(
            merge_adjacent_marks(&marked("a [Browser] [regression]  [prompt] b")),
            marked("a [Browser regression  prompt] b")
        );
        assert_eq!(
            merge_adjacent_marks(&marked("[fast]-[path] and [x]")),
            marked("[fast]-[path] and [x]")
        );
        assert_eq!(merge_adjacent_marks(&marked("[滚][动]")), marked("[滚动]"));
        assert_eq!(merge_adjacent_marks("plain"), "plain");
    }

    #[test]
    fn current_writer_replaces_messages_and_item_ids_atomically() {
        let root = tempfile::tempdir().unwrap();
        let index = Index::open(root.path()).unwrap();
        let thread = crate::service::summary(
            "codex",
            arco_agent_api::SessionRecord {
                native_id: "layout".into(),
                title: "Layout".into(),
                preview: None,
                cwd: None,
                created_at: None,
                updated_at: 10,
                source: ThreadSource::Cli,
                origin: None,
                model: None,
                resumable: true,
                parent_native_id: None,
                internal: false,
            },
        );
        let projection = |id: &str, text: &str| Projection {
            messages: vec![IndexedMessage {
                item_id: id.into(),
                text: text.into(),
            }],
            ..Projection::default()
        };
        index
            .index(
                &thread,
                Some("first-mark"),
                &projection("layout:first", "first wording"),
                "Layout",
            )
            .unwrap();
        index
            .index(
                &thread,
                Some("second-mark"),
                &projection("layout:second", "second wording"),
                "Layout",
            )
            .unwrap();
        drop(index);
        let reopened = Index::open(root.path()).unwrap();
        assert!(
            reopened
                .search("first", 10, "{}", EVERYTHING, |_| true)
                .unwrap()
                .is_empty()
        );
        let hits = reopened
            .search("second", 10, "{}", EVERYTHING, |_| true)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].item_id.as_deref(), Some("layout:second"));
        assert_eq!(
            reopened.marks("codex").unwrap(),
            [(thread.id.clone(), None, Some("second-mark".into()))]
        );
        reopened
            .0
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER reject_replacement BEFORE INSERT ON message_items
             WHEN new.item='layout:rejected' BEGIN SELECT RAISE(ABORT,'test rollback'); END;",
            )
            .unwrap();
        assert!(
            reopened
                .index(
                    &thread,
                    Some("rejected-mark"),
                    &projection("layout:rejected", "rejected wording"),
                    "Layout"
                )
                .is_err()
        );
        assert!(
            reopened
                .search("rejected", 10, "{}", EVERYTHING, |_| true)
                .unwrap()
                .is_empty()
        );
        let hits = reopened
            .search("second", 10, "{}", EVERYTHING, |_| true)
            .unwrap();
        assert_eq!(hits[0].item_id.as_deref(), Some("layout:second"));
        assert_eq!(
            reopened.marks("codex").unwrap(),
            [(thread.id.clone(), None, Some("second-mark".into()))]
        );
        let conn = reopened.0.lock().unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM message_items", [], |row| row
                .get::<_, u32>(0))
                .unwrap(),
            1
        );
        assert_eq!(range_rows(&conn, &thread.id), 1);
    }

    /// The number of message rows a thread's stored range covers.
    fn range_rows(conn: &Connection, id: &str) -> u32 {
        conn.query_row(
            "SELECT coalesce(last_message-first_message+1,0) FROM threads WHERE id=?1",
            [id],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn search_preview_backfills_old_indexes_and_does_not_truncate_full_search() {
        let root = tempfile::tempdir().unwrap();
        let thread = batch_thread(1);
        let preview = SearchScope {
            titles_only: true,
            ..EVERYTHING
        };
        {
            let index = Index::open(root.path()).unwrap();
            let title = format!("alpha {} omega", "字".repeat(TITLE_PREVIEW_CHARS));
            index
                .index(&thread, Some("m"), &Projection::default(), &title)
                .unwrap();
            index
                .0
                .lock()
                .unwrap()
                .execute_batch("DROP TABLE search_titles")
                .unwrap();
        }
        let index = Index::open(root.path()).unwrap();
        let find = |q, scope| index.search(q, 10, "{}", scope, |_| true).unwrap();
        assert_eq!(find("alp", preview).len(), 1);
        assert!(find("omega", preview).is_empty());
        assert_eq!(find("ome", EVERYTHING).len(), 1);
        index.rename(&thread.id, "beta").unwrap();
        assert!(find("alp", preview).is_empty());
        assert_eq!(find("bet", preview).len(), 1);
    }

    #[test]
    fn search_cache_reuses_only_safe_empty_prefixes() {
        let mut cache = SearchCache::default();
        cache.remember("xyz", 6, EVERYTHING, &[], &[]);
        assert!(cache.lookup(0, "", "xyzabc", 100, EVERYTHING).is_some());
        assert!(cache.lookup(0, "", "xy", 6, EVERYTHING).is_none());
        assert!(cache.lookup(0, "", "xyz-abc", 6, EVERYTHING).is_none());
        assert!(
            cache
                .lookup(
                    0,
                    "",
                    "xyzabc",
                    6,
                    SearchScope {
                        titles_only: true,
                        ..EVERYTHING
                    }
                )
                .is_none()
        );
        assert!(cache.lookup(1, "", "xyzabc", 6, EVERYTHING).is_none());
    }

    #[test]
    fn search_cache_shares_unchanged_summaries_only() {
        let mut cache = SearchCache::default();
        let mut hit = SearchHit {
            thread: batch_thread(1),
            item_id: None,
            snippet: "one".into(),
        };
        cache.remember("a", 20, EVERYTHING, std::slice::from_ref(&hit), &[1]);
        hit.snippet = "two".into();
        cache.remember("ab", 20, EVERYTHING, std::slice::from_ref(&hit), &[1]);
        let first = &cache.recent[1].hits[0];
        let second = &cache.recent[0].hits[0];
        assert!(Arc::ptr_eq(&first.thread, &second.thread));
        assert_eq!(first.to_hit().snippet, "one");
        assert_eq!(second.to_hit().snippet, "two");
        hit.thread.title.push('!');
        cache.remember("abc", 20, EVERYTHING, &[hit], &[1]);
        assert!(!Arc::ptr_eq(
            &cache.recent[0].hits[0].thread,
            &cache.recent[1].hits[0].thread
        ));
    }

    fn batch_thread(index: usize) -> ThreadSummary {
        crate::service::summary(
            "codex",
            arco_agent_api::SessionRecord {
                native_id: format!("batch-{index}"),
                title: format!("Batch title {index}"),
                preview: None,
                cwd: None,
                created_at: None,
                updated_at: 10 + index as i64,
                source: ThreadSource::Cli,
                origin: None,
                model: None,
                resumable: true,
                parent_native_id: None,
                internal: false,
            },
        )
    }

    fn batch_projection(thread: &ThreadSummary) -> Projection {
        Projection {
            messages: vec![
                IndexedMessage {
                    item_id: format!("{}:a", thread.native_id),
                    text: format!("Shared wording for {}", thread.native_id),
                },
                IndexedMessage {
                    item_id: format!("{}:b", thread.native_id),
                    text: "滚动条 timeline".into(),
                },
            ],
            prompt: Some(format!("Prompt {}", thread.native_id)),
            ..Projection::default()
        }
    }

    fn native_marks(threads: &[ThreadSummary]) -> Vec<NativeMark> {
        threads
            .iter()
            .map(|thread| NativeMark {
                thread: thread.clone(),
                hint: None,
                mark: format!("native-{}", thread.native_id),
                title: thread.title.clone(),
            })
            .collect()
    }

    fn indexed_histories(threads: &[ThreadSummary]) -> Vec<IndexedHistory> {
        threads
            .iter()
            .map(|thread| IndexedHistory {
                thread: thread.clone(),
                mark: format!("indexed-{}", thread.native_id),
                projection: batch_projection(thread),
                usage: arco_proto::ThreadUsage::default(),
                title: thread.title.clone(),
            })
            .collect()
    }

    type SearchRows = Vec<(String, Option<String>, String)>;

    fn search_rows(index: &Index, query: &str) -> SearchRows {
        index
            .search(query, 50, "{}", EVERYTHING, |_| true)
            .unwrap()
            .into_iter()
            .map(|hit| (hit.thread.id, hit.item_id, hit.snippet))
            .collect()
    }

    #[test]
    #[ignore = "on-disk growing-thread comparison; run alone with --ignored --nocapture"]
    fn growing_live_index_comparison() {
        use crate::live_index::{Cache, Pending};
        use arco_proto::{ContentBlock, Item, ItemKind};

        let root = tempfile::tempdir().unwrap();
        let open = |name: &str| {
            let path = root.path().join(name);
            fs::create_dir(&path).unwrap();
            Index::open(&path).unwrap()
        };
        let full = open("full");
        let live = open("live");
        let mut thread = batch_thread(0);
        thread.live = true;
        for index in [&full, &live] {
            index.attached(&thread, &thread.title).unwrap();
        }
        let mut cache = Cache::default();
        let mut pending = Pending::default();
        let mut items = Vec::new();
        let mut elapsed = [Duration::ZERO; 2];
        let mut rows = [0usize; 2];
        let children = HashMap::new();
        for turn in 1usize..=192 {
            for kind in [
                ItemKind::UserMessage {
                    content: vec![ContentBlock::Text {
                        text: "repeat this prompt".into(),
                    }],
                },
                ItemKind::AgentMessage {
                    text: format!(
                        "answer{turn} {}",
                        "A growing transcript with searchable text. ".repeat(8)
                    ),
                    streaming: false,
                },
            ] {
                let ordinal = items.len() as u64 + 1;
                items.push(Item {
                    id: format!("item-{ordinal}"),
                    ordinal,
                    ts: Some(ordinal as i64),
                    turn_id: Some(turn.to_string()),
                    kind,
                });
            }
            // Alternate order to share any warm-up and scheduling effects.
            for variant in [turn % 2, 1 - turn % 2] {
                let started = Instant::now();
                if variant == 0 {
                    let projection = Projection::from_items(
                        &thread,
                        items.iter().map(|item| {
                            (
                                item.id.as_str(),
                                &item.kind,
                                item.ts,
                                item.turn_id.as_deref(),
                            )
                        }),
                        Some(&children),
                    );
                    rows[variant] += projection.messages.len();
                    full.index(&thread, None, &projection, &thread.title)
                        .unwrap();
                } else {
                    pending.item(items.len() - 2, true);
                    pending.item(items.len() - 1, true);
                    let delta = cache
                        .snapshot(0, false, thread.updated_at, &items, &children, &pending)
                        .project(&thread)
                        .unwrap();
                    rows[variant] += delta.messages.len();
                    live.index_live(&thread, &delta, &thread.title).unwrap();
                    pending.committed(pending.revision, true);
                    cache.committed();
                }
                elapsed[variant] += started.elapsed();
            }
            if [32, 96, 192].contains(&turn) {
                eprintln!(
                    "turns={turn} full_rows={} live_rows={} full_ms={:.3} live_ms={:.3} speedup={:.2}x",
                    rows[0],
                    rows[1],
                    elapsed[0].as_secs_f64() * 1000.,
                    elapsed[1].as_secs_f64() * 1000.,
                    elapsed[0].as_secs_f64() / elapsed[1].as_secs_f64()
                );
            }
        }
        assert_eq!(rows, [192 * 193, 384]);
        let bodies = |index: &Index| {
            let conn = index.0.lock().unwrap();
            let mut stmt = conn
                .prepare(
                    "SELECT i.item,m.body FROM message_items i
                 JOIN messages m ON i.row_id=m.rowid ORDER BY i.item",
                )
                .unwrap();
            collect(&mut stmt, [], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .unwrap()
        };
        assert_eq!(bodies(&live), bodies(&full));
        assert_eq!(
            search_rows(&live, "answer192"),
            search_rows(&full, "answer192")
        );
    }

    #[test]
    fn live_shell_receipts_relink_only_the_original_launch_even_after_a_failed_write() {
        use crate::live_index::{Cache, Pending};
        use arco_proto::{Item, ItemKind, LinkConfidence, ToolCall, ToolKind, ToolStatus};
        let index = Index::temporary();
        let mut parent = batch_thread(0);
        parent.created_at = Some(1);
        let mut child = batch_thread(1);
        child.created_at = Some(15);
        index.mark(&child, None, "known", &child.title).unwrap();
        let tool = |id: &str, ordinal, kind, input, output| Item {
            id: id.into(),
            ordinal,
            ts: Some(ordinal as i64 * 10),
            turn_id: None,
            kind: ItemKind::ToolCall(ToolCall {
                call_id: id.into(),
                kind,
                name: None,
                title: id.into(),
                status: ToolStatus::Completed,
                input: Some(input),
                output: Some(output),
                content: vec![],
                locations: vec![],
                child_thread_ids: vec![],
            }),
        };
        let launch = |id, ordinal| {
            tool(
                id,
                ordinal,
                ToolKind::Execute,
                serde_json::json!({"command":"wrapper"}),
                serde_json::json!({"shell_id":"job"}),
            )
        };
        let receipt = |handle: &str| {
            tool(
                "read",
                2,
                ToolKind::Read,
                serde_json::json!({"shell_id":handle}),
                serde_json::json!({"session_id":child.native_id}),
            )
        };
        let mut cache = Cache::default();
        let mut pending = Pending::default();
        let mut items = vec![launch("start", 1)];
        let mut write = |items: &[Item], index_changed: usize| {
            pending.item(index_changed, true);
            let delta = cache
                .snapshot(
                    0,
                    false,
                    parent.updated_at,
                    items,
                    &HashMap::new(),
                    &pending,
                )
                .project(&parent)
                .unwrap();
            let result = index.index_live(&parent, &delta, &parent.title);
            if result.is_ok() {
                cache.committed();
                pending.committed(pending.revision, true);
            }
            result
        };
        write(&items, 0).unwrap();
        assert!(index.children(&parent.id).unwrap().is_empty());
        items.push(receipt("job"));
        write(&items, 1).unwrap();
        let linked = index.children(&parent.id).unwrap();
        assert_eq!(linked.len(), 1);
        assert_eq!(linked[0].1.call_id.as_deref(), Some("start"));
        assert_eq!(linked[0].1.confidence, LinkConfidence::Exact);
        index
            .0
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER fail_call BEFORE DELETE ON calls
             BEGIN SELECT RAISE(ABORT,'reject change'); END;",
            )
            .unwrap();
        items[1] = receipt("different");
        assert!(write(&items, 1).is_err());
        assert_eq!(index.children(&parent.id).unwrap(), linked);
        index
            .0
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER fail_call")
            .unwrap();
        write(&items, 1).unwrap();
        assert!(index.children(&parent.id).unwrap().is_empty());
        items[1] = receipt("job");
        write(&items, 1).unwrap();
        assert_eq!(index.children(&parent.id).unwrap(), linked);
        items.push(launch("duplicate", 3));
        write(&items, 2).unwrap();
        assert!(index.children(&parent.id).unwrap().is_empty());
    }

    #[test]
    fn live_search_updates_only_touched_rows_across_native_reindex_and_delete() {
        use crate::live_index::Delta;
        let index = Index::temporary();
        let thread = batch_thread(0);
        let sibling = batch_thread(1);
        let primary = || {
            index
                .0
                .lock()
                .unwrap()
                .query_row(
                    "SELECT row_id FROM message_items WHERE item='batch-0:a'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap()
        };
        let write = |seed, text: &str| {
            let delta = Delta {
                partial: true,
                seed,
                messages: vec![IndexedMessage {
                    item_id: "batch-0:b".into(),
                    text: text.into(),
                }],
                ..Default::default()
            };
            index.index_live(&thread, &delta, &thread.title).unwrap();
        };
        let threads = [thread.clone(), sibling.clone()];
        index.mark_many(&native_marks(&threads)).unwrap();
        index.index_histories(&indexed_histories(&threads)).unwrap();
        let old = primary();
        write(true, "livepatched");
        assert_eq!(primary(), old);
        assert_eq!(
            search_rows(&index, "livepatched")[0].1.as_deref(),
            Some("batch-0:b")
        );
        assert_eq!(search_rows(&index, "滚动").len(), 1);
        write(false, "revisedtail");
        assert_eq!(primary(), old);
        assert!(search_rows(&index, "livepatched").is_empty());
        assert_eq!(search_rows(&index, "revisedtail").len(), 1);
        index
            .index_histories(&indexed_histories(std::slice::from_ref(&thread)))
            .unwrap();
        let refreshed = primary();
        write(false, "afterrefresh");
        assert_eq!(primary(), refreshed);
        assert_eq!(search_rows(&index, "滚动").len(), 1);
        assert!(search_rows(&index, "revisedtail").is_empty());
        write(false, "");
        assert!(search_rows(&index, "afterrefresh").is_empty());
        assert_eq!(search_rows(&index, "Shared").len(), 2);
        index.remove(vec![thread.id.clone()]).unwrap();
        assert_eq!(search_rows(&index, "Shared")[0].0, sibling.id);
        assert_eq!(
            index
                .0
                .lock()
                .unwrap()
                .query_row("SELECT count(*) FROM live_messages", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    #[test]
    fn batched_marks_and_transcripts_match_writing_one_thread_at_a_time() {
        let threads: Vec<_> = (0..5).map(batch_thread).collect();
        let single = Index::temporary();
        for mark in native_marks(&threads) {
            single
                .mark(&mark.thread, None, &mark.mark, &mark.title)
                .unwrap();
        }
        for history in indexed_histories(&threads) {
            single
                .index_history(
                    &history.thread,
                    &history.mark,
                    &history.projection,
                    &history.usage,
                    &history.title,
                )
                .unwrap();
        }
        let batched = Index::temporary();
        let marked = batched.mark_many(&native_marks(&threads)).unwrap();
        assert_eq!(marked.upserted.len(), threads.len());
        batched
            .index_histories(&indexed_histories(&threads))
            .unwrap();

        let snapshot = |index: &Index| {
            let mut marks = index.marks("codex").unwrap();
            marks.sort();
            let queries = ["shared", "title", "滚动", "\"shared wording\"", "batch-3"];
            (
                marks,
                index.list(&Filter::default(), 50, "{}").unwrap(),
                queries.map(|query| search_rows(index, query)),
            )
        };
        let batched = snapshot(&batched);
        assert_eq!(batched, snapshot(&single));
        let (marks, listed, searches) = batched;
        assert_eq!(marks.len(), 5);
        assert!(marks.iter().all(|(id, native, indexed)| {
            let native_id = id.strip_prefix("codex:").unwrap();
            native.as_deref() == Some(format!("native-{native_id}").as_str())
                && indexed.as_deref() == Some(format!("indexed-{native_id}").as_str())
        }));
        assert_eq!(listed.len(), 5);
        let [shared, title, cjk, phrase, _] = &searches;
        assert_eq!(shared.len(), 5);
        assert!(shared.iter().all(|(id, item, snippet)| {
            item.as_deref() == Some(format!("{}:a", id.strip_prefix("codex:").unwrap()).as_str())
                && snippet.contains("<mark>Shared</mark>")
        }));
        assert_eq!(title.len(), 5);
        assert!(title.iter().all(|(_, item, snippet)| {
            item.is_none() && snippet.contains("<mark>title</mark>")
        }));
        assert_eq!(cjk.len(), 5);
        assert!(
            cjk.iter()
                .all(|(_, item, _)| item.as_deref().is_some_and(|item| item.ends_with(":b")))
        );
        assert_eq!(phrase.len(), 5);
    }

    #[test]
    fn cancelled_batches_roll_back_every_thread() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let index = Index::temporary();
        let threads: Vec<_> = (0..3).map(batch_thread).collect();
        let cancel_on = |table: &'static str, count: usize| {
            let token = arco_agent_api::blocking::Cancellation::default();
            let cancelled = token.clone();
            let inserted = Arc::new(AtomicUsize::new(0));
            index
                .0
                .lock()
                .unwrap()
                .update_hook(Some(
                    move |action: rusqlite::hooks::Action, _: &str, name: &str, _: i64| {
                        if action == rusqlite::hooks::Action::SQLITE_INSERT
                            && name == table
                            && inserted.fetch_add(1, Ordering::Relaxed) + 1 == count
                        {
                            cancelled.cancel();
                        }
                    },
                ))
                .unwrap();
            token
        };
        let clear_hook = || {
            index
                .0
                .lock()
                .unwrap()
                .update_hook(None::<fn(rusqlite::hooks::Action, &str, &str, i64)>)
                .unwrap();
        };

        // The second thread's row is written, then the whole batch goes.
        let token = cancel_on("threads", 2);
        assert!(
            token
                .scope(|| index.mark_many(&native_marks(&threads)))
                .is_err()
        );
        clear_hook();
        assert!(index.marks("codex").unwrap().is_empty());
        assert!(search_rows(&index, "title").is_empty());
        assert!(index.0.lock().unwrap().is_autocommit());

        index.mark_many(&native_marks(&threads)).unwrap();
        // Two messages per thread: the first item of the second thread cancels.
        let token = cancel_on("message_items", 3);
        assert!(
            token
                .scope(|| index.index_histories(&indexed_histories(&threads)))
                .is_err()
        );
        clear_hook();
        assert!(
            index
                .marks("codex")
                .unwrap()
                .iter()
                .all(|mark| mark.2.is_none())
        );
        assert!(search_rows(&index, "shared").is_empty());
        assert_eq!(search_rows(&index, "title").len(), 3);
        let conn = index.0.lock().unwrap();
        assert!(conn.is_autocommit());
        assert_eq!(
            conn.query_row("SELECT count(*) FROM message_items", [], |row| row
                .get::<_, u32>(0))
                .unwrap(),
            0
        );
        for thread in &threads {
            assert_eq!(range_rows(&conn, &thread.id), 0);
        }
        drop(conn);
        index.index_histories(&indexed_histories(&threads)).unwrap();
        assert_eq!(search_rows(&index, "shared").len(), 3);
    }

    #[test]
    fn removing_or_reindexing_a_thread_drops_only_its_own_rows() {
        let index = Index::temporary();
        let threads: Vec<_> = (0..2).map(batch_thread).collect();
        index.mark_many(&native_marks(&threads)).unwrap();
        index.index_histories(&indexed_histories(&threads)).unwrap();
        let rows = |id: &str| {
            index
                .0
                .lock()
                .unwrap()
                .query_row(
                    "SELECT count(*) FROM messages WHERE thread=?1",
                    [id],
                    |row| row.get::<_, u32>(0),
                )
                .unwrap()
        };
        let items = || {
            index
                .0
                .lock()
                .unwrap()
                .query_row("SELECT count(*) FROM message_items", [], |row| {
                    row.get::<_, u32>(0)
                })
                .unwrap()
        };
        assert_eq!(
            (rows(&threads[0].id), rows(&threads[1].id), items()),
            (3, 3, 4)
        );

        let mut shorter = indexed_histories(&threads[1..]);
        shorter[0].projection.messages.truncate(1);
        index.index_histories(&shorter).unwrap();
        assert_eq!(
            (rows(&threads[0].id), rows(&threads[1].id), items()),
            (3, 2, 3)
        );
        assert_eq!(range_rows(&index.0.lock().unwrap(), &threads[1].id), 1);
        let cjk: Vec<_> = search_rows(&index, "滚动")
            .into_iter()
            .map(|(id, item, _)| (id, item))
            .collect();
        assert_eq!(cjk, [(threads[0].id.clone(), Some("batch-0:b".to_owned()))]);

        let removed = index.remove(vec![threads[0].id.clone()]).unwrap();
        assert_eq!(removed.removed, [threads[0].id.clone()]);
        assert_eq!(
            (rows(&threads[0].id), rows(&threads[1].id), items()),
            (0, 2, 1)
        );
        let shared = search_rows(&index, "shared");
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[0].0, threads[1].id);
        assert_eq!(shared[0].1.as_deref(), Some("batch-1:a"));
        assert!(search_rows(&index, "\"Batch title 0\"").is_empty());
        assert_eq!(search_rows(&index, "\"Batch title 1\"").len(), 1);
    }

    #[test]
    fn current_generation_reuses_rowids_without_cross_thread_item_targets() {
        let index = Index::temporary();
        let mut thread = crate::service::summary(
            "codex",
            arco_agent_api::SessionRecord {
                native_id: "removed".into(),
                title: "Removed".into(),
                preview: None,
                cwd: None,
                created_at: None,
                updated_at: 10,
                source: ThreadSource::Cli,
                origin: None,
                model: None,
                resumable: true,
                parent_native_id: None,
                internal: false,
            },
        );
        let projection = |id: &str, text: &str| Projection {
            messages: vec![IndexedMessage {
                item_id: id.into(),
                text: text.into(),
            }],
            ..Projection::default()
        };
        index
            .index(
                &thread,
                Some("old-mark"),
                &projection("old:item", "old needle"),
                &thread.title,
            )
            .unwrap();
        let old_row: i64 = index
            .0
            .lock()
            .unwrap()
            .query_row("SELECT row_id FROM message_items", [], |row| row.get(0))
            .unwrap();
        index.remove(vec![thread.id.clone()]).unwrap();
        thread.id = "codex:replacement".into();
        thread.native_id = "replacement".into();
        thread.title = "Replacement".into();
        index
            .index(
                &thread,
                Some("new-mark"),
                &projection("new:item", "new needle"),
                &thread.title,
            )
            .unwrap();
        let new_row: i64 = index
            .0
            .lock()
            .unwrap()
            .query_row("SELECT row_id FROM message_items", [], |row| row.get(0))
            .unwrap();
        assert_eq!(new_row, old_row);
        let hits = index
            .search("needle", 10, "{}", EVERYTHING, |_| true)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].thread.id, thread.id);
        assert_eq!(hits[0].item_id.as_deref(), Some("new:item"));
        let columns: Vec<String> = index
            .0
            .lock()
            .unwrap()
            .prepare("SELECT name FROM pragma_table_info('message_items') ORDER BY cid")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(columns, ["row_id", "item"]);
    }

    #[test]
    fn reader_retries_after_a_transient_open_failure() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(INDEX_FILE);
        let reader = ReadConnection::new(path.clone());
        assert!(reader.connection().is_none());
        drop(Connection::open(path).unwrap());
        assert!(reader.connection().is_none());
        *reader.retry_at.lock().unwrap() = Some(Instant::now());
        assert!(reader.connection().is_some());
    }
}
