//! Workflows on the desktop: a sidebar section with runs grouped by what they need, a run page
//! with the canvas, attention actions and a run bar, and the template editor in `editor`.
//! A run switches between its graph and a single inline step timeline.

mod canvas;
mod editor;
mod route;
mod session;
mod team_run;

use std::{collections::BTreeMap, sync::Arc};

use arco_proto::rpc::{
    ServerEvent, WorkflowRemedy, WorkflowRun, WorkflowRunStatus, WorkflowStep, WorkflowStepKind,
    WorkflowStepState, WorkflowStepStatus, WorkflowTemplate,
};
use cpui::Ui;
use serde_json::{Value, json};

use crate::{Conversation, application::Pending, assets, sidebar::grid};
pub(crate) use canvas::display_model;
use canvas::{Canvas, Hit};
pub(crate) use editor::Editor;

fn uses_team_route(run: &WorkflowRun) -> bool {
    run.team
        .as_ref()
        .is_some_and(|t| t.mode != arco_proto::rpc::WorkflowTeamMode::Custom)
}

pub(crate) fn access_option(option: &arco_proto::ConfigOption) -> bool {
    !option.choices.is_empty()
        && option.id != arco_proto::CHILD_SESSIONS_OPTION
        && !(option.id == "mode" && option.name == "Collaboration mode")
        && arco_agent_api::is_access_option(option)
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Page {
    List,
    Teams,
    Run(String),
    /// A saved template's id, or an unsaved new one.
    Template(Option<String>),
}

#[derive(Default, PartialEq, Eq)]
enum Load {
    #[default]
    Idle,
    Loading,
    Ready,
    Failed,
}

#[derive(Default)]
struct DecisionDraft {
    note: String,
    target: String,
}

/// Both the mailbox and the visible run can hold the same immutable event.
/// Localizing a legacy placeholder is the only reason to fork its contents.
#[derive(Clone)]
pub(crate) struct RunSnapshot(Arc<ServerEvent>);

impl std::ops::Deref for RunSnapshot {
    type Target = WorkflowRun;
    fn deref(&self) -> &Self::Target {
        let ServerEvent::WorkflowUpdated { run } = &*self.0 else {
            unreachable!()
        };
        run
    }
}

#[derive(Default)]
pub(crate) struct State {
    #[cfg(test)]
    pub(crate) hide_entry: bool,
    pub(crate) page: Option<Page>,
    pub(crate) runs: BTreeMap<String, RunSnapshot>,
    sidebar: Option<[Vec<(String, usize)>; 3]>,
    expanded: Option<String>,
    before: Option<String>,
    revision: u64,
    notes: BTreeMap<String, DecisionDraft>,
    pub(crate) templates: Vec<WorkflowTemplate>,
    templates_load: Load,
    runs_load: Load,
    selected: Option<String>,
    reveal_step: bool,
    show_recent: bool,
    pub(crate) editor: Option<Editor>,
    quick: Option<(u64, Box<Editor>)>,
    quick_drafts: std::collections::VecDeque<editor::LaunchDraft>,
    pub(crate) step_view: Option<Box<session::StepView>>,
    /// Generations of `workflows.previewTeam` requests, so a late answer changes nothing.
    team_generation: u64,
    /// Whether a team run shows its route map. Wide windows start with it open.
    team_map: Option<bool>,
    reviews: team_run::History,
}

pub enum Request {
    Templates,
    Runs,
    Run,
    Limit(String, String),
    Decision(String, String),
    Started(u64, Box<WorkflowTemplate>),
    StartedFromChat(u64),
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
    Options(u64),
    /// A team preview, by its request generation.
    TeamPreview(u64),
}

impl Request {
    fn writing_template(pending: &Pending) -> Option<&str> {
        match pending {
            Pending::Workflow(Self::Saved { draft, .. }) => Some(&draft.id),
            Pending::Workflow(Self::Deleted(id)) => Some(id),
            _ => None,
        }
    }
}

/// What a page asks for after drawing, applied once the frame's borrows end.
enum Act {
    Rpc(&'static str, Value),
    Open(Page),
    More,
    OpenStep(String),
    Expand(Option<String>),
    SetLimit(String, String, u32, Option<i64>),
    /// A new template that starts as a team.
    NewTeam,
    LaunchTeam(String),
}

impl Conversation {
    pub(crate) fn open_workflows(&mut self, page: Page) {
        self.product.usage_board.open = false;
        self.panel_picker = false;
        #[cfg(windows)]
        {
            self.return_local();
            self.collapse_browser();
        }
        self.product.workflows.step_view = None;
        if self.child.visible() {
            self.close_child();
        }
        self.product.settings_page = None;
        let state = &mut self.product.workflows;
        if state.editor.is_some() {
            self.product
                .pending
                .retain(|_, p| !matches!(p, Pending::Workflow(Request::Options(_))));
        }
        state.revision += 1;
        state.editor = None;
        state.quick = None;
        state.notes.clear();
        state.reviews = Default::default();
        state.selected = None;
        state.reveal_step = false;
        if let Page::Template(id) = &page {
            let template = id
                .as_ref()
                .and_then(|id| state.templates.iter().find(|t| &t.id == id).cloned());
            state.editor = Some(Editor::new(template));
        }
        let first = if let Page::Run(id) = &page {
            state
                .runs
                .get(id)
                .and_then(|run| session::landing_step(run))
                .map(str::to_owned)
        } else {
            None
        };
        state.page = Some(page);
        if let Some(id) = first {
            self.open_step_session(id);
            if let Some(view) = self.product.workflows.step_view.as_mut() {
                view.follow = true;
            }
        }
        self.load_workflows();
    }

    pub(crate) fn workflows_open(&self) -> bool {
        self.product.workflows.page.is_some() && self.product.settings_page.is_none()
    }

    pub(crate) fn load_workflows(&mut self) {
        if !self.product.connected {
            return;
        }
        if matches!(
            self.product.workflows.templates_load,
            Load::Idle | Load::Failed
        ) {
            self.fetch_templates();
        }
        if matches!(self.product.workflows.runs_load, Load::Idle | Load::Failed) {
            self.fetch_runs(self.product.workflows.before.clone());
        }
    }

    fn fetch_templates(&mut self) {
        // A list read started before a save or deletion can still be on its way.
        self.product
            .pending
            .retain(|_, p| !matches!(p, Pending::Workflow(Request::Templates)));
        self.product.workflows.templates_load = Load::Loading;
        self.rpc(
            "workflows.templates",
            json!({}),
            Pending::Workflow(Request::Templates),
        );
    }

    fn fetch_runs(&mut self, before: Option<String>) {
        self.product.workflows.runs_load = Load::Loading;
        self.rpc(
            "workflows.list",
            json!({"includeArchived":true,"limit":20,"beforeId":before}),
            Pending::Workflow(Request::Runs),
        );
    }

    /// A new transport drops replies to earlier reads, so the sidebar reads runs again.
    pub(crate) fn workflows_connected(&mut self) {
        self.product
            .pending
            .retain(|_, p| !matches!(p, Pending::Workflow(Request::Options(_))));
        let state = &mut self.product.workflows;
        for editor in state
            .editor
            .iter_mut()
            .chain(state.quick.iter_mut().map(|(_, e)| &mut **e))
        {
            editor.reset_options();
            editor.launch_refused();
        }
        self.reload_workflows();
    }

    /// After a resync the core may have runs this client never saw.
    pub(crate) fn reload_workflows(&mut self) {
        let state = &mut self.product.workflows;
        if !self.product.connected || (state.runs_load == Load::Idle && state.page.is_none()) {
            return;
        }
        // A late page must not replace the cursor of the new first page.
        self.product
            .pending
            .retain(|_, p| !matches!(p, Pending::Workflow(Request::Runs)));
        state.before = None;
        self.fetch_templates();
        self.fetch_runs(None);
    }

    pub(crate) fn workflow_updated(&mut self, run: WorkflowRun) {
        self.workflow_event(Arc::new(ServerEvent::WorkflowUpdated { run }));
    }

    pub(crate) fn workflow_event(&mut self, event: Arc<ServerEvent>) {
        let ServerEvent::WorkflowUpdated { run } = &*event else {
            return;
        };
        let runs = &mut self.product.workflows.runs;
        if runs
            .get(&run.id)
            .is_some_and(|old| old.updated_at >= run.updated_at)
        {
            return;
        }
        if matches!(&self.product.workflows.page, Some(Page::Run(id)) if *id == run.id) {
            self.product.workflows.notes.retain(|id, _| {
                // An in-progress extra assignment survives other specialists finishing.
                if matches!(
                    id.as_str(),
                    arco_proto::rpc::TEAM_AUTHOR | arco_proto::rpc::TEAM_SYNTHESIS
                ) && run
                    .team
                    .as_ref()
                    .and_then(|t| t.policy.as_ref())
                    .is_some_and(|p| p.route == arco_proto::rpc::TeamRoute::Delegate)
                    && run
                        .steps
                        .iter()
                        .any(|s| s.step_id == *id && s.status == WorkflowStepStatus::Pending)
                    && runs
                        .get(&run.id)
                        .is_some_and(|old| old.steps.len() == run.steps.len())
                {
                    return true;
                }
                run.steps
                    .iter()
                    .any(|s| s.step_id == *id && s.status == WorkflowStepStatus::AwaitingDecision)
                    || run
                        .attention
                        .iter()
                        .any(|a| a.step_id == *id && a.remedy == WorkflowRemedy::Decide)
            });
        }
        let next = if matches!(&self.product.workflows.page,Some(Page::Run(id)) if *id==run.id)
            && self
                .product
                .workflows
                .step_view
                .as_ref()
                .is_some_and(|v| v.follow)
            && self
                .product
                .workflows
                .selected
                .as_deref()
                .is_some_and(|id| {
                    run.steps.iter().find(|s| s.step_id == id).is_some_and(|s| {
                        matches!(
                            s.status,
                            WorkflowStepStatus::Done | WorkflowStepStatus::AwaitingFix
                        ) && s.thread_id.as_deref().is_none_or(|t| {
                            self.child.id == t
                                && !self.product.pending_sends.contains(t)
                                && !self.drafts.contains_key(t)
                        })
                    })
                }) {
            session::landing_step(run).map(str::to_owned)
        } else {
            None
        };
        // Older templates can still carry the editor placeholder after a
        // role change. Localize only the display snapshot, never the store.
        let lang = assets::language(&self.product.prefs);
        let locale = &assets::product()["locales"][lang];
        let mut snapshot = RunSnapshot(event);
        for index in 0..snapshot.template.steps.len() {
            if let Some(key) = placeholder(&snapshot.template.steps[index].title) {
                let ServerEvent::WorkflowUpdated { run } = Arc::make_mut(&mut snapshot.0) else {
                    unreachable!()
                };
                let step = &mut run.template.steps[index];
                let label = |k: &'static str| locale[k].as_str().unwrap_or_else(|| assets::t(k));
                step.title = if step.kind == arco_proto::rpc::WorkflowStepKind::Human {
                    label("workflow.approval").into()
                } else {
                    let role = if key == "workflow.parallelStep" {
                        "workflow.branch"
                    } else {
                        "workflow.agentStep"
                    };
                    format!("{} {}", label(role), index + 1)
                };
            }
        }
        runs.insert(snapshot.id.clone(), snapshot);
        self.product.workflows.sidebar = None;
        if let Some(id) = next {
            self.open_step_session(id);
            if let Some(view) = self.product.workflows.step_view.as_mut() {
                view.follow = true;
            }
        }
    }

    pub(crate) fn workflow_failed(&mut self, request: &Request) {
        let state = &mut self.product.workflows;
        match request {
            Request::Saved { .. } if self.product.connected => self.fetch_templates(),
            Request::Runs => state.runs_load = Load::Failed,
            Request::Templates => state.templates_load = Load::Failed,
            // The host refused a team launch, as when an agent's access changed since the
            // preview: check again, and the user confirms what holds now.
            Request::Started(revision, _) if *revision == state.revision => {
                if let Some(editor) = state.editor.as_mut() {
                    editor.launch_refused();
                }
            }
            Request::StartedFromChat(view) => {
                if let Some((owner, editor)) = state.quick.as_mut()
                    && *owner == *view
                {
                    editor.launch_refused();
                }
                if self.product.connected {
                    self.fetch_templates();
                }
            }
            Request::Options(generation) => {
                if let Some(editor) = state.editor.as_mut() {
                    editor.options_reply(*generation, &Value::Null);
                }
                if let Some((_, editor)) = state.quick.as_mut() {
                    editor.options_reply(*generation, &Value::Null);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn workflow_reply(&mut self, request: Request, value: Value) {
        if matches!(request, Request::Saved { .. } | Request::Deleted(_))
            && self.product.workflows.templates_load == Load::Loading
            && self.product.connected
        {
            self.fetch_templates();
        }
        let state = &mut self.product.workflows;
        match request {
            Request::Interrupted { thread, text } => {
                self.product.pending_sends.remove(&thread);
                if self.product.connected && self.drafts.get(&thread) == Some(&text) {
                    self.send_workflow_text(thread, text, "queue");
                }
            }
            Request::Templates => {
                if let Ok(reply) =
                    serde_json::from_value::<arco_proto::rpc::WorkflowTemplatesResult>(value)
                {
                    state.templates = reply.templates;
                    self.product.completions.workflow_choices_changed();
                    state.templates_load = Load::Ready;
                } else {
                    state.templates_load = Load::Failed;
                }
            }
            Request::Runs => {
                if let Ok(page) =
                    serde_json::from_value::<arco_proto::rpc::WorkflowRunsResult>(value)
                {
                    state.runs_load = Load::Ready;
                    // An open run can be older than the entire first page after a resync.
                    let older = match &state.page {
                        Some(Page::Run(id))
                            if state.before.is_none()
                                && page.next_before.as_ref().is_some_and(|before| id < before) =>
                        {
                            Some(id.clone())
                        }
                        _ => None,
                    };
                    state.before = page.next_before;
                    for run in page.runs {
                        self.workflow_updated(run);
                    }
                    if let Some(id) = older {
                        self.rpc(
                            "workflows.get",
                            json!({"runId":id}),
                            Pending::Workflow(Request::Run),
                        );
                    }
                } else {
                    state.runs_load = Load::Failed;
                }
            }
            Request::Run
            | Request::Started(..)
            | Request::StartedFromChat(_)
            | Request::Decision(..)
            | Request::Limit(..) => {
                if let Ok(reply) =
                    serde_json::from_value::<arco_proto::rpc::WorkflowRunResult>(value)
                {
                    let id = reply.run.id.clone();
                    let open = self.product.settings_page.is_none()
                        && match request {
                            Request::Started(revision, draft) => {
                                revision == state.revision
                                    && matches!(state.page, Some(Page::Template(_)))
                                    && state
                                        .editor
                                        .as_ref()
                                        .is_some_and(|e| e.launched(&reply.run.template, &draft))
                            }
                            Request::StartedFromChat(view) => {
                                view == self.view
                                    && (self.product.new_thread_open || !self.selected.is_empty())
                                    && state
                                        .quick
                                        .as_ref()
                                        .is_some_and(|(owner, _)| *owner == view)
                                    && state.page.is_none()
                            }
                            _ => false,
                        };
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
                let unchanged = state.revision == revision
                    && matches!(state.page, Some(Page::Template(_)))
                    && state
                        .editor
                        .as_mut()
                        .is_some_and(|editor| editor.saved(&draft, &template));
                let updated_at = template.updated_at;
                state.templates.retain(|t| t.id != template.id);
                state.templates.insert(0, template);
                if unchanged
                    && self.product.connected
                    && let Some(mut params) = start
                {
                    params["templateUpdatedAt"] = json!(updated_at);
                    let submitted = Box::new(state.templates[0].clone());
                    self.rpc(
                        "workflows.start",
                        params,
                        Pending::Workflow(Request::Started(revision, submitted)),
                    );
                }
            }
            Request::Options(generation) => {
                if let Some(editor) = state.editor.as_mut() {
                    editor.options_reply(generation, &value);
                }
                if let Some((_, editor)) = state.quick.as_mut() {
                    editor.options_reply(generation, &value);
                }
            }
            Request::TeamPreview(generation) => {
                let reply = serde_json::from_value::<arco_proto::rpc::WorkflowTeamPreview>(value)
                    .map_err(|e| (e.to_string(), false));
                for editor in state
                    .editor
                    .iter_mut()
                    .chain(state.quick.iter_mut().map(|(_, e)| &mut **e))
                {
                    if editor.team_generation == generation {
                        editor.team_preview(generation, reply);
                        break;
                    }
                }
            }
        }
    }

    /// A failed preview fails closed. An older host without the method needs an upgrade; it
    /// never gets an ordinary start instead.
    pub(crate) fn team_preview_failed(&mut self, generation: u64, message: &str) {
        let upgrade =
            message.starts_with("Unknown workflow method") || message.starts_with("Unknown RPC");
        let state = &mut self.product.workflows;
        for editor in state
            .editor
            .iter_mut()
            .chain(state.quick.iter_mut().map(|(_, e)| &mut **e))
        {
            editor.team_preview(generation, Err((message.to_owned(), upgrade)));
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
        let in_team = match state.page.as_ref() {
            Some(Page::Teams) => true,
            Some(Page::Template(_)) => state.editor.as_ref().is_some_and(Editor::is_team),
            Some(Page::Run(id)) => state.runs.get(id).is_some_and(|r| r.team.is_some()),
            _ => false,
        };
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
        let column = ui.column().w_fill().px(grid::EDGE).pb(4).gap(1);
        column.children(|ui| {
            for (team_page, label, icon, create) in [
                (true, assets::t("team.hub"), "layers", "team.newTeam"),
                (
                    false,
                    assets::t("workflow.sidebar"),
                    "git-fork",
                    "workflow.newTemplate",
                ),
            ] {
                let page = if team_page { Page::Teams } else { Page::List };
                let selected = active && team_page == in_team;
                ui.key(label, |ui| {
                    ui.row()
                        .w_fill()
                        .h(34)
                        .items_center()
                        .gap(2)
                        .children(|ui| {
                            if ui
                                .action_row(label, Some(selected), |ui, r| {
                                    let share = if selected { 1. } else { 0.25 };
                                    let icon_ink =
                                        theme.muted_foreground.mix(theme.foreground, share);
                                    let row = ui.row().w_fill().h(32).px(grid::PAD).gap(grid::PAD);
                                    let row = row.items_center().rounded(crate::sidebar::ROUND);
                                    let row = if selected {
                                        crate::sidebar::open_row(row, &theme)
                                    } else {
                                        row.bg(if r.hovered() { hover } else { hover.alpha(0.) })
                                    };
                                    row.children(|ui| {
                                        let icon =
                                            assets::icon_color_at(ui, icon, false, icon_ink, 16.);
                                        ui.image(&icon).size(16, 16);
                                        ui.text(label).text_size(13.5).truncate().w_fill();
                                    });
                                })
                                .clicked()
                                && (!active || state.page.as_ref() != Some(&page))
                            {
                                acts.push(Act::Open(page));
                            }
                            if !matches!(state.page, Some(Page::Template(_)))
                                && assets::button(ui, "plus", assets::t(create))
                            {
                                acts.push(if team_page {
                                    Act::NewTeam
                                } else {
                                    Act::Open(Page::Template(None))
                                });
                            }
                        });
                });
            }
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
                            ui.row()
                                .w_fill()
                                .h(25)
                                .px(9)
                                .items_center()
                                .gap(6)
                                .children(|ui| {
                                    ui.text(&label).text_size(11.5).muted().font_medium();
                                    let mark = assets::icon_color_at(
                                        ui,
                                        if show_recent {
                                            "chevron-down"
                                        } else {
                                            "chevron-right"
                                        },
                                        false,
                                        theme.muted_foreground,
                                        12.,
                                    );
                                    ui.image(&mark).size(12, 12);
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
        let theme = ui.theme();
        // Keep the creation action clear of the native caption even in a
        // narrow split. A first visit needs no empty list or history chrome.
        ui.row().w_fill().h(48).drag_window().children(|_| {});
        let state = &self.product.workflows;
        if (state.templates_load == Load::Failed || state.runs_load == Load::Failed)
            && ui
                .button(assets::t("common.retry"))
                .disabled(!self.product.connected)
                .clicked()
        {
            self.load_workflows();
        }
        let state = &self.product.workflows;
        let teams = matches!(state.page, Some(Page::Teams));
        let templates: Vec<_> = state
            .templates
            .iter()
            .filter(|t| t.team.is_some() == teams)
            .collect();
        let runs = || {
            state
                .runs
                .values()
                .rev()
                .filter(|r| r.team.is_some() == teams)
        };
        let writing: std::collections::HashSet<_> = self
            .product
            .pending
            .values()
            .filter_map(Request::writing_template)
            .collect();
        let empty = templates.is_empty() && runs().next().is_none() && state.before.is_none();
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
                        ui.text(assets::t(if teams {
                            "team.hub"
                        } else {
                            "workflow.welcome"
                        }))
                        .font_semibold()
                        .text_size(21.)
                        .text_align(cpui::Align::Center)
                        .w_fill();
                        ui.text(assets::t(if teams {
                            "team.hubHint"
                        } else {
                            "workflow.intro"
                        }))
                        .text_size(13.)
                        .line_height(21.)
                        .muted()
                        .text_align(cpui::Align::Center)
                        .w_fill();
                        entry_card(ui, &mut acts, teams);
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
                            ui.text(assets::t(if teams {
                                "team.hub"
                            } else {
                                "workflow.templates"
                            }))
                            .text_size(20.)
                            .font_semibold()
                            .w_fill()
                            .truncate();
                        });
                        entry_card(ui, &mut acts, teams);
                        for template in templates {
                            ui.row()
                                .w_fill()
                                .disabled(writing.contains(template.id.as_str()))
                                .p(12)
                                .gap(8)
                                .items_center()
                                .rounded(12)
                                .border(1, theme.border)
                                .children(|ui| {
                                    let steps = match &template.team {
                                        Some(team) => format!(
                                            "{} · {} · {}",
                                            assets::t("team.starter"),
                                            assets::t("team.roles").replace(
                                                "{n}",
                                                &team.specialists.len().to_string()
                                            ),
                                            assets::t("team.delivery")
                                        ),
                                        None => template
                                            .steps
                                            .iter()
                                            .map(|s| s.title.as_str())
                                            .collect::<Vec<_>>()
                                            .join(" → "),
                                    };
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
                                    if teams
                                        && ui
                                            .button(assets::t("workflow.run"))
                                            .small()
                                            .outline()
                                            .disabled(!self.product.connected)
                                            .clicked()
                                    {
                                        acts.push(Act::LaunchTeam(template.id.clone()));
                                    }
                                    if ui.row().disabled(!self.product.connected).children(|ui| {
                                        assets::button(
                                            ui,
                                            "trash-2",
                                            assets::t("workflow.deleteTemplate"),
                                        )
                                    }) {
                                        acts.push(Act::Rpc(
                                            "workflows.deleteTemplate",
                                            json!({"templateId": template.id}),
                                        ));
                                    }
                                });
                        }
                        if runs().next().is_some() {
                            ui.text(assets::t("git.history")).font_semibold();
                            for run in runs() {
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
                                .disabled(
                                    !self.product.connected
                                        || self.product.workflows.runs_load == Load::Loading,
                                )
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
        let state = &mut self.product.workflows;
        if state.step_view.as_ref().is_some_and(|view| !view.peek) {
            self.workflow_session_page(ui);
            return;
        }
        let Some(run) = state.runs.get(id) else {
            ui.column().p(32).children(|ui| {
                ui.text(assets::t("workflow.missing")).muted();
            });
            return;
        };
        let connected = self.product.connected;
        let reveal = std::mem::take(&mut state.reveal_step);
        let mut acts = Vec::new();
        let board = canvas::board(&ui.theme());
        ui.column().fill().bg(board).gap(0).children(|ui| {
            run_header(ui, run, &mut acts, connected);
            if uses_team_route(run) {
                ui.column().w_fill().h_fill().children(|ui| {
                    team_run::page(
                        ui,
                        run,
                        state.selected.as_deref(),
                        &mut acts,
                        &mut state.notes,
                        connected,
                        &mut state.team_map,
                        &mut state.reviews,
                    )
                });
            } else {
                ui.column().w_fill().h_fill().children(|ui| {
                    run_canvas(
                        ui,
                        run,
                        state.selected.as_deref(),
                        reveal,
                        &mut acts,
                        &mut state.notes,
                        connected,
                    )
                });
            }
            run_bar(ui, run, &mut acts, connected);
        });
        // A card opened from the canvas never tears down the scrolling board.
        let preview = acts.iter().any(|a| matches!(a, Act::OpenStep(_)));
        self.apply_workflow_acts(acts);
        if preview && let Some(view) = self.product.workflows.step_view.as_mut() {
            view.peek = true;
            view.follow = false;
            self.product.workflows.reveal_step = false;
            ui.open_dialog("step-preview");
        }
        if let Some(view) = self.product.workflows.step_view.as_ref().filter(|v| v.peek) {
            if !ui.is_dialog_open("step-preview") {
                self.close_step_session();
                return;
            }
            let (width, height) = ui.window_size();
            let full = view.full;
            let w = (width - 40.).clamp(270., if full { 1100. } else { 740. });
            let h = (height - 84.).clamp(180., if full { 1100. } else { 610. });
            let mut theme = ui.theme();
            theme.scrim =
                cpui::Color::hex(0x121928).alpha(if theme.is_dark() { 0.5 } else { 0.20 });
            theme.radius_lg = 20.;
            ui.with_theme(theme, |ui| {
                ui.dialog("step-preview")
                    .compact()
                    .title(assets::t("workflow.openFull"))
                    .w(w)
                    .children(|ui| {
                        ui.column()
                            .w_fill()
                            .h(h)
                            .gap(0)
                            .children(|ui| self.workflow_session_page(ui))
                    });
            });
        }
    }

    fn apply_workflow_acts(&mut self, acts: Vec<Act>) {
        for act in acts {
            match act {
                Act::Rpc(method, params) => {
                    let request = if method == "workflows.decide" {
                        let Some((run, step)) =
                            params["runId"].as_str().zip(params["stepId"].as_str())
                        else {
                            continue;
                        };
                        if self.product.pending.values().any(|request| {
                            matches!(request,
                            Pending::Workflow(Request::Decision(r,s)) if r==run && s==step)
                        }) {
                            continue;
                        }
                        Request::Decision(run.into(), step.into())
                    } else if method == "workflows.deleteTemplate" {
                        Request::Deleted(params["templateId"].as_str().unwrap_or_default().into())
                    } else {
                        Request::Run
                    };
                    self.rpc(method, params, Pending::Workflow(request));
                }
                Act::SetLimit(run, step, limit, version) => {
                    let pending = self.product.pending.values().any(|p| {
                        matches!(p, Pending::Workflow(Request::Limit(r,s)) if *r == run && *s == step)
                    });
                    if self.product.connected && !pending {
                        let mut params = json!({"runId":run,"stepId":step,"limit":limit});
                        if let Some(version) = version {
                            params["runVersion"] = json!(version);
                        }
                        self.rpc(
                            "workflows.setLimit",
                            params,
                            Pending::Workflow(Request::Limit(run, step)),
                        );
                    }
                }
                Act::More => self.fetch_runs(self.product.workflows.before.clone()),
                Act::Open(page) => self.open_workflows(page),
                Act::OpenStep(step) => self.open_step_session(step),
                Act::Expand(id) => self.product.workflows.expanded = id,
                Act::NewTeam => {
                    self.open_workflows(Page::Template(None));
                    let agent = self
                        .product
                        .usable_agents()
                        .find(|a| arco_proto::harness_of(&a.id) != "antigravity")
                        .map(|a| a.id.clone());
                    if let Some(editor) = self.product.workflows.editor.as_mut() {
                        editor.apply_team(agent.as_deref());
                    }
                }
                Act::LaunchTeam(id) => {
                    self.open_workflows(Page::Template(Some(id)));
                    if let Some(editor) = self.product.workflows.editor.as_mut() {
                        editor.start_team_preview();
                    }
                }
            }
        }
    }
}

fn placeholder(title: &str) -> Option<&'static str> {
    if title.trim().is_empty() {
        return Some("workflow.newStep");
    }
    let locales = assets::product()["locales"].as_object()?;
    [
        "workflow.newStep",
        "workflow.parallelStep",
        "workflow.humanStep",
    ]
    .into_iter()
    .find(|key| {
        locales
            .values()
            .any(|locale| locale[*key].as_str() == Some(title))
    })
}

fn entry_card(ui: &mut Ui<'_>, acts: &mut Vec<Act>, teams: bool) {
    let theme = ui.theme();
    let card =
        |ui: &mut Ui<'_>, title: &'static str, hint: &'static str, icon: &str, ink: cpui::Color| {
            ui.key(title, |ui| {
                ui.action_row(assets::t(title), None, |ui, r| {
                    ui.row()
                        .w_fill()
                        .p(14)
                        .gap(12)
                        .rounded(16)
                        .bg(theme.surface)
                        .border(
                            1,
                            if r.hovered() || r.focused() {
                                theme.accent
                            } else {
                                theme.border
                            },
                        )
                        .children(|ui| {
                            ui.column()
                                .w(38)
                                .h(38)
                                .rounded(11)
                                .bg(ink.alpha(0.12))
                                .items_center()
                                .justify_center()
                                .children(|ui| {
                                    ui.image(&assets::icon_color_at(ui, icon, false, ink, 19.))
                                        .size(19, 19);
                                });
                            ui.column().w_fill().gap(3).children(|ui| {
                                ui.row().gap(5).items_center().children(|ui| {
                                    ui.image(&assets::icon_color_at(
                                        ui,
                                        "plus",
                                        false,
                                        theme.foreground,
                                        13.,
                                    ))
                                    .size(13, 13);
                                    ui.text(assets::t(title)).text_size(14.).font_semibold();
                                });
                                ui.text(assets::t(hint))
                                    .text_size(12.5)
                                    .line_height(18.)
                                    .muted()
                                    .w_fill();
                            });
                        });
                })
                .clicked()
            })
        };
    if teams && card(ui, "team.entry", "team.entryHint", "layers", theme.accent) {
        acts.push(Act::NewTeam);
    }
    if !teams
        && card(
            ui,
            "team.flowEntry",
            "team.flowEntryHint",
            "git-fork",
            theme.muted_foreground,
        )
    {
        acts.push(Act::Open(Page::Template(None)));
    }
}

fn completed(run: &WorkflowRun) -> usize {
    run.steps
        .iter()
        .filter(|s| s.status == WorkflowStepStatus::Done)
        .count()
}

fn step_state<'a>(
    run: &'a WorkflowRun,
    index: usize,
    step: &WorkflowStep,
) -> Option<&'a WorkflowStepState> {
    run.steps
        .get(index)
        .filter(|s| s.step_id == step.id)
        .or_else(|| run.steps.iter().find(|s| s.step_id == step.id))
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
            .action_row(&run.template.name, Some(open), |ui, response| {
                ui.row()
                    .w_fill()
                    .h(if tree.is_some() { 46. } else { 36. })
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
                        let glyph = match run.status {
                            WorkflowRunStatus::Done => "circle-check",
                            WorkflowRunStatus::Running => "history",
                            WorkflowRunStatus::Stopped => "ban",
                            WorkflowRunStatus::NeedsAttention => "circle-alert",
                        };
                        ui.image(&assets::icon_color_at(ui, glyph, false, dot, 16.))
                            .size(16, 16);
                        ui.column().w_fill().gap(1).children(|ui| {
                            ui.text(&run.template.name)
                                .text_size(13.)
                                .font_medium()
                                .w_fill()
                                .truncate();
                            if tree.is_some() {
                                let folder = run
                                    .cwd
                                    .trim_end_matches(['/', '\\'])
                                    .rsplit(['/', '\\'])
                                    .next()
                                    .unwrap_or_default();
                                let task = run.task.as_deref().or_else(|| {
                                    run.step_tasks.as_ref()?.values().next().map(String::as_str)
                                });
                                let detail = task
                                    .map(|s| &s[..s.floor_char_boundary(s.len().min(140))])
                                    .and_then(|s| s.lines().next())
                                    .unwrap_or(folder);
                                ui.text(detail).text_size(11.5).muted().w_fill().truncate();
                            }
                        });
                        ui.row()
                            .rounded(7)
                            .px(6)
                            .py(2)
                            .bg(dot.alpha(0.09))
                            .children(|ui| {
                                ui.text(format_args!("{done}/{}", run.steps.len()))
                                    .text_size(11.)
                                    .text_color(dot.mix(theme.foreground, 0.22))
                                    .tabular_nums(true);
                            });
                    });
            })
            .clicked();
        if clicked && !open {
            acts.push(Act::Open(Page::Run(run.id.clone())));
        }
    });
    if !expanded {
        return;
    }
    for (i, step) in run.template.steps.iter().enumerate() {
        let status = step_state(run, i, step).map_or(WorkflowStepStatus::Pending, |s| s.status);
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

fn run_header(ui: &mut Ui<'_>, run: &WorkflowRun, acts: &mut Vec<Act>, connected: bool) {
    toolbar(ui, |ui| {
        if assets::button(ui, "arrow-left", assets::t("workflow.templates")) {
            acts.push(Act::Open(if run.team.is_some() {
                Page::Teams
            } else {
                Page::List
            }));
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
        if ui
            .button(label)
            .ghost()
            .small()
            .disabled(!connected)
            .clicked()
        {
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
    reveal: bool,
    acts: &mut Vec<Act>,
    notes: &mut BTreeMap<String, DecisionDraft>,
    connected: bool,
) {
    let mut hits = Vec::new();
    let canvas = Canvas {
        steps: &run.template.steps,
        run: Some(run),
        selected,
        reveal,
        editing: false,
        connected,
    };
    ui.scroll().both_axes().fill().children(|ui| {
        canvas.show(ui, &mut hits, None, |ui, def, state| {
            step_actions(ui, run, def, state, acts, notes, connected)
        });
    });
    for hit in hits {
        match hit {
            Hit::Card(step) => acts.push(Act::OpenStep(step)),
            Hit::Limit(step, limit) => acts.push(Act::SetLimit(
                run.id.clone(),
                step,
                limit,
                run.team.as_ref().map(|_| run.updated_at),
            )),
            Hit::Edit(_) => {}
        }
    }
}

/// Every send-back with what was asked, by whom, in which round, and the sessions that hold the
/// rest. The run keeps these reasons after their step has taken them.
fn team_history(ui: &mut Ui<'_>, run: &WorkflowRun, acts: &mut Vec<Act>) {
    let Some(notes) = run.team.as_ref().map(|t| &t.send_back_notes) else {
        return;
    };
    if notes.is_empty() {
        return;
    }
    let theme = ui.theme();
    let title = |id: &str| {
        run.template
            .steps
            .iter()
            .find(|s| s.id == id)
            .map_or(id, |s| s.title.as_str())
            .to_owned()
    };
    let linked = |id: &str| {
        run.steps
            .iter()
            .any(|s| s.step_id == id && s.thread_id.is_some())
    };
    ui.column().w_fill().max_w(560).gap(8).children(|ui| {
        ui.text(assets::t("team.history"))
            .text_size(12.5)
            .font_semibold()
            .muted();
        for (i, note) in notes.iter().enumerate() {
            ui.key(("send-back", i), |ui| {
                ui.column()
                    .w_fill()
                    .p(12)
                    .gap(6)
                    .rounded(14)
                    .bg(theme.surface)
                    .border(1, theme.danger.alpha(0.22))
                    .children(|ui| {
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text(format!(
                                "{} → {}",
                                team_run::note_source(run, note),
                                title(&note.to_step)
                            ))
                            .text_size(13.)
                            .font_semibold()
                            .truncate()
                            .w_fill();
                            ui.text(
                                assets::t("workflow.round").replace("{n}", &note.round.to_string()),
                            )
                            .text_size(12.)
                            .muted();
                        });
                        for comment in &note.comments {
                            ui.text(format_args!("• {comment}"))
                                .text_size(12.5)
                                .w_fill();
                        }
                        ui.row().w_fill().gap(6).flex_wrap().children(|ui| {
                            for id in [note.from_step.as_str(), note.to_step.as_str()] {
                                if linked(id)
                                    && ui
                                        .button(format!(
                                            "{} · {}",
                                            assets::t("team.openSession"),
                                            title(id)
                                        ))
                                        .small()
                                        .outline()
                                        .clicked()
                                {
                                    acts.push(Act::OpenStep(id.to_owned()));
                                }
                            }
                        });
                    });
            });
        }
    });
}

fn step_actions(
    ui: &mut Ui<'_>,
    run: &WorkflowRun,
    def: &WorkflowStep,
    state: &WorkflowStepState,
    acts: &mut Vec<Act>,
    notes: &mut BTreeMap<String, DecisionDraft>,
    connected: bool,
) {
    let step = def.id.as_str();
    let attention = run.attention.iter().find(|a| a.step_id == step);
    if run.status == WorkflowRunStatus::Stopped
        && let Some(attention) = attention
    {
        // The run is over but this step's session did not stop: its own stop ends it. Continue
        // would be refused, so it is not offered.
        let theme = ui.theme();
        ui.column().w_fill().gap(8).children(|ui| {
            ui.text(&attention.reason)
                .text_size(11.)
                .text_color(theme.danger)
                .w_fill();
            if state.thread_id.is_some()
                && ui
                    .button(assets::t("team.stopInSession"))
                    .small()
                    .outline()
                    .clicked()
            {
                acts.push(Act::OpenStep(def.id.clone()));
            }
        });
        return;
    }
    if matches!(
        run.status,
        WorkflowRunStatus::Stopped | WorkflowRunStatus::Done
    ) {
        return;
    }
    let deciding = state.status == WorkflowStepStatus::AwaitingDecision
        || attention.is_some_and(|a| a.remedy == WorkflowRemedy::Decide);
    if deciding
        && step == arco_proto::rpc::TEAM_COORDINATOR
        && let Some(team) = &run.team
        && team.selection.is_none()
        && !team.assignments.is_empty()
    {
        ui.column().w_fill().gap(8).children(|ui| {
            ui.text(assets::t("team.proposed")).font_semibold().w_fill();
            for (i, task) in team.assignments.iter().enumerate() {
                let title = team.members.iter().find(|m| m.role_id == task.role).map_or(task.role.as_str(), |m| m.title.as_str());
                ui.text(format!("{} · {}", i+1, title)).text_size(13.).font_medium().w_fill();
                ui.text(&task.task).text_size(13.).w_fill();
            }
            ui.row().w_fill().gap(8).disabled(!connected).children(|ui| {
                if ui.button(assets::t("team.dispatch")).primary().small().clicked() {
                    acts.push(Act::Rpc("workflows.decide", json!({"runId": run.id, "stepId":step,"decision":"dispatch","runVersion":run.updated_at})));
                }
                if ui.button(assets::t("workflow.stopRun")).small().ghost().clicked() {
                    acts.push(Act::Rpc("workflows.stop", json!({"runId":run.id})));
                }
            });
        });
        return;
    }
    let running = matches!(
        state.status,
        WorkflowStepStatus::Running
            | WorkflowStepStatus::Queued
            | WorkflowStepStatus::AwaitingInput
    );
    if attention.is_none() && !deciding && !running {
        return;
    }
    let theme = ui.theme();
    ui.column()
        .w_fill()
        .gap(8)
        .bg(theme.surface)
        .children(|ui| {
            if let Some(attention) = attention {
                ui.text(&attention.reason)
                    .text_size(11.)
                    .text_color(theme.danger)
                    .truncate()
                    .w_fill();
            }
            if deciding {
                decision_controls(ui, run, def, notes, connected, acts);
                return;
            }
            if step==arco_proto::rpc::TEAM_VERIFIER && attention.is_some() && state.pending_message.is_none() && run.team.as_ref().and_then(|t|t.evidence.as_ref()).is_some_and(|e|e.failure.is_some()) &&
                run.template.steps.iter().zip(&run.steps).any(|(d,s)|d.id==arco_proto::rpc::TEAM_ACCEPTANCE && d.send_back_limit>s.send_back_used) {
                let draft=notes.entry(step.into()).or_default();
                ui.row().w_fill().gap(5).children(|ui|{
                    ui.text_input(&mut draft.note).w_fill().placeholder(assets::t("team.sendBackReason")).aria_label(assets::t("team.sendBackReason"));
                    if ui.button(assets::t("workflow.sendBack")).small().disabled(!connected||draft.note.trim().is_empty()).clicked(){
                        acts.push(Act::Rpc("workflows.decide",json!({"runId":run.id,"stepId":step,"decision":"send_back","note":draft.note.trim(),"runVersion":run.updated_at})));
                    }
                });
            }
            // A team step that asks something waits for the user in its session.
            if run.team.is_some()
                && attention.is_none()
                && state.status == WorkflowStepStatus::AwaitingInput
            {
                ui.text(assets::t("team.answerInSession"))
                    .text_size(12.)
                    .muted()
                    .w_fill();
                if state.thread_id.is_some()
                    && ui
                        .button(assets::t("team.openSession"))
                        .small()
                        .primary()
                        .clicked()
                {
                    acts.push(Act::OpenStep(def.id.clone()));
                }
                return;
            }
            // Its last message may have arrived: resend only after checking the history.
            if run
                .team
                .as_ref()
                .is_some_and(|t| t.unknown_delivery.contains(&def.id))
            {
                let hint = if state.thread_id.is_some() {
                    assets::t("team.notDeliveredHint").to_owned()
                } else {
                    unlinked_hint(run, step)
                };
                ui.text(hint).text_size(12.).muted().w_fill();
                if state.thread_id.is_some()
                    && ui
                        .button(assets::t("team.checkHistory"))
                        .small()
                        .outline()
                        .clicked()
                {
                    acts.push(Act::OpenStep(def.id.clone()));
                }
                ui.row()
                    .w_fill()
                    .gap(6)
                    .disabled(!connected)
                    .children(|ui| {
                        if ui
                            .button(assets::t("team.notDelivered"))
                            .small()
                            .outline()
                            .clicked()
                        {
                            // Names the run the user checked: a late confirmation fails.
                            acts.push(Act::Rpc(
                                "workflows.resume",
                                json!({"runId": run.id, "stepId": step, "notDelivered": true,
                                    "runVersion": run.updated_at}),
                            ));
                        }
                        if ui
                            .button(assets::t("workflow.stopRun"))
                            .small()
                            .ghost()
                            .clicked()
                        {
                            acts.push(Act::Rpc("workflows.stop", json!({"runId": run.id})));
                        }
                    });
                return;
            }
            ui.row()
                .w_fill()
                .gap(6)
                .disabled(!connected)
                .children(|ui| {
                    let version=run.team.as_ref().map(|_|run.updated_at);
                    let params = || json!({"runId": run.id, "stepId": step, "runVersion":version});
                    if attention.is_some() {
                        let label =
                            if attention.is_some_and(|a| a.remedy == WorkflowRemedy::RaiseLimit) {
                                assets::t("workflow.oneMore")
                            } else {
                                assets::t("workflow.continue")
                            };
                        let used = if uses_team_route(run) && def.kind == WorkflowStepKind::Agent {
                            team_run::review_used(run)
                        } else {
                            state.send_back_used
                        };
                        let exhausted = attention
                            .is_some_and(|a| a.remedy == WorkflowRemedy::RaiseLimit)
                            && used >= arco_proto::rpc::MAX_SEND_BACK_LIMIT;
                        if !exhausted && ui.button(label).primary().small().clicked() {
                            if run.team.is_some() && attention.is_some_and(|a|a.remedy==WorkflowRemedy::RaiseLimit) {
                                acts.push(Act::SetLimit(run.id.clone(),step.to_owned(),used+1,version));
                            } else { acts.push(Act::Rpc("workflows.resume", params())); }
                        }
                    } else if ui.button(assets::t("workflow.stopStep")).small().clicked() {
                        acts.push(Act::Rpc("workflows.stopStep", params()));
                    }
                });
        });
}

/// Where to check the history of a step that has no linked session: the agent's own list, in the
/// run's folder.
pub(crate) fn unlinked_hint(run: &WorkflowRun, step: &str) -> String {
    let agent = run
        .team
        .as_ref()
        .and_then(|t| t.members.iter().find(|m| m.role_id == step))
        .and_then(|m| m.agent_id.clone())
        .unwrap_or_default();
    assets::t("team.notDeliveredUnlinked")
        .replace("{agent}", &agent)
        .replace("{cwd}", &run.cwd)
}

fn decision_controls(
    ui: &mut Ui<'_>,
    run: &WorkflowRun,
    def: &WorkflowStep,
    notes: &mut BTreeMap<String, DecisionDraft>,
    connected: bool,
    acts: &mut Vec<Act>,
) {
    let step = def.id.as_str();
    let team = run.team.is_some();
    let used = if uses_team_route(run) && def.kind == WorkflowStepKind::Agent {
        team_run::review_used(run)
    } else {
        run.steps
            .iter()
            .find(|s| s.step_id == step)
            .map_or(0, |s| s.send_back_used)
    };
    // A team sends back within its limit only; past it the work can still be approved.
    let left = !team || used < def.send_back_limit;
    let allow_return = !def.send_back.is_empty() && left;
    // A team decision names the run it was made on, so it cannot settle a later round.
    let version = team.then_some(run.updated_at);
    let integrate = team
        && step == arco_proto::rpc::TEAM_AUTHOR
        && run
            .team
            .as_ref()
            .and_then(|t| t.policy.as_ref())
            .is_some_and(|p| p.writers.is_some());
    let report = team
        && step == arco_proto::rpc::TEAM_ACCEPTANCE
        && run
            .team
            .as_ref()
            .and_then(|t| t.policy.as_ref())
            .is_none_or(|p| p.check.is_none());
    if integrate {
        ui.text(assets::t("team.integrateHint"))
            .text_size(12.)
            .w_fill();
        for s in &run.steps {
            if let Some(path) = &s.cwd {
                ui.text(format!(
                    "{} · {path}\n{}",
                    s.step_id,
                    s.result.as_deref().unwrap_or_default()
                ))
                .text_size(12.)
                .w_fill()
                .selectable();
            }
        }
    }
    let mut empty = DecisionDraft::default();
    let draft = notes.get_mut(step).unwrap_or(&mut empty);
    if !def.send_back.is_empty() && !left {
        let text = assets::t("team.noSendBacksLeft")
            .replace("{used}", &used.to_string())
            .replace("{limit}", &def.send_back_limit.to_string());
        ui.text(text).text_size(12.).muted().w_fill();
    }
    if allow_return {
        let mut quiet = ui.theme();
        quiet.ring = quiet.accent.alpha(0.10);
        quiet.radius = 9.;
        ui.with_theme(quiet, |ui| {
            if def.send_back.len() > 1 {
                let mut choices = vec![("", assets::t("mcp.all"))];
                for id in &def.send_back {
                    if let Some(target) = run.template.steps.iter().find(|s| &s.id == id) {
                        choices.push((id.as_str(), target.title.as_str()));
                    }
                }
                let label = assets::t("workflow.sendBackTargets");
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.text(label).text_size(12.).muted().truncate();
                    let mut target = draft.target.as_str();
                    if ui
                        .select(&mut target, &choices)
                        .small()
                        .w_fill()
                        .aria_label(label)
                        .changed()
                    {
                        draft.target = target.to_owned();
                    }
                });
            }
            let label = assets::t(if team {
                "team.sendBackReason"
            } else {
                "review.add"
            });
            ui.text_input(&mut draft.note)
                .aria_label(label)
                .placeholder(label)
                .w_fill();
        });
    }
    // A team needs a reason to send back.
    let reason = !team || !draft.note.trim().is_empty();
    ui.row().w_fill().gap(7).justify_end().disabled(!connected).children(|ui|{
        if allow_return
            && ui.button(assets::t("workflow.sendBack")).small().outline().disabled(!reason).clicked()
        {
            let decision=if draft.target.is_empty(){arco_proto::rpc::WorkflowDecision::SendBack}
                else{arco_proto::rpc::WorkflowDecision::SendBackTo{target:draft.target.clone()}};
            let note = draft.note.trim();
            acts.push(Act::Rpc("workflows.decide",json!({
                "runId":run.id,"stepId":step,"decision":decision,"note":(!note.is_empty()).then_some(note),
                "runVersion":version
            })));
        }
        let (label,decision)=if integrate {("team.integrate","integrate")}else if report {("team.acceptReport","accept_report")}else{("workflow.approve","approve")};
        if ui.button(assets::t(label)).primary().small().clicked(){
            acts.push(Act::Rpc("workflows.decide",json!({"runId":run.id,"stepId":step,"decision":decision,
                "runVersion":version})));
        }
    });
    if !empty.note.is_empty() || !empty.target.is_empty() {
        notes.insert(step.to_owned(), empty);
    }
}

fn run_bar(ui: &mut Ui<'_>, run: &WorkflowRun, acts: &mut Vec<Act>, connected: bool) {
    let theme = ui.theme();
    let title = |id: &str| {
        run.template
            .steps
            .iter()
            .find(|s| s.id == id)
            .map_or_else(|| id.to_owned(), |s| s.title.clone())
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
    } else if let Some(state) = waiting.filter(|s| {
        run.team.is_some()
            && s.step_id == arco_proto::rpc::TEAM_ACCEPTANCE
            && s.status == WorkflowStepStatus::AwaitingDecision
    }) {
        // A normal acceptance is not a run that got stuck.
        (
            theme.warning,
            assets::t("team.awaitingAcceptance").to_owned(),
            Some(state.step_id.clone()),
        )
    } else if let Some(state) = waiting {
        let text = assets::t("workflow.runStuck")
            .replace("{step}", &title(&state.step_id))
            .replace("{reason}", assets::t(canvas::status_key(state.status)));
        (theme.warning, text, Some(state.step_id.clone()))
    } else {
        let active: Vec<_> = run
            .template
            .steps
            .iter()
            .enumerate()
            .filter_map(|(i, step)| {
                matches!(
                    step_state(run, i, step)?.status,
                    WorkflowStepStatus::Running | WorkflowStepStatus::Queued
                )
                .then_some(step.title.as_str())
            })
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
                    if live
                        && ui
                            .button(assets::t("workflow.stopRun"))
                            .small()
                            .disabled(!connected)
                            .clicked()
                    {
                        acts.push(Act::Rpc("workflows.stop", json!({"runId": run.id})));
                    }
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_failure_before_runs_success_retries_only_templates() {
        let mut app = Conversation::default();
        app.product.connected = true;
        app.open_workflows(Page::List);
        let runs = app.product.next;
        app.reject_reply(runs - 1, "failed".into(), "Templates unavailable".into());
        app.receive_reply(runs, json!({"runs": [], "nextBefore": "older"}));
        app.load_workflows();
        assert_eq!(app.product.pending.len(), 1);
        assert!(matches!(
            app.product.pending.get(&app.product.next),
            Some(Pending::Workflow(Request::Templates))
        ));
        assert_eq!(app.product.workflows.before.as_deref(), Some("older"));
    }

    #[test]
    fn resync_refreshes_an_open_run_beyond_the_first_page_once() {
        let mut app = Conversation::default();
        app.product.connected = true;
        app.open_workflows(Page::Run("01".into()));
        app.workflows_connected();
        let first = app.product.next;
        app.receive_reply(first, json!({"runs": [], "nextBefore": "21"}));
        assert!(matches!(
            app.product.pending.get(&(first + 1)),
            Some(Pending::Workflow(Request::Run))
        ));
        app.fetch_runs(Some("21".into()));
        let second = app.product.next;
        app.receive_reply(second, json!({"runs": [], "nextBefore": "10"}));
        assert_eq!(app.product.next, second);
    }

    #[test]
    fn a_late_list_cannot_restore_a_deleted_template_or_an_old_cursor() {
        let mut app = Conversation::default();
        app.product.connected = true;
        app.open_workflows(Page::List);
        let runs = app.product.next;
        app.workflow_reply(Request::Deleted("gone".into()), json!({}));
        app.receive_reply(
            runs - 1,
            json!({"templates": [
                {"id":"gone", "name":"Old", "steps":[]}
            ]}),
        );
        assert!(app.product.workflows.templates.is_empty());
        app.reload_workflows();
        app.receive_reply(
            app.product.next,
            json!({"runs": [], "nextBefore": "current"}),
        );
        app.receive_reply(runs, json!({"runs": [], "nextBefore": "old"}));
        assert_eq!(app.product.workflows.before.as_deref(), Some("current"));
    }
}
