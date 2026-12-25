//! How the last turn of a conversation ended. The index keeps this with the summary, so it outlives
//! the session and a restart of Arco.
use super::{
    Item, ItemDraft, ItemKind, LastTurn, NoticeLevel, StopReason, Thread, ThreadStatus,
    ThreadSummary, Timeline, now,
};

/// An agent can round the time of a message up.
const CLOCK: i64 = 1000;
const LINE: usize = 200;

impl Timeline {
    /// Takes in the end of a turn, which the agent reports in the item at this position.
    pub(super) fn turn_ended(&mut self, at: usize, stop_reason: StopReason) {
        let ended = |item: &Item| matches!(item.kind, ItemKind::TurnEnd { .. });
        if self.items.iter().skip(at + 1).any(ended) {
            return;
        }
        match &mut self.summary.last_turn {
            // The same end once more, for example with the usage.
            Some(turn) if at < self.items.len() => turn.stop_reason = stop_reason,
            _ => self.note_end(stop_reason),
        }
    }

    /// Notes how a turn ended if it failed, or if this is a child session, whose parent shows it.
    pub(super) fn note_end(&mut self, stop_reason: StopReason) {
        let parent = self.summary.parent.as_ref();
        let shown = stop_reason == StopReason::Error || parent.is_some_and(|p| p.delegated);
        self.summary.last_turn = shown.then(|| LastTurn {
            stop_reason,
            ended_at: now(),
            error: None,
            for_user: self.reports_to_agent() && self.begun_by_user(),
        });
    }

    /// Notes that something failed. A turn that was over by then ended as it did.
    pub(super) fn note_failure(&mut self) {
        let error = self.latest_error();
        match &mut self.summary.last_turn {
            Some(turn) if turn.stop_reason == StopReason::Error || error.is_some() => {
                turn.error = error;
            }
            _ => self.note_end(StopReason::Error),
        }
    }

    /// Notes that an agent did not confirm a message. So `before` is still about the last turn,
    /// unless the agent shows that it began one.
    pub(super) fn note_unconfirmed(&mut self, before: Option<LastTurn>, users: bool) {
        let begun = self.turns().last().is_some_and(|turn| turn.end.is_none());
        if !begun {
            self.summary.last_turn = before;
        }
        self.note_failure();
        let for_user = users && self.reports_to_agent();
        if let Some(turn) = &mut self.summary.last_turn {
            turn.for_user = for_user;
        }
    }

    /// Whether an agent started this child session, so that it hears how a turn ends here.
    fn reports_to_agent(&self) -> bool {
        let parent = self.summary.parent.as_ref();
        parent.is_some_and(|parent| parent.delegated && parent.call_id.is_some())
    }

    /// Whether the user began the newest turn of a child and not its parent. A message that joined it
    /// later does not count. A turn that the agent began by itself goes on with the one before.
    fn begun_by_user(&self) -> bool {
        let ended = |item: &Item| matches!(item.kind, ItemKind::TurnEnd { .. });
        let mut turns = self.items.rsplit(ended).peekable();
        while let Some(turn) = turns.next() {
            if turns.peek().is_none() {
                break;
            }
            let users = turn.iter().find_map(|item| match &item.kind {
                ItemKind::UserMessage { from, .. } => Some(from.is_none()),
                _ => None,
            });
            if let Some(users) = users {
                return users;
            }
        }
        // The first turn is the parent's, though an agent may not show what it was started with.
        false
    }

    /// Whether a turn runs that this session would cut off by ending.
    pub(super) fn turn_runs(&self) -> bool {
        matches!(
            self.status,
            ThreadStatus::Running | ThreadStatus::AwaitingInput
        )
    }

    /// Brings the status in line with the last turn. A session that attaches or ends, and a history
    /// that does not tell, change nothing about a failure. Only the next turn does.
    pub(super) fn settle_last_turn(&mut self) {
        if self.turn_runs() {
            self.summary.last_turn = None;
        } else if self.summary.failed() {
            self.status = ThreadStatus::Error;
        }
        // The agent may say what went wrong only after the turn is over.
        let untold =
            |turn: &LastTurn| turn.stop_reason == StopReason::Error && turn.error.is_none();
        if self.summary.last_turn.as_ref().is_some_and(untold) {
            let error = self.latest_error();
            self.summary.last_turn.as_mut().unwrap().error = error;
        }
    }

    /// The last error that was reported here, in one line, if nobody has written since. There can
    /// be one before the agent has shown anything of its turn.
    fn latest_error(&self) -> Option<String> {
        let items = self.items.iter().rev();
        let mut since = items.take_while(|item| !matches!(item.kind, ItemKind::UserMessage { .. }));
        let text = since.find_map(|item| match &item.kind {
            ItemKind::Notice {
                level: NoticeLevel::Error,
                text,
                ..
            } => Some(text.trim()),
            _ => None,
        });
        Some(text?.lines().next()?.chars().take(LINE).collect())
    }
}

impl Thread {
    /// The user can have seen the failure while the conversation was read from the index. From here
    /// on they tell this copy of it.
    pub(super) fn check_failure(&self) {
        let (id, failure) = {
            let state = self.state.lock().unwrap();
            let failure = state.summary.unseen_failure_id.clone();
            (state.summary.id.clone(), failure)
        };
        let Some((core, failure)) = self.core.upgrade().zip(failure) else {
            return;
        };
        let stored = core.store.get_catalog(&id).ok().flatten();
        if stored.is_some_and(|thread| thread.failed() && thread.unseen_failure_id.is_none()) {
            let mut state = self.state.lock().unwrap();
            state.summary.unseen_failure_id.take_if(|id| *id == failure);
        }
    }
}

/// When somebody last wrote in a conversation, as its agent has stored it.
pub(crate) fn prompted_at(items: &[ItemDraft]) -> Option<i64> {
    let mut prompts = items
        .iter()
        .rev()
        .filter(|item| matches!(item.kind, ItemKind::UserMessage { .. }));
    prompts.find_map(|item| item.ts)
}

/// Forgets how the last turn ended once somebody has gone on with the conversation outside of Arco.
/// Returns whether that was so.
pub(crate) fn forget_outdated(thread: &mut ThreadSummary, prompted_at: Option<i64>) -> bool {
    let outdated = |turn: &mut LastTurn| {
        prompted_at.is_some_and(|at| at > turn.ended_at.saturating_add(CLOCK))
    };
    if thread.last_turn.take_if(outdated).is_none() {
        return false;
    }
    thread.unseen_failure_id = None;
    if thread.status == ThreadStatus::Error {
        thread.status = ThreadStatus::Idle;
    }
    true
}
