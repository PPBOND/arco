//! Local conversation routing. Native ids always retain their original account.
use crate::{Core, bad_request, internal};
use arco_agent_api::{AgentError, Result};
use arco_proto::{
    AuthState, ConfigCategory, ContentBlock, ItemKind, ThreadStatus, ThreadSummary,
    conversation::{
        Amounts, Health, Intent, ModelPolicy, Op, Page, Phase, Policy, Preview, Receipt, Row,
        Section, Segment, Target, TurnUsage, Usage,
    },
    rpc::{ErrorCode, ThreadOpenResult, ThreadSetOptionParams, ThreadStartParams},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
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
    Ok(crate::sha256_hex(
        &serde_json::to_vec(&value).map_err(internal)?,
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
    /// Tests wait on this instead of polling the ledger: a waiting send notifies it once its
    /// reservation is saved.
    #[cfg(test)]
    reserved: tokio::sync::Notify,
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

mod custody;
mod schema;
use crate::redaction::{redact, safe_log_tail};
#[cfg(test)]
use custody::{BODY_LIMIT, STORE_LIMIT, custody_dir};
use custody::{body_bytes, read_body, reap_blobs, stage_body};
use schema::{install_indexes, reclaim_pages, reconcile_startup, schema, store_id};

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
            #[cfg(test)]
            reserved: Default::default(),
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
            #[cfg(test)]
            reserved: Default::default(),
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
        Self::initialize_schema(db, version)
    }

    fn initialize_schema(db: rusqlite::Connection, version: i64) -> rusqlite::Result<Connection> {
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

#[derive(Default)]
struct Route {
    projection: Option<Arc<RetainedProjection>>,
    gap: Option<String>,
    reviewed_access: Vec<String>,
    inherited: BTreeMap<String, String>,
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

use arco_proto::conversation::estimate;
mod model_budget;
use model_budget::{
    blocks, check_model, guard_model_id, handoff_capacity, occupancy, reserve, reserve_requests,
    target_capacity, warning_threshold,
};

mod prefix;
use prefix::{prior_prefixes, remember_prefix, strip_prior_handoffs, verified_prefix};

use arco_agent_api::reviewed_access as access;
mod permissions;
mod sections;
use sections::{anchor, automatic_allowance, command, excerpt, select_history, tool_evidence};

struct LiveOrigin {
    actor: std::sync::Weak<crate::sessions::Thread>,
    revision: (u64, u64, u64, u64, usize),
    pages: u8,
}
pub(crate) struct ChangedAccess {
    target: Target,
    cwd: Option<String>,
    inherited: BTreeMap<String, String>,
    access: Vec<String>,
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

mod evidence;
use evidence::extract;

mod retained;
use retained::{
    RetainedProjection, approved_anchors, prepare_history, render_section, same_source,
    save_history, scoped_history, source_scope,
};

mod ledger_runtime;
mod membership;
mod preview;
mod routing;
mod takeover;
mod target;

mod reconciliation;
pub(crate) use reconciliation::proven_rejection;
use reconciliation::{
    align_resolved, align_segments, apply_reply, ensure_idle, reconcile_proof,
    require_route_choice, select_survivor,
};

mod metering;
use metering::{observe, observe_with_proof};

mod admission;
mod confirmation;
mod policy;
mod recovery;
mod settlement;
mod timeline;

mod accounting;
use accounting::{
    latch_dispatch_warning, latch_warnings, read_usage, repair_pending, retry_record,
    verified_recovery,
};

#[cfg(test)]
mod tests;
