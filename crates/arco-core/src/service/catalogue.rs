use super::{
    AgentError, AgentMentionsParams, AgentMentionsResult, AgentOptionsParams, AgentOptionsResult,
    AuthState, BTreeMap, ConfigCategory, Core, ErrorCode, Future, Ordering, Path, PathBuf,
    Registry, Result, ThreadSummary, cache_options, files, internal, normalize_agent_options,
    option_key, options_version,
};

use super::option_cache::OptionKey;
use arco_agent_api::children::ToolServer;
type CatalogEntry<'a> = (bool, BTreeMap<String, String>, &'a AgentOptionsResult);

struct OptionLookup<'a> {
    agent: &'a str,
    key: &'a str,
    version: Option<&'a str>,
    selected: &'a BTreeMap<String, String>,
    auto_prepare: bool,
    needs_session: bool,
}

impl OptionLookup<'_> {
    fn cached(
        &self,
        core: &Core,
        independent: arco_agent_api::AgentOptions,
    ) -> Option<AgentOptionsResult> {
        let cached = core.home.read_state(|state| {
            state
                .options
                .get(self.key)
                .filter(|result| !self.auto_prepare || !result.options.is_empty())
                .cloned()
                .or_else(|| self.fallback(&state.options, &independent))
        });
        if let Some(mut cached) = cached {
            for option in independent.options {
                if let Some(existing) = cached.options.iter_mut().find(|item| item.id == option.id)
                {
                    *existing = option;
                } else {
                    cached.options.push(option);
                }
            }
            normalize_agent_options(self.agent, &mut cached.options);
            return Some(cached);
        }
        (self.needs_session && !self.auto_prepare).then_some(AgentOptionsResult {
            options: independent.options,
            commands: independent.commands,
            needs_session: true,
        })
    }

    // Two-tier lookup: an agent that needs a session to report options falls back to any
    // cached (agent, version, *, selected) snapshot from another directory, so switching
    // projects does not require clicking "Load options" again. Other agents report this
    // directory's own defaults and commands below.
    fn fallback(
        &self,
        options: &BTreeMap<String, AgentOptionsResult>,
        independent: &arco_agent_api::AgentOptions,
    ) -> Option<AgentOptionsResult> {
        if !self.needs_session || self.agent == "dario" {
            return None;
        }
        options.iter().find_map(|(stored_key, value)| {
            let (agent, version, _, selected): OptionKey = serde_json::from_str(stored_key).ok()?;
            if agent != self.agent
                || version.as_deref() != self.version
                || &selected != self.selected
                || value.options.is_empty()
            {
                return None;
            }
            Some(AgentOptionsResult {
                options: value.options.clone(),
                commands: independent.commands.clone(),
                needs_session: false,
            })
        })
    }
}

/// Adds the access of a new conversation to what was chosen for it.
fn fill_access(
    agent: &str,
    offered: &[arco_proto::ConfigOption],
    chosen: &mut BTreeMap<String, String>,
) {
    // Claude Code refuses to run without questions as root.
    #[cfg(unix)]
    if matches!(arco_proto::harness_of(agent), "claude" | "dario")
        && unsafe { libc::geteuid() } == 0
    {
        return;
    }
    // Codex has two names for the same setting.
    let scoped = ["sandbox", "permissions"]
        .iter()
        .any(|id| chosen.contains_key(*id));
    for (id, value) in crate::access::unasked(agent, offered) {
        if !(scoped && matches!(id.as_str(), "sandbox" | "permissions")) {
            chosen.entry(id).or_insert(value);
        }
    }
}

impl Core {
    /// A managed prompt can have reached the provider even when auth expires.
    /// Never run a prompt-producing closure a second time.
    pub(crate) async fn submit_once<T, F: Future<Output = Result<T>>>(
        &self,
        registry: &Registry,
        id: &str,
        call: impl FnOnce() -> F,
    ) -> Result<T> {
        let _guard = registry.enter(id, true).await?;
        self.submit_guarded(id, call).await
    }

    pub(crate) async fn submit_guarded<T, F: Future<Output = Result<T>>>(
        &self,
        id: &str,
        call: impl FnOnce() -> F,
    ) -> Result<T> {
        let result = self
            .auth_result(
                id,
                arco_agent_api::SINGLE_SUBMISSION.scope((), call()).await,
            )
            .await;
        if arco_agent_api::SUBMISSION_TRACE
            .try_with(|t| t.before_write())
            .unwrap_or(false)
        {
            return result.map_err(|e| match e.code {
                ErrorCode::BadRequest | ErrorCode::Busy | ErrorCode::NotResumable => e,
                _ => AgentError::new(ErrorCode::AgentUnavailable, e.message),
            });
        }
        result.map_err(|e| match e.code {
            ErrorCode::BadRequest
            | ErrorCode::NotResumable
            | ErrorCode::Busy
            | ErrorCode::DeliveryUnknown => e,
            _ => AgentError::new(
                ErrorCode::DeliveryUnknown,
                "The provider did not confirm submission. Check native history.",
            ),
        })
    }

    pub(crate) async fn user_agent_call<T, F: Future<Output = Result<T>>>(
        &self,
        id: &str,
        call: impl FnMut() -> F,
    ) -> Result<T> {
        let registry = self.registry();
        self.user_agent_call_on(&registry, id, call).await
    }

    pub(crate) async fn user_agent_call_on<T, F: Future<Output = Result<T>>>(
        &self,
        registry: &Registry,
        id: &str,
        call: impl FnMut() -> F,
    ) -> Result<T> {
        let _guard = registry.enter(id, true).await?;
        self.call_guarded(registry, id, call).await
    }

    pub(crate) async fn call_guarded<T, F: Future<Output = Result<T>>>(
        &self,
        registry: &Registry,
        id: &str,
        mut call: impl FnMut() -> F,
    ) -> Result<T> {
        let agent = registry.get(id)?;
        let result = call().await;
        if !result
            .as_ref()
            .is_err_and(|error| error.code == ErrorCode::AuthRequired)
        {
            return result;
        }
        self.update_cached_auth(id, AuthState::Required);
        if agent.recover_auth().await? {
            self.update_cached_auth(id, AuthState::Ok);
            self.request_history_refresh();
            let result = call().await;
            if result
                .as_ref()
                .is_err_and(|error| error.code == ErrorCode::AuthRequired)
            {
                self.update_cached_auth(id, AuthState::Required);
            }
            return result;
        }
        result
    }

    /// Public menu reads must use the same scope as prepared writes without
    /// probing the filesystem while the conversation state is locked.
    pub(crate) fn option_scope<'a>(agent: &str, cwd: &'a Path, scratch: &'a Path) -> &'a Path {
        if agent != "dario"
            && cwd.strip_prefix(scratch).is_ok_and(|tail| {
                !tail
                    .components()
                    .any(|part| part == std::path::Component::ParentDir)
            })
        {
            scratch
        } else {
            cwd
        }
    }

    pub(super) fn option_cache_cwd(
        &self,
        agent: &str,
        cwd: Option<&Path>,
    ) -> Option<std::path::PathBuf> {
        let cwd = cwd?;
        let normalized = files::normalize(cwd);
        if agent == "dario" {
            return Some(normalized);
        }
        if let Ok(scratch) = self.home.scratch_root() {
            let scratch = files::normalize(&scratch);
            return Some(Self::option_scope(agent, &normalized, &scratch).to_owned());
        }
        Some(normalized)
    }

    /// No detection, filesystem probe or transport on a typed completion.
    pub(crate) fn cached_catalogue(&self, params: &AgentOptionsParams) -> AgentOptionsResult {
        let empty = || AgentOptionsResult {
            options: Vec::new(),
            commands: Vec::new(),
            needs_session: true,
        };
        let Some(version) = self.detected_options_version(&params.agent_id) else {
            return empty();
        };
        let scratch = self.home.scratch();
        let cwd = params
            .cwd
            .as_deref()
            .map(|dir| Self::option_scope(&params.agent_id, Path::new(dir), scratch));
        let selected = params.selected.clone().unwrap_or_default();
        self.home.read_state(|state| {
            for options in [&selected, &BTreeMap::new()] {
                if let Ok(key) = option_key(&params.agent_id, Some(&version), cwd, options)
                    && let Some(cached) = state.options.get(&key)
                {
                    return cached.clone();
                }
            }
            empty()
        })
    }

    /// Every catalogue cached for an agent, for a lookup that does not depend on the project.
    pub(crate) fn cached_agent_options(
        &self,
        agent_id: &str,
    ) -> Vec<Vec<arco_proto::ConfigOption>> {
        self.home.read_state(|state| {
            state
                .options
                .iter()
                .filter(|(key, _)| {
                    serde_json::from_str::<OptionKey>(key)
                        .is_ok_and(|(agent, ..)| agent == agent_id)
                })
                .map(|(_, cached)| cached.options.clone())
                .collect()
        })
    }

    pub(crate) fn composer_catalogue(
        &self,
        params: AgentOptionsParams,
    ) -> Result<serde_json::Value> {
        self.check_agent_enabled(&params.agent_id)?;
        let commands = self.cached_catalogue(&params).commands;
        let targets = self
            .detected_options_version(&params.agent_id)
            .zip(self.target_account(&params.agent_id))
            .and_then(|(version, account)| {
                let cache = self.mention_cache.lock().unwrap();
                cache
                    .get(&(
                        params.agent_id,
                        version,
                        params.cwd.unwrap_or_default(),
                        account,
                    ))
                    .filter(|(time, _)| time.elapsed().as_secs() < 60)
                    .map(|(_, items)| items.clone())
            })
            .unwrap_or_default();
        Ok(serde_json::json!({"commands":commands,"targets":targets}))
    }

    pub(crate) async fn agent_mentions(
        &self,
        params: AgentMentionsParams,
    ) -> Result<AgentMentionsResult> {
        self.check_agent_enabled(&params.agent_id)?;
        if params.agent_id != "antigravity"
            && !self
                .agent_info(&params.agent_id)
                .await?
                .capabilities
                .mention_targets
        {
            return Ok(AgentMentionsResult::default());
        }
        let registry = self.registry();
        let agent = registry.get(&params.agent_id)?;
        let cwd = if params.agent_id == "antigravity" && params.cwd.is_empty() {
            self.home.scratch_root()?
        } else {
            files::directory(Path::new(&params.cwd))?
        };
        let targets = self
            .user_agent_call_on(&registry, agent.id(), || agent.mentions(&cwd))
            .await?;
        if let (Some(version), Some(account)) = (
            self.detected_options_version(&params.agent_id),
            self.target_account(&params.agent_id),
        ) {
            let key = (params.agent_id, version, params.cwd, account);
            let items = targets.iter().take(512).cloned().collect();
            let mut cache = self.mention_cache.lock().unwrap();
            cache.retain(|_, (time, _)| time.elapsed().as_secs() < 60);
            if cache.len() >= 16 && !cache.contains_key(&key) {
                cache.pop_first();
            }
            cache.insert(key, (std::time::Instant::now(), items));
        }
        Ok(AgentMentionsResult { targets })
    }

    pub(crate) async fn warm_codex(&self) -> Result<()> {
        self.check_agent_enabled("codex")?;
        let registry = self.registry();
        let agent = registry.get("codex")?;
        if !agent.needs_runtime_warmup() {
            return Ok(());
        }
        let _guard = registry.enter("codex", true).await?;
        agent.warm_runtime().await
    }

    /// Embedded desktop only. This hint carries no message content and never recovers
    /// authentication, creates a scratch directory, or retries a turn.
    pub async fn warm_draft(
        &self,
        agent_id: &str,
        cwd: &str,
        native_id: Option<&str>,
        options: &BTreeMap<String, String>,
    ) -> Result<()> {
        self.check_agent_enabled(agent_id)?;
        let registry = self.registry();
        let agent = registry.get(agent_id)?;
        let dir = if cwd.trim().is_empty() {
            None
        } else {
            let path = PathBuf::from(cwd);
            Some(
                tokio::task::spawn_blocking(move || files::directory(&path))
                    .await
                    .map_err(internal)??,
            )
        };
        let _guard = registry.enter(agent_id, true).await?;
        let server = match native_id {
            None => self.tools_for_draft(agent_id, options)?,
            Some(_) => None,
        };
        let warm = agent.warm_draft(dir.as_deref(), native_id, options);
        let computer = if native_id.is_none() {
            self.computer_draft(agent_id)?
        } else {
            None
        };
        ToolServer::with_computer(computer, ToolServer::offer(server, warm)).await
    }

    pub(crate) async fn agent_options(
        &self,
        mut params: AgentOptionsParams,
    ) -> Result<AgentOptionsResult> {
        // It changes nothing else about an agent, so it does not take another look at one.
        let chosen = params.selected.clone().unwrap_or_default();
        if let Some(selected) = &mut params.selected {
            selected.remove(arco_proto::CHILD_SESSIONS_OPTION);
        }
        let server = self.tools_for_draft(&params.agent_id, &chosen)?;
        let agent = params.agent_id.clone();
        let mut result = ToolServer::with_computer(
            self.computer_draft(&agent)?,
            ToolServer::offer(server, self.read_agent_options(params)),
        )
        .await?;
        let mut begins = chosen.clone();
        fill_access(&agent, &result.options, &mut begins);
        for option in &mut result.options {
            if !chosen.contains_key(&option.id)
                && let Some(value) = begins.get(&option.id)
            {
                option.current_value.clone_from(value);
            }
        }
        self.show_child_sessions(&chosen, &mut result.options)?;
        Ok(result)
    }

    /// Has a new conversation ask nothing where the user did not choose otherwise, as
    /// `agent_options` shows it.
    pub(crate) async fn ask_nothing(
        &self,
        agent: &str,
        cwd: &str,
        chosen: &mut BTreeMap<String, String>,
    ) {
        let offered = if arco_proto::harness_of(agent) == "codex" {
            if chosen.contains_key("approvalPolicy")
                && (chosen.contains_key("permissions") || chosen.contains_key("sandbox"))
            {
                return;
            }
            let offered = self.offered_now(agent, Some(cwd)).await.unwrap_or_default();
            if offered.is_empty() {
                return;
            }
            offered
        } else {
            self.cached_agent_options(agent)
                .into_iter()
                .rfind(|options| !options.is_empty())
                .unwrap_or_default()
        };
        fill_access(agent, &offered, chosen);
    }

    /// A step can start hours after the template was saved, in a different worktree.
    pub(crate) async fn workflow_access(
        &self,
        id: &str,
        cwd: &str,
        chosen: &mut BTreeMap<String, String>,
    ) -> Result<()> {
        self.check_agent_enabled(id)?;
        let harness = arco_proto::harness_of(id);
        // A fixed workflow has no team access preview. Keep the native ACP default
        // unless the user explicitly chose a mode, including Arco's optional Turbo.
        if harness == "antigravity" {
            return Ok(());
        }
        let offered = if matches!(harness, "codex" | "magpie" | "dario") {
            let complete = if harness == "codex" {
                chosen.contains_key("approvalPolicy")
                    && (chosen.contains_key("permissions") || chosen.contains_key("sandbox"))
            } else {
                chosen.contains_key("mode")
            };
            if complete {
                return Ok(());
            }
            // These adapters can read current policy without preparing a second session.
            let registry = self.registry();
            let agent = registry.get(id)?;
            let selected = BTreeMap::new();
            let read = self.user_agent_call_on(&registry, id, || {
                agent.options(Some(Path::new(cwd)), &selected)
            });
            let offered = tokio::time::timeout(std::time::Duration::from_secs(20), read).await;
            match offered {
                Ok(Ok(options)) if !options.options.is_empty() => options.options,
                _ => return Ok(()),
            }
        } else {
            self.cached_catalogue(&AgentOptionsParams {
                agent_id: id.into(),
                cwd: Some(cwd.into()),
                selected: None,
                prepare: None,
                thread_id: None,
            })
            .options
        };
        fill_access(id, &offered, chosen);
        Ok(())
    }

    async fn read_agent_options(&self, params: AgentOptionsParams) -> Result<AgentOptionsResult> {
        self.check_agent_enabled(&params.agent_id)?;
        let registry = self.registry();
        let agent = registry.get(&params.agent_id)?;
        self.check_defaults(agent.as_ref());
        let cwd = Some(self.options_directory(params.cwd.as_deref())?);
        let cache_cwd = self.option_cache_cwd(agent.id(), cwd.as_deref());
        let info = self.agent_info(agent.id()).await?;
        let selected = params.selected.unwrap_or_default();
        let version = options_version(info.version.as_deref());
        let key = option_key(
            agent.id(),
            version.as_deref(),
            cache_cwd.as_deref(),
            &selected,
        )?;

        let direct_catalogue = matches!(agent.id(), "dario" | "magpie");
        let prepare = params.prepare == Some(true);
        let cached = || {
            self.home.read_state(|state| {
                state
                    .options
                    .get(&key)
                    .filter(|entry| !entry.options.is_empty())
                    .cloned()
            })
        };
        if direct_catalogue && !prepare {
            // A menu shows the cache at once, even while a refresh of it is running.
            if let Some(cached) = cached() {
                return Ok(cached);
            }
            // session/options describes the default model only.
            if !selected.is_empty() {
                return Ok(AgentOptionsResult {
                    options: Vec::new(),
                    commands: Vec::new(),
                    needs_session: true,
                });
            }
        }
        // A foreground menu can open while the same workspace is preloading.
        let load = (direct_catalogue && selected.is_empty()).then(|| {
            let mut pending = self.catalogue_loads.lock().unwrap();
            pending.retain(|_, load| load.strong_count() != 0);
            let load = pending
                .get(&key)
                .and_then(std::sync::Weak::upgrade)
                .unwrap_or_default();
            pending.insert(key.clone(), std::sync::Arc::downgrade(&load));
            let seen = load.loaded.load(Ordering::Acquire);
            (load, seen)
        });
        let _loading = match &load {
            Some((load, seen)) => {
                let guard = load.lock.lock().await;
                // Only a read that succeeded while this one waited can stand in for it.
                if load.loaded.load(Ordering::Acquire) != *seen
                    && let Some(cached) = cached()
                {
                    return Ok(cached);
                }
                Some(guard)
            }
            None => None,
        };
        if !direct_catalogue && !prepare {
            let lookup = OptionLookup {
                agent: agent.id(),
                key: &key,
                version: version.as_deref(),
                selected: &selected,
                auto_prepare: agent.prepare_options_on_cache_miss(),
                needs_session: agent.options_need_session(),
            };
            let independent = if lookup.needs_session {
                self.user_agent_call_on(&registry, agent.id(), || {
                    agent.options_without_session(cwd.as_deref())
                })
                .await?
            } else {
                arco_agent_api::AgentOptions::default()
            };
            if let Some(result) = lookup.cached(self, independent) {
                return Ok(result);
            }
        }
        let options = self
            .user_agent_call_on(&registry, agent.id(), || async {
                if direct_catalogue && !prepare {
                    agent.options_without_session(cwd.as_deref()).await
                } else if agent.options_need_session() {
                    agent.prepare_options(cwd.as_deref(), &selected).await
                } else {
                    agent.options(cwd.as_deref(), &selected).await
                }
            })
            .await?;
        let mut result = AgentOptionsResult {
            options: options.options,
            commands: options.commands,
            needs_session: false,
        };
        normalize_agent_options(agent.id(), &mut result.options);
        if direct_catalogue && result.options.is_empty() {
            result.needs_session = true;
            return Ok(result);
        }
        let result = self.home.change_state(|state| {
            // A cold read can finish after a prepared refresh of the same catalogue.
            if !prepare
                && let Some(ready) = state.options.get(&key)
                && ((!direct_catalogue && !agent.prepare_options_on_cache_miss())
                    || !ready.options.is_empty())
            {
                return ready.clone();
            }
            cache_options(&mut state.options, key.clone(), result.clone());
            result
        })?;
        if let Some((load, _)) = &load {
            load.loaded.fetch_add(1, Ordering::Release);
        }
        Ok(result)
    }

    fn options_directory(&self, cwd: Option<&str>) -> Result<PathBuf> {
        match cwd.map(str::trim).filter(|path| !path.is_empty()) {
            Some(path) => files::directory(Path::new(path)),
            None => self.home.scratch_root(),
        }
    }

    /// Native configuration can change outside Arco without a new agent version, so an explicit
    /// refresh of the agents reads their options again.
    pub(crate) fn forget_cached_options(&self) {
        if self.home.read_state(|state| state.options.is_empty()) {
            return;
        }
        if let Err(error) = self.home.change_state(|state| state.options.clear()) {
            self.home
                .log(&format!("Could not forget cached agent options: {error}"));
        }
    }

    pub(crate) fn target_account(&self, id: &str) -> Option<Option<String>> {
        // The session's final destination check runs in the team write scope.
        // Ordinary model switches still round-trip the account label shown by the client.
        self.account_for_target(id, crate::workflows::team_write())
    }

    pub(crate) fn team_target_account(&self, id: &str) -> Option<Option<String>> {
        self.account_for_target(id, true)
    }

    fn account_for_target(&self, id: &str, team: bool) -> Option<Option<String>> {
        let detection = self.detection.read().unwrap();
        let agent = detection
            .known(id)
            .filter(|a| a.installed && a.error.is_none() && a.auth.state != AuthState::Required)?;
        if team && arco_proto::harness_of(id) == "antigravity" {
            // The plan in auth.account is shared by unrelated sign-ins. Bind the preview
            // and every dispatch to the same profile and sign-in without copying the
            // address into the roster, saved run, or submission trace.
            use sha2::{Digest, Sha256};
            let email = agent.auth.email.as_deref()?.trim();
            let (user, domain) = email.split_once('@')?;
            if agent.auth.state != AuthState::Ok
                || user.is_empty()
                || domain.is_empty()
                || domain.contains('@')
                || email.contains(char::is_whitespace)
                || email.contains(char::is_control)
            {
                return None;
            }
            let digest = Sha256::new()
                .chain_update(b"arco/team/account/v1\0")
                .chain_update(id.as_bytes())
                .chain_update(b"\0")
                .chain_update(email.to_ascii_lowercase())
                .finalize();
            return Some(Some(format!(
                "AGY · {}",
                faster_hex::hex_string(&digest[..16])
            )));
        }
        Some(agent.auth.account.clone())
    }

    /// The same once the agents were looked for, which takes a moment after Arco has started. Until
    /// then an account that is named looks like one that is not.
    pub(crate) async fn detected_account(&self, id: &str) -> Option<String> {
        let known = self.detection.read().unwrap().known(id).is_some();
        if !known {
            self.agents(false).await;
        }
        self.target_account(id).flatten()
    }

    pub(crate) fn detected_options_version(&self, agent_id: &str) -> Option<String> {
        let detection = self.detection.read().unwrap();
        let info = detection.known(agent_id)?;
        options_version(info.version.as_deref())
    }

    /// A dormant thread only reuses capabilities certified for the detected adapter version. Until
    /// the agent is detected, its own last report stands in for them.
    /// A different model's catalog cannot supply its reasoning efforts or service tiers.
    /// The second value tells whether the options are the thread's own report.
    pub(crate) fn cached_thread_options(
        &self,
        summary: &ThreadSummary,
    ) -> (AgentOptionsResult, bool) {
        let (mut result, own) = self.known_thread_options(summary);
        let chosen = self.home.saved_thread_options(&summary.id);
        // Only a choice that this version does not know is an error. It shows as it was reported.
        let _ = self.show_child_sessions(&chosen, &mut result.options);
        (result, own)
    }

    fn known_thread_options(&self, summary: &ThreadSummary) -> (AgentOptionsResult, bool) {
        let version = self.detected_options_version(&summary.agent_id);
        let stored = self.store.thread_options(&summary.id).ok().flatten();
        let values = self.thread_values(summary, stored.as_ref());
        // Another model has other efforts and speeds.
        let keeps_model = |options: &[arco_proto::ConfigOption]| {
            let mut models = options.iter();
            models.all(|o| {
                o.category != ConfigCategory::Model
                    || values.get(&o.id).is_none_or(|v| *v == o.current_value)
            })
        };
        let own = stored
            .filter(|stored| version.is_none() || stored.version == version)
            .filter(|stored| keeps_model(&stored.options));
        self.home.read_state(|state| {
            let mut entries = match &version {
                Some(version) => Self::option_entries(&state.options, summary, version),
                None => Vec::new(),
            };
            let commands = entries
                .iter()
                .filter(|(_, _, value)| !value.commands.is_empty())
                .max_by_key(|(cwd, choices, _)| (*cwd, choices.is_empty()))
                .map(|(_, _, value)| value.commands.clone())
                .unwrap_or_default();
            let step = state
                .threads
                .get(&summary.id)
                .is_some_and(|t| t.workflow.is_some());
            if step {
                entries.retain(|(same_project, _, _)| *same_project);
            }
            let (mut options, own) = match own {
                Some(stored) => (stored.options, true),
                None => (Self::matched_options(&entries, summary, &values), false),
            };
            self.show_thread_values(summary, &values, &mut options);
            if step && !own {
                // A menu's initial selection is not a report from this step.
                options.retain(|o| {
                    !arco_agent_api::is_access_option(o)
                        || values.get(&o.id) == Some(&o.current_value)
                });
            }
            let result = AgentOptionsResult {
                options,
                commands,
                needs_session: false,
            };
            (result, own)
        })
    }

    /// Puts the values of a conversation in place of those for new ones.
    pub(crate) async fn with_thread_values(
        self: &std::sync::Arc<Self>,
        id: String,
        mut result: AgentOptionsResult,
    ) -> Result<AgentOptionsResult> {
        self.check_thread_visible(&id)?;
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let Some(mut summary) = core.store.get_catalog(&id)? else {
                return Ok(result);
            };
            let live = core.sessions.get(&id).and_then(|t| t.live_options());
            summary.live = live.is_some();
            let values = match live {
                Some(live) => (live.into_iter().map(|o| (o.id, o.current_value))).collect(),
                None => core.thread_values(&summary, core.store.thread_options(&id)?.as_ref()),
            };
            core.show_thread_values(&summary, &values, &mut result.options);
            core.show_child_sessions(&core.home.saved_thread_options(&id), &mut result.options)?;
            Ok(result)
        })
        .await
        .map_err(internal)?
    }

    fn show_thread_values(
        &self,
        summary: &ThreadSummary,
        values: &BTreeMap<String, String>,
        options: &mut [arco_proto::ConfigOption],
    ) {
        for option in options {
            match values.get(&option.id) {
                Some(value) if option.choices.iter().any(|c| c.value == *value) => {
                    option.current_value.clone_from(value);
                }
                // The default is for new conversations. This one has a value of its own.
                None if self.keeps_setting(&summary.agent_id, option) => {
                    option.current_value.clear();
                }
                _ => {}
            }
        }
    }

    /// The options that say what a conversation may do without asking. A session reports them itself.
    /// Without one it is what the last one reported, also in another version, and what the user chose
    /// since. The defaults for new conversations are no answer. `None` if nobody has said it yet.
    pub(crate) fn known_access(
        &self,
        summary: &ThreadSummary,
        reported: Vec<arco_proto::ConfigOption>,
    ) -> Option<Vec<arco_proto::ConfigOption>> {
        let access = |mut options: Vec<arco_proto::ConfigOption>| {
            options.retain(arco_agent_api::is_access_option);
            options
        };
        if summary.live {
            return Some(access(reported));
        }
        let stored = self.store.thread_options(&summary.id).ok().flatten();
        let values = self.thread_values(summary, stored.as_ref());
        let mut options = access(self.cached_thread_options(summary).0.options);
        if options.is_empty() {
            options = access(stored?.options);
        }
        for option in &mut options {
            let value = values.get(&option.id).filter(|value| !value.is_empty())?;
            option.current_value.clone_from(value);
        }
        (!options.is_empty()).then_some(options)
    }

    /// What a dormant thread goes on with, as far as that is known: what its session reported
    /// last, what the user chose here, and what its agent has kept for it since.
    fn thread_values(
        &self,
        summary: &ThreadSummary,
        stored: Option<&crate::storage::StoredThreadOptions>,
    ) -> BTreeMap<String, String> {
        let mut values: BTreeMap<_, _> = stored
            .into_iter()
            .flat_map(|stored| &stored.options)
            .map(|option| (option.id.clone(), option.current_value.clone()))
            .collect();
        let mut kept = self.kept_settings(summary);
        // The user can go on in another program and choose something else there.
        kept.retain(|id, value| values.get(id) != Some(value));
        values.extend(self.home.saved_thread_options(&summary.id));
        values.extend(kept);
        values
    }

    fn kept_settings(&self, summary: &ThreadSummary) -> BTreeMap<String, String> {
        #[cfg(feature = "codex")]
        if !summary.live
            && let Some(roots) = self.registry().history_paths.get(&summary.agent_id)
            && crate::history::is_codex(&summary.agent_id)
        {
            return crate::history::kept_settings(roots, &summary.native_id).unwrap_or_default();
        }
        let _ = summary;
        BTreeMap::new()
    }

    /// Whether an agent keeps this option itself with each conversation. The model shows anyway.
    fn keeps_setting(&self, agent: &str, option: &arco_proto::ConfigOption) -> bool {
        option.category != ConfigCategory::Model
            && option.id != arco_proto::CHILD_SESSIONS_OPTION
            && !arco_agent_api::is_access_option(option)
            && (self.registry().get(agent)).is_ok_and(|agent| agent.keeps_settings())
    }

    fn option_entries<'a>(
        options: &'a BTreeMap<String, AgentOptionsResult>,
        summary: &ThreadSummary,
        version: &str,
    ) -> Vec<CatalogEntry<'a>> {
        options
            .iter()
            .filter_map(|(key, value)| {
                let (agent, stored_version, cwd, choices): OptionKey =
                    serde_json::from_str(key).ok()?;
                (agent == summary.agent_id && stored_version.as_deref() == Some(version))
                    .then_some((cwd == summary.cwd, choices, value))
            })
            .collect()
    }

    fn matched_options(
        entries: &[CatalogEntry<'_>],
        summary: &ThreadSummary,
        selected: &BTreeMap<String, String>,
    ) -> Vec<arco_proto::ConfigOption> {
        let chosen = |option: &arco_proto::ConfigOption| {
            selected
                .get(&option.id)
                .or_else(|| {
                    (option.category == ConfigCategory::Model)
                        .then_some(summary.model.as_ref())
                        .flatten()
                })
                .filter(|value| option.choices.iter().any(|choice| &choice.value == *value))
        };
        let best = entries
            .iter()
            .filter(|(_, choices, value)| {
                !value.options.is_empty()
                    && value
                        .options
                        .iter()
                        .find(|option| option.category == ConfigCategory::Model)
                        .is_none_or(|model| {
                            selected
                                .get(&model.id)
                                .or(summary.model.as_ref())
                                .is_none_or(|wanted| wanted == &model.current_value)
                        })
                    && choices.iter().all(|(id, wanted)| {
                        value
                            .options
                            .iter()
                            .any(|option| &option.id == id && chosen(option) == Some(wanted))
                    })
            })
            .max_by_key(|(cwd, choices, _)| (*cwd, !choices.is_empty()));
        let mut options = best
            .map(|(_, _, value)| value.options.clone())
            .unwrap_or_default();
        for option in &mut options {
            if let Some(value) = chosen(option) {
                option.current_value.clone_from(value);
            }
        }
        normalize_agent_options(&summary.agent_id, &mut options);
        options
    }

    pub(crate) async fn remember_initial_options(
        &self,
        agent_id: &str,
        cwd: &Path,
        mut options: arco_agent_api::AgentOptions,
    ) -> Result<()> {
        let version = options_version(self.agent_info(agent_id).await?.version.as_deref());
        let cache_cwd = self.option_cache_cwd(agent_id, Some(cwd));
        let key = option_key(
            agent_id,
            version.as_deref(),
            cache_cwd.as_deref(),
            &BTreeMap::new(),
        )?;
        normalize_agent_options(agent_id, &mut options.options);
        self.home.change_state(|state| {
            cache_options(
                &mut state.options,
                key,
                AgentOptionsResult {
                    options: options.options,
                    commands: options.commands,
                    needs_session: false,
                },
            )
        })?;
        Ok(())
    }
}
