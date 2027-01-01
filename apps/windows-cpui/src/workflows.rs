//! Workflows on the desktop: a sidebar section with runs grouped by what they need, a run page
//! with the canvas, attention actions and a run bar, and the template editor in `editor`.
//! A run switches between its graph and a single inline step timeline.

mod canvas;
mod conversation;
mod editor;
mod preview;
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

// Several panes can request their first page in the same frame. Keep in-flight
// reads until they settle and prefer evicting an origin no longer on screen.
const ORIGIN_CAPACITY: usize = 24;

#[derive(Default)]
struct Origins {
    clock: u64,
    entries: BTreeMap<String, OriginPage>,
}

struct OriginPage {
    touched: u64,
    generation: u64,
    load: Load,
}

impl Origins {
    fn begin(&mut self, origin: &str, retry: bool) -> Option<u64> {
        self.clock += 1;
        let generation = self.clock;
        if let Some(page) = self.entries.get_mut(origin) {
            page.touched = generation;
            if !retry || page.load != Load::Failed {
                return None;
            }
            page.generation = generation;
            page.load = Load::Loading;
        } else {
            if self.entries.len() >= ORIGIN_CAPACITY {
                let oldest = self
                    .entries
                    .iter()
                    .filter(|(_, page)| page.load != Load::Loading)
                    .min_by_key(|(_, page)| page.touched)?
                    .0
                    .clone();
                self.entries.remove(&oldest);
            }
            self.entries.insert(
                origin.to_owned(),
                OriginPage {
                    touched: generation,
                    generation,
                    load: Load::Loading,
                },
            );
        }
        Some(generation)
    }

    fn finish(&mut self, origin: &str, generation: u64, load: Load) -> bool {
        let Some(page) = self.entries.get_mut(origin) else {
            return false;
        };
        if page.generation != generation || page.load != Load::Loading {
            return false;
        }
        page.load = load;
        true
    }
}

struct UnconfirmedStart {
    template: String,
    specialist: Option<String>,
    origin: String,
    check: Load,
    generation: u64,
    // IDs only. The current snapshots supply the labels while the launch card
    // covers the normal task list. Similar tasks are never treated as receipts.
    recent: Vec<String>,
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

/// Only the displayed completed run owns an expanded set of reports. The list
/// and original chat cards continue to use the small previews in run events.
struct DeliveryRead {
    run_id: String,
    version: i64,
    generation: u64,
    failed: bool,
    result: Option<arco_proto::rpc::WorkflowDelivery>,
}

#[derive(Default)]
pub(crate) struct State {
    delivery: Option<DeliveryRead>,
    delivery_generation: u64,
    #[cfg(test)]
    pub(crate) hide_entry: bool,
    pub(crate) page: Option<Page>,
    pub(crate) runs: BTreeMap<String, RunSnapshot>,
    sidebar: Option<[Vec<(String, usize)>; 3]>,
    expanded: Option<String>,
    team_groups: Option<Vec<conversation::TeamGroup>>,
    specialist_groups: Option<conversation::SpecialistGroups>,
    specialists_open: bool,
    folded_types: std::collections::BTreeSet<Option<String>>,
    category_draft: Option<String>,
    folded_teams: std::collections::BTreeSet<String>,
    by_origin: BTreeMap<String, std::collections::BTreeSet<String>>,
    origins: Origins,
    unconfirmed: Vec<UnconfirmedStart>,
    check_generation: u64,
    start_checked_at: Option<std::time::Duration>,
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
    return_team: Option<(u64, Box<Editor>)>,
    profile_drafts: BTreeMap<String, WorkflowTemplate>,
    quick: Option<(u64, Box<Editor>)>,
    quick_drafts: std::collections::VecDeque<editor::LaunchDraft>,
    task_preview: Option<preview::Preview>,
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
    StartedFromChat(u64, String, Option<String>, String),
    CheckStart(u64, u64),
    Origin(String, u64),
    Return(String),
    Delivery(u64),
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
    fn owns_card(&self, state: &State) -> bool {
        matches!(self, Self::StartedFromChat(view, id, role, _)
            if state.quick.as_ref().is_some_and(|(owner, editor)|
                owner == view && editor.template.id == *id && editor.specialist_id() == role.as_deref()))
    }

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
    RetryDelivery,
    OpenDelivery(String, String),
    Expand(Option<String>),
    SetLimit(String, String, u32, Option<i64>),
    /// A new template that starts as a team.
    NewTeam,
    NewSpecialist(Option<String>),
    AddCategory(String),
    RemoveEmptyCategory(String),
    EditSpecialist(String, Option<String>),
    LaunchTeam(String),
}

impl Conversation {
    pub(crate) fn open_workflows(&mut self, page: Page) {
        self.open_workflow_page(page, false);
    }

    fn open_workflow_page(&mut self, mut page: Page, specialist: bool) {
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
        if let Some(mut editor) = state.editor.take() {
            if editor.profile().is_some() {
                if !state.templates.contains(&editor.template) {
                    state
                        .profile_drafts
                        .insert(editor.template.id.clone(), editor.template);
                }
            } else if specialist
                && editor.is_team()
                && matches!(state.page, Some(Page::Template(_)))
            {
                // Keep the actual editor, including the selected branch, open roles and scroll
                // offsets. Menu reads and launch confirmations cannot outlive this visit.
                editor.reset_options();
                editor.launch_refused();
                state.return_team = Some((state.revision, Box::new(editor)));
            }
        }
        state.revision += 1;
        state.delivery = None;
        state.quick = None;
        state.notes.clear();
        state.reviews = Default::default();
        state.selected = None;
        state.reveal_step = false;
        if !specialist
            && state.return_team.as_ref().is_some_and(|(_, team)| {
                page == Page::Teams
                    || matches!(&page, Page::Template(Some(id)) if id == &team.template.id)
            })
        {
            let (previous, mut team) = state.return_team.take().unwrap();
            team.restore_team_scroll = true;
            // A save can finish either side of Back. Never revive a deferred start.
            for pending in self.product.pending.values_mut() {
                if let Pending::Workflow(Request::Saved {
                    revision, start, ..
                }) = pending
                    && *revision == previous
                {
                    *revision = state.revision;
                    *start = None;
                }
            }
            page =
                Page::Template((team.template.updated_at != 0).then(|| team.template.id.clone()));
            state.editor = Some(*team);
        } else if let Page::Template(id) = &page {
            let template = id.as_ref().and_then(|id| {
                state
                    .profile_drafts
                    .remove(id)
                    .or_else(|| state.templates.iter().find(|t| &t.id == id).cloned())
            });
            let mut editor = Editor::new(template);
            editor.show_saved_team();
            state.editor = Some(editor);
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
        for start in &mut state.unconfirmed {
            start.check = Load::Idle;
        }
        self.reload_workflows();
    }

    /// After a resync the core may have runs this client never saw.
    pub(crate) fn reload_workflows(&mut self) {
        let state = &mut self.product.workflows;
        // Invalidate the pages, not the generation counter. A reply from before
        // resync can still arrive after a new read of the same conversation.
        state.origins.entries.clear();
        state.delivery = None;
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
        let origin = snapshot
            .team
            .as_ref()
            .and_then(|t| t.origin_thread_id.clone());
        let id = snapshot.id.clone();
        runs.insert(snapshot.id.clone(), snapshot);
        if let Some(origin) = origin {
            self.product
                .workflows
                .by_origin
                .entry(origin)
                .or_default()
                .insert(id);
        }
        self.product.workflows.team_groups = None;
        self.product.workflows.sidebar = None;
        if let Some(id) = next {
            self.open_step_session(id);
            if let Some(view) = self.product.workflows.step_view.as_mut() {
                view.follow = true;
            }
        }
    }

    pub(super) fn load_origin(&mut self, retry: bool) {
        if self.product.connected
            && !self.selected.is_empty()
            && let Some(generation) = self.product.workflows.origins.begin(&self.selected, retry)
        {
            self.rpc(
                "workflows.list",
                json!({"originThreadId":self.selected,"limit":20,"includeArchived":true}),
                Pending::Workflow(Request::Origin(self.selected.clone(), generation)),
            );
        }
    }

    fn unconfirmed_start(&mut self, request: &Request) {
        let state = &mut self.product.workflows;
        let (id, role, origin) = match request {
            Request::Started(_, draft) => (draft.id.clone(), None, String::new()),
            Request::StartedFromChat(_, id, role, origin) => {
                (id.clone(), role.clone(), origin.clone())
            }
            _ => return,
        };
        // A list can show a likely match, but it cannot prove which request created it.
        // Keep the guard across cancel, re-opening the card and transport reconnects.
        state.unconfirmed.retain(|entry| {
            entry.template != id || entry.specialist != role || entry.origin != origin
        });
        let index = state.unconfirmed.len();
        state.unconfirmed.push(UnconfirmedStart {
            template: id,
            specialist: role,
            origin,
            generation: 0,
            check: Load::Idle,
            recent: Vec::new(),
        });
        self.check_start(index);
    }

    fn check_start(&mut self, index: usize) {
        let state = &mut self.product.workflows;
        let entry = &mut state.unconfirmed[index];
        if !self.product.connected || !matches!(entry.check, Load::Idle | Load::Failed) {
            return;
        }
        state.check_generation += 1;
        entry.generation = state.check_generation;
        entry.check = Load::Loading;
        let (method, params) = if entry.specialist.is_some() {
            (
                "threads.list",
                json!({"parentId":entry.origin,"includeChildren":true,
                "includeInternal":true,"includeArchived":true,"limit":200}),
            )
        } else {
            let mut params = json!({"includeArchived":true,"limit":20});
            if !entry.origin.is_empty()
                && !state
                    .templates
                    .iter()
                    .any(|t| t.id == entry.template && t.team.is_none())
            {
                params["originThreadId"] = json!(entry.origin);
            }
            ("workflows.list", params)
        };
        let request = Request::CheckStart(entry.generation, self.product.catalogue.clock);
        self.rpc(method, params, Pending::Workflow(request));
    }

    fn workflow_launch_ready(
        &mut self,
        ui: &mut Ui<'_>,
        template: &str,
        role: Option<&str>,
        ready: bool,
    ) -> bool {
        let state = &mut self.product.workflows;
        // CPUI may lay out the same physical frame again after the guard disappears.
        if state.start_checked_at == Some(ui.elapsed()) {
            return false;
        }
        let origin = if state.page.is_none() {
            self.selected.as_str()
        } else {
            ""
        };
        let Some(index) = state.unconfirmed.iter().position(|entry| {
            entry.template == template
                && entry.specialist.as_deref() == role
                && entry.origin == origin
        }) else {
            return ready;
        };
        let entry = &state.unconfirmed[index];
        let warning = ui.theme().warning;
        ui.text(assets::t("workflow.startUnknown"))
            .w_fill()
            .text_color(warning);
        match entry.check {
            Load::Idle => self.check_start(index),
            Load::Loading => {
                ui.text(assets::t("common.loading")).muted();
            }
            Load::Failed => {
                if ui
                    .button(assets::t("common.retry"))
                    .small()
                    .disabled(!self.product.connected)
                    .clicked()
                {
                    self.check_start(index);
                }
            }
            Load::Ready => {
                if !entry.recent.is_empty() {
                    ui.text(
                        assets::t("workflow.groupRecent")
                            .replace("{n}", &entry.recent.len().to_string()),
                    )
                    .text_size(12.)
                    .muted();
                    for id in &entry.recent {
                        let text = if entry.specialist.is_some() {
                            self.product
                                .catalogue
                                .ids
                                .get(id)
                                .and_then(|at| self.catalog.get(*at))
                                .map(|child| child.preview.as_deref().unwrap_or(&child.title))
                        } else {
                            state
                                .runs
                                .get(id)
                                .map(|run| run.task.as_deref().unwrap_or(&run.template.name))
                        };
                        if let Some(text) = text {
                            ui.text(text.lines().next().unwrap_or_default())
                                .text_size(12.)
                                .w_fill()
                                .truncate();
                        }
                    }
                }
                if ui
                    .button(assets::t("workflow.startChecked"))
                    .small()
                    .disabled(!self.product.connected)
                    .clicked()
                {
                    state.start_checked_at = Some(ui.elapsed());
                    state.unconfirmed.swap_remove(index);
                    ui.request_repaint();
                }
            }
        }
        // Acknowledging and submitting must be separate gestures, including Enter.
        false
    }

    /// True when the affected view owns the error and there is no global toast.
    pub(crate) fn workflow_failed(&mut self, request: &Request, code: &str) -> bool {
        let state = &mut self.product.workflows;
        match request {
            Request::Delivery(generation) => {
                if let Some(read) = state
                    .delivery
                    .as_mut()
                    .filter(|read| read.generation == *generation && read.result.is_none())
                {
                    read.failed = true;
                }
                return true;
            }
            Request::Origin(origin, generation) => {
                state.origins.finish(origin, *generation, Load::Failed);
                return true;
            }
            Request::CheckStart(generation, _) => {
                if let Some(entry) = state
                    .unconfirmed
                    .iter_mut()
                    .find(|entry| entry.generation == *generation && entry.check == Load::Loading)
                {
                    entry.check = Load::Failed;
                }
                return true;
            }
            Request::Started(..) | Request::StartedFromChat(..)
                if !matches!(
                    code,
                    "not_sent"
                        | "busy"
                        | "bad_request"
                        | "invalid_params"
                        | "not_found"
                        | "unauthorized"
                        | "auth_required"
                        | "agent_unavailable"
                        | "not_resumable"
                        | "rejected"
                ) =>
            {
                self.unconfirmed_start(request);
                return false;
            }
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
            Request::StartedFromChat(..) => {
                if request.owns_card(state)
                    && let Some((_, editor)) = state.quick.as_mut()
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
        false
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
            Request::Delivery(generation) => {
                let Some(read) = state
                    .delivery
                    .as_mut()
                    .filter(|d| d.generation == generation && d.result.is_none() && !d.failed)
                else {
                    return;
                };
                if !matches!(&state.page,Some(Page::Run(id)) if *id==read.run_id) {
                    return;
                }
                let Some(run) = state.runs.get(&read.run_id).filter(|r| {
                    r.updated_at == read.version && r.status == WorkflowRunStatus::Done
                }) else {
                    return;
                };
                read.result = serde_json::from_value::<arco_proto::rpc::WorkflowDelivery>(value)
                    .ok()
                    .filter(|result| {
                        result.run_id == read.run_id
                            && result.run_version == read.version
                            && !result.reports.is_empty()
                            && result.reports.len() <= run.steps.len()
                            && result
                                .reports
                                .iter()
                                .all(|row| run.steps.iter().any(|s| s.step_id == row.step_id))
                    });
                read.failed = read.result.is_none();
            }
            Request::Origin(origin, generation) => {
                let Ok(page) = serde_json::from_value::<arco_proto::rpc::WorkflowRunsResult>(value)
                else {
                    state.origins.finish(&origin, generation, Load::Failed);
                    return;
                };
                if !state.origins.finish(&origin, generation, Load::Ready) {
                    return;
                }
                for run in page.runs {
                    if run
                        .team
                        .as_ref()
                        .and_then(|t| t.origin_thread_id.as_deref())
                        == Some(&origin)
                    {
                        self.workflow_updated(run);
                    }
                }
            }
            Request::CheckStart(generation, started) => {
                let Some(entry) = state
                    .unconfirmed
                    .iter_mut()
                    .find(|entry| entry.generation == generation && entry.check == Load::Loading)
                else {
                    return;
                };
                entry.check = Load::Failed;
                if entry.specialist.is_some() {
                    if let Ok(page) =
                        serde_json::from_value::<arco_proto::rpc::ThreadsListResult>(value)
                    {
                        entry.recent = page
                            .threads
                            .iter()
                            .filter(|child| {
                                child.parent.as_ref().is_some_and(|p| {
                                    p.thread_id == entry.origin
                                        && p.delegated
                                        && p.call_id.is_none()
                                })
                            })
                            .take(3)
                            .map(|child| child.id.clone())
                            .collect();
                        entry.check = Load::Ready;
                        self.upsert_page(page.threads, started);
                    }
                } else if let Ok(page) =
                    serde_json::from_value::<arco_proto::rpc::WorkflowRunsResult>(value)
                {
                    entry.recent = page
                        .runs
                        .iter()
                        .filter(|run| run.template.id == entry.template)
                        .take(3)
                        .map(|run| run.id.clone())
                        .collect();
                    entry.check = Load::Ready;
                    for run in page.runs {
                        self.workflow_updated(run);
                    }
                }
            }
            Request::StartedFromChat(view, _, Some(_), _) => {
                let Ok(reply) = serde_json::from_value::<arco_proto::rpc::ThreadResult>(value)
                else {
                    self.unconfirmed_start(&request);
                    return;
                };
                let owns = request.owns_card(state);
                if owns {
                    state.quick = None;
                }
                self.upsert(vec![reply.thread]);
                if owns
                    && view == self.view
                    && self.has_focus()
                    && self.product.settings_page.is_none()
                    && self.product.workflows.page.is_none()
                {
                    self.product.composer.request_focus = true;
                }
            }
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
                    state.team_groups = None;
                    state.specialist_groups = None;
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
            | Request::Return(_)
            | Request::Started(..)
            | Request::StartedFromChat(..)
            | Request::Decision(..)
            | Request::Limit(..) => {
                if let Ok(reply) =
                    serde_json::from_value::<arco_proto::rpc::WorkflowRunResult>(value)
                {
                    let id = reply.run.id.clone();
                    // A receipt always settles its own card. Focus and navigation belong
                    // only to the still visible view, even if Settings covered it mid-start.
                    let chat_start = request.owns_card(state);
                    if chat_start {
                        state.quick = None;
                    }
                    let open = self.product.settings_page.is_none()
                        && !self.product.usage_board.open
                        && match request {
                            Request::Started(revision, draft) => {
                                revision == state.revision
                                    && matches!(state.page, Some(Page::Template(_)))
                                    && state
                                        .editor
                                        .as_ref()
                                        .is_some_and(|e| e.launched(&reply.run.template, &draft))
                            }
                            Request::StartedFromChat(view, _, _, ref origin) => {
                                chat_start
                                    && view == self.view
                                    && *origin == self.selected
                                    && (self.product.new_thread_open || !self.selected.is_empty())
                                    && state.page.is_none()
                                    && self.has_focus()
                            }
                            _ => false,
                        };
                    let stay = open
                        && chat_start
                        && reply
                            .run
                            .team
                            .as_ref()
                            .and_then(|t| t.origin_thread_id.as_deref())
                            == Some(self.selected.as_str());
                    if stay {
                        self.product.composer.request_focus = true;
                    }
                    self.workflow_updated(reply.run);
                    if open && !stay {
                        self.open_workflows(Page::Run(id));
                    }
                } else {
                    self.unconfirmed_start(&request);
                }
            }
            Request::Deleted(id) => {
                state.profile_drafts.remove(&id);
                state.unconfirmed.retain(|entry| entry.template != id);
                state.templates.retain(|t| t.id != id);
                state.team_groups = None;
                state.specialist_groups = None;
                self.product.completions.workflow_choices_changed();
            }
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
                if let Some((owner, team)) = &mut state.return_team
                    && *owner == revision
                {
                    team.saved(&draft, &template);
                }
                if let Some(parked) = state.profile_drafts.get_mut(&template.id)
                    && parked.updated_at == draft.updated_at
                {
                    let mut edits = Editor::new(Some(parked.clone()));
                    if edits.saved(&draft, &template) {
                        state.profile_drafts.remove(&template.id);
                    } else {
                        *parked = edits.template;
                    }
                }
                // A user may have switched profiles in this same team while saving.
                // Carry the new revision forward but never launch a different view.
                let same_view =
                    state.revision == revision && matches!(state.page, Some(Page::Template(_)));
                let unchanged = state.editor.as_mut().is_some_and(|editor| {
                    (same_view || editor.profile().is_some()) && editor.saved(&draft, &template)
                }) && same_view;
                let refresh_links = template
                    .team
                    .as_ref()
                    .is_some_and(|team| team.specialist_links.is_some());
                let updated_at = template.updated_at;
                state.templates.retain(|t| t.id != template.id);
                if let Some((id, role)) = state.editor.as_ref().and_then(Editor::profile)
                    && id == template.id
                    && let Some(team) = &template.team
                {
                    let category = team
                        .specialist_types
                        .as_ref()
                        .and_then(|m| m.get(role))
                        .cloned();
                    state.folded_types.remove(&category);
                }
                state.templates.insert(0, template);
                state.team_groups = None;
                state.specialist_groups = None;
                self.product.completions.workflow_choices_changed();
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
                if refresh_links && self.product.connected {
                    self.fetch_templates();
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
        // The visible sidebar is now a consumer of both saved roles and recent runs.
        // A failed read waits for user action instead of retrying on every frame.
        self.load_workflow_choices();
        if self.product.connected
            && self.snapshot_ready
            && self.product.workflows.runs_load == Load::Idle
        {
            self.fetch_runs(None);
        }
        let active = self.workflows_open();
        let state = &mut self.product.workflows;
        let was_open = state.specialists_open;
        let in_team = match state.page.as_ref() {
            Some(Page::Teams) => true,
            Some(Page::Template(_)) => state.editor.as_ref().is_some_and(Editor::is_team),
            Some(Page::Run(id)) => state.runs.get(id).is_some_and(|r| r.team.is_some()),
            _ => false,
        };
        let profile = state
            .editor
            .as_ref()
            .and_then(Editor::profile)
            .filter(|_| active);
        let specialists = profile.is_some() && active;
        let groups = state.sidebar.get_or_insert_with(|| {
            let mut groups: [Vec<(String, usize)>; 3] = Default::default();
            for run in state
                .runs
                .values()
                .filter(|r| !r.archived && r.team.is_none())
            {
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
        let open_team = match &state.page {
            Some(Page::Template(Some(id))) if active && !specialists => Some(id.as_str()),
            _ => None,
        };
        let open_step = state.step_view.as_ref().and(state.selected.as_deref());
        let show_recent = state.show_recent;
        let mut acts = Vec::new();
        let theme = ui.theme();
        // Share the available height. A short section leaves room for expanded steps.
        let budget = sidebar_room(ui.window_size().1);
        let categories = conversation::categories(&self.product.prefs);
        ui.scroll().w_fill().max_h(budget).children(|ui| {
            ui.column()
                .w_fill()
                .px(grid::EDGE)
                .pb(4)
                .gap(1)
                .children(|ui| {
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
                        let selected = active && !specialists && team_page == in_team;
                        ui.key(label, |ui| {
                            ui.row()
                                .w_fill()
                                .h(34)
                                .mt(if team_page { 0. } else { 4. })
                                .items_center()
                                .gap(2)
                                .children(|ui| {
                                    if ui
                                        .action_row(label, Some(selected), |ui, r| {
                                            let share = if selected { 1. } else { 0.25 };
                                            let icon_ink =
                                                theme.muted_foreground.mix(theme.foreground, share);
                                            let row = ui
                                                .row()
                                                .w_fill()
                                                .h(32)
                                                .px(grid::PAD)
                                                .gap(grid::PAD);
                                            let row =
                                                row.items_center().rounded(crate::sidebar::ROUND);
                                            let row = if selected {
                                                crate::sidebar::open_row(row, &theme)
                                            } else {
                                                row.bg(if r.hovered() {
                                                    hover
                                                } else {
                                                    hover.alpha(0.)
                                                })
                                            };
                                            row.children(|ui| {
                                                let icon = assets::icon_color_at(
                                                    ui, icon, false, icon_ink, 16.,
                                                );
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
                        if team_page {
                            conversation::team_tree(
                                ui,
                                runs,
                                &state.templates,
                                &mut state.team_groups,
                                &mut state.folded_teams,
                                open_run,
                                open_team,
                                open_step,
                                state.expanded.as_deref(),
                                hover,
                                &mut acts,
                            );
                            conversation::specialists(
                                ui,
                                categories,
                                &state.templates,
                                &mut state.specialist_groups,
                                &mut state.specialists_open,
                                &mut state.category_draft,
                                &mut state.folded_types,
                                profile,
                                hover,
                                &mut acts,
                            );
                        }
                    }
                    if groups.iter().all(Vec::is_empty) {
                        return;
                    }
                    ui.column().w_fill().gap(0).children(|ui| {
                        for (index, title) in
                            [(0, "workflow.groupAttention"), (1, "workflow.groupRunning")]
                        {
                            let group_runs = &groups[index];
                            if group_runs.is_empty() {
                                continue;
                            }
                            ui.row().px(12).h(30).items_center().children(|ui| {
                                ui.text(assets::t(title))
                                    .text_size(13.)
                                    .font_medium()
                                    .muted();
                            });
                            for (id, done) in group_runs {
                                let run = &runs[id];
                                run_row(
                                    ui,
                                    run,
                                    open_run == Some(run.id.as_str()),
                                    hover,
                                    Some((*done, state.expanded.as_ref() == Some(id), open_step)),
                                    &mut acts,
                                );
                            }
                        }
                        if !groups[2].is_empty() {
                            let label = assets::t("workflow.groupRecent")
                                .replace("{n}", &groups[2].len().to_string());
                            if group_toggle(
                                ui,
                                &label,
                                assets::t("workflow.recentTitle"),
                                groups[2].len(),
                                show_recent,
                                hover,
                            ) {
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
                                        Some((
                                            *done,
                                            state.expanded.as_ref() == Some(id),
                                            open_step,
                                        )),
                                        &mut acts,
                                    );
                                }
                            }
                        }
                    });
                });
        });
        if !was_open
            && self.product.workflows.specialists_open
            && self.product.connected
            && matches!(
                self.product.workflows.templates_load,
                Load::Idle | Load::Failed
            )
        {
            self.fetch_templates();
        }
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
            .filter(|t| !t.profile_only() && t.team.is_some() == teams)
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

    fn load_delivery(&mut self, id: &str) {
        let state = &mut self.product.workflows;
        let Some(run) = state
            .runs
            .get(id)
            .filter(|r| r.team.is_some() && r.status == WorkflowRunStatus::Done)
        else {
            state.delivery = None;
            return;
        };
        let version = run.updated_at;
        if state
            .delivery
            .as_ref()
            .is_some_and(|d| d.run_id == id && d.version == version)
        {
            return;
        }
        state.delivery = None;
        if !self.product.connected || !run.steps.iter().any(|s| s.result.is_some()) {
            return;
        }
        state.delivery_generation += 1;
        let generation = state.delivery_generation;
        state.delivery = Some(DeliveryRead {
            run_id: id.to_owned(),
            version,
            generation,
            failed: false,
            result: None,
        });
        self.rpc(
            "workflows.delivery",
            json!({"runId":id,"runVersion":version}),
            Pending::Workflow(Request::Delivery(generation)),
        );
    }

    fn run_page(&mut self, ui: &mut Ui<'_>, id: &str) {
        if self
            .product
            .workflows
            .step_view
            .as_ref()
            .is_some_and(|view| !view.peek)
        {
            self.workflow_session_page(ui);
            return;
        }
        self.load_delivery(id);
        let state = &mut self.product.workflows;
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
            if run.team.is_some() {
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
                        state.delivery.as_ref().and_then(|d| d.result.as_ref()),
                        state.delivery.as_ref().is_some_and(|d| d.failed),
                        &mut self.math,
                        &mut self.inline_images,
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
                Act::OpenDelivery(href, cwd) => self.open_link_at(&href, cwd),
                Act::RetryDelivery => {
                    if let Some(d) = self.product.workflows.delivery.take() {
                        self.load_delivery(&d.run_id);
                    }
                }
                Act::Rpc(_, _) if !self.product.connected => continue,
                Act::Rpc(method, params) => {
                    let request = if method == "workflows.sendResult" {
                        let Some(id) = params["runId"].as_str() else {
                            continue;
                        };
                        if self
                            .product
                            .pending
                            .values()
                            .any(|p| matches!(p,Pending::Workflow(Request::Return(run)) if run==id))
                        {
                            continue;
                        }
                        Request::Return(id.into())
                    } else if method == "workflows.decide" {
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
                    let agent = self.product.usable_agents().next().map(|a| a.id.clone());
                    if let Some(editor) = self.product.workflows.editor.as_mut() {
                        editor.apply_team(agent.as_deref());
                    }
                }
                Act::AddCategory(name) => {
                    let mut names = conversation::categories(&self.product.prefs).to_vec();
                    names.push(Value::String(name.clone()));
                    self.product.workflows.folded_types.remove(&Some(name));
                    self.pref(conversation::CATEGORIES, Value::Array(names));
                }
                Act::RemoveEmptyCategory(name) => {
                    let names: Vec<_> = conversation::categories(&self.product.prefs)
                        .iter()
                        .filter(|value| value.as_str() != Some(&name))
                        .cloned()
                        .collect();
                    self.pref(conversation::CATEGORIES, Value::Array(names));
                }
                Act::NewSpecialist(category) => {
                    self.open_workflow_page(Page::Template(None), true);
                    let drafts = &mut self.product.workflows.profile_drafts;
                    if let Some(key) = drafts
                        .values()
                        .filter(|t| t.profile_only() && t.updated_at == 0)
                        .find(|t| {
                            let assigned = t.team.as_ref().and_then(|team| {
                                let id = &team.specialists.first()?.id;
                                team.specialist_types.as_ref()?.get(id)
                            });
                            category.is_none() || assigned == category.as_ref()
                        })
                        .map(|t| t.id.clone())
                        && let Some(draft) = drafts.remove(&key)
                        && let Some(role) = draft
                            .team
                            .as_ref()
                            .and_then(|t| t.specialists.first())
                            .map(|s| s.id.clone())
                    {
                        let mut editor = Editor::new(Some(draft));
                        editor.reveal_specialist(role);
                        editor.show_profile();
                        self.product.workflows.editor = Some(editor);
                        continue;
                    }
                    let agent = self.product.usable_agents().next().map(|a| a.id.clone());
                    if let Some(editor) = self.product.workflows.editor.as_mut() {
                        editor.apply_team(agent.as_deref());
                        if let Some(team) = &mut editor.template.team {
                            team.profile_only = Some(true);
                            team.specialists.clear();
                        }
                        editor.new_specialist();
                        if let Some(kind) = category
                            && let Some(team) = editor.template.team.as_mut()
                            && let Some(role) = team.specialists.first()
                        {
                            team.specialist_types
                                .get_or_insert_default()
                                .insert(role.id.clone(), kind);
                        }
                        editor.show_profile();
                    }
                }
                Act::EditSpecialist(id, role) => {
                    self.open_workflow_page(Page::Template(Some(id)), true);
                    if let Some(editor) = self.product.workflows.editor.as_mut() {
                        if let Some(role) = role {
                            editor.reveal_specialist(role);
                        } else {
                            editor.new_specialist();
                        }
                        editor.show_profile();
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

fn sidebar_room(height: f32) -> f32 {
    // Header, search, Usage, settings, device controls and room for projects.
    (height - 352.).min(height * 0.58).clamp(36., 610.)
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

fn group_count(ui: &mut Ui<'_>, count: usize) {
    let theme = ui.theme();
    ui.row()
        .min_w(21)
        .h(19)
        .px(5)
        .center()
        .rounded(7)
        .bg(theme.foreground.alpha(0.055))
        .children(|ui| {
            ui.text(count).tabular_nums(true).muted().text_size(11.5);
        });
}

fn group_toggle(
    ui: &mut Ui<'_>,
    label: &str,
    title: &str,
    count: usize,
    open: bool,
    hover: cpui::Color,
) -> bool {
    let theme = ui.theme();
    let toggle = ui.action_row(label, None, |ui, r| {
        let icon = if open {
            "chevron-down"
        } else {
            "chevron-right"
        };
        ui.row()
            .w_fill()
            .h(32)
            .pl(12)
            .pr(8)
            .gap(7)
            .items_center()
            .rounded(crate::sidebar::ROUND)
            .bg(if r.hovered() { hover } else { hover.alpha(0.) })
            .children(|ui| {
                ui.image(&assets::icon_color_at(
                    ui,
                    icon,
                    false,
                    theme.muted_foreground,
                    14.,
                ))
                .size(14, 14);
                ui.text(title)
                    .text_size(14.)
                    .font_medium()
                    .truncate()
                    .w_fill();
                group_count(ui, count);
            });
    });
    if toggle.hovered() || toggle.focused() {
        ui.tooltip(&toggle, label);
    }
    toggle.clicked()
}

fn child_row(
    ui: &mut Ui<'_>,
    step: &WorkflowStep,
    selected: bool,
    last: bool,
    hover: cpui::Color,
    end: impl FnOnce(&mut Ui<'_>),
) -> cpui::Response {
    let theme = ui.theme();
    ui.action_row(&step.title, Some(selected), |ui, response| {
        let row = ui
            .row()
            .w_fill()
            .h(32)
            .pl(4)
            .pr(10)
            .gap(8)
            .items_center()
            .rounded(crate::sidebar::ROUND);
        let row = if selected {
            crate::sidebar::open_row(row, &theme)
        } else {
            row.bg(if response.hovered() {
                hover
            } else {
                hover.alpha(0.)
            })
        };
        row.children(|ui| {
            let ink = theme.foreground.alpha(0.17);
            ui.canvas(26., 32.).pointer_events_none().paint(|p| {
                p.rect(
                    cpui::Rect::new(15., 0., 1., if last { 17. } else { 32. }),
                    ink,
                );
                p.rect(cpui::Rect::new(16., 16., 10., 1.), ink);
            });
            canvas::sized_mark(
                ui,
                step.agent_id.as_deref().map(arco_proto::harness_of),
                19.,
            );
            ui.text(&step.title).text_size(13.5).truncate().w_fill();
            end(ui);
        });
    })
}

fn run_row(
    ui: &mut Ui<'_>,
    run: &WorkflowRun,
    open: bool,
    hover: cpui::Color,
    tree: Option<(usize, bool, Option<&str>)>,
    acts: &mut Vec<Act>,
) {
    let theme = ui.theme();
    let (done, mut expanded, step_id) = tree.unwrap_or_else(|| (completed(run), false, None));
    let grouped = tree.is_some() && run.team.is_some();
    let title = if grouped {
        run.task
            .as_deref()
            .and_then(|s| s.lines().next())
            .unwrap_or(&run.template.name)
    } else {
        &run.template.name
    };
    let dot = match run.status {
        WorkflowRunStatus::NeedsAttention => theme.warning,
        WorkflowRunStatus::Running => theme.accent,
        WorkflowRunStatus::Done => theme.success,
        WorkflowRunStatus::Stopped => theme.muted_foreground,
    };
    let mut reveal = false;
    ui.row()
        .w_fill()
        .pl(if tree.is_some() { 5 } else { 0 })
        .gap(0)
        .items_center()
        .children(|ui| {
            if tree.is_some() {
                let (glyph, label) = if expanded {
                    ("chevron-down", "sidebar.hideChildren")
                } else {
                    ("chevron-right", "sidebar.showChildren")
                };
                let icon = assets::icon_color_at(ui, glyph, false, theme.muted_foreground, 14.);
                if ui
                    .button(assets::t(label))
                    .icon(&icon)
                    .icon_only()
                    .icon_size(14.)
                    .small()
                    .ghost()
                    .tooltip(assets::t(label))
                    .clicked()
                {
                    expanded = !expanded;
                    reveal = expanded;
                    acts.push(Act::Expand(expanded.then(|| run.id.clone())));
                }
            }
            let response = ui.action_row(title, Some(open), |ui, response| {
                let row = ui
                    .row()
                    .w_fill()
                    .h(if tree.is_some() { 50. } else { 36. })
                    .pl(7)
                    .pr(8)
                    .gap(8)
                    .items_center()
                    .rounded(crate::sidebar::ROUND);
                let row = if open {
                    crate::sidebar::open_row(row, &theme)
                } else {
                    row.bg(if response.hovered() {
                        hover
                    } else {
                        hover.alpha(0.)
                    })
                };
                row.children(|ui| {
                    let glyph = match run.status {
                        WorkflowRunStatus::Done => "circle-check",
                        WorkflowRunStatus::Running => "history",
                        WorkflowRunStatus::Stopped => "ban",
                        WorkflowRunStatus::NeedsAttention => "circle-alert",
                    };
                    ui.image(&assets::icon_color_at(ui, glyph, false, dot, 16.))
                        .size(16, 16);
                    ui.column().w_fill().gap(3).children(|ui| {
                        ui.text(title)
                            .text_size(13.5)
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
                            ui.text(if grouped { folder } else { detail })
                                .text_size(12.)
                                .muted()
                                .w_fill()
                                .truncate();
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
            });
            if grouped {
                ui.tooltip(&response, title);
                ui.context_menu(&response).children(|ui| {
                    if ui.menu_item(assets::t("workflow.archive")).clicked() {
                        acts.push(Act::Rpc(
                            "workflows.archive",
                            json!({"runId":run.id,"archived":true}),
                        ));
                    }
                });
            }
            if response.clicked() && !open {
                acts.push(Act::Open(Page::Run(run.id.clone())));
            }
        });
    if !expanded {
        return;
    }
    let visible = ((sidebar_room(ui.window_size().1) - 50.) / 32.).max(1.) as usize;
    for (i, step) in run.template.steps.iter().enumerate() {
        let status = step_state(run, i, step).map_or(WorkflowStepStatus::Pending, |s| s.status);
        let selected = open && step_id == Some(step.id.as_str());
        let response = child_row(
            ui,
            step,
            selected,
            i + 1 == run.template.steps.len(),
            hover,
            |ui| {
                let ink = canvas::status_color(&theme, status);
                if status == WorkflowStepStatus::Done {
                    ui.image(&assets::icon_color_at(ui, "check", false, ink, 15.))
                        .size(15, 15);
                } else {
                    ui.row()
                        .max_w(90)
                        .px(6)
                        .py(2)
                        .rounded(6)
                        .bg(ink.alpha(0.09))
                        .children(|ui| {
                            ui.text(assets::t(canvas::status_key(status)))
                                .text_size(11.5)
                                .font_medium()
                                .truncate()
                                .text_color(ink.mix(theme.foreground, 0.28));
                        });
                }
            },
        );
        if reveal && i + 1 == visible.min(run.template.steps.len()) {
            ui.scroll_into_view(&response);
        }
        ui.tooltip(
            &response,
            format_args!("{} · {}", step.title, assets::t(canvas::status_key(status))),
        );
        if response.clicked() {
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
            let mut detail = run.cwd.clone();
            if let Some(team) = &run.team
                && let Some(n) = team.context_messages
            {
                let key = if team.context_truncated == Some(true) {
                    "team.contextCut"
                } else {
                    "team.contextCount"
                };
                detail = format!(
                    "{} · {}",
                    assets::t(key).replace("{n}", &n.to_string()),
                    run.cwd
                );
            }
            let context = ui
                .text(&detail)
                .text_size(11.)
                .muted()
                .truncate()
                .w_fill()
                .response();
            ui.tooltip(&context, &detail);
        });
        conversation::send_button(ui, run, connected, acts);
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
                    .text_size(12.)
                    .text_color(theme.danger)
                    .selectable()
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
                        let used = if team_run::is_reviewer(run, step) {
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
    let used = if team_run::is_reviewer(run, step) {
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
    // In a discussion a blank target must not dispatch the user's feedback
    // to every participant. Keep an explicit All action alongside individuals.
    let choose_recipient =
        team && step == arco_proto::rpc::TEAM_SYNTHESIS && def.send_back.len() > 1;
    const ALL: &str = "\0all";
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
                let mut choices = if choose_recipient {
                    vec![("", assets::t("team.pickRecipient"))]
                } else {
                    vec![("", assets::t("mcp.all"))]
                };
                for id in &def.send_back {
                    if let Some(target) = run.template.steps.iter().find(|s| &s.id == id) {
                        choices.push((id.as_str(), target.title.as_str()));
                    }
                }
                if choose_recipient {
                    choices.push((ALL, assets::t("mcp.all")));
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
    let reason = !team
        || (!draft.note.trim().is_empty()
            && (!choose_recipient || draft.target == ALL || def.send_back.contains(&draft.target)));
    ui.row().w_fill().gap(7).justify_end().disabled(!connected).children(|ui|{
        if allow_return
            && ui.button(assets::t("workflow.sendBack")).small().outline().disabled(!reason).clicked()
        {
            let decision=if draft.target.is_empty()||draft.target==ALL{arco_proto::rpc::WorkflowDecision::SendBack}
                else{arco_proto::rpc::WorkflowDecision::SendBackTo{target:draft.target.clone()}};
            let note = draft.note.trim();
            acts.push(Act::Rpc("workflows.decide",json!({
                "runId":run.id,"stepId":step,"decision":decision,"note":(!note.is_empty()).then_some(note),
                "runVersion":version
            })));
        }
        let (label,decision)=if integrate {("team.integrate","integrate")}else if report {("team.acceptReport","accept_report")}else if choose_recipient {("team.acceptConclusion","approve")}else{("workflow.approve","approve")};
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

    pub(super) fn team_run_fixture(id: &str, origin: &str) -> WorkflowRun {
        serde_json::from_value(json!({
            "id":id, "template":{"id":"team", "name":"Fixture team", "updatedAt":7, "steps":[]},
            "cwd":"fixture", "task":"Check the result", "status":"done", "steps":[],
            "team":{"mode":"custom", "members":[], "preview":"fixture", "originThreadId":origin},
            "sendBacks":{}, "attention":[], "archived":false, "createdAt":1, "updatedAt":2
        }))
        .unwrap()
    }

    #[test]
    fn split_origins_load_once_and_accept_reversed_replies() {
        let mut app = Conversation::default();
        app.product.connected = true;
        let first = app.product.next + 1;
        for _ in 0..100 {
            for origin in ["left", "right"] {
                app.selected = origin.into();
                app.load_origin(false);
            }
        }
        assert_eq!(app.product.next, first + 1);
        app.receive_reply(first + 1, json!({"runs":[team_run_fixture("b", "right")]}));
        app.receive_reply(first, json!({"runs":[team_run_fixture("a", "left")]}));
        let state = &app.product.workflows;
        assert!(state.by_origin["left"].contains("a"));
        assert!(state.by_origin["right"].contains("b"));
        assert!(
            state
                .origins
                .entries
                .values()
                .all(|p| p.load == Load::Ready)
        );
        assert_eq!(app.product.next, first + 1);
    }

    #[test]
    fn origin_retry_is_explicit_and_rejects_a_pre_resync_page() {
        let mut app = Conversation::default();
        app.product.connected = true;
        app.selected = "left".into();
        app.load_origin(false);
        let first = app.product.next;
        app.reload_workflows();
        app.load_origin(false);
        let current = app.product.next;
        app.receive_reply(first, json!({"runs":[team_run_fixture("old", "left")]}));
        assert!(app.product.workflows.runs.is_empty());
        app.reject_reply(current, "busy".into(), "busy".into());
        app.selected = "right".into();
        app.load_origin(false);
        app.receive_reply(app.product.next, json!({"runs":[]}));
        app.selected = "left".into();
        let before = app.product.next;
        for _ in 0..100 {
            app.load_origin(false);
        }
        assert_eq!(app.product.next, before);
        app.load_origin(true);
        app.load_origin(true);
        assert_eq!(app.product.next, before + 1);
        app.receive_reply(before + 1, json!({"malformed":true}));
        assert!(app.product.workflows.origins.entries["left"].load == Load::Failed);
        app.load_origin(true);
        app.receive_reply(
            app.product.next,
            json!({"runs":[team_run_fixture("new", "left")]}),
        );
        assert!(app.product.workflows.runs.contains_key("new"));
        assert!(app.product.workflows.origins.entries["right"].load == Load::Ready);
    }

    #[test]
    fn origin_cache_keeps_visible_and_in_flight_pages() {
        let mut pages = Origins::default();
        let pending = pages.begin("pending", false).unwrap();
        let visible = pages.begin("visible", false).unwrap();
        assert!(pages.finish("visible", visible, Load::Ready));
        for index in 0..ORIGIN_CAPACITY * 2 {
            let origin = index.to_string();
            let read = pages.begin(&origin, false).unwrap();
            assert!(pages.finish(&origin, read, Load::Ready));
            assert!(pages.begin("visible", false).is_none());
        }
        assert_eq!(pages.entries.len(), ORIGIN_CAPACITY);
        assert!(pages.finish("pending", pending, Load::Ready));
        assert!(!pages.entries.contains_key("0"));
    }

    #[test]
    fn successful_start_under_settings_settles_only_its_card() {
        let mut app = Conversation::default();
        app.selected = "left".into();
        app.product.settings_page = Some("agents".into());
        app.product.composer.request_focus = false;
        let run = team_run_fixture("a", "left");
        app.product.workflows.quick =
            Some((app.view, Box::new(Editor::new(Some(run.template.clone())))));
        let start = |view| Request::StartedFromChat(view, "team".into(), None, "left".into());
        app.workflow_reply(start(app.view + 1), json!({"run":run}));
        assert!(app.product.workflows.quick.is_some());
        app.workflow_reply(start(app.view), json!({"run":run}));
        assert!(app.product.workflows.quick.is_none());
        assert!(app.product.workflows.by_origin["left"].contains("a"));
        assert!(app.product.workflows.page.is_none());
        assert_eq!(app.product.settings_page.as_deref(), Some("agents"));
        assert!(!app.product.composer.request_focus);
    }

    #[test]
    fn unconfirmed_specialist_start_only_reads_the_original_children() {
        use crate::backend::{Backend, Command};
        let mut app = Conversation::default();
        app.product.connected = true;
        app.selected = "other".into();
        let (backend, mut wire) = Backend::recording();
        app.backend = Some(backend);
        let start =
            Request::StartedFromChat(app.view, "team".into(), Some("tests".into()), "left".into());
        app.product.pending.insert(99, Pending::Workflow(start));
        app.reject_reply(99, "delivery_unknown".into(), "lost".into());
        let Command::Rpc(read, "threads.list", params) = wire.try_recv().unwrap() else {
            panic!("expected a child directory read");
        };
        assert_eq!(params["parentId"], "left");
        app.reject_reply(read, "busy".into(), "busy".into());
        assert!(app.product.workflows.unconfirmed[0].check == Load::Failed);
        app.check_start(0);
        let Command::Rpc(read, "threads.list", _) = wire.try_recv().unwrap() else {
            panic!("expected a child directory retry");
        };
        app.receive_reply(read, json!({"threads":[]}));
        assert!(app.product.workflows.unconfirmed[0].check == Load::Ready);
        assert!(wire.try_recv().is_err());
    }

    #[test]
    fn a_malformed_receipt_is_not_a_rejection_and_reconnect_keeps_the_guard() {
        let mut app = Conversation::default();
        app.product.connected = true;
        let launch = || Request::StartedFromChat(1, "team".into(), None, "left".into());
        app.workflow_failed(&launch(), "bad_request");
        assert!(app.product.workflows.unconfirmed.is_empty());
        app.workflow_reply(launch(), json!({}));
        let read = app.product.next;
        app.workflows_connected();
        app.check_start(0);
        let current = app.product.next;
        assert_ne!(read, current);
        app.receive_reply(read, json!({"runs":[team_run_fixture("stale", "left")]}));
        assert!(app.product.workflows.runs.is_empty());
        app.receive_reply(
            current,
            json!({"runs":[team_run_fixture("accepted", "left")]}),
        );
        assert!(app.product.workflows.runs.contains_key("accepted"));
        assert!(app.product.workflows.unconfirmed[0].check == Load::Ready);
        assert_eq!(app.product.next, current);
    }

    #[test]
    fn specialist_back_restores_new_and_saved_team_edits() {
        for saved in [false, true] {
            let mut app = Conversation::default();
            app.apply_workflow_acts(vec![Act::NewTeam]);
            if saved {
                let mut template = app
                    .product
                    .workflows
                    .editor
                    .as_ref()
                    .unwrap()
                    .template
                    .clone();
                template.updated_at = 7;
                let page = Page::Template(Some(template.id.clone()));
                app.product.workflows.templates.push(template);
                app.open_workflows(page);
            }
            let editor = app.product.workflows.editor.as_mut().unwrap();
            editor.template.name = "Edited team".into();
            let team = editor.template.team.as_mut().unwrap();
            team.specialists[0].prompt = "Keep the local brief".into();
            let mut author = team.author.clone();
            author.next = vec![team.acceptance.id.clone()];
            editor.template.steps = vec![author, team.acceptance.clone()];
            let draft = editor.template.clone();
            app.apply_workflow_acts(vec![Act::NewSpecialist(None)]);
            let profile = app.product.workflows.editor.as_mut().unwrap();
            assert!(profile.profile().is_some());
            profile.template.name = "New profile".into();
            let id = profile.template.id.clone();
            app.open_workflows(Page::Teams);
            let state = &app.product.workflows;
            assert!(state.page == Some(Page::Template(saved.then(|| draft.id.clone()))));
            assert_eq!(state.editor.as_ref().unwrap().template, draft);
            assert_eq!(state.profile_drafts[&id].name, "New profile");
            assert!(state.return_team.is_none());
        }
    }

    #[test]
    fn check_acknowledgement_cannot_submit_on_the_same_frame() {
        use cpui::accesskit::Role;
        struct Guard(Conversation, bool);
        impl cpui::App for Guard {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.1 = self.0.workflow_launch_ready(ui, "team", None, true);
            }
        }
        let mut app = Conversation::default();
        app.product.connected = true;
        app.selected = "left".into();
        app.unconfirmed_start(&Request::StartedFromChat(
            1,
            "team".into(),
            None,
            "left".into(),
        ));
        app.receive_reply(app.product.next, json!({"runs":[]}));
        let last = app.product.next;
        let mut d = crate::test_driver::Driver::with_size(Guard(app, true), 620., 280.);
        assert!(!d.app.1);
        d.click(Role::Button, assets::t("workflow.startChecked"));
        assert!(!d.app.1);
        assert!(d.app.0.product.workflows.unconfirmed.is_empty());
        d.frame();
        assert!(d.app.1);
        assert_eq!(d.app.0.product.next, last);
    }

    #[test]
    fn one_more_keeps_discussion_and_reviewer_limits_independent() {
        use cpui::accesskit::Role;
        struct Controls(WorkflowRun, usize, Vec<Act>);
        impl cpui::App for Controls {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                step_actions(
                    ui,
                    &self.0,
                    &self.0.template.steps[self.1],
                    &self.0.steps[self.1],
                    &mut self.2,
                    &mut BTreeMap::new(),
                    true,
                );
            }
        }
        let mut run = team_run_fixture("r", "left");
        run.status = WorkflowRunStatus::NeedsAttention;
        run.team.as_mut().unwrap().mode = arco_proto::rpc::WorkflowTeamMode::Implementation;
        for (id, used) in [("discussion", 2), ("review", 1)] {
            run.template.steps.push(
                serde_json::from_value(json!({
                    "id":id, "title":id, "kind":"agent", "prompt":"test",
                    "sendBack":["author"], "sendBackLimit":used
                }))
                .unwrap(),
            );
            run.steps.push(
                serde_json::from_value(json!({"stepId":id, "status":"needs_attention",
                "rounds":1, "sentBack":0, "sendBackUsed":used, "feedback":[]}))
                .unwrap(),
            );
            run.attention.push(arco_proto::rpc::WorkflowAttention {
                step_id: id.into(),
                reason: "limit".into(),
                remedy: WorkflowRemedy::RaiseLimit,
            });
        }
        for (index, expected) in [(0, 3), (1, 2)] {
            let mut d = crate::test_driver::Driver::new(Controls(run.clone(), index, Vec::new()));
            d.click(Role::Button, assets::t("workflow.oneMore"));
            assert!(
                matches!(d.app.2.as_slice(), [Act::SetLimit(_, id, limit, _)]
                if *limit == expected && id == &run.steps[index].step_id)
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn short_pane_cards_leave_send_and_multiline_input_in_view() {
        use cpui::accesskit::Role;
        struct Pane(Conversation);
        impl cpui::App for Pane {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                ui.column().fill().gap(0).children(|ui| {
                    ui.row().w_fill().h(48).children(|_| {});
                    ui.spacer();
                    self.0.composer(ui, 12.);
                });
            }
        }
        for height in [260., 320., 460.] {
            let mut app = crate::render_tests::conversation_fixture();
            let origin = app.selected.clone();
            app.split.room = Some(height);
            app.product.connected = true;
            let (backend, _wire) = crate::backend::Backend::recording();
            app.backend = Some(backend);
            app.drafts
                .insert(origin.clone(), "one\ntwo\nthree\nfour".into());
            app.product.composer.attachments.insert(
                origin.clone(),
                vec![arco_proto::ContentBlock::Image {
                    mime_type: "image/png".into(),
                    data: None,
                    uri: None,
                }],
            );
            for id in ["a", "b", "c"] {
                app.workflow_updated(team_run_fixture(id, &origin));
            }
            let mut d = crate::test_driver::Driver::with_size(Pane(app), 600., height);
            for _ in 0..4 {
                d.frame();
            }
            for (role, key) in [
                (Role::MultilineTextInput, "native.messageLabel"),
                (Role::Button, "composer.send"),
            ] {
                let bounds = d.node(role, assets::t(key)).bounds().unwrap();
                assert!(
                    bounds.y0 >= 48. && bounds.y1 <= f64::from(height) && bounds.height() > 0.,
                    "{key} at height {height}: {bounds:?}"
                );
            }
            assert_eq!(d.app.0.drafts[&origin], "one\ntwo\nthree\nfour");
        }
    }

    #[cfg(windows)]
    #[test]
    fn long_workflow_lists_leave_room_for_project_navigation() {
        struct Sidebar(Conversation, f32);
        impl cpui::App for Sidebar {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let hover = ui.theme().surface;
                ui.column().fill().gap(0).children(|ui| {
                    // Header, search, Usage and a footer with device controls.
                    ui.row().w_fill().h(160).children(|_| {});
                    self.0.workflow_sidebar(ui, hover);
                    self.1 = ui.column().fill().children_with_response(|_| {}).1.rect().h;
                    ui.row().w_fill().h(84).children(|_| {});
                });
            }
        }
        let mut app = Conversation::default();
        app.apply_workflow_acts(vec![Act::NewTeam]);
        let template = app.product.workflows.editor.take().unwrap().template;
        app.product.workflows.page = None;
        app.product.workflows.specialists_open = true;
        for index in 0..20 {
            let mut t = template.clone();
            t.id = format!("team-{index}");
            let mut team = team_run_fixture(&format!("run-{index}"), "origin");
            team.template.id.clone_from(&t.id);
            app.product.workflows.templates.push(t);
            app.workflow_updated(team);
            let mut plain = team_run_fixture(&format!("plain-{index}"), "origin");
            plain.team = None;
            plain.status = WorkflowRunStatus::Running;
            app.workflow_updated(plain);
        }
        let mut d = crate::test_driver::Driver::with_size(Sidebar(app, 0.), 286., 460.);
        for _ in 0..4 {
            d.frame();
        }
        assert!(d.app.1 >= 90., "project list was only {} px high", d.app.1);
        assert!(d.app.0.product.workflows.specialist_groups.is_some());
        d.app
            .0
            .workflow_reply(Request::Deleted("team-0".into()), json!({}));
        assert!(d.app.0.product.workflows.specialist_groups.is_none());
        d.frame();
    }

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
