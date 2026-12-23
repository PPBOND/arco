//! Local desktop control of Codex installations. No configuration or binary
//! management endpoints are exposed to paired clients.
#[path = "codex_cli/candidate.rs"]
mod candidate;
use super::{Core, Registry};
use crate::{bad_request, internal};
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

fn detect(root: &Path, home: &Path, settings: &AgentSettings, result: Snapshot) -> Snapshot {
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
        add_sibling_versions(p, &mut add);
    }
    finish_detection(result, candidates, default, home, settings)
}

fn add_sibling_versions(p: &Path, add: &mut impl FnMut(&Path, bool)) {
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

fn finish_detection(
    mut result: Snapshot,
    mut candidates: Vec<Installation>,
    default: Option<PathBuf>,
    home: &Path,
    settings: &AgentSettings,
) -> Snapshot {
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
        if !crate::history::is_codex(&id) {
            return Err(bad_request("Unknown Codex agent"));
        }
        let agent = self.registry().get(&id)?;
        let settings = self.home.settings_snapshot();
        let mut config = settings.agents.get(&id).cloned().unwrap_or_default();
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
            .unwrap_or_else(|| {
                crate::registry::own_folder(&settings, "codex", self.home.user_home())
            });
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
        let ids = self.agents_on_program(&id);
        if ids.iter().any(|id| self.sessions.agent_busy(id)) {
            return Err(busy());
        }
        let scan = self.codex_cli_snapshot(id.clone()).await?;
        if expected != scan.configured {
            return Err(bad_request("Selection changed. Scan again."));
        }
        let old_settings = self.home.settings_snapshot();
        let mut next = (*old_settings).clone();
        let cfg = next
            .agents
            .entry(id.clone())
            .or_insert_with(|| AgentSettings {
                enabled: true,
                ..Default::default()
            });
        let (chosen, follow) = Self::select_cli(&scan, cfg, action)?;
        let config = cfg.clone();
        let data = self.home.root().to_owned();
        let candidate = tokio::task::spawn_blocking(move || Registry::from_settings(&next, &data))
            .await
            .map_err(internal)??;
        let agent = candidate.get(&id)?;
        let info = Self::verify_candidate(agent.as_ref(), &scan, chosen.as_ref()).await?;
        let result = self
            .commit_codex_switch(&ids, &old_settings, config, &scan, follow, &candidate, info)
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
        ids: &[String],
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
        let id = ids[0].as_str();
        for id in ids {
            self.end_sign_in(id).await;
            if !self.sessions.prepare_cli_switch(id).await? {
                return Err(busy());
            }
        }
        let _refresh = self.detection_refresh.lock().await;
        let registry = self.registry();
        let mut writers = Vec::new();
        for id in ids {
            writers.push(registry.exclusive(id).ok_or_else(busy)?);
            if self.sessions.has_live(id) || self.sessions.agent_busy(id) {
                return Err(busy());
            }
        }
        if self.is_shutting_down() {
            return Err(busy());
        }
        let all: Vec<_> = ids.iter().map(String::as_str).collect();
        let (next, retired) = registry.replace(&all, candidate);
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
        self.retire_runtime(&all, retired, next, info);
        if let Err(e) = self.home.change_state(|state| {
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

    /// The agent itself, and the added agents that run on the same program.
    fn agents_on_program(&self, id: &str) -> Vec<String> {
        let settings = self.home.settings_snapshot();
        let mut ids = vec![id.to_owned()];
        if !arco_proto::is_added_agent(id) {
            let registry = self.registry();
            ids.extend(
                registry
                    .all()
                    .map(|agent| agent.id())
                    .filter(|other| *other != id && arco_proto::harness_of(other) == id)
                    .filter(|other| {
                        let config = settings.agents.get(*other);
                        config.is_none_or(|config| config.binary_path.is_none())
                    })
                    .map(str::to_owned),
            );
        }
        ids
    }

    /// `info` describes the first agent. The others now have the same program.
    fn retire_runtime(
        &self,
        ids: &[&str],
        retired: crate::registry::Registry,
        next: crate::registry::Registry,
        info: arco_proto::AgentInfo,
    ) {
        self.forget_agent_options(ids);
        retired.retire();
        self.install_registry(next);
        {
            let mut detection = self.detection.write().unwrap();
            if let Some(agents) = &mut detection.agents {
                for agent in agents.iter_mut().filter(|a| ids.contains(&a.id.as_str())) {
                    agent.path.clone_from(&info.path);
                    agent.version.clone_from(&info.version);
                    agent.installed = info.installed;
                }
                if let Some(entry) = agents.iter_mut().find(|a| a.id == info.id) {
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
    }
}

#[path = "codex_cli/tests.rs"]
#[cfg(test)]
mod tests;
