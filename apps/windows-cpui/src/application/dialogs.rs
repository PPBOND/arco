use super::{Conversation, Ui, assets, json};

impl Conversation {
    pub(crate) fn dialogs(&mut self, ui: &mut Ui<'_>) {
        #[cfg(windows)]
        self.project_location(ui);
        #[cfg(windows)]
        self.link_popups(ui);
        self.history_dialog(ui);
        self.changes_dialog(ui);
        self.reply_dialog(ui);
        self.auth_dialog(ui);
        self.confirm_dialog(ui);
        self.delivery_dialog(ui);
    }

    fn clear_auth_dialog(&mut self) {
        self.product.authentication.result = None;
        self.product.authentication.agent = None;
        self.product.authentication.request = None;
        self.product.authentication.shown = false;
    }

    fn auth_dialog(&mut self, ui: &mut Ui<'_>) {
        if self.product.authentication.result.is_some() && !self.product.authentication.shown {
            ui.open_dialog("agent-auth");
            self.product.authentication.shown = true;
        } else if self.product.authentication.shown && !ui.is_dialog_open("agent-auth") {
            self.clear_auth_dialog();
        }
        let Some(auth) = &self.product.authentication.result else {
            return;
        };
        let mut actions = (false, false, false);
        ui.dialog("agent-auth")
            .title(assets::t("native.signInTitle"))
            .w(crate::settings::DIALOG_WIDTH)
            .children(|ui| {
                if let Some(message) = &auth.message {
                    ui.text(message).muted().w_fill().selectable();
                }
                if let Some(code) = &auth.code {
                    Self::auth_code(ui, code);
                }
                actions = crate::settings::dialog_footer(ui, |ui| {
                    let close = ui
                        .button(crate::assets::t("common.close"))
                        .ghost()
                        .clicked();
                    let check = ui
                        .button(crate::assets::t("signin.check"))
                        .when(auth.url.is_some(), |button| button.outline())
                        .when(auth.url.is_none(), |button| button.primary())
                        .clicked();
                    let open = auth.url.is_some()
                        && ui
                            .button(crate::assets::t("open.browser"))
                            .primary()
                            .clicked();
                    (close, check, open)
                });
                if actions.0 {
                    ui.close_dialog("agent-auth");
                }
            });
        let (close, check, open) = actions;
        if open && let Some(url) = auth.url.clone() {
            self.open_link(&url);
        }
        if check {
            self.fetch("agents.refresh", json!({}), "agents");
        }
        if close {
            self.clear_auth_dialog();
        }
    }

    fn auth_code(ui: &mut Ui<'_>, code: &str) {
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(code)
                .mono()
                .text_size(24.)
                .font_semibold()
                .w_fill()
                .selectable();
            if ui
                .button(crate::assets::t("common.copy"))
                .outline()
                .small()
                .clicked()
            {
                ui.copy_text(code);
            }
        });
    }

    fn confirm_dialog(&mut self, ui: &mut Ui<'_>) {
        if self.product.dialogs.confirm != self.product.dialogs.confirm_shown {
            self.product.dialogs.confirm_shown = self.product.dialogs.confirm.clone();
            if self.product.dialogs.confirm.is_some() {
                ui.open_dialog("confirm-action");
            }
        } else if self.product.dialogs.confirm.is_some() && !ui.is_dialog_open("confirm-action") {
            self.cancel_confirmation();
        }
        let Some((method, params, label)) = &self.product.dialogs.confirm else {
            return;
        };
        let prefs = &self.product.prefs;
        let mut actions = (false, false);
        let dialog = ui
            .dialog("confirm-action")
            .title(label)
            .w(crate::settings::DIALOG_WIDTH);
        dialog.children(|ui| {
            let quit = *method == "quit" && params["work"].is_array();
            let zh = assets::language(prefs).starts_with("zh");
            if quit {
                crate::quit::details(ui, params, zh);
            }
            actions = crate::settings::dialog_footer(ui, |ui| {
                let cancel = ui
                    .button(assets::text(prefs, "common.cancel"))
                    .ghost()
                    .clicked();
                let confirm = ui
                    .button(if quit {
                        if zh { "仍要退出" } else { "Quit anyway" }.to_owned()
                    } else {
                        assets::text(prefs, "common.confirm")
                    })
                    .danger()
                    .clicked();
                (cancel, confirm)
            });
            if actions.0 || actions.1 {
                ui.close_dialog("confirm-action");
            }
        });
        if actions.0 {
            self.cancel_confirmation();
        }
        if actions.1
            && let Some((method, params, _)) = self.product.dialogs.confirm.take()
        {
            self.confirm_action(ui, method, params);
        }
    }

    fn confirm_action(&mut self, ui: &mut Ui<'_>, method: &'static str, params: serde_json::Value) {
        self.product.dialogs.confirm_shown = None;
        match method {
            "quit" => {
                self.request_shutdown();
                ui.waker().wake();
            }
            #[cfg(windows)]
            "native-update" => {
                // If work started while the dialog was open, show the stop-work warning first.
                if params["active"] == true || !self.native_has_work() {
                    self.prepare_native_update();
                } else {
                    ui.waker().wake();
                }
            }
            _ => self.action(method, params),
        }
    }

    fn delivery_dialog(&mut self, ui: &mut Ui<'_>) {
        let recovery = &self.product.recovery;
        if recovery.is_empty() {
            return;
        }
        ui.open_dialog("recover-send");
        ui.dialog("recover-send")
            .title(assets::t("native.deliveryUnknownTitle"))
            .w(crate::settings::DIALOG_WIDTH)
            .children(|ui| {
                ui.text(assets::t("native.deliveryUnknownBody"))
                    .muted()
                    .w_fill();
                let connected = self.product.connected;
                let (history, check) = crate::settings::dialog_footer(ui, |ui| {
                    let history = ui
                        .button(assets::t("native.deliveryHistory"))
                        .ghost()
                        .clicked();
                    let check = ui
                        .button(assets::t("native.deliveryCheck"))
                        .primary()
                        .disabled(!connected)
                        .clicked();
                    (history, check)
                });
                if !check && !history {
                    return;
                }
                let Some((thread, (method, params))) = self
                    .product
                    .recovery
                    .get_key_value(self.draft_owner())
                    .or_else(|| self.product.recovery.iter().next())
                else {
                    return;
                };
                let thread = thread.clone();
                if check && self.recover_send(thread.clone(), method, params.clone()) {
                    ui.close_dialog("recover-send");
                } else if history {
                    if let Some((_, old)) = self.product.recovery.remove(&thread)
                        && let Some(id) = old["clientMessageId"].as_str()
                    {
                        self.product.composer.review_receipts.remove(id);
                    }
                    self.mark_draft(&thread);
                    ui.close_dialog("recover-send");
                    if let Some(parent) = thread.strip_prefix(":child:") {
                        self.open(parent.to_owned());
                    } else if !thread.is_empty() {
                        self.open(thread);
                    } else {
                        ui.open_dialog("search");
                    }
                }
            });
    }
}
