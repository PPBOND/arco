//! The team editor: the route on one side, the roles grouped as coordination, optional
//! specialists and delivery on the other. Custom mode keeps the same layout with user-defined stages.

use arco_proto::rpc::{
    MAX_SEND_BACK_LIMIT, MAX_TEAM_SPECIALISTS, TEAM_ACCEPTANCE, TEAM_AUTHOR, TEAM_COORDINATOR,
    TEAM_REVIEWER, TEAM_SYNTHESIS, TEAM_VERIFIER, WorkflowTeam, WorkflowTeamMode,
};

use super::*;
use crate::workflows::route;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Custom,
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
        !matches!(self, Self::Custom | Self::Author | Self::Verifier)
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
        profile_only: None,
        custom_coordination: None,
        custom: None,
        consensus: None,
        required_specialists: None,
        specialist_aliases: None,
        specialist_types: None,
        specialist_modes: None,
        specialist_links: None,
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
    pub(in crate::workflows) fn new_specialist(&mut self) {
        self.add_specialist(None);
    }

    fn add_specialist(&mut self, fallback: Option<&str>) {
        let Some(team) = &mut self.template.team else {
            return;
        };
        if team.specialists.len() >= MAX_TEAM_SPECIALISTS {
            return;
        }
        let title = if team.profile_only == Some(true) {
            String::new()
        } else {
            format!(
                "{} {}",
                assets::t("team.role.specialist"),
                team.specialists.len() + 1
            )
        };
        // A hint in the textarea must never become an instruction sent to an agent.
        let step = Self::blank(
            WorkflowStepKind::Agent,
            team.coordinator
                .agent_id
                .clone()
                .or_else(|| fallback.map(str::to_owned)),
            &title,
        );
        let id = step.id.clone();
        if team.profile_only != Some(true) {
            team.specialist_modes
                .get_or_insert_default()
                .insert(id.clone(), self.team_mode);
        }
        team.specialists.push(step);
        self.reveal_specialist(id);
    }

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
    templates: &[WorkflowTemplate],
    ui: &mut Ui<'_>,
    editor: &mut Editor,
    agents: &[(String, String)],
) -> Option<String> {
    let theme = ui.theme();
    let width = ui.available_width();
    let wide = width >= 920. * theme.text_scale.clamp(1., 1.25);
    let custom = editor.team_mode == WorkflowTeamMode::Custom;
    // Adding a role reveals its card. Keep the next action outside the scrolling roster.
    if custom && !wide {
        ui.column().w_fill().items_center().pb(10).children(|ui| {
            ui.column()
                .w((width.min(1280.) - 32.).max(0.))
                .children(|ui| delivery_controls(ui, editor, agents))
        });
    }
    let result = if wide {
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
                    ui.column()
                        .w(side)
                        .h_fill()
                        .gap(if custom { 10 } else { 0 })
                        .children(|ui| {
                            if custom {
                                delivery_controls(ui, editor, agents);
                            }
                            let (result, area) =
                                ui.scroll().w_fill().h_fill().children_with_response(|ui| {
                                    ui.column()
                                        .w((side - 10.).max(0.))
                                        .gap(16)
                                        .pb(24)
                                        .children(|ui| roles(ui, editor, agents, templates))
                                });
                            remember_offset(ui, editor, &area, 1);
                            result
                        })
                })
        })
    } else {
        let (result, area) = ui.scroll().fill().children_with_response(|ui| {
            ui.column().w_fill().px(12).pb(24).gap(14).children(|ui| {
                route_panel(ui, editor, false);
                roles(ui, editor, agents, templates)
            })
        });
        remember_offset(ui, editor, &area, 2);
        result
    };
    editor.restore_team_scroll = false;
    result
}

fn remember_offset(ui: &mut Ui<'_>, editor: &mut Editor, area: &cpui::Response, index: usize) {
    if editor.restore_team_scroll {
        ui.set_scroll_offset(area, editor.team_offsets[index]);
    } else {
        editor.team_offsets[index] = ui.scroll_offset(area);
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
                    ui.text(assets::t(match editor.team_mode {
                        WorkflowTeamMode::Analysis
                            if team.specialists.iter().any(|s| {
                                team.required(&s.id) && team.participates(&s.id, editor.team_mode)
                            }) =>
                        {
                            "team.routePinned"
                        }
                        WorkflowTeamMode::Analysis => "team.routeAnalysis",
                        WorkflowTeamMode::Implementation => "team.routeImplementation",
                        WorkflowTeamMode::Custom => "team.customHint",
                    }))
                    .text_size(11.5)
                    .muted()
                    .w_fill();
                });
            });
        ui.separator();
        let mut clicked = None;
        let mut body = |ui: &mut Ui<'_>| {
            ui.column().w_fill().px(12).pt(10).pb(14).children(|ui| {
                clicked = if editor.team_mode == WorkflowTeamMode::Custom {
                    let coord = team.coordinates_custom();
                    let action = if coord {
                        route::route(
                            ui,
                            team,
                            editor.team_mode,
                            None,
                            editor.team_role.as_deref(),
                        )
                    } else {
                        None
                    };
                    route::custom_route(
                        ui,
                        &editor.template.steps,
                        None,
                        editor.team_role.as_deref(),
                        coord,
                    )
                    .or(action)
                } else {
                    route::route(
                        ui,
                        team,
                        editor.team_mode,
                        None,
                        editor.team_role.as_deref(),
                    )
                };
            });
        };
        if fill {
            let (_, area) = ui.scroll().w_fill().h_fill().children_with_response(body);
            if editor.restore_team_scroll {
                ui.set_scroll_offset(&area, editor.team_offsets[0]);
            } else {
                editor.team_offsets[0] = ui.scroll_offset(&area);
            }
        } else {
            body(ui);
        }
        if let Some(id) = clicked {
            let id = if editor.team_mode == WorkflowTeamMode::Custom && id == TEAM_SYNTHESIS {
                TEAM_COORDINATOR.to_owned()
            } else {
                id
            };
            // The role's card comes into view with its name focused, also when narrow.
            if editor.team_mode == WorkflowTeamMode::Custom
                && editor.template.steps.iter().any(|s| s.id == id)
            {
                editor.selected = Some(id.clone());
            }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    consensus: Option<bool>,
    #[serde(
        rename = "customCoordination",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    coordination: Option<bool>,
    format: String,
    name: String,
    roles: Vec<Brief>,
    #[serde(
        default,
        rename = "specialistModes",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    modes: BTreeMap<String, WorkflowTeamMode>,
    #[serde(
        default,
        rename = "specialistTypes",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    types: BTreeMap<String, String>,
    #[serde(
        default,
        rename = "specialistAliases",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    aliases: BTreeMap<String, String>,
    #[serde(
        default,
        rename = "requiredSpecialists",
        skip_serializing_if = "Vec::is_empty"
    )]
    pins: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    steps: Vec<SharedStep>,
}

/// Portable step data never includes the sender's agent, account, options or project.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SharedStep {
    brief: Brief,
    kind: WorkflowStepKind,
    next: Vec<String>,
    send_back: Vec<String>,
    carry_feedback: bool,
}

fn brief(step: &WorkflowStep) -> Brief {
    Brief {
        id: step.id.clone(),
        title: step.title.clone(),
        prompt: step.prompt.clone(),
        limit: step.send_back_limit,
    }
}

fn valid_brief(r: &Brief, ids: &mut HashSet<String>) -> bool {
    !r.title.trim().is_empty()
        && r.limit <= MAX_SEND_BACK_LIMIT
        && (1..=64).contains(&r.id.len())
        && r.id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && ids.insert(r.id.clone())
}

fn share(name: &str, team: &WorkflowTeam, steps: &[WorkflowStep]) -> String {
    let roles = std::iter::once(&team.coordinator)
        .chain(&team.specialists)
        .chain([
            &team.synthesis,
            &team.author,
            &team.verifier,
            &team.reviewer,
            &team.acceptance,
        ])
        .map(brief)
        .collect();
    serde_json::to_string_pretty(&SharedTeam {
        coordination: team.custom_coordination.filter(|_| !steps.is_empty()),
        consensus: team.consensus.filter(|enabled| *enabled),
        pins: team.required_specialists.clone().unwrap_or_default(),
        aliases: team.specialist_aliases.clone().unwrap_or_default(),
        types: team.specialist_types.clone().unwrap_or_default(),
        modes: team.specialist_modes.clone().unwrap_or_default(),
        format: if team.consensus != Some(true)
            && steps.is_empty()
            && team
                .specialist_aliases
                .as_ref()
                .is_none_or(BTreeMap::is_empty)
            && team.required_specialists.as_ref().is_none_or(Vec::is_empty)
            && team
                .specialist_types
                .as_ref()
                .is_none_or(BTreeMap::is_empty)
            && team
                .specialist_modes
                .as_ref()
                .is_none_or(BTreeMap::is_empty)
        {
            "arco-team-1"
        } else {
            "arco-team-2"
        }
        .into(),
        steps: steps
            .iter()
            .map(|step| SharedStep {
                brief: brief(step),
                kind: step.kind,
                next: step.next.clone(),
                send_back: step.send_back.clone(),
                carry_feedback: step.carry_feedback,
            })
            .collect(),
        name: name.into(),
        roles,
    })
    .expect("plain team fields")
}

fn parse_team(
    text: &str,
    agent: Option<&str>,
) -> Option<(String, WorkflowTeam, Vec<WorkflowStep>)> {
    if text.len() > 256 * 1024 {
        return None;
    }
    let input: SharedTeam = serde_json::from_str(text).ok()?;
    let format = if input.consensus != Some(true)
        && input.steps.is_empty()
        && input.modes.is_empty()
        && input.types.is_empty()
        && input.aliases.is_empty()
        && input.pins.is_empty()
    {
        "arco-team-1"
    } else {
        "arco-team-2"
    };
    if input.format != format
        || input.steps.len() > 50
        || input.name.trim().is_empty()
        || !(7..=6 + MAX_TEAM_SPECIALISTS).contains(&input.roles.len())
    {
        return None;
    }
    let mut team = starter(agent);
    team.consensus = input.consensus;
    team.custom_coordination = input.coordination;
    team.specialists.clear();
    let mut ids = HashSet::new();
    for r in input.roles {
        if !valid_brief(&r, &mut ids) {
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
    if ids.len() != 6 + team.specialists.len() {
        return None;
    }
    if !input.pins.is_empty() {
        let mut seen = HashSet::new();
        if input
            .pins
            .iter()
            .any(|id| !team.specialists.iter().any(|s| s.id == *id) || !seen.insert(id))
        {
            return None;
        }
        team.required_specialists = Some(input.pins);
    }
    if !input.types.is_empty() || !input.aliases.is_empty() {
        if input.types.iter().chain(&input.aliases).any(|(id, name)| {
            !team.specialists.iter().any(|s| s.id == *id)
                || name.trim().is_empty()
                || name.chars().count() > 64
                || name.chars().any(char::is_control)
        }) {
            return None;
        }
        if !input.types.is_empty() {
            team.specialist_types = Some(input.types);
        }
        if !input.aliases.is_empty() {
            team.specialist_aliases = Some(input.aliases);
        }
    }
    if !input.modes.is_empty() {
        if input
            .modes
            .iter()
            .any(|(id, _)| !team.specialists.iter().any(|s| s.id == *id))
        {
            return None;
        }
        team.specialist_modes = Some(input.modes);
    }
    let mut steps = Vec::new();
    for shared in input.steps {
        let r = shared.brief;
        if !valid_brief(&r, &mut ids) {
            return None;
        }
        let mut step = Editor::blank(shared.kind, agent.map(str::to_owned), &r.title);
        step.id = r.id;
        step.prompt = r.prompt;
        step.send_back_limit = r.limit;
        step.next = shared.next;
        step.send_back = shared.send_back;
        step.carry_feedback = shared.carry_feedback;
        steps.push(step);
    }
    // Only import complete, acyclic links. Reject ambiguous input before replacing a draft.
    let known: HashSet<_> = steps.iter().map(|s| s.id.as_str()).collect();
    for step in &steps {
        let mut seen = HashSet::new();
        if step
            .next
            .iter()
            .chain(&step.send_back)
            .any(|id| !known.contains(id.as_str()) || !seen.insert(id))
        {
            return None;
        }
        let earlier = ancestors(&steps, &step.id);
        if earlier.contains(&step.id) || step.send_back.iter().any(|id| !earlier.contains(id)) {
            return None;
        }
    }
    if !steps.is_empty() {
        team.custom = Some(true);
    }
    Some((input.name, team, steps))
}

#[test]
fn team_sharing_is_a_draft_with_local_settings() {
    let mut t = starter(Some("private-agent"));
    t.author
        .options
        .insert("access".into(), "private-access".into());
    let json = share("Project", &t, &[]);
    assert!(!json.contains("private-"));
    let (name, read, steps) = parse_team(&json, Some("local")).unwrap();
    assert_eq!(read.author.agent_id.as_deref(), Some("local"));
    assert_eq!(share(&name, &read, &steps), json);
    assert!(parse_team(&json.replace("\"code\"", "\"review\""), None).is_none());
    assert!(parse_team(&json.replacen('{', "{\"check\":\"unsafe\",", 1), None).is_none());
}

#[test]
fn portable_custom_roles_keep_links_without_copying_grants() {
    let mut team = starter(Some("private-agent"));
    team.specialist_modes = Some(BTreeMap::from([(
        "code".into(),
        WorkflowTeamMode::Analysis,
    )]));
    team.specialist_links = Some(BTreeMap::from([("code".into(), "private-link-key".into())]));
    let mut first = Editor::blank(
        WorkflowStepKind::Agent,
        Some("private-agent".into()),
        "Research",
    );
    first
        .options
        .insert("mode".into(), "private-permission".into());
    let mut second = Editor::blank(WorkflowStepKind::Human, None, "Decision");
    first.next.push(second.id.clone());
    second.send_back.push(first.id.clone());
    second.send_back_limit = 7;
    let json = share("Custom", &team, &[first, second]);
    assert!(!json.contains("private-"));
    let (name, imported, steps) = parse_team(&json, Some("local")).unwrap();
    assert_eq!(imported.custom, Some(true));
    assert_eq!(steps[0].agent_id.as_deref(), Some("local"));
    assert!(steps[0].options.is_empty() && steps[1].agent_id.is_none());
    assert_eq!(share(&name, &imported, &steps), json);
    let mut broken: Value = serde_json::from_str(&json).unwrap();
    broken["steps"][1]["next"] = json!([steps[0].id]);
    assert!(parse_team(&broken.to_string(), None).is_none());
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
                .map(|team| share(&editor.template.name, team, &editor.template.steps))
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
    if editor.template.updated_at == 0 && editor.template.steps.is_empty() {
        if ui
            .button(assets::t("team.applyJson"))
            .small()
            .outline()
            .clicked()
        {
            if let Some((name, team, steps)) = parse_team(text, agent) {
                editor.template.name = name;
                editor.template.team = Some(team);
                editor.team_role = None;
                editor.template.steps = steps;
                editor.template.start.clear();
                editor.selected = None;
                editor.removed = None;
                editor.team_open.clear();
                editor.show_saved_team();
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

/// Borrow the canonical profile for the duration of this frame. Only the chosen
/// role's instructions and settings are copied into the draft.
struct SpecialistSource<'a> {
    key: String,
    step: &'a WorkflowStep,
    category: Option<&'a str>,
    alias: Option<&'a str>,
    label: String,
}

impl SpecialistSource<'_> {
    fn matches(&self, filter: &str) -> bool {
        filter.is_empty() || self.label.to_lowercase().contains(filter)
    }
}

fn specialist_sources<'a>(
    current: &WorkflowTemplate,
    templates: &'a [WorkflowTemplate],
) -> Vec<SpecialistSource<'a>> {
    let mut seen: HashSet<_> = current
        .team
        .iter()
        .filter_map(|team| team.specialist_links.as_ref())
        .flat_map(|links| links.values().cloned())
        .collect();
    let mut choices = Vec::new();
    // A delivery step carries no nickname or category. Resolve shared keys in
    // this order regardless of how the templates were sorted in the sidebar.
    for (standalone, delivery) in [(true, false), (false, false), (false, true)] {
        for other in templates
            .iter()
            .filter(|t| t.id != current.id && t.profile_only() == standalone)
        {
            let Some(team) = &other.team else { continue };
            let steps = if delivery {
                &other.steps
            } else {
                &team.specialists
            };
            for step in steps {
                if step.kind != WorkflowStepKind::Agent || step.prompt.trim().is_empty() {
                    continue;
                }
                let key = team.specialist_key(other, &step.id);
                if !seen.insert(key.clone()) {
                    continue;
                }
                let category = team
                    .specialist_types
                    .as_ref()
                    .and_then(|m| m.get(&step.id))
                    .map(String::as_str);
                let alias = team
                    .specialist_aliases
                    .as_ref()
                    .and_then(|m| m.get(&step.id))
                    .map(String::as_str);
                let mut label = if standalone {
                    step.title.clone()
                } else if delivery {
                    format!(
                        "{} · {} · {}",
                        other.name,
                        assets::t("team.delivery"),
                        step.title
                    )
                } else {
                    format!("{} · {}", other.name, step.title)
                };
                if let Some(alias) = alias {
                    label.push_str(" @");
                    label.push_str(alias);
                }
                if let Some(category) = category {
                    label.push_str(" · ");
                    label.push_str(category);
                }
                choices.push(SpecialistSource {
                    key,
                    step,
                    category,
                    alias,
                    label,
                });
            }
        }
    }
    // Keep familiar names for ordinary entries. Disambiguate equal names without
    // exposing internal template IDs or merging unrelated people.
    let mut counts = HashMap::new();
    for source in &choices {
        *counts.entry(source.label.as_str()).or_insert(0) += 1;
    }
    let duplicates: Vec<_> = choices
        .iter()
        .enumerate()
        .filter_map(|(i, s)| (counts[s.label.as_str()] > 1).then_some(i))
        .collect();
    for i in duplicates {
        let source = &mut choices[i];
        let model = route::model_effort_label(source.step, None, None);
        if !model.is_empty() {
            source.label.push_str(" · ");
            source.label.push_str(&model);
        }
    }
    choices
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Destination {
    Roster,
    Delivery,
}

fn link_specialist(editor: &mut Editor, source: &SpecialistSource<'_>, destination: Destination) {
    let Some(team) = editor.template.team.as_ref() else {
        return;
    };
    if team
        .specialist_links
        .iter()
        .flat_map(|links| links.values())
        .any(|key| key == &source.key)
    {
        return;
    }
    let custom = editor.team_mode == WorkflowTeamMode::Custom;
    let role = source.step;
    let id = match destination {
        Destination::Delivery => {
            if !custom || editor.template.steps.len() >= 50 {
                return;
            }
            editor.add_after(WorkflowStepKind::Agent, role.agent_id.clone());
            let step = editor.template.steps.last_mut().unwrap();
            step.title.clone_from(&role.title);
            step.prompt.clone_from(&role.prompt);
            step.options.clone_from(&role.options);
            editor.link_error = false;
            step.id.clone()
        }
        Destination::Roster => {
            if team.specialists.len() >= MAX_TEAM_SPECIALISTS
                || (custom && !team.coordinates_custom())
            {
                return;
            }
            let mut step =
                Editor::blank(WorkflowStepKind::Agent, role.agent_id.clone(), &role.title);
            step.options.clone_from(&role.options);
            step.prompt.clone_from(&role.prompt);
            let id = step.id.clone();
            let team = editor.template.team.as_mut().unwrap();
            if let Some(category) = source.category {
                team.specialist_types
                    .get_or_insert_default()
                    .insert(id.clone(), category.into());
            }
            if let Some(alias) = source.alias {
                team.specialist_aliases
                    .get_or_insert_default()
                    .insert(id.clone(), alias.into());
            }
            team.specialists.push(step);
            team.specialist_modes
                .get_or_insert_default()
                .insert(id.clone(), editor.team_mode);
            id
        }
    };
    editor
        .template
        .team
        .as_mut()
        .unwrap()
        .specialist_links
        .get_or_insert_default()
        .insert(id.clone(), source.key.clone());
    editor.team_role = Some(id);
    editor.team_reveal = true;
}

fn reuse(ui: &mut Ui<'_>, editor: &mut Editor, templates: &[WorkflowTemplate]) {
    let Some(team) = &editor.template.team else {
        return;
    };
    let custom = editor.team_mode == WorkflowTeamMode::Custom;
    let coordinated = !custom || team.coordinates_custom();
    let roster = coordinated && team.specialists.len() < MAX_TEAM_SPECIALISTS;
    let delivery = custom && editor.template.steps.len() < 50;
    if !roster && !delivery {
        return;
    }
    let choices = specialist_sources(&editor.template, templates);
    if choices.is_empty() {
        return;
    }
    let mut destination = if coordinated {
        Destination::Roster
    } else {
        Destination::Delivery
    };
    let roster_label = format!(
        "{} · {}",
        assets::t("team.linkSpecialist"),
        only_mode(editor.team_mode)
    );
    let delivery_label = assets::t("team.insertSpecialist");
    if custom && coordinated {
        destination = ui.local("destination", || Destination::Roster);
        ui.row()
            .w_fill()
            .items_center()
            .flex_wrap()
            .gap(8)
            .children(|ui| {
                ui.radio(&mut destination, Destination::Roster, &roster_label)
                    .aria_label(assets::t("team.linkSpecialist"))
                    .disabled(!roster);
                ui.radio(&mut destination, Destination::Delivery, delivery_label)
                    .disabled(!delivery);
            });
        ui.local_mut("destination", || destination, |v| *v = destination);
    }
    let mut query = ui.local("filter", String::new);
    let hint = assets::t("team.findSpecialist");
    if ui
        .text_input(&mut query)
        .aria_label(hint)
        .placeholder(hint)
        .small()
        .w_fill()
        .changed()
    {
        ui.local_mut("filter", String::new, |v| v.clone_from(&query));
    }
    let filter = query.trim().to_lowercase();
    let (action, enabled) = match destination {
        Destination::Roster => (roster_label.as_str(), roster),
        Destination::Delivery => (delivery_label, delivery),
    };
    let mut menu = Vec::with_capacity(choices.len() + 1);
    menu.push(("", action));
    menu.extend(
        choices
            .iter()
            .filter(|s| s.matches(&filter))
            .map(|s| (s.key.as_str(), s.label.as_str())),
    );
    if menu.len() == 1 {
        ui.text(assets::t("find.noResults")).text_size(12.).muted();
        return;
    }
    let mut pick = "";
    if ui
        .select(&mut pick, &menu)
        .small()
        .aria_label(assets::t("team.reuse"))
        .disabled(!enabled)
        .w_fill()
        .changed()
        && let Some(source) = choices.iter().find(|s| s.key == pick)
    {
        link_specialist(editor, source, destination);
        ui.local_mut("filter", String::new, String::clear);
    }
}

fn linked_notice(ui: &mut Ui<'_>, key: &str, templates: &[WorkflowTemplate], own: &str) -> bool {
    let peers: Vec<_> = templates
        .iter()
        .filter(|t| {
            t.id != own
                && t.team.as_ref().is_some_and(|team| {
                    team.specialist_links
                        .iter()
                        .flat_map(|m| m.values())
                        .any(|v| v == key)
                        || team
                            .specialists
                            .iter()
                            .chain(&t.steps)
                            .any(|s| team.specialist_key(t, &s.id) == key)
                })
        })
        .map(|t| t.name.as_str())
        .collect();
    if peers.is_empty() {
        return false;
    }
    ui.row().w_fill().gap(6).items_center().children(|ui| {
        let text = assets::t("team.sync").replace("{names}", &peers.join(" · "));
        let ink = ui.theme().accent;
        ui.text(&text).text_size(11.5).text_color(ink).w_fill();
        ui.button(assets::t("team.unlink"))
            .small()
            .ghost()
            .clicked()
    })
}

fn only_mode(mode: WorkflowTeamMode) -> String {
    let name = assets::t(match mode {
        WorkflowTeamMode::Analysis => "team.analysis",
        WorkflowTeamMode::Implementation => "team.implementation",
        WorkflowTeamMode::Custom => "team.custom",
    });
    assets::t("team.onlyMode").replace("{mode}", name)
}

fn participation(ui: &mut Ui<'_>, scope: &mut Option<WorkflowTeamMode>) {
    use WorkflowTeamMode::*;
    // The wire format can express one mode or all coordinated modes, never a pair.
    let choices = [
        (Some(Analysis), only_mode(Analysis)),
        (Some(Implementation), only_mode(Implementation)),
        (Some(Custom), only_mode(Custom)),
        (None, assets::t("team.bothModes").to_owned()),
    ];
    let label = assets::t("team.participation");
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text(label).text_size(12.).muted();
        ui.select(scope, &choices)
            .aria_label(label)
            .small()
            .w_fill();
    });
}

fn set_scope(team: &mut WorkflowTeam, id: &str, scope: Option<WorkflowTeamMode>) {
    if team
        .specialist_modes
        .as_ref()
        .and_then(|m| m.get(id))
        .copied()
        == scope
    {
        return;
    }
    let modes = team.specialist_modes.get_or_insert_default();
    if let Some(mode) = scope {
        modes.insert(id.into(), mode);
    } else {
        modes.remove(id);
    }
}

struct SpecialistControls {
    scope: Option<WorkflowTeamMode>,
    pinned: bool,
    exchange: bool,
}

impl SpecialistControls {
    fn for_mode(team: &WorkflowTeam, id: &str, mode: WorkflowTeamMode) -> Option<Self> {
        if !team.participates(id, mode)
            || (mode == WorkflowTeamMode::Custom && !team.coordinates_custom())
        {
            return None;
        }
        Some(Self {
            scope: team
                .specialist_modes
                .as_ref()
                .and_then(|m| m.get(id))
                .copied(),
            pinned: team.required(id),
            exchange: team.consensus == Some(true),
        })
    }

    fn apply(self, team: &mut WorkflowTeam, id: &str) {
        set_scope(team, id, self.scope);
        if self.pinned != team.required(id) {
            let pins = team.required_specialists.get_or_insert_default();
            if self.pinned {
                pins.push(id.to_owned());
            } else {
                pins.retain(|s| s != id);
            }
        }
    }

    fn draw(&mut self, ui: &mut Ui<'_>, step: &mut WorkflowStep, open: bool) {
        let theme = ui.theme();
        ui.row()
            .w_fill()
            .items_center()
            .flex_wrap()
            .gap(8)
            .children(|ui| {
                let ink = if self.pinned {
                    theme.accent
                } else {
                    theme.muted_foreground
                };
                let icon = assets::icon_color_at(ui, "pin", false, ink, 14.);
                let label = assets::t(if self.pinned {
                    "team.mustJoin"
                } else {
                    "team.pin"
                });
                if ui
                    .button(label)
                    .small()
                    .outline()
                    .icon(&icon)
                    .tooltip(assets::t("team.pinHint"))
                    .clicked()
                {
                    self.pinned = !self.pinned;
                }
                if !open {
                    let range = self
                        .scope
                        .map(only_mode)
                        .unwrap_or_else(|| assets::t("team.bothModes").into());
                    ui.text(&range).text_size(11.5).muted();
                }
                if self.exchange {
                    limit_chip(ui, step);
                }
            });
        if open {
            participation(ui, &mut self.scope);
        }
    }
}

/// The role cards. Returns an agent whose options the user asked to read again.
fn roles(
    ui: &mut Ui<'_>,
    editor: &mut Editor,
    agents: &[(String, String)],
    templates: &[WorkflowTemplate],
) -> Option<String> {
    ui.column().w_fill().gap(5).children(|ui| {
        share_controls(ui, editor, agents.first().map(|a| a.0.as_str()));
        ui.text(assets::t("team.rolesHint"))
            .text_size(12.)
            .line_height(18.)
            .muted()
            .w_fill();
    });
    let custom = editor.team_mode == WorkflowTeamMode::Custom;
    let picker_key = (
        "reuse",
        editor.template.id.clone(),
        editor.team_mode as u8,
        editor.template.team.as_ref()?.coordinates_custom(),
    );
    ui.key(picker_key, |ui| {
        reuse(ui, editor, templates);
    });
    let team = editor.template.team.as_ref()?;
    if custom && !team.coordinates_custom() {
        return custom_roles(ui, editor, agents, templates);
    }
    // Snapshot just the roster order. Editing a scope moves the card on the
    // next frame without duplicating a row or copying every role's prompt.
    let roster: Vec<_> = team
        .specialists
        .iter()
        .map(|s| (s.id.clone(), team.participates(&s.id, editor.team_mode)))
        .collect();
    let available = roster.iter().filter(|(_, active)| *active).count();
    let has_pins = roster
        .iter()
        .any(|(id, active)| *active && team.required(id));
    let consensus = team.consensus == Some(true);
    let mut remove = None;
    let mut add = false;
    let mut toggled = None;
    let mut load = None;
    let mut card = |ui: &mut Ui<'_>, editor: &mut Editor, slot: Slot, id: &str, removable: bool| {
        let open = editor.team_open.contains(id);
        let options = &editor.options;
        let team = editor.template.team.as_mut().unwrap();
        let mut controls = if slot == Slot::Specialist {
            SpecialistControls::for_mode(team, id, editor.team_mode)
        } else {
            None
        };
        let step = match slot {
            Slot::Coordinator => &mut team.coordinator,
            Slot::Specialist => {
                let Some(step) = team.specialists.iter_mut().find(|s| s.id == id) else {
                    return;
                };
                step
            }
            Slot::Synthesis => &mut team.synthesis,
            Slot::Author => &mut team.author,
            Slot::Verifier => &mut team.verifier,
            Slot::Reviewer => &mut team.reviewer,
            Slot::Acceptance => &mut team.acceptance,
            Slot::Custom => return,
        };
        let chosen = editor.team_role.as_deref() == Some(id);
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
                controls.as_mut(),
            )
        }) {
            Some(CardAct::Remove) => remove = Some(id.to_owned()),
            Some(CardAct::Toggle) => toggled = Some(id.to_owned()),
            Some(CardAct::Load(key)) => load = Some(key),
            None => {}
        }
        ui.key((id, "scope"), |ui| {
            if let Some(controls) = controls {
                let saved = editor.template.team.as_mut().unwrap();
                controls.apply(saved, id);
                if open {
                    category_picker(ui, saved, id, templates, &mut editor.editing_types);
                }
                if let Some(links) = &mut saved.specialist_links
                    && let Some(key) = links.get(id)
                    && linked_notice(ui, key, templates, &editor.template.id)
                {
                    links.remove(id);
                }
            }
        });
    };
    heading(
        ui,
        assets::t("team.coordination"),
        None,
        consensus.then(|| assets::t("team.consensusHint")),
    );
    card(ui, editor, Slot::Coordinator, TEAM_COORDINATOR, false);
    heading(
        ui,
        assets::t(if has_pins {
            "team.role.specialist"
        } else {
            "team.specialists"
        }),
        Some(available.to_string()),
        Some(assets::t("team.pinHint")),
    );
    for (id, _) in roster.iter().filter(|(_, active)| *active) {
        card(ui, editor, Slot::Specialist, id, roster.len() > 1);
    }
    if available < roster.len() {
        heading(
            ui,
            assets::t("team.otherModes"),
            Some((roster.len() - available).to_string()),
            None,
        );
        let team = editor.template.team.as_mut()?;
        for (id, _) in roster.iter().filter(|(_, active)| !*active) {
            let Some(step) = team.specialists.iter().find(|s| s.id == *id) else {
                continue;
            };
            let mut scope = team
                .specialist_modes
                .as_ref()
                .and_then(|m| m.get(id))
                .copied();
            ui.key((id, "other"), |ui| {
                ui.column().w_fill().gap(6).children(|ui| {
                    ui.row().w_fill().gap(6).items_center().children(|ui| {
                        ui.text(&step.title)
                            .tooltip(&step.title)
                            .text_size(12.5)
                            .font_medium()
                            .truncate()
                            .w_fill();
                        if team.required(id) {
                            let ink = ui.theme().muted_foreground;
                            let icon = assets::icon_color_at(ui, "pin", false, ink, 14.);
                            ui.image(&icon)
                                .size(14, 14)
                                .tooltip(assets::t("team.pinHint"));
                        }
                    });
                    participation(ui, &mut scope);
                });
            });
            set_scope(team, id, scope);
        }
    }
    if roster.len() < MAX_TEAM_SPECIALISTS {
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
                        ui.text(format_args!("{}/{MAX_TEAM_SPECIALISTS}", roster.len()))
                            .text_size(11.5)
                            .muted()
                            .tabular_nums(true);
                    });
            })
            .clicked();
    }
    heading(ui, assets::t("team.delivery"), None, None);
    if !custom {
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
    }
    if let Some(id) = toggled
        && !editor.team_open.remove(&id)
    {
        editor.team_open.insert(id);
    }
    if let Some(id) = remove
        && let Some(team) = editor.template.team.as_mut()
    {
        team.specialists.retain(|s| s.id != id);
        if let Some(pins) = &mut team.required_specialists {
            pins.retain(|s| s != &id);
        }
        if let Some(aliases) = &mut team.specialist_aliases {
            aliases.remove(&id);
        }
        if let Some(types) = &mut team.specialist_types {
            types.remove(&id);
        }
        if let Some(modes) = &mut team.specialist_modes {
            modes.remove(&id);
        }
        if let Some(links) = &mut team.specialist_links {
            links.remove(&id);
        }
    }
    if custom {
        load = custom_roles(ui, editor, agents, templates).or(load);
    }
    if add {
        editor.add_specialist(agents.first().map(|a| a.0.as_str()));
    }
    load
}

/// The selected step is the insertion point, including when it has several
/// outgoing branches. Offer the same ordering as the route, not creation order.
fn insertion_point(ui: &mut Ui<'_>, editor: &mut Editor) {
    let steps = &editor.template.steps;
    if steps.is_empty() {
        return;
    }
    let stages = route::custom_stages(steps);
    let options: Vec<_> = stages
        .iter()
        .flatten()
        .map(|&i| {
            let step = &steps[i];
            let label = assets::t("team.addAfter").replace("{name}", &step.title);
            (step.id.as_str(), label)
        })
        .collect();
    let mut anchor = editor.selected.as_deref().unwrap_or_default();
    let label = options
        .iter()
        .find(|(id, _)| *id == anchor)
        .map_or(assets::t("workflow.start"), |(_, label)| label.as_str());
    if ui
        .select(&mut anchor, &options)
        .small()
        .aria_label(label)
        .tooltip(label)
        .w_fill()
        .changed()
    {
        editor.selected = Some(anchor.to_owned());
        editor.team_role = editor.selected.clone();
        editor.link_error = false;
    }
}

fn delivery_controls(ui: &mut Ui<'_>, editor: &mut Editor, agents: &[(String, String)]) {
    let count = editor.template.steps.len();
    let mut preset = None;
    let mut add = None;
    let mut parallel = false;
    let mut undo = false;
    ui.column().w_fill().gap(8).children(|ui| {
        insertion_point(ui, editor);
        ui.row()
            .w_fill()
            .items_center()
            .flex_wrap()
            .gap(6)
            .children(|ui| {
                let trigger = ui
                    .button(assets::t("team.addDelivery"))
                    .small()
                    .primary()
                    .disabled(count >= 50)
                    .response();
                ui.dropdown_menu(&trigger).children(|ui| {
                    let team = editor.template.team.as_ref().unwrap();
                    for role in [
                        &team.synthesis,
                        &team.author,
                        &team.verifier,
                        &team.reviewer,
                        &team.acceptance,
                    ] {
                        if ui.key(&role.id, |ui| ui.menu_item(&role.title).clicked()) {
                            let mut step = role.clone();
                            if step.id == TEAM_SYNTHESIS {
                                step.agent_id.clone_from(&team.coordinator.agent_id);
                                step.options.clone_from(&team.coordinator.options);
                            }
                            add = Some(step.kind);
                            preset = Some(step);
                        }
                    }
                });
                for (kind, key, icon) in [
                    (WorkflowStepKind::Agent, "workflow.addAgentStep", "bot"),
                    (WorkflowStepKind::Human, "workflow.addHumanStep", "hand"),
                ] {
                    let glyph = assets::icon_color_at(ui, icon, false, ui.theme().foreground, 14.);
                    if ui
                        .button(assets::t(key))
                        .small()
                        .outline()
                        .icon(&glyph)
                        .disabled(count >= 50)
                        .clicked()
                    {
                        add = Some(kind);
                    }
                }
                if editor.selected.is_some() {
                    let glyph =
                        assets::icon_color_at(ui, "git-branch", false, ui.theme().foreground, 14.);
                    parallel = ui
                        .button(assets::t("workflow.addBeside"))
                        .small()
                        .ghost()
                        .icon(&glyph)
                        .disabled(count >= 50)
                        .clicked();
                }
                if editor.removed.is_some() {
                    undo = assets::button(ui, "undo-2", assets::t("common.undo"));
                }
                ui.text(format!("{count}/50")).text_size(11.5).muted();
            });
    });
    if add.is_some() || parallel || undo {
        let first = agents.first().map(|(id, _)| id.clone());
        let anchor = editor.selected.clone();
        if let Some(kind) = add {
            editor.add_after(kind, first);
            if let Some(mut role) = preset {
                let step = editor.template.steps.last_mut().unwrap();
                if matches!(role.id.as_str(), TEAM_REVIEWER | TEAM_ACCEPTANCE) {
                    role.send_back = anchor.into_iter().collect();
                    // Show the default return path immediately so it can be changed.
                    editor.team_open.insert(step.id.clone());
                }
                role.id.clone_from(&step.id);
                role.next.clone_from(&step.next);
                *step = role;
            }
        } else if let Some(id) = anchor.filter(|_| parallel) {
            editor.add_beside(&id, false, first.as_deref());
        } else if undo {
            editor.undo_remove();
        }
        editor.team_role = editor.selected.clone();
        editor.team_reveal = true;
        editor.link_error = false;
    }
}

fn custom_roles(
    ui: &mut Ui<'_>,
    editor: &mut Editor,
    agents: &[(String, String)],
    templates: &[WorkflowTemplate],
) -> Option<String> {
    let mut load = None;
    let mut remove = None;
    let mut link = None;
    let steps = &mut editor.template.steps;
    let stages = route::custom_stages(steps);
    for group in &stages {
        for &index in group {
            let id = steps[index].id.clone();
            let open = editor.team_open.contains(&id);
            let chosen = editor.team_role.as_ref() == Some(&id);
            let action = ui.key(&id, |ui| {
                let act = role_card(
                    ui,
                    &mut steps[index],
                    Slot::Custom,
                    agents,
                    &editor.options,
                    &editor.options_pending,
                    chosen,
                    true,
                    open,
                    chosen && editor.team_reveal,
                    None,
                );
                if let Some(links) = editor
                    .template
                    .team
                    .as_mut()
                    .and_then(|t| t.specialist_links.as_mut())
                    && let Some(key) = links.get(&id)
                    && (steps[index].kind == WorkflowStepKind::Human
                        || linked_notice(ui, key, templates, &editor.template.id))
                {
                    links.remove(&id);
                }
                if open {
                    let (step, later, targets) = routing_options(steps, index, &stages);
                    if let Some((to, back)) = inspector::routing(ui, step, &later, &targets) {
                        link = Some((id.clone(), to, back));
                    }
                    if targets.is_empty() {
                        ui.text(assets::t("team.noReturnTargets"))
                            .text_size(11.5)
                            .muted()
                            .w_fill();
                    }
                    if chosen && editor.link_error {
                        let danger = ui.theme().danger;
                        ui.text(assets::t("workflow.invalidLink"))
                            .text_size(12.)
                            .text_color(danger)
                            .w_fill();
                    }
                }
                act
            });
            match action {
                Some(CardAct::Toggle) => {
                    editor.team_role = Some(id.clone());
                    editor.selected = Some(id.clone());
                    if !editor.team_open.remove(&id) {
                        editor.team_open.insert(id);
                    }
                    editor.link_error = false;
                }
                Some(CardAct::Remove) => remove = Some(id),
                Some(CardAct::Load(key)) => load = Some(key),
                None => {}
            }
        }
    }
    editor.team_reveal = false;
    if let Some(id) = remove {
        let anchor = editor.selected.take().filter(|s| s != &id);
        editor.remove(&id);
        editor.team_open.remove(&id);
        editor.selected = anchor.or_else(|| {
            editor
                .template
                .steps
                .iter()
                .rev()
                .find(|s| s.next.is_empty())
                .map(|s| s.id.clone())
        });
        editor.team_role = editor.selected.clone();
        editor.link_error = false;
    } else if let Some((from, to, back)) = link {
        editor.link_error = !editor.connect(&from, &to, back);
        editor.selected = Some(from.clone());
        editor.team_role = Some(from);
    }
    load
}

type RoutingOptions<'a> = Vec<(&'a str, &'a str)>;

/// Keep the nearest upstream stages first. Parallel peers of the current step
/// can be connected as successors but can never receive its send-backs.
fn routing_options<'a>(
    steps: &'a mut [WorkflowStep],
    index: usize,
    stages: &[Vec<usize>],
) -> (&'a mut WorkflowStep, RoutingOptions<'a>, RoutingOptions<'a>) {
    let earlier = ancestors(steps, &steps[index].id);
    let (left, tail) = steps.split_at_mut(index);
    let (step, right) = tail.split_first_mut().unwrap();
    let mut later = Vec::new();
    let mut targets = Vec::new();
    for &i in stages.iter().flatten() {
        if i == index {
            continue;
        }
        let other = if i < index {
            &left[i]
        } else {
            &right[i - index - 1]
        };
        let item = (other.id.as_str(), other.title.as_str());
        if earlier.contains(&other.id) {
            targets.push(item);
        } else {
            later.push(item);
        }
    }
    targets.reverse();
    (step, later, targets)
}

#[cfg(test)]
mod team_editor_tests {
    use super::*;
    use WorkflowTeamMode::{Analysis, Custom, Implementation};

    fn draft() -> Editor {
        let mut editor = Editor::new(None);
        editor.apply_team(Some("fake"));
        editor
    }

    #[test]
    fn new_profiles_and_roster_entries_never_send_the_placeholder() {
        let mut editor = draft();
        editor.team_mode = Implementation;
        editor.new_specialist();
        let team = editor.template.team.as_ref().unwrap();
        let entry = team.specialists.last().unwrap();
        assert!(entry.prompt.is_empty());
        assert!(!entry.title.is_empty());
        assert!(team.participates(&entry.id, Implementation));
        assert!(!team.participates(&entry.id, Analysis));
        assert!(!team.participates(&entry.id, Custom));

        let team = editor.template.team.as_mut().unwrap();
        team.profile_only = Some(true);
        team.specialists.clear();
        team.specialist_modes = None;
        editor.new_specialist();
        let team = editor.template.team.as_ref().unwrap();
        assert!(team.specialists[0].title.is_empty());
        assert!(team.specialists[0].prompt.is_empty());
        assert!(team.specialist_modes.is_none());
    }

    #[test]
    fn switching_modes_preserves_pins_without_expanding_the_roster() {
        let mut team = starter(Some("fake"));
        team.consensus = Some(true);
        set_scope(&mut team, "code", Some(Analysis));
        let mut controls = SpecialistControls::for_mode(&team, "code", Analysis).unwrap();
        assert!(controls.exchange);
        controls.pinned = true;
        controls.apply(&mut team, "code");
        let saved = team.clone();
        assert!(SpecialistControls::for_mode(&team, "code", Implementation).is_none());
        assert!(SpecialistControls::for_mode(&team, "tests", Custom).is_none());
        let controls = SpecialistControls::for_mode(&team, "code", Analysis).unwrap();
        assert!(controls.pinned);
        controls.apply(&mut team, "code");
        assert_eq!(team, saved);

        set_scope(&mut team, "code", Some(Implementation));
        assert!(SpecialistControls::for_mode(&team, "code", Analysis).is_none());
        assert!(
            SpecialistControls::for_mode(&team, "code", Implementation)
                .unwrap()
                .pinned
        );
        team.custom_coordination = Some(true);
        assert!(SpecialistControls::for_mode(&team, "code", Custom).is_none());
        set_scope(&mut team, "code", None);
        for mode in [Analysis, Implementation, Custom] {
            assert!(
                SpecialistControls::for_mode(&team, "code", mode)
                    .unwrap()
                    .pinned
            );
        }
    }

    fn source() -> WorkflowTemplate {
        let mut template = draft().template;
        let team = template.team.as_mut().unwrap();
        team.profile_only = Some(true);
        team.specialists.truncate(1);
        team.specialists[0].title = "Tester".into();
        team.specialists[0]
            .options
            .insert("model".into(), "small".into());
        team.specialists[0].send_back_limit = 1;
        team.specialist_aliases = Some(BTreeMap::from([("code".into(), "Scout".into())]));
        team.specialist_types = Some(BTreeMap::from([("code".into(), "QA".into())]));
        team.specialist_links = Some(BTreeMap::from([("code".into(), "shared".into())]));
        template
    }

    #[test]
    fn shared_sources_prefer_profiles_then_rosters_over_delivery_steps() {
        let mut editor = draft();
        let profile = source();
        let mut roster = source();
        let team = roster.team.as_mut().unwrap();
        team.profile_only = None;
        team.specialists[0].title = "Roster".into();
        let mut graph = draft().template;
        let team = graph.team.as_mut().unwrap();
        let mut step = team.specialists.pop().unwrap();
        step.id = "delivery".into();
        team.specialist_links = Some(BTreeMap::from([(step.id.clone(), "shared".into())]));
        graph.steps.push(step);
        let mut templates = vec![graph, roster, profile];
        let choices = specialist_sources(&editor.template, &templates[..2]);
        let linked = choices.iter().find(|s| s.key == "shared").unwrap();
        assert_eq!(linked.step.title, "Roster");
        assert_eq!(linked.alias, Some("Scout"));
        for _ in 0..2 {
            let choices = specialist_sources(&editor.template, &templates);
            assert_eq!(choices.iter().filter(|s| s.key == "shared").count(), 1);
            let first = &choices[0];
            assert_eq!(first.step.title, "Tester");
            assert!(first.matches("tester") && first.matches("@scout") && first.matches("qa"));
            assert!(!first.matches("missing"));
            templates.reverse();
        }
        editor.team_mode = Custom;
        editor.template.team.as_mut().unwrap().custom_coordination = Some(true);
        let choices = specialist_sources(&editor.template, &templates);
        link_specialist(&mut editor, &choices[0], Destination::Roster);
        assert!(editor.template.steps.is_empty());
        let team = editor.template.team.as_ref().unwrap();
        let step = team.specialists.last().unwrap();
        assert_eq!(step.options["model"], "small");
        assert_eq!(team.specialist_aliases.as_ref().unwrap()[&step.id], "Scout");
        assert_eq!(team.specialist_types.as_ref().unwrap()[&step.id], "QA");
        assert!(team.participates(&step.id, Custom));
        assert!(!team.participates(&step.id, Analysis));
        assert!(!team.required(&step.id));
        assert_eq!(step.send_back_limit, 3);
        assert!(
            specialist_sources(&editor.template, &templates)
                .iter()
                .all(|s| s.key != "shared")
        );
    }

    #[test]
    fn custom_stages_keep_sibling_order_and_unreachable_drafts_editable() {
        let mut steps: Vec<_> = ["first", "second", "third", "fourth", "loop"]
            .into_iter()
            .map(|id| role(id, "team.role.specialist", "team.brief.tests", Some("fake")))
            .collect();
        steps[0].next.push("fourth".into());
        steps[1].next.push("third".into());
        steps[4].next.push("loop".into());
        assert_eq!(
            route::custom_stages(&steps),
            [vec![0, 1], vec![2, 3], vec![4]]
        );
    }

    #[test]
    fn inserting_a_delivery_role_preserves_edges_and_only_offers_upstream_returns() {
        let mut editor = draft();
        editor.team_mode = Custom;
        editor.add_after(WorkflowStepKind::Agent, Some("fake".into()));
        let first = editor.selected.clone().unwrap();
        editor.add_after(WorkflowStepKind::Human, None);
        let last = editor.selected.clone().unwrap();
        editor.template.steps[1].send_back.push(first.clone());
        editor.selected = Some(first.clone());
        let templates = [source()];
        let sources = specialist_sources(&editor.template, &templates);
        link_specialist(&mut editor, &sources[0], Destination::Roster);
        assert_eq!(editor.template.team.as_ref().unwrap().specialists.len(), 2);
        link_specialist(&mut editor, &sources[0], Destination::Delivery);
        let inserted = editor.selected.clone().unwrap();
        let team = editor.template.team.as_ref().unwrap();
        assert_eq!(team.specialist_links.as_ref().unwrap()[&inserted], "shared");
        assert!(team.specialist_aliases.is_none() && team.specialist_types.is_none());
        let steps = &mut editor.template.steps;
        assert_eq!(steps[0].next, [inserted.clone()]);
        assert_eq!(steps[2].next, [last]);
        assert_eq!(steps[1].send_back, [first.clone()]);
        let stages = route::custom_stages(steps);
        assert_eq!(stages, [vec![0], vec![2], vec![1]]);
        let (_, _, targets) = routing_options(steps, 1, &stages);
        assert_eq!(targets[0].0, inserted);
        assert_eq!(targets[1].0, first);
        assert!(routing_options(steps, 0, &stages).2.is_empty());
        editor.add_beside(&inserted, false, Some("fake"));
        let steps = &mut editor.template.steps;
        let stages = route::custom_stages(steps);
        let (_, later, targets) = routing_options(steps, 2, &stages);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].0, first);
        assert_eq!(later.len(), 2);
    }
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
    specialist: Option<&mut SpecialistControls>,
) -> Option<CardAct> {
    let theme = ui.theme();
    let custom = slot == Slot::Custom;
    let human = step.kind == WorkflowStepKind::Human;
    let inherits = slot == Slot::Synthesis;
    let mut act = None;
    let settings = custom || (!human && !inherits);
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
                        format!(
                            "{} · {}",
                            assets::t(if custom {
                                "workflow.deleteStep"
                            } else {
                                "team.removeSpecialist"
                            }),
                            step.title
                        ),
                    )
                {
                    act = Some(CardAct::Remove);
                }
            });
            if custom && human && !open {
                ui.text(assets::t("team.you")).text_size(12.).muted();
            } else if settings && !open {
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
            if let Some(controls) = specialist {
                controls.draw(ui, step, open);
            }
            if settings && open {
                ui.separator();
                if custom {
                    inspector::kind_picker(ui, step, agents);
                }
                if step.kind == WorkflowStepKind::Agent
                    && let Some(key) =
                        agent_fields(ui, step, agents, options, pending, slot.reads())
                {
                    act = Some(CardAct::Load(key));
                }
                if slot == Slot::Reviewer {
                    limit_chip(ui, step);
                }
                ui.separator();
            } else if human && !custom {
                limit_chip(ui, step);
            } else if inherits {
                ui.text(assets::t("team.sameAsCoordinator"))
                    .text_size(12.)
                    .muted()
                    .w_fill();
            }
            let prompt = assets::t(if custom && step.kind == WorkflowStepKind::Human {
                "workflow.question"
            } else {
                "team.brief"
            });
            ui.textarea(&mut step.prompt)
                .aria_label(prompt)
                .placeholder(if slot == Slot::Specialist {
                    assets::t("team.brief.specialist")
                } else {
                    prompt
                })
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
            if ui
                .button("−")
                .small()
                .ghost()
                .disabled(step.send_back_limit == 0)
                .aria_label(format!("{label} − 1 · {}", step.title))
                .clicked()
            {
                step.send_back_limit -= 1;
            }
            ui.text(step.send_back_limit.to_string())
                .text_size(12.)
                .font_semibold()
                .tabular_nums(true);
            if ui
                .button("+")
                .small()
                .ghost()
                .disabled(step.send_back_limit >= MAX_SEND_BACK_LIMIT)
                .aria_label(format!("{label} + 1 · {}", step.title))
                .clicked()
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

fn category_picker(
    ui: &mut Ui<'_>,
    team: &mut WorkflowTeam,
    id: &str,
    templates: &[WorkflowTemplate],
    editing: &mut HashMap<String, String>,
) {
    let mut alias = team
        .specialist_aliases
        .as_ref()
        .and_then(|m| m.get(id))
        .cloned()
        .unwrap_or_default();
    ui.row().w_fill().items_center().gap(8).children(|ui| {
        let label = assets::t("team.alias");
        ui.text(label).text_size(12.).muted();
        let old = alias.clone();
        ui.text_input(&mut alias)
            .aria_label(label)
            .placeholder(assets::t("team.aliasHint"))
            .w_fill();
        if alias != old {
            let aliases = team.specialist_aliases.get_or_insert_default();
            let name = alias
                .trim_start()
                .trim_start_matches('@')
                .chars()
                .filter(|c| !c.is_control())
                .take(64)
                .collect::<String>();
            if name.trim().is_empty() {
                aliases.remove(id);
            } else {
                aliases.insert(id.into(), name);
            }
        }
    });
    let mut types = std::collections::BTreeSet::from([
        assets::t("team.kindDesign"),
        assets::t("team.kindDevelopment"),
        assets::t("team.kindTesting"),
        assets::t("team.kindDiagnosis"),
    ]);
    for template in templates {
        if let Some(map) = template
            .team
            .as_ref()
            .and_then(|t| t.specialist_types.as_ref())
        {
            types.extend(map.values().map(String::as_str));
        }
    }
    let name = team
        .specialist_types
        .as_ref()
        .and_then(|m| m.get(id))
        .cloned()
        .unwrap_or_default();
    let mut menu = vec![("", assets::t("team.uncategorized"))];
    if !name.is_empty() {
        types.insert(&name);
    }
    menu.extend(types.iter().map(|&s| (s, s)));
    menu.push(("\0", assets::t("team.newType")));
    let entering = editing.contains_key(id);
    let mut pick = name.as_str();
    let label = assets::t("team.specialistType");
    let mut next = editing.get(id).cloned().unwrap_or_else(|| name.clone());
    let before = next.clone();
    ui.row().w_fill().items_center().gap(8).children(|ui| {
        ui.text(label).text_size(12.).muted();
        if entering {
            ui.text_input(&mut next)
                .autofocus()
                .aria_label(assets::t("team.newType"))
                .placeholder(assets::t("team.newType"))
                .w_fill();
            if ui
                .button(assets::t("team.existingType"))
                .ghost()
                .small()
                .clicked()
            {
                editing.remove(id);
            }
        } else if ui
            .select(&mut pick, &menu)
            .aria_label(label)
            .small()
            .w_fill()
            .changed()
        {
            if pick == "\0" {
                editing.insert(id.to_owned(), String::new());
            } else {
                next = pick.into();
            }
        }
    });
    if next != before {
        if let Some(draft) = editing.get_mut(id) {
            draft.clone_from(&next);
        }
        let types = team.specialist_types.get_or_insert_default();
        if next.trim().is_empty() {
            types.remove(id);
        } else {
            next = next.chars().filter(|c| !c.is_control()).take(64).collect();
            types.insert(id.into(), next);
        }
    }
}

pub(super) fn profile(
    ui: &mut Ui<'_>,
    editor: &mut Editor,
    id: &str,
    agents: &[(String, String)],
    templates: &[WorkflowTemplate],
) -> Option<String> {
    let team = editor.template.team.as_mut()?;
    let theme = ui.theme();
    ui.column().w_fill().max_w(740).gap(12).children(|ui| {
        if let Some(links) = &mut team.specialist_links
            && let Some(key) = links.get(id)
            && linked_notice(ui, key, templates, &editor.template.id)
        {
            links.remove(id);
        }
        let show_limit = team.consensus == Some(true);
        let load = ui
            .column()
            .w_fill()
            .gap(14)
            .p(18)
            .rounded(16)
            .bg(theme.surface)
            .border(1, theme.border)
            .children(|ui| {
                let step = team.specialists.iter_mut().find(|s| s.id == id)?;
                ui.row().w_fill().gap(10).items_center().children(|ui| {
                    canvas::sized_mark(
                        ui,
                        step.agent_id.as_deref().map(arco_proto::harness_of),
                        26.,
                    );
                    ui.text_input(&mut step.title)
                        .aria_label(assets::t("workflow.stepTitle"))
                        .placeholder(assets::t("workflow.stepTitle"))
                        .w_fill();
                });
                category_picker(ui, team, id, templates, &mut editor.editing_types);
                let step = team.specialists.iter_mut().find(|s| s.id == id)?;
                ui.separator();
                let load = agent_fields(
                    ui,
                    step,
                    agents,
                    &editor.options,
                    &editor.options_pending,
                    true,
                );
                ui.separator();
                if show_limit {
                    limit_chip(ui, step);
                }
                let label = assets::t("team.brief");
                ui.text(label).text_size(13.).font_semibold();
                ui.textarea(&mut step.prompt)
                    .aria_label(label)
                    .placeholder(assets::t("team.brief.specialist"))
                    .multiline(7)
                    .max_rows(20)
                    .w_fill();
                load
            });
        ui.column()
            .w_fill()
            .gap(12)
            .p(18)
            .rounded(16)
            .bg(theme.surface)
            .border(1, theme.border)
            .children(|ui| {
                ui.text(assets::t("team.specialistHint"))
                    .text_size(12.)
                    .muted()
                    .w_fill();
            });
        load
    })
}
