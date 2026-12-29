//! The workflow overlay owns presentation only. Both sizes share one child
//! subscription, timeline and draft keyed by the actual step thread.
use super::{
    Conversation, Page, Pending, Request, Ui, WorkflowRun, WorkflowStepStatus as S, assets, canvas,
};
use arco_proto::rpc::{WorkflowStep, WorkflowStepKind, WorkflowStepState};
use serde_json::json;

const KEY: &str = "workflow-session";

#[derive(Default)]
pub(crate) struct Popup {
    opened: bool,
    full: bool,
    focused: bool,
    error: String,
}

impl Conversation {
    pub(super) fn open_step_session(&mut self, id: String) {
        let state = &mut self.product.workflows;
        let Some(Page::Run(run)) = &state.page else {
            return;
        };
        let Some(step) = state
            .runs
            .get(run)
            .and_then(|r| r.template.steps.iter().find(|d| d.id == id))
        else {
            return;
        };
        state.selected = Some(id);
        state.reveal_step = step.kind == WorkflowStepKind::Human;
        if step.kind == WorkflowStepKind::Agent {
            state.popup = Some(Box::default());
        }
    }

    pub(crate) fn workflow_message_error(&mut self, message: &str) {
        if let Some(popup) = self.product.workflows.popup.as_mut() {
            popup.error = message.to_owned();
        }
    }

    fn close_step_session(&mut self, ui: &mut Ui<'_>) {
        ui.close_dialog(KEY);
        self.product.workflows.popup = None;
        self.close_child();
        if self.behind {
            self.reopen();
        }
    }

    fn attach_step_thread(&mut self, thread: &str) {
        if thread == self.selected {
            // The child owns incoming events. The main view is read again once it shows.
            self.child.id = thread.to_owned();
            self.reload_child();
        } else {
            self.open_child(thread.to_owned(), None);
        }
    }

    pub(crate) fn workflow_session_dialog(&mut self, ui: &mut Ui<'_>) {
        let state = &self.product.workflows;
        let run = match &state.page {
            Some(Page::Run(id)) if self.workflows_open() => state.runs.get(id).cloned(),
            _ => None,
        };
        let Some(run) = run else {
            return self.close_step_session(ui);
        };
        let selected = state.selected.as_deref();
        let Some(def) = run
            .template
            .steps
            .iter()
            .find(|s| Some(s.id.as_str()) == selected)
        else {
            return self.close_step_session(ui);
        };
        let Some(step) = run.steps.iter().find(|s| s.step_id == def.id) else {
            return self.close_step_session(ui);
        };
        let Some(mut popup) = self.product.workflows.popup.take() else {
            return;
        };
        if !popup.opened {
            #[cfg(windows)]
            self.cancel_voice();
            ui.open_dialog(KEY);
            popup.opened = true;
        }
        if let Some(thread) = &step.thread_id
            && !self.child.visible()
        {
            self.attach_step_thread(thread);
        }
        let (width, height) = ui.window_size();
        let full = popup.full;
        let mut close = false;
        let mut body = |ui: &mut Ui<'_>, h: f32| {
            let inset = if popup.full {
                ((width - 830.) / 2.).max(0.)
            } else {
                0.
            };
            ui.column().w_fill().h(h).gap(0).px(inset).children(|ui| {
                let nested = step
                    .thread_id
                    .as_ref()
                    .filter(|id| self.child.visible() && **id != self.child.id);
                if let Some(parent) = nested {
                    let id = &self.child.id;
                    let label = self
                        .product
                        .catalogue
                        .ids
                        .get(id)
                        .and_then(|&at| self.catalog.get(at))
                        .map_or(id.as_str(), |s| s.title.as_str());
                    let mut back = false;
                    ui.row()
                        .w_fill()
                        .p(12)
                        .gap(8)
                        .items_center()
                        .children(|ui| {
                            back = assets::button(ui, "arrow-left", &def.title);
                            ui.text(label).font_semibold().truncate().w_fill();
                            close = assets::button(ui, "x", assets::t("common.close"));
                        });
                    if back {
                        self.close_child();
                        self.attach_step_thread(parent);
                    }
                } else {
                    close = popup.header(ui, &run, def, step);
                }
                ui.separator();
                if self.child.visible() {
                    ui.column().fill().pt(4).children(|ui| self.child_ui(ui));
                    if self.child.id == step.thread_id.as_deref().unwrap_or_default() {
                        self.session_composer(ui, &mut popup, &run, step);
                    }
                } else {
                    ui.column().fill().center().p(22).gap(12).children(|ui| {
                        ui.text(&def.prompt).w_fill().line_clamp(5);
                        ui.text(assets::t("workflow.notStarted")).muted().w_fill();
                    });
                }
            });
        };
        if full {
            ui.sheet(KEY)
                .title(&def.title)
                .edge_to_edge()
                .size(width)
                .children(|ui| body(ui, height));
        } else {
            let mut theme = ui.theme();
            theme.scrim =
                cpui::Color::hex(0x11182d).alpha(if theme.is_dark() { 0.5 } else { 0.23 });
            theme.shadow = cpui::Color::hex(0x0c1329).alpha(0.08);
            theme.radius_lg = 22.;
            ui.with_theme(theme, |ui| {
                ui.dialog(KEY)
                    .title(&def.title)
                    .compact()
                    .w(584)
                    .children(|ui| body(ui, (height - 64.).clamp(160., 526.)))
            });
        }
        if close || !ui.is_dialog_open(KEY) {
            self.close_step_session(ui);
        } else {
            self.product.workflows.popup = Some(popup);
        }
    }

    fn session_composer(
        &mut self,
        ui: &mut Ui<'_>,
        popup: &mut Popup,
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
                if !popup.error.is_empty() {
                    ui.text(&popup.error)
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
                let enter = popup.focused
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
                    .ring(
                        3,
                        theme.accent.alpha(if popup.focused { 0.065 } else { 0. }),
                    )
                    .border(
                        1,
                        if popup.focused {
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
                            .multiline(if popup.full { 3 } else { 2 })
                            .max_rows(6)
                            .aria_label(label)
                            .placeholder(label)
                            .disabled(pending)
                            .unframed()
                            .autofocus()
                            .response();
                        popup.focused = field.focused();
                        changed = field.changed();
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
                        if can_send && enter && !(busy && alternate && self.child.queued > 0) {
                            send = Some(busy && alternate);
                        }
                        ui.row()
                            .w_fill()
                            .items_center()
                            .gap(5)
                            .flex_wrap()
                            .children(|ui| {
                                if active {
                                    let mut danger = theme;
                                    danger.foreground = theme.danger;
                                    let square = assets::icon_color_at(
                                        ui,
                                        "square",
                                        false,
                                        theme.danger,
                                        12.,
                                    );
                                    stop = ui.with_theme(danger, |ui| {
                                        ui.button(assets::t("workflow.stopStep"))
                                            .icon(&square)
                                            .icon_size(12.)
                                            .ghost()
                                            .small()
                                            .disabled(!self.product.connected || pending)
                                            .clicked()
                                    });
                                } else if !busy && self.product.connected {
                                    ui.text(assets::t("workflow.sendHint"))
                                        .text_size(11.)
                                        .muted()
                                        .truncate()
                                        .w_fill();
                                }
                                if pending {
                                    crate::activity::loading(ui, 14.);
                                }
                                if !self.product.connected {
                                    ui.text(assets::t("native.reconnecting"))
                                        .muted()
                                        .text_size(11.);
                                }
                                ui.spacer();
                                if busy
                                    && ui
                                        .button(assets::t("workflow.interruptSend"))
                                        .small()
                                        .disabled(!can_send || self.child.queued > 0)
                                        .clicked()
                                {
                                    send = Some(true);
                                }
                                let button = if steer {
                                    "composer.steer"
                                } else if busy {
                                    "composer.queue"
                                } else {
                                    "composer.send"
                                };
                                let arrow = assets::icon_color_at(
                                    ui,
                                    "arrow-up",
                                    false,
                                    theme.accent_foreground,
                                    16.,
                                );
                                let mut primary = theme;
                                primary.radius = 18.;
                                primary.control_height_sm = 31.;
                                if ui.with_theme(primary, |ui| {
                                    let action = ui
                                        .button(assets::t(button))
                                        .primary()
                                        .small()
                                        .disabled(!can_send);
                                    if busy {
                                        action.icon_end(&arrow).icon_end_size(15.).clicked()
                                    } else {
                                        action
                                            .icon(&arrow)
                                            .icon_size(16.)
                                            .icon_only()
                                            .tooltip(assets::t(button))
                                            .clicked()
                                    }
                                }) {
                                    send = Some(false);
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
                if busy || active {
                    ui.text(assets::t(if steer {
                        "workflow.steerHint"
                    } else {
                        "workflow.sendHint"
                    }))
                    .text_size(11.)
                    .muted()
                    .truncate()
                    .w_fill();
                }
            });
        if stop || resume {
            popup.error.clear();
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
            popup.error.clear();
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
        } else if let Some(interrupt) = send
            && let Some(text) = self.drafts.get(&thread).cloned()
        {
            popup.error.clear();
            if interrupt {
                self.product.pending_sends.insert(thread.clone());
                self.rpc(
                    "threads.interrupt",
                    json!({"threadId":thread}),
                    Pending::Workflow(Request::Interrupted { thread, text }),
                );
            } else {
                self.send_workflow_text(thread, text, if steer { "steer" } else { "queue" });
            }
        }
    }
}

impl Popup {
    fn header(
        &mut self,
        ui: &mut Ui<'_>,
        run: &WorkflowRun,
        def: &WorkflowStep,
        step: &WorkflowStepState,
    ) -> bool {
        let mut close = false;
        let (model, effort) = canvas::option_labels(def);
        let mut detail =
            canvas::display_model(model.or(def.agent_id.as_deref()).unwrap_or_default());
        if let Some(e) = effort {
            detail.push_str(" · ");
            detail.push_str(&canvas::first_upper(e));
        }
        if step.rounds > 0 {
            detail.push_str(" · ");
            detail.push_str(&assets::t("workflow.round").replace("{n}", &step.rounds.to_string()));
        }
        ui.column().w_fill().px(18).py(15).gap(12).children(|ui| {
            if self.full {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    let icon =
                        assets::icon_color_at(ui, "arrow-left", false, ui.theme().accent, 14.);
                    close = ui
                        .button(assets::t("workflow.backToCanvas"))
                        .small()
                        .ghost()
                        .icon(&icon)
                        .clicked();
                    ui.text(&run.template.name)
                        .text_size(12.)
                        .muted()
                        .truncate()
                        .w_fill();
                });
            }
            ui.row().w_fill().gap(10).items_center().children(|ui| {
                canvas::sized_mark(ui, def.agent_id.as_deref(), 36.);
                let narrow = ui.window_size().0 < 520.;
                ui.column().gap(3).w_fill().children(|ui| {
                    ui.row().gap(8).w_fill().items_center().children(|ui| {
                        let max_title = if narrow {
                            108.
                        } else if self.full {
                            340.
                        } else {
                            195.
                        };
                        ui.row().max_w(max_title).children(|ui| {
                            let title = ui
                                .text(&def.title)
                                .font_semibold()
                                .text_size(if self.full { 17. } else { 15. })
                                .truncate()
                                .response();
                            ui.tooltip(&title, &def.title);
                        });
                        let theme = ui.theme();
                        let color = canvas::status_color(&theme, step.status);
                        ui.row()
                            .h(20)
                            .rounded_full()
                            .px(7)
                            .gap(4)
                            .bg(color.alpha(0.09))
                            .items_center()
                            .children(|ui| {
                                ui.row().w(5).h(5).rounded_full().bg(color).children(|_| {});
                                ui.text(assets::t(canvas::status_key(step.status)))
                                    .text_size(11.)
                                    .text_color(color.mix(theme.foreground, 0.22));
                            });
                    });
                    ui.text(&detail).text_size(12.).muted().w_fill().truncate();
                });
                if step.thread_id.is_some() {
                    let label = if self.full {
                        "workflow.restorePopup"
                    } else {
                        "workflow.openFull"
                    };
                    let mut theme = ui.theme();
                    theme.secondary_foreground = theme.accent;
                    theme.secondary = theme.surface.mix(theme.accent, 0.08);
                    theme.radius = 11.;
                    let icon = assets::icon_color_at(
                        ui,
                        if self.full {
                            "arrow-left"
                        } else {
                            "external-link"
                        },
                        false,
                        theme.accent,
                        14.,
                    );
                    if ui.with_theme(theme, |ui| {
                        let action = ui
                            .button(assets::t(label))
                            .small()
                            .icon(&icon)
                            .icon_size(14.);
                        if narrow {
                            action.icon_only().tooltip(assets::t(label)).clicked()
                        } else {
                            action.clicked()
                        }
                    }) {
                        self.full = !self.full;
                        ui.request_repaint();
                    }
                }
                close |= assets::button(ui, "x", assets::t("common.close"));
            });
        });
        close
    }
}
