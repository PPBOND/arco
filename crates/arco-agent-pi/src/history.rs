//! Pi's session files: one JSON record per line, in a tree whose newest record is the leaf.
//! Records off the path to the leaf belong to branches the user left.

use std::{
    collections::HashMap,
    ffi::OsStr,
    fs::{self, File},
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use arco_agent_api::{ItemDraft, Result, SessionRecord, Transcript};
use arco_proto::{
    ItemKind, NoticeLevel, StopReason, ThreadSource, ThreadUsage, TokenUsage, ToolCall,
    ToolContent, ToolKind, ToolStatus,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{internal, items, string};

mod follow;
pub use follow::Follower;

const TITLE: usize = 100;
const PREVIEW: usize = 300;
/// Where the kind, id and parent of a record are, in the order Pi writes them.
const HEAD: usize = 256;

/// Pi's own folder, with its sign-ins and settings.
pub fn agent_folder(env: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    env("PI_CODING_AGENT_DIR")
        .map(expand)
        .or_else(|| Some(std::env::home_dir()?.join(".pi").join("agent")))
}

/// The folder with Pi's sessions: its own setting, or a folder of its configuration.
pub fn sessions_folder(env: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    if let Some(folder) = env("PI_CODING_AGENT_SESSION_DIR") {
        return Some(expand(folder));
    }
    let agent = agent_folder(env)?;
    let settings = fs::read(agent.join("settings.json")).ok();
    let configured = settings
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|settings| string(&settings, "sessionDir").map(PathBuf::from))
        .map(expand)
        // A relative folder is a different one in every project.
        .filter(|folder| folder.is_absolute());
    Some(configured.unwrap_or_else(|| agent.join("sessions")))
}

fn expand(folder: PathBuf) -> PathBuf {
    match folder.strip_prefix("~") {
        Ok(rest) => std::env::home_dir().map_or_else(|| folder.clone(), |home| home.join(rest)),
        Err(_) => folder,
    }
}

/// The session a file holds. Pi names the file after its start and the session's id.
pub fn session_id(path: &Path) -> Option<&str> {
    if path.extension() != Some(OsStr::new("jsonl")) {
        return None;
    }
    let (_, id) = path.file_stem()?.to_str()?.split_once('_')?;
    (!id.is_empty()).then_some(id)
}

/// Every session file, directly in the folder or in the one of its project.
pub fn session_files(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in entries(root)? {
        if session_id(&entry).is_some() {
            files.push(entry);
        } else if entry.extension().is_none() && entry.is_dir() {
            files.extend(
                entries(&entry)?
                    .into_iter()
                    .filter(|p| session_id(p).is_some()),
            );
        }
    }
    Ok(files)
}

fn entries(folder: &Path) -> io::Result<Vec<PathBuf>> {
    match fs::read_dir(folder) {
        Ok(entries) => entries
            .map(|entry| {
                arco_agent_api::blocking::check_io()?;
                Ok(entry?.path())
            })
            .collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

pub(crate) fn locate(root: &Path, id: &str) -> Result<Option<PathBuf>> {
    let files = session_files(root).map_err(internal)?;
    let mut found: Vec<_> = files
        .into_iter()
        .filter(|path| session_id(path) == Some(id))
        .collect();
    // A copied session keeps its id. The one written last is the one in use.
    found.sort_by_key(|path| fs::metadata(path).and_then(|data| data.modified()).ok());
    Ok(found.pop())
}

/// The name, folder and latest activity of a session. `None` for one without a message, which Pi
/// or a tool built on it can leave behind.
pub fn record(path: &Path, id: &str) -> Result<Option<SessionRecord>> {
    let file = File::open(path).map_err(internal)?;
    let modified = file.metadata().map(|data| modified(&data));
    read_record(file, path, id, modified.unwrap_or_default())
}

/// When a file changed last, for a session whose newest record has no time.
fn modified(data: &fs::Metadata) -> i64 {
    let time = data.modified().ok();
    time.and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|time| time.as_millis() as i64)
        .unwrap_or_default()
}

fn read_record(
    file: impl io::Read,
    path: &Path,
    id: &str,
    modified: i64,
) -> Result<Option<SessionRecord>> {
    let mut record = SessionRecord {
        native_id: id.into(),
        title: String::new(),
        preview: None,
        cwd: None,
        created_at: None,
        updated_at: 0,
        source: ThreadSource::Unknown,
        origin: None,
        model: None,
        resumable: true,
        parent_native_id: None,
        internal: false,
    };
    let mut name = None;
    let mut last = Vec::new();
    lines(file, |line| {
        let kind = Head::read(line).map(|head| head.kind);
        match kind {
            Some(Kind::Session) => {
                if let Ok(row) = serde_json::from_slice::<Value>(line) {
                    record.cwd = string(&row, "cwd").map(PathBuf::from);
                    record.created_at = string(&row, "timestamp").and_then(iso_millis);
                }
            }
            Some(Kind::SessionInfo) => {
                if let Ok(row) = serde_json::from_slice::<Value>(line) {
                    name = string(&row, "name")
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_owned);
                }
            }
            Some(Kind::Message) if record.preview.is_none() && role(line, b"user") => {
                if let Ok(row) = serde_json::from_slice::<Value>(line) {
                    let text = items::text_of(&row["message"]["content"]);
                    let text = arco_agent_api::own_words(&text);
                    record.preview = Some(text.chars().take(PREVIEW).collect());
                }
            }
            _ => {}
        }
        last.clear();
        last.extend_from_slice(&line[..line.len().min(HEAD)]);
    })
    .map_err(internal)?;
    let Some(preview) = &record.preview else {
        return Ok(None);
    };
    record.title = name.unwrap_or_else(|| {
        let line = preview.lines().next().unwrap_or_default();
        line.chars().take(TITLE).collect()
    });
    if record.title.is_empty() {
        record.title = "Pi session".into();
    }
    record.updated_at = written(&last).unwrap_or(modified);
    record.model = last_model(path);
    Ok(Some(record.classify("pi")))
}

/// When a record was written, if its head says so.
fn written(line: &[u8]) -> Option<i64> {
    let head = &line[..line.len().min(HEAD)];
    find(head, br#""timestamp":""#).and_then(iso_millis)
}

/// The model of the newest reply.
fn last_model(path: &Path) -> Option<String> {
    last_reply(path, |message| string(message, "model").map(str::to_owned))
}

/// Takes something from the newest reply. Its record is near the end, so only that part is read.
pub(super) fn last_reply<T>(path: &Path, take: impl Fn(&Value) -> Option<T>) -> Option<T> {
    use std::io::{Read, Seek, SeekFrom};
    const TAIL: u64 = 256 * 1024;
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(TAIL))).ok()?;
    let mut tail = Vec::new();
    file.take(TAIL).read_to_end(&mut tail).ok()?;
    let mut rows = tail.split(|byte| *byte == b'\n').rev();
    rows.find_map(|line| {
        if !role(line, b"assistant") {
            return None;
        }
        let row = serde_json::from_slice::<Value>(line).ok()?;
        take(&row["message"])
    })
}

fn lines(file: impl io::Read, mut each: impl FnMut(&[u8])) -> io::Result<()> {
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut line = Vec::new();
    loop {
        arco_agent_api::blocking::check_io()?;
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let end = line.trim_ascii_end().len();
        if end > 0 {
            each(&line[..end]);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Session,
    Message,
    SessionInfo,
    Compaction,
    BranchSummary,
    CustomMessage,
    Usage,
    Other,
}

/// The fields that place a record in the tree, read without its content.
#[derive(Debug, PartialEq)]
struct Head<'a> {
    kind: Kind,
    id: &'a str,
    parent: Option<&'a str>,
}

impl<'a> Head<'a> {
    fn read(line: &'a [u8]) -> Option<Self> {
        Self::fast(line).or_else(|| Self::slow(line))
    }

    /// Pi writes these fields first. A record that differs is parsed as a whole.
    fn fast(line: &'a [u8]) -> Option<Self> {
        let rest = line.strip_prefix(br#"{"type":""#)?;
        let kind = Kind::named(until_quote(rest)?);
        let head = &line[..line.len().min(HEAD)];
        if kind == Kind::Session {
            return Some(Self {
                kind,
                id: "",
                parent: None,
            });
        }
        let head = match memchr::memmem::find(head, br#""message":"#) {
            Some(end) => &head[..end],
            None => head,
        };
        let id = find(head, br#""id":""#)?;
        let parent = match find(head, br#""parentId":""#) {
            Some(parent) => Some(parent),
            None if memchr::memmem::find(head, br#""parentId":null"#).is_some() => None,
            None => return None,
        };
        Some(Self { kind, id, parent })
    }

    fn slow(line: &'a [u8]) -> Option<Self> {
        #[derive(Deserialize)]
        struct Row<'a> {
            #[serde(rename = "type")]
            kind: &'a str,
            #[serde(default)]
            id: &'a str,
            #[serde(default, rename = "parentId")]
            parent: Option<&'a str>,
        }
        let row: Row<'a> = serde_json::from_slice(line).ok()?;
        Some(Self {
            kind: Kind::named(row.kind),
            id: row.id,
            parent: row.parent,
        })
    }
}

impl Kind {
    fn named(kind: &str) -> Self {
        match kind {
            "session" => Self::Session,
            "message" => Self::Message,
            "session_info" => Self::SessionInfo,
            "compaction" => Self::Compaction,
            "branch_summary" => Self::BranchSummary,
            "custom_message" => Self::CustomMessage,
            "usage" => Self::Usage,
            _ => Self::Other,
        }
    }
}

fn until_quote(text: &[u8]) -> Option<&str> {
    std::str::from_utf8(&text[..memchr::memchr(b'"', text)?]).ok()
}

/// The text after `key`, up to its closing quote. Ids and time stamps have no escapes.
fn find<'a>(head: &'a [u8], key: &[u8]) -> Option<&'a str> {
    let at = memchr::memmem::find(head, key)?;
    until_quote(&head[at + key.len()..])
}

fn role(line: &[u8], role: &[u8]) -> bool {
    let head = &line[..line.len().min(HEAD * 2)];
    memchr::memmem::find(head, br#""message":{"role":""#).is_some_and(|at| {
        head[at + br#""message":{"role":""#.len()..]
            .strip_prefix(role)
            .is_some_and(|rest| rest.starts_with(b"\""))
    })
}

pub(crate) fn read(path: &Path) -> Result<Transcript> {
    let bytes = fs::read(path).map_err(internal)?;
    transcript(&bytes)
}

/// The conversation in a file that `session_files` named. Nothing if the file is gone since.
pub fn read_file(path: &Path) -> Result<Option<Transcript>> {
    match fs::read(path) {
        Ok(bytes) => transcript(&bytes).map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(internal(error)),
    }
}

/// The conversation up to the newest record.
fn transcript(bytes: &[u8]) -> Result<Transcript> {
    Ok(Tree::read(bytes)?.log()?.finish())
}

struct Tree<'a> {
    rows: Vec<(Head<'a>, &'a [u8])>,
    /// The rows that lead to the newest one, oldest first.
    path: Vec<usize>,
}

impl<'a> Tree<'a> {
    fn read(bytes: &'a [u8]) -> Result<Self> {
        let mut rows = Vec::new();
        let mut places: HashMap<&str, usize> = HashMap::new();
        for line in bytes.split(|byte| *byte == b'\n') {
            arco_agent_api::blocking::check()?;
            let line = line.trim_ascii();
            // A session that is being written can end in half a line.
            let Some(head) = Head::read(line).filter(|head| head.kind != Kind::Session) else {
                continue;
            };
            places.insert(head.id, rows.len());
            rows.push((head, line));
        }
        let mut path = Vec::new();
        let mut next = rows.len().checked_sub(1);
        while let Some(at) = next {
            path.push(at);
            // A record follows its parent. Anything else would be a circle.
            next = rows[at]
                .0
                .parent
                .and_then(|parent| places.get(parent).copied())
                .filter(|parent| *parent < at);
        }
        path.reverse();
        Ok(Self { rows, path })
    }

    fn log(&self) -> Result<Log> {
        let mut log = Log::default();
        for at in &self.path {
            arco_agent_api::blocking::check()?;
            let (head, line) = &self.rows[*at];
            if head.kind == Kind::Other {
                continue;
            }
            if let Ok(row) = serde_json::from_slice::<Value>(line) {
                log.row(head, &row);
            }
        }
        Ok(log)
    }
}

#[derive(Clone)]
struct Turn {
    id: String,
    started: i64,
    usage: TokenUsage,
}

#[derive(Clone, Default)]
struct Log {
    items: Vec<ItemDraft>,
    places: HashMap<String, usize>,
    calls: items::Calls,
    turn: Option<Turn>,
    /// How the newest reply ended its turn, until another message follows.
    ended: Option<(StopReason, i64, Option<String>)>,
    total: TokenUsage,
    used: Option<u64>,
}

impl Log {
    fn put(&mut self, item: ItemDraft) {
        if let Some(at) = self.places.get(&item.id) {
            self.items[*at] = item;
        } else {
            self.places.insert(item.id.clone(), self.items.len());
            self.items.push(item);
        }
    }

    fn row(&mut self, head: &Head<'_>, row: &Value) {
        let at = string(row, "timestamp").and_then(iso_millis);
        match head.kind {
            Kind::Message => self.message(head.id, &row["message"], at),
            Kind::Compaction => {
                let detail = json!({"tokensBefore": row["tokensBefore"]});
                self.notice(
                    head.id,
                    at,
                    NoticeLevel::Info,
                    items::COMPACTED,
                    Some(detail),
                );
                self.spent(&row["usage"]);
                self.used = None;
            }
            Kind::BranchSummary => {
                let summary = string(row, "summary").unwrap_or_default();
                let text = "Pi summarized the branch that was left";
                self.notice(head.id, at, NoticeLevel::Info, text, Some(json!(summary)));
                self.spent(&row["usage"]);
            }
            Kind::CustomMessage if row["display"] == true => {
                let text = items::text_of(&row["content"]);
                self.notice(head.id, at, NoticeLevel::Info, text, None);
            }
            Kind::Usage => self.spent(&row["usage"]),
            _ => {}
        }
    }

    fn notice(
        &mut self,
        id: &str,
        at: Option<i64>,
        level: NoticeLevel,
        text: impl Into<String>,
        detail: Option<Value>,
    ) {
        let text = text.into();
        if text.trim().is_empty() {
            return;
        }
        let turn = self.turn.as_ref().map(|turn| turn.id.clone());
        let id = format!("note:{id}");
        self.put(items::notice(id, at, turn.as_deref(), level, text, detail));
    }

    fn spent(&mut self, usage: &Value) {
        if usage.is_object() {
            items::add_usage(&mut self.total, &items::token_usage(usage));
        }
    }

    fn message(&mut self, id: &str, message: &Value, at: Option<i64>) {
        match string(message, "role") {
            Some("user") => self.user(message),
            Some("assistant") => self.reply(message, at),
            Some("toolResult") => {
                if let Some(call) = string(message, "toolCallId") {
                    let failed = message["isError"] == true;
                    if let Some(item) = self.calls.settle(call, message, failed) {
                        self.put(item);
                    }
                }
            }
            Some("bashExecution") => {
                let code = message["exitCode"]
                    .as_i64()
                    .and_then(|n| i32::try_from(n).ok());
                let command = string(message, "command").unwrap_or_default();
                let turn_id = self.turn.as_ref().map(|turn| turn.id.clone());
                self.put(ItemDraft {
                    id: format!("bash:{id}"),
                    ts: at,
                    turn_id,
                    kind: ItemKind::ToolCall(ToolCall {
                        call_id: id.into(),
                        kind: ToolKind::Execute,
                        name: Some("bash".into()),
                        title: command.into(),
                        status: match code {
                            _ if message["cancelled"] == true => ToolStatus::Cancelled,
                            Some(0) => ToolStatus::Completed,
                            _ => ToolStatus::Failed,
                        },
                        input: Some(json!({"command": command})),
                        output: None,
                        content: vec![ToolContent::Terminal {
                            command: Some(command.into()),
                            cwd: None,
                            output: string(message, "output").unwrap_or_default().into(),
                            output_deferred: None,
                            exit_code: code,
                        }],
                        locations: Vec::new(),
                        child_thread_ids: Vec::new(),
                    }),
                });
            }
            Some("custom") if message["display"] == true => {
                let text = items::text_of(&message["content"]);
                self.notice(id, at, NoticeLevel::Info, text, None);
            }
            _ => {}
        }
    }

    fn user(&mut self, message: &Value) {
        let content = items::content(&message["content"]);
        if content.is_empty() {
            return;
        }
        let id = items::user_id(message);
        let sent = items::stamp(message);
        // A message that arrives between two steps steers the turn that runs.
        if self.turn.is_none() || self.ended.is_some() {
            self.end_turn();
            self.turn = Some(Turn {
                // The core matches these to the turns of a live session by their messages.
                id: format!("replay:{id}"),
                started: sent,
                usage: TokenUsage::default(),
            });
        }
        let turn_id = self.turn.as_ref().map(|turn| turn.id.clone());
        self.put(ItemDraft {
            id,
            ts: (sent > 0).then_some(sent),
            turn_id,
            kind: ItemKind::user(content),
        });
    }

    fn reply(&mut self, message: &Value, at: Option<i64>) {
        let turn = self.turn.as_ref().map(|turn| turn.id.clone());
        for item in items::reply(message, turn.as_deref(), &mut self.calls) {
            self.put(item);
        }
        let usage = items::token_usage(&message["usage"]);
        items::add_usage(&mut self.total, &usage);
        self.used = items::context_used(&message["usage"]).or(self.used);
        if let Some(turn) = &mut self.turn {
            items::add_usage(&mut turn.usage, &usage);
        }
        let reason = match string(message, "stopReason") {
            Some("length") => StopReason::MaxTokens,
            Some("error") => StopReason::Error,
            Some("aborted") => StopReason::Cancelled,
            Some("toolUse") => {
                self.ended = None;
                return;
            }
            _ => StopReason::EndTurn,
        };
        let error = string(message, "errorMessage")
            .filter(|_| reason == StopReason::Error)
            .map(str::to_owned);
        let ended = at.unwrap_or_else(|| items::stamp(message));
        self.ended = Some((reason, ended, error));
    }

    fn end_turn(&mut self) {
        let (Some(turn), Some((reason, at, error))) = (self.turn.take(), self.ended.take()) else {
            return;
        };
        for item in self.calls.abandon() {
            self.put(item);
        }
        if let Some(error) = error {
            let id = format!("error:{}", turn.id);
            let level = NoticeLevel::Error;
            self.put(items::notice(
                id,
                Some(at),
                Some(&turn.id),
                level,
                error,
                None,
            ));
        }
        let took = (turn.started > 0 && at >= turn.started).then(|| (at - turn.started) as u64);
        let usage = (turn.usage != TokenUsage::default()).then_some(turn.usage);
        self.put(ItemDraft::turn_end(&turn.id, reason, Some(at), took, usage));
    }

    fn finish(mut self) -> Transcript {
        let last = self.turn.as_ref().map(|turn| turn.usage.clone());
        self.end_turn();
        let last_turn = last
            .filter(|usage| *usage != TokenUsage::default())
            .map(|usage| TokenUsage {
                context_used: self.used,
                ..usage
            });
        Transcript {
            items: self.items,
            usage: ThreadUsage {
                last_turn,
                total: (self.total != TokenUsage::default()).then_some(self.total),
                ..ThreadUsage::default()
            },
            ..Transcript::default()
        }
    }
}

/// Milliseconds since 1970 of a UTC time as JavaScript writes it.
pub(crate) fn iso_millis(text: &str) -> Option<i64> {
    let number = |start: usize, end: usize| text.get(start..end)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if !text.ends_with('Z') || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let millis = match text.as_bytes().get(19) {
        Some(b'.') => number(20, 23)?,
        _ => 0,
    };
    // Days since 1970, counting years from March so that a leap day is the last one.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let in_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + in_era * 365 + in_era / 4 - in_era / 100 + of_year - 719_468;
    Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1000 + millis)
}

#[cfg(test)]
mod tests;
