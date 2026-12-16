use super::*;
impl Conversation {
    pub(super) fn period_summary(&self, ui: &mut Ui<'_>, zh: bool) {
        let (thread, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let tr = labels(zh);
        if data["managed"] == false {
            ui.text(tr(
                "当前会话未受管。设置非零会话预算或首次切换后开始统计。",
                "Set a nonzero warning or limit, or switch models to enroll this thread.",
            ))
            .text_sm()
            .muted()
            .w_fill();
        }
        let amount = data["exposure"].as_u64().unwrap_or(0);
        let limit = data["limit"].as_u64().filter(|v| *v > 0);
        let estimate = data["estimated"].as_u64().unwrap_or_default();
        let reserved = data["reserved"].as_u64().unwrap_or_default();
        let native = self.product.usage.total.as_ref();
        let measured = &data["measured"];
        let native_only = limit.is_none()
            && data["warning"].is_null()
            && data["conversationId"]
                .as_str()
                .is_none_or(|id| id == thread)
            && amount == 0
            && measured["input"].is_null()
            && measured["output"].is_null()
            && native.is_some();
        let input = if native_only {
            native.and_then(|u| u.input)
        } else {
            measured["input"].as_u64()
        };
        let output = if native_only {
            native.and_then(|u| u.output)
        } else {
            measured["output"].as_u64()
        };
        let display = if native_only {
            input.unwrap_or(0).saturating_add(output.unwrap_or(0))
        } else {
            amount
        };
        self.period_card(ui, zh, display, limit, native_only);
        self.token_totals(ui, zh, input, output);
        self.estimate_hint(ui, zh, native_only, estimate, reserved, amount);
    }

    pub(super) fn period_card(
        &self,
        ui: &mut Ui<'_>,
        zh: bool,
        display: u64,
        limit: Option<u64>,
        native_only: bool,
    ) {
        let tr = labels(zh);
        let tint = ui.theme().foreground.alpha(0.045);
        ui.column()
            .w_fill()
            .rounded(12)
            .bg(tint)
            .p(12)
            .gap(7)
            .children(|ui| {
                ui.row().w_fill().items_center().children(|ui| {
                    ui.text(if native_only {
                        tr("智能体累计", "Agent total")
                    } else {
                        tr("本期用量", "This period")
                    })
                    .text_sm()
                    .muted();
                    ui.spacer();
                    let cap = match limit {
                        Some(n) => format!("{} {}", tr("暂停值", "Pause at"), count(n)),
                        None => tr("未设上限", "No limit").to_owned(),
                    };
                    ui.text(cap).text_sm().muted();
                });
                ui.row().w_fill().items_center().gap(5).children(|ui| {
                    ui.text(count(display)).font_medium().text_size(25.);
                    ui.text("Tokens").text_sm().muted();
                    if let Some(max) = limit {
                        ui.spacer();
                        ui.text(format!("{:.0}%", display as f64 * 100. / max as f64))
                            .font_medium()
                            .text_sm();
                    }
                });
                if let Some(max) = limit {
                    ui.progress((display as f64 / max as f64).min(1.)).w_fill();
                }
            });
    }

    pub(super) fn token_totals(
        &self,
        ui: &mut Ui<'_>,
        zh: bool,
        input: Option<u64>,
        output: Option<u64>,
    ) {
        let tr = labels(zh);
        if input.is_some() || output.is_some() {
            ui.row().w_fill().gap(8).children(|ui| {
                for (label, n, color) in [
                    (
                        tr("累计输入", "Total input"),
                        input,
                        cpui::Color::hex(0x4788df),
                    ),
                    (
                        tr("累计输出", "Total output"),
                        output,
                        cpui::Color::hex(0x18a58c),
                    ),
                ] {
                    ui.column().gap(4).w_fill().p(4).children(|ui| {
                        ui.row().items_center().gap(6).children(|ui| {
                            ui.column().w(7).h(7).rounded(4).bg(color).children(|_| {});
                            ui.text(label).text_sm().muted();
                        });
                        ui.text(number(n)).text_size(16.).font_medium();
                    });
                }
            });
        }
    }

    pub(super) fn estimate_hint(
        &self,
        ui: &mut Ui<'_>,
        zh: bool,
        native_only: bool,
        estimate: u64,
        reserved: u64,
        amount: u64,
    ) {
        if native_only {
            ui.text(if zh {
                "当前智能体报告的累计值，不计入新设预算。"
            } else {
                "Current agent totals are outside a newly set budget."
            })
            .muted()
            .text_sm()
            .w_fill();
        } else if estimate.saturating_add(reserved) > 0 {
            let text = if zh {
                format!(
                    "历次估算 {} · 当前预留 {}",
                    count(estimate),
                    count(reserved)
                )
            } else {
                format!(
                    "Lifetime estimates {} · Active reserves {}",
                    count(estimate),
                    count(reserved)
                )
            };
            ui.text(text).text_sm().muted().w_fill();
        } else if amount == 0 {
            ui.text(if zh {
                "暂无用量记录。设置预算后可跟踪本会话的消耗。"
            } else {
                "No usage recorded yet. Set a budget to track this conversation."
            })
            .text_sm()
            .muted()
            .w_fill();
        }
        ui.separator();
        self.context_warning(ui, zh);
    }
    fn context_warning(&self, ui: &mut Ui<'_>, zh: bool) {
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let tr = labels(zh);
        if data["contextUnknown"] == true {
            ui.text(tr(
                "上下文大小未知，预留可能偏低。",
                "Unknown context size. Reservations may be low.",
            ))
            .text_sm()
            .muted()
            .w_fill();
        }
    }
}
