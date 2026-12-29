//! Tracks delivery of the parent's task and follow-ups, matches them to completed turns, and
//! queues completion notices for the parent. Replies remain available to read separately.
use super::child_news::ChildNews;
use super::{
    Arc, BTreeMap, ChildTurnResult, Core, Duration, Item, ItemKind, MessageSource, StopReason,
    Thread, ThreadStatus, Timeline,
};
use crate::home::{ChildRecord, UnreadTurn};
use std::{collections::BTreeSet, ops::Range};
use tokio::sync::Notify;

/// A session can report idle shortly before the end of its turn arrives. An agent can also take up
/// a message in a turn of its own if it came with the last word of the one before.
pub(super) const SETTLE: Duration = Duration::from_secs(3);
/// How many answered questions keep their delivery status, and how many unread turns are kept for
/// a child that goes on by itself.
const KEPT: usize = 64;

/// Why somebody looks for answers now.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Look {
    /// Something happened.
    Event,
    /// A turn has just ended. The agent has not said yet whether it goes on.
    TurnEnd,
    /// Whatever was on its way had the time to arrive.
    Settled,
}

/// What the parent asked of this child.
#[derive(Default)]
pub(super) struct Asks {
    list: Vec<Ask>,
    next: u64,
    /// A refusal of any of these messages must not start this child again.
    stopped_through: u64,
    /// The turns, counted from 1, that answer the parent and that it has not read yet.
    pub unread: BTreeSet<u32>,
    /// The turn that the parent read last. The rest of a long text is looked for there.
    pub last_read: Option<u32>,
    /// A message that the child did not confirm. It may have it, so it is not sent again.
    pub unconfirmed: Option<u64>,
    /// Wakes delivery and stop checks when a request or turn changes.
    pub changed: Arc<Notify>,
    /// The unread turns as they were counted before the history is read again.
    pub stored: Option<Vec<UnreadTurn>>,
    /// How many turns were over when somebody last looked. `None` until the history is known.
    pub seen: Option<usize>,
    /// Stops and early reads of turns waiting for their receipts. Cleared on history replay.
    pub ended_by_parent: Option<BTreeMap<u32, ParentStop>>,
    /// The numbers that turns had then, with those that they have now.
    moved: BTreeMap<u32, u32>,
    /// Something will look again once the timeline had time to settle.
    timer: bool,
}

#[derive(Default)]
pub(super) struct ParentStop {
    pending: usize,
    /// The parent stopped this turn or has already read it.
    quiet: bool,
}

pub(super) struct Ask {
    pub id: u64,
    /// The parent wrote it after the task.
    follow_up: bool,
    notice: Notice,
    told: bool,
    pub stage: Stage,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Notice {
    /// The message tool is still checking delivery.
    Pending,
    Notify,
    Silent,
}

impl Ask {
    fn open(&self) -> bool {
        matches!(self.stage, Stage::Waiting | Stage::Sent { .. })
    }

    pub fn tell(&self) -> bool {
        self.notice == Notice::Notify
    }
}

#[derive(Clone)]
pub(super) enum Stage {
    /// In the inbox of the child.
    Waiting,
    /// The child has it. Its message is at this position or later.
    Sent { at: usize, joined: bool },
    /// By this turn, counted from 1. The agent took the message up there, or ended without that.
    Answered {
        turn: u32,
        took_up: bool,
        joined: bool,
    },
    /// The child never got it, for this reason.
    Lost(String),
}

/// A turn of a conversation: the range of its items, without the one that ends it.
pub(super) struct Turn {
    pub items: Range<usize>,
    /// `None` while it runs, and for one that broke off.
    pub end: Option<StopReason>,
}

impl Turn {
    pub fn result(&self, status: ThreadStatus) -> ChildTurnResult {
        match self.end {
            Some(StopReason::EndTurn) => ChildTurnResult::Ended,
            Some(StopReason::Cancelled) => ChildTurnResult::Stopped,
            Some(_) => ChildTurnResult::Failed,
            None if status == ThreadStatus::Error => ChildTurnResult::Failed,
            None => ChildTurnResult::Stopped,
        }
    }
}

impl Asks {
    fn quiet_turn(&self, turn: u32) -> bool {
        self.ended_by_parent
            .as_ref()
            .and_then(|stops| stops.get(&turn))
            .is_some_and(|stop| stop.quiet)
    }

    pub fn stop_messages(&mut self) {
        self.stopped_through = self.next;
    }

    pub fn stopped(&self, id: u64) -> bool {
        id <= self.stopped_through
    }

    pub fn add(&mut self, follow_up: bool, notice: Notice, stage: Stage) -> u64 {
        if self.list.len() >= KEPT {
            let done = |ask: &Ask| matches!(ask.stage, Stage::Answered { .. } | Stage::Lost(_));
            if let Some(at) = self.list.iter().position(done) {
                self.list.remove(at);
            }
        }
        self.next += 1;
        self.list.push(Ask {
            id: self.next,
            follow_up,
            notice,
            told: false,
            stage,
        });
        self.next
    }

    pub fn get(&self, id: u64) -> Option<&Ask> {
        self.list.iter().find(|ask| ask.id == id)
    }

    pub fn set(&mut self, id: u64, stage: Stage) {
        if let Some(ask) = self.list.iter_mut().find(|ask| ask.id == id) {
            ask.stage = stage;
        }
        self.changed.notify_waiters();
    }

    pub fn remove(&mut self, id: u64) {
        self.list.retain(|ask| ask.id != id);
    }

    /// The latest question that has no answer yet.
    pub fn open(&self) -> Option<u64> {
        self.list
            .iter()
            .rev()
            .find(|ask| ask.open())
            .map(|ask| ask.id)
    }

    pub fn needs_recovery(&self) -> bool {
        self.list
            .iter()
            .any(|ask| ask.notice != Notice::Silent && ask.open())
    }

    /// The latest question that the child has and that no turn has answered yet.
    pub fn on_its_way(&self) -> Option<u64> {
        let sent = |ask: &&Ask| matches!(ask.stage, Stage::Sent { .. });
        self.list.iter().rev().find(sent).map(|ask| ask.id)
    }

    /// The parent ends the running turn itself, so nothing that it asked for there has an answer.
    /// Returns what that was, for the case that the turn goes on.
    pub fn take_sent(&mut self) -> Vec<Ask> {
        let (sent, others) = std::mem::take(&mut self.list)
            .into_iter()
            .partition(|ask| matches!(ask.stage, Stage::Sent { .. }));
        self.list = others;
        sent
    }

    /// Puts questions back whose turn was not ended after all.
    pub fn restore(&mut self, sent: Vec<Ask>) {
        self.list.extend(sent);
        self.list.sort_by_key(|ask| ask.id);
    }

    /// Whether this turn, counted from 1, answers something that the parent asked.
    fn answered_by(&self, turn: u32) -> bool {
        let answers =
            |ask: &Ask| matches!(ask.stage, Stage::Answered { turn: by, .. } if by == turn);
        self.list.iter().any(answers)
    }

    /// Whether this turn ended without taking up something that the parent wrote after the task.
    pub fn passed_over(&self, turn: u32) -> bool {
        let passed = |ask: &Ask| matches!(ask.stage, Stage::Answered { turn: by, took_up: false, .. } if by == turn);
        self.list.iter().any(|ask| ask.follow_up && passed(ask))
    }

    /// Whether the parent has not read this turn yet, which can have been counted before the history
    /// was read again.
    fn waits_for_parent(&self, turn: u32) -> bool {
        let now = self.moved.get(&turn).copied().unwrap_or(turn);
        let mut stored = self.stored.iter().flatten();
        self.unread.contains(&now) || stored.any(|unread| unread.turn == turn)
    }

    /// Why the last message of the parent did not reach the child, if it did not.
    pub fn lost(&self) -> Option<&str> {
        match &self.list.last()?.stage {
            Stage::Lost(why) => Some(why),
            _ => None,
        }
    }
}

fn begins_turn(item: &Item) -> bool {
    matches!(
        item.kind,
        ItemKind::UserMessage { .. }
            | ItemKind::AgentMessage { .. }
            | ItemKind::Reasoning { .. }
            | ItemKind::ToolCall(_)
    )
}

/// Whether the user began a turn of a child, or its parent did. `None` if nobody asked for it: the
/// agent went on by itself, or a message of Arco set it to work. A message that joined it later
/// does not count.
fn begun_by(turn: &[Item]) -> Option<bool> {
    match &turn.iter().find(|item| begins_turn(item))?.kind {
        ItemKind::UserMessage { from: None, .. } => Some(true),
        ItemKind::UserMessage {
            from: Some(MessageSource::Parent { .. }),
            ..
        } => Some(false),
        _ => None,
    }
}

/// Whether the first of these turns of a child is the user's and not its parent's. The newest comes
/// first. One that nobody asked for goes on with the one before.
pub(super) fn led_by_user<'a>(turns: impl Iterator<Item = &'a [Item]>) -> bool {
    let mut turns = turns.peekable();
    while let Some(turn) = turns.next() {
        // The first turn is the parent's, though an agent may not show what it was started with.
        if turns.peek().is_none() {
            break;
        }
        if let Some(users) = begun_by(turn) {
            return users;
        }
    }
    false
}

impl Timeline {
    pub(super) fn begin_parent_stop(&mut self) -> Option<u32> {
        if !self.active() {
            return None;
        }
        let turn = self.ended_turns() + 1;
        let stops = self.asks.ended_by_parent.get_or_insert_default();
        stops.entry(turn).or_default().pending += 1;
        Some(turn)
    }

    pub(super) fn finish_parent_stop(&mut self, turn: u32, taken: bool) {
        if let Some(stops) = &mut self.asks.ended_by_parent
            && let Some(stop) = stops.get_mut(&turn)
        {
            stop.quiet |= taken;
            stop.pending = stop.pending.saturating_sub(1);
        }
    }

    /// The turns of this conversation, the oldest first.
    fn turn_ranges(&self) -> impl Iterator<Item = Turn> + '_ {
        let mut start = 0;
        self.items
            .split_inclusive(|item| matches!(item.kind, ItemKind::TurnEnd { .. }))
            .filter_map(move |items| {
                let from = start;
                start += items.len();
                let end = match &items.last()?.kind {
                    ItemKind::TurnEnd { stop_reason, .. } => Some(*stop_reason),
                    _ if items.iter().any(begins_turn) => None,
                    _ => return None, // A notice alone is no turn.
                };
                Some(Turn {
                    items: from..start - usize::from(end.is_some()),
                    end,
                })
            })
    }

    pub(super) fn turns(&self) -> Vec<Turn> {
        self.turn_ranges().collect()
    }

    /// Counts the turns that are over once the history is known. What ends from here on is looked
    /// at.
    pub(super) fn count_turns(&mut self) {
        let child = self.family.parent.is_some() && !self.paged_history;
        if child && self.asks.seen.is_none() {
            self.asks.seen = Some(self.ended_turns() as usize);
        }
    }

    /// How many turns are over.
    pub(super) fn ended_turns(&self) -> u32 {
        let active = self.active();
        let ended = self
            .turn_ranges()
            .filter(|turn| !active || turn.end.is_some());
        u32::try_from(ended.count()).unwrap_or(u32::MAX)
    }

    pub(super) fn ended_in(&self, turns: &[Turn]) -> u32 {
        let running = self.active() && turns.last().is_some_and(|turn| turn.end.is_none());
        u32::try_from(turns.len() - usize::from(running)).unwrap_or(u32::MAX)
    }

    /// The unread turns, so that they are known again in another reading of the history.
    pub(super) fn unread_turns(&self) -> Vec<UnreadTurn> {
        let turns = if self.asks.stored.is_none() && !self.asks.unread.is_empty() {
            self.turns()
        } else {
            Vec::new()
        };
        self.unread_in(&turns)
    }

    pub(super) fn unread_in(&self, turns: &[Turn]) -> Vec<UnreadTurn> {
        if let Some(stored) = &self.asks.stored {
            return stored.clone();
        }
        let unread = self.asks.unread.iter().map(|turn| UnreadTurn {
            turn: *turn,
            reply: (turns.get(*turn as usize - 1)).and_then(|turn| self.reply_digest(turn)),
        });
        unread.collect()
    }

    fn reply_digest(&self, turn: &Turn) -> Option<String> {
        Some(super::family::digest(self.texts(turn).first()?))
    }

    /// Looks up the unread turns in a history that was read again.
    pub(super) fn recount(&mut self) {
        let Some(stored) = &self.asks.stored else {
            return;
        };
        let turns = if self.paged_history || stored.is_empty() {
            Vec::new()
        } else {
            self.turns()
        };
        self.recount_in(&turns);
    }

    pub(super) fn recount_in(&mut self, turns: &[Turn]) {
        if self.paged_history {
            return;
        }
        let Some(stored) = self.asks.stored.take() else {
            return;
        };
        for UnreadTurn { turn, reply } in stored {
            let same = |n: &usize| self.reply_digest(&turns[*n]) == reply;
            let known = Some(turn as usize - 1).filter(|n| *n < turns.len());
            let found = known.filter(same);
            let found = found.or_else(|| (0..turns.len()).rev().find(same));
            let now = found.or(known).or(turns.len().checked_sub(1));
            let now = now.map_or(turn, |n| u32::try_from(n + 1).unwrap_or(turn));
            self.asks.moved.insert(turn, now);
            self.asks.unread.insert(now);
        }
    }

    /// Whether the agent said or did something there.
    fn worked(&self, items: Range<usize>) -> bool {
        self.items[items].iter().any(|item| match &item.kind {
            ItemKind::AgentMessage { text, .. } => !text.trim().is_empty(),
            ItemKind::Reasoning { .. } | ItemKind::ToolCall(_) => true,
            _ => false,
        })
    }

    /// Where the first message at position `at` or later stands. The parent's own goes before one that
    /// the user wrote at the same moment.
    fn message_from(&self, at: usize) -> Option<usize> {
        let places = at..self.items.len();
        let written = |at: &usize, parents: bool| match &self.items[*at].kind {
            ItemKind::UserMessage { from, .. } => {
                !parents || matches!(from, Some(MessageSource::Parent { .. }))
            }
            _ => false,
        };
        (places.clone().find(|at| written(at, true)))
            .or_else(|| places.clone().find(|at| written(at, false)))
    }

    /// The turn that answers a message at position `at` or later, and whether the agent took the
    /// message up there. `None` as long as that is open: a turn that had just said its last word
    /// does not answer what came then, and the next one may.
    fn answering(&self, turns: &[Turn], at: usize, look: Look) -> Option<(usize, bool)> {
        let settled = look == Look::Settled && !self.active();
        let over = |turn: &Turn| turn.end.is_some() || settled;
        let message = self.message_from(at);
        // An agent may not show what it was started with.
        let Some(after) = message.map(|at| at + 1).or((at == 0).then_some(0)) else {
            let last = turns.len().checked_sub(1)?;
            return settled.then_some((last, false));
        };
        let took_up = |turn: &Turn| {
            let from = turn.items.start.max(after);
            from < turn.items.end && self.worked(from..turn.items.end)
        };
        // Claude and Pi name a turn after the message that it is about. That can be one that came
        // too late for the turn in which it is shown.
        let own = message.and_then(|at| {
            let id = Some(&self.items[at].id);
            let about = |turn: &Turn| {
                let mut items = self.items[turn.items.clone()].iter();
                items.any(|item| item.turn_id.as_ref() == id)
            };
            turns.iter().position(about)
        });
        let n = own.or_else(|| turns.iter().position(|turn| turn.items.end >= after))?;
        let turn = turns.get(n).filter(|turn| over(turn))?;
        let joined = own.is_none() && self.worked(turn.items.start..after.min(turn.items.end));
        if !joined || turn.end != Some(StopReason::EndTurn) {
            return Some((n, !joined || took_up(turn)));
        }
        let next = turns.get(n + 1);
        if took_up(turn) {
            // The agent can have written this before it saw the message. If it goes on with that
            // now, it says so right after the end of the turn.
            let open = self.active() || look == Look::TurnEnd;
            return (next.is_some() || !open).then_some((n, true));
        }
        match next {
            Some(next) => over(next).then(|| (n + 1, took_up(next))),
            None => settled.then_some((n, false)),
        }
    }

    /// Finds the answers to what the parent asked, and returns what it has to be told.
    fn settle(&mut self, look: Look, turns: &mut Vec<Turn>) -> Vec<ChildNews> {
        // An answer may already be available when the last stop is refused.
        if self.asks.on_its_way().is_none() && self.asks.ended_by_parent.is_none() {
            return Vec::new();
        }
        if turns.is_empty()
            && !self.active()
            && (self.summary.failed() || look == Look::Settled || self.asks.answered_by(1))
        {
            // The agent broke off before it showed anything.
            turns.push(Turn {
                items: 0..self.items.len(),
                end: self.summary.failed().then_some(StopReason::Error),
            });
        }
        let mut asks = std::mem::take(&mut self.asks.list);
        for ask in &mut asks {
            let Stage::Sent { at, joined } = ask.stage else {
                continue;
            };
            let Some((n, took_up)) = self.answering(turns, at, look) else {
                continue;
            };
            let turn = u32::try_from(n + 1).unwrap_or(u32::MAX);
            ask.stage = Stage::Answered {
                turn,
                took_up,
                joined,
            };
            if !self.asks.quiet_turn(turn) {
                self.asks.unread.insert(turn);
            }
        }
        self.asks.list = asks;
        self.untold(turns)
    }

    /// Looks at the turns that ended since the last look and that nobody asked for. The agent went
    /// on by itself, for example because a command in the background was done, or news of its own
    /// children set it to work. Such a turn belongs to whoever the one before it was for. Returns
    /// what the parent has to be told, and whether the turn before is still to be read.
    pub(super) fn settle_own_turns(
        &mut self,
        look: Look,
        turns: &[Turn],
    ) -> Vec<(ChildNews, bool)> {
        // The last turn can still answer a message that is on its way.
        if self.asks.on_its_way().is_some() {
            return Vec::new();
        }
        let open = |turn: &Turn| turn.end.is_none() && look != Look::Settled;
        let mut over = turns.len() - usize::from(turns.last().is_some_and(open));
        // A refusal can arrive after the end. Leave that turn for the receipt to settle.
        if let Some(stops) = &self.asks.ended_by_parent
            && let Some((&turn, _)) = stops.iter().find(|(_, stop)| stop.pending > 0)
        {
            over = over.min(turn as usize - 1);
        }
        let Some(seen) = self.asks.seen.replace(over) else {
            return Vec::new();
        };
        let mut news = Vec::new();
        for n in seen.max(1)..over {
            let turn = u32::try_from(n + 1).unwrap_or(u32::MAX);
            let items = |turn: &Turn| &self.items[turn.items.clone()];
            if self.asks.quiet_turn(turn)
                || self.asks.answered_by(turn)
                || begun_by(items(&turns[n])).is_some()
                || led_by_user(turns[..n].iter().rev().map(items))
                || !self.worked(turns[n].items.clone())
            {
                continue;
            }
            let behind = self.asks.unread.range(..turn).next().is_some();
            self.asks.unread.insert(turn);
            // A child can go on by itself for as long as it likes, and its parent never read it.
            if self.asks.unread.len() > KEPT {
                self.asks.unread.pop_first();
            }
            news.push((self.news_of(turn, &turns[n], None), behind));
        }
        if let Some(stops) = &mut self.asks.ended_by_parent {
            stops.retain(|turn, _| *turn as usize > over);
            if stops.is_empty() {
                self.asks.ended_by_parent = None;
            }
        }
        news
    }

    /// What the parent has to be told now. A turn is told of once. So this waits until it is known
    /// what became of a message that joined the turn.
    fn untold(&mut self, turns: &[Turn]) -> Vec<ChildNews> {
        if self.asks.on_its_way().is_some() {
            return Vec::new();
        }
        let mut news = BTreeMap::new();
        let unread = &self.asks.unread;
        let stops = self.asks.ended_by_parent.as_ref();
        for ask in &mut self.asks.list {
            let Stage::Answered { turn, took_up, .. } = ask.stage else {
                continue;
            };
            if ask.told || !unread.contains(&turn) {
                continue;
            }
            if let Some(stop) = stops.and_then(|stops| stops.get(&turn)) {
                ask.told = stop.quiet;
                if ask.told || stop.pending > 0 {
                    continue;
                }
            }
            let (tell, answered) = news.entry(turn).or_insert((false, None));
            *tell |= ask.tell();
            if ask.follow_up {
                *answered = Some(took_up && answered.unwrap_or(true));
            }
        }
        news.retain(|_, (tell, _)| *tell);
        for ask in &mut self.asks.list {
            let about =
                |turn: &u32| matches!(ask.stage, Stage::Answered { turn: by, .. } if by == *turn);
            ask.told |= news.keys().any(about);
        }
        news.into_iter()
            .filter_map(|(turn, (_, answered))| {
                Some(self.news_of(turn, turns.get(turn as usize - 1)?, answered))
            })
            .collect()
    }

    /// Says that something the parent wrote never reached this child.
    fn lost_words(&self) -> ChildNews {
        ChildNews {
            child: self.summary.id.clone(),
            turn: None,
            result: ChildTurnResult::Failed,
            answered: Some(false),
        }
    }

    /// Marks a follow-up as undelivered and returns a notice if reporting is enabled.
    pub(super) fn lose(&mut self, id: u64, why: &str) -> Option<ChildNews> {
        self.asks.set(id, Stage::Lost(why.into()));
        let told = self.asks.get(id).is_some_and(|ask| ask.tell() && !ask.told);
        told.then(|| self.lost_words())
    }

    fn news_of(&self, number: u32, turn: &Turn, answered: Option<bool>) -> ChildNews {
        let result = turn.result(self.status);
        ChildNews {
            child: self.summary.id.clone(),
            turn: Some(number),
            result,
            answered: answered.filter(|_| result == ChildTurnResult::Ended),
        }
    }
}

impl Thread {
    /// Registers the submitted first task and requests a completion notice.
    pub(super) fn register_initial_task(self: &Arc<Self>) -> u64 {
        let task = Stage::Sent {
            at: 0,
            joined: false,
        };
        let id = self
            .state
            .lock()
            .unwrap()
            .asks
            .add(false, Notice::Notify, task);
        self.save_family();
        // A fast child can be done by now.
        self.settle_asks(Look::Event);
        id
    }

    /// Enables reporting after the follow-up's delivery check and posts any result already known.
    pub(super) fn tell_of(self: &Arc<Self>, id: u64) {
        let news = {
            let mut state = self.state.lock().unwrap();
            let Some(ask) = state.asks.list.iter_mut().find(|ask| ask.id == id) else {
                return;
            };
            if ask.notice != Notice::Pending {
                return;
            }
            ask.notice = Notice::Notify;
            if matches!(ask.stage, Stage::Lost(_)) {
                vec![state.lost_words()]
            } else {
                let turns = state.turns();
                state.untold(&turns)
            }
        };
        self.tell_parent(news, false);
    }

    /// Looks whether a turn of this child has answered its parent.
    pub(super) fn settle_asks(self: &Arc<Self>, look: Look) {
        let (news, own, look_again, seen) = {
            let mut state = self.state.lock().unwrap();
            state.asks.changed.notify_waiters();
            // Nothing is over while the agent works, and a look goes through the whole timeline.
            if state.family.parent.is_none() || state.active() {
                return;
            }
            let mut turns = state.turns();
            state.recount_in(&turns);
            let before = (state.asks.on_its_way(), state.asks.unread.len());
            let ended = turns.len();
            let news = state.settle(look, &mut turns);
            let own = state.settle_own_turns(look, &turns);
            let open = state.asks.on_its_way();
            let changed =
                before != (open, state.asks.unread.len()) || state.has_uncounted_turns(ended);
            let open = open.is_some();
            let look_again = open && !std::mem::replace(&mut state.asks.timer, open);
            let seen = state.items.len();
            if changed {
                // An answer before the first item has a turn for reporting only.
                self.save_family_from(state, &turns[..ended]);
            }
            (news, own, look_again, seen)
        };
        self.tell_parent(news, false);
        for (news, behind) in own {
            self.tell_parent([news], behind);
        }
        if look_again {
            let child = Arc::downgrade(self);
            tokio::spawn(async move {
                tokio::time::sleep(SETTLE).await;
                let Some(child) = child.upgrade() else { return };
                let quiet = {
                    let mut state = child.state.lock().unwrap();
                    state.asks.timer = false;
                    state.items.len() == seen
                };
                child.settle_asks(if quiet { Look::Settled } else { Look::Event });
            });
        }
    }

    /// Tells the conversation whose agent started this child. For `behind` see
    /// [`Thread::post_news`].
    pub(super) fn tell_parent(&self, news: impl IntoIterator<Item = ChildNews>, behind: bool) {
        let parent = self.state.lock().unwrap().family.parent.clone();
        if let (Some(core), Some(parent)) = (self.core.upgrade(), parent) {
            for one in news {
                core.tell_parent(&parent, one, behind);
            }
        }
    }

    /// The parent has read this turn, so nobody has to tell it any more, and a failure there needs
    /// nobody's attention. One of a turn that the user began still needs theirs. `named` are the
    /// turns that the answer said are still to be read.
    pub(super) fn turn_was_read(self: &Arc<Self>, turn: u32, named: &BTreeSet<u32>) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        let (id, parent) = {
            let mut state = self.state.lock().unwrap();
            state.asks.last_read = Some(turn);
            // A later delivery or stop receipt can still settle this turn.
            if state.asks.on_its_way().is_some()
                || state
                    .asks
                    .ended_by_parent
                    .as_ref()
                    .is_some_and(|stops| stops.range(..=turn).next().is_some())
            {
                let stops = state
                    .asks
                    .ended_by_parent
                    .get_or_insert_with(Default::default);
                stops.entry(turn).or_default().quiet = true;
            }
            // A child that broke off before it showed anything has no turn to count.
            let turns = state.turns();
            let latest = state.ended_in(&turns) <= turn;
            let users = (state.summary.last_turn.as_ref()).is_some_and(|turn| turn.for_user);
            if latest && !users && state.summary.unseen_failure_id.take().is_some() {
                state.changed_without_bump(&core);
            }
            let id = state.summary.id.clone();
            let parent = state.family.parent.clone();
            if state.asks.unread.remove(&turn) {
                self.save_family_from(state, &turns);
            }
            (id, parent)
        };
        if let Some(parent) = parent {
            core.turn_was_read(&parent, &id, turn, named);
        }
    }
}

impl Core {
    /// Whether a parent still has to hear of a turn or a failed start.
    pub(super) fn is_unread(&self, news: &ChildNews) -> bool {
        let Some(turn) = news.turn else {
            return !super::child_manage::is_ticket(&news.child)
                || !self.child_tools.starts.failure_was_read(&news.child);
        };
        if let Some(child) = self.sessions.get(&news.child) {
            return child.state.lock().unwrap().asks.waits_for_parent(turn);
        }
        self.home.read_state(|state| {
            let child = state.threads.get(&news.child);
            child.is_some_and(|child| {
                let record = child.child.as_ref();
                let waits =
                    |record: &ChildRecord| record.unread.iter().any(|unread| unread.turn == turn);
                !child.deleted && record.is_none_or(waits)
            })
        })
    }
}
