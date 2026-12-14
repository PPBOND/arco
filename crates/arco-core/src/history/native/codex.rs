use std::{borrow::Cow, collections::HashSet, io::Read};

use arco_agent_api::{ItemDraft, Transcript, codex_internal_source, codex_web_source};
use arco_proto::{
    ContentBlock, Item, ItemKind, StopReason, ThreadUsage, TokenUsage, ToolCall, ToolContent,
    ToolKind, ToolStatus, rpc::ThreadItemsResult,
};
use arco_store_antigravity::sqlite::open_readonly_cancellable;
use rusqlite::{Connection, OptionalExtension, Row};
use serde_json::json;

use super::*;
use crate::history::record_mark;

fn open_readonly(path: &Path) -> rusqlite::Result<Connection> {
    open_readonly_cancellable(path, arco_agent_api::blocking::cancelled)
}

/// Only the native state table authorizes resuming a thread in another profile.
pub(crate) fn thread_home(roots: &[PathBuf], id: &str) -> Result<Option<PathBuf>> {
    for (index, root) in roots.iter().enumerate() {
        arco_agent_api::blocking::check()?;
        let Some(path) = databases(root)?.state else {
            continue;
        };
        let connection = open_readonly(&path).map_err(internal)?;
        let source = connection
            .query_row("SELECT source FROM threads WHERE id=?1", [id], |row| {
                row.get::<_, String>(0)
            })
            .optional()
            .map_err(internal)?;
        if let Some(source) = source {
            let value = serde_json::from_str(&source).unwrap_or(Value::String(source));
            if !codex_web_source(&value) {
                return Ok((index != 0).then(|| root.clone()));
            }
        }
    }
    Err(internal(
        "Codex could not locate the conversation in its configured profiles",
    ))
}

pub(super) fn inventory(root: &Path, profile: bool) -> Result<Inventory> {
    arco_agent_api::blocking::check()?;
    let mut inventory = Inventory::default();
    for (folder, archived) in [("sessions", false), ("archived_sessions", true)] {
        let mut by_id: HashMap<String, Vec<PathBuf>> = HashMap::new();
        visit_rollouts(&root.join(folder), |id, path| {
            by_id.entry(id.to_owned()).or_default().push(path);
        })?;
        for (id, mut parts) in by_id {
            arco_agent_api::blocking::check()?;
            parts.sort_unstable();
            let Some(first) = file_mark(&parts[0]) else {
                continue;
            };
            let mut mark = first.clone();
            for path in &parts[1..] {
                if let Some(part) = file_mark(path) {
                    mark.push_str(&part);
                }
            }
            mark.push_str(":source");
            if parts
                .iter()
                .any(|path| path.extension().is_some_and(|ext| ext == "zst"))
            {
                mark.push_str(":compressed");
            }
            insert_marked_file(&mut inventory.files, id, parts, &first, mark, archived);
        }
    }
    let mut web_ids = HashSet::new();
    let db = databases(root)?;
    if let Some(path) = db.state {
        match read_state(
            &path,
            &mut inventory.files,
            &mut web_ids,
            profile.then_some(root),
        ) {
            Ok(()) => inventory.authoritative = true,
            Err(error) => inventory
                .errors
                .push(format!("{}: {error}", path.display())),
        }
    }
    if let Some(path) = db.history
        && let Err(error) = read_projection_inventory(&path, &mut inventory.files)
    {
        inventory
            .errors
            .push(format!("{}: {error}", path.display()));
    }
    for name in ["codex.db", "codex-dev.db"] {
        let path = root.join("sqlite").join(name);
        if path.is_file()
            && let Err(error) = read_catalog(&path, &mut inventory.files)
        {
            inventory
                .errors
                .push(format!("{}: {error}", path.display()));
        }
    }
    inventory.files.retain(|id, _| !web_ids.contains(id));
    for file in inventory.files.values_mut() {
        if file.record.as_ref().is_none_or(|record| {
            record.resumable || record.origin.as_deref() == Some("history projection")
        }) {
            file.mark.push_str(":spawn-activity");
        }
    }
    Ok(inventory)
}

fn read_state(
    path: &Path,
    files: &mut HashMap<String, NativeFile>,
    web_ids: &mut HashSet<String>,
    profile_root: Option<&Path>,
) -> Result<()> {
    let conn = open_readonly(path).map_err(internal)?;
    let mut stmt = conn.prepare("SELECT * FROM threads").map_err(internal)?;
    let mut rows = stmt.query([]).map_err(internal)?;
    while let Some(row) = rows.next().map_err(internal)? {
        arco_agent_api::blocking::check()?;
        let id: String = row.get("id").map_err(internal)?;
        let source: String = row.get("source").map_err(internal)?;
        let src = serde_json::from_str(&source).unwrap_or(Value::String(source));
        if codex_web_source(&src) {
            web_ids.insert(id);
            continue;
        }
        let title = column(row, "name").or_else(|| column(row, "title"));
        let preview = column(row, "preview").or_else(|| column(row, "first_user_message"));
        let archived = row.get::<_, bool>("archived").unwrap_or_default();
        let rollout = column(row, "rollout_path").map(PathBuf::from);
        let origin = column(row, "originator");
        let parent = column(row, "attached_thread_parent_id").or_else(|| parent(&src));
        let record = SessionRecord {
            native_id: id.clone(),
            title: title
                .or_else(|| preview.clone())
                .unwrap_or_else(|| "Codex thread".into()),
            preview,
            cwd: column(row, "cwd").map(PathBuf::from),
            created_at: times(row, "created_at_ms", "created_at"),
            updated_at: times(row, "updated_at_ms", "updated_at").unwrap_or_default(),
            source: source_kind(&src, origin.as_deref()),
            origin: origin.or_else(|| src.as_str().map(str::to_owned)),
            model: column(row, "model"),
            resumable: true,
            parent_native_id: parent,
            internal: codex_internal_source(&src),
        }
        .classify("codex");
        let file = files.remove(&id);
        let (mut paths, disk_mark) = file.map(|file| (file.paths, file.mark)).unwrap_or_default();
        if paths.is_empty() {
            paths.extend(rollout.filter(|path| valid_state_rollout(path, &id, profile_root)));
        }
        let stamp = paths
            .first()
            .and_then(|path| file_mark(path))
            .unwrap_or_default();
        let mark = format!("{archived}{}{disk_mark}{stamp}", record_mark(&record));
        files.insert(
            id,
            NativeFile {
                record: Some(record),
                paths,
                mark,
                archived,
            },
        );
    }
    Ok(())
}

fn read_projection_inventory(path: &Path, files: &mut HashMap<String, NativeFile>) -> Result<()> {
    let conn = open_readonly(path).map_err(internal)?;
    let mut missing = HashMap::new();
    let mut stmt = conn
        .prepare("SELECT thread_id, next_rollout_ordinal FROM thread_history_projection_state")
        .map_err(internal)?;
    let mut rows = stmt.query([]).map_err(internal)?;
    while let Some(row) = rows.next().map_err(internal)? {
        arco_agent_api::blocking::check()?;
        let id: String = row.get(0).map_err(internal)?;
        let ordinal: i64 = row.get(1).map_err(internal)?;
        if let Some(file) = files.get_mut(&id) {
            if file.paths.is_empty() {
                file.mark.push_str(&format!(":{}", path.display()));
            }
            file.mark.push_str(&format!(":{ordinal}"));
        } else {
            missing.insert(id, ordinal);
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    // Older stores can lack a thread_id index. Aggregate missing spans in one pass.
    let ids = serde_json::to_string(&missing).map_err(internal)?;
    let mut spans = conn
        .prepare(
            "SELECT thread_id, min(started_at), max(coalesce(completed_at, started_at))
             FROM thread_turns WHERE thread_id IN (SELECT key FROM json_each(?1))
             GROUP BY thread_id",
        )
        .map_err(internal)?;
    let mut rows = spans.query([ids]).map_err(internal)?;
    while let Some(row) = rows.next().map_err(internal)? {
        arco_agent_api::blocking::check()?;
        let id: String = row.get(0).map_err(internal)?;
        let Some(ordinal) = missing.remove(&id) else {
            continue;
        };
        let updated = row
            .get::<_, Option<i64>>(2)
            .map_err(internal)?
            .unwrap_or_default();
        let mut record = blank_at(id.clone(), updated, "Codex thread");
        record.created_at = row.get(1).map_err(internal)?;
        record.origin = Some("history projection".into());
        files.insert(
            id,
            NativeFile {
                record: Some(record.classify("codex")),
                mark: format!("projection:{}:{ordinal}", path.display()),
                archived: false,
                paths: Vec::new(),
            },
        );
    }
    Ok(())
}

fn read_catalog(path: &Path, files: &mut HashMap<String, NativeFile>) -> Result<()> {
    let conn = open_readonly(path).map_err(internal)?;
    let exists = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='local_thread_catalog')",
            [],
            |row| row.get::<_, bool>(0),
        )
        .map_err(internal)?;
    if !exists {
        return Ok(());
    }
    let mut stmt = conn
        .prepare(
            "SELECT thread_id, display_title, source_created_at, source_updated_at, cwd
             FROM local_thread_catalog
             WHERE missing_candidate=0 AND host_id='local' AND source_kind != 'chatgpt'
             ORDER BY source_updated_at DESC",
        )
        .map_err(internal)?;
    let mut rows = stmt.query([]).map_err(internal)?;
    while let Some(row) = rows.next().map_err(internal)? {
        arco_agent_api::blocking::check()?;
        let id: String = row.get(0).map_err(internal)?;
        if files.contains_key(&id) {
            continue;
        }
        let title: String = row.get(1).map_err(internal)?;
        let created: f64 = row.get(2).map_err(internal)?;
        let updated: f64 = row.get(3).map_err(internal)?;
        let raw_cwd: Option<String> = row.get(4).map_err(internal)?;
        let record = SessionRecord {
            native_id: id.clone(),
            title,
            preview: None,
            cwd: raw_cwd.map(PathBuf::from),
            created_at: Some((created * 1000.0) as i64),
            updated_at: (updated * 1000.0) as i64,
            source: ThreadSource::Desktop,
            origin: Some("Codex desktop catalog (local)".into()),
            model: None,
            resumable: false,
            parent_native_id: None,
            internal: false,
        }
        .classify("codex");
        files.insert(
            id,
            NativeFile {
                mark: record_mark(&record),
                record: Some(record),
                paths: Vec::new(),
                archived: false,
            },
        );
    }
    Ok(())
}

#[derive(Default)]
struct Databases {
    state: Option<PathBuf>,
    history: Option<PathBuf>,
}

fn databases(root: &Path) -> Result<Databases> {
    arco_agent_api::blocking::check()?;
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Databases::default());
        }
        Err(error) => return Err(internal(error)),
    };
    let mut state = None;
    let mut history = None;
    for entry in entries {
        arco_agent_api::blocking::check()?;
        let entry = entry.map_err(internal)?;
        let name = entry.file_name();
        let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".sqlite")) else {
            continue;
        };
        let Some((prefix, version)) = stem.rsplit_once('_') else {
            continue;
        };
        let slot = match prefix {
            "state" => &mut state,
            "thread_history" => &mut history,
            _ => continue,
        };
        if let Ok(version) = version.parse::<u64>() {
            let candidate = (version, entry.path());
            if slot.as_ref().is_none_or(|current| current < &candidate) {
                *slot = Some(candidate);
            }
        }
    }
    Ok(Databases {
        state: state.map(|(_, path)| path),
        history: history.map(|(_, path)| path),
    })
}

fn column(row: &Row<'_>, name: &str) -> Option<String> {
    row.get::<_, Option<String>>(name)
        .ok()
        .flatten()
        .filter(|value| !value.trim().is_empty())
}

fn times(row: &Row<'_>, ms: &str, seconds: &str) -> Option<i64> {
    row.get::<_, Option<i64>>(ms).ok().flatten().or_else(|| {
        row.get::<_, i64>(seconds)
            .ok()
            .map(|seconds| seconds.saturating_mul(1000))
    })
}

fn visit_rollouts(dir: &Path, mut visit: impl FnMut(&str, PathBuf)) -> Result<()> {
    let mut dirs = vec![dir.to_owned()];
    while let Some(dir) = dirs.pop() {
        arco_agent_api::blocking::check()?;
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(internal(error)),
        };
        for entry in entries {
            arco_agent_api::blocking::check()?;
            let entry = entry.map_err(internal)?;
            let kind = entry.file_type().map_err(internal)?;
            if kind.is_dir() {
                dirs.push(entry.path());
            } else if kind.is_file() {
                let name = entry.file_name();
                if let Some(id) = rollout_id(Path::new(&name)) {
                    visit(id, entry.path());
                }
            }
        }
    }
    Ok(())
}

fn rollout_id(path: &Path) -> Option<&str> {
    let name = path.file_name()?.to_str()?.strip_prefix("rollout-")?;
    let name = name
        .strip_suffix(".jsonl.zst")
        .or_else(|| name.strip_suffix(".jsonl"))?;
    name.get(20..56).filter(|id| uuid(id))
}

pub(super) fn rollout_record(parts: &[PathBuf], id: String) -> Result<Option<SessionRecord>> {
    let mut record = blank(id, &parts[0], "Codex thread");
    record.resumable = true;
    for row in json_lines::<Value>(&parts[0])?.take(64) {
        let row = row?;
        let payload = &row["payload"];
        match row["type"].as_str() {
            Some("session_meta") => {
                if codex_web_source(&payload["source"]) {
                    return Ok(None);
                }
                record.origin = string(payload, "originator");
                record.source = source_kind(&payload["source"], record.origin.as_deref());
                record.internal = codex_internal_source(&payload["source"]);
                record.parent_native_id = parent(&payload["source"]);
                record.created_at =
                    timestamp(&payload["timestamp"]).or_else(|| timestamp(&row["timestamp"]));
                record.cwd = string(payload, "cwd").map(PathBuf::from);
            }
            Some("event_msg") if payload["type"] == "user_message" => {
                record.preview = first_text(&payload["message"]);
                if let Some(preview) = &record.preview {
                    record.title = preview
                        .lines()
                        .next()
                        .unwrap_or(preview)
                        .chars()
                        .take(100)
                        .collect();
                }
                break;
            }
            _ => {}
        }
    }
    let mut latest = record.created_at;
    let mut modified = record.updated_at;
    for path in parts {
        arco_agent_api::blocking::check()?;
        modified = modified.max(modified_ms(path));
        for row in json_lines::<RolloutTimestamp>(path)? {
            arco_agent_api::blocking::check()?;
            let row = row?;
            latest = latest.max(row.timestamp.as_deref().and_then(timestamp_text));
        }
    }
    record.updated_at = latest.unwrap_or(modified);
    Ok(Some(record.classify("codex")))
}

#[derive(serde::Deserialize)]
struct RolloutTimestamp {
    timestamp: Option<String>,
}

fn source_kind(source: &Value, origin: Option<&str>) -> ThreadSource {
    match (
        source.as_str(),
        origin.unwrap_or_default().to_ascii_lowercase().as_str(),
    ) {
        // Threads started under a former name keep that client name in Codex's store.
        (_, "arco" | "verre" | "vetro") => ThreadSource::Arco,
        (Some("exec"), _) | (_, "codex_exec") => ThreadSource::Exec,
        (
            _,
            "codex desktop" | "codex_desktop" | "codex_app" | "codex app" | "codex_work_desktop",
        ) => ThreadSource::Desktop,
        (Some("cli"), _) | (_, "codex_cli_rs") => ThreadSource::Cli,
        (Some("vscode"), _) | (_, "codex_vscode") => ThreadSource::Ide,
        _ => ThreadSource::Unknown,
    }
}

fn parent(source: &Value) -> Option<String> {
    string(&source["subagent"]["thread_spawn"], "parent_thread_id")
        .or_else(|| string(&source["subAgent"]["threadSpawn"], "parentThreadId"))
}

fn json_lines<Record: serde::de::DeserializeOwned>(
    path: &Path,
) -> Result<impl Iterator<Item = Result<Record>>> {
    let file = File::open(path).map_err(internal)?;
    let reader: Box<dyn Read> = if path.extension().is_some_and(|ext| ext == "zst") {
        Box::new(zstd::Decoder::new(file).map_err(internal)?)
    } else {
        Box::new(file)
    };
    Ok(BufReader::new(arco_agent_api::blocking::Reader(reader))
        .split(b'\n')
        .filter_map(|line| {
            if let Err(error) = arco_agent_api::blocking::check() {
                return Some(Err(error));
            }
            match line {
                Ok(line) => serde_json::from_slice::<Record>(&line).ok().map(Ok),
                Err(error) => Some(Err(internal(error))),
            }
        }))
}

fn valid_rollout(path: &Path, id: &str) -> bool {
    rollout_id(path) == Some(id) && path.symlink_metadata().is_ok_and(|meta| meta.is_file())
}

// A copied state DB may still point to a rollout in the original account. Resolve only
// the fallback paths from that table, never every file from a directory scan.
fn valid_state_rollout(path: &Path, id: &str, profile_root: Option<&Path>) -> bool {
    let Some(root) = profile_root else {
        return valid_rollout(path, id);
    };
    valid_rollout(path, id)
        && root
            .canonicalize()
            .is_ok_and(|root| path.canonicalize().is_ok_and(|path| path.starts_with(root)))
}

fn rollout_parts(root: &Path, id: &str, cached: Option<Vec<PathBuf>>) -> Result<Vec<PathBuf>> {
    let mut parts = if let Some(parts) =
        cached.filter(|parts| parts.iter().all(|path| valid_rollout(path, id)))
    {
        parts
    } else {
        let mut parts = Vec::new();
        for folder in ["sessions", "archived_sessions"] {
            visit_rollouts(&root.join(folder), |candidate, path| {
                if candidate == id {
                    parts.push(path);
                }
            })?;
        }
        parts
    };
    if parts.len() > 1 {
        parts.sort_unstable();
    }
    Ok(parts)
}

pub(in crate::history) fn usage(
    root: &Path,
    id: &str,
    cached: Option<Vec<PathBuf>>,
    profile: bool,
) -> Result<ThreadUsage> {
    let known_empty = cached.as_ref().is_some_and(Vec::is_empty);
    let mut parts = rollout_parts(root, id, cached)?;
    if parts.is_empty() && !known_empty {
        parts.extend(state_rollout(root, id, profile)?);
    }
    Ok(read_rollouts(&parts, id, false)?.usage)
}

pub(in crate::history) fn fallback(
    root: &Path,
    id: &str,
    cached: Option<Vec<PathBuf>>,
    profile: bool,
) -> Result<Option<Transcript>> {
    let known_empty = cached.as_ref().is_some_and(Vec::is_empty);
    let mut parts = rollout_parts(root, id, cached)?;
    let compressed = parts
        .iter()
        .any(|path| path.extension().is_some_and(|ext| ext == "zst"));
    let rollout = if compressed {
        let transcript = read_rollouts(&parts, id, true)?;
        if transcript
            .items
            .iter()
            .any(|item| !matches!(item.kind, ItemKind::TurnEnd { .. }))
        {
            return Ok(Some(transcript));
        }
        Some(transcript)
    } else {
        None
    };
    let mut projection_error = None;
    let mut projection = None;
    if let Some(path) = databases(root)?.history {
        match open_readonly(&path)
            .map_err(internal)
            .and_then(|conn| read_projection(&conn, id))
        {
            Ok(transcript) if !transcript.items.is_empty() => projection = Some(transcript),
            Ok(_) => {}
            Err(error) => projection_error = Some(error),
        }
    }
    let rollout = rollout.map_or_else(
        || {
            if parts.is_empty() && !known_empty {
                parts.extend(state_rollout(root, id, profile)?);
            }
            let last_turn = projection
                .as_ref()
                .and_then(|p| p.items.last())
                .and_then(|i| i.turn_id.as_deref());
            read_rollouts_for_projection(&parts, id, projection.is_none(), last_turn)
        },
        Ok,
    );
    arco_agent_api::blocking::check()?;
    if let Some(mut transcript) = projection {
        if let Ok(mut rollout) = rollout {
            transcript.usage = rollout.usage;
            // A compressed rollout can already contain the matching terminal item.
            if let Some(end) = rollout.items.pop()
                && matches!(end.kind, ItemKind::TurnEnd { .. })
                && end.turn_id.is_some()
                && transcript
                    .items
                    .last()
                    .is_some_and(|tail| tail.turn_id == end.turn_id)
            {
                transcript.items.push(end);
            }
        }
        return Ok(Some(transcript));
    }
    let transcript = rollout?;
    if !transcript.items.is_empty() || transcript.usage != ThreadUsage::default() {
        return Ok(Some(transcript));
    }
    projection_error.map_or(Ok(None), Err)
}

mod cache;
pub(crate) use cache::ProjectionCache;

fn read_projection_page(
    conn: &Connection,
    id: &str,
    before: u64,
    limit: usize,
    defer: bool,
) -> Result<ThreadItemsResult> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT item_json, turn_id, coalesce(started_at_ms,created_at_ms), completed_at_ms,
                    rollout_ordinal
             FROM thread_items
             WHERE thread_id=?1 AND rollout_ordinal >= 0 AND rollout_ordinal < ?2
             ORDER BY rollout_ordinal DESC",
        )
        .map_err(internal)?;
    let before = i64::try_from(before.saturating_sub(1)).unwrap_or(i64::MAX);
    let mut rows = stmt
        .query(rusqlite::params![id, before])
        .map_err(internal)?;
    let mut items = Vec::with_capacity(limit);
    let mut has_more = false;
    while let Some(row) = rows.next().map_err(internal)? {
        arco_agent_api::blocking::check()?;
        let Some(draft) = projection_item(row, defer)? else {
            continue;
        };
        if items.len() == limit {
            has_more = true;
            break;
        }
        let ordinal = u64::try_from(row.get::<_, i64>(4).map_err(internal)?).map_err(internal)? + 1;
        items.push(Item {
            id: draft.id,
            ordinal,
            ts: draft.ts,
            turn_id: draft.turn_id,
            kind: draft.kind,
        });
    }
    items.reverse();
    Ok(ThreadItemsResult { items, has_more })
}

#[derive(serde::Deserialize)]
struct SearchHeader<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow)]
    id: Cow<'a, str>,
    #[serde(borrow, default)]
    text: Cow<'a, str>,
}

fn state_rollout(root: &Path, id: &str, profile: bool) -> Result<Option<PathBuf>> {
    let Some(path) = databases(root)?.state else {
        return Ok(None);
    };
    let conn = open_readonly(&path).map_err(internal)?;
    let path = conn
        .query_row(
            "SELECT rollout_path FROM threads WHERE id=?1",
            [id],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(internal)?
        .map(PathBuf::from);
    Ok(path.filter(|path| valid_state_rollout(path, id, profile.then_some(root))))
}

#[derive(serde::Deserialize)]
struct UsageEvent {
    r#type: String,
    payload: UsagePayload,
}

#[derive(serde::Deserialize)]
struct UsagePayload {
    r#type: String,
    #[serde(default)]
    info: Value,
    turn_id: Option<String>,
    duration_ms: Option<u64>,
}

// Both history readers already walk the same events. Track one turn alongside
// that pass so reopening a thread never needs a second scan or a wall clock.
#[derive(Default)]
struct RolloutMeter {
    usage: ThreadUsage,
    previous: Option<u64>,
    active: Option<(String, u64)>,
}

impl RolloutMeter {
    // Returns true only when the event supplied a new usage snapshot.
    fn observe(&mut self, kind: &str, turn: Option<&str>, ms: Option<u64>, info: &Value) -> bool {
        match kind {
            "task_started" | "turn_started" => {
                self.usage.output_speed = None;
                self.active = turn
                    .zip(self.previous.take())
                    .map(|(id, count)| (id.to_owned(), count));
            }
            "token_count" => {
                let Some(mut snapshot) = rollout_usage(info) else {
                    return false;
                };
                let count = snapshot.total.as_ref().and_then(|t| t.output);
                if let Some((id, start)) = &self.active
                    && (turn.is_some_and(|t| t != id)
                        || count.is_none_or(|n| n < self.previous.unwrap_or(*start)))
                {
                    self.active = None;
                }
                if count.is_some() && count == self.previous {
                    snapshot.output_speed = self.usage.output_speed;
                }
                self.previous = count;
                self.usage = snapshot;
                return true;
            }
            "task_complete" | "turn_complete" => {
                let Some((id, start)) = self.active.take() else {
                    return false;
                };
                if Some(id.as_str()) == turn
                    && let Some(ms) = ms.filter(|ms| *ms > 0)
                    && let Some(tokens) = self
                        .previous
                        .and_then(|end| end.checked_sub(start))
                        .filter(|n| *n > 0)
                {
                    self.usage.output_speed = Some(arco_proto::OutputSpeed {
                        tokens,
                        ms,
                        approximate: true,
                        basis: Some(arco_proto::OutputSpeedBasis::TurnAverage),
                        elapsed_micros: ms.checked_mul(1000),
                    });
                }
            }
            "turn_aborted" | "turn_failed" => {
                self.active = None;
                self.usage.output_speed = None;
                self.previous = None;
            }
            _ => {}
        }
        false
    }
}

fn read_rollouts(parts: &[PathBuf], id: &str, include_items: bool) -> Result<Transcript> {
    read_rollouts_for_projection(parts, id, include_items, None)
}

fn read_rollouts_for_projection(
    parts: &[PathBuf],
    id: &str,
    include_items: bool,
    projected_turn: Option<&str>,
) -> Result<Transcript> {
    let mut items: Vec<ItemDraft> = Vec::new();
    let mut positions = HashMap::new();
    let mut meter = RolloutMeter::default();
    let mut turn_usage = None;
    let mut active_turn = None;
    for path in parts {
        arco_agent_api::blocking::check()?;
        if !include_items {
            for event in json_lines::<UsageEvent>(path)? {
                let event = event?;
                if event.r#type == "event_msg" {
                    let payload = event.payload;
                    meter.observe(
                        &payload.r#type,
                        payload.turn_id.as_deref(),
                        payload.duration_ms,
                        &payload.info,
                    );
                    // Reuse the existing usage scan. Only the last projected turn may
                    // receive a marker, and only with an exact, explicit native ID.
                    if let Some(turn) = projected_turn
                        && payload.turn_id.as_deref() == Some(turn)
                    {
                        let reason = match payload.r#type.as_str() {
                            "task_complete" | "turn_complete" => StopReason::EndTurn,
                            "turn_aborted" => StopReason::Cancelled,
                            "turn_failed" => StopReason::Error,
                            _ => continue,
                        };
                        items.clear();
                        items.push(ItemDraft::turn_end(
                            turn,
                            reason,
                            None,
                            payload.duration_ms,
                            None,
                        ));
                    }
                }
            }
            continue;
        }
        let part = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        for (index, row) in json_lines::<Value>(path)?.enumerate() {
            arco_agent_api::blocking::check()?;
            let row = row?;
            let payload = &row["payload"];
            if row["type"] == "event_msg"
                && let Some(kind) = payload["type"].as_str()
            {
                let counted = meter.observe(
                    kind,
                    payload["turn_id"].as_str(),
                    payload["duration_ms"].as_u64(),
                    &payload["info"],
                );
                if kind == "token_count" {
                    if counted {
                        turn_usage.clone_from(&meter.usage.last_turn);
                    }
                    continue;
                }
            }
            if row["type"] == "turn_context" {
                if let Some(turn_id) = string(payload, "turn_id") {
                    active_turn = Some(turn_id);
                }
                continue;
            }
            let ts = timestamp(&row["timestamp"]);
            let kind = match payload["type"].as_str() {
                Some("task_started" | "turn_started") if row["type"] == "event_msg" => {
                    active_turn = string(payload, "turn_id");
                    turn_usage = None;
                    continue;
                }
                Some("task_complete" | "turn_complete") if row["type"] == "event_msg" => {
                    let previous = active_turn.take();
                    if let Some(turn) = string(payload, "turn_id").or(previous) {
                        let item = ItemDraft::turn_end(
                            &turn,
                            StopReason::EndTurn,
                            ts,
                            payload["duration_ms"].as_u64(),
                            turn_usage.take(),
                        );
                        upsert_rollout_item(&mut items, &mut positions, item);
                    } else {
                        arco_agent_api::drift::report(
                            "codex",
                            "rollout task_complete",
                            Some("missing-turn-id"),
                        );
                    }
                    continue;
                }
                Some("turn_aborted" | "turn_failed") if row["type"] == "event_msg" => {
                    let previous = active_turn.take();
                    if let Some(turn) = string(payload, "turn_id").or(previous) {
                        let item = ItemDraft::turn_end(
                            &turn,
                            if payload["type"] == "turn_failed" {
                                StopReason::Error
                            } else {
                                StopReason::Cancelled
                            },
                            ts,
                            payload["duration_ms"].as_u64(),
                            turn_usage.take(),
                        );
                        upsert_rollout_item(&mut items, &mut positions, item);
                    }
                    continue;
                }
                Some("item_started" | "item_completed") if row["type"] == "event_msg" => {
                    if let Some(item) = rollout_item(payload, ts, active_turn.as_deref()) {
                        upsert_rollout_item(&mut items, &mut positions, item);
                    }
                    continue;
                }
                Some("patch_apply_end") if row["type"] == "event_msg" => {
                    if payload["success"] == true
                        && let Some(item) = string(payload, "call_id").and_then(|id| {
                            arco_agent_codex::recorded_file_change(
                                id,
                                string(payload, "turn_id").or_else(|| active_turn.clone()),
                                ts,
                                &payload["changes"],
                            )
                        })
                    {
                        upsert_rollout_item(&mut items, &mut positions, item);
                    }
                    continue;
                }
                Some("user_message") if row["type"] == "event_msg" => ItemKind::UserMessage {
                    content: string(payload, "message")
                        .into_iter()
                        .map(|text| ContentBlock::Text { text })
                        .chain(
                            payload["images"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(Value::as_str)
                                .map(arco_agent_codex::image_content),
                        )
                        .collect(),
                },
                Some("agent_message") if row["type"] == "event_msg" => ItemKind::AgentMessage {
                    text: string(payload, "message").unwrap_or_default(),
                    streaming: false,
                },
                Some("exec_command_begin" | "exec_command_end") => {
                    let Some(id) = string(payload, "call_id") else {
                        continue;
                    };
                    let command = payload["command"]
                        .as_array()
                        .map(|parts| {
                            parts
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .or_else(|| string(payload, "command"));
                    let raw = json!({
                        "id": id, "type": "commandExecution", "command": command,
                        "cwd": payload["cwd"], "aggregatedOutput": payload["aggregated_output"],
                        "exitCode": payload["exit_code"],
                        "status": if payload["type"] == "exec_command_begin" { "inProgress" } else { "completed" },
                    });
                    if let Some(item) = projected_item(
                        raw,
                        ts,
                        string(payload, "turn_id").or_else(|| active_turn.clone()),
                        true,
                    ) {
                        upsert_rollout_item(&mut items, &mut positions, item);
                    }
                    continue;
                }
                _ => continue,
            };
            items.push(ItemDraft {
                id: format!("{id}:{part}:{index}"),
                ts,
                turn_id: string(payload, "turn_id").or_else(|| active_turn.clone()),
                kind,
            });
        }
    }
    arco_agent_api::blocking::check()?;
    Ok(Transcript {
        items,
        usage: meter.usage,
        ..Transcript::default()
    })
}

fn rollout_usage(info: &Value) -> Option<ThreadUsage> {
    let window = info["model_context_window"]
        .as_u64()
        .filter(|window| *window > 0);
    let tokens = |raw: &Value, active_context: bool| {
        let input = raw["input_tokens"].as_u64();
        let output = raw["output_tokens"].as_u64();
        let mut usage = TokenUsage {
            input,
            cached_input: raw["cached_input_tokens"].as_u64(),
            output,
            reasoning: raw["reasoning_output_tokens"].as_u64(),
            context_used: if active_context {
                raw["total_tokens"]
                    .as_u64()
                    .or_else(|| Some(input?.saturating_add(output?)))
            } else {
                None
            },
            context_window: None,
        };
        (usage != TokenUsage::default()).then(|| {
            usage.context_window = window;
            usage
        })
    };
    let last_turn = tokens(&info["last_token_usage"], true);
    let total = tokens(&info["total_token_usage"], false);
    (last_turn.is_some() || total.is_some()).then_some(ThreadUsage {
        last_turn,
        total,
        ..ThreadUsage::default()
    })
}

fn rollout_item(event: &Value, ts: Option<i64>, active_turn: Option<&str>) -> Option<ItemDraft> {
    let item = &event["item"];
    let item_type = item["type"].as_str();
    let Some(native_id) = string(item, "id") else {
        arco_agent_api::drift::report("codex", "rollout item without id", item_type);
        return None;
    };
    let done = event["type"] == "item_completed";
    let turn_id = || string(event, "turn_id").or_else(|| active_turn.map(str::to_owned));
    let mapped = match item_type? {
        "FileChange" | "fileChange" if done && completed_file_change(item) => {
            return arco_agent_codex::recorded_file_change(
                native_id,
                turn_id(),
                ts,
                &item["changes"],
            );
        }
        "UserMessage" if done => json!({
            "id": native_id, "type": "userMessage", "content": item["content"],
        }),
        "AgentMessage" if done => {
            let text = text_blocks(&item["content"]).collect::<Vec<_>>().join("\n");
            json!({ "id": native_id, "type": "agentMessage", "text": text })
        }
        "CommandExecution" => json!({
            "id": native_id, "type": "commandExecution", "command": item["command"],
            "cwd": item["cwd"], "aggregatedOutput": item["aggregated_output"], "exitCode": item["exit_code"],
            "status": if done { item["status"].as_str().unwrap_or("completed") } else { "inProgress" },
            "completedAtMs": if done { ts } else { None },
        }),
        "UserMessage" | "AgentMessage" | "FileChange" | "fileChange" => return None,
        other => {
            arco_agent_api::drift::report("codex", "rollout item", Some(other));
            return None;
        }
    };
    projected_item(mapped, ts, turn_id(), true)
}

fn completed_file_change(item: &Value) -> bool {
    matches!(item["status"].as_str(), None | Some("completed"))
}

fn upsert_rollout_item(
    items: &mut Vec<ItemDraft>,
    positions: &mut HashMap<String, usize>,
    mut item: ItemDraft,
) {
    if let Some(previous) = positions.get(&item.id).map(|index| &mut items[*index]) {
        let ts = item.ts;
        item.ts = previous.ts.or(ts);
        if let ItemKind::ToolCall(tool) = &mut item.kind {
            if let ItemKind::ToolCall(old) = &previous.kind
                && let (
                    Some(ToolContent::Terminal { command, cwd, .. }),
                    Some(ToolContent::Terminal {
                        command: old_command,
                        cwd: old_cwd,
                        ..
                    }),
                ) = (tool.content.first_mut(), old.content.first())
            {
                if command.is_none() {
                    command.clone_from(old_command);
                }
                if cwd.is_none() {
                    cwd.clone_from(old_cwd);
                }
            }
            if tool.status != ToolStatus::InProgress {
                tool.input = Some(json!({ "completedAtMs": ts }));
            }
        }
        *previous = item;
    } else {
        positions.insert(item.id.clone(), items.len());
        items.push(item);
    }
}

fn text_blocks(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part["text"].as_str())
}

fn read_projection(conn: &Connection, id: &str) -> Result<Transcript> {
    // Codex records each item's type in its own column. Types `projected_item` turns into no item
    // (MCP calls, generated images, ...) hold most of a thread's bytes and are left unread; rows
    // without a type yet are parsed as before. The list follows the types `projected_item` maps.
    let typed = conn
        .query_row(
            "SELECT 1 FROM pragma_table_info('thread_items') WHERE name='item_type'",
            [],
            |_| Ok(()),
        )
        .optional()
        .map_err(internal)?
        .is_some();
    let mut stmt = conn
        .prepare(if typed {
            "SELECT item_json, turn_id, coalesce(started_at_ms,created_at_ms), completed_at_ms
         FROM thread_items WHERE thread_id=?1
              AND coalesce(item_type, '') IN ('userMessage', 'agentMessage', 'reasoning',
                  'subAgentActivity', 'commandExecution', 'collabAgentToolCall', 'fileChange',
                  'FileChange', '')
         ORDER BY rollout_ordinal"
        } else {
            "SELECT item_json, turn_id, coalesce(started_at_ms,created_at_ms), completed_at_ms
         FROM thread_items WHERE thread_id=?1 ORDER BY rollout_ordinal"
        })
        .map_err(internal)?;
    let mut rows = stmt.query([id]).map_err(internal)?;
    let mut items = Vec::new();
    while let Some(row) = rows.next().map_err(internal)? {
        arco_agent_api::blocking::check()?;
        if let Some(item) = projection_item(row, false)? {
            items.push(item);
        }
    }
    Ok(Transcript {
        items,
        ..Transcript::default()
    })
}

/// Inspect a large command without materializing its escaped log. Unknown shapes,
/// ambiguous lengths, whitespace-only values and unfinished commands take the normal path.
#[derive(serde::Deserialize)]
struct OutputProbe<'a> {
    #[serde(flatten)]
    fields: serde_json::Map<String, Value>,
    #[serde(rename = "aggregatedOutput", borrow)]
    output: &'a serde_json::value::RawValue,
}

fn command_summary(raw: &str) -> Option<Value> {
    use crate::sessions::INLINE_OUTPUT_BYTES;
    if raw.len() <= INLINE_OUTPUT_BYTES {
        return None;
    }
    let probe = serde_json::from_str::<OutputProbe<'_>>(raw).ok()?;
    let fields = Value::Object(probe.fields);
    if fields["type"] != "commandExecution"
        || matches!(
            fields["status"].as_str(),
            Some("inProgress" | "in_progress")
        )
    {
        return None;
    }
    let token = probe.output.get();
    let body = token.strip_prefix('"')?.strip_suffix('"')?;
    // Each ordinary escape removes one byte. Counting even escaped backslashes
    // is a lower bound, so a short decoded value can never be deferred here.
    if body.len() <= INLINE_OUTPUT_BYTES
        || body.contains("\\u")
        || body.len() - memchr::memchr_iter(b'\\', body.as_bytes()).count() <= INLINE_OUTPUT_BYTES
        || body.trim_start().chars().next().is_none_or(|ch| ch == '\\')
    {
        return None;
    }
    Some(fields)
}

fn projection_item(row: &Row<'_>, defer: bool) -> Result<Option<ItemDraft>> {
    let raw = row
        .get_ref(0)
        .and_then(|value| Ok(value.as_str()?))
        .map_err(internal)?;
    // Most rows are plain answers. Avoid a dynamic map and its field-name
    // allocations. The common decoder below still handles every other shape.
    if raw.len() < crate::sessions::INLINE_OUTPUT_BYTES
        && raw.contains("\"agentMessage\"")
        && let Ok(header) = serde_json::from_str::<SearchHeader<'_>>(raw)
        && header.kind == "agentMessage"
        && !header.id.trim().is_empty()
        && !header.text.trim().is_empty()
    {
        return Ok(Some(ItemDraft {
            id: header.id.into_owned(),
            ts: row.get(2).map_err(internal)?,
            turn_id: row.get(1).map_err(internal)?,
            kind: ItemKind::AgentMessage {
                text: header.text.into_owned(),
                streaming: false,
            },
        }));
    }
    let summary = defer.then(|| command_summary(raw)).flatten();
    let omitted = summary.is_some();
    let Some(mut raw) = summary.or_else(|| serde_json::from_str::<Value>(raw).ok()) else {
        return Ok(None);
    };
    if let Some(completed) = row.get::<_, Option<i64>>(3).map_err(internal)? {
        raw["completedAtMs"] = json!(completed);
    }
    let mut draft = projected_item(
        raw,
        row.get(2).map_err(internal)?,
        row.get(1).map_err(internal)?,
        true,
    );
    if let Some(ItemDraft {
        kind: ItemKind::ToolCall(tool),
        ..
    }) = &mut draft
        && defer
        && matches!(
            tool.status,
            ToolStatus::Completed | ToolStatus::Failed | ToolStatus::Cancelled
        )
    {
        for block in &mut tool.content {
            if let ToolContent::Terminal {
                output,
                output_deferred,
                ..
            } = block
                && (omitted || output.len() > crate::sessions::INLINE_OUTPUT_BYTES)
            {
                *output = String::new();
                *output_deferred = Some(true);
            }
        }
    }
    Ok(draft)
}

fn take_text(raw: &mut Value, key: &str) -> Option<String> {
    match raw.get_mut(key)?.take() {
        Value::String(text) if !text.trim().is_empty() => Some(text),
        _ => None,
    }
}

fn projected_item(
    mut raw: Value,
    ts: Option<i64>,
    turn_id: Option<String>,
    include_attachments: bool,
) -> Option<ItemDraft> {
    let id = take_text(&mut raw, "id")?;
    let item_type = raw.get_mut("type")?.take();
    let kind = match item_type.as_str()? {
        "fileChange" | "FileChange" if completed_file_change(&raw) => {
            return arco_agent_codex::recorded_file_change(id, turn_id, ts, &raw["changes"]);
        }
        "userMessage" => ItemKind::UserMessage {
            content: raw["content"]
                .as_array()?
                .iter()
                .filter_map(|part| {
                    if include_attachments && let Some(block) = arco_agent_codex::user_content(part)
                    {
                        return Some(block);
                    }
                    string(part, "text").map(|text| ContentBlock::Text { text })
                })
                .collect(),
        },
        "agentMessage" => ItemKind::AgentMessage {
            text: take_text(&mut raw, "text")?,
            streaming: false,
        },
        "reasoning" => ItemKind::Reasoning {
            text: raw["summary"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
            streaming: false,
        },
        "subAgentActivity" => ItemKind::ToolCall(ToolCall {
            call_id: id.clone(),
            kind: ToolKind::Agent,
            name: None,
            title: string(&raw, "kind")?,
            status: ToolStatus::Completed,
            input: None,
            output: Some(json!({ "agentThreadId": raw["agentThreadId"] })),
            content: Vec::new(),
            locations: Vec::new(),
            child_thread_ids: Vec::new(),
        }),
        "commandExecution" | "collabAgentToolCall" => {
            let command = string(&raw, "command");
            let collab = item_type == "collabAgentToolCall";
            let name = string(&raw, "tool");
            let title = if collab {
                name.clone()
                    .unwrap_or_else(|| "Collaborate with agent".into())
            } else {
                command.clone().unwrap_or_else(|| "Run command".into())
            };
            ItemKind::ToolCall(ToolCall {
                call_id: id.clone(),
                kind: if collab {
                    ToolKind::Agent
                } else {
                    ToolKind::Execute
                },
                name,
                title,
                status: match raw["status"].as_str() {
                    Some("inProgress" | "in_progress") => ToolStatus::InProgress,
                    Some("failed" | "declined" | "interrupted") => ToolStatus::Failed,
                    _ => ToolStatus::Completed,
                },
                input: Some(
                    json!({ "prompt": raw["prompt"], "completedAtMs": raw["completedAtMs"] }),
                ),
                output: collab.then(|| json!({ "receiverThreadIds": raw["receiverThreadIds"] })),
                content: if collab {
                    Vec::new()
                } else {
                    vec![ToolContent::Terminal {
                        command,
                        cwd: string(&raw, "cwd"),
                        output: take_text(&mut raw, "aggregatedOutput").unwrap_or_default(),
                        output_deferred: None,
                        exit_code: raw["exitCode"]
                            .as_i64()
                            .and_then(|code| i32::try_from(code).ok()),
                    }]
                },
                locations: Vec::new(),
                child_thread_ids: Vec::new(),
            })
        }
        _ => return None,
    };
    Some(ItemDraft {
        id,
        ts,
        turn_id,
        kind,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_jsonl_rows_are_errors_instead_of_successful_partial_history() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("rollout.jsonl");
        fs::write(&path, b"{\"payload\":1}\n{\"payload\":2}\n").unwrap();
        let token = arco_agent_api::blocking::Cancellation::default();
        token.scope(|| {
            let mut rows = json_lines::<Value>(&path).unwrap();
            assert_eq!(rows.next().unwrap().unwrap()["payload"], 1);
            token.cancel();
            assert!(rows.next().unwrap().is_err());
        });
        assert_eq!(
            json_lines::<Value>(&path)
                .unwrap()
                .collect::<Result<Vec<_>>>()
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn projected_collaboration_uses_the_live_tool_title_and_interrupted_status() {
        for (name, expected) in [
            (json!("spawnAgent"), "spawnAgent"),
            (Value::Null, "Collaborate with agent"),
        ] {
            let draft = projected_item(json!({"id":"spawn","type":"collabAgentToolCall","tool":name,"command":"not the collaboration title","status":"interrupted","prompt":"inspect fixture","receiverThreadIds":["child-native"]}), Some(42), Some("turn".into()), true).unwrap();
            assert_eq!(draft.ts, Some(42));
            assert_eq!(draft.turn_id.as_deref(), Some("turn"));
            let ItemKind::ToolCall(call) = draft.kind else {
                panic!("tool call");
            };
            assert_eq!(call.kind, ToolKind::Agent);
            assert_eq!(call.title, expected);
            assert_eq!(call.name.as_deref(), name.as_str());
            assert_eq!(call.status, ToolStatus::Failed);
            assert_eq!(call.output.unwrap()["receiverThreadIds"][0], "child-native");
            // Relationship decoration owns the canonical child IDs and temporal checks.
            assert!(call.child_thread_ids.is_empty());
        }
    }

    #[test]
    fn projected_commands_keep_the_original_command_and_output() {
        for (command, expected) in [
            (
                json!("pwsh -Command 'echo 中文'"),
                "pwsh -Command 'echo 中文'",
            ),
            (Value::Null, "Run command"),
        ] {
            let draft = projected_item(json!({"id":"cmd","type":"commandExecution","command":command,"status":"interrupted","aggregatedOutput":"one\n中文","exitCode":7}), None, None, true).unwrap();
            let ItemKind::ToolCall(call) = draft.kind else {
                panic!("tool call");
            };
            assert_eq!(call.kind, ToolKind::Execute);
            assert_eq!(call.title, expected);
            assert_eq!(call.status, ToolStatus::Failed);
            assert!(
                matches!(&call.content[0], ToolContent::Terminal {command: stored, output, exit_code: Some(7), ..} if stored.as_deref() == command.as_str() && output == "one\n中文")
            );
        }
    }

    #[test]
    fn restores_user_images_when_reopening_a_rollout() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("history.jsonl");
        let row = json!({"type":"event_msg","payload":{
            "type":"user_message", "message":"See diagram", "images":["data:image/png;base64,aW1hZ2U="]
        }});
        fs::write(&path, row.to_string()).unwrap();

        let transcript = read_rollouts(&[path], "thread", true).unwrap();
        let ItemKind::UserMessage { content } = &transcript.items[0].kind else {
            panic!("expected a user message");
        };
        assert!(matches!(content.as_slice(), [
            ContentBlock::Text { text }, ContentBlock::Image { mime_type, data: Some(data), uri: None },
        ] if text == "See diagram" && mime_type == "image/png" && data == "aW1hZ2U="));
    }

    #[test]
    fn restores_completed_file_changes_when_reopening_a_rollout() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("history.jsonl");
        let rows = [
            json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"turn-1"}}),
            json!({"type":"event_msg","payload":{"type":"user_message","message":"Edit the files"}}),
            json!({"type":"event_msg","payload":{"type":"patch_apply_end","call_id":"patch-1","success":true,"changes":{
                "D:\\workspace\\src\\a.cpp":{"type":"update","unified_diff":"@@ -1 +1 @@\n-old\n+new\n"}
            }}}),
            json!({"type":"event_msg","payload":{"type":"item_completed","item":{"id":"patch-2","type":"FileChange","status":"completed","changes":{
                "new.txt":{"type":"add","content":"added\n"}
            }}}}),
            json!({"type":"event_msg","payload":{"type":"patch_apply_end","call_id":"failed","success":false,"changes":{
                "skipped.txt":{"type":"add","content":"not written"}
            }}}),
            json!({"type":"event_msg","payload":{"type":"agent_message","message":"Edited two files"}}),
            json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":"turn-1"}}),
        ];
        fs::write(
            &path,
            rows.iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        let transcript = read_rollouts(&[path], "thread", true).unwrap();
        assert_eq!(transcript.items.len(), 5);
        assert!(
            transcript
                .items
                .iter()
                .all(|item| item.turn_id.as_deref() == Some("turn-1"))
        );
        let ItemKind::ToolCall(first) = &transcript.items[1].kind else {
            panic!("Missing legacy patch");
        };
        assert_eq!(first.kind, ToolKind::Edit);
        assert!(matches!(&first.content[0],
            ToolContent::Diff { path, unified: Some(diff), .. } if path == r"D:\workspace\src\a.cpp" && diff.contains("+new")
        ));
        let ItemKind::ToolCall(second) = &transcript.items[2].kind else {
            panic!("Missing completed file-change item");
        };
        assert!(matches!(&second.content[0],
            ToolContent::Diff { path, new_text: Some(text), .. } if path == "new.txt" && text == "added\n"
        ));
    }

    #[test]
    fn projects_completed_file_changes_with_their_turn_ids() {
        let item = projected_item(
            json!({"id":"edit","type":"fileChange","status":"completed","changes":[
                {"path":"src/main.rs","kind":{"type":"update"},"diff":"@@ -1 +1 @@\n-old\n+new\n"}
            ]}),
            Some(1),
            Some("turn-2".to_owned()),
            true,
        )
        .unwrap();
        assert_eq!(item.turn_id.as_deref(), Some("turn-2"));
        let ItemKind::ToolCall(tool) = item.kind else {
            panic!("Missing file-change item");
        };
        assert!(matches!(&tool.content[0],
            ToolContent::Diff { path, unified: Some(diff), .. } if path == "src/main.rs" && diff.contains("+new")
        ));
    }

    #[test]
    fn threads_started_under_the_former_name_still_count_as_arco() {
        for origin in ["verre", "Vetro"] {
            assert_eq!(
                source_kind(&json!("vscode"), Some(origin)),
                ThreadSource::Arco
            );
        }
    }

    #[test]
    fn imports_only_present_local_coding_catalog_rows() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("catalog.db");
        let catalog = Connection::open(&path).unwrap();
        catalog
            .execute_batch(
                "CREATE TABLE local_thread_catalog(thread_id, display_title, source_created_at,
             source_updated_at, cwd, host_id, source_kind, missing_candidate);
             INSERT INTO local_thread_catalog VALUES
                ('local','Local',1.0,2.0,'/project','local','cli',0),
                ('local-web','Web',1.0,2.0,NULL,'local','chatgpt',0),
                ('web','Web',1.0,2.0,NULL,'chatgpt','chatgpt',0),
                ('remote','Remote',1.0,2.0,'/private/tmp/arco-probe','remote-control:mac','cli',0),
                ('missing','Missing',1.0,2.0,NULL,'local','cli',1)",
            )
            .unwrap();
        let mut files = HashMap::new();
        read_catalog(&path, &mut files).unwrap();
        assert_eq!(files.len(), 1);
        let record = files["local"].record.as_ref().unwrap();
        assert_eq!(record.source, ThreadSource::Desktop);
        assert_eq!(record.cwd.as_deref(), Some(Path::new("/project")));
        assert!(!record.resumable);
    }

    #[test]
    fn projection_spans_group_unindexed_turns_and_distinguish_homes() {
        let tmp = tempfile::tempdir().unwrap();
        let roots = [tmp.path().join("a"), tmp.path().join("b")];
        for root in &roots {
            fs::create_dir(root).unwrap();
            fs::write(root.join("thread_history_9.sqlite"), "older").unwrap();
            let history = Connection::open(root.join("thread_history_10.sqlite")).unwrap();
            history
                .execute_batch(
                    "CREATE TABLE thread_history_projection_state(thread_id, next_rollout_ordinal);
                     CREATE TABLE thread_turns(thread_id, started_at, completed_at);
                     WITH RECURSIVE ids(i) AS (
                        VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<1024
                     ) INSERT INTO thread_history_projection_state SELECT 'id-'||i, i FROM ids;
                     INSERT INTO thread_turns SELECT thread_id, 10, 20
                        FROM thread_history_projection_state;
                     INSERT INTO thread_turns VALUES ('id-1', 5, 8), ('id-1', 25, NULL),
                        ('orphan', 1, 2);
                     INSERT INTO thread_history_projection_state VALUES ('empty', 5);",
                )
                .unwrap();
        }
        let first = super::super::inventory("codex", &roots).unwrap();
        assert!(first.errors.is_empty());
        assert_eq!(first.files.len(), 1024);
        let record = first.files["id-1"].record.as_ref().unwrap();
        assert_eq!(record.created_at, Some(5));
        assert_eq!(record.updated_at, 25);
        assert!(!first.files.contains_key("empty"));
        assert!(!first.files.contains_key("orphan"));
        let other = super::super::inventory("codex", &roots[1..]).unwrap();
        assert_ne!(first.files["id-1"].mark, other.files["id-1"].mark);
    }

    #[test]
    fn codex_profile_does_not_follow_a_copied_rollout_path_into_another_home() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("profile");
        fs::create_dir(&root).unwrap();
        let id = "01a07c95-7d45-7983-a759-ad414c92947e";
        let external = tmp
            .path()
            .join(format!("rollout-2026-09-07T00-00-00-{id}.jsonl"));
        fs::write(
            &external,
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"external"}}"#,
        )
        .unwrap();
        let state = Connection::open(root.join("state_5.sqlite")).unwrap();
        state
            .execute_batch("CREATE TABLE threads(id, source, rollout_path)")
            .unwrap();
        state
            .execute(
                "INSERT INTO threads VALUES (?1, 'cli', ?2)",
                (id, external.to_str().unwrap()),
            )
            .unwrap();
        assert!(inventory(&root, true).unwrap().files[id].paths.is_empty());
        assert!(fallback(&root, id, None, true).unwrap().is_none());
        assert_eq!(
            inventory(&root, false).unwrap().files[id].paths,
            vec![external]
        );
    }

    #[test]
    fn missing_state_rollout_is_a_cached_miss_until_the_next_inventory() {
        let root = tempfile::tempdir().unwrap();
        let id = "01a07c95-7d45-7983-a759-ad414c92947e";
        let path = root
            .path()
            .join(format!("rollout-2026-09-07T00-00-00-{id}.jsonl"));
        let state = Connection::open(root.path().join("state_5.sqlite")).unwrap();
        state
            .execute_batch("CREATE TABLE threads(id, source, rollout_path)")
            .unwrap();
        state
            .execute(
                "INSERT INTO threads VALUES (?1, 'cli', ?2)",
                (id, path.to_str().unwrap()),
            )
            .unwrap();
        let first = inventory(root.path(), false).unwrap();
        assert!(first.files[id].paths.is_empty());
        fs::write(
            &path,
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"new"}}"#,
        )
        .unwrap();
        assert!(
            fallback(root.path(), id, Some(Vec::new()), false)
                .unwrap()
                .is_none()
        );
        let next = inventory(root.path(), false).unwrap();
        assert_eq!(next.files[id].paths, vec![path]);
        assert_ne!(first.files[id].mark, next.files[id].mark);
        assert!(fallback(root.path(), id, None, false).unwrap().is_some());
    }

    #[test]
    fn cancelled_database_discovery_cannot_become_a_missing_profile() {
        let root = tempfile::tempdir().unwrap();
        let token = arco_agent_api::blocking::Cancellation::default();
        token.scope(|| {
            token.cancel();
            assert!(databases(root.path()).is_err());
            assert!(
                ProjectionCache::default()
                    .find(root.path(), "missing", "test")
                    .is_err()
            );
        });
    }

    #[test]
    fn web_state_records_cannot_be_reintroduced_by_projections() {
        let root = tempfile::tempdir().unwrap();
        let state = Connection::open(root.path().join("state_1.sqlite")).unwrap();
        state
            .execute_batch(
                "CREATE TABLE threads(id, source);
             INSERT INTO threads VALUES ('local','cli'), ('web','chatgpt'), ('cloud','\"cloud\"');",
            )
            .unwrap();
        let history = Connection::open(root.path().join("thread_history_1.sqlite")).unwrap();
        history
            .execute_batch(
                "CREATE TABLE thread_history_projection_state(thread_id, next_rollout_ordinal);
             INSERT INTO thread_history_projection_state VALUES ('web',1), ('projected',1);
             CREATE TABLE thread_turns(thread_id, started_at, completed_at);
             INSERT INTO thread_turns VALUES ('web',1,2), ('projected',1,2);",
            )
            .unwrap();
        let result = inventory(root.path(), false).unwrap();
        assert!(result.authoritative);
        assert!(result.errors.is_empty());
        assert_eq!(result.files.len(), 2);
        assert!(result.files.contains_key("local"));
        assert!(result.files.contains_key("projected"));
    }

    #[test]
    fn two_codex_homes_keep_their_own_threads_and_prefer_the_primary_on_a_collision() {
        let tmp = tempfile::tempdir().unwrap();
        let roots = [tmp.path().join("primary"), tmp.path().join("second")];
        for (root, id) in roots.iter().zip(["one", "two"]) {
            fs::create_dir(root).unwrap();
            let conn = Connection::open(root.join("state_5.sqlite")).unwrap();
            conn.execute_batch(
                "CREATE TABLE threads(id TEXT PRIMARY KEY, source TEXT);
                INSERT INTO threads VALUES ('duplicate','cli'), ('web','chatgpt');",
            )
            .unwrap();
            conn.execute("INSERT INTO threads VALUES (?1, 'cli')", [id])
                .unwrap();
        }
        let found = super::super::inventory("codex", &roots).unwrap();
        assert!(found.authoritative);
        assert_eq!(found.files.len(), 3);
        assert_eq!(found.codex_sources.len(), 1);
        assert_eq!(found.codex_sources["two"], 1);
        assert_eq!(thread_home(&roots, "one").unwrap(), None);
        assert_eq!(thread_home(&roots, "duplicate").unwrap(), None);
        assert_eq!(thread_home(&roots, "two").unwrap(), Some(roots[1].clone()));
        assert!(thread_home(&roots, "missing").is_err());
        assert!(thread_home(&roots, "web").is_err());
        fs::remove_file(roots[1].join("state_5.sqlite")).unwrap();
        assert!(
            !super::super::inventory("codex", &roots)
                .unwrap()
                .authoritative
        );
    }

    #[test]
    fn bad_databases_do_not_hide_records_from_healthy_sources() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        fs::create_dir(path.join("sqlite")).unwrap();
        for name in [
            "state_1.sqlite",
            "thread_history_1.sqlite",
            "sqlite/codex.db",
        ] {
            fs::write(path.join(name), "corrupt").unwrap();
        }
        let catalog = Connection::open(path.join("sqlite/codex-dev.db")).unwrap();
        catalog.execute_batch(
            "CREATE TABLE local_thread_catalog(thread_id, display_title, source_created_at,
             source_updated_at, cwd, host_id, source_kind, missing_candidate);
             INSERT INTO local_thread_catalog VALUES ('healthy','Desktop',1.0,2.0,NULL,'local','cli',0)"
        ).unwrap();
        let result = inventory(path, false).unwrap();
        assert_eq!(result.errors.len(), 3);
        assert!(!result.authoritative);
        assert_eq!(
            result.files["healthy"].record.as_ref().unwrap().title,
            "Desktop"
        );
    }

    #[test]
    fn reads_all_segments_of_a_compressed_rollout() {
        let root = tempfile::tempdir().unwrap();
        let sessions = root.path().join("sessions");
        fs::create_dir(&sessions).unwrap();
        let id = "01a07c95-7d45-7983-a759-ad414c92947e";
        for (clock, suffix, text) in [
            ("00-00-00", "", "first segment"),
            (
                "00-05-00",
                "_01a07cb2-cb63-7610-b7ff-ea388523104b",
                "second segment",
            ),
        ] {
            let path = sessions.join(format!("rollout-2026-09-07T{clock}-{id}{suffix}.jsonl.zst"));
            let body = if suffix.is_empty() {
                json!({"type": "event_msg", "payload": {"type": "user_message", "message": text}})
            } else {
                json!({"type": "event_msg", "payload": {"type": "item_completed", "item": {
                    "type": "UserMessage", "id": "message", "content": [{"type": "text", "text": text}],
                }}})
            };
            let mut line = serde_json::to_vec(&body).unwrap();
            line.push(b'\n');
            let compressed = zstd::encode_all(line.as_slice(), 1).unwrap();
            fs::write(path, compressed).unwrap();
        }
        assert_eq!(inventory(root.path(), false).unwrap().files.len(), 1);
        let transcript = fallback(root.path(), id, None, false).unwrap().unwrap();
        assert_eq!(transcript.items.len(), 2);
        assert_ne!(transcript.items[0].id, transcript.items[1].id);
        let actual: Vec<_> = transcript
            .items
            .into_iter()
            .filter_map(|item| {
                let ItemKind::UserMessage { content } = item.kind else {
                    return None;
                };
                match content.into_iter().next() {
                    Some(ContentBlock::Text { text }) => Some(text),
                    _ => None,
                }
            })
            .collect();
        assert_eq!(actual, ["first segment", "second segment"]);
    }

    #[test]
    fn rollout_activity_uses_the_latest_native_timestamp_across_segments() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("first.jsonl");
        let second = root.path().join("second.jsonl.zst");
        fs::write(
            &first,
            concat!(
                r#"{"type":"session_meta","payload":{"timestamp":"2026-09-07T00:00:00Z","source":"cli"}}"#,
                "\n",
                r#"{"type":"event_msg","timestamp":"2026-09-07T00:01:00Z","payload":{"type":"user_message","message":"First prompt"}}"#,
                "\n",
            ),
        )
        .unwrap();
        let tail = concat!(
            r#"{"type":"event_msg","timestamp":"2026-09-07T00:05:00Z","payload":{"type":"task_complete"}}"#,
            "\n",
            r#"{"type":"event_msg","timestamp":"2026-09-07T00:04:00Z"}"#,
            "\n",
            r#"{"type":"metadata","payload":{"title":"Renamed"}}"#,
            "\n",
        );
        fs::write(&second, zstd::encode_all(tail.as_bytes(), 1).unwrap()).unwrap();
        let id = "01a07c95-7d45-7983-a759-ad414c92947e";
        let record = rollout_record(&[first.clone(), second], id.into())
            .unwrap()
            .unwrap();
        assert_eq!(record.title, "First prompt");
        assert_eq!(
            Some(record.updated_at),
            timestamp_text("2026-09-07T00:05:00Z")
        );

        fs::write(&first, "{\"type\":\"metadata\"}\n").unwrap();
        let record = rollout_record(std::slice::from_ref(&first), id.into())
            .unwrap()
            .unwrap();
        assert_eq!(record.updated_at, modified_ms(&first));
    }

    #[test]
    fn aborted_rollout_turns_end_as_cancelled() {
        let root = tempfile::tempdir().unwrap();
        let sessions = root.path().join("sessions");
        fs::create_dir(&sessions).unwrap();
        let id = "01a07c95-7d45-7983-a759-ad414c92947e";
        fs::write(
            sessions.join(format!("rollout-2026-09-07T00-00-00-{id}.jsonl")),
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"Stop me"}}
{"type":"event_msg","timestamp":"2026-09-07T00:00:05Z","payload":{"type":"turn_aborted","turn_id":"turn-one","reason":"interrupted"}}
"#,
        )
        .unwrap();
        let transcript = fallback(root.path(), id, None, false).unwrap().unwrap();
        let [_, end] = transcript.items.as_slice() else {
            panic!("expected a message and its end");
        };
        assert_eq!(end.turn_id.as_deref(), Some("turn-one"));
        assert!(matches!(
            end.kind,
            ItemKind::TurnEnd {
                stop_reason: StopReason::Cancelled,
                ..
            }
        ));
    }

    #[test]
    fn rollout_failure_is_a_terminal_error_not_a_successful_answer() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events.jsonl");
        fs::write(
            &path,
            r#"{"type":"event_msg","payload":{"type":"task_started","turn_id":"a"}}
{"type":"event_msg","payload":{"type":"turn_failed","turn_id":"a","duration_ms":3000}}"#,
        )
        .unwrap();
        let paths = std::slice::from_ref(&path);
        let matching = read_rollouts_for_projection(paths, "fixture", false, Some("a")).unwrap();
        assert!(matches!(
            matching.items[0].kind,
            ItemKind::TurnEnd {
                stop_reason: StopReason::Error,
                ..
            }
        ));
        assert!(
            read_rollouts_for_projection(paths, "fixture", false, Some("b"))
                .unwrap()
                .items
                .is_empty()
        );
        let transcript = read_rollouts(&[path], "fixture", true).unwrap();
        assert!(matches!(
            transcript.items.last().unwrap().kind,
            ItemKind::TurnEnd {
                stop_reason: StopReason::Error,
                duration_ms: Some(3000),
                ..
            }
        ));
    }

    #[test]
    fn restores_only_measurable_completed_turns_in_both_rollout_readers() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("usage.jsonl");
        let history = r#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"output_tokens":9000}}}}
{"type":"event_msg","payload":{"type":"task_started","turn_id":"a"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"output_tokens":9100}}}}
{"type":"event_msg","payload":{"type":"task_complete","turn_id":"a","duration_ms":2000}}
"#;
        for include_items in [true, false] {
            let speed = |data: &str| {
                fs::write(&path, data).unwrap();
                read_rollouts(std::slice::from_ref(&path), "fixture", include_items)
                    .unwrap()
                    .usage
                    .output_speed
            };
            let sample = speed(history).unwrap();
            assert_eq!(sample.per_second(), Some(50.));
            assert_eq!(
                sample.basis,
                Some(arco_proto::OutputSpeedBasis::TurnAverage)
            );
            assert!(speed(&history.replace("9100", "8900")).is_none());
            assert!(speed(&history.replace("2000", "0")).is_none());
            assert!(speed(&history.replace("task_complete", "turn_aborted")).is_none());
            assert!(speed(&history.replacen("\"a\"", "\"b\"", 1)).is_none());
            assert!(speed(history.split_once('\n').unwrap().1).is_none());
        }
    }

    #[test]
    fn reads_latest_token_count_with_rollout_or_projection_items() {
        let root = tempfile::tempdir().unwrap();
        let sessions = root.path().join("sessions");
        fs::create_dir(&sessions).unwrap();
        let id = "01a07c95-7d45-7983-a759-ad414c92947e";
        fs::write(
            sessions.join(format!("rollout-2026-09-07T00-00-00-{id}.jsonl")),
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"rollout"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":9},"total_token_usage":{"input_tokens":9},"model_context_window":200000}}}
{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":42,"cached_input_tokens":12,"output_tokens":8,"reasoning_output_tokens":3,"total_tokens":50},"total_token_usage":{"input_tokens":100,"cached_input_tokens":24,"output_tokens":20,"reasoning_output_tokens":6,"total_tokens":120},"model_context_window":828400}}}
{"type":"event_msg","payload":{"type":"token_count","info":null,"rate_limits":{}}}
"#,
        )
        .unwrap();

        let transcript = fallback(root.path(), id, None, false).unwrap().unwrap();
        assert_eq!(transcript.items.len(), 1);
        assert_eq!(
            transcript.usage,
            ThreadUsage {
                last_turn: Some(TokenUsage {
                    input: Some(42),
                    cached_input: Some(12),
                    output: Some(8),
                    reasoning: Some(3),
                    context_used: Some(50),
                    context_window: Some(828_400),
                }),
                total: Some(TokenUsage {
                    input: Some(100),
                    cached_input: Some(24),
                    output: Some(20),
                    reasoning: Some(6),
                    context_used: None,
                    context_window: Some(828_400),
                }),
                rate_limits: Vec::new(),
                output_speed: None,
            }
        );

        let projection = Connection::open(root.path().join("thread_history_1.sqlite")).unwrap();
        projection
            .execute_batch(
                "CREATE TABLE thread_items(thread_id, rollout_ordinal, item_json, turn_id,
             started_at_ms, created_at_ms, completed_at_ms)",
            )
            .unwrap();
        let item = json!({"id": "projected", "type": "agentMessage", "text": "from projection"});
        projection
            .execute(
                "INSERT INTO thread_items VALUES (?1,1,?2,'turn',NULL,0,NULL)",
                (id, item.to_string()),
            )
            .unwrap();
        let projected = fallback(root.path(), id, None, false).unwrap().unwrap();
        assert_eq!(projected.items[0].id, "projected");
        assert_eq!(projected.usage, transcript.usage);
    }

    #[test]
    fn projected_output_respects_decoded_bytes_status_and_expansion() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE thread_items(thread_id TEXT,rollout_ordinal INTEGER,item_json TEXT,turn_id TEXT,started_at_ms INTEGER,created_at_ms INTEGER,completed_at_ms INTEGER)").unwrap();
        for (status, text, expected) in [
            ("completed", "x".repeat(8192), false),
            ("completed", "x".repeat(8193), true),
            ("failed", "一".repeat(2800), true),
            ("inProgress", "x".repeat(9000), false),
            ("completed", "\\n".repeat(3500), false),
            ("completed", "\n".repeat(9000), false),
            ("completed", "x\n".repeat(5000), true),
            ("completed", "x\n".repeat(4000), false),
        ] {
            let raw=json!({"id":"tool","type":"commandExecution","status":status,"aggregatedOutput":text,"command":"test","exitCode":0}).to_string();
            conn.execute("DELETE FROM thread_items", []).unwrap();
            conn.execute(
                "INSERT INTO thread_items VALUES ('s',5,?1,'t',NULL,123,456)",
                [&raw],
            )
            .unwrap();
            let page = read_projection_page(&conn, "s", u64::MAX, 1, true).unwrap();
            let full = read_projection_page(&conn, "s", u64::MAX, 1, false).unwrap();
            let ItemKind::ToolCall(tool) = &page.items[0].kind else {
                panic!()
            };
            let ToolContent::Terminal {
                output_deferred,
                output,
                ..
            } = &tool.content[0]
            else {
                panic!()
            };
            assert_eq!(*output_deferred, expected.then_some(true));
            assert_eq!(
                output,
                if expected || text.trim().is_empty() {
                    ""
                } else {
                    &text
                }
            );
            assert_eq!(tool.input.as_ref().unwrap()["completedAtMs"], 456);
            assert_eq!(page.items[0], crate::sessions::page_item(&full.items[0]));
            if expected {
                assert!(command_summary(&raw).is_some());
            }
        }
    }

    #[test]
    fn projection_pages_keep_sparse_ordinals_and_skip_unsupported_items() {
        let root = tempfile::tempdir().unwrap();
        let conn = Connection::open(root.path().join("thread_history_1.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE TABLE thread_items(
            thread_id TEXT, rollout_ordinal INTEGER, item_json TEXT, turn_id TEXT,
            started_at_ms INTEGER, created_at_ms INTEGER, completed_at_ms INTEGER,
            PRIMARY KEY(thread_id,rollout_ordinal)
        )",
        )
        .unwrap();
        for (ordinal, kind) in [
            (3, "agentMessage"),
            (5, "unknown"),
            (9, "agentMessage"),
            (10, "agentMessage"),
        ] {
            conn.execute(
                "INSERT INTO thread_items VALUES ('session', ?1, ?2, 'turn', NULL, 10, NULL)",
                (
                    ordinal,
                    json!({"id": format!("item-{ordinal}"), "type": kind, "text": "answer"})
                        .to_string(),
                ),
            )
            .unwrap();
        }
        let page = ProjectionCache::default()
            .page(root.path(), "session", u64::MAX, 2, false)
            .unwrap()
            .unwrap();
        assert_eq!(
            page.items
                .iter()
                .map(|item| item.ordinal)
                .collect::<Vec<_>>(),
            [10, 11]
        );
        assert!(page.has_more);
        let previous = ProjectionCache::default()
            .page(root.path(), "session", page.items[0].ordinal, 2, false)
            .unwrap()
            .unwrap();
        assert_eq!(previous.items[0].ordinal, 4);
        assert!(!previous.has_more);
        for (ordinal, item) in [
            (
                20,
                json!({"id": "output", "type": "commandExecution", "aggregatedOutput": "ANSWER".repeat(2048)}),
            ),
            (
                21,
                json!({"id": "user", "type": "userMessage", "content": [
                    {"text": "ANSWER"}, {"type": "image", "url": "data:image/png;base64,aW1hZ2U="}, {"text": "ÄÖ"},
                ]}),
            ),
            (
                22,
                json!({"id": "answer", "type": "agentMessage", "text": "ÄÖ äö"}),
            ),
        ] {
            conn.execute(
                "INSERT INTO thread_items VALUES ('session', ?1, ?2, 'turn', NULL, 10, NULL)",
                (ordinal, item.to_string()),
            )
            .unwrap();
        }
        let page = ProjectionCache::default()
            .page(root.path(), "session", u64::MAX, 2, false)
            .unwrap()
            .unwrap();
        let ItemKind::UserMessage { content } = &page.items[0].kind else {
            panic!("expected a user message");
        };
        assert!(
            matches!(&content[1], ContentBlock::Image { mime_type, data: Some(data), uri: None }
            if mime_type == "image/png" && data == "aW1hZ2U=")
        );
        let visit = ProjectionCache::default()
            .find(root.path(), "session", "answer\näö")
            .unwrap()
            .unwrap();
        assert_eq!(visit.matches.len(), 1);
        assert_eq!(visit.matches[0].item_id, "user");
        assert_eq!(visit.matches[0].ordinal, 22);
        let visit = ProjectionCache::default()
            .find(root.path(), "session", "Äö")
            .unwrap()
            .unwrap();
        assert_eq!(visit.matches.len(), 2);
        assert_eq!(visit.matches[1].item_id, "answer");
        assert_eq!(visit.matches[1].count, 2);
    }

    #[test]
    fn typed_projection_find_reads_messages_and_untyped_rows_and_folds_like_lowercase() {
        let root = tempfile::tempdir().unwrap();
        let conn = Connection::open(root.path().join("thread_history_1.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE TABLE thread_items(
            thread_id TEXT, rollout_ordinal INTEGER, item_json TEXT, item_type TEXT NOT NULL DEFAULT '',
            PRIMARY KEY(thread_id,rollout_ordinal)
        )",
        )
        .unwrap();
        for (ordinal, kind, stored, text) in [
            (1, "agentMessage", "agentMessage", "会话 Ä \u{212A}ey"),
            (2, "commandExecution", "commandExecution", "key"),
            (3, "agentMessage", "", "KEY \u{130}tem"),
            (4, "userMessage", "userMessage", "ÄÖ key"),
        ] {
            let item = if kind == "userMessage" {
                json!({"id": format!("item-{ordinal}"), "type": kind, "content": [{"text": text}]})
            } else {
                json!({"id": format!("item-{ordinal}"), "type": kind, "text": text, "aggregatedOutput": text})
            };
            conn.execute(
                "INSERT INTO thread_items VALUES ('session', ?1, ?2, ?3)",
                (ordinal, item.to_string(), stored),
            )
            .unwrap();
        }
        let cache = ProjectionCache::default();
        let ordinals = |query: &str| {
            cache
                .find(root.path(), "session", query)
                .unwrap()
                .unwrap()
                .matches
                .into_iter()
                .map(|found| (found.ordinal, found.count))
                .collect::<Vec<_>>()
        };
        // The Kelvin sign lowercases to an ASCII k; a command's output is never a message.
        assert_eq!(ordinals("key"), [(2, 1), (4, 1), (5, 1)]);
        assert_eq!(ordinals("i\u{307}tem"), [(4, 1)]);
        assert_eq!(ordinals("item"), Vec::<(u64, u32)>::new());
        assert_eq!(ordinals("ä"), [(2, 1), (5, 1)]);
    }

    #[test]
    fn native_exec_state_and_rollout_preserve_explicit_completion_metadata() {
        let root = tempfile::tempdir().unwrap();
        let id = "20000000-0000-4000-8000-000000000002";
        let state = Connection::open(root.path().join("state_5.sqlite")).unwrap();
        state
            .execute_batch(include_str!("../../../tests/fixtures/codex_state.sql"))
            .unwrap();
        drop(state);
        let sessions = root.path().join("sessions");
        fs::create_dir(&sessions).unwrap();
        fs::write(
            sessions.join(format!("rollout-2027-01-15T08-00-00-{id}.jsonl")),
            include_str!("../../../tests/fixtures/codex_rollout.jsonl"),
        )
        .unwrap();

        let inventory = inventory(root.path(), false).unwrap();
        assert!(inventory.authoritative && inventory.errors.is_empty());
        assert_eq!(inventory.files.len(), 1);
        let record = inventory.files[id].record.as_ref().unwrap();
        assert_eq!(record.source, ThreadSource::Exec);
        assert!(record.internal);
        assert_eq!(record.updated_at, 1_800_000_003_456);
        let transcript = fallback(root.path(), id, None, false).unwrap().unwrap();
        let [user, answer, first, second] = transcript.items.as_slice() else {
            panic!("expected the two native completion events");
        };
        assert_eq!(first.turn_id, user.turn_id);
        assert_eq!(first.turn_id, answer.turn_id);
        assert!(matches!(&answer.kind, ItemKind::AgentMessage { text, .. } if text == "Plum."));
        assert!(matches!(
            &first.kind,
            ItemKind::TurnEnd {
                stop_reason: StopReason::EndTurn,
                duration_ms: Some(3222),
                usage: Some(TokenUsage {
                    input: Some(12),
                    output: Some(3),
                    ..
                }),
            }
        ));
        assert!(matches!(
            &second.kind,
            ItemKind::TurnEnd {
                duration_ms: None,
                usage: None,
                ..
            }
        ));
    }

    #[test]
    fn typed_projection_reads_skip_rows_whose_type_maps_to_no_item() {
        let conn = Connection::open_in_memory().unwrap();
        let schema = "CREATE TABLE thread_items(
            thread_id TEXT, rollout_ordinal INTEGER, item_json TEXT, turn_id TEXT,
            started_at_ms INTEGER, created_at_ms INTEGER, completed_at_ms INTEGER{typed},
            PRIMARY KEY(thread_id,rollout_ordinal)
        )";
        let message = |id: &str| json!({"id": id, "type": "agentMessage", "text": id}).to_string();
        let read = |conn: &Connection| {
            read_projection(conn, "session")
                .unwrap()
                .items
                .into_iter()
                .map(|item| item.id)
                .collect::<Vec<_>>()
        };
        conn.execute_batch(&schema.replace("{typed}", ", item_type TEXT NOT NULL DEFAULT ''"))
            .unwrap();
        // A row's column type decides, so a message stored as an MCP call proves the row was not
        // read; untyped rows are parsed as before.
        for (ordinal, id, kind) in [
            (1, "typed", "agentMessage"),
            (2, "skipped", "mcpToolCall"),
            (3, "untyped", ""),
        ] {
            conn.execute(
                "INSERT INTO thread_items(thread_id,rollout_ordinal,item_json,turn_id,item_type)
                 VALUES ('session', ?1, ?2, 'turn', ?3)",
                (ordinal, message(id), kind),
            )
            .unwrap();
        }
        assert_eq!(read(&conn), ["typed", "untyped"]);
        conn.execute_batch(&format!(
            "DROP TABLE thread_items; {}",
            schema.replace("{typed}", "")
        ))
        .unwrap();
        for (ordinal, id) in [(1, "typed"), (2, "skipped")] {
            conn.execute(
                "INSERT INTO thread_items(thread_id,rollout_ordinal,item_json,turn_id)
                 VALUES ('session', ?1, ?2, 'turn')",
                (ordinal, message(id)),
            )
            .unwrap();
        }
        assert_eq!(read(&conn), ["typed", "skipped"]);
    }

    #[test]
    fn typed_projection_reads_return_the_same_transcript_as_reading_every_row() {
        let schema = "CREATE TABLE thread_items(
            thread_id TEXT, rollout_ordinal INTEGER, item_json TEXT, turn_id TEXT,
            started_at_ms INTEGER, created_at_ms INTEGER, completed_at_ms INTEGER{typed},
            PRIMARY KEY(thread_id,rollout_ordinal)
        )";
        let rows = [
            json!({"id": "u", "type": "userMessage", "content": [{"type": "text", "text": "hi"}]}),
            json!({"id": "m", "type": "mcpToolCall", "server": "s", "tool": "t", "result": "x"}),
            json!({"id": "a", "type": "agentMessage", "text": "answer"}),
            json!({"id": "blank", "type": "agentMessage", "text": " "}),
            json!({"id": "r", "type": "reasoning", "summary": ["think"]}),
            json!({"id": "img", "type": "imageGeneration", "result": "base64"}),
            json!({"id": "w", "type": "webSearch", "query": "q"}),
            json!({"id": "c", "type": "commandExecution", "command": "ls", "status": "failed",
                "aggregatedOutput": "out", "exitCode": 2}),
            json!({"id": "col", "type": "collabAgentToolCall", "tool": "spawn",
                "receiverThreadIds": ["t2"]}),
            json!({"id": "s", "type": "subAgentActivity", "kind": "started",
                "agentThreadId": "t2"}),
            json!({"id": "f", "type": "fileChange", "status": "completed",
                "changes": [{"path": "a.txt", "kind": {"type": "add"}, "diff": "x"}]}),
            json!({"id": "pending", "type": "fileChange", "status": "inProgress", "changes": []}),
            json!({"id": "F", "type": "FileChange", "changes": []}),
            json!({"id": "plan", "type": "plan", "text": "steps"}),
            json!({"type": "agentMessage", "text": "no id"}),
        ];
        let read = |typed: &str| {
            let conn = Connection::open_in_memory().unwrap();
            conn.execute_batch(&schema.replace("{typed}", typed))
                .unwrap();
            for (ordinal, row) in rows.iter().enumerate() {
                let ordinal = i64::try_from(ordinal).unwrap();
                conn.execute(
                    "INSERT INTO thread_items(thread_id,rollout_ordinal,item_json,turn_id,
                         started_at_ms,completed_at_ms)
                     VALUES ('session', ?1, ?2, 'turn', ?3, ?4)",
                    (ordinal, row.to_string(), 1_000 + ordinal, 2_000 + ordinal),
                )
                .unwrap();
                if !typed.is_empty() {
                    conn.execute(
                        "UPDATE thread_items SET item_type=?2 WHERE rollout_ordinal=?1",
                        (ordinal, row["type"].as_str()),
                    )
                    .unwrap();
                }
            }
            conn.execute(
                "INSERT INTO thread_items(thread_id,rollout_ordinal,item_json,turn_id)
                 VALUES ('session', 100, 'not json', 'turn')",
                [],
            )
            .unwrap();
            read_projection(&conn, "session").unwrap().items
        };
        let every_row = read("");
        assert!(every_row.len() >= 6, "{every_row:?}");
        assert_eq!(read(", item_type TEXT"), every_row);
        assert_eq!(read(", item_type TEXT NOT NULL DEFAULT ''"), every_row);
    }
}
