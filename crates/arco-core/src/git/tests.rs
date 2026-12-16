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

#[path = "tests/blame.rs"]
mod blame;
#[path = "tests/commits.rs"]
mod commits;
#[path = "tests/history.rs"]
mod history;
use commits::*;
#[path = "tests/patches.rs"]
mod patches;
