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

/// Selects every column of the state table. Codex stores the whole first message in three of them,
/// so those count by their length, which SQLite knows without reading the text.
pub(super) fn brief_rows(conn: &Connection) -> rusqlite::Result<String> {
    let table = conn.prepare("SELECT * FROM threads")?;
    let columns: Vec<_> = table
        .column_names()
        .map(|name| {
            let column = format!("\"{}\"", name.replace('"', "\"\""));
            if matches!(name, "title" | "preview" | "first_user_message") {
                format!("octet_length({column})")
            } else {
                column
            }
        })
        .collect();
    Ok(format!("SELECT {} FROM threads", columns.join(",")))
}

pub(super) fn row_digest(row: &Row<'_>, columns: usize, stamp: &str) -> rusqlite::Result<u64> {
    let mut digest = DefaultHasher::new();
    stamp.hash(&mut digest);
    for column in 0..columns {
        match row.get_ref(column)? {
            ValueRef::Null => 0_u8.hash(&mut digest),
            ValueRef::Integer(value) => (1_u8, value).hash(&mut digest),
            ValueRef::Real(value) => (2_u8, value.to_bits()).hash(&mut digest),
            ValueRef::Text(bytes) => (3_u8, bytes).hash(&mut digest),
            ValueRef::Blob(bytes) => (4_u8, bytes).hash(&mut digest),
        }
    }
    Ok(digest.finish())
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
        let record = summary_record(row, source, id, rollout);
        let precision = creation_precision(row);
        let mark = format!("{precision}{archived}{}", record_mark(&record));
        (record.shorten(), mark)
    });
    Ok(StateRow {
        digest,
        archived,
        listed,
    })
}

/// How far a growing file was read, and what that place looked like.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct ReadPlace {
    pub offset: u64,
    observed_len: u64,
    stamp: String,
    identity: String,
    anchor: Vec<u8>,
}

impl ReadPlace {
    /// Whether the file still starts with what was read. `stamp` is its current `file_mark`.
    pub(super) fn holds(&self, file: &mut File, meta: &fs::Metadata, stamp: &str) -> bool {
        self.offset != 0
            && self.offset <= meta.len()
            && self.identity == identity(meta)
            // A rewrite in place can keep both the length and the bytes at the anchor.
            && (self.stamp == stamp || self.observed_len < meta.len())
            && anchor(file, self.offset).is_ok_and(|bytes| bytes == self.anchor)
    }

    pub(super) fn record(
        &mut self,
        file: &mut File,
        meta: &fs::Metadata,
        stamp: &str,
    ) -> std::io::Result<()> {
        self.anchor = anchor(file, self.offset)?;
        self.observed_len = meta.len();
        self.identity = identity(meta);
        self.stamp = stamp.to_owned();
        Ok(())
    }
}

pub(super) fn identity(meta: &fs::Metadata) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{}", meta.dev(), meta.ino())
    }
    #[cfg(not(unix))]
    {
        format!("{:?}", meta.created())
    }
}

fn anchor(file: &mut File, offset: u64) -> std::io::Result<Vec<u8>> {
    let start = offset.saturating_sub(128);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = vec![0; (offset - start) as usize];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

struct UsageAt {
    path: PathBuf,
    place: ReadPlace,
    log: UsageLog,
}

/// The token usage in a rollout, without its items.
#[derive(Clone, Default)]
struct UsageLog {
    meter: RolloutMeter,
    /// The turns that ended last, oldest first. The projection can be a few turns behind.
    ends: VecDeque<(String, StopReason, Option<u64>)>,
}

const KEPT_ENDS: usize = 64;

impl UsageLog {
    fn observe(&mut self, line: &[u8]) {
        static EVENT: std::sync::LazyLock<memchr::memmem::Finder<'static>> =
            std::sync::LazyLock::new(|| memchr::memmem::Finder::new(b"\"event_msg\""));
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
    fn transcript(&self, turn: Option<&str>) -> Transcript {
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

    /// Reads the usage of a conversation, and how `turn` ended if it did.
    pub(super) fn usage(&self, parts: &[PathBuf], turn: Option<&str>) -> Result<Transcript> {
        if let [path] = parts
            && path.extension().is_none_or(|ext| ext != "zst")
        {
            return self.follow(path, turn);
        }
        let mut log = UsageLog::default();
        for path in parts {
            for line in lines(path, u64::MAX)? {
                log.observe(&line?);
            }
        }
        Ok(log.transcript(turn))
    }

    /// Continues where the last read of the same file ended.
    fn follow(&self, path: &Path, turn: Option<&str>) -> Result<Transcript> {
        let mut file = File::open(path).map_err(internal)?;
        let meta = file.metadata().map_err(internal)?;
        let stamp = file_mark(path).unwrap_or_default();
        let saved = {
            let mut usage = self.usage.lock().unwrap();
            let at = usage.iter().position(|at| at.path == path);
            at.and_then(|at| usage.remove(at))
        };
        let (mut place, mut log) = saved
            .filter(|at| at.place.holds(&mut file, &meta, &stamp))
            .map(|at| (at.place, at.log))
            .unwrap_or_default();
        file.seek(SeekFrom::Start(place.offset)).map_err(internal)?;
        let rest = (&mut file).take(meta.len() - place.offset);
        let mut reader = BufReader::new(arco_agent_api::blocking::Reader(rest));
        let mut line = Vec::new();
        loop {
            arco_agent_api::blocking::check()?;
            line.clear();
            reader.read_until(b'\n', &mut line).map_err(internal)?;
            if !line.ends_with(b"\n") {
                break;
            }
            place.offset += line.len() as u64;
            log.observe(&line);
        }
        drop(reader);
        // Codex can still be writing the last line. Count it now, and read it again next time.
        let result = if line.is_empty() {
            log.transcript(turn)
        } else {
            let mut last = log.clone();
            last.observe(&line);
            last.transcript(turn)
        };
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
