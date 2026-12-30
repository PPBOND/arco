use arco_proto::{ContentBlock, ItemKind};
use cpui::{AnimatedGif, Bitmap};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

mod deferred;
#[path = "image_worker.rs"]
mod image_worker;
pub(crate) use deferred::DeferredMarkdown;
pub(crate) use image_worker::{Scaled, Thumbnails};
#[path = "document_outline.rs"]
mod outline;
#[path = "document_stream.rs"]
pub(crate) mod stream;

#[derive(Clone, Default, Hash)]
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
    Inline(
        Vec<Run>,
        std::sync::OnceLock<crate::typography::ParagraphMetrics>,
    ),
    Shared(
        std::sync::Arc<Run>,
        std::sync::OnceLock<crate::typography::ParagraphMetrics>,
    ),
}
impl From<Vec<Run>> for ParagraphRuns {
    fn from(mut runs: Vec<Run>) -> Self {
        if runs.len() == 1 && runs[0].text.len() >= 1024 {
            Self::Shared(std::sync::Arc::new(runs.pop().unwrap()), Default::default())
        } else {
            Self::Inline(runs, Default::default())
        }
    }
}
impl std::ops::Deref for ParagraphRuns {
    type Target = [Run];
    fn deref(&self) -> &[Run] {
        match self {
            Self::Inline(runs, _) => runs,
            Self::Shared(run, _) => std::slice::from_ref(run),
        }
    }
}
impl ParagraphRuns {
    // Inspect only paragraphs that reach the viewport. No geometry, font or
    // theme survives the frame, so this stays valid across resize and zoom.
    pub(crate) fn metrics(&self) -> crate::typography::ParagraphMetrics {
        let (Self::Inline(_, cache) | Self::Shared(_, cache)) = self;
        *cache.get_or_init(|| crate::typography::ParagraphMetrics::new(self))
    }

    pub(super) fn first_mut(&mut self) -> Option<&mut Run> {
        match self {
            Self::Inline(runs, cache) => {
                cache.take();
                runs.first_mut()
            }
            Self::Shared(run, cache) => {
                cache.take();
                Some(std::sync::Arc::make_mut(run))
            }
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
    /// Who wrote the message, if it was not the user.
    From(crate::message_source::Source),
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
    /// The source of a closed Mermaid fence in a settled answer, drawn by [`crate::diagrams`].
    Diagram(String),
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

pub(crate) fn block_gap<I>(previous: &Block<I>, current: &Block<I>) -> f32 {
    use crate::typography::ITEM_GAP;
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
            return ITEM_GAP;
        }
        if previous.markup().is_some_and(|previous| {
            previous
                .path
                .iter()
                .any(|entry| matches!(entry, Indent::List { .. }))
                && markup.path.len() > previous.path.len()
                && markup.path.starts_with(&previous.path)
        }) {
            return ITEM_GAP;
        }
    }
    adjacent_margin(previous, current)
}

/// The room above and below a heading. `None` for any other block.
fn heading_room<I>(block: &Block<I>) -> Option<(f32, f32)> {
    match block.content() {
        Block::Paragraph(runs, size) if runs.iter().any(|run| run.heading) => {
            Some(crate::typography::heading_room(*size))
        }
        _ => None,
    }
}

fn adjacent_margin<I>(previous: &Block<I>, current: &Block<I>) -> f32 {
    use crate::typography::GAP;
    // What follows a heading belongs to it.
    if let Some((above, _)) = heading_room(current) {
        return above;
    }
    if let Some((_, below)) = heading_room(previous) {
        return below;
    }
    let edge = |shown: bool| if shown { GAP } else { 0. };
    let margin = |block: &Block<I>, top: bool| match block.content() {
        Block::Highlighted(_) | Block::CodeFold(_) => 0.,
        Block::Rule => 20.,
        Block::CodeHeader(..) => edge(top),
        Block::CodeEnd => edge(!top),
        Block::Table(..) => {
            let table = block.markup().and_then(|layout| layout.table.as_ref());
            edge(table.is_some_and(|table| {
                if top {
                    table.is_first()
                } else {
                    table.is_last()
                }
            }))
        }
        _ => GAP,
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

/// Whether the fenced code block in `text[range]` ends with its closing fence. A reply that is
/// still streaming, or was cut off, leaves the fence open to the end of the text, and Markdown
/// still ends the block there.
pub(crate) fn fence_closed(text: &str, range: &std::ops::Range<usize>) -> bool {
    let end = range.end.min(text.len());
    let Some(body) = text.get(range.start.min(end)..end) else {
        return false;
    };
    let body = body.trim_end_matches(['\n', '\r']);
    let Some((first, rest)) = body.split_once('\n') else {
        return false;
    };
    let Some((kind, count, _)) = container_fence(first) else {
        return false;
    };
    rest.rsplit('\n')
        .next()
        .and_then(container_fence)
        .is_some_and(|(last, length, empty)| empty && last == kind && length >= count)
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

#[derive(Clone)]
pub struct LocalFile {
    pub cwd: String,
    pub path: String,
    pub named_by_tool: bool,
}

pub enum Picture {
    History(history_images::HistoryImage),
    Encoded {
        mime: String,
        data: String,
    },
    Still(Bitmap),
    Preview(Bitmap, Box<Scaled>),
    /// A file on this computer, which opens whole, and what shows until then.
    File(LocalFile, Option<Bitmap>),
    Playing(Box<AnimatedGif>, Instant),
    Loading(image_worker::Pending, Option<Bitmap>),
    Invalid,
}

#[derive(Clone)]
pub(crate) enum PreparedImage {
    Owned(String, String),
    Attachment(usize),
}
pub(crate) type PreparedBlock = Block<PreparedImage>;

/// A settled code block longer than this many lines folds...
pub(crate) const CODE_FOLD: usize = 20;
/// ...to its first this many lines, as a long user message folds.
pub(crate) const CODE_SHOWN: usize = 12;

pub fn markdown(text: &str) -> Vec<Block> {
    markdown_impl(text, false, None).0
}

pub(crate) fn markdown_with_ranges(text: &str) -> (Vec<Block>, Vec<(u32, u32)>) {
    markdown_impl(text, true, None)
}

/// As [`markdown_with_ranges`], with blocks that a worker can hand over.
pub(crate) fn prepare_with_ranges(text: &str) -> (Vec<PreparedBlock>, Vec<(u32, u32)>) {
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

#[path = "document/markdown_review_tests.rs"]
#[cfg(test)]
mod markdown_review_tests;

#[path = "document/links.rs"]
mod links;
pub(crate) use links::file_link;
pub(crate) use links::file_link_label;
pub(crate) use links::label_lines;
pub(crate) use links::lines_text;
pub(crate) use links::local_file;
#[path = "document/history_images.rs"]
mod history_images;
pub(crate) use history_images::{HistoryImage, finish_history_frame};
#[path = "document/images.rs"]
mod images;
pub use images::blocks;
pub(crate) use images::{localize, localize_user};
#[path = "document/code.rs"]
mod code;
pub(crate) use code::fold_code;
pub(crate) use code::{toggle_code, toggle_code_with_lines};
#[path = "document/preparation.rs"]
mod preparation;
pub(crate) use preparation::resolved_request;
pub(crate) use preparation::{prepare, prepare_answer, prepare_history_user};
#[path = "document/unfinished.rs"]
mod unfinished;
pub(crate) use unfinished::{close_marks, closed, table_rule, unfinished, unfinished_row};
#[path = "document/markdown_parser.rs"]
mod markdown_parser;
use markdown_parser::*;
pub(crate) use markdown_parser::{final_markdown, history_markdown};
