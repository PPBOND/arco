use super::*;

// The directory only reads the local vault until the user confirms a pairing.
// Keep a single writer per card, including while reconnecting or disconnecting.
const MAX_OPEN: usize = 8;
pub(crate) struct Computers {
    pub(super) home: String,
    pub(super) directory: Workspace,
    pub(super) open: HashMap<String, Workspace>,
    // None is local. An empty id selects the invitation and card management form.
    pub(super) active: Option<String>,
    pub(super) drafts: Drafts,
    pub(super) local_collapsed: bool,
    pub(super) limit: bool,
}

impl Computers {
    pub(super) fn new(home: String) -> Self {
        Self {
            directory: Workspace::new(&home),
            home,
            open: HashMap::new(),
            active: None,
            drafts: HashMap::new(),
            local_collapsed: false,
            limit: false,
        }
    }

    pub(super) fn add(&mut self) {
        self.active = Some(String::new());
        // A card selected while its rename or removal form was open can no
        // longer be modified by the directory worker.
        self.directory.rename = None;
        self.directory.confirm = None;
        self.limit = self.open.len() >= MAX_OPEN;
    }

    pub(super) fn select(&mut self, id: &str) {
        if let Some(work) = self.open.get_mut(id) {
            work.collapsed = false;
            if !work.view.online && !work.loading() {
                work.retry(id);
            }
        } else {
            if self.directory.busy || self.directory.view.generation == 0 {
                return;
            }
            if self.open.len() >= MAX_OPEN {
                self.add();
                return;
            }
            let mut work = Workspace::new(&self.home);
            work.connecting = Some(id.to_owned());
            self.open.insert(id.to_owned(), work);
        }
        self.directory.rename = None;
        self.directory.confirm = None;
        self.active = Some(id.to_owned());
    }

    pub(super) fn poll(&mut self, ui: &mut Ui<'_>) {
        let mut interactive = self.directory.poll(&mut self.drafts);
        if !self.directory.busy && !self.directory.view.card.is_empty() {
            // A completed pairing already owns a live session. Hand it over
            // without reconnecting or taking focus back from another computer.
            let id = self.directory.view.card.clone();
            let mut next = Workspace::new(&self.home);
            next.view.hosts = std::mem::take(&mut self.directory.view.hosts);
            let work = std::mem::replace(&mut self.directory, next);
            if self.active.as_deref() == Some("") {
                self.active = Some(id.clone());
            }
            self.open.insert(id, work);
        }
        self.open.retain(|id, work| {
            interactive |= work.poll(&mut self.drafts);
            if work.view.generation != 0
                && let Some(id) = work.connecting.take()
            {
                work.retry(&id);
            }
            if work.view.revoked || (work.disconnecting && !work.busy) {
                if work.view.revoked {
                    self.directory.view.hosts.retain(|h| &h.id != id);
                    self.drafts.retain(|(card, _, _), _| card != id);
                }
                if self.active.as_ref() == Some(id) {
                    self.active = None;
                }
                self.limit = false;
                return false;
            }
            true
        });
        if self.directory.view.generation == 0 || self.directory.busy || !self.open.is_empty() {
            interactive |= self.directory.loading() || self.open.values().any(Workspace::loading);
            ui.request_repaint_after(Duration::from_millis(if interactive { 40 } else { 250 }));
        }
    }

    pub(crate) fn content(&mut self, ui: &mut Ui<'_>) {
        let Some(id) = &self.active else { return };
        let work = if id.is_empty() {
            &mut self.directory
        } else {
            let Some(work) = self.open.get_mut(id) else {
                return;
            };
            work
        };
        let mut local = false;
        let mut op = None;
        let height = (ui.window_size().1 - 82.).max(160.);
        ui.key(("computer", id, key(&work.view)), |ui| {
            ui.column().fill().gap(0).children(|ui| {
                ui.row()
                    .w_fill()
                    .h(48)
                    .pl(14)
                    .pr(crate::chrome::CAPTION_WIDTH)
                    .items_center()
                    .drag_window()
                    .children(|ui| {
                        local = work.header(ui, &mut op);
                    });
                ui.row()
                    .fill()
                    .px(12)
                    .pb(14)
                    .justify_center()
                    .children(|ui| {
                        let width = (ui.available_width() - 24.).min(if work.view.online {
                            896.
                        } else {
                            456.
                        });
                        ui.column().w(width).h_fill().gap(10).children(|ui| {
                            if let Some(error) = work.view.failure
                                && !id.is_empty()
                            {
                                ui.text(failure(error))
                                    .text_color(token("errorForeground"))
                                    .w_fill();
                            }
                            if let Some((label, _)) = &work.confirm {
                                ui.text(format!(
                                    "{}  {}  {}",
                                    work.view.host, work.view.project, label
                                ))
                                .font_medium()
                                .w_fill();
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
                            } else if work.view.online {
                                work.conversation(ui, height, &mut self.drafts, &mut op);
                            } else if self.limit && id.is_empty() && work.rename.is_none() {
                                ui.text(tr(
                                    "已打开 8 台电脑，请先断开一台。",
                                    "Eight computers are open. Disconnect one first.",
                                ))
                                .w_fill();
                            } else if !id.is_empty() {
                                if work.loading() {
                                    ui.text(tr(
                                        "正在连接远程电脑…",
                                        "Connecting to the remote computer…",
                                    ))
                                    .muted();
                                } else if ui.button(tr("重新连接", "Reconnect")).primary().clicked()
                                {
                                    work.retry(id);
                                }
                            } else {
                                work.form(ui, height, &mut op);
                            }
                        });
                    });
            });
        });
        if let Some(op) = op {
            work.submit(op);
        }
        if work.restart {
            self.directory = Workspace::new(&self.home);
        }
        if local {
            self.active = None;
        }
    }

    #[cfg(test)]
    pub(super) fn current_mut(&mut self) -> Option<&mut Workspace> {
        self.open.get_mut(self.active.as_ref()?)
    }

    #[cfg(test)]
    pub(super) fn sample(&mut self, view: View) {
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
        if work.view.card.is_empty() {
            self.directory = work;
        } else {
            self.active = Some(work.view.card.clone());
            self.open.insert(work.view.card.clone(), work);
        }
    }
}

#[test]
fn relay_switches_keep_approval_and_preview_with_their_owner() {
    let root = tempfile::tempdir().unwrap();
    let mut c = Computers::new(root.path().to_string_lossy().into());
    for id in ["one", "two"] {
        c.sample(View {
            online: true,
            card: id.into(),
            project: "same".into(),
            thread: "same".into(),
            preview: format!("preview-{id}"),
            ..View::default()
        });
        let w = c.current_mut().unwrap();
        w.answers
            .insert(("action".into(), "question".into()), vec![id.into()]);
        w.confirm = Some((
            format!("allow-{id}"),
            Operation::Respond {
                action: "action".into(),
                option: Some(id.into()),
                answers: HashMap::new(),
            },
        ));
    }
    let client = c.open["one"].client.clone();
    c.directory.rename = Some(("one".into(), "stale".into()));
    c.directory.confirm = Some(("stale".into(), Operation::Forget { id: "one".into() }));
    c.select("one");
    assert!(c.directory.confirm.is_none() && c.directory.rename.is_none());
    c.active = None;
    for id in ["two", "one"] {
        c.select(id);
        let w = c.current_mut().unwrap();
        assert_eq!(w.view.preview, format!("preview-{id}"));
        assert_eq!(w.answers[&("action".into(), "question".into())], [id]);
        assert_eq!(w.confirm.as_ref().unwrap().0, format!("allow-{id}"));
    }
    assert!(Arc::ptr_eq(&client, &c.open["one"].client));
}

impl Workspace {
    fn new(home: &str) -> Self {
        Self {
            client: Controller::new(Box::new(LocalVault(
                PathBuf::from(home).join("controllers-v1"),
            ))),
            view: View::default(),
            busy: false,
            restart: false,
            connecting: None,
            disconnecting: false,
            collapsed: false,
            input: String::new(),
            path: String::new(),
            agent: String::new(),
            rename: None,
            show_files: false,
            answers: HashMap::new(),
            confirm: None,
            picture: None,
        }
    }

    pub(super) fn loading(&self) -> bool {
        self.busy || self.connecting.is_some() || self.view.generation == 0
    }

    fn retry(&mut self, id: &str) {
        self.submit(Operation::Resume {
            id: id.to_owned(),
            project: self.view.project.clone(),
            thread: self.view.thread.clone(),
        });
    }

    pub(super) fn submit(&mut self, op: Operation) {
        if self.loading() {
            return;
        }
        self.busy = self.client.submit(self.view.generation, op);
    }
}
