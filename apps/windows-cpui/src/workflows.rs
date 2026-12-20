//! Workflows on the desktop: a sidebar section with runs grouped by what they need, a run page
//! with the canvas, attention actions and a run bar, and the template editor in `editor`.
//! Step sessions reuse the child timeline inside a resizable modal.

mod canvas;
mod editor;
mod session;

use std::{collections::BTreeMap, sync::Arc};

use arco_proto::rpc::{
    WorkflowRemedy, WorkflowRun, WorkflowRunStatus, WorkflowStepStatus, WorkflowTemplate,
};
use cpui::Ui;
use serde_json::{Value, json};

use crate::{Conversation, application::Pending, assets};
use canvas::{Canvas, Hit};
pub(crate) use editor::Editor;

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Page {
    List,
    Run(String),
    /// A saved template's id, or an unsaved new one.
    Template(Option<String>),
}

#[derive(Default)]
pub(crate) struct State {
    #[cfg(test)]
    pub(crate) hide_entry: bool,
    pub(crate) page: Option<Page>,
    pub(crate) runs: BTreeMap<String, Arc<WorkflowRun>>,
    sidebar: Option<[Vec<(String, usize)>; 3]>,
    expanded: Option<String>,
    before: Option<String>,
    revision: u64,
    notes: BTreeMap<String, String>,
    pub(crate) templates: Vec<WorkflowTemplate>,
    loading: bool,
    loaded: bool,
    selected: Option<String>,
    show_recent: bool,
    pub(crate) editor: Option<Editor>,
    pub(crate) popup: Option<Box<session::Popup>>,
}

pub enum Request {
    Templates,
    Runs,
    Run,
    Limit(String, String),
    Started(u64),
    Interrupted {
        thread: String,
        text: String,
    },
    Deleted(String),
    Saved {
        revision: u64,
        draft: Box<WorkflowTemplate>,
        start: Option<Value>,
    },
    Options(String),
}

/// What a page asks for after drawing, applied once the frame's borrows end.
enum Act {
    Rpc(&'static str, Value),
    Open(Page),
    More,
    OpenStep(String),
    Expand(Option<String>),
    SetLimit(String, String, u32),
}

impl Conversation {
    pub(crate) fn open_workflows(&mut self, page: Page) {
        self.panel_picker = false;
        #[cfg(windows)]
        {
            self.return_local();
            self.collapse_browser();
        }
        self.product.workflows.popup = None;
        if self.child.visible() {
            self.close_child();
        }
        self.product.settings_page = None;
        let state = &mut self.product.workflows;
        state.revision += 1;
        state.editor = None;
        state.notes.clear();
        state.selected = None;
        if let Page::Template(id) = &page {
            let template = id
                .as_ref()
                .and_then(|id| state.templates.iter().find(|t| &t.id == id).cloned());
            state.editor = Some(Editor::new(template));
        }
        state.page = Some(page);
        self.load_workflows();
    }

    pub(crate) fn workflows_open(&self) -> bool {
        self.product.workflows.page.is_some() && self.product.settings_page.is_none()
    }

    pub(crate) fn load_workflows(&mut self) {
        let state = &self.product.workflows;
        if state.loading || state.loaded || !self.product.connected {
            return;
        }
        self.product.workflows.loading = true;
        self.rpc(
            "workflows.templates",
            json!({}),
            Pending::Workflow(Request::Templates),
        );
        self.fetch_runs(None);
    }

    fn fetch_runs(&mut self, before: Option<String>) {
        self.product.workflows.loading = true;
        self.rpc(
            "workflows.list",
            json!({"includeArchived":true,"limit":20,"beforeId":before}),
            Pending::Workflow(Request::Runs),
        );
    }

    /// A new transport drops replies to earlier reads, so the sidebar reads runs again.
    pub(crate) fn workflows_connected(&mut self) {
        let state = &mut self.product.workflows;
        let refresh = state.loaded || state.loading || state.page.is_some();
        state.loading = false;
        state.loaded = false;
        if refresh {
            self.load_workflows();
        }
    }

    /// After a resync the core may have runs this client never saw.
    pub(crate) fn reload_workflows(&mut self) {
        let state = &mut self.product.workflows;
        if state.loaded {
            state.loaded = false;
            self.load_workflows();
        }
    }

    pub(crate) fn workflow_updated(&mut self, run: WorkflowRun) {
        let runs = &mut self.product.workflows.runs;
        if runs
            .get(&run.id)
            .is_some_and(|old| old.updated_at >= run.updated_at)
        {
            return;
        }
        if matches!(&self.product.workflows.page, Some(Page::Run(id)) if *id == run.id) {
            self.product.workflows.notes.retain(|id, _| {
                run.steps
                    .iter()
                    .any(|s| s.step_id == *id && s.status == WorkflowStepStatus::AwaitingDecision)
                    || run
                        .attention
                        .iter()
                        .any(|a| a.step_id == *id && a.remedy == WorkflowRemedy::Decide)
            });
        }
        runs.insert(run.id.clone(), Arc::new(run));
        self.product.workflows.sidebar = None;
    }

    pub(crate) fn workflow_failed(&mut self, request: &Request) {
        let state = &mut self.product.workflows;
        match request {
            Request::Saved { .. } if self.product.connected => {
                self.rpc(
                    "workflows.templates",
                    json!({}),
                    Pending::Workflow(Request::Templates),
                );
            }
            Request::Runs | Request::Templates => {
                state.loading = false;
                state.loaded = false;
            }
            Request::Options(agent) => {
                if let Some(editor) = state.editor.as_mut() {
                    editor.options_loaded(agent.clone(), &Value::Null);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn workflow_reply(&mut self, request: Request, value: Value) {
        let state = &mut self.product.workflows;
        match request {
            Request::Interrupted { thread, text } => {
                self.product.pending_sends.remove(&thread);
                if self.product.connected && self.drafts.get(&thread) == Some(&text) {
                    self.send_workflow_text(thread, text, "queue");
                }
            }
            Request::Templates => {
                state.templates =
                    serde_json::from_value(value["templates"].clone()).unwrap_or_default();
            }
            Request::Runs => {
                state.loading = false;
                state.loaded = true;
                if let Ok(page) =
                    serde_json::from_value::<arco_proto::rpc::WorkflowRunsResult>(value)
                {
                    state.before = page.next_before;
                    for run in page.runs {
                        self.workflow_updated(run);
                    }
                }
            }
            Request::Run | Request::Started(_) | Request::Limit(..) => {
                if let Ok(reply) =
                    serde_json::from_value::<arco_proto::rpc::WorkflowRunResult>(value)
                {
                    let id = reply.run.id.clone();
                    let open = matches!(request,Request::Started(revision) if revision==state.revision && matches!(state.page,Some(Page::Template(_))));
                    self.workflow_updated(reply.run);
                    if open {
                        self.open_workflows(Page::Run(id));
                    }
                }
            }
            Request::Deleted(id) => state.templates.retain(|t| t.id != id),
            Request::Saved {
                revision,
                draft,
                start,
            } => {
                let Ok(reply) =
                    serde_json::from_value::<arco_proto::rpc::WorkflowTemplateParams>(value)
                else {
                    return;
                };
                let template = reply.template;
                if state
                    .templates
                    .iter()
                    .any(|t| t.id == template.id && t.updated_at > template.updated_at)
                {
                    return;
                }
                state.templates.retain(|t| t.id != template.id);
                state.templates.insert(0, template.clone());
                if state.revision != revision || !matches!(state.page, Some(Page::Template(_))) {
                    return;
                }
                if let Some(editor) = state.editor.as_mut() {
                    if editor.saved(&draft, &template)
                        && let Some(mut params) = start
                    {
                        params["templateUpdatedAt"] = json!(template.updated_at);
                        self.rpc(
                            "workflows.start",
                            params,
                            Pending::Workflow(Request::Started(revision)),
                        );
                    }
                }
            }
            Request::Options(agent) => {
                if let Some(editor) = state.editor.as_mut() {
                    editor.options_loaded(agent, &value);
                }
            }
        }
    }

    /// Counts change only on run updates. A collapsed run never walks its steps on a frame.
    pub(crate) fn workflow_sidebar(&mut self, ui: &mut Ui<'_>, hover: cpui::Color) {
        #[cfg(test)]
        if self.product.workflows.hide_entry {
            return;
        }
        let active = self.workflows_open();
        let state = &mut self.product.workflows;
        let groups = state.sidebar.get_or_insert_with(|| {
            let mut groups: [Vec<(String, usize)>; 3] = Default::default();
            for run in state.runs.values().filter(|r| !r.archived) {
                let index = match run.status {
                    WorkflowRunStatus::NeedsAttention => 0,
                    WorkflowRunStatus::Running => 1,
                    _ => 2,
                };
                groups[index].push((run.id.clone(), completed(run)));
            }
            for ids in &mut groups {
                ids.sort_unstable_by_key(|(id, _)| std::cmp::Reverse(state.runs[id].updated_at));
            }
            groups
        });
        let runs = &state.runs;
        let open_run = match &state.page {
            Some(Page::Run(id)) if self.product.settings_page.is_none() => Some(id.as_str()),
            _ => None,
        };
        let show_recent = state.show_recent;
        let mut acts = Vec::new();
        let theme = ui.theme();
        ui.column().w_fill().px(8).pb(6).gap(1).children(|ui| {
            let label = assets::t("workflow.sidebar");
            let ink = if active {
                theme.accent
            } else {
                theme.foreground
            };
            ui.row()
                .w_fill()
                .h(34)
                .items_center()
                .gap(2)
                .children(|ui| {
                    if ui
                        .action_row(label, Some(active), |ui, r| {
                            let fill = if active {
                                theme.accent.alpha(0.10)
                            } else if r.hovered() {
                                hover
                            } else {
                                hover.alpha(0.)
                            };
                            ui.row()
                                .w_fill()
                                .h(32)
                                .px(10)
                                .gap(9)
                                .items_center()
                                .rounded(8)
                                .bg(fill)
                                .children(|ui| {
                                    let icon =
                                        assets::icon_color_at(ui, "git-fork", false, ink, 16.);
                                    ui.image(&icon).size(16, 16);
                                    ui.text(label)
                                        .text_size(13.)
                                        .font_medium()
                                        .text_color(ink)
                                        .truncate()
                                        .w_fill();
                                });
                        })
                        .clicked()
                        && !matches!(state.page, Some(Page::List))
                    {
                        acts.push(Act::Open(Page::List));
                    }
                    if !matches!(state.page, Some(Page::Template(_)))
                        && assets::button(ui, "plus", assets::t("workflow.newTemplate"))
                    {
                        acts.push(Act::Open(Page::Template(None)));
                    }
                });
            if groups.iter().all(Vec::is_empty) {
                return;
            }
            let room = (ui.window_size().1 * 0.32).min(310.);
            ui.scroll().w_fill().max_h(room).gap(1).children(|ui| {
                for (index, title) in [(0, "workflow.groupAttention"), (1, "workflow.groupRunning")]
                {
                    let group_runs = &groups[index];
                    if group_runs.is_empty() {
                        continue;
                    }
                    ui.row().px(8).children(|ui| {
                        ui.text(assets::t(title)).text_size(11.).muted();
                    });
                    for (id, done) in group_runs {
                        let run = &runs[id];
                        run_row(
                            ui,
                            run,
                            open_run == Some(run.id.as_str()),
                            hover,
                            Some((*done, state.expanded.as_ref() == Some(id))),
                            &mut acts,
                        );
                    }
                }
                if !groups[2].is_empty() {
                    let label = assets::t("workflow.groupRecent")
                        .replace("{n}", &groups[2].len().to_string());
                    if ui
                        .action_row(&label, None, |ui, _| {
                            ui.row().px(8).children(|ui| {
                                ui.text(&label).text_size(11.).muted();
                            });
                        })
                        .clicked()
                    {
                        state.show_recent = !show_recent;
                    }
                    if show_recent {
                        for (id, done) in groups[2].iter().take(5) {
                            let run = &runs[id];
                            run_row(
                                ui,
                                run,
                                open_run == Some(run.id.as_str()),
                                hover,
                                Some((*done, state.expanded.as_ref() == Some(id))),
                                &mut acts,
                            );
                        }
                    }
                }
            });
        });
        self.apply_workflow_acts(acts);
    }

    /// The main area while a workflow page is open.
    pub(crate) fn workflow_ui(&mut self, ui: &mut Ui<'_>) {
        let mut theme = ui.theme();
        if theme.is_dark() {
            theme.surface = theme.surface.mix(theme.foreground, 0.065);
            theme.background = theme.surface.mix(theme.foreground, 0.025);
        }
        ui.with_theme(theme, |ui| match self.product.workflows.page.clone() {
            Some(Page::Run(id)) => self.run_page(ui, &id),
            Some(Page::Template(_)) => self.template_page(ui),
            _ => self.list_page(ui),
        });
    }

    fn list_page(&mut self, ui: &mut Ui<'_>) {
        let mut acts = Vec::new();
        let templates = &self.product.workflows.templates;
        let theme = ui.theme();
        // Keep the creation action clear of the native caption even in a
        // narrow split. A first visit needs no empty list or history chrome.
        ui.row().w_fill().h(48).drag_window().children(|_| {});
        let empty = templates.is_empty() && self.product.workflows.runs.is_empty();
        if empty {
            ui.column().fill().center().px(20).children(|ui| {
                ui.column()
                    .w_fill()
                    .max_w(420)
                    .items_center()
                    .gap(14)
                    .children(|ui| {
                        ui.row().items_center().gap(9).pb(6).children(|ui| {
                            for (i, (name, color)) in [
                                ("list-todo", theme.accent),
                                ("bot", theme.accent),
                                ("circle-check", theme.success),
                            ]
                            .into_iter()
                            .enumerate()
                            {
                                if i > 0 {
                                    let arrow = assets::icon_color_at(
                                        ui,
                                        "arrow-right",
                                        false,
                                        theme.muted_foreground.alpha(0.55),
                                        14.,
                                    );
                                    ui.image(&arrow).size(14, 14);
                                }
                                ui.column()
                                    .w(44)
                                    .h(44)
                                    .rounded(13)
                                    .bg(color.alpha(0.09))
                                    .center()
                                    .children(|ui| {
                                        let icon =
                                            assets::icon_color_at(ui, name, false, color, 22.);
                                        ui.image(&icon).size(22, 22);
                                    });
                            }
                        });
                        ui.text(assets::t("workflow.welcome"))
                            .font_semibold()
                            .text_size(21.)
                            .text_align(cpui::Align::Center)
                            .w_fill();
                        ui.text(assets::t("workflow.intro"))
                            .text_size(13.)
                            .line_height(21.)
                            .muted()
                            .text_align(cpui::Align::Center)
                            .w_fill();
                        if new_button(ui) {
                            acts.push(Act::Open(Page::Template(None)));
                        }
                    });
            });
            self.apply_workflow_acts(acts);
            return;
        }
        ui.scroll().fill().children(|ui| {
            ui.column().w_fill().items_center().children(|ui| {
                ui.column()
                    .w_fill()
                    .max_w(760)
                    .px(24)
                    .pb(32)
                    .gap(12)
                    .children(|ui| {
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text(assets::t("workflow.templates"))
                                .text_size(20.)
                                .font_semibold()
                                .w_fill()
                                .truncate();
                            if new_button(ui) {
                                acts.push(Act::Open(Page::Template(None)));
                            }
                        });
                        for template in templates {
                            ui.row()
                                .w_fill()
                                .p(12)
                                .gap(8)
                                .items_center()
                                .rounded(12)
                                .border(1, theme.border)
                                .children(|ui| {
                                    let steps = template
                                        .steps
                                        .iter()
                                        .map(|s| s.title.as_str())
                                        .collect::<Vec<_>>()
                                        .join(" → ");
                                    if ui
                                        .action_row(&template.name, None, |ui, _| {
                                            ui.column().w_fill().gap(2).children(|ui| {
                                                ui.text(&template.name)
                                                    .font_medium()
                                                    .truncate()
                                                    .w_fill();
                                                ui.text(&steps)
                                                    .text_size(12.)
                                                    .muted()
                                                    .truncate()
                                                    .w_fill();
                                            });
                                        })
                                        .clicked()
                                    {
                                        acts.push(Act::Open(Page::Template(Some(
                                            template.id.clone(),
                                        ))));
                                    }
                                    if assets::button(
                                        ui,
                                        "trash-2",
                                        assets::t("workflow.deleteTemplate"),
                                    ) {
                                        acts.push(Act::Rpc(
                                            "workflows.deleteTemplate",
                                            json!({"templateId": template.id}),
                                        ));
                                    }
                                });
                        }
                        if !self.product.workflows.runs.is_empty() {
                            ui.text(assets::t("git.history")).font_semibold();
                            for run in self.product.workflows.runs.values().rev() {
                                ui.row().w_fill().gap(6).children(|ui| {
                                    if run.archived {
                                        ui.text(assets::t("sidebar.archived")).muted();
                                    }
                                    run_row(ui, run, false, theme.muted, None, &mut acts);
                                });
                                ui.text(&run.cwd).muted().text_size(11.).truncate().w_fill();
                            }
                        }
                        if self.product.workflows.before.is_some()
                            && ui
                                .button(assets::t("files.more"))
                                .disabled(self.product.workflows.loading)
                                .clicked()
                        {
                            acts.push(Act::More);
                        }
                    });
            });
        });
        self.apply_workflow_acts(acts);
    }

    fn run_page(&mut self, ui: &mut Ui<'_>, id: &str) {
        let Some(run) = self.product.workflows.runs.get(id).cloned() else {
            ui.column().p(32).children(|ui| {
                ui.text(assets::t("workflow.missing")).muted();
            });
            return;
        };
        let selected = self.product.workflows.selected.clone();
        let mut acts = Vec::new();
        let mut notes = std::mem::take(&mut self.product.workflows.notes);
        let board = canvas::board(&ui.theme());
        ui.column().fill().bg(board).gap(0).children(|ui| {
            run_header(ui, &run, &mut acts);
            ui.column().w_fill().h_fill().children(|ui| {
                run_canvas(
                    ui,
                    &run,
                    selected.as_deref(),
                    &mut acts,
                    &mut notes,
                    self.product.connected,
                )
            });
            run_bar(ui, &run, &mut acts);
        });
        self.product.workflows.notes = notes;
        self.apply_workflow_acts(acts);
    }

    fn apply_workflow_acts(&mut self, acts: Vec<Act>) {
        for act in acts {
            match act {
                Act::Rpc(method, params) => {
                    let request = if method == "workflows.deleteTemplate" {
                        Request::Deleted(params["templateId"].as_str().unwrap_or_default().into())
                    } else {
                        Request::Run
                    };
                    self.rpc(method, params, Pending::Workflow(request));
                }
                Act::SetLimit(run, step, limit) => {
                    let pending = self.product.pending.values().any(|p| {
                        matches!(p, Pending::Workflow(Request::Limit(r,s)) if *r == run && *s == step)
                    });
                    if self.product.connected && !pending {
                        self.rpc(
                            "workflows.setLimit",
                            json!({"runId":run,"stepId":step,"limit":limit}),
                            Pending::Workflow(Request::Limit(run, step)),
                        );
                    }
                }
                Act::More => self.fetch_runs(self.product.workflows.before.clone()),
                Act::Open(page) => self.open_workflows(page),
                Act::OpenStep(step) => self.open_step_session(step),
                Act::Expand(id) => self.product.workflows.expanded = id,
            }
        }
    }
}

fn new_button(ui: &mut Ui<'_>) -> bool {
    let plus = assets::icon_color_at(ui, "plus", false, ui.theme().accent_foreground, 16.);
    ui.button(assets::t("workflow.newTemplate"))
        .icon(&plus)
        .primary()
        .clicked()
}

fn completed(run: &WorkflowRun) -> usize {
    run.steps
        .iter()
        .filter(|s| s.status == WorkflowStepStatus::Done)
        .count()
}

fn run_row(
    ui: &mut Ui<'_>,
    run: &WorkflowRun,
    open: bool,
    hover: cpui::Color,
    tree: Option<(usize, bool)>,
    acts: &mut Vec<Act>,
) {
    let theme = ui.theme();
    let (done, expanded) = tree.unwrap_or_else(|| (completed(run), false));
    let dot = match run.status {
        WorkflowRunStatus::NeedsAttention => theme.warning,
        WorkflowRunStatus::Running => theme.accent,
        WorkflowRunStatus::Done => theme.success,
        WorkflowRunStatus::Stopped => theme.muted_foreground,
    };
    ui.row().w_fill().gap(0).items_center().children(|ui| {
        if tree.is_some()
            && assets::button(
                ui,
                if expanded {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                assets::t(if expanded {
                    "sidebar.hideChildren"
                } else {
                    "sidebar.showChildren"
                }),
            )
        {
            acts.push(Act::Expand((!expanded).then(|| run.id.clone())));
        }
        let clicked = ui
            .action_row(&run.template.name, None, |ui, response| {
                ui.row()
                    .w_fill()
                    .h(28)
                    .px(8)
                    .gap(8)
                    .items_center()
                    .rounded(6)
                    .bg(if open || response.hovered() {
                        hover
                    } else {
                        hover.alpha(0.)
                    })
                    .children(|ui| {
                        ui.canvas(8, 8)
                            .paint(|p| p.rounded(cpui::Rect::new(0., 0., 8., 8.), 4., dot));
                        ui.text(&run.template.name)
                            .text_size(13.)
                            .truncate()
                            .w_fill();
                        ui.text(format!("{done}/{}", run.steps.len()))
                            .text_size(11.)
                            .muted()
                            .tabular_nums(true);
                    });
            })
            .clicked();
        if clicked {
            acts.push(Act::Open(Page::Run(run.id.clone())));
        }
    });
    if !expanded {
        return;
    }
    for (i, step) in run.template.steps.iter().enumerate() {
        let status = run
            .steps
            .get(i)
            .filter(|s| s.step_id == step.id)
            .or_else(|| run.steps.iter().find(|s| s.step_id == step.id))
            .map_or(WorkflowStepStatus::Pending, |s| s.status);
        if ui
            .action_row(&step.title, None, |ui, _| {
                ui.row()
                    .w_fill()
                    .h(24)
                    .pl(28)
                    .pr(8)
                    .gap(6)
                    .items_center()
                    .children(|ui| {
                        let icon = step.agent_id.as_deref().unwrap_or("hand");
                        let image = assets::icon_color_at(
                            ui,
                            icon,
                            step.agent_id.is_some(),
                            theme.muted_foreground,
                            14.,
                        );
                        ui.image(&image).size(14, 14);
                        ui.text(&step.title)
                            .text_size(12.)
                            .muted()
                            .truncate()
                            .w_fill();
                        ui.text(assets::t(canvas::status_key(status)))
                            .text_size(11.)
                            .text_color(canvas::status_color(&theme, status));
                    });
            })
            .clicked()
        {
            if !open {
                acts.push(Act::Open(Page::Run(run.id.clone())));
            }
            acts.push(Act::OpenStep(step.id.clone()));
        }
    }
}

fn toolbar(ui: &mut Ui<'_>, body: impl FnOnce(&mut Ui<'_>)) {
    let mut theme = ui.theme();
    theme.radius_sm = 15.;
    theme.radius = 15.;
    theme.font_size = 13.;
    theme.font_size_sm = 12.;
    let narrow = ui.available_width() < crate::chrome::CAPTION_WIDTH + 620.;
    ui.row()
        .w_fill()
        .justify_center()
        .px(14)
        .pt(if narrow { 34. } else { 12. })
        .pb(8)
        .pr(if narrow {
            14.
        } else {
            crate::chrome::CAPTION_WIDTH + 10.
        })
        .drag_window()
        .children(|ui| {
            ui.row()
                .w_fill()
                .max_w(910)
                .h(46)
                .px(9)
                .gap(6)
                .items_center()
                .bg(theme.surface)
                .rounded_full()
                .border(1, theme.foreground.alpha(0.1))
                .shadow(12, 4, cpui::Color::hex(0).alpha(0.065))
                .children(|ui| ui.with_theme(theme, body));
        });
}

fn run_header(ui: &mut Ui<'_>, run: &WorkflowRun, acts: &mut Vec<Act>) {
    toolbar(ui, |ui| {
        if assets::button(ui, "arrow-left", assets::t("workflow.templates")) {
            acts.push(Act::Open(Page::List));
        }
        assets::arco_mark(ui, 22.);
        ui.row().max_w(260).children(|ui| {
            ui.text(&run.template.name)
                .text_size(13.)
                .font_semibold()
                .truncate();
        });
        let divider = ui.theme().border;
        ui.row().w(1).h(18).bg(divider).children(|_| {});
        ui.column().w_fill().gap(1).children(|ui| {
            if let Some(task) = &run.task {
                ui.text(task).text_size(12.).truncate().w_fill();
            }
            let context = ui
                .text(&run.cwd)
                .text_size(11.)
                .muted()
                .truncate()
                .w_fill()
                .response();
            ui.tooltip(&context, &run.cwd);
        });
        let label = if run.archived {
            assets::t("workflow.unarchive")
        } else {
            assets::t("workflow.archive")
        };
        if ui.button(label).ghost().small().clicked() {
            acts.push(Act::Rpc(
                "workflows.archive",
                json!({"runId": run.id, "archived": !run.archived}),
            ));
        }
    });
}

fn run_canvas(
    ui: &mut Ui<'_>,
    run: &WorkflowRun,
    selected: Option<&str>,
    acts: &mut Vec<Act>,
    notes: &mut BTreeMap<String, String>,
    connected: bool,
) {
    let mut hits = Vec::new();
    let canvas = Canvas {
        steps: &run.template.steps,
        run: Some(run),
        selected,
        editing: false,
        connected,
    };
    ui.scroll().both_axes().fill().children(|ui| {
        canvas.show(ui, &mut hits, None, |ui, step| {
            step_actions(ui, run, step, acts, notes)
        });
    });
    for hit in hits {
        match hit {
            Hit::Card(step) => acts.push(Act::OpenStep(step)),
            Hit::Limit(step, limit) => acts.push(Act::SetLimit(run.id.clone(), step, limit)),
            Hit::Edit(_) => {}
        }
    }
}

fn step_actions(
    ui: &mut Ui<'_>,
    run: &WorkflowRun,
    step: &str,
    acts: &mut Vec<Act>,
    notes: &mut BTreeMap<String, String>,
) {
    if matches!(
        run.status,
        WorkflowRunStatus::Stopped | WorkflowRunStatus::Done
    ) {
        return;
    }
    let attention = run.attention.iter().find(|a| a.step_id == step);
    let status = run
        .steps
        .iter()
        .find(|s| s.step_id == step)
        .map(|s| s.status);
    let deciding = status == Some(WorkflowStepStatus::AwaitingDecision)
        || attention.is_some_and(|a| a.remedy == WorkflowRemedy::Decide);
    let running = matches!(
        status,
        Some(
            WorkflowStepStatus::Running
                | WorkflowStepStatus::Queued
                | WorkflowStepStatus::AwaitingInput
        )
    );
    if attention.is_none() && !deciding && !running {
        return;
    }
    let theme = ui.theme();
    ui.column()
        .w_fill()
        .gap(4)
        .bg(theme.surface)
        .children(|ui| {
            if let Some(attention) = attention {
                ui.text(&attention.reason)
                    .text_size(11.)
                    .text_color(theme.danger)
                    .truncate()
                    .w_fill();
            }
            let allow_return = run.template.steps.iter().any(|s|s.id==step && !s.send_back.is_empty());
            if deciding && allow_return {
                ui.text_input(notes.entry(step.to_owned()).or_default()).placeholder(assets::t("review.add")).w_fill();
            }
            ui.row().w_fill().gap(6).children(|ui| {
                let params = json!({"runId": run.id, "stepId": step});
                if deciding {
                    if ui
                        .button(assets::t("workflow.approve"))
                        .primary()
                        .small()
                        .clicked()
                    {
                        acts.push(Act::Rpc(
                            "workflows.decide",
                            json!({"runId": run.id, "stepId": step, "decision": "approve"}),
                        ));
                    }
                    if allow_return && ui.button(assets::t("workflow.sendBack")).small().clicked() {
                        acts.push(Act::Rpc(
                            "workflows.decide",
                            json!({"runId":run.id,"stepId":step,"decision":"send_back","note":notes.get(step)}),
                        ));
                    }
                } else if attention.is_some() {
                    let label = if attention.is_some_and(|a| a.remedy == WorkflowRemedy::RaiseLimit)
                    {
                        assets::t("workflow.oneMore")
                    } else {
                        assets::t("workflow.continue")
                    };
                    let exhausted = attention.is_some_and(|a| a.remedy == WorkflowRemedy::RaiseLimit)
                        && run.steps.iter().any(|s| s.step_id == step && s.send_back_used >= arco_proto::rpc::MAX_SEND_BACK_LIMIT);
                    if !exhausted && ui.button(label).primary().small().clicked() {
                        acts.push(Act::Rpc("workflows.resume", params));
                    }
                } else if ui.button(assets::t("workflow.stopStep")).small().clicked() {
                    acts.push(Act::Rpc("workflows.stopStep", params));
                }
            });
        });
}

fn run_bar(ui: &mut Ui<'_>, run: &WorkflowRun, acts: &mut Vec<Act>) {
    let theme = ui.theme();
    let title = |id: &str| {
        run.template
            .steps
            .iter()
            .find(|s| s.id == id)
            .map_or(id.to_owned(), |s| s.title.clone())
    };
    let waiting = run.steps.iter().find(|s| {
        matches!(
            s.status,
            WorkflowStepStatus::AwaitingDecision | WorkflowStepStatus::AwaitingInput
        )
    });
    let (tone, text, locate) = if run.status == WorkflowRunStatus::Stopped {
        (
            theme.muted_foreground,
            assets::t("workflow.runStopped").to_owned(),
            None,
        )
    } else if run.status == WorkflowRunStatus::Done {
        let total: u32 = run.steps.iter().map(|s| s.send_back_used).sum();
        (
            theme.success,
            assets::t("workflow.runDone").replace("{n}", &total.to_string()),
            None,
        )
    } else if let Some(attention) = run.attention.first() {
        let text = assets::t("workflow.runStuck")
            .replace("{step}", &title(&attention.step_id))
            .replace("{reason}", &attention.reason);
        (theme.danger, text, Some(attention.step_id.clone()))
    } else if let Some(state) = waiting {
        let text = assets::t("workflow.runStuck")
            .replace("{step}", &title(&state.step_id))
            .replace("{reason}", assets::t(canvas::status_key(state.status)));
        (theme.warning, text, Some(state.step_id.clone()))
    } else {
        let active: Vec<String> = run
            .steps
            .iter()
            .filter(|s| {
                matches!(
                    s.status,
                    WorkflowStepStatus::Running | WorkflowStepStatus::Queued
                )
            })
            .map(|s| title(&s.step_id))
            .collect();
        (
            theme.accent,
            assets::t("workflow.runRunning").replace("{steps}", &active.join("、")),
            None,
        )
    };
    let live = matches!(
        run.status,
        WorkflowRunStatus::Running | WorkflowRunStatus::NeedsAttention
    );
    ui.row()
        .w_fill()
        .px(18)
        .py(10)
        .justify_center()
        .children(|ui| {
            ui.row()
                .w_fill()
                .max_w(800)
                .rounded_full()
                .bg(theme.surface)
                .border(1, theme.foreground.alpha(0.1))
                .shadow_md()
                .h(44)
                .px(14)
                .gap(8)
                .items_center()
                .children(|ui| {
                    ui.canvas(8, 8)
                        .paint(|p| p.rounded(cpui::Rect::new(0., 0., 8., 8.), 4., tone));
                    ui.text(&text).text_size(13.).muted().truncate().w_fill();
                    if let Some(step) = locate
                        && ui.button(assets::t("workflow.locate")).small().clicked()
                    {
                        acts.push(Act::OpenStep(step));
                    }
                    if live && ui.button(assets::t("workflow.stopRun")).small().clicked() {
                        acts.push(Act::Rpc("workflows.stop", json!({"runId": run.id})));
                    }
                });
        });
}
