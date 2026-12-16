use super::*;

impl Terminals {
    pub(super) fn picker_error(&self, ui: &mut Ui<'_>) {
        if !self.picker.error.is_empty() {
            let error = assets::color(&assets::current_palette()["error"]);
            ui.row()
                .w_fill()
                .h(28)
                .px(14)
                .items_center()
                .bg(error.alpha(0.05))
                .children(|ui| {
                    ui.text(&self.picker.error)
                        .text_sm()
                        .text_color(error)
                        .truncate()
                        .w_fill()
                        .tooltip(&self.picker.error);
                });
        }
    }

    pub(super) fn login_form(&mut self, ui: &mut Ui<'_>, target: String, busy: bool) {
        ui.column().w_fill().gap(0).disabled(busy).children(|ui| {
            self.login_header(ui, &target);
            let mut submit = false;
            ui.column().w_fill().px(14).py(12).gap(10).children(|ui| {
                let lock = self.auth_selector(ui);
                if self.password_auth {
                    submit = self.password_field(ui, &target, &lock);
                } else {
                    self.key_field(ui);
                }
            });
            self.picker_error(ui);
            submit |= self.connect_button(ui, busy);
            if submit && !busy {
                let login = if self.password_auth {
                    Login::Password(self.remember)
                } else {
                    Login::Key((!self.identity.is_empty()).then(|| self.identity.clone()))
                };
                let password = Some(std::mem::take(&mut self.password))
                    .filter(|text| !text.is_empty() && self.password_auth);
                self.start(ui, target, login, password);
            }
        });
    }

    fn login_header(&mut self, ui: &mut Ui<'_>, target: &str) {
        ui.row()
            .w_fill()
            .h(44)
            .px(6)
            .gap(8)
            .items_center()
            .children(|ui| {
                if header_button(ui, "arrow-left", assets::t("ssh.backToHosts")) {
                    self.picker.form = None;
                    self.password.clear();
                    self.picker.error.clear();
                    self.picker.focus = true;
                }
                let icon = assets::icon(ui, "server", false);
                ui.image(&icon).size(14, 14);
                ui.text(target).mono().text_size(13.).truncate().w_fill();
                ui.text("Esc").text_sm().muted();
            });
        ui.separator();
    }

    fn auth_selector(&mut self, ui: &mut Ui<'_>) -> cpui::Bitmap {
        let before = self.password_auth;
        let key = assets::icon_color_at(ui, "key-round", false, ui.theme().muted_foreground, 14.);
        let lock = assets::icon_color_at(
            ui,
            "rectangle-ellipsis",
            false,
            ui.theme().muted_foreground,
            14.,
        );
        let mut theme = ui.theme();
        theme.font_size = 12.;
        ui.with_theme(theme, |ui| {
            ui.segmented(&mut self.password_auth)
                .w_fill()
                .aria_label(assets::t("ssh.authentication"))
                .children(|group| {
                    group.item(false, assets::t("ssh.privateKey")).icon(&key);
                    group.item(true, assets::t("ssh.password")).icon(&lock);
                });
        });
        if before != self.password_auth {
            self.password.clear();
            self.picker.focus = true;
        }
        lock
    }

    fn password_field(&mut self, ui: &mut Ui<'_>, target: &str, lock: &cpui::Bitmap) -> bool {
        let mut submit = false;
        let saved = self.remember
            && self.picker.book.login(target) == Some(&Login::Password(true))
            && self.password.is_empty();
        let border = ui.theme().border_strong;
        ui.row()
            .w_fill()
            .h(36)
            .px(10)
            .gap(8)
            .border(1, border)
            .rounded(8)
            .items_center()
            .children(|ui| {
                ui.image(lock).size(14, 14);
                let response = ui
                    .text_input(&mut self.password)
                    .unframed()
                    .password()
                    .max_length(1023)
                    .w_fill()
                    .placeholder(if saved {
                        "••••••••"
                    } else {
                        assets::t("ssh.password")
                    })
                    .response();
                if std::mem::take(&mut self.picker.focus) {
                    ui.focus(&response);
                }
                submit = response.submitted();
                if saved {
                    ui.text(assets::t("ssh.savedPassword"))
                        .text_size(11.)
                        .muted();
                }
                ui.column().w(1).h(16).bg(border).children(|_| {});
                ui.text(assets::t("ssh.rememberPassword")).text_sm();
                ui.switch(&mut self.remember, "")
                    .size(32, 16)
                    .aria_label(assets::t("ssh.rememberPassword"));
            });
        submit
    }

    fn key_field(&mut self, ui: &mut Ui<'_>) {
        let border = ui.theme().border_strong;
        ui.row()
            .w_fill()
            .h(36)
            .px(10)
            .border(1, border)
            .rounded(8)
            .gap(6)
            .items_center()
            .children(|ui| {
                let icon =
                    assets::icon_color_at(ui, "file-key", false, ui.theme().muted_foreground, 14.);
                ui.image(&icon).size(14, 14);
                let label = if self.identity.is_empty() {
                    assets::t("ssh.defaultIdentity")
                } else {
                    self.identity.rsplit(['/', '\\']).next().unwrap_or("")
                };
                ui.text(label)
                    .text_sm()
                    .mono()
                    .truncate()
                    .w_fill()
                    .tooltip(&self.identity);
                if !self.identity.is_empty()
                    && header_button(ui, "x", assets::t("ssh.clearIdentity"))
                {
                    self.identity.clear();
                }
                if ui
                    .button(assets::t("ssh.chooseIdentity"))
                    .small()
                    .ghost()
                    .clicked()
                {
                    self.picker.native_pending = true;
                    let epoch = self.picker.epoch;
                    let tx = self.tx.clone();
                    let waker = ui.waker();
                    std::thread::spawn(move || {
                        let identity = rfd::FileDialog::new()
                            .pick_file()
                            .map(|path| path.to_string_lossy().into_owned());
                        let _ = tx.send(Event::Identity(epoch, identity));
                        waker.wake();
                    });
                }
            });
    }

    fn connect_button(&mut self, ui: &mut Ui<'_>, busy: bool) -> bool {
        let mut submit = false;
        ui.separator();
        ui.row()
            .w_fill()
            .px(14)
            .py(8)
            .items_center()
            .children(|ui| {
                ui.spacer();
                let icon = assets::icon_color_at(
                    ui,
                    "corner-down-left",
                    false,
                    ui.theme().accent_foreground,
                    16.,
                );
                let mut theme = ui.theme();
                theme.control_height_sm = 28.;
                theme.font_size_sm = 14.;
                let response = ui.with_theme(theme, |ui| {
                    ui.button(assets::t(if busy {
                        "ssh.connecting"
                    } else {
                        "ssh.connect"
                    }))
                    .small()
                    .primary()
                    .icon_end(&icon)
                    .icon_size(16.)
                    .disabled(self.tabs.len() >= 8)
                    .response()
                });
                if !self.password_auth && std::mem::take(&mut self.picker.focus) {
                    ui.focus(&response);
                }
                submit |= response.clicked();
            });
        submit
    }
}

pub(crate) fn terminal_background(prefs: &serde_json::Value) -> u32 {
    crate::appearance::ssh_background(prefs)
}
