use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use arco_agent_api::{AgentError, ItemDraft, Result, SessionEvent, SessionRecord, Transcript};
use arco_proto::{ContentBlock, ThreadSource, ThreadUsage, TokenUsage, rpc::ErrorCode};
use memchr::memmem;
use serde::Deserialize;
use serde_json::Value;

use crate::{
    bad_request,
    events::{Timeline, injected_user, synthetic_user, timestamp, user_content},
    io_error, string,
    usage::{accumulate_usage, add_tokens, token_usage},
};

pub(crate) fn validate_id(id: &str) -> Result<()> {
    let valid = id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        });
    if valid {
        Ok(())
    } else {
        Err(bad_request("Invalid Claude session ID"))
    }
}

pub(crate) fn list(root: &Path) -> Result<Vec<SessionRecord>> {
    let mut records = HashMap::<String, SessionRecord>::new();
    for path in session_files(root, None).map_err(io_error)? {
        let id = path.file_stem().unwrap().to_string_lossy();
        if validate_id(&id).is_err() {
            continue;
        }
        let Some((mut record, has_cut)) = open_optional(&path)
            .and_then(|file| {
                file.map(|file| session_record(file, &id, &HashSet::new()))
                    .transpose()
            })
            .map_err(io_error)?
        else {
            continue;
        };
        if has_cut {
            let rewound = rewound_rows(&path).map_err(io_error)?;
            if !rewound.is_empty() {
                let Some(file) = open_optional(&path).map_err(io_error)? else {
                    continue;
                };
                (record, _) = session_record(file, &id, &rewound).map_err(io_error)?;
            }
        }
        if record.cwd.is_none() && record.preview.is_none() && record.created_at.is_none() {
            continue;
        }
        if records
            .get(&*id)
            .is_none_or(|existing| existing.updated_at < record.updated_at)
        {
            records.insert(id.into_owned(), record);
        }
    }
    let mut records: Vec<_> = records.into_values().collect();
    records.sort_unstable_by(|left, right| {
        right
            .updated_at
            .cmp(&left.updated_at)
            .then_with(|| left.native_id.cmp(&right.native_id))
    });
    Ok(records)
}

pub(crate) fn original_cwd(root: &Path, id: &str) -> Result<Option<PathBuf>> {
    let Some(path) = locate(root, id)? else {
        return Ok(None);
    };
    let Some(file) = open_optional(&path).map_err(io_error)? else {
        return Ok(None);
    };
    let mut cwd = None;
    scan(file, |line| {
        if has_type(line, |kind| {
            kind == b"relocated" || cwd.is_none() && matches!(kind, b"user" | b"assistant")
        }) && let Ok(row) = serde_json::from_slice::<Value>(line)
        {
            if let Some(path) = string(&row, "relocatedCwd") {
                cwd = Some(path.into());
            } else if cwd.is_none() && row["isSidechain"] != true {
                cwd = string(&row, "cwd").map(PathBuf::from);
            }
        }
    })
    .map_err(io_error)?;
    Ok(cwd)
}

pub(crate) fn read(root: &Path, id: &str, cache: &Cache) -> Result<Transcript> {
    arco_agent_api::blocking::check()?;
    let path = locate(root, id)?.ok_or_else(not_found)?;
    read_file(&path, cache)?.ok_or_else(not_found)
}

/// Nothing comes back if the file is gone.
fn read_file(path: &Path, cache: &Cache) -> Result<Option<Transcript>> {
    arco_agent_api::blocking::check()?;
    let Some(file) = open_optional(path).map_err(io_error)? else {
        return Ok(None);
    };
    let (mut transcript, rest) = main_transcript(path, &file, cache).map_err(io_error)?;
    let mut events = Vec::new();
    if !rest.is_empty() {
        transcript.row(&rest, None, &mut events);
    }
    transcript.timeline.finish_history_turn(&mut events);
    transcript.apply(&mut events);
    let sidechains = path.with_extension("").join("subagents");
    let mut agents = Vec::new();
    for sidechain in paths(&sidechains).map_err(io_error)? {
        arco_agent_api::blocking::check()?;
        let Some(name) = sidechain
            .file_stem()
            .and_then(|name| name.to_str())
            .filter(|name| name.starts_with("agent-") && is_jsonl(&sidechain))
        else {
            continue;
        };
        let meta = read_sidechain_meta(&sidechain.with_extension("meta.json")).map_err(io_error)?;
        let parent = string(&meta, "toolUseId")
            .map(str::to_owned)
            .or_else(|| {
                transcript
                    .agent_calls
                    .get(name.trim_start_matches("agent-"))
                    .cloned()
            })
            .unwrap_or_else(|| format!("subagent:{name}"));
        let depth = meta["spawnDepth"].as_u64().unwrap_or(1);
        agents.push((depth, sidechain, parent));
    }
    agents.sort_unstable();
    for (_, sidechain, parent) in agents {
        arco_agent_api::blocking::check()?;
        if transcript.rewound_calls.contains(&parent) {
            continue;
        }
        if let Some(file) = open_optional(&sidechain).map_err(io_error)? {
            transcript.read_sidechain(file, &parent).map_err(io_error)?;
        }
    }
    transcript.timeline.finish_history_calls(&mut events);
    arco_agent_api::blocking::check()?;
    transcript.apply(&mut events);
    let usage = transcript.usage.finish();
    Ok(Some(Transcript {
        items: transcript.items,
        usage,
        ..Transcript::default()
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RowLink {
    #[serde(rename = "type")]
    kind: String,
    uuid: Option<String>,
    parent_uuid: Option<String>,
    logical_parent_uuid: Option<String>,
    cut_uuid: Option<String>,
    #[serde(default)]
    rewound: bool,
}

/// Row links of a file, in file order, and the rows that its rewinds removed so far.
#[derive(Clone, Default)]
struct Links {
    rows: HashMap<String, Link>,
    /// Every parent a row has had. Entries whose row moved to another parent are stale.
    children: HashMap<String, Vec<String>>,
    rewound: HashSet<String>,
}

#[derive(Clone)]
struct Link {
    parent: Option<String>,
    /// Order of the row's first appearance.
    position: usize,
}

/// Bytes compared at both ends of the parsed part before a read continues after it.
const ANCHOR: u64 = 4096;

/// Parse state of the complete lines at the start of a main session file, before the steps
/// that close the last turn and attach sub-agents.
struct MainFile {
    offset: u64,
    created: Option<SystemTime>,
    head: Vec<u8>,
    tail: Vec<u8>,
    /// Kept once the file has a rewind marker, so later rewinds need only the appended rows.
    links: Option<Links>,
    transcript: HistoryTranscript,
    #[cfg(test)]
    parsed_from: u64,
}

/// Parsed main files of recently read sessions, in process memory only, least recently read
/// first. The state takes about as much memory as the file it came from, so the parsed bytes
/// are what the budget counts.
pub(crate) struct Cache {
    files: Mutex<Vec<(PathBuf, MainFile)>>,
    max_files: usize,
    max_bytes: u64,
    /// Smaller files parse quickly; keeping them would only add a copy to every read.
    min_bytes: u64,
}

/// The index's reads. Its first read of a session keeps nothing, so indexing every
/// conversation once leaves no parsed state behind. A second read within `HOT` means another
/// program is still writing that session: its parsed state stays, and each later read parses
/// only the lines appended since, instead of the whole transcript on every write.
pub struct IndexReads {
    cache: Cache,
    recent: Mutex<HashMap<String, Instant>>,
}

impl Default for IndexReads {
    fn default() -> Self {
        // Two long sessions written at once, as their parsed state costs about their size.
        Self {
            cache: Cache::with_limits(2, 64 << 20, 1 << 20),
            recent: Mutex::default(),
        }
    }
}

impl IndexReads {
    const HOT: Duration = Duration::from_secs(10 * 60);

    pub(crate) fn read(&self, root: &Path, id: &str) -> Result<Transcript> {
        self.with_cache(id, |cache| read(root, id, cache))
    }

    /// Reads a session from the file where a scan of its account found it, which saves the look
    /// into the folder of every project. Nothing comes back if the file is gone since.
    pub fn read_file(&self, path: &Path, id: &str) -> Result<Option<Transcript>> {
        self.with_cache(id, |cache| read_file(path, cache))
    }

    fn with_cache<T>(&self, id: &str, read: impl FnOnce(&Cache) -> T) -> T {
        let now = Instant::now();
        let hot = {
            let mut recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
            // Do not sweep the whole catalogue for every first read.
            if recent.len() >= 4096 && !recent.contains_key(id) {
                recent.retain(|_, at| now.saturating_duration_since(*at) < Self::HOT);
                if recent.len() >= 4096 {
                    recent.clear();
                }
            }
            recent
                .insert(id.to_owned(), now)
                .is_some_and(|at| now.saturating_duration_since(at) < Self::HOT)
        };
        if hot {
            read(&self.cache)
        } else {
            read(&Cache::disabled())
        }
    }
}

#[derive(Clone, Default)]
struct HistoryTranscript {
    timeline: Timeline,
    positions: HashMap<String, usize>,
    items: Vec<ItemDraft>,
    agent_calls: HashMap<String, String>,
    sidechain_parents: HashMap<String, String>,
    seen: HashSet<String>,
    rewound: HashSet<String>,
    rewound_calls: HashSet<String>,
    usage: HistoryUsage,
}

#[derive(Clone, Default)]
struct HistoryUsage {
    by_message: HashMap<String, TokenUsage>,
    without_id: TokenUsage,
    last: Option<TokenUsage>,
    model: Option<String>,
}

#[path = "history/tests.rs"]
#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "history_cache_tests.rs"]
mod cache_tests;

#[path = "history/replay.rs"]
mod replay;
use replay::*;
#[path = "history/rollout.rs"]
mod rollout;
pub(crate) use rollout::latest_user_rows;
pub(crate) use rollout::was_rewound;
use rollout::*;
#[path = "history/catalogue.rs"]
mod catalogue;
#[path = "history/pages.rs"]
mod pages;
#[path = "history/transcript.rs"]
mod transcript;
use catalogue::*;
pub(crate) use pages::ViewRequests;
