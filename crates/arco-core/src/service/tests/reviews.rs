use super::*;

#[tokio::test]
async fn new_worktrees_live_in_arco_home_and_list_with_their_repository() {
    let temp = tempfile::tempdir().unwrap();
    let root = files::normalize(temp.path());
    let repo = root.join("repo");
    let plain = root.join("plain");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&plain).unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(&repo)
            .args([
                "-c",
                "user.name=Arco Test",
                "-c",
                "user.email=test@arco.invalid",
            ])
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "first"]);
    let head = git(&["rev-parse", "HEAD"]);
    check_worktree_location(root, plain, &repo, head).await
}

async fn check_worktree_location(root: PathBuf, plain: PathBuf, repo: &Path, head: String) {
    let core = Core::new(
        Home::open(root.join(".arco"), root.clone()).unwrap(),
        Registry::default(),
    );

    assert_eq!(
        core.git_branches(&plain).await.unwrap(),
        GitBranchesResult::default()
    );
    let branches = core.git_branches(repo).await.unwrap();
    assert!(branches.is_repo);
    assert_eq!(branches.current.as_deref(), Some("main"));
    let error = core
        .create_worktree(CreateWorktreeParams {
            cwd: plain.to_string_lossy().into_owned(),
            base: None,
        })
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::BadRequest);

    let created = core
        .create_worktree(CreateWorktreeParams {
            cwd: repo.to_string_lossy().into_owned(),
            base: None,
        })
        .await
        .unwrap();
    assert_eq!(created.head, head);
    let path = PathBuf::from(&created.path);
    assert_eq!(path.file_name().unwrap(), "repo");
    let slot = path.parent().unwrap();
    assert_eq!(slot.parent().unwrap(), root.join(".arco").join("worktrees"));
    assert_eq!(slot.file_name().unwrap().len(), 4);
    let listed = core.worktrees(repo).await.unwrap();
    assert_eq!(
        listed.main_root.as_deref(),
        Some(repo.to_string_lossy().as_ref())
    );
    assert!(
        listed
            .worktrees
            .iter()
            .any(|worktree| worktree.path == created.path && worktree.detached)
    );
    let from_worktree = core.worktrees(&path).await.unwrap();
    assert_eq!(from_worktree.main_root, listed.main_root);
}

#[tokio::test]
async fn commit_notes_stay_with_their_commit_and_side() {
    let temp = tempfile::tempdir().unwrap();
    let root = files::normalize(temp.path());
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(&repo)
            .args([
                "-c",
                "user.name=Arco Test",
                "-c",
                "user.email=test@arco.invalid",
            ])
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "first"]);
    let first = git(&["rev-parse", "HEAD"]);
    std::fs::write(repo.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    git(&["commit", "-q", "-am", "second"]);
    let second = git(&["rev-parse", "HEAD"]);
    let core = Core::new(
        Home::open(root.join(".arco"), root.clone()).unwrap(),
        Registry::default(),
    );
    let cwd = repo.to_string_lossy().into_owned();
    check_commit_reviews(&cwd, &second, &repo, &core, &first).await;
    let diff = |id: &str| GitCommitDiffParams {
        cwd: cwd.clone(),
        id: id.to_owned(),
        path: "a.txt".into(),
        old_path: None,
    };
    let notes = core
        .git_commit_diff(&repo, diff(&second))
        .await
        .unwrap()
        .notes;
    assert_eq!(notes.len(), 2);
    let notes = core
        .git_commit_diff(&repo, diff(&first))
        .await
        .unwrap()
        .notes;
    assert!(notes.is_empty());
}

async fn check_commit_reviews(cwd: &str, second: &str, repo: &Path, core: &Arc<Core>, first: &str) {
    let save = |id: &str, side, line, snapshot: &str| ReviewSaveParams {
        cwd: cwd.to_owned(),
        path: "a.txt".into(),
        resolved_path: None,
        old_path: None,
        id: id.repeat(16),
        snapshot: snapshot.into(),
        side,
        start_line: line,
        end_line: line,
        context_line: None,
        text: "why".into(),
        commit: Some(second.to_owned()),
    };
    let dir = Some(repo.to_owned());
    for (id, side) in [("01", ReviewSide::New), ("02", ReviewSide::Old)] {
        let note = core
            .save_review(dir.clone(), save(id, side, 2, second))
            .await
            .unwrap();
        assert_eq!(
            (note.path.as_str(), note.snapshot.as_str()),
            ("a.txt", second)
        );
    }
    for rejected in [
        save("03", ReviewSide::New, 9, second),
        save("04", ReviewSide::New, 2, first),
        save("05", ReviewSide::Source, 2, second),
    ] {
        assert!(core.save_review(dir.clone(), rejected).await.is_err());
    }
}

#[tokio::test]
async fn known_file_snapshot_omits_only_text_and_returns_new_notes() {
    let temp = tempfile::tempdir().unwrap();
    let root = files::normalize(temp.path());
    let core = Core::new(
        Home::open(root.join(".arco"), root.clone()).unwrap(),
        Registry::default(),
    );
    let body = "let value = 123;\n".repeat(4096);
    std::fs::write(root.join("file.rs"), &body).unwrap();
    let read = async |params: Value| {
        let params = serde_json::from_value(params).unwrap();
        json!(core.read_workspace_file(params).await.unwrap())
    };
    let legacy = json!({"cwd":root,"path":"file.rs"});
    let first = read(legacy.clone()).await;
    assert_eq!(first["content"]["text"], body);
    assert!(first["review"].get("textOmitted").is_none());
    let snapshot = first["review"]["snapshot"].as_str().unwrap();
    core.home
        .save_review_note(
            &review_key("source", &root, "file.rs"),
            ReviewNote {
                id: "01".repeat(16),
                path: "file.rs".into(),
                snapshot: snapshot.into(),
                side: ReviewSide::Source,
                start_line: 1,
                end_line: 1,
                text: "new note".into(),
            },
        )
        .unwrap();
    let mut expected = read(legacy.clone()).await;
    assert_eq!(expected["review"]["notes"][0]["text"], "new note");
    assert_eq!(expected["content"], first["content"]);
    expected["content"]["text"] = json!("");
    expected["review"]["textOmitted"] = json!(true);
    let mut request = legacy;
    request["knownSnapshot"] = json!(snapshot);
    assert_eq!(read(request.clone()).await, expected);
    // The paired desktop sets edge even for source files.
    request["edge"] = json!(4096);
    let confirmed = read(request).await;
    assert_eq!(confirmed, expected);
    assert!(serde_json::to_vec(&confirmed).unwrap().len() < body.len() / 8);
}

#[tokio::test]
#[cfg(unix)]
async fn source_review_rejects_a_retargeted_link_with_identical_text() {
    let temp = tempfile::tempdir().unwrap();
    let root = files::normalize(temp.path());
    let core = Core::new(
        Home::open(root.join(".arco"), root.clone()).unwrap(),
        Registry::default(),
    );
    for name in ["a.rs", "b.rs"] {
        std::fs::write(root.join(name), "same\n").unwrap();
    }
    let link = root.join("link.rs");
    std::os::unix::fs::symlink("a.rs", &link).unwrap();
    let read = || serde_json::from_value(json!({"cwd":root,"path":"link.rs"})).unwrap();
    let old = core.read_workspace_file(read()).await.unwrap();
    let mut params: ReviewSaveParams = serde_json::from_value(json!({
        "cwd":root, "path":"link.rs", "resolvedPath":old.resolved_path,
        "id":"03".repeat(16), "side":"source","startLine":1, "endLine":1,
        "text":"check", "snapshot":old.review.unwrap().snapshot
    }))
    .unwrap();
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink("b.rs", &link).unwrap();
    let fresh = core.read_workspace_file(read()).await.unwrap();
    assert_eq!(fresh.review.unwrap().snapshot, params.snapshot);
    assert!(core.save_review(None, params.clone()).await.is_err());
    assert!(
        core.read_workspace_file(read())
            .await
            .unwrap()
            .review
            .unwrap()
            .notes
            .is_empty()
    );
    params.resolved_path = Some(fresh.resolved_path);
    assert_eq!(core.save_review(None, params).await.unwrap().path, "b.rs");
}

#[tokio::test]
async fn source_notes_share_workspace_identity_across_absolute_and_relative_opens() {
    let temp = tempfile::tempdir().unwrap();
    let root = files::normalize(temp.path());
    let workspace = root.join("workspace");
    let other = root.join("other");
    let relative = "sub/café.md";
    for path in [&workspace, &other] {
        std::fs::create_dir_all(path.join("sub")).unwrap();
        std::fs::write(path.join(relative), "# Café\r\nSecond").unwrap();
    }
    let home_path = root.join(".arco");
    let workspace_path = workspace.to_string_lossy().into_owned();
    let absolute = workspace.join(relative).to_string_lossy().into_owned();
    let params = |cwd: &str, path: &str| WorkspaceFileParams {
        cwd: cwd.into(),
        path: path.into(),
        edge: None,
        known_snapshot: None,
    };
    let core = Core::new(
        Home::open(home_path.clone(), root.clone()).unwrap(),
        Registry::default(),
    );
    core.add_project(ProjectAddParams {
        path: workspace_path.clone(),
        create: None,
    })
    .unwrap();
    let snapshot = core
        .read_workspace_file(params(&workspace_path, relative))
        .await
        .unwrap()
        .review
        .unwrap()
        .snapshot;
    verify_legacy_notes(&workspace, &core, snapshot, &absolute, relative).await;
    drop(core);
    let core = Core::new(Home::open(home_path, root).unwrap(), Registry::default());
    for request in [params(&workspace_path, relative), params("", &absolute)] {
        let review = core
            .read_workspace_file(request)
            .await
            .unwrap()
            .review
            .unwrap();
        assert_eq!(review.last_line, 2);
        assert_eq!(review.notes.len(), 2);
        assert!(review.notes.iter().all(|note| note.path == relative));
    }
    let other = core
        .read_workspace_file(params(&other.to_string_lossy(), relative))
        .await
        .unwrap();
    assert!(other.review.unwrap().notes.is_empty());
}

async fn verify_legacy_notes(
    workspace: &std::path::Path,
    core: &Arc<Core>,
    snapshot: String,
    absolute: &str,
    relative: &str,
) {
    let legacy = review_key("source", &workspace.join("sub"), "café.md");
    core.home
        .save_review_note(
            &legacy,
            ReviewNote {
                id: "01".repeat(16),
                snapshot: snapshot.clone(),
                side: ReviewSide::Source,
                path: "café.md".into(),
                start_line: 1,
                end_line: 1,
                text: "legacy".into(),
            },
        )
        .unwrap();
    let save = ReviewSaveParams {
        cwd: String::new(),
        path: absolute.to_owned(),
        resolved_path: None,
        old_path: None,
        id: "02".repeat(16),
        snapshot,
        side: ReviewSide::Source,
        start_line: 2,
        end_line: 2,
        context_line: None,
        text: "absolute".into(),
        commit: None,
    };
    assert_eq!(core.save_review(None, save).await.unwrap().path, relative);
}

#[tokio::test]
async fn links_outside_the_workspace_open_where_they_point() {
    let temp = tempfile::tempdir().unwrap();
    let root = files::normalize(temp.path());
    let workspace = root.join("workspace");
    let reports = root.join("reports");
    for dir in [&workspace, &reports] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(workspace.join("main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(reports.join("index.html"), "<p>248 B</p>\n").unwrap();
    let home_path = root.join(".arco");
    let core = Core::new(
        Home::open(home_path.clone(), root.clone()).unwrap(),
        Registry::default(),
    );
    let workspace_path = workspace.to_string_lossy().into_owned();
    core.add_project(ProjectAddParams {
        path: workspace_path.clone(),
        create: None,
    })
    .unwrap();
    let params = |cwd: &str, path: &Path| WorkspaceFileParams {
        cwd: cwd.into(),
        path: path.to_string_lossy().into_owned(),
        edge: None,
        known_snapshot: None,
    };

    // A link the agent wrote opens where it points, from the thread's workspace or from none.
    let report = reports.join("index.html");
    for cwd in [workspace_path.as_str(), ""] {
        let file = core
            .read_workspace_file(params(cwd, &report))
            .await
            .unwrap();
        assert_eq!(file.resolved_path, report.to_string_lossy(), "{cwd:?}");
        assert_eq!(file.review.unwrap().last_line, 1);
    }
    // Arco's own state opens like any other file.
    let state = home_path.join("probe.json");
    std::fs::write(&state, "{}").unwrap();
    assert!(core.read_workspace_file(params("", &state)).await.is_ok());
}

#[tokio::test]
async fn the_sizes_of_pictures_follow_the_same_rules_as_reading_them() {
    let temp = tempfile::tempdir().unwrap();
    let root = files::normalize(temp.path());
    let (project, other) = (root.join("project"), root.join("other"));
    for folder in [&project, &other] {
        std::fs::create_dir(folder).unwrap();
        image::RgbImage::new(120, 80)
            .save(folder.join("a.png"))
            .unwrap();
    }
    std::fs::write(project.join("b.png"), "no picture").unwrap();
    let home_path = root.join(".arco");
    let core = Core::new(
        Home::open(home_path.clone(), root.clone()).unwrap(),
        Registry::default(),
    );
    image::RgbImage::new(9, 9)
        .save(home_path.join("own.png"))
        .unwrap();
    core.add_project(ProjectAddParams {
        path: project.to_string_lossy().into_owned(),
        create: None,
    })
    .unwrap();
    let sizes = async |cwd: &Path, paths: &[&Path], copies: bool| {
        let params = WorkspaceImageSizesParams {
            cwd: cwd.to_string_lossy().into_owned(),
            paths: paths
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
        };
        core.image_sizes(params, copies)
            .await
            .map(|result| result.sizes)
    };
    let shown = Some((120, 80));
    let (relative, absolute) = (Path::new("a.png"), other.join("a.png"));
    let own = home_path.join("own.png");
    let asked = [
        relative,
        &absolute,
        Path::new("b.png"),
        Path::new("gone.png"),
        &own,
    ];
    for copies in [false, true] {
        let known = sizes(&project, &asked, copies).await.unwrap();
        assert_eq!(known, [shown, shown, None, None, Some((9, 9))]);
        // A folder needs no project around it.
        let outside = sizes(&other, &[relative, &absolute], copies).await;
        assert_eq!(outside.unwrap(), [shown, shown]);
    }
    let network = Path::new("//elsewhere/share/a.png");
    assert_eq!(sizes(&project, &[network], true).await.unwrap(), [None]);
    assert!(sizes(&project, &[relative; 65], false).await.is_err());
}

#[tokio::test]
async fn page_assets_load_from_the_folder_of_their_page() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    let temp = tempfile::tempdir().unwrap();
    let root = files::normalize(temp.path());
    let page = root.join("report");
    std::fs::create_dir_all(page.join("assets")).unwrap();
    std::fs::write(page.join("index.html"), "<p>report</p>").unwrap();
    std::fs::write(page.join("assets/app.js"), "app()").unwrap();
    let home_path = root.join(".arco");
    let core = Core::new(
        Home::open(home_path.clone(), root.clone()).unwrap(),
        Registry::default(),
    );
    let params = |folder: &Path, path: &str, offset| WorkspaceAssetParams {
        root: folder.to_string_lossy().into_owned(),
        path: path.into(),
        offset,
    };

    // The page need not be in a known project, and the offset starts at the first byte.
    assert_eq!(
        core.read_workspace_asset(params(&page, "assets/app.js", None))
            .await
            .unwrap(),
        WorkspaceAssetResult {
            mime_type: "text/javascript; charset=utf-8".into(),
            base64: STANDARD.encode("app()"),
            size_bytes: 5,
        }
    );
    let rest = core
        .read_workspace_asset(params(&page, "assets/app.js", Some(3)))
        .await
        .unwrap();
    assert_eq!((rest.base64, rest.size_bytes), (STANDARD.encode("()"), 5));
    // Arco's own state stays out of reach of the page's scripts, which get the bytes.
    std::fs::write(home_path.join("probe.json"), "{}").unwrap();
    assert_eq!(
        core.read_workspace_asset(params(&home_path, "probe.json", None))
            .await
            .unwrap_err()
            .code,
        ErrorCode::Unauthorized
    );
    for (folder, path) in [
        (Path::new("report"), "index.html"),
        (page.as_path(), "../report/index.html"),
        (page.as_path(), "missing.html"),
        (page.as_path(), ".hidden.html"),
        (page.as_path(), "assets/app.rs"),
    ] {
        assert_eq!(
            core.read_workspace_asset(params(folder, path, None))
                .await
                .unwrap_err()
                .code,
            ErrorCode::BadRequest,
            "{folder:?} {path}"
        );
    }
}
