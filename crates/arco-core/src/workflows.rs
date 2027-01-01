//! Workflows: agent and human steps that run as sessions, with reviews that send work back.
//!
//! A run lives in memory and in `workflows/runs/<id>.json`, which is the source of truth.
//! [`engine::Machine`] makes every change; this module saves the run, publishes it and performs
//! the session actions the change asked for through the same paths as `threads.start`,
//! `threads.send` and `threads.interrupt`. Step sessions record their run in their Arco
//! overlay, so lists show them under the run instead of among root threads.

mod driver;
mod engine;
mod evidence;
mod launch;
mod reports;
#[cfg(windows)]
mod review_watch;
mod specialists;
mod store;
mod team;
#[cfg(test)]
mod tests;
pub(crate) mod texts;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use arco_agent_api::{AgentError, Result};
use arco_proto::{
    ContentBlock, harness_of,
    rpc::{
        CreateWorktreeParams, ErrorCode, ServerEvent, TeamRoute, ThreadStartParams,
        ThreadUpdateParams, WorkflowArchiveParams, WorkflowDecideParams, WorkflowRun,
        WorkflowRunStatus, WorkflowRunsParams, WorkflowRunsResult, WorkflowSetLimitParams,
        WorkflowStartParams, WorkflowStepKind, WorkflowStepParams, WorkflowStepStatus,
        WorkflowTask, WorkflowTeamMode, WorkflowTemplate, WorkflowTemplatesResult,
    },
};

use crate::{Core, bad_request, files, home::WorkflowLink, internal, not_found, now};
#[cfg(test)]
use driver::drift as driver_drift;
pub(crate) use driver::team_write;
use engine::{Effect, Machine};
pub(crate) use texts::Lang;

/// The `parent.threadId` of a step session. Storage queries build the same value.
pub(crate) fn parent_id(run: &str) -> String {
    format!("workflow:{run}")
}

const MAX_STEPS: usize = 50;
use arco_proto::rpc::MAX_SEND_BACK_LIMIT as MAX_LIMIT;
/// How long a session may sit idle without a completed turn before its step needs attention.
const IDLE_CHECK: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(crate) struct Workflows {
    book: Mutex<Book>,
    stopped: std::sync::Condvar,
    templates: Mutex<()>,
    previews: launch::Previews,
}

#[derive(Default)]
struct Book {
    // Only live runs need to stay resident. History is read by page on demand.
    runs: HashMap<String, PublishedRun>,
    // A hint for preflight only. The decision still reads the authoritative run under lock.
    last_decision: Option<PublishedRun>,
    #[cfg(windows)]
    watches: HashMap<String, review_watch::Cache>,
    jobs: HashMap<(String, String), Arc<driver::Job>>,
    /// The latest delivery launched per step, until its receipt settles or its job ends without
    /// one. A late receipt applies only to its own message, never to one sent after it.
    deliveries: HashMap<(String, String), u64>,
}

/// Keep the same immutable payload in the active cache and the event queue.
/// A driver update needs no RPC reply, so only callers returning a run copy it.
#[derive(Clone)]
struct PublishedRun(Arc<ServerEvent>);

impl PublishedRun {
    fn new(run: WorkflowRun) -> Self {
        Self(Arc::new(ServerEvent::WorkflowUpdated { run }))
    }
    fn run(&self) -> &WorkflowRun {
        let ServerEvent::WorkflowUpdated { run } = &*self.0 else {
            unreachable!()
        };
        run
    }
    fn reply(self) -> WorkflowRun {
        self.run().clone()
    }
}

fn active(s: WorkflowStepStatus) -> bool {
    matches!(
        s,
        WorkflowStepStatus::Running
            | WorkflowStepStatus::Queued
            | WorkflowStepStatus::AwaitingInput
    )
}

impl Core {
    pub(crate) fn workflow_templates(&self) -> Result<WorkflowTemplatesResult> {
        let _guard = self.lock_templates()?;
        let mut templates: Vec<WorkflowTemplate> = store::load_all(&self.home, store::TEMPLATES)?;
        templates.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
        Ok(WorkflowTemplatesResult { templates })
    }

    pub(crate) fn save_workflow_template(
        &self,
        mut template: WorkflowTemplate,
    ) -> Result<WorkflowTemplate> {
        if template.profile_only()
            && let Some(team) = template.team.as_ref()
        {
            if team.custom == Some(true) {
                return Err(bad_request(
                    "A standalone specialist cannot have delivery steps",
                ));
            }
            if let Some(role) = team.specialists.first() {
                template.name.clone_from(&role.title);
            }
        }
        self.check_template(&template)?;
        let _guard = self.lock_templates()?;
        let previous: Option<WorkflowTemplate> =
            store::load(&self.home, store::TEMPLATES, &template.id)?;
        if template.updated_at != previous.as_ref().map_or(0, |t| t.updated_at) {
            return Err(bad_request(
                "Workflow changed or was deleted. Reopen the template before saving.",
            ));
        }
        // An older client that drops `team` cannot turn a team into a graph, nor the reverse.
        if previous.as_ref().is_some_and(|p| {
            p.team.is_some() != template.team.is_some()
                || p.profile_only() != template.profile_only()
        }) {
            return Err(bad_request(
                "A team stays a team and a workflow stays a workflow. Create a new one instead.",
            ));
        }
        if previous.as_ref().and_then(|t| t.team.as_ref()?.custom) == Some(true)
            && template.team.as_ref().and_then(|t| t.custom).is_none()
        {
            return Err(bad_request(
                "Reopen this team in a client that supports custom steps",
            ));
        }
        let updates = specialists::linked_updates(&self.home, &mut template, previous.as_ref())?;
        template.updated_at =
            previous.map_or_else(now, |t| now().max(t.updated_at.saturating_add(1)));
        specialists::commit(&self.home, &template, updates)?;
        Ok(template)
    }

    pub(crate) fn delete_workflow_template(&self, id: &str) -> Result<()> {
        let _guard = self.lock_templates()?;
        store::remove(&self.home, store::TEMPLATES, id)
    }

    pub(crate) fn workflow_runs(
        self: &Arc<Self>,
        params: WorkflowRunsParams,
    ) -> Result<WorkflowRunsResult> {
        let project = params.project_path.map(|p| files::normalize(Path::new(&p)));
        let limit = params
            .limit
            .map_or(usize::MAX, |n| n.clamp(1, 100) as usize);
        let mut runs = Vec::new();
        let mut next_before = None;
        let ids = match &params.origin_thread_id {
            Some(id) => reports::origin_runs(&self.home, id)?,
            None => store::run_ids(&self.home)?,
        };
        for id in ids {
            if params
                .before_id
                .as_ref()
                .is_some_and(|before| &id >= before)
            {
                continue;
            }
            let run = match self.workflow_run(&id) {
                Ok(run) => run,
                Err(e) => {
                    self.home
                        .log(&format!("Unreadable workflow run: {}", e.message));
                    continue;
                }
            };
            if params.origin_thread_id.as_ref().is_some_and(|id| {
                run.team.as_ref().and_then(|t| t.origin_thread_id.as_ref()) != Some(id)
            }) || (run.archived && !params.include_archived.unwrap_or(false))
                || project.as_ref().is_some_and(|p| p != Path::new(&run.cwd))
            {
                continue;
            }
            if runs.len() == limit {
                next_before = runs.last().map(|r: &WorkflowRun| r.id.clone());
                break;
            }
            runs.push(run);
        }
        Ok(WorkflowRunsResult { runs, next_before })
    }

    pub(crate) fn workflow_run(&self, run_id: &str) -> Result<WorkflowRun> {
        self.read_run(&self.workflows.book.lock().unwrap(), run_id)
    }

    fn read_run(&self, book: &Book, id: &str) -> Result<WorkflowRun> {
        if let Some(run) = book.runs.get(id) {
            return Ok(run.run().clone());
        }
        let (mut run, team_file): (WorkflowRun, bool) =
            store::load_run(&self.home, id)?.ok_or_else(|| not_found("Unknown workflow run"))?;
        let extra = run
            .team
            .as_ref()
            .filter(|t| {
                t.mode == WorkflowTeamMode::Custom
                    && run
                        .template
                        .team
                        .as_ref()
                        .is_some_and(|team| team.coordinates_custom())
            })
            .map_or(0, |t| {
                t.members
                    .iter()
                    .filter(|m| m.role != arco_proto::rpc::WorkflowTeamRole::Custom)
                    .count()
                    .min(14)
            });
        check_shape_with_limit(&run.template, MAX_STEPS + extra)?;
        // A team run outside its own folder is not one this core wrote.
        if run.team.is_some() != team_file
            || run.id != id
            || run.steps.len() != run.template.steps.len()
            || run.steps.iter().zip(&run.template.steps).any(|(s, d)| {
                s.step_id != d.id
                    || s.feedback
                        .iter()
                        .any(|f| !run.template.steps.iter().any(|r| r.id == f.from_step))
            })
        {
            return Err(bad_request("Invalid workflow snapshot"));
        }
        if run.steps.iter().any(|s| active(s.status)) {
            let mut m = Machine::new(&mut run, self.interface_language()).with_reports(&self.home);
            m.restore();
            m.refresh();
            run.updated_at = now().max(run.updated_at.saturating_add(1));
            store::save(
                &self.home,
                store::run_kind(run.team.is_some(), id),
                id,
                &run,
            )?;
        }
        Ok(run)
    }

    /// The link of a session is saved before its run. When the run was not, because Arco ended or
    /// the write failed, the link still says which session has the work of a step.
    fn recover_session(&self, run: &mut WorkflowRun, step: &str) {
        let known = run.steps.iter_mut().find(|s| s.step_id == step);
        let Some(state) = known.filter(|s| s.thread_id.is_none()) else {
            return;
        };
        state.thread_id = self.home.read_state(|home| {
            let mut threads = home.threads.iter();
            let own = threads.find(|(_, overlay)| {
                let link = overlay.workflow.as_ref();
                link.is_some_and(|link| link.run == run.id && link.step == step)
            });
            own.map(|(id, _)| id.clone())
        });
    }

    pub(crate) async fn start_workflow(
        self: &Arc<Self>,
        mut params: WorkflowStartParams,
    ) -> Result<WorkflowRun> {
        if let Some(WorkflowTask::Team { team }) = params
            .task
            .take_if(|task| matches!(task, WorkflowTask::Team { .. }))
        {
            return self.start_team(params, team).await;
        }
        let core = self.clone();
        let mut run = tokio::task::spawn_blocking(move || {
            let template: WorkflowTemplate = core
                .saved_template(&params.template_id)?
                .ok_or_else(|| not_found("Unknown workflow template"))?;
            if params
                .template_updated_at
                .is_some_and(|ts| ts != template.updated_at)
            {
                return Err(bad_request(
                    "Workflow changed. Review the template before starting.",
                ));
            }
            if template.team.is_some() {
                return Err(bad_request(
                    "Start a team with its preview and one task for the team",
                ));
            }
            core.check_template(&template)?;
            // The remote client has already been authorized for this exact path.
            let cwd = files::directory(Path::new(&params.cwd))?;
            new_run(template, cwd.to_string_lossy().into_owned(), params.task)
        })
        .await
        .map_err(internal)??;
        if params.isolate_parallel.unwrap_or(false) {
            self.isolate_parallel(&mut run).await?;
        }
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut machine = Machine::new(&mut run, core.interface_language());
            machine.begin();
            machine.refresh();
            let effects = machine.effects;
            let mut book = core.workflows.book.lock().unwrap();
            core.commit_run(&mut book, run, effects)
                .map(PublishedRun::reply)
        })
        .await
        .map_err(internal)?
    }

    pub(crate) fn decide_workflow(
        self: &Arc<Self>,
        params: WorkflowDecideParams,
    ) -> Result<WorkflowRun> {
        // Hash outside the book lock. The version is checked again before publishing.
        if params.run_version.is_some()
            && matches!(
                params.decision,
                arco_proto::rpc::WorkflowDecision::Approve
                    | arco_proto::rpc::WorkflowDecision::AcceptReport
            )
        {
            let recent = self.workflows.book.lock().unwrap().last_decision.clone();
            let loaded;
            let shown = if let Some(run) = recent
                .as_ref()
                .map(PublishedRun::run)
                .filter(|r| r.id == params.run_id && Some(r.updated_at) == params.run_version)
            {
                run
            } else {
                loaded = self.workflow_run(&params.run_id)?;
                &loaded
            };
            if shown.team.is_some()
                && shown.steps.iter().any(|s| {
                    s.step_id == params.step_id
                        && (s.status == WorkflowStepStatus::AwaitingDecision
                            || shown.attention.iter().any(|a| {
                                a.step_id == params.step_id
                                    && a.remedy == arco_proto::rpc::WorkflowRemedy::Decide
                            }))
                })
                && (params.step_id == arco_proto::rpc::TEAM_ACCEPTANCE
                    || shown.team.as_ref().is_some_and(|t| {
                        t.members.iter().any(|m| {
                            m.role_id == params.step_id
                                && m.role == arco_proto::rpc::WorkflowTeamRole::Reviewer
                        })
                    }))
            {
                engine::check_version(shown, params.run_version)?;
                if let Err(error) = evidence::current(shown) {
                    self.apply(&params.run_id, |m| {
                        m.check_version(params.run_version)?;
                        m.invalidate(&error.message);
                        Ok(())
                    })?;
                    return Err(error);
                }
            }
        }
        self.apply(&params.run_id, |machine| {
            machine.decide(
                &params.step_id,
                params.decision,
                params.note.as_deref(),
                params.run_version,
            )
        })
    }

    pub(crate) fn set_workflow_limit(
        self: &Arc<Self>,
        params: WorkflowSetLimitParams,
    ) -> Result<WorkflowRun> {
        self.apply(&params.run_id, |machine| {
            machine.check_version(params.run_version)?;
            machine.set_limit(&params.step_id, params.limit)
        })
    }

    pub(crate) fn resume_workflow_step(
        self: &Arc<Self>,
        params: WorkflowStepParams,
    ) -> Result<WorkflowRun> {
        let key = (params.run_id.clone(), params.step_id.clone());
        let book = self.workflows.book.lock().unwrap();
        let (book, timeout) = self
            .workflows
            .stopped
            .wait_timeout_while(book, IDLE_CHECK, |b| {
                b.jobs.get(&key).is_some_and(|job| job.cancelled())
            })
            .unwrap();
        drop(book);
        if timeout.timed_out() {
            return Err(crate::conversation::busy());
        }
        self.apply(&params.run_id, |machine| {
            self.recover_session(machine.run, &params.step_id);
            machine.resume(
                &params.step_id,
                params.not_delivered.unwrap_or(false),
                params.run_version,
            )
        })
    }

    pub(crate) fn stop_workflow_step(
        self: &Arc<Self>,
        params: WorkflowStepParams,
    ) -> Result<WorkflowRun> {
        self.apply(&params.run_id, |machine| {
            machine.check_version(params.run_version)?;
            machine.stop_step(&params.step_id)
        })
    }

    pub(crate) fn stop_workflow(self: &Arc<Self>, run_id: &str) -> Result<WorkflowRun> {
        self.apply(run_id, |machine| {
            machine.stop();
            Ok(())
        })
    }

    /// Archives the run and hides its step sessions with it, in Arco's own state only.
    pub(crate) fn archive_workflow(
        self: &Arc<Self>,
        params: WorkflowArchiveParams,
    ) -> Result<WorkflowRun> {
        let run = self.apply(&params.run_id, |m| {
            m.run.archived = params.archived;
            Ok(())
        })?;
        for thread_id in run.steps.iter().filter_map(|s| s.thread_id.clone()) {
            let update = ThreadUpdateParams {
                thread_id,
                title: None,
                archived: Some(params.archived),
                pinned: None,
            };
            if let Err(error) = self.update_thread(update) {
                self.home.log(&format!(
                    "Could not archive a workflow step session: {}",
                    error.message
                ));
            }
        }
        Ok(run)
    }

    // Called on the blocking pool. Serialize read, durable replacement and publication;
    // session operations never run under this lock.
    /// Changes one run through the state machine, then saves, publishes and acts.
    fn apply(
        self: &Arc<Self>,
        run_id: &str,
        change: impl FnOnce(&mut Machine<'_>) -> Result<()>,
    ) -> Result<WorkflowRun> {
        let mut book = self.workflows.book.lock().unwrap();
        let mut run = self.read_run(&book, run_id)?;
        let mut machine =
            Machine::new(&mut run, self.interface_language()).with_reports(&self.home);
        change(&mut machine)?;
        machine.refresh();
        let effects = machine.effects;
        self.commit_run(&mut book, run, effects)
            .map(PublishedRun::reply)
    }

    fn commit_run(
        self: &Arc<Self>,
        book: &mut Book,
        mut run: WorkflowRun,
        effects: Vec<Effect>,
    ) -> Result<PublishedRun> {
        for effect in &effects {
            let step = match effect {
                Effect::Start { step, .. } | Effect::Send { step, .. } => step,
            };
            if book.jobs.contains_key(&(run.id.clone(), step.clone())) {
                return Err(bad_request("The previous turn is still stopping"));
            }
        }
        run.updated_at = now().max(run.updated_at.saturating_add(1));
        store::save(
            &self.home,
            store::run_kind(run.team.is_some(), &run.id),
            &run.id,
            &run,
        )?;
        for ((id, step), job) in &book.jobs {
            if *id == run.id
                && run
                    .steps
                    .iter()
                    .any(|s| s.step_id == *step && !active(s.status))
            {
                job.cancel();
            }
        }
        let published = PublishedRun::new(run);
        let run = published.run();
        if run.steps.iter().any(|s| active(s.status)) {
            book.runs.insert(run.id.clone(), published.clone());
        } else {
            // A delivery number stays until its receipt settles, also for a stopped step: the
            // agent may still confirm the message. Its job or its receipt removes it.
            book.runs.remove(&run.id);
            #[cfg(windows)]
            book.watches.remove(&run.id);
        }
        if run.team.is_some()
            && run.status == WorkflowRunStatus::NeedsAttention
            && (run
                .steps
                .iter()
                .any(|s| s.status == WorkflowStepStatus::AwaitingDecision)
                || run
                    .attention
                    .iter()
                    .any(|a| a.remedy == arco_proto::rpc::WorkflowRemedy::Decide))
        {
            book.last_decision = Some(published.clone());
        } else if book
            .last_decision
            .as_ref()
            .is_some_and(|r| r.run().id == run.id)
        {
            book.last_decision = None;
        }
        self.broadcast(published.0.clone());
        for effect in effects {
            self.launch(book, run, effect);
        }
        Ok(published)
    }

    fn link_step(&self, run: &str, step: &str, thread: &str) -> Result<()> {
        let title = self
            .workflow_run(run)
            .ok()
            .map(|r| format!("{} · {}", engine::step_of(&r, step).title, r.template.name));
        let linked = self.home.change_state(|state| {
            let overlay = state.threads.entry(thread.into()).or_default();
            overlay.workflow = Some(WorkflowLink {
                run: run.into(),
                step: step.into(),
            });
            if overlay.title.is_none() {
                overlay.title = title;
            }
        });
        linked?;
        if let Some(actor) = self.sessions.get(thread) {
            actor.overlay_changed();
        }
        Ok(())
    }

    pub(crate) fn interface_language(&self) -> Lang {
        Lang::of(self.language_watch().borrow().as_deref())
    }

    /// Unbranched continuations share their branch's files until a fork or join.
    async fn isolate_parallel(&self, run: &mut WorkflowRun) -> Result<()> {
        let mut paths = HashMap::new();
        for step in parallel_steps(run) {
            let mut branch = step.clone();
            while let [prev] = engine::predecessors(run, &branch).as_slice() {
                let parent = engine::step_of(run, prev);
                if parent.next.len() != 1 || parent.kind != WorkflowStepKind::Agent {
                    break;
                }
                branch = prev.clone();
            }
            if !paths.contains_key(&branch) {
                let created = self
                    .create_worktree(CreateWorktreeParams {
                        cwd: run.cwd.clone(),
                        base: None,
                    })
                    .await?;
                paths.insert(branch.clone(), created.path);
            }
            if let Some(state) = run.steps.iter_mut().find(|s| s.step_id == step) {
                state.cwd = paths.get(&branch).cloned();
            }
        }
        Ok(())
    }

    fn check_template(&self, template: &WorkflowTemplate) -> Result<()> {
        self.validate_template(template, None)
    }

    fn check_template_for_mode(
        &self,
        template: &WorkflowTemplate,
        mode: WorkflowTeamMode,
        route: TeamRoute,
    ) -> Result<()> {
        self.validate_template(template, Some((mode, route)))
    }

    // Save validates the whole roster. Launch needs only the agents on this route.
    fn validate_template(
        &self,
        template: &WorkflowTemplate,
        launch: Option<(WorkflowTeamMode, TeamRoute)>,
    ) -> Result<()> {
        let registry = self.registry();
        if let Some(team) = &template.team {
            team::check_team(template)?;
            for (role, step) in team::roles(team) {
                // Synthesis can use the coordinator's agent without scheduling the coordinator.
                if let Some(agent) = team::agent_of(team, role, step) {
                    let required = launch.is_none_or(|(mode, route)| {
                        (mode != WorkflowTeamMode::Custom || team.coordinates_custom())
                            && team::in_mode(role, mode)
                            && (team::participates(role, route) || team.required(&step.id))
                            && (role != arco_proto::rpc::WorkflowTeamRole::Specialist
                                || team.participates(&step.id, mode))
                    });
                    if required {
                        registry.get(agent)?;
                    }
                }
            }
        } else {
            check_shape(template)?;
        }
        let required = launch.is_none_or(|(mode, _)| mode == WorkflowTeamMode::Custom);
        for step in &template.steps {
            if required
                && step.kind == WorkflowStepKind::Agent
                && let Some(agent) = step.agent_id.as_deref()
            {
                registry.get(agent)?;
            }
        }
        Ok(())
    }
}

fn new_run(
    template: WorkflowTemplate,
    cwd: String,
    task: Option<WorkflowTask>,
) -> Result<WorkflowRun> {
    let (task, step_tasks) = match task {
        None => (None, None),
        Some(WorkflowTask::Shared(text)) => (Some(text), None),
        Some(WorkflowTask::Team { .. }) => {
            return Err(bad_request("Start a team from a saved team"));
        }
        Some(WorkflowTask::Scoped { shared, mut steps }) => {
            if steps.len() > template.steps.len()
                || steps.keys().any(|id| {
                    !template
                        .steps
                        .iter()
                        .any(|s| s.id == *id && s.kind == WorkflowStepKind::Agent)
                })
            {
                return Err(bad_request(
                    "Choose an existing model step for each instruction",
                ));
            }
            steps.retain(|_, text| !text.trim().is_empty());
            (shared, (!steps.is_empty()).then_some(steps))
        }
    };
    let steps = template
        .steps
        .iter()
        .map(|step| engine::new_state(&step.id))
        .collect();
    let created = now();
    Ok(WorkflowRun {
        id: format!("{created}-{}", random_hex()?),
        template,
        cwd,
        task: task.filter(|t| !t.trim().is_empty()),
        step_tasks,
        status: WorkflowRunStatus::Running,
        steps,
        team: None,
        send_backs: BTreeMap::new(),
        attention: Vec::new(),
        archived: false,
        created_at: created,
        updated_at: created,
    })
}

fn random_hex() -> Result<String> {
    let mut bytes = [0u8; 4];
    getrandom::fill(&mut bytes).map_err(internal)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Two agents may overlap exactly when neither has to wait for the other.
fn parallel_steps(run: &WorkflowRun) -> Vec<String> {
    let steps = &run.template.steps;
    let agents: Vec<_> = steps
        .iter()
        .filter(|s| s.kind == WorkflowStepKind::Agent)
        .map(|s| (&s.id, engine::ancestors(steps, &s.id)))
        .collect();
    agents
        .iter()
        .filter(|(a, pa)| {
            agents
                .iter()
                .any(|(b, pb)| a != b && !pa.contains(*b) && !pb.contains(*a))
        })
        .map(|(id, _)| (*id).clone())
        .collect()
}

/// Ids, references, an acyclic forward graph and every step reachable from the start.
fn check_shape(template: &WorkflowTemplate) -> Result<()> {
    check_shape_with_limit(template, MAX_STEPS)
}
fn check_shape_with_limit(template: &WorkflowTemplate, limit: usize) -> Result<()> {
    store::check_id(&template.id)?;
    if template.name.trim().is_empty() {
        return Err(bad_request("A workflow needs a name"));
    }
    let steps = &template.steps;
    if steps.is_empty() || steps.len() > limit {
        return Err(bad_request("A workflow has 1 to 50 steps"));
    }
    let mut index = HashMap::new();
    for (at, step) in steps.iter().enumerate() {
        store::check_id(&step.id)?;
        if index.insert(step.id.as_str(), at).is_some() {
            return Err(bad_request(format!("Step id {} is used twice", step.id)));
        }
        if step.send_back_limit > MAX_LIMIT {
            return Err(bad_request(format!(
                "A step may send back at most {MAX_LIMIT} times"
            )));
        }
        if step.kind == WorkflowStepKind::Agent
            && step.agent_id.as_deref().is_none_or(str::is_empty)
        {
            return Err(bad_request(format!("Step {} needs an agent", step.title)));
        }
    }
    let known = |id: &String| index.contains_key(id.as_str());
    for step in steps {
        if !step.next.iter().chain(&step.send_back).all(known) {
            return Err(bad_request(format!(
                "Step {} names an unknown step",
                step.title
            )));
        }
    }
    if !template.start.iter().all(known) {
        return Err(bad_request("The start names an unknown step"));
    }
    check_reachable(template, &index)?;
    for step in steps {
        let starts = template.start.contains(&step.id);
        if step.send_back.is_empty() && !starts {
            continue;
        }
        let earlier = engine::ancestors(steps, &step.id);
        let unique: HashSet<_> = step.send_back.iter().collect();
        if unique.len() != step.send_back.len()
            || step.send_back.iter().any(|id| !earlier.contains(id))
        {
            return Err(bad_request(
                "Send-back targets must be distinct earlier steps",
            ));
        }
        if starts && !earlier.is_empty() {
            return Err(bad_request(
                "Only steps without predecessors can start a workflow",
            ));
        }
    }
    Ok(())
}

/// Every step is reached from the start along `next`, and `next` has no cycle: send-backs
/// are the only way back.
fn check_reachable(template: &WorkflowTemplate, index: &HashMap<&str, usize>) -> Result<()> {
    let steps = &template.steps;
    let mut incoming = vec![0usize; steps.len()];
    for step in steps {
        for next in &step.next {
            incoming[index[next.as_str()]] += 1;
        }
    }
    // Kahn's algorithm: all steps are visited exactly when `next` has no cycle.
    let mut ready: Vec<usize> = (0..steps.len()).filter(|&i| incoming[i] == 0).collect();
    // In a DAG every step is reachable from a root, and no other step can reach a root.
    let missing_root = !template.start.is_empty()
        && ready
            .iter()
            .any(|&i| !template.start.contains(&steps[i].id));
    let mut visited = 0;
    while let Some(at) = ready.pop() {
        visited += 1;
        for next in &steps[at].next {
            let target = index[next.as_str()];
            incoming[target] -= 1;
            if incoming[target] == 0 {
                ready.push(target);
            }
        }
    }
    if visited != steps.len() {
        return Err(bad_request(
            "Steps cannot lead back to themselves; use send-back instead",
        ));
    }
    if missing_root {
        return Err(bad_request("Every step must be reachable from the start"));
    }
    Ok(())
}
