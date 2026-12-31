//! Saved teams: validation, access classification, the coordinator's plan and the graph that a
//! plan expands into. Nothing here does I/O, so the state machine and tests use it directly.
//!
//! A team can have a custom graph. A built-in run starts on the route the user selected or asks a
//! coordinator to select specialists. A planner never grants permission to implement.

use std::collections::{BTreeMap, BTreeSet};

use arco_agent_api::Result;
use arco_proto::{
    CHILD_SESSIONS_OPTION, ConfigOption, harness_of,
    rpc::{
        MAX_TEAM_SPECIALISTS, TEAM_ACCEPTANCE, TEAM_AUTHOR, TEAM_COORDINATOR, TEAM_REVIEWER,
        TEAM_SYNTHESIS, TEAM_VERIFIER, TeamAssignment, TeamPolicy, TeamReview, TeamRoute,
        WorkflowAccess, WorkflowStep, WorkflowStepKind, WorkflowTeam, WorkflowTeamMember,
        WorkflowTeamMode, WorkflowTeamRole, WorkflowTemplate,
    },
};
use serde::Deserialize;

use super::{MAX_LIMIT, store};
use crate::{access::Access, bad_request};

/// The JSON of a plan may not be longer than this.
pub(super) const PLAN_BYTES: usize = 16 * 1024;
const FENCE: &str = "```arco-plan";

/// Every role of `team` with its fixed kind, in roster order.
pub(super) fn roles(team: &WorkflowTeam) -> Vec<(WorkflowTeamRole, &WorkflowStep)> {
    let mut roles = vec![(WorkflowTeamRole::Coordinator, &team.coordinator)];
    roles.extend(
        team.specialists
            .iter()
            .map(|s| (WorkflowTeamRole::Specialist, s)),
    );
    roles.extend([
        (WorkflowTeamRole::Synthesis, &team.synthesis),
        (WorkflowTeamRole::Author, &team.author),
        (WorkflowTeamRole::Verifier, &team.verifier),
        (WorkflowTeamRole::Reviewer, &team.reviewer),
        (WorkflowTeamRole::Acceptance, &team.acceptance),
    ]);
    roles
}

/// The roles that a run in `mode` may use.
pub(super) fn in_mode(role: WorkflowTeamRole, mode: WorkflowTeamMode) -> bool {
    use WorkflowTeamRole as R;
    match role {
        R::Custom => mode == WorkflowTeamMode::Custom,
        R::Coordinator | R::Specialist => true,
        R::Synthesis => mode == WorkflowTeamMode::Analysis,
        R::Author | R::Verifier | R::Reviewer | R::Acceptance => {
            mode == WorkflowTeamMode::Implementation
        }
    }
}

/// Reads only. These roles start with the narrowest confirmed read or plan option.
pub(super) fn reads(role: WorkflowTeamRole) -> bool {
    matches!(
        role,
        WorkflowTeamRole::Coordinator
            | WorkflowTeamRole::Specialist
            | WorkflowTeamRole::Synthesis
            | WorkflowTeamRole::Reviewer
    )
}

/// The shape of a saved team. Agents and accounts are checked by the caller.
pub(super) fn check_team(template: &WorkflowTemplate) -> Result<()> {
    let Some(team) = &template.team else {
        return Err(bad_request("Not a team"));
    };
    store::check_id(&template.id)?;
    if template.name.trim().is_empty() {
        return Err(bad_request("A workflow needs a name"));
    }
    if team.custom == Some(true) {
        super::check_shape(template)?;
        for step in &template.steps {
            if matches!(
                step.id.as_str(),
                TEAM_COORDINATOR
                    | TEAM_AUTHOR
                    | TEAM_VERIFIER
                    | TEAM_REVIEWER
                    | TEAM_ACCEPTANCE
                    | TEAM_SYNTHESIS
            ) || team.specialists.iter().any(|s| s.id == step.id)
            {
                return Err(bad_request(
                    "Custom step IDs must be distinct from team roles",
                ));
            }
            if step.title.trim().is_empty()
                || step.options.contains_key(CHILD_SESSIONS_OPTION)
                || (step.kind == WorkflowStepKind::Human
                    && (step.agent_id.is_some() || !step.options.is_empty()))
            {
                return Err(bad_request(
                    "Invalid title, agent or options for a custom team step",
                ));
            }
        }
    } else if !template.steps.is_empty() || !template.start.is_empty() {
        return Err(bad_request(
            "Enable the custom team graph before saving steps",
        ));
    }
    if team.specialists.is_empty() || team.specialists.len() > MAX_TEAM_SPECIALISTS {
        return Err(bad_request(format!(
            "A team has 1 to {MAX_TEAM_SPECIALISTS} specialists"
        )));
    }
    let fixed = [
        (&team.coordinator, TEAM_COORDINATOR),
        (&team.synthesis, TEAM_SYNTHESIS),
        (&team.author, TEAM_AUTHOR),
        (&team.verifier, TEAM_VERIFIER),
        (&team.reviewer, TEAM_REVIEWER),
        (&team.acceptance, TEAM_ACCEPTANCE),
    ];
    for (step, id) in fixed {
        if step.id != id {
            return Err(bad_request(format!("The team role {id} has another ID")));
        }
    }
    let mut ids = BTreeSet::new();
    for (role, step) in roles(team) {
        store::check_id(&step.id)?;
        if !ids.insert(step.id.as_str()) {
            return Err(bad_request(format!("Role id {} is used twice", step.id)));
        }
        if step.title.trim().is_empty() {
            return Err(bad_request("Every team role needs a title"));
        }
        if !step.next.is_empty() || !step.send_back.is_empty() {
            return Err(bad_request(
                "Team roles follow the team policy and have no edges of their own",
            ));
        }
        if step.send_back_limit > MAX_LIMIT {
            return Err(bad_request(format!(
                "A step may send back at most {MAX_LIMIT} times"
            )));
        }
        if step.options.contains_key(CHILD_SESSIONS_OPTION) {
            return Err(bad_request(
                "Team roles cannot start child sessions. Remove that option.",
            ));
        }
        let human = role == WorkflowTeamRole::Acceptance;
        let kind = if human {
            WorkflowStepKind::Human
        } else {
            WorkflowStepKind::Agent
        };
        if step.kind != kind {
            return Err(bad_request(format!(
                "The team role {} has the wrong kind",
                step.title
            )));
        }
        let agent = step.agent_id.as_deref().filter(|a| !a.is_empty());
        match role {
            WorkflowTeamRole::Acceptance | WorkflowTeamRole::Synthesis => {
                // The synthesis runs with the coordinator's agent, account and options.
                if agent.is_some() || !step.options.is_empty() {
                    return Err(bad_request(format!(
                        "{} takes no agent or options of its own",
                        step.title
                    )));
                }
            }
            _ if agent.is_none() => {
                return Err(bad_request(format!("Step {} needs an agent", step.title)));
            }
            _ => {}
        }
        if role == WorkflowTeamRole::Specialist && step.prompt.trim().is_empty() {
            return Err(bad_request(format!(
                "The specialist {} needs a responsibility",
                step.title
            )));
        }
    }
    Ok(())
}

/// The agent a role runs with. The synthesis uses the coordinator's.
pub(super) fn agent_of<'t>(
    team: &'t WorkflowTeam,
    role: WorkflowTeamRole,
    step: &'t WorkflowStep,
) -> Option<&'t str> {
    match role {
        WorkflowTeamRole::Acceptance => None,
        WorkflowTeamRole::Synthesis => team.coordinator.agent_id.as_deref(),
        _ => step.agent_id.as_deref(),
    }
}

/// Whether `options` already set the access dimension of `id`. Codex names its sandbox in two
/// ways; either covers the other.
pub(super) fn covers(agent: &str, options: &BTreeMap<String, String>, id: &str) -> bool {
    options.contains_key(id)
        || (harness_of(agent) == "codex"
            && matches!(id, "permissions" | "sandbox")
            && (options.contains_key("permissions") || options.contains_key("sandbox")))
}

fn offers_choice(offered: &[ConfigOption], id: &str, value: &str) -> bool {
    offered
        .iter()
        .any(|o| o.id == id && o.choices.iter().any(|c| c.value == value))
}

/// The narrowest read or plan options that `offered` confirms. Never guesses an empty list.
pub(super) fn reader_options(
    agent: &str,
    offered: &[ConfigOption],
) -> Option<BTreeMap<String, String>> {
    if offered.is_empty() {
        return None;
    }
    let offers = |id: &str, value: &str| offers_choice(offered, id, value);
    if harness_of(agent) == "codex" {
        // A read-only sandbox, never only a plan mode.
        let scope = if offers("permissions", ":read-only") {
            ("permissions", ":read-only")
        } else if offers("sandbox", "read-only") {
            ("sandbox", "read-only")
        } else {
            return None;
        };
        // An organization can restrict approval independently of the sandbox.
        // Keep read-only even if the policy is custom or unavailable.
        let mut read = BTreeMap::from([(scope.0.to_owned(), scope.1.to_owned())]);
        let current = offered
            .iter()
            .find(|o| o.id == "approvalPolicy")
            .map(|o| o.current_value.as_str());
        let approval = ["never", "on-request"]
            .into_iter()
            .chain(current)
            .find(|value| !value.is_empty() && offers("approvalPolicy", value));
        if let Some(value) = approval {
            read.insert("approvalPolicy".into(), value.to_owned());
        }
        return Some(read);
    }
    if !Access::knows(agent) {
        return None;
    }
    let mut options = Access::Read.options(agent, offered)?;
    options.retain(|id, value| offers(id, value));
    (!options.is_empty()).then_some(options)
}

/// The access option values the agent itself reports now, so that a writer's snapshot names them.
pub(super) fn provider_access(offered: &[ConfigOption]) -> BTreeMap<String, String> {
    offered
        .iter()
        .filter(|o| arco_agent_api::is_access_option(o) && o.id != CHILD_SESSIONS_OPTION)
        .filter(|o| !o.current_value.is_empty())
        .map(|o| (o.id.clone(), o.current_value.clone()))
        .collect()
}

/// What `options` allow `agent`, and whether a plan mode may turn into edits.
pub(super) fn classify(
    agent: &str,
    options: &BTreeMap<String, String>,
    offered: &[ConfigOption],
) -> (WorkflowAccess, bool) {
    let harness = harness_of(agent);
    // Saved values alone prove nothing: the agent did not confirm what it offers, as when its
    // options could not be read in time.
    if offered.is_empty() {
        return (WorkflowAccess::Unknown, false);
    }
    // Codex names its sandbox in two ways. An explicit one replaces the other's catalogue value.
    let aliased = |id: &str| {
        harness == "codex"
            && ((id == "permissions"
                && options.contains_key("sandbox")
                && !options.contains_key("permissions"))
                || (id == "sandbox"
                    && options.contains_key("permissions")
                    && !options.contains_key("sandbox")))
    };
    let mut effective: Vec<ConfigOption> = offered
        .iter()
        .filter(|o| o.id != CHILD_SESSIONS_OPTION && !aliased(&o.id))
        .cloned()
        .map(|mut o| {
            if let Some(value) = options.get(&o.id) {
                o.current_value.clone_from(value);
            }
            o
        })
        .collect();
    for (id, value) in options {
        if id != CHILD_SESSIONS_OPTION && !effective.iter().any(|o| o.id == *id) {
            effective.push(synthetic(id, value));
        }
    }
    let mode = effective
        .iter()
        .find(|o| o.id == "mode")
        .map(|o| o.current_value.clone());
    let plan = mode.as_deref() == Some("plan")
        && matches!(harness, "codex" | "claude" | "dario" | "antigravity");
    if harness == "codex" && plan {
        // A plan says nothing about the sandbox under it.
        effective.retain(|o| o.id != "mode");
    }
    let level = if plan && harness != "codex" {
        // Leaving the plan only asks the user. It proves no file protection.
        Some(Access::Ask)
    } else {
        Access::at_most(agent, &effective)
    };
    // Synthetic entries preserve explicit settings, but a stale saved value cannot prove
    // read-only when the current catalogue no longer offers it.
    let offers = |id: &str, value: &str| offers_choice(offered, id, value);
    let access = match level {
        Some(Access::Read)
            if harness == "codex"
                && !(offers("approvalPolicy", "never")
                    && (offers("permissions", ":read-only") || offers("sandbox", "read-only"))) =>
        {
            WorkflowAccess::Unknown
        }
        Some(Access::Read) if harness == "magpie" && !offers("mode", "read-only") => {
            WorkflowAccess::Unknown
        }
        Some(Access::Read) => WorkflowAccess::Read,
        Some(Access::Ask) => WorkflowAccess::Asks,
        Some(Access::Edits | Access::Everything) => WorkflowAccess::Writable,
        None => WorkflowAccess::Unknown,
    };
    (access, plan)
}

fn synthetic(id: &str, value: &str) -> ConfigOption {
    serde_json::from_value(serde_json::json!({
        "id": id, "name": id, "category": "mode", "currentValue": value,
        "choices": [{"value": value, "name": value}]
    }))
    .expect("a valid option")
}

/// Every role that needs confirmation beyond known read-only, including author and verifier.
pub(super) fn needs_confirmation(
    role: WorkflowTeamRole,
    access: WorkflowAccess,
    plan: bool,
) -> bool {
    role != WorkflowTeamRole::Acceptance
        && (access != WorkflowAccess::Read
            || plan
            || matches!(role, WorkflowTeamRole::Author | WorkflowTeamRole::Verifier))
}

#[derive(Debug, PartialEq)]
pub(super) struct Plan {
    /// Selected specialists in roster order.
    pub specialists: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPlan {
    specialists: Vec<String>,
}

pub(super) fn validate_policy(policy: &TeamPolicy, mode: WorkflowTeamMode) -> Result<()> {
    if mode == WorkflowTeamMode::Custom
        && *policy
            != (TeamPolicy {
                efforts: policy.efforts.clone(),
                ..Default::default()
            })
    {
        return Err(bad_request(
            "Custom steps define their own execution and review order",
        ));
    }
    let analysis = mode == WorkflowTeamMode::Analysis;
    if analysis && (policy.check.is_some() || policy.writers.is_some()) {
        return Err(bad_request("Analysis cannot launch tests or writers"));
    }
    if let Some(command) = &policy.check {
        super::evidence::args(command)?;
    }
    if let Some(writers) = &policy.writers {
        let mut seen = BTreeSet::new();
        if policy.route != TeamRoute::Direct
            || !(2..=MAX_TEAM_SPECIALISTS).contains(&writers.len())
            || writers.iter().any(|s| {
                s.trim().is_empty() || s.len() > 2048 || s.contains('\0') || !seen.insert(s.trim())
            })
        {
            return Err(bad_request(
                "Provide 2–6 distinct writer tasks for direct implementation",
            ));
        }
    }
    if (analysis
        && (policy.route == TeamRoute::Direct
            || policy.review != TeamReview::UntilPass
            || policy.max_revisions.is_some()))
        || (!analysis && matches!(policy.route, TeamRoute::Consult | TeamRoute::ParallelReview))
    {
        return Err(bad_request(
            "This collaboration does not match the requested mode",
        ));
    }
    if !(1..=MAX_LIMIT).contains(&policy.review.required())
        || policy.max_revisions.is_some_and(|n| n > MAX_LIMIT)
        || (policy.review == TeamReview::Once && policy.max_revisions.is_some())
    {
        return Err(bad_request(
            "Choose 1–100 checks and 0–100 automatic revisions",
        ));
    }
    if let TeamReview::Dimensions(items) = &policy.review {
        let mut seen = BTreeSet::new();
        if items.len() > 12
            || items.iter().any(|s| {
                s.trim().is_empty()
                    || s.len() > 256
                    || s.contains(['\n', '\r'])
                    || !seen.insert(s.trim())
            })
        {
            return Err(bad_request(
                "Choose 1–12 distinct review topics, up to 256 bytes each",
            ));
        }
    }
    Ok(())
}

pub(super) fn participates(role: WorkflowTeamRole, route: TeamRoute) -> bool {
    use WorkflowTeamRole as R;
    match route {
        TeamRoute::Direct => !matches!(role, R::Coordinator | R::Specialist),
        TeamRoute::Consult | TeamRoute::ParallelReview => role != R::Coordinator,
        _ => true,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DispatchPlan {
    assignments: Vec<Box<serde_json::value::RawValue>>,
}

pub(super) fn assignments(
    answer: &str,
    roster: &[String],
    mode: WorkflowTeamMode,
) -> std::result::Result<Vec<TeamAssignment>, String> {
    let Some((body, false)) = last_fenced(answer, FENCE) else {
        return Err("expected a final arco-plan block".into());
    };
    if body.len() > PLAN_BYTES {
        return Err("the assignment plan exceeds 16 KiB".into());
    }
    let plan: DispatchPlan = json_object(body)?;
    if plan.assignments.len() > MAX_TEAM_SPECIALISTS {
        return Err("expected at most six assignments".into());
    }
    let assignments = plan
        .assignments
        .iter()
        .map(|a| json_object::<TeamAssignment>(a.get()))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut seen = BTreeSet::new();
    if assignments.iter().any(|a| {
        !roster.contains(&a.role)
            || a.task.trim().is_empty()
            || a.task.len() > 2048
            || a.task.contains('\0')
            || !seen.insert((&a.role, a.task.trim()))
    }) {
        return Err(
            "expected at most six distinct tasks for known specialists (2 KiB each)".into(),
        );
    }
    if assignments.is_empty()
        && mode == WorkflowTeamMode::Analysis
        && without_plans(answer).trim().is_empty()
    {
        return Err("empty assignments require a direct answer".into());
    }
    Ok(assignments)
}

/// A fenced `arco-plan` block whose fences stand on lines of their own.
struct Block<'a> {
    /// Byte range in the answer, fences included.
    start: usize,
    end: usize,
    /// The raw text between the fences; `None` when the block is not closed.
    body: Option<&'a str>,
}

/// A fence line: up to three spaces, the fence, then nothing but whitespace.
fn is_fence(line: &str, fence: &str) -> bool {
    let line = line.trim_end();
    let text = line.trim_start_matches(' ');
    line.len() - text.len() <= 3 && text == fence
}

fn plan_blocks(answer: &str) -> Vec<Block<'_>> {
    fenced(answer, FENCE)
}

/// The last closed block under `fence` whose fences stand on lines of their own, and whether
/// anything but whitespace follows it.
pub(super) fn last_fenced<'a>(answer: &'a str, fence: &str) -> Option<(&'a str, bool)> {
    let block = fenced(answer, fence).pop()?;
    Some((block.body?, !answer[block.end..].trim().is_empty()))
}

fn fenced<'a>(answer: &'a str, fence: &str) -> Vec<Block<'a>> {
    let mut lines = Vec::new();
    let mut offset = 0;
    for line in answer.split_inclusive('\n') {
        lines.push((offset, line));
        offset += line.len();
    }
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let (start, line) = lines[i];
        if !is_fence(line, fence) {
            i += 1;
            continue;
        }
        let open = start + line.len();
        match (i + 1..lines.len()).find(|&j| is_fence(lines[j].1, "```")) {
            Some(j) => {
                let (close, line) = lines[j];
                blocks.push(Block {
                    start,
                    end: close + line.len(),
                    body: Some(&answer[open..close]),
                });
                i = j + 1;
            }
            None => {
                blocks.push(Block {
                    start,
                    end: answer.len(),
                    body: None,
                });
                break;
            }
        }
    }
    blocks
}

/// Reads the last `arco-plan` block of a coordinator's complete answer. A plan is valid as a
/// whole or not at all.
pub(super) fn parse_plan(
    answer: &str,
    roster: &[String],
    mode: WorkflowTeamMode,
) -> std::result::Result<Plan, String> {
    let blocks = plan_blocks(answer);
    let Some(last) = blocks.last() else {
        return Err("no arco-plan block on lines of its own".into());
    };
    let Some(body) = last.body else {
        return Err("the arco-plan block is not closed".into());
    };
    // The raw content counts, whitespace included.
    if body.len() > PLAN_BYTES {
        return Err(format!("the plan is longer than {} KiB", PLAN_BYTES / 1024));
    }
    let raw: RawPlan = json_object(body)?;
    let mut seen = BTreeSet::new();
    for id in &raw.specialists {
        if !roster.contains(id) {
            return Err(format!("unknown specialist {id}"));
        }
        if !seen.insert(id.as_str()) {
            return Err(format!("specialist {id} is named twice"));
        }
    }
    if raw.specialists.is_empty() && mode == WorkflowTeamMode::Analysis {
        // Earlier plan blocks are no answer either.
        if without_plans(answer).trim().is_empty() {
            return Err("no specialist was selected and there is no direct answer".into());
        }
    }
    let specialists = roster
        .iter()
        .filter(|id| seen.contains(id.as_str()))
        .cloned()
        .collect();
    Ok(Plan { specialists })
}

/// Materialize distinct, guarded sessions for repeated roles without changing the saved team.
pub(super) fn authorize_assignments(
    run: &mut arco_proto::rpc::WorkflowRun,
    lang: super::texts::Lang,
) -> Result<(Vec<String>, Vec<WorkflowTeamMember>, WorkflowTeamMode)> {
    let saved = run
        .template
        .team
        .as_mut()
        .ok_or_else(|| bad_request("Missing team"))?;
    let state = run
        .team
        .as_mut()
        .ok_or_else(|| bad_request("Missing roster"))?;
    let mut reserved: BTreeSet<_> = roles(saved).iter().map(|(_, s)| s.id.clone()).collect();
    let mut selected = Vec::new();
    let mut tasks = Vec::new();
    let mut members = state.members.clone();
    for (index, assignment) in state.assignments.iter().enumerate() {
        let mut step = saved
            .specialists
            .iter()
            .find(|s| s.id == assignment.role)
            .ok_or_else(|| bad_request("Unknown assignment role"))?
            .clone();
        let mut member = state
            .members
            .iter()
            .find(|m| m.role_id == step.id && m.role == WorkflowTeamRole::Specialist)
            .ok_or_else(|| bad_request("No confirmed specialist for assignment"))?
            .clone();
        let mut id = format!("job-{}", index + 1);
        while !reserved.insert(id.clone()) {
            id.push('_');
        }
        if let Some(notes) = &mut run.step_tasks
            && let Some(text) = notes.get(&step.id).cloned()
        {
            notes.insert(id.clone(), text);
        }
        step.id = id.clone();
        step.title = format!("{} · {}", step.title, index + 1);
        step.prompt.push_str(match lang {
            super::texts::Lang::Zh => "\n\n【协调者拟定、用户确认的本次分工】\n",
            super::texts::Lang::En => {
                "\n\n[Proposed by the coordinator and confirmed by the user]\n"
            }
        });
        step.prompt.push_str(&assignment.task);
        member.role_id = id.clone();
        member.title = step.title.clone();
        members.push(member);
        selected.push(id);
        tasks.push(step);
    }
    // Keep the original briefs for explicitly requested, later assignments.
    tasks.append(&mut saved.specialists);
    saved.specialists = tasks;
    state.members = members.clone();
    Ok((selected, members, state.mode))
}

/// Reads one JSON object straight from `body`. Serde would also read a struct from an array,
/// and a `serde_json::Value` keeps only the last of two equal keys, so neither is used: the
/// derived reader rejects a repeated field.
pub(super) fn json_object<T: serde::de::DeserializeOwned>(
    body: &str,
) -> std::result::Result<T, String> {
    if !body.trim_start().starts_with('{') {
        return Err("the block is not a JSON object".into());
    }
    serde_json::from_str(body).map_err(|e| format!("the block is not valid: {e}"))
}

/// `answer` without any `arco-plan` block, closed or not.
pub(super) fn without_plans(answer: &str) -> String {
    let mut text = String::new();
    let mut at = 0;
    for block in plan_blocks(answer) {
        text.push_str(&answer[at..block.start]);
        at = block.end;
    }
    text.push_str(&answer[at..]);
    text
}

/// A graph step for a role, with the agreed options of its member.
pub(super) fn step_for(def: &WorkflowStep, member: &WorkflowTeamMember) -> WorkflowStep {
    let mut options = member.options.clone();
    // Graph steps carry the agreed values, also for older software that reads the graph.
    options.insert(CHILD_SESSIONS_OPTION.into(), "disabled".into());
    WorkflowStep {
        id: def.id.clone(),
        title: def.title.clone(),
        kind: def.kind,
        prompt: def.prompt.clone(),
        agent_id: member.agent_id.clone(),
        options: if member.agent_id.is_some() {
            options
        } else {
            BTreeMap::new()
        },
        next: Vec::new(),
        send_back: Vec::new(),
        send_back_limit: def.send_back_limit,
        carry_feedback: true,
        x: 0.0,
        y: 0.0,
    }
}

/// The steps that a plan adds after the coordinator, already linked, and the analysis result.
pub(super) fn expansion(
    team: &WorkflowTeam,
    members: &[WorkflowTeamMember],
    mode: WorkflowTeamMode,
    selected: &[String],
) -> (Vec<String>, Vec<WorkflowStep>, Option<String>) {
    let member = |id: &str| members.iter().find(|m| m.role_id == id);
    let mut added = Vec::new();
    for def in &team.specialists {
        if selected.contains(&def.id)
            && let Some(m) = member(&def.id)
        {
            added.push(step_for(def, m));
        }
    }
    let join = match mode {
        WorkflowTeamMode::Custom => unreachable!("custom graphs do not expand"),
        WorkflowTeamMode::Analysis if selected.is_empty() => {
            return (Vec::new(), Vec::new(), Some(TEAM_COORDINATOR.into()));
        }
        WorkflowTeamMode::Analysis => TEAM_SYNTHESIS,
        WorkflowTeamMode::Implementation => TEAM_AUTHOR,
    };
    for step in &mut added {
        step.next = vec![join.into()];
    }
    let first = if selected.is_empty() {
        vec![join.to_owned()]
    } else {
        selected.to_vec()
    };
    let fixed = |def: &WorkflowStep| member(&def.id).map(|m| step_for(def, m));
    match mode {
        WorkflowTeamMode::Custom => unreachable!("custom graphs do not expand"),
        WorkflowTeamMode::Analysis => {
            added.extend(fixed(&team.synthesis));
            (first, added, Some(TEAM_SYNTHESIS.into()))
        }
        WorkflowTeamMode::Implementation => {
            let mut author = fixed(&team.author);
            let mut verify = fixed(&team.verifier);
            let mut review = fixed(&team.reviewer);
            let mut accept = fixed(&team.acceptance);
            if let Some(s) = author.as_mut() {
                s.next = vec![TEAM_VERIFIER.into()];
            }
            if let Some(s) = verify.as_mut() {
                s.next = vec![TEAM_REVIEWER.into()];
            }
            if let Some(s) = review.as_mut() {
                s.next = vec![TEAM_ACCEPTANCE.into()];
                s.send_back = vec![TEAM_AUTHOR.into()];
            }
            if let Some(s) = accept.as_mut() {
                s.send_back = vec![TEAM_AUTHOR.into()];
            }
            added.extend([author, verify, review, accept].into_iter().flatten());
            (first, added, None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roster() -> Vec<String> {
        vec!["payment".into(), "tests".into()]
    }

    fn plan(body: &str) -> String {
        format!("Thinking.\n```arco-plan\n{body}\n```\n")
    }

    #[test]
    fn a_plan_selects_known_specialists_in_roster_order() {
        let parsed = parse_plan(
            &plan(r#"{"specialists":["tests","payment"]}"#),
            &roster(),
            WorkflowTeamMode::Analysis,
        );
        assert_eq!(parsed.unwrap().specialists, roster());
        let empty = parse_plan(
            &plan(r#"{"specialists":[]}"#),
            &roster(),
            WorkflowTeamMode::Implementation,
        );
        assert_eq!(empty.unwrap().specialists, Vec::<String>::new());
    }

    #[test]
    fn only_the_last_plan_counts_and_any_flaw_rejects_it_whole() {
        let answer = format!(
            "{}{}",
            plan(r#"{"specialists":["payment"]}"#),
            plan(r#"{"specialists":["tests"]}"#)
        );
        let parsed = parse_plan(&answer, &roster(), WorkflowTeamMode::Analysis).unwrap();
        assert_eq!(parsed.specialists, ["tests"]);
        for bad in [
            r#"{"specialists":["payment","payment"]}"#,
            r#"{"specialists":["refunds"]}"#,
            r#"{"specialists":["payment"],"why":"x"}"#,
            r#"{"specialist":["payment"]}"#,
            r#"["payment"]"#,
            "not json",
        ] {
            assert!(
                parse_plan(&plan(bad), &roster(), WorkflowTeamMode::Analysis).is_err(),
                "{bad}"
            );
        }
        assert!(parse_plan("no block", &roster(), WorkflowTeamMode::Analysis).is_err());
        assert!(
            parse_plan(
                "```arco-plan\n{\"specialists\":[]}",
                &roster(),
                WorkflowTeamMode::Implementation
            )
            .is_err()
        );
    }

    #[test]
    fn a_plan_is_bounded_and_an_empty_analysis_needs_a_direct_answer() {
        let padding = " ".repeat(PLAN_BYTES);
        let long = plan(&format!(r#"{{"specialists":[]{padding}x}}"#));
        assert!(parse_plan(&long, &roster(), WorkflowTeamMode::Implementation).is_err());
        let fits = plan(&format!(
            r#"{{"specialists":[]{}}}"#,
            " ".repeat(PLAN_BYTES - 20)
        ));
        assert!(parse_plan(&fits, &roster(), WorkflowTeamMode::Implementation).is_ok());
        let bare = "```arco-plan\n{\"specialists\":[]}\n```";
        assert!(parse_plan(bare, &roster(), WorkflowTeamMode::Analysis).is_err());
        assert!(parse_plan(bare, &roster(), WorkflowTeamMode::Implementation).is_ok());
        let answered = format!("The charge was retried twice.\n{bare}");
        assert!(parse_plan(&answered, &roster(), WorkflowTeamMode::Analysis).is_ok());
        // Two empty plans and no text: the first block is no direct answer.
        let twice = format!("{bare}\n{bare}");
        assert!(parse_plan(&twice, &roster(), WorkflowTeamMode::Analysis).is_err());
        let between = format!("{bare}\nThe charge was retried twice.\n{bare}");
        assert!(parse_plan(&between, &roster(), WorkflowTeamMode::Analysis).is_ok());
        // Whitespace around the object counts toward the limit.
        let padded = plan(&format!("{}{{\"specialists\":[]}}", " ".repeat(PLAN_BYTES)));
        assert!(parse_plan(&padded, &roster(), WorkflowTeamMode::Implementation).is_err());
    }

    #[test]
    fn a_plan_is_an_object_in_a_fence_of_its_own() {
        // Serde reads structs from arrays by field order; a plan must be an object.
        let nested = plan(r#"[["payment"]]"#);
        assert!(parse_plan(&nested, &roster(), WorkflowTeamMode::Implementation).is_err());
        // An inline mention is not a block.
        let inline = "Use ```arco-plan {\"specialists\":[\"payment\"]}``` like this.";
        assert!(parse_plan(inline, &roster(), WorkflowTeamMode::Implementation).is_err());
        let trailing = "Text ```arco-plan\n{\"specialists\":[\"payment\"]}\n```";
        assert!(parse_plan(trailing, &roster(), WorkflowTeamMode::Implementation).is_err());
        let indented = "Plan:\n   ```arco-plan\n{\"specialists\":[\"payment\"]}\n   ```  \n";
        assert_eq!(
            parse_plan(indented, &roster(), WorkflowTeamMode::Implementation)
                .unwrap()
                .specialists,
            ["payment"]
        );
    }

    fn offered(values: &[(&str, &str, &[&str])]) -> Vec<ConfigOption> {
        values
            .iter()
            .map(|(id, current, choices)| {
                let choices: Vec<_> = choices
                    .iter()
                    .map(|c| serde_json::json!({"value": c, "name": c}))
                    .collect();
                serde_json::from_value(serde_json::json!({"id": id, "name": id,
                    "category": "mode", "currentValue": current, "choices": choices}))
                .unwrap()
            })
            .collect()
    }

    #[test]
    fn restricted_approvals_never_discard_a_read_only_sandbox() {
        for (id, default, read) in [
            ("permissions", ":workspace", ":read-only"),
            ("sandbox", "workspace-write", "read-only"),
        ] {
            let mut menu = offered(&[(id, default, &[default, read])]);
            let settings = reader_options("codex", &menu).unwrap();
            assert_eq!(settings[id], read);
            assert!(!settings.contains_key("approvalPolicy"));
            assert_eq!(
                classify("codex", &settings, &menu).0,
                WorkflowAccess::Unknown
            );
            menu.extend(offered(&[("approvalPolicy", "untrusted", &["untrusted"])]));
            let settings = reader_options("codex", &menu).unwrap();
            assert_eq!(settings[id], read);
            assert_eq!(settings["approvalPolicy"], "untrusted");
            assert_eq!(classify("codex", &settings, &menu).0, WorkflowAccess::Asks);
        }
    }

    #[test]
    fn saved_read_only_settings_need_current_catalogue_support() {
        let settings = BTreeMap::from([
            ("permissions".into(), ":read-only".into()),
            ("approvalPolicy".into(), "never".into()),
        ]);
        let menu = offered(&[
            ("permissions", ":read-only", &[":read-only"]),
            ("approvalPolicy", "untrusted", &["untrusted"]),
        ]);
        assert_eq!(
            classify("codex", &settings, &menu).0,
            WorkflowAccess::Unknown
        );
        let menu = offered(&[("mode", "auto", &["auto", "full-access"])]);
        let settings = BTreeMap::from([("mode".into(), "read-only".into())]);
        assert_eq!(
            classify("magpie", &settings, &menu).0,
            WorkflowAccess::Unknown
        );
    }

    #[test]
    fn custom_codex_profiles_cannot_claim_read_only_from_their_name() {
        let menu = offered(&[
            ("permissions", "read-only", &["read-only", ":read-only"]),
            ("approvalPolicy", "never", &["never"]),
        ]);
        let (access, plan) = classify("codex", &provider_access(&menu), &menu);
        assert_eq!(access, WorkflowAccess::Unknown);
        assert!(needs_confirmation(
            WorkflowTeamRole::Specialist,
            access,
            plan
        ));
    }

    #[test]
    fn readers_get_a_confirmed_read_only_choice_and_plans_prove_nothing() {
        let codex = offered(&[
            (
                "permissions",
                ":workspace",
                &[":read-only", ":workspace", ":danger-full-access"],
            ),
            ("approvalPolicy", "on-request", &["on-request", "never"]),
            ("mode", "default", &["default", "plan"]),
        ]);
        let read = reader_options("codex", &codex).unwrap();
        assert_eq!(read["permissions"], ":read-only");
        assert_eq!(read["approvalPolicy"], "never");
        assert_eq!(
            classify("codex", &read, &codex),
            (WorkflowAccess::Read, false)
        );
        // Codex's plan mode over a writable sandbox stays writable.
        let planned = BTreeMap::from([
            ("mode".to_owned(), "plan".to_owned()),
            ("permissions".to_owned(), ":danger-full-access".to_owned()),
            ("approvalPolicy".to_owned(), "never".to_owned()),
        ]);
        assert_eq!(
            classify("codex", &planned, &codex),
            (WorkflowAccess::Writable, true)
        );
        let claude = offered(&[("mode", "default", &["default", "plan", "acceptEdits"])]);
        let read = reader_options("claude", &claude).unwrap();
        assert_eq!(read["mode"], "plan");
        assert_eq!(
            classify("claude", &read, &claude),
            (WorkflowAccess::Asks, true)
        );
        assert!(needs_confirmation(
            WorkflowTeamRole::Specialist,
            WorkflowAccess::Asks,
            true
        ));
        // An explicit legacy sandbox is not hidden by the catalogue's default permissions.
        let readonly_default = offered(&[
            (
                "permissions",
                ":read-only",
                &[":read-only", ":workspace", ":danger-full-access"],
            ),
            ("approvalPolicy", "on-request", &["on-request", "never"]),
        ]);
        let legacy = BTreeMap::from([
            ("sandbox".to_owned(), "danger-full-access".to_owned()),
            ("approvalPolicy".to_owned(), "never".to_owned()),
        ]);
        // It covers the sandbox: no catalogue default is filled in beside it.
        assert!(covers("codex", &legacy, "permissions"));
        assert!(!covers("codex", &BTreeMap::new(), "permissions"));
        assert_eq!(
            classify("codex", &legacy, &readonly_default),
            (WorkflowAccess::Writable, false)
        );
        // Saved read-only values prove nothing when the agent's options could not be read.
        assert_eq!(
            classify("codex", &read, &[]),
            (WorkflowAccess::Unknown, false)
        );
        assert!(needs_confirmation(
            WorkflowTeamRole::Reviewer,
            WorkflowAccess::Unknown,
            false
        ));
        // Nothing offered: nothing is guessed.
        assert!(reader_options("codex", &[]).is_none());
        assert_eq!(
            classify("codex", &BTreeMap::new(), &[]),
            (WorkflowAccess::Unknown, false)
        );
        assert_eq!(
            classify(
                "opencode",
                &BTreeMap::new(),
                &offered(&[("mode", "build", &["build"])])
            ),
            (WorkflowAccess::Unknown, false)
        );
        assert!(needs_confirmation(
            WorkflowTeamRole::Author,
            WorkflowAccess::Read,
            false
        ));
        assert!(!needs_confirmation(
            WorkflowTeamRole::Reviewer,
            WorkflowAccess::Read,
            false
        ));
    }
}
