use super::*;
use std::{
    sync::Mutex,
    time::{Duration, SystemTime},
};

pub(crate) fn inventory(root: &Path, profile: bool, cache: &StoreCache) -> Result<Inventory> {
    arco_agent_api::blocking::check()?;
    let mut inventory = Inventory::default();
    // The conversations of the files that go on from another one, by the id of the file.
    let mut later = HashMap::new();
    for (folder, archived) in [("sessions", false), ("archived_sessions", true)] {
        let mut by_id: HashMap<String, Vec<(PathBuf, Option<String>)>> = HashMap::new();
        visit_rollouts(&root.join(folder), |id, path, entry| {
            if let Some(file) = file_id(&path).filter(|file| *file != id) {
                later.insert(file.to_owned(), id.to_owned());
            }
            let mark = listed_mark(&path, entry);
            by_id.entry(id.to_owned()).or_default().push((path, mark));
        })?;
        for (id, mut parts) in by_id {
            arco_agent_api::blocking::check()?;
            parts.sort_unstable();
            let (parts, mut marks): (Vec<_>, Vec<_>) = parts.into_iter().unzip();
            let Some(first) = marks[0].take() else {
                continue;
            };
            let mut mark = first.clone();
            for part in marks.into_iter().flatten() {
                mark.push_str(&part);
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
    include_web_sessions(root, inventory, &later, profile, cache)
}

fn include_web_sessions(
    root: &Path,
    mut inventory: crate::history::native::Inventory,
    later: &HashMap<String, String>,
    profile: bool,
    cache: &StoreCache,
) -> Result<Inventory> {
    let mut web_ids = HashSet::new();
    let db = databases(root)?;
    if let Some(path) = db.state {
        match read_state(
            &path,
            &mut inventory.files,
            &mut web_ids,
            profile.then_some(root),
            cache,
        ) {
            Ok(()) => inventory.authoritative = true,
            Err(error) => inventory
                .errors
                .push(format!("{}: {error}", path.display())),
        }
    }
    if let Some(path) = db.history
        && let Err(error) = read_projection_inventory(&path, &mut inventory.files, later)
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
        append_rollout_mark(&mut file.mark, file.record.as_ref());
    }
    Ok(inventory)
}

pub(super) fn append_rollout_mark(mark: &mut String, record: Option<&SessionRecord>) {
    if record.is_none() {
        // Rollout-only metadata has no record_mark to invalidate old placeholder titles. Whether
        // the title is one of Arco's own shows only when the file is read.
        mark.push_str(":task-name-v3");
        mark.push_str(crate::history::WORDING);
    } else if record.is_some_and(|r| r.title == "Codex thread" && r.resumable) {
        mark.push_str(crate::history::WORDING);
    }
    if record.is_none_or(|record| {
        record.resumable || record.origin.as_deref() == Some("history projection")
    }) {
        mark.push_str(":spawn-activity");
    }
}

pub(super) fn read_state(
    path: &Path,
    files: &mut HashMap<String, NativeFile>,
    web_ids: &mut HashSet<String>,
    profile_root: Option<&Path>,
    cache: &StoreCache,
) -> Result<()> {
    let mut conn = open_readonly(path).map_err(internal)?;
    // All queries see the table at one moment.
    let conn = conn.transaction().map_err(internal)?;
    let mut known = cache.take_rows(path);
    let mut current = StateRows::with_capacity(known.len());
    let brief = brief_rows(&conn).map_err(internal)?;
    let indexed = indexed_values(&conn, &brief.indexed).map_err(internal)?;
    let mut brief = conn.prepare(&brief.query).map_err(internal)?;
    let mut whole = conn
        .prepare("SELECT * FROM threads WHERE id=?1")
        .map_err(internal)?;
    let columns = brief.column_count();
    let mut rows = brief.query([]).map_err(internal)?;
    while let Some(row) = rows.next().map_err(internal)? {
        arco_agent_api::blocking::check()?;
        let id: String = row.get("id").map_err(internal)?;
        let (mut paths, disk_mark, mut stamp) = files
            .remove(&id)
            .map(|file| (file.paths, file.mark, file.stamp))
            .unwrap_or_default();
        if paths.is_empty() {
            let rollout = column(row, "rollout_path").map(PathBuf::from);
            paths.extend(rollout.filter(|path| valid_state_rollout(path, &id, profile_root)));
            stamp = paths
                .first()
                .and_then(|path| file_mark(path))
                .unwrap_or_default();
        }
        // A worker without a name takes its title from the rollout.
        let digest = row_digest(row, columns, &stamp, indexed.get(&id)).map_err(internal)?;
        let state = match known.remove(&id).filter(|known| known.digest == digest) {
            Some(known) => known,
            None => {
                let mut found = whole.query([&id]).map_err(internal)?;
                let Some(row) = found.next().map_err(internal)? else {
                    continue;
                };
                state_row(row, &id, paths.first().map(PathBuf::as_path), digest)?
            }
        };
        if let Some((record, mark)) = &state.listed {
            files.insert(
                id.clone(),
                NativeFile {
                    record: Some(record.clone()),
                    paths,
                    mark: format!("{mark}{disk_mark}{stamp}"),
                    stamp,
                    archived: state.archived,
                },
            );
        } else {
            web_ids.insert(id.clone());
        }
        current.insert(id, state);
    }
    cache.keep_rows(path, current);
    Ok(())
}

/// What the list shows of a conversation, and the name that Codex gave it if the title is made of
/// that.
pub(super) fn summary_record(
    row: &rusqlite::Row<'_>,
    src: Value,
    id: &str,
    rollout: Option<&Path>,
) -> (SessionRecord, Option<String>) {
    let origin = column(row, "originator");
    let spawned_by = parent(&src);
    let native_worker = spawned_by.is_some();
    let parent = column(row, "attached_thread_parent_id").or(spawned_by);
    let title = ["name", "title"]
        .into_iter()
        .filter_map(|key| column(row, key))
        .find(|value| value.trim() != "Codex thread");
    let preview = column(row, "preview");
    let first_message = (native_worker || preview.is_none())
        .then(|| column(row, "first_user_message"))
        .flatten();
    let given = ["agent_path", "agent_role", "agent_nickname"].map(|name| column(row, name));
    let [path, role, nickname] = given.each_ref().map(Option::as_deref);
    let label = || arco_agent_api::codex_child_label(&src, path, role, nickname);
    let title = if native_worker {
        arco_agent_api::codex_worker_title(
            title.as_deref(),
            &[first_message.as_deref(), preview.as_deref()],
            arco_agent_api::codex_worker_names(&src, path, role, nickname),
        )
        .or_else(|| rollout.and_then(|file| rollout_task(file, id, None)))
        .or_else(label)
    } else {
        title
            .or_else(|| preview.clone())
            .or_else(|| first_message.clone())
            .or_else(|| parent.as_ref().and_then(|_| label()))
    };
    let name = title
        .as_ref()
        .filter(|title| label().as_ref() == Some(*title));
    let name = name.and_then(|_| arco_agent_api::codex_given_name(&src, path, role, nickname));
    let name = name.map(str::to_owned);
    let record = SessionRecord {
        native_id: id.to_owned(),
        title: title.unwrap_or_else(|| "Codex thread".into()),
        preview: preview.or(first_message),
        cwd: column(row, "cwd").map(PathBuf::from),
        created_at: times(row, "created_at_ms", "created_at"),
        updated_at: times(row, "updated_at_ms", "updated_at").unwrap_or_default(),
        source: source_kind(&src, origin.as_deref()),
        origin: origin.or_else(|| src.as_str().map(str::to_owned)),
        model: column(row, "model"),
        resumable: !native_worker,
        parent_native_id: parent,
        internal: codex_internal_source(&src),
    };
    (record.classify("codex"), name)
}

pub(super) fn read_projection_inventory(
    path: &Path,
    files: &mut HashMap<String, NativeFile>,
    later: &HashMap<String, String>,
) -> Result<()> {
    let conn = open_readonly(path).map_err(internal)?;
    let mut missing = HashMap::new();
    let mut goes_on = Vec::new();
    let mut stmt = conn
        .prepare("SELECT thread_id, next_rollout_ordinal FROM thread_history_projection_state")
        .map_err(internal)?;
    let mut rows = stmt.query([]).map_err(internal)?;
    while let Some(row) = rows.next().map_err(internal)? {
        arco_agent_api::blocking::check()?;
        let id: String = row.get(0).map_err(internal)?;
        let ordinal: i64 = row.get(1).map_err(internal)?;
        // Codex keeps the items of such a file under its own id, as if it were a conversation.
        if let Some(conversation) = later.get(&id) {
            goes_on.push((conversation, id, ordinal));
        } else if let Some(file) = files.get_mut(&id) {
            if file.paths.is_empty() {
                file.mark.push_str(&format!(":{}", path.display()));
            }
            file.mark.push_str(&format!(":{ordinal}"));
        } else {
            missing.insert(id, ordinal);
        }
    }
    goes_on.sort_unstable();
    for (conversation, _, ordinal) in goes_on {
        if let Some(file) = files.get_mut(conversation) {
            file.mark.push_str(&format!(":{ordinal}"));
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
        let record = projection_summary(row, &id)?;
        files.insert(
            id,
            NativeFile {
                record: Some(record.classify("codex")),
                mark: format!("projection:{}:{ordinal}", path.display()),
                stamp: String::new(),
                archived: false,
                paths: Vec::new(),
            },
        );
    }
    Ok(())
}

fn projection_summary(row: &rusqlite::Row<'_>, id: &str) -> Result<arco_agent_api::SessionRecord> {
    let updated = row
        .get::<_, Option<i64>>(2)
        .map_err(internal)?
        .unwrap_or_default();
    let mut record = blank_at(id.to_owned(), updated, "Codex thread");
    record.created_at = row.get(1).map_err(internal)?;
    record.origin = Some("history projection".into());
    Ok(record)
}

pub(super) fn read_catalog(path: &Path, files: &mut HashMap<String, NativeFile>) -> Result<()> {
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
                stamp: String::new(),
                record: Some(record),
                paths: Vec::new(),
                archived: false,
            },
        );
    }
    Ok(())
}

pub(super) fn databases(root: &Path) -> Result<Databases> {
    static KNOWN: Mutex<Option<(PathBuf, SystemTime, Databases)>> = Mutex::new(None);
    arco_agent_api::blocking::check()?;
    // A folder notes the time when a file comes, goes or gets another name. What happens in the
    // same moment as the look at it could be missed.
    let changed = fs::metadata(root).and_then(|folder| folder.modified()).ok();
    let changed = changed.filter(|at| at.elapsed().is_ok_and(|ago| ago > Duration::from_secs(2)));
    if let Some(changed) = changed
        && let Some((path, at, known)) = &*KNOWN.lock().unwrap()
        && path == root
        && *at == changed
    {
        return Ok(known.clone());
    }
    let found = list_databases(root)?;
    if let Some(changed) = changed {
        *KNOWN.lock().unwrap() = Some((root.to_owned(), changed, found.clone()));
    }
    Ok(found)
}

fn list_databases(root: &Path) -> Result<Databases> {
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

pub(super) fn column(row: &Row<'_>, name: &str) -> Option<String> {
    row.get::<_, Option<String>>(name)
        .ok()
        .flatten()
        .filter(|value| !value.trim().is_empty())
}

// Keep the original timestamp in the UI. Only the linker needs its precision.
pub(super) fn creation_precision(row: &Row<'_>) -> &'static str {
    if row.get::<_, i64>("created_at_ms").is_err() && row.get::<_, i64>("created_at").is_ok() {
        "seconds:"
    } else {
        ""
    }
}

pub(super) fn times(row: &Row<'_>, ms: &str, seconds: &str) -> Option<i64> {
    row.get::<_, Option<i64>>(ms).ok().flatten().or_else(|| {
        row.get::<_, i64>(seconds)
            .ok()
            .map(|seconds| seconds.saturating_mul(1000))
    })
}
