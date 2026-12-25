use super::{
    Color, Conversation, Pending, Ui, assets, bottom_notice, decimal_digits, expand_strip, json,
};
use crate::application::WorkspaceRequest;
use arco_proto::rpc::{GitReviewRow, GitReviewRowKind};
use serde_json::Value;
struct DiffLayout<'a> {
    pitch: f32,
    number_width: f32,
    text_width: cpui::Sizing,
    language: &'a str,
    selection_generation: (u64, usize),
    rows: &'a [GitReviewRow],
}

impl Conversation {
    pub(super) fn mono_digit_width(&mut self, ui: &Ui<'_>, size: f32) -> f32 {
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
    pub(super) fn blame_lane(&mut self, ui: &mut Ui<'_>, i: usize, width: f32) {
        let Some(range) = self.workspace.blame.line(i) else {
            ui.row().w(width).children(|_| {});
            return;
        };
        let commit = range.commit.as_deref();
        let first = i == 0
            || self
                .workspace
                .blame
                .line(i - 1)
                .is_none_or(|previous| previous.commit.as_deref() != commit);
        let palette = assets::current_palette();
        let theme = ui.theme();
        let pitch = theme.control_height_sm;
        let mut opened = None;
        ui.row().w(width).self_stretch().children(|ui| {
            match commit {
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
                        opened = Some(id.to_owned());
                    }
                }
                None => {
                    Self::uncommitted(ui, first, pitch);
                }
            }
            self.blame_bar(ui, commit, first && i > 0);
        });
        if let Some(id) = opened {
            self.open_commit(id);
        }
    }

    fn blame_bar(&self, ui: &mut Ui<'_>, commit: Option<&str>, separator: bool) {
        let palette = assets::current_palette();
        let theme = ui.theme();
        let authored = commit.and_then(|id| self.workspace.blame.author_time(id));
        let bar = match (&commit, authored) {
            (None, _) => assets::color(&palette["warning"]).alpha(0.7),
            (Some(_), None) => theme.muted_foreground.alpha(0.3),
            (Some(_), Some(seconds)) => {
                let now = crate::wall_time::now_ms() / 1000;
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
        if separator {
            ui.row()
                .absolute()
                .top(0)
                .left(0)
                .right(0)
                .h(1)
                .bg(theme.border.alpha(0.6))
                .children(|_| {});
        }
    }

    fn uncommitted(ui: &mut Ui<'_>, first: bool, pitch: f32) {
        let palette = assets::current_palette();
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
    // Web BlameNotice: a `border-b px-3 py-1 text-xs` strip, destructive when blame failed and
    // a warning once the file changed under it.
    pub(super) fn blame_notice(&mut self, ui: &mut Ui<'_>) {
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
    pub(super) fn read_failed_ui(&mut self, ui: &mut Ui<'_>) {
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
    pub(super) fn select_review(&mut self, ui: &Ui<'_>, side: &str, line: u32) {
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
    pub(super) fn diff_ui(&mut self, ui: &mut Ui<'_>) {
        let review = std::mem::take(&mut self.workspace.review);
        Self::binary_notice(ui, &review);
        let owned = std::mem::take(&mut self.workspace.patch.rows);
        let rows = owned.as_slice();
        Self::empty_diff(ui, &review, rows);
        let (code_theme, wrap, number_width, content_width) = self.diff_geometry(ui, rows);
        let pitch = code_theme.control_height_sm;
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
            let text_width = self.diff_width(ui, wrap, number_width);
            let list = crate::code_view::preview_scrollbar(
                ui.list(rows.len() + 1)
                    .estimated_row_height_px(pitch)
                    .fill(),
            );
            let list = match content_width {
                Some(width) => list.content_width(width),
                None => list,
            };
            let layout = DiffLayout {
                pitch,
                text_width,
                number_width,
                language: &language,
                selection_generation,
                rows,
            };
            let list = list.show(|ui, i| {
                self.expand_context(ui, i, &review);
                if let Some(row) = rows.get(i) {
                    self.diff_row(ui, i, row, &layout);
                }
            });
            if let Some((side, line)) = &self.workspace.note_jump
                && let Some(index) = rows.iter().position(|row| {
                    (if side == "old" {
                        row.old_line
                    } else {
                        row.new_line
                    }) == Some(*line)
                })
            {
                ui.set_top_row(&list, index, 0.);
                self.workspace.note_jump = None;
            }
        });
        self.finish_diff(ui, &review, rows, selection_generation);
        self.workspace.patch.rows = owned;
        self.workspace.review = review;
    }

    fn empty_diff(ui: &mut Ui<'_>, review: &Value, rows: &[GitReviewRow]) {
        if rows.is_empty() && review["binary"] != true && review["truncated"] != true {
            ui.text(assets::t("changes.noText"))
                .text_sm()
                .muted()
                .w_fill();
        }
    }

    fn binary_notice(ui: &mut Ui<'_>, review: &Value) {
        if review["binary"] == true {
            // Web: `px-3 py-2 text-xs text-muted-foreground`.
            ui.row().w_fill().px(12).py(8).children(|ui| {
                ui.text(assets::t("changes.binary"))
                    .text_sm()
                    .muted()
                    .w_fill();
            });
        }
    }

    fn diff_geometry(
        &mut self,
        ui: &mut Ui<'_>,
        rows: &[GitReviewRow],
    ) -> (cpui::Theme, bool, f32, Option<f32>) {
        let [old, new] = self.workspace.patch.largest;
        let last = old.max(new);
        // Diff rows are virtualized. Keep the user's wrap setting for long patches too.
        let wrap = self.product.prefs["codeWrap"] != false;
        if !wrap {
            self.workspace.code.measure_diff(
                ui,
                self.product.prefs["fontMono"].as_str().unwrap_or(""),
                rows,
            );
        }
        let code_theme = crate::code_view::theme(ui);

        // Web GitReview: `max(3, digits)ch` of the code font plus `px-2` on each side.
        let digit = self.mono_digit_width(ui, code_theme.font_size_sm);
        let number_width = decimal_digits(last as usize).max(3) as f32 * digit + 16.;
        let content_width = (!wrap).then_some(self.workspace.code.width + 2. * number_width + 32.);
        (code_theme, wrap, number_width, content_width)
    }

    fn diff_width(&self, ui: &mut Ui<'_>, wrap: bool, number_width: f32) -> cpui::Sizing {
        if wrap {
            // The first measurement can still be the window width. Never let
            // a long row push the file tree beyond the enclosing split.
            let width = self
                .workspace
                .preview_width
                .unwrap_or_else(|| ui.available_width());
            // Reserve the 10 px preview scrollbar and a small text inset.
            cpui::Sizing::Fixed((width - 2. * number_width - 16. - 2. - 14.).max(1.))
        } else {
            cpui::Sizing::FILL
        }
    }

    fn finish_diff(
        &mut self,
        ui: &mut Ui<'_>,
        review: &Value,
        rows: &[GitReviewRow],
        selection_generation: (u64, usize),
    ) {
        if review["truncated"] == true {
            bottom_notice(ui, assets::t("changes.truncated"), 12.);
        }
        self.note_drag_end(ui);
        if let Some(range) = ui.take_selection_copy(("diff", selection_generation)) {
            ui.copy_text(crate::code_view::copy(
                rows.iter().map(|row| row.text.as_str()),
                range,
            ));
        }
    }

    fn expand_context(&mut self, ui: &mut Ui<'_>, i: usize, review: &Value) {
        if let Some(gap) = self.workspace.gaps.get(&i)
            && expand_strip(
                ui,
                self.workspace.context_pending || self.workspace.context_rows >= 4000,
            )
        {
            let gap = gap.clone();
            let count = gap["count"]
                .as_u64()
                .unwrap_or(100)
                .min(100)
                .min(4000 - self.workspace.context_rows as u64) as u32;
            self.workspace.context_pending = true;
            self.rpc("workspace.gitReviewContext",json!({"cwd":self.workspace.cwd,"path":self.workspace.path,"oldPath":self.workspace.old_path,"snapshot":review["snapshot"],"oldLine":gap["oldLine"],"newLine":gap["newLine"],"count":count}),Pending::Workspace(WorkspaceRequest::Context{generation:self.workspace.detail_revision,snapshot:review["snapshot"].as_str().unwrap_or("").into(),old_line:gap["oldLine"].as_u64().unwrap_or(0) as u32,new_line:gap["newLine"].as_u64().unwrap_or(0) as u32,count}));
        }
    }
    fn diff_row(&mut self, ui: &mut Ui<'_>, i: usize, row: &GitReviewRow, layout: &DiffLayout<'_>) {
        let DiffLayout {
            pitch,
            number_width,
            language,
            text_width,
            selection_generation,
            ..
        } = *layout;
        let p = assets::current_palette();
        let text = row.text.as_str();
        // Web: hunk and meta rows are muted text; changed rows get the diff fill and a +/− marker.
        let (fill, marker, marker_color) = match row.kind {
            GitReviewRowKind::Added => (
                assets::color(&p["diffAddition"]),
                "+",
                assets::color(&p["diffAdditionForeground"]),
            ),
            GitReviewRowKind::Removed => (
                assets::color(&p["diffDeletion"]),
                "−",
                assets::color(&p["diffDeletionForeground"]),
            ),
            GitReviewRowKind::Hunk | GitReviewRowKind::Meta => {
                Self::diff_heading(ui, i, text, pitch, selection_generation);
                return;
            }
            _ => (Color::hex(0).alpha(0.), " ", Color::hex(0).alpha(0.)),
        };
        // Web: `border-s-2` in the marker colour at 60%, transparent on context rows.
        let (text, line) = ui
            .row()
            .w_fill()
            .min_h(pitch)
            .bg(fill)
            .items_stretch()
            .children_with_response(|ui| {
                ui.column()
                    .w(2)
                    .bg(marker_color.alpha(0.6))
                    .children(|_| {});
                let texts = ui.row().w_fill().min_h(pitch).items_start();
                texts.children(|ui| {
                    for (number, side) in [(row.old_line, "old"), (row.new_line, "new")] {
                        if let Some(line) = number {
                            self.review_gutter(ui, side, line, number_width);
                        } else {
                            ui.text("").w(number_width);
                        }
                    }
                    ui.text(marker)
                        .mono()
                        .text_sm()
                        .line_height(20.)
                        .text_color(marker_color)
                        .w(16);
                    ui.selection_block(("diff", selection_generation), [i as u64, 0, 0], |ui| {
                        let runs = self.workspace.code.line(text, language);
                        crate::code_view::paint(ui, runs, text_width)
                    })
                })
            });
        let number = row.new_line.map(|line| ("new", line));
        if let Some((side, number)) = number.or(row.old_line.map(|line| ("old", line))) {
            for target in [&text, &line] {
                ui.context_menu(target).children(|ui| {
                    self.comment_action(ui, side, number, number);
                    let group = ("diff", selection_generation);
                    let selected = ui.document_selection(group).map(|(range, _)| range);
                    let copy = assets::t("common.copy");
                    if assets::context_action(ui, "copy", copy, selected.is_some(), false)
                        && let Some(range) = selected
                    {
                        let rows = layout.rows.iter().map(|row| row.text.as_str());
                        ui.copy_text(crate::code_view::copy(rows, range));
                    }
                });
            }
        }
    }
    fn diff_heading(
        ui: &mut Ui<'_>,
        i: usize,
        text: &str,
        pitch: f32,
        selection_generation: (u64, usize),
    ) {
        // Web: `border-b border-border/60 px-2`.
        let separator = ui.theme().border.alpha(0.6);
        ui.column()
            .w(cpui::Sizing::Percent(1.))
            .min_h(pitch)
            .px(8)
            .items_start()
            .children(|ui| {
                ui.selection_block(("diff", selection_generation), [i as u64, 0, 0], |ui| {
                    ui.text(text)
                        .mono()
                        .text_sm()
                        .line_height(20.)
                        .muted()
                        .w_fill()
                        .selectable();
                });
                ui.row()
                    .absolute()
                    .left(0)
                    .right(0)
                    .bottom(0)
                    .h(1)
                    .bg(separator)
                    .children(|_| {});
            });
    }
}
