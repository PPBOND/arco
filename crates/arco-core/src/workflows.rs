//! Workflows: agent and human steps that run as sessions, with reviews that send work back.
//!
//! A run lives in memory and in `workflows/runs/<id>.json`, which is the source of truth.
//! [`engine::Machine`] makes every change; this module saves the run, publishes it and performs
//! the session actions the change asked for through the same paths as `threads.start`,
//! `threads.send` and `threads.interrupt`. Step sessions record their run in their Arco
//! overlay, so lists show them under the run instead of among root threads.

mod driver;
mod engine;
mod store;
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
        CreateWorktreeParams, ErrorCode, ServerEvent, ThreadStartParams, ThreadUpdateParams,
        WorkflowArchiveParams, WorkflowDecideParams, WorkflowRun, WorkflowRunStatus,
        WorkflowRunsParams, WorkflowRunsResult, WorkflowSetLimitParams, WorkflowStartParams,
        WorkflowStepKind, WorkflowStepParams, WorkflowStepState, WorkflowStepStatus,
        WorkflowTemplate, WorkflowTemplatesResult,
    },
};

use crate::{Core, bad_request, files, home::WorkflowLink, internal, not_found, now};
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
const POLICY_AGENT: &str = "antigravity";

#[derive(Default)]
pub(crate) struct Workflows {
    book: Mutex<Book>,
    stopped: std::sync::Condvar,
    templates: Mutex<()>,
    // Allocated only when a paired device first receives a workflow event.
    roots: std::sync::OnceLock<Mutex<ProjectScope>>,
}

#[derive(Default)]
struct ProjectScope {
    generation: u64,
    projects: Option<Arc<Vec<arco_proto::Project>>>,
}

#[derive(Default)]
struct Book {
    // Only live runs need to stay resident. History is read by page on demand.
    runs: HashMap<String, WorkflowRun>,
    jobs: HashMap<(String, String), Arc<driver::Job>>,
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
    pub(crate) fn workflow_projects_changed(&self, projects: Option<&[arco_proto::Project]>) {
        if let Some(cache) = self.workflows.roots.get() {
            let mut scope = cache.lock().unwrap();
            scope.generation = scope.generation.wrapping_add(1);
            scope.projects = projects.map(|p| Arc::new(p.to_vec()));
        }
    }

    pub(crate) fn workflow_event_allowed(&self, path: &Path) -> bool {
        let cache = self.workflows.roots.get_or_init(Default::default);
        let (generation, roots) = {
            let scope = cache.lock().unwrap();
            (scope.generation, scope.projects.clone())
        };
        let projects = match roots {
            Some(p) => p,
            None => {
                let Ok(projects) = self.projects() else {
                    return false;
                };
                let mut guard = cache.lock().unwrap();
                if guard.generation != generation {
                    return false;
                }
                guard
                    .projects
                    .get_or_insert_with(|| Arc::new(projects))
                    .clone()
            }
        };
        crate::service::in_project(path, &projects)
            && cache.lock().unwrap().generation == generation
    }

    pub(crate) fn workflow_templates(&self) -> Result<WorkflowTemplatesResult> {
        let mut templates: Vec<WorkflowTemplate> = store::load_all(&self.home, store::TEMPLATES)?;
        templates.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
        Ok(WorkflowTemplatesResult { templates })
    }

    pub(crate) fn save_workflow_template(
        &self,
        mut template: WorkflowTemplate,
    ) -> Result<WorkflowTemplate> {
        self.check_template(&template)?;
        let _guard = self.workflows.templates.lock().unwrap();
        let previous: Option<WorkflowTemplate> =
            store::load(&self.home, store::TEMPLATES, &template.id)?;
        if template.updated_at != previous.as_ref().map_or(0, |t| t.updated_at) {
            return Err(bad_request(
                "Workflow changed or was deleted. Reopen the template before saving.",
            ));
        }
        template.updated_at =
            previous.map_or_else(now, |t| now().max(t.updated_at.saturating_add(1)));
        store::save(&self.home, store::TEMPLATES, &template.id, &template)?;
        Ok(template)
    }

    pub(crate) fn delete_workflow_template(&self, id: &str) -> Result<()> {
        let _guard = self.workflows.templates.lock().unwrap();
        store::remove(&self.home, store::TEMPLATES, id)
    }

    pub(crate) fn workflow_runs(
        self: &Arc<Self>,
        params: WorkflowRunsParams,
        roots: Option<&[arco_proto::Project]>,
    ) -> Result<WorkflowRunsResult> {
        let project = params.project_path.map(|p| files::normalize(Path::new(&p)));
        let limit = params
            .limit
            .map_or(usize::MAX, |n| n.clamp(1, 100) as usize);
        let mut runs = Vec::new();
        let mut next_before = None;
        let mut allowed = HashMap::new();
        for id in store::run_ids(&self.home)? {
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
            if (run.archived && !params.include_archived.unwrap_or(false))
                || project.as_ref().is_some_and(|p| p != Path::new(&run.cwd))
            {
                continue;
            }
            if let Some(projects) = roots
                && !*allowed
                    .entry(run.cwd.clone())
                    .or_insert_with(|| crate::service::in_project(Path::new(&run.cwd), projects))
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
            return Ok(run.clone());
        }
        let mut run: WorkflowRun = store::load(&self.home, store::RUNS, id)?
            .ok_or_else(|| not_found("Unknown workflow run"))?;
        check_shape(&run.template)?;
        if run.id != id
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
            let mut m = Machine::new(&mut run, self.interface_language());
            m.restore();
            m.refresh();
            run.updated_at = now().max(run.updated_at.saturating_add(1));
            store::save(&self.home, store::RUNS, id, &run)?;
        }
        Ok(run)
    }

    pub(crate) async fn start_workflow(
        self: &Arc<Self>,
        params: WorkflowStartParams,
    ) -> Result<WorkflowRun> {
        let core = self.clone();
        let mut run = tokio::task::spawn_blocking(move || {
            let template: WorkflowTemplate =
                store::load(&core.home, store::TEMPLATES, &params.template_id)?
                    .ok_or_else(|| not_found("Unknown workflow template"))?;
            if params
                .template_updated_at
                .is_some_and(|ts| ts != template.updated_at)
            {
                return Err(bad_request(
                    "Workflow changed. Review the template before starting.",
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
        })
        .await
        .map_err(internal)?
    }

    pub(crate) fn decide_workflow(
        self: &Arc<Self>,
        params: WorkflowDecideParams,
    ) -> Result<WorkflowRun> {
        self.apply(&params.run_id, |machine| {
            machine.decide(&params.step_id, params.decision, params.note.as_deref())
        })
    }

    pub(crate) fn set_workflow_limit(
        self: &Arc<Self>,
        params: WorkflowSetLimitParams,
    ) -> Result<WorkflowRun> {
        self.apply(&params.run_id, |machine| {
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
        self.apply(&params.run_id, |machine| machine.resume(&params.step_id))
    }

    pub(crate) fn stop_workflow_step(
        self: &Arc<Self>,
        params: WorkflowStepParams,
    ) -> Result<WorkflowRun> {
        self.apply(&params.run_id, |machine| machine.stop_step(&params.step_id))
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
        let mut machine = Machine::new(&mut run, self.interface_language());
        change(&mut machine)?;
        machine.refresh();
        let effects = machine.effects;
        self.commit_run(&mut book, run, effects)
    }

    fn commit_run(
        self: &Arc<Self>,
        book: &mut Book,
        mut run: WorkflowRun,
        effects: Vec<Effect>,
    ) -> Result<WorkflowRun> {
        for effect in &effects {
            let step = match effect {
                Effect::Start { step, .. } | Effect::Send { step, .. } => step,
            };
            if book.jobs.contains_key(&(run.id.clone(), step.clone())) {
                return Err(bad_request("The previous turn is still stopping"));
            }
        }
        run.updated_at = now().max(run.updated_at.saturating_add(1));
        store::save(&self.home, store::RUNS, &run.id, &run)?;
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
        if run.steps.iter().any(|s| active(s.status)) {
            book.runs.insert(run.id.clone(), run.clone());
        } else {
            book.runs.remove(&run.id);
        }
        self.publish(ServerEvent::WorkflowUpdated { run: run.clone() });
        for effect in effects {
            self.launch(book, &run.id, effect);
        }
        Ok(run)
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
        check_shape(template)?;
        let registry = self.registry();
        for step in &template.steps {
            if step.kind != WorkflowStepKind::Agent {
                continue;
            }
            let agent = step.agent_id.as_deref().unwrap_or_default();
            if harness_of(agent) == POLICY_AGENT {
                return Err(AgentError::new(
                    ErrorCode::BadRequest,
                    "Antigravity cannot run workflow steps: Google does not allow orchestrators to dispatch tasks to it under consumer sign-in (see docs/agents/antigravity.md)",
                ));
            }
            registry.get(agent)?;
        }
        Ok(())
    }
}

fn new_run(template: WorkflowTemplate, cwd: String, task: Option<String>) -> Result<WorkflowRun> {
    let steps = template
        .steps
        .iter()
        .map(|step| WorkflowStepState {
            step_id: step.id.clone(),
            status: WorkflowStepStatus::Pending,
            thread_id: None,
            cwd: None,
            rounds: 0,
            sent_back: 0,
            send_back_used: 0,
            feedback: Vec::new(),
            pending_message: None,
            result: None,
        })
        .collect();
    let created = now();
    Ok(WorkflowRun {
        id: format!("{created}-{}", random_hex()?),
        template,
        cwd,
        task: task.filter(|t| !t.trim().is_empty()),
        status: WorkflowRunStatus::Running,
        steps,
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
    store::check_id(&template.id)?;
    if template.name.trim().is_empty() {
        return Err(bad_request("A workflow needs a name"));
    }
    let steps = &template.steps;
    if steps.is_empty() || steps.len() > MAX_STEPS {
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
        let earlier = engine::ancestors(steps, &step.id);
        let unique: HashSet<_> = step.send_back.iter().collect();
        if unique.len() != step.send_back.len()
            || step.send_back.iter().any(|id| !earlier.contains(id))
        {
            return Err(bad_request(
                "Send-back targets must be distinct earlier steps",
            ));
        }
        if !earlier.is_empty() && template.start.contains(&step.id) {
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
    let roots: Vec<usize> = if template.start.is_empty() {
        steps
            .iter()
            .enumerate()
            .filter(|(_, s)| !steps.iter().any(|o| o.next.contains(&s.id)))
            .map(|(i, _)| i)
            .collect()
    } else {
        template.start.iter().map(|id| index[id.as_str()]).collect()
    };
    let mut reached = vec![false; steps.len()];
    let mut queue = roots;
    while let Some(at) = queue.pop() {
        if std::mem::replace(&mut reached[at], true) {
            continue;
        }
        queue.extend(steps[at].next.iter().map(|id| index[id.as_str()]));
    }
    if reached.iter().all(|r| *r) {
        Ok(())
    } else {
        Err(bad_request("Every step must be reachable from the start"))
    }
}
