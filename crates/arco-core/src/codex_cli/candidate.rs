use super::*;

impl Core {
    pub(super) fn select_cli(
        scan: &Snapshot,
        cfg: &mut AgentSettings,
        action: Change,
    ) -> Result<(Option<PathBuf>, bool)> {
        let mut follow = scan.follow;
        let chosen = match action {
            Change::Pin(p) => {
                follow = false;
                Some(p)
            }
            Change::Follow => {
                follow = true;
                Some(
                    scan.automatic
                        .clone()
                        .ok_or_else(|| bad_request("No installed Codex runtime"))?,
                )
            }
            Change::Rollback => {
                follow = false;
                Some(
                    scan.previous
                        .clone()
                        .ok_or_else(|| bad_request("No previous installation"))?,
                )
            }
            Change::Refresh => None,
            Change::Models(ids) => {
                let value = models(&ids)?;
                if value.is_empty() {
                    cfg.env.remove(MODELS);
                } else {
                    cfg.env.insert(MODELS.into(), value);
                }
                None
            }
            Change::Install(_) => return Err(bad_request("Install the version first")),
        };
        if let Some(chosen) = &chosen {
            let chosen = path(chosen);
            if !scan.installed.iter().any(|c| c.path == chosen) {
                return Err(bad_request("Codex executable no longer available"));
            }
            cfg.binary_path = Some(
                chosen
                    .to_str()
                    .ok_or_else(|| bad_request("Invalid executable path"))?
                    .to_owned(),
            );
        }
        if !cfg.enabled {
            return Err(bad_request("Enable this Codex profile before switching"));
        }
        Ok((chosen, follow))
    }
}

impl Core {
    pub(super) async fn verify_candidate(
        agent: &dyn arco_agent_api::Agent,
        scan: &Snapshot,
        chosen: Option<&PathBuf>,
    ) -> Result<arco_proto::AgentInfo> {
        let verification = tokio::time::timeout(Duration::from_secs(30), async {
            let info = agent.info().await;
            if let Some(build) = scan
                .installed
                .iter()
                .find(|c| c.managed && Some(&c.path) == chosen)
                && info.version != build.version
            {
                return Err(bad_request("Installed CLI version mismatch"));
            }
            if !info.installed || info.error.is_some() || info.version.is_none() {
                return Err(bad_request("Codex startup validation failed"));
            }
            let catalog = agent.options(None, &BTreeMap::new()).await?;
            if !catalog.options.iter().any(|o| {
                o.id == "model"
                    && o.choices
                        .iter()
                        .any(|c| c.group.as_deref() != Some("Manual"))
            }) {
                return Err(bad_request("No native models returned"));
            }
            Ok(info)
        })
        .await;
        match verification {
            Ok(Ok(info)) => Ok(info),
            Ok(Err(e)) => {
                agent.shutdown().await;
                Err(e)
            }
            Err(_) => {
                agent.shutdown().await;
                Err(bad_request("Codex probe timed out"))
            }
        }
    }
}
