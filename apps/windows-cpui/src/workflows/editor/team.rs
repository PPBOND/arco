//! The team editor: the route on one side, the roles grouped as coordination, optional
//! specialists and delivery on the other. Custom mode uses the workflow canvas.

use arco_proto::rpc::{
    MAX_SEND_BACK_LIMIT, MAX_TEAM_SPECIALISTS, TEAM_ACCEPTANCE, TEAM_AUTHOR, TEAM_COORDINATOR,
    TEAM_REVIEWER, TEAM_SYNTHESIS, TEAM_VERIFIER, WorkflowTeam, WorkflowTeamMode,
};

use super::*;
use crate::workflows::route;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Coordinator,
    Specialist,
    Synthesis,
    Author,
    Verifier,
    Reviewer,
    Acceptance,
}

impl Slot {
    /// Starts read-only where the agent offers it unless an access is chosen here.
    fn reads(self) -> bool {
        !matches!(self, Self::Author | Self::Verifier)
    }
}

fn role(id: &str, title: &'static str, prompt: &'static str, agent: Option<&str>) -> WorkflowStep {
    WorkflowStep {
        id: id.into(),
        title: assets::t(title).into(),
        // The kind follows the role, not whether an agent was found yet: a team made before
        // agents were detected gets its agents later, and saving checks the kinds.
        kind: if id == TEAM_ACCEPTANCE {
            WorkflowStepKind::Human
        } else {
            WorkflowStepKind::Agent
        },
        prompt: assets::t(prompt).into(),
        agent_id: agent.map(str::to_owned),
        options: BTreeMap::new(),
        next: Vec::new(),
        send_back: Vec::new(),
        send_back_limit: if id == TEAM_ACCEPTANCE { 2 } else { 3 },
        carry_feedback: true,
        x: 0.,
        y: 0.,
    }
}

/// The team starter: a coordinator, two specialists and the fixed delivery roles.
pub(crate) fn starter(agent: Option<&str>) -> WorkflowTeam {
    WorkflowTeam {
        custom: None,
        coordinator: role(
            TEAM_COORDINATOR,
            "team.role.coordinator",
            "team.brief.coordinator",
            agent,
        ),
        specialists: vec![
            role("code", "team.role.code", "team.brief.code", agent),
            role("tests", "team.role.tests", "team.brief.tests", agent),
        ],
        synthesis: role(
            TEAM_SYNTHESIS,
            "team.role.synthesis",
            "team.brief.synthesis",
            None,
        ),
        author: role(TEAM_AUTHOR, "team.role.author", "team.brief.author", agent),
        verifier: role(
            TEAM_VERIFIER,
            "team.role.verifier",
            "team.brief.verifier",
            agent,
        ),
        reviewer: role(
            TEAM_REVIEWER,
            "team.role.reviewer",
            "team.brief.reviewer",
            agent,
        ),
        acceptance: role(
            TEAM_ACCEPTANCE,
            "team.role.acceptance",
            "team.brief.acceptance",
            None,
        ),
    }
}

impl Editor {
    /// Turns a new, empty template into a team before it is first saved.
    pub(crate) fn apply_team(&mut self, agent: Option<&str>) {
        if self.is_team() || !self.template.steps.is_empty() || self.template.updated_at != 0 {
            return;
        }
        if self.template.name.trim().is_empty()
            || self.template.name == assets::t("workflow.untitled")
        {
            self.template.name = assets::t("team.defaultName").into();
        }
        self.template.team = Some(starter(agent));
        self.template.start.clear();
        self.selected = None;
    }
}

/// The whole team page below the toolbar.
pub(super) fn page(
    ui: &mut Ui<'_>,
    editor: &mut Editor,
    agents: &[(String, String)],
) -> Option<String> {
    let theme = ui.theme();
    let width = ui.available_width();
    let wide = width >= 920. * theme.text_scale.clamp(1., 1.25);
    if wide {
        // Bound the workspace on ultra-wide monitors so the route preview and role cards stay
        // compact, balanced, and aligned without dead whitespace.
        let inner = width.min(1280.);
        let usable = (inner - 28. - 14.).max(0.);
        let route = (usable * 0.46).clamp(340., 540.);
        let side = (usable - route).max(0.);
        ui.row().fill().justify_center().children(|ui| {
            ui.row()
                .w(inner)
                .h_fill()
                .px(14)
                .pb(14)
                .gap(14)
                .children(|ui| {
                    ui.column()
                        .w(route)
                        .h_fill()
                        .children(|ui| route_panel(ui, editor, true));
                    // A fixed content width, so long names and hints wrap inside the column.
                    ui.scroll().w(side).h_fill().children(|ui| {
                        ui.column()
                            .w((side - 10.).max(0.))
                            .gap(16)
                            .pb(24)
                            .children(|ui| roles(ui, editor, agents))
                    })
                })
        })
    } else {
        ui.scroll().fill().children(|ui| {
            ui.column().w_fill().px(12).pb(24).gap(14).children(|ui| {
                route_panel(ui, editor, false);
                roles(ui, editor, agents)
            })
        })
    }
}

fn route_panel(ui: &mut Ui<'_>, editor: &mut Editor, fill: bool) {
    let theme = ui.theme();
    let Some(team) = editor.template.team.as_ref() else {
        return;
    };
    let column = ui
        .column()
        .w_fill()
        .rounded(16)
        .bg(theme.surface)
        .border(1, theme.border)
        .gap(0);
    let column = if fill { column.h_fill() } else { column };
    column.children(|ui| {
        ui.row()
            .w_fill()
            .px(14)
            .py(10)
            .gap(10)
            .items_center()
            .children(|ui| {
                ui.column().w_fill().min_w(0).gap(2).children(|ui| {
                    ui.text(assets::t("team.route"))
                        .text_size(13.5)
                        .font_semibold();
                    ui.text(assets::t(
                        if editor.team_mode == WorkflowTeamMode::Analysis {
                            "team.routeAnalysis"
                        } else {
                            "team.routeImplementation"
                        },
                    ))
                    .text_size(11.5)
                    .muted()
                    .w_fill();
                });
            });
        ui.separator();
        let mut clicked = None;
        let mut body = |ui: &mut Ui<'_>| {
            ui.column().w_fill().px(12).pt(10).pb(14).children(|ui| {
                clicked = route::route(
                    ui,
                    team,
                    editor.team_mode,
                    None,
                    editor.team_role.as_deref(),
                );
            });
        };
        if fill {
            ui.scroll().w_fill().h_fill().children(body);
        } else {
            body(ui);
        }
        if let Some(id) = clicked {
            // The role's card comes into view with its name focused, also when narrow.
            editor.team_open.insert(id.clone());
            editor.team_role = Some(id);
            editor.team_reveal = true;
        }
    });
}

pub(super) fn mode_switch(ui: &mut Ui<'_>, mode: &mut WorkflowTeamMode) -> bool {
    let theme = crate::settings::segmented_theme(ui);
    ui.with_theme(theme, |ui| {
        ui.segmented(mode).small().children(|group| {
            group.item(WorkflowTeamMode::Analysis, assets::t("team.analysis"));
            group.item(
                WorkflowTeamMode::Implementation,
                assets::t("team.implementation"),
            );
            group.item(WorkflowTeamMode::Custom, assets::t("team.custom"));
        })
    })
}

fn heading(ui: &mut Ui<'_>, title: &str, count: Option<String>, hint: Option<&str>) {
    let theme = ui.theme();
    ui.column().w_fill().gap(3).children(|ui| {
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(title).text_size(13.).font_semibold();
            if let Some(count) = count {
                ui.row()
                    .px(7)
                    .py(1)
                    .rounded_full()
                    .bg(theme.muted)
                    .children(|ui| {
                        ui.text(&count).text_size(11.5).muted().tabular_nums(true);
                    });
            }
        });
        if let Some(hint) = hint {
            ui.text(hint).text_size(12.).muted().w_fill();
        }
    });
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Brief {
    id: String,
    title: String,
    prompt: String,
    limit: u32,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SharedTeam {
    format: String,
    name: String,
    roles: Vec<Brief>,
}

fn share(name: &str, team: &WorkflowTeam) -> String {
    let roles = std::iter::once(&team.coordinator)
        .chain(&team.specialists)
        .chain([
            &team.synthesis,
            &team.author,
            &team.verifier,
            &team.reviewer,
            &team.acceptance,
        ])
        .map(|s| Brief {
            id: s.id.clone(),
            title: s.title.clone(),
            prompt: s.prompt.clone(),
            limit: s.send_back_limit,
        })
        .collect();
    serde_json::to_string_pretty(&SharedTeam {
        format: "arco-team-1".into(),
        name: name.into(),
        roles,
    })
    .expect("plain team fields")
}

fn parse_team(text: &str, agent: Option<&str>) -> Option<(String, WorkflowTeam)> {
    if text.len() > 256 * 1024 {
        return None;
    }
    let input: SharedTeam = serde_json::from_str(text).ok()?;
    if input.format != "arco-team-1"
        || input.name.trim().is_empty()
        || !(7..=6 + MAX_TEAM_SPECIALISTS).contains(&input.roles.len())
    {
        return None;
    }
    let mut team = starter(agent);
    team.specialists.clear();
    let mut ids = HashSet::new();
    for r in input.roles {
        if r.title.trim().is_empty()
            || r.limit > MAX_SEND_BACK_LIMIT
            || !(1..=64).contains(&r.id.len())
            || !r
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || !ids.insert(r.id.clone())
        {
            return None;
        }
        let s = match r.id.as_str() {
            TEAM_COORDINATOR => &mut team.coordinator,
            TEAM_SYNTHESIS => &mut team.synthesis,
            TEAM_AUTHOR => &mut team.author,
            TEAM_VERIFIER => &mut team.verifier,
            TEAM_REVIEWER => &mut team.reviewer,
            TEAM_ACCEPTANCE => &mut team.acceptance,
            _ => {
                team.specialists.push(role(
                    &r.id,
                    "team.role.specialist",
                    "team.brief.specialist",
                    agent,
                ));
                team.specialists.last_mut()?
            }
        };
        s.title = r.title;
        s.prompt = r.prompt;
        s.send_back_limit = r.limit;
    }
    (ids.len() == 6 + team.specialists.len()).then_some((input.name, team))
}

#[test]
fn team_sharing_is_a_draft_with_local_settings() {
    let mut t = starter(Some("private-agent"));
    t.author
        .options
        .insert("access".into(), "private-access".into());
    let json = share("Project", &t);
    assert!(!json.contains("private-"));
    let (name, read) = parse_team(&json, Some("local")).unwrap();
    assert_eq!(read.author.agent_id.as_deref(), Some("local"));
    assert_eq!(share(&name, &read), json);
    assert!(parse_team(&json.replace("\"code\"", "\"review\""), None).is_none());
    assert!(parse_team(&json.replacen('{', "{\"check\":\"unsafe\",", 1), None).is_none());
}

fn share_controls(ui: &mut Ui<'_>, editor: &mut Editor, agent: Option<&str>) {
    let toggle = ui.row().w_fill().items_center().gap(8).children(|ui| {
        ui.text(assets::t("team.rolesTitle"))
            .text_size(15.)
            .font_semibold()
            .truncate()
            .w_fill();
        ui.button(assets::t("team.share")).small().ghost().clicked()
    });
    if toggle {
        editor.shared_team = if editor.shared_team.is_some() {
            None
        } else {
            editor
                .template
                .team
                .as_ref()
                .map(|team| share(&editor.template.name, team))
        };
    }
    let Some(text) = editor.shared_team.as_mut() else {
        return;
    };
    ui.text(assets::t("team.shareHint"))
        .text_size(12.)
        .muted()
        .w_fill();
    ui.textarea(text)
        .multiline(4)
        .max_rows(6)
        .aria_label(assets::t("team.share"))
        .w_fill();
    if editor.template.updated_at == 0 {
        if ui
            .button(assets::t("team.applyJson"))
            .small()
            .outline()
            .clicked()
        {
            if let Some((name, team)) = parse_team(text, agent) {
                editor.template.name = name;
                editor.template.team = Some(team);
                editor.team_role = None;
                editor.team_check = TeamCheck::Idle;
                editor.team_models.clear();
                editor.supplements.clear();
                editor.strategy = Default::default();
                editor.shared_team = None;
                editor.share_error = false;
            } else {
                editor.share_error = true;
            }
        }
        if editor.share_error {
            ui.text(assets::t("team.badJson")).text_size(12.).w_fill();
        }
    }
}

/// The role cards. Returns an agent whose options the user asked to read again.
fn roles(ui: &mut Ui<'_>, editor: &mut Editor, agents: &[(String, String)]) -> Option<String> {
    ui.column().w_fill().gap(5).children(|ui| {
        share_controls(ui, editor, agents.first().map(|a| a.0.as_str()));
        ui.text(assets::t("team.rolesHint"))
            .text_size(12.)
            .line_height(18.)
            .muted()
            .w_fill();
    });
    let team = editor.template.team.clone()?;
    let mut remove = None;
    let mut add = false;
    let selected = editor.team_role.clone();
    let mut toggled = None;
    let mut load = None;
    let mut card = |ui: &mut Ui<'_>, editor: &mut Editor, slot: Slot, id: &str, removable: bool| {
        let open = editor.team_open.contains(id);
        let options = &editor.options;
        let Some(step) = editor.template.team.as_mut().and_then(|t| {
            std::iter::once(&mut t.coordinator)
                .chain(t.specialists.iter_mut())
                .chain([
                    &mut t.synthesis,
                    &mut t.author,
                    &mut t.verifier,
                    &mut t.reviewer,
                    &mut t.acceptance,
                ])
                .find(|s| s.id == id)
        }) else {
            return;
        };
        let chosen = selected.as_deref() == Some(id);
        let reveal = chosen && editor.team_reveal;
        match ui.key(id, |ui| {
            role_card(
                ui,
                step,
                slot,
                agents,
                options,
                &editor.options_pending,
                chosen,
                removable,
                open,
                reveal,
            )
        }) {
            Some(CardAct::Remove) => remove = Some(id.to_owned()),
            Some(CardAct::Toggle) => toggled = Some(id.to_owned()),
            Some(CardAct::Load(key)) => load = Some(key),
            None => {}
        }
    };
    heading(ui, assets::t("team.coordination"), None, None);
    card(ui, editor, Slot::Coordinator, TEAM_COORDINATOR, false);
    heading(
        ui,
        assets::t("team.specialists"),
        Some(format!("{}/{MAX_TEAM_SPECIALISTS}", team.specialists.len())),
        Some(assets::t("team.specialistsHint")),
    );
    let removable = team.specialists.len() > 1;
    for s in &team.specialists {
        card(ui, editor, Slot::Specialist, &s.id, removable);
    }
    if team.specialists.len() < MAX_TEAM_SPECIALISTS {
        let theme = ui.theme();
        add = ui
            .action_row(assets::t("team.addSpecialist"), None, |ui, r| {
                ui.row()
                    .w_fill()
                    .h(46)
                    .rounded(16)
                    .border(
                        1.5,
                        if r.hovered() || r.focused() {
                            theme.accent
                        } else {
                            theme.border
                        },
                    )
                    .items_center()
                    .justify_center()
                    .gap(6)
                    .children(|ui| {
                        let ink = if r.hovered() {
                            theme.accent
                        } else {
                            theme.muted_foreground
                        };
                        ui.image(&assets::icon_color_at(ui, "plus", false, ink, 15.))
                            .size(15, 15);
                        ui.text(assets::t("team.addSpecialist"))
                            .text_size(12.5)
                            .font_medium()
                            .text_color(ink);
                    });
            })
            .clicked();
    }
    heading(ui, assets::t("team.delivery"), None, None);
    ui.text(format_args!(
        "{} · {}",
        assets::t("team.analysis"),
        assets::t("team.role.synthesis")
    ))
    .text_size(11.5)
    .muted();
    card(ui, editor, Slot::Synthesis, TEAM_SYNTHESIS, false);
    ui.text(assets::t("team.implementation"))
        .text_size(11.5)
        .muted();
    for (slot, id) in [
        (Slot::Author, TEAM_AUTHOR),
        (Slot::Verifier, TEAM_VERIFIER),
        (Slot::Reviewer, TEAM_REVIEWER),
        (Slot::Acceptance, TEAM_ACCEPTANCE),
    ] {
        card(ui, editor, slot, id, false);
    }
    editor.team_reveal = false;
    if let Some(id) = toggled
        && !editor.team_open.remove(&id)
    {
        editor.team_open.insert(id);
    }
    if let Some(id) = remove
        && let Some(team) = editor.template.team.as_mut()
    {
        team.specialists.retain(|s| s.id != id);
    }
    if add && let Some(team) = editor.template.team.as_mut() {
        let agent = team
            .coordinator
            .agent_id
            .clone()
            .or_else(|| agents.first().map(|a| a.0.clone()));
        let n = team.specialists.len() + 1;
        let mut step = role(
            &new_id("s"),
            "team.role.specialist",
            "team.brief.specialist",
            agent.as_deref(),
        );
        step.title = format!("{} {n}", assets::t("team.role.specialist"));
        editor.team_role = Some(step.id.clone());
        team.specialists.push(step);
    }
    load
}

enum CardAct {
    Remove,
    Toggle,
    /// Only an explicit user action may prepare a session.
    Load(String),
}

/// One role: its name, one line about who runs it and its responsibility. The settings unfold.
#[allow(clippy::too_many_arguments)]
fn role_card(
    ui: &mut Ui<'_>,
    step: &mut WorkflowStep,
    slot: Slot,
    agents: &[(String, String)],
    options: &HashMap<String, StepOptions>,
    pending: &HashMap<String, PendingMenu>,
    chosen: bool,
    removable: bool,
    open: bool,
    reveal: bool,
) -> Option<CardAct> {
    let theme = ui.theme();
    let human = slot == Slot::Acceptance;
    let inherits = slot == Slot::Synthesis;
    let mut act = None;
    let settings = !human && !inherits;
    let fill = if human {
        theme.surface.mix(cpui::Color::hex(0xff9500), 0.06)
    } else {
        theme.surface
    };
    ui.column()
        .w_fill()
        .p(12)
        .gap(8)
        .rounded(16)
        .bg(fill)
        .border(
            if chosen { 1.5 } else { 1. },
            if chosen { theme.accent } else { theme.border },
        )
        .children(|ui| {
            ui.row().w_fill().gap(9).items_center().children(|ui| {
                canvas::sized_mark(
                    ui,
                    if human || inherits {
                        None
                    } else {
                        step.agent_id
                            .as_deref()
                            .map(arco_proto::harness_of)
                            .or(Some("bot"))
                    },
                    26.,
                );
                let name = ui
                    .text_input(&mut step.title)
                    .unframed()
                    .w_fill()
                    .aria_label(assets::t("workflow.stepTitle"))
                    .response();
                if reveal {
                    ui.scroll_into_view(&name);
                    ui.focus(&name);
                }
                if settings {
                    let glyph = if open {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    };
                    let icon = assets::icon_color_at(ui, glyph, false, theme.muted_foreground, 13.);
                    if ui
                        .button(assets::t("team.settings"))
                        .icon_end(&icon)
                        .icon_end_size(13.)
                        .ghost()
                        .small()
                        .clicked()
                    {
                        act = Some(CardAct::Toggle);
                    }
                }
                if removable
                    && assets::button(
                        ui,
                        "x",
                        format!("{} · {}", assets::t("team.removeSpecialist"), step.title),
                    )
                {
                    act = Some(CardAct::Remove);
                }
            });
            if settings && !open {
                let offered = step.agent_id.as_ref().and_then(|a| options.get(a));
                let agent = step.agent_id.as_deref().map(|id| {
                    agents
                        .iter()
                        .find(|(a, _)| a == id)
                        .map_or(id, |(_, name)| name.as_str())
                        .to_owned()
                });
                let model = offered
                    .and_then(|o| {
                        o.choices
                            .iter()
                            .find(|c| c.category == ConfigCategory::Model)
                    })
                    .map(|m| {
                        step.options.get(&m.id).map_or_else(
                            || assets::t("team.savedModel").to_owned(),
                            |v| {
                                m.choices
                                    .iter()
                                    .find(|c| c.value == *v)
                                    .map_or(v.clone(), |c| c.name.clone())
                            },
                        )
                    });
                let access = access_summary(step, offered, slot.reads()).0;
                let effort = canvas::option_labels(step).1.map(str::to_owned);
                let mut parts: Vec<String> = [agent, model, effort, Some(access)]
                    .into_iter()
                    .flatten()
                    .collect();
                if matches!(slot, Slot::Reviewer) {
                    parts.push(format!(
                        "{} {}",
                        assets::t("workflow.sendBackLimit"),
                        step.send_back_limit
                    ));
                }
                let summary = parts.join(" · ");
                ui.text(&summary)
                    .tooltip(&summary)
                    .text_size(12.)
                    .muted()
                    .truncate()
                    .w_fill();
            }
            if settings && open {
                ui.separator();
                if let Some(key) = agent_fields(ui, step, agents, options, pending, slot.reads()) {
                    act = Some(CardAct::Load(key));
                }
                if slot == Slot::Reviewer {
                    limit_chip(ui, step);
                }
                ui.separator();
            } else if human {
                limit_chip(ui, step);
            } else if inherits {
                ui.text(assets::t("team.sameAsCoordinator"))
                    .text_size(12.)
                    .muted()
                    .w_fill();
            }
            ui.textarea(&mut step.prompt)
                .aria_label(assets::t("team.brief"))
                .placeholder(assets::t("team.brief"))
                .multiline(2)
                .max_rows(5)
                .unframed()
                .w_fill();
        });
    act
}

fn access_summary(
    step: &WorkflowStep,
    offered: Option<&StepOptions>,
    reads: bool,
) -> (String, bool) {
    let mut values = Vec::new();
    let choices = offered.map_or(&[][..], |m| m.choices.as_slice());
    for option in choices.iter().filter(|o| super::super::access_option(o)) {
        if let Some(value) = selected_value(step, option)
            && let Some(choice) = option.choices.iter().find(|c| c.value == value)
        {
            values.push(choice.name.clone());
        }
    }
    let mut unverified = false;
    // A failed or partial read cannot turn an explicit choice into a default.
    for (id, value) in &step.options {
        if !matches!(
            id.as_str(),
            "mode" | "permissions" | "sandbox" | "approvalPolicy" | "access" | "permissionMode"
        ) || choices.iter().any(|o| {
            (o.id == *id || codex_alias(step, o) == Some(id.as_str()))
                && super::super::access_option(o)
                && selected_value(step, o).is_some_and(|v| o.choices.iter().any(|c| c.value == v))
        }) {
            continue;
        }
        unverified = true;
        values.push(format!("{} · {id}={value}", assets::t("team.savedAccess")));
    }
    if values.is_empty() {
        (
            assets::t(if reads {
                "team.readDefault"
            } else {
                "team.agentDefault"
            })
            .into(),
            false,
        )
    } else {
        (values.join(" · "), unverified)
    }
}

fn clear_effort(step: &mut WorkflowStep, base: &StepOptions, previous: Option<&StepOptions>) {
    // A reopened template can switch models before the old model's catalogue arrives.
    step.options.retain(|id, _| {
        let mut matches = base
            .choices
            .iter()
            .chain(previous.into_iter().flat_map(|m| &m.choices))
            .filter(|o| o.id == *id);
        if matches.clone().any(arco_agent_api::is_access_option) {
            return true;
        }
        !arco_proto::rpc::workflow_effort_id(id)
            && !matches.any(|o| o.category == ConfigCategory::ThoughtLevel)
    });
}

pub(super) fn agent_fields(
    ui: &mut Ui<'_>,
    step: &mut WorkflowStep,
    agents: &[(String, String)],
    options: &HashMap<String, StepOptions>,
    pending: &HashMap<String, PendingMenu>,
    reads: bool,
) -> Option<String> {
    let mut act = None;
    agent_chip(ui, step, agents);
    if let Some(agent) = step.agent_id.clone() {
        let offered = options.get(&agent);
        if offered.is_none() || pending.contains_key(&agent) {
            ui.text(assets::t("common.loading")).muted().text_size(12.);
        } else if let Some(label) = offered.and_then(|o| o.load)
            && load_row(ui, "workflow.model", label)
        {
            act = Some(agent.clone());
        }
        if let (summary, true) = access_summary(step, offered, reads) {
            ui.text(summary).text_size(11.5).muted().w_fill();
        }
        if let Some(offered) = offered {
            let model = offered
                .choices
                .iter()
                .find(|o| o.category == ConfigCategory::Model);
            if let Some(model) = model {
                let previous = selected_model_key(step, model);
                if chip(
                    ui,
                    step,
                    model,
                    assets::t("workflow.model"),
                    assets::t("team.agentDefault"),
                ) {
                    let previous_menu = previous.as_ref().and_then(|k| options.get(k));
                    clear_effort(step, offered, previous_menu);
                    if let Some(key) = selected_model_key(step, model)
                        && options.get(&key).is_none_or(|o| o.load.is_some())
                    {
                        act = Some(key);
                    }
                }
            }
            let scope = model.and_then(|m| selected_model_key(step, m));
            let menu = match &scope {
                Some(key) => options.get(key),
                None => Some(offered),
            };
            if let Some(effort) = menu.and_then(|o| {
                o.choices.iter().find(|o| {
                    o.category == ConfigCategory::ThoughtLevel
                        && !arco_agent_api::is_access_option(o)
                        && !o.choices.is_empty()
                })
            }) {
                chip(
                    ui,
                    step,
                    effort,
                    assets::t("workflow.effort"),
                    assets::t("team.agentDefault"),
                );
            } else if scope.is_some() && menu.is_none() {
                load_row(ui, "workflow.effort", "common.loading");
            } else if let (Some(key), Some(label)) = (scope, menu.and_then(|o| o.load)) {
                if load_row(ui, "workflow.effort", label) {
                    act = Some(key);
                }
            } else if offered.load.is_none() {
                ui.text(assets::t("team.noEffort"))
                    .muted()
                    .text_size(11.5)
                    .w_fill();
            }
            for access in offered
                .choices
                .iter()
                .filter(|o| super::super::access_option(o))
            {
                let (label, fallback) = match access.id.as_str() {
                    "mode" if reads && arco_proto::harness_of(&agent) == "magpie" => {
                        (access.name.as_str(), "team.readDefault")
                    }
                    "approvalPolicy" => {
                        (assets::t("composer.approval"), "settings.fontScale.default")
                    }
                    "permissions" | "sandbox" => (
                        assets::t("composer.sandbox"),
                        if reads {
                            "team.readDefault"
                        } else {
                            "team.agentDefault"
                        },
                    ),
                    _ => (access.name.as_str(), "team.agentDefault"),
                };
                chip(ui, step, access, label, assets::t(fallback));
                if arco_proto::harness_of(&agent) == "magpie"
                    && access.id == "mode"
                    && step.options.get("mode").is_some_and(|v| v == "full-access")
                    && let Some(hint) = access
                        .choices
                        .iter()
                        .find(|c| c.value == "full-access")
                        .and_then(|c| c.description.as_deref())
                        .filter(|text| !text.is_empty())
                {
                    ui.text(hint).text_size(11.5).muted().w_fill();
                }
            }
        }
    }
    act
}

pub(super) fn selected_model_key(step: &WorkflowStep, model: &ConfigOption) -> Option<String> {
    let choice = step
        .options
        .get(&model.id)
        .filter(|v| v.as_str() != model.current_value)?;
    Some(format!(
        "{}{OPTIONS_CWD}{choice}",
        step.agent_id.as_deref()?
    ))
}

pub(super) fn field(
    ui: &mut Ui<'_>,
    label: &str,
    current: &str,
    choices: &[(&str, &str)],
    disabled: bool,
    unavailable: Option<&str>,
) -> Option<String> {
    let mut selected = current;
    let mut theme = ui.theme();
    theme.font_size = 12.5;
    theme.radius_sm = 7.;
    theme.surface = theme.surface.mix(theme.foreground, 0.035);
    ui.row()
        .w_fill()
        .items_center()
        .gap(8)
        .children(|ui| {
            ui.text(label)
                .w(82.)
                .text_size(12.)
                .muted()
                .truncate()
                .tooltip(label);
            ui.with_theme(theme, |ui| {
                ui.select(&mut selected, choices)
                    .aria_label(label)
                    .disabled_options(unavailable.as_slice())
                    .disabled(disabled)
                    .small()
                    .w_fill()
                    .changed()
            })
        })
        .then(|| selected.to_owned())
}

fn agent_chip(ui: &mut Ui<'_>, step: &mut WorkflowStep, agents: &[(String, String)]) {
    let mut values: Vec<_> = agents
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    let current = step.agent_id.as_deref().unwrap_or_default();
    if !values.iter().any(|(id, _)| *id == current) {
        values.insert(0, (current, current))
    }
    if let Some(id) = field(ui, assets::t("team.agent"), current, &values, false, None)
        && id != current
    {
        step.agent_id = Some(id);
        step.options.clear();
    }
}

pub(super) fn load_row(ui: &mut Ui<'_>, field: &'static str, state: &'static str) -> bool {
    ui.row().w_fill().items_center().gap(8).children(|ui| {
        ui.text(assets::t(field))
            .w(82.)
            .text_size(12.)
            .muted()
            .truncate();
        match state {
            "common.loading" => {
                ui.text(assets::t(state)).muted().text_size(12.);
                false
            }
            "composer.loadOptions" => ui
                .button(assets::t("composer.callLoad"))
                .small()
                .outline()
                .clicked(),
            _ => {
                ui.text(assets::t("status.error")).text_size(12.).muted();
                ui.button(assets::t("common.retry"))
                    .small()
                    .outline()
                    .clicked()
            }
        }
    })
}

fn codex_alias(step: &WorkflowStep, option: &ConfigOption) -> Option<&'static str> {
    match (
        step.agent_id.as_deref().map(arco_proto::harness_of),
        option.id.as_str(),
    ) {
        (Some("codex"), "sandbox") => Some("permissions"),
        (Some("codex"), "permissions") => Some("sandbox"),
        _ => None,
    }
}

fn selected_value<'a>(step: &'a WorkflowStep, option: &ConfigOption) -> Option<&'a str> {
    if let Some(value) = step.options.get(&option.id) {
        return Some(value);
    }
    let saved = step.options.get(codex_alias(step, option)?)?;
    // Display the current catalogue's spelling without rewriting a saved template.
    Some(match (option.id.as_str(), saved.as_str()) {
        ("permissions", "read-only") => ":read-only",
        ("permissions", "workspace-write") => ":workspace",
        ("permissions", "danger-full-access") => ":danger-full-access",
        ("sandbox", ":read-only") => "read-only",
        ("sandbox", ":workspace") => "workspace-write",
        ("sandbox", ":danger-full-access") => "danger-full-access",
        _ => saved,
    })
}

fn chip(
    ui: &mut Ui<'_>,
    step: &mut WorkflowStep,
    option: &ConfigOption,
    label: &str,
    unset: &str,
) -> bool {
    let current = selected_value(step, option).unwrap_or_default();
    let mut choices = vec![("", unset)];
    choices.extend(
        option
            .choices
            .iter()
            .filter(|c| option.category != ConfigCategory::ThoughtLevel || !c.danger)
            .map(|c| (c.value.as_str(), c.name.as_str())),
    );
    let unavailable = (!choices.iter().any(|(id, _)| *id == current)).then_some(current);
    let missing;
    if unavailable.is_some() {
        missing = format!("{current} · {}", assets::t("composer.unavailable"));
        choices.push((current, &missing));
    }
    if let Some(next) = ui.key(&option.id, |ui| {
        field(ui, label, current, &choices, false, unavailable)
    }) && next != current
    {
        if let Some(alias) = codex_alias(step, option) {
            step.options.remove(alias);
        }
        if next.is_empty() {
            step.options.remove(&option.id);
        } else {
            step.options.insert(option.id.clone(), next);
        }
        return true;
    }
    false
}

fn limit_chip(ui: &mut Ui<'_>, step: &mut WorkflowStep) {
    let theme = ui.theme();
    ui.row()
        .h(26)
        .pl(9)
        .pr(3)
        .gap(4)
        .rounded_full()
        .bg(theme.muted)
        .items_center()
        .children(|ui| {
            ui.text(assets::t("workflow.sendBackLimit"))
                .text_size(12.)
                .muted()
                .truncate();
            let label = assets::t("workflow.sendBackLimit");
            if step.send_back_limit > 0
                && assets::button(ui, "minus", format!("{label} − 1 · {}", step.title))
            {
                step.send_back_limit -= 1;
            }
            ui.text(step.send_back_limit.to_string())
                .text_size(12.)
                .font_semibold()
                .tabular_nums(true);
            if step.send_back_limit < MAX_SEND_BACK_LIMIT
                && assets::button(ui, "plus", format!("{label} + 1 · {}", step.title))
            {
                step.send_back_limit += 1;
            }
        });
}

#[test]
fn switching_before_the_saved_model_menu_arrives_keeps_permissions_and_unknown_settings() {
    let mut step = starter(Some("magpie")).coordinator;
    step.options = BTreeMap::from([
        ("model".into(), "basic".into()),
        ("thinking_level".into(), "high".into()),
        ("mode".into(), "full-access".into()),
        ("custom_setting".into(), "original".into()),
    ]);
    clear_effort(&mut step, &StepOptions::default(), None);
    assert!(!step.options.contains_key("thinking_level"));
    assert_eq!(step.options["custom_setting"], "original");
    assert_eq!(step.options["mode"], "full-access");
    let (summary, unverified) = access_summary(&step, None, true);
    assert!(unverified && summary.contains("mode=full-access"));
    assert!(!summary.contains(assets::t("team.fullAccess")));
}
