use super::*;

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
pub(super) fn import_history(f: &Fixture, count: usize, every: usize) {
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
