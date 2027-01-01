//! The template editor: the canvas, an inspector for the selected step, and the start form.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
};

use arco_proto::{
    ConfigCategory, ConfigOption,
    rpc::{WorkflowStep, WorkflowStepKind, WorkflowTeamMode, WorkflowTemplate},
};
use cpui::Ui;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Page, Request,
    canvas::{self, Canvas, Edit, Hit},
};
use crate::{Conversation, application::Pending, assets};

mod inspector;
mod policy;
use inspector::{branch, inspector};
mod launch;
pub(super) use launch::LaunchDraft;
mod team;

/// What the host said about a team launch, for one project, mode and set of models.
#[derive(Default)]
pub(crate) enum TeamCheck {
    #[default]
    Idle,
    Checking(Option<std::sync::Arc<arco_proto::rpc::WorkflowTeamPreview>>),
    Ready(std::sync::Arc<arco_proto::rpc::WorkflowTeamPreview>),
    /// The reason, and whether the host is too old for teams.
    Failed(String, bool),
}

struct PreviewInputs {
    params: arco_proto::rpc::WorkflowTeamPreviewParams,
    accounts: Vec<(String, Option<String>)>,
}

fn new_id(prefix: &str) -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let now = crate::wall_time::now_ms();
    format!("{prefix}-{now:x}{:x}", NEXT.fetch_add(1, Ordering::Relaxed))
}

struct Removed {
    step: WorkflowStep,
    link: Option<String>,
    index: usize,
    start: Vec<String>,
    edges: Vec<(Vec<String>, Vec<String>)>,
}

/// Free space kept below a launch card, so its Run button never touches the window's bar.
const LAUNCH_MARGIN: f32 = 18.;

/// Model menus are scoped to the editor's current project and account.
const OPTIONS_CWD: char = '\u{1f}';

struct PendingMenu {
    generation: u64,
    preview: Option<u64>,
}

#[derive(Default)]
struct StepOptions {
    choices: Vec<ConfigOption>,
    load: Option<&'static str>,
}

pub(crate) struct Editor {
    removed: Option<Box<Removed>>,
    gesture: canvas::Gesture,
    panel: bool,
    link_error: bool,
    pub(super) template: WorkflowTemplate,
    selected: Option<String>,
    wide_prompt: bool,
    focus_prompt: bool,
    run_field: Option<cpui::Response>,
    focus_run: bool,
    parallel: Option<Vec<String>>,
    edit_template: bool,
    switch_template: Option<String>,
    options: HashMap<String, StepOptions>,
    options_pending: HashMap<String, PendingMenu>,
    prepare_effort: Option<(String, String)>,
    start_open: bool,
    cwd: String,
    task: String,
    include_context: bool,
    launch_settings: bool,
    scope: Option<String>,
    supplements: BTreeMap<String, String>,
    isolate: bool,
    /// Analysis by default; the user chooses implementation for each run.
    profile: Option<String>,
    specialist: Option<String>,
    team_mode: arco_proto::rpc::WorkflowTeamMode,
    strategy: policy::Strategy,
    shared_team: Option<String>,
    share_error: bool,
    team_role: Option<String>,
    /// The chosen role's card is scrolled to and focused once, as after a click on the route.
    team_reveal: bool,
    /// Offsets for the route, member list and combined narrow layout, respectively.
    team_offsets: [f32; 3],
    pub(super) restore_team_scroll: bool,
    /// The height a launch card may take on its page, measured; zero where it is not on one.
    launch_space: f32,
    /// The launch card's height without its roster, as last drawn.
    launch_rest: f32,
    /// Where the launch page ends, above the window's own bar.
    launch_bottom: f32,
    /// Each role's model before a choice for this launch.
    team_base: BTreeMap<String, String>,
    /// The agent each team note was written for; a note goes to that agent only.
    supplement_agents: BTreeMap<String, String>,
    /// The folder the role menus were read for. Models and access can differ per project.
    options_cwd: String,
    /// The signed-in account each agent's menus were read for. Another account reads them again.
    options_accounts: HashMap<String, Option<String>>,
    team_check: TeamCheck,
    /// The request generation of the preview being read.
    pub(super) team_generation: u64,
    team_models: BTreeMap<String, String>,
    /// The token of the preview the user confirmed. Any change of the preview clears it.
    team_ack: Option<String>,
    preview_inputs: Option<PreviewInputs>,
    preview_due: Option<std::time::Instant>,
    /// Roles whose note for this run is unfolded. The notes live in `supplements`.
    team_notes: std::collections::BTreeSet<String>,
    /// Roles whose settings are unfolded in the team editor.
    team_open: std::collections::BTreeSet<String>,
}

enum Act {
    Save {
        then_start: bool,
    },
    Options {
        agent: String,
        prepare: bool,
    },
    Back,
    /// A team starts from its confirmed preview, never by saving again.
    Start(Value),
}

impl Editor {
    pub(super) fn is_team(&self) -> bool {
        self.template.team.is_some()
    }

    /// Reopen the saved custom cards while keeping quick launches on their original default.
    pub(super) fn show_saved_team(&mut self) {
        if self.template.team.as_ref().and_then(|t| t.custom) == Some(true)
            && !self.template.steps.is_empty()
        {
            self.team_mode = WorkflowTeamMode::Custom;
            self.selected = self
                .template
                .steps
                .iter()
                .rev()
                .find(|s| s.next.is_empty())
                .map(|s| s.id.clone());
            self.team_role = self.selected.clone();
        }
    }

    pub(super) fn show_profile(&mut self) {
        self.profile = self.team_role.clone();
    }
    pub(super) fn specialist_id(&self) -> Option<&str> {
        self.specialist.as_deref()
    }
    pub(super) fn profile(&self) -> Option<(&str, &str)> {
        Some((&self.template.id, self.profile.as_deref()?))
    }

    pub(super) fn reveal_specialist(&mut self, id: String) {
        if let Some(team) = &self.template.team {
            self.team_mode = team
                .specialist_modes
                .as_ref()
                .and_then(|m| m.get(&id))
                .copied()
                .unwrap_or(WorkflowTeamMode::Analysis);
            self.team_open.insert(id.clone());
            self.team_role = Some(id);
            self.team_reveal = true;
        }
    }

    pub(super) fn start_team_preview(&mut self) {
        self.start_open = self.is_team();
        self.focus_run = self.start_open;
    }
    pub(crate) fn new(template: Option<WorkflowTemplate>) -> Self {
        let template = template.unwrap_or_else(|| WorkflowTemplate {
            id: new_id("wf"),
            name: assets::t("workflow.untitled").to_owned(),
            start: Vec::new(),
            steps: Vec::new(),
            updated_at: 0,
            team: None,
        });
        Self {
            removed: None,
            gesture: Default::default(),
            panel: false,
            link_error: false,
            selected: template.steps.first().map(|s| s.id.clone()),
            wide_prompt: false,
            focus_prompt: false,
            run_field: None,
            focus_run: false,
            parallel: None,
            edit_template: false,
            switch_template: None,
            template,
            options: HashMap::new(),
            options_pending: HashMap::new(),
            prepare_effort: None,
            start_open: false,
            cwd: String::new(),
            task: String::new(),
            include_context: true,
            launch_settings: false,
            scope: None,
            supplements: BTreeMap::new(),
            isolate: false,
            profile: None,
            specialist: None,
            team_mode: arco_proto::rpc::WorkflowTeamMode::Analysis,
            strategy: Default::default(),
            shared_team: None,
            share_error: false,
            team_role: None,
            team_reveal: false,
            team_offsets: [0.; 3],
            restore_team_scroll: false,
            launch_space: 0.,
            launch_rest: 0.,
            launch_bottom: 0.,
            team_base: BTreeMap::new(),
            supplement_agents: BTreeMap::new(),
            options_cwd: String::new(),
            options_accounts: HashMap::new(),
            team_check: TeamCheck::Idle,
            team_generation: 0,
            team_models: BTreeMap::new(),
            team_ack: None,
            preview_inputs: None,
            preview_due: None,
            team_notes: Default::default(),
            team_open: Default::default(),
        }
    }

    /// A preview answer for the request it was asked with. A late one changes nothing.
    pub(super) fn team_preview(
        &mut self,
        generation: u64,
        reply: Result<arco_proto::rpc::WorkflowTeamPreview, (String, bool)>,
    ) {
        let TeamCheck::Checking(_) = &self.team_check else {
            return;
        };
        if generation == 0 || generation != self.team_generation {
            return;
        }
        if let Ok(preview) = &reply {
            // The model each role has without a choice for this launch, to go back to.
            for member in &preview.members {
                if self.team_models.contains_key(&member.role_id) {
                    continue;
                }
                if let Some((_, model)) = member.options.iter().find(|(id, _)| id.contains("model"))
                {
                    self.team_base
                        .insert(member.role_id.clone(), canvas::display_model(model));
                }
            }
        }
        self.team_check = match reply {
            Ok(preview) => TeamCheck::Ready(std::sync::Arc::new(preview)),
            Err((message, upgrade)) => TeamCheck::Failed(message, upgrade),
        };
    }

    /// The menus of `agent` belong to the account they were read with. Signed in to another one,
    /// the agent may offer other models: they are read again and nothing of the earlier read is
    /// offered meanwhile.
    pub(super) fn scope_account(&mut self, agent: &str, account: Option<String>) {
        if self.options_accounts.get(agent) == Some(&account) {
            return;
        }
        if self
            .options_accounts
            .insert(agent.to_owned(), account)
            .is_some()
        {
            let prefix = format!("{agent}{OPTIONS_CWD}");
            self.options
                .retain(|k, _| k != agent && !k.starts_with(&prefix));
            self.options_pending
                .retain(|k, _| k != agent && !k.starts_with(&prefix));
        }
    }

    /// The host refused a team launch, as when an agent's access changed since the preview: the
    /// preview is checked again and the user confirms what holds now.
    pub(super) fn launch_refused(&mut self) {
        if self.template.team.is_some() {
            self.team_check = TeamCheck::Idle;
            self.team_ack = None;
        }
    }

    pub(super) fn unchanged(&self, draft: &WorkflowTemplate) -> bool {
        self.template == *draft && !self.start_open
    }

    /// Compare against the submitted draft. The executable graph can differ from the template.
    pub(super) fn launched(&self, run: &WorkflowTemplate, draft: &WorkflowTemplate) -> bool {
        self.unchanged(draft) && draft.id == run.id && draft.updated_at == run.updated_at
    }

    pub(super) fn saved(&mut self, draft: &WorkflowTemplate, template: &WorkflowTemplate) -> bool {
        if self.template.id != draft.id || self.template.updated_at != draft.updated_at {
            return false;
        }
        let unchanged = self.unchanged(draft);
        if let (Some(links), Some(sent), Some(saved)) = (
            self.template
                .team
                .as_mut()
                .and_then(|t| t.specialist_links.as_mut()),
            draft
                .team
                .as_ref()
                .and_then(|t| t.specialist_links.as_ref()),
            template
                .team
                .as_ref()
                .and_then(|t| t.specialist_links.as_ref()),
        ) {
            for (id, key) in links {
                if sent.get(id) == Some(key)
                    && let Some(new) = saved.get(id)
                {
                    key.clone_from(new);
                }
            }
        }
        self.template.updated_at = template.updated_at;
        unchanged
    }

    pub(super) fn reset_options(&mut self) {
        self.prepare_effort = None;
        self.options_pending.clear();
        self.options.clear();
    }

    /// Only the editor that issued a read can consume it. Returning to a previous
    /// project or account creates a fresh generation even when the menu key repeats.
    fn begin_options(&mut self, menu: String, preview: Option<u64>) -> Option<u64> {
        Self::begin_menu(&mut self.options_pending, menu, preview)
    }

    fn begin_menu(
        pending: &mut HashMap<String, PendingMenu>,
        menu: String,
        preview: Option<u64>,
    ) -> Option<u64> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let std::collections::hash_map::Entry::Vacant(entry) = pending.entry(menu) else {
            return None;
        };
        let generation = NEXT.fetch_add(1, Ordering::Relaxed);
        entry.insert(PendingMenu {
            generation,
            preview,
        });
        Some(generation)
    }

    pub(super) fn options_reply(&mut self, generation: u64, value: &Value) {
        let Some(menu) = self
            .options_pending
            .iter()
            .find_map(|(k, p)| (p.generation == generation).then(|| k.clone()))
        else {
            return;
        };
        let pending = self.options_pending.remove(&menu).unwrap();
        self.options_loaded(menu.clone(), value);
        if pending.preview == Some(self.team_generation)
            && self.start_open
            && self.options.get(&menu).is_some_and(|m| m.load.is_none())
        {
            self.launch_refused();
            self.strategy.confirmed = None;
        }
    }

    pub(crate) fn options_loaded(&mut self, menu: String, value: &Value) {
        let (agent, selected) = menu
            .split_once(OPTIONS_CWD)
            .map_or((menu.as_str(), None), |(agent, model)| (agent, Some(model)));
        let entry = self.options.entry(menu.clone()).or_default();
        let Ok(mut options) = Vec::<ConfigOption>::deserialize(&value["options"]) else {
            entry.load = Some("common.retry");
            return;
        };
        if let Some(model) = selected {
            // A session-less catalogue can describe the default model instead of the requested one.
            if value["needsSession"] == true
                || (!options.is_empty()
                    && !options
                        .iter()
                        .any(|o| o.category == ConfigCategory::Model && o.current_value == model))
            {
                entry.choices.clear();
                entry.load = Some(if value["needsSession"] == true {
                    "composer.loadOptions"
                } else {
                    "common.retry"
                });
                return;
            }
        }
        options.retain(|o| {
            matches!(
                o.category,
                ConfigCategory::Model | ConfigCategory::ThoughtLevel
            ) || super::access_option(o)
        });
        crate::options::localize(&mut options);
        if arco_proto::harness_of(agent) == "magpie" {
            for mode in options.iter_mut().filter(|o| o.id == "mode") {
                mode.name = assets::t("access.title").into();
                for choice in &mut mode.choices {
                    let key = match choice.value.as_str() {
                        "read-only" => "team.access.read",
                        "auto" | "ask" => "access.ask",
                        "accept-edits" => "access.edits",
                        // Some Magpie builds use the same wire ID for workspace-only access.
                        "full-access" if choice.name.eq_ignore_ascii_case("Workspace Access") => {
                            if choice.description.as_deref()
                                == Some(
                                    "Edit project files. Ask before each PowerShell, desktop or MCP action.",
                                )
                            {
                                choice.description =
                                    Some(assets::t("team.workspaceAccessHint").into());
                            }
                            "team.workspaceAccess"
                        }
                        "full-access" if choice.name.eq_ignore_ascii_case("Full Access") => {
                            "team.fullAccess"
                        }
                        _ => continue,
                    };
                    choice.name = assets::t(key).into();
                }
            }
        }
        entry.choices = options;
        entry.load = (value["needsSession"] == true).then_some("composer.loadOptions");
    }

    #[cfg(test)]
    pub(crate) fn team_for_test(&mut self, implementation: bool, start: bool, task: &str) {
        self.team_mode = if implementation {
            arco_proto::rpc::WorkflowTeamMode::Implementation
        } else {
            arco_proto::rpc::WorkflowTeamMode::Analysis
        };
        self.start_open = start;
        self.task = task.into();
    }

    #[cfg(test)]
    pub(crate) fn open_role_for_test(&mut self, id: &str) {
        self.team_open.insert(id.to_owned());
        self.team_role = Some(id.to_owned());
    }

    #[cfg(test)]
    pub(crate) fn fixed_reviews_for_test(&mut self, count: u32) {
        self.strategy.review = arco_proto::rpc::TeamReview::Fixed(count);
    }

    #[cfg(test)]
    pub(crate) fn note_for_test(&mut self, role: &str, text: &str) {
        self.supplements.insert(role.into(), text.into());
        self.team_notes.insert(role.into());
        // As typing does: the note is for the role's agent of the moment.
        let agent = self.template.team.as_ref().and_then(|t| {
            std::iter::once(&t.coordinator)
                .chain(&t.specialists)
                .chain([&t.author, &t.verifier, &t.reviewer])
                .find(|s| s.id == role)
                .and_then(|s| s.agent_id.clone())
        });
        if let Some(agent) = agent {
            self.supplement_agents.insert(role.into(), agent);
        }
    }

    /// Where the launch page ends, above the window's own bar.
    #[cfg(test)]
    pub(crate) fn launch_bottom_for_test(&self) -> f32 {
        self.launch_bottom
    }

    /// The role's agent changed after its note was written, as by editing the team.
    #[cfg(test)]
    pub(crate) fn note_agent_for_test(&mut self, role: &str, agent: &str) {
        self.supplement_agents.insert(role.into(), agent.into());
    }

    #[cfg(test)]
    pub(crate) fn acknowledge_for_test(&mut self) -> bool {
        match &self.team_check {
            TeamCheck::Ready(preview) => {
                self.team_ack = Some(preview.token.clone());
                true
            }
            _ => false,
        }
    }

    #[cfg(test)]
    pub(crate) fn select(&mut self, id: &str) {
        self.selected = Some(id.to_owned());
        self.panel = true;
    }

    fn step_mut(&mut self, id: &str) -> Option<&mut WorkflowStep> {
        self.template.steps.iter_mut().find(|s| s.id == id)
    }

    fn blank(kind: WorkflowStepKind, agent: Option<String>, title: &str) -> WorkflowStep {
        WorkflowStep {
            id: new_id("s"),
            title: title.to_owned(),
            kind,
            prompt: String::new(),
            agent_id: if kind == WorkflowStepKind::Agent {
                agent
            } else {
                None
            },
            options: BTreeMap::new(),
            next: Vec::new(),
            send_back: Vec::new(),
            send_back_limit: 3,
            carry_feedback: true,
            x: 0.,
            y: 0.,
        }
    }

    /// A new step after the selected one: it takes over the selected step's next steps.
    fn add_after(&mut self, kind: WorkflowStepKind, agent: Option<String>) {
        self.removed = None;
        self.gesture = Default::default();
        let title = if kind == WorkflowStepKind::Human {
            assets::t("workflow.approval").to_owned()
        } else {
            format!(
                "{} {}",
                assets::t("workflow.agentStep"),
                self.template.steps.len() + 1
            )
        };
        let mut step = Self::blank(kind, agent, &title);
        let id = step.id.clone();
        if let Some(anchor) = self.selected.clone().and_then(|a| {
            self.step_mut(&a)
                .map(|s| std::mem::replace(&mut s.next, vec![id.clone()]))
        }) {
            step.next = anchor;
        }
        self.template.steps.push(step);
        self.selected = Some(id);
    }

    /// A new step beside `id`: the same steps before and after it, so both run at once.
    fn add_beside(&mut self, id: &str, left: bool, fallback: Option<&str>) {
        let Some(index) = self.template.steps.iter().position(|s| s.id == id) else {
            return;
        };
        let anchor = &self.template.steps[index];
        let mut step = Self::blank(
            WorkflowStepKind::Agent,
            anchor
                .agent_id
                .clone()
                .or_else(|| fallback.map(str::to_owned)),
            &format!(
                "{} {}",
                assets::t("workflow.branch"),
                self.template.steps.len() + 1
            ),
        );
        step.next = anchor.next.clone();
        // Ordinary branches keep their configured scope. A new team member gets its
        // own permission choices and must appear in the next launch preview.
        if !self.is_team() {
            step.options.clone_from(&anchor.options);
        } else if let Some(model) = anchor.options.get("model") {
            step.options.insert("model".into(), model.clone());
        }
        let new = step.id.clone();
        for other in &mut self.template.steps {
            if other.next.iter().any(|n| n == id) {
                other.next.push(new.clone());
            }
        }
        self.template.steps.insert(index + usize::from(!left), step);
        self.removed = None;
        self.gesture = Default::default();
        self.template.start.clear();
        self.selected = Some(new);
    }

    /// Removing a step keeps a chain connected: a lone predecessor takes over its next steps.
    fn remove(&mut self, id: &str) {
        let Some(index) = self.template.steps.iter().position(|s| s.id == id) else {
            return;
        };
        let gone = self.template.steps.remove(index);
        let edges = self
            .template
            .steps
            .iter()
            .map(|s| (s.next.clone(), s.send_back.clone()))
            .collect();
        for step in &mut self.template.steps {
            if step.next.iter().any(|n| n == id) {
                step.next = if step.next.len() == 1 {
                    gone.next.clone()
                } else {
                    step.next.iter().filter(|n| *n != id).cloned().collect()
                };
            }
            step.send_back.retain(|b| b != id);
        }
        let invalid: Vec<_> = self
            .template
            .steps
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.send_back.is_empty())
            .map(|(i, s)| (i, ancestors(&self.template.steps, &s.id)))
            .collect();
        for (i, earlier) in invalid {
            self.template.steps[i]
                .send_back
                .retain(|s| earlier.contains(s));
        }
        self.removed = Some(Box::new(Removed {
            link: self
                .template
                .team
                .as_mut()
                .and_then(|t| t.specialist_links.as_mut()?.remove(id)),
            step: gone,
            index,
            edges,
            start: std::mem::take(&mut self.template.start),
        }));
        self.gesture = Default::default();
        self.selected = None;
        self.panel = false;
    }

    fn undo_remove(&mut self) {
        let Some(removed) = self.removed.take() else {
            return;
        };
        // Restore only topology, retaining text, options and moves made since deletion.
        for (step, (next, back)) in self.template.steps.iter_mut().zip(removed.edges) {
            step.next = next;
            step.send_back = back;
        }
        self.template.start = removed.start;
        if let Some(key) = removed.link
            && let Some(t) = &mut self.template.team
        {
            t.specialist_links
                .get_or_insert_default()
                .insert(removed.step.id.clone(), key);
        }
        self.selected = Some(removed.step.id.clone());
        self.template.steps.insert(removed.index, removed.step);
        self.gesture = Default::default();
        self.link_error = false;
    }

    fn connect(&mut self, from: &str, to: &str, back: bool) -> bool {
        let steps = &self.template.steps;
        if from == to || !steps.iter().any(|s| s.id == to) {
            return false;
        }
        let Some(index) = steps.iter().position(|s| s.id == from) else {
            return false;
        };
        let earlier = ancestors(steps, from);
        if back {
            let step = &mut self.template.steps[index];
            if !earlier.contains(to) && !step.send_back.iter().any(|id| id == to) {
                return false;
            }
            inspector::toggle(&mut step.send_back, to);
        } else {
            if earlier.contains(to) {
                return false;
            }
            let steps = &mut self.template.steps;
            if let Some(i) = steps[index].next.iter().position(|s| s == to) {
                let removed = steps[index].next.remove(i);
                if steps.iter().any(|s| {
                    !s.send_back.is_empty() && {
                        let upstream = ancestors(steps, &s.id);
                        s.send_back.iter().any(|target| !upstream.contains(target))
                    }
                }) {
                    steps[index].next.insert(i, removed);
                    return false;
                }
            } else {
                steps[index].next.push(to.to_owned());
            }
            self.template.start.clear();
        }
        self.removed = None;
        true
    }

    fn handle(&mut self, ui: &mut Ui<'_>, hit: Hit, agent: Option<&str>) {
        self.link_error = false;
        self.gesture.actions = matches!(&hit,Hit::Card(id) if self.gesture.pick.is_none()
            && (!self.gesture.actions || self.selected.as_ref() != Some(id)));
        if !matches!(hit, Hit::Card(_)) {
            self.gesture.pick = None;
        }
        match hit {
            Hit::Card(id) => {
                self.selected = Some(id);
                self.panel = true;
            }
            Hit::Edit(Edit::Pick(id, back)) => {
                self.gesture.pick = back.map(|back| (id.clone(), back));
                self.selected = Some(id);
            }
            Hit::Limit(id, limit) => {
                if let Some(step) = self.step_mut(&id) {
                    step.send_back_limit = limit;
                }
                self.selected = Some(id);
            }
            Hit::Edit(Edit::Move(id, x, y)) => {
                if let Some(step) = self.step_mut(&id) {
                    step.x = x.into();
                    step.y = y.into();
                }
                self.selected = Some(id);
            }
            Hit::Edit(Edit::Link(from, to, back)) => {
                self.link_error = !self.connect(&from, &to, back);
                self.selected = Some(from);
            }
            Hit::Edit(Edit::Beside(id, left)) => self.add_beside(&id, left, agent),
            Hit::Edit(Edit::After(id)) => {
                let provider = self
                    .step_mut(&id)
                    .and_then(|s| s.agent_id.clone())
                    .or_else(|| agent.map(str::to_owned));
                self.selected = Some(id);
                self.add_after(WorkflowStepKind::Agent, provider);
            }
            Hit::Edit(Edit::Delete(id)) => self.remove(&id),
            Hit::Edit(Edit::Prompt(id)) => {
                self.selected = Some(id);
                self.panel = true;
                self.focus_prompt = true;
            }
            Hit::Edit(Edit::Model(id)) => {
                self.selected = Some(id);
                self.panel = true;
            }
        }
        ui.request_repaint();
    }

    fn parallel_titles(&self) -> Vec<String> {
        let steps = &self.template.steps;
        // The start form needs reachability for every agent, including paths through human steps.
        let mut parents: HashMap<&str, Vec<&str>> = HashMap::new();
        for step in steps {
            for next in &step.next {
                parents.entry(next).or_default().push(&step.id);
            }
        }
        let agents: Vec<_> = steps
            .iter()
            .filter(|s| s.kind == WorkflowStepKind::Agent)
            .map(|s| {
                let mut seen = HashSet::new();
                let mut pending = vec![s.id.as_str()];
                while let Some(id) = pending.pop() {
                    if let Some(previous) = parents.get(id) {
                        for &parent in previous {
                            if seen.insert(parent) {
                                pending.push(parent);
                            }
                        }
                    }
                }
                (s, seen)
            })
            .collect();
        agents
            .iter()
            .filter(|(a, pa)| {
                agents.iter().any(|(b, pb)| {
                    a.id != b.id && !pa.contains(b.id.as_str()) && !pb.contains(a.id.as_str())
                })
            })
            .map(|(s, _)| s.title.clone())
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Starter {
    Fix,
    Review,
}

impl Editor {
    fn apply_starter(&mut self, starter: Starter, agent: Option<&str>) {
        if !self.template.steps.is_empty() {
            return;
        }
        let parallel = starter == Starter::Review;
        let (name, titles, prompts) = if parallel {
            (
                "workflow.reviewFlow",
                ["workflow.codeReview", "workflow.testReview"],
                ["workflow.codePrompt", "workflow.testPrompt"],
            )
        } else {
            (
                "workflow.fixFlow",
                ["workflow.diagnose", "workflow.fix"],
                ["workflow.diagnosePrompt", "workflow.fixPrompt"],
            )
        };
        if self.template.name.trim().is_empty()
            || self.template.name == assets::t("workflow.untitled")
        {
            self.template.name = assets::t(name).into();
        }
        let [mut first, mut second] = [0, 1].map(|i| {
            let mut s = Self::blank(
                WorkflowStepKind::Agent,
                agent.map(str::to_owned),
                assets::t(titles[i]),
            );
            s.prompt = assets::t(prompts[i]).into();
            s
        });
        let mut approval = Self::blank(
            WorkflowStepKind::Human,
            None,
            assets::t("workflow.approval"),
        );
        approval.prompt = assets::t("workflow.approvalPrompt").into();
        if parallel {
            first.next.push(approval.id.clone());
            approval.send_back.push(first.id.clone());
        } else {
            first.next.push(second.id.clone());
        }
        second.next.push(approval.id.clone());
        approval.send_back.push(second.id.clone());
        self.selected = Some(first.id.clone());
        self.template.start.clear();
        self.template.steps = vec![first, second, approval];
        self.removed = None;
    }
}

fn choice(
    ui: &mut Ui<'_>,
    label: &'static str,
    hint: &'static str,
    icon: &str,
    ink: cpui::Color,
) -> bool {
    let theme = ui.theme();
    ui.action_row(assets::t(label), None, |ui, r| {
        ui.row()
            .w_fill()
            .p(13)
            .gap(12)
            .items_center()
            .rounded(14)
            .bg(theme.surface)
            .border(
                1,
                if r.hovered() || r.focused() {
                    ink
                } else {
                    theme.border
                },
            )
            .children(|ui| {
                ui.column()
                    .w(36)
                    .h(36)
                    .center()
                    .rounded(10)
                    .bg(ink.alpha(0.10))
                    .children(|ui| {
                        ui.image(&assets::icon_color_at(ui, icon, false, ink, 19.))
                            .size(19, 19);
                    });
                ui.column().w_fill().gap(3).children(|ui| {
                    ui.text(assets::t(label)).font_medium().text_size(14.);
                    ui.text(assets::t(hint)).muted().text_size(12.).w_fill();
                });
                ui.image(&assets::icon_color_at(
                    ui,
                    "arrow-right",
                    false,
                    theme.muted_foreground,
                    16.,
                ))
                .size(16, 16);
            });
    })
    .clicked()
}

fn first_step(ui: &mut Ui<'_>, editor: &mut Editor, agent: Option<&str>) {
    let theme = ui.theme();
    let width = ui.available_width();
    ui.column()
        .w(width)
        .pt(40)
        .pb(24)
        .items_center()
        .children(|ui| {
            ui.column()
                .w_fill()
                .max_w(460)
                .px(16)
                .gap(10)
                .children(|ui| {
                    ui.text(assets::t("workflow.emptyTemplate"))
                        .font_semibold()
                        .text_size(17.);
                    if choice(
                        ui,
                        "workflow.addAgentStep",
                        "workflow.agentHint",
                        "bot",
                        theme.accent,
                    ) {
                        editor.add_after(WorkflowStepKind::Agent, agent.map(str::to_owned));
                        editor.panel = true;
                        editor.focus_prompt = true;
                    }
                    if choice(
                        ui,
                        "workflow.addHumanStep",
                        "workflow.humanHint",
                        "hand",
                        theme.warning,
                    ) {
                        editor.add_after(WorkflowStepKind::Human, None);
                        editor.panel = true;
                        editor.focus_prompt = true;
                    }
                    ui.row().pt(10).children(|ui| {
                        ui.text(assets::t("workflow.starters"))
                            .font_semibold()
                            .text_size(14.);
                    });
                    // A saved flow stays a flow: a team is a new template, made from the list.
                    if !editor.is_team()
                        && editor.template.updated_at == 0
                        && choice(
                            ui,
                            "team.starter",
                            "team.starterHint",
                            "layers",
                            theme.accent,
                        )
                    {
                        editor.apply_team(agent);
                    }
                    if choice(
                        ui,
                        "workflow.fixFlow",
                        "workflow.fixHint",
                        "circle-check",
                        theme.success,
                    ) {
                        editor.apply_starter(Starter::Fix, agent);
                    }
                    if choice(
                        ui,
                        "workflow.reviewFlow",
                        "workflow.reviewHint",
                        "git-branch",
                        theme.accent,
                    ) {
                        editor.apply_starter(Starter::Review, agent);
                    }
                });
        });
}

impl Conversation {
    fn can_save_template(&self, id: &str) -> bool {
        self.product.connected && !self.product.pending.values().any(|p| {
            Request::writing_template(p) == Some(id)
                || matches!(p, Pending::Workflow(Request::Started(rev, _)) if *rev == self.product.workflows.revision)
        })
    }

    pub(super) fn template_page(&mut self, ui: &mut Ui<'_>) {
        let Some(mut editor) = self.product.workflows.editor.take() else {
            self.open_workflows(Page::List);
            return;
        };
        let agents: Vec<(String, String)> = self
            .product
            .usable_agents()
            .map(|a| (a.id.clone(), a.name.clone()))
            .collect();
        let can_save = self.can_save_template(&editor.template.id);
        let mut remove_profile = false;
        // A team runs only as saved: its preview is bound to that revision.
        let saved = self.product.workflows.templates.contains(&editor.template);
        let isolates = self.full_access();
        let mut acts = Vec::new();
        let mut prepare_menu = None;
        let theme = ui.theme();
        ui.column()
            .fill()
            .bg(canvas::board(&theme))
            .gap(0)
            .children(|ui| {
                if editor.template.team.is_some() {
                    if let Some(id) = editor.profile.clone() {
                        if let Some(team) = editor
                            .template
                            .team
                            .as_ref()
                            .filter(|t| t.profile_only == Some(true))
                            && let Some(s) = team.specialists.first()
                        {
                            editor.template.name.clone_from(&s.title);
                        }
                        let standalone = editor.template.profile_only();
                        let incomplete = standalone
                            && editor
                                .template
                                .team
                                .as_ref()
                                .and_then(|t| t.specialists.first())
                                .is_none_or(|s| {
                                    s.title.trim().is_empty()
                                        || s.prompt.trim().is_empty()
                                        || s.agent_id.is_none()
                                });
                        super::toolbar(ui, |ui| {
                            if assets::button(ui, "arrow-left", assets::t("team.hub")) {
                                acts.push(Act::Back);
                            }
                            ui.text(assets::t("team.role.specialist")).font_semibold();
                            ui.text(&editor.template.name).muted().truncate().w_fill();
                            if standalone && editor.template.updated_at != 0 && can_save {
                                let icon = assets::icon_color_at(
                                    ui,
                                    "trash-2",
                                    false,
                                    theme.muted_foreground,
                                    15.,
                                );
                                let trigger = ui
                                    .button(assets::t("team.removeSpecialist"))
                                    .small()
                                    .icon(&icon)
                                    .icon_only()
                                    .ghost()
                                    .tooltip(assets::t("team.removeSpecialist"))
                                    .response();
                                ui.dropdown_menu(&trigger).children(|ui| {
                                    ui.column().w(260).p(9).children(|ui| {
                                        ui.text(assets::t("team.profileRemove"))
                                            .w_fill()
                                            .text_size(12.);
                                    });
                                    remove_profile =
                                        ui.menu_item(assets::t("team.removeSpecialist")).clicked();
                                    ui.menu_item(assets::t("common.cancel"));
                                });
                            }
                            if ui
                                .button(assets::t("common.save"))
                                .small()
                                .primary()
                                .disabled(saved || !can_save || incomplete)
                                .clicked()
                            {
                                acts.push(Act::Save { then_start: false });
                            }
                        });
                        ui.key(("profile", &id, editor.template.id.clone()), |ui| {
                            ui.scroll().fill().children(|ui| {
                                ui.column()
                                    .w_fill()
                                    .items_center()
                                    .px(16)
                                    .pb(28)
                                    .children(|ui| {
                                        if incomplete {
                                            ui.text(assets::t("team.profileRequired"))
                                                .muted()
                                                .text_size(12.);
                                        }
                                        prepare_menu = team::profile(
                                            ui,
                                            &mut editor,
                                            &id,
                                            &agents,
                                            &self.product.workflows.templates,
                                            super::conversation::categories(&self.product.prefs),
                                        );
                                    });
                            });
                        });
                        return;
                    }
                    if editor.start_open {
                        // The window's caption buttons keep their strip. The card scrolls below
                        // it, so neither its Cancel nor its Run is ever under them or cut off.
                        ui.row().w_fill().h(40).drag_window().children(|_| {});
                        // What the page has below the caption strip and above the window's own
                        // bar, measured: the card's roster takes what is left of it.
                        let page = ui
                            .column()
                            .fill()
                            .children_with_response(|ui| {
                                ui.scroll().fill().children(|ui| {
                                    ui.column()
                                        .w_fill()
                                        .px(16)
                                        .pb(LAUNCH_MARGIN)
                                        .items_center()
                                        .children(|ui| {
                                            ui.column().w_fill().max_w(720).children(|ui| {
                                                let ready = self.workflow_launch_ready(
                                                    ui,
                                                    &editor.template.id,
                                                    None,
                                                    can_save,
                                                );
                                                if self.launch_card(ui, &mut editor, ready, true) {
                                                    editor.start_open = false;
                                                    acts.push(Act::Start(editor.run_params(false)));
                                                }
                                            });
                                        });
                                });
                            })
                            .1
                            .rect();
                        editor.launch_space = page.h - LAUNCH_MARGIN;
                        editor.launch_bottom = page.y + page.h;
                        return;
                    }
                    let empty = editor.team_mode == WorkflowTeamMode::Custom
                        && editor.template.steps.is_empty();
                    team_header(ui, &mut editor, can_save, saved, empty, &mut acts);
                    ui.row()
                        .w_fill()
                        .px(16)
                        .pb(8)
                        .items_center()
                        .flex_wrap()
                        .gap(12)
                        .children(|ui| {
                            if team::mode_switch(ui, &mut editor.team_mode) {
                                if editor.team_mode == WorkflowTeamMode::Custom
                                    && let Some(team) = editor.template.team.as_mut()
                                    && team.custom != Some(true)
                                {
                                    team.custom_coordination.get_or_insert(true);
                                }
                                editor.team_models.clear();
                                editor.strategy = Default::default();
                                editor.team_check = TeamCheck::Idle;
                                editor.team_ack = None;
                                editor.shared_team = None;
                                editor.team_role = if editor.team_mode == WorkflowTeamMode::Custom {
                                    editor.selected.clone()
                                } else {
                                    None
                                };
                                editor.team_reveal = false;
                                editor.gesture = Default::default();
                            }
                            if let Some(team) = editor.template.team.as_mut() {
                                let custom = editor.team_mode == WorkflowTeamMode::Custom;
                                let mut enabled = team.coordinates_custom();
                                if custom
                                    && ui
                                        .checkbox(
                                            &mut enabled,
                                            assets::t("team.customCoordination"),
                                        )
                                        .changed()
                                {
                                    team.custom_coordination = Some(enabled);
                                    editor.shared_team = None;
                                    editor.team_role = editor.selected.clone();
                                    editor.team_reveal = false;
                                }
                                if !custom || enabled {
                                    let mut on = team.consensus == Some(true);
                                    ui.checkbox(&mut on, assets::t("team.consensus"));
                                    if on != (team.consensus == Some(true)) {
                                        team.consensus = Some(on);
                                        editor.shared_team = None;
                                    }
                                }
                            }
                        });
                    prepare_menu = team::page(
                        &self.product.workflows.templates,
                        ui,
                        &mut editor,
                        &agents,
                        super::conversation::categories(&self.product.prefs),
                    );
                    return;
                }
                if !editor.start_open {
                    header(ui, &mut editor, &agents, can_save, &mut acts);
                }
                if !editor.start_open && !editor.template.steps.is_empty() {
                    let pick = editor.gesture.pick.as_ref().map(|(_, back)| *back);
                    let key = match pick {
                        Some(true) => "workflow.pickBack",
                        Some(false) => "workflow.pickNext",
                        None if editor.link_error => "workflow.invalidLink",
                        _ => "workflow.graphHint",
                    };
                    ui.row()
                        .w_fill()
                        .h(30)
                        .gap(8)
                        .justify_center()
                        .items_center()
                        .children(|ui| {
                            ui.text(assets::t(key))
                                .text_size(12.)
                                .truncate()
                                .text_color(if pick == Some(true) || editor.link_error {
                                    theme.danger
                                } else if pick.is_some() {
                                    theme.accent
                                } else {
                                    theme.muted_foreground
                                });
                            if pick.is_some() && assets::button(ui, "x", assets::t("common.cancel"))
                            {
                                editor.gesture.pick = None;
                            }
                        });
                }
                if editor.start_open {
                    ui.column().fill().center().px(16).children(|ui| {
                        ui.column().w_fill().max_w(720).children(|ui| {
                            let ready =
                                self.workflow_launch_ready(ui, &editor.template.id, None, can_save);
                            if self.launch_card(ui, &mut editor, ready, true) {
                                editor.start_open = false;
                                acts.push(Act::Save { then_start: true });
                            }
                        });
                    });
                    return;
                }
                let width = ui.available_width();
                let compact = width < 760. * theme.text_scale.clamp(1., 1.25);
                if editor.panel
                    && !ui.has_overlay()
                    && editor.gesture.pick.is_none()
                    && (compact || !editor.gesture.actions)
                    && ui.input().preedit.is_empty()
                    && ui.take_key(cpui::Key::Escape)
                {
                    if editor.wide_prompt {
                        editor.wide_prompt = false;
                    } else {
                        editor.panel = false;
                    }
                }
                ui.row().fill().gap(0).children(|ui| {
                    if !compact || !editor.panel || editor.selected.is_none() {
                        let mut hits = Vec::new();
                        ui.scroll().both_axes().fill().children(|ui| {
                            if editor.template.steps.is_empty() {
                                first_step(ui, &mut editor, agents.first().map(|a| a.0.as_str()));
                                return;
                            }
                            let canvas = Canvas {
                                steps: &editor.template.steps,
                                run: None,
                                reveal: false,
                                selected: editor.selected.as_deref().filter(|_| {
                                    editor.gesture.actions
                                        || editor.gesture.pick.is_some()
                                        || editor.panel
                                }),
                                editing: true,
                                connected: self.product.connected,
                            };
                            canvas.show(ui, &mut hits, Some(&mut editor.gesture), |_, _, _| {});
                        });
                        for hit in hits {
                            editor.handle(ui, hit, agents.first().map(|a| a.0.as_str()));
                        }
                    }
                    if editor.panel
                        && let Some(selected) = editor.selected.clone()
                    {
                        let panel_w = if compact {
                            width
                        } else if editor.wide_prompt {
                            (width * 0.46).min(620.).max(350.)
                        } else {
                            (width * 0.34).clamp(336., 408.)
                        };
                        let panel_h = (self.conversation_height(ui) - 177.).max(120.);
                        ui.column()
                            .w(panel_w)
                            .h_fill()
                            .bg(theme.surface)
                            .border(1, theme.border)
                            .gap(0)
                            .children(|ui| {
                                ui.row()
                                    .w_fill()
                                    .px(14)
                                    .h(48)
                                    .gap(7)
                                    .items_center()
                                    .children(|ui| {
                                        let count = editor.template.steps.len();
                                        if compact {
                                            let choices: Vec<_> = editor
                                                .template
                                                .steps
                                                .iter()
                                                .map(|s| (s.id.as_str(), s.title.as_str()))
                                                .collect();
                                            let mut picked = selected.as_str();
                                            if ui
                                                .select(&mut picked, &choices)
                                                .aria_label(assets::t("workflow.properties"))
                                                .w_fill()
                                                .changed()
                                            {
                                                editor.selected = Some(picked.to_owned());
                                            }
                                        } else {
                                            ui.text(assets::t("workflow.properties"))
                                                .font_semibold()
                                                .text_size(14.)
                                                .w_fill();
                                            if let Some(at) = editor
                                                .template
                                                .steps
                                                .iter()
                                                .position(|s| s.id == selected)
                                            {
                                                ui.text(format_args!("{} / {count}", at + 1))
                                                    .tabular_nums(true)
                                                    .text_size(12.)
                                                    .muted();
                                            }
                                            if let Some((i, n)) =
                                                branch(&editor.template.steps, &selected)
                                            {
                                                ui.text(format_args!(
                                                    "{} {i}/{n}",
                                                    assets::t("workflow.branch")
                                                ))
                                                .muted()
                                                .text_size(11.);
                                            }
                                        }
                                        if assets::button(ui, "x", assets::t("common.close")) {
                                            editor.panel = false;
                                        }
                                    });
                                ui.separator();
                                ui.key(&selected, |ui| {
                                    ui.scroll().w_fill().max_h(panel_h).children(|ui| {
                                        ui.column().w_fill().p(16).children(|ui| {
                                            let mut controls = theme;
                                            controls.font_size = 13.;
                                            controls.control_height = 30.;
                                            ui.with_theme(controls, |ui| {
                                                inspector(ui, &mut editor, &agents, &mut acts)
                                            });
                                        });
                                    });
                                });
                            });
                    }
                });
            });
        if let Some(team) = &mut editor.template.team {
            if !editor.template.steps.is_empty() {
                team.custom = Some(true);
            } else if team.custom == Some(true) {
                team.custom = Some(false);
            }
        }
        if remove_profile {
            self.rpc(
                "workflows.deleteTemplate",
                json!({"templateId":editor.template.id}),
                Pending::Workflow(Request::Deleted(editor.template.id.clone())),
            );
            self.open_workflows(Page::Teams);
            return;
        }
        let mut back = false;
        for act in acts {
            match act {
                Act::Save { then_start } => {
                    self.product.workflows.revision += 1;
                    let revision = self.product.workflows.revision;
                    let start = then_start.then(|| editor.run_params(isolates));
                    let params = json!({ "template": editor.template });
                    self.rpc(
                        "workflows.saveTemplate",
                        params,
                        Pending::Workflow(Request::Saved {
                            revision,
                            draft: Box::new(editor.template.clone()),
                            start,
                        }),
                    );
                }
                Act::Options { agent, prepare } => {
                    if self.product.connected
                        && let Some(id) = editor.begin_options(agent.clone(), None)
                    {
                        let cwd = &editor.options_cwd;
                        self.rpc(
                            "agents.options",
                            json!({"agentId": agent, "prepare": prepare,
                                "cwd": (!cwd.is_empty()).then_some(cwd)}),
                            Pending::Workflow(Request::Options(id)),
                        );
                    }
                }
                Act::Back => back = true,
                Act::Start(params) => {
                    self.rpc(
                        "workflows.start",
                        params,
                        Pending::Workflow(Request::Started(
                            self.product.workflows.revision,
                            Box::new(editor.template.clone()),
                        )),
                    );
                }
            }
        }
        self.send_team_requests(&mut editor, prepare_menu.as_deref());
        let team = editor.is_team();
        self.product.workflows.editor = Some(editor);
        if back {
            self.open_workflows(if team { Page::Teams } else { Page::List });
        }
    }
}

fn header(
    ui: &mut Ui<'_>,
    editor: &mut Editor,
    agents: &[(String, String)],
    can_save: bool,
    acts: &mut Vec<Act>,
) {
    super::toolbar(ui, |ui| {
        let divider = ui.theme().border;
        if assets::button(ui, "arrow-left", assets::t("workflow.templates")) {
            acts.push(Act::Back);
        }
        assets::arco_mark(ui, 22.);
        ui.text_input(&mut editor.template.name)
            .unframed()
            .w_fill()
            .aria_label(assets::t("workflow.name"));
        graph_tools(ui, editor, agents);
        if editor.template.steps.is_empty() {
            return;
        }
        ui.row().w(1).h(18).bg(divider).children(|_| {});
        if ui
            .button(assets::t("common.save"))
            .small()
            .disabled(!can_save)
            .clicked()
        {
            acts.push(Act::Save { then_start: false });
        }
        if ui
            .button(assets::t("workflow.run"))
            .primary()
            .small()
            .disabled(!can_save)
            .clicked()
        {
            editor.start_open = true;
            editor.focus_run = true;
            editor.parallel = None;
        }
    });
}

fn graph_tools(ui: &mut Ui<'_>, editor: &mut Editor, agents: &[(String, String)]) {
    let divider = ui.theme().border;
    if editor.removed.is_some() && assets::button(ui, "undo-2", assets::t("common.undo")) {
        editor.undo_remove();
    }
    if editor.template.steps.is_empty() {
        return;
    }
    ui.row().w(1).h(18).bg(divider).children(|_| {});
    let compact = ui.available_width() < 635. * ui.theme().text_scale;
    let plus = assets::icon_color_at(ui, "plus", false, ui.theme().foreground, 13.);
    let first_agent = agents.first().map(|a| a.0.clone());
    let add = |ui: &mut Ui<'_>, label: &'static str, name: &str| {
        let icon = assets::icon_color_at(ui, name, false, ui.theme().muted_foreground, 15.);
        let b = ui.button(assets::t(label)).ghost().small();
        if compact {
            b.icon(&icon)
                .icon_only()
                .tooltip(assets::t(label))
                .clicked()
        } else {
            b.icon(&plus).clicked()
        }
    };
    if add(ui, "workflow.addAgentStep", "bot") {
        editor.add_after(WorkflowStepKind::Agent, first_agent);
        editor.panel = true;
        editor.focus_prompt = true;
    }
    if add(ui, "workflow.addHumanStep", "hand") {
        editor.add_after(WorkflowStepKind::Human, None);
        editor.panel = true;
        editor.focus_prompt = true;
    }
    if editor.selected.is_some() {
        if assets::button(ui, "settings", assets::t("workflow.properties")) {
            editor.gesture.actions = false;
            editor.panel = !editor.panel;
        }
    }
    let arrange = assets::t("workflow.arrange");
    if if compact {
        assets::button(ui, "layers", arrange)
    } else {
        ui.button(arrange).small().ghost().clicked()
    } {
        for step in &mut editor.template.steps {
            step.x = 0.;
            step.y = 0.;
        }
        editor.gesture = Default::default();
    }
}

/// The toolbar of a team: its name, Save and Run. Run saves unsaved edits first.
fn team_header(
    ui: &mut Ui<'_>,
    editor: &mut Editor,
    can_save: bool,
    saved: bool,
    empty: bool,
    acts: &mut Vec<Act>,
) {
    super::toolbar(ui, |ui| {
        let theme = ui.theme();
        if assets::button(ui, "arrow-left", assets::t("workflow.templates")) {
            acts.push(Act::Back);
        }
        assets::arco_mark(ui, 22.);
        ui.text_input(&mut editor.template.name)
            .unframed()
            .w_fill()
            .aria_label(assets::t("workflow.name"));
        ui.row()
            .h(22)
            .px(8)
            .gap(4)
            .rounded_full()
            .bg(theme.accent.alpha(0.1))
            .items_center()
            .children(|ui| {
                ui.image(&assets::icon_color_at(
                    ui,
                    "layers",
                    false,
                    theme.accent,
                    13.,
                ))
                .size(13, 13);
                ui.text(assets::t("team.starter"))
                    .text_size(11.5)
                    .font_semibold()
                    .text_color(theme.accent);
            });
        ui.row().w(1).h(18).bg(theme.border).children(|_| {});
        if ui
            .button(assets::t("common.save"))
            .small()
            .disabled(
                !can_save
                    || saved
                    || (empty
                        && editor.template.team.as_ref().and_then(|t| t.custom) != Some(false)),
            )
            .clicked()
        {
            acts.push(Act::Save { then_start: false });
        }
        if ui
            .button(assets::t("workflow.run"))
            .primary()
            .small()
            .disabled(!can_save || empty)
            .clicked()
        {
            if !saved {
                acts.push(Act::Save { then_start: false });
            }
            editor.start_open = true;
            editor.focus_run = true;
        }
    });
}

impl Conversation {
    /// Previews and option reads that a team card asked for while it was drawn.
    pub(super) fn send_team_requests(&mut self, editor: &mut Editor, prepare_menu: Option<&str>) {
        if !self.product.connected {
            return;
        }
        if editor
            .preview_due
            .is_some_and(|due| std::time::Instant::now() >= due)
            && matches!(editor.team_check, TeamCheck::Checking(_))
            && !self
                .product
                .pending
                .values()
                .any(|p| matches!(p, Pending::Workflow(Request::TeamPreview(_))))
            && let Some(input) = &editor.preview_inputs
            && input.params.mode == editor.team_mode
            && input.params.cwd == editor.cwd
            && input.params.models == editor.team_models
            && input.params.policy == editor.strategy.current(editor.team_mode)
        {
            editor.preview_due = None;
            self.product.workflows.team_generation += 1;
            let generation = self.product.workflows.team_generation;
            editor.team_generation = generation;
            self.rpc(
                "workflows.previewTeam",
                json!(input.params),
                Pending::Workflow(Request::TeamPreview(generation)),
            );
        }
        if editor.template.team.is_some() && editor.options_cwd != editor.cwd {
            // Models and access are read for the project of this launch.
            editor.reset_options();
            editor.options_cwd.clone_from(&editor.cwd);
        }
        let Some(team) = &editor.template.team else {
            return;
        };
        let custom = editor.team_mode == WorkflowTeamMode::Custom;
        // Launch previews already carry the saved settings. Only opening an override
        // needs the agent's menu, which can itself start an ACP session.
        let mut agents: Vec<String> = if let Some(id) = &editor.profile {
            team.specialists
                .iter()
                .filter(|s| s.id == *id)
                .filter_map(|s| s.agent_id.clone())
                .collect()
        } else if editor.start_open {
            match &editor.team_check {
                TeamCheck::Ready(preview) => preview
                    .members
                    .iter()
                    .filter(|m| editor.team_notes.contains(&m.role_id))
                    .filter_map(|m| m.agent_id.clone())
                    .collect(),
                _ => Vec::new(),
            }
        } else if custom {
            editor
                .template
                .steps
                .iter()
                .chain(
                    std::iter::once(&team.coordinator)
                        .chain(&team.specialists)
                        .filter(|_| team.coordinates_custom()),
                )
                .filter_map(|s| s.agent_id.clone())
                .collect()
        } else {
            std::iter::once(&team.coordinator)
                .chain(&team.specialists)
                .chain([&team.author, &team.verifier, &team.reviewer])
                .filter_map(|s| s.agent_id.clone())
                .collect()
        };
        agents.sort();
        agents.dedup();
        for agent in agents {
            let account = self
                .product
                .agents
                .iter()
                .find(|a| a.id == agent)
                .and_then(|a| {
                    if arco_proto::harness_of(&a.id) == "antigravity" {
                        a.auth.email.clone()
                    } else {
                        a.auth.account.clone()
                    }
                });
            editor.scope_account(&agent, account);
            let prepare = prepare_menu == Some(&agent);
            if (prepare || !editor.options.contains_key(&agent))
                && let Some(id) = editor.begin_options(agent.clone(), None)
            {
                let cwd = (!editor.cwd.is_empty()).then_some(editor.cwd.as_str());
                self.rpc(
                    "agents.options",
                    json!({"agentId": agent, "cwd": cwd, "prepare": prepare}),
                    Pending::Workflow(Request::Options(id)),
                );
            }
        }
        if let Some((agent, model)) = editor.prepare_effort.take()
            && editor.start_open
            && let TeamCheck::Ready(preview) = &editor.team_check
            && preview.mode == editor.team_mode
            && crate::sidebar::path_key(&preview.cwd) == crate::sidebar::path_key(&editor.cwd)
            && preview.models == editor.team_models
        {
            let key = format!("{agent}{OPTIONS_CWD}{model}");
            if let Some(id) = editor.begin_options(key.clone(), Some(editor.team_generation)) {
                editor.options.remove(&key);
                self.rpc(
                    "agents.options",
                    json!({"agentId":agent,"cwd":editor.cwd,
                    "selected":{"model":model},"prepare":true}),
                    Pending::Workflow(Request::Options(id)),
                );
            }
        }
        // A provider can offer different reasoning levels for each model on the same account.
        let Some(team) = &editor.template.team else {
            return;
        };
        let fixed = std::iter::once(&team.coordinator)
            .chain(&team.specialists)
            .chain([&team.author, &team.verifier, &team.reviewer]);
        for step in fixed
            .filter(|s| {
                !custom
                    || team.coordinates_custom()
                        && (s.id == team.coordinator.id
                            || team.specialists.iter().any(|r| r.id == s.id))
            })
            .chain(editor.template.steps.iter().filter(|_| custom))
        {
            let open = editor.team_open.contains(&step.id);
            if !open || editor.start_open {
                continue;
            }
            let Some(agent) = &step.agent_id else {
                continue;
            };
            let Some(model) = editor.options.get(agent).and_then(|o| {
                o.choices
                    .iter()
                    .find(|o| o.category == ConfigCategory::Model)
            }) else {
                continue;
            };
            let Some(key) = team::selected_model_key(step, model) else {
                continue;
            };
            let prepare = prepare_menu == Some(&key);
            if !prepare && editor.options.contains_key(&key) {
                continue;
            }
            let selected = &step.options[&model.id];
            let Some(id) = Editor::begin_menu(&mut editor.options_pending, key.clone(), None)
            else {
                continue;
            };
            self.rpc(
                "agents.options",
                json!({"agentId": agent, "cwd": (!editor.cwd.is_empty()).then_some(&editor.cwd),
                    "selected": {(model.id.clone()): selected}, "prepare": prepare}),
                Pending::Workflow(Request::Options(id)),
            );
            editor.options.remove(&key);
        }
    }
}

impl Editor {
    fn run_params(&self, isolates: bool) -> Value {
        if self.template.team.is_some() {
            return self.team_params();
        }
        let steps: BTreeMap<_, _> = self
            .supplements
            .iter()
            .filter(|(id, text)| {
                !text.trim().is_empty()
                    && self
                        .template
                        .steps
                        .iter()
                        .any(|s| s.id == id.as_str() && s.kind == WorkflowStepKind::Agent)
            })
            .collect();
        let task = if steps.is_empty() {
            json!(self.task)
        } else {
            json!({"shared":(!self.task.trim().is_empty()).then_some(&self.task),"steps":steps})
        };
        json!({
            "templateId": self.template.id,
            "templateUpdatedAt": self.template.updated_at,
            "cwd": self.cwd,
            "task": task,
            "isolateParallel": isolates && self.isolate && !self.parallel_titles().is_empty()
        })
    }
}

/// Steps that lead to `id`, directly or through other steps.
fn ancestors(steps: &[WorkflowStep], id: &str) -> HashSet<String> {
    let mut found = HashSet::new();
    let mut pending = vec![id.to_owned()];
    while let Some(current) = pending.pop() {
        for step in steps {
            if step.next.contains(&current) && found.insert(step.id.clone()) {
                pending.push(step.id.clone());
            }
        }
    }
    found
}

#[cfg(test)]
mod starter_tests {
    use super::*;

    #[test]
    fn one_save_per_template_preserves_edits_and_advances_the_revision() {
        let mut app = Conversation::default();
        app.open_workflows(Page::Template(None));
        app.product.connected = true;
        let state = &mut app.product.workflows;
        let editor = state.editor.as_mut().unwrap();
        editor.add_after(WorkflowStepKind::Human, None);
        let mut saved = editor.template.clone();
        app.product.pending.insert(
            1,
            Pending::Workflow(Request::Saved {
                revision: state.revision,
                draft: Box::new(saved.clone()),
                start: None,
            }),
        );
        editor.template.name = "Edited".into();
        assert!(!app.can_save_template(&saved.id));
        assert!(app.can_save_template("other"));
        saved.updated_at = 2;
        app.receive_reply(1, json!({"template":saved}));
        assert!(app.can_save_template(&saved.id));
        let edited = &app.product.workflows.editor.as_ref().unwrap().template;
        assert_eq!(edited.name, "Edited");
        assert_eq!(edited.updated_at, 2);
    }

    #[test]
    fn a_delayed_start_keeps_edits_made_after_saving() {
        let mut app = Conversation::default();
        app.open_workflows(Page::Template(None));
        let state = &mut app.product.workflows;
        let revision = state.revision;
        let editor = state.editor.as_mut().unwrap();
        editor.add_after(WorkflowStepKind::Human, None);
        let draft = editor.template.clone();
        let mut saved = draft.clone();
        saved.updated_at = 1;
        assert!(editor.saved(&draft, &saved));
        editor.template.name = "Keep this edit".into();
        let step = &saved.steps[0].id;
        app.workflow_reply(
            Request::Started(revision, Box::new(saved.clone())),
            json!({"run":{
                "id":"r", "template":saved, "cwd":"repo", "status":"needs_attention",
                "steps":[{"stepId":step, "status":"awaiting_decision", "rounds":1,
                          "sentBack":0, "sendBackUsed":0, "feedback":[]}],
                "sendBacks":{}, "attention":[], "archived":false, "createdAt":1, "updatedAt":1
            }}),
        );
        let state = &app.product.workflows;
        assert!(state.runs.contains_key("r"));
        assert_eq!(
            state.editor.as_ref().unwrap().template.name,
            "Keep this edit"
        );
    }

    #[test]
    fn ordinary_parallel_branches_keep_their_explicit_read_scope() {
        let mut editor = Editor::new(None);
        editor.add_after(WorkflowStepKind::Agent, Some("codex".into()));
        let anchor = &mut editor.template.steps[0];
        anchor.options = BTreeMap::from([
            ("permissions".into(), ":read-only".into()),
            ("approvalPolicy".into(), "never".into()),
        ]);
        let id = anchor.id.clone();
        editor.add_beside(&id, false, None);
        assert_eq!(
            editor.template.steps[0].options,
            editor.template.steps[1].options
        );
    }

    #[test]
    fn custom_team_start_protects_edits_and_siblings_start_without_permissions() {
        let mut e = Editor::new(None);
        e.apply_team(Some("codex"));
        e.team_mode = WorkflowTeamMode::Custom;
        e.add_after(WorkflowStepKind::Agent, Some("codex".into()));
        e.template.team.as_mut().unwrap().custom = Some(true);
        e.template.updated_at = 42;
        let anchor = &mut e.template.steps[0];
        anchor.options = BTreeMap::from([
            ("model".into(), "astra".into()),
            ("approvalPolicy".into(), "never".into()),
            ("permissions".into(), ":danger-full-access".into()),
            ("other_access".into(), "unrestricted".into()),
        ]);
        let id = anchor.id.clone();
        let submitted = e.template.clone();
        let mut run = submitted.clone();
        run.steps[0].options.insert("effort".into(), "high".into());
        assert!(e.launched(&run, &submitted));
        e.add_beside(&id, false, None);
        assert!(!e.launched(&run, &submitted));
        assert_eq!(
            e.template.steps[1].options,
            BTreeMap::from([("model".into(), "astra".into())])
        );
        assert_eq!(e.template.steps[0].options, submitted.steps[0].options);
    }

    #[test]
    fn custom_steps_survive_reopen_and_switching_back_to_builtin_modes() {
        let mut editor = Editor::new(None);
        editor.apply_team(Some("magpie"));
        editor.team_mode = WorkflowTeamMode::Custom;
        editor.apply_starter(Starter::Review, Some("magpie"));
        editor.template.team.as_mut().unwrap().custom = Some(true);
        editor.template.updated_at = 7;
        let saved: WorkflowTemplate = serde_json::from_value(json!(&editor.template)).unwrap();
        let mut reopened = Editor::new(Some(saved));
        assert_eq!(reopened.team_mode, WorkflowTeamMode::Analysis);
        reopened.team_mode = WorkflowTeamMode::Implementation;
        assert!(reopened.template.team.is_some());
        reopened.team_mode = WorkflowTeamMode::Custom;
        assert_eq!(reopened.template, editor.template);
        let last = reopened.template.steps.last().unwrap().id.clone();
        reopened.remove(&last);
        reopened.undo_remove();
        assert_eq!(reopened.template, editor.template);
    }

    #[test]
    fn parallel_branches_respect_human_dependencies_and_joins() {
        let mut e = Editor::new(None);
        e.apply_starter(Starter::Review, Some("codex"));
        let titles = e.parallel_titles();
        e.selected = Some(e.template.steps[2].id.clone());
        e.add_after(WorkflowStepKind::Agent, Some("codex".into()));
        assert_eq!(e.parallel_titles(), titles);
    }

    #[test]
    fn option_failures_are_retryable_and_distinct_from_empty_choices() {
        let mut e = Editor::new(None);
        let id = e.begin_options("codex".into(), None).unwrap();
        e.options_reply(id, &Value::Null);
        assert!(e.options_pending.is_empty());
        assert_eq!(e.options["codex"].load, Some("common.retry"));
        e.options_loaded("codex".into(), &json!({"options":[]}));
        assert!(e.options["codex"].choices.is_empty() && e.options["codex"].load.is_none());
    }

    #[test]
    fn team_effort_must_belong_to_the_requested_model() {
        let mut e = Editor::new(None);
        let key = format!("magpie{OPTIONS_CWD}fable");
        let menu = format!("magpie{OPTIONS_CWD}fable");
        e.options_loaded(key.clone(), &json!({"options":[
            {"id":"model","name":"Model","category":"model","currentValue":"other","choices":[]},
            {"id":"effort","name":"Effort","category":"thought_level","currentValue":"low",
             "choices":[{"value":"low","name":"Low"}]}
        ]}));
        assert!(e.options[&menu].choices.is_empty());
        assert_eq!(e.options[&menu].load, Some("common.retry"));
        e.options_loaded(key, &json!({"options":[],"needsSession":false}));
        assert!(e.options[&menu].load.is_none());
    }

    #[test]
    fn menus_belong_to_the_project_and_account_they_were_read_for() {
        let mut e = Editor::new(None);
        let reply = json!({"options":[]});
        e.scope_account("codex", Some("a".into()));
        let old = e.begin_options("codex".into(), None).unwrap();
        e.scope_account("codex", Some("b".into()));
        e.scope_account("codex", Some("a".into()));
        let second = e.begin_options("codex".into(), None).unwrap();
        e.options_reply(old, &Value::Null);
        assert!(e.options.is_empty());
        assert_eq!(e.options_pending["codex"].generation, second);
        e.reset_options();
        let last = e.begin_options("codex".into(), None).unwrap();
        e.options_reply(last, &reply);
        e.options_reply(second, &Value::Null);
        assert!(e.options["codex"].load.is_none());
        let mut other = Editor::new(None);
        let own = other.begin_options("codex".into(), None).unwrap();
        other.options_reply(last, &reply);
        assert_eq!(other.options_pending["codex"].generation, own);
    }

    #[test]
    fn partial_permissions_survive_failed_preparation() {
        let mut e = Editor::new(None);
        e.options_loaded(
            "kiro".into(),
            &json!({"needsSession":true,"options":[
                {"id":"permissions","name":"Permissions","category":"mode","currentValue":"ask",
                 "choices":[{"name":"Ask","value":"ask"}]}
            ]}),
        );
        assert_eq!(e.options["kiro"].load, Some("composer.loadOptions"));
        e.options_loaded("kiro".into(), &Value::Null);
        assert_eq!(e.options["kiro"].load, Some("common.retry"));
        assert_eq!(e.options["kiro"].choices[0].current_value, "ask");
    }

    #[test]
    fn undo_restores_links_without_overwriting_later_edits() {
        let mut e = Editor::new(None);
        e.apply_starter(Starter::Fix, Some("codex"));
        let mut expected = e.template.clone();
        e.remove(&expected.steps[1].id);
        assert_eq!(e.template.steps[0].next, [expected.steps[2].id.clone()]);
        e.template.steps[0].title = "Edited".into();
        expected.steps[0].title = "Edited".into();
        e.undo_remove();
        assert_eq!(e.template, expected);
        assert!(!e.connect(&expected.steps[1].id, &expected.steps[2].id, false));
        assert_eq!(e.template, expected);
    }
    #[test]
    fn starters_only_create_editable_steps_with_valid_return_targets() {
        for starter in [Starter::Fix, Starter::Review] {
            let mut editor = Editor::new(None);
            editor.template.name = "My draft".into();
            editor.apply_starter(starter, Some("codex"));
            let saved = editor.template.clone();
            let [a, b, end] = saved.steps.as_slice() else {
                panic!("three steps")
            };
            assert_eq!(saved.name, "My draft");
            assert_eq!(a.agent_id.as_deref(), Some("codex"));
            assert_eq!(end.kind, WorkflowStepKind::Human);
            assert!(end.agent_id.is_none() && end.next.is_empty());
            assert!(saved.steps.iter().all(|s| !s.prompt.trim().is_empty()));
            assert_eq!(b.next, [end.id.clone()]);
            if starter == Starter::Review {
                assert_eq!(a.next, b.next);
                assert_eq!(editor.parallel_titles().len(), 2);
                assert_eq!(end.send_back, [a.id.clone(), b.id.clone()]);
            } else {
                assert_eq!(a.next, [b.id.clone()]);
                assert!(editor.parallel_titles().is_empty());
                assert_eq!(end.send_back, [b.id.clone()]);
            }
            editor.apply_starter(Starter::Review, None);
            assert_eq!(editor.template, saved);
        }
    }
}
