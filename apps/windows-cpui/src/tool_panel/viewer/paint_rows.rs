use super::*;

pub(super) struct RowPaint<'a> {
    pub(super) code: &'a mut CodeView,
    pub(super) width: f32,
    horizontal: f32,
    visible_width: f32,
    scale: f32,
    size: f32,
    pitch: f32,
    resolved_size: f32,
    language: &'a str,
    epoch: u64,
    wrap: bool,
    #[cfg(test)]
    painted_bytes: &'a mut usize,
}
impl<'a> RowPaint<'a> {
    pub(super) fn new(
        ui: &mut Ui<'_>,
        code: &'a mut CodeView,
        path: &'a str,
        epoch: u64,
        wrap: bool,
        layout: &mut Layout,
        #[cfg(test)] painted_bytes: &'a mut usize,
    ) -> Self {
        let size = assets::chat_style().0 * 0.9;
        let pitch = size * 1.625;
        let scale = ui.theme().text_scale;
        let resolved_size = ui.theme().text_size(size);
        let horizontal = layout
            .area
            .as_ref()
            .map_or(0., |area| ui.scroll_offset(area));
        let visible_width = ui.available_width();
        let metrics = (resolved_size.to_bits(), ui.font_system().revision());
        let geometry = (
            resolved_size.to_bits(),
            visible_width.to_bits(),
            wrap,
            metrics.1,
        );
        if layout.geometry != Some(geometry) {
            layout.geometry = Some(geometry);
            layout.viewport = 0.;
        }
        let width = if wrap {
            visible_width
        } else {
            visible_width.max(code.width + 40. * scale)
        };
        let language = path.rsplit('.').next().unwrap_or("");
        Self {
            code,
            width,
            horizontal,
            visible_width,
            scale,
            size,
            pitch,
            resolved_size,
            language,
            epoch,
            wrap,
            #[cfg(test)]
            painted_bytes,
        }
    }
    pub(super) fn finish(
        &self,
        ui: &mut Ui<'_>,
        layout: &mut Layout,
        area: cpui::Response,
        before: f32,
    ) {
        let horizontal = self.horizontal;
        let after = ui.scroll_offset(&area);
        if after != horizontal {
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        layout.area = Some(area);
        layout.horizontal = after;
        if self.code.width > before {
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
    }
    pub(super) fn viewport(&self, layout: &Layout, count: usize) -> (f32, f32) {
        let limit = 384. * self.scale;
        let height = if layout.viewport > 0. {
            layout.viewport
        } else {
            (count as f32 * self.line_height()).min(limit)
        };
        (height, limit)
    }
    pub(super) fn line_height(&self) -> f32 {
        self.pitch * self.scale
    }
    fn measure(&mut self, ui: &mut Ui<'_>, row: &mut Row, text: &str) {
        let resolved_size = self.resolved_size;
        if !self.wrap && row.measured != self.epoch {
            if text.len() > WRAP_BYTES && independent_pieces(text) {
                let mut x = 0.;
                row.pieces = chunks(text, 512)
                    .into_iter()
                    .map(|range| {
                        let width = ui.font_system().measure(
                            cpui::Font::new(cpui::FontKind::Mono, resolved_size),
                            &text[range.clone()],
                        );
                        let piece = Piece {
                            text: range,
                            x,
                            width,
                        };
                        x += width;
                        piece
                    })
                    .collect();
                self.code.width = self.code.width.max(x.ceil());
            } else {
                self.code.measure_at(ui, "", [text], resolved_size);
            }
            row.measured = self.epoch;
        }
    }
    pub(super) fn paint_row(
        &mut self,
        ui: &mut Ui<'_>,
        row: &mut Row,
        text: &str,
        i: usize,
        selection: impl std::hash::Hash + Copy,
    ) {
        self.measure(ui, row, text);
        let Self {
            size,
            pitch,
            width,
            scale,
            language,
            ..
        } = *self;
        let fill = match row.kind {
            Change::Add => crate::work_header::token("diffAddition"),
            Change::Delete => crate::work_header::token("diffDeletion"),
            Change::Hunk => crate::work_header::token("info").alpha(0.06),
            _ => cpui::Color::hex(0).alpha(0.),
        };
        ui.row()
            .w_fill()
            .min_h(pitch * scale)
            .gap(0)
            .bg(fill)
            .items_start()
            .children(|ui| {
                let (marker, color) = match row.kind {
                    Change::Add => ("+", crate::work_header::token("diffAdditionForeground")),
                    Change::Delete => ("−", crate::work_header::token("diffDeletionForeground")),
                    _ => ("", ui.theme().muted_foreground.alpha(0.5)),
                };
                ui.text(if row.continuation { "" } else { marker })
                    .mono()
                    .text_size(size)
                    .line_height(pitch)
                    .w(24. * scale)
                    .text_align(cpui::Align::Center)
                    .text_color(color);
                let room = (width - 24. * scale).max(1.);
                ui.column().w(room).pr(16).children(|ui| {
                    if !self.wrap && !row.pieces.is_empty() {
                        self.paint_pieces(ui, row, text, i, selection);
                    } else {
                        ui.selection_block(selection, [i as u64, 0, 0], |ui| {
                            paint(ui, self.code, text, language, row.kind, size, pitch);
                        });
                        #[cfg(test)]
                        {
                            *self.painted_bytes += text.len();
                        }
                    }
                });
            });
    }
    fn paint_pieces(
        &mut self,
        ui: &mut Ui<'_>,
        row: &Row,
        text: &str,
        i: usize,
        selection: impl std::hash::Hash + Copy,
    ) {
        let Self {
            horizontal,
            scale,
            visible_width,
            size,
            language,
            pitch,
            ..
        } = *self;
        let first = row
            .pieces
            .partition_point(|p| p.x + p.width + 24. * scale < horizontal);
        let end = row
            .pieces
            .partition_point(|p| p.x < horizontal + visible_width);
        let pieces = &row.pieces[first.min(end)..end];
        ui.row().w_fill().gap(0).children(|ui| {
            ui.column()
                .w(pieces.first().map_or(0., |p| p.x))
                .children(|_| {});
            for piece in pieces {
                ui.key(piece.text.start, |ui| {
                    ui.column().w(piece.width).children(|ui| {
                        ui.selection_block(
                            selection,
                            [i as u64, piece.text.start as u64, 0],
                            |ui| {
                                paint(
                                    ui,
                                    self.code,
                                    &text[piece.text.clone()],
                                    language,
                                    row.kind,
                                    size,
                                    pitch,
                                );
                            },
                        );
                    });
                });
                #[cfg(test)]
                {
                    *self.painted_bytes += piece.text.len();
                }
            }
        });
    }
}
