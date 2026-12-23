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

/// What the user wrote in a first message, without the `<name>…</name>` blocks that the app which
/// started the conversation put in front. All of it when nothing else is there.
pub fn own_words(text: &str) -> &str {
    fn after_block(text: &str) -> Option<&str> {
        let (name, rest) = text.strip_prefix('<')?.split_once('>')?;
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
        if name.is_empty() || !name.chars().all(plain) {
            return None;
        }
        Some(rest.split_once(&format!("</{name}>"))?.1)
    }
    let whole = text.trim();
    let mut words = whole;
    while let Some(rest) = after_block(words) {
        words = rest.trim_start();
    }
    if words.is_empty() { whole } else { words }
}

#[test]
fn the_users_own_words_follow_the_blocks_in_front() {
    let text =
        "<app-guide>\nUse <b>tools</b>.\n</app-guide>\n\n<memory>a < b</memory>\n修复构建\n谢谢\n";
    assert_eq!(own_words(text), "修复构建\n谢谢");
    for whole in [
        "<app-guide>only</app-guide>",
        "a <b>bold</b> word",
        "<open> text",
        "<> x </>",
        "2 < 3",
    ] {
        assert_eq!(own_words(whole), whole);
    }
}

/// A stable, single-line display title from the assignment. Keep identifiers (including
/// file extensions) intact and limit by Unicode scalar values instead of UTF-8 bytes.
pub fn child_task_title(text: &str) -> Option<String> {
    let mut text = text.trim_start();
    loop {
        let end = if text.starts_with("<environment_context>") {
            "</environment_context>"
        } else if text.starts_with("# AGENTS.md instructions for ") {
            "</INSTRUCTIONS>"
        } else {
            break;
        };
        text = text.split_once(end)?.1.trim_start();
    }
    let line = text
        .lines()
        .map(|line| {
            let line = line.trim();
            line.trim_start_matches('#')
                .strip_prefix(' ')
                .unwrap_or(line)
                .trim()
        })
        .map(|line| {
            line.strip_prefix("- ")
                .or_else(|| line.strip_prefix("* "))
                .unwrap_or(line)
        })
        .find_map(|line| {
            let line = ["Task:", "Task：", "任务：", "任务:", "任务目标："]
                .iter()
                .find_map(|prefix| line.strip_prefix(prefix))
                .unwrap_or(line)
                .trim();
            (!line.is_empty() && !matches!(line, "Task" | "任务" | "任务目标")).then_some(line)
        })?;
    let mut chars = line.chars().peekable();
    let mut title = String::new();
    for _ in 0..64 {
        let Some(c) = chars.next() else { break };
        if matches!(c, '。' | '！' | '？' | '!' | '?')
            || (c == '.' && chars.peek().is_none_or(|c| c.is_whitespace()))
        {
            break;
        }
        title.push(c);
    }
    title.truncate(title.trim_end().len());
    (!title.is_empty()).then_some(title)
}

#[test]
fn child_title_from_assignment_skips_context_and_keeps_unicode_intact() {
    assert_eq!(child_task_title("<environment_context>cwd</environment_context>\n## 任务\n- 检查 worker.rs 的权限继承。然后补测试。").as_deref(), Some("检查 worker.rs 的权限继承"));
    assert!(
        child_task_title(
            "# AGENTS.md instructions for example\n<INSTRUCTIONS>Use Rust</INSTRUCTIONS>"
        )
        .is_none()
    );
    assert_eq!(child_task_title(&"界".repeat(80)).unwrap(), "界".repeat(64));
}

/// A native name or an assignment caption. Callers can consult older records before
/// falling back to the worker's role, nickname, or path.
pub fn codex_worker_title<'a>(
    name: Option<&str>,
    tasks: &[Option<&str>],
    automatic_names: impl Iterator<Item = &'a str> + Clone,
) -> Option<String> {
    let automatic = |s: &str| automatic_names.clone().any(|alias| alias == s);
    if let Some(name) = name.map(str::trim).filter(|n| {
        !matches!(*n, "" | "Codex thread") && !automatic(n) && !tasks.contains(&Some(*n))
    }) {
        return Some(name.to_owned());
    }
    tasks
        .iter()
        .flatten()
        .filter(|s| !automatic(s))
        .find_map(|s| child_task_title(s))
}

/// Native history and the app-server use different spellings for the same spawn metadata.
pub fn codex_worker_names<'a>(
    source: &'a serde_json::Value,
    path: Option<&'a str>,
    role: Option<&'a str>,
    nickname: Option<&'a str>,
) -> impl Iterator<Item = &'a str> + Clone {
    let spawn = &source["subagent"]["thread_spawn"];
    let camel = &source["subAgent"]["threadSpawn"];
    let paths = [
        path,
        spawn["agent_path"].as_str(),
        camel["agentPath"].as_str(),
    ];
    paths
        .into_iter()
        .flatten()
        .filter_map(|p| p.trim_end_matches('/').rsplit('/').next())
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
        .chain(paths.into_iter().flatten())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub fn codex_child_label(
    source: &serde_json::Value,
    path: Option<&str>,
    role: Option<&str>,
    nickname: Option<&str>,
) -> Option<String> {
    codex_worker_names(source, path, role, nickname)
        .find(|s| !matches!(*s, "root" | "default") && !s.starts_with('/'))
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
