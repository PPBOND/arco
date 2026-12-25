//! Undoes, commits or publishes what one turn changed, only on the user's request and only for a
//! verified set of paths.
use super::review;
use anyhow::{Context, Result, bail, ensure};
use arco_proto::{
    ToolContent,
    rpc::{RepositoryState, TurnChangesAction as Action, TurnChangesParams, TurnChangesResult},
};
#[cfg(test)]
mod tests;
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

type Edits = BTreeMap<String, Vec<ToolContent>>;

/// Git and the forge's command can take their time, so none of this runs on the runtime.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> arco_agent_api::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(crate::internal)?
        .map_err(|error| crate::bad_request(format!("{error:#}")))
}

pub(crate) async fn repository(cwd: String) -> arco_agent_api::Result<RepositoryState> {
    blocking(move || inspect(cwd)).await
}

pub(crate) async fn apply_turn_changes(
    params: TurnChangesParams,
) -> arco_agent_api::Result<TurnChangesResult> {
    let outcome = blocking(move || {
        Repo(params.repository).execute(&params.edits, params.action, &params.title)
    });
    Ok(TurnChangesResult {
        outcome: outcome.await?,
    })
}

struct Repo(RepositoryState);

fn command(program: &str, cwd: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .stdin(Stdio::null());
    for key in [
        "GIT_INDEX_FILE",
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
    ] {
        cmd.env_remove(key);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}

fn run(cmd: &mut Command) -> Result<String> {
    #[cfg(test)]
    if let Some(result) = tests::simulate_remote(cmd) {
        return result;
    }
    let op = cmd
        .get_args()
        .next()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let output = cmd
        .output()
        .with_context(|| format!("Cannot start {}", cmd.get_program().to_string_lossy()))?;
    // Remote diagnostics may contain credential-bearing URLs.
    ensure!(output.status.success(), "{op} failed ({})", output.status);
    Ok(String::from_utf8(output.stdout)?)
}

fn github_remote(remote: &str) -> Option<String> {
    let remote = remote.trim();
    let slug = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|p| remote.strip_prefix(p))?;
    let slug = slug.strip_suffix(".git").unwrap_or(slug);
    let (owner, repo) = slug.split_once('/')?;
    [owner, repo]
        .iter()
        .all(|s| {
            !s.is_empty()
                && !s.starts_with(['-', '.'])
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
        .then(|| slug.to_string())
}

fn inspect(cwd: String) -> Result<RepositoryState> {
    ensure!(Path::new(&cwd).is_absolute(), "Missing project");
    let git = |args: &[&str]| run(command("git", &cwd).args(args)).map(|s| s.trim().to_owned());
    let head = git(&["rev-parse", "--verify", "HEAD"])?;
    let branch = git(&["symbolic-ref", "--short", "HEAD"]).context("Check out a branch first")?;
    let github = git(&["remote", "get-url", "--push", "--all", "origin"])
        .ok()
        .and_then(|s| github_remote(&s));
    Ok(RepositoryState {
        cwd,
        head,
        branch,
        github,
    })
}

fn checked_path(cwd: &str, path: &str) -> Result<()> {
    ensure!(
        !path.is_empty() && !path.contains(['\0', '\n', '\r', ':', '\\']) && !path.starts_with('/'),
        "Invalid file path"
    );
    ensure!(
        path.split('/')
            .all(|part| !part.is_empty() && !part.ends_with(['.', ' '])),
        "Invalid path component"
    );
    let target = Path::new(cwd).join(path);
    let mut current = PathBuf::from(cwd);
    for component in Path::new(path).components() {
        let Component::Normal(name) = component else {
            bail!("Path outside project")
        };
        ensure!(
            !name.eq_ignore_ascii_case(".git"),
            "Git metadata is protected"
        );
        current.push(name);
        match current.symlink_metadata() {
            Ok(m) => {
                ensure!(!m.is_symlink(), "Symbolic links are not supported");
                if current == target {
                    ensure!(
                        m.is_file() && m.len() <= 8 * 1024 * 1024,
                        "Expected a regular text file of at most 8 MiB"
                    );
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    ensure!(
                        m.file_attributes() & 0x400 == 0,
                        "Reparse points are not supported"
                    );
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

// Only accept a complete replay from HEAD. Missing hunks, ambiguous snippets
// and edits made by another turn must never authorize a whole-file restore.
fn replay(mut text: Option<String>, parts: &[ToolContent]) -> Result<Option<String>> {
    for part in parts {
        let ToolContent::Diff {
            old_text,
            new_text,
            unified,
            ..
        } = part
        else {
            bail!("Missing diff")
        };
        let lf = |s: &String| s.replace("\r\n", "\n");
        if let Some(patch) = unified.as_ref().filter(|s| !s.is_empty()) {
            text = Some(hunks(
                text.as_deref().context("Missing base file")?,
                &lf(patch),
            )?);
            continue;
        }
        let old = old_text.as_ref().map(lf);
        let new = new_text.as_ref().map(lf);
        if text == old {
            text = new;
        } else if let (Some(body), Some(old), Some(new)) = (&text, old, new) {
            ensure!(
                !old.is_empty() && body.matches(&old).count() == 1,
                "Ambiguous edit"
            );
            text = Some(body.replacen(&old, &new, 1));
        } else {
            bail!("File does not match the recorded edit")
        }
    }
    Ok(text)
}

fn hunks(before: &str, patch: &str) -> Result<String> {
    let mut src = before.split_inclusive('\n');
    let mut out = String::new();
    let mut at = 0;
    let mut hunks = patch
        .lines()
        .skip_while(|s| !s.starts_with("@@ "))
        .peekable();
    ensure!(hunks.peek().is_some(), "No complete patch");
    while let Some(header) = hunks.next() {
        let ((first, end), (new_first, new_end)) = review::hunk(header).context("Invalid patch")?;
        let (mut old, mut new) = (end - first, new_end - new_first);
        // A hunk without old lines names the line before it.
        let start = if old == 0 { first } else { first - 1 } as usize;
        ensure!(start >= at, "Overlapping changes");
        while at < start {
            out.push_str(src.next().context("Short base file")?);
            at += 1;
        }
        while old != 0 || new != 0 {
            let line = hunks.next().context("Incomplete patch")?;
            let (kind, s) = line.split_at_checked(1).context("Malformed patch")?;
            ensure!(matches!(kind, " " | "-" | "+"), "Invalid patch line");
            let last = hunks.next_if(|s| s.starts_with("\\ No newline")).is_some();
            if kind != "+" {
                old = old.checked_sub(1).context("Invalid old range")?;
                let orig = src.next().context("Missing original line")?;
                ensure!(
                    orig.strip_suffix('\n').unwrap_or(orig) == s,
                    "Original line changed"
                );
                at += 1;
            }
            if kind != "-" {
                new = new.checked_sub(1).context("Invalid new range")?;
                out.push_str(s);
                if !last {
                    out.push('\n');
                }
            }
        }
    }
    out.extend(src);
    Ok(out)
}

impl Repo {
    fn git(&self) -> Command {
        command("git", &self.0.cwd)
    }

    fn blob(&self, spec: &str) -> Result<String> {
        let size = run(self.git().args(["cat-file", "-s", spec]))?
            .trim()
            .parse::<usize>()?;
        ensure!(size <= 8 * 1024 * 1024, "File too large");
        let body = run(self.git().args(["cat-file", "blob", spec]))?;
        ensure!(!body.contains('\0'), "Binary file");
        Ok(body.replace("\r\n", "\n"))
    }

    fn unchanged(&self) -> Result<bool> {
        Ok(inspect(self.0.cwd.clone())? == self.0)
    }

    fn execute(&self, edits: &Edits, action: Action, title: &str) -> Result<String> {
        ensure!(
            !edits.is_empty() && self.unchanged()?,
            "Repository or branch changed"
        );
        // An index of its own, so that what the user staged stays as it is.
        let private = tempfile::Builder::new().prefix("arco-index-").tempdir()?;
        let index = private.path().join("index");
        let staged = || {
            let mut cmd = self.git();
            cmd.env("GIT_INDEX_FILE", &index);
            cmd
        };
        let paths = edits.keys();
        for path in paths.clone() {
            checked_path(&self.0.cwd, path)?;
        }
        run(self
            .git()
            .args(["diff", "--cached", "--quiet", "HEAD", "--"])
            .args(paths.clone()))
        .context("A selected file has staged changes")?;
        run(staged().args(["read-tree", "HEAD"]))?;
        run(staged().args(["add", "-A", "--"]).args(paths.clone()))
            .context("Cannot prepare these paths")?;
        let mut added = Vec::new();
        for (path, parts) in edits {
            let existing = run(self.git().args(["ls-tree", "HEAD", "--", path]))?;
            let before = if existing.is_empty() {
                added.push(path);
                None
            } else {
                ensure!(
                    existing.starts_with("100644 ") || existing.starts_with("100755 "),
                    "Unsupported file mode"
                );
                Some(self.blob(&format!("HEAD:./{path}"))?)
            };
            let after = if run(staged().args(["ls-files", "--stage", "--", path]))?.is_empty() {
                None
            } else {
                let spec = format!(":./{path}");
                let content = run(staged().args(["cat-file", "blob", &spec]))?;
                Some(content.replace("\r\n", "\n"))
            };
            ensure!(
                before != after
                    && replay(before, parts).with_context(|| format!("Cannot verify {path}"))?
                        == after,
                "File changed outside this turn: {path}"
            );
        }
        let tree = run(staged().arg("write-tree"))?;
        let branch = format!("arco/{}", crate::home::secret(16)?);
        let mut target = None;
        if action == Action::Publish {
            let repo = self
                .0
                .github
                .as_deref()
                .context("Set a GitHub origin first")?;
            run(command("gh", &self.0.cwd).args(["auth", "status", "--hostname", "github.com"]))
                .context("Sign in with gh auth login first")?;
            let fetch = run(self.git().args(["remote", "get-url", "origin"]))?;
            ensure!(
                github_remote(&fetch).as_deref() == Some(repo),
                "Fetch and push destinations differ"
            );
            let remote = run(self.git().args(["ls-remote", "--symref", "origin", "HEAD"]))?;
            let base = remote
                .lines()
                .find_map(|line| {
                    line.strip_prefix("ref: refs/heads/")?
                        .strip_suffix("\tHEAD")
                })
                .context("Missing default branch")?;
            ensure!(
                remote
                    .lines()
                    .any(|s| s.strip_suffix("\tHEAD") == Some(&self.0.head)),
                "Start from the current origin default branch to avoid publishing other commits"
            );
            target = Some((repo, base.to_owned()));
        }
        ensure!(self.unchanged()?, "Branch changed");
        run(staged().args(["diff", "--quiet", "--"]).args(paths.clone()))
            .context("Workspace changed during review")?;
        if action == Action::Undo {
            // Only Git-generated patches from our private index reach git apply.
            let patch = run(staged().args([
                "diff",
                "--cached",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--binary",
                "--full-index",
                "HEAD",
            ]))?;
            let root = run(self.git().args(["rev-parse", "--show-toplevel"]))?;
            let mut apply = command("git", root.trim_end())
                .args(["apply", "--reverse", "--whitespace=nowarn", "-"])
                .stdin(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?;
            let written = apply.stdin.take().unwrap().write_all(patch.as_bytes());
            ensure!(
                apply.wait()?.success(),
                "Cannot apply the reverse patch safely"
            );
            written?;
            return Ok(String::new());
        }
        ensure!(!title.trim().is_empty(), "Enter a commit title");
        if target.is_some() {
            run(self.git().args(["switch", "-c", &branch]))?;
        }
        if !added.is_empty() {
            run(self.git().args(["add", "-N", "--"]).args(added))?;
        }
        run(self
            .git()
            .args(["commit", "--only", "-m", title, "--"])
            .args(paths))
        .context("Commit failed. Check hooks and Git identity")?;
        let commit = run(self.git().args(["rev-parse", "HEAD"]))?
            .trim()
            .to_string();
        ensure!(
            run(self.git().args(["rev-parse", "HEAD^{tree}"]))? == tree
                && run(self.git().args(["rev-parse", "HEAD^"]))?.trim() == self.0.head,
            "Commit differs from the reviewed tree. Nothing pushed"
        );
        if let Some((repo, base)) = target {
            ensure!(
                inspect(self.0.cwd.clone())?.github == self.0.github,
                "Origin changed after commit. Nothing pushed"
            );
            run(self.git().args([
                "push",
                "--no-follow-tags",
                "origin",
                &format!("{commit}:refs/heads/{branch}"),
            ]))
            .with_context(|| format!("Committed on {branch}, push failed"))?;
            let url = run(command("gh", &self.0.cwd).args([
                "pr", "create", "--repo", repo, "--head", &branch, "--base", &base, "--title",
                title, "--body", "",
            ]))
            .with_context(|| format!("Pushed {branch}, PR creation failed"))?;
            return Ok(url.trim().to_owned());
        }
        Ok(commit)
    }
}
