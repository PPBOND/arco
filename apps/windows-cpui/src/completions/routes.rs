use super::*;
use arco_proto::conversation::Preview;
const REVIEW: &str = "model-switch-review";
#[derive(Default)]
struct ReviewAction {
    more: bool,
    dismiss: bool,
    submit: bool,
}
impl Conversation {
    pub(crate) fn route_panel(&mut self, ui: &mut Ui<'_>, draft: &mut String, changed: &mut bool) {
        let zh = assets::language(&self.product.prefs).starts_with("zh");

        if self.show_route_status(ui, zh) {
            return;
        }
        let Some(selection) = self.product.continuity.routes.get(&self.selected) else {
            return;
        };
        let pending = self.product.pending_sends.contains(&self.selected)
 || self.product.pending.values().any(|request| {
 matches!(request, crate::application::Pending::RoutePreview(id, _) if id == &self.selected)
 });
        if pending {
            self.pending_route(ui, zh);
            return;
        }

        if selection.undo {
            let (at, text) = &selection.query;
            let at = draft.floor_char_boundary(*at);
            draft.insert_str(at, text);
            *changed = true;
            self.product.continuity.routes.remove(&self.selected);
            return;
        }
        if self.selected.is_empty() {
            self.select_initial_model(ui, zh);
            return;
        }
        self.review_route(ui, zh);
    }
    fn review_route(&mut self, ui: &mut Ui<'_>, zh: bool) {
        let selection = self
            .product
            .continuity
            .routes
            .get_mut(&self.selected)
            .unwrap();
        if selection.preview.is_none() {
            return;
        }
        if !selection.review_opened {
            ui.open_dialog(REVIEW);
            selection.review_opened = true;
        } else if !ui.is_dialog_open(REVIEW) {
            selection.dismiss_review();
            return;
        }
        let (params, mut preview) = selection.preview.take().unwrap();
        let ReviewAction {
            more,
            dismiss,
            submit,
        } = review_dialog(ui, selection, &mut preview, zh);
        selection.preview = Some((params, preview));
        if more {
            ui.close_dialog(REVIEW);
            selection.history_pages += 1;
            let (mut params, _) = selection.preview.take().unwrap();
            params["historyPages"] = json!(selection.history_pages);
            selection.dismiss_review();
            self.rpc(
                "conversations.preview",
                params.clone(),
                crate::application::Pending::RoutePreview(self.selected.clone(), params),
            );
            return;
        }
        if dismiss || submit {
            ui.close_dialog(REVIEW);
            if submit {
                selection.approved = true;
            } else {
                selection.dismiss_review();
                self.product.composer.request_focus = true;
            }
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
                "已恢复交接记录，仅供参考。选择目标后重新确认。"
            } else {
                "Recovered handoff · reference only. Select a target for a new review."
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
        ui.close_dialog("model-switch-review");
        selection.review_opened = false;
        ui.request_repaint_after(Duration::from_secs(2));
        if selection.poll.is_none_or(|at|at.elapsed()>=Duration::from_secs(2)) &&
                !self.product.pending.values().any(|p|matches!(p,crate::application::Pending::ReservationStatus(id,_) if id==&self.selected)){
                selection.poll=Some(Instant::now());
                let id=self.selected.clone();
                self.rpc("conversations.status",json!({"threadId":id}),crate::application::Pending::ReservationStatus(id,self.generation));
                return;
            }
        if let Some(method) = reservation_controls(ui, &selection.phase, zh) {
            self.action(method, json!({"threadId":self.selected}));
        }
    }

    fn select_initial_model(&mut self, ui: &mut Ui<'_>, zh: bool) {
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let target = &self.product.continuity.routes[&self.selected].target;
        if self.product.agent != target.agent_id {
            ui.text(tr(
                "请重新选择智能体或取消切换",
                "Choose the selected agent again or remove the model.",
            ))
            .text_sm();
        } else if !self.product.new_options.loading()
            && self.product.options.iter().any(|option| {
                option.id == target.option_id
                    && option.current_value != target.model
                    && option
                        .choices
                        .iter()
                        .any(|c| c.value == target.model && !c.danger)
            })
        {
            let (id, model) = (target.option_id.clone(), target.model.clone());
            self.change_option(&id, &model);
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

fn review_dialog(
    ui: &mut Ui<'_>,
    selection: &mut Selection,
    preview: &mut Preview,
    zh: bool,
) -> ReviewAction {
    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    let mut action = ReviewAction::default();
    let width = (ui.window_size().0 - 32.).clamp(264., 500.);
    let height = (ui.window_size().1 - 284.).clamp(96., 405.);
    ui.dialog(REVIEW)
        .title(tr("确认切换模型", "Review model switch"))
        .w(width)
        .children(|ui| {
            review_target(ui, selection, preview, zh);
            ui.separator();
            ui.scroll().w_fill().max_h(height).gap(10).children(|ui| {
                permissions(ui, selection, preview, zh);
                excerpts(ui, selection, preview, zh);
                action.more = transfer_controls(ui, selection, preview, zh);
            });
            if preview.tokens > preview.available {
                ui.text(tr(
                    "交接超出目标余量，请缩短历史摘录。",
                    "Reduce the excerpts to fit the target.",
                ))
                .text_sm()
                .w_fill();
            }
            let ready = preview.tokens <= preview.available
                && (!preview.requires_access || selection.allow_access)
                && (preview.text.is_empty()
                    || selection.allow_transfer
                        && preview
                            .access
                            .iter()
                            .filter(|v| v.starts_with("Earlier source · "))
                            .all(|v| selection.approved_sources.contains(v)));
            ui.separator();
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.spacer();
                action.dismiss = ui
                    .button(tr("返回编辑", "Back to draft"))
                    .ghost()
                    .small()
                    .clicked();
                action.submit = ui
                    .button(tr("切换并发送", "Approve and send"))
                    .primary()
                    .small()
                    .disabled(!ready)
                    .clicked();
            });
        });
    action
}

fn review_target(ui: &mut Ui<'_>, selection: &Selection, preview: &Preview, zh: bool) {
    let target = &selection.target;
    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    let ink = ui.theme().foreground;
    let mark = assets::icon_color_at(ui, &target.agent_id, true, ink, 18.);
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.image(&mark).size(18, 18);
        ui.text(&target.label)
            .font_medium()
            .text_size(15.)
            .truncate()
            .w_fill();
        ui.text(format!("{} · {}", target.model, target.option_id))
            .text_size(11.)
            .muted()
            .truncate();
    });
    ui.text(format!("{}  →  {}", preview.source, preview.destination))
        .text_size(12.)
        .muted()
        .w_fill();
    if preview.requires_access {
        let size = count(preview.tokens);
        let left = count(preview.available.saturating_sub(preview.tokens));
        let info = if zh {
            format!("交接约 {size} tokens · 还可添加 {left}")
        } else {
            format!("≈ {size} handoff tokens · {left} spare")
        };
        ui.text(info).text_size(12.).muted().w_fill();
        if let Some(remaining) = preview.window_remaining {
            let (room, reserve) = (count(remaining), count(preview.work_reserve));
            ui.text(if zh {
                format!("目标剩余 {room} · 已预留 {reserve} 给回复和工具")
            } else {
                format!("{room} free in target · {reserve} reserved for work")
            })
            .text_size(12.)
            .muted()
            .w_fill();
        }
    }
    if preview.warning {
        let color = assets::color(&assets::current_palette()["warningForeground"]);
        ui.text(tr(
            "预计达到会话或模型的用量提醒值",
            "This send may reach a conversation or model warning threshold",
        ))
        .text_size(12.)
        .text_color(color)
        .w_fill();
    }
}

fn permissions(ui: &mut Ui<'_>, selection: &mut Selection, preview: &Preview, zh: bool) {
    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    if preview.enrolls {
        ui.text(tr(
            "首次切换将启用会话管理",
            "This switch enables managed mode",
        ))
        .font_medium()
        .text_sm();
        ui.text(enrollment_note(zh)).text_size(12.).muted().w_fill();
    }
    if preview.requires_access {
        ui.text(tr("目标权限", "Permissions"))
            .font_medium()
            .text_sm();
        for access in &preview.access {
            if access.starts_with("Earlier source · ") {
                continue;
            }
            let value = if zh {
                access
                    .replace("Target permissions unknown", "目标权限未知")
                    .replace(
                        "Target does not report permission controls",
                        "目标未提供权限信息",
                    )
                    .replace("Target default · ", "目标默认权限 · ")
                    .replace("Source · ", "当前 · ")
                    .replace("Target · ", "目标 · ")
            } else {
                access.clone()
            };
            ui.text(value).text_sm().muted().w_fill();
        }
        ui.checkbox(
            &mut selection.allow_access,
            tr("确认目标权限", "Approve target permissions"),
        )
        .changed();
    }
}

fn excerpts(ui: &mut Ui<'_>, selection: &mut Selection, preview: &mut Preview, zh: bool) {
    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    if !preview.sections.is_empty() {
        ui.separator();
        ui.text(tr("随消息转交的上下文", "Context to share"))
            .font_medium()
            .text_sm();
        let mut edited = false;
        let offset = page_controls(
            ui,
            tr("交接片段", "Excerpts"),
            &mut selection.excerpt_page,
            preview.sections.len(),
            4,
            zh,
        );
        for (i, part) in preview.sections.iter_mut().enumerate().skip(offset).take(4) {
            edited |= review_section(ui, i, part, zh);
        }
        if edited {
            let rows = preview
                .sections
                .iter()
                .filter(|s| !s.text.is_empty())
                .map(|s| json!([s.source, s.kind, s.text]).to_string())
                .collect::<Vec<_>>();
            preview.text = if rows.is_empty() {
                String::new()
            } else {
                format!(
                    "{}{}\n\n",
                    arco_proto::conversation::HANDOFF_HEADER,
                    rows.join("\n")
                )
            };
            preview.tokens = arco_proto::conversation::estimate(&preview.text);
            if let Some(at) = preview.warning_at {
                preview.warning = preview.tokens >= at;
            }
            selection.allow_transfer = false;
            selection.approved_sources.clear();
        }
    }
}

fn transfer_controls(
    ui: &mut Ui<'_>,
    selection: &mut Selection,
    preview: &Preview,
    zh: bool,
) -> bool {
    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    let mut more = false;
    if selection.history_pages < 3
        && preview
            .omissions
            .iter()
            .any(|reason| reason == "Older history outside loaded window")
    {
        more = ui
            .button(tr(
                "补读更早记录并重新预览",
                "Load earlier history and review again",
            ))
            .small()
            .ghost()
            .clicked();
    }
    if !preview.omissions.is_empty() {
        ui.text(
            preview
                .omissions
                .iter()
                .map(|reason| handoff_note(reason, zh))
                .collect::<Vec<_>>()
                .join(" · "),
        )
        .text_size(12.)
        .muted()
        .w_fill();
    }
    if !preview.text.is_empty() {
        confirm_transfer(ui, selection, preview, zh);
    }
    more
}
fn confirm_transfer(ui: &mut Ui<'_>, selection: &mut Selection, preview: &Preview, zh: bool) {
    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    if preview.sections.is_empty() {
        ui.text(&preview.text).selectable().w_fill().text_sm();
    }
    ui.text(tr(
        "目标账户可能保留这些内容，已配对设备和原始日志也可能显示它们。",
        "The destination may retain this text. Paired devices and raw logs may also show it.",
    ))
    .muted()
    .text_size(12.)
    .w_fill();
    for access in &preview.access {
        if let Some(account) = access.strip_prefix("Earlier source · ") {
            let mut include = selection.approved_sources.contains(access);
            if ui
                .checkbox(
                    &mut include,
                    format!("{} · {}", tr("允许转交", "Include"), account),
                )
                .changed()
            {
                if include {
                    selection.approved_sources.push(access.clone());
                } else {
                    selection.approved_sources.retain(|v| v != access);
                }
                selection.allow_transfer = false;
            }
        }
    }
    ui.checkbox(
        &mut selection.allow_transfer,
        tr("允许转交上述内容", "Allow context transfer"),
    )
    .changed();
}

pub(super) fn enrollment_note(zh: bool) -> &'static str {
    if zh {
        "启用后持续受管，清空预算也不会退出。插话改为排队，停止时保留队列。配对端发送需消息 ID，通常只能编辑自己的消息。异常送达需在桌面核对。"
    } else {
        "Managed mode stays on even after clearing the budget. Follow-ups queue and Stop keeps them. Paired devices need message IDs and can edit only their own entries. Resolve uncertain sends on desktop."
    }
}
