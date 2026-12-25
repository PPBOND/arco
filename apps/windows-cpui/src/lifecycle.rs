use super::*;

impl Conversation {
    pub(super) fn request(&self, c: Command) {
        if let Some(b) = &self.backend {
            b.send(c)
        }
    }

    pub(super) fn shutting_down(&self) -> bool {
        !matches!(self.shutdown, Shutdown::Running)
    }

    pub(super) fn request_shutdown(&mut self) {
        self.begin_shutdown(ExitAction::Quit);
    }

    pub(super) fn begin_shutdown(&mut self, action: ExitAction) {
        if matches!(
            self.shutdown,
            Shutdown::Drafts(_) | Shutdown::Backend(_) | Shutdown::FinalDrafts(_)
        ) {
            return;
        }
        self.product.dialogs.confirm = None;
        self.product.dialogs.confirm_shown = None;
        self.each_pane(|view| {
            view.close_side_chat();
            #[cfg(windows)]
            view.cancel_voice();
            view.history.cancel(history_load::Lane::Main);
            view.history.cancel(history_load::Lane::Child);
        });
        self.close_background_chats(None);
        self.flush_shutdown_drafts();
        // Opened computers save their drafts and close their circuits before the local core.
        #[cfg(windows)]
        self.close_computers();
        self.shutdown = Shutdown::Drafts(action);
    }

    pub(super) fn poll_shutdown(&mut self) -> bool {
        let action = match std::mem::take(&mut self.shutdown) {
            Shutdown::Drafts(action) => {
                if !self.product.connected {
                    self.settle_disconnected_delivery();
                }
                self.flush_shutdown_drafts();
                if !self.shutdown_drafts_saved() || self.pending_delivery() {
                    self.shutdown = Shutdown::Drafts(action);
                    return false;
                }
                #[cfg(windows)]
                {
                    let mut silent = true;
                    self.each_pane(|view| silent &= view.poll_voice_shutdown());
                    if !silent {
                        self.shutdown = Shutdown::Drafts(action);
                        return false;
                    }
                }
                #[cfg(windows)]
                if let ExitAction::PrepareUpdate(installer) = action {
                    drop(std::mem::take(&mut self.ssh));
                    installer.prepare();
                    return false;
                }
                if let Some(backend) = &mut self.backend {
                    backend.request_shutdown();
                }
                action
            }
            Shutdown::Backend(action) => action,
            Shutdown::FinalDrafts(action) => {
                self.flush_shutdown_drafts();
                if !self.shutdown_drafts_saved() || !self.finish_draft_shutdown() {
                    self.shutdown = Shutdown::FinalDrafts(action);
                    return false;
                }
                return self.finish_shutdown(action);
            }
            other => {
                self.shutdown = other;
                return false;
            }
        };
        if self
            .backend
            .as_ref()
            .is_some_and(|backend| !backend.shutdown_finished() || !backend.updates_drained())
        {
            self.shutdown = Shutdown::Backend(action);
            return false;
        }
        self.flush_shutdown_drafts();
        self.shutdown = Shutdown::FinalDrafts(action);
        false
    }

    pub(super) fn finish_shutdown(&mut self, action: ExitAction) -> bool {
        match action {
            ExitAction::Quit => {
                self.shutdown = Shutdown::FinalDrafts(ExitAction::Quit);
                true
            }
            #[cfg(windows)]
            ExitAction::Update(installer) => match installer.launch() {
                Ok(()) => {
                    self.shutdown = Shutdown::FinalDrafts(ExitAction::Quit);
                    true
                }
                Err(error) => {
                    self.shutdown = Shutdown::Failed(error);
                    false
                }
            },
            #[cfg(windows)]
            ExitAction::PrepareUpdate(_) => {
                unreachable!("update preparation precedes backend shutdown")
            }
        }
    }

    pub(super) fn shutdown_ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_themes(
            assets::theme(&self.product.prefs, false),
            assets::theme(&self.product.prefs, true),
        );
        assets::set_current(&self.product.prefs, ui.theme().is_dark());
        ui.column().fill().center().gap(12).children(|ui| {
            let key = if matches!(
                self.shutdown,
                Shutdown::Drafts(_) | Shutdown::FinalDrafts(_)
            ) {
                "common.save"
            } else {
                "common.close"
            };
            if let Shutdown::Failed(error) = &self.shutdown {
                ui.text(error).w(480).selectable();
                if ui.button(assets::t("common.close")).clicked() {
                    self.request_shutdown();
                }
            } else {
                crate::activity::loading(ui, 20.);
                ui.text(format!("{}…", assets::t(key))).muted();
                if let Some(error) = self.draft_error() {
                    ui.text(error).w(480).selectable();
                    if ui.button(assets::t("common.retry")).clicked() {
                        self.retry_drafts();
                    }
                }
            }
        });
        ui.request_repaint_after(std::time::Duration::from_millis(50));
        chrome::controls(ui);
    }
}
