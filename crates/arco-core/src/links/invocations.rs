use super::*;

pub(super) fn text_output(tool: &ToolCall) -> impl Iterator<Item = &str> {
    tool.output
        .as_ref()
        .and_then(Value::as_str)
        .into_iter()
        .chain(tool.content.iter().filter_map(|content| match content {
            ToolContent::Text { text } | ToolContent::Terminal { output: text, .. } => {
                Some(text.as_str())
            }
            _ => None,
        }))
}

pub(crate) fn output_ids(tool: &ToolCall, allow_bare: bool, ids: &mut Vec<String>) {
    // text_output already includes a top-level string.
    if let Some(output) = &tool.output
        && !output.is_string()
    {
        collect_ids(output, false, allow_bare, ids);
    }
    for text in text_output(tool) {
        text_ids(text, allow_bare, ids);
    }
}

pub(crate) fn shell_reference(tool: &ToolCall) -> Option<&str> {
    string(
        tool.input.as_ref()?,
        &["shell_id", "shellId", "bash_id", "task_id", "taskId"],
    )
    .filter(|id| valid_handle(id))
}

pub(crate) fn background_shell(tool: &ToolCall) -> Option<&str> {
    tool.output
        .as_ref()
        .and_then(|output| string(output, &["shell_id", "shellId", "backgroundTaskId"]))
        .filter(|id| valid_handle(id))
        .or_else(|| {
            text_output(tool).find_map(|text| {
                text.trim()
                    .strip_prefix("Command running in background with ID: ")
                    .and_then(|suffix| suffix.trim_start().split(|ch| !id_character(ch)).next())
            })
        })
        .filter(|id| valid_handle(id))
}

pub(super) fn valid_handle(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(id_character)
}

pub(super) fn string<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| value[*key].as_str())
}

pub(super) fn collect_ids(value: &Value, keyed: bool, allow_bare: bool, ids: &mut Vec<String>) {
    if arco_agent_api::blocking::cancelled() {
        return;
    }
    match value {
        Value::String(text) => {
            if keyed {
                push_id(text, ids);
            } else {
                text_ids(text, allow_bare, ids);
            }
        }
        Value::Array(values) => {
            for value in values {
                collect_ids(value, keyed, allow_bare, ids);
            }
        }
        Value::Object(values) => {
            for (key, value) in values {
                let key = key.replace('_', "").to_ascii_lowercase();
                collect_ids(
                    value,
                    matches!(
                        key.as_str(),
                        "sessionid"
                            | "conversationid"
                            | "threadid"
                            | "agentid"
                            | "receiverthreadids"
                            | "childthreadid"
                            | "childthreadids"
                            | "childsessionid"
                            | "childsessionids"
                            | "agentthreadid"
                            | "spawnedagent"
                    ),
                    allow_bare,
                    ids,
                );
            }
        }
        _ => {}
    }
}

/// Whether `text` can name an ID. Every label and JSON key that does ends in `id`, `ids` or
/// `agent`, with a `:` or `=` after it. Most tool output has none, and this look copies nothing.
fn names_ids(text: &str) -> bool {
    memchr::memchr2_iter(b':', b'=', text.as_bytes()).any(|at| {
        let name = text[..at]
            .trim_end_matches(|ch: char| {
                ch.is_whitespace() || matches!(ch, '"' | '\'' | '\\' | '_')
            })
            .as_bytes();
        ["id", "ids", "agent"].iter().any(|end| {
            name.len()
                .checked_sub(end.len())
                .is_some_and(|at| name[at..].eq_ignore_ascii_case(end.as_bytes()))
        })
    })
}

pub(super) fn text_ids(text: &str, allow_bare: bool, ids: &mut Vec<String>) {
    if !allow_bare && !names_ids(text) {
        return;
    }
    for line in text.lines() {
        if arco_agent_api::blocking::cancelled() {
            return;
        }
        if !allow_bare && !names_ids(line) {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.starts_with('{')
            && trimmed.len() <= 256 * 1024
            && let Ok(value) = serde_json::from_str::<Value>(trimmed)
        {
            collect_ids(&value, false, allow_bare, ids);
            continue;
        }
        labelled_ids(line, ids);
        if !allow_bare {
            continue;
        }
        for word in line.split(|character| !id_character(character)) {
            if word.len() == 36
                && word.bytes().enumerate().all(|(index, byte)| {
                    if matches!(index, 8 | 13 | 18 | 23) {
                        byte == b'-'
                    } else {
                        byte.is_ascii_hexdigit()
                    }
                })
            {
                push_id(word, ids);
            }
        }
    }
}

fn labelled_ids(line: &str, ids: &mut Vec<String>) {
    let lower = line.to_ascii_lowercase();
    for label in [
        "session id:",
        "session_id",
        "conversation_id",
        "thread_id",
        "agentid:",
        "agent id:",
        "agent_id:",
    ] {
        for (offset, _) in lower.match_indices(label) {
            if line[..offset].ends_with(id_character) {
                continue;
            }
            let suffix = line[offset + label.len()..]
                .trim_start_matches(['"', '\''])
                .trim_start();
            let candidate = if label.ends_with(':') {
                suffix
            } else if let Some(value) = suffix.strip_prefix([':', '=']) {
                value
            } else {
                continue;
            };
            let candidate = candidate.trim_start().trim_start_matches(['"', '\'']);
            let end = candidate
                .find(|character: char| !id_character(character))
                .unwrap_or(candidate.len());
            push_id(&candidate[..end], ids);
        }
    }
}

pub(super) fn id_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '-' | '_')
}

pub(super) fn valid_thread_part(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| id_character(c) || c == '.')
}

pub(super) fn push_id(candidate: &str, ids: &mut Vec<String>) {
    if valid_thread_part(candidate) {
        ids.push(candidate.to_ascii_lowercase());
    }
}

pub(super) fn shell_words(command: &str) -> Vec<(String, bool)> {
    let mut quote = None;
    let mut literal = false;
    let mut word = String::new();
    let mut words = Vec::new();
    let mut chars = command.chars().peekable();
    while let Some(character) = chars.next() {
        if matches!(character, '\\' | '`')
            && chars
                .peek()
                .is_some_and(|next| next.is_whitespace() || matches!(next, '\'' | '"'))
            && quote != Some('\'')
        {
            word.push(chars.next().unwrap());
        } else if quote == Some(character) {
            quote = None;
        } else if quote.is_none() && matches!(character, '"' | '\'') {
            quote = Some(character);
            literal = true;
        } else if quote.is_none() && (character.is_whitespace() || "|;&<>()".contains(character)) {
            if !word.is_empty() {
                words.push((std::mem::take(&mut word), literal));
            }
            literal = false;
            if !character.is_whitespace() {
                words.push((character.to_string(), false));
            }
        } else {
            word.push(character);
        }
    }
    if !word.is_empty() {
        words.push((word, literal));
    }
    words
}

// A script may be the only command visible to the parent. Compare explicit
// task arguments to the indexed prompt without opening files named by the agent.
pub(super) fn task_file(command: &str) -> Option<String> {
    if command.len() > 32_768 || !mentions(command, &["-out", "-prompt", "-task"]) {
        return None;
    }
    let words = shell_words(command);
    let program = words
        .first()?
        .0
        .rsplit(['/', '\\'])
        .next()?
        .to_ascii_lowercase();
    let program = program.trim_end_matches(".exe");
    if !matches!(
        program,
        "pwsh"
            | "powershell"
            | "bash"
            | "sh"
            | "zsh"
            | "cmd"
            | "node"
            | "python"
            | "python3"
            | "py"
    ) && ![".ps1", ".cmd", ".bat", ".sh", ".py", ".js", ".mjs"]
        .iter()
        .any(|ext| program.ends_with(ext))
    {
        return None;
    }
    let mut prompt = None;
    for (i, (word, _)) in words.iter().enumerate() {
        if !word.starts_with('-') {
            continue;
        }
        let (flag, inline) = word
            .split_once('=')
            .map_or((word.as_str(), None), |(k, v)| (k, Some(v)));
        let Some(value) = inline.or_else(|| words.get(i + 1).map(|w| w.0.as_str())) else {
            continue;
        };
        let name = value.rsplit(['/', '\\']).next()?;
        if name.len() < 6
            || name.len() > 255
            || !name.contains('.')
            || name.contains(['$', '*', '?'])
        {
            continue;
        }
        match flag.trim_start_matches('-').to_ascii_lowercase().as_str() {
            "outimage" | "out-image" | "output" | "output-file" | "outfile" | "out-file"
            | "out" => return Some(name.to_owned()),
            "promptfile" | "prompt-file" | "task-file" | "taskfile" => {
                prompt = Some(name.to_owned())
            }
            _ => {}
        }
    }
    prompt
}

pub(super) fn mentions_task_file(prompt: &str, name: &str) -> bool {
    #[cfg(windows)]
    let (prompt, name) = (prompt.to_lowercase(), name.to_lowercase());
    #[cfg(windows)]
    let name = name.as_str();
    let component = |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.');
    prompt.match_indices(name).any(|(at, _)| {
        let suffix = &prompt[at + name.len()..];
        !prompt[..at].ends_with(component)
            && !suffix
                .strip_prefix('.')
                .unwrap_or(suffix)
                .starts_with(component)
    })
}

/// Whether a command contains one of the lower-case `words` in any case. Few do, and splitting a
/// command into words costs far more than this.
fn mentions(command: &str, words: &[&str]) -> bool {
    let command = command.to_ascii_lowercase();
    words.iter().any(|word| command.contains(word))
}

pub(super) fn invocations(command: &str) -> Vec<String> {
    if !mentions(command, &["agy", "claude", "codex", "devin", "kiro-cli"]) {
        return Vec::new();
    }
    let words = shell_words(command);
    let mut agents = Vec::new();
    let mut executable = true;
    for (index, (word, quoted)) in words.iter().enumerate() {
        if !quoted && matches!(word.as_str(), "|" | ";" | "&" | "(") {
            executable = true;
            continue;
        }
        if !executable {
            if *quoted
                && index > 0
                && matches!(
                    words[index - 1].0.as_str(),
                    "-c" | "-lc" | "-Command" | "-command" | "/c" | "/C"
                )
            {
                agents.extend(invocations(word));
            }
            continue;
        }
        let name = word
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(word)
            .to_ascii_lowercase();
        let name = name
            .trim_end_matches(".exe")
            .trim_end_matches(".cmd")
            .trim_end_matches(".ps1");
        if name.contains('=')
            || matches!(
                name,
                "env" | "command" | "time" | "timeout" | "nohup" | "uvx" | "npx"
            )
            || word.starts_with('-')
            || word.chars().all(|character| character.is_ascii_digit())
        {
            continue;
        }
        executable = false;
        command_targets(&words, index, name, &mut agents);
    }
    agents
}

fn command_targets(words: &[(String, bool)], index: usize, name: &str, agents: &mut Vec<String>) {
    let args = words[index + 1..].iter().take_while(|(arg, quoted)| {
        *quoted || !matches!(arg.as_str(), "|" | ";" | "&" | "<" | ">" | ")")
    });
    if name == "kiro-cli" {
        let mut args = args.map(|(arg, _)| arg.as_str()).peekable();
        if args.next() == Some("chat") {
            while let Some(arg) = args.next() {
                if arg == "--" {
                    break;
                }
                if matches!(arg, "--no-interactive" | "--output-format=stream-json")
                    || (arg == "--output-format" && args.peek() == Some(&"stream-json"))
                {
                    agents.push("kiro".into());
                    break;
                }
            }
        }
        return;
    }
    let (agent, modes): (&str, &[&str]) = match name {
        "codex" => ("codex", &["exec", "e"]),
        "claude" => ("claude", &["-p", "--print"]),
        "agy" => ("antigravity", &["-p", "--prompt"]),
        "devin" => ("devin", &["-p", "--print", "--prompt"]),
        _ => return,
    };
    if args.into_iter().any(|(arg, quoted)| {
        !quoted
            && modes.iter().any(|mode| {
                arg == mode
                    || arg
                        .strip_prefix(mode)
                        .is_some_and(|rest| rest.starts_with('='))
            })
    }) {
        agents.push(agent.into());
    }
}
