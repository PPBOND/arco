//! Per-version installs from the official platform package. No shell, install
//! scripts, PATH edits or replacement of an existing installation.
use crate::{bad_request, internal};
use arco_agent_api::{AgentError, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use sha2::{Digest, Sha512};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const REGISTRY: &str = "https://registry.npmjs.org";
const MAX_DOWNLOAD: u64 = 320 * 1024 * 1024;
const MAX_UNPACKED: u64 = 1024 * 1024 * 1024;
fn error(e: impl std::fmt::Display) -> AgentError {
    internal(format!("Codex download: {e}"))
}

fn platform() -> Result<(&'static str, &'static str)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok(("win32-x64", "x86_64-pc-windows-msvc")),
        ("windows", "aarch64") => Ok(("win32-arm64", "aarch64-pc-windows-msvc")),
        ("linux", "x86_64") => Ok(("linux-x64", "x86_64-unknown-linux-musl")),
        ("linux", "aarch64") => Ok(("linux-arm64", "aarch64-unknown-linux-musl")),
        ("macos", "x86_64") => Ok(("darwin-x64", "x86_64-apple-darwin")),
        ("macos", "aarch64") => Ok(("darwin-arm64", "aarch64-apple-darwin")),
        _ => Err(bad_request("No official Codex package for this platform")),
    }
}
pub(super) fn binary(dir: &Path) -> PathBuf {
    dir.join("bin")
        .join(if cfg!(windows) { "codex.exe" } else { "codex" })
}

fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(240))
        .user_agent("Arco-Codex-Manager")
        .build()
        .map_err(error)
}

async fn metadata(http: &reqwest::Client, name: &str) -> Result<Value> {
    let mut response = http
        .get(format!("{REGISTRY}/@openai%2fcodex/{name}"))
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(error)?
        .error_for_status()
        .map_err(error)?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(error)? {
        if bytes.len() + chunk.len() > 1024 * 1024 {
            return Err(error("metadata is too large"));
        }
        bytes.extend_from_slice(&chunk);
    }
    let data: Value = serde_json::from_slice(&bytes).map_err(error)?;
    if data["name"] != "@openai/codex" {
        return Err(error("unexpected package name"));
    }
    Ok(data)
}

pub(super) async fn latest() -> Result<String> {
    let release = metadata(&client()?, "latest").await?;
    let version = release["version"]
        .as_str()
        .filter(|v| super::version(v).is_some())
        .ok_or_else(|| error("invalid release version"))?;
    let suffix = platform()?.0;
    if release["optionalDependencies"][format!("@openai/codex-{suffix}")]
        != format!("npm:@openai/codex@{version}-{suffix}")
    {
        return Err(error("platform package unavailable"));
    }
    Ok(version.to_owned())
}

fn unpack(reader: impl Read, target: &str, dir: &Path) -> Result<()> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(reader));
    let prefix = Path::new("package/vendor").join(target);
    let mut budget = MAX_UNPACKED;
    for (index, item) in archive.entries().map_err(error)?.enumerate() {
        let mut item = item.map_err(error)?;
        if index >= 2048 {
            return Err(error("too many package entries"));
        }
        budget = budget
            .checked_sub(item.size())
            .ok_or_else(|| error("package too large"))?;
        let path = item.path().map_err(error)?;
        let Ok(rel) = path.strip_prefix(&prefix) else {
            continue;
        };
        if item.header().entry_type().is_dir() {
            continue;
        }
        if !item.header().entry_type().is_file()
            || rel
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
            || rel.to_string_lossy().contains([':', '\\'])
        {
            return Err(error("unsafe package entry"));
        }
        let output = dir.join(rel);
        std::fs::create_dir_all(output.parent().unwrap()).map_err(error)?;
        let mut file = std::fs::File::create_new(&output).map_err(error)?;
        std::io::copy(&mut item, &mut file).map_err(error)?;
        #[cfg(unix)]
        if item.header().mode().unwrap_or(0) & 0o111 != 0 {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o755))
                .map_err(error)?;
        }
    }
    if !binary(dir).is_file() {
        return Err(error("Codex executable missing in package"));
    }
    Ok(())
}

pub(super) async fn install(root: PathBuf, version: String) -> Result<PathBuf> {
    if super::version(&version).is_none() {
        return Err(bad_request("Invalid Codex version"));
    }
    let dest = root.join(&version);
    if binary(&dest).is_file()
        && std::fs::read_to_string(dest.join(".arco-version")).is_ok_and(|v| v == version)
    {
        return Ok(binary(&dest));
    }
    let (suffix, target) = platform()?;
    let release = format!("{version}-{suffix}");
    let http = client()?;
    let manifest = metadata(&http, &release).await?;
    let url = format!("{REGISTRY}/@openai/codex/-/codex-{release}.tgz");
    let hash = archive_digest(&manifest, &release, &url)?;
    std::fs::create_dir_all(&root).map_err(error)?;
    let stage = tempfile::tempdir_in(&root).map_err(error)?;
    let path = stage.path().join("archive");
    let mut file = tokio::fs::File::create(&path).await.map_err(error)?;
    let mut digest = Sha512::new();
    let mut bytes = 0;
    let mut response = http
        .get(url)
        .send()
        .await
        .map_err(error)?
        .error_for_status()
        .map_err(error)?;
    use tokio::io::AsyncWriteExt;
    while let Some(chunk) = response.chunk().await.map_err(error)? {
        bytes += chunk.len() as u64;
        if bytes > MAX_DOWNLOAD {
            return Err(error("download too large"));
        }
        digest.update(&chunk);
        file.write_all(&chunk).await.map_err(error)?;
    }
    file.flush().await.map_err(error)?;
    drop(file);
    if digest.finalize()[..] != hash[..] {
        return Err(error("SHA-512 mismatch"));
    }
    tokio::task::spawn_blocking(move || {
        let payload = stage.path().join("payload");
        unpack(
            std::io::BufReader::new(std::fs::File::open(path).map_err(error)?),
            target,
            &payload,
        )?;
        let mut marker = std::fs::File::create_new(payload.join(".arco-version")).map_err(error)?;
        marker.write_all(version.as_bytes()).map_err(error)?;
        drop(marker);
        std::fs::rename(payload, &dest).map_err(error)?;
        Ok(binary(&dest))
    })
    .await
    .map_err(error)?
}

fn archive_digest(manifest: &Value, release: &str, url: &str) -> Result<Vec<u8>> {
    if manifest["version"] != release || manifest["dist"]["tarball"] != url {
        return Err(error("unexpected archive location"));
    }
    manifest["dist"]["integrity"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha512-"))
        .and_then(|s| STANDARD.decode(s).ok())
        .filter(|v| v.len() == 64)
        .ok_or_else(|| error("missing SHA-512 integrity"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "downloads the public platform archive into a temporary directory"]
    async fn verify_official_platform_archive() {
        let root = tempfile::tempdir().unwrap();
        let version = latest().await.unwrap();
        let exe = install(root.path().to_path_buf(), version.clone())
            .await
            .unwrap();
        assert!(exe.is_file());
        println!("Verified official {version} archive, SHA-512 and platform layout");
    }

    #[test]
    fn unpack_keeps_only_native_files_and_rejects_links() {
        for link in [false, true] {
            let mut bytes = Vec::new();
            let gzip = flate2::write::GzEncoder::new(&mut bytes, flate2::Compression::fast());
            let mut archive = tar::Builder::new(gzip);
            let mut header = tar::Header::new_gnu();
            header.set_size(3);
            header.set_mode(0o755);
            header.set_cksum();
            archive
                .append_data(
                    &mut header,
                    format!(
                        "package/vendor/target/bin/{}",
                        if cfg!(windows) { "codex.exe" } else { "codex" }
                    ),
                    &b"bin"[..],
                )
                .unwrap();
            if link {
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_size(0);
                archive
                    .append_link(
                        &mut header,
                        "package/vendor/target/bin/bad",
                        "../../elsewhere",
                    )
                    .unwrap();
            }
            archive.into_inner().unwrap().finish().unwrap();
            let root = tempfile::tempdir().unwrap();
            assert_eq!(unpack(&bytes[..], "target", root.path()).is_ok(), !link);
        }
    }
}
