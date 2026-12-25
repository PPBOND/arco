//! Keys of MCP servers. The settings name only the variable that a server reads. A key that the
//! user gives to Arco is kept with its other keys, and goes into the environment of the agents
//! that use the server.
use super::*;
use crate::service_keys::ServiceKeys;
use arco_proto::rpc::McpKeysParams;
use std::{ffi::OsString, path::Path};

pub const MAX_KEY: usize = 4096;

/// The variables that a server reads.
pub fn variables(server: &McpServer) -> impl Iterator<Item = &String> {
    let bearer = (!server.bearer_env.is_empty()).then_some(&server.bearer_env);
    server.env_vars.iter().chain(bearer)
}

pub(crate) fn owner(server: &str) -> String {
    format!("mcp/{}", server.to_ascii_lowercase())
}

/// The key that the user gave to Arco. `data` is Arco's own folder.
pub(crate) fn stored_key(data: &Path, server: &str, variable: &str) -> Option<String> {
    ServiceKeys::in_folder(data).get(&owner(server), variable)
}

pub(crate) fn launch_env(servers: &[McpServer], data: &Path) -> Vec<(OsString, OsString)> {
    if data.as_os_str().is_empty() {
        return Vec::new();
    }
    let keys = ServiceKeys::in_folder(data);
    let servers = servers.iter().filter(|server| server.enabled);
    let read = servers.flat_map(|server| variables(server).map(move |name| (server, name)));
    read.filter_map(|(server, name)| {
        let key = keys.get(&owner(&server.name), name)?;
        Some((name.into(), key.into()))
    })
    .collect()
}

pub(crate) fn check_keys(params: &McpKeysParams) -> Result<(), &'static str> {
    // A server that reads these variables has to be one that Arco takes.
    validate(&[McpServer {
        name: params.server.clone(),
        command: "server".into(),
        env_vars: params.keys.keys().cloned().collect(),
        ..McpServer::default()
    }])
    .map_err(Invalid::message)?;
    let plain = |key: &String| key.len() <= MAX_KEY && !key.trim().contains(char::is_control);
    if params.keys.values().all(plain) {
        Ok(())
    } else {
        Err("Paste the whole key and nothing else")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_get_the_keys_of_the_servers_they_use() {
        let data = tempfile::tempdir().unwrap();
        let keys = ServiceKeys::in_folder(data.path());
        for (server, name, key) in [
            ("GitHub", "GITHUB_TOKEN", "one"),
            ("maps", "MAPS_KEY", "two"),
            ("off", "OFF_KEY", "three"),
        ] {
            keys.set(&owner(server), name, Some(key)).unwrap();
        }
        let server = |name: &str, variable: &str, enabled| McpServer {
            name: name.into(),
            env_vars: vec![variable.into(), "FROM_THE_SYSTEM".into()],
            enabled,
            ..McpServer::default()
        };
        let mut servers = vec![
            server("maps", "MAPS_KEY", true),
            server("off", "OFF_KEY", false),
        ];
        servers.push(McpServer {
            name: "github".into(),
            bearer_env: "GITHUB_TOKEN".into(),
            enabled: true,
            ..McpServer::default()
        });
        let given = launch_env(&servers, data.path());
        assert_eq!(
            given,
            [
                ("MAPS_KEY".into(), "two".into()),
                ("GITHUB_TOKEN".into(), "one".into()),
            ]
        );
        assert!(launch_env(&servers, Path::new("")).is_empty());
        let file = std::fs::read_to_string(data.path().join("service-keys.json")).unwrap();
        assert!(cfg!(not(windows)) || !file.contains("\"one\""), "{file}");
    }

    #[test]
    fn a_key_has_a_plain_name_and_no_line_breaks() {
        let check = |server: &str, name: &str, key: &str| {
            check_keys(&McpKeysParams {
                server: server.into(),
                keys: [(name.to_owned(), key.to_owned())].into(),
            })
        };
        assert!(check("github", "GITHUB_TOKEN", " abc\n").is_ok());
        assert!(check("github", "GITHUB_TOKEN", "").is_ok());
        assert!(check("github", "GITHUB_TOKEN", "a\nb").is_err());
        assert!(check("git hub", "GITHUB_TOKEN", "abc").is_err());
        // These decide what a program runs, whoever asks for them.
        for name in ["NODE_OPTIONS", "Path", "LD_PRELOAD", "https_proxy", "1KEY"] {
            assert!(check("github", name, "abc").is_err(), "{name}");
        }
    }
}
