use super::*;

/// Everything in the settings that decides how an agent runs, which its name does not.
pub(crate) fn launch_of(
    settings: &Settings,
    id: &str,
) -> (Option<arco_proto::rpc::AgentSettings>, Option<String>) {
    let mut config = settings.agents.get(id).cloned();
    if let Some(config) = &mut config {
        config.name = None;
    }
    let harness = settings.agents.get(arco_proto::harness_of(id));
    (
        config,
        harness.and_then(|harness| harness.binary_path.clone()),
    )
}

impl Registry {
    pub fn new(agents: impl IntoIterator<Item = Arc<dyn Agent>>) -> Result<Self> {
        let mut registry = Self::default();
        for agent in agents {
            let id = agent.id().to_owned();
            if id.is_empty() || id.contains(':') || registry.agents.contains_key(&id) {
                return Err(crate::bad_request(format!(
                    "Invalid or duplicate agent id: {id}"
                )));
            }
            registry.agents.insert(
                id,
                Arc::new(Entry {
                    agent,
                    access: Arc::new(RwLock::new(())),
                    activity: Mutex::new(Activity {
                        warm_since: Instant::now(),
                        last_release: None,
                        in_use: false,
                        release_requested: false,
                    }),
                    retired: AtomicBool::new(false),
                }),
            );
        }
        Ok(registry)
    }

    /// `data` is Arco's own folder.
    pub fn from_settings(settings: &Settings, data: &std::path::Path) -> Result<Self> {
        let folders = Folders::read(settings);
        #[allow(unused_mut)]
        let mut registry = Self::new(built_ins(settings, &folders, data))?.in_folder(data);
        registry.history_paths.extend(folders.history());
        #[cfg(feature = "pi")]
        registry
            .history_paths
            .insert("pi".into(), vec![pi_sessions(settings)]);
        #[cfg(feature = "acp")]
        if let Some(path) = agent_path(settings, "deepseek", "DSH_HOME", ".dsh") {
            registry.history_paths.insert("deepseek".into(), vec![path]);
        }
        registry.history_paths.retain(|id, _| {
            !settings
                .agents
                .get(arco_proto::harness_of(id))
                .is_some_and(|cfg| cfg.removed)
        });
        Ok(registry)
    }

    pub(crate) fn in_folder(mut self, data: &std::path::Path) -> Self {
        self.data = data.to_owned();
        self
    }

    pub fn watch_history(mut self, agent: &str, paths: Vec<PathBuf>) -> Self {
        self.history_paths.insert(agent.into(), paths);
        self
    }

    pub(crate) fn exclusive(&self, id: &str) -> Option<tokio::sync::OwnedRwLockWriteGuard<()>> {
        self.agents.get(id)?.access.clone().try_write_owned().ok()
    }

    /// Replace only these entries and preserve all other runtime leases.
    pub(crate) fn replace(&self, ids: &[&str], candidate: &Self) -> (Self, Self) {
        let mut next = Self {
            agents: self.agents.clone(),
            history_paths: self.history_paths.clone(),
            data: self.data.clone(),
        };
        let mut retired = Self::default();
        for &id in ids {
            let old = next
                .agents
                .insert(id.into(), candidate.agents[id].clone())
                .expect("registered agent");
            retired.agents.insert(id.into(), old);
        }
        (next, retired)
    }

    pub(crate) fn reconfigure(
        &self,
        previous: &Settings,
        current: &Settings,
    ) -> Result<(Self, Self)> {
        let mut next = Self::from_settings(current, &self.data)?;
        let mut retired = Self::default();
        for (id, entry) in &self.agents {
            let old_custom = previous
                .custom_acp_agents
                .iter()
                .find(|agent| &agent.id == id);
            let new_custom = current
                .custom_acp_agents
                .iter()
                .find(|agent| &agent.id == id);
            let same = old_custom == new_custom
                && launch_of(previous, id) == launch_of(current, id)
                // An added agent can lose its folder to the harness's own one.
                && (!arco_proto::is_added_agent(id) || next.agents.contains_key(id));
            if same {
                next.agents.insert(id.clone(), entry.clone());
                if let Some(paths) = self.history_paths.get(id) {
                    next.history_paths.insert(id.clone(), paths.clone());
                }
            } else {
                retired.agents.insert(id.clone(), entry.clone());
            }
        }
        Ok((next, retired))
    }

    pub(crate) fn refresh_missing(&self, settings: &Settings) -> Result<Option<(Self, Self)>> {
        let idle: Vec<_> = self
            .agents
            .iter()
            .filter(|(_, entry)| !entry.activity.lock().unwrap().in_use)
            .collect();
        let missing: Vec<&String> = idle
            .iter()
            .zip(installed(idle.iter().map(|(_, entry)| &entry.agent)))
            .filter(|(_, installed)| *installed == Some(false))
            .map(|((id, _), _)| *id)
            .collect();
        if missing.is_empty() {
            return Ok(None);
        }
        let fresh = Self::from_settings(settings, &self.data)?;
        let candidates: Vec<_> = missing
            .into_iter()
            .filter_map(|id| fresh.agents.get_key_value(id))
            .collect();
        let found: BTreeMap<&String, &Arc<Entry>> = candidates
            .iter()
            .zip(installed(candidates.iter().map(|(_, entry)| &entry.agent)))
            .filter(|(_, installed)| *installed == Some(true))
            .map(|(&(id, entry), _)| (id, entry))
            .collect();
        if found.is_empty() {
            return Ok(None);
        }
        let mut next = Self::default().in_folder(&self.data);
        next.history_paths.clone_from(&self.history_paths);
        let mut retired = Self::default();
        for (id, entry) in &self.agents {
            if let Some(&fresh_entry) = found.get(id) {
                next.agents.insert(id.clone(), fresh_entry.clone());
                retired.agents.insert(id.clone(), entry.clone());
            } else {
                next.agents.insert(id.clone(), entry.clone());
            }
        }
        for (id, paths) in fresh.history_paths {
            next.history_paths.entry(id).or_insert(paths);
        }
        Ok(Some((next, retired)))
    }

    pub(crate) fn same_registration(&self, other: &Self, id: &str) -> bool {
        self.agents
            .get(id)
            .zip(other.agents.get(id))
            .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
    }

    pub fn get(&self, id: &str) -> Result<Arc<dyn Agent>> {
        self.agents
            .get(id)
            .map(|entry| entry.agent.clone())
            .ok_or_else(|| {
                AgentError::new(
                    ErrorCode::AgentUnavailable,
                    format!("Agent unavailable: {id}"),
                )
            })
    }

    pub fn all(&self) -> impl Iterator<Item = &Arc<dyn Agent>> {
        self.agents.values().map(|entry| &entry.agent)
    }

    pub(crate) fn retire(&self) {
        for entry in self.agents.values() {
            entry.retired.store(true, Ordering::Release);
        }
    }

    pub(crate) async fn enter(
        &self,
        id: &str,
        user_action: bool,
    ) -> Result<OwnedRwLockReadGuard<()>> {
        let unavailable = || {
            AgentError::new(
                ErrorCode::AgentUnavailable,
                format!("Agent configuration changed: {id}"),
            )
        };
        let entry = self.agents.get(id).ok_or_else(unavailable)?;
        let guard = entry.access.clone().read_owned().await;
        if entry.retired.load(Ordering::Acquire) {
            return Err(unavailable());
        }
        Self::mark_active(entry, user_action);
        Ok(guard)
    }

    // Detection already holds detection_refresh. An installer holding the
    // write lease needs that same mutex to publish its replacement.
    pub(crate) fn try_probe(&self, id: &str) -> Option<OwnedRwLockReadGuard<()>> {
        let entry = self.agents.get(id)?;
        let guard = entry.access.clone().try_read_owned().ok()?;
        if entry.retired.load(Ordering::Acquire) {
            return None;
        }
        Self::mark_active(entry, true);
        Some(guard)
    }

    fn mark_active(entry: &Entry, user_action: bool) {
        let mut activity = entry.activity.lock().unwrap();
        if user_action || (!activity.in_use && activity.last_release.is_none()) {
            activity.warm_since = Instant::now();
        }
        if user_action {
            activity.last_release = None;
            activity.release_requested = false;
        }
        activity.in_use = true;
    }

    pub(crate) fn request_release(&self, id: &str) {
        if let Some(entry) = self.agents.get(id) {
            entry.activity.lock().unwrap().release_requested = true;
        }
    }

    pub(crate) async fn release_requested(&self, id: &str, has_live_thread: impl FnOnce() -> bool) {
        let Some(entry) = self.agents.get(id) else {
            return;
        };
        let Ok(_access) = entry.access.try_write() else {
            return;
        };
        let requested = {
            let activity = entry.activity.lock().unwrap();
            activity.in_use && activity.release_requested
        };
        if requested && !entry.retired.load(Ordering::Acquire) && !has_live_thread() {
            entry.release().await;
        }
    }

    pub(crate) async fn release_idle(
        &self,
        has_live_thread: impl Fn(&str) -> bool,
        idle: Option<Duration>,
    ) {
        for (id, entry) in &self.agents {
            let Ok(_access) = entry.access.try_write() else {
                continue;
            };
            if entry.retired.load(Ordering::Acquire) {
                continue;
            }
            entry.agent.maintain().await;
            let authenticated = entry.agent.process_auth() == Some(AuthState::Ok);
            let release = {
                let activity = entry.activity.lock().unwrap();
                activity.in_use
                    && (activity.release_requested
                        || if authenticated {
                            idle.is_some_and(|idle| activity.warm_since.elapsed() >= idle)
                        } else {
                            activity.last_release.is_some()
                                || activity.warm_since.elapsed() >= WARM_IDLE
                        })
            };
            if release && !has_live_thread(id) {
                entry.release().await;
            }
        }
    }

    pub async fn shutdown(&self) {
        let mut tasks = tokio::task::JoinSet::new();
        for entry in self.agents.values() {
            let agent = entry.agent.clone();
            let access = entry.access.clone();
            tasks.spawn(async move {
                let _access = access.write_owned().await;
                agent.shutdown().await;
            });
        }
        while tasks.join_next().await.is_some() {}
    }
}
