use super::*;

pub(super) fn visit_rollouts(dir: &Path, mut visit: impl FnMut(&str, PathBuf)) -> Result<()> {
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

pub(super) fn rollout_id(path: &Path) -> Option<&str> {
    let name = path.file_name()?.to_str()?.strip_prefix("rollout-")?;
    let name = name
        .strip_suffix(".jsonl.zst")
        .or_else(|| name.strip_suffix(".jsonl"))?;
    name.get(20..56).filter(|id| uuid(id))
}

pub(crate) fn rollout_record(parts: &[PathBuf], id: String) -> Result<Option<SessionRecord>> {
    let Some(mut record) = rollout_header(&parts[0], id)? else {
        return Ok(None);
    };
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

pub(in crate::history) fn rollout_task(
    path: &Path,
    id: &str,
    replacing: Option<&str>,
) -> Option<String> {
    // Read a bounded prefix even when the first matching message follows a large tool result.
    let mut rows = json_lines_limited::<Value>(path, 256 * 1024)
        .ok()?
        .take(64)
        .peekable();
    let row = rows.peek()?.as_ref().ok()?;
    let meta = &row["payload"];
    if row["type"] != "session_meta" || meta["id"] != id || codex_web_source(&meta["source"]) {
        return None;
    }
    let fallback = task_label(meta);
    if replacing.is_some_and(|name| {
        arco_agent_api::codex_worker_title(
            Some(name),
            &[],
            arco_agent_api::codex_worker_names(
                &meta["source"],
                meta["agent_path"].as_str(),
                meta["agent_role"].as_str(),
                meta["agent_nickname"].as_str(),
            ),
        )
        .is_some()
    }) {
        return None;
    }
    let record = header_from_rows(path, id.to_owned(), rows).ok()??;
    (record.title != "Codex thread")
        .then_some(record.title)
        .or(fallback)
}

fn task_label(meta: &Value) -> Option<String> {
    arco_agent_api::codex_child_label(
        &meta["source"],
        meta["agent_path"].as_str(),
        meta["agent_role"].as_str(),
        meta["agent_nickname"].as_str(),
    )
}

pub(super) fn rollout_header(path: &Path, id: String) -> Result<Option<SessionRecord>> {
    header_from_rows(path, id, json_lines::<Value>(path)?.take(64))
}

fn header_from_rows(
    path: &Path,
    id: String,
    rows: impl Iterator<Item = Result<Value>>,
) -> Result<Option<SessionRecord>> {
    let mut record = blank(id, path, "Codex thread");
    record.resumable = true;
    for row in rows {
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
                record.resumable = record.parent_native_id.is_none();
                if record.parent_native_id.is_some()
                    && let Some(task) = task_label(payload)
                {
                    record.title = task;
                }
                record.created_at =
                    timestamp(&payload["timestamp"]).or_else(|| timestamp(&row["timestamp"]));
                record.cwd = string(payload, "cwd").map(PathBuf::from);
            }
            Some("event_msg") if payload["type"] == "user_message" => {
                let message = &payload["message"];
                if record.parent_native_id.is_some() {
                    let texts = message.as_str().into_iter().chain(
                        message
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|b| b["text"].as_str()),
                    );
                    if let Some((text, title)) = texts
                        .filter_map(|t| arco_agent_api::child_task_title(t).map(|title| (t, title)))
                        .next()
                    {
                        record.preview = Some(text.trim().chars().take(300).collect());
                        record.title = title;
                        break;
                    }
                    continue;
                }
                record.preview = first_text(message);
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
    Ok(Some(record))
}

pub(super) fn source_kind(source: &Value, origin: Option<&str>) -> ThreadSource {
    match (
        source.as_str(),
        origin.unwrap_or_default().to_ascii_lowercase().as_str(),
    ) {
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

pub(super) fn parent(source: &Value) -> Option<String> {
    string(&source["subagent"]["thread_spawn"], "parent_thread_id")
        .or_else(|| string(&source["subAgent"]["threadSpawn"], "parentThreadId"))
}

pub(super) fn json_lines<Record: serde::de::DeserializeOwned>(
    path: &Path,
) -> Result<impl Iterator<Item = Result<Record>>> {
    json_lines_limited(path, u64::MAX)
}

fn json_lines_limited<Record: serde::de::DeserializeOwned>(
    path: &Path,
    limit: u64,
) -> Result<impl Iterator<Item = Result<Record>>> {
    Ok(lines(path, limit)?.filter_map(|line| match line {
        Ok(line) => serde_json::from_slice::<Record>(&line).ok().map(Ok),
        Err(error) => Some(Err(error)),
    }))
}

pub(super) fn lines(path: &Path, limit: u64) -> Result<impl Iterator<Item = Result<Vec<u8>>>> {
    let file = File::open(path).map_err(internal)?;
    let reader: Box<dyn Read> = if path.extension().is_some_and(|ext| ext == "zst") {
        Box::new(zstd::Decoder::new(file).map_err(internal)?)
    } else {
        Box::new(file)
    };
    Ok(
        BufReader::new(arco_agent_api::blocking::Reader(reader.take(limit)))
            .split(b'\n')
            .map(|line| {
                arco_agent_api::blocking::check()?;
                line.map_err(internal)
            }),
    )
}

pub(super) fn valid_rollout(path: &Path, id: &str) -> bool {
    rollout_id(path) == Some(id) && path.symlink_metadata().is_ok_and(|meta| meta.is_file())
}

// A copied state DB may still point to a rollout in the original account. Resolve only
// the fallback paths from that table, never every file from a directory scan.
pub(super) fn valid_state_rollout(path: &Path, id: &str, profile_root: Option<&Path>) -> bool {
    let Some(root) = profile_root else {
        return valid_rollout(path, id);
    };
    valid_rollout(path, id)
        && root
            .canonicalize()
            .is_ok_and(|root| path.canonicalize().is_ok_and(|path| path.starts_with(root)))
}

pub(super) fn rollout_parts(
    root: &Path,
    id: &str,
    cached: Option<Vec<PathBuf>>,
) -> Result<Vec<PathBuf>> {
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
    cache: &StoreCache,
) -> Result<ThreadUsage> {
    let known_empty = cached.as_ref().is_some_and(Vec::is_empty);
    let mut parts = rollout_parts(root, id, cached)?;
    if parts.is_empty() && !known_empty {
        parts.extend(state_rollout(root, id, profile)?);
    }
    Ok(cache.usage(&parts, None)?.usage)
}

pub(in crate::history) fn fallback(
    root: &Path,
    id: &str,
    cached: Option<Vec<PathBuf>>,
    profile: bool,
    cache: &StoreCache,
) -> Result<Option<Transcript>> {
    let known_empty = cached.as_ref().is_some_and(Vec::is_empty);
    let mut parts = rollout_parts(root, id, cached)?;
    let compressed = parts
        .iter()
        .any(|path| path.extension().is_some_and(|ext| ext == "zst"));
    let rollout = if compressed {
        let transcript = read_rollouts(&parts, id)?;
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
            let Some(projection) = &projection else {
                return read_rollouts(&parts, id);
            };
            let last_turn = projection.items.last().and_then(|i| i.turn_id.as_deref());
            cache.usage(&parts, last_turn)
        },
        Ok,
    );
    merge_projection(projection, rollout, projection_error)
}

fn merge_projection(
    projection: Option<Transcript>,
    rollout: Result<Transcript>,
    projection_error: Option<arco_agent_api::AgentError>,
) -> Result<Option<Transcript>> {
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

pub(super) fn read_projection_page(
    conn: &Connection,
    id: &str,
    before: u64,
    limit: usize,
    defer: bool,
) -> Result<ThreadItemsResult> {
    let mut stmt = projection_statement(conn, true)?;
    decode_page(&mut stmt, id, before, limit, defer)
}

pub(super) fn decode_page(
    stmt: &mut rusqlite::Statement<'_>,
    id: &str,
    before: u64,
    limit: usize,
    defer: bool,
) -> Result<ThreadItemsResult> {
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

#[test]
fn former_originators_keep_their_source() {
    for old in ["verre", "vetro"] {
        assert_eq!(
            source_kind(&Value::String("vscode".into()), Some(old)),
            ThreadSource::Arco
        );
        assert_eq!(
            serde_json::from_value::<ThreadSource>(old.into()).unwrap(),
            ThreadSource::Arco
        );
    }
}
