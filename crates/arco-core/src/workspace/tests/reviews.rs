use super::*;

#[tokio::test]
async fn known_snapshot_keeps_row_truncation() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path();
    git(cwd, &["init", "-q"]);
    let repo = Repository::discover(cwd).await.unwrap().unwrap();
    // One hunk header plus the added lines, well below the byte limit.
    for lines in [11_999, 12_000] {
        fs::write(cwd.join("short.txt"), "x\n".repeat(lines)).unwrap();
        git(cwd, &["add", "short.txt"]);
        let fresh = repo.clone().review("short.txt", None).await.unwrap();
        assert_eq!(fresh.rows.len(), 12_000);
        assert_eq!(fresh.truncated, lines == 12_000);
        let cached = repo
            .clone()
            .review_since("short.txt", None, Some(&fresh.snapshot))
            .await
            .unwrap();
        assert_eq!(cached.snapshot, fresh.snapshot);
        assert_eq!(cached.truncated, fresh.truncated);
        assert!(cached.rows.is_empty() && cached.gaps.is_empty());
    }
}

#[tokio::test]
async fn cached_roots_follow_nested_and_removed_repositories() {
    let temp = tempfile::tempdir().unwrap();
    let outer = files::normalize(temp.path());
    let inner = outer.join("inner");
    fs::create_dir(&inner).unwrap();
    git(&outer, &["init", "-q"]);
    let found = Repository::discover(&inner).await.unwrap().unwrap();
    assert_eq!(found.root(), outer);
    assert_eq!(known_root(&inner), Some(outer.clone()));
    git(&inner, &["init", "-q"]);
    let nested = Repository::discover(&inner).await.unwrap().unwrap();
    assert_eq!(nested.root(), inner);
    fs::remove_dir_all(inner.join(".git")).unwrap();
    fs::remove_dir_all(outer.join(".git")).unwrap();
    assert!(Repository::discover(&inner).await.unwrap().is_none());
}

#[tokio::test]
async fn reviews_same_path_replacement_and_loads_only_requested_unchanged_lines() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = files::normalize(temp.path());
    git(&cwd, &["init", "-q"]);
    let before = (1..=28_000)
        .map(|line| format!("context line {line:05}\n"))
        .collect::<String>();
    assert_eq!(before.len(), 532_000);
    fs::write(cwd.join("context.txt"), &before).unwrap();
    fs::write(cwd.join("replaced.txt"), "before\nold end").unwrap();
    git(&cwd, &["add", "."]);
    git(
        &cwd,
        &[
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "user.name=Test",
            "commit",
            "-qm",
            "Before",
        ],
    );
    git(&cwd, &["rm", "-q", "replaced.txt"]);
    fs::write(cwd.join("replaced.txt"), "after\r\nnew end").unwrap();
    let after = before
        .replace("context line 00130", "changed 130")
        .replace("context line 27000", "changed 27000");
    fs::write(cwd.join("context.txt"), &after).unwrap();

    let status = git_status(&cwd).await.unwrap();
    let same_path: Vec<_> = status
        .files
        .iter()
        .filter(|file| file.path == "replaced.txt")
        .collect();
    assert_eq!(same_path.len(), 1);
    assert_eq!(same_path[0].status, "replaced");
    verify_replacement(cwd, before).await
}

async fn verify_replacement(cwd: PathBuf, before: String) {
    use arco_proto::rpc::{GitReviewContextParams, ReviewSide};
    let repo = Repository::discover(&cwd).await.unwrap().unwrap();
    let replaced = repo.clone().review("replaced.txt", None).await.unwrap();
    assert_eq!(
        review::side_path(&replaced, ReviewSide::Old, 1, 2),
        Some("replaced.txt")
    );
    assert_eq!(
        review::side_path(&replaced, ReviewSide::New, 1, 2),
        Some("replaced.txt")
    );
    assert!(
        replaced
            .rows
            .iter()
            .any(|row| row.new_line == Some(2) && row.text == "new end")
    );
    assert!(replaced.gaps.is_empty());

    let result = repo.clone().review("context.txt", None).await.unwrap();
    let unchanged = repo
        .clone()
        .review_since("context.txt", None, Some(&result.snapshot))
        .await
        .unwrap();
    assert!(unchanged.rows.is_empty() && unchanged.gaps.is_empty());
    assert_eq!(unchanged.snapshot, result.snapshot);
    let request = GitReviewContextParams {
        cwd: cwd.to_string_lossy().into_owned(),
        path: "context.txt".into(),
        old_path: None,
        snapshot: result.snapshot,
        old_line: 20,
        new_line: 20,
        count: 100,
    };
    let cache = review::ContextCache::default();
    let context = repo.clone().review_context(&request, &cache).await.unwrap();
    assert_eq!(context.len(), 100);
    assert_eq!(context[0].new_line, Some(20));
    assert_eq!(context[99].text, "context line 00119");
    let deep = GitReviewContextParams {
        old_line: 26_897,
        new_line: 26_897,
        ..request.clone()
    };
    let context = repo.clone().review_context(&deep, &cache).await.unwrap();
    assert_eq!(context.len(), 100);
    assert_eq!(context[0].new_line, Some(26_897));
    assert_eq!(context[99].text, "context line 26996");
    fs::write(cwd.join("context.txt"), before).unwrap();
    assert!(repo.review_context(&request, &cache).await.is_err());
}

#[tokio::test]
async fn reviews_a_staged_rename_with_unstaged_edits_and_untracked_files() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = files::normalize(temp.path());
    let before = (1..=50)
        .map(|index| format!("before {index:02}\n"))
        .collect::<String>();
    git(&cwd, &["init", "-q"]);
    fs::write(cwd.join("old name.txt"), &before).unwrap();
    fs::write(cwd.join("deleted.txt"), "deleted without a newline").unwrap();
    git(&cwd, &["add", "."]);
    git(
        &cwd,
        &[
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "user.name=Test",
            "commit",
            "-qm",
            "Start",
        ],
    );
    git(&cwd, &["mv", "old name.txt", "new name.txt"]);
    let after = format!("new first\n{}", before.replace("before 25", "new middle"));
    fs::write(cwd.join("new name.txt"), after).unwrap();
    fs::remove_file(cwd.join("deleted.txt")).unwrap();
    fs::write(cwd.join("新文件.txt"), "first\r\nlast").unwrap();

    let status = git_status(&cwd).await.unwrap();
    let rename = status
        .files
        .iter()
        .find(|file| file.path == "new name.txt")
        .unwrap();
    assert_eq!(rename.old_path.as_deref(), Some("old name.txt"));
    let repo = Repository::discover(&cwd).await.unwrap().unwrap();
    let diff = repo
        .review(&rename.path, rename.old_path.as_deref())
        .await
        .unwrap();
    verify_rename_ranges(diff, cwd).await
}

async fn verify_rename_ranges(diff: arco_proto::rpc::GitReviewResult, cwd: PathBuf) {
    use arco_proto::rpc::{GitReviewRowKind, ReviewSide};
    let old = diff
        .rows
        .iter()
        .find(|row| row.text == "before 25")
        .unwrap();
    let new = diff
        .rows
        .iter()
        .find(|row| row.text == "new middle")
        .unwrap();
    assert_eq!((old.old_line, old.new_line), (Some(25), None));
    assert_eq!((new.old_line, new.new_line), (None, Some(26)));
    assert_eq!(
        review::side_path(&diff, ReviewSide::Old, 24, 26),
        Some("old name.txt")
    );
    assert_eq!(
        review::side_path(&diff, ReviewSide::New, 25, 27),
        Some("new name.txt")
    );

    let repo = Repository::discover(&cwd).await.unwrap().unwrap();
    let deleted = repo.review("deleted.txt", None).await.unwrap();
    assert!(
        deleted
            .rows
            .iter()
            .any(|row| row.kind == GitReviewRowKind::Meta)
    );
    assert_eq!(
        review::side_path(&deleted, ReviewSide::Old, 1, 1),
        Some("deleted.txt")
    );
    assert_eq!(review::side_path(&deleted, ReviewSide::New, 1, 1), None);

    let repo = Repository::discover(&cwd).await.unwrap().unwrap();
    let untracked = repo.review("新文件.txt", None).await.unwrap();
    assert_eq!(untracked.old_path, None);
    assert_eq!(
        untracked
            .rows
            .iter()
            .map(|row| row.text.as_str())
            .collect::<Vec<_>>(),
        ["first", "last"]
    );
    assert_eq!(
        review::side_path(&untracked, ReviewSide::New, 1, 2),
        Some("新文件.txt")
    );
}
