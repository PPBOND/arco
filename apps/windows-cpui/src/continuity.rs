//! Presentation-only logical routes. Never merge native IDs, drafts or approvals.
use crate::{
    Conversation,
    application::Pending,
    document::{Block, PreparedBlock},
    reading::Spot,
    timeline::cache::blocks_bytes,
};
use arco_proto::{
    AgentInfo, ConfigOption,
    conversation::{Binding, TimelinePage},
};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

#[derive(Default)]
pub(crate) struct Routes {
    pub by_id: HashMap<String, Arc<Binding>>,
    pub requested: HashSet<String>,
    /// Binding updates can lag behind confirmed removals. A filtered catalogue is not a deletion.
    #[cfg(windows)]
    pub removed: HashSet<String>,
}

impl Routes {
    /// Returns the accepted binding and whether a different native session took over.
    pub fn apply(&mut self, group: Binding) -> Option<(Arc<Binding>, bool)> {
        let mut changed = group.active != group.root;
        // A handoff can replace a member. The old active ID need no longer be in the group.
        if let Some(old) = group
            .members
            .iter()
            .filter_map(|id| self.by_id.get(id))
            .find(|old| old.root == group.root)
            .cloned()
        {
            if old.revision > group.revision
                || (old.revision == group.revision
                    && old.active == group.active
                    && old.members == group.members)
            {
                return None;
            }
            changed = old.active != group.active;
            for id in &old.members {
                self.by_id.remove(id);
            }
        }
        let group = Arc::new(group);
        for id in &group.members {
            self.by_id.insert(id.clone(), group.clone());
        }
        Some((group, changed))
    }

    pub fn active<'a>(&'a self, id: &'a str) -> &'a str {
        self.by_id.get(id).map_or(id, |group| group.active.as_str())
    }

    pub fn root<'a>(&'a self, id: &'a str) -> &'a str {
        self.by_id.get(id).map_or(id, |group| group.root.as_str())
    }
}

/// What earlier sessions of the open conversation said, as far as it is loaded. Reading the
/// conversation again keeps it, until something else can take its place.
#[derive(Default)]
pub(crate) struct Past {
    /// Where the open session goes on in its own history. What it has before that is told here.
    pub first: u64,
    revision: Option<u64>,
    /// The revision of the sessions of the conversation when it was read.
    route: Option<u64>,
    /// The next page: its segment, and the item that it ends before.
    next: Option<(i64, Option<u64>)>,
    fetch: Fetch,
    /// The page that was asked for, while its answers are parsed.
    incoming: Option<Incoming>,
    /// The newest first.
    rows: Vec<PastRow>,
    /// A refresh replaces these together with the rows, even for edits of equal byte length.
    bubbles: std::cell::RefCell<crate::user_message::PastBubbles>,
    speakers: Vec<(i64, Speaker)>,
    /// The same after a change of the history. It takes over once it reaches as far as the reader.
    fresh: Option<Box<Past>>,
    tries: u32,
    bytes: usize,
}

struct Incoming {
    page: Arc<TimelinePage>,
    quiet: bool,
    /// Nothing until a worker takes it.
    answers: Option<oneshot::Receiver<Answers>>,
}

/// The blocks of each message of a page that is an answer.
type Answers = Vec<Vec<PreparedBlock>>;

fn is_answer(role: &str) -> bool {
    matches!(role, "Assistant" | "Assistant · unverified")
}

/// Stops with nothing once the page is no longer `wanted`.
fn parse_answers(page: &TimelinePage, wanted: impl Fn() -> bool) -> Option<Answers> {
    let rows = page.page.rows.iter();
    rows.map(|row| {
        wanted().then(|| {
            if is_answer(&row.role) {
                crate::document::prepare_answer(&row.text)
            } else {
                Vec::new()
            }
        })
    })
    .collect()
}

#[derive(Debug, Default, PartialEq)]
enum Fetch {
    #[default]
    Idle,
    /// The number of the request. A `quiet` one only confirms what is here, or renews it.
    Asked {
        ticket: u64,
        quiet: bool,
        since: Instant,
    },
    /// The conversation has earlier sessions, and the host does not know of them yet.
    Again {
        at: Instant,
    },
    Failed {
        reason: String,
        quiet: bool,
    },
    Nothing,
}

pub(crate) struct PastRow {
    segment: i64,
    /// Counted from the end of the segment.
    number: usize,
    /// How many lines of the list the messages after it take.
    after: usize,
    pub(crate) said: Said,
}

impl PastRow {
    /// Each block of an answer is a line of its own in the list, so that a long one is drawn only
    /// where it shows.
    pub(crate) fn lines(&self) -> usize {
        match &self.said {
            Said::Answer { blocks, .. } => blocks.len().max(1),
            Said::User(_) | Said::Note(_) => 1,
        }
    }

    /// What stays the same when more is loaded.
    pub(crate) fn id(&self) -> (i64, usize) {
        (self.segment, self.number)
    }
}

pub(crate) enum Said {
    User(String),
    Answer {
        text: String,
        blocks: Vec<Block>,
        unverified: bool,
    },
    Note(String),
}

const RETAINED: &str = "Only an excerpt is here, because the original record could not be read";

/// The agent and the model of a segment.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Speaker {
    pub(crate) agent: String,
    pub(crate) model: Option<String>,
}

impl Speaker {
    /// The names that Arco shows for them, and never an ID.
    pub(crate) fn name(&self, agents: &[AgentInfo], options: &[ConfigOption]) -> String {
        let harness = arco_proto::harness_of(&self.agent);
        let find = |id: &str| agents.iter().find(|agent| agent.id == id);
        // An account that was removed since goes by its program.
        let agent = find(&self.agent).or_else(|| find(harness));
        let agent = agent.map_or_else(
            || crate::workflows::display_model(harness),
            |agent| agent.name.clone(),
        );
        let Some(model) = self.model.as_deref().filter(|model| !model.is_empty()) else {
            return agent;
        };
        let choices = options.iter().flat_map(|option| &option.choices);
        let known = choices
            .filter(|choice| choice.value == model && !choice.name.is_empty())
            .map(|choice| choice.name.clone());
        let model = known.into_iter().next();
        let model = model.unwrap_or_else(|| crate::workflows::display_model(self.model()));
        [agent, model].join(" · ")
    }

    fn model(&self) -> &str {
        self.model.as_deref().unwrap_or_default()
    }
}

/// What stands above the first message that is loaded. It always takes one line of the same
/// height, so that nothing moves when it changes.
pub(crate) enum Above {
    /// More of the open session, which loads as the reader comes near.
    Older {
        busy: bool,
    },
    Loading,
    More,
    Failed(String),
    Nothing,
}

impl Above {
    pub(crate) const HEIGHT: f32 = 32.;

    /// Whether the reader asks for what is still to come.
    pub(crate) fn show(&self, ui: &mut cpui::Ui<'_>, zh: bool) -> bool {
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let scale = ui.theme().text_scale;
        let line = ui.row().w_fill().h(Self::HEIGHT * scale).px(20).gap(8);
        line.justify_center().items_center().children(|ui| {
            let words = |ui: &mut cpui::Ui<'_>, text: &str| {
                ui.text(text).text_sm().muted().truncate().tooltip(text);
            };
            match self {
                Self::Older { busy } => {
                    if *busy {
                        crate::activity::loading(ui, 14.);
                    }
                    false
                }
                Self::Loading => {
                    crate::activity::loading(ui, 14.);
                    words(ui, tr("正在加载更早的消息…", "Loading earlier messages…"));
                    false
                }
                Self::More => {
                    let label = tr("查看更早的消息", "Load earlier messages");
                    ui.button(label).small().ghost().clicked()
                }
                Self::Failed(reason) => {
                    let what = tr("更早的消息没有加载出来", "Earlier messages did not load");
                    words(ui, &[what, reason].join(" · "));
                    ui.button(tr("重试", "Retry")).small().ghost().clicked()
                }
                Self::Nothing => {
                    let what = tr("没有找到更早的消息", "No earlier messages were found");
                    words(ui, what);
                    ui.button(tr("重试", "Retry")).small().ghost().clicked()
                }
            }
        })
    }
}

impl Past {
    /// How often a host is asked again that has nothing, and how long that takes at first.
    const TRIES: u32 = 4;
    const PAUSE: Duration = Duration::from_secs(1);
    /// Most conversations have no earlier sessions, which a read says at once. When it is not
    /// known, only a read that takes longer is shown.
    const SHORT: Duration = Duration::from_millis(400);
    /// Answers with fewer bytes than this in a page are parsed at once.
    const BRIEF: usize = 8 * 1024;
    /// How long a page waits when all workers have enough to do.
    const BUSY: Duration = Duration::from_millis(8);

    /// How many messages are loaded.
    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    /// How many lines of the list they take. Those are counted from the last one up.
    pub(crate) fn lines(&self) -> usize {
        self.rows.last().map_or(0, |row| row.after + row.lines())
    }

    /// The message that a line belongs to, and which of its lines that is, from its first one.
    fn at(&self, line: usize) -> Option<(usize, usize)> {
        let index = self.rows.partition_point(|row| row.after <= line);
        let index = index.checked_sub(1)?;
        let row = &self.rows[index];
        let part = row.lines().checked_sub(line - row.after + 1)?;
        Some((index, part))
    }

    pub(crate) fn row(&self, line: usize) -> Option<(&PastRow, usize)> {
        let (index, part) = self.at(line)?;
        Some((&self.rows[index], part))
    }

    pub(crate) fn spot(&self, line: usize) -> Option<Spot> {
        let (row, part) = self.row(line)?;
        Some(Spot::Past(row.segment, row.number, part))
    }

    fn message(&self, segment: i64, number: usize) -> Option<&PastRow> {
        let order = |row: &PastRow| segment.cmp(&row.segment).then(row.number.cmp(&number));
        let index = self.rows.binary_search_by(order).ok()?;
        Some(&self.rows[index])
    }

    /// The line of a part of a message, whose number stays when older ones load, and what is
    /// there now. A message that was read again can have fewer parts.
    pub(crate) fn find(
        &self,
        (segment, number): (i64, usize),
        part: usize,
    ) -> Option<(usize, Spot)> {
        let row = self.message(segment, number)?;
        let last = row.lines() - 1;
        let part = part.min(last);
        Some((row.after + last - part, Spot::Past(segment, number, part)))
    }

    /// Who spoke from this line on, if it is the first one of a segment that is loaded.
    pub(crate) fn heading(&self, line: usize) -> Option<&Speaker> {
        let (index, part) = self.at(line)?;
        let segment = self.rows[index].segment;
        let before = self.rows.get(index + 1).map(|row| row.segment);
        if part > 0 || before == Some(segment) {
            return None;
        }
        let mut speakers = self.speakers.iter();
        speakers
            .find(|(of, _)| *of == segment)
            .map(|(_, speaker)| speaker)
    }

    /// `handed_on` says whether the open session went on from another one, if that is known.
    pub(crate) fn above(&self, handed_on: Option<bool>) -> Option<Above> {
        let first = self.rows.is_empty();
        match &self.fetch {
            Fetch::Asked { since, .. } if first => {
                let shown = handed_on.unwrap_or(since.elapsed() >= Self::SHORT);
                shown.then_some(Above::Loading)
            }
            Fetch::Again { .. } => Some(Above::Loading),
            Fetch::Failed { reason, .. } if !first || handed_on != Some(false) => {
                Some(Above::Failed(reason.clone()))
            }
            Fetch::Nothing => Some(Above::Nothing),
            Fetch::Asked { .. } if self.next.is_some() => Some(Above::Loading),
            _ if self.next.is_some() => Some(Above::More),
            _ => None,
        }
    }

    /// Whether the next page can be read now. One that failed waits for the reader.
    pub(crate) fn can_load(&self) -> bool {
        self.next.is_some() && self.fetch == Fetch::Idle
    }

    /// Whether everything is here.
    pub(crate) fn whole(&self) -> bool {
        self.next.is_none() && matches!(self.fetch, Fetch::Idle | Fetch::Nothing)
    }

    pub(crate) fn bytes(&self) -> usize {
        self.bytes + self.rows.capacity() * size_of::<PastRow>() + self.bubbles.borrow().bytes
    }

    pub(crate) fn with_user_spans<R>(
        &self,
        row: &PastRow,
        text: &str,
        draw: impl FnOnce(&[crate::user_message::Span]) -> R,
    ) -> R {
        self.bubbles.borrow_mut().with_spans(row.after, text, draw)
    }

    /// Keeps what is loaded while another conversation is open. Nobody takes an answer then.
    pub(crate) fn put_away(mut self) -> Self {
        // An interrupted refresh never confirmed the cached rows for this route.
        if matches!(
            self.fetch,
            Fetch::Asked { quiet: true, .. } | Fetch::Failed { quiet: true, .. } | Fetch::Nothing
        ) {
            self.route = None;
        }
        self.fetch = Fetch::Idle;
        self.incoming = None;
        self.fresh = None;
        self
    }

    /// `answers` has the blocks of each message of the page.
    fn extend(&mut self, page: TimelinePage, answers: Answers, zh: bool) {
        let TimelinePage {
            revision,
            first,
            model,
            next,
            page,
            ..
        } = page;
        (self.revision, self.first) = (Some(revision), first);
        self.next = next.map(|segment| (segment, page.before));
        let (segment, id) = (page.segment, page.thread_id);
        let agent = id.split(':').next().unwrap_or_default().to_owned();
        if self.speakers.last().is_none_or(|(of, _)| *of != segment) {
            self.speakers.push((segment, Speaker { agent, model }));
        }
        let last = self.rows.last().filter(|row| row.segment == segment);
        let mut number = last.map_or(0, |row| row.number + 1);
        for (row, blocks) in page.rows.into_iter().zip(answers).rev() {
            let said = match row.role.as_str() {
                "User" => Said::User(row.text),
                role if is_answer(role) => Said::Answer {
                    text: row.text,
                    blocks: blocks.into_iter().map(crate::document::localize).collect(),
                    unverified: row.role != "Assistant",
                },
                "History note" if zh && row.text == RETAINED => {
                    Said::Note("这一段只有摘录，原始记录读不到了".into())
                }
                _ => Said::Note(format!("{} · {}", row.role, row.text)),
            };
            self.push(segment, &mut number, said);
        }
        if number == 0 && page.before.is_none() {
            let text = if zh {
                "这段历史暂无可读内容"
            } else {
                "No readable messages in this segment"
            };
            self.push(segment, &mut number, Said::Note(text.into()));
        }
    }

    #[cfg(test)]
    pub(crate) fn hurry_for_test(&mut self) {
        if let Fetch::Again { at } = &mut self.fetch {
            *at = Instant::now();
        }
    }

    fn push(&mut self, segment: i64, number: &mut usize, said: Said) {
        let (Said::User(text) | Said::Answer { text, .. } | Said::Note(text)) = &said;
        self.bytes += text.capacity();
        // They never change here, so they are counted once and not for each update of a session
        // that is kept.
        if let Said::Answer { blocks, .. } = &said {
            self.bytes += blocks_bytes(blocks);
        }
        let after = self.lines();
        self.rows.push(PastRow {
            segment,
            number: *number,
            after,
            said,
        });
        *number += 1;
    }

    /// Whether it has what the reader looks at, or never will.
    fn reaches(&self, spot: Option<Spot>) -> bool {
        let Some(Spot::Past(segment, number, _)) = spot else {
            return true;
        };
        let older = self.rows.last().is_some_and(|row| row.segment < segment);
        older || self.next.is_none() || self.message(segment, number).is_some()
    }
}

impl Conversation {
    pub(crate) fn title_owner<'a>(
        &'a self,
        thread: &'a arco_proto::ThreadSummary,
    ) -> &'a arco_proto::ThreadSummary {
        let root = self.product.continuity.logical.root(&thread.id);
        if root == thread.id {
            return thread;
        }
        self.product
            .catalogue
            .ids
            .get(root)
            .and_then(|&index| self.catalog.get(index))
            .filter(|row| row.id == root)
            .unwrap_or(thread)
    }

    pub(crate) fn request_bindings(&mut self, ids: Vec<String>) {
        let mut ids = ids.into_iter();
        while !ids.as_slice().is_empty() {
            let chunk: Vec<_> = ids.by_ref().take(500).collect();
            self.rpc(
                "conversations.bindings",
                json!({"threadIds":chunk}),
                Pending::Bindings(chunk),
            );
        }
    }
    /// Reads what earlier sessions of the open conversation said. What is here already stays, and
    /// is only confirmed.
    pub(crate) fn request_past(&mut self) {
        let past = &self.product.continuity.past;
        if self.selected.is_empty() || matches!(past.fetch, Fetch::Asked { .. }) {
            return;
        }
        self.ask_past(None, past.revision.is_some());
    }

    /// Reads the next page, or tries again what failed.
    pub(crate) fn more_past(&mut self) {
        let past = &self.product.continuity.past;
        if self.selected.is_empty() || matches!(past.fetch, Fetch::Asked { .. }) {
            return;
        }
        let page = past.revision.zip(past.next);
        if page.is_none() || matches!(past.fetch, Fetch::Failed { quiet: true, .. }) {
            return self.request_past();
        }
        self.ask_past(page, false);
    }

    fn ask_past(&mut self, page: Option<(u64, (i64, Option<u64>))>, quiet: bool) {
        let mut params = json!({"threadId":self.selected});
        if let Some((revision, (segment, before))) = page {
            params["revision"] = json!(revision);
            params["segment"] = json!(segment);
            params["before"] = json!(before);
        }
        let ticket = self.product.next + 1;
        let route = self.route_revision();
        let past = &mut self.product.continuity.past;
        past.route = route.or(past.route);
        past.fetch = Fetch::Asked {
            ticket,
            quiet,
            since: Instant::now(),
        };
        self.rpc(
            "conversations.timeline",
            params,
            Pending::Past(self.selected.clone(), ticket),
        );
    }

    fn route_revision(&self) -> Option<u64> {
        let group = self.product.continuity.logical.by_id.get(&self.selected);
        group.map(|group| group.revision)
    }

    /// Whether the open session went on from another one, as far as that is known.
    pub(crate) fn handed_on(&self) -> Option<bool> {
        let group = self.product.continuity.logical.by_id.get(&self.selected)?;
        Some(group.members.len() > 1 && group.active == self.selected)
    }

    /// Whether what is here was read for the sessions that the conversation has now.
    pub(crate) fn past_is_current(&self) -> bool {
        let past = &self.product.continuity.past;
        let route = self.route_revision();
        past.revision.is_some() && route.is_some() && past.route == route
    }

    /// Whether there is nothing here yet, or the last read did not work.
    pub(crate) fn lacks_past(&self) -> bool {
        let past = &self.product.continuity.past;
        past.revision.is_none() || matches!(past.fetch, Fetch::Failed { .. } | Fetch::Nothing)
    }

    /// Reads it again after the conversation went to another session and back.
    pub(crate) fn past_routed(&mut self) {
        let Some(route) = self.route_revision() else {
            return;
        };
        let handed_on = self.handed_on() == Some(true);
        let past = &mut self.product.continuity.past;
        let before = past.route.replace(route);
        let unread = past.revision.is_none() && past.fetch == Fetch::Idle;
        if handed_on && before.is_some_and(|before| before != route) {
            // Supersede both the RPC ticket and any worker still parsing the old route.
            past.incoming = None;
            past.fresh = None;
            past.tries = 0;
            let quiet = past.revision.is_some();
            self.ask_past(None, quiet);
        } else if handed_on && unread {
            self.request_past();
        }
    }

    /// Asks a host again that had nothing. Returns when to look the next time.
    pub(crate) fn poll_past(&mut self) -> Option<Duration> {
        let past = &self.product.continuity.past;
        let at = match past.fetch {
            Fetch::Asked { since, .. } if past.rows.is_empty() => {
                return Past::SHORT.checked_sub(since.elapsed());
            }
            Fetch::Again { at } => at,
            _ => return None,
        };
        let wait = at.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            return Some(wait);
        }
        self.request_past();
        None
    }

    /// Takes a page, `None` when there is none, or why it did not come.
    pub(crate) fn receive_past(
        &mut self,
        id: &str,
        ticket: u64,
        reply: Result<Option<TimelinePage>, (&str, &str)>,
    ) {
        let past = &mut self.product.continuity.past;
        let Fetch::Asked {
            ticket: of, quiet, ..
        } = past.fetch
        else {
            return;
        };
        if id != self.selected || of != ticket {
            return;
        }
        let page = match reply {
            Ok(Some(page)) => page,
            other => return self.lack_past(other.map(|_| ()), quiet),
        };
        let known = (past.revision, past.first) == (Some(page.revision), page.first);
        if quiet && past.fresh.is_none() && known {
            past.fetch = Fetch::Idle;
            return;
        }
        let answers = page.page.rows.iter().filter(|row| is_answer(&row.role));
        if answers.map(|row| row.text.len()).sum::<usize>() < Past::BRIEF {
            let answers = parse_answers(&page, || true).unwrap_or_default();
            self.take_past(page, answers, quiet);
            return;
        }
        // It counts as asked for until its answers are parsed.
        past.incoming = Some(Incoming {
            page: Arc::new(page),
            quiet,
            answers: None,
        });
    }

    /// Has the page that came in parsed by a worker, and takes it once that is done. Returns when
    /// to look again if no worker was free.
    pub(crate) fn poll_past_page(&mut self, waker: &cpui::Waker) -> Option<Duration> {
        use oneshot::error::TryRecvError;
        let past = &mut self.product.continuity.past;
        let incoming = past.incoming.as_mut()?;
        let Some(ready) = &mut incoming.answers else {
            let (result, ready) = oneshot::channel();
            let (page, waker) = (incoming.page.clone(), waker.clone());
            let work = move || {
                let parse = || parse_answers(&page, || !result.is_closed());
                let answers = std::panic::catch_unwind(std::panic::AssertUnwindSafe(parse));
                drop(page);
                match answers {
                    Ok(Some(answers)) => drop(result.send(answers)),
                    _ => drop(result),
                }
                waker.wake();
            };
            if crate::history_load::background(work).is_err() {
                return Some(Past::BUSY);
            }
            incoming.answers = Some(ready);
            return None;
        };
        let answers = match ready.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Ok(answers) => Some(answers),
            Err(TryRecvError::Closed) => None,
        };
        let Incoming { page, quiet, .. } = past.incoming.take()?;
        if let Some(answers) = answers {
            self.take_past(Arc::unwrap_or_clone(page), answers, quiet);
        } else {
            let reason = "The messages could not be prepared";
            self.lack_past(Err(("internal", reason)), quiet);
        }
        None
    }

    fn take_past(&mut self, page: TimelinePage, answers: Answers, quiet: bool) {
        let zh = crate::assets::language(&self.product.prefs).starts_with("zh");
        let past = &mut self.product.continuity.past;
        past.fetch = Fetch::Idle;
        if let Some(fresh) = &mut past.fresh {
            fresh.extend(page, answers, zh);
            self.renew_past();
        } else if quiet {
            let mut fresh = Box::<Past>::default();
            fresh.extend(page, answers, zh);
            past.fresh = Some(fresh);
            self.renew_past();
        } else {
            let loaded = past.len();
            past.extend(page, answers, zh);
            // A page can hold nothing but steps.
            if past.len() == loaded && past.can_load() {
                self.more_past();
            }
        }
    }

    /// There is no page, or it did not come.
    fn lack_past(&mut self, reply: Result<(), (&str, &str)>, quiet: bool) {
        let zh = crate::assets::language(&self.product.prefs).starts_with("zh");
        let past = &mut self.product.continuity.past;
        past.fetch = Fetch::Idle;
        past.fresh = None;
        match reply {
            // The rows stay: the conversation went on in another session, where they are as well.
            Ok(()) if past.revision.is_some() => {
                if past.next.is_some() {
                    past.fetch = Fetch::Nothing;
                }
            }
            Ok(()) => self.no_past(),
            Err((_, "Timeline changed")) => self.request_past(),
            Err((code, message)) => {
                // An older Arco on another computer has no such history.
                let older = matches!(code, "bad_request" | "unauthorized" | "not_found");
                if past.rows.is_empty() && older && self.remote_files() {
                    return;
                }
                let reason = match code {
                    "delivery_unknown" if zh => "连接断开，或者等得太久",
                    "delivery_unknown" => "The connection was lost or it took too long",
                    _ => message,
                };
                self.product.continuity.past.fetch = Fetch::Failed {
                    reason: reason.to_owned(),
                    quiet,
                };
            }
        }
    }

    /// Puts what was read again in the place of the rest, once it has what the reader looks at.
    fn renew_past(&mut self) {
        let place = self.restore.as_ref();
        let place = place.or_else(|| self.bookmarks.get(&self.selected));
        let spot = place.map(|place| place.spot);
        let past = &mut self.product.continuity.past;
        let Some(fresh) = past.fresh.take() else {
            return;
        };
        if fresh.reaches(spot) {
            let route = past.route;
            *past = *fresh;
            past.route = route;
            return;
        }
        let page = fresh.revision.zip(fresh.next);
        past.fresh = Some(fresh);
        self.ask_past(page, true);
    }

    /// The host has nothing before the open session. That is so for most conversations. One that
    /// was just handed on can still be on its way into the host's own records.
    fn no_past(&mut self) {
        if self.handed_on() != Some(true) {
            return;
        }
        let past = &mut self.product.continuity.past;
        let tries = past.tries;
        past.tries += 1;
        past.fetch = if tries < Past::TRIES {
            let at = Instant::now() + Past::PAUSE * (1 << tries);
            Fetch::Again { at }
        } else {
            Fetch::Nothing
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replaced_member_cannot_restore_an_older_binding() {
        let mut routes = Routes::default();
        let binding = |active: &str, revision| Binding {
            root: "a".into(),
            active: active.into(),
            revision,
            members: vec!["a".into(), active.into()],
        };
        routes.apply(binding("b", 1));
        routes.apply(binding("c", 2));
        assert_eq!(routes.root("b"), "b");
        routes.apply(binding("b", 1));
        assert_eq!(routes.active("a"), "c");
        assert_eq!(routes.root("b"), "b");
    }

    #[test]
    fn selected_member_keeps_the_root_title_without_changing_the_active_session() {
        let mut app = crate::render_tests::conversation_fixture();
        let mut root = app.product.thread.clone().unwrap();
        root.id = "codex:original".into();
        root.title = "Original topic".into();
        app.product.continuity.logical.apply(Binding {
            root: root.id.clone(),
            active: app.selected.clone(),
            revision: 1,
            members: vec![root.id.clone(), app.selected.clone()],
        });
        assert_eq!(
            app.title_owner(app.product.thread.as_ref().unwrap()).title,
            "Parity fixture"
        );
        app.upsert(vec![root]);
        let member = app.product.thread.as_ref().unwrap();
        let owner = app.title_owner(member);
        assert_eq!(owner.id, "codex:original");
        assert_eq!(owner.title, "Original topic");
        assert_eq!(app.selected, member.id);
    }

    #[test]
    fn paging_one_segment_keeps_a_single_model_heading_and_source_order() {
        let mut past = Past::default();
        for (text, before) in [("later", Some(5)), ("earlier", None)] {
            let page = serde_json::from_value(json!({
                "root":"first", "revision":1, "first":0, "model":"example", "next":null,
                "page":{"threadId":"codex:first","segment":7,"before":before,
                    "rows":[{"role":"Assistant","text":text}]}
            }))
            .unwrap();
            let answers = parse_answers(&page, || true).unwrap();
            past.extend(page, answers, true);
        }
        let said = |index: usize| match &past.rows[index].said {
            Said::Answer { text, .. } => text.as_str(),
            _ => "",
        };
        assert_eq!((past.len(), said(0), said(1)), (2, "later", "earlier"));
        assert!(past.heading(0).is_none());
        let speaker = past.heading(1).unwrap();
        assert_eq!(speaker.agent, "codex");
        assert_eq!(speaker.model.as_deref(), Some("example"));
    }

    fn page(rows: serde_json::Value) -> TimelinePage {
        serde_json::from_value(json!({
            "root":"first", "revision":1, "first":0, "model":"example", "next":null,
            "page":{"threadId":"codex:first", "segment":7, "before":null, "rows":rows}
        }))
        .unwrap()
    }

    fn code(lines: usize) -> String {
        let code: String = (0..lines).map(|n| format!("let n = {n};\n")).collect();
        ["```rust\n", &code, "```"].concat()
    }

    #[test]
    fn refreshed_past_drops_user_spans_even_for_an_equal_length_edit() {
        let mut app = crate::render_tests::conversation_fixture();
        let id = app.selected.clone();
        for (revision, text, count) in [(1, "a`b`", 1), (2, "中!", 0)] {
            app.request_past();
            let mut reply = page(json!([{"role":"User", "text":text}]));
            reply.revision = revision;
            app.receive_past(&id, app.product.next, Ok(Some(reply)));
            let past = &app.product.continuity.past;
            let (row, _) = past.row(0).unwrap();
            assert_eq!(row.id(), (7, 0));
            let Said::User(text) = &row.said else {
                unreachable!()
            };
            let before = past.bytes();
            let spans = || past.with_user_spans(row, text, |s| s.len());
            assert_eq!(spans(), count);
            let cached = past.bytes();
            assert!(cached > before);
            assert_eq!(spans(), count);
            assert_eq!(past.bytes(), cached);
        }
    }

    #[test]
    fn a_new_route_supersedes_an_old_page_even_while_parsing() {
        let mut app = crate::render_tests::conversation_fixture();
        let id = app.selected.clone();
        let bind = |app: &mut Conversation, revision| {
            app.product.continuity.logical.apply(Binding {
                root: "first".into(),
                active: id.clone(),
                members: vec!["first".into(), id.clone()],
                revision,
            });
            app.past_routed();
        };
        bind(&mut app, 1);
        let old = app.product.next;
        let reply = page(json!([{"role":"Assistant", "text":code(2000)}]));
        app.receive_past(&id, old, Ok(Some(reply)));
        assert!(app.product.continuity.past.incoming.is_some());
        bind(&mut app, 2);
        let current = app.product.next;
        assert_ne!(old, current);
        assert!(app.product.continuity.past.incoming.is_none());
        app.receive_past(&id, old, Ok(None));
        let reply = page(json!([{"role":"User", "text":"current"}]));
        app.receive_past(&id, current, Ok(Some(reply)));
        assert_eq!(app.product.continuity.past.len(), 1);
        assert!(app.past_is_current());
        app.request_past();
        let past = &mut app.product.continuity.past;
        *past = std::mem::take(past).put_away();
        assert!(!app.past_is_current());
    }

    #[test]
    fn a_missing_page_and_a_failed_refresh_wait_for_the_reader() {
        let mut app = crate::render_tests::conversation_fixture();
        let id = app.selected.clone();
        app.request_past();
        let mut first = page(json!([{"role":"User", "text":"kept"}]));
        first.next = Some(6);
        app.receive_past(&id, app.product.next, Ok(Some(first)));
        app.more_past();
        app.receive_past(&id, app.product.next, Ok(None));
        assert!(!app.product.continuity.past.can_load());
        app.request_past();
        app.receive_past(&id, app.product.next, Err(("internal", "offline")));
        let past = &app.product.continuity.past;
        assert!(!past.can_load());
        assert!(matches!(past.above(Some(true)), Some(Above::Failed(_))));
        app.more_past();
        let past = &app.product.continuity.past;
        assert!(matches!(past.fetch, Fetch::Asked { quiet: true, .. }));
        assert_eq!(past.len(), 1);
    }

    #[test]
    fn each_block_of_an_answer_has_a_line_that_keeps_its_name_when_older_pages_come() {
        let mut past = Past::default();
        let add = |past: &mut Past, rows| {
            let page = page(rows);
            let answers = parse_answers(&page, || true).unwrap();
            past.extend(page, answers, false);
        };
        add(
            &mut past,
            json!([{"role":"User", "text":"one\n\ntwo"}, {"role":"Assistant", "text":"a\n\nb\n\nc"},
                {"role":"Assistant", "text":""}]),
        );
        // From the last line up: the empty answer, c, b, a and the question.
        let names = |past: &Past| -> Vec<_> { (0..5).map(|line| past.spot(line)).collect() };
        let named = names(&past);
        let expected = [(0, 0), (1, 2), (1, 1), (1, 0), (2, 0)];
        let expected = expected.map(|(number, part)| Some(Spot::Past(7, number, part)));
        assert_eq!(named, expected);
        assert_eq!((past.len(), past.lines(), past.spot(5)), (3, 5, None));
        let headed: Vec<_> = (0..5).map(|line| past.heading(line).is_some()).collect();
        assert_eq!(headed, [false, false, false, false, true]);
        for (line, spot) in named.iter().flatten().enumerate() {
            let Spot::Past(segment, number, part) = *spot else {
                unreachable!()
            };
            assert_eq!(past.find((segment, number), part), Some((line, *spot)));
        }
        // An answer that was read again and is shorter leads to its last part.
        let clamped = Some((1, Spot::Past(7, 1, 2)));
        assert_eq!(past.find((7, 1), 40), clamped);
        assert_eq!(past.find((7, 3), 0), None);
        add(&mut past, json!([{"role":"Assistant", "text":"x\n\ny"}]));
        assert_eq!((names(&past), past.lines()), (named, 7));
        assert_eq!(past.spot(6), Some(Spot::Past(7, 3, 0)));
    }

    #[test]
    fn a_long_answer_is_parsed_by_a_worker_and_counts_with_its_blocks() {
        let mut app = crate::render_tests::conversation_fixture();
        let text = code(2000);
        let id = app.selected.clone();
        app.request_past();
        let Fetch::Asked { ticket, .. } = app.product.continuity.past.fetch else {
            unreachable!()
        };
        let reply = page(json!([{"role":"Assistant", "text":text}]));
        app.receive_past(&id, ticket, Ok(Some(reply)));
        let past = &app.product.continuity.past;
        assert!(
            past.len() == 0 && past.incoming.is_some(),
            "not in the window's thread"
        );
        assert!(matches!(past.fetch, Fetch::Asked { .. }) && !past.can_load());
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.product.continuity.past.incoming.is_some() {
            assert!(Instant::now() < deadline);
            app.poll_past_page(&cpui::Waker::new(|| {}));
            std::thread::sleep(Duration::from_millis(1));
        }
        let past = &app.product.continuity.past;
        // The top and the end of the card have lines too.
        assert_eq!((past.len(), past.lines()), (1, 2002));
        assert!(past.whole());
        let Said::Answer { blocks, .. } = &past.rows[0].said else {
            unreachable!()
        };
        let parsed = blocks_bytes(blocks);
        assert!(parsed > 2 * text.len(), "{parsed}");
        assert!(past.bytes() >= text.len() + parsed);
    }

    #[test]
    fn a_page_that_nobody_waits_for_is_dropped_when_the_conversation_is_put_away() {
        let page =
            page(json!([{"role":"Assistant", "text":"a"}, {"role":"Assistant", "text":"b"}]));
        assert!(parse_answers(&page, || false).is_none());
        let (_, answers) = oneshot::channel();
        let past = Past {
            fetch: Fetch::Asked {
                ticket: 1,
                quiet: false,
                since: Instant::now(),
            },
            incoming: Some(Incoming {
                page: Arc::new(page),
                quiet: false,
                answers: Some(answers),
            }),
            ..Default::default()
        };
        let past = past.put_away();
        assert!(past.incoming.is_none() && past.fetch == Fetch::Idle);
    }

    #[test]
    fn what_is_selected_of_an_answer_is_copied_from_its_blocks() {
        let blocks =
            crate::document::markdown("first words\n\n```text\none\ntwo\n```\n\nlast words");
        let point = |part, byte| cpui::SelectionPoint {
            order: [0, part, 0],
            byte,
        };
        let copy = |start, end| {
            let range = cpui::SelectionRange { start, end };
            crate::Timeline::selected_blocks(&blocks, range)
        };
        let last = blocks.len() as u64 - 1;
        assert_eq!(copy(point(0, 6), point(last, 4)), "words\none\ntwo\nlast");
        assert_eq!(copy(point(2, 1), point(2, 3)), "ne");
    }

    #[test]
    fn an_excerpt_says_so_in_the_language_of_the_reader() {
        for (zh, expected) in [
            (true, "这一段只有摘录，原始记录读不到了".to_owned()),
            (false, format!("History note · {RETAINED}")),
        ] {
            let page = page(json!([
                {"role":"User","text":"asked"},{"role":"History note","text":RETAINED}
            ]));
            let answers = parse_answers(&page, || true).unwrap();
            let mut past = Past::default();
            past.extend(page, answers, zh);
            assert!(matches!(&past.rows[0].said, Said::Note(text) if *text == expected));
            assert!(matches!(&past.rows[1].said, Said::User(text) if text == "asked"));
        }
    }

    #[test]
    fn a_model_heading_shows_names_and_no_ids() {
        let agent: AgentInfo = serde_json::from_value(json!({
            "id":"codex-26ca00000000beef", "name":"Codex Work", "kind":"codex", "installed":true,
            "auth":{"state":"ok", "methods":[]}, "capabilities":{"imageInput":true,
                "midTurnInput":false, "resume":true, "listSessions":true}
        }))
        .unwrap();
        let named = |agents: &[AgentInfo], model: Option<&str>| {
            let agent = "codex-26ca00000000beef".into();
            let model = model.map(str::to_owned);
            Speaker { agent, model }.name(agents, &[])
        };
        let model = Some("gpt-6.3-astra");
        let agents = std::slice::from_ref(&agent);
        assert_eq!(named(agents, model), "Codex Work · GPT-6.3 Astra");
        assert_eq!(named(agents, None), "Codex Work");
        assert_eq!(
            named(&[], model),
            "Codex · GPT-6.3 Astra",
            "a removed account"
        );
    }
}
