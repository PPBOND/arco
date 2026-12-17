use super::*;

pub(super) async fn repository_paths(cwd: &Path, remote: &mut Client) {
    let repo = cwd.join("repo");
    fs::create_dir(&repo).unwrap();
    fs::write(repo.join("tracked.txt"), "one\n").unwrap();
    for args in [
        &["init", "-q"][..],
        &["add", "."],
        &["commit", "-q", "-m", "add"],
    ] {
        let status = std::process::Command::new("git")
            .current_dir(&repo)
            .args([
                "-c",
                "user.name=Arco Test",
                "-c",
                "user.email=test@arco.invalid",
            ])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    }
    let blame = |path: &str| json!({"cwd": repo, "path": path, "startLine": 1, "endLine": 1});
    assert_eq!(
        remote
            .call("workspace.gitBlame", blame("tracked.txt"))
            .await["lineCount"],
        1
    );
    let refused = [".git/config", "../file.rs"];
    #[cfg(unix)]
    let refused = {
        std::os::unix::fs::symlink(".git", repo.join("meta")).unwrap();
        [refused.as_slice(), &["meta/config"]].concat()
    };
    for path in refused {
        assert_eq!(
            remote.request("workspace.gitBlame", blame(path)).await["error"]["code"],
            "bad_request",
            "{path}"
        );
    }
    fs::remove_dir_all(&repo).unwrap();
}

pub(super) async fn review_snapshots(
    cwd: &Path,
    file: &Value,
    remote: &mut Client,
    first: &mut Client,
) {
    let save = json!({"cwd": cwd, "path": "./file.rs", "side": "source", "startLine": 1, "endLine": 1,
        "snapshot": file["review"]["snapshot"], "id": "00000000000000000000000000000001", "text": "Check this line"});
    let note = remote.call("workspace.saveReview", save.clone()).await;
    assert_eq!(note["path"], "file.rs");
    assert_eq!(
        remote.call("workspace.saveReview", save.clone()).await,
        note
    );
    assert_eq!(
        first
            .call("workspace.readFile", json!({"cwd": cwd, "path": "file.rs"}))
            .await["review"]["notes"],
        json!([note])
    );
    let mut stale = save.clone();
    stale["snapshot"] = json!("old snapshot");
    assert_eq!(
        remote.request("workspace.saveReview", stale).await["error"]["code"],
        "bad_request"
    );
    let mut invalid_range = save;
    invalid_range["endLine"] = json!(2);
    assert_eq!(
        remote.request("workspace.saveReview", invalid_range).await["error"]["code"],
        "bad_request"
    );
    // An absolute path inside the workspace reads as its relative path does, notes included.
    let absolute = remote
        .call(
            "workspace.readFile",
            json!({"cwd": cwd, "path": cwd.join("file.rs")}),
        )
        .await;
    assert_eq!(
        (&absolute["path"], &absolute["resolvedPath"]),
        (&json!("file.rs"), &json!("file.rs"))
    );
    assert_eq!(absolute["review"]["notes"], json!([note]));
    assert_eq!(
        remote
            .call("workspace.worktrees", json!({"cwd": cwd}))
            .await,
        json!({"isRepo": false, "mainRoot": null, "worktrees": []})
    );
    assert_eq!(
        remote
            .call("agents.options", json!({"agentId": "fake", "cwd": cwd}))
            .await["needsSession"],
        false
    );
}
