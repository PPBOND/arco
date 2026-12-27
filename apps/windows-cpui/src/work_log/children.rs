use super::*;
use crate::child::Outcome;

pub(super) struct Links<'a> {
    pub parent: &'a str,
    /// The step is of a turn that ended in a conversation that nobody runs here.
    pub settled: bool,
    pub projection: &'a crate::work_projection::Projection,
    pub catalog: &'a [ThreadSummary],
    pub catalog_ids: &'a HashMap<String, usize>,
    pub agents: &'a [arco_proto::AgentInfo],
    pub active_child: Option<&'a str>,
}

/// A child and how it fares.
pub(super) struct Who<'a> {
    pub summary: Option<&'a ThreadSummary>,
    /// The ID and the name.
    pub agent: (&'a str, &'a str),
    pub title: &'a str,
    pub outcome: Option<Outcome>,
}

impl<'a> Links<'a> {
    pub(super) fn who<'b>(&self, child: &'b str, tool: &'b Tool, running: bool) -> Who<'b>
    where
        'a: 'b,
    {
        let at = self.catalog_ids.get(child);
        let summary = at.and_then(|at| self.catalog.get(*at));
        let title = crate::child::task_title(summary, Some(&tool.call));
        let agent = summary.map_or_else(
            || child.split(':').next().unwrap_or("codex"),
            |summary| summary.agent_id.as_str(),
        );
        let known = self.agents.iter().find(|known| known.id == agent);
        let latest = self.projection.latest_child_outcome(child, self.parent);
        Who {
            summary,
            agent: (agent, known.map_or(agent, |known| known.name.as_str())),
            title: if title.is_empty() {
                assets::t("drawer.child")
            } else {
                title
            },
            outcome: crate::child::child_outcome(
                summary,
                self.settled,
                Some(&tool.call),
                running,
                latest,
            ),
        }
    }

    pub(super) fn show(
        &self,
        ui: &mut Ui<'_>,
        tool: &Tool,
        running: bool,
        chosen: &mut Option<crate::child::Action>,
    ) {
        for child in &tool.call.child_thread_ids {
            let Who {
                summary,
                agent: (agent_id, agent_name),
                title,
                outcome,
            } = self.who(child, tool, running);
            let description =
                crate::child::task_description(&tool.call).filter(|text| *text != title);
            let duration = if outcome == Some(Outcome::Completed) {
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
                ui.row().w_fill().gap(4).items_center().children(|ui| {
                    ui.column().w_fill().children(|ui| {
                        let mut state = None;
                        let row = ui.action_row(name, Some(active), |ui, response| {
                            let line = Line {
                                agent: (agent_id, agent_name),
                                title,
                                description,
                                duration: duration.as_deref(),
                                outcome,
                                why: crate::child::failure(summary),
                                lit: active || response.hovered() || response.focused(),
                            };
                            state = line.draw(ui, &tool.call);
                        });
                        if let Some(label) = state {
                            ui.aria_description(&row, label);
                        }
                        if row.clicked() {
                            *chosen = Some(crate::child::Action::Open(child.clone()));
                        }
                    });
                    if summary.is_some_and(crate::child::stoppable) && crate::child::stop_button(ui)
                    {
                        *chosen = Some(crate::child::Action::Stop(child.clone()));
                    }
                    if assets::button(ui, "panel-right-open", assets::t("item.inspect")) {
                        *chosen = Some(crate::child::Action::Preview(child.clone()));
                    }
                })
            });
        }
    }
}

/// A session that a step started, as one line of the work log. Its name leads there.
struct Line<'a> {
    agent: (&'a str, &'a str),
    title: &'a str,
    description: Option<&'a str>,
    duration: Option<&'a str>,
    outcome: Option<Outcome>,
    /// What went wrong, if it failed.
    why: Option<&'a str>,
    lit: bool,
}

impl Line<'_> {
    fn draw(&self, ui: &mut Ui<'_>, call: &arco_proto::ToolCall) -> Option<&'static str> {
        use crate::work_header::{RAIL, ROW, TEXT, token};
        let theme = ui.theme();
        let scale = theme.text_scale;
        let px = RAIL * scale;
        let mark = assets::icon_color_at(ui, self.agent.0, true, theme.muted_foreground, px);
        // The state and the arrow stay beside a long name.
        let room = (ui.available_width() - (TEXT + 130.) * scale).max(48.);
        let mut state = None;
        ui.row()
            .w_fill()
            .min_h(ROW * scale)
            .gap((TEXT - RAIL) * scale)
            .items_center()
            .children(|ui| {
                ui.image(&mark).size(px, px).tooltip(self.agent.1);
                ui.row().max_w(room).children(|ui| {
                    let ink = token("infoForeground");
                    ui.text(self.title)
                        .text_size(13.)
                        .font_medium()
                        .text_color(if self.lit {
                            ink.mix(theme.foreground, 0.35)
                        } else {
                            ink
                        })
                        .truncate()
                        .tooltip(self.title);
                });
                if let Some(outcome) = self.outcome {
                    state = crate::child::draw_outcome(ui, outcome, Some(call), self.why, true);
                    if outcome != Outcome::Completed
                        && let Some(label) = state
                    {
                        let label = ui.text(label).text_size(12.).muted();
                        if let Some(why) = self.why {
                            label.tooltip(why);
                        }
                    }
                }
                if let Some(time) = self.duration {
                    ui.text(time).text_size(11.5).tabular_nums(true).muted();
                }
                if self.lit {
                    ui.text("↗").text_size(13.).muted();
                }
                if let Some(text) = self.description {
                    ui.text(text)
                        .text_size(12.)
                        .muted()
                        .w_fill()
                        .truncate()
                        .tooltip(text);
                }
            });
        state
    }
}
