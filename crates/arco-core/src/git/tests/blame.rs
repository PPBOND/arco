use super::*;

#[test]
fn edited_renames_among_many_moves_match_git() {
    let mut f = Fixture::new();
    let body: Vec<String> = (1..=60).map(|n| format!("body line {n}")).collect();
    f.write("a.txt", &(body.join("\n") + "\n"));
    let decoy: String = (1..=60).map(|n| format!("decoy {n}\n")).collect();
    f.write("decoy.txt", &decoy);
    for n in 0..30 {
        f.write(&format!("dir/f{n}.txt"), &format!("file {n}\nshared\n"));
    }
    f.commit("base");
    // One commit moves the followed file with edits, deletes a decoy and moves 30 other files.
    f.git(&["mv", "a.txt", "b.txt"]);
    f.git(&["mv", "dir", "moved"]);
    f.git(&["rm", "-q", "decoy.txt"]);
    let mut lines = body.clone();
    for n in [0, 9, 30] {
        lines[n] = format!("moved edit {n}");
    }
    f.write("b.txt", &(lines.join("\n") + "\n"));
    f.commit("move everything");
    lines[20] = "later edit".into();
    f.write("b.txt", &(lines.join("\n") + "\n"));
    f.commit("edit b");
    f.git(&["mv", "b.txt", "c.txt"]);
    lines[50] = "second move edit".into();
    f.write("c.txt", &(lines.join("\n") + "\n"));
    verify_rename_history(f)
}

fn verify_rename_history(mut f: Fixture) {
    f.commit("move again");
    let expected = porcelain_blame(&f, "c.txt");
    let files: Vec<String> = f
        .git(&["blame", "--line-porcelain", "--", "c.txt"])
        .lines()
        .filter_map(|line| line.strip_prefix("filename "))
        .map(str::to_owned)
        .collect();
    assert_eq!(files.iter().filter(|file| *file == "a.txt").count(), 55);
    let repo = f.repo();
    let caches = Caches::default();
    assert_eq!(blame_lines(&caches, &repo, "c.txt", 1, 60), expected);
    let result = caches
        .blame(
            &repo,
            &GitBlameParams {
                cwd: String::new(),
                path: "c.txt".into(),
                start_line: 1,
                end_line: 60,
                prefetch: None,
            },
        )
        .unwrap();
    let mut found = Vec::new();
    for range in &result.ranges {
        let file = range.source_path.clone().unwrap_or_else(|| "c.txt".into());
        found.extend(std::iter::repeat_n(file, range.line_count as usize));
    }
    assert_eq!(found, files);
    let history: Vec<String> = all_rows(&caches, &repo, GitLogScope::Head, Some("c.txt"), 10)
        .iter()
        .flat_map(|page| page.commits.iter().map(|commit| commit.id.clone()))
        .collect();
    let expected: Vec<String> = f
        .git(&["log", "--format=%H", "--follow", "--", "c.txt"])
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(history, expected);
}

#[test]
fn blame_matches_git_and_marks_work_tree_lines() {
    let mut f = Fixture::new();
    let first: String = (1..=1_100).map(|n| format!("first {n}\n")).collect();
    f.write("old.txt", &first);
    f.commit("first");
    f.git(&["mv", "old.txt", "long.txt"]);
    f.commit("rename");
    let mut lines: Vec<String> = first.lines().map(str::to_owned).collect();
    for n in (0..lines.len()).step_by(97) {
        lines[n] = format!("second {n}");
    }
    verify_worktree_blame(f, lines)
}

fn verify_worktree_blame(mut f: Fixture, mut lines: Vec<String>) {
    f.write("long.txt", &(lines.join("\n") + "\n"));
    f.commit("second");
    lines[3] = "work tree".into();
    lines.insert(600, "inserted".into());
    lines.push("no newline".into());
    f.write("long.txt", &lines.join("\n"));
    let expected = porcelain_blame(&f, "long.txt");
    assert_eq!(expected.len(), lines.len());
    let repo = f.repo();
    let caches = Caches::default();
    // Out of order and across block boundaries; later requests reuse cached blocks.
    let mut found = blame_lines(&caches, &repo, "long.txt", 500, 530);
    assert_eq!(found, expected[499..530]);
    found = blame_lines(&caches, &repo, "long.txt", 1, 1_102);
    assert_eq!(found, expected);
    found = blame_lines(&caches, &repo, "long.txt", 1_100, 5_000);
    assert_eq!(found, expected[1_099..]);
    assert_eq!(found.last().unwrap().0, "0".repeat(40));
    let renamed = caches
        .blame(
            &repo,
            &GitBlameParams {
                cwd: String::new(),
                path: "long.txt".into(),
                start_line: 2,
                end_line: 2,
                prefetch: None,
            },
        )
        .unwrap();
    assert_eq!(renamed.ranges[0].source_path.as_deref(), Some("old.txt"));
    assert_eq!(renamed.line_count, lines.len() as u32);

    // Saving the file changes the snapshot and the answer.
    let before = renamed.snapshot;
    lines[1] = "edited again".into();
    f.write("long.txt", &lines.join("\n"));
    let after = caches
        .blame(
            &repo,
            &GitBlameParams {
                cwd: String::new(),
                path: "long.txt".into(),
                start_line: 2,
                end_line: 2,
                prefetch: None,
            },
        )
        .unwrap();
    assert_ne!(after.snapshot, before);
    assert_eq!(after.ranges[0].commit, None);
}

#[test]
fn blame_converts_line_endings_like_git() {
    const LF: &str = "one\ntwo\nthree\n";
    const CRLF: &str = "one\r\ntwo\r\nthree\r\n";
    const SECOND_CRLF: &str = "one\ntwo\r\nthree\n";
    const ZERO: &str = "0000000000000000000000000000000000000000";
    let cases = line_ending_cases(CRLF, SECOND_CRLF);
    let mut converted = 0;
    for case in cases {
        let mut f = Fixture::new();
        f.git(&["config", "core.autocrlf", case.autocrlf]);
        if let Some(attributes) = case.attributes {
            f.write(".gitattributes", attributes);
        }
        f.write("file.txt", LF);
        f.commit("add");
        f.write("file.txt", case.work_tree);
        let expected = porcelain_blame(&f, "file.txt");
        let repo = f.repo();
        let found = blame_lines(&Caches::default(), &repo, "file.txt", 1, 3);
        assert_eq!(
            found, expected,
            "autocrlf={} attributes={:?}",
            case.autocrlf, case.attributes
        );
        converted += usize::from(expected.iter().all(|(id, _)| id != ZERO));
    }
    // Both outcomes are exercised: some settings fold the CRLF away, others keep it as a change.
    assert!(
        converted > 0 && converted < 9,
        "{converted} of 9 cases saw no change"
    );

    assert_index_keeps_crlf(CRLF);
}

struct LineEndingCase {
    autocrlf: &'static str,
    attributes: Option<&'static str>,
    work_tree: &'static str,
}
fn line_ending_cases(crlf: &'static str, second_crlf: &'static str) -> [LineEndingCase; 9] {
    [
        LineEndingCase {
            autocrlf: "true",
            attributes: None,
            work_tree: crlf,
        },
        LineEndingCase {
            autocrlf: "input",
            attributes: None,
            work_tree: crlf,
        },
        LineEndingCase {
            autocrlf: "false",
            attributes: None,
            work_tree: crlf,
        },
        LineEndingCase {
            autocrlf: "false",
            attributes: Some("*.txt text\n"),
            work_tree: crlf,
        },
        LineEndingCase {
            autocrlf: "false",
            attributes: Some("*.txt eol=crlf\n"),
            work_tree: crlf,
        },
        LineEndingCase {
            autocrlf: "true",
            attributes: Some("*.txt text=auto\n"),
            work_tree: crlf,
        },
        LineEndingCase {
            autocrlf: "false",
            attributes: Some("*.txt -text\n"),
            work_tree: second_crlf,
        },
        LineEndingCase {
            autocrlf: "true",
            attributes: Some("*.txt -text\n"),
            work_tree: second_crlf,
        },
        LineEndingCase {
            autocrlf: "true",
            attributes: Some("*.txt binary\n"),
            work_tree: crlf,
        },
    ]
}

fn assert_index_keeps_crlf(crlf: &str) {
    // `text=auto` leaves CRLF alone when the index already has it, as Git does.
    let mut f = Fixture::new();
    f.write("file.txt", crlf);
    let first = f.commit("committed with CRLF");
    f.write(".gitattributes", "*.txt text=auto\n");
    f.commit("attributes");
    f.write("file.txt", "one\r\nTWO\r\nthree\r\n");
    let expected = porcelain_blame(&f, "file.txt");
    assert_eq!(expected[0].0, first);
    let repo = f.repo();
    let caches = Caches::default();
    assert_eq!(blame_lines(&caches, &repo, "file.txt", 1, 3), expected);

    // The result names the text version `workspace.readFile` shows for the same bytes.
    let result = caches
        .blame(
            &repo,
            &GitBlameParams {
                cwd: String::new(),
                path: "file.txt".into(),
                start_line: 1,
                end_line: 1,
                prefetch: None,
            },
        )
        .unwrap();
    let shown = crate::workspace::read_file(Some(&f.dir), "file.txt", false).unwrap();
    assert_eq!(
        result.file_snapshot,
        shown.review.map(|review| review.snapshot)
    );
    assert!(result.file_snapshot.is_some());
}

#[test]
fn blame_reads_attributes_from_the_index_when_the_work_tree_copy_is_missing() {
    let layouts = [
        (".gitattributes", "file.txt"),
        ("sub/.gitattributes", "sub/file.txt"),
    ];
    // Git reads an executable `.gitattributes` from the index as well as a plain one.
    for ((attributes, file), mode) in layouts
        .into_iter()
        .flat_map(|layout| [(layout, "100644"), (layout, "100755")])
    {
        verify_attribute_rule(attributes, file, mode);
    }

    // A repository without an index blames every line as uncommitted.
    let f = Fixture::new();
    f.write("file.txt", SECOND_CRLF);
    assert!(!f.dir.join(".git/index").exists());
    let found = blame_lines(&Caches::default(), &f.repo(), "file.txt", 1, 3);
    assert_eq!(found.len(), 3);
    assert!(found.iter().all(|(id, _)| id == ZERO));
}

fn verify_attribute_rule(attributes: &str, file: &str, mode: &str) {
    let mut f = Fixture::new();
    f.git(&["config", "core.autocrlf", "true"]);
    // Keeps the staged mode when the work tree file's differs, as on Windows.
    f.git(&["config", "core.filemode", "false"]);
    f.write(attributes, "*.txt -text\n");
    f.write(file, LF);
    f.git(&["add", "-A"]);
    if mode == "100755" {
        f.git(&["update-index", "--chmod=+x", attributes]);
    }
    f.commit("add");
    assert!(f.git(&["ls-files", "-s", attributes]).starts_with(mode));
    fs::remove_file(f.dir.join(attributes)).unwrap();
    f.write(file, SECOND_CRLF);
    assert!(
        f.git(&["check-attr", "text", "--", file])
            .contains("text: unset")
    );
    let expected = porcelain_blame(&f, file);
    assert_eq!(expected[1].0, ZERO, "{attributes} {mode}");
    let repo = f.repo();
    let caches = Caches::default();
    assert_eq!(
        blame_lines(&caches, &repo, file, 1, 3),
        expected,
        "{attributes} {mode}"
    );

    // A work tree copy still wins over the index.
    f.write(attributes, "*.txt text\n");
    let expected = porcelain_blame(&f, file);
    assert_ne!(expected[1].0, ZERO, "{attributes} {mode}");
    assert_eq!(
        blame_lines(&caches, &repo, file, 1, 3),
        expected,
        "{attributes} {mode}"
    );

    // Removing the entry from the index is seen by the same caches.
    fs::remove_file(f.dir.join(attributes)).unwrap();
    f.git(&["rm", "-q", "--cached", attributes]);
    let expected = porcelain_blame(&f, file);
    assert_ne!(expected[1].0, ZERO, "{attributes} {mode}");
    assert_eq!(
        blame_lines(&caches, &repo, file, 1, 3),
        expected,
        "{attributes} {mode}"
    );
}
const LF: &str = "one\ntwo\nthree\n";
const SECOND_CRLF: &str = "one\ntwo\r\nthree\n";
const ZERO: &str = "0000000000000000000000000000000000000000";
