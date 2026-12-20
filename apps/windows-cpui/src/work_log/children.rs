use super::*;

pub(super) struct Links<'a> {
    pub projection: &'a crate::work_projection::Projection,
    pub catalog: &'a [ThreadSummary],
    pub catalog_ids: &'a HashMap<String, usize>,
    pub agents: &'a [arco_proto::AgentInfo],
    pub active_child: Option<&'a str>,
    pub navigate: &'a mut Option<String>,
}
impl Links<'_> {
    pub(super) fn show(&mut self, ui: &mut Ui<'_>, tool: &Tool, running: bool) {
        for child in &tool.call.child_thread_ids {
            let summary = self
                .catalog_ids
                .get(child)
                .and_then(|at| self.catalog.get(*at));
            let title = summary.map(|s| s.title.as_str()).unwrap_or("");
            let agent_id = summary
                .map(|s| s.agent_id.as_str())
                .unwrap_or_else(|| child.split(':').next().unwrap_or("codex"));
            let agent_name = self
                .agents
                .iter()
                .find(|a| a.id == agent_id)
                .map(|a| a.name.as_str())
                .unwrap_or(agent_id);
            let delegated = assets::t("item.delegatedTo").replace("{agent}", agent_name);
            let name = format!("{delegated} · {title} · {}", assets::t("item.inspect"));
            let active = self.active_child == Some(child.as_str());
            ui.column().w_fill().pl(28).py(4).children(|ui| {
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
                            child_label(ui, agent_id, &delegated, title);
                            state = crate::child::outcome_icon(
                                ui,
                                summary.map(|s| s.status),
                                Some(&tool.call),
                                running,
                                self.projection.latest_child_outcome(child),
                            );
                            ui.text(assets::t("item.inspect")).text_size(12.).muted();
                        });
                });
                if let Some(label) = state {
                    ui.aria_description(&row, label);
                }
                if row.clicked() {
                    *self.navigate = Some(child.clone());
                }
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
fn child_label(ui: &mut Ui<'_>, agent_id: &str, delegated: &str, title: &str) {
    let mark = assets::icon_color_at(ui, agent_id, true, ui.theme().muted_foreground, 16.);
    ui.image(&mark).size(16, 16);
    ui.text(delegated)
        .text_size(14.)
        .font_medium()
        .truncate()
        .tooltip(delegated);
    ui.text(title).text_size(14.).w_fill().truncate().muted();
}
