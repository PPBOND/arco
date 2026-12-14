//! Fixture repositories built with the git binary, which also gives the expected answers.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use arco_proto::rpc::{
    ErrorCode, GitBlameParams, GitCommitDiffParams, GitCommitDiffResult, GitCommitParams,
    GitGraphPart, GitLogParams, GitLogResult, GitLogScope, GitRefKind, GitReviewRowKind,
};

use super::{Caches, Repo};
use crate::files;

struct Fixture {
    _temp: tempfile::TempDir,
    dir: PathBuf,
    clock: i64,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let dir = files::normalize(temp.path()).join("repo");
        fs::create_dir(&dir).unwrap();
        let fixture = Self {
            _temp: temp,
            dir,
            clock: 1_700_000_000,
        };
        fixture.git(&["init", "-q", "-b", "main"]);
        // Explicit, so neither git nor Arco picks up the machine's setting.
        fixture.git(&["config", "core.autocrlf", "false"]);
        fixture
    }

    fn git_in(&self, cwd: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(cwd)
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "tag.gpgsign=false",
                "-c",
                "user.name=Arco Test",
                "-c",
                "user.email=test@arco.invalid",
                "-c",
                "merge.ff=false",
            ])
            .args(args)
            .env("GIT_AUTHOR_DATE", format!("@{} +0800", self.clock))
            .env("GIT_COMMITTER_DATE", format!("@{} +0800", self.clock))
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn git(&self, args: &[&str]) -> String {
        self.git_in(&self.dir, args)
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Commits everything at the next tick of the fixture clock and returns the commit id.
    fn commit(&mut self, message: &str) -> String {
        self.clock += 60;
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
        self.git(&["rev-parse", "HEAD"]).trim().to_owned()
    }

    fn merge(&mut self, branches: &[&str], message: &str) -> String {
        self.clock += 60;
        let mut args = vec!["merge", "-q", "--no-ff", "-m", message];
        args.extend(branches);
        self.git(&args);
        self.git(&["rev-parse", "HEAD"]).trim().to_owned()
    }

    fn repo(&self) -> Repo {
        Repo::open(&self.dir).unwrap().unwrap()
    }
}

fn log(
    caches: &Caches,
    repo: &Repo,
    scope: GitLogScope,
    path: Option<&str>,
    start: u32,
    count: u32,
) -> GitLogResult {
    caches
        .log(
            repo,
            &GitLogParams {
                cwd: String::new(),
                path: path.map(Into::into),
                scope: Some(scope),
                start,
                count,
                lane_start: None,
                lane_count: None,
            },
        )
        .unwrap()
}

/// Every row, read page by page; asks again while a request ends before its page is full.
fn all_rows(
    caches: &Caches,
    repo: &Repo,
    scope: GitLogScope,
    path: Option<&str>,
    page: u32,
) -> Vec<GitLogResult> {
    let mut pages = Vec::new();
    let mut start = 0;
    loop {
        let result = log(caches, repo, scope, path, start, page);
        start += result.commits.len() as u32;
        let done = result.complete && start >= result.loaded;
        pages.push(result);
        if done {
            return pages;
        }
    }
}

fn rev_list(fixture: &Fixture, args: &[&str]) -> Vec<(String, Vec<String>)> {
    let mut command = vec!["rev-list", "--date-order", "--parents"];
    command.extend(args);
    fixture
        .git(&command)
        .lines()
        .map(|line| {
            let mut ids = line.split(' ').map(str::to_owned);
            let id = ids.next().unwrap();
            (id, ids.collect())
        })
        .collect()
}

/// Lanes open at the bottom of each row are exactly those the next row continues.
fn assert_connected(pages: &[GitLogResult]) {
    let rows: Vec<_> = pages.iter().flat_map(|page| page.graph.iter()).collect();
    for pair in rows.windows(2) {
        let below: HashSet<u16> = pair[0]
            .lines
            .iter()
            .filter_map(|line| match line.part {
                GitGraphPart::Bottom => Some(line.to),
                GitGraphPart::Through => Some(line.from),
                GitGraphPart::Top => None,
            })
            .collect();
        let above: HashSet<u16> = pair[1]
            .lines
            .iter()
            .filter(|line| line.part != GitGraphPart::Bottom)
            .map(|line| line.from)
            .collect();
        assert_eq!(below, above, "{:?} then {:?}", pair[0], pair[1]);
    }
    let last = rows.last().unwrap();
    assert!(last.lines.iter().all(|line| line.part == GitGraphPart::Top));
}

/// main: A B E M1 M2, feature: C D (merged by M1), x: F from C, y: G from A (octopus M2).
fn branchy() -> (Fixture, HashMap<&'static str, String>) {
    let mut f = Fixture::new();
    let mut ids = HashMap::new();
    f.write("file.txt", "a\n");
    ids.insert("A", f.commit("A"));
    f.git(&["branch", "y"]);
    f.write("file.txt", "a\nb\n");
    ids.insert("B", f.commit("B"));
    f.git(&["tag", "-a", "-m", "release", "v1"]);
    f.git(&["switch", "-q", "-c", "feature"]);
    f.write("feature.txt", "c\n");
    ids.insert("C", f.commit("C"));
    f.git(&["branch", "x"]);
    f.write("feature.txt", "c\nd\n");
    ids.insert("D", f.commit("D"));
    f.git(&["switch", "-q", "main"]);
    f.write("main.txt", "e\n");
    ids.insert("E", f.commit("E"));
    ids.insert("M1", f.merge(&["feature"], "M1"));
    f.git(&["switch", "-q", "x"]);
    f.write("x.txt", "f\n");
    ids.insert("F", f.commit("F"));
    f.git(&["switch", "-q", "y"]);
    f.write("y.txt", "g\n");
    ids.insert("G", f.commit("G"));
    f.git(&["switch", "-q", "main"]);
    ids.insert("M2", f.merge(&["x", "y"], "M2"));
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    f.git(&["tag", "tree-tag", tree.trim()]);
    (f, ids)
}

#[test]
fn history_pages_follow_git_date_order() {
    let (f, ids) = branchy();
    let repo = f.repo();
    let caches = Caches::default();
    let expected = rev_list(&f, &["HEAD"]);
    let pages = all_rows(&caches, &repo, GitLogScope::Head, None, 3);
    let rows: Vec<(String, Vec<String>)> = pages
        .iter()
        .flat_map(|page| page.commits.iter())
        .map(|commit| (commit.id.clone(), commit.parents.clone()))
        .collect();
    assert_eq!(rows, expected);
    assert!(pages.iter().all(|page| page.snapshot == pages[0].snapshot));
    assert_eq!(pages.last().unwrap().loaded as usize, expected.len());
    assert_eq!(
        pages.iter().map(|page| page.graph.len()).sum::<usize>(),
        expected.len()
    );
    assert_connected(&pages);
    let octopus = &pages[0].graph[0];
    assert_eq!(
        octopus
            .lines
            .iter()
            .filter(|line| line.part == GitGraphPart::Bottom)
            .count(),
        3
    );
    let head = &pages[0].commits[0];
    assert_eq!(head.id, ids["M2"]);
    assert_eq!(head.subject, "M2");
    assert_eq!(head.author_name, "Arco Test");
    assert!(
        head.refs
            .iter()
            .any(|label| label.name == "main" && label.kind == GitRefKind::Branch && label.current)
    );
    let tagged = pages
        .iter()
        .flat_map(|page| page.commits.iter())
        .find(|commit| commit.id == ids["B"])
        .unwrap();
    assert!(
        tagged
            .refs
            .iter()
            .any(|label| label.name == "v1" && label.kind == GitRefKind::Tag)
    );

    // A page in the middle reads the kept rows and lays out the same lanes as the full walk.
    let middle = log(&caches, &repo, GitLogScope::Head, None, 4, 3);
    let flat: Vec<_> = pages.iter().flat_map(|page| page.graph.iter()).collect();
    assert_eq!(middle.graph.iter().collect::<Vec<_>>(), flat[4..7]);
}

#[test]
fn all_refs_scope_covers_every_branch_children_first() {
    let (mut f, _) = branchy();
    f.git(&["switch", "-q", "-c", "side", "HEAD~1"]);
    f.write("side.txt", "s\n");
    let side = f.commit("side");
    f.git(&["switch", "-q", "main"]);
    let repo = f.repo();
    let caches = Caches::default();
    let expected = rev_list(&f, &["--branches", "--tags", "HEAD"]);
    let pages = all_rows(&caches, &repo, GitLogScope::All, None, 4);
    let rows: Vec<(String, Vec<String>)> = pages
        .iter()
        .flat_map(|page| page.commits.iter())
        .map(|commit| (commit.id.clone(), commit.parents.clone()))
        .collect();
    assert_eq!(
        rows.iter().collect::<HashSet<_>>(),
        expected.iter().collect::<HashSet<_>>()
    );
    let position: HashMap<&str, usize> = rows
        .iter()
        .enumerate()
        .map(|(index, (id, _))| (id.as_str(), index))
        .collect();
    for (index, (_, parents)) in rows.iter().enumerate() {
        for parent in parents {
            assert!(position[parent.as_str()] > index);
        }
    }
    assert!(rows.iter().any(|(id, _)| *id == side));
    assert_connected(&pages);

    // HEAD-only history differs, and moving a ref starts a new snapshot.
    let head = log(&caches, &repo, GitLogScope::Head, None, 0, 50);
    assert!(head.commits.iter().all(|commit| commit.id != side));
    f.write("main.txt", "later\n");
    f.commit("later");
    let after = log(&caches, &repo, GitLogScope::Head, None, 0, 50);
    assert_ne!(after.snapshot, head.snapshot);
    assert_eq!(after.commits[0].subject, "later");
    assert_eq!(after.loaded, head.loaded + 1);
}

/// `count` linear commits on main; every `every`th one rewrites `tracked.txt`.
fn import_history(f: &Fixture, count: usize, every: usize) {
    use std::{io::Write, process::Stdio};
    let mut stream = String::new();
    for n in 0..count {
        let message = format!("commit {n}");
        stream.push_str(&format!(
            "commit refs/heads/main\nmark :{}\ncommitter Arco Test <test@arco.invalid> {} +0800\ndata {}\n{message}\n",
            n + 1,
            f.clock + n as i64 * 60,
            message.len(),
        ));
        if n > 0 {
            stream.push_str(&format!("from :{n}\n"));
        }
        if n % every == 0 {
            let content = format!("{n}\n");
            stream.push_str(&format!(
                "M 100644 inline tracked.txt\ndata {}\n{content}\n",
                content.len()
            ));
        }
    }
    let mut child = Command::new("git")
        .current_dir(&f.dir)
        .args(["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stream.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
    f.git(&["reset", "-q", "--hard", "main"]);
}

#[test]
fn long_history_pages_without_rewalking() {
    let f = Fixture::new();
    import_history(&f, 1_200, 100);
    let repo = f.repo();
    let caches = Caches::default();
    let first = log(&caches, &repo, GitLogScope::Head, None, 0, 100);
    assert_eq!(first.loaded, 100);
    assert!(!first.complete);
    let far = log(&caches, &repo, GitLogScope::Head, None, 1_150, 100);
    assert_eq!(far.commits.len(), 50);
    assert!(far.complete);
    assert_eq!(far.loaded, 1_200);
    assert_eq!(far.commits.last().unwrap().subject, "commit 0");
    let expected: Vec<String> = f
        .git(&["log", "--format=%H", "--follow", "--", "tracked.txt"])
        .lines()
        .map(str::to_owned)
        .collect();
    let pages = all_rows(&caches, &repo, GitLogScope::Head, Some("tracked.txt"), 5);
    let found: Vec<String> = pages
        .iter()
        .flat_map(|page| page.commits.iter())
        .map(|commit| commit.id.clone())
        .collect();
    assert_eq!(found, expected);
    assert!(pages.iter().all(|page| page.graph.is_empty()));
}

#[test]
fn file_history_follows_renames_through_merges() {
    let mut f = Fixture::new();
    let body: String = (1..=40).map(|n| format!("line {n}\n")).collect();
    f.write("a.txt", &body);
    f.write("other.txt", "o\n");
    f.commit("add a");
    f.write("a.txt", &format!("{body}line 41\n"));
    f.commit("edit a");
    f.git(&["mv", "a.txt", "b.txt"]);
    f.commit("rename a to b");
    f.git(&["switch", "-q", "-c", "side"]);
    f.write("b.txt", &format!("top\n{body}line 41\n"));
    f.commit("side edits b");
    f.git(&["switch", "-q", "main"]);
    f.write("other.txt", "o2\n");
    f.commit("main edits other");
    f.merge(&["side"], "merge side");
    f.write("b.txt", &format!("top\n{body}line 41\nline 42\n"));
    f.commit("edit b");
    let expected: Vec<String> = f
        .git(&["log", "--format=%H", "--follow", "--", "b.txt"])
        .lines()
        .map(str::to_owned)
        .collect();
    let repo = f.repo();
    let caches = Caches::default();
    let pages = all_rows(&caches, &repo, GitLogScope::Head, Some("b.txt"), 2);
    let commits: Vec<_> = pages.iter().flat_map(|page| page.commits.iter()).collect();
    assert_eq!(
        commits
            .iter()
            .map(|commit| commit.id.clone())
            .collect::<Vec<_>>(),
        expected
    );
    let subjects: Vec<&str> = commits
        .iter()
        .map(|commit| commit.subject.as_str())
        .collect();
    assert_eq!(
        subjects,
        ["edit b", "side edits b", "rename a to b", "edit a", "add a"]
    );
    assert_eq!(commits[2].path, None);
    assert_eq!(commits[3].path.as_deref(), Some("a.txt"));
    assert_eq!(commits[4].path.as_deref(), Some("a.txt"));
}

fn porcelain_blame(f: &Fixture, path: &str) -> Vec<(String, u32)> {
    let mut lines = Vec::new();
    for line in f.git(&["blame", "--line-porcelain", "--", path]).lines() {
        let mut fields = line.split(' ');
        let (Some(id), Some(source), Some(_)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if id.len() == 40 && id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            lines.push((id.to_owned(), source.parse().unwrap()));
        }
    }
    lines
}

fn blame_lines(
    caches: &Caches,
    repo: &Repo,
    path: &str,
    start: u32,
    end: u32,
) -> Vec<(String, u32)> {
    let result = caches
        .blame(
            repo,
            &GitBlameParams {
                cwd: String::new(),
                path: path.into(),
                start_line: start,
                end_line: end,
                prefetch: None,
            },
        )
        .unwrap();
    let mut lines = Vec::new();
    let mut next = start;
    for range in &result.ranges {
        assert_eq!(range.start_line, next);
        next += range.line_count;
        for offset in 0..range.line_count {
            let id = range.commit.clone().unwrap_or_else(|| "0".repeat(40));
            lines.push((id, range.source_line + offset));
            if let Some(commit) = &range.commit {
                assert!(result.commits.iter().any(|known| known.id == *commit));
            }
        }
    }
    lines
}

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
    struct Case {
        autocrlf: &'static str,
        attributes: Option<&'static str>,
        work_tree: &'static str,
    }
    const LF: &str = "one\ntwo\nthree\n";
    const CRLF: &str = "one\r\ntwo\r\nthree\r\n";
    const SECOND_CRLF: &str = "one\ntwo\r\nthree\n";
    const ZERO: &str = "0000000000000000000000000000000000000000";
    let cases = [
        Case {
            autocrlf: "true",
            attributes: None,
            work_tree: CRLF,
        },
        Case {
            autocrlf: "input",
            attributes: None,
            work_tree: CRLF,
        },
        Case {
            autocrlf: "false",
            attributes: None,
            work_tree: CRLF,
        },
        Case {
            autocrlf: "false",
            attributes: Some("*.txt text\n"),
            work_tree: CRLF,
        },
        Case {
            autocrlf: "false",
            attributes: Some("*.txt eol=crlf\n"),
            work_tree: CRLF,
        },
        Case {
            autocrlf: "true",
            attributes: Some("*.txt text=auto\n"),
            work_tree: CRLF,
        },
        Case {
            autocrlf: "false",
            attributes: Some("*.txt -text\n"),
            work_tree: SECOND_CRLF,
        },
        Case {
            autocrlf: "true",
            attributes: Some("*.txt -text\n"),
            work_tree: SECOND_CRLF,
        },
        Case {
            autocrlf: "true",
            attributes: Some("*.txt binary\n"),
            work_tree: CRLF,
        },
    ];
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

    // `text=auto` leaves CRLF alone when the index already has it, as Git does.
    let mut f = Fixture::new();
    f.write("file.txt", CRLF);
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
    const LF: &str = "one\ntwo\nthree\n";
    const SECOND_CRLF: &str = "one\ntwo\r\nthree\n";
    const ZERO: &str = "0000000000000000000000000000000000000000";
    let layouts = [
        (".gitattributes", "file.txt"),
        ("sub/.gitattributes", "sub/file.txt"),
    ];
    // Git reads an executable `.gitattributes` from the index as well as a plain one.
    for ((attributes, file), mode) in layouts
        .into_iter()
        .flat_map(|layout| [(layout, "100644"), (layout, "100755")])
    {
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

    // A repository without an index blames every line as uncommitted.
    let f = Fixture::new();
    f.write("file.txt", SECOND_CRLF);
    assert!(!f.dir.join(".git/index").exists());
    let found = blame_lines(&Caches::default(), &f.repo(), "file.txt", 1, 3);
    assert_eq!(found.len(), 3);
    assert!(found.iter().all(|(id, _)| id == ZERO));
}

#[test]
fn commit_detail_matches_git_numstat() {
    let mut f = Fixture::new();
    let body: String = (1..=30).map(|n| format!("row {n}\n")).collect();
    f.write("keep.txt", &body);
    f.write("gone.txt", "bye\n");
    f.write("bin.dat", "\0binary");
    f.commit("base");
    f.git(&["mv", "keep.txt", "moved.txt"]);
    f.write("moved.txt", &format!("{body}row 31\n"));
    fs::remove_file(f.dir.join("gone.txt")).unwrap();
    f.write("new/nested.txt", "x\ny\n");
    f.write("bin.dat", "\0binary2");
    let id = f.commit("change\n\nbody text");
    let repo = f.repo();
    let detail = Caches::default()
        .commit(
            &repo,
            &GitCommitParams {
                cwd: String::new(),
                id: id.clone(),
            },
        )
        .unwrap();
    assert_eq!(detail.message, "change\n\nbody text\n");
    assert_eq!(detail.author.offset_minutes, 480);
    let numstat = f.git(&["diff-tree", "-r", "-M", "--numstat", "-z", "HEAD~1", "HEAD"]);
    let mut expected: HashMap<String, (Option<u32>, Option<u32>)> = HashMap::new();
    let mut fields = numstat.split('\0').filter(|field| !field.is_empty());
    while let Some(head) = fields.next() {
        let mut counts = head.split('\t');
        let added = counts.next().unwrap().parse().ok();
        let deleted = counts.next().unwrap().parse().ok();
        let path = match counts.next().filter(|path| !path.is_empty()) {
            Some(path) => path.to_owned(),
            None => {
                fields.next();
                fields.next().unwrap().to_owned()
            }
        };
        expected.insert(path, (added, deleted));
    }
    let found: HashMap<String, (Option<u32>, Option<u32>)> = detail
        .files
        .iter()
        .map(|file| (file.path.clone(), (file.additions, file.deletions)))
        .collect();
    assert_eq!(found, expected);
    let moved = detail
        .files
        .iter()
        .find(|file| file.path == "moved.txt")
        .unwrap();
    assert_eq!(
        (moved.status.as_str(), moved.old_path.as_deref()),
        ("renamed", Some("keep.txt"))
    );
    let error = Caches::default()
        .commit(
            &repo,
            &GitCommitParams {
                cwd: String::new(),
                id: "f".repeat(40),
            },
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
}

#[test]
fn commit_detail_resolves_short_ids_and_ref_names() {
    let mut f = Fixture::new();
    f.write("a.txt", "a\n");
    let first = f.commit("first");
    f.git(&["tag", "-a", "v1.0", "-m", "release"]);
    f.git(&["branch", "side"]);
    f.write("a.txt", "b\n");
    let second = f.commit("second");
    let repo = f.repo();
    let resolve = |id: &str| {
        Caches::default().commit(
            &repo,
            &GitCommitParams {
                cwd: String::new(),
                id: id.to_owned(),
            },
        )
    };
    for (input, expected) in [
        (&first[..7], &first),
        (&first[..7].to_ascii_uppercase()[..], &first),
        (" main ", &second),
        ("v1.0", &first),
        ("refs/heads/side", &first),
        ("HEAD", &second),
    ] {
        assert_eq!(&resolve(input).unwrap().id, expected, "{input}");
    }
    for missing in ["nope", "0000000", "main~1", ""] {
        assert!(resolve(missing).is_err(), "{missing}");
    }
    assert_eq!(resolve("nope").unwrap_err().code, ErrorCode::NotFound);
}

fn commit_diff(
    f: &Fixture,
    id: &str,
    path: &str,
    old_path: Option<&str>,
) -> arco_agent_api::Result<GitCommitDiffResult> {
    Caches::default().commit_diff(
        &f.repo(),
        &GitCommitDiffParams {
            cwd: String::new(),
            id: id.to_owned(),
            path: path.to_owned(),
            old_path: old_path.map(str::to_owned),
        },
    )
}

/// `git diff` hunk lines without the file header, function context and end-of-file notes.
fn git_patch(f: &Fixture, range: &[&str], paths: &[&str]) -> Vec<String> {
    let mut args = vec!["diff", "--no-color", "--no-ext-diff", "-U3", "-M"];
    args.extend(range);
    args.push("--");
    args.extend(paths);
    f.git(&args)
        .lines()
        .skip_while(|line| !line.starts_with("@@"))
        .filter(|line| !line.starts_with('\\'))
        .map(|line| match line.strip_prefix("@@ ") {
            Some(rest) => format!("@@ {} @@", rest.split(" @@").next().unwrap()),
            None => line.to_owned(),
        })
        .collect()
}

fn patch_lines(result: &GitCommitDiffResult) -> Vec<String> {
    result
        .rows
        .iter()
        .map(|row| match row.kind {
            GitReviewRowKind::Hunk | GitReviewRowKind::Meta => row.text.clone(),
            GitReviewRowKind::Context => format!(" {}", row.text),
            GitReviewRowKind::Added => format!("+{}", row.text),
            GitReviewRowKind::Removed => format!("-{}", row.text),
        })
        .collect()
}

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
    let caches = Caches::default();
    for path in ["../outside.txt", ".git/config", "missing.txt", ""] {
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

/// Timing smoke run on a real repository:
/// `ARCO_GIT_SMOKE=<work tree> ARCO_GIT_SMOKE_FILE=<path> cargo test -p arco-core --lib smoke -- --ignored --nocapture`
#[test]
#[ignore]
fn smoke_on_a_real_repository() {
    use std::time::Instant;
    let dir = PathBuf::from(std::env::var("ARCO_GIT_SMOKE").unwrap());
    let file = std::env::var("ARCO_GIT_SMOKE_FILE").unwrap();
    let caches = Caches::default();
    let time = |label: &str, run: &mut dyn FnMut() -> String| {
        let started = Instant::now();
        let detail = run();
        println!(
            "{label}: {:.1} ms {detail}",
            started.elapsed().as_secs_f64() * 1000.0
        );
    };
    let repo = Repo::open(&dir).unwrap().unwrap();
    for scope in [GitLogScope::Head, GitLogScope::All] {
        time(&format!("{scope:?} first page"), &mut || {
            let page = log(&caches, &repo, scope, None, 0, 100);
            format!("loaded={} complete={}", page.loaded, page.complete)
        });
        time(&format!("{scope:?} next page"), &mut || {
            let page = log(&caches, &repo, scope, None, 100, 100);
            format!("rows={}", page.commits.len())
        });
        time(&format!("{scope:?} far page"), &mut || {
            let page = log(&caches, &repo, scope, None, 5_000, 100);
            format!(
                "rows={} loaded={} complete={}",
                page.commits.len(),
                page.loaded,
                page.complete
            )
        });
        time(&format!("{scope:?} earlier window"), &mut || {
            let page = log(&caches, &repo, scope, None, 300, 100);
            format!("rows={}", page.commits.len())
        });
    }
    time("file history all pages", &mut || {
        let pages = all_rows(&caches, &repo, GitLogScope::Head, Some(&file), 100);
        format!(
            "requests={} rows={}",
            pages.len(),
            pages.iter().map(|page| page.commits.len()).sum::<usize>()
        )
    });
    let head = log(&caches, &repo, GitLogScope::Head, None, 0, 1).commits[0]
        .id
        .clone();
    time("commit detail", &mut || {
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
    time("blame first screen", &mut || {
        let result = blame(1, 60);
        format!("lines={} ranges={}", result.line_count, result.ranges.len())
    });
    time("blame same screen again", &mut || {
        format!("ranges={}", blame(1, 60).ranges.len())
    });
    time("blame next block", &mut || {
        format!("ranges={}", blame(600, 660).ranges.len())
    });
}
