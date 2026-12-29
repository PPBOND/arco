use super::*;

#[tokio::test]
#[ignore = "downloads the public Windows release into a temporary home without launching it"]
async fn live_signed_update_download_reaches_confirmation_and_cancels_cleanly() {
    let folder = tempfile::tempdir().unwrap();
    let home = Home::open(folder.path().join("arco"), folder.path().to_owned()).unwrap();
    let core = Core::new(home, arco_core::registry::Registry::default());
    let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
    let updater = NativeUpdater::new(
        &core,
        "1.1.18",
        Arc::new(move |installer, step| {
            assert!(matches!(step, Step::Ask));
            send.send(installer).map_err(|_| "closed".to_string())
        }),
    );
    let result = updater.check().await.unwrap();
    assert!(
        result.available && result.can_auto_install,
        "no signed update"
    );
    let latest = result.latest_version.as_deref().unwrap();
    let current = NativeUpdater::new(&core, latest, Arc::new(|_, _| unreachable!()));
    let same = current.check().await.unwrap();
    assert!(!same.available && !same.can_auto_install);
    println!("1.1.18 detects {latest}, {latest} reports up to date");
    let (events, mut progress) = tokio::sync::mpsc::unbounded_channel();
    updater
        .install(
            Arc::new(move |e| {
                let _ = events.send(e);
            }),
            false,
        )
        .await
        .unwrap();
    let installer = loop {
        tokio::select! {
            Some(installer) = receive.recv() => break installer,
            Some(event) = progress.recv() => {
                if let ServerEvent::UpdateProgress {error: Some(message), ..} = event {
                    panic!("download failed: {message}");
                }
            }
            _ = tokio::time::sleep(Duration::from_secs(90)) => panic!("no download progress"),
        }
    };
    let path = installer.download.path.clone();
    assert!(installer.bytes > 0 && path.is_file());
    println!(
        "Verified {:?}, {} bytes",
        result.latest_version, installer.bytes
    );
    installer.cancel();
    assert!(!path.exists());
    assert!(!updater.installing.load(Ordering::Acquire));
}

fn candidate(version: &str) -> Candidate {
    Candidate {
        version: version.into(),
        platform: Platform {
            url: String::new(),
            signature: String::new(),
        },
    }
}

#[tokio::test]
async fn interrupted_transfers_restart_from_zero_once_but_rejections_do_not_retry() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    for (first, second, expected) in [
        (
            "200 OK\r\nContent-Length: 100\r\n\r\nMZpartial data",
            Some("200 OK\r\n\r\nMZok"),
            None,
        ),
        (
            "503 Unavailable\r\n\r\n",
            Some("503 Unavailable\r\n\r\n"),
            Some("after retry"),
        ),
        ("404 Not Found\r\n\r\n", None, Some("404")),
        ("206 Partial Content\r\n\r\nMZ", None, Some("206")),
        (
            "200 OK\r\nContent-Length: 536870913\r\n\r\n",
            None,
            Some("too large"),
        ),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/setup.exe", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for (n, reply) in std::iter::once(first).chain(second).enumerate() {
                let (stream, _) = listener.accept().await.unwrap();
                let mut io = tokio::io::BufReader::new(stream);
                let mut line = String::new();
                io.read_line(&mut line).await.unwrap();
                assert!(line.starts_with("GET /setup.exe"));
                assert_eq!(line.contains("?retry="), n == 1);
                loop {
                    line.clear();
                    assert_ne!(io.read_line(&mut line).await.unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                }
                io.get_mut()
                    .write_all(format!("HTTP/1.1 {reply}").as_bytes())
                    .await
                    .unwrap();
            }
        });
        let mut out = std::io::BufWriter::new(tempfile::tempfile().unwrap());
        let publish: Publish = Arc::new(|_| {});
        let result = download_installer(&http, &url, &mut out, &publish).await;
        if let Some(reason) = expected {
            assert!(result.unwrap_err().to_string().contains(reason));
        } else {
            assert_eq!(result.unwrap(), 4);
            out.rewind().unwrap();
            let mut bytes = Vec::new();
            out.get_mut().read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes, b"MZok");
        }
        tokio::time::timeout(Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
    }
}

#[test]
fn a_late_check_cannot_replace_or_clear_a_newer_installer() {
    let mut pending = Pending::default();
    let old = pending.begin();
    let new = pending.begin();
    pending.finish(new, Some(candidate("2.0.0")));
    pending.finish(old, Some(candidate("1.0.0")));
    pending.finish(old, None);
    assert_eq!(pending.candidate.as_ref().unwrap().version, "2.0.0");
    pending.finish(new, None);
    assert!(pending.candidate.is_none());
}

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
#[tokio::test]
async fn installation_lock_is_released_when_the_owned_operation_ends() {
    // A cached installer and a stopped core fail before any network or disk access.
    let updater = NativeUpdater {
        current: String::new(),
        core: Weak::new(),
        ready: Arc::new(|_, _| unreachable!()),
        pending: Mutex::new(Pending {
            candidate: Some(candidate("2.0.0")),
            ..Pending::default()
        }),
        installing: Arc::default(),
    };
    let busy = updater.installing.clone();
    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
    let publish: Publish = Arc::new(move |event| {
        if let ServerEvent::UpdateProgress { stage, .. } = event {
            sender.send((stage, busy.load(Ordering::Acquire))).unwrap();
        }
    });
    updater.install(publish, false).await.unwrap();
    assert_eq!(events.recv().await, Some(("downloading".to_owned(), true)));
    assert_eq!(events.recv().await, Some(("error".to_owned(), true)));
    assert!(events.recv().await.is_none());
    assert!(!updater.installing.load(Ordering::Acquire));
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
/// A paired device asked for the update, and remote access would come back with the restart.
#[test]
fn remote_access_does_not_come_back_without_the_restart() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("arco");
    fs::create_dir(&root).unwrap();
    let on = serde_json::json!({"remote": {"enabled": true}});
    fs::write(root.join("state.json"), on.to_string()).unwrap();
    let package = folder.path().join("package");
    fs::write(&package, b"MZ").unwrap();
    let returns = |root: &Path| {
        let state = fs::read(root.join("state.json")).unwrap();
        let state: serde_json::Value = serde_json::from_slice(&state).unwrap();
        state["remoteReturns"] == true
    };
    // Either the window is gone, or Windows does not start the installer.
    let left = [false, true].map(|window| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let home = Home::open(root.clone(), folder.path().to_owned()).unwrap();
        let core =
            runtime.block_on(async { Core::new(home, arco_core::registry::Registry::default()) });
        let (events, told) = std::sync::mpsc::channel();
        let busy = Arc::new(AtomicBool::new(true));
        let installer = Installer {
            _file: File::open(&package).unwrap(),
            download: Download {
                path: root.join("missing.exe"),
                retain: false,
            },
            installing: Arc::new(Installing(busy.clone())),
            publish: Arc::new(move |event| {
                drop(events.send((event, busy.load(Ordering::Acquire))))
            }),
            bytes: 2,
            core: Arc::downgrade(&core),
            runtime: runtime.handle().clone(),
            prepared: false,
            agreed: true,
            remote: None,
        };
        let installers = installer.prepare();
        if window {
            let installer = runtime.block_on(async {
                tokio::task::spawn_blocking(move || {
                    installers.recv_timeout(Duration::from_secs(20))
                })
                .await
                .unwrap()
                .unwrap()
                .unwrap()
            });
            assert!(returns(&root));
            drop(core);
            runtime.shutdown_timeout(Duration::from_secs(5));
            assert!(installer.launch().is_err());
        } else {
            drop(installers);
            let failure = runtime.block_on(async {
                tokio::task::spawn_blocking(move || {
                    std::iter::from_fn(|| told.recv_timeout(Duration::from_secs(20)).ok()).find_map(
                        |(event, busy)| match event {
                            ServerEvent::UpdateProgress { error, .. } => {
                                error.map(|error| (error, busy))
                            }
                            _ => None,
                        },
                    )
                })
                .await
                .unwrap()
            });
            assert_eq!(
                failure,
                Some(("The desktop window is no longer available".to_owned(), true))
            );
        }
        returns(&root)
    });
    assert_eq!(left, [false, false]);
}
