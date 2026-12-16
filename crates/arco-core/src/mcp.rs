//! Explicit, per-agent MCP launch options. Never edit an agent's own files.
use arco_proto::rpc::McpServer;
use serde_json::{Value, json};
use std::collections::HashSet;

pub fn validate(servers: &[McpServer]) -> Result<(), &'static str> {
    let mut names = HashSet::new();
    if servers.len() > 32
        || serde_json::to_vec(servers)
            .map_err(|_| "Invalid MCP data")?
            .len()
            > 8192
    {
        return Err("MCP limit: 32 servers / 8 KiB per agent");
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
            return Err("Use a unique MCP name (A-Z, a-z, 0-9, _ or -, up to 64 characters)");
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
                return Err("Enter an environment variable name, not a secret");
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
                return Err("Invalid stdio command or arguments");
            }
        } else {
            let url = reqwest::Url::parse(&s.url).map_err(|_| "Invalid MCP URL")?;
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
                return Err("Use HTTPS or loopback HTTP without credentials, query or fragment");
            }
        }
    }
    Ok(())
}

// JSON strings and arrays of strings are valid TOML here because control characters
// are rejected before rendering. Never concatenate unquoted user values.
pub(crate) fn launch_args(servers: &[McpServer], claude: bool) -> Vec<String> {
    let mut args = Vec::new();
    let mut map = serde_json::Map::new();
    for s in servers.iter().filter(|s| s.enabled) {
        if claude {
            let config = if s.url.is_empty() {
                let env: serde_json::Map<_, _> = s
                    .env_vars
                    .iter()
                    .map(|k| (k.clone(), json!(format!("${{{k}}}"))))
                    .collect();
                json!({"type":"stdio","command":s.command,"args":s.args,"env":env})
            } else {
                let mut c = json!({"type":"http","url":s.url});
                if !s.bearer_env.is_empty() {
                    c["headers"] = json!({"Authorization":format!("Bearer ${{{}}}",s.bearer_env)});
                }
                c
            };
            map.insert(s.name.clone(), config);
        } else {
            let fields = if s.url.is_empty() {
                format!(
                    "command={},args={},env_vars={}",
                    json!(s.command),
                    json!(s.args),
                    json!(s.env_vars)
                )
            } else if s.bearer_env.is_empty() {
                format!("url={}", json!(s.url))
            } else {
                format!(
                    "url={},bearer_token_env_var={}",
                    json!(s.url),
                    json!(s.bearer_env)
                )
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
    previous: Option<&arco_proto::rpc::AgentSettings>,
    next: &arco_proto::rpc::AgentSettings,
) -> arco_agent_api::Result<()> {
    let Some(servers) = next.mcp_servers.as_deref() else {
        return Ok(());
    };
    let claude = id == "claude";
    let key = if claude {
        "CLAUDE_CONFIG_DIR"
    } else {
        "CODEX_HOME"
    };
    let path_for = |cfg: &arco_proto::rpc::AgentSettings| {
        let dir = cfg
            .env
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str());
        native_path(home, claude, dir)
    };
    let path = path_for(next);
    let old = previous
        .filter(|p| p.enabled == next.enabled && path_for(p) == path)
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

#[cfg(feature = "codex")]
pub fn native_path(
    home: &std::path::Path,
    claude: bool,
    configured: Option<&str>,
) -> std::path::PathBuf {
    let key = if claude {
        "CLAUDE_CONFIG_DIR"
    } else {
        "CODEX_HOME"
    };
    let dir = configured
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os(key).map(std::path::PathBuf::from));
    if claude {
        dir.as_deref().unwrap_or(home).join(".claude.json")
    } else {
        dir.unwrap_or_else(|| home.join(".codex"))
            .join("config.toml")
    }
}

#[cfg(feature = "codex")]
pub fn native_names(path: &std::path::Path, claude: bool) -> Result<Vec<String>, &'static str> {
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mcp_launch_is_scoped_and_escaped() {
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
}
