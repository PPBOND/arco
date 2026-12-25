use arco_agent_api::AgentError;
use arco_core::{
    Core,
    updater::{
        GithubReleasesUpdater, RELEASES_PAGE, UPDATER_ENDPOINT, UpdateDriver, UpdateFuture,
        is_newer_version, normalize_version, release_highlights, release_notes, release_url,
    },
};
use arco_proto::rpc::{ErrorCode, ServerEvent, UpdateCheckResult, UpdateInstallResult};
use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

type Result<T> = std::result::Result<T, AgentError>;
type Publish = Arc<dyn Fn(ServerEvent) + Send + Sync>;
type Ready = Arc<dyn Fn(Installer, Step) -> std::result::Result<(), String> + Send + Sync>;
const MAX_MANIFEST: usize = 1024 * 1024;
const MAX_INSTALLER: u64 = 512 * 1024 * 1024;
const PUBKEY: Option<&str> = match option_env!("ARCO_UPDATER_PUBKEY") {
    Some(key) => Some(key),
    None => Some(include_str!("../updater.pub")),
};

fn failure(error: impl std::fmt::Display) -> AgentError {
    AgentError::new(ErrorCode::Internal, error.to_string())
}

#[derive(Clone, Deserialize)]
struct Platform {
    url: String,
    signature: String,
}
#[derive(Deserialize)]
struct Manifest {
    version: String,
    notes: Option<String>,
    pub_date: Option<String>,
    platforms: HashMap<String, Platform>,
}
#[derive(Clone)]
struct Candidate {
    version: String,
    platform: Platform,
    notes: Option<String>,
    date: Option<String>,
}

/// What the window does next with an installer.
pub(crate) enum Step {
    /// It is downloaded and verified. Whoever sits here decides when Arco restarts.
    Ask,
    /// The user of another device agreed to the restart before the download.
    Prepare,
    /// Arco's processes have stopped, so it can start.
    Launch,
}

pub(crate) struct NativeUpdater {
    current: String,
    core: Weak<Core>,
    ready: Ready,
    pending: Mutex<Option<Candidate>>,
    checked: AtomicU64,
    installing: Arc<AtomicBool>,
}
struct Installing(Arc<AtomicBool>);
impl Drop for Installing {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
struct Download {
    path: PathBuf,
    retain: bool,
}
impl Drop for Download {
    fn drop(&mut self) {
        if !self.retain {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(crate) struct Installer {
    _file: File,
    download: Download,
    _installing: Installing,
    publish: Publish,
    bytes: u64,
    core: Weak<Core>,
    ready: Ready,
    runtime: tokio::runtime::Handle,
    prepared: bool,
    agreed: bool,
}
impl Installer {
    pub(crate) fn prepare(self) {
        let runtime = self.runtime.clone();
        runtime.spawn(async move {
            let publish = self.publish.clone();
            let result = async {
                let core = self
                    .core
                    .upgrade()
                    .ok_or_else(|| failure("The desktop core is no longer running"))?;
                progress(
                    &publish,
                    "installing",
                    self.bytes,
                    Some(self.bytes),
                    false,
                    None,
                );
                tokio::time::timeout(Duration::from_secs(8), core.prepare_for_update())
                    .await
                    .map_err(|_| {
                        failure("Managed processes did not stop before the update timeout")
                    })?;
                if self.agreed {
                    core.keep_remote_access()?;
                }
                let ready = self.ready.clone();
                let mut installer = self;
                installer.prepared = true;
                ready(installer, Step::Launch).map_err(failure)
            }
            .await;
            if let Err(error) = result {
                progress(&publish, "error", 0, None, true, Some(error.to_string()));
            }
        });
    }
    pub(crate) fn cancel(self) {
        progress(
            &self.publish,
            "cancelled",
            self.bytes,
            Some(self.bytes),
            true,
            None,
        );
    }
    pub(crate) fn launch(mut self) -> std::result::Result<(), String> {
        if !self.prepared {
            return Err("The update has not completed managed process cleanup".into());
        }
        match crate::shell::launch_installer(&self.download.path) {
            Ok(()) => {
                self.download.retain = true;
                progress(
                    &self.publish,
                    "restarting",
                    self.bytes,
                    Some(self.bytes),
                    true,
                    None,
                );
                Ok(())
            }
            Err(error) => {
                progress(
                    &self.publish,
                    "error",
                    self.bytes,
                    Some(self.bytes),
                    true,
                    Some(error.clone()),
                );
                Err(error)
            }
        }
    }
}

impl NativeUpdater {
    pub(crate) fn new(core: &Arc<Core>, current: &str, ready: Ready) -> Self {
        Self {
            current: current.into(),
            core: Arc::downgrade(core),
            ready,
            pending: Mutex::new(None),
            checked: AtomicU64::new(0),
            installing: Arc::new(AtomicBool::new(false)),
        }
    }
    async fn candidate(&self) -> Result<Option<Candidate>> {
        if let Some(core) = self.core.upgrade() {
            let root = update_directory(core.home.root())?;
            tokio::task::spawn_blocking(move || prune_installers(&root))
                .await
                .map_err(failure)?;
        }
        let key = PUBKEY
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .ok_or_else(|| failure("No updater signing key is configured"))?;
        decode_key(key)?;
        let client = client()?;
        let mut response = client
            .get(UPDATER_ENDPOINT)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(failure)?
            .error_for_status()
            .map_err(failure)?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(failure)? {
            if bytes.len().saturating_add(chunk.len()) > MAX_MANIFEST {
                return Err(failure("The update manifest is too large"));
            }
            bytes.extend_from_slice(&chunk);
        }
        let manifest: Manifest = serde_json::from_slice(&bytes).map_err(failure)?;
        let version = normalize_version(&manifest.version).to_owned();
        if version.is_empty()
            || version.len() > 128
            || !version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
        {
            return Err(failure("The update version is malformed"));
        }
        if !is_newer_version(&self.current, &version) {
            return Ok(None);
        }
        let platform = manifest
            .platforms
            .get("windows-x86_64")
            .cloned()
            .ok_or_else(|| failure("The update has no Windows x64 installer"))?;
        validate_url(&platform.url, &version)?;
        let signature = decode_signature(&platform.signature)?;
        signed_version(signature.trusted_comment(), &version)?;
        let notes = match manifest.notes.as_deref().and_then(release_highlights) {
            Some(notes) => Some(notes),
            None => release_notes(&version).await,
        };
        Ok(Some(Candidate {
            version,
            platform,
            notes,
            date: manifest.pub_date,
        }))
    }
}

impl UpdateDriver for NativeUpdater {
    fn check(&self) -> UpdateFuture<'_, UpdateCheckResult> {
        Box::pin(async move {
            let serial = self.checked.fetch_add(1, Ordering::AcqRel) + 1;
            let result = self.candidate().await;
            if serial == self.checked.load(Ordering::Acquire) {
                *self.pending.lock().unwrap() =
                    result.as_ref().ok().and_then(|candidate| candidate.clone());
            }
            match result {
                Ok(Some(candidate)) => Ok(UpdateCheckResult {
                    current_version: self.current.clone(),
                    latest_version: Some(candidate.version.clone()),
                    available: true,
                    can_auto_install: true,
                    release_url: Some(release_url(&candidate.version)),
                    notes: candidate.notes,
                    published_at: candidate.date,
                }),
                Ok(None) => Ok(UpdateCheckResult {
                    current_version: self.current.clone(),
                    latest_version: Some(self.current.clone()),
                    available: false,
                    can_auto_install: false,
                    release_url: Some(RELEASES_PAGE.into()),
                    notes: None,
                    published_at: None,
                }),
                Err(_) => GithubReleasesUpdater.check().await,
            }
        })
    }
    fn install(&self, publish: Publish, agreed: bool) -> UpdateFuture<'_, UpdateInstallResult> {
        Box::pin(async move {
            if self
                .installing
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "An update installation is already in progress",
                ));
            }
            let guard = Installing(self.installing.clone());
            let cached = self.pending.lock().unwrap().take();
            let candidate = match cached {
                Some(candidate) => Some(candidate),
                None => self.candidate().await.ok().flatten(),
            };
            let Some(candidate) = candidate else {
                return GithubReleasesUpdater.install(publish, agreed).await;
            };
            let launch = Launch {
                core: self.core.clone(),
                ready: self.ready.clone(),
                runtime: tokio::runtime::Handle::current(),
                agreed,
            };
            progress(&publish, "downloading", 0, None, false, None);
            tokio::spawn(async move {
                let result = prepare_download(launch, candidate, guard, publish.clone()).await;
                if let Err(error) = result {
                    progress(&publish, "error", 0, None, true, Some(error.to_string()));
                }
            });
            Ok(UpdateInstallResult {
                restarting: true,
                opened_external: false,
            })
        })
    }
}
async fn prepare_download(
    launch: Launch,
    candidate: Candidate,
    guard: Installing,
    publish: Publish,
) -> Result<()> {
    let core = launch
        .core
        .upgrade()
        .ok_or_else(|| failure("The desktop core is no longer running"))?;
    let root = update_directory(core.home.root())?;
    let path = root.join(format!("{}.exe", uuid::Uuid::new_v4()));
    let created = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(failure)?;
    let download = Download {
        path: path.clone(),
        retain: false,
    };
    let mut output = std::io::BufWriter::with_capacity(128 * 1024, created);
    let bytes = stream_download(&candidate, &mut output, &publish).await?;
    let verify_publish = publish.clone();
    let ready = launch.ready.clone();
    let step = if launch.agreed {
        Step::Prepare
    } else {
        Step::Ask
    };
    let installer = tokio::task::spawn_blocking(move || {
        output.flush().map_err(failure)?;
        output.get_ref().sync_all().map_err(failure)?;
        drop(output);
        verify_installer(download, candidate, guard, verify_publish, bytes, launch)
    })
    .await
    .map_err(failure)??;
    ready(installer, step).map_err(failure)
}
async fn stream_download(
    candidate: &Candidate,
    output: &mut impl Write,
    publish: &Publish,
) -> Result<u64> {
    let mut response = client()?
        .get(&candidate.platform.url)
        .timeout(Duration::from_secs(15 * 60))
        .send()
        .await
        .map_err(failure)?
        .error_for_status()
        .map_err(failure)?;
    let total = response.content_length();
    if total.is_some_and(|total| total > MAX_INSTALLER) {
        return Err(failure("The update installer is too large"));
    }
    let mut bytes = 0u64;
    let mut emitted = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(failure)? {
        bytes = bytes
            .checked_add(chunk.len() as u64)
            .filter(|bytes| *bytes <= MAX_INSTALLER)
            .ok_or_else(|| failure("The update installer is too large"))?;
        output.write_all(&chunk).map_err(failure)?;
        if bytes.saturating_sub(emitted) >= 131_072 {
            emitted = bytes;
            progress(publish, "downloading", bytes, total, false, None);
        }
    }
    if bytes == 0 || total.is_some_and(|total| total != bytes) {
        return Err(failure("The update installer download is incomplete"));
    }
    Ok(bytes)
}

struct Launch {
    core: Weak<Core>,
    ready: Ready,
    runtime: tokio::runtime::Handle,
    agreed: bool,
}

fn progress(
    publish: &Publish,
    stage: &str,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    done: bool,
    error: Option<String>,
) {
    publish(ServerEvent::UpdateProgress {
        stage: stage.into(),
        downloaded_bytes,
        total_bytes,
        done,
        error,
    });
}

#[path = "native_updater/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "native_updater/distribution.rs"]
mod distribution;
use distribution::*;
