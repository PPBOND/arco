use super::*;

// Keep the branch and commit real, but never contact a remote from a test.
thread_local! {
    static REMOTE: std::cell::RefCell<Option<(String,Vec<Vec<String>>)>> = const {std::cell::RefCell::new(None)};
}

pub(super) fn simulate_remote(cmd: &Command) -> Option<Result<String>> {
    let args: Vec<_> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let op = args.first()?.as_str();
    if !matches!(op, "auth" | "ls-remote" | "push" | "pr") {
        return None;
    }
    Some(REMOTE.with_borrow_mut(|slot| {
        let (head, log) = slot.as_mut().context("Network disabled in turn tests")?;
        let result = match args[0].as_str() {
            "ls-remote" => format!("ref: refs/heads/test\tHEAD\n{head}\tHEAD\n"),
            "pr" => "https://github.com/example/fixture/pull/42".to_string(),
            _ => String::new(),
        };
        log.push(args);
        Ok(result)
    }))
}

fn diff(path: &str, old: Option<&str>, new: Option<&str>) -> ToolContent {
    ToolContent::Diff {
        path: path.into(),
        old_text: old.map(Into::into),
        new_text: new.map(Into::into),
        unified: None,
    }
}

#[test]
fn rejects_ambiguous_input_and_untrusted_paths() {
    assert!(replay(Some("x x".into()), &[diff("file", Some("x"), Some("y"))]).is_err());
    for path in [
        "../other",
        ".git/config",
        "x/../y",
        "C:/temp/foo",
        "//host/share",
        "../.git/index",
    ] {
        assert!(checked_path(".", path).is_err());
    }
    assert_eq!(
        github_remote("git@github.com:owner/repo.git").as_deref(),
        Some("owner/repo")
    );
    assert!(github_remote("https://other.example/test/x.git").is_none());
    assert!(github_remote("https://github.com/owner/repo\nsecond").is_none());
    assert_eq!(
        hunks("a\nb\nc\n", "@@ -2 +2 @@\n-b\n+B\n").unwrap(),
        "a\nB\nc\n"
    );
    assert!(hunks("x\n", "@@ -1 +1 @@\n-b\n+B\n").is_err());
    let added = "@@ -1,0 +2 @@ fn a\n+b\n@@ -2 +3,0 @@\n-c\n";
    assert_eq!(hunks("a\nc\n", added).unwrap(), "a\nb\n");
    assert!(hunks("a\n", "@@ -0 +1 @@\n-a\n+b\n").is_err());
}

#[test]
fn only_verified_turn_paths_are_undone_or_committed() {
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path();
    let cwd = dir.to_str().unwrap();
    let git = |args: &[&str]| run(command("git", cwd).args(args)).unwrap();
    git(&["init", "-q", "-b", "test"]);
    git(&["config", "user.name", "Arco Test"]);
    git(&["config", "user.email", "fixture@example.invalid"]);
    git(&["config", "core.autocrlf", "false"]);
    std::fs::write(dir.join("a.txt"), "old\n").unwrap();
    git(&["add", "a.txt"]);
    git(&["commit", "-qm", "fixture"]);
    let repo = Repo(inspect(cwd.into()).unwrap());
    let edits = Edits::from([
        (
            "a.txt".into(),
            vec![diff("a.txt", Some("old\n"), Some("new\n"))],
        ),
        ("b.txt".into(), vec![diff("b.txt", None, Some("second\n"))]),
    ]);
    std::fs::write(dir.join("other"), "unrelated").unwrap();
    git(&["add", "other"]);
    std::fs::write(dir.join("b.txt"), "second\n").unwrap();
    std::fs::write(dir.join("a.txt"), "new\nlater\n").unwrap();
    assert!(repo.execute(&edits, Action::Undo, "").is_err());
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "new\nlater\n"
    );
    std::fs::write(dir.join("a.txt"), "new\n").unwrap();
    repo.execute(&edits, Action::Undo, "").unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "old\n");
    assert!(!dir.join("b.txt").exists());
    std::fs::write(dir.join("a.txt"), "new\n").unwrap();
    std::fs::write(dir.join("b.txt"), "second\n").unwrap();
    assert!(repo.execute(&edits, Action::Publish, "no origin").is_err());
    repo.execute(&edits, Action::Commit, "local change")
        .unwrap();
    assert_eq!(
        git(&["diff", "--name-only", "HEAD^", "HEAD"]).trim(),
        "a.txt\nb.txt"
    );
    assert_eq!(git(&["diff", "--cached", "--name-only"]).trim(), "other");
    git(&[
        "remote",
        "add",
        "origin",
        "git@github.com:example/fixture.git",
    ]);
    let repo = Repo(inspect(cwd.into()).unwrap());
    let update = Edits::from([(
        "a.txt".into(),
        vec![diff("a.txt", Some("new\n"), Some("next\n"))],
    )]);
    std::fs::write(dir.join("a.txt"), "next\n").unwrap();
    git(&["add", "a.txt"]);
    assert!(repo.execute(&update, Action::Undo, "").is_err());
    git(&["restore", "--staged", "--", "a.txt"]);
    REMOTE.set(Some((repo.0.head.clone(), Vec::new())));
    let url = repo
        .execute(&update, Action::Publish, "change title")
        .unwrap();
    assert!(url.ends_with("/pull/42"));
    let (_, log) = REMOTE.take().unwrap();
    let head = git(&["rev-parse", "HEAD"]);
    let branch = git(&["branch", "--show-current"]);
    assert!(branch.starts_with("arco/"));
    assert_eq!(
        log[2].last().unwrap(),
        &format!("{}:refs/heads/{}", head.trim(), branch.trim())
    );
    assert_eq!(
        log[3][..10],
        [
            "pr",
            "create",
            "--repo",
            "example/fixture",
            "--head",
            branch.trim(),
            "--base",
            "test",
            "--title",
            "change title"
        ]
    );
    assert_eq!(git(&["diff", "--cached", "--name-only"]).trim(), "other");
}
