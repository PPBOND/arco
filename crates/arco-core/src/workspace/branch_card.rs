//! The branch of a folder beside its remote one. Never fetch or run a remote helper here.
use super::{Repository, native};
mod requests;
use crate::{bad_request, internal};
use arco_agent_api::Result;
use arco_proto::rpc::{BranchCommit, BranchOverview, BranchRequestResult, CommitRange, Forge};
use gix::{
    ObjectId,
    bstr::ByteSlice,
    status::{Item, index_worktree::iter::Summary},
};
use std::{
    collections::HashSet,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

// Dropping the async request also interrupts work already running in spawn_blocking.
#[derive(Default)]
struct Cancel(Arc<AtomicBool>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// The commits of a range, whose two tips an overview named.
pub(crate) async fn commits(cwd: &Path, range: &CommitRange) -> Result<Vec<BranchCommit>> {
    let id = |id: &str| {
        ObjectId::from_hex(id.as_bytes()).map_err(|_| bad_request("Expected a full commit ID"))
    };
    let (tip, base) = (id(&range.tip)?, id(&range.base)?);
    let repo = worktree(cwd).await?;
    let cancel = Cancel::default();
    let flag = cancel.0.clone();
    repo.read(move |repo| {
        let mut rows = Vec::new();
        for entry in repo
            .rev_walk([tip])
            .with_hidden([base])
            .selected(|_| !flag.load(Ordering::Relaxed))
            .map_err(internal)?
            .take(100)
        {
            if flag.load(Ordering::Relaxed) {
                break;
            }
            let commit = entry.map_err(internal)?.object().map_err(internal)?;
            let message = commit.message_raw_sloppy().lines().next();
            let title = message.unwrap_or_default().to_str_lossy();
            rows.push(BranchCommit {
                id: commit.id.to_string(),
                title: title.chars().take(120).collect(),
            });
        }
        Ok(rows)
    })
    .await
}

async fn worktree(cwd: &Path) -> Result<Repository> {
    Repository::discover(cwd)
        .await?
        .ok_or_else(|| bad_request("No Git worktree"))
}

/// The newest pull request for the branch, as the forge's own command says.
pub(crate) async fn request(cwd: &Path) -> Result<BranchRequestResult> {
    let (branch, forge) = worktree(cwd)
        .await?
        .read(|repo| {
            let place = Place::read(repo)?;
            Ok((place.branch, place.forge))
        })
        .await?;
    let Some(forge) = forge else {
        return Err(bad_request(
            "This repository is on no forge that Arco knows",
        ));
    };
    let found = requests::lookup(&forge, &branch).await;
    Ok(BranchRequestResult {
        failure: found.as_ref().err().copied(),
        request: found.ok().flatten(),
    })
}

pub(crate) async fn overview(cwd: &Path) -> Result<BranchOverview> {
    let repo = worktree(cwd).await?;
    let cancel = Cancel::default();
    let flag = cancel.0.clone();
    repo.read(move |repo| read(repo, flag)).await
}

/// What HEAD and the configuration alone say.
struct Place<'r> {
    head: gix::Head<'r>,
    branch: String,
    remote: String,
    forge: Option<Forge>,
}

impl<'r> Place<'r> {
    fn read(repo: &'r gix::Repository) -> Result<Self> {
        let head = repo.head().map_err(internal)?;
        let branch = native::branch(&head).ok_or_else(|| bad_request("No current branch"))?;
        let config = repo.config_snapshot();
        let value = |section: &str, name: &str, key: &str| {
            let value = config.plumbing();
            let value = value.string_by(section, Some(name.as_bytes().as_bstr()), key)?;
            Some(value.to_str().unwrap_or_default().to_owned())
        };
        let remote = value("branch", &branch, "remote").unwrap_or_else(|| "origin".into());
        let forge = value("remote", &remote, "url").and_then(|url| parse_forge(&url));
        Ok(Self {
            head,
            branch,
            remote,
            forge,
        })
    }
}

fn read(repo: &gix::Repository, stop: Arc<AtomicBool>) -> Result<BranchOverview> {
    let Place {
        head,
        branch,
        remote,
        forge,
    } = Place::read(repo)?;
    let (tip, upstream) = tracking_branch(&head, repo, &remote, &branch)?;
    let counts = head
        .id()
        .zip(tip)
        .and_then(|(local, remote)| distance(repo, local.detach(), remote, &stop));
    let fetched = repo
        .git_dir()
        .join("FETCH_HEAD")
        .metadata()
        .and_then(|m| m.modified())
        .ok();
    let mut paths = HashSet::new();
    let mut conflicts = 0;
    for item in native::scan(repo, Some(stop.clone()))? {
        if stop.load(Ordering::Relaxed) {
            return Err(internal("Status cancelled"));
        }
        let item = item.map_err(internal)?;
        if let Item::IndexWorktree(change) = &item {
            match change.summary() {
                None => continue,
                Some(Summary::Conflict) => conflicts += 1,
                _ => {}
            }
        }
        paths.insert(item.location().to_vec());
    }
    Ok(BranchOverview {
        outgoing: head
            .id()
            .zip(tip)
            .filter(|_| counts.is_some_and(|(a, _)| a > 0))
            .map(|(id, tip)| CommitRange {
                tip: id.to_string(),
                base: tip.to_string(),
            }),
        branch,
        changed: u32::try_from(paths.len()).unwrap_or(u32::MAX),
        conflicts,
        upstream,
        published: tip.is_some(),
        counts,
        fetched_at: fetched
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|time| i64::try_from(time.as_millis()).ok()),
        cli_available: forge
            .as_ref()
            .is_some_and(|forge| requests::executable(forge).is_some()),
        forge,
    })
}

fn tracking_branch(
    head: &gix::Head<'_>,
    repo: &gix::Repository,
    remote: &str,
    branch: &str,
) -> Result<(Option<gix::ObjectId>, Option<String>)> {
    let tracking = head
        .referent_name()
        .and_then(|name| repo.branch_remote_tracking_ref_name(name, gix::remote::Direction::Fetch))
        .transpose()
        .map_err(internal)?;
    // A same-name remote branch may exist even without an upstream.
    let reference = tracking
        .as_ref()
        .map(|r| r.as_bstr().to_str_lossy().into_owned())
        .unwrap_or_else(|| format!("refs/remotes/{remote}/{branch}"));
    let tip = repo
        .try_find_reference(reference.as_str())
        .map_err(internal)?
        .map(|mut r| r.peel_to_id().map(|id| id.detach()).map_err(internal))
        .transpose()?;
    let upstream = (tracking.is_some() || tip.is_some()).then(|| {
        reference
            .trim_start_matches("refs/remotes/")
            .trim_start_matches("refs/heads/")
            .to_owned()
    });
    Ok((tip, upstream))
}

fn distance(
    repo: &gix::Repository,
    local: ObjectId,
    remote: ObjectId,
    stop: &AtomicBool,
) -> Option<(u32, u32)> {
    if local == remote {
        return Some((0, 0));
    }
    // Count each reachable commit once, including merges. A missing object
    // must never turn an incomplete walk into a "synced" result.
    let unique = |from: ObjectId, exclude: ObjectId| {
        repo.rev_walk([from])
            .with_hidden([exclude])
            .selected(|_| !stop.load(Ordering::Relaxed))
            .ok()?
            .try_fold(0_u32, |n, c| c.ok().map(|_| n + 1))
    };
    Some((unique(local, remote)?, unique(remote, local)?))
}

fn parse_forge(url: &str) -> Option<Forge> {
    let (host, path) = if let Some(rest) = url.strip_prefix("git@") {
        rest.split_once(':')?
    } else {
        let (_, rest) = url.split_once("://")?;
        let (authority, path) = rest.split_once('/')?;
        (authority.rsplit('@').next()?.split(':').next()?, path)
    };
    let path = path.trim_end_matches('/').trim_end_matches(".git");
    let mut depth = 0;
    for part in path.split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return None;
        }
        depth += 1;
    }
    match host.to_ascii_lowercase().as_str() {
        "github.com" if depth == 2 => Some(Forge::GitHub(path.into())),
        "gitlab.com" if depth >= 2 => Some(Forge::GitLab(path.into())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forge_paths_are_canonical_and_never_include_userinfo() {
        assert_eq!(
            parse_forge("git@github.com:owner/example.git"),
            Some(Forge::GitHub("owner/example".into()))
        );
        assert_eq!(
            parse_forge("ssh://git@gitlab.com:22/group/team/repo.git"),
            Some(Forge::GitLab("group/team/repo".into()))
        );
        assert_eq!(
            parse_forge("https://user@github.com/org/repo"),
            Some(Forge::GitHub("org/repo".into()))
        );
        for url in [
            "git@other:org/repo.git",
            "https://github.com/org/..",
            "https://gitlab.com/o/repo?x",
            "https://github.com/org/repo/x",
        ] {
            assert!(parse_forge(url).is_none());
        }
    }

    #[tokio::test]
    async fn summaries_match_tracking_branches_and_never_fetch() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(cwd)
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=a@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {:?}", out.stderr);
        };
        git(&["init", "-q", "-b", "dev"]);
        git(&[
            "remote",
            "add",
            "origin",
            "git@github.com:example/fixture.git",
        ]);
        assert!(!overview(cwd).await.unwrap().published);
        git(&["commit", "--allow-empty", "-qm", "base"]);
        git(&["update-ref", "refs/remotes/origin/topic", "HEAD"]);
        git(&["branch", "--set-upstream-to=origin/topic"]);
        assert_eq!(overview(cwd).await.unwrap().counts, Some((0, 0)));
        git(&["commit", "--allow-empty", "-qm", "local"]);
        git(&["checkout", "-q", "-b", "other", "HEAD~1"]);
        git(&["commit", "--allow-empty", "-qm", "remote"]);
        git(&["update-ref", "refs/remotes/origin/topic", "HEAD"]);
        git(&["checkout", "-q", "dev"]);
        std::fs::write(cwd.join("a"), "first").unwrap();
        git(&["add", "a"]);
        std::fs::write(cwd.join("a"), "second").unwrap();
        let card = overview(cwd).await.unwrap();
        assert_eq!(card.changed, 1);
        assert_eq!(card.upstream.as_deref(), Some("origin/topic"));
        assert_eq!(card.counts, Some((1, 1)));
        let range = card.outgoing.unwrap();
        let outgoing = commits(cwd, &range).await.unwrap();
        assert_eq!(outgoing.len(), 1);
        assert_eq!(
            (&outgoing[0].id, outgoing[0].title.as_str()),
            (&range.tip, "local")
        );
        assert_eq!(card.fetched_at, None);
        let wrong = CommitRange {
            base: "origin/topic".into(),
            ..range
        };
        assert!(commits(cwd, &wrong).await.is_err());
    }
}
