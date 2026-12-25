use super::*;

impl Repository {
    pub(crate) async fn discover(cwd: &Path) -> Result<Option<Self>> {
        native::discover(cwd, false).await
    }

    pub(crate) async fn discover_worktrees(cwd: &Path) -> Result<Option<Self>> {
        native::discover(cwd, true).await
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn command(&self, args: &[&str]) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new("git");
        cmd.current_dir(&self.root)
            .args([
                "-c",
                "core.fsmonitor=false",
                "--no-optional-locks",
                "--literal-pathspecs",
            ])
            .args(args)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_INDEX_FILE")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        #[cfg(target_os = "linux")]
        arco_agent_api::process::remove_appimage_environment(cmd.as_std_mut());
        cmd
    }

    pub(super) async fn run(&self, args: &[&str], limit: usize) -> Result<Option<Capture>> {
        let mut cmd = self.command(args);
        cmd.stderr(Stdio::null()).stdout(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(internal(error)),
        };
        let stdout = child.stdout.take().expect("piped git stdout");
        let (status, data) = tokio::time::timeout(GIT_TIMEOUT, async {
            tokio::try_join!(child.wait(), capture_async(stdout, limit))
        })
        .await
        .map_err(|_| internal("Git command timed out"))?
        .map_err(internal)?;
        Ok(status.success().then_some(data))
    }

    pub(crate) async fn status(self) -> Result<GitStatusResult> {
        use futures_util::{
            FutureExt,
            future::{BoxFuture, WeakShared},
        };
        use std::{
            collections::HashMap,
            sync::{LazyLock, Mutex},
        };
        type Scan = WeakShared<BoxFuture<'static, Result<GitStatusResult>>>;
        // Share only live work. A completed or cancelled scan never serves a later refresh.
        static SCANS: LazyLock<Mutex<HashMap<PathBuf, Scan>>> = LazyLock::new(Default::default);
        let scan = {
            let mut scans = SCANS.lock().unwrap();
            if let Some(scan) = scans.get(&self.root).and_then(WeakShared::upgrade) {
                scan
            } else {
                let root = self.root.clone();
                let scan = async move { self.read(native::status).await }
                    .boxed()
                    .shared();
                if scans.len() >= 64 {
                    scans.retain(|_, s| s.upgrade().is_some());
                }
                if scans.len() < 64 {
                    scans.insert(root, scan.downgrade().unwrap());
                }
                scan
            }
        };
        scan.await
    }

    pub(crate) async fn diff(self, rel_path: &str) -> Result<GitDiffResult> {
        let path = preview_relative(&relative_path(rel_path)?);
        self.read(move |repo| native::diff(repo, &path)).await
    }

    pub(crate) async fn worktrees(&self) -> Result<WorktreesResult> {
        let root = self.root.clone();
        self.read(move |repo| native::worktrees(repo, &root)).await
    }

    /// Runs a command that changes the repository. Checking out a large tree can take much longer
    /// than a query, so it gets its own timeout. A failure carries the last line Git printed.
    pub(super) async fn change(&self, args: &[&str]) -> Result<()> {
        let output = tokio::time::timeout(GIT_CHANGE_TIMEOUT, self.command(args).output())
            .await
            .map_err(|_| internal("Git command timed out"))?
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => bad_request("Git is not installed"),
                _ => internal(error),
            })?;
        if output.status.success() {
            return Ok(());
        }
        Err(failure(&output.stderr))
    }

    /// Local branches, most recently committed first, and the one checked out here.
    pub(crate) async fn branches(&self) -> Result<GitBranchesResult> {
        self.read(native::branches).await
    }

    /// The full id of the commit `base` names, preferring a local branch of that name, or of HEAD.
    pub(crate) async fn commit_of(&self, base: Option<&str>) -> Result<String> {
        let Some(base) = base.map(str::trim).filter(|base| !base.is_empty()) else {
            let head = self
                .run(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"], 128)
                .await?
                .ok_or_else(|| bad_request("The repository has no commits yet"))?;
            return Ok(head.line().to_owned());
        };
        if base.starts_with('-') {
            return Err(bad_request(format!("Not a branch or commit: {base}")));
        }
        for spec in [
            format!("refs/heads/{base}^{{commit}}"),
            format!("{base}^{{commit}}"),
        ] {
            if let Some(found) = self
                .run(&["rev-parse", "--verify", "--quiet", &spec], 128)
                .await?
            {
                return Ok(found.line().to_owned());
            }
        }
        Err(not_found(format!("No branch or commit named {base}")))
    }

    /// The main checkout's folder name, also when this is a linked worktree.
    pub(super) async fn name(&self) -> Result<String> {
        let common = self.run(&["rev-parse", "--git-common-dir"], 4096).await?;
        let common = common.map(|common| self.root.join(common.line()));
        let name = common
            .as_deref()
            .and_then(|common| match common.file_name()?.to_str()? {
                ".git" => common.parent()?.file_name(),
                _ => common.file_stem(),
            })
            .or_else(|| self.root.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty() && name != "." && name != "..");
        Ok(name.unwrap_or_else(|| "repository".into()))
    }
}

/// The last line that Git printed about what went wrong.
pub(super) fn failure(stderr: &[u8]) -> arco_agent_api::AgentError {
    let stderr = String::from_utf8_lossy(stderr);
    let message = stderr
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or("Git command failed");
    internal(message)
}

/// Adds a worktree of the repository at `cwd` in `<slot>/<repository name>`, with a detached HEAD
/// at `base` (the commit checked out at `cwd` when absent). Like `git worktree add`, it carries
/// neither uncommitted changes nor ignored files. A failure removes the slot again.
pub(crate) async fn create_worktree(
    cwd: &Path,
    base: Option<&str>,
    slot: impl FnOnce() -> Result<PathBuf>,
) -> Result<CreateWorktreeResult> {
    let repo = Repository::discover(cwd)
        .await?
        .ok_or_else(|| bad_request("The folder is not inside a Git work tree"))?;
    let (head, name) = tokio::try_join!(repo.commit_of(base), repo.name())?;
    let slot = slot()?;
    let path = slot.join(name);
    let added = match path.to_str() {
        Some(target) => {
            let added = repo
                .change(&["worktree", "add", "--detach", target, &head])
                .await;
            if added.is_err() {
                // Only a killed `git worktree add` leaves its registration behind.
                let _ = repo
                    .change(&["worktree", "remove", "--force", "--force", target])
                    .await;
            }
            added
        }
        None => Err(bad_request(
            "The Arco data folder path is not valid Unicode",
        )),
    };
    if let Err(error) = added {
        let _ = fs::remove_dir_all(&slot);
        return Err(error);
    }
    Ok(CreateWorktreeResult {
        path: files::normalize(&path).to_string_lossy().into_owned(),
        head,
    })
}
