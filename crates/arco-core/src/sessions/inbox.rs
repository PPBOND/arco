//! Messages that Arco sends to a conversation: news about its child sessions, and what the agent
//! of its parent writes. They wait here and not among the messages that the user queued, which
//! they neither wait for nor hold up.
//!
//! A message joins the running turn as soon as the agent takes input there. While the user decides
//! about something it waits, and goes on right after that. It begins a turn only in a conversation
//! that has nothing to do, and never one that the user has something queued for.
use super::child_manage::is_ticket;
use super::child_news::{self, ChildNews, KeptNews, Told};
use super::child_reports::Stage;
use super::family::{digest, words};
use super::{
    AgentError, Arc, AsyncMutex, ContentBlock, Core, Duration, ErrorCode, ItemKind, MessageSource,
    NoticeLevel, Result, Session, Thread, ThreadStatus, Timeline, VecDeque, now,
};
use crate::workflows::Lang;
use arco_proto::rpc::ChildLimits;
use std::collections::{BTreeSet, HashMap};
use tokio::{sync::Notify, time::Instant};

/// Children that end close together are reported in one message.
const GATHER: Duration = Duration::from_secs(1);
/// When to try again after the agent refused a message, if nothing changes before. Each time in a
/// row it takes twice as long.
const RETRY: Duration = Duration::from_secs(2);
const LONGEST_RETRY: Duration = Duration::from_secs(60);
/// How many messages are remembered once they went out. An agent can still say that it never read
/// one, or show it only later.
const RECENT: usize = 16;
/// An agent can round the time of a message.
const CLOCK: i64 = 1000;

/// Refuses a message at the last moment, when the child may do more than its parent.
pub(super) type Vouch = Arc<dyn Fn(&dyn Session) -> Result<()> + Send + Sync>;

pub(super) enum Letter {
    News(Posted),
    Words(Words),
}

/// News that waits here.
pub(super) struct Posted {
    kept: KeptNews,
    /// It was in the state file. Arco can have been closed right after the message went out.
    restored: bool,
    /// See [`Thread::post_news`].
    behind: bool,
    /// The user has read elsewhere that it waits here.
    announced: bool,
}

impl From<KeptNews> for Letter {
    fn from(kept: KeptNews) -> Self {
        Self::News(Posted {
            kept,
            restored: false,
            behind: false,
            announced: false,
        })
    }
}

/// What the agent of the parent wrote.
pub(super) struct Words {
    /// The question that this belongs to.
    pub ask: u64,
    pub text: String,
    pub vouch: Vouch,
    pub next_turn: bool,
}

/// A message that Arco handed over. The agent shows it like one of the user, who can have written
/// the very same words before or after.
struct Sent {
    digest: String,
    from: MessageSource,
    news: Vec<KeptNews>,
    /// The item that shows it, once there is one.
    item: Option<String>,
    /// The agent never read it, because its turn ended before that.
    unread: bool,
}

#[derive(Default)]
pub(super) struct Inbox {
    waiting: VecDeque<Letter>,
    /// News of a turn that a child went on with by itself while the agent here has yet to read the
    /// turn before. The answer to that names this turn as well. So it waits for that, or for the
    /// end of the turn here.
    held: Vec<KeptNews>,
    /// The carrier checks other threads without this lock. A concurrent save still needs these.
    packing: Vec<KeptNews>,
    /// The message that is being handed over right now.
    sending: Option<Sent>,
    /// Keep successive delivery marks distinct even within the same clock tick.
    last_delivery: i64,
    /// Those before it, the oldest first.
    sent: VecDeque<Sent>,
    /// A long turn can give back more than RECENT messages, all by their local item IDs.
    joined_turn: Option<String>,
    older_news: HashMap<String, Vec<KeptNews>>,
    /// The local echo may still be queued when a receipt leaves the recent list.
    older_echoes: VecDeque<Sent>,
    /// Hands over one message after the other.
    carrier: Arc<AsyncMutex<()>>,
    /// Somebody will look here soon.
    called: bool,
    /// Children may still be ending until then.
    gather: Option<Instant>,
    /// The agent refused a message in this turn, or outside of one. The next try is due then.
    refused: Option<(Option<String>, Instant)>,
    refusals: u32,
    /// News joins turns that run, but begins none before the user writes again. The user stopped
    /// this conversation, or was not here since Arco started, or children began too many turns.
    quiet: bool,
    /// How many turns news began since the user last wrote.
    wakes: u32,
    /// The user went on with another agent, which these messages are not for.
    away: bool,
}

enum Way {
    /// Into this turn.
    Join(Arc<dyn Session>, String),
    Begin,
}

enum Next {
    News,
    Words(usize),
}

/// What goes to the agent in one message.
struct Parcel {
    letters: Vec<Letter>,
    text: String,
    way: Way,
    save_first: bool,
}

// Native ends have no turn number. The same child can produce identical news twice.
pub(super) fn delivery_mark(at: i64) -> String {
    format!(" [#{at:x}]")
}

impl Inbox {
    /// The news that has not arrived.
    pub fn news(&self) -> Vec<ChildNews> {
        self.kept().into_iter().map(|kept| kept.news).collect()
    }

    /// The same for the file.
    pub fn kept(&self) -> Vec<KeptNews> {
        let leaving = self.sending.iter().flat_map(|sent| &sent.news);
        let waiting = self.waiting.iter().filter_map(|letter| match letter {
            Letter::News(posted) => Some(&posted.kept),
            Letter::Words(_) => None,
        });
        leaving
            .chain(&self.packing)
            .chain(waiting)
            .chain(&self.held)
            .cloned()
            .collect()
    }

    /// Whether news begins no turn here, and how many it began.
    pub fn rests(&self) -> (bool, u32) {
        (self.quiet, self.wakes)
    }

    /// Takes what the file holds. Nobody waits for news from before a restart, so it does not begin
    /// a turn.
    pub fn restore(&mut self, news: &[KeptNews], (quiet, wakes): (bool, u32)) {
        self.quiet |= quiet || !news.is_empty();
        self.wakes = wakes;
        let letters = news.iter().cloned().map(|kept| {
            Letter::News(Posted {
                kept,
                restored: true,
                behind: false,
                announced: false,
            })
        });
        self.waiting.extend(letters);
    }

    /// Whether the parent of this child has something for it.
    pub fn has_words(&self) -> bool {
        self.words() > 0
    }

    /// How many messages the parent of this child has for it.
    pub fn words(&self) -> usize {
        let words = |letter: &&Letter| matches!(letter, Letter::Words(_));
        self.waiting.iter().filter(words).count()
    }

    /// Whether something waits that Arco will hand over without the user.
    pub fn goes_on(&self) -> bool {
        let news = !self.waiting.is_empty() || !self.held.is_empty();
        self.has_words() || news && !self.quiet && !self.away
    }

    /// The user stopped this conversation. What its children do next does not start it again.
    pub fn rest(&mut self) {
        self.quiet = true;
    }

    /// Somebody is here and has written something: the user, or the agent of the parent.
    pub fn attended(&mut self) {
        self.quiet = false;
        self.wakes = 0;
        self.away = false;
    }

    /// A turn begins, so this is where the conversation goes on. What a parent wrote before that and
    /// the agent never showed will not show any more, and the user can write the same.
    pub fn turn_begins(&mut self) {
        self.away = false;
        let news = |from: &MessageSource| matches!(from, MessageSource::Arco { .. });
        self.sent
            .retain(|sent| sent.item.is_some() || news(&sent.from));
    }

    /// Takes the words of the parent out again, for a child that does not go on by itself.
    pub fn take_words(&mut self) -> Vec<Words> {
        let (words, news): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|letter| matches!(letter, Letter::Words(_)));
        self.waiting = news.into();
        let words = words.into_iter().filter_map(|letter| match letter {
            Letter::Words(words) => Some(words),
            Letter::News(_) => None,
        });
        words.collect()
    }

    /// Whether the agent has just refused a message in this turn, or outside of one.
    fn refused(&self, turn: Option<&str>) -> bool {
        let refused = self.refused.as_ref();
        refused.is_some_and(|(at, until)| at.as_deref() == turn && Instant::now() < *until)
    }

    /// Notes that a message did not go out, and returns how long the next try waits.
    fn refuse(&mut self, turn: Option<String>) -> Duration {
        let wait = (RETRY * 2_u32.pow(self.refusals.min(5))).min(LONGEST_RETRY);
        self.refusals += 1;
        self.refused = Some((turn, Instant::now() + wait));
        wait
    }

    pub(super) fn enqueue_words(&mut self, words: Words, first: bool) {
        self.attended();
        if first {
            self.waiting.push_front(Letter::Words(words));
        } else {
            self.waiting.push_back(Letter::Words(words));
        }
    }

    pub(super) fn queued_for_next_turn(&self, id: u64) -> bool {
        self.waiting
            .iter()
            .any(|l| matches!(l, Letter::Words(w) if w.ask == id && w.next_turn))
    }

    /// Takes all the news together or the parent message selected under the same lock.
    fn take(&mut self, next: Next) -> Vec<Letter> {
        if let Next::Words(at) = next {
            return self.waiting.remove(at).into_iter().collect();
        }
        let is_news = |letter: &Letter| matches!(letter, Letter::News(_));
        let (mut news, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(is_news);
        self.waiting = rest.into();
        // What a child went on with is in the same message as the turn before it.
        let along = |kept: &KeptNews| {
            news.iter().any(|letter| {
                matches!(letter, Letter::News(posted)
                    if posted.kept.news.child == kept.news.child)
            })
        };
        let (along, held): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.held).into_iter().partition(along);
        self.held = held;
        news.extend(along.into_iter().map(Letter::from));
        self.packing
            .extend(news.iter().filter_map(|letter| match letter {
                Letter::News(posted) => Some(posted.kept.clone()),
                Letter::Words(_) => None,
            }));
        news
    }

    fn put_back(&mut self, letters: Vec<Letter>) {
        for letter in letters.into_iter().rev() {
            self.waiting.push_front(letter);
        }
    }

    /// Expects an item that shows these words of the parent's agent, which reached this child
    /// without this inbox.
    pub fn expect_words(&mut self, text: &str, parent: String) {
        self.remember(
            Sent {
                digest: digest(text),
                from: MessageSource::Parent { thread_id: parent },
                news: Vec::new(),
                item: None,
                unread: false,
            },
            None,
        );
    }

    fn remember(&mut self, sent: Sent, turn: Option<String>) {
        if turn != self.joined_turn {
            self.older_news.clear();
            self.older_echoes.clear();
            self.joined_turn = turn;
        }
        if self.sent.len() == RECENT
            && let Some(old) = self.sent.pop_front()
            && self.joined_turn.is_some()
            && !old.news.is_empty()
        {
            if let Some(item) = old.item {
                self.older_news.insert(item, old.news);
            } else {
                self.older_echoes.push_back(old);
            }
        }
        self.sent.push_back(sent);
    }

    /// Who wrote the message that an item of the running session shows, if it was not the user.
    pub fn arrived(&mut self, item: &str, content: &[ContentBlock]) -> Option<MessageSource> {
        let mut pending = false;
        for sent in self.sent.iter().chain(&self.sending) {
            if sent.item.as_deref() == Some(item) {
                return Some(sent.from.clone());
            }
            pending |= sent.item.is_none();
        }
        if !pending && self.older_echoes.is_empty() {
            return None;
        }
        let digest = digest(&words(content)?);
        if let Some(at) = self
            .older_echoes
            .iter()
            .position(|sent| sent.digest == digest)
        {
            let sent = self.older_echoes.remove(at)?;
            self.older_news.insert(item.to_owned(), sent.news);
            return Some(sent.from);
        }
        let shows = |sent: &&mut Sent| sent.item.is_none() && sent.digest == digest;
        let sent = self.sent.iter_mut().chain(&mut self.sending).find(shows)?;
        sent.item = Some(item.to_owned());
        Some(sent.from.clone())
    }

    /// The agent never read what this item shows. `None` if that is not a message of Arco's.
    fn never_read(&mut self, item: &str) -> Option<Vec<KeptNews>> {
        let shows = |sent: &Sent| sent.item.as_deref() == Some(item);
        // What becomes of the message that is on its way is known soon.
        if let Some(sending) = self.sending.as_mut().filter(|sent| shows(sent)) {
            sending.unread = true;
            return Some(Vec::new());
        }
        if let Some(at) = self.sent.iter().position(shows) {
            return Some(self.sent.remove(at)?.news);
        }
        self.older_news.remove(item)
    }
}

impl Timeline {
    /// How the next message can go now. `None` if all have to wait. News and
    /// what a parent wrote wait for different things, so one does not hold up the other.
    fn way(&self, wakes: u32) -> Option<(Way, Next)> {
        let news = matches!(self.inbox.waiting.front()?, Letter::News(_));
        // Where nothing runs, the words of the parent begin the turn that news then joins, as those
        // of the user do.
        let first = news && self.active();
        let mut kinds = [first, !first].into_iter();
        kinds.find_map(|news| self.way_of(news, wakes))
    }

    fn way_of(&self, news: bool, wakes: u32) -> Option<(Way, Next)> {
        let inbox = &self.inbox;
        if inbox.away {
            return None;
        }
        let session = self.session.as_ref();
        let joining = self.active() || session.is_some_and(|session| session.has_active_turn());
        let next = if news {
            if inbox.gather.is_some_and(|until| Instant::now() < until)
                || !inbox.waiting.iter().any(|l| matches!(l, Letter::News(_)))
            {
                return None;
            }
            Next::News
        } else {
            // Work reserved for a new turn must not delay a correction to this turn.
            Next::Words(
                inbox
                    .waiting
                    .iter()
                    .position(|l| matches!(l, Letter::Words(w) if !joining || !w.next_turn))?,
            )
        };
        if joining {
            // Only what kind of content it is matters here.
            let text = [ContentBlock::Text {
                text: String::new(),
            }];
            let session = session?;
            if self.status == ThreadStatus::AwaitingInput
                || self.blocking_input()
                || !session.can_send_during_turn(&text, false)
                // A parent wants its words read now. News can wait for the end of a sentence.
                || news && !session.joins_between_steps()
                // A budget lets nothing else through before the receipt is there.
                || news && self.managed && !session.confirms_at_once()
            {
                return None;
            }
            let turn = session.steerable_turn()?;
            let refused = inbox.refused(Some(&turn));
            return (!refused).then(|| (Way::Join(session.clone(), turn), next));
        }
        // What the user queued goes first, and this joins the turn that it begins. After a stop that
        // rests until the user goes on, and a parent need not wait for them.
        let passes = !news && self.queue_rests;
        let users_turn = !self.queue.is_empty() && !passes;
        let woken = ChildLimits::reached(wakes, inbox.wakes as usize);
        let rests = news && (inbox.quiet || woken);
        (!users_turn && !rests && !inbox.refused(None)).then_some((Way::Begin, next))
    }

    /// Puts news back that the agent never read, and that it did not hear of otherwise. Returns how
    /// long the next try waits: the turn takes nothing more, though the agent may not say so yet.
    fn return_news(&mut self, news: Vec<KeptNews>, turn: Option<String>) -> Option<Duration> {
        let known = self.inbox.news();
        let news = news.into_iter().filter_map(|mut kept| {
            if self.native_news(&kept.news) {
                // The old message can still be in the history, but the agent never read it.
                kept.at = None;
            } else if known.contains(&kept.news) {
                return None;
            }
            Some(kept)
        });
        let letters: Vec<_> = news.map(Letter::from).collect();
        if letters.is_empty() {
            return None;
        }
        // A conversation that has just failed is not set to work again.
        self.inbox.quiet |= self.status == ThreadStatus::Error;
        self.inbox.put_back(letters);
        Some(self.inbox.refuse(turn))
    }

    /// The turn here is over, and the agent did not ask for what was held back for it.
    fn release_held(&mut self) {
        if !self.active() && !self.inbox.held.is_empty() {
            let held = std::mem::take(&mut self.inbox.held).into_iter();
            let letters = held.map(|kept| {
                Letter::News(Posted {
                    kept,
                    restored: false,
                    behind: true,
                    announced: false,
                })
            });
            self.inbox.waiting.extend(letters);
        }
    }
}

impl Thread {
    /// Lets what waits go on, if something changed that it waited for.
    pub(super) fn check_inbox(self: &Arc<Self>) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        {
            let mut state = self.state.lock().unwrap();
            state.release_held();
            if state.inbox.waiting.is_empty() || core.keeps_messages() {
                return;
            }
            let wakes = core.child_limits().wakes;
            if state.way(wakes).is_none() {
                state.explain_rest(&core, wakes);
                return;
            }
            if std::mem::replace(&mut state.inbox.called, true) {
                return;
            }
        }
        let thread = Arc::clone(self);
        tokio::spawn(async move { thread.deliver().await });
    }

    fn check_inbox_in(self: &Arc<Self>, time: Duration) {
        let thread = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(time).await;
            if let Some(thread) = thread.upgrade() {
                thread.look_for_member().await;
                thread.check_inbox();
            }
        });
    }

    /// Hands over what waits, as far as the agent can take it now. Has to run in a task of its own:
    /// a message that is on its way when this is dropped would be lost.
    async fn deliver(self: Arc<Self>) {
        let carrier = {
            let mut state = self.state.lock().unwrap();
            state.inbox.called = false;
            state.inbox.carrier.clone()
        };
        let _carrier = carrier.lock().await;
        while self.deliver_next().await {}
    }

    /// Delivers what the parent has just written, and returns once it is known how it goes.
    pub(super) async fn deliver_words(self: &Arc<Self>) {
        // An agent can take its time to confirm a message. It is not lost when nobody waits.
        let delivery = tokio::spawn(Arc::clone(self).deliver());
        let _ = tokio::time::timeout(Duration::from_secs(10), delivery).await;
    }

    /// Returns whether another message can follow.
    async fn deliver_next(self: &Arc<Self>) -> bool {
        let core = self.core.upgrade().filter(|core| !core.keeps_messages());
        let Some(core) = core else {
            return false;
        };
        // A conversation that moves to another agent takes nothing meanwhile.
        let Ok(_gate) = self.route_gate.try_read() else {
            self.check_inbox_in(RETRY);
            return false;
        };
        // What Arco shows of an old conversation may be a page. A turn needs all of it.
        if let Err(error) = self.materialize_history().await {
            self.wait_for_history(&core, &error);
            return false;
        }
        let id = self.state.lock().unwrap().summary.id.clone();
        let bound = core.membership_ready(&id).await;
        let operation = self.operations.lock().await;
        let Some(parcel) = self.pack(&core, &id) else {
            return false;
        };
        let Parcel {
            letters,
            text,
            way,
            save_first,
        } = parcel;
        if letters.is_empty() {
            self.save_family();
            return true;
        }
        let turn = match &way {
            Way::Join(_, turn) => Some(turn.clone()),
            Way::Begin => None,
        };
        if save_first && !self.save_before_delivery(&core).await {
            let refused = AgentError::new(ErrorCode::Busy, "Could not save child news");
            return self.settle_delivery(&core, letters, turn, Err(refused));
        }
        let vouch = letters.iter().find_map(|letter| match letter {
            Letter::Words(words) => Some(words.vouch.clone()),
            Letter::News(_) => None,
        });
        let content = vec![ContentBlock::Text { text }];
        let written = Arc::new(Notify::new());
        let send = async {
            let (session, turn) = match way {
                Way::Join(session, turn) => (session, turn),
                Way::Begin => {
                    return self.begin_turn(&core, &id, bound, content, operation).await;
                }
            };
            let join = self.join_turn(&core, bound, session, turn, content);
            tokio::pin!(join);
            tokio::select! {
                biased;
                sent = &mut join => return sent,
                () = written.notified(), if !bound => {}
            }
            // An agent can confirm the message as late as its next step. Until then the user goes
            // on here as they like, and so does the parent.
            drop(operation);
            join.await
        };
        let send = arco_agent_api::ARCO_MESSAGE.scope(written.clone(), send);
        let sent = match vouch {
            Some(vouch) => arco_agent_api::HOSTED_PARENT.scope(vouch, send).await,
            None => send.await,
        };
        // cut_short holds operations until it has either restored the old asks or replaced them.
        let _operation = if matches!(letters.first(), Some(Letter::Words(_)))
            && matches!(&sent, Err(error) if error.code == ErrorCode::Busy)
        {
            Some(self.operations.lock().await)
        } else {
            None
        };
        self.settle_delivery(&core, letters, turn, sent)
    }

    /// The history could not be read. That can be over in a moment, so news is tried again. The
    /// parent hears at once that its words did not arrive.
    fn wait_for_history(self: &Arc<Self>, core: &Arc<Core>, error: &AgentError) {
        let (lost, wait, first) = {
            let mut state = self.state.lock().unwrap();
            let lost: Vec<_> = (state.inbox.take_words().into_iter())
                .filter_map(|words| state.lose(words.ask, &error.message))
                .collect();
            let session = state.session.as_ref();
            let turn = session.and_then(|session| session.steerable_turn());
            let first = state.inbox.refusals == 0;
            (lost, state.inbox.refuse(turn), first)
        };
        if first {
            let id = self.state.lock().unwrap().summary.id.clone();
            core.home.log(&format!(
                "Could not read the history of {id} for a message of Arco: {error}"
            ));
        }
        self.tell_parent(lost, false);
        self.check_inbox_in(wait);
    }

    /// Takes the next message out of the inbox and puts it into words. It has no letters if all of
    /// them were about something that the parent knows by now.
    fn pack(self: &Arc<Self>, core: &Arc<Core>, id: &str) -> Option<Parcel> {
        let archived = core.home.read_state(|state| {
            let own = state.threads.get(id);
            own.is_some_and(|own| own.archived == Some(true) || own.deleted)
        });
        let (way, mut letters) = {
            let mut state = self.state.lock().unwrap();
            if archived {
                state.inbox.quiet = true;
            }
            let (way, next) = state.way(core.child_limits().wakes)?;
            (way, state.inbox.take(next))
        };
        letters.retain(|letter| match letter {
            Letter::News(posted) => core.is_unread(&posted.kept.news) && !self.was_told(posted),
            Letter::Words(_) => true,
        });
        let mut news: Vec<_> = letters
            .iter()
            .filter_map(|letter| match letter {
                Letter::News(posted) => Some(posted.kept.clone()),
                Letter::Words(_) => None,
            })
            .collect();
        let told: Vec<_> = news
            .iter()
            .map(|kept| self.titled(core, &kept.news))
            .collect();
        let mut state = self.state.lock().unwrap();
        state.inbox.packing.clear();
        let save_first = told.iter().any(|told| !told.hosted);
        let (text, from) = match letters.first() {
            None => {
                return Some(Parcel {
                    letters,
                    text: String::new(),
                    way,
                    save_first,
                });
            }
            Some(Letter::Words(words)) => {
                state.family.expect(&words.text);
                let at = state.items.len();
                let joined = matches!(way, Way::Join(..));
                state.asks.set(words.ask, Stage::Sent { at, joined });
                let thread_id = state.family.parent.clone().unwrap_or_default();
                (words.text.clone(), MessageSource::Parent { thread_id })
            }
            Some(Letter::News(_)) => {
                let mut text = child_news::message(core.interface_language(), &told);
                if save_first {
                    let at = now().max(state.inbox.last_delivery.saturating_add(1));
                    state.inbox.last_delivery = at;
                    text.push_str(&delivery_mark(at));
                    for (kept, told) in news.iter_mut().zip(&told) {
                        if !told.hosted {
                            kept.at = Some(at);
                        }
                    }
                }
                let children: Vec<_> = news.iter().map(|kept| kept.news.clone().turn()).collect();
                // Its text cannot name these in a way that is known again.
                if told
                    .iter()
                    .any(|told| !told.hosted || is_ticket(&told.news.child))
                {
                    state.family.note(&text, children.clone());
                }
                (text, MessageSource::Arco { children })
            }
        };
        state.inbox.gather = None;
        state.inbox.sending = Some(Sent {
            digest: digest(&text),
            from,
            news,
            item: None,
            unread: false,
        });
        Some(Parcel {
            letters,
            text,
            way,
            save_first,
        })
    }

    /// Whether the agent has a message about this turn already, because Arco was closed right after
    /// it went out. Only news from the file can have been sent before.
    fn was_told(&self, posted: &Posted) -> bool {
        let KeptNews { news, at } = &posted.kept;
        if !posted.restored {
            return false;
        }
        let state = self.state.lock().unwrap();
        if news.turn.is_none() {
            return state.native_news(news) && state.family.delivered(*at);
        }
        state.items.iter().rev().any(|item| match &item.kind {
            ItemKind::UserMessage {
                from: Some(MessageSource::Arco { children }),
                ..
            } => {
                let about = |child: &super::ChildTurn| {
                    child.thread_id == news.child && child.turn == news.turn
                };
                let since = |at: &i64| item.ts.is_none_or(|ts| ts.saturating_add(CLOCK) >= *at);
                children.iter().any(about) && at.as_ref().is_none_or(since)
            }
            _ => false,
        })
    }

    /// The agent knows a child by the name of its task, not by the title in a list.
    fn titled(&self, core: &Core, news: &ChildNews) -> Told {
        let line = |title: &str| Some(title.lines().next()?.chars().take(180).collect());
        let (hosted, title) = core.home.read_state(|state| {
            let child = state.threads.get(&news.child);
            let hosted = child.is_some_and(|child| child.delegated_call.is_some());
            let title = child.and_then(|child| line(child.title.as_deref()?));
            (hosted, title)
        });
        let native = news.child.split_once(':');
        let native = native.map_or(news.child.as_str(), |(_, native)| native);
        let task = || {
            let state = self.state.lock().unwrap();
            state.child_activity.get(native)?.task.clone()
        };
        let named = || task().or_else(|| line(&core.store.get(&news.child).ok()??.title));
        // One that could not start has no conversation.
        let start = core.child_tools.starts.title(&news.child);
        let hosted = hosted || is_ticket(&news.child);
        Told {
            news: news.clone(),
            title: title
                .or(start)
                .or_else(|| if hosted { None } else { named() }),
            hosted,
        }
    }

    /// Draws the consequences of a try. Returns whether another message can follow.
    fn settle_delivery(
        self: &Arc<Self>,
        core: &Arc<Core>,
        mut letters: Vec<Letter>,
        turn: Option<String>,
        sent: Result<()>,
    ) -> bool {
        let mut again = None;
        let mut problem = None;
        let mut lost = Vec::new();
        let follow = {
            let mut state = self.state.lock().unwrap();
            let sending = state.inbox.sending.take();
            match sent {
                Ok(()) => {
                    state.inbox.refusals = 0;
                    state.inbox.refused = None;
                    let news = matches!(letters.first(), Some(Letter::News(_)));
                    if news && turn.is_none() {
                        state.inbox.wakes += 1;
                    }
                    match sending {
                        // The turn was over before the agent could read it.
                        Some(sent) if sent.unread => again = state.return_news(sent.news, turn),
                        Some(sent) => state.inbox.remember(sent, turn),
                        None => {}
                    }
                    true
                }
                // Stop can pass a message waiting for its receipt. Only a definite refusal
                // withdraws it, even if the user has already gone on.
                Err(error) if error.code == ErrorCode::Busy => {
                    if let Some(Letter::Words(words)) = letters.first()
                        && (state.asks.stopped(words.ask) || state.asks.get(words.ask).is_none())
                    {
                        lost.extend(
                            state.lose(words.ask, "Stopped before the child took the message"),
                        );
                        true
                    } else {
                        // A turn that has just ended leaves the way open for one of its own.
                        let first = state.inbox.refusals == 0;
                        let over = first && turn.is_some() && state.over(turn.as_deref());
                        if over {
                            state.inbox.refusals += 1;
                        } else {
                            again = Some(state.inbox.refuse(turn));
                        }
                        state.keep(letters);
                        over
                    }
                }
                // It may have arrived, so it is never sent again.
                Err(error) if error.code == ErrorCode::DeliveryUnknown => {
                    match letters.first() {
                        Some(Letter::Words(words)) => state.asks.unconfirmed = Some(words.ask),
                        _ => state.doubt(core),
                    }
                    // It can still show.
                    if let Some(sent) = sending {
                        state.inbox.remember(sent, turn);
                    }
                    problem = Some(format!(
                        "It is not known whether {} got a message of Arco: {error}",
                        state.summary.id
                    ));
                    true
                }
                Err(error) => {
                    problem = Some(format!(
                        "{} did not take a message of Arco: {error}",
                        state.summary.id
                    ));
                    lost = state.refuse(&mut letters, &error);
                    // News waits until the conversation works again.
                    state.inbox.quiet |= !letters.is_empty();
                    state.inbox.put_back(letters);
                    false
                }
            }
        };
        self.save_family();
        self.tell_parent(lost, false);
        if let Some(problem) = problem {
            core.home.log(&problem);
        }
        if let Some(time) = again {
            self.check_inbox_in(time);
        }
        follow
    }

    /// The agent never reads this message, because its turn was stopped before that. News goes back
    /// and joins the next turn. What a parent wrote ends with the turn that it was meant for. What
    /// the user wrote waits with what they queued.
    pub(super) fn take_back(self: &Arc<Self>, item: &str) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        let news = {
            let mut state = self.state.lock().unwrap();
            match state.inbox.never_read(item) {
                Some(news) => news,
                None => {
                    state.return_unread(&core, item);
                    Vec::new()
                }
            }
        };
        let unread = |kept: &KeptNews| core.is_unread(&kept.news);
        let news: Vec<_> = news.into_iter().filter(unread).collect();
        let again = {
            let mut state = self.state.lock().unwrap();
            let session = state.session.as_ref();
            let turn = session.and_then(|session| session.steerable_turn());
            state.return_news(news, turn)
        };
        self.save_family();
        if let Some(time) = again {
            self.check_inbox_in(time);
        }
        if self.ready_to_send() {
            let thread = Arc::clone(self);
            tokio::spawn(async move { thread.send_queued().await });
        }
    }

    /// Tells this conversation that a turn of one of its children has ended. `behind` says that the
    /// child went on with it by itself while a turn before is still to be read here. The answer to
    /// that names this one as well. So a turn that runs here gets no message about it, and of
    /// several such turns the latest is enough.
    pub(super) fn post_news(self: &Arc<Self>, news: ChildNews, behind: bool) {
        {
            let mut state = self.state.lock().unwrap();
            // Native ends have already been distinguished by the activity transition.
            let native = state.native_news(&news);
            if !native && state.inbox.news().contains(&news) {
                return;
            }
            let inbox = &mut state.inbox;
            if behind {
                inbox.held.retain(|kept| kept.news.child != news.child);
                inbox.waiting.retain(|letter| {
                    !matches!(letter, Letter::News(posted)
                        if posted.behind && posted.kept.news.child == news.child)
                });
            }
            let kept = KeptNews {
                news,
                at: (!native).then(now),
            };
            if behind {
                inbox.held.push(kept);
            } else {
                inbox.waiting.push_back(kept.into());
            }
            inbox.gather.get_or_insert_with(|| Instant::now() + GATHER);
            state.release_held();
        }
        self.save_family();
        self.check_inbox_in(GATHER);
    }

    /// Everything ends here for now, so nothing begins a turn before the user writes.
    pub(crate) fn expect_no_turns(&self) {
        self.state.lock().unwrap().inbox.rest();
    }

    /// Takes back what this conversation was not told yet about a child: what `known` says of it.
    pub(super) fn withdraw_news(self: &Arc<Self>, known: &impl Fn(&ChildNews) -> bool) {
        self.withdraw(|posted| known(&posted.kept.news), |kept| known(&kept.news));
    }

    fn withdraw(
        self: &Arc<Self>,
        waiting: impl Fn(&Posted) -> bool,
        held: impl Fn(&KeptNews) -> bool,
    ) {
        let changed = {
            let mut state = self.state.lock().unwrap();
            let inbox = &mut state.inbox;
            let before = inbox.waiting.len() + inbox.held.len();
            let gone = |letter: &Letter| matches!(letter, Letter::News(posted) if waiting(posted));
            inbox.waiting.retain(|letter| !gone(letter));
            inbox.held.retain(|kept| !held(kept));
            before != inbox.waiting.len() + inbox.held.len()
        };
        if changed {
            self.save_family();
        }
    }

    /// The agent here has just read a turn of this child, and the answer named the others that it
    /// has yet to read. A turn that ended after that is news.
    fn heard_of(self: &Arc<Self>, child: &str, named: &BTreeSet<u32>) {
        let told = |kept: &KeptNews| {
            let named = kept.news.turn.is_some_and(|turn| named.contains(&turn));
            named && kept.news.child == child
        };
        self.withdraw(|posted| posted.behind && told(&posted.kept), told);
        {
            let mut state = self.state.lock().unwrap();
            let inbox = &mut state.inbox;
            let (later, held): (Vec<_>, Vec<_>) = std::mem::take(&mut inbox.held)
                .into_iter()
                .partition(|kept| kept.news.child == child);
            inbox.held = held;
            if later.is_empty() {
                return;
            }
            inbox.waiting.extend(later.into_iter().map(Letter::from));
        }
        self.check_inbox();
    }

    /// The user can have gone on with another agent. What the children of the one before have done
    /// is not for that one, so it stays here until the conversation is back. The user hears of it
    /// where they are.
    async fn look_for_member(self: &Arc<Self>) {
        let id = self.state.lock().unwrap().summary.id.clone();
        let Some(core) = self.core.upgrade().filter(|core| core.managed_thread(&id)) else {
            return;
        };
        let active = core.active_member(id.clone()).await.ok().flatten();
        let Some(active) = active.filter(|active| *active != id) else {
            return;
        };
        let news: Vec<_> = {
            let mut state = self.state.lock().unwrap();
            state.inbox.away = true;
            let waiting = state.inbox.waiting.iter_mut();
            let news = waiting.filter_map(|letter| match letter {
                Letter::News(posted) => Some(posted),
                Letter::Words(_) => None,
            });
            let new = news.filter_map(|posted| {
                let known = std::mem::replace(&mut posted.announced, true);
                (!known).then(|| posted.kept.news.clone())
            });
            new.collect()
        };
        let told: Vec<_> = news.iter().map(|news| self.titled(&core, news)).collect();
        if told.is_empty() {
            return;
        }
        let Ok(member) = core.thread(&active).await else {
            return;
        };
        // A page of the history has no place for another item.
        if member.materialize_history().await.is_err() {
            return;
        }
        let text = child_news::elsewhere(core.interface_language(), &told);
        let mut state = member.state.lock().unwrap();
        let notice = state.notice_with_level(NoticeLevel::Info, text);
        state.emit(&core, notice);
    }
}

impl Timeline {
    pub(super) fn native_news(&self, news: &ChildNews) -> bool {
        news.turn.is_none()
            && news.answered.is_none()
            && !is_ticket(&news.child)
            && !self.family.children.contains(&news.child)
    }

    /// Whether this is not the running turn any more.
    fn over(&self, turn: Option<&str>) -> bool {
        let session = self.session.as_ref();
        let running = session.and_then(|session| session.steerable_turn());
        !self.active() || running.is_some() && running.as_deref() != turn
    }

    /// Puts letters back that the agent did not get.
    fn keep(&mut self, letters: Vec<Letter>) {
        for letter in &letters {
            if let Letter::Words(words) = letter {
                self.asks.set(words.ask, Stage::Waiting);
            }
        }
        self.inbox.put_back(letters);
    }

    /// Gives up on the words of a parent among these letters. Returns what it has to be told.
    fn refuse(&mut self, letters: &mut Vec<Letter>, error: &AgentError) -> Vec<ChildNews> {
        let mut lost = Vec::new();
        letters.retain(|letter| match letter {
            Letter::Words(words) => {
                lost.extend(self.lose(words.ask, &error.message));
                false
            }
            Letter::News(_) => true,
        });
        lost
    }

    /// Lets the user know that this conversation may not have heard of its children.
    fn doubt(&mut self, core: &Core) {
        let text = match core.interface_language() {
            Lang::Zh => "子会话已结束，但无法确认这里是否收到了通知。",
            Lang::En => {
                "A child session ended, but it is not known whether this conversation heard of it."
            }
        };
        let notice = self.notice_with_level(NoticeLevel::Warning, text.into());
        self.emit(core, notice);
    }

    /// Says once that children do not begin turns here any more until the user writes.
    fn explain_rest(&mut self, core: &Core, wakes: u32) {
        let inbox = &self.inbox;
        let news = |letter: &Letter| matches!(letter, Letter::News(_));
        let news = inbox.waiting.iter().any(news);
        let gathers = inbox.gather.is_some_and(|until| Instant::now() < until);
        let idle = !self.active() && self.queue.is_empty();
        let woken = ChildLimits::reached(wakes, inbox.wakes as usize);
        if !news || gathers || !idle || inbox.quiet || inbox.away || !woken {
            return;
        }
        self.inbox.quiet = true;
        let text = match core.interface_language() {
            Lang::Zh => format!(
                "子会话已结束。你上次发消息之后，子会话已经自动唤醒这里 {wakes} 次，请发一条消息再继续。"
            ),
            Lang::En => format!(
                "A child session ended. Children have woken this conversation {wakes} times since your last message. Send one to go on."
            ),
        };
        let notice = self.notice_with_level(NoticeLevel::Warning, text);
        self.emit(core, notice);
    }
}

impl Core {
    /// Tells a conversation of a turn of one of its children, and keeps the news if it cannot be
    /// opened now. For `behind` see [`Thread::post_news`].
    pub(super) fn tell_parent(self: &Arc<Self>, parent: &str, news: ChildNews, behind: bool) {
        if let Some(thread) = self.sessions.get(parent) {
            thread.post_news(news, behind);
            return;
        }
        if self.keeps_messages() {
            self.keep_news(parent, news);
            return;
        }
        let core = Arc::clone(self);
        let parent = parent.to_owned();
        tokio::spawn(async move {
            let error = match core.thread(&parent).await {
                Ok(thread) => return thread.post_news(news, behind),
                Err(error) => error,
            };
            core.home
                .log(&format!("Could not open {parent} for news: {error}"));
            core.keep_news(&parent, news);
        });
    }

    fn keep_news(&self, parent: &str, news: ChildNews) {
        let saved = self.home.change_state(|state| {
            if let Some(overlay) = state.threads.get_mut(parent) {
                let at = Some(now());
                overlay.child_news.push(KeptNews { news, at });
            }
        });
        if let Err(error) = saved {
            self.home
                .log(&format!("Could not keep news for {parent}: {error}"));
        }
    }

    /// Takes back what a conversation was not told yet about a child, also if it is not open: all
    /// of it, or what the parent knows once it has read this turn.
    pub(super) fn withdraw_news(&self, parent: &str, child: &str, turn: Option<u32>) {
        let about = |news: &ChildNews| {
            news.child == child && (turn.is_none() || news.turn.is_none() || news.turn == turn)
        };
        if let Some(thread) = self.sessions.get(parent) {
            thread.withdraw_news(&about);
            return;
        }
        let known = self.home.read_state(|state| {
            let parent = state.threads.get(parent);
            parent.is_some_and(|parent| parent.child_news.iter().any(|kept| about(&kept.news)))
        });
        if !known {
            return;
        }
        let saved = self.home.change_state(|state| {
            if let Some(overlay) = state.threads.get_mut(parent) {
                overlay.child_news.retain(|kept| !about(&kept.news));
            }
        });
        if let Err(error) = saved {
            self.home
                .log(&format!("Could not take back news for {parent}: {error}"));
        }
    }

    /// A conversation has read this turn of a child. `named` are those that it has yet to read, and
    /// that the answer told it of.
    pub(super) fn turn_was_read(
        &self,
        parent: &str,
        child: &str,
        turn: u32,
        named: &BTreeSet<u32>,
    ) {
        self.withdraw_news(parent, child, Some(turn));
        if let Some(thread) = self.sessions.get(parent) {
            thread.heard_of(child, named);
        }
    }

    /// The user or its parent put this child away, so its parent has not to be told of it.
    pub(crate) fn put_child_away(&self, child: &str) {
        let parent = self.home.read_state(|state| {
            let child = state.threads.get(child)?;
            child.delegated_call.as_ref()?;
            child.delegated_parent.clone()
        });
        if let Some(parent) = parent {
            self.withdraw_news(&parent, child, None);
        }
    }
}

#[cfg(test)]
mod unread;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::{ChildTurnResult, ItemDraft, new_summary};

    #[test]
    fn a_snapshot_during_packing_keeps_both_the_outgoing_and_new_notice() {
        let mut inbox = Inbox::default();
        let ended = |turn| KeptNews {
            news: ChildNews {
                child: "codex:child".into(),
                turn: Some(turn),
                result: ChildTurnResult::Ended,
                answered: None,
            },
            at: Some(i64::from(turn)),
        };
        inbox.waiting.push_back(ended(1).into());
        let outgoing = inbox.take(Next::News);
        assert_eq!(outgoing.len(), 1);
        inbox.waiting.push_back(ended(2).into());
        assert_eq!(inbox.kept(), [ended(1), ended(2)]);
    }

    #[tokio::test]
    async fn a_restored_native_delivery_matches_only_the_end_already_in_history() {
        let root = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(root.path().join("arco"), root.path().into()).unwrap();
        let core = Core::new(home, crate::registry::Registry::default());
        let summary = new_summary("codex", "parent", "Parent".into(), None);
        let parent = Arc::new(Thread::new(&core, Timeline::new(summary.clone())));
        let end = ChildNews {
            child: "codex:worker".into(),
            turn: None,
            result: ChildTurnResult::Ended,
            answered: None,
        };
        parent.post_news(end.clone(), false);
        parent.state.lock().unwrap().inbox.gather = None;
        let first = parent.pack(&core, &summary.id).unwrap();
        assert!(first.save_first);
        assert!(parent.save_before_delivery(&core).await);
        // The same child ends again before the first receipt is written.
        parent.post_news(end, false);
        assert!(parent.save_before_delivery(&core).await);
        for delivered in [false, true] {
            let mut state = Timeline::new(summary.clone());
            core.introduce(&mut state);
            if delivered {
                state.load_items(vec![ItemDraft {
                    id: "receipt".into(),
                    ts: None,
                    turn_id: None,
                    kind: ItemKind::user(vec![ContentBlock::Text {
                        text: first.text.clone(),
                    }]),
                }]);
            }
            state.inbox.attended();
            let reopened = Arc::new(Thread::new(&core, state));
            let parcel = reopened.pack(&core, &summary.id).unwrap();
            assert_eq!(parcel.letters.len(), if delivered { 1 } else { 2 });
        }
    }
}
