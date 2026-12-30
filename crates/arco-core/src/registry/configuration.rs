use super::*;

fn removed(settings: &Settings, id: &str) -> bool {
    settings
        .agents
        .get(arco_proto::harness_of(id))
        .is_some_and(|cfg| cfg.removed)
}

pub(super) fn built_ins(
    settings: &Settings,
    folders: &Folders,
    data: &std::path::Path,
) -> Vec<Arc<dyn Agent>> {
    #[allow(unused_mut)]
    let mut agents: Vec<Arc<dyn Agent>> =
        Vec::with_capacity(folders.0.len() + usize::from(cfg!(feature = "pi")));
    #[cfg(feature = "claude")]
    for (id, folders) in folders.of("claude") {
        if removed(settings, id) {
            continue;
        }
        agents.push(claude_agent(settings, id, folders, data));
    }
    #[cfg(feature = "codex")]
    for (id, folders) in folders.of("codex") {
        if removed(settings, id) {
            continue;
        }
        agents.push(codex_agent(settings, id, folders, data));
    }
    #[cfg(feature = "pi")]
    if !removed(settings, "pi") {
        agents.push(pi_agent(settings, data));
    }
    #[cfg(feature = "acp")]
    {
        add_builtin_acp(&mut agents, settings, folders, data);
        add_custom_acp(&mut agents, settings);
    }
    #[cfg(not(any(feature = "claude", feature = "codex", feature = "pi", feature = "acp")))]
    let _ = settings;
    #[cfg(not(any(feature = "claude", feature = "codex", feature = "pi")))]
    let _ = data;
    agents
}

/// The folders of every agent on a harness that can run several. Only a harness's own agent can
/// have more than one, whose first is where new conversations go.
#[derive(Default)]
pub(super) struct Folders(BTreeMap<String, Vec<PathBuf>>);

impl Folders {
    pub fn read(settings: &Settings) -> Self {
        let mut all = BTreeMap::new();
        for harness in accounts::HARNESSES {
            let own = own_folders(settings, harness);
            for (id, folder) in harness.added(settings, &own) {
                all.insert(id, vec![folder]);
            }
            all.insert(harness.id.to_owned(), own);
        }
        Self(all)
    }

    #[cfg(any(feature = "claude", feature = "codex", feature = "antigravity-store"))]
    fn of(&self, harness: &str) -> impl Iterator<Item = (&str, &[PathBuf])> {
        self.0
            .iter()
            .filter(move |(id, _)| arco_proto::harness_of(id) == harness)
            .map(|(id, folders)| (id.as_str(), folders.as_slice()))
    }

    /// Where each agent's conversations are.
    pub fn history(self) -> impl Iterator<Item = (String, Vec<PathBuf>)> {
        self.0.into_iter().map(|(id, folders)| {
            let folders = match arco_proto::harness_of(&id) {
                "claude" => folders.iter().map(|path| path.join("projects")).collect(),
                "antigravity" => folders
                    .iter()
                    .flat_map(|path| ["antigravity", "antigravity-cli"].map(|name| path.join(name)))
                    .collect(),
                _ => folders,
            };
            (id, folders)
        })
    }
}

/// The arguments and variables that the MCP servers of an agent need.
#[cfg(any(feature = "codex", feature = "claude"))]
fn managed_servers(
    settings: &Settings,
    id: &str,
    data: &std::path::Path,
) -> (Vec<String>, Vec<(std::ffi::OsString, std::ffi::OsString)>) {
    let servers = settings.agents.get(id);
    let servers = servers
        .and_then(|c| c.mcp_servers.as_deref())
        .filter(|servers| crate::mcp::validate(servers).is_ok())
        .unwrap_or_default();
    crate::mcp::launch(servers, crate::history::is_claude(id), data)
}

/// The program of an agent as Arco starts it, for a command of its own.
#[cfg(all(feature = "codex", feature = "claude"))]
pub(crate) fn own_command(
    settings: &Settings,
    id: &str,
    program: PathBuf,
) -> arco_agent_api::process::SpawnSpec {
    let folders = Folders::read(settings);
    let folders = folders.0.get(id).map(Vec::as_slice).unwrap_or_default();
    let mut spec = launch_spec(program, settings.agents.get(id));
    let variable = if crate::history::is_claude(id) {
        "CLAUDE_CONFIG_DIR"
    } else {
        "CODEX_HOME"
    };
    if arco_proto::is_added_agent(id) {
        if let Some(folder) = folders.first() {
            spec.env.insert(variable.into(), folder.into());
        }
    } else {
        pin_displaced_folder(&mut spec, variable, folders);
    }
    spec
}

#[cfg(feature = "claude")]
fn claude_binary(settings: &Settings, id: &str) -> Option<PathBuf> {
    match chosen_program(settings, id) {
        Some(path) if path.components().count() == 1 => {
            detection::on_path_or_claude(&path.to_string_lossy()).or_else(|| Some(path.to_owned()))
        }
        Some(path) => Some(path.to_owned()),
        None => detection::claude(),
    }
}

#[cfg(feature = "claude")]
fn batch(path: &std::path::Path) -> bool {
    cfg!(windows)
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

/// Only the connector selected for this account and still installed on the
/// host may be passed to ACP or Pi. It has no keys or user-supplied flags.
fn local_connector(settings: &Settings, id: &str) -> Option<arco_proto::rpc::McpServer> {
    let servers = settings.agents.get(id)?.mcp_servers.as_deref()?;
    let selected = servers
        .iter()
        .find(|s| s.enabled && s.name == "hindsight-vm")?;
    crate::mcp::connector().filter(|known| known == selected)
}

pub(crate) fn validate_change(previous: &Settings, current: &Settings) -> Result<()> {
    for (id, cfg) in &current.agents {
        if previous.agents.get(id) == Some(cfg) {
            continue;
        }
        #[cfg(feature = "pi")]
        crate::service::model_services::validate(id, &cfg.services)?;
        let Some(servers) = cfg.mcp_servers.as_deref() else {
            continue;
        };
        crate::mcp::validate(servers).map_err(|reason| crate::bad_request(reason.message()))?;
        if !matches!(arco_proto::harness_of(id), "codex" | "claude") {
            let previous = previous
                .agents
                .get(id)
                .and_then(|a| a.mcp_servers.as_deref());
            if previous != Some(servers) {
                let connector = local_connector(current, id);
                if servers
                    .iter()
                    .any(|s| s.enabled && Some(s) != connector.as_ref())
                {
                    return Err(crate::bad_request(
                        "Only the installed Hindsight connector is supported on this agent",
                    ));
                }
            }
            continue;
        }
        #[cfg(feature = "claude")]
        if crate::history::is_claude(id)
            && servers.iter().any(|s| s.enabled)
            && claude_binary(current, id).as_deref().is_some_and(batch)
        {
            return Err(crate::bad_request(
                "Select a native Claude .exe before enabling MCP. Batch launchers cannot accept JSON arguments.",
            ));
        }
    }
    Ok(())
}

#[cfg(feature = "claude")]
fn claude_agent(
    settings: &Settings,
    id: &str,
    folders: &[PathBuf],
    data: &std::path::Path,
) -> Arc<dyn Agent> {
    let config = settings.agents.get(id);
    let own = folders.first().cloned().unwrap_or_default();
    let spec = claude_binary(settings, id).map(|path| {
        let mut spec = launch_spec(path, config);
        if !batch(&spec.program) {
            let (args, keys) = managed_servers(settings, id, data);
            spec.args
                .extend(args.into_iter().map(std::ffi::OsString::from));
            spec.env.extend(keys);
        }
        if id == "claude" {
            pin_displaced_folder(&mut spec, "CLAUDE_CONFIG_DIR", folders);
        }
        spec
    });
    let agent = arco_agent_claude::ClaudeAgent::from_spec(spec, own.join("projects"));
    Arc::new(if id == "claude" {
        agent
    } else {
        let name = accounts::harness(id).map(|harness| harness.agent_name(&own));
        agent.with_account(id.into(), name.unwrap_or_default(), &own)
    })
}

/// Pi runs by itself. Earlier versions of Arco went through the `pi-acp` adapter, whose path can
/// still be in the settings.
#[cfg(feature = "pi")]
fn pi_agent(settings: &Settings, data: &std::path::Path) -> Arc<dyn Agent> {
    let config = settings.agents.get("pi");
    let chosen = chosen_program(settings, "pi").filter(|path| {
        path.file_stem()
            .is_none_or(|name| !name.eq_ignore_ascii_case("pi-acp"))
    });
    let program = match chosen {
        Some(path) if path.components().count() == 1 => {
            detection::on_path(&path.to_string_lossy()).unwrap_or_else(|| path.to_owned())
        }
        Some(path) => path.to_owned(),
        None => detection::on_path("pi").unwrap_or_else(|| "pi".into()),
    };
    let keys = crate::service_keys::ServiceKeys::in_folder(data);
    let services = arco_agent_pi::Services::new(
        config.map(|own| own.services.clone()).unwrap_or_default(),
        data.join("pi"),
        Arc::new(move |service| keys.get("pi", service)),
    );
    let agent = arco_agent_pi::PiAgent::new(launch_spec(program, config), pi_sessions(settings));
    Arc::new(
        agent
            .with_services(services)
            .with_connector(local_connector(settings, "pi")),
    )
}

/// The program inherits Arco's environment. When the harness's own agent does not use the folder
/// that Arco inherited, the program has to be told, or new conversations would go to a folder that
/// Arco does not list for it.
#[cfg(any(feature = "codex", feature = "claude"))]
fn pin_displaced_folder(
    spec: &mut arco_agent_api::process::SpawnSpec,
    variable: &str,
    folders: &[PathBuf],
) {
    pin_folder(
        spec,
        variable,
        folders,
        std::env::var_os(variable).as_deref(),
    );
}

#[cfg(any(feature = "codex", feature = "claude"))]
fn pin_folder(
    spec: &mut arco_agent_api::process::SpawnSpec,
    variable: &str,
    folders: &[PathBuf],
    inherited: Option<&std::ffi::OsStr>,
) {
    let Some(own) = folders.first() else {
        return;
    };
    if inherited.is_none_or(|folder| std::path::Path::new(folder) == own) {
        return;
    }
    // Windows ignores case in environment keys. Never let an alias select another folder.
    spec.env
        .retain(|key, _| !key.eq_ignore_ascii_case(variable));
    spec.env.insert(variable.into(), own.as_os_str().to_owned());
}

#[cfg(feature = "codex")]
fn codex_agent(
    settings: &Settings,
    id: &str,
    folders: &[PathBuf],
    data: &std::path::Path,
) -> Arc<dyn Agent> {
    let config = settings.agents.get(id);
    let program = chosen_program(settings, id);
    let (servers, keys) = managed_servers(settings, id, data);
    let mut agent = arco_agent_codex::CodexAgent::from_config(program, |path| {
        let mut spec = launch_spec(path, config);
        spec.env.extend(keys);
        if id == "codex" {
            pin_displaced_folder(&mut spec, "CODEX_HOME", folders);
        }
        spec
    })
    .with_managed_mcp(servers);
    let Some(own) = folders.first() else {
        return Arc::new(agent);
    };
    if id == "codex" {
        agent = agent.in_folder(own.clone());
        if folders.len() > 1 {
            let homes = folders.to_vec();
            agent = agent.with_home_lookup(move |id| crate::history::thread_home(&homes, id));
        }
    } else {
        let name = accounts::harness(id).map(|harness| harness.agent_name(own));
        agent = agent.with_profile(id.to_owned(), name.unwrap_or_default(), own);
    }
    Arc::new(agent)
}

#[cfg(all(test, feature = "codex"))]
#[test]
fn a_program_is_told_its_folder_when_arco_inherited_another() {
    use std::ffi::OsStr;
    let folders = [PathBuf::from("own"), PathBuf::from("shared")];
    let mut spec = arco_agent_api::process::SpawnSpec::new("codex");
    spec.env.insert("codex_home".into(), "added".into());
    spec.env.insert("OTHER".into(), "kept".into());
    let original = spec.env.clone();
    for inherited in [None, Some(OsStr::new("own"))] {
        pin_folder(&mut spec, "CODEX_HOME", &folders, inherited);
        assert_eq!(spec.env, original);
    }
    pin_folder(&mut spec, "CODEX_HOME", &[], Some(OsStr::new("added")));
    assert_eq!(spec.env, original);
    pin_folder(&mut spec, "CODEX_HOME", &folders, Some(OsStr::new("added")));
    assert_eq!(
        spec.env,
        BTreeMap::from([
            ("CODEX_HOME".into(), "own".into()),
            ("OTHER".into(), "kept".into()),
        ])
    );
}

impl Registry {
    // A server-list change cannot affect executable discovery or unrelated accounts.
    #[cfg(any(feature = "codex", feature = "claude"))]
    pub(crate) fn replace_mcp(&self, ids: &[String], settings: &Settings) -> Result<(Self, Self)> {
        if ids
            .iter()
            .any(|id| !matches!(arco_proto::harness_of(id), "codex" | "claude"))
        {
            let fresh = Self::from_settings(settings, &self.data)?;
            for id in ids {
                self.get(id)?;
                fresh.get(id)?;
            }
            let changed: Vec<_> = ids.iter().map(String::as_str).collect();
            return Ok(self.replace(&changed, &fresh));
        }
        let all = Folders::read(settings);
        let unavailable = || crate::bad_request("MCP agent unavailable");
        let mut agents = Vec::new();
        for id in ids {
            self.get(id)?;
            let folders = all.0.get(id).ok_or_else(unavailable)?;
            agents.push(match arco_proto::harness_of(id) {
                #[cfg(feature = "claude")]
                "claude" => claude_agent(settings, id, folders, &self.data),
                #[cfg(feature = "codex")]
                "codex" => codex_agent(settings, id, folders, &self.data),
                _ => return Err(unavailable()),
            });
        }
        let ids: Vec<_> = ids.iter().map(String::as_str).collect();
        Ok(self.replace(&ids, &Self::new(agents)?))
    }
}

#[cfg(feature = "acp")]
fn add_builtin_acp(
    agents: &mut Vec<Arc<dyn Agent>>,
    settings: &Settings,
    #[cfg_attr(not(feature = "antigravity-store"), expect(unused_variables))] folders: &Folders,
    _data: &std::path::Path,
) {
    for builtin in ACP_BUILTINS {
        if removed(settings, builtin.id) {
            continue;
        }
        #[cfg(feature = "antigravity-store")]
        if builtin.id == "antigravity" {
            for (id, folders) in folders.of(builtin.id) {
                if let Some(folder) = folders.first() {
                    agents.push(antigravity_agent(settings, builtin, id, folder));
                }
            }
            continue;
        }
        let mut spec = builtin_spec(settings, builtin, builtin.id);
        if builtin.id == "magpie" {
            spec.env.insert(
                "ARCO_MAGPIE_USAGE_DIR".into(),
                _data.join("magpie-usage").into_os_string(),
            );
        }
        #[cfg(feature = "pi")]
        if builtin.id == "magpie"
            && let Some(service) = settings
                .agents
                .get("magpie")
                .and_then(|c| c.services.first())
        {
            let keys = crate::service_keys::ServiceKeys::in_folder(_data);
            let slot = crate::service::model_services::magpie_key(service);
            let key = keys.get("magpie", &slot).unwrap_or_default();
            let api = service
                .api
                .map(|api| serde_json::json!(api))
                .unwrap_or_default();
            spec.env.retain(|k, _| {
                !matches!(
                    k.to_string_lossy().to_ascii_uppercase().as_str(),
                    "MAGPIE_BASE_URL" | "MAGPIE_API_KEY" | "MAGPIE_KEY_FILE" | "MAGPIE_PROTOCOL"
                )
            });
            spec.env
                .insert("MAGPIE_BASE_URL".into(), service.base_url.as_str().into());
            spec.env.insert("MAGPIE_API_KEY".into(), key.into());
            spec.env.insert(
                "MAGPIE_PROTOCOL".into(),
                api.as_str().unwrap_or("auto").into(),
            );
            if std::env::var_os("MAGPIE_KEY_FILE").is_some() {
                spec.env.insert("MAGPIE_KEY_FILE".into(), "".into());
            }
        }
        let mut agent = builtin_agent(builtin, builtin.id, builtin.name.into(), spec)
            .with_connector(local_connector(settings, builtin.id));
        // Amp's adapter is an npm package of its own. A path the user picked is reported as it is.
        if builtin.id == "amp"
            && chosen_program(settings, builtin.id).is_none()
            && legacy_custom(settings, builtin).is_none()
        {
            agent = agent.with_adapted_cli("amp");
        }
        agents.push(Arc::new(agent));
    }
}

/// Earlier versions of Arco had the user define some of today's built-in agents.
#[cfg(feature = "acp")]
fn legacy_custom<'a>(
    settings: &'a Settings,
    builtin: &AcpBuiltin,
) -> Option<&'a arco_proto::rpc::CustomAcpAgent> {
    let mut custom = settings.custom_acp_agents.iter();
    custom.find(|custom| custom.id == builtin.id)
}

#[cfg(feature = "acp")]
fn builtin_spec(
    settings: &Settings,
    builtin: &AcpBuiltin,
    id: &str,
) -> arco_agent_api::process::SpawnSpec {
    use arco_agent_acp::SpawnSpec;
    let config = settings.agents.get(id);
    let program = chosen_program(settings, id);
    if let (None, Some(custom)) = (program, legacy_custom(settings, builtin)) {
        let mut spec = SpawnSpec::new(resolve_command(&custom.command));
        spec.args.extend(custom.args.iter().map(Into::into));
        spec.env.extend(
            custom
                .env
                .iter()
                .map(|(key, value)| (key.into(), value.into())),
        );
        apply_config(&mut spec, config);
        return spec;
    }
    // Keep the destination even before installation so a refresh can resolve the new file.
    let installed = || {
        let found = builtin.commands.iter().find_map(|cmd| detection::acp(cmd));
        #[cfg(all(windows, target_arch = "x86_64"))]
        if builtin.id == "magpie"
            && let Some(path) = crate::harness::magpie::program()
        {
            return Some(found.filter(|_| !path.is_file()).unwrap_or(path));
        }
        found
    };
    let binary = program
        .map(resolve_binary)
        .or_else(installed)
        .unwrap_or_else(|| PathBuf::from(builtin.commands[0]));
    let mut spec = launch_spec(binary, config);
    acp_defaults(builtin, &mut spec);
    spec
}

#[cfg(feature = "acp")]
fn builtin_agent(
    builtin: &AcpBuiltin,
    id: &str,
    name: String,
    spec: arco_agent_api::process::SpawnSpec,
) -> arco_agent_acp::AcpAgent {
    let agent = arco_agent_acp::AcpAgent::new(id, name, spec);
    match builtin.quota {
        Some(command) => agent.with_quota(command),
        None => agent,
    }
}

/// `agy` takes its folder as an argument. It keeps the sign-in in the system's keychain, which has
/// room for one, unless this variable has it use a file in that folder. So an added agent never
/// shares the sign-in of the harness's own.
#[cfg(feature = "antigravity-store")]
pub(super) fn antigravity_spec(
    settings: &Settings,
    builtin: &AcpBuiltin,
    id: &str,
    folder: &std::path::Path,
) -> arco_agent_api::process::SpawnSpec {
    const FILE_SIGN_IN: &str = "AGY_CLI_FORCE_FILE_TOKEN_STORAGE";
    let added = arco_proto::is_added_agent(id);
    let home = folder.parent();
    let mut spec = builtin_spec(settings, builtin, id);
    if added || std::env::home_dir().as_deref() != home {
        let at = spec.args.iter().position(|arg| arg == "acp");
        let at = at.map_or(spec.args.len(), |at| at + 1);
        spec.args
            .splice(at..at, ["--gemini-dir".into(), folder.into()]);
    }
    if added {
        spec.env.insert(FILE_SIGN_IN.into(), "1".into());
    } else if std::env::var_os(FILE_SIGN_IN).is_some() {
        // Arco was started from a session of an added agent.
        spec.env
            .entry(FILE_SIGN_IN.into())
            .or_insert_with(|| "0".into());
    }
    spec
}

#[cfg(feature = "antigravity-store")]
fn antigravity_agent(
    settings: &Settings,
    builtin: &AcpBuiltin,
    id: &str,
    folder: &std::path::Path,
) -> Arc<dyn Agent> {
    let added = arco_proto::is_added_agent(id);
    let home = folder.parent().unwrap_or(folder);
    let spec = antigravity_spec(settings, builtin, id, folder);
    let name = accounts::harness(id)
        .filter(|_| added)
        .map_or_else(|| builtin.name.into(), |harness| harness.agent_name(folder));
    let agent = builtin_agent(builtin, id, name, spec)
        .with_folder(folder.into(), added)
        .with_connector(local_connector(settings, id));
    Arc::new(antigravity::Antigravity::new(agent, home.to_owned()))
}

#[cfg(feature = "acp")]
fn add_custom_acp(agents: &mut Vec<Arc<dyn Agent>>, settings: &Settings) {
    use arco_agent_acp::{AcpAgent, SpawnSpec};
    let built_in_count = agents.len();
    for custom in &settings.custom_acp_agents {
        if removed(settings, &custom.id)
            || ACP_BUILTINS.iter().any(|b| b.id == custom.id)
            || arco_proto::is_added_agent(&custom.id)
            || agents[..built_in_count]
                .iter()
                .any(|agent| agent.id() == custom.id)
        {
            continue;
        }
        let config = settings.agents.get(&custom.id);
        let command = config
            .and_then(|config| config.binary_path.as_ref())
            .unwrap_or(&custom.command);
        let mut spec = SpawnSpec::new(resolve_command(command));
        spec.args.extend(custom.args.iter().map(Into::into));
        spec.env.extend(
            custom
                .env
                .iter()
                .map(|(key, value)| (key.into(), value.into())),
        );
        apply_config(&mut spec, config);
        let wrapped = !spec.args.is_empty()
            && spec
                .program
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|name| {
                    matches!(
                        name.to_ascii_lowercase().as_str(),
                        "pwsh"
                            | "powershell"
                            | "node"
                            | "python"
                            | "python3"
                            | "bash"
                            | "sh"
                            | "cmd"
                    )
                });
        let agent = AcpAgent::new(&custom.id, &custom.name, spec)
            .with_connector(local_connector(settings, &custom.id));
        agents.push(Arc::new(if wrapped {
            agent.with_handshake_version()
        } else {
            agent
        }));
    }
}

#[cfg(feature = "acp")]
pub(super) fn leading_options(args: &[std::ffi::OsString]) -> &[std::ffi::OsString] {
    let end = args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len());
    &args[..end]
}

#[cfg(feature = "acp")]
pub(super) fn acp_defaults(builtin: &AcpBuiltin, spec: &mut arco_agent_api::process::SpawnSpec) {
    if builtin.id == "devin" {
        let leading_len = leading_options(&spec.args).len();
        if !spec.args[..leading_len].iter().any(|arg| {
            arg == "--process-model" || arg.to_string_lossy().starts_with("--process-model=")
        }) {
            spec.args
                .splice(..0, ["--process-model".into(), "in-process".into()]);
        }
        let leading_len = leading_options(&spec.args).len();
        if let Some(index) = spec.args[..leading_len].iter().position(|arg| arg == "acp") {
            let acp = spec.args.remove(index);
            spec.args.insert(0, acp);
        } else {
            spec.args.insert(0, "acp".into());
        }
    } else if builtin.id == "deepseek" {
        let leading = leading_options(&spec.args);
        let has_profile = leading.iter().enumerate().any(|(index, arg)| {
            arg.to_string_lossy().starts_with("--profile=")
                || (arg == "--profile" && leading.get(index + 1).is_some())
        });
        if !has_profile {
            spec.args.splice(..0, ["--profile".into(), "acp".into()]);
        }
    } else if !builtin.default_args.is_empty() {
        let defaults: Vec<std::ffi::OsString> =
            builtin.default_args.iter().map(Into::into).collect();
        let leading = leading_options(&spec.args);
        if builtin.default_args == ["acp"] {
            if let Some(index) = leading.iter().position(|arg| arg == "acp") {
                let acp = spec.args.remove(index);
                spec.args.insert(0, acp);
            } else {
                spec.args.insert(0, "acp".into());
            }
        } else if !leading.starts_with(&defaults)
            && !defaults.iter().all(|flag| leading.contains(flag))
        {
            spec.args.splice(..0, defaults);
        }
    }
    for (key, value) in builtin.default_env {
        spec.env
            .entry(OsStr::new(key).to_os_string())
            .or_insert_with(|| OsStr::new(value).to_os_string());
    }
}
