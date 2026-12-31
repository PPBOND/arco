//! Editing the selected workflow step. Keep transient disclosures local to its UI key.
use super::{
    Act, ConfigCategory, ConfigOption, Editor, Ui, WorkflowStep, WorkflowStepKind, ancestors,
    assets, canvas,
};

pub(super) fn branch(steps: &[WorkflowStep], id: &str) -> Option<(usize, usize)> {
    let parent = steps.iter().find(|s| s.next.iter().any(|n| n == id));
    let peers = steps.iter().filter(|s| match parent {
        Some(p) => p.next.contains(&s.id),
        None => !steps.iter().any(|p| p.next.contains(&s.id)),
    });
    let count = peers.clone().count();
    if count < 2 {
        return None;
    }
    let index = peers.into_iter().position(|s| s.id == id)?;
    Some((index + 1, count))
}

fn group(ui: &mut Ui<'_>, body: impl FnOnce(&mut Ui<'_>)) {
    let theme = ui.theme();
    ui.column()
        .w_fill()
        .gap(0)
        .px(10)
        .py(4)
        .rounded(12)
        .border(1, theme.foreground.alpha(0.09))
        .bg(theme.background)
        .children(body);
}

fn caption(ui: &mut Ui<'_>, key: &'static str) {
    ui.text(assets::t(key))
        .muted()
        .text_size(11.)
        .font_semibold();
}

fn links(
    ui: &mut Ui<'_>,
    back: bool,
    choices: &[(&str, &str)],
    chosen: &[String],
    action: &mut Option<(String, bool)>,
) {
    let theme = ui.theme();
    let (key, icon, ink) = if back {
        ("workflow.sendBackTargets", "undo-2", theme.danger)
    } else {
        ("workflow.onComplete", "corner-down-right", theme.accent)
    };
    let title = assets::t(key);
    let summary = match chosen {
        [] => assets::t(if back {
            "workflow.unset"
        } else {
            "workflow.end"
        })
        .to_owned(),
        [id] => choices
            .iter()
            .find(|(key, _)| *key == id)
            .map_or(id.as_str(), |(_, label)| *label)
            .to_owned(),
        ids if back => assets::t("workflow.sendsBackTo").replace("{n}", &ids.len().to_string()),
        ids => format!("{} × {}", assets::t("workflow.parallel"), ids.len()),
    };
    if choices.is_empty() {
        ui.row()
            .w_fill()
            .h(39)
            .items_center()
            .gap(7)
            .children(|ui| {
                let glyph = assets::icon_color_at(ui, icon, false, ink, 15.);
                ui.image(&glyph).size(15, 15);
                ui.text(title)
                    .text_size(12.5)
                    .font_medium()
                    .truncate()
                    .w_fill();
                ui.text(&summary).text_size(12.).muted();
            });
        return;
    }
    let mut open = ui.local(key, || false);
    let response = ui.action_row(title, None, |ui, r| {
        ui.row()
            .h(39)
            .w_fill()
            .items_center()
            .gap(7)
            .rounded(8)
            .when(r.hovered() || r.focused(), |s| {
                s.bg(theme.foreground.alpha(0.045))
            })
            .children(|ui| {
                let glyph = assets::icon_color_at(ui, icon, false, ink, 15.);
                ui.image(&glyph).size(15, 15);
                ui.text(title).text_size(12.5).font_medium();
                ui.spacer();
                ui.row().max_w(128).children(|ui| {
                    ui.text(&summary)
                        .text_size(12.)
                        .text_color(if chosen.is_empty() {
                            theme.muted_foreground
                        } else {
                            ink
                        })
                        .truncate();
                });
                let chevron = assets::icon_color_at(
                    ui,
                    if open {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    false,
                    theme.muted_foreground,
                    12.,
                );
                ui.image(&chevron).size(12, 12);
            });
    });
    ui.tooltip(&response, &summary);
    if response.clicked() {
        open = !open;
        ui.local_mut(key, || false, |value| *value = open);
    }
    if open {
        if !back {
            ui.text(assets::t("workflow.nextSteps"))
                .text_size(11.)
                .muted()
                .w_fill();
        }
        for &(id, label) in choices {
            ui.key(id, |ui| {
                ui.row().h(32).w_fill().items_center().children(|ui| {
                    let mut on = chosen.iter().any(|s| s == id);
                    if ui.checkbox(&mut on, label).changed() {
                        *action = Some((id.to_owned(), back));
                    }
                });
            });
        }
    }
}

fn select_option(ui: &mut Ui<'_>, step: &mut WorkflowStep, option: &ConfigOption) {
    let access = super::super::access_option(option);
    let alias = match (
        step.agent_id.as_deref().map(arco_proto::harness_of),
        option.id.as_str(),
    ) {
        (Some("codex"), "permissions") => Some("sandbox"),
        (Some("codex"), "sandbox") => Some("permissions"),
        _ => None,
    };
    let current = step
        .options
        .get(&option.id)
        .or_else(|| alias.and_then(|id| step.options.get(id)))
        .map(String::as_str)
        .unwrap_or(if access { "" } else { &option.current_value });
    let mut selected = current;
    let mut values: Vec<_> = option
        .choices
        .iter()
        .map(|c| (c.value.as_str(), c.name.as_str()))
        .collect();
    let fallback;
    if access {
        let default = assets::t("settings.fontScale.default");
        fallback = values
            .iter()
            .find(|(id, _)| *id == option.current_value)
            .map_or_else(
                || default.to_owned(),
                |(_, name)| format!("{name} · {default}"),
            );
        values.insert(0, ("", &fallback));
    }
    if !values.iter().any(|(id, _)| *id == current) {
        values.push((
            current,
            if current.is_empty() {
                assets::t("settings.fontScale.default")
            } else {
                current
            },
        ));
    }
    let mut theme = ui.theme();
    let effective = if current.is_empty() {
        &option.current_value
    } else {
        current
    };
    theme.foreground = if access
        && option
            .choices
            .iter()
            .any(|c| c.value == effective && c.danger)
    {
        theme.danger
    } else {
        theme.accent
    };
    theme.border = theme.foreground.alpha(0.);
    theme.surface = theme.background;
    theme.border_strong = theme.border;
    let changed = ui.with_theme(theme, |ui| {
        ui.select(&mut selected, &values)
            .small()
            .w_fill()
            .aria_label(&option.name)
            .changed()
    });
    if changed {
        let selected = selected.to_owned();
        if let Some(id) = alias {
            step.options.remove(id);
        }
        if access && selected.is_empty() {
            step.options.remove(&option.id);
        } else {
            step.options.insert(option.id.clone(), selected);
        }
    }
}

fn execution(
    ui: &mut Ui<'_>,
    step: &mut WorkflowStep,
    agents: &[(String, String)],
    options: &[ConfigOption],
) {
    caption(ui, "workflow.execution");
    group(ui, |ui| {
        let agent = step.agent_id.clone().unwrap_or_default();
        let current = agent.as_str();
        let name = agents.iter().find(|(id, _)| id == current).map_or_else(
            || match current {
                "codex" => "Codex",
                "claude" => "Claude Code",
                _ => current,
            },
            |(_, name)| name.as_str(),
        );
        let mut change = None;
        let model = options.iter().find(|o| o.category == ConfigCategory::Model);
        ui.row()
            .h(40)
            .w_fill()
            .gap(4)
            .items_center()
            .children(|ui| {
                let trigger = ui
                    .row()
                    .max_w(if model.is_some() { 108. } else { 200. })
                    .children(|ui| {
                        let label = assets::t("workflow.agent");
                        let spoken = if name.is_empty() {
                            label.to_owned()
                        } else {
                            format!("{label} · {name}")
                        };
                        ui.action_row(spoken, None, |ui, r| {
                            let theme = ui.theme();
                            ui.row()
                                .gap(6)
                                .h(32)
                                .rounded(8)
                                .items_center()
                                .when(r.hovered() || r.focused(), |s| s.bg(theme.muted))
                                .children(|ui| {
                                    canvas::mark(ui, Some(current));
                                    ui.text(if name.is_empty() {
                                        assets::t("workflow.agent")
                                    } else {
                                        name
                                    })
                                    .text_size(12.5)
                                    .font_medium()
                                    .truncate();
                                    let glyph = assets::icon_color_at(
                                        ui,
                                        "chevron-down",
                                        false,
                                        theme.muted_foreground,
                                        11.,
                                    );
                                    ui.image(&glyph).size(11, 11);
                                });
                        })
                    });
                ui.dropdown_menu(&trigger).children(|ui| {
                    for (id, label) in agents {
                        let icon = assets::sidebar_agent_icon(ui, id);
                        if ui.menu_item(label).icon(&icon).clicked() && id != current {
                            change = Some(id.clone());
                        }
                    }
                });
                if let Some(model) = model {
                    select_option(ui, step, model);
                } else if let Some((_, label)) =
                    step.options.iter().find(|(id, _)| id.contains("model"))
                {
                    ui.text(label).text_size(12.).muted().truncate().w_fill();
                }
            });
        for option in options
            .iter()
            .filter(|o| model.is_none_or(|m| m.id != o.id))
        {
            ui.separator();
            ui.row()
                .w_fill()
                .h(40)
                .gap(4)
                .items_center()
                .children(|ui| {
                    let label = match option.id.as_str() {
                        "approvalPolicy" => assets::t("composer.approval"),
                        "permissions" | "sandbox" => assets::t("composer.sandbox"),
                        _ if option.category == ConfigCategory::ThoughtLevel => {
                            let glyph = assets::icon_color_at(
                                ui,
                                "brain",
                                false,
                                ui.theme().muted_foreground,
                                15.,
                            );
                            ui.image(&glyph).size(15, 15);
                            assets::t("workflow.effort")
                        }
                        _ => option.name.as_str(),
                    };
                    ui.text(label)
                        .w_fill()
                        .truncate()
                        .font_medium()
                        .text_size(12.5);
                    ui.row()
                        .w(if option.category == ConfigCategory::ThoughtLevel {
                            110
                        } else {
                            150
                        })
                        .children(|ui| select_option(ui, step, option));
                });
        }
        if let Some(agent) = change {
            step.agent_id = Some(agent);
            step.options.clear();
        }
    });
}

fn prompt_copy(kind: WorkflowStepKind) -> (&'static str, &'static str) {
    let (hint, example) = if kind == WorkflowStepKind::Human {
        ("workflow.questionHint", "workflow.questionExample")
    } else {
        ("workflow.promptHint", "workflow.promptExample")
    };
    (assets::t(hint), assets::t(example))
}

fn identity(ui: &mut Ui<'_>, step: &mut WorkflowStep, agents: &[(String, String)]) {
    ui.row().w_fill().gap(6).items_center().children(|ui| {
        let mut title = ui.theme();
        title.font_size = 17.;
        let field = ui.with_theme(title, |ui| {
            ui.text_input(&mut step.title)
                .unframed()
                .w_fill()
                .placeholder(assets::t("workflow.stepTitle"))
                .aria_label(assets::t("workflow.stepTitle"))
                .response()
        });
        if assets::button(ui, "file-pen", assets::t("workflow.stepTitle")) {
            ui.focus(&field);
            ui.select_text(&field, 0..step.title.len());
        }
    });
    let theme = ui.theme();
    let agent_icon = assets::icon_color_at(
        ui,
        "bot",
        false,
        if step.kind == WorkflowStepKind::Agent {
            theme.accent
        } else {
            theme.muted_foreground
        },
        14.,
    );
    let human_icon = assets::icon_color_at(
        ui,
        "hand",
        false,
        if step.kind == WorkflowStepKind::Human {
            theme.warning
        } else {
            theme.muted_foreground
        },
        14.,
    );
    if ui
        .segmented(&mut step.kind)
        .inset(2.)
        .w_fill()
        .aria_label(assets::t("workflow.role"))
        .children(|group| {
            group
                .item(WorkflowStepKind::Agent, assets::t("workflow.agentStep"))
                .icon(&agent_icon);
            group
                .item(WorkflowStepKind::Human, assets::t("workflow.humanStep"))
                .icon(&human_icon);
        })
    {
        if super::super::placeholder(&step.title).is_some()
            || [
                assets::t("workflow.agentStep"),
                assets::t("workflow.branch"),
            ]
            .iter()
            .any(|prefix| {
                step.title
                    .strip_prefix(prefix)
                    .is_some_and(|tail| tail.trim().parse::<usize>().is_ok())
            })
        {
            step.title = assets::t(if step.kind == WorkflowStepKind::Human {
                "workflow.approval"
            } else {
                "workflow.agentStep"
            })
            .to_owned();
        }
        step.agent_id = if step.kind == WorkflowStepKind::Agent {
            agents.first().map(|a| a.0.clone())
        } else {
            None
        };
        step.options.clear();
    }
}

fn model_fields(
    ui: &mut Ui<'_>,
    step: &mut WorkflowStep,
    agents: &[(String, String)],
    options: &std::collections::HashMap<String, super::StepOptions>,
    pending: &std::collections::HashMap<String, super::PendingMenu>,
    policy_agent: bool,
    acts: &mut Vec<Act>,
) {
    if step.kind == WorkflowStepKind::Agent {
        let options = step.agent_id.as_ref().and_then(|a| options.get(a));
        if let Some(agent) = &step.agent_id
            && !pending.contains_key(agent)
            && (options.is_none()
                || options
                    .and_then(|o| o.load)
                    .is_some_and(|key| ui.button(assets::t(key)).small().clicked()))
        {
            acts.push(Act::Options {
                agent: agent.clone(),
                prepare: options.is_some(),
            });
        }
        execution(
            ui,
            step,
            agents,
            options.map_or(&[], |o| o.choices.as_slice()),
        );
        if policy_agent {
            ui.text(assets::t("workflow.antigravityNote"))
                .text_size(11.)
                .muted()
                .w_fill();
        }
    }
}

pub(super) fn inspector(
    ui: &mut Ui<'_>,
    editor: &mut Editor,
    agents: &[(String, String)],
    policy_agent: bool,
    acts: &mut Vec<Act>,
) {
    let Some(id) = editor.selected.as_deref() else {
        return;
    };
    let steps = &editor.template.steps;
    let Some(index) = steps.iter().position(|s| s.id == id) else {
        return;
    };
    let earlier = ancestors(steps, id);
    let (left, rest) = editor.template.steps.split_at_mut(index);
    let (step, right) = rest.split_first_mut().unwrap();
    let mut later = Vec::new();
    let mut targets = Vec::new();
    for other in left.iter().chain(right.iter()) {
        let item = (other.id.as_str(), other.title.as_str());
        let upstream = earlier.contains(&other.id);
        if !upstream {
            later.push(item);
        }
        if upstream || step.send_back.contains(&other.id) {
            targets.push(item);
        }
    }
    let mut remove = false;
    let mut link = None;
    ui.column().w_fill().gap(10).children(|ui| {
        identity(ui, step, agents);
        let task = if step.kind == WorkflowStepKind::Human {
            "workflow.question"
        } else {
            "workflow.task"
        };
        ui.row().w_fill().items_center().gap(6).children(|ui| {
            ui.text(assets::t(task))
                .text_size(13.)
                .font_medium()
                .w_fill();
            let mode = if editor.wide_prompt {
                "item.showLess"
            } else {
                "workflow.expandPrompt"
            };
            let icon = assets::icon_color_at(
                ui,
                if editor.wide_prompt {
                    "panel-right-close"
                } else {
                    "panel-right-open"
                },
                false,
                ui.theme().muted_foreground,
                14.,
            );
            if ui
                .button(assets::t(mode))
                .small()
                .ghost()
                .icon(&icon)
                .icon_size(14.)
                .clicked()
            {
                editor.wide_prompt = !editor.wide_prompt;
                editor.focus_prompt = true;
            }
        });
        let (hint, example) = prompt_copy(step.kind);
        let theme = ui.theme();
        let expanded = editor.wide_prompt;
        let rows = if expanded { 5 } else { 3 };
        let max_rows = if expanded {
            ((ui.window_size().1 - 340.) / 25.).clamp(8., 16.) as u32
        } else {
            8
        };
        ui.column()
            .w_fill()
            .p(11)
            .rounded(12)
            .gap(8)
            .border(1, theme.border_strong)
            .bg(theme.background.mix(theme.surface, 0.45))
            .children(|ui| {
                let field = ui
                    .textarea(&mut step.prompt)
                    .placeholder(example)
                    .multiline(rows)
                    .max_rows(max_rows)
                    .unframed()
                    .aria_label(assets::t(task))
                    .w_fill()
                    .response();
                if std::mem::take(&mut editor.focus_prompt) {
                    ui.focus(&field);
                }
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    if let Some(id) = step.agent_id.as_deref() {
                        canvas::sized_mark(ui, Some(arco_proto::harness_of(id)), 16.);
                        let name = agents
                            .iter()
                            .find(|(agent, _)| agent == id)
                            .map_or(id, |(_, name)| name.as_str());
                        ui.text(name)
                            .text_size(11.5)
                            .muted()
                            .w_fill()
                            .truncate()
                            .tooltip(hint);
                    } else {
                        ui.text(hint).text_size(11.5).muted().w_fill();
                    }
                });
            });
        if editor.template.team.is_some() && step.kind == WorkflowStepKind::Agent {
            if let Some(key) = super::team::agent_fields(
                ui,
                step,
                agents,
                &editor.options,
                &editor.options_pending,
                false,
            ) {
                acts.push(Act::PrepareMenu(key));
            }
        } else {
            model_fields(
                ui,
                step,
                agents,
                &editor.options,
                &editor.options_pending,
                policy_agent,
                acts,
            );
        }
        caption(ui, "workflow.routing");
        group(ui, |ui| {
            links(ui, false, &later, &step.next, &mut link);
            ui.separator();
            links(ui, true, &targets, &step.send_back, &mut link);
            if !step.send_back.is_empty() {
                ui.separator();
                ui.row()
                    .w_fill()
                    .h(38)
                    .gap(6)
                    .items_center()
                    .children(|ui| {
                        ui.text(assets::t("workflow.sendBackLimit"))
                            .text_size(12.)
                            .w_fill();
                        ui.number_input(
                            &mut step.send_back_limit,
                            0..=arco_proto::rpc::MAX_SEND_BACK_LIMIT,
                        )
                        .small()
                        .w(80)
                        .aria_label(assets::t("workflow.sendBackLimit"));
                    });
                if step.kind == WorkflowStepKind::Agent {
                    ui.separator();
                    ui.row().h(36).items_center().children(|ui| {
                        ui.switch(
                            &mut step.carry_feedback,
                            assets::t("workflow.carryFeedback"),
                        );
                    });
                }
            }
        });
        if step.kind == WorkflowStepKind::Agent && !step.send_back.is_empty() {
            ui.text(assets::t("workflow.sendBackHint"))
                .text_size(11.)
                .muted()
                .w_fill();
        }
        ui.row().w_fill().justify_end().children(|ui| {
            let icon =
                assets::icon_color_at(ui, "trash-2", false, ui.theme().muted_foreground, 14.);
            remove = ui
                .button(assets::t("workflow.deleteStep"))
                .icon(&icon)
                .ghost()
                .small()
                .clicked();
        });
    });
    if remove {
        let id = step.id.clone();
        editor.remove(&id);
    } else if let Some((to, back)) = link {
        let id = step.id.clone();
        editor.link_error = !editor.connect(&id, &to, back);
    }
}

pub(super) fn toggle(list: &mut Vec<String>, id: &str) {
    if let Some(at) = list.iter().position(|x| x == id) {
        list.remove(at);
    } else {
        list.push(id.to_owned());
    }
}
