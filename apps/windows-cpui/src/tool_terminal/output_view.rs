use super::*;

impl Terminal {
    pub(super) fn output_rows(
        &mut self,
        ui: &mut Ui<'_>,
        output: &str,
        running: bool,
        surface: crate::tool_log::Surface,
        group: &impl std::hash::Hash,
    ) {
        let theme = ui.theme();
        let layout = &mut self.layouts[surface as usize];
        let scale = ui.theme().text_scale;
        let pitch = LINE_HEIGHT * scale;
        let ink = theme.foreground.mix(theme.background, 0.24);
        let geometry = (
            ui.theme().text_size(FONT_SIZE).to_bits(),
            ui.available_width().to_bits(),
            ui.font_system().revision(),
        );
        if layout.geometry != Some(geometry) {
            layout.geometry = Some(geometry);
            layout.viewport = 0.;
        }
        let count = self.lines.rows.len().max(usize::from(running));
        let selection = (group, "terminal", self.lines.epoch);
        let mut cursor_position = None;
        let limit = 288. * scale;
        let height = if layout.viewport > 0. {
            layout.viewport
        } else {
            (count as f32 * pitch).min(limit)
        };
        let list = ui.list(count).h(height).estimated_row_height_px(pitch);
        let list = if running { list.stick_to_end() } else { list };
        let list = list.row_key(|i| i).show(|ui, i| {
            let text = self
                .lines
                .rows
                .get(i)
                .map(|r| &output[r.clone()])
                .unwrap_or("")
                .trim_end_matches('\r');
            let cursor = running && i + 1 == count;
            if cursor {
                cursor_position = Some((count as u64, text.len()));
            }
            Self::output_line(ui, text, cursor, ink, self.cursor, (selection, i));
        });
        // Selection offsets include the cursor glyph. Pin them before new output takes its place.
        if let Some((row, end)) = layout.cursor
            && layout.cursor != cursor_position
            && let Some((mut range, _)) = ui.document_selection(selection)
        {
            for point in [&mut range.start, &mut range.end] {
                if point.order[0] == row {
                    point.byte = point.byte.min(end);
                }
            }
            ui.set_document_selection(selection, range);
        }
        layout.cursor = cursor_position;
        let measured = ui.list_content_height(&list).min(limit);
        if measured > 0. && (layout.viewport - measured).abs() > 0.5 {
            layout.viewport = measured;
            ui.request_repaint_after(Duration::ZERO);
        }
    }
    fn output_line(
        ui: &mut Ui<'_>,
        text: &str,
        cursor: bool,
        ink: cpui::Color,
        started: Instant,
        (group, i): (impl std::hash::Hash, usize),
    ) {
        let theme = ui.theme();
        ui.selection_block(group, [i as u64 + 1, 0, 0], |ui| {
            ui.rich_text::<()>(|rich| {
                rich.text(if text.is_empty() && !cursor {
                    " "
                } else {
                    text
                })
                .text_color(ink);
                if cursor {
                    let phase = started.elapsed().as_secs_f32() * std::f32::consts::PI;
                    rich.text("▌")
                        .text_color(theme.muted_foreground.alpha(0.45 + 0.15 * phase.cos()));
                }
            })
            .font(cpui::FontKind::Mono)
            .text_size(FONT_SIZE)
            .line_height(LINE_HEIGHT)
            .w(cpui::Sizing::Percent(1.))
            .selectable();
        });
        if cursor {
            ui.request_repaint_after(Duration::from_millis(80));
        }
    }
}
