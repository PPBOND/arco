use super::*;
#[cfg(windows)]
#[tokio::test]
async fn consecutive_review_checks_reuse_only_an_unchanged_tree() {
    use crate::workflows::{evidence, review_watch};
    let f = fixture(&[]);
    git(&f, &["init", "-q"]);
    let file = f.project.path().join("pending.rs");
    std::fs::write(&file, "A").unwrap();
    let cwd = f.cwd();
    let cwd = crate::files::directory(std::path::Path::new(&cwd)).unwrap();
    let cwd = cwd.to_str().unwrap();
    let read = |eligible: &mut bool| evidence::scan(cwd, None, eligible).map(|v| v.fingerprint);
    let cache = review_watch::Cache::default();
    let original = read(&mut false).unwrap();
    assert_eq!(
        cache
            .check(std::path::Path::new(cwd), &original, read)
            .unwrap(),
        original
    );
    assert_eq!(
        cache
            .check(std::path::Path::new(cwd), &original, |_| panic!(
                "redundant scan"
            ))
            .unwrap(),
        original
    );
    let mtime = file.metadata().unwrap().modified().unwrap();
    std::fs::write(&file, "B").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let modified = cache
        .check(std::path::Path::new(cwd), &original, read)
        .unwrap();
    assert_ne!(original, modified);
    cache
        .check(std::path::Path::new(cwd), &modified, read)
        .unwrap();
    git(&f, &["add", "pending.rs"]);
    let staged = cache
        .check(std::path::Path::new(cwd), &modified, read)
        .unwrap();
    assert_ne!(modified, staged);
    cache
        .check(std::path::Path::new(cwd), &staged, read)
        .unwrap();
    std::fs::rename(&file, f.project.path().join("renamed.rs")).unwrap();
    assert_ne!(
        staged,
        cache
            .check(std::path::Path::new(cwd), &staged, read)
            .unwrap()
    );
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    assert!(evidence::scan(cwd, Some(stop), &mut false).is_err());
}

#[tokio::test]
async fn a_published_approval_hint_never_overrides_a_later_decision() {
    let f = fixture(&[
        ("Author", &[Some("done")]),
        ("Verify", &[Some("ok")]),
        ("Review", &[Some(&verdict(true, &[]))]),
    ]);
    let run = f
        .with_policy(
            Mode::Implementation,
            TeamRoute::Direct,
            TeamReview::Fixed(1),
        )
        .await;
    let waiting = f.wait(&run.id, accepting).await;
    let hint = f
        .core
        .workflows
        .book
        .lock()
        .unwrap()
        .last_decision
        .clone()
        .unwrap();
    assert_eq!(hint.run().updated_at, waiting.updated_at);
    let request = decision(&waiting, "accept", WorkflowDecision::AcceptReport);
    let done = f.core.decide_workflow(request.clone()).unwrap();
    assert_eq!(done.status, WorkflowRunStatus::Done);
    assert!(
        f.core
            .workflows
            .book
            .lock()
            .unwrap()
            .last_decision
            .is_none()
    );
    f.core.workflows.book.lock().unwrap().last_decision = Some(hint);
    assert!(f.core.decide_workflow(request).is_err());
    assert_eq!(
        f.core.workflow_run(&run.id).unwrap().updated_at,
        done.updated_at
    );
}
#[test]
fn staged_and_untracked_contents_are_both_bound_but_ignored_output_is_not() {
    let f = fixture(&[]);
    git(&f, &["init", "-q"]);
    let file = f.project.path().join("file.rs");
    std::fs::write(f.project.path().join(".gitignore"), "output.log\n").unwrap();
    std::fs::write(&file, "A").unwrap();
    git(&f, &["add", "file.rs"]);
    std::fs::write(&file, "B").unwrap();
    let read = || {
        crate::workflows::evidence::snapshot(&f.cwd())
            .unwrap()
            .fingerprint
    };
    let original = read();
    std::fs::write(f.project.path().join("output.log"), "ignored").unwrap();
    assert_eq!(original, read());
    git(&f, &["add", "file.rs"]);
    let staged = read();
    assert_ne!(original, staged);
    std::fs::write(f.project.path().join("untracked.md"), "new").unwrap();
    assert_ne!(staged, read());
}

#[cfg(windows)]
#[tokio::test]
async fn stop_terminates_the_confirmed_host_check() {
    let f = fixture(&[("Author", &[Some("done")]), ("Verify", &[Some("ok")])]);
    let command=serde_json::to_string(&["pwsh.exe","-NoProfile","-NonInteractive","-Command",
        "Set-Content -LiteralPath started -Value ready; Start-Sleep -Milliseconds 1500; Set-Content -LiteralPath finished -Value done"]).unwrap();
    let run = f
        .configured(
            Mode::Implementation,
            TeamPolicy {
                route: TeamRoute::Direct,
                check: Some(command),
                ..Default::default()
            },
        )
        .await;
    tokio::time::timeout(Duration::from_secs(15), async {
        while !f.project.path().join("started").is_file() {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
    f.core.stop_workflow(&run.id).unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!f.project.path().join("finished").exists());
    assert!(f.received("Review").is_empty());
    assert_eq!(
        f.core.workflow_run(&run.id).unwrap().status,
        WorkflowRunStatus::Stopped
    );
}

#[tokio::test]
async fn command_failure_can_retry_on_the_updated_workspace() {
    let f = fixture(&[
        ("Author", &[Some("done")]),
        ("Verify", &[Some("ok"); 2]),
        ("Review", &[Some(&verdict(true, &[]))]),
    ]);
    git(&f, &["init", "-q"]);
    let run = f
        .configured(
            Mode::Implementation,
            TeamPolicy {
                route: TeamRoute::Direct,
                check: Some("git ls-files --error-unmatch ready.rs".into()),
                ..Default::default()
            },
        )
        .await;
    let failed = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    assert!(
        failed
            .team
            .as_ref()
            .unwrap()
            .evidence
            .as_ref()
            .unwrap()
            .failure
            .is_some()
    );
    std::fs::write(f.project.path().join("ready.rs"), "ready").unwrap();
    git(&f, &["add", "ready.rs"]);
    f.core
        .resume_workflow_step(resume_msg(&run.id, "verify", Some(failed.updated_at)))
        .unwrap();
    let ready = f.wait(&run.id, accepting).await;
    assert_eq!(
        ready
            .team
            .as_ref()
            .unwrap()
            .evidence
            .as_ref()
            .unwrap()
            .exit_code,
        Some(0)
    );
    assert_eq!(f.received("Author").len(), 1);
    assert_eq!(f.received("Verify").len(), 2);
    assert_eq!(f.received("Review").len(), 1);
}
fn resume_msg(id: &str, step: &str, version: Option<i64>) -> WorkflowStepParams {
    WorkflowStepParams {
        run_id: id.into(),
        step_id: step.into(),
        not_delivered: None,
        run_version: version,
    }
}
fn decision(run: &WorkflowRun, step: &str, choice: WorkflowDecision) -> WorkflowDecideParams {
    WorkflowDecideParams {
        run_id: run.id.clone(),
        step_id: step.into(),
        decision: choice,
        note: Some("Please revise".into()),
        run_version: Some(run.updated_at),
    }
}

fn git(f: &Fixture, argv: &[&str]) {
    let out = std::process::Command::new("git")
        .current_dir(f.project.path())
        .args(argv)
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", out);
}
#[tokio::test]
async fn stale_limit_extension_two_devices() {
    let fail = verdict(false, &[("author", "not solved")]);
    let f = fixture(&[
        ("Author", &[Some("v1"), Some("v2")]),
        ("Verify", &[Some("ok"); 2]),
        ("Review", &[Some(fail.as_str()); 2]),
    ]);
    let r = f
        .with_limit(
            Mode::Implementation,
            TeamRoute::Direct,
            TeamReview::UntilPass,
            Some(0),
        )
        .await;
    let v1 = f.wait(&r.id, is(WorkflowRunStatus::NeedsAttention)).await;
    assert_eq!(v1.attention[0].remedy, WorkflowRemedy::RaiseLimit);
    let inc = |version| arco_proto::rpc::WorkflowSetLimitParams {
        run_id: r.id.clone(),
        step_id: "review".into(),
        limit: 1,
        run_version: version,
    };
    assert!(f.core.set_workflow_limit(inc(None)).is_err());
    f.core.set_workflow_limit(inc(Some(v1.updated_at))).unwrap();
    let v2 = f
        .wait(&r.id, |r| {
            r.status == WorkflowRunStatus::NeedsAttention && state(r, "review").send_back_used == 1
        })
        .await;
    assert_eq!(v2.attention[0].remedy, WorkflowRemedy::RaiseLimit);
    assert!(f.core.set_workflow_limit(inc(Some(v1.updated_at))).is_err());
    assert!(
        f.core
            .resume_workflow_step(resume_msg(&r.id, "review", Some(v2.updated_at)))
            .is_err()
    );
    assert_eq!(f.received("Author").len(), 2);
}
#[tokio::test]

async fn stale_resume_after_a_different_pause() {
    let block = "\n```arco-review\n{\"pass\":false,\"blocked\":\"ci unavailable\"}\n```";
    let fail = verdict(false, &[("author", "change code")]);
    let pass = verdict(true, &[]);
    let f = fixture(&[
        ("Author", &[Some("v1"), Some("v2")]),
        ("Verify", &[Some("bad"), Some("ok"), Some("ok")]),
        ("Review", &[Some(block), Some(&fail), Some(&pass)]),
    ]);
    let r = f
        .with_limit(
            Mode::Implementation,
            TeamRoute::Direct,
            TeamReview::UntilPass,
            Some(0),
        )
        .await;
    let first = f.wait(&r.id, is(WorkflowRunStatus::NeedsAttention)).await;
    assert_eq!(first.attention[0].remedy, WorkflowRemedy::Continue);
    let old = resume_msg(&r.id, "review", Some(first.updated_at));
    assert!(
        f.core
            .resume_workflow_step(resume_msg(&r.id, "review", None))
            .is_err()
    );
    f.core.resume_workflow_step(old.clone()).unwrap();
    f.wait(&r.id, |r| {
        r.attention
            .iter()
            .any(|a| a.remedy == WorkflowRemedy::RaiseLimit)
    })
    .await;
    assert!(f.core.resume_workflow_step(old).is_err());
    assert_eq!(f.received("Author").len(), 1);
}
#[tokio::test]
async fn fourteen_passes_are_bound_to_the_checked_code() {
    let pass = verdict(true, &[]);
    let mut replies = [Some(pass.as_str()); 28];
    replies[13] = None;
    let f = fixture(&[
        ("Author", &[Some("A")]),
        ("Verify", &[Some("ok"); 2]),
        ("Review", &replies),
    ]);
    let path = f.project.path().join("order.txt");
    git(&f, &["init", "-q"]);
    std::fs::write(&path, "A").unwrap();
    git(&f, &["add", "order.txt"]);
    let run = f
        .with_policy(
            Mode::Implementation,
            TeamRoute::Direct,
            TeamReview::Fixed(14),
        )
        .await;
    f.wait(&run.id, |r| {
        state(r, "review").status == WorkflowStepStatus::Running && state(r, "review").rounds == 14
    })
    .await;
    std::fs::write(&path, "B").unwrap();
    let sink = f.script.lock().unwrap().sinks["session-3"].clone();
    end_turn(&sink, "session-3-14", &pass);
    let invalid = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    assert_eq!(invalid.attention[0].step_id, "verify");
    assert_eq!(invalid.team.as_ref().unwrap().passed_reviews, 0);
    f.core
        .resume_workflow_step(resume_msg(&run.id, "verify", Some(invalid.updated_at)))
        .unwrap();
    let waiting = f.wait(&run.id, accepting).await;
    assert_eq!(waiting.team.as_ref().unwrap().passed_reviews, 14);
    assert_eq!(f.received("Verify").len(), 2);
    std::fs::write(&path, "C").unwrap();
    assert!(
        f.core
            .decide_workflow(decision(&waiting, "accept", WorkflowDecision::AcceptReport))
            .is_err()
    );
    let stale = f.core.workflow_run(&run.id).unwrap();
    assert_eq!(stale.attention[0].step_id, "verify");
    assert_eq!(stale.team.unwrap().passed_reviews, 0);
}
#[tokio::test]
async fn invalid_verdict_is_not_a_pass_and_report_requires_acknowledgement() {
    let result = format!("{}\nFINAL_TEST_EXIT_101", "好".repeat(2000));
    let f = fixture(&[
        ("Author", &[Some("done")]),
        ("Verify", &[Some(&result)]),
        ("Review", &[Some("no verdict"), Some(&verdict(true, &[]))]),
    ]);
    let run = f
        .with_policy(
            Mode::Implementation,
            TeamRoute::Direct,
            TeamReview::Fixed(1),
        )
        .await;
    let d = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    assert!(
        d.team
            .as_ref()
            .unwrap()
            .truncated
            .iter()
            .any(|s| s == "verify")
    );
    assert!(f.received("Review")[0].contains("FINAL_TEST_EXIT_101"));
    assert!(
        f.core
            .decide_workflow(decision(&d, "review", WorkflowDecision::Approve))
            .is_err()
    );
    f.core
        .resume_workflow_step(resume_msg(&run.id, "review", Some(d.updated_at)))
        .unwrap();
    let ready = f.wait(&run.id, accepting).await;
    assert_eq!(ready.team.as_ref().unwrap().passed_reviews, 1);
    assert!(
        f.core
            .decide_workflow(decision(&ready, "accept", WorkflowDecision::Approve))
            .is_err()
    );
    assert_eq!(
        f.core
            .decide_workflow(decision(&ready, "accept", WorkflowDecision::AcceptReport))
            .unwrap()
            .status,
        WorkflowRunStatus::Done
    );
}
#[tokio::test]
async fn real_host_exit_is_required_and_diff_selects_topics() {
    for success in [false, true] {
        let pass = verdict(true, &[]);
        let f = fixture(&[
            ("Author", &[Some("done")]),
            ("Verify", &[Some("claimed success")]),
            ("Review", &[Some(pass.as_str()); 2]),
        ]);
        git(&f, &["init", "-q"]);
        std::fs::write(f.project.path().join("view.tsx"), "a").unwrap();
        std::fs::write(f.project.path().join("check.rs"), "b").unwrap();
        let run = f
            .configured(
                Mode::Implementation,
                TeamPolicy {
                    route: TeamRoute::Direct,
                    review: TeamReview::ByDiff,
                    check: Some(
                        if success {
                            "git --version"
                        } else {
                            "git rev-parse --verify HEAD"
                        }
                        .into(),
                    ),
                    ..Default::default()
                },
            )
            .await;
        let ready = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
        let evidence = ready.team.as_ref().unwrap().evidence.as_ref().unwrap();
        assert_eq!(evidence.exit_code.unwrap() == 0, success);
        assert_eq!(evidence.topics, ["implementation", "ui"]);
        assert!(state(&ready, "verify").metrics.is_some());
        if success {
            assert_eq!(f.received("Review").len(), 2);
            assert!(f.received("Review")[1].contains("2/2"));
            assert!(
                f.core
                    .decide_workflow(decision(&ready, "accept", WorkflowDecision::AcceptReport))
                    .is_err()
            );
            assert_eq!(
                f.core
                    .decide_workflow(decision(&ready, "accept", WorkflowDecision::Approve))
                    .unwrap()
                    .status,
                WorkflowRunStatus::Done
            );
        } else {
            assert!(f.received("Review").is_empty());
            assert_eq!(ready.attention[0].step_id, "verify");
            assert!(
                f.core
                    .decide_workflow(decision(&ready, "accept", WorkflowDecision::Approve))
                    .is_err()
            );
            f.core
                .decide_workflow(decision(&ready, "verify", WorkflowDecision::SendBack))
                .unwrap();
        }
    }
}
#[tokio::test]
async fn parallel_writers_wait_for_user_integration() {
    let f = fixture(&[
        ("Author · 1", &[Some("left")]),
        ("Author · 2", &[Some("right")]),
        ("Author", &[Some("joined")]),
        ("Verify", &[Some("ok")]),
        ("Review", &[Some(&verdict(true, &[]))]),
    ]);
    git(&f, &["init", "-q"]);
    git(
        &f,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "fixture",
        ],
    );
    let run = f
        .configured(
            Mode::Implementation,
            TeamPolicy {
                route: TeamRoute::Direct,
                writers: Some(vec!["first".into(), "second".into()]),
                ..Default::default()
            },
        )
        .await;
    let ready = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    assert_eq!(
        state(&ready, "author").status,
        WorkflowStepStatus::AwaitingDecision
    );
    let left = state(&ready, "writer-1").cwd.as_ref().unwrap();
    let right = state(&ready, "writer-2").cwd.as_ref().unwrap();
    assert_ne!(left, right);
    assert!(std::path::Path::new(left).join(".git").exists());
    assert!(f.received("Author").is_empty());
    f.core.workflows.book.lock().unwrap().runs.clear();
    let restored = f.core.workflow_run(&run.id).unwrap();
    assert_eq!(state(&restored, "writer-1").cwd.as_ref(), Some(left));
    assert_eq!(
        state(&restored, "author").status,
        WorkflowStepStatus::AwaitingDecision
    );
    assert!(
        f.core
            .decide_workflow(decision(&ready, "author", WorkflowDecision::Approve))
            .is_err()
    );
    f.core
        .decide_workflow(decision(&ready, "author", WorkflowDecision::Integrate))
        .unwrap();
    f.wait(&run.id, accepting).await;
    assert!(f.received("Author")[0].contains(left));
}
#[tokio::test]
async fn incremental_dispatch_joins_once() {
    let plan =
        "```arco-plan\n{\"assignments\":[{\"role\":\"payment\",\"task\":\"Trace refunds\"}]}\n```";
    let f = fixture(&[
        ("Coordinator", &[Some(plan)]),
        ("Payment · 1", &[None]),
        ("Payment · 2", &[Some("retry report")]),
        ("Synthesis", &[Some("joined")]),
    ]);
    let run = f
        .with_policy(Mode::Analysis, TeamRoute::Delegate, TeamReview::UntilPass)
        .await;
    let ready = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    f.core
        .decide_workflow(decision(&ready, "coordinator", WorkflowDecision::Dispatch))
        .unwrap();
    let active = f
        .wait(&run.id, |r| {
            state(r, "job-1").status == WorkflowStepStatus::Running
        })
        .await;
    let add = decision(
        &active,
        "synthesis",
        WorkflowDecision::AddTask {
            role: "payment".into(),
            task: "test retries".into(),
        },
    );
    f.core.decide_workflow(add.clone()).unwrap();
    assert!(f.core.decide_workflow(add).is_err());
    f.wait(&run.id, |r| {
        state(r, "extra-2").status == WorkflowStepStatus::Done
    })
    .await;
    assert!(f.received("Synthesis").is_empty());
    let stored = store::load_run(&f.core.home, &run.id).unwrap().unwrap().0;
    assert_eq!(state(&stored, "extra-2").status, WorkflowStepStatus::Done);
    assert!(!f.received("Payment · 2")[0].contains("Trace refunds"));
    let sink = f.script.lock().unwrap().sinks["session-2"].clone();
    end_turn(&sink, "session-2-1", "refund report");
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert_eq!(f.received("Synthesis").len(), 1);
    assert!(f.received("Synthesis")[0].contains("retry report"));
}
