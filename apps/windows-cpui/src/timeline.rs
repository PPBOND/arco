use crate::document::{Block, blocks, markdown};
use arco_proto::{Item, ItemKind};
use imbl::Vector;
use std::collections::HashMap;
#[path = "timeline_cache.rs"]
pub(crate) mod cache;

pub(crate) struct Prepared {
    blocks: Vec<crate::document::PreparedBlock>,
    /// Final header index and the matching range of live code rows within this item.
    reused: Vec<(usize, std::ops::Range<usize>)>,
    stream: Option<Stream>,
    tool_summary: Option<crate::tool_diff::Summary>,
    user_spans: Vec<(usize, usize, Vec<crate::user_message::Span>)>,
}

impl Prepared {
    pub(crate) fn copy_answer(&self) -> Self {
        debug_assert!(
            self.stream.is_none() && self.tool_summary.is_none() && self.user_spans.is_empty()
        );
        Self {
            blocks: self.blocks.clone(),
            reused: Vec::new(),
            stream: None,
            tool_summary: None,
            user_spans: Vec::new(),
        }
    }
}

pub(crate) fn prepare_history(item: &Item) -> Prepared {
    prepare_with_code(item, &[])
}

fn prepare_with_code(item: &Item, fences: &[LiveFence]) -> Prepared {
    if let ItemKind::AgentMessage {
        text,
        streaming: true,
    } = &item.kind
    {
        let mut rows = Vector::new();
        let stream = Stream::start(&mut rows, item.ordinal, text);
        Prepared {
            blocks: rows.into_iter().map(|row| detach(row.block)).collect(),
            reused: Vec::new(),
            stream: Some(stream),
            tool_summary: None,
            user_spans: Vec::new(),
        }
    } else if let ItemKind::ToolCall(call) = &item.kind {
        Prepared {
            blocks: Vec::new(),
            reused: Vec::new(),
            stream: None,
            tool_summary: Some(crate::tool_diff::summarize(&call.content)),
            user_spans: Vec::new(),
        }
    } else {
        let mut reused = Vec::new();
        let blocks = match &item.kind {
            ItemKind::AgentMessage { text, .. } if !fences.is_empty() => {
                let mut fences = fences.iter().peekable();
                crate::document::final_markdown(text, &mut |header, range, language, source| {
                    while fences.next_if(|f| f.body.start < range.start).is_some() {}
                    let Some(fence) = fences.next_if(|f| f.body.start < range.end) else {
                        return false;
                    };
                    if fence.body.end > range.end
                        || fence.language != language
                        || text.get(fence.body.clone()) != Some(source)
                    {
                        return false;
                    }
                    reused.push((header, fence.rows.clone()));
                    true
                })
            }
            ItemKind::AgentMessage { text, .. } => crate::document::history_markdown(text),
            // These are localized or indexed directly from the original item.
            ItemKind::Reasoning { .. } | ItemKind::Request(_) => Vec::new(),
            ItemKind::UserMessage { content, from } => {
                crate::document::prepare_history_user(content, from.as_ref())
            }
            kind => crate::document::prepare(kind.clone()),
        };
        let mut user_spans = Vec::new();
        if matches!(item.kind, ItemKind::UserMessage { .. }) {
            for (part, block) in blocks.iter().enumerate() {
                if let Block::User(text) = block {
                    user_spans.push((part, text.len(), crate::user_message::spans(text)));
                }
            }
        }
        Prepared {
            blocks,
            reused,
            stream: None,
            tool_summary: None,
            user_spans,
        }
    }
}

fn detach(block: Block) -> crate::document::PreparedBlock {
    match block {
        Block::Markup { layout, block } => Block::Markup {
            layout,
            block: Box::new(detach(*block)),
        },
        Block::Image(image) => {
            let image = std::rc::Rc::try_unwrap(image)
                .unwrap_or_else(|_| unreachable!("an unshown prepared image has one owner"))
                .into_inner();
            let crate::document::Picture::Encoded { mime, data } = image else {
                unreachable!("history preparation never decodes images")
            };
            Block::Image(crate::document::PreparedImage::Owned(mime, data))
        }
        Block::Paragraph(runs, size) => Block::Paragraph(runs, size),
        Block::User(text) => Block::User(text),
        Block::From(source) => Block::From(source),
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
        Block::Diagram(source) => Block::Diagram(source),
        Block::InlineImage { path, alt } => Block::InlineImage { path, alt },
        Block::Tool(text) => Block::Tool(text),
        Block::Request(text) => Block::Request(text),
        Block::Note(text) => Block::Note(text),
        Block::Notice(level, text) => Block::Notice(level, text),
        Block::Live(text) => Block::Live(text),
    }
}

#[derive(Clone)]
pub struct Row {
    pub ordinal: u64,
    pub part: usize,
    pub block: Block,
}

/// Open code blocks by item and fence index, independent of earlier folds.
pub(crate) type CodeOpen = std::collections::HashSet<(u64, usize)>;

#[derive(Default)]
pub struct Timeline {
    final_messages: std::collections::BTreeMap<String, FinalMessage>,
    pub tool_revision: u64,
    pub(crate) actions: crate::history_actions::Index,
    pub inline_requests: bool,
    pub rows: Vector<Row>,
    /// Pictures in rows that came in since the window last looked, as the text names them.
    pub(crate) new_pictures: Vec<String>,
    ids: HashMap<String, u64>,
    streaming: HashMap<String, Stream>,
    pub oldest: Option<u64>,
    pub requests: HashMap<String, arco_proto::InteractionRequest>,
    pub tools: HashMap<String, crate::tool_log::Tool>,
    pub tool_rows: Vector<(u64, String)>,
    pub last_end: Option<u64>,
    /// Items still streaming, running or waiting for an answer, by ordinal.
    unsettled: std::collections::BTreeSet<u64>,
    /// When each user message was sent, in Unix milliseconds, by ordinal.
    user_times: std::collections::BTreeMap<u64, i64>,
    /// The first step of the latest turn that has a time, by ordinal.
    first_step: Option<(u64, i64)>,
    pub projection: crate::work_projection::Projection,
    pub thoughts: HashMap<String, crate::reasoning::Thought>,
    pub thought_rows: Vector<(u64, String)>,
    pub(crate) user_folds: crate::user_message::Folds,
    pub(crate) rail: crate::rail::Rail,
    /// Counts content arriving at the end, not older pages, for the unseen dot on jump.
    pub(crate) live_revision: u64,
    /// Only the end of a kept conversation. If it is read again, the new page replaces it and
    /// never joins it.
    pub(crate) provisional: bool,
    code_open: CodeOpen,
    pub(crate) reading: Option<crate::reading::Place>,
    pub(crate) code_restore: Option<crate::reading::Place>,
    expanding: Option<ExpandingCode>,
    selection: Option<TrackedSelection>,
    selection_snapshot: Option<(cpui::SelectionRange, String)>,
    selection_detach: Option<cpui::SelectionRange>,
    reveal: reveal::Reveal,
    #[cfg(test)]
    selection_snapshot_builds: usize,
    #[cfg(test)]
    pub(crate) paced: bool,
}

struct ExpandingCode {
    ordinal: u64,
    fence: usize,
    ready: std::sync::mpsc::Receiver<Vec<crate::document::PreparedBlock>>,
}

struct FinalMessage {
    item: std::sync::Arc<Item>,
    fences: Option<std::sync::Arc<[LiveFence]>>,
    ready: Option<std::sync::mpsc::Receiver<Prepared>>,
    suffix: String,
}

// Bound the decision itself. Counting a large two-sided diff needs line
// alignment, even if its card is collapsed and the output is never opened.
fn defer_tool_summary(call: &arco_proto::ToolCall) -> bool {
    if call.content.len() > 64 {
        return true;
    }
    let mut remaining = 8192usize;
    for part in &call.content {
        if let arco_proto::ToolContent::Diff {
            old_text,
            new_text,
            unified,
            ..
        } = part
        {
            for text in [old_text, new_text, unified].into_iter().flatten() {
                remaining = remaining.saturating_sub(text.len());
                if remaining == 0 {
                    return true;
                }
            }
        }
    }
    false
}

mod selection;
#[cfg(test)]
use selection::matching_selection;
pub(crate) use selection::visit_cells;
use selection::{TrackedSelection, remap_selection, selected_rows};

#[derive(Clone)]
struct LiveFence {
    language: String,
    body: std::ops::Range<usize>,
    rows: std::ops::Range<usize>,
}

impl LiveFence {
    fn from_header(
        language: &str,
        code: &str,
        end: usize,
        rows: std::ops::Range<usize>,
    ) -> Option<Self> {
        // A split physical line has a different syntax history from the canonical parser.
        if rows.is_empty() || code.lines().count() != rows.len() {
            return None;
        }
        Some(Self {
            language: language.to_owned(),
            body: end.checked_sub(code.len())?..end,
            rows,
        })
    }
}

#[derive(Default)]
struct Stream {
    ordinal: u64,
    committed: usize,
    closed: Vec<LiveFence>,
    part: usize,
    fence: Option<(u8, usize)>,
    syntax: Option<crate::syntax::Code>,
    header: Option<usize>,
    start: usize,
    buffer: String,
    next_parse: usize,
    table: Option<String>,
    table_layout: Option<crate::document_table::RowLayout>,
    container: Option<Container>,
    container_tail: crate::document::stream::Context,
    tail_raw: String,
    container_header: Option<usize>,
    code_pending_len: usize,
    physical_continuation: bool,
    table_fragments: bool,
    #[cfg(test)]
    parsed_bytes: usize,
    #[cfg(test)]
    tail_parsed_bytes: usize,
}

#[derive(Default)]
struct Container {
    blank: bool,
    fence: Option<(u8, usize)>,
}

pub(crate) fn raw_position(rows: &Vector<Row>, ordinal: u64, part: usize) -> usize {
    let (mut low, mut high) = (0, rows.len());
    while low < high {
        let middle = low + (high - low) / 2;
        if rows[middle].ordinal < ordinal {
            low = middle + 1
        } else {
            high = middle
        }
    }
    low.saturating_add(if part == usize::MAX { 0 } else { part })
        .min(rows.len().saturating_sub(1))
}

mod history;
mod navigation;
pub(crate) mod reveal;
mod streaming;
mod under_way;

#[cfg(test)]
impl Timeline {
    /// What the last row shows, whatever its form.
    pub(crate) fn last_text(&self) -> String {
        let mut text = String::new();
        let mut scratch = String::new();
        if let Some(row) = self.rows.back() {
            visit_cells(&row.block, false, &mut scratch, |_, cell| {
                text.push_str(cell)
            });
        }
        text
    }
}

#[cfg(test)]
mod tests;
