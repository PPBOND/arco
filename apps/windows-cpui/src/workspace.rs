use crate::{
    Conversation,
    application::Pending,
    assets,
    document::{Block, Picture},
};
use arco_proto::rpc::{GitReviewResult, GitReviewRow};
use cpui::{Color, Ui};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};
#[path = "workspace_files.rs"]
pub(crate) mod files;
#[path = "workspace_git.rs"]
mod git;
#[cfg(all(test, windows))]
#[path = "workspace_parity_tests.rs"]
mod parity_tests;
#[path = "workspace_review.rs"]
mod review;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Detail {
    #[default]
    Empty,
    File {
        blame: bool,
    },
    WorktreeReview,
    Commit(String),
    CommitDiff(String),
}
impl Detail {
    fn commit_id(&self) -> Option<&str> {
        match self {
            Self::Commit(id) | Self::CommitDiff(id) => Some(id),
            _ => None,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum FileTarget {
    File { path: String, blame: bool },
    Review { path: String, old: Option<String> },
}

// Long enough to skip files the user only passes through.
const BLAME_PREFETCH_DELAY: std::time::Duration = std::time::Duration::from_millis(300);

// Work nobody asked for yet (a blame, highlighting rows not drawn) may keep a core busy for a
// second or more; with two or fewer the window would compete with it, so it waits for the user.
pub(crate) fn spare_cores() -> bool {
    static SPARE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SPARE.get_or_init(|| std::thread::available_parallelism().is_ok_and(|n| n.get() > 2))
}

#[derive(Default)]
pub struct Workspace {
    turn: Option<turn::Review>,
    #[cfg(windows)]
    watcher: crate::workspace_watch::Watch,
    #[cfg(windows)]
    refresh_pending: bool,
    // The pending refresh also has to read the file or comparison shown.
    #[cfg(windows)]
    refresh_detail: bool,
    pub(super) side_paused: bool,
    deferred_trace: Option<(u64, Value)>,
    pub(crate) files: files::Browser,
    pub open: bool,
    pub(crate) markdown_chat_width: Option<f32>,
    pub(crate) sheet_opened: bool,
    pub revision: u64,
    pub detail_revision: u64,
    // An in-place refresh can replace the rows without changing the RPC generation.
    content_revision: usize,
    pub detail: Detail,
    origin: Option<FileTarget>,
    pub tab: String,
    pub cwd: String,
    pub path: String,
    pub old_path: Option<String>,
    pub listing: Value,
    pub status: Value,
    pub file: Value,
    pub review: Value,
    pub(crate) patch: Patch,
    recent_reviews: Vec<((String, Option<String>), Value, Patch)>,
    // A pane can stay in the same folder when the user changes agent or signs in again.
    preview_owner: (String, Option<String>, Option<String>),
    preview_thread: String,
    preview_agent_index: usize,
    recent_files: Vec<preview::RecentFile>,
    preparing: Option<preview::Preparing>,
    // The file on show comes from `recent_files`, and the core has not confirmed it yet.
    file_unconfirmed: bool,
    // The file on show has changed on disk since it was read.
    file_outdated: bool,
    // How often content was prepared rather than reused.
    #[cfg(test)]
    prepared: usize,
    pub(crate) side_hidden: bool,
    // A split pane reports the whole panel as available, so the tree or history
    // pane sizes its rows from the width the divider gives it.
    tree_width: Option<f32>,
    preview_width: Option<f32>,
    // Web PreviewPanel shows a file's history in place of its contents; this is the
    // file whose history is shown, so another file or a commit leaves it.
    preview_history: Option<String>,
    pub(crate) log: crate::git_history::History,
    pub commit: Value,
    pub(crate) blame: crate::blame::Blame,
    // The file shown and when to blame it ahead of time; see `prefetch_blame`.
    blame_prefetch: Option<(u64, std::time::Instant)>,
    pub lines: Vec<String>,
    pub(crate) code: crate::code_view::CodeView,
    // `code` waits for the source to be drawn; see `prepare_source`.
    code_pending: bool,
    pub markdown: Vec<Block>,
    pub(crate) markdown_ranges: Vec<(u32, u32)>,
    // Each heading's `#anchor` and the rendered row it starts, and an anchor to scroll to once
    // its file is shown.
    markdown_headings: Vec<(String, usize)>,
    markdown_anchor: Option<String>,
    // The rendered markdown row under the pointer in the last frame; its comment button shows
    // from the next frame on, as the pointer test only ends once the row is laid out.
    markdown_hover: Option<usize>,
    // One mono digit at a font size and font revision, for line number gutters.
    digit_width: Option<((u32, u64), f32)>,
    pub source: bool,
    pub actual: bool,
    pub image: Option<Rc<RefCell<Picture>>>,
    pub selection: Option<(String, u32, u32)>,
    pub note: String,
    parked_notes: Vec<review::NoteDraft>,
    note_context: Option<(u32, u32)>,
    stale_note: Option<(Option<String>, String)>,
    drafts_open: bool,
    // Confirmed appends since the latest metadata request.
    saved_notes: usize,
    pub(crate) note_marks: crate::review::Marks,
    pub(crate) notes_open: bool,
    pub(crate) note_jump: Option<(String, u32)>,
    pub(crate) note_drag: Option<String>,
    // The gutter cell of the selection's last line, where its comment form opens; set by each
    // frame that shows that line.
    pub(crate) note_anchor: Option<cpui::Response>,
    pub(crate) note_blocked: bool,
    pub(crate) after_save: Option<(String, u32, u32)>,
    note_attempt: Option<(Value, String)>,
    note_request: Option<u64>,
    pub lane: u16,
    pub(crate) graph_vertical: Option<f32>,
    pub(crate) graph_remainder: f32,
    pub(crate) graph_reveal: Option<u16>,
    pub(crate) trace_line: Option<u32>,
    pub(crate) find_pending: bool,
    pub(crate) find_epoch: u64,
    pub(crate) find_error: String,
    pub error: String,
    pub history_path: Option<String>,
    pub context_pending: bool,
    pub context_rows: usize,
    pub gaps: BTreeMap<usize, Value>,
}
impl Workspace {
    /// The folder of the Markdown file shown, which its relative links and images start from,
    /// as GitHub takes it: where the file was opened, not where a link in its path leads.
    fn markdown_base(&self) -> String {
        let file = self.path.replace('\\', "/");
        let file = if is_absolute(&file) {
            file
        } else {
            format!(
                "{}/{file}",
                self.cwd.replace('\\', "/").trim_end_matches('/')
            )
        };
        match file.rfind('/') {
            Some(at) => file[..at].to_owned(),
            None => file,
        }
    }
    fn heading_row(&self, anchor: &str) -> Option<usize> {
        let anchor = anchor.to_lowercase();
        self.markdown_headings
            .iter()
            .find(|(slug, _)| *slug == anchor)
            .map(|&(_, row)| row)
    }
    pub(crate) fn markdown_open(&self) -> bool {
        self.preview_open() && self.file["content"]["language"] == "markdown"
    }
    fn preview_open(&self) -> bool {
        self.tab == "files" && matches!(self.detail, Detail::File { .. })
    }
    fn repo_file_path(&self) -> Option<String> {
        if matches!(self.detail, Detail::File { .. }) {
            repo_file_path(
                self.status["root"].as_str()?,
                &self.cwd,
                self.file["resolvedPath"].as_str().unwrap_or(&self.path),
            )
        } else {
            Some(self.path.clone()).filter(|path| !path.is_empty())
        }
    }
    pub(crate) fn request_revision(&self, key: &str) -> u64 {
        if matches!(
            key,
            "workspace:files" | "workspace:status" | "workspace:log" | "workspace:find-commit"
        ) {
            self.revision
        } else {
            self.detail_revision
        }
    }
    fn file_target(&self) -> Option<FileTarget> {
        match &self.detail {
            Detail::File { blame } => Some(FileTarget::File {
                path: self.path.clone(),
                blame: *blame,
            }),
            Detail::WorktreeReview => Some(FileTarget::Review {
                path: self.path.clone(),
                old: self.old_path.clone(),
            }),
            _ => None,
        }
    }
    fn selection_generation(&self) -> (u64, usize) {
        (self.detail_revision, self.content_revision)
    }
    pub(crate) fn set_review(&mut self, mut value: Value) {
        self.content_revision += 1;
        self.code = Default::default();
        let rows = value
            .get_mut("rows")
            .and_then(Value::as_array_mut)
            .map(std::mem::take)
            .unwrap_or_default();
        let mut row_error = None;
        self.patch = Patch::new(
            rows.into_iter()
                .map(|mut row| {
                    let line =
                        |field: &str| row[field].as_u64().and_then(|n| u32::try_from(n).ok());
                    let old_line = line("oldLine");
                    let new_line = line("newLine");
                    let kind = serde::Deserialize::deserialize(&row["kind"]);
                    // Keep legacy display tolerance, but a malformed row must still block expansion.
                    if row_error.is_none()
                        && (kind.is_err()
                            || !row["text"].is_string()
                            || (old_line.is_none() && !row["oldLine"].is_null())
                            || (new_line.is_none() && !row["newLine"].is_null()))
                    {
                        row_error = serde_json::from_value::<GitReviewRow>(row.clone())
                            .err()
                            .map(|e| e.to_string());
                    }
                    GitReviewRow {
                        old_line,
                        new_line,
                        kind: kind.unwrap_or(arco_proto::rpc::GitReviewRowKind::Context),
                        text: match row.get_mut("text").map(Value::take) {
                            Some(Value::String(text)) => text,
                            _ => String::new(),
                        },
                    }
                })
                .collect(),
        );
        self.patch.row_error = row_error;
        self.review = value;
        self.index_gaps();
        self.restore_note();
    }

    fn cache_review(&mut self) {
        let mut review = self.review.take();
        let mut patch = std::mem::take(&mut self.patch);
        if self.detail != Detail::WorktreeReview || !review["snapshot"].is_string() {
            return;
        }
        if let Some((gaps, largest)) = patch.base.take() {
            // Each index refers to the state at insertion time, so undo in reverse.
            for range in patch.insertions.drain(..).rev() {
                patch.rows.drain(range);
            }
            patch.largest = largest;
            review["gaps"] = gaps;
        } else {
            // A folded patch cannot reuse a maximum that included expanded context.
            patch.cached_width = self.code.take_diff_width();
        }
        // Move ownership on navigation. This keeps fresh notes and metadata without
        // cloning a large patch on every refresh or cache hit.
        let key = (std::mem::take(&mut self.path), self.old_path.take());
        self.recent_reviews.retain(|(cached, ..)| cached != &key);
        if self.recent_reviews.len() == 3 {
            self.recent_reviews.remove(0);
        }
        self.recent_reviews.push((key, review, patch));
    }

    fn restore_review(&mut self) -> Option<Value> {
        let at = self
            .recent_reviews
            .iter()
            .position(|((path, old), ..)| path == &self.path && old == &self.old_path)?;
        (_, self.review, self.patch) = self.recent_reviews.remove(at);
        if let Some(width) = self.patch.cached_width.take() {
            self.code.restore_diff_width(width);
        }
        self.index_gaps();
        self.restore_note();
        Some(self.review["snapshot"].clone())
    }

    pub(crate) fn insert_context(
        &mut self,
        old: u32,
        new: u32,
        count: u32,
        value: Value,
    ) -> Result<(), String> {
        // The metadata has an empty row array. Validate it before lending the patch.
        let mut review: GitReviewResult =
            serde_json::from_value(self.review.clone()).map_err(|e| e.to_string())?;
        if let Some(error) = &self.patch.row_error {
            return Err(error.clone());
        }
        let rows = serde_json::from_value(value).map_err(|e| e.to_string())?;
        review.rows = std::mem::take(&mut self.patch.rows);
        let result = expand_context(&mut review, old, new, count, rows);
        self.patch.rows = std::mem::take(&mut review.rows);
        let range = result?;
        self.content_revision += 1;
        let inserted = &self.patch.rows[range.clone()];
        self.code.inserted(inserted);
        if self.patch.base.is_none() {
            self.patch.base = Some((self.review["gaps"].take(), self.patch.largest));
        }
        for (max, n) in self.patch.largest.iter_mut().zip(largest_lines(inserted)) {
            *max = (*max).max(n);
        }
        self.patch.insertions.push(range);
        // Normalize optional metadata exactly as the original whole-review conversion did.
        self.review = json!(review);
        self.context_rows += count as usize;
        self.index_gaps();
        Ok(())
    }

    fn begin_detail(&mut self, detail: Detail, path: String, old: Option<String>) {
        self.park_note();
        self.saved_notes = 0;
        self.cache_file();
        self.cache_review();
        if self.path != path {
            self.source = false;
        }
        if matches!(detail, Detail::Commit(_)) && matches!(self.tab.as_str(), "history" | "graph") {
            self.side_hidden = false;
        }
        let keep_commit = detail
            .commit_id()
            .is_some_and(|id| self.detail.commit_id() == Some(id));
        self.detail_revision += 1;
        self.detail = detail;
        self.path = path;
        self.old_path = old;
        self.file = Value::Null;
        if !keep_commit {
            self.commit = Value::Null;
        }
        self.preparing = None;
        self.file_unconfirmed = false;
        self.file_outdated = false;
        self.clear_content();
        self.markdown_anchor = None;
        self.markdown_hover = None;
        self.blame.reset();
        self.trace_line = None;
        self.note_marks = Default::default();
        self.notes_open = false;
        self.note_jump = None;
        self.context_pending = false;
        self.context_rows = 0;
        self.gaps.clear();
        self.error.clear();
    }
    fn log_params(&self, start: usize) -> arco_proto::rpc::GitLogParams {
        arco_proto::rpc::GitLogParams {
            cwd: self.cwd.clone(),
            path: self.history_path.clone(),
            scope: self.history_path.is_none().then_some(self.log.scope),
            start: start as u32,
            count: 100,
            lane_start: Some(self.lane),
            lane_count: Some(
                if matches!(self.tab.as_str(), "history" | "graph") && self.history_path.is_none() {
                    64
                } else {
                    0
                },
            ),
        }
    }
    pub(crate) fn index_gaps(&mut self) {
        self.note_marks.rebuild(&self.review);
        self.gaps = self.review["gaps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|gap| Some((gap["beforeRow"].as_u64()? as usize, gap.clone())))
            .collect();
    }
}
// Web DiffLegend: `text-2xs` before and after pills in the diff colours.
fn diff_legend(ui: &mut Ui<'_>) {
    let palette = assets::current_palette();
    ui.row().gap(4).items_center().children(|ui| {
        for (fill, color, sign, label) in [
            (
                "diffDeletion",
                "diffDeletionForeground",
                "−",
                "changes.before",
            ),
            (
                "diffAddition",
                "diffAdditionForeground",
                "+",
                "changes.after",
            ),
        ] {
            ui.row()
                .px(6)
                .py(2)
                .rounded(4)
                .bg(assets::color(&palette[fill]))
                .children(|ui| {
                    ui.text(format!("{sign} {}", assets::t(label)))
                        .text_size(11.)
                        .text_color(assets::color(&palette[color]));
                });
        }
    });
}
// Web Spinner: muted and centered, `pad` above and below.
fn loading_spinner(ui: &mut Ui<'_>, pad: f32, size: f32) {
    ui.row().w_fill().py(pad).justify_center().children(|ui| {
        crate::activity::loading(ui, size);
    });
}
// Web `Button size="xs" variant="ghost"`: 24 px with the arrow and "back".
fn back_button(ui: &mut Ui<'_>) -> bool {
    let icon = assets::icon(ui, "arrow-left", false);
    let mut theme = ui.theme();
    theme.control_height_sm = 24.;
    theme.font_size_sm = 12.;
    theme.muted = assets::color(&assets::current_palette()["accent"]);
    ui.with_theme(theme, |ui| {
        ui.button(assets::t("git.back"))
            .icon(&icon)
            .icon_size(14.)
            .ghost()
            .small()
            .clicked()
    })
}
// Web's notice under a preview or diff: `border-t px-4 py-1.5 text-xs text-muted-foreground`.
fn bottom_notice(ui: &mut Ui<'_>, text: &str, px: f32) {
    let background = ui.theme().background.alpha(0.95);
    ui.separator();
    ui.row()
        .w_fill()
        .px(px)
        .py(6)
        .bg(background)
        .children(|ui| {
            ui.text(text).text_sm().muted().w_fill();
        });
}
// Web GitReview gap: an `h-5 border-y border-border/60 bg-accent/50 px-2 gap-1` strip holding
// `h-5 w-7` ghost icon buttons.
fn expand_strip(ui: &mut Ui<'_>, disabled: bool) -> bool {
    let accent = assets::color(&assets::current_palette()["accent"]);
    let separator = ui.theme().border.alpha(0.6);
    let muted = ui.theme().muted_foreground;
    let icon = assets::icon_color_at(ui, "plus", false, muted, 12.);
    let label = assets::t("native.expandContext");
    ui.column()
        .w_fill()
        .h(20)
        .bg(accent.alpha(0.5))
        .children(|ui| {
            ui.row().w_fill().h(1).bg(separator).children(|_| {});
            let clicked = ui
                .row()
                .w_fill()
                .h(18)
                .px(8)
                .gap(4)
                .items_center()
                .disabled(disabled)
                .children(|ui| {
                    ui.row().w(28).h(18).children(|ui| {
                        let response = ui.action_row(label, None, |ui, response| {
                            let fill = if response.hovered() {
                                accent
                            } else {
                                accent.alpha(0.)
                            };
                            ui.row()
                                .w_fill()
                                .h(18)
                                .rounded(4)
                                .bg(fill)
                                .center()
                                .children(|ui| {
                                    ui.image(&icon).size(12, 12);
                                });
                        });
                        ui.tooltip(&response, label);
                        response.clicked()
                    })
                });
            ui.row().w_fill().h(1).bg(separator).children(|_| {});
            clicked && !disabled
        })
}
fn decimal_digits(n: usize) -> u32 {
    n.max(1).ilog10() + 1
}

mod markdown;
use markdown::{is_absolute, markdown_headings, markdown_target};

// Web `formatBytes`: whole bytes, one decimal below 10 KB and for MB, `.0` dropped.
pub(crate) fn format_bytes(n: u64) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    let (unit, div, decimal) = if n < 1024 * 1024 {
        ("KB", 1024, n < 10 * 1024)
    } else {
        ("MB", 1024 * 1024, true)
    };
    if !decimal {
        return format!("{} {unit}", (n * 2 + div) / (2 * div));
    }
    let tenths = (u128::from(n) * 20 + u128::from(div)) / (2 * u128::from(div));
    if tenths.is_multiple_of(10) {
        format!("{} {unit}", tenths / 10)
    } else {
        format!("{}.{} {unit}", tenths / 10, tenths % 10)
    }
}
fn repo_file_path(root: &str, cwd: &str, resolved: &str) -> Option<String> {
    if root.is_empty() {
        return None;
    }
    let full = crate::review::path(cwd, resolved);
    let normalized = full
        .strip_prefix(r"\\?\")
        .unwrap_or(&full)
        .replace('\\', "/");
    let root = root
        .strip_prefix(r"\\?\")
        .unwrap_or(root)
        .replace('\\', "/");
    let windows = root.starts_with("//") || root.as_bytes().get(1) == Some(&b':');
    let root: Vec<_> = root.split('/').filter(|part| !part.is_empty()).collect();
    let parts: Vec<_> = normalized
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() <= root.len()
        || !root
            .iter()
            .zip(&parts)
            .all(|(a, b)| a == b || windows && a.to_lowercase() == b.to_lowercase())
    {
        return None;
    }
    Some(parts[root.len()..].join("/"))
}
#[derive(Default)]
pub(crate) struct Patch {
    pub(crate) rows: Vec<GitReviewRow>,
    row_error: Option<String>,
    largest: [u32; 2],
    base: Option<(Value, [u32; 2])>,
    cached_width: Option<crate::code_view::DiffWidth>,
    insertions: Vec<std::ops::Range<usize>>,
}
impl Patch {
    fn new(rows: Vec<GitReviewRow>) -> Self {
        Self {
            largest: largest_lines(&rows),
            rows,
            ..Default::default()
        }
    }
}
fn largest_lines(rows: &[GitReviewRow]) -> [u32; 2] {
    rows.iter().fold([0, 0], |[a, b], r| {
        [
            a.max(r.old_line.unwrap_or(0)),
            b.max(r.new_line.unwrap_or(0)),
        ]
    })
}

pub(crate) fn expand_context(
    review: &mut arco_proto::rpc::GitReviewResult,
    old_line: u32,
    new_line: u32,
    count: u32,
    rows: Vec<arco_proto::rpc::GitReviewRow>,
) -> Result<std::ops::Range<usize>, String> {
    let index = review
        .gaps
        .iter()
        .position(|gap| {
            old_line
                .checked_sub(gap.old_line)
                .zip(new_line.checked_sub(gap.new_line))
                .is_some_and(|(old, new)| old == new && gap.count.is_none_or(|count| old < count))
        })
        .ok_or("The context gap is no longer present.")?;
    let gap = review.gaps[index].clone();
    let offset = old_line - gap.old_line;
    let before = gap.before_row as usize;
    if rows.len() > count as usize
        || before > review.rows.len()
        || gap
            .count
            .is_some_and(|remaining| rows.len() as u32 > remaining - offset)
        || !valid_context_rows(&rows, old_line, new_line)
    {
        return Err("The context does not match the displayed gap.".into());
    }
    let added = rows.len() as u32;
    let ended = added < count
        || gap
            .count
            .is_some_and(|remaining| offset + added >= remaining);
    review.gaps.remove(index);
    for other in &mut review.gaps {
        if other.before_row as usize >= before {
            other.before_row += added;
        }
    }
    if offset > 0 {
        review.gaps.push(arco_proto::rpc::GitReviewGap {
            count: Some(offset),
            ..gap.clone()
        });
    }
    if !ended {
        review.gaps.push(arco_proto::rpc::GitReviewGap {
            before_row: gap.before_row + added,
            old_line: old_line + added,
            new_line: new_line + added,
            count: gap.count.map(|remaining| remaining - offset - added),
        });
    }
    review.gaps.sort_unstable_by_key(|gap| gap.before_row);
    review.rows.splice(before..before, rows);
    Ok(before..before + added as usize)
}

fn valid_context_rows(
    rows: &[arco_proto::rpc::GitReviewRow],
    old_line: u32,
    new_line: u32,
) -> bool {
    !rows.iter().enumerate().any(|(offset, row)| {
        row.kind != arco_proto::rpc::GitReviewRowKind::Context
            || row.old_line != old_line.checked_add(offset as u32)
            || row.new_line != new_line.checked_add(offset as u32)
    })
}

mod annotations;
mod navigation;
mod panel;
mod preview;
mod responses;
mod source;
mod toolbar;
pub(crate) mod turn;
/// Reading Markdown temporarily borrows a quarter of the visible chat width.
pub(crate) fn markdown_split(available: f32, ordinary: f32, manual: Option<f32>) -> f32 {
    manual
        .unwrap_or(ordinary * 0.75)
        .clamp(320., (available - 341.).max(320.))
}
pub(crate) const GIT_MIN_WIDTH: f32 = 440.;

pub(crate) fn git_chat_width(available: f32, max: f32, saved: Option<f32>) -> f32 {
    saved
        .unwrap_or_else(|| (available.min(max) * 0.6).round())
        .clamp(320., (available - GIT_MIN_WIDTH - 1.).max(320.))
}

pub fn chat_width(available: f32, max: f32, saved: Option<f32>) -> f32 {
    saved
        .unwrap_or_else(|| (available.min(max) * 0.5).max(320.))
        .clamp(320., (available - 340.).max(320.))
}

#[cfg(test)]
mod tests;
