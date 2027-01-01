//! Inline workflow session. Switching steps replaces one child subscription
//! and keeps drafts and pending sends bound to the original thread.
use super::{
    Conversation, Page, Pending, Request, Ui, WorkflowRun, WorkflowStepStatus as S, assets, canvas,
};
use arco_proto::rpc::{WorkflowStep, WorkflowStepKind, WorkflowStepState};
use serde_json::json;

#[derive(Default)]
pub(crate) struct StepView {
    pub(super) full: bool,
    pub(super) peek: bool,
    stages: Vec<Vec<usize>>,
    previews: std::collections::HashMap<usize, ResultPreview>,
    overlay: bool,
    pub(super) follow: bool,
    input: Option<cpui::Response>,
    error: String,
    thread: Option<String>,
}

pub(super) fn landing_step(run: &WorkflowRun) -> Option<&str> {
    // A finished team analysis opens on its result, also when it is opened again later.
    if run.status == arco_proto::rpc::WorkflowRunStatus::Done
        && let Some(result) = run.team.as_ref().and_then(|t| t.result_step.as_deref())
    {
        return Some(result);
    }
    if run.team.is_some() {
        // A team opens on its progress, where the current stage and the reasons of send-backs
        // are. Only an acceptance that waits opens with its reports.
        return run
            .steps
            .iter()
            .find(|s| {
                s.step_id == arco_proto::rpc::TEAM_ACCEPTANCE && s.status == S::AwaitingDecision
            })
            .map(|s| s.step_id.as_str());
    }
    if run.status == arco_proto::rpc::WorkflowRunStatus::Done
        && let Some(accept) = run
            .template
            .steps
            .iter()
            .rev()
            .find(|s| s.kind == WorkflowStepKind::Human && s.next.is_empty())
    {
        return Some(&accept.id);
    }
    let step = run
        .steps
        .iter()
        .find(|s| matches!(s.status, S::AwaitingInput | S::AwaitingDecision))
        .or_else(|| {
            run.steps
                .iter()
                .find(|s| matches!(s.status, S::Running | S::Queued))
        })
        .or_else(|| {
            run.steps
                .iter()
                .find(|s| s.status == S::NeedsAttention && s.thread_id.is_some())
        })
        .or_else(|| {
            run.attention
                .is_empty()
                .then(|| run.steps.iter().rev().find(|s| s.thread_id.is_some()))
                .flatten()
        });
    step.map(|s| s.step_id.as_str())
}

impl Conversation {
    pub(super) fn open_step_session(&mut self, id: String) {
        let state = &mut self.product.workflows;
        let Some(Page::Run(run)) = &state.page else {
            return;
        };
        let Some(run) = state.runs.get(run) else {
            return;
        };
        if !run.template.steps.iter().any(|s| s.id == id) {
            return;
        }
        if state.selected.as_ref() == Some(&id) && state.step_view.is_some() {
            return;
        }
        state.selected = Some(id);
        state.reveal_step = true;
        state.step_view = Some(Box::default());
        if self.child.visible() {
            self.close_child();
        }
        #[cfg(windows)]
        self.cancel_voice();
    }

    pub(crate) fn workflow_message_error(&mut self, message: &str) {
        if self.previewing_task()
            && let Some(task) = &mut self.product.workflows.task_preview
        {
            task.error = message.to_owned();
        }
        if let Some(view) = self.product.workflows.step_view.as_mut() {
            view.error = message.to_owned();
        }
    }

    pub(crate) fn close_step_session(&mut self) {
        self.product.workflows.step_view = None;
        if self.child.visible() {
            self.close_child();
        }
        if self.behind && !self.workflows_open() {
            self.reopen();
        }
    }

    fn attach_step_thread(&mut self, thread: &str) {
        if thread == self.selected {
            self.child.id = thread.to_owned();
            self.reload_child();
        } else {
            self.open_child(thread.to_owned(), None);
        }
    }

    pub(super) fn workflow_session_page(&mut self, ui: &mut Ui<'_>) {
        let state = &self.product.workflows;
        let Some(run) = (match &state.page {
            Some(Page::Run(id)) => state.runs.get(id).cloned(),
            _ => None,
        }) else {
            return self.close_step_session();
        };
        let Some((index, def)) = run
            .template
            .steps
            .iter()
            .enumerate()
            .find(|(_, d)| Some(&d.id) == state.selected.as_ref())
        else {
            return self.close_step_session();
        };
        let Some(step) = super::step_state(&run, index, def) else {
            return self.close_step_session();
        };
        let Some(mut view) = self.product.workflows.step_view.take() else {
            return;
        };
        if view.thread != step.thread_id {
            if self.child.visible() {
                self.close_child();
            }
            view.input = None;
            view.thread = step.thread_id.clone();
        }
        if let Some(thread) = step.thread_id.as_deref()
            && !self.child.visible()
        {
            self.attach_step_thread(thread);
        }
        let mut close = false;
        let mut acts = Vec::new();
        let connected = self.product.connected;
        let inset = if view.full {
            0.
        } else {
            ((ui.available_width() - 840.) / 2.).max(0.)
        };
        let mut next = None;
        ui.column().fill().gap(0).children(|ui| {
            if !view.peek {
                super::run_header(ui, &run, &mut acts, connected);
            }
            ui.column().fill().px(inset).gap(0).children(|ui| {
                if !view.full && !view.peek {
                    // A coordinator's plan adds steps while the view is open, also while the
                    // user has a draft here: the strip follows the graph, the draft stays.
                    if view.stages.iter().map(Vec::len).sum::<usize>() != run.template.steps.len() {
                        view.stages = canvas::stages(&run.template.steps);
                    }
                    next = step_strip(ui, &run, index, &view.stages);
                }
                let nested = step
                    .thread_id
                    .as_deref()
                    .filter(|id| self.child.visible() && **id != self.child.id);
                if let Some(parent) = nested {
                    ui.row()
                        .w_fill()
                        .px(14)
                        .py(6)
                        .items_center()
                        .children(|ui| {
                            if assets::button(ui, "arrow-left", &def.title) {
                                self.close_child();
                                self.attach_step_thread(parent);
                            }
                            ui.text(&def.title).w_fill().truncate();
                            if view.peek {
                                close = assets::button(ui, "x", assets::t("common.close"));
                            }
                        });
                } else {
                    // A model chosen in the session during the run is the one shown.
                    let shown = WorkflowStep {
                        options: super::team_run::effective_options(&run, &def.id)
                            .cloned()
                            .unwrap_or_else(|| def.options.clone()),
                        ..def.clone()
                    };
                    close = view.header(ui, &shown, step);
                }
                ui.separator();
                ui.key((&run.id, &def.id), |ui| {
                    if self.child.visible() {
                        ui.column().fill().pt(4).children(|ui| self.child_ui(ui));
                        if Some(&self.child.id) == step.thread_id.as_ref() {
                            if run.attention.iter().any(|a| {
                                a.step_id == def.id && a.remedy == super::WorkflowRemedy::Decide
                            }) {
                                ui.column().w_fill().p(14).children(|ui| {
                                    super::step_actions(
                                        ui,
                                        &run,
                                        def,
                                        step,
                                        &mut acts,
                                        &mut self.product.workflows.notes,
                                        connected,
                                    );
                                });
                            }
                            self.session_composer(ui, &mut view, &run, step, def, &mut next);
                        }
                    } else {
                        // A team's acceptance keeps Approve and Send back in view below its reports.
                        let team_decision = run.team.is_some()
                            && def.id == arco_proto::rpc::TEAM_ACCEPTANCE
                            && step.status == S::AwaitingDecision
                            && !matches!(
                                run.status,
                                super::WorkflowRunStatus::Done | super::WorkflowRunStatus::Stopped
                            );
                        ui.column().fill().gap(0).children(|ui| {
                            ui.scroll().fill().children(|ui| {
                                ui.column().w_fill().p(18).gap(14).children(|ui| {
                                    if let Some(task) =
                                        run.task.as_deref().filter(|t| !t.is_empty())
                                    {
                                        let fill = ui.theme().muted;
                                        ui.row().w_fill().justify_end().children(|ui| {
                                            ui.column()
                                                .max_w(520)
                                                .rounded(15)
                                                .px(14)
                                                .py(9)
                                                .bg(fill)
                                                .children(|ui| {
                                                    ui.text(task).w_fill().selectable();
                                                });
                                        });
                                    }
                                    if def.kind == WorkflowStepKind::Human {
                                        // A team's acceptance reads the author's, the verification's
                                        // and the review's reports, not only the step before it.
                                        let team_reports = run.team.is_some()
                                            && def.id == arco_proto::rpc::TEAM_ACCEPTANCE;
                                        let reports = [
                                            arco_proto::rpc::TEAM_AUTHOR,
                                            arco_proto::rpc::TEAM_VERIFIER,
                                            arco_proto::rpc::TEAM_REVIEWER,
                                        ];
                                        if team_reports && !def.prompt.trim().is_empty() {
                                            // What to check comes before what to check it against.
                                            let theme = ui.theme();
                                            ui.column()
                                                .w_fill()
                                                .p(12)
                                                .gap(4)
                                                .rounded(14)
                                                .bg(theme.surface.mix(theme.warning, 0.06))
                                                .border(1, theme.border)
                                                .children(|ui| {
                                                    ui.text(assets::t("team.criteria"))
                                                        .text_size(12.)
                                                        .font_semibold()
                                                        .muted();
                                                    ui.text(&def.prompt)
                                                        .text_size(13.)
                                                        .line_height(19.)
                                                        .w_fill()
                                                        .selectable();
                                                    ui.row().w_fill().gap(6).pt(2).children(|ui| {
                                                        ui.image(&assets::icon_color_at(
                                                            ui,
                                                            "triangle-alert",
                                                            false,
                                                            theme.warning,
                                                            13.,
                                                        ))
                                                        .size(13, 13);
                                                        ui.text(super::team_run::evidence_label(
                                                            &run,
                                                        ))
                                                        .text_size(12.)
                                                        .muted()
                                                        .w_fill();
                                                    });
                                                });
                                        }
                                        for (n, source) in
                                            run.template.steps.iter().enumerate().filter(
                                                |(_, s)| {
                                                    if team_reports {
                                                        reports.contains(&s.id.as_str())
                                                    } else {
                                                        s.next.contains(&def.id)
                                                    }
                                                },
                                            )
                                        {
                                            let source_state = super::step_state(&run, n, source);
                                            if let Some(result) = source_state
                                                .and_then(|s| s.result.as_deref())
                                                .filter(|r| !r.is_empty())
                                            {
                                                // A report of an earlier round stays until its step
                                                // reports again; a cut one says so.
                                                let stale = team_reports
                                                    && source_state
                                                        .is_some_and(|s| s.status != S::Done);
                                                let cut = run.team.as_ref().is_some_and(|t| {
                                                    t.truncated.contains(&source.id)
                                                });
                                                let tag = if stale {
                                                    Some(assets::t("team.staleReport"))
                                                } else if cut {
                                                    Some(assets::t("team.truncated"))
                                                } else {
                                                    None
                                                };
                                                let preview = view.previews.entry(n).or_default();
                                                if self.review_preview(
                                                    ui, &run, source, result, tag, preview,
                                                ) {
                                                    next = Some(n);
                                                }
                                            }
                                        }
                                        if team_reports
                                            && !team_decision
                                            && !matches!(step.status, S::Done | S::Stopped)
                                        {
                                            // What each decision does, right above the decision it explains.
                                            let theme = ui.theme();
                                            let left = def
                                                .send_back_limit
                                                .saturating_sub(step.send_back_used);
                                            ui.column()
                                                .w_fill()
                                                .p(12)
                                                .gap(6)
                                                .rounded(14)
                                                .bg(theme.foreground.alpha(0.03))
                                                .border(1, theme.border)
                                                .children(|ui| {
                                                    for (glyph, ink, text) in [
                                                        (
                                                            "circle-check",
                                                            theme.success,
                                                            assets::t("team.approveMeans")
                                                                .to_owned(),
                                                        ),
                                                        (
                                                            "undo-2",
                                                            theme.danger,
                                                            assets::t("team.sendBackMeans")
                                                                .replace(
                                                                    "{left}",
                                                                    &left.to_string(),
                                                                ),
                                                        ),
                                                        (
                                                            "triangle-alert",
                                                            theme.warning,
                                                            super::team_run::evidence_label(&run),
                                                        ),
                                                    ] {
                                                        ui.row().w_fill().gap(7).children(|ui| {
                                                            ui.image(&assets::icon_color_at(
                                                                ui, glyph, false, ink, 14.,
                                                            ))
                                                            .size(14, 14);
                                                            ui.text(&text)
                                                                .text_size(12.5)
                                                                .line_height(18.)
                                                                .w_fill();
                                                        });
                                                    }
                                                });
                                        }
                                    }
                                    let finished = matches!(step.status, S::Done | S::Stopped);
                                    if finished && def.kind == WorkflowStepKind::Human {
                                        let theme = ui.theme();
                                        ui.row().w_fill().items_center().gap(7).py(6).children(
                                            |ui| {
                                                let done = step.status == S::Done;
                                                let glyph =
                                                    if done { "circle-check" } else { "ban" };
                                                let ink = if done {
                                                    theme.success
                                                } else {
                                                    theme.muted_foreground
                                                };
                                                ui.image(&assets::icon_color_at(
                                                    ui, glyph, false, ink, 16.,
                                                ))
                                                .size(16, 16);
                                                ui.text(assets::t(canvas::status_key(step.status)))
                                                    .text_color(ink)
                                                    .text_size(13.);
                                                if !def.prompt.trim().is_empty() {
                                                    ui.text(&def.prompt)
                                                        .text_sm()
                                                        .muted()
                                                        .w_fill()
                                                        .truncate();
                                                }
                                            },
                                        );
                                        return;
                                    }
                                    if team_decision {
                                        return;
                                    }
                                    let theme = ui.theme();
                                    ui.column()
                                        .w_fill()
                                        .p(16)
                                        .gap(10)
                                        .border(1, theme.border)
                                        .rounded(16)
                                        .bg(theme.surface)
                                        .children(|ui| {
                                            ui.text(&def.prompt)
                                                .font_medium()
                                                .text_size(15.)
                                                .w_fill()
                                                .selectable();
                                            if step.status == S::Pending {
                                                ui.text(assets::t("workflow.notStarted")).muted();
                                            }
                                            if !view.error.is_empty() {
                                                ui.text(&view.error)
                                                    .text_color(theme.danger)
                                                    .w_fill();
                                            }
                                            if def.kind == WorkflowStepKind::Human
                                                && def.send_back.len() == 1
                                            {
                                                let targets = def
                                                    .send_back
                                                    .iter()
                                                    .filter_map(|id| {
                                                        run.template
                                                            .steps
                                                            .iter()
                                                            .find(|s| &s.id == id)
                                                            .map(|s| s.title.as_str())
                                                    })
                                                    .collect::<Vec<_>>()
                                                    .join(" · ");
                                                ui.text(format_args!(
                                                    "{}  {targets}",
                                                    assets::t("workflow.sendBackTargets")
                                                ))
                                                .text_sm()
                                                .muted()
                                                .w_fill();
                                            }
                                            super::step_actions(
                                                ui,
                                                &run,
                                                def,
                                                step,
                                                &mut acts,
                                                &mut self.product.workflows.notes,
                                                connected,
                                            );
                                        });
                                });
                            });
                            if team_decision {
                                let theme = ui.theme();
                                let left = def.send_back_limit.saturating_sub(step.send_back_used);
                                ui.separator();
                                ui.column()
                                    .w_fill()
                                    .px(18)
                                    .pt(10)
                                    .pb(14)
                                    .gap(8)
                                    .bg(theme.surface)
                                    .children(|ui| {
                                        for (glyph, ink, text) in [
                                            (
                                                "circle-check",
                                                theme.success,
                                                assets::t("team.approveMeans").to_owned(),
                                            ),
                                            (
                                                "undo-2",
                                                theme.danger,
                                                assets::t("team.sendBackMeans")
                                                    .replace("{left}", &left.to_string()),
                                            ),
                                        ] {
                                            if glyph == "undo-2" && left == 0 {
                                                continue;
                                            }
                                            ui.row().w_fill().gap(7).children(|ui| {
                                                ui.image(&assets::icon_color_at(
                                                    ui, glyph, false, ink, 14.,
                                                ))
                                                .size(14, 14);
                                                ui.text(&text)
                                                    .text_size(12.)
                                                    .line_height(17.)
                                                    .w_fill();
                                            });
                                        }
                                        if !view.error.is_empty() {
                                            ui.text(&view.error).text_color(theme.danger).w_fill();
                                        }
                                        super::step_actions(
                                            ui,
                                            &run,
                                            def,
                                            step,
                                            &mut acts,
                                            &mut self.product.workflows.notes,
                                            connected,
                                        );
                                    });
                            }
                        });
                    }
                });
            });
        });
        if !view.overlay
            && !ui.has_overlay()
            && self.product.dialogs.confirm.is_none()
            && ui.input().preedit.is_empty()
            && ui.take_key(cpui::Key::Escape)
        {
            close = true;
        }
        view.overlay = ui.has_overlay();
        self.product.workflows.step_view = Some(view);
        if close {
            ui.close_dialog("step-preview");
            self.close_step_session();
        } else if let Some(i) = next {
            let peek = self
                .product
                .workflows
                .step_view
                .as_ref()
                .is_some_and(|v| v.peek);
            self.open_step_session(run.template.steps[i].id.clone());
            if let Some(view) = self.product.workflows.step_view.as_mut() {
                view.follow = false;
                view.peek = peek;
                if peek {
                    self.product.workflows.reveal_step = false;
                }
            }
        }
        self.apply_workflow_acts(acts);
    }

    fn session_composer(
        &mut self,
        ui: &mut Ui<'_>,
        view: &mut StepView,
        run: &WorkflowRun,
        step: &WorkflowStepState,
        target: &WorkflowStep,
        next: &mut Option<usize>,
    ) {
        let thread = self.child.id.clone();
        let summary = self
            .product
            .catalogue
            .ids
            .get(&thread)
            .and_then(|at| self.catalog.get(*at));
        let active = matches!(step.status, S::Running | S::AwaitingInput | S::Queued);
        let busy = summary.map_or(active, |s| {
            matches!(
                s.status,
                arco_proto::ThreadStatus::Running | arco_proto::ThreadStatus::AwaitingInput
            )
        });
        let read_only = summary.is_some_and(|s| !s.live && !s.resumable);
        let steer = busy
            && summary.is_some_and(|s| {
                s.can_accept_direct_input.unwrap_or(s.live)
                    && s.resumable
                    && self
                        .product
                        .agents
                        .iter()
                        .any(|a| a.id == s.agent_id && a.capabilities.mid_turn_input)
            });
        let pending = self.product.pending_sends.contains(&thread);
        let changing = self.child.access_pending;
        let dormant = summary
            .filter(|s| !s.live && s.resumable)
            .filter(|s| {
                let mut access = self
                    .child
                    .options
                    .iter()
                    .filter(|o| super::access_option(o));
                if arco_proto::harness_of(&s.agent_id) == "codex" {
                    !access.clone().any(|o| o.id == "approvalPolicy")
                        || !access.any(|o| matches!(o.id.as_str(), "permissions" | "sandbox"))
                } else {
                    access.next().is_none()
                }
            })
            .map(|s| (s.agent_id.clone(), s.cwd.clone()));
        let ready = self.child.ready_to_send()
            && self.product.connected
            && !read_only
            && !changing
            && !pending
            && !self.product.recovery.contains_key(&thread)
            && !self.drafts_send_blocked(&thread);
        let default = self.running_send_mode(steer, false);
        let mut send = None;
        let mut change = None;
        let mut load = false;
        let mut stop = false;
        let mut resume = false;
        // Resend after the user checked the history above and found no such submission.
        let mut resend = false;
        let ended = matches!(
            run.status,
            super::WorkflowRunStatus::Done | super::WorkflowRunStatus::Stopped
        );
        let unknown = !ended
            && run
                .team
                .as_ref()
                .is_some_and(|t| t.unknown_delivery.contains(&step.step_id));
        let theme = ui.theme();
        ui.column()
            .w_fill()
            .px(18)
            .pt(6)
            .pb(16)
            .gap(9)
            .children(|ui| {
                if !view.error.is_empty() {
                    ui.text(&view.error)
                        .text_size(12.)
                        .text_color(theme.danger)
                        .w_fill()
                        .line_clamp(2);
                }
                if self.child.queued > 0 {
                    ui.text(format_args!(
                        "{} · {}",
                        assets::t("composer.queued"),
                        self.child.queued
                    ))
                    .text_size(12.)
                    .muted();
                }
                if !active {
                    let note = if step.status == S::Done {
                        "workflow.followUp"
                    } else {
                        "workflow.sessionOnly"
                    };
                    let info =
                        assets::icon_color_at(ui, "info", false, theme.muted_foreground, 14.);
                    ui.row()
                        .w_fill()
                        .items_center()
                        .gap(6)
                        .px(4)
                        .children(|ui| {
                            ui.image(&info).size(14, 14);
                            ui.text(assets::t(note)).text_size(12.).muted().w_fill();
                        });
                }
                if let Some(a) = run.attention.iter().find(|a| a.step_id == step.step_id) {
                    ui.row().w_fill().items_center().gap(6).children(|ui| {
                        ui.text(&a.reason)
                            .text_size(12.)
                            .text_color(theme.danger)
                            .w_fill()
                            .truncate();
                        use arco_proto::rpc::WorkflowRemedy as R;
                        // An ended run continues nothing; a session still busy has its own Stop
                        // below. Unknown delivery is resent only after the check further down.
                        if let Some(label) = match a.remedy {
                            _ if ended || unknown => None,
                            R::RaiseLimit
                                if (if super::team_run::is_reviewer(&run, &step.step_id) {
                                    super::team_run::review_used(&run)
                                } else {
                                    step.send_back_used
                                }) < arco_proto::rpc::MAX_SEND_BACK_LIMIT =>
                            {
                                Some("workflow.oneMore")
                            }
                            R::Continue => Some("workflow.continue"),
                            _ => None,
                        } {
                            resume = ui
                                .button(assets::t(label))
                                .small()
                                .disabled(!self.product.connected || pending || changing)
                                .clicked();
                        }
                    });
                }
                if unknown {
                    ui.column()
                        .w_fill()
                        .p(10)
                        .gap(7)
                        .rounded(12)
                        .bg(theme.danger.alpha(0.06))
                        .children(|ui| {
                            ui.text(assets::t("team.notDeliveredHere"))
                                .text_size(12.)
                                .w_fill();
                            ui.row()
                                .w_fill()
                                .gap(6)
                                .disabled(!self.product.connected || pending)
                                .children(|ui| {
                                    resend = ui
                                        .button(assets::t("team.notDelivered"))
                                        .small()
                                        .outline()
                                        .clicked();
                                });
                        });
                }
                if read_only {
                    ui.text(assets::t("thread.readOnly")).muted();
                    return;
                }
                let label = assets::t(if steer {
                    "workflow.steerPlaceholder"
                } else {
                    "composer.send"
                });
                let focused = view.input.as_ref().is_some_and(|f| ui.is_focused(f));
                let enter = focused
                    && (view.peek || !ui.has_overlay())
                    && ui.input().preedit.is_empty()
                    && !ui.input().shift
                    && ui.take_key(cpui::Key::Enter);
                let alternate = ui.input().command;
                let mut empty = String::new();
                let rows = if ui.window_size().1 < 650. { 1 } else { 2 };
                let draft = self.drafts.get_mut(&thread).unwrap_or(&mut empty);
                let mut changed = false;
                ui.column()
                    .w_fill()
                    .rounded(17)
                    .bg(theme.surface)
                    .shadow(9, 3, theme.foreground.alpha(0.055))
                    .ring(3, theme.accent.alpha(if focused { 0.065 } else { 0. }))
                    .border(
                        1,
                        if focused {
                            theme.accent.alpha(0.48)
                        } else {
                            theme.border_strong
                        },
                    )
                    .gap(6)
                    .px(12)
                    .py(10)
                    .children(|ui| {
                        ui.row().w_fill().items_center().gap(6).children(|ui| {
                            let mut chip = theme;
                            chip.secondary = theme.accent.alpha(0.08);
                            chip.secondary_foreground = theme.accent;
                            chip.radius_sm = 9.;
                            let arrow =
                                assets::icon_color_at(ui, "chevron-down", false, theme.accent, 13.);
                            let label =
                                format!("{} · {}", assets::t("workflow.onlyTo"), target.title);
                            let trigger = ui.with_theme(chip, |ui| {
                                ui.button(&label)
                                    .icon_end(&arrow)
                                    .icon_end_size(13.)
                                    .small()
                                    .response()
                            });
                            ui.dropdown_menu(&trigger)
                                .side(cpui::Side::Top)
                                .children(|ui| {
                                    for (i, def) in run.template.steps.iter().enumerate() {
                                        if def.kind != WorkflowStepKind::Agent {
                                            continue;
                                        }
                                        let Some(state) = super::step_state(run, i, def) else {
                                            continue;
                                        };
                                        let label = format!(
                                            "{} · {}",
                                            def.title,
                                            assets::t(canvas::status_key(state.status))
                                        );
                                        if ui.key(&def.id, |ui| {
                                            ui.menu_item(label)
                                                .checked(def.id == target.id)
                                                .disabled(state.thread_id.is_none())
                                                .clicked()
                                        }) {
                                            *next = Some(i);
                                        }
                                    }
                                });
                        });
                        let field = ui
                            .textarea(draft)
                            .w_fill()
                            .multiline(rows)
                            .max_rows(6)
                            .aria_label(label)
                            .placeholder(label)
                            .disabled(pending)
                            .unframed()
                            .autofocus()
                            .response();
                        changed = field.changed();
                        view.input = Some(field);
                        let options = &self.child.options;
                        let has_access = options.iter().any(super::access_option);
                        let can_send = ready && !draft.trim().is_empty();
                        ui.row().w_fill().items_center().gap(5).children(|ui| {
                            if has_access || dormant.is_some() {
                                ui.row()
                                    .w_fill()
                                    .items_center()
                                    .gap(5)
                                    .flex_wrap()
                                    .disabled(!ready)
                                    .children(|ui| {
                                        if dormant.is_some() {
                                            load = ui
                                                .button(assets::t("composer.loadOptions"))
                                                .small()
                                                .ghost()
                                                .clicked();
                                        }
                                        for option in
                                            options.iter().filter(|o| super::access_option(o))
                                        {
                                            if let Some(picked) = ui.key(&option.id, |ui| {
                                                crate::chat::access_picker(ui, option)
                                            }) {
                                                change = Some(picked);
                                            }
                                        }
                                        if changing {
                                            crate::activity::loading(ui, 14.);
                                        }
                                    });
                            } else {
                                ui.spacer();
                            }
                            let can_send = can_send && change.is_none() && !load && next.is_none();
                            if can_send && enter {
                                send = Some(if alternate && steer {
                                    if default == "queue" { "steer" } else { "queue" }
                                } else {
                                    default
                                });
                            }
                            if !self.product.connected {
                                ui.text(assets::t("native.reconnecting")).text_sm().muted();
                            }
                            if pending {
                                crate::activity::loading(ui, 14.);
                            }
                            if active || busy {
                                stop = crate::chat::send_button(
                                    ui,
                                    assets::t("workflow.stopStep"),
                                    self.product.connected && !pending,
                                    true,
                                );
                            }
                            if !busy || !draft.trim().is_empty() {
                                let label = assets::t(if !busy {
                                    "composer.send"
                                } else if default == "steer" {
                                    "composer.steer"
                                } else {
                                    "composer.queue"
                                });
                                if crate::chat::send_button(ui, label, can_send, false) {
                                    send = Some(default);
                                }
                                if busy
                                    && let Some(mode) = Self::running_options(
                                        ui,
                                        default,
                                        can_send,
                                        steer,
                                        Some(self.child.queued == 0),
                                    )
                                {
                                    send = Some(mode);
                                }
                            }
                        });
                    });
                if changed {
                    if !empty.is_empty() {
                        self.drafts.insert(thread.clone(), empty);
                    } else if self.drafts.get(&thread).is_some_and(String::is_empty) {
                        self.drafts.remove(&thread);
                    }
                    self.mark_draft(&thread);
                }
            });
        if stop && (!active || ended) {
            // An independent follow-up belongs to the step thread only. Its
            // workflow has already consumed the result of the original turn. A stopped run's
            // session that did not stop is stopped here too.
            self.action("threads.interrupt", json!({"threadId":thread}));
        } else if resend {
            view.error.clear();
            self.rpc(
                "workflows.resume",
                json!({"runId":run.id,"stepId":step.step_id,"notDelivered":true,
                    "runVersion":run.updated_at}),
                Pending::Workflow(Request::Run),
            );
        } else if stop || resume {
            view.error.clear();
            let raise = !stop
                && run.team.is_some()
                && run.attention.iter().any(|a| {
                    a.step_id == step.step_id
                        && a.remedy == arco_proto::rpc::WorkflowRemedy::RaiseLimit
                });
            let mut params = json!({"runId":run.id,"stepId":step.step_id,"runVersion":run.team.as_ref().map(|_|run.updated_at)});
            if raise {
                let used = if super::team_run::is_reviewer(&run, &step.step_id) {
                    super::team_run::review_used(&run)
                } else {
                    step.send_back_used
                };
                params["limit"] = json!(used + 1);
            }
            self.rpc(
                if stop {
                    "workflows.stopStep"
                } else if raise {
                    "workflows.setLimit"
                } else {
                    "workflows.resume"
                },
                params,
                Pending::Workflow(Request::Run),
            );
        } else if ready && (load || change.is_some()) {
            let (method, params) = match change {
                Some((id, value)) => (
                    "threads.setOption",
                    json!({"threadId":thread,"optionId":id,"value":value}),
                ),
                None => {
                    let Some((agent, cwd)) = dormant else {
                        return;
                    };
                    (
                        "agents.options",
                        json!({"threadId":thread,"agentId":agent,"cwd":cwd,"prepare":true}),
                    )
                }
            };
            view.error.clear();
            self.child.access_pending = true;
            self.rpc(
                method,
                params,
                Pending::Child {
                    epoch: self.child.epoch,
                    read: crate::child::Read::Access {
                        revision: self.child.options_revision,
                        catalogue: load,
                    },
                },
            );
        } else if let Some(mode) = send
            && let Some(text) = self.drafts.get(&thread).cloned()
        {
            view.error.clear();
            if mode == "interrupt" {
                if self.child.queued > 0 {
                    return;
                }
                self.product.pending_sends.insert(thread.clone());
                self.rpc(
                    "threads.interrupt",
                    json!({"threadId":thread}),
                    Pending::Workflow(Request::Interrupted { thread, text }),
                );
            } else {
                self.send_workflow_text(thread, text, mode);
            }
        }
    }
}

fn step_strip(
    ui: &mut Ui<'_>,
    run: &WorkflowRun,
    selected: usize,
    stages: &[Vec<usize>],
) -> Option<usize> {
    let theme = ui.theme();
    let mut next = None;
    let steps = &run.template.steps;
    let current_stage = stages.iter().find(|stage| stage.contains(&selected));
    let compact = ui.available_width() < stages.len() as f32 * 156. * theme.text_scale + 36.
        || stages.iter().any(|g| g.len() > 4)
        || ui.window_size().1 < 590.;
    ui.column().w_fill().px(16).pt(6).pb(4).children(|ui| {
        ui.row()
            .w_fill()
            .p(4)
            .rounded(13)
            .bg(theme.surface)
            .border(1, theme.border)
            .gap(4)
            .items_center()
            .children(|ui| {
                if compact {
                    if assets::button(ui, "chevron-left", assets::t("git.back")) && selected > 0 {
                        next = Some(selected - 1);
                    }
                    let trigger = ui.column().w_fill().children(|ui| {
                        ui.action_row(&steps[selected].title, None, |ui, _| {
                            ui.row()
                                .w_fill()
                                .items_center()
                                .gap(7)
                                .h(30)
                                .children(|ui| {
                                    if let Some(group) = current_stage.filter(|g| g.len() > 1) {
                                        ui.text(format_args!(
                                            "{} ×{}",
                                            assets::t("workflow.parallel"),
                                            group.len()
                                        ))
                                        .text_size(12.)
                                        .text_color(theme.accent);
                                    }
                                    ui.text(format_args!("{} / {}", selected + 1, steps.len()))
                                        .text_size(12.)
                                        .muted();
                                    ui.text(&steps[selected].title)
                                        .text_sm()
                                        .w_fill()
                                        .truncate();
                                    ui.image(&assets::icon(ui, "chevron-down", false))
                                        .size(13, 13);
                                });
                        })
                    });
                    ui.dropdown_menu(&trigger).children(|ui| {
                        for (i, def) in steps.iter().enumerate() {
                            let status =
                                super::step_state(run, i, def).map_or(S::Pending, |s| s.status);
                            if ui.key(&def.id, |ui| {
                                ui.menu_item(format!(
                                    "{} · {}",
                                    def.title,
                                    assets::t(canvas::status_key(status))
                                ))
                                .checked(i == selected)
                                .clicked()
                            }) {
                                next = Some(i);
                            }
                        }
                    });
                    if assets::button(ui, "chevron-right", assets::t("workflow.next"))
                        && selected + 1 < steps.len()
                    {
                        next = Some(selected + 1);
                    }
                } else {
                    for (rank, group) in stages.iter().enumerate() {
                        if rank > 0 {
                            ui.image(&assets::icon_color_at(
                                ui,
                                "arrow-right",
                                false,
                                theme.muted_foreground,
                                16.,
                            ))
                            .size(16, 16);
                        }
                        let parallel = group.len() > 1;
                        let joined = group.len() == 1
                            && steps
                                .iter()
                                .filter(|s| s.next.contains(&steps[group[0]].id))
                                .take(2)
                                .count()
                                == 2;
                        let active = group.contains(&selected);
                        let edge = if parallel {
                            theme.accent.alpha(if active { 0.18 } else { 0.1 })
                        } else {
                            theme.border
                        };
                        ui.column()
                            .w_fill()
                            .gap(3)
                            .p(5)
                            .rounded(11)
                            .border(1, edge)
                            .bg(if parallel {
                                theme.accent.alpha(0.045)
                            } else {
                                theme.surface
                            })
                            .children(|ui| {
                                if parallel || joined {
                                    let ink = if parallel {
                                        theme.accent
                                    } else {
                                        theme.muted_foreground
                                    };
                                    ui.row()
                                        .w_fill()
                                        .items_center()
                                        .px(6)
                                        .gap(5)
                                        .h(21)
                                        .children(|ui| {
                                            ui.image(&assets::icon_color_at(
                                                ui,
                                                if parallel { "git-fork" } else { "layers" },
                                                false,
                                                ink,
                                                14.,
                                            ))
                                            .size(14, 14);
                                            if parallel {
                                                ui.text(format_args!(
                                                    "{} × {}",
                                                    assets::t("workflow.parallel"),
                                                    group.len()
                                                ))
                                                .text_size(11.5)
                                                .font_medium()
                                                .text_color(ink);
                                            } else {
                                                ui.text(assets::t("workflow.join"))
                                                    .text_size(11.5)
                                                    .text_color(ink);
                                            }
                                        });
                                }
                                for &i in group {
                                    let def = &steps[i];
                                    let status = super::step_state(run, i, def)
                                        .map_or(S::Pending, |s| s.status);
                                    let face = canvas::status_color(&theme, status);
                                    let picked = i == selected;
                                    let action = ui.key(&def.id, |ui| {
                                        ui.action_row(&def.title, None, |ui, response| {
                                            let bg = if picked {
                                                theme.accent.alpha(0.12)
                                            } else if response.hovered() || response.focused() {
                                                theme.muted
                                            } else {
                                                theme.surface.alpha(0.)
                                            };
                                            ui.row()
                                                .w_fill()
                                                .items_center()
                                                .px(7)
                                                .h(30)
                                                .rounded(8)
                                                .gap(7)
                                                .bg(bg)
                                                .children(|ui| {
                                                    canvas::sized_mark(
                                                        ui,
                                                        def.agent_id.as_deref(),
                                                        18.,
                                                    );
                                                    ui.text(&def.title)
                                                        .text_size(13.)
                                                        .font_medium()
                                                        .text_color(if picked {
                                                            theme.accent
                                                        } else {
                                                            theme.foreground
                                                        })
                                                        .w_fill()
                                                        .truncate();
                                                    if status == S::Done {
                                                        ui.image(&assets::icon_color_at(
                                                            ui, "check", false, face, 14.,
                                                        ))
                                                        .size(14, 14);
                                                    } else {
                                                        ui.column()
                                                            .size(7, 7)
                                                            .rounded_full()
                                                            .bg(face)
                                                            .children(|_| {});
                                                    }
                                                });
                                        })
                                    });
                                    ui.tooltip(&action, assets::t(canvas::status_key(status)));
                                    if action.clicked() {
                                        next = Some(i);
                                    }
                                }
                            });
                    }
                }
            });
    });
    next
}

impl StepView {
    fn header(&mut self, ui: &mut Ui<'_>, def: &WorkflowStep, step: &WorkflowStepState) -> bool {
        let mut close = false;
        let theme = ui.theme();
        let narrow = ui.available_width() < 560.;
        ui.row()
            .w_fill()
            .px(16)
            .py(10)
            .gap(8)
            .items_center()
            .children(|ui| {
                canvas::sized_mark(ui, def.agent_id.as_deref(), 24.);
                ui.column().w_fill().gap(1).children(|ui| {
                    ui.text(&def.title)
                        .font_semibold()
                        .text_size(14.)
                        .w_fill()
                        .truncate();
                    if def.kind == WorkflowStepKind::Human {
                        // A human step never runs itself: its round is the decision it is on, one
                        // more than the send-backs it made.
                        ui.text(
                            assets::t("workflow.round")
                                .replace("{n}", &(step.send_back_used + 1).to_string()),
                        )
                        .text_size(11.5)
                        .muted();
                        return;
                    }
                    let (model, effort) = canvas::option_labels(def);
                    let detail = canvas::display_model(
                        model
                            .or(def.agent_id.as_deref())
                            .unwrap_or_else(|| assets::t("workflow.humanStep")),
                    );
                    ui.text(format_args!("{}  {}", detail, effort.unwrap_or_default()))
                        .text_size(11.5)
                        .muted()
                        .w_fill()
                        .truncate();
                });
                let color = canvas::status_color(&theme, step.status);
                ui.row()
                    .px(7)
                    .py(3)
                    .rounded(8)
                    .bg(color.alpha(0.095))
                    .children(|ui| {
                        ui.text(assets::t(canvas::status_key(step.status)))
                            .text_size(11.5)
                            .text_color(color.mix(theme.foreground, 0.22));
                    });
                if step.thread_id.is_some() {
                    let label = assets::t(if self.full {
                        "item.showLess"
                    } else {
                        "workflow.openFull"
                    });
                    if assets::button(
                        ui,
                        if self.full {
                            "panel-right-open"
                        } else {
                            "external-link"
                        },
                        label,
                    ) {
                        self.full = !self.full;
                    }
                }
                if self.peek {
                    close = assets::button(ui, "x", assets::t("common.close"));
                    return;
                }
                let label = assets::t("workflow.backToCanvas");
                let icon =
                    assets::icon_color_at(ui, "git-fork", false, theme.muted_foreground, 15.);
                let b = ui.button(label).small().ghost().icon(&icon).icon_size(15.);
                close = if narrow {
                    b.icon_only().tooltip(label).clicked()
                } else {
                    b.clicked()
                };
            });
        close
    }
}

#[derive(Default)]
struct ResultPreview {
    revision: Option<i64>,
    text: String,
    markdown: crate::document::DeferredMarkdown,
}

/// A review's final verdict: the last thing in its answer, on fence lines of its own, holding an
/// object with `pass`. Returns the text before it and whether it passed without comments.
fn final_pass(result: &str) -> Option<&str> {
    let mut lines = Vec::new();
    let mut at = 0;
    for line in result.split_inclusive('\n') {
        lines.push((at, line));
        at += line.len();
    }
    let fence = |line: &str, mark: &str| {
        let line = line.trim_end();
        let text = line.trim_start_matches(' ');
        line.len() - text.len() <= 3 && text == mark
    };
    let open = lines
        .iter()
        .rposition(|(_, l)| fence(l, "```arco-review"))?;
    let close = (open + 1..lines.len()).find(|&j| fence(lines[j].1, "```"))?;
    if !result[lines[close].0 + lines[close].1.len()..]
        .trim()
        .is_empty()
    {
        return None;
    }
    let body = result[lines[open].0 + lines[open].1.len()..lines[close].0].trim();
    let value = serde_json::from_str::<serde_json::Value>(body).ok()?;
    let clean = value.is_object()
        && value["pass"] == true
        && value
            .get("comments")
            .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty));
    clean.then(|| result[..lines[open].0].trim_end())
}

/// What a person reads of a step's result. Only a review's final passing verdict is for Arco; it
/// is replaced by its conclusion. Anything else, a failing verdict with its comments included,
/// stays as it is.
pub(super) fn readable(result: &str, review: bool) -> String {
    match final_pass(result).filter(|_| review) {
        Some("") => assets::t("team.verdictPass").to_owned(),
        Some(text) => format!("{text}\n\n**{}**", assets::t("team.verdictPass")),
        None => result.to_owned(),
    }
}

impl Conversation {
    fn review_preview(
        &mut self,
        ui: &mut Ui<'_>,
        run: &WorkflowRun,
        source: &WorkflowStep,
        result: &str,
        tag: Option<&str>,
        preview: &mut ResultPreview,
    ) -> bool {
        if preview.revision != Some(run.updated_at) {
            let body = readable(result, !source.send_back.is_empty());
            if body != preview.text {
                preview.text = body;
                preview.markdown = Default::default();
            }
            preview.revision = Some(run.updated_at);
        }
        let theme = ui.theme();
        let mut open = false;
        let key = ("review-summary", &run.id, &source.id);
        ui.key(key, |ui| {
            ui.column()
                .w_fill()
                .gap(10)
                .p(15)
                .rounded(14)
                .bg(theme.surface)
                .border(1, theme.border)
                .children(|ui| {
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        canvas::sized_mark(ui, source.agent_id.as_deref(), 22.);
                        ui.text(&source.title).font_semibold().w_fill().truncate();
                        if let Some(tag) = tag {
                            ui.row()
                                .px(8)
                                .py(2)
                                .rounded_full()
                                .bg(theme.foreground.alpha(0.07))
                                .children(|ui| {
                                    ui.text(tag).text_size(11.).muted().truncate();
                                });
                        }
                        open = assets::button(ui, "arrow-right", &source.title);
                    });
                    if preview.text.is_empty() {
                        return;
                    }
                    let Some(blocks) = preview.markdown.blocks(ui, &preview.text) else {
                        crate::activity::loading(ui, 14.);
                        return;
                    };
                    ui.column().w_fill().gap(0).children(|ui| {
                        for (i, block) in blocks.iter().enumerate() {
                            let gap =
                                if i == 0 || block.markup().is_some_and(|m| m.before.is_some()) {
                                    0.
                                } else {
                                    crate::document::block_gap(&blocks[i - 1], block)
                                };
                            ui.selection_block(key, [0, i as u64, 0], |ui| {
                                ui.column().w_fill().pt(gap).children(|ui| {
                                    if let crate::document::Block::InlineImage { alt, .. } =
                                        block.content()
                                    {
                                        ui.text(alt).text_sm().muted().selectable().w_fill();
                                    } else if let Some(crate::PaintAction::Link(url)) =
                                        crate::paint_block(
                                            ui,
                                            block,
                                            &mut self.math,
                                            &mut self.inline_images,
                                            "",
                                        )
                                        && url.starts_with("https://")
                                    {
                                        self.open_link(&url);
                                    }
                                });
                            });
                        }
                    });
                    if let Some(range) = ui.take_selection_copy(key) {
                        ui.copy_text(crate::Timeline::selected_blocks(blocks, range));
                    }
                });
        });
        open
    }
}
