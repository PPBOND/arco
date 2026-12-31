//! Worktree evidence is observed outside the workflow book lock. Never trust a model's
//! prose or a path supplied by a model as the outcome of a host process.
use super::*;
use arco_agent_api::{
    WireLog,
    process::{Process, SpawnSpec},
};
use arco_proto::rpc::{TeamEvidence, WorkflowTeamMode, WorkflowTeamRole};
use gix::bstr::ByteSlice;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

const MAX_PATHS: usize = 50_000;
const MAX_BYTES: u64 = 1024 * 1024 * 1024;

fn topic(path: &str) -> &'static str {
    let lower = path.replace('\\', "/").to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or_default();
    if lower
        .split('/')
        .any(|p| matches!(p, "test" | "tests" | "spec" | "specs" | "__tests__"))
        || base.starts_with("test_")
        || base.split('.').any(|part| {
            matches!(part, "test" | "tests" | "spec")
                || part.ends_with("_test")
                || part.ends_with("_tests")
        })
    {
        return "tests";
    }
    if matches!(
        base,
        "cargo.lock"
            | "cargo.toml"
            | "package.json"
            | "pnpm-lock.yaml"
            | "cmakelists.txt"
            | "makefile"
            | "dockerfile"
    ) {
        return "build";
    }
    if lower.contains("arco-proto/") || lower.ends_with(".proto") {
        return "protocol";
    }
    if lower.starts_with("apps/windows-cpui/") {
        return "ui";
    }
    match base.rsplit('.').next().unwrap_or_default() {
        "rs" | "c" | "cpp" | "cc" | "h" | "hpp" | "go" | "py" | "java" => "implementation",
        "ts" | "tsx" | "jsx" | "css" | "js" | "html" | "vue" => "ui",
        "md" | "txt" | "rst" => "docs",
        _ => "general",
    }
}

fn field(hash: &mut Sha256, data: &[u8]) {
    hash.update((data.len() as u64).to_le_bytes());
    hash.update(data);
}

pub(super) fn snapshot(cwd: &str) -> Result<TeamEvidence> {
    scan(cwd, None, &mut false)
}

pub(super) fn scan(
    cwd: &str,
    stop: Option<Arc<AtomicBool>>,
    cacheable: &mut bool,
) -> Result<TeamEvidence> {
    let running = || {
        if stop
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
        {
            Err(bad_request("Verification cancelled"))
        } else {
            Ok(())
        }
    };
    running()?;
    let dir = files::directory(Path::new(cwd))?;
    let mut root = dir.clone();
    let mut hash = Sha256::new();
    let mut paths = BTreeSet::new();
    let mut head = None;
    if let Some(found) = crate::git::Repo::open(&dir)? {
        root = found.root().to_owned();
        let repo = crate::workspace::native::open_for_status(&root)?;
        head = repo.head().map_err(internal)?.id().map(|id| id.to_string());
        let index = repo.index_or_empty().map_err(internal)?;
        *cacheable &= root == Path::new(cwd) && repo.git_dir() == root.join(".git");
        for item in crate::workspace::native::scan(&repo, stop.clone())? {
            running()?;
            let item = item.map_err(internal)?;
            if matches!(&item,gix::status::Item::IndexWorktree(change) if change.summary().is_none())
            {
                continue;
            }
            if let gix::status::Item::TreeIndex(gix::diff::index::ChangeRef::Rewrite {
                source_location,
                ..
            }) = &item
            {
                paths.insert(source_location.to_str().map_err(internal)?.to_owned());
            }
            let path = item.location().to_str().map_err(internal)?;
            paths.insert(path.to_owned());
            if paths.len() > MAX_PATHS {
                return Err(bad_request("Too many changed files to verify"));
            }
        }
        // Bind the staged content even if a file also has unstaged modifications.
        for path in &paths {
            field(&mut hash, path.as_bytes());
            if let Some(entry) = index.entry_by_path(path.as_bytes().as_bstr()) {
                field(&mut hash, entry.id.as_bytes());
                field(&mut hash, &entry.mode.bits().to_le_bytes());
            } else {
                field(&mut hash, b"absent");
            }
        }
        field(&mut hash, head.as_deref().unwrap_or("unborn").as_bytes());
    } else {
        if dir.ancestors().any(|p| p.join(".git").exists()) {
            return Err(bad_request("Could not read the Git workspace"));
        }
        *cacheable = false;
        field(&mut hash, b"directory");
        for entry in ignore::WalkBuilder::new(&dir)
            .hidden(false)
            .require_git(false)
            .git_global(false)
            .follow_links(false)
            .build()
        {
            let entry = entry.map_err(internal)?;
            running()?;
            if entry.file_type().is_some_and(|t| t.is_dir()) {
                continue;
            }
            let rel = entry.path().strip_prefix(&dir).map_err(internal)?;
            paths.insert(
                rel.to_str()
                    .ok_or_else(|| bad_request("Unsupported file name"))?
                    .to_owned(),
            );
            if paths.len() > MAX_PATHS {
                return Err(bad_request("Too many files to verify"));
            }
        }
    }
    field(&mut hash, root.as_os_str().as_encoded_bytes());
    let mut topics = BTreeSet::new();
    let mut budget = MAX_BYTES;
    let mut buffer = Vec::new();
    for path in &paths {
        running()?;
        topics.insert(topic(path).to_owned());
        field(&mut hash, path.as_bytes());
        let full = root.join(crate::workspace::relative_path(path)?);
        match fs::symlink_metadata(&full) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                field(&mut hash, b"deleted");
            }
            Err(e) => return Err(internal(e)),
            Ok(meta) if meta.is_symlink() => {
                *cacheable = false;
                field(&mut hash, b"link");
                field(
                    &mut hash,
                    fs::read_link(&full)
                        .map_err(internal)?
                        .as_os_str()
                        .as_encoded_bytes(),
                );
            }
            Ok(meta) if meta.is_file() => {
                let resolved = files::display_path(full.canonicalize().map_err(internal)?);
                *cacheable &= resolved == full;
                if !resolved.starts_with(&root) {
                    return Err(bad_request("The changed path left the workspace"));
                }
                field(&mut hash, b"file");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    field(&mut hash, &meta.permissions().mode().to_le_bytes());
                }
                field(&mut hash, &meta.len().to_le_bytes());
                let mut file = fs::File::open(&full).map_err(internal)?;
                #[cfg(windows)]
                if *cacheable {
                    *cacheable = review_watch::single_link(&file);
                }
                if buffer.is_empty() {
                    buffer.resize(64 * 1024, 0u8);
                }
                let mut bytes = 0u64;
                loop {
                    running()?;
                    let n = file.read(&mut buffer).map_err(internal)?;
                    if n == 0 {
                        break;
                    }
                    budget = budget
                        .checked_sub(n as u64)
                        .ok_or_else(|| bad_request("Verification input exceeds 1 GiB"))?;
                    bytes += n as u64;
                    hash.update(&buffer[..n]);
                }
                if bytes != meta.len() {
                    return Err(bad_request("A file changed while it was being verified"));
                }
            }
            _ => {
                return Err(bad_request(
                    "A changed submodule or special file needs separate verification",
                ));
            }
        }
    }
    if topics.is_empty() {
        topics.insert("general".into());
    }
    running()?;
    let fingerprint = faster_hex::hex_string(&hash.finalize());
    Ok(TeamEvidence {
        fingerprint,
        head,
        files: paths.len() as u32,
        topics: topics.into_iter().collect(),
        ..Default::default()
    })
}

pub(super) fn args(command: &str) -> Result<Vec<String>> {
    if command.len() > 4096 || command.contains(['\0', '\n', '\r']) {
        return Err(bad_request(
            "Expected a single verification command, up to 4 KiB",
        ));
    }
    let words: Vec<String> = if command.trim_start().starts_with('[') {
        serde_json::from_str(command)
            .map_err(|_| bad_request("Use a JSON array of arguments for paths with spaces"))?
    } else {
        command.split_whitespace().map(str::to_owned).collect()
    };
    if words.first().is_none_or(|s| s.trim().is_empty())
        || words.len() > 128
        || words.iter().any(|s| s.contains(['\0', '\n', '\r']))
    {
        return Err(bad_request("Invalid verification command"));
    }
    Ok(words)
}

async fn execute(command: &str, cwd: &str) -> Result<i32> {
    let mut words = args(command)?.into_iter();
    let mut spec = SpawnSpec::new(words.next().expect("validated command"));
    spec.cwd = Some(cwd.into());
    spec.args = words.map(Into::into).collect();
    let (process, mut output) = Process::start(spec, Arc::new(WireLog::new(8192)))
        .await
        .map_err(internal)?;
    process.close_stdin();
    let wait = async {
        while let Some(line) = output.recv().await {
            line.map_err(internal)?;
        }
        process
            .wait()
            .await
            .map_err(internal)?
            .code()
            .ok_or_else(|| bad_request("Verification terminated without an exit code"))
    };
    tokio::time::timeout(Duration::from_secs(900), wait)
        .await
        .map_err(|_| bad_request("Verification timed out"))?
}

pub(super) struct Check {
    cwd: String,
    verify: bool,
    command: Option<String>,
    prior: Option<String>,
    stop: Arc<AtomicBool>,
    #[cfg(windows)]
    cache: Option<review_watch::Cache>,
}

impl Check {
    pub(super) fn for_step(
        run: &WorkflowRun,
        step: &str,
        _book: &mut Book,
        stop: Arc<AtomicBool>,
    ) -> Option<Self> {
        let team = run.team.as_ref()?;
        let member = team.members.iter().find(|m| m.role_id == step)?;
        let verify = member.role == WorkflowTeamRole::Verifier;
        if !verify && member.role != WorkflowTeamRole::Reviewer {
            return None;
        }
        #[cfg(windows)]
        let cache = {
            use arco_proto::rpc::TeamReview;
            // Never reuse across a new verification, the last check or final approval.
            let required = match team.policy.as_ref().map(|p| &p.review) {
                Some(TeamReview::ByDiff) => {
                    team.evidence.as_ref().map_or(1, |e| e.topics.len() as u32)
                }
                Some(review) => review.required(),
                None => 1,
            };
            if !verify
                && team.passed_reviews.saturating_add(1) < required
                && team.evidence.is_some()
                && (_book.watches.len() < 16 || _book.watches.contains_key(&run.id))
            {
                Some(_book.watches.entry(run.id.clone()).or_default().clone())
            } else {
                _book.watches.remove(&run.id);
                None
            }
        };
        Some(Self {
            stop,
            #[cfg(windows)]
            cache,
            cwd: run.cwd.clone(),
            verify,
            command: team.policy.as_ref().and_then(|p| p.check.clone()),
            prior: team.evidence.as_ref().map(|e| e.fingerprint.clone()),
        })
    }

    async fn read(&self) -> Result<TeamEvidence> {
        static SCANS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
        let permit = SCANS.acquire().await.map_err(internal)?;
        let cwd = self.cwd.clone();
        let stop = self.stop.clone();
        #[cfg(windows)]
        let cache = self.cache.clone().zip(self.prior.clone());
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            #[cfg(windows)]
            if let Some((cache, prior)) = cache {
                let fingerprint = cache.check(Path::new(&cwd), &prior, |eligible| {
                    scan(&cwd, Some(stop), eligible).map(|e| e.fingerprint)
                })?;
                return Ok(TeamEvidence {
                    fingerprint,
                    ..Default::default()
                });
            }
            scan(&cwd, Some(stop), &mut false)
        })
        .await
        .map_err(internal)?
    }

    pub(super) async fn before(&self) -> Result<Option<TeamEvidence>> {
        if self.verify {
            self.read().await.map(Some)
        } else {
            Ok(None)
        }
    }

    pub(super) async fn finish(&self, before: Option<TeamEvidence>) -> TeamEvidence {
        let mut result = before.unwrap_or_default();
        let start = Instant::now();
        let check = async {
            if self.verify {
                if let Some(command) = &self.command {
                    if self.read().await?.fingerprint != result.fingerprint {
                        return Err(changed());
                    }
                    let code = execute(command, &self.cwd).await?;
                    result.exit_code = Some(code);
                    if code != 0 {
                        return Err(bad_request(format!(
                            "Host verification failed (exit {code})"
                        )));
                    }
                }
            }
            let after = self.read().await?;
            let expected = if self.verify {
                Some(result.fingerprint.as_str())
            } else {
                self.prior.as_deref()
            };
            if Some(after.fingerprint.as_str()) != expected {
                return Err(changed());
            }
            Ok(())
        }
        .await;
        result.elapsed_ms = start.elapsed().as_millis() as u64;
        if let Err(e) = check {
            result.failure = Some(e.message);
        }
        result
    }
}

fn changed() -> AgentError {
    bad_request("The workspace changed. Verify the latest version before continuing.")
}
pub(super) fn current(run: &WorkflowRun) -> Result<()> {
    let Some(team) = &run.team else { return Ok(()) };
    if team.mode != WorkflowTeamMode::Implementation {
        return Ok(());
    }
    let proof = team
        .evidence
        .as_ref()
        .filter(|e| e.failure.is_none())
        .ok_or_else(changed)?;
    if proof.fingerprint != snapshot(&run.cwd)?.fingerprint {
        return Err(changed());
    }
    if team.policy.as_ref().is_some_and(|p| p.check.is_some()) && proof.exit_code != Some(0) {
        return Err(bad_request("Successful host verification is required"));
    }
    Ok(())
}
