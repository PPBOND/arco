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
        let fill = if theme.is_dark() {
            cpui::Color::hex(0xffffff).alpha(0.02)
        } else {
            theme.muted.alpha(0.6)
        };
        ui.column()
            .w_fill()
            .gap(0)
            .rounded(8)
            .border(1, theme.border)
            .bg(fill)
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
                        .mono()
                        .text_size(11.)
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
            + status.as_ref().map_or(0., |(_, s)| measure(s, 11.) + 8.);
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

/// A bounded, display-only summary. Never put arbitrary arguments, paths,
/// environment assignments or a script body into the collapsed row.
fn command_caption(command: &str) -> String {
    let head = &command[..command.floor_char_boundary(1024)];
    let mut text = unwrap_shell(head).trim_start();
    if let Some(rest) = text.strip_prefix("$ErrorActionPreference")
        && let Some((_, next)) = rest.split_once([';', '\n'])
    {
        text = next.trim_start();
    }
    if text.starts_with('$') || text.starts_with("@'") {
        return "PowerShell".into();
    }
    let mut words = text.split_ascii_whitespace();
    let Some(first) = words.next() else {
        return String::new();
    };
    if first.contains(['=', '?', '@', '|', '&', ';']) || first.contains("://") {
        return String::new();
    }
    let first = first.rsplit(['/', '\\']).next().unwrap_or(first);
    let first = first.strip_suffix(".exe").unwrap_or(first);
    let valid = |s: &str| {
        s.len() <= 40
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    };
    if !valid(first) || first.is_empty() || first.starts_with(['-', '.']) {
        return String::new();
    }
    let mut label = first.to_owned();
    let next = words.next().unwrap_or("");
    const PROGRAMS: &[&str] = &[
        "git", "cargo", "npm", "pnpm", "yarn", "go", "rustup", "docker", "uv", "dotnet", "bun",
        "gh", "make", "pip", "pip3",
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

pub(crate) fn caption(call: &ToolCall) -> String {
    if call.kind == ToolKind::Execute {
        let command = call
            .content
            .iter()
            .find_map(|part| match part {
                ToolContent::Terminal {
                    command: Some(cmd), ..
                } if !cmd.is_empty() => Some(cmd.as_str()),
                _ => None,
            })
            .or_else(|| call.input.as_ref()?.get("command")?.as_str());
        return command.map(command_caption).unwrap_or_default();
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
