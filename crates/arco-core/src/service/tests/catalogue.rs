use super::*;
use crate::service::option_cache::OptionKey;
use arco_proto::conversation::{ModelTarget, Target};

/// An agent that is ready, with one model cached for a workspace.
fn cache_model(core: &Core, id: &str, cwd: &Path) {
    let mut info = crate::registry::disabled_info(id);
    info.installed = true;
    info.auth.account = Some(id.to_owned());
    let version = options_version(info.version.as_deref());
    core.detection
        .write()
        .unwrap()
        .ready
        .insert(id.to_owned(), info);
    let scope = core.option_cache_cwd(id, Some(cwd)).unwrap();
    let key = option_key(id, version.as_deref(), Some(&scope), &BTreeMap::new()).unwrap();
    core.home.change_state(|state|{
        state.options.insert(key,serde_json::from_value(json!({"commands":[],"needsSession":false,
            "options":[{"id":"model","name":"Model","category":"model","currentValue":"m","choices":[{"name":"M","value":"m"}]}]
        })).unwrap());
    }).unwrap();
}

#[tokio::test]
async fn quick_chats_find_cached_models_when_the_home_goes_by_another_name() {
    let root = tempfile::tempdir().unwrap();
    let real = root.path().join("arco");
    std::fs::create_dir(&real).unwrap();
    // Like the short names of Windows, this one resolves to a path that is spelled differently.
    #[cfg(windows)]
    let named = root.path().join("ARCO");
    #[cfg(unix)]
    let named = root.path().join("linked");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&real, &named).unwrap();
    let home = Home::open(named, root.path().into()).unwrap();
    let scratch = home.scratch_root().unwrap();
    assert_eq!(home.scratch(), scratch);
    assert!(!scratch.starts_with(home.root()));
    let nested = scratch.join("draft-a");
    std::fs::create_dir_all(&nested).unwrap();
    let core = Core::new(home, Registry::default());
    cache_model(&core, "codex", &nested);

    let cwd = nested.to_str().unwrap();
    let rows = core.targets(cwd);
    assert_eq!(rows.len(), 1);
    assert!(core.valid_target(cwd, &rows[0].target));
    let cached = core.cached_catalogue(&AgentOptionsParams {
        agent_id: "codex".into(),
        cwd: Some(cwd.into()),
        selected: None,
        prepare: None,
        thread_id: None,
    });
    assert_eq!(cached.options.len(), 1);
}

#[tokio::test]
async fn scratch_switches_list_and_validate_the_prepared_account_only() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join("arco"), root.path().into()).unwrap();
    let scratch = home.scratch_root().unwrap();
    let nested = scratch.join("draft-a");
    std::fs::create_dir_all(&nested).unwrap();
    let cwd = nested.to_str().unwrap();
    let core = Core::new(home, Registry::default());
    for id in [
        "codex",
        "codex-0123456789abcdef",
        "antigravity",
        "magpie",
        "dario",
    ] {
        cache_model(&core, id, &nested);
    }
    let rows = core.targets(cwd);
    assert_eq!(rows.len(), 5);
    for row in rows {
        assert!(core.valid_target(cwd, &row.target));
        assert!(!core.valid_target(root.path().to_str().unwrap(), &row.target));
        assert_eq!(
            core.valid_target(scratch.join("draft-b").to_str().unwrap(), &row.target),
            row.target.agent_id != "dario"
        );
        let mut wrong = row.target;
        wrong.account = Some("other".into());
        assert!(!core.valid_target(cwd, &wrong));
    }
    assert!(
        core.targets(root.path().join("arco/scratch-other").to_str().unwrap())
            .is_empty()
    );
}

#[tokio::test]
async fn antigravity_teams_require_a_current_identity_even_with_a_plan() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join("arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    let mut identities = Vec::new();
    for id in ["antigravity", "antigravity-0123456789abcdef"] {
        let mut info = crate::registry::disabled_info(id);
        info.installed = true;
        info.auth.account = Some("Google AI Pro".into());
        let detect = |state, email: Option<&str>| {
            let mut info = info.clone();
            info.auth.state = state;
            info.auth.email = email.map(str::to_owned);
            core.detection
                .write()
                .unwrap()
                .ready
                .insert(id.into(), info);
            core.team_target_account(id)
        };
        for email in [None, Some("  "), Some("unknown")] {
            assert_eq!(detect(AuthState::Ok, email), None);
        }
        let email = Some("one@example.test");
        assert_eq!(detect(AuthState::Required, email), None);
        assert_eq!(detect(AuthState::Unknown, email), None);
        let identity = detect(AuthState::Ok, email).unwrap().unwrap();
        assert_eq!(core.target_account(id), Some(info.auth.account.clone()));
        assert!(!identity.contains('@') && !identity.contains("Google AI Pro"));
        identities.push(identity);
    }
    assert_ne!(identities[0], identities[1]);
}

#[tokio::test]
async fn antigravity_same_plan_switch_rejects_the_preview_and_next_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join("arco"), root.path().into()).unwrap();
    let id = "antigravity-0123456789abcdef";
    let agent = Arc::new(CatalogueAgent {
        id,
        replies: Default::default(),
        entered: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(0),
    });
    let core = Core::new(
        home,
        Registry::new([agent.clone() as Arc<dyn arco_agent_api::Agent>]).unwrap(),
    );
    let detect = |email: &str, plan: &str| {
        let mut info = crate::registry::disabled_info(id);
        info.installed = true;
        info.auth.state = AuthState::Ok;
        info.auth.email = Some(email.into());
        info.auth.account = Some(plan.into());
        core.detection.write().unwrap().agents = Some(vec![info]);
    };
    let role = |name: &str| {
        json!({
            "id": name, "title": name, "kind": "agent", "prompt": "Inspect", "agentId": id
        })
    };
    let template = serde_json::from_value(json!({
        "id": "team", "name": "Team", "team": {
            "custom": true, "coordinator": role("coordinator"), "specialists": [role("reader")],
            "synthesis": {"id": "synthesis", "title": "Summary", "kind": "agent", "prompt": "Summarize"},
            "author": role("author"), "verifier": role("verify"), "reviewer": role("review"),
            "acceptance": {"id": "accept", "title": "Accept", "kind": "human", "prompt": "Accept?"}
        },
        "steps": [
            {"id": "gate", "title": "Gate", "kind": "human", "prompt": "Start?", "next": ["inspect"]},
            role("inspect")
        ]
    })).unwrap();
    let saved = core.save_workflow_template(template).unwrap();
    let params = WorkflowTeamPreviewParams {
        template_id: saved.id,
        template_updated_at: saved.updated_at,
        cwd: project.path().to_string_lossy().into_owned(),
        mode: WorkflowTeamMode::Custom,
        models: BTreeMap::new(),
        policy: None,
        specialist_id: None,
    };
    let plan = "Google AI Pro";
    detect("one@example.test", plan);
    let preview = core.preview_team(params.clone()).await.unwrap();
    assert!(!json!(preview).to_string().contains("example.test"));
    detect(" ONE@example.test ", "Google AI Ultra · 20x");
    assert_eq!(
        core.preview_team(params.clone()).await.unwrap().token,
        preview.token
    );
    detect("one@example.test", plan);
    let start = WorkflowStartParams {
        template_id: params.template_id.clone(),
        template_updated_at: Some(params.template_updated_at),
        cwd: params.cwd.clone(),
        task: Some(WorkflowTask::Team {
            team: WorkflowTeamStart {
                mode: params.mode,
                task: "Check the project".into(),
                preview: preview.token.clone(),
                acknowledged: preview
                    .members
                    .iter()
                    .filter(|m| m.needs_confirmation)
                    .map(|m| m.role_id.clone())
                    .collect(),
                models: BTreeMap::new(),
                supplements: BTreeMap::new(),
                policy: None,
                specialist_id: None,
                origin_thread_id: None,
                include_origin_context: None,
                confirm_execution: None,
            },
        }),
        isolate_parallel: None,
    };
    let waiting = core.start_workflow(start.clone()).await.unwrap();
    assert_eq!(
        waiting.steps[0].status,
        WorkflowStepStatus::AwaitingDecision
    );
    detect("two@example.test", plan);
    assert_ne!(
        core.preview_team(params).await.unwrap().token,
        preview.token
    );
    let stale = core.start_workflow(start.clone()).await.unwrap_err();
    assert!(stale.message.contains("effective settings changed"));

    let approve = async |run: &WorkflowRun, during_start: bool| {
        let mut events = core.events.subscribe();
        core.decide_workflow(WorkflowDecideParams {
            run_id: run.id.clone(),
            step_id: "gate".into(),
            decision: WorkflowDecision::Approve,
            run_version: Some(run.updated_at),
            note: None,
        })
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            if during_start {
                agent.entered.acquire().await.unwrap().forget();
                detect("two@example.test", plan);
                agent.release.add_permits(1);
            }
            loop {
                let event = events.recv().await.unwrap();
                if let ServerEvent::WorkflowUpdated { run: updated } = &*event
                    && updated.id == run.id
                    && let Some(stop) = updated.attention.iter().find(|a| a.step_id == "inspect")
                {
                    assert!(stop.reason.contains("account"));
                    assert!(updated.steps[1].thread_id.is_none());
                    assert!(
                        !serde_json::to_string(updated)
                            .unwrap()
                            .contains("example.test")
                    );
                    break;
                }
            }
        })
        .await
        .unwrap();
    };
    // An already changed account stops before start. A switch during start must
    // still be caught by the rule carried to the adapter, even without a model.
    approve(&waiting, false).await;
    assert_eq!(agent.entered.available_permits(), 0);
    detect("one@example.test", plan);
    let waiting = core.start_workflow(start).await.unwrap();
    approve(&waiting, true).await;
}

#[tokio::test]
async fn dario_finished_probe_exposes_its_own_workspace_before_other_probes_finish() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join("arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    let mut agent = crate::registry::disabled_info("dario");
    agent.installed = true;
    agent.version = Some("0.119.0".into());
    let version = options_version(agent.version.as_deref());
    let key = option_key(
        "dario",
        version.as_deref(),
        Some(Path::new("workspace")),
        &BTreeMap::new(),
    )
    .unwrap();
    core.home.change_state(|state|{
        state.options.insert(key,serde_json::from_value(json!({"commands":[],"needsSession":false,
            "options":[{"id":"model","name":"Model","category":"model","currentValue":"opus","choices":[{"name":"Opus","value":"opus"}]}]
        })).unwrap());
    }).unwrap();
    assert!(core.targets("workspace").is_empty());
    core.detection
        .write()
        .unwrap()
        .ready
        .insert("dario".into(), agent);
    assert_eq!(core.targets("workspace").len(), 1);
    assert!(core.targets("elsewhere").is_empty());
    assert!(core.detection.read().unwrap().agents.is_none());
    let root = core.home.scratch_root().unwrap();
    let first = root.join("one");
    let second = root.join("two");
    assert_eq!(
        core.option_cache_cwd("dario", Some(&first)),
        Some(crate::files::normalize(&first))
    );
    assert_ne!(
        core.option_cache_cwd("dario", Some(&first)),
        core.option_cache_cwd("dario", Some(&second))
    );
    assert_eq!(
        core.option_cache_cwd("codex", Some(&first)),
        core.option_cache_cwd("codex", Some(&second))
    );
}

/// How the rows were made before: all of them with copies of everything, then sorted, then thinned
/// out. Also returns how many that were.
fn all_rows(core: &Core, cwd: &str) -> (Vec<ModelTarget>, usize) {
    let mut rows = Vec::new();
    let settings = core.home.settings_snapshot();
    let state = core.home.read_state(|state| state.options.clone());
    for (key, entry) in &state {
        let Ok((agent, Some(version), path, selected)) = serde_json::from_str::<OptionKey>(key)
        else {
            continue;
        };
        let off = settings.agents.get(&agent).is_some_and(|a| !a.enabled);
        if off
            || path.as_deref() != Some(cwd)
            || core.detected_options_version(&agent).as_ref() != Some(&version)
        {
            continue;
        }
        let Some(account) = core.target_account(&agent) else {
            continue;
        };
        let options = &entry.options;
        let mode = options.iter().find(|o| agent == "dario" && o.id == "mode");
        for option in options
            .iter()
            .filter(|o| o.category == ConfigCategory::Model)
        {
            for choice in &option.choices {
                if choice.danger || choice.value.is_empty() {
                    continue;
                }
                let current = option.current_value == choice.value;
                let inference = options.iter().filter(|o| o.id == "effort");
                rows.push(ModelTarget {
                    access_mode: mode.cloned(),
                    description: choice.description.clone().or_else(|| choice.group.clone()),
                    active: current && selected.is_empty(),
                    settings: current.then(|| inference.cloned().collect()),
                    target: Target {
                        inference: BTreeMap::new(),
                        permission_mode: None,
                        agent_id: agent.clone(),
                        account: account.clone(),
                        option_id: option.id.clone(),
                        model: choice.value.clone(),
                        label: choice.name.clone(),
                        version: version.clone(),
                    },
                });
            }
        }
    }
    let made = rows.len();
    let model = |row: &ModelTarget| {
        let target = &row.target;
        (
            target.agent_id.clone(),
            target.option_id.clone(),
            target.model.clone(),
        )
    };
    rows.sort_by_key(|row| (model(row), !row.active, row.settings.is_none()));
    rows.dedup_by(|a, b| model(a) == model(b));
    (rows, made)
}

fn in_rows(rows: &[ModelTarget], target: &Target) -> bool {
    let offers = |option: &ConfigOption, value: &String| {
        let mut choices = option.choices.iter();
        choices.any(|choice| choice.value == *value)
    };
    rows.iter().any(|row| {
        let mode = target.permission_mode.as_ref();
        let settings = || row.settings.iter().flatten();
        row.target.same_model(target)
            && mode.is_none_or(|value| row.access_mode.as_ref().is_some_and(|o| offers(o, value)))
            && target.inference.iter().all(|(id, value)| {
                *id != target.option_id && settings().any(|o| o.id == *id && offers(o, value))
            })
    })
}

/// A core whose cache has one catalogue for each model that was looked at, as after some use.
fn cached_core(root: &Path) -> Arc<Core> {
    let home = Home::open(root.join("arco"), root.into()).unwrap();
    let core = Core::new(home, Registry::default());
    let agents = [
        ("codex", Some("Work")),
        ("dario", None),
        ("claude", Some("Max")),
        ("devin", None),
    ];
    for (id, account) in agents {
        let mut agent = crate::registry::disabled_info(id);
        agent.installed = true;
        agent.version = Some("2".into());
        agent.auth.account = account.map(str::to_owned);
        if id == "devin" {
            agent.auth.state = AuthState::Required;
        }
        let mut detection = core.detection.write().unwrap();
        detection.ready.insert(id.into(), agent);
    }
    let catalogue = |current: &str, label: &str, effort: &str| -> AgentOptionsResult {
        let mut choices: Vec<_> = (0..12)
            .map(|n| json!({"value": format!("m{n}"), "name": format!("{label} {n}")}))
            .collect();
        choices.push(json!({"value": "", "name": "Nothing"}));
        choices.push(json!({"value": "risky", "name": "Risky", "danger": true}));
        choices.push(json!({"value": "m3", "name": "Twice"}));
        serde_json::from_value(json!({"commands": [], "needsSession": false, "options": [
            {"id": "model", "name": "Model", "category": "model", "currentValue": current,
                "choices": choices},
            {"id": "effort", "name": "Effort", "category": "thought_level", "currentValue": effort,
                "choices": [{"value": effort, "name": effort}]},
            {"id": "mode", "name": "Mode", "category": "mode", "currentValue": "plan",
                "choices": [{"value": "plan", "name": "Plan"}]}
        ]}))
        .unwrap()
    };
    let changed = core.home.change_state(|state| {
        for (id, _) in agents {
            for (version, cwd) in [("2", "here"), ("2", "there"), ("1", "here")] {
                let version = options_version(Some(version));
                let mut add = |selected: &BTreeMap<_, _>, options| {
                    let cwd = Some(Path::new(cwd));
                    let key = option_key(id, version.as_deref(), cwd, selected).unwrap();
                    state.options.insert(key, options);
                };
                add(&BTreeMap::new(), catalogue("m1", "Model", "low"));
                for n in 0..8 {
                    // Another catalogue can name a model differently. Only one of them counts.
                    let label = if n % 3 == 0 { "Other" } else { "Model" };
                    let model = format!("m{n}");
                    let selected = BTreeMap::from([("model".to_owned(), model.clone())]);
                    add(&selected, catalogue(&model, label, "high"));
                }
            }
        }
    });
    changed.unwrap();
    core
}

/// The preview, the submission and the admission each check the target of a switch.
#[tokio::test]
async fn a_target_is_checked_like_the_menu_lists_it_without_making_rows() {
    let root = tempfile::tempdir().unwrap();
    let core = cached_core(root.path());
    let (rows, all) = all_rows(&core, "here");
    let before = crate::conversation::rows_made();
    let listed = core.targets("here");
    assert_eq!(json!(listed), json!(rows));
    // 3 agents have 12 models each, in 9 catalogues with 13 safe choices.
    assert_eq!((listed.len(), all), (3 * 12, 3 * 9 * 13));
    assert_eq!(crate::conversation::rows_made() - before, listed.len());

    let changes: [fn(&mut Target); 14] = [
        |_| {},
        |target| target.label = "Other 5".into(),
        |target| target.label = "Twice".into(),
        |target| target.account = Some("Else".into()),
        |target| target.account = None,
        |target| target.version = "1".into(),
        |target| target.agent_id = "devin".into(),
        |target| target.option_id = "effort".into(),
        |target| target.model = "risky".into(),
        |target| target.model = String::new(),
        |target| target.permission_mode = Some("plan".into()),
        |target| target.permission_mode = Some("bypass".into()),
        |target| drop(target.inference.insert("effort".into(), "high".into())),
        |target| drop(target.inference.insert("effort".into(), "low".into())),
    ];
    let before = crate::conversation::rows_made();
    let (mut accepted, mut refused) = (0, 0);
    for row in &rows {
        for change in changes {
            let mut target = row.target.clone();
            change(&mut target);
            for cwd in ["here", "nowhere"] {
                let expected = cwd == "here" && in_rows(&rows, &target);
                assert_eq!(core.valid_target(cwd, &target), expected, "{target:?}");
                accepted += usize::from(expected);
                refused += usize::from(!expected);
            }
        }
    }
    assert!(accepted > rows.len() && refused > rows.len());
    assert_eq!(crate::conversation::rows_made(), before);

    // Neither an agent that was turned off nor one that was updated keeps its models.
    let mut codex = rows.iter().filter(|row| row.target.agent_id == "codex");
    let target = &codex.next().unwrap().target;
    assert!(core.valid_target("here", target));
    let off = json!({"agents": {"codex": {"enabled": false}}});
    core.home.update_settings(off, |_, _| Ok(())).unwrap();
    assert!(!core.valid_target("here", target));
    let mut target = rows[0].target.clone();
    assert_eq!(target.agent_id, "claude");
    assert!(core.valid_target("here", &target));
    let mut detection = core.detection.write().unwrap();
    detection.ready.get_mut(&target.agent_id).unwrap().version = Some("3".into());
    drop(detection);
    assert!(!core.valid_target("here", &target));
    target.version = options_version(Some("3")).unwrap();
    assert!(!core.valid_target("here", &target));
}

/// Reports the next scripted model once the test releases the read.
struct CatalogueAgent {
    id: &'static str,
    replies: std::sync::Mutex<std::collections::VecDeque<Option<&'static str>>>,
    entered: tokio::sync::Semaphore,
    release: tokio::sync::Semaphore,
}

impl CatalogueAgent {
    async fn read_catalogue(&self) -> Result<arco_agent_api::AgentOptions> {
        self.entered.add_permits(1);
        self.release.acquire().await.unwrap().forget();
        let model = self.replies.lock().unwrap().pop_front().unwrap();
        let model = model.ok_or_else(|| AgentError::new(ErrorCode::Internal, "offline"))?;
        Ok(arco_agent_api::AgentOptions {
            options: vec![model_option(model)],
            commands: Vec::new(),
        })
    }
}

fn model_option(model: &str) -> ConfigOption {
    serde_json::from_value(json!({"id":"model","name":"Model","category":"model",
        "currentValue":model,"choices":[{"name":model,"value":model}]}))
    .unwrap()
}

#[arco_agent_api::async_trait]
impl arco_agent_api::Agent for CatalogueAgent {
    fn id(&self) -> &str {
        self.id
    }
    fn options_need_session(&self) -> bool {
        true
    }
    async fn info(&self) -> AgentInfo {
        unreachable!()
    }
    async fn authenticate(&self, _: &str) -> Result<arco_agent_api::SignIn> {
        unreachable!()
    }
    async fn options_without_session(
        &self,
        _: Option<&Path>,
    ) -> Result<arco_agent_api::AgentOptions> {
        self.read_catalogue().await
    }
    async fn options(
        &self,
        _: Option<&Path>,
        _: &BTreeMap<String, String>,
    ) -> Result<arco_agent_api::AgentOptions> {
        self.read_catalogue().await
    }
    async fn list(&self, _: Option<String>) -> Result<arco_agent_api::SessionPage> {
        unreachable!()
    }
    async fn read(&self, _: &str, _: Option<&Path>) -> Result<arco_agent_api::Transcript> {
        unreachable!()
    }
    async fn start(
        &self,
        _: arco_agent_api::StartRequest,
        _: arco_agent_api::EventSink,
    ) -> Result<Arc<dyn arco_agent_api::Session>> {
        assert_eq!(arco_proto::harness_of(self.id), "antigravity");
        let rule =
            arco_agent_api::SUBMISSION_TRACE.with(|trace| trace.access.get().unwrap().clone());
        assert!(rule(&[]).is_none());
        self.entered.add_permits(1);
        self.release.acquire().await.unwrap().forget();
        let refusal = rule(&[]).expect("the sign-in changed during startup");
        assert!(refusal.change.is_empty());
        Err(crate::bad_request(refusal.what))
    }
    async fn attach(
        &self,
        _: &str,
        _: Option<&Path>,
        _: arco_agent_api::EventSink,
    ) -> Result<Arc<dyn arco_agent_api::Session>> {
        unreachable!()
    }
    async fn fork(
        &self,
        _: &str,
        _: Option<&Path>,
        _: Option<&str>,
        _: arco_agent_api::EventSink,
    ) -> Result<Arc<dyn arco_agent_api::Session>> {
        unreachable!()
    }
    async fn shutdown(&self) {}
}

#[tokio::test]
async fn refreshing_mentions_at_capacity_keeps_other_workspaces() {
    let root = tempfile::tempdir().unwrap();
    let agent = Arc::new(CatalogueAgent {
        id: "dario",
        replies: Default::default(),
        entered: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(0),
    });
    let core = Core::new(
        Home::open(root.path().join("arco"), root.path().into()).unwrap(),
        Registry::new([agent as Arc<dyn arco_agent_api::Agent>]).unwrap(),
    );
    let mut info = crate::registry::disabled_info("dario");
    info.installed = true;
    info.capabilities.mention_targets = true;
    core.detection
        .write()
        .unwrap()
        .ready
        .insert("dario".into(), info);

    for n in (0..16).chain([15, 16]) {
        let cwd = root.path().join(format!("project-{n:02}"));
        std::fs::create_dir_all(&cwd).unwrap();
        core.agent_mentions(AgentMentionsParams {
            agent_id: "dario".into(),
            cwd: cwd.to_string_lossy().into_owned(),
        })
        .await
        .unwrap();
        if n >= 15 {
            assert_eq!(core.mention_cache.lock().unwrap().len(), 16);
        }
    }
}

#[tokio::test]
async fn sessionless_catalogues_load_on_first_selection_and_share_refreshes() {
    for id in ["dario", "magpie"] {
        check_catalogue_load(id).await;
    }
}

async fn check_catalogue_load(id: &'static str) {
    let root = tempfile::tempdir().unwrap();
    let agent = Arc::new(CatalogueAgent {
        id,
        replies: std::sync::Mutex::new([Some("one"), Some("two"), None, Some("three")].into()),
        entered: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(1),
    });
    let core = Core::new(
        Home::open(root.path().join("arco"), root.path().into()).unwrap(),
        Registry::new([agent.clone() as Arc<dyn arco_agent_api::Agent>]).unwrap(),
    );
    let mut info = crate::registry::disabled_info(id);
    info.installed = true;
    core.detection
        .write()
        .unwrap()
        .ready
        .insert(id.into(), info);
    let load = |prepare: bool| {
        let params = AgentOptionsParams {
            agent_id: id.into(),
            cwd: Some(root.path().to_string_lossy().into_owned()),
            selected: None,
            prepare: Some(prepare),
            thread_id: None,
        };
        async {
            core.agent_options(params).await.map(|result| {
                assert!(
                    !result.needs_session,
                    "{id} should offer models immediately"
                );
                result.options[0].current_value.clone()
            })
        }
    };
    assert_eq!(load(false).await.unwrap(), "one");
    agent.entered.acquire().await.unwrap().forget();
    let dependent = core
        .agent_options(AgentOptionsParams {
            agent_id: id.into(),
            cwd: Some(root.path().to_string_lossy().into_owned()),
            selected: Some(BTreeMap::from([("model".into(), "two".into())])),
            prepare: Some(false),
            thread_id: None,
        })
        .await
        .unwrap();
    assert!(dependent.needs_session && dependent.options.is_empty());
    assert_eq!(agent.entered.available_permits(), 0);

    // A menu does not wait for the running refresh. A second refresh shares its result.
    let (first, second, ()) = tokio::join!(load(true), load(true), async {
        agent.entered.acquire().await.unwrap().forget();
        assert_eq!(load(false).await.unwrap(), "one");
        agent.release.add_permits(1);
    });
    assert_eq!(
        (first.unwrap(), second.unwrap()),
        ("two".into(), "two".into())
    );
    assert_eq!(agent.replies.lock().unwrap().len(), 2);

    // The waiter reads again after a failure instead of returning the older cache.
    let (first, second, ()) = tokio::join!(load(true), load(true), async {
        agent.entered.acquire().await.unwrap().forget();
        agent.release.add_permits(2);
    });
    assert!(first.is_err());
    assert_eq!(second.unwrap(), "three");
}

#[cfg(feature = "acp")]
#[tokio::test]
async fn settings_add_and_remove_custom_agents_without_restart() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    let mut events = core.events.subscribe();
    let command = root.path().join("missing-custom-agent");
    let patch = json!({
        "agents": {
            "codex": {"enabled": false}, "claude": {"enabled": false},
            "devin": {"enabled": false}, "antigravity": {"enabled": false},
            "kiro": {"enabled": false}
        },
        "customAcpAgents": [{"id": "custom", "name": "Custom", "command": command}]
    });
    core.update_settings(SettingsUpdateParams { patch })
        .await
        .unwrap();
    assert!(core.registry().get("custom").is_ok());
    let event = events.recv().await.unwrap();
    assert!(matches!(&*event, ServerEvent::SettingsChanged {}));
    let event = events.recv().await.unwrap();
    assert!(matches!(&*event, ServerEvent::AgentsUpdated { agents }
            if agents.iter().any(|agent| agent.id == "custom")));
    let key = |id| option_key(id, Some("fixture"), None, &BTreeMap::new()).unwrap();
    core.home
        .change_state(|state| {
            for id in ["custom", "codex"] {
                state.options.insert(
                    key(id),
                    AgentOptionsResult {
                        options: Vec::new(),
                        commands: Vec::new(),
                        needs_session: false,
                    },
                );
            }
        })
        .unwrap();
    core.update_settings(SettingsUpdateParams {
        patch: json!({"customAcpAgents": []}),
    })
    .await
    .unwrap();
    assert!(core.registry().get("custom").is_err());
    core.home.read_state(|state| {
        assert!(!state.options.contains_key(&key("custom")));
        assert!(state.options.contains_key(&key("codex")));
    });
    let event = events.recv().await.unwrap();
    assert!(matches!(&*event, ServerEvent::SettingsChanged {}));
    let event = events.recv().await.unwrap();
    assert!(matches!(&*event, ServerEvent::AgentsUpdated { agents }
            if agents.iter().all(|agent| agent.id != "custom")));
}

#[cfg(feature = "acp")]
#[test]
fn normalize_agent_options_adds_antigravity_turbo_once() {
    let make_mode = || arco_proto::ConfigOption {
        id: "mode".into(),
        name: "Mode".into(),
        description: None,
        category: arco_proto::ConfigCategory::Mode,
        current_value: "auto".into(),
        choices: ["default", "accept-edits", "auto", "plan"]
            .into_iter()
            .map(|value| arco_proto::ConfigChoice {
                value: value.into(),
                name: value.into(),
                description: None,
                group: None,
                danger: false,
            })
            .collect(),
    };

    // Another account of the same program offers the same.
    for agent in ["antigravity", "antigravity-0123456789abcdef"] {
        let mut antigravity = vec![make_mode()];
        normalize_agent_options(agent, &mut antigravity);
        normalize_agent_options(agent, &mut antigravity);
        let turbo_choices: Vec<_> = antigravity[0]
            .choices
            .iter()
            .filter(|choice| choice.value == "turbo")
            .collect();
        assert_eq!(turbo_choices.len(), 1);
        assert!(turbo_choices[0].danger);
    }

    for other in ["devin", "kiro"] {
        let mut options = vec![make_mode()];
        normalize_agent_options(other, &mut options);
        assert!(
            options[0]
                .choices
                .iter()
                .all(|choice| choice.value != "turbo")
        );
    }
}

#[test]
fn archive_wakes_on_new_activity_and_returns_archived_ids() {
    let root = tempfile::tempdir().unwrap();
    let project = files::normalize(root.path());
    let cwd = project.to_string_lossy().into_owned();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    let make = |updated_at: i64| {
        summary(
            "claude",
            SessionRecord {
                native_id: "smart-archive".into(),
                title: "Smart archive".into(),
                preview: None,
                cwd: Some(project.clone()),
                created_at: Some(10),
                updated_at,
                source: ThreadSource::Cli,
                origin: None,
                model: None,
                resumable: true,
                parent_native_id: None,
                internal: false,
            },
        )
    };
    let initial = make(100);
    archive_initial(&core, initial, &cwd);
    let needle = || {
        core.search(arco_proto::rpc::SearchParams {
            interactive: None,
            titles_only: None,
            query: "needleword".into(),
            limit: None,
            include_hidden: None,
            include_internal: None,
        })
        .unwrap()
        .hits
        .into_iter()
        .map(|hit| hit.thread.archived)
        .collect::<Vec<_>>()
    };
    assert_eq!(needle(), vec![true]);

    let woken = make(200);
    verify_wakeup(&core, &woken);
    assert_eq!(needle(), vec![false]);

    let rebatch = core
        .archive_project_threads(ProjectAddParams {
            path: cwd,
            create: None,
        })
        .unwrap();
    assert_eq!(rebatch.archived_count, 1);
    assert!(core.overlay(woken).archived);
}

fn archive_initial(
    core: &Arc<crate::service::Core>,
    initial: arco_proto::ThreadSummary,
    cwd: &str,
) {
    core.store
        .index(
            &initial,
            Some("m1"),
            &crate::links::Projection {
                messages: vec![crate::links::IndexedMessage {
                    item_id: "m1".into(),
                    text: "needleword".into(),
                }],
                prompt: Some("needleword".into()),
                ..Default::default()
            },
            &initial.title,
        )
        .unwrap();

    let batch = core
        .archive_project_threads(ProjectAddParams {
            path: cwd.to_owned(),
            create: None,
        })
        .unwrap();
    assert_eq!(batch.archived_count, 1);
    assert_eq!(batch.archived_thread_ids, vec![initial.id.clone()]);
    assert!(core.overlay(initial.clone()).archived);
    assert!(
        core.threads(ThreadsListParams::default())
            .unwrap()
            .threads
            .is_empty()
    );
}

fn verify_wakeup(core: &Arc<crate::service::Core>, woken: &arco_proto::ThreadSummary) {
    core.store.mark(woken, None, "m2", &woken.title).unwrap();
    assert!(!core.overlay(woken.clone()).archived);
    assert_eq!(
        core.threads(ThreadsListParams::default())
            .unwrap()
            .threads
            .len(),
        1
    );
}

#[test]
fn search_follows_list_visibility_and_weights_archived_down() {
    let root = tempfile::tempdir().unwrap();
    let folder = |name: &str| {
        let path = root.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        files::normalize(&path)
    };
    let project = folder("project");
    let nested = folder("project/nested");
    let shelf = folder("shelf");
    let automated = folder("automated");
    let faint = folder("faint");
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    let add = |native: &str, cwd: &std::path::PathBuf, internal: bool, text: &str| {
        let thread = summary(
            "claude",
            SessionRecord {
                native_id: native.into(),
                title: native.into(),
                preview: None,
                cwd: Some(cwd.clone()),
                created_at: Some(10),
                updated_at: 100,
                source: ThreadSource::Cli,
                origin: None,
                model: None,
                resumable: true,
                parent_native_id: None,
                internal,
            },
        );
        core.store
            .index(
                &thread,
                Some("m"),
                &crate::links::Projection {
                    messages: vec![crate::links::IndexedMessage {
                        item_id: format!("{native}:m"),
                        text: text.into(),
                    }],
                    prompt: Some(text.into()),
                    ..Default::default()
                },
                &thread.title,
            )
            .unwrap();
    };
    let passing = format!("{} needleword", "filler ".repeat(60));
    add("shelved", &shelf, false, "needleword");
    add("top", &project, false, "needleword");
    add("nested", &nested, false, "needleword");
    add("automated", &automated, true, "needleword");
    add("faint", &faint, false, &passing);
    check_archive_visibility(core, shelf, project)
}

fn check_archive_visibility(core: Arc<crate::service::Core>, shelf: PathBuf, project: PathBuf) {
    core.archive_project_threads(ProjectAddParams {
        path: shelf.to_string_lossy().into_owned(),
        create: None,
    })
    .unwrap();
    let search = |include_hidden: bool, include_internal: bool| {
        core.search(arco_proto::rpc::SearchParams {
            interactive: None,
            titles_only: None,
            query: "needleword".into(),
            limit: None,
            include_hidden: Some(include_hidden),
            include_internal: Some(include_internal),
        })
        .unwrap()
        .hits
        .into_iter()
        .map(|hit| (hit.thread.native_id, hit.thread.archived))
        .collect::<Vec<_>>()
    };
    let hit = |native: &str, archived: bool| (native.to_owned(), archived);

    let found = search(false, false);
    assert_eq!(found.len(), 4, "{found:?}");
    assert!(found[..2].contains(&hit("top", false)) && found[..2].contains(&hit("nested", false)));
    assert_eq!(
        found[2..],
        [hit("shelved", true), hit("faint", false)],
        "an archived match ranks below an equal one but above a much weaker one"
    );
    assert!(search(false, true).contains(&hit("automated", false)));

    core.update_project(ProjectUpdateParams {
        path: project.to_string_lossy().into_owned(),
        name: None,
        pinned: None,
        hidden: Some(true),
    })
    .unwrap();
    let found = search(false, false);
    assert!(!found.contains(&hit("top", false)), "{found:?}");
    assert!(found.contains(&hit("nested", false)), "{found:?}");
    assert!(search(true, false).contains(&hit("top", false)));
}

#[test]
fn cached_options_drop_other_versions_and_stay_bounded() {
    let empty = || AgentOptionsResult {
        options: Vec::new(),
        commands: Vec::new(),
        needs_session: false,
    };
    let key = |agent: &str, version: &str, cwd: usize| {
        option_key(
            agent,
            Some(version),
            Some(Path::new(&format!("/p{cwd}"))),
            &BTreeMap::new(),
        )
        .unwrap()
    };
    let mut cache = BTreeMap::new();
    cache_options(&mut cache, key("codex", "1", 0), empty());
    cache_options(&mut cache, key("claude", "1", 0), empty());
    cache_options(&mut cache, key("codex", "2", 1), empty());
    assert!(!cache.contains_key(&key("codex", "1", 0)));
    assert!(cache.contains_key(&key("claude", "1", 0)));
    for cwd in 0..CACHED_OPTIONS + 10 {
        cache_options(&mut cache, key("codex", "2", cwd), empty());
    }
    assert_eq!(cache.len(), CACHED_OPTIONS);
    assert!(cache.contains_key(&key("codex", "2", CACHED_OPTIONS + 9)));
}

#[tokio::test]
async fn install_update_blocks_active_work_unless_forced() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    let updater = Arc::new(StubUpdater::default());
    core.set_updater(updater.clone());

    let idle_res = core
        .install_update(UpdateInstallParams::default(), false)
        .await
        .unwrap();
    assert!(idle_res.restarting);

    core.sessions
        .insert_test_status(&core, "t-run", ThreadStatus::Running);
    let blocked = core
        .install_update(UpdateInstallParams::default(), false)
        .await
        .unwrap_err();
    assert_eq!(blocked.code, ErrorCode::BackgroundWork);

    let forced = core
        .install_update(UpdateInstallParams { force: Some(true) }, false)
        .await
        .unwrap();
    assert!(forced.restarting);

    // Only another device answers before the download. The window here asks when it is ready.
    let agreed = UpdateInstallParams { force: Some(true) };
    core.install_update(agreed, true).await.unwrap();
    assert_eq!(*updater.agreed.lock().unwrap(), [false, false, true]);
}
