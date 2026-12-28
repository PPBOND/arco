//! What a conversation and its child sessions know of each other, and what of that outlives Arco.
//!
//! The agents keep the messages of Arco and of a parent like those of the user. This tells them
//! apart again when a history is read.
use super::child_news::{self, ChildNews, KeptNews};
use super::child_reports::Turn;
use super::{
    Arc, ChildTurn, ChildTurnResult, ContentBlock, Core, Duration, HashSet, MessageSource, Thread,
    Timeline,
};
use crate::home::{ChildRecord, State, ThreadOverlay};
use std::{
    borrow::Cow,
    collections::VecDeque,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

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
    /// The one delivery that could have been in flight at the restart.
    delivery: Option<(i64, AtomicBool)>,
    /// What was handed over for saving last.
    kept: Kept,
    /// Counts that, so that an older state never replaces a newer one in the file.
    number: u64,
    written: u64,
    /// Serializes background writes with a flush before delivery or shutdown.
    writer: Arc<Mutex<()>>,
    writing: bool,
    retrying: bool,
    failures: u32,
}

/// What the state file holds of a conversation for its family.
#[derive(Clone, Default, PartialEq)]
struct Kept {
    /// Turns of its children that it was not told of yet.
    news: Vec<KeptNews>,
    notes: Vec<(String, Vec<ChildTurn>)>,
    /// For a child: what its parent knows of it.
    child: Option<ChildRecord>,
    /// Whether its children begin no turns in it, and how many they began.
    rests: (bool, u32),
}

pub(super) fn digest(text: &str) -> String {
    let mut digest = crate::sha256_hex(text.trim().as_bytes());
    digest.truncate(16);
    digest
}

/// The words of a message that is nothing but text. Agents can split one in several blocks.
pub(super) fn words(content: &[ContentBlock]) -> Option<Cow<'_, str>> {
    if let [ContentBlock::Text { text }] = content {
        return Some(Cow::Borrowed(text));
    }
    let texts: Option<Vec<_>> = content
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    Some(Cow::Owned(texts?.concat()))
}

impl Family {
    pub(super) fn kept_child(&self) -> Option<&ChildRecord> {
        self.kept.child.as_ref()
    }

    pub fn delivered(&self, at: Option<i64>) -> bool {
        self.delivery
            .as_ref()
            .is_some_and(|(id, found)| Some(*id) == at && found.load(Ordering::Relaxed))
    }

    pub fn dirty(&self) -> bool {
        self.written != self.number
    }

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

    /// Who wrote a message of a history that was read, if it was not the user. The text is all
    /// there is to tell. For a session that runs, `Inbox::arrived` knows.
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
            // Check the receipt while reading history, without scanning it again for each child.
            if let Some((at, found)) = &self.delivery
                && text.trim_end().ends_with(&super::inbox::delivery_mark(*at))
            {
                found.store(true, Ordering::Relaxed);
            }
            let children = children.clone();
            return Some(MessageSource::Arco { children });
        }
        let thread_id = self.parent.clone()?;
        let known = self.from_parent.contains(&digest);
        known.then_some(MessageSource::Parent { thread_id })
    }
}

impl Timeline {
    fn family_turns(&self) -> Vec<Turn> {
        if self.family.parent.is_some() && !self.paged_history {
            self.turns()
        } else {
            Vec::new()
        }
    }

    /// What the parent knows of this child. A page of the history does not hold the turns.
    pub(super) fn child_record(&self, turns: &[Turn]) -> Option<ChildRecord> {
        self.family.parent.as_ref()?;
        if self.paged_history {
            return self.family.kept_child().cloned();
        }
        Some(ChildRecord {
            asked: self.asks.needs_recovery(),
            unread: self.unread_in(turns),
            from_parent: self.family.from_parent.iter().cloned().collect(),
            turns: self.ended_in(turns),
            taken_up: self.family.taken_up,
        })
    }

    /// Whether the file counts another number of turns of this child that are over.
    pub(super) fn has_uncounted_turns(&self, ended: usize) -> bool {
        let kept = self.family.kept_child();
        !self.paged_history && ended != kept.map_or(0, |child| child.turns as usize)
    }

    /// Remember the latest snapshot even if another one is still being written.
    fn remember_family(&mut self, turns: &[Turn]) {
        self.recount_in(turns);
        let has_children = !self.family.children.is_empty();
        let kept = Kept {
            news: self.inbox.kept(),
            notes: self.family.notes.iter().cloned().collect(),
            child: self.child_record(turns),
            // Nothing else begins turns here, so most conversations write no file for a stop.
            rests: if has_children {
                self.inbox.rests()
            } else {
                Default::default()
            },
        };
        if kept != self.family.kept {
            self.family.number += 1;
            self.family.kept = kept;
        }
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
        self.home.read_state(|saved| {
            let id = &state.summary.id;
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
            let rests = (own.children_quiet, own.child_wakes.map_or(0, u32::from));
            state.inbox.restore(&own.child_news, rests);
            let native = own
                .child_news
                .iter()
                .find(|kept| kept.at.is_some() && state.native_news(&kept.news));
            state.family.delivery = native
                .and_then(|kept| kept.at)
                .map(|at| (at, AtomicBool::new(false)));
            state.family.notes = own.child_notes.iter().cloned().collect();
            state.family.kept = Kept {
                news: own.child_news.clone(),
                notes: own.child_notes.clone(),
                child: own.child.clone(),
                rests,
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
                    let news = ChildNews {
                        child,
                        turn: None,
                        result: ChildTurnResult::Stopped,
                        answered: None,
                    };
                    parent.child_news.push(KeptNews { news, at: None });
                }
            }
        });
        if let Err(error) = saved {
            self.home.log(&format!(
                "Could not note which children were cut off: {error}"
            ));
        }
    }

    fn write_kept(&self, id: String, kept: Kept) -> bool {
        let saved = self.home.change_state(|state| {
            let overlay = state.threads.entry(id).or_default();
            // Nothing is kept of a conversation that was deleted for good.
            if !overlay.purged {
                overlay.child_news = kept.news;
                overlay.child_notes = kept.notes;
                overlay.child = kept.child;
                overlay.children_quiet = kept.rests.0;
                overlay.child_wakes = std::num::NonZeroU32::new(kept.rests.1);
            }
        });
        if let Err(error) = saved {
            self.home.log(&format!(
                "Could not save what a parent has to hear: {error}"
            ));
            return false;
        }
        true
    }
}

impl Thread {
    /// Saves the news that this conversation has not got, and what its parent has read of it.
    pub(super) fn save_family(self: &Arc<Self>) {
        let state = self.state.lock().unwrap();
        let turns = state.family_turns();
        self.save_family_from(state, &turns);
    }

    pub(super) fn save_family_from(
        self: &Arc<Self>,
        mut state: MutexGuard<'_, Timeline>,
        turns: &[Turn],
    ) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        state.remember_family(turns);
        if !state.family.dirty() || state.family.writing && !core.keeps_messages() {
            return;
        }
        state.family.writing = true;
        drop(state);
        if core.keeps_messages() {
            // Nobody waits for another task any more.
            self.write_family(&core);
        } else {
            let thread = self.clone();
            tokio::task::spawn_blocking(move || thread.write_family(&core));
        }
    }

    /// The agent keeps only the text. Persist its association with the children before handing
    /// over a message that cannot be recognized by its words alone.
    pub(super) async fn save_before_delivery(self: &Arc<Self>, core: &Arc<Core>) -> bool {
        {
            let mut state = self.state.lock().unwrap();
            let turns = state.family_turns();
            state.remember_family(&turns);
        }
        let thread = self.clone();
        let core = core.clone();
        tokio::task::spawn_blocking(move || thread.write_family(&core))
            .await
            .unwrap_or(false)
    }

    /// The final index barrier also drains family writes, including retries still asleep.
    pub(crate) fn flush_family(self: &Arc<Self>) {
        if self.state.lock().unwrap().family.dirty()
            && let Some(core) = self.core.upgrade()
        {
            self.write_family(&core);
        }
    }

    fn write_family(self: &Arc<Self>, core: &Core) -> bool {
        let writer = self.state.lock().unwrap().family.writer.clone();
        let _writer = writer.lock().unwrap();
        loop {
            let (id, kept, number) = {
                let mut state = self.state.lock().unwrap();
                if !state.family.dirty() {
                    state.family.writing = false;
                    state.family.failures = 0;
                    return true;
                }
                let family = &state.family;
                (state.summary.id.clone(), family.kept.clone(), family.number)
            };
            if core.write_kept(id, kept) {
                self.state.lock().unwrap().family.written = number;
                continue;
            }
            let mut state = self.state.lock().unwrap();
            state.family.writing = false;
            if !state.family.retrying && !core.is_shutting_down() {
                state.family.retrying = true;
                state.family.failures = (state.family.failures + 1).min(6);
                let wait = Duration::from_secs(1 << state.family.failures);
                let thread = Arc::downgrade(self);
                tokio::spawn(async move {
                    tokio::time::sleep(wait).await;
                    let Some(thread) = thread.upgrade() else {
                        return;
                    };
                    let Some(core) = thread.core.upgrade() else {
                        return;
                    };
                    {
                        let mut state = thread.state.lock().unwrap();
                        state.family.retrying = false;
                        if !state.family.dirty() || state.family.writing {
                            return;
                        }
                        state.family.writing = true;
                    }
                    // Retry the latest snapshot without recounting a long conversation.
                    tokio::task::spawn_blocking(move || thread.write_family(&core));
                });
            }
            return false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_empty_child_reports_a_stop_without_saving_a_phantom_turn() {
        use crate::sessions::child_reports::{Look, Notice, Stage};

        let root = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(root.path().join("arco"), root.path().into()).unwrap();
        let core = Core::new(home, crate::registry::Registry::default());
        let summary = crate::sessions::new_summary("codex", "child", "Child".into(), None);
        let mut state = Timeline::new(summary);
        state.family.parent = Some("codex:parent".into());
        let ask = state.asks.add(
            false,
            Notice::Silent,
            Stage::Sent {
                at: 0,
                joined: false,
            },
        );
        let child = Arc::new(Thread::new(&core, state));
        child.settle_asks(Look::Settled);
        child.flush_family();
        let state = child.state.lock().unwrap();
        assert!(matches!(
            state.asks.get(ask).unwrap().stage,
            Stage::Answered { turn: 1, .. }
        ));
        let record = state.family.kept_child().unwrap();
        assert_eq!(record.turns, 0);
        assert_eq!(record.unread.len(), 1);
        assert_eq!(record.unread[0].turn, 1);
        assert_eq!(record.unread[0].reply, None);
    }

    #[tokio::test]
    async fn shutdown_drains_the_family_snapshot_even_during_retry_backoff() {
        let root = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(root.path().join("arco"), root.path().into()).unwrap();
        let core = Core::new(home, crate::registry::Registry::default());
        let summary = crate::sessions::new_summary("codex", "parent", "Parent".into(), None);
        let mut state = Timeline::new(summary);
        state.family.children.insert("codex:child".into());
        state.inbox.rest();
        state.remember_family(&[]);
        state.family.retrying = true;
        let thread = core.sessions.insert(Arc::new(Thread::new(&core, state)));
        assert!(thread.state.lock().unwrap().family.dirty());
        core.shutdown().await;
        assert!(!thread.state.lock().unwrap().family.dirty());
        assert!(
            core.home
                .read_state(|s| s.threads["codex:parent"].children_quiet)
        );
    }

    #[tokio::test]
    async fn a_failed_family_write_keeps_the_thread_and_retries_the_same_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(root.path().join("arco"), root.path().into()).unwrap();
        let core = Core::new(home, crate::registry::Registry::default());
        let summary = crate::sessions::new_summary("codex", "parent", "Parent".into(), None);
        let mut state = Timeline::new(summary);
        state.family.children.insert("codex:child".into());
        state.inbox.rest();
        let thread = Arc::new(Thread::new(&core, state));
        let path = core.home.root().join("state.json");
        if path.exists() {
            std::fs::rename(&path, path.with_extension("bak")).unwrap();
        }
        std::fs::create_dir(&path).unwrap();
        assert!(!thread.save_before_delivery(&core).await);
        assert!(thread.state.lock().unwrap().holds_unsaved());
        assert!(
            !core
                .home
                .read_state(|state| state.threads.contains_key("codex:parent"))
        );
        std::fs::remove_dir(&path).unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while thread.state.lock().unwrap().family.dirty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            core.home
                .read_state(|state| state.threads["codex:parent"].children_quiet)
        );
        assert!(!thread.state.lock().unwrap().holds_unsaved());
    }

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
        let mut split = text("Check the ");
        split.extend(text("README"));
        assert_eq!(family.source(&split), Some(parent.clone()));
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
