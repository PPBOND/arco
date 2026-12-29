use super::*;

pub(super) fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent("Arco native updater")
        .connect_timeout(Duration::from_secs(12))
        .read_timeout(Duration::from_secs(45))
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

pub(super) fn update_directory(home: &Path) -> Result<PathBuf> {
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

pub(super) fn prune_installers(root: &Path) {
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

pub(super) fn validate_url(url: &str, version: &str) -> Result<()> {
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

pub(super) fn installer_filenames(version: &str) -> [String; 3] {
    [
        format!("Arco_{version}_x64-setup.exe"),
        format!("arco-desktop_{version}_x64-setup.exe"),
        format!("Arco-{version}-windows-x64-setup.exe"),
    ]
}

pub(super) fn decode_key(encoded: &str) -> Result<PublicKey> {
    let decoded = STANDARD.decode(encoded.trim()).map_err(failure)?;
    PublicKey::decode(std::str::from_utf8(&decoded).map_err(failure)?).map_err(failure)
}

pub(super) fn decode_signature(encoded: &str) -> Result<Signature> {
    let decoded = STANDARD.decode(encoded.trim()).map_err(failure)?;
    Signature::decode(std::str::from_utf8(&decoded).map_err(failure)?).map_err(failure)
}

pub(super) fn signed_version(comment: &str, version: &str) -> Result<()> {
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

pub(super) fn verify_installer(
    download: Download,
    candidate: Candidate,
    guard: Arc<Installing>,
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
        installing: guard,
        publish,
        bytes,
        core: launch.core,
        runtime: launch.runtime,
        prepared: false,
        agreed: launch.agreed,
        remote: None,
    })
}
