use super::*;

pub(super) fn session_record(
    file: File,
    id: &str,
    rewound: &HashSet<String>,
) -> io::Result<(SessionRecord, bool)> {
    let mut record = initial_record(&file, id)?;
    let mut title = None;
    let mut summary = None;
    let mut fallback_prompt = None;
    let mut last_activity = None;
    let mut has_cut = false;
    scan(file, |line| {
        if let Some(latest) = latest_timestamp(line) {
            last_activity = last_activity.max(Some(latest));
        }
        if should_skip_line(line, &record) {
            return;
        }
        let Ok(row) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        if row["isSidechain"] == true {
            return;
        }
        match string(&row, "type") {
            Some("custom-title") => title = nonempty(&row, "customTitle").or(title.take()),
            Some("ai-title") if rewound.is_empty() => {
                summary = nonempty(&row, "aiTitle").or(summary.take())
            }
            Some("summary") if rewound.is_empty() => {
                summary = nonempty(&row, "summary").or(summary.take())
            }
            Some("last-prompt") => {
                has_cut |= row["rewound"] == true && row["cutUuid"].is_string();
                if rewound.is_empty() && fallback_prompt.is_none() {
                    fallback_prompt = nonempty(&row, "lastPrompt");
                }
            }
            Some("relocated") => {
                if let Some(cwd) = string(&row, "relocatedCwd") {
                    record.cwd = Some(cwd.into());
                }
            }
            Some("user" | "assistant") => apply_transcript_row(&mut record, &row, rewound),
            _ => {}
        }
    })?;
    if let Some(last_activity) = last_activity {
        record.updated_at = last_activity;
    }
    record.source = source(record.origin.as_deref());
    record.preview = record.preview.or(fallback_prompt);
    assign_title(&mut record, title, summary);
    record.resumable = record.cwd.is_some();
    Ok((record.classify("claude"), has_cut))
}

fn initial_record(file: &File, id: &str) -> io::Result<SessionRecord> {
    let updated_at = file
        .metadata()?
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or_default();
    Ok(SessionRecord {
        native_id: id.into(),
        title: String::new(),
        preview: None,
        cwd: None,
        created_at: None,
        updated_at,
        source: ThreadSource::Unknown,
        origin: None,
        model: None,
        resumable: true,
        parent_native_id: None,
        internal: false,
    })
}

fn assign_title(
    record: &mut arco_agent_api::SessionRecord,
    title: Option<String>,
    summary: Option<String>,
) {
    record.title = title
        .or(summary)
        .or_else(|| {
            record.preview.as_ref().map(|preview| {
                preview
                    .lines()
                    .next()
                    .unwrap_or(preview)
                    .chars()
                    .take(100)
                    .collect()
            })
        })
        .unwrap_or_else(|| "Claude session".into());
}

fn apply_transcript_row(
    record: &mut arco_agent_api::SessionRecord,
    row: &Value,
    rewound: &HashSet<String>,
) {
    record.cwd = record
        .cwd
        .take()
        .or_else(|| string(row, "cwd").map(PathBuf::from));
    record.created_at = record.created_at.or_else(|| timestamp(row));
    if record.origin.is_none() {
        record.origin = nonempty(row, "entrypoint");
    }
    if string(row, "uuid").is_some_and(|id| rewound.contains(id)) {
        return;
    }
    if row["type"] == "assistant" && record.model.is_none() {
        record.model = string(&row["message"], "model")
            .filter(|model| !model.starts_with('<'))
            .map(str::to_owned);
    }
    if record.preview.is_none() && row["type"] == "user" && !synthetic_user(row) {
        record.preview = first_prompt(&row["message"]["content"]);
    }
}

fn should_skip_line(line: &[u8], record: &arco_agent_api::SessionRecord) -> bool {
    !has_type(line, |kind| match kind {
        b"custom-title" | b"ai-title" | b"summary" | b"relocated" => true,
        b"last-prompt" => true,
        b"user" => record.preview.is_none(),
        b"assistant" => record.model.is_none(),
        _ => false,
    })
}

/// Metadata rows that Claude rewrites later (titles, tool lists, lineage) carry no
/// timestamp, so file mtime overstates activity. Use the newest recorded event instead.
pub(super) fn latest_timestamp(line: &[u8]) -> Option<i64> {
    static KEY: std::sync::LazyLock<memmem::Finder<'static>> =
        std::sync::LazyLock::new(|| memmem::Finder::new(b"\"timestamp\":\""));
    KEY.find_iter(line)
        .filter_map(|start| {
            let value = &line[start + KEY.needle().len()..];
            let end = memchr::memchr(b'"', &value[..value.len().min(40)])?;
            crate::events::iso_millis(std::str::from_utf8(&value[..end]).ok()?)
        })
        .max()
}

pub(super) fn first_prompt(content: &Value) -> Option<String> {
    let blocks = user_content(content);
    if injected_user(content, &blocks).is_some() {
        return None;
    }
    blocks.into_iter().find_map(|block| match block {
        ContentBlock::Text { text } if !text.trim().is_empty() => {
            Some(text.trim().chars().take(300).collect())
        }
        _ => None,
    })
}

pub(super) fn nonempty(row: &Value, key: &str) -> Option<String> {
    string(row, key)
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

pub(super) fn source(label: Option<&str>) -> ThreadSource {
    match label {
        Some("cli") => ThreadSource::Cli,
        Some("sdk-cli" | "sdk-ts" | "sdk-py" | "print") => ThreadSource::Exec,
        Some("claude-desktop" | "claude-desktop-3p" | "local-agent" | "cowork") => {
            ThreadSource::Desktop
        }
        Some("claude-vscode" | "claude-jetbrains" | "vscode" | "jetbrains") => ThreadSource::Ide,
        Some("remote" | "remote_baku" | "remote_cowork" | "github-action") => ThreadSource::Cloud,
        _ => ThreadSource::Unknown,
    }
}

pub(super) fn locate(root: &Path, id: &str) -> Result<Option<PathBuf>> {
    validate_id(id)?;
    let name = format!("{id}.jsonl");
    let files = session_files(root, Some(&name)).map_err(io_error)?;
    Ok(files
        .into_iter()
        .max_by_key(|path| path.metadata().and_then(|meta| meta.modified()).ok()))
}

pub(super) fn session_files(root: &Path, name: Option<&str>) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for project in paths(root)? {
        arco_agent_api::blocking::check_io()?;
        if !project.is_dir() {
            continue;
        }
        if let Some(name) = name {
            let path = project.join(name);
            if path.is_file() {
                files.push(path);
            }
        } else {
            files.extend(
                paths(&project)?
                    .into_iter()
                    .filter(|path| is_jsonl(path) && path.is_file()),
            );
        }
    }
    Ok(files)
}

pub(super) fn paths(dir: &Path) -> io::Result<Vec<PathBuf>> {
    if dir.as_os_str().is_empty() {
        return Ok(Vec::new());
    }
    match fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|entry| {
                arco_agent_api::blocking::check_io()?;
                entry.map(|entry| entry.path())
            })
            .collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

pub(super) fn open_optional(path: &Path) -> io::Result<Option<File>> {
    match File::open(path) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn not_found() -> AgentError {
    AgentError::new(ErrorCode::NotFound, "Claude session history not found")
}

pub(super) fn is_jsonl(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "jsonl")
}

pub(super) fn scan(file: File, mut row: impl FnMut(&[u8])) -> io::Result<()> {
    let mut reader = BufReader::with_capacity(64 * 1024, arco_agent_api::blocking::Reader(file));
    let mut line = Vec::new();
    loop {
        arco_agent_api::blocking::check_io()?;
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        row(&line);
        arco_agent_api::blocking::check_io()?;
    }
}

/// Calls `row` for each newline-terminated line in `[start, end)`. Returns where the last of
/// them ends and the unterminated rest, which a writer may still be completing.
pub(super) fn scan_range(
    file: &File,
    start: u64,
    end: u64,
    mut row: impl FnMut(&[u8]),
) -> io::Result<(u64, Vec<u8>)> {
    let mut reader = file;
    reader.seek(SeekFrom::Start(start))?;
    let mut reader = BufReader::with_capacity(
        64 * 1024,
        arco_agent_api::blocking::Reader(reader.take(end.saturating_sub(start))),
    );
    let mut complete = start;
    let mut line = Vec::new();
    loop {
        arco_agent_api::blocking::check_io()?;
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        if line.last() != Some(&b'\n') {
            return Ok((complete, line));
        }
        complete += read as u64;
        row(&line);
    }
}

pub(super) fn has_type(mut line: &[u8], matches: impl Fn(&[u8]) -> bool) -> bool {
    let kind = |tail: &[u8]| {
        let Some(value) = trim_start(tail).strip_prefix(b":") else {
            return false;
        };
        let Some(quoted) = trim_start(value).strip_prefix(b"\"") else {
            return false;
        };
        let Some(end) = memchr::memchr(b'"', &quoted[..quoted.len().min(48)]) else {
            return false;
        };
        matches(&quoted[..end])
    };
    if let Some(first) = line.strip_prefix(b"{\"type\"") {
        return kind(first);
    }
    static TYPE: std::sync::LazyLock<memmem::Finder<'static>> =
        std::sync::LazyLock::new(|| memmem::Finder::new(b"\"type\""));
    while let Some(index) = TYPE.find(line) {
        line = &line[index + 6..];
        if kind(line) {
            return true;
        }
    }
    false
}

pub(super) fn trim_start(bytes: &[u8]) -> &[u8] {
    &bytes[bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(bytes.len())..]
}
