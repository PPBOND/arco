//! Translate a selection through row replacements as streamed text becomes Markdown.
use super::Row;
use crate::document::Block;
use imbl::Vector;

#[derive(Clone, Copy)]
pub(super) struct TrackedSelection {
    pub(super) observed: cpui::SelectionRange,
    pub(super) current: Option<cpui::SelectionRange>,
}
pub(super) fn affects_selection(
    selection: &Option<TrackedSelection>,
    ordinal: u64,
    part: usize,
) -> bool {
    selection
        .and_then(|selection| selection.current)
        .is_some_and(|range| {
            [range.start, range.end]
                .iter()
                .any(|point| point.order[0] == ordinal && point.order[1] >= part as u64)
        })
}

pub(super) fn selected_rows(
    selection: &Option<TrackedSelection>,
    rows: &Vector<Row>,
    start: usize,
    end: usize,
) -> Option<Vec<Row>> {
    let range = selection.as_ref()?.current?;
    let row = rows.get(start).filter(|_| start < end)?;
    if !affects_selection(selection, row.ordinal, row.part) {
        return None;
    }
    let last = &rows[end - 1];
    let inside = [range.start, range.end].iter().any(|point| {
        point.order[0] == row.ordinal
            && (row.part as u64..=last.part as u64).contains(&point.order[1])
    });
    Some(if inside {
        (start..end).map(|at| rows[at].clone()).collect()
    } else {
        [row, last]
            .iter()
            .map(|row| Row {
                ordinal: row.ordinal,
                part: row.part,
                block: Block::Live(String::new()),
            })
            .collect()
    })
}

// A single run borrows its source. Multi-span cells reuse one buffer per
// selection traversal, including when Markdown changes the selection anchors.
pub(super) fn visit_cells(
    block: &Block,
    thought: bool,
    scratch: &mut String,
    mut visit: impl FnMut(usize, &str),
) {
    let mut runs = |index, spans: &[crate::document::Run]| {
        if let [only] = spans {
            visit(index, &only.text);
        } else {
            scratch.clear();
            scratch.extend(spans.iter().map(|span| span.text.as_str()));
            visit(index, scratch);
        }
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
    fn new<'a>(rows: impl Iterator<Item = &'a Row>) -> Self {
        let mut result = Self {
            text: String::new(),
            cells: Vec::new(),
        };
        let mut scratch = String::new();
        let mut previous = None;
        for row in rows {
            visit_cells(&row.block, false, &mut scratch, |cell, text| {
                if let Some((ordinal, part)) = previous {
                    if (ordinal, part) == (row.ordinal, row.part) {
                        result
                            .text
                            .push(if matches!(row.block.content(), Block::Answered(_)) {
                                '\n'
                            } else {
                                '\t'
                            });
                    } else if ordinal != row.ordinal
                        || !row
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
                        order: [row.ordinal, row.part as u64, cell as u64],
                        byte: 0,
                    },
                    start,
                    text.len(),
                ));
                previous = Some((row.ordinal, row.part));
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
    old: &[Row],
    rows: &Vector<Row>,
    start: usize,
    end: usize,
) {
    let Some(first) = old.first() else {
        return;
    };
    if !affects_selection(selection, first.ordinal, first.part) {
        return;
    }
    let Some(tracked) = selection.as_mut() else {
        return;
    };
    let Some(mut range) = tracked.current else {
        return;
    };
    let old_end = old.last().unwrap().part + 1;
    let new_end = if end > start {
        rows[end - 1].part + 1
    } else {
        first.part
    };
    let inside = |point: cpui::SelectionPoint| {
        point.order[0] == first.ordinal
            && (first.part as u64..old_end as u64).contains(&point.order[1])
    };
    let mapped = if inside(range.start) || inside(range.end) {
        map_selection_cells(old, rows, start..end, range, &inside)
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
        } else if point.order[0] == first.ordinal && point.order[1] >= old_end as u64 {
            point.order[1] = (point.order[1] as usize - old_end + new_end) as u64;
        }
    }
    tracked.current = Some(range);
}

fn map_selection_cells(
    old: &[Row],
    rows: &Vector<Row>,
    changed: std::ops::Range<usize>,
    range: cpui::SelectionRange,
    inside: &impl Fn(cpui::SelectionPoint) -> bool,
) -> Option<(cpui::SelectionPoint, cpui::SelectionPoint)> {
    let old = SelectionCells::new(old.iter());
    let new = SelectionCells::new(changed.map(|at| &rows[at]));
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
