//! Claude session metadata, read from a transcript once and then only from where the last read
//! stopped. Claude Code appends to a session's file while it works, so each change would
//! otherwise parse every line again just to find the title, working directory and last activity.

use std::{
    collections::VecDeque,
    fs::File,
    hash::{BuildHasher, RandomState},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

use arco_agent_api::{Result, SessionRecord};
use serde_json::Value;

use super::{
    blank_at, finish_summary, latest_timestamp, modified_ms, skip_record, string, update_metadata,
};
use crate::internal;

/// What the complete lines read so far say about a session.
#[derive(Clone)]
struct Fold {
    /// `native_id` and `updated_at` are filled in for each read.
    record: SessionRecord,
    title: Option<String>,
    generated: Option<String>,
    fallback: Option<String>,
    last_activity: Option<i64>,
}

impl Fold {
    fn new() -> Self {
        Self {
            record: blank_at(String::new(), 0, "Claude session"),
            title: None,
            generated: None,
            fallback: None,
            last_activity: None,
        }
    }

    fn line(&mut self, line: &[u8]) {
        #[cfg(test)]
        FOLDED.with(|folded| folded.set(folded.get() + 1));
        self.last_activity = self.last_activity.max(latest_timestamp(line));
        if skip_record(line) {
            return;
        }
        let Ok(row) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        if row["isSidechain"] == true {
            return;
        }
        match row["type"].as_str() {
            Some("custom-title") => self.title = string(&row, "customTitle").or(self.title.take()),
            Some("ai-title") => {
                self.generated = string(&row, "aiTitle").or(self.generated.take());
            }
            Some("summary") => self.generated = string(&row, "summary").or(self.generated.take()),
            Some("last-prompt") if self.fallback.is_none() => {
                self.fallback = string(&row, "lastPrompt");
            }
            Some("relocated") => {
                self.record.cwd = string(&row, "relocatedCwd")
                    .map(PathBuf::from)
                    .or(self.record.cwd.take());
            }
            Some("user" | "assistant") => update_metadata(&mut self.record, &row),
            _ => {}
        }
    }

    fn finish(self, id: String, path: &Path) -> Result<Option<SessionRecord>> {
        let mut record = self.record;
        record.native_id = id;
        record.updated_at = self.last_activity.unwrap_or_else(|| modified_ms(path));
        record.resumable = record.cwd.is_some();
        record.preview = record.preview.or(self.fallback);
        finish_summary(record, self.title, self.generated)
    }
}

/// Where a read stopped: the end of the last complete line, with digests of the first bytes and
/// of the bytes just before that end. A file that still starts and continues the same way has
/// only been appended to.
struct Scan {
    path: PathBuf,
    end: u64,
    anchors: (u64, u64),
    fold: Fold,
}

/// A few sessions are written at a time; a scan entry is a summary record and four integers.
const SCANS_KEPT: usize = 16;
const ANCHOR_BYTES: u64 = 4096;

static SCANS: LazyLock<(RandomState, Mutex<VecDeque<Scan>>)> =
    LazyLock::new(|| (RandomState::new(), Mutex::default()));

pub(super) fn record(path: &Path, id: String) -> Result<Option<SessionRecord>> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(internal(error)),
    };
    let len = file.metadata().map_err(internal)?.len();
    let resumed = match take(path) {
        Some(scan)
            if scan.end <= len && anchors(&mut file, scan.end).ok() == Some(scan.anchors) =>
        {
            Some(scan)
        }
        _ => None,
    };
    let (mut fold, start) = resumed.map_or_else(|| (Fold::new(), 0), |scan| (scan.fold, scan.end));
    file.seek(SeekFrom::Start(start)).map_err(internal)?;
    let mut reader = BufReader::new(arco_agent_api::blocking::Reader(file));
    let mut end = start;
    let mut line = Vec::new();
    let mut partial = None;
    loop {
        arco_agent_api::blocking::check()?;
        line.clear();
        let read = reader.read_until(b'\n', &mut line).map_err(internal)?;
        if read == 0 {
            break;
        }
        if line.last() != Some(&b'\n') {
            // Claude Code may still be writing this line; it is read again from its start.
            partial = Some(std::mem::take(&mut line));
            break;
        }
        line.pop();
        fold.line(&line);
        end += read as u64;
    }
    arco_agent_api::blocking::check()?;
    let mut file = reader.into_inner().0;
    if end > 0
        && let Ok(anchors) = anchors(&mut file, end)
    {
        keep(Scan {
            path: path.to_owned(),
            end,
            anchors,
            fold: fold.clone(),
        });
    }
    if let Some(partial) = partial {
        fold.line(&partial);
    }
    fold.finish(id, path)
}

fn anchors(file: &mut File, end: u64) -> io::Result<(u64, u64)> {
    let length = end.min(ANCHOR_BYTES);
    let mut bytes = vec![0; length as usize];
    let mut digest = |start: u64| -> io::Result<u64> {
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut bytes)?;
        Ok(SCANS.0.hash_one(&bytes))
    };
    let head = digest(0)?;
    let tail = if end == length {
        head
    } else {
        digest(end - length)?
    };
    Ok((head, tail))
}

fn take(path: &Path) -> Option<Scan> {
    let mut scans = SCANS
        .1
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let position = scans.iter().position(|scan| scan.path == path)?;
    scans.remove(position)
}

fn keep(scan: Scan) {
    let mut scans = SCANS
        .1
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    scans.retain(|kept| kept.path != scan.path);
    scans.push_front(scan);
    scans.truncate(SCANS_KEPT);
}

#[cfg(test)]
thread_local! {
    static FOLDED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};

    fn folded<T>(work: impl FnOnce() -> T) -> (T, usize) {
        FOLDED.with(|folded| folded.set(0));
        let result = work();
        (result, FOLDED.with(std::cell::Cell::get))
    }

    fn user(n: usize, text: &str) -> String {
        format!(
            r#"{{"type":"user","sessionId":"s","cwd":"/work","timestamp":"2027-01-15T08:00:{n:02}Z","message":{{"role":"user","content":[{{"type":"text","text":"{text}"}}]}}}}"#
        ) + "\n"
    }

    /// The same read with no remembered scan.
    fn whole(path: &Path) -> Option<SessionRecord> {
        take(path);
        record(path, "s".into()).unwrap()
    }

    #[test]
    fn a_read_error_is_not_an_empty_transcript() {
        let root = tempfile::tempdir().unwrap();
        assert!(record(root.path(), "s".into()).is_err());
    }

    #[test]
    fn appended_lines_are_read_from_where_the_last_read_stopped() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("s.jsonl");
        fs::write(&path, user(1, "first question") + &user(2, "second")).unwrap();
        let (first, count) = folded(|| whole(&path));
        assert_eq!(count, 2);
        let first = first.unwrap();
        assert_eq!(first.title, "first question");

        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(user(3, "third").as_bytes()).unwrap();
        file.write_all(br#"{"type":"custom-title","customTitle":"Renamed"}"#)
            .unwrap();
        let (grown, count) = folded(|| record(&path, "s".into()).unwrap().unwrap());
        assert_eq!(count, 2, "only the new line and the unfinished one");
        assert_eq!(grown.title, "Renamed");
        let again = whole(&path).unwrap();
        assert_eq!(
            (&grown.title, &grown.preview, &grown.cwd, grown.updated_at),
            (&again.title, &again.preview, &again.cwd, again.updated_at),
            "the same as reading the whole file"
        );

        // The unfinished line is completed later and read again from its start.
        file.write_all(b"\n").unwrap();
        file.write_all(user(4, "fourth").as_bytes()).unwrap();
        let (finished, count) = folded(|| record(&path, "s".into()).unwrap().unwrap());
        assert_eq!(count, 2);
        assert_eq!(finished.title, "Renamed");
        assert_eq!(
            finished.updated_at,
            whole(&path).unwrap().updated_at,
            "last activity comes from the newest line"
        );
    }

    #[test]
    fn a_rewritten_transcript_is_read_again_from_the_start() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("s.jsonl");
        fs::write(&path, user(1, "original question") + &user(2, "more")).unwrap();
        assert_eq!(whole(&path).unwrap().title, "original question");
        // Same length or longer, different beginning.
        fs::write(
            &path,
            user(1, "replaced question") + &user(2, "more") + &user(3, "x"),
        )
        .unwrap();
        let (rewritten, count) = folded(|| record(&path, "s".into()).unwrap().unwrap());
        assert_eq!(count, 3);
        assert_eq!(rewritten.title, "replaced question");
        // A shorter file cannot continue the last read either.
        fs::write(&path, user(5, "short")).unwrap();
        assert_eq!(record(&path, "s".into()).unwrap().unwrap().title, "short");
    }
}
