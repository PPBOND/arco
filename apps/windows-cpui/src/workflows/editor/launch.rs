//! A workflow draft belongs to the new-conversation view. The normal
//! composer keeps its own text, attachment ownership and pending sends.
use super::*;
use crate::workflows::Load;

// Keep only unsent inputs, never copies of entire graphs or editor handles.
pub(crate) struct LaunchDraft {
    view: u64,
    id: String,
    task: String,
    scope: Option<String>,
    supplements: BTreeMap<String, String>,
    /// The agent each team note was written for.
    supplement_agents: BTreeMap<String, String>,
    cwd: String,
    isolate: bool,
    revision: i64,
    strategy: policy::Strategy,
    mode: arco_proto::rpc::WorkflowTeamMode,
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
        if let Some(thread) = self
            .product
            .thread
            .as_ref()
            .filter(|t| t.id == self.selected)
        {
            editor.cwd = thread.cwd.clone().unwrap_or_default();
        }
        if let Some(at) = state
            .quick_drafts
            .iter()
            .position(|d| d.view == self.view && d.id == id)
            && let Some(draft) = state.quick_drafts.remove(at)
        {
            editor.task = draft.task;
            editor.scope = draft.scope;
            editor.supplements = draft.supplements;
            editor.supplement_agents = draft.supplement_agents;
            editor.cwd = draft.cwd;
            editor.isolate = draft.isolate && draft.revision == template.updated_at;
            if draft.revision == template.updated_at {
                editor.strategy = draft.strategy;
                editor.team_mode = draft.mode;
            }
        }
        editor.focus_run = true;
        editor.start_open = true;
        state.quick = Some((self.view, editor));
        true
    }

    pub(crate) fn new_workflow_button(&mut self, ui: &mut Ui<'_>, compact: bool, teams: bool) {
        let label = assets::t(if teams {
            "team.hub"
        } else {
            "workflow.templates"
        });
        let icon = assets::icon_color_at(
            ui,
            if teams { "layers" } else { "git-fork" },
            false,
            ui.theme().muted_foreground,
            16.,
        );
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
        ui.dropdown_menu(&trigger)
            .side(cpui::Side::Top)
            .children(|ui| self.workflow_menu(ui, teams));
    }

    pub(crate) fn workflow_menu(&mut self, ui: &mut Ui<'_>, teams: bool) {
        use arco_proto::rpc::{TeamRoute, WorkflowTeamMode};
        self.load_workflow_choices();
        let icon = assets::icon_color_at(
            ui,
            if teams { "layers" } else { "git-fork" },
            false,
            ui.theme().muted_foreground,
            16.,
        );
        let mut choice = None;
        let mut shortcut = None;
        let mut retry = false;
        let state = &self.product.workflows;
        match state.templates_load {
            Load::Loading | Load::Idle => {
                ui.menu_label(assets::t("common.loading"));
            }
            Load::Failed => retry = ui.menu_item(assets::t("common.retry")).clicked(),
            Load::Ready => {
                for template in state.templates.iter().filter(|t| t.team.is_some() == teams) {
                    if teams {
                        ui.key(&template.id, |ui| {
                            ui.submenu(&template.name).children(|ui| {
                                for (route, key) in [
                                    (TeamRoute::Adaptive, "team.adaptive"),
                                    (TeamRoute::Delegate, "team.delegate"),
                                    (TeamRoute::Consult, "team.consult"),
                                    (TeamRoute::ParallelReview, "team.parallel_review"),
                                    (TeamRoute::Direct, "team.direct"),
                                ] {
                                    if ui.menu_item(assets::t(key)).clicked() {
                                        choice = Some(template.id.clone());
                                        shortcut = Some(route);
                                    }
                                }
                            });
                        });
                        continue;
                    }
                    if ui.key(&template.id, |ui| {
                        ui.menu_item(&template.name).icon(&icon).clicked()
                    }) {
                        choice = Some(template.id.clone());
                    }
                }
                if state.templates.iter().any(|t| t.team.is_some() == teams) {
                    ui.menu_separator();
                }
            }
        }
        let plus = assets::icon(ui, "plus", false);
        let create_team = teams
            && ui
                .menu_item(assets::t("team.newTeam"))
                .icon(&plus)
                .clicked();
        let create = !teams
            && ui
                .menu_item(assets::t("workflow.newTemplate"))
                .icon(&plus)
                .clicked();

        if retry {
            self.fetch_templates();
        }
        if create_team {
            self.apply_workflow_acts(vec![crate::workflows::Act::NewTeam]);
        } else if create {
            self.open_workflows(Page::Template(None));
        } else if let Some(id) = choice {
            if self.choose_workflow(&id)
                && let Some(route) = shortcut
                && let Some((_, editor)) = &mut self.product.workflows.quick
            {
                editor.team_mode = if route == TeamRoute::Direct {
                    WorkflowTeamMode::Implementation
                } else {
                    WorkflowTeamMode::Analysis
                };
                editor.strategy = Default::default();
                editor.strategy.route = route;
            }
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
        self.send_team_requests(&mut editor, None);
        if editor.start_open || pending {
            self.product.workflows.quick = Some((view, editor));
        } else {
            let drafts = &mut self.product.workflows.quick_drafts;
            if drafts.len() >= 12 {
                drafts.pop_front();
            }
            editor.strategy.clear_execution();
            drafts.push_back(LaunchDraft {
                view,
                id: editor.template.id.clone(),
                task: editor.task,
                scope: editor.scope,
                supplements: editor.supplements,
                supplement_agents: editor.supplement_agents,
                cwd: editor.cwd,
                isolate: editor.isolate,
                revision: editor.template.updated_at,
                strategy: editor.strategy,
                mode: editor.team_mode,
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
        if editor.template.team.is_some() {
            return self.team_launch_card(ui, editor, ready, editing);
        }
        let mut projects: Vec<_> = self
            .product
            .catalogue
            .projects
            .iter()
            .filter(|p| p.exists && !p.hidden)
            .map(|p| (p.path.as_str(), p.name.as_str()))
            .collect();
        if let Some(cwd) = self
            .product
            .thread
            .as_ref()
            .filter(|t| !editing && t.id == self.selected)
            .and_then(|t| t.cwd.as_deref())
            .filter(|cwd| !cwd.is_empty())
            && !projects.iter().any(|(path, _)| *path == cwd)
        {
            projects.insert(0, (cwd, cwd.rsplit(['/', '\\']).next().unwrap_or(cwd)));
        }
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
                    let enter = ui.key("instructions", |ui| {
                        editor.instructions(ui, pending, compact)
                    });
                    let parallel = editor.parallel.as_deref().unwrap_or_default();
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
                        let shared = editor.scope.as_deref() == Some("");
                        ui.column().w_fill().gap(2).children(|ui| {
                            if editor.scope.is_some() {
                                ui.text(assets::t(if shared {
                                    "workflow.runHint"
                                } else {
                                    "workflow.stepHint"
                                }))
                                .text_size(12.)
                                .muted()
                                .w_fill();
                            }
                            if !shared && !editor.task.trim().is_empty() {
                                ui.text(format_args!(
                                    "{} · {}",
                                    assets::t("workflow.everyAgent"),
                                    assets::t("workflow.supplemented")
                                ))
                                .text_size(11.5)
                                .text_color(theme.accent)
                                .w_fill();
                            }
                        });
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

impl Conversation {
    /// The projects a launch can use, the open conversation's first.
    fn launch_projects(&self, editing: bool) -> Vec<(String, String)> {
        let mut projects: Vec<(String, String)> = self
            .product
            .catalogue
            .projects
            .iter()
            .filter(|p| p.exists && !p.hidden)
            .map(|p| (p.path.clone(), p.name.clone()))
            .collect();
        if let Some(cwd) = self
            .product
            .thread
            .as_ref()
            .filter(|t| !editing && t.id == self.selected)
            .and_then(|t| t.cwd.as_deref())
            .filter(|cwd| !cwd.is_empty())
            && !projects.iter().any(|(path, _)| path == cwd)
        {
            let name = cwd.rsplit(['/', '\\']).next().unwrap_or(cwd);
            projects.insert(0, (cwd.to_owned(), name.to_owned()));
        }
        projects
    }

    /// A team launch: mode, task, project and the effective roster the host confirmed. Run is
    /// bound to that preview and stays in reach below the roster.
    fn team_launch_card(
        &self,
        ui: &mut Ui<'_>,
        editor: &mut Editor,
        ready: bool,
        editing: bool,
    ) -> bool {
        use arco_proto::rpc::{WorkflowTeamMode, WorkflowTeamRole};
        let projects = self.launch_projects(editing);
        if editor.cwd.is_empty()
            && let Some((path, _)) = projects.first()
        {
            let current = crate::sidebar::path_key(&self.product.cwd);
            editor.cwd = projects
                .iter()
                .find(|(p, _)| crate::sidebar::path_key(p) == current)
                .map_or(path, |(p, _)| p)
                .clone();
        }
        let saved = self.product.workflows.templates.contains(&editor.template);
        // The accounts the agents are signed in to: another one checks the team again, so a
        // preview of the previous account, and its models, is never confirmed.
        let accounts = self
            .product
            .agents
            .iter()
            .map(|a| (a.id.as_str(), a.auth.account.as_deref()));
        let policy = editor.strategy.current(editor.team_mode);
        let current = editor.preview_inputs.as_ref().is_some_and(|old| {
            let p = &old.params;
            p.template_id == editor.template.id
                && p.template_updated_at == editor.template.updated_at
                && p.cwd == editor.cwd
                && p.mode == editor.team_mode
                && p.policy == policy
                && p.models == editor.team_models
                && accounts.clone().eq(old
                    .accounts
                    .iter()
                    .map(|(id, a)| (id.as_str(), a.as_deref())))
        });
        let now = std::time::Instant::now();
        if !current || matches!(editor.team_check, TeamCheck::Idle) {
            let typing = editor
                .preview_inputs
                .as_ref()
                .is_some_and(|old| old.params.policy != policy);
            editor.team_generation = 0;
            editor.team_ack = None;
            editor.strategy.confirmed = None;
            editor.preview_due = None;
            editor.team_check = TeamCheck::Idle;
            if saved && !editor.cwd.is_empty() && self.product.connected {
                editor.team_check = TeamCheck::Checking;
                editor.preview_inputs = Some(PreviewInputs {
                    params: arco_proto::rpc::WorkflowTeamPreviewParams {
                        template_id: editor.template.id.clone(),
                        template_updated_at: editor.template.updated_at,
                        cwd: editor.cwd.clone(),
                        mode: editor.team_mode,
                        models: editor.team_models.clone(),
                        policy: policy.clone(),
                    },
                    accounts: accounts
                        .map(|(id, a)| (id.to_owned(), a.map(str::to_owned)))
                        .collect(),
                });
                editor.preview_due = Some(if typing {
                    now + std::time::Duration::from_millis(220)
                } else {
                    now
                });
            }
        }
        if let Some(due) = editor.preview_due.filter(|due| *due > now) {
            ui.request_repaint_after(due - now);
        }
        let theme = ui.theme();
        let pending = !editing && self.workflow_start_pending();
        let mut submit = false;
        let mut cancel = !pending
            && !ui.has_overlay()
            && ui.input().preedit.is_empty()
            && ui.take_key(cpui::Key::Escape);
        // Short on room, as in a low window or at a large zoom, the card is drawn compact.
        let compact =
            ui.window_size().1 < 620. || (editor.launch_space > 0. && editor.launch_space < 700.);
        let preview = match &editor.team_check {
            TeamCheck::Ready(p) => Some(p.clone()),
            _ => None,
        };
        let confirm: Vec<String> = preview
            .iter()
            .flat_map(|p| &p.members)
            .filter(|m| m.needs_confirmation)
            .map(|m| m.title.clone())
            .collect();
        let mut roster_h = 0.;
        let card_h = ui
            .column()
            .w_fill()
            .rounded(19)
            .border(1, theme.border)
            .bg(theme.surface)
            .shadow(14, 4, theme.foreground.alpha(0.06))
            .gap(0)
            .children_with_response(|ui| {
                ui.column().w_fill().p(14).gap(10).children(|ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        let icon = assets::icon_color_at(ui, "layers", false, theme.accent, 16.);
                        ui.image(&icon).size(16, 16);
                        ui.text(&editor.template.name)
                            .text_size(14.)
                            .font_semibold()
                            .truncate()
                            .w_fill();
                        if !pending {
                            if !editing && assets::button(ui, "pencil", assets::t("theme.edit")) {
                                editor.edit_template = true;
                                cancel = true;
                            }
                            cancel |= assets::button(ui, "x", assets::t("common.cancel"));
                        }
                    });
                    let label = assets::t("team.task");
                    ui.row().w_fill().items_center().gap(6).children(|ui| {
                        ui.text(label)
                            .text_size(13.)
                            .font_semibold()
                            .w_fill()
                            .truncate();
                        if !editing
                            && editor.task.is_empty()
                            && let Some(draft) = self.drafts.get(&self.selected)
                            && !draft.trim().is_empty()
                            && ui
                                .button(assets::t("team.copyDraft"))
                                .small()
                                .ghost()
                                .disabled(pending)
                                .clicked()
                        {
                            editor.task = draft.clone();
                        }
                    });
                    let field = ui.key("team-task", |ui| {
                        ui.textarea(&mut editor.task)
                            .aria_label(label)
                            .placeholder(assets::t("team.taskExample"))
                            .multiline(if compact { 1 } else { 2 })
                            .max_rows(if compact { 3 } else { 5 })
                            .w_fill()
                            .disabled(pending)
                            .response()
                    });
                    if std::mem::take(&mut editor.focus_run) {
                        ui.focus(&field);
                    }
                    // What each mode produces, in plain words.
                    let narrow = ui.available_width() < 520.;
                    let mut chosen = None;
                    let cards = |ui: &mut Ui<'_>, chosen: &mut Option<WorkflowTeamMode>| {
                        for (mode, title, result, glyph) in [
                            (
                                WorkflowTeamMode::Analysis,
                                "team.analysis",
                                "team.resultAnalysis",
                                "search",
                            ),
                            (
                                WorkflowTeamMode::Implementation,
                                "team.implementation",
                                "team.resultImplementation",
                                "circle-check",
                            ),
                            (
                                WorkflowTeamMode::Custom,
                                "team.custom",
                                "team.resultCustom",
                                "git-branch",
                            ),
                        ] {
                            if mode == WorkflowTeamMode::Custom && editor.template.steps.is_empty()
                            {
                                continue;
                            }
                            let on = editor.team_mode == mode;
                            let ink = match (on, mode) {
                                (false, _) => theme.muted_foreground,
                                (true, WorkflowTeamMode::Analysis | WorkflowTeamMode::Custom) => {
                                    theme.accent
                                }
                                (true, WorkflowTeamMode::Implementation) => theme.warning,
                            };
                            let clicked = ui.column().w_fill().children(|ui| {
                                ui.key(title, |ui| {
                                    ui.action_row(assets::t(title), Some(on), |ui, r| {
                                        ui.row()
                                            .w_fill()
                                            .when(!narrow, |row| row.min_h(76.))
                                            .p(11)
                                            .gap(10)
                                            .rounded(14)
                                            .bg(if on {
                                                theme.surface.mix(ink, 0.07)
                                            } else {
                                                theme.surface
                                            })
                                            .border(
                                                1.5,
                                                if on {
                                                    ink
                                                } else if r.hovered() {
                                                    theme.foreground.alpha(0.25)
                                                } else {
                                                    theme.border
                                                },
                                            )
                                            .children(|ui| {
                                                ui.image(&assets::icon_color_at(
                                                    ui, glyph, false, ink, 16.,
                                                ))
                                                .size(16, 16);
                                                ui.column().w_fill().gap(2).children(|ui| {
                                                    ui.text(assets::t(title))
                                                        .text_size(13.5)
                                                        .font_semibold();
                                                    ui.text(assets::t(result))
                                                        .text_size(12.)
                                                        .line_height(17.)
                                                        .muted()
                                                        .w_fill();
                                                });
                                            });
                                    })
                                    .clicked()
                                })
                            });
                            if clicked && !on && !pending {
                                *chosen = Some(mode);
                            }
                        }
                    };
                    if narrow {
                        ui.column()
                            .w_fill()
                            .gap(8)
                            .children(|ui| cards(ui, &mut chosen));
                    } else {
                        ui.row()
                            .w_fill()
                            .gap(8)
                            .children(|ui| cards(ui, &mut chosen));
                    }
                    if let Some(mode) = chosen {
                        editor.team_mode = mode;
                        editor.strategy.route = Default::default();
                        editor.team_models.clear();
                        editor.strategy.efforts.clear();
                    }
                    let implementation = editor.team_mode == WorkflowTeamMode::Implementation;
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        let folder = assets::icon_color_at(ui, "folder", false, theme.accent, 15.);
                        ui.image(&folder).size(15, 15);
                        if projects.is_empty() {
                            ui.text(assets::t("sidebar.noProjects")).muted().text_sm();
                        } else {
                            let choices: Vec<_> = projects
                                .iter()
                                .map(|(p, n)| (p.as_str(), n.as_str()))
                                .collect();
                            let mut cwd = editor.cwd.as_str();
                            let changed = ui.row().w_fill().max_w(260).children(|ui| {
                                ui.select(&mut cwd, &choices)
                                    .small()
                                    .aria_label(assets::t("workflow.project"))
                                    .w_fill()
                                    .disabled(pending)
                                    .changed()
                            });
                            if changed {
                                editor.cwd = cwd.to_owned();
                                editor.team_models.clear();
                                editor.strategy.efforts.clear();
                            }
                            ui.text(&editor.cwd)
                                .text_size(11.5)
                                .muted()
                                .w_fill()
                                .truncate()
                                .tooltip(&editor.cwd);
                        }
                    });
                    let previous = self
                        .product
                        .workflows
                        .runs
                        .values()
                        .rev()
                        .find(|run| {
                            run.template.id == editor.template.id
                                && run.template.updated_at == editor.template.updated_at
                                && run.cwd == editor.cwd
                                && run
                                    .team
                                    .as_ref()
                                    .is_some_and(|t| t.mode == editor.team_mode)
                        })
                        .and_then(|run| run.team.as_ref())
                        .and_then(|last| last.policy.as_ref());
                    let limit = editor
                        .template
                        .team
                        .as_ref()
                        .unwrap()
                        .reviewer
                        .send_back_limit;
                    let old_route = editor.strategy.route;
                    let custom = editor.team_mode == WorkflowTeamMode::Custom;
                    if !custom {
                        editor
                            .strategy
                            .controls(ui, implementation, limit, previous, pending);
                    }
                    if editor.strategy.route != old_route {
                        editor.team_models.clear();
                        editor.strategy.efforts.clear();
                    }
                    // Who may change files, said before anything else about the roster.
                    if let Some(preview) = &preview {
                        use arco_proto::rpc::WorkflowAccess as A;
                        // Read only is promised only where every agent role is known to be.
                        let agents = preview.members.iter().filter(|m| m.agent_id.is_some());
                        let writers: Vec<&str> = agents
                            .clone()
                            .filter(|m| m.access == A::Writable)
                            .map(|m| m.title.as_str())
                            .collect();
                        let unsure: Vec<&str> = agents
                            .filter(|m| {
                                m.access != A::Writable && (m.access != A::Read || m.plan_note)
                            })
                            .map(|m| m.title.as_str())
                            .collect();
                        let risk: Vec<String> = [
                            (!writers.is_empty()).then(|| {
                                assets::t("team.writers").replace("{names}", &writers.join("、"))
                            }),
                            (!unsure.is_empty()).then(|| {
                                assets::t("team.mayWrite").replace("{names}", &unsure.join("、"))
                            }),
                        ]
                        .into_iter()
                        .flatten()
                        .collect();
                        let (ink, glyph, text) = if !risk.is_empty() {
                            (theme.warning, "triangle-alert", risk.join("\n"))
                        } else {
                            (
                                theme.success,
                                "circle-check",
                                assets::t("team.noWriters").to_owned(),
                            )
                        };
                        ui.row()
                            .w_fill()
                            .px(10)
                            .py(8)
                            .gap(8)
                            .rounded(12)
                            .bg(ink.alpha(0.1))
                            .children(|ui| {
                                ui.image(&assets::icon_color_at(ui, glyph, false, ink, 15.))
                                    .size(15, 15);
                                ui.text(&text)
                                    .text_size(12.5)
                                    .line_height(18.)
                                    .text_color(ink.mix(theme.foreground, 0.3))
                                    .w_fill();
                            });
                    }
                    let mut retry = false;
                    let mut undo = false;
                    match &editor.team_check {
                        // Nothing is checked until the team is saved; the editor shows why not.
                        _ if !saved => {
                            ui.text(assets::t("team.saveFirst"))
                                .text_size(12.5)
                                .text_color(theme.danger)
                                .w_fill();
                        }
                        TeamCheck::Failed(message, upgrade) => {
                            ui.row()
                                .w_fill()
                                .p(10)
                                .gap(8)
                                .rounded(12)
                                .bg(theme.danger.alpha(0.08))
                                .items_center()
                                .children(|ui| {
                                    let text = if *upgrade {
                                        assets::t("team.hostUpgrade").to_owned()
                                    } else {
                                        assets::t("team.checkFailed").replace("{reason}", message)
                                    };
                                    ui.text(&text)
                                        .text_size(12.5)
                                        .text_color(theme.danger)
                                        .w_fill();
                                    // A model the host refused is undone here; task and notes stay.
                                    undo = !*upgrade
                                        && (!editor.team_models.is_empty()
                                            || !editor.strategy.efforts.is_empty())
                                        && ui
                                            .button(assets::t("team.undoModels"))
                                            .small()
                                            .outline()
                                            .clicked();
                                    retry = !*upgrade
                                        && ui.button(assets::t("common.retry")).small().clicked();
                                });
                        }
                        _ if preview.is_none() => {
                            ui.row()
                                .w_fill()
                                .py(8)
                                .gap(8)
                                .items_center()
                                .children(|ui| {
                                    crate::activity::loading(ui, 14.);
                                    ui.text(assets::t("team.checking")).text_size(12.5).muted();
                                });
                        }
                        _ => {}
                    }
                    if undo {
                        editor.team_models.clear();
                        editor.strategy.efforts.clear();
                    }
                    if retry {
                        editor.team_check = TeamCheck::Idle;
                    }
                    if let Some(preview) = &preview {
                        let groups = [
                            (
                                assets::t("team.coordination"),
                                WorkflowTeamRole::Coordinator,
                                true,
                            ),
                            (
                                assets::t("team.specialists"),
                                WorkflowTeamRole::Specialist,
                                true,
                            ),
                            (
                                assets::t(if custom {
                                    "team.custom"
                                } else {
                                    "team.delivery"
                                }),
                                WorkflowTeamRole::Author,
                                false,
                            ),
                        ];
                        // The roster scrolls inside what the page leaves beside the rest of the
                        // card, measured on the last frame, so the confirmation and Run are in
                        // full view from the start. Off its page the window decides.
                        let floor = if compact { 72. } else { 120. };
                        let room = if editor.launch_space > 0. && editor.launch_rest > 0. {
                            (editor.launch_space - editor.launch_rest).clamp(floor, 330.)
                        } else {
                            (ui.window_size().1 - 600.).clamp(floor, 330.)
                        };
                        roster_h = ui
                            .column()
                            .w_fill()
                            .children_with_response(|ui| {
                                ui.scroll().w_fill().max_h(room).children(|ui| {
                                    ui.column().w_fill().gap(2).pr(6).children(|ui| {
                                        for (title, role, exact) in groups {
                                            let members: Vec<_> = preview
                                                .members
                                                .iter()
                                                .filter(|m| {
                                                    if exact {
                                                        m.role == role
                                                    } else {
                                                        !matches!(
                                                            m.role,
                                                            WorkflowTeamRole::Coordinator
                                                                | WorkflowTeamRole::Specialist
                                                        )
                                                    }
                                                })
                                                .collect();
                                            if members.is_empty() {
                                                continue;
                                            }
                                            ui.text(title).text_size(11.5).font_medium().muted();
                                            for member in members {
                                                ui.key(&member.role_id, |ui| {
                                                    member_row(
                                                        ui,
                                                        editor,
                                                        member,
                                                        preview
                                                            .effort_options
                                                            .as_ref()
                                                            .and_then(|m| m.get(&member.role_id)),
                                                        preview
                                                            .effort_pending
                                                            .as_ref()
                                                            .is_some_and(|roles| {
                                                                roles.contains(&member.role_id)
                                                            }),
                                                        pending,
                                                    )
                                                });
                                            }
                                        }
                                    });
                                });
                            })
                            .1
                            .rect()
                            .h;
                        let mut rules = assets::t(if custom {
                            "team.resultCustom"
                        } else {
                            editor.strategy.hint(implementation)
                        })
                        .to_owned();
                        if implementation
                            && policy
                                .as_ref()
                                .is_some_and(|p| p.review == arco_proto::rpc::TeamReview::Once)
                        {
                            rules.push_str(" · ");
                            rules.push_str(assets::t("team.oneHint"));
                        } else if implementation {
                            rules.push_str(" · ");
                            rules.push_str(
                                &assets::t("team.limits")
                                    .replace("{auto}", &preview.send_back_limit.to_string())
                                    .replace("{manual}", &preview.acceptance_limit.to_string()),
                            );
                        }
                        ui.text(&rules).text_size(12.).muted().w_fill();
                    }
                });
                // The confirmation and Run stay below the roster, which scrolls on its own.
                ui.column()
                    .w_fill()
                    .px(14)
                    .py(12)
                    .gap(10)
                    .bg(theme.foreground.alpha(0.025))
                    .border(1, theme.border)
                    .rounded(19)
                    .children(|ui| {
                        if let Some(preview) = preview.as_ref().filter(|_| !confirm.is_empty()) {
                            let mut on = editor.team_ack.as_deref() == Some(preview.token.as_str());
                            let text = assets::t("team.confirm")
                                .replace("{n}", &confirm.len().to_string());
                            ui.column().w_fill().gap(3).children(|ui| {
                                let before = on;
                                ui.checkbox(&mut on, &text);
                                if on != before {
                                    editor.team_ack = on.then(|| preview.token.clone());
                                }
                                ui.text(confirm.join("、"))
                                    .text_size(12.)
                                    .muted()
                                    .w_fill()
                                    .truncate();
                                ui.text(assets::t("team.disclosure"))
                                    .text_size(12.)
                                    .muted()
                                    .w_fill();
                            });
                        }
                        let execute = policy
                            .as_ref()
                            .is_some_and(|p| p.check.is_some() || p.writers.is_some());
                        if let Some(preview) = preview.as_ref().filter(|_| execute) {
                            let mut on =
                                editor.strategy.confirmed.as_deref() == Some(&preview.token);
                            let p = policy.as_ref().unwrap();
                            let label = match (p.check.is_some(), p.writers.is_some()) {
                                (true, true) => "team.execute",
                                (true, false) => "team.runCheck",
                                _ => "team.createTrees",
                            };
                            ui.checkbox(&mut on, assets::t(label));
                            editor.strategy.confirmed = on.then(|| preview.token.clone());
                        }
                        let confirmed = confirm.is_empty()
                            || preview.as_ref().is_some_and(|p| {
                                editor.team_ack.as_deref() == Some(p.token.as_str())
                            });
                        let valid = projects.iter().any(|(path, _)| *path == editor.cwd);
                        let can_run = valid
                            && policy == editor.strategy.current(editor.team_mode)
                            && preview.as_ref().is_some_and(|p| {
                                p.mode == editor.team_mode
                                    && p.policy == policy
                                    && p.models == editor.team_models
                                    && crate::sidebar::path_key(&p.cwd)
                                        == crate::sidebar::path_key(&editor.cwd)
                            })
                            && ready
                            && saved
                            && editor.prepare_effort.is_none()
                            && !editor
                                .options_pending
                                .values()
                                .any(|m| m.preview == Some(editor.team_generation))
                            && preview.as_ref().is_some_and(|p| {
                                !p.members.iter().any(|member| {
                                    saved_effort(member)
                                        && p.effort_pending
                                            .as_ref()
                                            .is_some_and(|ids| ids.contains(&member.role_id))
                                })
                            })
                            && confirmed
                            && (!execute || editor.strategy.confirmed.is_some())
                            && !editor.task.trim().is_empty()
                            && self.product.connected
                            && !pending;
                        ui.row()
                            .w_fill()
                            .gap(10)
                            .items_center()
                            .justify_end()
                            .children(|ui| {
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
                                    .clicked();
                            });
                    });
            });
        editor.launch_rest = card_h.1.rect().h - roster_h;
        if cancel {
            editor.start_open = false;
            editor.prepare_effort = None;
            editor.team_models.clear();
            editor.strategy.efforts.clear();
            editor.launch_refused();
            return false;
        }
        submit
    }
}

/// One role of the preview: who runs it and what it may do. Its model for this launch and a note
/// for it alone are optional and unfold below.
fn override_choice(
    ui: &mut Ui<'_>,
    label: &str,
    role: &str,
    option: &ConfigOption,
    base: &str,
    choices: &mut BTreeMap<String, String>,
    pending: bool,
) -> bool {
    let mut values = vec![("", base)];
    values.extend(
        option
            .choices
            .iter()
            .map(|c| (c.value.as_str(), c.name.as_str())),
    );
    let current = choices.get(role).map_or("", String::as_str);
    if let Some(selected) = ui.key(&option.id, |ui| {
        team::field(ui, label, current, &values, pending, None)
    }) {
        if selected.is_empty() {
            choices.remove(role);
        } else {
            choices.insert(role.to_owned(), selected);
        }
        true
    } else {
        false
    }
}

fn magpie_access_label(confirmed: Option<bool>) -> &'static str {
    match confirmed {
        Some(true) => "team.fullAccess",
        Some(false) => "team.workspaceAccess",
        None => "team.unverifiedAccess",
    }
}

fn saved_effort(member: &arco_proto::rpc::WorkflowTeamMember) -> bool {
    member
        .options
        .keys()
        .any(|id| arco_proto::rpc::workflow_effort_id(id))
}

fn member_row(
    ui: &mut Ui<'_>,
    editor: &mut Editor,
    member: &arco_proto::rpc::WorkflowTeamMember,
    effort: Option<&ConfigOption>,
    effort_pending: bool,
    pending: bool,
) {
    use arco_proto::rpc::{WorkflowAccess, WorkflowTeamRole};
    let theme = ui.theme();
    let human = member.agent_id.is_none();
    let open = editor.team_notes.contains(&member.role_id);
    // With a model chosen for this launch the preview shows that one; going back restores the
    // model from before the choice.
    let saved = editor
        .team_models
        .contains_key(&member.role_id)
        .then(|| editor.team_base.get(&member.role_id).cloned())
        .flatten()
        .or_else(|| {
            member
                .options
                .iter()
                .find(|(id, _)| id.contains("model"))
                .map(|(_, v)| canvas::display_model(v))
        })
        .unwrap_or_else(|| assets::t("team.savedModel").to_owned());
    // What the role runs with, beside its access class: the actual values the user confirms.
    let values: Vec<&str> = member
        .options
        .iter()
        .filter(|(id, _)| {
            !id.contains("model")
                && !arco_proto::rpc::workflow_effort_id(id)
                && effort.is_none_or(|o| o.id != **id)
        })
        .map(|(id, v)| {
            if id == "mode"
                && v == "full-access"
                && member
                    .agent_id
                    .as_deref()
                    .is_some_and(|agent| arco_proto::harness_of(agent) == "magpie")
            {
                return assets::t(magpie_access_label(member.magpie_full_access));
            }
            v.trim_start_matches(':')
        })
        .collect();
    ui.row()
        .w_fill()
        .py(6)
        .gap(10)
        .items_center()
        .children(|ui| {
            canvas::sized_mark(
                ui,
                member.agent_id.as_deref().map(arco_proto::harness_of),
                26.,
            );
            ui.column().w_fill().gap(1).children(|ui| {
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    ui.text(&member.title)
                        .text_size(13.)
                        .font_medium()
                        .truncate();
                    if member.conditional {
                        // The synthesis runs if any specialist is chosen, never by itself.
                        let label = if member.role == WorkflowTeamRole::Synthesis {
                            "team.ifAnySelected"
                        } else {
                            "team.ifSelected"
                        };
                        ui.row()
                            .px(6)
                            .rounded_full()
                            .border(1, theme.foreground.alpha(0.18))
                            .children(|ui| {
                                ui.text(assets::t(label)).text_size(11.).muted();
                            });
                    }
                });
                let who = if human {
                    assets::t("team.you").to_owned()
                } else {
                    let model = editor
                        .team_models
                        .get(&member.role_id)
                        .map_or(saved.clone(), |m| canvas::display_model(m));
                    let level = effort.and_then(|o| member.options.get(&o.id)).cloned();
                    [
                        member.agent_id.clone(),
                        member.account.clone(),
                        Some(model),
                        level,
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · ")
                };
                ui.text(&who)
                    .tooltip(&who)
                    .text_size(12.)
                    .muted()
                    .truncate()
                    .w_fill();
                if !human && !values.is_empty() {
                    ui.text(values.join(" · "))
                        .text_size(11.5)
                        .muted()
                        .truncate()
                        .w_fill();
                }
                if member.plan_note {
                    ui.text(assets::t("team.planNote"))
                        .text_size(11.5)
                        .text_color(theme.warning)
                        .w_fill();
                }
            });
            if !human {
                let (key, ink) = match member.access {
                    WorkflowAccess::Read => ("team.access.read", theme.success),
                    WorkflowAccess::Asks => ("team.access.asks", theme.accent),
                    WorkflowAccess::Writable => ("team.access.writable", theme.warning),
                    WorkflowAccess::Unknown => ("team.access.unknown", theme.muted_foreground),
                };
                ui.row()
                    .px(8)
                    .py(2)
                    .rounded_full()
                    .bg(ink.alpha(0.13))
                    .children(|ui| {
                        ui.text(assets::t(key))
                            .text_size(11.5)
                            .font_semibold()
                            .text_color(ink.mix(theme.foreground, 0.25));
                    });
                let changed = editor.team_models.contains_key(&member.role_id)
                    || editor.strategy.efforts.contains_key(&member.role_id)
                    || editor
                        .supplements
                        .get(&member.role_id)
                        .is_some_and(|n| !n.trim().is_empty());
                let ink = if changed {
                    theme.accent
                } else {
                    theme.muted_foreground
                };
                let glyph = if open {
                    "chevron-down"
                } else {
                    "chevron-right"
                };
                let icon = assets::icon_color_at(ui, glyph, false, ink, 13.);
                let label = format!("{} · {}", assets::t("team.launchSettings"), member.title);
                if ui
                    .button(assets::t("team.launchSettings"))
                    .icon_end(&icon)
                    .icon_end_size(13.)
                    .ghost()
                    .small()
                    .aria_label(&label)
                    .disabled(pending)
                    .clicked()
                {
                    if open {
                        editor.team_notes.remove(&member.role_id);
                    } else {
                        editor.team_notes.insert(member.role_id.clone());
                    }
                }
            }
        });
    if effort_pending
        && !human
        && !pending
        && (open || saved_effort(member))
        && let (Some(agent), Some(model)) = (&member.agent_id, member.options.get("model"))
    {
        let key = format!("{agent}{OPTIONS_CWD}{model}");
        // Only one foreground preparation per preview. Its completion replaces this roster.
        let state = if editor.options_pending.contains_key(&key)
            || editor
                .options_pending
                .values()
                .any(|m| m.preview == Some(editor.team_generation))
        {
            "common.loading"
        } else if let Some(menu) = editor.options.get(&key) {
            menu.load.unwrap_or("common.retry")
        } else {
            "composer.loadOptions"
        };
        if saved_effort(member) {
            ui.text(assets::t("team.verifyEffort"))
                .text_size(11.5)
                .muted()
                .w_fill();
        }
        if team::load_row(ui, "workflow.effort", state) {
            editor.prepare_effort = Some((agent.clone(), model.clone()));
        }
    }
    if human || !open {
        return;
    }
    let own = member.role != WorkflowTeamRole::Synthesis || !member.conditional;
    let models = member
        .agent_id
        .as_ref()
        .and_then(|a| editor.options.get(a))
        .and_then(|o| {
            o.choices
                .iter()
                .find(|c| c.category == ConfigCategory::Model)
        })
        .cloned();
    ui.column().w_fill().pl(36).pb(8).gap(6).children(|ui| {
        if own {
            if let Some(model) = models.as_ref() {
                if override_choice(
                    ui,
                    assets::t("workflow.model"),
                    &member.role_id,
                    model,
                    &saved,
                    &mut editor.team_models,
                    pending,
                ) {
                    editor.strategy.efforts.remove(&member.role_id);
                }
            }
            if let Some(option) = effort {
                let base = if editor.team_models.contains_key(&member.role_id) {
                    assets::t("team.agentDefault")
                } else {
                    editor
                        .template
                        .team
                        .as_ref()
                        .and_then(|t| {
                            std::iter::once(&t.coordinator)
                                .chain(&t.specialists)
                                .chain([&t.author, &t.verifier, &t.reviewer])
                                .chain(&editor.template.steps)
                                .find(|s| {
                                    s.id == member.role_id
                                        || (member.role == WorkflowTeamRole::Synthesis
                                            && s.id == t.coordinator.id)
                                })
                                .and_then(|s| s.options.get(&option.id))
                        })
                        .map_or(assets::t("team.agentDefault"), String::as_str)
                };
                override_choice(
                    ui,
                    assets::t("workflow.effort"),
                    &member.role_id,
                    option,
                    base,
                    &mut editor.strategy.efforts,
                    pending,
                );
            } else if !effort_pending {
                ui.text(assets::t("team.noEffort"))
                    .text_size(11.5)
                    .muted()
                    .w_fill();
            }
        } else if !human {
            ui.text(assets::t("team.sameAsCoordinator"))
                .text_size(11.5)
                .muted()
                .w_fill();
        }
        let note = editor
            .supplements
            .entry(member.role_id.clone())
            .or_default();
        let edited = ui
            .textarea(note)
            .aria_label(format!(
                "{} · {}",
                assets::t("team.supplement"),
                member.title
            ))
            .placeholder(format!(
                "{} · {}",
                assets::t("team.supplement"),
                assets::t("team.supplementHint")
            ))
            .multiline(2)
            .max_rows(4)
            .w_fill()
            .disabled(pending)
            .changed();
        // A note is for the agent it was written to. Given to another, it is not sent until the
        // user edits it for that one.
        let Some(agent) = &member.agent_id else {
            return;
        };
        if edited {
            editor
                .supplement_agents
                .insert(member.role_id.clone(), agent.clone());
        }
        let written = editor
            .supplements
            .get(&member.role_id)
            .is_some_and(|n| !n.trim().is_empty());
        if let Some(other) = editor
            .supplement_agents
            .get(&member.role_id)
            .filter(|a| written && *a != agent)
        {
            ui.text(assets::t("team.noteOtherAgent").replace("{agent}", other))
                .text_size(11.5)
                .text_color(theme.warning)
                .w_fill();
        }
    });
}
impl Editor {
    /// A team start names the preview the user confirmed and every role it acknowledged.
    pub(super) fn team_params(&self) -> Value {
        let (token, acknowledged) = match &self.team_check {
            TeamCheck::Ready(preview) => (
                preview.token.clone(),
                preview
                    .members
                    .iter()
                    .filter(|m| m.needs_confirmation)
                    .map(|m| m.role_id.clone())
                    .collect::<Vec<_>>(),
            ),
            _ => (String::new(), Vec::new()),
        };
        // Only agent roles of this preview get a note. A role hidden by the other mode, the
        // human acceptance or a removed specialist never receives one written earlier.
        let supplements: BTreeMap<&String, &String> = match &self.team_check {
            TeamCheck::Ready(preview) => self
                .supplements
                .iter()
                .filter(|(id, text)| {
                    !text.trim().is_empty()
                        && preview.members.iter().any(|m| {
                            m.role_id == **id
                                && m.agent_id.is_some()
                                && m.agent_id.as_ref() == self.supplement_agents.get(*id)
                        })
                })
                .collect(),
            _ => BTreeMap::new(),
        };
        let mut params = json!({
            "templateId": self.template.id,
            "templateUpdatedAt": self.template.updated_at,
            "cwd": self.cwd,
            "task": {"team": {
                "mode": self.team_mode,
                "task": self.task,
                "models": self.team_models,
                "supplements": supplements,
                "preview": token,
                "acknowledged": acknowledged,
            }},
        });
        if let Some(p) = self.strategy.current(self.team_mode) {
            if p.check.is_some() || p.writers.is_some() {
                params["task"]["team"]["confirmExecution"] = json!(
                    self.strategy.confirmed.as_deref()
                        == params["task"]["team"]["preview"].as_str()
                        && self.strategy.confirmed.is_some()
                );
            }
            params["task"]["team"]["policy"] = json!(p);
        }
        params
    }
}

impl Editor {
    /// Empty ID is the shared field. Only an explicit user choice selects it.
    fn instructions(&mut self, ui: &mut Ui<'_>, pending: bool, compact: bool) -> bool {
        let steps = &self.template.steps;
        let agents = steps.iter().filter(|s| s.kind == WorkflowStepKind::Agent);
        let Some(first) = agents.clone().next() else {
            self.scope = None;
            return false;
        };
        if self
            .scope
            .as_ref()
            .is_none_or(|id| !id.is_empty() && !agents.clone().any(|s| s.id == *id))
        {
            self.scope = Some(first.id.clone());
        }
        let scope = self.scope.as_deref().unwrap();
        let theme = ui.theme();
        let mut chosen = None;
        let marked = |id: &str| {
            if id.is_empty() {
                !self.task.trim().is_empty()
            } else {
                self.supplements
                    .get(id)
                    .is_some_and(|v| !v.trim().is_empty())
            }
        };
        let count = agents.clone().count();
        let choices = agents.clone().map(Some).chain(std::iter::once(None));
        let narrow = ui.available_width() < (count + 1) as f32 * 112. * theme.text_scale;
        if narrow {
            let labels: Vec<_> = choices
                .map(|s| {
                    let id = s.map_or("", |s| s.id.as_str());
                    (
                        id,
                        format!(
                            "{}{}",
                            s.map_or(assets::t("workflow.everyAgent"), |step| step.title.as_str()),
                            if marked(id) { "  •" } else { "" }
                        ),
                    )
                })
                .collect();
            let options: Vec<_> = labels.iter().map(|(id, s)| (*id, s.as_str())).collect();
            let mut current = scope;
            if ui
                .select(&mut current, &options)
                .w_fill()
                .small()
                .disabled(pending)
                .aria_label(assets::t("workflow.onlyTo"))
                .changed()
            {
                chosen = Some(current.to_owned());
            }
        } else {
            ui.row()
                .w_fill()
                .gap(5)
                .items_center()
                .disabled(pending)
                .children(|ui| {
                    for s in choices {
                        let id = s.map_or("", |s| s.id.as_str());
                        let selected = id == scope;
                        let name = s.map_or(assets::t("workflow.everyAgent"), |s| s.title.as_str());
                        ui.column().w_fill().children(|ui| {
                            let response = ui.key(id, |ui| {
                                ui.action_row(name, None, |ui, r| {
                                    let bg = if selected {
                                        theme.accent.alpha(0.10)
                                    } else if r.hovered() || r.focused() {
                                        theme.muted
                                    } else {
                                        theme.background
                                    };
                                    ui.row()
                                        .w_fill()
                                        .h(32)
                                        .rounded(9)
                                        .bg(bg)
                                        .px(8)
                                        .gap(6)
                                        .items_center()
                                        .children(|ui| {
                                            if let Some(s) = s {
                                                canvas::sized_mark(ui, s.agent_id.as_deref(), 17.);
                                            } else {
                                                ui.image(&assets::icon(ui, "layers", false))
                                                    .size(14, 14);
                                            }
                                            ui.text(name)
                                                .text_size(12.5)
                                                .text_color(if selected {
                                                    theme.accent
                                                } else {
                                                    theme.foreground
                                                })
                                                .w_fill()
                                                .truncate();
                                            if marked(id) {
                                                ui.column()
                                                    .size(6, 6)
                                                    .rounded_full()
                                                    .bg(theme.accent)
                                                    .children(|_| {});
                                            }
                                        });
                                })
                            });
                            if marked(id) {
                                ui.tooltip(
                                    &response,
                                    format_args!(
                                        "{} · {}",
                                        name,
                                        assets::t("workflow.supplemented")
                                    ),
                                );
                            } else {
                                ui.tooltip(&response, name);
                            }
                            if response.clicked() {
                                chosen = Some(id.to_owned());
                            }
                        });
                    }
                });
        }
        if let Some(id) = chosen
            && id != scope
        {
            self.scope = Some(id);
            self.focus_run = true;
            self.run_field = None;
            ui.request_repaint();
        }
        let scope = self.scope.as_deref().unwrap();
        let enter = self.run_field.as_ref().is_some_and(|f| ui.is_focused(f))
            && !ui.has_overlay()
            && !ui.input().shift
            && ui.input().preedit.is_empty()
            && ui.take_key(cpui::Key::Enter);
        let draft = if scope.is_empty() {
            &mut self.task
        } else {
            if !self.supplements.contains_key(scope) {
                self.supplements.insert(scope.to_owned(), String::new());
            }
            self.supplements.get_mut(scope).unwrap()
        };
        let label = assets::t("workflow.runTask");
        let field = ui.key(("step-task", scope), |ui| {
            ui.textarea(draft)
                .aria_label(label)
                .placeholder(label)
                .multiline(if compact { 1 } else { 2 })
                .max_rows(if compact { 3 } else { 6 })
                .unframed()
                .w_fill()
                .disabled(pending)
                .response()
        });
        if std::mem::take(&mut self.focus_run) {
            ui.focus(&field);
        }
        self.run_field = Some(field);
        enter
    }
}

#[test]
fn only_a_host_confirmed_magpie_grant_is_called_full_access() {
    assert_eq!(magpie_access_label(Some(true)), "team.fullAccess");
    assert_eq!(magpie_access_label(Some(false)), "team.workspaceAccess");
    assert_eq!(magpie_access_label(None), "team.unverifiedAccess");
}
