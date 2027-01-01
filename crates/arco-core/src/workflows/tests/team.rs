//! Saved teams with fake agents: actual messages, session identities and recovery.
use super::*;
use arco_proto::rpc::{
    WorkflowTeam, WorkflowTeamMode as Mode, WorkflowTeamPreviewParams, WorkflowTeamStart,
};

fn role(id: &str, title: &str, agent: Option<&str>) -> WorkflowStep {
    WorkflowStep {
        id: id.into(),
        title: title.into(),
        kind: if agent.is_some() || id == "synthesis" {
            WorkflowStepKind::Agent
        } else {
            WorkflowStepKind::Human
        },
        prompt: format!("Brief of {title}"),
        agent_id: agent.map(str::to_owned),
        options: BTreeMap::new(),
        next: Vec::new(),
        send_back: Vec::new(),
        send_back_limit: 3,
        carry_feedback: true,
        x: 0.0,
        y: 0.0,
    }
}

#[path = "team/collaboration.rs"]
mod collaboration;

fn team_template() -> WorkflowTemplate {
    team_for(AGENT)
}

fn team_for(agent: &str) -> WorkflowTemplate {
    let a = Some(agent);
    WorkflowTemplate {
        id: "team".into(),
        name: "Team".into(),
        start: Vec::new(),
        steps: Vec::new(),
        updated_at: 0,
        team: Some(WorkflowTeam {
            profile_only: None,
            custom_coordination: None,
            custom: None,
            consensus: None,
            required_specialists: None,
            specialist_aliases: None,
            specialist_types: None,
            specialist_modes: None,
            specialist_links: None,
            coordinator: role("coordinator", "Coordinator", a),
            specialists: vec![
                role("payment", "Payment", a),
                role("tests", "Tests", a),
                role("docs", "Docs", a),
            ],
            synthesis: role("synthesis", "Synthesis", None),
            author: role("author", "Author", a),
            verifier: role("verify", "Verify", a),
            reviewer: role("review", "Review", a),
            acceptance: WorkflowStep {
                send_back_limit: 2,
                ..role("accept", "Accept", None)
            },
        }),
    }
}

fn plan(text: &str, ids: &[&str]) -> String {
    let body = serde_json::json!({ "specialists": ids });
    format!("{text}\n```arco-plan\n{body}\n```")
}

const TASK: &str = "Find why the customer was charged twice";

impl Fixture {
    fn save_team(&self, template: WorkflowTemplate) -> WorkflowTemplate {
        self.core.save_workflow_template(template).unwrap()
    }

    fn cwd(&self) -> String {
        self.project.path().to_string_lossy().into_owned()
    }

    async fn preview(&self, saved: &WorkflowTemplate, mode: Mode) -> Result<WorkflowTeamPreview> {
        self.core
            .preview_team(WorkflowTeamPreviewParams {
                specialist_id: None,
                policy: None,
                template_id: saved.id.clone(),
                template_updated_at: saved.updated_at,
                cwd: self.cwd(),
                mode,
                models: BTreeMap::new(),
            })
            .await
    }

    async fn launch_with(
        &self,
        saved: &WorkflowTemplate,
        mode: Mode,
        change: impl FnOnce(&mut WorkflowTeamStart, &WorkflowTeamPreview),
    ) -> Result<WorkflowRun> {
        let preview = self.preview(saved, mode).await?;
        let mut start = WorkflowTeamStart {
            include_origin_context: None,
            specialist_id: None,
            origin_thread_id: None,
            confirm_execution: None,
            policy: None,
            mode,
            task: TASK.into(),
            models: BTreeMap::new(),
            supplements: BTreeMap::new(),
            preview: preview.token.clone(),
            acknowledged: preview
                .members
                .iter()
                .filter(|m| m.needs_confirmation)
                .map(|m| m.role_id.clone())
                .collect(),
        };
        change(&mut start, &preview);
        self.core
            .start_workflow(WorkflowStartParams {
                template_id: saved.id.clone(),
                template_updated_at: Some(saved.updated_at),
                cwd: self.cwd(),
                task: Some(WorkflowTask::Team { team: start }),
                isolate_parallel: None,
            })
            .await
    }

    async fn launch(&self, mode: Mode) -> WorkflowRun {
        let saved = self.save_team(team_template());
        self.launch_with(&saved, mode, |_, _| {}).await.unwrap()
    }
}

/// Whether the acceptance exists and waits for the user.
fn accepting(run: &WorkflowRun) -> bool {
    run.steps
        .iter()
        .any(|s| s.step_id == "accept" && s.status == WorkflowStepStatus::AwaitingDecision)
}

fn ids(run: &WorkflowRun) -> Vec<&str> {
    run.template.steps.iter().map(|s| s.id.as_str()).collect()
}

fn custom_template() -> WorkflowTemplate {
    let mut template = team_template();
    template.team.as_mut().unwrap().custom = Some(true);
    template.start.push("draft".into());
    template.steps.push(role("draft", "Draft", Some(AGENT)));
    template
}

#[tokio::test]
async fn custom_template_storage_hides_the_graph_from_old_hosts_and_reads_early_files() {
    let f = fixture(&[]);
    let saved = f.save_team(custom_template());
    let file = f
        .core
        .home
        .workflows_dir(store::TEMPLATES)
        .unwrap()
        .join("team.json");
    let disk = Home::read_json::<serde_json::Value>(&file)
        .unwrap()
        .unwrap();
    // Both pre-team and fixed-team hosts require a top-level steps array.
    assert!(disk.get("steps").is_none());
    assert!(serde_json::from_value::<WorkflowTemplate>(disk).is_err());
    assert_eq!(
        f.core.workflow_templates().unwrap().templates,
        [saved.clone()]
    );
    assert_eq!(
        f.preview(&saved, Mode::Custom).await.unwrap().members[0].role_id,
        "draft"
    );

    // The early development build stored the wire representation directly.
    Home::write_json(&file, &saved).unwrap();
    assert_eq!(
        f.core.workflow_templates().unwrap().templates,
        [saved.clone()]
    );
    let updated = f.save_team(saved.clone());
    assert!(updated.updated_at > saved.updated_at);
    assert_eq!(updated.steps, saved.steps);
    assert_eq!(updated.start, saved.start);
    assert!(Home::read_json::<WorkflowTemplate>(&file).is_err());
    assert!(f.core.save_workflow_template(saved).is_err());
    f.core.delete_workflow_template(&updated.id).unwrap();
    assert!(!file.exists());
}

#[tokio::test]
async fn team_preview_requires_only_participating_agents() {
    let f = fixture(&[]);
    let mut saved = f.save_team(custom_template());
    // Simulate a removed ACP agent without changing the fixture registry.
    saved.steps[0].agent_id = Some("removed".into());
    store::save_template(&f.core.home, &saved).unwrap();
    assert!(f.core.save_workflow_template(saved.clone()).is_err());
    assert!(f.preview(&saved, Mode::Analysis).await.is_ok());
    assert!(f.preview(&saved, Mode::Implementation).await.is_ok());
    assert!(f.preview(&saved, Mode::Custom).await.is_err());

    saved.steps[0].agent_id = Some(AGENT.into());
    saved.team.as_mut().unwrap().coordinator.agent_id = Some("removed".into());
    store::save_template(&f.core.home, &saved).unwrap();
    assert!(f.preview(&saved, Mode::Custom).await.is_ok());
    assert!(f.preview(&saved, Mode::Analysis).await.is_err());
    f.core
        .check_template_for_mode(&saved, Mode::Implementation, TeamRoute::Direct)
        .unwrap();
    // Consult omits the coordinator step but inherits its agent for synthesis.
    assert!(
        f.core
            .check_template_for_mode(&saved, Mode::Analysis, TeamRoute::Consult)
            .is_err()
    );
    assert_eq!(f.script.lock().unwrap().sessions, 0);
}

#[tokio::test]
async fn antigravity_runs_fixed_steps_without_inventing_turbo_and_keeps_explicit_settings() {
    let f = fixture_for(
        "antigravity",
        &[("Inspect", &[Some("report")]), ("Verify", &[Some("ok")])],
    );
    let mut template = parallel_review(3);
    let mut first = role("one", "Inspect", Some("antigravity"));
    first.next.push("two".into());
    let mut next = role("two", "Verify", Some("antigravity"));
    next.options = BTreeMap::from([
        ("mode".into(), "plan".into()),
        ("model".into(), "gemini-4-neon".into()),
        ("thought_level".into(), "xhigh".into()),
    ]);
    let explicit = next.options.clone();
    template.steps = vec![first, next];
    let run = f.start(template).await;
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    let script = f.script.lock().unwrap();
    assert_eq!(script.started_with.len(), 2);
    assert!(!script.started_with[0].contains_key("mode"));
    for (k, v) in explicit {
        assert_eq!(script.started_with[1].get(&k), Some(&v));
    }
}

#[tokio::test]
async fn antigravity_team_roles_require_confirmation_and_keep_their_account() {
    for id in ["antigravity", "antigravity-0123456789abcdef"] {
        let f = fixture_for(id, &[("Draft", &[Some("ok")])]);
        f.script.lock().unwrap().reports = Some(mode_option("plan"));
        let mut template = team_for(id);
        template.team.as_mut().unwrap().custom = Some(true);
        let mut step = role("draft", "Draft", Some(id));
        step.options.insert("mode".into(), "plan".into());
        template.steps.push(step);
        let saved = f.save_team(template);
        for mode in [Mode::Custom, Mode::Analysis, Mode::Implementation] {
            let preview = f.preview(&saved, mode).await.unwrap();
            let lead = &preview.members[0];
            assert_eq!(lead.agent_id.as_deref(), Some(id));
            assert!(lead.needs_confirmation);
            assert!(
                f.launch_with(&saved, mode, |s, _| s.acknowledged.clear())
                    .await
                    .is_err()
            );
        }
        assert_eq!(f.script.lock().unwrap().sessions, 0);
        let run = f
            .launch_with(&saved, Mode::Custom, |_, _| {})
            .await
            .unwrap();
        f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
        let script = f.script.lock().unwrap();
        assert_eq!(script.started_with.len(), 1);
        assert_eq!(script.started_with[0]["mode"], "plan");
    }
}

#[tokio::test]
async fn shared_specialists_update_both_ways_but_keep_local_modes_and_ids() {
    let f = fixture(&[]);
    let mut a = team_template();
    a.team.as_mut().unwrap().specialist_modes =
        Some(BTreeMap::from([("payment".into(), Mode::Analysis)]));
    let a = f.save_team(a);
    let prior = f.preview(&a, Mode::Analysis).await.unwrap();
    let read = |id: &str| {
        f.core
            .workflow_templates()
            .unwrap()
            .templates
            .into_iter()
            .find(|t| t.id == id)
            .unwrap()
    };
    let mut b = team_template();
    b.id = "second".into();
    let key = a.team.as_ref().unwrap().specialist_key(&a, "payment");
    let team = b.team.as_mut().unwrap();
    team.specialists[0].id = "other".into();
    team.specialist_links = Some(BTreeMap::from([("other".into(), key)]));
    team.specialist_modes = Some(BTreeMap::from([("other".into(), Mode::Implementation)]));
    let mut b = f.save_team(b);
    let stale = read("team");
    assert!(f.preview(&a, Mode::Analysis).await.is_err());
    let role = &mut b.team.as_mut().unwrap().specialists[0];
    role.title = "Billing".into();
    role.prompt = "Only examine invoices".into();
    role.options.insert("mode".into(), "plan".into());
    b.team.as_mut().unwrap().specialist_aliases =
        Some(BTreeMap::from([("other".into(), "Auditor".into())]));
    b.team.as_mut().unwrap().specialist_types =
        Some(BTreeMap::from([("other".into(), "Billing QA".into())]));
    let b = f.save_team(b);
    let mut a = read("team");
    assert_eq!(
        a.team
            .as_ref()
            .unwrap()
            .specialist_aliases
            .as_ref()
            .unwrap()["payment"],
        "Auditor"
    );
    assert_eq!(
        a.team.as_ref().unwrap().specialist_types.as_ref().unwrap()["payment"],
        "Billing QA"
    );
    assert!(f.core.save_workflow_template(stale).is_err());
    assert_eq!(
        a.team.as_ref().unwrap().specialists[0].prompt,
        "Only examine invoices"
    );
    assert_eq!(
        a.team.as_ref().unwrap().specialists[0].options["mode"],
        "plan"
    );
    assert!(
        !f.preview(&a, Mode::Implementation)
            .await
            .unwrap()
            .members
            .iter()
            .any(|m| m.role_id == "payment")
    );
    assert!(
        !f.preview(&b, Mode::Analysis)
            .await
            .unwrap()
            .members
            .iter()
            .any(|m| m.role_id == "other")
    );
    assert!(
        f.preview(&b, Mode::Implementation)
            .await
            .unwrap()
            .members
            .iter()
            .any(|m| m.role_id == "other")
    );
    a.team.as_mut().unwrap().specialists[0].title = "Invoices".into();
    f.save_team(a);
    assert_eq!(
        prior
            .members
            .iter()
            .find(|m| m.role_id == "payment")
            .unwrap()
            .title,
        "Payment"
    );
    let mut b = read("second");
    assert_eq!(b.team.as_ref().unwrap().specialists[0].title, "Invoices");
    b.team.as_mut().unwrap().specialist_links = Some(BTreeMap::new());
    b.team.as_mut().unwrap().specialists[0].title = "Local only".into();
    f.save_team(b);
    assert_eq!(read("team").team.unwrap().specialists[0].title, "Invoices");
}

#[test]
fn ux_audit_stale_new_link() {
    let f = fixture(&[]);
    let a = f.save_team(team_template());
    let key = a.team.as_ref().unwrap().specialist_key(&a, "payment");
    let draft = |id: &str| {
        let mut t = team_template();
        t.id = id.into();
        t.team.as_mut().unwrap().specialist_links =
            Some(BTreeMap::from([("payment".into(), key.clone())]));
        t
    };
    let mut b = f.save_team(draft("second"));
    let c = draft("third");
    b.team.as_mut().unwrap().specialist_links = Some(BTreeMap::new());
    f.save_team(b);

    let read = || f.core.saved_template("team").unwrap().unwrap();
    let mut a = read();
    a.team.as_mut().unwrap().specialists[0].send_back_limit = 1;
    let mut a = f.save_team(a);
    assert_eq!(a.team.as_ref().unwrap().specialist_key(&a, "payment"), key);
    a.team.as_mut().unwrap().specialists[0].prompt = "Updated role".into();
    let a = f.save_team(a);
    assert_ne!(a.team.as_ref().unwrap().specialist_key(&a, "payment"), key);
    assert_eq!(read().team.unwrap().specialists[0].prompt, "Updated role");
    let error = f.core.save_workflow_template(c).unwrap_err();
    assert!(error.message.contains("shared specialist changed"));
    assert_eq!(read(), a);
    assert!(f.core.saved_template("third").unwrap().is_none());
}

#[test]
fn first_link_reads_directory_fields_even_when_the_picker_used_a_custom_step() {
    for (source, delivery) in [("aaa", "zzz"), ("zzz", "aaa")] {
        let f = fixture(&[]);
        let mut a = team_template();
        a.id = source.into();
        let team = a.team.as_mut().unwrap();
        team.specialists[0].title = "Billing".into();
        team.specialists[0].prompt = "Check invoices".into();
        team.specialists[0]
            .options
            .insert("model".into(), "fast".into());
        team.specialist_aliases = Some(BTreeMap::from([("payment".into(), "Auditor".into())]));
        team.specialist_types = Some(BTreeMap::from([("payment".into(), "Finance".into())]));
        let a = f.save_team(a);
        let key = a.team.as_ref().unwrap().specialist_key(&a, "payment");

        let mut b = custom_template();
        b.id = delivery.into();
        b.team.as_mut().unwrap().specialist_links =
            Some(BTreeMap::from([("draft".into(), key.clone())]));
        let b = f.save_team(b);
        assert_eq!(b.steps[0].title, "Billing");
        assert!(b.team.as_ref().unwrap().specialist_types.is_none());
        let read = |id| f.core.saved_template(id).unwrap().unwrap();
        let owner = read(source);

        let mut c = team_template();
        let team = c.team.as_mut().unwrap();
        team.specialists[0].id = "local".into();
        team.specialists[0].send_back_limit = 1;
        team.specialist_links = Some(BTreeMap::from([(
            "local".into(),
            b.team.as_ref().unwrap().specialist_key(&b, "draft"),
        )]));
        let mut c = f.save_team(c);
        assert_eq!(read(source), owner);
        assert_eq!(read(delivery), b);
        let team = c.team.as_mut().unwrap();
        assert_eq!(team.specialists[0].prompt, "Check invoices");
        assert_eq!(team.specialists[0].options["model"], "fast");
        assert_eq!(team.specialists[0].send_back_limit, 1);
        assert_eq!(
            team.specialist_aliases.as_ref().unwrap()["local"],
            "Auditor"
        );
        assert_eq!(team.specialist_types.as_ref().unwrap()["local"], "Finance");

        team.specialist_aliases = Some(BTreeMap::new());
        team.specialist_types = Some(BTreeMap::new());
        let c = f.save_team(c);
        let fresh = c.team.as_ref().unwrap().specialist_key(&c, "local");
        assert_ne!(fresh, key);
        let owner = read(source).team.unwrap();
        assert!(owner.specialist_aliases.unwrap().is_empty());
        assert!(owner.specialist_types.unwrap().is_empty());
        assert_eq!(owner.specialist_links.unwrap()["payment"], fresh);
        let b = read(delivery);
        assert_eq!(b.team.as_ref().unwrap().specialist_key(&b, "draft"), fresh);
    }
}

#[test]
fn an_interrupted_shared_save_finishes_before_the_next_read() {
    let f = fixture(&[]);
    let mut a = team_template();
    a.updated_at = 42;
    let mut b = a.clone();
    b.id = "peer".into();
    store::save(
        &f.core.home,
        "template-updates",
        "pending",
        &[a.clone(), b.clone()],
    )
    .unwrap();
    store::save_template(&f.core.home, &a).unwrap();
    assert_eq!(f.core.saved_template("peer").unwrap(), Some(b));
    assert_eq!(f.core.workflow_templates().unwrap().templates.len(), 2);
}

#[tokio::test]
async fn custom_team_uses_its_graph_and_keeps_the_team_launch_and_decision_guards() {
    let f = fixture(&[("Draft", &[Some("first"), Some("revised")])]);
    let mut template = team_template();
    template.team.as_mut().unwrap().custom = Some(true);
    assert!(f.core.save_workflow_template(template.clone()).is_err());
    let mut draft = role("draft", "Draft", Some(AGENT));
    draft.next.push("gate".into());
    let mut gate = role("gate", "Gate", None);
    gate.send_back.push("draft".into());
    template.steps = vec![draft, gate];
    template.start = vec!["draft".into()];
    let mut cyclic = template.clone();
    cyclic.steps[1].next.push("draft".into());
    assert!(f.core.save_workflow_template(cyclic).is_err());
    let saved = f.save_team(template);
    let mut legacy = team_template();
    legacy.updated_at = saved.updated_at;
    assert!(f.core.save_workflow_template(legacy).is_err());
    let preview = f.preview(&saved, Mode::Custom).await.unwrap();
    assert_eq!(preview.members.len(), 2);
    assert!(preview.members.iter().all(|m| !m.conditional));
    assert!(preview.members[1].agent_id.is_none());
    assert!(
        f.preview(&saved, Mode::Analysis)
            .await
            .unwrap()
            .members
            .iter()
            .all(|m| m.role_id != "draft")
    );
    assert!(
        f.launch_with(&saved, Mode::Custom, |start, _| start.preview.clear())
            .await
            .is_err()
    );
    let run = f
        .launch_with(&saved, Mode::Custom, |_, _| {})
        .await
        .unwrap();
    assert_eq!(ids(&run), ["draft", "gate"]);
    let waiting = |r: &WorkflowRun| r.steps[1].status == WorkflowStepStatus::AwaitingDecision;
    let first = f.wait(&run.id, waiting).await;
    assert!(f.received("Draft")[0].contains(TASK));
    assert!(!f.received("Draft")[0].contains("arco-plan"));
    let decide = |version, decision| {
        f.core.decide_workflow(WorkflowDecideParams {
            run_id: run.id.clone(),
            step_id: "gate".into(),
            decision,
            note: Some("Revise it".into()),
            run_version: Some(version),
        })
    };
    decide(first.updated_at, WorkflowDecision::SendBack).unwrap();
    let second = f.wait(&run.id, waiting).await;
    assert!(f.received("Draft")[1].contains("Revise it"));
    assert!(decide(first.updated_at, WorkflowDecision::Approve).is_err());
    decide(second.updated_at, WorkflowDecision::Approve).unwrap();
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert_eq!(f.script.lock().unwrap().sessions, 1);
    let mut removed = saved;
    removed.team.as_mut().unwrap().custom = Some(false);
    removed.steps.clear();
    removed.start.clear();
    let removed = f.save_team(removed);
    assert!(f.preview(&removed, Mode::Custom).await.is_err());
    assert!(f.preview(&removed, Mode::Analysis).await.is_ok());
}

#[tokio::test]
async fn analysis_selects_specialists_in_roster_order_and_synthesis_joins_once() {
    let coordinator = plan("Looking at the ledger first.", &["tests", "payment"]);
    let f = fixture(&[
        ("Coordinator", &[Some(&coordinator)]),
        ("Payment", &[Some("The retry ran twice")]),
        ("Tests", &[Some("No test covers retries")]),
        ("Synthesis", &[Some("Retry without idempotency key")]),
    ]);
    let saved = f.save_team(team_template());
    let run = f
        .launch_with(&saved, Mode::Analysis, |start, _| {
            start.supplements = BTreeMap::from([("tests".into(), "Mention flaky suites".into())]);
        })
        .await
        .unwrap();
    // Before the plan the graph holds only the coordinator.
    assert_eq!(ids(&run), ["coordinator"]);
    let done = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    let team = done.team.as_ref().unwrap();
    assert_eq!(
        team.selection.as_deref(),
        Some(&["payment".into(), "tests".into()][..])
    );
    assert_eq!(team.result_step.as_deref(), Some("synthesis"));
    assert_eq!(ids(&done), ["coordinator", "payment", "tests", "synthesis"]);
    // A specialist gets its brief and the task, never the planner's text or a sibling's note.
    let payment = &f.received("Payment")[0];
    assert!(payment.contains("Brief of Payment") && payment.contains(TASK));
    assert!(!payment.contains("ledger") && !payment.contains("arco-plan"));
    assert!(!payment.contains("flaky"));
    assert!(f.received("Tests")[0].contains("Mention flaky suites"));
    // An unselected specialist and implementation roles never start.
    for idle in ["Docs", "Author", "Verify", "Review"] {
        assert!(f.received(idle).is_empty(), "{idle}");
    }
    let synthesis = &f.received("Synthesis")[0];
    assert!(synthesis.contains("The retry ran twice") && synthesis.contains("No test covers"));
    assert!(synthesis.contains("written by an agent") && synthesis.contains(TASK));
    assert!(!synthesis.contains("ledger"));
    let script = f.script.lock().unwrap();
    assert_eq!(script.sessions, 4);
    // Arco's child tools are off for every role.
    assert!(script.started_with.iter().all(|options| {
        options
            .get(arco_proto::CHILD_SESSIONS_OPTION)
            .map(String::as_str)
            == Some("disabled")
    }));
}

#[tokio::test]
async fn an_analysis_with_no_specialist_ends_on_the_direct_answer() {
    let answer = plan("Refunds were issued twice by support.", &[]);
    let f = fixture(&[("Coordinator", &[Some(&answer)])]);
    let run = f.launch(Mode::Analysis).await;
    let done = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    let team = done.team.as_ref().unwrap();
    assert_eq!(team.result_step.as_deref(), Some("coordinator"));
    assert_eq!(ids(&done), ["coordinator"]);
    assert_eq!(f.script.lock().unwrap().sessions, 1);
    let first = &f.received("Coordinator")[0];
    assert!(first.contains("payment: Payment") && first.contains("arco-plan"));
}

#[tokio::test]
async fn synthesis_receives_complete_utf8_and_a_label_only_for_cut_reports() {
    let selected = plan("", &["payment", "tests"]);
    let prefix = "证".repeat(1365); // 4095 bytes, with room for one ASCII byte.
    let exact = format!("{prefix}!");
    let longer = format!("{prefix}据末尾");
    let f = fixture(&[
        ("Coordinator", &[Some(&selected)]),
        ("Payment", &[Some(&exact)]),
        ("Tests", &[Some(&longer)]),
        ("Synthesis", &[Some("summary")]),
    ]);
    let run = f.launch(Mode::Analysis).await;
    let done = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert_eq!(done.team.unwrap().truncated, ["tests"]);
    let message = &f.received("Synthesis")[0];
    assert!(message.contains(&exact));
    assert!(message.contains(&longer));
    assert!(!message.contains("incomplete report"));
}

#[tokio::test]
async fn synthesis_keeps_utf8_report_ends_and_short_reports_under_a_shared_budget() {
    let selected = plan("", &["payment", "tests", "docs"]);
    let first = format!("START_A{}END_A", "说明".repeat(60000));
    let second = format!("START_B{}END_B", "审查".repeat(35000));
    let short = "结论".repeat(1600);
    let f = fixture(&[
        ("Coordinator", &[Some(&selected)]),
        ("Payment", &[Some(&first)]),
        ("Tests", &[Some(&second)]),
        ("Docs", &[Some(&short)]),
        ("Synthesis", &[Some("ok")]),
    ]);
    let run = f.launch(Mode::Analysis).await;
    let done = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    let msg = &f.received("Synthesis")[0];
    for marker in [
        "START_A",
        "END_A",
        "START_B",
        "END_B",
        short.as_str(),
        "middle omitted",
    ] {
        assert!(msg.contains(marker));
    }
    assert!(msg.len() <= reports::BUDGET + 4096);
    assert!(state(&done, "payment").result.as_ref().unwrap().len() <= 4096);
}

#[tokio::test]
async fn a_custom_handoff_reads_the_full_report_after_reopening_the_run() {
    let body = format!(
        "{}MIDDLE EVIDENCE{}FINAL",
        "前".repeat(9000),
        "后".repeat(9000)
    );
    let f = fixture(&[("Draft", &[Some(&body)]), ("Next", &[Some("ok")])]);
    let mut t = custom_template();
    t.start = vec!["draft".into(), "gate".into()];
    t.steps[0].next.push("next".into());
    let mut gate = role("gate", "Gate", None);
    gate.next.push("next".into());
    t.steps.extend([gate, role("next", "Next", Some(AGENT))]);
    let saved = f.save_team(t);
    let run = f
        .launch_with(&saved, Mode::Custom, |_, _| {})
        .await
        .unwrap();
    let waiting = f
        .wait(&run.id, |r| {
            state(r, "draft").status == WorkflowStepStatus::Done
        })
        .await;
    let mut book = f.core.workflows.book.lock().unwrap();
    book.runs.remove(&run.id);
    drop(book);
    f.core
        .decide_workflow(WorkflowDecideParams {
            run_id: run.id.clone(),
            step_id: "gate".into(),
            decision: WorkflowDecision::Approve,
            note: None,
            run_version: Some(waiting.updated_at),
        })
        .unwrap();
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert!(f.received("Next")[0].contains(&body));
}

#[tokio::test]
async fn a_bad_plan_pauses_with_a_persisted_correction_that_continue_sends() {
    let bad = plan("Thinking.", &["payment", "payment"]);
    let good = plan("Now with one.", &["payment"]);
    let f = fixture(&[
        ("Coordinator", &[Some(&bad), Some(&good)]),
        ("Payment", &[Some("found it")]),
        ("Synthesis", &[Some("summary")]),
    ]);
    let run = f.launch(Mode::Analysis).await;
    let paused = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    assert_eq!(paused.attention[0].remedy, WorkflowRemedy::Continue);
    assert_eq!(ids(&paused), ["coordinator"]);
    let correction = state(&paused, "coordinator")
        .pending_message
        .clone()
        .unwrap();
    assert!(
        correction.contains("Correction from Arco") && correction.contains("payment, tests, docs")
    );
    // Neither a decision nor an approval can replace the plan.
    let decide = |decision| WorkflowDecideParams {
        run_id: run.id.clone(),
        step_id: "coordinator".into(),
        decision,
        note: None,
        run_version: Some(f.core.workflow_run(&run.id).unwrap().updated_at),
    };
    assert!(
        f.core
            .decide_workflow(decide(WorkflowDecision::Approve))
            .is_err()
    );
    // It survives a reload from disk.
    f.core.workflows.book.lock().unwrap().runs.clear();
    let reread = f.core.workflow_run(&run.id).unwrap();
    assert_eq!(
        state(&reread, "coordinator").pending_message.as_ref(),
        Some(&correction)
    );
    f.core
        .resume_workflow_step(WorkflowStepParams {
            run_id: run.id.clone(),
            step_id: "coordinator".into(),
            not_delivered: None,
            run_version: Some(reread.updated_at),
        })
        .unwrap();
    let done = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert_eq!(f.received("Coordinator")[1], correction);
    assert_eq!(ids(&done), ["coordinator", "payment", "synthesis"]);
}

#[tokio::test]
async fn implementation_always_runs_author_verification_review_and_acceptance() {
    let f = fixture(&[
        ("Coordinator", &[Some(&plan("No specialist needed.", &[]))]),
        ("Author", &[Some("Added an idempotency key")]),
        ("Verify", &[Some("cargo test: 12 passed; no load test")]),
        ("Review", &[Some(&verdict(true, &[]))]),
    ]);
    let run = f.launch(Mode::Implementation).await;
    let waiting = f.wait(&run.id, accepting).await;
    assert_eq!(
        ids(&waiting),
        ["coordinator", "author", "verify", "review", "accept"]
    );
    let author = &f.received("Author")[0];
    assert!(author.contains(TASK) && author.contains("Do not commit"));
    assert!(!author.contains("No specialist needed"));
    let verify = &f.received("Verify")[0];
    assert!(
        verify.contains("Added an idempotency key") && verify.contains("commands you attempted")
    );
    let review = &f.received("Review")[0];
    assert!(review.contains("Added an idempotency key") && review.contains("12 passed"));
    assert!(review.contains(TASK) && review.contains("blocked"));
    assert!(f.received("Synthesis").is_empty());
    {
        // With every manual send-back used, one more is refused and the work can still be approved.
        let mut run = waiting.clone();
        let limit = super::super::engine::step_of(&run, "accept").send_back_limit;
        run.steps
            .iter_mut()
            .find(|s| s.step_id == "accept")
            .unwrap()
            .send_back_used = limit;
        let version = Some(run.updated_at);
        let mut m = Machine::new(&mut run, Lang::En);
        let back = WorkflowDecision::SendBack;
        assert!(
            m.decide("accept", back.clone(), Some("again"), version)
                .is_err()
        );
        // A reason is required too.
        assert!(m.decide("accept", back, Some("  "), version).is_err());
        assert!(m.run.team.as_ref().unwrap().send_back_notes.is_empty());
        assert!(m.effects.is_empty() && m.run.attention.is_empty());
        m.decide("accept", WorkflowDecision::AcceptReport, None, version)
            .unwrap();
        assert_eq!(state(m.run, "accept").status, WorkflowStepStatus::Done);
    }
    f.core
        .decide_workflow(WorkflowDecideParams {
            run_id: run.id.clone(),
            step_id: "accept".into(),
            decision: WorkflowDecision::AcceptReport,
            note: None,
            run_version: Some(f.core.workflow_run(&run.id).unwrap().updated_at),
        })
        .unwrap();
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    // Four sessions: the acceptance is a human step and nothing commits.
    assert_eq!(f.script.lock().unwrap().sessions, 4);
}

#[tokio::test]
async fn revisions_reuse_the_author_and_automatic_send_backs_count_across_the_run() {
    let f = fixture(&[
        ("Coordinator", &[Some(&plan("", &["payment"]))]),
        ("Payment", &[Some("Retries lack a key")]),
        ("Author", &[Some("v1"), Some("v2"), Some("v3")]),
        ("Verify", &[Some("c1"), Some("c2"), Some("c3")]),
        (
            "Review",
            &[
                Some(&verdict(false, &[("author", "Handle the timeout")])),
                Some(&verdict(true, &[])),
                Some(&verdict(true, &[])),
            ],
        ),
    ]);
    let run = f.launch(Mode::Implementation).await;
    let first = f.wait(&run.id, accepting).await;
    assert_eq!(state(&first, "review").send_back_used, 1);
    let author = f.received("Author");
    assert!(author[1].contains("Handle the timeout"));
    assert!(author[0].contains("Retries lack a key"));
    assert!(f.received("Review")[1].contains("Recheck each earlier finding"));
    // Revision went to the same author session and ran verification again.
    assert_eq!(f.received("Verify").len(), 2);
    let author_thread = state(&first, "author").thread_id.clone();
    let shown = f.core.workflow_run(&run.id).unwrap().updated_at;
    let approve = |run_version| WorkflowDecideParams {
        run_id: run.id.clone(),
        step_id: "accept".into(),
        decision: WorkflowDecision::AcceptReport,
        note: None,
        run_version,
    };
    // A team decision names the run it was made on.
    assert!(f.core.decide_workflow(approve(None)).is_err());
    f.core
        .decide_workflow(WorkflowDecideParams {
            run_id: run.id.clone(),
            step_id: "accept".into(),
            decision: WorkflowDecision::SendBack,
            note: Some("Rename the key".into()),
            run_version: Some(shown),
        })
        .unwrap();
    let second = f
        .wait(&run.id, |r| {
            accepting(r)
                && state(r, "accept").send_back_used == 1
                && f.received("Review").len() == 3
        })
        .await;
    assert!(f.received("Author")[2].contains("Rename the key"));
    assert_eq!(state(&second, "author").thread_id, author_thread);
    // Another window's approval of the first round arrives late: it settles nothing.
    assert!(f.core.decide_workflow(approve(Some(shown))).is_err());
    assert!(accepting(&f.core.workflow_run(&run.id).unwrap()));
    // Both reasons stay readable after the author has taken them, with their source.
    let notes = &second.team.as_ref().unwrap().send_back_notes;
    let summary: Vec<_> = notes
        .iter()
        .map(|n| {
            (
                n.from_step.as_str(),
                n.to_step.as_str(),
                n.round,
                n.manual,
                n.comments.clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                "review",
                "author",
                1,
                false,
                vec!["Handle the timeout".to_owned()]
            ),
            (
                "accept",
                "author",
                1,
                true,
                vec!["Rename the key".to_owned()]
            ),
        ]
    );
    assert!(state(&second, "author").feedback.is_empty());
    // A manual send-back neither uses nor resets the automatic ones.
    assert_eq!(state(&second, "review").send_back_used, 1);
    assert_eq!(f.script.lock().unwrap().sessions, 5);
}

#[tokio::test]
async fn a_blocked_review_reruns_verification_without_touching_the_author() {
    let blocked =
        "Cannot reach CI.\n```arco-review\n{\"pass\": false, \"blocked\": \"CI is down\"}\n```";
    let f = fixture(&[
        ("Coordinator", &[Some(&plan("", &[]))]),
        ("Author", &[Some("v1")]),
        ("Verify", &[Some("c1"), Some("c2")]),
        ("Review", &[Some(blocked), Some(&verdict(true, &[]))]),
    ]);
    let run = f.launch(Mode::Implementation).await;
    let paused = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    assert_eq!(paused.attention[0].step_id, "review");
    assert_eq!(paused.attention[0].remedy, WorkflowRemedy::Continue);
    assert!(paused.attention[0].reason.contains("CI is down"));
    assert_eq!(
        paused.team.as_ref().unwrap().blocked.as_deref(),
        Some("CI is down")
    );
    f.core
        .resume_workflow_step(WorkflowStepParams {
            run_id: run.id.clone(),
            step_id: "review".into(),
            not_delivered: None,
            run_version: Some(paused.updated_at),
        })
        .unwrap();
    let after = f.wait(&run.id, accepting).await;
    assert_eq!(f.received("Author").len(), 1);
    assert_eq!(f.received("Verify").len(), 2);
    assert_eq!(state(&after, "review").send_back_used, 0);
    assert!(after.team.as_ref().unwrap().blocked.is_none());
}

#[tokio::test]
async fn a_start_needs_the_exact_preview_and_every_confirmation() {
    let f = fixture(&[]);
    let saved = f.save_team(team_template());
    let preview = f.preview(&saved, Mode::Implementation).await.unwrap();
    // Fake agents tell nothing about their access, so every agent role needs confirmation.
    let roles: Vec<_> = preview.members.iter().map(|m| m.role_id.as_str()).collect();
    assert_eq!(
        roles,
        [
            "coordinator",
            "payment",
            "tests",
            "docs",
            "author",
            "verify",
            "review",
            "accept"
        ]
    );
    for member in &preview.members {
        let agent = member.agent_id.is_some();
        assert_eq!(member.needs_confirmation, agent, "{}", member.role_id);
        if agent {
            assert_eq!(member.access, arco_proto::rpc::WorkflowAccess::Unknown);
        }
    }
    let analysis = f.preview(&saved, Mode::Analysis).await.unwrap();
    assert!(
        analysis
            .members
            .iter()
            .any(|m| m.role_id == "synthesis" && m.conditional)
    );
    assert!(!analysis.members.iter().any(|m| m.role_id == "author"));
    assert_ne!(analysis.token, preview.token);
    // Missing, partial and stale confirmation.
    let none = f.launch_with(&saved, Mode::Implementation, |s, _| s.acknowledged.clear());
    assert!(none.await.is_err());
    let partial = f.launch_with(&saved, Mode::Implementation, |s, _| {
        s.acknowledged.pop();
    });
    assert!(partial.await.is_err());
    let stale = f.launch_with(&saved, Mode::Implementation, |s, _| {
        s.preview = analysis.token.clone()
    });
    assert!(stale.await.is_err());
    let blank = f.launch_with(&saved, Mode::Implementation, |s, _| s.task = "  ".into());
    assert!(blank.await.is_err());
    let unknown = f.launch_with(&saved, Mode::Implementation, |s, _| {
        s.supplements.insert("nobody".into(), "x".into());
    });
    assert!(unknown.await.is_err());
    let human = f.launch_with(&saved, Mode::Implementation, |s, _| {
        s.supplements.insert("accept".into(), "x".into());
    });
    assert!(human.await.is_err());
    // A model must be one the role's agent offers, for a role in this launch.
    for (role, model) in [("nobody", "m"), ("coordinator", "fast"), ("author", "fast")] {
        let params = WorkflowTeamPreviewParams {
            specialist_id: None,
            policy: None,
            template_id: saved.id.clone(),
            template_updated_at: saved.updated_at,
            cwd: f.cwd(),
            mode: Mode::Analysis,
            models: BTreeMap::from([(role.into(), model.into())]),
        };
        assert!(f.core.preview_team(params).await.is_err(), "{role}");
    }
    let isolate = f.core.start_workflow(WorkflowStartParams {
        template_id: saved.id.clone(),
        template_updated_at: Some(saved.updated_at),
        cwd: f.cwd(),
        task: Some(WorkflowTask::Team {
            team: WorkflowTeamStart {
                include_origin_context: None,
                specialist_id: None,
                origin_thread_id: None,
                confirm_execution: None,
                policy: None,
                mode: Mode::Implementation,
                task: TASK.into(),
                models: BTreeMap::new(),
                supplements: BTreeMap::new(),
                preview: preview.token.clone(),
                acknowledged: Vec::new(),
            },
        }),
        isolate_parallel: Some(true),
    });
    assert!(isolate.await.is_err());
    // A plain start cannot run a team, and a stale revision is refused.
    let plain = f.core.start_workflow(WorkflowStartParams {
        template_id: saved.id.clone(),
        template_updated_at: Some(saved.updated_at),
        cwd: f.cwd(),
        task: Some(WorkflowTask::Shared(TASK.into())),
        isolate_parallel: None,
    });
    assert!(plain.await.is_err());
    let mut edited = saved.clone();
    edited.name = "Renamed".into();
    let resaved = f.save_team(edited);
    assert!(f.preview(&saved, Mode::Analysis).await.is_err());
    // Independent launches of one team are separate runs with their own sessions.
    let first = f
        .launch_with(&resaved, Mode::Implementation, |_, _| {})
        .await
        .unwrap();
    let second = f
        .launch_with(&resaved, Mode::Analysis, |_, _| {})
        .await
        .unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(first.team.as_ref().unwrap().mode, Mode::Implementation);
    assert_eq!(second.team.as_ref().unwrap().mode, Mode::Analysis);
}

#[tokio::test]
async fn saving_keeps_teams_and_graphs_apart_and_rejects_invalid_rosters() {
    let f = fixture(&[]);
    let saved = f.save_team(team_template());
    // An older client that drops `team` cannot overwrite it with a graph.
    let mut legacy = saved.clone();
    legacy.team = None;
    legacy.steps = vec![agent("a", "A", &[])];
    assert!(f.core.save_workflow_template(legacy).is_err());
    let plain = f.core.save_workflow_template(build_and_ship()).unwrap();
    let mut promoted = plain.clone();
    promoted.steps.clear();
    promoted.team = team_template().team;
    assert!(f.core.save_workflow_template(promoted).is_err());
    let bad = |change: fn(&mut WorkflowTemplate)| {
        let mut template = team_template();
        template.id = "other".into();
        change(&mut template);
        f.core.save_workflow_template(template).is_err()
    };
    assert!(bad(|t| t.steps.push(agent("x", "X", &[]))));
    assert!(bad(
        |t| t.team.as_mut().unwrap().specialists[1].id = "payment".into()
    ));
    assert!(bad(
        |t| t.team.as_mut().unwrap().specialists[1].id = "author".into()
    ));
    assert!(bad(|t| t.team.as_mut().unwrap().specialists.clear()));
    assert!(bad(|t| {
        let team = t.team.as_mut().unwrap();
        let more = team.specialists[0].clone();
        for n in 0..4 {
            team.specialists.push(WorkflowStep {
                id: format!("s{n}"),
                ..more.clone()
            });
        }
    }));
    assert!(bad(|t| {
        let options = &mut t.team.as_mut().unwrap().specialists[0].options;
        options.insert(arco_proto::CHILD_SESSIONS_OPTION.into(), "enabled".into());
    }));
    assert!(bad(
        |t| t.team.as_mut().unwrap().author.next = vec!["verify".into()]
    ));
    assert!(bad(
        |t| t.team.as_mut().unwrap().synthesis.agent_id = Some(AGENT.into())
    ));
    assert!(bad(|t| t.team.as_mut().unwrap().specialists[0]
        .prompt
        .clear()));
    assert!(bad(
        |t| t.team.as_mut().unwrap().coordinator.id = "lead".into()
    ));
    // An ordinary template and run keep their JSON, without a team.
    let json = serde_json::to_value(&plain).unwrap();
    assert!(json.get("team").is_none());
    let mut other = build_and_ship();
    other.id = "plain-run".into();
    let run = f.start(other).await;
    assert!(serde_json::to_value(&run).unwrap().get("team").is_none());
}

#[test]
fn a_team_start_is_its_own_object_that_rejects_unknown_fields() {
    let start = r#"{"team":{"mode":"analysis","task":"t","preview":"p","acknowledged":["a"]}}"#;
    assert!(matches!(
        serde_json::from_str::<WorkflowTask>(start).unwrap(),
        WorkflowTask::Team { .. }
    ));
    let extra = r#"{"team":{"mode":"analysis","task":"t","preview":"p","isolate":true}}"#;
    assert!(serde_json::from_str::<WorkflowTask>(extra).is_err());
    let bad_mode = r#"{"team":{"mode":"ship","task":"t","preview":"p"}}"#;
    assert!(serde_json::from_str::<WorkflowTask>(bad_mode).is_err());
    let step: WorkflowStepParams = serde_json::from_str(r#"{"runId":"r","stepId":"s"}"#).unwrap();
    assert_eq!(step.not_delivered, None);
}

/// A run whose coordinator keeps working, for state-machine tests of recovery.
async fn running_team(f: &Fixture, mode: Mode) -> WorkflowRun {
    let run = f.launch(mode).await;
    f.wait(&run.id, |r| {
        state(r, "coordinator").status == WorkflowStepStatus::Running
    })
    .await
}

#[tokio::test]
async fn magpie_explicit_mode_change_survives_restart_without_rewriting_the_preview() {
    let f = fixture(&[("Coordinator", &[None])]);
    let mut run = running_team(&f, Mode::Analysis).await;
    let member = &mut run.team.as_mut().unwrap().members[0];
    member.agent_id = Some("magpie".into());
    member.options.insert("mode".into(), "full-access".into());
    member.magpie_full_access = Some(false);
    let mut machine = Machine::new(&mut run, Lang::En);
    assert!(machine.settings_confirmed(
        "coordinator",
        &[("mode".into(), "full-access".into())],
        true
    ));
    let mut restored: WorkflowRun =
        serde_json::from_value(serde_json::to_value(&run).unwrap()).unwrap();
    assert_eq!(
        restored.team.as_ref().unwrap().members[0].magpie_full_access,
        Some(false)
    );
    restored.steps[0].status = WorkflowStepStatus::Queued;
    restored.steps[0].pending_message = Some("retry".into());
    let mut machine = Machine::new(&mut restored, Lang::En);
    machine.restore();
    machine
        .resume("coordinator", true, Some(machine.run.updated_at))
        .unwrap();
    assert!(
        matches!(&machine.effects[..], [Effect::Send { guard: Some(guard), .. }] if guard.magpie_full_access)
    );
}

#[tokio::test]
async fn unknown_delivery_after_a_restart_needs_not_delivered_and_resends_the_same_text() {
    let f = fixture(&[("Coordinator", &[None])]);
    let live = running_team(&f, Mode::Analysis).await;
    // A crash after a write, before its delivery was recorded.
    let mut run = live.clone();
    {
        let s = run
            .steps
            .iter_mut()
            .find(|s| s.step_id == "coordinator")
            .unwrap();
        s.status = WorkflowStepStatus::Queued;
        s.pending_message = Some("[Workflow] exact feedback".into());
    }
    let mut m = Machine::new(&mut run, Lang::En);
    m.restore();
    assert_eq!(
        m.run.team.as_ref().unwrap().unknown_delivery,
        ["coordinator"]
    );
    assert!(m.resume("coordinator", false, None).is_err());
    // A confirmation must name the run as the user checked it: none, or an older one, is refused.
    assert!(m.resume("coordinator", true, None).is_err());
    assert!(
        m.resume("coordinator", true, Some(m.run.updated_at - 1))
            .is_err()
    );
    assert!(m.effects.is_empty());
    m.resume("coordinator", true, Some(m.run.updated_at))
        .unwrap();
    assert!(
        matches!(&m.effects[..], [Effect::Send { text, guard: Some(_), .. }]
        if text == "[Workflow] exact feedback")
    );

    // A message still queued in the session at restart is unknown too.
    let mut run = live.clone();
    {
        let s = run
            .steps
            .iter_mut()
            .find(|s| s.step_id == "coordinator")
            .unwrap();
        s.pending_message = Some("queued text".into());
    }
    run.team.as_mut().unwrap().queued = vec!["coordinator".into()];
    let mut m = Machine::new(&mut run, Lang::En);
    m.restore();
    assert!(m.resume("coordinator", false, None).is_err());

    // A start interrupted before its session was linked is retried with its text only on request.
    let mut run = live.clone();
    {
        let s = run
            .steps
            .iter_mut()
            .find(|s| s.step_id == "coordinator")
            .unwrap();
        s.status = WorkflowStepStatus::Queued;
        s.thread_id = None;
        s.pending_message = Some("first message".into());
    }
    let mut m = Machine::new(&mut run, Lang::En);
    m.restore();
    assert!(m.resume("coordinator", false, None).is_err());
    m.resume("coordinator", true, Some(m.run.updated_at))
        .unwrap();
    assert!(
        matches!(&m.effects[..], [Effect::Start { text, options, .. }]
        if text == "first message"
            && options.get(arco_proto::CHILD_SESSIONS_OPTION).map(String::as_str) == Some("disabled"))
    );

    // A delivered turn interrupted by a restart continues without that requirement.
    let mut run = live;
    let mut m = Machine::new(&mut run, Lang::En);
    m.restore();
    assert!(m.run.team.as_ref().unwrap().unknown_delivery.is_empty());
    m.resume("coordinator", false, Some(m.run.updated_at))
        .unwrap();
}

#[tokio::test]
async fn an_expired_login_never_replays_a_write() {
    let bad = plan("", &["nobody"]);
    let f = fixture(&[("Coordinator", &[Some(&bad), Some(&plan("ok", &[]))])]);
    let run = f.launch(Mode::Analysis).await;
    f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    let writes = {
        let mut script = f.script.lock().unwrap();
        script.expire_next = true;
        script.writes
    };
    let params = |not_delivered| WorkflowStepParams {
        run_id: run.id.clone(),
        step_id: "coordinator".into(),
        not_delivered,
        // A confirmation names the run as the user saw it.
        run_version: Some(f.core.workflow_run(&run.id).unwrap().updated_at),
    };
    f.core.resume_workflow_step(params(None)).unwrap();
    let paused = f
        .wait(&run.id, |r| {
            r.team
                .as_ref()
                .is_some_and(|t| !t.unknown_delivery.is_empty())
        })
        .await;
    assert_eq!(f.script.lock().unwrap().writes, writes + 1);
    let correction = state(&paused, "coordinator")
        .pending_message
        .clone()
        .unwrap();
    assert!(correction.contains("Correction from Arco"));
    assert!(f.core.resume_workflow_step(params(None)).is_err());
    // Still signed out: the confirmed retry fails before writing.
    f.core.resume_workflow_step(params(Some(true))).unwrap();
    f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    assert_eq!(f.script.lock().unwrap().writes, writes + 1);
    f.core
        .set_agent_auth(AGENT, arco_proto::AuthState::Ok)
        .await;
    f.core.resume_workflow_step(params(None)).unwrap();
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert_eq!(f.script.lock().unwrap().writes, writes + 2);
    assert_eq!(f.received("Coordinator").last(), Some(&correction));
}

#[tokio::test]
async fn a_start_that_fails_before_its_write_is_retried_without_a_confirmation() {
    let f = fixture(&[("Coordinator", &[Some(&plan("ok", &[]))])]);
    f.script.lock().unwrap().expire_before_write = true;
    let run = f.launch(Mode::Analysis).await;
    let paused = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    // The adapter prepared the prompt and wrote nothing: the outcome is known.
    assert!(paused.team.as_ref().unwrap().unknown_delivery.is_empty());
    assert_eq!(f.script.lock().unwrap().writes, 0);
    assert!(f.received("Coordinator").is_empty());
    f.core
        .set_agent_auth(AGENT, arco_proto::AuthState::Ok)
        .await;
    f.core
        .resume_workflow_step(WorkflowStepParams {
            run_id: run.id.clone(),
            step_id: "coordinator".into(),
            not_delivered: None,
            run_version: Some(paused.updated_at),
        })
        .unwrap();
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert_eq!(f.received("Coordinator").len(), 1);
}

#[tokio::test]
async fn a_start_unsaved_while_its_receipt_is_due_keeps_its_text_as_unknown() {
    use arco_agent_api::SubmissionReply as R;
    let f = fixture(&[("Coordinator", &[None])]);
    let gate = Arc::new(tokio::sync::Notify::new());
    {
        let mut script = f.script.lock().unwrap();
        script.late_receipt = Some(R::Received);
        script.start_gate = Some(gate.clone());
    }
    let run = f.launch(Mode::Analysis).await;
    f.wait(&run.id, |_| f.script.lock().unwrap().sessions == 1)
        .await;
    // The session exists, the agent has not confirmed the task, and the run cannot be saved.
    let teams = f.core.home.workflows_dir(store::TEAM_RUNS).unwrap();
    std::fs::remove_dir_all(&teams).unwrap();
    std::fs::write(&teams, b"not a folder").unwrap();
    gate.notify_one();
    let paused = f
        .wait(&run.id, |r| {
            r.team
                .as_ref()
                .is_some_and(|t| t.unknown_delivery.iter().any(|s| s == "coordinator"))
        })
        .await;
    let coordinator = state(&paused, "coordinator");
    assert!(coordinator.thread_id.is_some(), "the session stays known");
    assert!(
        coordinator
            .pending_message
            .as_deref()
            .is_some_and(|m| m.contains(TASK))
    );
}

#[tokio::test]
async fn a_send_confirmed_after_its_stop_is_delivered_and_not_sent_again() {
    let bad = plan("", &["nobody"]);
    let f = fixture(&[("Coordinator", &[Some(&bad), None])]);
    let run = f.launch(Mode::Analysis).await;
    f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    let gate = Arc::new(tokio::sync::Notify::new());
    let writes = {
        let mut script = f.script.lock().unwrap();
        script.send_gate = Some(gate.clone());
        script.writes
    };
    let mut params = WorkflowStepParams {
        run_id: run.id.clone(),
        step_id: "coordinator".into(),
        not_delivered: None,
        run_version: Some(f.core.workflow_run(&run.id).unwrap().updated_at),
    };
    f.core.resume_workflow_step(params.clone()).unwrap();
    // The correction is written; the session has not returned from the write yet.
    f.wait(&run.id, |_| f.script.lock().unwrap().writes == writes + 1)
        .await;
    params.run_version = Some(f.core.workflow_run(&run.id).unwrap().updated_at);
    let stopped = f.core.stop_workflow_step(params.clone()).unwrap();
    assert!(
        stopped
            .team
            .as_ref()
            .unwrap()
            .unknown_delivery
            .iter()
            .any(|s| s == "coordinator")
    );
    gate.notify_one();
    let delivered = f
        .wait(&run.id, |r| {
            r.team
                .as_ref()
                .is_some_and(|t| t.unknown_delivery.is_empty())
        })
        .await;
    assert!(state(&delivered, "coordinator").pending_message.is_none());
    // Continue needs no confirmation, and the correction is not written a second time.
    params.run_version = Some(delivered.updated_at);
    // Match RPC dispatch: waiting for the stopped driver on this single-thread
    // runtime would prevent its interrupt and job cleanup from completing.
    let core = f.core.clone();
    tokio::task::spawn_blocking(move || core.resume_workflow_step(params))
        .await
        .unwrap()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let corrections = f
        .received("Coordinator")
        .iter()
        .filter(|m| m.contains("Correction from Arco"))
        .count();
    assert_eq!(corrections, 1);
}

#[tokio::test]
async fn a_receipt_after_a_stop_settles_its_own_message_only() {
    use arco_agent_api::SubmissionReply as R;
    let bad = plan("", &["nobody"]);
    let f = fixture(&[("Coordinator", &[Some(&bad), None, None, None])]);
    let run = f.launch(Mode::Analysis).await;
    f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    let key = (run.id.clone(), "coordinator".to_owned());
    let tracked = || {
        f.core
            .workflows
            .book
            .lock()
            .unwrap()
            .deliveries
            .contains_key(&key)
    };
    let has = |list: fn(&WorkflowRunTeam) -> &Vec<String>| {
        move |r: &WorkflowRun| {
            r.team
                .as_ref()
                .is_some_and(|t| list(t).iter().any(|s| s == "coordinator"))
        }
    };
    let queued = has(|t| &t.queued);
    let unknown = has(|t| &t.unknown_delivery);
    let params = |not_delivered: Option<bool>| WorkflowStepParams {
        run_id: run.id.clone(),
        step_id: "coordinator".into(),
        not_delivered,
        run_version: Some(f.core.workflow_run(&run.id).unwrap().updated_at),
    };
    let receipt = |at: usize, reply| f.script.lock().unwrap().receipts[at].send(reply).unwrap();
    let corrections = || {
        let received = f.received("Coordinator");
        received
            .iter()
            .filter(|m| m.contains("Correction from Arco"))
            .count()
    };
    f.script.lock().unwrap().late_receipt = Some(R::Received);

    // The correction is written as ACP agents take it: the reply to the prompt comes later. The
    // step is stopped while it waits, and the stop leaves no active step in the run.
    f.core.resume_workflow_step(params(None)).unwrap();
    f.wait(&run.id, queued).await;
    let stopped = f.core.stop_workflow_step(params(None)).unwrap();
    assert!(unknown(&stopped) && !queued(&stopped));
    assert!(state(&stopped, "coordinator").pending_message.is_some());
    assert!(
        f.core.resume_workflow_step(params(None)).is_err(),
        "unknown until the agent says"
    );
    assert!(tracked(), "a stopped step's receipt is still awaited");
    // The agent confirms it: delivered, so Continue goes on without it and without a confirmation.
    receipt(0, R::Received);
    let settled = f.wait(&run.id, |r| !unknown(r)).await;
    assert!(state(&settled, "coordinator").pending_message.is_none());
    assert_eq!(settled.attention[0].remedy, WorkflowRemedy::Continue);
    assert!(
        settled.attention[0].reason.contains("confirmed"),
        "{}",
        settled.attention[0].reason
    );
    assert!(!tracked(), "a settled receipt leaves no record");
    f.core.resume_workflow_step(params(None)).unwrap();
    f.wait(&run.id, queued).await;
    assert_eq!(corrections(), 1, "the correction is not written again");

    // Stopped again while Continue's message waits, then resent on the user's confirmation.
    // The first message's receipt comes late and settles nothing of the resent one.
    f.core.stop_workflow_step(params(None)).unwrap();
    f.wait(&run.id, unknown).await;
    // This fake ends no turn on an interrupt: the driver lets go of the session after its wait.
    let job = || {
        f.core
            .workflows
            .book
            .lock()
            .unwrap()
            .jobs
            .contains_key(&key)
    };
    f.wait(&run.id, |_| !job()).await;
    assert!(tracked(), "the stopped job's receipt is still awaited");
    f.core.resume_workflow_step(params(Some(true))).unwrap();
    let resent = f.wait(&run.id, queued).await;
    let text = state(&resent, "coordinator").pending_message.clone();
    assert!(text.is_some());
    receipt(1, R::Received);
    tokio::time::sleep(Duration::from_millis(150)).await;
    let still = f.core.workflow_run(&run.id).unwrap();
    assert!(
        queued(&still),
        "an earlier message's receipt settles nothing"
    );
    assert_eq!(state(&still, "coordinator").pending_message, text);
    receipt(2, R::Received);
    let done = f.wait(&run.id, |r| !queued(r)).await;
    assert!(state(&done, "coordinator").pending_message.is_none());
    assert!(!tracked());
    assert_eq!(corrections(), 1);
    f.core.stop_workflow(&run.id).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!tracked(), "a stopped run leaves no record");
}

#[tokio::test]
async fn a_late_receipt_settles_only_its_own_message() {
    use arco_agent_api::SubmissionReply as R;
    let f = fixture(&[("Coordinator", &[None, None, None])]);
    f.script.lock().unwrap().late_receipt = Some(R::Received);
    let waiting = |r: &WorkflowRun| {
        r.team
            .as_ref()
            .is_some_and(|t| t.queued.iter().any(|s| s == "coordinator"))
    };
    // The step waits for the receipt before anything reads it.
    let saved = f.save_team(team_template());
    let refused = f
        .launch_with(&saved, Mode::Analysis, |_, _| {})
        .await
        .unwrap();
    let refused = f.wait(&refused.id, waiting).await;
    let task = state(&refused, "coordinator").pending_message.clone();
    assert!(task.is_some(), "the text stays until the agent confirms it");
    let key = (refused.id.clone(), "coordinator".to_owned());
    let current = f.core.workflows.book.lock().unwrap().deliveries[&key];
    // A receipt of another message, as of an earlier round, changes nothing.
    f.core.take_receipt(&key, current - 1, Some(R::Received));
    let unchanged = f.core.workflow_run(&refused.id).unwrap();
    assert!(waiting(&unchanged));
    assert_eq!(state(&unchanged, "coordinator").pending_message, task);

    // An explicit refusal keeps the text for an ordinary retry.
    let sink = f.script.lock().unwrap().receipts.remove(0);
    sink.send(R::Rejected).unwrap();
    let paused = f
        .wait(&refused.id, is(WorkflowRunStatus::NeedsAttention))
        .await;
    let team = paused.team.as_ref().unwrap();
    assert!(team.queued.is_empty() && team.unknown_delivery.is_empty());
    assert_eq!(state(&paused, "coordinator").pending_message, task);
    assert_eq!(paused.attention[0].remedy, WorkflowRemedy::Continue);

    // An unknown outcome needs the user to check the agent's history.
    let unknown = f
        .launch_with(&saved, Mode::Analysis, |_, _| {})
        .await
        .unwrap();
    f.wait(&unknown.id, waiting).await;
    let sink = f.script.lock().unwrap().receipts.remove(0);
    sink.send(R::Unknown).unwrap();
    let paused = f
        .wait(&unknown.id, |r| {
            r.team
                .as_ref()
                .is_some_and(|t| t.unknown_delivery.iter().any(|s| s == "coordinator"))
        })
        .await;
    assert!(state(&paused, "coordinator").pending_message.is_some());
    let resume = |run: &WorkflowRun| WorkflowStepParams {
        run_id: run.id.clone(),
        step_id: "coordinator".into(),
        not_delivered: None,
        run_version: Some(f.core.workflow_run(&run.id).unwrap().updated_at),
    };
    assert!(f.core.resume_workflow_step(resume(&unknown)).is_err());

    // The session fails while the receipt is still due, and the receipt comes after the pause:
    // the message may have arrived, so a plain Continue is refused and nothing is written again.
    let failed = f
        .launch_with(&saved, Mode::Analysis, |_, _| {})
        .await
        .unwrap();
    f.wait(&failed.id, waiting).await;
    let writes = f.script.lock().unwrap().writes;
    let session = f.script.lock().unwrap().sinks["session-3"].clone();
    session
        .send(SessionEvent::Status(ThreadStatus::Error))
        .unwrap();
    let paused = f
        .wait(&failed.id, |r| {
            r.team
                .as_ref()
                .is_some_and(|t| t.unknown_delivery.iter().any(|s| s == "coordinator"))
        })
        .await;
    assert!(state(&paused, "coordinator").pending_message.is_some());
    let sink = f.script.lock().unwrap().receipts.remove(0);
    sink.send(R::Unknown).unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(f.core.resume_workflow_step(resume(&failed)).is_err());
    assert_eq!(f.script.lock().unwrap().writes, writes);
}

#[tokio::test]
async fn settings_drift_pauses_before_a_write_and_explicit_changes_become_agreed() {
    let f = fixture(&[(
        "Coordinator",
        &[Some(&plan("", &["nobody"])), Some(&plan("ok", &[]))],
    )]);
    let run = f.launch(Mode::Analysis).await;
    let paused = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    // The agreed settings say plan; the session now reports something else.
    let mut agreed = paused.clone();
    agreed.team.as_mut().unwrap().settings.insert(
        "coordinator".into(),
        BTreeMap::from([("mode".into(), "plan".into())]),
    );
    {
        let mut book = f.core.workflows.book.lock().unwrap();
        f.core.commit_run(&mut book, agreed, Vec::new()).unwrap();
    }
    let live: Vec<ConfigOption> = serde_json::from_value(serde_json::json!([
        {"id":"mode","name":"Mode","category":"mode","currentValue":"default","choices":[]}
    ]))
    .unwrap();
    f.script.lock().unwrap().reports = Some(live.clone());
    let writes = f.script.lock().unwrap().writes;
    let mut params = WorkflowStepParams {
        run_id: run.id.clone(),
        step_id: "coordinator".into(),
        not_delivered: None,
        run_version: Some(f.core.workflow_run(&run.id).unwrap().updated_at),
    };
    f.core.resume_workflow_step(params.clone()).unwrap();
    let drifted = f
        .wait(&run.id, |r| {
            r.team.as_ref().is_some_and(|t| !t.drift.is_empty())
        })
        .await;
    let drift = &drifted.team.as_ref().unwrap().drift[0];
    assert_eq!(
        (drift.agreed.as_deref(), drift.current.as_deref()),
        (Some("plan"), Some("default"))
    );
    assert!(drifted.attention[0].reason.contains("plan → default"));
    assert_eq!(f.script.lock().unwrap().writes, writes);
    // The user chooses the setting in the step's session; the roster keeps its snapshot.
    let thread = state(&drifted, "coordinator").thread_id.clone().unwrap();
    f.core.workflow_settings_confirmed(
        &thread,
        &[("mode".to_owned(), "default".to_owned())],
        false,
    );
    let changed = f.core.workflow_run(&run.id).unwrap();
    let team = changed.team.as_ref().unwrap();
    assert_eq!(team.settings["coordinator"]["mode"], "default");
    assert_eq!(team.members, run.team.as_ref().unwrap().members);
    params.run_version = Some(changed.updated_at);
    f.core.resume_workflow_step(params).unwrap();
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert_eq!(f.script.lock().unwrap().writes, writes + 1);
}

#[tokio::test]
async fn a_reattached_session_is_checked_before_the_write() {
    let f = fixture(&[(
        "Coordinator",
        &[Some(&plan("", &["nobody"])), Some(&plan("ok", &[]))],
    )]);
    let run = f.launch(Mode::Analysis).await;
    let paused = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    let mut agreed = paused.clone();
    agreed.team.as_mut().unwrap().settings.insert(
        "coordinator".into(),
        BTreeMap::from([("mode".into(), "plan".into())]),
    );
    {
        let mut book = f.core.workflows.book.lock().unwrap();
        f.core.commit_run(&mut book, agreed, Vec::new()).unwrap();
    }
    // While attached the session planned, as agreed. Arco then let go of it.
    let id = state(&paused, "coordinator").thread_id.clone().unwrap();
    let sink = f.script.lock().unwrap().sinks["session-1"].clone();
    f.script.lock().unwrap().reports = Some(mode_option("plan"));
    sink.send(SessionEvent::Options(mode_option("plan")))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    f.core
        .thread(&id)
        .await
        .unwrap()
        .detach(false)
        .await
        .unwrap();
    // Reopened, it runs with something else; the cached options still say plan.
    f.script.lock().unwrap().reports = Some(mode_option("default"));
    let writes = f.script.lock().unwrap().writes;
    f.core
        .resume_workflow_step(WorkflowStepParams {
            run_id: run.id.clone(),
            step_id: "coordinator".into(),
            not_delivered: None,
            run_version: Some(f.core.workflow_run(&run.id).unwrap().updated_at),
        })
        .unwrap();
    let refused = f
        .wait(&run.id, |r| {
            f.script.lock().unwrap().attaches > 0
                && !r.attention.is_empty()
                && state(r, "coordinator").status == WorkflowStepStatus::NeedsAttention
        })
        .await;
    assert_eq!(
        f.script.lock().unwrap().writes,
        writes,
        "nothing reached the reopened session"
    );
    let reason = &refused.attention[0].reason;
    assert!(reason.contains("plan → default"), "{reason}");
    // The adapter refused after reattaching; the driver's check of the cache found nothing.
    assert!(refused.team.as_ref().unwrap().drift.is_empty());
    assert!(refused.team.as_ref().unwrap().unknown_delivery.is_empty());
    assert!(state(&refused, "coordinator").pending_message.is_some());
}

#[test]
fn the_drift_check_compares_agreed_settings_and_keeps_child_tools_off() {
    let guard = super::super::engine::Guard {
        agent: AGENT.into(),
        account: None,
        magpie_full_access: false,
        settings: BTreeMap::from([
            ("model".into(), "large".into()),
            ("mode".into(), "plan".into()),
        ]),
    };
    let live: Vec<ConfigOption> = serde_json::from_value(serde_json::json!([
        {"id":"model","name":"Model","category":"model","currentValue":"large","choices":[]},
        {"id":"mode","name":"Mode","category":"mode","currentValue":"acceptEdits","choices":[]},
        {"id":"arcoChildSessions","name":"Child sessions","category":"mode","currentValue":"enabled","choices":[]}
    ]))
    .unwrap();
    let found = super::super::driver_drift("step", &guard, &live, false);
    let settings: Vec<_> = found.iter().map(|d| d.setting.as_str()).collect();
    assert_eq!(settings, ["Mode", "Child sessions"]);
    assert!(super::super::driver_drift("step", &guard, &[], false).is_empty());
    // Before a write the live session must report every agreed setting.
    let strict = super::super::driver_drift("step", &guard, &[], true);
    let missing: Vec<_> = strict.iter().map(|d| d.setting.as_str()).collect();
    assert_eq!(missing, ["mode", "model"]);
}

#[tokio::test]
async fn an_approval_chosen_alone_still_binds_the_sandbox_the_write_is_checked_against() {
    let f = fixture_for("codex", &[("Coordinator", &[Some(&plan("ok", &[]))])]);
    let mut template = team_for("codex");
    let team = template.team.as_mut().unwrap();
    team.coordinator.options = BTreeMap::from([("approvalPolicy".into(), "never".into())]);
    let saved = f.save_team(template);
    let preview = f.preview(&saved, Mode::Analysis).await.unwrap();
    let coordinator = preview
        .members
        .iter()
        .find(|m| m.role_id == "coordinator")
        .unwrap();
    // The sandbox is bound as the user confirms it, not left to the catalogue's default.
    assert_eq!(
        coordinator.options.get("permissions").map(String::as_str),
        Some(":read-only")
    );
    assert_eq!(
        coordinator
            .options
            .get("approvalPolicy")
            .map(String::as_str),
        Some("never")
    );
    // The session runs with full access instead: the task is not written.
    let live: Vec<ConfigOption> = serde_json::from_value(serde_json::json!([
        {"id":"permissions","name":"Sandbox","category":"mode","currentValue":":danger-full-access",
         "choices":[{"value":":read-only","name":"Read only"},{"value":":danger-full-access","name":"Full access"}]},
        {"id":"approvalPolicy","name":"Approval","category":"mode","currentValue":"never",
         "choices":[{"value":"on-request","name":"On request"},{"value":"never","name":"Never ask"}]}
    ]))
    .unwrap();
    f.script.lock().unwrap().reports = Some(live);
    let run = f
        .launch_with(&saved, Mode::Analysis, |_, _| {})
        .await
        .unwrap();
    let paused = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    assert!(
        f.received("Coordinator").is_empty(),
        "nothing reached the wider session"
    );
    assert!(
        paused.attention[0].reason.contains("danger-full-access"),
        "{}",
        paused.attention[0].reason
    );
}

#[tokio::test]
async fn launch_model_override_drops_only_dependent_reasoning_and_validates_saved_choices() {
    let f = fixture_for("codex", &[]);
    f.script.lock().unwrap().model_menus = true;
    let mut template = team_for("codex");
    template.team.as_mut().unwrap().coordinator.options = BTreeMap::from([
        ("model".into(), "fast".into()),
        ("thinking_budget".into(), "low".into()),
        ("sandbox".into(), "read-only".into()),
    ]);
    let saved = f.save_team(template);
    let preview = f
        .core
        .preview_team(WorkflowTeamPreviewParams {
            specialist_id: None,
            policy: None,
            template_id: saved.id.clone(),
            template_updated_at: saved.updated_at,
            cwd: f.cwd(),
            mode: Mode::Analysis,
            models: BTreeMap::from([("coordinator".into(), "thorough".into())]),
        })
        .await
        .unwrap();
    for id in ["coordinator", "synthesis"] {
        let member = preview.members.iter().find(|m| m.role_id == id).unwrap();
        assert_eq!(member.options["model"], "thorough");
        assert_eq!(member.options["sandbox"], "read-only");
        assert!(!member.options.contains_key("thinking_budget"));
    }
    assert_eq!(
        f.preview(&saved, Mode::Analysis).await.unwrap().members[0].options["thinking_budget"],
        "low"
    );
    let mut invalid = saved;
    invalid
        .team
        .as_mut()
        .unwrap()
        .coordinator
        .options
        .insert("model".into(), "removed".into());
    let invalid = f.save_team(invalid);
    assert!(f.preview(&invalid, Mode::Analysis).await.is_err());
    assert_eq!(f.script.lock().unwrap().sessions, 0);
}

#[tokio::test]
async fn magpie_preview_binds_the_meaning_of_full_access_and_distinguishes_pending_effort() {
    let answer = plan("done", &[]);
    let f = fixture_for("magpie", &[("Coordinator", &[Some(&answer)])]);
    f.script.lock().unwrap().model_menus = true;
    let mut template = team_for("magpie");
    template.team.as_mut().unwrap().coordinator.options = BTreeMap::from([
        ("mode".into(), "full-access".into()),
        ("model".into(), "fable".into()),
    ]);
    let saved = f.save_team(template);
    let preview = f.preview(&saved, Mode::Analysis).await.unwrap();
    assert_eq!(preview.members[0].magpie_full_access, Some(false));
    assert_eq!(
        preview.effort_pending.as_ref().unwrap(),
        &["coordinator", "synthesis"]
    );
    f.script.lock().unwrap().magpie_full = true;
    let changed = f.preview(&saved, Mode::Analysis).await.unwrap();
    assert_eq!(changed.members[0].magpie_full_access, Some(true));
    assert_ne!(changed.token, preview.token);
    assert!(
        f.launch_with(&saved, Mode::Analysis, |s, _| s.preview = preview.token)
            .await
            .is_err()
    );
    let mut template = saved;
    let lead = &mut template.team.as_mut().unwrap().coordinator;
    lead.options.insert("thinking_level".into(), "high".into());
    let saved = f.save_team(template);
    let pending = f.preview(&saved, Mode::Analysis).await.unwrap();
    assert!(pending.effort_pending.is_some());
    assert!(
        f.launch_with(&saved, Mode::Analysis, |s, _| s.acknowledged.clear())
            .await
            .is_err()
    );
    assert_eq!(f.script.lock().unwrap().sessions, 0);
    let live=serde_json::from_value(serde_json::json!([
        {"id":"mode","name":"Permissions","category":"mode","currentValue":"full-access","choices":[{"value":"full-access","name":"Full Access"}]},
        {"id":"model","name":"Model","category":"model","currentValue":"fable","choices":[]},
        {"id":"thinking_level","name":"Effort","category":"thought_level","currentValue":"high","choices":[]}
    ])).unwrap();
    f.script.lock().unwrap().reports = Some(live);
    let run = f
        .launch_with(&saved, Mode::Analysis, |_, _| {})
        .await
        .unwrap();
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert_eq!(
        f.script.lock().unwrap().started_with[0]["thinking_level"],
        "high"
    );
    let mut template = saved;
    template
        .team
        .as_mut()
        .unwrap()
        .coordinator
        .options
        .insert("model".into(), "basic".into());
    let saved = f.save_team(template);
    assert!(f.preview(&saved, Mode::Analysis).await.is_err());
    assert_eq!(f.script.lock().unwrap().sessions, 1);
}

#[tokio::test]
async fn team_effort_is_model_scoped_preview_bound_and_reaches_only_its_recipient() {
    let answer = plan("Done", &[]);
    let f = fixture_for("codex", &[("Coordinator", &[Some(&answer)])]);
    f.script.lock().unwrap().model_menus = true;
    let mut template = team_for("codex");
    template
        .team
        .as_mut()
        .unwrap()
        .coordinator
        .options
        .insert("thinking_budget".into(), "medium".into());
    let saved = f.save_team(template);
    let preview = f.preview(&saved, Mode::Analysis).await.unwrap();
    assert_eq!(preview.members[0].options["thinking_budget"], "medium");
    let params = |role: &str, value: &str| WorkflowTeamPreviewParams {
        specialist_id: None,
        mode: Mode::Analysis,
        template_id: saved.id.clone(),
        template_updated_at: saved.updated_at,
        cwd: f.cwd(),
        models: BTreeMap::from([("coordinator".into(), "thorough".into())]),
        policy: Some(TeamPolicy {
            efforts: Some(BTreeMap::from([(role.into(), value.into())])),
            ..Default::default()
        }),
    };
    for (role, value) in [
        ("author", "high"),
        ("synthesis", "high"),
        ("coordinator", "low"),
        ("coordinator", "unknown"),
    ] {
        assert!(f.core.preview_team(params(role, value)).await.is_err());
    }
    let p = params("coordinator", "high");
    let preview = f.core.preview_team(p.clone()).await.unwrap();
    assert_eq!(
        preview.effort_options.as_ref().unwrap()["coordinator"].current_value,
        "high"
    );
    for id in ["coordinator", "synthesis"] {
        let member = preview.members.iter().find(|m| m.role_id == id).unwrap();
        assert_eq!(member.options["thinking_budget"], "high");
    }
    assert!(
        !preview
            .members
            .iter()
            .find(|m| m.role_id == "payment")
            .unwrap()
            .options
            .contains_key("thinking_budget")
    );
    let start = |policy| WorkflowStartParams {
        template_id: saved.id.clone(),
        template_updated_at: Some(saved.updated_at),
        cwd: f.cwd(),
        isolate_parallel: None,
        task: Some(WorkflowTask::Team {
            team: WorkflowTeamStart {
                include_origin_context: None,
                specialist_id: None,
                origin_thread_id: None,
                confirm_execution: None,
                policy,
                mode: p.mode,
                task: TASK.into(),
                preview: preview.token.clone(),
                models: p.models.clone(),
                supplements: BTreeMap::new(),
                acknowledged: preview
                    .members
                    .iter()
                    .filter(|m| m.needs_confirmation)
                    .map(|m| m.role_id.clone())
                    .collect(),
            },
        }),
    };
    assert!(
        f.core
            .start_workflow(start(params("coordinator", "medium").policy))
            .await
            .is_err()
    );
    let mut live = ScriptAgent(f.script.clone(), "codex")
        .options(None, &BTreeMap::from([("model".into(), "thorough".into())]))
        .await
        .unwrap()
        .options;
    live[1].current_value = "high".into();
    f.script.lock().unwrap().reports = Some(live);
    let run = f.core.start_workflow(start(p.policy)).await.unwrap();
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    let writes = &f.script.lock().unwrap().started_with;
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0]["thinking_budget"], "high");
    assert_eq!(writes[0]["model"], "thorough");
}

#[tokio::test]
async fn team_access_survives_reopen_preview_confirmation_and_agent_start() {
    for (agent, scope, value, approval) in [
        ("magpie", "mode", "full-access", None),
        ("codex", "permissions", ":danger-full-access", Some("never")),
        ("codex", "sandbox", "danger-full-access", Some("never")),
        ("codex", "permissions", ":danger-full-access", None),
        ("codex", "sandbox", "danger-full-access", None),
    ] {
        let f = fixture_for(agent, &[("Coordinator", &[Some(&plan("done", &[]))])]);
        let mut template = team_for(agent);
        let mut chosen = BTreeMap::from([(scope.to_owned(), value.to_owned())]);
        if let Some(policy) = approval {
            chosen.insert("approvalPolicy".into(), policy.into());
        }
        template.team.as_mut().unwrap().coordinator.options = chosen.clone();
        f.save_team(template);
        let saved = f.core.workflow_templates().unwrap().templates.remove(0);
        assert_eq!(saved.team.as_ref().unwrap().coordinator.options, chosen);
        let preview = f.preview(&saved, Mode::Analysis).await.unwrap();
        let member = |role| preview.members.iter().find(|m| m.role_id == role).unwrap();
        let lead = member("coordinator");
        assert!(lead.needs_confirmation);
        if agent == "codex" {
            chosen
                .entry("approvalPolicy".into())
                .or_insert_with(|| "on-request".into());
            assert_eq!(member("payment").options["permissions"], ":read-only");
        } else {
            assert_eq!(member("payment").options["mode"], "read-only");
        }
        assert_eq!(lead.options, chosen);
        assert_eq!(member("synthesis").options, chosen);
        assert!(
            f.launch_with(&saved, Mode::Analysis, |s, _| s.acknowledged.clear())
                .await
                .is_err()
        );
        assert_eq!(f.script.lock().unwrap().sessions, 0);
        let mut live = f
            .core
            .registry()
            .get(agent)
            .unwrap()
            .options(None, &BTreeMap::new())
            .await
            .unwrap()
            .options;
        for option in &mut live {
            if let Some(value) = chosen.get(&option.id) {
                option.current_value.clone_from(value);
            } else if scope == "sandbox" && option.id == "permissions" {
                option.current_value = ":danger-full-access".into();
            }
        }
        f.script.lock().unwrap().reports = Some(live);
        let run = f
            .launch_with(&saved, Mode::Analysis, |_, _| {})
            .await
            .unwrap();
        f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
        let script = f.script.lock().unwrap();
        assert_eq!(script.started_with.len(), 1);
        for (id, expected) in chosen {
            assert_eq!(script.started_with[0][&id], expected, "{agent} {id}");
        }
    }
}

#[tokio::test]
async fn readers_preview_as_read_only_and_writers_need_confirmation() {
    let f = fixture_for("codex", &[]);
    let saved = f.save_team(team_for("codex"));
    let preview = f.preview(&saved, Mode::Implementation).await.unwrap();
    let member = |id: &str| preview.members.iter().find(|m| m.role_id == id).unwrap();
    for reader in ["coordinator", "payment", "review"] {
        let m = member(reader);
        assert_eq!(m.access, arco_proto::rpc::WorkflowAccess::Read, "{reader}");
        assert!(!m.needs_confirmation, "{reader}");
        assert_eq!(m.options["permissions"], ":read-only");
        assert_eq!(m.options["approvalPolicy"], "never");
    }
    // The author keeps what the provider reports and still needs confirmation.
    let author = member("author");
    assert_eq!(author.options["approvalPolicy"], "on-request");
    assert_eq!(author.access, arco_proto::rpc::WorkflowAccess::Asks);
    assert!(author.needs_confirmation && member("verify").needs_confirmation);
    // An explicit choice is kept, and a writable one needs confirmation.
    let mut wide = team_for("codex");
    wide.id = "wide".into();
    wide.team.as_mut().unwrap().reviewer.options = BTreeMap::from([
        ("permissions".into(), ":danger-full-access".into()),
        ("approvalPolicy".into(), "never".into()),
    ]);
    let wide = f.save_team(wide);
    let preview = f.preview(&wide, Mode::Implementation).await.unwrap();
    let review = preview
        .members
        .iter()
        .find(|m| m.role_id == "review")
        .unwrap();
    assert_eq!(review.access, arco_proto::rpc::WorkflowAccess::Writable);
    assert!(review.needs_confirmation);
}

#[tokio::test]
async fn a_failed_expansion_save_dispatches_nobody() {
    let f = fixture(&[("Coordinator", &[None])]);
    let live = running_team(&f, Mode::Analysis).await;
    // The next save of the run fails: its file is now a folder.
    let file = f
        .core
        .home
        .workflows_dir(store::TEAM_RUNS)
        .unwrap()
        .join(format!("{}.json", live.id));
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let sink = f.script.lock().unwrap().sinks["session-1"].clone();
    end_turn(&sink, "session-1-1", &plan("", &["payment", "tests"]));
    let paused = f.wait(&live.id, |r| !r.attention.is_empty()).await;
    // The expansion was not saved, so it did not happen: nothing was dispatched.
    assert_eq!(ids(&paused), ["coordinator"]);
    assert!(paused.team.as_ref().unwrap().selection.is_none());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(f.script.lock().unwrap().sessions, 1);
    assert!(f.received("Payment").is_empty() && f.received("Tests").is_empty());
}

fn mode_option(value: &str) -> Vec<ConfigOption> {
    serde_json::from_value(serde_json::json!([
        {"id":"mode","name":"Mode","category":"mode","currentValue":value,
         "choices":[{"value":"plan","name":"Plan"},{"value":"default","name":"Default"}]}
    ]))
    .unwrap()
}

#[tokio::test]
async fn leaving_plan_mode_counts_as_explicit_only_after_the_user_approved() {
    let f = fixture(&[("Coordinator", &[None])]);
    let live = running_team(&f, Mode::Analysis).await;
    let thread = state(&live, "coordinator").thread_id.clone().unwrap();
    let sink = f.script.lock().unwrap().sinks["session-1"].clone();
    let report = |value: &str| {
        f.script.lock().unwrap().reports = Some(mode_option(value));
        sink.send(SessionEvent::Options(mode_option(value)))
            .unwrap();
    };
    let setting = || {
        f.core
            .workflow_run(&live.id)
            .unwrap()
            .team
            .unwrap()
            .settings
            .get("coordinator")
            .and_then(|s| s.get("mode").cloned())
    };
    report("plan");
    tokio::time::sleep(Duration::from_millis(150)).await;
    // The agent leaves its plan by itself: that is drift, not a choice of the user.
    report("default");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(setting(), None);
    let actor = f.core.thread(&thread).await.unwrap();
    // The session asks to leave its plan, and the user picks one of the answers.
    // The agent calls `tool`, asks for it, and the user picks one of the answers.
    let answer = async |id: &str, tool: &str, choice: &str| {
        let option = |id: &str, kind| arco_proto::PermissionOption {
            id: id.into(),
            label: id.into(),
            kind,
        };
        let call = format!("{id}-call");
        let tool_call: arco_proto::ToolCall = serde_json::from_value(serde_json::json!({
            "callId": call, "kind": "think", "name": tool, "title": tool, "status": "pending",
            "input": null, "output": null, "content": [], "locations": [], "childThreadIds": []
        }))
        .unwrap();
        sink.send(SessionEvent::Item(draft(
            &call,
            "session-1-1",
            ItemKind::ToolCall(tool_call),
        )))
        .unwrap();
        let request = arco_proto::InteractionRequest {
            request_id: id.into(),
            call_id: Some(call.clone()),
            title: "Approve the plan".into(),
            detail: None,
            body: arco_proto::RequestBody::Permission {
                options: vec![
                    option("allow", arco_proto::PermissionOptionKind::AllowOnce),
                    option("deny", arco_proto::PermissionOptionKind::RejectOnce),
                ],
            },
            resolution: None,
        };
        sink.send(SessionEvent::Item(draft(
            id,
            "session-1-1",
            ItemKind::Request(request),
        )))
        .unwrap();
        for _ in 0..100 {
            if !actor.snapshot(None).pending_requests.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        actor
            .respond_guarded(
                ThreadRespondParams {
                    thread_id: thread.clone(),
                    request_id: id.into(),
                    resolution: RequestResolution::Selected {
                        option_id: choice.into(),
                    },
                },
                None,
                "local",
            )
            .await
            .unwrap();
    };
    report("plan");
    tokio::time::sleep(Duration::from_millis(150)).await;
    // A refusal approves nothing: leaving the plan after it is drift.
    answer("keep-plan", "ExitPlanMode", "deny").await;
    report("default");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(setting(), None);
    report("plan");
    tokio::time::sleep(Duration::from_millis(150)).await;
    // Allowing an ordinary tool while planning approves no plan: leaving it afterwards is drift.
    answer("run-tests", "Bash", "allow").await;
    report("default");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(setting(), None);
    report("plan");
    tokio::time::sleep(Duration::from_millis(150)).await;
    // The user approves the plan in the step's session, then the agent leaves plan mode.
    answer("exit-plan", "ExitPlanMode", "allow").await;
    report("default");
    f.wait(&live.id, |r| {
        r.team
            .as_ref()
            .and_then(|t| t.settings.get("coordinator"))
            .and_then(|s| s.get("mode"))
            .map(String::as_str)
            == Some("default")
    })
    .await;
    // The roster keeps what was agreed at launch.
    let run = f.core.workflow_run(&live.id).unwrap();
    assert_eq!(run.team.unwrap().members, live.team.unwrap().members);
}
#[tokio::test]
async fn team_runs_are_kept_where_an_older_core_never_reads_them() {
    let f = fixture(&[("Coordinator", &[None])]);
    let live = running_team(&f, Mode::Analysis).await;
    let runs = f.core.home.workflows_dir(store::RUNS).unwrap();
    let teams = f.core.home.workflows_dir(store::TEAM_RUNS).unwrap();
    let file = |dir: &Path, id: &str| dir.join(format!("{id}.json"));
    assert!(!file(&runs, &live.id).exists());
    assert!(file(&teams, &live.id).exists());
    // Ordinary runs stay where every core reads them.
    let mut other = build_and_ship();
    other.id = "plain-run".into();
    let plain = f.start(other).await;
    assert!(file(&runs, &plain.id).exists() && !file(&teams, &plain.id).exists());
    let listed = f.core.workflow_runs(WorkflowRunsParams::default()).unwrap();
    let listed: Vec<_> = listed.runs.iter().map(|r| r.id.as_str()).collect();
    assert!(listed.contains(&live.id.as_str()) && listed.contains(&plain.id.as_str()));
    // A team snapshot among ordinary runs did not come from a core that knows teams.
    f.core.workflows.book.lock().unwrap().runs.clear();
    std::fs::rename(file(&teams, &live.id), file(&runs, &live.id)).unwrap();
    assert!(f.core.workflow_run(&live.id).is_err());
    let text = std::fs::read_to_string(file(&runs, &live.id)).unwrap();
    assert!(
        text.contains("\"team\""),
        "a refused snapshot is left as it was"
    );
}

#[tokio::test]
async fn a_damaged_team_folder_leaves_ordinary_runs_readable() {
    let f = fixture(&[]);
    let mut other = build_and_ship();
    other.id = "plain-run".into();
    let plain = f.start(other).await;
    f.core.workflows.book.lock().unwrap().runs.clear();
    let teams = f.core.home.workflows_dir(store::TEAM_RUNS).unwrap();
    std::fs::remove_dir_all(&teams).unwrap();
    std::fs::write(&teams, b"not a folder").unwrap();
    let listed = f.core.workflow_runs(WorkflowRunsParams::default()).unwrap();
    assert!(listed.runs.iter().any(|r| r.id == plain.id));
    assert_eq!(f.core.workflow_run(&plain.id).unwrap().id, plain.id);
    // A run in neither folder reports the team folder's trouble rather than nothing.
    assert!(f.core.workflow_run("19990101-missing").is_err());
}
#[test]
fn an_ordinary_review_ignores_blocked_and_only_a_team_review_reads_it() {
    let targets = vec!["author".to_owned()];
    let block = |body: &str| format!("Reviewed.\n```arco-review\n{body}\n```");
    // As before teams: an extra field changes nothing for an ordinary review.
    let pass = block(r#"{"pass": true, "blocked": false}"#);
    assert_eq!(texts::parse_verdict(&pass, &targets), Verdict::Pass);
    assert_eq!(
        texts::parse_verdict_with(&pass, &targets, true),
        Verdict::Pass
    );
    let odd = block(r#"{"pass": true, "blocked": 3}"#);
    assert_eq!(texts::parse_verdict(&odd, &targets), Verdict::Pass);
    assert_eq!(
        texts::parse_verdict_with(&odd, &targets, true),
        Verdict::Unreadable
    );
    let blocked = block(r#"{"pass": false, "blocked": "CI is down"}"#);
    assert_eq!(
        texts::parse_verdict(&blocked, &targets),
        Verdict::Unreadable
    );
    assert_eq!(
        texts::parse_verdict_with(&blocked, &targets, true),
        Verdict::Blocked("CI is down".into())
    );
}

#[test]
fn a_verdict_is_one_object_without_repeated_fields_in_a_fence_of_its_own() {
    let targets = vec!["author".to_owned()];
    let block = |body: &str| format!("Reviewed.\n```arco-review\n{body}\n```");
    // Serde fills a struct from an array by field order, and a JSON value keeps the last of two
    // equal keys: neither may pass the gate.
    for body in ["[true]", r#"{"pass": false, "pass": true}"#] {
        assert_eq!(
            texts::parse_verdict(&block(body), &targets),
            Verdict::Unreadable,
            "{body}"
        );
        assert_eq!(
            texts::parse_verdict_with(&block(body), &targets, true),
            Verdict::Unreadable,
            "{body}"
        );
    }
    let inline = "Fine. Use ```arco-review {\"pass\": true}``` as the format.";
    assert_eq!(
        texts::parse_verdict_with(inline, &targets, true),
        Verdict::Unreadable
    );
    let twice = plan_text(r#"{"specialists": [], "specialists": ["payment"]}"#);
    let roster = ["payment".to_owned()];
    assert!(crate::workflows::team::parse_plan(&twice, &roster, Mode::Implementation).is_err());
    let once = plan_text(r#"{"specialists": ["payment"]}"#);
    assert!(crate::workflows::team::parse_plan(&once, &roster, Mode::Implementation).is_ok());
}

fn plan_text(body: &str) -> String {
    format!("Plan.\n```arco-plan\n{body}\n```\n")
}

#[test]
fn absent_team_fields_are_left_out_rather_than_null() {
    let team = WorkflowRunTeam {
        context_messages: None,
        context_truncated: None,
        result_sent: None,
        origin_thread_id: None,
        evidence: None,
        policy: None,
        assignments: vec![],
        passed_reviews: 0,
        review_records: vec![],
        mode: Mode::Analysis,
        members: Vec::new(),
        preview: "t".into(),
        selection: None,
        result_step: None,
        settings: BTreeMap::new(),
        magpie_grants: None,
        unknown_delivery: Vec::new(),
        queued: Vec::new(),
        truncated: Vec::new(),
        blocked: None,
        drift: Vec::new(),
        send_back_notes: Vec::new(),
    };
    let json = serde_json::to_value(&team).unwrap();
    for field in ["selection", "resultStep", "blocked"] {
        assert!(json.get(field).is_none(), "{field}");
    }
    let back: WorkflowRunTeam = serde_json::from_value(json).unwrap();
    assert_eq!(back, team);
}

async fn origin(f: &Fixture) -> String {
    let (summary, actor) = f
        .core
        .start(ThreadStartParams {
            parent_id: None,
            agent_id: AGENT.into(),
            cwd: f.cwd(),
            content: vec![ContentBlock::Text {
                text: "Original question".into(),
            }],
            options: Default::default(),
            client_message_id: None,
            recover_only: None,
        })
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while actor.header().thread.status != ThreadStatus::Idle {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    summary.id
}

#[tokio::test]
async fn explicit_return_uses_only_the_bound_conversation_and_preserves_the_report() {
    let answer = format!(
        "Conclusion\n{}\n[design](docs/plan.md)\n{}\nhttps://example.org/result",
        "文".repeat(3000),
        "述".repeat(3000)
    );
    let f = fixture(&[
        ("", &[Some("Ready")]),
        ("Coordinator", &[Some(&plan(&answer, &[]))]),
    ]);
    let parent = origin(&f).await;
    let saved = f.save_team(team_template());
    let run = f
        .launch_with(&saved, Mode::Analysis, |s, _| {
            s.include_origin_context = Some(true);
            s.origin_thread_id = Some(parent.clone())
        })
        .await
        .unwrap();
    let run = f
        .wait(&run.id, |r| r.status == WorkflowRunStatus::Done)
        .await;
    let list = |id| {
        f.core
            .workflow_runs(WorkflowRunsParams {
                origin_thread_id: Some(id),
                ..Default::default()
            })
            .unwrap()
            .runs
    };
    assert!(
        run.team
            .as_ref()
            .unwrap()
            .context_messages
            .is_some_and(|n| n > 0)
    );
    assert!(f.received("Coordinator")[0].contains("Ready"));
    let view = |version| {
        f.core
            .workflow_delivery(arco_proto::rpc::WorkflowDeliveryParams {
                run_id: run.id.clone(),
                run_version: version,
            })
    };
    assert!(view(run.updated_at - 1).is_err());
    let report = view(run.updated_at).unwrap();
    assert_eq!(report.reports.len(), 1);
    let first = &report.reports[0];
    assert!(first.terminal && !first.truncated);
    assert!(first.body.contains("docs/plan.md"));
    assert_eq!(first.links, ["docs/plan.md", "https://example.org/result"]);
    assert!(
        !state(&run, "coordinator")
            .result
            .as_ref()
            .unwrap()
            .contains("docs/plan.md")
    );
    assert_eq!(list(parent.clone())[0].id, run.id);
    assert!(list("another".into()).is_empty());
    assert_eq!(f.script.lock().unwrap().sent.len(), 2);
    let (a, b) = tokio::join!(
        f.core.send_team_result(run.id.clone()),
        f.core.send_team_result(run.id.clone())
    );
    assert_ne!(a.is_ok(), b.is_ok(), "{a:?} {b:?}");
    assert_eq!(
        list(parent)[0].team.as_ref().unwrap().result_sent,
        Some(true)
    );
    let script = f.script.lock().unwrap();
    assert_eq!(script.sent.len(), 3);
    assert!(script.sent[2].contains(TASK) && script.sent[2].contains(&answer));
    assert!(!script.sent[2].contains("arco-plan"));
}

#[tokio::test]
async fn ux_audit_return_short_report() {
    let summary = format!("START_L{}END_L", "证".repeat(54_996));
    let evidence = format!(
        "START_R{}\n\n[Checklist](docs/critical.md)\n\n{}END_R",
        "据".repeat(27_498),
        "据".repeat(27_498)
    );
    let f = fixture(&[
        ("", &[Some("Ready")]),
        (
            "Coordinator",
            &[Some(&plan("Choose", &["payment", "tests"]))],
        ),
        ("Payment", &[Some("TINY_RISK")]),
        ("Tests", &[Some(&evidence)]),
        ("Synthesis", &[Some(&summary)]),
    ]);
    let parent = origin(&f).await;
    let saved = f.save_team(team_template());
    let run = f
        .launch_with(&saved, Mode::Analysis, |s, _| {
            s.origin_thread_id = Some(parent)
        })
        .await
        .unwrap();
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert!(f.received("Synthesis")[0].contains("TINY_RISK"));
    let details = f
        .core
        .workflow_delivery(arco_proto::rpc::WorkflowDeliveryParams {
            run_id: run.id.clone(),
            run_version: f.core.workflow_run(&run.id).unwrap().updated_at,
        })
        .unwrap();
    assert_eq!(
        details
            .reports
            .iter()
            .map(|r| r.truncated)
            .collect::<Vec<_>>(),
        [true, false, true]
    );
    f.core.send_team_result(run.id).await.unwrap();
    let script = f.script.lock().unwrap();
    let result = script.sent.last().unwrap();
    assert!(result.len() <= reports::BUDGET);
    assert_eq!(result.matches("middle omitted").count(), 2);
    assert!(result.contains("docs/critical.md"));
    assert_eq!(details.reports[2].links, ["docs/critical.md"]);
    for row in &details.reports {
        assert!(result.contains(&row.body));
    }
    assert!(!result.contains("arco-plan"));
    let mut rest = result.as_str();
    for marker in [TASK, "START_L", "END_L", "TINY_RISK", "START_R", "END_R"] {
        rest = rest
            .split_once(marker)
            .unwrap_or_else(|| panic!("Missing {marker}"))
            .1;
    }
}

#[tokio::test]
async fn custom_return_lists_all_delivery_reports_in_order_before_intermediate_reports() {
    let f = fixture(&[
        ("", &[Some("Ready")]),
        ("Draft", &[Some("SOURCE_REPORT")]),
        ("First", &[Some("APPROVED_REPORT")]),
        ("Second", &[Some("OTHER_REPORT")]),
    ]);
    let parent = origin(&f).await;
    let mut t = custom_template();
    t.steps[0].next = vec!["first".into(), "second".into()];
    let mut first = role("first", "First", Some(AGENT));
    first.next.push("gate".into());
    t.steps.extend([
        first,
        role("second", "Second", Some(AGENT)),
        role("gate", "Gate", None),
    ]);
    let saved = f.save_team(t);
    let run = f
        .launch_with(&saved, Mode::Custom, |s, _| {
            s.origin_thread_id = Some(parent)
        })
        .await
        .unwrap();
    let waiting = f
        .wait(&run.id, |r| {
            state(r, "gate").status == WorkflowStepStatus::AwaitingDecision
                && state(r, "second").status == WorkflowStepStatus::Done
        })
        .await;
    let view = |version| {
        f.core
            .workflow_delivery(arco_proto::rpc::WorkflowDeliveryParams {
                run_id: run.id.clone(),
                run_version: version,
            })
    };
    assert!(view(waiting.updated_at).is_err());
    f.core
        .decide_workflow(WorkflowDecideParams {
            run_id: run.id.clone(),
            step_id: "gate".into(),
            decision: WorkflowDecision::Approve,
            note: None,
            run_version: Some(waiting.updated_at),
        })
        .unwrap();
    let done = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    let details = view(done.updated_at).unwrap();
    assert_eq!(
        details
            .reports
            .iter()
            .map(|r| (r.step_id.as_str(), r.terminal))
            .collect::<Vec<_>>(),
        [("first", true), ("second", true), ("draft", false)]
    );
    f.core.send_team_result(run.id).await.unwrap();
    let script = f.script.lock().unwrap();
    let result = script.sent.last().unwrap();
    let reports: Vec<_> = result
        .lines()
        .filter(|line| line.ends_with("_REPORT"))
        .collect();
    assert_eq!(
        reports,
        ["APPROVED_REPORT", "OTHER_REPORT", "SOURCE_REPORT"]
    );
}

#[tokio::test]
async fn specialist_mention_starts_a_guarded_child_without_a_team_run() {
    let f = fixture(&[("", &[Some("Ready")]), ("Payment", &[Some("Done")])]);
    let parent = origin(&f).await;
    let saved = f.save_team(team_template());
    let mut p = WorkflowTeamPreviewParams {
        specialist_id: Some("unknown".into()),
        template_id: saved.id.clone(),
        template_updated_at: saved.updated_at,
        cwd: f.cwd(),
        mode: Mode::Custom,
        models: Default::default(),
        policy: None,
    };
    assert!(f.core.preview_team(p.clone()).await.is_err());
    p.specialist_id = Some("payment".into());
    let preview = f.core.preview_team(p).await.unwrap();
    assert_eq!(preview.members.len(), 1);
    let mut params = WorkflowStartParams {
        template_id: saved.id,
        template_updated_at: Some(saved.updated_at),
        cwd: f.cwd(),
        isolate_parallel: None,
        task: Some(WorkflowTask::Team {
            team: WorkflowTeamStart {
                include_origin_context: None,
                origin_thread_id: Some(parent.clone()),
                specialist_id: Some("payment".into()),
                mode: Mode::Custom,
                task: TASK.into(),
                models: Default::default(),
                supplements: Default::default(),
                policy: None,
                confirm_execution: None,
                preview: "stale".into(),
                acknowledged: preview
                    .members
                    .iter()
                    .filter(|m| m.needs_confirmation)
                    .map(|m| m.role_id.clone())
                    .collect(),
            },
        }),
    };
    assert!(f.core.start_specialist(params.clone()).await.is_err());
    if let Some(WorkflowTask::Team { team }) = &mut params.task {
        team.preview = preview.token;
    }
    assert!(f.core.start_workflow(params.clone()).await.is_err());
    let child = f.core.start_specialist(params).await.unwrap();
    let link = child.parent.unwrap();
    assert!(link.delegated);
    assert_eq!(link.thread_id, parent);
    let sent = f.script.lock().unwrap().sent.clone();
    assert_eq!(sent.len(), 2);
    assert!(
        sent[1].contains("Brief of Payment")
            && sent[1].contains(TASK)
            && !sent[1].contains("Original question")
    );
    assert!(
        f.core
            .workflow_runs(Default::default())
            .unwrap()
            .runs
            .is_empty()
    );
}

#[tokio::test]
async fn pinned_specialists_cannot_be_skipped_or_cross_modes() {
    let f = fixture(&[
        ("Coordinator", &[Some(&plan("Direct answer", &[]))]),
        ("Docs", &[Some("Report")]),
        ("Synthesis", &[Some("Summary")]),
    ]);
    let mut template = team_template();
    let team = template.team.as_mut().unwrap();
    team.required_specialists = Some(vec!["docs".into(), "payment".into()]);
    team.specialist_modes = Some(BTreeMap::from([("payment".into(), Mode::Implementation)]));
    let saved = f.save_team(template);
    let run = f
        .launch_with(&saved, Mode::Analysis, |_, p| {
            assert!(
                !p.members
                    .iter()
                    .find(|m| m.role_id == "docs")
                    .unwrap()
                    .conditional
            );
            assert!(!p.members.iter().any(|m| m.role_id == "payment"));
        })
        .await
        .unwrap();
    let run = f
        .wait(&run.id, |r| r.status == WorkflowRunStatus::Done)
        .await;
    assert_eq!(ids(&run), vec!["coordinator", "docs", "synthesis"]);
    assert!(f.received("Synthesis")[0].contains("Report"));
}

#[test]
fn recent_origin_text_pairs_prompts_with_answers_and_bounds_utf8() {
    let mut items = Vec::new();
    let mut add = |kind| {
        items.push(arco_proto::Item {
            id: String::new(),
            ordinal: 0,
            ts: None,
            turn_id: None,
            kind,
        })
    };
    for n in 0..9 {
        add(ItemKind::user(vec![ContentBlock::Text {
            text: format!("question-{n}"),
        }]));
        add(ItemKind::AgentMessage {
            text: format!("answer-{n}"),
            streaming: false,
        });
    }
    add(ItemKind::Reasoning {
        text: "not-shared".into(),
        streaming: false,
    });
    add(ItemKind::AgentMessage {
        text: "in-progress".into(),
        streaming: true,
    });
    let (body, n, cut) = reports::conversation(&items, Lang::En);
    assert_eq!(n, 12);
    assert!(cut && body.contains("question-3") && body.ends_with("answer-8"));
    assert!(
        !body.contains("answer-2") && !body.contains("not-shared") && !body.contains("in-progress")
    );
    items.push(arco_proto::Item {
        id: String::new(),
        ordinal: 0,
        ts: None,
        turn_id: None,
        kind: ItemKind::AgentMessage {
            text: format!("Start {} End", "中".repeat(31000)),
            streaming: false,
        },
    });
    let (body, _, cut) = reports::conversation(&items, Lang::Zh);
    assert!(
        cut && body.len() <= 65536
            && body.contains("question-8")
            && body.contains("Start")
            && body.ends_with("End")
            && body.contains("省略")
    );
}

#[tokio::test]
async fn inherited_team_permissions_are_bound_to_the_origin_and_rechecked_on_start() {
    let f = fixture_for(
        "codex",
        &[
            ("", &[Some("Ready")]),
            ("Coordinator", &[Some(&plan("done", &[]))]),
        ],
    );
    let mut live = f
        .core
        .registry()
        .get("codex")
        .unwrap()
        .options(None, &BTreeMap::new())
        .await
        .unwrap()
        .options;
    let saved = f.save_team(team_for("codex"));
    for o in &mut live {
        o.current_value = if o.id == "permissions" {
            ":danger-full-access"
        } else {
            "never"
        }
        .into();
    }
    f.script.lock().unwrap().reports = Some(live.clone());
    let (parent, _) = f
        .core
        .start(ThreadStartParams {
            agent_id: "codex".into(),
            parent_id: None,
            cwd: f.cwd(),
            content: vec![ContentBlock::Text {
                text: "Question".into(),
            }],
            options: Default::default(),
            client_message_id: None,
            recover_only: None,
        })
        .await
        .unwrap();
    let preview = |access| WorkflowTeamPreviewParams {
        specialist_id: None,
        template_id: saved.id.clone(),
        template_updated_at: saved.updated_at,
        mode: Mode::Analysis,
        cwd: f.cwd(),
        models: Default::default(),
        policy: Some(TeamPolicy {
            access: Some(access),
            ..Default::default()
        }),
    };
    let inherited = preview(TeamLaunchAccess::Inherit(parent.id.clone()));
    let grant = f.core.preview_team(inherited.clone()).await.unwrap();
    assert!(grant.members.iter().all(|m| !m.needs_confirmation
        && m.options["permissions"] == ":danger-full-access"
        && m.options["approvalPolicy"] == "never"));
    let narrow = f
        .core
        .preview_team(preview(TeamLaunchAccess::Read))
        .await
        .unwrap();
    assert!(
        narrow
            .members
            .iter()
            .all(|m| !m.needs_confirmation && m.options["permissions"] == ":read-only")
    );
    let start = |origin: String, p: &WorkflowTeamPreview| WorkflowStartParams {
        template_id: saved.id.clone(),
        template_updated_at: Some(saved.updated_at),
        cwd: f.cwd(),
        isolate_parallel: None,
        task: Some(WorkflowTask::Team {
            team: WorkflowTeamStart {
                include_origin_context: None,
                specialist_id: None,
                origin_thread_id: Some(origin),
                policy: p.policy.clone(),
                mode: Mode::Analysis,
                task: TASK.into(),
                models: Default::default(),
                supplements: Default::default(),
                preview: p.token.clone(),
                acknowledged: vec![],
                confirm_execution: None,
            },
        }),
    };
    assert!(
        f.core
            .start_workflow(start("other".into(), &grant))
            .await
            .is_err()
    );
    live.iter_mut()
        .find(|o| o.id == "permissions")
        .unwrap()
        .current_value = ":read-only".into();
    f.script.lock().unwrap().reports = Some(live);
    assert!(
        f.core
            .start_workflow(start(parent.id.clone(), &grant))
            .await
            .is_err()
    );
    let updated = f.core.preview_team(inherited).await.unwrap();
    let run = f
        .core
        .start_workflow(start(parent.id, &updated))
        .await
        .unwrap();
    f.wait(&run.id, |r| r.status == WorkflowRunStatus::Done)
        .await;
    assert_eq!(
        f.script.lock().unwrap().started_with.last().unwrap()["permissions"],
        ":read-only"
    );
}

#[tokio::test]
async fn coordinator_mediates_only_disputed_reports_and_obeys_individual_caps() {
    for limit in [0, 1, 2] {
        let disagree = verdict(
            false,
            &[("P2", "Payment found a retry. Check the missing case.")],
        );
        let agree = verdict(true, &[]);
        let f = fixture(&[
            (
                "Coordinator",
                &[Some(&plan("Compare", &["payment", "tests"]))],
            ),
            ("Payment", &[Some("one charge")]),
            (
                "Tests",
                &[Some("no tests"), Some("retry tested"), Some("confirmed")],
            ),
            (
                "Synthesis",
                &[Some(&disagree), Some(&disagree), Some(&agree)],
            ),
        ]);
        let mut template = team_template();
        let team = template.team.as_mut().unwrap();
        team.consensus = Some(true);
        team.specialists[0].send_back_limit = 0;
        team.specialists[1].send_back_limit = limit;
        let saved = f.save_team(template);
        let run = f
            .launch_with(&saved, Mode::Analysis, |_, _| {})
            .await
            .unwrap();
        let run = f
            .wait(&run.id, |r| {
                matches!(
                    r.status,
                    WorkflowRunStatus::Done | WorkflowRunStatus::NeedsAttention
                )
            })
            .await;
        assert_eq!(f.received("Payment").len(), 1);
        assert_eq!(state(&run, "tests").sent_back, limit);
        assert_eq!(f.received("Tests").len(), limit as usize + 1);
        assert!(f.received("Synthesis")[0].contains("P2: Tests"));
        if limit > 0 {
            assert!(f.received("Tests")[1].contains("Check the missing case"));
            assert!(f.received("Synthesis")[1].contains("retry tested"));
        }
        if limit == 2 {
            assert_eq!(run.status, WorkflowRunStatus::Done);
            assert_eq!(
                state(&run, "synthesis").result.as_deref(),
                Some("Reviewed.")
            );
        } else {
            assert_eq!(run.attention[0].remedy, WorkflowRemedy::Decide);
            let done = f
                .core
                .decide_workflow(WorkflowDecideParams {
                    run_id: run.id,
                    step_id: "synthesis".into(),
                    decision: WorkflowDecision::Approve,
                    note: None,
                    run_version: Some(run.updated_at),
                })
                .unwrap();
            assert_eq!(done.status, WorkflowRunStatus::Done);
        }
    }
}

#[test]
fn unrecognized_permissions_cannot_imply_an_inherited_grant() {
    let option = |id: &str, value: &str, label: &str| {
        serde_json::from_value::<ConfigOption>(serde_json::json!({
        "id":id,"name":id,"category":"mode","currentValue":value,"choices":[{"value":value,"name":label}]
    })).unwrap()
    };
    let unknown = option("mode", "full-access", "Unrecognized");
    assert!(super::super::team::origin_level("magpie", &[unknown.clone()]).is_none());
    assert!(super::super::team::origin_level("pi", &[unknown]).is_none());
    assert!(!super::super::team::launch_access(
        crate::access::Access::Read,
        "claude",
        &[option("mode", "plan", "Plan")],
        &mut BTreeMap::new()
    ));
}

#[tokio::test]
async fn coordinated_custom_delivery_waits_for_peer_evidence_and_revised_consensus() {
    let disagree = verdict(false, &[("P2", "Reconcile the duplicate charges")]);
    let agree = verdict(true, &[]);
    let f = fixture(&[
        ("Coordinator", &[Some(&plan("Plan", &["tests"]))]),
        ("Payment", &[Some("unique payment evidence")]),
        ("Tests", &[Some("missing case"), Some("verified revision")]),
        ("Synthesis", &[Some(&disagree), Some(&agree)]),
        ("Draft", &[Some("finished")]),
        ("Other", &[Some("delivered")]),
    ]);
    let mut t = custom_template();
    t.start.clear();
    t.steps.push(role("other", "Other", Some(AGENT)));
    let team = t.team.as_mut().unwrap();
    team.custom_coordination = Some(true);
    team.consensus = Some(true);
    team.required_specialists = Some(vec!["payment".into()]);
    team.specialist_modes = Some(
        [
            ("payment".into(), Mode::Custom),
            ("docs".into(), Mode::Analysis),
        ]
        .into(),
    );
    let saved = f.save_team(t);
    let preview = f.preview(&saved, Mode::Custom).await.unwrap();
    assert_eq!(
        preview
            .members
            .iter()
            .map(|m| m.role_id.as_str())
            .collect::<Vec<_>>(),
        [
            "coordinator",
            "payment",
            "tests",
            "synthesis",
            "draft",
            "other"
        ]
    );
    let run = f
        .launch_with(&saved, Mode::Custom, |_, _| {})
        .await
        .unwrap();
    let run = f
        .wait(&run.id, |r| r.status == WorkflowRunStatus::Done)
        .await;
    assert_eq!(
        ids(&run),
        [
            "coordinator",
            "payment",
            "tests",
            "synthesis",
            "draft",
            "other"
        ]
    );
    assert!(f.received("Tests")[1].contains("unique payment evidence"));
    assert!(f.received("Synthesis")[1].contains("verified revision"));
    for title in ["Draft", "Other"] {
        assert_eq!(f.received(title).len(), 1);
        assert!(f.received(title)[0].contains("Reviewed."));
    }
}

#[tokio::test]
async fn empty_custom_plan_starts_delivery_without_forwarding_planning_json() {
    let f = fixture(&[
        ("Coordinator", &[Some(&plan("Plan", &[]))]),
        ("Draft", &[Some("done")]),
    ]);
    let mut t = custom_template();
    t.team.as_mut().unwrap().custom_coordination = Some(true);
    let saved = f.save_team(t);
    let run = f
        .launch_with(&saved, Mode::Custom, |_, _| {})
        .await
        .unwrap();
    let run = f
        .wait(&run.id, |r| r.status == WorkflowRunStatus::Done)
        .await;
    assert_eq!(ids(&run), ["coordinator", "draft"]);
    assert!(!f.received("Draft")[0].contains("arco-plan"));
}

#[tokio::test]
async fn standalone_directory_profile_is_only_callable_by_role() {
    let f = fixture(&[]);
    let mut t = team_template();
    let team = t.team.as_mut().unwrap();
    team.profile_only = Some(true);
    team.specialists.truncate(1);
    team.specialist_types = Some([("payment".into(), "Audit".into())].into());
    let saved = f.save_team(t);
    assert_eq!(saved.name, "Payment");
    assert!(f.preview(&saved, Mode::Analysis).await.is_err());
    let preview = f
        .core
        .preview_team(WorkflowTeamPreviewParams {
            specialist_id: Some("payment".into()),
            template_id: saved.id.clone(),
            template_updated_at: saved.updated_at,
            cwd: f.cwd(),
            mode: Mode::Custom,
            models: Default::default(),
            policy: None,
        })
        .await
        .unwrap();
    assert_eq!(preview.members.len(), 1);
    let mut invalid = saved;
    invalid.team.as_mut().unwrap().profile_only = None;
    assert!(f.core.save_workflow_template(invalid).is_err());
}
