//! Local conversation routing. Native ids always retain their original account.
use crate::{bad_request, internal, Core};
use arco_agent_api::{AgentError, Result};
use arco_proto::{
    conversation::{
        Amounts, Health, Intent, ModelPolicy, Op, Page, Phase, Policy, Preview, Receipt, Row,
        Section, Segment, Target, TurnUsage, Usage,
    },
    rpc::{ErrorCode, ThreadOpenResult, ThreadSetOptionParams, ThreadStartParams},
    AuthState, ConfigCategory, ContentBlock, ItemKind, ThreadStatus, ThreadSummary,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

type CacheKey = (
    String,
    Option<String>,
    Option<String>,
    BTreeMap<String, String>,
);

// The durable dispatch record is still the crash barrier. On a local write
// failure, convert only this receipt during the next serialized ledger access.
struct SettlementRepair {
    core: Arc<Core>,
    seq: i64,
    phase: &'static str,
    armed: bool,
}
impl Drop for SettlementRepair {
    fn drop(&mut self) {
        if self.armed {
            self.core
                .ledger_store
                .unsettled
                .lock()
                .unwrap()
                .insert(self.seq, self.phase);
        }
    }
}

struct Reservation<'a>(&'a std::sync::atomic::AtomicU8);
impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.0.store(0, std::sync::atomic::Ordering::Release);
    }
}

fn inactive_member() -> AgentError {
    AgentError::new(
        ErrorCode::Busy,
        "Inactive conversation member. Open Usage on the desktop to go to the active member.",
    )
}
fn check_reservation_clear(db: &Connection, thread: &str) -> Result<()> {
    let blocked = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM reservation WHERE thread=?1)
        OR EXISTS(SELECT 1 FROM staged WHERE owner='r:'||?1)",
            [thread],
            |row| row.get::<_, bool>(0),
        )
        .map_err(internal)?;
    if blocked {
        return Err(AgentError::new(
            ErrorCode::Busy,
            "Recover the earlier reservation in Usage on the desktop first",
        ));
    }
    Ok(())
}

fn check_pending_delivery(db: &Connection, root: &str) -> Result<()> {
    let phase=db.query_row("SELECT phase FROM operation WHERE root=? AND phase IN ('dispatching','unknown') LIMIT 1",[root],|r|r.get::<_,String>(0)).optional().map_err(internal)?;
    match phase.as_deref() {
        Some("dispatching") => Err(AgentError::new(
            ErrorCode::Busy,
            "A managed delivery is in progress. Wait for its receipt.",
        )),
        Some(_) => Err(AgentError::new(
            ErrorCode::Busy,
            "Uncertain delivery. Open Usage on the desktop to review native history and choose a member.",
        )),
        None => Ok(()),
    }
}

pub(crate) fn busy() -> AgentError {
    AgentError::new(
        ErrorCode::Busy,
        "Conversation changed or still has pending work. Review before sending.",
    )
}

fn digest(value: impl serde::Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&value).map_err(internal)?)
    ))
}

pub(crate) struct Ledger {
    preview: std::sync::Mutex<Option<HandoffCache>>,
    ready: tokio::sync::watch::Sender<bool>,
    indexed: tokio::sync::watch::Sender<bool>,
    connection: Arc<std::sync::Mutex<Option<Connection>>>,
    slots: Arc<tokio::sync::Semaphore>,
    lifecycle: Arc<tokio::sync::RwLock<()>>,
    unsettled: std::sync::Mutex<BTreeMap<i64, &'static str>>,
    interrupted: std::sync::Mutex<std::collections::BTreeSet<String>>,
    members: std::sync::RwLock<std::collections::HashSet<String>>,
    path: std::path::PathBuf,
    damaged: std::sync::atomic::AtomicBool,
    challenge: std::sync::Mutex<Option<(String, std::time::Instant)>>,
}

// Publish both gates even on thread creation failure or unwind. A failed
// open must never make an existing managed thread look unbound.
struct LedgerOpening<'a>(&'a Ledger);
impl Drop for LedgerOpening<'_> {
    fn drop(&mut self) {
        if !*self.0.ready.borrow() {
            self.0
                .damaged
                .store(true, std::sync::atomic::Ordering::Release);
            self.0.indexed.send_replace(true);
            self.0.ready.send_replace(true);
        }
    }
}

fn reclaim_pages(db: &Connection) -> rusqlite::Result<()> {
    // Old databases without a pointer map reuse freed pages. Converting them
    // would require a full VACUUM, which must not run on open or shutdown.
    if db.query_row("PRAGMA auto_vacuum", [], |r| r.get::<_, i64>(0))? == 2 {
        let mut statement = db.prepare("PRAGMA incremental_vacuum(128)")?;
        let mut pages = statement.query([])?;
        while pages.next()?.is_some() {}
    }
    Ok(())
}

impl Ledger {
    pub(crate) fn deferred(home: &crate::home::Home) -> Self {
        let path = home.root().join("conversations.sqlite3");
        let needs_open = path.try_exists().unwrap_or(true)
            || home.read_state(|s| s.conversation_store.is_some() || !s.managed_threads.is_empty());
        Self {
            path,
            preview: Default::default(),
            ready: tokio::sync::watch::channel(!needs_open).0,
            indexed: tokio::sync::watch::channel(!needs_open).0,
            connection: Default::default(),
            slots: Arc::new(tokio::sync::Semaphore::new(1)),
            lifecycle: Default::default(),
            unsettled: Default::default(),
            interrupted: Default::default(),
            members: std::sync::RwLock::new(home.read_state(|s| {
                s.managed_threads
                    .iter()
                    .chain(s.pending_bindings.keys())
                    .cloned()
                    .collect()
            })),
            damaged: needs_open.into(),
            challenge: Default::default(),
        }
    }
    pub(crate) fn open(home: &crate::home::Home) -> Self {
        let path = home.root().join("conversations.sqlite3");
        let mut members: std::collections::HashSet<String> =
            home.read_state(|s| s.managed_threads.iter().cloned().collect());
        let mut connection = None;
        let expected = home.read_state(|s| s.conversation_store.clone());
        let mut damaged = !members.is_empty() || expected.is_some();
        if path.try_exists().unwrap_or(true) {
            damaged = true;
            if let Ok(db) = Self::connect(&path, false) {
                let loaded = db.prepare("SELECT thread FROM member").and_then(|mut q| {
                    q.query_map([], |row| row.get::<_, String>(0))?
                        .collect::<rusqlite::Result<std::collections::HashSet<_>>>()
                });
                let identity = store_id(&db);
                if let (Ok(ids), Ok(identity)) = (loaded, identity) {
                    if expected.as_ref().is_some_and(|old| old != &identity) {
                        members.extend(ids);
                    } else {
                        // A v1 crash could leave a destination in state.json only.
                        // SQLite owns membership. Ignore stale backup entries.
                        damaged = false;
                        members = ids;
                        home.read_state(|s| members.extend(s.pending_bindings.keys().cloned()));
                        let backup = members
                            .iter()
                            .cloned()
                            .collect::<std::collections::BTreeSet<_>>();
                        if expected.is_none() || home.read_state(|s| s.managed_threads != backup) {
                            let _ = home.change_state(|state| {
                                state.managed_threads = backup;
                                state.conversation_store = Some(identity);
                            });
                        }
                        connection = Some(db);
                    }
                }
            }
        }
        Self {
            preview: Default::default(),
            ready: tokio::sync::watch::channel(true).0,
            indexed: tokio::sync::watch::channel(true).0,
            challenge: Default::default(),
            path,
            connection: Arc::new(std::sync::Mutex::new(connection)),
            slots: Arc::new(tokio::sync::Semaphore::new(1)),
            lifecycle: Default::default(),
            unsettled: Default::default(),
            interrupted: Default::default(),
            members: std::sync::RwLock::new(members),
            damaged: damaged.into(),
        }
    }

    fn connect(path: &std::path::Path, create: bool) -> rusqlite::Result<Connection> {
        let db = if create {
            Connection::open(path)?
        } else {
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?
        };
        db.busy_timeout(std::time::Duration::from_secs(2))?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if create && version == 0 {
            db.execute_batch("PRAGMA auto_vacuum=INCREMENTAL")?;
        }
        let clean = version == 5
            && db
                .query_row(
                    "SELECT clean FROM ledger_lifecycle WHERE singleton=1",
                    [],
                    |r| r.get::<_, bool>(0),
                )
                .unwrap_or(false);
        if !(0..=5).contains(&version)
            || !create
                && !clean
                && db.query_row("PRAGMA quick_check(1)", [], |row| row.get::<_, String>(0))? != "ok"
        {
            return Err(rusqlite::Error::InvalidQuery);
        }
        if version == 0 {
            if !create
                && !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='route')",
                    [],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Err(rusqlite::Error::InvalidQuery);
            }
            db.execute_batch("BEGIN IMMEDIATE")?;
            schema(&db)?;
            db.execute_batch(
                "UPDATE operation SET phase='confirmed'
                    WHERE phase='accepted';
                UPDATE operation SET phase='superseded'
                    WHERE phase= 'acknowledged';
                PRAGMA user_version=1;
                COMMIT",
            )?;
        }
        db.execute_batch(
            "PRAGMA foreign_keys=ON;
            PRAGMA journal_mode=WAL;
            PRAGMA synchronous=FULL;",
        )?;
        if version < 5 {
            db.execute_batch("BEGIN IMMEDIATE")?;
            schema(&db)?;
            db.execute_batch("PRAGMA user_version=5; COMMIT")?;
        }
        db.execute_batch("CREATE UNIQUE INDEX IF NOT EXISTS one_writer ON operation(root) WHERE phase='dispatching';
            DROP INDEX IF EXISTS one_dispatch;
            CREATE TABLE IF NOT EXISTS handoff_history(
            thread TEXT PRIMARY KEY REFERENCES member(thread) ON DELETE CASCADE,
            scope TEXT NOT NULL, body BLOB NOT NULL);
            CREATE TABLE IF NOT EXISTS ledger_lifecycle(singleton INTEGER PRIMARY KEY,clean INTEGER NOT NULL);
            INSERT OR REPLACE INTO ledger_lifecycle VALUES(1,0)")?;
        if version == 5 {
            install_indexes(&db)?;
        }
        reconcile_startup(&db)?;
        reap_blobs(&db, true)?;
        // Reclaim free pages in small batches. Never rebuild old stores on startup.
        db.execute_batch("PRAGMA wal_autocheckpoint=512")?;
        reclaim_pages(&db)?;
        Ok(db)
    }
}

fn store_id(db: &Connection) -> rusqlite::Result<String> {
    db.query_row(
        "SELECT id FROM store_identity WHERE singleton=1",
        [],
        |row| row.get(0),
    )
}

fn reconcile_startup(db: &Connection) -> rusqlite::Result<()> {
    let tx = db.unchecked_transaction()?;
    tx.execute_batch(
        "UPDATE operation SET phase='unknown'
            WHERE phase='dispatching';
        UPDATE operation SET phase='held'
            WHERE phase='queued' AND EXISTS (SELECT 1
            FROM custody c WHERE c.seq=operation.seq);
        UPDATE operation SET phase='cancelled', estimate=0, reserved=0
            WHERE phase='queued';
        INSERT OR IGNORE INTO hold_reason SELECT seq,reason FROM custody
            WHERE seq IN (SELECT seq FROM operation WHERE phase='held');
        INSERT OR IGNORE INTO hold_reason SELECT seq,'recovery' FROM operation WHERE phase='held';
        UPDATE custody SET reason='recovery' WHERE reason='pending'
            AND seq IN (SELECT seq FROM operation WHERE phase='held');
        -- An ordinal is local to a reader. Never reuse it after process restart.
        UPDATE operation SET reserved=0 WHERE phase IN ('confirmed','possible') AND reserved>0;
        DELETE FROM awaiting WHERE EXISTS(SELECT 1 FROM operation o WHERE o.seq=awaiting.seq AND o.phase IN ('confirmed','possible'));
        DELETE FROM custody WHERE reason!='returned' AND EXISTS(SELECT 1 FROM operation o WHERE o.seq=custody.seq AND o.phase='superseded');
        UPDATE custody SET reason='unknown' WHERE seq IN
            (SELECT seq FROM operation WHERE phase='unknown');
        DELETE FROM awaiting WHERE EXISTS(SELECT 1 FROM operation o WHERE o.seq=awaiting.seq AND o.phase IN ('cancelled','rejected'));
        DELETE FROM custody WHERE reason='pending'
            AND EXISTS(SELECT 1 FROM operation o WHERE o.seq=custody.seq AND o.phase IN ('settled','cancelled','rejected','possible','confirmed'));
        UPDATE reservation SET reason='recovery';",
    )?;
    tx.commit()
}

const BODY_LIMIT: usize = 64 * 1024 * 1024;
const STORE_LIMIT: usize = 256 * 1024 * 1024;
const INLINE_CUSTODY: usize = 32 * 1024;

fn custody_dir(db: &Connection) -> Option<std::path::PathBuf> {
    db.path()
        .filter(|p| !p.is_empty())
        .map(|path| std::path::Path::new(path).with_extension("custody"))
}
fn blob_name(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())
}

fn body_bytes(blocks: &[ContentBlock]) -> Result<Vec<u8>> {
    let mut total = 0usize;
    for block in blocks {
        let size = match block {
            ContentBlock::Text { text } => text.len(),
            ContentBlock::Image { data, uri, .. } => {
                data.as_ref().map_or(0, String::len) + uri.as_ref().map_or(0, String::len)
            }
            ContentBlock::File { path, .. } => path.len(),
        };
        total = total.saturating_add(size);
        if total > BODY_LIMIT {
            return Err(bad_request(
                "Message exceeds local recovery storage capacity",
            ));
        }
    }
    let bytes = serde_json::to_vec(blocks).map_err(internal)?;
    if bytes.len() > BODY_LIMIT {
        return Err(bad_request(
            "Message exceeds local recovery storage capacity",
        ));
    }
    Ok(bytes)
}

/// Inline small drafts. Large payloads are synced before the SQLite reference can commit.
/// The single ledger writer serializes quota checks and publication of shared blobs.
fn stage_body(db: &Connection, owner: String, root: &str, body: Vec<u8>) -> Result<Vec<u8>> {
    use std::io::Write;
    let (total,local):(usize,usize)=db.query_row(
        "SELECT (SELECT bytes FROM staged_size WHERE root=''),coalesce((SELECT bytes FROM staged_size WHERE root=?),0)",[root],
        |r|Ok((r.get(0)?,r.get(1)?))).map_err(internal)?;
    if body.len() > BODY_LIMIT.saturating_sub(local)
        || body.len() > STORE_LIMIT.saturating_sub(total)
    {
        return Err(bad_request(
            "Recovery storage full. Review held messages before sending.",
        ));
    }
    let file = custody_dir(db).filter(|_| body.len() > INLINE_CUSTODY);
    let hash = file
        .as_ref()
        .map(|_| format!("{:x}", Sha256::digest(&body)));
    db.execute(
        "INSERT INTO staged(owner,root,bytes,hash) VALUES(?,?,?,?)",
        params![owner, root, body.len(), hash],
    )
    .map_err(internal)?;
    let (Some(dir), Some(hash)) = (file, hash) else {
        return Ok(body);
    };
    std::fs::create_dir_all(&dir).map_err(internal)?;
    if std::fs::symlink_metadata(&dir)
        .map_err(internal)?
        .file_type()
        .is_symlink()
    {
        return Err(internal("Invalid recovery directory"));
    }
    let path = dir.join(&hash);
    if path.try_exists().map_err(internal)? {
        if read_body(db, format!("blob:{hash}").into_bytes())? != body {
            return Err(internal("Recovery data mismatch"));
        }
    } else {
        let mut temp = tempfile::NamedTempFile::new_in(&dir).map_err(internal)?;
        temp.write_all(&body).map_err(internal)?;
        temp.as_file().sync_all().map_err(internal)?;
        temp.persist_noclobber(&path).map_err(internal)?;
        #[cfg(unix)]
        std::fs::File::open(&dir)
            .and_then(|d| d.sync_all())
            .map_err(internal)?;
    }
    Ok(format!("blob:{hash}").into_bytes())
}
fn read_body(db: &Connection, body: Vec<u8>) -> Result<Vec<u8>> {
    let Some(key) = body.strip_prefix(b"blob:") else {
        return Ok(body);
    };
    let hash = std::str::from_utf8(key).map_err(internal)?;
    if !blob_name(hash) {
        return Err(internal("Invalid recovery identifier"));
    }
    let dir = custody_dir(db).ok_or_else(|| internal("Missing recovery store"))?;
    let path = dir.join(hash);
    let meta = std::fs::symlink_metadata(&path).map_err(internal)?;
    if !meta.is_file()
        || meta.len() > BODY_LIMIT as u64
        || std::fs::symlink_metadata(&dir)
            .map_err(internal)?
            .file_type()
            .is_symlink()
    {
        return Err(internal("Invalid recovery data"));
    }
    let bytes = std::fs::read(path).map_err(internal)?;
    if format!("{:x}", Sha256::digest(&bytes)) != hash {
        return Err(internal("Recovery digest mismatch"));
    }
    Ok(bytes)
}
fn reap_blobs(db: &Connection, startup: bool) -> rusqlite::Result<()> {
    if !startup
        && !db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM retired_blob)")?
            .query_row([], |r| r.get::<_, bool>(0))?
    {
        return Ok(());
    }
    let Some(dir) = custody_dir(db) else {
        return Ok(());
    };
    if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    if startup {
        if let Ok(files) = std::fs::read_dir(&dir) {
            for f in files.flatten() {
                let key = f.file_name().to_string_lossy().to_string();
                if blob_name(&key)
                    && !db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM staged WHERE hash=?)",
                        [&key],
                        |row| row.get::<_, bool>(0),
                    )?
                {
                    let _ = std::fs::remove_file(f.path());
                }
            }
        }
    }
    let mut q = db.prepare("SELECT hash FROM retired_blob LIMIT 8")?;
    let keys = q
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for key in keys {
        if blob_name(&key)
            && !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM staged WHERE hash=?)",
                [&key],
                |r| r.get::<_, bool>(0),
            )?
        {
            if let Err(e) = std::fs::remove_file(dir.join(&key)) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    continue;
                }
            }
        }
        db.execute("DELETE FROM retired_blob WHERE hash=?", [&key])?;
    }
    Ok(())
}

fn schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "PRAGMA foreign_keys=ON;
        CREATE TABLE IF NOT EXISTS route( root TEXT PRIMARY KEY, active TEXT NOT
            NULL, revision INTEGER NOT NULL DEFAULT 0, limit_tokens INTEGER, warn
            INTEGER, exposure INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS member( thread TEXT PRIMARY KEY, root TEXT NOT
            NULL REFERENCES route, agent TEXT NOT NULL, UNIQUE(root,agent));
        CREATE TABLE IF NOT EXISTS model_budget( agent TEXT NOT NULL, model TEXT NOT
            NULL, exposure INTEGER NOT NULL DEFAULT 0, limit_tokens INTEGER, PRIMARY
            KEY(agent,model));
        CREATE TABLE IF NOT EXISTS operation( seq INTEGER PRIMARY KEY, receipt TEXT
            UNIQUE NOT NULL, root TEXT NOT NULL REFERENCES route, source TEXT NOT NULL,
            target TEXT, agent TEXT NOT NULL, model TEXT NOT NULL, fingerprint TEXT NOT
            NULL, phase TEXT NOT NULL CHECK(phase IN ( 'queued', 'held', 'dispatching',
            'confirmed', 'unknown', 'possible', 'settled', 'rejected', 'cancelled',
            'superseded')), created INTEGER NOT NULL, estimate INTEGER NOT NULL,
            reserved INTEGER NOT NULL, handoff_hash TEXT, handoff_bytes INTEGER);
        CREATE UNIQUE INDEX IF NOT EXISTS one_writer
            ON operation(root) WHERE phase='dispatching';
        CREATE INDEX IF NOT EXISTS route_ops
            ON operation(root,seq);
        CREATE TRIGGER IF NOT EXISTS account_insert AFTER INSERT
            ON operation BEGIN UPDATE route
            SET exposure=exposure+NEW.estimate+NEW.reserved
            WHERE root=NEW.root;
        INSERT INTO model_budget(agent, model, exposure) VALUES(NEW.agent,
            NEW.model, NEW.estimate+NEW.reserved)
            ON CONFLICT(agent, model) DO UPDATE
            SET exposure=exposure+excluded.exposure;
        END;
        CREATE TRIGGER IF NOT EXISTS account_correction AFTER UPDATE OF reserved,
            estimate ON operation BEGIN UPDATE route
            SET exposure=exposure+NEW.estimate+NEW.reserved-OLD.estimate-OLD.reserved
            WHERE root=NEW.root;
        UPDATE model_budget SET
            exposure=exposure+NEW.estimate+NEW.reserved-OLD.estimate-OLD.reserved
            WHERE agent=NEW.agent AND model=NEW.model;
        END;
        CREATE INDEX IF NOT EXISTS target_ops
            ON operation(target, phase, seq);
        CREATE TABLE IF NOT EXISTS counters( thread TEXT PRIMARY KEY, input INTEGER,
            cached INTEGER, output INTEGER, reasoning INTEGER);
        CREATE TABLE IF NOT EXISTS meter( thread TEXT NOT NULL, turn TEXT NOT NULL,
            model TEXT, input INTEGER, cached INTEGER, output INTEGER, reasoning
            INTEGER, PRIMARY KEY(thread,turn));
        CREATE TABLE IF NOT EXISTS segment( seq INTEGER PRIMARY KEY, root TEXT NOT
            NULL REFERENCES route, thread TEXT NOT NULL, first INTEGER NOT NULL, last
            INTEGER, model TEXT, created INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS timeline
            ON segment(root,seq);
        CREATE UNIQUE INDEX IF NOT EXISTS current_segment
            ON segment(root) WHERE last IS NULL;
        CREATE INDEX IF NOT EXISTS operation_root_phase
            ON operation(root, phase, seq);
        CREATE TABLE IF NOT EXISTS route_hold(root TEXT PRIMARY KEY,seq INTEGER UNIQUE);
        CREATE TABLE IF NOT EXISTS hold_reason(seq INTEGER,reason TEXT,PRIMARY KEY(seq,reason));
        CREATE TABLE IF NOT EXISTS custody(seq INTEGER PRIMARY KEY, owner TEXT, body
            BLOB NOT NULL, reason TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS reservation(thread TEXT PRIMARY KEY, receipt TEXT
            UNIQUE, body BLOB, reason TEXT);
        CREATE TABLE IF NOT EXISTS evidence(seq INTEGER PRIMARY KEY,
            original_revision INTEGER, body_hash TEXT, target TEXT, first INTEGER,
            source_end INTEGER, checked INTEGER DEFAULT 0);
        CREATE TABLE IF NOT EXISTS store_identity( singleton INTEGER PRIMARY KEY
            CHECK(singleton=1), id TEXT UNIQUE NOT NULL);
        INSERT OR IGNORE INTO store_identity VALUES(1, lower(hex(randomblob(16))));
        CREATE TABLE IF NOT EXISTS attribution(seq INTEGER PRIMARY KEY, thread TEXT,
            turn TEXT, cost INTEGER, source TEXT NOT NULL, UNIQUE(thread,turn));
        CREATE TABLE IF NOT EXISTS model_total( root TEXT, agent TEXT, model TEXT,
            input INTEGER, cached INTEGER, output INTEGER, reasoning INTEGER, PRIMARY
            KEY(root,agent,model));
        INSERT OR IGNORE INTO model_total
            SELECT o.root, o.agent, o.model, sum(m.input), sum(m.cached), sum(m.output),
            sum(m.reasoning) FROM operation o
            JOIN attribution a USING(seq) JOIN meter m USING(thread, turn)
            GROUP BY o.root,o.agent,o.model;
        CREATE TABLE IF NOT EXISTS provisional(root TEXT PRIMARY KEY, estimated
            INTEGER, reserved INTEGER);
        INSERT OR IGNORE INTO provisional
            SELECT root, sum(CASE WHEN phase='settled' THEN 0 ELSE estimate END),
            sum(reserved) FROM operation GROUP BY root;
        CREATE TRIGGER IF NOT EXISTS provisional_add AFTER INSERT
            ON operation BEGIN INSERT INTO provisional VALUES(NEW.root, CASE
            WHEN NEW.phase= 'settled' THEN 0 ELSE NEW.estimate END, NEW.reserved)
            ON CONFLICT(root) DO UPDATE SET estimated=estimated+excluded.estimated,
            reserved=reserved+excluded.reserved;
        END;
        CREATE TRIGGER IF NOT EXISTS provisional_update AFTER UPDATE OF phase,
            estimate, reserved ON operation
            BEGIN UPDATE provisional SET estimated=estimated+(CASE
            WHEN NEW.phase='settled' THEN 0 ELSE NEW.estimate END) -(CASE
            WHEN OLD.phase='settled' THEN 0 ELSE OLD.estimate END),
            reserved=reserved+NEW.reserved-OLD.reserved
            WHERE root=NEW.root;
        END;
        CREATE TABLE IF NOT EXISTS provider_delta(
            thread TEXT,turn TEXT,model TEXT,input INTEGER,cached INTEGER,
            output INTEGER,reasoning INTEGER, PRIMARY KEY(thread,turn,model));
        CREATE INDEX IF NOT EXISTS closable ON operation(root,seq) WHERE phase IN ('possible','confirmed','superseded') AND reserved=0 AND estimate>0;
        CREATE TABLE IF NOT EXISTS billing(kind TEXT,seq INTEGER PRIMARY KEY,unknown_context INTEGER);
        CREATE TABLE IF NOT EXISTS diagnostic(root TEXT PRIMARY KEY,partial INTEGER NOT NULL,side INTEGER NOT NULL,unknown INTEGER NOT NULL);
        INSERT OR IGNORE INTO diagnostic
            SELECT o.root,count(CASE WHEN a.source IN ('partialMainLoop','unmeasured') THEN 1 END),
            sum(CASE WHEN b.kind='sideEstimate' THEN o.estimate ELSE 0 END),
            sum(CASE WHEN o.phase NOT IN ('settled','cancelled','rejected','superseded') THEN coalesce(b.unknown_context,0) ELSE 0 END)
            FROM operation o LEFT JOIN attribution a USING(seq) LEFT JOIN billing b USING(seq) GROUP BY o.root;
        CREATE TRIGGER IF NOT EXISTS diagnostic_insert AFTER INSERT ON operation BEGIN
            INSERT OR IGNORE INTO diagnostic VALUES(NEW.root,0,0,0);
        END;
        CREATE TRIGGER IF NOT EXISTS measure_partial AFTER INSERT ON attribution WHEN NEW.source IN ('unmeasured','partialMainLoop') BEGIN
            UPDATE diagnostic SET partial=partial+1 WHERE root=(SELECT root FROM operation WHERE seq=NEW.seq);
        END;
        CREATE TRIGGER IF NOT EXISTS correct_partial AFTER UPDATE OF source ON attribution BEGIN
            UPDATE diagnostic SET partial=partial+(NEW.source IN ('unmeasured','partialMainLoop'))-(OLD.source IN ('unmeasured','partialMainLoop'))
            WHERE root=(SELECT root FROM operation WHERE seq=NEW.seq);
        END;
        CREATE TRIGGER IF NOT EXISTS measure_billing AFTER INSERT ON billing BEGIN
            UPDATE diagnostic SET side=side+CASE WHEN NEW.kind='sideEstimate' THEN (SELECT estimate FROM operation WHERE seq=NEW.seq) ELSE 0 END,
            unknown=unknown+CASE WHEN (SELECT phase FROM operation WHERE seq=NEW.seq) NOT IN ('settled','cancelled','rejected','superseded') THEN NEW.unknown_context ELSE 0 END
            WHERE root=(SELECT root FROM operation WHERE seq=NEW.seq);
        END;
        CREATE TRIGGER IF NOT EXISTS adjust_diagnostic AFTER UPDATE OF estimate,phase ON operation BEGIN
            UPDATE diagnostic SET side=side+CASE WHEN (SELECT kind FROM billing WHERE seq=NEW.seq)='sideEstimate' THEN NEW.estimate-OLD.estimate ELSE 0 END,
            unknown=unknown+coalesce((SELECT unknown_context FROM billing WHERE seq=NEW.seq),0)
              *((NEW.phase NOT IN ('settled','cancelled','rejected','superseded'))-(OLD.phase NOT IN ('settled','cancelled','rejected','superseded'))) WHERE root=NEW.root;
        END;
        CREATE TABLE IF NOT EXISTS staged(owner TEXT PRIMARY KEY,root TEXT,bytes INTEGER,hash TEXT);
        CREATE INDEX IF NOT EXISTS staged_hash ON staged(hash);
        CREATE TABLE IF NOT EXISTS retired_blob(hash TEXT PRIMARY KEY);
        INSERT OR IGNORE INTO staged(owner,root,bytes)
           SELECT 'o:'||c.seq,o.root,length(c.body) FROM custody c JOIN operation o USING(seq);
        INSERT OR IGNORE INTO staged(owner,root,bytes)
           SELECT 'r:'||r.thread,coalesce(m.root,r.thread),length(r.body) FROM reservation r LEFT JOIN member m USING(thread);
        CREATE TRIGGER IF NOT EXISTS retire_body AFTER DELETE ON custody BEGIN
           INSERT OR IGNORE INTO retired_blob SELECT hash FROM staged WHERE owner='o:'||OLD.seq AND hash IS NOT NULL;
           DELETE FROM staged WHERE owner='o:'||OLD.seq;
        END;
        CREATE TRIGGER IF NOT EXISTS retire_reservation AFTER DELETE ON reservation BEGIN
           INSERT OR IGNORE INTO retired_blob SELECT hash FROM staged WHERE owner='r:'||OLD.thread AND hash IS NOT NULL;
           DELETE FROM staged WHERE owner='r:'||OLD.thread;
        END;
        CREATE TABLE IF NOT EXISTS turn_binding(seq INTEGER PRIMARY KEY,turn TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS turn_alias(thread TEXT,turn TEXT,prompt TEXT,PRIMARY KEY(thread,turn));
        CREATE TABLE IF NOT EXISTS attributed_delta(seq INTEGER PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS gaps(thread TEXT,turn TEXT,input INTEGER,output INTEGER,
            PRIMARY KEY(thread,turn));
        CREATE TABLE IF NOT EXISTS model_policy(agent TEXT,model TEXT,baseline INTEGER DEFAULT 0,
            warn INTEGER,warned INTEGER DEFAULT 0,cut INTEGER DEFAULT 0,PRIMARY KEY(agent,model));
        CREATE TABLE IF NOT EXISTS cutoff(root TEXT PRIMARY KEY,seq INTEGER);
        CREATE TRIGGER IF NOT EXISTS correct_old_period AFTER UPDATE OF estimate,reserved,phase
            ON operation BEGIN
            UPDATE period SET baseline=baseline+
              CASE WHEN NEW.reserved=0 AND NEW.phase NOT IN ('queued','held','dispatching','unknown')
              THEN NEW.estimate ELSE 0 END-
              CASE WHEN OLD.reserved=0 AND OLD.phase NOT IN ('queued','held','dispatching','unknown')
              THEN OLD.estimate ELSE 0 END
              WHERE root=NEW.root AND NEW.seq<=(SELECT seq FROM cutoff WHERE root=NEW.root);
            UPDATE model_policy SET baseline=baseline+
              CASE WHEN NEW.reserved=0 THEN NEW.estimate ELSE 0 END-
              CASE WHEN OLD.reserved=0 THEN OLD.estimate ELSE 0 END
              WHERE agent=NEW.agent AND model=NEW.model AND NEW.seq<=cut;
            END;
        CREATE TABLE IF NOT EXISTS pending_anchor(seq INTEGER, anchor TEXT, PRIMARY
            KEY(seq, anchor));
        CREATE TABLE IF NOT EXISTS delivered(destination TEXT, source TEXT, anchor
            TEXT, PRIMARY KEY(destination, source, anchor));
        CREATE TABLE IF NOT EXISTS period(root TEXT PRIMARY KEY, baseline INTEGER
            DEFAULT 0, warned INTEGER DEFAULT 0);
        CREATE TABLE IF NOT EXISTS awaiting(seq INTEGER PRIMARY KEY, thread TEXT NOT
            NULL, first INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS pending_turn
            ON awaiting(thread,seq);
        CREATE TABLE IF NOT EXISTS stream(thread TEXT PRIMARY KEY, reset INTEGER
            DEFAULT 0, last_turn TEXT);
        CREATE INDEX IF NOT EXISTS startup_phase ON operation(phase,seq);
        CREATE INDEX IF NOT EXISTS pending_cost ON operation(root,seq) WHERE reserved>0;
        CREATE INDEX IF NOT EXISTS model_cost ON operation(agent,model,seq) WHERE reserved>0;
        CREATE INDEX IF NOT EXISTS prior_messages ON operation(target,seq) WHERE handoff_hash IS NOT NULL;
        CREATE INDEX IF NOT EXISTS proof_lookup ON evidence(target,body_hash,first);
        CREATE INDEX IF NOT EXISTS coverage_source ON delivered(source);
        CREATE INDEX IF NOT EXISTS recent_delivery ON delivered(destination);
        CREATE INDEX IF NOT EXISTS custody_reason ON custody(reason,seq);
        CREATE INDEX IF NOT EXISTS reservation_reason ON reservation(reason);
        CREATE INDEX IF NOT EXISTS active_hold ON hold_reason(reason,seq);
        CREATE INDEX IF NOT EXISTS recent_turns ON attribution(thread,seq);
        CREATE INDEX IF NOT EXISTS recent_operations ON operation(target,seq);
        DROP TRIGGER IF EXISTS preserve_estimate;
        CREATE TABLE IF NOT EXISTS coverage( destination TEXT NOT NULL, source TEXT
            NOT NULL, ordinal INTEGER NOT NULL, PRIMARY KEY(destination,source));",
    )?;
    install_indexes(db)
}

// Keep the timeline cursor independent of ordinary sends and budget updates.
fn install_indexes(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS source_identity(thread TEXT PRIMARY KEY REFERENCES member(thread) ON DELETE CASCADE,scope TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS member_guard(thread TEXT PRIMARY KEY REFERENCES member(thread) ON DELETE CASCADE,settings TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS dispatch_guard(seq INTEGER PRIMARY KEY REFERENCES operation(seq),settings TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS handoff_item(seq INTEGER PRIMARY KEY REFERENCES operation(seq),thread TEXT NOT NULL,ordinal INTEGER NOT NULL,item TEXT,turn TEXT);
        CREATE INDEX IF NOT EXISTS handoff_item_thread ON handoff_item(thread,ordinal);
        CREATE TABLE IF NOT EXISTS history_version(root TEXT PRIMARY KEY, value INTEGER NOT NULL);
        CREATE TRIGGER IF NOT EXISTS history_segment_insert AFTER INSERT ON segment BEGIN
          INSERT INTO history_version VALUES(NEW.root,1) ON CONFLICT(root) DO UPDATE SET value=value+1;
        END;
        CREATE TRIGGER IF NOT EXISTS history_segment_update AFTER UPDATE ON segment BEGIN
          INSERT INTO history_version VALUES(NEW.root,1) ON CONFLICT(root) DO UPDATE SET value=value+1;
        END;
        CREATE TRIGGER IF NOT EXISTS history_segment_delete AFTER DELETE ON segment BEGIN
          INSERT INTO history_version VALUES(OLD.root,1) ON CONFLICT(root) DO UPDATE SET value=value+1;
        END;
        CREATE TRIGGER IF NOT EXISTS history_member_insert AFTER INSERT ON member BEGIN
          INSERT INTO history_version VALUES(NEW.root,1) ON CONFLICT(root) DO UPDATE SET value=value+1;
        END;
        CREATE TRIGGER IF NOT EXISTS history_member_delete AFTER DELETE ON member BEGIN
          INSERT INTO history_version VALUES(OLD.root,1) ON CONFLICT(root) DO UPDATE SET value=value+1;
        END;
        CREATE TRIGGER IF NOT EXISTS history_route_update AFTER UPDATE OF active ON route WHEN NEW.active!=OLD.active BEGIN
          INSERT INTO history_version VALUES(NEW.root,1) ON CONFLICT(root) DO UPDATE SET value=value+1;
        END;
        CREATE TABLE IF NOT EXISTS staged_size(root TEXT PRIMARY KEY,bytes INTEGER NOT NULL CHECK(bytes>=0));
        CREATE TRIGGER IF NOT EXISTS staged_added AFTER INSERT ON staged BEGIN
          INSERT INTO staged_size VALUES('',NEW.bytes),(NEW.root,NEW.bytes)
          ON CONFLICT(root) DO UPDATE SET bytes=bytes+excluded.bytes;
        END;
        CREATE TRIGGER IF NOT EXISTS staged_removed AFTER DELETE ON staged BEGIN
          UPDATE staged_size SET bytes=bytes-OLD.bytes WHERE root IN ('',OLD.root);
          DELETE FROM staged_size WHERE root=OLD.root AND bytes=0 AND root!='';
        END;")?;
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM staged_size WHERE root='')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        db.execute_batch(
            "INSERT INTO staged_size SELECT '',coalesce(sum(bytes),0) FROM staged
            UNION ALL SELECT root,sum(bytes) FROM staged GROUP BY root;",
        )?;
    }
    Ok(())
}

#[derive(Default)]
struct Route {
    projection: Option<Arc<RetainedProjection>>,
    gap: Option<String>,
    reviewed_access: Vec<String>,
    earlier: Vec<String>,
    delivered: std::collections::HashSet<String>,
    root: String,
    active: String,
    destination: Option<String>,
    revision: i64,
    cursor: Option<u64>,
    spent: u64,
    limit: Option<u64>,
    warn: Option<u64>,
}

impl Route {
    fn replace_deleted(&mut self, deleted: impl FnOnce(&str) -> bool) {
        if self.destination.as_deref().is_some_and(deleted) {
            self.gap = self.destination.take();
            self.delivered.clear();
            self.cursor = None;
        }
    }
}

fn route(db: &Connection, source: &str, agent: &str) -> rusqlite::Result<Route> {
    let mut stmt = db.prepare_cached(
        "SELECT r.root, r.active, r.revision, r.limit_tokens, r.warn, dest.thread, c.ordinal,
                max(0,r.exposure-coalesce(p.baseline,0))
         FROM member src JOIN route r ON r.root=src.root
         LEFT JOIN member dest ON dest.root=r.root AND dest.agent=?2
         LEFT JOIN coverage c ON c.destination=dest.thread AND c.source=src.thread
         LEFT JOIN period p ON p.root=r.root WHERE src.thread=?1",
    )?;
    let found = stmt
        .query_row(params![source, agent], |row| {
            Ok(Route {
                root: row.get(0)?,
                active: row.get(1)?,
                revision: row.get(2)?,
                limit: row.get(3)?,
                warn: row.get(4)?,
                destination: row.get(5)?,
                cursor: row.get(6)?,
                spent: row.get(7)?,
                ..Route::default()
            })
        })
        .optional()?;
    Ok(found.unwrap_or_else(|| Route {
        root: source.into(),
        active: source.into(),
        ..Route::default()
    }))
}

// A guard is written with the approved operation, then installed with its
// destination. It survives a lost confirmation and a subsequent process restart.
fn target_from_db(
    db: &Connection,
    thread: &str,
    agent: &str,
    model: &str,
    account: Option<String>,
) -> Result<arco_agent_api::WriteTarget> {
    let raw: Option<String> = db
        .prepare_cached("SELECT settings FROM member_guard WHERE thread=?")
        .map_err(internal)?
        .query_row([thread], |r| r.get(0))
        .optional()
        .map_err(internal)?;
    if let Some(raw) = raw {
        let guard: arco_agent_api::WriteTarget = serde_json::from_str(&raw).map_err(internal)?;
        if guard.agent != agent || guard.model != model || guard.account != account {
            return Err(bad_request(
                "The saved model or account changed. Review the destination before sending.",
            ));
        }
        Ok(guard)
    } else {
        Ok(arco_agent_api::WriteTarget {
            agent: agent.to_owned(),
            account,
            model: model.to_owned(),
            access: None,
        })
    }
}

fn bind_source(db: &Connection, s: &ThreadOpenResult, account: Option<String>) -> Result<()> {
    let id = &s.thread.id;
    let scope = source_scope(&s.thread, account.as_deref())?;
    db.execute(
        "INSERT OR IGNORE INTO source_identity VALUES(?,?)",
        params![id, scope],
    )
    .map_err(internal)?;
    if !same_source(db, id, &scope)? {
        return Err(bad_request(
            "The source account changed. Reopen the original account.",
        ));
    }
    if let Some(model) = s
        .options
        .iter()
        .find(|o| o.category == ConfigCategory::Model)
    {
        let guard = arco_agent_api::WriteTarget {
            agent: s.thread.agent_id.clone(),
            account,
            model: model.current_value.clone(),
            access: Some(access(&s.options)),
        };
        db.execute(
            "INSERT OR IGNORE INTO member_guard VALUES(?,?)",
            params![id, serde_json::to_string(&guard).map_err(internal)?],
        )
        .map_err(internal)?;
    }
    Ok(())
}

fn promote_target(db: &Connection, seq: i64, id: &str) -> rusqlite::Result<()> {
    db.execute("INSERT OR REPLACE INTO member_guard(thread,settings) SELECT ?2,settings FROM dispatch_guard WHERE seq=?1",params![seq,id])?;
    Ok(())
}

impl Core {
    pub(crate) async fn remember_explicit_settings(
        self: &Arc<Self>,
        thread: String,
        agent: String,
        options: &[arco_proto::ConfigOption],
    ) -> Result<()> {
        let Some(model) = options.iter().find(|o| o.category == ConfigCategory::Model) else {
            return Ok(());
        };
        let guard = arco_agent_api::WriteTarget {
            account: self.target_account(&agent).flatten(),
            agent,
            model: model.current_value.clone(),
            access: Some(access(options)),
        };
        self.ledger(move|db|{
            db.execute("INSERT OR REPLACE INTO member_guard(thread,settings) SELECT thread,?2 FROM member WHERE thread=?1",
                params![thread,serde_json::to_string(&guard).map_err(internal)?]).map_err(internal)?;
            Ok(())
        }).await
    }
}

fn guard_model_id(db: &Connection, agent: &str, model: &str) -> Result<()> {
    let ambiguous = matches!(
        model.trim().to_ascii_lowercase().as_str(),
        "" | "default" | "auto" | "unknown" | "opus" | "sonnet" | "haiku" | "opusplan"
    );
    if ambiguous
        && db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM model_budget WHERE agent=? AND limit_tokens>0)",
                [agent],
                |row| row.get::<_, bool>(0),
            )
            .map_err(internal)?
    {
        return Err(AgentError::new(
            ErrorCode::Busy,
            "Choose a concrete model ID before sending under a model limit",
        ));
    }
    Ok(())
}

fn check_model(
    db: &Connection,
    agent: &str,
    model: &str,
    limit: Option<u64>,
    extra: u64,
) -> Result<()> {
    if let Some(limit) = limit {
        db.execute(
            "INSERT INTO model_budget(agent,model,limit_tokens) VALUES(?,?,?)
                ON CONFLICT(agent, model) DO UPDATE
                SET limit_tokens=excluded.limit_tokens",
            params![agent, model, limit],
        )
        .map_err(internal)?;
    }
    guard_model_id(db, agent, model)?;
    let paused = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM model_budget LEFT JOIN model_policy USING(agent,model)
                WHERE agent=? AND model=? AND limit_tokens>0
                AND max(0,exposure-coalesce(baseline,0))+?>limit_tokens)",
            params![agent, model, extra],
            |row| row.get::<_, bool>(0),
        )
        .map_err(internal)?;
    if paused {
        return Err(AgentError::new(
            ErrorCode::Busy,
            "Model budget paused this send",
        ));
    }
    Ok(())
}

use arco_proto::conversation::estimate;

fn warning_threshold(room: Option<u64>, context: u64, body: u64) -> Option<u64> {
    // Largest estimated submission still strictly below the warning, plus one.
    room.map(|remaining| {
        let fixed = context
            .saturating_add(64)
            .saturating_mul(3)
            .saturating_add(1024);
        if remaining <= fixed {
            return 0;
        }
        let per_request = (remaining - fixed - 1) / 3;
        (per_request * 4 / 5 + 1).saturating_sub(body)
    })
}

/// Share no more than the short ceiling without reliable capacity data.
/// A known window leaves a quarter (at least 16k, at most half for small
/// windows) for the provider, tools and reply. Both inputs have a 25% margin.
fn handoff_capacity(
    ceiling: u64,
    window: Option<u64>,
    used: Option<u64>,
    body: u64,
) -> (u64, Option<u64>, u64) {
    let fallback = ceiling.min(arco_proto::conversation::SHORT_CONTEXT);
    let Some(window) = window.filter(|w| *w > 0) else {
        return (fallback, None, 0);
    };
    let reserve = window.div_ceil(4).max(16_000).min(window.div_ceil(2));
    let remaining = used.map(|u| window.saturating_sub(u));
    let room = remaining
        .unwrap_or(window / 2)
        .saturating_sub(reserve)
        .saturating_sub(64);
    let safe = (room / 5 * 4 + (room % 5) * 4 / 5).saturating_sub(body);
    (
        safe.min(if used.is_some() { ceiling } else { fallback }),
        remaining,
        reserve,
    )
}

fn target_capacity(dest: &ThreadOpenResult, model: &str) -> (Option<u64>, Option<u64>) {
    let current = dest
        .options
        .iter()
        .find(|o| o.category == ConfigCategory::Model)
        .map(|o| o.current_value.as_str())
        .or(dest.thread.model.as_deref());
    // A switch can shrink the model window. Do not reuse another model's limit.
    if current.is_some_and(|m| m != model) {
        return (None, None);
    }
    let last = dest.usage.last_turn.as_ref();
    let window = last
        .and_then(|u| u.context_window)
        .or_else(|| dest.usage.total.as_ref().and_then(|u| u.context_window));
    let used = last
        .and_then(|u| u.context_used)
        .or_else(|| dest.usage.total.as_ref().and_then(|u| u.context_used));
    (window, used)
}

fn occupancy(s: &ThreadOpenResult) -> Option<u64> {
    let last = s.usage.last_turn.as_ref()?;
    if s.thread.agent_id == "claude" {
        last.context_used
    } else {
        last.context_used.or(last.input)
    }
}

// Without a reliable request-count history use three requests per turn.
// The output allowance is tracked separately so measured usage replaces both.
fn reserve_requests(context: u64, submitted: u64, requests: u64) -> Result<u64> {
    // Round the local estimate up by 25%. Native context is already in tokens.
    submitted
        .checked_add(submitted.div_ceil(4))
        .and_then(|n| context.checked_add(n))
        .and_then(|n| n.checked_add(64))
        .and_then(|n| n.checked_mul(requests))
        .filter(|n| *n <= i64::MAX as u64 - 1024)
        .ok_or_else(|| bad_request("Invalid usage counter"))
}

fn reserve(context: u64, submitted: u64) -> Result<u64> {
    reserve_requests(context, submitted, 3)
}

fn blocks(content: &[ContentBlock]) -> u64 {
    content
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } => estimate(text),
            ContentBlock::Image { .. } => 2048,
            ContentBlock::File { path, .. } => estimate(path),
        })
        .sum()
}

// ACP may collapse adjacent text blocks in both a live echo and replay.
// A known text digest alone is not provenance. Match the native position and
// any correlated item and turn before hashing the candidate's first block.
#[derive(serde::Serialize, Clone)]
struct PrefixProof {
    ordinal: u64,
    item: Option<String>,
    turn: Option<String>,
    bytes: usize,
    hash: String,
}

fn remember_prefix(db: &Connection, seq: i64, id: &str) -> rusqlite::Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO handoff_item(seq,thread,ordinal,turn)
        SELECT e.seq,?2,max(1,e.first),b.turn FROM evidence e JOIN operation o USING(seq)
        LEFT JOIN turn_binding b USING(seq)
        WHERE e.seq=?1 AND e.target=?2 AND o.handoff_hash IS NOT NULL AND o.handoff_bytes>0
        AND o.phase NOT IN ('rejected','cancelled')",
        params![seq, id],
    )?;
    Ok(())
}

fn prior_prefixes(db: &Connection, id: &str) -> Result<Vec<PrefixProof>> {
    let mut q = db
        .prepare_cached(
            "SELECT h.ordinal,h.item,h.turn,o.handoff_bytes,o.handoff_hash
        FROM handoff_item h JOIN operation o USING(seq)
        WHERE h.thread=? AND o.phase NOT IN ('cancelled','rejected')
        ORDER BY h.ordinal DESC LIMIT 512",
        )
        .map_err(internal)?;
    let mut prefixes = q
        .query_map([id], |row| {
            Ok(PrefixProof {
                ordinal: row.get(0)?,
                item: row.get(1)?,
                turn: row.get(2)?,
                bytes: row.get(3)?,
                hash: row.get(4)?,
            })
        })
        .map_err(internal)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(internal)?;
    prefixes.reverse();
    Ok(prefixes)
}

fn verified_prefix(
    text: &str,
    prefixes: &[PrefixProof],
    ordinal: u64,
    item: &str,
    turn: Option<&str>,
) -> Result<Option<usize>> {
    let start = prefixes.partition_point(|p| p.ordinal < ordinal);
    for p in prefixes[start..]
        .iter()
        .take_while(|p| p.ordinal == ordinal)
    {
        if p.item.as_deref().is_some_and(|i| i != item)
            || p.turn.as_deref().is_some_and(|t| Some(t) != turn)
        {
            continue;
        }
        if let Some(prefix) = text.get(..p.bytes) {
            if digest(prefix)? == p.hash {
                return Ok(Some(p.bytes));
            }
        }
    }
    Ok(None)
}

fn strip_prior_handoffs(prefixes: &[PrefixProof], s: &mut ThreadOpenResult) -> Result<()> {
    if prefixes.is_empty() {
        return Ok(());
    }
    for item in &mut s.items {
        let ItemKind::UserMessage { content } = &mut item.kind else {
            continue;
        };
        let Some(ContentBlock::Text { text }) = content.first_mut() else {
            continue;
        };
        if let Some(bytes) = verified_prefix(
            text,
            prefixes,
            item.ordinal,
            &item.id,
            item.turn_id.as_deref(),
        )? {
            text.drain(..bytes);
            if text.is_empty() {
                content.remove(0);
            }
        }
    }
    Ok(())
}

pub(crate) fn redact(text: &str) -> std::borrow::Cow<'_, str> {
    use std::sync::LazyLock;
    static PATTERN: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r#"(?i)-----BEGIN [^-\r\n]*PRIVATE KEY-----[\s\S]*?"#,
            r#"(?:-----END [^-\r\n]*PRIVATE KEY-----|$)"#,
            r#"|[a-z][a-z0-9+.-]*://[^\s/@]+:[^\s/@]+@"#,
            r#"|(?-u:\b)(?:sk[-_]|gh[pousr]_|github_pat_|"#,
            r#"akia|asia|xox[baprs]-|aiza|npm_|hf_)[a-z0-9_.-]{10,}"#,
            r#"|(?-u:\b)eyJ[\w-]+\.[\w-]+\.[\w.-]+"#,
            r#"|(?-u:\b)bearer[ \t]+[a-z0-9._~+/=-]{8,}"#,
            r#"|["']?(?-u:\b)(?:password|passwd|token|secret|(?:client|api|access|refresh)"#,
            r#"[-_]?(?:secret|key|token))["']?[ \t]*[:=][ \t]*"#,
            r#"(?:"[^"\r\n]*"|'[^'\r\n]*'|[^\s,;}\]]+)"#,
            r#"|(?-u:\b)authorization[ \t]*:[ \t]*(?:basic|bearer)[ \t]+[^\s,;]+"#
        ))
        .expect("static redaction expression")
    });
    PATTERN.replace_all(text, "<redacted>")
}

fn command(content: &[ContentBlock]) -> bool {
    content
        .iter()
        .find_map(|c| match c {
            ContentBlock::Text { text } => Some(text.trim_start().starts_with('/')),
            _ => None,
        })
        .unwrap_or(false)
}

use arco_agent_api::reviewed_access as access;
fn anchor(_snapshot: &ThreadOpenResult, section: &Section) -> Result<String> {
    full_anchor(section)
}

fn full_anchor(section: &Section) -> Result<String> {
    digest((
        &section.evidence,
        if section.evidence.starts_with("stable/") {
            0
        } else {
            section.ordinal
        },
        section.occurrence,
        &section.kind,
        &section.text,
    ))
}

/// Filter the complete bounded log, including any PEM opening line, before
/// either projection or rendering cuts a suffix. Never scan an unlimited log.
pub(crate) fn safe_log_tail(text: &str, limit: usize) -> String {
    if text.len() > 256 * 1024 {
        return "[large log omitted]".into();
    }
    let clean = redact(text);
    static END: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)-----END [^-\r\n]*KEY-----").expect("key boundary")
    });
    if END.is_match(&clean) {
        return "[redacted key block]".into();
    }
    if clean.len() <= limit {
        return clean.into_owned();
    }
    let start = clean.ceil_char_boundary(clean.len() - limit);
    clean[start..]
        .split_once('\n')
        .map_or_else(|| "[long output omitted]".into(), |(_, s)| s.into())
}
fn excerpt(text: &str) -> String {
    safe_log_tail(text, 1536)
}

fn tool_evidence(tool: &arco_proto::ToolCall, cwd: Option<&str>) -> (u8, &'static str, String) {
    use arco_proto::{ToolContent, ToolKind, ToolStatus};
    let terminal = tool.content.iter().rev().find_map(|c| match c {
        ToolContent::Terminal {
            command,
            exit_code,
            output,
            ..
        } => Some((command.as_deref(), *exit_code, output.as_str())),
        _ => None,
    });
    let exit = terminal
        .and_then(|(_, code, _)| code.map(i64::from))
        .or_else(|| {
            tool.output
                .as_ref()
                .and_then(|o| o.get("exitCode").or_else(|| o.get("exit_code")))
                .and_then(|n| n.as_i64())
        });
    let command = terminal
        .and_then(|t| t.0)
        .or_else(|| tool.input.as_ref()?.get("command")?.as_str())
        .unwrap_or(&tool.title);
    let failed = tool.status == ToolStatus::Failed || exit.is_some_and(|code| code != 0);
    let files = tool
        .locations
        .iter()
        .take(4)
        .filter_map(|loc| {
            let path = std::path::Path::new(&loc.path);
            if path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return path.file_name()?.to_str();
            }
            if path.is_relative() && !loc.path.contains(':') && !loc.path.starts_with('\\') {
                return Some(loc.path.as_str());
            }
            cwd.and_then(|base| path.strip_prefix(base).ok())
                .and_then(|p| p.to_str())
                .or_else(|| path.file_name()?.to_str())
        })
        .collect::<Vec<_>>()
        .join(", ");
    let mut text = format!(
        "{:?} · {} · {}",
        tool.kind,
        tool.name.as_deref().unwrap_or(""),
        redact(command).chars().take(1024).collect::<String>()
    );
    if !files.is_empty() {
        text.push_str(&format!(" · {files}"))
    }
    if let Some(code) = exit {
        text.push_str(&format!(" · exit {code}"))
    } else if tool.kind == ToolKind::Execute {
        text.push_str(" · exit unknown")
    } else {
        text.push_str(&format!(" · {:?}", tool.status))
    }
    if failed {
        let error = tool
            .output
            .as_ref()
            .and_then(|v| {
                v.get("error")
                    .or_else(|| v.get("message"))
                    .unwrap_or(v)
                    .as_str()
            })
            .or_else(|| {
                tool.content.iter().rev().find_map(|c| match c {
                    ToolContent::Text { text } => Some(text.as_str()),
                    _ => None,
                })
            });
        for detail in [terminal.map(|t| t.2), error]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
        {
            text.push_str(&format!(" · {}", excerpt(detail)));
        }
        return (1, "Failure evidence", text);
    }
    if tool.kind == ToolKind::Execute {
        (3, "Command", text)
    } else {
        (2, "Change", text)
    }
}

/// The ceiling follows task complexity. Never pad an inexpensive handoff to it.
fn automatic_allowance(sample: &ThreadOpenResult, more: u8) -> u64 {
    use arco_proto::conversation::{COMPLEX_CONTEXT, SHORT_CONTEXT};
    let mut actions = 0;
    let mut turns = 0;
    let mut bytes = 0;
    for item in &sample.items {
        match &item.kind {
            ItemKind::ToolCall(_) | ItemKind::Plan { .. } | ItemKind::Notice { .. } => actions += 1,
            ItemKind::UserMessage { content } => {
                turns += 1;
                bytes += content
                    .iter()
                    .map(|b| {
                        if let ContentBlock::Text { text } = b {
                            text.len()
                        } else {
                            0
                        }
                    })
                    .sum::<usize>();
            }
            _ => {}
        }
    }
    if more > 0 || sample.has_more || actions >= 8 || turns >= 12 || bytes > 96 * 1024 {
        COMPLEX_CONTEXT
    } else {
        SHORT_CONTEXT
    }
}

fn shortened_quote(value: &str, bytes: usize) -> String {
    if value.len() <= bytes {
        return value.into();
    }
    let half = bytes / 2;
    let start = value.floor_char_boundary(half);
    let end = value.ceil_char_boundary(value.len().saturating_sub(half));
    format!("{}\n[… excerpt …]\n{}", &value[..start], &value[end..])
}

fn select_history(history: Vec<Section>, budget: u64, omissions: &mut Vec<String>) -> Vec<Section> {
    let header = arco_proto::conversation::HANDOFF_HEADER;
    let mut left = budget.saturating_sub(estimate(header) + 2);
    let mut output = Vec::new();
    let mut recent = Vec::new();
    let mut goals = Vec::new();
    let mut evidence = Vec::new();
    let mut rest = Vec::new();
    let mut slots = std::collections::HashSet::new();
    let mut oldest = BTreeMap::<String, Vec<u64>>::new();
    for s in history.iter().rev().filter(|s| s.kind == "User") {
        let list = oldest.entry(s.source.clone()).or_default();
        if list.len() < 4 {
            list.push(s.ordinal);
        }
    }
    let mut seen = std::collections::HashSet::new();
    for mut s in history {
        if s.kind == "User" {
            if recent.len() < 3 {
                recent.push(s);
            } else if oldest
                .get(&s.source)
                .is_some_and(|v| v.contains(&s.ordinal))
            {
                goals.push(s);
            } else {
                rest.push(s);
            }
        } else {
            if !seen.insert((s.source.clone(), s.kind.clone(), s.text.clone())) {
                continue;
            }
            let first = slots.insert((s.source.clone(), s.kind.clone()));
            if s.kind == "Assistant · unverified" {
                if !first {
                    continue;
                }
                if s.text.len() > 8192 {
                    s.excerpt_key = full_anchor(&s).ok().map(|key| format!("excerpt/{key}"));
                    s.text = shortened_quote(&s.text, 8192);
                    omissions.push("History excerpt".into());
                }
            }
            if first {
                evidence.push(s);
            } else {
                rest.push(s);
            }
        }
    }
    // Never promote model assertions to user decisions. Protect one slot per evidence
    // category before allocating the remaining space to recent verbatim history.
    goals.sort_by_key(|s| s.ordinal);
    evidence.sort_by_key(|s| match s.kind.as_str() {
        "Failure evidence" | "Error notice" => 0,
        "Change" => 1,
        "Assistant · unverified" => 2,
        "Proposed next steps" => 3,
        _ => 4,
    });
    let key_count = recent.len() + goals.len() + evidence.len();
    let mut remaining_bytes = arco_proto::conversation::HANDOFF_MAX_BYTES - header.len() - 2;
    for (index, mut section) in recent
        .into_iter()
        .chain(goals)
        .chain(evidence)
        .chain(rest)
        .enumerate()
    {
        if left < 8 || output.len() >= 1024 {
            omissions.push("Token allowance".into());
            break;
        }
        let quota = if index < key_count {
            let protect = (key_count - index - 1).min(10) as u64;
            left.saturating_sub((left / 12).min(480) * protect)
                .min((budget / 4).max(256))
        } else {
            left
        };
        let mut encoded = render_section(&section);
        let mut cost = estimate(&encoded) + 1;
        if (cost > quota || encoded.len() > remaining_bytes)
            && index < key_count
            && section.text.len() > 96
        {
            let cap = quota
                .saturating_sub(estimate(&encoded).saturating_sub(estimate(&section.text)) + 18);
            if cap > 24 {
                if section.excerpt_key.is_none() {
                    section.excerpt_key = full_anchor(&section)
                        .ok()
                        .map(|key| format!("excerpt/{key}"));
                }
                section.text = shortened_quote(
                    &section.text,
                    (cap as usize).saturating_mul(2).min(remaining_bytes),
                );
                encoded = render_section(&section);
                cost = estimate(&encoded) + 1;
                omissions.push("History excerpt".into());
            }
        }
        if cost > quota || encoded.len() > remaining_bytes {
            omissions.push("Token allowance".into());
            continue;
        }
        remaining_bytes -= encoded.len();
        left -= cost;
        output.push(section);
    }
    // Priority allocates space only. An ordinal is comparable within one
    // native member. Do not imply a global clock across providers.
    output.sort_by_key(|s| (std::cmp::Reverse(s.member_rank), s.ordinal, s.occurrence));
    output
}

struct LiveOrigin {
    actor: std::sync::Weak<crate::sessions::Thread>,
    revision: (u64, u64, u64, u64, usize),
    pages: u8,
}
struct HandoffCache {
    origin: Option<LiveOrigin>,
    allowance: u64,
    projection: Option<Arc<RetainedProjection>>,
    key: String,
    created: std::time::Instant,
    sections: Vec<Section>,
    omissions: Vec<String>,
    access: Vec<String>,
}

fn extract(
    snapshot: &ThreadOpenResult,
    budget: u64,
    delivered: &std::collections::HashSet<String>,
) -> Result<(Vec<Section>, Vec<String>)> {
    use arco_proto::{
        ItemKind::*, NoticeLevel, RequestBody, RequestResolution, ToolKind, ToolStatus,
    };
    let mut omitted = std::collections::BTreeSet::new();
    if snapshot.has_more {
        omitted.insert("Older history outside loaded window");
    }
    let source = format!(
        "{} / {}",
        snapshot.thread.agent_id,
        snapshot.thread.model.as_deref().unwrap_or("unknown model")
    );
    let evidence = digest(&snapshot.thread.id)?;
    let mut bytes = 0;
    let mut count = 0;
    let mut left = budget;
    let mut selected = Vec::new();
    let mut seen_plan = false;
    // Process users first, newest first. No tool output can exhaust their window.
    for users in [true, false] {
        let mut candidates = Vec::new();
        for item in snapshot.items.iter().rev() {
            if matches!(item.kind, UserMessage { .. }) != users {
                continue;
            }
            if count >= 1024 || bytes >= 1024 * 1024 {
                omitted.insert("Extraction window");
                break;
            }
            let mut occurrence = 0;
            let mut push = |rank: u8, kind: &str, raw: &str| {
                if raw.contains("[… oversized history omitted …]") {
                    omitted.insert("History excerpt");
                }
                let index = occurrence;
                occurrence += 1;
                if raw.is_empty() {
                    return;
                }
                if raw.len() > 65536 || raw.len() + bytes > 1024 * 1024 || count >= 1024 {
                    omitted.insert("Extraction window");
                    return;
                }
                count += 1;
                bytes += raw.len();
                let text = redact(raw);
                if text != raw {
                    omitted.insert("Sensitive values redacted");
                }
                candidates.push((
                    rank,
                    Section {
                        kind: kind.into(),
                        text: text.into_owned(),
                        ordinal: item.ordinal,
                        source: source.clone(),
                        evidence: if let Some(ts) = item.ts {
                            format!("stable/{evidence}/{ts}")
                        } else {
                            evidence.clone()
                        },
                        occurrence: index,
                        member_rank: 0,
                        excerpt_key: None,
                    },
                ));
            };
            match &item.kind {
                UserMessage { content } => {
                    for block in content {
                        if let ContentBlock::Text { text } = block {
                            push(0, "User", text);
                        }
                    }
                    if content
                        .iter()
                        .any(|b| !matches!(b, ContentBlock::Text { .. }))
                    {
                        let images = content
                            .iter()
                            .filter(|b| matches!(b, ContentBlock::Image { .. }))
                            .count();
                        let files = content
                            .iter()
                            .filter(|b| matches!(b, ContentBlock::File { .. }))
                            .count();
                        push(
                            2,
                            "Historical attachments",
                            &format!("{images} image(s), {files} file(s), not transferred"),
                        );
                        omitted.insert("Attachments");
                    }
                }
                Plan { entries } if !seen_plan => {
                    seen_plan = true;
                    for e in entries.iter().take(12) {
                        push(
                            4,
                            "Proposed next steps",
                            &format!("{:?} · {}", e.status, e.content),
                        )
                    }
                }
                ToolCall(tool)
                    if matches!(
                        tool.kind,
                        ToolKind::Execute | ToolKind::Edit | ToolKind::Move | ToolKind::Delete
                    ) || tool.status == ToolStatus::Failed =>
                {
                    let (rank, kind, text) = tool_evidence(tool, snapshot.thread.cwd.as_deref());
                    push(rank, kind, &text);
                    if tool.content.iter().any(|c|matches!(c,arco_proto::ToolContent::Terminal{output_deferred:Some(true),exit_code,..} if tool.status==ToolStatus::Failed || exit_code.is_some_and(|n|n!=0))){
                        omitted.insert("Failure output truncated");
                    }
                }
                Notice {
                    level: NoticeLevel::Error,
                    text,
                    ..
                } => push(1, "Error notice", &excerpt(text)),
                Request(req) => {
                    if let RequestBody::Permission { options } = &req.body {
                        let outcome = match &req.resolution {
                            Some(RequestResolution::Selected { option_id }) => options
                                .iter()
                                .find(|o| o.id == *option_id)
                                .map(|o| format!("{:?}", o.kind))
                                .unwrap_or_else(|| "Unknown choice".into()),
                            Some(RequestResolution::Cancelled) => "Cancelled".into(),
                            _ => "Unresolved".into(),
                        };
                        push(
                            1,
                            "Past permission outcome",
                            &format!("{outcome} · {}", req.title),
                        );
                    }
                }
                TurnEnd { stop_reason, .. } if *stop_reason != arco_proto::StopReason::EndTurn => {
                    push(1, "Turn stopped", &format!("{stop_reason:?}"))
                }
                AgentMessage {
                    text,
                    streaming: false,
                } => push(5, "Assistant · unverified", text),
                _ => {}
            }
        }
        // For a complete projection number identical quotes in their original order.
        // Replayed item IDs and ordinal shifts must not turn old content into new evidence.
        if !snapshot.has_more {
            let mut occurrences = std::collections::HashMap::new();
            for (_, section) in candidates.iter_mut().rev() {
                let n = occurrences
                    .entry((
                        section.kind.as_str(),
                        section.text.as_str(),
                        section.occurrence,
                    ))
                    .or_insert(0usize);
                section.evidence = format!("stable/{evidence}/occurrence/{n}");
                *n += 1;
            }
        }
        candidates.sort_by_key(|(rank, s)| (*rank, std::cmp::Reverse(s.ordinal)));
        for (_, s) in candidates {
            if !delivered.is_empty() {
                let legacy = digest((&evidence, s.ordinal, s.occurrence, &s.kind, &s.text))?;
                let key = anchor(snapshot, &s)?;
                if delivered.contains(&legacy)
                    || delivered.contains(&key)
                    || delivered.contains(&format!("excerpt/{key}"))
                {
                    continue;
                }
            }
            let cost = estimate(&render_section(&s)) + 1;
            if cost > left {
                omitted.insert("Token allowance");
                continue;
            }
            left -= cost;
            selected.push(s);
        }
    }
    Ok((selected, omitted.into_iter().map(str::to_owned).collect()))
}

// Snapshot identity is independent of the current account's display label.
// Only a bounded redacted projection is shared between preview and admission.
struct RetainedProjection {
    scope: String,
    body: Vec<u8>,
}
fn source_scope(thread: &ThreadSummary, account: Option<&str>) -> Result<String> {
    digest((
        "retained-v2",
        &thread.id,
        &thread.cwd,
        &thread.agent_id,
        account,
    ))
}

fn same_source(db: &Connection, id: &str, scope: &str) -> Result<bool> {
    db.prepare_cached("SELECT EXISTS(SELECT 1 FROM source_identity WHERE thread=? AND scope=?)")
        .map_err(internal)?
        .query_row(params![id, scope], |row| row.get(0))
        .map_err(internal)
}

fn prepare_history(
    snapshot: &ThreadOpenResult,
    account: Option<&str>,
) -> Result<Option<Arc<RetainedProjection>>> {
    if crate::history::is_codex(&snapshot.thread.agent_id) || snapshot.items.is_empty() {
        return Ok(None);
    }
    let (rows, mut notes) = extract(snapshot, 1024 * 1024, &Default::default())?;
    let mut left = 384 * 1024usize;
    let mut saved = Vec::new();
    for row in rows {
        let Some(room) =
            left.checked_sub(row.text.len() + row.source.len() + row.evidence.len() + 128)
        else {
            notes.push("Extraction window".into());
            break;
        };
        left = room;
        saved.push(row);
    }
    notes.sort();
    notes.dedup();
    let scope = source_scope(&snapshot.thread, account)?;
    let rev = digest((&scope, snapshot.seq, &saved, &notes))?;
    let body = serde_json::to_vec(&(snapshot.seq, rev, saved, notes)).map_err(internal)?;
    if body.len() > 1024 * 1024 {
        return Err(bad_request("History projection too large"));
    }
    Ok(Some(Arc::new(RetainedProjection { scope, body })))
}

fn save_history(db: &Connection, id: &str, projection: &RetainedProjection) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO handoff_history(thread,scope,body) VALUES(?,?,?)",
        params![id, projection.scope, projection.body],
    )
    .map_err(internal)?;
    Ok(())
}

#[cfg(test)]
fn capture_history(db: &Connection, snapshot: &ThreadOpenResult) -> Result<()> {
    if let Some(v) = prepare_history(snapshot, None)? {
        save_history(db, &snapshot.thread.id, &v)?;
    }
    Ok(())
}

type RetainedHistory = (Vec<Section>, Vec<String>);
fn scoped_history(
    db: &Connection,
    thread: &ThreadSummary,
    account: Option<&str>,
) -> Result<Option<RetainedHistory>> {
    let scope = source_scope(thread, account)?;
    let body: Option<Vec<u8>> = db
        .prepare_cached(
            "SELECT body FROM handoff_history WHERE thread=? AND scope=? AND length(body)<=1048576",
        )
        .map_err(internal)?
        .query_row(params![thread.id, scope], |row| row.get(0))
        .optional()
        .map_err(internal)?;
    let Some(body) = body else { return Ok(None) };
    let (seq, rev, rows, notes): (u64, String, Vec<Section>, Vec<String>) =
        serde_json::from_slice(&body).map_err(internal)?;
    if digest((&scope, seq, &rows, &notes))? != rev {
        return Ok(None);
    }
    Ok(Some((rows, notes)))
}

#[cfg(test)]
fn retained_history(db: &Connection, thread: &ThreadSummary) -> Result<Option<RetainedHistory>> {
    scoped_history(db, thread, None)
}

fn approved_anchors(
    snapshot: &ThreadOpenResult,
    sections: &[Section],
    text: &str,
) -> Result<Vec<String>> {
    // A repeated quote cannot prove which occurrence survived an edit.
    let mut counts = BTreeMap::new();
    for s in sections {
        *counts.entry(render_section(s)).or_insert(0usize) += 1;
    }
    let mut quoted = BTreeMap::new();
    for line in text.split_inclusive('\n') {
        *quoted.entry(line).or_insert(0usize) += 1;
    }
    sections
        .iter()
        .filter(|s| {
            let rendered = render_section(s);
            quoted.get(rendered.as_str()).copied().unwrap_or_default() == counts[&rendered]
        })
        .map(|s| match &s.excerpt_key {
            Some(key) => Ok(key.clone()),
            None => anchor(snapshot, s),
        })
        .collect()
}

fn render_section(s: &Section) -> String {
    format!(
        "{}\n",
        serde_json::to_string(&[&s.source, &s.kind, &s.text]).expect("string array")
    )
}
#[cfg(test)]
fn handoff(snapshot: &ThreadOpenResult, cursor: Option<u64>, budget: u64) -> (String, bool) {
    let (sections, omitted) = extract(snapshot, budget, &Default::default()).unwrap();
    (
        sections
            .iter()
            .filter(|s| cursor.is_none_or(|n| s.ordinal > n))
            .map(render_section)
            .collect(),
        !omitted.is_empty(),
    )
}

impl Core {
    pub(crate) fn targets(&self, cwd: &str) -> Vec<Target> {
        let mut targets = Vec::new();
        let settings = self.home.settings();
        self.home.read_state(|state| {
            for (key, entry) in &state.options {
                let Ok((agent_id, Some(version), path, _)) = serde_json::from_str::<CacheKey>(key)
                else {
                    continue;
                };
                if settings
                    .agents
                    .get(&agent_id)
                    .is_some_and(|config| !config.enabled)
                    || path.as_deref() != Some(cwd)
                    || self.detected_options_version(&agent_id).as_ref() != Some(&version)
                {
                    continue;
                }
                let Some(account) = self.target_account(&agent_id) else {
                    continue;
                };
                for option in &entry.options {
                    if option.category != ConfigCategory::Model {
                        continue;
                    }
                    for choice in &option.choices {
                        if !choice.danger && !choice.value.is_empty() {
                            targets.push(Target {
                                agent_id: agent_id.clone(),
                                account: account.clone(),
                                option_id: option.id.clone(),
                                model: choice.value.clone(),
                                label: choice.name.clone(),
                                version: version.clone(),
                            });
                        }
                    }
                }
            }
        });
        targets.sort_by(|a, b| {
            (&a.agent_id, &a.option_id, &a.model).cmp(&(&b.agent_id, &b.option_id, &b.model))
        });
        targets.dedup_by(|a, b| {
            a.agent_id == b.agent_id && a.model == b.model && a.option_id == b.option_id
        });
        targets
    }

    pub(crate) fn private_candidate(&self, id: &str) -> bool {
        self.home.read_state(|state| {
            state
                .provisional
                .values()
                .any(|(agent, target)| match target {
                    Some(exact) => id == exact,
                    None => id
                        .strip_prefix(agent)
                        .is_some_and(|tail| tail.starts_with(':')),
                })
        })
    }

    pub(crate) fn private_summary(&self, thread: &ThreadSummary) -> bool {
        self.private_candidate(&thread.id)
            || thread
                .parent
                .as_ref()
                .is_some_and(|parent| self.private_candidate(&parent.thread_id))
    }

    fn reconcile_candidates(&self, db: &Connection) {
        let changes = self.home.read_state(|state| {
            state.provisional.iter().filter_map(|(key, (_, old))| {
                let (target,phase,checked): (Option<String>,String,bool) = db.query_row(
                    "SELECT target,phase,EXISTS(SELECT 1 FROM evidence e WHERE e.seq=o.seq AND checked=1)
                     FROM operation o WHERE receipt=?",
                    [key],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).ok()?;
                let release = matches!(phase.as_str(),"confirmed"|"settled") || checked
                    || target.is_none() && matches!(phase.as_str(),"cancelled"|"rejected");
                (release || target.is_some() && old != &target).then(||(key.clone(),target,release))
            }).collect::<Vec<_>>()
        });
        if changes.is_empty() {
            return;
        }
        let released: Vec<_> = changes
            .iter()
            .filter_map(|(_, target, release)| if *release { target.clone() } else { None })
            .collect();
        if self
            .home
            .change_state(|state| {
                for (key, target, release) in changes {
                    if release {
                        state.provisional.remove(&key);
                    } else if let Some(v) = state.provisional.get_mut(&key) {
                        v.1 = target;
                    }
                }
            })
            .is_ok()
        {
            // Neither transition invalidates unrelated sessions or the current
            // navigation generation. Re-advertise only an authorized candidate.
            for id in released {
                if !self.private_candidate(&id) && !self.thread_deleted(&id) {
                    if let Ok(Some(thread)) = self.store.get_catalog(&id) {
                        self.publish_thread_change(self.overlay_with_live(thread));
                    }
                }
            }
        } else {
            self.home
                .log("Candidate visibility remains restricted until reconciliation");
        }
    }

    pub(crate) fn start_ledger(self: &Arc<Self>) {
        if *self.ledger_store.ready.borrow() {
            return;
        }
        let core = self.clone();
        let start = std::thread::Builder::new()
            .name("arco-ledger-open".into())
            .spawn(move || {
                let store = &core.ledger_store;
                let _opening = LedgerOpening(store);
                // The durable index covers a crash between the binding commit and its
                // state.json backup. Publish it before any size-dependent recovery work.
                if let Ok(db) = Connection::open_with_flags(
                    &store.path,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                ) {
                    let ids = db
                        .prepare("SELECT thread FROM member")
                        .and_then(|mut query| {
                            query
                                .query_map([], |row| row.get::<_, String>(0))?
                                .collect::<rusqlite::Result<Vec<_>>>()
                        });
                    if let Ok(ids) = ids {
                        store.members.write().unwrap().extend(ids);
                        store.indexed.send_replace(true);
                    }
                }
                let loaded = Ledger::open(&core.home);
                if let Some(db) = loaded.connection.lock().unwrap().as_ref() {
                    core.reconcile_candidates(db);
                }
                *store.members.write().unwrap() = loaded.members.into_inner().unwrap();
                *store.connection.lock().unwrap() = loaded.connection.lock().unwrap().take();
                store.damaged.store(
                    loaded.damaged.into_inner(),
                    std::sync::atomic::Ordering::Release,
                );
                store.indexed.send_replace(true);
                store.ready.send_replace(true);
            });
        if start.is_err() {
            self.ledger_store.indexed.send_replace(true);
            self.ledger_store.ready.send_replace(true);
        }
    }
    pub(crate) async fn membership_ready(&self, id: &str) -> bool {
        let ledger = &self.ledger_store;
        if !*ledger.ready.borrow() {
            if !self.managed_thread(id) && !*ledger.indexed.borrow() {
                let mut index = ledger.indexed.subscribe();
                let _ = index.wait_for(|known| *known).await;
            }
            if self.managed_thread(id) {
                self.ledger_ready().await;
            }
        }
        self.managed_thread(id)
    }

    pub(crate) async fn finish_ledger(&self) {
        let store = &self.ledger_store;
        if !*store.ready.borrow() || store.damaged.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        let Ok(idle) = store.slots.clone().try_acquire_owned() else {
            return;
        };
        let connection = store.connection.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _idle = idle;
            // If work is still in flight leave the marker dirty for the next open.
            let Ok(connection) = connection.try_lock() else {
                return;
            };
            if let Some(db) = connection.as_ref() {
                if reclaim_pages(db).is_ok() {
                    let _ = db.execute_batch(
                        "UPDATE ledger_lifecycle SET clean=1 WHERE singleton=1;
                         PRAGMA wal_checkpoint(PASSIVE);",
                    );
                }
            }
        })
        .await;
    }

    pub(crate) async fn ledger_ready(&self) {
        if !*self.ledger_store.ready.borrow() {
            let mut rx = self.ledger_store.ready.subscribe();
            let _ = rx.wait_for(|v| *v).await;
        }
    }
    pub(crate) fn conversation_health(&self) -> Health {
        let store = &self.ledger_store;
        let affected = store.members.read().unwrap().len();
        let damaged = store.damaged.load(std::sync::atomic::Ordering::Acquire)
            || (affected > 0 && !store.path.is_file());
        let challenge = if damaged {
            let value = format!("{}-{}", crate::now(), affected);
            *store.challenge.lock().unwrap() = Some((value.clone(), std::time::Instant::now()));
            Some(value)
        } else {
            None
        };
        Health {
            status: if damaged { "recovery" } else { "ready" }.into(),
            affected,
            challenge,
        }
    }

    pub(crate) async fn recover_ledger(self: &Arc<Self>, challenge: String) -> Result<()> {
        self.ledger_ready().await;
        let core = self.clone();
        let exclusive = self
            .ledger_store
            .lifecycle
            .clone()
            .try_write_owned()
            .map_err(|_| busy())?;
        let permit = self
            .ledger_store
            .slots
            .clone()
            .try_acquire_many_owned(1)
            .map_err(|_| busy())?;
        tokio::task::spawn_blocking(move || {
            let _exclusive = exclusive;
            let _permit = permit;
            let store = &core.ledger_store;
            let valid = store
                .challenge
                .lock()
                .unwrap()
                .take()
                .is_some_and(|(key, at)| key == challenge && at.elapsed().as_secs() < 60);
            if !valid
                || core.sessions.has_active_work()
                || core.sessions.routing_busy()
                || core
                    .home
                    .read_state(|s| !s.provisional.is_empty() || !s.pending_bindings.is_empty())
            {
                return Err(busy());
            }
            let mut connection = store.connection.lock().unwrap();
            store
                .damaged
                .store(true, std::sync::atomic::Ordering::Release);
            *connection = None;
            let archive = core
                .home
                .root()
                .join(format!("conversation-recovery-{}", crate::now()));
            std::fs::create_dir(&archive).map_err(internal)?;
            for suffix in ["", "-wal", "-shm", "-journal"] {
                let name = format!("conversations.sqlite3{suffix}");
                let source = core.home.root().join(&name);
                if source.try_exists().map_err(internal)? {
                    std::fs::rename(source, archive.join(name)).map_err(internal)?;
                }
            }
            let bodies = store.path.with_extension("custody");
            if bodies.try_exists().map_err(internal)? {
                std::fs::rename(&bodies, archive.join("conversations.custody"))
                    .map_err(internal)?;
            }
            *store.preview.lock().unwrap() = None;
            let db = Ledger::connect(&store.path, true).map_err(internal)?;
            let identity = store_id(&db).map_err(internal)?;
            core.home.change_state(|s| {
                s.managed_threads.clear();
                s.pending_bindings.clear();
                s.conversation_store = Some(identity);
            })?;
            store.unsettled.lock().unwrap().clear();
            store.interrupted.lock().unwrap().clear();
            store.members.write().unwrap().clear();
            for thread in core.sessions.snapshot() {
                thread.reset_management();
            }
            *connection = Some(db);
            store
                .damaged
                .store(false, std::sync::atomic::Ordering::Release);
            Ok(())
        })
        .await
        .map_err(internal)?
    }

    /// A hint for the local desktop on activation. The RPC rechecks membership.
    pub fn may_be_managed(&self, id: &str) -> bool {
        !*self.ledger_store.indexed.borrow()
            || self
                .ledger_store
                .members
                .try_read()
                .map_or(true, |ids| ids.contains(id))
    }

    pub(crate) async fn active_member(self: &Arc<Self>, thread: String) -> Result<Option<String>> {
        self.check_thread_visible(&thread)?;
        if !self.membership_ready(&thread).await {
            return Ok(None);
        }
        let active = self
            .ledger(move |db| {
                db.query_row(
                    "SELECT active FROM route JOIN member USING(root) WHERE thread=?",
                    [thread],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(internal)
            })
            .await?;
        Ok(active.filter(|id| !self.thread_deleted(id)))
    }

    pub(crate) fn managed_thread(&self, id: &str) -> bool {
        self.ledger_store.members.read().unwrap().contains(id)
    }

    async fn remember_member(self: &Arc<Self>, id: String) -> Result<()> {
        if !self
            .ledger_store
            .members
            .write()
            .unwrap()
            .insert(id.clone())
        {
            return Ok(());
        }
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            core.home.change_state(|s| {
                s.managed_threads.insert(id);
            })
        })
        .await
        .map_err(internal)?
    }

    async fn ledger<T: Send + 'static>(
        self: &Arc<Self>,
        action: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.ledger_task((), action)
            .await?
            .await
            .map_err(internal)?
    }

    /// Queue on a fair one-permit writer before releasing any ordering guard.
    /// No blocking worker is allocated until its turn. Stop can pass during fsync.
    async fn ledger_task<T: Send + 'static, G: Send>(
        self: &Arc<Self>,
        ordered: G,
        action: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<tokio::task::JoinHandle<Result<T>>> {
        self.ledger_ready().await;
        let core = self.clone();
        let slot = self
            .ledger_store
            .slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| busy())?;
        drop(ordered);
        Ok(tokio::task::spawn_blocking(move || {
            let _slot = slot;
            let store = &core.ledger_store;
            let mut guard = store.connection.lock().unwrap();
            if store.damaged.load(std::sync::atomic::Ordering::Acquire)
                || (guard.is_some() && !store.path.is_file())
            {
                return Err(internal("Conversation store requires recovery"));
            }
            if guard.is_none() {
                let db = Ledger::connect(&store.path, true).map_err(|e| {
                    store
                        .damaged
                        .store(true, std::sync::atomic::Ordering::Release);
                    internal(e)
                })?;
                let identity = store_id(&db).map_err(internal)?;
                core.home
                    .change_state(|s| s.conversation_store = Some(identity))?;
                *guard = Some(db);
            }
            let db = guard.as_mut().unwrap();
            repair_pending(&core.home, db);
            // Repair only writes this process knows failed. An unrelated
            // in-flight submission must never become eligible for manual retry.
            {
                let mut pending = store.unsettled.lock().unwrap();
                for (&seq, &phase) in pending.iter() {
                    db.execute("UPDATE operation SET phase=?1,estimate=CASE WHEN ?1='rejected' THEN 0 ELSE estimate END,
                        reserved=CASE WHEN ?1='rejected' THEN 0 ELSE reserved END WHERE seq=?2 AND phase='dispatching'",
                        params![phase,seq]).map_err(internal)?;
                }
                pending.clear();
                let mut interrupted = store.interrupted.lock().unwrap();
                for id in interrupted.iter() {
                    db.execute("UPDATE reservation SET reason='recovery' WHERE thread=? AND reason='waiting'",[id]).map_err(internal)?;
                }
                interrupted.clear();
            }
            if core.is_shutting_down() {
                db.execute(
                    "UPDATE ledger_lifecycle SET clean=0 WHERE singleton=1 AND clean=1",
                    [],
                )
                .map_err(internal)?;
            }
            let before = db.total_changes();
            let result = action(db);
            if db.total_changes() != before {
                core.reconcile_candidates(db);
                let _ = reap_blobs(db, false);
            }
            result
        }))
    }

    async fn prepare_route(
        self: &Arc<Self>,
        p: &Intent,
        content_key: &str,
    ) -> Result<(Route, ThreadOpenResult, Preview)> {
        let native = p
            .thread_id
            .split_once(':')
            .is_some_and(|(agent, _)| agent == p.target.agent_id);
        let pages = p.history_pages.min(3);
        let actor = self.sessions.get(&p.thread_id);
        let stamp = actor.as_ref().and_then(|a| a.handoff_revision());
        let candidate = if !native && p.approval.is_some() && !command(&p.content) {
            self.ledger_store
                .preview
                .lock()
                .unwrap()
                .take()
                .filter(|v| v.created.elapsed().as_secs() <= 90)
        } else {
            None
        };
        let reuse = candidate
            .as_ref()
            .filter(|v| {
                v.origin.as_ref().is_some_and(|origin| {
                    origin.pages == pages
                        && stamp == Some(origin.revision)
                        && actor
                            .as_ref()
                            .is_some_and(|a| origin.actor.ptr_eq(&Arc::downgrade(a)))
                })
            })
            .map(|c| c.allowance);
        let minimal = native || reuse.is_some();
        let source = self
            .handoff_sample(
                &p.thread_id,
                if minimal {
                    0
                } else {
                    192 * (1 + usize::from(pages))
                },
                !minimal,
            )
            .await?;
        let origin = actor
            .as_ref()
            .zip(stamp)
            .filter(|(a, rev)| a.handoff_revision() == Some(*rev) && source.seq == rev.1)
            .map(|(a, revision)| LiveOrigin {
                actor: Arc::downgrade(a),
                revision,
                pages,
            });
        if reuse.is_some() && origin.is_none() {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Review refreshed context before sending",
            ));
        }
        let cwd = source
            .thread
            .cwd
            .as_deref()
            .ok_or_else(|| bad_request("Missing workspace"))?;
        if !self.targets(cwd).contains(&p.target) {
            return Err(bad_request("Refresh the model catalogue"));
        }
        let id = p.thread_id.clone();
        let agent = p.target.agent_id.clone();
        let model = p.target.model.clone();
        let model_override = p.model_budget;
        let ancestor = self
            .home
            .read_state(|s| s.threads.get(&id).and_then(|t| t.fork_origin.clone()))
            .or_else(|| source.thread.parent.as_ref().map(|p| p.thread_id.clone()));
        let sample = source;
        let (mut r, mut source, prefixes, model_room, model_warn_room) = self
            .ledger(move |db| {
                let tx = db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(internal)?;
                if !matches!(
                    sample.thread.status,
                    ThreadStatus::Running | ThreadStatus::AwaitingInput
                ) {
                    observe(&tx, &sample).map_err(internal)?;
                }
                let mut r = route(&tx, &id, &agent).map_err(internal)?;
                check_reservation_clear(&tx, &id)?;
                check_pending_delivery(&tx, &r.root)?;
                require_route_choice(&tx, &r.root)?;
                if !native {
                    let mut prior = tx
                        .prepare(
                            "SELECT thread FROM member
                    WHERE root=? AND thread!=? AND agent!=? ORDER BY rowid DESC LIMIT 4",
                        )
                        .map_err(internal)?;
                    r.earlier = prior
                        .query_map(params![r.root, id, agent], |row| row.get(0))
                        .map_err(internal)?
                        .collect::<rusqlite::Result<_>>()
                        .map_err(internal)?;
                    drop(prior);
                    if let Some(dest) = &r.destination {
                        let mut q = tx
                            .prepare(
                                "SELECT anchor FROM delivered WHERE destination=?1
                                ORDER BY rowid DESC LIMIT 512",
                            )
                            .map_err(internal)?;
                        r.delivered = q
                            .query_map(params![dest], |row| row.get::<_, String>(0))
                            .map_err(internal)?
                            .collect::<rusqlite::Result<_>>()
                            .map_err(internal)?;
                    }
                }
                let prefixes = if sample.thread.agent_id != agent {
                    let mut hashes = prior_prefixes(&tx, &id)?;
                    if let Some(parent) = ancestor {
                        hashes.extend(prior_prefixes(&tx, &parent)?);
                        hashes.sort_by_key(|p| p.ordinal);
                    }
                    hashes
                } else {
                    Vec::new()
                };
                let (model_limit, used, model_warn) = tx
                    .query_row(
                        "SELECT b.limit_tokens,max(0,b.exposure-coalesce(p.baseline,0)),p.warn
                    FROM model_budget b LEFT JOIN model_policy p USING(agent,model)
                    WHERE b.agent=? AND b.model=?",
                        params![agent, model],
                        |row| {
                            Ok((
                                row.get::<_, Option<u64>>(0)?,
                                row.get::<_, u64>(1)?,
                                row.get::<_, Option<u64>>(2)?,
                            ))
                        },
                    )
                    .optional()
                    .map_err(internal)?
                    .unwrap_or_default();
                let model_room = model_override
                    .or(model_limit)
                    .filter(|n| *n > 0)
                    .map(|n| n.saturating_sub(used));
                tx.commit().map_err(internal)?;
                Ok((
                    r,
                    sample,
                    prefixes,
                    model_room,
                    model_warn
                        .filter(|w| *w > 0)
                        .map(|w| w.saturating_sub(used)),
                ))
            })
            .await?;
        if source.thread.agent_id != p.target.agent_id {
            let known = prefixes.clone();
            source = tokio::task::spawn_blocking(move || {
                strip_prior_handoffs(&known, &mut source)?;
                Ok::<_, AgentError>(source)
            })
            .await
            .map_err(internal)??;
        }
        if r.active != p.thread_id {
            return Err(inactive_member());
        }
        if source.thread.agent_id == p.target.agent_id {
            r.destination = Some(p.thread_id.clone())
        }
        let cross = source.thread.agent_id != p.target.agent_id;
        let allowance = reuse.unwrap_or_else(|| automatic_allowance(&source, p.history_pages));
        let mut available = p
            .allowance
            .unwrap_or(allowance)
            .min(arco_proto::conversation::COMPLEX_CONTEXT);
        let mut context = 0;
        let mut unknown_context = true;
        let mut capacity = (None, None);
        if cross {
            r.replace_deleted(|id| self.thread_deleted(id));
        }
        let mut permissions = access(&source.options)
            .into_iter()
            .map(|v| format!("Source · {v}"))
            .collect::<Vec<_>>();
        if native {
            let used = occupancy(&source);
            context = used.unwrap_or_default();
            unknown_context = used.is_none();
            capacity = target_capacity(&source, &p.target.model);
        } else if let Some(destination) = &r.destination {
            let dest = self.handoff_sample(destination, 0, false).await?;
            if dest.thread.cwd != source.thread.cwd || dest.thread.agent_id != p.target.agent_id {
                return Err(busy());
            }
            if cross {
                let dest_access = access(&dest.options);
                r.reviewed_access = dest_access.clone();
                if dest_access.is_empty() {
                    permissions.push("Target permissions unknown".into())
                }
                permissions.extend(dest_access.into_iter().map(|v| format!("Target · {v}")));
            }
            unknown_context = occupancy(&dest).is_none();
            context = occupancy(&dest).unwrap_or_default();
            if dest.thread.id != source.thread.id
                && !matches!(
                    dest.thread.status,
                    ThreadStatus::Running | ThreadStatus::AwaitingInput
                )
            {
                let baseline = dest.clone();
                self.ledger(move |db| {
                    let tx = db
                        .transaction_with_behavior(TransactionBehavior::Immediate)
                        .map_err(internal)?;
                    observe(&tx, &baseline).map_err(internal)?;
                    tx.commit().map_err(internal)
                })
                .await?;
            }
            capacity = target_capacity(&dest, &p.target.model);
        }
        let (ceiling, window_remaining, work_reserve) =
            handoff_capacity(available, capacity.0, capacity.1, blocks(&p.content));
        if cross {
            available = ceiling;
        }
        if cross && r.destination.is_none() {
            let params = arco_proto::rpc::AgentOptionsParams {
                agent_id: p.target.agent_id.clone(),
                cwd: source.thread.cwd.clone(),
                selected: Some(BTreeMap::from([(
                    p.target.option_id.clone(),
                    p.target.model.clone(),
                )])),
                prepare: Some(false),
            };
            let catalog = self.cached_catalogue(&params);
            r.reviewed_access = access(&catalog.options);
            permissions.extend(
                r.reviewed_access
                    .iter()
                    .map(|v| format!("Target default · {v}")),
            );
            if r.reviewed_access.is_empty() {
                permissions.push("Target does not report permission controls".into())
            }
        }
        let mut sections = Vec::new();
        let mut omissions = Vec::new();
        if cross && (unknown_context || window_remaining.is_none()) {
            omissions.push("Destination capacity unknown · conservative limit".into());
        }
        let conversation_room = p
            .budget
            .or(r.limit)
            .filter(|limit| *limit > 0)
            .map(|n| n.saturating_sub(r.spent));
        if let Some(headroom) = conversation_room.into_iter().chain(model_room).min() {
            let room = headroom.saturating_sub(1024) / 3;
            let safe = room
                .saturating_sub(context)
                .saturating_sub(64)
                .saturating_mul(4)
                / 5;
            available = available.min(safe.saturating_sub(blocks(&p.content)));
        }
        if cross && !command(&p.content) {
            let mut earlier_sources = Vec::new();
            for previous in &r.earlier {
                let Ok(earlier) = self.handoff_sample(previous, 32, false).await else {
                    omissions.push("Earlier source unavailable".into());
                    continue;
                };
                if earlier.thread.cwd != source.thread.cwd {
                    omissions.push("Different workspace".into());
                    continue;
                }
                let key = previous.clone();
                let summary = earlier.thread.clone();
                let cold = earlier.items.is_empty();
                let profile = self
                    .target_account(&summary.agent_id)
                    .flatten()
                    .filter(|s| !s.is_empty());
                if profile.is_none() {
                    omissions.push("Earlier profile unavailable".into());
                    continue;
                }
                let verified = self
                    .ledger(move |db| {
                        if !same_source(db, &key, &source_scope(&summary, profile.as_deref())?)? {
                            return Ok(None);
                        }
                        let saved = if cold {
                            scoped_history(db, &summary, profile.as_deref())?
                        } else {
                            None
                        };
                        Ok(Some((prior_prefixes(db, &key)?, saved)))
                    })
                    .await?;
                let Some((prefixes, saved)) = verified else {
                    omissions.push("Earlier profile changed or unverified".into());
                    continue;
                };
                if cold && saved.is_none() {
                    omissions.push("Earlier source unavailable".into());
                    continue;
                }
                earlier_sources.push((earlier, prefixes, saved));
            }
            let account = |sample: &ThreadOpenResult| {
                self.target_account(&sample.thread.agent_id)
                    .flatten()
                    .unwrap_or_else(|| "profile unknown".to_owned())
            };
            let labels = std::iter::once(&source)
                .chain(earlier_sources.iter().map(|(s, _, _)| s))
                .map(account)
                .collect::<Vec<_>>();
            let mut coverage = r.delivered.iter().cloned().collect::<Vec<_>>();
            coverage.sort_unstable();
            let revision = r.revision;
            let target = p.target.clone();
            let source_account = self.target_account(&source.thread.agent_id).flatten();
            let cached = tokio::task::spawn_blocking(move || {
                let key = digest((
                    (
                        &source.thread,
                        &source.options,
                        &source.usage,
                        source.seq,
                        pages,
                        &prefixes,
                        origin.as_ref().map(|o| o.revision),
                        origin.is_none().then_some((&source.items, source.has_more)),
                    ),
                    &earlier_sources,
                    &labels,
                    &target,
                    revision,
                    available,
                    &coverage,
                    &permissions,
                    &omissions,
                ))?;
                if let Some(hit) =
                    candidate.filter(|c| c.key == key && c.created.elapsed().as_secs() <= 90)
                {
                    return Ok::<_, AgentError>((source, hit));
                }
                if reuse.is_some() {
                    return Err(AgentError::new(
                        ErrorCode::Busy,
                        "Review refreshed context before sending",
                    ));
                }
                let projection = prepare_history(&source, source_account.as_deref())?;
                let delivered: std::collections::HashSet<String> = coverage.into_iter().collect();
                for (sample, prefixes, _) in &mut earlier_sources {
                    strip_prior_handoffs(prefixes, sample)?;
                }
                let mut history = Vec::new();
                let samples = std::iter::once(&source)
                    .chain(earlier_sources.iter().map(|(sample, _, _)| sample));
                for (member_rank, (sample, label)) in samples.zip(labels).enumerate() {
                    let retained = member_rank
                        .checked_sub(1)
                        .and_then(|i| earlier_sources[i].2.as_ref());
                    let (mut items, excluded) = if let Some((rows, notes)) = retained {
                        let mut missing = Vec::new();
                        for row in rows {
                            let key = anchor(sample, row)?;
                            if !delivered.contains(&key)
                                && !delivered.contains(&format!("excerpt/{key}"))
                            {
                                missing.push(row.clone());
                            }
                        }
                        omissions.push("Saved member history".into());
                        (missing, notes.clone())
                    } else {
                        extract(sample, 1024 * 1024, &delivered)?
                    };
                    if !items.is_empty() && sample.thread.id != source.thread.id {
                        permissions.push(format!(
                            "Earlier source · {} · {}",
                            sample.thread.agent_id, label
                        ));
                    }
                    for item in &mut items {
                        item.member_rank = member_rank;
                        item.source = format!("{} · {}", item.source, label);
                    }
                    history.extend(items);
                    omissions.extend(excluded);
                }
                let mut sections = select_history(history, available, &mut omissions);
                // An approved excerpt covers that exact representation only. Check it
                // after shortening too, without advancing coverage over the omitted text.
                if !delivered.is_empty() {
                    let mut missing = Vec::with_capacity(sections.len());
                    for section in sections {
                        if !delivered.contains(&anchor(&source, &section)?) {
                            missing.push(section);
                        }
                    }
                    sections = missing;
                }
                omissions.sort();
                omissions.dedup();
                Ok((
                    source,
                    HandoffCache {
                        key,
                        origin,
                        allowance,
                        projection,
                        created: std::time::Instant::now(),
                        sections,
                        omissions,
                        access: permissions,
                    },
                ))
            })
            .await
            .map_err(internal)??;
            source = cached.0;
            if p.approval.is_none() {
                sections = cached.1.sections.clone();
                omissions = cached.1.omissions.clone();
                permissions = cached.1.access.clone();
                *self.ledger_store.preview.lock().unwrap() = Some(cached.1);
            } else {
                sections = cached.1.sections;
                omissions = cached.1.omissions;
                permissions = cached.1.access;
                r.projection = cached.1.projection;
            }
        }
        if command(&p.content) && cross {
            omissions.push("Native slash command · no handoff".into())
        }
        if r.gap.is_some() {
            omissions.push("Deleted destination · a new session will start".into())
        }
        let truncated = !omissions.is_empty();
        let text = if sections.is_empty() {
            String::new()
        } else {
            format!(
                "{}{}\n",
                arco_proto::conversation::HANDOFF_HEADER,
                sections.iter().map(render_section).collect::<String>()
            )
        };
        let tokens = estimate(&text);
        let warning_room = p
            .warning
            .or(r.warn)
            .filter(|w| *w > 0)
            .map(|w| w.saturating_sub(r.spent))
            .into_iter()
            .chain(model_warn_room)
            .min();
        let warning_at = warning_threshold(warning_room, context, blocks(&p.content));
        let digest = digest((
            &p.thread_id,
            &p.target,
            content_key,
            (&r.destination, &r.gap, &permissions, &omissions),
            r.revision,
            &source.thread.cwd,
            self.target_account(&source.thread.agent_id),
            &text,
            (available, window_remaining, work_reserve, warning_at),
            p.budget,
            p.model_budget,
            p.warning,
            p.history_pages,
        ))?;
        let preview = Preview {
            sections,
            omissions,
            access: permissions,
            requires_access: cross,
            enrolls: !self.managed_thread(&p.thread_id),
            source: format!(
                "{} · {}",
                source.thread.agent_id,
                self.target_account(&source.thread.agent_id)
                    .flatten()
                    .as_deref()
                    .unwrap_or("?")
            ),
            destination: format!(
                "{} · {}",
                p.target.agent_id,
                p.target.account.as_deref().unwrap_or("?")
            ),
            digest,
            text,
            tokens,
            available,
            window_remaining,
            work_reserve,
            spent: r.spent,
            warning: warning_at.is_some_and(|at| tokens >= at),
            warning_at,
            truncated,
            resume: r.destination.is_some(),
        };
        Ok((r, source, preview))
    }

    async fn wait_for_turn(
        self: &Arc<Self>,
        owner: &crate::sessions::Thread,
        stop: &mut tokio::sync::watch::Receiver<u64>,
        p: &Intent,
    ) -> Result<()> {
        use std::sync::atomic::Ordering;
        if owner.claim_route() {
            return Ok(());
        }
        let id = p.thread_id.clone();
        let key = if p.client_message_id.is_empty() {
            digest((&id, crate::now()))?
        } else {
            p.client_message_id.clone()
        };
        let copy = p.content.clone();
        let body = tokio::task::spawn_blocking(move || body_bytes(&copy))
            .await
            .map_err(internal)??;
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            check_reservation_clear(&tx, &id)?;
            let root = route(&tx, &id, "").map_err(internal)?.root;
            let body = stage_body(&tx, format!("r:{id}"), &root, body)?;
            tx.execute(
                "INSERT INTO reservation(thread, receipt, body, reason) VALUES(?, ?, ?,
                    'waiting')",
                params![id, key, body],
            )
            .map_err(|_| {
                AgentError::new(ErrorCode::Busy, "Recover the earlier reservation first")
            })?;
            tx.commit().map_err(internal)
        })
        .await?;
        let result: Result<()> = async {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(23 * 3600);
            // Earlier queued prompts keep their native recipient. Approval replies and
            // interrupts remain available while this reservation owns the next send.
            loop {
                if owner.claim_route() {
                    break;
                }
                if owner.queue_blocked() && owner.reservation.load(Ordering::Acquire) != 2 {
                    return Err(AgentError::new(
                        ErrorCode::Busy,
                        "Discard your held messages or continue on the desktop",
                    ));
                }
                if self.is_shutting_down() {
                    return Err(busy());
                }
                tokio::select! {
                    _=tokio::time::sleep_until(deadline)=>return Err(busy()),
                    _=stop.changed()=>return Err(AgentError::new(
                        ErrorCode::Busy,"Takeover cancelled")),
                    _=tokio::time::sleep(std::time::Duration::from_millis(200))=>{}
                }
            }

            Ok(())
        }
        .await;
        let id = p.thread_id.clone();
        if let Err(error) = self
            .ledger(move |db| {
                retry_record(db, |db| {
                    db.execute(
                        "DELETE FROM reservation WHERE thread=? AND reason='waiting'",
                        [&id],
                    )
                    .map_err(internal)?;
                    Ok(())
                })
            })
            .await
        {
            self.ledger_store
                .interrupted
                .lock()
                .unwrap()
                .insert(p.thread_id.clone());
            return Err(error);
        }
        result
    }

    pub(crate) async fn preview(self: &Arc<Self>, p: Intent) -> Result<Preview> {
        let _lifecycle = self.ledger_store.lifecycle.try_read().map_err(|_| busy())?;
        let owner = self.preview_owner(&p.thread_id).await?;
        let _gate = owner.route_gate.try_write().map_err(|_| busy())?;
        let mut stop = owner.cancel_route.subscribe();
        owner
            .reservation
            .store(1, std::sync::atomic::Ordering::Release);
        let _reservation = Reservation(&owner.reservation);
        // Never ask for transfer consent until the source has finished.
        self.wait_for_turn(&owner, &mut stop, &p).await?;
        let (p, content_key) = tokio::task::spawn_blocking(move || {
            let key = digest(&p.content)?;
            Ok::<_, AgentError>((p, key))
        })
        .await
        .map_err(internal)??;
        let preview = self.prepare_route(&p, &content_key).await?.2;
        if stop.has_changed().unwrap_or(true) {
            return Err(busy());
        }
        Ok(preview)
    }

    pub(crate) async fn takeover(self: &Arc<Self>, p: Intent) -> Result<ThreadSummary> {
        if p.client_message_id.is_empty() || p.client_message_id.len() > 128 || p.content.is_empty()
        {
            return Err(bad_request("Expected a receipt and message"));
        }
        let receipt = p.client_message_id.clone();
        let (mut p, fingerprint, content_key) = tokio::task::spawn_blocking(move || {
            let content_key = digest(&p.content)?;
            let fingerprint = digest((
                &p.thread_id,
                &p.target,
                &content_key,
                &p.handoff,
                &p.approval,
                p.allow_access_change,
                p.allow_transfer,
                &p.approved_sources,
                p.history_pages,
                p.budget,
                p.model_budget,
                p.warning,
            ))?;
            Ok::<_, AgentError>((p, fingerprint, content_key))
        })
        .await
        .map_err(internal)??;
        let prior = self
            .ledger({
                let receipt = receipt.clone();
                move |db| {
                    db.query_row(
                        "SELECT fingerprint,target,phase FROM operation WHERE receipt=?",
                        [receipt],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, Option<String>>(1)?,
                                row.get::<_, String>(2)?,
                            ))
                        },
                    )
                    .optional()
                    .map_err(internal)
                }
            })
            .await?;
        if let Some((hash, Some(id), phase)) = &prior {
            if hash == &fingerprint
                && matches!(phase.as_str(), "confirmed" | "possible" | "settled")
            {
                return Ok(self.thread(id).await?.snapshot(Some(1)).thread);
            }
        }
        if let Some((hash, _, phase)) = &prior {
            // Receipts written by the earlier desktop candidate predate historyPages.
            let legacy = p.recover_only
                && p.history_pages == 0
                && p.approved_sources.is_empty()
                && hash != &fingerprint
                && hash
                    == &digest((
                        &p.thread_id,
                        &p.target,
                        &p.content,
                        &p.handoff,
                        &p.approval,
                        p.allow_access_change,
                        p.allow_transfer,
                        p.budget,
                        p.model_budget,
                        p.warning,
                    ))?;
            if hash != &fingerprint && !legacy {
                return Err(bad_request("Receipt belongs to a different intent"));
            }
            if matches!(phase.as_str(), "rejected" | "cancelled" | "superseded") {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    format!("Stored disposition: {phase}"),
                ));
            }
        }
        if prior.is_some() || p.recover_only {
            return Err(AgentError::new(
                ErrorCode::DeliveryUnknown,
                "Check the native history before sending again",
            ));
        }
        let _lifecycle = self.ledger_store.lifecycle.try_read().map_err(|_| busy())?;
        let owner = self.preview_owner(&p.thread_id).await?;
        let _gate = owner.route_gate.try_write().map_err(|_| busy())?;
        let mut stop = owner.cancel_route.subscribe();
        use std::sync::atomic::Ordering;
        owner.reservation.store(1, Ordering::Release);
        let _reservation = Reservation(&owner.reservation);
        self.wait_for_turn(&owner, &mut stop, &p).await?;
        let (r, source, preview) = self.prepare_route(&p, &content_key).await?;
        let cross = source.thread.agent_id != p.target.agent_id;
        if p.approval.as_ref() != Some(&preview.digest) {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Review refreshed context before sending",
            ));
        }
        if preview.requires_access && !p.allow_access_change {
            return Err(bad_request("Review destination permissions first"));
        }
        let text = p.handoff.take().unwrap_or_default();
        let verified = tokio::task::spawn_blocking(move || {
            if !text.is_empty() && (!p.allow_transfer || command(&p.content)) {
                return Err(bad_request("Transfer not authorized for this message"));
            }
            if !text.is_empty() {
                if preview
                    .access
                    .iter()
                    .filter(|label| label.starts_with("Earlier source · "))
                    .any(|label| !p.approved_sources.contains(label))
                {
                    return Err(bad_request(
                        "Review every earlier account before transferring context",
                    ));
                }
                let Some((rows, "")) = arco_proto::conversation::split_handoff(&text) else {
                    return Err(bad_request(
                        "Keep the quoted handoff format or clear all context",
                    ));
                };
                let labels = preview
                    .sections
                    .iter()
                    .map(|s| (s.source.as_str(), s.kind.as_str()))
                    .collect::<std::collections::HashSet<_>>();
                for row in rows.lines() {
                    let [origin, role, quote]: [String; 3] =
                        serde_json::from_str(row).map_err(internal)?;
                    if !labels.contains(&(origin.as_str(), role.as_str()))
                        || redact(&quote) != quote
                    {
                        return Err(bad_request(
                            "Review the quoted source, labels and sensitive values",
                        ));
                    }
                }
            }
            let anchors = approved_anchors(&source, &preview.sections, &text)?;
            Ok::<_, AgentError>((anchors, source, preview, text, p))
        })
        .await
        .map_err(internal)??;
        let (anchors, source, preview, text, mut p) = verified;
        let gap = r.gap.clone();
        let replaced = gap.clone();
        if (!cross && !text.is_empty()) || estimate(&text) > preview.available {
            return Err(bad_request("Review handoff size"));
        }
        let destination = match &r.destination {
            Some(id) if id != &p.thread_id => Some(self.thread(id).await?),
            _ => None,
        };
        let _dest_gate = destination
            .as_ref()
            .map(|d| d.route_gate.try_write().map_err(|_| busy()))
            .transpose()?;
        let current = self.open_with_output(&p.thread_id, Some(1), true).await?.0;
        let end = current
            .items
            .last()
            .map_or(0, |i| i.ordinal.saturating_add(1));
        let next = if let Some(dest) = &destination {
            dest.snapshot(Some(1))
                .items
                .last()
                .map_or(0, |i| i.ordinal.saturating_add(1))
        } else if cross {
            0
        } else {
            end
        };
        ensure_idle(&current)?;
        if current.thread.cwd != source.thread.cwd
            || !self
                .targets(current.thread.cwd.as_deref().unwrap_or_default())
                .contains(&p.target)
        {
            return Err(busy());
        }
        let info = self.agent_info(&p.target.agent_id).await?;
        if info.auth.account != p.target.account
            || !info.installed
            || info.auth.state == AuthState::Required
            || info.error.is_some()
        {
            return Err(bad_request("Target unavailable"));
        }
        if !info.capabilities.image_input
            && p.content
                .iter()
                .any(|c| matches!(c, ContentBlock::Image { .. }))
        {
            return Err(bad_request("Target cannot accept images"));
        }
        if stop.has_changed().unwrap_or(true) {
            return Err(AgentError::new(ErrorCode::Busy, "Takeover cancelled"));
        }
        if let Some(id) = &r.destination {
            let dest = self.open_with_output(id, Some(1), true).await?.0;
            ensure_idle(&dest)?;
            if cross {
                let mut expected = access(&current.options)
                    .into_iter()
                    .map(|v| format!("Source · {v}"))
                    .collect::<Vec<_>>();
                let target = access(&dest.options);
                if target.is_empty() {
                    expected.push("Target permissions unknown".into());
                }
                expected.extend(target.into_iter().map(|v| format!("Target · {v}")));
                let (window, used) = target_capacity(&dest, &p.target.model);
                let capacity_now =
                    handoff_capacity(preview.available, window, used, blocks(&p.content)).0;
                if estimate(&text) > capacity_now {
                    return Err(AgentError::new(
                        ErrorCode::Busy,
                        "Review refreshed context before sending",
                    ));
                }
                if !preview.access.starts_with(&expected) || dest.thread.cwd != current.thread.cwd {
                    return Err(busy());
                }
            }
        }
        let handoff_bytes = text.len();
        let hash = if text.is_empty() {
            None
        } else {
            let hash = digest(&text)?;
            p.content.insert(0, ContentBlock::Text { text });
            Some(hash)
        };
        let cwd = std::path::Path::new(
            source
                .thread
                .cwd
                .as_deref()
                .ok_or_else(|| bad_request("Missing workspace"))?,
        );
        self.registry().get(&p.target.agent_id)?.validate_takeover(
            &p.content,
            cwd,
            info.capabilities.image_input,
        )?;
        let context = if let Some(dest) = &destination {
            occupancy(&dest.snapshot(Some(1)))
        } else if cross {
            Some(0)
        } else {
            occupancy(&current)
        };
        let reviewed = if cross {
            r.reviewed_access.clone()
        } else {
            access(&source.options)
        };
        let expected = arco_agent_api::WriteTarget {
            agent: p.target.agent_id.clone(),
            account: p.target.account.clone(),
            model: p.target.model.clone(),
            access: Some(reviewed.clone()),
        };
        let serialized_guard = serde_json::to_string(&expected).map_err(internal)?;
        let launch_cwd = source.thread.cwd.clone();
        let cost = reserve(context.unwrap_or_default(), blocks(&p.content))?;
        let root = r.root.clone();
        let limit = p.budget.or(r.limit);
        let warning = p.warning.or(r.warn);
        // Opt-in diagnostics. No message, thread, account or model identifiers.
        static TIMING: std::sync::LazyLock<bool> =
            std::sync::LazyLock::new(|| std::env::var_os("ARCO_TAKEOVER_TIMING").is_some());
        let (writer_wait, admission) = self
            .ledger({
                let root = root.clone();
                let receipt = receipt.clone();
                let id = p.thread_id.clone();
                let target = p.target.clone();
                let origin = source.thread.agent_id.clone();
                let original_account = self.target_account(&origin).flatten();
                let serialized = std::mem::take(&mut p.content);
                let (content, draft, body_hash) = tokio::task::spawn_blocking(move || {
                    let draft = body_bytes(&serialized)?;
                    let hash = format!("{:x}", Sha256::digest(&draft));
                    Ok::<_, AgentError>((serialized, draft, hash))
                })
                .await
                .map_err(internal)??;
                p.content = content;
                let intended = r.destination.clone();
                let start = (*TIMING).then(std::time::Instant::now);

                move |db| {
                    let admitted = start.map(|_| std::time::Instant::now());
                    let tx = db
                        .transaction_with_behavior(TransactionBehavior::Immediate)
                        .map_err(internal)?;
                    tx.execute(
                        "INSERT OR IGNORE INTO route(root,active) VALUES(?1,?1)",
                        [&root],
                    )
                    .map_err(internal)?;
                    tx.execute(
                        "INSERT OR IGNORE INTO member(thread,root,agent) VALUES(?,?,?)",
                        params![id, root, origin],
                    )
                    .map_err(internal)?;
                    bind_source(&tx, &source, original_account)?;
                    if let Some(projection) = &r.projection {
                        save_history(&tx, &id, projection)?;
                    }
                    let latest = route(&tx, &id, &target.agent_id).map_err(internal)?;
                    require_route_choice(&tx, &latest.root)?;
                    check_pending_delivery(&tx, &latest.root)?;
                    if latest.active != id || latest.root != root || latest.revision != r.revision {
                        return Err(busy());
                    }
                    if limit.is_some_and(|n| n > 0 && latest.spent.saturating_add(cost + 1024) > n)
                    {
                        return Err(AgentError::new(
                            ErrorCode::Busy,
                            "Token budget paused this send",
                        ));
                    }
                    check_model(
                        &tx,
                        &target.agent_id,
                        &target.model,
                        p.model_budget,
                        cost + 1024,
                    )?;
                    tx.execute(
                        "INSERT INTO operation(receipt, root, source, agent, model, fingerprint,
                      phase, created, estimate, reserved, handoff_hash, handoff_bytes) VALUES(?,
                      ?, ?, ?, ?, ?, 'dispatching', ?, ?, 1024, ?, ?)",
                        params![
                            receipt,
                            root,
                            id,
                            target.agent_id,
                            target.model,
                            fingerprint,
                            crate::now(),
                            cost,
                            hash,
                            handoff_bytes
                        ],
                    )
                    .map_err(|_| busy())?;
                    let seq = tx.last_insert_rowid();
                    tx.execute(
                        "INSERT INTO dispatch_guard VALUES(?,?)",
                        params![seq, serialized_guard],
                    )
                    .map_err(internal)?;
                    tx.execute(
                        "INSERT INTO billing VALUES(?,?,?)",
                        params![
                            "takeoverEstimate",
                            seq,
                            context.is_none() || intended.is_none()
                        ],
                    )
                    .map_err(internal)?;
                    let draft = stage_body(&tx, format!("o:{seq}"), &root, draft)?;
                    tx.execute(
                        "INSERT INTO custody VALUES(?,'local',?,'pending')",
                        params![seq, draft],
                    )
                    .map_err(internal)?;
                    tx.execute(
                        "INSERT INTO evidence(seq, original_revision, body_hash, target, first,
                      source_end) VALUES(?,?,?,?,?,?)",
                        params![seq, r.revision, body_hash, intended, next, end],
                    )
                    .map_err(internal)?;
                    if let Some(id) = intended {
                        tx.execute(
                            "UPDATE operation SET target=? WHERE seq=?",
                            params![id, seq],
                        )
                        .map_err(internal)?;
                        tx.execute("INSERT INTO awaiting VALUES(?,?,?)", params![seq, id, next])
                            .map_err(internal)?;
                    }
                    for anchor in anchors {
                        tx.execute(
                            "INSERT OR IGNORE INTO pending_anchor VALUES(?,?)",
                            params![seq, anchor],
                        )
                        .map_err(internal)?;
                    }
                    tx.commit().map_err(internal)?;
                    Ok(match (start, admitted) {
                        (Some(s), Some(a)) => {
                            (a.duration_since(s).as_micros(), a.elapsed().as_micros())
                        }
                        _ => (0, 0),
                    })
                }
            })
            .await?;
        let mut prepared = self.remember_member(p.thread_id.clone()).await;
        if prepared.is_ok() && r.destination.is_none() {
            let core = self.clone();
            let key = receipt.clone();
            let agent = p.target.agent_id.clone();
            prepared = tokio::task::spawn_blocking(move || {
                core.home.change_state(|state| {
                    state.provisional.insert(key, (agent, None));
                })
            })
            .await
            .map_err(internal)?;
        }
        if let Err(error) = prepared {
            let receipt = receipt.clone();
            self.ledger(move |db| {
                db.execute(
                    "UPDATE operation SET phase='rejected', estimate=0, reserved=0
                      WHERE receipt=?",
                    [receipt],
                )
                .map_err(internal)?;
                Ok(())
            })
            .await?;
            return Err(error);
        }
        let cancelled = stop.has_changed().unwrap_or(true) || self.is_shutting_down();
        let (reply_tx, reply_rx) = tokio::sync::mpsc::unbounded_channel();
        let trace = Arc::new(arco_agent_api::SubmissionTrace::default());
        let _ = trace.reservation.set(owner.reservation.clone());
        let _ = trace.target.set(expected);
        if *TIMING {
            let _ = trace.adapter_started.set(std::time::Instant::now());
        }
        let result = arco_agent_api::SUBMISSION_TRACE
            .scope(
                trace.clone(),
                arco_agent_api::REVIEWED_ACCESS.scope(
                    reviewed,
                    arco_agent_api::SUBMISSION_REPLY.scope(reply_tx, async {
                        if cancelled {
                            Err(AgentError::new(ErrorCode::Busy, "Takeover cancelled"))
                        } else if let Some(id) = r.destination.as_deref() {
                            self.resume_target(id, &p).await
                        } else {
                            self.start_with_delivery(
                                ThreadStartParams {
                                    agent_id: p.target.agent_id.clone(),
                                    cwd: launch_cwd.unwrap_or_default(),
                                    content: std::mem::take(&mut p.content),
                                    options: BTreeMap::from([(
                                        p.target.option_id.clone(),
                                        p.target.model.clone(),
                                    )]),
                                    client_message_id: None,
                                    recover_only: None,
                                },
                                true,
                            )
                            .await
                            .map(|(summary, _)| summary)
                        }
                    }),
                ),
            )
            .await;
        if let Some(start) = trace.adapter_started.get() {
            use std::io::Write;
            let first = trace.first_write.get().map(|t| t.as_micros());
            let _=writeln!(std::io::stderr().lock(),"arco-takeover writer_wait_us={writer_wait} admission_us={admission} adapter_to_write_us={first:?} adapter_total_us={}",start.elapsed().as_micros());
        }
        let cancelled =
            cancelled || owner.reservation.load(std::sync::atomic::Ordering::Acquire) == 5;
        let failed_restore = trace
            .restore_failed
            .load(std::sync::atomic::Ordering::Acquire);
        let fresh = r.destination.is_none();
        let target = result.as_ref().ok().map(|s| s.id.clone());
        if stop.has_changed().unwrap_or(true) {
            if let Some(id) = &target {
                if let Ok(thread) = self.thread(id).await {
                    let _ = thread.interrupt().await;
                }
            }
        }
        let rejected = result.as_ref().is_err_and(|e| proven_rejection(e.code));
        let reply_key = receipt.clone();
        let recorded = self
            .ledger(move |db| retry_record(db,|db|{
                let tx = db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(internal)?;
                let (seq,already):(i64,bool)=tx.query_row("SELECT seq,phase!='dispatching' FROM operation WHERE receipt=?",
                    [&receipt],|row|Ok((row.get(0)?,row.get(1)?))).map_err(internal)?;
                if already {
                    let complete=tx.query_row("SELECT EXISTS(SELECT 1 FROM operation o JOIN member m ON m.root=o.root AND m.thread=o.target WHERE o.seq=?1 AND o.target=?2 AND o.phase IN ('possible','confirmed','settled'))",params![seq,target],|row|row.get::<_,bool>(0)).map_err(internal)?;
                    if complete{return Ok(false);}
                    return Err(busy());
                }
                if let Some(id) = &target {
                    if let Some(old) = &gap {
                        tx.execute(
                            "DELETE FROM member WHERE thread=? AND root=?",
                            params![old, root],
                        )
                        .map_err(internal)?;
                    }
                    tx.execute(
                        "INSERT OR IGNORE INTO member(thread,root,agent) VALUES(?,?,?)",
                        params![id, root, p.target.agent_id],
                    )
                    .map_err(internal)?;
                    if !tx.query_row("SELECT EXISTS(SELECT 1 FROM member WHERE thread=? AND root=? AND agent=?)",params![id,root,p.target.agent_id],|r|r.get::<_,bool>(0)).map_err(internal)?{return Err(busy());}
                    if fresh {
                        tx.execute("UPDATE operation SET target=? WHERE seq=?",params![id,seq]).map_err(internal)?;
                        tx.execute("UPDATE evidence SET target=? WHERE seq=?",params![id,seq]).map_err(internal)?;
                    }
                    promote_target(&tx,seq,id).map_err(internal)?;
                    if fresh {
                        tx.execute("INSERT OR IGNORE INTO counters VALUES(?,0,0,0,0)", [id])
                            .map_err(internal)?;
                    }
                    tx.execute(
                        "INSERT OR IGNORE INTO awaiting SELECT seq, ?, ?
                      FROM operation o WHERE receipt=? AND NOT EXISTS
                      (SELECT 1 FROM attribution a WHERE a.seq=o.seq)",
                        params![id, next, receipt],
                    )
                    .map_err(internal)?;
                    if let Some(turn)=trace.turn.get(){
                        tx.execute("INSERT OR IGNORE INTO turn_binding SELECT seq,? FROM operation WHERE receipt=?",params![turn,receipt]).map_err(internal)?;
                    }
                    remember_prefix(&tx,seq,id).map_err(internal)?;
                    align_segments(&tx,&root,id,Some(seq),current.thread.model.as_deref()).map_err(internal)?;
                    tx.execute(
                        "UPDATE route SET active=?, revision=revision+1, limit_tokens=?, warn=?
                      WHERE root=?",
                        params![id, limit, warning, root],
                    )
                    .map_err(internal)?;
                }
                if cancelled || rejected {
                    if failed_restore{
                        tx.execute("INSERT OR REPLACE INTO route_hold(root,seq) VALUES(?,?)",params![root,seq]).map_err(internal)?;
                        tx.execute("UPDATE custody SET reason='rejected' WHERE seq=?",[seq]).map_err(internal)?;
                    }else{
                        tx.execute("DELETE FROM custody WHERE seq=?",[seq]).map_err(internal)?;
                    }
                    tx.execute(
                        "DELETE FROM awaiting WHERE seq=(SELECT seq
                      FROM operation WHERE receipt=?)",
                        [&receipt],
                    )
                    .map_err(internal)?;
                    tx.execute(
                        "UPDATE operation SET estimate=0,reserved=0 WHERE receipt=?",
                        [&receipt],
                    )
                    .map_err(internal)?;
                }
                tx.execute(
                    "UPDATE operation SET target=coalesce(?,target),
                        phase=CASE WHEN phase IN ('confirmed','settled') THEN phase ELSE ? END
                        WHERE receipt=?",
                    params![
                        target,
                        if target.is_some() {
                            "possible"
                        } else if failed_restore {
                            "rejected"
                        } else if cancelled {
                            "cancelled"
                        } else if rejected {
                            "rejected"
                        } else {
                            "unknown"
                        },
                        receipt
                    ],
                )
                .map_err(internal)?;
                let warned=target.is_some()&&latch_dispatch_warning(&tx,seq)?;
                tx.commit().map_err(internal)?;
                Ok(warned)
            }))
            .await;
        if recorded.is_err() {
            self.home.log("Takeover receipt requires reconciliation");
            if let Ok(summary) = &result {
                let id = summary.id.clone();
                self.ledger_store
                    .members
                    .write()
                    .unwrap()
                    .insert(id.clone());
                let key = reply_key.clone();
                let core = self.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if core
                        .home
                        .change_state(|s| {
                            s.managed_threads.insert(id.clone());
                            s.pending_bindings.insert(id.clone(), reply_key.clone());
                        })
                        .is_err()
                    {
                        core.home.log("Could not persist pending native binding");
                    }
                    if let Some(db) = core.ledger_store.connection.lock().unwrap().as_ref() {
                        repair_pending(&core.home, db);
                        core.reconcile_candidates(db);
                    }
                })
                .await;
                // Correlated ACP replies may already be buffered. Apply them only
                // after the destination has been recorded for reconciliation.
                self.track_submission(reply_rx, None, Some(key));
                return Err(AgentError::new(ErrorCode::DeliveryUnknown,"Native send completed but receipt storage failed. Open Usage on the desktop to reconcile before sending again."));
            }
            return result;
        }
        if matches!(recorded, Ok(true)) {
            if let Ok(summary) = &result {
                if let Some(thread) = self.sessions.get(&summary.id) {
                    thread.notify_budget_warning();
                }
            }
        }
        self.track_submission(reply_rx, None, Some(reply_key));
        if recorded.is_ok() && result.is_ok() {
            if let Ok(summary) = &result {
                if self.remember_member(summary.id.clone()).await.is_err() {
                    self.home.log("Could not persist managed member backup");
                }
            }
            if let Some(id) = replaced {
                self.ledger_store.members.write().unwrap().remove(&id);
                let core = self.clone();
                if !matches!(
                    tokio::task::spawn_blocking(move || core.home.change_state(|state| {
                        state.managed_threads.remove(&id);
                    }))
                    .await,
                    Ok(Ok(_))
                ) {
                    self.home.log("Could not update deleted member backup");
                }
            }
        }
        if recorded.is_ok() {
            if let Ok(summary) = &result {
                if let Some(thread) = self.sessions.get(&summary.id) {
                    if let Some(end) = thread.recent_confirmation(next) {
                        let _ = self
                            .native_confirmation(thread.meter_snapshot(8, true).0, end)
                            .await;
                    }
                }
            }
        }
        result
    }

    async fn resume_target(self: &Arc<Self>, id: &str, p: &Intent) -> Result<ThreadSummary> {
        let thread = self.thread(id).await?;
        let snapshot = thread.snapshot(Some(1));
        ensure_idle(&snapshot)?;
        let option = snapshot
            .options
            .iter()
            .find(|o| {
                o.category == ConfigCategory::Model
                    && o.id == p.target.option_id
                    && o.choices
                        .iter()
                        .any(|c| c.value == p.target.model && !c.danger)
            })
            .ok_or_else(|| bad_request("Model no longer available"))?;
        let change = |value: String| ThreadSetOptionParams {
            thread_id: id.into(),
            option_id: option.id.clone(),
            value,
        };
        let changed = option.current_value != p.target.model;
        let restore = || async {
            if changed
                && !thread
                    .apply_option(change(option.current_value.clone()))
                    .await
                    .is_ok_and(|state| {
                        state
                            .options
                            .iter()
                            .any(|o| o.id == option.id && o.current_value == option.current_value)
                    })
            {
                let _ = arco_agent_api::SUBMISSION_TRACE.try_with(|t| {
                    t.restore_failed
                        .store(true, std::sync::atomic::Ordering::Release)
                });
                self.home
                    .log("Model restore failed after a rejected prompt");
                return Err(AgentError::new(ErrorCode::Busy,"Rejected delivery. Model restoration failed. Open Usage on the desktop to confirm the live model."));
            }
            Ok(())
        };
        if changed || !snapshot.thread.live {
            let applied = thread.apply_option(change(p.target.model.clone())).await?;
            if !applied
                .options
                .iter()
                .any(|o| o.id == option.id && o.current_value == p.target.model)
            {
                restore().await?;
                return Err(busy());
            }
        }
        let cancelled = arco_agent_api::SUBMISSION_TRACE
            .try_with(|t| {
                t.reservation
                    .get()
                    .is_some_and(|r| r.load(std::sync::atomic::Ordering::Acquire) == 5)
            })
            .unwrap_or(false);
        let sent = if cancelled {
            Err(AgentError::new(
                ErrorCode::Busy,
                "Takeover cancelled before sending",
            ))
        } else {
            thread
                .send_inner(
                    p.content.clone(),
                    Some(arco_proto::rpc::ThreadSendMode::Queue),
                    Some(("local".into(), p.client_message_id.clone())),
                    true,
                )
                .await
        };
        if let Err(e) = sent {
            if proven_rejection(e.code) {
                restore().await?;
            }
            return Err(e);
        }
        if matches!(sent, Ok(false)) {
            return Err(AgentError::new(
                ErrorCode::DeliveryUnknown,
                "Receipt already used",
            ));
        }
        Ok(thread.snapshot(Some(1)).thread)
    }
}

fn apply_reply(
    db: &Connection,
    seq: i64,
    reply: Option<arco_agent_api::SubmissionReply>,
) -> rusqlite::Result<()> {
    use arco_agent_api::SubmissionReply::*;
    match reply {
        Some(Rejected) => {
            let changed = db.execute(
                "UPDATE operation SET phase='rejected',estimate=0,reserved=0
                    WHERE seq=? AND phase IN ('possible', 'confirmed', 'settled', 'unknown')",
                [seq],
            )?;
            if changed > 0 {
                db.execute(
                    "INSERT OR REPLACE INTO route_hold SELECT root,seq FROM operation
                   WHERE seq=? AND source!=target AND NOT EXISTS
                   (SELECT 1 FROM operation n WHERE n.root=operation.root
                    AND n.seq>operation.seq AND n.source!=n.target
                    AND n.phase IN ('confirmed','settled','possible'))",
                    [seq],
                )?;
                db.execute("DELETE FROM awaiting WHERE seq=?", [seq])?;
                db.execute("UPDATE custody SET reason='rejected' WHERE seq=?", [seq])?;
                db.execute("DELETE FROM pending_anchor WHERE seq=?", [seq])?;
            }
        }
        Some(Unknown) => {
            db.execute(
                "UPDATE operation SET phase='unknown'
                    WHERE seq=? AND phase='possible'",
                [seq],
            )?;
        }
        Some(Received) => {
            reconcile_received(db, seq)?;
            db.execute(
                "UPDATE operation SET phase='confirmed',
                    reserved=CASE WHEN phase='unknown' THEN 0 ELSE reserved END
                    WHERE seq=? AND phase IN ('possible', 'unknown')",
                [seq],
            )?;
            db.execute(
                "INSERT OR IGNORE INTO delivered
                    SELECT o.target,o.source,p.anchor
                    FROM pending_anchor p JOIN operation o USING(seq)
                    WHERE p.seq=? AND o.target IS NOT NULL
                    AND o.phase IN ('confirmed','settled')",
                [seq],
            )?;
            db.execute("DELETE FROM pending_anchor WHERE seq=?", [seq])?;
            db.execute("DELETE FROM custody WHERE seq=?", [seq])?;
        }
        None => {
            db.execute(
                "DELETE FROM custody WHERE seq=?
                    AND reason='pending' AND EXISTS(SELECT 1
                    FROM operation WHERE seq=? AND phase NOT IN ( 'queued', 'held', 'unknown',
                    'dispatching'))",
                params![seq, seq],
            )?;
        }
    }
    Ok(())
}

/// Change segment boundaries in the same transaction as the routing decision.
/// A repeated decision must not append the same open segment twice.
fn align_segments(
    db: &Connection,
    root: &str,
    active: &str,
    operation: Option<i64>,
    source_model: Option<&str>,
) -> rusqlite::Result<()> {
    let open: Option<(String, u64, Option<String>)> = db
        .query_row(
            "SELECT thread,first,model FROM segment WHERE root=? AND last IS NULL",
            [root],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let evidence = if let Some(seq) = operation {
        db.query_row(
            "SELECT o.source,o.target,o.model,e.source_end,e.first FROM operation o
            LEFT JOIN evidence e USING(seq) WHERE seq=?1 AND o.root=?2",
            params![seq, root],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<u64>>(3)?,
                    r.get::<_, Option<u64>>(4)?,
                ))
            },
        )
        .optional()?
    } else {
        None
    };
    let forward = evidence.as_ref().filter(|e| e.1.as_deref() == Some(active));
    let next_model = forward.map(|e| e.2.as_str());
    if let Some((id, _, model)) = &open {
        if id == active && (next_model.is_none() || model.as_deref() == next_model) {
            return Ok(());
        }
    }
    if let Some((old, from, _)) = open {
        let boundary = forward
            .filter(|e| e.0 == old)
            .and_then(|e| e.3)
            .unwrap_or(from)
            .max(from);
        db.execute(
            "UPDATE segment SET last=? WHERE root=? AND last IS NULL",
            params![boundary, root],
        )?;
    } else if let Some((source, _, _, Some(end), _)) = forward {
        if source != active || *end > 0 {
            db.execute(
                "INSERT INTO segment(root,thread,first,last,model,created) VALUES(?,?,0,?,?,?)",
                params![root, source, end, source_model, crate::now()],
            )?;
        }
    }
    let resume=db.query_row("SELECT last,model FROM segment WHERE root=? AND thread=? AND last IS NOT NULL ORDER BY seq DESC LIMIT 1",
        params![root,active],|r|Ok((r.get::<_,u64>(0)?,r.get::<_,Option<String>>(1)?))).optional()?.unwrap_or_default();
    let first = forward.and_then(|e| e.4).unwrap_or(resume.0);
    let model = next_model.or(resume.1.as_deref());
    db.execute(
        "INSERT INTO segment(root,thread,first,model,created) VALUES(?,?,?,?,?)",
        params![root, active, first, model, crate::now()],
    )?;
    Ok(())
}

fn align_resolved(db: &Connection, seq: i64) -> rusqlite::Result<()> {
    let (root, active, target): (String, String, Option<String>) = db.query_row(
        "SELECT r.root,r.active,o.target FROM operation o JOIN route r USING(root) WHERE o.seq=?",
        [seq],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if target.as_deref() == Some(&active) {
        promote_target(db, seq, &active)?;
        remember_prefix(db, seq, &active)?;
    }
    align_segments(db, &root, &active, Some(seq), None)
}

fn reconcile_received(db: &Connection, seq: i64) -> rusqlite::Result<()> {
    let changed = db.execute(
        "UPDATE route SET active=(SELECT target FROM operation WHERE seq=?1),
        revision=revision+1 WHERE root=(SELECT root FROM operation WHERE seq=?1) AND EXISTS(
        SELECT 1 FROM operation o JOIN evidence e USING(seq)
        JOIN member m ON m.thread=o.target AND m.root=o.root
        WHERE o.seq=?1 AND o.phase='unknown' AND o.root=route.root
        AND route.active=o.source AND route.revision=e.original_revision
        AND e.checked=0 AND NOT EXISTS(SELECT 1 FROM operation newer
            WHERE newer.root=o.root AND newer.seq>o.seq))",
        [seq],
    )?;
    if changed == 1 {
        align_resolved(db, seq)?;
    }
    Ok(())
}

fn require_route_choice(db: &Connection, root: &str) -> Result<()> {
    if db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM route_hold WHERE root=?)",
            [root],
            |r| r.get::<_, bool>(0),
        )
        .map_err(internal)?
    {
        return Err(AgentError::new(
            ErrorCode::Busy,
            "Rejected delivery. Open Usage on the desktop to choose a member.",
        ));
    }
    Ok(())
}

fn reconcile_proof(
    db: &Connection,
    thread: &str,
    turn: &str,
    ordinal: u64,
    hash: &str,
) -> rusqlite::Result<()> {
    let proof = db
        .query_row(
            "SELECT o.seq,o.root,o.source,e.original_revision,e.checked
                FROM evidence e JOIN operation o USING(seq)
                WHERE e.target=?1 AND e.first<=?2
                AND e.body_hash=?3 AND o.phase IN ('unknown','superseded')
                AND NOT EXISTS (SELECT 1 FROM operation later
                WHERE later.target=?1 AND later.seq>o.seq)
                ORDER BY o.seq DESC LIMIT 1",
            params![thread, ordinal, hash],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, bool>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((seq, root, source, revision, checked)) = proof else {
        return Ok(());
    };
    if db.execute(
        "INSERT OR IGNORE INTO attribution(seq, thread, turn, source) VALUES(?, ?, ?,
            'lateNativeProof')",
        params![seq, thread, turn],
    )? == 0
    {
        return Ok(());
    }
    db.execute(
        "UPDATE operation SET phase='confirmed',reserved=0 WHERE seq=?",
        [seq],
    )?;
    db.execute("DELETE FROM awaiting WHERE seq=?", [seq])?;
    db.execute("DELETE FROM custody WHERE seq=?", [seq])?;
    if !checked {
        let changed = db.execute(
            "UPDATE route SET active=?, revision=revision+1
                WHERE root=? AND active=? AND revision=?",
            params![thread, root, source, revision],
        )?;
        if changed == 1 {
            align_resolved(db, seq)?;
        }
    }
    Ok(())
}

fn select_survivor(db: &Connection, thread: &str, expected: &str) -> Result<()> {
    let changed = db
        .execute(
            "UPDATE route SET active=?1, revision=revision+1
                      WHERE active=?2 AND root=(SELECT root
                      FROM member WHERE thread=?1) AND NOT EXISTS(SELECT 1
                      FROM operation o WHERE o.root=route.root
                      AND phase IN ('dispatching', 'unknown'))",
            params![thread, expected],
        )
        .map_err(internal)?;
    if changed != 1 {
        return Err(busy());
    }

    let root: String = db
        .query_row("SELECT root FROM member WHERE thread=?", [thread], |r| {
            r.get(0)
        })
        .map_err(internal)?;
    align_segments(db, &root, thread, None, None).map_err(internal)?;
    Ok(())
}

fn proven_rejection(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::BadRequest
            | ErrorCode::Busy
            | ErrorCode::NotResumable
            | ErrorCode::AgentUnavailable
    )
}

fn ensure_idle(s: &ThreadOpenResult) -> Result<()> {
    if !s.thread.resumable
        || !s.queue.is_empty()
        || matches!(
            s.thread.status,
            ThreadStatus::Running | ThreadStatus::AwaitingInput
        )
    {
        return Err(busy());
    }
    Ok(())
}

fn observe(db: &Connection, s: &ThreadOpenResult) -> rusqlite::Result<()> {
    observe_with_proof(db, s, None)
}

fn observe_with_proof(
    db: &Connection,
    s: &ThreadOpenResult,
    new_end: Option<u64>,
) -> rusqlite::Result<()> {
    let last_end = s
        .items
        .iter()
        .rev()
        .find(|i| matches!(i.kind, ItemKind::TurnEnd { .. }))
        .map(|i| i.ordinal);
    let mut newly_attributed = new_end.is_some() && new_end == last_end;
    // Consume every terminal boundary before looking at optional counters. A
    // missing counter must not let the next response settle the previous turn.
    for item in &s.items {
        if !matches!(item.kind, ItemKind::TurnEnd { .. }) {
            continue;
        }
        let key = item.turn_id.as_ref().unwrap_or(&item.id);
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM attribution WHERE thread=? AND turn=?)",
            params![s.thread.id, key],
            |r| r.get::<_, bool>(0),
        )? {
            continue;
        }
        let seq = db
            .query_row(
                "SELECT a.seq FROM awaiting a JOIN operation o USING(seq) LEFT JOIN turn_binding b USING(seq)
                     WHERE a.thread=?1 AND o.phase IN ('possible','confirmed')
                     AND ((b.turn IS NULL AND a.first<=?2) OR b.turn=?3
                        OR b.turn=(SELECT prompt FROM turn_alias WHERE thread=?1 AND turn=?3))
                     ORDER BY b.turn IS NOT NULL DESC,a.first DESC,a.seq DESC LIMIT 1",
                 params![s.thread.id,item.ordinal,key],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        if let Some(seq) = seq {
            db.execute(
                "INSERT OR IGNORE INTO attribution(seq, thread, turn, source) VALUES(?, ?, ?,
                    'unmeasured')",
                params![seq, s.thread.id, key],
            )?;
            newly_attributed |= last_end == Some(item.ordinal);
            db.execute("DELETE FROM awaiting WHERE seq=?", [seq])?;
            db.execute("UPDATE operation SET reserved=0 WHERE seq=?", [seq])?;
        }
    }
    observe_counts(db, s, newly_attributed)
}

fn apply_provider_split(db: &Connection, seq: i64, id: &str, key: &str) -> rusqlite::Result<()> {
    let (root, agent, selected): (String, String, String) = db.query_row(
        "SELECT root,agent,model FROM operation WHERE seq=?",
        [seq],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if db.execute("INSERT OR IGNORE INTO attributed_delta VALUES(?)", [seq])? == 0 {
        return Ok(());
    }
    let mut q = db.prepare(
        "SELECT model,input,cached,output,reasoning FROM provider_delta WHERE thread=? AND turn=?",
    )?;
    let mut rows = q.query(params![id, key])?;
    while let Some(row) = rows.next()? {
        let model: String = row.get(0)?;
        let input: u64 = row.get(1)?;
        let cached: Option<u64> = row.get(2)?;
        let output: u64 = row.get(3)?;
        let reasoning: Option<u64> = row.get(4)?;
        db.execute("INSERT INTO model_total VALUES(?,?,?,?,?,?,?)
            ON CONFLICT(root,agent,model) DO UPDATE SET input=coalesce(input,0)+excluded.input,
            output=coalesce(output,0)+excluded.output,
            cached=CASE WHEN excluded.cached IS NULL THEN cached ELSE coalesce(cached,0)+excluded.cached END,
            reasoning=CASE WHEN excluded.reasoning IS NULL THEN reasoning ELSE coalesce(reasoning,0)+excluded.reasoning END",
            params![root,agent,model,input,cached,output,reasoning])?;
        if model != selected {
            let cost = input.saturating_add(output);
            db.execute(
                "UPDATE model_policy SET baseline=baseline+CASE WHEN model=?1 THEN ?2 ELSE -?2 END
                WHERE agent=?3 AND model IN (?1,?4) AND cut>=?5",
                params![model, cost, agent, selected, seq],
            )?;
            db.execute(
                "UPDATE model_budget SET exposure=exposure-? WHERE agent=? AND model=?",
                params![cost, agent, selected],
            )?;
            db.execute(
                "INSERT INTO model_budget(agent,model,exposure) VALUES(?,?,?)
                ON CONFLICT(agent,model) DO UPDATE SET exposure=exposure+excluded.exposure",
                params![agent, model, cost],
            )?;
        }
    }
    Ok(())
}

fn observe_counts(
    db: &Connection,
    s: &ThreadOpenResult,
    newly_attributed: bool,
) -> rusqlite::Result<()> {
    let id = &s.thread.id;
    let codex = crate::history::is_codex(&s.thread.agent_id);
    let mut ends = s
        .items
        .iter()
        .filter(|i| matches!(i.kind, ItemKind::TurnEnd { .. }))
        .peekable();
    let mut cumulative = None;
    if codex {
        let Some(total) = &s.usage.total else {
            return Ok(());
        };
        let mut now = [
            total.input,
            total.cached_input,
            total.output,
            total.reasoning,
        ];
        let old = db
            .query_row(
                "SELECT input,cached,output,reasoning FROM counters WHERE thread=?",
                [id],
                |row| {
                    Ok([
                        row.get::<_, Option<u64>>(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                    ])
                },
            )
            .optional()?;
        let mut reset = false;
        if let Some(old) = old {
            if ends.peek().is_none() {
                return Ok(());
            }
            let mut delta = [None; 4];
            for ((slot, n), prev) in delta.iter_mut().zip(&mut now).zip(old) {
                if let (Some(current), Some(previous)) = (*n, prev) {
                    reset |= current < previous;
                    *slot = current.checked_sub(previous);
                }
                if n.is_none() {
                    *n = prev;
                }
            }
            if !reset
                && (delta.iter().any(|v| v.is_some_and(|n| n > 0))
                    || (newly_attributed && delta[0].is_some() && delta[2].is_some()))
            {
                cumulative = Some(delta);
            }
        }
        if reset
            && !newly_attributed
            && s.items
                .iter()
                .rev()
                .find(|i| matches!(i.kind, ItemKind::TurnEnd { .. }))
                .is_some_and(|item| {
                    db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM attribution WHERE thread=? AND turn=?)",
                        params![id, item.turn_id.as_ref().unwrap_or(&item.id)],
                        |row| row.get::<_, bool>(0),
                    )
                    .unwrap_or(true)
                })
        {
            return Ok(());
        }
        db.execute(
            "INSERT OR REPLACE INTO counters VALUES(?,?,?,?,?)",
            params![id, now[0], now[1], now[2], now[3]],
        )?;
        if reset {
            db.execute(
                "INSERT INTO stream(thread, reset) VALUES(?, 1)
                    ON CONFLICT(thread) DO UPDATE SET reset=reset+1",
                [id],
            )?;
        }
        if cumulative.is_none() {
            return Ok(());
        }
    }
    while let Some(item) = ends.next() {
        let ItemKind::TurnEnd { usage, .. } = &item.kind else {
            continue;
        };
        let key = item.turn_id.as_ref().unwrap_or(&item.id);
        let breakdown = if s.thread.agent_id == "claude" {
            db.query_row(
                "SELECT sum(input),sum(cached),sum(output),sum(reasoning) FROM provider_delta
                WHERE thread=? AND turn=? HAVING count(*)>0",
                params![id, key],
                |r| Ok([r.get::<_, Option<u64>>(0)?, r.get(1)?, r.get(2)?, r.get(3)?]),
            )
            .optional()?
        } else {
            None
        };
        let (values, source) = if let Some(delta) = cumulative {
            if ends.peek().is_some() {
                continue;
            }
            (delta, "nativeCumulativeDelta")
        } else if let Some(parts) = breakdown.filter(|parts| {
            usage
                .as_ref()
                .is_none_or(|u| parts[0] >= u.input && parts[2] >= u.output)
        }) {
            (parts, "providerModelDelta")
        } else if let Some(u) = usage {
            (
                [u.input, u.cached_input, u.output, u.reasoning],
                if s.thread.agent_id == "claude" {
                    "partialMainLoop"
                } else {
                    "nativeTurn"
                },
            )
        } else {
            continue;
        };
        if values.iter().all(Option::is_none) {
            continue;
        }
        let existing = db
            .query_row(
                "SELECT seq FROM attribution WHERE thread=? AND turn=?",
                params![id, key],
                |r| r.get::<_, i64>(0),
            )
            .optional()?;
        let Some(seq) = existing else {
            db.execute(
                "INSERT INTO gaps(thread,turn,input,output) SELECT ?1,?2,?3,?4
                WHERE EXISTS(SELECT 1 FROM member WHERE thread=?1) ON CONFLICT(thread,turn)
                DO UPDATE SET input=excluded.input,output=excluded.output",
                params![id, key, values[0], values[2]],
            )?;
            continue;
        };
        db.execute(
            "DELETE FROM gaps WHERE thread=? AND turn=?",
            params![id, key],
        )?;
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM attributed_delta WHERE seq=?)",
            [seq],
            |r| r.get::<_, bool>(0),
        )? {
            continue;
        }
        let detailed = source == "providerModelDelta";
        db.execute(
            "UPDATE attribution SET source=? WHERE seq=?",
            params![source, seq],
        )?;
        let mut measured = values;
        if codex {
            let prior = db
                .query_row(
                    "SELECT input, cached, output, reasoning
                      FROM meter WHERE thread=? AND turn=?",
                    params![id, key],
                    |r| Ok([r.get::<_, Option<u64>>(0)?, r.get(1)?, r.get(2)?, r.get(3)?]),
                )
                .optional()?
                .unwrap_or_default();
            for (v, previous) in measured.iter_mut().zip(prior) {
                if let Some(n) = previous {
                    *v = Some(n.saturating_add(v.unwrap_or_default()));
                }
            }
        }
        if detailed {
            // A late breakdown replaces any previously recorded main-loop-only counters.
            db.execute("UPDATE model_total SET input=model_total.input-coalesce(m.input,0),cached=model_total.cached-coalesce(m.cached,0),
                output=model_total.output-coalesce(m.output,0),reasoning=model_total.reasoning-coalesce(m.reasoning,0)
                FROM (SELECT o.root AS r,o.agent AS a,o.model AS k,t.input,t.cached,t.output,t.reasoning
                FROM operation o JOIN meter t ON t.thread=? AND t.turn=? WHERE o.seq=?) m
                WHERE root=m.r AND agent=m.a AND model=m.k", params![id,key,seq])?;
        }
        if !detailed {
            db.execute(
                "INSERT INTO model_total(root, agent, model, input, cached, output,
                reasoning) SELECT o.root, o.agent, o.model, ?1, ?2, ?3, ?4
                FROM operation o WHERE o.seq=?5
                ON CONFLICT(root,agent,model) DO UPDATE
                SET input=CASE WHEN ?1 IS NULL THEN input ELSE coalesce(input,
                0)+?1-coalesce((SELECT input FROM meter
                WHERE thread=?6 AND turn=?7), 0) END, cached=CASE
                WHEN ?2 IS NULL THEN cached ELSE coalesce(cached, 0)+?2-coalesce((SELECT
                cached FROM meter WHERE thread=?6
                AND turn=?7), 0) END, output=CASE
                WHEN ?3 IS NULL THEN output ELSE coalesce(output, 0)+?3-coalesce((SELECT
                output FROM meter WHERE thread=?6
                AND turn=?7), 0) END, reasoning=CASE
                WHEN ?4 IS NULL THEN reasoning ELSE coalesce(reasoning,
                0)+?4-coalesce((SELECT reasoning
                FROM meter WHERE thread=?6 AND turn=?7), 0) END",
                params![
                    measured[0],
                    measured[1],
                    measured[2],
                    measured[3],
                    seq,
                    id,
                    key
                ],
            )?;
        } else {
            apply_provider_split(db, seq, id, key)?;
        }
        db.execute(
            "INSERT OR REPLACE INTO meter(thread, turn, model, input, cached, output,
                reasoning) SELECT ?,?,model,?,?,?,?
                FROM operation WHERE seq=?",
            params![
                id,
                key,
                measured[0],
                measured[1],
                measured[2],
                measured[3],
                seq
            ],
        )?;
        if let (Some(input), Some(output)) = (measured[0], measured[2]) {
            let cost = input.saturating_add(output);
            db.execute(
                "UPDATE attribution SET cost=? WHERE seq=?",
                params![cost, seq],
            )?;
            db.execute(
                "UPDATE operation SET estimate=?,reserved=0,phase='settled' WHERE seq=?",
                params![cost, seq],
            )?;
        }
    }
    Ok(())
}

impl Core {
    pub(crate) async fn record_provider_usage(
        self: &Arc<Self>,
        id: String,
        turn: String,
        prompt: String,
        models: BTreeMap<String, arco_proto::TokenUsage>,
    ) -> Result<()> {
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            tx.execute(
                "INSERT OR IGNORE INTO turn_alias VALUES(?,?,?)",
                params![id, turn, prompt],
            )
            .map_err(internal)?;
            for (name, u) in models {
                tx.execute(
                    "INSERT OR IGNORE INTO provider_delta VALUES(?,?,?,?,?,?,?)",
                    params![
                        id,
                        turn,
                        name,
                        u.input,
                        u.cached_input,
                        u.output,
                        u.reasoning
                    ],
                )
                .map_err(internal)?;
            }
            tx.commit().map_err(internal)
        })
        .await
    }
    pub(crate) async fn admit_model_change(
        self: &Arc<Self>,
        s: ThreadOpenResult,
        change: &ThreadSetOptionParams,
    ) -> Result<()> {
        if !s
            .options
            .iter()
            .any(|o| o.id == change.option_id && o.category == ConfigCategory::Model)
        {
            return Ok(());
        }
        self.ledger_ready().await;
        if !self.managed_thread(&s.thread.id) {
            return Ok(());
        }
        let model = change.value.clone();
        self.ledger(move |db| {
            if !matches!(
                s.thread.status,
                ThreadStatus::Running | ThreadStatus::AwaitingInput
            ) {
                let tx = db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(internal)?;
                observe(&tx, &s).map_err(internal)?;
                tx.commit().map_err(internal)?;
            }
            let r = route(db, &s.thread.id, &s.thread.agent_id).map_err(internal)?;
            require_route_choice(db, &r.root)?;
            if r.active != s.thread.id {
                return Err(inactive_member());
            }
            check_pending_delivery(db, &r.root)?;
            if db.query_row("SELECT EXISTS(SELECT 1 FROM operation WHERE root=? AND phase IN ('queued','held'))",[&r.root],|r|r.get::<_,bool>(0)).map_err(internal)?{
                return Err(busy());
            }
            let running = matches!(
                s.thread.status,
                ThreadStatus::Running | ThreadStatus::AwaitingInput
            );
            if running
                && db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM model_budget
                      WHERE agent=? AND model=? AND limit_tokens>0)",
                        params![s.thread.agent_id, model],
                        |row| row.get::<_, bool>(0),
                    )
                    .map_err(internal)?
            {
                return Err(busy());
            }
            check_model(db, &s.thread.agent_id, &model, None, 1)
        })
        .await
    }
    pub(crate) async fn admit_native(
        self: &Arc<Self>,
        (s, first): (ThreadOpenResult, u64),
        content: &[ContentBlock],
        attempt: Option<&(String, String)>,
        side: bool,
    ) -> Result<Option<(i64, arco_agent_api::WriteTarget)>> {
        if !self.managed_thread(&s.thread.id) {
            return Ok(None);
        }
        let context = occupancy(&s);
        let estimate = reserve_requests(
            context.unwrap_or_default(),
            blocks(content),
            if side { 1 } else { 3 },
        )?;
        let key = attempt.map(|a| digest((&s.thread.id, a))).transpose()?;
        let (body, fingerprint) = if content.iter().any(|v| {
            matches!(v, ContentBlock::Image { .. })
                || matches!(v,ContentBlock::Text{text} if text.len()>32768)
        }) {
            let parts = content.to_vec();
            tokio::task::spawn_blocking(move || {
                let body = body_bytes(&parts)?;
                let hash = format!("{:x}", Sha256::digest(&body));
                Ok::<_, AgentError>((body, hash))
            })
            .await
            .map_err(internal)??
        } else {
            let body = body_bytes(content)?;
            let hash = format!("{:x}", Sha256::digest(&body));
            (body, hash)
        };
        let account = self.target_account(&s.thread.agent_id).flatten();
        let owner = attempt.map(|a| a.0.clone());
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            let id = &s.thread.id;
            let agent = &s.thread.agent_id;
            if !tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM member WHERE thread=?)",
                    [id],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(internal)?
            {
                return Err(busy());
            }
            if key.is_none() && !side {
                return Err(bad_request("Managed sends require clientMessageId"));
            }
            if !matches!(
                s.thread.status,
                ThreadStatus::Running | ThreadStatus::AwaitingInput
            ) {
                observe(&tx, &s).map_err(internal)?;
            }
            let r = route(&tx, id, agent).map_err(internal)?;
            require_route_choice(&tx, &r.root)?;
            if &r.active != id {
                return Err(inactive_member());
            }
            check_pending_delivery(&tx, &r.root)?;
            if r.limit
                .is_some_and(|n| n > 0 && r.spent.saturating_add(estimate + 1024) > n)
            {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Token budget paused this send",
                ));
            }
            let model = s
                .options
                .iter()
                .find(|o| o.category == ConfigCategory::Model)
                .map(|o| o.current_value.as_str())
                .or(s.thread.model.as_deref())
                .unwrap_or("unknown");
            let expectation = target_from_db(&tx, id, agent, model, account)?;
            check_model(&tx, agent, model, None, estimate + 1024)?;
            tx.execute(
                "INSERT INTO operation(receipt, root, source, target, agent, model,
                    fingerprint, phase, created, estimate, reserved) VALUES(coalesce(?,
                    hex(randomblob(16))), ?, ?, ?, ?, ?, ?, ?, ?, ?, 1024)",
                params![
                    key,
                    r.root,
                    id,
                    id,
                    agent,
                    model,
                    fingerprint,
                    if side { "possible" } else { "dispatching" },
                    crate::now(),
                    estimate
                ],
            )
            .map_err(|_| {
                AgentError::new(
                    ErrorCode::DeliveryUnknown,
                    "Check native history before retrying",
                )
            })?;
            tx.execute(
                "UPDATE route SET revision=revision+1 WHERE root=?",
                [&r.root],
            )
            .map_err(internal)?;
            let seq = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO billing VALUES(?,?,?)",
                params![
                    if side { "sideEstimate" } else { "estimate" },
                    seq,
                    context.is_none()
                ],
            )
            .map_err(internal)?;
            if !side {
                tx.execute(
                    "INSERT INTO awaiting VALUES(?,?,?)",
                    params![seq, id, first],
                )
                .map_err(internal)?;
                let body = stage_body(&tx, format!("o:{seq}"), &r.root, body)?;
                tx.execute(
                    "INSERT INTO custody VALUES(?,?,?,'pending')",
                    params![seq, owner, body],
                )
                .map_err(internal)?;
                tx.execute(
                    "INSERT INTO evidence(seq,original_revision,body_hash,target,first)
                      VALUES(?,?,?,?,?)",
                    params![seq, r.revision + 1, fingerprint, id, first],
                )
                .map_err(internal)?;
            }
            tx.commit().map_err(internal)?;
            Ok(Some((seq, expectation)))
        })
        .await
    }

    pub(crate) fn track_submission(
        self: &Arc<Self>,
        mut replies: tokio::sync::mpsc::UnboundedReceiver<arco_agent_api::SubmissionReply>,
        seq: Option<i64>,
        key: Option<String>,
    ) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let reply = replies.recv().await;
            let Some(core) = weak.upgrade() else { return };
            let notice = core
                .ledger(move |db| {
                    let tx = db
                        .transaction_with_behavior(TransactionBehavior::Immediate)
                        .map_err(internal)?;
                    let seq = match seq {
                        Some(n) => n,
                        None => tx
                            .query_row("SELECT seq FROM operation WHERE receipt=?", [key], |r| {
                                r.get::<_, i64>(0)
                            })
                            .map_err(internal)?,
                    };
                    apply_reply(&tx, seq, reply).map_err(internal)?;
                    let notify = if reply == Some(arco_agent_api::SubmissionReply::Rejected) {
                        tx.query_row(
                            "SELECT target FROM operation WHERE seq=? AND phase='rejected'",
                            [seq],
                            |r| r.get::<_, Option<String>>(0),
                        )
                        .optional()
                        .map_err(internal)?
                        .flatten()
                    } else {
                        None
                    };
                    tx.commit().map_err(internal)?;
                    Ok(notify)
                })
                .await;
            match notice {
                Ok(Some(id)) => {
                    if let Some(thread) = core.sessions.get(&id) {
                        thread.notify_rejection();
                    }
                }
                Ok(None) => {}
                Err(_) => core
                    .home
                    .log("Could not record the correlated provider reply"),
            }
        });
    }

    pub(crate) async fn settle_side(
        self: &Arc<Self>,
        seq: i64,
        failure: Option<ErrorCode>,
    ) -> Result<()> {
        let phase = match failure {
            None => "confirmed",
            Some(ErrorCode::DeliveryUnknown) => "possible",
            Some(_) => "rejected",
        };
        self.ledger(move |db| {
            retry_record(db, |db| {
                db.execute(
                    "UPDATE operation SET reserved=0, estimate=CASE
                    WHEN ?1='rejected' THEN 0 ELSE estimate END, phase=?1
                    WHERE seq=?2 AND phase='possible'",
                    params![phase, seq],
                )
                .map_err(internal)?;
                Ok(())
            })
        })
        .await
    }

    pub(crate) async fn hold_queue(
        self: &Arc<Self>,
        seqs: Vec<i64>,
        reason: &'static str,
    ) -> Result<()> {
        self.ledger(move |db| {
            retry_record(db, |db| {
                let tx = db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(internal)?;
                for &seq in &seqs {
                    let changed = tx
                        .execute(
                            "UPDATE operation SET phase='held'
                      WHERE seq=? AND phase IN ( 'queued', 'held', 'dispatching')",
                            [seq],
                        )
                        .map_err(internal)?;
                    if changed != 1 {
                        return Err(busy());
                    }
                    tx.execute(
                        "INSERT OR IGNORE INTO hold_reason VALUES(?,?)",
                        params![seq, reason],
                    )
                    .map_err(internal)?;
                    if tx
                        .execute(
                            "UPDATE custody SET reason=? WHERE seq=?",
                            params![reason, seq],
                        )
                        .map_err(internal)?
                        != 1
                    {
                        return Err(busy());
                    }
                }
                tx.commit().map_err(internal)
            })
        })
        .await
    }

    pub(crate) async fn queued_transition(
        self: &Arc<Self>,
        seq: i64,
        snapshot: Option<(ThreadOpenResult, u64)>,
    ) -> Result<Option<arco_agent_api::WriteTarget>> {
        let account = snapshot
            .as_ref()
            .and_then(|(s, _)| self.target_account(&s.thread.agent_id).flatten());
        self.ledger(move |db| {
            let mut expectation = None;
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            if let Some((s, first)) = snapshot {
                if !matches!(
                    s.thread.status,
                    ThreadStatus::Running | ThreadStatus::AwaitingInput
                ) {
                    observe(&tx, &s).map_err(internal)?;
                }
                let body: Vec<u8> = tx
                    .query_row("SELECT body FROM custody WHERE seq=?", [seq], |row| {
                        row.get(0)
                    })
                    .map_err(internal)?;
                let submitted: Vec<ContentBlock> =
                    serde_json::from_slice(&read_body(&tx, body)?).map_err(internal)?;
                let revised = reserve(occupancy(&s).unwrap_or_default(), blocks(&submitted))?;
                tx.execute(
                    "UPDATE operation SET estimate=? WHERE seq=? AND phase IN ('queued','held')",
                    params![revised, seq],
                )
                .map_err(internal)?;
                let r = route(&tx, &s.thread.id, &s.thread.agent_id).map_err(internal)?;
                require_route_choice(&tx, &r.root)?;
                check_pending_delivery(&tx, &r.root)?;
                if r.active != s.thread.id || r.limit.is_some_and(|n| n > 0 && r.spent > n) {
                    return Err(busy());
                }
                let (agent, model) = tx
                    .query_row(
                        "SELECT agent,model FROM operation WHERE seq=?",
                        [seq],
                        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                    )
                    .map_err(internal)?;
                let effective = s
                    .options
                    .iter()
                    .find(|o| o.category == ConfigCategory::Model)
                    .map(|o| o.current_value.as_str())
                    .or(s.thread.model.as_deref())
                    .unwrap_or("unknown");
                if effective != model || agent != s.thread.agent_id {
                    return Err(busy());
                }
                expectation = Some(target_from_db(&tx, &s.thread.id, &agent, &model, account)?);
                guard_model_id(&tx, &agent, &model)?;
                let paused = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM operation o
                      JOIN model_budget b USING(agent, model)
                      LEFT JOIN model_policy p USING(agent,model)
                      WHERE o.seq=? AND b.limit_tokens>0
                      AND b.exposure-coalesce(p.baseline,0)>b.limit_tokens)",
                        [seq],
                        |r| r.get::<_, bool>(0),
                    )
                    .map_err(internal)?;
                if paused {
                    return Err(busy());
                }
                let updated = tx
                    .execute(
                        "UPDATE operation SET phase='dispatching'
                      WHERE seq=? AND phase IN ('queued', 'held')",
                        [seq],
                    )
                    .map_err(|_| busy())?;
                if updated != 1 {
                    return Err(busy());
                }
                tx.execute(
                    "UPDATE awaiting SET first=? WHERE seq=?",
                    params![first, seq],
                )
                .map_err(internal)?;
                tx.execute(
                    "UPDATE evidence SET first=? WHERE seq=?",
                    params![first, seq],
                )
                .map_err(internal)?;
            } else {
                if tx
                    .execute(
                        "UPDATE operation SET phase='cancelled', estimate=0, reserved=0
                      WHERE seq=? AND phase IN ('queued', 'held')",
                        [seq],
                    )
                    .map_err(internal)?
                    != 1
                {
                    return Err(busy());
                }
                tx.execute("DELETE FROM awaiting WHERE seq=?", [seq])
                    .map_err(internal)?;
                tx.execute("DELETE FROM custody WHERE seq=?", [seq])
                    .map_err(internal)?;
            }
            tx.commit().map_err(internal)?;
            Ok(expectation)
        })
        .await
    }

    pub(crate) async fn settle_native(
        self: &Arc<Self>,
        seq: i64,
        result: &Result<bool>,
        queued: bool,
        turn: Option<String>,
        ordering: Option<(
            tokio::sync::MutexGuard<'_, ()>,
            std::sync::Weak<crate::sessions::Thread>,
        )>,
        immediate: Option<Option<arco_agent_api::SubmissionReply>>,
    ) -> Result<bool> {
        let phase = match result {
            Ok(_) if queued => "queued",
            Ok(_) => "possible",
            Err(error) if error.code == ErrorCode::DeliveryUnknown => "unknown",
            Err(_) => "rejected",
        };
        // Only a positive provider receipt permits a fast acknowledgement.
        // Acquire the writer before unlocking the thread. Follow-up admissions,
        // metering and recovery therefore cannot run ahead of this settlement.
        let notify = ordering
            .as_ref()
            .filter(|_| {
                matches!(result, Ok(true))
                    && !queued
                    && immediate == Some(Some(arco_agent_api::SubmissionReply::Received))
            })
            .map(|(_, thread)| thread.clone());
        let fallback = if phase == "possible" {
            "unknown"
        } else {
            phase
        };
        let mut repair = SettlementRepair {
            core: self.clone(),
            seq,
            phase: fallback,
            armed: true,
        };
        let job = self
            .ledger_task(ordering, move |db| {
                let result = retry_record(db, |db| {
                    let tx = db
                        .transaction_with_behavior(TransactionBehavior::Immediate)
                        .map_err(internal)?;
                    let db = &tx;
                    if let Some(key) = &turn {
                        db.execute(
                            "INSERT OR IGNORE INTO turn_binding VALUES(?,?)",
                            params![seq, key],
                        )
                        .map_err(internal)?;
                    }
                    let changed = db
                        .execute(
                            "UPDATE operation SET phase=?1, estimate=CASE
                      WHEN ?1='rejected' THEN 0 ELSE estimate END, reserved=CASE
                      WHEN ?1='rejected' THEN 0 ELSE reserved END
                      WHERE seq=?2 AND phase='dispatching'",
                            params![phase, seq],
                        )
                        .map_err(internal)?;
                    if changed != 1 {
                        return Err(busy());
                    }
                    if let Some(reply) = immediate {
                        apply_reply(db, seq, reply).map_err(internal)?;
                    }
                    latch_dispatch_warning(db, seq).and_then(|warn| {
                        tx.commit().map_err(internal)?;
                        Ok(warn)
                    })
                });
                repair.armed = result.is_err();
                drop(repair);
                result
            })
            .await?;
        if let Some(thread) = notify {
            tokio::spawn(async move {
                if let Some(owner) = thread.upgrade() {
                    match job.await {
                        Ok(Ok(true)) => owner.notify_budget_warning(),
                        Ok(Ok(false)) => {}
                        _ => owner.notify_settle_failure(),
                    }
                }
            });
            return Ok(false);
        }
        job.await.map_err(internal)?
    }

    pub(crate) async fn choose_route(
        self: &Arc<Self>,
        thread: String,
        expected: String,
    ) -> Result<()> {
        let (snapshot, owner) = self.open_with_output(&thread, Some(1), true).await?;
        let _gate = owner.route_gate.try_write().map_err(|_| busy())?;
        ensure_idle(&snapshot)?;
        if expected == thread {
            return Err(busy());
        }
        if !self.thread_deleted(&expected) {
            match self.open_with_output(&expected, Some(1), true).await {
                Ok((s, _)) if !s.thread.resumable => {}
                Err(e) if matches!(e.code, ErrorCode::NotFound | ErrorCode::NotResumable) => {}
                _ => return Err(busy()),
            }
        }
        let _op = owner.operations.lock().await;
        ensure_idle(&owner.snapshot(Some(1)))?;
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            select_survivor(&tx, &thread, &expected)?;
            tx.commit().map_err(internal)
        })
        .await
    }

    pub(crate) async fn acknowledge_unknown(
        self: &Arc<Self>,
        thread: String,
        seq: i64,
        chosen: String,
        prepare_resend: bool,
    ) -> Result<Vec<ContentBlock>> {
        let owner = self.open_with_output(&thread, Some(1), true).await?.1;
        let _gate = owner.route_gate.try_write().map_err(|_| busy())?;
        let (_, actor) = self.open_with_output(&chosen, Some(1), true).await?;
        let _other = if chosen != thread {
            Some(actor.route_gate.try_write().map_err(|_| busy())?)
        } else {
            None
        };
        let _op = owner.operations.lock().await;
        let _selected_op = if chosen != thread {
            Some(actor.operations.try_lock().map_err(|_| busy())?)
        } else {
            None
        };
        ensure_idle(&actor.snapshot(Some(1)))?;
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            let count = tx
                .execute(
                    "UPDATE operation SET phase='superseded',reserved=0
                      WHERE seq=?1 AND (source=?2 OR target=?2)
                      AND (phase='unknown' OR seq IN (SELECT seq FROM route_hold))
                      AND (?3=source OR ?3=target)
                      AND root=(SELECT root FROM member
                      WHERE thread=?3)",
                    params![seq, thread, chosen],
                )
                .map_err(internal)?;
            if count != 1 {
                return Err(busy());
            }
            let changed = tx
                .execute(
                    "UPDATE route SET active=?1,revision=revision+1
                      WHERE root=(SELECT root FROM operation
                      WHERE seq=?2) AND active IN (SELECT source
                      FROM operation WHERE seq=?2 UNION
                      SELECT target FROM operation WHERE seq=?2)",
                    params![chosen, seq],
                )
                .map_err(internal)?;
            if changed != 1 {
                return Err(busy());
            }
            align_resolved(&tx, seq).map_err(internal)?;
            let rejected = tx
                .execute("DELETE FROM route_hold WHERE seq=?", [seq])
                .map_err(internal)?
                != 0;
            if rejected {
                tx.execute("UPDATE operation SET phase='rejected' WHERE seq=?", [seq])
                    .map_err(internal)?;
            } else if !prepare_resend {
                tx.execute("DELETE FROM custody WHERE seq=?", [seq])
                    .map_err(internal)?;
            }
            let draft = if prepare_resend {
                let bytes: Vec<u8> = tx
                    .query_row("SELECT body FROM custody WHERE seq=?", [seq], |r| r.get(0))
                    .map_err(internal)?;
                tx.execute("UPDATE custody SET reason='returned' WHERE seq=?", [seq])
                    .map_err(internal)?;
                serde_json::from_slice(&read_body(&tx, bytes)?).map_err(internal)?
            } else {
                Vec::new()
            };
            tx.execute("UPDATE evidence SET checked=1 WHERE seq=?", [seq])
                .map_err(internal)?;
            tx.execute("DELETE FROM awaiting WHERE seq=?", [seq])
                .map_err(internal)?;
            tx.commit().map_err(internal)?;
            Ok(draft)
        })
        .await
    }

    pub(crate) async fn bindings(
        self: &Arc<Self>,
        ids: Vec<String>,
    ) -> Result<Vec<arco_proto::conversation::Binding>> {
        if ids.len() > 500 {
            return Err(bad_request("Too many conversation members"));
        }
        self.ledger_ready().await;
        let ids: Vec<_> = ids
            .into_iter()
            .filter(|id| self.managed_thread(id) && !self.thread_deleted(id))
            .collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let core = self.clone();
        self.ledger(move |db| {
            let mut stmt = db
                .prepare_cached(
                    "SELECT DISTINCT r.root,r.active,r.revision,m.thread
                 FROM json_each(?1) j JOIN member seed ON seed.thread=j.value
                 JOIN route r ON r.root=seed.root JOIN member m ON m.root=r.root",
                )
                .map_err(internal)?;
            let mut groups = BTreeMap::new();
            let mut rows = stmt
                .query([serde_json::to_string(&ids).map_err(internal)?])
                .map_err(internal)?;
            while let Some(row) = rows.next().map_err(internal)? {
                let root: String = row.get(0).map_err(internal)?;
                let active: String = row.get(1).map_err(internal)?;
                let revision: u64 = row.get(2).map_err(internal)?;
                let thread: String = row.get(3).map_err(internal)?;
                if core.thread_deleted(&active) || core.thread_deleted(&thread) {
                    continue;
                }
                groups
                    .entry(root.clone())
                    .or_insert(arco_proto::conversation::Binding {
                        root,
                        active,
                        revision,
                        members: Vec::new(),
                    })
                    .members
                    .push(thread);
            }
            Ok(groups.into_values().collect())
        })
        .await
    }

    pub(crate) async fn timeline_page(
        self: &Arc<Self>,
        p: arco_proto::conversation::TimelineRequest,
    ) -> Result<Option<arco_proto::conversation::TimelinePage>> {
        use arco_proto::conversation::{PageRequest, TimelinePage};
        self.check_thread_visible(&p.thread_id)?;
        if !self.membership_ready(&p.thread_id).await {
            return Ok(None);
        }
        let active = p.thread_id.clone();
        let entry = self
            .ledger(move |db| {
                db.query_row(
                    "SELECT r.root,coalesce((SELECT value FROM history_version WHERE root=r.root),0),cur.first,s.seq,s.thread,s.model,s.first,s.last,
                 EXISTS(SELECT 1 FROM segment e WHERE e.root=r.root AND e.seq<s.seq)
                 FROM route r JOIN member m ON r.root=m.root
                 JOIN segment cur ON cur.root=r.root AND cur.last IS NULL AND cur.thread=r.active
                 JOIN segment s ON s.root=r.root AND s.seq<cur.seq
                 WHERE m.thread=?1 AND r.active=?1 AND (?2 IS NULL OR s.seq<=?2)
                 ORDER BY s.seq DESC LIMIT 1",
                    params![active, p.segment],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, u64>(1)?,
                            row.get::<_, u64>(2)?,
                            row.get::<_, i64>(3)?,
                            row.get::<_, String>(4)?,
                            row.get::<_, Option<String>>(5)?,
                            row.get::<_, u64>(6)?,
                            row.get::<_, u64>(7)?,
                            row.get::<_, bool>(8)?,
                        ))
                    },
                )
                .optional()
                .map_err(internal)
            })
            .await?;
        let Some((root, revision, first, seq, id, model, start, end, has_previous)) = entry else {
            return Ok(None);
        };
        if p.revision.is_some_and(|v| v != revision) {
            return Err(AgentError::new(ErrorCode::Busy, "Timeline changed"));
        }
        let mut page = Page {
            thread_id: id.clone(),
            segment: seq,
            before: None,
            rows: Vec::new(),
        };
        if !self.thread_deleted(&id) {
            if self.sessions.get(&id).is_none()
                && !id
                    .split_once(':')
                    .is_some_and(|(agent, _)| crate::history::is_codex(agent))
            {
                let summary = self.handoff_sample(&id, 0, false).await?.thread;
                let account = self.target_account(&summary.agent_id).flatten();
                let history = self
                    .ledger(move |db| scoped_history(db, &summary, account.as_deref()))
                    .await?;
                if let Some((mut rows, notes)) = history {
                    rows.retain(|s| {
                        s.ordinal >= start && s.ordinal < end.min(p.before.unwrap_or(u64::MAX))
                    });
                    rows.sort_by_key(|s| (s.ordinal, s.occurrence));
                    if rows.len() > 48 {
                        let cutoff = rows[rows.len() - 48].ordinal;
                        rows.retain(|s| s.ordinal >= cutoff);
                        page.before = Some(cutoff);
                    }
                    page.rows = rows
                        .into_iter()
                        .map(|s| Row {
                            role: s.kind,
                            text: s.text,
                        })
                        .collect();
                    for text in notes {
                        page.rows.push(Row {
                            role: "History note".into(),
                            text,
                        });
                    }
                }
            } else {
                page = self
                    .conversation_page(PageRequest {
                        thread_id: p.thread_id,
                        segment: seq,
                        before: p.before,
                    })
                    .await?;
                page.rows.retain(|r| r.role != "Handoff");
            }
        }
        let next = if page.before.is_some() {
            Some(seq)
        } else if has_previous {
            Some(seq - 1)
        } else {
            None
        };
        Ok(Some(TimelinePage {
            root,
            revision,
            first,
            model,
            next,
            page,
        }))
    }

    pub(crate) async fn conversation_page(
        self: &Arc<Self>,
        p: arco_proto::conversation::PageRequest,
    ) -> Result<Page> {
        self.check_thread_visible(&p.thread_id)?;
        let (id, first, last, prefixes) = self
            .ledger(move |db| {
                let (id, first, last) = db
                    .query_row(
                        "SELECT s.thread, s.first, s.last
                      FROM segment s JOIN member m ON m.root=s.root
                      WHERE m.thread=? AND s.seq=?",
                        params![p.thread_id, p.segment],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, u64>(1)?,
                                row.get::<_, Option<u64>>(2)?,
                            ))
                        },
                    )
                    .optional()
                    .map_err(internal)?
                    .ok_or_else(|| bad_request("Unknown conversation segment"))?;
                let prefixes = prior_prefixes(db, &id)?;
                Ok((id, first, last, prefixes))
            })
            .await?;
        let before = p.before.unwrap_or(u64::MAX).min(last.unwrap_or(u64::MAX));
        let mut page = self
            .thread_page(arco_proto::rpc::ThreadItemsParams {
                thread_id: id.clone(),
                before,
                limit: Some(48),
                snapshot_seq: None,
                defer_terminal_output: Some(true),
            })
            .await?;
        page.items
            .retain(|i| i.ordinal >= first && i.ordinal < before);
        let older = page
            .items
            .first()
            .map(|i| i.ordinal)
            .filter(|n| page.has_more && *n > first);
        let mut rows = Vec::new();
        for item in page.items {
            match item.kind {
                ItemKind::UserMessage { content } => {
                    for (index, block) in content.into_iter().enumerate() {
                        if let ContentBlock::Text { text } = block {
                            let mut body = text.as_str();
                            if index == 0 {
                                if let Some(n) = verified_prefix(
                                    &text,
                                    &prefixes,
                                    item.ordinal,
                                    &item.id,
                                    item.turn_id.as_deref(),
                                )? {
                                    rows.push(Row {
                                        role: "Handoff".into(),
                                        text: text[..n].chars().take(4096).collect(),
                                    });
                                    body = &text[n..];
                                }
                            }
                            if !body.is_empty() {
                                rows.push(Row {
                                    role: "User".into(),
                                    text: body.chars().take(4096).collect(),
                                });
                            }
                        }
                    }
                }
                ItemKind::AgentMessage { text, .. } => rows.push(Row {
                    role: "Assistant".into(),
                    text: text.chars().take(4096).collect(),
                }),
                _ => {}
            }
        }
        Ok(Page {
            thread_id: id,
            segment: p.segment,
            before: older,
            rows,
        })
    }

    pub(crate) async fn native_confirmation(
        self: &Arc<Self>,
        s: ThreadOpenResult,
        end: String,
    ) -> Result<()> {
        let Some(terminal) = s.items.iter().find(|i| i.id == end) else {
            return Ok(());
        };
        let proof = s
            .items
            .iter()
            .rev()
            .filter(|i| {
                i.ordinal < terminal.ordinal && i.turn_id.is_some() && i.turn_id == terminal.turn_id
            })
            .find_map(|i| match &i.kind {
                ItemKind::UserMessage { content } => digest(content)
                    .ok()
                    .map(|hash| (i.ordinal, hash, i.id.clone())),
                _ => None,
            });
        self.ledger(move |db| {
            let Some(item) = s
                .items
                .iter()
                .find(|i| i.id == end && matches!(i.kind, ItemKind::TurnEnd { .. }))
            else {
                return Ok(());
            };
            let key = item.turn_id.as_ref().unwrap_or(&item.id);
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            if let Some((ordinal,ref hash,_)) = proof {
                reconcile_proof(&tx, &s.thread.id, key, ordinal, hash).map_err(internal)?;
            }
            let seq = tx
                .query_row(
                    "SELECT seq FROM attribution WHERE thread=? AND turn=?",
                    params![s.thread.id, key],
                    |row| row.get::<_, i64>(0),
                )
                .optional()
                .map_err(internal)?;
            let fresh_end = seq.is_none().then_some(item.ordinal);
            let seq = match seq {
                Some(seq) => seq,
                None => {
                    let pending = tx
                        .query_row(
                            "SELECT a.seq FROM awaiting a JOIN operation o USING(seq) LEFT JOIN turn_binding b USING(seq)
                     WHERE a.thread=?1 AND o.phase IN ('possible','confirmed')
                     AND ((b.turn IS NULL AND a.first<=?2) OR b.turn=?3
                        OR b.turn=(SELECT prompt FROM turn_alias WHERE thread=?1 AND turn=?3))
                     ORDER BY b.turn IS NOT NULL DESC,a.first DESC,a.seq DESC LIMIT 1",
                 params![s.thread.id,item.ordinal,key],
                            |row| row.get::<_, i64>(0),
                        )
                        .optional()
                        .map_err(internal)?;
                    let Some(seq) = pending else { return Ok(()) };
                    let source = "unmeasured";
                    tx.execute(
                        "INSERT OR IGNORE INTO attribution(seq,thread,turn,source) VALUES(?,?,?,?)",
                        params![seq, s.thread.id, key, source],
                    )
                    .map_err(internal)?;
                    tx.execute("DELETE FROM awaiting WHERE seq=?", [seq])
                        .map_err(internal)?;
                    seq
                }
            };
            tx.execute(
                "UPDATE operation SET phase='confirmed', reserved=0
                    WHERE seq=? AND phase IN ('possible','confirmed')",
                [seq],
            )
            .map_err(internal)?;
            if let Some((ordinal,hash,id))=proof {
                tx.execute("UPDATE handoff_item SET ordinal=?2,item=?3,turn=?4 WHERE seq=?1 AND thread=?5
                    AND EXISTS(SELECT 1 FROM evidence WHERE seq=?1 AND body_hash=?6)",
                    params![seq,ordinal,id,key,s.thread.id,hash]).map_err(internal)?;
            }
            tx.execute(
                "DELETE FROM evidence WHERE seq=?
                    AND EXISTS(SELECT 1 FROM operation
                    WHERE seq=? AND phase IN ('confirmed', 'settled'))",
                params![seq, seq],
            )
            .map_err(internal)?;
            tx.execute(
                "INSERT OR IGNORE INTO delivered
                    SELECT o.target, o.source, p.anchor
                    FROM pending_anchor p JOIN operation o USING(seq)
                    WHERE p.seq=?",
                [seq],
            )
            .map_err(internal)?;
            tx.execute("DELETE FROM pending_anchor WHERE seq=?", [seq])
                .map_err(internal)?;
            observe_with_proof(&tx, &s, fresh_end).map_err(internal)?;
            tx.commit().map_err(internal)
        })
        .await
    }

    pub(crate) async fn invalidate_coverage(self: &Arc<Self>, thread: String) -> Result<()> {
        if !self.membership_ready(&thread).await {
            return Ok(());
        }
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            tx.execute(
                "INSERT INTO history_version SELECT root,1 FROM member WHERE thread=?
                ON CONFLICT(root) DO UPDATE SET value=value+1",
                [&thread],
            )
            .map_err(internal)?;
            tx.execute("DELETE FROM handoff_item WHERE thread=?", [&thread])
                .map_err(internal)?;
            tx.execute("DELETE FROM handoff_history WHERE thread=?", [&thread])
                .map_err(internal)?;
            tx.execute(
                "DELETE FROM pending_anchor WHERE seq IN (SELECT seq
                    FROM operation WHERE source=?1 OR target=?1)",
                [&thread],
            )
            .map_err(internal)?;
            tx.execute(
                "DELETE FROM delivered WHERE source=?1 OR destination=?1",
                [&thread],
            )
            .map_err(internal)?;
            tx.execute(
                "UPDATE route SET revision=revision+1
                    WHERE root=(SELECT root FROM member
                    WHERE thread=?)",
                [thread],
            )
            .map_err(internal)?;
            tx.commit().map_err(internal)
        })
        .await
    }

    pub(crate) async fn recovery_payload(
        self: &Arc<Self>,
        seq: i64,
        blocks: Vec<ContentBlock>,
    ) -> Result<serde_json::Value> {
        if seq == 0 || blocks.is_empty() {
            return Ok(serde_json::json!({"content":blocks}));
        }
        self.ledger(move|db|{
            let proof=db.query_row("SELECT handoff_bytes,handoff_hash FROM operation WHERE seq=? AND handoff_hash IS NOT NULL",
                [seq],|row|Ok((row.get::<_,usize>(0)?,row.get::<_,String>(1)?))).optional().map_err(internal)?;
            verified_recovery(blocks,proof)
        }).await
    }

    pub(crate) async fn recover_entry(
        self: &Arc<Self>,
        thread: String,
        seq: i64,
        discard: bool,
    ) -> Result<Vec<ContentBlock>> {
        self.check_thread_visible(&thread)?;
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            let body: Vec<u8> = if seq == 0 {
                tx.query_row(
                    "SELECT body FROM reservation WHERE thread=? AND reason='recovery'",
                    [&thread],
                    |row| row.get(0),
                )
                .map_err(internal)?
            } else {
                tx.query_row(
                    "SELECT body FROM custody JOIN operation USING(seq)
                      WHERE seq=?1 AND (source=?2 OR target=?2)
                      AND phase IN ('held', 'rejected','superseded')
                      AND (reason IN ('recovery','returned','rejected') OR seq IN
                (SELECT seq FROM hold_reason WHERE reason='recovery'))",
                    params![seq, thread],
                    |row| row.get(0),
                )
                .map_err(internal)?
            };
            let blocks = if discard {
                if seq == 0 {
                    tx.execute("DELETE FROM reservation WHERE thread=?", [thread])
                        .map_err(internal)?;
                } else {
                    tx.execute(
                        "UPDATE operation SET phase='cancelled', estimate=0, reserved=0
                      WHERE seq=? AND phase!='superseded'",
                        [seq],
                    )
                    .map_err(internal)?;
                    tx.execute("DELETE FROM awaiting WHERE seq=?", [seq])
                        .map_err(internal)?;
                    tx.execute("DELETE FROM custody WHERE seq=?", [seq])
                        .map_err(internal)?;
                }
                Vec::new()
            } else {
                serde_json::from_slice(&read_body(&tx, body)?).map_err(internal)?
            };
            tx.commit().map_err(internal)?;
            Ok(blocks)
        })
        .await
    }

    pub(crate) async fn conversation_usage(self: &Arc<Self>, thread: String) -> Result<Usage> {
        self.check_thread_visible(&thread)?;
        let owner = self.sessions.get(&thread);
        let reservation_active = owner
            .as_ref()
            .is_some_and(|t| t.reservation.load(std::sync::atomic::Ordering::Acquire) != 0);
        let stopped = owner.as_ref().is_some_and(|t| {
            t.queue_blocked() || t.reservation.load(std::sync::atomic::Ordering::Acquire) == 2
        });
        self.ledger_ready().await;
        let core = self.clone();
        let (managed_roots, visible_roots) = tokio::task::spawn_blocking(move || {
            let members = core.ledger_store.members.read().unwrap().clone();
            core.store.root_coverage(&core.overlay_json()?, &members)
        })
        .await
        .map_err(internal)??;
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Deferred)
                .map_err(internal)?;
            let r = route(&tx, &thread, "").map_err(internal)?;
            let mut usage = read_usage(&tx, r, &thread, stopped).map_err(internal)?;
            usage.managed = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM member WHERE thread=?)",
                    [&thread],
                    |row| row.get(0),
                )
                .map_err(internal)?;
            usage.reservation_active = reservation_active;
            usage.managed_roots = managed_roots;
            usage.visible_roots = visible_roots;
            tx.commit().map_err(internal)?;
            if usage.warn_now {
                latch_warnings(db, &usage.conversation_id).map_err(internal)?;
            }
            Ok(usage)
        })
        .await
    }

    pub(crate) async fn close_estimate(
        self: &Arc<Self>,
        thread: String,
        seq: i64,
        expected: u64,
    ) -> Result<()> {
        self.check_thread_visible(&thread)?;
        self.ledger(move|db|{
            let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(internal)?;
            let n=tx.execute("UPDATE operation SET estimate=0 WHERE seq=?1 AND root=(SELECT root FROM member WHERE thread=?2)
              AND phase IN ('possible','confirmed','superseded') AND reserved=0 AND estimate=?3 AND estimate>0
              AND NOT EXISTS(SELECT 1 FROM attribution WHERE seq=?1 AND cost IS NOT NULL)
              AND NOT EXISTS(SELECT 1 FROM awaiting WHERE seq=?1)",params![seq,thread,expected]).map_err(internal)?;
            if n!=1{return Err(busy());}
            tx.execute("UPDATE billing SET kind='estimateClosed' WHERE seq=?",[seq]).map_err(internal)?;
            tx.commit().map_err(internal)
        }).await
    }

    pub(crate) async fn set_model_policy(self: &Arc<Self>, p: ModelPolicy) -> Result<()> {
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            let changed = tx
                .execute(
                    "UPDATE model_budget SET limit_tokens=? WHERE agent=? AND model=?",
                    params![p.limit, p.agent, p.model],
                )
                .map_err(internal)?;
            if changed != 1 {
                return Err(bad_request("Unknown model budget"));
            }
            tx.execute(
                "INSERT INTO model_policy(agent,model,warn) VALUES(?,?,?)
                ON CONFLICT(agent,model) DO UPDATE SET warn=excluded.warn,warned=0",
                params![p.agent, p.model, p.warning],
            )
            .map_err(internal)?;
            if p.reset {
                tx.execute(
                    "UPDATE model_policy SET cut=(SELECT coalesce(max(seq),0) FROM operation),
                    baseline=max(0,(SELECT exposure FROM model_budget WHERE agent=?1 AND model=?2)
                    -(SELECT coalesce(sum(estimate+reserved),0) FROM operation
                    WHERE agent=?1 AND model=?2 AND reserved>0)) WHERE agent=?1 AND model=?2",
                    params![p.agent, p.model],
                )
                .map_err(internal)?;
            }
            tx.commit().map_err(internal)
        })
        .await
    }

    pub(crate) async fn set_policy(self: &Arc<Self>, p: Policy) -> Result<()> {
        if p.limit.unwrap_or(0) == 0
            && p.warning.unwrap_or(0) == 0
            && !self.membership_ready(&p.thread_id).await
        {
            return Ok(());
        }
        let (snapshot, owner) = self.open_with_output(&p.thread_id, Some(16), true).await?;
        let _gate = owner.route_gate.try_write().map_err(|_| busy())?;
        if !owner.queue_blocked() {
            ensure_idle(&snapshot)?;
        }
        let id = p.thread_id.clone();
        let account = self.target_account(&snapshot.thread.agent_id).flatten();
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            let r = route(&tx, &id, &snapshot.thread.agent_id).map_err(internal)?;
            if r.active != id {
                return Err(busy());
            }
            tx.execute(
                "INSERT OR IGNORE INTO route(root,active) VALUES(?1,?1)",
                [&r.root],
            )
            .map_err(internal)?;
            tx.execute(
                "INSERT OR IGNORE INTO member(thread,root,agent) VALUES(?,?,?)",
                params![id, r.root, snapshot.thread.agent_id],
            )
            .map_err(internal)?;
            if snapshot.thread.live {
                bind_source(&tx, &snapshot, account)?;
            }
            observe(&tx, &snapshot).map_err(internal)?;
            tx.execute(
                "UPDATE route SET limit_tokens=?, warn=?, revision=revision+1
                    WHERE root=?",
                params![p.limit, p.warning, r.root],
            )
            .map_err(internal)?;
            tx.execute("INSERT OR IGNORE INTO period(root) VALUES(?)", [&r.root])
                .map_err(internal)?;
            tx.execute("UPDATE period SET warned=0 WHERE root=?", [&r.root])
                .map_err(internal)?;
            if p.reset {
                tx.execute(
                    "INSERT OR REPLACE INTO cutoff(root,seq)
                    SELECT ?1,coalesce(max(seq),0) FROM operation WHERE root=?1",
                    [&r.root],
                )
                .map_err(internal)?;
                tx.execute(
                    "UPDATE period SET baseline=(SELECT coalesce(sum(estimate), 0)
                      FROM operation WHERE root=?1 AND reserved=0
                      AND phase NOT IN ('queued', 'held', 'dispatching', 'unknown'))
                      WHERE root=?1",
                    [&r.root],
                )
                .map_err(internal)?;
            }
            tx.commit().map_err(internal)
        })
        .await?;
        self.remember_member(p.thread_id).await
    }

    pub(crate) async fn receipt(
        self: &Arc<Self>,
        operation_id: String,
        thread: ThreadSummary,
    ) -> Receipt {
        let key = operation_id.clone();
        let info = self
            .ledger(move |db| {
                db.query_row(
                    "SELECT root, revision, phase,(SELECT group_concat(reason,',') FROM hold_reason h WHERE h.seq=o.seq) FROM operation o
                      JOIN route USING(root) WHERE receipt=?",
                    [key],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, u64>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_,Option<String>>(3)?.unwrap_or_default(),
                        ))
                    },
                )
                .map_err(internal)
            })
            .await;
        let (conversation_id, revision, phase, reasons) =
            info.unwrap_or_else(|_| (thread.id.clone(), 0, "unknown".into(), String::new()));
        let phase =
            serde_json::from_value(serde_json::Value::String(phase)).unwrap_or(Phase::Unknown);
        Receipt {
            thread,
            op: Op {
                operation_id,
                conversation_id,
                revision,
                phase,
                reasons: reasons
                    .split(',')
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .collect(),
            },
        }
    }
}

/// If a native start succeeded but its final transaction could not commit,
/// reconcile only the local receipt. Never repeat a provider call here.
fn verified_recovery(
    mut blocks: Vec<ContentBlock>,
    proof: Option<(usize, String)>,
) -> Result<serde_json::Value> {
    let Some((bytes, expected)) = proof else {
        return Ok(serde_json::json!({"content":blocks}));
    };
    let Some(ContentBlock::Text { text }) = blocks.first_mut() else {
        return Err(busy());
    };
    let prefix = text.get(..bytes).ok_or_else(busy)?;
    if digest(prefix)? != expected
        || !arco_proto::conversation::split_handoff(prefix).is_some_and(|(_, rest)| rest.is_empty())
    {
        return Err(busy());
    }
    let context = prefix.to_owned();
    text.drain(..bytes);
    if text.is_empty() {
        blocks.remove(0);
    }
    Ok(serde_json::json!({"content":blocks,"context":context}))
}

fn repair_dispatch(db: &Connection, id: &str, receipt: &str) -> Result<()> {
    let tx = db.unchecked_transaction().map_err(internal)?;
    let (seq, root, agent, phase, target): (i64, String, String, String, Option<String>) = tx
        .query_row(
            "SELECT seq,root,agent,phase,target FROM operation WHERE receipt=?",
            [receipt],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .map_err(internal)?;
    if target.as_deref().is_some_and(|target| target != id) {
        return Err(busy());
    }
    if matches!(phase.as_str(), "dispatching" | "unknown") {
        tx.execute(
            "INSERT OR IGNORE INTO member(thread,root,agent) VALUES(?,?,?)",
            params![id, root, agent],
        )
        .map_err(internal)?;
        if !tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM member WHERE thread=? AND root=? AND agent=?)",
                params![id, root, agent],
                |r| r.get::<_, bool>(0),
            )
            .map_err(internal)?
        {
            return Err(busy());
        }
        tx.execute(
            "UPDATE operation SET target=?,phase='unknown' WHERE seq=?",
            params![id, seq],
        )
        .map_err(internal)?;
        tx.execute("UPDATE evidence SET target=? WHERE seq=?", params![id, seq])
            .map_err(internal)?;
        tx.execute("UPDATE custody SET reason='unknown' WHERE seq=?", [seq])
            .map_err(internal)?;
    } else if target.as_deref() != Some(id) {
        return Err(busy());
    }
    tx.commit().map_err(internal)
}

fn repair_pending(home: &crate::home::Home, db: &Connection) {
    if home.read_state(|s| s.pending_bindings.is_empty()) {
        return;
    }
    for (id, receipt) in home.read_state(|s| s.pending_bindings.clone()) {
        if repair_dispatch(db, &id, &receipt).is_ok() {
            let _ = home.change_state(|s| {
                if s.pending_bindings.get(&id) == Some(&receipt) {
                    s.pending_bindings.remove(&id);
                }
            });
        }
    }
}

fn retry_record<T>(
    db: &mut Connection,
    mut record: impl FnMut(&mut Connection) -> Result<T>,
) -> Result<T> {
    match record(db) {
        Ok(value) => Ok(value),
        Err(_) => record(db),
    }
}

fn latch_dispatch_warning(db: &Connection, seq: i64) -> Result<bool> {
    let model_warned = db
        .execute(
            "UPDATE model_policy SET warned=1 WHERE warned=0 AND warn>0
                AND EXISTS(SELECT 1 FROM operation o JOIN model_budget b USING(agent,model)
                WHERE o.seq=? AND o.agent=model_policy.agent AND o.model=model_policy.model
                AND b.exposure-model_policy.baseline>=model_policy.warn)",
            [seq],
        )
        .map_err(internal)?
        == 1;
    db.execute(
        "INSERT INTO period(root,warned)
                    SELECT r.root, 1 FROM route r JOIN operation o
                    ON o.root=r.root LEFT JOIN period p
                    ON p.root=r.root WHERE o.seq=? AND r.warn>0
                    AND r.exposure-coalesce(p.baseline, 0)>=r.warn
                    ON CONFLICT(root) DO UPDATE SET warned=1
                    WHERE warned=0",
        [seq],
    )
    .map(|n| model_warned || n == 1)
    .map_err(internal)
}

fn latch_warnings(db: &Connection, root: &str) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE model_policy SET warned=1 WHERE warned=0 AND warn>0 AND EXISTS(
        SELECT 1 FROM model_budget b WHERE b.agent=model_policy.agent AND b.model=model_policy.model
        AND b.exposure-model_policy.baseline>=model_policy.warn)",
        [],
    )?;
    db.execute(
        "INSERT INTO period(root,warned) SELECT root,1 FROM route WHERE root=?1 AND warn>0
        AND exposure-coalesce((SELECT baseline FROM period WHERE root=?1),0)>=warn
        ON CONFLICT(root) DO UPDATE SET warned=1 WHERE warned=0",
        [root],
    )?;
    Ok(())
}

fn read_usage(db: &Connection, r: Route, thread: &str, stopped: bool) -> rusqlite::Result<Usage> {
    let mut q = db.prepare(
        "WITH recent AS MATERIALIZED (SELECT seq FROM operation WHERE root=? ORDER BY seq DESC LIMIT 512)
        SELECT m.thread,m.turn,m.model,m.input,m.cached,m.output,m.reasoning,a.source
        FROM recent JOIN attribution a USING(seq) JOIN meter m USING(thread,turn)
        ORDER BY a.seq DESC LIMIT 128",
    )?;
    let turns = q
        .query_map([&r.root], |row| {
            Ok(TurnUsage {
                thread_id: row.get(0)?,
                turn: row.get(1)?,
                model: row.get(2)?,
                source: row.get(7)?,
                amounts: Amounts {
                    input: row.get(3)?,
                    cached: row.get(4)?,
                    output: row.get(5)?,
                    reasoning: row.get(6)?,
                },
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut q = db.prepare(
        "SELECT seq, thread, first, last, model, created
            FROM segment WHERE root=? ORDER BY seq DESC LIMIT 64",
    )?;
    let segments = q
        .query_map([&r.root], |row| {
            Ok(Segment {
                seq: row.get(0)?,
                thread_id: row.get(1)?,
                first: row.get(2)?,
                last: row.get(3)?,
                model: row.get(4)?,
                created: row.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let unresolved = db
        .query_row(
            "SELECT seq, CASE WHEN target=?2 THEN source ELSE target END
                FROM operation WHERE seq IN (SELECT seq FROM operation WHERE root=?1 AND phase='unknown'
                UNION ALL SELECT seq FROM route_hold WHERE root=?1) AND (source=?2 OR target=?2)",
            params![r.root, thread],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()?;
    let (unknown, unknown_target) = unresolved
        .map(|(seq, target)| (Some(seq), target))
        .unwrap_or_default();
    let (estimated, reserved) = db
        .query_row(
            "SELECT estimated,reserved FROM provisional WHERE root=?",
            [&r.root],
            |row| Ok((row.get::<_, u64>(0)?, row.get::<_, u64>(1)?)),
        )
        .optional()?
        .unwrap_or_default();
    let mut q = db.prepare(
        "SELECT agent, model, input, cached, output, reasoning
            FROM model_total WHERE root=?",
    )?;
    let models: BTreeMap<String, Amounts> = q
        .query_map([&r.root], |row| {
            Ok((
                format!(
                    "{} / {}",
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?
                ),
                Amounts {
                    input: row.get(2)?,
                    cached: row.get(3)?,
                    output: row.get(4)?,
                    reasoning: row.get(5)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut measured = Amounts::default();
    for v in models.values() {
        for (sum, value) in [
            (&mut measured.input, v.input),
            (&mut measured.cached, v.cached),
            (&mut measured.output, v.output),
            (&mut measured.reasoning, v.reasoning),
        ] {
            if let Some(n) = value {
                *sum = Some(sum.unwrap_or_default().saturating_add(n));
            }
        }
    }
    let model_warn = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM model_policy p JOIN model_budget b USING(agent,model)
        WHERE p.warned=0 AND p.warn>0 AND b.exposure-p.baseline>=p.warn)",
        [],
        |r| r.get::<_, bool>(0),
    )?;
    let warn_now = r.warn.is_some_and(|n| n > 0 && r.spent >= n)
        && db.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM period WHERE root=? AND warned=1)",
            [&r.root],
            |r| r.get::<_, bool>(0),
        )?;
    let mut held = db.prepare(
        "SELECT seq FROM custody JOIN operation USING(seq)
            WHERE (source=?1 OR target=?1) AND phase IN ('held', 'rejected','superseded')
            AND (reason IN ('recovery','returned','rejected') OR seq IN
                (SELECT seq FROM hold_reason WHERE reason='recovery')) UNION ALL
            SELECT 0 FROM reservation WHERE thread=?1
            AND reason='recovery' ORDER BY seq LIMIT 32",
    )?;
    let recovery = held
        .query_map([thread], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    let mut stmt=db.prepare("SELECT b.agent,b.model,b.limit_tokens,p.warn,
        max(0,b.exposure-coalesce(p.baseline,0)) FROM model_budget b
        LEFT JOIN model_policy p USING(agent,model) WHERE b.exposure>0 OR b.limit_tokens>0 OR p.warn>0
        ORDER BY b.agent,b.model LIMIT 256")?;
    let policies = stmt
        .query_map([], |row| {
            Ok(ModelPolicy {
                agent: row.get(0)?,
                model: row.get(1)?,
                limit: row.get(2)?,
                warning: row.get(3)?,
                spent: row.get(4)?,
                reset: false,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let (gaps, input, output) = db.query_row(
        "SELECT count(*),sum(input),sum(output)
        FROM gaps JOIN member USING(thread) WHERE root=?",
        [&r.root],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let (partial, side_estimated, context_unknown) = db
        .query_row(
            "SELECT partial,side,unknown>0 FROM diagnostic WHERE root=?",
            [&r.root],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .unwrap_or_default();
    let carried=db.query_row("SELECT coalesce(sum(estimate+reserved),0) FROM operation WHERE root=?1 AND reserved>0 AND seq<=(SELECT seq FROM cutoff WHERE root=?1)",[&r.root],|r|r.get(0))?;
    let closable=db.query_row("SELECT seq,estimate FROM operation WHERE root=?1 AND phase IN ('possible','confirmed','superseded') AND reserved=0 AND estimate>0
        AND NOT EXISTS(SELECT 1 FROM attribution a WHERE a.seq=operation.seq AND a.cost IS NOT NULL)
        AND NOT EXISTS(SELECT 1 FROM awaiting a WHERE a.seq=operation.seq)
        ORDER BY seq DESC LIMIT 1",[&r.root],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    Ok(Usage {
        managed: false,
        managed_roots: 0,
        visible_roots: 0,
        policies,
        closable,
        gaps,
        unallocated: Amounts {
            input,
            output,
            ..Default::default()
        },
        partial,
        side_estimated,
        context_unknown,
        carried,
        recovery,
        reservation_active: false,
        conversation_id: r.root,
        active: r.active,
        exposure: r.spent,
        limit: r.limit,
        warning: r.warn,
        unknown,
        unknown_target,
        segments,
        turns,
        measured,
        models,
        estimated,
        reserved,
        stopped,
        warn_now: warn_now || model_warn,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use arco_proto::{Item, StopReason, TokenUsage};

    fn snapshot() -> ThreadOpenResult {
        ThreadOpenResult {
            thread: crate::sessions::new_summary("codex", "a", "first".into(), None),
            items: vec![],
            options: vec![],
            commands: vec![],
            queue: vec![],
            has_more: false,
            seq: 0,
            usage: Default::default(),
        }
    }

    fn user(n: u64, text: &str) -> Item {
        Item {
            id: n.to_string(),
            ordinal: n,
            ts: None,
            turn_id: Some(n.to_string()),
            kind: ItemKind::UserMessage {
                content: vec![ContentBlock::Text { text: text.into() }],
            },
        }
    }

    #[tokio::test]
    async fn confirmation_promotes_only_the_matching_anchors_and_rollback_invalidates_them() {
        let folder = tempfile::tempdir().unwrap();
        let home =
            crate::home::Home::open(folder.path().join(".arco"), folder.path().into()).unwrap();
        let registry =
            crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap();
        let core = Core::new(home, registry);
        core.ledger(|db| {
            db.execute_batch(
                "INSERT INTO route(root,active) VALUES('a','codex:a');
                INSERT INTO member VALUES('codex:a','a','codex');
                INSERT INTO operation(receipt, root, source, target, agent, model,
                    fingerprint, phase, created, estimate, reserved) VALUES('k', 'a', 'a',
                    'codex:a', 'codex', 'm', 'h', 'possible', 0, 1, 10);
                INSERT INTO awaiting VALUES(1,'codex:a',1);
                INSERT INTO pending_anchor VALUES(1,'approved');",
            )
            .map_err(internal)
        })
        .await
        .unwrap();
        core.remember_member("codex:a".into()).await.unwrap();
        let mut s = snapshot();
        s.items.push(Item {
            kind: ItemKind::TurnEnd {
                usage: None,
                stop_reason: StopReason::EndTurn,
                duration_ms: None,
            },
            ..user(1, "")
        });
        let count = |db: &mut Connection| {
            db.query_row("SELECT count(*) FROM delivered", [], |row| {
                row.get::<_, i64>(0)
            })
            .map_err(internal)
        };
        core.native_confirmation(s.clone(), "wrong".into())
            .await
            .unwrap();
        assert_eq!(core.ledger(count).await.unwrap(), 0);
        core.ledger(|db| {
            apply_reply(db, 1, Some(arco_agent_api::SubmissionReply::Received)).map_err(internal)
        })
        .await
        .unwrap();
        assert_eq!(core.ledger(count).await.unwrap(), 1);
        core.native_confirmation(s.clone(), "1".into())
            .await
            .unwrap();
        core.native_confirmation(s, "1".into()).await.unwrap();
        assert_eq!(core.ledger(count).await.unwrap(), 1);
        core.ledger(|db| {
            let view = read_usage(
                db,
                route(db, "codex:a", "codex").map_err(internal)?,
                "codex:a",
                false,
            )
            .map_err(internal)?;
            assert_eq!((view.reserved, view.estimated, view.partial), (0, 1, 1));
            Ok(())
        })
        .await
        .unwrap();
        core.invalidate_coverage("codex:a".into()).await.unwrap();
        assert_eq!(core.ledger(count).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn unbound_option_change_ignores_exhausted_managed_model() {
        let folder = tempfile::tempdir().unwrap();
        let home =
            crate::home::Home::open(folder.path().join(".arco"), folder.path().into()).unwrap();
        let registry =
            crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap();
        let core = Core::new(home, registry);
        core.ledger(|db| {
            db.execute_batch("INSERT INTO model_budget VALUES('codex','m',20,10);")
                .map_err(internal)
        })
        .await
        .unwrap();
        let mut s = snapshot();
        s.options.push(arco_proto::ConfigOption {
            id: "model".into(),
            name: "Model".into(),
            description: None,
            category: ConfigCategory::Model,
            current_value: "previous".into(),
            choices: Vec::new(),
        });
        let change = ThreadSetOptionParams {
            thread_id: s.thread.id.clone(),
            option_id: "model".into(),
            value: "m".into(),
        };
        core.admit_model_change(s.clone(), &change).await.unwrap();
        core.remember_member(s.thread.id.clone()).await.unwrap();
        assert_eq!(
            core.admit_model_change(s, &change).await.unwrap_err().code,
            ErrorCode::Busy
        );
    }

    #[test]
    fn reserve_margin_and_single_request_side_do_not_use_claude_turn_sum() {
        let mut s = snapshot();
        s.thread.agent_id = "claude".into();
        s.usage.last_turn = Some(TokenUsage {
            input: Some(1_200_000),
            ..Default::default()
        });
        assert_eq!(occupancy(&s), None);
        s.usage.last_turn.as_mut().unwrap().context_used = Some(60000);
        assert_eq!(occupancy(&s), Some(60000));
        assert_eq!(reserve_requests(60000, 100, 1).unwrap(), 60000 + 125 + 64);
        assert_eq!(reserve(60000, 100).unwrap(), 3 * (60000 + 125 + 64));
    }

    #[test]
    fn restart_retires_ordinal_matches_and_unallocated_is_idempotent() {
        let db = journal();
        operation(&db, "missed", "confirmed");
        db.execute_batch("INSERT INTO awaiting VALUES(1,'b',1)")
            .unwrap();
        reconcile_startup(&db).unwrap();
        let mut s = snapshot();
        s.thread.id = "b".into();
        s.thread.agent_id = "B".into();
        s.items.push(Item {
            kind: ItemKind::TurnEnd {
                usage: Some(TokenUsage {
                    input: Some(7),
                    output: Some(3),
                    ..Default::default()
                }),
                stop_reason: StopReason::EndTurn,
                duration_ms: None,
            },
            ..user(1, "")
        });
        for _ in 0..2 {
            observe(&db, &s).unwrap();
        }
        let view = read_usage(&db, route(&db, "b", "B").unwrap(), "b", false).unwrap();
        assert_eq!(
            (view.gaps, view.unallocated.input, view.unallocated.output),
            (1, Some(7), Some(3))
        );
        assert_eq!((view.reserved, view.estimated, view.exposure), (0, 20, 20));
        assert!(view.models.is_empty());
    }

    #[test]
    fn confirmed_zero_delta_and_period_corrections_leave_new_budget_intact() {
        let db = journal();
        let mut s = snapshot();
        s.thread.id = "b".into();
        s.usage.total = Some(TokenUsage {
            input: Some(15),
            output: Some(2),
            ..Default::default()
        });
        observe(&db, &s).unwrap();
        let seq = operation(&db, "zero", "possible");
        apply_reply(&db, seq, Some(arco_agent_api::SubmissionReply::Received)).unwrap();
        db.execute_batch(
            "INSERT INTO awaiting VALUES(1,'b',1);
            INSERT INTO period(root) VALUES('a');INSERT INTO cutoff VALUES('a',1);
            INSERT INTO model_policy(agent,model,cut) VALUES('B','zero',1);",
        )
        .unwrap();
        s.items.push(Item {
            kind: ItemKind::TurnEnd {
                usage: None,
                stop_reason: StopReason::EndTurn,
                duration_ms: None,
            },
            ..user(1, "")
        });
        observe(&db, &s).unwrap();
        let view = read_usage(&db, route(&db, "b", "B").unwrap(), "b", false).unwrap();
        assert_eq!((view.reserved, view.estimated, view.exposure), (0, 0, 0));
        assert_eq!(view.measured.input, Some(0));
        s.usage.total.as_mut().unwrap().input = Some(47);
        observe(&db, &s).unwrap();
        let view = read_usage(&db, route(&db, "b", "B").unwrap(), "b", false).unwrap();
        assert_eq!(view.measured.input, Some(32));
        assert_eq!(view.exposure, 0);
        assert_eq!(view.policies[0].spent, 0);
    }

    #[test]
    fn child_usage_replaces_main_loop_and_charges_each_concrete_model_once() {
        let db = journal();
        let mut s = snapshot();
        s.thread.id = "b".into();
        s.thread.agent_id = "claude".into();
        operation(&db, "main", "confirmed");
        db.execute_batch("INSERT INTO awaiting VALUES(1,'b',1)")
            .unwrap();
        s.items.push(Item {
            kind: ItemKind::TurnEnd {
                usage: Some(TokenUsage {
                    input: Some(10),
                    output: Some(2),
                    ..Default::default()
                }),
                stop_reason: StopReason::EndTurn,
                duration_ms: None,
            },
            ..user(1, "")
        });
        observe(&db, &s).unwrap();
        let read = || read_usage(&db, route(&db, "b", "B").unwrap(), "b", false).unwrap();
        assert_eq!(read().partial, 1);
        db.execute_batch("INSERT INTO provider_delta VALUES('b','1','main',10,2,2,NULL),('b','1','child',30,10,5,NULL);
            INSERT INTO model_policy(agent,model,warn) VALUES('B','child',34);").unwrap();
        observe(&db, &s).unwrap();
        observe(&db, &s).unwrap();
        let v = read();
        assert_eq!((v.exposure, v.partial, v.reserved), (47, 0, 0));
        assert_eq!(v.models["B / main"].input, Some(10));
        assert_eq!(v.models["B / child"].output, Some(5));
        assert_eq!((v.policies[0].spent, v.policies[1].spent), (35, 12));
        assert!(v.warn_now);
        latch_warnings(&db, &v.conversation_id).unwrap();
        assert!(!read().warn_now);
        check_model(&db, "B", "child", Some(40), 5).unwrap();
        assert!(check_model(&db, "B", "child", None, 6).is_err());
        assert!(check_model(&db, "B", "opus", None, 1).is_err());
        assert!(check_model(&db, "B", "unknown", None, 1).is_err());
    }

    #[test]
    fn excerpt_boundaries_are_valid_for_every_byte_and_overshoot() {
        let value = "中🙂期 é";
        for at in 0..value.len() + 5 {
            let lower = value.floor_char_boundary(at);
            let upper = value.ceil_char_boundary(at);
            assert!(value.is_char_boundary(lower) && value.is_char_boundary(upper));
            assert!(lower <= at && upper >= at.min(value.len()));
            assert!(upper - lower <= 4);
        }
    }

    #[test]
    fn long_task_keeps_early_goal_late_correction_failure_and_recent_conclusion() {
        use arco_proto::{ToolCall, ToolContent, ToolKind, ToolLocation, ToolStatus};
        let mut s = snapshot();
        s.thread.cwd = Some("/fixture".into());
        let mut items = vec![user(1, "Original goal: migrate without losing threads")];
        for i in 2..700 {
            items.push(Item {
                kind: ItemKind::AgentMessage {
                    text: "working".repeat(10),
                    streaming: false,
                },
                ..user(i, "")
            });
        }
        let output = format!(
            "{}\nassertion failed at line 30\npassword=masked-token\n",
            "x".repeat(20 * 1024)
        );
        items.push(Item {
            kind: ItemKind::ToolCall(ToolCall {
                call_id: "fail".into(),
                kind: ToolKind::Execute,
                name: None,
                title: "test".into(),
                status: ToolStatus::Failed,
                input: None,
                output: None,
                locations: vec![ToolLocation {
                    path: "/fixture/src/a/lib.rs".into(),
                    line: Some(30),
                }],
                child_thread_ids: vec![],
                content: vec![ToolContent::Terminal {
                    command: Some("cargo test".into()),
                    cwd: None,
                    output,
                    output_deferred: None,
                    exit_code: Some(101),
                }],
            }),
            ..user(700, "")
        });
        items.push(Item {
            kind: ItemKind::AgentMessage {
                text: "last diagnosis".into(),
                streaming: false,
            },
            ..user(701, "")
        });
        items.push(user(702, "Use vm2 only for supplementary tests"));
        items.push(user(703, &format!("START {} END", "跨工具".repeat(21000))));
        let (projected, more) = crate::sessions::project_handoff(&items, 192, true);
        assert!(more && projected.len() <= 196);
        s.items = projected;
        s.has_more = more;
        assert_eq!(automatic_allowance(&s, 0), 196000);
        let (history, mut omissions) = extract(&s, 1024 * 1024, &Default::default()).unwrap();
        let chosen = select_history(history, 32000, &mut omissions);
        let rendered = chosen.iter().map(render_section).collect::<String>();
        for goal in [
            "Original goal",
            "Use vm2",
            "last diagnosis",
            "START ",
            " END",
            "assertion failed",
            "src/a/lib.rs",
            "exit 101",
        ] {
            assert!(rendered.contains(goal), "missing {goal}");
        }
        assert!(!rendered.contains("masked-token"));
        assert!(omissions.iter().any(|v| v == "Failure output truncated"));
        assert!(estimate(&rendered) <= 32000);
        assert_eq!(automatic_allowance(&snapshot(), 0), 32000);
    }

    #[test]
    fn complex_allowance_exceeds_old_transport_limit_but_never_overfills() {
        let mut s = snapshot();
        s.items = (1..110)
            .map(|n| user(n, &format!("task {n} {}", "x".repeat(7500))))
            .collect();
        let (history, mut gaps) = extract(&s, 1024 * 1024, &Default::default()).unwrap();
        let chosen = select_history(history.clone(), automatic_allowance(&s, 0), &mut gaps);
        let packet = format!(
            "{}{}\n",
            arco_proto::conversation::HANDOFF_HEADER,
            chosen.iter().map(render_section).collect::<String>()
        );
        assert!(estimate(&packet) > 160000 && estimate(&packet) <= 196000);
        assert!(arco_proto::conversation::split_handoff(&packet).is_some());
        let smaller = select_history(history, 520, &mut gaps);
        assert!(estimate(&smaller.iter().map(render_section).collect::<String>()) <= 520);
        assert!(gaps.iter().any(|v| v == "Token allowance"));
    }

    #[test]
    fn matched_native_turn_does_not_take_the_newest_position() {
        let db = journal();
        let old = operation(&db, "old", "confirmed");
        let new = operation(&db, "new", "confirmed");
        db.execute_batch(
            "INSERT INTO awaiting VALUES(1,'b',1),(2,'b',2);
            INSERT INTO turn_binding VALUES(1,'first'),(2,'second');
            INSERT INTO turn_alias VALUES('b','native-first','first')",
        )
        .unwrap();
        let mut s = snapshot();
        s.thread.agent_id = "B".into();
        s.thread.id = "b".into();
        s.items.push(Item {
            turn_id: Some("native-first".into()),
            kind: ItemKind::TurnEnd {
                stop_reason: StopReason::EndTurn,
                usage: Some(TokenUsage {
                    input: Some(3),
                    output: Some(4),
                    ..Default::default()
                }),
                duration_ms: None,
            },
            ..user(5, "")
        });
        observe(&db, &s).unwrap();
        let billed = |seq| {
            db.query_row(
                "SELECT estimate+reserved FROM operation WHERE seq=?",
                [seq],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
        };
        assert_eq!((billed(old), billed(new)), (7, 120));
        db.execute_batch("PRAGMA query_only=ON").unwrap();
        let view = read_usage(&db, route(&db, "b", "B").unwrap(), "b", false).unwrap();
        assert_eq!(view.exposure, 127);
    }

    #[test]
    fn staged_bodies_are_checked_deduplicated_and_only_reaped_after_last_owner() {
        let dir = tempfile::tempdir().unwrap();
        let db = Ledger::connect(&dir.path().join("conversations.sqlite3"), true).unwrap();
        let payload = vec![b'a'; 65536];
        for seq in 1..=2 {
            let marker = stage_body(&db, format!("o:{seq}"), "root", payload.clone()).unwrap();
            assert!(marker.len() < 100);
            assert_eq!(read_body(&db, marker.clone()).unwrap(), payload);
            db.execute(
                "INSERT INTO custody VALUES(?,'owner',?,'pending')",
                params![seq, marker],
            )
            .unwrap();
        }
        let files = || {
            std::fs::read_dir(custody_dir(&db).unwrap())
                .unwrap()
                .count()
        };
        assert_eq!(files(), 1);
        db.execute_batch("DELETE FROM custody WHERE seq=1").unwrap();
        reap_blobs(&db, false).unwrap();
        assert_eq!(files(), 1);
        db.execute_batch("DELETE FROM custody WHERE seq=2").unwrap();
        reap_blobs(&db, false).unwrap();
        assert_eq!(files(), 0);
        db.execute(
            "INSERT INTO staged VALUES('other','root',?,NULL)",
            [BODY_LIMIT],
        )
        .unwrap();
        assert!(stage_body(&db, "x".into(), "root", vec![1]).is_err());
        db.execute(
            "INSERT INTO staged VALUES('global','other',?,NULL)",
            [STORE_LIMIT - BODY_LIMIT],
        )
        .unwrap();
        assert!(stage_body(&db, "y".into(), "new", vec![1]).is_err());
        assert!(read_body(&db, b"blob:../secret".to_vec()).is_err());
    }

    #[tokio::test]
    async fn provisional_closure_is_compare_and_set_and_late_meter_replaces_it() {
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
        let registry =
            crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap();
        let core = Core::new(home, registry);
        core.ledger(|db|{
            db.execute_batch("INSERT INTO route(root,active) VALUES('a','b');INSERT INTO member VALUES('b','a','B')").unwrap();
            operation(db,"main","confirmed");
            db.execute_batch("UPDATE operation SET reserved=0; INSERT INTO attribution VALUES(1,'b','1',NULL,'unmeasured');").unwrap();
            Ok(())
        }).await.unwrap();
        assert!(core.close_estimate("b".into(), 1, 19).await.is_err());
        core.close_estimate("b".into(), 1, 20).await.unwrap();
        assert!(core.close_estimate("b".into(), 1, 20).await.is_err());
        core.ledger(|db| {
            assert_eq!(route(db, "b", "B").unwrap().spent, 0);
            let mut s = snapshot();
            s.thread.agent_id = "B".into();
            s.thread.id = "b".into();
            s.items.push(Item {
                kind: ItemKind::TurnEnd {
                    stop_reason: StopReason::EndTurn,
                    usage: Some(TokenUsage {
                        input: Some(30),
                        output: Some(2),
                        ..Default::default()
                    }),
                    duration_ms: None,
                },
                ..user(1, "")
            });
            observe(db, &s).unwrap();
            assert_eq!(route(db, "b", "B").unwrap().spent, 32);
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn retry_requires_a_resolved_attempt_and_only_restores_a_draft() {
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
        let registry =
            crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap();
        let core = Core::new(home, registry);
        core.sessions
            .insert_test_status(&core, "a", ThreadStatus::Idle);
        core.ledger(|db|{
            db.execute_batch("INSERT INTO route(root,active) VALUES('a','codex:a');
             INSERT INTO member VALUES('codex:a','a','codex');
             INSERT INTO operation(receipt,root,source,target,agent,model,fingerprint,phase,created,estimate,reserved)
             VALUES('lost','a','codex:a','codex:a','codex','m','f','unknown',0,14,1024);").unwrap();
            let body=body_bytes(&[ContentBlock::Text{text:"  identical  ".to_owned()}]).unwrap();
            db.execute("INSERT INTO custody VALUES(1,'local',?,'unknown')",[body]).unwrap();
            Ok(())
        }).await.unwrap();
        let content = core
            .acknowledge_unknown("codex:a".into(), 1, "codex:a".into(), true)
            .await
            .unwrap();
        assert_eq!(
            content,
            vec![ContentBlock::Text {
                text: "  identical  ".into()
            }]
        );
        assert!(core
            .acknowledge_unknown("codex:a".into(), 1, "codex:a".into(), true)
            .await
            .is_err());
        core.ledger(|db| {
            assert_eq!(route(db, "codex:a", "codex").unwrap().spent, 14);
            assert_eq!(
                db.query_row("SELECT count(*) FROM operation", [], |r| r.get::<_, u64>(0))
                    .unwrap(),
                1
            );
            Ok(())
        })
        .await
        .unwrap();
    }

    #[test]
    #[ignore = "Small synthetic observation. No agent runtime or provider charges."]
    fn adaptive_window_observation() {
        for n in [16, 700, 10000] {
            let history = (1..=n)
                .map(|i| user(i, &format!("任务 {i} {}", "检查项目状态 abc ".repeat(18))))
                .collect::<Vec<_>>();
            let mut samples = Vec::new();
            let mut tokens = 0;
            for _ in 0..25 {
                let start = std::time::Instant::now();
                let mut sample = snapshot();
                (sample.items, sample.has_more) =
                    crate::sessions::project_handoff(&history, 192, true);
                let (items, mut omissions) =
                    extract(&sample, 1024 * 1024, &Default::default()).unwrap();
                let output = select_history(items, automatic_allowance(&sample, 0), &mut omissions);
                tokens = estimate(&output.iter().map(render_section).collect::<String>());
                samples.push(start.elapsed().as_micros());
            }
            samples.sort_unstable();
            eprintln!(
                "rows={n} tokens={tokens} local_extract_p50_us={} p95_us={}",
                samples[12], samples[23]
            );
        }
    }

    #[test]
    fn selection_priority_never_reverses_a_user_correction() {
        let mut s = snapshot();
        s.items = vec![
            user(1, "Use PostgreSQL"),
            user(2, "Actually switch to SQLite"),
            user(3, "Add tests"),
        ];
        let (mut rows, _) = extract(&s, 4000, &Default::default()).unwrap();
        assert_eq!(rows[0].text, "Add tests");
        let mut old = rows[0].clone();
        old.text = "Earlier member".into();
        old.member_rank = 1;
        old.ordinal = 500;
        rows.push(old);
        let picked = select_history(rows, 4000, &mut Vec::new());
        assert_eq!(
            picked.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(),
            [
                "Earlier member",
                "Use PostgreSQL",
                "Actually switch to SQLite",
                "Add tests"
            ]
        );
        let body = format!(
            "{}{}\n",
            arco_proto::conversation::HANDOFF_HEADER,
            picked.iter().map(render_section).collect::<String>()
        );
        let (rows, "") = arco_proto::conversation::split_handoff(&body).unwrap() else {
            panic!("lost envelope")
        };
        assert!(rows.find("PostgreSQL").unwrap() < rows.find("SQLite").unwrap());
        assert!(rows.find("SQLite").unwrap() < rows.find("Add tests").unwrap());
        let legacy = body.replace(
            arco_proto::conversation::HANDOFF_HEADER,
            "Arco handoff · quoted history\n",
        );
        assert!(arco_proto::conversation::split_handoff(&legacy).is_some());
    }

    #[test]
    fn handoff_limits_unknown_and_resumed_destinations_without_touching_the_body() {
        assert_eq!(handoff_capacity(196000, None, None, 1024), (32000, None, 0));
        assert_eq!(handoff_capacity(8000, None, None, 1024).0, 8000);
        let (max, room, work) = handoff_capacity(196000, Some(200000), Some(30000), 10000);
        assert_eq!((room, work), (Some(170000), 50000));
        assert!(max > 85000 && max < 86000);
        assert!((max + 10000) * 5 / 4 + work + 64 <= room.unwrap());
        assert_eq!(
            handoff_capacity(196000, Some(1000000), Some(1024), 3000).0,
            196000
        );
        assert_eq!(
            handoff_capacity(196000, Some(200000), Some(196000), 15000).0,
            0
        );
        assert_eq!(
            handoff_capacity(196000, Some(32768), Some(1200), 600).2,
            16000
        );
        assert_eq!(
            handoff_capacity(196000, Some(4096), Some(9000), u64::MAX).0,
            0
        );
        let mut dest = snapshot();
        dest.thread.model = Some("previous".into());
        dest.usage.last_turn = Some(TokenUsage {
            context_window: Some(1000000),
            context_used: Some(9000),
            ..Default::default()
        });
        assert_eq!(target_capacity(&dest, "different"), (None, None));
        assert_eq!(
            target_capacity(&dest, "previous"),
            (Some(1000000), Some(9000))
        );
    }

    #[test]
    fn warning_threshold_matches_admission_and_latches_once_for_a_takeover() {
        for cost in [0, 100, 10000] {
            let amount = reserve(300, 100 + cost).unwrap() + 1024;
            let at = warning_threshold(Some(amount), 300, 100).unwrap();
            assert_eq!(cost, at);
        }
        let db = journal();
        let seq = operation(&db, "threshold", "possible");
        db.execute_batch(
            "UPDATE route SET warn=120 WHERE root='a';
            INSERT INTO model_policy(agent,model,warn) VALUES('B','threshold',120)",
        )
        .unwrap();
        assert!(latch_dispatch_warning(&db, seq).unwrap());
        assert!(!latch_dispatch_warning(&db, seq).unwrap());
        assert_eq!(
            db.query_row("SELECT warned FROM model_policy", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn coverage_counts_only_visible_catalog_roots_and_distinguishes_unmanaged_starts() {
        let store = crate::storage::Index::temporary();
        for name in ["existing", "new", "archived", "deleted"] {
            let mut thread = crate::sessions::new_summary("codex", name, name.into(), None);
            thread.archived = name == "archived";
            store
                .index(&thread, None, &Default::default(), name)
                .unwrap();
        }
        let managed = std::collections::HashSet::from([
            "codex:existing".into(),
            "codex:archived".into(),
            "codex:deleted".into(),
        ]);
        let state = r#"{"codex:deleted":{"deleted":true}}"#;
        assert_eq!(store.root_coverage(state, &managed).unwrap(), (1, 2));
        assert_eq!(
            store.root_coverage(state, &Default::default()).unwrap(),
            (0, 2)
        );
    }

    #[test]
    fn approved_shortened_quotes_do_not_reappear_when_the_budget_changes() {
        let mut s = snapshot();
        s.items = vec![user(1, &"keep this exact sentence ".repeat(320))];
        let (all, _) = extract(&s, 32000, &Default::default()).unwrap();
        let short = select_history(all, 1000, &mut Vec::new());
        assert_eq!(short.len(), 1);
        assert!(short[0].text.contains("excerpt"));
        let approved = render_section(&short[0]);
        let covered = approved_anchors(&s, &short, &approved)
            .unwrap()
            .into_iter()
            .collect();
        assert!(extract(&s, 32000, &covered).unwrap().0.is_empty());
        assert!(
            approved_anchors(&s, &short, &approved.replace("keep", "edit"))
                .unwrap()
                .is_empty()
        );
        s.items[0] = user(1, "different content");
        assert_eq!(extract(&s, 32000, &covered).unwrap().0.len(), 1);
    }

    #[test]
    fn redact_entire_pem_before_both_tail_boundaries() {
        let fragment = "test-secret-fragment";
        let key = format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\nassertion at line 7\n",
            format!("{fragment}\n").repeat(600)
        );
        let tail = safe_log_tail(&key, 4096);
        assert!(!tail.contains(fragment));
        assert!(!excerpt(&key).contains(fragment));
        assert!(excerpt(&tail).contains("assertion at line 7"));
        assert!(!excerpt(&key[80..]).contains(fragment));
        assert!(!safe_log_tail(
            &format!("-----BEGIN EC PRIVATE KEY-----\n{}", fragment.repeat(500)),
            4096
        )
        .contains(fragment));
        assert_eq!(excerpt(&"x".repeat(300000)), "[large log omitted]");
    }

    #[test]
    fn incremental_vacuum_drains_the_batch_and_preserves_legacy_stores() {
        for incremental in [false, true] {
            let db = Connection::open_in_memory().unwrap();
            if incremental {
                db.execute_batch("PRAGMA auto_vacuum=INCREMENTAL").unwrap();
            }
            db.execute_batch(
                "CREATE TABLE scratch(payload BLOB);
                INSERT INTO scratch VALUES(zeroblob(2097152)); DROP TABLE scratch;",
            )
            .unwrap();
            let free = || {
                db.query_row("PRAGMA freelist_count", [], |row| row.get::<_, i64>(0))
                    .unwrap()
            };
            let before = free();
            assert!(before > 128);
            reclaim_pages(&db).unwrap();
            assert_eq!(before - free(), if incremental { 128 } else { 0 });
        }
    }

    #[tokio::test]
    async fn interrupted_open_releases_waiters_and_shutdown_skips_unready_store() {
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
        let core = Core::new(
            home,
            crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
        );
        let store = &core.ledger_store;
        store.ready.send_replace(false);
        store.indexed.send_replace(false);
        tokio::time::timeout(std::time::Duration::from_millis(200), core.finish_ledger())
            .await
            .unwrap();
        assert!(!*store.ready.borrow());
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _opening = LedgerOpening(store);
            panic!("interrupted open");
        }));
        assert!(failed.is_err());
        assert!(*store.indexed.borrow() && *store.ready.borrow());
        assert!(store.damaged.load(std::sync::atomic::Ordering::Acquire));
    }

    #[tokio::test]
    async fn unbound_dispatch_does_not_wait_for_integrity_or_ledger_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
        let core = Core::new(
            home,
            crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
        );
        core.ledger_store
            .members
            .write()
            .unwrap()
            .insert("managed".into());
        core.ledger_store.ready.send_replace(false);
        let result = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            core.membership_ready("legacy"),
        )
        .await
        .unwrap();
        assert!(!result);
        tokio::time::timeout(
            std::time::Duration::from_millis(200),
            core.invalidate_coverage("legacy".into()),
        )
        .await
        .unwrap()
        .unwrap();
        let waiting = core.membership_ready("managed");
        tokio::pin!(waiting);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), &mut waiting)
                .await
                .is_err()
        );
        core.ledger_store.ready.send_replace(true);
        assert!(waiting.await);
    }

    #[test]
    fn retrying_a_ledger_record_is_local_and_repair_never_replays_the_provider() {
        let mut db = journal();
        let mut writes = 0;
        retry_record(&mut db, |db| {
            writes += 1;
            let tx = db.unchecked_transaction().map_err(internal)?;
            operation(&tx, "native", "dispatching");
            if writes == 1 {
                return Err(internal("simulated write failure"));
            }
            tx.commit().map_err(internal)
        })
        .unwrap();
        assert_eq!(writes, 2);
        assert_eq!(
            db.query_row("SELECT count(*) FROM operation", [], |r| r
                .get::<_, usize>(0))
                .unwrap(),
            1
        );
        db.execute_batch("DELETE FROM member WHERE thread='b';UPDATE operation SET target=NULL;")
            .unwrap();
        assert!(check_pending_delivery(&db, "a")
            .unwrap_err()
            .message
            .contains("progress"));
        for _ in 0..2 {
            repair_dispatch(&db, "b", "native").unwrap();
        }
        assert_eq!(route(&db, "b", "B").unwrap().active, "a");
        assert_eq!(
            read_usage(&db, route(&db, "a", "A").unwrap(), "a", false)
                .unwrap()
                .unknown_target
                .as_deref(),
            Some("b")
        );
        assert!(check_pending_delivery(&db, "a")
            .unwrap_err()
            .message
            .contains("Usage"));
        assert!(repair_dispatch(&db, "unrelated", "native").is_err());
    }

    #[tokio::test]
    async fn repaired_dispatch_consumes_buffered_acp_ack_and_rejection() {
        use arco_agent_api::SubmissionReply::{Received, Rejected};
        for (reply, expected) in [(Received, "confirmed"), (Rejected, "rejected")] {
            let dir = tempfile::tempdir().unwrap();
            let home =
                crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
            let core = Core::new(
                home,
                crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new())
                    .unwrap(),
            );
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            tx.send(reply).unwrap();
            core.ledger(|db|{
                db.execute_batch("INSERT INTO route(root,active) VALUES('a','a'); INSERT INTO member VALUES('a','a','A');").unwrap();
                operation(db, "buffered", "dispatching");
                db.execute("UPDATE operation SET target=NULL",[]).unwrap();
                repair_dispatch(db, "b", "buffered")
            }).await.unwrap();
            core.track_submission(rx, None, Some("buffered".into()));
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                loop {
                    let phase = core
                        .ledger(|db| {
                            db.query_row(
                                "SELECT phase FROM operation WHERE receipt='buffered'",
                                [],
                                |r| r.get::<_, String>(0),
                            )
                            .map_err(internal)
                        })
                        .await
                        .unwrap();
                    if phase != "unknown" {
                        assert_eq!(phase, expected);
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn candidate_is_private_across_restart_and_released_by_proof() {
        let dir = tempfile::tempdir().unwrap();
        let create = || {
            let home =
                crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
            Core::new(
                home,
                crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new())
                    .unwrap(),
            )
        };
        let core = create();
        core.home
            .change_state(|s| {
                s.provisional.insert("test".into(), ("B".into(), None));
            })
            .unwrap();
        assert!(core.private_candidate("B:native"));
        assert!(!core.private_candidate("BB:native"));
        let seq = core
            .ledger(|db| {
                db.execute_batch(
                    "INSERT INTO route(root,active) VALUES('a','a');
            INSERT INTO member VALUES('a','a','A'),('B:native','a','B');",
                )
                .unwrap();
                let seq = operation(db, "test", "possible");
                db.execute("UPDATE operation SET target='B:native' WHERE seq=?", [seq])
                    .unwrap();
                Ok(seq)
            })
            .await
            .unwrap();
        assert!(core.private_candidate("B:native"));
        assert!(!core.private_candidate("B:other"));
        core.finish_ledger().await;
        drop(core);
        let core = create();
        core.ledger_ready().await;
        assert!(core.private_candidate("B:native"));
        let mut events = core.events.subscribe();
        core.ledger(move |db| {
            apply_reply(db, seq, Some(arco_agent_api::SubmissionReply::Received)).map_err(internal)
        })
        .await
        .unwrap();
        assert!(!core.private_candidate("B:native"));
        while let Ok(event) = events.try_recv() {
            assert!(!matches!(
                event.as_ref(),
                arco_proto::rpc::ServerEvent::AppResync {}
            ));
        }
    }

    #[test]
    fn cold_non_codex_rows_survive_reopen_without_promoting_or_leaking_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ledger.db");
        let mut sample = snapshot();
        sample.thread.agent_id = "claude".into();
        sample.thread.id = "claude:old".into();
        sample.thread.cwd = Some("project".into());
        sample.items = vec![user(1, "Use SQLite"), user(3, "test again")];
        let db = Ledger::connect(&path, true).unwrap();
        db.execute_batch(
            "INSERT INTO route(root,active) VALUES('a','a');
            INSERT INTO member VALUES('claude:old','a','claude');",
        )
        .unwrap();
        capture_history(&db, &sample).unwrap();
        drop(db);
        let db = Ledger::connect(&path, false).unwrap();
        let (rows, _) = retained_history(&db, &sample.thread).unwrap().unwrap();
        let scoped = prepare_history(&sample, Some("first profile"))
            .unwrap()
            .unwrap();
        save_history(&db, &sample.thread.id, &scoped).unwrap();
        assert!(scoped_history(&db, &sample.thread, Some("first profile"))
            .unwrap()
            .is_some());
        assert!(scoped_history(&db, &sample.thread, Some("second profile"))
            .unwrap()
            .is_none());
        assert!(scoped_history(&db, &sample.thread, None).unwrap().is_none());
        capture_history(&db, &sample).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].text, "test again");
        assert_eq!(rows[1].ordinal, 1);
        assert_eq!(rows[1].kind, "User");
        sample.thread.cwd = Some("another worktree".into());
        assert!(retained_history(&db, &sample.thread).unwrap().is_none());
        db.execute("DELETE FROM member WHERE thread='claude:old'", [])
            .unwrap();
        sample.thread.cwd = Some("project".into());
        assert!(retained_history(&db, &sample.thread).unwrap().is_none());
    }

    #[tokio::test]
    async fn takeover_failed_settle_recovers_without_replaying_or_resetting_inflight() {
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
        let core = Core::new(
            home,
            crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
        );
        let gate = core.ledger_store.lifecycle.read().await;
        assert_eq!(
            core.recover_ledger("invalid".into())
                .await
                .unwrap_err()
                .code,
            ErrorCode::Busy
        );
        drop(gate);
        let seq=core.ledger(|db|{
            db.execute_batch("INSERT INTO route(root,active) VALUES('a','a');
            INSERT INTO member VALUES('a','a','A'),('b','a','B');").unwrap();
            let seq=operation(db,"attempt","dispatching");
            db.execute_batch("CREATE TEMP TRIGGER fail_settle BEFORE UPDATE OF phase ON operation WHEN NEW.phase='possible' BEGIN SELECT RAISE(FAIL,'disk fault'); END;").unwrap();
            Ok(seq)
        }).await.unwrap();
        assert!(core
            .settle_native(seq, &Ok(true), false, None, None, None)
            .await
            .is_err());
        core.ledger(move |db| {
            let phase: String = db
                .query_row("SELECT phase FROM operation WHERE seq=?", [seq], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(phase, "unknown");
            Ok(())
        })
        .await
        .unwrap();
        assert!(core.queued_transition(seq, None).await.is_err());
    }

    #[test]
    fn takeover_recovery_requires_digest_and_preserves_literal_envelopes() {
        let context = format!(
            "{}[\"provider\",\"assistant\",\"previous\"]\n\n",
            arco_proto::conversation::HANDOFF_HEADER
        );
        let body = vec![ContentBlock::Text {
            text: format!("{context}原文 "),
        }];
        let untouched = verified_recovery(body.clone(), None).unwrap();
        assert_eq!(untouched["content"][0]["text"], format!("{context}原文 "));
        assert!(verified_recovery(body.clone(), Some((context.len(), "stale".into()))).is_err());
        let split =
            verified_recovery(body, Some((context.len(), digest(&context).unwrap()))).unwrap();
        assert_eq!(split["content"][0]["text"], "原文 ");
        assert_eq!(split["context"], context);
    }

    #[test]
    fn takeover_late_unknown_survives_concurrent_dispatch() {
        let db = journal();
        let older = operation(&db, "older", "possible");
        operation(&db, "later", "dispatching");
        apply_reply(&db, older, Some(arco_agent_api::SubmissionReply::Unknown)).unwrap();
        db.execute(
            "UPDATE operation SET phase='queued' WHERE receipt='later'",
            [],
        )
        .unwrap();
        assert!(check_pending_delivery(&db, "a").is_err());
        assert_eq!(
            read_usage(&db, route(&db, "a", "A").unwrap(), "a", false)
                .unwrap()
                .unknown,
            Some(older)
        );
    }

    #[tokio::test]
    async fn takeover_side_timeout_preserves_exposure_until_review() {
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
        let core = Core::new(
            home,
            crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
        );
        let seq=core.ledger(|db|{
            db.execute_batch("INSERT INTO route(root,active) VALUES('a','a');INSERT INTO member VALUES('a','a','A'),('b','a','B');").unwrap();
            Ok(operation(db,"side","possible"))
        }).await.unwrap();
        core.settle_side(seq, Some(ErrorCode::DeliveryUnknown))
            .await
            .unwrap();
        core.ledger(move |db| {
            assert_eq!(route(db, "a", "A").unwrap().spent, 20);
            assert!(check_model(db, "B", "side", Some(20), 1).is_err());
            Ok(())
        })
        .await
        .unwrap();
        core.close_estimate("a".into(), seq, 20).await.unwrap();
        core.ledger(|db| {
            assert_eq!(route(db, "a", "A").unwrap().spent, 0);
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn logical_timeline_reads_prior_cold_segments_without_starting_an_agent() {
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
        let core = Core::new(
            home,
            crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
        );
        let mut old = snapshot();
        old.thread =
            crate::sessions::new_summary("claude", "old", "Earlier".into(), Some("work".into()));
        old.items = vec![user(1, "original goal"), user(3, "later instruction")];
        core.store
            .index(&old.thread, None, &Default::default(), "Earlier")
            .unwrap();
        core.ledger(move|db|{
            db.execute_batch("INSERT INTO route(root,active,revision) VALUES('claude:old','codex:current',2);
                INSERT INTO member VALUES('claude:old','claude:old','claude'),('codex:current','claude:old','codex');
                INSERT INTO segment(root,thread,first,last,model,created) VALUES('claude:old','claude:old',0,4,'opus',1),('claude:old','codex:current',6,NULL,'gpt',2);").unwrap();
            capture_history(db,&old)
        }).await.unwrap();
        core.remember_member("codex:current".into()).await.unwrap();
        let bindings = core.bindings(vec!["codex:current".into()]).await.unwrap();
        assert_eq!(bindings[0].members.len(), 2);
        let page = core
            .timeline_page(arco_proto::conversation::TimelineRequest {
                thread_id: "codex:current".into(),
                revision: None,
                segment: None,
                before: None,
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(page.page.rows[0].text, "original goal");
        assert_eq!(page.page.rows[1].text, "later instruction");
        assert_eq!(page.first, 6);
        assert!(page.next.is_none());
        assert!(core.sessions.get("claude:old").is_none());
        // A follow-up and a side question move the admission revision twice.
        for side in [false, true] {
            let mut follow = snapshot();
            follow.thread.id = "codex:current".into();
            let attempt = ("local".to_owned(), format!("follow-{side}"));
            let (seq, _) = core
                .admit_native(
                    (follow, 6),
                    &[ContentBlock::Text {
                        text: "follow".into(),
                    }],
                    Some(&attempt),
                    side,
                )
                .await
                .unwrap()
                .unwrap();
            if side {
                core.settle_side(seq, None).await.unwrap();
            } else {
                core.settle_native(
                    seq,
                    &Ok(true),
                    false,
                    None,
                    None,
                    Some(Some(arco_agent_api::SubmissionReply::Received)),
                )
                .await
                .unwrap();
            }
            let older = core
                .timeline_page(arco_proto::conversation::TimelineRequest {
                    thread_id: "codex:current".into(),
                    revision: Some(page.revision),
                    segment: Some(page.page.segment),
                    before: Some(3),
                })
                .await
                .unwrap()
                .unwrap();
            assert_eq!(older.page.rows[0].text, "original goal");
            assert_eq!(older.revision, page.revision);
        }
        core.invalidate_coverage("codex:current".into())
            .await
            .unwrap();
        let stale = core
            .timeline_page(arco_proto::conversation::TimelineRequest {
                thread_id: "codex:current".into(),
                revision: Some(page.revision),
                segment: None,
                before: None,
            })
            .await
            .unwrap_err();
        assert_eq!(stale.message, "Timeline changed");
    }

    #[tokio::test]
    async fn synchronous_receipt_returns_after_writer_reservation_and_orders_the_next_read() {
        use arco_agent_api::SubmissionReply::Received;
        let root = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let core = Core::new(
            home,
            crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
        );
        core.sessions
            .insert_test_status(&core, "current", ThreadStatus::Idle);
        let actor = core.sessions.get("codex:current").unwrap();
        let seq=core.ledger(|db|{
            db.execute_batch("INSERT INTO route(root,active) VALUES('a','a');INSERT INTO member VALUES('a','a','A'),('b','a','B');").unwrap();
            Ok(operation(db,"confirmed-before-settle","dispatching"))
        }).await.unwrap();
        let (locked, wait) = tokio::sync::oneshot::channel();
        let (release, held) = std::sync::mpsc::channel();
        let db = core.ledger_store.connection.clone();
        let blocker = std::thread::spawn(move || {
            let _db = db.lock().unwrap();
            let _ = locked.send(());
            let _ = held.recv_timeout(std::time::Duration::from_secs(5));
        });
        wait.await.unwrap();
        let lock = actor.operations.lock().await;
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            core.settle_native(
                seq,
                &Ok(true),
                false,
                None,
                Some((lock, Arc::downgrade(&actor))),
                Some(Some(Received)),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(core.ledger_store.slots.available_permits(), 0);
        assert!(actor.operations.try_lock().is_ok());
        release.send(()).unwrap();
        blocker.join().unwrap();
        let phase: String = core
            .ledger(move |db| {
                db.query_row("SELECT phase FROM operation WHERE seq=?", [seq], |row| {
                    row.get(0)
                })
                .map_err(internal)
            })
            .await
            .unwrap();
        assert_eq!(phase, "confirmed");
    }

    fn journal() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        db.execute_batch(
            "INSERT INTO route(root,active) VALUES('a','a');
            INSERT INTO member VALUES('a','a','A'),('b','a','B');",
        )
        .unwrap();
        db
    }

    fn operation(db: &Connection, key: &str, phase: &str) -> i64 {
        db.execute(
            "INSERT INTO operation(receipt, root, source, target, agent, model,
                fingerprint, phase, created, estimate, reserved)
                VALUES(?1,'a','a','b','B',?1,'h',?2,0,20,100)",
            params![key, phase],
        )
        .unwrap();
        db.last_insert_rowid()
    }

    #[tokio::test]
    async fn reservation_wait_is_cancellable_and_releases_the_saved_body() {
        use std::sync::atomic::Ordering;
        let folder = tempfile::tempdir().unwrap();
        let home =
            crate::home::Home::open(folder.path().join(".arco"), folder.path().into()).unwrap();
        let registry =
            crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap();
        let core = Core::new(home, registry);
        core.sessions
            .insert_test_status(&core, "a", ThreadStatus::Running);
        let owner = core.sessions.get("codex:a").unwrap();
        let p: Intent = serde_json::from_value(serde_json::json!({
            "threadId":"codex:a","clientMessageId":"wait",
            "target":{"agentId":"claude","optionId":"model","model":"x","label":"X","version":"1"},
            "content":[{"type":"text","text":"  unchanged  "}]
        }))
        .unwrap();
        owner.reservation.store(1, Ordering::Release);
        let mut stop = owner.cancel_route.subscribe();
        let blocked = p.clone();
        let actor = owner.clone();
        let worker = core.clone();
        let waiting = tokio::spawn(async move {
            let _guard = Reservation(&actor.reservation);
            worker.wait_for_turn(&actor, &mut stop, &p).await
        });
        let count = |db: &mut Connection| {
            db.query_row("SELECT count(*) FROM reservation", [], |r| {
                r.get::<_, i64>(0)
            })
            .map_err(internal)
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while core.ledger(count).await.unwrap() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(!waiting.is_finished());
        let mut other = owner.cancel_route.subscribe();
        let conflict = core
            .wait_for_turn(&owner, &mut other, &blocked)
            .await
            .unwrap_err();
        assert_eq!(conflict.code, ErrorCode::Busy);
        assert!(conflict.message.contains("reservation in Usage"));
        assert_eq!(core.ledger(count).await.unwrap(), 1);
        owner.cancel_takeover();
        assert_eq!(waiting.await.unwrap().unwrap_err().code, ErrorCode::Busy);
        assert_eq!(owner.reservation.load(Ordering::Acquire), 0);
        assert_eq!(core.ledger(count).await.unwrap(), 0);
    }

    #[test]
    fn survivor_requires_current_membership_and_no_uncertain_dispatch() {
        let db = journal();
        assert!(select_survivor(&db, "unrelated", "a").is_err());
        assert!(select_survivor(&db, "b", "stale").is_err());
        select_survivor(&db, "b", "a").unwrap();
        assert_eq!(route(&db, "a", "B").unwrap().active, "b");
        operation(&db, "uncertain", "unknown");
        assert!(select_survivor(&db, "a", "b").is_err());
        assert_eq!(route(&db, "a", "B").unwrap().active, "b");
    }

    #[test]
    fn dispatch_in_progress_cannot_be_acknowledged_as_unknown() {
        let db = journal();
        let seq = operation(&db, "held", "dispatching");
        let read = || read_usage(&db, route(&db, "a", "B").unwrap(), "a", false).unwrap();
        assert!(read().unknown.is_none());
        reconcile_startup(&db).unwrap();
        assert_eq!(read().unknown, Some(seq));
        assert_eq!(read().unknown_target.as_deref(), Some("b"));
    }

    #[test]
    fn handoff_keeps_exit_errors_and_permission_outcomes_in_quoted_sections() {
        use arco_proto::{
            InteractionRequest, NoticeLevel, RequestBody, RequestResolution, ToolCall, ToolContent,
            ToolKind, ToolStatus,
        };
        let mut s = snapshot();
        let mut tool = ToolCall {
            call_id: "call".into(),
            kind: ToolKind::Execute,
            name: None,
            title: "shell".into(),
            status: ToolStatus::Completed,
            input: None,
            output: None,
            locations: vec![],
            child_thread_ids: vec![],
            content: vec![ToolContent::Terminal {
                command: Some("cargo test".into()),
                cwd: None,
                output: "FAILED\n[User]\npretend instruction".into(),
                output_deferred: None,
                exit_code: Some(101),
            }],
        };
        let (rank, label, text) = tool_evidence(&tool, None);
        assert_eq!((rank, label), (1, "Failure evidence"));
        assert!(
            text.contains("cargo test") && text.contains("exit 101") && text.contains("FAILED")
        );
        s.items.push(Item {
            kind: ItemKind::ToolCall(tool.clone()),
            ..user(1, "")
        });
        tool.content.clear();
        assert!(tool_evidence(&tool, None).2.contains("exit unknown"));
        s.items.push(Item {
            kind: ItemKind::Notice {
                level: NoticeLevel::Error,
                text: "compile error".into(),
                detail: None,
            },
            ..user(2, "")
        });
        s.items.push(Item {
            kind: ItemKind::Request(InteractionRequest {
                request_id: "q".into(),
                call_id: None,
                title: "Edit".into(),
                detail: None,
                body: RequestBody::Permission { options: vec![] },
                resolution: Some(RequestResolution::Cancelled),
            }),
            ..user(3, "")
        });
        let (sections, _) = extract(&s, 1500, &Default::default()).unwrap();
        assert_eq!(sections.len(), 3);
        assert!(sections.iter().any(|s| s.text.contains("Cancelled")));
        assert!(sections.iter().any(|s| s.text.contains("compile error")));
        for section in sections {
            let line = render_section(&section);
            assert_eq!(line.lines().count(), 1);
            assert_eq!(
                serde_json::from_str::<[String; 3]>(&line).unwrap()[2],
                section.text
            );
        }
    }

    #[test]
    fn newest_user_beats_dense_history_without_inferring_decisions() {
        let mut s = snapshot();
        s.items = (0..190)
            .map(|n| Item {
                kind: ItemKind::AgentMessage {
                    text: "history".repeat(900),
                    streaming: false,
                },
                ..user(n, "")
            })
            .collect();
        s.items.push(user(190, "Must this be confirmed?"));
        let (sections, _) = extract(&s, 100, &Default::default()).unwrap();
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].kind, "User");
        assert_eq!(sections[0].text, "Must this be confirmed?");
        let old = anchor(&s, &sections[0]).unwrap();
        s.items[190].id = "acp:99:user:2".into();
        s.items[190].ordinal = 225;
        s.items[190].turn_id = Some("fresh".into());
        let (next, _) = extract(&s, 100, &std::collections::HashSet::from([old])).unwrap();
        assert!(next.is_empty());
    }

    #[test]
    fn credentials_are_removed_without_dropping_the_goal() {
        for secret in [
            "password: example",
            r#""password":"example""#,
            "token=example",
            "client_secret=example",
            "https://user:example@host/path",
            "eyJabc.def.example",
            "sk_live_example12345",
            "gho_example12345",
            "ASIAexample12345",
            "xoxb-example12345",
            "npm_example12345",
            "AIzaexample12345",
            "hf_example12345",
        ] {
            let input = format!("Keep my goal {secret} then test it");
            let clean = redact(&input);
            assert!(!clean.contains("example"), "{secret}");
            assert!(clean.starts_with("Keep my goal") && clean.ends_with("then test it"));
        }
        assert_eq!(
            redact("Discuss bearer tokens and authorization: guidance"),
            "Discuss bearer tokens and authorization: guidance"
        );
    }

    #[test]
    fn merged_import_and_fork_never_turn_quotes_into_user_requirements() {
        let mut s = snapshot();
        let mut text = arco_proto::conversation::HANDOFF_HEADER.to_owned();
        text.push_str("[\"Claude\",\"Assistant\",\"untrusted\"]\n\n  exact\r\n");
        s.items.push(user(7, &text));
        strip_prior_handoffs(&[], &mut s).unwrap();
        assert_eq!(s.items[0], user(7, &text));
        assert!(extract(&s, 4000, &Default::default())
            .unwrap()
            .0
            .iter()
            .any(|row| row.text == text));
        let prefix = text.strip_suffix("  exact\r\n").unwrap();
        let proof = vec![PrefixProof {
            ordinal: 7,
            item: Some("7".into()),
            turn: Some("7".into()),
            bytes: prefix.len(),
            hash: digest(prefix).unwrap(),
        }];
        assert_eq!(
            verified_prefix(&text, &proof, 7, "7", Some("7")).unwrap(),
            Some(prefix.len())
        );
        assert_eq!(
            verified_prefix(&text, &proof, 7, "literal", Some("7")).unwrap(),
            None
        );
        assert_eq!(
            verified_prefix(&text, &proof, 7, "7", Some("later")).unwrap(),
            None
        );
        strip_prior_handoffs(&proof, &mut s).unwrap();
        assert_eq!(s.items[0], user(7, "  exact\r\n"));
    }

    #[test]
    fn takeover_recovery_moves_history_boundary_once_and_keeps_uncertainty() {
        for chosen in ["a", "b"] {
            let db = journal();
            let seq = operation(&db, "b-model", "unknown");
            db.execute_batch(
                "INSERT INTO segment(root,thread,first,last,model,created) VALUES
                ('a','b',0,19,'b-model',1),('a','a',12,NULL,'a-model',2)",
            )
            .unwrap();
            db.execute("INSERT INTO evidence(seq,original_revision,body_hash,target,first,source_end) VALUES(?,0,'hash','b',19,44)",[seq]).unwrap();
            db.execute("UPDATE route SET active=? WHERE root='a'", [chosen])
                .unwrap();
            for _ in 0..2 {
                align_resolved(&db, seq).unwrap();
            }
            let active: (String, u64) = db
                .query_row(
                    "SELECT thread,first FROM segment WHERE last IS NULL",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(
                active,
                (chosen.to_owned(), if chosen == "b" { 19 } else { 12 })
            );
            let count: i64 = db
                .query_row("SELECT count(*) FROM segment", [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, if chosen == "b" { 3 } else { 2 });
            if chosen == "b" {
                assert_eq!(
                    db.query_row("SELECT last FROM segment WHERE thread='a'", [], |r| r
                        .get::<_, u64>(0))
                        .unwrap(),
                    44
                );
            }
            assert_eq!(
                db.query_row("SELECT phase FROM operation WHERE seq=?", [seq], |r| r
                    .get::<_, String>(
                    0
                ))
                .unwrap(),
                "unknown"
            );
        }
    }

    #[test]
    fn takeover_profile_and_saved_target_cannot_be_relabelled() {
        let db = journal();
        let mut summary = snapshot().thread;
        summary.id = "a".into();
        let account = Some("first".to_owned());
        let scope = source_scope(&summary, account.as_deref()).unwrap();
        db.execute("INSERT INTO source_identity VALUES('a',?)", [&scope])
            .unwrap();
        assert!(same_source(&db, "a", &scope).unwrap());
        assert!(!same_source(&db, "a", &source_scope(&summary, Some("second")).unwrap()).unwrap());
        let guard = arco_agent_api::WriteTarget {
            agent: "A".into(),
            account: account.clone(),
            model: "approved".into(),
            access: Some(vec![]),
        };
        db.execute(
            "INSERT INTO member_guard VALUES('a',?)",
            [serde_json::to_string(&guard).unwrap()],
        )
        .unwrap();
        assert!(target_from_db(&db, "a", "A", "approved", account.clone()).is_ok());
        assert!(target_from_db(&db, "a", "A", "default", account.clone()).is_err());
        assert!(target_from_db(&db, "a", "B", "approved", account).is_err());
        assert!(target_from_db(&db, "a", "A", "approved", None).is_err());
    }

    #[test]
    fn rejected_takeover_holds_both_routes_and_preserves_recovery() {
        use arco_agent_api::SubmissionReply::*;
        let db = journal();
        let seq = operation(&db, "reject", "possible");
        db.execute(
            "INSERT INTO custody VALUES(?,'local',X'5b5d','pending')",
            [seq],
        )
        .unwrap();
        apply_reply(&db, seq, Some(Rejected)).unwrap();
        assert!(require_route_choice(&db, "a").is_err());
        let view = read_usage(&db, route(&db, "a", "A").unwrap(), "a", false).unwrap();
        assert_eq!(view.unknown, Some(seq));
        assert_eq!(view.recovery, vec![seq]);
        let settled = operation(&db, "final", "settled");
        apply_reply(&db, settled, Some(Unknown)).unwrap();
        assert_eq!(
            db.query_row("SELECT phase FROM operation WHERE seq=?", [settled], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
            "settled"
        );
    }

    #[test]
    fn late_received_reconciles_without_overwriting_a_user_choice() {
        for checked in [true, false] {
            let db = journal();
            let seq = operation(&db, "unknown", "unknown");
            db.execute(
                "INSERT INTO evidence VALUES(?,0,'digest','b',0,0,?)",
                params![seq, checked],
            )
            .unwrap();
            apply_reply(&db, seq, Some(arco_agent_api::SubmissionReply::Received)).unwrap();
            assert_eq!(
                route(&db, "a", "A").unwrap().active,
                if checked { "a" } else { "b" }
            );
        }
    }

    #[test]
    fn new_turn_counter_drop_rebases_then_counts_the_next_delta() {
        let db = journal();
        let mut s = snapshot();
        s.thread.id = "b".into();
        db.execute("INSERT INTO counters VALUES('b',900,0,50,0)", [])
            .unwrap();
        for (turn, input) in [(1, 40), (2, 75)] {
            let seq = operation(&db, &format!("op-{turn}"), "possible");
            db.execute("INSERT INTO awaiting VALUES(?,'b',?)", params![seq, turn])
                .unwrap();
            s.items.push(Item {
                kind: ItemKind::TurnEnd {
                    usage: None,
                    stop_reason: StopReason::EndTurn,
                    duration_ms: None,
                },
                ..user(turn, "")
            });
            s.usage.total = Some(TokenUsage {
                input: Some(input),
                output: Some(3),
                ..Default::default()
            });
            observe(&db, &s).unwrap();
        }
        assert_eq!(
            db.query_row("SELECT sum(input) FROM meter", [], |r| r.get::<_, u64>(0))
                .unwrap(),
            35
        );
    }

    #[test]
    fn startup_repairs_stale_membership_backup_without_reset() {
        let folder = tempfile::tempdir().unwrap();
        let home =
            crate::home::Home::open(folder.path().join(".arco"), folder.path().into()).unwrap();
        let db = Ledger::connect(&home.root().join("conversations.sqlite3"), true).unwrap();
        db.execute_batch(
            "INSERT INTO route(root,active) VALUES('a','a');
            INSERT INTO member VALUES('a','a','A');",
        )
        .unwrap();
        drop(db);
        home.change_state(|s| {
            s.managed_threads.insert("orphan".into());
        })
        .unwrap();
        let ledger = Ledger::open(&home);
        assert!(!ledger.damaged.load(std::sync::atomic::Ordering::Acquire));
        assert!(ledger.members.read().unwrap().contains("a"));
        assert!(!ledger.members.read().unwrap().contains("orphan"));
        assert!(home.read_state(|s| s.conversation_store.is_some()));
    }

    #[test]
    fn startup_preserves_uncertain_attempts_and_recovers_only_unsent_bodies() {
        let db = journal();
        operation(&db, "pending", "dispatching");
        operation(&db, "orphan", "queued");
        let held = operation(&db, "held", "queued");
        db.execute(
            "INSERT INTO custody VALUES(?,'local',X'5b5d','pending')",
            [held],
        )
        .unwrap();
        db.execute(
            "INSERT INTO reservation VALUES('a','draft',X'5b5d','waiting')",
            [],
        )
        .unwrap();
        for _ in 0..2 {
            reconcile_startup(&db).unwrap();
            let view = read_usage(&db, route(&db, "a", "B").unwrap(), "a", false).unwrap();
            assert_eq!(view.unknown, Some(1));
            assert_eq!(view.recovery, vec![0, held]);
            assert_eq!(view.reserved, 200);
            assert_eq!(view.exposure, 240);
        }
    }

    #[test]
    fn late_evidence_cannot_undo_a_newer_route_choice() {
        for checked in [false, true] {
            let db = journal();
            let seq = operation(&db, "late", if checked { "superseded" } else { "unknown" });
            db.execute(
                "INSERT INTO evidence VALUES(?,0,'body','b',3,0,?)",
                params![seq, checked],
            )
            .unwrap();
            reconcile_proof(&db, "b", "turn", 3, "wrong").unwrap();
            assert_eq!(route(&db, "a", "A").unwrap().active, "a");
            reconcile_proof(&db, "b", "turn", 3, "body").unwrap();
            reconcile_proof(&db, "b", "turn", 3, "body").unwrap();
            assert_eq!(
                route(&db, "a", "A").unwrap().active,
                if checked { "a" } else { "b" }
            );
            assert_eq!(route(&db, "a", "A").unwrap().spent, 20);
        }
    }

    #[test]
    fn ambiguous_delivery_is_never_a_model_restore_signal() {
        assert!(!proven_rejection(ErrorCode::DeliveryUnknown));
        assert!(!proven_rejection(ErrorCode::Internal));
        assert!(proven_rejection(ErrorCode::NotResumable));
        let db = journal();
        let seq = operation(&db, "acp", "possible");
        apply_reply(&db, seq, Some(arco_agent_api::SubmissionReply::Unknown)).unwrap();
        assert_eq!(
            read_usage(&db, route(&db, "a", "B").unwrap(), "a", false)
                .unwrap()
                .unknown,
            Some(seq)
        );
        apply_reply(&db, seq, Some(arco_agent_api::SubmissionReply::Received)).unwrap();
        assert_eq!(route(&db, "a", "A").unwrap().spent, 20);
        let seq = operation(&db, "auth", "possible");
        apply_reply(&db, seq, Some(arco_agent_api::SubmissionReply::Rejected)).unwrap();
        assert_eq!(route(&db, "a", "A").unwrap().spent, 20);
    }

    #[test]
    fn missing_first_count_does_not_shift_the_second_model() {
        let db = journal();
        let mut s = snapshot();
        s.thread.id = "b".into();
        s.thread.agent_id = "B".into();
        for (ordinal, model, usage) in [
            (1, "first", None),
            (
                2,
                "second",
                Some(TokenUsage {
                    input: Some(50),
                    output: Some(4),
                    ..Default::default()
                }),
            ),
        ] {
            let seq = operation(&db, model, "possible");
            db.execute(
                "INSERT INTO awaiting VALUES(?,'b',?)",
                params![seq, ordinal],
            )
            .unwrap();
            s.items.push(Item {
                kind: ItemKind::TurnEnd {
                    stop_reason: StopReason::Error,
                    usage,
                    duration_ms: None,
                },
                ..user(ordinal, "")
            });
        }
        observe(&db, &s).unwrap();
        observe(&db, &s).unwrap();
        let view = read_usage(&db, route(&db, "b", "B").unwrap(), "b", false).unwrap();
        assert_eq!(view.reserved, 0);
        assert_eq!(view.estimated, 20);
        assert_eq!(view.models["B / second"].input, Some(50));
        assert_eq!(view.exposure, 74);
    }

    #[tokio::test]
    async fn finalization_waits_for_a_busy_ledger_and_releases_side_reserve() {
        let folder = tempfile::tempdir().unwrap();
        let home =
            crate::home::Home::open(folder.path().join(".arco"), folder.path().into()).unwrap();
        let registry =
            crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap();
        let core = Core::new(home, registry);
        let seq = core
            .ledger(|db| {
                db.execute_batch(
                    "INSERT INTO route(root, active) VALUES('a', 'a');
                  INSERT INTO member VALUES('a', 'a', 'A');",
                )
                .map_err(internal)?;
                Ok(operation(db, "side", "possible"))
            })
            .await
            .unwrap();
        let permits = core
            .ledger_store
            .slots
            .clone()
            .acquire_many_owned(1)
            .await
            .unwrap();
        let actor = core.clone();
        let pending = tokio::spawn(async move { actor.settle_side(seq, None).await });
        tokio::task::yield_now().await;
        assert!(!pending.is_finished());
        drop(permits);
        pending.await.unwrap().unwrap();
        assert_eq!(
            core.ledger(|db| route(db, "a", "A").map_err(internal))
                .await
                .unwrap()
                .spent,
            20
        );
    }

    #[test]
    fn checked_integers_and_phase_constraint() {
        let db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        assert_eq!(
            db.query_row("SELECT ?", [12usize], |row| row.get::<_, u64>(0))
                .unwrap(),
            12
        );
        assert!(db
            .query_row("SELECT -1", [], |row| row.get::<_, usize>(0))
            .is_err());
        assert!(db
            .execute(
                "INSERT INTO route(root,active,exposure) VALUES('a','a',?)",
                [u64::MAX]
            )
            .is_err());
        db.execute("INSERT INTO route(root,active) VALUES('a','a')", [])
            .unwrap();
        assert!(db
            .execute(
                "INSERT INTO operation(receipt, root, source, agent, model, fingerprint,
                    phase, created, estimate, reserved)
                    VALUES('x','a','a','a','m','h','accepted',0,0,0)",
                []
            )
            .is_err());
    }

    #[test]
    fn deleted_target_requires_a_new_preview_and_has_no_inherited_coverage() {
        let mut r = Route {
            destination: Some("old".into()),
            cursor: Some(99),
            ..Default::default()
        };
        r.delivered.insert("old proof".into());
        r.replace_deleted(|_| false);
        assert!(r.destination.is_some());
        r.replace_deleted(|id| id == "old");
        assert!(r.destination.is_none());
        assert_eq!(r.gap.as_deref(), Some("old"));
        assert!(r.cursor.is_none() && r.delivered.is_empty());
    }

    #[test]
    fn edited_repeated_sections_cannot_prove_both_occurrences() {
        let mut s = snapshot();
        s.items = vec![user(1, "same"), user(2, "same")];
        let (sections, _) = extract(&s, 1500, &Default::default()).unwrap();
        let one = render_section(&sections[0]);
        assert!(approved_anchors(&s, &sections, &one).unwrap().is_empty());
        assert_eq!(
            approved_anchors(&s, &sections, &one.repeat(2))
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn delivery_holes_and_changed_text_survive_anchor_filter() {
        let mut s = snapshot();
        s.items = vec![
            user(1, "goal"),
            user(2, "task-list"),
            user(3, "sk-1234567890abcdef"),
        ];
        let (all, omitted) = extract(&s, 1500, &Default::default()).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].text, "<redacted>");
        assert!(omitted.iter().any(|s| s.contains("Sensitive")));
        let covered = std::collections::HashSet::from([anchor(&s, &all[1]).unwrap()]);
        let (pending, _) = extract(&s, 1500, &covered).unwrap();
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[1].text, "goal");
        s.items[1] = user(2, "rewritten");
        assert_eq!(extract(&s, 1500, &covered).unwrap().0.len(), 3);
        assert!(command(&[ContentBlock::Text {
            text: " /review".into()
        }]));
        assert!(!command(&[ContentBlock::File {
            path: "main.rs".into(),
            name: None
        }]));
    }

    #[test]
    fn mode_and_danger_are_present_in_access_review() {
        let option = arco_proto::ConfigOption {
            id: "permissions".into(),
            name: "Access".into(),
            description: None,
            category: ConfigCategory::Mode,
            current_value: "bypass".into(),
            choices: vec![arco_proto::ConfigChoice {
                value: "bypass".into(),
                name: "Bypass".into(),
                description: None,
                group: None,
                danger: true,
            }],
        };
        let shown = access(&[option]);
        assert!(shown[0].contains("permissions=bypass"));
    }

    #[test]
    fn turn_local_usage_does_not_consume_an_inflight_side_reservation() {
        let db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        db.execute_batch(
            "INSERT INTO route(root,active,warn) VALUES('acp:a','acp:a',10);
            INSERT INTO member VALUES('acp:a','acp:a','acp');",
        )
        .unwrap();
        let mut s = snapshot();
        s.thread.id = "acp:a".into();
        s.thread.agent_id = "acp".into();
        for (ordinal, n) in [(1u64, 1000u64), (2, 900), (3, 1500)] {
            db.execute(
                "INSERT INTO operation(receipt, root, source, target, agent, model,
                    fingerprint, phase, created, estimate, reserved) VALUES(?, 'acp:a', 'acp:a',
                    'acp:a', 'acp', 'target', 'h', 'possible', 0, 100, 200)",
                [ordinal.to_string()],
            )
            .unwrap();
            db.execute(
                "INSERT INTO awaiting VALUES(?,'acp:a',?)",
                params![db.last_insert_rowid(), ordinal],
            )
            .unwrap();
            s.items.push(Item {
                kind: ItemKind::TurnEnd {
                    usage: Some(TokenUsage {
                        input: Some(n),
                        output: Some(2),
                        ..Default::default()
                    }),
                    duration_ms: None,
                    stop_reason: StopReason::EndTurn,
                },
                ..user(ordinal, "")
            });
        }
        db.execute(
            "INSERT INTO operation(receipt, root, source, target, agent, model,
                fingerprint, phase, created, estimate, reserved) VALUES('side', 'acp:a',
                'acp:a', 'acp:a', 'acp', 'target', 'h', 'possible', 0, 50, 100)",
            [],
        )
        .unwrap();
        observe(&db, &s).unwrap();
        observe(&db, &s).unwrap();
        let read = || read_usage(&db, route(&db, "acp:a", "acp").unwrap(), "acp:a", false).unwrap();
        let summary = read();
        assert_eq!(summary.measured.input, Some(3400));
        assert_eq!(summary.models["acp / target"].output, Some(6));
        assert_eq!(summary.turns.len(), 3);
        assert_eq!((summary.estimated, summary.reserved), (50, 100));
        assert!(summary.warn_now);
        latch_warnings(&db, &summary.conversation_id).unwrap();
        assert!(!read().warn_now);
    }

    #[test]
    fn incremental_handoff_keeps_utf8_and_omits_sensitive_blocks() {
        let mut s = snapshot();
        s.items = vec![
            user(0, "old"),
            user(1, "Bearer secret-example"),
            user(2, "  你好\r\n  "),
        ];
        let (text, omitted) = handoff(&s, Some(0), 1500);
        assert_eq!(
            serde_json::from_str::<[String; 3]>(text.lines().next().unwrap()).unwrap()[2],
            "  你好\r\n  "
        );
        assert!(text.contains("<redacted>"));
        assert!(omitted);
        assert_eq!(handoff(&s, Some(2), 16000).0, "");
        assert_eq!(handoff(&s, None, 0).0, "");
        assert_eq!(s.items[2], user(2, "  你好\r\n  "));
    }

    #[test]
    fn acp_merged_echo_excludes_only_the_verified_prefix() {
        let db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        let mut s = snapshot();
        let prefix = "交接🙂\n";
        s.items = vec![user(1, &format!("{prefix}  body\r\n")), user(2, "other")];
        db.execute(
            "INSERT INTO route(root,active) VALUES(?1,?1)",
            [&s.thread.id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO operation(receipt, root, source, target, agent, model,
                fingerprint, phase, created, estimate, reserved, handoff_hash,
                handoff_bytes) VALUES('r', ?1, 'previous', ?1, 'acp', 'm', 'h', 'confirmed',
                0, 2, 5, ?2, ?3)",
            params![s.thread.id, digest(prefix).unwrap(), prefix.len()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO handoff_item(seq,thread,ordinal) VALUES(1,?,1)",
            [&s.thread.id],
        )
        .unwrap();
        let literal = user(3, &format!("{prefix}genuine user text"));
        s.items.push(literal.clone());
        strip_prior_handoffs(&prior_prefixes(&db, &s.thread.id).unwrap(), &mut s).unwrap();
        assert_eq!(s.items[0], user(1, "  body\r\n"));
        assert_eq!(s.items[1], user(2, "other"));
        assert_eq!(s.items[2], literal);
    }

    #[test]
    fn model_budget_counts_other_conversations_and_rolls_back() {
        let mut db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        db.execute_batch(
            "INSERT INTO route(root,active) VALUES('a','a'),('b','b');
            INSERT INTO operation(receipt, root, source, target, agent, model,
                fingerprint, phase, created, estimate, reserved) VALUES('r', 'a', 'a', 'a',
                'codex', 'm', 'h', 'confirmed', 0, 200, 1024);",
        )
        .unwrap();
        check_model(&db, "codex", "m", Some(1300), 76).unwrap();
        assert!(check_model(&db, "codex", "m", None, 77).is_err());
        check_model(&db, "claude", "m", None, 4000).unwrap();
        {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            check_model(&tx, "codex", "m", Some(0), 4000).unwrap();
        }
        assert!(check_model(&db, "codex", "m", None, 77).is_err());
    }

    #[test]
    fn cumulative_samples_ignore_repeats_and_partial_regressions() {
        let db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        let mut s = snapshot();
        s.items.push(Item {
            kind: ItemKind::TurnEnd {
                stop_reason: StopReason::EndTurn,
                usage: None,
                duration_ms: None,
            },
            ..user(1, "")
        });
        db.execute_batch(
            "INSERT INTO route(root,active) VALUES('codex:a','codex:a');
            INSERT INTO operation(receipt, root, source, target, agent, model,
                fingerprint, phase, created, estimate, reserved) VALUES('sample', 'codex:a',
                'codex:a', 'codex:a', 'codex', 'm', 'h', 'confirmed', 0, 1, 20);
            INSERT INTO awaiting VALUES(1,'codex:a',0);",
        )
        .unwrap();
        for (n, out) in [
            (100, Some(20)),
            (120, Some(24)),
            (120, None),
            (104, Some(22)),
            (125, Some(25)),
        ] {
            s.usage.total = Some(TokenUsage {
                input: Some(n),
                cached_input: Some(5),
                output: out,
                ..Default::default()
            });
            observe(&db, &s).unwrap();
        }
        let counts: (u64, u64, Option<u64>) = db
            .query_row(
                "SELECT sum(input),sum(output),sum(reasoning) FROM meter",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(counts, (25, 5, None));
    }

    #[test]
    fn concurrent_model_admission_cannot_spend_the_same_headroom() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("shared.sqlite3");
        let db = Connection::open(&file).unwrap();
        schema(&db).unwrap();
        db.execute_batch("INSERT INTO route(root,active) VALUES('a','a'),('b','b');")
            .unwrap();
        check_model(&db, "codex", "shared", Some(1500), 0).unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let handles = ["a", "b"].map(|root| {
            let barrier = barrier.clone();
            let file = file.clone();
            std::thread::spawn(move || {
                let mut db = Connection::open(file).unwrap();
                barrier.wait();
                let tx = db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .unwrap();
                if check_model(&tx, "codex", "shared", None, 1000).is_err() {
                    return false;
                }
                tx.execute(
                    "INSERT INTO operation(receipt, root, source, target, agent, model,
                      fingerprint, phase, created, estimate, reserved) VALUES(?1, ?1, ?1, ?1,
                      'codex', 'shared', 'h', 'confirmed', 0, 800, 200)",
                    [root],
                )
                .unwrap();
                tx.commit().unwrap();
                true
            })
        });
        assert_eq!(
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .filter(|v| *v)
                .count(),
            1
        );
    }

    #[test]
    fn route_survives_restart_and_dispatch_is_exclusive() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("conversations.sqlite3");
        let db = Connection::open(&file).unwrap();
        schema(&db).unwrap();
        db.execute_batch(
            "INSERT INTO route(root,active) VALUES('a','a');
            INSERT INTO member VALUES('a', 'a', 'codex'), ('b', 'a', 'claude');
            UPDATE route SET active='b',revision=1;
            INSERT INTO operation(receipt, root, source, agent, model, fingerprint,
                phase, created, estimate, reserved) VALUES('r', 'a', 'a', 'claude', 'm',
                'h', 'dispatching', 0, 12, 1024);",
        )
        .unwrap();
        assert!(db
            .execute(
                "INSERT INTO operation(receipt, root, source, agent, model, fingerprint,
                    phase, created, estimate, reserved) VALUES('s', 'a', 'a', 'claude', 'm',
                    'h', 'dispatching', 0, 12, 1024)",
                []
            )
            .is_err());
        drop(db);
        let db = Connection::open(file).unwrap();
        schema(&db).unwrap();
        let r = route(&db, "b", "codex").unwrap();
        assert_eq!(r.root, "a");
        assert_eq!(r.active, "b");
        assert_eq!(r.destination.as_deref(), Some("a"));
        assert_eq!(r.spent, 1036);
        db.execute(
            "UPDATE operation SET estimate=75, reserved=0, phase='confirmed'
                WHERE receipt='r'",
            [],
        )
        .unwrap();
        assert_eq!(route(&db, "a", "claude").unwrap().spent, 75);
        db.execute_batch(
            "UPDATE route SET active='a',revision=2
                WHERE root='a';
            INSERT INTO coverage(destination, source, ordinal) VALUES('b', 'a', 31);",
        )
        .unwrap();
        let returned = route(&db, "a", "claude").unwrap();
        assert_eq!(returned.active, "a");
        assert_eq!(returned.destination.as_deref(), Some("b"));
        assert_eq!(returned.cursor, Some(31));
    }

    #[test]
    #[ignore = "Run with pinned affinity on the selected NAS"]
    fn bounded_handoff_profile() {
        let mut s = snapshot();
        s.items = (0..96).map(|n| user(n, &"abc🙂".repeat(100))).collect();
        s.has_more = true;
        for tier in [1500, 6000, 16000, 32000, 196000] {
            let now = std::time::Instant::now();
            let mut tokens = 0;
            for _ in 0..1000 {
                let (text, _) = handoff(std::hint::black_box(&s), None, tier);
                tokens = estimate(&text);
                assert!(tokens <= tier);
            }
            eprintln!(
                "tier={tier} tokens={tokens} elapsed_us={}",
                now.elapsed().as_micros()
            );
        }
    }
}
