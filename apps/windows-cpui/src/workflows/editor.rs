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
use inspector::{branch, inspector, prompt_dialog};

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
    prompt_draft: Option<(String, String)>,
    options: HashMap<String, StepOptions>,
    options_pending: HashSet<String>,
    start_open: bool,
    cwd: String,
    task: String,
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
            prompt_draft: None,
            template,
            options: HashMap::new(),
            options_pending: HashSet::new(),
            start_open: false,
            cwd: String::new(),
            task: String::new(),
            isolate: false,
        }
    }

    pub(super) fn unchanged(&self, draft: &WorkflowTemplate) -> bool {
        self.template == *draft && self.prompt_draft.is_none() && !self.start_open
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
            "workflow.humanStep"
        } else {
            "workflow.newStep"
        };
        let mut step = Self::blank(kind, agent, assets::t(title));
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
            assets::t("workflow.parallelStep"),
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
            Hit::Card(id) => self.selected = Some(id),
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
                self.selected = Some(id.clone());
                if let Some(step) = self.step_mut(&id) {
                    self.prompt_draft = Some((id, step.prompt.clone()));
                    ui.open_dialog("workflow-prompt");
                }
            }
            Hit::Edit(Edit::Model(id)) => {
                self.selected = Some(id);
                ui.open_dialog("workflow-model");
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
                    }
                    if choice(
                        ui,
                        "workflow.addHumanStep",
                        "workflow.humanHint",
                        "hand",
                        theme.warning,
                    ) {
                        editor.add_after(WorkflowStepKind::Human, None);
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
                header(ui, &mut editor, &agents, can_save, &mut acts);
                if !editor.template.steps.is_empty() {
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
                            ui.text(assets::t(key)).text_size(12.).text_color(
                                if pick == Some(true) || editor.link_error {
                                    theme.danger
                                } else if pick.is_some() {
                                    theme.accent
                                } else {
                                    theme.muted_foreground
                                },
                            );
                            if pick.is_some() && assets::button(ui, "x", assets::t("common.cancel"))
                            {
                                editor.gesture.pick = None;
                            }
                        });
                }
                ui.row().fill().gap(0).children(|ui| {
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
                    if editor.panel
                        && let Some(selected) = editor.selected.clone()
                    {
                        let panel_w = (ui.available_width() * 0.31).clamp(278., 350.);
                        // Reserve the toolbar, window chrome and panel header. Let short
                        // inspectors end at the last action instead of stretching to the floor.
                        let panel_h = (self.conversation_height(ui) - 184.).max(120.);
                        ui.column()
                            .w(panel_w)
                            .h_fill()
                            .pr(13)
                            .pb(14)
                            .pt(6)
                            .children(|ui| {
                                ui.column()
                                    .w_fill()
                                    .bg(theme.surface)
                                    .border(1, theme.foreground.alpha(0.1))
                                    .rounded(20)
                                    .shadow(14, 4, cpui::Color::hex(0).alpha(0.065))
                                    .p(15)
                                    .gap(8)
                                    .children(|ui| {
                                        ui.row().w_fill().items_center().gap(7).children(|ui| {
                                            let icon = assets::icon_color_at(
                                                ui,
                                                "settings",
                                                false,
                                                theme.muted_foreground,
                                                15.,
                                            );
                                            ui.image(&icon).size(15, 15);
                                            ui.text(assets::t("workflow.properties"))
                                                .text_size(11.5)
                                                .muted()
                                                .font_medium()
                                                .w_fill();
                                            if let Some((i, n)) =
                                                branch(&editor.template.steps, &selected)
                                            {
                                                ui.text(format!(
                                                    "{} {i} / {n}",
                                                    assets::t("workflow.branch")
                                                ))
                                                .muted()
                                                .text_size(11.);
                                            }
                                            if assets::button(ui, "x", assets::t("common.close")) {
                                                editor.panel = false;
                                            }
                                        });
                                        ui.key(&selected, |ui| {
                                            ui.scroll().w_fill().max_h(panel_h).children(|ui| {
                                                let mut controls = theme;
                                                controls.font_size = 13.;
                                                controls.control_height = 28.;
                                                if controls.is_dark() {
                                                    controls.accent =
                                                        theme.accent.mix(theme.foreground, 0.33);
                                                    controls.danger =
                                                        theme.danger.mix(theme.foreground, 0.24);
                                                }
                                                ui.with_theme(controls, |ui| {
                                                    inspector(
                                                        ui,
                                                        &mut editor,
                                                        &agents,
                                                        policy_agent,
                                                        &mut acts,
                                                    )
                                                })
                                            })
                                        });
                                    });
                            });
                    }
                });
            });
        if editor.start_open && self.run_dialog(ui, &mut editor, can_save) {
            acts.push(Act::Save { then_start: true });
        }
        prompt_dialog(ui, &mut editor);
        inspector::quick_dialog(ui, &mut editor, &agents, policy_agent, &mut acts);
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
        let plus = assets::icon_color_at(ui, "plus", false, ui.theme().foreground, 13.);
        let first_agent = agents.first().map(|a| a.0.clone());
        if ui
            .button(assets::t("workflow.addAgentStep"))
            .ghost()
            .icon(&plus)
            .small()
            .clicked()
        {
            editor.add_after(WorkflowStepKind::Agent, first_agent);
        }
        if ui
            .button(assets::t("workflow.addHumanStep"))
            .ghost()
            .icon(&plus)
            .small()
            .clicked()
        {
            editor.add_after(WorkflowStepKind::Human, None);
        }
        if editor.selected.is_some() {
            if assets::button(ui, "settings", assets::t("workflow.properties")) {
                editor.gesture.actions = false;
                editor.panel = !editor.panel;
            }
        }
        if ui
            .button(assets::t("workflow.arrange"))
            .small()
            .ghost()
            .clicked()
        {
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
            ui.open_dialog("workflow-launch");
        }
    });
}

impl Editor {
    fn run_params(&self, isolates: bool) -> Value {
        json!({
            "templateId": self.template.id,
            "templateUpdatedAt": self.template.updated_at,
            "cwd": self.cwd,
            "task": self.task,
            "isolateParallel": isolates && self.isolate && !self.parallel_titles().is_empty()
        })
    }
}

impl Conversation {
    /// A saved workflow starts from its exact revision, without writing a
    /// template or borrowing any text or attachments from the chat draft.
    pub(crate) fn new_workflow_button(&mut self, ui: &mut Ui<'_>) {
        let pending = self.product.pending.values().any(|p| {
            matches!(p,
            Pending::Workflow(Request::StartedFromChat(view)) if *view == self.view)
        });
        let mut selected = None;
        let mut create = false;
        ui.row().w_fill().justify_center().pb(4).children(|ui| {
            let icon = assets::icon_color_at(ui, "git-fork", false, ui.theme().accent, 15.);
            let button = ui
                .button(assets::t("workflow.templates"))
                .icon(&icon)
                .icon_size(15.)
                .small()
                .outline()
                .disabled(!self.product.connected || pending)
                .response();
            if button.clicked() {
                self.load_workflows();
            }
            ui.dropdown_menu(&button).children(|ui| {
                let state = &self.product.workflows;
                if state.templates_load == super::Load::Loading {
                    ui.menu_label(assets::t("common.loading"));
                } else if state.templates_load == super::Load::Failed {
                    if ui.menu_item(assets::t("common.retry")).clicked() {
                        self.fetch_templates();
                    }
                } else {
                    let flow = assets::icon(ui, "git-fork", false);
                    for template in &state.templates {
                        if ui.menu_item(&template.name).icon(&flow).clicked() {
                            selected = Some(template.clone());
                        }
                    }
                    if !state.templates.is_empty() {
                        ui.menu_separator();
                    }
                }
                let plus = assets::icon(ui, "plus", false);
                create = ui
                    .menu_item(assets::t("workflow.newTemplate"))
                    .icon(&plus)
                    .clicked();
            });
        });
        if create {
            self.open_workflows(Page::Template(None));
            return;
        }
        if let Some(template) = selected {
            let mut editor = Editor::new(Some(template));
            editor.start_open = true;
            self.product.workflows.quick = Some((self.view, Box::new(editor)));
            ui.open_dialog("workflow-launch");
        }
        if self
            .product
            .workflows
            .quick
            .as_ref()
            .is_some_and(|(view, _)| *view == self.view)
            && let Some((view, mut editor)) = self.product.workflows.quick.take()
        {
            let ready = !pending && self.can_save_template(&editor.template.id);
            if self.run_dialog(ui, &mut editor, ready) {
                self.rpc(
                    "workflows.start",
                    editor.run_params(self.full_access()),
                    Pending::Workflow(Request::StartedFromChat(view)),
                );
            } else if editor.start_open {
                self.product.workflows.quick = Some((view, editor));
            }
        }
    }

    fn run_dialog(&self, ui: &mut Ui<'_>, editor: &mut Editor, ready: bool) -> bool {
        let key = "workflow-launch";
        if !ui.is_dialog_open(key) {
            editor.start_open = false;
            return false;
        }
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
        let parallel = if self.full_access() {
            editor.parallel_titles()
        } else {
            Vec::new()
        };
        let reserve = if parallel.is_empty() { 320. } else { 390. };
        let rows = ((ui.window_size().1 - reserve) / 24.).clamp(2., 4.) as u32;
        let mut run = false;
        ui.dialog(key)
            .title(&editor.template.name)
            .w(480)
            .children(|ui| {
                let theme = ui.theme();
                ui.column().w_fill().gap(6).children(|ui| {
                    let project = assets::t("workflow.project");
                    ui.text(project).text_sm().font_medium();
                    if projects.is_empty() {
                        ui.text(assets::t("sidebar.noProjects"))
                            .text_sm()
                            .muted()
                            .w_fill();
                    } else {
                        let mut cwd = editor.cwd.as_str();
                        if ui
                            .select(&mut cwd, &projects)
                            .w_fill()
                            .aria_label(project)
                            .changed()
                        {
                            editor.cwd = cwd.to_owned();
                        }
                        ui.text(&editor.cwd)
                            .text_size(11.5)
                            .muted()
                            .truncate()
                            .w_fill();
                    }
                });
                ui.column().w_fill().gap(6).children(|ui| {
                    let task = assets::t("workflow.runTask");
                    ui.text(task).text_sm().font_medium();
                    let mut field = theme;
                    field.ring = theme.accent.alpha(0.16);
                    ui.with_theme(field, |ui| {
                        ui.textarea(&mut editor.task)
                            .aria_label(task)
                            .multiline(rows)
                            .max_rows(rows)
                            .autofocus()
                            .w_fill();
                    });
                    ui.text(assets::t("workflow.runHint"))
                        .text_size(12.)
                        .muted()
                        .w_fill();
                });
                if !parallel.is_empty() {
                    ui.column()
                        .w_fill()
                        .gap(4)
                        .p(10)
                        .rounded(10)
                        .bg(theme.muted.alpha(0.4))
                        .children(|ui| {
                            ui.switch(&mut editor.isolate, assets::t("workflow.isolate"));
                            ui.text(parallel.join(", "))
                                .text_size(12.)
                                .muted()
                                .truncate()
                                .w_fill();
                        });
                }
                let valid = projects
                    .iter()
                    .any(|(path, _)| !path.is_empty() && *path == editor.cwd);
                let (cancel, start) = crate::settings::dialog_footer(ui, |ui| {
                    let arrow = assets::icon_color_at(
                        ui,
                        "arrow-right",
                        false,
                        theme.accent_foreground,
                        14.,
                    );
                    (
                        ui.button(assets::t("common.cancel")).ghost().clicked(),
                        ui.button(assets::t("workflow.run"))
                            .icon(&arrow)
                            .icon_size(14.)
                            .primary()
                            .disabled(!ready || !valid)
                            .clicked(),
                    )
                });
                if cancel || start {
                    ui.close_dialog(key);
                    editor.start_open = false;
                    run = start;
                }
            });
        run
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
