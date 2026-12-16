use super::*;
use arco_proto::rpc::ErrorCode;

fn git(cwd: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(cwd)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.autocrlf=false",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A repository at `<temp>/<name>` on branch `main` whose commits carry the given dates.
fn dated_repo(parent: &Path, name: &str) -> (PathBuf, impl Fn(&[&str], i64) -> String) {
    let root = parent.join(name);
    fs::create_dir(&root).unwrap();
    let root = files::normalize(&root);
    let cwd = root.clone();
    let git = move |args: &[&str], date: i64| {
        let date = format!("@{date} +0000");
        let output = Command::new("git")
            .current_dir(&cwd)
            .args(["-c", "core.fsmonitor=false", "-c", "core.autocrlf=false"])
            .args(["-c", "commit.gpgsign=false", "-c", "user.name=Arco Test"])
            .args(["-c", "user.email=arco-test@example.invalid"])
            .args(args)
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"], 0);
    git(&["symbolic-ref", "HEAD", "refs/heads/main"], 0);
    (root, git)
}

#[path = "tests/changes.rs"]
mod changes;
#[path = "tests/previews.rs"]
mod previews;
#[path = "tests/reviews.rs"]
mod reviews;
#[path = "tests/worktrees.rs"]
mod worktrees;
