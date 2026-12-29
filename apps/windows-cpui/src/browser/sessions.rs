//! Only the selected conversation is drawn. Controllers stay on the window's UI thread.
use super::{Browser, Conversation, Tab, Ui, background::Hidden};
use std::{
    collections::HashSet,
    mem,
    rc::Rc,
    time::{Duration, Instant},
};

const MAX_LIVE: usize = 8;

/// User windows survive the conversation or connection without retaining a page grant.
#[derive(Default)]
pub(crate) struct DetachedWindows(Vec<super::external::External>);

impl DetachedWindows {
    fn open(&self) -> bool {
        self.0.iter().any(|window| !window.finished())
    }

    fn keep(&mut self, tab: &mut Tab) {
        if let Some(window) = tab.external.take().filter(|window| !window.finished()) {
            self.0.retain(|window| !window.finished());
            self.0.push(window);
        }
    }

    pub(crate) fn append(&mut self, others: &mut Self) {
        self.0.append(&mut others.0);
        self.0.retain(|window| !window.finished());
    }

    pub(crate) fn take_over(&mut self, view: &mut Conversation) {
        self.append(&mut view.detached_windows);
        if let Some(b) = &mut view.browser {
            b.put_away();
            for i in 0..b.live.len() {
                self.keep(b.live_tab(i));
            }
        }
    }
}

// Native IDs never start with a colon. An unsent draft can be reopened from its project.
fn draft_home(draft: &str, cwd: &str) -> String {
    if !draft.is_empty() {
        draft.to_owned()
    } else if cwd.starts_with('/') {
        format!(":project:{cwd}")
    } else {
        format!(":project:{}", crate::sidebar::path_key(cwd))
    }
}

pub(super) struct Start {
    generation: u64,
    home: Rc<str>,
    key: Rc<str>,
}

pub(super) struct Saved {
    tabs: Vec<Tab>,
    active: usize,
}

pub(super) struct Live {
    owner: Rc<str>,
    index: usize,
    used: Instant,
}

impl Browser {
    // Completed workers wake the UI. Only a completion needs a walk of the live controllers.
    fn collect_finished_windows(&mut self) -> bool {
        let revision = super::external::External::completion_revision();
        if self.external_revision == revision {
            return false;
        }
        self.external_revision = revision;
        let mut changed = false;
        for i in 0..self.live.len() {
            let tab = self.live_tab(i);
            if let Some(window) = tab.external.take_if(|window| window.finished()) {
                tab.confirm_close = None;
                tab.stop_pairing();
                if let Some(error) = window.error() {
                    tab.error = Some(error);
                }
                changed = true;
            }
        }
        changed
    }

    fn has_external_window(&self) -> bool {
        self.tabs
            .iter()
            .chain(self.parked.values().flat_map(|saved| &saved.tabs))
            .any(|tab| {
                tab.external
                    .as_ref()
                    .is_some_and(|window| !window.finished())
            })
    }

    pub(super) fn draft_session(&self, draft: &str, generation: u64, cwd: &str) -> Rc<str> {
        if self.generation == generation
            && self.draft_cwd == cwd
            && let Some(key) = &self.owner
            && (key.as_ref() == draft
                || draft.is_empty() && key.starts_with(":project:")
                || key.starts_with(":start:"))
        {
            return key.clone();
        }
        let home = draft_home(draft, cwd);
        match self.starts.get(draft) {
            Some(start) if start.generation == generation && start.home.as_ref() == home => {
                start.key.clone()
            }
            _ => home.into(),
        }
    }

    pub(crate) fn start_draft(&mut self, draft: &str, generation: u64, cwd: &str, receipt: &str) {
        let home = self.draft_session(draft, generation, cwd);
        let key: Rc<str> = format!(":start:{receipt}").into();
        self.rebind(&home, &key, self.generation == generation);
        self.starts.insert(
            draft.into(),
            Start {
                generation,
                home,
                key,
            },
        );
    }

    pub(super) fn has_tabs(&self, owner: &str) -> bool {
        if self.owner.as_deref() == Some(owner) {
            !self.tabs.is_empty()
        } else {
            self.parked.contains_key(owner)
        }
    }

    pub(super) fn select_session(&mut self, owner: &str, generation: u64) {
        if self.owner.as_deref() == Some(owner) && self.generation == generation {
            return;
        }
        self.generation = generation;
        if let Some(before) = self.owner.as_ref() {
            let same = before.as_ref() == owner;
            self.put_away();
            if same {
                return;
            }
            self.park_current();
        }
        if let Some((key, saved)) = self.parked.remove_entry(owner) {
            self.owner = Some(key);
            self.tabs = saved.tabs;
            self.active = saved.active;
        } else {
            self.owner = Some(owner.into());
        }
    }

    fn park_current(&mut self) {
        let key = self.owner.take().unwrap();
        let saved = Saved {
            tabs: mem::take(&mut self.tabs),
            active: mem::take(&mut self.active),
        };
        // Merely passing through a conversation must not retain an empty tab for it.
        if !saved.tabs.is_empty()
            && (!matches!(saved.tabs.as_slice(), [tab] if tab.blank())
                || self.live.iter().any(|slot| slot.owner == key))
        {
            self.parked.insert(key, saved);
        }
    }

    /// Either side may already have pages when the host reports their common identity.
    fn rebind(&mut self, from: &str, to: &str, same_draft: bool) {
        let moving = self.owner.as_deref() == Some(from);
        if from == to || (!moving && !self.parked.contains_key(from)) {
            return;
        }
        let key: Rc<str> = to.into();
        let visible = moving || self.owner.as_deref() == Some(to);
        // Appending parked tabs never changes the destination's visible page or target index.
        if moving && (!same_draft || self.parked.contains_key(to)) {
            self.put_away();
        }
        let mut offset = 0;
        if moving && !self.parked.contains_key(to) {
            self.owner = Some(key.clone());
        } else {
            if visible {
                self.park_current();
            }
            if let Some(mut incoming) = self.parked.remove(from) {
                if let Some(existing) = self.parked.get_mut(to) {
                    offset = existing.tabs.len();
                    if moving {
                        existing.active = offset + incoming.active;
                    }
                    existing.tabs.append(&mut incoming.tabs);
                } else {
                    self.parked.insert(key.clone(), incoming);
                }
            }
            if visible {
                self.select_session(to, self.generation);
            }
        }
        for slot in &mut self.live {
            if slot.owner.as_ref() == from {
                slot.owner = key.clone();
                slot.index += offset;
            }
        }
    }

    pub(crate) fn put_away(&mut self) {
        self.viewport = None;
        self.source = None;
        if let Some(index) = self.target.take() {
            self.tabs[index].stop_pairing();
            if index != self.active {
                self.background(index);
            }
        }
        if !self.tabs.is_empty() {
            self.background(self.active);
        }
    }

    pub(super) fn background(&mut self, index: usize) {
        let tab = &mut self.tabs[index];
        tab.hide(true);
        let next = match tab.hidden {
            Some(Hidden::Waiting(at)) => Some(at),
            Some(Hidden::Reduced) => tab.release_at.map(|(at, _)| at),
            _ => None,
        };
        if let Some(at) = next {
            self.idle_at = Some(self.idle_at.map_or(at, |t| t.min(at)));
        }
    }

    pub(super) fn forget_index(&mut self, closed: usize) {
        let shift = |index: &mut usize| {
            let keep = *index != closed;
            if *index > closed {
                *index -= 1;
            }
            keep
        };
        self.target.take_if(|index| !shift(index));
        self.live
            .retain_mut(|slot| self.owner.as_ref() != Some(&slot.owner) || shift(&mut slot.index));
    }

    pub(super) fn used(&mut self) {
        let owner = self.owner.as_ref().expect("a visible tab has a session");
        let now = Instant::now();
        if let Some(live) = self
            .live
            .iter_mut()
            .find(|s| s.index == self.active && s.owner == *owner)
        {
            live.used = now;
        } else {
            self.live.push(Live {
                owner: owner.clone(),
                index: self.active,
                used: now,
            });
        }
    }

    fn live_tab(&mut self, at: usize) -> &mut Tab {
        let slot = &self.live[at];
        let tabs = if self.owner.as_ref() == Some(&slot.owner) {
            &mut self.tabs
        } else {
            &mut self.parked.get_mut(&slot.owner).unwrap().tabs
        };
        &mut tabs[slot.index]
    }

    pub(crate) fn idle(&mut self, ui: &mut Ui<'_>, showing: bool) {
        if self.collect_finished_windows() {
            ui.request_repaint();
        }
        let now = Instant::now();
        self.maintain(now, showing, Tab::idle_url);
        if let Some(at) = self.idle_at {
            ui.request_repaint_after(at.saturating_duration_since(now));
        }
    }

    fn maintain(&mut self, now: Instant, showing: bool, probe: impl Fn(&Tab) -> Option<String>) {
        if self.idle_at.is_none_or(|at| at > now) {
            return;
        }
        self.idle_at = None;
        // discard uses swap_remove. Visit the replacement first, and never
        // evict the tab about to return before sync has restored visibility.
        for i in (0..self.live.len()).rev() {
            let slot = &self.live[i];
            if showing && self.owner.as_ref() == Some(&slot.owner) && self.active == slot.index {
                continue;
            }
            let tab = self.live_tab(i);
            let next = if let Some(wait) = tab.reduce_if_idle() {
                now + wait
            } else if let Some((at, epoch)) = tab.release_at {
                if now < at {
                    at
                } else {
                    let id = tab.id;
                    if let Some(url) = probe(tab) {
                        if !self.previews.has_pending(id) {
                            self.discard(i, url);
                            continue;
                        }
                    } else if tab
                        .clean
                        .as_ref()
                        .is_none_or(|clean| !clean.load(std::sync::atomic::Ordering::Acquire))
                        || tab.navigated.load(std::sync::atomic::Ordering::Acquire) != epoch
                        || tab.editing
                    {
                        // An edited or replaced document needs another visit
                        // and a fresh probe, not a polling loop.
                        tab.release_at = None;
                        continue;
                    }
                    let retry = now + Duration::from_secs(30);
                    self.live_tab(i).release_at = Some((retry, epoch));
                    retry
                }
            } else {
                continue;
            };
            self.idle_at = Some(self.idle_at.map_or(next, |at| at.min(next)));
        }
    }

    fn discard(&mut self, at: usize, url: String) {
        // The hidden toolbar may not have seen the last back/forward navigation.
        let shown = self.previews.shown(&url);
        // Give the next controller fresh callbacks and a fresh preview request ID.
        self.opened += 1;
        let id = self.opened;
        let tab = self.live_tab(at);
        let mut prior = mem::replace(
            tab,
            Tab {
                id,
                pending: Some(url),
                restoring: true,
                ..Default::default()
            },
        );
        tab.address = mem::take(&mut prior.address);
        tab.page = shown.or_else(|| prior.page.take());
        *tab.title.borrow_mut() = mem::take(&mut *prior.title.borrow_mut());
        prior.close_view(&mut self.previews);
        self.live.swap_remove(at);
        if self.live.is_empty() {
            self.context = None;
        }
    }
}

impl Tab {
    fn blank(&self) -> bool {
        self.view.is_none()
            && self.external.is_none()
            && self.pending.is_none()
            && self.address.is_empty()
            && self.page.is_none()
            && self.error.is_none()
    }
}

impl Conversation {
    /// A successful first send gives the draft a permanent session ID. A late receipt must
    /// never take tabs from a newer draft that reused the same composer.
    pub(crate) fn finish_browser_start(
        &mut self,
        draft: &str,
        receipt: &str,
        thread: Option<&str>,
    ) -> bool {
        let Some(b) = self.browser.as_deref_mut() else {
            return false;
        };
        let Some(start) = b.starts.get(draft) else {
            return false;
        };
        if start.key.strip_prefix(":start:") != Some(receipt) {
            return false;
        }
        let start = b.starts.remove(draft).unwrap();
        let target = thread.map_or(start.home.as_ref(), |id| {
            self.product.continuity.logical.root(id)
        });
        let same_draft = b.owner.as_ref() == Some(&start.key)
            && b.generation == start.generation
            && self.generation == start.generation
            && self.selected.is_empty()
            && self.product.new_draft_key == draft
            && start.home.as_ref() == draft_home(draft, &self.product.cwd);
        let opening = same_draft
            && draft.is_empty()
            && thread == Some(target)
            && self.product.continuity.logical.active(target) == target
            && target
                .split_once(':')
                .is_some_and(|(agent, _)| agent == self.product.agent);
        b.rebind(
            &start.key,
            target,
            opening || same_draft && thread.is_none(),
        );
        opening
    }

    pub(crate) fn follow_browser_start(&mut self, target: &str) {
        if self.selected == target
            && let Some(b) = self.browser.as_mut()
            && b.owner.as_deref() == Some(target)
        {
            b.generation = self.generation;
        }
    }

    pub(crate) fn bind_browser_handoff(
        &mut self,
        from: &str,
        to: &str,
        op: &arco_proto::conversation::Op,
    ) {
        let Some(b) = self.browser.as_deref_mut() else {
            return;
        };
        let routes = &self.product.continuity.logical;
        let root = op.conversation_id.as_str();
        if root.is_empty()
            || routes
                .by_id
                .get(root)
                .is_some_and(|group| group.revision > op.revision)
            || !(b.has_tabs(root) || b.has_tabs(from) || b.has_tabs(to))
        {
            return;
        }
        // A binding can precede the receipt. A new pairing on the destination belongs to it.
        if b.owner.as_deref() == Some(root)
            && !(self.generation == b.generation && self.selected == to)
            && !self
                .split
                .others()
                .any(|p| p.generation == b.generation && p.selected == to)
        {
            b.put_away();
        }
        for id in [from, to] {
            if id != root && !routes.by_id.contains_key(id) {
                b.rebind(id, root, false);
                b.handoffs.insert(id.into(), (root.into(), op.revision));
            }
        }
    }

    pub(crate) fn bind_browser_members(
        &mut self,
        group: &arco_proto::conversation::Binding,
        changed: bool,
    ) {
        let Some(b) = self.browser.as_deref_mut() else {
            return;
        };
        if b.owner.as_deref() == Some(group.root.as_str()) && b.target.is_some() {
            let member = if self.generation == b.generation {
                Some(&self.selected)
            } else {
                self.split
                    .others()
                    .find(|p| p.generation == b.generation)
                    .map(|p| &p.selected)
            };
            // The sidebar can still be reporting an earlier handoff.
            let switched = match member.and_then(|id| b.handoffs.get(id)) {
                Some((root, revision)) if root.as_ref() == group.root => {
                    *revision <= group.revision
                }
                _ => changed,
            };
            if switched && member != Some(&group.active) {
                b.put_away();
            }
        }
        // An intermediate destination can already have been replaced in this revision.
        b.handoffs.retain(|_, (root, revision)| {
            root.as_ref() != group.root || *revision > group.revision
        });
        for id in &group.members {
            b.rebind(id, &group.root, false);
        }
    }

    pub(crate) fn browser_uses_thread(&self, id: &str) -> bool {
        let Some(b) = self.browser.as_deref() else {
            return false;
        };
        let root = self.product.continuity.logical.root(id);
        let child = format!(":child:{id}");
        b.has_tabs(b.handoffs.get(root).map_or(root, |(key, _)| key.as_ref()))
            || b.has_tabs(&child)
            || b.starts
                .get(&child)
                .is_some_and(|start| b.has_tabs(&start.key))
    }

    pub(crate) fn forget_browser_sessions(&mut self, removed: &HashSet<String>) {
        let Some(b) = self.browser.as_deref_mut() else {
            return;
        };
        // Removal names native sessions, whereas tabs belong to the logical conversation.
        let routes = &self.product.continuity.logical;
        // A filtered catalogue omits idle members, including ones with edited pages.
        let mut retired = HashSet::new();
        for id in removed {
            let root = b
                .handoffs
                .get(id)
                .map_or_else(|| routes.root(id), |(root, _)| root);
            if !b.has_tabs(root) || retired.contains(root) {
                continue;
            }
            let survives = |id: &str| !routes.removed.contains(id);
            // The root need not itself be a member of the latest binding.
            let group = routes.by_id.get(id).or_else(|| routes.by_id.get(root));
            if group.map_or_else(
                || survives(root),
                |group| group.members.iter().any(|m| survives(m)),
            ) || b
                .handoffs
                .iter()
                .any(|(member, (key, _))| key.as_ref() == root && survives(member))
            {
                continue;
            }
            retired.insert(root.to_owned());
        }
        b.handoffs
            .retain(|id, (root, _)| !removed.contains(id) && !retired.contains(root.as_ref()));
        let gone = |key: &str| {
            retired.contains(key)
                || key
                    .strip_prefix(":child:")
                    .is_some_and(|parent| removed.contains(parent))
        };
        let starts: HashSet<_> = b
            .starts
            .extract_if(|draft, _| gone(draft))
            .map(|(_, start)| start.key)
            .collect();
        let gone = |key: &str| gone(key) || starts.contains(key);
        let current = b.owner.as_deref().is_some_and(gone);
        if current {
            b.put_away();
        }
        let mut release = |tab: &mut Tab| {
            tab.close_view(&mut b.previews);
            self.detached_windows.keep(tab);
        };
        if current {
            for mut tab in b.tabs.drain(..) {
                release(&mut tab);
            }
            b.owner = None;
            b.active = 0;
            b.expanded = false;
        }
        b.parked.retain(|key, saved| {
            if !gone(key) {
                return true;
            }
            for tab in &mut saved.tabs {
                release(tab);
            }
            false
        });
        b.live.retain(|slot| !gone(&slot.owner));
        if b.live.is_empty() {
            b.context = None;
        }
        if b.tabs.is_empty() && b.parked.is_empty() {
            self.browser = None;
        }
    }

    pub(crate) fn has_external_window(&self) -> bool {
        self.detached_windows.open()
            || self
                .browser
                .as_deref()
                .is_some_and(Browser::has_external_window)
            || self.relay.computers.as_ref().is_some_and(|devices| {
                devices.detached_windows.open()
                    || devices
                        .local_browser
                        .as_deref()
                        .is_some_and(Browser::has_external_window)
                    || devices
                        .guests
                        .values()
                        .any(|guest| guest.has_external_window())
            })
    }

    /// The window and its pages outlive a tray hide. Hidden windows stop receiving paint timers.
    pub(crate) fn park_browsers_for_tray(&mut self) {
        let wake = self.shell.as_ref().map(|shell| shell.waker.clone());
        for browser in self.browsers() {
            browser.put_away();
            browser.collect_finished_windows();
            for i in 0..browser.live.len() {
                browser.live_tab(i).reduce_for_tray(wake.as_ref());
            }
        }
    }

    /// A hidden window gets no paint timers. Wake the owning
    /// thread once at the nearest deadline. Never move a controller to Tokio.
    pub(crate) fn poll_hidden_browsers(&mut self, wake: cpui::Waker) {
        if self.product.host.visible {
            if let Some((_, task)) = self.browser_wake.take() {
                task.abort();
            }
            return;
        }
        let now = Instant::now();
        let due = self
            .browsers()
            .filter_map(|b| {
                if b.idle_at.is_some_and(|at| at <= now) {
                    b.collect_finished_windows();
                    b.maintain(now, false, Tab::idle_url);
                }
                b.idle_at
            })
            .min();
        let (Some(due), Some(runtime)) = (due, self.core_runtime.as_ref()) else {
            return;
        };
        if self
            .browser_wake
            .as_ref()
            .is_some_and(|(at, task)| *at <= due && *at > now && !task.is_finished())
        {
            return;
        }
        if let Some((_, task)) = self.browser_wake.take() {
            task.abort();
        }
        let task = runtime.spawn(async move {
            tokio::time::sleep_until(due.into()).await;
            wake.wake();
        });
        self.browser_wake = Some((due, task));
    }

    fn browsers(&mut self) -> impl Iterator<Item = &mut Browser> {
        let others = self.relay.computers.iter_mut().flat_map(|c| {
            c.local_browser.iter_mut().chain(
                c.guests
                    .values_mut()
                    .filter_map(|guest| guest.browser.as_mut()),
            )
        });
        self.browser.iter_mut().chain(others).map(Box::as_mut)
    }

    /// Check only on creation, before allocating a controller. A protected set can refuse a tab.
    pub(super) fn reserve_webview(&mut self) -> bool {
        if self.browsers().map(|b| b.live.len()).sum::<usize>() >= MAX_LIVE
            && !discard_oldest(self.browsers(), Tab::discard_url)
        {
            return false;
        }
        if let Some(browser) = self.browser.as_mut()
            && let Some(tab) = browser.tabs.get_mut(browser.active)
        {
            browser.previews.restore(tab);
        }
        true
    }
}

pub(super) fn discard_oldest<'a>(
    browsers: impl Iterator<Item = &'a mut Browser>,
    probe: impl Fn(&Tab) -> Option<String>,
) -> bool {
    let mut oldest = None;
    let mut victim = None;
    for browser in browsers {
        browser.collect_finished_windows();
        let mut candidate = None;
        for i in 0..browser.live.len() {
            let used = browser.live[i].used;
            if oldest.is_some_and(|time| used >= time) {
                continue;
            }
            let tab = browser.live_tab(i);
            let id = tab.id;
            if let Some(url) = probe(tab)
                && !browser.previews.has_pending(id)
            {
                oldest = Some(used);
                candidate = Some((i, url));
            }
        }
        if let Some((i, url)) = candidate {
            victim = Some((browser, i, url));
        }
    }
    let Some((browser, i, url)) = victim else {
        return false;
    };
    browser.discard(i, url);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::Pending;
    use serde_json::json;

    fn page(app: &mut Conversation, address: &str) -> u64 {
        let b = app.reveal_browser();
        b.add(None);
        b.tabs[b.active].address = address.into();
        b.used();
        b.tabs[b.active].id
    }

    #[test]
    fn switching_sessions_keeps_each_preview_and_selected_tab() {
        let mut app = crate::render_tests::conversation_fixture();
        let first = app.selected.clone();
        assert!(app.open_page("C:/first", "report.html", Some("notes")));
        let browser = app.browser.as_mut().unwrap();
        let url = browser.tabs[0].pending.clone().unwrap();
        browser.add(None);
        browser.tabs[1].address = "unsent".into();
        app.selected = "codex:second".into();
        app.generation += 1;
        assert!(app.open_page("D:/second", "report.html", None));
        let browser = app.browser.as_mut().unwrap();
        assert_eq!(browser.tabs.len(), 1);
        assert_eq!(browser.tabs[0].address, r"D:\second\report.html");
        assert_eq!(
            browser.previews.shown(&url).unwrap().path,
            r"C:\first\report.html"
        );
        browser.remove_active();
        app.selected = first.clone();
        app.generation += 1;
        let browser = app.reveal_browser();
        assert_eq!((browser.tabs.len(), browser.active), (2, 1));
        assert_eq!(browser.tabs[1].address, "unsent");
        assert_eq!(browser.tabs[0].pending.as_ref(), Some(&url));
        app.selected = "codex:third".into();
        app.generation += 1;
        app.reveal_browser().add(None);
        app.remove_threads(vec![first]);
        let browser = app.browser.as_ref().unwrap();
        assert!(browser.parked.is_empty());
        assert_eq!(browser.tabs.len(), 1);
    }

    #[test]
    fn only_the_matching_start_receipt_moves_draft_tabs() {
        let mut app = Conversation::default();
        page(&mut app, "draft");
        let b = app.browser.as_mut().unwrap();
        b.start_draft("", 0, "", "sent");
        b.select_session("elsewhere", 1);
        app.finish_browser_start("", "other", Some("stale"));
        app.finish_browser_start("", "sent", Some("created"));
        let b = app.browser.as_mut().unwrap();
        assert_eq!(b.live_tab(0).address, "draft");
        b.select_session("created", 3);
        assert_eq!(b.tabs[0].address, "draft");
        assert!(b.parked.is_empty());
    }

    fn prepare_first_draft(app: &mut Conversation) {
        app.product.connected = true;
        app.product.agents.push(
            serde_json::from_value(json!({
                "id":"codex","name":"Codex","kind":"codex","installed":true,
                "auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,
                "midTurnInput":true,"resume":true,"listSessions":true}
            }))
            .unwrap(),
        );
        app.new_thread(Some("C:/first".into()));
        app.receive_reply(
            app.product.next,
            json!({"options":[],"commands":[],"needsSession":false}),
        );
        app.drafts.insert(String::new(), "send".into());
    }

    #[test]
    fn first_send_keeps_the_target_only_for_the_same_draft_and_agent() {
        for changed_agent in [false, true] {
            let mut app = crate::render_tests::conversation_fixture();
            let first = app.product.thread.clone().unwrap();
            let (backend, _commands) = crate::backend::Backend::recording();
            app.backend = Some(backend);
            prepare_first_draft(&mut app);
            let id = page(&mut app, "paired");
            app.browser.as_mut().unwrap().target = Some(0);
            app.send_draft();
            let request = app.product.next;
            assert_eq!(app.reveal_browser().target, Some(0));
            if changed_agent {
                app.product.agent = "claude".into();
            }
            app.receive_reply(request, json!({"thread":first}));
            assert_eq!(app.selected, first.id);
            let b = app.reveal_browser();
            assert_eq!(b.tabs[0].id, id);
            assert_eq!(b.target, (!changed_agent).then_some(0));
            app.open("codex:other".into());
            assert!(app.reveal_browser().target.is_none());
        }
    }

    #[test]
    fn failed_start_preserves_the_current_draft_target_when_returning_tabs() {
        for new_draft in [false, true] {
            let mut app = crate::render_tests::conversation_fixture();
            let (backend, _commands) = crate::backend::Backend::recording();
            app.backend = Some(backend);
            prepare_first_draft(&mut app);
            let first = page(&mut app, "first");
            app.browser.as_mut().unwrap().target = Some(0);
            app.send_draft();
            let request = app.product.next;
            let current = if new_draft {
                app.new_thread(Some("C:/first".into()));
                let next = page(&mut app, "next");
                let b = app.browser.as_mut().unwrap();
                assert!(b.target.is_none());
                b.target = Some(0);
                next
            } else {
                first
            };
            app.reject_reply(request, "not_sent".into(), "offline".into());
            let b = app.reveal_browser();
            assert_eq!(b.target, Some(0));
            assert_eq!(b.tabs[0].id, current);
            assert_eq!(b.live_tab(0).id, first);
            assert_eq!(b.tabs.last().unwrap().id, first);
        }
    }

    #[test]
    fn a_late_start_keeps_the_next_project_and_split_draft_separate() {
        for (next, before) in [("D:/second", true), ("C:/first", true), ("C:/first", false)] {
            let mut app = crate::render_tests::conversation_fixture();
            let first = app.product.thread.clone().unwrap();
            let (backend, _commands) = crate::backend::Backend::recording();
            app.backend = Some(backend);
            prepare_first_draft(&mut app);
            if before {
                page(&mut app, "first");
            }
            app.send_draft();
            let request = app.product.next;
            assert!(matches!(
                app.product.pending[&request],
                Pending::Sent {
                    method: "threads.start",
                    ..
                }
            ));
            if !before {
                page(&mut app, "first");
            }
            app.browser.as_mut().unwrap().target = Some(0);
            app.new_thread(Some(next.into()));
            assert!(!app.has_browser_tabs());
            let second = page(&mut app, "second");
            let b = app.browser.as_mut().unwrap();
            assert!(b.target.is_none());
            assert_eq!(b.tabs.len(), 1);
            b.target = Some(0);
            app.receive_reply(request, json!({"thread":first}));
            assert!(app.selected.is_empty());
            let b = app.browser.as_mut().unwrap();
            assert_eq!(b.target, Some(0));
            assert_eq!(b.tabs[0].id, second);
            assert_eq!(b.live_tab(0).address, "first");
            assert_eq!(b.live_tab(1).id, second);
            app.open_beside(first.id);
            assert!(app.has_browser_tabs());
            assert_eq!(app.reveal_browser().tabs[0].address, "first");
            app.focus_pane(0);
            assert!(app.has_browser_tabs());
            assert_eq!(app.reveal_browser().tabs[0].id, second);
        }
    }

    #[test]
    fn child_start_recovery_cannot_move_the_current_page_to_its_parent() {
        let mut app = crate::render_tests::conversation_fixture();
        let mut child = app.product.thread.clone().unwrap();
        let parent = child.id.clone();
        child.id = "codex:child".into();
        child.parent = Some(arco_proto::ThreadParent::delegated(parent.clone()));
        let (backend, _commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        prepare_first_draft(&mut app);
        app.new_child(&parent, "C:/first".into());
        app.receive_reply(
            app.product.next,
            json!({"options":[],"commands":[],"needsSession":false}),
        );
        let draft = app.draft_owner().to_owned();
        app.drafts.insert(draft.clone(), "child".into());
        let original = page(&mut app, "child page");
        app.send_draft();
        let request = app.product.next;
        assert!(app.product.composer.starts.contains_key(&draft));
        app.open("codex:other".into());
        let other = page(&mut app, "other");
        app.browser.as_mut().unwrap().target = Some(0);
        app.reject_reply(request, "delivery_unknown".into(), "offline".into());
        let mut app = check_receipt(app);
        app.receive_reply(app.product.next, json!({"thread":child}));
        assert_eq!(app.selected, "codex:other");
        assert_eq!(app.reveal_browser().target, Some(0));
        assert_eq!(app.reveal_browser().tabs[0].id, other);
        assert!(!app.product.composer.starts.contains_key(&draft));
        app.open(child.id);
        assert_eq!(app.reveal_browser().tabs[0].id, original);
    }

    fn check_receipt(app: Conversation) -> Conversation {
        struct Dialog(Conversation);
        impl cpui::App for Dialog {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.dialogs(ui);
            }
        }
        let mut d = crate::test_driver::Driver::with_size(Dialog(app), 900., 600.);
        d.frame();
        d.click(
            cpui::accesskit::Role::Button,
            crate::assets::t("native.deliveryCheck"),
        );
        let app = d.app.0;
        assert!(
            matches!(&app.product.pending[&app.product.next], Pending::Sent { params, .. } if params["recoverOnly"] == true)
        );
        app
    }

    #[test]
    fn first_browser_after_project_pick_keeps_tabs_with_the_picked_project() {
        for (worktree, pick, recover) in [
            (false, Some("D:/second"), false),
            (true, Some("D:/second"), false),
            (true, None, false),
            (false, Some(r"c:\FIRST"), false),
            (false, Some("D:/second"), true),
            (true, Some("D:/second"), true),
        ] {
            let mut app = crate::render_tests::conversation_fixture();
            let mut first = app.product.thread.clone().unwrap();
            let (backend, _commands) = crate::backend::Backend::recording();
            app.backend = Some(backend);
            prepare_first_draft(&mut app);
            if worktree {
                app.product.worktrees.cache.replace(
                    "C:/first",
                    0,
                    arco_proto::rpc::WorktreesResult {
                        is_repo: true,
                        ..Default::default()
                    },
                );
                app.product.worktrees.draft.new = true;
            }
            let generation = app.generation;
            app.send_draft();
            if worktree {
                app.receive_reply(app.product.next, json!({"path":"D:/second","head":"abc"}));
            }
            let request = app.product.next;
            let Pending::Sent {
                method: "threads.start",
                params,
                ..
            } = &app.product.pending[&request]
            else {
                panic!("missing first send");
            };
            // Picking the newly created worktree also catches using the RPC cwd as the draft home.
            let cwd = if worktree { "D:/second" } else { "C:/first" };
            assert_eq!(params["cwd"], cwd);
            first.cwd = Some(cwd.into());
            if let Some(next) = pick {
                app.select_new_cwd(next.into());
            }
            assert_eq!(app.generation, generation);
            assert!(app.browser.is_none());
            let tab = page(&mut app, "picked");
            if recover {
                app.browser.as_mut().unwrap().target = Some(0);
                app.reject_reply(request, "delivery_unknown".into(), "offline".into());
                app = check_receipt(app);
            }
            let reply = if recover { app.product.next } else { request };
            app.receive_reply(reply, json!({"thread":first}));
            if recover {
                assert_eq!(app.browser.as_ref().unwrap().target, Some(0));
            }
            if pick == Some("D:/second") {
                assert!(app.selected.is_empty());
                assert_eq!(app.product.cwd, "D:/second");
                assert_eq!(app.follow_sent, None);
                assert_eq!(app.reveal_browser().tabs[0].id, tab);
                app.open_beside(first.id.clone());
                assert_eq!(app.selected, first.id);
                assert!(app.reveal_browser().tabs.is_empty());
                app.focus_pane(0);
            } else {
                assert_eq!(app.selected, first.id);
            }
            assert_eq!(app.reveal_browser().tabs[0].id, tab);
        }
    }

    #[test]
    fn abandoned_and_failed_starts_reopen_from_the_original_project() {
        let mut app = Conversation::default();
        app.new_thread(Some("C:/one".into()));
        let first = page(&mut app, "unsent");
        let generation = app.generation;
        app.browser
            .as_mut()
            .unwrap()
            .start_draft("", generation, "C:/one", "failed");
        app.new_thread(Some("C:/two".into()));
        let second = page(&mut app, "other");
        app.product.pending.insert(
            7,
            Pending::Sent {
                thread: String::new(),
                text: "restored".into(),
                cleared_text: true,
                attachments: 0,
                reviews: vec![],
                replies: vec![],
                method: "threads.start",
                params: json!({"clientMessageId":"failed"}).into(),
                generation,
            },
        );
        app.reject_reply(7, "not_sent".into(), "offline".into());
        assert_eq!(app.drafts[""], "restored");
        for _ in 0..3 {
            for (path, id) in [(r"c:\one", first), ("C:/two", second)] {
                app.new_thread(Some(path.into()));
                assert!(app.has_browser_tabs());
                let b = app.reveal_browser();
                assert_eq!(b.tabs[b.active].id, id);
                assert_eq!((b.parked.len(), b.live.len()), (1, 2));
                assert!(b.starts.is_empty());
            }
        }
        app.select_new_cwd("C:/one".into());
        assert_eq!(app.reveal_browser().tabs[0].id, first);
    }

    #[test]
    fn removing_a_parent_also_releases_its_pending_child_tabs() {
        let mut app = Conversation::default();
        app.new_child("codex:parent", "C:/one".into());
        page(&mut app, "child");
        let draft = app.draft_owner().to_owned();
        let generation = app.generation;
        app.browser
            .as_mut()
            .unwrap()
            .start_draft(&draft, generation, "C:/one", "sent");
        app.new_thread(Some("C:/one".into()));
        let kept = page(&mut app, "kept");
        app.remove_threads(vec!["codex:parent".into()]);
        app.finish_browser_start(&draft, "sent", Some("codex:child"));
        let b = app.browser.as_mut().unwrap();
        assert!(b.starts.is_empty() && b.parked.is_empty());
        assert_eq!(b.live.len(), 1);
        assert_eq!(b.live_tab(0).id, kept);
    }

    #[test]
    fn handoff_keeps_tabs_before_and_after_the_sidebar_binding() {
        let mut app = crate::render_tests::conversation_fixture();
        let source = app.selected.clone();
        let mut target = app.product.thread.clone().unwrap();
        target.id = "claude:next".into();
        let id = page(&mut app, "first");
        app.browser.as_mut().unwrap().target = Some(0);
        app.product.pending.insert(
            7,
            Pending::Sent {
                thread: source.clone(),
                text: String::new(),
                cleared_text: true,
                attachments: 0,
                reviews: vec![],
                replies: vec![],
                method: "conversations.submit",
                params: json!({"clientMessageId":"switch"}).into(),
                generation: app.generation,
            },
        );
        app.receive_reply(7, json!({"thread":target, "op":{
            "operationId":"switch","conversationId":source,"revision":2,"phase":"confirmed","reasons":[]
        }}));
        assert_eq!(app.selected, target.id);
        assert!(app.browser.as_ref().unwrap().target.is_none());
        assert!(app.has_browser_tabs());
        assert_eq!(app.reveal_browser().tabs[0].id, id);
        app.open("codex:other".into());
        let other = page(&mut app, "other");
        app.browser.as_mut().unwrap().target = Some(0);
        app.product
            .pending
            .insert(8, Pending::Bindings(vec![source.clone()]));
        app.receive_reply(
            8,
            json!([{"root":source, "active":target.id, "revision":2,
            "members":[source, target.id]}]),
        );
        let b = app.browser.as_mut().unwrap();
        assert_eq!(b.target, Some(0));
        assert_eq!(b.live_tab(1).id, other);
        assert!(b.handoffs.is_empty());
        app.open(app.product.continuity.logical.active(&source).into());
        assert!(app.has_browser_tabs());
        let b = app.reveal_browser();
        assert_eq!(b.tabs[0].id, id);
        assert_eq!(b.live_tab(0).id, id);
    }

    #[test]
    fn handoff_receipt_and_binding_revoke_only_the_previous_members_target() {
        let mut app = crate::render_tests::conversation_fixture();
        let root = app.selected.clone();
        let next = "claude:next";
        let id = page(&mut app, "paired");
        let op = serde_json::from_value(json!({
            "operationId":"switch", "conversationId":root, "revision":2,
            "phase":"confirmed", "reasons":[]
        }))
        .unwrap();
        app.browser.as_mut().unwrap().target = Some(0);
        app.bind_browser_handoff(&root, next, &op);
        assert!(app.browser.as_ref().unwrap().target.is_none());
        app.open(next.into());
        app.reveal_browser().target = Some(0);
        app.open_beside("codex:other".into());
        app.product
            .pending
            .insert(6, Pending::Bindings(vec![root.clone()]));
        app.receive_reply(
            6,
            json!([{"root":root, "active":"pi:old", "revision":1, "members":[root,"pi:old"]}]),
        );
        assert_eq!(app.browser.as_ref().unwrap().target, Some(0));
        let binding = |active: &str, revision: u64| json!([{"root":root, "active":active, "revision":revision, "members":[root, next]}]);
        app.product
            .pending
            .insert(7, Pending::Bindings(vec![root.clone()]));
        app.receive_reply(7, binding(next, 2));
        assert_eq!(app.browser.as_ref().unwrap().target, Some(0));
        app.bind_browser_handoff(&root, next, &op);
        let b = app.browser.as_ref().unwrap();
        assert_eq!(b.target, Some(0));
        assert_eq!(b.tabs[0].id, id);
        app.product
            .pending
            .insert(8, Pending::Bindings(vec![root.clone()]));
        app.receive_reply(8, binding(&root, 3));
        assert!(app.browser.as_ref().unwrap().target.is_none());
    }

    #[test]
    fn late_binding_merges_both_tab_sets_and_preserves_the_visible_page() {
        let mut app = crate::render_tests::conversation_fixture();
        let root = app.selected.clone();
        let first = page(&mut app, "root");
        app.open("claude:next".into());
        let next = page(&mut app, "next");
        let active = page(&mut app, "editing");
        app.browser.as_mut().unwrap().target = Some(0);
        app.product
            .pending
            .insert(7, Pending::Bindings(vec![root.clone()]));
        app.receive_reply(
            7,
            json!([{"root":root, "active":"claude:next", "revision":2,
            "members":[root, "claude:next"]}]),
        );
        let b = app.reveal_browser();
        assert_eq!(b.tabs[b.active].id, active);
        assert!(b.target.is_none() && b.parked.is_empty());
        for (i, id) in [first, next, active].into_iter().enumerate() {
            assert_eq!(b.live_tab(i).id, id);
        }
        b.remove_active();
        assert_eq!(b.live.len(), 2);
        assert_eq!(b.live_tab(1).id, next);
        // A stale binding must not take tabs from a session outside the current group.
        app.open("claude:old".into());
        let old = page(&mut app, "separate");
        app.product
            .pending
            .insert(8, Pending::Bindings(vec![root.clone()]));
        app.receive_reply(
            8,
            json!([{"root":root, "active":"claude:old", "revision":1,
            "members":[root, "claude:old"]}]),
        );
        let b = app.reveal_browser();
        assert_eq!(b.tabs.len(), 1);
        assert_eq!(b.tabs[0].id, old);
        assert_eq!(b.live_tab(1).id, next);
    }

    #[test]
    fn disconnect_keeps_temporary_windows_until_the_local_window_quits() {
        let home = tempfile::tempdir().unwrap();
        let mut app = Conversation::sample_window(home.path());
        let mut epochs = Vec::new();
        for (card, deleted) in [("first", true), ("second", false)] {
            let mut guest = crate::render_tests::conversation_fixture();
            page(&mut guest, "editing");
            let (window, _) = super::super::external::External::test_window();
            let epoch = window.epoch();
            epochs.push((
                epoch.clone(),
                epoch.load(std::sync::atomic::Ordering::Acquire),
            ));
            guest.browser.as_mut().unwrap().tabs[0].external = Some(window);
            if deleted {
                guest.remove_threads(vec![guest.selected.clone()]);
            }
            app.relay.sample_computer(Conversation::sample_computer(
                card,
                card,
                home.path(),
                guest,
            ));
            app.relay.sample_disconnect(card);
            assert!(app.native_has_work());
        }
        let intact = || {
            epochs
                .iter()
                .all(|(epoch, before)| epoch.load(std::sync::atomic::Ordering::Acquire) == *before)
        };
        assert!(intact());
        app.close_computers();
        assert!(intact());
        app.request_shutdown();
        assert!(!app.has_external_window());
        for (epoch, before) in epochs {
            assert!(epoch.load(std::sync::atomic::Ordering::Acquire) > before);
        }
    }

    #[test]
    fn deletion_before_browser_creation_still_releases_the_last_members_page() {
        let mut app = crate::render_tests::conversation_fixture();
        let root = app.selected.clone();
        let last = "codex:last";
        app.product.continuity.logical.apply(
            serde_json::from_value(json!({
                "root":root, "active":last, "revision":3, "members":[root, "claude:middle", last]
            }))
            .unwrap(),
        );
        app.selected = last.into();
        app.remove_threads(vec![root]);
        assert!(app.browser.is_none());
        page(&mut app, "editing");
        app.browser.as_mut().unwrap().tabs[0].editing = true;
        app.selected = "codex:other".into();
        let kept = page(&mut app, "other");
        app.remove_threads(vec!["claude:middle".into()]);
        assert_eq!(app.browser.as_ref().unwrap().live.len(), 2);
        app.remove_threads(vec![last.into()]);
        let b = app.browser.as_mut().unwrap();
        assert!(b.parked.is_empty());
        assert_eq!(b.live.len(), 1);
        assert_eq!(b.live_tab(0).id, kept);
    }

    #[test]
    fn removing_a_member_keeps_live_pages_until_the_last_member_leaves() {
        for (root_first, parked) in [(true, false), (false, true), (true, true)] {
            let mut app = crate::render_tests::conversation_fixture();
            let root = app.selected.clone();
            let mut next = app.product.thread.clone().unwrap();
            next.id = "claude:next".into();
            next.live = false;
            next.status = arco_proto::ThreadStatus::Idle;
            app.upsert(vec![next.clone()]);
            app.product.continuity.logical.apply(
                serde_json::from_value(json!({
                    "root":root, "active":next.id, "revision":2, "members":[root, next.id]
                }))
                .unwrap(),
            );
            let (first, last) = if root_first {
                (root.clone(), next.id)
            } else {
                (next.id, root.clone())
            };
            app.selected = last.clone();
            let id = page(&mut app, "editing");
            let (window, finish) = super::super::external::External::test_window();
            app.browser.as_mut().unwrap().tabs[0].external = Some(window);
            if parked {
                app.selected = "other".into();
                page(&mut app, "kept");
                if root_first {
                    app.reset_catalogue(Vec::new(), app.product.catalogue.clock);
                    assert!(!app.product.catalogue.ids.contains_key(&last));
                }
            }
            app.remove_threads(vec![first]);
            if root_first {
                assert_eq!(app.browser.as_mut().unwrap().live_tab(0).id, id);
                let mut middle = app.product.thread.clone().unwrap();
                middle.id = "codex:middle".into();
                app.upsert(vec![middle.clone()]);
                app.product.continuity.logical.apply(
                    serde_json::from_value(json!({
                        "root":root, "active":last, "revision":3, "members":[middle.id, last]
                    }))
                    .unwrap(),
                );
                assert!(!app.product.continuity.logical.by_id.contains_key(&root));
                app.remove_threads(vec![middle.id]);
            }
            let b = app.browser.as_mut().unwrap();
            assert_eq!(b.live_tab(0).id, id);
            assert!(b.live_tab(0).external.is_some());
            app.remove_threads(vec![last]);
            if parked {
                let b = app.browser.as_mut().unwrap();
                assert!(b.parked.is_empty());
                assert_eq!(b.live.len(), 1);
            } else {
                assert!(app.browser.is_none());
            }
            assert_eq!(app.detached_windows.0.len(), 1);
            assert!(app.has_external_window());
            finish();
            assert!(!app.has_external_window());
        }
    }

    #[test]
    fn closing_before_the_ai_tab_preserves_its_identity_and_budget() {
        let mut app = Conversation::default();
        let browser = app.reveal_browser();
        for _ in 0..MAX_LIVE {
            browser.add(None);
            browser.used();
        }
        assert!(!app.reserve_webview(), "no verified clean controller");
        let browser = app.browser.as_mut().unwrap();
        browser.activate(0);
        browser.target = Some(2);
        let target = browser.tabs[2].id;
        browser.remove_active();
        assert_eq!(browser.target, Some(1));
        assert_eq!(browser.live_tab(1).id, target);
        browser.activate(1);
        browser.remove_active();
        assert_eq!(browser.target, None);
        assert!(app.reserve_webview());
    }

    #[test]
    fn idle_release_only_drops_due_background_tabs_and_keeps_their_addresses() {
        let mut browser = Browser::new(false);
        let now = Instant::now();
        browser.select_session("first", 1);
        for n in 0..4 {
            browser.add(None);
            browser.used();
            let tab = &mut browser.tabs[n];
            tab.address = format!("https://example.test/{n}");
            tab.release_at = Some((now, 0));
        }
        browser.idle_at = Some(now);
        let probe = |tab: &Tab| Some(tab.address.clone());
        browser.maintain(now - Duration::from_secs(1), true, probe);
        assert_eq!(browser.live.len(), 4);
        browser.maintain(now, true, probe);
        assert_eq!(browser.live.len(), 1);
        assert_eq!(browser.live[0].index, 3);
        for n in 0..3 {
            let tab = &browser.tabs[n];
            assert!(tab.restoring);
            assert_eq!(tab.pending.as_ref(), Some(&tab.address));
        }
        browser.select_session("second", 2);
        browser.idle_at = Some(now);
        browser.maintain(now, true, probe);
        assert!(browser.live.is_empty());
        browser.select_session("first", 3);
        assert_eq!(
            browser.tabs[3].take_pending(),
            Some(("https://example.test/3".into(), false))
        );
    }

    #[test]
    #[ignore = "requires Windows WebView2"]
    fn a_real_quiet_tab_releases_the_last_controller_after_the_idle_deadline() {
        use crate::browser::{
            background::TRACK_EDITS,
            test_view::{pump, with_configured_view},
        };
        use std::sync::atomic::Ordering;
        let (tx, rx) = std::sync::mpsc::channel();
        with_configured_view(
            |builder| {
                builder
                    .with_initialization_script(TRACK_EDITS)
                    .with_custom_protocol("idle".into(), |_, _| {
                        wry::http::Response::builder()
                            .header("Content-Type", "text/html")
                            .body(std::borrow::Cow::Borrowed(
                                b"<title>Quiet</title>".as_slice(),
                            ))
                            .unwrap()
                    })
                    .with_document_title_changed_handler(move |title| {
                        let _ = tx.send(title);
                    })
            },
            |view, _| {
                let url = "http://idle.localhost/";
                view.load_url(url).unwrap();
                pump(|| rx.try_iter().any(|title| title == "Quiet"));
                let mut b = Browser::new(false);
                b.select_session("one", 1);
                b.add(None);
                b.tabs[0].view = Some(view);
                b.used();
                b.put_away();
                let clean = b.tabs[0].clean.clone().unwrap();
                pump(|| clean.load(Ordering::Acquire));
                let (deadline, _) = b.tabs[0].release_at.unwrap();
                b.tabs[0].hidden = Some(Hidden::Waiting(Instant::now()));
                b.idle_at = Some(Instant::now());
                b.maintain(Instant::now(), false, Tab::idle_url);
                pump(|| b.tabs[0].idle_url().is_some());
                b.maintain(deadline - Duration::from_millis(1), false, Tab::idle_url);
                assert!(b.tabs[0].view.is_some());
                b.maintain(deadline, false, Tab::idle_url);
                assert!(b.tabs[0].view.is_none() && b.live.is_empty() && b.context.is_none());
                assert_eq!(b.tabs[0].take_pending(), Some((url.into(), false)));
            },
        );
    }

    #[test]
    fn cold_restoration_defers_focus_but_an_explicit_navigation_takes_it() {
        let mut b = Browser::new(false);
        b.select_session("one", 1);
        let url = "https://example.test/";
        b.add(Some(url.into()));
        assert_eq!(b.tabs[0].take_pending(), Some((url.into(), true)));
        b.used();
        b.discard(0, url.into());
        b.tabs[0].waiting_for_slot = true;
        b.activate(0);
        assert!(!b.tabs[0].focus);
        assert_eq!(b.tabs[0].take_pending(), Some((url.into(), false)));
        b.used();
        b.discard(0, url.into());
        b.tabs[0].waiting_for_slot = true;
        b.tabs[0].navigate(url.into());
        assert!(!b.tabs[0].waiting_for_slot);
        assert_eq!(b.tabs[0].take_pending(), Some((url.into(), true)));
    }

    #[test]
    fn lru_across_devices_skips_protected_tabs_and_isolates_late_updates() {
        let mut local = Browser::new(false);
        let mut guest = Browser::new(false);
        let now = Instant::now();
        for (device, age) in [(&mut local, 1), (&mut guest, 2)] {
            device.select_session("same-id", 1);
            device.add(None);
            device.tabs[0].address = "https://example.test/".into();
            device.used();
            device.live[0].used = now - std::time::Duration::from_secs(age);
        }
        let updates = guest.tabs[0].updates.clone();
        let id = guest.tabs[0].id;
        guest.select_session("next", 2);
        guest.add(None);
        guest.used();
        guest.live[1].used = now - std::time::Duration::from_secs(3);
        guest.tabs[0].address = "unsent".into();
        guest.tabs[0].editing = true;
        assert!(discard_oldest(
            [&mut local, &mut guest].into_iter(),
            |tab| { (!tab.editing).then(|| tab.address.clone()) }
        ));
        assert_eq!((local.live.len(), guest.live.len()), (1, 1));
        *updates.borrow_mut() = Some("stale".into());
        guest.select_session("same-id", 3);
        assert_ne!(guest.tabs[0].id, id);
        assert!(guest.tabs[0].updates.borrow().is_none());
        assert_eq!(
            guest.tabs[0].pending.as_deref(),
            Some("https://example.test/")
        );
    }
}
