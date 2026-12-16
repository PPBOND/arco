use super::*;

#[tokio::test]
async fn worktree_list_identifies_main_linked_and_detached_checkouts() {
    let temp = tempfile::tempdir().unwrap();
    assert!(
        Repository::discover_worktrees(temp.path())
            .await
            .unwrap()
            .is_none()
    );
    let main = temp.path().join("main repo");
    fs::create_dir(&main).unwrap();
    git(&main, &["init", "-q"]);
    git(&main, &["symbolic-ref", "HEAD", "refs/heads/arco-main"]);
    git(
        &main,
        &[
            "-c",
            "user.name=Arco Test",
            "-c",
            "user.email=arco-test@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "Initial",
        ],
    );
    add_linked_worktree(&main, &temp).await;
    assert!(!main.join(".git/index.lock").exists());

    let bare = temp.path().join("bare.git");
    fs::create_dir(&bare).unwrap();
    git(&bare, &["init", "--bare"]);
    let worktrees = Repository::discover_worktrees(&bare)
        .await
        .unwrap()
        .unwrap()
        .worktrees()
        .await
        .unwrap();
    assert_eq!(
        worktrees,
        WorktreesResult {
            is_repo: true,
            main_root: Some(files::normalize(&bare).to_string_lossy().into_owned()),
            worktrees: Vec::new(),
        }
    );
}

async fn add_linked_worktree(main: &Path, temp: &tempfile::TempDir) {
    git(
        main,
        &[
            "worktree",
            "add",
            "-b",
            "arco-linked",
            "../linked 中文 checkout",
        ],
    );
    git(main, &["worktree", "add", "--detach", "../detached"]);
    let linked = files::normalize(&temp.path().join("linked 中文 checkout"));
    fs::create_dir(linked.join("nested")).unwrap();
    let index = fs::read(main.join(".git/index")).unwrap();
    let worktrees = Repository::discover(&linked.join("nested"))
        .await
        .unwrap()
        .unwrap()
        .worktrees()
        .await
        .unwrap();
    assert!(worktrees.is_repo);
    assert_eq!(worktrees.worktrees.len(), 3);
    let first = &worktrees.worktrees[0];
    assert_eq!(worktrees.main_root.as_deref(), Some(first.path.as_str()));
    assert_eq!(
        files::normalize(Path::new(&first.path)),
        files::normalize(main)
    );
    assert!(first.is_main && !first.is_current && !first.detached);
    assert_eq!(first.branch.as_deref(), Some("arco-main"));
    assert!(first.head.is_some());
    let current = worktrees
        .worktrees
        .iter()
        .find(|entry| entry.is_current)
        .unwrap();
    assert_eq!(files::normalize(Path::new(&current.path)), linked);
    assert_eq!(current.branch.as_deref(), Some("arco-linked"));
    assert_eq!(current.head, first.head);
    assert!(!current.is_main && !current.detached);
    let detached = worktrees
        .worktrees
        .iter()
        .find(|entry| entry.detached)
        .unwrap();
    assert_eq!(detached.branch, None);
    assert_eq!(detached.head, first.head);
    assert_eq!(fs::read(main.join(".git/index")).unwrap(), index);
}

#[tokio::test]
async fn branches_list_newest_commits_first_and_the_checked_out_branch() {
    let temp = tempfile::tempdir().unwrap();
    let (root, git) = dated_repo(temp.path(), "repo");
    git(&["commit", "-q", "--allow-empty", "-m", "base"], 1_000);
    git(&["branch", "old"], 0);
    git(&["checkout", "-q", "-b", "feature"], 0);
    git(&["commit", "-q", "--allow-empty", "-m", "feature"], 3_000);
    git(&["checkout", "-q", "main"], 0);
    git(&["commit", "-q", "--allow-empty", "-m", "main"], 2_000);
    fs::create_dir(root.join("nested")).unwrap();
    let repo = Repository::discover(&root.join("nested"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        repo.branches().await.unwrap(),
        GitBranchesResult {
            is_repo: true,
            current: Some("main".into()),
            branches: vec!["feature".into(), "main".into(), "old".into()],
        }
    );
    git(&["checkout", "-q", "--detach", "feature"], 0);
    let detached = repo.branches().await.unwrap();
    assert_eq!(detached.current, None);
    assert_eq!(detached.branches, ["feature", "main", "old"]);
}

#[tokio::test]
async fn new_worktrees_start_detached_at_their_base_and_failures_leave_nothing() {
    let temp = tempfile::tempdir_in(files::normalize(&std::env::temp_dir())).unwrap();
    let (root, git) = dated_repo(temp.path(), "my repo");
    let slots = files::normalize(&temp.path().join("slots"));
    fs::create_dir(&slots).unwrap();
    let mut next = 0;
    let mut slot = || -> Result<PathBuf> {
        next += 1;
        let dir = slots.join(format!("{next:04x}"));
        fs::create_dir(&dir).unwrap();
        Ok(dir)
    };

    check_invalid_roots(&root, temp.path(), &slots, &mut slot).await;

    fs::write(root.join("tracked.txt"), "committed\n").unwrap();
    fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
    git(&["add", "-A"], 0);
    git(&["commit", "-q", "-m", "base"], 1_000);
    let main_head = git(&["rev-parse", "HEAD"], 0);
    git(&["checkout", "-q", "-b", "feature"], 0);
    git(&["commit", "-q", "--allow-empty", "-m", "feature"], 2_000);
    let feature_head = git(&["rev-parse", "HEAD"], 0);
    git(&["checkout", "-q", "main"], 0);
    fs::write(root.join("tracked.txt"), "uncommitted\n").unwrap();
    fs::write(root.join("untracked.txt"), "new\n").unwrap();
    fs::write(root.join("ignored.txt"), "ignored\n").unwrap();

    let created = create_worktree(&root, None, &mut slot).await.unwrap();
    let path = PathBuf::from(&created.path);
    assert_eq!(path, files::normalize(&slots.join("0001").join("my repo")));
    assert_eq!(created.head, main_head);
    check_detached_tree(&root, &path, &main_head).await;
    assert_eq!(git(&["branch", "--show-current"], 0), "main");

    // From inside a linked worktree the new one still takes the main checkout's name.
    let based = create_worktree(&path, Some("feature"), &mut slot)
        .await
        .unwrap();
    assert_eq!(
        PathBuf::from(&based.path),
        files::normalize(&slots.join("0002").join("my repo"))
    );
    assert_eq!(based.head, feature_head);
    assert_eq!(
        git(&["branch", "--list", "--format=%(refname)"], 0)
            .lines()
            .count(),
        2
    );

    check_failed_worktrees(&root, &slots, &mut slot).await;
}

async fn check_invalid_roots(
    root: &Path,
    temp: &Path,
    slots: &Path,
    slot: &mut impl FnMut() -> Result<PathBuf>,
) {
    let outside = temp.join("plain");
    fs::create_dir(&outside).unwrap();
    let error = create_worktree(&outside, None, &mut *slot)
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::BadRequest);
    let error = create_worktree(root, None, &mut *slot).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::BadRequest, "{}", error.message);
    assert_eq!(fs::read_dir(slots).unwrap().count(), 0);
}

async fn check_detached_tree(root: &Path, path: &Path, main_head: &str) {
    assert_eq!(
        fs::read_to_string(path.join("tracked.txt"))
            .unwrap()
            .trim_end(),
        "committed"
    );
    assert!(!path.join("untracked.txt").exists());
    assert!(!path.join("ignored.txt").exists());
    let listed = Repository::discover(root)
        .await
        .unwrap()
        .unwrap()
        .worktrees()
        .await
        .unwrap();
    let linked = listed
        .worktrees
        .iter()
        .find(|worktree| files::normalize(Path::new(&worktree.path)) == path)
        .unwrap();
    assert!(linked.detached && !linked.is_main);
    assert_eq!(linked.head.as_deref(), Some(main_head));
    assert_eq!(
        listed
            .main_root
            .map(PathBuf::from)
            .map(|main| files::normalize(&main)),
        Some(root.to_owned())
    );
}

async fn check_failed_worktrees(
    root: &Path,
    slots: &Path,
    slot: &mut impl FnMut() -> Result<PathBuf>,
) {
    let entries = || fs::read_dir(slots).unwrap().count();
    for base in ["missing", "-b"] {
        let error = create_worktree(root, Some(base), &mut *slot)
            .await
            .unwrap_err();
        assert!(
            matches!(error.code, ErrorCode::NotFound | ErrorCode::BadRequest),
            "{base}: {}",
            error.message
        );
    }
    assert_eq!(entries(), 2);

    // Git refuses a target that already has files; the slot goes away with them.
    let blocked = || -> Result<PathBuf> {
        let dir = slots.join("ffff");
        fs::create_dir_all(dir.join("my repo")).unwrap();
        fs::write(dir.join("my repo").join("keep.txt"), "x").unwrap();
        Ok(dir)
    };
    let error = create_worktree(root, None, blocked).await.unwrap_err();
    assert!(!error.message.is_empty());
    assert!(!slots.join("ffff").exists());
    assert_eq!(entries(), 2);
    let listed = Repository::discover(root)
        .await
        .unwrap()
        .unwrap()
        .worktrees()
        .await
        .unwrap();
    assert_eq!(listed.worktrees.len(), 3);
}

#[tokio::test]
async fn native_head_branch_and_filters_follow_ref_and_config_changes() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path();
    git(cwd, &["init", "--initial-branch=one"]);
    git(cwd, &["config", "user.name", "Arco Test"]);
    git(cwd, &["config", "user.email", "arco-test@example.invalid"]);
    let repo = || async { Repository::discover(cwd).await.unwrap().unwrap() };
    assert!(repo().await.read(native::head_id).await.unwrap().is_none());
    fs::write(cwd.join("a.txt"), "a\n").unwrap();
    git(cwd, &["add", "--", "a.txt"]);
    git(cwd, &["commit", "-m", "First"]);
    assert_eq!(
        git_status(cwd).await.unwrap().branch.as_deref(),
        Some("one")
    );
    let first_head = repo()
        .await
        .read(native::head_id)
        .await
        .unwrap()
        .unwrap()
        .to_string();
    let rev_parse = || {
        let output = Command::new("git")
            .current_dir(cwd)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    // Every commit and checkout runs straight after the cached read, inside one clock tick.
    for step in 0..3 {
        let message = format!("Step {step}");
        git(cwd, &["commit", "--allow-empty", "-m", &message]);
        let head = repo()
            .await
            .read(native::head_id)
            .await
            .unwrap()
            .unwrap()
            .to_string();
        assert_eq!(head, rev_parse());
        assert_ne!(head, first_head);
    }
    configure_filters(cwd, first_head).await;
    repo()
        .await
        .read(|git| {
            assert!(
                git.config_snapshot()
                    .string("filter.arco-test.clean")
                    .is_none()
            );
            Ok(())
        })
        .await
        .unwrap();
}

async fn configure_filters(cwd: &Path, first_head: String) {
    git(cwd, &["checkout", "-q", "-b", "two"]);
    assert_eq!(
        git_status(cwd).await.unwrap().branch.as_deref(),
        Some("two")
    );
    git(cwd, &["checkout", "-q", "--detach", &first_head]);
    let short = git_status(cwd).await.unwrap().branch.unwrap();
    assert!(!short.is_empty() && first_head.starts_with(&short));
    git(cwd, &["config", "filter.arco-test.clean", "false"]);
}
