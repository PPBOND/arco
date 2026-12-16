use super::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum GitLogScope {
    /// Commits reachable from HEAD.
    #[default]
    Head,
    /// Commits reachable from HEAD, local and remote branches, and tags.
    All,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct GitLogParams {
    pub cwd: String,
    /// File history for this path relative to the repository root, following renames.
    /// Omitted: repository history with graph rows.
    pub path: Option<String>,
    /// Repository history only. Default `head`.
    pub scope: Option<GitLogScope>,
    /// First row wanted, counted from the newest commit.
    pub start: u32,
    /// Rows wanted from `start`, capped at 500.
    pub count: u32,
    /// First graph lane the client shows. Default 0.
    pub lane_start: Option<u16>,
    /// Graph lanes the client shows from `lane_start`, capped at 64; lines that miss them are left
    /// out of `graph`, so a wide graph costs what is on screen. Default 32.
    pub lane_count: Option<u16>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitLogResult {
    /// Changes when the walked refs or HEAD change. Drop rows loaded under another snapshot.
    pub snapshot: String,
    pub start: u32,
    pub commits: Vec<GitCommitSummary>,
    /// One row per commit in repository history; empty for file history.
    pub graph: Vec<GitGraphRow>,
    /// Rows found so far. Ask again for rows past `loaded` while `complete` is false.
    pub loaded: u32,
    /// The walk ended; `loaded` is the total.
    pub complete: bool,
    /// The walk ended at the row limit before the end of history.
    pub truncated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitCommitSummary {
    pub id: String,
    pub parents: Vec<String>,
    pub subject: String,
    pub author_name: String,
    pub author_email: String,
    /// Seconds since the Unix epoch.
    #[ts(type = "number")]
    pub author_time: i64,
    pub refs: Vec<GitRefLabel>,
    /// File history: the file's path in this commit when it differs from the requested path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum GitRefKind {
    /// A detached HEAD.
    Head,
    Branch,
    Remote,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitRefLabel {
    /// Short name, such as `main`, `origin/main` or `v1.0`.
    pub name: String,
    pub kind: GitRefKind,
    /// HEAD points to this branch, or this label is the detached HEAD.
    pub current: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitGraphRow {
    /// Lane of the commit's node.
    pub lane: u16,
    /// Colour index of the node; the client maps it onto its palette.
    pub color: u16,
    /// Lanes used by this row, at least `lane + 1`.
    pub width: u16,
    /// Lines that cross the requested lanes; `from` and `to` count from lane 0.
    pub lines: Vec<GitGraphLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum GitGraphPart {
    /// From lane `from` at the row's top edge to the node.
    Top,
    /// From the node to lane `to` at the row's bottom edge.
    Bottom,
    /// Straight down lane `from` across the whole row.
    Through,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitGraphLine {
    pub part: GitGraphPart,
    pub from: u16,
    pub to: u16,
    pub color: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitCommitParams {
    pub cwd: String,
    /// Full or abbreviated commit id, or a branch, tag or other reference name.
    pub id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitSignature {
    pub name: String,
    pub email: String,
    /// Seconds since the Unix epoch.
    #[ts(type = "number")]
    pub time: i64,
    /// Offset from UTC in minutes.
    pub offset_minutes: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitCommitResult {
    pub id: String,
    pub parents: Vec<String>,
    pub author: GitSignature,
    pub committer: GitSignature,
    pub message: String,
    pub refs: Vec<GitRefLabel>,
    /// Changes from the first parent, or from an empty tree for a root commit, with renames.
    pub files: Vec<GitFileChange>,
    /// More files changed than `files` lists.
    pub files_truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct GitCommitDiffParams {
    pub cwd: String,
    /// Full commit id.
    pub id: String,
    /// A file from the commit's `files`.
    pub path: String,
    /// The file's path in the first parent when it was renamed.
    pub old_path: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitCommitDiffResult {
    pub path: String,
    pub old_path: Option<String>,
    /// Changes from the first parent, or from nothing for a root commit, with 3 lines of context.
    pub rows: Vec<GitReviewRow>,
    pub binary: bool,
    /// The file is too large to compare, or `rows` stops at the row limit.
    pub truncated: bool,
    /// Notes saved on this file's changes in this commit.
    #[serde(default)]
    pub notes: Vec<ReviewNote>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitBlameParams {
    pub cwd: String,
    pub path: String,
    /// First line wanted, 1-based.
    pub start_line: u32,
    /// Last line wanted, inclusive. Lines past the end are ignored; at most 2,000 lines remain.
    pub end_line: u32,
    /// Set when the client blames before the user asks, so the core works below normal priority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub prefetch: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitBlameResult {
    pub path: String,
    /// Changes when HEAD or the file's contents as Git sees them change.
    pub snapshot: String,
    /// `review.snapshot` of `workspace.readFile` for the bytes blamed. When it differs from the
    /// text on screen, the lines belong to another version of the file. Missing for files that
    /// are not shown as text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub file_snapshot: Option<String>,
    pub line_count: u32,
    /// The requested lines that exist, in order and without gaps.
    pub ranges: Vec<GitBlameRange>,
    /// The commits `ranges` refer to.
    pub commits: Vec<GitCommitSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitBlameRange {
    pub start_line: u32,
    pub line_count: u32,
    /// Omitted for lines that are not committed yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub commit: Option<String>,
    /// First line of the range in the commit's version of the file.
    pub source_line: u32,
    /// The file's path in the commit when it differs from `path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_path: Option<String>,
}
