use super::*;
impl Conversation {
    pub(super) fn ledger_recovery(&mut self, ui: &mut Ui<'_>, zh: bool) -> bool {
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let tr = labels(zh);
        if data["status"] == "recovery" {
            ui.text(if zh{format!("用量记录不可用。归档并重置会清除 {} 个绑定及相关预算和回执，保留原生会话历史。",data["affected"])}else{format!("Ledger unavailable. Reset archives the old ledger and removes {} bindings, budgets and receipts. Native history stays in place.",data["affected"])}).text_sm().w_fill();
            if ui
                .button(tr(
                    "归档并重置用量记录",
                    "Archive and reset conversation ledger",
                ))
                .small()
                .clicked()
            {
                let params =
                    json!({"decision":"reset","confirmed":true,"challenge":data["challenge"]});
                self.rpc(
                    "conversations.recover",
                    params,
                    crate::application::Pending::ConversationHealth(
                        self.selected.clone(),
                        self.generation,
                    ),
                );
                self.product.continuity.usage = None;
            } else if ui.button(tr("关闭", "Close")).small().clicked() {
                self.product.continuity.usage = None;
            }
            return true;
        }
        false
    }

    pub(super) fn reservation_controls(&mut self, ui: &mut Ui<'_>, zh: bool) -> bool {
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let tr = labels(zh);
        if data["reservationActive"] == true {
            if ui
                .button(tr("取消预约", "Cancel reservation"))
                .small()
                .clicked()
            {
                self.action("conversations.cancel", json!({"threadId":self.selected}));
                self.product.continuity.usage = None;
                return true;
            }
            if data["stopped"] == true
                && ui
                    .button(tr(
                        "继续切换，暂存旧消息",
                        "Resume takeover · keep old prompts held",
                    ))
                    .small()
                    .clicked()
            {
                self.action(
                    "conversations.resumeTakeover",
                    json!({"threadId":self.selected}),
                );
                self.product.continuity.usage = None;
                return true;
            }
        } else if data["stopped"] == true
            && ui
                .button(tr(
                    "用当前模型重试暂存消息",
                    "Retry held messages on this model",
                ))
                .small()
                .clicked()
        {
            self.action("conversations.resume", json!({"threadId":self.selected}));
            self.product.continuity.usage = None;
            return true;
        }
        false
    }

    pub(super) fn member_controls(&mut self, ui: &mut Ui<'_>, zh: bool) -> bool {
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let tr = labels(zh);
        if let Some(active) = data["active"].as_str()
            && active != self.selected
        {
            ui.text(tr("此成员已停用", "Inactive member"))
                .font_medium()
                .text_sm();
            if ui
                .button(tr("前往当前会话", "Go to active member"))
                .small()
                .clicked()
            {
                let id = active.to_owned();
                self.product.continuity.usage = None;
                self.open(id);
                return true;
            }
        }
        if let Some(active) = data["active"].as_str()
            && active != self.selected
            && ui
                .button(tr(
                    "原会话不可用时改用此会话",
                    "Use this member if the active session is gone",
                ))
                .small()
                .clicked()
        {
            let params = json!({"threadId":self.selected,"expectedActive":active});
            self.action("conversations.chooseRoute", params);
            self.product.continuity.usage = None;
            return true;
        }
        false
    }

    pub(super) fn held_message(&mut self, ui: &mut Ui<'_>, zh: bool) -> bool {
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let tr = labels(zh);
        if let Some(seq) = data["recovery"]
            .as_array()
            .and_then(|rows| rows.first())
            .and_then(Value::as_i64)
        {
            ui.text(tr(
                "消息已暂存。丢弃前可先复制到空白草稿。",
                "Held after stop or restart. Copy to an empty draft before discarding.",
            ))
            .text_sm()
            .w_fill();
            if ui
                .button(tr("复制到草稿", "Copy held message to draft"))
                .small()
                .clicked()
            {
                self.rpc(
                    "conversations.recoverEntry",
                    json!({"threadId":self.selected,"seq":seq}),
                    crate::application::Pending::RecoveredBody(self.selected.clone()),
                );
                return true;
            }
            if ui
                .button(tr("丢弃暂存副本", "Discard held copy"))
                .small()
                .clicked()
            {
                self.action(
                    "conversations.recoverEntry",
                    json!({"threadId":self.selected,"seq":seq,"discard":true}),
                );
                self.product.continuity.usage = None;
                return true;
            }
        }
        false
    }

    pub(super) fn unknown_model(&self, ui: &mut Ui<'_>, zh: bool) {
        let tr = labels(zh);
        ui.text(tr("送达状态未知或已被拒绝。先检查原生记录，再选择后续消息的去向。此操作不会重发。","Delivery uncertain or rejected. Inspect native history and choose where future sends go. This does not resend.")).text_sm().w_fill();
        if let Some(thread) = self
            .product
            .thread
            .as_ref()
            .filter(|t| t.id == self.selected)
            && let Some(model) = self
                .product
                .options
                .iter()
                .find(|o| o.category == arco_proto::ConfigCategory::Model)
                .map(|o| o.current_value.as_str())
                .or(thread.model.as_deref())
        {
            let label = if thread.live {
                tr("当前模型", "Current model")
            } else {
                tr(
                    "上次保存的模型，发送前将重新核对",
                    "Saved model · checked again before sending",
                )
            };
            ui.text(format!("{label} · {model}")).text_sm().w_fill();
        }
    }

    pub(super) fn unknown_delivery(&mut self, ui: &mut Ui<'_>, zh: bool) -> bool {
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let tr = labels(zh);
        if let Some(seq) = data["unknown"].as_i64() {
            self.unknown_model(ui, zh);
            let mut choice = None;
            if ui
                .button(tr("已核对，保留当前会话", "I checked · keep this member"))
                .small()
                .clicked()
            {
                choice = Some(self.selected.clone());
            }
            if let Some(target) = data["unknownTarget"].as_str()
                && target != self.selected
                && ui
                    .button(format!(
                        "{} · {}",
                        tr("已核对，切换至", "I checked · use"),
                        target.split(':').next().unwrap_or(target)
                    ))
                    .small()
                    .clicked()
            {
                choice = Some(target.to_owned());
            }
            if self.retry_delivery(ui, zh, seq) {
                return true;
            }
            if let Some(chosen) = choice {
                self.action("conversations.acknowledgeUnknown",json!({"threadId":self.selected,"checkedHistory":true,"seq":seq,"chosenThreadId":chosen}));
                self.product.continuity.usage = None;
                return true;
            }
        }
        false
    }

    fn retry_delivery(&mut self, ui: &mut Ui<'_>, zh: bool, seq: i64) -> bool {
        let tr = labels(zh);
        if !self.product.usage_view.confirm_repeat {
            if ui
                .button(tr("重新发送…", "Send again…"))
                .small()
                .ghost()
                .clicked()
            {
                self.product.usage_view.confirm_repeat = true;
            }
        } else {
            ui.text(tr("原消息可能已经送达。再次发送可能造成重复操作。确认后只恢复到当前会话草稿，核对目标后再按发送。","The original may have arrived. Sending again can duplicate work. Restore a draft in this member, then check its target and send separately.")).text_sm().w_fill();
            if ui
                .button(tr(
                    "已核对，恢复重发草稿",
                    "I checked · prepare retry draft",
                ))
                .small()
                .clicked()
            {
                self.rpc("conversations.prepareResend",json!({"threadId":self.selected,"chosenThreadId":self.selected,"seq":seq,"checkedHistory":true,"duplicateRiskAccepted":true}),crate::application::Pending::RecoveredBody(self.selected.clone()));
                self.product.continuity.usage = None;
                return true;
            }
        }
        false
    }
}
