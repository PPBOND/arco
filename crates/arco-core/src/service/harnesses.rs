//! The programs behind the agents: what is installed, what is newer, and running the command that
//! installs or updates one when the user asks for it.
use super::*;
use crate::harness::{self, Plan};
use arco_agent_api::{WireLog, process::Process, terminal};
use tokio::sync::{OwnedRwLockWriteGuard, oneshot};

/// The last lines of a command that failed.
const TAIL: usize = 12;
/// How often a running command's output reaches the clients.
const PACE: Duration = Duration::from_millis(250);
/// An update that hangs ends after this long. A window is the user's to close.
const LIMIT: Duration = Duration::from_secs(20 * 60);

#[derive(Default)]
pub(crate) struct Harnesses(std::sync::Mutex<State>);

#[derive(Default)]
struct State {
    #[cfg(all(windows, target_arch = "x86_64"))]
    auto_check: Option<std::time::Instant>,
    latest: BTreeMap<String, (Option<String>, i64)>,
    tasks: BTreeMap<String, Task>,
    // Only one command runs at a time, but a cancelled one can still be renewing agents.
    serial: u64,
}

struct Task {
    shown: HarnessTask,
    /// Ends the command. Gone once it failed and only its words are left to show.
    stop: Option<oneshot::Sender<()>>,
}

impl State {
    fn start(&mut self, id: &str, action: HarnessAction) -> Result<(u64, oneshot::Receiver<()>)> {
        if self.tasks.values().any(|task| task.stop.is_some()) {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Another installation is still running",
            ));
        }
        let (stop, stopped) = oneshot::channel();
        let task = Task {
            shown: HarnessTask {
                action,
                output: None,
                error: None,
            },
            stop: Some(stop),
        };
        self.serial += 1;
        self.tasks.insert(id.to_owned(), task);
        Ok((self.serial, stopped))
    }

    fn finish(&mut self, id: &str, serial: u64, error: Option<String>) {
        if self.serial != serial {
            return;
        }
        if let Some(error) = error {
            if let Some(task) = self.tasks.get_mut(id) {
                task.stop = None;
                task.shown.error = Some(error);
            }
        } else {
            self.tasks.remove(id);
        }
    }
}

type Leases = Vec<OwnedRwLockWriteGuard<()>>;

fn manual_program(settings: &Settings, id: &str) -> bool {
    settings
        .agents
        .get(id)
        .is_some_and(|cfg| cfg.binary_path.is_some())
        || settings
            .custom_acp_agents
            .iter()
            .any(|agent| agent.id == id)
}

impl Core {
    async fn agents_for_harnesses(&self) -> Vec<AgentInfo> {
        let agents = self.agents(false).await;
        // Magpie can appear or disappear outside Arco. Its snapshot checks
        // the resolved file without starting a process or probing other agents.
        #[cfg(all(windows, target_arch = "x86_64", feature = "acp"))]
        if let Some(known) = agents.iter().find(|a| a.id == "magpie")
            && let Ok(refresh) = self.detection_refresh.try_lock()
            && let Ok(agent) = self.registry().get("magpie")
            && let Ok(Some(now)) = tokio::task::spawn_blocking(move || agent.snapshot()).await
            && (known.installed != now.installed || known.path != now.path)
        {
            self.forget_agent_options(&["magpie"]);
            self.replace_agent_info_locked(now, refresh);
            return self.agents(false).await;
        }
        agents
    }

    /// Every harness that an agent runs on or could run on.
    pub(crate) async fn harnesses(self: &Arc<Self>) -> Vec<HarnessInfo> {
        let agents = self.agents_for_harnesses().await;
        let core = self.clone();
        tokio::task::spawn_blocking(move || core.describe_harnesses(&agents))
            .await
            .unwrap_or_default()
    }

    fn describe_harnesses(&self, agents: &[AgentInfo]) -> Vec<HarnessInfo> {
        let settings = self.home.settings_snapshot();
        let custom = &settings.custom_acp_agents;
        let state = self.harnesses.0.lock().unwrap();
        let mut list: Vec<_> = agents
            .iter()
            .filter(|agent| !is_added_agent(&agent.id))
            .map(|agent| {
                let maker = harness::maker(&agent.id);
                let program = agent.path.as_deref().map(Path::new);
                let program = program.filter(|_| agent.installed);
                let source = program.map(|program| harness::source(maker, program));
                let action = if agent.installed {
                    HarnessAction::Update
                } else {
                    HarnessAction::Install
                };
                let manual = manual_program(&settings, &agent.id);
                let command = if manual && agent.id == "magpie" {
                    None
                } else {
                    harness::command(maker, source.as_ref().zip(program), action)
                };
                let uninstall_command = if manual {
                    None
                } else {
                    harness::command(
                        maker,
                        source.as_ref().zip(program),
                        HarnessAction::Uninstall,
                    )
                    .map(Plan::shown)
                };
                let version = agent
                    .version
                    .as_deref()
                    .map(|version| harness::number(version).to_owned())
                    .or_else(|| harness::npm_version(maker, source.as_ref()?))
                    .filter(|_| agent.installed);
                #[cfg(all(windows, target_arch = "x86_64"))]
                let version = if agent.id == "magpie" {
                    program.and_then(harness::magpie_version).or(version)
                } else {
                    version
                };
                let (latest, checked_at) = state.latest.get(&agent.id).cloned().unzip();
                let latest = latest.flatten();
                #[cfg(all(windows, target_arch = "x86_64", feature = "acp"))]
                let managed_update = agent.id == "magpie"
                    && manual
                    && !custom.iter().any(|entry| entry.id == "magpie")
                    && program.is_some_and(|path| {
                        harness::magpie::Previous::eligible(path) && !harness::managed_magpie(path)
                    })
                    && harness::magpie::program().is_some();
                #[cfg(not(all(windows, target_arch = "x86_64", feature = "acp")))]
                let managed_update = false;
                HarnessInfo {
                    managed_update,
                    uninstall_command,
                    removed: false,
                    id: agent.id.clone(),
                    name: custom
                        .iter()
                        .find(|custom| maker.is_none() && custom.id == agent.id)
                        .map(|custom| custom.name.clone())
                        .unwrap_or_else(|| crate::registry::disabled_info(&agent.id).name),
                    vendor: maker.map(|maker| maker.vendor.into()),
                    website: maker.map(|maker| maker.website.into()),
                    installed: agent.installed,
                    path: agent.path.clone().filter(|_| agent.installed),
                    outdated: latest
                        .as_deref()
                        .zip(version.as_deref())
                        .is_some_and(|(latest, version)| harness::newer(latest, version)),
                    version,
                    source: source.and_then(|source| Some(source.name()?.into())),
                    latest,
                    checked_at,
                    command: command.map(Plan::shown),
                    agents: agents
                        .iter()
                        .filter(|other| harness_of(&other.id) == agent.id)
                        .map(|other| other.id.clone())
                        .collect(),
                    custom: maker.is_none(),
                    task: state.tasks.get(&agent.id).map(|task| task.shown.clone()),
                }
            })
            .collect();
        for (id, config) in &settings.agents {
            if !config.removed || is_added_agent(id) {
                continue;
            }
            let entry = custom.iter().find(|c| c.id == *id);
            if entry.is_none() && harness::maker(id).is_none() {
                continue;
            }
            let name = entry
                .map(|c| c.name.clone())
                .unwrap_or_else(|| crate::registry::disabled_info(id).name);
            list.push(HarnessInfo {
                id: id.clone(),
                name,
                removed: true,
                custom: entry.is_some(),
                ..Default::default()
            });
        }
        list
    }

    pub(crate) async fn publish_harnesses(self: &Arc<Self>) {
        let harnesses = self.harnesses().await;
        self.publish(ServerEvent::HarnessesUpdated { harnesses });
    }

    /// Asks the makers of the installed harnesses for their newest versions.
    pub(crate) async fn check_harnesses(self: &Arc<Self>) -> Result<Vec<HarnessInfo>> {
        let installed = self.harnesses().await;
        let mut checks = tokio::task::JoinSet::new();
        for harness in installed.into_iter().filter(|harness| harness.installed) {
            if let Some(maker) = harness::maker(&harness.id) {
                checks.spawn(async move { (harness.id, harness::latest(maker).await) });
            }
        }
        let (mut answered, mut failure) = (false, None);
        while let Some(result) = checks.join_next().await {
            let (id, latest) = result.map_err(internal)?;
            match latest {
                Ok(latest) => {
                    answered |= latest.is_some();
                    let mut state = self.harnesses.0.lock().unwrap();
                    state.latest.insert(id, (latest, now()));
                }
                Err(error) => failure = Some(error),
            }
        }
        let harnesses = self.harnesses().await;
        self.publish(ServerEvent::HarnessesUpdated {
            harnesses: harnesses.clone(),
        });
        // One maker that does not answer is no reason to hide what the others said.
        match failure {
            Some(error) if !answered => Err(error),
            _ => Ok(harnesses),
        }
    }

    pub(crate) async fn run_harness(self: &Arc<Self>, params: HarnessRunParams) -> Result<()> {
        let HarnessRunParams {
            harness: id,
            action,
            replace_program,
        } = params;
        if let Some(path) = replace_program {
            #[cfg(all(windows, target_arch = "x86_64", feature = "acp"))]
            if id == "magpie" && action == HarnessAction::Update {
                return self.switch_magpie(path).await;
            }
            let _ = path;
            return Err(bad_request("Unsupported managed update"));
        }
        if is_added_agent(&id) {
            return Err(bad_request("Choose a harness, not an account"));
        }
        if matches!(action, HarnessAction::Remove | HarnessAction::Restore) {
            let removed = action == HarnessAction::Remove;
            let settings = self.home.settings_snapshot();
            let current = settings.agents.get(&id);
            if current.is_some_and(|cfg| cfg.removed) == removed
                || (removed && self.registry().get(&id).is_err())
            {
                return Err(bad_request("The harness list changed"));
            }
            if self
                .harnesses
                .0
                .lock()
                .unwrap()
                .tasks
                .get(&id)
                .is_some_and(|t| t.stop.is_some())
            {
                return Err(bad_request("Wait for installation to finish"));
            }
            let patch = serde_json::json!({"agents":{(id.clone()):{"removed":removed,"enabled":current.is_none_or(|c|c.enabled)}}});
            self.update_settings(SettingsUpdateParams { patch }).await?;
            self.harnesses.0.lock().unwrap().tasks.remove(&id);
            self.publish_harnesses().await;
            return Ok(());
        }
        let agents = self.agents_for_harnesses().await;
        let agent = agents.iter().find(|agent| agent.id == id);
        let agent = agent.ok_or_else(|| not_found("Unknown harness"))?;
        let maker = harness::maker(&id);
        if action == HarnessAction::Uninstall || id == "magpie" {
            let settings = self.home.settings_snapshot();
            if (action == HarnessAction::Uninstall && !agent.installed)
                || manual_program(&settings, &id)
            {
                return Err(bad_request(
                    "This program is not managed by Arco. Check the selected program in Settings.",
                ));
            }
        }
        if action == HarnessAction::Install && agent.installed {
            return Err(bad_request("This harness is already installed"));
        }
        let program = agent.path.as_deref().map(Path::new);
        let source = program.map(|program| harness::source(maker, program));
        let command = harness::command(maker, source.as_ref().zip(program), action)
            .ok_or_else(|| bad_request("Arco does not know how to do this for this harness"))?;
        let (serial, stopped) = {
            let mut state = self.harnesses.0.lock().unwrap();
            let started = state.start(&id, action)?;
            #[cfg(all(windows, target_arch = "x86_64"))]
            if let Plan::Magpie(op) = &command
                && let Some(task) = state.tasks.get_mut(&id)
            {
                task.shown.output = Some(Plan::Magpie(*op).shown());
            }
            started
        };
        let users: Vec<_> = agents
            .iter()
            .filter(|agent| harness_of(&agent.id) == id)
            .map(|agent| agent.id.clone())
            .collect();
        let leases = match action {
            // Nothing runs on a program that is not here.
            HarnessAction::Install => Ok(Vec::new()),
            HarnessAction::Update | HarnessAction::Uninstall => self.release_agents(&users).await,
            HarnessAction::Remove | HarnessAction::Restore => unreachable!(),
        };
        let leases = match leases {
            Ok(leases) => leases,
            Err(error) => {
                self.harnesses.0.lock().unwrap().finish(&id, serial, None);
                return Err(error);
            }
        };
        self.publish_harnesses().await;
        let (core, name) = (self.clone(), agent.name.clone());
        tokio::spawn(async move {
            let ended = tokio::select! {
                biased;
                _ = stopped => None,
                ended = core.run_command(&id, serial, &name, command) => Some(ended),
            };
            core.renew_agents(&users, leases).await;
            if let Some(result) = ended {
                let mut state = core.harnesses.0.lock().unwrap();
                state.finish(&id, serial, result.err());
            }
            core.publish_harnesses().await;
        });
        Ok(())
    }

    #[cfg(all(windows, target_arch = "x86_64", feature = "acp"))]
    async fn switch_magpie(self: &Arc<Self>, path: String) -> Result<()> {
        let changed = || bad_request("Magpie selection changed. Check for updates again.");
        let original = self.home.settings_snapshot();
        let item = self
            .harnesses()
            .await
            .into_iter()
            .find(|item| {
                item.id == "magpie"
                    && item.managed_update
                    && item.outdated
                    && item.path.as_deref() == Some(path.as_str())
            })
            .ok_or_else(changed)?;
        let version = item.latest.ok_or_else(changed)?;
        if self.sessions.agent_busy("magpie") {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Wait for Magpie to finish its work",
            ));
        }
        let (serial, stopped) = self
            .harnesses
            .0
            .lock()
            .unwrap()
            .start("magpie", HarnessAction::Update)?;
        self.publish_harnesses().await;
        let core = self.clone();
        tokio::spawn(async move {
            // A running executable on Windows can block removal. Use the
            // same idle-session shutdown and exclusive lease as other updates.
            let users = ["magpie".to_owned()];
            let leases = match core.release_agents(&users).await {
                Ok(leases) => leases,
                Err(error) => {
                    core.harnesses.0.lock().unwrap().finish(
                        "magpie",
                        serial,
                        Some(error.to_string()),
                    );
                    core.publish_harnesses().await;
                    return;
                }
            };
            let result = tokio::select! {
                biased;
                _ = stopped => {
                    core.renew_agents(&users, leases).await;
                    return;
                },
                result = harness::magpie::prepare_switch(Path::new(&path), &version) => result,
            };
            // Cancellation can discard the download, but must not interrupt a settings commit.
            let error = match result {
                Err(error) => {
                    core.renew_agents(&users, leases).await;
                    Some(error.to_string())
                }
                Ok(old) => {
                    // The settings swap takes its own lease and rechecks active work.
                    drop(leases);
                    let patch = serde_json::json!({"agents":{"magpie":{"binaryPath":null}}});
                    core.update_settings_if(SettingsUpdateParams { patch }, |current| {
                        if core.is_shutting_down()
                            || current.agents.get("magpie") != original.agents.get("magpie")
                            || current
                                .custom_acp_agents
                                .iter()
                                .any(|agent| agent.id == "magpie")
                        {
                            return Err(changed());
                        }
                        Ok(())
                    })
                    .await
                    .and_then(|_| old.remove().map_err(internal))
                    .err()
                    .map(|error| error.to_string())
                }
            };
            core.harnesses
                .0
                .lock()
                .unwrap()
                .finish("magpie", serial, error);
            core.publish_harnesses().await;
        });
        Ok(())
    }

    /// Stops a running command, or puts the words of a failed one away.
    pub(crate) async fn cancel_harness(self: &Arc<Self>, id: &str) {
        let task = self.harnesses.0.lock().unwrap().tasks.remove(id);
        if task.is_some() {
            drop(task);
            self.publish_harnesses().await;
        }
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    pub(super) fn check_magpie_when_idle(self: &Arc<Self>) {
        let settings = self.home.settings_snapshot();
        if settings
            .agents
            .get("magpie")
            .is_some_and(|s| !s.enabled || s.removed)
            || manual_program(&settings, "magpie")
        {
            return;
        }
        {
            let mut state = self.harnesses.0.lock().unwrap();
            if state
                .auto_check
                .is_some_and(|at| at.elapsed() < Duration::from_secs(6 * 3600))
                || state.tasks.contains_key("magpie")
            {
                return;
            }
            state.auto_check = Some(std::time::Instant::now());
        }
        let core = self.clone();
        tokio::spawn(async move {
            let Some(program) = harness::magpie::program() else {
                return;
            };
            let Ok(Some(current)) =
                tokio::task::spawn_blocking(move || harness::magpie_version(&program)).await
            else {
                return;
            };
            let Some(maker) = harness::maker("magpie") else {
                return;
            };
            let Ok(Some(version)) = harness::latest(maker).await else {
                return;
            };
            let newer = harness::newer(&version, &current);
            core.harnesses
                .0
                .lock()
                .unwrap()
                .latest
                .insert("magpie".into(), (Some(version), now()));
            if !newer {
                return;
            }
            if core.sessions.agent_busy("magpie")
                || core.sessions.has_live("magpie")
                || core
                    .run_harness(HarnessRunParams {
                        harness: "magpie".into(),
                        replace_program: None,
                        action: HarnessAction::Update,
                    })
                    .await
                    .is_err()
            {
                // Keep an active session intact. Retry on an idle maintenance tick.
                core.harnesses.0.lock().unwrap().auto_check =
                    std::time::Instant::now().checked_sub(Duration::from_secs(6 * 3600 - 120));
            }
        });
    }

    /// Ends idle conversations of these agents and keeps new ones from starting, because a file
    /// in use cannot be replaced.
    async fn release_agents(&self, ids: &[String]) -> Result<Leases> {
        let busy = || {
            AgentError::new(
                ErrorCode::Busy,
                "Wait until the running work on this program is done",
            )
        };
        if ids.iter().any(|id| self.sessions.agent_busy(id)) {
            return Err(busy());
        }
        let mut leases = Vec::new();
        for id in ids {
            self.end_sign_in(id).await;
            if !self.sessions.prepare_cli_switch(id).await? {
                return Err(busy());
            }
            let registry = self.registry();
            let lease = registry.exclusive(id).ok_or_else(busy)?;
            if self.sessions.agent_busy(id) || self.sessions.has_live(id) {
                return Err(busy());
            }
            registry.get(id)?.shutdown().await;
            leases.push(lease);
        }
        Ok(leases)
    }

    /// Looks at the program again. Agents remember what they learned about the old one.
    async fn renew_agents(self: &Arc<Self>, ids: &[String], leases: Leases) {
        if leases.is_empty() {
            // The managed path is known even before the first download. Do
            // not start unrelated agents just to pick up a new Magpie binary.
            #[cfg(all(windows, target_arch = "x86_64", feature = "acp"))]
            if matches!(ids, [id] if id=="magpie") {
                let _refresh = self.detection_refresh.lock().await;
                let mut kept = self.agents_known();
                kept.retain(|info| info.id != "magpie");
                self.forget_agent_options(&["magpie"]);
                self.redetect_changed(kept).await;
                return;
            }
            self.agents(true).await;
            return;
        }
        let _refresh = self.detection_refresh.lock().await;
        let settings = self.home.settings_snapshot();
        let data = self.home.root().to_owned();
        let fresh =
            tokio::task::spawn_blocking(move || Registry::from_settings(&settings, &data)).await;
        let registry = self.registry();
        if let Ok(Ok(fresh)) = fresh {
            let ids: Vec<_> = ids
                .iter()
                .map(String::as_str)
                .filter(|id| fresh.get(id).is_ok() && registry.get(id).is_ok())
                .collect();
            let (next, retired) = registry.replace(&ids, &fresh);
            retired.retire();
            self.install_registry(next);
            self.registry_changed.send_replace(());
            self.forget_agent_options(&ids);
            let mut kept = self.agents_known();
            kept.retain(|info| !ids.contains(&info.id.as_str()));
            drop(leases);
            self.redetect_changed(kept).await;
        }
    }

    async fn run_command(
        self: &Arc<Self>,
        id: &str,
        serial: u64,
        name: &str,
        plan: Plan,
    ) -> std::result::Result<(), String> {
        // Only Windows has a second kind of plan.
        #[cfg_attr(
            not(all(windows, target_arch = "x86_64")),
            allow(clippy::infallible_destructuring_match)
        )]
        let command = match plan {
            Plan::Program(command) => command,
            #[cfg(all(windows, target_arch = "x86_64"))]
            Plan::Magpie(action) => {
                return harness::magpie::run(action)
                    .await
                    .map_err(|e| e.to_string());
            }
        };
        if command.asks {
            return match terminal::run(command.spec, name).await {
                Ok(true) => Ok(()),
                Ok(false) => Err("The window closed before the installation was done".into()),
                Err(error) => Err(error.to_string()),
            };
        }
        let started = Process::start(command.spec, Arc::new(WireLog::new(64 * 1024))).await;
        let (process, mut output) = started.map_err(|error| error.to_string())?;
        process.close_stdin();
        let mut tail = std::collections::VecDeque::new();
        let mut next = tokio::time::Instant::now();
        let read = async {
            while let Some(Ok(line)) = output.recv().await {
                let line = line.rsplit('\r').next().unwrap_or_default().trim();
                if line.is_empty() {
                    continue;
                }
                tail.push_back(line.to_owned());
                if tail.len() > TAIL {
                    tail.pop_front();
                }
                if tokio::time::Instant::now() >= next {
                    next = tokio::time::Instant::now() + PACE;
                    self.show_harness_output(id, serial, line).await;
                }
            }
            process.wait().await
        };
        let status = tokio::time::timeout(LIMIT, read).await;
        match status {
            Err(_) => Err("The command did not end".into()),
            Ok(Err(error)) => Err(error.to_string()),
            Ok(Ok(status)) if status.success() => Ok(()),
            Ok(Ok(status)) => {
                // Failures are usually explained on stderr.
                let detail = process.exit_detail().await;
                let said = detail.trim_start_matches([':', ' ', '\n']).trim();
                if !said.is_empty() {
                    return Err(said.to_owned());
                }
                let said = Vec::from(tail).join("\n");
                Err(if said.is_empty() {
                    status.to_string()
                } else {
                    said
                })
            }
        }
    }

    async fn show_harness_output(self: &Arc<Self>, id: &str, serial: u64, line: &str) {
        {
            let mut state = self.harnesses.0.lock().unwrap();
            if state.serial != serial {
                return;
            }
            let Some(task) = state.tasks.get_mut(id) else {
                return;
            };
            task.shown.output = Some(line.chars().take(200).collect());
        }
        self.publish_harnesses().await;
    }
}

#[test]
fn late_completion_keeps_restarted_installation() {
    let mut state = State::default();
    let (old, _first) = state.start("codex", HarnessAction::Install).unwrap();
    state.tasks.remove("codex");
    let (new, _second) = state.start("codex", HarnessAction::Install).unwrap();
    state.finish("codex", old, Some("old failure".into()));
    assert!(state.tasks["codex"].shown.error.is_none());
    state.finish("codex", old, None);
    assert!(state.tasks["codex"].stop.is_some());
    state.finish("codex", new, None);
    assert!(state.tasks.is_empty());
}

#[cfg(all(test, feature = "acp"))]
#[tokio::test]
async fn magpie_refresh_does_not_wait_for_the_installer_it_blocks() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join("arco"), root.path().into()).unwrap();
    let program = root.path().join("not-installed.exe");
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(arco_agent_acp::AcpAgent::new(
        "magpie",
        "Magpie",
        arco_agent_api::process::SpawnSpec::new(program),
    ));
    let core = Core::new(home, Registry::new([agent]).unwrap());
    let before = core.agents(false).await;
    assert_eq!(before.len(), 1);
    let lease = core.registry().exclusive("magpie").unwrap();
    let during = tokio::time::timeout(Duration::from_secs(3), core.agents(true))
        .await
        .expect("detection blocked by the installer");
    assert_eq!(during, before);
    assert!(core.detection_refresh.try_lock().is_ok());
    drop(lease);
    assert_eq!(core.agents(true).await, before);
}

#[cfg(all(test, windows, target_arch = "x86_64", feature = "acp"))]
#[tokio::test]
async fn magpie_never_installs_over_a_manual_choice() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join("arco"), root.path().into()).unwrap();
    let program = root.path().join("missing.exe");
    let agent: Arc<dyn arco_agent_api::Agent> = Arc::new(arco_agent_acp::AcpAgent::new(
        "magpie",
        "Magpie",
        arco_agent_api::process::SpawnSpec::new(program.clone()),
    ));
    let core = Core::new(home, Registry::new([agent]).unwrap());
    for settings in [
        serde_json::json!({"agents":{"magpie":{"enabled":true,"binaryPath":program}}}),
        serde_json::json!({"agents":{"magpie":{"binaryPath":null}},"customAcpAgents":[{"id":"magpie","name":"Magpie","command":program}]}),
    ] {
        core.home.update_settings(settings, |_, _| Ok(())).unwrap();
        let item = core.harnesses().await.remove(0);
        assert!(!item.installed && item.command.is_none() && item.uninstall_command.is_none());
        for action in [
            HarnessAction::Install,
            HarnessAction::Update,
            HarnessAction::Uninstall,
        ] {
            let err = core
                .run_harness(HarnessRunParams {
                    harness: "magpie".into(),
                    replace_program: None,
                    action,
                })
                .await
                .unwrap_err();
            assert!(err.message.contains("not managed"), "{err}");
        }
    }
}

#[cfg(all(test, windows, target_arch = "x86_64", feature = "acp"))]
#[tokio::test]
#[ignore = "downloads the public Magpie release in a disposable Windows profile"]
async fn magpie_one_click_without_powershell() {
    // Run in a child so no other test inherits the temporary profile or PATH.
    const ROOT: &str = "ARCO_TEST_MAGPIE_ROOT";
    let Some(root) = std::env::var_os(ROOT).map(PathBuf::from) else {
        let dir = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "service::harnesses::magpie_one_click_without_powershell",
                "--nocapture",
            ])
            .env(ROOT, dir.path())
            .env("PATH", "")
            .env("LOCALAPPDATA", dir.path().join("local"))
            .env("APPDATA", dir.path().join("roaming"))
            .env("USERPROFILE", dir.path())
            .env("HOME", dir.path())
            .env("ARCO_HOME", dir.path().join("arco"))
            .env_remove("MAGPIE_BASE_URL")
            .env_remove("MAGPIE_API_KEY")
            .env_remove("MAGPIE_KEY_FILE")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    };
    assert_eq!(std::env::var_os("PATH").unwrap_or_default(), "");
    let path = harness::magpie::program().unwrap();
    assert_eq!(path, root.join("local/Programs/ArcoMagpie/arco-magpie.exe"));
    assert!(!path.exists());
    let home = Home::open(root.join("arco"), root.clone()).unwrap();
    // Reconfiguring Magpie rebuilds the registry. This fixture must not
    // discover and start other installed CLIs in the test profile.
    let mut agents = serde_json::json!({});
    for agent in Registry::from_settings(&Settings::default(), home.root())
        .unwrap()
        .all()
    {
        if agent.id() != "magpie" {
            agents[agent.id()] = serde_json::json!({"enabled":false});
        }
    }
    home.update_settings(serde_json::json!({"agents":agents}), |_, _| Ok(()))
        .unwrap();
    let mut spec = arco_agent_api::process::SpawnSpec::new(path.clone());
    spec.args.push("acp".into());
    let agent: Arc<dyn arco_agent_api::Agent> =
        Arc::new(arco_agent_acp::AcpAgent::new("magpie", "Magpie", spec));
    let core = Core::new(home, Registry::new([agent]).unwrap());
    let before = core.harnesses().await.remove(0);
    assert!(!before.installed && before.command.is_some() && !path.exists());
    core.run_harness(HarnessRunParams {
        harness: "magpie".into(),
        replace_program: None,
        action: HarnessAction::Install,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(165), async {
        loop {
            let item = core.harnesses().await.remove(0);
            if let Some(task) = item.task {
                assert!(task.error.is_none(), "{:?}", task.error);
                tokio::time::sleep(Duration::from_millis(200)).await;
            } else {
                assert!(item.installed && item.uninstall_command.is_some());
                let version = item.version.unwrap();
                let output = std::process::Command::new(&path)
                    .arg("--version")
                    .output()
                    .unwrap();
                assert!(output.status.success());
                assert_eq!(
                    String::from_utf8_lossy(&output.stdout).trim(),
                    format!("arco-magpie {version}")
                );
                println!("Verified clean install of Magpie {version} without PATH");
                break;
            }
        }
    })
    .await
    .unwrap();
    let moved = root.join("moved.exe");
    std::fs::rename(&path, &moved).unwrap();
    assert!(!core.harnesses().await[0].installed);
    std::fs::rename(&moved, &path).unwrap();
    assert!(core.harnesses().await[0].installed);
    let manual = root.join("arco-magpie.exe");
    std::fs::copy(&path, &manual).unwrap();
    core.run_harness(HarnessRunParams {
        harness: "magpie".into(),
        replace_program: None,
        action: HarnessAction::Uninstall,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let item = core.harnesses().await.remove(0);
            if let Some(task) = item.task {
                assert!(task.error.is_none(), "{:?}", task.error);
                tokio::time::sleep(Duration::from_millis(100)).await;
            } else {
                assert!(!item.installed && item.command.is_some());
                break;
            }
        }
    })
    .await
    .unwrap();
    assert!(!path.exists() && !path.with_file_name("release.json").exists());

    // Only a successful switch removes the selected executable.
    println!("Testing the selected Magpie installation");
    let patch = serde_json::json!({"agents":{"magpie":{"enabled":true,"binaryPath":manual}}});
    core.update_settings(SettingsUpdateParams { patch })
        .await
        .unwrap();
    let mut agent = core
        .agents(false)
        .await
        .into_iter()
        .find(|a| a.id == "magpie")
        .unwrap();
    println!("Selected the isolated Magpie program");
    agent.version = Some("0.8.1".into());
    core.replace_agent_info(agent).await;
    let latest = harness::latest(harness::maker("magpie").unwrap())
        .await
        .unwrap()
        .unwrap();
    core.harnesses
        .0
        .lock()
        .unwrap()
        .latest
        .insert("magpie".into(), (Some(latest.clone()), now()));
    let entry = core
        .harnesses()
        .await
        .into_iter()
        .find(|h| h.id == "magpie")
        .unwrap();
    assert!(entry.outdated && entry.managed_update && entry.command.is_none());
    let request = |replace_program| HarnessRunParams {
        harness: "magpie".into(),
        action: HarnessAction::Update,
        replace_program,
    };
    assert!(core.run_harness(request(None)).await.is_err());
    assert!(
        core.run_harness(request(Some("old-path.exe".into())))
            .await
            .is_err()
    );
    assert!(!path.exists());
    println!("Replacing the isolated Magpie program");
    core.run_harness(request(entry.path)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(165), async {
        loop {
            let entry = core
                .harnesses()
                .await
                .into_iter()
                .find(|h| h.id == "magpie")
                .unwrap();
            let Some(task) = entry.task else {
                assert_eq!(entry.version.as_deref(), Some(latest.as_str()));
                assert_eq!(entry.path.as_deref().map(Path::new), Some(path.as_path()));
                assert!(!entry.managed_update && entry.command.is_some());
                break;
            };
            assert!(task.error.is_none(), "{:?}", task.error);
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .unwrap();
    assert!(!manual.exists());
    println!("Verified GitHub switch to Magpie {latest} and removal of the old executable");
}
