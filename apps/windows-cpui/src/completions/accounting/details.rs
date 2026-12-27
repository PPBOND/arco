use super::*;
use crate::application::SuggestionsRequest;
impl Conversation {
    pub(super) fn close_estimate(&mut self, ui: &mut Ui<'_>, zh: bool) -> bool {
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let tr = labels(zh);
        if let (Some(seq), Some(cost)) =
            (data["closable"][0].as_i64(), data["closable"][1].as_u64())
        {
            if self.product.usage_view.confirm_close == Some(seq) {
                ui.text(tr("仅释放本地未计量估算。服务商仍可能计费，迟到的实际用量仍会入账。","This releases only the local estimate. The provider may still bill you and late usage still counts.")).text_sm().w_fill();
                if ui
                    .button(tr("确认释放估算", "Release estimate"))
                    .small()
                    .clicked()
                {
                    self.product.usage_view.confirm_close = None;
                    self.product.continuity.usage = None;
                    self.rpc("conversations.closeEstimate",json!({"threadId":self.selected,"seq":seq,"expected":cost,"confirmed":true}),crate::application::Pending::ConversationUsage(self.selected.clone(),self.generation));
                    return true;
                }
            } else if ui
                .button(format!(
                    "{} #{seq} · {}",
                    tr("复核未计量估算", "Review unmeasured charge"),
                    count(cost)
                ))
                .small()
                .ghost()
                .clicked()
            {
                self.product.usage_view.confirm_close = Some(seq);
            }
        }
        false
    }

    pub(super) fn lifetime_totals(&mut self, ui: &mut Ui<'_>, zh: bool) {
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let tr = labels(zh);
        ui.text(tr("累计明细", "Lifetime details"))
            .text_sm()
            .font_medium();
        for (key, label) in [
            ("partial", tr("计量不完整的轮次", "Partial turns")),
            ("sideEstimated", tr("侧问估算", "Side estimates")),
            ("carried", tr("上期未结算", "Pending from prior period")),
        ] {
            if let Some(n) = data[key].as_u64().filter(|n| *n > 0) {
                ui.text(format!("{label}  {}", count(n))).text_sm().w_fill();
            }
        }
        if let Some(n) = data["gaps"].as_u64().filter(|n| *n > 0) {
            ui.text(format!(
                "{} {} · {} / {}",
                tr(
                    "未归属轮次（输入 / 输出）",
                    "Unallocated turns (input / output)"
                ),
                n,
                number(data["unallocated"]["input"].as_u64()),
                number(data["unallocated"]["output"].as_u64())
            ))
            .text_sm()
            .w_fill();
        }
        if let Some(models) = data["models"].as_object() {
            let start = page_controls(
                ui,
                tr("累计用量", "Model totals"),
                &mut self.product.usage_view.totals_page,
                models.len(),
                8,
                zh,
            );
            for (model, totals) in models.iter().skip(start).take(8) {
                ui.text(format!(
                    "{} · {} {} · {} {}",
                    model,
                    tr("输入", "Input"),
                    number(totals["input"].as_u64()),
                    tr("输出", "Output"),
                    number(totals["output"].as_u64())
                ))
                .text_sm()
                .truncate()
                .w_fill();
            }
        }
    }

    pub(super) fn segment_page(&mut self, ui: &mut Ui<'_>, zh: bool) -> Option<(Value, Value)> {
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let tr = labels(zh);
        let mut page = None;
        let segments = data["segments"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let start = page_controls(
            ui,
            tr("历史会话", "History"),
            &mut self.product.usage_view.segment_page,
            segments.len(),
            6,
            zh,
        );
        for segment in segments.iter().skip(start).take(6) {
            let Some(id) = segment["threadId"].as_str() else {
                continue;
            };
            let label = format!(
                "#{} · {} · {}",
                segment["seq"],
                id.split(':').next().unwrap_or(id),
                segment["model"].as_str().unwrap_or("?")
            );
            if ui.button(&label).small().ghost().clicked() {
                page = Some((segment["seq"].clone(), Value::Null));
            }
        }
        page
    }

    pub(super) fn history_page(
        &mut self,
        ui: &mut Ui<'_>,
        zh: bool,
    ) -> (Option<String>, Option<(Value, Value)>) {
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let tr = labels(zh);
        let mut page = None;
        let mut open = None;
        let history = &data["page"];
        if let Some(id) = history["threadId"].as_str() {
            if ui
                .button(tr("打开原生会话", "Open native thread"))
                .small()
                .clicked()
            {
                open = Some(id.to_owned());
            }
            if history["before"].is_number()
                && ui
                    .button(tr("更早的消息", "Earlier messages"))
                    .small()
                    .clicked()
            {
                page = Some((history["segment"].clone(), history["before"].clone()));
            }
            let rows = history["rows"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let start = page_controls(
                ui,
                tr("历史原文", "Messages"),
                &mut self.product.usage_view.history_page,
                rows.len(),
                4,
                zh,
            );
            for row in rows.iter().skip(start).take(4) {
                ui.text(row["role"].as_str().unwrap_or(""))
                    .text_sm()
                    .muted();
                ui.text(row["text"].as_str().unwrap_or(""))
                    .text_sm()
                    .w_fill()
                    .selectable();
            }
        }
        (open, page)
    }

    pub(super) fn turn_page(&mut self, ui: &mut Ui<'_>, zh: bool) {
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let tr = labels(zh);
        if data["turns"]
            .as_array()
            .is_some_and(|turns| !turns.is_empty())
        {
            ui.text(if zh {
                "输入 / 缓存 / 输出 / 推理"
            } else {
                "Input / cached / output / reasoning"
            })
            .text_sm()
            .muted();
        }
        let turns = data["turns"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let start = page_controls(
            ui,
            tr("轮次", "Turns"),
            &mut self.product.usage_view.turn_page,
            turns.len(),
            8,
            zh,
        );
        for turn in turns.iter().skip(start).take(8) {
            let amounts = ["input", "cached", "output", "reasoning"].map(|k| {
                turn[k]
                    .as_u64()
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "—".into())
            });
            let source = match turn["source"].as_str().unwrap_or("") {
                "nativeCumulativeDelta" => tr("累计差值", "Cumulative delta"),
                "providerModelDelta" => tr("分模型差值", "Model delta"),
                "partialMainLoop" => tr("仅主会话", "Main loop only"),
                "nativeTurn" => tr("原生单轮", "Native turn"),
                _ => tr("不完整", "Partial"),
            };
            ui.text(format!(
                "{} · {} · {}",
                turn["model"].as_str().unwrap_or("?"),
                source,
                amounts.join(" / ")
            ))
            .text_sm()
            .w_fill();
        }
    }

    pub(super) fn usage_details(&mut self, ui: &mut Ui<'_>, zh: bool) {
        let mut open = None;
        let mut page = None;
        ui.column().w_fill().gap(6).children(|ui| {
            self.lifetime_totals(ui, zh);
            let selected = self.segment_page(ui, zh);
            let (target, earlier) = self.history_page(ui, zh);
            open = target;
            page = earlier.or(selected);
            self.turn_page(ui, zh);
        });
        if let Some((segment, before)) = page {
            self.discard_usage_page();
            self.product.usage_view.history_page = 0;
            self.rpc(
                "conversations.page",
                json!({"threadId":self.selected,"segment":segment,"before":before}),
                crate::application::Pending::Suggestions(SuggestionsRequest::ConversationPage(
                    self.selected.clone(),
                    self.generation,
                )),
            );
        }
        if let Some(id) = open {
            ui.close_popover();
            self.open(id)
        }
    }

    pub(in crate::completions) fn discard_usage_page(&mut self) {
        // Replies carry the conversation generation, shared by every page of this popover.
        self.product.pending.retain(|_, pending| {
            !matches!(pending,
                crate::application::Pending::Suggestions(SuggestionsRequest::ConversationPage(id, generation))
                if id == &self.selected && *generation == self.generation)
        });
    }
}
