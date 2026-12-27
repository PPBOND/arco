//! The view of one paired computer: the local views, served by that computer's core.
use super::*;
use std::time::Instant;

/// A hidden computer keeps its circuit and streams, like a local hot session, but its updates
/// are applied a few times a second and it is never laid out until it is shown again.
const HIDDEN_PAUSE: Duration = Duration::from_millis(250);

impl Conversation {
    /// A new view of the paired computer `card`. Its first frame already has the local look.
    pub(super) fn computer(
        card: &str,
        name: &str,
        home: &str,
        prefs: &Value,
        waker: cpui::Waker,
    ) -> Box<Self> {
        let computer = Computer {
            card: card.to_owned(),
            latency: Default::default(),
            vault: vault(home),
        };
        let mut view = Box::new(Self::default());
        view.guest = Some(Box::new(Guest {
            computer: computer.clone(),
            name: name.to_owned(),
            drafts: PathBuf::from(home).join("computer-drafts-v1").join(card),
            failure: None,
            copied: Map::new(),
            edited: Map::new(),
            alerts: Vec::new(),
            local_page: None,
            revoked: false,
        }));
        view.backend = Some(Backend::computer(waker, computer, false));
        let guest = view.guest.as_deref_mut().unwrap();
        for key in SHARED {
            view.product.prefs[key] = prefs[key].clone();
            guest.copied.insert(key.into(), prefs[key].clone());
        }
        view
    }

    /// The local name of the computer this view shows, if it shows one.
    pub(crate) fn computer_name(&self) -> Option<&str> {
        self.guest.as_deref().map(|guest| guest.name.as_str())
    }

    /// Device-local drafts of a computer's threads, kept apart from the local ones.
    pub(crate) fn computer_drafts(&self) -> Option<PathBuf> {
        self.guest.as_deref().map(|guest| guest.drafts.clone())
    }

    /// One frame of a shown computer, as the window renders the local view.
    pub(super) fn computer_frame(&mut self, ui: &mut Ui<'_>) {
        self.take_arrivals(ui);
        self.poll_drafts(ui.waker());
        self.sync_notices();
        self.poll_codex_manager(ui);
        self.poll_callback(ui);
        self.leave_remote_page();
        if !self.computer_pending() {
            self.restore_last_thread();
            self.return_split();
        }
        self.render(ui);
        self.draft_timer(ui);
    }

    /// Applies what arrived while the view is not drawn. A hidden view drains at a low rate so
    /// its circuit never stalls and its waits never take a frame from the shown view.
    pub(super) fn keep_computer_current(&mut self, waker: cpui::Waker) {
        let shown = self.product.host.visible;
        let now = Instant::now();
        let throttled = !shown && self.backend.as_ref().is_some_and(|b| b.ready_to_drain(now));
        self.pump_backend();
        // Its preview pages read from the computer even while the view is hidden.
        self.serve_previews();
        if !shown {
            self.advance_download(None);
        }
        if throttled && let Some(backend) = &mut self.backend {
            backend.defer_updates(now + HIDDEN_PAUSE);
        }
        self.expire_sessions();
        self.poll_pages(waker.clone());
        self.poll_drafts(waker.clone());
        self.keep_sign_ins(waker);
        self.sync_notices();
        if !self.computer_pending() {
            self.restore_last_thread();
            self.return_split();
        }
    }

    pub(super) fn set_computer_visible(&mut self, visible: bool) {
        if self.product.host.visible == visible {
            return;
        }
        self.product.host.visible = visible;
        if !visible {
            self.leave_screen();
        } else if let Some(backend) = &mut self.backend {
            backend.resume_foreground();
        }
        if self.product.connected {
            self.fetch(
                "app.presence",
                serde_json::json!({"visible":visible}),
                "ignore",
            );
        }
    }

    /// The window left this view. Its native page hides and its microphone stops.
    pub(super) fn conceal_computer(&mut self, ui: &mut Ui<'_>) {
        self.hide_download(ui);
        self.hide_browser_pane(ui);
        self.each_pane(Self::cancel_voice);
    }

    /// The view has not connected yet, or cannot.
    pub(crate) fn computer_pending(&self) -> bool {
        self.guest.is_some() && (!self.product.ready || self.drafts_loading())
    }

    /// The content of a computer that is connecting or failed, beside its sidebar, so the
    /// window can always switch to another computer.
    pub(crate) fn computer_status(&mut self, ui: &mut Ui<'_>) {
        let Some(guest) = self.guest.as_deref() else {
            return;
        };
        let name = guest.name.clone();
        let failure = guest.failure;
        let stopped = !self.product.connected
            && failure.is_some_and(|f| {
                matches!(
                    f,
                    arco_mobile::Failure::UntrustedKey
                        | arco_mobile::Failure::Locked
                        | arco_mobile::Failure::UnsupportedVersion
                )
            });
        let mut retry = false;
        ui.column().fill().gap(0).children(|ui| {
            title_bar(ui);
            ui.column().fill().center().px(20).gap(14).children(|ui| {
                tile(ui, "monitor", token("infoForeground"));
                ui.text(&name)
                    .text_size(20.)
                    .font_semibold()
                    .w_fill()
                    .text_align(cpui::Align::Center)
                    .truncate();
                let (text, waiting) = match failure {
                    Some(failure) => (super::controls::failure(failure), !stopped),
                    None => ("", true),
                };
                if !text.is_empty() {
                    ui.text(text)
                        .text_size(13.)
                        .muted()
                        .w_fill()
                        .text_align(cpui::Align::Center)
                        .selectable();
                }
                if waiting {
                    let label = if failure.is_some() {
                        tr("正在重新连接…", "Reconnecting…")
                    } else {
                        tr("正在连接…", "Connecting…")
                    };
                    ui.row().gap(8).items_center().children(|ui| {
                        crate::activity::loading(ui, 14.);
                        ui.text(label).text_size(13.).muted();
                    });
                } else {
                    retry = ui.button(tr("重新连接", "Reconnect")).primary().clicked();
                }
            });
        });
        if retry {
            self.reconnect_computer(ui.waker());
        }
    }

    /// Starts a new circuit after an identity, card or version failure was fixed elsewhere.
    fn reconnect_computer(&mut self, waker: cpui::Waker) {
        let Some(guest) = self.guest.as_deref_mut() else {
            return;
        };
        guest.failure = None;
        let computer = guest.computer.clone();
        self.status.clear();
        self.backend = Some(Backend::computer(
            waker,
            computer,
            self.product.host.visible,
        ));
    }

    /// Asks the computer to remove this device's access. The local card is forgotten once the
    /// host confirms, so a lost reply never leaves a revoked card behind as usable.
    pub(super) fn revoke_computer(&mut self) {
        if self.guest.is_some() && self.product.connected {
            self.fetch(
                "remote.revokeDevice",
                serde_json::json!({}),
                "computerRevoke",
            );
        }
    }

    pub(crate) fn computer_revoked(&mut self) {
        if let Some(guest) = self.guest.as_deref_mut() {
            guest.revoked = true;
        }
    }

    /// A system notification of this computer's thread, shown by the local window.
    pub(crate) fn computer_alert(&mut self, title: &str, body: &str, thread: &str) -> bool {
        let Some(guest) = self.guest.as_deref_mut() else {
            return false;
        };
        guest.alerts.push(serde_json::json!({
            "title": format!("{} · {title}", guest.name),
            "body": body,
            "threadId": alert_target(&guest.computer.card, thread),
        }));
        true
    }

    /// Asks the local window to open one of its own settings pages.
    pub(crate) fn computer_local_page(&mut self, page: &'static str) -> bool {
        let Some(guest) = self.guest.as_deref_mut() else {
            return false;
        };
        guest.local_page = Some(page);
        true
    }
}

impl Guest {
    /// Shared preferences edited in this view go to the local view, which keeps them.
    pub(crate) fn edit_shared(&mut self, patch: &Map<String, Value>) {
        for (key, value) in patch {
            if SHARED.contains(&key.as_str()) {
                self.edited.insert(key.clone(), value.clone());
            }
        }
    }

    /// The computer's stored preferences replaced the view's, which never include this PC's
    /// window preferences. Keep the local look in the same frame.
    pub(crate) fn preferences_replaced(&self, prefs: &mut Value) {
        for (key, value) in &self.copied {
            prefs[key.as_str()] = value.clone();
        }
    }

    pub(crate) fn connected(&mut self) {
        self.failure = None;
    }
}

#[test]
fn a_minimized_window_drains_its_selected_computer_as_a_background_view() {
    let home = tempfile::tempdir().unwrap();
    let mut window = Conversation::sample_window(home.path());
    let mut view =
        Conversation::sample_computer("card", "Studio", home.path(), Conversation::default());
    view.backend = Some(Backend::with_updates([crate::backend::Update::Badge(1)]));
    window.relay.sample_computer(view);
    window.product.host.visible = false;
    let before = Instant::now();
    window.update_computers(cpui::Waker::new(|| {}));
    let view = window.relay.sample_shown().unwrap();
    assert!(!view.backend.as_mut().unwrap().begin_drain(before));
    window.product.host.visible = true;
    window.update_computers(cpui::Waker::new(|| {}));
    let view = window.relay.sample_shown().unwrap();
    assert!(view.backend.as_mut().unwrap().begin_drain(before));
}

#[cfg(test)]
impl Conversation {
    pub(crate) fn sample_latency(&self, ms: u64) {
        self.guest
            .as_ref()
            .unwrap()
            .computer
            .latency
            .record(Duration::from_millis(ms));
    }

    /// The window of this PC, which can show the computers that are paired under `home`.
    pub(crate) fn sample_window(home: &std::path::Path) -> Conversation {
        let mut view = Self::default();
        let home = home.to_string_lossy().into_owned();
        view.relay.computers = Some(Box::new(Computers::new(home)));
        view
    }

    /// A paired computer's view over `view`, with drafts under `home` and no circuit.
    pub(crate) fn sample_computer(
        card: &str,
        name: &str,
        home: &std::path::Path,
        mut view: Conversation,
    ) -> Box<Conversation> {
        let home = home.to_string_lossy();
        view.guest = Some(Box::new(Guest {
            computer: Computer {
                card: card.to_owned(),
                latency: Default::default(),
                vault: vault(&home),
            },
            name: name.to_owned(),
            drafts: PathBuf::from(&*home).join("computer-drafts-v1").join(card),
            failure: None,
            copied: Map::new(),
            edited: Map::new(),
            alerts: Vec::new(),
            local_page: None,
            revoked: false,
        }));
        Box::new(view)
    }
}
