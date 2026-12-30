//! What this computer has for MCP servers besides the settings.
use super::*;
use arco_proto::rpc::{McpHostResult, McpNative, Settings};
use std::path::Path;

/// The runners of packages.
const RUNNERS: [&str; 2] = ["npx", "uvx"];

/// Reads the configuration files of these agents and what else decides which servers can be added.
pub(crate) fn describe(settings: &Settings, home: &Path, agents: Vec<String>) -> McpHostResult {
    let agents = agents.into_iter().map(|agent_id| {
        let path = native_path(home, &agent_id, settings);
        McpNative {
            names: native_names(&path, crate::history::is_claude(&agent_id)).ok(),
            path: path.to_string_lossy().into_owned(),
            agent_id,
        }
    });
    let runners = RUNNERS
        .into_iter()
        .filter(|name| probe::locate(name).is_some());
    // Names alone. A value can be a secret.
    let variables = std::env::vars_os().filter(|(_, value)| !value.is_empty());
    McpHostResult {
        agents: agents.collect(),
        runners: runners.map(str::to_owned).collect(),
        variables: variables
            .filter_map(|(name, _)| name.into_string().ok())
            .collect(),
        connector: connector(),
    }
}

pub(super) use super::connector;

pub(super) fn is_connector(server: &McpServer) -> bool {
    server
        .args
        .last()
        .is_some_and(|script| script.ends_with("connect.py"))
        && connector()
            .is_some_and(|known| known.command == server.command && known.args == server.args)
}

#[test]
fn names_of_agents_and_variables_come_without_their_values() {
    let home = tempfile::tempdir().unwrap();
    let mut settings = Settings::default();
    let own = "[mcp_servers.local]\ncommand='unused'\n[mcp_servers.local.env]\nKEY='private'\n";
    for (agent, variable, file, text) in [
        ("codex", "CODEX_HOME", "config.toml", own),
        ("claude", "CLAUDE_CONFIG_DIR", ".claude.json", "not JSON"),
    ] {
        let folder = home.path().join(agent);
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join(file), text).unwrap();
        let agent = settings.agents.entry(agent.into()).or_default();
        let folder = folder.to_string_lossy().into_owned();
        agent.env.insert(variable.into(), folder);
    }
    let found = describe(
        &settings,
        home.path(),
        vec!["codex".into(), "claude".into()],
    );
    assert_eq!(
        found.agents[0].names.as_deref(),
        Some(&["local".to_owned()][..])
    );
    // A file that cannot be read is no reason to take any name.
    assert_eq!(found.agents[1].names, None);
    assert!(
        found
            .variables
            .iter()
            .any(|name| name.eq_ignore_ascii_case("PATH"))
    );
    let text = serde_json::to_string(&found).unwrap();
    assert!(!text.contains("private"));
}
