//! Several conversations side by side in one window.
//!
//! The view holds the state of one conversation. In a split window that is the one with the focus.
//! The state of the others waits in [`Split::parked`], and [`Conversation::with_pane`] puts it in
//! the view to draw such a conversation, to give it its replies and events, and for its timers.
//! Drafts and all else that is kept by the ID of a conversation are shared, and so is the window.
use crate::{Conversation, application, backend::Update};
#[cfg(all(test, windows))]
use arco_proto::ThreadEvent;
use arco_proto::{ThreadSummary, rpc::ServerEvent};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

mod grid;
mod memory;
#[cfg(all(test, windows))]
mod tests;
mod view;
#[cfg(windows)]
pub(crate) use grid::GAP;
pub(crate) use grid::Grid;
pub(crate) use memory::Layout;
#[cfg(windows)]
pub(crate) use view::unseen;

/// A pane counts its requests and the conversations it opens from its own ID above this many bits.
/// What comes back for one names the pane by that.
const COUNTED: u32 = 40;

/// Switching panes reorders the parked ones. Keep the visit order on the stack.
fn pane_ids(panes: impl Iterator<Item = u64>) -> ([u64; grid::MOST], usize) {
    let mut ids = [0; grid::MOST];
    let mut len = 0;
    for pane in panes {
        ids[len] = pane;
        len += 1;
    }
    (ids, len)
}

/// The pane that a request ID or a generation belongs to.
pub(crate) fn pane_of(count: u64) -> u64 {
    count >> COUNTED
}

macro_rules! pane {
    ($($(#[$on:meta])* $field:ident: $type:ty,)+) => {
        /// The state of one conversation, while another one is in the view.
        #[derive(Default)]
        pub(crate) struct Pane {
            pub(crate) product: application::Pane,
            $($(#[$on])* pub(crate) $field: $type,)+
        }

        impl Conversation {
            fn exchange(&mut self, pane: &mut Pane) {
                self.product.exchange(&mut pane.product);
                $($(#[$on])* std::mem::swap(&mut self.$field, &mut pane.$field);)+
            }
        }
    };
}

pane! {
    selected: String,
    generation: u64,
    view: u64,
    opening: bool,
    open_error: Option<String>,
    snapshot_ready: bool,
    behind: bool,
    seq: u64,
    snapshot_seq: u64,
    pending: crate::history_load::PendingEvents,
    timeline: crate::timeline::Timeline,
    // Its earlier pages.
    history: crate::history_load::History,
    history_before: Option<u64>,
    has_more: bool,
    loading: bool,
    upward: crate::history_load::Upward,
    // Where the reader is.
    restoring_thread: bool,
    restore: Option<crate::reading::Place>,
    find_reveal: Option<u64>,
    search_jump: Option<(String, String)>,
    follow_sent: Option<u64>,
    seen_latest: (u64, u64),
    arrivals: crate::fade::Arrivals,
    // What stands beside it.
    panel_picker: bool,
    workspace: crate::workspace::Workspace,
    child: crate::child::State,
    // What the user writes next.
    draft_warmup: Option<crate::chat::DraftWarmup>,
    #[cfg(windows)]
    voice: crate::voice::Voice,
}

impl Pane {
    fn new(id: u64) -> Box<Self> {
        let mut pane = Box::<Self>::default();
        let first = id << COUNTED;
        pane.generation = first;
        pane.view = first;
        pane.child.epoch = first;
        pane.workspace.revision = first;
        pane.workspace.detail_revision = first;
        pane.product.completions.epoch = first;
        pane.product.history_edit.count_from(first);
        #[cfg(windows)]
        pane.voice.count_from(first);
        pane
    }

    /// Whether something stands beside this conversation.
    fn panel(&self, preview: Option<u64>) -> bool {
        self.panel_picker
            || self.workspace.open
            || (self.child.visible() && preview != Some(self.view))
            || self.product.side_chat.open()
    }
}

/// What the user chose in a pane that is being drawn. It happens at the end of the frame, because
/// until then the view holds the state of that pane.
enum Choice {
    Open(String),
    Start,
    Close,
}

/// The conversations of a split window. A window with one conversation has no grid and nobody waits.
#[derive(Default)]
pub(crate) struct Split {
    pub(crate) grid: Grid,
    /// The pane whose state is in the view.
    current: u64,
    /// The pane that the keyboard, the sidebar and the menus act on.
    focused: u64,
    /// The panes that had the focus before, the last one at the end.
    earlier: Vec<u64>,
    /// The pane that has something beside it. The window has room for one side panel.
    holder: Option<u64>,
    /// A task dialog borrows its pane's child timeline, never the window's side panel.
    /// Keep the displaced drawer subscribed until it can resume in that same view.
    pub(crate) covered_drawer: Option<Box<crate::child::State>>,
    pub(crate) preview_places: std::collections::VecDeque<(String, crate::reading::Place)>,
    parked: Vec<(u64, Box<Pane>)>,
    /// The ID last given to a pane.
    given: u64,
    /// Whose turn it is to show a page that was loaded.
    turn: usize,
    /// Where the panes were drawn last.
    places: Vec<(u64, cpui::Rect)>,
    /// Whether there are several cards, so that the one with the focus needs a mark.
    marks: bool,
    /// The height of the pane that is being drawn, and whether another one stands above it.
    pub(crate) room: Option<f32>,
    pub(crate) below: bool,
    /// The width of the side panel, once the user has chosen one, and where it was last.
    beside: Option<f32>,
    panel: Option<cpui::Rect>,
    /// Whether the conversations are being drawn. The view then keeps the pane that it has.
    pub(crate) drawing: bool,
    /// What the user chose in this frame, and in which pane.
    chosen: Option<(u64, Choice)>,
    /// What was last kept for the next start, and what is still to open from the last one.
    kept: Option<Layout>,
    returning: Option<Layout>,
}

impl Split {
    pub(crate) fn many(&self) -> bool {
        !self.parked.is_empty()
    }

    fn focus(&mut self, pane: u64) {
        if self.focused != pane {
            self.earlier.retain(|id| *id != pane && *id != self.focused);
            self.earlier.push(self.focused);
            self.focused = pane;
        }
    }

    /// Whether there are as many conversations as can be shown at once.
    pub(crate) fn full(&self) -> bool {
        self.grid.full()
    }

    /// The panes that wait, for what concerns every open conversation.
    pub(crate) fn others(&self) -> impl Iterator<Item = &Pane> {
        self.parked.iter().map(|(_, pane)| &**pane)
    }

    pub(crate) fn others_mut(&mut self) -> impl Iterator<Item = &mut Pane> {
        self.parked.iter_mut().map(|(_, pane)| &mut **pane)
    }

    /// Whether the message box of a pane that waits is about to take the keyboard.
    fn asks_for_keys(&self) -> bool {
        self.others().any(|pane| pane.product.request_focus)
    }

    /// Whether another pane has this conversation open.
    pub(crate) fn elsewhere(&self, thread: &str) -> bool {
        self.others().any(|pane| pane.selected == thread)
    }

    /// The threads that the panes which wait take events of.
    pub(crate) fn threads(&self) -> impl Iterator<Item = &String> {
        self.others()
            .flat_map(|pane| [&pane.selected, &pane.child.id])
            .chain(self.covered_drawer.iter().map(|drawer| &drawer.id))
    }

    fn ids(&self) -> impl ExactSizeIterator<Item = u64> + use<> {
        let waiting = self.parked.iter().map(|(id, _)| *id);
        let (ids, len) = pane_ids(std::iter::once(self.current).chain(waiting));
        ids.into_iter().take(len)
    }

    #[cfg(test)]
    pub(crate) fn focused_place(&self) -> Option<cpui::Rect> {
        let mut places = self.places.iter();
        let focused = places.find(|(pane, _)| *pane == self.focused);
        focused.map(|(_, place)| *place).filter(|_| self.many())
    }

    /// Whether the pane is on the screen. A window that has become too small shows fewer.
    fn shown(&self, pane: u64) -> bool {
        !self.many() || !self.grid.hidden(pane)
    }
}

impl Conversation {
    /// Puts the state of `pane` in the view, and keeps the state that was there.
    pub(crate) fn switch(&mut self, pane: u64) {
        let parked = &mut self.split.parked;
        let Some(at) = parked.iter().position(|(id, _)| *id == pane) else {
            return;
        };
        let (_, mut state) = parked.swap_remove(at);
        self.exchange(&mut state);
        let before = std::mem::replace(&mut self.split.current, pane);
        self.split.parked.push((before, state));
        let counted = self.product.next & ((1 << COUNTED) - 1);
        self.product.next = counted | pane << COUNTED;
    }

    /// Runs `work` with the state of `pane` in the view. For a pane that is closed by now it runs
    /// with what is there: an answer can matter to more than the conversation that asked.
    pub(crate) fn with_pane<R>(&mut self, pane: u64, work: impl FnOnce(&mut Self) -> R) -> R {
        let before = self.split.current;
        self.switch(pane);
        let result = work(self);
        self.switch(before);
        result
    }

    /// Runs `work` for every open conversation, first for the one in the view.
    pub(crate) fn each_pane(&mut self, mut work: impl FnMut(&mut Self)) {
        if !self.split.many() {
            return work(self);
        }
        for pane in self.split.ids() {
            self.with_pane(pane, &mut work);
        }
    }

    /// Runs `work` for the open conversations that are not in the view.
    pub(crate) fn each_other_pane(&mut self, mut work: impl FnMut(&mut Self)) {
        for pane in self.split.ids().skip(1) {
            self.with_pane(pane, &mut work);
        }
    }

    /// Whether the open conversation is this one, whichever of its agents has it now.
    fn shows(&self, open: &str, thread: &str) -> bool {
        let routes = &self.product.continuity.logical;
        !open.is_empty() && routes.root(open) == routes.root(thread)
    }

    /// The pane other than the one in the view that has a conversation open.
    fn pane_showing(&self, thread: &str) -> Option<u64> {
        let mut parked = self.split.parked.iter();
        parked
            .find(|(_, pane)| self.shows(&pane.selected, thread))
            .map(|(id, _)| *id)
    }

    /// Whether a pane has this very session open.
    pub(crate) fn has_open(&self, session: &str) -> bool {
        self.selected == session || self.split.elsewhere(session)
    }

    /// The open sessions, with what is known of each.
    pub(crate) fn open_sessions(&self) -> impl Iterator<Item = (&str, Option<&ThreadSummary>)> {
        let own = (self.selected.as_str(), self.product.thread.as_ref());
        let others = self.split.others();
        let others = others.map(|pane| (pane.selected.as_str(), pane.product.thread.as_ref()));
        let open = std::iter::once(own).chain(others);
        open.filter(|(session, _)| !session.is_empty())
    }

    /// Whether the conversation is open in any pane.
    pub(crate) fn is_open(&self, thread: &str) -> bool {
        self.shows(&self.selected, thread) || self.pane_showing(thread).is_some()
    }

    /// Whether the reader sees this conversation now.
    pub(crate) fn on_screen(&self, thread: &str) -> bool {
        let split = &self.split;
        self.selected == thread && split.shown(split.current)
            || (split.parked.iter()).any(|(id, pane)| pane.selected == thread && split.shown(*id))
    }

    /// Goes to the pane that has a conversation open already. A conversation has one place.
    pub(crate) fn go_to_open(&mut self, thread: &str) -> bool {
        let Some(pane) = self.pane_showing(thread) else {
            return false;
        };
        self.focus_pane(pane);
        self.product.settings_page = None;
        self.product.workflows.page = None;
        true
    }

    /// Goes to the pane with the page of a new conversation, whose draft exists once.
    pub(crate) fn go_to_blank(&mut self, draft: &str) {
        let blank = self.split.parked.iter().find(|(_, pane)| {
            let product = &pane.product;
            pane.selected.is_empty() && product.new_thread_open && product.new_draft_key == draft
        });
        if let Some(pane) = blank.map(|(id, _)| *id) {
            self.switch(pane);
            self.split.focus(pane);
        }
    }

    pub(crate) fn focus_pane(&mut self, pane: u64) {
        // The end of the frame brings it into the view.
        if !self.split.drawing {
            self.switch(pane);
        }
        self.split.focus(pane);
    }

    /// The conversation with the focus is in the view between two frames.
    pub(crate) fn settle_focus(&mut self) {
        self.switch(self.split.focused);
    }

    /// Opens a conversation beside those on the screen.
    pub(crate) fn open_beside(&mut self, thread: String) {
        if self.split.drawing {
            return self.choose(Choice::Open(thread));
        }
        self.settle_focus();
        let empty = self.selected.is_empty() && !self.product.new_thread_open;
        if empty || self.is_open(&thread) || self.add_pane() {
            self.open(thread);
        }
    }

    /// Opens a conversation that the user clicked on, or shows it beside the others with Ctrl held.
    pub(crate) fn open_from(&mut self, ui: &cpui::Ui<'_>, thread: String) {
        if ui.input().command {
            self.open_beside(thread);
        } else {
            self.open(thread);
        }
    }

    fn choose(&mut self, choice: Choice) {
        self.split.chosen = Some((self.split.current, choice));
    }

    /// Ends a frame of the window: what the user chose in it happens, and the focus moves.
    pub(crate) fn end_split_frame(&mut self, ui: &mut cpui::Ui<'_>) {
        if let Some((pane, choice)) = self.split.chosen.take() {
            if !matches!(choice, Choice::Close) {
                self.focus_pane(pane);
            }
            match choice {
                Choice::Open(thread) => self.open_beside(thread),
                Choice::Start => self.start_beside(),
                Choice::Close => self.close_pane(pane),
            }
            ui.request_repaint();
        }
        self.settle_focus();
    }

    /// Starts a conversation beside those on the screen.
    pub(crate) fn start_beside(&mut self) {
        if self.split.drawing {
            return self.choose(Choice::Start);
        }
        self.settle_focus();
        let cwd = self.product.thread.as_ref().and_then(|t| t.cwd.clone());
        let cwd = cwd.or_else(|| Some(self.product.cwd.clone()));
        // The page of a new child has a draft of its own and stays.
        let blank =
            |open: bool, thread: &str, draft: &str| open && thread.is_empty() && draft.is_empty();
        let waits = |pane: &Pane| {
            let product = &pane.product;
            blank(
                product.new_thread_open,
                &pane.selected,
                &product.new_draft_key,
            )
        };
        let product = &self.product;
        let there = blank(
            product.new_thread_open,
            &self.selected,
            &product.new_draft_key,
        );
        if there || self.split.others().any(waits) || self.add_pane() {
            self.new_thread(cwd.filter(|cwd| !cwd.is_empty()));
        }
    }

    /// Makes room beside the pane with the focus, and goes there.
    fn add_pane(&mut self) -> bool {
        let split = &mut self.split;
        if split.grid.is_empty() {
            split.grid.begin(split.current);
        }
        let pane = split.given + 1;
        if let Err(full) = split.grid.add(split.focused, pane) {
            if !split.many() {
                split.grid.clear();
            }
            let reason = if full { "split.full" } else { "split.narrow" };
            self.report(crate::assets::t(reason).to_owned());
            return false;
        }
        split.given = pane;
        let mut state = Pane::new(pane);
        state.product.agent.clone_from(&self.product.agent);
        state.product.cwd.clone_from(&self.product.cwd);
        split.parked.push((pane, state));
        self.focus_pane(pane);
        self.product.sidebar.dirty = true;
        true
    }

    /// Takes a conversation off the screen. What runs in it goes on.
    pub(crate) fn close_pane(&mut self, pane: u64) {
        if !self.split.many() || !self.split.ids().any(|id| id == pane) {
            return;
        }
        self.with_pane(pane, Self::leave_pane);
        self.split.places.retain(|(id, _)| *id != pane);
        let next = self.split.grid.remove(pane);
        self.split.earlier.retain(|id| *id != pane);
        if self.split.focused == pane {
            // Back to where the user was before, or else to the one next to it.
            self.split.focused = self.split.earlier.pop().unwrap_or(next);
        }
        if self.split.current == pane {
            self.settle_focus();
        }
        #[cfg(windows)]
        if let Some((_, closed)) = self.split.parked.iter_mut().find(|(id, _)| *id == pane) {
            self.voice.take_over(&mut closed.voice);
        }
        self.split.parked.retain(|(id, _)| *id != pane);
        self.split.holder.take_if(|holder| *holder == pane);
        if !self.split.many() {
            self.split.grid.clear();
        }
        self.sync_subscriptions();
        self.product.sidebar.dirty = true;
    }

    /// Closes the pane that has this conversation open.
    pub(crate) fn close_split_of(&mut self, thread: &str) {
        let pane = if self.shows(&self.selected, thread) {
            Some(self.split.current)
        } else {
            self.pane_showing(thread)
        };
        if let Some(pane) = pane {
            self.close_pane(pane);
        }
    }

    fn leave_pane(&mut self) {
        if self.previewing_task() {
            self.split.covered_drawer = None;
        }
        self.retain_current_session();
        self.cancel_main_history();
        self.close_find();
        self.close_beside();
        #[cfg(windows)]
        self.cancel_voice();
        self.product.leave_child_draft();
    }

    /// Closes what stands beside this conversation.
    fn close_beside(&mut self) {
        self.panel_picker = false;
        self.workspace.open = false;
        self.park_side_chat();
        self.reset_child();
    }

    /// Closes what stands beside the other conversations. The window has room for one side panel.
    pub(crate) fn close_beside_others(&mut self) {
        let preview = self.task_preview_owner();
        if self.split.others().any(|pane| pane.panel(preview)) {
            self.each_other_pane(|view| {
                if view.beside_open() {
                    view.close_beside();
                    view.sync_subscriptions();
                }
            });
        }
    }

    pub(crate) fn child_panel_open(&self) -> bool {
        self.child.visible() && !self.previewing_task()
    }

    fn beside_open(&self) -> bool {
        self.panel_picker
            || self.workspace.open
            || self.child_panel_open()
            || self.product.side_questions.shown()
    }

    /// Finds the conversation whose side panel shows. The last one to open a panel keeps it, and
    /// the panel stays when the focus goes to another conversation.
    pub(crate) fn settle_panel(&mut self) {
        if !self.split.many() {
            self.split.holder = None;
            return;
        }
        let split = &self.split;
        let preview = self.task_preview_owner();
        let waiting = split.parked.iter().filter(|(_, pane)| pane.panel(preview));
        let own = self.beside_open().then_some(split.current);
        let mut open = own.into_iter().chain(waiting.map(|(id, _)| *id));
        let first = open.next();
        self.split.holder = if first == split.holder {
            open.next().or(first)
        } else {
            first
        };
        if let Some(holder) = self.split.holder {
            self.with_pane(holder, Self::close_beside_others);
        }
    }

    /// Runs `work` for the conversation with the side panel, or for the one with the focus.
    pub(crate) fn with_panel<R>(&mut self, work: impl FnOnce(&mut Self) -> R) -> R {
        let holder = self.split.holder;
        #[cfg(windows)]
        let holder = holder.or_else(|| self.browser_holder());
        self.with_pane(holder.unwrap_or(self.split.current), work)
    }

    /// Hands an update to the conversation it is for.
    pub(crate) fn deliver(&mut self, update: Update) {
        if !self.split.many() {
            return self.update_model(update);
        }
        let asked = match update {
            Update::Opened(count, _)
            | Update::Earlier(count, _)
            | Update::ThreadFailed(count, ..)
            | Update::Reply(count, _)
            | Update::History(count, _)
            | Update::Rejected(count, ..)
            | Update::SideChatRejected(count, ..)
            | Update::SideChatOpenDeferred(count) => count,
            #[cfg(windows)]
            Update::Asset(count, _) => count,
            Update::Event(event) => {
                if let ServerEvent::Thread { thread_id, .. } = event.as_ref() {
                    let (panes, len) = self.panes_with(thread_id);
                    return self.deliver_event(event, &panes[..len]);
                }
                return self.update_model(Update::Event(event));
            }
            Update::Deltas(ref run) => {
                let (panes, len) = self.panes_with(&run.thread);
                return self.deliver_text(update, &panes[..len]);
            }
            _ => return self.update_model(update),
        };
        self.with_pane(pane_of(asked), |view| view.update_model(update));
    }

    pub(crate) fn pane_takes_thread(&self, thread: &str) -> bool {
        self.selected == thread || self.child.id == thread
    }

    /// The panes that have a thread open, as the conversation itself or as a child beside it.
    fn panes_with(&self, thread: &str) -> ([u64; grid::MOST], usize) {
        let split = &self.split;
        let own = self.pane_takes_thread(thread);
        let waiting = split.parked.iter();
        let waiting =
            waiting.filter(|(_, pane)| pane.selected == thread || pane.child.id == thread);
        let own = own.then_some(split.current).into_iter();
        pane_ids(own.chain(waiting.map(|(id, _)| *id)))
    }

    fn deliver_event(&mut self, event: Arc<ServerEvent>, panes: &[u64]) {
        let Some((last, first)) = panes.split_last() else {
            return self.update_model(Update::Event(event));
        };
        for pane in first {
            let event = event.clone();
            self.with_pane(*pane, |view| view.update_model(Update::Event(event)));
        }
        self.with_pane(*last, |view| view.update_model(Update::Event(event)));
    }

    fn deliver_text(&mut self, update: Update, panes: &[u64]) {
        let Update::Deltas(run) = update else { return };
        let Some((last, first)) = panes.split_last() else {
            return self.update_model(Update::Deltas(run));
        };
        for pane in first {
            let run = run.clone();
            self.with_pane(*pane, |view| view.update_model(Update::Deltas(run)));
        }
        self.with_pane(*last, |view| view.update_model(Update::Deltas(run)));
    }

    /// Settles a request that has no answer, for the conversation that made it.
    pub(crate) fn settle_request(&mut self, id: u64, code: &str, message: &str) {
        self.with_pane(pane_of(id), |view| {
            view.reject_reply(id, code.to_owned(), message.to_owned());
        });
    }

    /// Shows the pages that were loaded, of every open conversation. Several that arrive at once
    /// take turns, so that they do not hold up a frame together.
    pub(crate) fn poll_pages(&mut self, waker: cpui::Waker) -> Option<Duration> {
        if !self.split.many() {
            return self.poll_history(waker);
        }
        let started = Instant::now();
        // Grid order stays stable across focus changes and temporary switches.
        let (mut panes, len) = pane_ids(self.split.grid.panes());
        self.split.turn = (self.split.turn + 1) % len;
        panes[..len].rotate_left(self.split.turn);
        let mut next = None;
        for &pane in &panes[..len] {
            let due = if started.elapsed() < Duration::from_millis(4) {
                self.with_pane(pane, |view| view.poll_history(waker.clone()))
            } else {
                Some(Duration::from_millis(8))
            };
            next = next.into_iter().chain(due).min();
        }
        next
    }

    /// Closes the panes whose conversation is gone, except the last one.
    pub(crate) fn close_removed(&mut self, removed: &std::collections::HashSet<String>) {
        self.split
            .preview_places
            .retain(|(id, _)| !removed.contains(id));
        if self
            .split
            .covered_drawer
            .take_if(|drawer| {
                removed.contains(&drawer.id)
                    || drawer.list.as_ref().is_some_and(|id| removed.contains(id))
            })
            .is_some()
        {
            self.sync_subscriptions();
        }
        self.remove_from_returning(removed);
        while let Some(pane) = (self.split.parked.iter())
            .find(|(_, pane)| removed.contains(&pane.selected))
            .map(|(id, _)| *id)
        {
            self.close_pane(pane);
        }
        if self.split.many() && removed.contains(&self.selected) {
            self.close_pane(self.split.current);
        }
        for id in removed {
            self.recent.remove(id);
        }
        self.each_other_pane(|view| {
            let list = view.child.list.as_ref();
            if removed.contains(&view.child.id) || list.is_some_and(|id| removed.contains(id)) {
                view.close_child();
            }
        });
    }
}
