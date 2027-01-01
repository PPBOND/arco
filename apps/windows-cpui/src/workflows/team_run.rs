//! Live execution dashboard for a team run, styled after Cospan Flow: stage timing & status
//! trace, waiting actions, active workers with model and reasoning effort, send-back feedback,
//! delivery summary, compact step details, and the interactive vertical stage topology.
//! Every figure and status comes strictly from the run's recorded state; nothing is fabricated.

use arco_proto::rpc::{
    TEAM_ACCEPTANCE, TEAM_AUTHOR, TEAM_COORDINATOR, TEAM_REVIEWER, TEAM_SYNTHESIS, TEAM_VERIFIER,
    TeamRoute, WorkflowDelivery, WorkflowDeliveryReport, WorkflowSendBackNote, WorkflowStepKind,
    WorkflowTeamMode,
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
    if id == TEAM_SYNTHESIS
        && run
            .template
            .steps
            .iter()
            .any(|s| s.id == id && !s.send_back.is_empty())
    {
        return assets::t("team.exchange").into();
    }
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

pub(super) fn is_reviewer(run: &WorkflowRun, id: &str) -> bool {
    run.team.as_ref().is_some_and(|team| {
        team.mode == WorkflowTeamMode::Implementation
            && (id == TEAM_REVIEWER
                || team.members.iter().any(|m| {
                    m.role_id == id && m.role == arco_proto::rpc::WorkflowTeamRole::Reviewer
                }))
    })
}

pub(super) fn review_used(run: &WorkflowRun) -> u32 {
    run.template
        .steps
        .iter()
        .zip(&run.steps)
        .filter(|(d, _)| is_reviewer(run, &d.id))
        .map(|(_, s)| s.send_back_used)
        .sum()
}

pub(super) fn current_review(run: &WorkflowRun) -> Option<&arco_proto::rpc::WorkflowStep> {
    run.template
        .steps
        .iter()
        .zip(&run.steps)
        .find(|(def, s)| is_reviewer(run, &def.id) && (waiting(s.status) || active(s.status)))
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
    if team.mode == WorkflowTeamMode::Custom {
        return route::custom_stages(&run.template.steps)
            .into_iter()
            .map(|group| {
                // The checked snapshot keeps definitions and states in matching
                // order. Use the same fallback as the canvas for legacy snapshots.
                let mut title = String::new();
                let mut statuses = Vec::with_capacity(group.len());
                let mut elapsed_ms = 0u64;
                for &index in &group {
                    let step = &run.template.steps[index];
                    if !title.is_empty() {
                        title.push_str(" · ");
                    }
                    title.push_str(if step.id == TEAM_SYNTHESIS && !step.send_back.is_empty() {
                        assets::t("team.exchange")
                    } else {
                        &step.title
                    });
                    let state = super::step_state(run, index, step);
                    statuses.push(state.map(|s| s.status));
                    if let Some(metrics) = state.and_then(|s| s.metrics.as_ref()) {
                        elapsed_ms = elapsed_ms.saturating_add(metrics.elapsed_ms);
                    }
                }
                StageInfo {
                    title,
                    state: classify_stage(&statuses, false),
                    detail: if group.len() > 1 {
                        assets::t("workflow.parallel").into()
                    } else {
                        model_effort_for_run(run, &run.template.steps[group[0]].id)
                    },
                    elapsed_ms,
                }
            })
            .collect();
    }
    let policy = team.policy.as_ref();
    let writers = policy.is_some_and(|p| p.writers.is_some());
    let none = team.selection.as_ref().is_some_and(Vec::is_empty);
    let mut out = Vec::new();

    // Include required specialists even on the direct implementation route.
    let mut statuses = Vec::new();
    let mut ms = 0u64;
    let mut has_coordinator = false;
    let mut par_count = 0;
    for state in &run.steps {
        if state.step_id == TEAM_COORDINATOR {
            has_coordinator = true;
        } else if (writers && state.cwd.is_some())
            || team
                .selection
                .as_ref()
                .is_some_and(|ids| ids.contains(&state.step_id))
        {
            par_count += 1;
        } else {
            continue;
        }
        statuses.push(Some(state.status));
        ms = ms.saturating_add(state.metrics.as_ref().map_or(0, |m| m.elapsed_ms));
    }
    if !statuses.is_empty() {
        let stage_state = classify_stage(&statuses, false);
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

    if team.mode == WorkflowTeamMode::Analysis || status_of(run, TEAM_SYNTHESIS).is_some() {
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
        if team.mode == WorkflowTeamMode::Analysis {
            return out;
        }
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
pub(super) fn effective_options<'a>(
    run: &'a WorkflowRun,
    id: &str,
) -> Option<&'a BTreeMap<String, String>> {
    let team = run.team.as_ref()?;
    team.settings.get(id).or_else(|| {
        team.members
            .iter()
            .find(|m| m.role_id == id)
            .map(|m| &m.options)
    })
}

pub(super) fn model_effort_for_run(run: &WorkflowRun, id: &str) -> String {
    let Some(def) = run.template.steps.iter().find(|s| s.id == id) else {
        return String::new();
    };
    if def.kind == WorkflowStepKind::Human {
        return assets::t("team.you").to_owned();
    }
    let member = run
        .team
        .as_ref()
        .and_then(|t| t.members.iter().find(|m| m.role_id == id));
    let opts = run
        .team
        .as_ref()
        .and_then(|t| t.settings.get(id))
        .or_else(|| member.map(|m| &m.options));
    let agent = member
        .and_then(|m| m.agent_id.as_deref())
        .or(def.agent_id.as_deref());
    super::route::model_effort_label(def, opts, agent)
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
    delivery: Option<&WorkflowDelivery>,
    delivery_failed: bool,
    math: &mut crate::Math,
    images: &mut crate::inline_images::Images,
) {
    let width = ui.available_width();
    let done = run.status == WorkflowRunStatus::Done;
    let key = ("team-run-details", &run.id);
    let mut details = ui.local(key, || false);
    let primary = done && !details;
    let two_columns = width >= 1020. * ui.theme().text_scale.clamp(1., 1.2);
    let wide = two_columns && !primary;
    let open = map.get_or_insert(two_columns);
    let inner = (width.min(if primary { 930. } else { 1220. }) - 24.).max(0.);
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
                        if done {
                            delivery_summary(
                                ui,
                                run,
                                acts,
                                history,
                                delivery,
                                delivery_failed,
                                connected,
                                math,
                                images,
                            );
                            let label = assets::t(if details {
                                "item.showLess"
                            } else {
                                "team.runDetails"
                            });
                            let arrow = assets::icon_color_at(
                                ui,
                                if details {
                                    "chevron-up"
                                } else {
                                    "chevron-down"
                                },
                                false,
                                ui.theme().muted_foreground,
                                14.,
                            );
                            if ui.button(label).small().ghost().icon(&arrow).clicked() {
                                details = !details;
                                ui.request_repaint();
                            }
                            if primary {
                                return;
                            }
                        }
                        status(ui, run, acts, notes, connected);
                        exchange_panel(ui, run, acts);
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
    if done {
        ui.local_mut(key, || false, |v| *v = details);
    }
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
    report: Option<OpenReport>,
    delivery_index: Option<DeliveryIndex>,
}

struct ReportRow {
    report: usize,
    state: usize,
    links: Vec<usize>,
}

struct DeliveryIndex {
    run_id: String,
    revision: i64,
    rows: Vec<ReportRow>,
}

impl DeliveryIndex {
    fn new(run: &WorkflowRun, delivery: &WorkflowDelivery) -> Self {
        let states: std::collections::HashMap<_, _> = run
            .steps
            .iter()
            .enumerate()
            .filter(|(_, s)| s.status == WorkflowStepStatus::Done)
            .map(|(i, s)| (s.step_id.as_str(), i))
            .collect();
        let mut linked = std::collections::HashSet::new();
        let mut rows = Vec::with_capacity(delivery.reports.len());
        for (index, report) in delivery.reports.iter().enumerate() {
            let Some(&state) = states.get(report.step_id.as_str()) else {
                continue;
            };
            let cwd = report_cwd(run, &run.steps[state]);
            let links = report
                .links
                .iter()
                .enumerate()
                .filter_map(|(i, href)| {
                    (supported_link(href) && linked.insert((cwd, href.as_str()))).then_some(i)
                })
                .collect();
            rows.push(ReportRow {
                report: index,
                state,
                links,
            });
        }
        Self {
            run_id: run.id.clone(),
            revision: run.updated_at,
            rows,
        }
    }
}

fn report_cwd<'a>(run: &'a WorkflowRun, state: &'a WorkflowStepState) -> &'a str {
    state
        .cwd
        .as_deref()
        .filter(|p| !p.trim().is_empty())
        .unwrap_or(&run.cwd)
}

struct OpenReport {
    run_id: String,
    step_id: String,
    revision: i64,
    markdown: crate::document::DeferredMarkdown,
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
        .position(|s| matches!(s.state, Stage::Attention | Stage::Waiting))
        .or_else(|| stages.iter().position(|s| s.state == Stage::Active))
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
                    let glyph = if team.mode == WorkflowTeamMode::Custom {
                        "git-branch"
                    } else if implementation {
                        "circle-check"
                    } else {
                        "search"
                    };
                    ui.image(&assets::icon_color_at(ui, glyph, false, ink, 12.))
                        .size(12, 12);
                    ui.text(assets::t(if team.mode == WorkflowTeamMode::Custom {
                        "team.custom"
                    } else if implementation {
                        "team.implementation"
                    } else {
                        "team.analysis"
                    }))
                    .text_size(11.5)
                    .font_semibold()
                    .text_color(ink.mix(theme.foreground, 0.2));
                });

            if team.mode != WorkflowTeamMode::Custom
                && let Some(key) = team.policy.as_ref().and_then(|p| route_policy_key(p.route))
            {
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

            if !ended
                && let Some(result) = team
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
            // Keep even a very long launch brief above the decision without pushing
            // its controls below the fold. The full task stays one click away.
            let key = ("full-task", &run.id);
            let full = ui.local(key, || false);
            let long = task.len() > 160 || task.lines().count() > 2;
            let display = if full || !long {
                task.as_str()
            } else {
                &task[..task.floor_char_boundary(task.len().min(512))]
            };
            let task_label = ui
                .text(display)
                .text_size(14.5)
                .font_semibold()
                .line_height(21.)
                .w_fill()
                .selectable();
            if long && !full {
                task_label.line_clamp(2);
            } else {
                task_label.response();
            }
            if long
                && ui
                    .button(assets::t(if full { "item.showLess" } else { "files.more" }))
                    .small()
                    .ghost()
                    .clicked()
            {
                ui.local_mut(key, || false, |v| *v = !full);
            }
        }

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
                                let decision = def.id == TEAM_SYNTHESIS
                                    && !def.send_back.is_empty()
                                    && run.attention.iter().any(|a| {
                                        a.step_id == def.id && a.remedy == WorkflowRemedy::Decide
                                    });
                                ui.text(if decision {
                                    assets::t("team.disputeDecision")
                                } else {
                                    &def.title
                                })
                                .text_size(13.)
                                .font_semibold()
                                .w_fill();
                                if def.kind == WorkflowStepKind::Human
                                    && team.mode == WorkflowTeamMode::Custom
                                    && !def.prompt.trim().is_empty()
                                {
                                    ui.text(&def.prompt).text_size(12.).w_fill().selectable();
                                }
                                if def.kind == WorkflowStepKind::Human
                                    && !ended
                                    && team.mode != WorkflowTeamMode::Custom
                                {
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

        // During a dispute the report comparison immediately follows the decision.
        // Do not interpose another chart or a redundant "nothing running" row.
        let mediating = run.steps.iter().any(|step| {
            step.step_id == TEAM_SYNTHESIS
                && (waiting(step.status) || step.status == WorkflowStepStatus::AwaitingFix)
        });
        if !mediating && (team.mode != WorkflowTeamMode::Custom || stages.len() <= 6) {
            stage_trace(ui, &stages, here);
        }

        // Who works right now.
        let working: Vec<_> = if ended {
            Vec::new()
        } else {
            run.steps.iter().filter(|s| active(s.status)).collect()
        };
        if !working.is_empty() || (attention.is_empty() && !ended && !mediating) {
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

        if run.status != WorkflowRunStatus::Done
            && team
                .send_back_notes
                .last()
                .is_none_or(|n| n.from_step != TEAM_SYNTHESIS)
        {
            latest_feedback(ui, run);
        }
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
            matches!(d.id.as_str(), TEAM_AUTHOR | TEAM_VERIFIER) || is_reviewer(run, &d.id)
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

/// Attribute delegated tasks to the original role, which owns the shared return limit.
fn exchange_panel(ui: &mut Ui<'_>, run: &WorkflowRun, acts: &mut Vec<Act>) {
    let Some(team) = run.team.as_ref() else {
        return;
    };
    let Some(saved) = run
        .template
        .team
        .as_ref()
        .filter(|t| t.consensus == Some(true))
    else {
        return;
    };
    if (team.mode == WorkflowTeamMode::Custom && !saved.coordinates_custom())
        || team
            .policy
            .as_ref()
            .is_some_and(|p| p.route == TeamRoute::Direct)
    {
        return;
    }
    let Some(ids) = &team.selection else {
        return;
    };
    if ids.len() < 2 {
        if run.status != WorkflowRunStatus::Done {
            ui.text(assets::t("team.noDiscussion"))
                .muted()
                .text_size(12.)
                .w_fill();
        }
        return;
    }
    let Some(join) = run.steps.iter().find(|s| s.step_id == TEAM_SYNTHESIS) else {
        return;
    };
    let last = team
        .send_back_notes
        .iter()
        .rev()
        .find(|n| n.from_step == TEAM_SYNTHESIS);
    // A first-pass agreement needs no comparison. A pending decision can
    // precede the first actual return, including when a role has a zero limit.
    let deciding = join.status == WorkflowStepStatus::NeedsAttention
        && run
            .attention
            .iter()
            .find(|a| a.step_id == TEAM_SYNTHESIS)
            .map_or(join.result.is_some(), |a| {
                a.remedy == WorkflowRemedy::Decide
            });
    let revising = join.status == WorkflowStepStatus::AwaitingFix;
    if !deciding && !revising && last.is_none() {
        return;
    }
    let theme = ui.theme();
    let expanded = (deciding || revising)
        && !matches!(
            run.status,
            WorkflowRunStatus::Done | WorkflowRunStatus::Stopped
        );
    let key = ("compare-reports", &run.id, join.rounds, expanded);
    let mut show = ui.local(key, || expanded);
    let wide = ui.available_width() >= 545. * theme.text_scale.clamp(1., 1.25);
    card_frame(ui, (12., 10.), |ui| {
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(assets::t("team.exchange"))
                .font_semibold()
                .text_size(13.);
            ui.text(assets::t("workflow.round").replace("{n}", &join.rounds.to_string()))
                .muted()
                .text_size(12.)
                .truncate()
                .w_fill();
            if ui
                .button(assets::t(if show {
                    "item.showLess"
                } else {
                    "team.compareEvidence"
                }))
                .small()
                .ghost()
                .clicked()
            {
                show = !show;
            }
        });
        if !show {
            return;
        }
        // Only read the report rows when the user needs the comparison. The
        // engine places each delegated assignment at the same selection index.
        let owner = |index: usize| {
            team.assignments
                .get(index)
                .map_or(ids[index].as_str(), |a| a.role.as_str())
        };
        let mut used = BTreeMap::new();
        let mut feedback = BTreeMap::new();
        if let Some(last) = last.filter(|_| !deciding) {
            for note in team
                .send_back_notes
                .iter()
                .rev()
                .filter(|n| n.from_step == TEAM_SYNTHESIS)
                .take_while(|n| n.round == last.round)
            {
                feedback.entry(note.to_step.as_str()).or_insert(note);
            }
        }
        let rows = ids
            .iter()
            .enumerate()
            .filter_map(|(i, id)| {
                let state = run.steps.iter().find(|s| s.step_id == *id)?;
                let step = run.template.steps.iter().find(|s| s.id == *id)?;
                *used.entry(owner(i)).or_insert(0u32) += state.sent_back;
                let note = feedback.get(id.as_str()).copied();
                Some((i, step, state, note))
            })
            .collect::<Vec<_>>();
        if let Some(summary) = join.result.as_deref().filter(|s| !s.trim().is_empty()) {
            ui.text(summary)
                .text_size(13.)
                .line_height(19.)
                .line_clamp(4)
                .w_fill()
                .selectable();
            if join.thread_id.is_some()
                && ui
                    .button(assets::t("team.openResult"))
                    .small()
                    .ghost()
                    .clicked()
            {
                acts.push(Act::OpenStep(join.step_id.clone()));
            }
        }
        for pair in rows.chunks(if wide { 2 } else { 1 }) {
            ui.row().w_fill().items_start().gap(8).children(|ui| {
                for &(i, step, state, note) in pair {
                    ui.key(&step.id, |ui| {
                        ui.column()
                            .w_fill()
                            .gap(6)
                            .p(10)
                            .rounded(10)
                            .bg(theme.muted)
                            .children(|ui| {
                                let spent = used[owner(i)];
                                let available = step.send_back_limit.saturating_sub(spent);
                                let budget = assets::t("team.automatic")
                                    .replace("{used}", &spent.to_string())
                                    .replace("{limit}", &step.send_back_limit.to_string());
                                let ink = if available == 0 && expanded {
                                    theme.warning.mix(theme.foreground, 0.3)
                                } else {
                                    theme.muted_foreground
                                };
                                ui.row().w_fill().gap(8).items_center().children(|ui| {
                                    canvas::sized_mark(
                                        ui,
                                        step.agent_id.as_deref().map(arco_proto::harness_of),
                                        20.,
                                    );
                                    ui.text(&step.title)
                                        .font_semibold()
                                        .text_size(12.5)
                                        .truncate()
                                        .w_fill()
                                        .tooltip(&step.title);
                                    ui.text(assets::t(canvas::status_key(state.status)))
                                        .muted()
                                        .text_size(11.);
                                });
                                ui.text(format!(
                                    "{} · {}",
                                    budget,
                                    assets::t("team.returnsLeft")
                                        .replace("{n}", &available.to_string())
                                ))
                                .text_color(ink)
                                .text_size(11.5)
                                .w_fill();
                                if let Some(note) = note {
                                    for comment in &note.comments {
                                        ui.text(comment)
                                            .line_clamp(3)
                                            .tooltip(comment)
                                            .text_color(theme.warning.mix(theme.foreground, 0.45))
                                            .text_size(12.)
                                            .w_fill()
                                            .selectable();
                                    }
                                }
                                if let Some(raw) =
                                    state.result.as_deref().filter(|s| !s.trim().is_empty())
                                {
                                    let line = summary_text(raw);
                                    ui.text(&line)
                                        .w_fill()
                                        .text_size(12.5)
                                        .line_height(18.)
                                        .line_clamp(4)
                                        .tooltip(&line);
                                }
                                if state.thread_id.is_some()
                                    && ui
                                        .button(assets::t("team.openSession"))
                                        .aria_label(format!(
                                            "{} · {}",
                                            assets::t("team.openSession"),
                                            step.title
                                        ))
                                        .small()
                                        .outline()
                                        .clicked()
                                {
                                    acts.push(Act::OpenStep(step.id.clone()));
                                }
                            });
                    });
                }
            });
        }
    });
    ui.local_mut(key, || expanded, |v| *v = show);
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

/// Keep the frame's summary small. The report reader below owns the full Markdown.
fn summary_text(raw: &str) -> &str {
    let text = raw[..raw.floor_char_boundary(raw.len().min(1024))].trim();
    let summary = text
        .lines()
        .map(str::trim)
        .find(|line| {
            !line.is_empty()
                && !line.starts_with('#')
                && !line.starts_with("```")
                && !(line.starts_with('[') && line.contains("]("))
        })
        .or_else(|| text.lines().next())
        .unwrap_or_default();
    summary.trim_start_matches('#').trim().trim_matches('*')
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostCheck {
    None,
    Passed,
    Failed,
    Unknown,
}

fn host_check(requested: bool, evidence: Option<&arco_proto::rpc::TeamEvidence>) -> HostCheck {
    match evidence {
        Some(e) if requested && e.failure.is_some() => HostCheck::Failed,
        Some(e) if e.exit_code.is_some_and(|n| n != 0) => HostCheck::Failed,
        Some(e) if requested && e.failure.is_none() && e.exit_code == Some(0) => HostCheck::Passed,
        _ if requested => HostCheck::Unknown,
        _ => HostCheck::None,
    }
}

pub(super) fn check_label(
    team: &arco_proto::rpc::WorkflowRunTeam,
    theme: &cpui::Theme,
) -> (&'static str, Color) {
    let requested = team.policy.as_ref().is_some_and(|p| p.check.is_some());
    match host_check(requested, team.evidence.as_ref()) {
        HostCheck::Passed => ("team.hostPassed", theme.success),
        HostCheck::Failed => ("team.hostFailed", theme.danger),
        HostCheck::Unknown => ("team.hostUnknown", theme.warning),
        HostCheck::None => ("team.hostNotRun", theme.muted_foreground),
    }
}

fn delivery_summary(
    ui: &mut Ui<'_>,
    run: &WorkflowRun,
    acts: &mut Vec<Act>,
    history: &mut History,
    delivery: Option<&WorkflowDelivery>,
    failed: bool,
    connected: bool,
    math: &mut crate::Math,
    images: &mut crate::inline_images::Images,
) {
    let Some(team) = &run.team else {
        return;
    };
    let theme = ui.theme();
    let delivery = delivery.filter(|d| d.run_id == run.id && d.run_version == run.updated_at);
    if history
        .report
        .as_ref()
        .is_some_and(|r| r.run_id != run.id || r.revision != run.updated_at)
    {
        history.report = None;
    }
    let (check, ink) = check_label(team, &theme);
    card_frame(ui, (16., 15.), |ui| {
        ui.row()
            .w_fill()
            .gap(8)
            .items_center()
            .flex_wrap()
            .children(|ui| {
                ui.image(&assets::icon_color_at(
                    ui,
                    "circle-check",
                    false,
                    theme.success,
                    16.,
                ))
                .size(16, 16);
                ui.text(assets::t("route.deliverable"))
                    .font_semibold()
                    .text_size(15.);
                ui.row()
                    .px(8)
                    .py(2)
                    .rounded_full()
                    .bg(ink.alpha(0.09))
                    .children(|ui| {
                        ui.text(assets::t(check))
                            .text_size(11.5)
                            .text_color(ink.mix(theme.foreground, 0.35));
                    });
                if team.origin_thread_id.is_some() {
                    ui.text(assets::t(match team.result_sent {
                        Some(true) => "team.sent",
                        Some(false) => "team.checkOrigin",
                        None => "team.notSent",
                    }))
                    .muted()
                    .text_size(12.);
                }
            });
        if let Some(task) = &run.task {
            ui.text(task)
                .w_fill()
                .text_size(12.)
                .line_clamp(2)
                .muted()
                .selectable();
        }
        if run.template.team.as_ref().is_some_and(|t| {
            t.consensus == Some(true)
                && (team.mode != WorkflowTeamMode::Custom || t.coordinates_custom())
        }) && team
            .policy
            .as_ref()
            .is_none_or(|p| p.route != TeamRoute::Direct)
            && team.selection.as_ref().is_some_and(|ids| ids.len() < 2)
        {
            ui.text(assets::t("team.noDiscussion"))
                .text_size(12.)
                .muted()
                .w_fill();
        }
        let Some(delivery) = delivery else {
            history.delivery_index = None;
            history.report = None;
            // Older cores and unavailable snapshots must still lead to the original sessions.
            for def in run.delivery_steps() {
                if let Some(state) = run
                    .steps
                    .iter()
                    .find(|s| s.step_id == def.id && s.status == WorkflowStepStatus::Done)
                {
                    ui.key(&def.id, |ui| {
                        ui.separator();
                        ui.row().w_fill().items_center().gap(6).children(|ui| {
                            ui.text(&def.title)
                                .font_semibold()
                                .text_size(13.)
                                .truncate()
                                .w_fill();
                            if state.thread_id.is_some()
                                && ui
                                    .button(assets::t("team.openResult"))
                                    .small()
                                    .outline()
                                    .clicked()
                            {
                                acts.push(Act::OpenStep(def.id.clone()));
                            }
                        });
                        if let Some(result) = &state.result {
                            ui.text(summary_text(result))
                                .w_fill()
                                .text_size(13.)
                                .line_clamp(4)
                                .selectable();
                        }
                    });
                }
            }
            if !run.steps.iter().any(|s| s.result.is_some()) {
                ui.text(assets::t("team.noReport")).muted().w_fill();
            } else if failed || !connected {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text(assets::t("team.reportUnavailable"))
                        .text_size(12.)
                        .text_color(theme.warning.mix(theme.foreground, 0.3))
                        .w_fill();
                    if ui
                        .button(assets::t("common.retry"))
                        .small()
                        .outline()
                        .disabled(!connected)
                        .clicked()
                    {
                        acts.push(Act::RetryDelivery);
                    }
                });
            } else {
                ui.row().gap(6).items_center().children(|ui| {
                    crate::activity::loading(ui, 14.);
                    ui.text(assets::t("common.loading")).text_size(12.).muted();
                });
            }
            return;
        };
        if history
            .delivery_index
            .as_ref()
            .is_none_or(|d| d.run_id != run.id || d.revision != run.updated_at)
        {
            history.delivery_index = Some(DeliveryIndex::new(run, delivery));
        }
        // Reuse only indices. A frame borrows report bodies from the RPC snapshot;
        // no cached pointer survives replacement or a navigation to another run.
        let index = history
            .delivery_index
            .as_ref()
            .expect("index for this delivery");
        if index.rows.is_empty() {
            ui.text(assets::t("team.noReport")).muted();
        }
        for row in &index.rows {
            let (Some(report), Some(state)) =
                (delivery.reports.get(row.report), run.steps.get(row.state))
            else {
                continue;
            };
            if report.step_id != state.step_id {
                continue;
            }
            let cwd = report_cwd(run, state);
            ui.key(("delivery", &report.step_id), |ui| {
                ui.separator();
                let title = report.title.as_str();
                let open = history
                    .report
                    .as_ref()
                    .is_some_and(|r| r.step_id == report.step_id);
                ui.row().w_fill().items_center().gap(7).children(|ui| {
                    ui.text(title)
                        .font_semibold()
                        .text_size(if report.terminal { 14. } else { 12.5 })
                        .tooltip(title)
                        .truncate()
                        .w_fill();
                    if state.thread_id.is_some()
                        && assets::button(
                            ui,
                            "arrow-up-right",
                            format!("{} · {title}", assets::t("team.openSession")),
                        )
                    {
                        acts.push(Act::OpenStep(report.step_id.clone()));
                    }
                    let label = assets::t(if open {
                        "item.showLess"
                    } else {
                        "team.deliveryBody"
                    });
                    if ui
                        .button(label)
                        .aria_label(format!("{label} · {title}"))
                        .small()
                        .outline()
                        .clicked()
                    {
                        history.report = (!open).then(|| OpenReport {
                            run_id: run.id.clone(),
                            step_id: report.step_id.clone(),
                            revision: run.updated_at,
                            markdown: Default::default(),
                        });
                        ui.request_repaint();
                    }
                });
                if report.terminal && !open {
                    ui.text(summary_text(&report.body))
                        .text_size(14.)
                        .line_height(21.)
                        .w_fill()
                        .line_clamp(4)
                        .selectable();
                }
                if report.truncated {
                    ui.text(assets::t("team.reportClipped"))
                        .w_fill()
                        .muted()
                        .text_size(11.5);
                }
                for &i in &row.links {
                    let Some(href) = report.links.get(i) else {
                        continue;
                    };
                    if ui.key(href, |ui| {
                        ui.action_row(href, None, |ui, r| {
                            ui.row()
                                .w_fill()
                                .items_center()
                                .gap(7)
                                .px(8)
                                .py(6)
                                .rounded(7)
                                .bg(theme.accent.alpha(if r.hovered() { 0.1 } else { 0.045 }))
                                .children(|ui| {
                                    ui.image(&assets::icon_color_at(
                                        ui,
                                        "file-text",
                                        false,
                                        theme.accent,
                                        14.,
                                    ))
                                    .size(14, 14);
                                    ui.text(href)
                                        .text_color(theme.accent)
                                        .text_size(12.5)
                                        .truncate()
                                        .w_fill()
                                        .tooltip(href);
                                });
                        })
                        .clicked()
                    }) {
                        acts.push(Act::OpenDelivery(href.clone(), cwd.to_owned()));
                    }
                }
                if let Some(current) = history
                    .report
                    .as_mut()
                    .filter(|r| r.step_id == report.step_id)
                {
                    ui.key(("body", run.updated_at), |ui| {
                        report_body(ui, report, cwd, &mut current.markdown, math, images, acts)
                    });
                }
            });
        }
        if team.origin_thread_id.is_some() {
            ui.text(assets::t("team.deliveryHint"))
                .muted()
                .text_size(12.)
                .w_fill();
        }
    });
}

fn supported_link(href: &str) -> bool {
    if href.chars().any(char::is_control) || href.len() > 2048 {
        return false;
    }
    if href.starts_with("https://") || href.starts_with("http://") {
        return reqwest::Url::parse(href).is_ok_and(|url| {
            url.has_host() && url.username().is_empty() && url.password().is_none()
        });
    }
    crate::document::local_file(href).is_some_and(|(path, _)| {
        !path.chars().any(char::is_control)
            && !matches!(path.as_bytes(), [b'/' | b'\\', b'/' | b'\\', ..])
    })
}

/// Parse just the selected report in the history pool. The virtualized list
/// avoids measuring offscreen blocks on every frame of a long result.
fn report_body(
    ui: &mut Ui<'_>,
    report: &WorkflowDeliveryReport,
    cwd: &str,
    markdown: &mut crate::document::DeferredMarkdown,
    math: &mut crate::Math,
    images: &mut crate::inline_images::Images,
    acts: &mut Vec<Act>,
) {
    ui.row().w_fill().justify_end().children(|ui| {
        crate::painting::copy_code(ui, &report.body);
    });
    let Some(blocks) = markdown.blocks(ui, &report.body) else {
        crate::activity::loading(ui, 14.);
        return;
    };
    let key = ("delivery-body", &report.step_id);
    let mut paint = |ui: &mut Ui<'_>, index: usize| {
        let block = &blocks[index];
        let gap = if index == 0 || block.markup().is_some_and(|m| m.before.is_some()) {
            0.
        } else {
            crate::document::block_gap(&blocks[index - 1], block)
        };
        ui.selection_block(key, [0, index as u64, 0], |ui| {
            ui.column().w_fill().pt(gap).pr(10).children(|ui| {
                // No report may initiate image loads when opened. Navigation
                // only happens on an explicit click, with this step's cwd.
                if let crate::document::Block::InlineImage { alt, .. } = block.content() {
                    ui.text(alt).muted().selectable().w_fill();
                } else if let Some(crate::PaintAction::Link(url)) =
                    crate::paint_block(ui, block, math, images, cwd)
                    && supported_link(&url)
                {
                    acts.push(Act::OpenDelivery(url, cwd.to_owned()));
                }
            });
        });
    };
    if blocks.len() <= 8 && report.body.len() <= 1200 {
        ui.column().w_fill().gap(0).children(|ui| {
            for i in 0..blocks.len() {
                paint(ui, i);
            }
        });
    } else {
        let height = (ui.window_size().1 * 0.38).clamp(128., 380.);
        ui.list(blocks.len())
            .estimated_row_height(32)
            .h(height)
            .scrollbar(cpui::Scrollbar::Auto)
            .show(paint);
    }
    if let Some(range) = ui.take_selection_copy(key) {
        ui.copy_text(crate::Timeline::selected_blocks(blocks, range));
    }
}

pub(super) fn evidence_label(run: &WorkflowRun) -> String {
    let Some(team) = &run.team else {
        return String::new();
    };
    let Some(e) = &team.evidence else {
        return assets::t(if team.policy.as_ref().is_some_and(|p| p.check.is_some()) {
            "team.hostUnknown"
        } else {
            "team.reportOnly"
        })
        .to_owned();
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
        _ if team.policy.as_ref().is_some_and(|p| p.check.is_some()) => {
            assets::t("team.hostUnknown").to_owned()
        }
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
    if team.mode == WorkflowTeamMode::Custom && status_of(run, TEAM_SYNTHESIS).is_none() {
        return;
    }
    let join = if status_of(run, TEAM_SYNTHESIS).is_some() {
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

        if let Some(team) = &run.team
            && let Some(evidence) = &team.evidence
        {
            let failed =
                evidence.failure.is_some() || evidence.exit_code.is_some_and(|code| code != 0);
            let ink = if failed {
                theme.danger
            } else {
                check_label(team, &theme).1
            };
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

        if !uses_team_route(run) {
            return;
        }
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
        if !*open {
            return;
        }
        let clicked = if team.mode == WorkflowTeamMode::Custom {
            super::route::custom_route(ui, &run.template.steps, Some(run), selected, false)
        } else {
            super::route::route(ui, saved, team.mode, Some(run), selected)
        };
        if let Some(id) = clicked
            && run.steps.iter().any(|s| s.step_id == id)
        {
            acts.push(Act::OpenStep(id));
        }
    });
}

#[cfg(test)]
mod delivery_tests {
    use super::*;

    #[test]
    fn host_check_requires_both_a_command_and_clean_success() {
        let mut evidence = arco_proto::rpc::TeamEvidence::default();
        assert_eq!(host_check(false, None), HostCheck::None);
        assert_eq!(host_check(false, Some(&evidence)), HostCheck::None);
        assert_eq!(host_check(true, None), HostCheck::Unknown);
        assert_eq!(host_check(true, Some(&evidence)), HostCheck::Unknown);
        evidence.exit_code = Some(0);
        assert_eq!(host_check(false, Some(&evidence)), HostCheck::None);
        assert_eq!(host_check(true, Some(&evidence)), HostCheck::Passed);
        evidence.failure = Some("The workspace changed".to_owned());
        assert_eq!(host_check(true, Some(&evidence)), HostCheck::Failed);
        evidence.failure = None;
        evidence.exit_code = Some(1);
        assert_eq!(host_check(true, Some(&evidence)), HostCheck::Failed);
    }

    #[test]
    fn a_report_summary_prefers_first_prose_and_stays_utf8_bounded() {
        assert_eq!(
            summary_text("# Plan\n\n[Notes](notes.md)\n**Use a stable id.**\nFollow up"),
            "Use a stable id."
        );
        assert_eq!(summary_text(&"界".repeat(500)).len(), 1023);
    }

    #[test]
    fn the_same_document_is_distinct_in_each_worktree() {
        let mut run = super::super::tests::team_run_fixture("r", "origin");
        for (id, cwd) in [
            ("first", None),
            ("duplicate", Some("")),
            ("branch", Some("other")),
        ] {
            run.steps.push(serde_json::from_value(json!({
                "stepId":id, "status":"done", "cwd":cwd,"rounds":1,"sentBack":0,"sendBackUsed":0,"feedback":[]
            })).unwrap());
        }
        let delivery = WorkflowDelivery {
            run_id: run.id.clone(),
            run_version: run.updated_at,
            reports: ["branch", "first", "duplicate", "unknown"]
                .into_iter()
                .map(|id| WorkflowDeliveryReport {
                    step_id: id.into(),
                    title: id.into(),
                    body: "Text".into(),
                    truncated: false,
                    terminal: true,
                    links: vec![
                        "docs/result.md".into(),
                        "javascript:alert(1)".into(),
                        "//network/path".into(),
                        "https://example.org/report".into(),
                    ],
                })
                .collect(),
        };
        let index = DeliveryIndex::new(&run, &delivery);
        assert_eq!(index.rows.len(), 3);
        assert_eq!(index.rows[0].state, 2);
        assert_eq!(index.rows[0].links, [0, 3]);
        assert_eq!(index.rows[1].links, [0, 3]);
        assert!(index.rows[2].links.is_empty());
    }
}
