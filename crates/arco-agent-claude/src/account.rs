//! The sign-in, run by Claude Code itself: `claude auth login`, `logout` and `status`. The tokens
//! stay in its own store.
use super::*;
use arco_agent_api::{
    SignIn, SignInPrompt, WireLog,
    process::{self, Process},
};
use arco_proto::AuthMethod;
use tokio::sync::mpsc;

/// The commands and what they are for.
const METHODS: [(&str, &str, &str); 2] = [
    (
        "claudeai",
        "Sign in with a Claude subscription",
        "Pro, Max, Team or Enterprise",
    ),
    (
        "console",
        "Sign in with the Anthropic Console",
        "Billed by API usage",
    ),
];
/// How long the program may take to name its sign-in page.
const PAGE: Duration = Duration::from_secs(30);
const ANSWER: Duration = Duration::from_secs(30);

pub(super) fn methods() -> Vec<AuthMethod> {
    METHODS
        .into_iter()
        .map(|(id, name, description)| AuthMethod {
            id: id.into(),
            name: name.into(),
            description: Some(description.into()),
            ..AuthMethod::default()
        })
        .collect()
}

/// What a line says after the program's prompt, which has no line end of its own.
fn message(line: &str) -> &str {
    line.rsplit_once("> ").map_or(line, |(_, rest)| rest).trim()
}

fn page(line: &str) -> Option<&str> {
    let line = line.trim();
    (line.starts_with("https://") && !line.contains(char::is_whitespace)).then_some(line)
}

impl ClaudeAgent {
    /// An `auth` command for this agent's folder. The launch settings are for conversations.
    fn auth(&self, args: &[&str]) -> Result<SpawnSpec> {
        let launch = self.spawn_spec()?;
        let mut spec = SpawnSpec::new(&launch.program);
        spec.env.clone_from(&launch.env);
        spec.args = std::iter::once(&"auth")
            .chain(args)
            .map(Into::into)
            .collect();
        spec.cwd = Some(env::temp_dir());
        Ok(spec)
    }

    pub(super) async fn sign_in(&self, method: &str) -> Result<SignIn> {
        if !METHODS.iter().any(|(id, ..)| *id == method) {
            return Err(bad_request("Unsupported Claude sign-in method"));
        }
        let spec = self.auth(&["login", &format!("--{method}")])?;
        // The page address holds a one-time secret, so nothing of this is logged.
        let started = Process::start(spec, Arc::new(WireLog::new(0))).await;
        let (process, mut output) = started.map_err(io_error)?;
        let mut said = String::new();
        let looking = async {
            while let Some(Ok(line)) = output.recv().await {
                if let Some(page) = page(&line) {
                    return Some(page.to_owned());
                }
                if !message(&line).is_empty() {
                    said = message(&line).to_owned();
                }
            }
            None
        };
        let url = match tokio::time::timeout(PAGE, looking).await {
            Ok(Some(url)) => url,
            Ok(None) => return Err(refused(&said)),
            Err(_) => return Err(refused("Claude Code did not name a sign-in page")),
        };
        let prompt = SignInPrompt {
            message: Some("Finish signing in to Claude in your browser".into()),
            url: Some(url),
            opened: true,
            ..SignInPrompt::default()
        };
        let (replies, mut codes) = mpsc::unbounded_channel::<String>();
        let end = async move {
            let mut last = String::new();
            let mut taking = true;
            loop {
                tokio::select! {
                    code = codes.recv(), if taking => match code {
                        Some(code) => process.send_line(code).await.map_err(io_error)?,
                        None => taking = false,
                    },
                    line = output.recv() => {
                        let Some(Ok(line)) = line else { break };
                        if !message(&line).is_empty() {
                            last = message(&line).to_owned();
                        }
                    }
                }
            }
            let status = process.wait().await.map_err(io_error)?;
            if status.success() {
                Ok(())
            } else {
                Err(refused(&last))
            }
        };
        Ok(SignIn::waiting(prompt, end).taking_code(replies))
    }

    pub(super) async fn log_out(&self) -> Result<()> {
        let spec = self.auth(&["logout"])?;
        let output = process::run(spec, ANSWER).await.map_err(io_error)?;
        if output.status.success() {
            return Ok(());
        }
        let said = [output.stderr, output.stdout];
        let said = said.iter().flat_map(|text| text.lines());
        let last = said.map(str::trim).rfind(|line| !line.is_empty());
        let last = last.unwrap_or("Claude Code did not sign out");
        Err(AgentError::new(ErrorCode::Internal, last))
    }

    /// Whether Claude Code has a sign-in. `None` when this version cannot tell.
    pub(super) async fn signed_in(&self) -> Option<bool> {
        let spec = self.auth(&["status", "--json"]).ok()?;
        let output = process::run(spec, ANSWER).await.ok()?;
        serde_json::from_str::<Value>(&output.stdout).ok()?["loggedIn"].as_bool()
    }
}

fn refused(said: &str) -> AgentError {
    let said = if said.is_empty() {
        "Claude Code did not complete the sign-in"
    } else {
        said
    };
    AgentError::new(ErrorCode::AuthRequired, said)
}

#[test]
fn the_page_and_the_refusal_are_found_in_what_the_program_prints() {
    assert_eq!(
        page("https://claude.ai/x?y\r"),
        Some("https://claude.ai/x?y")
    );
    assert_eq!(page("If the browser didn't open, visit:"), None);
    let line = "Paste code here if prompted > Couldn't log in: That code wasn't accepted.";
    assert_eq!(message(line), "Couldn't log in: That code wasn't accepted.");
}
