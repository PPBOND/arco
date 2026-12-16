use super::*;

#[tokio::test]
async fn new_worktrees_live_in_arco_home_and_list_with_their_repository() {
    let temp = tempfile::tempdir().unwrap();
    let root = files::normalize(temp.path());
    let repo = root.join("repo");
    let plain = root.join("plain");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&plain).unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(&repo)
            .args([
                "-c",
                "user.name=Arco Test",
                "-c",
                "user.email=test@arco.invalid",
            ])
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "first"]);
    let head = git(&["rev-parse", "HEAD"]);
    check_worktree_location(root, plain, &repo, head).await
}

async fn check_worktree_location(root: PathBuf, plain: PathBuf, repo: &Path, head: String) {
    let core = Core::new(
        Home::open(root.join(".arco"), root.clone()).unwrap(),
        Registry::default(),
    );

    assert_eq!(
        core.git_branches(&plain, false).await.unwrap(),
        GitBranchesResult::default()
    );
    let branches = core.git_branches(repo, false).await.unwrap();
    assert!(branches.is_repo);
    assert_eq!(branches.current.as_deref(), Some("main"));
    let error = core
        .create_worktree(CreateWorktreeParams {
            cwd: plain.to_string_lossy().into_owned(),
            base: None,
        })
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::BadRequest);

    let created = core
        .create_worktree(CreateWorktreeParams {
            cwd: repo.to_string_lossy().into_owned(),
            base: None,
        })
        .await
        .unwrap();
    assert_eq!(created.head, head);
    let path = PathBuf::from(&created.path);
    assert_eq!(path.file_name().unwrap(), "repo");
    let slot = path.parent().unwrap();
    assert_eq!(slot.parent().unwrap(), root.join(".arco").join("worktrees"));
    assert_eq!(slot.file_name().unwrap().len(), 4);
    let listed = core.worktrees(repo, false).await.unwrap();
    assert_eq!(
        listed.main_root.as_deref(),
        Some(repo.to_string_lossy().as_ref())
    );
    assert!(
        listed
            .worktrees
            .iter()
            .any(|worktree| worktree.path == created.path && worktree.detached)
    );
    let from_worktree = core.worktrees(&path, false).await.unwrap();
    assert_eq!(from_worktree.main_root, listed.main_root);
}

#[tokio::test]
async fn commit_notes_stay_with_their_commit_and_side() {
    let temp = tempfile::tempdir().unwrap();
    let root = files::normalize(temp.path());
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(&repo)
            .args([
                "-c",
                "user.name=Arco Test",
                "-c",
                "user.email=test@arco.invalid",
            ])
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "first"]);
    let first = git(&["rev-parse", "HEAD"]);
    std::fs::write(repo.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    git(&["commit", "-q", "-am", "second"]);
    let second = git(&["rev-parse", "HEAD"]);
    let core = Core::new(
        Home::open(root.join(".arco"), root.clone()).unwrap(),
        Registry::default(),
    );
    let cwd = repo.to_string_lossy().into_owned();
    check_commit_reviews(&cwd, &second, &repo, &core, &first).await;
    let diff = |id: &str| GitCommitDiffParams {
        cwd: cwd.clone(),
        id: id.to_owned(),
        path: "a.txt".into(),
        old_path: None,
    };
    let notes = core
        .git_commit_diff(&repo, diff(&second), false)
        .await
        .unwrap()
        .notes;
    assert_eq!(notes.len(), 2);
    let notes = core
        .git_commit_diff(&repo, diff(&first), false)
        .await
        .unwrap()
        .notes;
    assert!(notes.is_empty());
}

async fn check_commit_reviews(cwd: &str, second: &str, repo: &Path, core: &Arc<Core>, first: &str) {
    let save = |id: &str, side, line, snapshot: &str| ReviewSaveParams {
        cwd: cwd.to_owned(),
        path: "a.txt".into(),
        old_path: None,
        id: id.repeat(16),
        snapshot: snapshot.into(),
        side,
        start_line: line,
        end_line: line,
        context_line: None,
        text: "why".into(),
        commit: Some(second.to_owned()),
    };
    let dir = Some(repo.to_owned());
    for (id, side) in [("01", ReviewSide::New), ("02", ReviewSide::Old)] {
        let note = core
            .save_review(dir.clone(), save(id, side, 2, second), false)
            .await
            .unwrap();
        assert_eq!(
            (note.path.as_str(), note.snapshot.as_str()),
            ("a.txt", second)
        );
    }
    for rejected in [
        save("03", ReviewSide::New, 9, second),
        save("04", ReviewSide::New, 2, first),
        save("05", ReviewSide::Source, 2, second),
    ] {
        assert!(
            core.save_review(dir.clone(), rejected, false)
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn source_notes_share_workspace_identity_across_absolute_and_relative_opens() {
    let temp = tempfile::tempdir().unwrap();
    let root = files::normalize(temp.path());
    let workspace = root.join("workspace");
    let other = root.join("other");
    let relative = "sub/café.md";
    for path in [&workspace, &other] {
        std::fs::create_dir_all(path.join("sub")).unwrap();
        std::fs::write(path.join(relative), "# Café\r\nSecond").unwrap();
    }
    let home_path = root.join(".arco");
    let workspace_path = workspace.to_string_lossy().into_owned();
    let absolute = workspace.join(relative).to_string_lossy().into_owned();
    let params = |cwd: &str, path: &str| WorkspaceFileParams {
        cwd: cwd.into(),
        path: path.into(),
    };
    let core = Core::new(
        Home::open(home_path.clone(), root.clone()).unwrap(),
        Registry::default(),
    );
    core.add_project(ProjectAddParams {
        path: workspace_path.clone(),
    })
    .unwrap();
    let snapshot = core
        .read_workspace_file(params(&workspace_path, relative), false)
        .await
        .unwrap()
        .review
        .unwrap()
        .snapshot;
    verify_legacy_notes(&workspace, &core, snapshot, &absolute, relative).await;
    drop(core);
    let core = Core::new(Home::open(home_path, root).unwrap(), Registry::default());
    for request in [params(&workspace_path, relative), params("", &absolute)] {
        let review = core
            .read_workspace_file(request, false)
            .await
            .unwrap()
            .review
            .unwrap();
        assert_eq!(review.last_line, 2);
        assert_eq!(review.notes.len(), 2);
        assert!(review.notes.iter().all(|note| note.path == relative));
    }
    let other = core
        .read_workspace_file(params(&other.to_string_lossy(), relative), false)
        .await
        .unwrap();
    assert!(other.review.unwrap().notes.is_empty());
}

async fn verify_legacy_notes(
    workspace: &std::path::Path,
    core: &Arc<Core>,
    snapshot: String,
    absolute: &str,
    relative: &str,
) {
    let legacy = review_key("source", &workspace.join("sub"), "café.md");
    core.home
        .save_review_note(
            &legacy,
            ReviewNote {
                id: "01".repeat(16),
                snapshot: snapshot.clone(),
                side: ReviewSide::Source,
                path: "café.md".into(),
                start_line: 1,
                end_line: 1,
                text: "legacy".into(),
            },
        )
        .unwrap();
    let save = ReviewSaveParams {
        cwd: String::new(),
        path: absolute.to_owned(),
        old_path: None,
        id: "02".repeat(16),
        snapshot,
        side: ReviewSide::Source,
        start_line: 2,
        end_line: 2,
        context_line: None,
        text: "absolute".into(),
        commit: None,
    };
    assert_eq!(
        core.save_review(None, save, false).await.unwrap().path,
        relative
    );
}
