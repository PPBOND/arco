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
        self.delivery_dialog(ui);
        self.confirm_dialog(ui);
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
            } else if *method == "threads.setDeleted"
                && let Some(id) = params["threadId"].as_str()
            {
                ui.text(id).text_sm().muted().w_fill().selectable();
                if let Some(cwd) = self
                    .catalog
                    .iter()
                    .find(|thread| thread.id == id)
                    .and_then(|thread| thread.cwd.as_deref())
                {
                    ui.text(cwd).text_sm().muted().w_fill().selectable();
                }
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
            "threads.steerQueued" if params["stopAndSend"] == true => {
                let mut params = params;
                if params
                    .as_object_mut()
                    .and_then(|obj| obj.remove("confirmationContext"))
                    == Some(json!([self.generation, self.timeline.last_end]))
                    && params["threadId"] == self.selected
                    && self.can_stop_and_send()
                    && self
                        .product
                        .queue
                        .iter()
                        .any(|entry| params["queueId"] == entry.id)
                {
                    self.action(method, params);
                }
            }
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
        let key = (crate::instance::scope(), "recover-send");
        let recovery = &self.product.recovery;
        if recovery.is_empty() {
            self.product.dialogs.recovery_shown = false;
            ui.close_dialog(key);
            return;
        }
        if !self.product.dialogs.recovery_shown {
            self.product.dialogs.recovery_shown = true;
            ui.open_dialog(key);
        }
        ui.dialog(key)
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
                    ui.close_dialog(key);
                } else if history {
                    if let Some((_, old)) = self.product.recovery.remove(&thread)
                        && let Some(id) = old["clientMessageId"].as_str()
                    {
                        self.product.composer.review_receipts.remove(id);
                    }
                    self.mark_draft(&thread);
                    ui.close_dialog(key);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::Pending;
    use crate::backend::{Backend, Command};
    use crate::test_driver::Driver;
    use cpui::{App, Key, accesskit::Role};

    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }

    fn submissions(
        commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>,
    ) -> Vec<(u64, &'static str, serde_json::Value)> {
        std::iter::from_fn(|| commands.try_recv().ok())
            .filter_map(|command| match command {
                Command::Rpc(id, method, params)
                    if matches!(
                        method,
                        "threads.send" | "threads.start" | "conversations.submit"
                    ) =>
                {
                    Some((id, method, params))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn devices_keep_their_own_delivery_dialog_dismissals_and_receipts() {
        struct Devices([Conversation; 2], usize);
        impl App for Devices {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let at = self.1;
                crate::instance::within(at as u64, || {
                    ui.key(("computer", at), |ui| self.0[at].render(ui));
                });
            }
        }
        let views = std::array::from_fn(|at| {
            let mut app = crate::render_tests::conversation_fixture();
            app.product.recovery.insert(
                app.selected.clone(),
                (
                    "threads.send",
                    json!({"clientMessageId":format!("receipt-{at}")}),
                ),
            );
            app
        });
        let mut d = Driver::with_size(Devices(views, 0), 1040., 800.);
        for at in [0, 1] {
            d.app.1 = at;
            for _ in 0..3 {
                d.frame();
            }
            assert_eq!(
                d.last(Role::Dialog).label(),
                Some(assets::t("native.deliveryUnknownTitle"))
            );
            d.key(Key::Escape);
            d.frame();
        }
        d.app.1 = 0;
        for _ in 0..3 {
            d.frame();
        }
        assert!(
            !d.nodes()
                .iter()
                .any(|(_, node)| node.role() == Role::Dialog)
        );
        d.click(Role::Button, assets::t("native.deliveryUnknownTitle"));
        d.app.1 = 1;
        for _ in 0..3 {
            d.frame();
        }
        assert!(
            !d.nodes()
                .iter()
                .any(|(_, node)| node.role() == Role::Dialog)
        );
        for (at, app) in d.app.0.iter().enumerate() {
            assert_eq!(
                app.product.recovery[&app.selected].1["clientMessageId"],
                format!("receipt-{at}")
            );
        }
    }

    #[test]
    fn uncertain_delivery_can_stay_hidden_and_reopen_without_losing_its_receipt() {
        for scrim in [false, true] {
            let mut app = crate::render_tests::conversation_fixture();
            let (backend, mut commands) = Backend::recording();
            app.backend = Some(backend);
            app.product.connected = true;
            let thread = app.selected.clone();
            app.drafts.insert(thread.clone(), "Keep this draft".into());
            app.send_draft();
            let original = submissions(&mut commands);
            assert_eq!(original.len(), 1, "{original:?}");
            let (send_id, method, sent) = &original[0];
            assert_eq!(*method, "threads.send");
            app.reject_reply(*send_id, "delivery_unknown".into(), "Offline".into());
            app.product.connected = false;
            let receipt = app.product.recovery[&thread].1.clone();
            assert_eq!(&receipt, sent);
            let mut d = Driver::with_size(Page(app), 1040., 800.);
            for _ in 0..3 {
                d.frame();
            }
            assert_eq!(
                d.last(Role::Dialog).label(),
                Some(assets::t("native.deliveryUnknownTitle"))
            );
            assert!(
                d.node(Role::Button, assets::t("native.deliveryCheck"))
                    .is_disabled()
            );
            if scrim {
                d.click_at((2., 400.));
            } else {
                d.key(Key::Escape);
            }
            for _ in 0..4 {
                d.frame();
            }
            assert!(
                !d.nodes()
                    .iter()
                    .any(|(_, node)| node.role() == Role::Dialog)
            );
            assert_eq!(d.app.0.product.recovery[&thread].1, receipt);
            assert_eq!(d.app.0.drafts[&thread], "Keep this draft");
            assert!(!d.app.0.product.pending.values().any(|pending| {
                matches!(pending, Pending::Sent { .. } | Pending::Action { .. })
            }));
            assert!(!d.app.0.product.pending_sends.contains(&thread));
            assert!(submissions(&mut commands).is_empty());
            d.app.0.product.connected = true;
            d.app.0.send_draft();
            d.click(Role::Button, assets::t("native.deliveryUnknownTitle"));
            d.frame();
            assert_eq!(d.app.0.product.recovery[&thread].1, receipt);
            assert!(!d.app.0.product.pending.values().any(|pending| {
                matches!(pending, Pending::Sent { .. } | Pending::Action { .. })
            }));
            assert!(!d.app.0.product.pending_sends.contains(&thread));
            assert!(submissions(&mut commands).is_empty());
            d.click(Role::Button, assets::t("native.deliveryCheck"));
            let queries = submissions(&mut commands);
            assert_eq!(queries.len(), 1, "{queries:?}");
            let (id, query_method, query_params) = &queries[0];
            let mut expected = receipt.clone();
            expected["recoverOnly"] = json!(true);
            assert_eq!(query_method, method);
            assert_eq!(query_params, &expected);
            let Pending::Sent {
                thread: owner,
                method: pending_method,
                params,
                ..
            } = &d.app.0.product.pending[id]
            else {
                panic!("expected a receipt query");
            };
            assert_eq!(owner, &thread);
            assert_eq!(pending_method, method);
            assert_eq!(params, query_params);
            assert_eq!(params["clientMessageId"], receipt["clientMessageId"]);
            assert_eq!(
                d.app
                    .0
                    .product
                    .pending
                    .values()
                    .filter(|pending| { matches!(pending, Pending::Sent { .. }) })
                    .count(),
                1
            );
            assert!(
                !d.app
                    .0
                    .product
                    .pending
                    .values()
                    .any(|pending| { matches!(pending, Pending::Action { .. }) })
            );
        }
    }
}
