use crate::{assets, tool_log::Lines};
use arco_proto::{ToolCall, ToolContent, ToolKind};
use cpui::Ui;
use std::time::{Duration, Instant};

mod output_view;
const FONT_SIZE: f32 = 13.;
const LINE_HEIGHT: f32 = 21.;

#[derive(Default)]
struct Layout {
    viewport: f32,
    geometry: Option<(u32, u32, u64)>,
}

pub(crate) struct Terminal {
    pub(super) lines: Lines,
    command: Option<String>,
    layouts: [Layout; 2],
    cursor: Instant,
}
impl Terminal {
    pub fn new(command: Option<&str>, output: &str) -> Self {
        Self {
            lines: Lines::new(output),
            command: command
                .filter(|s| !s.is_empty())
                .map(|s| unwrap_shell(s).into()),
            layouts: std::array::from_fn(|_| Layout::default()),
            cursor: Instant::now(),
        }
    }
    pub fn append(&mut self, text: &str, before: usize) {
        self.lines.append(text, before);
    }
    pub fn show(
        &mut self,
        ui: &mut Ui<'_>,
        output: &str,
        exit: Option<i32>,
        running: bool,
        surface: crate::tool_log::Surface,
        group: impl std::hash::Hash,
    ) {
        let theme = ui.theme();
        ui.column()
            .w_fill()
            .gap(0)
            .rounded(crate::CARD)
            .border(1, theme.border)
            .bg(crate::code_surface())
            .clip_children()
            .children(|ui| {
                if let Some(command) = &self.command {
                    self.command_row(ui, command, exit, &group);
                }
                if !output.is_empty() || running {
                    ui.column()
                        .w_fill()
                        .px(12)
                        .py(9)
                        .children(|ui| self.output_rows(ui, output, running, surface, &group));
                }
            });
        if let Some(range) = ui.take_selection_copy((&group, "terminal", self.lines.epoch)) {
            ui.copy_text(self.copy(output, range));
        }
    }

    fn command_row(
        &self,
        ui: &mut Ui<'_>,
        command: &str,
        exit: Option<i32>,
        group: &impl std::hash::Hash,
    ) {
        let theme = ui.theme();
        ui.row()
            .w_fill()
            .px(12)
            .py(9)
            .gap(8)
            .items_start()
            .children(|ui| {
                ui.text("$")
                    .mono()
                    .text_size(FONT_SIZE)
                    .line_height(LINE_HEIGHT)
                    .muted();
                // A long command has an intrinsic minimum width larger than the
                // card. Reserve both labels and the copy action before wrapping.
                let status = exit.map(|code| {
                    (
                        code,
                        assets::t("item.exitCode").replace("{code}", &code.to_string()),
                    )
                });
                let room = Self::command_width(ui, &status);
                ui.column().w_fill().max_w(room).children(|ui| {
                    ui.selection_block((group, "terminal", self.lines.epoch), [0, 0, 0], |ui| {
                        ui.text(command)
                            .mono()
                            .text_size(FONT_SIZE)
                            .line_height(LINE_HEIGHT)
                            .w_fill()
                            .selectable();
                    });
                });
                if let Some((code, label)) = status {
                    ui.text(label)
                        .text_size(11.5)
                        .line_height(LINE_HEIGHT)
                        .tabular_nums(true)
                        .text_color(if code == 0 {
                            theme.muted_foreground
                        } else {
                            crate::work_header::token("errorForeground")
                        });
                }
                crate::painting::copy_code(ui, command);
            });
        ui.column().w_fill().h(1).bg(theme.border).children(|_| {});
    }
    fn command_width(ui: &mut Ui<'_>, status: &Option<(i32, String)>) -> f32 {
        let theme = ui.theme();
        let measure = |text: &str, size| {
            ui.font_system()
                .measure(
                    cpui::Font::new(cpui::FontKind::Mono, theme.text_size(size)),
                    text,
                )
                .ceil()
        };
        let labels = measure("$", FONT_SIZE)
            + 8.
            + 24. * theme.text_scale
            + 8.
            + status.as_ref().map_or(0., |(_, s)| measure(s, 11.5) + 8.);
        (ui.available_width() - labels).max(1.)
    }

    fn copy(&self, output: &str, mut range: cpui::SelectionRange) -> String {
        if range.start.order[0] > 0 {
            range.start.order[0] -= 1;
            range.end.order[0] = range.end.order[0].saturating_sub(1);
            return self.lines.copy(output, range);
        }
        let command = self.command.as_deref().unwrap_or("");
        let boundary = |at: usize| {
            let mut at = at.min(command.len());
            while !command.is_char_boundary(at) {
                at -= 1;
            }
            at
        };
        let start = boundary(range.start.byte);
        let end = if range.end.order[0] == 0 {
            boundary(range.end.byte)
        } else {
            command.len()
        };
        let mut text = command[start.min(end)..end.max(start)].to_owned();
        if range.end.order[0] > 0 {
            text.push('\n');
            range.start = cpui::SelectionPoint {
                order: [0, 0, 0],
                byte: 0,
            };
            range.end.order[0] -= 1;
            text.push_str(&self.lines.copy(output, range));
        }
        text
    }
}

// Match the shipping client's single shell-wrapper removal; do not execute it.
pub(crate) fn unwrap_shell(command: &str) -> &str {
    let text = command.trim();
    let (shell, rest) = if let Some(quoted) = text.strip_prefix('"') {
        let Some(end) = quoted.find('"') else {
            return command;
        };
        (&quoted[..end], &quoted[end + 1..])
    } else {
        let Some(at) = text
            .char_indices()
            .take_while(|(_, c)| *c != '"')
            .filter(|(_, c)| c.is_whitespace())
            .map(|(at, _)| at)
            .find(|&at| shell_name(&text[..at]))
        else {
            return command;
        };
        (&text[..at], &text[at..])
    };
    if !shell_name(shell) || !rest.starts_with(char::is_whitespace) {
        return command;
    }
    let mut rest = rest.trim_start();
    loop {
        let Some(at) = rest.find(char::is_whitespace) else {
            return command;
        };
        let option = &rest[..at];
        rest = rest[at..].trim_start();
        if ["-NoProfile", "-NoLogo", "-NonInteractive"]
            .iter()
            .any(|s| option.eq_ignore_ascii_case(s))
        {
            continue;
        }
        if !["-Command", "-c", "-lc", "/c"]
            .iter()
            .any(|s| option.eq_ignore_ascii_case(s))
            || rest.is_empty()
        {
            return command;
        }
        let inner = rest.trim();
        return if inner.len() > 1
            && (inner.starts_with('"') && inner.ends_with('"')
                || inner.starts_with('\'') && inner.ends_with('\''))
        {
            &inner[1..inner.len() - 1]
        } else {
            inner
        };
    }
}
fn shell_name(path: &str) -> bool {
    [
        "pwsh",
        "pwsh.exe",
        "powershell",
        "powershell.exe",
        "bash",
        "bash.exe",
        "sh",
        "sh.exe",
        "zsh",
        "zsh.exe",
        "cmd",
        "cmd.exe",
    ]
    .iter()
    .any(|name| {
        let Some(start) = path.len().checked_sub(name.len()) else {
            return false;
        };
        path.get(start..)
            .is_some_and(|s| s.eq_ignore_ascii_case(name))
            && (start == 0 || matches!(path.as_bytes()[start - 1], b'/' | b'\\'))
    })
}
pub(crate) fn exit_code(call: &ToolCall) -> Option<i32> {
    call.content
        .iter()
        .find_map(|block| match block {
            arco_proto::ToolContent::Terminal { exit_code, .. } => *exit_code,
            _ => None,
        })
        .or_else(|| {
            let output = call.output.as_ref()?;
            [output, &output["rawOutput"]].into_iter().find_map(|raw| {
                raw["exit_code"]
                    .as_i64()
                    .or_else(|| raw["exitCode"].as_i64())
                    .and_then(|code| i32::try_from(code).ok())
            })
        })
}

/// A planner row can precede execution. Never infer duration from the next row.
pub(crate) fn duration(call: &ToolCall, start: Option<i64>) -> Option<String> {
    if !matches!(
        call.status,
        arco_proto::ToolStatus::Completed
            | arco_proto::ToolStatus::Failed
            | arco_proto::ToolStatus::Cancelled
    ) {
        return None;
    }
    let meta = call.input.as_ref()?;
    let ms = meta
        .get("durationMs")
        .and_then(|v| v.as_u64())
        .or_else(|| {
            let start = meta["startedAtMs"]
                .as_i64()
                .filter(|s| *s > 0)
                .or(start.filter(|s| *s > 0))?;
            let end = meta.get("completedAtMs")?.as_i64()?;
            u64::try_from(end.checked_sub(start)?).ok()
        })?;
    match ms {
        0 => None,
        1..1000 => Some(format!("{ms}ms")),
        1000..60000 => Some(format!("{:.1}s", ms as f64 / 1000.)),
        _ => Some(crate::history_actions::format_duration(ms)),
    }
}

/// Words of a shell that say nothing about what a script is for.
const PLUMBING: &[&str] = &[
    "cd", "pushd", "popd", "echo", "printf", "export", "set", "unset", "local", "source", "eval",
    "exec", "exit", "true", "false", "test", "read", "sleep", "wait", "mkdir", "break", "continue",
    "shift", "trap",
];
/// Words that a command can follow, and those whose clause holds none.
const LEADING: &[&str] = &[
    "if", "then", "else", "elif", "elseif", "while", "until", "do", "try", "catch", "finally",
    "return", "sudo", "time", "nohup", "begin", "process", "end", "not", "!",
];
const CLAUSES: &[&str] = &[
    "for", "foreach", "function", "filter", "param", "switch", "case", "class", "enum", "using",
    "done", "fi", "esac",
];

fn plumbing(word: &str) -> bool {
    PLUMBING.contains(&word)
        || word.split_once('-').is_some_and(|(verb, noun)| {
            matches!(
                verb,
                "Write"
                    | "Out"
                    | "Format"
                    | "ConvertTo"
                    | "ConvertFrom"
                    | "Join"
                    | "Split"
                    | "Select"
                    | "Where"
                    | "ForEach"
                    | "Sort"
                    | "Group"
                    | "Measure"
                    | "Resolve"
                    | "Test"
                    | "Start"
                    | "Push"
                    | "Pop"
                    | "New"
            ) && noun.starts_with(|c: char| c.is_ascii_uppercase())
                || matches!(
                    word,
                    "Set-Location" | "Set-StrictMode" | "Get-Date" | "Get-Command"
                )
        })
}

/// The commands of a script, in the order they stand: each starts where a shell looks for one.
/// Text in quotes is left out, apart from a program whose path is in quotes.
fn commands(script: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut quote) = (0, None);
    for (at, c) in script.char_indices() {
        match (quote, c) {
            (Some(open), _) if c == open => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, ';' | '\n' | '|' | '&' | '{' | '}' | '(' | ')') => {
                parts.push(&script[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    parts.push(&script[start..]);
    parts.into_iter().filter_map(command).collect()
}

/// The command in one part of a script, without what stands before it.
fn command(part: &str) -> Option<&str> {
    let mut text = part.trim_start();
    loop {
        let word = text.split_whitespace().next()?;
        let rest = text[word.len()..].trim_start();
        if CLAUSES.contains(&word) || word.starts_with(['#', '[', '-', '<', '>']) {
            return None;
        }
        if LEADING.contains(&word) {
            text = rest;
        } else if word.starts_with('$') {
            // An assignment runs what stands behind its sign, unless that is a mere value.
            text = text.split_once('=')?.1.trim_start();
            if text.starts_with(['"', '\'', '@']) {
                return None;
            }
        } else if word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        }) {
            text = rest;
        } else {
            return Some(text);
        }
    }
}

/// A bounded, display-only summary. Never put arbitrary arguments, paths,
/// environment assignments or a script body into the collapsed row.
fn command_caption(command: &str) -> String {
    let head = &command[..command.floor_char_boundary(4096)];
    let all = commands(unwrap_shell(head));
    let named = |text: &&str| {
        let name = program(text);
        !name.is_empty() && !plumbing(name)
    };
    let chosen = all.iter().find(|text| named(text));
    let chosen = chosen.or_else(|| all.iter().find(|text| !program(text).is_empty()));
    let caption = chosen.map(|text| described(text)).unwrap_or_default();
    if caption.is_empty() && unwrap_shell(head).trim_start().starts_with('$') {
        return "PowerShell".into();
    }
    caption
}

/// Whether a statement only sets the stage for the next: it goes to a folder or sets a variable.
fn prepares(statement: &str) -> bool {
    let text = statement.trim();
    let Some(word) = text.split_whitespace().next() else {
        return true;
    };
    const STAGE: &[&str] = &[
        "cd",
        "pushd",
        "set",
        "export",
        "Set-Location",
        "Push-Location",
        "Set-StrictMode",
    ];
    let alone = word.len() == text.len();
    let variable = word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    });
    let assigns = word.starts_with('$') && text[1..].contains('=');
    (STAGE.contains(&word) || assigns || variable && alone)
        && commands(text)
            .into_iter()
            .map(program)
            .all(|name| name.is_empty() || plumbing(name))
}

/// The script from the first statement on that does more than set the stage.
fn essential(script: &str) -> &str {
    let (mut from, mut depth, mut quote) = (0, 0_usize, None);
    for (at, c) in script.char_indices() {
        match (quote, c) {
            (Some(open), _) if c == open => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(' | '[' | '{') => depth += 1,
            (None, ')' | ']' | '}') => depth = depth.saturating_sub(1),
            (None, ';' | '\n' | '&') if depth == 0 => {
                if !prepares(&script[from..at]) {
                    return &script[from..];
                }
                from = at + 1;
            }
            _ => {}
        }
    }
    if script[from..].trim().is_empty() {
        script
    } else {
        &script[from..]
    }
}

/// The name of the program that `text` runs, if that is safe to show.
fn program(text: &str) -> &str {
    let quoted = text.strip_prefix(['"', '\'']);
    let word = match quoted {
        Some(rest) => rest.split(['"', '\'']).next(),
        None => text.split_ascii_whitespace().next(),
    }
    .unwrap_or("");
    if word.contains(['=', '?', '@', '|', '&', ';', '$', '`']) || word.contains("://") {
        return "";
    }
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let name = name.strip_suffix(".exe").unwrap_or(name);
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.');
    let fits = name.len() <= 40 && name.starts_with(|c: char| c.is_ascii_alphabetic());
    if fits && name.bytes().all(plain) {
        name
    } else {
        ""
    }
}

fn described(text: &str) -> String {
    let first = program(text);
    let mut words = match text.strip_prefix(['"', '\'']) {
        Some(rest) => rest.split_once(['"', '\'']).map_or("", |(_, rest)| rest),
        None => text
            .split_once(char::is_whitespace)
            .map_or("", |(_, rest)| rest),
    }
    .split_ascii_whitespace();
    let valid = |s: &str| {
        s.len() <= 40
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    };
    let mut label = first.to_owned();
    let next = words.next().unwrap_or("");
    const PROGRAMS: &[&str] = &[
        "git", "cargo", "npm", "pnpm", "yarn", "go", "rustup", "docker", "uv", "dotnet", "bun",
        "gh", "make", "pip", "pip3", "npx", "kubectl", "glab", "ctest", "winget",
    ];
    const OPERATIONS: &[&str] = &[
        "status",
        "diff",
        "show",
        "branch",
        "log",
        "add",
        "commit",
        "push",
        "pull",
        "fetch",
        "switch",
        "clone",
        "rev-parse",
        "ls-files",
        "worktree",
        "build",
        "run",
        "test",
        "check",
        "fmt",
        "clippy",
        "lint",
        "install",
        "list",
        "version",
        "restore",
        "clean",
        "update",
        "typecheck",
        "pr",
        "issue",
        "exec",
        "start",
        "dev",
    ];
    const FILE_TOOLS: &[&str] = &[
        "Get-Content",
        "Get-Item",
        "Get-ChildItem",
        "Test-Path",
        "cat",
        "head",
        "tail",
        "ls",
        "type",
    ];
    if PROGRAMS.contains(&first) && OPERATIONS.contains(&next)
        || matches!(next, "--version" | "--help" | "--files")
        || first == "rg" && matches!(next, "-n" | "-l" | "-i")
    {
        label.push(' ');
        label.push_str(next);
    } else if FILE_TOOLS.contains(&first) {
        let path = if matches!(next, "-Path" | "-LiteralPath") {
            words.next().unwrap_or("")
        } else {
            next
        };
        let name = path
            .trim_matches(['\'', '"'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("");
        if valid(name)
            && !name.starts_with(['.', '-'])
            && name.rsplit_once('.').is_some_and(|(_, ext)| {
                const EXTENSIONS: &[&str] = &[
                    "rs", "md", "toml", "tsx", "ts", "js", "cpp", "h", "go", "py", "css", "html",
                    "java", "kt", "swift", "lock",
                ];
                EXTENSIONS.contains(&ext)
            })
        {
            label.push(' ');
            label.push_str(name);
        }
    }
    label
}

fn script(call: &ToolCall) -> Option<&str> {
    call.content
        .iter()
        .find_map(|part| match part {
            ToolContent::Terminal {
                command: Some(cmd), ..
            } if !cmd.is_empty() => Some(cmd.as_str()),
            _ => None,
        })
        .or_else(|| call.input.as_ref()?.get("command")?.as_str())
}

/// The command on one line, for a step that the reader opened: from the statement on that it is
/// about, as the opened step has all of it. What follows a name such as
/// `password` or `token` stays out of it.
pub(crate) fn command_line(call: &ToolCall) -> String {
    const SECRET: &[&str] = &[
        "password", "passwd", "secret", "token", "apikey", "api-key", "api_key",
    ];
    let Some(text) = script(call) else {
        return String::new();
    };
    let head = &text[..text.floor_char_boundary(2048)];
    let mut line = String::new();
    let mut hide = false;
    for word in essential(unwrap_shell(head)).split_whitespace() {
        if line.len() >= 240 {
            break;
        }
        if !line.is_empty() {
            line.push(' ');
        }
        let lower = word.to_ascii_lowercase();
        let named = SECRET.iter().any(|name| lower.contains(name));
        match word.split_once(['=', ':']).filter(|_| named) {
            Some((name, _)) => {
                line.push_str(name);
                line.push_str("=•••");
            }
            None if std::mem::take(&mut hide) => line.push_str("•••"),
            None => {
                line.push_str(word);
                hide = named && word.starts_with('-') || lower == "bearer";
            }
        }
    }
    line
}

pub(crate) fn caption(call: &ToolCall) -> String {
    if call.kind == ToolKind::Execute {
        return script(call).map(command_caption).unwrap_or_default();
    }
    if call.kind == ToolKind::Edit && !call.title.contains(['.', '/', '\\']) {
        let mut names = Vec::new();
        let mut count = 0;
        for content in &call.content {
            if let ToolContent::Diff { path, .. } = content {
                count += 1;
                if names.len() < 3 {
                    names.push(path.rsplit(['/', '\\']).next().unwrap_or(path));
                }
            }
        }
        if count > 0 {
            return format!(
                "{} · {}{}",
                call.title,
                names.join(", "),
                if count > 3 {
                    format!(" +{}", count - 3)
                } else {
                    String::new()
                }
            );
        }
    }
    call.title.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collapsed_commands_do_not_print_shell_arguments_or_paths() {
        for (cmd, short) in [
            (
                "pwsh -NoProfile -Command \"Get-Content C:/private/folder/main.rs | Select-Object -First 10\"",
                "Get-Content main.rs",
            ),
            ("git diff --password=private", "git diff"),
            ("bash -lc 'cargo check --locked'", "cargo check"),
            ("echo private", "echo"),
            ("cat ~/.ssh/id_rsa", "cat"),
            ("Get-Content .env", "Get-Content"),
            (
                "$ErrorActionPreference = 'Stop'; Get-ChildItem $installRoot",
                "Get-ChildItem",
            ),
            ("$body = 'private'", "PowerShell"),
        ] {
            assert_eq!(command_caption(cmd), short);
        }
    }

    #[test]
    fn an_opened_step_starts_with_what_the_command_is_about() {
        for (command, line) in [
            ("cd /d/arco && cargo test -p arco", "cargo test -p arco"),
            (
                "$ErrorActionPreference = 'Stop'; $root = [IO.Path]::GetFullPath('C:/a;b')\nGet-ChildItem $root",
                "Get-ChildItem $root",
            ),
            (
                "Set-Location C:/work; $out = cargo test 2>&1; $out | Select-Object -Last 5",
                "$out = cargo test 2>&1; $out | Select-Object -Last 5",
            ),
            (
                "export PATH=\"$HOME/bin:$PATH\"; FOO=1 make all",
                "FOO=1 make all",
            ),
            ("cd /d/arco", "cd /d/arco"),
            (
                "curl -H 'Authorization: Bearer private' --token private --key=1",
                "curl -H 'Authorization: Bearer ••• --token ••• --key=1",
            ),
        ] {
            let call: ToolCall = serde_json::from_value(serde_json::json!({
                "callId":"call","kind":"execute","title":"Run","status":"completed",
                "content":[{"type":"terminal","command":command,"output":""}],
                "locations":[],"childThreadIds":[]
            }))
            .unwrap();
            assert_eq!(command_line(&call), line);
        }
    }

    #[test]
    fn shell_wrappers_keep_original_arguments_and_only_strip_one_layer() {
        for (input, expected) in [
            (
                "pwsh -NoProfile -NonInteractive -Command \"echo 中文\"",
                "echo 中文",
            ),
            (
                "\"C:\\Program Files\\PowerShell\\7\\PwSh.ExE\" -NoLogo -c 'Get-Item . ' ",
                "Get-Item . ",
            ),
            (
                "/usr/bin/bash -lc 'echo one\necho two'",
                "echo one\necho two",
            ),
            ("cmd.EXe /c echo one && echo two", "echo one && echo two"),
            ("zsh -c bash -c echo", "bash -c echo"),
            ("echo fixture", "echo fixture"),
            ("pwsh -File fixture.ps1", "pwsh -File fixture.ps1"),
            ("powershell -Command", "powershell -Command"),
        ] {
            assert_eq!(unwrap_shell(input), expected, "{input}");
        }
        let ordinary = "echo argument ".repeat(30000);
        assert_eq!(unwrap_shell(&ordinary), ordinary);
    }
    #[test]
    fn captions_abbreviate_up_to_three_diff_names() {
        let mut call: ToolCall = serde_json::from_value(serde_json::json!({
            "callId":"call","kind":"edit","title":"Edit files","status":"completed",
            "content":[],"locations":[],"childThreadIds":[]
        }))
        .unwrap();
        call.content = (0..5)
            .map(|i| ToolContent::Diff {
                path: format!("C:/work/file{i}.rs"),
                old_text: None,
                new_text: None,
                unified: None,
            })
            .collect();
        assert_eq!(
            caption(&call),
            "Edit files · file0.rs, file1.rs, file2.rs +2"
        );
        call.title = "Edit file.rs".into();
        assert_eq!(caption(&call), call.title);
    }
    #[test]
    fn selection_crosses_command_and_output_without_copying_the_cursor() {
        let output = "first\n终行";
        let terminal = Terminal::new(Some("pwsh -Command 'echo 中文'"), output);
        let point = |row, byte| cpui::SelectionPoint {
            order: [row, 0, 0],
            byte,
        };
        assert_eq!(
            terminal.copy(
                output,
                cpui::SelectionRange {
                    start: point(0, 5),
                    end: point(2, 3)
                }
            ),
            "中文\nfirst\n终"
        );
        assert_eq!(
            terminal.copy(
                output,
                cpui::SelectionRange {
                    start: point(1, 0),
                    end: point(2, 100)
                }
            ),
            output
        );
        let empty = Terminal::new(None, "");
        assert_eq!(
            empty.copy(
                "",
                cpui::SelectionRange {
                    start: point(1, 0),
                    end: point(1, 3)
                }
            ),
            ""
        );
    }
    #[cfg(windows)]
    struct Page {
        terminal: Terminal,
        output: String,
        running: bool,
    }
    #[cfg(windows)]
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.column().fill().children(|ui| {
                self.terminal.show(
                    ui,
                    &self.output,
                    Some(7),
                    self.running,
                    crate::tool_log::Surface::Inline,
                    "fixture",
                )
            });
        }
    }
    #[cfg(windows)]
    #[test]
    fn expanded_command_copies_only_the_command() {
        use cpui::accesskit::Role;
        let mut d = crate::test_driver::Driver::with_size(
            Page {
                terminal: Terminal::new(Some("git status --short"), "result"),
                output: "result".into(),
                running: false,
            },
            380.,
            220.,
        );
        d.frame();
        let target = d.node(Role::Button, assets::t("common.copy"));
        let frame = d.click_at(crate::test_driver::center(&target));
        assert_eq!(frame.clipboard.as_deref(), Some("git status --short"));
    }
    #[cfg(windows)]
    #[test]
    fn terminal_output_is_virtual_and_wrap_height_tracks_font_scale() {
        let output: String = (0..30000).map(|i| format!("line {i}\n")).collect();
        let mut d = crate::test_driver::Driver::with_size(
            Page {
                terminal: Terminal::new(Some("pwsh -Command 'echo fixture'"), &output),
                output,
                running: false,
            },
            500.,
            600.,
        );
        for _ in 0..4 {
            d.frame();
        }
        assert!(d.nodes().len() < 250, "{}", d.nodes().len());
        assert!(d.app.terminal.layouts[0].viewport <= 288.);
        assert!(
            d.nodes()
                .iter()
                .any(|(_, n)| n.value().or_else(|| n.label()) == Some("echo fixture"))
        );
        d.ctx.set_system_text_scale(1.5);
        d.frame();
        d.frame();
        assert!(d.app.terminal.layouts[0].viewport <= 432.);
    }
    #[cfg(windows)]
    #[test]
    fn running_empty_output_has_a_cursor_and_completion_removes_it() {
        let mut d = crate::test_driver::Driver::with_size(
            Page {
                terminal: Terminal::new(None, ""),
                output: String::new(),
                running: true,
            },
            500.,
            400.,
        );
        assert!(d.nodes().iter().any(|(_, n)| {
            n.value()
                .or_else(|| n.label())
                .is_some_and(|s| s.contains('▌'))
        }));
        d.app.running = false;
        d.frame();
        assert!(!d.nodes().iter().any(|(_, n)| {
            n.value()
                .or_else(|| n.label())
                .is_some_and(|s| s.contains('▌'))
        }));
    }
    #[cfg(windows)]
    #[test]
    fn copying_the_empty_running_cursor_writes_no_cursor_text() {
        let mut d = crate::test_driver::Driver::with_size(
            Page {
                terminal: Terminal::new(None, ""),
                output: String::new(),
                running: true,
            },
            500.,
            400.,
        );
        for _ in 0..3 {
            d.frame();
        }
        let node = d
            .nodes()
            .into_iter()
            .find(|(_, n)| {
                n.value()
                    .or_else(|| n.label())
                    .is_some_and(|s| s.contains('▌'))
            })
            .unwrap()
            .1;
        let rect = node.bounds().unwrap();
        let y = ((rect.y0 + rect.y1) * 0.5) as f32;
        d.ctx.input.pointer = Some((rect.x0 as f32 + 0.1, y));
        d.ctx.input.pressed = true;
        d.ctx.input.down = true;
        d.frame();
        d.ctx.input.pointer = Some((rect.x0 as f32 + 20., y));
        d.frame();
        d.ctx.input.released = true;
        d.ctx.input.down = false;
        d.frame();
        d.ctx.input.keys.push(cpui::Key::Copy);
        assert_eq!(d.frame().clipboard, Some(String::new()));
    }
    #[cfg(windows)]
    #[test]
    fn inline_and_raw_widths_keep_separate_layouts_and_reach_idle() {
        struct Both {
            terminal: Terminal,
            output: String,
        }
        impl cpui::App for Both {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                ui.row().fill().gap(12).children(|ui| {
                    for (surface, width) in [
                        (crate::tool_log::Surface::Inline, 280.),
                        (crate::tool_log::Surface::Raw, 600.),
                    ] {
                        ui.key(surface as usize, |ui| {
                            ui.column().w(width).h_fill().children(|ui| {
                                self.terminal.show(
                                    ui,
                                    &self.output,
                                    None,
                                    false,
                                    surface,
                                    surface as usize,
                                )
                            })
                        });
                    }
                });
            }
        }
        let output = "long word ".repeat(80);
        let mut d = crate::test_driver::Driver::with_size(
            Both {
                terminal: Terminal::new(Some("echo fixture"), &output),
                output,
            },
            1000.,
            800.,
        );
        for _ in 0..8 {
            d.frame();
        }
        assert_ne!(
            d.app.terminal.layouts[0].geometry,
            d.app.terminal.layouts[1].geometry
        );
        for _ in 0..3 {
            assert!(!d.frame().repaint);
        }
    }
}
