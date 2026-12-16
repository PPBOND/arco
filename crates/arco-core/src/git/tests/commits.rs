use super::*;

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
    verify_moved_files(detail, repo)
}

fn verify_moved_files(detail: arco_proto::rpc::GitCommitResult, repo: crate::git::Repo) {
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

pub(super) fn commit_diff(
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
