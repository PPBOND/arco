#[cfg(feature = "acp")]
use std::ffi::OsStr;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use tokio::sync::{OwnedRwLockReadGuard, RwLock};

use arco_agent_api::{Agent, AgentError, Result};
use arco_proto::{
    AgentAuth, AgentCapabilities, AgentInfo, AgentKind, AuthState,
    rpc::{ErrorCode, Settings},
};

const WARM_IDLE: Duration = Duration::from_secs(60);

pub(crate) mod accounts;
#[cfg(feature = "antigravity-store")]
pub(crate) mod antigravity;
#[cfg(any(feature = "claude", feature = "acp", feature = "pi"))]
mod detection;

#[derive(Default)]
pub struct Registry {
    agents: BTreeMap<String, Arc<Entry>>,
    pub(crate) history_paths: BTreeMap<String, Vec<PathBuf>>,
    /// Arco's own folder, with what agents get from it.
    data: PathBuf,
}

struct Entry {
    agent: Arc<dyn Agent>,
    access: Arc<RwLock<()>>,
    activity: Mutex<Activity>,
    retired: AtomicBool,
}

struct Activity {
    warm_since: Instant,
    last_release: Option<Instant>,
    in_use: bool,
    release_requested: bool,
}

impl Entry {
    async fn release(&self) {
        if tokio::time::timeout(Duration::from_secs(5), self.agent.shutdown())
            .await
            .is_ok()
        {
            let mut activity = self.activity.lock().unwrap();
            activity.in_use = false;
            activity.release_requested = false;
            activity.last_release = Some(Instant::now());
        }
    }
}

#[cfg(feature = "acp")]
pub(crate) struct AcpBuiltin {
    pub id: &'static str,
    pub name: &'static str,
    pub commands: &'static [&'static str],
    pub default_args: &'static [&'static str],
    pub default_env: &'static [(&'static str, &'static str)],
    /// The agent's own read-only command for account quota, which ACP does not carry.
    pub quota: Option<arco_agent_acp::QuotaCommand>,
}

#[cfg(feature = "acp")]
pub(crate) const ACP_BUILTINS: &[AcpBuiltin] = &[
    #[cfg(all(windows, target_arch = "x86_64"))]
    AcpBuiltin {
        id: "magpie",
        name: "Magpie",
        commands: &["arco-magpie"],
        default_args: &["acp"],
        default_env: &[],
        quota: Some(arco_agent_acp::QuotaCommand::MAGPIE),
    },
    AcpBuiltin {
        id: "antigravity",
        name: "Antigravity",
        commands: &["agy"],
        default_args: &["acp"],
        default_env: &[],
        quota: Some(arco_agent_acp::QuotaCommand::ANTIGRAVITY),
    },
    AcpBuiltin {
        id: "devin",
        name: "Devin",
        commands: &["devin"],
        default_args: &["acp", "--process-model", "in-process"],
        default_env: &[],
        quota: None,
    },
    AcpBuiltin {
        id: "kiro",
        name: "Kiro",
        commands: &["kiro-cli"],
        default_args: &["acp"],
        default_env: &[],
        quota: None,
    },
    AcpBuiltin {
        id: "gemini",
        name: "Gemini CLI",
        commands: &["gemini"],
        default_args: &["--acp"],
        default_env: &[],
        quota: None,
    },
    AcpBuiltin {
        id: "opencode",
        name: "OpenCode",
        commands: &["opencode"],
        default_args: &["acp"],
        default_env: &[],
        quota: None,
    },
    AcpBuiltin {
        id: "cursor",
        name: "Cursor",
        commands: &["cursor-agent"],
        default_args: &["acp"],
        default_env: &[],
        quota: None,
    },
    AcpBuiltin {
        id: "copilot",
        name: "GitHub Copilot",
        commands: &["copilot"],
        default_args: &["--acp"],
        default_env: &[],
        quota: None,
    },
    AcpBuiltin {
        id: "goose",
        name: "Goose",
        commands: &["goose"],
        default_args: &["acp"],
        default_env: &[],
        quota: None,
    },
    AcpBuiltin {
        id: "cline",
        name: "Cline",
        commands: &["cline"],
        default_args: &["--acp"],
        default_env: &[],
        quota: None,
    },
    AcpBuiltin {
        id: "kimi",
        name: "Kimi Code",
        commands: &["kimi-code", "kimi"],
        default_args: &["acp"],
        default_env: &[],
        quota: None,
    },
    AcpBuiltin {
        id: "qwen-code",
        name: "Qwen Code",
        commands: &["qwen", "qwen-code"],
        default_args: &["--acp"],
        default_env: &[],
        quota: None,
    },
    AcpBuiltin {
        id: "droid",
        name: "Factory Droid",
        commands: &["droid"],
        default_args: &["exec", "--output-format", "acp-daemon"],
        default_env: &[
            ("DROID_DISABLE_AUTO_UPDATE", "true"),
            ("FACTORY_DROID_AUTO_UPDATE_ENABLED", "false"),
        ],
        quota: None,
    },
    AcpBuiltin {
        id: "amp",
        name: "Amp",
        commands: &["amp-acp"],
        default_args: &[],
        default_env: &[],
        quota: None,
    },
    AcpBuiltin {
        id: "auggie",
        name: "Auggie",
        commands: &["auggie"],
        default_args: &["--acp"],
        default_env: &[("AUGMENT_DISABLE_AUTO_UPDATE", "1")],
        quota: None,
    },
    AcpBuiltin {
        id: "vibe",
        name: "Mistral Vibe",
        commands: &["vibe-acp"],
        default_args: &[],
        default_env: &[],
        quota: None,
    },
    AcpBuiltin {
        id: "kilo",
        name: "Kilo",
        commands: &["kilo"],
        default_args: &["acp"],
        default_env: &[],
        quota: None,
    },
    AcpBuiltin {
        id: "grok",
        name: "Grok",
        commands: &["grok"],
        default_args: &["agent", "stdio"],
        default_env: &[],
        quota: None,
    },
    AcpBuiltin {
        id: "deepseek",
        name: "DeepSeek Harness",
        commands: &["dsh"],
        default_args: &["--profile", "acp"],
        default_env: &[],
        quota: None,
    },
    AcpBuiltin {
        id: "codebuddy",
        name: "CodeBuddy (WorkBuddy)",
        commands: &["codebuddy"],
        default_args: &["--acp"],
        default_env: &[],
        quota: None,
    },
];

/// The folder that the harness's own agent uses. Added agents name theirs in the settings.
#[cfg(feature = "codex")]
pub(crate) fn own_folder(settings: &Settings, harness: &str, home: &std::path::Path) -> PathBuf {
    accounts::harness(harness)
        .map(|harness| harness.own_folder(settings, home))
        .unwrap_or_default()
}

/// Folders of a harness that no agent uses yet. Arco creates its own ones in `created`.
pub(crate) fn unused_folders(
    settings: &Settings,
    home: &std::path::Path,
    created: &std::path::Path,
) -> Vec<arco_proto::rpc::AccountFolder> {
    accounts::folders(settings, home, created, |harness| {
        own_folders(settings, harness)
    })
}

/// Every folder whose conversations belong to the harness's own agent.
pub(crate) fn own_folders(settings: &Settings, harness: &accounts::Harness) -> Vec<PathBuf> {
    #[cfg(feature = "codex")]
    if harness.id == "codex" {
        return codex_homes(settings);
    }
    std::env::home_dir()
        .map(|home| harness.own_folder(settings, &home))
        .into_iter()
        .collect()
}

#[cfg(feature = "codex")]
fn codex_homes(settings: &Settings) -> Vec<PathBuf> {
    let Some(user_home) = std::env::home_dir() else {
        return Vec::new();
    };
    let primary = own_folder(settings, "codex", &user_home);
    if settings.agents.get("codex").is_some_and(|agent| {
        agent
            .env
            .keys()
            .any(|key| key.eq_ignore_ascii_case("CODEX_HOME"))
    }) {
        return vec![primary];
    }
    let home = std::env::var_os("ARCO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|path| path.join(".arco")));
    let configured = home
        .and_then(|path| std::fs::read(path.join("codex-homes.json")).ok())
        .and_then(|data| serde_json::from_slice::<Vec<PathBuf>>(&data).ok())
        .unwrap_or_default();
    scoped_codex_homes(primary, configured)
}

#[cfg(feature = "codex")]
fn scoped_codex_homes(primary: PathBuf, configured: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut roots = vec![primary];
    if configured.contains(&roots[0]) {
        for path in configured {
            if path.is_absolute() && !roots.contains(&path) {
                roots.push(path);
            }
        }
    }
    roots
}

#[cfg(feature = "codex")]
#[test]
fn codex_profiles_do_not_follow_an_unlisted_primary_or_accept_relative_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let first = tmp.path().join("first");
    let second = tmp.path().join("second");
    let other = tmp.path().join("other");
    let allowed = vec![
        first.clone(),
        second.clone(),
        first.clone(),
        PathBuf::from("relative"),
    ];
    assert_eq!(
        scoped_codex_homes(other.clone(), allowed.clone()),
        vec![other]
    );
    assert_eq!(
        scoped_codex_homes(second.clone(), allowed),
        vec![second, first]
    );
}

#[cfg(all(test, feature = "acp"))]
#[test]
fn refresh_missing_replaces_only_idle_agents_that_appeared() {
    use arco_agent_acp::{AcpAgent, SpawnSpec};
    use arco_proto::rpc::CustomAcpAgent;

    let present = std::env::current_exe().unwrap();
    let absent = present.with_file_name("arco-missing-agent.exe");
    let agent = |id: &str, path: &std::path::Path| -> Arc<dyn Agent> {
        Arc::new(AcpAgent::new(id, id, SpawnSpec::new(path)))
    };
    let custom = |id: &str, path: &std::path::Path| CustomAcpAgent {
        id: id.into(),
        name: id.into(),
        command: path.to_string_lossy().into_owned(),
        args: Vec::new(),
        env: BTreeMap::new(),
    };
    let ids = |registry: &Registry| registry.agents.keys().cloned().collect::<Vec<_>>();
    let current = Registry::new([
        agent("absent", &absent),
        agent("busy", &absent),
        agent("found", &absent),
        agent("present", &present),
    ])
    .unwrap();
    current.agents["busy"].activity.lock().unwrap().in_use = true;
    let mut settings = Settings {
        custom_acp_agents: vec![
            custom("absent", &absent),
            custom("busy", &present),
            custom("found", &present),
            custom("present", &present),
        ],
        ..Settings::default()
    };

    let (next, retired) = current.refresh_missing(&settings).unwrap().unwrap();
    assert_eq!(ids(&next), ["absent", "busy", "found", "present"]);
    assert_eq!(ids(&retired), ["found"]);
    assert!(next.get("found").unwrap().snapshot().unwrap().installed);
    for id in ["absent", "busy", "present"] {
        assert!(Arc::ptr_eq(&next.agents[id], &current.agents[id]), "{id}");
    }

    settings.custom_acp_agents[2] = custom("found", &absent);
    assert!(current.refresh_missing(&settings).unwrap().is_none());
}

#[cfg(all(test, feature = "acp"))]
fn find_builtin(id: &str) -> &'static AcpBuiltin {
    ACP_BUILTINS.iter().find(|entry| entry.id == id).unwrap()
}

#[cfg(feature = "acp")]
fn agent_path(settings: &Settings, id: &str, variable: &str, default: &str) -> Option<PathBuf> {
    agent_folder(settings, id, variable)
        .or_else(|| std::env::home_dir().map(|home| home.join(default)))
}

/// A folder that the agent's launch settings or Arco's own environment name.
#[cfg(any(feature = "acp", feature = "pi"))]
fn agent_folder(settings: &Settings, id: &str, variable: &str) -> Option<PathBuf> {
    settings
        .agents
        .get(id)
        .and_then(|config| config.env.get(variable))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os(variable).map(PathBuf::from))
}

/// Pi's session files. Arco reads them itself, so its conversations open without a process.
#[cfg(feature = "pi")]
fn pi_sessions(settings: &Settings) -> PathBuf {
    arco_agent_pi::sessions_folder(|variable| agent_folder(settings, "pi", variable))
        .unwrap_or_default()
}

/// Agent sign-ins, which the scripts of a previewed page never get, whoever looks at it:
/// Codex's `auth.json` in each of its homes, Claude Code's credentials and account file, Pi's
/// `auth.json` and the OAuth tokens of Gemini and Antigravity. The caller drops paths that do not
/// exist.
pub(crate) fn sign_in_files(settings: &Settings) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::env::home_dir()
        .into_iter()
        .flat_map(|home| {
            [
                home.join(".claude.json"),
                home.join(".gemini").join("oauth_creds.json"),
            ]
        })
        .collect();
    for harness in accounts::HARNESSES {
        let own = own_folders(settings, harness);
        let added = harness.added(settings, &own).into_values();
        let names: &[&str] = match harness.id {
            "codex" => &["auth.json"],
            "antigravity" => &["antigravity-cli/antigravity-oauth-token"],
            _ => &[".credentials.json", ".claude.json"],
        };
        for folder in own.iter().cloned().chain(added) {
            files.extend(names.iter().map(|name| folder.join(name)));
        }
    }
    #[cfg(feature = "pi")]
    files.extend(
        arco_agent_pi::agent_folder(|variable| agent_folder(settings, "pi", variable))
            .map(|agent| agent.join("auth.json")),
    );
    files
}

/// The program the user chose for an agent. An added agent uses its harness's unless it has one
/// of its own.
#[cfg(any(feature = "claude", feature = "codex", feature = "acp", feature = "pi"))]
fn chosen_program<'a>(settings: &'a Settings, id: &str) -> Option<&'a std::path::Path> {
    let program = |id: &str| settings.agents.get(id)?.binary_path.as_deref();
    program(id)
        .or_else(|| program(arco_proto::harness_of(id)))
        .map(std::path::Path::new)
}

#[cfg(feature = "acp")]
fn resolve_command(command: &str) -> PathBuf {
    resolve_binary(std::path::Path::new(command))
}

#[cfg(feature = "acp")]
fn resolve_binary(path: &std::path::Path) -> PathBuf {
    if path.components().count() == 1 {
        detection::acp(&path.to_string_lossy()).unwrap_or_else(|| path.to_owned())
    } else {
        path.to_owned()
    }
}

#[cfg(any(feature = "claude", feature = "codex", feature = "acp", feature = "pi"))]
fn launch_spec(
    binary: std::path::PathBuf,
    config: Option<&arco_proto::rpc::AgentSettings>,
) -> arco_agent_api::process::SpawnSpec {
    let mut spec = arco_agent_api::process::SpawnSpec::new(binary);
    apply_config(&mut spec, config);
    spec
}

#[cfg(any(feature = "claude", feature = "codex", feature = "acp", feature = "pi"))]
fn apply_config(
    spec: &mut arco_agent_api::process::SpawnSpec,
    config: Option<&arco_proto::rpc::AgentSettings>,
) {
    if let Some(config) = config {
        spec.args.extend(config.extra_args.iter().map(Into::into));
        spec.env.extend(
            config
                .env
                .iter()
                .map(|(key, value)| (key.into(), value.into())),
        );
    }
}

/// Whether each agent's binary is on disk, in order. An agent that is not installed is looked up
/// in every PATH directory, so up to eight threads check consecutive runs of agents side by side.
fn installed<'a>(agents: impl Iterator<Item = &'a Arc<dyn Agent>>) -> Vec<Option<bool>> {
    let agents: Vec<_> = agents.collect();
    let run = agents.len().div_ceil(8).max(1);
    std::thread::scope(|scope| {
        let checks: Vec<_> = agents
            .chunks(run)
            .map(|run| {
                scope.spawn(move || {
                    run.iter()
                        .map(|agent| agent.snapshot().map(|info| info.installed))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        checks
            .into_iter()
            .flat_map(|check| {
                check
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    })
}

pub(crate) fn disabled_info(id: &str) -> AgentInfo {
    let (name, kind) = match arco_proto::harness_of(id) {
        "claude" => ("Claude Code", AgentKind::Claude),
        "codex" => ("Codex", AgentKind::Codex),
        "pi" => ("Pi", AgentKind::Acp),
        _ => {
            #[cfg(feature = "acp")]
            let name = ACP_BUILTINS
                .iter()
                .find(|entry| entry.id == id)
                .map_or(id, |entry| entry.name);
            #[cfg(not(feature = "acp"))]
            let name = id;
            (name, AgentKind::Acp)
        }
    };
    AgentInfo {
        id: id.into(),
        name: name.into(),
        kind,
        installed: false,
        path: None,
        folder: None,
        version: None,
        auth: AgentAuth::default(),
        capabilities: AgentCapabilities::default(),
        error: None,
        rate_limits: Vec::new(),
        rate_limits_updated_at: None,
        rate_limits_source: None,
        rate_limits_external: false,
    }
}

#[path = "registry/catalogue.rs"]
mod catalogue;
pub(crate) use catalogue::launch_of;
#[path = "registry/configuration.rs"]
mod configuration;
#[cfg(all(feature = "codex", feature = "claude"))]
pub(crate) use configuration::own_command;
pub(crate) use configuration::validate_change;
use configuration::*;
#[cfg(all(test, feature = "acp"))]
#[path = "registry/tests.rs"]
mod tests;
