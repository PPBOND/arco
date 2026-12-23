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
    /// Only folders, without the hidden ones, for choosing a project. A paired device then sees the
    /// folders on every drive of the host except its private places.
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
