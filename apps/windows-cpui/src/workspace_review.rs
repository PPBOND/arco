use super::*;
use arco_proto::rpc::{ReviewNote, ReviewSide};

pub(super) const MAX_DRAFTS: usize = 8;

pub(super) struct NoteDraft {
    thread: String,
    cwd: String,
    path: String,
    detail: Detail,
    origin: Option<String>,
    snapshot: String,
    text: String,
    selection: Option<(String, u32, u32)>,
    context: Option<(u32, u32)>,
    attempt: Option<(Value, String)>,
    request: Option<u64>,
}

impl NoteDraft {
    fn same_view(&self, workspace: &Workspace) -> bool {
        self.thread == workspace.preview_thread
            && self.cwd == workspace.cwd
            && self.path == workspace.path
            && (self.detail == workspace.detail
                || matches!(self.detail, Detail::File { .. })
                    && matches!(workspace.detail, Detail::File { .. }))
    }
}

impl Workspace {
    // Reopening a Git diff folds expanded rows. Keep both line numbers with the draft.
    pub(super) fn context_lines(&self) -> Option<(u32, u32)> {
        let (side, start, end) = self.selection.as_ref()?;
        let first = *start.min(end);
        let matches = |&(old, new): &(u32, u32)| match side.as_str() {
            "old" => first == old,
            "new" => first == new,
            _ => false,
        };
        let saved = self.note_context.filter(matches);
        if saved.is_some()
            || self.stale_note.is_some()
            || !matches!(self.detail, Detail::WorktreeReview | Detail::CommitDiff(_))
        {
            return saved;
        }
        self.patch
            .rows
            .iter()
            .filter(|row| row.kind == arco_proto::rpc::GitReviewRowKind::Context)
            .filter_map(|row| row.old_line.zip(row.new_line))
            .find(matches)
    }

    // A source link can move without changing the text, as can the old side of a rename.
    fn note_identity(&self) -> (Option<&str>, &str) {
        let (origin, review) = if matches!(self.detail, Detail::File { .. }) {
            (self.file["resolvedPath"].as_str(), &self.file["review"])
        } else {
            (self.old_path.as_deref(), &self.review)
        };
        (origin, review["snapshot"].as_str().unwrap_or_default())
    }

    fn owned_note_identity(&self) -> (Option<String>, String) {
        let (origin, snapshot) = self.note_identity();
        (origin.map(str::to_owned), snapshot.into())
    }

    pub(super) fn block_note(&mut self) {
        if self.selection.is_some() || !self.note.is_empty() {
            if self.stale_note.is_none() {
                self.note_context = self.context_lines();
                self.stale_note = Some(self.owned_note_identity());
            }
            self.note_blocked = true;
            self.after_save = None;
            self.note_drag = None;
        }
    }

    pub(super) fn park_note(&mut self) {
        if !self.note.is_empty()
            && (self.turn.is_some()
                || matches!(
                    self.detail,
                    Detail::File { .. } | Detail::WorktreeReview | Detail::CommitDiff(_)
                ))
        {
            self.keep_draft();
        }
        self.drafts_open = false;
        self.note.clear();
        self.note_context = None;
        self.selection = None;
        self.note_drag = None;
        self.note_anchor = None;
        self.note_blocked = false;
        self.stale_note = None;
        self.after_save = None;
        self.note_attempt = None;
        self.note_request = None;
    }

    pub(super) fn take_notes(&mut self) -> Vec<NoteDraft> {
        self.park_note();
        std::mem::take(&mut self.parked_notes)
    }

    fn keep_draft(&mut self) {
        let context = self.context_lines();
        let (origin, snapshot) = self
            .stale_note
            .take()
            .unwrap_or_else(|| self.owned_note_identity());
        // Selecting a range reserves a slot in defer_review_click.
        debug_assert!(self.parked_notes.len() < MAX_DRAFTS);
        self.parked_notes.push(NoteDraft {
            thread: self.preview_thread.clone(),
            cwd: self.cwd.clone(),
            path: self.path.clone(),
            detail: self.detail.clone(),
            origin,
            snapshot,
            text: std::mem::take(&mut self.note),
            context,
            selection: self.selection.take(),
            attempt: self.note_attempt.take(),
            request: self.note_request.take(),
        });
    }

    fn parked_note(&self) -> Option<usize> {
        if self.parked_notes.is_empty() {
            return None;
        }
        let (origin, snapshot) = self.note_identity();
        if snapshot.is_empty() {
            return None;
        }
        self.parked_notes.iter().position(|draft| {
            draft.same_view(self) && origin == draft.origin.as_deref() && snapshot == draft.snapshot
        })
    }

    pub(super) fn restore_note(&mut self) {
        if self.note.is_empty()
            && self.selection.is_none()
            && let Some(index) = self.parked_note()
        {
            let draft = self.parked_notes.swap_remove(index);
            self.note = draft.text;
            self.note_context = draft.context;
            self.selection = draft.selection;
            self.note_attempt = draft.attempt;
            self.note_request = draft.request;
        }
    }

    pub(super) fn finish_parked_note(
        &mut self,
        id: u64,
        text: &str,
        selection: &(String, u32, u32),
    ) -> bool {
        if let Some(index) = self.parked_notes.iter().position(|draft| {
            draft.request == Some(id)
                && draft.text == text
                && draft.selection.as_ref() == Some(selection)
        }) {
            let saved = self.parked_notes.swap_remove(index);
            return saved.same_view(self)
                && match self.detail {
                    Detail::File { .. } => self.file.is_null() || self.file_unsettled(),
                    _ => self.review.is_null(),
                };
        }
        false
    }
}

fn source_comment_range(
    line: u32,
    last: u64,
    selection: Option<cpui::SelectionRange>,
) -> Option<(u32, u32)> {
    // A click inside a selection addresses the entire range, including a possible partial line.
    let (start, end) = selection
        .map(|range| {
            let [a, b] = [range.start, range.end].map(|at| at.order[0].saturating_add(1));
            (a.min(b), a.max(b))
        })
        .filter(|(a, b)| (*a..=*b).contains(&u64::from(line)))
        .unwrap_or((line.into(), line.into()));
    (end <= last).then_some((start as u32, end as u32))
}

pub(super) fn markdown_selection_range(
    ranges: &[(u32, u32)],
    last_line: u32,
    selection: cpui::SelectionRange,
) -> Option<(u32, u32)> {
    if selection.start == selection.end {
        return None;
    }
    let first = selection.start.order[1].min(selection.end.order[1]) as usize;
    let last = selection.start.order[1].max(selection.end.order[1]) as usize;
    let start = ranges.get(first)?.0;
    let end = ranges.get(last)?.1;
    (start > 0 && start <= end && end <= last_line).then_some((start, end))
}

/// Web's `size="xs"` button for `.small()`: 24 px high, 12 px text, 7 px sides, and the ghost
/// variant hovers with `bg-accent`.
pub(super) fn xs_theme(ui: &Ui<'_>) -> cpui::Theme {
    let mut theme = ui.theme();
    theme.control_height_sm = 24.;
    theme.font_size_sm = 12.;
    theme.radius = theme.radius_sm;
    theme.spacing = 5.6;
    theme.muted = assets::color(&assets::current_palette()["accent"]);
    theme
}

impl Conversation {
    /// In the menu of a line or a block: a comment on these lines.
    pub(super) fn comment_action(&mut self, ui: &mut Ui<'_>, side: &str, start: u32, end: u32) {
        let label = assets::t("review.add");
        if assets::context_action(ui, "message-square-text", label, true, false)
            && !self.defer_review_click(ui, side, start, end)
        {
            self.workspace.selection = Some((side.to_owned(), start, end));
        }
    }

    pub(super) fn source_line_menu(
        &mut self,
        ui: &mut Ui<'_>,
        target: &cpui::Response,
        line: u32,
        generation: (u64, usize),
        lines: &[String],
    ) {
        ui.context_menu(target).children(|ui| {
            let selection = ui
                .document_selection(("source", generation))
                .map(|(range, _)| range);
            if let Some(last) = self.workspace.file["review"]["lastLine"].as_u64()
                && let Some((start, end)) = source_comment_range(line, last, selection)
            {
                self.comment_action(ui, "source", start, end);
            }
            if self.workspace.repo_file_path().is_some()
                && assets::context_action(
                    ui,
                    "history",
                    assets::t("git.traceLine").replace("{line}", &line.to_string()),
                    true,
                    false,
                )
            {
                self.trace_source_line(line);
            }
            if assets::context_action(
                ui,
                "copy",
                assets::t("common.copy"),
                selection.is_some(),
                false,
            ) && let Some(range) = selection
            {
                ui.copy_text(crate::code_view::copy(
                    lines.iter().map(String::as_str),
                    range,
                ));
            }
        });
    }
    pub(super) fn trace_source_line(&mut self, line: u32) {
        if line == 0
            || !matches!(self.workspace.detail, Detail::File { .. })
            || self.workspace.file["content"]["kind"] != "text"
        {
            return;
        }
        let Some(path) = self.workspace.repo_file_path() else {
            return;
        };
        self.workspace.trace_line = Some(line);
        self.workspace.error.clear();
        self.workspace_fetch(
            "workspace.gitBlame",
            json!(arco_proto::rpc::GitBlameParams {
                cwd: self.workspace.cwd.clone(),
                path,
                start_line: line,
                end_line: line,
                prefetch: None,
            }),
            "workspace:trace",
        );
    }
    pub(super) fn trace_line_reply(&mut self, value: Value) {
        let Some(line) = self.workspace.trace_line.take() else {
            return;
        };
        if !matches!(self.workspace.detail, Detail::File { .. }) {
            return;
        }
        let result = match serde_json::from_value::<arco_proto::rpc::GitBlameResult>(value) {
            Ok(result) => result,
            Err(error) => {
                self.workspace.error = error.to_string();
                return;
            }
        };
        if self.workspace.repo_file_path().as_deref() != Some(result.path.as_str()) {
            self.workspace.error = "The blame response does not match the displayed file.".into();
            return;
        }
        let snapshot = self.workspace.file["review"]["snapshot"].as_str();
        if snapshot.is_none() || snapshot != result.file_snapshot.as_deref() {
            self.workspace.error = assets::t("git.lineChanged").into();
            return;
        }
        let Some(range) = result
            .ranges
            .iter()
            .find(|range| line >= range.start_line && line - range.start_line < range.line_count)
        else {
            self.workspace.error = "The blame response does not contain this line.".into();
            return;
        };
        let Some(commit) = range.commit.as_ref().filter(|id| !id.is_empty()) else {
            self.workspace.error = assets::t("git.lineUncommitted").into();
            return;
        };
        let Some(source_line) = range
            .source_line
            .checked_add(line - range.start_line)
            .filter(|line| *line > 0)
        else {
            self.workspace.error = "The blame response has an invalid source line.".into();
            return;
        };
        let path = range.source_path.as_ref().unwrap_or(&result.path).clone();
        self.workspace.origin = self.workspace.file_target();
        self.read_diff(path, None, Some(commit.clone()));
        self.workspace.note_jump = Some(("new".into(), source_line));
    }
    pub(super) fn review_stage_target(&self) -> (String, String, Option<String>) {
        let base = if matches!(self.workspace.detail, Detail::File { .. }) {
            self.workspace.file["resolvedPath"]
                .as_str()
                .unwrap_or(&self.workspace.path)
        } else {
            self.workspace.status["root"]
                .as_str()
                .unwrap_or(&self.workspace.cwd)
        };
        (
            self.selected.clone(),
            base.into(),
            self.workspace.detail.commit_id().map(str::to_owned),
        )
    }
    pub(crate) fn stage_review(&mut self, target: (String, String, Option<String>), value: &Value) {
        if let Ok(note) = <ReviewNote as serde::Deserialize>::deserialize(value) {
            self.stage_file_note(target, note);
        }
    }
    fn stage_file_note(
        &mut self,
        (thread, base, commit): (String, String, Option<String>),
        note: ReviewNote,
    ) {
        if thread.is_empty() {
            return;
        }
        let agent_path = if note.side == ReviewSide::Source {
            base
        } else {
            crate::review::path(&base, &note.path)
        };
        self.stage_comment(
            thread,
            crate::review::Draft::File {
                note,
                agent_path,
                commit,
                turn: None,
            },
        );
    }

    pub(crate) fn stage_comment(&mut self, thread: String, draft: crate::review::Draft) {
        let drafts = self
            .product
            .composer
            .reviews
            .entry(thread.clone())
            .or_default();
        if !drafts.iter().any(|existing| existing.id() == draft.id()) {
            drafts.push(draft);
            self.mark_draft(&thread);
        }
    }
    pub(super) fn review_gutter(
        &mut self,
        ui: &mut Ui<'_>,
        side: &str,
        line: u32,
        width: f32,
    ) -> cpui::Response {
        let marked = self.workspace.note_marks.contains(side, line);
        let selected = self
            .workspace
            .selection
            .as_ref()
            .is_some_and(|(s, a, b)| s == side && (*a).min(*b) <= line && line <= (*a).max(*b));
        let response = Self::gutter_cell(ui, line, width, marked, selected);
        ui.tooltip(&response, assets::t("review.lineHint"));
        let last = self
            .workspace
            .selection
            .as_ref()
            .map(|(s, a, b)| (s.as_str(), (*a).max(*b)));
        if last == Some((side, line)) {
            self.workspace.note_anchor = Some(response);
        }
        if (response.clicked() || response.pressed() && ui.input().pressed)
            && self.defer_review_click(ui, side, line, line)
        {
            return response;
        }
        if response.pressed() && ui.input().pressed {
            self.select_review(ui, side, line);
            self.workspace.note_drag = Some(side.into());
        } else if response.hovered()
            && (ui.input().down || ui.input().released)
            && self.workspace.note_drag.as_deref() == Some(side)
            && let Some((_, _, end)) = &mut self.workspace.selection
        {
            *end = line;
        } else if response.clicked() && self.workspace.note_drag.is_none() {
            self.select_review(ui, side, line);
        }
        response
    }

    pub(super) fn defer_review_click(
        &mut self,
        ui: &mut Ui<'_>,
        side: &str,
        start: u32,
        end: u32,
    ) -> bool {
        if self.workspace.file_unconfirmed && self.workspace.parked_note().is_some() {
            ui.toast(assets::t("item.pending")).key("review-wait");
            return true;
        }
        if self.workspace.note_blocked && self.workspace.selection.is_none() {
            self.workspace.park_note();
        }
        if self.workspace.parked_notes.len() >= MAX_DRAFTS {
            self.workspace.drafts_open = true;
            let label = if assets::current_language().starts_with("zh") {
                "批注草稿已满，请先复制需要的文字，再移除一条草稿。"
            } else {
                "Drafts are full. Copy any text you need, then remove a draft."
            };
            ui.toast(label).warning();
            return true;
        }
        if self.workspace.note_blocked {
            ui.toast(assets::t("review.staleDraft")).warning();
            return true;
        }
        if !self.note_pending() {
            return false;
        }
        if self
            .workspace
            .selection
            .as_ref()
            .is_some_and(|(s, a, b)| s == side && *a == start && *b == end)
        {
            return true;
        }
        self.workspace.after_save = Some((side.to_owned(), start, end));
        let label = if assets::language(&self.product.prefs) == "zh" {
            "正在保存上一条批注，保存成功后将打开新批注。"
        } else {
            assets::t("item.pending")
        };
        ui.toast(label).key("review-wait");
        true
    }

    fn gutter_cell(
        ui: &mut Ui<'_>,
        line: u32,
        width: f32,
        marked: bool,
        selected: bool,
    ) -> cpui::Response {
        // Web's gutter: right-aligned mono numbers in a `px-2 rounded-sm` cell, muted with a
        // neutral hover, `bg-info/20` for lines with notes and `bg-info/30` for the selected
        // range; never the primary colour. `width` is the whole cell, padding included.
        ui.row().w(width).children(|ui| {
            ui.action_row(line, None, |ui, response| {
                let theme = ui.theme();
                let color = |name: &str| assets::color(&assets::current_palette()[name]);
                let (fill, color) = if response.hovered() {
                    (color("accent"), theme.foreground)
                } else if selected {
                    (color("info").alpha(0.3), theme.foreground)
                } else if marked {
                    (color("info").alpha(0.2), color("infoForeground"))
                } else {
                    (
                        cpui::Color::hex(0).alpha(0.),
                        theme.muted_foreground.alpha(0.75),
                    )
                };
                ui.row()
                    .w_fill()
                    .h(theme.control_height_sm)
                    .px(8)
                    .items_center()
                    .justify_end()
                    .rounded(4)
                    .bg(fill)
                    .children(|ui| {
                        ui.text(line)
                            .mono()
                            .text_sm()
                            .tabular_nums(true)
                            .font_weight(if marked {
                                cpui::FontWeight::SEMIBOLD
                            } else {
                                cpui::FontWeight::NORMAL
                            })
                            .text_color(color);
                    });
            })
        })
    }
    pub(super) fn note_drag_end(&mut self, ui: &Ui<'_>) {
        if !ui.input().down {
            self.workspace.note_drag = None;
        }
    }
    fn note_review(&self) -> Option<&Value> {
        if self.workspace.turn.is_some() {
            return Some(&self.workspace.review);
        }
        match self.workspace.detail {
            Detail::WorktreeReview | Detail::CommitDiff(_) => Some(&self.workspace.review),
            Detail::File { .. } => Some(&self.workspace.file["review"]),
            _ => None,
        }
    }
}

#[cfg(test)]
mod markdown_selection_tests {
    use super::*;

    #[test]
    fn source_comments_require_every_selected_line_to_be_complete() {
        let point = |row| cpui::SelectionPoint {
            order: [row, 0, 0],
            byte: 1,
        };
        let selection = Some(cpui::SelectionRange {
            start: point(2),
            end: point(1),
        });
        assert_eq!(source_comment_range(2, 2, selection), None);
        assert_eq!(source_comment_range(2, 3, selection), Some((2, 3)));
        assert_eq!(source_comment_range(1, 2, selection), Some((1, 1)));
    }

    #[test]
    fn rendered_text_selection_uses_source_blocks_and_rejects_incomplete_lines() {
        let point = |part, byte| cpui::SelectionPoint {
            order: [0, part, 0],
            byte,
        };
        let selection = cpui::SelectionRange {
            start: point(1, 2),
            end: point(3, 4),
        };
        let ranges = [(1, 1), (3, 4), (3, 4), (6, 8)];
        assert_eq!(
            markdown_selection_range(&ranges, 8, selection),
            Some((3, 8))
        );
        assert_eq!(markdown_selection_range(&ranges, 7, selection), None);
        assert_eq!(
            markdown_selection_range(
                &ranges,
                8,
                cpui::SelectionRange {
                    start: selection.end,
                    end: selection.start
                }
            ),
            Some((3, 8))
        );
    }
    #[test]
    fn jumping_to_a_source_note_leaves_the_file_history_for_the_source() {
        let mut app = Conversation::default();
        app.workspace.preview_history = Some("a.rs".into());
        app.jump_to_note(ReviewNote {
            id: "note".into(),
            snapshot: "file".into(),
            side: ReviewSide::Source,
            path: "a.rs".into(),
            start_line: 12,
            end_line: 12,
            text: "check".into(),
        });
        assert_eq!(app.workspace.preview_history, None);
        assert!(app.workspace.source);
        assert_eq!(app.workspace.note_jump, Some(("source".into(), 12)));
    }
}

#[path = "workspace_review/notes.rs"]
mod notes;
