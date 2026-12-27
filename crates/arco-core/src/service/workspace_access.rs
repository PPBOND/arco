//! Blocking boundaries for file, review and Git requests, which every client makes alike.
//! Raw repository operations stay in the workspace and Git modules.
use crate::{
    Core, bad_request, files, git, internal,
    workspace::{self, review},
};
use arco_agent_api::{AgentError, Result};
use arco_proto::rpc::{
    CreateWorktreeParams, CreateWorktreeResult, GitBlameParams, GitBlameResult, GitBranchesResult,
    GitCommitDiffParams, GitCommitDiffResult, GitCommitParams, GitCommitResult, GitLogParams,
    GitLogResult, GitReviewContextParams, GitReviewParams, GitReviewResult, GitReviewRow,
    OpenExternalParams, ReviewNote, ReviewSaveParams, ReviewSide, WorkspaceAssetParams,
    WorkspaceAssetResult, WorkspaceFileParams, WorkspaceFileResult, WorkspaceImageSizesParams,
    WorkspaceImageSizesResult, WorktreesResult,
};
use std::collections::BTreeSet;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) fn review_key(kind: &str, root: &Path, path: &str) -> String {
    review::fingerprint(&[
        kind.as_bytes(),
        root.to_string_lossy().as_bytes(),
        path.as_bytes(),
    ])
}

/// Notes on one file's changes in a commit; commits never change, so neither does the key.
fn commit_review_key(root: &Path, commit: &str, path: &str) -> String {
    review_key(
        "commit",
        root,
        &format!("{}\0{path}", commit.to_ascii_lowercase()),
    )
}

fn check_review_snapshot(expected: &str, actual: &str) -> Result<()> {
    if expected != actual {
        return Err(bad_request(
            "The reviewed snapshot changed. Reopen the file to review the latest content",
        ));
    }
    Ok(())
}

impl Core {
    pub(crate) async fn worktrees(&self, cwd: &Path) -> Result<WorktreesResult> {
        match workspace::Repository::discover_worktrees(cwd).await? {
            Some(repo) => repo.worktrees().await,
            None => Ok(WorktreesResult::default()),
        }
    }

    pub(crate) async fn git_branches(&self, cwd: &Path) -> Result<GitBranchesResult> {
        match workspace::Repository::discover(cwd).await? {
            Some(repo) => repo.branches().await,
            None => Ok(GitBranchesResult::default()),
        }
    }

    pub(crate) async fn create_worktree(
        &self,
        params: CreateWorktreeParams,
    ) -> Result<CreateWorktreeResult> {
        let cwd = files::directory(Path::new(params.cwd.trim()))?;
        workspace::create_worktree(&cwd, params.base.as_deref(), || {
            self.home.create_worktree_slot()
        })
        .await
    }

    pub(crate) async fn read_workspace_file(
        self: &Arc<Self>,
        params: WorkspaceFileParams,
    ) -> Result<WorkspaceFileResult> {
        let core = self.clone();
        let (mut result, key, legacy_key, path) = self.workspace_file(params).await?;
        if let Some(review) = &mut result.review {
            review.notes = tokio::task::spawn_blocking(move || {
                let mut notes = core.home.review_notes(&key)?;
                if let Some(legacy) = legacy_key.filter(|legacy| *legacy != key) {
                    let mut ids: BTreeSet<_> = notes.iter().map(|note| note.id.clone()).collect();
                    for mut note in core.home.review_notes(&legacy)? {
                        if ids.insert(note.id.clone()) {
                            note.path.clone_from(&path);
                            notes.push(note);
                        }
                    }
                }
                Ok::<_, AgentError>(notes)
            })
            .await
            .map_err(internal)??;
        }
        Ok(result)
    }

    /// How large pictures are, for a client that has not read them yet. One that cannot be read has
    /// no size. A client that shows `copies` gets the size of these.
    pub(crate) async fn image_sizes(
        &self,
        params: WorkspaceImageSizesParams,
        copies: bool,
    ) -> Result<WorkspaceImageSizesResult> {
        if params.paths.len() > workspace::MEASURED {
            return Err(bad_request("Too many images in one request"));
        }
        tokio::task::spawn_blocking(move || {
            let cwd = Path::new(params.cwd.trim());
            let size = |path: &String| workspace::image_size(cwd, path, copies);
            WorkspaceImageSizesResult {
                sizes: params.paths.iter().map(size).collect(),
            }
        })
        .await
        .map_err(internal)
    }

    /// What the scripts of a previewed page never read: Arco's own state, which holds the
    /// desktop's token, and the sign-ins of agents and SSH.
    pub(crate) fn private_files(&self) -> workspace::Private {
        let mut dirs = vec![self.home.root().to_owned()];
        dirs.extend(std::env::home_dir().map(|home| home.join(".ssh")));
        let sign_ins = crate::registry::sign_in_files(&self.home.settings_snapshot());
        workspace::Private::new(dirs, sign_ins)
    }

    async fn workspace_file(
        self: &Arc<Self>,
        params: WorkspaceFileParams,
    ) -> Result<(WorkspaceFileResult, String, Option<String>, String)> {
        let edge = params.edge;
        let _permit = match edge {
            Some(_) => Some(workspace::scaling().await?),
            None => None,
        };
        let core = self.clone();
        // Projects are listed off the async runtime, and only for a request that needs them:
        // reading a file inside a workspace never does.
        tokio::task::spawn_blocking(move || {
            let raw_cwd = params.cwd.trim();
            let located = workspace::names_location(&params.path);
            let cwd = if located {
                // An absolute path opens where it points. The workspace only names and notes a
                // file inside it.
                (!raw_cwd.is_empty())
                    .then(|| files::directory(Path::new(raw_cwd)).ok())
                    .flatten()
                    .filter(|cwd| workspace::inside(cwd, &params.path).is_some())
            } else if raw_cwd.is_empty() {
                None
            } else {
                Some(files::directory(Path::new(raw_cwd))?)
            };
            let result = workspace::read_preview(
                cwd.as_deref(),
                &params.path,
                edge,
                params.known_snapshot.as_deref(),
            )?;
            let resolved = Path::new(&result.resolved_path);
            let absolute = cwd
                .as_deref()
                .map_or_else(|| resolved.to_owned(), |cwd| cwd.join(resolved));
            let parent = absolute
                .parent()
                .ok_or_else(|| bad_request("Expected a file path"))?;
            let basename = absolute
                .file_name()
                .ok_or_else(|| bad_request("Expected a file name"))?;
            let inferred = match cwd {
                Some(_) => None,
                None => Self::infer_project(&core.projects()?, parent),
            };
            let root = cwd.as_deref().or(inferred.as_deref()).unwrap_or(parent);
            let relative = absolute.strip_prefix(root).map_err(internal)?;
            let path = workspace::preview_relative(relative);
            let key = review_key("source", root, &path);
            let legacy =
                (root != parent).then(|| review_key("source", parent, &basename.to_string_lossy()));
            Ok((result, key, legacy, path))
        })
        .await
        .map_err(internal)?
    }

    fn infer_project(projects: &[arco_proto::Project], parent: &Path) -> Option<PathBuf> {
        projects
            .iter()
            .filter(|project| project.exists)
            .map(|project| files::normalize(Path::new(&project.path)))
            .filter(|root| parent.starts_with(root))
            .max_by_key(|root| root.components().count())
    }

    /// One chunk of a file that a previewed page loads. The page's own scripts receive the bytes,
    /// so it gets no sign-ins, whoever looks at it.
    pub(crate) async fn read_workspace_asset(
        self: &Arc<Self>,
        params: WorkspaceAssetParams,
    ) -> Result<WorkspaceAssetResult> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            workspace::read_asset(
                Path::new(&params.root),
                &params.path,
                params.offset.unwrap_or_default(),
                &core.private_files(),
            )
        })
        .await
        .map_err(internal)?
    }

    pub(crate) async fn git_review(
        self: &Arc<Self>,
        cwd: &Path,
        params: &GitReviewParams,
    ) -> Result<GitReviewResult> {
        let repo = self.git_review_repository(cwd).await?;
        let root = repo.root().to_owned();
        let mut result = repo
            .review_since(
                &params.path,
                params.old_path.as_deref(),
                params.known_snapshot.as_deref(),
            )
            .await?;
        let key = review_key("git", &root, &result.path);
        let core = self.clone();
        result.notes = tokio::task::spawn_blocking(move || core.home.review_notes(&key))
            .await
            .map_err(internal)??;
        Ok(result)
    }

    async fn git_review_snapshot(
        &self,
        cwd: &Path,
        path: &str,
        old_path: Option<&str>,
    ) -> Result<(GitReviewResult, String)> {
        let repo = self.git_review_repository(cwd).await?;
        let root = repo.root().to_owned();
        let result = repo.review(path, old_path).await?;
        let key = review_key("git", &root, &result.path);
        Ok((result, key))
    }

    async fn git_review_repository(&self, cwd: &Path) -> Result<workspace::Repository> {
        workspace::Repository::discover(cwd)
            .await?
            .ok_or_else(|| bad_request("Workspace is not inside a Git work tree"))
    }

    pub(crate) async fn git_review_context(
        &self,
        cwd: &Path,
        params: &GitReviewContextParams,
    ) -> Result<Vec<GitReviewRow>> {
        self.git_review_repository(cwd)
            .await?
            .review_context(params, &self.git_context)
            .await
    }

    pub(crate) async fn save_review(
        self: &Arc<Self>,
        cwd: Option<PathBuf>,
        params: ReviewSaveParams,
    ) -> Result<ReviewNote> {
        let text = params.text.trim();
        if params.id.len() != 32
            || !params.id.bytes().all(|byte| byte.is_ascii_hexdigit())
            || text.is_empty()
            || text.len() > 4096
            || params.start_line == 0
            || params.start_line > params.end_line
        {
            return Err(bad_request(
                "Expected a review note with a valid line range and up to 4096 bytes of text",
            ));
        }
        let (key, path) = if let Some(commit) = params.commit.clone() {
            let cwd = cwd.ok_or_else(|| bad_request("Commit notes are on one side of a change"))?;
            self.commit_review_target(&cwd, commit, &params).await?
        } else if let Some(cwd) = cwd {
            self.worktree_review_target(&cwd, &params).await?
        } else {
            let (file, key, _, path) = self
                .workspace_file(WorkspaceFileParams {
                    cwd: params.cwd,
                    path: params.path,
                    edge: None,
                    known_snapshot: None,
                })
                .await?;
            if params
                .resolved_path
                .as_ref()
                .is_some_and(|expected| *expected != file.resolved_path)
            {
                return Err(bad_request(
                    "The reviewed file target changed. Reopen the file before saving",
                ));
            }
            let file = file
                .review
                .ok_or_else(|| bad_request("Expected a text preview"))?;
            check_review_snapshot(&params.snapshot, &file.snapshot)?;
            if params.end_line > file.last_line {
                return Err(bad_request("Select complete lines in the file preview"));
            }
            (key, path)
        };
        let note = ReviewNote {
            id: params.id,
            snapshot: params.snapshot,
            side: params.side,
            path,
            start_line: params.start_line,
            end_line: params.end_line,
            text: text.to_owned(),
        };
        let core = self.clone();
        tokio::task::spawn_blocking(move || core.home.save_review_note(&key, note))
            .await
            .map_err(internal)?
    }

    async fn worktree_review_target(
        &self,
        cwd: &Path,
        params: &ReviewSaveParams,
    ) -> Result<(String, String)> {
        let (result, key) = self
            .git_review_snapshot(cwd, &params.path, params.old_path.as_deref())
            .await?;
        check_review_snapshot(&params.snapshot, &result.snapshot)?;
        let mut path = review::side_path(&result, params.side, params.start_line, params.end_line);
        if path.is_none()
            && let Some(other) = params.context_line
        {
            let (old_line, new_line) = if params.side == ReviewSide::Old {
                (params.start_line, other)
            } else {
                (other, params.start_line)
            };
            let count = params.end_line - params.start_line + 1;
            let context = GitReviewContextParams {
                cwd: params.cwd.clone(),
                path: params.path.clone(),
                old_path: params.old_path.clone(),
                snapshot: params.snapshot.clone(),
                old_line,
                new_line,
                count,
            };
            if self.git_review_context(cwd, &context).await?.len() == count as usize {
                path = if params.side == ReviewSide::Old {
                    result.old_path.as_deref()
                } else {
                    Some(&result.path)
                };
            }
        }
        let path =
            path.ok_or_else(|| bad_request("Select complete lines on one side of a Git hunk"))?;
        Ok((key, path.to_owned()))
    }

    /// The storage key and side path for a note on a commit's changes, after checking that the
    /// lines are on one side of a single hunk.
    async fn commit_review_target(
        &self,
        cwd: &Path,
        commit: String,
        params: &ReviewSaveParams,
    ) -> Result<(String, String)> {
        check_review_snapshot(&params.snapshot, &commit)?;
        let diff = GitCommitDiffParams {
            cwd: params.cwd.clone(),
            id: commit,
            path: params.path.clone(),
            old_path: params.old_path.clone(),
        };
        let (side, start, end) = (params.side, params.start_line, params.end_line);
        self.with_git(cwd, move |caches, repo| {
            let result = caches.commit_diff(repo, &diff)?;
            if !review::covers(&result.rows, side, start, end) {
                return Err(bad_request("Select complete lines on one side of a hunk"));
            }
            let key = commit_review_key(repo.root(), &diff.id, &result.path);
            let path = match side {
                ReviewSide::Old => result.old_path.unwrap_or(result.path),
                _ => result.path,
            };
            Ok((key, path))
        })
        .await
    }

    pub(crate) async fn git_log(
        self: &Arc<Self>,
        cwd: &Path,
        params: GitLogParams,
    ) -> Result<GitLogResult> {
        self.with_git(cwd, move |caches, repo| caches.log(repo, &params))
            .await
    }

    pub(crate) async fn git_commit(
        self: &Arc<Self>,
        cwd: &Path,
        params: GitCommitParams,
    ) -> Result<GitCommitResult> {
        self.with_git(cwd, move |caches, repo| caches.commit(repo, &params))
            .await
    }

    pub(crate) async fn git_commit_diff(
        self: &Arc<Self>,
        cwd: &Path,
        params: GitCommitDiffParams,
    ) -> Result<GitCommitDiffResult> {
        let core = self.clone();
        self.with_git(cwd, move |caches, repo| {
            let mut result = caches.commit_diff(repo, &params)?;
            let key = commit_review_key(repo.root(), &params.id, &result.path);
            result.notes = core.home.review_notes(&key)?;
            Ok(result)
        })
        .await
    }

    pub(crate) async fn git_blame(
        self: &Arc<Self>,
        cwd: &Path,
        params: GitBlameParams,
    ) -> Result<GitBlameResult> {
        self.with_git(cwd, move |caches, repo| {
            let _background = (params.prefetch == Some(true)).then(git::Background::enter);
            caches.blame(repo, &params)
        })
        .await
    }

    /// Runs `work` on a worker thread with the work tree containing `cwd`, then schedules the sweep
    /// that drops idle walks.
    async fn with_git<T: Send + 'static>(
        &self,
        cwd: &Path,
        work: impl FnOnce(&git::Caches, &git::Repo) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let caches = self.git.clone();
        let cwd = cwd.to_owned();
        let result = tokio::task::spawn_blocking(move || {
            let repo = git::Repo::open(&cwd)?
                .ok_or_else(|| bad_request("Workspace is not inside a Git work tree"))?;
            work(&caches, &repo)
        })
        .await
        .map_err(internal)?;
        if self.git.start_sweeper() {
            let caches = self.git.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(git::IDLE).await;
                    if !caches.sweep() {
                        break;
                    }
                }
            });
        }
        result
    }

    pub(crate) async fn open_external(&self, params: OpenExternalParams) -> Result<()> {
        let editor = self.home.settings_snapshot().external_editor.clone();
        tokio::task::spawn_blocking(move || workspace::open_external(params, editor.as_deref()))
            .await
            .map_err(internal)?
    }
}
