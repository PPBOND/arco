use super::*;

// The directory only reads the local vault until the user confirms a pairing. It keeps the
// single writer of each card. Opened computers read their cards and never write them.
const MAX_OPEN: usize = 8;
pub(crate) struct Computers {
    pub(super) home: String,
    pub(super) directory: Workspace,
    /// Opened computers, each a complete view with its own relay backend.
    pub(crate) guests: HashMap<String, Box<Conversation>>,
    // None is local. An empty id selects the invitation and card management form.
    pub(crate) active: Option<String>,
    /// The view the window showed last, so leaving it can hide its native page.
    pub(super) last_shown: Option<String>,
    pub(super) limit: bool,
    /// A computer forgotten while its view still ran. The directory removes its card next.
    forget: Option<String>,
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
            active: None,
            last_shown: None,
            limit: false,
            forget: None,
            revoking: None,
            shown: None,
            closing: None,
            restored: false,
            changed: false,
        }
    }

    pub(super) fn add(&mut self) {
        self.active = Some(String::new());
        self.revoking = None;
        // A card selected while its rename or removal form was open can no
        // longer be modified by the directory worker.
        self.directory.rename = None;
        self.directory.confirm = None;
        self.limit = self.guests.len() >= MAX_OPEN;
    }

    /// An opened computer, including the one whose own frame is rendering.
    pub(super) fn opened(&self, id: &str) -> bool {
        self.guests.contains_key(id) || self.shown.as_ref().is_some_and(|shown| shown.id == id)
    }

    /// Shows a saved computer. Its view opens on the next poll and keeps its circuit when the
    /// window switches away, so switching back is immediate. A card whose pairing reply was lost
    /// first goes through the directory, which may still confirm it and is its only writer.
    pub(super) fn select(&mut self, id: &str) {
        if !self.opened(id) && self.guests.len() >= MAX_OPEN {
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
        if let Some(mut guest) = self.guests.remove(id) {
            guest.flush_shutdown_drafts();
        } else if self.shown.as_ref().is_some_and(|shown| shown.id == id) {
            self.closing = Some(id.to_owned());
        }
        if self.active.as_deref() == Some(id) {
            self.active = None;
        }
        self.limit = false;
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
            let Some(host) = self.directory.view.hosts.iter().find(|h| h.id == id) else {
                continue;
            };
            let usable = !host.detail.starts_with("Pending")
                && !(host.title == "Locked" && host.detail == "Forget and pair again");
            if usable && self.guests.len() < MAX_OPEN && !self.guests.contains_key(id) {
                let view = Conversation::computer(id, &host.title, &self.home, prefs, ui.waker());
                self.guests.insert(id.to_owned(), view);
            }
        }
    }

    /// The computer revoked this device. Close its view and remove the local card.
    pub(super) fn forget(&mut self, id: &str) {
        self.disconnect(id);
        self.forget = Some(id.to_owned());
    }

    pub(super) fn poll(&mut self, ui: &mut Ui<'_>, prefs: &Value, settled: bool) {
        let mut interactive = self.directory.poll();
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
        if let Some(id) = self.forget.take_if(|_| !self.directory.loading()) {
            self.directory.submit(Operation::Forget { id });
        }
        if let Some(id) = self.active.clone().filter(|id| !id.is_empty())
            && !self.guests.contains_key(&id)
        {
            match self.directory.view.hosts.iter().find(|h| h.id == id) {
                Some(host) => {
                    let view =
                        Conversation::computer(&id, &host.title, &self.home, prefs, ui.waker());
                    self.guests.insert(id, view);
                    self.changed = true;
                }
                None if self.directory.view.generation != 0 && !self.directory.busy => {
                    // The card is gone, for example removed in another window.
                    self.active = None;
                }
                None => {}
            }
        }
        if self.directory.view.generation == 0 || self.directory.busy {
            interactive |= self.directory.loading();
            ui.request_repaint_after(Duration::from_millis(if interactive { 40 } else { 250 }));
        }
    }

    /// The pairing and card management form, shown in place of the local view.
    pub(crate) fn content(&mut self, ui: &mut Ui<'_>) {
        match self.active.as_deref() {
            Some("") => {}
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
                            } else if self.limit && work.rename.is_none() {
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
        if let Some(op) = op {
            if let Operation::Forget { id } = &op {
                // A forgotten card's view must not keep a circuit open with it.
                if let Some(mut guest) = self.guests.remove(id) {
                    guest.flush_shutdown_drafts();
                }
            }
            self.directory.submit(op);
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

    fn poll(&mut self) -> bool {
        let mut changed = false;
        for _ in 0..16 {
            let Some(batch) = self.client.try_batch() else {
                break;
            };
            changed = true;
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
        changed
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
