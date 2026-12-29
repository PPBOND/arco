use arco_agent_api::AgentError;
use arco_core::{
    Core,
    home::Home,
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
        atomic::{AtomicBool, Ordering},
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
}
struct Release {
    installer: Candidate,
    notes: Option<String>,
    date: Option<String>,
}

/// What the window does next with an installer.
pub(crate) enum Step {
    /// It is downloaded and verified. Whoever sits here decides when Arco restarts.
    Ask,
    /// The user of another device agreed to the restart before the download.
    Prepare,
}

pub(crate) struct NativeUpdater {
    current: String,
    core: Weak<Core>,
    ready: Ready,
    pending: Mutex<Pending>,
    installing: Arc<AtomicBool>,
}

#[derive(Default)]
struct Pending {
    latest: u64,
    candidate: Option<Candidate>,
}

impl Pending {
    fn begin(&mut self) -> u64 {
        self.latest += 1;
        self.latest
    }

    // Check ownership and replace the cached installer under the same lock.
    fn finish(&mut self, serial: u64, candidate: Option<Candidate>) {
        if serial == self.latest {
            self.candidate = candidate;
        }
    }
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

/// Remote access comes back with the restart that a paired device asked for. Dropped before the
/// installer runs, this takes it back, or an ordinary launch would turn remote access on.
struct RemoteReturn {
    core: Weak<Core>,
    root: PathBuf,
    user_home: PathBuf,
    restarts: bool,
}
impl RemoteReturn {
    fn keep(core: &Arc<Core>) -> Result<Self> {
        core.keep_remote_access()?;
        Ok(Self {
            core: Arc::downgrade(core),
            root: core.home.root().to_owned(),
            user_home: core.home.user_home().to_owned(),
            restarts: false,
        })
    }
}
impl Drop for RemoteReturn {
    fn drop(&mut self) {
        if self.restarts {
            return;
        }
        // The core has stopped and let go of its folder by the time an installer starts.
        let forgotten = match self.core.upgrade() {
            Some(core) => core.home.forget_remote_return(),
            None => Home::open(self.root.clone(), self.user_home.clone())
                .and_then(|home| home.forget_remote_return()),
        };
        if let Err(error) = forgotten {
            eprintln!("The next launch still turns remote access on: {error}");
        }
    }
}

pub(crate) struct Installer {
    _file: File,
    download: Download,
    remote: Option<RemoteReturn>,
    publish: Publish,
    bytes: u64,
    core: Weak<Core>,
    runtime: tokio::runtime::Handle,
    prepared: bool,
    agreed: bool,
    installing: Arc<Installing>,
}

pub(crate) type Preparation = std::sync::mpsc::Receiver<std::result::Result<Installer, String>>;

impl Installer {
    pub(crate) fn prepare(self) -> Preparation {
        let (sender, receiver) = std::sync::mpsc::channel();
        let runtime = self.runtime.clone();
        runtime.spawn(async move {
            // A failed handoff drops the installer before we publish its final event.
            let _guard = self.installing.clone();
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
                let mut installer = self;
                if installer.agreed {
                    installer.remote = Some(RemoteReturn::keep(&core)?);
                }
                installer.prepared = true;
                Ok::<_, AgentError>(installer)
            }
            .await;
            let error = match result {
                Ok(installer) => {
                    if sender.send(Ok(installer)).is_ok() {
                        return;
                    }
                    "The desktop window is no longer available".to_owned()
                }
                Err(error) => {
                    let message = error.to_string();
                    let _ = sender.send(Err(message.clone()));
                    message
                }
            };
            progress(&publish, "error", 0, None, true, Some(error));
        });
        receiver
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
                if let Some(remote) = &mut self.remote {
                    remote.restarts = true;
                }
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
            pending: Mutex::default(),
            installing: Arc::new(AtomicBool::new(false)),
        }
    }
    async fn release(&self) -> Result<Option<Release>> {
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
            .header(reqwest::header::CACHE_CONTROL, "no-cache")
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
        let mut manifest: Manifest = serde_json::from_slice(&bytes).map_err(failure)?;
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
            .remove("windows-x86_64")
            .ok_or_else(|| failure("The update has no Windows x64 installer"))?;
        validate_url(&platform.url, &version)?;
        let signature = decode_signature(&platform.signature)?;
        signed_version(signature.trusted_comment(), &version)?;
        Ok(Some(Release {
            installer: Candidate { version, platform },
            notes: manifest.notes,
            date: manifest.pub_date,
        }))
    }
}

impl UpdateDriver for NativeUpdater {
    fn check(&self) -> UpdateFuture<'_, UpdateCheckResult> {
        Box::pin(async move {
            let serial = self.pending.lock().unwrap().begin();
            let result = self.release().await;
            let Ok(Some(release)) = result else {
                self.pending.lock().unwrap().finish(serial, None);
                if result.is_err() {
                    return GithubReleasesUpdater.check().await;
                }
                return Ok(UpdateCheckResult {
                    current_version: self.current.clone(),
                    latest_version: Some(self.current.clone()),
                    available: false,
                    can_auto_install: false,
                    release_url: Some(RELEASES_PAGE.into()),
                    notes: None,
                    published_at: None,
                });
            };
            let version = release.installer.version.clone();
            let notes = match release.notes.as_deref().and_then(release_highlights) {
                Some(notes) => Some(notes),
                None => release_notes(&version).await,
            };
            self.pending
                .lock()
                .unwrap()
                .finish(serial, Some(release.installer));
            Ok(UpdateCheckResult {
                current_version: self.current.clone(),
                release_url: Some(release_url(&version)),
                latest_version: Some(version),
                available: true,
                can_auto_install: true,
                notes,
                published_at: release.date,
            })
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
            let guard = Arc::new(Installing(self.installing.clone()));
            // A failed transfer or a cancelled prompt can be retried against
            // the same signed metadata. A new check replaces it by serial.
            let cached = self.pending.lock().unwrap().candidate.clone();
            let candidate = match cached {
                Some(candidate) => candidate,
                None => match self.release().await {
                    Ok(Some(release)) => release.installer,
                    _ => return GithubReleasesUpdater.install(publish, agreed).await,
                },
            };
            let launch = Launch {
                core: self.core.clone(),
                ready: self.ready.clone(),
                runtime: tokio::runtime::Handle::current(),
                agreed,
            };
            progress(&publish, "downloading", 0, None, false, None);
            tokio::spawn(async move {
                let result =
                    prepare_download(launch, candidate, guard.clone(), publish.clone()).await;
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
    guard: Arc<Installing>,
    publish: Publish,
) -> Result<()> {
    let core = launch
        .core
        .upgrade()
        .ok_or_else(|| failure("The desktop core is no longer running"))?;
    let root = update_directory(core.home.root())
        .map_err(|e| failure(format!("Update directory: {e}")))?;
    drop(core);
    let path = root.join(format!("{}.exe", uuid::Uuid::new_v4()));
    let created = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(write_failure)?;
    let download = Download {
        path: path.clone(),
        retain: false,
    };
    let mut output = std::io::BufWriter::with_capacity(128 * 1024, created);
    let bytes =
        download_installer(&client()?, &candidate.platform.url, &mut output, &publish).await?;
    let verify_publish = publish.clone();
    let ready = launch.ready.clone();
    let step = if launch.agreed {
        Step::Prepare
    } else {
        Step::Ask
    };
    let installer = tokio::task::spawn_blocking(move || {
        output.flush().map_err(write_failure)?;
        output.get_ref().sync_all().map_err(write_failure)?;
        drop(output);
        verify_installer(download, candidate, guard, verify_publish, bytes, launch)
            .map_err(|e| failure(format!("Update verification failed: {e}")))
    })
    .await
    .map_err(failure)??;
    ready(installer, step).map_err(failure)
}
fn write_failure(error: std::io::Error) -> AgentError {
    failure(format!("Could not write update installer: {error}"))
}

enum TransferError {
    Interrupted(String),
    Failed(AgentError),
}

fn interrupted(error: reqwest::Error) -> TransferError {
    // GitHub redirects to a temporarily signed URL. Do not send it to the UI.
    let reason = if error.is_timeout() {
        "timed out".to_owned()
    } else if error.is_connect() {
        "connection failed".to_owned()
    } else {
        error.without_url().to_string()
    };
    TransferError::Interrupted(reason)
}

async fn download_installer(
    http: &reqwest::Client,
    url: &str,
    output: &mut std::io::BufWriter<File>,
    publish: &Publish,
) -> Result<u64> {
    let mut source = reqwest::Url::parse(url).map_err(failure)?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15 * 60);
    let mut retried = false;
    loop {
        let request = http
            .get(source.clone())
            .header(reqwest::header::CACHE_CONTROL, "no-cache")
            .header(reqwest::header::ACCEPT_ENCODING, "identity");
        let result = tokio::time::timeout_at(deadline, stream_download(request, output, publish))
            .await
            .map_err(|_| failure("Update download timed out"))?;
        match result {
            Ok(bytes) => return Ok(bytes),
            Err(TransferError::Failed(error)) => return Err(error),
            Err(TransferError::Interrupted(reason)) if retried => {
                return Err(failure(format!(
                    "Update download failed after retry: {reason}"
                )));
            }
            Err(TransferError::Interrupted(_)) => {
                retried = true;
                // Never append a second response to a partial executable. Ask
                // the release URL for a fresh redirect, not the expired CDN URL.
                output.rewind().map_err(write_failure)?;
                output.get_ref().set_len(0).map_err(write_failure)?;
                progress(publish, "downloading", 0, None, false, None);
                source
                    .query_pairs_mut()
                    .append_pair("retry", &uuid::Uuid::new_v4().to_string());
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
}

async fn stream_download(
    request: reqwest::RequestBuilder,
    output: &mut impl Write,
    publish: &Publish,
) -> std::result::Result<u64, TransferError> {
    use TransferError::{Failed, Interrupted};
    let mut response = request.send().await.map_err(interrupted)?;
    let status = response.status();
    if status != reqwest::StatusCode::OK {
        let reason = format!("HTTP {status}");
        return Err(
            if status.is_server_error() || matches!(status.as_u16(), 403 | 408 | 618) {
                Interrupted(reason)
            } else {
                Failed(failure(format!("Update download failed: {reason}")))
            },
        );
    }
    let total = response.content_length();
    if total.is_some_and(|total| total > MAX_INSTALLER) {
        return Err(Failed(failure("The update installer is too large")));
    }
    let mut bytes = 0u64;
    let mut emitted = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(interrupted)? {
        bytes = bytes
            .checked_add(chunk.len() as u64)
            .filter(|bytes| *bytes <= MAX_INSTALLER)
            .ok_or_else(|| Failed(failure("The update installer is too large")))?;
        output
            .write_all(&chunk)
            .map_err(|e| Failed(write_failure(e)))?;
        if bytes.saturating_sub(emitted) >= 131_072 {
            emitted = bytes;
            progress(publish, "downloading", bytes, total, false, None);
        }
    }
    if bytes == 0 || total.is_some_and(|total| total != bytes) {
        return Err(Interrupted("incomplete installer".into()));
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
