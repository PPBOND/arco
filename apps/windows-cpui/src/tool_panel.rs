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

pub(crate) fn relative_path(path: &str, cwd: &str) -> String {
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

#[path = "tool_panel/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "tool_panel/viewer.rs"]
mod viewer;
