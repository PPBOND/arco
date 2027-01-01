use super::*;
use crate::workflows::team as policy;
use arco_proto::rpc::{TeamPolicy, TeamReview, TeamRoute};
#[path = "collaboration/discussion.rs"]
mod discussion;
#[path = "collaboration/verification.rs"]
mod verification;

impl Fixture {
    async fn with_policy(&self, mode: Mode, route: TeamRoute, review: TeamReview) -> WorkflowRun {
        self.with_limit(mode, route, review, None).await
    }
    async fn with_limit(
        &self,
        mode: Mode,
        route: TeamRoute,
        review: TeamReview,
        max_revisions: Option<u32>,
    ) -> WorkflowRun {
        self.configured(
            mode,
            TeamPolicy {
                route,
                review,
                max_revisions,
                ..Default::default()
            },
        )
        .await
    }
    async fn configured(&self, mode: Mode, policy: TeamPolicy) -> WorkflowRun {
        let saved = self.save_team(team_template());
        let confirm = policy.check.is_some() || policy.writers.is_some();
        let policy = Some(policy);
        let preview = self
            .core
            .preview_team(WorkflowTeamPreviewParams {
                specialist_id: None,
                policy: policy.clone(),
                mode,
                template_id: saved.id.clone(),
                template_updated_at: saved.updated_at,
                cwd: self.cwd(),
                models: BTreeMap::new(),
            })
            .await
            .unwrap();
        let mut task = WorkflowTeamStart {
            include_origin_context: None,
            specialist_id: None,
            origin_thread_id: None,
            confirm_execution: None,
            mode,
            policy,
            task: TASK.into(),
            preview: preview.token,
            models: BTreeMap::new(),
            acknowledged: preview
                .members
                .iter()
                .filter(|m| m.needs_confirmation)
                .map(|m| m.role_id.clone())
                .collect(),
            supplements: BTreeMap::new(),
        };
        let start = |team| WorkflowStartParams {
            template_id: saved.id.clone(),
            template_updated_at: Some(saved.updated_at),
            cwd: self.cwd(),
            task: Some(WorkflowTask::Team { team }),
            isolate_parallel: None,
        };
        let policy = task.policy.take();
        assert!(self.core.start_workflow(start(task.clone())).await.is_err());
        task.policy = policy;
        if confirm {
            assert!(self.core.start_workflow(start(task.clone())).await.is_err());
            task.confirm_execution = Some(true);
        }
        self.core.start_workflow(start(task)).await.unwrap()
    }
}

#[tokio::test]
async fn launch_pins_and_personal_limits_override_only_this_run() {
    let f = fixture(&[
        (
            "Coordinator",
            &[Some(&plan("No more specialists needed.", &[]))],
        ),
        ("Payment", &[Some("payment evidence")]),
        ("Synthesis", &[Some("joined")]),
    ]);
    let overrides = TeamPolicy {
        required_specialists: Some(vec!["payment".into()]),
        specialist_limits: Some(BTreeMap::from([("payment".into(), 1)])),
        ..Default::default()
    };
    policy::validate_policy(&overrides, Mode::Custom).unwrap();
    let run = f.configured(Mode::Analysis, overrides).await;
    let done = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert_eq!(ids(&done), ["coordinator", "payment", "synthesis"]);
    assert_eq!(f.received("Payment").len(), 1);
    assert!(f.received("Synthesis")[0].contains("payment evidence"));
    assert!(done.template.team.as_ref().unwrap().required("payment"));
    assert_eq!(engine::step_of(&done, "payment").send_back_limit, 1);

    let saved = f
        .core
        .saved_template("team")
        .unwrap()
        .unwrap()
        .team
        .unwrap();
    assert!(!saved.required("payment"));
    assert_eq!(saved.specialists[0].send_back_limit, 3);
}

#[tokio::test]
async fn launch_rejects_duplicate_pins_unknown_specialists_and_excessive_limits() {
    let f = fixture(&[]);
    let saved = f.save_team(team_template());
    let preview = |pins: Vec<&str>, role: &str, limit| WorkflowTeamPreviewParams {
        specialist_id: None,
        policy: Some(TeamPolicy {
            required_specialists: Some(pins.into_iter().map(str::to_owned).collect()),
            specialist_limits: Some(BTreeMap::from([(role.into(), limit)])),
            ..Default::default()
        }),
        mode: Mode::Analysis,
        template_id: saved.id.clone(),
        template_updated_at: saved.updated_at,
        cwd: f.cwd(),
        models: BTreeMap::new(),
    };
    f.core
        .preview_team(preview(vec!["payment"], "payment", 100))
        .await
        .unwrap();
    for invalid in [
        preview(vec!["payment", "payment"], "payment", 1),
        preview(vec!["unknown"], "payment", 1),
        preview(vec!["payment"], "unknown", 1),
        preview(vec!["payment"], "payment", 101),
    ] {
        assert!(f.core.preview_team(invalid).await.is_err());
    }
    assert_eq!(f.script.lock().unwrap().sessions, 0);
}

#[tokio::test]
async fn consultation_counts_only_analysis_specialists_before_preview_and_dispatch() {
    let f = fixture(&[
        ("Payment", &[Some("ledger")]),
        ("Tests", &[Some("coverage")]),
        ("Synthesis", &[Some("combined")]),
    ]);
    let mut draft = team_template();
    for eligible in 0..=2 {
        let team = draft.team.as_mut().unwrap();
        team.specialist_modes = Some(
            team.specialists
                .iter()
                .skip(eligible)
                .map(|s| (s.id.clone(), Mode::Implementation))
                .collect(),
        );
        let saved = f.save_team(draft);
        let params = |route| WorkflowTeamPreviewParams {
            specialist_id: None,
            policy: Some(TeamPolicy {
                route,
                ..Default::default()
            }),
            mode: Mode::Analysis,
            template_id: saved.id.clone(),
            template_updated_at: saved.updated_at,
            cwd: f.cwd(),
            models: BTreeMap::new(),
        };
        let preview = f.core.preview_team(params(TeamRoute::Consult)).await;
        if eligible < 2 {
            assert!(preview.unwrap_err().message.contains("at least two"));
            // Bypass the picker and present an adaptive token with a consult policy.
            let refused = f
                .launch_with(&saved, Mode::Analysis, |start, _| {
                    start.policy = params(TeamRoute::Consult).policy;
                })
                .await
                .unwrap_err();
            assert!(refused.message.contains("at least two"));
            assert_eq!(f.script.lock().unwrap().sessions, 0);
            if eligible == 1 {
                for route in [TeamRoute::ParallelReview, TeamRoute::Delegate] {
                    f.core.preview_team(params(route)).await.unwrap();
                }
            }
        } else {
            let preview = preview.unwrap();
            assert_eq!(
                preview
                    .members
                    .iter()
                    .map(|m| m.role_id.as_str())
                    .collect::<Vec<_>>(),
                ["payment", "tests", "synthesis"]
            );
            let run = f
                .launch_with(&saved, Mode::Analysis, |s, _| {
                    s.policy = preview.policy;
                    s.preview = preview.token;
                    s.acknowledged = preview
                        .members
                        .iter()
                        .filter(|m| m.needs_confirmation)
                        .map(|m| m.role_id.clone())
                        .collect();
                })
                .await
                .unwrap();
            assert_eq!(ids(&run), ["payment", "tests", "synthesis"]);
            assert_eq!(run.steps[0].status, WorkflowStepStatus::Queued);
            assert_eq!(run.steps[1].status, WorkflowStepStatus::Queued);
            assert_eq!(run.steps[2].status, WorkflowStepStatus::Pending);
            f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
            let reports = f.received("Synthesis");
            assert_eq!(reports.len(), 1);
            assert!(reports[0].contains("ledger") && reports[0].contains("coverage"));
            assert!(f.received("Docs").is_empty() && f.received("Coordinator").is_empty());
        }
        draft = saved;
    }
}

#[tokio::test]
async fn every_specialist_is_consulted_without_a_planning_turn() {
    for route in [TeamRoute::Consult, TeamRoute::ParallelReview] {
        let f = fixture(&[
            ("Payment", &[Some("a")]),
            ("Tests", &[Some("b")]),
            ("Docs", &[Some("c")]),
            ("Synthesis", &[Some("result")]),
        ]);
        let run = f
            .with_policy(Mode::Analysis, route, TeamReview::UntilPass)
            .await;
        assert_eq!(ids(&run), ["payment", "tests", "docs", "synthesis"]);
        let done = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
        assert!(f.received("Coordinator").is_empty());
        assert_eq!(f.received("Synthesis").len(), 1);
        if route == TeamRoute::Consult {
            let message = &f.received("Synthesis")[0];
            assert!(message.contains("Proposal A") && message.contains("Proposal C"));
        }
        assert_eq!(done.team.unwrap().result_step.as_deref(), Some("synthesis"));
    }
}

#[tokio::test]
async fn dispatch_is_versioned_and_keeps_same_role_jobs_separate() {
    let plan = "private note\n```arco-plan\n{\"assignments\":[{\"role\":\"payment\",\"task\":\"Trace refunds\"},{\"role\":\"payment\",\"task\":\"Check retries\"}]}\n```";
    let f = fixture(&[
        ("Coordinator", &[Some(plan)]),
        ("Payment · 1", &[Some("a")]),
        ("Payment · 2", &[Some("b")]),
        ("Synthesis", &[Some("joined")]),
    ]);
    let run = f
        .with_policy(Mode::Analysis, TeamRoute::Delegate, TeamReview::UntilPass)
        .await;
    let waiting = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    assert_eq!(ids(&waiting), ["coordinator"]);
    f.core.workflows.book.lock().unwrap().runs.clear();
    let restored = f.core.workflow_run(&run.id).unwrap();
    assert_eq!(restored.team.unwrap().assignments.len(), 2);
    let decide = |decision, version| WorkflowDecideParams {
        run_id: run.id.clone(),
        step_id: "coordinator".into(),
        decision,
        note: None,
        run_version: Some(version),
    };
    assert!(
        f.core
            .decide_workflow(decide(WorkflowDecision::Approve, waiting.updated_at))
            .is_err()
    );
    assert!(
        f.core
            .decide_workflow(decide(WorkflowDecision::Dispatch, waiting.updated_at - 1))
            .is_err()
    );
    assert!(f.received("Payment · 1").is_empty());
    f.core
        .decide_workflow(decide(WorkflowDecision::Dispatch, waiting.updated_at))
        .unwrap();
    let done = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert_eq!(ids(&done), ["coordinator", "job-1", "job-2", "synthesis"]);
    let first = &f.received("Payment · 1")[0];
    assert!(
        first.contains("Trace refunds")
            && !first.contains("Check retries")
            && !first.contains("private note")
    );
    assert!(f.received("Payment · 2")[0].contains("Check retries"));
    assert_ne!(
        state(&done, "job-1").thread_id,
        state(&done, "job-2").thread_id
    );
    assert_eq!(f.received("Synthesis").len(), 1);
}

#[tokio::test]
async fn fourteen_checks_pass_before_acceptance_without_spending_any_send_backs() {
    let pass = verdict(true, &[]);
    let f = fixture(&[
        ("Author", &[Some("code")]),
        ("Verify", &[Some("ok")]),
        ("Review", &[Some(pass.as_str()); 14]),
    ]);
    let run = f
        .with_policy(
            Mode::Implementation,
            TeamRoute::Direct,
            TeamReview::Fixed(14),
        )
        .await;
    let done = f.wait(&run.id, accepting).await;
    assert_eq!(ids(&done), ["author", "verify", "review", "accept"]);
    assert!(f.received("Coordinator").is_empty());
    assert!(f.received("Review")[13].contains("14/14"));
    assert_eq!(state(&done, "review").send_back_used, 0);
    let team = done.team.unwrap();
    assert_eq!(team.review_records.len(), 14);
    assert_eq!(team.passed_reviews, 14);
}

#[tokio::test]
async fn changes_invalidate_every_pass_but_keep_the_history() {
    let pass = verdict(true, &[]);
    let fail = verdict(false, &[("author", "missing test")]);
    let f = fixture(&[
        ("Author", &[Some("code"), Some("new code")]),
        ("Verify", &[Some("ok"), Some("new ok")]),
        (
            "Review · 1",
            &[Some(&format!("topic-private\n{pass}")), Some(&pass)],
        ),
        ("Review", &[Some(&fail), Some(&pass)]),
    ]);
    let run = f
        .with_policy(
            Mode::Implementation,
            TeamRoute::Direct,
            TeamReview::Dimensions(vec!["ownership".into(), "regressions".into()]),
        )
        .await;
    let done = f.wait(&run.id, accepting).await;
    let first = f.received("Review · 1");
    let second = f.received("Review");
    assert!(
        first[0].contains("ownership")
            && second[0].contains("regressions")
            && first[1].contains("ownership")
    );
    assert!(
        !second[0].contains("topic-private")
            && second[0].contains("code")
            && second[0].contains("ok")
    );
    assert_ne!(
        state(&done, "review-topic-1").thread_id,
        state(&done, "review").thread_id
    );
    assert_eq!(state(&done, "review").send_back_used, 1);
    assert_eq!(
        done.team
            .unwrap()
            .review_records
            .iter()
            .map(|r| r.pass_index)
            .collect::<Vec<_>>(),
        [1, 2, 1, 2]
    );
}

#[test]
fn reject_invalid_policy_and_assignments() {
    for review in [
        TeamReview::Fixed(0),
        TeamReview::Fixed(101),
        TeamReview::Dimensions(vec!["a".into(), " a ".into()]),
    ] {
        assert!(
            policy::validate_policy(
                &TeamPolicy {
                    review,
                    ..Default::default()
                },
                Mode::Implementation
            )
            .is_err()
        );
    }
    assert!(
        policy::validate_policy(
            &TeamPolicy {
                route: TeamRoute::Direct,
                ..Default::default()
            },
            Mode::Analysis
        )
        .is_err()
    );
    for body in [
        r#"{"assignments":[["payment","Check refunds"]]}"#,
        r#"{"assignments":[{"role":"payment","task":"one","task":"two"}]}"#,
        r#"{"assignments":[{"role":"author","task":"write"}]}"#,
        r#"{"assignments":[{"role":"payment","task":" "}]}"#,
        r#"{"assignments":[{"role":"payment","task":"a"},{"role":"payment","task":"a"}]}"#,
    ] {
        assert!(
            policy::assignments(
                &format!("```arco-plan\n{body}\n```"),
                &["payment".into()],
                Mode::Analysis
            )
            .is_err()
        );
    }
}

#[tokio::test]
async fn topics_draw_from_one_budget_and_only_resume_when_extended() {
    let pass = verdict(true, &[]);
    let fail = verdict(false, &[("author", "fix")]);
    let f = fixture(&[
        ("Author", &[Some("first"), Some("second"), Some("third")]),
        ("Verify", &[Some("ok"); 3]),
        ("Review · 1", &[Some(&fail), Some(&pass), Some(&pass)]),
        ("Review", &[Some(&fail), Some(&pass)]),
    ]);
    let run = f
        .with_limit(
            Mode::Implementation,
            TeamRoute::Direct,
            TeamReview::Dimensions(vec!["correctness".into(), "testing".into()]),
            Some(1),
        )
        .await;
    let paused = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    assert_eq!(paused.attention[0].remedy, WorkflowRemedy::RaiseLimit);
    assert_eq!(f.received("Author").len(), 2);
    assert!(
        f.core
            .resume_workflow_step(WorkflowStepParams {
                run_id: run.id.clone(),
                step_id: "review".into(),
                not_delivered: None,
                run_version: Some(paused.updated_at),
            })
            .is_err()
    );
    f.core
        .set_workflow_limit(arco_proto::rpc::WorkflowSetLimitParams {
            run_id: run.id.clone(),
            step_id: "review-topic-1".into(),
            limit: 5,
            run_version: Some(paused.updated_at),
        })
        .unwrap();
    let done = f.wait(&run.id, accepting).await;
    assert_eq!(engine::step_of(&done, "review").send_back_limit, 5);
    assert_eq!(f.received("Author").len(), 3);
    assert_eq!(done.team.as_ref().unwrap().passed_reviews, 2);
    assert_eq!(done.team.as_ref().unwrap().send_back_notes.len(), 2);
    f.core.workflows.book.lock().unwrap().runs.clear();
    assert_eq!(
        f.core
            .workflow_run(&run.id)
            .unwrap()
            .team
            .unwrap()
            .passed_reviews,
        2
    );
}

#[tokio::test]
async fn one_review_waits_instead_of_automatically_revising() {
    let fail = verdict(false, &[("author", "show the missing test")]);
    let f = fixture(&[
        ("Author", &[Some("code")]),
        ("Verify", &[Some("ok")]),
        ("Review", &[Some(&fail)]),
    ]);
    let run = f
        .with_policy(Mode::Implementation, TeamRoute::Direct, TeamReview::Once)
        .await;
    let waiting = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    assert_eq!(waiting.attention[0].remedy, WorkflowRemedy::Decide);
    assert_eq!(state(&waiting, "review").send_back_used, 0);
    assert_eq!(f.received("Author").len(), 1);
    assert_eq!(
        state(&waiting, "accept").status,
        WorkflowStepStatus::Pending
    );
    assert_eq!(waiting.team.unwrap().review_records[0].verdict, "revise");
}

#[tokio::test]
async fn missing_pin_is_proposed_for_approval_and_all_roles_use_the_same_frozen_chat() {
    let proposal = "Plan\n```arco-plan\n{\"assignments\":[{\"role\":\"payment\",\"task\":\"Trace refunds\"}]}\n```";
    let f = fixture(&[
        ("", &[Some("Use the revised refund policy")]),
        ("Coordinator", &[Some(proposal)]),
        ("Payment · 1", &[Some("a")]),
        ("Docs · 2", &[Some("b")]),
        ("Synthesis", &[Some("joined")]),
    ]);
    let parent = origin(&f).await;
    let mut template = team_template();
    template.team.as_mut().unwrap().required_specialists = Some(vec!["docs".into()]);
    let saved = f.save_team(template);
    let policy = TeamPolicy {
        route: TeamRoute::Delegate,
        ..Default::default()
    };
    let preview = f
        .core
        .preview_team(WorkflowTeamPreviewParams {
            specialist_id: None,
            policy: Some(policy.clone()),
            mode: Mode::Analysis,
            template_id: saved.id.clone(),
            template_updated_at: saved.updated_at,
            cwd: f.cwd(),
            models: Default::default(),
        })
        .await
        .unwrap();
    let run = f
        .launch_with(&saved, Mode::Analysis, |s, _| {
            s.origin_thread_id = Some(parent);
            s.include_origin_context = Some(true);
            s.policy = Some(policy);
            s.preview = preview.token;
            s.acknowledged = preview
                .members
                .iter()
                .filter(|m| m.needs_confirmation)
                .map(|m| m.role_id.clone())
                .collect();
        })
        .await
        .unwrap();
    let waiting = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    let assignments = &waiting.team.as_ref().unwrap().assignments;
    assert_eq!(
        assignments
            .iter()
            .map(|a| a.role.as_str())
            .collect::<Vec<_>>(),
        ["payment", "docs"]
    );
    assert!(f.received("Docs · 2").is_empty());
    f.core
        .decide_workflow(WorkflowDecideParams {
            run_id: run.id.clone(),
            step_id: "coordinator".into(),
            decision: WorkflowDecision::Dispatch,
            note: None,
            run_version: Some(waiting.updated_at),
        })
        .unwrap();
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    for role in ["Coordinator", "Payment · 1", "Docs · 2", "Synthesis"] {
        assert_eq!(
            f.received(role)[0]
                .matches("Use the revised refund policy")
                .count(),
            1,
            "{role}"
        );
    }
}

#[tokio::test]
async fn launch_only_exchange_in_implementation_finishes_before_author() {
    let agree = verdict(true, &[]);
    let f = fixture(&[
        (
            "Coordinator",
            &[Some(&plan("choose", &["payment", "tests"]))],
        ),
        ("Payment", &[Some("report A")]),
        ("Tests", &[Some("report B")]),
        ("Synthesis", &[Some(&agree)]),
        ("Author", &[Some("code")]),
        ("Verify", &[Some("ok")]),
        ("Review", &[Some(&agree)]),
    ]);
    let run = f
        .configured(
            Mode::Implementation,
            TeamPolicy {
                consensus: Some(true),
                ..Default::default()
            },
        )
        .await;
    let done = f.wait(&run.id, accepting).await;
    assert_eq!(
        ids(&done),
        [
            "coordinator",
            "payment",
            "tests",
            "synthesis",
            "author",
            "verify",
            "review",
            "accept"
        ]
    );
    assert!(f.received("Author")[0].contains("Reviewed."));
    assert_eq!(
        f.core
            .saved_template("team")
            .unwrap()
            .unwrap()
            .team
            .unwrap()
            .consensus,
        None
    );
}
