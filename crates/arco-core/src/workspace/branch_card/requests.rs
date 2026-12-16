use super::Forge;
use serde_json::Value;
use std::{path::PathBuf, process::Stdio, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Merge {
    Open,
    Draft,
    Ready,
    Conflict,
    Closed,
    Merged,
}
#[derive(Clone, Debug)]
pub struct Request {
    pub number: u64,
    pub title: String,
    pub merge: Merge,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestError {
    Missing,
    Timeout,
    Failed,
}

impl Forge {
    pub fn cli(&self) -> &'static str {
        match self {
            Self::GitHub(_) => "gh",
            Self::GitLab(_) => "glab",
        }
    }
    pub(super) fn executable(&self) -> Option<PathBuf> {
        let name = format!("{}{}", self.cli(), std::env::consts::EXE_SUFFIX);
        std::env::split_paths(&std::env::var_os("PATH")?)
            .filter(|p| p.is_absolute())
            .map(|p| p.join(&name))
            .find(|p| p.is_file())
    }
    pub fn page(&self, number: Option<u64>) -> String {
        let list = match self {
            Self::GitHub(path) => format!("https://github.com/{path}/pull"),
            Self::GitLab(path) => format!("https://gitlab.com/{path}/-/merge_requests"),
        };
        match number {
            Some(id) => format!("{list}/{id}"),
            None if matches!(self, Self::GitHub(_)) => format!("{list}s"),
            None => list,
        }
    }

    /// Only called by the explicit review lookup button. The installed CLI
    /// manages authentication. Neither its stderr nor credentials enter the UI.
    pub async fn lookup(&self, branch: &str) -> Result<Option<Request>, RequestError> {
        use RequestError::*;
        let forge = self.clone();
        let program = tokio::task::spawn_blocking(move || forge.executable())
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
        self.read_release(cmd, branch).await
    }

    async fn read_release(
        &self,
        mut cmd: tokio::process::Command,
        branch: &str,
    ) -> Result<Option<Request>, RequestError> {
        use RequestError::*;

        match self {
            Self::GitHub(path) => {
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
            Self::GitLab(path) => {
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
        self.parse(branch, &body.data)
    }

    fn parse(&self, branch: &str, bytes: &[u8]) -> Result<Option<Request>, RequestError> {
        let rows: Vec<Value> = serde_json::from_slice(bytes).map_err(|_| RequestError::Failed)?;
        let mut recent = None;
        for row in &rows {
            let (id, conflict, ready) = match self {
                Self::GitHub(_) => {
                    if row["headRefName"] != branch || row["isCrossRepository"] == true {
                        continue;
                    }
                    (
                        "number",
                        row["mergeable"] == "CONFLICTING",
                        row["mergeable"] == "MERGEABLE",
                    )
                }
                Self::GitLab(_) => {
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
                Some("merged" | "MERGED") => Merge::Merged,
                Some("closed" | "CLOSED") => Merge::Closed,
                Some("opened" | "OPEN") if conflict => Merge::Conflict,
                Some("opened" | "OPEN") if row["draft"] == true || row["isDraft"] == true => {
                    Merge::Draft
                }
                Some("opened" | "OPEN") if ready => Merge::Ready,
                Some("opened" | "OPEN") => Merge::Open,
                _ => return Err(RequestError::Failed),
            };
            let request = Request {
                number: row[id].as_u64().ok_or(RequestError::Failed)?,
                title: row["title"]
                    .as_str()
                    .ok_or(RequestError::Failed)?
                    .chars()
                    .take(256)
                    .collect(),
                merge,
            };
            if !matches!(merge, Merge::Closed | Merge::Merged) {
                return Ok(Some(request));
            }
            recent.get_or_insert(request);
        }
        Ok(recent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn match_only_same_repo_and_branch_prefer_open() {
        let gh = Forge::GitHub("a/b".into());
        let data=br#"[{"headRefName":"dev","isCrossRepository":true},{"headRefName":"dev","number":1,"title":"done","state":"MERGED"},{"headRefName":"dev","number":2,"title":"fix","state":"OPEN","mergeable":"CONFLICTING"}]"#;
        let pr = gh.parse("dev", data).unwrap().unwrap();
        assert_eq!(pr.merge, Merge::Conflict);
        assert_eq!(gh.page(Some(pr.number)), "https://github.com/a/b/pull/2");
        assert!(gh.parse("other", data).unwrap().is_none());
        let gl = Forge::GitLab("group/team/repo".into());
        let mr = gl
            .parse(
                "dev",
                br#"[{"iid":8,"title":"test","source_branch":"dev","state":"merged"}]"#,
            )
            .unwrap()
            .unwrap();
        assert_eq!(mr.merge, Merge::Merged);
        assert_eq!(
            gl.page(Some(mr.number)),
            "https://gitlab.com/group/team/repo/-/merge_requests/8"
        );
        assert!(gl.parse("dev", b"error").is_err());
    }
}
