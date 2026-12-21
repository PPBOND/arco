use super::*;

pub(super) struct Links<'a> {
    pub parent: &'a str,
    pub projection: &'a crate::work_projection::Projection,
    pub catalog: &'a [ThreadSummary],
    pub catalog_ids: &'a HashMap<String, usize>,
    pub agents: &'a [arco_proto::AgentInfo],
    pub active_child: Option<&'a str>,
    pub navigate: &'a mut Option<crate::child::Navigation>,
}
impl Links<'_> {
    pub(super) fn show(&mut self, ui: &mut Ui<'_>, tool: &Tool, running: bool) {
        for child in &tool.call.child_thread_ids {
            let summary = self
                .catalog_ids
                .get(child)
                .and_then(|at| self.catalog.get(*at));
            let title = crate::child::task_title(summary, Some(&tool.call));
            let agent_id = summary
                .map(|s| s.agent_id.as_str())
                .unwrap_or_else(|| child.split(':').next().unwrap_or("codex"));
            let agent_name = self
                .agents
                .iter()
                .find(|a| a.id == agent_id)
                .map(|a| a.name.as_str())
                .unwrap_or(agent_id);
            let outcome = crate::child::resolved_outcome(
                summary.map(|s| s.status),
                Some(&tool.call),
                running,
                self.projection.latest_child_outcome(child, self.parent),
            );
            let title = if title.is_empty() {
                assets::t("drawer.child")
            } else {
                title
            };
            let description =
                crate::child::task_description(&tool.call).filter(|text| *text != title);
            let duration = if outcome == Some(crate::child::Outcome::Completed) {
                tool.duration
                    .as_deref()
                    .filter(|_| {
                        tool.call.child_thread_ids.len() == 1 && !crate::child::is_spawn(&tool.call)
                    })
                    .map(std::borrow::Cow::Borrowed)
                    .or_else(|| {
                        let child =
                            summary.filter(|s| s.source == arco_proto::ThreadSource::Exec)?;
                        let elapsed = child.updated_at.checked_sub(child.created_at?)?;
                        (elapsed > 0).then(|| {
                            std::borrow::Cow::Owned(format!(
                                "≈{}",
                                crate::history_actions::format_duration(elapsed as u64)
                            ))
                        })
                    })
            } else {
                None
            };
            let open = assets::t("drawer.openFull");
            let name = match duration.as_deref() {
                Some(time) => format!("{title} · {agent_name} · {time} · {open}"),
                None => format!("{title} · {agent_name} · {open}"),
            };
            let active = self.active_child == Some(child.as_str());
            ui.key(child, |ui| {
                ui.row()
                    .w_fill()
                    .pl(20)
                    .py(3)
                    .gap(2)
                    .items_center()
                    .children(|ui| {
                        ui.column().w_fill().children(|ui| {
                            let mut state = None;
                            let row = ui.action_row(name, Some(active), |ui, response| {
                                let (bg, border) = child_colors(ui, active, response.hovered());
                                ui.row()
                                    .w_fill()
                                    .px(10)
                                    .py(6)
                                    .gap(8)
                                    .items_center()
                                    .border(1, border)
                                    .rounded(8)
                                    .bg(bg)
                                    .children(|ui| {
                                        if let Some(outcome) = outcome {
                                            state = crate::child::draw_outcome(
                                                ui,
                                                outcome,
                                                Some(&tool.call),
                                            );
                                        }
                                        child_label(ui, agent_id, agent_name, title, description);
                                        ui.text("↗").text_size(13.).muted().tooltip(open);
                                        if let Some(time) = duration.as_deref() {
                                            ui.text(time).text_size(12.).tabular_nums(true).muted();
                                        }
                                    });
                            });
                            if let Some(label) = state {
                                ui.aria_description(&row, label);
                            }
                            if row.clicked() {
                                *self.navigate =
                                    Some(crate::child::Navigation::Open(child.clone()));
                            }
                        });
                        if assets::button(ui, "panel-right-open", assets::t("item.inspect")) {
                            *self.navigate = Some(crate::child::Navigation::Preview(child.clone()));
                        }
                    })
            });
        }
    }
}
fn child_colors(ui: &mut Ui<'_>, active: bool, hovered: bool) -> (cpui::Color, cpui::Color) {
    let palette = assets::current_palette();
    let bg = if active {
        assets::color(&palette["accent"]).alpha(0.7)
    } else if hovered {
        assets::color(&palette["accent"]).alpha(0.6)
    } else {
        assets::color(&palette["card"]).alpha(if ui.theme().is_dark() { 0.015 } else { 0.6 })
    };
    let border = if active {
        assets::color(&palette["ring"]).alpha(0.5)
    } else {
        ui.theme().border
    };
    (bg, border)
}
fn child_label(
    ui: &mut Ui<'_>,
    agent_id: &str,
    agent: &str,
    title: &str,
    description: Option<&str>,
) {
    let mark = assets::icon_color_at(ui, agent_id, true, ui.theme().muted_foreground, 16.);
    ui.image(&mark).size(16, 16).tooltip(agent);
    ui.column().w_fill().gap(2).children(|ui| {
        ui.text(title)
            .text_size(14.)
            .font_medium()
            .text_color(crate::work_header::token("infoForeground"))
            .w_fill()
            .truncate()
            .tooltip(title);
        if let Some(text) = description {
            ui.text(text)
                .text_size(12.)
                .muted()
                .w_fill()
                .truncate()
                .tooltip(text);
        }
    });
}
