//! Verify and start the packaged DeskDive over private pipes, without a network fetch.
use super::*;
use arco_agent_api::process::{Process, SpawnSpec, Stdout};
use std::fs;
use tokio::process::Command;

const MAX_BYTES: u64 = 64 << 20;

#[derive(serde::Deserialize)]
struct Release<'a> {
    version: &'a str,
    #[serde(borrow)]
    targets: std::collections::BTreeMap<&'a str, Target<'a>>,
}

#[derive(serde::Deserialize)]
struct Target<'a> {
    archive: &'a str,
    binary: &'a str,
}

fn release() -> Result<(&'static str, &'static str, &'static str)> {
    static MANIFEST: std::sync::LazyLock<Release<'static>> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("releases.json")).expect("DeskDive release manifest")
    });
    let target = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let hashes = MANIFEST
        .targets
        .get(target.as_str())
        .context("No packaged DeskDive for this platform")?;
    Ok((MANIFEST.version, hashes.archive, hashes.binary))
}

fn bundled_archive(program: &Path) -> Result<PathBuf> {
    let bin = program.parent().context("Missing application directory")?;
    #[cfg(windows)]
    return Ok(bin.join("DeskDive.zip"));
    #[cfg(not(windows))]
    {
        let name = "DeskDive.tar.gz";
        let local = bin.join(name);
        if local.is_file() {
            return Ok(local);
        }
        let base = bin.parent().context("Missing package directory")?;
        Ok(base
            .join(if cfg!(target_os = "macos") {
                "Resources"
            } else {
                "share/arco"
            })
            .join(name))
    }
}

async fn verified(path: &Path, digest: &'static str) -> bool {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || valid(&path, digest))
        .await
        .unwrap_or(false)
}

fn valid(path: &Path, digest: &str) -> bool {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES)
    {
        return false;
    }
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    let mut hash = Sha256::new();
    let mut reader = file.take(MAX_BYTES + 1);
    let mut buf = vec![0; 64 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => return faster_hex::hex_string(&hash.finalize()) == digest,
            Ok(n) => hash.update(&buf[..n]),
            Err(_) => return false,
        }
    }
}

#[cfg(unix)]
fn executable_mode(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if fs::metadata(path)?.permissions().mode() & 0o7777 != 0o700 {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

async fn executable(root: &Path) -> Result<PathBuf> {
    let (version, archive_hash, exe_hash) = release()?;
    let dir = root.join("computer-use").join("deskdive").join(version);
    let name = if cfg!(windows) {
        "deskdive.exe"
    } else {
        "deskdive"
    };
    let exe = dir.join(name);
    if verified(&exe, exe_hash).await {
        #[cfg(unix)]
        executable_mode(&exe)?;
        return Ok(exe);
    }
    fs::create_dir_all(&dir).context("Could not create the DeskDive cache")?;
    let temp = tempfile::tempdir_in(&dir).context("Could not stage bundled DeskDive")?;
    // Only extract a private, hash-verified copy. A portable installation
    // may be on a removable volume or be replaced during an update.
    let source = bundled_archive(&std::env::current_exe()?)?;
    let suffix = if cfg!(windows) {
        "DeskDive.zip"
    } else {
        "DeskDive.tar.gz"
    };
    let archive = temp.path().join(suffix);
    let meta = tokio::fs::symlink_metadata(&source)
        .await
        .context("DeskDive is missing. Reinstall Arco or extract the complete portable package.")?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_BYTES,
        "Invalid bundled DeskDive archive"
    );
    tokio::fs::copy(&source, &archive)
        .await
        .context("Could not stage bundled DeskDive")?;
    ensure!(
        verified(&archive, archive_hash).await,
        "DeskDive archive verification failed. Reinstall the complete Arco package."
    );
    #[cfg(windows)]
    let mut tar = {
        let mut tar = Command::new(
            PathBuf::from(std::env::var_os("SystemRoot").context("Missing SystemRoot")?)
                .join("System32/tar.exe"),
        );
        tar.creation_flags(0x08000000);
        tar
    };
    #[cfg(not(windows))]
    let mut tar = Command::new("/usr/bin/tar");
    tar.env_clear();
    #[cfg(windows)]
    tar.env(
        "SystemRoot",
        std::env::var_os("SystemRoot").context("Missing SystemRoot")?,
    );
    #[cfg(unix)]
    tar.env("PATH", "/usr/bin:/bin");
    let status = tar
        .kill_on_drop(true)
        .current_dir(temp.path())
        .args(["-xf", suffix, name])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .status()
        .await
        .context("Could not start system tar to extract DeskDive")?;
    ensure!(
        status.success(),
        "Could not extract DeskDive with system tar"
    );
    let staging = temp.path().join(name);
    ensure!(
        verified(&staging, exe_hash).await,
        "Driver executable verification failed"
    );
    #[cfg(unix)]
    executable_mode(&staging)?;
    fs::rename(staging, &exe).context("Could not install the verified DeskDive")?;
    Ok(exe)
}

pub(super) struct Driver {
    process: std::sync::Arc<Process>,
    _policy: tempfile::TempDir,
    lines: Stdout,
    next: u64,
    broken: bool,
}

impl Driver {
    pub(super) async fn release(&self) -> Result<()> {
        self.process.stop().await?;
        Ok(())
    }

    pub fn closed(&self) -> bool {
        self.broken || self.process.has_exited()
    }
    pub async fn start(root: &Path, review: Review) -> Result<Self> {
        let exe = executable(root).await?;
        let mut spec = SpawnSpec::new(exe);
        let policy = tempfile::tempdir_in(root.join("computer-use"))?;
        let path = policy.path().join("arco.toml");
        tokio::fs::write(&path, approval::policy(review)).await?;
        // Only the local Owner launch can select Unattended. Supplying the
        // flag also prevents attaching to a daemon with different rules.
        spec.cwd = Some(root.join("computer-use"));
        spec.args = vec![
            "mcp".into(),
            "--config".into(),
            path.into_os_string(),
            "--review-policy".into(),
            review.as_str().into(),
        ];
        for key in [
            "SystemRoot",
            "WINDIR",
            "USERPROFILE",
            "HOME",
            "TEMP",
            "TMP",
            "TMPDIR",
            "LANG",
            "LC_ALL",
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "XAUTHORITY",
            "XDG_RUNTIME_DIR",
            "XDG_SESSION_TYPE",
            "XDG_CURRENT_DESKTOP",
            "DBUS_SESSION_BUS_ADDRESS",
            "AT_SPI_BUS_ADDRESS",
            "APPDATA",
            "LOCALAPPDATA",
            "PROGRAMDATA",
            "XDG_DATA_DIRS",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
        ] {
            if let Some(value) = std::env::var_os(key) {
                spec.env.insert(key.into(), value);
            }
        }
        spec.env.insert("DO_NOT_TRACK".into(), "1".into());
        Self::connect(spec, policy).await
    }

    async fn connect(spec: SpawnSpec, policy: tempfile::TempDir) -> Result<Self> {
        let (process, lines) =
            tokio::task::spawn_blocking(move || Process::spawn_isolated(spec)).await??;
        let mut driver = Self {
            process: std::sync::Arc::new(process),
            _policy: policy,
            lines,
            next: 0,
            broken: false,
        };
        let init=driver.request("initialize",json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"arco","version":env!("CARGO_PKG_VERSION")}})).await;
        if init.is_err() {
            let detail = driver.process.exit_detail().await.to_ascii_lowercase();
            if detail.contains("glibc_") {
                bail!("DeskDive needs a newer glibc on this Linux host")
            }
            if detail.contains("desktop unavailable") || detail.contains("os error 5") {
                bail!(
                    "DeskDive could not access the desktop. Open Arco in an unlocked interactive desktop and retry desktop_observe."
                )
            }
            bail!(
                "DeskDive failed to initialize. Check desktop permissions and close any standalone DeskDive owner before retrying desktop_observe."
            )
        }
        driver
            .process
            .send_line(json!({"jsonrpc":"2.0","method":"notifications/initialized"}).to_string())
            .await?;
        Ok(driver)
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next += 1;
        #[derive(serde::Serialize)]
        struct Request<'a> {
            jsonrpc: &'static str,
            id: u64,
            method: &'a str,
            params: Value,
        }
        let message = serde_json::to_string(&Request {
            jsonrpc: "2.0",
            id: self.next,
            method,
            params,
        })?;
        self.process.send_line(message).await?;
        loop {
            let line = self.lines.recv().await.context("DeskDive disconnected")??;
            let mut reply: Value = if line.len() > 128 * 1024 {
                tokio::task::spawn_blocking(move || serde_json::from_str(&line)).await??
            } else {
                serde_json::from_str(&line)?
            };
            if reply.get("method").is_some() || reply["id"] != self.next {
                continue;
            }
            if let Some(code) = reply["error"]["code"].as_i64() {
                // An RPC rejection completes the exchange. Keep the Owner and
                // its pending reviews alive. Raw messages can contain input.
                self.broken = false;
                if reply["error"]["message"].as_str().is_some_and(|message| {
                    message.contains("Protected content window overlaps the selected display")
                }) {
                    bail!(
                        "Protected content on the selected display. Use an unprotected monitor with desktop_observe or wait until the protected window closes."
                    )
                }
                bail!("DeskDive rejected the request (RPC {code})")
            }
            ensure!(reply.get("result").is_some(), "Invalid DeskDive response");
            return Ok(reply["result"].take());
        }
    }

    pub async fn call(&mut self, name: &str, args: Value) -> Result<Value> {
        let mut params = json!({"name":name});
        params["arguments"] = args;
        // A broken pipe or malformed reply can precede the process exit
        // notification. Retire that transport without repeating the action.
        self.broken = true;
        let mut reply = self.request("tools/call", params).await?;
        self.broken = false;
        if let Some(items) = reply["content"].as_array_mut() {
            items.retain(|item| matches!(item["type"].as_str(), Some("image" | "text")));
        }
        Ok(reply)
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        // EOF lets DeskDive release held input and its overlay. The Process
        // watchdog kills a hung worker after its bounded shutdown grace period.
        self.process.close_stdin();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let process = self.process.clone();
            rt.spawn(async move {
                let _ = process.stop().await;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires bundled DeskDive and an idle interactive desktop"]
    async fn computer_owner_reports_review_and_survives_invalid_result_lookup() {
        let root = tempfile::tempdir().unwrap();
        for review in [Review::Standard, Review::Unattended] {
            let mut driver = Driver::start(root.path(), review).await.unwrap();
            let status = driver.call("session_status", json!({})).await.unwrap();
            let data: Value =
                serde_json::from_str(status["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(
                data["supervision"]["review"]["review_policy"],
                review.as_str()
            );
            if review == Review::Unattended {
                assert_eq!(data["supervision"]["review"]["app_scope"], "unrestricted");
            }
            let invalid = driver
                .call("session_status", json!({"get_result":"mcp-2"}))
                .await;
            assert!(invalid.unwrap_err().to_string().contains("-32602"));
            assert!(!driver.closed());
            let again = driver.call("session_status", json!({})).await.unwrap();
            let after: Value =
                serde_json::from_str(again["content"][0]["text"].as_str().unwrap()).unwrap();
            assert!(data["session_id"].is_string());
            assert_eq!(after["session_id"], data["session_id"]);
            driver.process.close_stdin();
            let _ = driver.process.stop().await;
        }
    }

    #[test]
    fn reject_replaced_oversized_or_linked_driver() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("driver");
        let digest = crate::sha256_hex(b"fixture");
        fs::write(&path, b"fixture").unwrap();
        assert!(valid(&path, &digest));
        #[cfg(unix)]
        {
            let alias = dir.path().join("alias");
            std::os::unix::fs::symlink(&path, &alias).unwrap();
            assert!(!valid(&alias, &digest));
            executable_mode(&path).unwrap();
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        fs::write(&path, b"fixturE").unwrap();
        assert!(!valid(&path, &digest));
        fs::File::create(&path)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        assert!(!valid(&path, &digest));
    }
}
