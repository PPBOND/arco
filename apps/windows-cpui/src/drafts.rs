//! Device-local drafts and last conversation. The same I/O worker orders writes before shutdown.
use crate::{Conversation, application::Pending};
use arco_proto::ContentBlock;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};
const MAX_RECORD_BYTES: usize = 256 * 1024 * 1024;
const IMAGE_DIR: &str = "images";
const IMAGE_REF: &str = "arco-draft-image:";

fn digest(data: &str) -> String {
    arco_core::sha256_hex(data.as_bytes())
}

/// Image bytes shared between the composer and the writer, so a text edit never copies or rewrites them.
struct Blob {
    data: String,
    hash: OnceLock<String>,
}
impl Blob {
    fn new(data: String) -> Arc<Self> {
        Arc::new(Self {
            data,
            hash: OnceLock::new(),
        })
    }
    fn hash(&self) -> &str {
        self.hash.get_or_init(|| digest(&self.data))
    }
}

#[derive(Default)]
pub(crate) struct Attachments {
    values: HashMap<String, Vec<ContentBlock>>,
    changed: BTreeSet<String>,
    pub(crate) thumbnails: crate::document::Thumbnails,
}
impl std::ops::Deref for Attachments {
    type Target = HashMap<String, Vec<ContentBlock>>;
    fn deref(&self) -> &Self::Target {
        &self.values
    }
}
impl Attachments {
    pub fn insert(&mut self, key: String, value: Vec<ContentBlock>) {
        self.thumbnails.invalidate(&key);
        self.changed.insert(key.clone());
        self.values.insert(key, value);
    }
    pub fn remove(&mut self, key: &str) -> Option<Vec<ContentBlock>> {
        self.thumbnails.invalidate(key);
        self.changed.insert(key.into());
        self.values.remove(key)
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Vec<ContentBlock>> {
        self.thumbnails.invalidate(key);
        self.changed.insert(key.into());
        self.values.get_mut(key)
    }
    pub fn entry(
        &mut self,
        key: String,
    ) -> std::collections::hash_map::Entry<'_, String, Vec<ContentBlock>> {
        self.thumbnails.invalidate(&key);
        self.changed.insert(key.clone());
        self.values.entry(key)
    }
    pub fn take_for_view(&mut self, key: &str) -> Vec<ContentBlock> {
        self.values.remove(key).unwrap_or_default()
    }
    pub fn restore_view(&mut self, key: &str, value: Vec<ContentBlock>, changed: bool) {
        if changed {
            self.thumbnails.invalidate(key);
            self.changed.insert(key.into());
        }
        if !value.is_empty() {
            self.values.insert(key.into(), value);
        }
    }
}

fn share_images(
    cache: &mut HashMap<String, Vec<Arc<Blob>>>,
    key: &str,
    attachments: &[ContentBlock],
    changed: bool,
) -> (Vec<ContentBlock>, Vec<Arc<Blob>>) {
    let previous = cache.remove(key).unwrap_or_default();
    let by_data: HashMap<_, _> = if changed {
        previous
            .iter()
            .map(|blob| (blob.data.as_str(), blob))
            .collect()
    } else {
        HashMap::new()
    };
    let mut images = Vec::new();
    let blocks = attachments
        .iter()
        .map(|block| match block {
            ContentBlock::Image {
                mime_type,
                data: Some(data),
                ..
            } => {
                let blob = if changed {
                    by_data.get(data.as_str()).copied()
                } else {
                    previous.get(images.len())
                }
                .cloned()
                .unwrap_or_else(|| Blob::new(data.clone()));
                images.push(blob);
                ContentBlock::Image {
                    mime_type: mime_type.clone(),
                    data: None,
                    uri: None,
                }
            }
            other => other.clone(),
        })
        .collect();
    if !images.is_empty() {
        cache.insert(key.into(), images.clone());
    }
    (blocks, images)
}

struct Limited<'a> {
    inner: &'a mut std::fs::File,
    remaining: usize,
}
impl Write for Limited<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.remaining {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "The draft exceeds the supported size.",
            ));
        }
        let written = self.inner.write(bytes)?;
        self.remaining -= written;
        Ok(written)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct Saved {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    child_model: Option<(String, Option<String>)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<arco_proto::conversation::Target>,
    #[serde(default)]
    text: String,
    #[serde(default, skip_serializing)]
    attachments: Vec<ContentBlock>,
    #[serde(skip)]
    images: Vec<Arc<Blob>>,
    #[serde(skip)]
    transaction_images: Vec<Arc<Blob>>,
    #[serde(default)]
    mentioned: BTreeSet<String>,
    #[serde(default)]
    reviews: Vec<crate::review::Draft>,
    #[serde(default)]
    replies: Vec<crate::replies::Reply>,
    #[serde(default)]
    attempt: Option<Arc<Attempt>>,
    #[serde(default, rename = "queuedEdits", skip_serializing_if = "Vec::is_empty")]
    queued_edits: Vec<QueuedEdit>,
}
#[derive(Clone, Serialize, Deserialize)]
struct QueuedEdit {
    id: String,
    content: Vec<ContentBlock>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Attempt {
    /// Content positions until the writer resolves the shared images to URIs.
    /// These handles never cross the serialization boundary.
    #[serde(skip)]
    image_slots: Vec<(usize, Arc<Blob>)>,
    method: String,
    params: Value,
    text: String,
    reviews: Vec<crate::review::Draft>,
    replies: Vec<crate::replies::Reply>,
}

// A receipt and a queued edit each name immutable content until they settle.
#[derive(Clone)]
struct Captured<T> {
    value: T,
    images: Vec<Arc<Blob>>,
}
fn image_reference(data: String, images: &mut Vec<Arc<Blob>>) -> String {
    let blob = Blob::new(data);
    let uri = format!("{IMAGE_REF}{}", blob.hash());
    images.push(blob);
    uri
}
fn compact_attempt(attempt: &mut Attempt, images: &mut Vec<Arc<Blob>>) {
    if let Some(parts) = attempt.params["content"].as_array_mut() {
        for part in parts.iter_mut().filter(|part| part["type"] == "image") {
            if let Some(Value::String(data)) = part.as_object_mut().and_then(|p| p.remove("data")) {
                part["uri"] = image_reference(data, images).into();
            }
        }
    }
}
fn compact_edit(edit: &mut QueuedEdit, images: &mut Vec<Arc<Blob>>) {
    for block in &mut edit.content {
        if let ContentBlock::Image { data, uri, .. } = block
            && let Some(bytes) = data.take()
        {
            *uri = Some(image_reference(bytes, images));
        }
    }
}
#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    key: String,
    draft: Saved,
}
#[derive(Serialize)]
struct FileRef<'a> {
    version: u32,
    key: &'a str,
    draft: DraftRef<'a>,
}
#[derive(Serialize)]
struct DraftRef<'a> {
    #[serde(flatten)]
    draft: &'a Saved,
    attachments: Vec<ContentBlock>,
}
struct Patch {
    revision: u64,
    draft: Saved,
}
enum Command {
    Write(Vec<(String, Patch)>),
    RememberThread(String),
    RememberSplit(Option<crate::split::Layout>),
    RememberPlaces(Places),
    Claim(Vec<String>),
    Retry,
    Barrier(u64),
    StopQuiet,
    Stop,
}
enum Reply {
    Loaded(Load),
    Recovered(Vec<(String, Option<Saved>)>),
    LoadStatus(String),
    Barrier(u64),
    Failed {
        key: String,
        revision: u64,
        error: String,
    },
    Written {
        key: String,
        revision: u64,
    },
}
pub(crate) struct Worker {
    tx: mpsc::Sender<Command>,
    rx: mpsc::Receiver<Reply>,
    join: Option<thread::JoinHandle<()>>,
    stopping: bool,
}
impl Drop for Worker {
    fn drop(&mut self) {
        let trace = std::env::var_os("CPUI_TRACE").is_some();
        let stopping = Instant::now();
        if trace {
            eprintln!("arco-native: lifecycle phase=drafts-stop-requested");
        }
        if !self.stopping {
            let _ = self.tx.send(Command::Stop);
        }
        if let Some(join) = self.join.take() {
            if trace {
                eprintln!("arco-native: lifecycle phase=drafts-worker-join-begin");
            }
            let _ = join.join();
            if trace {
                eprintln!(
                    "arco-native: lifecycle phase=drafts-worker-join-end elapsed_ms={:.1}",
                    stopping.elapsed().as_secs_f64() * 1000.
                );
            }
        }
    }
}
#[derive(Default)]
pub(crate) struct State {
    pub(crate) child_models: HashMap<String, (String, Option<String>)>,
    worker: Option<Worker>,
    last_thread: String,
    saved_generation: u64,
    /// As they are kept, and since when they have been what they are now.
    places: Places,
    moved: Option<(Places, Instant)>,
    dirty: BTreeSet<String>,
    touched: BTreeSet<String>,
    known: BTreeSet<String>,
    protected: BTreeMap<String, String>,
    read_started: bool,
    /// The core runs elsewhere and gave no directory, so drafts end with this window.
    memory_only: bool,
    loaded: bool,
    stopped: bool,
    due: Option<Instant>,
    next: u64,
    latest: BTreeMap<String, u64>,
    shutdown_barrier: Option<(u64, bool)>,
    failed: BTreeMap<String, (u64, String)>,
    load_error: String,
    error: String,
    deferred: BTreeMap<u64, Deferred>,
    images: HashMap<String, Vec<Arc<Blob>>>,
    attempts: HashMap<String, Arc<Attempt>>,
    edits: HashMap<u64, Captured<QueuedEdit>>,
}
struct Deferred {
    key: String,
    revision: u64,
    command: crate::backend::Command,
}
fn filename(key: &str) -> String {
    format!("{}.json", digest(key))
}
#[derive(Default)]
struct Load {
    last_thread: String,
    /// The conversations of a split window.
    split: Option<crate::split::Layout>,
    places: Places,
    drafts: HashMap<String, Saved>,
    blocked: BTreeMap<String, String>,
}
#[derive(Default)]
struct Journal {
    blocked: BTreeMap<String, String>,
    claimed: BTreeSet<String>,
    unclaimed: HashMap<String, Saved>,
    images: HashMap<String, Vec<String>>,
}
impl Journal {
    fn observe(&mut self, key: &str, draft: &Saved) {
        if !self.claimed.contains(key)
            && (draft.attempt.is_some() || !draft.queued_edits.is_empty())
        {
            self.unclaimed.entry(key.into()).or_insert_with(|| Saved {
                // Keep the restore copy on the worker so the UI can move the original into recovery.
                attempt: draft.attempt.as_deref().cloned().map(Arc::new),
                queued_edits: draft.queued_edits.clone(),
                ..Default::default()
            });
        }
    }
    fn preserve(&self, key: &str, draft: &mut Saved) -> Result<(), String> {
        let Some(previous) = self.unclaimed.get(key) else {
            return Ok(());
        };
        if let Some(attempt) = &previous.attempt {
            if let Some(current) = &draft.attempt {
                if current.method != attempt.method
                    || current.params["clientMessageId"] != attempt.params["clientMessageId"]
                {
                    return Err(
                        "An earlier send receipt must be restored before this draft can be saved."
                            .into(),
                    );
                }
            } else {
                draft.attempt = Some(attempt.clone());
            }
        }
        let mut seen: BTreeSet<_> = draft
            .queued_edits
            .iter()
            .map(|edit| edit.id.clone())
            .collect();
        for edit in &previous.queued_edits {
            if seen.insert(edit.id.clone()) {
                draft.queued_edits.push(edit.clone());
            }
        }
        Ok(())
    }
    fn claim(&mut self, keys: Vec<String>) {
        for key in keys {
            if self.blocked.contains_key(&filename(&key)) {
                self.claimed.remove(&key);
                continue;
            }
            self.unclaimed.remove(&key);
            self.claimed.insert(key);
        }
    }
}
fn directory(root: &Path) -> Result<(), String> {
    let metadata = match root.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    #[cfg(windows)]
    let redirected = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let redirected = metadata.file_type().is_symlink();
    if !metadata.is_dir() || redirected {
        return Err("The saved-draft directory is not an ordinary directory.".into());
    }
    Ok(())
}

// This small marker is separate from the hashed draft records: clearing a
// draft must not clear the selection, and a bad marker cannot block sending.
const LAST_THREAD: &str = "last-thread";
const SPLIT: &str = "split.json";
const PLACES: &str = "places.json";

/// Where the readers of open conversations are in earlier sessions of them.
type Places = BTreeMap<String, crate::reading::Place>;

impl Drop for Conversation {
    fn drop(&mut self) {
        self.flush_drafts(true);
    }
}

#[path = "drafts/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "drafts/reading.rs"]
mod reading;
use reading::*;
#[path = "drafts/writing.rs"]
mod writing;
use writing::*;
#[path = "drafts/delivery.rs"]
mod delivery;
#[path = "drafts/flush.rs"]
mod flush;
#[path = "drafts/recovery.rs"]
mod recovery;
#[cfg(test)]
use delivery::pending_writes;
