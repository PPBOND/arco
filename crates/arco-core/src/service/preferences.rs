use super::{
    AgentError, Core, Detection, ErrorCode, Registry, Result, Settings, SettingsUpdateParams,
};
#[cfg(any(feature = "claude", feature = "codex", feature = "pi"))]
use crate::service_keys::{Keys, ServiceKeys};
#[cfg(any(feature = "claude", feature = "codex"))]
use arco_proto::rpc::{McpKeysParams, McpKeysResult};
use serde_json::Value;
#[cfg(any(feature = "claude", feature = "codex"))]
use std::collections::BTreeMap;

fn busy() -> AgentError {
    AgentError::new(
        ErrorCode::Busy,
        "Wait for active agent work before editing launch settings",
    )
}

// The native editor sends one replacement array for each agent. A new entry also carries the
// default enabled flag. Never take this shortcut for a binary or account change.
fn mcp_targets(patch: &Value, settings: &Settings) -> Option<Vec<String>> {
    let agents = patch.get("agents")?.as_object()?;
    if agents.is_empty() || patch.get("customAcpAgents").is_some() {
        return None;
    }
    let only_servers = |(id, change): (&String, &Value)| {
        let fields = change.as_object()?;
        let known = fields.iter().all(|(k, v)| {
            k == "mcpServers" || (k == "enabled" && v == true && !settings.agents.contains_key(id))
        });
        (fields.contains_key("mcpServers") && known).then(|| id.clone())
    };
    agents.iter().map(only_servers).collect()
}

fn launches_differ(previous: &Settings, current: &Settings) -> bool {
    use crate::registry::launch_of;
    previous.custom_acp_agents != current.custom_acp_agents
        || previous
            .agents
            .keys()
            .chain(current.agents.keys())
            .any(|id| launch_of(previous, id) != launch_of(current, id))
}

/// Whether an agent got another name. A name that cannot be shown is refused.
fn check_names(previous: &Settings, current: &Settings) -> Result<bool> {
    let name = |settings: &Settings, id: &str| settings.agents.get(id)?.name.clone();
    let mut changed = false;
    for id in current.agents.keys().chain(previous.agents.keys()) {
        let name = (name(previous, id), name(current, id));
        if name.0 != name.1 {
            changed = true;
            if let Some(name) = &name.1 {
                super::accounts::checked_name(name)?;
            }
        }
    }
    Ok(changed)
}

/// Agents that start again with other settings, held so that nothing begins on the old ones.
struct Swap {
    next: Registry,
    retired: Registry,
    leases: Vec<tokio::sync::OwnedRwLockWriteGuard<()>>,
    /// Only the MCP servers of these agents changed, so what is known about the programs stays.
    servers_only: bool,
}

impl Core {
    pub(crate) async fn update_settings(&self, params: SettingsUpdateParams) -> Result<Settings> {
        self.update_settings_if(params, |_| Ok(())).await
    }

    /// Check choices made before a download under the same lock as the registry swap.
    pub(super) async fn update_settings_if(
        &self,
        params: SettingsUpdateParams,
        check: impl FnOnce(&Settings) -> Result<()>,
    ) -> Result<Settings> {
        let agents_changed =
            params.patch.get("agents").is_some() || params.patch.get("customAcpAgents").is_some();
        let refresh = self.detection_refresh.lock().await;
        let registry = self.registry();
        let snapshot = self.home.settings_snapshot();
        check(&snapshot)?;
        let targets = mcp_targets(&params.patch, &snapshot);
        let updated = super::Home::merged_settings(&snapshot, params.patch)?;
        crate::voice::validate_settings(&snapshot.voice, &updated.voice)?;
        let voice_changed = crate::voice::engine_changed(&snapshot.voice, &updated.voice);
        let renamed = check_names(&snapshot, &updated)?;
        let swap = if agents_changed && launches_differ(&snapshot, &updated) {
            crate::registry::validate_change(&snapshot, &updated)?;
            #[cfg(any(feature = "claude", feature = "codex"))]
            self.check_mcp_keys(&snapshot, &updated).await?;
            #[cfg(feature = "codex")]
            for (id, cfg) in &updated.agents {
                if Some(cfg) != snapshot.agents.get(id) {
                    crate::mcp::check_native(self.home.user_home(), id, &snapshot, &updated)
                        .await?;
                }
            }
            let replaced = match targets.as_deref() {
                #[cfg(any(feature = "codex", feature = "claude"))]
                Some(ids) => registry.replace_mcp(ids, &updated)?,
                _ => registry.reconfigure(&snapshot, &updated)?,
            };
            Some(self.prepare_swap(replaced, targets.as_deref()).await?)
        } else {
            None
        };
        self.home.commit_settings(&snapshot, &updated)?;
        if snapshot.computer_use && !updated.computer_use {
            self.revoke_computer.send_replace(());
        }
        #[cfg(any(feature = "claude", feature = "codex"))]
        self.forget_mcp_keys(&snapshot, &updated).await;
        match swap {
            Some(swap) => {
                self.install_swap(&registry, swap).await;
                drop(refresh);
            }
            None if renamed => {
                drop(refresh);
                self.rename_agents().await;
            }
            None => {}
        }
        if voice_changed {
            self.voice.unload().await;
        }
        // Another client can have changed more by now, and an older answer would hide that again.
        Ok(self.home.settings())
    }

    /// Validates the entire candidate before detaching any idle session.
    async fn prepare_swap(
        &self,
        (next, retired): (Registry, Registry),
        targets: Option<&[String]>,
    ) -> Result<Swap> {
        for id in targets.into_iter().flatten() {
            if self.sessions.agent_busy(id) || !self.sessions.prepare_cli_switch(id).await? {
                return Err(busy());
            }
        }
        let mut leases = Vec::new();
        for agent in retired.all() {
            let id = agent.id();
            self.end_sign_in(id).await;
            leases.push(retired.exclusive(id).ok_or_else(busy)?);
            if self.sessions.agent_busy(id) || (targets.is_some() && self.sessions.has_live(id)) {
                return Err(busy());
            }
        }
        Ok(Swap {
            next,
            retired,
            leases,
            servers_only: targets.is_some(),
        })
    }

    async fn install_swap(&self, registry: &Registry, swap: Swap) {
        let Swap {
            next,
            retired,
            leases,
            servers_only,
        } = swap;
        let changed: std::collections::BTreeSet<_> = retired
            .all()
            .map(|a| a.id().to_owned())
            .chain(
                next.all()
                    .filter(|a| registry.get(a.id()).is_err())
                    .map(|a| a.id().to_owned()),
            )
            .collect();
        retired.retire();
        self.install_registry(next);
        drop(leases);
        tokio::spawn(async move { retired.shutdown().await });
        let mut retained = Vec::new();
        if !servers_only {
            let mut detection = self.detection.write().unwrap();
            retained = detection.agents.take().unwrap_or_default();
            retained.retain(|info| !changed.contains(&info.id) && info.error.is_none());
            *detection = Detection {
                external_rate_limits: std::mem::take(&mut detection.external_rate_limits),
                ..Detection::default()
            };
        }
        self.registry_changed.send_replace(());
        let changed: Vec<_> = changed.iter().map(String::as_str).collect();
        self.forget_agent_options(&changed);
        if !servers_only {
            self.redetect_changed(retained).await;
        }
    }

    /// Changes the stored keys on a thread that may wait for the disk and for other writers.
    #[cfg(any(feature = "claude", feature = "codex", feature = "pi"))]
    pub(super) async fn change_keys<T: Send + 'static>(
        &self,
        change: impl FnOnce(&mut Keys) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let keys = ServiceKeys::in_folder(self.home.root());
        tokio::task::spawn_blocking(move || keys.change(change))
            .await
            .map_err(crate::internal)?
    }

    /// Whether the servers in new settings can all get their keys.
    #[cfg(any(feature = "claude", feature = "codex"))]
    async fn check_mcp_keys(&self, old: &Settings, new: &Settings) -> Result<()> {
        let keys = ServiceKeys::in_folder(self.home.root());
        let keys = tokio::task::spawn_blocking(move || keys.read()).await;
        // An agent that starts now cannot read them either, and nothing clashes without a key.
        let keys = keys.map_err(crate::internal)?.unwrap_or_default();
        crate::mcp::check_clashes((old, &keys), (new, &keys)).map_err(crate::bad_request)
    }

    /// Nothing shows the keys of a server that no agent has any more, so they go with it.
    #[cfg(any(feature = "claude", feature = "codex"))]
    async fn forget_mcp_keys(&self, old: &Settings, new: &Settings) {
        let gone = crate::mcp::gone(old, new);
        if gone.is_empty() {
            return;
        }
        let forgotten = self.change_keys(move |keys| {
            gone.iter().for_each(|server| keys.forget(server));
            Ok(())
        });
        if let Err(error) = forgotten.await {
            self.home
                .log(&format!("The keys of a removed MCP server stay: {error}"));
        }
    }

    /// Keeps keys of an MCP server, or forgets them when they are empty, and has the agents that
    /// use the server start again with them.
    #[cfg(any(feature = "claude", feature = "codex"))]
    pub(crate) async fn set_mcp_keys(&self, params: McpKeysParams) -> Result<McpKeysResult> {
        crate::mcp::check_keys(&params).map_err(crate::bad_request)?;
        let refresh = self.detection_refresh.lock().await;
        let settings = self.home.settings_snapshot();
        let uses = |servers: &Vec<arco_proto::rpc::McpServer>| {
            let named = |name: &str| name.eq_ignore_ascii_case(&params.server);
            let mut servers = servers.iter();
            servers.any(|server| server.enabled && named(&server.name))
        };
        let agents = settings.agents.iter();
        let ids: Vec<_> = agents
            .filter(|(_, agent)| agent.mcp_servers.as_ref().is_some_and(uses))
            .map(|(id, _)| id.clone())
            .filter(|id| self.registry().get(id).is_ok())
            .collect();
        let owner = crate::mcp::owner(&params.server);
        let before = {
            let (settings, owner) = (settings.clone(), owner.clone());
            self.change_keys(move |keys| {
                let before = keys.clone();
                for (name, key) in &params.keys {
                    keys.set(&owner, name, Some(key.trim()).filter(|key| !key.is_empty()))?;
                }
                crate::mcp::check_clashes((&settings, &before), (&settings, keys))
                    .map_err(crate::bad_request)?;
                Ok(before)
            })
            .await?
        };
        if !ids.is_empty() {
            let registry = self.registry();
            let swap = match registry.replace_mcp(&ids, &settings) {
                Ok(replaced) => self.prepare_swap(replaced, Some(&ids)).await,
                Err(error) => Err(error),
            };
            match swap {
                Ok(swap) => self.install_swap(&registry, swap).await,
                Err(error) => {
                    let restored = self.change_keys(move |keys| {
                        keys.restore(&owner, &before);
                        Ok(())
                    });
                    let _ = restored.await;
                    return Err(error);
                }
            }
        }
        drop(refresh);
        Ok(self.mcp_keys())
    }

    /// Which variables of which MCP server have a key. The keys themselves stay here.
    #[cfg(any(feature = "claude", feature = "codex"))]
    pub(crate) fn mcp_keys(&self) -> McpKeysResult {
        let mut stored = BTreeMap::<String, Vec<String>>::new();
        for entry in ServiceKeys::in_folder(self.home.root()).names() {
            let known = entry.strip_prefix("mcp/").and_then(|e| e.split_once('/'));
            if let Some((server, variable)) = known {
                let variables = stored.entry(server.to_owned()).or_default();
                variables.push(variable.to_owned());
            }
        }
        McpKeysResult { stored }
    }
}

#[test]
fn only_server_changes_skip_discovery() {
    use serde_json::json;
    let mut s = Settings::default();
    let patch = json!({"agents":{"codex":{"enabled":true,"mcpServers":[]}}});
    let ids = |ids: &[&str]| Some(ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>());
    assert_eq!(mcp_targets(&patch, &s), ids(&["codex"]));
    let both = json!({"agents":{"codex":{"mcpServers":[]},"claude":{"mcpServers":[]}}});
    // The desktop keeps the order of a patch.
    let mut found = mcp_targets(&both, &s);
    found.iter_mut().for_each(|ids| ids.sort());
    assert_eq!(found, ids(&["claude", "codex"]));
    s.agents.insert("codex".into(), Default::default());
    assert!(mcp_targets(&patch, &s).is_none());
    assert!(
        mcp_targets(
            &json!({"agents":{"claude":{"binaryPath":"custom","mcpServers":[]}}}),
            &s
        )
        .is_none()
    );
    assert!(
        mcp_targets(
            &json!({"agents":{"codex":{"mcpServers":[]},"claude":{}}}),
            &s
        )
        .is_none()
    );
}
