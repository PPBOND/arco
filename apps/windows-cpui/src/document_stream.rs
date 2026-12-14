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

impl Context {
    pub(crate) fn in_table(&self) -> bool {
        self.header.is_some() && self.table.is_some()
    }
    pub(crate) fn literal_fragment(&self, raw: &str, continued: bool) -> Block {
        let (_, continuation) = self.opening().unwrap_or_default();
        let text = if continued {
            raw
        } else {
            raw.strip_prefix(&continuation).unwrap_or(raw)
        };
        Block::Markup {
            layout: Markup {
                path: self.path.clone(),
                before: Some(0.),
                continuing: self.path.len(),
                join_previous: continued,
                ..Default::default()
            },
            block: Box::new(Block::Live(text.trim_end_matches(['\r', '\n']).into())),
        }
    }
    pub(crate) fn cache_bytes(&self, limit: usize) -> Option<usize> {
        let mut budget = crate::hot_sessions::Budget::new(limit);
        budget.add(std::mem::size_of::<Self>())?;
        budget.add(
            self.path
                .capacity()
                .checked_mul(std::mem::size_of::<Indent>())?,
        )?;
        budget.add(
            self.frames
                .capacity()
                .checked_mul(std::mem::size_of::<Frame>())?,
        )?;
        for frame in &self.frames {
            budget.string(&frame.token)?;
        }
        if let Some(code) = &self.code {
            budget.string(&code.language)?;
        }
        for text in [&self.header, &self.candidate].into_iter().flatten() {
            budget.string(text)?;
        }
        Some(budget.finish())
    }
    fn bounded(&self) -> bool {
        self.path.len() <= MAX_DEPTH
            && self.frames.len() <= MAX_DEPTH
            && self
                .code
                .as_ref()
                .is_none_or(|code| code.language.len() <= MAX_PREFIX && code.fence.1 <= MAX_PREFIX)
            && self
                .header
                .as_ref()
                .is_none_or(|header| header.len() <= MAX_HEADER)
            && self
                .candidate
                .as_ref()
                .is_none_or(|candidate| candidate.len() <= 4096)
    }
    pub(crate) fn in_code(&self) -> bool {
        self.code.is_some() || self.indented
    }
    fn opening(&self) -> Option<(String, String)> {
        if !self.bounded() {
            return None;
        }
        if self.path.is_empty() || self.frames.len() != self.path.len() {
            return None;
        }
        let mut open = String::new();
        let mut continuation = String::new();
        let mut open_column = 0;
        let mut continuation_column = 0;
        for (frame, entry) in self.frames.iter().zip(&self.path) {
            if frame.column < open_column || frame.column + frame.token.len() > MAX_PREFIX {
                return None;
            }
            open.extend(std::iter::repeat_n(' ', frame.column - open_column));
            open.push_str(&frame.token);
            open_column = advance(frame.column, &frame.token);
            if open_column > MAX_PREFIX {
                return None;
            }
            continuation.extend(std::iter::repeat_n(
                ' ',
                frame.column.saturating_sub(continuation_column),
            ));
            match entry {
                Indent::Quote { .. } => {
                    continuation.push_str(&frame.token);
                }
                Indent::List { .. } => {
                    continuation.extend(std::iter::repeat_n(
                        ' ',
                        open_column.saturating_sub(frame.column.max(continuation_column)),
                    ));
                }
            }
            continuation_column = open_column;
        }
        Some((open, continuation))
    }

    pub(crate) fn project(&mut self, raw: &str) -> Option<(Vec<Block>, usize, bool)> {
        if !self.bounded() {
            return None;
        }
        if self.indented {
            return self.project_indented(raw);
        }
        if self.candidate.is_some() {
            let mut trial = self.clone();
            if let Some((blocks, work)) = trial.project_inner(raw, true) {
                if blocks
                    .iter()
                    .any(|block| matches!(block.content(), Block::Table(_, true)))
                {
                    *self = trial;
                    return Some((blocks, work, true));
                }
                let (blocks, next) = self.project_inner(raw, false)?;
                return Some((blocks, work + next, false));
            }
        }
        self.project_inner(raw, false)
            .map(|(blocks, work)| (blocks, work, false))
    }

    fn project_indented(&mut self, raw: &str) -> Option<(Vec<Block>, usize, bool)> {
        let body = self.code_body(raw).map(str::to_owned);
        if let Some(body) = body {
            let mut context = self.clone();
            context.indented = false;
            context.code = Some(Code {
                language: String::new(),
                start: 0,
                fence: (b'`', 3),
            });
            let (mut blocks, work, _) = context.fragment(&body)?;
            context.code = None;
            context.indented = true;
            for block in &mut blocks {
                block.ensure_markup().join_previous = false;
            }
            *self = context;
            Some((blocks, work, false))
        } else {
            self.indented = false;
            let path = self.path.clone();
            let (mut blocks, work, replace) = self.project(raw)?;
            for block in &mut blocks {
                let layout = block.ensure_markup();
                if layout
                    .path
                    .iter()
                    .any(|entry| matches!(entry, Indent::Quote { .. }))
                {
                    layout.before = Some(0.);
                    layout.inner_before = 10.4;
                } else {
                    layout.before = Some(10.4);
                }
            }
            blocks.insert(
                0,
                Block::Markup {
                    layout: Markup {
                        path,
                        ..Default::default()
                    },
                    block: Box::new(Block::CodeEnd),
                },
            );
            Some((blocks, work, replace))
        }
    }

    fn project_inner(&mut self, raw: &str, candidate: bool) -> Option<(Vec<Block>, usize)> {
        let (open, continuation) = self.opening()?;
        let mut source = format!("{open}context\n{continuation}\n");
        if let Some(code) = &self.code {
            source.push_str(&continuation);
            source.extend(std::iter::repeat_n(code.fence.0 as char, code.fence.1));
            source.push_str(&code.language);
            source.push('\n');
        } else if let Some(header) = &self.header {
            source.push_str(header);
        }
        let cutoff = source.len();
        if candidate {
            source.push_str(self.candidate.as_deref()?);
        }
        source.push_str(raw);
        let mut capture = Capture {
            cutoff,
            ..Default::default()
        };
        let mut blocks = super::markdown_impl(&source, false, Some(&mut capture)).0;
        let mut mapping = HashMap::new();
        let previous: HashMap<_, _> = self
            .frames
            .iter()
            .enumerate()
            .map(|(at, frame)| ((frame.column, frame.token.as_str()), (frame.id, at)))
            .collect();
        for frame in &capture.context.frames {
            if frame.source < cutoff
                && let Some(old) = previous.get(&(frame.column, frame.token.as_str()))
            {
                mapping.insert(frame.id, *old);
            }
        }
        drop(previous);
        let mut map_path = |path: &mut [Indent]| {
            for entry in path {
                let id = match entry {
                    Indent::Quote { id } | Indent::List { id, .. } => id,
                };
                let local = *id;
                let (mapped, old) = *mapping.entry(local).or_insert_with(|| {
                    self.next_id += 1;
                    (self.next_id, usize::MAX)
                });
                *id = mapped;
                if let Indent::List { item, .. } = entry
                    && let Some(Indent::List {
                        item: current,
                        ordered,
                        ..
                    }) = self.path.get(old)
                {
                    let seed = if *ordered { self.frames[old].seed } else { 1 };
                    *item = current.saturating_add(item.saturating_sub(seed));
                }
            }
        };
        let mut keep = capture.flags.into_iter();
        blocks.retain(|_| keep.next().unwrap_or(false));
        blocks.retain(|block| !matches!(block.content(), Block::CodeEnd));
        let closes_code = self.code.is_some() && capture.context.code.is_none();
        for block in &mut blocks {
            let structural_gap = match block.content() {
                Block::Paragraph(runs, _) if runs.iter().any(|run| run.heading) => 20.,
                Block::CodeHeader(..) | Block::Table(_, true) => 10.4,
                _ => 0.,
            };
            if let Some(layout) = match block {
                Block::Markup { layout, .. } => Some(layout),
                _ => None,
            } {
                let before = layout.path.clone();
                map_path(&mut layout.path);
                for marker in &mut layout.markers {
                    if let (
                        Some(Indent::List { item: old, .. }),
                        Some(Indent::List { item: new, .. }),
                    ) = (before.get(marker.path), layout.path.get(marker.path))
                        && let MarkerKind::Ordered(value) = &mut marker.kind
                    {
                        *value = value.saturating_add(new.saturating_sub(*old));
                    }
                }
                layout.continuing = self
                    .path
                    .iter()
                    .zip(&layout.path)
                    .take_while(|(a, b)| a == b)
                    .count();
                let gap = if !layout.markers.is_empty()
                    && self
                        .path
                        .iter()
                        .any(|entry| matches!(entry, Indent::List { .. }))
                {
                    4.
                } else if structural_gap != 0. {
                    structural_gap
                } else if self.blank || layout.path.len() > self.path.len() {
                    10.4
                } else {
                    0.
                };
                let quote = layout.path[..layout.continuing]
                    .iter()
                    .any(|entry| matches!(entry, Indent::Quote { .. }));
                layout.before = Some(if quote { 0. } else { gap });
                layout.inner_before = if quote { gap } else { 0. };
            }
        }
        map_path(&mut capture.context.path);
        for frame in &mut capture.context.frames {
            if let Some((id, _)) = mapping.get(&frame.id) {
                frame.id = *id;
            }
        }
        if closes_code {
            blocks.push(Block::Markup {
                layout: Markup {
                    path: self.path.clone(),
                    ..Default::default()
                },
                block: Box::new(Block::CodeEnd),
            });
        }
        capture.context.next_id = self.next_id;
        capture.context.blank = super::container_blank(raw);
        capture.context.table = blocks.iter().rev().find_map(crate::document_table::layout);
        if let Some(table) = &self.table
            && blocks
                .iter()
                .any(|block| matches!(block.content(), Block::Table(_, false)))
        {
            crate::document_table::append(table, &mut blocks);
            capture.context.table = Some(table.clone());
        }
        if capture.context.code.is_none()
            && !blocks
                .iter()
                .any(|block| matches!(block.content(), Block::Table(..)))
        {
            capture.context.header = None;
            capture.context.table = None;
            capture.context.candidate = None;
        }
        if capture.context.header.is_none()
            && capture.context.code.is_none()
            && raw.len() <= 4096
            && raw.contains('|')
            && blocks.len() == 1
            && matches!(blocks[0].content(), Block::Paragraph(..))
        {
            capture.context.candidate = Some(raw.to_owned());
        }
        *self = capture.context;
        Some((blocks, source.len()))
    }

    pub(crate) fn preview(&self, raw: &str) -> (Block, usize) {
        if !self.bounded() {
            return (Block::Live(raw.trim_end_matches(['\r', '\n']).into()), 0);
        }
        let mut context = self.clone();
        context.table = None;
        context.candidate = None;
        if let Some((mut blocks, work, _)) = context.project(raw) {
            if let Some(table) = &self.table {
                crate::document_table::provisional(table, &mut blocks);
            }
            if !blocks.is_empty() {
                let index = blocks
                    .iter()
                    .position(|block| !matches!(block.content(), Block::CodeEnd))
                    .unwrap_or(0);
                return (blocks.swap_remove(index), work);
            }
            return (Block::Live(String::new()), work);
        }
        if super::container_prefix(raw) {
            let (blocks, _) = super::markdown_stream(raw);
            (
                blocks
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| Block::Live(String::new())),
                raw.len(),
            )
        } else {
            (Block::Live(raw.trim_end_matches(['\r', '\n']).into()), 0)
        }
    }

    pub(crate) fn fragment(&mut self, raw: &str) -> Option<(Vec<Block>, usize, bool)> {
        let (_, continuation) = self.opening()?;
        let source = format!(
            "{continuation}{}x{raw}",
            if self.indented { "    " } else { "" }
        );
        self.candidate = None;
        let table = self.table.take();
        let (mut blocks, work, _) = self.project(&source)?;
        if let Some(first) = blocks.first_mut() {
            let run = match first.content_mut() {
                Block::Paragraph(runs, _) => runs.first_mut(),
                Block::Highlighted(runs) => runs.first_mut(),
                Block::Table(cells, _) => std::sync::Arc::make_mut(cells)
                    .first_mut()
                    .and_then(|cell| cell.first_mut()),
                _ => None,
            };
            if let Some(run) = run
                && run.text.starts_with('x')
            {
                run.text.remove(0);
            }
            first.ensure_markup().join_previous = true;
        }
        // Strip the parser prefix before sharing the cells with the copy action.
        if let Some(table) = &table {
            crate::document_table::provisional(table, &mut blocks);
        }
        self.table = table;
        Some((blocks, work, false))
    }

    pub(crate) fn preview_fragment(&self, raw: &str) -> (Block, usize) {
        if !self.bounded() {
            let mut block = Block::Live(raw.trim_end_matches(['\r', '\n']).into());
            block.ensure_markup().join_previous = true;
            return (block, 0);
        }
        let mut context = self.clone();
        let (mut block, work) = context
            .fragment(raw)
            .map(|(blocks, work, _)| {
                (
                    blocks
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| Block::Live(String::new())),
                    work,
                )
            })
            .unwrap_or_else(|| (Block::Live(raw.trim_end_matches(['\r', '\n']).into()), 0));
        block.ensure_markup().join_previous = true;
        (block, work)
    }

    pub(crate) fn code_body<'a>(&self, raw: &'a str) -> Option<&'a str> {
        if self.indented {
            let (_, continuation) = self.opening()?;
            if continuation.starts_with(raw) {
                return Some("");
            }
            let raw = raw.strip_prefix(&continuation)?;
            return raw
                .strip_prefix("    ")
                .or_else(|| raw.strip_prefix('\t'))
                .or_else(|| {
                    raw.trim_matches(['\r', '\n', ' ', '\t'])
                        .is_empty()
                        .then(|| raw.trim_start_matches([' ', '\t']))
                });
        }
        let code = self.code.as_ref()?;
        if super::container_fence(raw).is_some_and(|(kind, count, empty)| {
            empty && kind == code.fence.0 && count >= code.fence.1
        }) {
            return None;
        }
        let (_, continuation) = self.opening()?;
        if continuation.starts_with(raw) {
            return Some("");
        }
        raw.strip_prefix(&continuation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn context(source: &str) -> Context {
        let (blocks, capture) = super::super::markdown_stream(source);
        capture.finish(&blocks)
    }
    fn paragraph(block: &Block) -> String {
        match block.content() {
            Block::Paragraph(runs, _) => runs.iter().map(|run| run.text.as_str()).collect(),
            Block::Highlighted(runs) => runs.iter().map(|run| run.text.as_str()).collect(),
            _ => panic!("Expected projected text"),
        }
    }

    #[test]
    fn context_stubs_preserve_empty_items_lazy_continuations_and_ordered_counter_width_changes() {
        let mut zero = self::context("0. First\n");
        let id = match zero.path[0] {
            Indent::List { id, item: 0, .. } => id,
            _ => panic!("Ordered zero is valid"),
        };
        for expected in 1..3 {
            let (blocks, _, _) = zero.project("99. Next\n").unwrap();
            assert!(
                matches!(zero.path[0], Indent::List { id: actual, item, .. } if actual == id && item == expected)
            );
            assert_eq!(
                blocks[0].markup().unwrap().markers[0].kind,
                MarkerKind::Ordered(expected)
            );
        }
        let mut context = context("9. First\n");
        for expected in 10..14 {
            let (blocks, work, replace) = context.project("99. Next\n").unwrap();
            assert!(!replace && work < 512);
            assert_eq!(blocks.len(), 1);
            assert_eq!(paragraph(&blocks[0]), "Next");
            assert_eq!(
                blocks[0].markup().unwrap().markers[0].kind,
                MarkerKind::Ordered(expected)
            );
            let (blocks, _, _) = context.project("   continuation 中文\n").unwrap();
            assert_eq!(paragraph(&blocks[0]), "continuation 中文");
            assert!(blocks[0].markup().unwrap().markers.is_empty());
        }
        let (blocks, _, _) = context.project("99.\n").unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(paragraph(&blocks[0]), "");
        assert_eq!(
            blocks[0].markup().unwrap().markers[0].kind,
            MarkerKind::Ordered(14)
        );
        assert!(
            blocks
                .iter()
                .all(|block| !paragraph(block).contains("context"))
        );
    }

    #[test]
    fn long_fence_semantics_and_context_limits_are_preserved_without_shortening_the_fence() {
        let mut oversized = self::context(&format!("> ```{}\n", "language".repeat(1024)));
        assert!(oversized.project("> body\n").is_none());
        let fence = "`".repeat(1000);
        let mut context = context(&format!("> {fence}rust\n"));
        let (blocks, _, _) = context
            .project(&format!("> {}\n", "`".repeat(400)))
            .unwrap();
        assert!(
            blocks
                .iter()
                .all(|block| !matches!(block.content(), Block::CodeEnd))
        );
        assert!(
            blocks
                .iter()
                .any(|block| matches!(block.content(), Block::Highlighted(..)))
        );
        let (blocks, _, _) = context.project(&format!("> {fence}\n")).unwrap();
        assert_eq!(
            blocks
                .iter()
                .filter(|block| matches!(block.content(), Block::CodeEnd))
                .count(),
            1
        );
        let mut context = self::context(&format!("{}deep\n", "> ".repeat(MAX_DEPTH + 1)));
        assert!(context.project("> tail\n").is_none());
        let mut context = self::context(">     first indented\n");
        let (blocks, _, _) = context.project(">     second indented\n").unwrap();
        assert_eq!(blocks.len(), 1);
        assert!(matches!(blocks[0].content(), Block::Highlighted(..)));
        assert_eq!(paragraph(&blocks[0]), "second indented");
        let (blocks, _, _) = context.project("> outside code\n").unwrap();
        assert!(matches!(blocks[0].content(), Block::CodeEnd));
        assert_eq!(paragraph(&blocks[1]), "outside code");
    }

    #[test]
    fn canonical_snapshot_replaces_the_provisional_table_basis_without_reappending_old_cells() {
        let mut context = context("> paragraph\n");
        let (_, _, replace) = context.project("> | A | B |\n").unwrap();
        assert!(!replace);
        let (header, _, replace) = context.project("> | --- | --- |\n").unwrap();
        assert!(replace && header.len() == 1);
        assert!(matches!(header[0].content(), Block::Table(_, true)));
        let (body, _, _) = context.project("> | first | last |\n").unwrap();
        assert!(
            !header[0]
                .markup()
                .unwrap()
                .table
                .as_ref()
                .unwrap()
                .is_last()
        );
        assert!(body[0].markup().unwrap().table.as_ref().unwrap().is_last());
        context = self::context("> | A | B |\n> | --- | --- |\n> | first | last |\n");
        let (next, _, _) = context.project("> | second | final |\n").unwrap();
        assert_eq!(next.len(), 1);
        assert!(next[0].markup().unwrap().table.as_ref().unwrap().is_last());
        let last = next[0].markup().unwrap().table.clone().unwrap();
        let (_, _, _) = context.project(">\n").unwrap();
        let (outside, _, _) = context.project("> outside | prose\n").unwrap();
        assert!(matches!(outside[0].content(), Block::Paragraph(..)));
        assert_eq!(paragraph(&outside[0]), "outside | prose");
        assert!(last.is_last());
        let mut context =
            self::context("1. Lead\n\n   | A | B |\n   | --- | --- |\n   | first | last |\n");
        let last = context.table.clone().unwrap();
        context.project("\n").unwrap();
        let (outside, _, _) = context.project("   outside | prose\n").unwrap();
        assert!(matches!(outside[0].content(), Block::Paragraph(..)));
        assert!(last.is_last());
    }
}
