//! A live, read-through view of a mentioned session. Reuse the child subscription
//! and timeline so history pages, tool details and permissions behave like the drawer.
use super::*;
use arco_proto::ThreadStatus;
use std::collections::{HashMap, HashSet};

#[cfg(test)]
#[path = "preview_tests.rs"]
mod tests;

const DIALOG: &str = "mention-task-detail";

#[derive(Clone)]
pub(super) enum Target {
    Child(String),
    Team(String),
}

pub(super) struct Preview {
    owner: u64,
    target: Target,
    selected: Option<String>,
    attached: Option<String>,
    roster: Option<Arc<Roster>>,
    input: Option<cpui::Response>,
    pub(super) error: String,
}

struct Member {
    definition: usize,
    state: usize,
    model: String,
    label: String,
    delivery: bool,
}

/// The definitions, states and effective roster can have different orders. Resolve
/// their IDs once per immutable snapshot, before binding any recipient to a draft.
struct Roster {
    run: RunSnapshot,
    language: &'static str,
    rows: Vec<Member>,
    landing: Option<usize>,
    done: usize,
}

impl Roster {
    fn new(run: &RunSnapshot) -> Self {
        let states: HashMap<_, _> = run
            .steps
            .iter()
            .enumerate()
            .map(|(i, s)| (s.step_id.as_str(), i))
            .collect();
        let members: HashMap<_, _> = run
            .team
            .iter()
            .flat_map(|t| &t.members)
            .map(|m| (m.role_id.as_str(), m))
            .collect();
        let deliveries: HashSet<_> = if run.status == WorkflowRunStatus::Done {
            run.delivery_steps()
                .into_iter()
                .map(|d| d.id.as_str())
                .collect()
        } else {
            HashSet::new()
        };
        let mut rows = Vec::with_capacity(run.steps.len());
        for (definition, def) in run.template.steps.iter().enumerate() {
            let Some(&state) = states.get(def.id.as_str()) else {
                continue;
            };
            let member = members.get(def.id.as_str());
            let model = if def.kind == WorkflowStepKind::Human {
                assets::t("team.you").to_owned()
            } else {
                let options = run
                    .team
                    .as_ref()
                    .and_then(|t| t.settings.get(&def.id))
                    .or_else(|| member.map(|m| &m.options));
                route::model_effort_label(def, options, member.and_then(|m| m.agent_id.as_deref()))
            };
            let delivery = deliveries.contains(def.id.as_str());
            let status = assets::t(canvas::status_key(run.steps[state].status));
            let label = if delivery {
                format!("{} · {} · {status}", assets::t("team.delivery"), def.title)
            } else {
                format!("{} · {status}", def.title)
            };
            rows.push(Member {
                definition,
                state,
                model,
                label,
                delivery,
            });
        }
        // delivery_steps is in template order. Keep that order in both pickers.
        if !deliveries.is_empty() {
            rows.sort_by_key(|row| !row.delivery);
        }
        let landing = if run.status == WorkflowRunStatus::Done {
            rows.iter().position(|row| row.delivery)
        } else {
            active_step(run).and_then(|id| {
                rows.iter()
                    .position(|row| run.steps[row.state].step_id == id)
            })
        };
        Self {
            run: run.clone(),
            language: assets::current_language(),
            rows,
            landing,
            done: completed(run),
        }
    }

    fn chosen(&self, selected: Option<&str>) -> Option<&Member> {
        if let Some(id) = selected {
            return self
                .rows
                .iter()
                .find(|row| self.run.steps[row.state].step_id == id);
        }
        self.landing
            .and_then(|i| self.rows.get(i))
            .or_else(|| self.rows.first())
    }
}

fn active_step(run: &WorkflowRun) -> Option<&str> {
    run.attention
        .first()
        .map(|a| a.step_id.as_str())
        .or_else(|| {
            run.steps
                .iter()
                .find(|s| {
                    matches!(
                        s.status,
                        WorkflowStepStatus::AwaitingInput
                            | WorkflowStepStatus::AwaitingDecision
                            | WorkflowStepStatus::Running
                            | WorkflowStepStatus::Queued
                    )
                })
                .or_else(|| run.steps.first())
                .map(|s| s.step_id.as_str())
        })
}

fn badge(ui: &mut Ui<'_>, status: WorkflowStepStatus) {
    let ink = canvas::status_color(&ui.theme(), status);
    ui.row()
        .px(8)
        .py(3)
        .rounded_full()
        .bg(ink.alpha(0.1))
        .children(|ui| {
            ui.text(assets::t(canvas::status_key(status)))
                .text_size(11.5)
                .font_medium()
                .text_color(ink);
        });
}

impl Conversation {
    pub(crate) fn task_preview_owner(&self) -> Option<u64> {
        self.product
            .workflows
            .task_preview
            .as_ref()
            .map(|p| p.owner)
    }

    pub(crate) fn previewing_task(&self) -> bool {
        self.task_preview_owner() == Some(self.view)
    }

    pub(super) fn show_task_preview(&mut self, ui: &mut Ui<'_>, target: Target) {
        if self.product.workflows.task_preview.is_some() {
            return;
        }
        self.focus_pane(crate::split::pane_of(self.view));
        // CPUI forgets a sheet after a frame without a declaration. Leave its
        // panel open, so the next narrow frame can declare the sheet again.
        self.with_panel(|view| {
            if std::mem::take(&mut view.child.sheet_opened) {
                ui.close_dialog("child-inspector");
            }
            if std::mem::take(&mut view.workspace.sheet_opened) {
                ui.close_dialog("workspace-inspector");
            }
        });
        self.suspend_task_drawer();
        self.product.workflows.task_preview = Some(Preview {
            owner: self.view,
            target,
            selected: None,
            attached: None,
            roster: None,
            input: None,
            error: String::new(),
        });
        ui.open_dialog(DIALOG);
    }

    fn dismiss_preview(&mut self, ui: &mut Ui<'_>) -> Option<Target> {
        ui.close_dialog(DIALOG);
        let preview = self.product.workflows.task_preview.take()?;
        // with_pane falls back to the current pane when the owner was closed.
        // Never restore over a new conversation, even if it has the same child.
        if preview.owner != self.view
            || (self.child.visible() && preview.attached.as_deref() != Some(self.child.id.as_str()))
        {
            if self.split.covered_drawer.take().is_some() {
                self.sync_subscriptions();
            }
            return None;
        }
        self.resume_task_drawer();
        ui.request_repaint();
        Some(preview.target)
    }

    pub(crate) fn draw_task_preview(&mut self, ui: &mut Ui<'_>) -> bool {
        let Some(owner) = self.task_preview_owner() else {
            return false;
        };
        self.with_pane(crate::split::pane_of(owner), |view| {
            crate::instance::within_pane(view.pane_scope(), || view.task_dialog(ui))
        })
    }

    fn task_dialog(&mut self, ui: &mut Ui<'_>) -> bool {
        if !self.previewing_task()
            || self.workflows_open()
            || self.product.settings_page.is_some()
            || !ui.is_dialog_open(DIALOG)
        {
            let _ = self.dismiss_preview(ui);
            return false;
        }
        let mut close = false;
        let mut full = false;
        let workflows = &mut self.product.workflows;
        let preview = workflows.task_preview.as_mut().unwrap();
        let roster = match &preview.target {
            Target::Team(id) => workflows.runs.get(id).map(|run| {
                if preview.roster.as_ref().is_none_or(|r| {
                    !Arc::ptr_eq(&r.run.0, &run.0) || r.language != assets::current_language()
                }) {
                    preview.roster = Some(Arc::new(Roster::new(run)));
                }
                preview.roster.as_ref().unwrap().clone()
            }),
            _ => None,
        };
        let run = roster.as_ref().map(|r| &r.run);
        let child = match &preview.target {
            Target::Child(id) => self
                .product
                .catalogue
                .ids
                .get(id)
                .and_then(|at| self.catalog.get(*at))
                .cloned(),
            _ => None,
        };
        if run.is_none() && child.is_none() {
            let _ = self.dismiss_preview(ui);
            return false;
        }
        let (width, height) = ui.window_size();
        let w = (width - 52.).clamp(270., if run.is_some() { 1152. } else { 920. });
        let compact = height < 560.;
        let h = (height - if compact { 36. } else { 94. })
            .clamp(200., if run.is_some() { 734. } else { 662. });
        let tight = w < 610.;
        let wide = w >= 810. && run.is_some();
        let mut theme = ui.theme();
        theme.scrim = cpui::Color::hex(0x162032).alpha(if theme.is_dark() { 0.66 } else { 0.36 });
        theme.radius_lg = 18.;
        let title = run
            .as_ref()
            .map(|r| r.template.name.as_str())
            .or_else(|| child.as_ref().map(|c| c.title.as_str()))
            .unwrap_or_default();
        let chosen = roster
            .as_ref()
            .and_then(|r| r.chosen(preview.selected.as_deref()));
        let following = preview.selected.is_none();
        let selected = roster.as_deref().zip(chosen).map(|(r, row)| {
            (
                r,
                &r.run.template.steps[row.definition],
                &r.run.steps[row.state],
            )
        });
        let thread = child
            .as_ref()
            .map(|s| s.id.as_str())
            .or_else(|| selected?.2.thread_id.as_deref())
            .filter(|id| !id.is_empty() && *id != self.selected);
        if preview.attached.as_deref() != thread {
            preview.input = None;
            preview.error.clear();
            preview.attached = thread.map(str::to_owned);
            self.switch_task_child(thread);
        }
        ui.with_theme(theme, |ui| {
            ui.dialog(DIALOG)
                .compact()
                .title(title)
                .w(w)
                .children(|ui| {
                    ui.column().w_fill().h(h).gap(0).children(|ui| {
                        ui.row()
                            .w_fill()
                            .items_center()
                            .px(if tight { 12. } else { 20. })
                            .py(if compact { 5. } else { 15. })
                            .gap(11)
                            .children(|ui| {
                                if let Some(c) = &child {
                                    canvas::sized_mark(
                                        ui,
                                        Some(arco_proto::harness_of(&c.agent_id)),
                                        36.,
                                    );
                                } else {
                                    ui.row()
                                        .w(38)
                                        .h(38)
                                        .center()
                                        .rounded(12)
                                        .bg(theme.accent.alpha(0.11))
                                        .children(|ui| {
                                            ui.image(&assets::icon_color_at(
                                                ui,
                                                "layers",
                                                false,
                                                theme.accent,
                                                22.,
                                            ))
                                            .size(22, 22);
                                        });
                                }
                                ui.column().w_fill().gap(4).children(|ui| {
                                    ui.text(title)
                                        .text_size(16.)
                                        .font_semibold()
                                        .truncate()
                                        .w_fill()
                                        .tooltip(title);
                                    if compact {
                                        return;
                                    }
                                    if let Some(r) = &run {
                                        let task = r.task.as_deref().unwrap_or(&r.cwd);
                                        ui.text(task)
                                            .tooltip(task)
                                            .text_size(12.5)
                                            .muted()
                                            .truncate()
                                            .w_fill();
                                    } else if let Some(c) = &child {
                                        let mut info = vec![
                                            self.product
                                                .agents
                                                .iter()
                                                .find(|a| a.id == c.agent_id)
                                                .map_or(c.agent_id.as_str(), |a| a.name.as_str()),
                                        ];
                                        for o in &self.child.options {
                                            if matches!(
                                                o.category,
                                                arco_proto::ConfigCategory::Model
                                                    | arco_proto::ConfigCategory::ThoughtLevel
                                            ) && !o.current_value.is_empty()
                                            {
                                                info.push(
                                                    o.choices
                                                        .iter()
                                                        .find(|v| v.value == o.current_value)
                                                        .map_or(o.current_value.as_str(), |v| {
                                                            v.name.as_str()
                                                        }),
                                                );
                                            }
                                        }
                                        ui.text(info.join("  ·  "))
                                            .text_size(12.5)
                                            .muted()
                                            .truncate()
                                            .w_fill();
                                    }
                                });
                                if let Some(c) = &child {
                                    badge(
                                        ui,
                                        match c.status {
                                            ThreadStatus::Running => WorkflowStepStatus::Running,
                                            ThreadStatus::AwaitingInput => {
                                                WorkflowStepStatus::AwaitingInput
                                            }
                                            ThreadStatus::Idle => WorkflowStepStatus::Done,
                                            ThreadStatus::Error => {
                                                WorkflowStepStatus::NeedsAttention
                                            }
                                        },
                                    );
                                }
                                if !tight {
                                    ui.row().w(1).h(20).bg(theme.border).children(|_| {});
                                }
                                let label = assets::t(if run.is_some() {
                                    "team.openRun"
                                } else {
                                    "workflow.openFull"
                                });
                                let arrow = assets::icon_color_at(
                                    ui,
                                    "square-arrow-out-up-right",
                                    false,
                                    if tight {
                                        theme.foreground
                                    } else {
                                        theme.accent_foreground
                                    },
                                    14.,
                                );
                                full = if tight {
                                    ui.button(label)
                                        .icon(&arrow)
                                        .icon_only()
                                        .ghost()
                                        .tooltip(label)
                                        .clicked()
                                } else {
                                    ui.button(label)
                                        .icon_end(&arrow)
                                        .icon_end_size(14.)
                                        .small()
                                        .primary()
                                        .clicked()
                                };
                                close = assets::button(ui, "x", assets::t("common.close"));
                            });
                        ui.separator();
                        let mut choose = None;
                        if !wide && let Some(r) = &roster {
                            ui.row()
                                .w_fill()
                                .items_center()
                                .px(14)
                                .py(if compact { 3. } else { 9. })
                                .gap(10)
                                .children(|ui| {
                                    ui.text(format_args!("{}/{}", r.done, r.run.steps.len()))
                                        .text_size(12.)
                                        .tabular_nums(true)
                                        .font_semibold()
                                        .text_color(theme.accent);
                                    let items = r
                                        .rows
                                        .iter()
                                        .map(|row| {
                                            (
                                                r.run.steps[row.state].step_id.as_str(),
                                                row.label.as_str(),
                                            )
                                        })
                                        .collect::<Vec<_>>();
                                    let mut pick =
                                        selected.map_or("", |(_, def, _)| def.id.as_str());
                                    if ui
                                        .select(&mut pick, &items)
                                        .aria_label(assets::t("team.rolesTitle"))
                                        .small()
                                        .w_fill()
                                        .changed()
                                    {
                                        choose = Some(pick.into());
                                    }
                                });
                        }
                        let board = theme.surface.mix(
                            theme.foreground,
                            if theme.is_dark() { 0.042 } else { 0.033 },
                        );
                        ui.row()
                            .fill()
                            .gap(0)
                            .bg(board)
                            .rounded_b(18)
                            .children(|ui| {
                                if wide && let Some(r) = &roster {
                                    choose = member_list(ui, r, chosen);
                                }
                                let embedded = run.is_some();
                                let margin = if embedded && !compact {
                                    if tight { 7. } else { 12. }
                                } else {
                                    0.
                                };
                                ui.column()
                                    .fill()
                                    .gap(0)
                                    .pt(margin)
                                    .pb(margin)
                                    .pr(margin)
                                    .pl(if wide { 0. } else { margin })
                                    .children(|ui| {
                                        ui.column()
                                            .fill()
                                            .gap(0)
                                            .rounded(if embedded { 14. } else { 0. })
                                            .rounded_b(if embedded { 14. } else { 18. })
                                            .bg(theme.surface)
                                            .border(if embedded { 1. } else { 0. }, theme.border)
                                            .overflow_hidden()
                                            .children(|ui| {
                                                if !compact
                                                    && let (Some((_, def, state)), Some(row)) =
                                                        (selected, chosen)
                                                {
                                                    ui.row()
                                                        .items_center()
                                                        .w_fill()
                                                        .px(17)
                                                        .py(13)
                                                        .gap(10)
                                                        .children(|ui| {
                                                            canvas::sized_mark(
                                                                ui,
                                                                def.agent_id
                                                                    .as_deref()
                                                                    .map(arco_proto::harness_of),
                                                                27.,
                                                            );
                                                            ui.text(&def.title)
                                                                .text_size(14.5)
                                                                .font_semibold()
                                                                .truncate();
                                                            if !tight {
                                                                ui.text(&row.model)
                                                                    .text_size(12.)
                                                                    .muted()
                                                                    .truncate()
                                                                    .w_fill();
                                                                if let Some(m) = state
                                                                    .metrics
                                                                    .as_ref()
                                                                    .filter(|m| m.elapsed_ms > 0)
                                                                {
                                                                    ui.text(route::format_elapsed(
                                                                        m.elapsed_ms,
                                                                    ))
                                                                    .tabular_nums(true)
                                                                    .text_size(11.5)
                                                                    .muted();
                                                                }
                                                            } else {
                                                                ui.spacer();
                                                            }
                                                            badge(ui, state.status);
                                                        });
                                                    ui.separator();
                                                }
                                                ui.column()
                                                    .fill()
                                                    .gap(0)
                                                    .px(if tight { 0. } else { 9. })
                                                    .pt(5)
                                                    .pb(6)
                                                    .children(|ui| {
                                                        self.preview_history(
                                                            ui,
                                                            thread.is_some_and(|id| {
                                                                id == self.child.id
                                                            }),
                                                            child.as_ref(),
                                                            selected,
                                                            h,
                                                        );
                                                        if let Some(target) =
                                                            thread.filter(|id| *id == self.child.id)
                                                        {
                                                            let member =
                                                                selected.map(|(_, def, _)| def);
                                                            let recipient = member
                                                                .map_or(title, |def| {
                                                                    def.title.as_str()
                                                                });
                                                            let finished = selected.is_some_and(
                                                                |(_, _, state)| {
                                                                    state.status
                                                                        == WorkflowStepStatus::Done
                                                                },
                                                            );
                                                            let unknown = selected.is_some_and(
                                                                |(r, _, state)| {
                                                                    r.run.team.as_ref().is_some_and(
                                                                        |t| {
                                                                            t.unknown_delivery
                                                                                .contains(
                                                                                    &state.step_id,
                                                                                )
                                                                        },
                                                                    )
                                                                },
                                                            );
                                                            let engaged = ui.key(
                                                                ("task-reply", target),
                                                                |ui| {
                                                                    self.preview_reply(
                                                                        ui, target, recipient,
                                                                        finished, unknown,
                                                                    )
                                                                },
                                                            );
                                                            if engaged
                                                                && choose.is_none()
                                                                && let Some(step) = member
                                                                && following
                                                            {
                                                                choose = Some(step.id.clone());
                                                            }
                                                        }
                                                    });
                                            });
                                    });
                            });
                        if let Some(id) = choose
                            && let Some(preview) = &mut self.product.workflows.task_preview
                        {
                            preview.selected = Some(id);
                            ui.request_repaint();
                        }
                    });
                });
        });
        if close || full || ui.dialog_dismissed(DIALOG) {
            let target = self.dismiss_preview(ui);
            if full && let Some(target) = target {
                match target {
                    Target::Child(id) => self.open(id),
                    Target::Team(id) => self.open_workflows(Page::Run(id)),
                }
            }
        }
        true
    }

    fn preview_history(
        &mut self,
        ui: &mut Ui<'_>,
        has_thread: bool,
        child: Option<&arco_proto::ThreadSummary>,
        selected: Option<(&Roster, &WorkflowStep, &WorkflowStepState)>,
        h: f32,
    ) {
        if has_thread && !self.child.id.is_empty() {
            // A long excerpt shown during the open shares the history viewport.
            // Leave the recipient, composer and follow-up notice outside its clip.
            ui.column().fill().gap(0).overflow_hidden().children(|ui| {
                if !self.child.ready_to_send() {
                    let excerpt = child
                        .and_then(|c| c.preview.as_deref())
                        .or_else(|| selected.and_then(|(_, _, state)| state.result.as_deref()));
                    if let Some(text) = excerpt {
                        ui.scroll().w_fill().max_h(h * 0.46).children(|ui| {
                            ui.column().w_fill().p(16).children(|ui| {
                                ui.text(text).text_size(13.).w_fill().selectable();
                            });
                        });
                    }
                }
                self.child_ui(ui);
            });
        } else if let Some((r, def, state)) = selected {
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().p(16).gap(12).children(|ui| {
                    ui.text(&def.prompt).w_fill().selectable();
                    if let Some(text) = &state.result {
                        ui.text(text).w_fill().selectable();
                    }
                    if def.kind == WorkflowStepKind::Human {
                        for row in &r.rows {
                            let def = &r.run.template.steps[row.definition];
                            let state = &r.run.steps[row.state];
                            if def.kind == WorkflowStepKind::Agent
                                && let Some(body) = &state.result
                            {
                                ui.text(&def.title).font_semibold().w_fill();
                                ui.text(body).w_fill().selectable();
                            }
                        }
                    }
                });
            });
        }
    }
}

fn member_list(ui: &mut Ui<'_>, roster: &Roster, chosen: Option<&Member>) -> Option<String> {
    let theme = ui.theme();
    let run = &roster.run;
    let done = roster.done;
    let mut choose = None;
    ui.column().h_fill().w(274).gap(8).p(13).children(|ui| {
        ui.column().w_fill().px(9).py(7).gap(10).children(|ui| {
            ui.row().w_fill().items_center().gap(7).children(|ui| {
                ui.text(assets::t("team.rolesTitle"))
                    .font_semibold()
                    .text_size(13.)
                    .w_fill()
                    .truncate();
                ui.text(format_args!("{done} / {}", run.steps.len()))
                    .tabular_nums(true)
                    .muted()
                    .text_size(12.);
            });
            ui.row().w_fill().h(5).gap(3).children(|ui| {
                for state in &run.steps {
                    let color = if state.status == WorkflowStepStatus::Pending {
                        theme.foreground.alpha(0.13)
                    } else {
                        canvas::status_color(&theme, state.status)
                    };
                    ui.row().h(4).w_fill().bg(color).rounded(2).children(|_| {});
                }
            });
        });
        ui.scroll().fill().children(|ui| {
            ui.column().w_fill().gap(5).pr(4).children(|ui| {
                for row in &roster.rows {
                    let def = &run.template.steps[row.definition];
                    let state = &run.steps[row.state];
                    let active = chosen.is_some_and(|c| c.state == row.state);
                    ui.key(&def.id, |ui| {
                        let response = ui.action_row(&def.title, Some(active), |ui, response| {
                            let hovered = response.hovered() || response.focused();
                            let bg = if active {
                                theme.surface
                            } else if hovered {
                                theme.foreground.alpha(0.055)
                            } else {
                                theme.surface.alpha(0.)
                            };
                            let edge = if active {
                                theme.accent.alpha(0.44)
                            } else {
                                theme.border.alpha(0.)
                            };
                            ui.row()
                                .items_center()
                                .w_fill()
                                .gap(9)
                                .px(10)
                                .py(11)
                                .rounded(12)
                                .bg(bg)
                                .border(1, edge)
                                .children(|ui| {
                                    canvas::sized_mark(
                                        ui,
                                        def.agent_id.as_deref().map(arco_proto::harness_of),
                                        30.,
                                    );
                                    ui.column().w_fill().gap(4).children(|ui| {
                                        ui.text(&def.title)
                                            .font_semibold()
                                            .text_size(13.)
                                            .text_color(if active {
                                                theme.accent
                                            } else {
                                                theme.foreground
                                            })
                                            .truncate()
                                            .w_fill();
                                        if row.delivery {
                                            ui.text(assets::t("team.delivery"))
                                                .text_size(11.5)
                                                .text_color(theme.accent);
                                        }
                                        ui.text(&row.model)
                                            .text_size(11.5)
                                            .muted()
                                            .truncate()
                                            .w_fill();
                                    });
                                    let glyph = match state.status {
                                        WorkflowStepStatus::Done => "circle-check",
                                        WorkflowStepStatus::AwaitingDecision
                                        | WorkflowStepStatus::AwaitingInput => "hand",
                                        WorkflowStepStatus::NeedsAttention
                                        | WorkflowStepStatus::Rejected => "circle-alert",
                                        WorkflowStepStatus::Stopped => "ban",
                                        WorkflowStepStatus::Pending => "ellipsis",
                                        _ => "history",
                                    };
                                    ui.image(&assets::icon_color_at(
                                        ui,
                                        glyph,
                                        false,
                                        canvas::status_color(&theme, state.status),
                                        15.,
                                    ))
                                    .size(15, 15);
                                });
                        });
                        ui.tooltip(&response, &row.label);
                        if response.clicked() {
                            choose = Some(def.id.clone());
                        }
                    });
                }
            });
        });
        ui.row()
            .px(10)
            .py(6)
            .w_fill()
            .items_center()
            .gap(7)
            .children(|ui| {
                ui.image(&assets::icon_color_at(
                    ui,
                    "folder",
                    false,
                    theme.muted_foreground,
                    14.,
                ))
                .size(14, 14);
                let name = run
                    .cwd
                    .trim_end_matches(['/', '\\'])
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or_default();
                ui.text(name)
                    .text_size(12.)
                    .muted()
                    .truncate()
                    .w_fill()
                    .tooltip(&run.cwd);
            });
    });
    choose
}

impl Conversation {
    /// The preview borrows the actual session draft. A queued reply has the same
    /// receipt and recovery rules as a follow-up in the full workflow session.
    fn preview_reply(
        &mut self,
        ui: &mut Ui<'_>,
        id: &str,
        recipient: &str,
        finished: bool,
        unknown: bool,
    ) -> bool {
        let Some(thread) = self
            .product
            .catalogue
            .ids
            .get(id)
            .and_then(|i| self.catalog.get(*i))
        else {
            return false;
        };
        if !thread.resumable && !thread.live {
            ui.text(assets::t("thread.readOnly")).muted().text_size(12.);
            return false;
        }
        let busy = matches!(
            thread.status,
            ThreadStatus::Running | ThreadStatus::AwaitingInput
        );
        let steer = busy
            && (thread.parent_led
                || (thread.can_accept_direct_input.unwrap_or(thread.live)
                    && thread.resumable
                    && self
                        .product
                        .agents
                        .iter()
                        .any(|a| a.id == thread.agent_id && a.capabilities.mid_turn_input)));
        let mode = if busy {
            self.running_send_mode(steer, ui.input().command)
        } else {
            "queue"
        };
        let action = assets::t(if !busy {
            "composer.send"
        } else if mode == "steer" {
            "composer.steer"
        } else {
            "composer.queue"
        });
        let pending = self.product.pending_sends.contains(id);
        let blocked = unknown || self.product.recovery.contains_key(id);
        let ready = self.child.ready_to_send()
            && self.product.connected
            && !self.child.access_pending
            && !pending
            && !blocked
            && !self.drafts_send_blocked(id);
        let Some(preview) = self.product.workflows.task_preview.as_mut() else {
            return false;
        };
        let focused = preview.input.as_ref().is_some_and(|r| ui.is_focused(r));
        let enter = focused
            && ui.input().preedit.is_empty()
            && !ui.input().shift
            && ui.take_key(cpui::Key::Enter);
        let theme = ui.theme();
        let mut empty = String::new();
        let draft = self.drafts.get_mut(id).unwrap_or(&mut empty);
        let mut changed = false;
        let mut send = false;
        let mut engaged = focused;
        let compact = ui.window_size().1 < 560.;
        let max_rows = if ui.window_size().1 < 380. {
            1
        } else if compact {
            3
        } else if ui.window_size().1 < 740. {
            5
        } else {
            8
        };
        ui.column()
            .w_fill()
            .px(if compact { 6. } else { 9. })
            .pt(5)
            .pb(8)
            .gap(5)
            .children(|ui| {
                if !preview.error.is_empty() || blocked {
                    let error = if blocked {
                        assets::t("team.notDeliveredHint")
                    } else {
                        &preview.error
                    };
                    ui.text(error)
                        .text_size(12.)
                        .text_color(theme.danger)
                        .w_fill()
                        .line_clamp(2);
                }
                ui.column()
                    .w_fill()
                    .px(13)
                    .py(if compact { 6. } else { 10. })
                    .gap(6)
                    .rounded(15)
                    .bg(theme.surface)
                    .border(
                        1,
                        if focused {
                            theme.accent.alpha(0.62)
                        } else {
                            theme.border_strong
                        },
                    )
                    .ring(3, theme.accent.alpha(if focused { 0.06 } else { 0. }))
                    .children(|ui| {
                        let to = format!("{} · {recipient}", assets::t("workflow.onlyTo"));
                        ui.row().w_fill().gap(6).items_center().children(|ui| {
                            ui.image(&assets::icon_color_at(
                                ui,
                                "corner-down-right",
                                false,
                                theme.accent,
                                13.,
                            ))
                            .size(13, 13);
                            ui.text(&to)
                                .text_size(11.5)
                                .text_color(theme.accent)
                                .font_medium()
                                .truncate()
                                .w_fill()
                                .tooltip(&to);
                            if self.child.queued > 0 {
                                ui.text(format_args!(
                                    "{} · {}",
                                    assets::t("composer.queued"),
                                    self.child.queued
                                ))
                                .text_size(11.5)
                                .muted();
                            }
                        });
                        ui.row().w_fill().gap(9).items_center().children(|ui| {
                            let label = assets::t("composer.send");
                            let field = ui
                                .textarea(draft)
                                .aria_label(label)
                                .placeholder(format!("{label} · {recipient}"))
                                .w_fill()
                                .multiline(if compact { 1 } else { 2 })
                                .max_rows(max_rows)
                                .unframed()
                                .disabled(pending)
                                .response();
                            ui.aria_description(&field, &to);
                            changed = field.changed();
                            engaged |= changed || ui.is_focused(&field) || !draft.is_empty();
                            preview.input = Some(field);
                            if pending {
                                crate::activity::loading(ui, 16.);
                            }
                            if busy {
                                ui.text(action).text_size(11.5).muted().truncate();
                            }
                            let enabled = ready && !draft.trim().is_empty();
                            send = crate::chat::send_button(ui, action, enabled, false)
                                || enter && enabled;
                        });
                    });
                if finished {
                    ui.text(assets::t("workflow.followUp"))
                        .muted()
                        .text_size(11.5)
                        .w_fill();
                }
            });
        if send {
            preview.error.clear();
        }
        if changed {
            if !empty.is_empty() {
                self.drafts.insert(id.into(), empty);
            } else if self.drafts.get(id).is_some_and(String::is_empty) {
                self.drafts.remove(id);
            }
            self.mark_draft(id);
        }
        if send && let Some(text) = self.drafts.get(id).cloned() {
            self.send_workflow_text(id.into(), text, mode);
        }
        engaged
    }
}
