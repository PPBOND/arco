//! MCP servers as a client manages them: what this computer has for them, whether one answers and
//! which account each agent has there.
use super::*;
use crate::mcp::{host, probe, sign_in::Access};
use tokio::sync::oneshot;

/// Checks start programs, so only a few run at a time.
const CHECKS: usize = 3;
/// Sign-ins whose end nobody asked for are forgotten beyond this many.
const SIGN_INS: usize = 16;

type Ended = Option<std::result::Result<McpAccountResult, String>>;

struct Running {
    /// Ends the sign-in when it is told to. A client that leaves does not.
    stop: oneshot::Sender<()>,
    ended: watch::Receiver<Ended>,
    /// Where the user signs in.
    page: Option<String>,
}

/// Sign-ins to MCP servers by their ID, which only the client that began one knows.
#[derive(Default)]
pub(crate) struct McpSignIns(std::sync::Mutex<HashMap<String, Running>>);

impl McpSignIns {
    /// The pages that users sign in on now.
    pub(super) fn pages(&self) -> Vec<String> {
        let running = self.0.lock().unwrap();
        let waiting = running
            .values()
            .filter(|sign_in| sign_in.ended.borrow().is_none());
        waiting.filter_map(|sign_in| sign_in.page.clone()).collect()
    }
}

static RUNNING_CHECKS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(CHECKS);

/// The user can finish in the browser after the client left, so a dropped sender says nothing.
async fn told_to_stop(stop: oneshot::Receiver<()>) {
    if stop.await.is_err() {
        std::future::pending::<()>().await;
    }
}

fn refused(words: String) -> AgentError {
    AgentError::new(ErrorCode::AuthRequired, words)
}

impl Core {
    pub(crate) async fn mcp_host(self: &Arc<Self>) -> Result<McpHostResult> {
        let settings = self.home.settings_snapshot();
        let mut agents: BTreeSet<String> = settings.agents.keys().cloned().collect();
        agents.extend(self.registry().all().map(|agent| agent.id().to_owned()));
        agents.retain(|id| crate::history::is_codex(id) || crate::history::is_claude(id));
        let home = self.home.user_home().to_owned();
        let agents = agents.into_iter().collect();
        tokio::task::spawn_blocking(move || host::describe(&settings, &home, agents))
            .await
            .map_err(internal)
    }

    pub(crate) async fn check_mcp(&self, params: McpCheckParams) -> Result<McpCheckResult> {
        let _turn = RUNNING_CHECKS.acquire().await.map_err(internal)?;
        // Whoever asks may name any program, and that one must not see the key of another.
        let kept = crate::mcp::is_kept(&self.home.settings_snapshot(), &params.server);
        let data = if kept {
            self.home.root()
        } else {
            Path::new("")
        };
        Ok(probe::check(&params.server, data).await)
    }

    async fn mcp_access(&self, params: McpAccountParams) -> Result<Access> {
        let McpAccountParams { agent_id, server } = params;
        crate::mcp::validate(std::slice::from_ref(&server))
            .map_err(|reason| bad_request(reason.message()))?;
        if !crate::history::is_codex(&agent_id) && !crate::history::is_claude(&agent_id) {
            return Err(bad_request("This agent takes no MCP servers from Arco"));
        }
        let agent = self.registry().get(&agent_id)?;
        let program = tokio::task::spawn_blocking(move || agent.snapshot()?.path)
            .await
            .map_err(internal)?
            .ok_or_else(|| {
                AgentError::new(ErrorCode::AgentUnavailable, "The agent is not installed")
            })?;
        let settings = self.home.settings_snapshot();
        Ok(Access::new(&settings, &agent_id, program.into(), &server))
    }

    pub(crate) async fn mcp_account(&self, params: McpAccountParams) -> Result<McpAccountResult> {
        let access = self.mcp_access(params).await?;
        access.report().await.map_err(refused)
    }

    pub(crate) async fn mcp_sign_out(&self, params: McpAccountParams) -> Result<McpAccountResult> {
        let access = self.mcp_access(params).await?;
        access.sign_out().await.map_err(refused)?;
        access.report().await.map_err(refused)
    }

    /// Begins a sign-in and answers with the page that the agent's program names for it.
    pub(crate) async fn mcp_sign_in(&self, params: McpAccountParams) -> Result<McpSignInResult> {
        let access = self.mcp_access(params).await?;
        let id = crate::home::secret(16)?;
        let (stop, stopped) = oneshot::channel();
        let (end, mut ended) = watch::channel(None);
        let (show, shown) = oneshot::channel();
        {
            let mut running = self.mcp_sign_ins.0.lock().unwrap();
            if running.len() >= SIGN_INS {
                running.retain(|_, sign_in| sign_in.ended.borrow().is_none());
            }
            let ended = ended.clone();
            let page = None;
            running.insert(id.clone(), Running { stop, ended, page });
        }
        tokio::spawn(async move {
            let show = std::sync::Mutex::new(Some(show));
            let page = |page: &str, open: bool| {
                if let Some(show) = show.lock().unwrap().take() {
                    let _ = show.send((page.to_owned(), !open));
                }
            };
            let work = async {
                access.sign_in(page).await?;
                access.report().await
            };
            let done = tokio::select! {
                done = work => done,
                () = told_to_stop(stopped) => Err("The sign-in was cancelled".into()),
            };
            end.send_replace(Some(done));
        });
        let shown = tokio::select! {
            shown = shown => shown.ok(),
            _ = ended.wait_for(Option::is_some) => None,
        };
        let (page, opened) = shown.map_or((None, false), |(page, opened)| (Some(page), opened));
        if let Some(sign_in) = self.mcp_sign_ins.0.lock().unwrap().get_mut(&id) {
            sign_in.page.clone_from(&page);
        }
        Ok(McpSignInResult { id, page, opened })
    }

    /// Waits for the end of a sign-in.
    pub(crate) async fn mcp_sign_in_end(&self, id: &str) -> Result<McpAccountResult> {
        let ended = {
            let running = self.mcp_sign_ins.0.lock().unwrap();
            running.get(id).map(|sign_in| sign_in.ended.clone())
        };
        let mut ended = ended.ok_or_else(|| bad_request("This sign-in is over"))?;
        let done = ended.wait_for(Option::is_some).await;
        let done = done.map_err(internal)?.clone();
        self.mcp_sign_ins.0.lock().unwrap().remove(id);
        done.unwrap_or_else(|| Err(String::new())).map_err(refused)
    }

    pub(crate) fn cancel_mcp_sign_in(&self, id: &str) {
        if let Some(sign_in) = self.mcp_sign_ins.0.lock().unwrap().remove(id) {
            let _ = sign_in.stop.send(());
        }
    }
}
