use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};
// The Codex reader takes these through `use super::*`.
#[cfg(feature = "codex")]
use std::{
    fs::File,
    io::{BufRead, BufReader},
};

use arco_agent_api::{Result, SessionRecord};
use arco_proto::ThreadSource;
use serde_json::Value;

use super::{Fingerprint, file_mark, modified_ms};
use crate::internal;

mod claude;
#[cfg(any(feature = "codex", feature = "pi"))]
mod place;
#[cfg(any(feature = "codex", feature = "pi"))]
pub(super) use place::ReadPlace;
#[cfg(feature = "codex")]
use place::identity;
#[cfg(feature = "acp")]
pub(super) mod deepseek;
#[cfg(any(feature = "claude", feature = "pi"))]
pub(super) mod scanned;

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
    /// What `file_mark` says of the first path.
    #[cfg(feature = "codex")]
    pub stamp: String,
    pub archived: bool,
}

/// What one read of the agents' own stores leaves in memory for the next.
#[derive(Default)]
pub(crate) struct ReadCache {
    #[cfg(any(feature = "claude", feature = "pi"))]
    pub(super) scanned: scanned::Scanned,
    #[cfg(feature = "pi")]
    pub(super) pi: super::ingest::pi::Files,
    #[cfg(feature = "codex")]
    pub(super) codex: codex::StoreCache,
}

impl ReadCache {
    /// Lets go of what nobody has asked for in a while.
    pub(crate) fn expire(&self) {
        #[cfg(feature = "codex")]
        self.codex.expire();
    }
}

pub(super) fn inventory(
    agent: &str,
    roots: &[PathBuf],
    #[cfg_attr(not(any(feature = "codex", feature = "pi")), expect(unused_variables))]
    cache: &ReadCache,
) -> Result<Inventory> {
    arco_agent_api::blocking::check()?;
    let mut inventory = Inventory::default();
    match arco_proto::harness_of(agent) {
        "claude" if !roots.is_empty() => {
            add_profile_roots(roots, &mut inventory)?;
            inventory.authoritative = true;
        }
        #[cfg(feature = "pi")]
        "pi" if !roots.is_empty() => {
            for path in arco_agent_pi::session_files(&roots[0]).map_err(internal)? {
                if let Some(id) = arco_agent_pi::session_id(&path).map(str::to_owned) {
                    let paths = vec![path.clone()];
                    if !insert_file(&mut inventory.files, id, paths, String::new(), false) {
                        missing(&mut inventory, &path);
                    }
                }
            }
            inventory.authoritative = true;
        }
        "antigravity" => {
            add_native_roots(roots, &mut inventory)?;
            inventory.antigravity_disk_scanned = !roots.is_empty();
        }
        #[cfg(feature = "acp")]
        "deepseek" if !roots.is_empty() => deepseek::inventory(&roots[0], &mut inventory),
        #[cfg(feature = "codex")]
        "codex" if !roots.is_empty() => {
            let profile = arco_proto::is_added_agent(agent);
            inventory = codex::inventory(&roots[0], profile, &cache.codex)?;
            for (index, root) in roots.iter().enumerate().skip(1) {
                let extra = codex::inventory(root, profile, &cache.codex)?;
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
        #[cfg(feature = "pi")]
        if agent == "pi" {
            cache.pi.preview(file)?;
        }
    }
    Ok(inventory)
}

fn add_profile_roots(
    roots: &[PathBuf],
    inventory: &mut crate::history::native::Inventory,
) -> Result<()> {
    for root in roots {
        arco_agent_api::blocking::check()?;
        for project in paths(root)?
            .into_iter()
            .filter(|path| path.is_dir() && !path.is_symlink())
        {
            for path in paths(&project)? {
                arco_agent_api::blocking::check()?;
                let Some(id) = path
                    .file_stem()
                    .and_then(|id| id.to_str())
                    .filter(|id| uuid(id) && path.extension().is_some_and(|ext| ext == "jsonl"))
                else {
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
                let paths = vec![path.clone()];
                if !insert_file(
                    &mut inventory.files,
                    id.into(),
                    paths,
                    extra.finish(),
                    false,
                ) {
                    missing(inventory, &path);
                }
            }
        }
    }
    Ok(())
}

fn add_native_roots(
    roots: &[PathBuf],
    inventory: &mut crate::history::native::Inventory,
) -> Result<()> {
    for root in roots {
        for path in paths(&root.join("conversations"))? {
            if path.extension().is_none_or(|extension| extension != "db") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|id| id.to_str()) else {
                continue;
            };
            let wal = file_mark(&path.with_extension("db-wal")).unwrap_or_default();
            // Read conversations indexed before refusals were recorded once more.
            let extra = format!("{wal}:refusals");
            if !insert_file(
                &mut inventory.files,
                id.into(),
                vec![path.clone()],
                extra,
                false,
            ) {
                inventory
                    .errors
                    .push(format!("Could not stat {}", path.display()));
            }
        }
    }
    Ok(())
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

/// A file that is there and still tells nothing leaves the list incomplete. The index would drop
/// its conversation from a complete one, with the options that the user chose.
fn missing(inventory: &mut Inventory, path: &Path) {
    if path.try_exists().unwrap_or(true) {
        inventory
            .errors
            .push(format!("Could not stat {}", path.display()));
    }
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
            #[cfg(feature = "codex")]
            stamp: mark.to_owned(),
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
    if super::is_claude(agent) {
        return claude_record(&paths[0], id);
    }
    #[cfg(feature = "pi")]
    if agent == "pi" {
        return arco_agent_pi::record(&paths[0], &id);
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

#[cfg(any(feature = "acp", feature = "codex"))]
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
            timestamp_text(text)
        })
        .max()
}

fn claude_record(path: &Path, id: String) -> Result<Option<SessionRecord>> {
    claude::record(path, id)
}

fn update_metadata(record: &mut arco_agent_api::SessionRecord, row: &Value) {
    if record.cwd.is_none() {
        record.cwd = string(row, "cwd").map(PathBuf::from);
    }
    if record.origin.is_none() {
        record.origin = string(row, "entrypoint");
    }
    record.created_at = record.created_at.or_else(|| timestamp(&row["timestamp"]));
    record.parent_native_id = record
        .parent_native_id
        .take()
        .or_else(|| string(row, "parentSessionId"));
    if row["type"] == "assistant" && record.model.is_none() {
        record.model = string(&row["message"], "model").filter(|model| !model.starts_with('<'));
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
            !text.starts_with("<local-command-") && !text.starts_with("<task-notification>")
        });
    }
}

fn finish_summary(
    mut record: arco_agent_api::SessionRecord,
    title: Option<String>,
    generated: Option<String>,
) -> Result<Option<SessionRecord>> {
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

fn skip_record(line: &[u8]) -> bool {
    ![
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
            .unwrap_or(line)
            .windows(tag.len())
            .any(|window| window == *tag)
    })
}

#[cfg(feature = "codex")]
pub(crate) use codex::{PageAt, ProjectionCache, StoreCache};
#[cfg(feature = "codex")]
pub(super) use codex::{
    conversation_files as codex_files, fallback as codex_fallback, has_tool as codex_has_tool,
    read_tail, rollout_task, usage as codex_usage, went_back as codex_went_back,
};

#[cfg(feature = "codex")]
pub(super) mod codex;

#[cfg(feature = "codex")]
pub(crate) use codex::{kept_settings, thread_home};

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
            inventory("claude", &[root.path().to_owned()], &ReadCache::default())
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
