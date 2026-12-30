//! Managed Windows installation. Discovery never downloads or runs a program.
use super::{HarnessAction, known_magpie_version, newer, registry_document};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{ErrorKind, Read},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::{NamedTempFile, TempPath};
use tokio::io::AsyncWriteExt;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_DELETE_ON_CLOSE, FILE_SHARE_READ,
};

const MAX: u64 = 128 * 1024 * 1024;
pub(super) const PINNED_VERSION: &str = "0.6.2";
pub(super) const PINNED_DIGEST: &str =
    "b58c976654c175832708f94ca7739b3b8ae8dea6b4172d37f2de34dae8180725";
const PINNED_SIZE: u64 = 31_095_808;
const EXE: &str = "arco-magpie.exe";
const REPO: &str = "PPBOND/magpie-harness";

pub(crate) fn program() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("Programs/ArcoMagpie").join(EXE))
}

fn stable(version: &str) -> bool {
    version.split('.').count() == 3
        && version
            .split('.')
            .all(|part| part.bytes().all(|b| b.is_ascii_digit()) && part.parse::<u64>().is_ok())
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: String,
    digest: String,
}

struct Asset {
    receipt: Receipt,
    size: u64,
}

impl Asset {
    fn parse(doc: &serde_json::Value) -> Result<Self> {
        ensure!(
            doc["draft"] == false && doc["prerelease"] == false,
            "Expected a stable Magpie release"
        );
        let version = doc["tag_name"]
            .as_str()
            .and_then(|v| v.strip_prefix('v'))
            .filter(|v| stable(v))
            .context("Invalid Magpie version")?;
        let mut entries = doc["assets"]
            .as_array()
            .context("Missing release assets")?
            .iter()
            .filter(|a| a["name"] == EXE);
        let exe = entries
            .next()
            .context("Missing Windows x64 Magpie executable")?;
        ensure!(entries.next().is_none(), "Multiple Magpie executables");
        let digest = exe["digest"]
            .as_str()
            .and_then(|s| s.strip_prefix("sha256:"))
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .context("Missing Magpie SHA-256")?
            .to_ascii_lowercase();
        let size = exe["size"]
            .as_u64()
            .filter(|n| (1..=MAX).contains(n))
            .context("Invalid Magpie download size")?;
        ensure!(
            known_magpie_version(&digest).is_none_or(|known| known == version),
            "Magpie version does not match its executable"
        );
        Ok(Self {
            receipt: Receipt {
                version: version.into(),
                digest,
            },
            size,
        })
    }

    fn select(doc: Option<&serde_json::Value>, current: Option<&str>) -> Result<Self> {
        if let Some(doc) = doc {
            let asset = Self::parse(doc)?;
            if newer(&asset.receipt.version, PINNED_VERSION) {
                return Ok(asset);
            }
        } else {
            // A rate-limited API must not make an unverified update look successful.
            ensure!(
                current.is_none_or(|v| newer(PINNED_VERSION, v)),
                "Cannot verify the latest Magpie release"
            );
        }
        Ok(Self {
            receipt: Receipt {
                version: PINNED_VERSION.into(),
                digest: PINNED_DIGEST.into(),
            },
            size: PINNED_SIZE,
        })
    }

    async fn download(&self, dir: &Path) -> Result<TempPath> {
        let url = format!(
            "https://github.com/{REPO}/releases/download/v{}/{EXE}",
            self.receipt.version
        );
        let response = reqwest::Client::builder()
            .https_only(true)
            .user_agent("Arco")
            .connect_timeout(Duration::from_secs(12))
            .timeout(Duration::from_secs(120))
            .build()?
            .get(url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| e.without_url())?;
        self.stage(dir, response).await
    }

    async fn stage(&self, dir: &Path, mut response: reqwest::Response) -> Result<TempPath> {
        ensure!(
            response.status() == reqwest::StatusCode::OK
                && response.content_length().is_none_or(|n| n == self.size),
            "Unexpected Magpie download response"
        );
        let (file, path) = NamedTempFile::new_in(dir)?.into_parts();
        let mut file = tokio::fs::File::from_std(file);
        let mut bytes = 0;
        while let Some(chunk) = response.chunk().await.map_err(|e| e.without_url())? {
            bytes += chunk.len() as u64;
            ensure!(bytes <= self.size, "Magpie download too large");
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        ensure!(bytes == self.size, "Incomplete Magpie download");
        file.sync_all().await?;
        drop(file);
        let (path, digest) = tokio::task::spawn_blocking(move || {
            let digest = file_digest(&path);
            (path, digest)
        })
        .await?;
        ensure!(
            digest? == self.receipt.digest,
            "Magpie SHA-256 verification failed"
        );
        Ok(path)
    }
}

fn file_digest(path: &Path) -> Result<String> {
    let mut file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    let mut digest = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut bytes = 0;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        ensure!(bytes <= MAX, "Magpie executable too large");
        digest.update(&buf[..n]);
    }
    Ok(faster_hex::hex_string(&digest.finalize()))
}

fn present(path: &Path, limit: u64) -> Result<bool> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        meta.is_file()
            && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && (1..=limit).contains(&meta.len()),
        "Not a regular Magpie file of the expected size"
    );
    Ok(true)
}

#[derive(PartialEq)]
pub(super) struct Current {
    pub(super) version: Option<String>,
    receipt: Option<Receipt>,
}

pub(super) fn current(path: &Path) -> Result<Current> {
    let record = path.with_file_name("release.json");
    let receipt = if present(&record, 4096)? {
        let file = fs::File::open(record)?;
        let receipt: Receipt = serde_json::from_reader(file.take(4097))
            .ok()
            .context("Unrecognized Magpie receipt")?;
        ensure!(
            stable(&receipt.version)
                && receipt.digest.len() == 64
                && receipt.digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid Magpie receipt"
        );
        Some(receipt)
    } else {
        None
    };
    let version = if present(path, MAX)? {
        let hash = file_digest(path)?;
        let known = known_magpie_version(&hash);
        if let Some(saved) = &receipt {
            ensure!(
                saved.digest == hash && known.is_none_or(|v| v == saved.version),
                "Magpie executable and receipt do not match"
            );
            Some(saved.version.clone())
        } else {
            Some(
                known
                    .context("Unrecognized Magpie executable. No files changed.")?
                    .into(),
            )
        }
    } else {
        None
    };
    Ok(Current { version, receipt })
}

fn lock(dir: &Path) -> Result<fs::File> {
    ensure!(
        dir.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "Refusing to change a linked Magpie directory"
    );
    // Multiple Arco profiles share this directory. Windows releases the lock even on exit.
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(dir.join(".arco-install.lock"))
        .context("Cannot lock the Magpie directory for installation")
}

pub(crate) async fn run(action: HarnessAction) -> Result<()> {
    let path = program().context("Missing LocalAppData directory")?;
    apply(&path, action, None).await
}

/// Keep the exact file open across the download. Dropping the handle on
/// failure or cancellation never deletes anything.
#[cfg(feature = "acp")]
pub(crate) struct Previous(fs::File);

#[cfg(feature = "acp")]
impl Previous {
    pub(crate) fn eligible(path: &Path) -> bool {
        path.is_absolute()
            && path.file_name().is_some_and(|name| {
                name.eq_ignore_ascii_case(EXE) || name.eq_ignore_ascii_case("magpie.exe")
            })
    }

    fn open(path: &Path) -> Result<Self> {
        use windows_sys::Win32::Storage::FileSystem::{
            DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        };
        ensure!(Self::eligible(path), "Expected a Magpie executable");
        let file = fs::OpenOptions::new()
            .access_mode(DELETE | FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .context("Cannot lock the old Magpie program for replacement")?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "Expected a regular Magpie executable"
        );
        Ok(Self(file))
    }

    pub(crate) fn remove(self) -> Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
        };
        let info = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: Both the file and the correctly sized disposition record
        // remain live until the synchronous call returns.
        let ok = unsafe {
            SetFileInformationByHandle(
                self.0.as_raw_handle(),
                FileDispositionInfo,
                (&raw const info).cast(),
                std::mem::size_of_val(&info) as u32,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error())
                .context("Updated Magpie but could not remove the old executable");
        }
        Ok(())
    }
}

#[cfg(feature = "acp")]
pub(crate) async fn prepare_switch(selected: &Path, version: &str) -> Result<Previous> {
    let path = program().context("Missing LocalAppData directory")?;
    ensure!(
        crate::files::normalize(selected) != crate::files::normalize(&path),
        "The selected file is already in the managed directory"
    );
    let old = Previous::open(selected)?;
    apply(&path, HarnessAction::Update, Some(version)).await?;
    Ok(old)
}

async fn apply(path: &Path, action: HarnessAction, switch: Option<&str>) -> Result<()> {
    let dir = path.parent().context("Invalid Magpie directory")?;
    if action == HarnessAction::Install || switch.is_some() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let _lock = lock(dir)?;
    let read = || {
        let path = path.to_owned();
        tokio::task::spawn_blocking(move || current(&path))
    };
    let previous = read().await??;
    let installed = previous.version.as_deref();
    match action {
        HarnessAction::Install => ensure!(installed.is_none(), "Magpie is already installed"),
        HarnessAction::Update => ensure!(
            switch.is_some() || installed.is_some(),
            "Magpie has been removed"
        ),
        HarnessAction::Uninstall => {
            ensure!(installed.is_some(), "Magpie has been removed");
            return publish(path, &previous, None);
        }
        _ => anyhow::bail!("Unsupported Magpie action"),
    }
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let latest = registry_document(url).await;
    let asset = if let Some(version) = switch {
        let asset = Asset::parse(&latest.map_err(|err| anyhow::anyhow!("{err}"))?)?;
        ensure!(
            asset.receipt.version == version,
            "Magpie release changed. Check for updates again."
        );
        ensure!(
            installed.is_none_or(|v| !newer(v, version)),
            "A newer managed Magpie is already installed"
        );
        if installed == Some(version) {
            ensure!(
                file_digest(path)? == asset.receipt.digest,
                "Managed Magpie does not match the GitHub release"
            );
            return Ok(());
        }
        asset
    } else {
        Asset::select(latest.ok().as_ref(), installed)?
    };
    if installed.is_some_and(|v| !newer(&asset.receipt.version, v)) {
        return Ok(());
    }
    let download = asset.download(dir).await?;
    ensure!(
        read().await?? == previous,
        "Magpie changed during download. No files replaced."
    );
    publish(path, &previous, Some((download, asset.receipt)))
}

// Commit the executable last. A locked or running EXE must leave the old receipt usable.
fn publish(path: &Path, previous: &Current, update: Option<(TempPath, Receipt)>) -> Result<()> {
    let dir = path.parent().context("Invalid Magpie directory")?;
    let receipt = path.with_file_name("release.json");
    let backup = if previous.receipt.is_some() {
        let backup = NamedTempFile::new_in(dir)?.into_temp_path();
        fs::copy(&receipt, &backup)?;
        Some(backup)
    } else {
        None
    };
    let result = if let Some((download, next)) = update {
        let mut record = NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut record, &next)?;
        record.as_file().sync_all()?;
        if backup.is_some() {
            record.persist(&receipt)?;
        } else {
            record.persist_noclobber(&receipt)?;
        }
        if previous.version.is_some() {
            download.persist(path)
        } else {
            download.persist_noclobber(path)
        }
        .map_err(|e| e.error)
    } else {
        if backup.is_none() {
            return Ok(fs::remove_file(path)?);
        }
        fs::remove_file(&receipt)?;
        fs::remove_file(path)
    };
    if let Err(error) = result {
        if let Some(backup) = backup {
            if let Err(restore) = backup.persist(&receipt) {
                let _ = restore.path.keep();
                return Err(restore.error).context("Failed to restore the Magpie receipt");
            }
        } else {
            fs::remove_file(&receipt)?;
        }
        return Err(error.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(feature = "acp")]
    #[test]
    fn only_a_committed_switch_removes_the_confirmed_program() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join(EXE);
        let other = root.path().join("other.exe");
        fs::write(&old, b"old").unwrap();
        fs::write(&other, b"other").unwrap();
        assert!(Previous::open(&other).is_err());
        let pending = Previous::open(&old).unwrap();
        assert!(fs::rename(&old, root.path().join("moved.exe")).is_err());
        drop(pending);
        assert_eq!(fs::read(&old).unwrap(), b"old");
        Previous::open(&old).unwrap().remove().unwrap();
        assert!(!old.exists() && other.exists());
    }

    #[test]
    fn one_stable_asset_with_an_exact_size_and_digest() {
        let hash = "a".repeat(64);
        let mut doc = json!({"tag_name":"v1.2.3","draft":false,"prerelease":false,
            "assets":[{"name":EXE,"size":52,"digest":format!("sha256:{hash}")}]});
        let asset = Asset::select(Some(&doc), None).unwrap();
        assert_eq!(asset.size, 52);
        assert_eq!(asset.receipt.digest, hash);
        for size in [0, MAX + 1] {
            doc["assets"][0]["size"] = json!(size);
            assert!(Asset::parse(&doc).is_err());
        }
        doc["assets"][0]["size"] = json!(52);
        for digest in ["sha256:bad".into(), format!("sha256:{PINNED_DIGEST}")] {
            doc["assets"][0]["digest"] = json!(digest);
            assert!(Asset::parse(&doc).is_err());
        }
        doc["assets"][0]["digest"] = json!(format!("sha256:{hash}"));
        for tag in ["../x", "v1.2.3-beta", "v1.2", "v1.2.3/other"] {
            doc["tag_name"] = json!(tag);
            assert!(Asset::parse(&doc).is_err());
        }
        doc["tag_name"] = json!("v1.2.3");
        doc["prerelease"] = json!(true);
        assert!(Asset::parse(&doc).is_err());
        doc["prerelease"] = json!(false);
        let other = doc["assets"][0].clone();
        doc["assets"].as_array_mut().unwrap().push(other);
        assert!(Asset::parse(&doc).is_err());
    }

    #[test]
    fn fallback_only_installs_or_upgrades() {
        let old = json!({"tag_name":"v0.5.1","draft":false,"prerelease":false,
            "assets":[{"name":EXE,"size":52,"digest":format!("sha256:{}", "b".repeat(64))}]});
        for doc in [None, Some(&old)] {
            let asset = Asset::select(doc, None).unwrap();
            assert_eq!(asset.receipt.version, PINNED_VERSION);
            assert_eq!(asset.receipt.digest, PINNED_DIGEST);
            assert_eq!(asset.size, PINNED_SIZE);
        }
        assert!(Asset::select(None, Some("0.6.0")).is_ok());
        assert!(Asset::select(None, Some(PINNED_VERSION)).is_err());
        assert!(Asset::select(None, Some("1.0.0")).is_err());
    }

    #[tokio::test]
    async fn download_checks_bytes_and_cleans_up_on_error_or_cancellation() {
        use futures_util::stream;
        let dir = tempfile::tempdir().unwrap();
        let asset = Asset {
            size: 3,
            receipt: Receipt {
                version: "1.0.0".into(),
                digest: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
            },
        };
        let response = |body| reqwest::Response::from(axum::http::Response::new(body));
        let stage = |body| asset.stage(dir.path(), response(body));
        let download = stage(reqwest::Body::from("abc")).await.unwrap();
        assert_eq!(fs::read(&download).unwrap(), b"abc");
        drop(download);
        for bytes in ["ab", "abcd", "xyz"] {
            let chunks = stream::iter([std::io::Result::Ok(bytes)]);
            assert!(stage(reqwest::Body::wrap_stream(chunks)).await.is_err());
        }
        let failure = stream::iter([Err::<&str, _>(std::io::Error::other("disconnected"))]);
        assert!(stage(reqwest::Body::wrap_stream(failure)).await.is_err());
        {
            let waiting = stream::pending::<std::io::Result<&str>>();
            let mut pending = std::pin::pin!(stage(reqwest::Body::wrap_stream(waiting)));
            assert!(futures_util::poll!(pending.as_mut()).is_pending());
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn locked_program_rolls_back_the_receipt_and_preserves_user_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(EXE);
        let record = dir.path().join("release.json");
        let user = dir.path().join("notes.txt");
        fs::write(&user, b"keep").unwrap();
        let _guard = lock(dir.path()).unwrap();
        assert!(lock(dir.path()).is_err());
        let staged = |version: &str, body: &[u8]| {
            let temp = NamedTempFile::new_in(dir.path()).unwrap().into_temp_path();
            fs::write(&temp, body).unwrap();
            let receipt = Receipt {
                version: version.into(),
                digest: file_digest(&temp).unwrap(),
            };
            Some((temp, receipt))
        };
        publish(&path, &current(&path).unwrap(), staged("1.0.0", b"old")).unwrap();
        let previous = current(&path).unwrap();
        let receipt = fs::read(&record).unwrap();
        let busy = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();
        for change in [staged("2.0.0", b"new"), None] {
            assert!(publish(&path, &previous, change).is_err());
            assert_eq!(fs::read(&path).unwrap(), b"old");
            assert_eq!(fs::read(&record).unwrap(), receipt);
        }
        drop(busy);
        publish(&path, &previous, staged("2.0.0", b"new")).unwrap();
        let updated = current(&path).unwrap();
        assert_eq!(updated.version.as_deref(), Some("2.0.0"));
        publish(&path, &updated, None).unwrap();
        assert!(!path.exists() && !record.exists());
        assert_eq!(fs::read(&user).unwrap(), b"keep");
    }

    #[tokio::test]
    async fn unknown_program_is_never_replaced_or_removed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(EXE);
        let record = dir.path().join("release.json");
        fs::write(&record, b"unrelated data").unwrap();
        assert!(current(&file).is_err());
        assert_eq!(fs::read(&record).unwrap(), b"unrelated data");
        fs::remove_file(&record).unwrap();
        fs::write(&file, b"mine").unwrap();
        for op in [
            HarnessAction::Install,
            HarnessAction::Update,
            HarnessAction::Uninstall,
        ] {
            assert!(apply(&file, op, None).await.is_err());
            assert_eq!(fs::read(&file).unwrap(), b"mine");
        }
        let wrong = json!({"version":"1.0.0","digest":"a".repeat(64)}).to_string();
        fs::write(&record, &wrong).unwrap();
        assert!(apply(&file, HarnessAction::Uninstall, None).await.is_err());
        assert_eq!(fs::read(&file).unwrap(), b"mine");
        assert_eq!(fs::read_to_string(record).unwrap(), wrong);
    }
}
