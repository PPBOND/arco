use super::*;
use arco_proto::rpc::{ReviewNote, ReviewSide};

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
    pub(super) fn source_line_menu(
        &mut self,
        ui: &mut Ui<'_>,
        target: &cpui::Response,
        line: u32,
        generation: u64,
        lines: &[String],
    ) {
        ui.context_menu(target).children(|ui| {
            if assets::context_action(
                ui,
                "history",
                assets::t("git.traceLine").replace("{line}", &line.to_string()),
                true,
                false,
            ) {
                self.trace_source_line(line);
            }
            let selection = ui
                .document_selection(("source", generation))
                .map(|(range, _)| range);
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
    pub(crate) fn stage_review(
        &mut self,
        (thread, base, commit): (String, String, Option<String>),
        value: &Value,
    ) {
        if thread.is_empty() {
            return;
        }
        let Ok(note) = serde_json::from_value::<ReviewNote>(value.clone()) else {
            return;
        };
        let agent_path = if note.side == ReviewSide::Source {
            base
        } else {
            crate::review::path(&base, &note.path)
        };
        let drafts = self.product.reviews.entry(thread.clone()).or_default();
        if !drafts.iter().any(|draft| draft.note.id == note.id) {
            drafts.push(crate::review::Draft {
                note,
                agent_path,
                commit,
            });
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
        // Web's gutter: right-aligned mono numbers in a `px-2 rounded-sm` cell, muted with a
        // neutral hover, `bg-info/20` for lines with notes and `bg-info/30` for the selected
        // range; never the primary colour. `width` is the whole cell, padding included.
        let palette = assets::current_palette();
        let info = assets::color(&palette["info"]);
        let accent = assets::color(&palette["accent"]);
        let note_text = assets::color(&palette["infoForeground"]);
        let response = ui.row().w(width).children(|ui| {
            ui.action_row(line, None, |ui, response| {
                let theme = ui.theme();
                let (fill, color) = if response.hovered() {
                    (accent, theme.foreground)
                } else if selected {
                    (info.alpha(0.3), theme.foreground)
                } else if marked {
                    (info.alpha(0.2), note_text)
                } else {
                    (accent.alpha(0.), theme.muted_foreground.alpha(0.75))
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
        });
        ui.tooltip(&response, assets::t("review.lineHint"));
        let last = self
            .workspace
            .selection
            .as_ref()
            .map(|(s, a, b)| (s.as_str(), (*a).max(*b)));
        if last == Some((side, line)) {
            self.workspace.note_anchor = Some(response);
        }
        if self.workspace.note_blocked || self.note_pending() {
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
    pub(super) fn note_drag_end(&mut self, ui: &Ui<'_>) {
        if !ui.input().down {
            self.workspace.note_drag = None;
        }
    }
    fn note_review(&self) -> Option<&Value> {
        match self.workspace.detail {
            Detail::WorktreeReview | Detail::CommitDiff(_) => Some(&self.workspace.review),
            Detail::File { .. } => Some(&self.workspace.file["review"]),
            _ => None,
        }
    }
    /// Web GitReview's stale-snapshot notice and the saved-comment bar that sit above the code.
    pub(super) fn review_notes_bar(&mut self, ui: &mut Ui<'_>) {
        let Some(review) = self.note_review() else {
            return;
        };
        let snapshot = review["snapshot"].as_str().unwrap_or("").to_owned();
        let notes = review["notes"].as_array().cloned().unwrap_or_default();
        let palette = assets::current_palette();
        let xs = xs_theme(ui);
        if self.workspace.note_blocked {
            // Web: `border-b px-3 py-2 text-xs text-warning-foreground`.
            let warning = assets::color(&palette["warningForeground"]);
            ui.row()
                .w_fill()
                .px(12)
                .py(8)
                .gap(8)
                .items_center()
                .children(|ui| {
                    ui.text(assets::t("review.stale"))
                        .text_sm()
                        .text_color(warning)
                        .w_fill();
                    if ui.with_theme(xs, |ui| {
                        ui.button(assets::t("common.retry")).small().clicked()
                    }) {
                        self.reload_detail();
                    }
                });
            ui.separator();
        }
        if notes.is_empty() {
            return;
        }
        // Web: a `border-b bg-background` bar with an xs ghost count button (`m-1`) and a
        // `px-3 pb-2 space-y-2` list of `rounded-md border px-2 py-1.5` cards.
        let theme = ui.theme();
        let icon = assets::icon_color_at(
            ui,
            "message-square-text",
            false,
            theme.muted_foreground,
            14.,
        );
        let mut jump = None;
        let mut stage = None;
        ui.column()
            .w_fill()
            .gap(0)
            .bg(theme.background)
            .children(|ui| {
                ui.row().p(4).children(|ui| {
                    if ui.with_theme(xs, |ui| {
                        ui.button(
                            assets::t("review.count").replace("{n}", &notes.len().to_string()),
                        )
                        .icon(&icon)
                        .icon_size(14.)
                        .ghost()
                        .small()
                        .expanded(self.workspace.notes_open)
                        .clicked()
                    }) {
                        self.workspace.notes_open = !self.workspace.notes_open;
                    }
                });
                if !self.workspace.notes_open {
                    return;
                }
                ui.scroll().w_fill().max_h(160).children(|ui| {
                    ui.column().w_fill().px(12).pb(8).gap(8).children(|ui| {
                        for value in &notes {
                            let Ok(note) = serde_json::from_value::<ReviewNote>(value.clone())
                            else {
                                continue;
                            };
                            let stale = note.snapshot != snapshot;
                            ui.key(&note.id, |ui| {
                                ui.column()
                                    .w_fill()
                                    .px(8)
                                    .py(6)
                                    .gap(4)
                                    .rounded(6)
                                    .border(1, theme.border)
                                    .children(|ui| {
                                        ui.row().w_fill().gap(4).items_center().children(|ui| {
                                            ui.with_theme(xs, |ui| {
                                                if ui
                                                    .button(crate::review::describe(&note))
                                                    .link()
                                                    .small()
                                                    .disabled(stale || self.workspace.note_blocked)
                                                    .clicked()
                                                {
                                                    jump = Some(note.clone());
                                                }
                                            });
                                            if stale {
                                                ui.text(assets::t("review.stale"))
                                                    .text_sm()
                                                    .muted();
                                            }
                                            ui.spacer();
                                            let mut muted = xs;
                                            muted.foreground = muted.muted_foreground;
                                            ui.with_theme(muted, |ui| {
                                                if ui
                                                    .button(assets::t("review.toComposer"))
                                                    .ghost()
                                                    .small()
                                                    .disabled(self.selected.is_empty())
                                                    .clicked()
                                                {
                                                    stage = Some(value.clone());
                                                }
                                            });
                                        });
                                        ui.text(&note.path)
                                            .text_sm()
                                            .mono()
                                            .muted()
                                            .truncate()
                                            .w_fill()
                                            .tooltip(&note.path);
                                        ui.text(&note.text).text_sm().w_fill().selectable();
                                    });
                            });
                        }
                    });
                });
            });
        ui.separator();
        if let Some(value) = stage {
            self.stage_review(self.review_stage_target(), &value);
        }
        if let Some(note) = jump {
            self.jump_to_note(note);
        }
    }
    /// The comment form for the selected line range, as the original's popover under the
    /// range's last line; docked under the code while that line is out of view or has no gutter,
    /// as in rendered Markdown.
    pub(super) fn review_composer(&mut self, ui: &mut Ui<'_>) {
        let anchor = self.workspace.note_anchor.take();
        if self.note_review().is_none() {
            return;
        }
        if !(self.workspace.selection.as_ref()).is_some_and(|(side, _, _)| side != "context") {
            return;
        }
        // Rendered Markdown and offscreen lines use the docked form. They
        // must dismiss just like the anchored form, without losing a draft.
        if !self.note_pending() && ui.take_key(cpui::Key::Escape) {
            self.dismiss_review_selection(ui);
            return;
        }
        // One key in both places keeps the comment input's focus and caret when scrolling moves
        // the form between the popover and the dock.
        const COMPOSER_KEY: &str = "workspace-review-composer";
        let Some(anchor) = anchor else {
            ui.global_key(COMPOSER_KEY, |ui| self.review_form(ui));
            return;
        };
        let palette = assets::current_palette();
        let surface = assets::color(&palette["popover"]);
        let border = assets::color(&palette["border"]);
        let radius = ui.theme().radius_lg;
        let width = ui.window_size().0.min(336. + 16.) - 16.;
        ui.overlay_for(&anchor, cpui::Place::Below(anchor.rect()))
            .w(width)
            .bg(surface)
            .border(1, border)
            .rounded(radius)
            .shadow_md()
            .children(|ui| ui.global_key(COMPOSER_KEY, |ui| self.review_form(ui)));
    }
    fn dismiss_review_selection(&mut self, ui: &mut Ui<'_>) {
        self.workspace.selection = None;
        ui.clear_document_selection(("workspace-markdown", self.workspace.detail_revision));
    }
    fn review_form(&mut self, ui: &mut Ui<'_>) {
        let Some((side, start, end)) = self
            .workspace
            .selection
            .clone()
            .filter(|(side, _, _)| side != "context")
        else {
            return;
        };
        // Web: `space-y-2 p-3`, a `text-xs font-medium` label after a 14 px muted icon, and xs
        // buttons at the end.
        let icon = assets::icon_color_at(
            ui,
            "message-square-text",
            false,
            ui.theme().muted_foreground,
            14.,
        );
        let xs = xs_theme(ui);
        ui.column().w_fill().p(12).gap(8).children(|ui| {
            let side_label = match side.as_str() {
                "old" => assets::t("review.old"),
                "new" => assets::t("review.new"),
                _ => "",
            };
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                ui.image(&icon).size(14, 14);
                ui.text(format!(
                    "{} · {} {}–{}",
                    assets::t("review.add"),
                    side_label,
                    start.min(end),
                    start.max(end)
                ))
                .text_sm()
                .font_medium()
                .w_fill();
            });
            let pending = self.note_pending();
            let response = ui
                .text_input(&mut self.workspace.note)
                .multiline(2)
                .max_length(4096)
                .w_fill()
                .disabled(pending)
                .placeholder(assets::t("review.add"))
                .response();
            let save = response.submitted();
            let disabled = self.workspace.note.trim().is_empty()
                || self.workspace.note.trim().len() > 4096
                || pending
                || self.workspace.note_blocked;
            ui.with_theme(xs, |ui| {
                ui.row().w_fill().gap(8).justify_end().children(|ui| {
                    if ui
                        .button(assets::t("common.cancel"))
                        .ghost()
                        .small()
                        .disabled(pending)
                        .clicked()
                    {
                        self.dismiss_review_selection(ui);
                    }
                    if ui
                        .button(assets::t("common.save"))
                        .primary()
                        .small()
                        .disabled(disabled)
                        .clicked()
                        || save
                    {
                        self.save_note();
                    }
                });
            });
        });
    }
    fn jump_to_note(&mut self, note: ReviewNote) {
        let side = match note.side {
            ReviewSide::Source => "source",
            ReviewSide::Old => "old",
            ReviewSide::New => "new",
        };
        self.workspace.note_jump = Some((side.into(), note.start_line));
        if side == "source" {
            self.workspace.preview_history = None;
            self.workspace.source = true;
            return;
        }
        let field = if side == "old" { "oldLine" } else { "newLine" };
        let review = &self.workspace.review;
        if review["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|row| row[field].as_u64() == Some(note.start_line as u64))
        {
            return;
        }
        if self.workspace.context_pending || self.workspace.context_rows >= 4000 {
            return;
        }
        let gap = self
            .workspace
            .gaps
            .values()
            .find(|gap| {
                let first = gap[field].as_u64().unwrap_or(u64::MAX);
                note.start_line as u64 >= first
                    && gap["count"]
                        .as_u64()
                        .is_none_or(|count| (note.start_line as u64).saturating_sub(first) < count)
            })
            .cloned();
        let Some(gap) = gap else {
            self.workspace.note_jump = None;
            return;
        };
        let count = gap["count"]
            .as_u64()
            .unwrap_or(100)
            .min(100)
            .min((4000 - self.workspace.context_rows) as u64) as u32;
        let offset = (note.start_line as u64)
            .saturating_sub(gap[field].as_u64().unwrap_or(0))
            .saturating_sub(count as u64 / 2)
            .min(
                gap["count"]
                    .as_u64()
                    .map_or(u64::MAX, |total| total.saturating_sub(count as u64)),
            );
        let old = gap["oldLine"].as_u64().unwrap_or(0) + offset;
        let new = gap["newLine"].as_u64().unwrap_or(0) + offset;
        self.workspace.context_pending = true;
        self.rpc("workspace.gitReviewContext",json!({"cwd":self.workspace.cwd,"path":self.workspace.path,"oldPath":self.workspace.old_path,"snapshot":review["snapshot"],"oldLine":old,"newLine":new,"count":count}),Pending::Context{generation:self.workspace.detail_revision,snapshot:review["snapshot"].as_str().unwrap_or("").into(),old_line:old as u32,new_line:new as u32,count});
    }
}

#[cfg(test)]
mod markdown_selection_tests {
    use super::*;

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
