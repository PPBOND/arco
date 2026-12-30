//! Inline workflow session. Switching steps replaces one child subscription
//! and keeps drafts and pending sends bound to the original thread.
use super::{
    Conversation, Page, Pending, Request, Ui, WorkflowRun, WorkflowStepStatus as S, assets, canvas,
};
use arco_proto::rpc::{WorkflowStep, WorkflowStepKind, WorkflowStepState};
use serde_json::json;

#[derive(Default)]
pub(crate) struct StepView {
    full: bool,
    overlay: bool,
    pub(super) follow: bool,
    input: Option<cpui::Response>,
    error: String,
    thread: Option<String>,
}

pub(super) fn landing_step(run: &WorkflowRun) -> Option<&str> {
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
            super::run_header(ui, &run, &mut acts, connected);
            ui.column().fill().px(inset).gap(0).children(|ui| {
                if !view.full {
                    next = step_strip(ui, &run, index);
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
                        });
                } else {
                    close = view.header(ui, def, step);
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
                            self.session_composer(ui, &mut view, &run, step);
                        }
                    } else {
                        ui.scroll().fill().children(|ui| {
                            ui.column().w_fill().p(18).gap(14).children(|ui| {
                                if let Some(task) = run.task.as_deref().filter(|t| !t.is_empty()) {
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
                                    for (n, source) in run
                                        .template
                                        .steps
                                        .iter()
                                        .enumerate()
                                        .filter(|(_, s)| s.next.contains(&def.id))
                                    {
                                        if let Some(result) = super::step_state(&run, n, source)
                                            .and_then(|s| s.result.as_deref())
                                            .filter(|r| !r.is_empty())
                                        {
                                            ui.row().w_fill().gap(8).items_center().children(
                                                |ui| {
                                                    canvas::sized_mark(
                                                        ui,
                                                        source.agent_id.as_deref(),
                                                        19.,
                                                    );
                                                    ui.text(&source.title)
                                                        .font_semibold()
                                                        .truncate()
                                                        .w_fill();
                                                    if assets::button(
                                                        ui,
                                                        "arrow-right",
                                                        &source.title,
                                                    ) {
                                                        next = Some(n);
                                                    }
                                                },
                                            );
                                            ui.text(result).w_fill().selectable();
                                        }
                                    }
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
                                            ui.text(&view.error).text_color(theme.danger).w_fill();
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
            self.close_step_session();
        } else if let Some(i) = next {
            self.open_step_session(run.template.steps[i].id.clone());
            if let Some(view) = self.product.workflows.step_view.as_mut() {
                view.follow = false;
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
                        if let Some(label) = match a.remedy {
                            R::RaiseLimit
                                if step.send_back_used < arco_proto::rpc::MAX_SEND_BACK_LIMIT =>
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
                    && !ui.has_overlay()
                    && ui.input().preedit.is_empty()
                    && !ui.input().shift
                    && ui.take_key(cpui::Key::Enter);
                let alternate = ui.input().command;
                let mut empty = String::new();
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
                        let field = ui
                            .textarea(draft)
                            .w_fill()
                            .multiline(if view.full { 3 } else { 2 })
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
                                    for option in options.iter().filter(|o| super::access_option(o))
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
                        }
                        let can_send =
                            ready && change.is_none() && !load && !draft.trim().is_empty();
                        if can_send && enter {
                            send = Some(if alternate && steer {
                                if default == "queue" { "steer" } else { "queue" }
                            } else {
                                default
                            });
                        }
                        ui.row().w_fill().items_center().gap(5).children(|ui| {
                            if !self.product.connected {
                                ui.text(assets::t("native.reconnecting")).text_sm().muted();
                            } else {
                                ui.text(assets::t("workflow.sendHint"))
                                    .text_size(11.)
                                    .muted()
                                    .w_fill()
                                    .truncate();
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
        if stop && !active {
            // An independent follow-up belongs to the step thread only. Its
            // workflow has already consumed the result of the original turn.
            self.action("threads.interrupt", json!({"threadId":thread}));
        } else if stop || resume {
            view.error.clear();
            self.rpc(
                if stop {
                    "workflows.stopStep"
                } else {
                    "workflows.resume"
                },
                json!({"runId":run.id,"stepId":step.step_id}),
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

fn step_strip(ui: &mut Ui<'_>, run: &WorkflowRun, selected: usize) -> Option<usize> {
    let theme = ui.theme();
    let mut next = None;
    let steps = &run.template.steps;
    let compact = ui.available_width() < steps.len() as f32 * 126. * theme.text_scale + 36.;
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
                    for (i, def) in steps.iter().enumerate() {
                        let status =
                            super::step_state(run, i, def).map_or(S::Pending, |s| s.status);
                        let ink = canvas::status_color(&theme, status);
                        let glyph = match status {
                            S::Done => "circle-check",
                            S::AwaitingDecision | S::AwaitingInput | S::NeedsAttention => {
                                "circle-alert"
                            }
                            S::Running | S::Queued => "history",
                            _ => "circle-help",
                        };
                        ui.column().w_fill().children(|ui| {
                            ui.key(&def.id, |ui| {
                                let response = ui.action_row(&def.title, None, |ui, r| {
                                    let fill = if selected == i {
                                        theme.accent.alpha(0.10)
                                    } else if r.hovered() || r.focused() {
                                        theme.muted
                                    } else {
                                        theme.surface
                                    };
                                    ui.row()
                                        .w_fill()
                                        .px(10)
                                        .h(32)
                                        .gap(7)
                                        .rounded(9)
                                        .bg(fill)
                                        .items_center()
                                        .children(|ui| {
                                            ui.image(&assets::icon_color_at(
                                                ui, glyph, false, ink, 15.,
                                            ))
                                            .size(15, 15);
                                            ui.text(&def.title)
                                                .text_size(13.)
                                                .text_color(if selected == i {
                                                    theme.accent
                                                } else {
                                                    theme.foreground
                                                })
                                                .w_fill()
                                                .truncate();
                                        });
                                });
                                ui.tooltip(&response, assets::t(canvas::status_key(status)));
                                if response.clicked() {
                                    next = Some(i);
                                }
                            });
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
                        ui.text(
                            assets::t("workflow.round")
                                .replace("{n}", &step.rounds.max(1).to_string()),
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
