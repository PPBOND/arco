//! Team launches. `workflows.previewTeam` reads the effective roster without writing anything,
//! and a team start recomputes it on the host and runs only the exact preview the user confirmed.

use std::collections::BTreeSet;

use arco_proto::{
    CHILD_SESSIONS_OPTION, ConfigCategory, ConfigOption,
    rpc::{
        TEAM_COORDINATOR, TeamRoute, WorkflowAccess, WorkflowRunTeam, WorkflowTeamMember,
        WorkflowTeamMode, WorkflowTeamPreview, WorkflowTeamPreviewParams, WorkflowTeamRole,
        WorkflowTeamStart,
    },
};
use sha2::{Digest, Sha256};

use super::*;

/// Previews read agent catalogues, which can start a process. A few at a time are enough.
pub(super) struct Previews(tokio::sync::Semaphore);

impl Default for Previews {
    fn default() -> Self {
        Self(tokio::sync::Semaphore::new(2))
    }
}

/// How long a preview waits for an agent's live settings. A timeout leaves them unconfirmed.
const OPTIONS_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Default)]
struct TeamMenu {
    options: Vec<ConfigOption>,
    effort_pending: bool,
}

fn reasoning(option: &ConfigOption) -> bool {
    option.category == ConfigCategory::ThoughtLevel
        && option.id != CHILD_SESSIONS_OPTION
        && !arco_agent_api::is_access_option(option)
}

fn magpie_access(
    agent: &str,
    settings: &BTreeMap<String, String>,
    choices: &[ConfigOption],
) -> Option<bool> {
    if harness_of(agent) != "magpie" || !settings.get("mode").is_some_and(|v| v == "full-access") {
        return None;
    }
    // The same wire ID can grant workspace-only edits or full control. Bind that distinction
    // to the host's live catalogue before the user confirms the preview.
    crate::access::magpie_full_choice(choices)
}

impl Core {
    pub(crate) async fn preview_team(
        self: &Arc<Self>,
        params: WorkflowTeamPreviewParams,
    ) -> Result<WorkflowTeamPreview> {
        Ok(self.team_preview(params).await?.0)
    }

    async fn team_preview(
        self: &Arc<Self>,
        params: WorkflowTeamPreviewParams,
    ) -> Result<(WorkflowTeamPreview, WorkflowTemplate)> {
        let _permit = self
            .workflows
            .previews
            .0
            .acquire()
            .await
            .map_err(internal)?;
        let core = self.clone();
        let id = params.template_id.clone();
        let revision = params.template_updated_at;
        let path = params.cwd.clone();
        let policy = params.policy.clone().unwrap_or_default();
        team::validate_policy(&policy, params.mode)?;
        let (template, cwd) = tokio::task::spawn_blocking(move || {
            let template: WorkflowTemplate = store::load(&core.home, store::TEMPLATES, &id)?
                .ok_or_else(|| not_found("Unknown workflow template"))?;
            if template.updated_at != revision {
                return Err(bad_request(
                    "Workflow changed. Review the team before starting.",
                ));
            }
            if template.team.is_none() {
                return Err(bad_request("This workflow is not a team"));
            }
            core.check_template_for_mode(&template, params.mode, policy.route)?;
            // The same path authorization as workflows.start.
            let cwd = files::directory(Path::new(&path))?;
            Ok((template, cwd.to_string_lossy().into_owned()))
        })
        .await
        .map_err(internal)??;
        let team = template.team.as_ref().expect("checked");
        let custom = params.mode == WorkflowTeamMode::Custom;
        let roles = if custom {
            if team.custom != Some(true) {
                return Err(bad_request("Save custom steps before starting this mode"));
            }
            template
                .steps
                .iter()
                .map(|s| (WorkflowTeamRole::Custom, s))
                .collect::<Vec<_>>()
        } else {
            team::roles(team)
                .into_iter()
                .filter(|(role, _)| {
                    team::participates(*role, policy.route) && team::in_mode(*role, params.mode)
                })
                .collect()
        };
        let efforts = policy.efforts.as_ref();
        for role in params
            .models
            .keys()
            .chain(efforts.into_iter().flat_map(|m| m.keys()))
        {
            let known = roles.iter().any(|(kind, step)| {
                step.id == *role
                    && step.kind == WorkflowStepKind::Agent
                    && (*kind != WorkflowTeamRole::Synthesis
                        || matches!(policy.route, TeamRoute::Consult | TeamRoute::ParallelReview))
            });
            if !known {
                return Err(bad_request(format!(
                    "No role {role} can take an inference setting in this launch"
                )));
            }
        }
        // Identical reads are shared within one preview.
        let mut offered = HashMap::new();
        let mut effort_options = BTreeMap::new();
        let mut effort_pending = Vec::new();
        let mut members = Vec::new();
        for (role, step) in roles {
            let conditional = matches!(policy.route, TeamRoute::Adaptive | TeamRoute::Delegate)
                && matches!(
                    role,
                    WorkflowTeamRole::Specialist | WorkflowTeamRole::Synthesis
                );
            let Some(agent) = team::agent_of(team, role, step).map(str::to_owned) else {
                members.push(WorkflowTeamMember {
                    role_id: step.id.clone(),
                    role,
                    title: step.title.clone(),
                    agent_id: None,
                    account: None,
                    options: BTreeMap::new(),
                    access: WorkflowAccess::Read,
                    magpie_full_access: None,
                    plan_note: false,
                    needs_confirmation: false,
                    conditional,
                });
                continue;
            };
            // A disabled agent cannot be part of a launch, also as a candidate the plan may skip.
            self.check_agent_enabled(&agent)?;
            let account = self.team_account(&agent).await?;
            // The synthesis takes the coordinator's settings, including a model chosen for it.
            let source = if role == WorkflowTeamRole::Synthesis {
                &team.coordinator
            } else {
                step
            };
            let mut options = source.options.clone();
            let requested = params
                .models
                .get(&step.id)
                .or_else(|| params.models.get(&source.id));
            let key = (
                agent.clone(),
                requested.or_else(|| options.get("model")).cloned(),
            );
            if !offered.contains_key(&key) {
                let read = self.team_offered(&agent, &cwd, key.1.as_deref()).await;
                offered.insert(key.clone(), read);
            }
            let catalogue = &offered[&key];
            let choices = &catalogue.options;
            let model_option = choices.iter().find(|o| o.category == ConfigCategory::Model);
            let saved = model_option
                .and_then(|o| options.get(&o.id))
                .or_else(|| options.get("model"));
            let changed = requested.is_some() && requested != saved;
            let is_effort = |id: &str| {
                choices
                    .iter()
                    .find(|o| o.id == id)
                    .map_or_else(|| arco_proto::rpc::workflow_effort_id(id), reasoning)
            };
            if changed {
                // An override applies to this launch only. Keep access and unrelated options.
                options.retain(|id, _| !is_effort(id));
            } else if let (Some(model), Some(option)) = (saved, model_option)
                && !option.choices.is_empty()
                && !option.choices.iter().any(|c| c.value == *model)
            {
                return Err(bad_request(format!(
                    "{agent} does not offer the saved model {model}"
                )));
            }
            if let Some(model) = requested {
                let option = model_option
                    .filter(|o| o.choices.iter().any(|c| c.value == *model))
                    .ok_or_else(|| {
                        bad_request(format!("{agent} does not offer the model {model}"))
                    })?;
                options.insert(option.id.clone(), model.clone());
            } else if let Some(option) = choices
                .iter()
                .find(|o| o.category == ConfigCategory::Model && !o.current_value.is_empty())
                .filter(|o| !options.contains_key(&o.id))
            {
                // The agent's own default model is part of what the user confirms. A later
                // change of that default changes the preview's token.
                options.insert(option.id.clone(), option.current_value.clone());
            }
            let effort = efforts.and_then(|map| map.get(&step.id).or_else(|| map.get(&source.id)));
            let menu = choices
                .iter()
                .find(|o| reasoning(o) && !o.choices.is_empty());
            if catalogue.effort_pending {
                effort_pending.push(step.id.clone());
            } else if model_option.is_some()
                && options.keys().any(|id| {
                    is_effort(id)
                        && !choices.iter().any(|o| {
                            o.id == *id
                                && reasoning(o)
                                && o.choices
                                    .iter()
                                    .any(|c| !c.danger && c.value == options[id])
                        })
                })
                && effort.is_none()
            {
                return Err(bad_request(format!(
                    "Review the saved reasoning effort for {}",
                    step.title
                )));
            }
            if let Some(value) = effort {
                let option = menu
                    .filter(|o| o.choices.iter().any(|c| !c.danger && c.value == *value))
                    .ok_or_else(|| {
                        bad_request(format!(
                            "{agent} does not offer this reasoning effort for {}",
                            step.title
                        ))
                    })?;
                options.retain(|id, _| !is_effort(id));
                options.insert(option.id.clone(), value.clone());
            }
            if let Some(menu) = menu {
                let mut available = menu.clone();
                available.choices.retain(|c| !c.danger);
                if let Some(value) = options.get(&menu.id) {
                    if !available.choices.iter().any(|c| &c.value == value) {
                        return Err(bad_request(format!(
                            "Review the saved reasoning effort for {}",
                            step.title
                        )));
                    }
                    available.current_value = value.clone();
                }
                if !available.choices.is_empty() {
                    effort_options.insert(step.id.clone(), available);
                }
            }
            // Every access dimension gets a value the user confirms and the write is checked
            // against: the one chosen here, else the narrowest read the agent offers for a
            // reader, else what the agent runs with now. A choice of the approval alone leaves
            // the sandbox to be bound too, never to an unchecked catalogue default.
            // The reader's "never" approval goes with the read-only sandbox only.
            // Choosing a wider sandbox does not choose its approval policy.
            let explicit_scope =
                harness_of(&agent) == "codex" && team::covers(&agent, &options, "permissions");
            let fill = if team::reads(role) && !explicit_scope {
                team::reader_options(&agent, choices)
                    .unwrap_or_else(|| team::provider_access(choices))
            } else {
                team::provider_access(choices)
            };
            for (id, value) in fill {
                if !team::covers(&agent, &options, &id) {
                    options.insert(id, value);
                }
            }
            options.remove(CHILD_SESSIONS_OPTION);
            let (access, plan_note) = team::classify(&agent, &options, choices);
            members.push(WorkflowTeamMember {
                magpie_full_access: magpie_access(&agent, &options, choices),
                role_id: step.id.clone(),
                role,
                title: step.title.clone(),
                agent_id: Some(agent),
                account,
                options,
                access,
                plan_note,
                needs_confirmation: team::needs_confirmation(role, access, plan_note),
                conditional,
            });
        }
        let (send_back_limit, acceptance_limit) = if custom {
            (0, 0)
        } else {
            (
                policy
                    .max_revisions
                    .unwrap_or(team.reviewer.send_back_limit),
                team.acceptance.send_back_limit,
            )
        };
        let base = (
            &template.id,
            template.updated_at,
            &cwd,
            params.mode,
            &params.models,
            &members,
            &effort_pending,
            send_back_limit,
            acceptance_limit,
        );
        let token = match &params.policy {
            None => token(&base)?,
            Some(policy) => token(&(base, policy))?,
        };
        let preview = WorkflowTeamPreview {
            effort_pending: (!effort_pending.is_empty()).then_some(effort_pending),
            effort_options: (!effort_options.is_empty()).then_some(effort_options),
            policy: params.policy,
            template_id: template.id.clone(),
            template_updated_at: template.updated_at,
            cwd,
            mode: params.mode,
            models: params.models,
            members,
            send_back_limit,
            acceptance_limit,
            token,
        };
        Ok((preview, template))
    }

    /// Never infer an account: an agent that is not signed in cannot be part of a launch.
    async fn team_account(&self, agent: &str) -> Result<Option<String>> {
        // The agents are looked for a moment after Arco starts.
        if self.target_account(agent).is_none() {
            self.agents(false).await;
        }
        self.target_account(agent).ok_or_else(|| {
            bad_request(format!(
                "{agent} is not available or needs to sign in before it can run in a team"
            ))
        })
    }

    /// What the agent offers in this project. Empty when that is not known.
    async fn team_offered(&self, agent: &str, cwd: &str, model: Option<&str>) -> TeamMenu {
        let selected = model
            .map(|v| BTreeMap::from([("model".to_string(), v.to_string())]))
            .unwrap_or_default();
        if matches!(harness_of(agent), "codex" | "magpie" | "dario") {
            let registry = self.registry();
            let Ok(handle) = registry.get(agent) else {
                return TeamMenu::default();
            };
            let read = self.user_agent_call_on(&registry, agent, || {
                handle.options(Some(Path::new(cwd)), &selected)
            });
            let mut options = match tokio::time::timeout(OPTIONS_TIMEOUT, read).await {
                Ok(Ok(options)) => options.options,
                _ => Vec::new(),
            };
            // ACP's session-free catalogue describes only the default model. Keep live access,
            // but use reasoning choices only from a catalogue that confirms the selected model.
            let mut effort_pending = false;
            if matches!(harness_of(agent), "magpie" | "dario")
                && let Some(model) = model
            {
                let matches_model = |menu: &[ConfigOption]| {
                    menu.iter()
                        .any(|o| o.category == ConfigCategory::Model && o.current_value == model)
                };
                if !matches_model(&options) {
                    options.retain(|o| !reasoning(o));
                    let cached = self.cached_catalogue(&arco_proto::rpc::AgentOptionsParams {
                        agent_id: agent.into(),
                        cwd: Some(cwd.into()),
                        selected: Some(selected),
                        prepare: None,
                        thread_id: None,
                    });
                    if !options.is_empty()
                        && !cached.needs_session
                        && matches_model(&cached.options)
                    {
                        options.extend(cached.options.into_iter().filter(reasoning));
                    } else {
                        effort_pending = true;
                    }
                }
            }
            return TeamMenu {
                options,
                effort_pending,
            };
        }
        let cached = self.cached_catalogue(&arco_proto::rpc::AgentOptionsParams {
            agent_id: agent.into(),
            cwd: Some(cwd.into()),
            selected: Some(selected),
            prepare: None,
            thread_id: None,
        });
        TeamMenu {
            options: cached.options,
            effort_pending: false,
        }
    }

    pub(super) async fn start_team(
        self: &Arc<Self>,
        params: WorkflowStartParams,
        start: WorkflowTeamStart,
    ) -> Result<WorkflowRun> {
        if params.isolate_parallel.unwrap_or(false) {
            return Err(bad_request(
                "Team runs share the project and cannot isolate parallel steps",
            ));
        }
        let revision = params
            .template_updated_at
            .ok_or_else(|| bad_request("A team start names the template revision"))?;
        if start.task.trim().is_empty() {
            return Err(bad_request("Describe the task for the team"));
        }
        if start
            .policy
            .as_ref()
            .is_some_and(|p| p.check.is_some() || p.writers.is_some())
            && start.confirm_execution != Some(true)
        {
            return Err(bad_request(
                "Confirm the host command and worktrees for this run",
            ));
        }
        let (preview, template) = self
            .team_preview(WorkflowTeamPreviewParams {
                policy: start.policy,
                template_id: params.template_id.clone(),
                template_updated_at: revision,
                cwd: params.cwd.clone(),
                mode: start.mode,
                models: start.models.clone(),
            })
            .await?;
        if preview.token != start.preview {
            return Err(bad_request(
                "The team's effective settings changed. Review them again before starting.",
            ));
        }
        if let Some(pending) = &preview.effort_pending
            && let Some(member) = preview.members.iter().find(|m| {
                pending.contains(&m.role_id)
                    && m.options
                        .keys()
                        .any(|id| arco_proto::rpc::workflow_effort_id(id))
            })
        {
            return Err(bad_request(format!(
                "Load the saved reasoning options for {} before starting",
                member.title
            )));
        }
        let needed: BTreeSet<&str> = preview
            .members
            .iter()
            .filter(|m| m.needs_confirmation)
            .map(|m| m.role_id.as_str())
            .collect();
        let given: BTreeSet<&str> = start.acknowledged.iter().map(String::as_str).collect();
        if needed != given {
            return Err(bad_request(
                "Confirm the access of every role that may do more than read before starting",
            ));
        }
        let mut supplements = BTreeMap::new();
        for (role, text) in start.supplements {
            let member = preview.members.iter().find(|m| m.role_id == role);
            if member.is_none_or(|m| m.agent_id.is_none()) {
                return Err(bad_request(format!("No role {role} takes instructions")));
            }
            if !text.trim().is_empty() {
                supplements.insert(role, text);
            }
        }
        let mut run = new_team_run(template, preview, start.task, supplements)?;
        if let Some(writers) = run
            .team
            .as_ref()
            .and_then(|t| t.policy.as_ref())
            .and_then(|p| p.writers.clone())
        {
            self.prepare_writers(&mut run, writers).await?;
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

    async fn prepare_writers(
        self: &Arc<Self>,
        run: &mut WorkflowRun,
        tasks: Vec<String>,
    ) -> Result<()> {
        use arco_proto::rpc::TEAM_AUTHOR;
        let team = run.team.as_mut().expect("team launch");
        let member = team
            .members
            .iter()
            .find(|m| m.role_id == TEAM_AUTHOR)
            .ok_or_else(|| bad_request("No author"))?
            .clone();
        let author = engine::step_of(run, TEAM_AUTHOR).clone();
        let root = crate::workspace::Repository::discover(Path::new(&run.cwd))
            .await?
            .ok_or_else(|| bad_request("Parallel writers require a committed Git project"))?;
        if root.root() != Path::new(&run.cwd) || run.cwd.trim() != run.cwd {
            return Err(bad_request("Start parallel writers at the Git root"));
        }
        let head = tokio::task::spawn_blocking({
            let cwd = run.cwd.clone();
            move || evidence::snapshot(&cwd)
        })
        .await
        .map_err(internal)??
        .head
        .ok_or_else(|| bad_request("Commit a base before creating worktrees"))?;
        let mut created = Vec::new();
        for (index, task) in tasks.into_iter().enumerate() {
            let tree = self
                .create_worktree(CreateWorktreeParams {
                    cwd: run.cwd.clone(),
                    base: Some(head.clone()),
                })
                .await
                .map_err(|e| {
                    bad_request(format!(
                        "{} · Worktrees kept: {}",
                        e.message,
                        created.join(", ")
                    ))
                })?;
            created.push(tree.path.clone());
            let mut branch = author.clone();
            branch.id = format!("writer-{}", index + 1);
            branch.title = format!("{} · {}", author.title, index + 1);
            branch.next = vec![TEAM_AUTHOR.into()];
            branch.prompt = format!(
                "{}\n\nWork only on the following part in your own worktree. Do not merge or commit.\n{}",
                author.prompt, task
            );
            let mut state = engine::new_state(&branch.id);
            state.cwd = Some(tree.path);
            run.team.as_mut().unwrap().members.push(WorkflowTeamMember {
                role_id: branch.id.clone(),
                title: branch.title.clone(),
                ..member.clone()
            });
            run.template.steps.insert(index, branch);
            run.steps.insert(index, state);
        }
        Ok(())
    }

    /// Whether `thread` is the session of a team step. A team step never gets Arco's child tools.
    pub(crate) fn team_step(&self, thread: &str) -> bool {
        let link = self.home.read_state(|state| {
            let overlay = state.threads.get(thread)?;
            overlay.workflow.clone()
        });
        let Some(link) = link else {
            return false;
        };
        if let Some(run) = self.workflows.book.lock().unwrap().runs.get(&link.run) {
            return run.run().team.is_some();
        }
        self.home
            .workflows_dir(store::run_kind(true, &link.run))
            .is_ok_and(|dir| dir.join(format!("{}.json", link.run)).exists())
    }

    /// The user changed these settings of a team step in its session, and the agent confirmed
    /// them. Nothing else the session reports becomes agreed by it.
    pub(crate) fn workflow_settings_confirmed(
        self: &Arc<Self>,
        thread: &str,
        changes: &[(String, String)],
        confirmed_full: bool,
    ) {
        let link = self.home.read_state(|state| {
            let overlay = state.threads.get(thread)?;
            overlay.workflow.clone()
        });
        let Some(link) = link else {
            return;
        };
        let mut book = self.workflows.book.lock().unwrap();
        let Ok(mut run) = self.read_run(&book, &link.run) else {
            return;
        };
        let owns = run
            .steps
            .iter()
            .any(|s| s.step_id == link.step && s.thread_id.as_deref() == Some(thread));
        if run.team.is_none() || !owns {
            return;
        }
        let mut machine = Machine::new(&mut run, self.interface_language());
        if !machine.settings_confirmed(&link.step, changes, confirmed_full) {
            return;
        }
        if let Err(error) = self.commit_run(&mut book, run, Vec::new()) {
            self.home.log(&format!(
                "Could not record a step's changed settings: {}",
                error.message
            ));
        }
    }
}

fn token(value: &impl serde::Serialize) -> Result<String> {
    let bytes = serde_json::to_vec(value).map_err(internal)?;
    let digest = Sha256::digest(&bytes);
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

fn new_team_run(
    template: WorkflowTemplate,
    preview: WorkflowTeamPreview,
    task: String,
    supplements: BTreeMap<String, String>,
) -> Result<WorkflowRun> {
    let mut team = template.team.expect("a team");
    let custom = preview.mode == WorkflowTeamMode::Custom;
    if !custom {
        team.reviewer.send_back_limit = preview.send_back_limit;
    }
    let route = preview
        .policy
        .as_ref()
        .map_or(TeamRoute::Adaptive, |p| p.route);
    let selection = match route {
        _ if custom => Some(Vec::new()),
        TeamRoute::Direct => Some(Vec::new()),
        TeamRoute::Consult | TeamRoute::ParallelReview => {
            Some(team.specialists.iter().map(|s| s.id.clone()).collect())
        }
        _ => None,
    };
    let (steps, result_step) = if custom {
        let mut steps = template.steps;
        for (step, member) in steps.iter_mut().zip(&preview.members) {
            step.options.clone_from(&member.options);
        }
        (steps, None)
    } else if let Some(selected) = &selection {
        let (_, steps, result) = team::expansion(&team, &preview.members, preview.mode, selected);
        (steps, result)
    } else {
        let coordinator = preview
            .members
            .iter()
            .find(|m| m.role_id == TEAM_COORDINATOR)
            .ok_or_else(|| bad_request("The team has no coordinator"))?;
        (vec![team::step_for(&team.coordinator, coordinator)], None)
    };
    let states = steps
        .iter()
        .map(|step| engine::new_state(&step.id))
        .collect();
    let created = now();
    Ok(WorkflowRun {
        id: format!(
            "{created}-{}{}",
            if preview.policy.is_some() {
                "policy-"
            } else {
                ""
            },
            random_hex()?
        ),
        template: WorkflowTemplate {
            id: template.id,
            name: template.name,
            start: if custom { template.start } else { Vec::new() },
            steps,
            updated_at: template.updated_at,
            team: Some(team),
        },
        cwd: preview.cwd,
        task: Some(task),
        step_tasks: (!supplements.is_empty()).then_some(supplements),
        status: WorkflowRunStatus::Running,
        steps: states,
        team: Some(WorkflowRunTeam {
            evidence: None,
            policy: preview.policy,
            assignments: Vec::new(),
            passed_reviews: 0,
            review_records: Vec::new(),
            mode: preview.mode,
            members: preview.members,
            preview: preview.token,
            selection,
            result_step,
            settings: BTreeMap::new(),
            magpie_grants: None,
            unknown_delivery: Vec::new(),
            queued: Vec::new(),
            truncated: Vec::new(),
            blocked: None,
            drift: Vec::new(),
            send_back_notes: Vec::new(),
        }),
        send_backs: BTreeMap::new(),
        attention: Vec::new(),
        archived: false,
        created_at: created,
        updated_at: created,
    })
}
