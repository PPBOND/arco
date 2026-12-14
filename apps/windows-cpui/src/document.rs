use arco_proto::{ContentBlock, ItemKind};
use cpui::{AnimatedGif, Bitmap};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

#[path = "image_worker.rs"]
mod image_worker;
#[path = "document_outline.rs"]
mod outline;
#[path = "document_stream.rs"]
pub(crate) mod stream;

#[derive(Clone, Default)]
pub struct Run {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub math: bool,
    pub strike: bool,
    pub link: Option<String>,
    pub role: Option<u8>,
    pub heading: bool,
    /// A literal record label, such as a section number in an exported outline.
    pub annotation: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Indent {
    Quote { id: u64 },
    List { id: u64, ordered: bool, item: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerKind {
    Bullet(bool),
    Ordered(u64),
    Task(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marker {
    pub path: usize,
    pub kind: MarkerKind,
}

#[derive(Clone, Default)]
pub struct Markup {
    pub path: Vec<Indent>,
    pub markers: Vec<Marker>,
    pub before: Option<f32>,
    pub inner_before: f32,
    pub continuing: usize,
    pub(crate) join_previous: bool,
    pub(crate) table: Option<crate::document_table::RowLayout>,
}

/// Keep small paragraphs in their existing vector. A large single run can
/// also back the original answer when Markdown preserved every byte.
#[derive(Clone)]
pub enum ParagraphRuns {
    Inline(Vec<Run>),
    Shared(std::sync::Arc<Run>),
}
impl From<Vec<Run>> for ParagraphRuns {
    fn from(mut runs: Vec<Run>) -> Self {
        if runs.len() == 1 && runs[0].text.len() >= 1024 {
            Self::Shared(std::sync::Arc::new(runs.pop().unwrap()))
        } else {
            Self::Inline(runs)
        }
    }
}
impl std::ops::Deref for ParagraphRuns {
    type Target = [Run];
    fn deref(&self) -> &[Run] {
        match self {
            Self::Inline(runs) => runs,
            Self::Shared(run) => std::slice::from_ref(run),
        }
    }
}
impl ParagraphRuns {
    pub(super) fn first_mut(&mut self) -> Option<&mut Run> {
        match self {
            Self::Inline(runs) => runs.first_mut(),
            Self::Shared(run) => Some(std::sync::Arc::make_mut(run)),
        }
    }
}

#[derive(Clone)]
pub enum Block<I = Rc<RefCell<Picture>>> {
    Markup {
        layout: Markup,
        block: Box<Block<I>>,
    },
    Paragraph(ParagraphRuns, f32),
    User(String),
    Answered(Vec<crate::user_message::Answer>),
    CodeHeader(String, String),
    Highlighted(Vec<Run>),
    /// The control under a long settled code block: the number of lines it hides, or 0 once
    /// opened.
    CodeFold(usize),
    CodeEnd,
    /// A thematic break, Markdown's `---`.
    Rule,
    TurnEnd,
    Thought(String),
    Table(std::sync::Arc<[Vec<Run>]>, bool),
    Formula(String),
    Image(I),
    InlineImage {
        path: String,
        alt: String,
    },
    Tool(String),
    Request(String),
    Note(String),
    Notice(arco_proto::NoticeLevel, String),
    Live(String),
}

impl<I> Block<I> {
    pub(crate) fn content(&self) -> &Self {
        match self {
            Self::Markup { block, .. } => block.content(),
            _ => self,
        }
    }
    pub(crate) fn content_mut(&mut self) -> &mut Self {
        match self {
            Self::Markup { block, .. } => block.content_mut(),
            _ => self,
        }
    }
    pub(crate) fn markup(&self) -> Option<&Markup> {
        match self {
            Self::Markup { layout, .. } => Some(layout),
            _ => None,
        }
    }
    pub(crate) fn ensure_markup(&mut self) -> &mut Markup {
        if !matches!(self, Self::Markup { .. }) {
            let block = std::mem::replace(self, Self::CodeEnd);
            *self = Self::Markup {
                layout: Markup::default(),
                block: Box::new(block),
            };
        }
        match self {
            Self::Markup { layout, .. } => layout,
            _ => unreachable!(),
        }
    }
}

struct ListState {
    path: usize,
    next: u64,
    ordered: bool,
}

#[derive(Default)]
struct Structure<'a> {
    path: Vec<Indent>,
    lists: Vec<ListState>,
    markers: Vec<Marker>,
    next: u64,
    unordered: usize,
    capture: Option<&'a mut stream::Capture>,
}

impl Structure<'_> {
    fn wrap<I>(&mut self, block: Block<I>) -> Block<I> {
        if let Some(capture) = &mut self.capture {
            capture.record(&self.path, &block);
        }
        if self.path.is_empty() {
            return block;
        }
        Block::Markup {
            layout: Markup {
                path: self.path.clone(),
                markers: std::mem::take(&mut self.markers),
                ..Default::default()
            },
            block: Box::new(block),
        }
    }
    fn list(&mut self, start: Option<u64>) {
        self.next += 1;
        if start.is_none() {
            self.unordered += 1;
        }
        self.lists.push(ListState {
            path: self.path.len(),
            next: start.unwrap_or(1),
            ordered: start.is_some(),
        });
        self.path.push(Indent::List {
            id: self.next,
            ordered: start.is_some(),
            item: 0,
        });
    }
    fn item(&mut self) {
        let Some(list) = self.lists.last_mut() else {
            return;
        };
        let number = list.next;
        list.next = list.next.saturating_add(1);
        if let Indent::List { item, .. } = &mut self.path[list.path] {
            *item = number;
        }
        self.markers.push(Marker {
            path: list.path,
            kind: if list.ordered {
                MarkerKind::Ordered(number)
            } else {
                MarkerKind::Bullet(self.unordered > 1)
            },
        });
    }
}

/// The file name at the end of an image's path or link.
pub(crate) fn image_name(path: &str) -> &str {
    let path = path.split(['#', '?']).next().unwrap_or(path).trim();
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Whether a label only repeats its image's path or file name: shown above the preview, it
/// would say nothing the picture does not.
fn repeats_image_path(label: &str, path: &str) -> bool {
    let label = label.trim();
    let path = crate::inline_images::decode(path).unwrap_or_else(|| path.to_owned());
    label.is_empty() || image_name(label).eq_ignore_ascii_case(image_name(&path))
}

/// A link to a file on this machine, as the path and the lines it points at as written:
/// `src/a.rs#L24-L27`, `src/a.rs:24-27` and `src/a.rs:24:5` point at `src/a.rs`, lines `24-L27`,
/// `24-27` and `24`; [`lines_text`] shows them alike.
/// Web, mail and in-page links are not files.
pub(crate) fn file_link(target: &str) -> Option<(&str, Option<&str>)> {
    let target = target.trim();
    let target = match target.strip_prefix("file://") {
        Some(path) => {
            let drive = path.as_bytes();
            if drive.len() > 2
                && drive[0] == b'/'
                && drive[1].is_ascii_alphabetic()
                && drive[2] == b':'
            {
                &path[1..]
            } else {
                path
            }
        }
        None => target,
    };
    let web = target.contains("://")
        || ["mailto:", "tel:", "data:"]
            .iter()
            .any(|scheme| target.starts_with(scheme));
    if target.is_empty() || target.starts_with('#') || web {
        return None;
    }
    let (path, lines) = match target.split_once('#') {
        Some((path, fragment)) => (path, fragment_lines(fragment)),
        None => colon_lines(target),
    };
    let scheme = path.split_once(':').is_some_and(|(scheme, _)| {
        scheme.len() > 1
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    (!name.is_empty() && !scheme).then_some((path, lines))
}

/// The file a local link opens, percent-decoded, and the first line it points at.
pub(crate) fn local_file(target: &str) -> Option<(String, Option<u32>)> {
    let (path, lines) = file_link(target)?;
    let path = crate::inline_images::decode(path).unwrap_or_else(|| path.to_owned());
    let line = lines
        .and_then(|lines| lines.split('-').next())
        .and_then(|first| first.parse().ok())
        .filter(|line| *line > 0);
    Some((path, line))
}

/// `L24-L27` is lines `24-L27`, and `L24C3` line `24`.
fn fragment_lines(fragment: &str) -> Option<&str> {
    let lines = fragment.strip_prefix('L')?;
    let end = lines
        .find(|c: char| !c.is_ascii_digit() && c != '-' && c != 'L')
        .unwrap_or(lines.len());
    let lines = &lines[..end];
    let first = lines.split('-').next()?;
    (!first.is_empty() && first.bytes().all(|b| b.is_ascii_digit())).then_some(lines)
}

/// Splits `a.rs:24-27` or `a.rs:24:5` into the path and its lines; a drive letter such as `C:` is
/// part of the path.
fn colon_lines(target: &str) -> (&str, Option<&str>) {
    let numeric = |text: &str| {
        let mut parts = text.splitn(2, '-');
        let digits = |part: Option<&str>| {
            part.is_some_and(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        };
        digits(parts.next()) && parts.next().is_none_or(|end| digits(Some(end)))
    };
    let mut path = target;
    let mut lines = None;
    for _ in 0..2 {
        match path.rsplit_once(':') {
            Some((head, tail)) if numeric(tail) && !head.is_empty() => {
                lines = Some(tail);
                path = head;
            }
            _ => break,
        }
    }
    (path, lines)
}

/// Lines as a file link shows them: `24-L27` reads `24-27`.
pub(crate) fn lines_text(lines: &str) -> String {
    lines.replace('L', "")
}

/// The lines a path-like label names itself, as `a.rs:24-27` does.
pub(crate) fn label_lines(label: &str) -> Option<&str> {
    let label = label.trim();
    if label.contains(char::is_whitespace) {
        return None;
    }
    colon_lines(label.split('#').next().unwrap_or(label)).1
}

/// What a file link shows: a label that is only a path shows the file's name; any other label
/// stays as written.
pub(crate) fn file_link_label<'a>(label: &'a str, path: &'a str) -> &'a str {
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return image_name(path);
    }
    let path_like = !trimmed.contains(char::is_whitespace)
        && (trimmed.contains(['/', '\\']) || trimmed.contains('.'));
    if !path_like {
        return label;
    }
    let (named, _) = colon_lines(trimmed.split('#').next().unwrap_or(trimmed));
    named.rsplit(['/', '\\']).next().unwrap_or(named)
}

pub(crate) fn block_gap<I>(previous: &Block<I>, current: &Block<I>) -> f32 {
    if let Some(markup) = current.markup()
        && let Some(marker) = markup.markers.last()
        && let Some(Indent::List { id, .. }) = markup.path.get(marker.path)
    {
        if previous.markup().is_some_and(|previous| {
            previous
                .path
                .iter()
                .any(|entry| matches!(entry, Indent::List { id: previous, .. } if previous == id))
        }) {
            return 4.;
        }
        if previous.markup().is_some_and(|previous| {
            previous
                .path
                .iter()
                .any(|entry| matches!(entry, Indent::List { .. }))
                && markup.path.len() > previous.path.len()
                && markup.path.starts_with(&previous.path)
        }) {
            return 4.;
        }
    }
    let margin = |block: &Block<I>, top| match block.content() {
        Block::Paragraph(runs, _) if runs.iter().any(|run| run.heading) => {
            if top {
                20.
            } else {
                8.
            }
        }
        Block::Highlighted(_) | Block::CodeFold(_) => 0.,
        // The original's `hr { margin: 1rem 0 }`.
        Block::Rule => 16.,
        Block::CodeHeader(..) => {
            if top {
                10.4
            } else {
                0.
            }
        }
        Block::CodeEnd => {
            if top {
                0.
            } else {
                10.4
            }
        }
        Block::Table(..) => block
            .markup()
            .and_then(|layout| layout.table.as_ref())
            .map_or(0., |table| {
                if if top {
                    table.is_first()
                } else {
                    table.is_last()
                } {
                    10.4
                } else {
                    0.
                }
            }),
        _ => 10.4,
    };
    f32::max(margin(previous, false), margin(current, true))
}

fn list_prefix(text: &str) -> Option<&str> {
    let text = text.trim_start();
    if matches!(text.as_bytes().first(), Some(b'-' | b'+' | b'*')) {
        let rest = &text[1..];
        return (rest.is_empty() || rest.chars().next().is_some_and(char::is_whitespace))
            .then_some(rest.trim_start());
    }
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let rest = &text[digits..];
    if !matches!(rest.as_bytes().first(), Some(b'.' | b')')) {
        return None;
    }
    let rest = &rest[1..];
    (rest.is_empty() || rest.chars().next().is_some_and(char::is_whitespace))
        .then_some(rest.trim_start())
}

pub(crate) fn container_prefix(text: &str) -> bool {
    text.trim_start().starts_with('>') || list_prefix(text).is_some()
}

pub(crate) fn container_blank(mut text: &str) -> bool {
    text = text.trim();
    while let Some(rest) = text.strip_prefix('>') {
        text = rest.trim_start();
    }
    text.is_empty() || list_prefix(text).is_some_and(str::is_empty)
}

pub(crate) fn container_fence(mut text: &str) -> Option<(u8, usize, bool)> {
    text = text.trim_start();
    while let Some(rest) = text.strip_prefix('>') {
        text = rest.trim_start();
    }
    text = list_prefix(text).unwrap_or(text);
    let kind = *text
        .as_bytes()
        .first()
        .filter(|&&kind| kind == b'`' || kind == b'~')?;
    let count = text.bytes().take_while(|byte| *byte == kind).count();
    (count >= 3).then(|| (kind, count, text[count..].trim().is_empty()))
}

fn settle_markup<I>(blocks: &mut [Block<I>]) {
    for index in 0..blocks.len() {
        let before = index
            .checked_sub(1)
            .map(|previous| block_gap(&blocks[previous], &blocks[index]));
        let continuing = index
            .checked_sub(1)
            .and_then(|previous| blocks[previous].markup())
            .zip(blocks[index].markup())
            .map_or(0, |(previous, current)| {
                previous
                    .path
                    .iter()
                    .zip(&current.path)
                    .take_while(|(a, b)| a == b)
                    .count()
            });
        let quotes_continue = blocks[index].markup().is_some_and(|layout| {
            layout.path[..continuing]
                .iter()
                .any(|entry| matches!(entry, Indent::Quote { .. }))
        });
        if let Block::Markup { layout, .. } = &mut blocks[index] {
            layout.continuing = continuing;
            layout.before = layout.before.or(before);
            if quotes_continue {
                layout.inner_before = before.unwrap_or(0.);
                layout.before = Some(0.);
            }
        }
    }
}

pub enum Picture {
    Encoded { mime: String, data: String },
    Still(Bitmap),
    Playing(Box<AnimatedGif>, Instant),
    Loading(image_worker::Pending, Option<Bitmap>),
    Invalid,
}

impl Picture {
    pub(crate) fn memory_usage(&self) -> usize {
        match self {
            Self::Encoded { data, .. } => data.capacity(),
            Self::Still(bitmap) => {
                let (w, h) = bitmap.size();
                w as usize * h as usize * 4
            }
            Self::Playing(gif, _) => gif.memory_usage(),
            Self::Loading(pending, previous) => {
                let previous_bytes = previous.as_ref().map_or(0, |bitmap| {
                    let (w, h) = bitmap.size();
                    w as usize * h as usize * 4
                });
                pending.memory_usage().saturating_add(previous_bytes)
            }
            Self::Invalid => 0,
        }
    }
    pub(crate) fn loading(&self) -> bool {
        matches!(self, Self::Encoded { .. } | Self::Loading(_, None))
    }
    /// How soon to look at a loading picture again: the decoder wakes the window when it
    /// finishes, so only a picture it turned away while busy needs to try again.
    pub(crate) fn retry(&self) -> Option<Duration> {
        matches!(self, Self::Encoded { .. }).then_some(Duration::from_millis(50))
    }
    pub fn frame(
        &mut self,
        now: Instant,
        waker: cpui::Waker,
    ) -> Option<(Bitmap, Option<Duration>)> {
        if matches!(self, Self::Encoded { .. }) {
            let Self::Encoded { mime, data } = std::mem::replace(self, Self::Invalid) else {
                unreachable!()
            };
            if data.len() > 32 * 1024 * 1024 {
                return None;
            }
            *self = match image_worker::submit(image_worker::Work::Decode { mime, data }, waker) {
                Ok(pending) => Self::Loading(pending, None),
                Err(image_worker::Rejected::Busy(image_worker::Work::Decode { mime, data })) => {
                    Self::Encoded { mime, data }
                }
                _ => Self::Invalid,
            };
            return None;
        }
        if let Self::Loading(pending, _) = self {
            match pending.take() {
                image_worker::Poll::Waiting => {}
                image_worker::Poll::Ready(image) => {
                    *self = match image {
                        Some(image_worker::Decoded::Still(bitmap)) => Self::Still(bitmap),
                        Some(image_worker::Decoded::Playing(gif)) => {
                            let next = now + gif.delay().unwrap_or_default();
                            Self::Playing(gif, next)
                        }
                        None => Self::Invalid,
                    };
                }
            }
        }
        if matches!(self, Self::Playing(gif, next) if gif.delay().is_some() && now >= *next) {
            let Self::Playing(gif, next) = std::mem::replace(self, Self::Invalid) else {
                unreachable!()
            };
            let bitmap = gif.bitmap().clone();
            *self = match image_worker::submit(image_worker::Work::Advance(gif), waker) {
                Ok(pending) => Self::Loading(pending, Some(bitmap)),
                Err(image_worker::Rejected::Busy(image_worker::Work::Advance(gif))) => {
                    Self::Playing(gif, next)
                }
                _ => Self::Invalid,
            };
        }
        match self {
            Self::Still(bitmap) => Some((bitmap.clone(), None)),
            Self::Playing(gif, next) => Some((
                gif.bitmap().clone(),
                gif.delay().map(|_| {
                    next.saturating_duration_since(now)
                        .max(Duration::from_millis(16))
                }),
            )),
            Self::Loading(_, Some(bitmap)) => Some((bitmap.clone(), None)),
            _ => None,
        }
    }
}

pub(crate) type PreparedBlock = Block<(String, String)>;

pub fn blocks(kind: ItemKind) -> Vec<Block> {
    prepare(kind).into_iter().map(localize).collect()
}

pub(crate) fn localize(block: PreparedBlock) -> Block {
    match block {
        Block::Markup { layout, block } => Block::Markup {
            layout,
            block: Box::new(localize(*block)),
        },
        Block::Image((mime, data)) => {
            Block::Image(Rc::new(RefCell::new(Picture::Encoded { mime, data })))
        }
        Block::Paragraph(runs, size) => Block::Paragraph(runs, size),
        Block::User(text) => Block::User(text),
        Block::Answered(rows) => Block::Answered(rows),
        Block::CodeHeader(language, text) => Block::CodeHeader(language, text),
        Block::Highlighted(runs) => Block::Highlighted(runs),
        Block::CodeFold(hidden) => Block::CodeFold(hidden),
        Block::CodeEnd => Block::CodeEnd,
        Block::Rule => Block::Rule,
        Block::TurnEnd => Block::TurnEnd,
        Block::Thought(text) => Block::Thought(text),
        Block::Table(cells, header) => Block::Table(cells, header),
        Block::Formula(text) => Block::Formula(text),
        Block::InlineImage { path, alt } => Block::InlineImage { path, alt },
        Block::Tool(text) => Block::Tool(text),
        Block::Request(text) => Block::Request(text),
        Block::Note(text) => Block::Note(text),
        Block::Notice(level, text) => Block::Notice(level, text),
        Block::Live(text) => Block::Live(text),
    }
}

/// A settled code block longer than this many lines folds...
pub(crate) const CODE_FOLD: usize = 20;
/// ...to its first this many lines, as a long user message folds.
pub(crate) const CODE_SHOWN: usize = 12;

/// `block` with the container layout of `beside`, a line of the same code block, without its
/// list markers or leading margin.
fn beside<I>(source: &Block<I>, block: Block<I>) -> Block<I> {
    match source.markup() {
        Some(layout) => Block::Markup {
            layout: Markup {
                markers: Vec::new(),
                before: None,
                ..layout.clone()
            },
            block: Box::new(block),
        },
        None => block,
    }
}

/// Fold in a single forward pass. The ordinal counts every fence, including short ones,
/// so expanding one fence never changes the identity of a later one.
pub(crate) fn fold_code<I>(blocks: &mut Vec<Block<I>>, open: impl Fn(usize) -> bool) {
    if blocks.len() <= CODE_FOLD + 1 {
        return;
    }
    let mut ordinal = 0;
    let mut at = 0;
    while at < blocks.len() {
        if !matches!(blocks[at].content(), Block::CodeHeader(..)) {
            at += 1;
            continue;
        }
        let lines = code_lines(&blocks[at + 1..]);
        if lines > CODE_FOLD {
            break;
        }
        at += lines + 1;
        ordinal += 1;
    }
    if at == blocks.len() {
        return;
    }

    // Leave short answers untouched and move the remaining suffix at most once.
    let mut tail = blocks.split_off(at).into_iter();
    while let Some(block) = tail.next() {
        let header = matches!(block.content(), Block::CodeHeader(..));
        blocks.push(block);
        if !header {
            continue;
        }
        let lines = code_lines(tail.as_slice());
        let index = ordinal;
        ordinal += 1;
        if lines <= CODE_FOLD {
            blocks.extend(tail.by_ref().take(lines));
            continue;
        }
        let shown = if open(index) { lines } else { CODE_SHOWN };
        let hidden = lines - shown;
        let anchor = if hidden == 0 { shown - 1 } else { shown };
        let control = beside(&tail.as_slice()[anchor], Block::CodeFold(hidden));
        blocks.extend(tail.by_ref().take(shown));
        if hidden != 0 {
            tail.nth(hidden - 1);
        }
        blocks.push(control);
    }
}

fn code_lines<I>(blocks: &[Block<I>]) -> usize {
    blocks
        .iter()
        .take_while(|block| matches!(block.content(), Block::Highlighted(_)))
        .count()
}

/// Opens or folds the code block whose control is `blocks[fold]` again, highlighting its lines
/// anew from the header's text when opening. Returns the header's index.
pub(crate) fn toggle_code<I>(blocks: &mut Vec<Block<I>>, fold: usize) -> Option<usize> {
    let Block::CodeFold(hidden) = blocks.get(fold)?.content() else {
        return None;
    };
    let hidden = *hidden;
    let header = blocks[..fold]
        .iter()
        .rposition(|block| matches!(block.content(), Block::CodeHeader(..)))?;
    if hidden == 0 {
        let lines = fold - header - 1;
        let first_hidden = header + 1 + CODE_SHOWN;
        let control = beside(
            &blocks[first_hidden],
            Block::CodeFold(lines.saturating_sub(CODE_SHOWN)),
        );
        blocks.splice(first_hidden..=fold, [control]);
    } else {
        let Block::CodeHeader(language, text) = blocks[header].content() else {
            return None;
        };
        let mut lines = crate::syntax::Code::new(language).lines_as::<I>(text);
        for line in &mut lines {
            *line = beside(&blocks[fold], std::mem::replace(line, Block::CodeEnd));
        }
        lines.push(beside(&blocks[fold], Block::CodeFold(0)));
        blocks.splice(header + 1..=fold, lines);
    }
    Some(header)
}

pub(crate) fn prepare_answer(text: &str) -> Vec<PreparedBlock> {
    markdown_impl(text, false, None).0
}

pub(crate) fn prepare(kind: ItemKind) -> Vec<PreparedBlock> {
    match kind {
        ItemKind::AgentMessage { text, .. } => prepare_answer(&text),
        ItemKind::UserMessage { mut content } => {
            let mut context = None;
            if let Some(ContentBlock::Text { text }) = content.first_mut()
                && let Some((quotes, body)) = arco_proto::conversation::split_handoff(text)
            {
                context = Some(Block::Note(format!("Handoff · quoted history\n{quotes}")));
                *text = body.to_owned();
                if text.is_empty() {
                    content.remove(0);
                }
            }
            content.sort_by_key(|part| match part {
                ContentBlock::Image { .. } => 0,
                ContentBlock::File { .. } => 1,
                ContentBlock::Text { .. } => 2,
            });
            context
                .into_iter()
                .chain(content.into_iter().map(|part| match part {
                    ContentBlock::Text { text } => match crate::user_message::answers(&text) {
                        Some(rows) => Block::Answered(rows),
                        None => Block::User(text),
                    },
                    ContentBlock::Image {
                        mime_type,
                        data,
                        uri,
                    } => {
                        let encoded = data.or_else(|| {
                            uri.as_deref().and_then(|value| {
                                let (header, bytes) = value.split_once(',')?;
                                (header == format!("data:{mime_type};base64"))
                                    .then(|| bytes.to_owned())
                            })
                        });
                        match (encoded, uri) {
                            (Some(data), _) => Block::Image((mime_type, data)),
                            // A picture saved on disk previews as an answer's local image does:
                            // read from the conversation's folder, else named by a link.
                            (None, Some(uri)) if crate::inline_images::candidate(&uri) => {
                                Block::InlineImage {
                                    path: uri,
                                    alt: String::new(),
                                }
                            }
                            (None, _) => Block::Note("Image attachment unavailable".into()),
                        }
                    }
                    ContentBlock::File { name, path } => {
                        Block::Note(name.filter(|name| !name.trim().is_empty()).unwrap_or_else(
                            || {
                                let path = path.trim_end_matches(['/', '\\']);
                                path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned()
                            },
                        ))
                    }
                }))
                .collect()
        }
        ItemKind::ToolCall(call) => vec![Block::Tool(call.title)],
        ItemKind::Reasoning { text, .. } => vec![Block::Thought(text)],
        ItemKind::Notice { level, text, .. } => vec![Block::Notice(level, text)],
        ItemKind::Request(req) => {
            if req.resolution.is_some() {
                vec![Block::Note(req.title)]
            } else {
                Vec::new()
            }
        }
        ItemKind::Plan { entries } => entries
            .into_iter()
            .map(|entry| {
                let mark = match entry.status {
                    arco_proto::PlanStatus::Pending => '○',
                    arco_proto::PlanStatus::InProgress => '●',
                    arco_proto::PlanStatus::Completed => '✓',
                };
                Block::Note(format!("{mark} {}", entry.content))
            })
            .collect(),
        ItemKind::TurnEnd { .. } => vec![Block::TurnEnd],
    }
}

/// A settled request as the timeline keeps it: its title and what the user chose, answered or
/// that it was cancelled.
pub(crate) fn resolved_request(request: &arco_proto::InteractionRequest) -> String {
    use crate::assets::t;
    use arco_proto::{RequestBody, RequestResolution};
    let outcome = match &request.resolution {
        None => return request.title.clone(),
        Some(RequestResolution::Cancelled) => t("request.cancelled").to_owned(),
        Some(RequestResolution::Answered { answers }) => {
            let answers = answers
                .values()
                .flatten()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            if answers.is_empty() {
                t("request.answered").to_owned()
            } else {
                format!("{}: {answers}", t("request.answered"))
            }
        }
        Some(RequestResolution::Selected { option_id }) => {
            let label = match &request.body {
                RequestBody::Permission { options } => options
                    .iter()
                    .find(|option| &option.id == option_id)
                    .map(|option| option.label.as_str()),
                RequestBody::Questions { .. } => None,
            };
            t("request.chosen").replace("{label}", label.unwrap_or(option_id.as_str()))
        }
    };
    format!("{} · {outcome}", request.title)
}

pub fn markdown(text: &str) -> Vec<Block> {
    markdown_impl(text, false, None).0
}

pub(crate) fn markdown_with_ranges(text: &str) -> (Vec<Block>, Vec<(u32, u32)>) {
    markdown_impl(text, true, None)
}

pub(crate) fn markdown_stream(text: &str) -> (Vec<Block>, stream::Capture) {
    let mut capture = stream::Capture::default();
    let mut blocks = markdown_impl(text, false, Some(&mut capture)).0;
    if capture.open_code()
        && blocks
            .last()
            .is_some_and(|block| matches!(block.content(), Block::CodeEnd))
    {
        blocks.pop();
    }
    capture.seed_tail(text, &blocks);
    (blocks, capture)
}

fn markdown_impl<I>(
    text: &str,
    review: bool,
    capture: Option<&mut stream::Capture>,
) -> (Vec<Block<I>>, Vec<(u32, u32)>) {
    let mut out = Vec::new();
    let mut structure = Structure {
        capture,
        ..Default::default()
    };
    let mut table_start = None;
    let mut table_ranges = Vec::new();
    let mut ranges = Vec::new();
    let line_starts: Vec<_> = if review {
        std::iter::once(0)
            .chain(text.match_indices('\n').map(|(index, _)| index + 1))
            .collect()
    } else {
        Vec::new()
    };
    let mut depth = 0usize;
    let mut source = 0..0;
    let mut pending_source = None::<usize>;
    let mut runs = Vec::new();
    let mut size = crate::typography::BODY;
    let (mut bold, mut italic, mut code) = (false, false, false);
    let mut strike = false;
    let mut link = None;
    let mut link_start = 0;
    let mut heading = false;
    let mut syntax = crate::syntax::Code::new("");
    let mut code_header = None;
    let mut cells = Vec::new();
    let mut header = false;
    let mut image = None::<(String, String, Run)>;
    // Inside an HTML comment, which says nothing to the reader, such as `<!-- next: ... -->`.
    let mut comment = false;
    let mut previews = Vec::<(String, String)>::new();
    let flush = |runs: &mut Vec<Run>,
                 out: &mut Vec<Block<I>>,
                 size,
                 previews: &mut Vec<(String, String)>,
                 structure: &mut Structure| {
        // A list item that holds only an image puts its marker beside the preview.
        if !runs.is_empty() || (!structure.markers.is_empty() && previews.is_empty()) {
            out.push(structure.wrap(Block::Paragraph(std::mem::take(runs).into(), size)));
        }
        let mut seen = std::collections::HashSet::new();
        for (path, alt) in std::mem::take(previews) {
            if seen.insert(path.clone()) {
                out.push(structure.wrap(Block::InlineImage { path, alt }));
            }
        }
    };
    for (event, offset) in Parser::new_ext(
        text,
        Options::ENABLE_TABLES
            | Options::ENABLE_MATH
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TASKLISTS,
    )
    .into_offset_iter()
    {
        if let Some(capture) = &mut structure.capture {
            capture.event(&event, &offset);
        }
        if depth == 0 {
            source = offset.clone();
        }
        match &event {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
        let before = out.len();
        match event {
            Event::Start(Tag::Image { dest_url, .. }) => {
                image = Some((
                    dest_url.into_string(),
                    String::new(),
                    Run {
                        bold,
                        italic,
                        code,
                        strike,
                        heading,
                        link: link.clone(),
                        ..Default::default()
                    },
                ));
            }
            Event::End(TagEnd::Image) => {
                if let Some((path, alt, mut caption)) = image.take() {
                    let label = if alt.is_empty() {
                        path.clone()
                    } else {
                        alt.clone()
                    };
                    let local = crate::inline_images::candidate(&path);
                    bold = caption.bold;
                    italic = caption.italic;
                    strike = caption.strike;
                    heading = caption.heading;
                    link = caption.link.clone();
                    // A preview whose label only repeats its path shows without the label.
                    if !local || !repeats_image_path(&alt, &path) {
                        caption.text = if local { label } else { format!("[{label}]") };
                        // A web image is not fetched; its caption opens it in the browser.
                        let web = ["http://", "https://"].iter().any(|scheme| {
                            path.get(..scheme.len())
                                .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
                        });
                        caption.link = caption
                            .link
                            .or_else(|| (local || web).then(|| path.clone()));
                        runs.push(caption);
                    }
                    if local {
                        previews.push((path, alt));
                    }
                }
            }
            Event::Text(text) | Event::Code(text) | Event::Html(text) | Event::InlineHtml(text)
                if image.is_some() =>
            {
                image.as_mut().unwrap().1.push_str(&text)
            }
            Event::SoftBreak | Event::HardBreak if image.is_some() => {
                image.as_mut().unwrap().1.push('\n')
            }
            Event::Start(Tag::Heading { level, .. }) => {
                size = crate::typography::heading_size(level as u8);
                heading = true;
            }
            Event::Start(Tag::Strong) => bold = true,
            Event::End(TagEnd::Strong) => bold = false,
            Event::Start(Tag::Emphasis) => italic = true,
            Event::End(TagEnd::Emphasis) => italic = false,
            Event::Start(Tag::Strikethrough) => strike = true,
            Event::End(TagEnd::Strikethrough) => strike = false,
            Event::Start(Tag::Link { dest_url, .. }) => {
                link = Some(dest_url.into_string());
                link_start = runs.len();
            }
            Event::End(TagEnd::Link) => {
                if let Some(path) = link
                    .take()
                    .filter(|path| crate::inline_images::candidate(path))
                {
                    let start = link_start.min(runs.len());
                    let label: String = runs[start..].iter().map(|run| run.text.as_str()).collect();
                    if repeats_image_path(&label, &path) {
                        runs.truncate(start);
                    }
                    previews.push((path, label));
                }
            }
            Event::Start(Tag::List(start)) => {
                if !runs.is_empty() || !previews.is_empty() {
                    flush(&mut runs, &mut out, size, &mut previews, &mut structure);
                }
                structure.list(start);
                if let Some(capture) = &mut structure.capture {
                    capture.enter_list(structure.next, text, offset.start, start);
                }
            }
            Event::End(TagEnd::List(_)) => {
                flush(&mut runs, &mut out, size, &mut previews, &mut structure);
                if let Some(list) = structure.lists.pop() {
                    if !list.ordered {
                        structure.unordered = structure.unordered.saturating_sub(1);
                    }
                    structure.path.truncate(list.path);
                }
                structure.markers.clear();
                if let Some(capture) = &mut structure.capture {
                    capture.leave();
                }
            }
            Event::Start(Tag::Item) => structure.item(),
            Event::Start(Tag::BlockQuote(_)) => {
                if !runs.is_empty() || !previews.is_empty() {
                    flush(&mut runs, &mut out, size, &mut previews, &mut structure);
                }
                structure.next += 1;
                structure.path.push(Indent::Quote { id: structure.next });
                if let Some(capture) = &mut structure.capture {
                    capture.enter_quote(structure.next, text, offset.start);
                }
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                flush(&mut runs, &mut out, size, &mut previews, &mut structure);
                structure.path.pop();
                if let Some(capture) = &mut structure.capture {
                    capture.leave();
                }
            }
            Event::Start(Tag::Table(align)) => {
                if !runs.is_empty() || !previews.is_empty() {
                    flush(&mut runs, &mut out, size, &mut previews, &mut structure);
                }
                table_start = Some((out.len(), align));
                if let Some(capture) = &mut structure.capture {
                    capture.table(text, offset.start);
                }
            }
            Event::End(TagEnd::Table) => {
                if let Some((start, align)) = table_start.take() {
                    table_ranges.push((start..out.len(), align));
                }
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                if !runs.is_empty() || !previews.is_empty() {
                    flush(&mut runs, &mut out, size, &mut previews, &mut structure);
                }
                code = true;
                let language = match kind {
                    pulldown_cmark::CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("").to_owned()
                    }
                    _ => String::new(),
                };
                syntax = crate::syntax::Code::new(&language);
                if let Some(capture) = &mut structure.capture {
                    capture.code(text, offset.start, &language);
                }
                code_header = Some(out.len());
                out.push(structure.wrap(Block::CodeHeader(language, String::new())));
            }
            Event::End(TagEnd::CodeBlock) => {
                code = false;
                if let Some(capture) = &mut structure.capture {
                    capture.end_code(text, &offset);
                }
                out.push(structure.wrap(Block::CodeEnd));
            }
            Event::Start(Tag::TableHead) => header = true,
            Event::End(TagEnd::TableCell) => cells.push(std::mem::take(&mut runs)),
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                out.push(structure.wrap(Block::Table(std::mem::take(&mut cells).into(), header)));
                flush(&mut runs, &mut out, size, &mut previews, &mut structure);
                header = false;
            }
            Event::End(TagEnd::Heading(_) | TagEnd::Paragraph | TagEnd::Item) => {
                if review
                    && matches!(event, Event::End(TagEnd::Paragraph))
                    && structure.path.is_empty()
                    && runs.iter().any(|r| r.text == "\n")
                {
                    outline::compact(&mut runs);
                } else if !review
                    && matches!(event, Event::End(TagEnd::Paragraph))
                    && previews.is_empty()
                    && !heading
                {
                    outline::paragraph(
                        &mut runs,
                        size,
                        &mut out,
                        &mut structure,
                        &mut table_ranges,
                    );
                }
                flush(&mut runs, &mut out, size, &mut previews, &mut structure);
                size = crate::typography::BODY;
                bold = false;
                heading = false;
            }
            Event::Text(s) if code => {
                if let Some(Block::CodeHeader(_, text)) = code_header
                    .and_then(|i| out.get_mut(i))
                    .map(Block::content_mut)
                {
                    text.push_str(&s);
                }
                out.extend(
                    syntax
                        .lines_as(&s)
                        .into_iter()
                        .map(|block| structure.wrap(block)),
                );
            }
            Event::Code(s) => runs.push(Run {
                text: s.into_string(),
                code: true,
                bold,
                italic,
                strike,
                heading,
                link: link.clone(),
                ..Default::default()
            }),
            Event::Html(s) | Event::InlineHtml(s)
                if comment || s.trim_start().starts_with("<!--") =>
            {
                comment = !s.contains("-->");
            }
            Event::Text(s) | Event::Html(s) | Event::InlineHtml(s) => runs.push(Run {
                text: s.into_string(),
                bold,
                italic,
                code: false,
                strike,
                heading,
                link: link.clone(),
                ..Default::default()
            }),
            Event::SoftBreak | Event::HardBreak => runs.push(Run {
                text: "\n".into(),
                bold,
                italic,
                strike,
                heading,
                link: link.clone(),
                ..Default::default()
            }),
            Event::InlineMath(s) => runs.push(Run {
                text: s.into_string(),
                math: true,
                ..Default::default()
            }),
            Event::DisplayMath(s) => {
                if !runs.is_empty() || !previews.is_empty() {
                    flush(&mut runs, &mut out, size, &mut previews, &mut structure);
                }
                out.push(structure.wrap(Block::Formula(s.into_string())));
            }
            Event::Rule => {
                if !runs.is_empty() || !previews.is_empty() {
                    flush(&mut runs, &mut out, size, &mut previews, &mut structure);
                }
                out.push(structure.wrap(Block::Rule));
            }
            Event::TaskListMarker(done) => {
                if let Some(marker) = structure.markers.last_mut() {
                    marker.kind = MarkerKind::Task(done);
                }
            }
            _ => {}
        }
        if review {
            let start = source.start.min(pending_source.unwrap_or(source.start));
            let lines = (
                line_starts.partition_point(|&at| at <= start) as u32,
                line_starts.partition_point(|&at| at <= source.end.saturating_sub(1)) as u32,
            );
            ranges.resize(out.len(), lines);
            if out.len() > before || (runs.is_empty() && previews.is_empty()) {
                pending_source = None;
            }
            if !runs.is_empty() || !previews.is_empty() {
                pending_source.get_or_insert(source.start);
            }
        }
    }
    flush(&mut runs, &mut out, size, &mut previews, &mut structure);
    if review {
        let start = source.start.min(pending_source.unwrap_or(source.start));
        ranges.resize(
            out.len(),
            (
                line_starts.partition_point(|&at| at <= start) as u32,
                line_starts.partition_point(|&at| at <= source.end.saturating_sub(1)) as u32,
            ),
        );
    }
    crate::document_table::attach(&mut out, &table_ranges);
    settle_markup(&mut out);
    (out, ranges)
}

#[cfg(test)]
mod markdown_review_tests {
    use super::*;

    #[test]
    fn prepared_blocks_are_send_and_localize_images_without_decoding_or_changing_order() {
        fn is_send<T: Send>() {}
        is_send::<PreparedBlock>();
        let prepared = prepare(ItemKind::UserMessage {
            content: vec![
                ContentBlock::Text {
                    text: "Message after the image".into(),
                },
                ContentBlock::Image {
                    mime_type: "image/png".into(),
                    data: Some("encoded".into()),
                    uri: None,
                },
                ContentBlock::File {
                    path: "file.txt".into(),
                    name: None,
                },
            ],
        });
        let localized: Vec<_> = prepared.into_iter().map(localize).collect();
        let Block::Image(image) = &localized[0] else {
            panic!("Image must keep the original first slot")
        };
        assert!(
            matches!(&*image.borrow(), Picture::Encoded { mime, data } if mime == "image/png" && data == "encoded")
        );
        assert!(matches!(&localized[1], Block::Note(name) if name == "file.txt"));
        assert!(matches!(&localized[2], Block::User(text) if text == "Message after the image"));
        for text in [
            "# Title\n\n**text** and $x$",
            "| a | b |\n|---|---|\n| 1 | 2 |",
            "```rust\nlet n = 1;\n```",
        ] {
            let prepared = prepare(ItemKind::AgentMessage {
                text: text.into(),
                streaming: false,
            });
            let localized: Vec<_> = prepared.into_iter().map(localize).collect();
            assert_eq!(
                localized.iter().map(signature).collect::<Vec<_>>(),
                markdown(text).iter().map(signature).collect::<Vec<_>>()
            );
        }
    }

    fn signature(block: &Block) -> String {
        if let Block::Markup { layout, block } = block {
            return format!(
                "markup:{:?}:{:?}:{}",
                layout.path,
                layout.markers,
                signature(block)
            );
        }
        let runs = |runs: &[Run]| {
            runs.iter()
                .map(|run| {
                    format!(
                        "{}:{:?}:{}:{}:{}:{}:{}:{:?}:{}",
                        run.text,
                        run.link,
                        run.bold,
                        run.italic,
                        run.code,
                        run.math,
                        run.strike,
                        run.role,
                        run.heading
                    )
                })
                .collect::<Vec<_>>()
                .join("|")
        };
        match block {
            Block::Paragraph(text, size) => format!("paragraph:{size}:{}", runs(text)),
            Block::CodeHeader(language, text) => format!("code:{language}:{text}"),
            Block::Highlighted(text) => format!("highlight:{}", runs(text)),
            Block::CodeEnd => "code-end".into(),
            Block::Table(cells, header) => format!(
                "table:{header}:{}",
                cells
                    .iter()
                    .map(|cell| runs(cell))
                    .collect::<Vec<_>>()
                    .join("/")
            ),
            Block::InlineImage { path, alt } => format!("image:{path}:{alt}"),
            Block::Formula(text) => format!("math:{text}"),
            Block::CodeFold(hidden) => format!("code-fold:{hidden}"),
            Block::Rule => "rule".into(),
            _ => panic!("unexpected Markdown block"),
        }
    }

    #[test]
    fn long_settled_code_folds_to_its_first_lines_and_reopens_with_identical_lines_in_lists() {
        for indent in ["", "- "] {
            let code: String = (1..=25)
                .map(|n| {
                    format!(
                        "{}  let line_{n} = {n};\n",
                        if indent.is_empty() { "" } else { "  " }
                    )
                })
                .collect();
            let source = format!(
                "{indent}```rust\n{code}{}```\n\n---\n\nAfter",
                if indent.is_empty() { "" } else { "  " }
            );
            let mut blocks = markdown(&source);
            let whole: Vec<String> = blocks.iter().map(signature).collect();
            assert_eq!(whole.iter().filter(|s| s.contains("rule")).count(), 1);
            let header = whole.iter().position(|s| s.contains("code:rust")).unwrap();
            fold_code(&mut blocks, |_| false);
            let fold = header + 1 + CODE_SHOWN;
            assert!(matches!(blocks[fold].content(), Block::CodeFold(13)));
            assert!(matches!(blocks[fold + 1].content(), Block::CodeEnd));
            assert_eq!(blocks.len(), whole.len() - 13 + 1);
            // The control keeps the container indentation but no list marker of its own.
            if let Some(layout) = blocks[fold].markup() {
                assert_eq!(layout.path, blocks[fold - 1].markup().unwrap().path);
                assert!(layout.markers.is_empty() && layout.before.is_none());
            } else {
                assert!(indent.is_empty());
            }
            assert_eq!(toggle_code(&mut blocks, fold), Some(header));
            let opened: Vec<String> = blocks.iter().map(signature).collect();
            let end = header + 1 + 25;
            assert_eq!(
                opened[..end],
                whole[..end],
                "Opening restores the very same lines"
            );
            assert!(matches!(blocks[end].content(), Block::CodeFold(0)));
            assert_eq!(opened[end + 1..], whole[end..]);
            assert_eq!(toggle_code(&mut blocks, end), Some(header));
            assert!(matches!(blocks[fold].content(), Block::CodeFold(13)));
            // An opened block keeps its control to fold it again.
            let mut reopened = markdown(&source);
            fold_code(&mut reopened, |ordinal| ordinal == 0);
            assert!(matches!(reopened[end].content(), Block::CodeFold(0)));
        }
        let mut short = markdown(&format!("```\n{}```\n", "line\n".repeat(CODE_FOLD)));
        let before = short.len();
        fold_code(&mut short, |_| false);
        assert_eq!(short.len(), before, "A block of 20 lines stays whole");
    }

    #[test]
    fn many_fences_keep_source_order_and_stable_indices_after_folding() {
        let mut blocks: Vec<Block> = vec![Block::Rule];
        let mut expected = Vec::new();
        for index in 0..512 {
            let lines = if index % 3 == 0 {
                CODE_FOLD
            } else {
                CODE_FOLD + 7
            };
            blocks.push(Block::CodeHeader(String::new(), index.to_string()));
            blocks.extend((0..lines).map(|_| Block::Highlighted(Vec::new())));
            blocks.push(Block::CodeEnd);
            if lines > CODE_FOLD {
                expected.push(if index % 2 == 0 {
                    0
                } else {
                    lines - CODE_SHOWN
                });
            }
        }
        fold_code(&mut blocks, |index| index % 2 == 0);
        let controls: Vec<_> = blocks
            .iter()
            .filter_map(|block| match block {
                Block::CodeFold(hidden) => Some(*hidden),
                _ => None,
            })
            .collect();
        assert_eq!(controls, expected);
        assert!(matches!(blocks.first(), Some(Block::Rule)));
        assert_eq!(
            blocks
                .iter()
                .filter(|b| matches!(b, Block::CodeEnd))
                .count(),
            512
        );
        for (index, title) in blocks
            .iter()
            .filter_map(|block| match block {
                Block::CodeHeader(_, title) => Some(title),
                _ => None,
            })
            .enumerate()
        {
            assert_eq!(title, &index.to_string());
        }
    }

    fn paragraph(block: &Block) -> String {
        let Block::Paragraph(runs, _) = block.content() else {
            panic!("Expected paragraph")
        };
        runs.iter().map(|run| run.text.as_str()).collect()
    }

    #[test]
    fn ordered_nested_and_task_lists_keep_structure_outside_selectable_body_bytes() {
        let blocks = markdown(
            "100. First ordered\n101. Second ordered\n     - Nested bullet\n       - Deep bullet\n\n- [ ] Pending\n- [x] Done\n",
        );
        assert_eq!(
            blocks.iter().map(paragraph).collect::<Vec<_>>(),
            [
                "First ordered",
                "Second ordered",
                "Nested bullet",
                "Deep bullet",
                "Pending",
                "Done"
            ]
        );
        let markers: Vec<_> = blocks
            .iter()
            .map(|block| block.markup().unwrap().markers.last().unwrap().kind)
            .collect();
        assert_eq!(
            markers,
            [
                MarkerKind::Ordered(100),
                MarkerKind::Ordered(101),
                MarkerKind::Bullet(false),
                MarkerKind::Bullet(true),
                MarkerKind::Task(false),
                MarkerKind::Task(true)
            ]
        );
        assert_eq!(blocks[2].markup().unwrap().path.len(), 2);
        assert_eq!(blocks[3].markup().unwrap().path.len(), 3);
        assert_eq!(block_gap(&blocks[0], &blocks[1]), 4.);
        assert_eq!(block_gap(&blocks[1], &blocks[2]), 4.);
        assert_eq!(block_gap(&blocks[3], &blocks[4]), 10.4);

        let blocks = markdown("1. > List then quote\n\n> 1. Quote then list\n");
        assert_eq!(blocks.len(), 2);
        assert!(matches!(
            &blocks[0].markup().unwrap().path[..],
            [Indent::List { .. }, Indent::Quote { .. }]
        ));
        assert!(matches!(
            &blocks[1].markup().unwrap().path[..],
            [Indent::Quote { .. }, Indent::List { .. }]
        ));
        assert_eq!(paragraph(&blocks[0]), "List then quote");
        assert_eq!(paragraph(&blocks[1]), "Quote then list");
        let blocks = markdown("> Quote paragraph\n>\n> 1. First list inside the quote\n");
        assert_eq!(block_gap(&blocks[0], &blocks[1]), 10.4);
        assert_eq!(blocks[1].markup().unwrap().inner_before, 10.4);
        assert_eq!(blocks[1].markup().unwrap().before, Some(0.));
    }

    #[test]
    fn soft_and_hard_breaks_preserve_one_paragraph_and_heading_and_quote_margins() {
        let (blocks, ranges) = markdown_with_ranges(
            "alpha\nbeta  \ngamma\n\n# Heading\n\nAfter heading\n\n> First quote\n>\n> Second quote\n",
        );
        assert_eq!(blocks.len(), 5);
        assert_eq!(paragraph(&blocks[0]), "alpha\nbeta\ngamma");
        assert_eq!(ranges[0], (1, 3));
        assert_eq!(block_gap(&blocks[0], &blocks[1]), 20.);
        assert_eq!(block_gap(&blocks[1], &blocks[2]), 10.4);
        assert_eq!(block_gap(&blocks[2], &blocks[3]), 10.4);
        let second = blocks[4].markup().unwrap();
        assert_eq!(second.continuing, 1);
        assert_eq!(second.inner_before, 10.4);
        assert_eq!(second.before, Some(0.));
    }

    #[test]
    fn structured_code_tables_and_prepared_blocks_keep_source_ranges_and_send_metadata() {
        let text = "> 100. **Quoted ordered**\n>\n>      ```rust\n>      let answer = 1;\n>      ```\n>\n>      | Left | Right |\n>      | :--- | ---: |\n>      | first | last |\n";
        let (blocks, ranges) = markdown_with_ranges(text);
        assert_eq!(blocks.len(), ranges.len());
        assert!(blocks.iter().any(|block| matches!(block.content(), Block::CodeHeader(language, body) if language == "rust" && body == "let answer = 1;\n")));
        assert_eq!(
            blocks
                .iter()
                .filter(|block| matches!(block.content(), Block::Table(..)))
                .count(),
            2
        );
        for (block, (first, last)) in blocks.iter().zip(&ranges) {
            assert!(matches!(
                &block.markup().unwrap().path[..],
                [Indent::Quote { .. }, Indent::List { .. }]
            ));
            assert!(*first >= 1 && *last >= *first && *last <= 9);
            if matches!(block.content(), Block::Table(..)) {
                assert!(block.markup().unwrap().table.is_some());
            }
        }
        let prepared = prepare(ItemKind::AgentMessage {
            text: text.into(),
            streaming: false,
        });
        let localized: Vec<_> = prepared.into_iter().map(localize).collect();
        assert_eq!(
            localized.iter().map(signature).collect::<Vec<_>>(),
            blocks.iter().map(signature).collect::<Vec<_>>()
        );
    }

    #[test]
    fn settled_requests_keep_the_choice_or_the_answers() {
        let request = |body: serde_json::Value, resolution: serde_json::Value| {
            serde_json::from_value::<arco_proto::InteractionRequest>(serde_json::json!({
                "requestId":"r","callId":null,"title":"Run tests","detail":null,
                "body":body,"resolution":resolution
            }))
            .unwrap()
        };
        let permission = serde_json::json!({"type":"permission","options":[
            {"id":"no","label":"Reject","kind":"reject_once"}]});
        assert_eq!(
            resolved_request(&request(
                permission,
                serde_json::json!({"type":"selected","optionId":"no"})
            )),
            "Run tests · You chose: Reject"
        );
        let questions = serde_json::json!({"type":"questions","questions":[]});
        assert_eq!(
            resolved_request(&request(
                questions.clone(),
                serde_json::json!({"type":"answered","answers":{"q":["Yes","Later"]}})
            )),
            "Run tests · Answered: Yes, Later"
        );
        assert_eq!(
            resolved_request(&request(questions, serde_json::Value::Null)),
            "Run tests"
        );
    }

    #[test]
    fn web_images_open_from_their_caption_and_plan_steps_show_their_status() {
        let blocks = markdown("![chart](https://example.com/a.png)");
        assert!(blocks.iter().any(|block| matches!(
            block.content(),
            Block::Paragraph(runs, _) if runs.iter().any(|run| run.text == "[chart]"
                && run.link.as_deref() == Some("https://example.com/a.png"))
        )));
        let plan = prepare(ItemKind::Plan {
            entries: serde_json::from_value(serde_json::json!([
                {"content":"Read","status":"completed"},
                {"content":"Fix","status":"in_progress"},
                {"content":"Test","status":"pending"}
            ]))
            .unwrap(),
        });
        let notes: Vec<_> = plan
            .iter()
            .filter_map(|block| match block {
                Block::Note(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(notes, ["✓ Read", "● Fix", "○ Test"]);
        let file = prepare(ItemKind::UserMessage {
            content: vec![ContentBlock::File {
                path: r"C:\work\notes\plan.md".into(),
                name: None,
            }],
        });
        assert!(matches!(&file[0], Block::Note(name) if name == "plan.md"));
        let saved = prepare(ItemKind::UserMessage {
            content: vec![ContentBlock::Image {
                mime_type: "image/png".into(),
                data: None,
                uri: Some("C:/work/shot.png".into()),
            }],
        });
        assert!(matches!(&saved[0], Block::InlineImage { path, .. } if path == "C:/work/shot.png"));
    }

    #[test]
    fn file_links_split_into_the_file_its_name_and_its_lines() {
        assert_eq!(
            file_link("src/a.rs#L24-L27"),
            Some(("src/a.rs", Some("24-L27")))
        );
        assert_eq!(file_link("src/a.rs#L24C3"), Some(("src/a.rs", Some("24"))));
        assert_eq!(
            file_link("src/a.rs:24-27"),
            Some(("src/a.rs", Some("24-27")))
        );
        assert_eq!(file_link("src/a.rs:24:5"), Some(("src/a.rs", Some("24"))));
        assert_eq!(
            file_link(r"C:\repo\src\a.rs:9"),
            Some((r"C:\repo\src\a.rs", Some("9")))
        );
        assert_eq!(
            file_link(r"C:\repo\Dockerfile"),
            Some((r"C:\repo\Dockerfile", None))
        );
        assert_eq!(
            file_link("file:///C:/repo/a.md"),
            Some(("C:/repo/a.md", None))
        );
        for web in [
            "https://example.com/a.rs",
            "mailto:a@b.c",
            "#section",
            "",
            "docs/",
        ] {
            assert_eq!(file_link(web), None, "{web}");
        }
        assert_eq!(
            local_file("file:///C:/work/My%20File.md"),
            Some(("C:/work/My File.md".into(), None))
        );
        assert_eq!(
            local_file("file:///home/me/a.rs#L7"),
            Some(("/home/me/a.rs".into(), Some(7)))
        );
        assert_eq!(
            local_file("src/a.rs:24:5"),
            Some(("src/a.rs".into(), Some(24)))
        );
        assert_eq!(
            local_file("src/a.rs#L24-L27"),
            Some(("src/a.rs".into(), Some(24)))
        );
        assert_eq!(local_file("#anchor"), None);
        assert_eq!(local_file("vscode:extension/x"), None);
        assert_eq!(file_link_label("src/a.rs:24", "src/a.rs"), "a.rs");
        assert_eq!(file_link_label(r"C:\repo\a.rs", r"C:\repo\a.rs"), "a.rs");
        assert_eq!(file_link_label("the parser", "src/a.rs"), "the parser");
        assert_eq!(label_lines("a.rs:24-27"), Some("24-27"));
        assert_eq!(lines_text("24-L27"), "24-27");
        assert_eq!(label_lines("see a.rs:24"), None);
        assert_eq!(crate::assets::file_icon_name("src/a.rs", true), "rust");
        assert_eq!(
            crate::assets::file_icon_name("docker/Dockerfile", true),
            "docker"
        );
        assert_eq!(
            crate::assets::file_icon_name("notes.unknownext", true),
            "file"
        );
        assert_eq!(
            crate::assets::file_icon_name("Cargo.toml", false),
            "toml_light"
        );
    }

    #[test]
    fn source_ranges_preserve_rendered_blocks_and_reference_links() {
        for (text, range) in [
            ("# Heading\n", (1, 1)),
            ("alpha\nbeta\n", (1, 2)),
            ("```rs\nlet value = 1;\n```\n", (1, 3)),
            ("| a | b |\n| - | - |\n| c | d |\n", (1, 3)),
            ("![preview](pic.png)\n", (1, 1)),
            ("[link][id]\n\n[id]: notes.md\n", (1, 1)),
            ("- first\n- second\n", (1, 2)),
        ] {
            let original = markdown(text);
            let (blocks, ranges) = markdown_with_ranges(text);
            assert_eq!(
                blocks.iter().map(signature).collect::<Vec<_>>(),
                original.iter().map(signature).collect::<Vec<_>>()
            );
            assert!(!blocks.is_empty());
            assert_eq!(ranges, vec![range; blocks.len()], "{text}");
        }
        let (blocks, ranges) = markdown_with_ranges(
            "# 标题\r\n\r\nfirst\r\nsecond\r\n\r\n[link][id]\r\n\r\n[id]: notes.md\r\n",
        );
        assert_eq!(ranges, [(1, 1), (3, 4), (6, 6)]);
        assert!(
            matches!(&blocks[2], Block::Paragraph(runs, _) if runs.iter().any(|run| run.link.as_deref() == Some("notes.md")))
        );
    }
}
