use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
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
    scratch: PathBuf,
    user_home: PathBuf,
    settings: ArcSwap<Settings>,
    // Serialize read-modify-write operations through persistence. Readers keep
    // seeing the last committed snapshot while validation or disk I/O is slow.
    settings_writer: Mutex<()>,
    settings_changed: OnceLock<Box<dyn Fn() + Send + Sync>>,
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
    /// Which defaults of an agent those options were read with.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub option_defaults: BTreeMap<String, String>,
    pub prefs: BTreeMap<String, serde_json::Value>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub agents: BTreeMap<String, AgentState>,
    /// The remote connection started from Settings, kept until the user stops it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteSetParams>,
    /// The last relay selection survives Stop. Credentials stay in its protected profile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_relay: Option<String>,
    /// The address local network access was turned on at, so it resumes only on that network.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lan_address: Option<String>,
    /// Set for the restart of an update that a paired device asked for. The next launch turns
    /// remote access on again whatever the settings say, and forgets this.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub remote_returns: bool,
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
    pub delegated_parent: Option<String>,
    /// The parent's tool call that asked for this child. A child the user started has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegated_call: Option<String>,
    /// Native tool calls claimed before creating a hosted child in the latest parent turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_calls: Option<(String, std::collections::BTreeSet<String>)>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub child_results: BTreeMap<String, (String, String)>,
    /// Turns of child sessions that ended and that this conversation was not told of yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub child_news: Vec<crate::sessions::KeptNews>,
    /// The user stopped this conversation, or was not here since Arco started. Until they write, its
    /// child sessions begin no turns in it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub children_quiet: bool,
    /// How many turns its child sessions have begun in it since the user last wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_wakes: Option<std::num::NonZeroU32>,
    /// What this conversation was told about children that its agent runs itself, by the digest of
    /// the message. Its text does not say which session it means.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub child_notes: Vec<(String, Vec<arco_proto::ChildTurn>)>,
    /// Kept for a child session that the agent of another conversation started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child: Option<ChildRecord>,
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
    /// The workflow run and step that started this session. The session is listed under the
    /// run instead of among root threads. Kept here because index links are recomputed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<WorkflowLink>,
}

/// What the index has to know of a thread to list it, under the names that its queries use.
#[derive(Serialize)]
struct ListedThread<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    archived: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    archived_at: Option<i64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    deleted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    workflow: Option<ListedRun<'a>>,
}

#[derive(Serialize)]
struct ListedRun<'a> {
    run: &'a str,
}

impl ThreadOverlay {
    /// Nothing comes back for a thread that is listed as its agent has it.
    fn listed(&self) -> Option<ListedThread<'_>> {
        // `false` counts too: the user took out what its agent still has in the archive.
        let archived = self.archived;
        let workflow = self.workflow.as_ref();
        (archived.is_some() || self.deleted || workflow.is_some()).then(|| ListedThread {
            archived,
            archived_at: self.archived_at.filter(|_| archived == Some(true)),
            deleted: self.deleted,
            workflow: workflow.map(|link| ListedRun { run: &link.run }),
        })
    }
}

struct ListedThreads<'a>(&'a BTreeMap<String, ThreadOverlay>);

impl Serialize for ListedThreads<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        // Filtering preserves the key order used by the search cache.
        let threads = self.0.iter();
        serializer.collect_map(threads.filter_map(|(id, overlay)| Some((id, overlay.listed()?))))
    }
}

impl State {
    /// The threads that the index lists in another way than their agents do, as compact JSON by
    /// id. Options, titles and what is kept for child sessions change nothing here, so a search
    /// that was kept with this stays good when they change.
    pub(crate) fn listed_threads(&self) -> serde_json::Result<String> {
        serde_json::to_string(&ListedThreads(&self.threads))
    }
}

/// What Arco knows of a child session for the conversation that started it, also after a restart.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ChildRecord {
    /// The parent asked for something that no turn has answered yet.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub asked: bool,
    /// The turns that answer the parent and that it has not read yet.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<UnreadTurn>,
    /// Digests of what the parent's agent wrote to it. The child's own store keeps these messages
    /// like those of the user.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub from_parent: Vec<String>,
    /// How many of its turns are over.
    pub turns: u32,
    /// The user went on with it after a turn of it had ended, so its parent does not archive it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub taken_up: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct UnreadTurn {
    /// Counted from 1.
    pub turn: u32,
    /// The digest of its reply. An agent can store a turn that a message joined as two, and then the
    /// numbers are others when its history is read again.
    pub reply: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct WorkflowLink {
    pub run: String,
    pub step: String,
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
        if let Some(root) = std::env::var_os("ARCO_HOME") {
            return Self::open(PathBuf::from(root), user_home);
        }
        Self::open_default(user_home)
    }

    fn open_default(user_home: PathBuf) -> Result<Self> {
        let root = user_home.join(".arco");
        let migrate = !root.exists();
        Self::open_inner(root, user_home, migrate)
    }

    pub fn open(root: PathBuf, user_home: PathBuf) -> Result<Self> {
        Self::open_inner(root, user_home, false)
    }

    fn open_inner(root: PathBuf, user_home: PathBuf, migrate: bool) -> Result<Self> {
        let root = std::path::absolute(root).map_err(internal)?;
        private_dir(&root).map_err(internal)?;
        let actual_root = fs::canonicalize(&root).map_err(internal)?;
        let directory_lock = directory_lock(&actual_root)?;
        #[cfg(unix)]
        tighten_home(&actual_root).map_err(internal)?;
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

        if migrate {
            migration::import_preferences(&user_home, &root)?;
        }
        Self::open_state(root, user_home, directory_lock)
    }

    fn open_state(
        root: PathBuf,
        user_home: PathBuf,
        directory_lock: crate::home::DirectoryLock,
    ) -> Result<Self> {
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
        for device in state.devices.values_mut() {
            if !device.token_hash.starts_with("sha256:") {
                device.token_hash = device_token_hash(&device.token_hash);
                changed = true;
            }
        }
        changed |= migration::normalize(&mut state.prefs);
        if changed {
            write(&state_path, &state)?;
        }
        Ok(Self {
            scratch: crate::files::normalize(&root).join("scratch"),
            root,
            user_home,
            settings: ArcSwap::from_pointee(settings),
            settings_writer: Mutex::new(()),
            settings_changed: OnceLock::new(),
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
        self.settings.load().as_ref().clone()
    }

    pub(crate) fn settings_snapshot(&self) -> Arc<Settings> {
        self.settings.load_full()
    }

    /// `changed` runs after every write that made the settings others than before.
    pub(crate) fn on_settings_changed(&self, changed: impl Fn() + Send + Sync + 'static) {
        let _ = self.settings_changed.set(Box::new(changed));
    }

    pub fn close_to_tray(&self) -> bool {
        self.settings.load().close_to_tray
    }

    pub fn local_token(&self) -> String {
        self.read_state(|state| state.local_token.clone())
    }

    pub(crate) fn check_token(&self, token: &str) -> bool {
        self.read_state(|state| equal(&state.local_token, token))
    }

    /// Where `scratch_root` leads, without a look at the disk. The root itself may be a short
    /// Windows name or a link, which the resolved folders of quick chats do not start with.
    pub(crate) fn scratch(&self) -> &Path {
        &self.scratch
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

    /// `workflows/<kind>` (`templates` or `runs`): one JSON file per template or run.
    pub(crate) fn workflows_dir(&self, kind: &str) -> Result<PathBuf> {
        let path = self.private_subdir("workflows")?.join(kind);
        private_dir(&path).map_err(internal)?;
        Ok(path)
    }

    pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
        read(path)
    }

    /// Replaces the file atomically, so a crash leaves the old or the new content.
    pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
        write(path, value)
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

    pub(crate) fn saved_thread_options(&self, id: &str) -> BTreeMap<String, String> {
        self.read_state(|state| {
            state
                .threads
                .get(id)
                .map(|overlay| overlay.options.clone())
                .unwrap_or_default()
        })
    }

    pub(crate) fn restore_saved_thread_options(
        &self,
        id: &str,
        saved: &BTreeMap<String, String>,
    ) -> Result<()> {
        if self.read_state(|state| {
            state
                .threads
                .get(id)
                .is_some_and(|overlay| &overlay.options != saved)
        }) {
            self.change_state(|state| {
                if let Some(overlay) = state.threads.get_mut(id) {
                    overlay.options.clone_from(saved);
                }
            })?;
        }
        Ok(())
    }

    #[cfg(any(test, feature = "codex"))]
    pub(crate) fn update_settings<T>(
        &self,
        patch: serde_json::Value,
        validate: impl FnOnce(&Settings, &Settings) -> Result<T>,
    ) -> Result<(Settings, T)> {
        let _writer = self.settings_writer.lock().unwrap();
        let settings = self.settings_snapshot();
        let next = Self::merged_settings(&settings, patch)?;
        let validated = validate(&settings, &next)?;
        self.store_settings(&next)?;
        Ok((next, validated))
    }

    pub(crate) fn merged_settings(
        settings: &Settings,
        patch: serde_json::Value,
    ) -> Result<Settings> {
        let mut value = serde_json::to_value(settings).map_err(internal)?;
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
        Ok(next)
    }

    pub(crate) fn commit_settings(&self, expected: &Arc<Settings>, next: &Settings) -> Result<()> {
        let _writer = self.settings_writer.lock().unwrap();
        if !Arc::ptr_eq(expected, &self.settings_snapshot()) {
            return Err(crate::bad_request("Settings changed. Reload and retry."));
        }
        self.store_settings(next)
    }

    fn store_settings(&self, next: &Settings) -> Result<()> {
        write(&self.root.join("config.json"), next)?;
        let before = self.settings.swap(Arc::new(next.clone()));
        if *before != *next
            && let Some(changed) = self.settings_changed.get()
        {
            changed();
        }
        Ok(())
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

#[path = "home/filesystem.rs"]
mod filesystem;
pub(crate) use filesystem::device_token_hash;
pub(crate) use filesystem::equal;
pub(crate) use filesystem::secret;
use filesystem::*;
#[path = "home/logs.rs"]
mod logs;
pub(crate) use logs::RawSave;
#[path = "home/migration.rs"]
mod migration;
#[cfg(test)]
#[path = "home/ownership.rs"]
mod ownership;

#[cfg(test)]
#[path = "home/settings_tests.rs"]
mod settings_tests;
