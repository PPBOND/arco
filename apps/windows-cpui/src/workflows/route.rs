//! Cospan-inspired vertical stage topology for a team: preview in the editor and live execution
//! feedback in a run. Every stage shares one left-aligned spine so rails, parallel brackets,
//! role rows, models with reasoning effort, and real durations stay aligned at any window width.

use std::collections::BTreeMap;

use arco_proto::rpc::{
    TEAM_ACCEPTANCE, TEAM_AUTHOR, TEAM_COORDINATOR, TeamRoute, WorkflowRun, WorkflowRunStatus,
    WorkflowStep, WorkflowStepKind, WorkflowStepStatus as S, WorkflowTeam, WorkflowTeamMode,
};
use cpui::{Color, LineCap, Path, StrokeStyle, Ui};

use super::canvas;
use crate::assets;

const SPINE_W: f32 = 20.;
const SPINE_X: f32 = 10.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum StageTone {
    Preview,
    Pending,
    Active,
    Waiting,
    Attention,
    Done,
    Skipped,
}

struct Node<'a> {
    step: &'a WorkflowStep,
    /// Agent and options as confirmed for a run, or as saved in the template.
    agent: Option<&'a str>,
    model_effort: String,
    status: Option<S>,
    rounds: u32,
    elapsed_ms: u64,
    cwd: Option<&'a str>,
    skipped: bool,
    optional: bool,
    result: bool,
    /// Optional compact right-hand tag (e.g. review verdict or send-back count).
    tag: Option<(String, Color)>,
    /// A role of a run with no step yet, skipped or not reached: it opens nothing.
    inert: bool,
}

/// Formats `model · effort` from `canvas::option_labels`, avoiding cloning step prompts on the
/// preview fast path.
pub(super) fn model_effort_label(
    step: &WorkflowStep,
    override_options: Option<&BTreeMap<String, String>>,
    agent_override: Option<&str>,
) -> String {
    let (model, effort) = canvas::inference_labels(override_options.unwrap_or(&step.options));
    let model_text = model
        .map(canvas::display_model)
        .or_else(|| {
            agent_override
                .or(step.agent_id.as_deref())
                .map(canvas::display_model)
        })
        .unwrap_or_default();
    let effort_text = effort
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(canvas::first_upper);
    match (model_text.is_empty(), effort_text) {
        (false, Some(effort)) => format!("{model_text} · {effort}"),
        (false, None) => model_text,
        (true, Some(effort)) => effort,
        (true, None) => String::new(),
    }
}

/// Formats a real recorded duration in milliseconds. Returns an empty string when zero.
pub(super) fn format_elapsed(ms: u64) -> String {
    if ms == 0 {
        String::new()
    } else if ms < 1000 {
        format!("{ms}ms")
    } else {
        crate::history_actions::format_duration(ms)
    }
}

/// Group by forward dependencies, preserving the saved order inside each stage.
/// Send-backs are annotations, never prerequisites for the first pass.
pub(super) fn custom_stages(steps: &[WorkflowStep]) -> Vec<Vec<usize>> {
    let index: BTreeMap<_, _> = steps
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();
    let mut incoming = vec![0usize; steps.len()];
    for target in steps.iter().flat_map(|s| &s.next) {
        if let Some(&i) = index.get(target.as_str()) {
            incoming[i] += 1;
        }
    }
    let mut stages = Vec::new();
    let mut group: Vec<_> = (0..steps.len()).filter(|&i| incoming[i] == 0).collect();
    while !group.is_empty() {
        let mut next = Vec::new();
        for &i in &group {
            for id in &steps[i].next {
                if let Some(&j) = index.get(id.as_str()) {
                    incoming[j] -= 1;
                    if incoming[j] == 0 {
                        next.push(j);
                    }
                }
            }
        }
        stages.push(group);
        // Match the saved order even when different parents release siblings.
        next.sort_unstable();
        group = next;
    }
    // Keep every card accessible even in a malformed draft.
    let rest: Vec<_> = (0..steps.len()).filter(|&i| incoming[i] > 0).collect();
    if !rest.is_empty() {
        stages.push(rest);
    }
    stages
}

pub(super) fn custom_route(
    ui: &mut Ui<'_>,
    steps: &[WorkflowStep],
    run: Option<&WorkflowRun>,
    selected: Option<&str>,
    coordinated: bool,
) -> Option<String> {
    let stages = custom_stages(steps);
    let mut clicked = None;
    let theme = ui.theme();
    ui.column().w_fill().gap(8).children(|ui| {
        if !coordinated {
            header_strip(ui, run, stages.len());
        } else {
            ui.text(assets::t("team.delivery"))
                .font_semibold()
                .text_size(13.);
        }
        if steps.is_empty() {
            ui.column()
                .w_fill()
                .py(22)
                .gap(8)
                .items_center()
                .children(|ui| {
                    let mark =
                        assets::icon_color_at(ui, "layers", false, theme.muted_foreground, 22.);
                    ui.image(&mark).size(22, 22);
                    ui.text(assets::t("team.emptyCustom"))
                        .text_size(12.)
                        .muted()
                        .w_fill();
                });
            return;
        }
        let names = |ids: &[String]| {
            ids.iter()
                .filter_map(|id| steps.iter().find(|s| s.id == *id))
                .map(|s| s.title.as_str())
                .collect::<Vec<_>>()
                .join(" · ")
        };
        for (at, group) in stages.iter().enumerate() {
            let state = |i: usize| run.and_then(|r| super::step_state(r, i, &steps[i]));
            let statuses: Vec<_> = group.iter().map(|&i| state(i).map(|s| s.status)).collect();
            let tone = if run.is_some() {
                stage_tone(&statuses, false)
            } else {
                StageTone::Preview
            };
            let title = assets::t("team.stage")
                .replace("{n}", &(at + 1).to_string())
                .replace("{total}", &stages.len().to_string());
            let parallel = group.len() > 1;
            draw_stage(
                ui,
                tone,
                &title,
                if parallel {
                    assets::t("workflow.parallel")
                } else {
                    ""
                },
                None,
                at + 1 < stages.len(),
                |ui| {
                    for &i in group {
                        let step = &steps[i];
                        let current = state(i);
                        let options =
                            run.and_then(|r| super::team_run::effective_options(r, &step.id));
                        let node = Node {
                            step,
                            agent: step.agent_id.as_deref(),
                            model_effort: if step.kind == WorkflowStepKind::Human {
                                assets::t("team.you").into()
                            } else {
                                model_effort_label(step, options, None)
                            },
                            status: current.map(|s| s.status),
                            rounds: current.map_or(0, |s| s.rounds),
                            elapsed_ms: current
                                .and_then(|s| s.metrics.as_ref())
                                .map_or(0, |m| m.elapsed_ms),
                            cwd: current.and_then(|s| s.cwd.as_deref()),
                            skipped: false,
                            optional: false,
                            result: false,
                            inert: false,
                            tag: (!step.send_back.is_empty()).then(|| {
                                (
                                    format!(
                                        "{}/{}",
                                        current.map_or(0, |s| s.send_back_used),
                                        step.send_back_limit
                                    ),
                                    theme.muted_foreground,
                                )
                            }),
                        };
                        if ui.key(&step.id, |ui| draw_role_row(ui, &node, selected, parallel)) {
                            clicked = Some(step.id.clone());
                        }
                        if !step.next.is_empty()
                            && (parallel
                                || step.next.len() > 1
                                || stages.get(at + 1).is_some_and(|next| {
                                    next.len() != 1 || steps[next[0]].id != step.next[0]
                                }))
                        {
                            branch_note(
                                ui,
                                "corner-down-right",
                                &format!(
                                    "{} → {}",
                                    assets::t("workflow.onComplete"),
                                    names(&step.next)
                                ),
                                theme.muted_foreground,
                            );
                        }
                        if !step.send_back.is_empty() {
                            branch_note(
                                ui,
                                "undo-2",
                                &format!(
                                    "{} → {}",
                                    assets::t("workflow.back"),
                                    names(&step.send_back)
                                ),
                                theme.danger,
                            );
                        }
                    }
                },
            );
        }
        footer_hint(ui, run);
    });
    clicked
}

/// Draws the route and returns the role the user clicked.
pub(super) fn route(
    ui: &mut Ui<'_>,
    team: &WorkflowTeam,
    mode: WorkflowTeamMode,
    run: Option<&WorkflowRun>,
    selected: Option<&str>,
) -> Option<String> {
    let rt = run.and_then(|r| r.team.as_ref());
    let selection = rt.and_then(|t| t.selection.as_ref());
    let policy = rt.and_then(|t| t.policy.as_ref());
    let writers = policy.is_some_and(|p| p.writers.is_some());
    let direct_no_writers = !writers
        && selection.is_some_and(Vec::is_empty)
        && policy.is_some_and(|p| p.route == TeamRoute::Direct);
    let has_coordinator = rt.is_none_or(|t| {
        t.members.iter().any(|m| m.role_id == TEAM_COORDINATOR)
            || (t.members.is_empty()
                && run.is_some_and(|r| r.steps.iter().any(|s| s.step_id == TEAM_COORDINATOR)))
    });
    let none_chosen = selection.is_some_and(Vec::is_empty);

    let make = |step: &WorkflowStep, agent_from: &WorkflowStep| {
        let member = rt.and_then(|t| t.members.iter().find(|m| m.role_id == step.id));
        let (agent, override_opts) = match member {
            Some(m) => (
                m.agent_id.clone(),
                Some(
                    rt.and_then(|t| t.settings.get(&step.id))
                        .unwrap_or(&m.options),
                ),
            ),
            None => (agent_from.agent_id.clone(), None),
        };
        let state = run.and_then(|r| r.steps.iter().find(|s| s.step_id == step.id));
        let label = if step.kind == WorkflowStepKind::Human {
            assets::t("team.you").to_owned()
        } else {
            model_effort_label(agent_from, override_opts, agent.as_deref())
        };
        (
            agent,
            label,
            state.map(|s| s.status),
            state.map_or(0, |s| s.rounds),
            state
                .and_then(|s| s.metrics.as_ref())
                .map_or(0, |m| m.elapsed_ms),
            state.and_then(|s| s.cwd.clone()),
            run.is_some() && state.is_none(),
        )
    };

    let limit = |step: &WorkflowStep| {
        run.and_then(|r| r.template.steps.iter().find(|s| s.id == step.id))
            .map_or(step.send_back_limit, |s| s.send_back_limit)
    };
    let result_of = |id: &str| {
        rt.and_then(|t| t.result_step.as_deref()) == Some(id)
            && run.is_some_and(|r| {
                r.steps
                    .iter()
                    .any(|s| s.step_id == id && s.status == S::Done)
            })
    };

    let theme = ui.theme();
    let mut clicked = None;

    // Collect parallel steps for Stage 1 (either parallel writers or team specialists).
    let dispatched = selection.is_some() && policy.is_some_and(|p| p.route == TeamRoute::Delegate);
    let required = |id: &str| {
        // Delegated job ids are local to this run. The required flag belongs
        // to the original specialist that owns the assignment.
        let selected = selection.and_then(|ids| ids.iter().position(|s| s == id));
        let source = selected
            .and_then(|i| rt?.assignments.get(i))
            .map_or(id, |a| a.role.as_str());
        team.participates(source, mode) && team.required(source)
    };
    let parallel_steps: Vec<&WorkflowStep> = if direct_no_writers {
        Vec::new()
    } else if let Some(run) = run.filter(|_| writers) {
        run.template
            .steps
            .iter()
            .zip(&run.steps)
            .filter(|(d, s)| s.cwd.is_some() || required(&d.id))
            .map(|(d, _)| d)
            .collect()
    } else {
        team.specialists
            .iter()
            .filter(|s| team.participates(&s.id, mode))
            .filter(|s| !dispatched || selection.is_some_and(|ids| ids.contains(&s.id)))
            .collect()
    };

    let pinned = parallel_steps.iter().filter(|s| required(&s.id)).count();
    let has_pins = pinned > 0;
    let show_orchestrate = has_coordinator || !parallel_steps.is_empty();

    ui.column().w_fill().gap(8).children(|ui| {
        let exchange = team.consensus == Some(true)
            && (run.is_none_or(|r| {
                r.template
                    .steps
                    .iter()
                    .any(|s| s.id == team.synthesis.id && !s.send_back.is_empty())
            }));
        if mode != WorkflowTeamMode::Custom {
            header_strip(
                ui,
                run,
                if mode == WorkflowTeamMode::Analysis {
                    2
                } else {
                    3 + usize::from(exchange)
                },
            );
        }
        // Stage 1: Orchestrate (coordinator + parallel specialists/writers).
        if show_orchestrate {
            let mut stage1_statuses: Vec<Option<S>> = Vec::new();
            let mut stage1_ms: u64 = 0;

            let coord_data = has_coordinator.then(|| make(&team.coordinator, &team.coordinator));
            if let Some((_, _, status, _, ms, _, _)) = &coord_data {
                stage1_statuses.push(*status);
                stage1_ms = stage1_ms.saturating_add(*ms);
            }
            let par_data: Vec<_> = parallel_steps
                .iter()
                .map(|step| {
                    let data = make(step, step);
                    let skipped = !writers && selection.is_some_and(|ids| !ids.contains(&step.id));
                    if !skipped {
                        if selection.is_some() || writers {
                            stage1_statuses.push(data.2);
                        }
                        stage1_ms = stage1_ms.saturating_add(data.4);
                    }
                    (*step, data, skipped)
                })
                .collect();

            let selected_count = par_data.iter().filter(|(_, _, skipped)| !skipped).count();
            let tone = if run.is_none() {
                StageTone::Preview
            } else {
                stage_tone(&stage1_statuses, false)
            };
            let title = if !has_coordinator && writers {
                assets::t("team.parallelOptions")
            } else if !has_coordinator {
                assets::t("team.specialists")
            } else {
                assets::t("route.stageOrchestrate")
            };
            let subtitle = if run.is_none() && has_pins {
                format!(
                    "{} · {pinned}/{}",
                    assets::t("team.mustJoin"),
                    parallel_steps.len()
                )
            } else if run.is_none() {
                assets::t("route.optionalCount").replace("{n}", &parallel_steps.len().to_string())
            } else if none_chosen && !writers {
                assets::t("team.noneSelected").to_owned()
            } else if writers || selection.is_some() {
                assets::t("route.parallelCount").replace("{n}", &selected_count.to_string())
            } else {
                assets::t("team.choosing").replace("{n}", &parallel_steps.len().to_string())
            };
            let right = stage_right(run, tone, stage1_ms);

            draw_stage(ui, tone, title, &subtitle, right.as_deref(), true, |ui| {
                if let Some((agent, model_effort, status, rounds, elapsed_ms, cwd, inert)) =
                    &coord_data
                {
                    let n = Node {
                        step: &team.coordinator,
                        agent: agent.as_deref(),
                        model_effort: model_effort.clone(),
                        status: *status,
                        rounds: *rounds,
                        elapsed_ms: *elapsed_ms,
                        cwd: cwd.as_deref(),
                        skipped: false,
                        optional: false,
                        result: result_of(TEAM_COORDINATOR),
                        tag: None,
                        inert: *inert,
                    };
                    if ui.key(&team.coordinator.id, |ui| {
                        draw_role_row(ui, &n, selected, false)
                    }) {
                        clicked = Some(team.coordinator.id.clone());
                    }
                    // Direct-answer branch hint in Analysis mode.
                    if !has_pins
                        && mode == WorkflowTeamMode::Analysis
                        && (selection.is_none() || none_chosen)
                    {
                        let ink = if none_chosen {
                            theme.success.mix(theme.foreground, 0.22)
                        } else {
                            theme.muted_foreground
                        };
                        branch_note(ui, "corner-down-right", assets::t("team.directAnswer"), ink);
                    }
                }

                if !par_data.is_empty() {
                    let group_label = assets::t(if has_pins {
                        "team.role.specialist"
                    } else if writers {
                        "team.parallelOptions"
                    } else {
                        "team.specialists"
                    });
                    let group_state = if selection.is_none() && has_pins {
                        format!(
                            "{} {pinned}/{}",
                            assets::t("team.mustJoin"),
                            parallel_steps.len()
                        )
                    } else if selection.is_none() && !writers {
                        assets::t("team.ifSelected").to_owned()
                    } else if none_chosen && !writers {
                        assets::t("team.noneSelected").to_owned()
                    } else {
                        assets::t("route.parallelCount").replace("{n}", &selected_count.to_string())
                    };
                    let any_active = par_data
                        .iter()
                        .any(|(_, d, sk)| !sk && matches!(d.2, Some(S::Running | S::Queued)));
                    let all_done = selected_count > 0
                        && par_data
                            .iter()
                            .filter(|(_, _, sk)| !sk)
                            .all(|(_, d, _)| d.2 == Some(S::Done));
                    let bracket_ink = if any_active {
                        theme.accent
                    } else if all_done {
                        theme.success.alpha(0.75)
                    } else {
                        theme.foreground.alpha(0.18)
                    };

                    draw_parallel_group(
                        ui,
                        &format!("{group_label} · {group_state}"),
                        bracket_ink,
                        |ui| {
                            // Active/selected specialists first, skipped specialists dimmed below.
                            for (step, data, skipped) in par_data.iter().filter(|(_, _, sk)| !sk) {
                                let (agent, model_effort, status, rounds, elapsed_ms, cwd, inert) =
                                    data;
                                let n = Node {
                                    step,
                                    agent: agent.as_deref(),
                                    model_effort: model_effort.clone(),
                                    status: *status,
                                    rounds: *rounds,
                                    elapsed_ms: *elapsed_ms,
                                    cwd: cwd.as_deref(),
                                    skipped: *skipped,
                                    optional: selection.is_none()
                                        && !writers
                                        && !required(&step.id),
                                    result: false,
                                    tag: required(&step.id)
                                        .then(|| (assets::t("team.mustJoin").into(), theme.accent)),
                                    inert: *inert,
                                };
                                if ui.key(&step.id, |ui| draw_role_row(ui, &n, selected, true)) {
                                    clicked = Some(step.id.clone());
                                }
                            }
                            for (step, data, skipped) in par_data.iter().filter(|(_, _, sk)| *sk) {
                                let (agent, model_effort, status, rounds, elapsed_ms, cwd, inert) =
                                    data;
                                let n = Node {
                                    step,
                                    agent: agent.as_deref(),
                                    model_effort: model_effort.clone(),
                                    status: *status,
                                    rounds: *rounds,
                                    elapsed_ms: *elapsed_ms,
                                    cwd: cwd.as_deref(),
                                    skipped: *skipped,
                                    optional: false,
                                    result: false,
                                    tag: None,
                                    inert: *inert,
                                };
                                if ui.key(&step.id, |ui| draw_role_row(ui, &n, selected, true)) {
                                    clicked = Some(step.id.clone());
                                }
                            }
                        },
                    );
                }
            });
        }

        if mode == WorkflowTeamMode::Custom && !exchange {
            return;
        }
        if mode == WorkflowTeamMode::Analysis || exchange {
            let (agent, model_effort, status, rounds, elapsed_ms, cwd, inert) =
                make(&team.synthesis, &team.coordinator);
            let tone = if run.is_none() {
                StageTone::Preview
            } else {
                stage_tone(&[status], none_chosen)
            };
            let subtitle = if run.is_none() && exchange && mode != WorkflowTeamMode::Analysis {
                assets::t("team.optional")
            } else if run.is_none() && !has_pins {
                assets::t("team.joinIfAny")
            } else if none_chosen {
                assets::t("team.skipped")
            } else {
                assets::t("team.sameAsCoordinator")
            };
            let right = stage_right(run, tone, elapsed_ms);
            draw_stage(
                ui,
                tone,
                if exchange && (mode != WorkflowTeamMode::Analysis || run.is_some()) {
                    assets::t("team.exchange")
                } else {
                    &team.synthesis.title
                },
                subtitle,
                right.as_deref(),
                mode == WorkflowTeamMode::Implementation,
                |ui| {
                    if exchange && run.is_none() {
                        ui.text(assets::t("team.exchangeTrigger"))
                            .text_size(11.5)
                            .muted()
                            .w_fill();
                    }
                    let n = Node {
                        step: &team.synthesis,
                        agent: agent.as_deref(),
                        model_effort,
                        status,
                        rounds,
                        elapsed_ms,
                        cwd: cwd.as_deref(),
                        skipped: none_chosen,
                        optional: false,
                        result: result_of(&team.synthesis.id),
                        tag: None,
                        inert,
                    };
                    if ui.key(&team.synthesis.id, |ui| {
                        draw_role_row(ui, &n, selected, false)
                    }) {
                        clicked = Some(team.synthesis.id.clone());
                    }
                },
            );
            if mode != WorkflowTeamMode::Implementation {
                if mode != WorkflowTeamMode::Custom {
                    footer_hint(ui, run);
                }
                return;
            }
        }

        // Mode B: Implementation -> Stage 2 (Implement & Review loop) + Stage 3 (Delivery).
        let review_step = run
            .and_then(super::team_run::current_review)
            .unwrap_or(&team.reviewer);
        let author_data = make(&team.author, &team.author);
        let verify_data = make(&team.verifier, &team.verifier);
        let review_data = make(review_step, review_step);
        let review_used = run.map_or(0, super::team_run::review_used);
        let review_limit = limit(&team.reviewer);

        let refine_ms = run.map_or(0, super::team_run::refine_elapsed);
        let refine_tone = if run.is_none() {
            StageTone::Preview
        } else {
            stage_tone(&[author_data.2, verify_data.2, review_data.2], false)
        };
        let refine_sub = if run.is_none() {
            format!("{} 0/{review_limit}", assets::t("workflow.back"))
        } else if review_used > 0 {
            format!(
                "{} {review_used}/{review_limit}",
                assets::t("workflow.back")
            )
        } else if review_data.2 == Some(S::AwaitingFix) {
            assets::t("workflow.status.awaiting_fix").to_owned()
        } else if refine_tone == StageTone::Done {
            assets::t("team.checkPass").to_owned()
        } else {
            assets::t("team.join").to_owned()
        };
        let refine_right = stage_right(run, refine_tone, refine_ms);

        let verify_tag = rt
            .filter(|team| {
                verify_data.2 == Some(S::Done)
                    || team.evidence.as_ref().is_some_and(|e| e.failure.is_some())
            })
            .map(|team| {
                let (key, ink) = super::team_run::check_label(team, &theme);
                (assets::t(key).to_owned(), ink)
            });
        let review_tag = Some((
            format!(
                "{} {review_used}/{review_limit}",
                assets::t("workflow.back")
            ),
            if review_used > 0 && refine_tone != StageTone::Done {
                theme.danger
            } else {
                theme.muted_foreground
            },
        ));

        draw_stage(
            ui,
            refine_tone,
            assets::t("route.stageRefine"),
            &refine_sub,
            refine_right.as_deref(),
            true,
            |ui| {
                let items = [
                    (&team.author, &author_data, None),
                    (&team.verifier, &verify_data, verify_tag),
                    (review_step, &review_data, review_tag),
                ];
                for (step, data, tag) in items {
                    let (agent, model_effort, status, rounds, elapsed_ms, cwd, inert) = data;
                    let n = Node {
                        step,
                        agent: agent.as_deref(),
                        model_effort: model_effort.clone(),
                        status: *status,
                        rounds: *rounds,
                        elapsed_ms: *elapsed_ms,
                        cwd: cwd.as_deref(),
                        skipped: false,
                        optional: false,
                        result: false,
                        tag,
                        inert: *inert,
                    };
                    if ui.key(&step.id, |ui| draw_role_row(ui, &n, selected, false)) {
                        clicked = Some(step.id.clone());
                    }
                }
                // Compact send-back loop feedback strip (never overflows right edge).
                let loop_ink = if (review_used > 0 && refine_tone != StageTone::Done)
                    || review_data.2 == Some(S::AwaitingFix)
                {
                    theme.danger
                } else {
                    theme.muted_foreground
                };
                branch_note(
                    ui,
                    "rotate-ccw",
                    &assets::t("route.loopHint").replace("{to}", &team.author.title),
                    loop_ink,
                );
            },
        );

        // Stage 3: Delivery / Human acceptance.
        let accept_data = make(&team.acceptance, &team.acceptance);
        let manual_used = run
            .and_then(|r| {
                r.send_backs
                    .get(&format!("{TEAM_ACCEPTANCE}>{TEAM_AUTHOR}"))
            })
            .copied()
            .unwrap_or(0);
        let manual_limit = limit(&team.acceptance);
        let deliver_tone = if run.is_none() {
            StageTone::Preview
        } else {
            stage_tone(&[accept_data.2], false)
        };
        let deliver_sub = if run.is_none() {
            format!("{} 0/{manual_limit}", assets::t("team.manual"))
        } else if accept_data.2 == Some(S::AwaitingDecision) {
            assets::t("team.awaitingAcceptance").to_owned()
        } else if accept_data.2 == Some(S::Done) {
            assets::t("team.checkPass").to_owned()
        } else {
            format!("{} {manual_used}/{manual_limit}", assets::t("team.manual"))
        };
        let deliver_right = stage_right(run, deliver_tone, accept_data.4);
        let accept_tag = Some((
            format!("{} {manual_used}/{manual_limit}", assets::t("team.manual")),
            if manual_used > 0 {
                theme.danger
            } else {
                theme.muted_foreground
            },
        ));

        draw_stage(
            ui,
            deliver_tone,
            assets::t("route.stageDeliver"),
            &deliver_sub,
            deliver_right.as_deref(),
            false,
            |ui| {
                let (agent, model_effort, status, rounds, elapsed_ms, cwd, inert) = accept_data;
                let n = Node {
                    step: &team.acceptance,
                    agent: agent.as_deref(),
                    model_effort,
                    status,
                    rounds,
                    elapsed_ms,
                    cwd: cwd.as_deref(),
                    skipped: false,
                    optional: false,
                    result: result_of(TEAM_ACCEPTANCE),
                    tag: accept_tag,
                    inert,
                };
                if ui.key(&team.acceptance.id, |ui| {
                    draw_role_row(ui, &n, selected, false)
                }) {
                    clicked = Some(team.acceptance.id.clone());
                }
            },
        );

        footer_hint(ui, run);
    });

    clicked
}

fn header_strip(ui: &mut Ui<'_>, run: Option<&WorkflowRun>, count: usize) {
    let theme = ui.theme();
    let (badge_text, badge_ink) = match run {
        None => (assets::t("route.preview"), theme.muted_foreground),
        Some(r) => match r.status {
            WorkflowRunStatus::Running => (assets::t("route.live"), theme.accent),
            WorkflowRunStatus::NeedsAttention => (assets::t("team.needsYou"), theme.warning),
            WorkflowRunStatus::Done => (assets::t("workflow.status.done"), theme.success),
            WorkflowRunStatus::Stopped => {
                (assets::t("workflow.status.stopped"), theme.muted_foreground)
            }
        },
    };
    let total_ms: u64 = run.map_or(0, |r| {
        r.steps
            .iter()
            .filter_map(|s| s.metrics.as_ref().map(|m| m.elapsed_ms))
            .fold(0, u64::saturating_add)
    });
    ui.row()
        .w_fill()
        .gap(8)
        .items_center()
        .pb(2)
        .children(|ui| {
            ui.row()
                .px(7)
                .py(2)
                .gap(5)
                .rounded_full()
                .bg(badge_ink.alpha(0.12))
                .items_center()
                .children(|ui| {
                    ui.canvas(6., 6.).pointer_events_none().paint(|p| {
                        p.rounded(cpui::Rect::new(0., 0., 6., 6.), 3., badge_ink);
                    });
                    ui.text(badge_text)
                        .text_size(11.)
                        .font_semibold()
                        .text_color(badge_ink.mix(theme.foreground, 0.2));
                });
            if let Some(r) = run {
                let done = r.steps.iter().filter(|s| s.status == S::Done).count();
                ui.text(format!("{done}/{}", r.steps.len()))
                    .text_size(11.5)
                    .mono()
                    .tabular_nums(true)
                    .muted();
            } else {
                let stages_label =
                    assets::t("route.stageCount").replace("{total}", &count.to_string());
                ui.text(stages_label).text_size(11.5).muted().truncate();
            }
            ui.spacer();
            if total_ms > 0 {
                ui.text(format_elapsed(total_ms))
                    .text_size(11.5)
                    .mono()
                    .tabular_nums(true)
                    .muted();
            }
        });
}

fn footer_hint(ui: &mut Ui<'_>, run: Option<&WorkflowRun>) {
    let text = if run.is_none() {
        assets::t("route.clickToLocate")
    } else {
        assets::t("route.clickToInspect")
    };
    ui.row().w_fill().pt(2).pl(SPINE_W + 2.).children(|ui| {
        ui.text(text).text_size(11.).muted().truncate().w_fill();
    });
}

fn stage_tone(statuses: &[Option<S>], skipped: bool) -> StageTone {
    if skipped {
        return StageTone::Skipped;
    }
    if statuses
        .iter()
        .flatten()
        .any(|s| matches!(s, S::NeedsAttention | S::Rejected))
    {
        StageTone::Attention
    } else if statuses
        .iter()
        .flatten()
        .any(|s| matches!(s, S::AwaitingDecision | S::AwaitingInput))
    {
        StageTone::Waiting
    } else if statuses
        .iter()
        .flatten()
        .any(|s| matches!(s, S::Running | S::Queued | S::AwaitingFix))
    {
        StageTone::Active
    } else if !statuses.is_empty() && statuses.iter().all(|s| *s == Some(S::Done)) {
        StageTone::Done
    } else {
        StageTone::Pending
    }
}

fn stage_right(run: Option<&WorkflowRun>, tone: StageTone, elapsed_ms: u64) -> Option<String> {
    if run.is_none() {
        return None;
    }
    if elapsed_ms > 0 {
        return Some(format_elapsed(elapsed_ms));
    }
    match tone {
        StageTone::Waiting => Some(assets::t("route.waitingUser").to_owned()),
        StageTone::Skipped => Some(assets::t("team.skipped").to_owned()),
        _ => None,
    }
}

fn stage_color(theme: &cpui::Theme, tone: StageTone) -> Color {
    match tone {
        StageTone::Done => theme.success,
        StageTone::Active => theme.accent,
        StageTone::Waiting => theme.warning,
        StageTone::Attention => theme.danger,
        StageTone::Preview => theme.foreground.alpha(0.36),
        StageTone::Pending | StageTone::Skipped => theme.foreground.alpha(0.22),
    }
}

/// One stage on the vertical spine: indicator dot + title + metadata, followed by its child rows
/// connected along the left rail.
fn draw_stage(
    ui: &mut Ui<'_>,
    tone: StageTone,
    title: &str,
    subtitle: &str,
    right: Option<&str>,
    connect_below: bool,
    children: impl FnOnce(&mut Ui<'_>),
) {
    let theme = ui.theme();
    let ink = stage_color(&theme, tone);
    let rail = match tone {
        StageTone::Done => theme.success.alpha(0.45),
        StageTone::Active => theme.accent.alpha(0.45),
        StageTone::Waiting => theme.warning.alpha(0.45),
        StageTone::Attention => theme.danger.alpha(0.45),
        _ => theme.foreground.alpha(0.14),
    };
    ui.column().w_fill().gap(0).children(|ui| {
        ui.row()
            .w_fill()
            .h(24)
            .gap(6)
            .items_center()
            .children(|ui| {
                ui.canvas(SPINE_W, 20.).pointer_events_none().paint(|p| {
                    let c = (SPINE_X, 10.);
                    if matches!(
                        tone,
                        StageTone::Active | StageTone::Waiting | StageTone::Attention
                    ) {
                        p.rounded(
                            cpui::Rect::new(c.0 - 8.5, c.1 - 8.5, 17., 17.),
                            8.5,
                            ink.alpha(0.18),
                        );
                    }
                    if tone == StageTone::Done {
                        p.rounded(cpui::Rect::new(c.0 - 6.5, c.1 - 6.5, 13., 13.), 6.5, ink);
                        let mut check = Path::new();
                        check
                            .move_to(c.0 - 3.2, c.1 + 0.2)
                            .line_to(c.0 - 0.8, c.1 + 2.6)
                            .line_to(c.0 + 3.4, c.1 - 2.4);
                        p.stroke_path(
                            &check,
                            StrokeStyle::new(1.6).cap(LineCap::Round),
                            Color::hex(0xffffff),
                        );
                    } else {
                        p.circle(c, 5.5, 1.5, ink);
                        if matches!(
                            tone,
                            StageTone::Active | StageTone::Waiting | StageTone::Attention
                        ) {
                            p.rounded(cpui::Rect::new(c.0 - 2.5, c.1 - 2.5, 5., 5.), 2.5, ink);
                        }
                    }
                });
                ui.text(title)
                    .text_size(12.5)
                    .font_semibold()
                    .text_color(if matches!(tone, StageTone::Pending | StageTone::Skipped) {
                        theme.muted_foreground
                    } else {
                        theme.foreground
                    })
                    .truncate();
                if !subtitle.is_empty() {
                    ui.column().w_fill().min_w(0).children(|ui| {
                        ui.text(subtitle)
                            .text_size(11.5)
                            .muted()
                            .truncate()
                            .w_fill();
                    });
                } else {
                    ui.spacer();
                }
                if let Some(right) = right {
                    ui.text(right)
                        .text_size(11.)
                        .mono()
                        .tabular_nums(true)
                        .text_color(match tone {
                            StageTone::Waiting => theme.warning.mix(theme.foreground, 0.25),
                            StageTone::Attention => theme.danger,
                            _ => theme.muted_foreground,
                        });
                }
            });

        ui.row().w_fill().gap(0).items_stretch().children(|ui| {
            // Left spine rail stretched to match the exact rendered height of this stage's rows.
            ui.column().w(SPINE_W).children(|ui| {
                ui.column()
                    .absolute()
                    .left(SPINE_X - 0.6)
                    .top(0)
                    .bottom(if connect_below { 0 } else { 14 })
                    .w(1.2)
                    .bg(rail)
                    .children(|_| {});
            });
            ui.column()
                .w_fill()
                .min_w(0)
                .gap(4)
                .pt(4)
                .pb(if connect_below { 10 } else { 2 })
                .children(children);
        });
    });
}

fn draw_parallel_group(
    ui: &mut Ui<'_>,
    heading: &str,
    bracket_ink: Color,
    children: impl FnOnce(&mut Ui<'_>),
) {
    let theme = ui.theme();
    ui.column().w_fill().min_w(0).gap(4).pt(2).children(|ui| {
        ui.row()
            .w_fill()
            .gap(5)
            .items_center()
            .pl(2)
            .children(|ui| {
                let icon =
                    assets::icon_color_at(ui, "git-branch", false, theme.muted_foreground, 12.);
                ui.image(&icon).size(12, 12);
                ui.text(heading)
                    .text_size(11.5)
                    .font_medium()
                    .muted()
                    .truncate()
                    .w_fill();
            });
        ui.row().w_fill().gap(0).items_stretch().children(|ui| {
            // Vertical Cospan-style parallel bracket bar.
            ui.column().w(10).children(|ui| {
                ui.column()
                    .absolute()
                    .left(3)
                    .top(3)
                    .bottom(3)
                    .w(2)
                    .rounded_full()
                    .bg(bracket_ink)
                    .children(|_| {});
            });
            ui.column().w_fill().min_w(0).gap(4).children(children);
        });
    });
}

fn branch_note(ui: &mut Ui<'_>, icon_name: &str, text: &str, ink: Color) {
    ui.row()
        .w_fill()
        .pl(4)
        .py(2)
        .gap(5)
        .items_center()
        .children(|ui| {
            let icon = assets::icon_color_at(ui, icon_name, false, ink, 12.);
            ui.image(&icon).size(12, 12);
            ui.column().w_fill().min_w(0).children(|ui| {
                ui.text(text)
                    .tooltip(text)
                    .text_size(11.5)
                    .text_color(ink)
                    .truncate()
                    .w_fill();
            });
        });
}

fn status_ink(theme: &cpui::Theme, status: Option<S>) -> Option<Color> {
    Some(match status? {
        S::Running | S::Queued => theme.accent,
        S::NeedsAttention | S::Rejected => theme.danger,
        S::AwaitingDecision | S::AwaitingInput | S::AwaitingFix => theme.warning,
        S::Done => theme.success,
        S::Pending | S::Stopped => return None,
    })
}

fn draw_role_row(ui: &mut Ui<'_>, n: &Node<'_>, selected: Option<&str>, parallel: bool) -> bool {
    let theme = ui.theme();
    let human = n.step.kind == WorkflowStepKind::Human;
    let chosen = selected == Some(n.step.id.as_str());
    let ink = status_ink(&theme, n.status);
    let active_now = matches!(n.status, Some(S::Running | S::Queued));

    let fill = if chosen {
        theme.surface.mix(theme.accent, 0.08)
    } else if active_now {
        theme.surface.mix(theme.accent, 0.06)
    } else if matches!(n.status, Some(S::AwaitingDecision | S::AwaitingInput)) {
        theme.surface.mix(theme.warning, 0.08)
    } else if matches!(n.status, Some(S::NeedsAttention | S::Rejected)) {
        theme.surface.mix(theme.danger, 0.07)
    } else if n.status == Some(S::Done) {
        theme.surface.mix(theme.success, 0.04)
    } else if human {
        theme.surface.mix(Color::hex(0xff9500), 0.06)
    } else if n.skipped {
        theme.surface.alpha(0.45)
    } else {
        theme.surface
    };

    let base_border = if chosen {
        theme.accent
    } else if let Some(ink) = ink {
        if n.status == Some(S::Done) {
            ink.alpha(0.28)
        } else {
            ink.alpha(0.55)
        }
    } else if n.skipped || n.optional {
        theme.foreground.alpha(0.11)
    } else {
        theme.foreground.alpha(0.1)
    };

    let secondary = if n.inert && !n.skipped {
        assets::t("team.notExpanded").to_owned()
    } else if n.rounds > 1 && !n.model_effort.is_empty() {
        format!(
            "{} · {}",
            n.model_effort,
            assets::t("workflow.round").replace("{n}", &n.rounds.to_string())
        )
    } else if n.rounds > 1 {
        assets::t("workflow.round").replace("{n}", &n.rounds.to_string())
    } else {
        n.model_effort.clone()
    };

    let elapsed = format_elapsed(n.elapsed_ms);

    let body = |ui: &mut Ui<'_>, hover: bool| {
        let row_bg = if hover && !chosen {
            fill.mix(theme.foreground, 0.035)
        } else {
            fill
        };
        let border = if hover && !chosen {
            theme.foreground.alpha(0.24)
        } else {
            base_border
        };
        let border_w = if chosen || active_now { 1.4 } else { 1. };
        ui.row()
            .w_fill()
            .px(if parallel { 8. } else { 9. })
            .py(6)
            .gap(8)
            .items_center()
            .rounded(10)
            .bg(row_bg)
            .border(border_w, border)
            .children(|ui| {
                let agent = if human { None } else { n.agent.or(Some("bot")) };
                canvas::sized_mark(ui, agent.map(arco_proto::harness_of), 22.);

                ui.column().w_fill().min_w(0).gap(1).children(|ui| {
                    ui.row().w_fill().gap(6).items_center().children(|ui| {
                        ui.column().w_fill().min_w(0).children(|ui| {
                            ui.text(&n.step.title)
                                .text_size(12.5)
                                .font_semibold()
                                .text_color(if n.skipped {
                                    theme.muted_foreground
                                } else {
                                    theme.foreground
                                })
                                .truncate()
                                .w_fill();
                        });

                        if let Some((tag_text, tag_ink)) = &n.tag {
                            mini_pill(ui, tag_text, *tag_ink);
                        }
                        if n.result {
                            mini_pill(ui, assets::t("team.result"), theme.accent);
                        } else if n.skipped {
                            mini_pill(ui, assets::t("team.skipped"), theme.muted_foreground);
                        } else if let Some(s) = n.status
                            && !matches!(s, S::Done | S::Pending | S::Running | S::Queued)
                            && let Some(ink) = ink
                        {
                            mini_pill(ui, assets::t(canvas::status_key(s)), ink);
                        }

                        if !elapsed.is_empty() {
                            ui.text(&elapsed)
                                .text_size(11.)
                                .mono()
                                .tabular_nums(true)
                                .text_color(if active_now {
                                    theme.accent
                                } else {
                                    theme.muted_foreground
                                });
                        }

                        if let Some(status) = n.status {
                            status_glyph(ui, status);
                        }
                    });

                    if !secondary.is_empty() {
                        ui.text(&secondary)
                            .text_size(11.)
                            .mono()
                            .muted()
                            .truncate()
                            .w_fill();
                    }

                    if let Some(path) = n.cwd {
                        ui.row().w_fill().gap(4).items_center().children(|ui| {
                            let icon = assets::icon_color_at(
                                ui,
                                "folder-git-2",
                                false,
                                theme.muted_foreground,
                                11.,
                            );
                            ui.image(&icon).size(11, 11);
                            ui.text(path)
                                .text_size(10.5)
                                .mono()
                                .muted()
                                .truncate()
                                .w_fill();
                        });
                    }
                });
            });
    };

    if n.inert {
        body(ui, false);
        return false;
    }
    ui.action_row(&n.step.title, Some(chosen), |ui, r| {
        body(ui, r.hovered() || r.focused());
    })
    .clicked()
}

fn mini_pill(ui: &mut Ui<'_>, text: &str, ink: Color) {
    let theme = ui.theme();
    ui.row()
        .px(6)
        .py(1)
        .rounded_full()
        .bg(ink.alpha(0.11))
        .items_center()
        .children(|ui| {
            ui.text(text)
                .text_size(10.5)
                .font_medium()
                .text_color(ink.mix(theme.foreground, 0.22));
        });
}

fn status_glyph(ui: &mut Ui<'_>, status: S) {
    let theme = ui.theme();
    match status {
        S::Done => {
            let check = assets::icon_color_at(ui, "check", false, theme.success, 12.);
            ui.row()
                .w(18)
                .h(18)
                .rounded_full()
                .bg(theme.success.alpha(0.14))
                .items_center()
                .justify_center()
                .children(|ui| {
                    ui.image(&check).size(12, 12);
                });
        }
        S::Running | S::Queued => {
            crate::activity::loading(ui, 13.);
        }
        S::AwaitingDecision | S::AwaitingInput => {
            let icon = assets::icon_color_at(ui, "circle-alert", false, theme.warning, 14.);
            ui.image(&icon).size(14, 14);
        }
        S::NeedsAttention | S::Rejected => {
            let icon = assets::icon_color_at(ui, "circle-alert", false, theme.danger, 14.);
            ui.image(&icon).size(14, 14);
        }
        S::AwaitingFix => {
            let icon = assets::icon_color_at(ui, "rotate-ccw", false, theme.warning, 13.);
            ui.image(&icon).size(13, 13);
        }
        S::Stopped => {
            let icon = assets::icon_color_at(ui, "ban", false, theme.muted_foreground, 13.);
            ui.image(&icon).size(13, 13);
        }
        S::Pending => {
            let ink = theme.foreground.alpha(0.24);
            ui.canvas(14., 14.).pointer_events_none().paint(|p| {
                p.circle((7., 7.), 4.5, 1.3, ink);
            });
        }
    }
}
