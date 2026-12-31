//! Live execution dashboard for a team run, styled after Cospan Flow: stage timing & status
//! trace, waiting actions, active workers with model and reasoning effort, send-back feedback,
//! delivery summary, compact step details, and the interactive vertical stage topology.
//! Every figure and status comes strictly from the run's recorded state; nothing is fabricated.

use arco_proto::rpc::{
    TEAM_ACCEPTANCE, TEAM_AUTHOR, TEAM_COORDINATOR, TEAM_REVIEWER, TEAM_SYNTHESIS, TEAM_VERIFIER,
    TeamRoute, WorkflowSendBackNote, WorkflowStepKind, WorkflowTeamMode,
};
use cpui::Color;

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Done,
    Active,
    /// The user must act (decision or input).
    Waiting,
    /// Paused or rejected with attention required.
    Attention,
    Pending,
    Skipped,
}

struct StageInfo {
    title: String,
    state: Stage,
    detail: String,
    elapsed_ms: u64,
}

fn waiting(status: WorkflowStepStatus) -> bool {
    // A review waiting for a fix waits for the author, not for the user.
    matches!(
        status,
        WorkflowStepStatus::NeedsAttention
            | WorkflowStepStatus::AwaitingDecision
            | WorkflowStepStatus::AwaitingInput
    )
}

fn active(status: WorkflowStepStatus) -> bool {
    matches!(
        status,
        WorkflowStepStatus::Running | WorkflowStepStatus::Queued
    )
}

fn status_of(run: &WorkflowRun, id: &str) -> Option<WorkflowStepStatus> {
    run.steps.iter().find(|s| s.step_id == id).map(|s| s.status)
}

fn elapsed_of(run: &WorkflowRun, id: &str) -> u64 {
    run.steps
        .iter()
        .find(|s| s.step_id == id)
        .and_then(|s| s.metrics.as_ref())
        .map_or(0, |m| m.elapsed_ms)
}

fn title_of(run: &WorkflowRun, id: &str) -> String {
    let saved = run.template.team.as_ref();
    run.template
        .steps
        .iter()
        .find(|s| s.id == id)
        .map(|s| s.title.clone())
        .or_else(|| {
            let t = saved?;
            [
                &t.synthesis,
                &t.author,
                &t.verifier,
                &t.reviewer,
                &t.acceptance,
            ]
            .into_iter()
            .find(|s| s.id == id)
            .map(|s| s.title.clone())
        })
        .unwrap_or_else(|| id.to_owned())
}

pub(super) fn review_used(run: &WorkflowRun) -> u32 {
    run.template
        .steps
        .iter()
        .zip(&run.steps)
        .filter(|(d, _)| d.kind == WorkflowStepKind::Agent && !d.send_back.is_empty())
        .map(|(_, s)| s.send_back_used)
        .sum()
}

pub(super) fn current_review(run: &WorkflowRun) -> Option<&arco_proto::rpc::WorkflowStep> {
    run.template
        .steps
        .iter()
        .zip(&run.steps)
        .find(|(def, s)| {
            def.kind == WorkflowStepKind::Agent
                && !def.send_back.is_empty()
                && (waiting(s.status) || active(s.status))
        })
        .map(|(def, _)| def)
}

fn classify_stage(statuses: &[Option<WorkflowStepStatus>], skipped: bool) -> Stage {
    if skipped {
        return Stage::Skipped;
    }
    if statuses.iter().flatten().any(|s| {
        matches!(
            s,
            WorkflowStepStatus::NeedsAttention | WorkflowStepStatus::Rejected
        )
    }) {
        Stage::Attention
    } else if statuses.iter().flatten().any(|s| {
        matches!(
            s,
            WorkflowStepStatus::AwaitingDecision | WorkflowStepStatus::AwaitingInput
        )
    }) {
        Stage::Waiting
    } else if statuses
        .iter()
        .flatten()
        .any(|s| active(*s) || *s == WorkflowStepStatus::AwaitingFix)
    {
        Stage::Active
    } else if !statuses.is_empty()
        && statuses
            .iter()
            .all(|s| *s == Some(WorkflowStepStatus::Done))
    {
        Stage::Done
    } else {
        Stage::Pending
    }
}

/// Groups the run into Cospan-style execution stages with real status and recorded durations.
fn stages(run: &WorkflowRun) -> Vec<StageInfo> {
    let Some(team) = &run.team else {
        return Vec::new();
    };
    let policy = team.policy.as_ref();
    let writers = policy.is_some_and(|p| p.writers.is_some());
    let direct_no_writers = !writers && policy.is_some_and(|p| p.route == TeamRoute::Direct);
    let has_coordinator = run.steps.iter().any(|s| s.step_id == TEAM_COORDINATOR);

    let selection: Option<Vec<String>> = if writers {
        Some(
            run.steps
                .iter()
                .filter(|s| s.cwd.is_some())
                .map(|s| s.step_id.clone())
                .collect(),
        )
    } else {
        team.selection.clone()
    };
    let none = selection.as_ref().is_some_and(Vec::is_empty);

    let mut out = Vec::new();

    // Stage 1: Orchestrate (coordinator + selected specialists or parallel writers).
    if !direct_no_writers {
        let mut ids: Vec<String> = Vec::new();
        if has_coordinator {
            ids.push(TEAM_COORDINATOR.to_owned());
        }
        if let Some(chosen) = &selection {
            ids.extend(chosen.iter().cloned());
        }
        let statuses: Vec<_> = ids.iter().map(|id| status_of(run, id)).collect();
        let stage_state = classify_stage(&statuses, ids.is_empty());
        let ms: u64 = ids
            .iter()
            .map(|id| elapsed_of(run, id))
            .fold(0, u64::saturating_add);
        let par_count = selection.as_ref().map_or(0, Vec::len);
        let title = if !has_coordinator && writers {
            assets::t("team.parallelOptions").to_owned()
        } else if !has_coordinator {
            assets::t("team.specialists").to_owned()
        } else {
            assets::t("route.stageOrchestrate").to_owned()
        };
        let detail = if none && !writers {
            assets::t("team.noneSelected").to_owned()
        } else if par_count > 0 {
            assets::t("route.parallelCount").replace("{n}", &par_count.to_string())
        } else if has_coordinator {
            assets::t("team.stagePlan").to_owned()
        } else {
            String::new()
        };
        if stage_state != Stage::Skipped {
            out.push(StageInfo {
                title,
                state: stage_state,
                detail,
                elapsed_ms: ms,
            });
        }
    }

    if team.mode == WorkflowTeamMode::Analysis {
        if !none {
            let st = status_of(run, TEAM_SYNTHESIS);
            let state = classify_stage(&[st], false);
            let detail = match st {
                Some(s) => assets::t(canvas::status_key(s)).to_owned(),
                None => assets::t("team.joinIfAny").to_owned(),
            };
            out.push(StageInfo {
                title: title_of(run, TEAM_SYNTHESIS),
                state,
                detail,
                elapsed_ms: elapsed_of(run, TEAM_SYNTHESIS),
            });
        }
        return out;
    }

    // Implementation Stage 2: Implement, Verify & Review loop.
    let review_id = current_review(run)
        .map(|s| s.id.as_str())
        .unwrap_or(TEAM_REVIEWER);
    let refine_ids = [TEAM_AUTHOR, TEAM_VERIFIER, review_id];
    let refine_statuses: Vec<_> = refine_ids.iter().map(|id| status_of(run, id)).collect();
    let refine_state = classify_stage(&refine_statuses, false);
    let refine_ms = refine_elapsed(run);
    let used = review_used(run);
    let review_limit = run
        .template
        .steps
        .iter()
        .find(|s| s.id == review_id || s.id == TEAM_REVIEWER)
        .or_else(|| run.template.team.as_ref().map(|t| &t.reviewer))
        .map_or(3, |s| s.send_back_limit);
    let author_rounds = run
        .steps
        .iter()
        .find(|s| s.step_id == TEAM_AUTHOR)
        .map_or(0, |s| s.rounds);
    let refine_detail = if used > 0 {
        let mut parts = vec![format!(
            "{} {used}/{review_limit}",
            assets::t("workflow.back")
        )];
        if author_rounds > 1 {
            parts.push(assets::t("workflow.round").replace("{n}", &author_rounds.to_string()));
        }
        parts.join(" · ")
    } else if refine_state == Stage::Done {
        assets::t("team.checkPass").to_owned()
    } else if let Some(active_id) = refine_ids
        .iter()
        .find(|id| status_of(run, id).is_some_and(active))
    {
        title_of(run, active_id)
    } else {
        assets::t("workflow.status.pending").to_owned()
    };
    out.push(StageInfo {
        title: assets::t("route.stageRefine").to_owned(),
        state: refine_state,
        detail: refine_detail,
        elapsed_ms: refine_ms,
    });

    // Implementation Stage 3: Human Acceptance / Delivery.
    let accept_status = status_of(run, TEAM_ACCEPTANCE);
    let accept_state = classify_stage(&[accept_status], false);
    let accept_detail = match accept_status {
        Some(WorkflowStepStatus::AwaitingDecision) => {
            assets::t("team.awaitingAcceptance").to_owned()
        }
        Some(WorkflowStepStatus::Done) => assets::t("team.checkPass").to_owned(),
        Some(s) => assets::t(canvas::status_key(s)).to_owned(),
        None => assets::t("workflow.status.pending").to_owned(),
    };
    out.push(StageInfo {
        title: title_of(run, TEAM_ACCEPTANCE),
        state: accept_state,
        detail: accept_detail,
        elapsed_ms: elapsed_of(run, TEAM_ACCEPTANCE),
    });

    out
}

/// The settings a step runs with now: those its session confirmed after an explicit change,
/// else those confirmed at launch.
pub(super) fn effective_options(run: &WorkflowRun, id: &str) -> Option<BTreeMap<String, String>> {
    let team = run.team.as_ref()?;
    team.settings.get(id).cloned().or_else(|| {
        team.members
            .iter()
            .find(|m| m.role_id == id)
            .map(|m| m.options.clone())
    })
}

fn model_effort_for_run(run: &WorkflowRun, id: &str) -> String {
    let Some(def) = run.template.steps.iter().find(|s| s.id == id) else {
        return String::new();
    };
    if def.kind == WorkflowStepKind::Human {
        return assets::t("team.you").to_owned();
    }
    let opts = effective_options(run, id);
    let agent = run
        .team
        .as_ref()
        .and_then(|t| t.members.iter().find(|m| m.role_id == id))
        .and_then(|m| m.agent_id.as_deref())
        .or(def.agent_id.as_deref());
    super::route::model_effort_label(def, opts.as_ref(), agent)
}

/// The whole team run below its header.
pub(super) fn page(
    ui: &mut Ui<'_>,
    run: &WorkflowRun,
    selected: Option<&str>,
    acts: &mut Vec<Act>,
    notes: &mut BTreeMap<String, DecisionDraft>,
    connected: bool,
    map: &mut Option<bool>,
    history: &mut History,
) {
    let width = ui.available_width();
    let wide = width >= 1020.;
    let open = map.get_or_insert(wide);
    let inner = (width.min(1220.) - 24.).max(0.);
    let side = (inner * 0.43).clamp(350., 468.);
    let main = if wide {
        (inner - side - 16.).max(0.)
    } else {
        inner
    };
    ui.scroll().fill().children(|ui| {
        ui.row().w_fill().justify_center().children(|ui| {
            ui.row()
                .w(inner + 24.)
                .px(12)
                .pt(6)
                .pb(28)
                .gap(16)
                .items_start()
                .children(|ui| {
                    ui.column().w(main).gap(12).children(|ui| {
                        status(ui, run, acts, notes, connected);
                        add_task(ui, run, acts, notes, connected);
                        process(ui, run, acts);
                        review_history(ui, run, history);
                        super::team_history(ui, run, acts);
                        if !wide {
                            route_map(ui, run, selected, acts, open);
                        }
                    });
                    if wide {
                        ui.column()
                            .w(side)
                            .children(|ui| route_map(ui, run, selected, acts, open));
                    }
                });
        });
    });
}

fn card_frame(ui: &mut Ui<'_>, padding: (f32, f32), body: impl FnOnce(&mut Ui<'_>)) {
    let theme = ui.theme();
    ui.column()
        .w_fill()
        .px(padding.0)
        .py(padding.1)
        .gap(10)
        .rounded(16)
        .bg(theme.surface)
        .border(1, theme.foreground.alpha(0.08))
        .shadow(10, 2, Color::hex(0).alpha(0.04))
        .children(body);
}

#[derive(Default)]
pub(super) struct History {
    revision: Option<(i64, &'static str)>,
    lines: Vec<String>,
    extra: usize,
}

fn review_history(ui: &mut Ui<'_>, run: &WorkflowRun, history: &mut History) {
    let Some(team) = &run.team else { return };
    if team.mode != WorkflowTeamMode::Implementation
        || (team.policy.is_none() && team.review_records.is_empty())
    {
        return;
    }
    let policy = team
        .policy
        .as_ref()
        .map(|p| &p.review)
        .unwrap_or(&arco_proto::rpc::TeamReview::UntilPass);
    card_frame(ui, (14., 12.), |ui| {
        ui.text(format!(
            "{} · {} {}/{}",
            assets::t("team.checks"),
            assets::t("team.required"),
            team.passed_reviews,
            if *policy == arco_proto::rpc::TeamReview::ByDiff {
                team.evidence.as_ref().map_or(1, |e| e.topics.len() as u32)
            } else {
                policy.required()
            }
        ))
        .text_size(12.5)
        .font_semibold()
        .w_fill();
        const PAGE: usize = 6;
        let revision = (run.updated_at, assets::current_language());
        if history.revision != Some(revision) {
            history.revision = Some(revision);
            history.lines.clear();
        }
        let shown = (PAGE + history.extra).min(team.review_records.len());
        for record in team
            .review_records
            .iter()
            .rev()
            .take(shown)
            .skip(history.lines.len())
        {
            let topic = match policy {
                arco_proto::rpc::TeamReview::Dimensions(topics) => topics
                    .get(record.pass_index.saturating_sub(1) as usize)
                    .map(String::as_str)
                    .unwrap_or(""),
                _ => "",
            };
            let verdict = assets::t(match record.verdict.as_str() {
                "pass" => "team.checkPass",
                "manual" => "team.manual",
                "revise" => "workflow.sendBack",
                "blocked" => "team.checkBlocked",
                _ => "team.checkInvalid",
            });
            let line = if topic.is_empty() {
                format!(
                    "{} · {}  {}",
                    assets::t("workflow.round").replace("{n}", &record.turn.to_string()),
                    verdict,
                    record.summary
                )
            } else {
                format!(
                    "{} · {} · {}  {}",
                    assets::t("workflow.round").replace("{n}", &record.turn.to_string()),
                    verdict,
                    topic,
                    record.summary
                )
            };
            history.lines.push(line);
        }
        for (line, record) in history
            .lines
            .iter()
            .take(shown)
            .zip(team.review_records.iter().rev())
        {
            ui.key(
                (&run.id, record.turn, record.pass_index, &record.verdict),
                |ui| {
                    ui.text(line).w_fill().text_size(12.).selectable();
                },
            );
        }
        if team.review_records.len() > PAGE {
            ui.row().w_fill().gap(6).children(|ui| {
                if shown < team.review_records.len()
                    && ui
                        .button(assets::t("files.more"))
                        .outline()
                        .small()
                        .clicked()
                {
                    history.extra += PAGE;
                }
                if history.extra > 0
                    && ui
                        .button(assets::t("item.showLess"))
                        .small()
                        .ghost()
                        .clicked()
                {
                    history.extra = 0;
                    history.lines.truncate(PAGE);
                }
            });
        }
    });
}

fn route_policy_key(route: TeamRoute) -> Option<&'static str> {
    match route {
        TeamRoute::Adaptive => None,
        TeamRoute::Delegate => Some("team.delegate"),
        TeamRoute::Consult => Some("team.consult"),
        TeamRoute::ParallelReview => Some("team.parallel_review"),
        TeamRoute::Direct => Some("team.direct"),
    }
}

fn status(
    ui: &mut Ui<'_>,
    run: &WorkflowRun,
    acts: &mut Vec<Act>,
    notes: &mut BTreeMap<String, DecisionDraft>,
    connected: bool,
) {
    let Some(team) = &run.team else {
        return;
    };
    let theme = ui.theme();
    let stages = stages(run);
    let here = stages
        .iter()
        .position(|s| matches!(s.state, Stage::Attention | Stage::Waiting | Stage::Active))
        .or_else(|| (run.status == WorkflowRunStatus::Done).then(|| stages.len().saturating_sub(1)))
        .or_else(|| stages.iter().position(|s| s.state == Stage::Pending));
    let ended = matches!(
        run.status,
        WorkflowRunStatus::Done | WorkflowRunStatus::Stopped
    );
    let total_ms: u64 = run
        .steps
        .iter()
        .filter_map(|s| s.metrics.as_ref().map(|m| m.elapsed_ms))
        .fold(0, u64::saturating_add);

    card_frame(ui, (14., 14.), |ui| {
        // Compact header strip: mode, optional route policy, stage position, recorded time, result CTA.
        ui.row().w_fill().gap(7).items_center().children(|ui| {
            let implementation = team.mode == WorkflowTeamMode::Implementation;
            let ink = if implementation {
                theme.warning
            } else {
                theme.accent
            };
            ui.row()
                .h(22)
                .px(8)
                .gap(5)
                .rounded_full()
                .bg(ink.alpha(0.12))
                .items_center()
                .children(|ui| {
                    let glyph = if implementation {
                        "circle-check"
                    } else {
                        "search"
                    };
                    ui.image(&assets::icon_color_at(ui, glyph, false, ink, 12.))
                        .size(12, 12);
                    ui.text(assets::t(if implementation {
                        "team.implementation"
                    } else {
                        "team.analysis"
                    }))
                    .text_size(11.5)
                    .font_semibold()
                    .text_color(ink.mix(theme.foreground, 0.2));
                });

            if let Some(key) = team.policy.as_ref().and_then(|p| route_policy_key(p.route)) {
                ui.row()
                    .h(22)
                    .px(7)
                    .rounded_full()
                    .bg(theme.muted)
                    .items_center()
                    .children(|ui| {
                        ui.text(assets::t(key)).text_size(11.).muted();
                    });
            }

            if let Some(at) = here
                && let Some(stage) = stages.get(at)
            {
                ui.column().w_fill().min_w(0).children(|ui| {
                    ui.text(format!(
                        "{} · {}",
                        assets::t("team.stage")
                            .replace("{n}", &(at + 1).to_string())
                            .replace("{total}", &stages.len().to_string()),
                        stage.title
                    ))
                    .text_size(11.5)
                    .muted()
                    .truncate()
                    .w_fill();
                });
            } else {
                ui.spacer();
            }

            if total_ms > 0 {
                ui.text(format!(
                    "{} {}",
                    assets::t("route.totalElapsed"),
                    super::route::format_elapsed(total_ms)
                ))
                .text_size(11.)
                .mono()
                .tabular_nums(true)
                .muted();
            }

            if let Some(result) = team
                .result_step
                .as_ref()
                .filter(|id| status_of(run, id) == Some(WorkflowStepStatus::Done))
            {
                let icon =
                    assets::icon_color_at(ui, "file-text", false, theme.accent_foreground, 12.);
                if ui
                    .button(assets::t("team.openResult"))
                    .icon(&icon)
                    .primary()
                    .small()
                    .clicked()
                {
                    acts.push(Act::OpenStep(result.clone()));
                }
            }
        });

        if let Some(task) = &run.task {
            ui.text(task)
                .text_size(14.5)
                .font_semibold()
                .line_height(21.)
                .w_fill()
                .selectable();
        }

        // Cospan-style Stage Trace Profile: real duration share bar (or honest status bar) + stage rows.
        stage_trace(ui, &stages, here);

        // What waits for the user: decisions, session input, or paused attention items.
        let attention: Vec<&WorkflowStep> = if run.status == WorkflowRunStatus::Done {
            Vec::new()
        } else {
            run.template
                .steps
                .iter()
                .filter(|def| {
                    run.attention.iter().any(|a| a.step_id == def.id)
                        || (!ended
                            && matches!(
                                status_of(run, &def.id),
                                Some(
                                    WorkflowStepStatus::AwaitingDecision
                                        | WorkflowStepStatus::AwaitingInput
                                )
                            ))
                })
                .collect()
        };
        if !attention.is_empty() {
            ui.column()
                .w_fill()
                .p(11)
                .gap(8)
                .rounded(12)
                .bg(theme.surface.mix(theme.warning, 0.07))
                .border(1, theme.warning.alpha(0.45))
                .children(|ui| {
                    ui.row().gap(6).items_center().children(|ui| {
                        ui.image(&assets::icon_color_at(
                            ui,
                            "circle-alert",
                            false,
                            theme.warning,
                            14.,
                        ))
                        .size(14, 14);
                        ui.text(assets::t("team.needsYou"))
                            .text_size(12.)
                            .font_semibold()
                            .text_color(theme.warning.mix(theme.foreground, 0.28));
                    });
                    for def in &attention {
                        ui.key(&def.id, |ui| {
                            ui.column().w_fill().gap(6).children(|ui| {
                                ui.text(&def.title).text_size(12.5).font_medium().w_fill();
                                if def.kind == WorkflowStepKind::Human && !ended {
                                    if ui
                                        .button(assets::t("team.reports"))
                                        .primary()
                                        .small()
                                        .clicked()
                                    {
                                        acts.push(Act::OpenStep(def.id.clone()));
                                    }
                                } else if let Some(state) =
                                    run.steps.iter().find(|s| s.step_id == def.id)
                                {
                                    super::step_actions(
                                        ui, run, def, state, acts, notes, connected,
                                    );
                                }
                            });
                        });
                    }
                });
        }

        // Who works right now.
        let working: Vec<_> = if ended {
            Vec::new()
        } else {
            run.steps.iter().filter(|s| active(s.status)).collect()
        };
        if !working.is_empty() || (attention.is_empty() && !ended) {
            ui.column().w_fill().gap(6).children(|ui| {
                ui.text(assets::t("team.now"))
                    .text_size(11.5)
                    .font_semibold()
                    .muted();
                if working.is_empty() {
                    ui.text(assets::t("team.nothingRunning"))
                        .text_size(12.5)
                        .muted();
                }
                for state in working {
                    ui.key(&state.step_id, |ui| now_row(ui, run, state, acts));
                }
            });
        }

        latest_feedback(ui, run);
        delivery_summary(ui, run, acts);
    });
}

fn stage_color(theme: &cpui::Theme, state: Stage) -> Color {
    match state {
        Stage::Done => theme.success,
        Stage::Active => theme.accent,
        Stage::Waiting => theme.warning,
        Stage::Attention => theme.danger,
        Stage::Pending | Stage::Skipped => theme.foreground.alpha(0.24),
    }
}

/// Cospan-style stage proportion bar and compact 1-row-per-stage breakdown.
/// Use the same review total on the timeline and the stage table.
pub(super) fn refine_elapsed(run: &WorkflowRun) -> u64 {
    run.template
        .steps
        .iter()
        .zip(&run.steps)
        .filter(|(d, _)| {
            matches!(d.id.as_str(), TEAM_AUTHOR | TEAM_VERIFIER)
                || (d.kind == WorkflowStepKind::Agent && !d.send_back.is_empty())
        })
        .filter_map(|(_, s)| s.metrics.as_ref().map(|m| m.elapsed_ms))
        .fold(0, u64::saturating_add)
}

fn stage_trace(ui: &mut Ui<'_>, stages: &[StageInfo], here: Option<usize>) {
    if stages.is_empty() {
        return;
    }
    let theme = ui.theme();
    let total_ms: u64 = stages
        .iter()
        .map(|s| s.elapsed_ms)
        .fold(0, u64::saturating_add);
    let timed_stages = stages.iter().filter(|s| s.elapsed_ms > 0).count();
    let bottleneck = (timed_stages >= 2)
        .then(|| {
            stages
                .iter()
                .enumerate()
                .max_by_key(|(_, s)| s.elapsed_ms)
                .map(|(i, _)| i)
        })
        .flatten();

    let bar_w = ui.available_width();
    // Untimed stages remain in the table, but never receive a share of recorded time.
    let n = if total_ms > 0 {
        timed_stages
    } else {
        stages.len()
    };
    let gap = 4.0_f32;
    let usable = (bar_w - gap * n.saturating_sub(1) as f32 - 1.).max(1.);

    ui.column().w_fill().gap(6).children(|ui| {
        // Horizontal segmented stage bar.
        ui.row().w_fill().h(24).gap(gap).children(|ui| {
            for (i, stage) in stages.iter().enumerate() {
                if total_ms > 0 && stage.elapsed_ms == 0 {
                    continue;
                }
                let seg_w = if total_ms == 0 {
                    usable / n as f32
                } else {
                    usable * (stage.elapsed_ms as f32 / total_ms as f32)
                };
                let is_bottleneck = bottleneck == Some(i);
                let ink = if is_bottleneck {
                    theme.warning
                } else {
                    stage_color(&theme, stage.state)
                };
                let (bg, border, text_ink) =
                    if stage.state == Stage::Pending && stage.elapsed_ms == 0 {
                        (
                            theme.foreground.alpha(0.04),
                            theme.foreground.alpha(0.1),
                            theme.muted_foreground,
                        )
                    } else {
                        (
                            ink.alpha(if is_bottleneck || stage.state == Stage::Active {
                                0.18
                            } else {
                                0.13
                            }),
                            ink.alpha(0.36),
                            ink.mix(theme.foreground, 0.35),
                        )
                    };
                let label = if total_ms > 0 && stage.elapsed_ms > 0 {
                    let pct = ((stage.elapsed_ms as f64 / total_ms as f64) * 100.).round() as u32;
                    if seg_w >= 140. && is_bottleneck {
                        format!("{} {pct}% · {}", stage.title, assets::t("route.bottleneck"))
                    } else if seg_w >= 86. {
                        format!("{} · {pct}%", stage.title)
                    } else {
                        format!("{pct}%")
                    }
                } else if seg_w >= 56. {
                    stage.title.clone()
                } else {
                    format!("{}", i + 1)
                };

                ui.key(("bar", i), |ui| {
                    ui.row()
                        .w(seg_w)
                        .h(24)
                        .px((seg_w / 4.).min(6.))
                        .rounded(6)
                        .bg(bg)
                        .border(1, border)
                        .items_center()
                        .justify_center()
                        .children(|ui| {
                            ui.text(&label)
                                .text_size(10.5)
                                .mono()
                                .tabular_nums(true)
                                .font_medium()
                                .text_color(text_ink)
                                .truncate();
                        });
                });
            }
        });

        // Keep the exact values readable even when a segment is too small for text.
        ui.column().w_fill().gap(2).children(|ui| {
            for (i, stage) in stages.iter().enumerate() {
                let is_here = here == Some(i);
                let is_bottleneck = bottleneck == Some(i);
                let dot = if is_bottleneck {
                    theme.warning
                } else {
                    stage_color(&theme, stage.state)
                };
                let row_bg = if is_here && stage.state != Stage::Done {
                    theme.foreground.alpha(0.045)
                } else {
                    Color::hex(0).alpha(0.)
                };
                ui.key(("trace-row", i), |ui| {
                    ui.row()
                        .w_fill()
                        .px(7)
                        .py(3)
                        .gap(7)
                        .rounded(6)
                        .bg(row_bg)
                        .items_center()
                        .children(|ui| {
                            ui.canvas(7., 7.).pointer_events_none().paint(|p| {
                                p.rounded(cpui::Rect::new(0., 0., 7., 7.), 3.5, dot);
                            });
                            ui.text(&stage.title)
                                .text_size(11.5)
                                .font_semibold()
                                .text_color(if stage.state == Stage::Pending {
                                    theme.muted_foreground
                                } else {
                                    theme.foreground
                                })
                                .truncate();
                            ui.column().w_fill().min_w(0).children(|ui| {
                                ui.text(&stage.detail)
                                    .text_size(11.)
                                    .muted()
                                    .truncate()
                                    .w_fill();
                            });
                            if stage.elapsed_ms > 0 {
                                ui.text(super::route::format_elapsed(stage.elapsed_ms))
                                    .text_size(11.)
                                    .mono()
                                    .tabular_nums(true)
                                    .muted();
                                if total_ms > 0 {
                                    let pct = ((stage.elapsed_ms as f64 / total_ms as f64) * 100.)
                                        .round()
                                        as u32;
                                    ui.text(format!("{pct}%"))
                                        .text_size(11.)
                                        .mono()
                                        .tabular_nums(true)
                                        .font_medium()
                                        .text_color(if is_bottleneck {
                                            theme.warning.mix(theme.foreground, 0.25)
                                        } else {
                                            theme.muted_foreground
                                        });
                                }
                            } else {
                                let status_text = match stage.state {
                                    Stage::Done => assets::t("workflow.status.done"),
                                    Stage::Active => assets::t("workflow.status.running"),
                                    Stage::Waiting => {
                                        assets::t("workflow.status.awaiting_decision")
                                    }
                                    Stage::Attention => {
                                        assets::t("workflow.status.needs_attention")
                                    }
                                    Stage::Pending | Stage::Skipped => "—",
                                };
                                ui.text(status_text).text_size(11.).mono().text_color(
                                    if matches!(stage.state, Stage::Active | Stage::Waiting) {
                                        dot.mix(theme.foreground, 0.2)
                                    } else {
                                        theme.muted_foreground
                                    },
                                );
                            }
                        });
                });
            }
        });
    });
}

fn now_row(ui: &mut Ui<'_>, run: &WorkflowRun, state: &WorkflowStepState, acts: &mut Vec<Act>) {
    let theme = ui.theme();
    ui.row()
        .w_fill()
        .px(9)
        .py(7)
        .gap(9)
        .rounded(10)
        .bg(theme.surface.mix(theme.accent, 0.05))
        .border(1, theme.accent.alpha(0.26))
        .items_center()
        .children(|ui| {
            let agent = run
                .team
                .as_ref()
                .and_then(|t| t.members.iter().find(|m| m.role_id == state.step_id))
                .and_then(|m| m.agent_id.as_deref())
                .or_else(|| {
                    let def = run.template.steps.iter().find(|s| s.id == state.step_id)?;
                    def.agent_id.as_deref()
                })
                .map(arco_proto::harness_of);
            canvas::sized_mark(ui, agent.or(Some("bot")), 24.);
            ui.column().w_fill().min_w(0).gap(1).children(|ui| {
                ui.text(title_of(run, &state.step_id))
                    .text_size(12.5)
                    .font_semibold()
                    .truncate()
                    .w_fill();
                let model = model_effort_for_run(run, &state.step_id);
                let round =
                    assets::t("workflow.round").replace("{n}", &state.rounds.max(1).to_string());
                let meta = if model.is_empty() {
                    round
                } else {
                    format!("{model} · {round}")
                };
                ui.text(&meta)
                    .text_size(11.)
                    .mono()
                    .muted()
                    .truncate()
                    .w_fill();
            });
            ui.row()
                .px(7)
                .py(2)
                .gap(5)
                .rounded_full()
                .bg(theme.accent.alpha(0.12))
                .items_center()
                .children(|ui| {
                    crate::activity::loading(ui, 12.);
                    ui.text(assets::t(canvas::status_key(state.status)))
                        .text_size(11.)
                        .font_semibold()
                        .text_color(theme.accent);
                });
            if state.thread_id.is_some()
                && ui
                    .button(assets::t("team.openSession"))
                    .small()
                    .outline()
                    .clicked()
            {
                acts.push(Act::OpenStep(state.step_id.clone()));
            }
        });
}

/// Who sent work back: the step, and whether the user decided it there.
pub(super) fn note_source(run: &WorkflowRun, note: &WorkflowSendBackNote) -> String {
    let from = title_of(run, &note.from_step);
    if note.manual && note.from_step != TEAM_ACCEPTANCE {
        format!("{from} · {}", assets::t("team.manual"))
    } else {
        from
    }
}

/// The last send-back with its reason, source and round. The run keeps it after its step took it.
fn latest_feedback(ui: &mut Ui<'_>, run: &WorkflowRun) {
    let Some(note) = run.team.as_ref().and_then(|t| t.send_back_notes.last()) else {
        return;
    };
    let theme = ui.theme();
    ui.column()
        .w_fill()
        .px(10)
        .py(8)
        .gap(5)
        .rounded(10)
        .bg(theme.surface.mix(theme.danger, 0.045))
        .border(1, theme.danger.alpha(0.24))
        .children(|ui| {
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                ui.image(&assets::icon_color_at(
                    ui,
                    "rotate-ccw",
                    false,
                    theme.danger,
                    12.,
                ))
                .size(12, 12);
                ui.text(format!(
                    "{} · {} → {} · {}",
                    assets::t("team.latestNotes"),
                    note_source(run, note),
                    title_of(run, &note.to_step),
                    assets::t("workflow.round").replace("{n}", &note.round.to_string())
                ))
                .text_size(11.5)
                .font_semibold()
                .text_color(theme.danger.mix(theme.foreground, 0.35))
                .truncate()
                .w_fill();
            });
            for comment in &note.comments {
                ui.text(format!("• {comment}"))
                    .text_size(12.5)
                    .line_height(19.)
                    .w_fill()
                    .selectable();
            }
        });
}

/// Final deliverable summary once the run finishes or produces its result step.
fn delivery_summary(ui: &mut Ui<'_>, run: &WorkflowRun, acts: &mut Vec<Act>) {
    let Some(team) = &run.team else { return };
    let result_id = team.result_step.as_deref().or_else(|| {
        (run.status == WorkflowRunStatus::Done && team.mode == WorkflowTeamMode::Implementation)
            .then_some(TEAM_AUTHOR)
    });
    let Some(id) = result_id else { return };
    let Some(state) = run
        .steps
        .iter()
        .find(|s| s.step_id == id && s.status == WorkflowStepStatus::Done)
    else {
        return;
    };
    let Some(raw) = state.result.as_deref().filter(|r| !r.trim().is_empty()) else {
        return;
    };
    let readable = super::session::readable(raw, false);
    let preview: Vec<&str> = readable
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(2)
        .collect();
    if preview.is_empty() {
        return;
    }
    let theme = ui.theme();
    let truncated = team.truncated.iter().any(|s| s == id);
    ui.column()
        .w_fill()
        .px(10)
        .py(8)
        .gap(5)
        .rounded(10)
        .bg(theme.surface.mix(theme.success, 0.05))
        .border(1, theme.success.alpha(0.28))
        .children(|ui| {
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                ui.image(&assets::icon_color_at(
                    ui,
                    "circle-check",
                    false,
                    theme.success,
                    13.,
                ))
                .size(13, 13);
                ui.text(format!(
                    "{} · {}",
                    assets::t("route.deliverable"),
                    title_of(run, id)
                ))
                .text_size(11.5)
                .font_semibold()
                .text_color(theme.success.mix(theme.foreground, 0.25))
                .truncate()
                .w_fill();
                if state.thread_id.is_some()
                    && ui
                        .button(assets::t("team.openResult"))
                        .small()
                        .ghost()
                        .clicked()
                {
                    acts.push(Act::OpenStep(id.to_owned()));
                }
            });
            for line in preview {
                ui.text(line.trim_matches('*'))
                    .text_size(12.5)
                    .line_height(18.)
                    .w_fill()
                    .truncate();
            }
            if truncated {
                ui.text(assets::t("team.truncated"))
                    .text_size(11.)
                    .muted()
                    .w_fill();
            }
        });
}

pub(super) fn evidence_label(run: &WorkflowRun) -> String {
    let Some(team) = &run.team else {
        return String::new();
    };
    let Some(e) = &team.evidence else {
        return assets::t("team.reportOnly").to_owned();
    };
    let result = match (&e.failure, e.exit_code) {
        (Some(error), _) => error.clone(),
        (_, Some(code)) => format!(
            "{} · exit {code} · {} ms",
            team.policy
                .as_ref()
                .and_then(|p| p.check.as_deref())
                .unwrap_or_default(),
            e.elapsed_ms
        ),
        _ => assets::t("team.reportOnly").to_owned(),
    };
    format!(
        "{} {} · {}\n{result}",
        assets::t("team.snapshot"),
        e.fingerprint.chars().take(12).collect::<String>(),
        e.topics.join(", ")
    )
}

fn add_task(
    ui: &mut Ui<'_>,
    run: &WorkflowRun,
    acts: &mut Vec<Act>,
    notes: &mut BTreeMap<String, DecisionDraft>,
    connected: bool,
) {
    let Some(team) = &run.team else { return };
    let Some(selected) = &team.selection else {
        return;
    };
    if !team
        .policy
        .as_ref()
        .is_some_and(|p| p.route == TeamRoute::Delegate)
        || selected.len() >= 12
        || !run
            .steps
            .iter()
            .any(|s| selected.contains(&s.step_id) && active(s.status))
    {
        return;
    }
    let roles: Vec<_> = team
        .members
        .iter()
        .filter(|m| {
            m.role == arco_proto::rpc::WorkflowTeamRole::Specialist
                && !selected.contains(&m.role_id)
        })
        .map(|m| (m.role_id.as_str(), m.title.as_str()))
        .collect();
    let Some(first) = roles.first() else { return };
    let join = if team.mode == WorkflowTeamMode::Analysis {
        TEAM_SYNTHESIS
    } else {
        TEAM_AUTHOR
    };
    let draft = notes.entry(join.into()).or_default();
    card_frame(ui, (12., 10.), |ui| {
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            let mut role = roles
                .iter()
                .find(|(id, _)| *id == draft.target)
                .unwrap_or(first)
                .0;
            ui.select(&mut role, &roles)
                .small()
                .w(120)
                .aria_label(assets::t("team.specialists"));
            draft.target = role.to_owned();
            ui.text_input(&mut draft.note)
                .w_fill()
                .placeholder(assets::t("team.addTask"))
                .aria_label(assets::t("team.addTask"));
            if ui
                .button(assets::t("team.addTask"))
                .small()
                .disabled(!connected || draft.note.trim().is_empty() || draft.note.len() > 2048)
                .clicked()
            {
                acts.push(Act::Rpc(
                    "workflows.decide",
                    json!({
                        "runId": run.id,
                        "stepId": join,
                        "decision": {"add_task": {"role": draft.target, "task": draft.note}},
                        "runVersion": run.updated_at
                    }),
                ));
            }
        });
    });
}

fn process(ui: &mut Ui<'_>, run: &WorkflowRun, acts: &mut Vec<Act>) {
    let theme = ui.theme();
    card_frame(ui, (14., 12.), |ui| {
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(assets::t("team.process"))
                .text_size(12.)
                .font_semibold()
                .muted();
            ui.spacer();
            if let Some((step, ms)) = run
                .steps
                .iter()
                .filter_map(|s| {
                    let ms = s.metrics.as_ref()?.elapsed_ms;
                    (ms > 0).then_some((&s.step_id, ms))
                })
                .max_by_key(|(_, ms)| *ms)
            {
                ui.text(format!(
                    "{} · {} · {}",
                    assets::t("team.slowest"),
                    title_of(run, step),
                    super::route::format_elapsed(ms)
                ))
                .text_size(11.)
                .mono()
                .tabular_nums(true)
                .muted()
                .truncate();
            }
        });

        if let Some(evidence) = run.team.as_ref().and_then(|t| t.evidence.as_ref()) {
            let failed =
                evidence.failure.is_some() || evidence.exit_code.is_some_and(|code| code != 0);
            let ink = if failed { theme.danger } else { theme.success };
            ui.row()
                .w_fill()
                .px(9)
                .py(6)
                .gap(7)
                .rounded(9)
                .bg(ink.alpha(0.07))
                .border(1, ink.alpha(0.24))
                .items_center()
                .children(|ui| {
                    let glyph = if failed { "triangle-alert" } else { "terminal" };
                    ui.image(&assets::icon_color_at(ui, glyph, false, ink, 13.))
                        .size(13, 13);
                    ui.column().w_fill().min_w(0).children(|ui| {
                        ui.text(evidence_label(run))
                            .text_size(11.5)
                            .mono()
                            .w_fill()
                            .selectable();
                    });
                });
        }

        ui.column().w_fill().gap(0).children(|ui| {
            for (i, def) in run.template.steps.iter().enumerate() {
                let state = super::step_state(run, i, def);
                ui.key(&def.id, |ui| {
                    if i > 0 {
                        ui.separator();
                    }
                    process_row(ui, &theme, run, def, state, acts);
                });
            }
        });

        // Who the coordinator left out, folded into one line.
        let skipped: Vec<&str> = match (
            run.team.as_ref().and_then(|t| t.selection.as_ref()),
            run.template.team.as_ref(),
        ) {
            (Some(chosen), Some(saved)) => saved
                .specialists
                .iter()
                .filter(|s| {
                    !chosen.contains(&s.id)
                        && !run.team.as_ref().is_some_and(|t| {
                            t.assignments.iter().any(|a| a.role == s.id)
                                || t.policy.as_ref().is_some_and(|p| {
                                    matches!(p.route, TeamRoute::Direct | TeamRoute::Delegate)
                                })
                        })
                })
                .map(|s| s.title.as_str())
                .collect(),
            _ => Vec::new(),
        };
        if !skipped.is_empty() {
            ui.text(assets::t("team.notSelectedCount").replace("{names}", &skipped.join("、")))
                .text_size(11.5)
                .muted()
                .w_fill();
        }
    });
}

fn process_row(
    ui: &mut Ui<'_>,
    theme: &cpui::Theme,
    run: &WorkflowRun,
    def: &WorkflowStep,
    state: Option<&WorkflowStepState>,
    acts: &mut Vec<Act>,
) {
    let status = state.map_or(WorkflowStepStatus::Pending, |s| s.status);
    let model = model_effort_for_run(run, &def.id);
    let elapsed = state
        .and_then(|s| s.metrics.as_ref())
        .map_or(0, |m| m.elapsed_ms);

    ui.row()
        .w_fill()
        .py(7)
        .gap(9)
        .items_center()
        .children(|ui| {
            let (glyph, ink) = if status == WorkflowStepStatus::Done {
                ("check", theme.success)
            } else if active(status) {
                ("", theme.accent)
            } else if waiting(status) {
                ("circle-alert", theme.warning)
            } else if status == WorkflowStepStatus::AwaitingFix {
                ("rotate-ccw", theme.warning)
            } else {
                ("", theme.muted_foreground)
            };
            ui.row()
                .w(20)
                .h(20)
                .rounded_full()
                .bg(ink.alpha(if active(status) { 0.1 } else { 0.13 }))
                .items_center()
                .justify_center()
                .border(
                    if glyph.is_empty() && !active(status) {
                        1.4
                    } else {
                        0.
                    },
                    ink.alpha(0.42),
                )
                .children(|ui| {
                    if active(status) {
                        crate::activity::loading(ui, 12.);
                    } else if !glyph.is_empty() {
                        ui.image(&assets::icon_color_at(ui, glyph, false, ink, 12.))
                            .size(12, 12);
                    }
                });

            ui.column().w_fill().min_w(0).gap(1).children(|ui| {
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    let ink = if status == WorkflowStepStatus::Pending {
                        theme.muted_foreground
                    } else {
                        theme.foreground
                    };
                    ui.text(&def.title)
                        .text_size(12.5)
                        .font_medium()
                        .text_color(ink)
                        .truncate();
                    if let Some(s) = state.filter(|s| s.rounds > 1) {
                        ui.text(assets::t("workflow.round").replace("{n}", &s.rounds.to_string()))
                            .text_size(11.)
                            .muted();
                    }
                    ui.spacer();
                    if elapsed > 0 {
                        ui.text(super::route::format_elapsed(elapsed))
                            .text_size(11.)
                            .mono()
                            .tabular_nums(true)
                            .muted();
                    }
                    let label = if status == WorkflowStepStatus::Pending
                        && state.is_some_and(|s| s.rounds > 0)
                    {
                        "team.rerunPending"
                    } else {
                        canvas::status_key(status)
                    };
                    ui.text(assets::t(label))
                        .text_size(11.)
                        .text_color(canvas::status_color(theme, status));
                });

                if !model.is_empty() || state.is_some_and(|s| s.metrics.is_some()) {
                    let mut parts: Vec<String> = Vec::new();
                    if !model.is_empty() {
                        parts.push(model);
                    }
                    if let Some(m) = state.and_then(|s| s.metrics.as_ref()) {
                        if let Some(n) = m.input {
                            parts.push(format!("↓ {n}"));
                        }
                        if let Some(n) = m.output {
                            parts.push(format!("↑ {n}"));
                        }
                    }
                    ui.text(parts.join(" · "))
                        .text_size(11.)
                        .mono()
                        .muted()
                        .truncate()
                        .w_fill();
                }

                if let Some(path) = state.and_then(|s| s.cwd.as_deref()) {
                    ui.text(path).text_size(11.5).mono().w_fill().selectable();
                }

                // Only a finished round has a line to show: a step that runs again, or waits
                // to, would otherwise show its earlier round as if it were current.
                let first = state
                    .filter(|_| status == WorkflowStepStatus::Done)
                    .and_then(|s| s.result.as_deref())
                    .map(|r| super::session::readable(r, !def.send_back.is_empty()))
                    .and_then(|r| {
                        r.lines()
                            .find(|l| !l.trim().is_empty())
                            .map(|l| l.trim_matches('*').to_owned())
                    });
                if let Some(first) = &first {
                    ui.text(first.trim())
                        .text_size(11.5)
                        .muted()
                        .truncate()
                        .w_fill();
                }
            });

            if state.is_some_and(|s| s.thread_id.is_some())
                && assets::button(
                    ui,
                    "chevron-right",
                    format!("{} · {}", assets::t("team.openSession"), def.title),
                )
            {
                acts.push(Act::OpenStep(def.id.clone()));
            }
        });
}

fn route_map(
    ui: &mut Ui<'_>,
    run: &WorkflowRun,
    selected: Option<&str>,
    acts: &mut Vec<Act>,
    open: &mut bool,
) {
    let (Some(saved), Some(team)) = (run.template.team.as_ref(), run.team.as_ref()) else {
        return;
    };
    let theme = ui.theme();
    card_frame(ui, (12., 10.), |ui| {
        let label = assets::t("team.routeMap");
        if ui
            .action_row(label, Some(*open), |ui, _| {
                ui.row()
                    .w_fill()
                    .h(24)
                    .gap(6)
                    .items_center()
                    .children(|ui| {
                        let glyph = if *open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        };
                        ui.image(&assets::icon_color_at(
                            ui,
                            glyph,
                            false,
                            theme.muted_foreground,
                            13.,
                        ))
                        .size(13, 13);
                        ui.text(label).text_size(12.).font_semibold().muted();
                    });
            })
            .clicked()
        {
            *open = !*open;
        }
        if *open
            && let Some(id) = super::route::route(ui, saved, team.mode, Some(run), selected)
            && run.steps.iter().any(|s| s.step_id == id)
        {
            acts.push(Act::OpenStep(id));
        }
    });
}
