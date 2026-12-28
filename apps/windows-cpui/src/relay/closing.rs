//! Computers the user closed, until their drafts are on this PC's disk. Their circuits end at once.
//! The window goes on meanwhile, and a view that cannot save stays here with a way to try again.
use super::*;

/// How soon to look again for a writer or a circuit that is about to end.
pub(super) const PAUSE: Duration = Duration::from_millis(50);

pub(super) struct Leaving {
    view: Box<Conversation>,
    /// The window has said why this one cannot be saved.
    reported: bool,
}

impl Leaving {
    /// Why its drafts are not on disk, once a write has failed.
    pub(super) fn error(&self) -> Option<&str> {
        self.view.unsaved_drafts_error()
    }

    fn named_error(&self) -> Option<String> {
        let name = self.view.computer_name().unwrap_or_default();
        self.error().map(|error| [name, " · ", error].concat())
    }

    /// Its row and its page keep the last error until the writer has answered.
    fn retry(&mut self) {
        self.view.retry_drafts();
    }
}

impl Computers {
    /// Lets go of a view and its circuit. Its drafts stay on this PC, and the window waits neither
    /// for them nor for a microphone that is still stopping.
    pub(super) fn close(&mut self, id: String, mut view: Box<Conversation>) {
        view.each_pane(|view| {
            view.cancel_voice();
            self.voice.take_over(&mut view.voice);
        });
        self.detached_windows.take_over(&mut view);
        view.close_circuit();
        let reported = false;
        self.leaving.insert(id, Leaving { view, reported });
    }

    /// Lets go of the closed views that are saved, and gives the new failures of the others.
    fn poll_leaving(&mut self, waker: &cpui::Waker) -> Vec<String> {
        let mut failed = Vec::new();
        self.leaving.retain(|_, leaving| {
            if leaving.view.poll_closed(waker.clone()) {
                return false;
            }
            if !leaving.reported
                && let Some(error) = leaving.named_error()
            {
                leaving.reported = true;
                failed.push(error);
            }
            true
        });
        failed
    }

    /// Whether a closed view can still end without the user.
    pub(super) fn saving(&self) -> bool {
        let mut leaving = self.leaving.values();
        leaving.any(|leaving| leaving.error().is_none())
    }

    pub(super) fn retry_leaving(&mut self, id: &str) {
        if let Some(leaving) = self.leaving.get_mut(id) {
            leaving.retry();
        }
    }

    /// The page of a closed computer that the user chose again. It opens once its drafts are saved,
    /// because two views must not write the same ones.
    pub(super) fn leaving_page(&mut self, ui: &mut Ui<'_>, id: &str) -> bool {
        let Some(leaving) = self.leaving.get(id) else {
            return false;
        };
        let error = leaving.error().map(str::to_owned);
        let mut retry = false;
        ui.column().fill().gap(0).children(|ui| {
            title_bar(ui);
            ui.column().fill().center().px(20).gap(14).children(|ui| {
                let Some(error) = &error else {
                    crate::activity::loading(ui, 16.);
                    ui.text(tr("正在保存草稿…", "Saving drafts…"))
                        .text_size(13.)
                        .muted();
                    return;
                };
                ui.text(tr("草稿未保存", "Drafts not saved"))
                    .text_size(20.)
                    .font_semibold();
                ui.text(error)
                    .text_size(13.)
                    .muted()
                    .w_fill()
                    .text_align(cpui::Align::Center)
                    .selectable();
                retry = ui.button(assets::t("common.retry")).primary().clicked();
            });
        });
        if retry {
            self.retry_leaving(id);
            ui.request_repaint();
        }
        true
    }
}

impl Conversation {
    /// Ends the circuit of this computer's view and hands its last drafts to the writer. What was
    /// under way ends as with a lost connection: a message without a receipt is kept as unconfirmed.
    fn close_circuit(&mut self) {
        self.close_browser();
        self.callback = None;
        if let Some(backend) = &mut self.backend {
            backend.abandon();
        }
        self.update_model(crate::backend::Update::Stopped(
            "The computer was disconnected.".into(),
        ));
        self.begin_draft_close();
    }

    /// Whether the drafts of this closed view are saved, and its threads have ended.
    fn poll_closed(&mut self, waker: cpui::Waker) -> bool {
        let saved = self.poll_draft_close(waker);
        saved && self.backend.as_ref().is_none_or(Backend::shutdown_finished)
    }

    /// Moves the closed computers on, and says once why one of them cannot save its drafts.
    pub(crate) fn poll_closed_computers(&mut self, waker: cpui::Waker) {
        let quitting = self.shutting_down();
        let Some(c) = self.relay.computers.as_mut() else {
            return;
        };
        if quitting && c.removing_cards() {
            c.poll_directory(true);
        }
        for error in c.poll_leaving(&waker) {
            self.report(error);
        }
    }

    pub(crate) fn computers_closing(&self) -> bool {
        let computers = self.relay.computers.as_ref();
        computers.is_some_and(|c| !c.leaving.is_empty() || c.removing_cards())
    }

    pub(crate) fn closed_computer_error(&self) -> Option<String> {
        let mut leaving = self.relay.computers.as_ref()?.leaving.values();
        leaving.find_map(Leaving::named_error)
    }

    pub(crate) fn retry_closed_computers(&mut self) {
        if let Some(c) = self.relay.computers.as_mut() {
            c.leaving.values_mut().for_each(Leaving::retry);
        }
    }
}
