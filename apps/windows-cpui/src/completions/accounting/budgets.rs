use super::*;
impl Conversation {
    pub(super) fn budget_fields(&mut self, ui: &mut Ui<'_>, zh: bool) {
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let tr = labels(zh);
        if let Some((agent, model)) = &self.product.usage_view.model {
            ui.text(format!(
                "{} · {agent} / {model}",
                tr("仅受管会话", "Managed conversations only")
            ))
            .font_medium()
            .text_sm()
            .w_fill();
        } else {
            if data["managed"] == false {
                ui.text(enrollment_note(zh)).text_size(12.).muted().w_fill();
            }
            ui.text(tr("会话预算", "Conversation budget"))
                .font_medium()
                .text_sm();
        }
        ui.text(tr("达到提醒值时通知你，预计超出预算时暂停发送。暂停值不是硬上限，运行中的任务仍会消耗。留空表示不限。","Warn at the threshold and pause new sends over budget. This is not a hard cap. Running work can still consume tokens. Leave blank for no limit.")).text_sm().muted().w_fill();
        let [warn, limit] = &mut self.product.continuity.policy_fields;
        ui.row().gap(8).w_fill().children(|ui| {
            for (field, label) in [
                (warn, if zh { "提醒值" } else { "Warn at" }),
                (limit, if zh { "暂停上限" } else { "Pause at" }),
            ] {
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.text(label).text_size(12.).muted();
                    if ui
                        .text_input(field)
                        .aria_label(label)
                        .placeholder("Tokens")
                        .w_fill()
                        .response()
                        .changed()
                    {
                        self.product.usage_view.invalid_budget = false;
                    }
                });
            }
        });
        if self.product.usage_view.invalid_budget {
            ui.text(tr("请输入非负整数", "Enter whole token amounts"))
                .text_sm()
                .w_fill();
        }
    }

    pub(super) fn budget_buttons(&mut self, ui: &mut Ui<'_>, zh: bool) -> (bool, bool) {
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let mut save = false;
        let mut reset = false;
        ui.row().w_fill().items_center().gap(6).children(|ui| {
            if (self.product.usage_view.model.is_some()
                || data["limit"].is_number()
                || data["warning"].is_number())
                && ui
                    .button(if zh { "重置周期" } else { "Reset period" })
                    .small()
                    .ghost()
                    .clicked()
            {
                self.product.usage_view.confirm_reset = true;
            }
            ui.spacer();
            if ui
                .button(if zh { "取消" } else { "Cancel" })
                .ghost()
                .small()
                .clicked()
            {
                self.product.usage_view.edit = false;
                self.product.usage_view.confirm_reset = false;
                self.product.usage_view.invalid_budget = false;
            }
            save = ui
                .button(if zh { "保存预算" } else { "Save budget" })
                .primary()
                .small()
                .clicked();
        });
        if self.product.usage_view.confirm_reset {
            ui.text(if zh {
                "开始新周期？未结算预留暂时保留，结算归入原周期。"
            } else {
                "Restart this period? Reservations stay until billed to their original period."
            })
            .text_sm()
            .w_fill();
            reset = ui
                .button(if zh { "确认重置" } else { "Confirm reset" })
                .small()
                .clicked();
        }
        (save, reset)
    }

    pub(super) fn budget_tabs(
        &mut self,
        ui: &mut Ui<'_>,
        zh: bool,
        has_models: bool,
        has_details: bool,
    ) {
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let tr = labels(zh);
        ui.row().w_fill().items_center().children(|ui| {
            if has_details
                && ui
                    .button(match (zh, self.product.usage_view.details) {
                        (true, false) => "查看明细",
                        (true, true) => "收起明细",
                        (false, false) => "Details",
                        _ => "Hide details",
                    })
                    .small()
                    .ghost()
                    .clicked()
            {
                self.product.usage_view.details = !self.product.usage_view.details;
                self.product.usage_view.models = false;
            }
            if has_models
                && ui
                    .button(tr("模型预算", "Model budgets"))
                    .ghost()
                    .small()
                    .clicked()
            {
                self.product.usage_view.models = !self.product.usage_view.models;
                self.product.usage_view.details = false;
            }
            ui.spacer();
            if ui
                .button(if zh { "设置预算" } else { "Set budget" })
                .small()
                .clicked()
            {
                self.product.usage_view.model = None;
                self.product.usage_view.models = false;
                self.product.usage_view.edit = true;
                self.product.usage_view.details = false;
                self.product.continuity.policy_fields = ["warning", "limit"].map(|key| {
                    data[key]
                        .as_u64()
                        .map(|n| n.to_string())
                        .unwrap_or_default()
                });
            }
        });
    }

    pub(super) fn model_totals(&self, ui: &mut Ui<'_>, zh: bool) {
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let tr = labels(zh);
        ui.text(tr(
            "仅受管会话 · 未登记会话不计入预算",
            "Managed conversations only · unregistered use is excluded",
        ))
        .font_medium()
        .text_sm()
        .w_fill();
        if let (Some(n), Some(total)) =
            (data["managedRoots"].as_u64(), data["visibleRoots"].as_u64())
        {
            ui.text(if zh {
                format!("受管 / 可见主会话  {n} / {total}")
            } else {
                format!("Managed / visible root threads  {n} / {total}")
            })
            .text_sm()
            .muted()
            .w_fill();
        }
    }

    pub(super) fn model_policies(&mut self, ui: &mut Ui<'_>, zh: bool) {
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let tr = labels(zh);
        let policies = data["policies"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let start = page_controls(
            ui,
            tr("模型预算", "Model budgets"),
            &mut self.product.usage_view.model_page,
            policies.len(),
            8,
            zh,
        );
        for p in policies.iter().skip(start).take(8) {
            let (Some(agent), Some(model)) = (p["agent"].as_str(), p["model"].as_str()) else {
                continue;
            };
            let spent = p["spent"].as_u64().unwrap_or(0);
            let summary = format!(
                "{} {}   ·   {} {}   ·   {} {}",
                tr("本期", "Used"),
                count(spent),
                tr("提醒", "Warn"),
                number(p["warning"].as_u64()),
                tr("暂停", "Pause"),
                number(p["limit"].as_u64())
            );
            if crate::chat::switch_row_link(
                ui,
                &format!("{agent} / {model}"),
                &summary,
                agent,
                true,
            ) {
                self.product.usage_view.model = Some((agent.to_owned(), model.to_owned()));
                self.product.usage_view.edit = true;
                self.product.continuity.policy_fields = ["warning", "limit"]
                    .map(|k| p[k].as_u64().map(|n| n.to_string()).unwrap_or_default());
            }

            if p["warning"].as_u64().is_some_and(|n| n > 0 && spent >= n) {
                ui.text(tr("已达到提醒值", "Warning threshold reached"))
                    .text_size(11.)
                    .text_color(assets::color(
                        &assets::current_palette()["warningForeground"],
                    ));
            }
        }
    }

    pub(super) fn save_budget(&mut self, reset: bool) {
        let parse = |s: &str| {
            if s.trim().is_empty() {
                Ok(None)
            } else {
                s.trim().parse::<u64>().map(Some)
            }
        };
        let [warn, limit] = &self.product.continuity.policy_fields;
        if let (Ok(warning), Ok(limit)) = (parse(warn), parse(limit)) {
            self.product.continuity.usage = None;
            self.product.usage_view.edit = false;
            self.product.usage_view.confirm_reset = false;
            self.product.usage_view.invalid_budget = false;
            let mut params =
                json!({"threadId":self.selected,"limit":limit,"warning":warning,"reset":reset});
            let method = if let Some((agent, model)) = self.product.usage_view.model.take() {
                params["agent"] = json!(agent);
                params["model"] = json!(model);
                "conversations.setModelBudget"
            } else {
                "conversations.setBudget"
            };
            self.rpc(
                method,
                params,
                crate::application::Pending::ConversationUsage(
                    self.selected.clone(),
                    self.generation,
                ),
            );
        } else {
            self.product.usage_view.invalid_budget = true;
        }
    }
}

#[test]
fn invalid_model_budget_stays_in_the_editor_without_reloading_thread_limits() {
    let mut app = Conversation::default();
    app.product.usage_view.edit = true;
    app.product.usage_view.model = Some(("codex".into(), "model".into()));
    app.product.continuity.policy_fields = ["bad".into(), "90000".into()];
    app.save_budget(false);
    let view = &app.product.usage_view;
    assert!(view.invalid_budget && view.edit && view.model.is_some());
    assert!(view.error.is_empty() && app.product.pending.is_empty());
    assert_eq!(app.product.continuity.policy_fields, ["bad", "90000"]);
}
