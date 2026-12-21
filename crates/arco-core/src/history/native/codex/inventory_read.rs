use super::*;

pub(crate) fn inventory(root: &Path, profile: bool) -> Result<Inventory> {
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
    include_web_sessions(root, inventory, profile)
}

fn include_web_sessions(
    root: &Path,
    mut inventory: crate::history::native::Inventory,
    profile: bool,
) -> Result<Inventory> {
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
        if file.record.is_none() {
            // Rollout-only metadata has no record_mark to invalidate old placeholder titles.
            file.mark.push_str(":task-name");
        }
        if file.record.as_ref().is_none_or(|record| {
            record.resumable || record.origin.as_deref() == Some("history projection")
        }) {
            file.mark.push_str(":spawn-activity");
        }
    }
    Ok(inventory)
}

pub(super) fn read_state(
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
        let archived = row.get::<_, bool>("archived").unwrap_or_default();
        let rollout = column(row, "rollout_path").map(PathBuf::from);
        let file = files.remove(&id);
        let (mut paths, disk_mark) = file.map(|file| (file.paths, file.mark)).unwrap_or_default();
        if paths.is_empty() {
            paths.extend(rollout.filter(|path| valid_state_rollout(path, &id, profile_root)));
        }
        let record = summary_record(row, src, &id, paths.first().map(PathBuf::as_path));
        let stamp = paths
            .first()
            .and_then(|path| file_mark(path))
            .unwrap_or_default();
        let mark = format!(
            "{}{archived}{}{disk_mark}{stamp}",
            creation_precision(row),
            record_mark(&record)
        );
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

pub(super) fn summary_record(
    row: &rusqlite::Row<'_>,
    src: Value,
    id: &str,
    rollout: Option<&Path>,
) -> arco_agent_api::SessionRecord {
    let origin = column(row, "originator");
    let parent = column(row, "attached_thread_parent_id").or_else(|| parent(&src));
    let title =
        column(row, "name").or_else(|| column(row, "title").filter(|t| t != "Codex thread"));
    let preview = column(row, "preview").or_else(|| column(row, "first_user_message"));

    SessionRecord {
        native_id: id.to_owned(),
        title: title
            .or_else(|| preview.clone())
            .or_else(|| {
                parent.as_ref()?;
                let path = column(row, "agent_path");
                if let Some(task) = arco_agent_api::codex_task_name(&src, path.as_deref()) {
                    return Some(task.to_owned());
                }
                if let Some(task) = rollout.and_then(|file| rollout_task(file, id)) {
                    return Some(task);
                }
                arco_agent_api::codex_child_label(
                    &src,
                    None,
                    column(row, "agent_role").as_deref(),
                    column(row, "agent_nickname").as_deref(),
                )
            })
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
    .classify("codex")
}

pub(super) fn read_projection_inventory(
    path: &Path,
    files: &mut HashMap<String, NativeFile>,
) -> Result<()> {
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
        let record = projection_summary(row, &id)?;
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
                record: Some(record),
                paths: Vec::new(),
                archived: false,
            },
        );
    }
    Ok(())
}

pub(super) fn databases(root: &Path) -> Result<Databases> {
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
