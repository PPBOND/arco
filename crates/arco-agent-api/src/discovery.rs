use super::*;

pub(super) fn codex_subagent(source: &str) -> bool {
    let source = source.to_ascii_lowercase();
    source.contains("subagent") || source.contains("sub_agent")
}

pub fn codex_web_source(source: &serde_json::Value) -> bool {
    matches!(
        source.as_str().or_else(|| source["custom"].as_str()),
        Some("chatgpt" | "cloud")
    )
}

pub fn codex_internal_source(source: &serde_json::Value) -> bool {
    source.as_str().map_or_else(
        || {
            source.as_object().is_some_and(|fields| {
                fields.iter().any(|(key, value)| {
                    codex_subagent(key) || value.as_str().is_some_and(codex_subagent)
                })
            })
        },
        codex_subagent,
    )
}

/// Codex stores the assigned task name in the last component of the agent path.
pub fn codex_child_label(
    source: &serde_json::Value,
    path: Option<&str>,
    role: Option<&str>,
    nickname: Option<&str>,
) -> Option<String> {
    let spawn = &source["subagent"]["thread_spawn"];
    let camel = &source["subAgent"]["threadSpawn"];
    codex_task_name(source, path)
        .into_iter()
        .chain(
            [
                role,
                spawn["agent_role"].as_str(),
                camel["agentRole"].as_str(),
                nickname,
                spawn["agent_nickname"].as_str(),
                camel["agentNickname"].as_str(),
            ]
            .into_iter()
            .flatten(),
        )
        .map(str::trim)
        .find(|name| !matches!(*name, "" | "root" | "default"))
        .map(str::to_owned)
}

pub fn codex_task_name<'a>(
    source: &'a serde_json::Value,
    path: Option<&'a str>,
) -> Option<&'a str> {
    [
        path,
        source["subagent"]["thread_spawn"]["agent_path"].as_str(),
        source["subAgent"]["threadSpawn"]["agentPath"].as_str(),
    ]
    .into_iter()
    .flatten()
    .filter_map(|path| path.trim().trim_end_matches('/').rsplit('/').next())
    .map(str::trim)
    .find(|name| !matches!(*name, "" | "root" | "default"))
}

pub fn session_is_internal(
    agent_id: &str,
    source: ThreadSource,
    origin: Option<&str>,
    title: &str,
    preview: Option<&str>,
) -> bool {
    if source == ThreadSource::Arco {
        return false;
    }
    source == ThreadSource::Exec
        || (agent_id == "codex"
            && (origin.is_some_and(codex_subagent)
                || (origin == Some("history projection")
                    && title == "Codex thread"
                    && preview.unwrap_or_default().trim().is_empty())))
}
