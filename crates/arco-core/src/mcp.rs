//! Explicit, per-agent MCP launch options. Never edit an agent's own files.
use arco_proto::rpc::{McpInvalid as Invalid, McpServer};
#[cfg(any(feature = "claude", feature = "codex"))]
use serde_json::{Value, json};
use std::collections::HashSet;

#[cfg(all(feature = "claude", feature = "codex"))]
pub(crate) mod host;
#[cfg(any(feature = "claude", feature = "codex"))]
mod keys;
#[cfg(all(feature = "claude", feature = "codex"))]
pub(crate) mod probe;
#[cfg(all(feature = "claude", feature = "codex"))]
pub(crate) mod sign_in;
#[cfg(any(feature = "claude", feature = "codex"))]
use keys::Given;
#[cfg(any(feature = "claude", feature = "codex"))]
pub use keys::{MAX_KEY, variables};
#[cfg(any(feature = "claude", feature = "codex"))]
pub(crate) use keys::{check_clashes, check_keys, gone, launch, left_out, owner};
#[cfg(all(feature = "claude", feature = "codex"))]
pub(crate) use keys::{is_kept, stored_key};

/// The connector of DevSessionArchive, when it is installed here.
pub(crate) fn connector() -> Option<McpServer> {
    use std::path::{Path, PathBuf};
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("DevSessionArchive/connect");
    let script = root.join("connect.py");
    let interpreter = root.join("python.path");
    if !script.is_file() || std::fs::metadata(&interpreter).ok()?.len() > 2048 {
        return None;
    }
    let command = std::fs::read_to_string(interpreter).ok()?.trim().to_owned();
    let exe = Path::new(&command);
    if !exe.is_absolute() || !exe.is_file() || !exe.file_name()?.eq_ignore_ascii_case("python.exe")
    {
        return None;
    }
    Some(McpServer {
        name: "hindsight-vm".into(),
        command,
        args: vec!["-I".into(), "-B".into(), script.to_str()?.into()],
        enabled: true,
        ..Default::default()
    })
}

pub fn validate(servers: &[McpServer]) -> Result<(), Invalid> {
    let mut names = HashSet::new();
    let size = serde_json::to_vec(servers).map_or(usize::MAX, |json| json.len());
    if servers.len() > 32 || size > 8192 {
        return Err(Invalid::TooMany);
    }
    for s in servers {
        if s.name.is_empty()
            || s.name.len() > 64
            || !s
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || !names.insert(s.name.to_ascii_lowercase())
        {
            return Err(Invalid::Name);
        }
        for key in s
            .env_vars
            .iter()
            .chain((!s.bearer_env.is_empty()).then_some(&s.bearer_env))
        {
            if key.is_empty()
                || key.starts_with(|c: char| c.is_ascii_digit())
                || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err(Invalid::Variable);
            }
            if arco_agent_api::process::decides_code(key) {
                return Err(Invalid::CodeVariable);
            }
        }
        if s.url.is_empty() {
            if s.command.trim().is_empty()
                || !s.bearer_env.is_empty()
                || s.args
                    .iter()
                    .chain([&s.command])
                    .any(|a| a.chars().any(char::is_control))
            {
                return Err(Invalid::Command);
            }
        } else {
            let url = reqwest::Url::parse(&s.url).map_err(|_| Invalid::Address)?;
            let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
            if !(url.scheme() == "https" || (url.scheme() == "http" && local))
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
                || s.url.chars().any(char::is_control)
                || !s.command.is_empty()
                || !s.args.is_empty()
                || !s.env_vars.is_empty()
            {
                return Err(Invalid::Address);
            }
        }
    }
    Ok(())
}

// JSON strings and arrays of strings are valid TOML here because control characters
// are rejected before rendering. Never concatenate unquoted user values.
#[cfg(any(feature = "claude", feature = "codex"))]
fn launch_args(servers: &[McpServer], claude: bool, given: &Given) -> Vec<String> {
    let mut args = Vec::new();
    let mut map = serde_json::Map::new();
    for s in servers.iter().filter(|s| s.enabled) {
        let bearer = given.name(s, &s.bearer_env).filter(|name| !name.is_empty());
        if claude {
            let config = if s.url.is_empty() {
                let env: serde_json::Map<_, _> = s
                    .env_vars
                    .iter()
                    .filter_map(|k| Some((k.clone(), json!(format!("${{{}}}", given.name(s, k)?)))))
                    .collect();
                let args: Vec<_> = s.args.iter().map(|arg| given.refer(s, arg)).collect();
                json!({"type":"stdio","command":given.refer(s, &s.command),"args":args,"env":env})
            } else {
                let mut c = json!({"type":"http","url":given.refer(s, &s.url)});
                if let Some(name) = bearer {
                    c["headers"] = json!({"Authorization":format!("Bearer ${{{name}}}")});
                }
                c
            };
            map.insert(s.name.clone(), config);
        } else {
            let fields = if s.url.is_empty() {
                let names = s.env_vars.iter().filter_map(|k| given.name(s, k));
                format!(
                    "command={},args={},env_vars={}",
                    json!(s.command),
                    json!(s.args),
                    json!(names.collect::<Vec<_>>())
                )
            } else if let Some(name) = bearer {
                format!("url={},bearer_token_env_var={}", json!(s.url), json!(name))
            } else {
                format!("url={}", json!(s.url))
            };
            args.extend(["-c".into(), format!("mcp_servers.{}={{{fields}}}", s.name)]);
        }
    }
    if !map.is_empty() {
        args.extend([
            "--mcp-config".into(),
            json!({"mcpServers":Value::Object(map)}).to_string(),
        ]);
    }
    args
}

/// Recheck on enable, since another client can change the native file after the UI scan.
#[cfg(feature = "codex")]
pub(crate) async fn check_native(
    home: &std::path::Path,
    id: &str,
    previous: &arco_proto::rpc::Settings,
    current: &arco_proto::rpc::Settings,
) -> arco_agent_api::Result<()> {
    if !matches!(arco_proto::harness_of(id), "codex" | "claude") {
        return Ok(());
    }
    let Some(next) = current.agents.get(id) else {
        return Ok(());
    };
    let Some(servers) = next.mcp_servers.as_deref() else {
        return Ok(());
    };
    let claude = crate::history::is_claude(id);
    let path = native_path(home, id, current);
    let old = previous
        .agents
        .get(id)
        .filter(|p| p.enabled == next.enabled && native_path(home, id, previous) == path)
        .and_then(|p| p.mcp_servers.as_deref())
        .unwrap_or_default();
    let changed: Vec<_> = servers
        .iter()
        .filter(|s| s.enabled && !old.contains(s))
        .map(|s| s.name.clone())
        .collect();
    if changed.is_empty() {
        return Ok(());
    }
    let names = tokio::task::spawn_blocking(move || native_names(&path, claude))
        .await
        .map_err(crate::internal)?
        .map_err(crate::bad_request)?;
    if changed
        .iter()
        .any(|s| names.iter().any(|n| n.eq_ignore_ascii_case(s)))
    {
        return Err(crate::bad_request(
            "Name already used by agent. Rescan and choose another name.",
        ));
    }
    Ok(())
}

/// The agent's own configuration file, whose server names Arco must not reuse. The default Codex
/// agent's home follows the registry, so a profile named by an inherited `CODEX_HOME` is not
/// checked in its place.
#[cfg(feature = "codex")]
pub(crate) fn native_path(
    home: &std::path::Path,
    id: &str,
    settings: &arco_proto::rpc::Settings,
) -> std::path::PathBuf {
    let claude = crate::history::is_claude(id);
    let key = if claude {
        "CLAUDE_CONFIG_DIR"
    } else {
        "CODEX_HOME"
    };
    let configured = settings
        .agents
        .get(id)
        .and_then(|config| config.env.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)))
        .map(|(_, v)| std::path::PathBuf::from(v));
    if claude {
        // Without a folder of its own Claude Code keeps this file beside `~/.claude`.
        let own = crate::registry::own_folder(settings, "claude", home);
        let own = (own != home.join(".claude")).then_some(own);
        let folder = configured.or(own);
        return folder.as_deref().unwrap_or(home).join(".claude.json");
    }
    configured
        .unwrap_or_else(|| crate::registry::own_folder(settings, "codex", home))
        .join("config.toml")
}

#[cfg(feature = "codex")]
pub(crate) fn native_names(
    path: &std::path::Path,
    claude: bool,
) -> Result<Vec<String>, &'static str> {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(_) => return Err("Cannot open agent configuration"),
    };
    let mut text = String::new();
    file.take(2_097_153)
        .read_to_string(&mut text)
        .map_err(|_| "Cannot read agent configuration")?;
    if text.len() > 2_097_152 {
        return Err("Agent configuration exceeds 2 MiB");
    }
    let mut names: Vec<_> = if claude {
        let v: Value = serde_json::from_str(&text).map_err(|_| "Invalid Claude JSON")?;
        v["mcpServers"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.keys().cloned())
            .collect()
    } else {
        let doc = text
            .parse::<toml_edit::DocumentMut>()
            .map_err(|_| "Invalid Codex TOML")?;
        doc.get("mcp_servers")
            .and_then(|v| v.as_table_like())
            .into_iter()
            .flat_map(|m| m.iter().map(|(k, _)| k.to_owned()))
            .collect()
    };
    names.sort();
    Ok(names)
}

#[cfg(all(test, any(feature = "claude", feature = "codex")))]
mod tests {
    use super::*;
    #[test]
    fn mcp_launch_is_scoped_and_escaped() {
        let launch_args = |servers: &[McpServer], claude| launch(servers, claude, "".as_ref()).0;
        let mut s = McpServer {
            name: "demo".into(),
            command: "C:\\My App\\x.exe".into(),
            args: vec!["a\"b".into()],
            env_vars: vec!["KEY".into()],
            ..Default::default()
        };
        assert!(launch_args(&[s.clone()], false).is_empty());
        s.enabled = true;
        validate(&[s.clone()]).unwrap();
        #[cfg(feature = "codex")]
        {
            let args = launch_args(std::slice::from_ref(&s), false);
            let config = args[1].parse::<toml_edit::DocumentMut>().unwrap();
            assert_eq!(
                config["mcp_servers"]["demo"]["args"][0].as_str(),
                Some("a\"b")
            );
        }
        assert_eq!(
            serde_json::from_str::<Value>(&launch_args(&[s.clone()], true)[1]).unwrap()["mcpServers"]
                ["demo"]["env"]["KEY"],
            "${KEY}"
        );
        assert!(validate(&[s.clone(), s.clone()]).is_err());
        s.name = "x.y".into();
        assert!(validate(&[s]).is_err());
    }

    #[cfg(feature = "codex")]
    #[test]
    fn native_names_do_not_export_agent_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        let codex =
            "[mcp_servers.local]\ncommand='unused'\n[mcp_servers.local.env]\nKEY='private'\n";
        std::fs::write(&path, codex).unwrap();
        assert_eq!(native_names(&path, false).unwrap(), ["local"]);
        let claude = r#"{"mcpServers":{"remote":{"url":"https://example.test"}}}"#;
        std::fs::write(&path, claude).unwrap();
        assert_eq!(native_names(&path, true).unwrap(), ["remote"]);
    }

    #[cfg(feature = "codex")]
    #[test]
    fn native_names_come_from_the_home_each_agent_uses() {
        use arco_proto::rpc::{AgentSettings, Settings};
        use std::path::Path;
        let with = |key: &str, dir: &str| AgentSettings {
            env: std::collections::BTreeMap::from([(key.to_owned(), dir.to_owned())]),
            ..Default::default()
        };
        let mut settings = Settings::default();
        settings.agents.insert(
            "codex-0123456789abcdef".into(),
            with("codex_home", "profile"),
        );
        settings
            .agents
            .insert("codex".into(), with("CODEX_HOME", "primary"));
        settings
            .agents
            .insert("claude".into(), with("CLAUDE_CONFIG_DIR", "claude"));
        let home = Path::new("home");
        let path = |id| native_path(home, id, &settings);
        assert_eq!(
            path("codex-0123456789abcdef"),
            Path::new("profile").join("config.toml")
        );
        assert_eq!(path("codex"), Path::new("primary").join("config.toml"));
        assert_eq!(path("claude"), Path::new("claude").join(".claude.json"));
    }
}
