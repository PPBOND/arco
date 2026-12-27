use super::*;
#[path = "viewer/paint_rows.rs"]
mod paint_rows;
use paint_rows::RowPaint;

impl Diff {
    pub(crate) fn new(content: &ToolContent) -> Self {
        let ToolContent::Diff {
            path,
            old_text,
            unified,
            ..
        } = content
        else {
            unreachable!()
        };
        let mut result = Self {
            path: path.clone(),
            new_file: old_text.is_none() && unified.as_deref().is_none_or(str::is_empty),
            counts: (0, 0),
            text: String::new(),
            rows: Vec::new(),
            wrapped: None,
            wrap_prepared: false,
            code: CodeView::default(),
            metrics: None,
            epoch: 0,
            layouts: std::array::from_fn(|_| Layout::default()),
            #[cfg(test)]
            painted_bytes: 0,
            #[cfg(test)]
            panel_rect: cpui::Rect::new(0., 0., 0., 0.),
        };
        crate::tool_diff::visit(content, |kind, text| {
            if !result.rows.is_empty() {
                result.text.push('\n');
            }
            let start = result.text.len();
            result.text.push_str(text);
            result.rows.push(Row {
                kind,
                text: start..result.text.len(),
                continuation: false,
                measured: 0,
                pieces: Vec::new(),
            });
            match kind {
                Change::Add => result.counts.0 += 1,
                Change::Delete => result.counts.1 += 1,
                _ => {}
            }
        });
        result
    }

    pub(crate) fn prepare_wrap(&mut self) {
        if self.wrap_prepared {
            return;
        }
        self.wrap_prepared = true;
        if !self.rows.iter().any(|r| r.text.len() > WRAP_BYTES) {
            return;
        }
        let mut rows = Vec::with_capacity(self.rows.len() + self.text.len() / WRAP_BYTES);
        for row in &self.rows {
            let text = &self.text[row.text.clone()];
            if text.len() <= WRAP_BYTES || !independent_pieces(text) {
                rows.push(row.clone());
                continue;
            }
            for part in chunks(text, WRAP_BYTES) {
                let start = row.text.start + part.start;
                let end = row.text.start + part.end;
                rows.push(Row {
                    text: start..end,
                    continuation: start != row.text.start,
                    kind: row.kind,
                    measured: 0,
                    pieces: Vec::new(),
                });
            }
        }
        self.wrapped = Some(rows);
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut Ui<'_>,
        group: impl std::hash::Hash,
        options: crate::tool_log::Options<'_>,
    ) -> bool {
        let mut open = false;
        let scale = ui.theme().text_scale;
        let theme = ui.theme();
        let (_, panel) = ui
            .column()
            .w_fill()
            .gap(0)
            .rounded(crate::CARD)
            .border(1, theme.border)
            .bg(crate::code_surface())
            .clip_children()
            .children_with_response(|ui| {
                ui.row()
                    .w_fill()
                    .px(12)
                    .py(6)
                    .gap(8)
                    .items_center()
                    .children(|ui| {
                        if let Some(icon) = assets::file_icon(ui, &self.path, 14., 0.) {
                            ui.image(&icon).size(14, 14);
                        }
                        ui.text(relative_path(&self.path, options.cwd))
                            .mono()
                            .text_size(12.)
                            .w_fill()
                            .truncate()
                            .tooltip(&self.path);
                        open = self.path_action(ui, options, theme, scale);
                        self.change_summary(ui);
                    });
                ui.column().w_fill().h(1).bg(theme.border).children(|_| {});
                ui.column()
                    .w_fill()
                    .py(4)
                    .children(|ui| self.body(ui, &group, options));
            });
        #[cfg(test)]
        {
            self.panel_rect = panel.rect();
        }
        #[cfg(not(test))]
        let _ = panel;
        open
    }

    fn path_action(
        &self,
        ui: &mut Ui<'_>,
        options: crate::tool_log::Options<'_>,
        theme: cpui::Theme,
        scale: f32,
    ) -> bool {
        let can_open = !options.cwd.is_empty();
        let label = assets::t(if can_open {
            "open.editor"
        } else {
            "open.copyPath"
        });
        let icon = assets::icon_color_at(
            ui,
            if can_open {
                "square-arrow-out-up-right"
            } else {
                "copy"
            },
            false,
            theme.muted_foreground,
            12. * scale,
        );
        let mut button_theme = theme;
        button_theme.control_height_sm = 20. * scale;
        let clicked = ui.with_theme(button_theme, |ui| {
            let response = ui
                .button(label)
                .icon(&icon)
                .icon_only()
                .icon_size(12. * scale)
                .ghost()
                .small()
                .w(20. * scale)
                .tooltip(label)
                .disabled(can_open && !options.connected)
                .response();
            response.clicked()
        });
        if clicked {
            if can_open {
                return true;
            } else {
                ui.copy_text(&self.path);
            }
        }
        false
    }

    fn change_summary(&self, ui: &mut Ui<'_>) {
        if self.new_file {
            ui.text(assets::t("item.newFile")).text_size(12.).muted();
        }
        ui.rich_text::<()>(|rich| {
            rich.text(format!("+{}", self.counts.0))
                .text_color(crate::work_header::token("diffAdditionForeground"));
            rich.text(" ");
            rich.text(format!("−{}", self.counts.1))
                .text_color(crate::work_header::token("diffDeletionForeground"));
        })
        .font(cpui::FontKind::Mono)
        .text_size(12.)
        .tabular_nums(true);
    }

    pub(super) fn body(
        &mut self,
        ui: &mut Ui<'_>,
        group: impl std::hash::Hash,
        options: crate::tool_log::Options<'_>,
    ) {
        if options.wrap {
            self.prepare_wrap();
        }
        self.refresh_metrics(ui);
        let rows = if options.wrap {
            self.wrapped.as_mut().unwrap_or(&mut self.rows)
        } else {
            &mut self.rows
        };
        let layout = &mut self.layouts[options.surface as usize];
        let mut painter = RowPaint::new(
            ui,
            &mut self.code,
            &self.path,
            self.epoch,
            options.wrap,
            layout,
            #[cfg(test)]
            &mut self.painted_bytes,
        );
        let (height, limit) = painter.viewport(layout, rows.len());

        let width = painter.width;
        let pitch = painter.line_height();
        let selection = (&group, "tool-diff", options.wrap);
        let before = painter.code.width;
        let (_, area) = ui
            .scroll()
            .flex_row()
            .w_fill()
            .h(height)
            .children_with_response(|ui| {
                let list = ui.list(rows.len()).w(width).h_fill();
                let list = if options.wrap {
                    list.estimated_row_height_px(pitch)
                } else {
                    list.row_height_px(pitch)
                };
                let list = list.row_key(|i| i).show(|ui, i| {
                    let row = &mut rows[i];
                    let text = &self.text[row.text.clone()];
                    painter.paint_row(ui, row, text, i, selection);
                });
                let measured = ui.list_content_height(&list).min(limit);
                if measured > 0. && (layout.viewport - measured).abs() > 0.5 {
                    layout.viewport = measured;
                    ui.request_repaint_after(std::time::Duration::ZERO);
                }
            });
        painter.finish(ui, layout, area, before);
        if let Some(range) = ui.take_selection_copy(selection) {
            ui.copy_text(copy(&self.text, rows, range));
        }
    }

    fn refresh_metrics(&mut self, ui: &mut Ui<'_>) {
        let size = assets::chat_style().0 * 0.9;
        let resolved_size = ui.theme().text_size(size);
        #[cfg(test)]
        {
            self.painted_bytes = 0;
        }
        let metrics = (resolved_size.to_bits(), ui.font_system().revision());
        if self.metrics != Some(metrics) {
            self.metrics = Some(metrics);
            self.epoch += 1;
            self.code
                .measure_at(ui, "", std::iter::empty::<&str>(), resolved_size);
        }
    }
}
