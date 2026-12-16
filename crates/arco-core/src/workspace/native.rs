//! Read-only workspace operations. No optional index writes or external drivers.
use super::*;
use gix::{
    ObjectId,
    bstr::ByteSlice,
    status::{Item, Submodule, UntrackedFiles},
};
use std::collections::BTreeMap;
mod compare;
use compare::counts;
pub(super) use compare::{diff, original, patch};

pub(super) async fn discover(cwd: &Path, bare: bool) -> Result<Option<Repository>> {
    let cwd = cwd.to_owned();
    tokio::task::spawn_blocking(move || {
        if !cwd.is_dir() {
            return Ok(None);
        }
        if let Some(root) = known_root(&cwd) {
            return Ok(Some(Repository { root }));
        }
        let opts = crate::git::open_options();
        let Ok(repo) = gix::ThreadSafeRepository::discover_opts(
            &cwd,
            Default::default(),
            gix::sec::trust::Mapping {
                full: opts.clone(),
                reduced: opts,
            },
        ) else {
            return Ok(None);
        };
        let root = match repo.work_dir() {
            Some(path) => files::directory(path)?,
            None if bare => files::directory(repo.git_dir())?,
            None => return Ok(None),
        };
        if !files::normalize(&cwd).starts_with(&root) {
            return Err(bad_request("Git work tree does not contain the workspace"));
        }
        if repo.work_dir().is_some() {
            remember_root(&cwd, &root);
        }
        Ok(Some(Repository { root }))
    })
    .await
    .map_err(internal)?
}

impl Repository {
    pub(super) async fn read<T: Send + 'static>(
        &self,
        query: impl FnOnce(&gix::Repository) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || {
            let mut repo = gix::open_opts(&root, crate::git::open_options()).map_err(internal)?;
            if files::normalize(repo.workdir().unwrap_or(repo.git_dir())) != root {
                return Err(bad_request("Git workspace changed"));
            }
            // Strip whole sections, including duplicate filter definitions, before
            // constructing any pipeline (status and rename detection use them too).
            use gix::filter::plumbing::eol::AutoCrlf;
            let auto = repo.config_snapshot().string("core.autocrlf").is_none();
            let mut config = repo.config_snapshot_mut();
            for name in ["filter", "diff"] {
                let ids: Vec<_> = config
                    .sections_and_ids_by_name(name)
                    .into_iter()
                    .flatten()
                    .filter(|(s, _)| s.header().subsection_name().is_some())
                    .map(|(_, id)| id)
                    .collect();
                for id in ids {
                    config.remove_section_by_id(id);
                }
            }
            if auto {
                let value = match crate::git::system_auto_crlf() {
                    AutoCrlf::Enabled => "true",
                    AutoCrlf::Input => "input",
                    AutoCrlf::Disabled => "false",
                };
                config
                    .append_config([format!("core.autocrlf={value}")], gix::config::Source::Api)
                    .map_err(internal)?;
            }
            // Git for Windows records sub-second timestamps. Without them, a
            // checkout in the same second as the index causes a full content scan.
            config
                .append_config(["gitoxide.core.useNsec=true"], gix::config::Source::Api)
                .map_err(internal)?;
            config.commit().map_err(internal)?;
            query(&repo)
        })
        .await
        .map_err(internal)?
    }
}

pub(super) fn head_id(repo: &gix::Repository) -> Result<Option<ObjectId>> {
    Ok(repo.head().map_err(internal)?.id().map(|id| id.detach()))
}

pub(super) fn branch(head: &gix::Head<'_>) -> Option<String> {
    head.referent_name()?
        .as_bstr()
        .strip_prefix(b"refs/heads/")
        .map(|s| s.to_str_lossy().into_owned())
}

pub(super) fn branches(repo: &gix::Repository) -> Result<GitBranchesResult> {
    branch_list(repo, || false)
}

pub(super) fn branch_list(
    repo: &gix::Repository,
    stopped: impl Fn() -> bool,
) -> Result<GitBranchesResult> {
    let mut rows = Vec::new();
    for entry in repo
        .references()
        .map_err(internal)?
        .local_branches()
        .map_err(internal)?
    {
        if stopped() {
            return Err(internal("Branch lookup cancelled"));
        }
        let mut entry = entry.map_err(internal)?;
        let name = entry.name().shorten().to_str_lossy().into_owned();
        let date = entry
            .peel_to_commit()
            .map_err(internal)?
            .time()
            .map_err(internal)?
            .seconds;
        rows.push((std::cmp::Reverse(date), name));
    }
    rows.sort_unstable();
    Ok(GitBranchesResult {
        is_repo: true,
        current: branch(&repo.head().map_err(internal)?),
        branches: rows.into_iter().map(|(_, name)| name).collect(),
    })
}

pub(super) fn worktrees(repo: &gix::Repository, root: &Path) -> Result<WorktreesResult> {
    let mut result = WorktreesResult {
        is_repo: true,
        ..Default::default()
    };
    for (i, tree) in repo
        .worktrees_including_main()
        .map_err(internal)?
        .enumerate()
    {
        let tree = tree.map_err(internal)?;
        let path = files::normalize(tree.workdir().unwrap_or(tree.git_dir()));
        let name = path.to_string_lossy().into_owned();
        if i == 0 {
            result.main_root = Some(name.clone());
        }
        if tree.is_bare() {
            continue;
        }
        let head = tree.head().map_err(internal)?;
        result.worktrees.push(WorktreeInfo {
            path: name,
            is_main: i == 0,
            is_current: path == root,
            branch: branch(&head),
            head: head.id().map(|id| id.to_string()),
            detached: head.is_detached(),
        });
    }
    Ok(result)
}

pub(super) fn scan(
    repo: &gix::Repository,
    stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
) -> Result<gix::status::Iter> {
    let scan = repo
        .status(gix::progress::Discard)
        .map_err(internal)?
        .untracked_files(UntrackedFiles::Files)
        .index_worktree_options_mut(|options| options.thread_limit = Some(4))
        .index_worktree_submodules(Submodule::Given {
            ignore: gix::submodule::config::Ignore::Dirty,
            check_dirty: false,
        });
    match stop {
        Some(flag) => scan
            .should_interrupt_owned(flag)
            .index_worktree_options_mut(|o| o.thread_limit = Some(2)),
        None => scan,
    }
    .into_iter([])
    .map_err(internal)
}

fn changes(repo: &gix::Repository) -> Result<Vec<GitFileChange>> {
    use gix::{diff::index::ChangeRef, status::index_worktree::iter::Summary};
    let scan = scan(repo, None)?;
    // The two comparisons arrive in arbitrary order. Keep tracked rows first.
    let mut rows = BTreeMap::<String, GitFileChange>::new();
    for item in scan {
        let item = item.map_err(internal)?;
        let path = item.location().to_str_lossy().into_owned();
        let (status, old) = match item {
            Item::TreeIndex(change) => match change {
                ChangeRef::Addition { .. } => ("added", None),
                ChangeRef::Deletion { .. } => ("deleted", None),
                ChangeRef::Modification { .. } => ("modified", None),
                ChangeRef::Rewrite {
                    source_location, ..
                } => ("renamed", Some(source_location.to_str_lossy().into_owned())),
            },
            Item::IndexWorktree(change) => match change.summary() {
                None => continue,
                Some(Summary::Added) => ("untracked", None),
                Some(Summary::Removed) => ("deleted", None),
                Some(Summary::Modified) => ("modified", None),
                _ => ("other", None),
            },
        };
        let row = rows.entry(path.clone()).or_insert_with(|| GitFileChange {
            path,
            status: String::new(),
            old_path: None,
            additions: None,
            deletions: None,
        });
        if matches!(
            (row.status.as_str(), status),
            ("deleted", "untracked") | ("untracked", "deleted")
        ) {
            row.status = "replaced".into();
        } else if priority(status) > priority(&row.status) {
            row.status = status.into();
            row.old_path = old;
        }
    }
    let mut files: Vec<_> = rows.into_values().collect();
    files.sort_by_key(|f| f.status == "untracked");
    Ok(files)
}

fn priority(status: &str) -> u8 {
    match status {
        "renamed" => 6,
        "deleted" => 5,
        "added" => 4,
        "modified" => 3,
        "other" => 2,
        "untracked" => 1,
        _ => 0,
    }
}

pub(super) fn status(repo: &gix::Repository) -> Result<GitStatusResult> {
    let head = repo.head().map_err(internal)?;
    let mut files = changes(repo)?;
    files.truncate(500);
    counts(repo, &mut files)?;
    Ok(GitStatusResult {
        is_repo: true,
        root: repo
            .workdir()
            .map(|p| files::normalize(p).to_string_lossy().into_owned()),
        branch: branch(&head).or_else(|| head.id().map(|id| id.shorten_or_id().to_string())),
        dirty: !files.is_empty(),
        files,
    })
}
