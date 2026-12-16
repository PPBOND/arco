use super::*;
use arco_mobile::{Approval, Entry};

impl Workspace {
    pub(super) fn conversation(
        &mut self,
        ui: &mut Ui<'_>,
        height: f32,
        drafts: &mut Drafts,
        op: &mut Option<Operation>,
    ) {
        ui.column().fill().gap(16).px(12).py(8).children(|ui| {
            let v = &self.view;
            if self.show_files {
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    ui.text_input(&mut self.path)
                        .w_fill()
                        .placeholder(tr("输入项目内的相对路径", "Relative file path"));
                    for (title, diff) in
                        [(tr("预览", "Preview"), false), (tr("差异", "Diff"), true)]
                    {
                        if ui
                            .button(title)
                            .small()
                            .disabled(self.path.is_empty())
                            .clicked()
                        {
                            *op = Some(Operation::Preview {
                                path: self.path.clone(),
                                diff,
                            })
                        }
                    }
                    if assets::button(ui, "x", tr("关闭", "Close")) {
                        self.show_files = false;
                        *op = Some(Operation::HidePreview)
                    }
                });
            }
            if !v.preview.is_empty() || self.picture.is_some() {
                ui.scroll().w_fill().max_h(height - 56.).children(|ui| {
                    if let Some(image) = &self.picture {
                        crate::draw_picture(ui, image, false, height - 60., None);
                    }
                    ui.text(&v.preview).mono().w_fill().selectable();
                });
                return;
            }
            if v.project.is_empty() || v.thread.is_empty() {
                ui.column()
                    .fill()
                    .justify_center()
                    .items_center()
                    .gap(10)
                    .children(|ui| {
                        let projects = v.project.is_empty();
                        tile(
                            ui,
                            if projects { "folder" } else { "message-square" },
                            token("infoForeground"),
                        );
                        let label = if projects && v.projects.is_empty() {
                            tr("暂无可用项目", "No available projects")
                        } else if projects {
                            tr("选择左侧项目", "Choose a project")
                        } else {
                            tr("开始新会话", "Start a new conversation")
                        };
                        ui.text(label).text_size(20.).font_semibold();
                        ui.text(&v.host).muted();
                    });
                if v.project.is_empty() {
                    return;
                }
            } else {
                if v.older && action(ui, "history", tr("更早的消息", "Earlier messages")) {
                    *op = Some(Operation::Earlier)
                }
                ui.list(v.items.len())
                    .estimated_row_height(74)
                    .fill()
                    .stick_to_end()
                    .row_key(|i| (&v.card, &v.thread, &v.items[i].id))
                    .show(|ui, i| {
                        message(ui, &v.items[i]);
                    });
                self.pending(ui, height);
            }
            let draft = drafts.entry(key(&self.view)).or_default();
            self.composer(ui, draft, op);
        });
    }

    fn composer(&mut self, ui: &mut Ui<'_>, draft: &mut String, op: &mut Option<Operation>) {
        let v = &self.view;
        if v.thread.is_empty()
            && let [agent] = v.agents.as_slice()
        {
            self.agent.clone_from(&agent.id);
        }
        let theme = ui.theme();
        ui.column()
            .w_fill()
            .rounded(16)
            .border(1, theme.border)
            .bg(theme.surface)
            .shadow_sm()
            .p(10)
            .gap(14)
            .children(|ui| {
                let placeholder = format!("{} {}", tr("发送到", "Message"), v.host);
                let enter = ui
                    .text_input(draft)
                    .unframed()
                    .w_fill()
                    .aria_label(&placeholder)
                    .placeholder(&placeholder)
                    .disabled(self.busy)
                    .submitted();
                ui.row().w_fill().items_center().gap(6).children(|ui| {
                    if v.thread.is_empty() {
                        let selected = v.agents.iter().find(|a| a.id == self.agent);
                        let trigger = ui
                            .button(
                                selected.map_or(tr("选择助手", "Choose agent"), |a| {
                                    a.title.as_str()
                                }),
                            )
                            .ghost()
                            .small()
                            .response();
                        ui.dropdown_menu(&trigger).children(|ui| {
                            for agent in &v.agents {
                                let icon = assets::icon(ui, &agent.id, true);
                                if ui
                                    .menu_item(&agent.title)
                                    .icon(&icon)
                                    .checked(self.agent == agent.id)
                                    .clicked()
                                {
                                    self.agent = agent.id.clone()
                                }
                            }
                        });
                    } else {
                        if let Some(t) = v.threads.iter().find(|t| t.id == v.thread) {
                            let agent = t.detail.split(" · ").next().unwrap_or_default();
                            let glyph = assets::sidebar_agent_icon(ui, agent);
                            ui.image(&glyph).size(16, 16);
                            let label = v
                                .agents
                                .iter()
                                .find(|a| a.id == agent)
                                .map_or(agent, |a| a.title.as_str());
                            ui.text(label).text_size(12.).muted().w_fill().truncate();
                        } else {
                            ui.spacer();
                        }
                    }
                    if v.thread.is_empty() {
                        ui.spacer();
                    }
                    let enabled = !draft.trim().is_empty()
                        && !self.busy
                        && (!v.thread.is_empty() || !self.agent.is_empty());
                    if v.steer
                        && ui
                            .button(tr("插入当前轮次", "Steer"))
                            .ghost()
                            .small()
                            .disabled(!enabled)
                            .clicked()
                    {
                        *op = Some(Operation::Send {
                            text: draft.clone(),
                            steer: true,
                        })
                    }
                    if !v.turn.is_empty() && action(ui, "square", tr("停止", "Stop")) {
                        self.confirm = Some((
                            tr("停止当前轮次？", "Stop this turn?").into(),
                            Operation::Interrupt {
                                turn: v.turn.clone(),
                            },
                        ))
                    }
                    if crate::chat::send_button(ui, tr("发送", "Send"), enabled, false)
                        || (enter && enabled)
                    {
                        *op = Some(if v.thread.is_empty() {
                            Operation::Start {
                                agent: self.agent.clone(),
                                text: draft.clone(),
                            }
                        } else {
                            Operation::Send {
                                text: draft.clone(),
                                steer: false,
                            }
                        })
                    }
                });
            });
    }

    fn pending(&mut self, ui: &mut Ui<'_>, height: f32) {
        if self.view.approvals.is_empty() && self.view.queue.is_empty() {
            return;
        }
        ui.scroll()
            .w_fill()
            .max_h(height * 0.42)
            .gap(8)
            .children(|ui| {
                for msg in &self.view.queue {
                    ui.text(format!("{} · {msg}", tr("已排队", "Queued")))
                        .w_fill()
                        .muted();
                }
                for a in &self.view.approvals {
                    let theme = ui.theme();
                    ui.column()
                        .w_fill()
                        .rounded(14)
                        .border(1, theme.border)
                        .bg(theme.surface)
                        .p(14)
                        .gap(10)
                        .children(|ui| {
                            ui.row().w_fill().items_center().gap(8).children(|ui| {
                                let color = token("warningForeground");
                                ui.row().w(8).h(8).rounded(4).bg(color).children(|_| {});
                                ui.text(&a.title)
                                    .font_semibold()
                                    .w_fill()
                                    .truncate()
                                    .tooltip(&a.title);
                            });
                            if !a.detail.is_empty() {
                                let lines = (height * 0.1 / 20.).floor().max(2.);
                                ui.column()
                                    .w_fill()
                                    .rounded(8)
                                    .bg(theme.muted)
                                    .px(12)
                                    .py(8)
                                    .children(|ui| {
                                        ui.scroll().w_fill().max_h(lines * 20.).children(|ui| {
                                            ui.text(&a.detail)
                                                .mono()
                                                .text_size(13.)
                                                .line_height(20)
                                                .w_fill()
                                                .selectable();
                                        });
                                    });
                            }
                            if !a.permissions.is_empty() {
                                ui.row()
                                    .w_fill()
                                    .gap(6)
                                    .flex_wrap()
                                    .justify_end()
                                    .items_center()
                                    .children(|ui| {
                                        for p in &a.permissions {
                                            let label = permission_label(&p.title, &p.detail);
                                            let yes = p.detail.starts_with("Allow");
                                            let mark = assets::icon_color_at(
                                                ui,
                                                if yes { "check" } else { "x" },
                                                false,
                                                if yes {
                                                    token("infoForeground")
                                                } else {
                                                    token("errorForeground")
                                                },
                                                15.,
                                            );
                                            let mut colors = theme;
                                            if yes {
                                                colors.secondary_foreground =
                                                    token("infoForeground");
                                                colors.secondary =
                                                    colors.surface.mix(token("info"), 0.12);
                                            } else {
                                                colors.foreground = token("errorForeground");
                                            }
                                            let clicked = ui.with_theme(colors, |ui| {
                                                let button = ui
                                                    .button(&label)
                                                    .icon(&mark)
                                                    .icon_size(15.)
                                                    .small();
                                                let button =
                                                    if yes { button } else { button.ghost() };
                                                button.clicked()
                                            });
                                            if clicked {
                                                self.confirm = Some((
                                                    label,
                                                    Operation::Respond {
                                                        action: a.id.clone(),
                                                        option: Some(p.id.clone()),
                                                        answers: HashMap::new(),
                                                    },
                                                ))
                                            }
                                        }
                                    });
                            }
                            if !a.questions.is_empty() {
                                questions(ui, a, &mut self.answers, &mut self.confirm)
                            }
                        });
                }
            });
    }
}

fn message(ui: &mut Ui<'_>, entry: &Entry) {
    let max = (ui.available_width() * 0.8).max(200.);
    ui.column().w_fill().py(8).gap(4).children(|ui| {
        if entry.title == "You" {
            ui.row().w_fill().justify_end().children(|ui| {
                ui.column()
                    .max_w(max)
                    .px(14)
                    .py(10)
                    .rounded(14)
                    .bg(token("messageSurface"))
                    .children(|ui| {
                        ui.text(&entry.detail)
                            .text_color(token("messageForeground"))
                            .line_height(21)
                            .selectable();
                    });
            });
        } else {
            if entry.title != "Agent" {
                let title = match entry.title.as_str() {
                    "Reasoning" => tr("思考", "Reasoning"),
                    "Notice" => tr("提示", "Notice"),
                    "Plan" => tr("计划", "Plan"),
                    "Turn" => tr("轮次", "Turn"),
                    "Request" => tr("请求", "Request"),
                    "Tool" => tr("工具", "Tool"),
                    _ => &entry.title,
                };
                ui.text(title).text_size(12.).muted();
            }
            ui.text(&entry.detail).line_height(22).w_fill().selectable();
        }
    });
}

fn questions(
    ui: &mut Ui<'_>,
    a: &Approval,
    answers: &mut HashMap<(String, String), Vec<String>>,
    confirm: &mut Option<(String, Operation)>,
) {
    for q in &a.questions {
        ui.text(&q.text).w_fill();
        let selected = answers.entry((a.id.clone(), q.id.clone())).or_default();
        for c in &q.choices {
            let marked = selected.contains(&c.id);
            if nav_row(
                ui,
                if marked { "check" } else { "chevron-right" },
                &c.title,
                marked,
            ) {
                if marked {
                    selected.retain(|s| s != &c.id)
                } else {
                    if !q.multiple {
                        selected.clear()
                    }
                    selected.push(c.id.clone());
                }
            }
        }
        if q.free_text {
            if selected.is_empty() {
                selected.push(String::new())
            }
            ui.text_input(&mut selected[0])
                .w_fill()
                .placeholder(tr("输入回答", "Answer"));
        }
    }
    if ui
        .button(tr("提交回答", "Submit answers"))
        .primary()
        .clicked()
    {
        let values = answers
            .iter()
            .filter(|((id, _), _)| id == &a.id)
            .map(|((_, q), v)| (q.clone(), v.clone()))
            .collect();
        *confirm = Some((
            tr("确认提交回答？", "Submit answers?").into(),
            Operation::Respond {
                action: a.id.clone(),
                option: None,
                answers: values,
            },
        ));
    }
}
