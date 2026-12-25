use arco_proto::{Item, ItemKind, NoticeLevel, ToolKind, ToolStatus};
use std::collections::{BTreeMap, BTreeSet, HashMap};
#[path = "work_index.rs"]
mod index;
pub(crate) use index::Totals;
use index::{Index, Measured};

pub(crate) fn running(thread: Option<&arco_proto::ThreadSummary>) -> bool {
    thread.is_some_and(|t| {
        matches!(
            t.status,
            arco_proto::ThreadStatus::Running | arco_proto::ThreadStatus::AwaitingInput
        )
    })
}

/// Whether the agent itself is at work. Once it has answered, its turn can go on without it, for a
/// hook of the user.
pub(crate) fn at_work(thread: Option<&arco_proto::ThreadSummary>) -> bool {
    running(thread) && thread.is_some_and(|t| t.after_answer.is_none())
}

#[derive(Clone, PartialEq)]
pub(crate) struct Metadata {
    stats: Totals,
    turn: Option<String>,
    user: bool,
    end: bool,
    agent: bool,
    settled: bool,
    base: bool,
    folded: bool,
    hidden: bool,
    reasoning: bool,
    /// Under way: a tool that runs, or a thought that still grows.
    busy: bool,
}
impl Measured for Metadata {
    fn measure(&self) -> Totals {
        self.stats
    }
}
impl Metadata {
    #[cfg(test)]
    pub fn new(item: &Item) -> Self {
        Self::with_requests(item, false, None)
    }
    #[cfg(test)]
    pub fn is_hidden(&self) -> bool {
        self.hidden
    }
    pub fn with_requests(item: &Item, inline: bool, summary: Option<(u64, u64)>) -> Self {
        let (ordinal, mut r) = Self::initial_metadata(item);
        match &item.kind {
            ItemKind::UserMessage { .. } => {
                r.user = true;
                r.stats.non_user = None;
            }
            ItemKind::AgentMessage { text, streaming } => {
                r.agent = true;
                r.hidden = !*streaming && text.trim().is_empty();
                r.settled = !*streaming && !r.hidden;
                // An unfinished or empty stream cannot replace a readable reply.
                if r.settled {
                    r.stats.answer = Some(ordinal)
                }
            }
            ItemKind::Reasoning { text, streaming } => {
                r.reasoning = true;
                r.busy = *streaming;
                r.hidden = !*streaming && text.trim().is_empty();
                r.base = true;
                r.stats.work = Some(ordinal);
                r.stats.thoughts = 1;
            }
            ItemKind::ToolCall(call) => {
                Self::tool_metadata(&mut r, call, ordinal, &summary);
            }
            ItemKind::Notice { level, text, .. } => {
                r.base = *level == NoticeLevel::Info
                    || *level == NoticeLevel::Warning
                        && [
                            "unrecognized configuration setting",
                            "Under-development features enabled:",
                            "suppress_unstable_features_warning",
                        ]
                        .iter()
                        .any(|s| text.contains(s))
            }
            ItemKind::Request(request) => {
                r.base = request.resolution.is_some()
                    && !matches!(
                        &request.resolution,
                        Some(arco_proto::RequestResolution::Answered { .. })
                    );
                r.hidden = request.resolution.is_none() && !inline;
            }
            ItemKind::TurnEnd { .. } => {
                r.end = true;
                r.stats.end = Some(ordinal);
            }
            _ => {}
        }
        if r.hidden {
            r.stats = Totals::default();
        }
        r.folded = r.base && !r.hidden;
        r
    }

    fn initial_metadata(item: &Item) -> (u64, crate::work_projection::Metadata) {
        let ordinal = item.ordinal;
        let r = Self {
            stats: Totals {
                items: 1,
                non_user: Some(ordinal),
                ..Totals::default()
            },
            turn: item.turn_id.clone().filter(|s| !s.is_empty()),
            user: false,
            end: false,
            agent: false,
            settled: false,
            base: false,
            folded: false,
            hidden: false,
            reasoning: false,
            busy: false,
        };
        (ordinal, r)
    }

    fn tool_metadata(
        r: &mut crate::work_projection::Metadata,
        call: &arco_proto::ToolCall,
        ordinal: u64,
        summary: &Option<(u64, u64)>,
    ) {
        if crate::child::is_end(call) {
            r.hidden = true;
            return;
        }
        r.base = call.child_thread_ids.is_empty();
        r.busy = call.status == ToolStatus::InProgress && r.base;
        r.stats.work = Some(ordinal);
        r.stats.failed = (call.status == ToolStatus::Failed) as usize;
        // A picture is one of the steps. Its group shows the last few beside its summary.
        if crate::inline_images::is_image_tool(call) {
            r.stats.images = (call.status == ToolStatus::Completed) as usize;
            return;
        }
        match call.kind {
            ToolKind::Read | ToolKind::Search => r.stats.read = 1,
            ToolKind::Edit | ToolKind::Delete | ToolKind::Move => {
                r.stats.edits = 1;
            }
            ToolKind::Execute => r.stats.commands = 1,
            ToolKind::Fetch | ToolKind::Mcp => r.stats.web = 1,
            _ => {}
        }
        let (added, deleted) = summary.unwrap_or_else(|| crate::tool_diff::counts(&call.content));
        r.stats.additions = added;
        r.stats.deletions = deleted;
    }
}

#[derive(Clone)]
struct Span {
    end: u64,
    work: bool,
    expanded: bool,
    live: bool,
    /// The last step shows on its own below the folded group.
    tail: bool,
    /// The last step is under way, and the line above the composer shows it instead.
    carried: bool,
    stats: Totals,
    last_rows: usize,
    singleton_agent: bool,
}
impl Span {
    fn header(&self) -> bool {
        self.work && (self.stats.items > 1 || self.singleton_agent)
    }
}
impl Measured for Span {
    fn measure(&self) -> Totals {
        let rows = if !self.header() {
            if self.carried && !self.expanded {
                0
            } else {
                self.stats.rows
            }
        } else if self.expanded {
            1 + self.stats.rows
        } else {
            1 + if self.tail { self.last_rows } else { 0 }
        };
        Totals { rows, ..self.stats }
    }
}
#[derive(Clone, Copy)]
struct User;
impl Measured for User {
    fn measure(&self) -> Totals {
        Totals {
            items: 1,
            ..Totals::default()
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub(crate) enum Visible {
    Group {
        ordinal: u64,
        expanded: bool,
        live: bool,
        stats: Totals,
    },
    Item {
        ordinal: u64,
        part: usize,
        indented: bool,
        preamble: bool,
    },
}
impl Visible {
    pub fn key(self) -> (u8, u64, usize) {
        match self {
            Self::Group { ordinal, .. } => (1, ordinal, 0),
            Self::Item { ordinal, part, .. } => (2, ordinal, part),
        }
    }
    pub fn anchor(self) -> (u64, usize) {
        match self {
            Self::Group { ordinal, .. } => (ordinal, usize::MAX),
            Self::Item { ordinal, part, .. } => (ordinal, part),
        }
    }
}
#[derive(Default)]
pub(crate) struct Projection {
    pub(crate) child_activity: HashMap<String, (u64, crate::child::Outcome)>,
    records: Index<Metadata>,
    /// The steps with a picture.
    pictures: BTreeSet<u64>,
    spans: Index<Span>,
    users: HashMap<String, Index<User>>,
    user_boundaries: BTreeSet<u64>,
    end_boundaries: BTreeSet<u64>,
    candidates: BTreeSet<u64>,
    thresholds: BTreeMap<u64, Option<u64>>,
    running: bool,
    /// A line elsewhere shows the step under way, so its row here would repeat it.
    aside: bool,
    live: Option<u64>,
    #[cfg(test)]
    reclassified: usize,
}

impl Projection {
    // Include invisible records too. The visible item count excludes hidden
    // requests and blank answers, which still participate in pagination.
    pub(crate) fn retain_tail(&mut self, count: usize) -> Option<(u64, Option<String>)> {
        let mut keys = Vec::with_capacity(count);
        let mut cursor = u64::MAX;
        for _ in 0..count {
            let (ordinal, _) = self.records.floor(cursor)?;
            keys.push(ordinal);
            cursor = ordinal.checked_sub(1)?;
        }
        let first = *keys.last()?;
        let turn = self.records.get(first)?.turn.clone();
        let mut tail = Projection::default();
        self.child_activity.retain(|_, (at, _)| *at >= first);
        tail.child_activity = std::mem::take(&mut self.child_activity);
        tail.set_running(self.running);
        tail.set_aside(self.aside);
        for ordinal in keys.into_iter().rev() {
            let mut record = self.records.get(ordinal)?.clone();
            record.folded = record.base && !record.hidden;
            let rows = record.stats.rows;
            tail.set(ordinal, record, rows);
        }
        *self = tail;
        Some((first, turn))
    }
}

#[path = "work_projection/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "work_projection/render_tests.rs"]
#[cfg(test)]
mod render_tests;

#[path = "work_projection/projection.rs"]
mod projection;
