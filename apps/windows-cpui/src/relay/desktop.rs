use super::*;

// The directory only reads the local vault until the user confirms a pairing. It keeps the
// single writer of each card. Opened computers read their cards and never write them.
const MAX_OPEN: usize = 8;
pub(crate) struct Computers {
    pub(super) home: String,
    pub(super) directory: Workspace,
    /// Opened computers, each a complete view with its own relay backend.
    pub(crate) guests: HashMap<String, Box<Conversation>>,
    /// Available during a guest frame for the window-wide WebView budget.
    pub(crate) local_browser: Option<Box<crate::browser::Browser>>,
    pub(crate) detached_windows: crate::browser::DetachedWindows,
    /// Closed computers whose drafts are still on their way to disk.
    pub(super) leaving: HashMap<String, super::closing::Leaving>,
    // None is local. An empty id selects the invitation and card management form.
    pub(crate) active: Option<String>,
    /// The view the window showed last, so leaving it can hide its native page.
    pub(super) last_shown: Option<String>,
    /// Computers forgotten while their views still ran. The directory removes each card once the
    /// view has saved its drafts, so that a failure keeps its row and its retry.
    forget: Vec<String>,
    /// The directory still lists this card until the removal reply arrives.
    removing: Option<String>,
    /// A computer whose access this device asks to revoke, once confirmed in the form.
    pub(super) revoking: Option<String>,
    /// The shown computer while its own frame renders, when its view is out of `guests`.
    pub(super) shown: Option<Shown>,
    /// The shown computer was disconnected from its own sidebar. Close it after its frame.
    pub(super) closing: Option<String>,
    /// The computers open when Arco last ran reconnected in the background.
    restored: bool,
    /// The set of opened computers changed, for the local view to remember it.
    pub(super) changed: bool,
    /// The microphones of closed views that have not stopped yet.
    pub(super) voice: crate::voice::Voice,
}

/// What the device list shows about a computer whose view is rendering.
#[derive(Clone)]
pub(super) struct Shown {
    pub(super) id: String,
    pub(super) connected: bool,
    pub(super) failure: Option<arco_mobile::Failure>,
    pub(super) waiting: bool,
    pub(super) latency: Option<u32>,
}

impl Shown {
    pub(super) fn of(id: &str, view: &Conversation) -> Self {
        Self {
            id: id.to_owned(),
            connected: view.product.connected,
            failure: view.guest.as_deref().and_then(|guest| guest.failure),
            waiting: view.product.notices.waiting(),
            latency: view
                .guest
                .as_ref()
                .and_then(|guest| guest.computer.latency.millis()),
        }
    }
}

impl Computers {
    pub(super) fn new(home: String) -> Self {
        Self {
            directory: Workspace::new(&home),
            home,
            guests: HashMap::new(),
            local_browser: None,
            detached_windows: Default::default(),
            leaving: HashMap::new(),
            active: None,
            last_shown: None,
            forget: Vec::new(),
            removing: None,
            revoking: None,
            shown: None,
            closing: None,
            restored: false,
            changed: false,
            voice: Default::default(),
        }
    }

    pub(super) fn add(&mut self) {
        self.active = Some(String::new());
        self.revoking = None;
        // A card selected while its rename or removal form was open can no
        // longer be modified by the directory worker.
        self.directory.rename = None;
        self.directory.confirm = None;
    }

    fn full(&self) -> bool {
        self.guests.len() + usize::from(self.shown.is_some()) >= MAX_OPEN
    }

    /// An opened computer, including the one whose own frame is rendering.
    pub(super) fn opened(&self, id: &str) -> bool {
        self.guests.contains_key(id) || self.shown.as_ref().is_some_and(|shown| shown.id == id)
    }

    /// Shows a saved computer. Its view opens on the next poll and keeps its circuit when the
    /// window switches away, so switching back is immediate. A card whose pairing reply was lost
    /// first goes through the directory, which may still confirm it and is its only writer.
    pub(super) fn select(&mut self, id: &str) {
        if self.removing(id) && !self.leaving.contains_key(id) {
            return;
        }
        let known = self.opened(id) || self.leaving.contains_key(id);
        if !known && self.full() {
            self.add();
            return;
        }
        self.directory.rename = None;
        self.directory.confirm = None;
        let pending = self
            .directory
            .view
            .hosts
            .iter()
            .any(|h| h.id == id && h.detail.starts_with("Pending"));
        if pending && !self.opened(id) {
            self.active = Some(String::new());
            self.directory
                .submit(Operation::Select { id: id.to_owned() });
            return;
        }
        self.active = Some(id.to_owned());
    }

    /// Closes a computer's view and its circuit. Its drafts stay on this PC.
    pub(super) fn disconnect(&mut self, id: &str) {
        if let Some(guest) = self.guests.remove(id) {
            self.close(id.to_owned(), guest);
        } else if self.shown.as_ref().is_some_and(|shown| shown.id == id) {
            self.closing = Some(id.to_owned());
        }
        if self.active.as_deref() == Some(id) {
            self.active = None;
        }
        self.changed = true;
    }

    /// The opened computers, in the order of the device list.
    pub(super) fn opened_ids(&self) -> Vec<&str> {
        self.directory
            .view
            .hosts
            .iter()
            .map(|host| host.id.as_str())
            .filter(|id| self.guests.contains_key(*id) && self.closing.as_deref() != Some(*id))
            .collect()
    }

    /// Reconnects, in the background, the computers that were open when Arco last ran, once the
    /// local view has settled. Switching to one is then as fast as switching conversations.
    fn restore(&mut self, ui: &Ui<'_>, prefs: &Value) {
        let listed = self.directory.view.generation != 0 && !self.directory.busy;
        if self.restored || !listed {
            return;
        }
        self.restored = true;
        let Some(ids) = prefs["openComputers"].as_array() else {
            return;
        };
        for id in ids.iter().filter_map(Value::as_str) {
            if self.full() {
                break;
            }
            let Some(host) = self.directory.view.hosts.iter().find(|h| h.id == id) else {
                continue;
            };
            let usable = !host.detail.starts_with("Pending")
                && !(host.title == "Locked" && host.detail == "Forget and pair again");
            if usable
                && !self.guests.contains_key(id)
                && !self.leaving.contains_key(id)
                && !self.removing(id)
            {
                let view = Conversation::computer(id, &host.title, &self.home, prefs, ui.waker());
                self.guests.insert(id.to_owned(), view);
            }
        }
    }

    /// Forget locally or after the host confirmed revocation. Keep the row for draft retries.
    pub(super) fn forget(&mut self, id: &str) {
        if self.opened(id) {
            self.disconnect(id);
        }
        if !self.removing(id) {
            self.forget.push(id.to_owned());
        }
    }

    pub(super) fn removing(&self, id: &str) -> bool {
        self.removing.as_deref() == Some(id) || self.forget.iter().any(|queued| queued == id)
    }

    pub(super) fn removing_cards(&self) -> bool {
        self.removing.is_some() || !self.forget.is_empty()
    }

    pub(super) fn poll_directory(&mut self, closing: bool) {
        self.directory.poll();
        // Only the directory can remove cards. Leave pairing alone until the window closes.
        if !self.directory.view.origin.is_empty() {
            if closing && !self.forget.is_empty() {
                self.directory = Workspace::new(&self.home);
            }
            return;
        }
        if self.directory.loading() {
            return;
        }
        self.removing = None;
        let saved = |id: &String| !self.leaving.contains_key(id);
        if let Some(at) = self.forget.iter().position(saved) {
            let id = self.forget.remove(at);
            self.active.take_if(|active| *active == id);
            self.directory.submit(Operation::Forget { id: id.clone() });
            if self.directory.busy {
                self.removing = Some(id);
            }
        }
    }

    pub(super) fn poll(&mut self, ui: &mut Ui<'_>, prefs: &Value, settled: bool) {
        self.voice.reap(ui);
        if self.saving() {
            ui.request_repaint_after(super::closing::PAUSE);
        }
        self.poll_directory(false);
        if settled {
            self.restore(ui, prefs);
        }
        if !self.directory.busy
            && self.directory.view.online
            && !self.directory.view.card.is_empty()
        {
            // A completed pairing confirmed the card. Open its view in place of the form; the
            // directory returns to the saved cards and stays their only writer.
            let id = std::mem::take(&mut self.directory.view.card);
            self.directory.submit(Operation::Hosts);
            if self.active.as_deref() == Some("") {
                self.active = Some(id);
            }
        }
        if let Some(id) = self.active.as_deref().filter(|id| !id.is_empty())
            && !self.guests.contains_key(id)
            && !self.leaving.contains_key(id)
        {
            match self.directory.view.hosts.iter().find(|h| h.id == id) {
                _ if self.removing(id) => self.active = None,
                // Restoration can fill the last slot during pairing or a draft save.
                Some(_) if self.full() => self.add(),
                Some(host) => {
                    let view =
                        Conversation::computer(id, &host.title, &self.home, prefs, ui.waker());
                    self.guests.insert(id.to_owned(), view);
                    self.changed = true;
                }
                None if self.directory.view.generation != 0 && !self.directory.busy => {
                    // The card is gone, for example removed in another window.
                    self.active = None;
                }
                None => {}
            }
        }
        if self.directory.loading() {
            ui.request_repaint_after(Duration::from_millis(40));
        }
    }

    /// The pairing and card management form, shown in place of the local view.
    pub(crate) fn content(&mut self, ui: &mut Ui<'_>) {
        match self.active.clone().as_deref() {
            Some("") => {}
            Some(id) if self.leaving_page(ui, id) => return,
            Some(_) => {
                // A just paired card opens once the directory lists it, a moment later.
                ui.column().fill().gap(0).children(|ui| {
                    title_bar(ui);
                    ui.column().fill().center().children(|ui| {
                        crate::activity::loading(ui, 16.);
                    });
                });
                return;
            }
            None => return,
        }
        let full = self.full();
        let work = &mut self.directory;
        let mut local = false;
        let mut op = None;
        let mut revoke = None;
        let height = (ui.window_size().1 - 82.).max(160.);
        ui.key(("computer", "", key(&work.view)), |ui| {
            ui.column().fill().gap(0).children(|ui| {
                ui.row()
                    .w_fill()
                    .h(48)
                    .pl(14)
                    .pr(crate::chrome::CAPTION_WIDTH)
                    .items_center()
                    .drag_window()
                    .children(|ui| {
                        local = work.header(ui);
                    });
                ui.row()
                    .fill()
                    .px(12)
                    .pb(14)
                    .justify_center()
                    .children(|ui| {
                        let width = (ui.available_width() - 24.).min(456.);
                        ui.column().w(width).h_fill().gap(10).children(|ui| {
                            if let Some(id) = &self.revoking {
                                let name = work
                                    .view
                                    .hosts
                                    .iter()
                                    .find(|h| &h.id == id)
                                    .map_or("", |h| h.title.as_str());
                                ui.text(format!(
                                    "{name} · {}",
                                    tr(
                                        "撤销本机的访问权限？重新连接需要再次配对。",
                                        "Revoke access? You will need a new invitation.",
                                    )
                                ))
                                .font_medium()
                                .w_fill();
                                ui.row().gap(8).children(|ui| {
                                    if ui.button(tr("撤销", "Revoke")).primary().clicked() {
                                        revoke = Some(true);
                                    }
                                    if ui.button(tr("取消", "Cancel")).ghost().clicked() {
                                        revoke = Some(false);
                                    }
                                });
                            } else if let Some((label, _)) = &work.confirm {
                                ui.text(label).font_medium().w_fill();
                                ui.row().gap(8).children(|ui| {
                                    if ui
                                        .button(tr("确认", "Confirm"))
                                        .primary()
                                        .disabled(work.busy)
                                        .clicked()
                                    {
                                        op = work.confirm.take().map(|(_, op)| op);
                                    }
                                    if ui.button(tr("取消", "Cancel")).ghost().clicked() {
                                        work.confirm = None;
                                    }
                                });
                            } else if full && work.rename.is_none() && work.view.origin.is_empty() {
                                ui.text(tr(
                                    "已打开 8 台电脑，请先断开一台。",
                                    "Eight computers are open. Disconnect one first.",
                                ))
                                .w_fill();
                            } else {
                                work.form(ui, height, &mut op);
                            }
                        });
                    });
            });
        });
        match op {
            Some(Operation::Forget { id }) => {
                self.forget(&id);
                ui.request_repaint();
            }
            Some(op) => self.directory.submit(op),
            None => {}
        }
        if let Some(confirmed) = revoke
            && let Some(id) = self.revoking.take()
        {
            // The computer's own view asks, and shows the outcome. The card is forgotten once
            // the host confirms.
            if confirmed && let Some(guest) = self.guests.get_mut(&id) {
                guest.revoke_computer();
            }
            self.active = Some(id);
        }
        if self.directory.restart {
            self.directory = Workspace::new(&self.home);
        }
        if local {
            self.active = None;
            self.revoking = None;
        }
    }

    #[cfg(test)]
    pub(super) fn sample_directory(&mut self, view: View) {
        let mut work = Workspace::new(&self.home);
        // Wait for the initial local inventory before replacing it. A queued
        // inventory must never supersede the synthetic snapshot mid-frame.
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while work.client.try_batch().is_none() {
            assert!(std::time::Instant::now() < until);
            std::thread::yield_now();
        }
        work.client.disconnect();
        work.view = view;
        work.view.generation = 1;
        self.directory = work;
        // A replaced directory is listed again, as at startup.
        self.restored = false;
    }

    #[cfg(test)]
    pub(super) fn sample_computer(&mut self, computer: Box<Conversation>) {
        let guest = computer.guest.as_ref().unwrap();
        let id = guest.computer.card.clone();
        if !self.directory.view.hosts.iter().any(|h| h.id == id) {
            self.directory
                .view
                .hosts
                .push(arco_mobile::Entry::new(&id, &guest.name, ""));
        }
        self.active = Some(id.clone());
        self.guests.insert(id, computer);
    }
}

type Scope = (String, String, String);

fn key(v: &View) -> Scope {
    (v.card.clone(), v.project.clone(), v.thread.clone())
}

impl Workspace {
    fn new(home: &str) -> Self {
        Self {
            client: Controller::new(Box::new(LocalVault(vault(home)))),
            view: View::default(),
            busy: false,
            restart: false,
            input: String::new(),
            rename: None,
            confirm: None,
        }
    }

    fn poll(&mut self) {
        for _ in 0..16 {
            let Some(batch) = self.client.try_batch() else {
                break;
            };
            if batch.completed {
                self.busy = false
            }
            if let Some(next) = batch.snapshot {
                if next.generation != self.view.generation || key(&next) != key(&self.view) {
                    self.rename = None;
                    self.confirm = None;
                }
                self.view = next;
            }
        }
    }

    pub(super) fn loading(&self) -> bool {
        self.busy || self.view.generation == 0
    }

    pub(super) fn submit(&mut self, op: Operation) {
        if self.loading() {
            return;
        }
        self.busy = self.client.submit(self.view.generation, op);
    }
}

#[test]
fn the_shown_computer_counts_toward_the_limit_even_during_its_frame() {
    let home = tempfile::tempdir().unwrap();
    let mut c = Computers::new(home.path().to_string_lossy().into_owned());
    for i in 1..MAX_OPEN {
        c.guests.insert(i.to_string(), Box::default());
    }
    c.shown = Some(Shown::of("shown", &Conversation::default()));
    c.select("ninth");
    assert_eq!(c.active.as_deref(), Some(""));
    c.select("shown");
    assert_eq!(c.active.as_deref(), Some("shown"));
    c.select("1");
    assert_eq!(c.active.as_deref(), Some("1"));
}

#[test]
fn a_forgotten_computer_stays_closed_until_its_card_is_removed_even_at_quit() {
    let home = tempfile::tempdir().unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let vault = LocalVault(home.path().join("controllers-v1"));
    assert!(vault.store(id.clone(), b"fixture".to_vec()));
    let mut window = Conversation::sample_window(home.path());
    let c = window.relay.computers.as_mut().unwrap();
    c.sample_computer(Conversation::sample_computer(
        &id,
        "Studio",
        home.path(),
        Conversation::default(),
    ));
    c.forget(&id);
    c.forget(&id);
    assert_eq!(c.forget.len(), 1);
    c.select(&id);
    assert_eq!(c.active.as_deref(), Some(id.as_str()), "draft retry page");
    window.request_shutdown();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while window.computers_closing() {
        assert!(std::time::Instant::now() < until);
        window.poll_closed_computers(cpui::Waker::new(|| {}));
        let c = window.relay.computers.as_mut().unwrap();
        if c.removing.is_some() {
            c.select(&id);
            assert!(c.active.is_none());
        }
        std::thread::yield_now();
    }
    assert!(vault.ids().unwrap().is_empty());
}
