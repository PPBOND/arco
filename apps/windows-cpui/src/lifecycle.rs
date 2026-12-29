use super::*;
use application::{Pending, SettingsRequest};

impl Conversation {
    pub(super) fn request(&self, c: Command) {
        if let Some(b) = &self.backend {
            if let quit::Check::Waiting { saw_send, .. } = &self.quit_check
                && !self.product.pending_sends.is_empty()
            {
                saw_send.set(true);
            }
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
        if !matches!(self.shutdown, Shutdown::Running | Shutdown::Failed(_)) {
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
        if matches!(self.shutdown, Shutdown::Running) && self.backend.is_some() {
            self.quit_check = quit::Check::SavingPreferences {
                deadline: Instant::now() + std::time::Duration::from_secs(30),
                retried: false,
            };
            // A close can take the place of the pointer release that normally ends a resize.
            self.product.resize_prefs.clear();
            self.flush_shutdown_preferences();
        }
        // Opened computers save their drafts and close their circuits before the local core.
        #[cfg(windows)]
        {
            self.close_computers();
            self.close_browser();
        }
        self.shutdown = Shutdown::Drafts(action);
    }

    fn flush_shutdown_preferences(&mut self) {
        if self.product.connected && self.product.ready {
            if let Some(revision) = self.product.notices.begin_write() {
                self.queue_unread(revision);
            } else {
                self.flush_prefs();
            }
        }
    }

    fn waiting_for_preferences(&mut self) -> bool {
        let quit::Check::SavingPreferences { deadline, retried } = self.quit_check else {
            return false;
        };
        if !self.product.connected || Instant::now() >= deadline {
            return false;
        }
        self.flush_shutdown_preferences();
        // A read can release a queued edit, and a write receipt can start its successor.
        if self.product.pending.values().any(|request| match request {
            Pending::Data("prefs", _, revision) => {
                self.product.revisions.get("prefs") == Some(revision)
            }
            Pending::Settings(SettingsRequest::Preferences(_))
            | Pending::Data("settings-write", ..)
            | Pending::Option(_) => true,
            _ => false,
        }) {
            return true;
        }
        if retried || !self.product.ready || !self.retry_rejected_preferences() {
            return false;
        }
        self.quit_check = quit::Check::SavingPreferences {
            deadline,
            retried: true,
        };
        true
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
                if self.computers_closing() {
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
                if self.waiting_for_preferences() {
                    self.shutdown = Shutdown::Drafts(action);
                    return false;
                }
                self.quit_check = quit::Check::Idle;
                #[cfg(windows)]
                if let ExitAction::PrepareUpdate(installer) = action {
                    drop(std::mem::take(&mut self.ssh));
                    // Keep the UI closed to new work until this exact handoff
                    // completes. The core may already have stopped agents.
                    self.shutdown = Shutdown::PreparingUpdate(installer.prepare());
                    return false;
                }
                if let Some(backend) = &mut self.backend {
                    backend.request_shutdown();
                }
                action
            }
            #[cfg(windows)]
            Shutdown::PreparingUpdate(preparation) => {
                use std::sync::mpsc::TryRecvError;
                match preparation.try_recv() {
                    Ok(Ok(installer)) => {
                        if let Some(backend) = &mut self.backend {
                            backend.request_shutdown();
                        }
                        ExitAction::Update(installer)
                    }
                    Err(TryRecvError::Empty) => {
                        self.shutdown = Shutdown::PreparingUpdate(preparation);
                        return false;
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.shutdown =
                            Shutdown::Failed("Update preparation ended unexpectedly".into());
                        return false;
                    }
                    Ok(Err(error)) => {
                        self.shutdown = Shutdown::Failed(error);
                        return false;
                    }
                }
            }
            Shutdown::Backend(action) => action,
            Shutdown::FinalDrafts(action) => {
                self.flush_shutdown_drafts();
                if !self.shutdown_drafts_saved() || !self.finish_draft_shutdown() {
                    self.shutdown = Shutdown::FinalDrafts(action);
                    return false;
                }
                #[cfg(windows)]
                if browser::Browser::external_cleanup_pending() {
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
                let error = self.draft_error().map(str::to_owned);
                #[cfg(windows)]
                let error = error.or_else(|| self.closed_computer_error());
                if let Some(error) = error {
                    ui.text(error).w(480).selectable();
                    if ui.button(assets::t("common.retry")).clicked() {
                        self.retry_drafts();
                        #[cfg(windows)]
                        self.retry_closed_computers();
                    }
                }
            }
        });
        ui.request_repaint_after(std::time::Duration::from_millis(50));
        chrome::controls(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use tokio::sync::mpsc::UnboundedReceiver;

    fn connected() -> (Conversation, UnboundedReceiver<Command>) {
        let mut app = Conversation::default();
        let (backend, commands) = Backend::recording();
        app.backend = Some(backend);
        app.product.ready = true;
        app.product.connected = true;
        app.product.prefs = json!({"language":"en"});
        (app, commands)
    }

    #[cfg(windows)]
    #[test]
    fn update_preparation_blocks_new_work_and_another_quit_until_completion() {
        for disconnected in [false, true] {
            let (mut app, mut commands) = connected();
            let (tx, rx) = std::sync::mpsc::channel();
            app.shutdown = Shutdown::PreparingUpdate(rx);
            assert!(!app.poll_shutdown());
            assert!(app.shutting_down());
            app.request_shutdown();
            assert!(matches!(app.shutdown, Shutdown::PreparingUpdate(_)));
            app.fetch("app.checkUpdate", json!({}), "update");
            assert!(commands.try_recv().is_err() && !commands.is_closed());
            if !disconnected {
                assert!(tx.send(Err("stopped".into())).is_ok());
            }
            drop(tx);
            assert!(!app.poll_shutdown());
            assert!(matches!(&app.shutdown, Shutdown::Failed(error) if !error.is_empty()));
            assert!(!commands.is_closed());
            app.request_shutdown();
            assert!(!app.poll_shutdown());
            assert!(commands.is_closed());
            assert!(app.poll_shutdown());
        }
    }

    fn write(commands: &mut UnboundedReceiver<Command>) -> (u64, Value) {
        let Command::Rpc(id, "prefs.set", mut params) = commands.try_recv().unwrap() else {
            panic!("expected a preference write");
        };
        (id, params["prefs"].take())
    }

    #[test]
    fn shutdown_flushes_a_resize_and_waits_for_the_latest_preference_receipt() {
        let (mut app, mut commands) = connected();
        app.pane_pref("sidebarWidth", json!(280));
        assert!(commands.is_empty());
        app.request_shutdown();
        let (first, prefs) = write(&mut commands);
        assert_eq!(prefs["sidebarWidth"], 280);
        app.pref("language", json!("zh"));
        assert!(!app.poll_shutdown());
        assert!(!commands.is_closed() && commands.is_empty());
        app.receive_reply(first, json!({}));
        let (last, prefs) = write(&mut commands);
        assert_eq!(prefs, json!({"language":"zh","sidebarWidth":280}));
        assert!(!app.poll_shutdown());
        assert!(!commands.is_closed());
        app.receive_reply(last, json!({}));
        assert!(!app.poll_shutdown());
        assert!(commands.is_closed() && commands.is_empty());
        assert!(app.poll_shutdown());
    }

    #[test]
    fn shutdown_waits_for_the_preference_baseline_before_replacing_it() {
        let (mut app, mut commands) = connected();
        app.fetch("prefs.get", json!({}), "prefs");
        commands.try_recv().unwrap();
        app.fetch("prefs.get", json!({}), "prefs");
        let Command::Rpc(read, "prefs.get", _) = commands.try_recv().unwrap() else {
            panic!("expected a preference read");
        };
        app.pref("language", json!("zh"));
        app.request_shutdown();
        assert!(!app.poll_shutdown());
        assert!(!commands.is_closed() && commands.is_empty());
        app.receive_reply(read, json!({"prefs":{"language":"en","unknown":7}}));
        let (last, prefs) = write(&mut commands);
        assert_eq!(prefs, json!({"language":"zh","unknown":7}));
        assert!(!app.poll_shutdown());
        assert!(!commands.is_closed());
        app.receive_reply(last, json!({}));
        assert!(!app.poll_shutdown());
        assert!(
            commands.is_closed(),
            "a superseded read cannot hold shutdown"
        );
    }

    #[test]
    fn shutdown_retries_rejected_preferences_once_with_the_latest_edits() {
        for succeeds in [true, false] {
            let (mut app, mut commands) = connected();
            app.pref("language", json!("zh"));
            let (first, _) = write(&mut commands);
            app.pane_pref("sidebarWidth", json!(310));
            app.request_shutdown();
            app.reject_reply(first, "internal".into(), "write failed".into());
            assert!(!app.poll_shutdown());
            let (retry, prefs) = write(&mut commands);
            assert_eq!(prefs, json!({"language":"zh","sidebarWidth":310}));
            assert!(!app.poll_shutdown());
            assert!(!commands.is_closed() && commands.is_empty());
            if succeeds {
                app.receive_reply(retry, json!({}));
                assert!(app.status.is_empty());
            } else {
                app.reject_reply(retry, "internal".into(), "still failed".into());
                assert!(app.status.contains("still failed"));
            }
            assert!(!app.poll_shutdown());
            assert!(commands.is_closed() && commands.is_empty());
            assert!(app.poll_shutdown());
        }
    }

    #[test]
    fn shutdown_recovers_an_earlier_rejected_unread_change_after_another_status() {
        let (mut app, mut commands) = connected();
        app.pref("unreadCompleted", json!({"thread":true}));
        let revision = app.product.notices.begin_write().unwrap();
        app.queue_unread(revision);
        let (first, _) = write(&mut commands);
        app.reject_reply(first, "internal".into(), "write failed".into());
        app.status = "another operation".into();
        app.request_shutdown();
        assert!(!app.poll_shutdown());
        let (retry, prefs) = write(&mut commands);
        assert_eq!(prefs["unreadCompleted"]["thread"], true);
        app.receive_reply(retry, json!({}));
        assert!(!app.poll_shutdown());
        assert_eq!(app.status, "another operation");
        assert!(commands.is_closed() && commands.is_empty());
    }

    #[test]
    fn disconnected_or_stalled_preferences_cannot_hold_shutdown_forever() {
        for disconnected in [true, false] {
            let (mut app, mut commands) = connected();
            app.pref("language", json!("zh"));
            write(&mut commands);
            app.request_shutdown();
            assert!(!app.poll_shutdown());
            assert!(!commands.is_closed());
            if disconnected {
                app.update_model(Update::Disconnected("offline".into()));
            } else if let quit::Check::SavingPreferences { deadline, .. } = &mut app.quit_check {
                *deadline = Instant::now();
            }
            assert!(!app.poll_shutdown());
            assert!(commands.is_closed() && commands.is_empty());
            assert!(app.poll_shutdown());
        }
    }
}
