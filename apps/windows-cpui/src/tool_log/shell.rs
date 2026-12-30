//! The inline shell shares the existing row index with the raw inspector.
//! Only the visible rows are painted, even after revealing earlier output.
use super::{Lines, Tool, Ui, assets};
use crate::tool_terminal::{script, unwrap_shell};

const TAIL: usize = 12;

fn section(ui: &mut Ui<'_>, label: &str, exit: Option<i32>, copy: &str) {
    ui.row()
        .w_fill()
        .min_h(24)
        .items_center()
        .gap(6)
        .children(|ui| {
            ui.text(label).text_size(12.).muted();
            if let Some(code) = exit.filter(|&code| code != 0) {
                ui.text(assets::t("item.exitCode").replace("{code}", &code.to_string()))
                    .text_size(11.5)
                    .text_color(crate::work_header::token("errorForeground"))
                    .truncate();
            }
            ui.spacer();
            if !copy.is_empty() {
                crate::painting::copy_code(ui, copy);
            }
        });
}

impl Tool {
    pub(crate) fn shell_command(&self, ui: &mut Ui<'_>) {
        let Some(raw) = script(&self.call) else {
            // Some adapters supply only the command as a title. A shell
            // name by itself does not describe a second command.
            let title = self.call.title.trim();
            if !title.is_empty()
                && !matches!(
                    title,
                    "PowerShell 7" | "PowerShell" | "pwsh" | "bash" | "sh" | "zsh" | "cmd"
                )
            {
                command_section(ui, title);
            }
            return;
        };
        let command = unwrap_shell(raw);
        if self.has_script_section(command) {
            command_section(ui, command);
        }
    }

    fn has_script_section(&self, command: &str) -> bool {
        command.chars().nth(60).is_some()
            || command.contains(['\r', '\n'])
            || self.command_line() != command
    }

    pub(crate) fn short_command(&self) -> Option<&str> {
        script(&self.call)
            .map(unwrap_shell)
            .filter(|s| !s.is_empty() && !self.has_script_section(s))
    }
}

fn command_section(ui: &mut Ui<'_>, command: &str) {
    ui.key("shell-script", |ui| {
        ui.column().w_fill().gap(4).children(|ui| {
            section(ui, assets::t("custom.command"), None, command);
            ui.scroll().w_fill().max_h(200).children(|ui| {
                ui.text(command)
                    .mono()
                    .text_size(13.)
                    .line_height(20.)
                    .w_fill()
                    .selectable();
            });
        });
    });
}

fn reported_exit(line: &str) -> Option<i32> {
    [
        "PowerShell exit code: ",
        "Exit code: ",
        "Exit code ",
        "Error: Exit code ",
    ]
    .iter()
    .find_map(|prefix| line.strip_prefix(prefix))?
    .trim()
    .parse()
    .ok()
}

fn earlier(n: usize) -> String {
    match assets::current_language() {
        "zh" | "zh-Hant" => format!("查看前 {n} 行"),
        "ko" => format!("이전 {n}줄 보기"),
        "ja" => format!("前の {n} 行を表示"),
        "es" => format!("Ver {n} líneas anteriores"),
        "fr" => format!("Afficher les {n} lignes précédentes"),
        "de" => format!("{n} vorherige Zeilen anzeigen"),
        _ if n == 1 => "Show 1 earlier line".into(),
        _ => format!("Show {n} earlier lines"),
    }
}

impl Lines {
    pub(super) fn shell_output(
        &self,
        ui: &mut Ui<'_>,
        text: &str,
        exit: Option<i32>,
        running: bool,
        group: impl std::hash::Hash,
    ) {
        let last = self
            .rows
            .len()
            .saturating_sub(usize::from(text.ends_with('\n')));
        let reported = self
            .rows
            .first()
            .filter(|r| r.len() < 80)
            .and_then(|r| reported_exit(&text[r.clone()]));
        let start = usize::from(reported.is_some() && !running);
        let exit = exit.or(reported);
        if last <= start && exit.unwrap_or(0) == 0 {
            ui.text(assets::t(if running {
                "status.running"
            } else {
                "notify.finished"
            }))
            .text_size(12.)
            .muted();
            return;
        }
        let printed = if last > start {
            text[self.rows[start].start..self.rows[last - 1].end].trim_end_matches('\r')
        } else {
            ""
        };
        // Extra chunks of very long logical lines are layout boundaries. Do not
        // report them as omitted lines or cut a command's result mid-line.
        let hidden = if self.rows.len() == self.newlines + 1 {
            last.saturating_sub(start + TAIL)
        } else {
            0
        };
        ui.column().w_fill().gap(4).children(|ui| {
            section(ui, assets::t("item.output"), exit, printed);
            let mut all = hidden > 0 && ui.local("shell-all", || false);
            if hidden > 0 {
                let label = if all {
                    assets::t("item.showLess").to_owned()
                } else {
                    earlier(hidden)
                };
                let icon = if all {
                    cpui::IconName::ChevronDown
                } else {
                    cpui::IconName::ChevronUp
                };
                let mut theme = ui.theme();
                theme.foreground = theme.muted_foreground;
                theme.control_height_sm = 22.;
                if ui.with_theme(theme, |ui| {
                    ui.button(&label)
                        .small()
                        .ghost()
                        .icon(icon)
                        .icon_size(12.)
                        .expanded(all)
                        .clicked()
                }) {
                    all = !all;
                    ui.local_mut("shell-all", || false, |v| *v = all);
                    ui.request_repaint();
                }
            }
            let first = if all { start } else { start + hidden };
            if last <= first {
                return;
            }
            let scale = ui.theme().text_scale;
            let pitch = 20. * scale;
            let ink = ui.theme().foreground.mix(ui.theme().muted_foreground, 0.25);
            let count = last - first;
            let selection = (&group, "log-text", self.epoch);
            ui.key(("shell-lines", all), |ui| {
                // The first estimate assumes single-line rows. Allow wrapped
                // paths and hashes to grow the viewport up to the scroll limit.
                let limit = 384. * scale;
                let height = ui.local("shell-height", || (count as f32 * pitch).min(limit));
                let list = ui.list(count).estimated_row_height_px(pitch).h(height);
                let list = if running && !all {
                    list.stick_to_end()
                } else {
                    list
                };
                let shown = list.row_key(|i| first + i).show(|ui, i| {
                    let at = first + i;
                    let value = text[self.rows[at].clone()].trim_end_matches('\r');
                    ui.selection_block(selection, [at as u64, 0, 0], |ui| {
                        ui.text(value)
                            .mono()
                            .text_size(13.)
                            .line_height(20.)
                            .text_color(ink)
                            .w(cpui::Sizing::Percent(1.))
                            .selectable();
                    });
                });
                let measured = ui.list_content_height(&shown).min(limit);
                if measured > 0. && (height - measured).abs() > 0.5 {
                    ui.local_mut("shell-height", || height, |v| *v = measured);
                    ui.request_repaint_after(std::time::Duration::ZERO);
                }
            });
            if let Some(range) = ui.take_selection_copy(selection) {
                ui.copy_text(self.copy(text, range));
            }
        });
    }
}
