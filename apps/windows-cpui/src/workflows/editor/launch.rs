//! A workflow draft belongs to the new-conversation view. The normal
//! composer keeps its own text, attachment ownership and pending sends.
use super::*;
use crate::workflows::Load;

// Keep only unsent inputs, never copies of entire graphs or editor handles.
pub(crate) struct LaunchDraft {
    view: u64,
    id: String,
    task: String,
    cwd: String,
    isolate: bool,
    revision: i64,
}

impl Conversation {
    pub(crate) fn load_workflow_choices(&mut self) {
        if self.product.connected && self.product.workflows.templates_load == Load::Idle {
            self.fetch_templates();
        }
    }

    fn workflow_start_pending(&self) -> bool {
        self.product.pending.values().any(|p| {
            matches!(p,
            Pending::Workflow(Request::StartedFromChat(view)) if *view == self.view)
        })
    }

    pub(crate) fn choose_workflow(&mut self, id: &str) -> bool {
        if !self.workflow_entry_available() || self.workflow_start_pending() {
            return false;
        }
        let state = &mut self.product.workflows;
        let Some(template) = state.templates.iter().find(|t| t.id == id) else {
            return false;
        };
        let mut editor = Box::new(Editor::new(Some(template.clone())));
        if let Some(at) = state
            .quick_drafts
            .iter()
            .position(|d| d.view == self.view && d.id == id)
            && let Some(draft) = state.quick_drafts.remove(at)
        {
            editor.task = draft.task;
            editor.cwd = draft.cwd;
            editor.isolate = draft.isolate && draft.revision == template.updated_at;
        }
        editor.focus_run = true;
        editor.start_open = true;
        state.quick = Some((self.view, editor));
        true
    }

    pub(crate) fn new_workflow_button(&mut self, ui: &mut Ui<'_>, compact: bool) {
        let label = assets::t("workflow.templates");
        let icon = assets::icon_color_at(ui, "git-fork", false, ui.theme().muted_foreground, 16.);
        let button = ui
            .button(label)
            .icon(&icon)
            .icon_size(16.)
            .small()
            .ghost()
            .disabled(!self.product.connected || self.workflow_start_pending());
        let trigger = if compact {
            button.icon_only().tooltip(label).response()
        } else {
            button.response()
        };
        if trigger.clicked() {
            self.load_workflow_choices();
        }
        let mut choice = None;
        let mut create = false;
        let mut retry = false;
        ui.dropdown_menu(&trigger)
            .side(cpui::Side::Top)
            .children(|ui| {
                let state = &self.product.workflows;
                match state.templates_load {
                    Load::Loading | Load::Idle => {
                        ui.menu_label(assets::t("common.loading"));
                    }
                    Load::Failed => retry = ui.menu_item(assets::t("common.retry")).clicked(),
                    Load::Ready => {
                        for template in &state.templates {
                            if ui.key(&template.id, |ui| {
                                ui.menu_item(&template.name).icon(&icon).clicked()
                            }) {
                                choice = Some(template.id.clone());
                            }
                        }
                        if !state.templates.is_empty() {
                            ui.menu_separator();
                        }
                    }
                }
                let plus = assets::icon(ui, "plus", false);
                create = ui
                    .menu_item(assets::t("workflow.newTemplate"))
                    .icon(&plus)
                    .clicked();
            });
        if retry {
            self.fetch_templates();
        }
        if create {
            self.open_workflows(Page::Template(None));
        } else if let Some(id) = choice {
            self.choose_workflow(&id);
            ui.request_repaint();
        }
    }

    pub(crate) fn workflow_launch(&mut self, ui: &mut Ui<'_>, inset: f32) -> bool {
        let Some((view, mut editor)) = self.product.workflows.quick.take() else {
            return false;
        };
        if view != self.view {
            self.product.workflows.quick = Some((view, editor));
            return false;
        }
        let pending = self.workflow_start_pending();
        let ready = !pending && self.can_save_template(&editor.template.id);
        let run = ui.column().w_fill().px(inset).children(|ui| {
            // Two different templates may have the same revision timestamp.
            let id = editor.template.id.clone();
            ui.key(("launch", view, id, editor.template.updated_at), |ui| {
                self.launch_card(ui, &mut editor, ready, false)
            })
        });
        if run {
            self.rpc(
                "workflows.start",
                editor.run_params(self.full_access()),
                Pending::Workflow(Request::StartedFromChat(view)),
            );
        }
        if editor.start_open || pending {
            self.product.workflows.quick = Some((view, editor));
        } else {
            let drafts = &mut self.product.workflows.quick_drafts;
            if drafts.len() >= 12 {
                drafts.pop_front();
            }
            drafts.push_back(LaunchDraft {
                view,
                id: editor.template.id.clone(),
                task: editor.task,
                cwd: editor.cwd,
                isolate: editor.isolate,
                revision: editor.template.updated_at,
            });
            if let Some(id) = editor.switch_template {
                self.choose_workflow(&id);
            } else if editor.edit_template {
                self.open_workflows(Page::Template(Some(editor.template.id)));
            } else {
                self.product.composer.request_focus = true;
            }
            ui.request_repaint();
        }
        true
    }

    pub(super) fn launch_card(
        &self,
        ui: &mut Ui<'_>,
        editor: &mut Editor,
        ready: bool,
        editing: bool,
    ) -> bool {
        let projects: Vec<_> = self
            .product
            .catalogue
            .projects
            .iter()
            .filter(|p| p.exists && !p.hidden)
            .map(|p| (p.path.as_str(), p.name.as_str()))
            .collect();
        if editor.cwd.is_empty() && !projects.is_empty() {
            let current = crate::sidebar::path_key(&self.product.cwd);
            editor.cwd = projects
                .iter()
                .find(|(path, _)| crate::sidebar::path_key(path) == current)
                .unwrap_or(&projects[0])
                .0
                .to_owned();
        }
        if editor.parallel.is_none() {
            editor.parallel = Some(editor.parallel_titles());
        }
        let parallel = editor.parallel.as_deref().unwrap_or_default();
        let theme = ui.theme();
        let pending = !editing && self.workflow_start_pending();
        let mut submit = false;
        let mut cancel = !pending
            && !ui.has_overlay()
            && ui.input().preedit.is_empty()
            && ui.take_key(cpui::Key::Escape);
        let compact = ui.window_size().1 < 620.;
        ui.column().w_fill().gap(9).children(|ui| {
            ui.column()
                .w_fill()
                .rounded(19)
                .border(1, theme.border)
                .bg(theme.surface)
                .shadow(14, 4, theme.foreground.alpha(0.06))
                .p(14)
                .gap(10)
                .children(|ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        let icon = assets::icon_color_at(ui, "git-fork", false, theme.accent, 16.);
                        let room = (ui.available_width() - 92.).max(112.);
                        ui.row()
                            .max_w(room)
                            .rounded(9)
                            .bg(theme.accent.alpha(0.08))
                            .children(|ui| {
                                let arrow = assets::icon_color_at(
                                    ui,
                                    "chevron-down",
                                    false,
                                    theme.accent,
                                    13.,
                                );
                                let trigger =
                                    ui.action_row(&editor.template.name, None, |ui, _| {
                                        ui.row()
                                            .max_w(room)
                                            .px(9)
                                            .py(5)
                                            .gap(6)
                                            .items_center()
                                            .children(|ui| {
                                                ui.image(&icon).size(16, 16);
                                                ui.column().max_w((room - 61.).max(48.)).children(
                                                    |ui| {
                                                        ui.text(&editor.template.name)
                                                            .text_size(13.)
                                                            .font_medium()
                                                            .text_color(theme.accent)
                                                            .truncate();
                                                    },
                                                );
                                                if !editing && !pending {
                                                    ui.image(&arrow).size(13, 13);
                                                }
                                            });
                                    });
                                if !editing && !pending {
                                    ui.dropdown_menu(&trigger).children(|ui| {
                                        for tpl in &self.product.workflows.templates {
                                            let current = tpl.id == editor.template.id
                                                && tpl.updated_at == editor.template.updated_at;
                                            if ui.key(&tpl.id, |ui| {
                                                ui.menu_item(&tpl.name).checked(current).clicked()
                                            }) && !current
                                            {
                                                editor.switch_template = Some(tpl.id.clone());
                                                cancel = true;
                                            }
                                        }
                                    });
                                }
                            });
                        ui.spacer();
                        if !pending {
                            if !editing && assets::button(ui, "pencil", assets::t("theme.edit")) {
                                editor.edit_template = true;
                                cancel = true;
                            }
                            cancel |= assets::button(ui, "x", assets::t("common.cancel"));
                        }
                    });
                    let label = assets::t("workflow.runTask");
                    let enter = editor.run_field.as_ref().is_some_and(|f| ui.is_focused(f))
                        && !ui.has_overlay()
                        && !ui.input().shift
                        && ui.input().preedit.is_empty()
                        && ui.take_key(cpui::Key::Enter);
                    let field = ui
                        .textarea(&mut editor.task)
                        .aria_label(label)
                        .placeholder(label)
                        .multiline(if compact { 1 } else { 2 })
                        .max_rows(if compact { 3 } else { 6 })
                        .unframed()
                        .w_fill()
                        .disabled(pending)
                        .response();
                    if std::mem::take(&mut editor.focus_run) {
                        ui.focus(&field);
                    }
                    editor.run_field = Some(field);
                    let count = editor.template.steps.len();
                    let cap = if ui.available_width() < 440. { 2 } else { 4 };
                    ui.row().w_fill().gap(6).items_center().children(|ui| {
                        for (i, step) in editor.template.steps.iter().take(cap).enumerate() {
                            if i > 0 {
                                let previous = &editor.template.steps[i - 1];
                                let glyph = if previous.next.contains(&step.id) {
                                    "chevron-right"
                                } else {
                                    "git-branch"
                                };
                                ui.image(&assets::icon_color_at(
                                    ui,
                                    glyph,
                                    false,
                                    theme.muted_foreground,
                                    13.,
                                ))
                                .size(13, 13);
                            }
                            ui.row().w_fill().gap(5).items_center().children(|ui| {
                                canvas::sized_mark(ui, step.agent_id.as_deref(), 16.);
                                ui.text(&step.title)
                                    .text_size(12.)
                                    .muted()
                                    .w_fill()
                                    .truncate()
                                    .tooltip(&step.title);
                            });
                        }
                        if count > cap {
                            ui.text(format_args!("+{}", count - cap)).text_sm().muted();
                        }
                    });
                    if self.full_access() && !parallel.is_empty() {
                        ui.switch(&mut editor.isolate, assets::t("workflow.isolate"));
                        if !compact {
                            ui.text(parallel.join(" · "))
                                .text_size(12.)
                                .muted()
                                .w_fill()
                                .truncate();
                        }
                    }
                    let valid = projects
                        .iter()
                        .any(|(path, _)| !path.is_empty() && *path == editor.cwd);
                    let can_run = valid && ready && self.product.connected && !pending;
                    ui.row().w_fill().gap(10).items_center().children(|ui| {
                        ui.text(assets::t("workflow.runHint"))
                            .text_size(12.)
                            .muted()
                            .w_fill();
                        if pending {
                            crate::activity::loading(ui, 16.);
                        }
                        let arrow = assets::icon_color_at(
                            ui,
                            "arrow-up",
                            false,
                            theme.accent_foreground,
                            15.,
                        );
                        submit = ui
                            .button(assets::t("workflow.run"))
                            .icon_end(&arrow)
                            .icon_end_size(15.)
                            .primary()
                            .disabled(!can_run)
                            .clicked()
                            || enter && can_run;
                    });
                });
            ui.row()
                .w_fill()
                .px(6)
                .items_center()
                .gap(8)
                .children(|ui| {
                    let folder = assets::icon_color_at(ui, "folder", false, theme.accent, 15.);
                    ui.image(&folder).size(15, 15);
                    if projects.is_empty() {
                        ui.text(assets::t("sidebar.noProjects")).muted().text_sm();
                    } else {
                        let mut cwd = editor.cwd.as_str();
                        let changed = ui.row().w_fill().max_w(260).children(|ui| {
                            ui.select(&mut cwd, &projects)
                                .small()
                                .aria_label(assets::t("workflow.project"))
                                .w_fill()
                                .disabled(pending)
                                .changed()
                        });
                        if changed {
                            editor.cwd = cwd.to_owned();
                        }
                        ui.text(&editor.cwd)
                            .text_size(11.5)
                            .muted()
                            .w_fill()
                            .truncate()
                            .tooltip(&editor.cwd);
                    }
                });
        });
        if cancel {
            editor.start_open = false;
            return false;
        }
        submit
    }
}
