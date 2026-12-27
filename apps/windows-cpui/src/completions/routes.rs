use super::*;
impl Conversation {
    /// What the message box says about a switch: how far it is, or why it was refused.
    pub(crate) fn route_panel(&mut self, ui: &mut Ui<'_>) {
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        if self.show_route_status(ui, zh) {
            return;
        }
        let owner = self.draft_owner();
        let Some(selection) = self.product.continuity.routes.get(owner) else {
            return;
        };
        let pending = self.product.pending_sends.contains(owner)
            || self.product.pending.values().any(|request| {
                matches!(request, crate::application::Pending::RoutePreview(id, ..) if id == owner)
            });
        if pending {
            if !self.selected.is_empty() {
                self.pending_route(ui, zh);
            }
            return;
        }
        if let Some(error) = &selection.send_error {
            ui.text(error)
                .text_sm()
                .text_color(assets::color(&assets::current_palette()["errorForeground"]))
                .w_fill()
                .truncate()
                .tooltip(error);
        }
        if self.selected.is_empty() {
            self.select_initial_model(ui, zh);
        }
    }

    fn show_route_status(&mut self, ui: &mut Ui<'_>, zh: bool) -> bool {
        if let Some(prior) = self
            .product
            .continuity
            .recovered_context
            .get(&self.selected)
        {
            ui.text(if zh {
                "这是上次切换时附带的历史，仅供参考。消息没有自动发送。"
            } else {
                "The history that went along with the last switch, for reference. Nothing was sent."
            })
            .text_sm()
            .w_fill();
            ui.scroll().max_h(96).w_fill().children(|ui| {
                ui.text(prior).text_sm().w_fill().selectable();
            });
        }
        if let Some((owner, active)) = &self.product.continuity.inactive_route
            && owner == &self.selected
            && self.product.usage_view.owner.is_none()
        {
            let mut go = false;
            ui.row().w_fill().items_center().gap(6).children(|ui| {
                ui.text(if zh {
                    "仅查看历史"
                } else {
                    "Inactive member"
                })
                .muted()
                .text_sm()
                .w_fill()
                .truncate();
                go = ui
                    .button(if zh {
                        "前往当前会话"
                    } else {
                        "Go to active member"
                    })
                    .ghost()
                    .small()
                    .clicked();
            });
            if go {
                self.open(active.clone());
                return true;
            }
        }
        false
    }
    fn pending_route(&mut self, ui: &mut Ui<'_>, zh: bool) {
        let selection = self
            .product
            .continuity
            .routes
            .get_mut(&self.selected)
            .unwrap();
        ui.request_repaint_after(Duration::from_secs(2));
        let poll = selection.poll.is_none_or(|at|at.elapsed()>=Duration::from_secs(2)) &&
                !self.product.pending.values().any(|p|matches!(p,crate::application::Pending::ReservationStatus(id,_) if id==&self.selected));
        if poll {
            selection.poll = Some(Instant::now());
        }
        if let Some(method) = reservation_controls(ui, &selection.phase, zh) {
            // An interrupted message is not a cancelled switch: it can have arrived.
            if method == "conversations.cancel"
                && selection.phase != "possible"
                && let Some(sending) = &mut selection.sending
            {
                sending.cancelled = true;
            }
            self.action(method, json!({"threadId":self.selected}));
        } else if poll {
            let id = self.selected.clone();
            self.rpc(
                "conversations.status",
                json!({"threadId":id}),
                crate::application::Pending::ReservationStatus(id, self.generation),
            );
        }
    }

    fn select_initial_model(&mut self, ui: &mut Ui<'_>, zh: bool) {
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let selection = self
            .product
            .continuity
            .routes
            .get_mut(&self.product.new_draft_key)
            .unwrap();
        let target = &selection.target;
        if self.product.agent != target.agent_id {
            ui.text(tr(
                "请重新选择智能体或取消切换",
                "Choose the selected agent again or remove the model.",
            ))
            .text_sm();
        } else if !self.product.new_options.fetching()
            && self.product.new_options.failure().is_none()
        {
            let model = self.product.options.iter().find(|option| {
                option.category == arco_proto::ConfigCategory::Model
                    && option.id == target.option_id
                    && option
                        .choices
                        .iter()
                        .any(|c| c.value == target.model && !c.danger)
            });
            if model.is_none() && !selection.initial_refreshed {
                selection.initial_refreshed = true;
                self.load_options(true);
            } else if !self.product.new_options.loading()
                && model.is_some_and(|o| o.current_value != target.model)
            {
                let (id, model) = (target.option_id.clone(), target.model.clone());
                self.change_option(&id, &model);
            }
        }
    }
}

fn reservation_controls(ui: &mut Ui<'_>, phase: &str, zh: bool) -> Option<&'static str> {
    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    let paused = phase == "held";
    let label = match phase {
        "queued" => tr("等待上一轮结束", "Waiting for previous turn"),
        "held" => tr("切换已暂停", "Switch paused"),
        "dispatching" => tr("正在切换模型", "Switching model"),
        "possible" => tr("已开始发送，消息可能已送达", "Sending · delivery possible"),
        "cancelled" => tr("正在取消切换", "Cancelling switch"),
        _ => tr("正在准备切换", "Preparing switch"),
    };
    let mut action = None;
    ui.row().w_fill().gap(6).items_center().children(|ui| {
        ui.text(label).muted().text_sm().w_fill().truncate();
        if paused && ui.button(tr("继续", "Resume")).small().clicked() {
            action = Some("conversations.resumeTakeover");
        }
        if ui
            .button(if phase == "possible" {
                tr("中断", "Interrupt")
            } else {
                tr("取消切换", "Cancel switch")
            })
            .ghost()
            .small()
            .clicked()
        {
            action = Some("conversations.cancel");
        }
    });
    action
}

pub(super) fn enrollment_note(zh: bool) -> &'static str {
    if zh {
        "启用后持续受管，清空预算也不会退出。插话改为排队，停止时保留队列。配对端发送需消息 ID，通常只能编辑自己的消息。异常送达需在桌面核对。"
    } else {
        "Managed mode stays on even after clearing the budget. Follow-ups queue and Stop keeps them. Paired devices need message IDs and can edit only their own entries. Resolve uncertain sends on desktop."
    }
}
