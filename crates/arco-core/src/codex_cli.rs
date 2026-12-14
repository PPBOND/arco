//! Local desktop control of Codex installations. No configuration or binary
//! management endpoints are exposed to paired clients.
use super::{Core, Registry};
use crate::{bad_request, internal, registry::is_codex_profile};
use arco_agent_api::{AgentError, Result};
use arco_proto::rpc::{AgentSettings, ErrorCode, Settings};
use serde_json::json;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};

#[path = "codex_install.rs"]
mod install;

const MODELS: &str = "ARCO_CODEX_MODELS";
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installation {
    pub path: PathBuf,
    pub version: Option<String>,
    pub managed: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub current: Option<PathBuf>,
    pub version: Option<String>,
    pub installed: Vec<Installation>,
    pub previous: Option<PathBuf>,
    pub follow: bool,
    pub manual: String,
    pub catalog: Option<PathBuf>,
    pub catalog_issue: Option<String>,
    pub fingerprint: String,
    pub configured: Option<String>,
    pub automatic: Option<PathBuf>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Pin(PathBuf),
    Follow,
    Rollback,
    Refresh,
    Models(String),
    Install(String),
}

pub async fn latest_version() -> Result<String> {
    install::latest().await
}

fn version(s: &str) -> Option<[u32; 3]> {
    let mut parts = s.split('.');
    let mut result = [0; 3];
    for n in &mut result {
        let part = parts.next()?;
        if !part.bytes().all(|b| b.is_ascii_digit()) || (part.starts_with('0') && part.len() > 1) {
            return None;
        }
        *n = part.parse().ok()?;
    }
    parts.next().is_none().then_some(result)
}

fn path(p: &Path) -> PathBuf {
    crate::files::display_path(p.canonicalize().unwrap_or_else(|_| p.to_path_buf()))
}

fn stamp(p: &Path) -> String {
    let Ok(meta) = p.metadata() else {
        return "missing".into();
    };
    let nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_nanos());
    format!("{}:{nanos}", meta.len())
}

fn file_version(p: &Path) -> Option<String> {
    for dir in p.ancestors().skip(1).take(7) {
        let name = dir.file_name()?.to_str()?;
        if version(name).is_some() {
            return Some(name.into());
        }
        if name.starts_with("codex") {
            let meta = dir.join("package.json");
            if meta.metadata().is_ok_and(|m| m.len() < 128 * 1024)
                && let Ok(data) = std::fs::read(meta)
                && let Ok(doc) = serde_json::from_slice::<serde_json::Value>(&data)
                && doc["name"] == "@openai/codex"
                && let Some(ver) = doc["version"].as_str().and_then(|v| v.split('-').next())
                && version(ver).is_some()
            {
                return Some(ver.into());
            }
        }
    }
    None
}

fn models(raw: &str) -> Result<String> {
    let mut ids = Vec::new();
    for id in raw
        .split([',', '\n', '\r'])
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        if !arco_agent_codex::valid_model_id(id) {
            return Err(bad_request("Invalid model ID"));
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.len() > 32 {
        return Err(bad_request("At most 32 model IDs"));
    }
    Ok(ids.join(","))
}

fn catalog_path(home: &Path, config: &AgentSettings) -> Result<Option<PathBuf>> {
    let path = home.join("config.toml");
    let mut setting = None;
    if path.is_file() {
        if path.metadata().map_err(internal)?.len() > 1024 * 1024 {
            return Err(bad_request("config.toml exceeds 1 MiB"));
        }
        let data = std::fs::read_to_string(path).map_err(internal)?;
        let doc = data
            .parse::<toml_edit::DocumentMut>()
            .map_err(|_| bad_request("Invalid config.toml"))?;
        setting = doc
            .get("model_catalog_json")
            .and_then(|v| v.as_str())
            .map(PathBuf::from);
    }
    for pair in config.extra_args.windows(2) {
        if matches!(pair[0].as_str(), "-c" | "--config")
            && let Some((key, value)) = pair[1].split_once('=')
            && key.trim() == "model_catalog_json"
        {
            setting = Some(PathBuf::from(value.trim().trim_matches(['"', '\''])));
        }
    }
    Ok(setting.map(|p| home.join(p)))
}

fn catalog_issue(p: &Path, cli: Option<&Path>) -> Option<String> {
    let Ok(data) = p.metadata() else {
        return Some("missing".into());
    };
    if !data.is_file() || data.len() > 8 * 1024 * 1024 {
        return Some("invalid".into());
    }
    if !std::fs::read(p)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .is_some_and(|v| v["models"].as_array().is_some_and(|m| !m.is_empty()))
    {
        return Some("invalid".into());
    }
    if let (Ok(a), Some(b)) = (
        data.modified(),
        cli.and_then(|p| p.metadata().ok()?.modified().ok()),
    ) && a < b
    {
        return Some("older".into());
    }
    None
}

fn detect(root: &Path, home: &Path, settings: &AgentSettings, mut result: Snapshot) -> Snapshot {
    let system = arco_agent_codex::installed_binaries();
    let default = system.first().map(|p| path(p));
    let mut candidates: Vec<Installation> = Vec::new();
    let mut add = |p: &Path, managed| {
        if !p.is_file() {
            return;
        }
        let p = path(p);
        if let Some(found) = candidates.iter_mut().find(|item| item.path == p) {
            found.managed |= managed;
            return;
        }
        candidates.push(Installation {
            version: file_version(&p),
            path: p,
            managed,
        });
    };
    if let Ok(dir) = std::fs::read_dir(root) {
        for folder in dir.flatten().take(128) {
            if version(&folder.file_name().to_string_lossy()).is_some()
                && folder.path().join(".arco-version").is_file()
            {
                add(&install::binary(&folder.path()), true);
            }
        }
    }
    // Other desktop distributions are discoverable, but their build numbers
    // are not CLI versions. Do not launch them during a scan.
    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        for folder in ["CXPalm/codex-runtimes", "CodexCLI", "Programs/CodexCLI"] {
            if let Ok(entries) = std::fs::read_dir(local.join(folder)) {
                for item in entries.flatten().take(128) {
                    add(&item.path().join("codex.exe"), false);
                    add(&item.path().join("bin/codex.exe"), false);
                }
            }
        }
    }
    for p in &system {
        add(p, false);
    }
    for p in result.current.iter().chain(result.previous.iter()) {
        add(p, false);
        // Standalone installs often follow CodexCLI/<version>/[bin/]codex.exe.
        if let Some(version_dir) = p.ancestors().skip(1).take(2).find(|d| {
            d.file_name()
                .and_then(|n| n.to_str())
                .and_then(version)
                .is_some()
        }) && let (Some(dir), Ok(suffix)) = (version_dir.parent(), p.strip_prefix(version_dir))
            && let Ok(entries) = std::fs::read_dir(dir)
        {
            for entry in entries.flatten().take(128) {
                if version(&entry.file_name().to_string_lossy()).is_some() {
                    add(&entry.path().join(suffix), false);
                }
            }
        }
    }
    result.current = result.current.map(|p| path(&p));
    result.previous = result.previous.map(|p| path(&p));
    if let Some(p) = &result.current
        && result.version.is_none()
    {
        result.version = file_version(p);
    }
    candidates.sort_by_cached_key(|c| std::cmp::Reverse(c.version.as_deref().and_then(version)));
    // Only first-choice system resolution and Arco-owned installs are eligible
    // for unattended switching. Other discoveries always require selection.
    result.automatic = candidates
        .iter()
        .find(|c| c.managed || Some(&c.path) == default.as_ref())
        .map(|c| c.path.clone());
    // Turning on follow must not silently downgrade an existing pinned CLI.
    if let Some(current) = result.current.as_ref()
        && candidates.iter().any(|c| &c.path == current)
        && let Some(current_version) = result.version.as_deref().and_then(version)
        && result
            .automatic
            .as_ref()
            .and_then(|p| candidates.iter().find(|c| &c.path == p))
            .and_then(|c| c.version.as_deref().and_then(version))
            .is_none_or(|v| v < current_version)
    {
        result.automatic = Some(current.clone());
    }
    result.installed = candidates;
    let native = home.join("config.toml");
    match catalog_path(home, settings) {
        Ok(p) => {
            result.catalog = p;
            result.catalog_issue = result
                .catalog
                .as_deref()
                .and_then(|p| catalog_issue(p, result.current.as_deref()));
        }
        Err(_) => result.catalog_issue = Some("config".into()),
    }
    result.fingerprint = format!(
        "{:?}|{}|{}|{:?}|{}",
        result.current,
        result.current.as_deref().map(stamp).unwrap_or_default(),
        stamp(&native),
        result.catalog,
        result.catalog.as_deref().map(stamp).unwrap_or_default()
    );
    result
}

impl Snapshot {
    pub fn auto_change(&self, old: &Self) -> Option<Change> {
        if self.configured != old.configured {
            return None;
        }
        if self.follow
            && let Some(binary) = &self.automatic
            && Some(binary) != self.current.as_ref()
            && let Some(build) = self.installed.iter().find(|b| b.path == *binary)
            && (!self
                .installed
                .iter()
                .any(|c| Some(&c.path) == self.current.as_ref())
                || build.version.as_deref().and_then(version)
                    > self.version.as_deref().and_then(version))
        {
            return Some(Change::Follow);
        }
        (self.fingerprint != old.fingerprint && self.current.is_some()).then_some(Change::Refresh)
    }
}

fn busy() -> AgentError {
    AgentError::new(ErrorCode::Busy, "Codex is still in use")
}

impl Core {
    pub async fn codex_cli_snapshot(self: &Arc<Self>, id: String) -> Result<Snapshot> {
        if id != "codex" && !is_codex_profile(&id) {
            return Err(bad_request("Unknown Codex profile"));
        }
        let agent = self.registry().get(&id)?;
        let mut config = self.home.settings().agents.remove(&id).unwrap_or_default();
        let current = config.binary_path.clone().map(PathBuf::from);
        let version = self
            .detection
            .read()
            .unwrap()
            .agents
            .as_ref()
            .and_then(|a| a.iter().find(|a| a.id == id)?.version.clone());
        let policy = self
            .home
            .read_state(|s| s.codex_cli.get(&id).cloned().unwrap_or_default());
        let follow =
            policy["follow"] == true && policy["path"].as_str() == config.binary_path.as_deref();
        let previous = policy["previous"].as_str().map(PathBuf::from);
        let root = self.home.root().join("codex-cli");
        let home = config
            .env
            .get("CODEX_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("CODEX_HOME").map(PathBuf::from))
            .unwrap_or_else(|| self.home.user_home().join(".codex"));
        let snapshot = Snapshot {
            current,
            version,
            manual: config.env.remove(MODELS).unwrap_or_default(),
            follow,
            previous,
            configured: config.binary_path.clone(),
            ..Default::default()
        };
        tokio::task::spawn_blocking(move || {
            let mut snapshot = snapshot;
            if let Some(p) = agent.snapshot().and_then(|v| v.path) {
                snapshot.current = Some(p.into());
            }
            Ok(detect(&root, &home, &config, snapshot))
        })
        .await
        .map_err(internal)?
    }

    pub async fn install_codex_cli(&self, version: String) -> Result<PathBuf> {
        let _guard = self.cli_switch.try_lock().map_err(|_| busy())?;
        install::install(self.home.root().join("codex-cli"), version).await
    }

    /// Verify the candidate before detaching idle sessions. Any probe failure
    /// leaves the old runtime, profile, settings and caches untouched.
    pub async fn switch_codex_cli(
        self: &Arc<Self>,
        id: String,
        expected: Option<String>,
        action: Change,
    ) -> Result<Snapshot> {
        let guard = self.cli_switch.try_lock().map_err(|_| busy())?;
        if self.sessions.codex_busy(&id) {
            return Err(busy());
        }
        let scan = self.codex_cli_snapshot(id.clone()).await?;
        if expected != scan.configured {
            return Err(bad_request("Selection changed. Scan again."));
        }
        let old_settings = self.home.settings();
        let mut next = old_settings.clone();
        let cfg = next
            .agents
            .entry(id.clone())
            .or_insert_with(|| AgentSettings {
                enabled: true,
                ..Default::default()
            });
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
        let config = cfg.clone();
        let candidate = tokio::task::spawn_blocking(move || Registry::from_settings(&next))
            .await
            .map_err(internal)??;
        let agent = candidate.get(&id)?;
        let verification = tokio::time::timeout(Duration::from_secs(30), async {
            let info = agent.info().await;
            if let Some(build) = scan
                .installed
                .iter()
                .find(|c| c.managed && Some(&c.path) == chosen.as_ref())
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
        let info = match verification {
            Ok(Ok(info)) => info,
            Ok(Err(e)) => {
                agent.shutdown().await;
                return Err(e);
            }
            Err(_) => {
                agent.shutdown().await;
                return Err(bad_request("Codex probe timed out"));
            }
        };
        let result = self
            .commit_codex_switch(&id, &old_settings, config, &scan, follow, &candidate, info)
            .await;
        if let Err(e) = result {
            agent.shutdown().await;
            return Err(e);
        }
        drop(guard);
        self.codex_cli_snapshot(id).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn commit_codex_switch(
        &self,
        id: &str,
        old: &Settings,
        config: AgentSettings,
        scan: &Snapshot,
        follow: bool,
        candidate: &Registry,
        info: arco_proto::AgentInfo,
    ) -> Result<()> {
        if self.is_shutting_down() {
            return Err(bad_request("Arco is closing"));
        }
        if !self.sessions.prepare_cli_switch(id).await? {
            return Err(busy());
        }
        let _refresh = self.detection_refresh.lock().await;
        let registry = self.registry();
        let _writer = registry.exclusive(id).ok_or_else(busy)?;
        if self.is_shutting_down() || self.sessions.has_live(id) || self.sessions.codex_busy(id) {
            return Err(busy());
        }
        let (next, retired) = registry.replace_one(id, candidate);
        let mut patch = serde_json::to_value(&config).map_err(internal)?;
        if !config.env.contains_key(MODELS) {
            patch["env"][MODELS] = serde_json::Value::Null;
        }
        let previous =
            if info.path.as_deref().map(PathBuf::from).as_deref().map(path) != scan.current {
                scan.current.as_ref().or(scan.previous.as_ref())
            } else {
                scan.previous.as_ref()
            };
        self.home
            .update_settings(json!({"agents":{(id):patch}}), |current, _| {
                if old.agents != current.agents {
                    return Err(bad_request("Agent configuration changed. Scan again."));
                }
                Ok(())
            })?;
        self.sessions.forget_cli_options(id);
        if let Err(e) = self.store.forget_cli_options(id) {
            self.home
                .log(&format!("Could not invalidate CLI options: {e}"));
        }
        retired.retire();
        *self.registry.write().unwrap() = Arc::new(next);
        {
            let mut detection = self.detection.write().unwrap();
            if let Some(agents) = &mut detection.agents {
                if let Some(entry) = agents.iter_mut().find(|a| a.id == id) {
                    *entry = info;
                } else {
                    agents.push(info);
                }
            }
            detection.last_refresh = None;
        }
        self.registry_changed.send_replace(());
        tokio::spawn(async move {
            retired.shutdown().await;
        });
        if let Err(e) = self.home.change_state(|state| {
            state.options.retain(|key, _| {
                serde_json::from_str::<super::OptionKey>(key).is_ok_and(|(agent, ..)| agent != id)
            });
            state.codex_cli.insert(
                id.into(),
                json!({"path":config.binary_path,"previous":previous,"follow":follow}),
            );
        }) {
            // The launch setting and registry have already been committed. Do not
            // shut down the new runtime because an ancillary cache write failed.
            self.home
                .log(&format!("Could not save CLI preferences: {e}"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numeric_stable_versions_and_profile_local_models() {
        assert!(version("0.100.0") > version("0.99.1"));
        for value in ["1.2.3-alpha", "../1.2.3", "01.02.3", "4.2", "1.0.0-extra"] {
            assert!(version(value).is_none());
        }
        assert_eq!(models(" a, a,custom/model-1 ").unwrap(), "a,custom/model-1");
        assert!(models("a, --flag").is_err());
    }
    #[test]
    fn only_follow_upgrades_and_changed_catalogs_trigger_refresh() {
        let mut v = Snapshot {
            current: Some("old".into()),
            version: Some("1.0.0".into()),
            automatic: Some("new".into()),
            installed: vec![Installation {
                path: "new".into(),
                version: Some("1.1.0".into()),
                managed: true,
            }],
            ..Default::default()
        };
        assert_eq!(v.auto_change(&v), None);
        v.follow = true;
        assert_eq!(v.auto_change(&v), Some(Change::Follow));
        v.follow = false;
        let previous = v.clone();
        v.fingerprint = "changed".into();
        assert_eq!(v.auto_change(&previous), Some(Change::Refresh));
        v.configured = Some("other".into());
        assert_eq!(v.auto_change(&previous), None);
    }
    #[test]
    fn catalog_diagnostics_never_rewrite_config() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        let source = "model_catalog_json = 'models.json'\n";
        std::fs::write(&config, source).unwrap();
        let file = catalog_path(dir.path(), &AgentSettings::default())
            .unwrap()
            .unwrap();
        assert_eq!(catalog_issue(&file, None).as_deref(), Some("missing"));
        std::fs::write(&file, "bad").unwrap();
        assert_eq!(catalog_issue(&file, None).as_deref(), Some("invalid"));
        std::fs::write(&file, r#"{"models":[{"slug":"test"}]}"#).unwrap();
        assert_eq!(catalog_issue(&file, None), None);
        assert_eq!(std::fs::read_to_string(&config).unwrap(), source);
    }
}
