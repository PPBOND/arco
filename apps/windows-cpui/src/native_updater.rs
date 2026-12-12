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
type Ready = Arc<dyn Fn(Installer, bool) -> std::result::Result<(), String> + Send + Sync>;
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
                let ready = self.ready.clone();
                let mut installer = self;
                installer.prepared = true;
                ready(installer, true).map_err(failure)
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
    fn install(&self, publish: Publish) -> UpdateFuture<'_, UpdateInstallResult> {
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
                return GithubReleasesUpdater.install(publish).await;
            };
            let core = self.core.clone();
            let ready = self.ready.clone();
            progress(&publish, "downloading", 0, None, false, None);
            tokio::spawn(async move {
                let result = async {
                    let core = core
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
                    let mut output = created;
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
                            progress(&publish, "downloading", bytes, total, false, None);
                        }
                    }
                    if bytes == 0 || total.is_some_and(|total| total != bytes) {
                        return Err(failure("The update installer download is incomplete"));
                    }
                    output.flush().map_err(failure)?;
                    output.sync_all().map_err(failure)?;
                    drop(output);
                    let verify_publish = publish.clone();
                    let launch = Launch {
                        core: Arc::downgrade(&core),
                        ready: ready.clone(),
                        runtime: tokio::runtime::Handle::current(),
                    };
                    let installer = tokio::task::spawn_blocking(move || {
                        verify_installer(download, candidate, guard, verify_publish, bytes, launch)
                    })
                    .await
                    .map_err(failure)??;
                    ready(installer, false).map_err(failure)
                }
                .await;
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

fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent("Arco native updater")
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 || attempt.url().scheme() != "https" {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(failure)
}
fn update_directory(home: &Path) -> Result<PathBuf> {
    use std::os::windows::fs::MetadataExt;
    let mut path = home.to_owned();
    for name in ["updates", "native"] {
        path.push(name);
        fs::create_dir_all(&path).map_err(failure)?;
        let metadata = fs::symlink_metadata(&path).map_err(failure)?;
        if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 {
            return Err(failure(
                "The native update directory is not an ordinary data directory",
            ));
        }
    }
    Ok(path)
}
fn prune_installers(root: &Path) {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.take(128).flatten() {
        let name = entry.file_name();
        let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".exe")) else {
            continue;
        };
        if uuid::Uuid::parse_str(stem).is_err() {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !metadata.is_file()
            || metadata.file_attributes() & 0x400 != 0
            || !metadata
                .modified()
                .ok()
                .and_then(|time| time.elapsed().ok())
                .is_some_and(|age| age >= Duration::from_secs(24 * 60 * 60))
        {
            continue;
        }
        // Exclusive delete-on-close cannot remove a running mapped executable or another open lease.
        let _ = OpenOptions::new()
            .read(true)
            .access_mode(0x10000)
            .share_mode(0)
            .custom_flags(0x04000000 | 0x00200000)
            .open(entry.path());
    }
}
fn validate_url(url: &str, version: &str) -> Result<()> {
    let repo = UPDATER_ENDPOINT
        .strip_suffix("/releases/latest/download/latest.json")
        .ok_or_else(|| failure("The updater repository is not configured"))?;
    if !installer_filenames(version)
        .iter()
        .any(|file| url == format!("{repo}/releases/download/v{version}/{file}"))
    {
        return Err(failure(
            "The update URL does not name this repository's Windows x64 release installer",
        ));
    }
    Ok(())
}
fn installer_filenames(version: &str) -> [String; 3] {
    [
        format!("Arco_{version}_x64-setup.exe"),
        format!("arco-desktop_{version}_x64-setup.exe"),
        format!("Arco-{version}-windows-x64-setup.exe"),
    ]
}
fn decode_key(encoded: &str) -> Result<PublicKey> {
    let decoded = STANDARD.decode(encoded.trim()).map_err(failure)?;
    PublicKey::decode(std::str::from_utf8(&decoded).map_err(failure)?).map_err(failure)
}
fn decode_signature(encoded: &str) -> Result<Signature> {
    let decoded = STANDARD.decode(encoded.trim()).map_err(failure)?;
    Signature::decode(std::str::from_utf8(&decoded).map_err(failure)?).map_err(failure)
}
fn signed_version(comment: &str, version: &str) -> Result<()> {
    let fields = comment.split('\t').collect::<Vec<_>>();
    let versions = fields
        .iter()
        .filter_map(|field| field.strip_prefix("version:"))
        .collect::<Vec<_>>();
    if versions.len() > 1 {
        return Err(failure(
            "The installer signature has ambiguous release version metadata",
        ));
    }
    if let Some(signed) = versions.first() {
        if normalize_version(signed) == normalize_version(version) {
            return Ok(());
        }
        return Err(failure(
            "The signed installer version differs from the update manifest",
        ));
    }
    let files = fields
        .iter()
        .filter_map(|field| field.strip_prefix("file:"))
        .collect::<Vec<_>>();
    if files.len() != 1 {
        return Err(failure(
            "The installer signature does not name one Windows release file",
        ));
    }
    let file = files.first().copied();
    let names = installer_filenames(version);
    if file.is_some_and(|file| names.iter().any(|name| file == name)) {
        Ok(())
    } else {
        Err(failure(
            "The installer signature does not bind the announced Windows release version",
        ))
    }
}
struct Launch {
    core: Weak<Core>,
    ready: Ready,
    runtime: tokio::runtime::Handle,
}
fn verify_installer(
    download: Download,
    candidate: Candidate,
    guard: Installing,
    publish: Publish,
    bytes: u64,
    launch: Launch,
) -> Result<Installer> {
    use std::os::windows::fs::OpenOptionsExt;
    let key = decode_key(PUBKEY.ok_or_else(|| failure("No updater signing key is configured"))?)?;
    let signature = decode_signature(&candidate.platform.signature)?;
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&download.path)
        .map_err(failure)?;
    let mut magic = [0; 2];
    file.read_exact(&mut magic).map_err(failure)?;
    if magic != *b"MZ" {
        return Err(failure("The signed update is not a Windows installer"));
    }
    file.seek(SeekFrom::Start(0)).map_err(failure)?;
    let mut verifier = key.verify_stream(&signature).map_err(failure)?;
    let mut buffer = [0; 65_536];
    let mut read = 0u64;
    loop {
        let count = file.read(&mut buffer).map_err(failure)?;
        if count == 0 {
            break;
        }
        read += count as u64;
        if read > MAX_INSTALLER {
            return Err(failure("The update installer is too large"));
        }
        verifier.update(&buffer[..count]);
    }
    if read != bytes {
        return Err(failure("The downloaded update changed before verification"));
    }
    verifier.finalize().map_err(failure)?;
    signed_version(signature.trusted_comment(), &candidate.version)?;
    Ok(Installer {
        _file: file,
        download,
        _installing: guard,
        publish,
        bytes,
        core: launch.core,
        ready: launch.ready,
        runtime: launch.runtime,
        prepared: false,
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn updater_accepts_only_the_exact_repository_windows_release_asset() {
        let repo = UPDATER_ENDPOINT
            .strip_suffix("/releases/latest/download/latest.json")
            .unwrap();
        assert!(
            validate_url(
                &format!("{repo}/releases/download/v0.5.34/Arco-0.5.34-windows-x64-setup.exe"),
                "0.5.34"
            )
            .is_ok()
        );
        assert!(
            validate_url(
                &format!("{repo}/releases/download/v0.5.34/Arco_0.5.34_x64-setup.exe"),
                "0.5.34"
            )
            .is_ok()
        );
        for url in [
            "http://github.com/PPBOND/arco/releases/download/v0.5.34/Arco-0.5.34-windows-x64-setup.exe",
            "https://github.com/PPBOND/verre/releases/download/v0.5.34/Arco-0.5.34-windows-x64-setup.exe",
            "https://example.com/Arco-0.5.34-windows-x64-setup.exe",
            "https://github.com/PPBOND/arco/releases/download/v0.5.33/Arco-0.5.33-windows-x64-setup.exe",
            "https://github.com/PPBOND/arco/releases/download/v0.5.34/installer.exe",
        ] {
            assert!(validate_url(url, "0.5.34").is_err());
        }
    }
    #[test]
    fn signed_metadata_binds_the_installer_to_the_announced_version() {
        assert!(signed_version("timestamp:1\tfile:Arco_0.5.34_x64-setup.exe", "0.5.34").is_ok());
        assert!(signed_version("timestamp:1\tfile:any\tversion:v0.5.34", "0.5.34").is_ok());
        assert!(signed_version("timestamp:1\tfile:Arco_0.5.33_x64-setup.exe", "0.5.34").is_err());
        assert!(
            signed_version(
                "timestamp:1\tfile:Arco_0.5.34_x64-setup.exe\tversion:0.5.33",
                "0.5.34"
            )
            .is_err()
        );
        assert!(signed_version("timestamp:1\tfile:installer.exe", "0.5.34").is_err());
    }
    #[test]
    #[ignore = "requires the signed Windows release directory"]
    fn signed_windows_release_matches_the_embedded_key_and_rejects_tampering() {
        let dir = PathBuf::from(std::env::var_os("ARCO_SIGNED_RELEASE_DIR").unwrap());
        let manifest: Manifest =
            serde_json::from_slice(&fs::read(dir.join("latest.json")).unwrap()).unwrap();
        let version = env!("CARGO_PKG_VERSION");
        assert_eq!(normalize_version(&manifest.version), version);
        let platform = &manifest.platforms["windows-x86_64"];
        validate_url(&platform.url, version).unwrap();
        let name = platform.url.rsplit('/').next().unwrap();
        let detached = fs::read_to_string(dir.join(format!("{name}.sig"))).unwrap();
        assert_eq!(detached.trim(), platform.signature);
        let signature = decode_signature(&platform.signature).unwrap();
        signed_version(signature.trusted_comment(), version).unwrap();
        assert!(signed_version(signature.trusted_comment(), "99.99.99").is_err());
        let key = decode_key(PUBKEY.unwrap()).unwrap();
        let mut bytes = fs::read(dir.join(name)).unwrap();
        assert!(bytes.starts_with(b"MZ"));
        let verifies = |bytes: &[u8]| {
            let mut verifier = key.verify_stream(&signature).unwrap();
            for chunk in bytes.chunks(65536) {
                verifier.update(chunk);
            }
            verifier.finalize().is_ok()
        };
        assert!(verifies(&bytes));
        let index = bytes.len() / 2;
        bytes[index] ^= 1;
        assert!(!verifies(&bytes));
    }
    #[test]
    fn installation_lock_is_released_when_the_owned_operation_ends() {
        let installing = Arc::new(AtomicBool::new(true));
        drop(Installing(installing.clone()));
        assert!(!installing.load(Ordering::Acquire));
    }
    #[test]
    fn tauri_encoded_signatures_verify_the_entire_stream_and_reject_changed_bytes() {
        let public = "untrusted comment: minisign public key E7620F1842B4E81F\nRWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
        let signed = "untrusted comment: signature from minisign secret key\nRUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\ntrusted comment: timestamp:1633700835\tfile:test\tprehashed\nwLMDjy9FLAuxZ3q4NlEvkgtyhrr0gtTu6KC4KBJdITbbOeAi1zBIYo0v4iTgt8jJpIidRJnp94ABQkJAgAooBQ==";
        let key = decode_key(&STANDARD.encode(public)).unwrap();
        let signature = decode_signature(&STANDARD.encode(signed)).unwrap();
        let mut verifier = key.verify_stream(&signature).unwrap();
        verifier.update(b"te");
        verifier.update(b"st");
        assert!(verifier.finalize().is_ok());
        let mut verifier = key.verify_stream(&signature).unwrap();
        verifier.update(b"tesT");
        assert!(verifier.finalize().is_err());
        assert!(signed_version(signature.trusted_comment(), "0.5.34").is_err());
    }
    #[test]
    fn successful_handoff_keeps_the_installer_and_cancelled_downloads_remove_it() {
        let root = std::env::temp_dir().join(format!("arco-update-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let path = root.join("candidate.exe");
        fs::write(&path, b"MZ").unwrap();
        drop(Download {
            path: path.clone(),
            retain: false,
        });
        assert!(!path.exists());
        fs::write(&path, b"MZ").unwrap();
        drop(Download {
            path: path.clone(),
            retain: true,
        });
        assert!(path.exists());
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }
    #[test]
    fn cache_cleanup_skips_active_leases_recent_downloads_and_foreign_names() {
        use std::os::windows::fs::OpenOptionsExt;
        let root =
            std::env::temp_dir().join(format!("arco-update-prune-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let old = root.join(format!("{}.exe", uuid::Uuid::new_v4()));
        let locked = root.join(format!("{}.exe", uuid::Uuid::new_v4()));
        let recent = root.join(format!("{}.exe", uuid::Uuid::new_v4()));
        let foreign = root.join("keep.exe");
        let time = std::time::SystemTime::now()
            .checked_sub(Duration::from_secs(48 * 60 * 60))
            .unwrap();
        for path in [&old, &locked, &foreign] {
            let mut file = File::create(path).unwrap();
            file.write_all(b"MZ").unwrap();
            file.set_times(fs::FileTimes::new().set_modified(time))
                .unwrap();
        }
        fs::write(&recent, b"MZ").unwrap();
        let lease = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&locked)
            .unwrap();
        prune_installers(&root);
        assert!(!old.exists());
        assert!(locked.exists());
        assert!(recent.exists());
        assert!(foreign.exists());
        drop(lease);
        for path in [locked, recent, foreign] {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }
}
