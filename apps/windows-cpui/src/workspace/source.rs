use super::{
    Conversation, Detail, Ui, assets, bottom_notice, decimal_digits, markdown_target, review,
};
#[path = "source/markdown.rs"]
mod markdown;
struct SourceLayout {
    generation: u64,
    number_width: f32,
    lane: f32,
    blame: bool,
    can_trace: bool,
    pitch: f32,
    info: cpui::Color,
    text_width: cpui::Sizing,
}

impl Conversation {
    pub(super) fn source_ui(&mut self, ui: &mut Ui<'_>) {
        if self.workspace.file["content"]["kind"] == "unsupported" {
            self.unsupported_file(ui);
            return;
        }
        let truncated = self.workspace.file["content"]["truncated"] == true;
        if !self.workspace.source && self.workspace.file["content"]["language"] == "markdown" {
            self.markdown_preview(ui);
            if truncated {
                bottom_notice(ui, assets::t("preview.truncated"), 16.);
            }
            return;
        }
        if !self.workspace.blame.error.is_empty() {
            self.blame_notice(ui);
        }
        let generation = self.workspace.detail_revision;
        let lines = std::mem::take(&mut self.workspace.lines);
        let mut highlighted = std::mem::take(&mut self.workspace.code.source);
        let visible = self.source_list(ui, generation, &lines, &mut highlighted);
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

    fn unsupported_file(&self, ui: &mut Ui<'_>) {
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
    }

    fn source_list(
        &mut self,
        ui: &mut Ui<'_>,
        generation: u64,
        lines: &[String],
        highlighted: &mut crate::code_view::SourceRuns,
    ) -> Option<(usize, usize)> {
        let can_trace = self.workspace.repo_file_path().is_some();
        let wrap = lines.len() <= 200 && self.product.prefs["codeWrap"] != false;
        let family = self.product.prefs["fontMono"].as_str().unwrap_or("");
        if !wrap {
            self.workspace.code.measure_source(ui, family, lines);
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
            let text_width = Self::source_text_width(ui, wrap, gutter);
            let list = crate::code_view::preview_scrollbar(ui.list(lines.len()).fill());
            let list = if wrap {
                list.estimated_row_height_px(pitch)
            } else {
                list.row_height_px(pitch)
                    .content_width(self.workspace.code.width + gutter + 16.)
            };
            let layout = SourceLayout {
                generation,
                number_width,
                lane,
                blame,
                can_trace,
                pitch,
                info,
                text_width,
            };
            let response = list.show(|ui, i| {
                visible =
                    Some(visible.map_or((i, i + 1), |(first, end)| (first.min(i), end.max(i + 1))));
                self.source_row(ui, i, lines, highlighted, &layout);
            });
            if let Some((side, line)) = &self.workspace.note_jump
                && side == "source"
            {
                ui.set_top_row(&response, (*line as usize).saturating_sub(1), 0.);
                self.workspace.note_jump = None;
            }
        });
        visible
    }
    fn source_text_width(ui: &mut Ui<'_>, wrap: bool, gutter: f32) -> cpui::Sizing {
        // Reserve the gutter once for all visible rows. A single path or
        // minified line can otherwise override the virtual row's width.
        if wrap {
            cpui::Sizing::Fixed((ui.available_width() - gutter).max(1.))
        } else {
            cpui::Sizing::FILL
        }
    }
    fn source_row(
        &mut self,
        ui: &mut Ui<'_>,
        i: usize,
        lines: &[String],
        highlighted: &mut crate::code_view::SourceRuns,
        layout: &SourceLayout,
    ) {
        let SourceLayout {
            generation,
            number_width,
            lane,
            blame,
            can_trace,
            pitch,
            info,
            text_width,
        } = *layout;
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
                    Self::source_marker(ui, info);
                }
                if blame {
                    self.blame_lane(ui, i, lane);
                }
                let line = number;
                let gutter = self.source_number(ui, line, number_width);
                if can_trace {
                    self.source_line_menu(ui, &gutter, line, generation, lines);
                }
                let text = Self::source_text(ui, lines, i, highlighted, generation, text_width);
                if can_trace {
                    self.source_line_menu(ui, &text, line, generation, lines);
                }
            });
        if can_trace {
            self.source_line_menu(ui, &row, i as u32 + 1, generation, lines);
        }
    }
    fn source_marker(ui: &mut Ui<'_>, info: cpui::Color) {
        ui.column()
            .absolute()
            .left(0)
            .top(0)
            .bottom(0)
            .w(2)
            .bg(info)
            .children(|_| {});
    }
    fn source_number(&mut self, ui: &mut Ui<'_>, line: u32, number_width: f32) -> cpui::Response {
        if self.workspace.file["review"]["lastLine"]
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
        }
    }
    fn source_text(
        ui: &mut Ui<'_>,
        lines: &[String],
        i: usize,
        highlighted: &mut crate::code_view::SourceRuns,
        generation: u64,
        text_width: cpui::Sizing,
    ) -> cpui::Response {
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
        })
    }
}
