//! Accounts of agents: signing in and out through each agent's own program, and agents that the
//! user adds with a folder of their own.
use super::*;
use crate::registry::accounts::{self, Harness};
use arco_agent_api::SignIn as Running;
use serde_json::json;
use tokio::sync::{mpsc, oneshot};

/// A sign-in that nobody finishes ends after this long.
const PATIENCE: Duration = Duration::from_secs(15 * 60);
const NAME_CHARS: usize = 40;
const CODE_CHARS: usize = 4096;

struct Entry {
    shown: SignIn,
    replies: Option<mpsc::UnboundedSender<String>>,
    /// Ends the wait. Gone once the sign-in failed and only its reason is left to show.
    stop: Option<oneshot::Sender<()>>,
    serial: u64,
}

/// Sign-ins under way, at most one for each agent.
#[derive(Default)]
pub(crate) struct SignIns(std::sync::Mutex<(BTreeMap<String, Entry>, u64)>);

impl SignIns {
    fn shown(&self) -> Vec<SignIn> {
        let state = self.0.lock().unwrap();
        state.0.values().map(|entry| entry.shown.clone()).collect()
    }

    /// The pages that users sign in on now.
    pub(super) fn pages(&self) -> Vec<String> {
        let state = self.0.lock().unwrap();
        let running = state.0.values().filter(|entry| entry.stop.is_some());
        running
            .filter_map(|entry| entry.shown.url.clone())
            .collect()
    }

    fn insert(&self, id: &str, mut entry: Entry) -> u64 {
        let mut state = self.0.lock().unwrap();
        state.1 += 1;
        entry.serial = state.1;
        // A replaced entry drops its `stop`, which ends that sign-in.
        state.0.insert(id.into(), entry);
        state.1
    }

    fn remove(&self, id: &str) -> bool {
        self.0.lock().unwrap().0.remove(id).is_some()
    }

    /// Ends the entry with this serial. A newer sign-in of the agent is left alone.
    fn finish(&self, id: &str, serial: u64, error: Option<String>) -> Option<Option<SignIn>> {
        let mut state = self.0.lock().unwrap();
        let entry = state.0.get_mut(id).filter(|entry| entry.serial == serial)?;
        let Some(error) = error else {
            state.0.remove(id);
            return Some(None);
        };
        entry.replies = None;
        entry.stop = None;
        entry.shown = SignIn {
            agent_id: entry.shown.agent_id.clone(),
            method_id: entry.shown.method_id.clone(),
            error: Some(error),
            ..SignIn::default()
        };
        Some(Some(entry.shown.clone()))
    }
}

impl Core {
    pub(crate) fn sign_ins(&self) -> Vec<SignIn> {
        self.sign_ins.shown()
    }

    fn publish_sign_in(&self, agent_id: &str, sign_in: Option<SignIn>) {
        self.publish(ServerEvent::SignInChanged {
            agent_id: agent_id.into(),
            sign_in,
        });
    }

    /// `elsewhere` says that the client is another device, which has to open even a page that the
    /// agent's program opened here.
    pub async fn authenticate(
        self: &Arc<Self>,
        params: AuthenticateParams,
        elsewhere: bool,
    ) -> Result<AuthenticateResult> {
        let AuthenticateParams {
            agent_id,
            method_id,
        } = params;
        self.check_agent_enabled(&agent_id)?;
        self.end_sign_in(&agent_id).await;
        let registry = self.registry();
        let agent = registry.get(&agent_id)?;
        // Held until the end, so that the program which waits for the page is not released.
        let lease = registry.enter(&agent_id, true).await?;
        let started = agent.authenticate(&method_id).await;
        let running = self.auth_result(&agent_id, started).await?;
        let mut answer = running.answer();
        if elsewhere {
            answer.url.clone_from(&running.prompt.url);
        }
        // Then another process than the one that serves the conversations has the new account.
        let apart = running.prompt.terminal;
        if running.is_finished() {
            drop(lease);
            self.leave_account(agent.as_ref(), apart).await;
            self.account_changed(&agent_id).await;
            return Ok(answer);
        }
        let shown = SignIn {
            agent_id: agent_id.clone(),
            method_id,
            url: running.prompt.url.clone(),
            code: running.prompt.code.clone(),
            takes_code: running.replies().is_some(),
            terminal: running.prompt.terminal,
            error: None,
        };
        let (stop, stopped) = oneshot::channel();
        let entry = Entry {
            shown: shown.clone(),
            replies: running.replies(),
            stop: Some(stop),
            serial: 0,
        };
        let serial = self.sign_ins.insert(&agent_id, entry);
        self.publish_sign_in(&agent_id, Some(shown));
        let core = self.clone();
        tokio::spawn(async move {
            let ended = Self::wait_for_sign_in(running, stopped).await;
            drop(lease);
            let Some(ended) = ended else { return };
            let signed_in = ended.is_ok();
            let error = ended.err().map(|error| error.message);
            if signed_in {
                core.leave_account(agent.as_ref(), apart).await;
                // The account is read first, so it is there when the sign-in goes.
                core.account_changed(&agent_id).await;
            }
            if let Some(shown) = core.sign_ins.finish(&agent_id, serial, error) {
                core.publish_sign_in(&agent_id, shown);
            }
        });
        Ok(answer)
    }

    /// `None` when the user gave up or started over.
    async fn wait_for_sign_in(
        running: Running,
        stopped: oneshot::Receiver<()>,
    ) -> Option<Result<()>> {
        tokio::select! {
            _ = stopped => None,
            ended = tokio::time::timeout(PATIENCE, running.wait()) => {
                Some(ended.unwrap_or_else(|_| Err(AgentError::new(
                    ErrorCode::AuthRequired,
                    "The sign-in was not finished in time",
                ))))
            }
        }
    }

    /// Ends a sign-in, or puts the reason of a failed one away.
    pub(crate) fn cancel_sign_in(&self, agent_id: &str) {
        if self.sign_ins.remove(agent_id) {
            self.publish_sign_in(agent_id, None);
        }
    }

    pub(crate) fn send_sign_in_code(&self, params: &SignInCodeParams) -> Result<()> {
        let code = params.code.trim();
        if code.is_empty() || code.len() > CODE_CHARS || code.contains(char::is_control) {
            return Err(bad_request("Paste the whole code from the sign-in page"));
        }
        let state = self.sign_ins.0.lock().unwrap();
        let replies = state
            .0
            .get(&params.agent_id)
            .and_then(|entry| entry.replies.as_ref())
            .ok_or_else(|| bad_request("No sign-in is waiting for a code"))?;
        replies
            .send(code.to_owned())
            .map_err(|_| bad_request("The sign-in is already over"))
    }

    pub(crate) async fn sign_out(
        self: &Arc<Self>,
        params: SignOutParams,
    ) -> Result<AuthenticateResult> {
        let id = &params.agent_id;
        self.check_agent_enabled(id)?;
        if self.sessions.agent_busy(id) {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Wait for this agent's running work before signing out",
            ));
        }
        self.end_sign_in(id).await;
        let registry = self.registry();
        let agent = registry.get(id)?;
        // A program that is left over could renew its sign-in and write it back afterwards.
        self.leave_account(agent.as_ref(), false).await;
        let message = {
            let _lease = registry.enter(id, true).await?;
            agent.sign_out(params.method_id.as_deref()).await?
        };
        self.account_changed(id).await;
        Ok(AuthenticateResult {
            message,
            ..AuthenticateResult::default()
        })
    }

    /// Ends what still runs with the agent's previous account. `apart` says that the new sign-in
    /// happened outside the process that serves the conversations.
    pub(super) async fn leave_account(&self, agent: &dyn arco_agent_api::Agent, apart: bool) {
        let id = agent.id();
        if agent.forget_account().await || apart {
            self.sessions.release_idle(id).await;
            let live = || self.sessions.has_live(id);
            self.registry().release_requested(id, live).await;
        }
    }

    /// Reads one agent again after its account changed, with what depends on the account.
    pub(super) async fn account_changed(&self, id: &str) {
        let registry = self.registry();
        let Ok(agent) = registry.get(id) else { return };
        let Ok(lease) = registry.enter(id, true).await else {
            return;
        };
        let info = agent.info().await;
        drop(lease);
        let account = |info: &AgentInfo| (info.auth.email.clone(), info.auth.account.clone());
        let known = self.agents_known().into_iter().find(|info| info.id == id);
        if known.map(|known| account(&known)) != Some(account(&info)) {
            self.forget_new_options(&[id]);
            self.forget_rate_limits(id);
        }
        self.replace_agent_info(info).await;
        self.request_history_refresh();
    }

    /// Folders of harnesses that no agent uses yet.
    pub(crate) fn unused_folders(&self) -> Vec<AccountFolder> {
        crate::registry::unused_folders(
            &self.home.settings_snapshot(),
            self.home.user_home(),
            &self.created_folders(),
        )
    }

    fn created_folders(&self) -> PathBuf {
        self.home.root().join("agents")
    }

    pub async fn add_agent(self: &Arc<Self>, params: AgentAddParams) -> Result<AgentAddResult> {
        let harness = accounts::harness(&params.harness)
            .filter(|harness| harness.id == params.harness)
            .ok_or_else(|| bad_request("This harness runs a single agent"))?;
        let name = params.name.as_deref().map(checked_name).transpose()?;
        self.check_isolation(harness).await?;
        let core = self.clone();
        let (picked, wanted) = (params.folder.map(PathBuf::from), name.clone());
        let (id, folder) = tokio::task::spawn_blocking(move || {
            let settings = core.home.settings_snapshot();
            let own = crate::registry::own_folders(&settings, harness);
            let folder = match picked {
                Some(folder) => folder,
                None => create_folder(harness, wanted.as_deref(), &core.created_folders())?,
            };
            let folder = Some(folder)
                .filter(|folder| folder.is_absolute() && folder.is_dir())
                .and_then(|folder| accounts::prepare(harness, &folder))
                .ok_or_else(|| bad_request(format!("This is not a folder of {}", harness.name)))?;
            harness
                .vacant(&settings, &own, &folder)
                .map(|id| (id, folder))
                .ok_or_else(|| bad_request("An agent uses this folder already"))
        })
        .await
        .map_err(internal)??;
        let folder = files::display_path(folder.canonicalize().unwrap_or(folder));
        let settings = json!({
            "enabled": true,
            "name": name,
            "env": {(harness.variable): folder},
        });
        self.update_settings(SettingsUpdateParams {
            patch: json!({"agents": {(&id): settings}}),
        })
        .await?;
        self.request_history_refresh();
        Ok(AgentAddResult { agent_id: id })
    }

    /// An older program would use the sign-in that the harness's own agent has.
    async fn check_isolation(&self, harness: &Harness) -> Result<()> {
        let Some(since) = harness.since else {
            return Ok(());
        };
        let agents = self.agents(false).await;
        let own = agents.iter().find(|agent| agent.id == harness.id);
        let version = own.and_then(|agent| agent.version.as_deref());
        let mut parts = version.unwrap_or_default().split(['.', '-']);
        let mut part = || parts.next().and_then(|part| part.parse::<u32>().ok());
        let version = [part(), part(), part()].map(Option::unwrap_or_default);
        if version < since {
            let [major, minor, patch] = since;
            return Err(bad_request(format!(
                "Update {} to {major}.{minor}.{patch} or newer first. Older versions keep one sign-in for the whole computer.",
                harness.name
            )));
        }
        Ok(())
    }

    /// Takes an added agent off the list. Its folder stays where it is.
    pub async fn remove_agent(self: &Arc<Self>, params: AgentRemoveParams) -> Result<()> {
        let id = params.agent_id;
        if !is_added_agent(&id) || !self.home.settings_snapshot().agents.contains_key(&id) {
            return Err(bad_request("Only an agent you added can be removed"));
        }
        self.cancel_sign_in(&id);
        if params.sign_out && self.check_agent_enabled(&id).is_ok() {
            self.sign_out(SignOutParams {
                agent_id: id.clone(),
                method_id: None,
            })
            .await?;
        }
        self.update_settings(SettingsUpdateParams {
            patch: json!({"agents": {(&id): null}}),
        })
        .await?;
        Ok(())
    }
}

pub(super) fn checked_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.contains(char::is_control) || name.chars().count() > NAME_CHARS {
        return Err(bad_request(format!(
            "A name has 1 to {NAME_CHARS} characters"
        )));
    }
    Ok(name.to_owned())
}

/// An empty folder for a new agent, named after it.
fn create_folder(harness: &Harness, name: Option<&str>, parent: &Path) -> Result<PathBuf> {
    let mut word = String::new();
    for ch in name
        .unwrap_or_default()
        .chars()
        .flat_map(char::to_lowercase)
    {
        if ch.is_ascii_alphanumeric() {
            word.push(ch);
        } else if !word.is_empty() && !word.ends_with('-') {
            word.push('-');
        }
    }
    word.truncate(24);
    let word = match word.trim_end_matches('-') {
        "" => "account",
        word => word,
    };
    std::fs::create_dir_all(parent).map_err(internal)?;
    for number in 1..1000 {
        let suffix = if number == 1 {
            String::new()
        } else {
            format!("-{number}")
        };
        let folder = parent.join(format!("{}-{word}{suffix}", harness.id));
        match std::fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(internal(error)),
        }
    }
    Err(internal("No free folder name for a new agent"))
}
