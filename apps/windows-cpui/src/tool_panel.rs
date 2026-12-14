use crate::{
    assets,
    code_view::{CodeView, independent_pieces},
    tool_diff::Change,
};
use arco_proto::ToolContent;
use cpui::Ui;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone)]
struct Row {
    kind: Change,
    text: Range<usize>,
    continuation: bool,
    measured: u64,
    pieces: Vec<Piece>,
}

#[derive(Clone)]
struct Piece {
    text: Range<usize>,
    x: f32,
    width: f32,
}

#[derive(Default)]
struct Layout {
    viewport: f32,
    geometry: Option<(u32, u32, bool, u64)>,
    area: Option<cpui::Response>,
    horizontal: f32,
}

pub(crate) struct Diff {
    path: String,
    new_file: bool,
    counts: (u64, u64),
    text: String,
    rows: Vec<Row>,
    wrapped: Option<Vec<Row>>,
    wrap_prepared: bool,
    code: CodeView,
    metrics: Option<(u32, u64)>,
    epoch: u64,
    layouts: [Layout; 2],
    #[cfg(test)]
    painted_bytes: usize,
    #[cfg(test)]
    panel_rect: cpui::Rect,
}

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

    pub(super) fn prepare_wrap(&mut self) {
        if self.wrap_prepared {
            return;
        }
        self.wrap_prepared = true;
        if !self.rows.iter().any(|r| r.text.len() > 4096) {
            return;
        }
        let mut rows = Vec::new();
        for row in &self.rows {
            let text = &self.text[row.text.clone()];
            let parts = if independent_pieces(text) {
                chunks(text, 4096)
            } else {
                std::iter::once(0..text.len()).collect()
            };
            for part in parts {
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
        let fill = if theme.is_dark() {
            cpui::Color::hex(0xffffff).alpha(0.02)
        } else {
            theme.muted.alpha(0.6)
        };
        let (_, panel) = ui
            .column()
            .w_fill()
            .gap(0)
            .rounded(8)
            .border(1, theme.border)
            .bg(fill)
            .clip_children()
            .children_with_response(|ui| {
                ui.row()
                    .w_fill()
                    .px(12)
                    .py(6)
                    .gap(8)
                    .items_center()
                    .children(|ui| {
                        ui.text(relative_path(&self.path, options.cwd))
                            .mono()
                            .text_size(12.)
                            .w_fill()
                            .truncate()
                            .tooltip(&self.path);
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
                                open = true;
                            } else {
                                ui.copy_text(&self.path);
                            }
                        }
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

    fn body(
        &mut self,
        ui: &mut Ui<'_>,
        group: impl std::hash::Hash,
        options: crate::tool_log::Options<'_>,
    ) {
        if options.wrap {
            self.prepare_wrap();
        }
        let layout = &mut self.layouts[options.surface as usize];
        let size = assets::chat_style().0 * 0.9;
        let pitch = size * 1.625;
        let scale = ui.theme().text_scale;
        let resolved_size = ui.theme().text_size(size);
        #[cfg(test)]
        {
            self.painted_bytes = 0;
        }
        let horizontal = layout
            .area
            .as_ref()
            .map_or(0., |area| ui.scroll_offset(area));
        let visible_width = ui.available_width();
        let metrics = (resolved_size.to_bits(), ui.font_system().revision());
        if self.metrics != Some(metrics) {
            self.metrics = Some(metrics);
            self.epoch += 1;
            self.code
                .measure_at(ui, "", std::iter::empty::<&str>(), resolved_size);
        }
        let rows = if options.wrap {
            self.wrapped.as_mut().unwrap_or(&mut self.rows)
        } else {
            &mut self.rows
        };
        let geometry = (
            resolved_size.to_bits(),
            ui.available_width().to_bits(),
            options.wrap,
            metrics.1,
        );
        if layout.geometry != Some(geometry) {
            layout.geometry = Some(geometry);
            layout.viewport = 0.;
        }
        let limit = 384. * scale;
        let height = if layout.viewport > 0. {
            layout.viewport
        } else {
            (rows.len() as f32 * pitch * scale).min(limit)
        };
        let width = if options.wrap {
            ui.available_width()
        } else {
            ui.available_width().max(self.code.width + 40. * scale)
        };
        let language = self.path.rsplit('.').next().unwrap_or("");
        let selection = (&group, "tool-diff", options.wrap);
        let before = self.code.width;
        let (_, area) = ui
            .scroll()
            .flex_row()
            .w_fill()
            .h(height)
            .children_with_response(|ui| {
                let list = ui.list(rows.len()).w(width).h_fill();
                let list = if options.wrap {
                    list.estimated_row_height_px(pitch * scale)
                } else {
                    list.row_height_px(pitch * scale)
                };
                let list = list.row_key(|i| i).show(|ui, i| {
                    let row = &mut rows[i];
                    let text = &self.text[row.text.clone()];
                    if !options.wrap && row.measured != self.epoch {
                        if text.len() > 4096 && independent_pieces(text) {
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
                                Change::Add => {
                                    ("+", crate::work_header::token("diffAdditionForeground"))
                                }
                                Change::Delete => {
                                    ("−", crate::work_header::token("diffDeletionForeground"))
                                }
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
                                if !options.wrap && !row.pieces.is_empty() {
                                    let first = row.pieces.partition_point(|p| {
                                        p.x + p.width + 24. * scale < horizontal
                                    });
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
                                                                &mut self.code,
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
                                                self.painted_bytes += piece.text.len();
                                            }
                                        }
                                    });
                                } else {
                                    ui.selection_block(selection, [i as u64, 0, 0], |ui| {
                                        paint(
                                            ui,
                                            &mut self.code,
                                            text,
                                            language,
                                            row.kind,
                                            size,
                                            pitch,
                                        );
                                    });
                                    #[cfg(test)]
                                    {
                                        self.painted_bytes += text.len();
                                    }
                                }
                            });
                        });
                });
                let measured = ui.list_content_height(&list).min(limit);
                if measured > 0. && (layout.viewport - measured).abs() > 0.5 {
                    layout.viewport = measured;
                    ui.request_repaint_after(std::time::Duration::ZERO);
                }
            });
        let after = ui.scroll_offset(&area);
        if after != horizontal {
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        layout.area = Some(area);
        layout.horizontal = after;
        if self.code.width > before {
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        if let Some(range) = ui.take_selection_copy(selection) {
            ui.copy_text(copy(&self.text, rows, range));
        }
    }
}

fn copy(text: &str, rows: &[Row], range: cpui::SelectionRange) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let offset = |point: cpui::SelectionPoint| {
        let row = &rows[(point.order[0] as usize).min(rows.len() - 1)].text;
        let mut at = row.start
            + (point.order[1] as usize)
                .saturating_add(point.byte)
                .min(row.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let a = offset(range.start);
    let b = offset(range.end);
    text[a.min(b)..a.max(b)].to_owned()
}

fn paint(
    ui: &mut Ui<'_>,
    code: &mut CodeView,
    text: &str,
    language: &str,
    kind: Change,
    size: f32,
    pitch: f32,
) {
    if kind == Change::Hunk {
        ui.text(if text.is_empty() { " " } else { text })
            .mono()
            .text_size(size)
            .line_height(pitch)
            .w_fill()
            .selectable()
            .text_color(crate::work_header::token("infoForeground"));
    } else {
        crate::code_view::paint_at(ui, code.line(text, language), size, pitch);
    }
}

// Keep shaping clusters intact. A single unusually long cluster is indivisible.
fn chunks(text: &str, limit: usize) -> Vec<Range<usize>> {
    let mut spans = Vec::new();
    let mut start = 0;
    for (at, cluster) in text.grapheme_indices(true) {
        if at > start && at + cluster.len() - start > limit {
            spans.push(start..at);
            start = at;
        }
    }
    spans.push(start..text.len());
    spans
}

fn relative_path(path: &str, cwd: &str) -> String {
    if cwd.is_empty() {
        return path.into();
    }
    let normalized = path.replace('\\', "/");
    let root = cwd.replace('\\', "/");
    let root = root.trim_end_matches('/');
    let prefix = format!("{root}/");
    let windows = cwd.as_bytes().get(1) == Some(&b':') || cwd.starts_with("\\\\");
    let inside = if windows {
        normalized
            .to_lowercase()
            .starts_with(&prefix.to_lowercase())
    } else {
        normalized.starts_with(&prefix)
    };
    if inside {
        normalized.get(prefix.len()..).unwrap_or(&normalized).into()
    } else {
        normalized
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn block(text: String) -> ToolContent {
        ToolContent::Diff {
            path: "C:/fixture/中文.rs".into(),
            old_text: None,
            new_text: Some(text),
            unified: None,
        }
    }
    #[test]
    fn wrapped_copy_preserves_original_utf8_and_real_newlines() {
        let source = format!("first\n{}\r\nlast", "中".repeat(3000));
        let mut diff = Diff::new(&block(source.clone()));
        diff.prepare_wrap();
        let rows = diff.wrapped.as_ref().unwrap();
        assert_eq!(diff.counts, (3, 0));
        assert!(diff.new_file);
        assert_eq!(diff.rows.len(), 3);
        assert!(rows.iter().all(|r| r.text.len() <= 4096));
        assert!(rows[2].continuation);
        let range = cpui::SelectionRange {
            start: cpui::SelectionPoint {
                order: [0, 0, 0],
                byte: 1,
            },
            end: cpui::SelectionPoint {
                order: [(rows.len() - 1) as u64, 0, 0],
                byte: 3,
            },
        };
        assert_eq!(copy(&diff.text, rows, range), source[1..source.len() - 1]);
        assert_eq!(
            copy(
                &diff.text,
                rows,
                cpui::SelectionRange {
                    start: cpui::SelectionPoint {
                        order: [1, 0, 0],
                        byte: 1
                    },
                    end: cpui::SelectionPoint {
                        order: [1, 0, 0],
                        byte: 7
                    },
                }
            ),
            "中中"
        );
    }
    #[test]
    fn unified_hunks_and_relative_windows_paths_follow_shipping_details() {
        let diff = Diff::new(&ToolContent::Diff {
            path: "a.rs".into(),
            old_text: None,
            new_text: None,
            unified: Some("--- a.rs\n+++ a.rs\n@@ -1 +1 @@\n-old\n+中文\n".into()),
        });
        assert_eq!(diff.counts, (1, 1));
        assert!(!diff.new_file);
        assert_eq!(diff.rows[0].kind, Change::Hunk);
        assert_eq!(diff.text, "@@ -1 +1 @@\nold\n中文\n");
        assert_eq!(
            relative_path("c:\\FIXTURE\\中文.rs", "C:/fixture/"),
            "中文.rs"
        );
        assert_eq!(
            relative_path("C:/fixture-other/a", "C:/fixture"),
            "C:/fixture-other/a"
        );
        assert_eq!(relative_path("/WORK/a", "/work"), "/WORK/a");
        assert_eq!(relative_path("a\\b", ""), "a\\b");
    }
    #[cfg(windows)]
    struct Page {
        diff: Diff,
        wrap: bool,
        scroll_to: Option<f32>,
        opens: usize,
    }
    #[cfg(windows)]
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.column().fill().children(|ui| {
                if self.diff.show(
                    ui,
                    "fixture",
                    crate::tool_log::Options {
                        cwd: "C:/fixture",
                        wrap: self.wrap,
                        connected: true,
                        running: false,
                        surface: crate::tool_log::Surface::Inline,
                    },
                ) {
                    self.opens += 1;
                }
                if let Some(offset) = self.scroll_to.take()
                    && let Some(area) = self.diff.layouts[0].area
                {
                    ui.set_scroll_offset(&area, offset);
                }
            });
        }
    }
    #[cfg(windows)]
    #[test]
    fn large_diff_measures_only_visible_rows_and_idles_without_rescanning() {
        let mut d = crate::test_driver::Driver::with_size(
            Page {
                diff: Diff::new(&block(
                    (0..30000)
                        .map(|i| format!("let value_{i} = {i};\n"))
                        .collect(),
                )),
                wrap: false,
                scroll_to: None,
                opens: 0,
            },
            700.,
            600.,
        );
        for _ in 0..4 {
            d.frame();
        }
        let measured = d.app.diff.rows.iter().filter(|r| r.measured != 0).count();
        assert!(measured > 1 && measured < 200, "{measured}");
        assert!(d.nodes().len() < 500, "{}", d.nodes().len());
        for _ in 0..5 {
            d.frame();
        }
        assert_eq!(
            d.app.diff.rows.iter().filter(|r| r.measured != 0).count(),
            measured
        );
        assert!(d.app.diff.layouts[0].viewport <= 384.);
        assert!(
            d.app.diff.panel_rect.h >= d.app.diff.layouts[0].viewport + 32.,
            "{:?}",
            d.app.diff.panel_rect
        );
        d.ctx.set_system_text_scale(1.5);
        d.frame();
        d.frame();
        assert!(d.app.diff.layouts[0].viewport <= 576.);
        assert_eq!(d.app.diff.epoch, 2);
    }
    #[cfg(windows)]
    #[test]
    fn narrow_wrapping_uses_measured_height_and_unwrapped_keeps_the_whole_line() {
        let source = "中文abc".repeat(100);
        let mut d = crate::test_driver::Driver::with_size(
            Page {
                diff: Diff::new(&block(source.clone())),
                wrap: true,
                scroll_to: None,
                opens: 0,
            },
            280.,
            700.,
        );
        for _ in 0..5 {
            d.frame();
        }
        assert!(
            d.app.diff.layouts[0].viewport > 100. && d.app.diff.layouts[0].viewport <= 384.,
            "{}",
            d.app.diff.layouts[0].viewport
        );
        d.app.wrap = false;
        for _ in 0..5 {
            d.frame();
        }
        assert_eq!(d.app.diff.rows.len(), 1);
        assert!(
            d.app.diff.layouts[0].viewport < 40.,
            "{}",
            d.app.diff.layouts[0].viewport
        );
        assert!(d.app.diff.code.width > 1000.);
        assert_eq!(d.app.diff.text, source);
    }
    #[test]
    fn soft_chunks_preserve_combining_marks_and_zwj_clusters() {
        for cluster in ["e\u{301}", "👩‍💻", "🇨🇳"] {
            let text = format!("{}{cluster}Z", "a".repeat(4095));
            let pieces = chunks(&text, 4096);
            let boundaries: Vec<_> = text
                .grapheme_indices(true)
                .map(|(at, _)| at)
                .chain(std::iter::once(text.len()))
                .collect();
            assert!(
                pieces
                    .iter()
                    .all(|r| boundaries.binary_search(&r.start).is_ok()
                        && boundaries.binary_search(&r.end).is_ok())
            );
            assert_eq!(
                pieces.iter().map(|r| &text[r.clone()]).collect::<String>(),
                text
            );
        }
    }
    #[cfg(windows)]
    #[test]
    fn megabyte_unwrapped_row_paints_only_horizontal_visible_pieces() {
        let source: String = (0..60000)
            .map(|i| format!("value_{i:06} = 中文; "))
            .collect();
        assert!(source.len() > 1024 * 1024);
        let mut d = crate::test_driver::Driver::with_size(
            Page {
                diff: Diff::new(&block(source.clone())),
                wrap: false,
                scroll_to: None,
                opens: 0,
            },
            700.,
            500.,
        );
        for _ in 0..5 {
            d.frame();
        }
        assert!(
            d.app.diff.painted_bytes < 8192,
            "{}",
            d.app.diff.painted_bytes
        );
        assert_eq!(d.app.diff.rows.len(), 1);
        let visible = |nodes: Vec<(cpui::accesskit::NodeId, cpui::accesskit::Node)>| -> String {
            nodes
                .into_iter()
                .filter_map(|(_, n)| {
                    let text = n.label().or_else(|| n.value()).unwrap_or("");
                    n.bounds()
                        .filter(|b| b.x1 > 0. && b.x0 < 700.)
                        .and_then(|_| text.contains("value_").then(|| text.to_owned()))
                })
                .collect()
        };
        let initial = visible(d.nodes());
        assert!(!initial.is_empty());
        let epoch = d.app.diff.epoch;
        d.app.scroll_to = Some(20000.);
        for _ in 0..6 {
            d.frame();
        }
        assert!(
            d.app.diff.layouts[0].horizontal >= 19999.,
            "{}",
            d.app.diff.layouts[0].horizontal
        );
        assert!(
            d.app.diff.painted_bytes < 8192,
            "{}",
            d.app.diff.painted_bytes
        );
        let moved = visible(d.nodes());
        assert!(!moved.is_empty() && moved != initial, "{moved}");
        assert_eq!(d.app.diff.epoch, epoch);
        let row = &d.app.diff.rows[0];
        let piece = &row.pieces[100];
        let range = cpui::SelectionRange {
            start: cpui::SelectionPoint {
                order: [0, piece.text.start as u64, 0],
                byte: 0,
            },
            end: cpui::SelectionPoint {
                order: [0, piece.text.end as u64, 0],
                byte: 0,
            },
        };
        assert_eq!(
            copy(&d.app.diff.text, &d.app.diff.rows, range),
            source[piece.text.clone()]
        );
        d.app.wrap = true;
        for _ in 0..3 {
            d.frame();
        }
        let wrapped = d.app.diff.wrapped.as_ref().unwrap();
        assert!(wrapped.iter().all(|r| r.pieces.is_empty()));
        assert!(wrapped.len() <= source.len() / 4096 + 2);
    }
    #[test]
    fn joining_and_rtl_scripts_retain_whole_line_shaping() {
        assert!(!independent_pieces(&format!("x{}", "لا".repeat(2000))));
        assert!(!independent_pieces("let value = אבג;"));
        assert!(independent_pieces("let 中文 = 12;"));
        let source = format!("\u{202e}{}אבג\u{202c}", "a".repeat(6000));
        let mut diff = Diff::new(&block(source.clone()));
        diff.prepare_wrap();
        let wrapped = diff.wrapped.as_ref().unwrap();
        assert_eq!(wrapped.len(), 1);
        assert_eq!(wrapped[0].text, 0..source.len());
    }
    #[cfg(windows)]
    #[test]
    fn auto_height_panel_keeps_its_editor_button_visible_and_clickable() {
        let mut d = crate::test_driver::Driver::with_size(
            Page {
                diff: Diff::new(&block("old\nnew".into())),
                wrap: true,
                scroll_to: None,
                opens: 0,
            },
            700.,
            500.,
        );
        for _ in 0..4 {
            d.frame();
        }
        assert!(d.app.diff.panel_rect.h > 60., "{:?}", d.app.diff.panel_rect);
        d.click(cpui::accesskit::Role::Button, assets::t("open.editor"));
        assert_eq!(d.app.opens, 1);
    }
    #[cfg(windows)]
    #[test]
    fn shared_diff_at_inline_and_raw_widths_reaches_idle() {
        struct Both(Diff);
        impl cpui::App for Both {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                ui.row().fill().gap(12).children(|ui| {
                    for (surface, width) in [
                        (crate::tool_log::Surface::Inline, 280.),
                        (crate::tool_log::Surface::Raw, 600.),
                    ] {
                        ui.key(surface as usize, |ui| {
                            ui.column().w(width).h_fill().children(|ui| {
                                self.0.show(
                                    ui,
                                    surface as usize,
                                    crate::tool_log::Options {
                                        cwd: "C:/fixture",
                                        wrap: true,
                                        connected: true,
                                        running: false,
                                        surface,
                                    },
                                );
                            })
                        });
                    }
                });
            }
        }
        let mut d = crate::test_driver::Driver::with_size(
            Both(Diff::new(&block("long word ".repeat(180)))),
            1000.,
            800.,
        );
        for _ in 0..8 {
            d.frame();
        }
        assert_ne!(d.app.0.layouts[0].geometry, d.app.0.layouts[1].geometry);
        for _ in 0..3 {
            assert!(!d.frame().repaint);
        }
    }
}
