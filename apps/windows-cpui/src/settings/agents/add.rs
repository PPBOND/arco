//! Adding an agent: another account for a harness that can keep several apart.
use super::*;

const DIALOG: &str = "agent-add";
const PICK: &str = "agent-add-folder";
pub(super) const NAME_CHARS: usize = 40;

#[derive(Clone, Default)]
pub(super) struct Draft {
    harness: String,
    name: String,
    /// `None` starts with an empty folder of Arco's own.
    folder: Option<String>,
    /// A folder from the file dialog, which stays on the list.
    picked: Option<String>,
}

impl Conversation {
    /// Harnesses that are here and can run several agents.
    fn addable(&self) -> impl Iterator<Item = (&str, &'static str)> {
        let agents = self.product.agents.iter();
        agents
            .filter(|agent| {
                agent.installed && arco_proto::ACCOUNT_HARNESSES.contains(&agent.id.as_str())
            })
            .filter_map(|agent| Some((agent.id.as_str(), harness_name(&agent.id)?)))
    }

    pub(in crate::settings) fn addable_harness(&self, requested: Option<&str>) -> Option<&str> {
        if self.settings_read_only() || !self.product.connected {
            return None;
        }
        self.addable()
            .map(|(id, _)| id)
            .find(|id| requested.is_none_or(|wanted| wanted == *id))
    }

    pub(in crate::settings) fn begin_adding_agent(
        &mut self,
        ui: &mut Ui<'_>,
        harness: Option<&str>,
    ) {
        let Some(harness) = self.addable_harness(harness) else {
            return;
        };
        self.product.accounts.adding = Some(Draft {
            harness: harness.to_owned(),
            ..Draft::default()
        });
        self.fetch("agents.accountFolders", json!({}), "account-folders");
        ui.open_dialog(DIALOG);
    }

    pub(crate) fn account_folder_chosen(&mut self, folder: String) {
        if let Some(draft) = &mut self.product.accounts.adding {
            draft.folder = Some(folder.clone());
            draft.picked = Some(folder);
        }
    }

    pub(in crate::settings) fn add_agent_dialog(&mut self, ui: &mut Ui<'_>) {
        let picked = ui.file_dialog_result(PICK);
        if let Some([folder]) = picked {
            self.account_folder_chosen(folder.to_string_lossy().into_owned());
        }
        let Some(mut draft) = self.product.accounts.adding.take() else {
            return;
        };
        if !ui.is_dialog_open(DIALOG) {
            return;
        }
        let addable: Vec<_> = self.addable().collect();
        let (mut cancel, mut add, mut pick) = (false, false, false);
        ui.dialog(DIALOG)
            .title(assets::t("agents.add"))
            .w(DIALOG_WIDTH)
            .children(|ui| {
                ui.text(assets::t("agents.addHint")).muted().w_fill();
                let available = addable.iter().any(|(id, _)| *id == draft.harness);
                if addable.len() > 1 || !available && !addable.is_empty() {
                    choose_harness(ui, &mut draft, &addable);
                }
                ui.column().w_fill().gap(6).children(|ui| {
                    ui.text(assets::t("custom.name"))
                        .text_size(13.)
                        .font_medium()
                        .line_height(20);
                    ui.text_input(&mut draft.name)
                        .w_fill()
                        .placeholder(assets::t("agents.addNameHint"))
                        .aria_label(assets::t("custom.name"));
                });
                ui.column().w_fill().gap(6).children(|ui| {
                    ui.text(assets::t("agents.folder"))
                        .text_size(13.)
                        .font_medium()
                        .line_height(20);
                    pick = choose_folder(ui, &mut draft, &self.product.accounts.folders);
                });
                let named = draft.name.trim().chars().count() <= NAME_CHARS;
                dialog_footer(ui, |ui| {
                    cancel = ui.button(assets::t("common.cancel")).ghost().clicked();
                    let button = ui.button(assets::t("composer.add")).primary();
                    let ready =
                        named && available && self.product.connected && !self.settings_read_only();
                    add = button.disabled(!ready).clicked();
                });
            });
        #[cfg(windows)]
        let pick = pick && {
            let elsewhere = self.remote_files();
            if elsewhere {
                self.choose_on_host(ui, crate::remote_project::Purpose::Account);
            }
            !elsewhere
        };
        if pick {
            ui.show_file_dialog(PICK, cpui::FileDialog::open_folder());
        }
        if add {
            let name = draft.name.trim();
            let name = (!name.is_empty()).then(|| name.to_owned());
            let params = json!({"harness": draft.harness, "name": name, "folder": draft.folder});
            self.action("agents.add", params);
        }
        if add || cancel {
            ui.close_dialog(DIALOG);
        } else {
            self.product.accounts.adding = Some(draft);
        }
    }
}

fn choose_harness(ui: &mut Ui<'_>, draft: &mut Draft, addable: &[(&str, &'static str)]) {
    let before = draft.harness.clone();
    ui.column().w_fill().gap(6).children(|ui| {
        ui.text(assets::t("harness.title"))
            .text_size(13.)
            .font_medium()
            .line_height(20);
        let theme = segmented_theme(ui);
        ui.with_theme(theme, |ui| {
            ui.segmented(&mut draft.harness)
                .w_fill()
                .aria_label(assets::t("harness.title"))
                .children(|group| {
                    for &(id, name) in addable {
                        group.item(id.to_owned(), name);
                    }
                });
        });
    });
    if draft.harness != before {
        // A folder belongs to one harness.
        draft.folder = None;
        draft.picked = None;
    }
}

/// Whether to open the file dialog.
fn choose_folder(ui: &mut Ui<'_>, draft: &mut Draft, folders: &[AccountFolder]) -> bool {
    let new = assets::t("agents.folderNew");
    let hint = assets::t("agents.folderNewHint");
    if option(ui, draft.folder.is_none(), new, hint) {
        draft.folder = None;
    }
    let mut listed = false;
    for folder in folders
        .iter()
        .filter(|folder| folder.harness == draft.harness)
    {
        listed |= draft.picked.as_ref() == Some(&folder.folder);
        let chosen = draft.folder.as_ref() == Some(&folder.folder);
        if option(ui, chosen, &folder.name, &folder.folder) {
            draft.folder = Some(folder.folder.clone());
        }
    }
    if let Some(path) = draft.picked.as_ref().filter(|_| !listed) {
        let name = std::path::Path::new(path).file_name();
        let name = name.map_or_else(|| path.clone(), |name| name.to_string_lossy().into_owned());
        if option(ui, draft.folder.as_ref() == Some(path), &name, path) {
            draft.folder = Some(path.clone());
        }
    }
    let theme = control_theme(ui);
    ui.with_theme(theme, |ui| {
        ui.button(assets::t("agents.folderPick"))
            .ghost()
            .small()
            .clicked()
    })
}

/// One of several choices, chosen by a click anywhere on it.
fn option(ui: &mut Ui<'_>, chosen: bool, title: &str, line: &str) -> bool {
    let theme = ui.theme();
    let label = format!("{title} · {line}");
    let response = ui.action_row(label, Some(chosen), |ui, response| {
        let border = if chosen {
            theme.accent
        } else if response.hovered() {
            theme.foreground.alpha(0.24)
        } else {
            theme.border
        };
        let ground = if chosen {
            theme.surface.mix(theme.accent, 0.07)
        } else {
            theme.surface
        };
        ui.row()
            .w_fill()
            .px(12)
            .py(9)
            .gap(10)
            .items_center()
            .rounded(9)
            .border(1, border)
            .bg(ground)
            .children(|ui| {
                ui.column().w_fill().gap(1).children(|ui| {
                    ui.text(title)
                        .text_size(13.)
                        .font_medium()
                        .line_height(19)
                        .truncate()
                        .w_fill();
                    ui.text(line)
                        .text_size(12.)
                        .line_height(17)
                        .muted()
                        .truncate()
                        .w_fill();
                });
                if chosen {
                    let icon = assets::icon_color_at(ui, "check", false, theme.accent, 15.);
                    ui.image(&icon).size(15, 15);
                }
            });
    });
    response.clicked()
}
