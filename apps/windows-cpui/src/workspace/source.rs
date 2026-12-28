use super::{
    Conversation, Detail, Ui, assets, bottom_notice, decimal_digits, markdown_target, review,
};
#[path = "source/markdown.rs"]
mod markdown;
struct SourceLayout {
    generation: (u64, usize),
    number_width: f32,
    review_through: u64,
    lane: f32,
    blame: bool,
    pitch: f32,
    info: cpui::Color,
    text_width: cpui::Sizing,
}

impl Conversation {
    pub(super) fn source_ui(&mut self, ui: &mut Ui<'_>) {
        self.poll_preview(ui);
        let content = &self.workspace.file["content"];
        if content["kind"] == "unsupported" {
            self.unsupported_file(ui);
            return;
        }
        let truncated = content["truncated"] == true;
        if self
            .workspace
            .note_jump
            .as_ref()
            .is_some_and(|(side, _)| side == "source")
        {
            self.workspace.source = true;
        }
        if !self.workspace.source && content["language"] == "markdown" {
            self.markdown_preview(ui);
            if truncated {
                bottom_notice(ui, assets::t("preview.truncated"), 16.);
            }
            return;
        }
        if !self.workspace.blame.error.is_empty() {
            self.blame_notice(ui);
        }
        self.workspace.prepare_source();
        let generation = self.workspace.selection_generation();
        let lines = std::mem::take(&mut self.workspace.lines);
        let mut highlighted = std::mem::take(&mut self.workspace.code.source);
        highlighted.begin_frame(ui.elapsed(), || ui.waker());
        let visible = self.source_list(ui, generation, &lines, &mut highlighted);
        if let Some(wait) = highlighted.end_frame() {
            ui.request_repaint_after(wait);
        }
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
        if generation == self.workspace.selection_generation() {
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
        generation: (u64, usize),
        lines: &[String],
        highlighted: &mut crate::code_view::SourceRuns,
    ) -> Option<(usize, usize)> {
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
            let list = crate::code_view::preview_list(ui, lines.len());
            let list = if wrap {
                list.estimated_row_height_px(pitch)
            } else {
                list.row_height_px(pitch)
                    .content_width(self.workspace.code.width + gutter + 16.)
            };
            let layout = SourceLayout {
                generation,
                number_width,
                review_through: self.workspace.file["review"]["lastLine"]
                    .as_u64()
                    .unwrap_or(0),
                lane,
                blame,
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
                // A remembered copy can end before the line that a link names.
                && (!self.workspace.file_unconfirmed || *line as usize <= lines.len())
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
            review_through,
            lane,
            blame,
            pitch,
            info,
            text_width,
        } = *layout;
        let number = i as u32 + 1;
        // A plain line number needs no hit box. Move its padding into the adjacent gaps.
        let review = u64::from(number) <= review_through;
        let pad = if review { 0. } else { 8. };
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
            .pl(2. + if blame { 0. } else { pad })
            .gap(8. + pad)
            .items_start()
            .bg(info.alpha(if target { 0.15 } else { 0. }))
            .children_with_response(|ui| {
                if target {
                    Self::source_marker(ui, info);
                }
                if blame {
                    self.blame_lane(ui, i, lane);
                }
                let gutter = if review {
                    self.review_gutter(ui, "source", number, number_width)
                } else {
                    let muted = ui.theme().muted_foreground.alpha(0.6);
                    ui.text(number)
                        .mono()
                        .text_sm()
                        .line_height(20.)
                        .text_color(muted)
                        .text_align(cpui::Align::End)
                        .w(number_width - 16.)
                        .response()
                };
                self.source_line_menu(ui, &gutter, number, generation, lines);
                let text = Self::source_text(ui, lines, i, highlighted, generation, text_width);
                self.source_line_menu(ui, &text, number, generation, lines);
            });
        self.source_line_menu(ui, &row, number, generation, lines);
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
    fn source_text(
        ui: &mut Ui<'_>,
        lines: &[String],
        i: usize,
        highlighted: &mut crate::code_view::SourceRuns,
        generation: (u64, usize),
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
