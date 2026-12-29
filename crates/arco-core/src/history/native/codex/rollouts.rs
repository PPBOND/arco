use super::*;

pub(super) fn visit_rollouts(
    dir: &Path,
    mut visit: impl FnMut(&str, PathBuf, &fs::DirEntry),
) -> Result<()> {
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
                    visit(id, entry.path(), &entry);
                }
            }
        }
    }
    Ok(())
}

/// The mark of a file that was just listed. Asking the file system for every one of them takes
/// most of a scan. Windows is late to note in a folder how a file that is still open grew, and
/// Codex keeps the file of a running conversation open, so there only a compressed one, which is
/// complete, goes by its folder.
pub(super) fn listed_mark(path: &Path, entry: &fs::DirEntry) -> Option<String> {
    let complete = cfg!(unix) || path.extension().is_some_and(|ext| ext == "zst");
    let listed = complete.then(|| entry.metadata().ok()).flatten();
    match listed {
        Some(metadata) => crate::history::metadata_mark(&metadata),
        None => file_mark(path),
    }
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
    // A worker's state row can point into the ordinary conversation it
    // inherited. Only a worker header can tell us its assignment.
    if replacing.is_none() && parent(&meta["source"]).is_none() {
        return None;
    }
    if replacing.is_some_and(|name| {
        fallback.as_deref() != Some(name)
            && arco_agent_api::codex_worker_title(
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
    let mut described = false;
    for row in rows {
        let row = row?;
        let payload = &row["payload"];
        let another = || {
            let id = payload["id"].as_str();
            id.is_some_and(|id| id != record.native_id)
        };
        match row["type"].as_str() {
            // The copy of another conversation, which begins with that one's own header.
            Some("session_meta") if described && another() => {
                if record.parent_native_id.is_some() {
                    // What a parent knew says nothing about the task of its child.
                    break;
                }
            }
            Some("session_meta") => {
                described = true;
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
            Some("event_msg") => {
                // Recent rollouts can contain only the completed item, with no
                // legacy user_message. Never infer a title from raw model input.
                let message = match payload["type"].as_str() {
                    Some("user_message") => &payload["message"],
                    Some("item_completed") if payload["item"]["type"] == "UserMessage" => {
                        &payload["item"]["content"]
                    }
                    _ => continue,
                };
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
                let Some(preview) = first_text(message) else {
                    continue;
                };
                record.title = preview
                    .lines()
                    .next()
                    .unwrap_or(&preview)
                    .chars()
                    .take(100)
                    .collect();
                record.preview = Some(preview);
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

pub(super) fn json_lines_limited<Record: serde::de::DeserializeOwned>(
    path: &Path,
    limit: u64,
) -> Result<impl Iterator<Item = Result<Record>>> {
    Ok(lines(path, limit)?.filter_map(|line| match line {
        Ok(line) => serde_json::from_slice::<Record>(&line).ok().map(Ok),
        Err(error) => Some(Err(error)),
    }))
}

/// How much of a file is read at a time.
pub(super) const BLOCK: usize = 128 * 1024;

pub(super) fn lines(path: &Path, limit: u64) -> Result<impl Iterator<Item = Result<Vec<u8>>>> {
    lines_from(path, 0, limit)
}

/// The lines from a byte of the uncompressed file on.
pub(super) fn lines_from(
    path: &Path,
    from: u64,
    limit: u64,
) -> Result<impl Iterator<Item = Result<Vec<u8>>>> {
    let lines = reader_from(path, from, limit)?.split(b'\n');
    Ok(lines.map(|line| {
        arco_agent_api::blocking::check()?;
        line.map_err(internal)
    }))
}

pub(super) fn reader_from(path: &Path, from: u64, limit: u64) -> Result<impl BufRead> {
    let mut file = File::open(path).map_err(internal)?;
    let reader: Box<dyn Read> = if path.extension().is_some_and(|ext| ext == "zst") {
        let mut plain = zstd::Decoder::new(file).map_err(internal)?;
        let skipped = arco_agent_api::blocking::Reader((&mut plain).take(from));
        std::io::copy(&mut { skipped }, &mut std::io::sink()).map_err(internal)?;
        Box::new(plain)
    } else {
        std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(from)).map_err(internal)?;
        Box::new(file)
    };
    #[cfg(test)]
    let reader = tests::Counted(path.to_owned(), reader);
    let reader = arco_agent_api::blocking::Reader(reader.take(limit));
    Ok(BufReader::with_capacity(BLOCK, reader))
}

/// Where a file holds a line, without the end of it.
#[derive(Clone, Copy, Debug)]
pub(super) struct LineAt {
    pub offset: u64,
    pub length: u64,
    /// How many lines stand before it, from where the reading began.
    pub index: usize,
}

/// Goes through the lines from a byte of the uncompressed file on. `wants` sees the start of each
/// one, which tells of most of the long ones that nothing in them counts. Those are never in
/// memory as a whole. `visit` gets the others. The file can end in half a line.
pub(super) fn visit_lines(
    path: &Path,
    from: u64,
    mut wants: impl FnMut(u64, &[u8]) -> bool,
    mut visit: impl FnMut(LineAt, &[u8]) -> Result<()>,
) -> Result<()> {
    let mut lines = reader_from(path, from, u64::MAX)?;
    let mut line = Vec::new();
    let (mut offset, mut index) = (from, 0);
    loop {
        arco_agent_api::blocking::check()?;
        line.clear();
        let mut start = (&mut lines).take(HEAD as u64);
        start.read_until(b'\n', &mut line).map_err(internal)?;
        if line.is_empty() {
            return Ok(());
        }
        let wanted = wants(offset, &line);
        let mut read = line.len() as u64;
        if !line.ends_with(b"\n") {
            read += if wanted {
                lines.read_until(b'\n', &mut line).map_err(internal)? as u64
            } else {
                skip_line(&mut lines).map_err(internal)?.0
            };
        }
        if wanted {
            let line = line.strip_suffix(b"\n").unwrap_or(&line);
            let length = line.len() as u64;
            let at = LineAt {
                offset,
                length,
                index,
            };
            visit(at, line)?;
        }
        offset += read;
        index += 1;
    }
}

/// Reads lines again whose places are known, best in the order of the file.
pub(super) struct Again<'a> {
    path: &'a Path,
    open: Option<(u64, Box<dyn BufRead + 'a>)>,
}

impl<'a> Again<'a> {
    pub fn new(path: &'a Path) -> Self {
        Self { path, open: None }
    }

    pub fn line(&mut self, at: LineAt) -> Result<Vec<u8>> {
        /// Up to here reading on takes no longer than another look into the file.
        const NEAR: u64 = 1024 * 1024;
        // The place of a compressed line is only found by reading all that stands before it.
        let compressed = self.path.extension().is_some_and(|ext| ext == "zst");
        let open = self.open.take().filter(|(read, _)| {
            let gap = at.offset.checked_sub(*read);
            gap.is_some_and(|gap| compressed || gap <= NEAR)
        });
        let (read, mut lines) = match open {
            Some(open) => open,
            None => {
                let lines = reader_from(self.path, at.offset, u64::MAX)?;
                (at.offset, Box::new(lines) as Box<dyn BufRead + 'a>)
            }
        };
        let mut gap = (&mut lines).take(at.offset - read);
        std::io::copy(&mut gap, &mut std::io::sink()).map_err(internal)?;
        let mut line = Vec::new();
        let mut rest = (&mut lines).take(at.length);
        rest.read_to_end(&mut line).map_err(internal)?;
        if line.len() as u64 != at.length {
            return Err(internal("The history file has changed"));
        }
        self.open = Some((at.offset + at.length, lines));
        Ok(line)
    }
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
            visit_rollouts(&root.join(folder), |candidate, path, _| {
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

/// The files of a conversation, as the last scan found them if it did.
pub(in crate::history) fn conversation_files(
    root: &Path,
    id: &str,
    cached: Option<Vec<PathBuf>>,
    profile: bool,
) -> Result<Vec<PathBuf>> {
    let known_empty = cached.as_ref().is_some_and(Vec::is_empty);
    let mut files = rollout_parts(root, id, cached)?;
    if files.is_empty() && !known_empty {
        files.extend(state_rollout(root, id, profile)?);
    }
    Ok(files)
}

/// The first line of a conversation holds the tools that its client gave it.
pub(in crate::history) fn has_tool(
    root: &Path,
    id: &str,
    cached: Option<Vec<PathBuf>>,
    profile: bool,
    tool: &str,
) -> Result<bool> {
    let parts = conversation_files(root, id, cached, profile)?;
    let Some(first) = parts.first() else {
        return Ok(false);
    };
    let head = json_lines_limited::<Value>(first, 4 * 1024 * 1024)?.next();
    let tools = head
        .transpose()?
        .map(|mut row| row["payload"]["dynamic_tools"].take());
    let named = |tools: &Value| {
        let mut tools = tools.as_array().into_iter().flatten();
        tools.any(|one| one["name"] == tool)
    };
    Ok(tools.is_some_and(|tools| named(&tools)))
}

pub(in crate::history) fn usage(
    root: &Path,
    id: &str,
    cached: Option<Vec<PathBuf>>,
    profile: bool,
    cache: &StoreCache,
) -> Result<ThreadUsage> {
    let files = conversation_files(root, id, cached, profile)?;
    let spans = cache.lineage.spans(root, id, &files)?;
    Ok(cache.log(&spans)?.transcript(None).usage)
}

/// Reads a history from what Codex keeps on disk. `for_index` leaves out what no search needs, and
/// goes on from the last such read.
pub(in crate::history) fn fallback(
    root: &Path,
    id: &str,
    cached: Option<Vec<PathBuf>>,
    profile: bool,
    cache: &StoreCache,
    for_index: bool,
) -> Result<Option<Transcript>> {
    let files = conversation_files(root, id, cached, profile)?;
    let spans = cache.lineage.spans(root, id, &files)?;
    let mut projection = None;
    let mut projection_error = None;
    let mut lines = Vec::new();
    if let Some(path) = databases(root)?.history {
        let read = |conn| cache.read_spans(&conn, &path, &spans, for_index);
        match open_readonly(&path).map_err(internal).and_then(read) {
            Ok(Some((transcript, places))) => {
                projection = Some(transcript);
                lines = places;
            }
            Ok(None) => {}
            Err(error) => projection_error = Some(error),
        }
    }
    let mut mail = Vec::new();
    let rollout = match &projection {
        None => read_rollouts(&spans, id),
        Some(projection) => {
            let last_turn = projection.items.last().and_then(|i| i.turn_id.as_deref());
            cache.log(&spans).map(|log| {
                let ended = log.transcript(last_turn);
                mail = log.mail;
                ended
            })
        }
    };
    let mut history = merge_projection(projection, rollout, projection_error)?;
    if let Some(transcript) = &mut history {
        place(&mut transcript.items, &lines, &mail);
    }
    Ok(history)
}

impl StoreCache {
    /// Reads the items that Codex has prepared, together with those that it has not. Nothing comes
    /// back if older files have to be read in another way, or if an old store cannot tell whether
    /// a file is missing some.
    pub(super) fn read_spans(
        &self,
        conn: &Connection,
        store: &Path,
        spans: &[Span],
        for_index: bool,
    ) -> Result<Option<(Transcript, Vec<i64>)>> {
        // Codex can write in between, and an item would be in both places or in neither.
        let _moment = conn.unchecked_transaction().map_err(internal)?;
        if !tells_all(conn, spans)? {
            return Ok(None);
        }
        let mut transcript = Transcript {
            brief: for_index,
            ..Transcript::default()
        };
        let mut lines = Vec::new();
        for (at, span) in spans.iter().enumerate() {
            let mut items = if for_index {
                self.items.read(conn, store, span)?
            } else {
                read_span(conn, store.parent(), span, Payload::All)?
            };
            let rest = self.lineage.whole_rest(conn, span)?;
            if !rest.changed.is_empty() {
                for (_, item) in &mut items {
                    if let Some(later) = rest.changed.get(&item.id) {
                        item.kind = later.kind.clone();
                    }
                }
            }
            let more = rest.items.into_iter();
            items.extend(more.filter(|(_, item)| !for_index || is_indexed(&item.kind)));
            let range = (span.first, span.end);
            items.extend(turn_ends(conn, span, range, &spans[at + 1..])?);
            items.sort_by_key(|(line, _)| *line);
            lines.reserve(items.len());
            transcript.items.reserve(items.len());
            for (line, item) in items {
                lines.push(line);
                transcript.items.push(item);
            }
        }
        // Files of whole items hold no more than this. A conversation can have only begun.
        let all = spans.iter().all(|span| span.whole_items);
        let shown = |item: &ItemDraft| !matches!(item.kind, ItemKind::TurnEnd { .. });
        let any = transcript.items.iter().any(shown);
        Ok((all || any).then_some((transcript, lines)))
    }
}

/// Codex compresses a file that it is done with. An old store does not say whether all of it had
/// been prepared by then.
pub(super) fn tells_all(conn: &Connection, spans: &[Span]) -> Result<bool> {
    for span in spans {
        let compressed = span.path.as_ref();
        let compressed = compressed.is_some_and(|path| path.extension() == Some("zst".as_ref()));
        if compressed && reach(conn, &span.file)? == Reach::Unknown {
            return Ok(false);
        }
    }
    Ok(true)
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
            // An old store does not say where turns ended. Others have this one already, and it can
            // stand before an item that came late.
            if let Some(end) = rollout.items.pop()
                && matches!(end.kind, ItemKind::TurnEnd { .. })
                && end.turn_id.is_some()
                && transcript
                    .items
                    .last()
                    .is_some_and(|tail| tail.turn_id == end.turn_id)
                && !transcript.items.iter().rev().any(|item| item.id == end.id)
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

/// Reads the newest `limit` items before `before`, which counts lines from one. Nothing comes back
/// if an old store cannot tell whether it has all of them. Also says whether all of them came from
/// the store. `root` is Codex's folder.
pub(super) fn read_page(
    conn: &Connection,
    root: Option<&Path>,
    lineage: &Lineage,
    spans: &[Span],
    (before, limit): (u64, usize),
    defer: bool,
) -> Result<(ThreadItemsResult, bool)> {
    let mut found: Vec<Placed> = Vec::new();
    let mut prepared_all = true;
    let _moment = conn.unchecked_transaction().map_err(internal)?;
    if !tells_all(conn, spans)? {
        let page = ThreadItemsResult {
            seq: None,
            items: Vec::new(),
            has_more: false,
        };
        return Ok((page, true));
    }
    let before = i64::try_from(before.saturating_sub(1)).unwrap_or(i64::MAX);
    for (at, span) in spans.iter().enumerate().rev() {
        let end = span.end.min(before);
        if end <= span.first {
            continue;
        }
        // One more than fits tells whether there are earlier ones.
        let room = limit + 1 - found.len();
        let rest = lineage.rest(conn, span)?;
        prepared_all &= rest.is_empty();
        let later = rest.items.partition_point(|item| item.line < end);
        let mut part = rest.items(&rest.items[later.saturating_sub(room)..later])?;
        for (_, item) in &mut part {
            if defer && let ItemKind::ToolCall(tool) = &mut item.kind {
                crate::transcript::page::defer_output(tool);
            }
        }
        let payload = if defer {
            Payload::Starts
        } else {
            Payload::Page
        };
        let mut stmt = select_items(conn, payload)?;
        let mut starts = Starts::new(conn, root, span);
        let range = rusqlite::params![span.file, span.first, end];
        let mut rows = stmt.query(range).map_err(internal)?;
        let (mut prepared, mut first) = (0, span.first);
        while prepared < room
            && let Some(row) = rows.next().map_err(internal)?
        {
            arco_agent_api::blocking::check()?;
            if let Some(mut item) = starts.item(row, defer)? {
                if let Some(later) = rest.later(&item.id)? {
                    item.kind = later.kind;
                    if defer && let ItemKind::ToolCall(tool) = &mut item.kind {
                        crate::transcript::page::defer_output(tool);
                    }
                }
                let line = row.get(4).map_err(internal)?;
                part.push((line, item));
                prepared += 1;
                if prepared == room {
                    first = line;
                }
            }
        }
        part.extend(turn_ends(conn, span, (first, end), &spans[at + 1..])?);
        part.sort_by_key(|(line, _)| std::cmp::Reverse(*line));
        found.extend(part);
        if found.len() > limit {
            break;
        }
    }
    let has_more = found.len() > limit;
    found.truncate(limit);
    let mut items = Vec::with_capacity(found.len());
    for (line, draft) in found.into_iter().rev() {
        items.push(Item {
            id: draft.id,
            ordinal: u64::try_from(line).map_err(internal)? + 1,
            ts: draft.ts,
            turn_id: draft.turn_id,
            kind: draft.kind,
        });
    }
    Ok((
        ThreadItemsResult {
            items,
            has_more,
            seq: None,
        },
        prepared_all,
    ))
}

/// A page of a conversation in one file.
#[cfg(test)]
pub(super) fn read_projection_page(
    conn: &Connection,
    id: &str,
    before: u64,
    limit: usize,
    defer: bool,
) -> Result<ThreadItemsResult> {
    let (whole, lineage) = ([Span::whole(id, None)], Lineage::default());
    let page = read_page(conn, None, &lineage, &whole, (before, limit), defer)?;
    Ok(page.0)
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
