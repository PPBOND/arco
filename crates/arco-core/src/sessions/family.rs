//! What a conversation and its child sessions know of each other, and what of that outlives Arco.
//!
//! The agents keep the messages of Arco and of a parent like those of the user. This tells them
//! apart again when a history is read.
use super::child_news::{self, ChildNews};
use super::{
    Arc, ChildTurn, ChildTurnResult, ContentBlock, Core, HashSet, MessageSource, Ordering, Thread,
    Timeline,
};
use crate::home::{ChildRecord, State, ThreadOverlay};
use std::{collections::VecDeque, sync::atomic::AtomicU64};

/// How many messages of its parent a child knows again after a restart, and how many about children
/// that their text does not name.
const KNOWN_WORDS: usize = 64;

#[derive(Default)]
pub(super) struct Family {
    /// The sessions that the agent of this conversation started through Arco.
    pub children: HashSet<String>,
    /// The conversation whose agent started this one through Arco.
    pub parent: Option<String>,
    /// Digests of what that agent wrote here, the oldest first.
    pub from_parent: VecDeque<String>,
    /// The user went on here after a turn had ended, so that agent does not archive it.
    pub taken_up: bool,
    /// The turns that messages of Arco were about whose text does not say so, by their digests.
    notes: VecDeque<(String, Vec<ChildTurn>)>,
    /// What was handed over for saving last.
    kept: Kept,
    /// Counts that, so that an older state never replaces a newer one in the file.
    number: u64,
    written: Arc<AtomicU64>,
}

/// What the state file holds of a conversation for its family.
#[derive(Clone, Default, PartialEq)]
struct Kept {
    /// Turns of its children that it was not told of yet.
    news: Vec<ChildNews>,
    notes: Vec<(String, Vec<ChildTurn>)>,
    /// For a child: what its parent knows of it.
    child: Option<ChildRecord>,
}

pub(super) fn digest(text: &str) -> String {
    let mut digest = crate::sha256_hex(text.trim().as_bytes());
    digest.truncate(16);
    digest
}

/// The words of a message that is nothing but text. Agents can split one in several blocks.
pub(super) fn words(content: &[ContentBlock]) -> Option<String> {
    let texts: Option<Vec<_>> = content
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    Some(texts?.concat())
}

impl Family {
    /// Notes what the parent's agent is about to write here.
    pub fn expect(&mut self, text: &str) {
        let digest = digest(text);
        if !self.from_parent.contains(&digest) {
            if self.from_parent.len() == KNOWN_WORDS {
                self.from_parent.pop_front();
            }
            self.from_parent.push_back(digest);
        }
    }

    /// Notes which children a message of Arco is about.
    pub fn note(&mut self, text: &str, children: Vec<ChildTurn>) {
        let digest = digest(text);
        self.notes.retain(|(known, _)| *known != digest);
        if self.notes.len() == KNOWN_WORDS {
            self.notes.pop_front();
        }
        self.notes.push_back((digest, children));
    }

    /// Who wrote a message, if it was not the user.
    pub fn source(&self, content: &[ContentBlock]) -> Option<MessageSource> {
        if self.children.is_empty() && self.from_parent.is_empty() && self.notes.is_empty() {
            return None;
        }
        let text = words(content)?;
        if !self.children.is_empty() {
            let own = |id: &str| self.children.contains(id);
            if let Some(children) = child_news::recognize(&text, own) {
                return Some(MessageSource::Arco { children });
            }
        }
        if self.from_parent.is_empty() && self.notes.is_empty() {
            return None;
        }
        let digest = digest(&text);
        if let Some((_, children)) = self.notes.iter().find(|(known, _)| *known == digest) {
            let children = children.clone();
            return Some(MessageSource::Arco { children });
        }
        let thread_id = self.parent.clone()?;
        let known = self.from_parent.contains(&digest);
        known.then_some(MessageSource::Parent { thread_id })
    }
}

impl Timeline {
    /// What the parent knows of this child. A page of the history does not hold the turns.
    pub(super) fn child_record(&self) -> Option<ChildRecord> {
        self.family.parent.as_ref()?;
        if self.paged_history {
            return self.family.kept.child.clone();
        }
        Some(ChildRecord {
            asked: self.asks.open().is_some(),
            unread: self.unread_turns(),
            from_parent: self.family.from_parent.iter().cloned().collect(),
            turns: self.ended_turns(),
            taken_up: self.family.taken_up,
        })
    }

    /// Whether turns of this child have ended that the file does not count yet.
    pub(super) fn has_uncounted_turns(&self) -> bool {
        let kept = self.family.kept.child.as_ref();
        !self.paged_history && self.ended_turns() != kept.map_or(0, |child| child.turns)
    }

    /// What there is to save, unless it was saved before.
    fn unsaved(&mut self) -> Option<Kept> {
        self.recount();
        let kept = Kept {
            news: self.inbox.news(),
            notes: self.family.notes.iter().cloned().collect(),
            child: self.child_record(),
        };
        if kept == self.family.kept {
            return None;
        }
        self.family.number += 1;
        self.family.kept = kept.clone();
        Some(kept)
    }
}

/// The conversation whose agent started this one through Arco. One that the user started from a
/// conversation has no call there and answers only them.
fn asked_by(overlay: &ThreadOverlay) -> Option<&String> {
    let parent = overlay.delegated_parent.as_ref();
    parent.filter(|_| overlay.delegated_call.is_some())
}

fn children_of(saved: &State, parent: &str) -> HashSet<String> {
    let children = saved.threads.iter();
    let children = children.filter(|(_, child)| asked_by(child).is_some_and(|by| by == parent));
    children.map(|(child, _)| child.clone()).collect()
}

impl Core {
    /// Lets a conversation know its family before its history is read.
    pub(super) fn introduce(&self, state: &mut Timeline) {
        let id = &state.summary.id;
        self.home.read_state(|saved| {
            let own = saved.threads.get(id);
            state.family.children = children_of(saved, id);
            // A copy tells of the children of the conversation it was made from.
            if let Some(origin) = own.and_then(|own| own.fork_origin.as_ref()) {
                state.family.children.extend(children_of(saved, origin));
            }
            let Some(own) = own else { return };
            state.family.parent = asked_by(own).cloned();
            if let Some(record) = &own.child {
                state.family.from_parent = record.from_parent.iter().cloned().collect();
                state.family.taken_up = record.taken_up;
                state.asks.stored = Some(record.unread.clone());
            }
            state.inbox.restore(&own.child_news);
            state.family.notes = own.child_notes.iter().cloned().collect();
            state.family.kept = Kept {
                news: own.child_news.clone(),
                notes: own.child_notes.clone(),
                child: own.child.clone(),
            };
        });
    }

    /// Tells parents of the children that Arco left in the middle of a turn because it did not end
    /// in good order. They hear of it when they go on.
    pub(crate) fn recover_children(&self) {
        let cut_off = |overlay: &ThreadOverlay| {
            let asked = overlay.child.as_ref().is_some_and(|child| child.asked);
            asked_by(overlay).filter(|_| asked).cloned()
        };
        let any = |state: &State| state.threads.values().any(|t| cut_off(t).is_some());
        if !self.home.read_state(any) {
            return;
        }
        let saved = self.home.change_state(|state| {
            let mut told = Vec::new();
            for (id, overlay) in &mut state.threads {
                if let Some(parent) = cut_off(overlay) {
                    overlay.child.as_mut().unwrap().asked = false;
                    told.push((parent, id.clone()));
                }
            }
            for (parent, child) in told {
                if let Some(parent) = state.threads.get_mut(&parent) {
                    parent.child_news.push(ChildNews {
                        child,
                        turn: None,
                        result: ChildTurnResult::Stopped,
                        answered: None,
                    });
                }
            }
        });
        if let Err(error) = saved {
            self.home.log(&format!(
                "Could not note which children were cut off: {error}"
            ));
        }
    }

    fn write_kept(&self, id: String, kept: Kept, number: u64, written: &AtomicU64) {
        let saved = self.home.change_state(|state| {
            if written.fetch_max(number, Ordering::AcqRel) > number {
                return;
            }
            let overlay = state.threads.entry(id).or_default();
            // Nothing is kept of a conversation that was deleted for good.
            if !overlay.purged {
                overlay.child_news = kept.news;
                overlay.child_notes = kept.notes;
                overlay.child = kept.child;
            }
        });
        if let Err(error) = saved {
            self.home.log(&format!(
                "Could not save what a parent has to hear: {error}"
            ));
        }
    }
}

impl Thread {
    /// Saves the news that this conversation has not got, and what its parent has read of it.
    pub(super) fn save_family(self: &Arc<Self>) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        // The timeline is not looked at under the lock of the file. Whoever holds that lock can
        // wait for the timeline of another conversation.
        let (id, kept, number, written) = {
            let mut state = self.state.lock().unwrap();
            let Some(kept) = state.unsaved() else { return };
            let family = &state.family;
            let written = family.written.clone();
            (state.summary.id.clone(), kept, family.number, written)
        };
        if core.is_shutting_down() {
            // Nobody waits for another task any more.
            core.write_kept(id, kept, number, &written);
        } else {
            tokio::task::spawn_blocking(move || core.write_kept(id, kept, number, &written));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Vec<ContentBlock> {
        vec![ContentBlock::Text { text: text.into() }]
    }

    #[test]
    fn only_words_that_a_parent_wrote_carry_its_name() {
        let mut family = Family {
            parent: Some("codex:parent".into()),
            ..Family::default()
        };
        assert_eq!(family.source(&text("Check the README")), None);
        family.expect("Check the README\n");
        let parent = MessageSource::Parent {
            thread_id: "codex:parent".into(),
        };
        assert_eq!(family.source(&text("Check the README")), Some(parent));
        assert_eq!(family.source(&text("Check the README, please")), None);
        // A child has none of its own, whatever its parent writes.
        let news =
            "Arco：子会话「x」（codex:child）第 1 轮已结束。用 arco_read_child 读取它的回复。";
        assert_eq!(family.source(&text(news)), None);
        for n in 0..KNOWN_WORDS {
            family.expect(&format!("Message {n}"));
        }
        assert_eq!(family.from_parent.len(), KNOWN_WORDS);
        assert_eq!(family.source(&text("Check the README")), None);
    }

    #[test]
    fn news_is_known_only_where_the_child_belongs() {
        let news =
            "Arco：子会话「x」（codex:child）第 1 轮已结束。用 arco_read_child 读取它的回复。";
        let mut family = Family::default();
        assert_eq!(family.source(&text(news)), None);
        family.children.insert("codex:other".into());
        assert_eq!(family.source(&text(news)), None);
        family.children.insert("codex:child".into());
        let Some(MessageSource::Arco { children }) = family.source(&text(news)) else {
            panic!()
        };
        assert_eq!(children[0].thread_id, "codex:child");
        let mut with_file = text(news);
        with_file.push(ContentBlock::File {
            path: "a".into(),
            name: None,
        });
        assert_eq!(family.source(&with_file), None);
    }

    #[test]
    fn news_without_an_id_is_known_by_what_was_sent() {
        let news = "Arco：子会话「review」这一轮已结束。结果在你的信箱里，先用 wait_agent 收取。";
        let mut family = Family::default();
        assert_eq!(family.source(&text(news)), None);
        let turn = |id: &str| ChildTurn {
            thread_id: id.into(),
            turn: None,
            result: arco_proto::ChildTurnResult::Ended,
        };
        family.note(news, vec![turn("codex:one")]);
        family.note(news, vec![turn("codex:two")]);
        let children = vec![turn("codex:two")];
        let known = family.source(&text(news));
        assert_eq!(known, Some(MessageSource::Arco { children }));
        assert_eq!(family.source(&text(&news.replace("review", "other"))), None);
    }
}
