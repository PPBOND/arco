//! Signing in to an MCP server that wants an account. The agent's own program does it and keeps
//! what it gets, so Arco sees neither a token nor a password.
use super::*;
use arco_agent_api::{
    WireLog,
    process::{self, Output, Process, SpawnSpec, Stdout},
};
use arco_proto::rpc::{McpAccountResult as Report, McpAccountState as State, Settings};
use std::{path::PathBuf, sync::Arc, time::Duration};

const ANSWER: Duration = Duration::from_secs(20);
/// How long the user may take in the browser.
const PATIENCE: Duration = Duration::from_secs(10 * 60);
const PAUSE: Duration = Duration::from_millis(700);

type Outcome<T> = Result<T, String>;

/// An agent, and the server that it should be signed in to.
#[derive(Clone)]
pub(crate) struct Access {
    spec: SpawnSpec,
    claude: bool,
    server: McpServer,
}

impl Access {
    /// `program` is the one Arco found for the agent.
    pub(crate) fn new(
        settings: &Settings,
        agent: &str,
        program: PathBuf,
        server: &McpServer,
    ) -> Self {
        let mut spec = crate::registry::own_command(settings, agent, program);
        // Not a project, so that nothing in a folder of the user has a say.
        spec.cwd = Some(std::env::temp_dir());
        Self {
            spec,
            claude: crate::history::is_claude(agent),
            server: McpServer {
                enabled: true,
                ..server.clone()
            },
        }
    }

    pub(crate) async fn report(&self) -> Outcome<Report> {
        if self.claude {
            let mut claude = Claude::start(self).await?;
            return claude.report(&self.server.name).await;
        }
        let output = self.codex(&["list", "--json"]).await?;
        let list: Value = serde_json::from_str(&output.stdout).map_err(|_| failure(&output))?;
        Ok(Report {
            state: codex_state(&list, &self.server.name),
            tools: Vec::new(),
        })
    }

    /// `opened` gets the page to sign in on, and whether it still has to be opened.
    pub(crate) async fn sign_in(&self, opened: impl Fn(&str, bool)) -> Outcome<()> {
        let signed_in = async {
            if self.claude {
                self.sign_in_to_claude(opened).await
            } else {
                self.sign_in_to_codex(opened).await
            }
        };
        tokio::time::timeout(PATIENCE, signed_in)
            .await
            .map_err(|_| "The sign-in took too long".to_owned())?
    }

    pub(crate) async fn sign_out(&self) -> Outcome<()> {
        if self.claude {
            let mut claude = Claude::start(self).await?;
            let name = &self.server.name;
            let request = json!({"subtype": "mcp_clear_auth", "serverName": name});
            return claude.ask(request).await.map(drop);
        }
        let output = self.codex(&["logout", &self.server.name]).await?;
        if output.status.success() {
            Ok(())
        } else {
            Err(failure(&output))
        }
    }

    fn codex_command(&self, args: &[&str]) -> SpawnSpec {
        let mut spec = self.spec.clone();
        let server = std::slice::from_ref(&self.server);
        let server = launch_args(server, false, &Given::default());
        spec.args.extend(server.into_iter().map(Into::into));
        spec.args.push("mcp".into());
        spec.args.extend(args.iter().map(Into::into));
        spec
    }

    async fn codex(&self, args: &[&str]) -> Outcome<Output> {
        process::run(self.codex_command(args), ANSWER)
            .await
            .map_err(|error| error.to_string())
    }

    /// Codex opens the page itself, says which one it is and waits until the user comes back.
    async fn sign_in_to_codex(&self, opened: impl Fn(&str, bool)) -> Outcome<()> {
        let spec = self.codex_command(&["login", &self.server.name]);
        let log = Arc::new(WireLog::new(64 * 1024));
        let (process, mut lines) = Process::start(spec, log)
            .await
            .map_err(|error| error.to_string())?;
        let mut last = String::new();
        while let Some(line) = lines.recv().await {
            let line = line.map_err(|error| error.to_string())?;
            let line = line.trim();
            if line.starts_with("https://") || line.starts_with("http://") {
                opened(line, false);
            } else if !line.is_empty() {
                line.clone_into(&mut last);
            }
        }
        let status = process.wait().await.map_err(|error| error.to_string())?;
        if status.success() {
            return Ok(());
        }
        let errors = process.stderr_text().await;
        Err(last_words(&errors).unwrap_or(last))
    }

    async fn sign_in_to_claude(&self, opened: impl Fn(&str, bool)) -> Outcome<()> {
        let mut claude = Claude::start(self).await?;
        let name = &self.server.name;
        if claude.report(name).await?.state == State::SignedIn {
            return Ok(());
        }
        let request = json!({"subtype": "mcp_authenticate", "serverName": name});
        let answer = claude.ask(request).await?;
        if let Some(page) = answer["authUrl"].as_str() {
            opened(page, true);
        }
        loop {
            if matches!(
                claude.report(name).await?.state,
                State::SignedIn | State::Open
            ) {
                return Ok(());
            }
            tokio::time::sleep(PAUSE).await;
        }
    }
}

fn codex_state(list: &Value, name: &str) -> State {
    let servers = list.as_array().into_iter().flatten();
    let server = servers.into_iter().find(|server| server["name"] == name);
    match server.and_then(|server| server["auth_status"].as_str()) {
        Some("not_logged_in") => State::SignedOut,
        Some("o_auth" | "oauth" | "bearer_token") => State::SignedIn,
        Some("unsupported") => State::Open,
        _ => State::Unknown,
    }
}

fn claude_report(status: &Value, name: &str) -> Option<Report> {
    let servers = status["mcpServers"].as_array().into_iter().flatten();
    let server = servers.into_iter().find(|server| server["name"] == name)?;
    let tools = server["tools"].as_array().into_iter().flatten();
    let state = match server["status"].as_str()? {
        "connected" => State::SignedIn,
        "needs-auth" => State::SignedOut,
        "pending" => return None,
        _ => State::Unknown,
    };
    Some(Report {
        state,
        tools: tools
            .filter_map(|tool| Some(tool["name"].as_str()?.to_owned()))
            .take(512)
            .collect(),
    })
}

fn last_words(text: &str) -> Option<String> {
    let line = text.lines().rfind(|line| !line.trim().is_empty())?.trim();
    let line = line.strip_prefix("Error: ").unwrap_or(line);
    Some(line.chars().take(300).collect())
}

fn failure(output: &Output) -> String {
    let words = last_words(&output.stderr).or_else(|| last_words(&output.stdout));
    words.unwrap_or_else(|| "The agent's program gave no reason".into())
}

/// Claude Code without a conversation. It connects to the server and answers questions about it.
struct Claude {
    process: Process,
    lines: Stdout,
    asked: u32,
}

impl Claude {
    async fn start(access: &Access) -> Outcome<Self> {
        let mut spec = access.spec.clone();
        // The user's own servers and hooks have no part in this.
        let args = [
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--no-session-persistence",
            "--strict-mcp-config",
            "--setting-sources",
            "",
        ];
        spec.args.extend(args.map(Into::into));
        let server = std::slice::from_ref(&access.server);
        let server = launch_args(server, true, &Given::default());
        spec.args.extend(server.into_iter().map(Into::into));
        let log = Arc::new(WireLog::new(64 * 1024));
        let (process, lines) = Process::start(spec, log)
            .await
            .map_err(|error| error.to_string())?;
        let mut claude = Self {
            process,
            lines,
            asked: 0,
        };
        claude.ask(json!({"subtype": "initialize"})).await?;
        Ok(claude)
    }

    async fn ask(&mut self, request: Value) -> Outcome<Value> {
        self.asked += 1;
        let id = format!("arco-{}", self.asked);
        let line = json!({"type": "control_request", "request_id": id, "request": request});
        self.process
            .send_line(line.to_string())
            .await
            .map_err(|error| error.to_string())?;
        let answer = async {
            while let Some(line) = self.lines.recv().await {
                let Ok(line) = line else { continue };
                let line: Value = serde_json::from_str(&line).unwrap_or_default();
                let answer = &line["response"];
                if line["type"] != "control_response" || answer["request_id"] != id.as_str() {
                    continue;
                }
                return if answer["subtype"] == "success" {
                    Ok(answer["response"].clone())
                } else {
                    let error = answer["error"].as_str();
                    Err(error.unwrap_or("Claude Code refused").to_owned())
                };
            }
            Err("Claude Code closed".to_owned())
        };
        let answer = tokio::time::timeout(ANSWER, answer).await;
        answer.unwrap_or_else(|_| Err("Claude Code did not answer".into()))
    }

    /// Waits until Claude Code has tried the server.
    async fn report(&mut self, name: &str) -> Outcome<Report> {
        for _ in 0..30 {
            let status = self.ask(json!({"subtype": "mcp_status"})).await?;
            if let Some(report) = claude_report(&status, name) {
                return Ok(report);
            }
            tokio::time::sleep(PAUSE).await;
        }
        Ok(Report::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_agents_say_whether_they_are_signed_in() {
        let list = json!([
            {"name": "linear", "auth_status": "not_logged_in"},
            {"name": "notion", "auth_status": "o_auth"},
            {"name": "docs", "auth_status": "unsupported"},
        ]);
        assert_eq!(codex_state(&list, "linear"), State::SignedOut);
        assert_eq!(codex_state(&list, "notion"), State::SignedIn);
        assert_eq!(codex_state(&list, "docs"), State::Open);
        assert_eq!(codex_state(&list, "other"), State::Unknown);
        let status = json!({"mcpServers": [
            {"name": "linear", "status": "needs-auth"},
            {"name": "docs", "status": "connected", "tools": [{"name": "search"}]},
            {"name": "slow", "status": "pending"},
        ]});
        let report = |name| claude_report(&status, name);
        assert_eq!(report("linear").unwrap().state, State::SignedOut);
        assert_eq!(report("docs").unwrap().tools, ["search"]);
        assert_eq!(report("slow"), None);
    }

    #[test]
    fn a_failure_is_told_in_the_last_words_of_the_program() {
        let words = "WARNING: something\nError: No OAuth metadata\n\n";
        assert_eq!(last_words(words).as_deref(), Some("No OAuth metadata"));
        assert_eq!(last_words("\n"), None);
    }

    /// Only the page is asked for, and nobody signs in.
    #[tokio::test]
    #[ignore = "starts the installed Codex and Claude Code in a folder of their own"]
    async fn the_installed_agents_name_the_page_to_sign_in_on() {
        let place = tempfile::tempdir().unwrap();
        let server = McpServer {
            name: "linear".into(),
            url: "https://mcp.linear.app/mcp".into(),
            ..McpServer::default()
        };
        for (agent, variable) in [("codex", "CODEX_HOME"), ("claude", "CLAUDE_CONFIG_DIR")] {
            let Some(program) = std::env::var_os(format!("ARCO_{}", agent.to_uppercase())) else {
                continue;
            };
            let folder = place.path().join(agent);
            std::fs::create_dir_all(&folder).unwrap();
            let mut settings = Settings::default();
            let own = settings.agents.entry(agent.into()).or_default();
            let folder = folder.to_string_lossy().into_owned();
            own.env.insert(variable.into(), folder);
            let access = Access::new(&settings, agent, program.into(), &server);
            assert_eq!(access.report().await.unwrap().state, State::SignedOut);
            let (page, pages) = tokio::sync::watch::channel(String::new());
            let mut pages = pages.clone();
            let shown = pages.wait_for(|page| !page.is_empty());
            let sign_in = access.sign_in(|url, _| drop(page.send(url.into())));
            let url = tokio::select! {
                url = shown => url.unwrap().clone(),
                ended = sign_in => panic!("{agent}: {ended:?}"),
            };
            println!("{agent}: {}", url.split('?').next().unwrap());
            assert!(url.starts_with("https://mcp.linear.app/authorize"));
        }
    }
}
