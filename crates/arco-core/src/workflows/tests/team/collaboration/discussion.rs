use super::*;

#[tokio::test]
async fn ux_audit_peer_reports() {
    let disagree = verdict(false, &[("P1", "Recheck A."), ("P2", "Recheck B.")]);
    let agree = verdict(true, &[]);
    let long = |marker: &str| format!("{}{marker}{}", "e".repeat(5000), "n".repeat(5000));
    for reverse in [false, true] {
        let f = fixture(&[
            (
                "Coordinator",
                &[Some(&plan("Choose", &["payment", "tests"]))],
            ),
            ("Payment", &[Some(&long("A_UNIQUE_MID")), Some("new A")]),
            ("Tests", &[Some(&long("B_UNIQUE_MID")), Some("new B")]),
            ("Synthesis", &[Some(&disagree), Some(&agree)]),
        ]);
        let mut template = team_template();
        let team = template.team.as_mut().unwrap();
        team.consensus = Some(true);
        if reverse {
            team.specialists.swap(0, 1);
        }
        let saved = f.save_team(template);
        let run = f
            .launch_with(&saved, Mode::Analysis, |_, _| {})
            .await
            .unwrap();
        f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
        let payment = &f.received("Payment")[1];
        let tests = &f.received("Tests")[1];
        assert!(payment.contains("B_UNIQUE_MID") && !payment.contains("A_UNIQUE_MID"));
        assert!(tests.contains("A_UNIQUE_MID") && !tests.contains("B_UNIQUE_MID"));
        let revised = &f.received("Synthesis")[1];
        assert!(revised.contains("new A") && revised.contains("new B"));
        assert!(!revised.contains("UNIQUE_MID"));
    }
}

#[tokio::test]
async fn exhausted_specialist_pauses_all_disputes_without_recording_unsent_feedback() {
    let first = verdict(false, &[("P1", "Verify the refund.")]);
    let both = verdict(
        false,
        &[
            ("P1", "Explain the reversal."),
            ("P2", "Check retry coverage."),
        ],
    );
    let f = fixture(&[
        (
            "Coordinator",
            &[Some(&plan("Choose", &["payment", "tests"]))],
        ),
        ("Payment", &[Some("payment"), Some("updated payment")]),
        ("Tests", &[Some("coverage")]),
        ("Synthesis", &[Some(&first), Some(&both)]),
    ]);
    let run = f
        .configured(
            Mode::Analysis,
            TeamPolicy {
                consensus: Some(true),
                specialist_limits: Some(BTreeMap::from([("payment".into(), 1)])),
                ..Default::default()
            },
        )
        .await;
    let paused = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    let attention = &paused.attention[0];
    assert_eq!(attention.step_id, "synthesis");
    assert_eq!(attention.remedy, WorkflowRemedy::Decide);
    for detail in [
        "Payment",
        "1/1",
        "Explain the reversal.",
        "Tests",
        "0/3",
        "Check retry coverage.",
    ] {
        assert!(attention.reason.contains(detail), "{}", attention.reason);
    }
    assert_eq!(state(&paused, "synthesis").send_back_used, 1);
    assert_eq!(state(&paused, "payment").sent_back, 1);
    assert_eq!(state(&paused, "tests").sent_back, 0);
    assert!(paused.steps.iter().all(|s| s.feedback.is_empty()));
    let notes = &paused.team.as_ref().unwrap().send_back_notes;
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].comments, ["Verify the refund."]);
    assert_eq!(f.received("Payment").len(), 2);
    assert_eq!(f.received("Tests").len(), 1);
}

#[tokio::test]
async fn extending_a_review_topic_only_changes_the_shared_reviewer_budget() {
    let discuss = verdict(false, &[("P1", "Check payment.")]);
    let revise = verdict(false, &[("author", "Fix this.")]);
    let pass = verdict(true, &[]);
    let f = fixture(&[
        (
            "Coordinator",
            &[Some(&plan("Choose", &["payment", "tests"]))],
        ),
        ("Payment", &[Some("a"); 3]),
        ("Tests", &[Some("b")]),
        ("Synthesis", &[Some(&discuss), Some(&discuss), Some(&pass)]),
        ("Author", &[Some("code"); 3]),
        ("Verify", &[Some("ok"); 3]),
        ("Review · 1", &[Some(&revise), Some(&pass), Some(&pass)]),
        ("Review", &[Some(&revise), Some(&pass)]),
    ]);
    let run = f
        .configured(
            Mode::Implementation,
            TeamPolicy {
                consensus: Some(true),
                review: TeamReview::Dimensions(vec!["correctness".into(), "coverage".into()]),
                max_revisions: Some(1),
                ..Default::default()
            },
        )
        .await;
    let paused = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    assert_eq!(paused.attention[0].step_id, "review");
    assert_eq!(paused.attention[0].remedy, WorkflowRemedy::RaiseLimit);
    assert_eq!(state(&paused, "synthesis").send_back_used, 2);
    assert_eq!(state(&paused, "review-topic-1").send_back_used, 1);
    assert_eq!(state(&paused, "review").send_back_used, 0);
    let set = |run: &WorkflowRun, step: &str, limit| WorkflowSetLimitParams {
        run_id: run.id.clone(),
        step_id: step.into(),
        limit,
        run_version: Some(run.updated_at),
    };
    assert!(
        f.core
            .set_workflow_limit(set(&paused, "review", 0))
            .is_err()
    );
    let waiting = f
        .core
        .set_workflow_limit(set(&paused, "accept", 4))
        .unwrap();
    assert_eq!(waiting.attention, paused.attention);
    f.core
        .set_workflow_limit(set(&waiting, "review-topic-1", 2))
        .unwrap();
    let ready = f.wait(&run.id, accepting).await;
    for id in ["review-topic-1", "review"] {
        assert_eq!(engine::step_of(&ready, id).send_back_limit, 2);
        assert_eq!(state(&ready, id).send_back_used, 1);
    }
    assert_eq!(
        engine::step_of(&ready, "synthesis").send_back_limit,
        MAX_LIMIT
    );
    assert_eq!(engine::step_of(&ready, "payment").send_back_limit, 3);
    assert_eq!(engine::step_of(&ready, "accept").send_back_limit, 4);
    assert_eq!(state(&ready, "accept").send_back_used, 0);
    assert!(f.received("Author")[2].contains("2/2"));
}

#[tokio::test]
async fn second_delegated_assignment_obeys_discussion_and_the_original_specialist_limit() {
    for discuss in [true, false] {
        let proposal = "```arco-plan\n{\"assignments\":[{\"role\":\"payment\",\"task\":\"Trace refunds\"}]}\n```";
        let both = verdict(false, &[("P1", "Check refunds."), ("P2", "Check retries.")]);
        let pass = verdict(true, &[]);
        let f = fixture(&[
            ("Coordinator", &[Some(proposal)]),
            ("Payment · 1", &[None]),
            ("Payment · 2", &[Some("retry report")]),
            ("Synthesis", &[Some(&both)]),
            ("Author", &[Some("code")]),
            ("Verify", &[Some("ok")]),
            ("Review", &[Some(&pass)]),
        ]);
        let run = f
            .configured(
                Mode::Implementation,
                TeamPolicy {
                    route: TeamRoute::Delegate,
                    consensus: Some(discuss),
                    specialist_limits: Some(BTreeMap::from([("payment".into(), 1)])),
                    ..Default::default()
                },
            )
            .await;
        let decide = |run: &WorkflowRun, step: &str, decision| {
            f.core.decide_workflow(WorkflowDecideParams {
                run_id: run.id.clone(),
                step_id: step.into(),
                decision,
                note: None,
                run_version: Some(run.updated_at),
            })
        };
        let ready = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
        decide(&ready, "coordinator", WorkflowDecision::Dispatch).unwrap();
        let active = f
            .wait(&run.id, |r| {
                state(r, "job-1").status == WorkflowStepStatus::Running
            })
            .await;
        assert!(!ids(&active).contains(&"synthesis"));
        let add = |role: &str, task: &str| WorkflowDecision::AddTask {
            role: role.into(),
            task: task.into(),
        };
        assert!(decide(&active, "author", add("job-1", "No nested jobs")).is_err());
        assert!(decide(&active, "author", add("payment", &"x".repeat(2049))).is_err());
        decide(&active, "author", add("payment", "Check retries")).unwrap();
        let joined = f
            .wait(&run.id, |r| {
                state(r, "extra-2").status == WorkflowStepStatus::Done
            })
            .await;
        let join = if discuss { "synthesis" } else { "author" };
        assert_eq!(engine::predecessors(&joined, join), ["job-1", "extra-2"]);
        assert_eq!(engine::step_of(&joined, "extra-2").send_back_limit, 1);
        assert!(f.received("Synthesis").is_empty() && f.received("Author").is_empty());
        let sink = f.script.lock().unwrap().sinks["session-2"].clone();
        end_turn(&sink, "session-2-1", "refund report");
        if discuss {
            let paused = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
            assert_eq!(engine::predecessors(&paused, "author"), ["synthesis"]);
            assert_eq!(
                engine::step_of(&paused, "synthesis").send_back,
                ["job-1", "extra-2"]
            );
            let reports = &f.received("Synthesis")[0];
            assert!(reports.contains("refund report") && reports.contains("retry report"));
            assert_eq!(paused.attention[0].step_id, "synthesis");
            assert_eq!(paused.attention[0].remedy, WorkflowRemedy::Decide);
            assert!(paused.attention[0].reason.contains("Payment · 1"));
            assert!(paused.attention[0].reason.contains("Payment · 2"));
            assert!(paused.team.as_ref().unwrap().send_back_notes.is_empty());
            assert!(paused.send_backs.is_empty());
            assert!(f.received("Author").is_empty());
            decide(&paused, "synthesis", WorkflowDecision::Approve).unwrap();
        }
        f.wait(&run.id, accepting).await;
        assert_eq!(f.received("Synthesis").len(), usize::from(discuss));
        let author = &f.received("Author")[0];
        if discuss {
            assert!(author.contains("Reviewed.") && !author.contains("retry report"));
        } else {
            assert!(author.contains("refund report") && author.contains("retry report"));
        }
    }
}
