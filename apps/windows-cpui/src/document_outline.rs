//! Chat-only layout for long, explicitly broken prose and numbered document
//! exports. Never reinterpret a list, raw code, a quoted example or a source file.
use super::{Block, Run, Structure};
use pulldown_cmark::Alignment;
use std::ops::Range;

const LINES_PER_ROW: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Heading(u8),
    Text,
    Figure,
    Table,
}

fn record(r: &Run) -> Option<(Kind, usize)> {
    if !r.text.as_bytes().first().is_some_and(u8::is_ascii_digit)
        || r.code
        || r.math
        || r.link.is_some()
    {
        return None;
    }
    let id = r.text.split_ascii_whitespace().next()?;
    if id.len() > 15 || id.is_empty() || !r.text.starts_with(id) {
        return None;
    }
    let (major, minor) = id
        .split_once('.')
        .map_or((id, None), |(major, minor)| (major, Some(minor)));
    if major.is_empty()
        || !major.bytes().all(|b| b.is_ascii_digit())
        || minor
            .is_some_and(|suffix| suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let rest = r.text.get(id.len()..)?.trim_start_matches([' ', '\t']);
    let tag = rest.split_ascii_whitespace().next()?;
    let kind = match tag {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Kind::Heading(tag.as_bytes()[1] - b'0'),
        "p" => Kind::Text,
        "img" | "figure" | "caption" => Kind::Figure,
        "table" => Kind::Table,
        _ => return None,
    };
    let body = rest.get(tag.len()..)?;
    if !body.starts_with([' ', '\t']) {
        return None;
    }
    Some((
        kind,
        r.text.len() - body.trim_start_matches([' ', '\t']).len(),
    ))
}

fn styled(r: &Run) -> bool {
    r.bold
        || r.code
        || r.link.is_some()
        || r.math
        || r.strike
        || r.italic
        || r.heading
        || r.annotation
        || r.role.is_some()
}

// Keep the single-span text renderer available for ordinary multi-line answers.
pub(super) fn compact(runs: &mut Vec<Run>) {
    if runs.len() < 2 || runs.iter().any(styled) {
        return;
    }
    let mut text = String::with_capacity(runs.iter().map(|r| r.text.len()).sum());
    for run in runs.drain(..) {
        text.push_str(&run.text);
    }
    runs.push(Run {
        text,
        ..Default::default()
    });
}

fn cells(line: Vec<Run>) -> Vec<Vec<Run>> {
    let mut result = vec![Vec::new()];
    for run in line {
        if styled(&run) || !run.text.contains('|') {
            result.last_mut().unwrap().push(run);
            continue;
        }
        for (n, part) in run.text.split('|').enumerate() {
            if n > 0 {
                result.push(Vec::new());
            }
            if !part.is_empty() {
                result.last_mut().unwrap().push(Run {
                    text: part.into(),
                    ..Default::default()
                });
            }
        }
    }
    for cell in &mut result {
        if let Some(first) = cell.first_mut() {
            let bytes = first.text.len() - first.text.trim_start().len();
            first.text.drain(..bytes);
        }
        if let Some(last) = cell.last_mut() {
            last.text.truncate(last.text.trim_end().len());
        }
    }
    result
}

fn columns(line: &[Run]) -> Option<usize> {
    let mut n = 0;
    for r in line.iter().filter(|r| !styled(r)) {
        n += r.text.bytes().filter(|b| *b == b'|').count();
        if n > 11 {
            return None;
        }
    }
    (n > 0).then_some(n + 1)
}

fn emit<I>(
    line: Vec<Run>,
    size: f32,
    out: &mut Vec<Block<I>>,
    structure: &mut Structure<'_>,
    continued: bool,
) {
    let mut block = structure.wrap(Block::Paragraph(line.into(), size));
    if continued {
        block.ensure_markup().before = Some(0.);
    }
    out.push(block);
}

pub(super) fn paragraph<I>(
    runs: &mut Vec<Run>,
    size: f32,
    out: &mut Vec<Block<I>>,
    structure: &mut Structure<'_>,
    tables: &mut Vec<(Range<usize>, Vec<Alignment>)>,
) {
    if runs.len() < 3 || !structure.path.is_empty() {
        return;
    }
    let (breaks, tags) = paragraph_shape(runs);
    if breaks == 0 {
        return;
    }
    if tags < 2 && breaks < LINES_PER_ROW {
        compact(runs);
        return;
    }
    let mut chunk = Vec::new();
    let mut lines = 0;
    let mut joined = false;
    let mut table: Option<(usize, usize)> = None;
    let mut source = std::mem::take(runs).into_iter().peekable();
    while source.peek().is_some() {
        let (mut line, newline) = take_line(&mut source);
        let label = line.first().and_then(record).filter(|_| tags >= 2);
        if label.is_none() {
            table = None;
            chunk.append(&mut line);
            lines += 1;
            if lines < LINES_PER_ROW
                && source
                    .peek()
                    .is_some_and(|r| tags < 2 || record(r).is_none())
            {
                if let Some(r) = newline {
                    chunk.push(r);
                }
                continue;
            }
            compact(&mut chunk);
            emit(std::mem::take(&mut chunk), size, out, structure, joined);
            lines = 0;
            joined = true;
            continue;
        }
        joined = false;
        emit_record(
            line,
            label.unwrap(),
            size,
            out,
            structure,
            tables,
            &mut table,
        );
    }
}

fn paragraph_shape(runs: &[Run]) -> (usize, usize) {
    let mut breaks = 0;
    let mut tags = 0;
    let mut at_start = true;
    for r in runs.iter() {
        if at_start && record(r).is_some() {
            tags += 1;
        }
        at_start = r.text == "\n" && !r.code && !r.math && r.link.is_none();
        breaks += usize::from(at_start);
    }
    (breaks, tags)
}

fn take_line(source: &mut impl Iterator<Item = Run>) -> (Vec<Run>, Option<Run>) {
    let mut line = Vec::new();
    let mut newline = None;
    for r in source {
        if r.text == "\n" && !r.code && !r.math && r.link.is_none() {
            newline = Some(r);
            break;
        }
        line.push(r);
    }
    (line, newline)
}

fn emit_record<I>(
    mut line: Vec<Run>,
    (kind, offset): (Kind, usize),
    size: f32,
    out: &mut Vec<Block<I>>,
    structure: &mut Structure<'_>,
    tables: &mut Vec<(Range<usize>, Vec<Alignment>)>,
    table: &mut Option<(usize, usize)>,
) {
    let mut marker = Run {
        text: line[0].text.drain(..offset).collect(),
        annotation: true,
        ..Default::default()
    };
    if kind == Kind::Table
        && let Some(count) = columns(&line)
    {
        let first = table.is_none_or(|(_, width)| width != count);
        let header = first
            && marker
                .text
                .split_ascii_whitespace()
                .next()
                .is_some_and(|s| s.ends_with(".00") || !s.contains('.'));
        let mut row = cells(line);
        marker.text.truncate(marker.text.trim_end().len());
        row.insert(0, vec![marker]);
        let index = out.len();
        out.push(structure.wrap(Block::Table(row.into(), header)));
        if first {
            tables.push((index..index + 1, vec![Alignment::None; count + 1]));
            *table = Some((tables.len() - 1, count));
        } else if let Some((at, _)) = table {
            tables[*at].0.end = index + 1;
        }
        return;
    }
    *table = None;
    let scale = if let Kind::Heading(level) = kind {
        for span in &mut line {
            span.heading = true;
        }
        crate::typography::heading_size(level)
    } else {
        size
    };
    line.insert(0, marker);
    emit(line, scale, out, structure, false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::markdown;

    fn text<I>(b: &Block<I>) -> String {
        if let Block::Paragraph(runs, _) = b.content() {
            runs.iter().map(|r| r.text.as_str()).collect()
        } else {
            panic!("expected paragraph")
        }
    }

    #[test]
    fn soft_newlines_survive_in_prose_without_expanding_every_line_into_a_widget() {
        for n in [2, 8, 9, 17, 1024] {
            let original = (1..=n)
                .map(|i| format!("任务 {i}，Trace 与缓存"))
                .collect::<Vec<_>>()
                .join("\n");
            let blocks = markdown(&original);
            assert_eq!(blocks.len(), (n as usize).div_ceil(LINES_PER_ROW));
            assert_eq!(
                blocks.iter().map(text).collect::<Vec<_>>().join("\n"),
                original
            );
            for b in blocks.iter().skip(1) {
                assert_eq!(b.markup().unwrap().before, Some(0.));
            }
        }
        let ordinary = markdown("第一行\r\n第二行  \r\n第三行");
        assert_eq!(text(&ordinary[0]), "第一行\n第二行\n第三行");
    }

    #[test]
    fn record_layout_keeps_numbers_and_code_and_requires_context() {
        let blocks = markdown(
            "073 h1 快照\n074 h2 一致性\n075 p 保存 `db`。\n076 img 图 2\n077.00 table 改动 | 结果\n077.01 table `A|B` | 完成",
        );
        assert_eq!(blocks.len(), 6);
        assert!(
            matches!(blocks[0].content(),Block::Paragraph(runs, size) if *size>crate::typography::BODY && runs[0].annotation)
        );
        assert_eq!(text(&blocks[2]), "075 p 保存 db。");
        assert!(matches!(blocks[4].content(),Block::Table(cells,true) if cells.len()==3));
        assert!(
            matches!(blocks[5].content(),Block::Table(cells,false) if cells[1].iter().any(|r|r.code && r.text=="A|B"))
        );
        assert!(blocks[4].markup().unwrap().table.is_some());
        assert!(
            matches!(markdown("2026 p some words\nnot a record")[0].content(),Block::Paragraph(runs,_) if !runs[0].annotation)
        );
        assert!(
            matches!(markdown("> 001 h1 alpha\n> 002 p beta")[0].content(),Block::Paragraph(runs,_) if !runs[0].annotation)
        );
        assert!(
            matches!(markdown("```text\n001 h1 hello\n002 p test\n```")[0].content(),Block::CodeHeader(_,text) if text.contains("001 h1 hello\n002 p test"))
        );
    }
}
