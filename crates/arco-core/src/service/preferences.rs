use super::{AgentError, Arc, Core, Detection, ErrorCode, Result, Settings, SettingsUpdateParams};
use serde_json::Value;

fn busy() -> AgentError {
    AgentError::new(
        ErrorCode::Busy,
        "Wait for active agent work before editing launch settings",
    )
}

// The native editor sends one replacement array. A new entry also carries the
// default enabled flag. Never take this shortcut for a binary or account change.
fn mcp_target(patch: &Value, settings: &Settings) -> Option<String> {
    let agents = patch.get("agents")?.as_object()?;
    if agents.len() != 1 || patch.get("customAcpAgents").is_some() {
        return None;
    }
    let (id, change) = agents.iter().next()?;
    let fields = change.as_object()?;
    if !fields.contains_key("mcpServers")
        || !fields.iter().all(|(k, v)| {
            k == "mcpServers" || (k == "enabled" && v == true && !settings.agents.contains_key(id))
        })
    {
        return None;
    }
    Some(id.clone())
}

impl Core {
    pub(crate) async fn update_settings(&self, params: SettingsUpdateParams) -> Result<Settings> {
        let agents_changed =
            params.patch.get("agents").is_some() || params.patch.get("customAcpAgents").is_some();
        let refresh = self.detection_refresh.lock().await;
        let registry = self.registry();
        let snapshot = self.home.settings_snapshot();
        let target = mcp_target(&params.patch, &snapshot);
        let updated = super::Home::merged_settings(&snapshot, params.patch)?;
        crate::voice::validate_settings(&snapshot.voice, &updated.voice)?;
        let voice_changed = crate::voice::engine_changed(&snapshot.voice, &updated.voice);
        let replacement = if agents_changed
            && (snapshot.agents != updated.agents
                || snapshot.custom_acp_agents != updated.custom_acp_agents)
        {
            crate::registry::validate_change(&snapshot, &updated)?;
            #[cfg(feature = "codex")]
            for (id, cfg) in &updated.agents {
                let previous = snapshot.agents.get(id);
                if Some(cfg) != previous {
                    crate::mcp::check_native(self.home.user_home(), id, previous, cfg).await?;
                }
            }
            let (next, retired) = match target.as_deref() {
                #[cfg(any(feature = "codex", feature = "claude"))]
                Some(id) => registry.replace_mcp(id, &updated)?,
                _ => registry.reconfigure(&snapshot, &updated)?,
            };
            // Validate the entire candidate before detaching any idle session.
            if let Some(id) = target.as_deref()
                && (self.sessions.agent_busy(id) || !self.sessions.prepare_cli_switch(id).await?)
            {
                return Err(busy());
            }
            let mut leases = Vec::new();
            for agent in retired.all() {
                let id = agent.id();
                leases.push(retired.exclusive(id).ok_or_else(busy)?);
                if self.sessions.agent_busy(id) || (target.is_some() && self.sessions.has_live(id))
                {
                    return Err(busy());
                }
            }
            Some((next, retired, leases))
        } else {
            None
        };
        self.home.commit_settings(&snapshot, &updated)?;
        if let Some((next, retired, leases)) = replacement {
            retired.retire();
            *self.registry.write().unwrap() = Arc::new(next);
            drop(leases);
            tokio::spawn(async move { retired.shutdown().await });
            if let Some(id) = target.as_deref() {
                self.sessions.forget_cli_options(id);
                if let Err(e) = self.store.forget_cli_options(id) {
                    self.home
                        .log(&format!("Could not invalidate agent options: {e}"));
                }
            } else {
                let mut detection = self.detection.write().unwrap();
                *detection = Detection {
                    agents: detection.agents.take(),
                    external_rate_limits: std::mem::take(&mut detection.external_rate_limits),
                    ..Detection::default()
                };
            }
            self.registry_changed.send_replace(());
            // config.json is committed. A cache failure cannot undo this write.
            if let Err(e) = self.home.change_state(|state| {
                if let Some(id) = target.as_deref() {
                    state.options.retain(|key, _| {
                        serde_json::from_str::<super::option_cache::OptionKey>(key)
                            .is_ok_and(|(a, ..)| a != id)
                    });
                } else {
                    state.options.clear()
                }
            }) {
                self.home
                    .log(&format!("Could not invalidate cached options: {e}"))
            }
            drop(refresh);
            if target.is_none() {
                self.agents(true).await;
            }
        }
        if voice_changed {
            self.voice.unload().await;
        }
        Ok(updated)
    }
}

#[test]
fn only_server_changes_skip_discovery() {
    use serde_json::json;
    let mut s = Settings::default();
    let patch = json!({"agents":{"codex":{"enabled":true,"mcpServers":[]}}});
    assert_eq!(mcp_target(&patch, &s).as_deref(), Some("codex"));
    s.agents.insert("codex".into(), Default::default());
    assert!(mcp_target(&patch, &s).is_none());
    assert!(
        mcp_target(
            &json!({"agents":{"claude":{"binaryPath":"custom","mcpServers":[]}}}),
            &s
        )
        .is_none()
    );
    assert!(
        mcp_target(
            &json!({"agents":{"codex":{"mcpServers":[]},"claude":{}}}),
            &s
        )
        .is_none()
    );
}
