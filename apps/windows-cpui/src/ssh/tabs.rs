use super::*;

impl Terminals {
    pub(crate) fn poll(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            let (id, result) = match event {
                Event::Connected(id, result) => (id, result),
                other => {
                    self.picker_event(other);
                    continue;
                }
            };
            if let Some(at) = self.tabs.iter().position(|tab| tab.id == id) {
                let tab = &mut self.tabs[at];
                match result {
                    Ok((session, login)) => {
                        tab.session = Some(session);
                        tab.return_to = None;
                        tab.focus_on_show = true;
                        self.picker.book.remember(&tab.title, login);
                        self.host_rows = None;
                        self.preferences.extend(self.picker.book.patch());
                        if self.pending == Some(id) {
                            self.picker.open = false;
                        }
                    }
                    Err(error) => {
                        tab.exited = Some(1);
                        self.picker.error = error;
                        if self.pending == Some(id) {
                            self.picker.form = Some(tab.title.clone());
                            self.picker.open = self.open && self.selected == at;
                            self.picker.focus = true;
                            self.close_tab(at);
                        }
                    }
                }
            }
            if self.pending == Some(id) {
                self.pending = None;
            }
            // An unowned late Session drops here and terminates its own Job.
        }
        for tab in &mut self.tabs {
            if let Some(session) = &tab.session {
                tab.exited = session.exit_code();
            }
        }
    }

    pub(super) fn request_close(&mut self, ui: &mut Ui<'_>, id: u64) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == id) else {
            return;
        };
        if tab
            .session
            .as_ref()
            .is_some_and(|session| session.exit_code().is_none())
        {
            self.confirm_close = Some(id);
            self.menu_open = false;
            self.host_menu_open = false;
            ui.open_dialog("ssh-disconnect");
        } else {
            self.finish_close(id);
        }
    }

    pub(super) fn close_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some(id) = self.confirm_close else { return };
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == id) else {
            self.confirm_close = None;
            ui.close_dialog("ssh-disconnect");
            return;
        };
        if !ui.is_dialog_open("ssh-disconnect") {
            self.confirm_close = None;
            return;
        }
        let title = format!("{} · {}", assets::t("ssh.close"), tab.label());
        ui.dialog("ssh-disconnect")
            .title(title)
            .w(crate::settings::DIALOG_WIDTH)
            .children(|ui| {
                let (cancel, disconnect) = crate::settings::dialog_footer(ui, |ui| {
                    let cancel = ui.button(assets::t("common.cancel")).ghost().clicked();
                    let disconnect = ui.button(assets::t("ssh.disconnect")).danger().clicked();
                    (cancel, disconnect)
                });
                if cancel || disconnect {
                    self.confirm_close = None;
                    ui.close_dialog("ssh-disconnect");
                    if disconnect {
                        self.finish_close(id);
                    }
                }
            });
    }

    pub(super) fn finish_close(&mut self, id: u64) {
        let Some(at) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        if self.pending == Some(id) {
            self.pending = None;
            self.picker.open = false;
        }
        self.close_tab(at);
        if self.tabs.is_empty() {
            self.focus_footer = true;
            self.menu_open = false;
            self.host_menu_open = false;
            self.open = false;
            self.picker.open = false;
        }
    }

    pub(super) fn close_tab(&mut self, at: usize) {
        let replaced = self.selected == at;
        let selected = if replaced {
            self.tabs[at].return_to
        } else {
            self.tabs.get(self.selected).map(|tab| tab.id)
        };
        self.tabs.remove(at);
        self.selected = selected
            .and_then(|id| self.tabs.iter().position(|tab| tab.id == id))
            .unwrap_or_else(|| at.min(self.tabs.len().saturating_sub(1)));
        if replaced && let Some(tab) = self.tabs.get_mut(self.selected) {
            tab.focus_on_show = true;
        }
    }

    pub fn live_titles(&self) -> impl Iterator<Item = &str> {
        self.tabs
            .iter()
            .filter(|tab| {
                tab.exited.is_none()
                    && (self.pending == Some(tab.id)
                        || tab
                            .session
                            .as_ref()
                            .is_some_and(|session| session.exit_code().is_none()))
            })
            .map(|tab| tab.title.as_str())
    }

    pub fn has_sessions(&self) -> bool {
        self.live_titles().next().is_some()
    }

    pub(super) fn show(&mut self, ui: &mut Ui<'_>, prefs: &serde_json::Value) {
        let bg = picker::terminal_background(prefs);
        self.background = bg;
        let show_list =
            self.tabs.len() > 1 && prefs["sshSessionList"] != false && ui.available_width() >= 544.;
        ui.column()
            .w_fill()
            .h(self.shown_height)
            .bg(Color::hex(bg))
            .gap(0)
            .children(|ui| {
                // The original's top border and header rule, inside the header's 32 px.
                let border = ui.theme().border;
                ui.column().w_fill().h(1).bg(border).children(|_| {});
                let header = self.header(ui, prefs);
                ui.column()
                    .w_fill()
                    .h(1)
                    .bg(border.alpha(0.6))
                    .children(|_| {});
                ui.row().fill().gap(0).children(|ui| {
                    if let Some(tab) = self.tabs.get_mut(self.selected) {
                        let terminal_height = (self.shown_height - HEADER - INSET * 2.).max(18.);
                        ui.column().fill().gap(0).children(|ui| {
                            let width = ui.available_width();
                            ui.column().fill().p(INSET).gap(0).children(|ui| {
                                ui.key(("ssh-terminal", tab.id), |ui| {
                                    grid(
                                        ui,
                                        tab,
                                        bg,
                                        &mut self.focused,
                                        header.as_ref(),
                                        terminal_height,
                                    )
                                });
                            });
                            if !tab.error.is_empty() {
                                error_pill(ui, &tab.error, width);
                            } else if let Some(error) = &tab.resize_error {
                                error_pill(ui, error, width);
                            }
                        });
                    } else {
                        self.connection_prompt(ui, prefs);
                    }
                    if show_list {
                        let border = ui.theme().border.alpha(0.6);
                        ui.column().w(1).h_fill().bg(border).children(|_| {});
                        self.session_list(ui);
                    }
                });
            });
    }

    fn connection_prompt(&mut self, ui: &mut Ui<'_>, prefs: &serde_json::Value) {
        ui.column().fill().center().px(16).children(|ui| {
            let mut theme = ui.theme();
            theme.control_height_sm = 28.;
            theme.font_size_sm = 14.;
            let clicked = ui.with_theme(theme, |ui| {
                let ink = ui.theme().foreground;
                let icon = assets::icon_color_at(ui, "plus", false, ink, 14.);
                ui.button(assets::t("ssh.newConnection"))
                    .icon(&icon)
                    .icon_size(14.)
                    .outline()
                    .small()
                    .clicked()
            });
            if clicked {
                self.open_picker(ui, prefs);
            }
        });
    }
}
