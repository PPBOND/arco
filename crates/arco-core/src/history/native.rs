use std::{
    collections::HashMap,
    fs::{self, File},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use serde_json::Value;
use arco_agent_api::{Result, SessionRecord};
use arco_proto::ThreadSource;

use super::{Fingerprint, file_mark, modified_ms};
use crate::internal;

#[cfg(feature = "acp")]
pub(super) mod deepseek;

#[derive(Default)]
pub(super) struct Inventory {
    pub authoritative: bool,
    pub antigravity_disk_scanned: bool,
    #[cfg(feature = "codex")]
    pub codex_sources: HashMap<String, usize>,
    pub files: HashMap<String, NativeFile>,
    pub errors: Vec<String>,
}

pub(super) struct NativeFile {
    pub record: Option<SessionRecord>,
    pub paths: Vec<PathBuf>,
    pub mark: String,
    pub archived: bool,
}

pub(super) fn inventory(agent: &str, roots: &[PathBuf]) -> Result<Inventory> {
    arco_agent_api::blocking::check()?;
    let mut inventory = Inventory::default();
    match agent {
        "claude" if !roots.is_empty() => {
            for root in roots {
                arco_agent_api::blocking::check()?;
                for project in paths(root)?
                    .into_iter()
                    .filter(|path| path.is_dir() && !path.is_symlink())
                {
                    for path in paths(&project)? {
                        arco_agent_api::blocking::check()?;
                        let Some(id) = path.file_stem().and_then(|id| id.to_str()).filter(|id| {
                            uuid(id) && path.extension().is_some_and(|ext| ext == "jsonl")
                        }) else {
                            continue;
                        };
                        let mut extra = Fingerprint::new("history.claude-sidechains.v1");
                        for sidechain in paths(&path.with_extension("").join("subagents"))? {
                            arco_agent_api::blocking::check()?;
                            if let Some(mark) = file_mark(&sidechain) {
                                extra.field(sidechain.as_os_str().as_encoded_bytes());
                                extra.field(mark.as_bytes());
                            }
                        }
                        insert_file(
                            &mut inventory.files,
                            id.into(),
                            vec![path],
                            extra.finish(),
                            false,
                        );
                    }
                }
            }
            inventory.authoritative = true;
        }
        "antigravity" => {
            for root in roots {
                for path in paths(&root.join("conversations"))? {
                    if path.extension().is_none_or(|extension| extension != "db") {
                        continue;
                    }
                    let Some(id) = path.file_stem().and_then(|id| id.to_str()) else {
                        continue;
                    };
                    let wal = file_mark(&path.with_extension("db-wal")).unwrap_or_default();
                    if !insert_file(
                        &mut inventory.files,
                        id.into(),
                        vec![path.clone()],
                        wal,
                        false,
                    ) {
                        inventory
                            .errors
                            .push(format!("Could not stat {}", path.display()));
                    }
                }
            }
            inventory.antigravity_disk_scanned = !roots.is_empty();
        }
        #[cfg(feature = "acp")]
        "deepseek" if !roots.is_empty() => deepseek::inventory(&roots[0], &mut inventory),
        #[cfg(feature = "codex")]
        agent if super::is_codex(agent) && !roots.is_empty() => {
            let profile = crate::registry::is_codex_profile(agent);
            inventory = codex::inventory(&roots[0], profile)?;
            for (index, root) in roots.iter().enumerate().skip(1) {
                let extra = codex::inventory(root, profile)?;
                inventory.authoritative &= extra.authoritative;
                inventory.errors.extend(extra.errors);
                for (id, file) in extra.files {
                    if let std::collections::hash_map::Entry::Vacant(slot) =
                        inventory.files.entry(id)
                    {
                        inventory.codex_sources.insert(slot.key().clone(), index);
                        slot.insert(file);
                    }
                }
            }
        }
        _ => {}
    }
    for file in inventory.files.values_mut() {
        arco_agent_api::blocking::check()?;
        file.mark = super::native_mark(&file.mark);
    }
    Ok(inventory)
}

fn paths(path: &Path) -> Result<Vec<PathBuf>> {
    match fs::read_dir(path) {
        Ok(entries) => {
            let mut entries = entries
                .map(|entry| {
                    arco_agent_api::blocking::check_io()?;
                    entry.map(|entry| entry.path())
                })
                .collect::<std::io::Result<Vec<_>>>()
                .map_err(internal)?;
            entries.sort_unstable();
            Ok(entries)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(internal(error)),
    }
}

fn uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn insert_file(
    files: &mut HashMap<String, NativeFile>,
    id: String,
    paths: Vec<PathBuf>,
    extra: String,
    archived: bool,
) -> bool {
    let path = &paths[0];
    let Some(mark) = file_mark(path) else {
        return false;
    };
    insert_marked_file(files, id, paths, &mark, extra, archived);
    true
}

fn insert_marked_file(
    files: &mut HashMap<String, NativeFile>,
    id: String,
    paths: Vec<PathBuf>,
    mark: &str,
    extra: String,
    archived: bool,
) {
    let path = &paths[0];
    if files
        .get(&id)
        .and_then(|file| file.paths.first())
        .is_some_and(|previous| modified_ms(previous) > modified_ms(path))
    {
        return;
    }
    files.insert(
        id,
        NativeFile {
            record: None,
            mark: format!("{archived}:{}{mark}{extra}", path.display()),
            paths,
            archived,
        },
    );
}

pub(super) fn file_record(
    agent: &str,
    paths: &[PathBuf],
    id: String,
) -> Result<Option<SessionRecord>> {
    arco_agent_api::blocking::check()?;
    if agent == "claude" {
        return claude_record(&paths[0], id);
    }
    #[cfg(feature = "acp")]
    if agent == "deepseek" {
        return deepseek::record(&paths[0], &id).map(Some);
    }
    #[cfg(feature = "codex")]
    if super::is_codex(agent) {
        return codex::rollout_record(paths, id);
    }
    Ok(None)
}

fn blank(id: String, path: &Path, title: &str) -> SessionRecord {
    blank_at(id, modified_ms(path), title)
}

fn blank_at(id: String, updated_at: i64, title: &str) -> SessionRecord {
    SessionRecord {
        native_id: id,
        title: title.into(),
        preview: None,
        cwd: None,
        created_at: None,
        updated_at,
        source: ThreadSource::Unknown,
        origin: None,
        model: None,
        resumable: false,
        parent_native_id: None,
        internal: false,
    }
}

fn string(value: &Value, key: &str) -> Option<String> {
    value[key]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
}

fn timestamp(value: &Value) -> Option<i64> {
    timestamp_text(value.as_str()?)
}

fn timestamp_text(value: &str) -> Option<i64> {
    let instant = humantime::parse_rfc3339_weak(value).ok()?;
    Some(instant.duration_since(super::UNIX_EPOCH).ok()?.as_millis() as i64)
}

fn first_text(value: &Value) -> Option<String> {
    value
        .as_str()
        .or_else(|| {
            value
                .as_array()?
                .iter()
                .find_map(|block| block["text"].as_str().filter(|text| !text.is_empty()))
        })
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(|text| text.chars().take(300).collect())
}

/// Claude later rewrites untimestamped metadata rows (titles, tool lists, lineage),
/// so file mtime overstates activity. The newest recorded event time is authoritative.
fn latest_timestamp(line: &[u8]) -> Option<i64> {
    static KEY: std::sync::LazyLock<memchr::memmem::Finder<'static>> =
        std::sync::LazyLock::new(|| memchr::memmem::Finder::new(br#""timestamp":""#));
    KEY.find_iter(line)
        .filter_map(|start| {
            let value = &line[start + KEY.needle().len()..];
            let end = memchr::memchr(b'"', &value[..value.len().min(40)])?;
            let text = std::str::from_utf8(&value[..end]).ok()?;
            timestamp(&Value::String(text.into()))
        })
        .max()
}

fn claude_record(path: &Path, id: String) -> Result<Option<SessionRecord>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(internal(error)),
    };
    let mut record = blank(id, path, "Claude session");
    let mut title = None;
    let mut generated = None;
    let mut fallback = None;
    let mut last_activity = None;
    for line in BufReader::new(arco_agent_api::blocking::Reader(file)).split(b'\n') {
        arco_agent_api::blocking::check()?;
        let Ok(line) = line else { break };
        last_activity = last_activity.max(latest_timestamp(&line));
        if ![
            b"\"custom-title\"".as_slice(),
            b"\"ai-title\"",
            b"\"summary\"",
            b"\"relocated\"",
            b"\"last-prompt\"",
            b"\"user\"",
            b"\"assistant\"",
        ]
        .iter()
        .any(|tag| {
            line.get(..160)
                .unwrap_or(&line)
                .windows(tag.len())
                .any(|window| window == *tag)
        }) {
            continue;
        }
        let Ok(row) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if row["isSidechain"] == true {
            continue;
        }
        match row["type"].as_str() {
            Some("custom-title") => title = string(&row, "customTitle").or(title),
            Some("ai-title") => generated = string(&row, "aiTitle").or(generated),
            Some("summary") => generated = string(&row, "summary").or(generated),
            Some("last-prompt") if fallback.is_none() => fallback = string(&row, "lastPrompt"),
            Some("relocated") => {
                record.cwd = string(&row, "relocatedCwd")
                    .map(PathBuf::from)
                    .or(record.cwd)
            }
            Some("user" | "assistant") => {
                if record.cwd.is_none() {
                    record.cwd = string(&row, "cwd").map(PathBuf::from);
                }
                if record.origin.is_none() {
                    record.origin = string(&row, "entrypoint");
                }
                record.created_at = record.created_at.or_else(|| timestamp(&row["timestamp"]));
                record.parent_native_id = record
                    .parent_native_id
                    .or_else(|| string(&row, "parentSessionId"));
                if row["type"] == "assistant" && record.model.is_none() {
                    record.model =
                        string(&row["message"], "model").filter(|model| !model.starts_with('<'));
                }
                if row["type"] == "user"
                    && record.preview.is_none()
                    && ![
                        "isSynthetic",
                        "isMeta",
                        "isVisibleInTranscriptOnly",
                        "isCompactSummary",
                    ]
                    .iter()
                    .any(|key| row[*key] == true)
                {
                    record.preview = first_text(&row["message"]["content"]).filter(|text| {
                        !text.starts_with("<local-command-")
                            && !text.starts_with("<task-notification>")
                    });
                }
            }
            _ => {}
        }
    }
    arco_agent_api::blocking::check()?;
    record.resumable = record.cwd.is_some();
    record.preview = record.preview.or(fallback);
    if let Some(last_activity) = last_activity {
        record.updated_at = last_activity;
    }
    record.source = match record.origin.as_deref() {
        Some("cli") => ThreadSource::Cli,
        Some("sdk-cli" | "sdk-ts" | "sdk-py" | "print") => ThreadSource::Exec,
        Some("claude-desktop" | "claude-desktop-3p" | "local-agent" | "cowork") => {
            ThreadSource::Desktop
        }
        Some("claude-vscode" | "claude-jetbrains" | "vscode" | "jetbrains") => ThreadSource::Ide,
        Some("remote" | "remote_baku" | "remote_cowork" | "github-action") => ThreadSource::Cloud,
        _ => ThreadSource::Unknown,
    };
    if let Some(name) = title.or(generated).or_else(|| {
        record
            .preview
            .as_ref()?
            .lines()
            .next()
            .map(|line| line.chars().take(100).collect())
    }) {
        record.title = name;
    }
    Ok(
        (record.cwd.is_some() || record.created_at.is_some() || record.preview.is_some())
            .then_some(record),
    )
}

#[cfg(feature = "codex")]
pub(super) use codex::{
    fallback as codex_fallback, projection_find as codex_projection_find,
    projection_page as codex_projection_page, usage as codex_usage,
};

#[cfg(feature = "codex")]
mod codex;

#[cfg(feature = "codex")]
pub(crate) use codex::thread_home;

#[cfg(test)]
mod fingerprint_tests {
    use super::*;

    #[test]
    fn claude_sidechain_fingerprints_are_bounded_stable_and_change_on_add_modify_remove() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        let id = "00000000-0000-4000-8000-000000000001";
        let path = project.join(format!("{id}.jsonl"));
        fs::create_dir_all(&project).unwrap();
        fs::write(&path, b"{}\n").unwrap();
        let mark = || {
            inventory("claude", &[root.path().to_owned()])
                .unwrap()
                .files
                .remove(id)
                .unwrap()
                .mark
        };
        let empty = mark();
        assert_eq!(empty.len(), 64);
        assert_eq!(empty, mark());
        let sidechains = path.with_extension("").join("subagents");
        fs::create_dir_all(&sidechains).unwrap();
        let child = sidechains.join("agent-child.jsonl");
        fs::write(&child, b"first sidechain\n").unwrap();
        let added = mark();
        assert_eq!(added.len(), 64);
        assert_ne!(added, empty);
        assert_eq!(added, mark());
        fs::write(&child, b"changed sidechain with a different length\n").unwrap();
        let changed = mark();
        assert_ne!(changed, added);
        fs::remove_file(child).unwrap();
        assert_eq!(mark(), empty);
    }
}
