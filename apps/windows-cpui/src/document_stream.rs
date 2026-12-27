use super::{Block, Indent, MarkerKind, Markup};
use pulldown_cmark::Event;
use std::{collections::HashMap, ops::Range};

const MAX_PREFIX: usize = 4096;
const MAX_DEPTH: usize = 32;
const MAX_HEADER: usize = 8192;

#[derive(Clone)]
struct Frame {
    id: u64,
    column: usize,
    token: String,
    seed: u64,
    source: usize,
}

#[derive(Clone)]
struct Code {
    language: String,
    fence: (u8, usize),
}

#[derive(Clone, Default)]
pub(crate) struct Context {
    path: Vec<Indent>,
    frames: Vec<Frame>,
    code: Option<Code>,
    header: Option<String>,
    table: Option<crate::document_table::RowLayout>,
    candidate: Option<String>,
    next_id: u64,
    blank: bool,
    indented: bool,
    /// The room under the heading that came last, which the next block keeps.
    below: Option<f32>,
}

#[derive(Default)]
pub(crate) struct Capture {
    frames: Vec<Frame>,
    code: Option<Code>,
    pub(crate) context: Context,
    real: bool,
    pending: bool,
    cutoff: usize,
    flags: Vec<bool>,
    overflow: usize,
    next_id: u64,
    paragraph_start: Option<usize>,
    last_paragraph_start: Option<usize>,
    indented: bool,
}

fn column(text: &str) -> usize {
    advance(0, text)
}
fn advance(start: usize, text: &str) -> usize {
    text.bytes().fold(start, |column, byte| {
        if byte == b'\t' {
            (column / 4 + 1) * 4
        } else {
            column + 1
        }
    })
}

impl Capture {
    pub(super) fn open_code(&self) -> bool {
        self.context.code.is_some() || self.context.indented
    }
    pub(super) fn event(&mut self, event: &Event<'_>, range: &Range<usize>) {
        if matches!(event, Event::Start(pulldown_cmark::Tag::Paragraph)) {
            self.paragraph_start = Some(range.start);
        }
        self.real = range.start >= self.cutoff;
        if self.real
            && matches!(
                event,
                Event::Text(_)
                    | Event::Code(_)
                    | Event::InlineMath(_)
                    | Event::Start(pulldown_cmark::Tag::Item)
            )
        {
            self.pending = true;
        }
    }
    fn enter(&mut self, id: u64, text: &str, start: usize, quote: bool, seed: u64) {
        self.next_id = self.next_id.max(id);
        if self.frames.len() >= MAX_DEPTH || self.overflow != 0 {
            self.overflow += 1;
            return;
        }
        let line = text[..start].rfind('\n').map_or(0, |index| index + 1);
        let tail = text[start..].split('\n').next().unwrap_or("");
        let leading = tail.len() - tail.trim_start_matches([' ', '\t']).len();
        let marker = &tail[leading..];
        let token_end = if quote {
            1 + usize::from(marker.as_bytes().get(1) == Some(&b' '))
        } else {
            let digits = marker.bytes().take_while(u8::is_ascii_digit).count();
            let mark = if digits == 0 { 1 } else { digits + 1 };
            let spaces = marker[mark.min(marker.len())..]
                .bytes()
                .take_while(|byte| *byte == b' ' || *byte == b'\t')
                .count();
            mark + spaces.clamp(1, 4)
        };
        let token = marker[..token_end.min(marker.len())].to_owned();
        let at = column(&text[line..start + leading]);
        if at.saturating_add(token.len()) > MAX_PREFIX {
            self.overflow = 1;
            return;
        }
        self.frames.push(Frame {
            id,
            column: at,
            token,
            seed,
            source: start,
        });
    }
    pub(super) fn enter_list(&mut self, id: u64, text: &str, start: usize, number: Option<u64>) {
        self.enter(id, text, start, false, number.unwrap_or(0));
    }
    pub(super) fn enter_quote(&mut self, id: u64, text: &str, start: usize) {
        self.enter(id, text, start, true, 0);
    }
    pub(super) fn leave(&mut self) {
        if self.overflow != 0 {
            self.overflow -= 1;
        } else {
            self.frames.pop();
        }
    }
    pub(super) fn code(&mut self, text: &str, start: usize, language: Option<&str>) {
        self.indented = language.is_none();
        self.code = language.and_then(|language| {
            let line = text[start..].split('\n').next()?;
            let (kind, count, _) = super::container_fence(line)?;
            Some(Code {
                language: language.into(),
                fence: (kind, count),
            })
        });
    }
    pub(super) fn end_code(&mut self, closed: bool) {
        if closed {
            self.code = None;
        }
    }
    pub(super) fn table(&mut self, text: &str, start: usize) {
        if self.overflow != 0 {
            return;
        }
        // The table end event spans the whole table, including its header.
        let begin = text[..start].rfind('\n').map_or(0, |index| index + 1);
        let len: usize = text[begin..]
            .split_inclusive('\n')
            .take(2)
            .map(str::len)
            .sum();
        self.context.header = (len <= MAX_HEADER).then(|| text[begin..begin + len].to_owned());
    }
    pub(super) fn record<I>(&mut self, path: &[Indent], block: &Block<I>) {
        self.last_paragraph_start = matches!(block, Block::Paragraph(..))
            .then_some(self.paragraph_start)
            .flatten();
        self.flags.push(self.real || self.pending);
        self.pending = false;
        if self.overflow != 0
            || path.len() != self.frames.len()
            || self
                .code
                .as_ref()
                .is_some_and(|code| code.language.len() > MAX_PREFIX || code.fence.1 > MAX_PREFIX)
        {
            self.context = Context::default();
            return;
        }
        // Frame IDs are unique within a parse. Rows in the same container share its prefix.
        if self.context.frames.last().map(|f| f.id) != self.frames.last().map(|f| f.id) {
            self.context.frames.clone_from(&self.frames);
        }
        path.clone_into(&mut self.context.path);
        if self.code.is_none() || matches!(block, Block::CodeHeader(..)) {
            self.context.code.clone_from(&self.code);
        }
        self.context.header = None;
        self.context.indented = self.indented
            && matches!(
                block,
                Block::CodeHeader(..) | Block::Highlighted(..) | Block::CodeEnd
            );
        self.context.below = super::heading_room(block).map(|(_, below)| below);
    }
    pub(crate) fn finish(mut self, blocks: &[Block]) -> Context {
        self.context.table = self
            .context
            .header
            .as_ref()
            .and_then(|_| blocks.iter().rev().find_map(crate::document_table::layout));
        self.context.next_id = self.next_id;
        self.context
    }
    pub(super) fn seed_tail(&mut self, text: &str, blocks: &[Block]) {
        let last = text.strip_suffix('\n').unwrap_or(text);
        let last = last.strip_suffix('\r').unwrap_or(last);
        let raw = last.rsplit('\n').next().unwrap_or("");
        self.context.blank = super::container_blank(raw);
        if self.context.blank {
            self.context.header = None;
            return;
        }
        let raw_start = last.len() - raw.len();
        let single_line = self
            .last_paragraph_start
            .is_some_and(|start| text[..start].rfind('\n').map_or(0, |at| at + 1) == raw_start);
        if self.context.header.is_none()
            && self.context.code.is_none()
            && raw.len() < 4096
            && raw.contains('|')
            && single_line
            && blocks
                .last()
                .is_some_and(|block| matches!(block.content(), Block::Paragraph(..)))
        {
            self.context.candidate = Some(format!("{raw}\n"));
        }
    }
}

#[path = "document_stream/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "document_stream/parser.rs"]
mod parser;
