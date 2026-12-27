//! What one read of a Codex home can use of the read before it. A conversation in progress is read
//! every few seconds, and by then a few lines changed in files that hold hundreds of megabytes.
use super::*;
use rusqlite::types::ValueRef;
use std::{
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
    io::{Seek, SeekFrom},
    sync::Mutex,
};

#[derive(Default)]
pub(crate) struct StoreCache {
    pub(super) items: kept::KeptItems,
    pub(super) lineage: Lineage,
    pub(super) outlines: Outlines,
    rows: Mutex<HashMap<PathBuf, StateRows>>,
    /// The rollouts read last, newest first.
    usage: Mutex<VecDeque<UsageAt>>,
}

/// Conversations in progress at one time.
const FOLLOWED: usize = 16;

pub(super) type StateRows = HashMap<String, StateRow>;

/// A row of the state table as a list shows it.
pub(super) struct StateRow {
    pub digest: u64,
    pub archived: bool,
    /// The record and the part of its mark that comes from this row. None for a conversation that
    /// belongs to ChatGPT.
    pub listed: Option<(SessionRecord, String)>,
}

/// What a scan reads of the state table to find the rows that changed.
pub(super) struct BriefRows {
    pub query: String,
    /// Reads values that are exact and that an index holds.
    pub indexed: Vec<String>,
}

/// Codex stores the whole first message in three columns, and reaching a value behind them reads
/// all of it. SQLite knows the length of a text and small constants from the head of the row,
/// so behind the first of those columns only these count, and the name, which must be exact. The
/// times and the parent come from indexes. Codex writes whatever else a list shows together with
/// the time, and the numbers that are left out appear in no list.
pub(super) fn brief_rows(conn: &Connection) -> rusqlite::Result<BriefRows> {
    let mut table = conn.prepare("PRAGMA table_info(threads)")?;
    let mut table = table.query([])?;
    let mut indexed = Vec::new();
    let mut behind = false;
    let mut brief = Vec::new();
    while let Some(column) = table.next()? {
        let name: String = column.get("name")?;
        let kind: String = column.get("type")?;
        let quoted = format!("\"{}\"", name.replace('"', "\"\""));
        let long = matches!(name.as_str(), "title" | "preview" | "first_user_message");
        behind |= long;
        if behind && matches!(name.as_str(), "created_at_ms" | "updated_at_ms") {
            indexed.push(format!("SELECT id, {quoted} FROM threads"));
        } else if behind && name == "attached_thread_parent_id" {
            indexed.push(format!(
                "SELECT id, {quoted} FROM threads WHERE {quoted} IS NOT NULL"
            ));
        }
        brief.push(if long || behind && kind == "TEXT" && name != "name" {
            format!("octet_length({quoted})")
        } else if behind && kind == "INTEGER" && name != "archived" {
            format!("typeof({quoted})")
        } else {
            quoted
        });
    }
    let query = format!("SELECT {} FROM threads", brief.join(","));
    Ok(BriefRows { query, indexed })
}

/// A digest of what the indexes hold about each conversation.
pub(super) fn indexed_values(
    conn: &Connection,
    queries: &[String],
) -> rusqlite::Result<HashMap<String, DefaultHasher>> {
    let mut found: HashMap<String, DefaultHasher> = HashMap::new();
    for (at, query) in queries.iter().enumerate() {
        let mut rows = conn.prepare(query)?;
        let mut rows = rows.query([])?;
        while let Some(row) = rows.next()? {
            let digest = found.entry(row.get(0)?).or_default();
            at.hash(digest);
            hash_value(row.get_ref(1)?, digest);
        }
    }
    Ok(found)
}

pub(super) fn row_digest(
    row: &Row<'_>,
    columns: usize,
    stamp: &str,
    indexed: Option<&DefaultHasher>,
) -> rusqlite::Result<u64> {
    let mut digest = DefaultHasher::new();
    (stamp, indexed.map(Hasher::finish)).hash(&mut digest);
    for column in 0..columns {
        hash_value(row.get_ref(column)?, &mut digest);
    }
    Ok(digest.finish())
}

fn hash_value(value: ValueRef<'_>, digest: &mut DefaultHasher) {
    match value {
        ValueRef::Null => 0_u8.hash(digest),
        ValueRef::Integer(value) => (1_u8, value).hash(digest),
        ValueRef::Real(value) => (2_u8, value.to_bits()).hash(digest),
        ValueRef::Text(bytes) => (3_u8, bytes).hash(digest),
        ValueRef::Blob(bytes) => (4_u8, bytes).hash(digest),
    }
}

pub(super) fn state_row(
    row: &Row<'_>,
    id: &str,
    rollout: Option<&Path>,
    digest: u64,
) -> Result<StateRow> {
    let source: String = row.get("source").map_err(internal)?;
    let source = serde_json::from_str(&source).unwrap_or(Value::String(source));
    let archived = row.get::<_, bool>("archived").unwrap_or_default();
    let listed = (!codex_web_source(&source)).then(|| {
        let (record, name) = summary_record(row, source, id, rollout);
        let precision = creation_precision(row);
        // Arco's words for a name can change, and the conversation is the same.
        let (named, wording) = match name {
            Some(title) => {
                let named = SessionRecord {
                    title,
                    ..record.clone()
                };
                (record_mark(&named), crate::history::WORDING)
            }
            None => (record_mark(&record), ""),
        };
        let mark = format!("{precision}{archived}{named}{wording}");
        (record.shorten(), mark)
    });
    Ok(StateRow {
        digest,
        archived,
        listed,
    })
}

/// Goes past the end of a line. Also says whether there was one.
pub(super) fn skip_line(lines: &mut impl BufRead) -> std::io::Result<(u64, bool)> {
    let mut skipped = 0;
    loop {
        let block = lines.fill_buf()?;
        let end = memchr::memchr(b'\n', block);
        let part = end.map_or(block.len(), |end| end + 1);
        if part == 0 {
            return Ok((skipped, false));
        }
        lines.consume(part);
        skipped += part as u64;
        if end.is_some() {
            return Ok((skipped, true));
        }
    }
}

struct UsageAt {
    path: PathBuf,
    place: ReadPlace,
    log: UsageLog,
}

/// What a rollout tells beyond the items that Codex projects from it.
#[derive(Clone, Default)]
#[cfg_attr(test, derive(Debug))]
pub(super) struct UsageLog {
    meter: RolloutMeter,
    /// The turns that ended last, oldest first. The projection can be a few turns behind.
    ends: VecDeque<(String, StopReason, Option<u64>)>,
    pub mail: Vec<Mail>,
}

const KEPT_ENDS: usize = 64;

/// So much of a line tells what it is.
pub(super) const HEAD: usize = 512;

/// The kind of a record and that of what it holds, if its line begins with both as Codex writes
/// them.
pub(super) fn kinds(head: &[u8]) -> Option<(&[u8], &[u8])> {
    const KIND: &[u8] = b"\"type\":\"";
    static FIND: std::sync::LazyLock<memchr::memmem::Finder<'static>> =
        std::sync::LazyLock::new(|| memchr::memmem::Finder::new(KIND));
    let record = &head[FIND.find(head)? + KIND.len()..];
    let (record, held) = record.split_at(memchr::memchr(b'"', record)?);
    let held = held.strip_prefix(b"\",\"payload\":{\"type\":\"")?;
    Some((record, &held[..memchr::memchr(b'"', held)?]))
}

impl UsageLog {
    /// Goes through all the lines and returns how far the whole ones reach. If the last one is only
    /// half there, it is left in `line`.
    pub(super) fn read(
        &mut self,
        lines: &mut impl BufRead,
        span: &Span,
        line: &mut Vec<u8>,
    ) -> std::io::Result<u64> {
        let mut read = 0;
        loop {
            line.clear();
            (&mut *lines).take(HEAD as u64).read_until(b'\n', line)?;
            let skipped = Self::skips(line);
            if !line.ends_with(b"\n") {
                if skipped {
                    let (rest, ended) = skip_line(lines)?;
                    let length = line.len() as u64 + rest;
                    line.clear();
                    if !ended {
                        return Ok(read);
                    }
                    read += length;
                    continue;
                }
                lines.read_until(b'\n', line)?;
                if !line.ends_with(b"\n") {
                    return Ok(read);
                }
            }
            read += line.len() as u64;
            if !skipped {
                self.observe(line, span);
            }
        }
    }

    /// Whether the start of a line shows that it tells nothing here. Most of a file is input for
    /// the model, results of tools and whole items, and their lines are the long ones.
    fn skips(head: &[u8]) -> bool {
        const EVENTS: [&[u8]; 7] = [
            b"token_count",
            b"task_started",
            b"turn_started",
            b"task_complete",
            b"turn_complete",
            b"turn_aborted",
            b"turn_failed",
        ];
        // Lines of another kind, or written in another order, are read in full.
        match kinds(head) {
            Some((b"event_msg", held)) => !EVENTS.contains(&held),
            Some((b"response_item", held)) => held != b"agent_message",
            _ => false,
        }
    }

    pub(super) fn observe(&mut self, line: &[u8], span: &Span) {
        static EVENT: std::sync::LazyLock<memchr::memmem::Finder<'static>> =
            std::sync::LazyLock::new(|| memchr::memmem::Finder::new(b"\"event_msg\""));
        if line_number(line).is_some_and(|number| !span.holds(number)) {
            return;
        }
        if let Some(mail) = Mail::read(line) {
            self.mail.push(mail);
            return;
        }
        // Most of a rollout is model input and tool output. Only events are worth parsing.
        if EVENT.find(line).is_none() {
            return;
        }
        let Ok(event) = serde_json::from_slice::<UsageEvent>(line) else {
            return;
        };
        if event.r#type != "event_msg" {
            return;
        }
        let payload = event.payload;
        self.meter.observe(
            &payload.r#type,
            payload.turn_id.as_deref(),
            payload.duration_ms,
            &payload.info,
        );
        let reason = match payload.r#type.as_str() {
            "task_complete" | "turn_complete" if payload.error.is_some() => StopReason::Error,
            "task_complete" | "turn_complete" => StopReason::EndTurn,
            "turn_aborted" => StopReason::Cancelled,
            "turn_failed" => StopReason::Error,
            _ => return,
        };
        let Some(turn) = payload.turn_id else { return };
        if self.ends.len() == KEPT_ENDS {
            self.ends.pop_front();
        }
        self.ends.push_back((turn, reason, payload.duration_ms));
    }

    /// Only the last projected turn may receive a marker, and only with an exact native ID.
    pub fn transcript(&self, turn: Option<&str>) -> Transcript {
        let end = turn.and_then(|turn| self.ends.iter().rev().find(|(id, ..)| id == turn));
        Transcript {
            items: end
                .map(|(turn, reason, ms)| ItemDraft::turn_end(turn, *reason, None, *ms, None))
                .into_iter()
                .collect(),
            usage: self.meter.usage.clone(),
            ..Transcript::default()
        }
    }
}

impl StoreCache {
    // A scan holds the rows themselves, never the lock, while it reads the database.
    pub(super) fn take_rows(&self, path: &Path) -> StateRows {
        self.rows.lock().unwrap().remove(path).unwrap_or_default()
    }

    pub(super) fn keep_rows(&self, path: &Path, rows: StateRows) {
        self.rows.lock().unwrap().insert(path.to_owned(), rows);
    }

    /// What the files of a conversation tell beyond its items.
    pub(super) fn log(&self, spans: &[Span]) -> Result<UsageLog> {
        let mut log = UsageLog::default();
        for (at, span) in spans.iter().enumerate().rev() {
            // A file goes on counting where the one before it stopped.
            let counted = log.meter.usage != ThreadUsage::default();
            let Some(path) = span.path.as_ref().filter(|_| !counted || span.of_child) else {
                continue;
            };
            let plain = path.extension().is_none_or(|ext| ext != "zst");
            let mut part = if at + 1 == spans.len() && plain {
                self.follow(path, span)?
            } else {
                let mut part = UsageLog::default();
                let mut lines = reader_from(path, self.lineage.start(path), u64::MAX)?;
                let mut last = Vec::new();
                let read = part.read(&mut lines, span, &mut last);
                arco_agent_api::blocking::check()?;
                read.map_err(internal)?;
                part.observe(&last, span);
                part
            };
            part.mail.append(&mut log.mail);
            log.mail = part.mail;
            if !counted {
                log.meter = part.meter;
            }
            if log.ends.is_empty() {
                log.ends = part.ends;
            }
        }
        Ok(log)
    }

    /// Lets go of what nobody has asked for in a while.
    pub(crate) fn expire(&self) {
        self.lineage.expire();
        self.outlines.expire();
    }

    /// Continues where the last read of the same file ended.
    fn follow(&self, path: &Path, span: &Span) -> Result<UsageLog> {
        let mut file = File::open(path).map_err(internal)?;
        let meta = file.metadata().map_err(internal)?;
        let stamp = crate::history::metadata_mark(&meta).unwrap_or_default();
        let saved = {
            let mut usage = self.usage.lock().unwrap();
            let at = usage.iter().position(|at| at.path == path);
            at.and_then(|at| usage.remove(at))
        };
        let (mut place, mut log) = saved
            .filter(|at| at.place.holds(&mut file, &meta, &stamp))
            .map(|at| (at.place, at.log))
            .unwrap_or_default();
        let start = self.lineage.start(path).min(meta.len());
        place.offset = place.offset.max(start);
        file.seek(SeekFrom::Start(place.offset)).map_err(internal)?;
        let rest = (&mut file).take(meta.len() - place.offset);
        let rest = arco_agent_api::blocking::Reader(rest);
        let mut line = Vec::new();
        let read = log.read(&mut BufReader::with_capacity(BLOCK, rest), span, &mut line);
        arco_agent_api::blocking::check()?;
        place.offset += read.map_err(internal)?;
        // Codex can still be writing the last line. Count it now, and read it again next time.
        let mut result = log.clone();
        if !line.is_empty() {
            result.observe(&line, span);
        }
        place.record(&mut file, &meta, &stamp).map_err(internal)?;
        let mut usage = self.usage.lock().unwrap();
        usage.push_front(UsageAt {
            path: path.to_owned(),
            place,
            log,
        });
        usage.truncate(FOLLOWED);
        Ok(result)
    }
}
