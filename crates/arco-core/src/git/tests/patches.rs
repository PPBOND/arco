use super::*;

#[test]
fn commit_file_diff_matches_git() {
    let mut f = Fixture::new();
    let lines = |edits: &[(usize, &str)]| -> String {
        (1..=100)
            .map(|n| {
                let text = edits
                    .iter()
                    .find(|(line, _)| *line == n)
                    .map_or_else(|| format!("line {n}"), |(_, text)| (*text).to_owned());
                format!("{text}\n")
            })
            .collect()
    };
    f.write("many.txt", &lines(&[]));
    f.write("tail.txt", "a\nb\nc\nd\ne\n");
    f.write("old name.txt", &lines(&[]));
    f.write("gone.txt", "one\r\ntwo\r\n");
    f.write("bin.dat", "\0binary");
    let root = f.commit("base");
    f.write(
        "many.txt",
        &lines(&[(10, "ten"), (50, "fifty"), (55, "fifty-five")]),
    );
    f.write("tail.txt", "a\nb\nc\nd\nE");
    fs::create_dir(f.dir.join("dir")).unwrap();
    f.git(&["mv", "old name.txt", "dir/new name.txt"]);
    f.write("dir/new name.txt", &lines(&[(99, "ninety-nine")]));
    verify_commit_diff(f, root)
}

fn verify_commit_diff(mut f: Fixture, root: String) {
    fs::remove_file(f.dir.join("gone.txt")).unwrap();
    f.write("bin.dat", "\0binary2");
    f.write("added.txt", "x\ny\n");
    let id = f.commit("change");
    for path in ["many.txt", "tail.txt", "gone.txt", "added.txt"] {
        let result = commit_diff(&f, &id, path, None).unwrap();
        assert!(!result.binary && !result.truncated, "{path}");
        assert_eq!(
            patch_lines(&result),
            git_patch(&f, &[&root, &id], &[path]),
            "{path}"
        );
    }
    let gone = commit_diff(&f, &id, "gone.txt", None).unwrap();
    assert_eq!(gone.rows[1].text, "one");
    assert_eq!(
        (gone.rows[1].old_line, gone.rows[1].new_line),
        (Some(1), None)
    );

    let renamed = commit_diff(&f, &id, "dir/new name.txt", Some("old name.txt")).unwrap();
    assert_eq!(renamed.old_path.as_deref(), Some("old name.txt"));
    assert_eq!(
        patch_lines(&renamed),
        git_patch(&f, &[&root, &id], &["old name.txt", "dir/new name.txt"])
    );
    let ninety_nine = renamed
        .rows
        .iter()
        .find(|row| row.text == "ninety-nine")
        .unwrap();
    assert_eq!(
        (ninety_nine.old_line, ninety_nine.new_line),
        (None, Some(99))
    );
    // Blame only knows the path in the commit; the rename is found from the trees.
    assert_eq!(
        commit_diff(&f, &id, "dir/new name.txt", None).unwrap(),
        renamed
    );

    assert!(commit_diff(&f, &id, "bin.dat", None).unwrap().binary);
    let first = commit_diff(&f, &root, "tail.txt", None).unwrap();
    assert_eq!(patch_lines(&first)[0], "@@ -0,0 +1,5 @@");
    assert_eq!(first.rows.len(), 6);
    let unchanged = commit_diff(&f, &id, "missing.txt", None).unwrap_err();
    assert_eq!(unchanged.code, ErrorCode::NotFound);
    let outside = commit_diff(&f, &id, "../x", None).unwrap_err();
    assert_eq!(outside.code, ErrorCode::BadRequest);
}

#[test]
fn commit_diff_counts_trailing_context_toward_the_row_limit() {
    let mut f = Fixture::new();
    let tail = "one\ntwo\nthree\n";
    f.write("context.txt", tail);
    f.commit("base");
    f.write("exact.txt", &"added\n".repeat(11_999));
    f.write("context.txt", &("added\n".repeat(11_998) + tail));
    let id = f.commit("insert");

    let exact = commit_diff(&f, &id, "exact.txt", None).unwrap();
    assert_eq!(exact.rows.len(), 12_000);
    assert!(!exact.truncated);

    let clipped = commit_diff(&f, &id, "context.txt", None).unwrap();
    assert_eq!(clipped.rows.len(), 12_000);
    assert!(clipped.truncated);
    let last = clipped.rows.last().unwrap();
    assert_eq!(last.text, "one");
    assert_eq!((last.old_line, last.new_line), (Some(1), Some(11_999)));
}

#[test]
fn unborn_shallow_and_linked_worktrees() {
    let mut f = Fixture::new();
    f.write("draft.txt", "a\nb\n");
    let repo = f.repo();
    let caches = Caches::default();
    let empty = log(&caches, &repo, GitLogScope::Head, None, 0, 10);
    assert!(empty.complete && empty.commits.is_empty());
    assert_eq!(
        blame_lines(&caches, &repo, "draft.txt", 1, 2),
        [("0".repeat(40), 1), ("0".repeat(40), 2)]
    );

    for n in 0..4 {
        f.write("draft.txt", &format!("{n}\n"));
        f.commit(&format!("c{n}"));
    }
    let clone = f.dir.parent().unwrap().join("shallow");
    let url = format!("file://{}", f.dir.to_string_lossy().replace('\\', "/"));
    f.git(&["clone", "-q", "--depth", "2", &url, clone.to_str().unwrap()]);
    let shallow = Repo::open(&clone).unwrap().unwrap();
    let pages = all_rows(&caches, &shallow, GitLogScope::Head, None, 10);
    assert_eq!(pages[0].commits.len(), 2);
    assert!(
        pages[0].graph[1]
            .lines
            .iter()
            .all(|line| line.part == GitGraphPart::Top)
    );
    let history = all_rows(&caches, &shallow, GitLogScope::Head, Some("draft.txt"), 10);
    assert_eq!(history[0].commits.len(), 2);

    let linked = f.dir.parent().unwrap().join("linked");
    f.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "linked",
        linked.to_str().unwrap(),
    ]);
    fs::write(linked.join("draft.txt"), "changed\n").unwrap();
    let linked_repo = Repo::open(&linked.join(".")).unwrap().unwrap();
    assert_eq!(linked_repo.root(), files::normalize(&linked));
    let found = blame_lines(&caches, &linked_repo, "draft.txt", 1, 1);
    assert_eq!(found, [("0".repeat(40), 1)]);
    assert_eq!(
        log(&caches, &linked_repo, GitLogScope::Head, None, 0, 1).commits[0].subject,
        "c3"
    );
}

#[test]
fn rejects_paths_outside_the_work_tree() {
    let mut f = Fixture::new();
    f.write("inside.txt", "a\n");
    f.commit("inside");
    let outside = f.dir.parent().unwrap().join("outside.txt");
    fs::write(&outside, "secret\n").unwrap();
    let repo = f.repo();
    let caches = check_rejected_paths(&repo);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, f.dir.join("link.txt")).unwrap();
        // An alias inside the work tree that resolves into Git metadata.
        std::os::unix::fs::symlink(".git", f.dir.join("meta")).unwrap();
        for path in ["link.txt", "meta/config", "meta/HEAD"] {
            let error = caches
                .blame(
                    &repo,
                    &GitBlameParams {
                        cwd: String::new(),
                        path: path.into(),
                        start_line: 1,
                        end_line: 1,
                        prefetch: None,
                    },
                )
                .unwrap_err();
            assert_eq!(error.code, ErrorCode::BadRequest, "{path}");
        }
    }
    let error = caches
        .log(
            &repo,
            &GitLogParams {
                cwd: String::new(),
                path: Some("../outside.txt".into()),
                scope: None,
                start: 0,
                count: 1,
                lane_start: None,
                lane_count: None,
            },
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::BadRequest);
    assert!(Repo::open(f.dir.parent().unwrap()).unwrap().is_none());
}

fn check_rejected_paths(repo: &crate::git::Repo) -> crate::git::Caches {
    let caches = Caches::default();
    for path in ["../outside.txt", ".git/config", "missing.txt", ""] {
        let error = caches
            .blame(
                repo,
                &GitBlameParams {
                    cwd: String::new(),
                    path: path.into(),
                    start_line: 1,
                    end_line: 1,
                    prefetch: None,
                },
            )
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::BadRequest, "{path}");
    }
    caches
}

/// Timing smoke run on a real repository:
/// `ARCO_GIT_SMOKE=<work tree> ARCO_GIT_SMOKE_FILE=<path> cargo test -p arco-core --lib smoke -- --ignored --nocapture`
#[test]
#[ignore]
fn smoke_on_a_real_repository() {
    let dir = PathBuf::from(std::env::var("ARCO_GIT_SMOKE").unwrap());
    let file = std::env::var("ARCO_GIT_SMOKE_FILE").unwrap();
    let caches = Caches::default();
    let repo = Repo::open(&dir).unwrap().unwrap();
    measure_log_pages(&caches, &repo, &file);
    let head = log(&caches, &repo, GitLogScope::Head, None, 0, 1).commits[0]
        .id
        .clone();
    time("commit detail", || {
        let detail = caches
            .commit(
                &repo,
                &GitCommitParams {
                    cwd: String::new(),
                    id: head.clone(),
                },
            )
            .unwrap();
        format!("files={}", detail.files.len())
    });
    let blame = |start: u32, end: u32| {
        caches
            .blame(
                &repo,
                &GitBlameParams {
                    cwd: String::new(),
                    path: file.clone(),
                    start_line: start,
                    end_line: end,
                    prefetch: None,
                },
            )
            .unwrap()
    };
    time("blame first screen", || {
        let result = blame(1, 60);
        format!("lines={} ranges={}", result.line_count, result.ranges.len())
    });
    time("blame same screen again", || {
        format!("ranges={}", blame(1, 60).ranges.len())
    });
    time("blame next block", || {
        format!("ranges={}", blame(600, 660).ranges.len())
    });
}

fn time(label: &str, mut run: impl FnMut() -> String) {
    use std::time::Instant;
    let started = Instant::now();
    let detail = run();
    println!(
        "{label}: {:.1} ms {detail}",
        started.elapsed().as_secs_f64() * 1000.0
    );
}

fn measure_log_pages(caches: &Caches, repo: &Repo, file: &str) {
    for scope in [GitLogScope::Head, GitLogScope::All] {
        time(&format!("{scope:?} first page"), || {
            let page = log(caches, repo, scope, None, 0, 100);
            format!("loaded={} complete={}", page.loaded, page.complete)
        });
        time(&format!("{scope:?} next page"), || {
            let page = log(caches, repo, scope, None, 100, 100);
            format!("rows={}", page.commits.len())
        });
        time(&format!("{scope:?} far page"), || {
            let page = log(caches, repo, scope, None, 5_000, 100);
            format!(
                "rows={} loaded={} complete={}",
                page.commits.len(),
                page.loaded,
                page.complete
            )
        });
        time(&format!("{scope:?} earlier window"), || {
            let page = log(caches, repo, scope, None, 300, 100);
            format!("rows={}", page.commits.len())
        });
    }
    time("file history all pages", || {
        let pages = all_rows(caches, repo, GitLogScope::Head, Some(file), 100);
        format!(
            "requests={} rows={}",
            pages.len(),
            pages.iter().map(|page| page.commits.len()).sum::<usize>()
        )
    });
}
