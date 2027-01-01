//! The token counts in the session files that Codex, Claude Code and Pi write themselves.
//!
//! A session file only grows, so a file that was read before is read on from where the last read
//! stopped. Codex compresses and archives old ones under the same name.

use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::LazyLock,
    time::{SystemTime, UNIX_EPOCH},
};

use arco_agent_api::{Result, blocking};
use arco_proto::rpc::{UsageEstimate, UsageTokens};
use memchr::memmem::Finder;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::pricing::{self, CacheWrites};
use crate::internal;

/// Counts are kept by the quarter of an hour, which every time zone's days start at.
pub(super) const SLOT_MS: i64 = 15 * 60 * 1000;
/// `sessions/year/month/day` is the deepest folder that any of them uses.
const DEPTH: u32 = 4;
/// Where the kind of a Codex row is, however long the row.
const HEAD: usize = 320;
const ANCHOR: u64 = 1024;
/// Codex copies a forked history in one go, 14,000 rows in 1.4 seconds. The first answer that the
/// fork gets by itself is seconds behind the last of them.
const COPY_GAP_MS: i64 = 1000;

/// Whether Arco can count what this agent uses.
pub(super) fn counts(agent: &str) -> bool {
    matches!(
        arco_proto::harness_of(agent),
        "codex" | "claude" | "pi" | "magpie"
    )
}

/// A session file.
pub(super) struct Record {
    pub agent: String,
    /// What the file keeps when Codex compresses or archives it.
    pub name: String,
    pub path: PathBuf,
    pub modified: SystemTime,
    /// Changes with the file.
    pub stamp: String,
}

/// The session files of an agent whose history lies in `roots`.
pub(super) fn records(agent: &str, roots: &[PathBuf]) -> Result<Vec<Record>> {
    let codex = arco_proto::harness_of(agent) == "codex";
    let mut found = Vec::new();
    for (rank, root) in roots.iter().enumerate() {
        let mut collect = |file: &str, path: PathBuf| {
            if codex && !file.starts_with("rollout-") {
                return;
            }
            let mut name = if codex {
                file.to_owned()
            } else {
                path.to_string_lossy().into_owned()
            };
            let compressed = name.ends_with(".zst");
            if compressed {
                name.truncate(name.len() - ".zst".len());
            }
            found.push((name, rank, compressed, path));
        };
        if codex {
            for folder in ["sessions", "archived_sessions"] {
                files(&root.join(folder), DEPTH, &mut collect)?;
            }
        } else {
            files(root, DEPTH, &mut collect)?;
        }
    }
    // One reader per store key. Prefer the first home, then its plain file during compression.
    found.sort_unstable();
    let mut records: Vec<Record> = Vec::with_capacity(found.len());
    for (name, _, _, path) in found {
        blocking::check()?;
        if records.last().is_some_and(|last| last.name == name) {
            continue;
        }
        // The folder's listing can hold an old size of a file that is being written.
        let Ok(data) = fs::metadata(&path) else {
            continue;
        };
        let modified = data.modified().unwrap_or(UNIX_EPOCH);
        let since = modified.duration_since(UNIX_EPOCH).unwrap_or_default();
        records.push(Record {
            agent: agent.to_owned(),
            name,
            modified,
            stamp: format!("{}{}:{}", pricing::STAMP, since.as_nanos(), data.len()),
            path,
        });
    }
    Ok(records)
}

fn files(folder: &Path, depth: u32, collect: &mut impl FnMut(&str, PathBuf)) -> Result<()> {
    blocking::check()?;
    let Ok(entries) = fs::read_dir(folder) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && depth > 0 {
            files(&entry.path(), depth - 1, collect)?;
        } else if kind.is_file() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(".jsonl") || (cfg!(feature = "codex") && name.ends_with(".jsonl.zst"))
            {
                collect(&name, entry.path());
            }
        }
    }
    Ok(())
}

/// Where the last read of a file stopped, and what the lines before it mean for the next ones.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Position {
    /// The end of the last complete line.
    end: u64,
    /// Digest of the bytes before `end`. A file that was written anew has other ones there.
    anchor: String,
    pub cwd: Option<String>,
    model: Option<String>,
    /// Codex: the thread's total at the last count, which is repeated when only a limit changed.
    total: Option<u64>,
    /// Codex: rows before this one came along with a forked history.
    own_from: Option<u64>,
    /// Older Codex, which does not number rows: when the last row of that history was written.
    copied_at: Option<i64>,
    /// The turn or the message counted last.
    last: Option<String>,
    /// Claude: what was counted of `last`, which has a row for each of its parts.
    counted: UsageTokens,
    counted_writes: CacheWrites,
}

/// What one row adds.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Count {
    pub slot: i64,
    pub model: Option<String>,
    /// A row that a copied session has as well.
    pub key: Option<Key>,
    pub tokens: UsageTokens,
    pub estimate: UsageEstimate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Key {
    /// Counts for the first file that has it.
    First(i64),
    /// More of a message that this file counted under the key.
    More(i64),
}

pub(super) struct Reading {
    pub position: Position,
    pub counts: Vec<Count>,
    /// `counts` go on from the position given, rather than replace what the file had.
    pub continues: bool,
}

/// Reads on from `known`, or the whole file when it is another one now.
pub(super) fn read(record: &Record, known: Option<Position>) -> Result<Reading> {
    let mut file = File::open(&record.path).map_err(internal)?;
    let compressed = record.path.extension().is_some_and(|ext| ext == "zst");
    let known = known.filter(|known| {
        !compressed && known.end > 0 && anchor(&mut file, known.end).as_ref() == Some(&known.anchor)
    });
    let continues = known.is_some();
    let mut position = known.unwrap_or_default();
    file.seek(SeekFrom::Start(position.end)).map_err(internal)?;
    let row = match arco_proto::harness_of(&record.agent) {
        "codex" => codex,
        "claude" => claude,
        "magpie" => magpie,
        _ => pi,
    };
    let (mut line, mut counts) = (Vec::new(), Vec::new());
    {
        #[cfg(feature = "codex")]
        let mut decoder;
        #[cfg(feature = "codex")]
        let source: &mut dyn Read = if compressed {
            decoder = zstd::Decoder::new(&file).map_err(internal)?;
            &mut decoder
        } else {
            &mut file
        };
        #[cfg(not(feature = "codex"))]
        let source = &mut file;
        let mut source = BufReader::with_capacity(64 * 1024, blocking::Reader(source));
        loop {
            line.clear();
            let read = source.read_until(b'\n', &mut line).map_err(internal)?;
            // The agent may still be writing a line without an end.
            if read == 0 || (!compressed && line.last() != Some(&b'\n')) {
                break;
            }
            position.end += read as u64;
            row(&line, &mut position, &mut counts);
        }
    }
    if !compressed {
        // The path may have been replaced while we read the original file.
        position.anchor = anchor(&mut file, position.end).unwrap_or_default();
    }
    Ok(Reading {
        position,
        counts,
        continues,
    })
}

fn anchor(file: &mut File, end: u64) -> Option<String> {
    let start = end.saturating_sub(ANCHOR);
    let mut buffer = [0; ANCHOR as usize];
    let bytes = &mut buffer[..(end - start) as usize];
    file.seek(SeekFrom::Start(start)).ok()?;
    file.read_exact(bytes).ok()?;
    Some(crate::sha256_hex(bytes))
}

fn has(finder: &LazyLock<Finder<'static>>, bytes: &[u8]) -> bool {
    finder.find(bytes).is_some()
}

macro_rules! finders {
    ($($name:ident = $text:expr;)*) => {
        $(static $name: LazyLock<Finder<'static>> = LazyLock::new(|| Finder::new($text));)*
    };
}

finders! {
    TOKEN_COUNT = br#""token_count""#;
    TURN_CONTEXT = br#""turn_context""#;
    SESSION_META = br#""session_meta""#;
    ASSISTANT = br#""type":"assistant""#;
    USER = br#""type":"user""#;
    TOOL_RESULT = br#""tool_result""#;
    USAGE = br#""usage":{"#;
    SESSION = br#""type":"session""#;
    ROLE_USER = br#""role":"user""#;
}

fn codex(line: &[u8], at: &mut Position, counts: &mut Vec<Count>) {
    let head = &line[..line.len().min(HEAD)];
    if !(has(&TOKEN_COUNT, head) || has(&TURN_CONTEXT, head) || has(&SESSION_META, head)) {
        return;
    }
    let Ok(row) = serde_json::from_slice::<Value>(line) else {
        return;
    };
    let payload = &row["payload"];
    let time = written_at(&row);
    at.copied_at = at
        .copied_at
        .and_then(|last| time.filter(|time| time - last < COPY_GAP_MS));
    let copied = at.copied_at.is_some()
        || at
            .own_from
            .is_some_and(|own| row["ordinal"].as_u64().is_some_and(|ordinal| ordinal < own));
    match row["type"].as_str() {
        // The session's own comes first. Others came along with a forked history.
        Some("session_meta") if at.cwd.is_none() => {
            at.cwd = text(payload, "cwd");
            at.own_from = payload["subagent_history_start_ordinal"].as_u64();
            if at.own_from.is_none() && !payload["forked_from_id"].is_null() {
                at.copied_at = time;
            }
        }
        Some("turn_context") => {
            at.model = text(payload, "model").or_else(|| at.model.take());
            let turn = text(payload, "turn_id");
            if !copied && turn.is_some() && turn != at.last {
                at.last = turn;
                counts.extend(turn_at(&row, at.model.clone(), None));
            }
        }
        Some("event_msg") if payload["type"] == "token_count" && !copied => {
            let info = &payload["info"];
            let (used, total) = (&info["last_token_usage"], &info["total_token_usage"]);
            let total = total["total_tokens"].as_u64();
            if used.is_null() || (total.is_some() && total == at.total) {
                return;
            }
            at.total = total;
            let number = |key: &str| used[key].as_u64().unwrap_or_default();
            counts.extend(request_at(
                &row,
                at.model.clone(),
                None,
                UsageTokens {
                    input: number("input_tokens"),
                    cached_input: number("cached_input_tokens"),
                    output: number("output_tokens"),
                    reasoning: number("reasoning_output_tokens"),
                    ..Default::default()
                },
                CacheWrites::default(),
            ));
        }
        _ => {}
    }
}

fn claude(line: &[u8], at: &mut Position, counts: &mut Vec<Count>) {
    let answer = has(&USAGE, line) && has(&ASSISTANT, line);
    if !answer && (has(&TOOL_RESULT, line) || !has(&USER, line)) {
        return;
    }
    let Ok(row) = serde_json::from_slice::<Value>(line) else {
        return;
    };
    if at.cwd.is_none() {
        at.cwd = text(&row, "cwd");
    }
    let message = &row["message"];
    if row["type"] == "user" {
        if row["isMeta"] != true && row["isCompactSummary"] != true && row["isSidechain"] != true {
            let key = text(&row, "uuid").map(|id| Key::First(hash(&[&id])));
            counts.extend(turn_at(&row, at.model.clone(), key));
        }
        return;
    }
    let model = text(message, "model");
    // An error that Claude Code wrote itself.
    if row["type"] != "assistant" || model.as_deref() == Some("<synthetic>") {
        return;
    }
    let usage = &message["usage"];
    let number = |key: &str| usage[key].as_u64().unwrap_or_default();
    let cached = number("cache_read_input_tokens");
    let creation = &usage["cache_creation"];
    let long = creation["ephemeral_1h_input_tokens"]
        .as_u64()
        .unwrap_or_default();
    let short = creation["ephemeral_5m_input_tokens"]
        .as_u64()
        .unwrap_or_default();
    let written = number("cache_creation_input_tokens").max(short.saturating_add(long));
    let writes = CacheWrites {
        short: written - long,
        long,
    };
    let used = UsageTokens {
        input: number("input_tokens")
            .saturating_add(written)
            .saturating_add(cached),
        cached_input: cached,
        output: number("output_tokens"),
        ..Default::default()
    };
    at.model = model;
    let Some(id) = text(message, "id") else {
        return;
    };
    let key = hash(&[&id]);
    if at.last.as_ref() == Some(&id) {
        let before = at.counted;
        let more = UsageTokens {
            input: used.input.saturating_sub(before.input),
            cached_input: used.cached_input.saturating_sub(before.cached_input),
            output: used.output.saturating_sub(before.output),
            ..Default::default()
        };
        if more != UsageTokens::default() {
            at.counted = UsageTokens {
                input: used.input.max(before.input),
                cached_input: used.cached_input.max(before.cached_input),
                output: used.output.max(before.output),
                ..Default::default()
            };
            let previous = at.counted_writes;
            let writes = CacheWrites {
                short: writes.short.saturating_sub(previous.short),
                long: writes.long.saturating_sub(previous.long),
            };
            at.counted_writes = CacheWrites {
                short: previous.short.saturating_add(writes.short),
                long: previous.long.saturating_add(writes.long),
            };
            counts.extend(count_at(
                &row,
                at.model.clone(),
                Some(Key::More(key)),
                more,
                writes,
                Some(used.input),
            ));
        }
    } else {
        at.last = Some(id);
        at.counted = used;
        at.counted_writes = writes;
        counts.extend(request_at(
            &row,
            at.model.clone(),
            Some(Key::First(key)),
            used,
            writes,
        ));
    }
}

fn magpie(line: &[u8], at: &mut Position, counts: &mut Vec<Count>) {
    let Ok(row) = serde_json::from_slice::<Value>(line) else {
        return;
    };
    let Ok(tokens) = serde_json::from_value::<UsageTokens>(row.clone()) else {
        return;
    };
    at.cwd = text(&row, "cwd");
    counts.extend(count_at(
        &row,
        text(&row, "model"),
        None,
        tokens,
        CacheWrites::default(),
        (tokens.requests == 1).then_some(tokens.input),
    ));
}

#[test]
fn magpie_usage_records_keep_the_model_and_cache_split() {
    let mut position = Position::default();
    let mut counts = Vec::new();
    magpie(br#"{"timestamp":"2026-12-01T01:11:00Z","model":"claude/claude-opus-5-6","cwd":"C:/demo","input":100,"cachedInput":80,"output":30,"turns":1,"requests":1,"reasoning":0}"#,&mut position,&mut counts);
    assert_eq!(position.cwd.as_deref(), Some("C:/demo"));
    assert_eq!(counts[0].tokens.cached_input, 80);
    assert_eq!(counts[0].model.as_deref(), Some("claude/claude-opus-5-6"));
    assert_eq!(counts[0].estimate.usd_nanos, 696_000);
}

fn pi(line: &[u8], at: &mut Position, counts: &mut Vec<Count>) {
    let answer = has(&USAGE, line);
    let head = &line[..line.len().min(HEAD)];
    if !answer && !has(&ROLE_USER, head) && !has(&SESSION, head) {
        return;
    }
    let Ok(row) = serde_json::from_slice::<Value>(line) else {
        return;
    };
    let message = &row["message"];
    // A fork copies rows with their short ids, which only their time makes unique.
    let key = || {
        let (id, time) = (text(&row, "id")?, text(&row, "timestamp")?);
        Some(Key::First(hash(&[&id, &time])))
    };
    match (row["type"].as_str(), message["role"].as_str()) {
        (Some("session"), _) => at.cwd = text(&row, "cwd").or_else(|| at.cwd.take()),
        (Some("message"), Some("user")) => counts.extend(turn_at(&row, at.model.clone(), key())),
        (Some("message"), Some("assistant")) if answer => {
            let usage = &message["usage"];
            let number = |key: &str| usage[key].as_u64().unwrap_or_default();
            let cached = number("cacheRead");
            let writes = CacheWrites {
                short: number("cacheWrite"),
                long: 0,
            };
            at.model = text(message, "model").or_else(|| at.model.take());
            let used = UsageTokens {
                input: number("input")
                    .saturating_add(writes.short)
                    .saturating_add(cached),
                cached_input: cached,
                output: number("output"),
                reasoning: number("reasoning"),
                ..Default::default()
            };
            // One that failed before the model answered.
            if used != UsageTokens::default() {
                counts.extend(request_at(&row, at.model.clone(), key(), used, writes));
            }
        }
        _ => {}
    }
}

fn turn_at(row: &Value, model: Option<String>, key: Option<Key>) -> Option<Count> {
    let turn = UsageTokens {
        turns: 1,
        ..Default::default()
    };
    count_at(row, model, key, turn, CacheWrites::default(), None)
}

fn request_at(
    row: &Value,
    model: Option<String>,
    key: Option<Key>,
    used: UsageTokens,
    writes: CacheWrites,
) -> Option<Count> {
    count_at(
        row,
        model,
        key,
        UsageTokens {
            requests: 1,
            ..used
        },
        writes,
        Some(used.input),
    )
}

fn count_at(
    row: &Value,
    model: Option<String>,
    key: Option<Key>,
    tokens: UsageTokens,
    writes: CacheWrites,
    request_input: Option<u64>,
) -> Option<Count> {
    let slot = written_at(row)?.div_euclid(SLOT_MS);
    let estimate = pricing::estimate(
        model.as_deref().unwrap_or_default(),
        &tokens,
        writes,
        request_input,
    );
    Some(Count {
        slot,
        model,
        key,
        tokens,
        estimate,
    })
}

fn written_at(row: &Value) -> Option<i64> {
    let time = humantime::parse_rfc3339_weak(row["timestamp"].as_str()?).ok()?;
    i64::try_from(time.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()
}

fn text(value: &Value, key: &str) -> Option<String> {
    let text = value[key].as_str()?;
    (!text.is_empty()).then(|| text.to_owned())
}

fn hash(parts: &[&str]) -> i64 {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    for part in parts {
        digest.update((part.len() as u64).to_le_bytes());
        digest.update(part.as_bytes());
    }
    let digest = digest.finalize();
    i64::from_le_bytes(digest[..8].try_into().expect("a digest has 32 bytes"))
}
