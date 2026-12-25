//! The page of one agent.
use super::*;

impl Conversation {
    pub(in crate::settings) fn agent_page(&mut self, ui: &mut Ui<'_>, id: &str) {
        let agents = self.agents_shown(ui);
        let Some(agent) = agents.iter().find(|agent| agent.id == id) else {
            // Removed here or on another client.
            self.product.settings_page = Some("agents".into());
            ui.request_repaint();
            return;
        };
        let read_only = self.settings_read_only();
        let mut enabled = self.agent_enabled(id);
        // An agent that is called like its harness does not say so twice.
        let harness = harness_name(id).filter(|harness| !agent.name.contains(harness));
        let version = agent.version.as_deref().unwrap_or_default();
        let line = format!("{} {version}", harness.unwrap_or_default());
        let mut switched = false;
        let title = &agent.name;
        let back = assets::t("settings.agents");
        let mark = item::Mark::Agent(id);
        if item::header(ui, back, mark, title, line.trim(), |ui| {
            ui.row().disabled(read_only).children(|ui| {
                switched = toggle(ui, &mut enabled, title);
            });
        }) {
            self.product.settings_page = Some("agents".into());
        }
        if switched {
            self.save_agent_config(id, json!({"enabled": enabled}));
        }
        if let Some(error) = agent.error.as_ref().filter(|_| enabled) {
            group(ui, |ui| {
                ui.column().w_fill().px(16).py(12).children(|ui| {
                    item::failure(ui, "", error);
                });
            });
        }
        if read_only {
            intro(ui, assets::t("settings.remoteReadOnly"));
        }
        if enabled && agent.installed {
            if services::takes_services(id) {
                self.services_group(ui, agent, read_only);
            }
            self.account_group(ui, agent, read_only);
            if !agent.rate_limits.is_empty() {
                sub_title(ui, assets::t("usage.limits"), false);
                group(ui, |ui| {
                    ui.column().w_fill().px(16).py(13).children(|ui| {
                        self.agent_rate_limits(ui, agent);
                    });
                });
            }
        }
        self.setup_group(ui, agent, enabled, read_only);
        if is_added_agent(id) && !read_only {
            self.remove_group(ui, agent);
        }
        self.remove_agent_dialog(ui);
    }

    fn setup_group(&mut self, ui: &mut Ui<'_>, agent: &AgentInfo, enabled: bool, read_only: bool) {
        sub_title(ui, assets::t("agents.setup"), false);
        let mut open = false;
        let mut show = None;
        group(ui, |ui| {
            if !read_only {
                self.name_row(ui, agent);
                row_divider(ui);
            }
            open = harness_row(ui, agent);
            if let Some(folder) = &agent.folder {
                row_divider(ui);
                let hint = assets::t("agents.folderHint");
                let label = assets::t("agents.folder");
                show = item::path_row(ui, label, hint, folder, !read_only).then_some(folder);
            }
            if !read_only {
                row_divider(ui);
                self.launch_settings(ui, agent, enabled);
            }
        });
        if let Some(folder) = show {
            self.show_on_host(folder);
        }
        if open {
            self.open_settings(format!("harnesses/{}", harness_of(&agent.id)));
        }
    }

    fn name_row(&mut self, ui: &mut Ui<'_>, agent: &AgentInfo) {
        let key = format!("agent:{}:name", agent.id);
        let saved = agent.name.clone();
        let mut name = self
            .product
            .dialogs
            .fields
            .remove(&key)
            .unwrap_or_else(|| saved.clone());
        let mut save = false;
        row(ui, "custom.name", None, |ui| {
            ui.row().gap(8).items_center().children(|ui| {
                let field = ui
                    .text_input(&mut name)
                    .small()
                    .w(200)
                    .aria_label(assets::t("custom.name"))
                    .response();
                let changed = name.trim() != saved;
                let entered = field.focused() && changed && ui.take_key(cpui::Key::Enter);
                if changed {
                    let button = ui.button(assets::t("common.save")).primary().small();
                    save = button.clicked() || entered;
                }
            });
        });
        if save {
            // Without a name of its own the agent has its harness's again.
            let name = name.trim();
            let name = (!name.is_empty()).then(|| name.to_owned());
            self.save_agent_config(&agent.id, json!({"name": name}));
        } else {
            self.product.dialogs.fields.insert(key, name);
        }
    }

    fn remove_group(&mut self, ui: &mut Ui<'_>, agent: &AgentInfo) {
        group(ui, |ui| {
            row(ui, "agents.remove", Some("agents.removeHint"), |ui| {
                if danger_outline(ui, assets::t("composer.removeAttachment")) {
                    // Another program can use a folder that Arco did not create.
                    let sign_out = agent.auth.can_sign_out && self.folder_is_ours(agent);
                    self.product.accounts.removing = Some((agent.id.clone(), sign_out));
                    ui.open_dialog("agent-remove");
                }
            });
        });
    }

    fn remove_agent_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some((id, mut sign_out)) = self.product.accounts.removing.clone() else {
            return;
        };
        let agent = self.product.agents.iter().find(|agent| agent.id == id);
        let Some(agent) = agent.filter(|_| ui.is_dialog_open("agent-remove")) else {
            self.product.accounts.removing = None;
            return;
        };
        let title = assets::t("agents.removeConfirm").replace("{agent}", &agent.name);
        let can_sign_out = agent.auth.can_sign_out;
        let mut remove = false;
        ui.dialog("agent-remove")
            .title(title)
            .w(DIALOG_WIDTH)
            .children(|ui| {
                ui.text(assets::t("agents.removeHint")).muted().w_fill();
                if can_sign_out {
                    ui.checkbox(&mut sign_out, assets::t("agents.removeSignOut"));
                }
                dialog_footer(ui, |ui| {
                    if ui.button(assets::t("common.cancel")).ghost().clicked() {
                        ui.close_dialog("agent-remove");
                    }
                    if ui
                        .button(assets::t("composer.removeAttachment"))
                        .danger()
                        .clicked()
                    {
                        remove = true;
                        ui.close_dialog("agent-remove");
                    }
                });
            });
        self.product.accounts.removing = Some((id.clone(), sign_out));
        if remove {
            self.product.accounts.removing = None;
            let params = json!({"agentId": id, "signOut": sign_out && can_sign_out});
            self.action("agents.remove", params);
        }
    }
}

fn harness_row(ui: &mut Ui<'_>, agent: &AgentInfo) -> bool {
    let theme = ui.theme();
    let name = harness_name(&agent.id).unwrap_or(&agent.name);
    let version = agent.version.as_deref().unwrap_or_default();
    let value = format!("{name} {version}");
    let mut opened = false;
    ui.row().w_fill().p(4).children(|ui| {
        let label = format!("{} · {}", assets::t("harness.title"), value.trim());
        let response = ui.action_row(label, None, |ui, response| {
            let fill = if response.hovered() { 0.045 } else { 0. };
            ui.row()
                .w_fill()
                .min_h(36)
                .px(12)
                .py(6)
                .gap(8)
                .items_center()
                .rounded(9)
                .bg(theme.foreground.alpha(fill))
                .children(|ui| {
                    ui.text(assets::t("harness.title"))
                        .font_medium()
                        .line_height(20)
                        .w_fill();
                    ui.text(value.trim()).text_size(12.5).muted().truncate();
                    let ink = theme.muted_foreground.alpha(0.75);
                    let arrow = assets::icon_color_at(ui, "chevron-right", false, ink, 14.);
                    ui.image(&arrow).size(14, 14);
                });
        });
        opened = response.clicked();
    });
    opened
}
