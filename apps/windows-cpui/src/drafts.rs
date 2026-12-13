//! Device-local drafts and last conversation. The same I/O worker orders writes before shutdown.
use crate::{Conversation, application::Pending};
use arco_proto::ContentBlock;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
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
    format!("{:x}", Sha256::digest(data.as_bytes()))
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
}
impl std::ops::Deref for Attachments {
    type Target = HashMap<String, Vec<ContentBlock>>;
    fn deref(&self) -> &Self::Target {
        &self.values
    }
}
impl Attachments {
    pub fn insert(&mut self, key: String, value: Vec<ContentBlock>) {
        self.changed.insert(key.clone());
        self.values.insert(key, value);
    }
    pub fn remove(&mut self, key: &str) -> Option<Vec<ContentBlock>> {
        self.changed.insert(key.into());
        self.values.remove(key)
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Vec<ContentBlock>> {
        self.changed.insert(key.into());
        self.values.get_mut(key)
    }
    pub fn entry(
        &mut self,
        key: String,
    ) -> std::collections::hash_map::Entry<'_, String, Vec<ContentBlock>> {
        self.changed.insert(key.clone());
        self.values.entry(key)
    }
    pub fn take_for_view(&mut self, key: &str) -> Vec<ContentBlock> {
        self.values.remove(key).unwrap_or_default()
    }
    pub fn restore_view(&mut self, key: &str, value: Vec<ContentBlock>, changed: bool) {
        if changed {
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
    attempt: Option<Attempt>,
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
struct Worker {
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
    worker: Option<Worker>,
    last_thread: String,
    saved_generation: u64,
    dirty: BTreeSet<String>,
    touched: BTreeSet<String>,
    known: BTreeSet<String>,
    protected: BTreeMap<String, String>,
    read_started: bool,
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
    attempts: HashMap<String, Captured<Attempt>>,
    edits: HashMap<u64, Captured<QueuedEdit>>,
}
struct Deferred {
    key: String,
    revision: u64,
    command: crate::backend::Command,
}
fn filename(key: &str) -> String {
    format!("{:x}.json", Sha256::digest(key.as_bytes()))
}
#[derive(Default)]
struct Load {
    last_thread: String,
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
                attempt: draft.attempt.clone(),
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
fn record(root: &Path, name: &str) -> Result<File, String> {
    let path = root.join(name);
    let metadata = path.symlink_metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > MAX_RECORD_BYTES as u64 {
        return Err("A saved draft is not a regular file or exceeds the supported size.".into());
    }
    let mut file: File =
        serde_json::from_slice(&fs::read(path).map_err(|error| error.to_string())?)
            .map_err(|error| format!("Saved draft could not be read: {error}"))?;
    if !matches!(file.version, 1 | 2) || !filename(&file.key).eq_ignore_ascii_case(name) {
        return Err(
            "A saved draft has an unsupported version or a mismatched conversation key.".into(),
        );
    }
    read_images(root, &mut file.draft)?;
    Ok(file)
}
fn read_images(root: &Path, draft: &mut Saved) -> Result<(), String> {
    let dir = root.join(IMAGE_DIR);
    for block in &mut draft.attachments {
        let ContentBlock::Image { data, uri, .. } = block else {
            continue;
        };
        let blob = if let Some(inline) = data.as_ref() {
            Blob::new(inline.clone())
        } else if let Some(hash) = uri.as_deref().and_then(|uri| uri.strip_prefix(IMAGE_REF)) {
            let blob = read_blob(&dir, hash)?;
            *data = Some(blob.data.clone());
            *uri = None;
            blob
        } else {
            continue;
        };
        draft.images.push(blob);
    }
    if let Some(parts) = draft
        .attempt
        .as_mut()
        .and_then(|attempt| attempt.params["content"].as_array_mut())
    {
        for part in parts.iter_mut().filter(|part| part["type"] == "image") {
            if let Some(hash) = part["uri"]
                .as_str()
                .and_then(|uri| uri.strip_prefix(IMAGE_REF))
            {
                let blob = read_blob(&dir, hash)?;
                part.as_object_mut().unwrap().remove("uri");
                part["data"] = blob.data.clone().into();
                draft.transaction_images.push(blob);
            }
        }
    }
    for edit in &mut draft.queued_edits {
        for block in &mut edit.content {
            if let ContentBlock::Image { data, uri, .. } = block
                && let Some(hash) = uri.as_deref().and_then(|uri| uri.strip_prefix(IMAGE_REF))
            {
                let blob = read_blob(&dir, hash)?;
                *data = Some(blob.data.clone());
                *uri = None;
                draft.transaction_images.push(blob);
            }
        }
    }
    Ok(())
}
fn read_blob(dir: &Path, hash: &str) -> Result<Arc<Blob>, String> {
    directory(dir)?;
    let damaged = || "A saved draft image is missing or damaged.".to_string();
    if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(damaged());
    }
    let path = dir.join(format!("{hash}.b64"));
    let metadata = path.symlink_metadata().map_err(|_| damaged())?;
    if !metadata.is_file() || metadata.len() > MAX_RECORD_BYTES as u64 {
        return Err(damaged());
    }
    let data = String::from_utf8(fs::read(path).map_err(|_| damaged())?).map_err(|_| damaged())?;
    let blob = Blob::new(data);
    if blob.hash() != hash {
        return Err(damaged());
    }
    Ok(blob)
}
fn image_hashes(draft: &Saved) -> Vec<String> {
    draft
        .images
        .iter()
        .chain(&draft.transaction_images)
        .filter_map(|blob| blob.hash.get().cloned())
        .collect()
}
fn collect_images(root: &Path, journal: &Journal) {
    let dir = root.join(IMAGE_DIR);
    if !journal.blocked.is_empty() || directory(&dir).is_err() {
        return;
    }
    let live: BTreeSet<&str> = journal
        .images
        .values()
        .flatten()
        .map(String::as_str)
        .collect();
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if let Some(hash) = name.to_str().and_then(|name| name.strip_suffix(".b64"))
            && hash.len() == 64
            && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            && !live.contains(hash)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}
// This small marker is separate from the hashed draft records: clearing a
// draft must not clear the selection, and a bad marker cannot block sending.
const LAST_THREAD: &str = "last-thread";
fn read_last_thread(root: &Path) -> Option<String> {
    let path = root.join(LAST_THREAD);
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 16 * 1024 {
        return None;
    }
    let id = fs::read_to_string(path).ok()?;
    let (agent, native) = id.split_once(':')?;
    (!agent.is_empty() && !native.is_empty() && !id.chars().any(char::is_control)).then_some(id)
}

fn save_last_thread(root: &Path, id: &str) -> Result<(), String> {
    directory(root)?;
    let path = root.join(LAST_THREAD);
    if id.is_empty() {
        return match fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        };
    }
    fs::create_dir_all(root).map_err(|error| error.to_string())?;
    directory(root)?;
    write_atomic(root, &path, 0, |output| output.write_all(id.as_bytes()))
}

fn load(root: &Path) -> Result<Load, String> {
    directory(root)?;
    let mut loaded = Load::default();
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(loaded),
        Err(error) => return Err(error.to_string()),
    };
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == LAST_THREAD {
            loaded.last_thread = read_last_thread(root).unwrap_or_default();
            continue;
        }
        if name.len() != 69
            || !name.to_ascii_lowercase().ends_with(".json")
            || !name.as_bytes()[..64].iter().all(u8::is_ascii_hexdigit)
        {
            continue;
        }
        match record(root, &name) {
            Ok(file) => {
                loaded.drafts.insert(file.key, file.draft);
            }
            Err(error) => {
                loaded.blocked.insert(name.to_ascii_lowercase(), error);
            }
        }
    }
    Ok(loaded)
}
/// Writes one record and returns the stored images it references.
fn save(root: &Path, key: &str, draft: &Saved, serial: u64) -> Result<Vec<String>, String> {
    directory(root)?;
    fs::create_dir_all(root).map_err(|error| error.to_string())?;
    directory(root)?;
    let path = root.join(filename(key));
    let empty = draft.target.is_none()
        && draft.text.is_empty()
        && draft.attachments.is_empty()
        && draft.reviews.is_empty()
        && draft.replies.is_empty()
        && draft.attempt.is_none()
        && draft.queued_edits.is_empty();
    if empty {
        match fs::remove_file(path) {
            Ok(()) => return Ok(Vec::new()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.to_string()),
        }
    }
    let dir = root.join(IMAGE_DIR);
    let (attachments, mut hashes) = store_images(&dir, draft, serial)?;
    // Restored version-one intents may still carry inline images. Only copy their
    // transaction fields here, never the restored composer attachment bodies.
    let mut stored;
    let draft = if draft.attempt.is_some() || !draft.queued_edits.is_empty() {
        stored = Saved {
            target: draft.target.clone(),
            text: draft.text.clone(),
            mentioned: draft.mentioned.clone(),
            reviews: draft.reviews.clone(),
            replies: draft.replies.clone(),
            attempt: draft.attempt.clone(),
            queued_edits: draft.queued_edits.clone(),
            ..Default::default()
        };
        let mut images = draft.transaction_images.clone();
        if let Some(attempt) = &mut stored.attempt {
            compact_attempt(attempt, &mut images);
        }
        for edit in &mut stored.queued_edits {
            compact_edit(edit, &mut images);
        }
        for blob in images {
            write_blob(&dir, blob.hash(), &blob.data, serial)?;
            hashes.push(blob.hash().into());
        }
        &stored
    } else {
        draft
    };
    write_atomic(root, &path, serial, |output| {
        serde_json::to_writer(
            &mut Limited {
                inner: output,
                remaining: MAX_RECORD_BYTES,
            },
            &FileRef {
                version: 2,
                key,
                draft: DraftRef { draft, attachments },
            },
        )
        .map_err(std::io::Error::other)
    })?;
    Ok(hashes)
}
fn store_images(
    dir: &Path,
    draft: &Saved,
    serial: u64,
) -> Result<(Vec<ContentBlock>, Vec<String>), String> {
    let mut shared = draft.images.iter();
    let mut hashes = Vec::new();
    let mut blocks = Vec::with_capacity(draft.attachments.len());
    for block in &draft.attachments {
        let ContentBlock::Image {
            mime_type,
            data,
            uri,
        } = block
        else {
            blocks.push(block.clone());
            continue;
        };
        let (data, hash) = match (data, uri) {
            (Some(data), _) => (data.as_str(), digest(data)),
            (None, None) => {
                let blob = shared
                    .next()
                    .ok_or_else(|| "A draft image lost its data.".to_string())?;
                (blob.data.as_str(), blob.hash().to_owned())
            }
            (None, Some(_)) => {
                blocks.push(block.clone());
                continue;
            }
        };
        write_blob(dir, &hash, data, serial)?;
        blocks.push(ContentBlock::Image {
            mime_type: mime_type.clone(),
            data: None,
            uri: Some(format!("{IMAGE_REF}{hash}")),
        });
        hashes.push(hash);
    }
    Ok((blocks, hashes))
}
fn write_blob(dir: &Path, hash: &str, data: &str, serial: u64) -> Result<(), String> {
    if data.len() > MAX_RECORD_BYTES {
        return Err("A draft image exceeds the supported size.".into());
    }
    directory(dir)?;
    let path = dir.join(format!("{hash}.b64"));
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() && metadata.len() == data.len() as u64 => return Ok(()),
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err("A saved draft image is not a regular file.".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    directory(dir)?;
    write_atomic(dir, &path, serial, |output| {
        output.write_all(data.as_bytes())
    })
}
fn write_atomic(
    dir: &Path,
    path: &Path,
    serial: u64,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> Result<(), String> {
    let temp = dir.join(format!(
        ".draft-{}-{serial}-{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let mut created = false;
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options.open(&temp)?;
        created = true;
        write(&mut output)?;
        output.flush()?;
        output.sync_all()?;
        drop(output);
        replace(&temp, path)
    })()
    .map_err(|error: std::io::Error| error.to_string());
    if result.is_err() && created {
        let _ = fs::remove_file(temp);
    }
    result
}
#[cfg(windows)]
fn move_path(path: &Path) -> std::io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};

    if path.as_os_str().encode_wide().any(|unit| unit == 0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "A draft path contains a NUL",
        ));
    }
    let path = std::path::absolute(path)?;
    let wide: Vec<_> = path.as_os_str().encode_wide().collect();
    let prefix = match path.components().next() {
        Some(Component::Prefix(prefix)) => prefix.kind(),
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "A draft path has no absolute Windows prefix",
            ));
        }
    };
    let mut normalized = match prefix {
        Prefix::Verbatim(_)
        | Prefix::VerbatimDisk(_)
        | Prefix::VerbatimUNC(_, _)
        | Prefix::DeviceNS(_) => wide,
        Prefix::UNC(_, _) => {
            let mut result: Vec<_> = r"\\?\UNC\".encode_utf16().collect();
            result.extend_from_slice(&wide[2..]);
            result
        }
        Prefix::Disk(_) => {
            let mut result: Vec<_> = r"\\?\".encode_utf16().collect();
            result.extend_from_slice(&wide);
            result
        }
    };
    normalized.push(0);
    Ok(normalized)
}
#[cfg(windows)]
fn replace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    let from = move_path(from)?;
    let to = move_path(to)?;
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 1 | 8) } == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}
#[cfg(not(windows))]
fn replace(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::rename(from, to)
}
fn pending_writes(
    root: &Path,
    pending: &mut HashMap<String, Patch>,
    journal: &mut Journal,
) -> Vec<Reply> {
    let keys: Vec<_> = pending.keys().cloned().collect();
    let mut replies = Vec::with_capacity(keys.len());
    let mut recovered = Vec::new();
    let mut released = false;
    for key in keys {
        let mut patch = pending.remove(&key).unwrap();
        let name = filename(&key);
        let protected = if journal.blocked.contains_key(&name) {
            match root.join(&name).symlink_metadata() {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    journal.blocked.remove(&name);
                    recovered.push((key.clone(), None));
                    None
                }
                _ => match record(root, &name) {
                    Ok(file) => {
                        journal.blocked.remove(&name);
                        journal.observe(&key, &file.draft);
                        journal
                            .images
                            .insert(key.clone(), image_hashes(&file.draft));
                        recovered.push((key.clone(), Some(file.draft)));
                        None
                    }
                    Err(error) => {
                        journal.blocked.insert(name, error.clone());
                        Some(error)
                    }
                },
            }
        } else {
            None
        };
        let result = protected.map_or_else(
            || {
                journal.preserve(&key, &mut patch.draft)?;
                save(root, &key, &patch.draft, patch.revision)
            },
            Err,
        );
        match result {
            Ok(hashes) => {
                if let Some(old) = journal.images.insert(key.clone(), hashes)
                    && !released
                    && !old.is_empty()
                    && old != journal.images[&key]
                {
                    let kept: BTreeSet<_> = journal.images[&key].iter().collect();
                    released = old.iter().any(|hash| !kept.contains(hash));
                }
                replies.push(Reply::Written {
                    key,
                    revision: patch.revision,
                });
            }
            Err(error) => {
                replies.push(Reply::Failed {
                    key: key.clone(),
                    revision: patch.revision,
                    error,
                });
                pending.insert(key, patch);
            }
        }
    }
    if released {
        collect_images(root, journal);
    }
    if !recovered.is_empty() {
        replies.insert(0, Reply::Recovered(recovered));
    }
    replies
}
fn announce_load(root: &Path, journal: &mut Journal, replies: &mpsc::Sender<Reply>) -> bool {
    match load(root) {
        Ok(snapshot) => {
            journal.blocked = snapshot.blocked.clone();
            journal
                .claimed
                .retain(|key| !journal.blocked.contains_key(&filename(key)));
            journal.images.clear();
            for (key, draft) in &snapshot.drafts {
                journal.observe(key, draft);
                journal.images.insert(key.clone(), image_hashes(draft));
            }
            collect_images(root, journal);
            let _ = replies.send(Reply::Loaded(snapshot));
            true
        }
        Err(error) => {
            let _ = replies.send(Reply::LoadStatus(error));
            false
        }
    }
}
impl Worker {
    fn start(root: PathBuf, waker: cpui::Waker) -> Self {
        let (tx, commands) = mpsc::channel();
        let (replies, rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name("arco-drafts".into())
            .spawn(move || {
                let mut journal = Journal::default();
                let mut writable = announce_load(&root, &mut journal, &replies);
                waker.wake();
                let mut pending: HashMap<String, Patch> = HashMap::new();
                while let Ok(command) = commands.recv() {
                    let mut stop = false;
                    let mut reload = false;
                    // A Claim must not overtake a pre-restore Write carrying only newer text.
                    let mut barrier = None;
                    match command {
                        Command::Write(items) => pending.extend(items),
                        Command::RememberThread(id) => {
                            if let Err(error) = save_last_thread(&root, &id) {
                                eprintln!("Unable to remember the last conversation: {error}");
                            }
                            continue;
                        }
                        Command::Claim(keys) => journal.claim(keys),
                        Command::Retry => reload = true,
                        Command::Barrier(id) => barrier = Some(id),
                        Command::StopQuiet => stop = true,
                        Command::Stop => {
                            stop = true;
                            reload = true;
                        }
                    }
                    if reload || (!writable && !stop) {
                        writable = announce_load(&root, &mut journal, &replies);
                    }
                    if writable {
                        for reply in pending_writes(&root, &mut pending, &mut journal) {
                            let _ = replies.send(reply);
                        }
                    }
                    if let Some(id) = barrier {
                        let _ = replies.send(Reply::Barrier(id));
                    }
                    waker.wake();
                    if stop {
                        break;
                    }
                }
            })
            .expect("Could not start native draft writer thread");
        Self {
            tx,
            rx,
            join: Some(join),
            stopping: false,
        }
    }
}
impl Conversation {
    pub(crate) fn dispatch_draft_rpc(&mut self, id: u64, method: &'static str, params: Value) {
        if matches!(
            self.shutdown,
            crate::Shutdown::Backend(_)
                | crate::Shutdown::FinalDrafts(_)
                | crate::Shutdown::Failed(_)
        ) {
            self.reject_reply(
                id,
                "not_sent".into(),
                "The desktop is closing; the request was not sent.".into(),
            );
            return;
        }
        let owner = match self.product.pending.get(&id) {
            Some(Pending::Sent { thread, .. } | Pending::EditQueue { thread, .. }) => {
                Some(thread.clone())
            }
            _ => None,
        };
        let command = crate::backend::Command::Rpc(id, method, params);
        if owner
            .as_ref()
            .is_some_and(|key| self.drafts_send_blocked(key))
        {
            self.reject_reply(
                id,
                "not_sent".into(),
                "Restore the saved draft before sending or editing the queue.".into(),
            );
            return;
        }
        if let Some(key) = owner.filter(|_| self.product.draft_store.worker.is_some()) {
            self.mark_draft(&key);
            self.flush_drafts(true);
            let revision = self.product.draft_store.latest[&key];
            self.product.draft_store.deferred.insert(
                id,
                Deferred {
                    key,
                    revision,
                    command,
                },
            );
        } else {
            self.request(command);
        }
    }
    pub(crate) fn discard_draft_rpc(&mut self, id: u64) {
        self.product.draft_store.deferred.remove(&id);
    }
    pub(crate) fn has_deferred_draft_rpcs(&self) -> bool {
        !self.product.draft_store.deferred.is_empty()
    }
    pub(crate) fn settle_disconnected_delivery(&mut self) {
        let pending: Vec<_> = self
            .product
            .pending
            .iter()
            .filter(|(_, pending)| {
                matches!(pending, Pending::Sent { .. } | Pending::EditQueue { .. })
            })
            .map(|(id, _)| (*id, self.product.draft_store.deferred.contains_key(id)))
            .collect();
        for (id, deferred) in pending {
            self.reject_reply(
                id,
                if deferred {
                    "not_sent"
                } else {
                    "delivery_unknown"
                }
                .into(),
                if deferred {
                    "The connection closed before this message was sent."
                } else {
                    "The connection closed before its delivery receipt arrived; recovery was saved."
                }
                .into(),
            );
        }
    }
    pub(crate) fn mark_draft(&mut self, thread: &str) {
        let state = &mut self.product.draft_store;
        state.shutdown_barrier = None;
        state.dirty.insert(thread.into());
        state.touched.insert(thread.into());
        if state.loaded
            && !state.protected.contains_key(&filename(thread))
            && state.known.insert(thread.into())
            && let Some(worker) = &state.worker
        {
            let _ = worker.tx.send(Command::Claim(vec![thread.into()]));
        }
        state.due = Some(Instant::now() + Duration::from_millis(350));
    }
    pub(crate) fn poll_drafts(&mut self, waker: cpui::Waker) {
        if self.product.draft_store.worker.is_none()
            && let Some(core) = self.core.upgrade()
        {
            self.product.draft_store.load_error.clear();
            self.product.draft_store.shutdown_barrier = None;
            self.product.draft_store.stopped = false;
            self.product.draft_store.read_started = true;
            let worker = Worker::start(core.home.root().join("native-drafts-v1"), waker);
            let _ = worker.tx.send(Command::Claim(
                self.product.draft_store.known.iter().cloned().collect(),
            ));
            self.product.draft_store.worker = Some(worker);
        }
        let mut replies = Vec::new();
        let mut stopped = false;
        if let Some(worker) = &self.product.draft_store.worker {
            loop {
                match worker.rx.try_recv() {
                    Ok(reply) => replies.push(reply),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        stopped = true;
                        break;
                    }
                }
            }
        }
        for reply in replies {
            self.draft_reply(reply);
        }
        if stopped
            && !self.product.draft_store.stopped
            && !self
                .product
                .draft_store
                .worker
                .as_ref()
                .is_some_and(|worker| worker.stopping)
        {
            self.product.draft_store.stopped = true;
            self.draft_reply(Reply::LoadStatus("The draft writer stopped.".into()));
        }
        self.remember_thread(false);
        self.flush_drafts(false);
    }

    /// Save only a settled main selection. A failed open, a child inspector,
    /// or a reconnect should not replace the last conversation the user saw.
    pub(crate) fn remember_thread(&mut self, just_opened: bool) {
        let state = &mut self.product.draft_store;
        if state.saved_generation == self.generation
            || !state.loaded
            // The blank composer is not a conversation. Its own draft is
            // persisted separately and can still be opened from New thread.
            || (self.selected.is_empty() && self.product.new_thread_open)
            || (!self.selected.is_empty() && !just_opened && !self.snapshot_ready)
        {
            return;
        }
        let Some(worker) = &state.worker else { return };
        state.saved_generation = self.generation;
        if state.last_thread != self.selected {
            state.last_thread.clone_from(&self.selected);
            let _ = worker
                .tx
                .send(Command::RememberThread(self.selected.clone()));
        }
    }

    /// Run after startup messages and notification clicks. Opening or starting
    /// a conversation advances generation, so late reads never steal navigation.
    pub(crate) fn restore_last_thread(&mut self) {
        if self.generation != 0
            || !self.product.visible
            || !self.product.ready
            || !self.product.connected
            || self.shutting_down()
            || !self.selected.is_empty()
            || self.product.new_thread_open
            || self.product.settings_page.is_some()
        {
            return;
        }
        let id = &self.product.draft_store.last_thread;
        if id.is_empty() || self.restoring_thread {
            return;
        }
        let id = id.clone();
        if self
            .core
            .upgrade()
            .is_some_and(|core| core.may_be_managed(&id))
        {
            self.restoring_thread = true;
            self.rpc(
                "conversations.activeMember",
                serde_json::json!({"threadId":id}),
                Pending::RestoreLast(id),
            );
        } else {
            self.finish_restore(id);
        }
    }

    pub(crate) fn finish_restore(&mut self, id: String) {
        self.restoring_thread = false;
        if self.generation != 0
            || self.shutting_down()
            || self.product.new_thread_open
            || !self.selected.is_empty()
            || self.product.settings_page.is_some()
        {
            return;
        }
        if !self.product.connected || !self.product.visible {
            return;
        }
        self.open(id);
        self.restoring_thread = true;
    }

    pub(crate) fn awaiting_last_thread(&self) -> bool {
        self.generation == 0
            && self.selected.is_empty()
            && !self.product.new_thread_open
            && self.product.connected
            && !self.product.draft_store.last_thread.is_empty()
    }

    fn draft_reply(&mut self, reply: Reply) {
        match reply {
            Reply::Loaded(snapshot) => {
                let state = &mut self.product.draft_store;
                state.read_started = true;
                state.load_error.clear();
                if !state.loaded {
                    state.last_thread = snapshot.last_thread;
                }
                state.protected = snapshot.blocked;
                state
                    .known
                    .retain(|key| !state.protected.contains_key(&filename(key)));
                self.import_drafts(
                    snapshot
                        .drafts
                        .into_iter()
                        .map(|(key, draft)| (key, Some(draft)))
                        .collect(),
                );
                self.product.draft_store.loaded = true;
                // The catalogue request waits for drafts; send it now instead of on the next event.
                if self.product.catalog_again {
                    self.refresh();
                }
            }
            Reply::Recovered(drafts) => {
                for (key, _) in &drafts {
                    let state = &mut self.product.draft_store;
                    state.protected.remove(&filename(key));
                    state.known.remove(key);
                }
                self.import_drafts(drafts);
            }
            Reply::LoadStatus(error) => {
                self.product.draft_store.read_started = true;
                self.product.draft_store.load_error = error;
            }
            Reply::Barrier(id) => {
                if let Some((expected, ready)) = &mut self.product.draft_store.shutdown_barrier {
                    if *expected == id {
                        *ready = true;
                    }
                }
            }
            Reply::Failed {
                key,
                revision,
                error,
            } => {
                if self.product.draft_store.latest.get(&key) == Some(&revision) {
                    self.product
                        .draft_store
                        .failed
                        .insert(key, (revision, error));
                }
            }
            Reply::Written { key, revision } => {
                if self.product.draft_store.latest.get(&key) == Some(&revision) {
                    self.product.draft_store.latest.remove(&key);
                    self.product.draft_store.failed.remove(&key);
                }
                let ready: Vec<_> = self
                    .product
                    .draft_store
                    .deferred
                    .iter()
                    .filter(|(_, deferred)| deferred.key == key && deferred.revision <= revision)
                    .map(|(id, _)| *id)
                    .collect();
                for id in ready {
                    let deferred = self.product.draft_store.deferred.remove(&id).unwrap();
                    if !self.product.pending.contains_key(&id) {
                        continue;
                    }
                    if self.product.connected {
                        self.request(deferred.command);
                    } else {
                        self.reject_reply(
                            id,
                            "not_sent".into(),
                            "The connection closed before this message was sent.".into(),
                        );
                    }
                }
            }
        }
        self.draft_status();
    }
    fn import_drafts(&mut self, drafts: Vec<(String, Option<Saved>)>) {
        let mut active: HashMap<String, String> = self
            .product
            .recovery
            .iter()
            .filter_map(|(key, (_, params))| {
                Some((key.clone(), params["clientMessageId"].as_str()?.into()))
            })
            .collect();
        for pending in self.product.pending.values() {
            if let Pending::Sent { thread, params, .. } = pending
                && let Some(id) = params["clientMessageId"].as_str()
            {
                active.insert(thread.clone(), id.into());
            }
        }
        let mut claims = Vec::with_capacity(drafts.len());
        let mut restored_queue = false;
        for (key, draft) in drafts {
            if self.product.draft_store.known.contains(&key) {
                claims.push(key);
                continue;
            }
            let Some(draft) = draft else {
                self.product.draft_store.known.insert(key.clone());
                claims.push(key);
                continue;
            };
            if let Some(attempt) = &draft.attempt {
                let valid = match attempt.method.as_str() {
                    "threads.start" => key.is_empty(),
                    "threads.send" | "conversations.submit" => {
                        attempt.params["threadId"].as_str() == Some(key.as_str())
                    }
                    _ => false,
                } && attempt.params["clientMessageId"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty());
                let conflicting = active.get(&key).is_some_and(|id| {
                    Some(id.as_str()) != attempt.params["clientMessageId"].as_str()
                });
                if !valid || conflicting {
                    self.product.draft_store.protected.insert(filename(&key),
                        "A saved send receipt has an invalid owner or conflicts with another unconfirmed send. Resolve the current send, then retry draft recovery.".into());
                    continue;
                }
            }
            if !self.product.draft_store.touched.contains(&key) {
                self.product
                    .draft_store
                    .images
                    .insert(key.clone(), draft.images);
                if let Some(target) = draft.target {
                    self.product.routes.insert(
                        key.clone(),
                        crate::completions::Selection::new(target, 0, String::new()),
                    );
                }
                self.drafts.insert(key.clone(), draft.text);
                self.product
                    .attachments
                    .insert(key.clone(), draft.attachments);
                self.product.mentioned.insert(key.clone(), draft.mentioned);
                self.product.reviews.insert(key.clone(), draft.reviews);
                self.product.replies.insert(key.clone(), draft.replies);
            }
            if let Some(attempt) = draft.attempt {
                let method = match attempt.method.as_str() {
                    "threads.start" => "threads.start",
                    "threads.send" => "threads.send",
                    "conversations.submit" => "conversations.submit",
                    _ => unreachable!(),
                };
                let id = attempt.params["clientMessageId"].as_str().unwrap();
                self.product
                    .review_receipts
                    .insert(id.into(), (attempt.text, attempt.reviews, attempt.replies));
                self.product
                    .recovery
                    .entry(key.clone())
                    .or_insert((method, attempt.params));
            }
            self.product.draft_store.known.insert(key.clone());
            let mut seen = BTreeSet::new();
            for edit in draft.queued_edits {
                if seen.insert(edit.id) {
                    self.restore_draft(&key, edit.content);
                    restored_queue = true;
                }
            }
            claims.push(key);
        }
        if let Some(worker) = &self.product.draft_store.worker {
            let _ = worker.tx.send(Command::Claim(claims));
        }
        if restored_queue {
            self.status = crate::assets::t("composer.editQueuedUnknown").into();
        }
    }
    fn draft_status(&mut self) {
        let state = &mut self.product.draft_store;
        let mut errors = BTreeSet::new();
        if !state.load_error.is_empty() {
            errors.insert(state.load_error.as_str());
        }
        errors.extend(state.failed.values().map(|(_, error)| error.as_str()));
        errors.extend(state.protected.values().map(String::as_str));
        let message = if errors.is_empty() {
            String::new()
        } else {
            format!(
                "Could not save or restore drafts: {}",
                errors.into_iter().collect::<Vec<_>>().join("\n")
            )
        };
        if message != state.error || self.status == state.error {
            if !message.is_empty() {
                self.status = message.clone();
            } else if self.status == state.error {
                self.status.clear();
            }
        }
        state.error = message;
    }
    pub(crate) fn retry_drafts(&mut self) {
        self.product.draft_store.shutdown_barrier = None;
        if self.product.draft_store.stopped {
            self.product.draft_store.worker.take();
            self.product.draft_store.stopped = false;
            let pending: Vec<_> = self.product.draft_store.latest.keys().cloned().collect();
            self.product.draft_store.dirty.extend(pending);
            self.product.draft_store.due = Some(Instant::now());
        }
        if let Some(worker) = &self.product.draft_store.worker {
            let _ = worker.tx.send(Command::Retry);
        }
        if !self.product.draft_store.dirty.is_empty() {
            self.product.draft_store.due = Some(Instant::now());
            self.flush_drafts(false);
        }
    }
    pub(crate) fn drafts_loading(&self) -> bool {
        let state = &self.product.draft_store;
        state.worker.is_some() && !state.loaded && state.load_error.is_empty()
    }
    pub(crate) fn shutdown_drafts_saved(&self) -> bool {
        let state = &self.product.draft_store;
        !self.drafts_loading() && state.dirty.is_empty() && state.latest.is_empty()
    }
    pub(crate) fn finish_draft_shutdown(&mut self) -> bool {
        let state = &mut self.product.draft_store;
        let Some(worker) = &mut state.worker else {
            return true;
        };
        if !worker.stopping {
            if !state.shutdown_barrier.is_some_and(|(_, ready)| ready) {
                if state.shutdown_barrier.is_none() {
                    state.next += 1;
                    state.shutdown_barrier = Some((state.next, false));
                    let _ = worker.tx.send(Command::Barrier(state.next));
                }
                return false;
            }
            worker.stopping = true;
            let _ = worker.tx.send(Command::StopQuiet);
        }
        worker
            .join
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
    }
    pub(crate) fn drafts_send_blocked(&self, thread: &str) -> bool {
        let state = &self.product.draft_store;
        (!state.loaded
            && (state.read_started || state.worker.is_some() || self.core.upgrade().is_some()))
            || state.protected.contains_key(&filename(thread))
    }
    pub(crate) fn draft_error(&self) -> Option<&str> {
        let error = &self.product.draft_store.error;
        (!error.is_empty()).then_some(error)
    }
    pub(crate) fn flush_shutdown_drafts(&mut self) {
        if !self.product.draft_store.dirty.is_empty() {
            self.flush_drafts(true);
        }
    }
    pub(crate) fn flush_drafts(&mut self, force: bool) {
        let state = &self.product.draft_store;
        if state.worker.as_ref().is_none_or(|worker| worker.stopping)
            || (!force && state.due.is_none_or(|due| Instant::now() < due))
        {
            return;
        }
        if state.dirty.is_empty() {
            if force {
                let _ = state.worker.as_ref().unwrap().tx.send(Command::Retry);
            }
            return;
        }
        let keys = std::mem::take(&mut self.product.draft_store.dirty);
        let mut sends = HashMap::new();
        self.product
            .draft_store
            .edits
            .retain(|id, _| self.product.pending.contains_key(id));
        let mut queued_edits: HashMap<&str, Vec<(u64, Captured<QueuedEdit>)>> = HashMap::new();
        for (id, pending) in &self.product.pending {
            match pending {
                Pending::Sent { thread, .. } if keys.contains(thread) => {
                    sends.insert(thread.as_str(), pending);
                }
                Pending::EditQueue {
                    thread,
                    queue_id,
                    content,
                } if keys.contains(thread) => {
                    let capture = self
                        .product
                        .draft_store
                        .edits
                        .entry(*id)
                        .or_insert_with(|| {
                            let mut edit = QueuedEdit {
                                id: queue_id.clone(),
                                content: content.clone(),
                            };
                            let mut images = Vec::new();
                            compact_edit(&mut edit, &mut images);
                            Captured {
                                value: edit,
                                images,
                            }
                        });
                    queued_edits
                        .entry(thread.as_str())
                        .or_default()
                        .push((*id, capture.clone()));
                }
                _ => {}
            }
        }
        for edits in queued_edits.values_mut() {
            edits.sort_unstable_by_key(|(request, _)| *request);
        }
        let mut patches = Vec::with_capacity(keys.len());
        for key in keys {
            let attachments_changed = self.product.attachments.changed.remove(&key);
            let (attachments, images) = share_images(
                &mut self.product.draft_store.images,
                &key,
                self.product
                    .attachments
                    .get(&key)
                    .map_or(&[][..], Vec::as_slice),
                attachments_changed,
            );
            let mut transaction_images = Vec::new();
            let edits = queued_edits
                .remove(key.as_str())
                .unwrap_or_default()
                .into_iter()
                .map(|(_, capture)| {
                    transaction_images.extend(capture.images);
                    capture.value
                })
                .collect();
            let mut draft = Saved {
                target: self.product.routes.get(&key).map(|v| v.target.clone()),
                text: self.drafts.get(&key).cloned().unwrap_or_default(),
                attachments,
                images,
                mentioned: self
                    .product
                    .mentioned
                    .get(&key)
                    .cloned()
                    .unwrap_or_default(),
                reviews: self.product.reviews.get(&key).cloned().unwrap_or_default(),
                replies: self.product.replies.get(&key).cloned().unwrap_or_default(),
                attempt: None,
                queued_edits: edits,
                transaction_images,
            };
            let receipt =
                if let Some(Pending::Sent { params, .. }) = sends.get(key.as_str()).copied() {
                    params["clientMessageId"].as_str()
                } else {
                    self.product
                        .recovery
                        .get(&key)
                        .and_then(|(_, params)| params["clientMessageId"].as_str())
                };
            if let Some(cached) = self
                .product
                .draft_store
                .attempts
                .get(&key)
                .filter(|cached| {
                    receipt.is_some() && cached.value.params["clientMessageId"].as_str() == receipt
                })
            {
                draft.attempt = Some(cached.value.clone());
                draft
                    .transaction_images
                    .extend(cached.images.iter().cloned());
            } else {
                self.product.draft_store.attempts.remove(&key);
                if let Some(pending) = sends.get(key.as_str()).copied() {
                    if let Pending::Sent {
                        text,
                        attachments,
                        reviews,
                        replies,
                        method,
                        params,
                        ..
                    } = pending
                    {
                        let mut params = params.clone();
                        if let Some(content) = params["content"].as_array_mut() {
                            if *method != "conversations.submit" {
                                content.retain(|part| part["type"] != "text");
                            }
                        } else {
                            params["content"] =
                                serde_json::to_value(attachments).unwrap_or_default();
                        }
                        draft.attempt = Some(Attempt {
                            method: (*method).into(),
                            params,
                            text: text.clone(),
                            reviews: reviews.clone(),
                            replies: replies.clone(),
                        });
                    }
                } else if let Some((method, params)) = self.product.recovery.get(&key) {
                    let (text, reviews, replies) = params["clientMessageId"]
                        .as_str()
                        .and_then(|id| self.product.review_receipts.get(id))
                        .cloned()
                        .unwrap_or((
                            draft.text.clone(),
                            draft.reviews.clone(),
                            draft.replies.clone(),
                        ));
                    let mut params = params.clone();
                    if let Some(content) = params["content"].as_array_mut() {
                        if *method != "conversations.submit" {
                            content.retain(|part| part["type"] != "text");
                        }
                    }
                    draft.attempt = Some(Attempt {
                        method: (*method).into(),
                        params,
                        text,
                        reviews,
                        replies,
                    });
                }
                if let Some(attempt) = &mut draft.attempt {
                    let mut images = Vec::new();
                    compact_attempt(attempt, &mut images);
                    draft.transaction_images.extend(images.iter().cloned());
                    self.product.draft_store.attempts.insert(
                        key.clone(),
                        Captured {
                            value: attempt.clone(),
                            images,
                        },
                    );
                }
            }
            self.product.draft_store.next += 1;
            let revision = self.product.draft_store.next;
            self.product
                .draft_store
                .latest
                .insert(key.clone(), revision);
            patches.push((key, Patch { revision, draft }));
        }
        self.product.draft_store.due = None;
        let result = self
            .product
            .draft_store
            .worker
            .as_ref()
            .unwrap()
            .tx
            .send(Command::Write(patches));
        if let Err(mpsc::SendError(Command::Write(patches))) = result {
            for (key, patch) in patches {
                self.product.draft_store.dirty.insert(key.clone());
                self.product
                    .draft_store
                    .failed
                    .insert(key, (patch.revision, "The draft writer stopped.".into()));
            }
            self.draft_status();
        }
    }
    pub(crate) fn draft_timer(&self, ui: &mut cpui::Ui<'_>) {
        if self.product.draft_store.worker.is_none() {
            return;
        }
        if let Some(due) = self.product.draft_store.due {
            ui.request_repaint_after(due.saturating_duration_since(Instant::now()));
        }
    }
}
impl Drop for Conversation {
    fn drop(&mut self) {
        self.flush_drafts(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exit_send() -> Pending {
        Pending::Sent {
            thread: "owner".into(),
            text: "send intent".into(),
            attachments: Vec::new(),
            reviews: Vec::new(),
            replies: Vec::new(),
            method: "threads.send",
            params: serde_json::json!({"threadId":"owner","clientMessageId":"exit-receipt","content":[{"type":"text","text":"send intent"}]}),
            generation: 0,
        }
    }

    fn written_patch(commands: &mpsc::Receiver<Command>, revision: u64) -> Saved {
        for command in commands.try_iter() {
            if let Command::Write(writes) = command {
                for (_, patch) in writes {
                    if patch.revision == revision {
                        return patch.draft;
                    }
                }
            }
        }
        panic!("missing draft revision {revision}");
    }

    #[test]
    fn deferred_send_crosses_the_shared_quit_and_update_draft_gate_without_being_lost() {
        let mut app = Conversation::default();
        let (backend, mut outbound) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        app.drafts.insert("owner".into(), "send intent".into());
        app.product.pending_sends.insert("owner".into());
        let commands = recording_writer(&mut app);
        let params = serde_json::json!({"threadId":"owner","clientMessageId":"exit-receipt","content":[{"type":"text","text":"send intent"}]});
        app.rpc("threads.send", params.clone(), exit_send());
        let id = app.product.next;
        let revision = app.product.draft_store.latest["owner"];
        assert!(written_patch(&commands, revision).attempt.is_some());
        app.request_shutdown();
        assert!(app.native_has_work());
        assert!(!app.poll_shutdown());
        assert!(!app.product.draft_store.worker.as_ref().unwrap().stopping);
        app.draft_reply(Reply::Written {
            key: "owner".into(),
            revision,
        });
        assert!(
            matches!(outbound.try_recv(), Ok(crate::backend::Command::Rpc(sent, "threads.send", value)) if sent == id && value == params)
        );
        assert!(!app.has_deferred_draft_rpcs());
        assert!(app.pending_delivery());
        assert!(!app.poll_shutdown());
        app.receive_reply(id, serde_json::json!({}));
        assert!(!app.pending_delivery());
        assert!(!app.poll_shutdown());
        let cleared = app.product.draft_store.latest["owner"];
        assert!(written_patch(&commands, cleared).attempt.is_none());
        app.draft_reply(Reply::Written {
            key: "owner".into(),
            revision: cleared,
        });
        assert!(!app.poll_shutdown());
        assert!(matches!(app.shutdown, crate::Shutdown::FinalDrafts(_)));
        assert!(!app.poll_shutdown());
        let barrier = app.product.draft_store.shutdown_barrier.unwrap().0;
        app.draft_reply(Reply::Barrier(barrier));
        assert!(app.poll_shutdown());
        assert!(app.product.pending_sends.is_empty());
    }

    #[test]
    fn final_receipts_are_drained_and_saved_before_the_writer_can_stop() {
        let mut app = Conversation::default();
        app.product.connected = true;
        app.drafts.insert("owner".into(), "send intent".into());
        app.product.pending_sends.insert("owner".into());
        app.product.pending.insert(7, exit_send());
        let commands = recording_writer(&mut app);
        app.backend = Some(crate::backend::Backend::with_updates([
            crate::backend::Update::Reply(7, serde_json::json!({})),
        ]));
        app.shutdown = crate::Shutdown::Backend(crate::ExitAction::Quit);
        assert!(
            !app.poll_shutdown(),
            "the completed worker still has an unread receipt"
        );
        assert!(!app.product.draft_store.worker.as_ref().unwrap().stopping);
        app.pump_backend();
        assert!(!app.pending_delivery());
        assert!(app.product.draft_store.dirty.contains("owner"));
        assert!(!app.poll_shutdown());
        assert!(matches!(app.shutdown, crate::Shutdown::FinalDrafts(_)));
        let cleared = app.product.draft_store.latest["owner"];
        assert!(written_patch(&commands, cleared).attempt.is_none());
        assert!(!app.product.draft_store.worker.as_ref().unwrap().stopping);
        app.draft_reply(Reply::Written {
            key: "owner".into(),
            revision: cleared,
        });
        assert!(!app.poll_shutdown());
        let old_barrier = app.product.draft_store.shutdown_barrier.unwrap().0;
        app.mark_draft("owner");
        assert!(
            !app.poll_shutdown(),
            "a reply after an earlier barrier must be saved again"
        );
        assert!(!app.product.draft_store.worker.as_ref().unwrap().stopping);
        app.draft_reply(Reply::Barrier(old_barrier));
        let final_revision = app.product.draft_store.latest["owner"];
        written_patch(&commands, final_revision);
        app.draft_reply(Reply::Written {
            key: "owner".into(),
            revision: final_revision,
        });
        assert!(!app.poll_shutdown());
        let final_barrier = app.product.draft_store.shutdown_barrier.unwrap().0;
        assert_ne!(old_barrier, final_barrier);
        app.draft_reply(Reply::Barrier(final_barrier));
        assert!(app.poll_shutdown());
        assert!(app.product.draft_store.worker.as_ref().unwrap().stopping);
    }

    #[test]
    fn shutdown_waits_for_the_latest_draft_write_acknowledgement() {
        let mut app = Conversation::default();
        app.product.draft_store.latest.insert("owner".into(), 7);
        app.request_shutdown();
        assert!(!app.poll_shutdown());
        app.draft_reply(Reply::Written {
            key: "owner".into(),
            revision: 6,
        });
        assert!(!app.poll_shutdown());
        app.draft_reply(Reply::Written {
            key: "owner".into(),
            revision: 7,
        });
        assert!(!app.poll_shutdown());
        assert!(app.poll_shutdown());
    }
    fn loaded(drafts: HashMap<String, Saved>) -> Reply {
        Reply::Loaded(Load {
            drafts,
            ..Default::default()
        })
    }
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!(
                "arco-native-drafts-{}",
                uuid::Uuid::new_v4().simple()
            )))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            assert_eq!(self.0.parent(), Some(std::env::temp_dir().as_path()));
            assert!(
                self.0
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("arco-native-drafts-")
            );
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn startup(
        root: &Path,
    ) -> (
        Conversation,
        tokio::sync::mpsc::UnboundedReceiver<crate::backend::Command>,
    ) {
        let (backend, commands) = crate::backend::Backend::recording();
        let mut app = Conversation::default();
        app.backend = Some(backend);
        app.product.connected = true;
        app.product.ready = true;
        app.product.visible = true;
        let worker = Worker::start(root.to_owned(), cpui::Waker::new(|| {}));
        let reply = worker.rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(reply, Reply::Loaded(_)));
        app.product.draft_store.worker = Some(worker);
        app.draft_reply(reply);
        (app, commands)
    }

    fn opened(app: &mut Conversation, id: &str) {
        assert_eq!(app.selected, id);
        let (agent, native) = id.split_once(':').unwrap();
        let thread = serde_json::from_value(serde_json::json!({
            "id":id, "agentId":agent, "nativeId":native, "title":"Fixture",
            "updatedAt":1, "source":"cli", "status":"idle", "live":false,
            "resumable":false, "childCount":0, "archived":false
        }))
        .unwrap();
        let result = arco_proto::rpc::ThreadOpenResult {
            thread,
            items: vec![],
            has_more: false,
            seq: 1,
            options: vec![],
            commands: vec![],
            usage: Default::default(),
            queue: vec![],
        };
        app.update_model(crate::backend::Update::Opened(app.generation, result));
        app.finish_history_for_test();
        app.poll_drafts(cpui::Waker::new(|| {}));
    }

    #[test]
    fn restart_resolves_the_active_member_once_and_does_not_steal_navigation() {
        use crate::application::Pending;
        let mut app = Conversation::default();
        app.product.visible = true;
        app.product.connected = true;
        app.product.ready = true;
        app.restoring_thread = true;
        app.product
            .pending
            .insert(13, Pending::RestoreLast("codex:saved".into()));
        app.receive_reply(13, serde_json::json!("claude:active"));
        assert_eq!(app.selected, "claude:active");
        assert!(app.restoring_thread);
        app.open("codex:manual".into());
        app.product
            .pending
            .insert(14, Pending::RestoreLast("codex:saved".into()));
        app.receive_reply(14, serde_json::json!("claude:stale"));
        assert_eq!(app.selected, "codex:manual");
    }

    #[test]
    fn restart_keeps_the_latest_open_even_if_new_is_clicked_before_the_next_frame() {
        let home = Fixture::new();
        {
            let (mut app, _) = startup(&home.0);
            app.open("codex:resume".into());
            opened(&mut app, "codex:resume");
            app.new_thread(None);
            app.poll_drafts(cpui::Waker::new(|| {}));
        }
        let (mut app, _) = startup(&home.0);
        app.restore_last_thread();
        assert_eq!(app.selected, "codex:resume");
    }

    #[test]
    fn restart_opens_the_last_main_thread_once_even_outside_the_first_page() {
        use crate::backend::Command as Request;
        let home = Fixture::new();
        let id = "codex-0123456789abcdef:项目:session";
        {
            let (mut app, _requests) = startup(&home.0);
            app.restore_last_thread();
            assert!(app.selected.is_empty());
            app.open("claude:first".into());
            opened(&mut app, "claude:first");
            app.open(id.into());
            opened(&mut app, id);
            app.child.id = "codex:inspector".into();
            app.product.settings_page = Some("general".into());
            app.poll_drafts(cpui::Waker::new(|| {}));
        }
        assert_eq!(read_last_thread(&home.0).as_deref(), Some(id));
        assert!(load(&home.0).unwrap().drafts.is_empty());
        let (mut app, mut requests) = startup(&home.0);
        app.product.visible = false;
        app.restore_last_thread();
        app.product.visible = true;
        app.product.ready = false;
        app.restore_last_thread();
        assert!(app.selected.is_empty());
        app.product.ready = true;
        app.restore_last_thread();
        app.restore_last_thread();
        let mut opened_ids = Vec::new();
        while let Ok(command) = requests.try_recv() {
            match command {
                Request::Open(_, target) => opened_ids.push(target),
                Request::Subscriptions(_) => (),
                _ => panic!("restoring a selection should only subscribe and open"),
            }
        }
        assert_eq!(opened_ids, [id]);
        opened(&mut app, id);
        assert!(app.snapshot_ready);
        assert_eq!(app.product.thread.as_ref().unwrap().id, id);
        assert!(app.product.catalog_ids.contains_key(id));
        assert!(!app.restoring_thread);
        app.new_thread(None);
        app.poll_drafts(cpui::Waker::new(|| {}));
        drop(app);
        assert_eq!(read_last_thread(&home.0).as_deref(), Some(id));
    }

    #[test]
    fn restart_yields_to_explicit_navigation_and_ignores_stale_failures() {
        use crate::backend::Update;
        let home = Fixture::new();
        save_last_thread(&home.0, "claude:old").unwrap();
        let (mut app, _requests) = startup(&home.0);
        app.open("codex:notification".into());
        app.restore_last_thread();
        assert_eq!(app.selected, "codex:notification");
        drop(app);
        let (mut app, _requests) = startup(&home.0);
        app.restore_last_thread();
        let previous = app.generation;
        app.open("codex:user".into());
        app.update_model(Update::ThreadFailed(
            previous,
            "not_found".into(),
            "gone".into(),
        ));
        app.restore_last_thread();
        assert_eq!(app.selected, "codex:user");
        assert!(app.opening);
        assert!(app.status.is_empty());
    }

    #[test]
    fn restart_clears_a_deleted_selection_but_keeps_transient_failures() {
        use crate::backend::Update;
        let home = Fixture::new();
        let id = "antigravity:past";
        save_last_thread(&home.0, id).unwrap();
        {
            let (mut app, _requests) = startup(&home.0);
            app.restore_last_thread();
            app.update_model(Update::ThreadFailed(
                app.generation,
                "busy".into(),
                "Retry later".into(),
            ));
            app.poll_drafts(cpui::Waker::new(|| {}));
            assert_eq!(app.open_error.as_deref(), Some("Retry later"));
        }
        let (mut app, _requests) = startup(&home.0);
        app.restore_last_thread();
        assert_eq!(app.selected, id);
        app.update_model(Update::ThreadFailed(
            app.generation,
            "not_found".into(),
            "gone".into(),
        ));
        app.poll_drafts(cpui::Waker::new(|| {}));
        assert!(app.selected.is_empty() && !app.product.new_thread_open);
        assert!(app.status.is_empty() && app.open_error.is_none());
        drop(app);
        let (mut next, _requests) = startup(&home.0);
        next.restore_last_thread();
        assert!(next.selected.is_empty());
    }

    #[test]
    fn invalid_last_thread_does_not_block_real_drafts() {
        let home = Fixture::new();
        save(
            &home.0,
            "codex:valid",
            &Saved {
                text: "unsent".into(),
                ..Default::default()
            },
            1,
        )
        .unwrap();
        for bad in ["", "not-an-id", ":missing-agent", "a:", "bad:\nline"] {
            fs::write(home.0.join(LAST_THREAD), bad).unwrap();
            let state = load(&home.0).unwrap();
            assert!(state.last_thread.is_empty());
            assert_eq!(state.drafts["codex:valid"].text, "unsent");
            assert!(state.blocked.is_empty());
        }
    }

    #[cfg(windows)]
    #[test]
    fn long_windows_draft_paths_keep_atomic_overwrites_and_unicode() {
        use std::os::windows::ffi::OsStrExt;

        let fixture = Fixture::new();
        let root = fixture
            .0
            .join("long-draft-directory-".to_owned() + &"x".repeat(180));
        let key = "codex:长路径/owner";
        assert!(root.join(filename(key)).as_os_str().encode_wide().count() > 260);
        save(
            &root,
            key,
            &Saved {
                text: "before 中文".into(),
                ..Default::default()
            },
            1,
        )
        .unwrap();
        save(
            &root,
            key,
            &Saved {
                text: "after 中文 🦊".into(),
                attachments: vec![ContentBlock::Image {
                    mime_type: "image/png".into(),
                    data: Some("AA==".into()),
                    uri: None,
                }],
                ..Default::default()
            },
            2,
        )
        .unwrap();
        let loaded = load(&root).unwrap().drafts.remove(key).unwrap();
        assert_eq!(loaded.text, "after 中文 🦊");
        assert_eq!(loaded.attachments.len(), 1);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
        assert_eq!(fs::read_dir(root.join(IMAGE_DIR)).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn windows_move_paths_preserve_utf16_and_verbatim_and_normalize_relative_and_unc() {
        use std::ffi::OsString;
        use std::os::windows::ffi::{OsStrExt, OsStringExt};

        let terminated = |path: &Path| {
            path.as_os_str()
                .encode_wide()
                .chain([0])
                .collect::<Vec<_>>()
        };
        for path in [
            r"\\?\C:\arco\..\draft.json",
            r"\\?\UNC\server\share\draft.json",
            r"\\.\C:\draft.json",
        ] {
            assert_eq!(
                move_path(Path::new(path)).unwrap(),
                terminated(Path::new(path))
            );
        }
        assert_eq!(
            move_path(Path::new(r"\\server\share\folder\..\draft.json")).unwrap(),
            terminated(Path::new(r"\\?\UNC\server\share\draft.json"))
        );
        assert_eq!(
            move_path(Path::new(r".\relative\..\draft.json")).unwrap(),
            move_path(&std::env::current_dir().unwrap().join("draft.json")).unwrap()
        );
        let unusual =
            OsString::from_wide(&[b'C' as u16, b':' as u16, b'\\' as u16, 0xd800, b'x' as u16]);
        let mut expected = r"\\?\".encode_utf16().collect::<Vec<_>>();
        expected.extend(unusual.encode_wide());
        expected.push(0);
        assert_eq!(move_path(Path::new(&unusual)).unwrap(), expected);
        let nul = OsString::from_wide(&[b'C' as u16, b':' as u16, b'\\' as u16, 0]);
        assert_eq!(
            move_path(Path::new(&nul)).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
    }
    #[test]
    fn takeover_file_round_trip_keeps_destination_and_exact_body() {
        let fixture = Fixture::new();
        let key = "codex:source";
        let target = serde_json::json!({"agentId":"claude","optionId":"model","model":"opus","label":"Opus","account":"Work","version":"fixture"});
        let content = serde_json::json!([{"type":"text","text":"  \r\n中文 "},{"type":"file","path":"note.md","name":"note.md"},{"type":"text","text":"last "}]);
        let params = serde_json::json!({"threadId":key,"target":target,"content":content,"clientMessageId":"r1"});
        save(
            &fixture.0,
            key.into(),
            &Saved {
                target: Some(serde_json::from_value(target).unwrap()),
                text: "newer draft".into(),
                attempt: Some(Attempt {
                    method: "conversations.submit".to_owned(),
                    params: params.clone(),
                    text: "sent".into(),
                    reviews: vec![],
                    replies: vec![],
                }),
                ..Default::default()
            },
            1,
        )
        .unwrap();
        let data = load(&fixture.0).unwrap().drafts.remove(key).unwrap();
        let mut app = Conversation::default();
        app.import_drafts(vec![(key.into(), Some(data))]);
        assert_eq!(app.product.routes[key].target.model, "opus");
        assert!(app.product.routes[key].preview.is_none());
        assert_eq!(app.product.recovery[key].1, params);
        assert_eq!(app.drafts[key], "newer draft");
    }

    #[test]
    fn per_conversation_atomic_updates_preserve_other_drafts_and_unicode_attachments() {
        let fixture = Fixture::new();
        let key = "codex:中文:/unsafe\\name";
        save(
            &fixture.0,
            key.into(),
            &Saved {
                text: "before".into(),
                ..Default::default()
            },
            1,
        )
        .unwrap();
        save(
            &fixture.0,
            "other".into(),
            &Saved {
                text: "keep".into(),
                ..Default::default()
            },
            2,
        )
        .unwrap();
        save(
            &fixture.0,
            key.into(),
            &Saved {
                text: "after 中文".into(),
                attachments: vec![ContentBlock::Image {
                    mime_type: "image/png".into(),
                    data: Some("AA==".into()),
                    uri: None,
                }],
                ..Default::default()
            },
            3,
        )
        .unwrap();
        let loaded = load(&fixture.0).unwrap().drafts;
        assert_eq!(loaded[key].text, "after 中文");
        assert_eq!(loaded["other"].text, "keep");
        assert_eq!(loaded[key].attachments.len(), 1);
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 3);
        save(&fixture.0, key, &Saved::default(), 4).unwrap();
        let loaded = load(&fixture.0).unwrap().drafts;
        assert!(!loaded.contains_key(key));
        assert_eq!(loaded["other"].text, "keep");
    }
    #[test]
    fn a_future_or_mismatched_record_is_preserved_for_manual_recovery() {
        let fixture = Fixture::new();
        fs::create_dir_all(&fixture.0).unwrap();
        let path = fixture.0.join(filename("a"));
        let original = br#"{"version":100,"key":"a","draft":{"text":"keep"}}"#;
        fs::write(&path, original).unwrap();
        assert!(
            load(&fixture.0)
                .unwrap()
                .blocked
                .contains_key(&filename("a"))
        );
        assert_eq!(fs::read(&path).unwrap(), original);
        fs::write(&path, br#"{"version":1,"key":"b","draft":{"text":"keep"}}"#).unwrap();
        assert!(
            load(&fixture.0)
                .unwrap()
                .blocked
                .contains_key(&filename("a"))
        );
    }
    #[test]
    fn one_corrupt_record_does_not_block_valid_drafts_or_unrelated_writes() {
        let fixture = Fixture::new();
        fs::create_dir_all(&fixture.0).unwrap();
        let path = fixture.0.join(filename("broken"));
        let original = br#"{"version":100,"key":"broken","draft":{"text":"keep"}}"#;
        fs::write(&path, original).unwrap();
        save(
            &fixture.0,
            "good",
            &Saved {
                text: "loaded".into(),
                ..Default::default()
            },
            1,
        )
        .unwrap();
        let loaded = load(&fixture.0).unwrap();
        assert_eq!(loaded.drafts["good"].text, "loaded");
        let mut journal = Journal {
            blocked: loaded.blocked,
            ..Default::default()
        };
        let mut pending = HashMap::from([
            (
                "broken".into(),
                Patch {
                    revision: 2,
                    draft: Saved {
                        text: "must not replace future data".into(),
                        ..Default::default()
                    },
                },
            ),
            (
                "good".into(),
                Patch {
                    revision: 3,
                    draft: Saved {
                        text: "updated".into(),
                        ..Default::default()
                    },
                },
            ),
        ]);
        let replies = pending_writes(&fixture.0, &mut pending, &mut journal);
        assert!(replies.iter().any(
            |reply| matches!(reply, Reply::Failed { key, revision: 2, .. } if key == "broken")
        ));
        assert!(
            replies
                .iter()
                .any(|reply| matches!(reply, Reply::Written { key, revision: 3 } if key == "good"))
        );
        assert_eq!(pending.len(), 1);
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(load(&fixture.0).unwrap().drafts["good"].text, "updated");
    }
    #[test]
    fn failed_writes_keep_only_the_latest_revision_until_io_recovers() {
        let fixture = Fixture::new();
        fs::write(&fixture.0, "temporarily unavailable directory").unwrap();
        let mut pending = HashMap::from([(
            "chat".into(),
            Patch {
                revision: 1,
                draft: Saved {
                    text: "before".into(),
                    ..Default::default()
                },
            },
        )]);
        let mut journal = Journal::default();
        let replies = pending_writes(&fixture.0, &mut pending, &mut journal);
        assert!(matches!(&replies[0], Reply::Failed { revision: 1, .. }));
        assert_eq!(pending["chat"].draft.text, "before");
        pending.insert(
            "chat".into(),
            Patch {
                revision: 2,
                draft: Saved {
                    text: "latest 中文".into(),
                    ..Default::default()
                },
            },
        );
        fs::remove_file(&fixture.0).unwrap();
        let replies = pending_writes(&fixture.0, &mut pending, &mut journal);
        assert!(matches!(&replies[0], Reply::Written { revision: 2, .. }));
        assert!(pending.is_empty());
        assert_eq!(load(&fixture.0).unwrap().drafts["chat"].text, "latest 中文");
    }
    #[test]
    fn stale_write_receipts_cannot_clear_or_replace_a_later_error() {
        let mut app = Conversation::default();
        app.product.draft_store.latest.insert("chat".into(), 2);
        app.product
            .draft_store
            .failed
            .insert("chat".into(), (2, "latest failure".into()));
        app.draft_status();
        let previous = app.status.clone();
        app.draft_reply(Reply::Written {
            key: "chat".into(),
            revision: 1,
        });
        app.draft_reply(Reply::Failed {
            key: "chat".into(),
            revision: 1,
            error: "stale failure".into(),
        });
        assert_eq!(app.status, previous);
        app.draft_reply(Reply::Written {
            key: "chat".into(),
            revision: 2,
        });
        assert!(app.status.is_empty());
    }
    #[test]
    fn stopping_the_worker_retries_a_retained_failed_snapshot_once() {
        let fixture = Fixture::new();
        fs::create_dir_all(&fixture.0).unwrap();
        let root = fixture.0.join("records");
        let worker = Worker::start(root.clone(), cpui::Waker::new(|| {}));
        assert!(matches!(
            worker.rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            Reply::Loaded(_)
        ));
        fs::write(&root, "temporary write failure").unwrap();
        worker
            .tx
            .send(Command::Write(vec![(
                "chat".into(),
                Patch {
                    revision: 7,
                    draft: Saved {
                        text: "retained for exit".into(),
                        ..Default::default()
                    },
                },
            )]))
            .unwrap();
        loop {
            if let Reply::Failed { revision: 7, .. } =
                worker.rx.recv_timeout(Duration::from_secs(5)).unwrap()
            {
                break;
            }
        }
        fs::remove_file(&root).unwrap();
        drop(worker);
        assert_eq!(
            load(&root).unwrap().drafts["chat"].text,
            "retained for exit"
        );
    }
    #[test]
    fn initial_restore_replaces_rendered_defaults_and_keeps_actual_edits() {
        let mut app = Conversation::default();
        app.drafts.insert("untouched".into(), String::new());
        app.product.replies.insert("untouched".into(), Vec::new());
        app.drafts.insert("edited".into(), "new edit".into());
        app.mark_draft("edited");
        app.draft_reply(loaded(HashMap::from([
            (
                "untouched".into(),
                Saved {
                    text: "restored".into(),
                    replies: vec![crate::replies::Reply {
                        id: "reply".into(),
                        quote: "quote".into(),
                        text: "answer".into(),
                    }],
                    ..Default::default()
                },
            ),
            (
                "edited".into(),
                Saved {
                    text: "old saved".into(),
                    ..Default::default()
                },
            ),
        ])));
        assert_eq!(app.drafts["untouched"], "restored");
        assert_eq!(app.product.replies["untouched"][0].text, "answer");
        assert_eq!(app.drafts["edited"], "new edit");
    }
    #[test]
    fn fatal_reader_failure_releases_loading_and_exposes_an_explicit_retry() {
        let mut app = Conversation::default();
        let (tx, _commands) = mpsc::channel();
        let (replies, rx) = mpsc::channel();
        drop(replies);
        app.product.draft_store.worker = Some(Worker {
            tx,
            rx,
            join: None,
            stopping: false,
        });
        assert!(app.drafts_loading());
        assert!(app.drafts_send_blocked("any"));
        app.poll_drafts(cpui::Waker::new(|| {}));
        assert!(!app.drafts_loading());
        assert!(app.drafts_send_blocked("any"));
        assert!(app.draft_error().is_some());
        assert!(app.product.draft_store.stopped);
        app.retry_drafts();
        assert!(app.product.draft_store.worker.is_none());
        assert!(app.drafts_send_blocked("any"));
    }
    #[test]
    fn unverified_draft_restore_blocks_sending_but_preserves_new_edits() {
        let mut app = Conversation::default();
        app.product.connected = true;
        app.selected = "chat".into();
        app.product.thread = Some(
            serde_json::from_value(serde_json::json!({
                "id":"chat","nativeId":"chat","agentId":"codex","title":"chat",
                "source":"cli","status":"idle","updatedAt":0,"live":false,
                "resumable":true,"childCount":0,"archived":false
            }))
            .unwrap(),
        );
        app.drafts.insert("chat".into(), "new edit".into());
        app.product.draft_store.read_started = true;
        assert!(!app.composer_enabled());
        let request = app.product.next;
        app.send_draft();
        assert_eq!(app.product.next, request);
        assert_eq!(app.drafts["chat"], "new edit");
        app.product.draft_store.loaded = true;
        assert!(app.composer_enabled());
        app.product
            .draft_store
            .protected
            .insert(filename("chat"), "broken".into());
        assert!(!app.composer_enabled());
        app.send_draft();
        assert_eq!(app.product.next, request);
        assert_eq!(app.drafts["chat"], "new edit");
    }
    fn recording_writer(app: &mut Conversation) -> mpsc::Receiver<Command> {
        let (tx, commands) = mpsc::channel();
        let (_replies, rx) = mpsc::channel();
        app.product.draft_store.worker = Some(Worker {
            tx,
            rx,
            join: None,
            stopping: false,
        });
        app.product.draft_store.loaded = true;
        commands
    }
    #[test]
    fn destructive_rpc_waits_for_its_durable_intent_and_discards_late_acks() {
        let mut app = Conversation::default();
        let (backend, mut outbound) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        let commands = recording_writer(&mut app);
        app.rpc(
            "threads.editQueued",
            serde_json::json!({"threadId":"chat","queueId":"first"}),
            Pending::EditQueue {
                thread: "chat".into(),
                queue_id: "first".into(),
                content: vec![ContentBlock::Text {
                    text: "kept".into(),
                }],
            },
        );
        let id = app.product.next;
        let (revision, saved) = loop {
            if let Command::Write(mut writes) = commands.try_recv().unwrap() {
                let (_, patch) = writes.pop().unwrap();
                break (patch.revision, patch.draft);
            }
        };
        assert_eq!(
            saved.queued_edits[0].content,
            vec![ContentBlock::Text {
                text: "kept".into()
            }]
        );
        assert!(app.product.draft_store.deferred.contains_key(&id));
        assert!(outbound.try_recv().is_err());
        app.draft_reply(Reply::Written {
            key: "chat".into(),
            revision: revision - 1,
        });
        assert!(app.product.draft_store.deferred.contains_key(&id));
        assert!(outbound.try_recv().is_err());
        app.reject_reply(id, "not_sent".into(), "cancelled before dispatch".into());
        app.draft_reply(Reply::Written {
            key: "chat".into(),
            revision,
        });
        assert!(!app.product.draft_store.deferred.contains_key(&id));
        assert!(!app.product.pending.contains_key(&id));
        assert!(outbound.try_recv().is_err());
    }
    #[test]
    fn a_durable_send_keeps_its_receipt_and_file_hints_then_dispatches_once() {
        let mut app = Conversation::default();
        app.product.connected = true;
        let (backend, mut outbound) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        let commands = recording_writer(&mut app);
        let params = serde_json::json!({"threadId":"chat","clientMessageId":"stable-receipt","content":[{"type":"text","text":"review @spec.txt"},{"type":"file","path":"spec.txt","name":"spec.txt"}]});
        app.rpc(
            "threads.send",
            params.clone(),
            Pending::Sent {
                thread: "chat".into(),
                text: "review @spec.txt".into(),
                attachments: Vec::new(),
                reviews: Vec::new(),
                replies: Vec::new(),
                method: "threads.send",
                params: params.clone(),
                generation: 0,
            },
        );
        let id = app.product.next;
        let patch = loop {
            if let Command::Write(mut writes) = commands.try_recv().unwrap() {
                break writes.pop().unwrap().1;
            }
        };
        let saved = patch.draft.attempt.unwrap();
        assert_eq!(saved.params["clientMessageId"], "stable-receipt");
        assert_eq!(
            saved.params["content"],
            serde_json::json!([{"type":"file","path":"spec.txt","name":"spec.txt"}])
        );
        assert!(outbound.try_recv().is_err());
        app.draft_reply(Reply::Written {
            key: "chat".into(),
            revision: patch.revision,
        });
        assert!(
            matches!(outbound.try_recv(),Ok(crate::backend::Command::Rpc(request,"threads.send",value)) if request==id && value==params)
        );
        app.draft_reply(Reply::Written {
            key: "chat".into(),
            revision: patch.revision,
        });
        assert!(outbound.try_recv().is_err());
    }
    #[test]
    fn disconnect_during_durable_write_never_dispatches_the_queued_edit() {
        let mut app = Conversation::default();
        let (backend, mut outbound) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        let _commands = recording_writer(&mut app);
        app.rpc(
            "threads.editQueued",
            serde_json::json!({"threadId":"chat","queueId":"first"}),
            Pending::EditQueue {
                thread: "chat".into(),
                queue_id: "first".into(),
                content: Vec::new(),
            },
        );
        let id = app.product.next;
        let revision = app.product.draft_store.latest["chat"];
        app.product.connected = false;
        app.draft_reply(Reply::Written {
            key: "chat".into(),
            revision,
        });
        assert!(!app.product.pending.contains_key(&id));
        assert!(!app.product.draft_store.deferred.contains_key(&id));
        assert!(app.status.contains("before this message was sent"));
        assert!(outbound.try_recv().is_err());
    }
    #[test]
    fn a_definite_queue_rejection_clears_the_persisted_edit_marker() {
        for code in ["busy", "not_sent"] {
            let mut app = Conversation::default();
            app.product.connected = true;
            let commands = recording_writer(&mut app);
            app.rpc(
                "threads.editQueued",
                serde_json::json!({"threadId":"chat","queueId":"first"}),
                Pending::EditQueue {
                    thread: "chat".into(),
                    queue_id: "first".into(),
                    content: vec![ContentBlock::Text {
                        text: "queued only".into(),
                    }],
                },
            );
            let id = app.product.next;
            let revision = loop {
                if let Command::Write(mut writes) = commands.try_recv().unwrap() {
                    let (_, patch) = writes.pop().unwrap();
                    assert_eq!(patch.draft.queued_edits.len(), 1);
                    break patch.revision;
                }
            };
            app.draft_reply(Reply::Written {
                key: "chat".into(),
                revision,
            });
            assert!(app.product.draft_store.dirty.is_empty());
            app.reject_reply(id, code.into(), "not removed".into());
            assert!(app.product.draft_store.dirty.contains("chat"));
            app.flush_drafts(true);
            loop {
                if let Command::Write(mut writes) = commands.try_recv().unwrap() {
                    let (_, patch) = writes.pop().unwrap();
                    assert!(patch.draft.queued_edits.is_empty());
                    assert!(patch.draft.text.is_empty());
                    break;
                }
            }
        }
    }
    fn snapshot(app: &mut Conversation, commands: &mpsc::Receiver<Command>, thread: &str) -> Saved {
        app.mark_draft(thread);
        app.flush_drafts(true);
        let patches = loop {
            match commands.recv_timeout(Duration::from_secs(5)).unwrap() {
                Command::Write(patches) => break patches,
                Command::Claim(_) => {}
                _ => panic!("draft write expected"),
            }
        };
        patches
            .into_iter()
            .find(|(key, _)| key == thread)
            .unwrap()
            .1
            .draft
    }
    #[test]
    fn queued_edit_markers_are_optional_and_keep_an_otherwise_empty_record() {
        let old: Saved = serde_json::from_value(serde_json::json!({"text":"old"})).unwrap();
        assert!(old.queued_edits.is_empty());
        assert!(
            serde_json::to_value(&old)
                .unwrap()
                .get("queuedEdits")
                .is_none()
        );
        let fixture = Fixture::new();
        let content = vec![ContentBlock::Text {
            text: "taken from queue".into(),
        }];
        save(
            &fixture.0,
            "owner",
            &Saved {
                queued_edits: vec![QueuedEdit {
                    id: "queue".into(),
                    content: content.clone(),
                }],
                ..Default::default()
            },
            1,
        )
        .unwrap();
        assert_eq!(
            load(&fixture.0).unwrap().drafts["owner"].queued_edits[0].content,
            content
        );
    }
    #[test]
    fn queued_edit_snapshots_restore_to_their_owner_without_resending_and_then_clear() {
        let mut app = Conversation::default();
        app.selected = "other".into();
        app.drafts.insert("owner".into(), "existing".into());
        app.drafts.insert("other".into(), "untouched".into());
        for (request, thread, id, text) in [
            (5, "owner", "second", "queued second"),
            (4, "other", "foreign", "foreign queued"),
            (3, "owner", "first", "queued first"),
        ] {
            let mut content = vec![ContentBlock::Text { text: text.into() }];
            if id == "second" {
                content.push(ContentBlock::Image {
                    mime_type: "image/png".into(),
                    data: Some("AA==".into()),
                    uri: None,
                });
            }
            app.product.pending.insert(
                request,
                Pending::EditQueue {
                    thread: thread.into(),
                    queue_id: id.into(),
                    content,
                },
            );
        }
        let commands = recording_writer(&mut app);
        let saved = snapshot(&mut app, &commands, "owner");
        assert_eq!(
            saved
                .queued_edits
                .iter()
                .map(|edit| edit.id.as_str())
                .collect::<Vec<_>>(),
            ["first", "second"]
        );
        let fixture = Fixture::new();
        save(&fixture.0, "owner", &saved, 1).unwrap();
        let saved = record(&fixture.0, &filename("owner")).unwrap().draft;
        let mut restored = Conversation::default();
        restored.selected = "other".into();
        restored.drafts.insert("other".into(), "untouched".into());
        let (backend, mut requests) = crate::backend::Backend::recording();
        restored.backend = Some(backend);
        restored.draft_reply(loaded(HashMap::from([("owner".into(), saved)])));
        assert_eq!(
            restored.drafts["owner"],
            "existing\nqueued first\nqueued second"
        );
        assert_eq!(restored.drafts["other"], "untouched");
        assert!(
            matches!(&restored.product.attachments["owner"][0], ContentBlock::Image { data: Some(data), .. } if data == "AA==")
        );
        assert_eq!(
            restored.status,
            crate::assets::t("composer.editQueuedUnknown")
        );
        assert!(restored.product.pending.is_empty() && restored.product.pending_sends.is_empty());
        assert!(requests.try_recv().is_err());
        let restored_commands = recording_writer(&mut restored);
        let next = snapshot(&mut restored, &restored_commands, "owner");
        assert!(next.queued_edits.is_empty());
        assert_eq!(next.text, "existing\nqueued first\nqueued second");
        app.receive_reply(3, serde_json::json!({}));
        app.reject_reply(
            5,
            "delivery_unknown".into(),
            "fixture connection lost".into(),
        );
        let settled = snapshot(&mut app, &commands, "owner");
        assert!(settled.queued_edits.is_empty());
        assert_eq!(settled.text, "existing\nqueued first\nqueued second");
    }
    #[test]
    fn a_queued_edit_is_retained_even_if_a_newer_draft_was_edited_during_loading() {
        let mut app = Conversation::default();
        app.drafts.insert("owner".into(), "new edit".into());
        app.mark_draft("owner");
        app.draft_reply(loaded(HashMap::from([(
            "owner".into(),
            Saved {
                text: "old saved draft".into(),
                queued_edits: vec![QueuedEdit {
                    id: "queue".into(),
                    content: vec![ContentBlock::Text {
                        text: "uncertain edit".into(),
                    }],
                }],
                ..Default::default()
            },
        )])));
        assert_eq!(app.drafts["owner"], "new edit\nuncertain edit");
        assert_eq!(app.status, crate::assets::t("composer.editQueuedUnknown"));
    }
    fn attempt(thread: &str, receipt: &str) -> Attempt {
        Attempt {
            method: if thread.is_empty() {
                "threads.start"
            } else {
                "threads.send"
            }
            .into(),
            params: serde_json::json!({"threadId":thread,"clientMessageId":receipt,"content":[]}),
            text: "earlier send".into(),
            reviews: Vec::new(),
            replies: vec![crate::replies::Reply {
                id: "quoted".into(),
                quote: "source".into(),
                text: "reply".into(),
            }],
        }
    }
    #[test]
    fn a_touched_draft_keeps_new_text_and_restores_its_earlier_send_receipt() {
        let mut app = Conversation::default();
        let (backend, mut requests) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.drafts.insert("owner".into(), "newer text".into());
        app.mark_draft("owner");
        app.draft_reply(loaded(HashMap::from([(
            "owner".into(),
            Saved {
                text: "older text".into(),
                attempt: Some(attempt("owner", "old-receipt")),
                ..Default::default()
            },
        )])));
        assert_eq!(app.drafts["owner"], "newer text");
        assert_eq!(
            app.product.recovery["owner"].1["clientMessageId"],
            "old-receipt"
        );
        assert_eq!(app.product.review_receipts["old-receipt"].0, "earlier send");
        assert_eq!(
            app.product.review_receipts["old-receipt"].2[0].text,
            "reply"
        );
        assert!(app.product.pending.is_empty());
        assert!(requests.try_recv().is_err());
    }
    #[test]
    fn fatal_and_per_record_restore_errors_block_only_unknown_send_ownership() {
        let mut app = Conversation::default();
        app.draft_reply(Reply::LoadStatus("draft directory unavailable".into()));
        assert!(app.drafts_send_blocked("good") && app.drafts_send_blocked("broken"));
        assert!(!app.drafts_loading());
        app.draft_reply(Reply::Loaded(Load {
            drafts: HashMap::from([(
                "good".into(),
                Saved {
                    text: "healthy".into(),
                    ..Default::default()
                },
            )]),
            blocked: BTreeMap::from([(filename("broken"), "unsupported record".into())]),
            ..Default::default()
        }));
        assert!(!app.drafts_send_blocked("good"));
        assert!(app.drafts_send_blocked("broken"));
        assert!(!app.drafts_send_blocked("new"));
        app.product.draft_store.latest.insert("good".into(), 4);
        app.draft_reply(Reply::Failed {
            key: "good".into(),
            revision: 4,
            error: "disk full".into(),
        });
        assert!(!app.drafts_send_blocked("good"));
        app.drafts
            .insert("broken".into(), "edited during recovery".into());
        app.mark_draft("broken");
        app.draft_reply(loaded(HashMap::from([(
            "broken".into(),
            Saved {
                text: "old draft".into(),
                attempt: Some(attempt("broken", "recovered")),
                ..Default::default()
            },
        )])));
        assert!(!app.drafts_send_blocked("broken"));
        assert_eq!(app.drafts["broken"], "edited during recovery");
        assert_eq!(
            app.product.recovery["broken"].1["clientMessageId"],
            "recovered"
        );
    }
    #[test]
    fn retrying_healthy_records_does_not_revive_already_settled_transactions() {
        let mut app = Conversation::default();
        let saved = Saved {
            attempt: Some(attempt("owner", "settled")),
            queued_edits: vec![QueuedEdit {
                id: "queue".into(),
                content: vec![ContentBlock::Text {
                    text: "queued draft".into(),
                }],
            }],
            ..Default::default()
        };
        app.draft_reply(loaded(HashMap::from([("owner".into(), saved.clone())])));
        assert_eq!(app.drafts["owner"], "queued draft");
        app.product.recovery.remove("owner");
        app.product.review_receipts.remove("settled");
        app.drafts.insert("owner".into(), "current draft".into());
        app.mark_draft("owner");
        app.draft_reply(loaded(HashMap::from([("owner".into(), saved)])));
        assert_eq!(app.drafts["owner"], "current draft");
        assert!(!app.product.recovery.contains_key("owner"));
        assert!(!app.product.review_receipts.contains_key("settled"));
    }
    #[test]
    fn conflicting_receipts_preserve_both_owners_until_an_explicit_retry() {
        let mut app = Conversation::default();
        app.product.recovery.insert(
            "owner".into(),
            ("threads.send", attempt("owner", "current").params),
        );
        app.drafts.insert("owner".into(), "current text".into());
        app.mark_draft("owner");
        let old = Saved {
            attempt: Some(attempt("owner", "earlier")),
            ..Default::default()
        };
        app.draft_reply(loaded(HashMap::from([("owner".into(), old.clone())])));
        assert!(app.drafts_send_blocked("owner"));
        assert!(!app.drafts_send_blocked("healthy"));
        assert_eq!(
            app.product.recovery["owner"].1["clientMessageId"],
            "current"
        );
        app.product.recovery.remove("owner");
        app.draft_reply(loaded(HashMap::from([("owner".into(), old)])));
        assert!(!app.drafts_send_blocked("owner"));
        assert_eq!(
            app.product.recovery["owner"].1["clientMessageId"],
            "earlier"
        );
        assert_eq!(app.drafts["owner"], "current text");
    }
    #[test]
    fn repaired_records_keep_transactions_until_the_ui_has_imported_them() {
        let fixture = Fixture::new();
        let mut journal = Journal {
            blocked: BTreeMap::from([(filename("owner"), "unreadable".into())]),
            ..Default::default()
        };
        let previous = Saved {
            attempt: Some(attempt("owner", "earlier")),
            queued_edits: vec![QueuedEdit {
                id: "queue".into(),
                content: vec![ContentBlock::Text {
                    text: "queue content".into(),
                }],
            }],
            ..Default::default()
        };
        save(&fixture.0, "owner", &previous, 1).unwrap();
        let mut pending = HashMap::from([(
            "owner".into(),
            Patch {
                revision: 2,
                draft: Saved {
                    text: "newer text".into(),
                    ..Default::default()
                },
            },
        )]);
        let replies = pending_writes(&fixture.0, &mut pending, &mut journal);
        assert!(
            matches!(&replies[0],Reply::Recovered(records) if records.len()==1 && records[0].0=="owner")
        );
        let saved = load(&fixture.0).unwrap().drafts.remove("owner").unwrap();
        assert_eq!(saved.text, "newer text");
        assert_eq!(saved.attempt.unwrap().params["clientMessageId"], "earlier");
        assert_eq!(saved.queued_edits[0].id, "queue");
        journal.claim(vec!["owner".into()]);
        pending.insert(
            "owner".into(),
            Patch {
                revision: 3,
                draft: Saved {
                    text: "settled text".into(),
                    ..Default::default()
                },
            },
        );
        pending_writes(&fixture.0, &mut pending, &mut journal);
        let settled = load(&fixture.0).unwrap().drafts.remove("owner").unwrap();
        assert_eq!(settled.text, "settled text");
        assert!(settled.attempt.is_none() && settled.queued_edits.is_empty());
    }
    #[test]
    fn a_restart_claim_cannot_acknowledge_an_unreadable_record() {
        let mut journal = Journal::default();
        let old = Saved {
            attempt: Some(attempt("owner", "earlier")),
            ..Default::default()
        };
        journal.observe("owner", &old);
        journal.claim(vec!["owner".into()]);
        journal.observe("owner", &old);
        let mut current = Saved {
            text: "newer text".into(),
            ..Default::default()
        };
        journal.preserve("owner", &mut current).unwrap();
        assert!(current.attempt.is_none());
        journal
            .blocked
            .insert(filename("owner"), "unreadable after restart".into());
        journal.claim(vec!["owner".into()]);
        assert!(!journal.claimed.contains("owner"));
        journal.blocked.clear();
        journal.observe("owner", &old);
        journal.preserve("owner", &mut current).unwrap();
        assert_eq!(
            current.attempt.unwrap().params["clientMessageId"],
            "earlier"
        );
        assert_eq!(current.text, "newer text");
    }
    #[test]
    fn exiting_after_a_fatal_retry_preserves_unconsumed_transactions_and_new_text() {
        let fixture = Fixture::new();
        fs::create_dir_all(&fixture.0).unwrap();
        let root = fixture.0.join("records");
        fs::write(&root, "temporarily unavailable").unwrap();
        let worker = Worker::start(root.clone(), cpui::Waker::new(|| {}));
        assert!(matches!(
            worker.rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            Reply::LoadStatus(_)
        ));
        worker
            .tx
            .send(Command::Write(vec![(
                "owner".into(),
                Patch {
                    revision: 1,
                    draft: Saved {
                        text: "latest edit".into(),
                        ..Default::default()
                    },
                },
            )]))
            .unwrap();
        assert!(matches!(
            worker.rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            Reply::LoadStatus(_)
        ));
        fs::remove_file(&root).unwrap();
        save(
            &root,
            "owner",
            &Saved {
                attempt: Some(attempt("owner", "old-receipt")),
                ..Default::default()
            },
            2,
        )
        .unwrap();
        drop(worker);
        let saved = load(&root).unwrap().drafts.remove("owner").unwrap();
        assert_eq!(saved.text, "latest edit");
        assert_eq!(
            saved.attempt.unwrap().params["clientMessageId"],
            "old-receipt"
        );
    }
    fn png(data: &str) -> ContentBlock {
        ContentBlock::Image {
            mime_type: "image/png".into(),
            data: Some(data.into()),
            uri: None,
        }
    }
    #[test]
    fn text_edits_share_the_draft_image_instead_of_copying_it() {
        let mut app = Conversation::default();
        let commands = recording_writer(&mut app);
        app.product
            .attachments
            .insert("chat".into(), vec![png("AA=="), png("AQ==")]);
        app.drafts.insert("chat".into(), "a".into());
        let first = snapshot(&mut app, &commands, "chat");
        assert!(first.attachments.iter().all(|block| matches!(
            block,
            ContentBlock::Image {
                data: None,
                uri: None,
                ..
            }
        )));
        assert_eq!(first.images.len(), 2);
        app.drafts.insert("chat".into(), "ab".into());
        let second = snapshot(&mut app, &commands, "chat");
        assert!(Arc::ptr_eq(&first.images[0], &second.images[0]));
        assert!(Arc::ptr_eq(&first.images[1], &second.images[1]));
        app.product
            .attachments
            .insert("chat".into(), vec![png("AQ=="), png("Ag==")]);
        let third = snapshot(&mut app, &commands, "chat");
        assert!(Arc::ptr_eq(&first.images[1], &third.images[0]));
        assert_eq!(third.images[1].data, "Ag==");
        app.product.attachments.remove("chat");
        let empty = snapshot(&mut app, &commands, "chat");
        assert!(empty.images.is_empty() && empty.attachments.is_empty());
        assert!(!app.product.draft_store.images.contains_key("chat"));
    }
    #[test]
    fn receipt_and_queued_edit_images_survive_text_updates_and_restore_without_inline_bytes() {
        let fixture = Fixture::new();
        let mut app = Conversation::default();
        let commands = recording_writer(&mut app);
        let mut params = attempt("chat", "client1").params;
        let image = "AA==".repeat(65_536);
        params["content"] = serde_json::json!([png(&image)]);
        app.product
            .recovery
            .insert("chat".into(), ("threads.send", params));
        app.product.pending.insert(
            19,
            Pending::EditQueue {
                thread: "chat".into(),
                queue_id: "q".into(),
                content: vec![png(&image)],
            },
        );
        let first = snapshot(&mut app, &commands, "chat");
        save(&fixture.0, "chat", &first, 1).unwrap();
        app.drafts.insert("chat".into(), "text only".into());
        let second = snapshot(&mut app, &commands, "chat");
        assert_eq!(second.transaction_images.len(), 2);
        for (a, b) in first
            .transaction_images
            .iter()
            .zip(&second.transaction_images)
        {
            assert!(Arc::ptr_eq(a, b));
        }
        save(&fixture.0, "chat", &second, 2).unwrap();
        assert!(fixture.0.join(filename("chat")).metadata().unwrap().len() < 4096);
        assert_eq!(
            std::fs::read_dir(fixture.0.join(IMAGE_DIR))
                .unwrap()
                .count(),
            1
        );
        let restored = record(&fixture.0, &filename("chat")).unwrap().draft;
        assert_eq!(restored.queued_edits[0].content[0], png(&image));
        assert_eq!(
            restored.attempt.unwrap().params["content"][0]["data"],
            image
        );
    }
    #[test]
    fn draft_images_are_written_once_restored_and_released_with_their_last_draft() {
        let fixture = Fixture::new();
        let blob = Blob::new("AA==".into());
        let draft = |text: &str, images: Vec<Arc<Blob>>| Saved {
            text: text.into(),
            attachments: images
                .iter()
                .map(|_| ContentBlock::Image {
                    mime_type: "image/png".into(),
                    data: None,
                    uri: None,
                })
                .collect(),
            images,
            ..Default::default()
        };
        let mut journal = Journal::default();
        let mut write = |revision, saved| {
            let mut pending = HashMap::from([(
                "chat".to_string(),
                Patch {
                    revision,
                    draft: saved,
                },
            )]);
            let replies = pending_writes(&fixture.0, &mut pending, &mut journal);
            assert!(matches!(&replies[..], [Reply::Written { .. }]));
        };
        write(1, draft("one", vec![blob.clone()]));
        let path = fixture
            .0
            .join(IMAGE_DIR)
            .join(format!("{}.b64", blob.hash()));
        let record = fs::read_to_string(fixture.0.join(filename("chat"))).unwrap();
        assert!(record.contains(blob.hash()) && !record.contains("AA=="));
        let written = fs::metadata(&path).unwrap().modified().unwrap();
        write(2, draft("two", vec![blob.clone()]));
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), written);
        let restored = load(&fixture.0).unwrap().drafts.remove("chat").unwrap();
        assert_eq!(restored.text, "two");
        assert!(matches!(
            &restored.attachments[..],
            [ContentBlock::Image { data: Some(data), uri: None, .. }] if data == "AA=="
        ));
        assert_eq!(restored.images[0].hash(), blob.hash());
        fs::write(&path, "AQ==").unwrap();
        assert!(
            load(&fixture.0)
                .unwrap()
                .blocked
                .contains_key(&filename("chat"))
        );
        fs::write(&path, "AA==").unwrap();
        write(3, draft("three", Vec::new()));
        assert!(!path.exists());
        assert_eq!(load(&fixture.0).unwrap().drafts["chat"].text, "three");
    }
    #[test]
    fn version_one_records_with_inline_images_still_restore() {
        let fixture = Fixture::new();
        fs::create_dir_all(&fixture.0).unwrap();
        fs::write(
            fixture.0.join(filename("chat")),
            serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "key": "chat",
                "draft": {"text": "old", "attachments": [{"type":"image","mimeType":"image/png","data":"AA==","uri":null}]}
            }))
            .unwrap(),
        )
        .unwrap();
        let restored = load(&fixture.0).unwrap().drafts.remove("chat").unwrap();
        assert!(matches!(
            &restored.attachments[..],
            [ContentBlock::Image { data: Some(data), .. }] if data == "AA=="
        ));
        assert_eq!(restored.images[0].data, "AA==");
        let original = restored.images[0].clone();
        let mut app = Conversation::default();
        app.draft_reply(loaded(HashMap::from([("chat".into(), restored)])));
        let commands = recording_writer(&mut app);
        let saved = snapshot(&mut app, &commands, "chat");
        assert!(Arc::ptr_eq(&saved.images[0], &original));
    }
}
