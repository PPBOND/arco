use crate::{
    Conversation,
    application::Pending,
    assets,
    document::{Block, Picture},
};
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
    #[cfg(windows)]
    watcher: crate::workspace_watch::Watch,
    #[cfg(windows)]
    refresh_pending: bool,
    pub(crate) files: files::Browser,
    pub open: bool,
    pub(crate) markdown_chat_width: Option<f32>,
    pub(crate) sheet_opened: bool,
    pub revision: u64,
    pub detail_revision: u64,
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
    recent_reviews: Vec<((String, Option<String>), Value)>,
    pub(crate) side_hidden: bool,
    caption: f32,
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
    pub(crate) note_marks: crate::review::Marks,
    pub(crate) notes_open: bool,
    pub(crate) note_jump: Option<(String, u32)>,
    pub(crate) note_drag: Option<String>,
    // The gutter cell of the selection's last line, where its comment form opens; set by each
    // frame that shows that line.
    pub(crate) note_anchor: Option<cpui::Response>,
    pub(crate) note_blocked: bool,
    note_attempt: Option<(Value, String)>,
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
        let file = if absolute(&file) {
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
    fn begin_detail(&mut self, detail: Detail, path: String, old: Option<String>) {
        let keep_commit = detail
            .commit_id()
            .is_some_and(|id| self.detail.commit_id() == Some(id));
        self.detail_revision += 1;
        self.detail = detail;
        self.path = path;
        self.old_path = old;
        self.file = Value::Null;
        self.review = Value::Null;
        if !keep_commit {
            self.commit = Value::Null;
        }
        self.image = None;
        self.lines.clear();
        self.code = crate::code_view::CodeView::default();
        self.markdown.clear();
        self.markdown_ranges.clear();
        self.markdown_headings.clear();
        self.markdown_anchor = None;
        self.markdown_hover = None;
        self.blame.reset();
        self.trace_line = None;
        self.selection = None;
        self.note_marks = Default::default();
        self.notes_open = false;
        self.note_jump = None;
        self.note_drag = None;
        self.note_anchor = None;
        self.note_blocked = false;
        self.note_attempt = None;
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
        ui.spinner()
            .size(size)
            .aria_label(assets::t("common.loading"));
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
fn absolute(path: &str) -> bool {
    path.starts_with('/') || path.as_bytes().get(1) == Some(&b':')
}
/// The file a relative Markdown link in the folder `base` names, with `.` and `..` resolved
/// here as the core reads no path with `..` in it, and relative to `cwd` when inside it.
fn markdown_target(cwd: &str, base: &str, href: &str) -> String {
    let href = href.replace('\\', "/");
    if absolute(&href) {
        return href;
    }
    let base = base.replace('\\', "/");
    let mut parts: Vec<&str> = base.trim_end_matches('/').split('/').collect();
    for part in href.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.len() > 1 => {
                parts.pop();
            }
            ".." => {}
            other => parts.push(other),
        }
    }
    let path = parts.join("/");
    let root = format!("{}/", cwd.replace('\\', "/").trim_end_matches('/'));
    let windows = root.as_bytes().get(1) == Some(&b':');
    let inside = path
        .get(..root.len())
        .is_some_and(|head| head == root || windows && head.eq_ignore_ascii_case(&root));
    if inside {
        path[root.len()..].to_owned()
    } else {
        path
    }
}
/// A heading's anchor as GitHub writes it: lower case, spaces to `-`, other punctuation gone.
fn heading_slug(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            c if c.is_alphanumeric() => Some(c),
            _ => None,
        })
        .collect()
}
fn atx_heading(line: &str) -> Option<&str> {
    let level = line.bytes().take_while(|&b| b == b'#').count();
    let rest = &line[level..];
    ((1..=6).contains(&level) && (rest.is_empty() || rest.starts_with([' ', '\t'])))
        .then(|| rest.trim().trim_end_matches('#').trim_end())
}
fn setext_underline(line: &str) -> bool {
    let line = line.trim();
    !line.is_empty() && (line.bytes().all(|b| b == b'=') || line.bytes().all(|b| b == b'-'))
}
/// Each heading's anchor, numbered on repeats as GitHub does, and the rendered row its line
/// falls in, in one pass over the source.
fn markdown_headings(lines: &[String], ranges: &[(u32, u32)]) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut seen: std::collections::HashMap<String, usize> = Default::default();
    let mut fence: Option<&str> = None;
    let mut row = 0;
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if let Some(open) = fence {
            if trimmed.starts_with(open) {
                fence = None;
            }
            continue;
        }
        if let Some(open) = ["```", "~~~"].into_iter().find(|f| trimmed.starts_with(*f)) {
            fence = Some(open);
            continue;
        }
        let text = match atx_heading(trimmed) {
            Some(text) => text,
            None if !trimmed.trim().is_empty()
                && lines.get(i + 1).is_some_and(|next| setext_underline(next)) =>
            {
                trimmed.trim_end()
            }
            None => continue,
        };
        let number = i as u32 + 1;
        while ranges.get(row).is_some_and(|&(_, end)| end < number) {
            row += 1;
        }
        if row == ranges.len() {
            break;
        }
        let slug = heading_slug(text);
        let repeat = seen.entry(slug.clone()).or_default();
        let anchor = match *repeat {
            0 => slug,
            n => format!("{slug}-{n}"),
        };
        *repeat += 1;
        out.push((anchor, row));
    }
    out
}
// Web `formatBytes`: whole bytes, one decimal below 10 KB and for MB, `.0` dropped.
fn format_bytes(n: u64) -> String {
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
    let tenths = (n * 20 + div) / (2 * div);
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
    let root: Vec<_> = root.split('/').filter(|part| !part.is_empty()).collect();
    let parts: Vec<_> = normalized
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() <= root.len()
        || !root
            .iter()
            .zip(&parts)
            .all(|(a, b)| a.to_lowercase() == b.to_lowercase())
    {
        return None;
    }
    Some(parts[root.len()..].join("/"))
}
pub(crate) fn expand_context(
    review: &mut arco_proto::rpc::GitReviewResult,
    old_line: u32,
    new_line: u32,
    count: u32,
    rows: Vec<arco_proto::rpc::GitReviewRow>,
) -> Result<(), String> {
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
        || rows.iter().enumerate().any(|(offset, row)| {
            row.kind != arco_proto::rpc::GitReviewRowKind::Context
                || row.old_line != old_line.checked_add(offset as u32)
                || row.new_line != new_line.checked_add(offset as u32)
        })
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
    Ok(())
}

impl Conversation {
    #[cfg(windows)]
    pub(crate) fn watch_workspace(&mut self, ui: &mut Ui<'_>, regained: bool) {
        if !self.workspace.open {
            self.workspace.watcher = Default::default();
            self.workspace.refresh_pending = false;
            return;
        }
        if !ui.window_focused() || !self.product.connected {
            return;
        }
        self.workspace.refresh_pending |=
            self.workspace.watcher.poll(&self.workspace.cwd, ui) || regained;
        if !self.workspace.refresh_pending {
            return;
        }
        // Keep the last read in flight useful during a burst of saves. Its
        // reply wakes the next frame and a single refresh picks up the tail.
        if self.product.pending.values().any(|request| match request {
            Pending::Data(
                key @ ("workspace:status" | "workspace:review" | "workspace:file"),
                generation,
                _,
            ) => *generation == self.workspace.request_revision(key),
            Pending::ReviewNote { generation, .. } => *generation == self.workspace.detail_revision,
            _ => false,
        }) {
            return;
        }
        self.workspace.refresh_pending = false;
        self.refresh_open_workspace();
    }
    fn workspace_fetch(&mut self, method: &'static str, params: Value, key: &'static str) {
        if key == "workspace:log" {
            self.workspace.log.begin(
                params["start"].as_u64().unwrap_or(0) as usize,
                crate::git_history::Lanes {
                    start: params["laneStart"]
                        .as_u64()
                        .unwrap_or(0)
                        .min(u16::MAX as u64) as u16,
                    count: params["laneCount"].as_u64().unwrap_or(0).min(64) as u16,
                },
            );
        }
        let revision = self.product.revisions.entry(key).or_default();
        *revision += 1;
        let revision = *revision;
        self.rpc(
            method,
            params,
            Pending::Data(key, self.workspace.request_revision(key), revision),
        );
    }
    pub(crate) fn show_workspace(&mut self, tab: &str) {
        let cwd = self
            .product
            .thread
            .as_ref()
            .and_then(|t| t.cwd.clone())
            .unwrap_or_else(|| self.product.cwd.clone());
        self.show_workspace_at(tab, cwd);
    }
    pub(crate) fn show_workspace_at(&mut self, tab: &str, cwd: String) {
        self.close_child();
        let revision = self.workspace.revision + 1;
        let detail_revision = self.workspace.detail_revision + 1;
        if cwd != self.workspace.cwd {
            self.workspace = Workspace::default();
            self.workspace.detail_revision = detail_revision;
        }
        self.workspace.open = true;
        self.workspace.revision = revision;
        self.workspace.find_pending = false;
        self.workspace.find_error.clear();
        self.workspace.cwd = cwd;
        self.workspace.tab = tab.into();
        self.workspace.error.clear();
        match tab {
            "files" => self.workspace_files_start(),
            "changes" => {
                self.workspace_files_status_start();
                self.workspace_fetch(
                    "workspace.gitStatus",
                    json!({"cwd":self.workspace.cwd}),
                    "workspace:status",
                );
                if self.workspace.detail != Detail::WorktreeReview {
                    self.open_known_change();
                }
            }
            "history" | "graph" => {
                self.history(false);
                if !self.workspace.cwd.is_empty() && self.workspace.status["root"].is_null() {
                    self.workspace_fetch(
                        "workspace.gitStatus",
                        json!({"cwd":self.workspace.cwd}),
                        "workspace:status",
                    );
                }
            }
            _ => {}
        }
    }
    fn history(&mut self, file: bool) {
        self.workspace.history_path = file.then(|| {
            self.workspace
                .repo_file_path()
                .unwrap_or_else(|| self.workspace.path.clone())
        });
        self.workspace.log.reset();
        self.workspace.lane = 0;
        self.workspace.graph_vertical = None;
        self.workspace.graph_remainder = 0.;
        self.workspace.graph_reveal = None;
        self.workspace_fetch(
            "workspace.gitLog",
            json!(self.workspace.log_params(0)),
            "workspace:log",
        );
    }
    pub(crate) fn read_file(&mut self, path: String) {
        self.open_file_target(FileTarget::File { path, blame: false });
    }
    fn open_file_target(&mut self, target: FileTarget) {
        self.workspace.origin = None;
        match target {
            FileTarget::File { path, blame } => {
                self.workspace
                    .begin_detail(Detail::File { blame }, path, None);
                self.workspace_fetch(
                    "workspace.readFile",
                    json!({"cwd":self.workspace.cwd,"path":self.workspace.path}),
                    "workspace:file",
                );
            }
            FileTarget::Review { path, old } => {
                self.workspace
                    .begin_detail(Detail::WorktreeReview, path, old);
                let mut params = json!({"cwd":self.workspace.cwd,"path":self.workspace.path,"oldPath":self.workspace.old_path});
                // Like the web view, show the last result at once and let the core
                // confirm its snapshot instead of resending unchanged rows.
                let key = (self.workspace.path.clone(), self.workspace.old_path.clone());
                if let Some((_, review)) = self
                    .workspace
                    .recent_reviews
                    .iter()
                    .find(|(at, _)| *at == key)
                {
                    params["knownSnapshot"] = review["snapshot"].clone();
                    self.workspace.review = review.clone();
                    self.workspace.index_gaps();
                }
                self.workspace_fetch("workspace.gitReview", params, "workspace:review");
            }
        }
    }
    fn read_diff(&mut self, path: String, old: Option<String>, commit: Option<String>) {
        if let Some(id) = commit {
            self.workspace
                .begin_detail(Detail::CommitDiff(id.clone()), path, old);
            self.workspace_fetch("workspace.gitCommitDiff",json!({"cwd":self.workspace.cwd,"path":self.workspace.path,"oldPath":self.workspace.old_path,"id":id}),"workspace:commit-diff");
        } else {
            self.open_file_target(FileTarget::Review { path, old });
        }
    }
    fn open_commit(&mut self, id: String) {
        if id.is_empty() {
            return;
        }
        if let Some(target) = self.workspace.file_target() {
            self.workspace.origin = Some(target);
        }
        self.workspace
            .begin_detail(Detail::Commit(id.clone()), String::new(), None);
        self.workspace_fetch(
            "workspace.gitCommit",
            json!({"cwd":self.workspace.cwd,"id":id}),
            "workspace:commit",
        );
    }
    fn back_detail(&mut self) {
        match self.workspace.detail.clone() {
            Detail::CommitDiff(id) => {
                self.workspace
                    .begin_detail(Detail::Commit(id.clone()), String::new(), None);
                if self.workspace.commit.is_null() {
                    self.workspace_fetch(
                        "workspace.gitCommit",
                        json!({"cwd":self.workspace.cwd,"id":id}),
                        "workspace:commit",
                    );
                }
            }
            Detail::Commit(_) => {
                if let Some(target) = self.workspace.origin.take() {
                    self.open_file_target(target);
                } else {
                    self.workspace
                        .begin_detail(Detail::Empty, String::new(), None);
                }
            }
            Detail::File { .. } | Detail::WorktreeReview => {
                self.workspace
                    .begin_detail(Detail::Empty, String::new(), None);
            }
            _ => {}
        }
    }
    pub(crate) fn refresh_workspace_after_history(&mut self, cwd: &str) {
        if crate::sidebar::path_key(cwd) != crate::sidebar::path_key(&self.workspace.cwd) {
            return;
        }
        self.workspace_files_invalidate();
        self.workspace_files_status_start();
        self.workspace_fetch(
            "workspace.gitStatus",
            json!({"cwd":cwd}),
            "workspace:status",
        );
        if matches!(
            self.workspace.detail,
            Detail::File { .. } | Detail::WorktreeReview
        ) {
            self.reload_detail();
        }
    }
    /// A turn that ended in the open folder may have changed it, so its file list, Git status
    /// and the file or change shown are read again. A file keeps its view and scroll position
    /// until the new text arrives.
    pub(crate) fn refresh_workspace_after_turn(&mut self, cwd: Option<&str>) {
        let Some(cwd) = cwd else {
            return;
        };
        if !self.workspace.open
            || crate::sidebar::path_key(cwd) != crate::sidebar::path_key(&self.workspace.cwd)
        {
            return;
        }
        self.refresh_open_workspace();
    }

    fn refresh_open_workspace(&mut self) {
        self.workspace_files_invalidate();
        self.workspace_files_status_start();
        self.workspace_fetch(
            "workspace.gitStatus",
            json!({"cwd":self.workspace.cwd}),
            "workspace:status",
        );
        if matches!(self.workspace.tab.as_str(), "history" | "graph") {
            self.workspace.log.revalidate();
        }
        match self.workspace.detail {
            Detail::File { .. } => self.workspace_fetch(
                "workspace.readFile",
                json!({"cwd":self.workspace.cwd,"path":self.workspace.path}),
                "workspace:file",
            ),
            Detail::WorktreeReview => self.workspace_fetch("workspace.gitReview",
                json!({"cwd":self.workspace.cwd,"path":self.workspace.path,"oldPath":self.workspace.old_path,
                    "knownSnapshot":self.workspace.review["snapshot"]}), "workspace:review"),
            _ => {}
        }
    }
    fn reload_detail(&mut self) {
        match self.workspace.detail.clone() {
            Detail::File { .. } | Detail::WorktreeReview => {
                if let Some(target) = self.workspace.file_target() {
                    self.open_file_target(target);
                }
            }
            Detail::Commit(id) => self.open_commit(id),
            Detail::CommitDiff(id) => self.read_diff(
                self.workspace.path.clone(),
                self.workspace.old_path.clone(),
                Some(id),
            ),
            Detail::Empty => {}
        }
    }
    fn request_blame(&mut self) {
        self.request_blame_range(0, 200);
    }
    // Blame walks history back to where each line began, which can take most of a second in a
    // large, old file. A file the user stays on is blamed in the background, so turning blame on
    // reads the core's cache, or waits only for the rest of a walk already under way.
    fn prefetch_blame(&mut self, ui: &mut Ui<'_>) {
        if let Some(wait) = self.prefetch_blame_at(std::time::Instant::now()) {
            ui.request_repaint_after(wait);
        }
    }
    /// Sends the prefetch once it is due; otherwise returns how long to wait.
    fn prefetch_blame_at(&mut self, now: std::time::Instant) -> Option<std::time::Duration> {
        let (generation, due) = self.workspace.blame_prefetch?;
        if generation != self.workspace.detail_revision
            || self.workspace.detail != (Detail::File { blame: false })
        {
            self.workspace.blame_prefetch = None;
            return None;
        }
        if due > now {
            return Some(due - now);
        }
        self.workspace.blame_prefetch = None;
        let path = self.workspace.repo_file_path()?;
        // The same lines as the first request of `request_blame`, so it finds them cached.
        self.fetch(
            "workspace.gitBlame",
            json!(arco_proto::rpc::GitBlameParams {
                cwd: self.workspace.cwd.clone(),
                path,
                start_line: 1,
                end_line: 400,
                prefetch: Some(true),
            }),
            "ignore",
        );
        None
    }
    fn request_blame_range(&mut self, first: usize, end: usize) {
        if self.workspace.detail != (Detail::File { blame: true }) {
            return;
        }
        let Some((start_line, end_line)) =
            self.workspace
                .blame
                .request(first, end, self.workspace.lines.len())
        else {
            return;
        };
        self.rpc(
            "workspace.gitBlame",
            json!(arco_proto::rpc::GitBlameParams {
                cwd: self.workspace.cwd.clone(),
                path: self
                    .workspace
                    .repo_file_path()
                    .unwrap_or_else(|| self.workspace.path.clone()),
                start_line,
                end_line,
                prefetch: None,
            }),
            Pending::Blame {
                generation: self.workspace.detail_revision,
                epoch: self.workspace.blame.epoch,
            },
        );
    }
    pub(crate) fn blame_reply(&mut self, generation: u64, epoch: u64, value: Value) {
        if generation != self.workspace.detail_revision
            || epoch != self.workspace.blame.epoch
            || self.workspace.detail != (Detail::File { blame: true })
        {
            return;
        }
        match serde_json::from_value(value) {
            Ok(result) => self
                .workspace
                .blame
                .receive(result, self.workspace.file["review"]["snapshot"].as_str()),
            Err(error) => self.workspace.blame.fail(error.to_string()),
        }
    }
    pub(crate) fn workspace_reply(&mut self, key: &str, revision: u64, mut value: Value) {
        if revision != self.workspace.request_revision(key) {
            return;
        }
        match key {
            "workspace:files" => self.workspace.listing = value,
            "workspace:status" => {
                self.workspace.status = value;
                self.workspace_files_status();
            }
            "workspace:file" if matches!(self.workspace.detail, Detail::File { .. }) => {
                if value == self.workspace.file {
                    return;
                }
                if self.workspace.selection.is_some()
                    && self.workspace.file["review"]["snapshot"].is_string()
                    && self.workspace.file["review"]["snapshot"] != value["review"]["snapshot"]
                {
                    self.workspace.note_blocked = true;
                }
                let preview = match serde_json::from_value::<arco_proto::rpc::WorkspaceFileResult>(
                    value.clone(),
                ) {
                    Ok(preview) => preview,
                    Err(error) => {
                        self.workspace.error = error.to_string();
                        return;
                    }
                };
                self.workspace.image = None;
                self.workspace.lines.clear();
                self.workspace.markdown.clear();
                self.workspace.markdown_ranges.clear();
                self.workspace.markdown_headings.clear();
                match preview.content {
                    arco_proto::rpc::FilePreviewContent::Text { text, language, .. } => {
                        self.workspace.lines = text.lines().map(str::to_owned).collect();
                        self.workspace
                            .code
                            .source(&text, language.as_deref().unwrap_or(""));
                        if language.as_deref() == Some("markdown") {
                            (self.workspace.markdown, self.workspace.markdown_ranges) =
                                crate::document::markdown_with_ranges(&text);
                            self.workspace.markdown_headings = markdown_headings(
                                &self.workspace.lines,
                                &self.workspace.markdown_ranges,
                            );
                        }
                    }
                    arco_proto::rpc::FilePreviewContent::Image { mime_type, base64 } => {
                        self.workspace.image = Some(Rc::new(RefCell::new(Picture::Encoded {
                            mime: mime_type,
                            data: base64,
                        })));
                    }
                    arco_proto::rpc::FilePreviewContent::Unsupported { .. } => {}
                }
                self.workspace.note_marks.rebuild(&value["review"]);
                self.workspace.file = value;
                self.workspace.blame_prefetch = (self.workspace.detail
                    == (Detail::File { blame: false })
                    && self.workspace.file["review"].is_object()
                    && !self.workspace.lines.is_empty()
                    && spare_cores())
                .then(|| {
                    (
                        self.workspace.detail_revision,
                        std::time::Instant::now() + BLAME_PREFETCH_DELAY,
                    )
                });
                if self.workspace.detail == (Detail::File { blame: true }) {
                    if self.workspace.file["review"].is_object() {
                        self.workspace.source = true;
                        self.request_blame();
                    } else {
                        self.workspace.detail = Detail::File { blame: false };
                    }
                }
            }
            "workspace:review" if self.workspace.detail == Detail::WorktreeReview => {
                if self.workspace.selection.is_some()
                    && self.workspace.review["snapshot"].is_string()
                    && self.workspace.review["snapshot"] != value["snapshot"]
                {
                    self.workspace.note_blocked = true;
                }
                let key = (self.workspace.path.clone(), self.workspace.old_path.clone());
                let recent = &mut self.workspace.recent_reviews;
                if let Some(at) = recent.iter().position(|(cached, _)| *cached == key) {
                    let (_, cached) = recent.remove(at);
                    if cached["snapshot"] == value["snapshot"] {
                        value["rows"] = cached["rows"].clone();
                        value["gaps"] = cached["gaps"].clone();
                    }
                }
                recent.push((key, value.clone()));
                if recent.len() > 3 {
                    recent.remove(0);
                }
                self.workspace.review = value;
                self.workspace.index_gaps();
            }
            "workspace:commit-diff" if matches!(self.workspace.detail, Detail::CommitDiff(_)) => {
                value["snapshot"] = json!(self.workspace.detail.commit_id());
                self.workspace.review = value;
                self.workspace.index_gaps();
            }
            "workspace:log" => self.workspace.log.receive(value),
            "workspace:find-commit" => self.commit_found(value),
            "workspace:trace" => self.trace_line_reply(value),
            "workspace:commit" if matches!(self.workspace.detail, Detail::Commit(_)) => {
                let Some(id) = value["id"].as_str().filter(|id| !id.is_empty()) else {
                    self.workspace.error = "The commit response is missing its identifier.".into();
                    return;
                };
                self.workspace.detail = Detail::Commit(id.into());
                self.workspace.commit = value;
            }
            _ => {}
        }
    }
    pub(crate) fn workspace_note_reply(
        &mut self,
        generation: u64,
        text: String,
        selection: (String, u32, u32),
        value: Value,
    ) {
        if generation != self.workspace.detail_revision {
            return;
        }
        let target = match &self.workspace.detail {
            Detail::WorktreeReview | Detail::CommitDiff(_) => &mut self.workspace.review,
            Detail::File { .. } => &mut self.workspace.file["review"],
            _ => return,
        };
        if let Some(notes) = target["notes"].as_array_mut()
            && !notes.iter().any(|note| note["id"] == value["id"])
        {
            notes.push(value);
        }
        self.workspace.note_marks.rebuild(target);
        self.workspace.note_attempt = None;
        if self.workspace.note == text && self.workspace.selection.as_ref() == Some(&selection) {
            self.workspace.note.clear();
            self.workspace.selection = None;
        }
    }
    fn note_pending(&self) -> bool {
        self.product.pending.values().any(|pending|matches!(pending,Pending::ReviewNote { generation,.. } if *generation==self.workspace.detail_revision))
    }
    fn save_note(&mut self) {
        if self.note_pending()
            || self.workspace.note_blocked
            || self.workspace.note.trim().is_empty()
            || self.workspace.note.trim().len() > 4096
        {
            return;
        }
        let Some((side, start, end)) = self.workspace.selection.clone() else {
            return;
        };
        let review = match &self.workspace.detail {
            Detail::WorktreeReview | Detail::CommitDiff(_) => &self.workspace.review,
            Detail::File { .. } => &self.workspace.file["review"],
            _ => return,
        };
        let Some(snapshot) = review["snapshot"]
            .as_str()
            .filter(|snapshot| !snapshot.is_empty())
        else {
            return;
        };
        let context_line = match side.as_str() {
            "old" => Some(("oldLine", "newLine")),
            "new" => Some(("newLine", "oldLine")),
            _ => None,
        }
        .and_then(|(field, other)| {
            review["rows"].as_array()?.iter().find(|row| {
                row["kind"] == "context" && row[field].as_u64() == Some(start.min(end) as u64)
            })?[other]
                .as_u64()
        });
        let text = self.workspace.note.clone();
        let mut params = json!({"cwd":self.workspace.cwd,"path":self.workspace.path,"oldPath":self.workspace.old_path,"snapshot":snapshot,"side":side,"startLine":start.min(end),"endLine":start.max(end),"contextLine":context_line,"text":text,"commit":self.workspace.detail.commit_id()});
        let id = self
            .workspace
            .note_attempt
            .as_ref()
            .filter(|(previous, _)| previous == &params)
            .map(|(_, id)| id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
        self.workspace.note_attempt = Some((params.clone(), id.clone()));
        params["id"] = json!(id);
        self.workspace.error.clear();
        self.rpc(
            "workspace.saveReview",
            params,
            Pending::ReviewNote {
                stage: self.review_stage_target(),
                generation: self.workspace.detail_revision,
                text,
                selection: (side, start, end),
            },
        );
    }
    pub(crate) fn workspace_sheet_needed(&self, ui: &Ui<'_>) -> bool {
        if !self.workspace.open || self.child.visible() || self.product.settings_page.is_some() {
            return false;
        }
        let sidebar = if self.product.prefs["sidebarCollapsed"] == true {
            48.
        } else {
            self.product.prefs["sidebarWidth"].as_f64().unwrap_or(256.) as f32
        };
        let file_drawer = self.workspace.tab == "files" && ui.window_size().0 < 768.;
        #[cfg(windows)]
        let stacked_over_ssh = self.ssh.open
            && ui.window_size().0 - sidebar < 768.
            && (ui.window_size().1 - crate::ssh::FOOTER - self.ssh.shown_height) * 0.58
                < crate::ssh::CHAT_ROOM;
        #[cfg(not(windows))]
        let stacked_over_ssh = false;
        file_drawer || stacked_over_ssh
    }
    pub(crate) fn workspace_sheet(&mut self, ui: &mut Ui<'_>) {
        if !self.workspace_sheet_needed(ui) {
            ui.close_dialog("workspace-inspector");
            self.workspace.sheet_opened = false;
            return;
        }
        if !self.workspace.sheet_opened {
            #[cfg(windows)]
            self.cancel_voice();
            ui.open_dialog("workspace-inspector");
            self.workspace.sheet_opened = true;
        }
        let title = if self.workspace.tab == "files" {
            assets::t("files.title")
        } else {
            "Git"
        };
        let width = ui.window_size().0.min(512.);
        ui.sheet("workspace-inspector")
            .title(title)
            .edge_to_edge()
            .size(width)
            .children(|ui| self.workspace_ui(ui));
        if !self.workspace.open {
            ui.close_dialog("workspace-inspector");
        } else if !ui.is_dialog_open("workspace-inspector") {
            self.workspace.open = false;
            self.workspace.sheet_opened = false;
        }
    }
    pub(crate) fn workspace_ui(&mut self, ui: &mut Ui<'_>) {
        ui.global_key("workspace-panel", |ui| self.workspace_inner(ui));
    }
    fn workspace_inner(&mut self, ui: &mut Ui<'_>) {
        if self.workspace.tab == "side" {
            self.side_ui(ui);
            return;
        }
        // A clipping row keeps its own width whatever it holds, so a row wider than
        // the panel cannot widen the panel, which would widen every split in it
        // again on the next frame.
        ui.row().fill().overflow_hidden().children(|ui| {
            let panel = ui.available_width();
            ui.column()
                .w(panel)
                .h_fill()
                .gap(0)
                .children(|ui| self.workspace_panel(ui));
        });
    }
    fn workspace_panel(&mut self, ui: &mut Ui<'_>) {
        let sidebar = if self.product.prefs["sidebarCollapsed"] == true {
            48.
        } else {
            self.product.prefs["sidebarWidth"].as_f64().unwrap_or(256.) as f32
        };
        let caption = if self.workspace.sheet_opened || ui.window_size().0 - sidebar >= 768. {
            crate::chrome::CAPTION_WIDTH
        } else {
            12.
        };
        self.workspace.caption = caption;
        // Web: an open file brings its own header and the tree keeps a short one.
        if !self.workspace.preview_open() {
            if self.workspace.tab == "files" {
                self.files_header(ui, caption);
            } else {
                self.git_header(ui, caption);
            }
            ui.separator();
        }
        // Web PreviewPanel reports a failed read inside the file body instead.
        let read_failed = matches!(self.workspace.detail, Detail::File { .. })
            && self.workspace.file.is_null()
            && self.workspace.image.is_none()
            && !self.file_history_open()
            && !matches!(self.workspace.tab.as_str(), "history" | "graph");
        if !self.workspace.error.is_empty() && !read_failed {
            ui.text(&self.workspace.error)
                .text_sm()
                .w_fill()
                .selectable();
        }
        self.workspace_body(ui);
    }
    // Web FilesPanel: `h-12 ps-4 pe-2`, folder icon, title and an `icon-sm` close.
    fn files_header(&mut self, ui: &mut Ui<'_>, caption: f32) {
        ui.row()
            .w_fill()
            .h(48)
            .pl(16)
            .pr(caption.max(8.))
            .items_center()
            .gap(8)
            .children(|ui| {
                let muted = ui.theme().muted_foreground;
                let folder = assets::icon_color_at(ui, "folder", false, muted, 16.);
                ui.image(&folder).size(16, 16);
                ui.text(assets::t("files.title"))
                    .text_size(14.)
                    .font_weight(cpui::FontWeight::MEDIUM)
                    .truncate()
                    .w_fill();
                if assets::button(ui, "x", crate::assets::t("common.close")) {
                    self.workspace.open = false;
                }
            });
    }
    // Web GitChangesWorkspace: `h-12 gap-2 px-3` with the diff icon, the 改动/历史
    // switch, the branch, refresh, the side pane toggle and an `icon` close.
    fn git_header(&mut self, ui: &mut Ui<'_>, caption: f32) {
        let history = matches!(self.workspace.tab.as_str(), "history" | "graph");
        ui.row()
            .w_fill()
            .h(48)
            .pl(12)
            .pr(caption.max(12.))
            .items_center()
            .gap(8)
            .children(|ui| {
                let muted = ui.theme().muted_foreground;
                let diff = assets::icon_color_at(ui, "file-diff", false, muted, 16.);
                ui.image(&diff).size(16, 16);
                let mut tab = if history { "history" } else { "changes" };
                let before = tab;
                ui.with_theme(crate::settings::segmented_theme(ui), |ui| {
                    ui.segmented(&mut tab)
                        .small()
                        .aria_label(assets::t("changes.gitTitle"))
                        .children(|group| {
                            group.item("changes", assets::t("git.changes"));
                            group.item("history", assets::t("git.history"));
                        })
                });
                if tab != before {
                    self.show_workspace(tab);
                }
                if let Some(branch) = self.workspace.status["branch"].as_str() {
                    let branch = branch.to_owned();
                    ui.row().gap(4).items_center().min_w(0).children(|ui| {
                        let icon = assets::icon_color_at(ui, "git-branch", false, muted, 12.);
                        ui.image(&icon).size(12, 12);
                        ui.text(&branch).mono().text_sm().muted().truncate();
                    });
                }
                ui.spacer();
                let refreshing = self.workspace.files.status_pending();
                if refreshing {
                    ui.row().w(28).h(28).center().children(|ui| {
                        ui.spinner().size(16);
                    });
                } else if assets::button(ui, "refresh-cw", assets::t("changes.refresh")) {
                    self.refresh_git();
                }
                let commit = self.workspace.detail.commit_id().is_some();
                if !history || commit {
                    let (icon, label) = match (self.workspace.side_hidden, history) {
                        (false, false) => ("panel-right-close", "changes.hideTree"),
                        (false, true) => ("panel-right-close", "git.hideDetail"),
                        (true, false) => ("panel-right-open", "changes.showTree"),
                        (true, true) => ("panel-right-open", "git.showDetail"),
                    };
                    if assets::button(ui, icon, assets::t(label)) {
                        self.workspace.side_hidden = !self.workspace.side_hidden;
                    }
                }
                let close = assets::icon(ui, "x", false);
                let mut theme = ui.theme();
                theme.muted = assets::color(&assets::current_palette()["accent"]);
                let label = assets::t("common.close");
                if ui.with_theme(theme, |ui| {
                    ui.button(label)
                        .icon(&close)
                        .icon_size(20.)
                        .icon_only()
                        .ghost()
                        .tooltip(label)
                        .clicked()
                }) {
                    self.workspace.open = false;
                }
            });
    }
    fn refresh_git(&mut self) {
        self.workspace_files_status_start();
        self.workspace_fetch(
            "workspace.gitStatus",
            json!({"cwd":self.workspace.cwd}),
            "workspace:status",
        );
        if matches!(self.workspace.tab.as_str(), "history" | "graph") {
            self.workspace.log.revalidate();
        }
        if self.workspace.detail != Detail::Empty {
            self.reload_detail();
        }
    }
    fn workspace_body(&mut self, ui: &mut Ui<'_>) {
        let history = matches!(self.workspace.tab.as_str(), "history" | "graph");
        self.workspace.tree_width = None;
        self.workspace.preview_width = None;
        if history && self.workspace.detail.commit_id().is_none() {
            self.git_history_ui(ui);
            return;
        }
        // Web history: a commit's file diff takes the list's place and the commit
        // stays in the side pane.
        let commit_diff = history
            && matches!(self.workspace.detail, Detail::CommitDiff(_))
            && !self.workspace.commit.is_null();
        if self.workspace.side_hidden && self.workspace.tab != "files" {
            if history && !commit_diff {
                self.git_history_ui(ui);
            } else {
                self.workspace_details(ui);
            }
            return;
        }
        if self.workspace.tab == "files" && self.workspace.detail == Detail::Empty {
            self.workspace_tree(ui);
            return;
        }
        let width = ui.available_width();
        let (key, fallback) = if history {
            ("gitCommitWidth", (width * 0.4).clamp(208., 384.))
        } else if self.workspace.tab == "changes" {
            ("gitTreeWidth", (width * 0.32).clamp(176., 320.))
        } else {
            ("fileTreeWidth", (width * 0.29).clamp(120., 184.))
        };
        let before = self.product.prefs[key]
            .as_f64()
            .map(|v| v as f32)
            .unwrap_or(fallback)
            .clamp(120., (width - 241.).max(120.));
        let mut side = before;
        self.workspace.tree_width = Some(if history { width - before - 1. } else { before });
        if self.workspace.preview_open() {
            self.workspace.preview_width = Some(width - before - 1.);
        }
        let (_, divider) = ui
            .resizable(&mut side)
            .size_second()
            .divider_width(1.)
            .resize_on_release()
            .min(120.)
            .min_rest(240.)
            .aria_label(assets::t(if history {
                "drawer.resize"
            } else {
                "files.resizeTree"
            }))
            .first(|ui| {
                if history && !commit_diff {
                    self.workspace_tree(ui);
                } else {
                    self.workspace_details(ui);
                }
            })
            .second_with_response(|ui| {
                if commit_diff {
                    ui.global_key("workspace-commit-pane", |ui| {
                        ui.column().fill().gap(0).children(|ui| self.commit_ui(ui));
                    });
                } else if history {
                    self.workspace_details(ui);
                } else {
                    self.workspace_tree(ui);
                }
            });
        if divider.double_clicked() {
            self.pref(key, Value::Null);
        } else if (side - before).abs() > 0.01 {
            self.pane_pref(key, json!(side.round()));
        }
    }
    fn workspace_details(&mut self, ui: &mut Ui<'_>) {
        ui.global_key("workspace-detail-body", |ui| {
            ui.column().fill().gap(0).children(|ui| {
                self.file_toolbar(ui);
                // Web: the saved comments sit in a bar above the code, the composer below it.
                self.review_notes_bar(ui);
                match self.workspace.detail.clone() {
                    Detail::File { .. } if self.file_history_open() => self.git_history_ui(ui),
                    Detail::File { .. } => {
                        self.prefetch_blame(ui);
                        if let Some(image) = &self.workspace.image {
                            let image = image.clone();
                            // Web: centered in `p-4`, `max-h-[75vh] rounded-lg border`.
                            let width = (ui.available_width() - 34.).max(1.);
                            let height = ui.window_size().1 * 0.75;
                            let border = ui.theme().border;
                            ui.scroll()
                                .both_axes()
                                .fill()
                                .p(16)
                                .center()
                                .children(|ui| {
                                    ui.column()
                                        .p(1)
                                        .rounded(8)
                                        .border(1, border)
                                        .clip_children()
                                        .children(|ui| {
                                            if crate::draw_picture(
                                                ui,
                                                &image,
                                                self.workspace.actual,
                                                height,
                                                Some(width),
                                            ) {
                                                self.workspace.actual = !self.workspace.actual;
                                            }
                                        });
                                });
                        } else if self.workspace.file.is_null() {
                            if self.workspace.error.is_empty() {
                                loading_spinner(ui, 40., 16.);
                            } else {
                                self.read_failed_ui(ui);
                            }
                        } else {
                            self.source_ui(ui);
                        }
                    }
                    Detail::WorktreeReview | Detail::CommitDiff(_) => {
                        if self.workspace.review.is_null() {
                            if self.workspace.error.is_empty() {
                                loading_spinner(ui, 12., 14.);
                            }
                        } else {
                            self.diff_ui(ui);
                        }
                    }
                    Detail::Commit(_) => {
                        if self.workspace.commit.is_null() {
                            if self.workspace.error.is_empty() {
                                loading_spinner(ui, 12., 14.);
                            }
                        } else {
                            self.commit_ui(ui);
                        }
                    }
                    Detail::Empty if self.workspace.tab == "changes" => self.changes_empty_ui(ui),
                    Detail::Empty => {
                        ui.column().fill().center().children(|ui| {
                            ui.text(assets::t("native.selectFileOrCommit")).muted();
                        });
                    }
                }
                self.review_composer(ui);
            });
        });
    }
    fn workspace_tree(&mut self, ui: &mut Ui<'_>) {
        if matches!(self.workspace.tab.as_str(), "history" | "graph") {
            // A fixed width keeps a wide row from pushing the commit pane out of the
            // panel, which would otherwise widen the split on every frame.
            let column = ui.column().h_fill().gap(0);
            let column = match self.workspace.tree_width {
                Some(width) => column.w(width),
                None => column.w_fill(),
            };
            column.children(|ui| self.git_history_ui(ui));
        } else if self.workspace.preview_open() {
            // Web FilesPanel beside an open file: the folder header without close.
            ui.column().w_fill().h_fill().gap(0).children(|ui| {
                let caption = self.workspace.caption.max(8.);
                // The title only shows when the window buttons leave room for it.
                let available = ui.available_width();
                let pane = self
                    .workspace
                    .tree_width
                    .map_or(available, |w| w.min(available));
                let titled = pane - 16. - 16. - 8. - caption >= 48.;
                let show_folder = pane >= caption + 36.;
                ui.row()
                    .w_fill()
                    .h(48)
                    .pl(16)
                    .pr(caption.min((pane - 16.).max(0.)))
                    .gap(8)
                    .items_center()
                    .children(|ui| {
                        if !show_folder {
                            return;
                        }
                        let muted = ui.theme().muted_foreground;
                        let folder = assets::icon_color_at(ui, "folder", false, muted, 16.);
                        ui.image(&folder).size(16, 16);
                        if titled {
                            ui.text(assets::t("files.title"))
                                .text_size(14.)
                                .font_weight(cpui::FontWeight::MEDIUM)
                                .truncate()
                                .w_fill();
                        }
                    });
                ui.separator();
                self.workspace_files_ui(ui);
            });
        } else {
            self.workspace_files_ui(ui);
        }
    }
    // Web GitChangesWorkspace diff header: `h-8 ps-3 pe-1.5`, the path, the
    // before/after legend (hidden below 26rem) and the open-in-editor button.
    // Web CommitFileDiff: `h-8 border-b px-1.5 gap-1.5` with back, the path, the
    // legend once rows arrive and the short commit id.
    fn commit_diff_header(&mut self, ui: &mut Ui<'_>, id: &str) {
        let path = self.workspace.path.clone();
        let rows = self.workspace.review["rows"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty());
        let wide = rows && ui.available_width() >= 416.;
        let mut back = false;
        ui.row()
            .w_fill()
            .h(32)
            .px(6)
            .gap(6)
            .items_center()
            .children(|ui| {
                back = back_button(ui);
                ui.text(&path)
                    .mono()
                    .text_sm()
                    .truncate()
                    .w_fill()
                    .tooltip(&path);
                if wide {
                    diff_legend(ui);
                }
                ui.text(id.get(..7).unwrap_or(id))
                    .mono()
                    .text_size(11.)
                    .muted()
                    .tooltip(id);
            });
        ui.separator();
        if back {
            self.back_detail();
        }
    }
    fn diff_file_header(&mut self, ui: &mut Ui<'_>) {
        let path = self.workspace.path.clone();
        let root = self.workspace.status["root"]
            .as_str()
            .unwrap_or(&self.workspace.cwd)
            .to_owned();
        let deleted = self.workspace.status["files"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|file| file["path"] == path.as_str() && file["status"] == "deleted");
        let wide = ui.available_width() >= 416.;
        let palette = assets::current_palette();
        ui.row()
            .w_fill()
            .h(32)
            .pl(12)
            .pr(6)
            .gap(8)
            .items_center()
            .children(|ui| {
                ui.text(&path)
                    .mono()
                    .text_sm()
                    .truncate()
                    .w_fill()
                    .tooltip(&path);
                if wide {
                    diff_legend(ui);
                }
                if !deleted {
                    let label = assets::t("open.editor");
                    let muted = ui.theme().muted_foreground;
                    let icon =
                        assets::icon_color_at(ui, "square-arrow-out-up-right", false, muted, 12.);
                    let mut theme = ui.theme();
                    theme.control_height_sm = 20.;
                    theme.muted = assets::color(&palette["accent"]);
                    let clicked = ui.with_theme(theme, |ui| {
                        ui.button(label)
                            .icon(&icon)
                            .icon_only()
                            .icon_size(12.)
                            .ghost()
                            .small()
                            .w(20)
                            .tooltip(label)
                            .clicked()
                    });
                    if clicked {
                        let full = crate::review::path(&root, &path);
                        self.action(
                            "workspace.openExternal",
                            json!({"cwd":root,"path":full,"target":"editor"}),
                        );
                    }
                }
            });
        ui.separator();
    }
    fn file_toolbar(&mut self, ui: &mut Ui<'_>) {
        if self.workspace.detail == Detail::Empty {
            return;
        }
        if self.workspace.detail == Detail::WorktreeReview && self.workspace.tab == "changes" {
            self.diff_file_header(ui);
            return;
        }
        if self.workspace.preview_open() {
            self.preview_header(ui);
            return;
        }
        let history = matches!(self.workspace.tab.as_str(), "history" | "graph");
        match self.workspace.detail.clone() {
            // Web history keeps the list beside a commit, so its detail has no header.
            Detail::Commit(_) if history => return,
            Detail::CommitDiff(id) if history => {
                self.commit_diff_header(ui, &id);
                return;
            }
            _ => {}
        }
        let detail = self.workspace.detail.clone();
        // Web CommitFileDiff / commit detail: `h-8 px-1.5` with an xs back button.
        ui.row()
            .w_fill()
            .h(32)
            .px(6)
            .items_center()
            .gap(6)
            .children(|ui| {
                if back_button(ui) {
                    self.back_detail();
                    return;
                }
                match &detail {
                    Detail::Commit(id) => {
                        ui.text(id.get(..7).unwrap_or(id))
                            .mono()
                            .text_sm()
                            .truncate()
                            .w_fill()
                            .tooltip(id);
                    }
                    _ => {
                        ui.text(&self.workspace.path)
                            .text_sm()
                            .font_weight(cpui::FontWeight::MEDIUM)
                            .truncate()
                            .w_fill();
                    }
                }
                if matches!(detail, Detail::File { .. }) && self.workspace.image.is_some() {
                    if ui
                        .button(if self.workspace.actual {
                            assets::t("native.fitImage")
                        } else {
                            "100%"
                        })
                        .ghost()
                        .small()
                        .clicked()
                    {
                        self.workspace.actual = !self.workspace.actual;
                    }
                } else if matches!(detail, Detail::File { .. } | Detail::WorktreeReview) {
                    if matches!(detail, Detail::File { .. })
                        && ui
                            .button(if self.workspace.source {
                                assets::t("preview.rendered")
                            } else {
                                assets::t("preview.source")
                            })
                            .ghost()
                            .small()
                            .clicked()
                    {
                        self.workspace.source = !self.workspace.source;
                    }
                    if ui
                        .button(assets::t("git.fileHistory"))
                        .ghost()
                        .small()
                        .disabled(self.workspace.repo_file_path().is_none())
                        .clicked()
                    {
                        self.workspace.tab = "history".into();
                        self.history(true);
                    }
                    if let Detail::File { blame } = detail {
                        let mut next = blame;
                        if ui
                            .toggle(&mut next, assets::t("git.blame"))
                            .small()
                            .disabled(
                                !self.workspace.file["review"].is_object()
                                    || self.workspace.repo_file_path().is_none(),
                            )
                            .changed()
                        {
                            self.workspace.detail = Detail::File { blame: !blame };
                            self.workspace.blame.reset();
                            if !blame {
                                self.workspace.source = true;
                                self.request_blame();
                            }
                        }
                    }
                }
                if assets::button(ui, "refresh-cw", crate::assets::t("git.reload")) {
                    self.reload_detail();
                }
                if !matches!(detail, Detail::Commit(_)) {
                    let more_icon = assets::icon(ui, "ellipsis", false);
                    let more = ui
                        .button(assets::t("thread.more"))
                        .icon(&more_icon)
                        .icon_only()
                        .ghost()
                        .small()
                        .tooltip(assets::t("thread.more"))
                        .response();
                    ui.dropdown_menu(&more).children(|ui| {
                        let (cwd, full, editable) = self.open_target();
                        if ui.menu_item(assets::t("open.copyFilePath")).clicked() {
                            ui.copy_text(&full);
                        }
                        if ui
                            .menu_item(assets::t("open.editor"))
                            .disabled(!editable)
                            .clicked()
                        {
                            self.open_external(&cwd, &full, "editor");
                        }
                        if ui
                            .menu_item(assets::t("open.reveal"))
                            .disabled(self.workspace.path.is_empty())
                            .clicked()
                        {
                            self.open_external(&cwd, &full, "folder");
                        }
                    });
                }
            });
        ui.separator();
    }
    /// The folder, full path and whether an editor may open the current file.
    fn open_target(&self) -> (String, String, bool) {
        let file = matches!(self.workspace.detail, Detail::File { .. });
        let mut cwd = if file {
            self.workspace.cwd.clone()
        } else {
            self.workspace.status["root"]
                .as_str()
                .unwrap_or(&self.workspace.cwd)
                .to_owned()
        };
        let path = if file {
            self.workspace.file["resolvedPath"]
                .as_str()
                .unwrap_or(&self.workspace.path)
                .to_owned()
        } else {
            self.workspace.path.clone()
        };
        let full = crate::review::path(&cwd, &path);
        if file
            && repo_file_path(&cwd, &cwd, &full).is_none()
            && let Some(parent) = std::path::Path::new(&full).parent()
        {
            cwd = parent.to_string_lossy().into_owned();
        }
        let executable = path.rsplit('.').next().is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "exe"
                    | "msi"
                    | "dll"
                    | "dmg"
                    | "appimage"
                    | "so"
                    | "dylib"
                    | "pkg"
                    | "deb"
                    | "rpm"
                    | "iso"
            )
        });
        (cwd, full, !executable && !path.is_empty())
    }
    fn open_external(&mut self, cwd: &str, full: &str, target: &str) {
        self.action(
            "workspace.openExternal",
            json!({"cwd":cwd,"path":full,"target":target}),
        );
    }
    fn toggle_blame(&mut self) {
        let Detail::File { blame } = self.workspace.detail else {
            return;
        };
        self.workspace.detail = Detail::File { blame: !blame };
        self.workspace.blame.reset();
        self.workspace.preview_history = None;
        if !blame {
            self.workspace.source = true;
            self.request_blame();
        }
    }
    fn toggle_file_history(&mut self) {
        if self.file_history_open() {
            self.workspace.preview_history = None;
        } else {
            if self.workspace.detail == (Detail::File { blame: true }) {
                self.workspace.detail = Detail::File { blame: false };
                self.workspace.blame.reset();
            }
            self.workspace.preview_history = Some(self.workspace.path.clone());
            self.history(true);
        }
    }
    fn file_history_open(&self) -> bool {
        // History and blame replace each other, as in the web preview.
        self.workspace.detail == (Detail::File { blame: false })
            && self.workspace.preview_history.as_ref() == Some(&self.workspace.path)
    }
    // Use the width assigned by the file split. Window controls can extend past
    // a narrow file tree into the document toolbar.
    fn preview_header(&mut self, ui: &mut Ui<'_>) {
        let tree = self.workspace.tree_width.unwrap_or(0.);
        let caption = (self.workspace.caption - tree).max(0.);
        let room = self
            .workspace
            .preview_width
            .unwrap_or_else(|| ui.available_width())
            - caption;
        let repo = self.workspace.repo_file_path().is_some();
        let text = self.workspace.file["content"]["kind"] == "text";
        let markdown = self.workspace.file["content"]["language"] == "markdown";
        let wide = room >= 554. && !markdown;
        let show_size = room >= 420.;
        let blame = self.workspace.detail == (Detail::File { blame: true });
        let history = self.file_history_open();
        let can_blame = repo && text && self.workspace.file["review"].is_object();
        let (cwd, full, editable) = self.open_target();
        let name = self
            .workspace
            .path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&self.workspace.path)
            .to_owned();
        ui.row()
            .w_fill()
            .h(48)
            .pl(8)
            .pr(6. + caption)
            .gap(4)
            .items_center()
            .children(|ui| {
                if assets::button(ui, "arrow-left", assets::t("files.back")) {
                    self.back_detail();
                    return;
                }
                let bytes = self.workspace.file["sizeBytes"].as_u64().map(format_bytes);
                let tooltip = match &bytes {
                    Some(size) if !show_size => format!("{full} · {size}"),
                    _ => full.clone(),
                };
                ui.text(&name)
                    .text_size(13.)
                    .font_weight(cpui::FontWeight::MEDIUM)
                    .w_fill()
                    .truncate()
                    .tooltip(&tooltip);
                if show_size && let Some(size) = bytes {
                    let badge = ui.theme().muted;
                    let font = cpui::Font::ui(ui.theme().text_size(11.));
                    let width = ui.font_system().measure(font, &size).ceil() + 14.;
                    ui.row()
                        .w(width)
                        .px(6)
                        .py(2)
                        .rounded(6)
                        .bg(badge)
                        .children(|ui| {
                            ui.text(&size).text_size(11.).muted().truncate();
                        });
                }
                if wide && repo && assets::button(ui, "history", assets::t("git.fileHistory")) {
                    self.toggle_file_history();
                }
                if wide
                    && can_blame
                    && assets::button(ui, "git-commit-horizontal", assets::t("git.blame"))
                {
                    self.toggle_blame();
                }
                if markdown && !blame && !history {
                    let (icon, label) = if self.workspace.source {
                        ("eye", "preview.rendered")
                    } else {
                        ("align-left", "preview.source")
                    };
                    if assets::button(ui, icon, assets::t(label)) {
                        self.workspace.source = !self.workspace.source;
                    }
                }
                if wide {
                    if assets::button(ui, "folder-open", assets::t("open.reveal")) {
                        self.open_external(&cwd, &full, "folder");
                    }
                    if editable && assets::button(ui, "code", assets::t("open.editor")) {
                        self.open_external(&cwd, &full, "editor");
                    }
                    if assets::button(ui, "copy", assets::t("open.copyFilePath")) {
                        ui.copy_text(&full);
                    }
                } else {
                    let more_icon = assets::icon(ui, "ellipsis", false);
                    let more = ui
                        .button(assets::t("thread.more"))
                        .icon(&more_icon)
                        .icon_only()
                        .ghost()
                        .small()
                        .tooltip(assets::t("thread.more"))
                        .response();
                    ui.dropdown_menu(&more).children(|ui| {
                        let action_0 = assets::icon(ui, "history", false);
                        let action_1 = assets::icon(ui, "git-commit-horizontal", false);
                        let action_2 = assets::icon(ui, "folder-open", false);
                        let action_3 = assets::icon(ui, "code", false);
                        let action_4 = assets::icon(ui, "copy", false);
                        if repo
                            && ui
                                .menu_item(assets::t("git.fileHistory"))
                                .icon(&action_0)
                                .clicked()
                        {
                            self.toggle_file_history();
                        }
                        if can_blame
                            && ui
                                .menu_item(assets::t("git.blame"))
                                .icon(&action_1)
                                .clicked()
                        {
                            self.toggle_blame();
                        }
                        if ui
                            .menu_item(assets::t("open.reveal"))
                            .icon(&action_2)
                            .clicked()
                        {
                            self.open_external(&cwd, &full, "folder");
                        }
                        if editable
                            && ui
                                .menu_item(assets::t("open.editor"))
                                .icon(&action_3)
                                .clicked()
                        {
                            self.open_external(&cwd, &full, "editor");
                        }
                        if ui
                            .menu_item(assets::t("open.copyFilePath"))
                            .icon(&action_4)
                            .clicked()
                        {
                            ui.copy_text(&full);
                        }
                    });
                }
                if assets::button(ui, "x", assets::t("common.close")) {
                    self.workspace.open = false;
                }
            });
        ui.separator();
    }
    fn source_ui(&mut self, ui: &mut Ui<'_>) {
        if self.workspace.file["content"]["kind"] == "unsupported" {
            // Web: a centered `max-w-sm rounded-xl border bg-muted/40 px-4 py-6` card.
            let theme = ui.theme();
            let reason = self.workspace.file["content"]["reason"]
                .as_str()
                .unwrap_or("");
            ui.column().fill().p(24).center().children(|ui| {
                ui.column()
                    .w_fill()
                    .max_w(384)
                    .px(16)
                    .py(24)
                    .rounded(12)
                    .border(1, theme.border)
                    .bg(theme.muted.alpha(0.4))
                    .children(|ui| {
                        ui.text(reason)
                            .text_size(14.)
                            .muted()
                            .text_align(cpui::Align::Center)
                            .w_fill()
                            .selectable();
                    });
            });
            return;
        }
        let truncated = self.workspace.file["content"]["truncated"] == true;
        if !self.workspace.source && self.workspace.file["content"]["language"] == "markdown" {
            let blocks = std::mem::take(&mut self.workspace.markdown);
            let count = blocks.len();
            let group = ("workspace-markdown", self.workspace.detail_revision);
            let base = self.workspace.markdown_base();
            let mut clicked_link = None;
            let list =
                crate::code_view::preview_scrollbar(ui.list(blocks.len()))
                    .estimated_row_height(24)
                    .fill()
                    .show(|ui, i| {
                        let range = self.workspace.markdown_ranges.get(i).copied().filter(
                            |(start, end)| {
                                *start > 0
                                    && self.workspace.file["review"]["lastLine"]
                                        .as_u64()
                                        .is_some_and(|last| *end as u64 <= last)
                            },
                        );
                        let active = range.is_some_and(|(start, end)| {
                            self.workspace
                                .selection
                                .as_ref()
                                .is_some_and(|(side, a, b)| {
                                    side == "source" && start <= (*a).max(*b) && (*a).min(*b) <= end
                                })
                        });
                        let marked = range.is_some_and(|(start, end)| {
                            self.workspace.note_marks.overlaps("source", start, end)
                        });
                        // Web: `border-s-2 ps-2`, `border-info bg-info/15` when selected and
                        // `border-info/60` with notes.
                        let info = assets::color(&assets::current_palette()["info"]);
                        // Web's body is `px-5 py-4` with about 10 px between blocks. A code block's
                        // rows join into one framed card, so only its last row keeps the gap.
                        let gap = match blocks[i].content() {
                            crate::document::Block::CodeHeader(..)
                            | crate::document::Block::Highlighted(_)
                            | crate::document::Block::CodeFold(_) => 0.,
                            _ => 10.,
                        };
                        let top = if i == 0 { 16. } else { 0. };
                        let bottom = if i + 1 == count { 16. } else { gap };
                        let head = range.filter(|_| {
                            i == 0 || self.workspace.markdown_ranges.get(i - 1).copied() != range
                        });
                        // Web shows the comment button while its block is hovered or has notes.
                        let shown = marked
                            || self.workspace.markdown_hover.is_some_and(|hovered| {
                                self.workspace.markdown_ranges.get(hovered).copied() == range
                            });
                        let accent = assets::color(&assets::current_palette()["accent"]);
                        ui.column()
                            .w(cpui::Sizing::Percent(1.))
                            .px(20)
                            .pt(top)
                            .pb(bottom)
                            .children(|ui| {
                                let (_, block) = ui
                                    .column()
                                    .w_fill()
                                    .when(range.is_some(), |block| block.pl(10).pr(20))
                                    .rounded(4)
                                    .bg(info.alpha(if active { 0.15 } else { 0. }))
                                    .children_with_response(|ui| {
                                        let action =
                                            ui.selection_block(group, [0, i as u64, 0], |ui| {
                                                crate::paint_block(
                                                    ui,
                                                    &blocks[i],
                                                    &mut self.math,
                                                    &mut self.inline_images,
                                                    &base,
                                                )
                                            });
                                        if let Some(action) = action {
                                            match action {
                                                crate::PaintAction::Picture(picture) => {
                                                    self.viewer.open(ui, picture);
                                                }
                                                crate::PaintAction::Link(link) => {
                                                    clicked_link = Some(link)
                                                }
                                            }
                                        }
                                        if active || marked {
                                            ui.column()
                                                .absolute()
                                                .left(0)
                                                .top(0)
                                                .bottom(0)
                                                .w(2)
                                                .bg(info.alpha(if active { 1. } else { 0.6 }))
                                                .children(|_| {});
                                        }
                                        if let Some((start, end)) = head {
                                            let label = format!(
                                                "{} · {}–{}",
                                                assets::t("review.add"),
                                                start,
                                                end
                                            );
                                            let muted = ui.theme().muted_foreground;
                                            let icon = assets::icon_color_at(
                                                ui,
                                                "message-square-text",
                                                false,
                                                muted,
                                                14.,
                                            );
                                            let mut theme = ui.theme();
                                            theme.control_height_sm = 24.;
                                            theme.muted = accent;
                                            let blocked =
                                                self.workspace.note_blocked || self.note_pending();
                                            let clicked = ui
                                                .row()
                                                .absolute()
                                                .top(0)
                                                .right(0)
                                                .opacity(if shown { 1. } else { 0. })
                                                .focus_within(|style| style.opacity(1.))
                                                .children(|ui| {
                                                    ui.with_theme(theme, |ui| {
                                                        ui.button(&label)
                                                            .icon(&icon)
                                                            .icon_only()
                                                            .icon_size(14.)
                                                            .ghost()
                                                            .small()
                                                            .disabled(blocked)
                                                            .tooltip(&label)
                                                            .clicked()
                                                    })
                                                });
                                            if clicked {
                                                self.workspace.selection =
                                                    Some(("source".into(), start, end));
                                            }
                                        }
                                    });
                                let hovered = self.workspace.markdown_hover == Some(i);
                                if block.hovered() != hovered {
                                    self.workspace.markdown_hover = block.hovered().then_some(i);
                                    ui.request_repaint();
                                }
                            });
                    });
            if let Some(range) = ui.take_selection_copy(group) {
                let mut timeline = crate::timeline::Timeline::default();
                timeline.rows = blocks
                    .iter()
                    .cloned()
                    .enumerate()
                    .map(|(part, block)| crate::timeline::Row {
                        ordinal: 0,
                        part,
                        block,
                    })
                    .collect();
                ui.copy_text(timeline.selection_text(range));
            }
            if ui.input().released
                && !self.workspace.note_blocked
                && !self.note_pending()
                && let Some((selection, false)) = ui.document_selection(group)
                && let Some((start, end)) = review::markdown_selection_range(
                    &self.workspace.markdown_ranges,
                    self.workspace.file["review"]["lastLine"]
                        .as_u64()
                        .unwrap_or(0) as u32,
                    selection,
                )
            {
                self.workspace.selection = Some(("source".into(), start, end));
            }
            self.workspace.markdown = blocks;
            if count > 0
                && let Some(anchor) = self.workspace.markdown_anchor.take()
                && let Some(row) = self.workspace.heading_row(&anchor)
            {
                ui.set_top_row(&list, row, 0.);
            }
            if let Some(link) = clicked_link {
                if reqwest::Url::parse(&link)
                    .is_ok_and(|url| matches!(url.scheme(), "http" | "https" | "mailto"))
                {
                    self.open_link(&link);
                } else {
                    let (raw, anchor) = link.split_once('#').unwrap_or((link.as_str(), ""));
                    let anchor =
                        crate::inline_images::decode(anchor).filter(|anchor| !anchor.is_empty());
                    let path = match reqwest::Url::parse(raw) {
                        _ if raw.is_empty() => None,
                        Ok(url)
                            if url.scheme() == "file"
                                && url.host_str().is_none_or(str::is_empty) =>
                        {
                            url.to_file_path()
                                .ok()
                                .map(|path| path.to_string_lossy().into_owned())
                        }
                        Ok(url) if url.scheme().len() != 1 => None,
                        _ => crate::inline_images::decode(raw)
                            .map(|path| markdown_target(&self.workspace.cwd, &base, &path)),
                    };
                    if let Some(path) = path {
                        self.read_file(path);
                        self.workspace.markdown_anchor = anchor;
                    } else if raw.is_empty()
                        && let Some(row) = anchor.and_then(|a| self.workspace.heading_row(&a))
                    {
                        ui.set_top_row(&list, row, 0.);
                    }
                }
            }
            if truncated {
                bottom_notice(ui, assets::t("preview.truncated"), 16.);
            }
            return;
        }
        if !self.workspace.blame.error.is_empty() {
            self.blame_notice(ui);
        }
        let generation = self.workspace.detail_revision;
        let can_trace = self.workspace.repo_file_path().is_some();
        let lines = std::mem::take(&mut self.workspace.lines);
        let mut highlighted = std::mem::take(&mut self.workspace.code.source);
        let wrap = lines.len() <= 200 && self.product.prefs["codeWrap"] != false;
        let family = self.product.prefs["fontMono"].as_str().unwrap_or("");
        if !wrap {
            self.workspace.code.measure_source(ui, family, &lines);
        }
        let code_theme = crate::code_view::theme(ui);
        let pitch = code_theme.control_height_sm;
        let scale = code_theme.font_size_sm / 12.;
        let blame = self.workspace.detail == (Detail::File { blame: true });
        // Web: `(digits + 1)ch` of the code font plus `px-2` on each side.
        let digit = self.mono_digit_width(ui, code_theme.font_size_sm);
        let number_width = (decimal_digits(lines.len()) + 1) as f32 * digit + 16.;
        let lane = 90. * scale;
        // The 2 px target bar, the numbers and the 8 px gaps around them.
        let gutter = 2. + number_width + 8. + if blame { lane + 8. } else { 0. };
        let mut visible = None::<(usize, usize)>;
        let info = assets::color(&assets::current_palette()["info"]);
        ui.with_theme(code_theme, |ui| {
            // Reserve the gutter once for all visible rows. A single path or
            // minified line can otherwise override the virtual row's width.
            let text_width = if wrap {
                cpui::Sizing::Fixed((ui.available_width() - gutter).max(1.))
            } else {
                cpui::Sizing::FILL
            };
            let list = crate::code_view::preview_scrollbar(ui.list(lines.len()).fill());
            let list = if wrap {
                list.estimated_row_height_px(pitch)
            } else {
                list.row_height_px(pitch)
                    .content_width(self.workspace.code.width + gutter + 16.)
            };
            let response = list.show(|ui, i| {
                visible =
                    Some(visible.map_or((i, i + 1), |(first, end)| (first.min(i), end.max(i + 1))));
                let number = i as u32 + 1;
                let target = self
                    .workspace
                    .selection
                    .as_ref()
                    .is_some_and(|(side, a, b)| {
                        side == "source" && (*a).min(*b) <= number && number <= (*a).max(*b)
                    });
                // Web: `border-l-2` in info on the target line, transparent on the others.
                let (_, row) = ui
                    .row()
                    .w_fill()
                    .min_h(pitch)
                    .pl(2)
                    .gap(8)
                    .items_start()
                    .bg(info.alpha(if target { 0.15 } else { 0. }))
                    .children_with_response(|ui| {
                        if target {
                            ui.column()
                                .absolute()
                                .left(0)
                                .top(0)
                                .bottom(0)
                                .w(2)
                                .bg(info)
                                .children(|_| {});
                        }
                        if blame {
                            self.blame_lane(ui, i, lane);
                        }
                        let line = i as u32 + 1;
                        let gutter = if self.workspace.file["review"]["lastLine"]
                            .as_u64()
                            .is_some_and(|last| line as u64 <= last)
                        {
                            self.review_gutter(ui, "source", line, number_width)
                        } else {
                            // Web: `px-2 text-end text-muted-foreground/60`.
                            let muted = ui.theme().muted_foreground.alpha(0.6);
                            ui.row()
                                .w(number_width)
                                .px(8)
                                .children_with_response(|ui| {
                                    ui.text(line)
                                        .mono()
                                        .text_sm()
                                        .line_height(20.)
                                        .text_color(muted)
                                        .text_align(cpui::Align::End)
                                        .w_fill();
                                })
                                .1
                        };
                        if can_trace {
                            self.source_line_menu(ui, &gutter, line, generation, &lines);
                        }
                        let text =
                            ui.selection_block(("source", generation), [i as u64, 0, 0], |ui| {
                                if let Some(runs) = highlighted.get(i, &lines[i]) {
                                    crate::code_view::paint(ui, runs, text_width)
                                } else {
                                    ui.text(&lines[i])
                                        .mono()
                                        .text_sm()
                                        .line_height(20.)
                                        .w(text_width)
                                        .selectable()
                                        .response()
                                }
                            });
                        if can_trace {
                            self.source_line_menu(ui, &text, line, generation, &lines);
                        }
                    });
                if can_trace {
                    self.source_line_menu(ui, &row, i as u32 + 1, generation, &lines);
                }
            });
            if let Some((side, line)) = &self.workspace.note_jump
                && side == "source"
            {
                ui.set_top_row(&response, (*line as usize).saturating_sub(1), 0.);
                self.workspace.note_jump = None;
            }
        });
        if truncated {
            bottom_notice(ui, assets::t("preview.truncated"), 16.);
        }
        self.note_drag_end(ui);
        if let Some(range) = ui.take_selection_copy(("source", generation)) {
            ui.copy_text(crate::code_view::copy(
                lines.iter().map(String::as_str),
                range,
            ));
        }
        if generation == self.workspace.detail_revision {
            self.workspace.lines = lines;
            self.workspace.code.source = highlighted;
            if let Some((first, end)) = visible {
                self.request_blame_range(first, end);
            }
        }
    }
    fn mono_digit_width(&mut self, ui: &Ui<'_>, size: f32) -> f32 {
        let key = (size.to_bits(), ui.font_system().revision());
        if let Some((cached, width)) = self.workspace.digit_width
            && cached == key
        {
            return width;
        }
        let width = ui
            .font_system()
            .measure(cpui::Font::new(cpui::FontKind::Mono, size), "0");
        self.workspace.digit_width = Some((key, width));
        width
    }
    // Web BlameCell: the first line of a run names its commit, a `border-border/60` line opens
    // each run after the first, and every line carries a 3 px bar on its end edge, coloured by
    // the commit's age.
    fn blame_lane(&mut self, ui: &mut Ui<'_>, i: usize, width: f32) {
        let Some(range) = self.workspace.blame.line(i) else {
            ui.row().w(width).children(|_| {});
            return;
        };
        let commit = range.commit.clone();
        let first = i == 0
            || self
                .workspace
                .blame
                .line(i - 1)
                .is_none_or(|previous| previous.commit != commit);
        let palette = assets::current_palette();
        let theme = ui.theme();
        let pitch = theme.control_height_sm;
        let mut opened = None;
        ui.row().w(width).self_stretch().children(|ui| {
            match &commit {
                Some(id) => {
                    let short = id.get(..8).unwrap_or(id);
                    let accent = assets::color(&palette["accent"]);
                    let response = ui.action_row(short, None, |ui, response| {
                        let fill = if response.hovered() {
                            accent
                        } else {
                            accent.alpha(0.)
                        };
                        ui.row()
                            .w_fill()
                            .min_h(pitch)
                            .pl(8)
                            .pr(11)
                            .items_center()
                            .bg(fill)
                            .children(|ui| {
                                if first {
                                    ui.text(short).mono().text_sm().muted().truncate().w_fill();
                                }
                            });
                    });
                    if response.hovered() {
                        ui.tooltip(
                            &response,
                            self.workspace.blame.tooltip(i, &self.workspace.path),
                        );
                    }
                    if response.clicked() {
                        opened = Some(id.clone());
                    }
                }
                None => {
                    let warning = assets::color(&palette["warningForeground"]).alpha(0.8);
                    ui.row()
                        .w_fill()
                        .min_h(pitch)
                        .pl(8)
                        .pr(11)
                        .items_center()
                        .children(|ui| {
                            if first {
                                ui.text(assets::t("git.uncommitted"))
                                    .text_sm()
                                    .italic()
                                    .text_color(warning)
                                    .truncate()
                                    .w_fill();
                            }
                        });
                }
            }
            let authored = commit
                .as_deref()
                .and_then(|id| self.workspace.blame.author_time(id));
            let bar = match (&commit, authored) {
                (None, _) => assets::color(&palette["warning"]).alpha(0.7),
                (Some(_), None) => theme.muted_foreground.alpha(0.3),
                (Some(_), Some(seconds)) => {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |elapsed| elapsed.as_secs() as i64);
                    let (rgb, alpha) = crate::blame::age_shade(seconds, now);
                    Color::hex(rgb).alpha(alpha)
                }
            };
            ui.column()
                .absolute()
                .top(0)
                .bottom(0)
                .right(0)
                .w(3)
                .bg(bar)
                .children(|_| {});
            if first && i > 0 {
                ui.row()
                    .absolute()
                    .top(0)
                    .left(0)
                    .right(0)
                    .h(1)
                    .bg(theme.border.alpha(0.6))
                    .children(|_| {});
            }
        });
        if let Some(id) = opened {
            self.open_commit(id);
        }
    }
    // Web BlameNotice: a `border-b px-3 py-1 text-xs` strip, destructive when blame failed and
    // a warning once the file changed under it.
    fn blame_notice(&mut self, ui: &mut Ui<'_>) {
        let palette = assets::current_palette();
        let stale = self.workspace.blame.stale;
        let (fill, color) = if stale {
            (
                assets::color(&palette["warningSurface"]),
                assets::color(&palette["warningForeground"]),
            )
        } else {
            (
                assets::color(&palette["error"]).alpha(0.05),
                assets::color(&palette["errorForeground"]),
            )
        };
        let message = if stale {
            self.workspace.blame.error.clone()
        } else {
            assets::t("git.blameFailed").replace("{error}", &self.workspace.blame.error)
        };
        let mut theme = ui.theme();
        theme.control_height_sm = 24.;
        theme.font_size_sm = 12.;
        theme.muted = assets::color(&palette["accent"]);
        let mut retry = false;
        ui.row()
            .w_fill()
            .px(12)
            .py(4)
            .gap(8)
            .items_center()
            .bg(fill)
            .children(|ui| {
                ui.text(&message)
                    .text_sm()
                    .text_color(color)
                    .truncate()
                    .w_fill()
                    .tooltip(&message);
                if !stale {
                    retry = ui.with_theme(theme, |ui| {
                        ui.button(assets::t("common.retry"))
                            .ghost()
                            .small()
                            .clicked()
                    });
                }
            });
        ui.separator();
        if retry {
            self.workspace.blame.error.clear();
        }
    }
    // Web PreviewPanel failure: centered in `px-6 py-10 gap-3`, a muted note, the error in the
    // destructive colour and an outline retry. Outside the files preview the toolbar reloads.
    fn read_failed_ui(&mut self, ui: &mut Ui<'_>) {
        let danger = assets::color(&assets::current_palette()["errorForeground"]);
        let reload = self.workspace.preview_open();
        let mut theme = ui.theme();
        theme.control_height_sm = 24.;
        theme.font_size_sm = 12.;
        let icon = assets::icon_color_at(ui, "refresh-cw", false, theme.foreground, 14.);
        let clicked = ui
            .column()
            .w_fill()
            .px(24)
            .py(40)
            .gap(12)
            .items_center()
            .children(|ui| {
                ui.text(assets::t("preview.loadFailed"))
                    .text_size(14.)
                    .muted()
                    .text_align(cpui::Align::Center)
                    .w_fill();
                ui.text(&self.workspace.error)
                    .text_sm()
                    .text_color(danger)
                    .text_align(cpui::Align::Center)
                    .w_fill()
                    .selectable();
                reload
                    && ui.with_theme(theme, |ui| {
                        ui.button(assets::t("git.reload"))
                            .icon(&icon)
                            .icon_size(14.)
                            .outline()
                            .small()
                            .clicked()
                    })
            });
        if clicked {
            self.reload_detail();
        }
    }
    fn select_review(&mut self, ui: &Ui<'_>, side: &str, line: u32) {
        self.workspace.selection = Some(if ui.input().shift {
            self.workspace
                .selection
                .as_ref()
                .filter(|(s, _, _)| s == side)
                .map(|(_, start, _)| (side.into(), *start, line))
                .unwrap_or((side.into(), line, line))
        } else {
            (side.into(), line, line)
        });
    }
    fn diff_ui(&mut self, ui: &mut Ui<'_>) {
        let review = std::mem::take(&mut self.workspace.review);
        if review["binary"] == true {
            // Web: `px-3 py-2 text-xs text-muted-foreground`.
            ui.row().w_fill().px(12).py(8).children(|ui| {
                ui.text(assets::t("changes.binary"))
                    .text_sm()
                    .muted()
                    .w_fill();
            });
        }
        let rows = review["rows"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        // Rows run in line order, so the widest number is the last one on each side.
        let last = |field: &str| rows.iter().rev().find_map(|row| row[field].as_u64());
        let last = last("oldLine").max(last("newLine")).unwrap_or(0);
        let wrap = rows.len() <= 200 && self.product.prefs["codeWrap"] != false;
        if !wrap {
            self.workspace.code.measure_diff(
                ui,
                self.product.prefs["fontMono"].as_str().unwrap_or(""),
                rows,
            );
        }
        let code_theme = crate::code_view::theme(ui);
        let pitch = code_theme.control_height_sm;
        // Web GitReview: `max(3, digits)ch` of the code font plus `px-2` on each side.
        let digit = self.mono_digit_width(ui, code_theme.font_size_sm);
        let number_width = decimal_digits(last as usize).max(3) as f32 * digit + 16.;
        let content_width = (!wrap).then_some(self.workspace.code.width + 2. * number_width + 32.);
        let generation = self.workspace.detail_revision;
        let selection_generation = (generation, self.workspace.context_rows);
        let language = self
            .workspace
            .path
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_owned();
        ui.with_theme(code_theme, |ui| {
        let text_width = if wrap {
            cpui::Sizing::Fixed((ui.available_width() - 2. * number_width - 16. - 2.).max(1.))
        } else {
            cpui::Sizing::FILL
        };
        let list=crate::code_view::preview_scrollbar(ui.list(rows.len()+1).estimated_row_height_px(pitch).fill());
        let list=match content_width {Some(width)=>list.content_width(width),None=>list};
        let list=list.show(|ui,i| {
            if let Some(gap)=self.workspace.gaps.get(&i).cloned()
                && expand_strip(ui,self.workspace.context_pending||self.workspace.context_rows>=4000){
                    let count=gap["count"].as_u64().unwrap_or(100).min(100).min(4000-self.workspace.context_rows as u64) as u32;
                    self.workspace.context_pending=true;
                    self.rpc("workspace.gitReviewContext",json!({"cwd":self.workspace.cwd,"path":self.workspace.path,"oldPath":self.workspace.old_path,"snapshot":review["snapshot"],"oldLine":gap["oldLine"],"newLine":gap["newLine"],"count":count}),Pending::Context{generation:self.workspace.detail_revision,snapshot:review["snapshot"].as_str().unwrap_or("").into(),old_line:gap["oldLine"].as_u64().unwrap_or(0) as u32,new_line:gap["newLine"].as_u64().unwrap_or(0) as u32,count});
                }
            if i==rows.len(){return;}
            let row=&rows[i];let p=assets::current_palette();
            let text = row["text"].as_str().unwrap_or("");
            // Web: hunk and meta rows are muted text; changed rows get the diff fill and a +/− marker.
            let (fill,marker,marker_color)=match row["kind"].as_str().unwrap_or(""){
                "added"=>(assets::color(&p["diffAddition"]),"+",assets::color(&p["diffAdditionForeground"])),
                "removed"=>(assets::color(&p["diffDeletion"]),"−",assets::color(&p["diffDeletionForeground"])),
                "hunk"|"meta"=>{
                    // Web: `border-b border-border/60 px-2`.
                    let separator=ui.theme().border.alpha(0.6);
                    ui.column().w(cpui::Sizing::Percent(1.)).min_h(pitch).px(8).items_start().children(|ui| {
                        ui.selection_block(("diff",selection_generation),[i as u64,0,0],|ui| {
                            ui.text(text).mono().text_sm().line_height(20.).muted().w_fill().selectable();
                        });
                        ui.row().absolute().left(0).right(0).bottom(0).h(1).bg(separator).children(|_| {});
                    });
                    return;
                }
                _=>(Color::hex(0).alpha(0.)," ",Color::hex(0).alpha(0.)),
            };
            // Web: `border-s-2` in the marker colour at 60%, transparent on context rows.
            ui.row().w_fill().min_h(pitch).bg(fill).items_stretch().children(|ui| {
            ui.column().w(2).bg(marker_color.alpha(0.6)).children(|_| {});
            ui.row().w_fill().min_h(pitch).items_start().children(|ui| {
                for (field,side) in [("oldLine","old"),("newLine","new")] {if let Some(line)=row[field].as_u64() {self.review_gutter(ui,side,line as u32,number_width);}else{ui.text("").w(number_width);}}
                ui.text(marker).mono().text_sm().line_height(20.).text_color(marker_color).w(16);
                ui.selection_block(("diff",selection_generation),[i as u64,0,0],|ui| {
                    let runs = self.workspace.code.line(text,&language);
                    crate::code_view::paint(ui, runs, text_width);
                });
            });
            });
        });
        if let Some((side,line))=&self.workspace.note_jump {
            let field=if side=="old" {"oldLine"}else{"newLine"};
            if let Some(index)=rows.iter().position(|row|row[field].as_u64()==Some(*line as u64)) {ui.set_top_row(&list,index,0.);self.workspace.note_jump=None;}
        }
        });
        if review["truncated"] == true {
            bottom_notice(ui, assets::t("changes.truncated"), 12.);
        }
        self.note_drag_end(ui);
        if let Some(range) = ui.take_selection_copy(("diff", selection_generation)) {
            ui.copy_text(crate::code_view::copy(
                rows.iter().map(|row| row["text"].as_str().unwrap_or("")),
                range,
            ));
        }
        self.workspace.review = review;
    }
}
/// Reading Markdown temporarily borrows a quarter of the visible chat width.
pub(crate) fn markdown_split(available: f32, ordinary: f32, manual: Option<f32>) -> f32 {
    manual
        .unwrap_or(ordinary * 0.75)
        .clamp(320., (available - 341.).max(320.))
}
pub fn chat_width(available: f32, max: f32, saved: Option<f32>) -> f32 {
    saved
        .unwrap_or_else(|| (available.min(max) * 0.5).max(320.))
        .clamp(320., (available - 340.).max(320.))
}

#[cfg(test)]
mod tests {
    use super::*;
    use arco_proto::rpc::{FilePreviewContent, WorkspaceFileResult};

    fn trace_fixture() -> Conversation {
        let mut app = Conversation::default();
        app.product.connected = true;
        app.workspace.cwd = "C:/repo/sub".into();
        app.workspace.status = json!({"root":"C:/repo","isRepo":true});
        app.read_file("file.rs".into());
        let mut preview = file(
            "file.rs",
            FilePreviewContent::Text {
                text: "first row\nsecond row\nthird row\n".into(),
                language: Some("rust".into()),
                truncated: false,
            },
        );
        preview["resolvedPath"] = json!("C:/repo/sub/file.rs");
        preview["review"] = json!({"snapshot":"file","lastLine":3,"notes":[]});
        app.receive_reply(app.product.next, preview);
        app
    }
    fn trace_result() -> Value {
        json!({"path":"sub/file.rs","snapshot":"head","fileSnapshot":"file","lineCount":3,
            "ranges":[{"startLine":1,"lineCount":3,"commit":"abcdef0123456789abcdef0123456789abcdef01","sourceLine":100,"sourcePath":"old/name.rs"}],"commits":[]})
    }

    #[test]
    fn a_file_the_user_stays_on_is_blamed_ahead_once_and_blame_or_another_file_cancels_it() {
        let mut app = trace_fixture();
        if !spare_cores() {
            assert!(app.workspace.blame_prefetch.is_none());
            return;
        }
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        let opened = std::time::Instant::now();
        assert!(app.prefetch_blame_at(opened).is_some());
        assert!(commands.try_recv().is_err());
        let due = opened + BLAME_PREFETCH_DELAY;
        assert_eq!(app.prefetch_blame_at(due), None);
        let crate::backend::Command::Rpc(_, "workspace.gitBlame", params) =
            commands.try_recv().unwrap()
        else {
            panic!("Expected the blame prefetch RPC");
        };
        assert_eq!(
            params,
            json!({"cwd":"C:/repo/sub","path":"sub/file.rs","startLine":1,"endLine":400,"prefetch":true})
        );
        assert_eq!(app.prefetch_blame_at(due), None);
        assert!(commands.try_recv().is_err());
        for leave in ["blame", "file"] {
            let mut app = trace_fixture();
            let (backend, mut commands) = crate::backend::Backend::recording();
            app.backend = Some(backend);
            if leave == "blame" {
                app.workspace.detail = Detail::File { blame: true };
            } else {
                app.workspace.detail_revision += 1;
            }
            assert_eq!(app.prefetch_blame_at(due + BLAME_PREFETCH_DELAY), None);
            assert!(commands.try_recv().is_err());
            assert!(app.workspace.blame_prefetch.is_none());
        }
    }

    #[test]
    fn trace_line_uses_repository_paths_rename_offsets_and_original_file_navigation() {
        let mut app = trace_fixture();
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.trace_source_line(2);
        let request = app.product.next;
        let crate::backend::Command::Rpc(_, "workspace.gitBlame", params) =
            commands.try_recv().unwrap()
        else {
            panic!("Expected a line blame RPC");
        };
        assert_eq!(
            params,
            json!({"cwd":"C:/repo/sub","path":"sub/file.rs","startLine":2,"endLine":2})
        );
        app.receive_reply(request, trace_result());
        assert_eq!(app.workspace.path, "old/name.rs");
        assert_eq!(
            app.workspace.detail,
            Detail::CommitDiff("abcdef0123456789abcdef0123456789abcdef01".into())
        );
        assert_eq!(app.workspace.note_jump, Some(("new".into(), 101)));
        let crate::backend::Command::Rpc(_, "workspace.gitCommitDiff", params) =
            commands.try_recv().unwrap()
        else {
            panic!("Expected the traced commit file diff RPC");
        };
        assert_eq!(params["cwd"], "C:/repo/sub");
        assert_eq!(params["path"], "old/name.rs");
        assert_eq!(params["id"], "abcdef0123456789abcdef0123456789abcdef01");
        app.back_detail();
        app.back_detail();
        assert_eq!(app.workspace.detail, Detail::File { blame: false });
        assert_eq!(app.workspace.path, "file.rs");
    }

    #[test]
    fn trace_line_rejects_old_snapshots_other_files_uncommitted_lines_and_late_replies() {
        for failure in ["snapshot", "path", "uncommitted"] {
            let mut app = trace_fixture();
            app.trace_source_line(2);
            let request = app.product.next;
            let mut result = trace_result();
            match failure {
                "snapshot" => result["fileSnapshot"] = json!("older"),
                "path" => result["path"] = json!("other/file.rs"),
                _ => result["ranges"][0]["commit"] = Value::Null,
            }
            app.receive_reply(request, result);
            assert_eq!(app.workspace.detail, Detail::File { blame: false });
            assert_eq!(app.product.next, request);
            assert!(!app.workspace.error.is_empty());
        }
        let mut app = trace_fixture();
        app.trace_source_line(2);
        let request = app.product.next;
        app.show_workspace_at("files", "D:/another-repo".into());
        app.receive_reply(request, trace_result());
        assert_eq!(app.workspace.cwd, "D:/another-repo");
        assert_eq!(app.workspace.detail, Detail::Empty);
        assert!(app.workspace.trace_line.is_none());
        let mut app = trace_fixture();
        app.trace_source_line(1);
        let old = app.product.next;
        app.trace_source_line(3);
        let newest = app.product.next;
        app.receive_reply(old, trace_result());
        assert_eq!(app.workspace.detail, Detail::File { blame: false });
        assert_eq!(app.workspace.trace_line, Some(3));
        app.receive_reply(newest, trace_result());
        assert_eq!(app.workspace.note_jump, Some(("new".into(), 102)));
    }

    #[cfg(windows)]
    #[test]
    fn source_row_context_menu_traces_its_line_without_enabling_blame() {
        struct Page(Conversation);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.source_ui(ui);
            }
        }
        for highlighted in [true, false] {
            for target in ["body", "gutter"] {
                let mut app = trace_fixture();
                if !highlighted {
                    app.workspace.code.source.clear();
                }
                let (backend, mut commands) = crate::backend::Backend::recording();
                app.backend = Some(backend);
                let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 600.);
                let row = if target == "body" {
                    d.nodes()
                        .into_iter()
                        .find(|(_, node)| {
                            node.label() == Some("second row") || node.value() == Some("second row")
                        })
                        .unwrap()
                        .1
                } else {
                    d.node(cpui::accesskit::Role::Button, "2")
                }
                .bounds()
                .unwrap();
                assert!(row.x1 > row.x0 && row.y1 > row.y0);
                d.ctx.input.pointer =
                    Some(((row.x0 + row.x1) as f32 / 2., (row.y0 + row.y1) as f32 / 2.));
                d.ctx.input.secondary = true;
                d.frame();
                d.ctx.input.secondary = false;
                d.frame();
                d.click(
                    cpui::accesskit::Role::MenuItem,
                    &assets::t("git.traceLine").replace("{line}", "2"),
                );
                let mut traced = None;
                while let Ok(command) = commands.try_recv() {
                    if let crate::backend::Command::Rpc(_, "workspace.gitBlame", params) = command {
                        traced = Some(params);
                    }
                }
                assert_eq!(
                    traced.unwrap(),
                    json!({"cwd":"C:/repo/sub","path":"sub/file.rs","startLine":2,"endLine":2})
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn traced_commit_file_opens_at_its_original_source_line() {
        struct Page(Conversation);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.diff_ui(ui);
            }
        }
        let mut app = trace_fixture();
        app.trace_source_line(2);
        app.receive_reply(app.product.next, trace_result());
        app.receive_reply(app.product.next,json!({"path":"old/name.rs","oldPath":null,"binary":false,"truncated":false,"notes":[],
            "rows":(1..=300).map(|line|json!({"kind":"added","oldLine":null,"newLine":line,"text":format!("traced line {line}")})).collect::<Vec<_>>()}));
        let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 600.);
        d.frame();
        assert!(d.app.0.workspace.note_jump.is_none());
        assert!(
            d.nodes()
                .iter()
                .any(|(_, node)| node.label() == Some("traced line 101")
                    || node.value() == Some("traced line 101"))
        );
    }

    #[test]
    fn changing_tabs_releases_a_stale_commit_lookup() {
        let mut app = Conversation::default();
        app.show_workspace_at("history", "C:/repo".into());
        app.workspace.find_pending = true;
        app.workspace.find_epoch = app.workspace.detail_revision;
        app.workspace_fetch(
            "workspace.gitCommit",
            json!({"cwd":"C:/repo","id":"main"}),
            "workspace:find-commit",
        );
        let old = app.product.next;
        app.show_workspace_at("files", "C:/repo".into());
        app.show_workspace_at("history", "C:/repo".into());
        app.receive_reply(old, json!({"id":"old"}));
        assert!(!app.workspace.find_pending);
        assert_eq!(app.workspace.detail, Detail::Empty);
    }

    #[cfg(windows)]
    #[test]
    fn truncated_source_marks_the_limit_and_only_complete_lines_allow_notes() {
        struct Page(Conversation);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.source_ui(ui);
            }
        }
        let mut app = Conversation::default();
        app.read_file("large.rs".into());
        let mut preview = file(
            "large.rs",
            FilePreviewContent::Text {
                text: "complete\npartial".into(),
                language: Some("rust".into()),
                truncated: true,
            },
        );
        preview["review"] = json!({"snapshot":"prefix","lastLine":1,"notes":[]});
        app.receive_reply(app.product.next, preview);
        let d = crate::test_driver::Driver::new(Page(app));
        let warning = d
            .nodes()
            .into_iter()
            .find(|(_, node)| {
                node.role() == cpui::accesskit::Role::Label
                    && node.value() == Some(assets::t("preview.truncated"))
            })
            .expect("The truncation notice must be exposed as text")
            .1;
        let bounds = warning
            .bounds()
            .expect("The truncation notice must be laid out");
        assert!(
            bounds.x1 > bounds.x0
                && bounds.y1 > bounds.y0
                && bounds.x0 >= 0.
                && bounds.y0 >= 0.
                && bounds.x1 <= 400.
                && bounds.y1 <= 300.
        );
        assert!(
            d.nodes()
                .iter()
                .any(|(_, node)| node.role() == cpui::accesskit::Role::Button
                    && node.label() == Some("1"))
        );
        assert!(
            !d.nodes()
                .iter()
                .any(|(_, node)| node.role() == cpui::accesskit::Role::Button
                    && node.label() == Some("2"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn rendered_markdown_review_uses_the_whole_original_source_block() {
        struct Page(Conversation);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.source_ui(ui);
                self.0.review_composer(ui);
            }
        }
        let mut app = Conversation::default();
        app.read_file("doc.md".into());
        let mut preview = file(
            "doc.md",
            FilePreviewContent::Text {
                text: "# Title\n\nfirst\nsecond\n".into(),
                language: Some("markdown".into()),
                truncated: false,
            },
        );
        preview["review"] = json!({"snapshot":"file","lastLine":4,"notes":[]});
        app.receive_reply(app.product.next, preview);
        let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 600.);
        d.click(
            cpui::accesskit::Role::Button,
            &format!("{} · 3–4", assets::t("review.add")),
        );
        assert_eq!(d.app.0.workspace.selection, Some(("source".into(), 3, 4)));
        d.app.0.workspace.note = "unsent review".into();
        d.key(cpui::Key::Escape);
        d.frame();
        assert!(d.app.0.workspace.selection.is_none());
        assert_eq!(d.app.0.workspace.note, "unsent review");
    }
    #[test]
    fn file_history_and_blame_paths_are_relative_to_the_repository_not_thread_subdirectory() {
        assert_eq!(
            repo_file_path("C:\\repo", "C:\\repo\\src", "C:\\repo\\src\\中文.rs").as_deref(),
            Some("src/中文.rs")
        );
        assert_eq!(
            repo_file_path("C:\\repo", "C:\\repo\\src", "中文.rs").as_deref(),
            Some("src/中文.rs")
        );
        assert!(repo_file_path("C:\\repo", "C:\\repo", "D:\\elsewhere.rs").is_none());
        assert!(repo_file_path("C:\\repo", "C:\\repo", "C:\\repository\\other.rs").is_none());
        let mut app = Conversation::default();
        app.workspace.cwd = "C:\\repo\\src".into();
        app.workspace.path = "中文.rs".into();
        app.workspace.detail = Detail::File { blame: false };
        app.workspace.file = json!({"resolvedPath":"C:\\repo\\src\\中文.rs"});
        app.workspace.status = json!({"root":"C:\\repo"});
        app.history(true);
        assert_eq!(
            app.workspace.log_params(0).path.as_deref(),
            Some("src/中文.rs")
        );
    }
    #[test]
    fn preview_file_history_follows_the_previewed_file_and_blame() {
        let mut app = Conversation::default();
        app.workspace.tab = "files".into();
        app.workspace.path = "a.rs".into();
        app.workspace.detail = Detail::File { blame: false };
        app.toggle_file_history();
        assert!(app.file_history_open());
        assert_eq!(app.workspace.tab, "files");
        assert_eq!(app.workspace.log_params(0).path.as_deref(), Some("a.rs"));
        app.workspace.detail = Detail::Commit("c".into());
        assert!(!app.file_history_open());
        app.workspace.detail = Detail::File { blame: false };
        assert!(app.file_history_open());
        app.workspace.path = "b.rs".into();
        assert!(!app.file_history_open());
        app.toggle_file_history();
        assert!(app.file_history_open());
        app.toggle_file_history();
        assert!(!app.file_history_open());
        app.toggle_file_history();
        app.toggle_blame();
        assert!(!app.file_history_open());
        app.toggle_file_history();
        assert!(app.file_history_open());
        assert_eq!(app.workspace.detail, Detail::File { blame: false });
        app.workspace.detail = Detail::File { blame: true };
        assert!(!app.file_history_open());
    }
    fn file(path: &str, content: FilePreviewContent) -> Value {
        json!(WorkspaceFileResult {
            path: path.into(),
            resolved_path: format!("C:/{path}"),
            size_bytes: 8,
            content,
            review: None
        })
    }
    fn text(path: &str) -> Value {
        file(
            path,
            FilePreviewContent::Text {
                text: "source".into(),
                language: Some("rust".into()),
                truncated: false,
            },
        )
    }
    #[test]
    fn reopening_a_diff_shows_the_recent_result_and_reuses_rows_for_its_snapshot() {
        let mut app = Conversation::default();
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.workspace.cwd = "C:/repo".into();
        let rows = json!([{"kind":"added","text":"x","oldLine":null,"newLine":1}]);
        let gaps = json!([{"beforeRow":0,"oldLine":1,"newLine":1,"count":4}]);
        app.read_diff("a.rs".into(), None, None);
        let crate::backend::Command::Rpc(_, "workspace.gitReview", params) =
            commands.try_recv().unwrap()
        else {
            panic!("Expected a review RPC");
        };
        assert!(params.get("knownSnapshot").is_none());
        app.receive_reply(
            app.product.next,
            json!({"path":"a.rs","snapshot":"s1","rows":rows,"gaps":gaps,"notes":[]}),
        );
        for path in ["b.rs", "c.rs", "d.rs"] {
            app.read_diff(path.into(), None, None);
            app.receive_reply(
                app.product.next,
                json!({"path":path,"snapshot":path,"rows":[],"gaps":[]}),
            );
        }
        app.read_diff("a.rs".into(), None, None);
        assert!(app.workspace.review.is_null());
        for path in ["c.rs", "d.rs", "a.rs"] {
            app.read_diff(path.into(), None, None);
            app.receive_reply(
                app.product.next,
                json!({"path":path,"snapshot":"s1","rows":rows,"gaps":gaps,"notes":[]}),
            );
        }
        app.read_file("other.rs".into());
        while commands.try_recv().is_ok() {}
        app.read_diff("a.rs".into(), None, None);
        assert_eq!(app.workspace.review["rows"], rows);
        assert_eq!(app.workspace.gaps.len(), 1);
        let crate::backend::Command::Rpc(_, "workspace.gitReview", params) =
            commands.try_recv().unwrap()
        else {
            panic!("Expected a review RPC");
        };
        assert_eq!(params["knownSnapshot"], "s1");
        app.receive_reply(
            app.product.next,
            json!({"path":"a.rs","snapshot":"s1","rows":[],"gaps":[],"notes":[],"truncated":true}),
        );
        assert_eq!(app.workspace.review["rows"], rows);
        assert_eq!(app.workspace.review["truncated"], true);
        app.read_diff("a.rs".into(), None, None);
        let changed = json!([{"kind":"removed","text":"y","oldLine":1,"newLine":null}]);
        app.receive_reply(
            app.product.next,
            json!({"path":"a.rs","snapshot":"s2","rows":changed,"gaps":[]}),
        );
        assert_eq!(app.workspace.review["rows"], changed);
    }
    fn last_key(app: &Conversation) -> &str {
        match &app.product.pending[&app.product.next] {
            Pending::Data(key, ..) => key,
            _ => panic!("workspace data request"),
        }
    }
    #[test]
    fn blame_receipts_and_errors_cannot_cross_a_toggle_or_file_change() {
        let mut app = Conversation::default();
        app.workspace.detail = Detail::File { blame: true };
        app.workspace.lines = vec![String::new(); 3000];
        app.workspace.file["review"] = json!({"snapshot":"file"});
        app.request_blame_range(2500, 2520);
        let old = app.product.next;
        app.workspace.blame.reset();
        app.request_blame_range(2500, 2520);
        let current = app.product.next;
        let response = json!({"path":"file.rs","snapshot":"head","fileSnapshot":"file","lineCount":3000,
            "ranges":[{"startLine":2201,"lineCount":600,"sourceLine":1}],"commits":[]});
        app.receive_reply(old, response.clone());
        assert!(app.workspace.blame.line(2500).is_none());
        app.receive_reply(current, response);
        assert!(app.workspace.blame.line(2500).is_some());
        app.request_blame_range(0, 20);
        let old = app.product.next;
        app.read_file("other.rs".into());
        app.reject_reply(old, "fixture".into(), "late failure".into());
        assert!(app.workspace.error.is_empty() && app.workspace.blame.error.is_empty());
    }
    #[test]
    fn file_and_image_origins_return_after_commit_details_and_ignore_late_replies() {
        for preview in [
            text("file.rs"),
            file(
                "picture.png",
                FilePreviewContent::Image {
                    mime_type: "image/png".into(),
                    base64: "opaque".into(),
                },
            ),
        ] {
            let mut app = Conversation::default();
            let path = preview["path"].as_str().unwrap().to_owned();
            app.read_file(path.clone());
            app.receive_reply(app.product.next, preview);
            app.history(true);
            let history = app.product.next;
            app.open_commit("commit-a".into());
            let commit = app.product.next;
            assert_eq!(app.workspace.detail, Detail::Commit("commit-a".into()));
            assert!(app.workspace.file.is_null() && app.workspace.image.is_none());
            app.receive_reply(
                history,
                json!({"snapshot":"history","commits":[{"id":"a"}],"start":0}),
            );
            assert_eq!(app.workspace.log.snapshot.as_deref(), Some("history"));
            app.back_detail();
            assert_eq!(app.workspace.detail, Detail::File { blame: false });
            assert_eq!(app.workspace.path, path);
            assert_eq!(last_key(&app), "workspace:file");
            app.receive_reply(commit, json!({"id":"commit-a","message":"late"}));
            assert!(app.workspace.commit.is_null());
            assert!(matches!(app.workspace.detail, Detail::File { .. }));
        }
    }
    #[test]
    fn commit_diff_returns_by_level_and_preserves_the_renamed_worktree_target() {
        let mut app = Conversation::default();
        app.read_diff("new.rs".into(), Some("old.rs".into()), None);
        app.receive_reply(
            app.product.next,
            json!({"snapshot":"worktree","rows":[],"gaps":[]}),
        );
        app.open_commit("short".into());
        app.receive_reply(
            app.product.next,
            json!({"id":"full-id","message":"commit","files":[]}),
        );
        app.open_commit("parent".into());
        app.receive_reply(
            app.product.next,
            json!({"id":"parent-full","message":"parent","files":[]}),
        );
        app.read_diff(
            "commit.rs".into(),
            Some("before.rs".into()),
            Some("parent-full".into()),
        );
        assert_eq!(last_key(&app), "workspace:commit-diff");
        app.receive_reply(app.product.next, json!({"rows":[],"gaps":[]}));
        assert_eq!(app.workspace.review["snapshot"], "parent-full");
        app.reload_detail();
        assert_eq!(last_key(&app), "workspace:commit-diff");
        app.back_detail();
        assert_eq!(app.workspace.detail, Detail::Commit("parent-full".into()));
        assert_eq!(app.workspace.commit["message"], "parent");
        app.reload_detail();
        assert_eq!(last_key(&app), "workspace:commit");
        let late = app.product.next;
        app.back_detail();
        assert_eq!(app.workspace.detail, Detail::WorktreeReview);
        assert_eq!(app.workspace.path, "new.rs");
        assert_eq!(app.workspace.old_path.as_deref(), Some("old.rs"));
        assert_eq!(last_key(&app), "workspace:review");
        app.receive_reply(late, json!({"id":"parent-full","message":"late"}));
        assert!(app.workspace.commit.is_null());
    }
    #[test]
    fn external_refresh_retains_the_note_and_blocks_a_stale_anchor_only_on_change() {
        let mut app = Conversation::default();
        app.workspace.open = true;
        app.workspace.cwd = "C:/project".into();
        app.read_file("note.rs".into());
        let mut preview = text("note.rs");
        preview["review"] = json!({"snapshot":"s1","lastLine":1,"notes":[]});
        app.receive_reply(app.product.next, preview.clone());
        app.workspace.note = "keep this".into();
        app.workspace.selection = Some(("source".into(), 1, 1));
        app.refresh_open_workspace();
        app.receive_reply(app.product.next, preview.clone());
        assert!(!app.workspace.note_blocked);
        app.refresh_open_workspace();
        preview["review"]["snapshot"] = json!("s2");
        app.receive_reply(app.product.next, preview);
        assert_eq!(app.workspace.note, "keep this");
        assert_eq!(app.workspace.selection, Some(("source".into(), 1, 1)));
        assert!(app.workspace.note_blocked);
    }
    #[test]
    fn old_detail_requests_cannot_replace_a_new_target_or_its_notes() {
        let mut app = Conversation::default();
        app.read_file("old.rs".into());
        let old = app.product.next;
        app.open_commit("a".into());
        app.receive_reply(old, text("old.rs"));
        assert!(app.workspace.file.is_null());
        app.read_diff("diff.rs".into(), None, None);
        let old = app.product.next;
        app.open_commit("b".into());
        app.receive_reply(old, json!({"snapshot":"old","rows":[{}]}));
        assert!(app.workspace.review.is_null());
        app.read_file("note.rs".into());
        let mut preview = text("note.rs");
        preview["review"] = json!({"snapshot":"note","lastLine":1,"notes":[]});
        app.receive_reply(app.product.next, preview);
        app.workspace.note = "old note".into();
        app.workspace.selection = Some(("source".into(), 1, 1));
        app.save_note();
        let old = app.product.next;
        app.read_file("new.rs".into());
        app.receive_reply(app.product.next, text("new.rs"));
        app.receive_reply(old, json!({"text":"old note"}));
        assert!(app.workspace.file["review"].is_null());
    }
    #[test]
    fn note_receipts_clear_only_the_submitted_draft_and_prevent_duplicate_sends() {
        let mut app = Conversation::default();
        app.read_file("file.rs".into());
        let mut preview = text("file.rs");
        preview["review"] = json!({"snapshot":"file","lastLine":2,"notes":[]});
        app.receive_reply(app.product.next, preview);
        app.workspace.selection = Some(("source".into(), 1, 1));
        app.workspace.note = "first".into();
        app.save_note();
        let first = app.product.next;
        assert!(app.note_pending());
        app.save_note();
        assert_eq!(app.product.next, first);
        app.workspace.note = "second".into();
        app.workspace.selection = Some(("source".into(), 2, 2));
        app.receive_reply(first, json!({"id":"first","text":"first"}));
        assert_eq!(app.workspace.note, "second");
        assert_eq!(app.workspace.selection, Some(("source".into(), 2, 2)));
        assert_eq!(
            app.workspace.file["review"]["notes"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        app.save_note();
        app.receive_reply(app.product.next, json!({"id":"second","text":"second"}));
        assert!(app.workspace.note.is_empty() && app.workspace.selection.is_none());
        assert_eq!(
            app.workspace.file["review"]["notes"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }
    #[test]
    fn an_unchanged_note_retry_keeps_its_idempotency_identifier() {
        let mut app = Conversation::default();
        app.read_file("file.rs".into());
        let mut preview = text("file.rs");
        preview["review"] = json!({"snapshot":"file","lastLine":2,"notes":[]});
        app.receive_reply(app.product.next, preview);
        app.workspace.selection = Some(("source".into(), 1, 1));
        app.workspace.note = "note".into();
        app.save_note();
        let first = app.workspace.note_attempt.as_ref().unwrap().1.clone();
        app.reject_reply(
            app.product.next,
            "delivery_unknown".into(),
            "timeout".into(),
        );
        assert_eq!(app.workspace.note, "note");
        app.save_note();
        assert_eq!(app.workspace.note_attempt.as_ref().unwrap().1, first);
        app.reject_reply(app.product.next, "fixture".into(), "failed".into());
        app.workspace.note = "edited".into();
        app.save_note();
        assert_ne!(app.workspace.note_attempt.as_ref().unwrap().1, first);
    }
    #[test]
    fn expanded_context_notes_map_the_first_line_on_either_side_in_both_directions() {
        for (side, base, other) in [("old", 41, 48), ("new", 48, 41)] {
            for (start, end) in [(base, base), (base, base + 1), (base + 1, base)] {
                let mut app = Conversation::default();
                app.read_diff("file.rs".into(), None, None);
                app.receive_reply(
                    app.product.next,
                    json!({"snapshot":"context","notes":[],"gaps":[],"rows":[
                        {"kind":"context","oldLine":41,"newLine":48,"text":"expanded first"},
                        {"kind":"context","oldLine":42,"newLine":49,"text":"expanded second"}
                    ]}),
                );
                app.workspace.selection = Some((side.into(), start, end));
                app.workspace.note = "context note".into();
                app.save_note();
                let params = &app.workspace.note_attempt.as_ref().unwrap().0;
                assert_eq!(params["contextLine"], other);
                assert_eq!(params["startLine"], start.min(end));
                assert_eq!(params["endLine"], start.max(end));
                let id = app.product.next;
                app.receive_reply(id, json!({"text":"context note"}));
                assert!(app.workspace.note.is_empty() && app.workspace.selection.is_none());
            }
        }
    }
    #[test]
    fn an_acknowledged_attempt_is_not_reused_after_the_draft_was_edited() {
        let mut app = Conversation::default();
        app.read_file("file.rs".into());
        let mut preview = text("file.rs");
        preview["review"] = json!({"snapshot":"file","lastLine":2,"notes":[]});
        app.receive_reply(app.product.next, preview);
        app.workspace.selection = Some(("source".into(), 1, 1));
        app.workspace.note = "first".into();
        app.save_note();
        let first = app.workspace.note_attempt.as_ref().unwrap().1.clone();
        app.workspace.note = "second".into();
        app.receive_reply(app.product.next, json!({"id":first,"text":"first"}));
        assert_eq!(app.workspace.note, "second");
        assert!(app.workspace.note_attempt.is_none());
        app.workspace.note = "first".into();
        app.save_note();
        assert_ne!(app.workspace.note_attempt.as_ref().unwrap().1, first);
    }
    #[cfg(windows)]
    #[test]
    fn returning_from_a_file_preview_keeps_the_tree_and_discards_its_late_reply() {
        struct Page(Conversation);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.workspace_ui(ui);
            }
        }
        let mut app = Conversation::default();
        app.workspace.open = true;
        app.workspace.tab = "files".into();
        app.workspace.cwd = "C:/fixture".into();
        app.read_file("src/file.rs".into());
        let old_request = app.product.next;
        let mut d = crate::test_driver::Driver::with_size(Page(app), 900., 600.);
        d.click(cpui::accesskit::Role::Button, assets::t("files.back"));
        assert!(d.app.0.workspace.open);
        assert_eq!(d.app.0.workspace.tab, "files");
        assert_eq!(d.app.0.workspace.cwd, "C:/fixture");
        assert_eq!(d.app.0.workspace.detail, Detail::Empty);
        d.app.0.receive_reply(old_request, text("src/file.rs"));
        assert!(d.app.0.workspace.file.is_null());
        assert_eq!(d.app.0.workspace.detail, Detail::Empty);
    }
    #[cfg(windows)]
    #[test]
    fn failed_details_keep_the_reload_control_and_current_target() {
        struct Page(Conversation);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.workspace_ui(ui);
            }
        }
        for target in 0..3 {
            let mut app = Conversation::default();
            match target {
                0 => app.read_file("file.rs".into()),
                1 => app.read_diff("file.rs".into(), None, None),
                _ => app.open_commit("commit".into()),
            }
            app.reject_reply(app.product.next, "fixture".into(), "fixture failure".into());
            let mode = app.workspace.detail.clone();
            let mut d = crate::test_driver::Driver::with_size(Page(app), 900., 600.);
            assert!(
                d.nodes()
                    .iter()
                    .any(|(_, n)| n.label() == Some("fixture failure")
                        || n.value() == Some("fixture failure"))
            );
            let before = d.app.0.product.next;
            d.click(
                cpui::accesskit::Role::Button,
                crate::assets::t("git.reload"),
            );
            assert!(d.app.0.product.next > before);
            assert_eq!(d.app.0.workspace.detail, mode);
            assert!(d.app.0.workspace.error.is_empty());
        }
    }
    #[test]
    fn a_turn_ending_in_the_open_folder_reads_its_status_and_shown_file_again_in_place() {
        let mut app = Conversation::default();
        app.show_workspace_at("files", "C:/work".into());
        app.read_file("a.rs".into());
        app.receive_reply(app.product.next, text("a.rs"));
        let revision = app.workspace.detail_revision;
        let keys = |app: &Conversation| {
            app.product
                .pending
                .values()
                .filter_map(|pending| match pending {
                    Pending::Data(key, ..) => Some(*key),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let before = app.product.pending.len();
        app.refresh_workspace_after_turn(Some("C:/elsewhere"));
        app.refresh_workspace_after_turn(None);
        assert_eq!(app.product.pending.len(), before);
        app.refresh_workspace_after_turn(Some("c:\\work\\"));
        let keys = keys(&app);
        assert!(keys.contains(&"workspace:status"), "{keys:?}");
        assert!(keys.contains(&"workspace:file"), "{keys:?}");
        assert_eq!(app.workspace.detail_revision, revision);
        assert!(!app.workspace.lines.is_empty());
    }
    #[test]
    fn markdown_links_start_from_the_file_folder_and_anchors_find_their_heading_row() {
        assert_eq!(
            markdown_target("C:/work", "C:/work/docs", "guide.md"),
            "docs/guide.md"
        );
        assert_eq!(
            markdown_target("C:/work", "c:/work/docs", "../a/b.md"),
            "a/b.md"
        );
        assert_eq!(
            markdown_target("C:/work", "C:/work/docs", "./../../up.md"),
            "C:/up.md"
        );
        assert_eq!(markdown_target("/repo", "/repo", "x/./y.md"), "x/y.md");
        assert_eq!(
            markdown_target("C:/work", "C:/work/docs", "D:/a.md"),
            "D:/a.md"
        );
        let mut workspace = Workspace {
            cwd: "C:\\work".into(),
            path: "docs/readme.md".into(),
            ..Default::default()
        };
        assert_eq!(workspace.markdown_base(), "C:/work/docs");
        workspace.path = "readme.md".into();
        assert_eq!(workspace.markdown_base(), "C:/work");
        let text =
            "# Intro\n\nBody\n\n```\n# not a heading\n```\n\nSet Up Guide\n---\n\n## Intro\n";
        let (_, ranges) = crate::document::markdown_with_ranges(text);
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        workspace.markdown_ranges = ranges.clone();
        workspace.markdown_headings = markdown_headings(&lines, &ranges);
        let anchors: Vec<&str> = workspace
            .markdown_headings
            .iter()
            .map(|(anchor, _)| anchor.as_str())
            .collect();
        assert_eq!(anchors, ["intro", "set-up-guide", "intro-1"]);
        for (anchor, line) in [("intro", 1), ("Set-Up-Guide", 9), ("intro-1", 12)] {
            let row = workspace.heading_row(anchor).unwrap();
            let (start, end) = ranges[row];
            assert!(start <= line && line <= end, "{anchor}: {:?}", ranges[row]);
        }
        assert_eq!(workspace.heading_row("missing"), None);
    }
    #[cfg(windows)]
    #[test]
    fn markdown_workspace_images_zoom_without_a_selected_chat_and_links_keep_the_workspace() {
        struct Page(Conversation);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.source_ui(ui);
                self.0.image_dialog(ui);
            }
        }
        for zoom in [false, true] {
            let mut app = Conversation::default();
            app.product.cwd = "C:/different".into();
            app.workspace.cwd = "C:/work".into();
            app.read_file("doc.md".into());
            app.receive_reply(
                app.product.next,
                file(
                    "doc.md",
                    FilePreviewContent::Text {
                        text: "![art](pic.png) [document](notes%20two.md)".into(),
                        language: Some("markdown".into()),
                        truncated: false,
                    },
                ),
            );
            app.inline_images.begin(true);
            app.inline_images.get("C:/work", "pic.png");
            let key = app.inline_images.requests().pop().unwrap();
            app.inline_images.finish(
                key,
                Some(FilePreviewContent::Image {
                    mime_type: "image/png".into(),
                    base64: String::new(),
                }),
            );
            let picture = app.inline_images.get("C:/work", "pic.png").unwrap();
            *picture.borrow_mut() =
                Picture::Still(cpui::Bitmap::from_rgba(64, 64, vec![255; 64 * 64 * 4]).unwrap());
            let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 600.);
            assert!(d.app.0.selected.is_empty());
            if zoom {
                d.click(
                    cpui::accesskit::Role::Button,
                    crate::assets::t("native.previewImage"),
                );
                assert!(
                    d.nodes()
                        .iter()
                        .any(|(_, node)| node.label() == Some("100%"))
                );
            } else {
                d.click(cpui::accesskit::Role::Link, "document");
                assert_eq!(d.app.0.workspace.cwd, "C:/work");
                assert_eq!(d.app.0.workspace.path, "notes two.md");
            }
        }
    }
    #[cfg(windows)]
    #[test]
    fn inserting_context_during_a_text_selection_cannot_copy_a_different_row() {
        struct Page(Conversation);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.diff_ui(ui);
            }
        }
        let mut app = Conversation::default();
        app.read_diff("file.rs".into(), None, None);
        app.receive_reply(
            app.product.next,
            json!({"path":"file.rs","snapshot":"file","binary":false,"truncated":false,"notes":[],
            "gaps":[{"beforeRow":0,"oldLine":1,"newLine":1,"count":1}],
            "rows":[{"kind":"context","oldLine":2,"newLine":2,"text":"intended selection"}]}),
        );
        let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 400.);
        d.click(
            cpui::accesskit::Role::Button,
            crate::assets::t("native.expandContext"),
        );
        let context = d.app.0.product.next;
        let bounds = d
            .nodes()
            .iter()
            .find(|(_, node)| {
                node.label() == Some("intended selection")
                    || node.value() == Some("intended selection")
            })
            .unwrap()
            .1
            .bounds()
            .unwrap();
        d.ctx.input.pointer = Some((bounds.x0 as f32 + 1., (bounds.y0 + bounds.y1) as f32 / 2.));
        d.ctx.input.pressed = true;
        d.ctx.input.down = true;
        d.frame();
        d.ctx.input.pointer = Some((bounds.x1 as f32 - 1., (bounds.y0 + bounds.y1) as f32 / 2.));
        d.frame();
        d.ctx.input.released = true;
        d.ctx.input.down = false;
        d.frame();
        d.ctx.input.keys.push(cpui::Key::Copy);
        let copy = d.frame().clipboard.or(d.frame().clipboard);
        assert!(
            copy.as_deref()
                .is_some_and(|text| text.contains("intended")),
            "fixture must establish a real selection: {copy:?}"
        );
        d.app.0.receive_reply(context,json!([{"kind":"context","oldLine":1,"newLine":1,"text":"inserted must not be copied"}]));
        assert!(d.app.0.workspace.error.is_empty());
        d.frame();
        d.ctx.input.keys.push(cpui::Key::Copy);
        let copy = d.frame().clipboard.or(d.frame().clipboard);
        assert!(
            copy.as_deref()
                .is_none_or(|text| !text.contains("inserted")),
            "stale selection copied another row: {copy:?}"
        );
    }
    #[cfg(windows)]
    #[test]
    fn source_and_diff_wrap_short_rows_and_scroll_unwrapped_text_horizontally() {
        struct Page(Conversation, bool);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                if self.1 {
                    self.0.diff_ui(ui);
                } else {
                    self.0.source_ui(ui);
                }
            }
        }
        for diff in [false, true] {
            for text_scale in [1., 1.5] {
                let mut positions = Vec::new();
                for wrap in [true, false] {
                    let mut app = Conversation::default();
                    let long = format!("中文 = value; {}", "abcdefghij".repeat(20));
                    app.product.prefs["codeWrap"] = json!(wrap);
                    if diff {
                        app.read_diff("file.rs".into(), None, None);
                        app.receive_reply(
                            app.product.next,
                            json!({"snapshot":"file","gaps":[],"notes":[],"rows":[
                                {"kind":"added","oldLine":null,"newLine":1,"text":long},
                                {"kind":"context","oldLine":1,"newLine":2,"text":"second marker"}
                            ]}),
                        );
                    } else {
                        app.read_file("file.rs".into());
                        app.receive_reply(
                            app.product.next,
                            file(
                                "file.rs",
                                FilePreviewContent::Text {
                                    text: format!("{long}\nsecond marker"),
                                    language: Some("rust".into()),
                                    truncated: false,
                                },
                            ),
                        );
                    }
                    let mut d = crate::test_driver::Driver::with_size(Page(app, diff), 400., 600.);
                    d.ctx.set_system_text_scale(text_scale);
                    d.frame();
                    d.frame();
                    let find = |d: &crate::test_driver::Driver<Page>, text: &str| {
                        d.nodes()
                            .into_iter()
                            .find(|(_, n)| n.value() == Some(text) || n.label() == Some(text))
                            .unwrap()
                            .1
                            .bounds()
                            .unwrap()
                    };
                    let marker = find(&d, "second marker");
                    positions.push(marker.y0);
                    if wrap {
                        let bounds = find(&d, &long);
                        assert!(
                            bounds.x1 <= 400.5,
                            "wrapped line extends outside the preview: {bounds:?}"
                        );
                    } else {
                        assert!(
                            marker.y0 <= f64::from(20. * text_scale + 4.),
                            "unwrapped row must occupy one line: {marker:?}"
                        );
                        let before = marker.x0;
                        d.ctx.input.pointer = Some((300., 100.));
                        d.ctx.input.scroll_x = 200.;
                        d.frame();
                        d.frame();
                        assert!(
                            find(&d, "second marker").x0 < before - 100.,
                            "horizontal scroll must move source text"
                        );
                    }
                }
                assert!(
                    positions[0] > positions[1] + 40.,
                    "wrapping must keep the next row below its text: {positions:?}"
                );
            }
        }
    }
    #[cfg(windows)]
    #[test]
    fn source_scrolling_fetches_and_displays_blame_beyond_line_two_thousand() {
        struct Page(Conversation);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.source_ui(ui);
            }
        }
        let mut app = Conversation::default();
        app.workspace.detail = Detail::File { blame: true };
        app.workspace.lines = (0..30000).map(|i| format!("source {i}")).collect();
        app.workspace.file["review"] = json!({"snapshot":"file"});
        let mut d = crate::test_driver::Driver::with_size(Page(app), 900., 600.);
        let response = json!({"path":"file.rs","snapshot":"head","fileSnapshot":"file","lineCount":30000,
            "ranges":[{"startLine":1,"lineCount":30000,"commit":"full-commit-id","sourceLine":1}],"commits":[]});
        let first = d.app.0.product.next;
        d.app.0.receive_reply(first, response.clone());
        d.frame();
        d.ctx.input.pointer = Some((450., 300.));
        d.ctx.input.scroll = 50000.;
        d.frame();
        d.frame();
        let page = d.app.0.product.next;
        assert!(page > first, "scrolled viewport must request another page");
        d.app.0.receive_reply(page, response);
        d.frame();
        assert!(d.app.0.workspace.blame.line(2500).is_some());
        assert!(d.nodes().iter().any(
            |(_, n)| n.role() == cpui::accesskit::Role::Button && n.label() == Some("full-com")
        ));
        assert!(d.nodes().len() < 300, "source view must stay virtual");
    }
    #[cfg(windows)]
    #[test]
    fn blame_uses_full_commit_ids_and_uncommitted_lines_are_not_commit_buttons() {
        struct Page(Conversation);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.workspace_ui(ui);
            }
        }
        for commit in [Some("0123456789abcdef0123456789abcdef01234567"), None] {
            let mut app = Conversation::default();
            app.workspace.path = "file.rs".into();
            app.workspace.detail = Detail::File { blame: true };
            app.workspace.file = text("file.rs");
            app.workspace.lines = vec!["source".into()];
            app.workspace.blame.request(0, 1, 1);
            app.workspace.blame.receive(serde_json::from_value(json!({"path":"file.rs","snapshot":"head","fileSnapshot":"file","lineCount":1,"ranges":[{"startLine":1,"lineCount":1,"commit":commit,"sourceLine":1}],"commits":[]})).unwrap(),Some("file"));
            let mut d = crate::test_driver::Driver::with_size(Page(app), 900., 600.);
            if let Some(id) = commit {
                d.click(cpui::accesskit::Role::Button, "01234567");
                assert_eq!(d.app.0.workspace.detail, Detail::Commit(id.into()));
                let request = d.app.0.product.next;
                d.app.0.receive_reply(
                    request,
                    json!({"id":id,"message":"commit","files":[{"path":"changed.rs"}]}),
                );
                d.frame();
                d.click(cpui::accesskit::Role::Button, "changed.rs");
                assert_eq!(d.app.0.workspace.detail, Detail::CommitDiff(id.into()));
                d.app.0.back_detail();
                assert_eq!(d.app.0.workspace.detail, Detail::Commit(id.into()));
                d.app.0.back_detail();
                assert_eq!(d.app.0.workspace.detail, Detail::File { blame: true });
                let mut preview = text("file.rs");
                preview["review"] = json!({"snapshot":"file","lastLine":2,"notes":[]});
                d.app.0.receive_reply(d.app.0.product.next, preview);
                assert!(matches!(
                    d.app.0.product.pending.get(&d.app.0.product.next),
                    Some(Pending::Blame { .. })
                ));
            } else {
                assert!(
                    !d.nodes()
                        .iter()
                        .any(|(_, n)| n.role() == cpui::accesskit::Role::Button
                            && n.label() == Some("未提交"))
                );
                assert!(d.app.0.product.pending.is_empty());
            }
        }
    }
    #[test]
    fn switching_workspace_resets_an_inflight_context_lock() {
        let mut app = Conversation::default();
        app.workspace.cwd = "old".into();
        app.product.cwd = "new".into();
        app.workspace.context_pending = true;
        app.workspace.revision = 5;
        app.show_workspace("changes");
        assert!(!app.workspace.context_pending);
        assert_eq!(app.workspace.revision, 6);
    }
    #[test]
    fn changing_the_list_tab_keeps_an_inflight_detail_context_request() {
        let mut app = Conversation::default();
        app.workspace.cwd = "same".into();
        app.product.cwd = "same".into();
        app.workspace.context_pending = true;
        app.workspace.detail_revision = 7;
        app.show_workspace("history");
        assert!(app.workspace.context_pending);
        assert_eq!(app.workspace.detail_revision, 7);
    }
    #[test]
    fn file_history_keeps_its_query_and_discards_older_pages() {
        let mut app = Conversation::default();
        app.workspace.path = "renamed.rs".into();
        app.workspace_fetch("workspace.gitLog", json!({}), "workspace:log");
        let old = app.product.next;
        app.workspace.log.snapshot = Some("old".into());
        app.history(true);
        let new = app.product.next;
        assert!(app.workspace.log.snapshot.is_none());
        assert_eq!(
            app.workspace.log_params(100).path.as_deref(),
            Some("renamed.rs")
        );
        app.receive_reply(old, json!({"snapshot":"old","start":100,"commits":[{}]}));
        assert!(app.workspace.log.snapshot.is_none());
        app.receive_reply(
            new,
            json!({"snapshot":"new","start":0,"commits":[{"id":"first"}],"complete":false}),
        );
        assert_eq!(app.workspace.log.row(0).unwrap().0["id"], "first");
    }
    fn log_page(snapshot: &str, start: usize, end: usize) -> Value {
        json!({"snapshot":snapshot,"start":start,"commits":(start..end).map(|n|json!({"id":format!("{snapshot}-{n}")})).collect::<Vec<_>>(),"graph":[],"loaded":end,"complete":false,"truncated":false})
    }
    #[test]
    fn history_snapshot_replaces_cached_pages_at_absolute_offsets() {
        let mut app = Conversation::default();
        app.workspace.cwd = "C:/fixture".into();
        app.workspace.path = "renamed.rs".into();
        app.history(true);
        app.receive_reply(app.product.next, log_page("A", 0, 100));
        app.workspace_fetch(
            "workspace.gitLog",
            json!(app.workspace.log_params(100)),
            "workspace:log",
        );
        app.receive_reply(app.product.next, log_page("B", 100, 200));
        assert!(app.workspace.log.row(0).is_none());
        assert_eq!(app.workspace.log.row(100).unwrap().0["id"], "B-100");
        assert_eq!(
            app.workspace.log_params(0).path.as_deref(),
            Some("renamed.rs")
        );
        assert!(app.workspace.log_params(0).scope.is_none());
        app.workspace.log.first = 0;
        app.workspace.log.end = 20;
        assert_eq!(app.workspace.log.wanted(Default::default()).unwrap().0, 0);
    }
    #[test]
    fn history_pages_preserve_absolute_positions_across_unloaded_gaps() {
        let mut app = Conversation::default();
        app.history(false);
        app.receive_reply(app.product.next, log_page("A", 0, 100));
        app.workspace_fetch(
            "workspace.gitLog",
            json!(app.workspace.log_params(200)),
            "workspace:log",
        );
        app.receive_reply(app.product.next, log_page("A", 200, 300));
        assert!(app.workspace.log.row(100).is_none());
        assert_eq!(app.workspace.log.row(0).unwrap().0["id"], "A-0");
        assert_eq!(app.workspace.log.row(200).unwrap().0["id"], "A-200");
    }
    #[cfg(windows)]
    #[test]
    fn history_loading_indicator_stops_after_a_failed_request() {
        use cpui::{App, accesskit::Role};
        struct Page(Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.workspace_tree(ui);
            }
        }
        let mut app = Conversation::default();
        app.workspace.tab = "history".into();
        app.product.connected = true;
        app.history(false);
        let mut d = crate::test_driver::Driver::with_size(Page(app), 500., 500.);
        assert!(
            d.nodes()
                .iter()
                .any(|(_, node)| node.role() == Role::ProgressIndicator)
        );
        let request = d.app.0.product.next;
        d.app
            .0
            .reject_reply(request, "fixture".into(), "History failed".into());
        d.frame();
        assert_eq!(d.app.0.workspace.log.error, "History failed");
        assert!(
            !d.nodes()
                .iter()
                .any(|(_, node)| node.role() == Role::ProgressIndicator)
        );
    }
    #[test]
    fn file_preview_uses_the_serialized_core_content() {
        let mut app = Conversation::default();
        app.read_file("readme.md".into());
        let mut file = WorkspaceFileResult {
            path: "readme.md".into(),
            resolved_path: "C:/readme.md".into(),
            size_bytes: 8,
            content: FilePreviewContent::Text {
                text: "# Title\n中文".into(),
                language: Some("markdown".into()),
                truncated: false,
            },
            review: None,
        };
        app.receive_reply(app.product.next, json!(&file));
        assert_eq!(app.workspace.lines, ["# Title", "中文"]);
        assert!(!app.workspace.markdown.is_empty());
        file.content = FilePreviewContent::Image {
            mime_type: "image/png".into(),
            base64: "data".into(),
        };
        app.read_file("readme.md".into());
        app.receive_reply(app.product.next, json!(file));
        assert!(app.workspace.image.is_some());
        assert!(app.workspace.lines.is_empty());
    }
    #[test]
    fn context_expansion_moves_other_gaps_and_consumes_the_trailing_gap() {
        use arco_proto::rpc::{GitReviewGap, GitReviewResult, GitReviewRow, GitReviewRowKind};
        let row = |line| GitReviewRow {
            kind: GitReviewRowKind::Context,
            text: format!("line {line}"),
            old_line: Some(line),
            new_line: Some(line),
        };
        let mut review = GitReviewResult {
            path: "file".into(),
            old_path: None,
            snapshot: "same".into(),
            rows: vec![row(3)],
            gaps: vec![
                GitReviewGap {
                    before_row: 0,
                    old_line: 1,
                    new_line: 1,
                    count: Some(2),
                },
                GitReviewGap {
                    before_row: 1,
                    old_line: 4,
                    new_line: 4,
                    count: None,
                },
            ],
            binary: false,
            truncated: false,
            notes: Vec::new(),
        };
        expand_context(&mut review, 1, 1, 2, vec![row(1), row(2)]).unwrap();
        assert_eq!(review.gaps.len(), 1);
        assert_eq!(review.gaps[0].before_row, 3);
        expand_context(&mut review, 4, 4, 100, vec![row(4)]).unwrap();
        assert!(review.gaps.is_empty());
        assert_eq!(review.rows.len(), 4);
        assert!(expand_context(&mut review, 4, 4, 100, vec![row(4)]).is_err());
    }
    #[test]
    fn default_workspace_uses_visible_chat_width() {
        assert_eq!(super::markdown_split(1100., 640., None), 480.);
        assert_eq!(super::markdown_split(900., 368., None), 320.);
        assert_eq!(super::markdown_split(900., 520., Some(408.)), 408.);
        assert_eq!(super::chat_width(1600., 736., None), 368.);
        assert_eq!(super::chat_width(700., 736., None), 350.);
        assert_eq!(super::chat_width(900., 736., Some(420.)), 420.);
    }
    #[cfg(windows)]
    #[test]
    fn code_preview_sits_on_the_theme_background_and_selected_lines_use_info_in_light_and_dark() {
        struct Page(Conversation, bool);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                assets::set_current(&self.0.product.prefs, self.1);
                let theme = assets::theme(&self.0.product.prefs, self.1);
                ui.with_theme(theme, |ui| {
                    ui.column()
                        .fill()
                        .gap(0)
                        .bg(theme.background)
                        .children(|ui| self.0.source_ui(ui));
                });
            }
        }
        let near = |pixel: u32, color: cpui::Color| {
            let channels = [(pixel >> 16) & 255, (pixel >> 8) & 255, pixel & 255];
            channels
                .iter()
                .zip([color.r, color.g, color.b])
                .all(|(&have, want)| (have as f32 - want * 255.).abs() <= 3.)
        };
        for dark in [false, true] {
            let mut app = Conversation::default();
            app.product.prefs["themeId"] = json!("default");
            app.read_file("file.rs".into());
            app.receive_reply(
                app.product.next,
                file(
                    "file.rs",
                    FilePreviewContent::Text {
                        text: "fn a() {}\nlet b = c;\n".into(),
                        language: Some("rust".into()),
                        truncated: false,
                    },
                ),
            );
            app.workspace.selection = Some(("source".into(), 2, 2));
            let mut d = crate::test_driver::Driver::with_size(Page(app, dark), 400., 200.);
            d.frame();
            let theme = assets::theme(&d.app.0.product.prefs, dark);
            let info = assets::color(&assets::current_palette()["info"]);
            let image = d.r.snapshot();
            let pixel = |line: &str| {
                let bounds = d
                    .nodes()
                    .into_iter()
                    .find(|(_, n)| {
                        n.role() == cpui::accesskit::Role::Label && n.value() == Some(line)
                    })
                    .unwrap()
                    .1
                    .bounds()
                    .unwrap();
                let y = ((bounds.y0 + bounds.y1) / 2.) as usize;
                image.pixels[y * image.width as usize + 300]
            };
            assert!(
                near(pixel("1"), theme.background),
                "dark={dark}: code rows must not paint their own dark surface"
            );
            let selected = theme.background.mix(info, 0.15);
            assert!(
                near(pixel("2"), selected) && !near(pixel("2"), theme.accent),
                "dark={dark}: a selected source line uses Web's bg-info/15"
            );
        }
    }
    #[cfg(windows)]
    #[test]
    fn code_views_keep_a_visible_draggable_scrollbar_at_the_viewport_edge() {
        struct Page(Conversation, bool, &'static str);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                assets::set_current(&self.0.product.prefs, self.1);
                let mut theme = assets::theme(&self.0.product.prefs, self.1);
                theme.motion = 0.;
                ui.with_theme(theme, |ui| {
                    ui.column()
                        .fill()
                        .gap(0)
                        .bg(theme.background)
                        .children(|ui| match self.2 {
                            "diff" => self.0.diff_ui(ui),
                            _ => self.0.source_ui(ui),
                        });
                });
            }
        }
        const W: f32 = 700.;
        const H: f32 = 600.;
        // The middle of Web's 10 px `.file-preview-scrollbar` at the right edge.
        let x = W as usize - 7;
        let near = |pixel: u32, color: cpui::Color| {
            let channels = [(pixel >> 16) & 255, (pixel >> 8) & 255, pixel & 255];
            channels
                .iter()
                .zip([color.r, color.g, color.b])
                .all(|(&have, want)| (have as f32 - want * 255.).abs() <= 3.)
        };
        // Line 140 is far wider than the view, so that without wrapping the content scrolls
        // across; it stays out of view until scrolled to.
        let line = |n: usize| {
            if n == 140 {
                "x".repeat(400)
            } else {
                format!("line {n}")
            }
        };
        let mut report = Vec::new();
        let mut failed = false;
        for view in ["source", "diff", "markdown"] {
            for wrap in [true, false] {
                if view == "markdown" && !wrap {
                    continue;
                }
                for dark in [false, true] {
                    let mut app = Conversation::default();
                    app.product.prefs["themeId"] = json!("default");
                    if !wrap {
                        app.product.prefs["codeWrap"] = json!(false);
                    }
                    if view == "diff" {
                        let rows = (1..=150)
                            .map(|n| json!({"kind":"context","oldLine":n,"newLine":n,"text":line(n)}))
                            .collect::<Vec<_>>();
                        app.workspace.review = json!({ "rows": rows });
                    } else {
                        let (path, language) = match view {
                            "markdown" => ("notes.md", Some("markdown".to_owned())),
                            _ => ("notes.txt", None),
                        };
                        let separator = if view == "markdown" { "\n\n" } else { "\n" };
                        let text = (1..=150).map(line).collect::<Vec<_>>().join(separator);
                        app.read_file(path.into());
                        app.receive_reply(
                            app.product.next,
                            file(
                                path,
                                FilePreviewContent::Text {
                                    text,
                                    language,
                                    truncated: false,
                                },
                            ),
                        );
                    }
                    let mut d = crate::test_driver::Driver::with_size(Page(app, dark, view), W, H);
                    d.frame();
                    let background = assets::theme(&d.app.0.product.prefs, dark).background;
                    let palette = assets::current_palette();
                    let thumb = assets::color(&palette["scrollbarThumb"]);
                    let expected = background.mix(cpui::Color { a: 1., ..thumb }, thumb.a);
                    // The first run of painted pixels down the bar's column, and its middle pixel.
                    let find = |d: &crate::test_driver::Driver<Page>| {
                        let image = d.r.snapshot();
                        let at = |y: usize| image.pixels[y * image.width as usize + x];
                        let start =
                            (0..image.height as usize).find(|&y| !near(at(y), background))?;
                        let end = (start..image.height as usize)
                            .find(|&y| near(at(y), background))
                            .unwrap_or(image.height as usize);
                        Some((start, end, at((start + end) / 2)))
                    };
                    let shown = |d: &crate::test_driver::Driver<Page>, text: &str| {
                        d.nodes().iter().any(|(_, node)| {
                            node.label() == Some(text) || node.value() == Some(text)
                        })
                    };
                    let away = find(&d);
                    if let Some(directory) = std::env::var_os("ARCO_SNAPSHOT_DIR") {
                        let image = d.r.snapshot();
                        let mode = if wrap { "wrap" } else { "nowrap" };
                        let theme = if dark { "dark" } else { "light" };
                        let name = format!("scrollbar-{view}-{mode}-{theme}.png");
                        let path = std::path::Path::new(&directory).join(name);
                        let mut encoder = png::Encoder::new(
                            std::fs::File::create(path).unwrap(),
                            image.width,
                            image.height,
                        );
                        encoder.set_color(png::ColorType::Rgba);
                        let pixels = image
                            .pixels
                            .iter()
                            .flat_map(|v| {
                                [(v >> 16) as u8, (v >> 8) as u8, *v as u8, (v >> 24) as u8]
                            })
                            .collect::<Vec<_>>();
                        let mut writer = encoder.write_header().unwrap();
                        writer.write_image_data(&pixels).unwrap();
                    }
                    d.ctx.input.pointer = Some((W / 2., H / 2.));
                    d.frame();
                    d.frame();
                    let over = find(&d);
                    let before = shown(&d, "line 1");
                    let mut dragged = false;
                    if let Some((start, end, _)) = away.or(over) {
                        let middle = (start + end) as f32 / 2.;
                        d.ctx.input.pointer = Some((x as f32, middle));
                        d.frame();
                        (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
                        d.frame();
                        d.ctx.input.pressed = false;
                        for step in 1..=3 {
                            d.ctx.input.pointer = Some((x as f32, middle + 50. * step as f32));
                            d.frame();
                        }
                        (d.ctx.input.released, d.ctx.input.down) = (true, false);
                        d.frame();
                        d.ctx.input.released = false;
                        d.frame();
                        dragged = before && !shown(&d, "line 1");
                    }
                    let colored = away.is_some_and(|(_, _, pixel)| near(pixel, expected));
                    let ok = away.is_some_and(|(start, end, _)| start < 10 && end - start >= 24)
                        && colored
                        && dragged;
                    failed |= !ok;
                    report.push(format!(
                        "{view} wrap={wrap} dark={dark}: pointer away {away:?}, pointer over \
                         {over:?}, thumb color {colored}, drag scrolls {dragged}"
                    ));
                }
            }
        }
        println!("{}", report.join("\n"));
        assert!(
            !failed,
            "Each code view needs Web's always-visible thumb at its right edge, in the theme's \
             scrollbar color, that drags the content:\n{}",
            report.join("\n")
        );
    }
}
