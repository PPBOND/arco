//! Translate a selection through row replacements as streamed text becomes Markdown.
use super::Row;
use crate::document::{self, Block, Run};
use imbl::Vector;

#[derive(Clone, Copy)]
pub(super) struct TrackedSelection {
    pub(super) observed: cpui::SelectionRange,
    pub(super) current: Option<cpui::SelectionRange>,
}
pub(super) struct SelectedRows {
    ordinal: u64,
    parts: std::ops::Range<u64>,
    cells: SelectionCells,
}

/// Capture the visible text once, including the old prefix that disambiguates repeated words.
pub(super) fn selected_rows<'a>(
    selection: &Option<TrackedSelection>,
    ordinal: u64,
    rows: impl Iterator<Item = &'a Row>,
) -> Option<SelectedRows> {
    let range = selection.as_ref()?.current?;
    let mut rows = rows.peekable();
    let start = rows.peek()?.part as u64;
    if ![range.start, range.end]
        .iter()
        .any(|point| point.order[0] == ordinal && point.order[1] >= start)
    {
        return None;
    }
    let mut end = start;
    let cells = SelectionCells::new(ordinal, rows.inspect(|row| end = row.part as u64 + 1));
    Some(SelectedRows {
        ordinal,
        parts: start..end,
        cells,
    })
}

// CPUI reports byte offsets in the rendered label. A link split by emphasis
// keeps all its original spans, with no extra line range.
fn selected_run(spans: &[Run], at: usize, table: bool) -> (&str, Option<String>) {
    let run = &spans[at];
    let original = (run.text.as_str(), None);
    let Some(link) = run.link.as_deref() else {
        return original;
    };
    if run.annotation
        || run.math
        || (at > 0 && spans[at - 1].link == run.link)
        || spans.get(at + 1).is_some_and(|next| next.link == run.link)
    {
        return original;
    }
    let Some((path, lines)) = document::file_link(link) else {
        return original;
    };
    // document_table::artifact draws a standalone build output as just its name.
    if table
        && spans.len() == 1
        && lines.is_none()
        && crate::file_links::artifact_icon(path).is_some()
    {
        return (document::file_link_label(&run.text, path), None);
    }
    if run.code {
        return original;
    }
    crate::rich_text::file_caption(&run.text, path, lines)
}

// Borrow single labels and reuse one buffer for composite cells and ranges.
pub(crate) fn visit_cells(
    block: &Block,
    thought: bool,
    scratch: &mut String,
    mut visit: impl FnMut(usize, &str),
) {
    let table = block.markup().is_some_and(|layout| layout.table.is_some());
    let mut runs = |index, spans: &[Run]| {
        scratch.clear();
        for at in 0..spans.len() {
            let (text, lines) = selected_run(spans, at, table);
            if spans.len() == 1 && lines.is_none() {
                visit(index, text);
                return;
            }
            scratch.push_str(text);
            if let Some(lines) = lines {
                scratch.push_str(&lines);
            }
        }
        visit(index, scratch);
    };
    match block.content() {
        Block::Paragraph(text, _) => runs(0, text),
        Block::Highlighted(text) => runs(0, text),
        Block::Table(cells, _) => {
            for (index, cell) in cells.iter().enumerate() {
                runs(index, cell);
            }
        }
        Block::Live(text) => visit(0, text.trim_end_matches(['\r', '\n'])),
        Block::User(text) => visit(0, &crate::user_message::visible_text(text)),
        Block::Answered(rows) => {
            for (i, row) in rows.iter().enumerate() {
                if !row.question.is_empty() {
                    visit(i * 2, &row.question);
                }
                visit(i * 2 + 1, &row.answer);
            }
        }
        Block::Note(text) | Block::Formula(text) => visit(0, text),
        Block::Notice(_, text) => visit(0, &crate::single_line(text)),
        Block::Thought(text) if thought => visit(0, text),
        _ => {}
    }
}

struct SelectionCells {
    text: String,
    cells: Vec<(cpui::SelectionPoint, usize, usize)>,
}
impl SelectionCells {
    fn new<'a>(ordinal: u64, rows: impl Iterator<Item = &'a Row>) -> Self {
        let mut result = Self {
            text: String::new(),
            cells: Vec::new(),
        };
        let mut scratch = String::new();
        let mut previous = None;
        for row in rows {
            visit_cells(&row.block, false, &mut scratch, |cell, text| {
                if let Some(part) = previous {
                    if part == row.part {
                        result
                            .text
                            .push(if matches!(row.block.content(), Block::Answered(_)) {
                                '\n'
                            } else {
                                '\t'
                            });
                    } else if !row
                        .block
                        .markup()
                        .is_some_and(|layout| layout.join_previous)
                    {
                        result.text.push('\n');
                    }
                }
                let start = result.text.len();
                result.text.push_str(text);
                result.cells.push((
                    cpui::SelectionPoint {
                        order: [ordinal, row.part as u64, cell as u64],
                        byte: 0,
                    },
                    start,
                    text.len(),
                ));
                previous = Some(row.part);
            });
        }
        result
    }
    fn offset(&self, point: cpui::SelectionPoint) -> Option<usize> {
        let (_, start, len) = self
            .cells
            .iter()
            .find(|(cell, _, _)| cell.order == point.order)?;
        let mut offset = start + point.byte.min(*len);
        while !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        Some(offset)
    }
    fn point(&self, offset: usize, end: bool) -> Option<cpui::SelectionPoint> {
        let &(mut point, start, len) = if end {
            self.cells
                .iter()
                .rev()
                .find(|(_, start, _)| *start <= offset)
        } else {
            self.cells
                .iter()
                .find(|(_, start, len)| offset <= start + len)
        }?;
        point.byte = offset.saturating_sub(start).min(len);
        while !self.text.is_char_boundary(start + point.byte) {
            point.byte -= 1;
        }
        Some(point)
    }
}

pub(super) fn matching_selection(old: &str, new: &str, start: usize, end: usize) -> Option<usize> {
    if new.starts_with(old) {
        return Some(start);
    }
    let needle = &old[start..end];
    if needle.is_empty() {
        return (start == old.len()).then_some(new.len());
    }
    let at = new.find(needle)?;
    let next = at + needle.chars().next()?.len_utf8();
    (!new[next..].contains(needle)).then_some(at)
}

pub(super) fn remap_selection(
    selection: &mut Option<TrackedSelection>,
    old: SelectedRows,
    rows: &Vector<Row>,
    start: usize,
    end: usize,
) {
    let Some(tracked) = selection.as_mut() else {
        return;
    };
    let Some(mut range) = tracked.current else {
        return;
    };
    let new_end = if end > start {
        rows[end - 1].part as u64 + 1
    } else {
        old.parts.start
    };
    let inside = |point: cpui::SelectionPoint| {
        point.order[0] == old.ordinal && old.parts.contains(&point.order[1])
    };
    let mapped = if inside(range.start) || inside(range.end) {
        let new = SelectionCells::new(old.ordinal, (start..end).map(|at| &rows[at]));
        map_selection_cells(&old.cells, &new, range, &inside)
    } else {
        None
    };
    if (inside(range.start) || inside(range.end)) && mapped.is_none() {
        tracked.current = None;
        return;
    }
    for (point, end) in [(&mut range.start, false), (&mut range.end, true)] {
        if inside(*point) {
            *point = if end {
                mapped.unwrap().1
            } else {
                mapped.unwrap().0
            };
        } else if point.order[0] == old.ordinal && point.order[1] >= old.parts.end {
            point.order[1] = point.order[1] - old.parts.end + new_end;
        }
    }
    tracked.current = Some(range);
}

fn map_selection_cells(
    old: &SelectionCells,
    new: &SelectionCells,
    range: cpui::SelectionRange,
    inside: &impl Fn(cpui::SelectionPoint) -> bool,
) -> Option<(cpui::SelectionPoint, cpui::SelectionPoint)> {
    let start = if inside(range.start) {
        old.offset(range.start)
    } else {
        Some(0)
    };
    let end = if inside(range.end) {
        old.offset(range.end)
    } else {
        Some(old.text.len())
    };
    start.zip(end).and_then(|(start, end)| {
        let at = matching_selection(&old.text, &new.text, start, end)?;
        Some((new.point(at, false)?, new.point(at + end - start, true)?))
    })
}
