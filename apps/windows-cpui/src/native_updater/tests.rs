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
        "https://github.com/PPBOND/other/releases/download/v0.5.34/Arco-0.5.34-windows-x64-setup.exe",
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
