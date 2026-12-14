use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use arc_swap::ArcSwap;
use arco_agent_api::{AgentError, Result};
use arco_proto::{
    RateLimit, RawEntry,
    rpc::{
        AgentOptionsResult, ErrorCode, NotificationMode, RemoteDevice, RemoteSetParams, ReviewNote,
        Settings,
    },
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use subtle::ConstantTimeEq;

use crate::{internal, now};

pub struct Home {
    root: PathBuf,
    user_home: PathBuf,
    settings: Mutex<Settings>,
    state: ArcSwap<State>,
    state_writer: Mutex<()>,
    log_lock: Mutex<()>,
    review_lock: Mutex<()>,
    /// Sessions of the in-process desktop connection. They end with the process, so they are
    /// never written to the state file, which kept a 15 ms write on the startup path.
    process_sessions: Mutex<Vec<String>>,
    _directory_lock: DirectoryLock,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct State {
    pub local_token: String,
    pub local_session_hashes: Vec<String>,
    pub devices: BTreeMap<String, Device>,
    pub threads: BTreeMap<String, ThreadOverlay>,
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub managed_threads: std::collections::BTreeSet<String>,
    /// Native creation succeeded but final receipt persistence failed.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub pending_bindings: BTreeMap<String, String>,
    /// Local-only barrier, durable before a managed start. A missing ID means
    /// discovery may see the provider's session before start has returned.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub provisional: BTreeMap<String, (String, Option<String>)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation_store: Option<String>,
    pub projects: BTreeMap<String, ProjectOverlay>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub codex_cli: BTreeMap<String, serde_json::Value>,
    pub options: BTreeMap<String, AgentOptionsResult>,
    pub prefs: BTreeMap<String, serde_json::Value>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub agents: BTreeMap<String, AgentState>,
    /// The remote connection started from Settings, kept until the user stops it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteSetParams>,
    /// The address local network access was turned on at, so it resumes only on that network.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lan_address: Option<String>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct AgentState {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rate_limits: Vec<RateLimit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_limits_updated_at: Option<i64>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Device {
    #[serde(rename = "tokenHash", alias = "secret")]
    pub token_hash: String,
    /// Paired over the unencrypted local network, so the session is accepted only there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lan: bool,
    pub details: RemoteDevice,
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub(crate) struct ThreadOverlay {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_origin: Option<String>,
    pub title: Option<String>,
    pub archived: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub purged: bool,
    #[serde(default)]
    pub options: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub history_rolled_back: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub created_here: bool,
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub(crate) struct ProjectOverlay {
    pub name: Option<String>,
    pub pinned: bool,
    pub hidden: bool,
    #[serde(default)]
    pub added: bool,
}

impl Home {
    pub fn discover() -> Result<Self> {
        let user_home =
            std::env::home_dir().ok_or_else(|| internal("Home directory unavailable"))?;
        let root = match std::env::var_os("ARCO_HOME") {
            Some(root) => PathBuf::from(root),
            None => {
                let root = user_home.join(".arco");
                adopt_former_settings(&user_home.join(".verre"), &root).map_err(internal)?;
                root
            }
        };
        Self::open(root, user_home)
    }

    pub fn open(root: PathBuf, user_home: PathBuf) -> Result<Self> {
        let root = std::path::absolute(root).map_err(internal)?;
        private_dir(&root).map_err(internal)?;
        let actual_root = fs::canonicalize(&root).map_err(internal)?;
        let directory_lock = directory_lock(&actual_root)?;
        #[cfg(unix)]
        tighten(&actual_root).map_err(internal)?;
        for name in ["raw", "logs"] {
            let path = root.join(name);
            private_dir(&path).map_err(internal)?;
            let actual = fs::canonicalize(&path).map_err(internal)?;
            if actual != actual_root.join(name) {
                return Err(internal(
                    "Arco data subdirectory redirects outside its location",
                ));
            }
        }

        let config = root.join("config.json");
        let settings = match read::<serde_json::Value>(&config)? {
            Some(raw) => {
                let has_notifications = raw.get("notifications").is_some();
                let mut settings: Settings = serde_json::from_value(raw)
                    .map_err(|error| internal(format!("{}: {error}", config.display())))?;
                if !has_notifications && !settings.notifications_enabled {
                    settings.notifications.mode = NotificationMode::Off;
                }
                crate::voice::fold_legacy_terms(&mut settings.voice);
                settings
            }
            None => {
                let settings = Settings::default();
                write(&config, &settings)?;
                settings
            }
        };
        let state_path = root.join("state.json");
        let mut state: State = read(&state_path)?.unwrap_or_default();
        let mut changed = state.local_token.is_empty();
        if changed {
            state.local_token = secret(32)?;
        }
        changed |= adopt_former_prefs(&mut state.prefs);
        for device in state.devices.values_mut() {
            if !device.token_hash.starts_with("sha256:") {
                device.token_hash = device_token_hash(&device.token_hash);
                changed = true;
            }
        }
        if changed {
            write(&state_path, &state)?;
        }
        Ok(Self {
            root,
            user_home,
            settings: Mutex::new(settings),
            state: ArcSwap::from_pointee(state),
            state_writer: Mutex::new(()),
            log_lock: Mutex::new(()),
            review_lock: Mutex::new(()),
            process_sessions: Mutex::new(Vec::new()),
            _directory_lock: directory_lock,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn user_home(&self) -> &Path {
        &self.user_home
    }

    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    pub fn close_to_tray(&self) -> bool {
        self.settings.lock().unwrap().close_to_tray
    }

    pub fn local_token(&self) -> String {
        self.read_state(|state| state.local_token.clone())
    }

    pub(crate) fn check_token(&self, token: &str) -> bool {
        self.read_state(|state| equal(&state.local_token, token))
    }

    pub fn scratch_root(&self) -> Result<PathBuf> {
        self.private_subdir("scratch")
    }

    fn private_subdir(&self, name: &str) -> Result<PathBuf> {
        let path = self.root.join(name);
        private_dir(&path).map_err(internal)?;
        let actual = fs::canonicalize(&path).map_err(internal)?;
        let expected = fs::canonicalize(&self.root).map_err(internal)?.join(name);
        if actual != expected {
            return Err(internal(format!(
                "Arco {name} directory redirects outside its location"
            )));
        }
        Ok(crate::files::normalize(&actual))
    }

    /// A new empty `worktrees/<id>` folder, `id` being 4 random hexadecimal digits as in Codex's
    /// `$CODEX_HOME/worktrees/<id>/<repository>`.
    pub(crate) fn create_worktree_slot(&self) -> Result<PathBuf> {
        let root = self.private_subdir("worktrees")?;
        for _ in 0..16 {
            let dir = root.join(secret(2)?);
            match fs::create_dir(&dir) {
                Ok(()) => {
                    #[cfg(unix)]
                    tighten(&dir).map_err(internal)?;
                    return Ok(dir);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(internal(error)),
            }
        }
        Err(internal("Could not allocate a unique worktree directory"))
    }

    pub fn voice_root(&self) -> Result<PathBuf> {
        let path = self.root.join("voice");
        if path.exists() {
            let actual = fs::canonicalize(&path).map_err(internal)?;
            let expected = fs::canonicalize(&self.root)
                .map_err(internal)?
                .join("voice");
            if actual != expected {
                return Err(internal(
                    "Arco voice directory redirects outside its location",
                ));
            }
            return Ok(crate::files::normalize(&actual));
        }
        Ok(crate::files::normalize(&path))
    }

    pub fn create_scratch_dir(&self, title: &str) -> Result<PathBuf> {
        let root = self.scratch_root()?;
        let date = utc_date(now());
        let slug = scratch_slug(title);
        for _ in 0..8 {
            let suffix = secret(3)?;
            let name = if slug.is_empty() {
                format!("{date}-{suffix}")
            } else {
                format!("{date}-{slug}-{suffix}")
            };
            let dir = root.join(name);
            match fs::create_dir(&dir) {
                Ok(()) => {
                    #[cfg(unix)]
                    tighten(&dir).map_err(internal)?;
                    return Ok(crate::files::normalize(&dir));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(internal(error)),
            }
        }
        Err(internal("Could not allocate a unique scratch directory"))
    }

    pub(crate) fn new_local_session(&self) -> Result<String> {
        let token = secret(32)?;
        self.change_state(|state| {
            if state.local_session_hashes.len() >= 64 {
                state.local_session_hashes.remove(0);
            }
            state.local_session_hashes.push(device_token_hash(&token));
        })?;
        Ok(token)
    }

    /// A local session that lives only as long as this process.
    pub(crate) fn new_process_session(&self) -> Result<String> {
        let token = secret(32)?;
        self.process_sessions
            .lock()
            .unwrap()
            .push(device_token_hash(&token));
        Ok(token)
    }

    pub(crate) fn clear_local_sessions(&self) -> Result<()> {
        self.process_sessions.lock().unwrap().clear();
        self.change_state(|state| state.local_session_hashes.clear())
    }

    pub(crate) fn check_local_session_hash(&self, hash: &str) -> bool {
        self.process_sessions
            .lock()
            .unwrap()
            .iter()
            .any(|stored| equal(stored, hash))
            || self.read_state(|state| {
                state
                    .local_session_hashes
                    .iter()
                    .any(|stored| equal(stored, hash))
            })
    }

    pub(crate) fn read_state<T>(&self, action: impl FnOnce(&State) -> T) -> T {
        action(&self.state.load())
    }

    pub(crate) fn review_notes(&self, key: &str) -> Result<Vec<ReviewNote>> {
        Ok(read(&self.root.join("reviews").join(format!("{key}.json")))?.unwrap_or_default())
    }

    pub(crate) fn save_review_note(&self, key: &str, note: ReviewNote) -> Result<ReviewNote> {
        let _guard = self.review_lock.lock().unwrap();
        let mut notes = self.review_notes(key)?;
        if let Some(existing) = notes.iter().find(|existing| existing.id == note.id) {
            return if existing == &note {
                Ok(note)
            } else {
                Err(crate::bad_request("Review note ID has already been used"))
            };
        }
        if notes.len() >= 200 {
            return Err(crate::bad_request(
                "This file has reached the 200-note limit",
            ));
        }
        let folder = self.root.join("reviews");
        fs::create_dir_all(&folder).map_err(internal)?;
        notes.push(note.clone());
        write(&folder.join(format!("{key}.json")), &notes)?;
        Ok(note)
    }

    pub(crate) fn prefs(&self, device_id: &str) -> serde_json::Value {
        self.read_state(|state| state.prefs.get(device_id).cloned().unwrap_or_default())
    }

    pub(crate) fn change_state<T>(&self, action: impl FnOnce(&mut State) -> T) -> Result<T> {
        let _writer = self.state_writer.lock().unwrap();
        let mut next = self.state.load_full().as_ref().clone();
        let result = action(&mut next);
        write(&self.root.join("state.json"), &next)?;
        self.state.store(Arc::new(next));
        Ok(result)
    }

    pub(crate) fn update_settings<T>(
        &self,
        patch: serde_json::Value,
        validate: impl FnOnce(&Settings, &Settings) -> Result<T>,
    ) -> Result<(Settings, T)> {
        let mut settings = self.settings.lock().unwrap();
        let mut value = serde_json::to_value(&*settings).map_err(internal)?;
        let patched_mode = patch
            .get("notifications")
            .and_then(|value| value.get("mode"))
            .is_some();
        let patched_legacy = patch.get("notificationsEnabled").is_some();
        merge(&mut value, patch);
        let mut next: Settings = serde_json::from_value(value)
            .map_err(|error| crate::bad_request(format!("Invalid settings: {error}")))?;
        crate::voice::fold_legacy_terms(&mut next.voice);
        if patched_mode {
            next.notifications_enabled = next.notifications.mode != NotificationMode::Off;
        } else if patched_legacy {
            if !next.notifications_enabled {
                next.notifications.mode = NotificationMode::Off;
            } else if next.notifications.mode == NotificationMode::Off {
                next.notifications.mode = NotificationMode::Notifications;
            }
        }
        let validated = validate(&settings, &next)?;
        write(&self.root.join("config.json"), &next)?;
        *settings = next.clone();
        Ok((next, validated))
    }

    pub(crate) fn read_raw(&self, thread_id: &str) -> Result<Vec<RawEntry>> {
        let path = self.raw_path(thread_id);
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(internal(error)),
        };
        BufReader::new(file)
            .lines()
            .map(|line| serde_json::from_str(&line.map_err(internal)?).map_err(internal))
            .collect()
    }

    pub fn write_raw(&self, thread_id: &str, entries: &[RawEntry]) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        atomic(&self.raw_path(thread_id), |file| {
            let mut writer = BufWriter::new(file);
            for entry in entries {
                serde_json::to_writer(&mut writer, entry)?;
                writer.write_all(b"\n")?;
            }
            writer.flush()
        })
    }

    pub(crate) fn remove_raw(&self, thread_id: &str) -> Result<()> {
        match fs::remove_file(self.raw_path(thread_id)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(internal(error)),
        }
    }

    fn raw_path(&self, thread_id: &str) -> PathBuf {
        self.root
            .join("raw")
            .join(format!("{}.jsonl", crate::sha256_hex(thread_id.as_bytes())))
    }

    pub(crate) fn log(&self, message: &str) {
        let _guard = self.log_lock.lock().unwrap();
        let path = self.root.join("logs/core.log");
        let mut previous = Vec::new();
        if let Ok(file) = File::open(&path) {
            let _ = file.take(256 * 1024).read_to_end(&mut previous);
        }
        let line = format!("{} {message}\n", now());
        let start = previous
            .len()
            .saturating_sub((256 * 1024usize).saturating_sub(line.len()));
        let start = if start > 0 {
            previous[start..]
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(previous.len(), |offset| start + offset + 1)
        } else {
            0
        };
        let _ = atomic(&path, |file| {
            file.write_all(&previous[start..])?;
            file.write_all(line.as_bytes())
        });
    }
}

struct DirectoryLock {
    _file: File,
}

#[cfg(unix)]
impl Drop for DirectoryLock {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;

        unsafe { libc::flock(self._file.as_raw_fd(), libc::LOCK_UN) };
    }
}

fn directory_lock(root: &Path) -> Result<DirectoryLock> {
    let path = root.join("core.lock");
    match lock_file(&path) {
        Ok(file) => Ok(DirectoryLock { _file: file }),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Err(AgentError::new(
            ErrorCode::Busy,
            format!(
                "Arco is already using {}. Close the other instance or set ARCO_HOME to a separate directory.",
                crate::files::normalize(root).display()
            ),
        )),
        Err(error) => Err(internal(format!(
            "Could not lock the Arco data directory {}: {error}",
            crate::files::normalize(root).display()
        ))),
    }
}

#[cfg(unix)]
fn lock_file(path: &Path) -> io::Result<File> {
    use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid lock file",
        ));
    }
    loop {
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(file);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

#[cfg(windows)]
fn lock_file(path: &Path) -> io::Result<File> {
    use std::os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    };
    use windows_sys::Win32::{
        Foundation::ERROR_LOCK_VIOLATION,
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
            FILE_SHARE_WRITE, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx,
        },
        System::IO::OVERLAPPED,
    };

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid lock file",
        ));
    }
    let mut operation = OVERLAPPED::default();
    let locked = unsafe {
        LockFileEx(
            file.as_raw_handle(),
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &mut operation,
        )
    };
    if locked != 0 {
        return Ok(file);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    Err(error)
}

/// Arco was called Verre. On the first start it keeps what the user chose under that name: the
/// settings in `config.json` and the preferences, titles, pins and paired devices in
/// `state.json`. The session index, raw logs and caches are rebuilt rather than copied.
fn adopt_former_settings(former: &Path, root: &Path) -> io::Result<()> {
    if root.exists() || !former.is_dir() {
        return Ok(());
    }
    private_dir(root)?;
    for name in ["config.json", "state.json"] {
        match fs::copy(former.join(name), root.join(name)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

/// Preferences saved under the former name call Arco's own sessions "verre".
fn adopt_former_prefs(prefs: &mut BTreeMap<String, serde_json::Value>) -> bool {
    let mut changed = false;
    for device in prefs.values_mut() {
        if let Some(scope) = device.get_mut("sidebarScope")
            && scope.as_str() == Some("verre")
        {
            *scope = "arco".into();
            changed = true;
        }
        let sources = device
            .pointer_mut("/filters/sources")
            .and_then(serde_json::Value::as_array_mut);
        for source in sources.into_iter().flatten() {
            if source.as_str() == Some("verre") {
                *source = "arco".into();
                changed = true;
            }
        }
    }
    changed
}

fn private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

#[cfg(unix)]
fn tighten(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Ok(());
    }
    if metadata.is_dir() {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        for entry in fs::read_dir(path)? {
            tighten(&entry?.path())?;
        }
    } else if metadata.is_file() {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

pub(crate) fn secret(size: usize) -> Result<String> {
    let mut bytes = vec![0; size];
    getrandom::fill(&mut bytes).map_err(internal)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub(crate) fn equal(left: &str, right: &str) -> bool {
    bool::from(left.as_bytes().ct_eq(right.as_bytes()))
}

pub(crate) fn device_token_hash(token: &str) -> String {
    format!("sha256:{}", crate::sha256_hex(token.as_bytes()))
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match File::open(path) {
        Ok(file) => serde_json::from_reader(BufReader::new(file))
            .map(Some)
            .map_err(|error| internal(format!("{}: {error}", path.display()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(internal(error)),
    }
}

fn write(path: &Path, value: &impl Serialize) -> Result<()> {
    atomic(path, |file| {
        serde_json::to_writer_pretty(&mut *file, value)?;
        file.write_all(b"\n")
    })
}

fn atomic(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(internal)?;
    write(tmp.as_file_mut()).map_err(internal)?;
    tmp.as_file().sync_all().map_err(internal)?;
    tmp.persist(path).map_err(internal)?;
    Ok(())
}

#[cfg(test)]
#[test]
fn the_first_start_keeps_the_settings_saved_under_the_former_name() {
    let temp = tempfile::tempdir().unwrap();
    let former = temp.path().join(".verre");
    fs::create_dir_all(former.join("raw")).unwrap();
    fs::write(former.join("config.json"), r#"{"closeToTray":true}"#).unwrap();
    fs::write(
        former.join("state.json"),
        r#"{"prefs":{"device":{"sidebarScope":"verre","filters":{"sources":["verre","cli"]}}}}"#,
    )
    .unwrap();
    fs::write(former.join("raw/thread.jsonl"), "{}").unwrap();
    let root = temp.path().join(".arco");
    adopt_former_settings(&former, &root).unwrap();
    assert!(!root.join("raw/thread.jsonl").exists());
    let home = Home::open(root.clone(), temp.path().into()).unwrap();
    assert!(home.close_to_tray());
    assert_eq!(
        home.prefs("device"),
        serde_json::json!({"sidebarScope":"arco","filters":{"sources":["arco","cli"]}})
    );
    drop(home);
    fs::write(former.join("config.json"), r#"{"closeToTray":false}"#).unwrap();
    adopt_former_settings(&former, &root).unwrap();
    let home = Home::open(root, temp.path().into()).unwrap();
    assert!(
        home.close_to_tray(),
        "a later start leaves Arco's own settings alone"
    );
}

#[cfg(test)]
#[test]
fn review_notes_reopen_from_the_data_directory() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(".arco");
    let note = ReviewNote {
        id: "01".repeat(16),
        snapshot: "snapshot".into(),
        side: arco_proto::rpc::ReviewSide::New,
        path: "new path.md".into(),
        start_line: 4,
        end_line: 7,
        text: "Verify this change".into(),
    };
    {
        let home = Home::open(path.clone(), temp.path().to_owned()).unwrap();
        assert_eq!(home.save_review_note("file", note.clone()).unwrap(), note);
        assert_eq!(home.save_review_note("file", note.clone()).unwrap(), note);
    }
    let home = Home::open(path, temp.path().to_owned()).unwrap();
    assert_eq!(home.review_notes("file").unwrap(), vec![note]);
    assert!(home.review_notes("other").unwrap().is_empty());
}

fn merge(target: &mut serde_json::Value, patch: serde_json::Value) {
    use serde_json::Value;
    if let Value::Object(fields) = patch {
        if !target.is_object() {
            *target = Value::Object(Default::default());
        }
        let target = target.as_object_mut().unwrap();
        for (key, value) in fields {
            if value.is_null() {
                target.remove(&key);
            } else {
                merge(target.entry(key).or_insert(Value::Null), value);
            }
        }
    } else {
        *target = patch;
    }
}

fn utc_date(millis: i64) -> String {
    // Civil date from Unix days (Howard Hinnant's algorithm).
    let z = millis.div_euclid(86_400_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn scratch_slug(title: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            if dash && !out.is_empty() && out.len() < 24 {
                out.push('-');
            }
            dash = false;
            if out.len() >= 24 {
                break;
            }
            out.push(ch.to_ascii_lowercase());
        } else if !out.is_empty() {
            dash = true;
        }
    }
    out.trim_end_matches('-').to_owned()
}

#[cfg(test)]
#[test]
fn data_directory_has_one_owner_until_closed() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join(".arco");
    let user_home = parent.path().to_owned();
    let first = Home::open(root.clone(), user_home.clone()).unwrap();
    #[cfg(unix)]
    let _inherited_handle = first._directory_lock._file.try_clone().unwrap();
    let second = Home::open(root.join("."), user_home.clone());
    assert!(matches!(second, Err(error) if error.code == ErrorCode::Busy));
    let other = Home::open(parent.path().join("parallel"), user_home.clone()).unwrap();

    first
        .change_state(|state| {
            state.projects.entry("first".into()).or_default().added = true;
            state.threads.entry("thread".into()).or_default().pinned = Some(true);
        })
        .unwrap();
    drop(first);
    let next = Home::open(root, user_home).unwrap();
    next.change_state(|state| {
        state.projects.entry("second".into()).or_default().added = true;
    })
    .unwrap();
    assert!(next.read_state(|state| state.projects["first"].added
        && state.projects["second"].added
        && state.threads["thread"].pinned == Some(true)));
    assert!(other.read_state(|state| state.projects.is_empty()));
}

#[cfg(test)]
#[test]
fn state_readers_keep_the_committed_snapshot_while_a_write_is_in_progress() {
    let parent = tempfile::tempdir().unwrap();
    let home = Home::open(parent.path().join(".arco"), parent.path().into()).unwrap();
    std::thread::scope(|scope| {
        let (started, writing) = std::sync::mpsc::channel();
        let (resume, finish) = std::sync::mpsc::channel();
        let (result, read) = std::sync::mpsc::channel();
        let home_ref = &home;
        scope.spawn(move || {
            home_ref
                .change_state(|state| {
                    state.projects.entry("new".into()).or_default().added = true;
                    started.send(()).unwrap();
                    finish.recv().unwrap();
                })
                .unwrap();
        });
        writing.recv().unwrap();
        scope.spawn(move || {
            let _ = result.send(home_ref.read_state(|state| state.projects.contains_key("new")));
        });
        let observed = read.recv_timeout(std::time::Duration::from_secs(5));
        resume.send(()).unwrap();
        assert!(!observed.expect("reader must not wait for the writer"));
    });
    assert!(home.read_state(|state| state.projects.contains_key("new")));
}

#[cfg(test)]
#[test]
fn scratch_dir_creates_isolated_folders_inside_arco_home() {
    assert_eq!(utc_date(0), "1970-01-01");
    assert_eq!(utc_date(1_795_520_000_000), "2026-11-24");
    assert_eq!(
        scratch_slug("Fix Google Drive sync!"),
        "fix-google-drive-sync"
    );
    assert_eq!(scratch_slug("我的云端硬盘空间不够"), "");

    let parent = tempfile::tempdir().unwrap();
    let home = Home::open(parent.path().join(".arco"), parent.path().into()).unwrap();
    let first = home.create_scratch_dir("Check disk usage").unwrap();
    let second = home.create_scratch_dir("中文快速对话").unwrap();
    let root = home.scratch_root().unwrap();
    assert!(first.is_dir());
    assert!(second.is_dir());
    assert_ne!(first, second);
    assert_eq!(first.parent(), Some(root.as_path()));
    assert_eq!(second.parent(), Some(root.as_path()));
    assert!(
        first
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .contains("-check-disk-usage-")
    );
}

#[cfg(test)]
#[test]
fn worktree_slots_are_new_four_digit_folders_inside_arco_home() {
    let parent = tempfile::tempdir().unwrap();
    let home = Home::open(parent.path().join(".arco"), parent.path().into()).unwrap();
    let first = home.create_worktree_slot().unwrap();
    let second = home.create_worktree_slot().unwrap();
    let root = crate::files::normalize(&parent.path().join(".arco").join("worktrees"));
    assert_ne!(first, second);
    for slot in [&first, &second] {
        assert!(slot.is_dir());
        assert_eq!(fs::read_dir(slot).unwrap().count(), 0);
        assert_eq!(slot.parent(), Some(root.as_path()));
        let id = slot.file_name().unwrap().to_str().unwrap();
        assert_eq!(id.len(), 4);
        assert!(id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }
}

#[cfg(all(test, unix))]
#[test]
fn tightens_existing_directory_and_creates_private_files() {
    use std::os::unix::fs::PermissionsExt;

    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join(".arco");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(root.join("config.json"), "{}").unwrap();
    fs::set_permissions(root.join("config.json"), fs::Permissions::from_mode(0o644)).unwrap();
    let home = Home::open(root.clone(), parent.path().into()).unwrap();
    let _index = crate::storage::Index::open(home.root()).unwrap();
    home.log("test");
    for name in ["", "raw", "logs"] {
        assert_eq!(
            fs::metadata(root.join(name)).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    for name in [
        "config.json",
        "state.json",
        crate::storage::INDEX_FILE,
        "logs/core.log",
    ] {
        assert_eq!(
            fs::metadata(root.join(name)).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
