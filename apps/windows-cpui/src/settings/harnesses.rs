//! Settings > Harness: the programs that agents run on, how each copy got here, and whether its
//! maker has a newer one. Accounts are Settings > Agents'.
use super::*;
use arco_proto::{
    harness_of,
    rpc::{HarnessAction, HarnessInfo},
};
use std::rc::Rc;

mod custom;
#[cfg(test)]
mod tests;

/// Opening the page asks the makers again when their last answer is older than this.
const STALE_MS: i64 = 6 * 60 * 60 * 1000;
const PICK: &str = "harness-program";

#[derive(Default)]
pub(crate) struct Harnesses {
    pub list: Rc<[HarnessInfo]>,
    /// Asking the makers for their newest versions.
    checking: bool,
    /// Why the last question failed. It stays until the next one.
    failed: Option<String>,
    /// The page asked by itself, once.
    asked: bool,
    /// The harness that the file dialog chooses a program for.
    choosing: Option<String>,
}

impl Harnesses {
    pub fn replace(&mut self, list: Vec<HarnessInfo>) {
        self.list = list.into();
    }

    fn checked_at(&self) -> Option<i64> {
        self.list
            .iter()
            .filter_map(|harness| harness.checked_at)
            .max()
    }

    pub fn answered(&mut self, list: Vec<HarnessInfo>, checked: bool) {
        self.replace(list);
        if checked {
            self.checking = false;
            self.failed = None;
        }
    }

    pub fn check_failed(&mut self, message: String) {
        self.checking = false;
        self.failed = Some(message);
    }
}

fn source_text(harness: &HarnessInfo) -> Option<String> {
    let via = |manager: &str| assets::t("harness.via").replace("{manager}", manager);
    Some(match harness.source.as_deref()? {
        "npm" => via("npm"),
        "winget" => via("winget"),
        "brew" => via("Homebrew"),
        _ => assets::t("harness.standalone").to_owned(),
    })
}

fn failed_title(action: HarnessAction) -> &'static str {
    assets::t(match action {
        HarnessAction::Install => "harness.installFailed",
        HarnessAction::Update => "harness.updateFailed",
        HarnessAction::Uninstall | HarnessAction::Remove | HarnessAction::Restore => "status.error",
    })
}

fn running_text(action: HarnessAction) -> &'static str {
    assets::t(match action {
        HarnessAction::Install => "harness.installing",
        HarnessAction::Update => "harness.updating",
        HarnessAction::Uninstall | HarnessAction::Remove | HarnessAction::Restore => {
            "common.loading"
        }
    })
}

impl Conversation {
    pub(super) fn load_harnesses(&mut self) {
        self.fetch("harnesses.list", json!({}), "harnesses");
    }

    pub(super) fn check_harnesses(&mut self) {
        self.product.harnesses.asked = true;
        self.product.harnesses.checking = true;
        let params = json!({"check": true});
        self.fetch("harnesses.list", params, "harness-check");
    }

    /// The first look at the page also looks for updates, unless that was done lately.
    fn check_when_stale(&mut self) {
        let harnesses = &self.product.harnesses;
        let stale = harnesses
            .checked_at()
            .is_none_or(|at| crate::wall_time::now_ms().saturating_sub(at) > STALE_MS);
        if stale
            && !harnesses.asked
            && !harnesses.list.is_empty()
            && self.product.connected
            && !self.settings_read_only()
        {
            self.check_harnesses();
        }
    }

    pub(super) fn run_harness(&mut self, harness: &str, action: HarnessAction) {
        self.action(
            "harnesses.run",
            json!({"harness": harness, "action": action}),
        );
    }

    fn harness_action(&mut self, harness: &HarnessInfo, action: HarnessAction) {
        if action == HarnessAction::Update && harness.id == "codex" {
            // The version manager verifies the CLI and preserves the previous
            // installation. Never replace a global npm copy from this shortcut.
            self.codex_manager.offer_release(harness.latest.as_deref());
            self.open_settings("harnesses/codex".into());
        } else if action == HarnessAction::Update && harness.managed_update {
            let Some(path) = &harness.path else { return };
            let params = json!({"harness":harness.id,"action":action,"replaceProgram":path});
            let message = assets::t("harness.switchMagpie")
                .replace("{version}", harness.latest.as_deref().unwrap_or_default());
            self.product.dialogs.confirm = Some(("harnesses.run", params, message));
        } else {
            self.run_harness(&harness.id, action);
        }
    }

    /// The page's own action, beside its title.
    pub(super) fn harness_check_button(&mut self, ui: &mut Ui<'_>) {
        let harnesses = &self.product.harnesses;
        let checking = harnesses.checking;
        if let Some(reason) = harnesses.failed.as_ref().filter(|_| !checking) {
            let color = crate::work_header::token("errorForeground");
            ui.text(failed_title(HarnessAction::Update))
                .text_size(12.)
                .text_color(color)
                .tooltip(reason);
        } else if let Some(at) = harnesses.checked_at().filter(|_| !checking) {
            let ago = crate::wall_time::now_ms().saturating_sub(at);
            let text = assets::t("harness.checked").replace("{time}", &agents::span(ago));
            ui.text(text).text_size(12.).muted();
        }
        if checking {
            crate::activity::loading(ui, 14.);
        }
        let icon = assets::icon_color_at(ui, "refresh-cw", false, ui.theme().foreground, 14.);
        let button = ui
            .button(assets::t("harness.check"))
            .icon(&icon)
            .icon_size(14.)
            .outline()
            .small();
        if button
            .disabled(checking || !self.product.connected)
            .clicked()
        {
            self.check_harnesses();
        }
    }

    pub(super) fn harnesses_page(&mut self, ui: &mut Ui<'_>) {
        self.check_when_stale();
        let read_only = self.settings_read_only();
        agents::intro(ui, assets::t("harness.intro"));
        let list = self.product.harnesses.list.clone();
        let mut open = None;
        let mut run = None;
        let (here, away): (Vec<_>, Vec<_>) = list
            .iter()
            .filter(|harness| !harness.custom)
            .partition(|harness| harness.installed);
        for (title, shown) in [("harness.installed", here), ("harness.available", away)] {
            if shown.is_empty() {
                continue;
            }
            sub_title(ui, assets::t(title), title == "harness.installed");
            group(ui, |ui| {
                for (index, harness) in shown.into_iter().enumerate() {
                    if index > 0 {
                        item::separator(ui);
                    }
                    ui.key(&harness.id, |ui| {
                        let (opened, wanted) = harness_row(ui, harness, read_only);
                        if opened {
                            open = Some(harness.id.clone());
                        }
                        if let Some(action) = wanted {
                            run = Some((harness, action));
                        }
                    });
                }
            });
        }
        self.custom_agents_ui(ui, read_only);
        if let Some((harness, action)) = run {
            self.harness_action(harness, action);
        }
        if let Some(id) = open {
            self.open_settings(format!("harnesses/{id}"));
        }
    }

    pub(super) fn harness_page(&mut self, ui: &mut Ui<'_>, id: &str) {
        self.check_when_stale();
        self.program_chosen(ui);
        let list = self.product.harnesses.list.clone();
        let Some(harness) = list.iter().find(|harness| harness.id == id) else {
            if list.is_empty() {
                // The list is on its way.
                ui.row().w_fill().py(40).justify_center().children(|ui| {
                    crate::activity::loading(ui, 18.);
                });
            } else {
                self.product.settings_page = Some("harnesses".into());
                ui.request_repaint();
            }
            return;
        };
        let read_only = self.settings_read_only();
        let mut line: Vec<_> = harness.vendor.clone().into_iter().collect();
        line.extend(source_text(harness));
        let mut website = false;
        let back = assets::t("harness.title");
        let mark = item::Mark::Agent(id);
        if item::header(ui, back, mark, &harness.name, &line.join(" · "), |ui| {
            if harness.website.is_some() {
                let icon = ui.theme().foreground;
                let icon = assets::icon_color_at(ui, "external-link", false, icon, 13.);
                website = ui
                    .button(assets::t("harness.website"))
                    .icon(&icon)
                    .icon_size(13.)
                    .outline()
                    .small()
                    .clicked();
            }
        }) {
            self.product.settings_page = Some("harnesses".into());
        }
        if let Some(url) = harness.website.as_ref().filter(|_| website) {
            self.open_link(url);
        }
        if read_only {
            agents::intro(ui, assets::t("settings.remoteReadOnly"));
        }
        self.version_group(ui, harness, read_only);
        if !harness.custom && !harness.removed && (harness.installed || id == "magpie") {
            self.program_group(ui, harness, read_only);
        }
        self.harness_agents(ui, harness);
        if !read_only && harness.installed && harness.task.is_none() {
            self.uninstall_group(ui, harness);
        }
    }

    fn uninstall_group(&mut self, ui: &mut Ui<'_>, harness: &HarnessInfo) {
        let physical = harness.uninstall_command.is_some();
        let zh = assets::current_language().starts_with("zh");
        let label = assets::t(if physical {
            "voice.uninstall"
        } else {
            "sidebar.remove"
        });
        let hint = match (physical, zh) {
            (true, true) => "卸载此程序，保留 Arco 中的会话和配置。",
            (false, true) => "停止自动检测，保留程序和会话。可在可用列表中重新启用。",
            (true, false) => "Uninstall this program and keep Arco history and settings.",
            _ => "Stop detection and keep the program. Enable it again under Available.",
        };
        let title = format!("{label} {}", harness.name);
        let dialog = "uninstall-harness";
        group(ui, |ui| {
            row_with(
                ui,
                |ui| {
                    ui.text(&title).font_medium().w_fill();
                },
                Some(hint),
                |ui| {
                    if ui.button(label).small().outline().clicked() {
                        ui.open_dialog(dialog);
                    }
                },
            );
        });
        ui.dialog(dialog)
            .title(&title)
            .w(DIALOG_WIDTH)
            .children(|ui| {
                ui.text(hint).w_fill();
                if let Some(command) = &harness.uninstall_command {
                    ui.text(command).text_size(12.).muted().w_fill();
                }
                let (cancel, confirm) = dialog_footer(ui, |ui| {
                    (
                        ui.button(assets::t("common.cancel")).ghost().clicked(),
                        ui.button(label).danger().clicked(),
                    )
                });
                if cancel || confirm {
                    ui.close_dialog(dialog);
                }
                if confirm {
                    self.run_harness(
                        &harness.id,
                        if physical {
                            HarnessAction::Uninstall
                        } else {
                            HarnessAction::Remove
                        },
                    );
                }
            });
    }

    fn version_group(&mut self, ui: &mut Ui<'_>, harness: &HarnessInfo, read_only: bool) {
        sub_title(ui, assets::t("settings.version"), true);
        if harness.removed {
            group(ui, |ui| {
                row(ui, "harness.detect", None, |ui| {
                    if ui
                        .button(assets::t("settings.enabled"))
                        .small()
                        .primary()
                        .disabled(read_only)
                        .clicked()
                    {
                        self.run_harness(&harness.id, HarnessAction::Restore);
                    }
                })
            });
            return;
        }
        // Codex keeps several versions side by side and has its own way to move between them.
        let codex = self.product.agents.iter().find(|agent| agent.id == "codex");
        if harness.id == "codex"
            && !read_only
            && let Some(agent) = codex.filter(|agent| agent.installed).cloned()
        {
            if harness.outdated {
                self.codex_manager.offer_release(harness.latest.as_deref());
            }
            let disabled = !self.agent_enabled("codex");
            let zh = assets::language(&self.product.prefs).starts_with("zh");
            group(ui, |ui| self.codex_manager.panel(ui, &agent, disabled, zh));
            return;
        }
        let mut run = None;
        let mut cancel = false;
        let connected = self.product.connected;
        group(ui, |ui| {
            if let Some(task) = &harness.task {
                let elsewhere = self.remote_files();
                ui.column().w_fill().px(16).py(13).children(|ui| {
                    cancel = task_rows(ui, harness, task, read_only, elsewhere);
                });
                if task.error.is_none() {
                    return;
                }
                row_divider(ui);
            }
            let unknown = assets::t("harness.unknown");
            let action = if harness.installed {
                HarnessAction::Update
            } else {
                HarnessAction::Install
            };
            let title = if harness.installed {
                harness.version.as_deref().unwrap_or(unknown)
            } else {
                assets::t("harness.notInstalled")
            };
            let hint = match (&harness.latest, harness.outdated) {
                (Some(latest), true) => {
                    Some(assets::t("harness.newer").replace("{version}", latest))
                }
                (Some(_), false) if harness.installed && harness.version.is_some() => {
                    Some(assets::t("harness.current").to_owned())
                }
                _ => None,
            };
            let wanted = !harness.installed
                || harness.outdated
                || harness.latest.is_none()
                || harness.version.is_none();
            row_layout(
                ui,
                true,
                None,
                |ui| {
                    ui.text(title)
                        .font_medium()
                        .line_height(20)
                        .tabular_nums(true)
                        .w_fill()
                        .selectable();
                },
                hint.as_deref(),
                |ui| {
                    if (harness.command.is_none() && !(harness.managed_update && harness.outdated))
                        || read_only
                        || !wanted
                    {
                        return;
                    }
                    let button = ui.button(assets::t(match action {
                        HarnessAction::Install => "harness.install",
                        HarnessAction::Update => "harness.update",
                        _ => unreachable!(),
                    }));
                    let button = if harness.outdated || !harness.installed {
                        button.primary()
                    } else {
                        button.outline()
                    };
                    if button.small().disabled(!connected).clicked() {
                        run = Some(action);
                    }
                },
            );
            if let Some(command) = harness
                .command
                .as_ref()
                .filter(|_| wanted && !read_only && harness.id != "magpie")
            {
                row_divider(ui);
                command_row(ui, command, harness.installed);
            } else if harness.outdated && harness.command.is_none() && !harness.managed_update {
                row_divider(ui);
                ui.column().w_fill().px(16).py(11).children(|ui| {
                    ui.text(assets::t("harness.manual"))
                        .text_size(12.)
                        .line_height(17)
                        .muted()
                        .w_fill();
                });
            }
        });
        if let Some(action) = run {
            self.harness_action(harness, action);
        }
        if cancel {
            self.action("harnesses.cancel", json!({"harness": harness.id}));
        }
    }

    fn program_group(&mut self, ui: &mut Ui<'_>, harness: &HarnessInfo, read_only: bool) {
        // A missing manual binary still needs a way back to automatic detection.
        let manual = self.product.settings["agents"][&harness.id]["binaryPath"].as_str();
        let fallback = manual.filter(|_| harness.path.is_none()).map(str::to_owned);
        let Some(path) = harness.path.as_ref().or(fallback.as_ref()) else {
            return;
        };
        sub_title(ui, assets::t("harness.program"), false);
        let chosen = manual.is_some();
        let mut choose = false;
        let mut detect = false;
        let mut show = false;
        group(ui, |ui| {
            let hint = assets::t("harness.programHint");
            show = item::path_row(ui, "", hint, path, !read_only);
            if read_only {
                return;
            }
            ui.row()
                .w_fill()
                .px(16)
                .pb(12)
                .gap(8)
                .flex_wrap()
                .children(|ui| {
                    let theme = control_theme(ui);
                    ui.with_theme(theme, |ui| {
                        let button = ui.button(assets::t("harness.choose")).outline().small();
                        choose = button.clicked();
                        if chosen {
                            let button = ui.button(assets::t("harness.detect")).ghost();
                            detect = button.small().clicked();
                        }
                    });
                });
        });
        #[cfg(windows)]
        let choose = choose && {
            let elsewhere = self.remote_files();
            if elsewhere {
                let program = crate::remote_project::Purpose::Program(harness.id.clone());
                self.choose_on_host(ui, program);
            }
            !elsewhere
        };
        if choose {
            self.product.harnesses.choosing = Some(harness.id.clone());
            let folder = std::path::Path::new(path).parent();
            let mut dialog = cpui::FileDialog::open_file();
            if let Some(folder) = folder {
                dialog = dialog.directory(folder);
            }
            ui.show_file_dialog(PICK, dialog);
        }
        if detect {
            self.use_program(&harness.id, None);
        }
        if show {
            self.show_on_host(path);
        }
    }

    fn program_chosen(&mut self, ui: &mut Ui<'_>) {
        let picked = ui.file_dialog_result(PICK);
        let picked = picked.and_then(|paths| Some(paths.first()?.to_string_lossy().into_owned()));
        if let Some(program) = picked
            && let Some(harness) = self.product.harnesses.choosing.take()
        {
            self.use_program(&harness, Some(program));
        }
    }

    pub(crate) fn use_program(&mut self, harness: &str, program: Option<String>) {
        if harness == "codex" {
            self.codex_manager.rescan();
        }
        self.save_agent_config(harness, json!({"binaryPath": program}));
    }

    fn harness_agents(&mut self, ui: &mut Ui<'_>, harness: &HarnessInfo) {
        let agents = self.agents_shown(ui);
        let users: Vec<_> = agents
            .iter()
            .filter(|agent| harness_of(&agent.id) == harness.id)
            .filter(|agent| harness.installed || agent.id != harness.id)
            .collect();
        if users.is_empty() {
            return;
        }
        let mut open = None;
        let mut add = false;
        ui.row().w_fill().items_center().children(|ui| {
            sub_title(ui, assets::t("settings.agents"), false);
            if harness.installed && self.addable_harness(Some(&harness.id)).is_some() {
                let mut theme = control_theme(ui);
                theme.foreground = theme.accent.mix(theme.foreground, 0.2);
                add = ui.with_theme(theme, |ui| {
                    let icon = ui.theme().foreground;
                    let icon = assets::icon_color_at(ui, "plus", false, icon, 13.);
                    ui.button(assets::t("agents.add"))
                        .icon(&icon)
                        .icon_size(13.)
                        .ghost()
                        .small()
                        .clicked()
                });
            }
        });
        group(ui, |ui| {
            for (index, agent) in users.into_iter().enumerate() {
                if index > 0 {
                    item::separator(ui);
                }
                ui.key(&agent.id, |ui| {
                    if self.agent_row(ui, agent, !self.agent_enabled(&agent.id)) {
                        open = Some(agent.id.clone());
                    }
                });
            }
        });
        if let Some(id) = open {
            self.open_settings(format!("agents/{id}"));
        }
        if add {
            self.begin_adding_agent(ui, Some(&harness.id));
        }
        self.add_agent_dialog(ui);
    }
}

fn command_row(ui: &mut Ui<'_>, command: &str, installed: bool) {
    let hint = assets::t(if installed {
        "harness.commandHint"
    } else {
        "harness.installHint"
    });
    row_layout(
        ui,
        true,
        None,
        |ui| {
            ui.text(command)
                .mono()
                .text_size(12.)
                .line_height(19)
                .w_fill()
                .selectable();
        },
        Some(hint),
        |ui| {
            if assets::button(ui, "copy", assets::t("common.copy")) {
                ui.copy_text(command);
            }
        },
    );
}

/// A command under way, or the words of one that failed. Whether to stop it or put them away.
fn task_rows(
    ui: &mut Ui<'_>,
    harness: &HarnessInfo,
    task: &arco_proto::rpc::HarnessTask,
    read_only: bool,
    elsewhere: bool,
) -> bool {
    let mut cancel = false;
    let close = |ui: &mut Ui<'_>, key: &'static str| {
        !read_only && ui.button(assets::t(key)).ghost().small().clicked()
    };
    if let Some(error) = &task.error {
        ui.row().w_fill().gap(8).children(|ui| {
            item::failure(ui, failed_title(task.action), error);
            cancel = close(ui, "common.close");
        });
        return cancel;
    }
    ui.row().w_fill().gap(10).items_center().children(|ui| {
        crate::activity::loading(ui, 15.);
        ui.column().w_fill().gap(1).children(|ui| {
            ui.text(running_text(task.action))
                .font_medium()
                .line_height(20)
                .w_fill();
            let line = match (&task.output, task.action) {
                (Some(output), _) => Some(output.as_str()),
                (None, HarnessAction::Install) => Some(assets::t(if elsewhere {
                    "harness.inTerminalThere"
                } else {
                    "harness.inTerminal"
                })),
                (None, _) => harness.command.as_deref(),
            };
            if let Some(line) = line {
                ui.text(line)
                    .text_size(12.)
                    .line_height(17)
                    .muted()
                    .truncate()
                    .w_fill();
            }
        });
        cancel = close(ui, "common.cancel");
    });
    cancel
}

/// A harness in the list, and the button that brings it up to date or here.
fn harness_row(
    ui: &mut Ui<'_>,
    harness: &HarnessInfo,
    read_only: bool,
) -> (bool, Option<HarnessAction>) {
    let mut opened = false;
    let mut wanted = None;
    let failed = harness.task.as_ref().filter(|task| task.error.is_some());
    let running = harness.task.as_ref().filter(|task| task.error.is_none());
    let mut line = Vec::new();
    if let Some(task) = running {
        line.push(running_text(task.action).to_owned());
        line.extend(task.output.clone());
    } else if let Some(task) = failed {
        line.push(failed_title(task.action).to_owned());
    } else if harness.installed {
        line.extend(harness.version.clone());
        line.extend(source_text(harness));
        if harness.agents.len() > 1 {
            let count = harness.agents.len().to_string();
            line.push(assets::t("harness.agentCount").replace("{n}", &count));
        }
    } else {
        line.extend(harness.vendor.clone());
    }
    let action = match (harness.installed, harness.outdated) {
        _ if harness.removed => Some((HarnessAction::Restore, "settings.enabled")),
        (false, _) => Some((HarnessAction::Install, "harness.install")),
        (true, true) => Some((HarnessAction::Update, "harness.update")),
        _ => None,
    };
    let action = action.filter(|_| {
        (harness.removed
            || harness.command.is_some()
            || harness.managed_update
            || harness.id == "codex" && harness.installed && harness.latest.is_some())
            && harness.task.is_none()
            && !read_only
    });
    let row = item::Row {
        mark: item::Mark::Agent(&harness.id),
        name: &harness.name,
        pill: None,
        line: &line.join(" · "),
        note: "",
        failed: failed.is_some(),
        quiet: false,
        button: action.is_some(),
    };
    ui.row().w_fill().items_center().children(|ui| {
        opened = item::row(ui, &row, |ui| {
            if running.is_some() {
                crate::activity::loading(ui, 14.);
            } else if harness.outdated {
                let latest = harness.latest.as_deref().unwrap_or_default();
                ui.badge(assets::t("harness.newer").replace("{version}", latest))
                    .warning();
            } else if harness.installed && harness.latest.is_some() && harness.version.is_some() {
                ui.text(assets::t("harness.current")).text_size(12.).muted();
            }
        });
        let Some((action, key)) = action else { return };
        ui.row().pr(16).children(|ui| {
            let theme = control_theme(ui);
            ui.with_theme(theme, |ui| {
                let label = format!("{} {}", assets::t(key), harness.name);
                let download = (harness.id == "magpie" && !harness.installed).then(|| {
                    assets::icon_color_at(ui, "download", false, ui.theme().foreground, 14.)
                });
                let button = ui.button(assets::t(key)).outline().small();
                let button = if let Some(icon) = &download {
                    button.icon(icon).icon_size(14.)
                } else {
                    button
                };
                if button.aria_label(label).clicked() {
                    wanted = Some(action);
                }
            });
        });
    });
    (opened, wanted)
}
