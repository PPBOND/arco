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
    start: usize,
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
}

#[derive(Default)]
pub(crate) struct Capture {
    frames: Vec<Frame>,
    code: Option<Code>,
    header: Option<String>,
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
    pub(super) fn code(&mut self, text: &str, start: usize, language: &str) {
        let line = text[start..].split('\n').next().unwrap_or("").trim_start();
        self.code = super::container_fence(line).map(|(kind, count, _)| Code {
            language: language.into(),
            start,
            fence: (kind, count),
        });
        self.indented = self.code.is_none();
    }
    pub(super) fn end_code(&mut self, text: &str, range: &Range<usize>) {
        let Some(code) = &self.code else {
            return;
        };
        let end = range.end.min(text.len());
        let body = text[code.start.min(end)..end].trim_end_matches(['\n', '\r']);
        if let Some((_, last)) = body.rsplit_once('\n')
            && super::container_fence(last).is_some_and(|(kind, count, empty)| {
                empty && kind == code.fence.0 && count >= code.fence.1
            })
        {
            self.code = None;
        }
    }
    pub(super) fn table(&mut self, text: &str, start: usize) {
        let begin = text[..start].rfind('\n').map_or(0, |index| index + 1);
        let mut header = String::new();
        for line in text[begin..].split_inclusive('\n').take(2) {
            if header.len() + line.len() > MAX_HEADER {
                self.header = None;
                return;
            }
            header.push_str(line);
        }
        self.header = Some(header);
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
        self.context = Context {
            path: path.to_vec(),
            frames: self.frames.clone(),
            code: self.code.clone(),
            header: matches!(block, Block::Table(..))
                .then(|| self.header.clone())
                .flatten(),
            table: None,
            candidate: None,
            next_id: path
                .iter()
                .map(|entry| match entry {
                    Indent::Quote { id } | Indent::List { id, .. } => *id,
                })
                .max()
                .unwrap_or(0),
            blank: false,
            indented: self.indented
                && matches!(
                    block,
                    Block::CodeHeader(..) | Block::Highlighted(..) | Block::CodeEnd
                ),
        };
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
        let raw = text
            .trim_end_matches(['\n', '\r'])
            .rsplit('\n')
            .next()
            .unwrap_or("");
        self.context.blank = text.ends_with("\n\n") || super::container_blank(raw);
        let raw_start = text.trim_end_matches(['\n', '\r']).len() - raw.len();
        let single_line = self
            .last_paragraph_start
            .is_some_and(|start| text[..start].rfind('\n').map_or(0, |at| at + 1) == raw_start);
        if self.context.header.is_none()
            && self.context.code.is_none()
            && raw.len() <= 4096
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
