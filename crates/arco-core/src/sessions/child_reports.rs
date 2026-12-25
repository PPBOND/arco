//! Keeps what the agent of a parent asked of a child session until one of the child's turns has
//! answered it. A call that waits gets the answer itself. Otherwise Arco tells the parent.
use super::child_news::ChildNews;
use super::{
    Arc, BTreeMap, ChildTurnResult, Core, Duration, ItemKind, MessageSource, StopReason, Thread,
    ThreadStatus, Timeline,
};
use crate::home::{ChildRecord, UnreadTurn};
use std::{collections::BTreeSet, ops::Range};
use tokio::sync::Notify;

/// A session can report idle shortly before the end of its turn arrives. An agent can also take up
/// a message in a turn of its own if it came with the last word of the one before.
pub(super) const SETTLE: Duration = Duration::from_secs(3);
/// How many answered questions are kept for calls that still wait for them.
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
    /// The turns, counted from 1, that answer the parent and that it has not read yet.
    pub unread: BTreeSet<u32>,
    /// The turn that the parent read last. The rest of a long text is looked for there.
    pub last_read: Option<u32>,
    /// A message that the child did not confirm. It may have it, so it is not sent again.
    pub unconfirmed: Option<u64>,
    /// Wakes the calls that wait for an answer.
    pub changed: Arc<Notify>,
    /// The unread turns as they were counted before the history is read again.
    pub stored: Option<Vec<UnreadTurn>>,
    /// The numbers that turns had then, with those that they have now.
    moved: BTreeMap<u32, u32>,
    /// Something will look again once the timeline had time to settle.
    timer: bool,
}

pub(super) struct Ask {
    pub id: u64,
    /// The parent wrote it after the task.
    follow_up: bool,
    /// No call waits for the answer, so Arco has to tell the parent.
    pub tell: bool,
    told: bool,
    pub stage: Stage,
}

#[derive(Clone)]
pub(super) enum Stage {
    /// In the inbox of the child.
    Waiting,
    /// The child has it. Its message is at this position or later.
    Sent { at: usize, joined: bool },
    /// By this turn, counted from 1. The agent took the message up there, or ended without that.
    Answered { turn: u32, took_up: bool },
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
    pub fn add(&mut self, follow_up: bool, tell: bool, stage: Stage) -> u64 {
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
            tell,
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
        let open = |ask: &&Ask| matches!(ask.stage, Stage::Waiting | Stage::Sent { .. });
        self.list.iter().rev().find(open).map(|ask| ask.id)
    }

    /// The latest question that the child has and that no turn has answered yet.
    pub fn on_its_way(&self) -> Option<u64> {
        let sent = |ask: &&Ask| matches!(ask.stage, Stage::Sent { .. });
        self.list.iter().rev().find(sent).map(|ask| ask.id)
    }

    /// The parent ends the running turn itself, so nothing that it asked for there has an answer.
    pub fn drop_sent(&mut self) {
        self.list
            .retain(|ask| !matches!(ask.stage, Stage::Sent { .. }));
    }

    /// Whether this turn ended without taking up something that the parent wrote after the task.
    pub fn passed_over(&self, turn: u32) -> bool {
        let passed = |ask: &Ask| matches!(ask.stage, Stage::Answered { turn: by, took_up: false } if by == turn);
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

impl Timeline {
    /// The turns of this conversation, the oldest first.
    pub(super) fn turns(&self) -> Vec<Turn> {
        let mut turns = Vec::new();
        let mut start = 0;
        for (at, item) in self.items.iter().enumerate() {
            if let ItemKind::TurnEnd { stop_reason, .. } = &item.kind {
                turns.push(Turn {
                    items: start..at,
                    end: Some(*stop_reason),
                });
                start = at + 1;
            }
        }
        // A notice alone is no turn.
        let begun = |kind: &ItemKind| {
            matches!(
                kind,
                ItemKind::UserMessage { .. }
                    | ItemKind::AgentMessage { .. }
                    | ItemKind::Reasoning { .. }
                    | ItemKind::ToolCall(_)
            )
        };
        if self.items[start..].iter().any(|item| begun(&item.kind)) {
            turns.push(Turn {
                items: start..self.items.len(),
                end: None,
            });
        }
        turns
    }

    /// How many turns are over.
    pub(super) fn ended_turns(&self) -> u32 {
        let turns = self.turns();
        let running = self.active() && turns.last().is_some_and(|turn| turn.end.is_none());
        u32::try_from(turns.len() - usize::from(running)).unwrap_or(u32::MAX)
    }

    /// The unread turns, so that they are known again in another reading of the history.
    pub(super) fn unread_turns(&self) -> Vec<UnreadTurn> {
        if let Some(stored) = &self.asks.stored {
            return stored.clone();
        }
        if self.asks.unread.is_empty() {
            return Vec::new();
        }
        let turns = self.turns();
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
        if self.paged_history {
            return;
        }
        let Some(stored) = self.asks.stored.take() else {
            return;
        };
        let turns = if stored.is_empty() {
            Vec::new()
        } else {
            self.turns()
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
    fn settle(&mut self, look: Look) -> Vec<ChildNews> {
        if self.asks.on_its_way().is_none() {
            return Vec::new();
        }
        let mut turns = self.turns();
        if turns.is_empty() && look == Look::Settled && !self.active() {
            // The agent broke off before it showed anything.
            turns.push(Turn {
                items: 0..self.items.len(),
                end: None,
            });
        }
        let mut asks = std::mem::take(&mut self.asks.list);
        for ask in &mut asks {
            let Stage::Sent { at, .. } = ask.stage else {
                continue;
            };
            let Some((n, took_up)) = self.answering(&turns, at, look) else {
                continue;
            };
            let turn = u32::try_from(n + 1).unwrap_or(u32::MAX);
            ask.stage = Stage::Answered { turn, took_up };
            self.asks.unread.insert(turn);
        }
        self.asks.list = asks;
        self.untold(&turns)
    }

    /// What the parent has to be told now. A turn is told of once. So this waits until it is known
    /// what became of a message that joined the turn.
    fn untold(&mut self, turns: &[Turn]) -> Vec<ChildNews> {
        if self.asks.on_its_way().is_some() {
            return Vec::new();
        }
        let mut news = BTreeMap::new();
        let unread = &self.asks.unread;
        for ask in &mut self.asks.list {
            let Stage::Answered { turn, took_up } = ask.stage else {
                continue;
            };
            if ask.told || !unread.contains(&turn) {
                continue;
            }
            let (tell, answered) = news.entry(turn).or_insert((false, None));
            *tell |= ask.tell;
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

    /// Gives up on something that the parent wrote. Returns what it has to be told if no call
    /// waits for that.
    pub(super) fn lose(&mut self, id: u64, why: &str) -> Option<ChildNews> {
        self.asks.set(id, Stage::Lost(why.into()));
        let told = self.asks.get(id).is_some_and(|ask| ask.tell);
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
    /// Notes something that the parent asked, and returns its number.
    pub(super) fn ask(self: &Arc<Self>, follow_up: bool, tell: bool, stage: Stage) -> u64 {
        let id = self.state.lock().unwrap().asks.add(follow_up, tell, stage);
        self.save_family();
        // A fast child can be done by now.
        self.settle_asks(Look::Event);
        id
    }

    /// No call waits for the answer to this any more. The parent is told when there is one.
    pub(super) fn tell_of(self: &Arc<Self>, id: u64) {
        let news = {
            let mut state = self.state.lock().unwrap();
            let Some(ask) = state.asks.list.iter_mut().find(|ask| ask.id == id) else {
                return;
            };
            if std::mem::replace(&mut ask.tell, true) {
                return;
            }
            if matches!(ask.stage, Stage::Lost(_)) {
                vec![state.lost_words()]
            } else {
                let turns = state.turns();
                state.untold(&turns)
            }
        };
        self.tell_parent(news);
    }

    /// Looks whether a turn of this child has answered its parent.
    pub(super) fn settle_asks(self: &Arc<Self>, look: Look) {
        let (news, changed, look_again, seen) = {
            let mut state = self.state.lock().unwrap();
            state.asks.changed.notify_waiters();
            // Nothing is over while the agent works, and a look goes through the whole timeline.
            if state.family.parent.is_none() || state.active() {
                return;
            }
            state.recount();
            let before = (state.asks.on_its_way(), state.asks.unread.len());
            let news = state.settle(look);
            let open = state.asks.on_its_way();
            let changed = before != (open, state.asks.unread.len()) || state.has_uncounted_turns();
            let open = open.is_some();
            let look_again = open && !std::mem::replace(&mut state.asks.timer, open);
            (news, changed, look_again, state.items.len())
        };
        if changed {
            self.save_family();
        }
        self.tell_parent(news);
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

    pub(super) fn tell_parent(&self, news: impl IntoIterator<Item = ChildNews>) {
        let parent = self.state.lock().unwrap().family.parent.clone();
        if let (Some(core), Some(parent)) = (self.core.upgrade(), parent) {
            for one in news {
                core.tell_parent(&parent, one);
            }
        }
    }

    /// The parent has read this turn, so nobody has to tell it any more, and a failure there needs
    /// nobody's attention. One of a turn that the user began still needs theirs.
    pub(super) fn turn_was_read(self: &Arc<Self>, turn: u32) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        let (id, parent, unread) = {
            let mut state = self.state.lock().unwrap();
            state.asks.last_read = Some(turn);
            // A child that broke off before it showed anything has no turn to count.
            let latest = state.ended_turns() <= turn;
            let users = (state.summary.last_turn.as_ref()).is_some_and(|turn| turn.for_user);
            if latest && !users && state.summary.unseen_failure_id.take().is_some() {
                state.changed_without_bump(&core);
            }
            let unread = state.asks.unread.remove(&turn);
            let parent = state.family.parent.clone();
            (state.summary.id.clone(), parent, unread)
        };
        if unread {
            self.save_family();
        }
        if let Some(parent) = parent {
            core.withdraw_news(&parent, &id, Some(turn));
        }
    }
}

impl Core {
    /// Whether a parent still has to hear of a turn. Without a number Arco cannot tell, so it does.
    pub(super) fn is_unread(&self, news: &ChildNews) -> bool {
        let Some(turn) = news.turn else {
            return true;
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
