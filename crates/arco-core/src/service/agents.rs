use super::{
    AgentError, AgentInfo, AgentState, AppInfo, Arc, AuthState, AuthenticateParams,
    AuthenticateResult, BTreeMap, BTreeSet, Core, ErrorCode, PROTOCOL_VERSION, RateLimit, Result,
    ServerEvent, now, rate_limits, snapshots,
};

#[derive(Default)]
struct DetectionBatch {
    tasks: tokio::task::JoinSet<AgentInfo>,
    agents: Vec<AgentInfo>,
    disabled_ids: BTreeSet<String>,
    seed_map: BTreeMap<String, AgentInfo>,
}

impl Core {
    pub(crate) fn app_info(&self, remote_client: bool) -> AppInfo {
        AppInfo {
            relay_actions_v1: false,
            version: env!("CARGO_PKG_VERSION").into(),
            protocol_version: PROTOCOL_VERSION,
            platform: std::env::consts::OS.into(),
            hostname: std::env::var("COMPUTERNAME")
                .or_else(|_| std::env::var("HOSTNAME"))
                .unwrap_or_else(|_| "localhost".into()),
            home_dir: self.home.user_home().to_string_lossy().into_owned(),
            data_dir: self.home.root().to_string_lossy().into_owned(),
            remote_client,
        }
    }

    pub(crate) fn check_agent_enabled(&self, id: &str) -> Result<()> {
        if self
            .home
            .settings_snapshot()
            .agents
            .get(id)
            .is_some_and(|config| !config.enabled)
        {
            return Err(AgentError::new(
                ErrorCode::AgentUnavailable,
                format!("Agent is disabled: {id}"),
            ));
        }
        Ok(())
    }

    pub async fn agents(&self, refresh: bool) -> Vec<AgentInfo> {
        if !refresh && let Some(agents) = self.detection.read().unwrap().agents.as_ref() {
            return self.current_auth(agents.clone());
        }
        let seen = refresh.then(|| self.detection.read().unwrap().last_refresh.clone());
        let guard = self.detection_refresh.lock().await;
        let refresh = seen.is_some_and(|seen| {
            let detection = self.detection.read().unwrap();
            // A settings change resets the stamp. Never reuse a retired registry's probes.
            detection.last_refresh.as_ref().is_none_or(|current| {
                seen.as_ref()
                    .is_some_and(|prior| Arc::ptr_eq(prior, current))
            })
        });
        self.agents_with_lock(refresh, guard).await
    }

    async fn agents_with_lock(
        &self,
        refresh: bool,
        _lock: tokio::sync::MutexGuard<'_, ()>,
    ) -> Vec<AgentInfo> {
        if !refresh {
            if let Some(agents) = self.detection.read().unwrap().agents.as_ref() {
                return self.current_auth(agents.clone());
            }
        } else {
            self.refresh_registry().await;
        }

        let previous = self
            .detection
            .read()
            .unwrap()
            .agents
            .clone()
            .unwrap_or_default();
        let initial = previous.is_empty();
        let mut batch = self.start_detection(previous).await;
        let stream_progress = !refresh
            && initial
            && batch.tasks.len() > 1
            && batch.seed_map.values().any(|info| info.installed);
        if stream_progress {
            self.publish_detection_progress(&batch);
        }
        while let Some(result) = batch.tasks.join_next().await {
            match result {
                Ok(info) => {
                    if stream_progress && !batch.tasks.is_empty() && info.installed {
                        batch.seed_map.insert(info.id.clone(), info.clone());
                        self.publish_detection_progress(&batch);
                    }
                    batch.agents.push(info);
                }
                Err(error) => self.home.log(&format!("Agent detection failed: {error}")),
            }
        }
        self.finish_detection(batch.agents, batch.disabled_ids, refresh)
    }

    async fn refresh_registry(&self) {
        let settings = self.home.settings_snapshot();
        let registry = self.registry();
        let refreshed = tokio::task::spawn_blocking(move || registry.refresh_missing(&settings))
            .await
            .unwrap_or_else(|error| std::panic::resume_unwind(error.into_panic()));
        if let Ok(Some((next, retired))) = refreshed {
            retired.retire();
            *self.registry.write().unwrap() = Arc::new(next);
            self.registry_changed.send_replace(());
            tokio::spawn(async move { retired.shutdown().await });
        }
    }

    async fn start_detection(&self, previous: Vec<AgentInfo>) -> DetectionBatch {
        let mut batch = DetectionBatch::default();
        let registry = self.registry();
        let mut snapshots = snapshots(&registry, &previous).await;
        snapshots.extend(
            previous
                .into_iter()
                .map(|info| (info.id.clone(), Some(info))),
        );
        for agent in registry.all() {
            let previous = snapshots.remove(agent.id()).flatten();
            if self.check_agent_enabled(agent.id()).is_err() {
                let info = previous.unwrap_or_else(|| crate::registry::disabled_info(agent.id()));
                let entry = AgentInfo {
                    error: info.error.filter(|msg| msg != "Disabled in settings"),
                    rate_limits: Vec::new(),
                    rate_limits_updated_at: None,
                    rate_limits_source: None,
                    rate_limits_external: false,
                    ..info
                };
                batch.disabled_ids.insert(entry.id.clone());
                batch.seed_map.insert(entry.id.clone(), entry.clone());
                batch.agents.push(entry);
                continue;
            }
            if let Some(snapshot) = previous {
                batch.seed_map.insert(snapshot.id.clone(), snapshot);
            }
            let agent = agent.clone();
            let Ok(guard) = registry.enter(agent.id(), true).await else {
                continue;
            };
            batch.tasks.spawn(async move {
                let _guard = guard;
                agent.info().await
            });
        }
        batch
    }

    fn publish_detection_progress(&self, batch: &DetectionBatch) {
        let mut seeded: Vec<_> = batch.seed_map.values().cloned().collect();
        for info in &mut seeded {
            if !batch.disabled_ids.contains(&info.id) {
                self.merge_agent_rate_limits(info);
            }
        }
        let seeded = self.current_auth(seeded);
        self.publish(ServerEvent::AgentsUpdated { agents: seeded });
    }

    fn finish_detection(
        &self,
        mut agents: Vec<AgentInfo>,
        disabled_ids: BTreeSet<String>,
        refresh: bool,
    ) -> Vec<AgentInfo> {
        agents.sort_by(|left, right| left.id.cmp(&right.id));
        let mut agents = self.current_auth(agents);
        let mut detection = self.detection.write().unwrap();
        for info in &mut agents {
            let disabled = disabled_ids.contains(&info.id);
            if !disabled {
                self.apply_agent_rate_limits(info, &detection.external_rate_limits);
            }
            if detection.pending_rate_limits.remove(&info.id) {
                self.publish(ServerEvent::AgentChanged {
                    agent: info.clone(),
                });
            }
        }
        if refresh {
            detection.last_refresh = Some(Arc::new(()));
        }
        detection.agents = Some(agents.clone());
        self.publish(ServerEvent::AgentsUpdated {
            agents: agents.clone(),
        });
        agents
    }

    fn merge_agent_rate_limits(&self, info: &mut AgentInfo) {
        // Exclusive so the compare-and-save of the native snapshot cannot interleave.
        #[allow(clippy::readonly_write_lock)]
        let detection = self.detection.write().unwrap();
        self.apply_agent_rate_limits(info, &detection.external_rate_limits);
    }

    fn apply_agent_rate_limits(&self, info: &mut AgentInfo, external: &rate_limits::Feed) {
        let cached = self
            .home
            .read_state(|state| state.agents.get(&info.id).cloned())
            .unwrap_or_default();
        let observed_at = info.rate_limits_updated_at.unwrap_or_else(now);
        let (native_limits, native_updated_at) = if !info.rate_limits.is_empty()
            && !info.rate_limits_external
            && info.rate_limits_source.is_none()
            && Some(observed_at) >= cached.rate_limits_updated_at
            && self.save_agent_rate_limits(&info.id, &info.rate_limits, observed_at)
        {
            (std::mem::take(&mut info.rate_limits), Some(observed_at))
        } else {
            (cached.rate_limits, cached.rate_limits_updated_at)
        };
        rate_limits::resolve(
            info,
            native_limits,
            native_updated_at,
            external.get(&info.id),
        );
    }

    pub(crate) fn reload_external_rate_limits(&self, next: rate_limits::Feed) {
        let mut detection = self.detection.write().unwrap();
        if detection.external_rate_limits == next {
            return;
        }
        detection.external_rate_limits = next;
        let detection = &mut *detection;
        let Some(agents) = detection.agents.as_mut() else {
            return;
        };
        let mut changed = false;
        for agent in agents.iter_mut() {
            if self.check_agent_enabled(&agent.id).is_err() {
                continue;
            }
            let before = agent.clone();
            agent.rate_limits.clear();
            agent.rate_limits_updated_at = None;
            agent.rate_limits_source = None;
            agent.rate_limits_external = false;
            self.apply_agent_rate_limits(agent, &detection.external_rate_limits);
            changed |= *agent != before;
        }
        if changed {
            self.publish(ServerEvent::AgentsUpdated {
                agents: agents.clone(),
            });
        }
    }

    pub(crate) fn record_agent_rate_limits(&self, agent_id: &str, limits: Vec<RateLimit>) {
        if limits.is_empty() || self.check_agent_enabled(agent_id).is_err() {
            return;
        }
        let mut detection = self.detection.write().unwrap();
        let observed_at = now();
        if !self.save_agent_rate_limits(agent_id, &limits, observed_at) {
            return;
        }
        let detection = &mut *detection;
        if let Some(agents) = detection.agents.as_mut()
            && let Some(agent) = agents.iter_mut().find(|agent| agent.id == agent_id)
        {
            let before = agent.clone();
            rate_limits::resolve(
                agent,
                limits,
                Some(observed_at),
                detection.external_rate_limits.get(agent_id),
            );
            if *agent != before {
                self.publish(ServerEvent::AgentChanged {
                    agent: agent.clone(),
                });
                self.publish(ServerEvent::AgentsUpdated {
                    agents: agents.clone(),
                });
            }
            return;
        }
        detection.pending_rate_limits.insert(agent_id.into());
    }

    fn save_agent_rate_limits(
        &self,
        agent_id: &str,
        limits: &[RateLimit],
        observed_at: i64,
    ) -> bool {
        let result = self.home.change_state(|state| {
            state.agents.insert(
                agent_id.into(),
                AgentState {
                    rate_limits: limits.to_vec(),
                    rate_limits_updated_at: Some(observed_at),
                },
            );
        });
        if let Err(error) = result {
            self.home.log(&format!(
                "Could not save rate limits for {agent_id}: {error}"
            ));
            return false;
        }
        true
    }

    fn current_auth(&self, mut agents: Vec<AgentInfo>) -> Vec<AgentInfo> {
        for info in &mut agents {
            if let Ok(agent) = self.registry().get(&info.id)
                && let Some(auth) = agent
                    .process_auth()
                    .filter(|auth| *auth != AuthState::Unknown)
            {
                info.auth.state = auth;
            }
        }
        agents
    }

    pub(crate) async fn agent_info(&self, id: &str) -> Result<AgentInfo> {
        if let Some(info) = self
            .detection
            .read()
            .unwrap()
            .agents
            .as_ref()
            .and_then(|agents| agents.iter().find(|agent| agent.id == id).cloned())
        {
            return Ok(self.current_auth(vec![info]).pop().unwrap());
        }
        if let Ok(guard) = self.detection_refresh.try_lock() {
            return self
                .agents_with_lock(false, guard)
                .await
                .into_iter()
                .find(|agent| agent.id == id)
                .ok_or_else(|| {
                    AgentError::new(
                        ErrorCode::AgentUnavailable,
                        format!("Agent unavailable: {id}"),
                    )
                });
        }
        if self.check_agent_enabled(id).is_err() {
            let info = self
                .registry()
                .get(id)
                .ok()
                .and_then(|agent| agent.snapshot())
                .unwrap_or_else(|| crate::registry::disabled_info(id));
            return Ok(info);
        }
        let registry = self.registry();
        let agent = registry.get(id)?;
        let _guard = registry.enter(id, true).await?;
        let mut info = agent.info().await;
        self.merge_agent_rate_limits(&mut info);
        Ok(self.current_auth(vec![info]).pop().unwrap())
    }

    pub async fn authenticate(&self, params: AuthenticateParams) -> Result<AuthenticateResult> {
        self.check_agent_enabled(&params.agent_id)?;
        let registry = self.registry();
        let agent = registry.get(&params.agent_id)?;
        let result = {
            let _guard = registry.enter(&params.agent_id, true).await?;
            agent.authenticate(&params.method_id).await
        };
        let result = self.auth_result(&params.agent_id, result).await?;
        self.request_history_refresh();
        if !crate::history::is_codex(&params.agent_id)
            && result.url.is_none()
            && result.code.is_none()
        {
            self.set_agent_auth(&params.agent_id, AuthState::Ok).await;
        }
        Ok(result)
    }

    pub(crate) async fn auth_result<T>(&self, id: &str, result: Result<T>) -> Result<T> {
        if result
            .as_ref()
            .is_err_and(|error| error.code == ErrorCode::AuthRequired)
        {
            self.set_agent_auth(id, AuthState::Required).await;
        }
        result
    }

    pub(crate) async fn set_agent_auth(&self, id: &str, state: AuthState) {
        let _refresh = self.detection_refresh.lock().await;
        self.update_cached_auth(id, state);
    }

    pub(super) fn update_cached_auth(&self, id: &str, state: AuthState) {
        let mut cache = self.detection.write().unwrap();
        let Some(agents) = cache.agents.as_mut() else {
            return;
        };
        if let Some(agent) = agents.iter_mut().find(|agent| agent.id == id) {
            if agent.auth.state == state {
                return;
            }
            agent.auth.state = state;
            self.publish(ServerEvent::AgentsUpdated {
                agents: agents.clone(),
            });
        }
    }
}
