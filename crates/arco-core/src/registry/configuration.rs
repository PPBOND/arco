use super::*;

pub(super) fn built_ins(
    _settings: &Settings,
    #[cfg(feature = "codex")] roots: &[PathBuf],
    #[cfg(feature = "codex")] profiles: &BTreeMap<String, PathBuf>,
) -> Vec<Arc<dyn Agent>> {
    #[allow(unused_mut)]
    let mut agents: Vec<Arc<dyn Agent>> = Vec::new();
    #[cfg(feature = "claude")]
    agents.push(claude_agent(_settings));
    #[cfg(feature = "codex")]
    add_codex_agents(&mut agents, _settings, roots, profiles);
    #[cfg(feature = "acp")]
    {
        add_builtin_acp(&mut agents, _settings);
        add_custom_acp(&mut agents, _settings);
    }
    agents
}

#[cfg(any(feature = "codex", feature = "claude"))]
fn managed_args(settings: &Settings, id: &str) -> Vec<String> {
    settings
        .agents
        .get(id)
        .and_then(|c| c.mcp_servers.as_deref())
        .filter(|servers| crate::mcp::validate(servers).is_ok())
        .map(|servers| crate::mcp::launch_args(servers, id == "claude"))
        .unwrap_or_default()
}

#[cfg(feature = "claude")]
fn claude_binary(settings: &Settings) -> Option<PathBuf> {
    let config = settings.agents.get("claude");
    match binary_override(config) {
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

pub(crate) fn validate_change(previous: &Settings, current: &Settings) -> Result<()> {
    for (id, cfg) in &current.agents {
        if previous.agents.get(id) == Some(cfg) {
            continue;
        }
        let Some(servers) = cfg.mcp_servers.as_deref() else {
            continue;
        };
        if !matches!(id.as_str(), "codex" | "claude") && !is_codex_profile(id) {
            return Err(crate::bad_request("Unsupported MCP agent"));
        }
        crate::mcp::validate(servers).map_err(crate::bad_request)?;
        #[cfg(feature = "claude")]
        if id == "claude"
            && servers.iter().any(|s| s.enabled)
            && claude_binary(current).as_deref().is_some_and(batch)
        {
            return Err(crate::bad_request(
                "Select a native Claude .exe before enabling MCP. Batch launchers cannot accept JSON arguments.",
            ));
        }
    }
    Ok(())
}

#[cfg(feature = "claude")]
fn claude_agent(settings: &Settings) -> Arc<dyn Agent> {
    let config = settings.agents.get("claude");
    let spec = claude_binary(settings).map(|path| {
        let mut spec = launch_spec(path, config);
        if !batch(&spec.program) {
            spec.args.extend(
                managed_args(settings, "claude")
                    .into_iter()
                    .map(std::ffi::OsString::from),
            );
        }
        spec
    });
    Arc::new(arco_agent_claude::ClaudeAgent::from_spec(
        spec,
        claude_projects(settings),
    ))
}

/// The runtime inherits Arco's environment. A primary home chosen over the inherited `CODEX_HOME`
/// must be passed explicitly, or new sessions would be written to the home Arco does not list.
#[cfg(feature = "codex")]
fn pin_displaced_home(
    spec: &mut arco_agent_api::process::SpawnSpec,
    roots: &[PathBuf],
    inherited: Option<&std::ffi::OsStr>,
) {
    let Some(primary) = roots.first() else {
        return;
    };
    if inherited.is_none_or(|home| std::path::Path::new(home) == primary) {
        return;
    }
    // Windows ignores case in environment keys. Never let an alias select another home.
    spec.env
        .retain(|key, _| !key.eq_ignore_ascii_case("CODEX_HOME"));
    spec.env
        .insert("CODEX_HOME".into(), primary.as_os_str().to_owned());
}

#[cfg(feature = "codex")]
fn codex_agent(settings: &Settings, id: &str, roots: &[PathBuf]) -> Arc<dyn Agent> {
    let config = settings.agents.get(id);
    let inherited = std::env::var_os("CODEX_HOME");
    let mut agent = arco_agent_codex::CodexAgent::from_config(binary_override(config), |path| {
        let mut spec = launch_spec(path, config);
        if id == "codex" {
            pin_displaced_home(&mut spec, roots, inherited.as_deref());
        }
        spec
    })
    .with_managed_mcp(managed_args(settings, id));
    if is_codex_profile(id) {
        let home = &roots[0];
        agent = agent.with_profile(id.to_owned(), codex_profile_name(home), home);
    } else if roots.len() > 1 {
        let homes = roots.to_vec();
        agent = agent.with_home_lookup(move |id| crate::history::thread_home(&homes, id));
    }
    Arc::new(agent)
}

#[cfg(feature = "codex")]
fn add_codex_agents(
    agents: &mut Vec<Arc<dyn Agent>>,
    settings: &Settings,
    roots: &[PathBuf],
    profiles: &BTreeMap<String, PathBuf>,
) {
    agents.push(codex_agent(settings, "codex", roots));
    for (id, home) in profiles {
        agents.push(codex_agent(settings, id, std::slice::from_ref(home)))
    }
}

#[cfg(all(test, feature = "codex"))]
#[test]
fn codex_runtime_receives_a_primary_home_chosen_over_the_inherited_one() {
    use std::ffi::OsStr;
    let roots = [PathBuf::from("primary"), PathBuf::from("shared")];
    let mut spec = arco_agent_api::process::SpawnSpec::new("codex");
    spec.env.insert("codex_home".into(), "profile".into());
    spec.env.insert("OTHER".into(), "kept".into());
    let original = spec.env.clone();
    for inherited in [None, Some(OsStr::new("primary"))] {
        pin_displaced_home(&mut spec, &roots, inherited);
        assert_eq!(spec.env, original);
    }
    pin_displaced_home(&mut spec, &[], Some(OsStr::new("profile")));
    assert_eq!(spec.env, original);
    pin_displaced_home(&mut spec, &roots, Some(OsStr::new("profile")));
    assert_eq!(
        spec.env,
        BTreeMap::from([
            ("CODEX_HOME".into(), "primary".into()),
            ("OTHER".into(), "kept".into()),
        ])
    );
}

impl Registry {
    // A server-list change cannot affect executable discovery or unrelated accounts.
    #[cfg(any(feature = "codex", feature = "claude"))]
    pub(crate) fn replace_mcp(&self, id: &str, settings: &Settings) -> Result<(Self, Self)> {
        let agent: Arc<dyn Agent> = match id {
            #[cfg(feature = "claude")]
            "claude" => claude_agent(settings),
            #[cfg(feature = "codex")]
            "codex" => codex_agent(
                settings,
                id,
                self.history_paths
                    .get(id)
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
            ),
            #[cfg(feature = "codex")]
            _ if is_codex_profile(id) => {
                let roots = self
                    .history_paths
                    .get(id)
                    .filter(|paths| {
                        paths.len() == 1 && codex_profile_id(&paths[0]).as_deref() == Some(id)
                    })
                    .ok_or_else(|| crate::bad_request("Codex profile no longer available"))?;
                codex_agent(settings, id, roots)
            }
            _ => return Err(crate::bad_request("MCP agent unavailable")),
        };
        self.get(id)?;
        Ok(self.replace_one(id, &Self::new([agent])?))
    }
}

#[cfg(feature = "acp")]
fn add_builtin_acp(agents: &mut Vec<Arc<dyn Agent>>, settings: &Settings) {
    use arco_agent_acp::{AcpAgent, SpawnSpec};
    for builtin in ACP_BUILTINS {
        let config = settings.agents.get(builtin.id);
        let explicit_override = config.is_some_and(|c| c.binary_path.is_some());
        let legacy_custom = settings
            .custom_acp_agents
            .iter()
            .find(|custom| custom.id == builtin.id);
        let spec = if let (false, Some(custom)) = (explicit_override, legacy_custom) {
            let mut custom_spec = SpawnSpec::new(resolve_command(&custom.command));
            custom_spec.args.extend(custom.args.iter().map(Into::into));
            custom_spec.env.extend(
                custom
                    .env
                    .iter()
                    .map(|(key, value)| (key.into(), value.into())),
            );
            apply_config(&mut custom_spec, config);
            custom_spec
        } else {
            let binary = binary_override(config)
                .map(resolve_binary)
                .or_else(|| builtin.commands.iter().find_map(|cmd| detection::acp(cmd)))
                .unwrap_or_else(|| PathBuf::from(builtin.commands[0]));
            let mut builtin_spec = launch_spec(binary, config);
            acp_defaults(builtin, &mut builtin_spec);
            builtin_spec
        };
        let mut agent = AcpAgent::new(builtin.id, builtin.name, spec);
        if let Some(command) = builtin.quota {
            agent = agent.with_quota(command);
        }
        #[cfg(feature = "antigravity-store")]
        if builtin.id == "antigravity"
            && let Some(home) = std::env::home_dir()
        {
            agents.push(Arc::new(antigravity::Antigravity::new(agent, home)));
            continue;
        }
        agents.push(Arc::new(agent));
    }
}

#[cfg(feature = "acp")]
fn add_custom_acp(agents: &mut Vec<Arc<dyn Agent>>, settings: &Settings) {
    use arco_agent_acp::{AcpAgent, SpawnSpec};
    let built_in_count = agents.len();
    for custom in &settings.custom_acp_agents {
        if is_codex_profile(&custom.id)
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
        agents.push(Arc::new(AcpAgent::new(&custom.id, &custom.name, spec)));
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
