//! The template editor: the canvas, an inspector for the selected step, and the start form.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::atomic::{AtomicU32, Ordering},
};

use arco_proto::{
    ConfigCategory, ConfigOption,
    rpc::{WorkflowStep, WorkflowStepKind, WorkflowTemplate},
};
use cpui::Ui;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Page, Request,
    canvas::{self, Canvas, Edit, Hit},
};
use crate::{Conversation, application::Pending, assets};

/// Google does not allow orchestrators to dispatch tasks to Antigravity under consumer sign-in.
const POLICY_AGENT: &str = "antigravity";

mod inspector;
use inspector::{branch, inspector};
mod launch;
pub(super) use launch::LaunchDraft;

fn new_id(prefix: &str) -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let now = crate::wall_time::now_ms();
    format!("{prefix}-{now:x}{:x}", NEXT.fetch_add(1, Ordering::Relaxed))
}

struct Removed {
    step: WorkflowStep,
    index: usize,
    start: Vec<String>,
    edges: Vec<(Vec<String>, Vec<String>)>,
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
    template: WorkflowTemplate,
    selected: Option<String>,
    wide_prompt: bool,
    focus_prompt: bool,
    run_field: Option<cpui::Response>,
    focus_run: bool,
    parallel: Option<Vec<String>>,
    edit_template: bool,
    switch_template: Option<String>,
    options: HashMap<String, StepOptions>,
    options_pending: HashSet<String>,
    start_open: bool,
    cwd: String,
    task: String,
    scope: Option<String>,
    supplements: BTreeMap<String, String>,
    isolate: bool,
}

enum Act {
    Save { then_start: bool },
    Options { agent: String, prepare: bool },
    Back,
}

impl Editor {
    pub(crate) fn new(template: Option<WorkflowTemplate>) -> Self {
        let template = template.unwrap_or_else(|| WorkflowTemplate {
            id: new_id("wf"),
            name: assets::t("workflow.untitled").to_owned(),
            start: Vec::new(),
            steps: Vec::new(),
            updated_at: 0,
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
            options_pending: HashSet::new(),
            start_open: false,
            cwd: String::new(),
            task: String::new(),
            scope: None,
            supplements: BTreeMap::new(),
            isolate: false,
        }
    }

    pub(super) fn unchanged(&self, draft: &WorkflowTemplate) -> bool {
        self.template == *draft && !self.start_open
    }

    pub(super) fn saved(&mut self, draft: &WorkflowTemplate, template: &WorkflowTemplate) -> bool {
        if self.template.id != draft.id || self.template.updated_at != draft.updated_at {
            return false;
        }
        let unchanged = self.unchanged(draft);
        self.template.updated_at = template.updated_at;
        unchanged
    }

    pub(super) fn reset_options(&mut self) {
        self.options_pending.clear();
        self.options.clear();
    }

    pub(super) fn options_loaded(&mut self, agent: String, value: &Value) {
        self.options_pending.remove(&agent);
        let entry = self.options.entry(agent).or_default();
        let Ok(mut options) = Vec::<ConfigOption>::deserialize(&value["options"]) else {
            entry.load = Some("common.retry");
            return;
        };
        options.retain(|o| {
            matches!(
                o.category,
                ConfigCategory::Model | ConfigCategory::ThoughtLevel
            ) || super::access_option(o)
        });
        crate::options::localize(&mut options);
        entry.choices = options;
        entry.load = (value["needsSession"] == true).then_some("composer.loadOptions");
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
        step.options = anchor.options.clone();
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
                || matches!(p, Pending::Workflow(Request::Started(rev)) if *rev == self.product.workflows.revision)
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
            .filter(|a| arco_proto::harness_of(&a.id) != POLICY_AGENT)
            .map(|a| (a.id.clone(), a.name.clone()))
            .collect();
        // Antigravity is left out of the list; explain why only to people who have it.
        let policy_agent =
            (self.product.usable_agents()).any(|a| arco_proto::harness_of(&a.id) == POLICY_AGENT);
        let can_save = self.can_save_template(&editor.template.id);
        let isolates = self.full_access();
        let mut acts = Vec::new();
        let theme = ui.theme();
        ui.column()
            .fill()
            .bg(canvas::board(&theme))
            .gap(0)
            .children(|ui| {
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
                            if self.launch_card(ui, &mut editor, can_save, true) {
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
                                                inspector(
                                                    ui,
                                                    &mut editor,
                                                    &agents,
                                                    policy_agent,
                                                    &mut acts,
                                                )
                                            });
                                        });
                                    });
                                });
                            });
                    }
                });
            });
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
                    if self.product.connected && editor.options_pending.insert(agent.clone()) {
                        self.rpc(
                            "agents.options",
                            json!({"agentId": agent, "prepare": prepare}),
                            Pending::Workflow(Request::Options(agent)),
                        );
                    }
                }
                Act::Back => back = true,
            }
        }
        self.product.workflows.editor = Some(editor);
        if back {
            self.open_workflows(Page::List);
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

impl Editor {
    fn run_params(&self, isolates: bool) -> Value {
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
            Request::Started(revision),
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
        e.options_pending.insert("codex".into());
        e.options_loaded("codex".into(), &Value::Null);
        assert!(e.options_pending.is_empty());
        assert_eq!(e.options["codex"].load, Some("common.retry"));
        e.options_loaded("codex".into(), &json!({"options":[]}));
        assert!(e.options["codex"].choices.is_empty() && e.options["codex"].load.is_none());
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
