use std::{
    ffi::OsString,
    fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use arco_agent_api::Result;
use arco_proto::rpc::{
    CreateWorktreeResult, FilePreviewContent, GitBranchesResult, GitDiffResult, GitFileChange,
    GitStatusResult, OpenExternalParams, OpenTarget, WorkspaceFileResult, WorktreeInfo,
    WorktreesResult,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::{bad_request, files, internal, not_found};

pub(crate) mod branch_card;
pub(crate) mod native;
pub(crate) mod review;
mod turn_changes;
pub(crate) use turn_changes::{apply_turn_changes, repository as repository_state};

#[cfg(target_os = "linux")]
mod system_open;
#[cfg(not(target_os = "linux"))]
use open::that_detached as open_in_system;
#[cfg(target_os = "linux")]
use system_open::open_in_system;

const TEXT_LIMIT: usize = 256 * 1024;
const IMAGE_LIMIT: usize = 4 * 1024 * 1024;
const GIT_TIMEOUT: Duration = Duration::from_secs(5);
const GIT_CHANGE_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone)]
pub(crate) struct Repository {
    root: PathBuf,
}

/// Cache only discovery. Every query opens fresh metadata.
static ROOTS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<PathBuf, PathBuf>>> =
    std::sync::LazyLock::new(Default::default);
const ROOTS_LIMIT: usize = 64;

/// The cached root of `cwd`, if it still holds: the root keeps its `.git` and no directory between
/// `cwd` and the root has gained one of its own (a nested repository or a new worktree).
fn known_root(cwd: &Path) -> Option<PathBuf> {
    let root = ROOTS.lock().unwrap().get(cwd).cloned()?;
    let normal = files::normalize(cwd);
    let valid = normal.starts_with(&root)
        && normal
            .ancestors()
            .take_while(|dir| *dir != root)
            .all(|dir| fs::symlink_metadata(dir.join(".git")).is_err())
        && fs::symlink_metadata(root.join(".git")).is_ok();
    if !valid {
        ROOTS.lock().unwrap().remove(cwd);
    }
    valid.then_some(root)
}

fn remember_root(cwd: &Path, root: &Path) {
    let mut roots = ROOTS.lock().unwrap();
    if roots.len() >= ROOTS_LIMIT {
        roots.clear();
    }
    roots.insert(cwd.to_owned(), root.to_owned());
}

pub async fn git_status(cwd: &Path) -> Result<GitStatusResult> {
    match Repository::discover(cwd).await? {
        Some(repo) => repo.status().await,
        None => Ok(GitStatusResult::default()),
    }
}

pub async fn git_diff(cwd: &Path, rel_path: &str) -> Result<GitDiffResult> {
    relative_path(rel_path)?;
    Repository::discover(cwd)
        .await?
        .ok_or_else(|| bad_request("Workspace is not inside a Git work tree"))?
        .diff(rel_path)
        .await
}

type ImageFormat = (&'static str, &'static [u8]);

#[derive(Clone, Default)]
struct Capture {
    data: Vec<u8>,
    binary: bool,
    truncated: bool,
}

pub(crate) fn relative_path(path: &str) -> Result<PathBuf> {
    let path_buf = Path::new(path);
    if !path_buf
        .components()
        .any(|part| matches!(part, Component::Normal(_)))
        || path_buf
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
        || path.contains('\0')
        || (cfg!(windows) && path.contains(':'))
        || has_git_component(path_buf)
    {
        return Err(bad_request(
            "Expected a file path relative to the repository root",
        ));
    }
    Ok(path_buf
        .components()
        .filter(|part| matches!(part, Component::Normal(_)))
        .collect())
}

fn contained_path(root: &Path, path: &Path) -> Result<PathBuf> {
    let target = root.join(path);
    let mut existing = target.as_path();
    loop {
        match fs::canonicalize(existing) {
            Ok(canonical) => {
                let canonical = files::display_path(canonical);
                if !canonical.starts_with(root) {
                    return Err(bad_request("Path is outside the workspace"));
                }
                let suffix = target.strip_prefix(existing).map_err(internal)?;
                return if suffix.as_os_str().is_empty() {
                    Ok(canonical)
                } else {
                    Ok(canonical.join(suffix))
                };
            }
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && fs::symlink_metadata(existing).is_err() =>
            {
                existing = existing
                    .parent()
                    .ok_or_else(|| bad_request("Invalid workspace path"))?;
            }
            Err(_) => return Err(bad_request("Invalid workspace path")),
        }
    }
}

#[cfg(test)]
pub(crate) mod test_repo;
#[path = "workspace/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "workspace/repository.rs"]
mod repository;
pub(crate) use repository::create_worktree;
mod uncommitted;
pub(crate) use uncommitted::{Uncommitted, discard_worktree};
#[path = "workspace/preview.rs"]
mod preview;
pub(crate) use preview::preview_relative;
pub(crate) use preview::read_file;
#[cfg(test)]
pub(crate) use preview::read_inline_image;
use preview::*;
pub use preview::{LocalPicture, embedded_size, local_picture};
pub(crate) use preview::{
    MEASURED, Private, embedded_image, image_size, inline_image, inside, names_location,
    read_preview, scaling,
};
#[path = "workspace/asset.rs"]
mod asset;
pub(crate) use asset::{read_asset, read_asset_bytes};
mod download;
pub(crate) use download::download_file;
#[path = "workspace/diff.rs"]
mod diff;
pub(crate) use diff::text_snapshot;
pub(crate) use diff::work_tree_file;
use diff::*;
#[path = "workspace/external.rs"]
mod external;
pub(crate) use external::open_external;
use external::*;

/// Reveal the receiving computer's save-dialog selection. The remote host never sees this path.
pub fn reveal_download(file: &Path) -> io::Result<()> {
    if !file.is_absolute() || !fs::symlink_metadata(file)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a downloaded file",
        ));
    }
    let dir = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
    external::reveal_file(file, dir)
}

#[test]
fn reveal_download_rejects_relative_paths_directories_and_missing_files() {
    let dir = tempfile::tempdir().unwrap();
    for path in [Path::new("output.zip"), dir.path()] {
        assert_eq!(
            reveal_download(path).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    assert_eq!(
        reveal_download(&dir.path().join("moved.zip"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
}
