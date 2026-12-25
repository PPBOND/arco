//! The pull request of a branch, asked of the forge's own command. The command has the sign-in.
//! Neither what it prints as an error nor credentials reach a client.
use arco_proto::rpc::{Forge, MergeState, PullRequest, PullRequestFailure};
use serde_json::Value;
use std::{path::PathBuf, process::Stdio, time::Duration};

type Found = Result<Option<PullRequest>, PullRequestFailure>;

pub(super) fn executable(forge: &Forge) -> Option<PathBuf> {
    let name = format!("{}{}", forge.cli(), std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|p| p.is_absolute())
        .map(|p| p.join(&name))
        .find(|p| p.is_file())
}

/// Runs only when the user asks for it.
pub(super) async fn lookup(forge: &Forge, branch: &str) -> Found {
    use PullRequestFailure::{Failed, Missing};
    let wanted = forge.clone();
    let program = tokio::task::spawn_blocking(move || executable(&wanted))
        .await
        .map_err(|_| Failed)?
        .ok_or(Missing)?;
    let mut cmd = tokio::process::Command::new(program);
    cmd.stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GLAB_SEND_TELEMETRY", "false")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1");
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    read_release(forge, cmd, branch).await
}

async fn read_release(forge: &Forge, mut cmd: tokio::process::Command, branch: &str) -> Found {
    use PullRequestFailure::{Failed, Timeout};

    match forge {
        Forge::GitHub(path) => {
            cmd.args([
                "pr",
                "list",
                "--repo",
                &format!("github.com/{path}"),
                "--state",
                "all",
                "--limit",
                "10",
                &format!("--head={branch}"),
                "--json",
                "number,title,state,mergeable,isDraft,headRefName,isCrossRepository",
            ]);
        }
        Forge::GitLab(path) => {
            let mut url =
                reqwest::Url::parse("https://gitlab.com/projects/").map_err(|_| Failed)?;
            url.path_segments_mut()
                .map_err(|_| Failed)?
                .pop_if_empty()
                .push(path)
                .push("merge_requests");
            url.query_pairs_mut()
                .append_pair("source_branch", branch)
                .append_pair("per_page", "10");
            cmd.args([
                "api",
                "--hostname",
                "gitlab.com",
                &url.as_str()["https://gitlab.com/".len()..],
            ]);
        }
    }
    let mut child = cmd.spawn().map_err(|_| Failed)?;
    let stdout = child.stdout.take().ok_or(Failed)?;
    let (status, body) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::try_join!(
            child.wait(),
            super::super::capture_async(stdout, 512 * 1024)
        )
    })
    .await
    .map_err(|_| Timeout)?
    .map_err(|_| Failed)?;
    if !status.success() || body.truncated {
        return Err(Failed);
    }
    parse(forge, branch, &body.data)
}

fn parse(forge: &Forge, branch: &str, bytes: &[u8]) -> Found {
    use PullRequestFailure::Failed;
    let rows: Vec<Value> = serde_json::from_slice(bytes).map_err(|_| Failed)?;
    let mut recent = None;
    for row in &rows {
        let (id, conflict, ready) = match forge {
            Forge::GitHub(_) => {
                if row["headRefName"] != branch || row["isCrossRepository"] == true {
                    continue;
                }
                (
                    "number",
                    row["mergeable"] == "CONFLICTING",
                    row["mergeable"] == "MERGEABLE",
                )
            }
            Forge::GitLab(_) => {
                if row["source_branch"] != branch
                    || row["source_project_id"] != row["target_project_id"]
                {
                    continue;
                }
                (
                    "iid",
                    row["has_conflicts"] == true || row["detailed_merge_status"] == "conflict",
                    row["detailed_merge_status"] == "mergeable",
                )
            }
        };
        let merge = match row["state"].as_str() {
            Some("merged" | "MERGED") => MergeState::Merged,
            Some("closed" | "CLOSED") => MergeState::Closed,
            Some("opened" | "OPEN") if conflict => MergeState::Conflict,
            Some("opened" | "OPEN") if row["draft"] == true || row["isDraft"] == true => {
                MergeState::Draft
            }
            Some("opened" | "OPEN") if ready => MergeState::Ready,
            Some("opened" | "OPEN") => MergeState::Open,
            _ => return Err(Failed),
        };
        let request = PullRequest {
            number: row[id].as_u64().ok_or(Failed)?,
            title: row["title"]
                .as_str()
                .ok_or(Failed)?
                .chars()
                .take(256)
                .collect(),
            merge,
        };
        if !matches!(merge, MergeState::Closed | MergeState::Merged) {
            return Ok(Some(request));
        }
        recent.get_or_insert(request);
    }
    Ok(recent)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn match_only_same_repo_and_branch_prefer_open() {
        let gh = Forge::GitHub("a/b".into());
        let data=br#"[{"headRefName":"dev","isCrossRepository":true},{"headRefName":"dev","number":1,"title":"done","state":"MERGED"},{"headRefName":"dev","number":2,"title":"fix","state":"OPEN","mergeable":"CONFLICTING"}]"#;
        let pr = parse(&gh, "dev", data).unwrap().unwrap();
        assert_eq!(pr.merge, MergeState::Conflict);
        assert_eq!(gh.page(Some(pr.number)), "https://github.com/a/b/pull/2");
        assert!(parse(&gh, "other", data).unwrap().is_none());
        let gl = Forge::GitLab("group/team/repo".into());
        let merged = br#"[{"iid":8,"title":"test","source_branch":"dev","state":"merged"}]"#;
        let mr = parse(&gl, "dev", merged).unwrap().unwrap();
        assert_eq!(mr.merge, MergeState::Merged);
        assert_eq!(
            gl.page(Some(mr.number)),
            "https://gitlab.com/group/team/repo/-/merge_requests/8"
        );
        assert!(parse(&gl, "dev", b"error").is_err());
    }
}
