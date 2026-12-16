use super::*;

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

    pub fn from_settings(settings: &Settings) -> Result<Self> {
        #[cfg(feature = "codex")]
        let roots = codex_homes(settings);
        #[cfg(feature = "codex")]
        let profiles = codex_profiles::configured(settings, &roots);
        #[allow(unused_mut)]
        let mut registry = Self::new(built_ins(
            settings,
            #[cfg(feature = "codex")]
            &roots,
            #[cfg(feature = "codex")]
            &profiles,
        ))?;
        #[cfg(feature = "claude")]
        registry
            .history_paths
            .insert("claude".into(), vec![claude_projects(settings)]);
        #[cfg(feature = "codex")]
        if !roots.is_empty() {
            registry.history_paths.insert("codex".into(), roots);
        }
        #[cfg(feature = "codex")]
        for (id, home) in profiles {
            registry.history_paths.insert(id, vec![home]);
        }
        #[cfg(feature = "antigravity-store")]
        if let Some(home) = std::env::home_dir() {
            registry.history_paths.insert(
                "antigravity".into(),
                vec![
                    home.join(".gemini/antigravity"),
                    home.join(".gemini/antigravity-cli"),
                ],
            );
        }
        #[cfg(feature = "acp")]
        if let Some(path) = agent_path(settings, "deepseek", "DSH_HOME", ".dsh") {
            registry.history_paths.insert("deepseek".into(), vec![path]);
        }
        Ok(registry)
    }

    pub fn watch_history(mut self, agent: &str, paths: Vec<PathBuf>) -> Self {
        self.history_paths.insert(agent.into(), paths);
        self
    }

    pub(crate) fn exclusive(&self, id: &str) -> Option<tokio::sync::OwnedRwLockWriteGuard<()>> {
        self.agents.get(id)?.access.clone().try_write_owned().ok()
    }

    /// Replace only the selected entry and preserve all other runtime leases.
    #[cfg(any(feature = "codex", feature = "claude"))]
    pub(crate) fn replace_one(&self, id: &str, candidate: &Self) -> (Self, Self) {
        let mut next = Self {
            agents: self.agents.clone(),
            history_paths: self.history_paths.clone(),
        };
        let mut retired = Self::default();
        let old = next
            .agents
            .insert(id.into(), candidate.agents[id].clone())
            .expect("registered agent");
        retired.agents.insert(id.into(), old);
        (next, retired)
    }

    pub(crate) fn reconfigure(
        &self,
        previous: &Settings,
        current: &Settings,
    ) -> Result<(Self, Self)> {
        let mut next = Self::from_settings(current)?;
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
                && previous.agents.get(id) == current.agents.get(id)
                // A changed primary home can invalidate an otherwise unchanged extra profile.
                && (!is_codex_profile(id) || next.agents.contains_key(id));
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
        let fresh = Self::from_settings(settings)?;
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
        let mut next = Self::default();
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
        let mut activity = entry.activity.lock().unwrap();
        if user_action || (!activity.in_use && activity.last_release.is_none()) {
            activity.warm_since = Instant::now();
        }
        if user_action {
            activity.last_release = None;
            activity.release_requested = false;
        }
        activity.in_use = true;
        Ok(guard)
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
