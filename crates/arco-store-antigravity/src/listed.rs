//! What a listing can use of the listing before it. While a conversation goes on, its store is
//! listed every few seconds, and the thousands of logs and hundreds of conversations around it
//! stay as they are.

use std::{
    ffi::{OsStr, OsString},
    time::{Duration, SystemTime},
};

use super::*;

/// The length of a file and the time of its last change.
pub(super) type Stamp = (u64, SystemTime);

pub(super) fn stamp(meta: &fs::Metadata) -> Option<Stamp> {
    Some((meta.len(), meta.modified().ok()?))
}

/// A run names the conversation it creates in its log well within this time.
const NAMED_WITHIN: Duration = Duration::from_secs(120);

#[derive(Debug, Default)]
pub(super) struct Listed {
    conversations: HashSet<String>,
    logs: BTreeMap<OsString, Log>,
    facts: HashMap<String, (FactsKey, FileFacts)>,
}

/// The state of the file, and whether the time of its last step was wanted.
pub(super) type FactsKey = (Stamp, bool);

/// What the log of one `agy` run says about conversations.
#[derive(Debug)]
struct Log {
    /// As its folder shows it.
    stamp: Option<Stamp>,
    /// The bytes read.
    len: u64,
    mode: CliMode,
    created: Vec<String>,
}

impl Log {
    fn read(path: &Path, name: &OsStr, stamp: Option<Stamp>) -> Option<Self> {
        const CREATED: &str = "Created conversation ";
        let mut bytes = Vec::new();
        arco_agent_api::blocking::Reader(fs::File::open(path).ok()?)
            .read_to_end(&mut bytes)
            .ok()?;
        let text = String::from_utf8_lossy(&bytes);
        let mode = if name.to_string_lossy().starts_with("acp-server") {
            CliMode::Acp
        } else if text.contains("printmode.go") || text.contains("Print mode:") {
            CliMode::Print
        } else {
            CliMode::Interactive
        };
        let created = text
            .match_indices(CREATED)
            .map(|(at, _)| {
                text[at + CREATED.len()..]
                    .chars()
                    .take_while(|c| c.is_ascii_hexdigit() || *c == '-')
                    .collect::<String>()
            })
            .filter(|id| !id.is_empty())
            .collect();
        Some(Self {
            stamp,
            len: bytes.len() as u64,
            mode,
            created,
        })
    }
}

fn is_new(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|meta| meta.created().or_else(|_| meta.modified()))
        .is_ok_and(|time| time.elapsed().is_ok_and(|age| age < NAMED_WITHIN))
}

impl Listed {
    /// Which CLI conversations were created by which kind of `agy` run, from the CLI's own logs.
    ///
    /// Windows updates the size and time in a folder when a file is closed, so the log of a run in
    /// progress can look unchanged there. Asking each log itself takes ten times as long. That is
    /// worth it only while the logs do not name a new conversation.
    pub(super) fn cli_modes(
        &mut self,
        root: &Path,
        files: &BTreeMap<String, PathBuf>,
    ) -> HashMap<String, CliMode> {
        let ask_each = {
            let named: HashSet<&str> = self
                .logs
                .values()
                .flat_map(|log| &log.created)
                .map(String::as_str)
                .collect();
            files.iter().any(|(id, path)| {
                !named.contains(id.as_str()) && (!self.conversations.contains(id) || is_new(path))
            })
        };
        let mut names = HashSet::new();
        let logs = fs::read_dir(root.join("log")).into_iter().flatten();
        for entry in logs.flatten() {
            if arco_agent_api::blocking::cancelled() {
                return HashMap::new();
            }
            let name = entry.file_name();
            if !name.to_string_lossy().ends_with(".log") {
                continue;
            }
            let path = entry.path();
            let shown = entry.metadata().ok().and_then(|meta| stamp(&meta));
            let unchanged = self.logs.get(&name).is_some_and(|log| {
                if ask_each {
                    fs::metadata(&path).is_ok_and(|meta| meta.len() == log.len)
                } else {
                    shown.is_some() && log.stamp == shown
                }
            });
            if !unchanged && let Some(log) = Log::read(&path, &name, shown) {
                self.logs.insert(name.clone(), log);
            }
            names.insert(name);
        }
        self.logs.retain(|name, _| names.contains(name));
        let mut modes = HashMap::new();
        for log in self.logs.values() {
            for id in &log.created {
                modes.entry(id.clone()).or_insert(log.mode);
            }
        }
        modes
    }

    /// `key` is absent while changes wait outside the file.
    pub(super) fn facts(
        &mut self,
        id: &str,
        key: Option<FactsKey>,
        read: impl FnOnce() -> rusqlite::Result<FileFacts>,
    ) -> FileFacts {
        if let Some((known, facts)) = self.facts.get(id)
            && key == Some(*known)
        {
            return facts.clone();
        }
        let Ok(facts) = read() else {
            return FileFacts::default();
        };
        if let Some(key) = key {
            self.facts.insert(id.to_owned(), (key, facts.clone()));
        }
        facts
    }

    /// Ends a listing: what the store no longer has is forgotten.
    pub(super) fn keep(&mut self, files: BTreeMap<String, PathBuf>) {
        self.facts.retain(|id, _| files.contains_key(id));
        self.conversations = files.into_keys().collect();
    }
}
