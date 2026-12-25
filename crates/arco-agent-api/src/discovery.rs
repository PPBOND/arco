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

/// What Codex keeps about how it started a child. Its files, its database and the app server spell
/// the same fields differently, and the last one mixes both styles.
pub fn codex_spawn_field<'a>(
    source: &'a serde_json::Value,
    snake: &str,
    camel: &str,
) -> Option<&'a str> {
    ["subagent", "subAgent"]
        .into_iter()
        .flat_map(|kind| ["thread_spawn", "threadSpawn"].map(|spawn| &source[kind][spawn]))
        .flat_map(|spawn| [&spawn[snake], &spawn[camel]])
        .find_map(serde_json::Value::as_str)
}

pub fn codex_worker_names<'a>(
    source: &'a serde_json::Value,
    path: Option<&'a str>,
    role: Option<&'a str>,
    nickname: Option<&'a str>,
) -> impl Iterator<Item = &'a str> + Clone {
    let paths = [path, codex_spawn_field(source, "agent_path", "agentPath")];
    let names = [
        role,
        codex_spawn_field(source, "agent_role", "agentRole"),
        nickname,
        codex_spawn_field(source, "agent_nickname", "agentNickname"),
    ];
    paths
        .into_iter()
        .flatten()
        .filter_map(|p| p.trim_end_matches('/').rsplit('/').next())
        .chain(names.into_iter().flatten())
        .chain(paths.into_iter().flatten())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// The name that Codex gave a child. `codex_child_label` puts it into words, and it stays the same
/// when these change.
pub fn codex_given_name<'a>(
    source: &'a serde_json::Value,
    path: Option<&'a str>,
    role: Option<&'a str>,
    nickname: Option<&'a str>,
) -> Option<&'a str> {
    codex_worker_names(source, path, role, nickname)
        .find(|name| !matches!(*name, "root" | "default") && !name.starts_with('/'))
}

/// What a child is called that nobody has named and whose task cannot be read: its task in plain
/// words, as its parent speaks of it, or else the name that Codex gave it with its role.
pub fn codex_child_label(
    source: &serde_json::Value,
    path: Option<&str>,
    role: Option<&str>,
    nickname: Option<&str>,
) -> Option<String> {
    let words = |name: &str| {
        let words = name.split(['_', '-']).filter(|word| !word.is_empty());
        words.collect::<Vec<_>>().join(" ")
    };
    let title = |words: String| {
        let mut letters = words.chars();
        let first = letters.next()?;
        Some(first.to_uppercase().chain(letters).collect())
    };
    if let Some(task) = codex_task_name(source, path).and_then(|task| title(words(task))) {
        return Some(task);
    }
    let first = |given: Option<&str>, snake, camel| {
        let given = [given, codex_spawn_field(source, snake, camel)];
        let mut given = given.into_iter().flatten().map(str::trim);
        let named = given.find(|name| !matches!(*name, "" | "default"));
        named.map(str::to_owned)
    };
    let name = first(nickname, "agent_nickname", "agentNickname");
    let role = first(role, "agent_role", "agentRole");
    match (name, role.map(|role| words(&role))) {
        (Some(name), Some(role)) if !role.is_empty() => Some([name, role].join(" · ")),
        (Some(name), _) => Some(name),
        (None, role) => title(role?),
    }
}

#[test]
fn a_child_goes_by_its_task_in_plain_words() {
    let label = |path, role, nickname| {
        codex_child_label(&serde_json::Value::Null, path, role, nickname).unwrap_or_default()
    };
    assert_eq!(
        label(Some("/root/client_io"), Some("explorer"), Some("Kepler")),
        "Client io"
    );
    assert_eq!(
        label(Some("/root/outer/pt_control"), None, None),
        "Pt control"
    );
    assert_eq!(label(Some("/root/检查"), None, Some("Ada")), "检查");
    assert_eq!(
        label(None, Some("code-reviewer"), Some("Ada")),
        "Ada · code reviewer"
    );
    assert_eq!(label(None, Some("code-reviewer"), None), "Code reviewer");
    assert_eq!(label(Some("/root"), Some("default"), Some("Ada")), "Ada");
    assert_eq!(label(Some("/root"), Some("default"), None), "");
    // The files, an older app server and the present one.
    for source in [
        serde_json::json!({"subagent":{"thread_spawn":{"agent_path":"/root/a_b","agent_nickname":"C"}}}),
        serde_json::json!({"subAgent":{"threadSpawn":{"agentPath":"/root/a_b","agentNickname":"C"}}}),
        serde_json::json!({"subAgent":{"thread_spawn":{"agent_path":"/root/a_b","agent_nickname":"C"}}}),
    ] {
        let label = codex_child_label(&source, None, None, None);
        assert_eq!(label.as_deref(), Some("A b"), "{source}");
        let names: Vec<_> = codex_worker_names(&source, None, None, None).collect();
        assert_eq!(names, ["a_b", "C", "/root/a_b"], "{source}");
    }
}

pub fn codex_task_name<'a>(
    source: &'a serde_json::Value,
    path: Option<&'a str>,
) -> Option<&'a str> {
    [path, codex_spawn_field(source, "agent_path", "agentPath")]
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
