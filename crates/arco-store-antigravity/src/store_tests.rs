//! Store tests against synthetic databases with hand-encoded protobuf.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use arco_proto::{
    ContentBlock, ItemKind, NoticeLevel, ThreadSource, ToolContent, ToolKind, ToolStatus,
};
use rusqlite::{Connection, params};

use crate::{Store, steps::UNKNOWN_STEP_PREFIX, wire::enc::Enc};

const T0: i64 = 1_790_000_000_000;

#[test]
fn wal_without_shared_memory_is_busy_instead_of_stale() {
    let root = TempDir::new("busy-wal");
    let path = root.0.join("history.db");
    Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE history(text)")
        .unwrap();
    let wal = super::sibling(&path, "-wal");
    fs::write(&wal, b"unavailable WAL").unwrap();
    let error = super::sqlite::open_readonly(&path).unwrap_err();
    assert_eq!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy)
    );
    assert!(!super::sibling(&path, "-shm").exists());
    assert_eq!(fs::read(wal).unwrap(), b"unavailable WAL");
}

type StepRow = (i64, i64, i64, Vec<u8>, Option<Vec<u8>>);
type SummaryRow<'a> = (
    &'a str,
    &'a str,
    &'a str,
    &'a str,
    &'a str,
    &'a str,
    Vec<u8>,
);

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("arco-agstore-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (u64, u128)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap().flatten() {
            let m = e.metadata().unwrap();
            if m.is_dir() {
                stack.push(e.path());
            } else {
                let t = m
                    .modified()
                    .unwrap()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos();
                out.insert(e.path(), (m.len(), t));
            }
        }
    }
    out
}

fn meta(ts: i64) -> Enc {
    Enc::new().ts(1, ts)
}

fn step(kind: u64, status: u64, meta: Enc, field: u32, body: Enc) -> Vec<u8> {
    Enc::new()
        .uint(1, kind)
        .uint(4, status)
        .msg(5, meta)
        .msg(field, body)
        .build()
}

fn call(id: &str, name: &str, args: &str) -> Enc {
    Enc::new().str(1, id).str(2, name).str(3, args)
}

fn create_conversation(path: &Path, workspace: Option<&str>, steps: &[StepRow]) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "journal_mode", "wal").unwrap();
    conn.execute_batch(
        "CREATE TABLE trajectory_meta (trajectory_id text, cascade_id text, trajectory_type integer, source integer, PRIMARY KEY (trajectory_id));
         CREATE TABLE steps (idx integer, step_type integer NOT NULL DEFAULT 0, status integer NOT NULL DEFAULT 0,
            has_subtrajectory numeric NOT NULL DEFAULT false, metadata blob, error_details blob, permissions blob,
            task_details blob, render_info blob, step_payload blob, step_format integer NOT NULL DEFAULT 0, PRIMARY KEY (idx));
         CREATE TABLE trajectory_metadata_blob (id text DEFAULT 'main', data blob, PRIMARY KEY (id));",
    )
    .unwrap();
    let mut blob = Enc::new().ts(2, T0);
    if let Some(w) = workspace {
        blob = blob.msg(1, Enc::new().str(1, w));
    }
    conn.execute(
        "INSERT INTO trajectory_metadata_blob VALUES ('main', ?1)",
        [blob.build()],
    )
    .unwrap();
    for (idx, kind, status, payload, error) in steps {
        let metadata = crate::wire::Msg(payload).bytes(5).map(<[u8]>::to_vec);
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, metadata, step_payload, error_details) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![idx, kind, status, metadata, payload, error],
        )
        .unwrap();
    }
    conn
}

fn create_summaries(root: &Path, rows: &[SummaryRow], parents: &[(&str, &str)]) {
    let conn = Connection::open(root.join("conversation_summaries.db")).unwrap();
    conn.pragma_update(None, "journal_mode", "wal").unwrap();
    conn.execute_batch(
        "CREATE TABLE conversation_summaries (conversation_id text, title text NOT NULL DEFAULT '', preview text NOT NULL DEFAULT '',
            step_count integer NOT NULL DEFAULT 0, last_modified_time datetime NOT NULL, workspace_uris text NOT NULL,
            status text NOT NULL DEFAULT '', source text NOT NULL DEFAULT '', project_id text NOT NULL DEFAULT '',
            agent_name text NOT NULL DEFAULT '', parent_conversation_id text NOT NULL DEFAULT '', nesting_depth integer NOT NULL DEFAULT 0,
            app_data_dir text NOT NULL DEFAULT '', raw_summary blob, PRIMARY KEY (conversation_id));
         CREATE TABLE conversation_parents (conversation_id TEXT PRIMARY KEY, parent_id TEXT NOT NULL) WITHOUT ROWID;",
    )
    .unwrap();
    for (id, title, preview, modified, workspaces, app_dir, raw) in rows {
        conn.execute(
            "INSERT INTO conversation_summaries (conversation_id, title, preview, last_modified_time, workspace_uris, app_data_dir, raw_summary)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, title, preview, modified, workspaces, app_dir, raw],
        )
        .unwrap();
    }
    for (id, parent) in parents {
        conn.execute(
            "INSERT INTO conversation_parents VALUES (?1, ?2)",
            [id, parent],
        )
        .unwrap();
    }
}

fn user_step(idx: i64, text: &str) -> StepRow {
    let body = Enc::new().str(2, text).msg(3, Enc::new().str(1, text));
    (
        idx,
        14,
        3,
        step(14, 3, meta(T0 + idx * 1000), 19, body),
        None,
    )
}

fn desktop_store() -> (TempDir, Store) {
    let tmp = TempDir::new("desktop");
    let root = tmp.0.join("antigravity");
    populate_desktop_store(&root);
    let conversations = root.join("conversations");
    drop(create_conversation(
        &conversations.join("aaaa-1.db"),
        None,
        &[user_step(0, "hello")],
    ));
    drop(create_conversation(
        &conversations.join("bbbb-2.db"),
        None,
        &[],
    ));
    drop(create_conversation(
        &conversations.join("dddd-4.db"),
        Some("file:///home/u/other"),
        &[user_step(0, "orphan first line\nsecond")],
    ));
    (tmp, Store::open(root))
}

fn populate_desktop_store(root: &Path) {
    fs::create_dir_all(root.join("conversations")).unwrap();
    create_summaries(
        root,
        &[
            (
                "aaaa-1",
                "First task",
                "Do the thing",
                "2026-01-02 03:04:05.5+00:00",
                r#"["file:///d%3A/Work/proj"]"#,
                "antigravity",
                Vec::new(),
            ),
            (
                "bbbb-2",
                "",
                "",
                "2026-01-03 00:00:00+00:00",
                "",
                "antigravity",
                Enc::new()
                    .ts(7, T0)
                    .msg(
                        17,
                        Enc::new().msg(8, Enc::new().str(1, "browser").str(2, "Page Checker")),
                    )
                    .build(),
            ),
            (
                "cccc-3",
                "Lives elsewhere",
                "",
                "2026-01-04 00:00:00+00:00",
                "",
                "antigravity-cli",
                Vec::new(),
            ),
        ],
        &[("bbbb-2", "aaaa-1")],
    );
}

#[test]
fn lists_desktop_conversations_newest_first() {
    let (tmp, store) = desktop_store();
    let before = snapshot(&tmp.0);
    let list = store.list().unwrap();
    assert_eq!(snapshot(&tmp.0), before, "listing must not touch any file");

    let ids: Vec<&str> = list.iter().map(|r| r.native_id.as_str()).collect();
    assert_eq!(
        ids,
        ["dddd-4", "bbbb-2", "aaaa-1"],
        "cccc-3 has no file in this store"
    );
    let first = list.iter().find(|r| r.native_id == "aaaa-1").unwrap();
    assert_eq!(first.title, "First task");
    assert_eq!(first.preview.as_deref(), Some("Do the thing"));
    assert_eq!(first.updated_at, 1_767_323_045_500);
    if cfg!(windows) {
        assert_eq!(first.cwd, Some(PathBuf::from(r"D:\Work\proj")));
    }
    assert_eq!(first.source, ThreadSource::Desktop);
    assert!(!first.resumable);
    assert_eq!(first.origin.as_deref(), Some("antigravity"));

    let sub = list.iter().find(|r| r.native_id == "bbbb-2").unwrap();
    assert_eq!(sub.title, "Page Checker");
    assert_eq!(sub.parent_native_id.as_deref(), Some("aaaa-1"));
    assert_eq!(sub.created_at, Some(T0));

    let orphan = list.iter().find(|r| r.native_id == "dddd-4").unwrap();
    assert_eq!(orphan.title, "orphan first line");
    assert_eq!(orphan.cwd, Some(PathBuf::from("/home/u/other")));
    assert_eq!(orphan.created_at, Some(T0));
}

#[test]
fn cli_store_source_comes_from_the_cli_logs() {
    let tmp = TempDir::new("cli");
    let root = tmp.0.join("antigravity-cli");
    fs::create_dir_all(root.join("conversations")).unwrap();
    fs::create_dir_all(root.join("log")).unwrap();
    fs::write(root.join("log/cli-1.log"), "I printmode.go:1] Print mode: start\nI server.go:1] Created conversation 1111-a (backend=X)\n").unwrap();
    fs::write(
        root.join("log/acp-server-2.log"),
        "I server.go:1] Created conversation 2222-b (backend=X)\n",
    )
    .unwrap();
    for id in ["1111-a", "2222-b", "3333-c"] {
        drop(create_conversation(
            &root.join(format!("conversations/{id}.db")),
            None,
            &[user_step(0, id)],
        ));
    }
    let list = Store::open(&root).list().unwrap();
    let by_id = |id: &str| list.iter().find(|r| r.native_id == id).unwrap();
    assert_eq!(by_id("1111-a").source, ThreadSource::Exec);
    assert_eq!(
        by_id("1111-a").origin.as_deref(),
        Some("antigravity-cli print")
    );
    assert_eq!(by_id("2222-b").source, ThreadSource::Cli);
    assert_eq!(
        by_id("2222-b").origin.as_deref(),
        Some("antigravity-cli acp")
    );
    assert_eq!(by_id("3333-c").source, ThreadSource::Cli);
}

#[test]
fn only_anonymous_empty_acp_conversations_are_internal_until_the_first_step() {
    let tmp = TempDir::new("acp-empty");
    let root = tmp.0.join("antigravity-cli");
    let dir = root.join("conversations");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(root.join("log")).unwrap();
    let ids = ["a1", "a2", "a3", "a4", "a5", "a6", "a7", "a8"];
    let mut log = String::new();
    for id in ids {
        log.push_str(&format!("Created conversation {id}\n"));
    }
    fs::write(root.join("log/acp-server-1.log"), log).unwrap();
    for id in ["a1", "a2", "a3", "a4", "a5", "a6", "b1"] {
        drop(create_conversation(
            &dir.join(format!("{id}.db")),
            None,
            &[],
        ));
    }
    create_summaries(
        &root,
        &[
            ("a2", "Untitled conversation", "", "", "", "", vec![]),
            ("a3", "", "preview", "", "", "", vec![]),
            ("a4", "", "", "", "", "", vec![]),
            (
                "a5",
                "",
                "",
                "",
                "",
                "",
                Enc::new()
                    .msg(17, Enc::new().msg(8, Enc::new().str(2, "Reviewer")))
                    .build(),
            ),
        ],
        &[("a4", "a2")],
    );
    check_first_prompt(dir, root)
}

fn check_first_prompt(dir: PathBuf, root: PathBuf) {
    // A step that has no decodable user input is still a step.
    Connection::open(dir.join("a6.db"))
        .unwrap()
        .execute("INSERT INTO steps (idx, step_type) VALUES (0, 14)", [])
        .unwrap();
    Connection::open(dir.join("a7.db"))
        .unwrap()
        .execute_batch("CREATE TABLE trajectory_meta (trajectory_id text)")
        .unwrap();
    fs::write(dir.join("a8.db"), b"not a database").unwrap();

    let store = Store::open(&root);
    let before = snapshot(&root);
    let list = store.list().unwrap();
    assert_eq!(snapshot(&root), before);
    assert_eq!(list.len(), 9);
    for record in list {
        assert_eq!(record.internal, record.native_id == "a1", "{record:?}");
    }
    let step = user_step(0, "First prompt");
    Connection::open(dir.join("a1.db"))
        .unwrap()
        .execute(
            "INSERT INTO steps (idx, step_type, status, step_payload) VALUES (?1, ?2, ?3, ?4)",
            params![step.0, step.1, step.2, step.3],
        )
        .unwrap();
    let started = store
        .list()
        .unwrap()
        .into_iter()
        .find(|r| r.native_id == "a1")
        .unwrap();
    assert!(!started.internal);
    assert_eq!(started.title, "First prompt");
}

#[path = "store_tests/listing.rs"]
mod listing;
#[path = "store_tests/projection.rs"]
mod projection;
#[path = "store_tests/recovery.rs"]
mod recovery;
