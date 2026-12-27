use super::*;

#[tokio::test]
async fn status_and_diff_cover_unborn_staged_and_unstaged_changes() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path();
    assert_eq!(git_status(cwd).await.unwrap(), GitStatusResult::default());
    git(cwd, &["init", "--initial-branch=arco-test"]);
    git(cwd, &["config", "core.autocrlf", "false"]);
    git(cwd, &["config", "user.name", "Arco Test"]);
    git(cwd, &["config", "user.email", "arco-test@example.invalid"]);
    fs::write(cwd.join("tracked.txt"), "first\n").unwrap();
    git(cwd, &["add", "--", "tracked.txt"]);
    let unborn = git_status(cwd).await.unwrap();
    assert_eq!(unborn.branch.as_deref(), Some("arco-test"));
    assert_eq!(unborn.files[0].status, "added");
    assert_eq!(unborn.files[0].additions, Some(1));
    let initial = git_diff(cwd, "tracked.txt").await.unwrap();
    assert_eq!(initial.old_text, None);
    assert!(initial.diff.unwrap().contains("@@ -0,0 +1,1 @@"));

    git(cwd, &["commit", "-m", "Initial"]);
    fs::write(cwd.join("tracked.txt"), "first\nstaged\n").unwrap();
    git(cwd, &["add", "--", "tracked.txt"]);
    let index_before = fs::read(cwd.join(".git/index")).unwrap();
    fs::write(cwd.join("tracked.txt"), "first\nstaged\nunstaged\n").unwrap();
    fs::write(cwd.join("untracked.txt"), "untracked\n").unwrap();
    fs::create_dir(cwd.join("nested")).unwrap();
    let status = git_status(&cwd.join("nested")).await.unwrap();
    assert!(status.is_repo && status.dirty);
    assert_eq!(
        Path::new(status.root.as_deref().unwrap()),
        files::normalize(cwd)
    );
    assert_eq!(status.files[0].path, "tracked.txt");
    assert_eq!(status.files[0].additions, Some(2));
    assert_eq!(status.files[0].deletions, Some(0));
    assert_eq!(status.files[1].status, "untracked");
    let changed = git_diff(cwd, "tracked.txt").await.unwrap();
    assert_eq!(changed.old_text.as_deref(), Some("first\n"));
    assert_eq!(
        changed.new_text.as_deref(),
        Some("first\nstaged\nunstaged\n")
    );
    assert!(changed.diff.unwrap().contains("+unstaged"));
    assert_eq!(
        git_diff(cwd, "untracked.txt")
            .await
            .unwrap()
            .new_text
            .as_deref(),
        Some("untracked\n")
    );
    assert_eq!(fs::read(cwd.join(".git/index")).unwrap(), index_before);
    assert!(!cwd.join(".git/index.lock").exists());
    for path in ["../escape", "nested/../tracked.txt", ".git/config"] {
        assert_eq!(
            git_diff(cwd, path).await.unwrap_err().code,
            ErrorCode::BadRequest
        );
    }
}

#[tokio::test]
async fn native_counts_follow_same_size_edits_and_crlf_without_running_filters() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path();
    git(cwd, &["init", "-q"]);
    fs::write(
        cwd.join(".gitattributes"),
        "*.txt text eol=crlf filter=fixture\n",
    )
    .unwrap();
    fs::write(cwd.join("a.txt"), "a\nb\n").unwrap();
    git(cwd, &["add", "."]);
    git(
        cwd,
        &[
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=Test",
            "commit",
            "-qm",
            "base",
        ],
    );
    git(
        cwd,
        &["config", "filter.fixture.clean", "echo ran > driver-ran"],
    );
    let repo = Repository::discover(cwd).await.unwrap().unwrap();
    let path = cwd.join("a.txt");
    fs::write(&path, "a\r\nc\r\n").unwrap();
    let (one, two) = tokio::join!(repo.clone().status(), repo.clone().status());
    let one = one.unwrap();
    assert_eq!(one, two.unwrap());
    assert_eq!(one.files[0].additions, Some(1));
    let patch = repo.clone().diff("a.txt").await.unwrap().diff.unwrap();
    assert!(patch.contains("+c\n") && !patch.contains("+a\n"));
    fs::write(&path, "d\r\nc\r\n").unwrap();
    let next = repo.status().await.unwrap();
    assert_eq!(next.files[0].deletions, Some(2));
    assert!(!cwd.join("driver-ran").exists());
}

#[tokio::test]
async fn staged_executable_bit_has_a_review_even_when_bytes_match() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path();
    git(cwd, &["init", "-q"]);
    git(cwd, &["config", "core.filemode", "false"]);
    fs::write(cwd.join("run.sh"), "echo ok\n").unwrap();
    git(cwd, &["add", "run.sh"]);
    git(
        cwd,
        &[
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=Test",
            "commit",
            "-qm",
            "initial",
        ],
    );
    git(cwd, &["update-index", "--chmod=+x", "run.sh"]);
    let repo = Repository::discover(cwd).await.unwrap().unwrap();
    let review = repo.review("run.sh", None).await.unwrap();
    assert_eq!(
        review
            .rows
            .iter()
            .map(|row| row.text.as_str())
            .collect::<Vec<_>>(),
        ["old mode 100644", "new mode 100755"]
    );
}

#[tokio::test]
async fn binary_attributes_ignored_files_and_gitlinks_follow_git() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path();
    git(cwd, &["init", "-q"]);
    fs::write(cwd.join(".gitignore"), "scratch\n").unwrap();
    fs::write(cwd.join(".gitattributes"), "*.dat -diff\n").unwrap();
    fs::write(cwd.join("a.dat"), "plain bytes\n").unwrap();
    git(cwd, &["add", "."]);
    let commit = [
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "user.name=Test",
        "commit",
        "-qm",
        "base",
    ];
    git(cwd, &commit);
    fs::write(cwd.join("a.dat"), "changed\n").unwrap();
    fs::write(cwd.join("scratch"), "ignored\n").unwrap();
    let status = git_status(cwd).await.unwrap();
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].additions, None);
    assert!(git_diff(cwd, "a.dat").await.unwrap().binary);
    let sub = cwd.join("sub");
    git(cwd, &["clone", "-q", "--no-hardlinks", ".", "sub"]);
    fs::write(
        cwd.join(".gitmodules"),
        "[submodule \"sub\"]\npath = sub\nurl = ./sub\n",
    )
    .unwrap();
    git(cwd, &["add", ".gitmodules", "sub"]);
    git(cwd, &commit);
    fs::write(sub.join("local"), "new\n").unwrap();
    assert_eq!(git_status(cwd).await.unwrap().files.len(), 1);
    git(&sub, &["add", "local"]);
    git(&sub, &commit);
    verify_binary_diff(cwd).await
}

async fn verify_binary_diff(cwd: &Path) {
    let status = git_status(cwd).await.unwrap();
    assert!(
        status
            .files
            .iter()
            .any(|f| f.path == "sub" && f.status == "modified"),
        "{status:?}"
    );
    let sub_change = status.files.iter().find(|f| f.path == "sub").unwrap();
    assert_eq!(
        (sub_change.additions, sub_change.deletions),
        (Some(1), Some(1))
    );
    let repo = Repository::discover(cwd).await.unwrap().unwrap();
    let review = repo.clone().review("sub", None).await.unwrap();
    assert_eq!(
        review
            .rows
            .iter()
            .filter(|row| row.text.starts_with("Subproject commit "))
            .count(),
        2
    );
    fs::create_dir(cwd.join("ordinary")).unwrap();
    assert!(repo.review("ordinary", None).await.is_err());
}

#[tokio::test]
async fn diff_caps_text_and_omits_binary_content() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path();
    git(cwd, &["init"]);
    git(cwd, &["config", "core.autocrlf", "false"]);
    fs::write(cwd.join("large.txt"), "line\n".repeat(TEXT_LIMIT / 2)).unwrap();
    git(cwd, &["add", "large.txt"]);
    git(
        cwd,
        &[
            "-c",
            "user.name=Arco Test",
            "-c",
            "user.email=arco-test@example.invalid",
            "commit",
            "-m",
            "Initial",
        ],
    );
    fs::write(cwd.join("large.txt"), "changed\n".repeat(TEXT_LIMIT / 2)).unwrap();
    let large = git_diff(cwd, "large.txt").await.unwrap();
    assert!(large.truncated && !large.binary);
    for text in [large.old_text, large.new_text, large.diff] {
        assert_eq!(text.unwrap().len(), TEXT_LIMIT);
    }
    let mut binary = vec![b'x'; TEXT_LIMIT + 1];
    binary.push(0);
    fs::write(cwd.join("binary.bin"), binary).unwrap();
    let binary = git_diff(cwd, "binary.bin").await.unwrap();
    assert!(binary.binary && binary.truncated);
    assert!(binary.old_text.is_none() && binary.new_text.is_none() && binary.diff.is_none());
}

#[test]
fn diff_text_preserves_utf8_at_the_cap() {
    let mut data = vec![b'a'; TEXT_LIMIT - 3];
    data.extend_from_slice("🦀".as_bytes());
    data.resize(TEXT_LIMIT * 2, b'b');
    let mut truncated = false;
    let text = Capture {
        data,
        ..Default::default()
    }
    .text(&mut truncated);
    assert!(truncated);
    assert_eq!(text.len(), TEXT_LIMIT - 3);
    assert!(text.capacity() < TEXT_LIMIT * 2);
}

#[test]
fn external_opener_rejects_traversal_and_unknown_editor() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().join("workspace");
    let outside = root.path().join("outside");
    fs::create_dir(&cwd).unwrap();
    fs::write(&outside, "").unwrap();
    let mut params = OpenExternalParams {
        cwd: cwd.to_string_lossy().into_owned(),
        target: OpenTarget::Editor,
        path: Some("../outside".into()),
        line: None,
    };
    assert_eq!(
        open_external(params.clone(), None).unwrap_err().code,
        ErrorCode::BadRequest
    );
    params.path = Some(outside.to_string_lossy().into_owned());
    assert_eq!(
        open_external(params.clone(), None).unwrap_err().code,
        ErrorCode::BadRequest
    );
    params.path = None;
    assert_eq!(
        open_external(params, Some("code --flag")).unwrap_err().code,
        ErrorCode::BadRequest
    );
    let missing = OpenExternalParams {
        cwd: String::new(),
        target: OpenTarget::Folder,
        path: Some("relative/file.txt".into()),
        line: None,
    };
    assert_eq!(
        open_external(missing, None).unwrap_err().code,
        ErrorCode::BadRequest
    );
    let exe = root.path().join("demo.exe");
    fs::write(&exe, "").unwrap();
    let blocked_exe = OpenExternalParams {
        cwd: String::new(),
        target: OpenTarget::Editor,
        path: Some(exe.to_string_lossy().into_owned()),
        line: None,
    };
    assert_eq!(
        open_external(blocked_exe, Some("system")).unwrap_err().code,
        ErrorCode::BadRequest
    );
}

#[tokio::test]
async fn symlink_diff_uses_the_link_text_and_never_target_contents() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path();
    git(cwd, &["init", "--initial-branch=arco-test"]);
    git(cwd, &["config", "core.symlinks", "true"]);
    git(cwd, &["config", "user.name", "Arco Test"]);
    git(cwd, &["config", "user.email", "arco-test@example.invalid"]);
    for file in ["one", "two"] {
        fs::write(cwd.join(file), "not the link").unwrap();
    }
    let link = cwd.join("alias");
    #[cfg(unix)]
    let create = |to: &str| std::os::unix::fs::symlink(to, &link);
    #[cfg(windows)]
    let create = |to: &str| std::os::windows::fs::symlink_file(to, &link);
    if let Err(e) = create("one") {
        if cfg!(windows) && e.raw_os_error() == Some(1314) {
            return;
        }
        panic!("Could not create fixture link: {e}")
    }
    git(cwd, &["add", "--", "alias"]);
    git(cwd, &["commit", "-m", "fixture"]);
    fs::remove_file(&link).unwrap();
    create("two").unwrap();
    let result = git_diff(cwd, "alias").await.unwrap();
    assert_eq!(result.old_text.as_deref(), Some("one"));
    assert_eq!(result.new_text.as_deref(), Some("two"));
    assert!(!result.diff.unwrap().contains("not the link"));
}
