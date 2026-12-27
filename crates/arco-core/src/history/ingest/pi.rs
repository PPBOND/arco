//! Indexes a Pi session that has grown from the records that were added. Pi writes one for every
//! step, and a long session holds a hundred megabytes, most of them pictures.

use std::{
    collections::{HashSet, VecDeque},
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Mutex,
};

use arco_agent_api::{SessionRecord, Transcript};
use arco_agent_pi::Follower;
use arco_proto::{ItemKind, ToolCall, ToolKind};

use super::*;
use crate::{
    history::{
        metadata_mark,
        native::{NativeFile, ReadPlace},
    },
    links::{background_shell, shell_reference},
};

/// A smaller file is read whole within a few milliseconds.
const WORTH: u64 = 256 * 1024;
/// Sessions in progress at one time.
const FOLLOWED: usize = 8;
/// How much of its start shows that a file was not written anew.
const HEAD: usize = 4096;

#[derive(Default)]
pub(in crate::history) struct Files {
    /// The sessions that changed last, newest first.
    known: Mutex<VecDeque<Known>>,
    #[cfg(test)]
    pub(in crate::history) disable: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    pub(in crate::history) appended: std::sync::atomic::AtomicUsize,
}

/// A session as far as the index has it.
struct Known {
    path: PathBuf,
    head: Vec<u8>,
    place: ReadPlace,
    /// The mark that the index has for this state.
    indexed: String,
    record: SessionRecord,
    follower: Follower,
    messages: usize,
    shells: Shells,
}

/// Commands that went on in the background, and those whose output another call asked for. Such
/// a call adds to an item that the index wrote long before.
#[derive(Default)]
struct Shells {
    started: HashSet<String>,
    asked: HashSet<String>,
}

impl Shells {
    /// Whether every command still stands alone.
    fn note(&mut self, transcript: &Transcript) -> bool {
        for tool in tools(transcript) {
            if let Some(shell) = shell_reference(tool) {
                self.asked.insert(shell.to_owned());
            } else if let Some(shell) = background_shell(tool)
                && tool.kind == ToolKind::Execute
            {
                self.started.insert(shell.to_owned());
            }
        }
        self.started.is_disjoint(&self.asked)
    }
}

fn tools(transcript: &Transcript) -> impl Iterator<Item = &ToolCall> {
    transcript.items.iter().filter_map(|item| match &item.kind {
        ItemKind::ToolCall(tool) => Some(tool),
        _ => None,
    })
}

/// A session file as it is now. What Pi writes after this moment belongs to the next read.
struct Now {
    file: File,
    meta: fs::Metadata,
    stamp: String,
}

impl Now {
    fn open(path: &Path) -> Option<Self> {
        let file = File::open(path).ok()?;
        let meta = file.metadata().ok()?;
        let stamp = metadata_mark(&meta)?;
        Some(Self { file, meta, stamp })
    }

    fn read(&mut self, from: u64, to: u64) -> Option<Vec<u8>> {
        let size = to.checked_sub(from)?;
        let mut bytes = Vec::with_capacity(usize::try_from(size).ok()?);
        self.file.seek(SeekFrom::Start(from)).ok()?;
        let rest = (&mut self.file).take(size);
        arco_agent_api::blocking::Reader(rest)
            .read_to_end(&mut bytes)
            .ok()?;
        (bytes.len() as u64 == size).then_some(bytes)
    }
}

impl Known {
    /// What was added since, if the file still starts with what was read.
    fn added(&self, now: &mut Now) -> Option<Vec<u8>> {
        let same = self.place.holds(&mut now.file, &now.meta, &now.stamp)
            && now.read(0, self.head.len() as u64)? == self.head;
        same.then(|| now.read(self.place.offset, now.meta.len()))
            .flatten()
    }
}

/// What the index has to write for a session.
struct Update {
    history: IndexedHistory,
    /// The calls that changed, and the mark of the state that they change. Without it the
    /// history is the whole one.
    changes: Option<(HashSet<String>, String)>,
    next: Option<Known>,
}

impl Files {
    fn take(&self, path: &Path) -> Option<Known> {
        let mut known = self.known.lock().unwrap();
        let at = known.iter().position(|session| session.path == path)?;
        known.remove(at)
    }

    fn keep(&self, session: Known) {
        let mut known = self.known.lock().unwrap();
        known.push_front(session);
        known.truncate(FOLLOWED);
    }

    /// Gives a scan the entry of a session that has grown, which it would otherwise read from the
    /// whole file.
    pub(in crate::history) fn preview(&self, file: &mut NativeFile) -> Result<()> {
        let Some(path) = file.paths.first() else {
            return Ok(());
        };
        let session = {
            let mut known = self.known.lock().unwrap();
            let Some(at) = known.iter().position(|session| session.path == *path) else {
                return Ok(());
            };
            if known[at].indexed.trim_end_matches("|arco") == file.mark {
                return Ok(());
            }
            known.remove(at).unwrap()
        };
        let record = Now::open(path)
            .and_then(|mut now| session.added(&mut now))
            .and_then(|added| Follower::grown_record(path, &session.record, &added));
        arco_agent_api::blocking::check()?;
        if record.is_some() {
            file.record = record;
            self.keep(session);
        }
        Ok(())
    }

    /// Reads what was added to a session, or all of it the first time. The ordinary reader takes
    /// over if nothing comes back, and also reports what is wrong with a file.
    fn read(
        &self,
        root: &Path,
        thread: ThreadSummary,
        mark: String,
        title: String,
    ) -> Result<Option<Update>> {
        let mut paths = arco_agent_pi::session_files(root)
            .map_err(crate::internal)?
            .into_iter()
            .filter(|path| arco_agent_pi::session_id(path) == Some(&thread.native_id));
        // A copied session keeps its id.
        let (Some(path), None) = (paths.next(), paths.next()) else {
            return Ok(None);
        };
        let Some(mut now) = Now::open(&path).filter(|now| now.meta.len() >= WORTH) else {
            return Ok(None);
        };
        let session = self.take(&path);
        let old = session
            .as_ref()
            .map(|session| (session.indexed.clone(), session.messages));
        let (record, (transcript, follower), mut shells) = match session {
            Some(session) => {
                let Some(added) = session.added(&mut now) else {
                    return Ok(None);
                };
                let record = Follower::grown_record(&path, &session.record, &added);
                let (Some(record), Some(read)) = (record, session.follower.read(&added)?) else {
                    return Ok(None);
                };
                (record, read, session.shells)
            }
            None => {
                let Some(bytes) = now.read(0, now.meta.len()) else {
                    return Ok(None);
                };
                let Some(record) = Follower::record(&path, &thread.native_id, &bytes)? else {
                    return Ok(None);
                };
                (record, Follower::start(&bytes)?, Shells::default())
            }
        };
        let alone = shells.note(&transcript);
        let projection = Projection::try_from_history(&thread, &transcript.items)?;
        let added = projection.messages.len();
        // The index is written anew once more than half of its rows change, which also puts them
        // in the order of the conversation.
        if old.as_ref().is_some_and(|(_, had)| !alone || added > *had) {
            return Ok(None);
        }
        let changes = old.as_ref().map(|(indexed, _)| {
            let calls = tools(&transcript).map(|tool| tool.call_id.clone());
            (calls.collect(), indexed.clone())
        });
        let next = follower.filter(|_| alone).and_then(|follower| {
            let place = ReadPlace::end(&mut now.file, &now.meta, &now.stamp).ok()?;
            Some(Known {
                head: now.read(0, place.offset.min(HEAD as u64))?,
                path,
                place,
                indexed: mark.clone(),
                record,
                follower,
                messages: added + old.map_or(0, |(_, had)| had),
                shells,
            })
        });
        let history = IndexedHistory {
            thread,
            mark,
            projection,
            usage: transcript.usage,
            title,
        };
        Ok(Some(Update {
            history,
            changes,
            next,
        }))
    }
}

impl Core {
    /// Whether the session is in the index now.
    pub(super) async fn index_pi(
        &self,
        registry: &Registry,
        thread: &ThreadSummary,
        mark: &str,
    ) -> Result<bool> {
        #[cfg(test)]
        if self
            .native_reads
            .pi
            .disable
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Ok(false);
        }
        let Some(root) = registry
            .history_paths
            .get("pi")
            .and_then(|roots| roots.first())
            .cloned()
        else {
            return Ok(false);
        };
        let id = &thread.id;
        // An open session is indexed from its own items.
        let elsewhere = || {
            self.sessions.get(id).is_some()
                || self.thread_deleted(id)
                || self.thread_purged(id)
                || self.history_rolled_back(thread)
        };
        if elsewhere() {
            return Ok(false);
        }
        let generation = self.history_read_generation().await;
        let reads = self.native_reads.clone();
        let source = thread.clone();
        let mark = mark.to_owned();
        let title = self.index_title(&source).into_owned();
        let read = blocking(job("pi-index", "pi", Some(id)), move || {
            reads.pi.read(&root, source, mark, title)
        });
        let Ok(Ok(Some(update))) = time::timeout(Duration::from_secs(30), read).await else {
            return Ok(false);
        };
        let Some(_guard) = self.history_write_guard(generation).await else {
            return Ok(false);
        };
        if elsewhere() {
            return Ok(false);
        }
        let store = self.store.clone();
        let Update {
            history,
            changes,
            next,
        } = update;
        #[cfg(test)]
        let appended = changes.is_some();
        let written = blocking(job("pi-commit", "pi", Some(id)), move || {
            store.index_grown(history, changes)
        })
        .await?;
        let Some(written) = written else {
            return Ok(false);
        };
        #[cfg(test)]
        if appended {
            self.native_reads
                .pi
                .appended
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        if let Some(next) = next {
            self.native_reads.pi.keep(next);
        }
        self.publish_history(written);
        Ok(true)
    }
}
