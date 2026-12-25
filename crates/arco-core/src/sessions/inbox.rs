//! Messages that Arco sends to a conversation: news about its child sessions, and what the agent
//! of its parent writes. They wait here and not among the messages that the user queued, which
//! they neither wait for nor hold up.
//!
//! A message joins the running turn as soon as the agent takes input there. While the user decides
//! about something it waits, and goes on right after that. It begins a turn only in a conversation
//! that has nothing to do, and never one that the user has something queued for.
use super::child_manage::is_ticket;
use super::child_news::{self, ChildNews, Told};
use super::child_reports::Stage;
use super::{
    AgentError, Arc, AsyncMutex, ContentBlock, Core, Duration, ErrorCode, HashSet, ItemKind,
    MessageSource, NoticeLevel, Result, Session, Thread, ThreadStatus, Timeline, VecDeque,
};
use crate::workflows::Lang;
use arco_proto::rpc::ChildLimits;
use tokio::time::Instant;

/// Children that end close together are reported in one message.
const GATHER: Duration = Duration::from_secs(1);
/// When to try again after the agent refused a message, if nothing changes before. Each time in a
/// row it takes twice as long.
const RETRY: Duration = Duration::from_secs(2);
const LONGEST_RETRY: Duration = Duration::from_secs(60);

/// Refuses a message at the last moment, when the child may do more than its parent.
pub(super) type Vouch = Arc<dyn Fn(&dyn Session) -> Result<()> + Send + Sync>;

pub(super) enum Letter {
    News(ChildNews),
    Words(Words),
}

/// What the agent of the parent wrote.
pub(super) struct Words {
    /// The question that this belongs to.
    pub ask: u64,
    pub text: String,
    pub vouch: Vouch,
}

#[derive(Default)]
pub(super) struct Inbox {
    waiting: VecDeque<Letter>,
    /// News that is being handed over right now.
    leaving: Vec<ChildNews>,
    /// The message that is being handed over shows at this position or later.
    leaving_at: Option<usize>,
    /// The items of messages that are on screen and that the agent never read.
    unread: HashSet<String>,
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
}

enum Way {
    /// Into this turn.
    Join(Arc<dyn Session>, String),
    Begin,
}

/// What goes to the agent in one message.
struct Parcel {
    letters: Vec<Letter>,
    text: String,
    way: Way,
}

impl Inbox {
    /// The news that has not arrived, for the file.
    pub fn news(&self) -> Vec<ChildNews> {
        let waiting = self.waiting.iter().filter_map(|letter| match letter {
            Letter::News(news) => Some(news.clone()),
            Letter::Words(_) => None,
        });
        self.leaving.iter().cloned().chain(waiting).collect()
    }

    /// News from before a restart. Nobody waits for it, so it does not begin a turn.
    pub fn restore(&mut self, news: &[ChildNews]) {
        self.quiet |= !news.is_empty();
        self.waiting.extend(news.iter().cloned().map(Letter::News));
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
        self.has_words() || !self.quiet && !self.waiting.is_empty()
    }

    /// The user stopped this conversation. What its children do next does not start it again.
    pub fn rest(&mut self) {
        self.quiet = true;
    }

    /// The user is here and has written something.
    pub fn attended(&mut self) {
        self.quiet = false;
        self.wakes = 0;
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

    /// Takes what goes in the next message: all the news together, or one message of the parent.
    fn next(&mut self) -> Vec<Letter> {
        if !matches!(self.waiting.front(), Some(Letter::News(_))) {
            return self.waiting.pop_front().into_iter().collect();
        }
        let (news, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|letter| matches!(letter, Letter::News(_)));
        self.waiting = rest.into();
        news
    }

    fn put_back(&mut self, letters: Vec<Letter>) {
        for letter in letters.into_iter().rev() {
            self.waiting.push_front(letter);
        }
    }
}

impl Timeline {
    /// How the next message can go now. `None` if it has to wait.
    fn way(&self, wakes: u32) -> Option<Way> {
        let first = self.inbox.waiting.front()?;
        let news = matches!(first, Letter::News(_));
        if news
            && self
                .inbox
                .gather
                .is_some_and(|until| Instant::now() < until)
        {
            return None;
        }
        let session = self.session.as_ref();
        if self.active() || session.is_some_and(|session| session.has_active_turn()) {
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
            {
                return None;
            }
            let turn = session.steerable_turn()?;
            let refused = self.inbox.refused(Some(&turn));
            return (!refused).then(|| Way::Join(session.clone(), turn));
        }
        // What the user queued goes first, and this joins the turn that it begins. After a stop that
        // rests until the user goes on, and a parent need not wait for them.
        let passes = !news && self.queue_rests;
        let users_turn = !self.queue.is_empty() && !passes;
        let woken = ChildLimits::reached(wakes, self.inbox.wakes as usize);
        let rests = news && (self.inbox.quiet || woken);
        (!users_turn && !rests && !self.inbox.refused(None)).then_some(Way::Begin)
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
            if state.inbox.waiting.is_empty() || core.is_shutting_down() {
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
    pub(super) async fn deliver_words(self: &Arc<Self>, words: Words, first: bool) {
        {
            let mut state = self.state.lock().unwrap();
            if first {
                state.inbox.waiting.push_front(Letter::Words(words));
            } else {
                state.inbox.waiting.push_back(Letter::Words(words));
            }
        }
        // An agent can take its time to confirm a message. It is not lost when nobody waits.
        let delivery = tokio::spawn(Arc::clone(self).deliver());
        let _ = tokio::time::timeout(Duration::from_secs(10), delivery).await;
    }

    /// Returns whether another message can follow.
    async fn deliver_next(self: &Arc<Self>) -> bool {
        let core = self.core.upgrade().filter(|core| !core.is_shutting_down());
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
            let lost: Vec<_> = {
                let mut state = self.state.lock().unwrap();
                state.inbox.quiet = true;
                let words = state.inbox.take_words().into_iter();
                words
                    .filter_map(|words| state.lose(words.ask, &error.message))
                    .collect()
            };
            self.tell_parent(lost);
            return false;
        }
        let id = self.state.lock().unwrap().summary.id.clone();
        let bound = core.membership_ready(&id).await;
        let operation = self.operations.lock().await;
        let Some(parcel) = self.pack(&core, &id) else {
            return false;
        };
        let Parcel { letters, text, way } = parcel;
        if letters.is_empty() {
            self.save_family();
            return true;
        }
        let turn = match &way {
            Way::Join(_, turn) => Some(turn.clone()),
            Way::Begin => None,
        };
        let vouch = letters.iter().find_map(|letter| match letter {
            Letter::Words(words) => Some(words.vouch.clone()),
            Letter::News(_) => None,
        });
        let content = vec![ContentBlock::Text { text }];
        let send = async {
            match way {
                Way::Join(session, turn) => {
                    let sent = self.join_turn(&core, bound, session, turn, content).await;
                    drop(operation);
                    sent
                }
                Way::Begin => self.begin_turn(&core, &id, bound, content, operation).await,
            }
        };
        let send = arco_agent_api::ARCO_MESSAGE.scope((), send);
        let sent = match vouch {
            Some(vouch) => arco_agent_api::HOSTED_PARENT.scope(vouch, send).await,
            None => send.await,
        };
        self.settle_delivery(&core, letters, turn, sent)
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
            let way = state.way(core.child_limits().wakes)?;
            (way, state.inbox.next())
        };
        letters.retain(|letter| match letter {
            Letter::News(news) => core.is_unread(news) && !self.was_told(news),
            Letter::Words(_) => true,
        });
        let news: Vec<_> = letters
            .iter()
            .filter_map(|letter| match letter {
                Letter::News(news) => Some(news.clone()),
                Letter::Words(_) => None,
            })
            .collect();
        let text = if news.is_empty() {
            match letters.first() {
                Some(Letter::Words(words)) => words.text.clone(),
                _ => String::new(),
            }
        } else {
            let told: Vec<_> = news.iter().map(|news| self.titled(core, news)).collect();
            let text = child_news::message(core.interface_language(), &told);
            // Its text cannot name these in a way that is known again.
            if told
                .iter()
                .any(|told| !told.hosted || is_ticket(&told.news.child))
            {
                let children = news.iter().cloned().map(ChildNews::turn).collect();
                self.state.lock().unwrap().family.note(&text, children);
            }
            text
        };
        {
            let mut state = self.state.lock().unwrap();
            let at = state.items.len();
            state.inbox.gather = None;
            state.inbox.leaving = news;
            state.inbox.leaving_at = Some(at);
            if let Some(Letter::Words(words)) = letters.first() {
                state.family.expect(&words.text);
                let joined = matches!(way, Way::Join(..));
                state.asks.set(words.ask, Stage::Sent { at, joined });
            }
        }
        Some(Parcel { letters, text, way })
    }

    /// Whether the agent has a message about this turn already. Arco can have been closed right
    /// after it was sent.
    fn was_told(&self, news: &ChildNews) -> bool {
        let state = self.state.lock().unwrap();
        news.turn.is_some()
            && state.items.iter().any(|item| match &item.kind {
                ItemKind::UserMessage {
                    from: Some(MessageSource::Arco { children }),
                    ..
                } => {
                    let about = |child: &super::ChildTurn| {
                        child.thread_id == news.child && child.turn == news.turn
                    };
                    children.iter().any(about) && !state.inbox.unread.contains(&item.id)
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
            state.inbox.leaving.clear();
            state.inbox.leaving_at = None;
            match sent {
                Ok(()) => {
                    state.inbox.refusals = 0;
                    state.inbox.refused = None;
                    let news = matches!(letters.first(), Some(Letter::News(_)));
                    if news && turn.is_none() {
                        state.inbox.wakes += 1;
                    }
                    true
                }
                // The agent does not have it: the turn is over, or something else came first.
                Err(error) if error.code == ErrorCode::Busy => {
                    let wait = RETRY * 2_u32.pow(state.inbox.refusals.min(5));
                    let wait = wait.min(LONGEST_RETRY);
                    // A turn that has just ended leaves the way open for one of its own.
                    let first = state.inbox.refusals == 0;
                    let over = first && turn.is_some() && state.over(turn.as_deref());
                    state.inbox.refusals += 1;
                    if !over {
                        state.inbox.refused = Some((turn, Instant::now() + wait));
                        again = Some(wait);
                    }
                    state.keep(letters);
                    over
                }
                // It may have arrived, so it is never sent again.
                Err(error) if error.code == ErrorCode::DeliveryUnknown => {
                    match letters.first() {
                        Some(Letter::Words(words)) => state.asks.unconfirmed = Some(words.ask),
                        _ => state.doubt(core),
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
        self.tell_parent(lost);
        if let Some(problem) = problem {
            core.home.log(&problem);
        }
        if let Some(time) = again {
            self.check_inbox_in(time);
        }
        follow
    }

    /// The agent never reads this message, because its turn was stopped before that. News goes back
    /// and joins the next turn. What a parent wrote ends with the turn that it was meant for.
    pub(super) fn take_back(self: &Arc<Self>, item: &str) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        let news = {
            let mut state = self.state.lock().unwrap();
            let Some(&at) = state.by_id.get(item) else {
                return;
            };
            let text = match &state.items[at].kind {
                ItemKind::UserMessage {
                    content,
                    from: Some(MessageSource::Arco { .. }),
                } => super::family::words(content),
                _ => return,
            };
            state.inbox.unread.insert(item.to_owned());
            // What becomes of the message that is on its way now is known soon.
            if state.inbox.leaving_at.is_some_and(|first| at >= first) {
                return;
            }
            let own = |id: &str| state.family.children.contains(id);
            text.and_then(|text| child_news::read_back(&text, own))
        };
        let news: Vec<_> = news.into_iter().flatten().collect();
        let news: Vec<_> = news.into_iter().filter(|one| core.is_unread(one)).collect();
        {
            let mut state = self.state.lock().unwrap();
            let known = state.inbox.news();
            let news = news.into_iter().filter(|one| !known.contains(one));
            let letters: Vec<_> = news.map(Letter::News).collect();
            state.inbox.quiet |= !letters.is_empty();
            state.inbox.put_back(letters);
        }
        self.save_family();
        self.check_inbox();
    }

    /// Tells this conversation that a turn of one of its children has ended.
    pub(super) fn post_news(self: &Arc<Self>, news: ChildNews) {
        {
            let mut state = self.state.lock().unwrap();
            let inbox = &mut state.inbox;
            if inbox.news().contains(&news) {
                return;
            }
            inbox.gather.get_or_insert_with(|| Instant::now() + GATHER);
            inbox.waiting.push_back(Letter::News(news));
        }
        self.save_family();
        self.check_inbox_in(GATHER);
    }

    /// Takes back what this conversation was not told yet about a child: what `known` says of it.
    pub(super) fn withdraw_news(self: &Arc<Self>, known: &impl Fn(&ChildNews) -> bool) {
        let changed = {
            let mut state = self.state.lock().unwrap();
            let waiting = &mut state.inbox.waiting;
            let before = waiting.len();
            waiting.retain(|letter| !matches!(letter, Letter::News(news) if known(news)));
            before != waiting.len()
        };
        if changed {
            self.save_family();
        }
    }
}

impl Timeline {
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
        let news = matches!(inbox.waiting.front(), Some(Letter::News(_)));
        let gathers = inbox.gather.is_some_and(|until| Instant::now() < until);
        let idle = !self.active() && self.queue.is_empty();
        let woken = ChildLimits::reached(wakes, inbox.wakes as usize);
        if !news || gathers || !idle || inbox.quiet || !woken {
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
    /// opened now.
    pub(super) fn tell_parent(self: &Arc<Self>, parent: &str, news: ChildNews) {
        if let Some(thread) = self.sessions.get(parent) {
            thread.post_news(news);
            return;
        }
        if self.is_shutting_down() {
            self.keep_news(parent, news);
            return;
        }
        let core = Arc::clone(self);
        let parent = parent.to_owned();
        tokio::spawn(async move {
            let error = match core.thread(&parent).await {
                Ok(thread) => return thread.post_news(news),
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
                overlay.child_news.push(news);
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
            parent.is_some_and(|parent| parent.child_news.iter().any(about))
        });
        if !known {
            return;
        }
        let saved = self.home.change_state(|state| {
            if let Some(overlay) = state.threads.get_mut(parent) {
                overlay.child_news.retain(|news| !about(news));
            }
        });
        if let Err(error) = saved {
            self.home
                .log(&format!("Could not take back news for {parent}: {error}"));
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
