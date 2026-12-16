//! Read-only Git history, graph and blame, computed in-process with gitoxide.
//!
//! Nothing here starts the git binary. Repositories open with their own and the user's
//! configuration only: no system configuration (finding it on Windows runs git), no include
//! files, and no `GIT_*` overrides. Walks are cached per repository and dropped when the refs
//! they started from change or after `IDLE` without use, which also releases the pack and
//! commit-graph files they map.

mod blame;
mod commit;
mod file_diff;
mod file_log;
mod graph;
mod log;
mod rename;
#[cfg(test)]
mod tests;

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use arco_agent_api::Result;
use arco_proto::rpc::{
    GitBlameParams, GitBlameResult, GitCommitDiffParams, GitCommitDiffResult, GitCommitParams,
    GitCommitResult, GitCommitSummary, GitLogParams, GitLogResult, GitRefLabel,
};
use gix::{
    ObjectId,
    bstr::{BStr, ByteSlice},
    config::tree::Core,
    filter::plumbing::eol::AutoCrlf,
};

use crate::{bad_request, files, internal, not_found};

/// Unused walks are dropped after this long.
pub(crate) const IDLE: Duration = Duration::from_secs(30);
const OBJECT_CACHE_BYTES: usize = 8 * 1024 * 1024;
const WALKS: usize = 4;
const BLAMES: usize = 8;

pub(crate) struct Repo {
    repo: gix::Repository,
    root: PathBuf,
}

impl Repo {
    /// Opens the work tree that contains `cwd`; `None` outside a work tree or in a bare repository.
    pub(crate) fn open(cwd: &Path) -> Result<Option<Self>> {
        let cwd = files::directory(cwd)?;
        let options = open_options();
        let Ok(shared) = gix::ThreadSafeRepository::discover_opts(
            &cwd,
            gix::discover::upwards::Options::default(),
            gix::sec::trust::Mapping {
                full: options.clone(),
                reduced: options,
            },
        ) else {
            return Ok(None);
        };
        let Some(root) = shared.work_dir() else {
            return Ok(None);
        };
        let root = files::normalize(root);
        if !cwd.starts_with(&root) {
            return Err(bad_request("Git work tree does not contain the workspace"));
        }
        let mut repo = shared.to_thread_local();
        repo.object_cache_size_if_unset(OBJECT_CACHE_BYTES);
        Ok(Some(Self { repo, root }))
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    fn key(&self, parts: &[&[u8]]) -> String {
        let mut key = self.repo.git_dir().to_string_lossy().into_owned();
        for part in parts {
            key.push('\0');
            key.push_str(&String::from_utf8_lossy(part));
        }
        key
    }

    fn head(&self) -> Result<Option<ObjectId>> {
        Ok(self
            .repo
            .head()
            .map_err(internal)?
            .id()
            .map(|id| id.detach()))
    }
}

pub(crate) fn open_options() -> gix::open::Options {
    use gix::open::permissions::{Attributes, Config, Environment};
    let mut env = Environment::isolated();
    env.home = gix::sec::Permission::Allow;
    env.xdg_config_home = gix::sec::Permission::Allow;
    gix::open::Options::default().permissions(gix::open::Permissions {
        env,
        config: Config {
            git_binary: false,
            system: false,
            git: true,
            user: true,
            env: false,
            includes: false,
        },
        attributes: Attributes {
            git_binary: false,
            system: false,
            git: true,
        },
    })
}

/// `core.autocrlf` from Git's system configuration, where Git for Windows sets it. Repositories open
/// without system configuration because finding it through gitoxide runs git on Windows, so the
/// file is located from the installation on `PATH` and read directly, once per process.
pub(crate) fn system_auto_crlf() -> AutoCrlf {
    static VALUE: OnceLock<AutoCrlf> = OnceLock::new();
    *VALUE.get_or_init(|| {
        system_config()
            .and_then(|path| {
                gix::config::File::from_path_no_includes(path, gix::config::Source::System).ok()
            })
            .and_then(|file| file.string("core.autocrlf"))
            .and_then(|value| Core::AUTO_CRLF.try_into_autocrlf(value.as_bstr()).ok())
            .unwrap_or_default()
    })
}

fn system_config() -> Option<PathBuf> {
    if std::env::var_os("GIT_CONFIG_NOSYSTEM").is_some_and(|value| !value.is_empty()) {
        return None;
    }
    if let Some(path) = std::env::var_os("GIT_CONFIG_SYSTEM") {
        return Some(PathBuf::from(path));
    }
    if !cfg!(windows) {
        return Some(PathBuf::from("/etc/gitconfig")).filter(|path| path.is_file());
    }
    // Git for Windows keeps it in `etc/gitconfig` of its installation, two levels above
    // `cmd/git.exe` or three above `mingw64/bin/git.exe`.
    let installations = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|dir| dir.join("git.exe").is_file())
        .chain(
            ["ProgramW6432", "ProgramFiles", "LOCALAPPDATA"]
                .iter()
                .filter_map(std::env::var_os)
                .map(|base| PathBuf::from(base).join("Git").join("cmd")),
        );
    for dir in installations {
        for root in dir.ancestors().skip(1).take(3) {
            let path = root.join("etc").join("gitconfig");
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

/// A repository path from the client, checked like the other work tree requests.
fn repo_path(raw: &str) -> Result<String> {
    let path = crate::workspace::relative_path(raw)?;
    Ok(crate::workspace::preview_relative(&path))
}

fn summary(repo: &gix::Repository, id: ObjectId, refs: &[GitRefLabel]) -> Result<GitCommitSummary> {
    let commit = repo.find_commit(id).map_err(internal)?;
    let decoded = commit.decode().map_err(internal)?;
    let author = decoded.author().map_err(internal)?.trim();
    Ok(GitCommitSummary {
        id: id.to_string(),
        parents: decoded.parents().map(|parent| parent.to_string()).collect(),
        subject: decoded.message().summary().to_str_lossy().into_owned(),
        author_name: author.name.to_str_lossy().into_owned(),
        author_email: author.email.to_str_lossy().into_owned(),
        author_time: author.seconds(),
        refs: refs.to_vec(),
        path: None,
    })
}

fn parse_id(repo: &gix::Repository, raw: &str) -> Result<ObjectId> {
    let id =
        ObjectId::from_hex(raw.as_bytes()).map_err(|_| bad_request("Expected a full commit id"))?;
    if id.kind() != repo.object_hash() {
        return Err(bad_request("Expected a full commit id"));
    }
    Ok(id)
}

/// Resolves what a user typed to a commit: a full id, then a reference name the way Git
/// abbreviates them (`main`, `v1.0`, `origin/main`), then an id prefix of at least 4 digits.
fn resolve_commit(repo: &gix::Repository, raw: &str) -> Result<ObjectId> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 255 {
        return Err(bad_request("Expected a commit id or a branch or tag name"));
    }
    if let Ok(id) = parse_id(repo, raw) {
        return Ok(id);
    }
    if let Ok(Some(mut reference)) = repo.try_find_reference(raw) {
        let commit = reference
            .peel_to_commit()
            .map_err(|_| bad_request(format!("{raw} does not point to a commit")))?;
        return Ok(commit.id);
    }
    let prefix = raw.to_ascii_lowercase();
    if let Ok(prefix) = gix::hash::Prefix::from_hex(&prefix) {
        match repo.objects.lookup_prefix(prefix, None).map_err(internal)? {
            Some(Ok(id)) => {
                let commit = repo
                    .find_commit(id)
                    .map_err(|_| bad_request(format!("{raw} is not a commit")))?;
                return Ok(commit.id);
            }
            Some(Err(())) => {
                return Err(bad_request(format!(
                    "Several objects start with {raw}; type more of the id"
                )));
            }
            None => {}
        }
    }
    Err(not_found(format!("No commit, branch or tag named {raw}")))
}

fn is_binary(data: &[u8]) -> bool {
    data[..data.len().min(8000)].contains(&0)
}

fn lines(data: &[u8]) -> u32 {
    let breaks = memchr::memchr_iter(b'\n', data).count();
    (breaks + usize::from(!data.is_empty() && !data.ends_with(b"\n"))) as u32
}

fn bstr(text: &str) -> &BStr {
    text.as_bytes().as_bstr()
}

struct Slot<T> {
    key: String,
    value: Arc<Mutex<T>>,
    used: Instant,
}

/// A few cached values, most recently used first. Lookups are linear: there are at most eight.
struct Lru<T> {
    slots: VecDeque<Slot<T>>,
    capacity: usize,
}

impl<T> Lru<T> {
    fn new(capacity: usize) -> Self {
        Self {
            slots: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    fn get(&mut self, key: &str) -> Option<Arc<Mutex<T>>> {
        let index = self.slots.iter().position(|slot| slot.key == key)?;
        let mut slot = self.slots.remove(index)?;
        slot.used = Instant::now();
        let value = slot.value.clone();
        self.slots.push_front(slot);
        Some(value)
    }

    fn insert(&mut self, key: String, value: T) -> Arc<Mutex<T>> {
        self.slots.retain(|slot| slot.key != key);
        self.slots.truncate(self.capacity - 1);
        let value = Arc::new(Mutex::new(value));
        self.slots.push_front(Slot {
            key,
            value: value.clone(),
            used: Instant::now(),
        });
        value
    }

    fn remove_idle(&mut self, now: Instant) {
        self.slots
            .retain(|slot| now.duration_since(slot.used) < IDLE);
    }
}

/// Runs the calling thread below normal priority until dropped, so work nobody waits for yet
/// leaves the CPU to the user interface. Only Windows changes the priority.
pub(crate) struct Background(#[cfg(windows)] i32);

impl Background {
    pub(crate) fn enter() -> Self {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Threading::{
                GetCurrentThread, GetThreadPriority, SetThreadPriority,
                THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL,
            };
            // SAFETY: the pseudo handle names the calling thread and needs no closing.
            unsafe {
                let thread = GetCurrentThread();
                // On failure it returns THREAD_PRIORITY_ERROR_RETURN, which is MAXLONG.
                let previous = match GetThreadPriority(thread) {
                    i32::MAX => THREAD_PRIORITY_NORMAL,
                    priority => priority,
                };
                SetThreadPriority(thread, THREAD_PRIORITY_BELOW_NORMAL);
                Self(previous)
            }
        }
        #[cfg(not(windows))]
        Self()
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        // The blocking pool reuses its threads, so the next task gets the usual priority back.
        #[cfg(windows)]
        // SAFETY: as in `enter`.
        unsafe {
            windows_sys::Win32::System::Threading::SetThreadPriority(
                windows_sys::Win32::System::Threading::GetCurrentThread(),
                self.0,
            );
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct Caches {
    logs: Mutex<Lru<log::Walk>>,
    file_logs: Mutex<Lru<file_log::Walk>>,
    blames: Mutex<Lru<blame::Cached>>,
    staged: Mutex<Lru<blame::Staged>>,
    sweeping: AtomicBool,
}

impl Default for Caches {
    fn default() -> Self {
        Self {
            logs: Mutex::new(Lru::new(WALKS)),
            file_logs: Mutex::new(Lru::new(WALKS)),
            blames: Mutex::new(Lru::new(BLAMES)),
            staged: Mutex::new(Lru::new(BLAMES)),
            sweeping: AtomicBool::new(false),
        }
    }
}

impl Caches {
    pub(crate) fn log(&self, repo: &Repo, params: &GitLogParams) -> Result<GitLogResult> {
        let count = (params.count as usize).min(log::PAGE_LIMIT);
        let start = params.start as usize;
        match &params.path {
            Some(path) => {
                let path = repo_path(path)?;
                let head = repo.head()?;
                let key = repo.key(&[b"file", path.as_bytes()]);
                let walk = self.cached(
                    &self.file_logs,
                    key,
                    |walk| walk.head == head,
                    || file_log::Walk::new(repo, head, path.clone()),
                )?;
                let mut walk = lock(&walk);
                walk.page(repo, start, count)
            }
            None => {
                let scope = params.scope.unwrap_or_default();
                let snapshot = log::snapshot(&repo.repo, scope)?;
                let key = repo.key(&[b"log", &[scope as u8]]);
                let walk = self.cached(
                    &self.logs,
                    key,
                    |walk| walk.snapshot == snapshot,
                    || log::Walk::new(&repo.repo, scope, snapshot.clone()),
                )?;
                let lane_start = usize::from(params.lane_start.unwrap_or(0));
                let lane_count = params.lane_count.unwrap_or(log::LANES).min(log::LANE_LIMIT);
                let lanes = lane_start..lane_start + usize::from(lane_count);
                let mut walk = lock(&walk);
                walk.page(&repo.repo, start, count, lanes)
            }
        }
    }

    pub(crate) fn blame(&self, repo: &Repo, params: &GitBlameParams) -> Result<GitBlameResult> {
        let path = repo_path(&params.path)?;
        // The index is read again only when it changes, not for every block the view asks for.
        let stamp = blame::Staged::stamp(repo);
        let staged = self.cached(
            &self.staged,
            repo.key(&[b"index", path.as_bytes()]),
            |staged| staged.stamp == stamp,
            || blame::Staged::read(repo, &path, stamp),
        )?;
        let file = blame::File::read(repo, &path, &lock(&staged))?;
        let key = repo.key(&[b"blame", path.as_bytes()]);
        let cached = self.cached(
            &self.blames,
            key,
            |cached| cached.snapshot == file.snapshot,
            || Ok(blame::Cached::new(&file)),
        )?;
        let mut cached = lock(&cached);
        cached.lines(repo, &file, params.start_line, params.end_line)
    }

    pub(crate) fn commit(&self, repo: &Repo, params: &GitCommitParams) -> Result<GitCommitResult> {
        commit::detail(&repo.repo, resolve_commit(&repo.repo, &params.id)?)
    }

    pub(crate) fn commit_diff(
        &self,
        repo: &Repo,
        params: &GitCommitDiffParams,
    ) -> Result<GitCommitDiffResult> {
        let old_path = params.old_path.as_deref().map(repo_path).transpose()?;
        file_diff::diff(
            &repo.repo,
            parse_id(&repo.repo, &params.id)?,
            repo_path(&params.path)?,
            old_path,
        )
    }

    /// Returns the cached value for `key` when `fresh` accepts it, else builds a new one without
    /// holding the cache lock, since a first walk can take a while.
    fn cached<T>(
        &self,
        cache: &Mutex<Lru<T>>,
        key: String,
        fresh: impl Fn(&T) -> bool,
        build: impl FnOnce() -> Result<T>,
    ) -> Result<Arc<Mutex<T>>> {
        let existing = lock(cache).get(&key);
        if let Some(value) = existing
            && fresh(&lock(&value))
        {
            return Ok(value);
        }
        let value = build()?;
        Ok(lock(cache).insert(key, value))
    }

    /// Whether the caller should start a sweeper; only one runs at a time.
    pub(crate) fn start_sweeper(&self) -> bool {
        !self.sweeping.swap(true, Ordering::AcqRel)
    }

    /// Drops idle walks; returns whether the sweeper should keep running.
    pub(crate) fn sweep(&self) -> bool {
        let now = Instant::now();
        lock(&self.file_logs).remove_idle(now);
        lock(&self.blames).remove_idle(now);
        lock(&self.staged).remove_idle(now);
        let mut logs = lock(&self.logs);
        logs.remove_idle(now);
        let busy = !logs.slots.is_empty()
            || !lock(&self.file_logs).slots.is_empty()
            || !lock(&self.blames).slots.is_empty()
            || !lock(&self.staged).slots.is_empty();
        if !busy {
            self.sweeping.store(false, Ordering::Release);
        }
        busy
    }
}
