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
use serde_json::{Value, json};

use super::{
    Page, Request,
    canvas::{self, Canvas, Hit},
};
use crate::{Conversation, application::Pending, assets};

/// Google does not allow orchestrators to dispatch tasks to Antigravity under consumer sign-in.
const POLICY_AGENT: &str = "antigravity";

mod inspector;
use inspector::{branch, inspector, prompt_dialog};

fn new_id(prefix: &str) -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    format!("{prefix}-{now:x}{:x}", NEXT.fetch_add(1, Ordering::Relaxed))
}

pub(crate) struct Editor {
    template: WorkflowTemplate,
    selected: Option<String>,
    prompt_draft: Option<(String, String)>,
    options: HashMap<String, Vec<ConfigOption>>,
    options_pending: HashSet<String>,
    start_open: bool,
    cwd: String,
    task: String,
    isolate: bool,
}

enum Act {
    Save { then_start: bool },
    Options(String),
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

    pub(super) fn saved(&mut self, draft: &WorkflowTemplate, template: &WorkflowTemplate) -> bool {
        if self.template.id != draft.id || self.template.updated_at != draft.updated_at {
            return false;
        }
        let unchanged = self.template == *draft;
        self.template.updated_at = template.updated_at;
        unchanged
    }

    pub(super) fn options_loaded(&mut self, agent: String, value: &Value) {
        self.options_pending.remove(&agent);
        let options: Vec<ConfigOption> =
            serde_json::from_value(value["options"].clone()).unwrap_or_default();
        let shown = options
            .into_iter()
            .filter(|o| {
                matches!(
                    o.category,
                    ConfigCategory::Model | ConfigCategory::ThoughtLevel
                )
            })
            .collect();
        self.options.insert(agent, shown);
    }

    #[cfg(test)]
    pub(crate) fn select(&mut self, id: &str) {
        self.selected = Some(id.to_owned());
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
    fn add_beside(&mut self, id: &str) {
        let Some(anchor) = self.template.steps.iter().find(|s| s.id == id).cloned() else {
            return;
        };
        let mut step = Self::blank(
            WorkflowStepKind::Agent,
            anchor.agent_id.clone(),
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
        self.template.steps.push(step);
        self.selected = Some(new);
    }

    /// Removing a step keeps a chain connected: a lone predecessor takes over its next steps.
    fn remove(&mut self, id: &str) {
        let Some(gone) = self.template.steps.iter().find(|s| s.id == id).cloned() else {
            return;
        };
        self.template.steps.retain(|s| s.id != id);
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
        self.template.start.retain(|s| s != id);
        self.selected = None;
    }

    fn parallel_titles(&self) -> Vec<String> {
        let steps = &self.template.steps;
        let agents: Vec<_> = steps
            .iter()
            .filter(|s| s.kind == WorkflowStepKind::Agent)
            .map(|s| (s, ancestors(steps, &s.id)))
            .collect();
        agents
            .iter()
            .filter(|(a, pa)| {
                agents
                    .iter()
                    .any(|(b, pb)| a.id != b.id && !pa.contains(&b.id) && !pb.contains(&a.id))
            })
            .map(|(s, _)| s.title.clone())
            .collect()
    }
}

impl Conversation {
    pub(super) fn template_page(&mut self, ui: &mut Ui<'_>) {
        let Some(mut editor) = self.product.workflows.editor.take() else {
            self.open_workflows(Page::List);
            return;
        };
        let agents: Vec<(String, String)> = self
            .product
            .usable_agents()
            .filter(|a| a.id != POLICY_AGENT)
            .map(|a| (a.id.clone(), a.name.clone()))
            .collect();
        // Antigravity is left out of the list; explain why only to people who have it.
        let policy_agent = self.product.usable_agents().any(|a| a.id == POLICY_AGENT);
        let projects: Vec<(String, String)> = self
            .product
            .catalogue
            .projects
            .iter()
            .filter(|p| p.exists && !p.hidden)
            .map(|p| (p.path.clone(), p.name.clone()))
            .collect();
        if editor.cwd.is_empty() {
            editor.cwd = projects.first().map(|p| p.0.clone()).unwrap_or_default();
        }
        let remote = self
            .product
            .host
            .app_info
            .as_ref()
            .is_none_or(|info| info.remote_client);
        let mut acts = Vec::new();
        let theme = ui.theme();
        ui.column()
            .fill()
            .bg(canvas::board(&theme))
            .gap(0)
            .children(|ui| {
                header(ui, &mut editor, &agents, &mut acts);
                if editor.start_open {
                    start_form(ui, &mut editor, &projects, remote, &mut acts);
                }
                ui.row().fill().gap(0).children(|ui| {
                    let mut hits = Vec::new();
                    ui.scroll().both_axes().fill().children(|ui| {
                        if editor.template.steps.is_empty() {
                            let width = ui.available_width();
                            ui.column().w(width).pt(90).items_center().children(|ui| {
                                ui.column()
                                    .w(312)
                                    .p(22)
                                    .gap(16)
                                    .items_center()
                                    .rounded(22)
                                    .bg(theme.surface)
                                    .border(1, theme.foreground.alpha(0.1))
                                    .shadow_md()
                                    .children(|ui| {
                                        assets::arco_mark(ui, 32.);
                                        ui.text(assets::t("workflow.emptyTemplate"))
                                            .font_semibold();
                                        ui.row().gap(8).justify_center().children(|ui| {
                                            if ui
                                                .button(assets::t("workflow.addAgentStep"))
                                                .primary()
                                                .small()
                                                .clicked()
                                            {
                                                editor.add_after(
                                                    WorkflowStepKind::Agent,
                                                    agents.first().map(|a| a.0.clone()),
                                                );
                                            }
                                            if ui
                                                .button(assets::t("workflow.addHumanStep"))
                                                .small()
                                                .clicked()
                                            {
                                                editor.add_after(WorkflowStepKind::Human, None);
                                            }
                                        });
                                    });
                            });
                            return;
                        }
                        let canvas = Canvas {
                            steps: &editor.template.steps,
                            run: None,
                            selected: editor.selected.as_deref(),
                            editing: true,
                        };
                        canvas.show(ui, &mut hits, |_, _| {});
                    });
                    for hit in hits {
                        match hit {
                            Hit::Card(id) => editor.selected = Some(id),
                            Hit::Beside(id) => editor.add_beside(&id),
                            Hit::Badge(id) => editor.selected = Some(id),
                        }
                    }
                    if let Some(selected) = editor.selected.clone() {
                        let panel_w = (ui.available_width() * 0.31).clamp(278., 350.);
                        // Reserve the toolbar, window chrome and panel header. Let short
                        // inspectors end at the last action instead of stretching to the floor.
                        let panel_h = (self.conversation_height(ui)
                            - 184.
                            - if editor.start_open { 46. } else { 0. })
                        .max(120.);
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
                                                editor.selected = None;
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
        prompt_dialog(ui, &mut editor);
        let mut back = false;
        for act in acts {
            match act {
                Act::Save { then_start } => {
                    self.product.workflows.revision += 1;
                    let revision = self.product.workflows.revision;
                    let start=then_start.then(||json!({
                        "templateId":editor.template.id,
                        "cwd":editor.cwd,
                        "task":editor.task,
                        "isolateParallel": !remote && editor.isolate && !editor.parallel_titles().is_empty()
                    }));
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
                Act::Options(agent) => {
                    if editor.options_pending.insert(agent.clone()) {
                        self.rpc(
                            "agents.options",
                            json!({"agentId": agent}),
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

fn header(ui: &mut Ui<'_>, editor: &mut Editor, agents: &[(String, String)], acts: &mut Vec<Act>) {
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
        if let Some(selected) = editor.selected.clone() {
            let branch = assets::icon_color_at(ui, "git-branch", false, ui.theme().foreground, 13.);
            if ui
                .button(assets::t("workflow.parallelStep"))
                .ghost()
                .icon(&branch)
                .small()
                .clicked()
            {
                editor.add_beside(&selected);
            }
        }
        ui.row().w(1).h(18).bg(divider).children(|_| {});
        if ui.button(assets::t("common.save")).small().clicked() {
            acts.push(Act::Save { then_start: false });
        }
        if ui
            .button(assets::t("workflow.run"))
            .primary()
            .small()
            .disabled(editor.template.steps.is_empty())
            .clicked()
        {
            editor.start_open = !editor.start_open;
        }
    });
}

fn start_form(
    ui: &mut Ui<'_>,
    editor: &mut Editor,
    projects: &[(String, String)],
    remote: bool,
    acts: &mut Vec<Act>,
) {
    let parallel = editor.parallel_titles();
    let theme = ui.theme();
    ui.row()
        .w_fill()
        .px(16)
        .pb(10)
        .gap(10)
        .items_center()
        .bg(theme.muted.alpha(0.35))
        .children(|ui| {
            ui.text(assets::t("workflow.project")).text_size(12.);
            ui.select(&mut editor.cwd, projects);
            ui.text_input(&mut editor.task)
                .placeholder(assets::t("workflow.runTask"))
                .w_fill();
            if !parallel.is_empty() && !remote {
                ui.switch(&mut editor.isolate, assets::t("workflow.isolate"));
                ui.text(parallel.join(", "))
                    .text_size(11.)
                    .muted()
                    .truncate()
                    .w_fill();
            }
            if ui
                .button(assets::t("common.cancel"))
                .small()
                .ghost()
                .clicked()
            {
                editor.start_open = false;
            }
            if ui
                .button(assets::t("workflow.run"))
                .primary()
                .small()
                .disabled(editor.cwd.is_empty())
                .clicked()
            {
                editor.start_open = false;
                acts.push(Act::Save { then_start: true });
            }
        });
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
