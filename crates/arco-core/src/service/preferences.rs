use super::{AgentError, Core, Detection, ErrorCode, Result, Settings, SettingsUpdateParams};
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
        let renamed = check_names(&snapshot, &updated)?;
        let replacement = if agents_changed && launches_differ(&snapshot, &updated) {
            crate::registry::validate_change(&snapshot, &updated)?;
            #[cfg(feature = "codex")]
            for (id, cfg) in &updated.agents {
                if Some(cfg) != snapshot.agents.get(id) {
                    crate::mcp::check_native(self.home.user_home(), id, &snapshot, &updated)
                        .await?;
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
                self.end_sign_in(id).await;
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
        if replacement.is_none() && renamed {
            drop(refresh);
            self.rename_agents().await;
        } else if let Some((next, retired, leases)) = replacement {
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
            if target.is_none() {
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
            if target.is_none() {
                self.redetect_changed(retained).await;
            }
            drop(refresh);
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
