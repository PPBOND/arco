use crate::{assets, tool_log::Lines};
use arco_proto::{ToolCall, ToolContent, ToolKind};
use cpui::Ui;
use std::time::{Duration, Instant};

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
        let layout = &mut self.layouts[surface as usize];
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
                    ui.row()
                        .w_fill()
                        .px(12)
                        .py(6)
                        .gap(8)
                        .items_start()
                        .children(|ui| {
                            ui.text("$").mono().text_size(12.).line_height(19.5).muted();
                            // A long command has an intrinsic minimum width larger than the
                            // card. Reserve both labels before allowing the command to wrap.
                            let status = exit.map(|code| {
                                (
                                    code,
                                    assets::t("item.exitCode").replace("{code}", &code.to_string()),
                                )
                            });
                            let measure = |text: &str, size| {
                                ui.font_system()
                                    .measure(
                                        cpui::Font::new(
                                            cpui::FontKind::Mono,
                                            theme.text_size(size),
                                        ),
                                        text,
                                    )
                                    .ceil()
                            };
                            let labels = measure("$", 12.)
                                + 8.
                                + status.as_ref().map_or(0., |(_, s)| measure(s, 10.) + 8.);
                            let room = (ui.available_width() - labels).max(1.);
                            ui.column().w_fill().max_w(room).children(|ui| {
                                ui.selection_block(
                                    (&group, "terminal", self.lines.epoch),
                                    [0, 0, 0],
                                    |ui| {
                                        ui.text(command)
                                            .mono()
                                            .text_size(12.)
                                            .line_height(19.5)
                                            .w_fill()
                                            .selectable();
                                    },
                                );
                            });
                            if let Some((code, label)) = status {
                                ui.text(label)
                                    .mono()
                                    .text_size(10.)
                                    .text_color(if code == 0 {
                                        theme.muted_foreground
                                    } else {
                                        crate::work_header::token("errorForeground")
                                    });
                            }
                        });
                    ui.column().w_fill().h(1).bg(theme.border).children(|_| {});
                }
                if !output.is_empty() || running {
                    ui.column().w_fill().px(12).py(8).children(|ui| {
                        let scale = ui.theme().text_scale;
                        let pitch = 19.5 * scale;
                        let geometry = (
                            ui.theme().text_size(12.).to_bits(),
                            ui.available_width().to_bits(),
                            ui.font_system().revision(),
                        );
                        if layout.geometry != Some(geometry) {
                            layout.geometry = Some(geometry);
                            layout.viewport = 0.;
                        }
                        let count = self.lines.rows.len().max(usize::from(running));
                        let limit = 288. * scale;
                        let height = if layout.viewport > 0. {
                            layout.viewport
                        } else {
                            (count as f32 * pitch).min(limit)
                        };
                        let list = ui.list(count).h(height).estimated_row_height_px(pitch);
                        let list = if running { list.stick_to_end() } else { list };
                        let list = list.row_key(|i| i).show(|ui, i| {
                            let text = self
                                .lines
                                .rows
                                .get(i)
                                .map(|r| &output[r.clone()])
                                .unwrap_or("")
                                .trim_end_matches('\r');
                            let cursor = running && i + 1 == count;
                            ui.selection_block(
                                (&group, "terminal", self.lines.epoch),
                                [i as u64 + 1, 0, 0],
                                |ui| {
                                    ui.rich_text::<()>(|rich| {
                                        rich.text(if text.is_empty() && !cursor {
                                            " "
                                        } else {
                                            text
                                        })
                                        .text_color(crate::work_header::token("secondaryLabel"));
                                        if cursor {
                                            let phase = self.cursor.elapsed().as_secs_f32()
                                                * std::f32::consts::PI;
                                            rich.text("▌").text_color(
                                                theme
                                                    .muted_foreground
                                                    .alpha(0.45 + 0.15 * phase.cos()),
                                            );
                                        }
                                    })
                                    .font(cpui::FontKind::Mono)
                                    .text_size(12.)
                                    .line_height(19.5)
                                    .w(cpui::Sizing::Percent(1.))
                                    .selectable();
                                },
                            );
                            if cursor {
                                ui.request_repaint_after(Duration::from_millis(80));
                            }
                        });
                        let measured = ui.list_content_height(&list).min(limit);
                        if measured > 0. && (layout.viewport - measured).abs() > 0.5 {
                            layout.viewport = measured;
                            ui.request_repaint_after(Duration::ZERO);
                        }
                    });
                }
            });
        if let Some(range) = ui.take_selection_copy((&group, "terminal", self.lines.epoch)) {
            ui.copy_text(self.copy(output, range));
        }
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
pub(crate) fn caption(call: &ToolCall) -> String {
    if call.kind == ToolKind::Execute {
        let mut lines = unwrap_shell(&call.title)
            .split('\n')
            .filter(|s| !s.trim().is_empty());
        let Some(first) = lines.next() else {
            return call.title.clone();
        };
        return if lines.next().is_some() {
            format!("{first} …")
        } else {
            first.into()
        };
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
    fn captions_abbreviate_multiline_commands_and_up_to_three_diff_names() {
        let mut call:ToolCall=serde_json::from_value(serde_json::json!({"callId":"call","kind":"execute","title":"pwsh -Command 'echo one\necho two'","status":"completed","content":[],"locations":[],"childThreadIds":[]})).unwrap();
        assert_eq!(caption(&call), "echo one …");
        call.kind = ToolKind::Edit;
        call.title = "Edit files".into();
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
