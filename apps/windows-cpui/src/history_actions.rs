use crate::{Conversation, assets};
use arco_proto::{ContentBlock, Item, ItemKind, MessageSource};
use cpui::Ui;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Bound::{Excluded, Included, Unbounded};

#[cfg(all(test, windows))]
#[path = "history_actions_view_tests.rs"]
mod view_tests;

enum AnswerText {
    Owned(String),
    Paragraph(std::sync::Arc<crate::document::Run>),
}
impl AnswerText {
    fn as_str(&self) -> &str {
        match self {
            Self::Owned(text) => text,
            Self::Paragraph(run) => &run.text,
        }
    }
}

struct Answer {
    id: String,
    text: AnswerText,
    streaming: bool,
    replacement: u64,
}
#[derive(Default)]
pub(crate) struct Index {
    first: Option<(u64, Option<String>)>,
    last: u64,
    users: BTreeMap<u64, std::sync::Arc<Item>>,
    turns: HashMap<String, BTreeSet<u64>>,
    openers: BTreeSet<u64>,
    unsettled: BTreeSet<u64>,
    answers: BTreeMap<u64, Answer>,
    next_answer_revision: u64,
    settled: BTreeSet<u64>,
    answer_ids: HashMap<String, u64>,
    ends: BTreeMap<u64, Item>,
    last_disconnect: Option<u64>,
}
impl Index {
    pub(crate) fn retain_from(&mut self, first: u64, turn: Option<String>) {
        self.first = Some((first, turn));
        self.users = self.users.split_off(&first);
        self.answers = self.answers.split_off(&first);
        self.ends = self.ends.split_off(&first);
        self.settled = self.settled.split_off(&first);
        self.unsettled = self.unsettled.split_off(&first);
        self.last_disconnect = self.last_disconnect.filter(|&at| at >= first);
        self.answer_ids.retain(|_, at| *at >= first);
        self.answer_ids.shrink_to_fit();
        self.openers = self.openers.split_off(&first);
        self.turns.retain(|_, users| {
            if users.last().is_none_or(|&last| last < first) {
                return false;
            }
            // Only a turn straddling the cut needs a new opener.
            if users.first().is_some_and(|&opener| opener < first) {
                *users = users.split_off(&first);
                self.openers.insert(*users.first().unwrap());
            }
            true
        });
        self.turns.shrink_to_fit();
    }

    pub(crate) fn cache_bytes(&self, limit: usize) -> Option<usize> {
        use std::mem::size_of;
        let mut budget = crate::hot_sessions::Budget::new(limit);
        budget.add(size_of::<Self>())?;
        budget.add(self.answers.len().checked_mul(size_of::<Answer>() + 64)?)?;
        for answer in self.answers.values() {
            budget.string(&answer.id)?;
            // The timeline accounts for shared paragraphs.
            if let AnswerText::Owned(text) = &answer.text {
                budget.string(text)?;
            }
        }
        for count in [self.users.len(), self.ends.len()] {
            budget.add(count.checked_mul(size_of::<Item>() + 64)?)?;
        }
        for item in self
            .users
            .values()
            .map(AsRef::as_ref)
            .chain(self.ends.values())
        {
            crate::timeline::cache::item(&mut budget, item)?;
        }
        budget.add(
            self.turns
                .capacity()
                .checked_mul(size_of::<(String, BTreeSet<u64>)>() + 32)?,
        )?;
        for (turn, users) in &self.turns {
            budget.string(turn)?;
            budget.add(users.len().checked_mul(64)?)?;
        }
        budget.add(
            self.answer_ids
                .capacity()
                .checked_mul(size_of::<(String, u64)>() + 32)?,
        )?;
        for id in self.answer_ids.keys() {
            budget.string(id)?;
        }
        for entries in [&self.openers, &self.unsettled, &self.settled] {
            budget.add(entries.len().checked_mul(64)?)?;
        }
        if let Some((_, Some(turn))) = &self.first {
            budget.string(turn)?;
        }
        Some(budget.finish())
    }
    #[cfg(test)]
    pub fn set(&mut self, item: &Item) {
        if matches!(item.kind, ItemKind::UserMessage { .. }) {
            self.set_user(std::sync::Arc::new(item.clone()));
        } else {
            self.set_prepared(&mut item.clone(), None);
        }
    }

    /// User messages newer than `after`, oldest first, with their original content.
    pub(crate) fn users_after(&self, after: Option<u64>) -> impl Iterator<Item = &Item> + '_ {
        self.users
            .range((after.map_or(Unbounded, Excluded), Unbounded))
            .map(|(_, item)| item.as_ref())
    }

    fn last_user_id(&self) -> &str {
        self.users
            .last_key_value()
            .map_or("", |(_, item)| item.id.as_str())
    }

    pub(crate) fn set_user(&mut self, item: std::sync::Arc<Item>) {
        self.update_work(&item);
        if let Some(turn) = &item.turn_id {
            let users = self.turns.entry(turn.clone()).or_default();
            if let Some(&first) = users.first()
                && item.ordinal < first
            {
                self.openers.remove(&first);
            }
            users.insert(item.ordinal);
            self.openers.insert(*users.first().unwrap());
        } else {
            self.openers.insert(item.ordinal);
        }
        self.users.insert(item.ordinal, item);
    }

    pub(crate) fn set_prepared(
        &mut self,
        item: &mut Item,
        blocks: Option<&[crate::document::PreparedBlock]>,
    ) {
        self.update_work(item);
        match &mut item.kind {
            ItemKind::UserMessage { .. } => unreachable!("user items are shared with image rows"),
            ItemKind::AgentMessage { text, streaming } => {
                self.prepare_answer(*streaming, text, item.ordinal, &item.id, blocks);
            }
            ItemKind::Notice { .. } if item.id.starts_with("arco:disconnect:") => {
                self.last_disconnect = Some(self.last_disconnect.unwrap_or(0).max(item.ordinal));
            }
            ItemKind::TurnEnd { .. } => {
                self.ends.insert(item.ordinal, item.clone());
            }
            _ => {}
        }
    }

    fn prepare_answer(
        &mut self,
        streaming: bool,
        text: &mut String,
        ordinal: u64,
        id: &str,
        blocks: Option<&[crate::document::PreparedBlock]>,
    ) {
        if !streaming && !text.trim().is_empty() {
            self.settled.insert(ordinal);
        } else {
            self.settled.remove(&ordinal);
        }
        let unchanged = self
            .answers
            .get(&ordinal)
            .filter(|answer| answer.id == id && answer.text.as_str() == text)
            .map(|answer| answer.replacement);
        let replacement = unchanged.unwrap_or_else(|| {
            self.next_answer_revision += 1;
            self.next_answer_revision
        });
        if let Some(previous) = self.answers.insert(
            ordinal,
            Answer {
                id: id.to_owned(),
                // The prepared rows already own everything needed to paint.
                // Move the Markdown source into the copy/search index. Only
                // streaming or unprepared rows still need the input string.
                text: if let Some(blocks) = blocks
                    && !streaming
                {
                    use crate::document::{Block, ParagraphRuns};
                    if let [block] = blocks
                        && let Block::Paragraph(ParagraphRuns::Shared(run, _), _) = block.content()
                        && run.text == *text
                    {
                        AnswerText::Paragraph(run.clone())
                    } else {
                        AnswerText::Owned(std::mem::take(text))
                    }
                } else {
                    AnswerText::Owned(text.clone())
                },
                streaming,
                replacement,
            },
        ) && previous.streaming
        {
            self.answer_ids.remove(&previous.id);
        }
        if streaming {
            self.answer_ids.insert(id.to_owned(), ordinal);
        }
    }

    fn remove_replaced(&mut self, item: &Item) {
        // An unread steering message can become a notice at the same ordinal.
        if let Some(old) = self.users.remove(&item.ordinal) {
            let opener = self.openers.remove(&item.ordinal);
            if let Some(turn) = &old.turn_id
                && let Some(users) = self.turns.get_mut(turn)
            {
                users.remove(&item.ordinal);
                if users.is_empty() {
                    self.turns.remove(turn);
                } else if opener {
                    self.openers.insert(*users.first().unwrap());
                }
            }
        }
        if !matches!(item.kind, ItemKind::TurnEnd { .. }) {
            self.ends.remove(&item.ordinal);
        }
        if !matches!(item.kind, ItemKind::AgentMessage { .. })
            && let Some(previous) = self.answers.remove(&item.ordinal)
        {
            if previous.streaming {
                self.answer_ids.remove(&previous.id);
            }
            self.settled.remove(&item.ordinal);
        }
    }

    fn update_work(&mut self, item: &Item) {
        // Pages appended or prepended in order cannot replace any indexed row.
        let first = self.first.as_ref().map(|(ordinal, _)| *ordinal);
        if item.ordinal <= self.last && first.is_some_and(|n| n <= item.ordinal) {
            self.remove_replaced(item);
        }
        self.last = self.last.max(item.ordinal);
        if first.is_none_or(|n| item.ordinal <= n) {
            self.first = Some((item.ordinal, item.turn_id.clone()));
        }
        let unsettled = match &item.kind {
            ItemKind::AgentMessage { streaming, .. } | ItemKind::Reasoning { streaming, .. } => {
                *streaming
            }
            ItemKind::ToolCall(call) => matches!(
                call.status,
                arco_proto::ToolStatus::Pending | arco_proto::ToolStatus::InProgress
            ),
            ItemKind::Request(request) => request.resolution.is_none(),
            _ => false,
        };
        if unsettled {
            self.unsettled.insert(item.ordinal);
        } else {
            self.unsettled.remove(&item.ordinal);
        }
    }
    pub(crate) fn streaming_text(&self, ordinal: u64, id: &str) -> Option<&str> {
        let answer = self.answers.get(&ordinal)?;
        (answer.streaming && answer.id == id).then(|| answer.text.as_str())
    }

    pub fn delta(&mut self, id: &str, text: &str) {
        if let Some(ordinal) = self.answer_ids.get(id)
            && let Some(answer) = self.answers.get_mut(ordinal)
            && answer.streaming
            && let AnswerText::Owned(body) = &mut answer.text
        {
            body.push_str(text);
        }
    }
    pub(crate) fn is_answer(&self, ordinal: u64) -> bool {
        self.answers.contains_key(&ordinal)
    }
    pub(crate) fn answer_revision(&self, ordinal: u64) -> Option<u64> {
        self.answers.get(&ordinal).map(|answer| answer.replacement)
    }
    fn editable(&self, user: &Item, more: bool) -> bool {
        let Some(turn) = &user.turn_id else {
            return false;
        };
        !(more
            && self
                .first
                .as_ref()
                .is_some_and(|(_, first)| first.as_ref() == Some(turn)))
            && self.turns.get(turn).and_then(BTreeSet::first) == Some(&user.ordinal)
    }
    fn start(&self, end: u64) -> u64 {
        let boundary = self
            .ends
            .range(..end)
            .next_back()
            .map_or(0, |(n, _)| n.saturating_add(1));
        let user = self.openers.range(..=end).next_back().copied().unwrap_or(0);
        boundary.max(user)
    }
    fn answer(&self, end: u64, projection: &crate::work_projection::Projection) -> String {
        self.answers
            .range(self.start(end)..=end)
            .filter(|(n, answer)| {
                !answer.streaming
                    && !answer.text.as_str().trim().is_empty()
                    && !projection.is_preamble(**n)
            })
            .map(|(_, answer)| answer.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    }
    fn has_answer(&self, end: u64, projection: &crate::work_projection::Projection) -> bool {
        self.settled
            .range(self.start(end)..=end)
            .next_back()
            .is_some_and(|ordinal| !projection.is_preamble(*ordinal))
    }
    /// The complete answer at the end of a turn that is not over yet.
    fn closing(&self, ordinal: u64) -> bool {
        let follows = |last: Option<&u64>| last.is_none_or(|last| *last < ordinal);
        self.answers.keys().next_back() == Some(&ordinal)
            && self.settled.contains(&ordinal)
            && follows(self.ends.keys().next_back())
            && follows(self.users.keys().next_back())
    }
    fn fallback(&self, ordinal: u64, running: bool) -> bool {
        if !self.settled.contains(&ordinal) {
            return false;
        }
        let after = Excluded(ordinal);
        let next_user = self.openers.range((after, Unbounded)).next().copied();
        let end = next_user.map_or(Unbounded, Excluded);
        (next_user.is_some() || !running)
            && self.ends.range((Included(ordinal), end)).next().is_none()
            && self.settled.range((after, end)).next().is_none()
            && self
                .unsettled
                .range((Included(self.start(ordinal)), end))
                .next()
                .is_none()
    }
}
#[derive(Clone)]
pub(crate) enum Action {
    Edit(Item),
    Rewind(Item),
    Fork(Option<String>),
    Reply(String),
    Quote(String),
}
#[derive(Clone, Default)]
pub(crate) struct Caps {
    pub has_more: bool,
    pub fork: arco_proto::ForkCapabilities,
    pub edit: arco_proto::HistoryEditCapabilities,
    pub idle: bool,
    /// The agent is at work.
    pub running: bool,
    /// What still runs now that the last answer is complete.
    pub after_answer: Option<String>,
}

#[derive(Default)]
pub(crate) struct Edit {
    epoch: u64,
    pub target: Option<Target>,
}
impl Edit {
    pub(crate) fn rolling_back(&self, thread: &str) -> bool {
        self.target
            .as_ref()
            .is_some_and(|edit| edit.pending && !edit.rewind && edit.thread == thread)
    }
    /// Starts to count at `first`, so that no answer for another conversation fits.
    pub(crate) fn count_from(&mut self, first: u64) {
        self.epoch = first;
    }
}
pub(crate) struct Target {
    epoch: u64,
    shown: bool,
    thread: String,
    cwd: Option<String>,
    item: Item,
    last: String,
    rewind: bool,
    preview: bool,
    pending: bool,
    /// The images of the message are still being read. The agent forgets them with the message.
    loading: bool,
    /// The agent left processes running, and the reader decides whether they may end.
    leftover: bool,
    result: Option<arco_proto::rpc::RewindFilesResult>,
    error: String,
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Incomplete {
    Disconnected,
    Interrupted,
    Failed,
    NoAnswer,
    Unknown,
}

impl Index {
    /// Older summaries may omit the last turn. Never reuse an outcome from
    /// before a newer user message when the child is still being restored.
    pub(crate) fn finished_child(&self) -> Option<crate::child::Outcome> {
        use crate::child::Outcome;
        use arco_proto::StopReason;
        let (&id, item) = self.ends.last_key_value()?;
        if self
            .users
            .last_key_value()
            .is_some_and(|(&user, _)| user > id)
        {
            return None;
        }
        let ItemKind::TurnEnd { stop_reason, .. } = &item.kind else {
            return None;
        };
        Some(match stop_reason {
            StopReason::EndTurn => Outcome::Completed,
            StopReason::Cancelled => Outcome::Cancelled,
            StopReason::Error => Outcome::ChildError,
            StopReason::MaxTokens => Outcome::CutShort,
            StopReason::Refusal => Outcome::Refused,
        })
    }
    // Inspect the indexed tail only. A progress update before the last command
    // is not a final answer, and older pages cannot displace the newest turn.
    fn incomplete(&self, last_work: Option<u64>, may_be_running: bool) -> Option<Incomplete> {
        let answer = self.settled.last().copied();
        let user = self.users.last_key_value().map(|(n, _)| *n);
        let end = self.ends.last_key_value();
        let boundary = end.map(|(n, _)| *n);
        let activity = last_work.max(user).max(answer);
        if self.last_disconnect > activity.max(boundary) {
            return Some(Incomplete::Disconnected);
        }
        if activity > boundary {
            return (!may_be_running && last_work > answer.max(user))
                .then_some(Incomplete::Unknown);
        }
        let ItemKind::TurnEnd { stop_reason, .. } = &end?.1.kind else {
            return None;
        };
        use arco_proto::StopReason;
        match stop_reason {
            StopReason::Cancelled => Some(Incomplete::Interrupted),
            StopReason::Error => Some(Incomplete::Failed),
            StopReason::EndTurn if last_work.max(user) > answer => {
                // Codex finishes live streams before TurnEnd. The UI may still be revealing one.
                let flowing = may_be_running
                    && self.answers.last_key_value().is_some_and(|(&at, message)| {
                        message.streaming && Some(at) > activity && Some(at) < boundary
                    });
                (!flowing).then_some(Incomplete::NoAnswer)
            }
            _ => None,
        }
    }
}

pub(crate) fn format_duration(ms: u64) -> String {
    let seconds = ((ms as u128 + 500) / 1000) as u64;
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m {}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h {}m", seconds / 3600, seconds / 60 % 60)
    }
}
fn format_tokens(value: Option<u64>) -> String {
    let Some(value) = value else {
        return "–".into();
    };
    if value < 1000 {
        return value.to_string();
    }
    if value < 10_000 {
        let tenths = (value + 50) / 100;
        if tenths % 10 == 0 {
            format!("{}k", tenths / 10)
        } else {
            format!("{}.{:01}k", tenths / 10, tenths % 10)
        }
    } else if value < 1_000_000 {
        format!("{}k", (value + 500) / 1000)
    } else {
        let tenths = (value as u128 + 50_000) / 100_000;
        if tenths.is_multiple_of(10) {
            format!("{}M", tenths / 10)
        } else {
            format!("{}.{:01}M", tenths / 10, tenths % 10)
        }
    }
}
pub(crate) fn quote(text: &str) -> String {
    let text = text.trim();
    let mut quoted = String::with_capacity(text.len());
    let mut blank = false;
    // lines() already handles CRLF. Split only the remaining bare carriage returns.
    for line in text.lines().flat_map(|line| line.split('\r')) {
        let empty = line.trim().is_empty();
        if empty && blank {
            continue;
        }
        blank = empty;
        if !quoted.is_empty() {
            quoted.push('\n');
        }
        quoted.push('>');
        if !empty {
            quoted.push(' ');
            quoted.push_str(line);
        }
    }
    quoted
}

#[path = "history_actions/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "history_actions/controls.rs"]
mod controls;
pub(crate) use controls::message_row;
#[cfg(test)]
pub(crate) use controls::row;
pub(crate) use controls::row_with_message;
#[path = "history_actions/actions.rs"]
mod actions;
