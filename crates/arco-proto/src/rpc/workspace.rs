use super::*;

// --- search ------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct SearchParams {
    pub query: String,
    pub limit: Option<u32>,
    /// Also return threads of hidden projects. Default false.
    pub include_hidden: Option<bool>,
    /// Include automated or internal background sessions (`ThreadSummary.internal`). Default false.
    pub include_internal: Option<bool>,
    // Supersede the previous interactive search on this connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interactive: Option<bool>,
    // Return only title matches for a quick preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub titles_only: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SearchHit {
    pub thread: ThreadSummary,
    /// The best-matching message, when the hit is not only the title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub item_id: Option<String>,
    /// Matching text with the match wrapped in `<mark>`...`</mark>`; everything else is plain text.
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SearchResult {
    /// Best first. Archived threads are included but rank lower; `thread.archived` marks them.
    pub hits: Vec<SearchHit>,
}

// --- fs (for the folder picker and @-mentions; read-only) --------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct FsListParams {
    /// Absolute directory. Omitted: the home directory.
    pub path: Option<String>,
    /// Only folders, without the hidden ones, for choosing a project.
    pub folders: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FsEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FsListResult {
    pub path: String,
    pub parent: Option<String>,
    /// Directories first, then files, each sorted by name. Drive roots on Windows when `path` is empty.
    pub entries: Vec<FsEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct FsFindParams {
    pub cwd: String,
    /// Fuzzy file-name query. Honors `.gitignore`.
    pub query: String,
    pub limit: Option<u32>,
    pub files_only: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FsFindResult {
    /// Paths relative to `cwd`, with forward slashes.
    pub paths: Vec<String>,
}

// --- workspace (read-only Git inspection & desktop external open) ------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkspacePathParams {
    pub cwd: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct WorkspaceFileParams {
    pub cwd: String,
    pub path: String,
    /// The longest side in pixels that an image is shown at. A larger one is scaled down on the
    /// host, so that a thumbnail does not carry the whole picture.
    pub edge: Option<u32>,
    // For workspace.readFile only, the snapshot of a text preview the caller still holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_snapshot: Option<String>,
}

/// `workspace.imageSizes`: how large the pictures that a reply names are, so that a client can keep
/// their room before it reads them.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkspaceImageSizesParams {
    pub cwd: String,
    /// As in [`WorkspaceFileParams`], at most 64.
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkspaceImageSizesResult {
    /// The width and height of each picture in pixels, in the order of `paths`. `null` for one that
    /// the caller cannot read.
    pub sizes: Vec<Option<(u32, u32)>>,
}

/// An explicit download from a paired computer. The destination is local to the caller.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkspaceDownloadParams {
    pub cwd: String,
    pub path: String,
    #[ts(type = "number")]
    pub offset: u64,
    pub snapshot: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkspaceDownloadResult {
    pub snapshot: String,
    #[ts(type = "number")]
    pub offset: u64,
    #[ts(type = "number")]
    pub size_bytes: u64,
    pub base64: String,
}

/// `workspace.readAsset`: a file that a previewed HTML page loads, such as the page itself or
/// its styles, scripts, images, fonts and data, read in chunks.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkspaceAssetParams {
    /// Absolute folder of the previewed page.
    pub root: String,
    /// Percent-decoded, `/`-separated path relative to `root`.
    pub path: String,
    /// First byte to return. Defaults to 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub offset: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkspaceAssetResult {
    /// The content type of the path's extension.
    pub mime_type: String,
    /// Up to 2 MiB from `offset`; empty at or past the end.
    pub base64: String,
    /// The file's size when read. Ask again from `offset` plus the decoded length until it is
    /// reached.
    #[ts(type = "number")]
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum FilePreviewContent {
    Text {
        text: String,
        language: Option<String>,
        truncated: bool,
    },
    Image {
        mime_type: String,
        base64: String,
        /// Width and height of the image itself, when this is a smaller copy.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        full_size: Option<(u32, u32)>,
    },
    Unsupported {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkspaceFileResult {
    pub path: String,
    pub resolved_path: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
    pub content: FilePreviewContent,
    #[serde(default)]
    pub review: Option<FileReview>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FileReview {
    pub snapshot: String,
    pub last_line: u32,
    pub notes: Vec<ReviewNote>,
    // On a knownSnapshot match, use the cached text in place of the empty content.text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub text_omitted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ReviewSide {
    Source,
    Old,
    New,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ReviewNote {
    pub id: String,
    pub snapshot: String,
    pub side: ReviewSide,
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct ReviewSaveParams {
    pub cwd: String,
    pub path: String,
    pub old_path: Option<String>,
    pub id: String,
    pub snapshot: String,
    pub side: ReviewSide,
    pub start_line: u32,
    pub end_line: u32,
    pub context_line: Option<u32>,
    pub text: String,
    /// Full id of the commit whose changes the note is on; `snapshot` must be the same id.
    pub commit: Option<String>,
    // The resolvedPath shown by the source preview when this draft was started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorktreeInfo {
    pub path: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub is_main: bool,
    pub is_current: bool,
    pub detached: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorktreesResult {
    pub is_repo: bool,
    pub main_root: Option<String>,
    pub worktrees: Vec<WorktreeInfo>,
}

/// `workspace.gitBranches`: the local branches of the repository at `cwd`, most recently
/// committed first, to start a new worktree from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitBranchesResult {
    pub is_repo: bool,
    /// The branch checked out at `cwd`; `None` when its HEAD is detached.
    pub current: Option<String>,
    pub branches: Vec<String>,
}

/// `workspace.createWorktree`: a new worktree of the repository at `cwd`, under the Arco home,
/// with a detached HEAD at the tip of `base` (the branch checked out at `cwd` when absent).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CreateWorktreeParams {
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub base: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CreateWorktreeResult {
    /// The new worktree's folder, to start the thread in.
    pub path: String,
    /// Full id of the commit it starts at.
    pub head: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitFileChange {
    /// Path relative to the repository root, using forward slashes.
    pub path: String,
    /// `modified`, `added`, `deleted`, `renamed`, `untracked`, or `other`.
    pub status: String,
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
    #[serde(default)]
    pub old_path: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitStatusResult {
    pub is_repo: bool,
    pub root: Option<String>,
    pub branch: Option<String>,
    pub dirty: bool,
    pub files: Vec<GitFileChange>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitDiffParams {
    pub cwd: String,
    /// File path relative to the repository root (or `cwd`).
    pub path: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitDiffResult {
    pub path: String,
    pub old_text: Option<String>,
    pub new_text: Option<String>,
    /// Unified diff text when available (capped for large files).
    pub diff: Option<String>,
    pub binary: bool,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct GitReviewParams {
    pub cwd: String,
    pub path: String,
    pub old_path: Option<String>,
    pub known_snapshot: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum GitReviewRowKind {
    Hunk,
    Context,
    Added,
    Removed,
    Meta,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitReviewRow {
    pub kind: GitReviewRowKind,
    pub text: String,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitReviewResult {
    pub path: String,
    pub old_path: Option<String>,
    pub snapshot: String,
    pub rows: Vec<GitReviewRow>,
    #[serde(default)]
    pub gaps: Vec<GitReviewGap>,
    pub binary: bool,
    pub truncated: bool,
    pub notes: Vec<ReviewNote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitReviewGap {
    pub before_row: u32,
    pub old_line: u32,
    pub new_line: u32,
    pub count: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct GitReviewContextParams {
    pub cwd: String,
    pub path: String,
    pub old_path: Option<String>,
    pub snapshot: String,
    pub old_line: u32,
    pub new_line: u32,
    pub count: u32,
}

// --- branch card -------------------------------------------------------------------------------

/// Where a repository is kept, for the places Arco knows. The path is `owner/name`, on GitLab with
/// every group before the name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "path", rename_all = "lowercase")]
#[ts(export)]
pub enum Forge {
    GitHub(String),
    GitLab(String),
}

impl Forge {
    /// The forge's own command.
    pub fn cli(&self) -> &'static str {
        match self {
            Self::GitHub(_) => "gh",
            Self::GitLab(_) => "glab",
        }
    }

    /// The page of a pull request, or of all of them.
    pub fn page(&self, number: Option<u64>) -> String {
        let list = match self {
            Self::GitHub(path) => format!("https://github.com/{path}/pull"),
            Self::GitLab(path) => format!("https://gitlab.com/{path}/-/merge_requests"),
        };
        match number {
            Some(id) => format!("{list}/{id}"),
            None if matches!(self, Self::GitHub(_)) => format!("{list}s"),
            None => list,
        }
    }
}

/// `workspace.branch`: the branch checked out at `cwd` beside its remote one. Nothing is fetched
/// for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BranchOverview {
    pub branch: String,
    /// Files that differ from HEAD.
    pub changed: u32,
    pub conflicts: u32,
    pub upstream: Option<String>,
    /// The remote has a branch of this name.
    pub published: bool,
    /// Commits that only this branch has, and commits that only the remote one has.
    pub counts: Option<(u32, u32)>,
    /// When the repository last fetched.
    #[ts(type = "number | null")]
    pub fetched_at: Option<i64>,
    pub forge: Option<Forge>,
    /// The forge's own command is installed, so `workspace.branchRequest` can use it.
    pub cli_available: bool,
    /// What `workspace.branchCommits` lists as not pushed yet.
    pub outgoing: Option<CommitRange>,
}

/// The commits that `tip` has and `base` has not, by their full IDs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CommitRange {
    pub tip: String,
    pub base: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BranchCommitsParams {
    pub cwd: String,
    pub range: CommitRange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BranchCommit {
    pub id: String,
    pub title: String,
}

/// Newest first, 100 at most.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BranchCommitsResult {
    pub commits: Vec<BranchCommit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MergeState {
    Open,
    Draft,
    Ready,
    Conflict,
    Closed,
    Merged,
}

/// A pull request on GitHub or a merge request on GitLab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PullRequest {
    #[ts(type = "number")]
    pub number: u64,
    pub title: String,
    pub merge: MergeState,
}

/// Why the forge's command did not answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PullRequestFailure {
    /// The command is not installed.
    Missing,
    Timeout,
    Failed,
}

/// `workspace.branchRequest`: the newest request for the branch at `cwd`, an open one first. The
/// host's own `gh` or `glab` is asked for it, with the account that is signed in there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BranchRequestResult {
    pub request: Option<PullRequest>,
    pub failure: Option<PullRequestFailure>,
}

// --- changes of a turn -------------------------------------------------------------------------

/// `workspace.repository`: a repository as the user saw it. An action on a turn's changes names it
/// and is refused once it is not like this anymore.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RepositoryState {
    pub cwd: String,
    pub branch: String,
    /// `owner/name` of the `origin` that pushes go to.
    pub github: Option<String>,
    /// Full ID of the commit that is checked out.
    pub head: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TurnChangesAction {
    Undo,
    Commit,
    /// Commits on a new branch, pushes it and opens a pull request.
    Publish,
}

/// `workspace.applyTurnChanges`: undoes or commits what one turn changed. Every file has to be what
/// the turn's edits made of the commit that is checked out. Anything else refuses the whole action.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TurnChangesParams {
    pub repository: RepositoryState,
    pub action: TurnChangesAction,
    /// The commit's title. Undoing needs none.
    pub title: String,
    /// The turn's edits in their order, by path relative to `cwd`.
    pub edits: BTreeMap<String, Vec<ToolContent>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TurnChangesResult {
    /// The commit's ID or the address of the pull request. Empty after undoing.
    pub outcome: String,
}
