//! Inline gateway editor. Only the service RPC receives the typed key.
use super::*;

fn field_row(ui: &mut Ui<'_>, label: &str, width: f32, draw: impl FnOnce(&mut Ui<'_>)) {
    row_with(
        ui,
        |ui| {
            ui.text(label).font_medium().line_height(20).w_fill();
        },
        None,
        |ui| {
            ui.column().w(width).children(draw);
        },
    );
}

impl Conversation {
    pub(in crate::settings) fn magpie_settings(
        &mut self,
        ui: &mut Ui<'_>,
        agent: &AgentInfo,
        enabled: bool,
    ) {
        let settings = &self.product.settings["agents"]["magpie"];
        let saved = &settings["services"][0];
        let connected = saved["baseUrl"].is_string();
        let mut draft = self
            .product
            .accounts
            .service
            .take()
            .filter(|d| d.agent == "magpie")
            .unwrap_or_else(|| Draft {
                agent: "magpie".into(),
                name: "Magpie".into(),
                connected,
                address: saved["baseUrl"]
                    .as_str()
                    .or_else(|| settings["env"]["MAGPIE_BASE_URL"].as_str())
                    .unwrap_or_default()
                    .into(),
                interface: saved["api"].as_str().unwrap_or_default().into(),
                ..Draft::default()
            });
        let available = content_width(ui, 2.);
        let width = if available < 512. * ui.theme().text_scale {
            (available - 32.).max(1.)
        } else {
            (available - 174.).min(460.)
        };
        let busy = draft.sent.is_some();
        let mut save = false;
        let mut open = false;
        let mut name = self.setting_text("agent:magpie:name".into(), agent.name.clone());
        let version = agent.version.as_deref().unwrap_or("arco-magpie");
        let mut rename = false;
        let zh = assets::current_language().starts_with("zh");
        let api_title = if zh { "协议" } else { "Protocol" };
        let address_title = if zh { "网关地址" } else { "Gateway URL" };
        let key_title = if zh { "API 密钥" } else { "API key" };
        sub_title(ui, assets::t("agents.setup"), true);
        group(ui, |ui| {
            field_row(ui, assets::t("custom.name"), width, |ui| {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    let edit = ui
                        .text_input(&mut name.text)
                        .small()
                        .w_fill()
                        .aria_label(assets::t("custom.name"))
                        .response();
                    if name.text.trim() != agent.name {
                        rename = ui.button(assets::t("common.save")).small().clicked()
                            || edit.submitted();
                    }
                });
            });
            row_divider(ui);
            field_row(ui, assets::t("harness.title"), width, |ui| {
                let arrow = assets::icon_color_at(
                    ui,
                    "chevron-right",
                    false,
                    ui.theme().muted_foreground,
                    14.,
                );
                open = ui
                    .action_row(version, None, |ui, row| {
                        let fill =
                            ui.theme()
                                .foreground
                                .alpha(if row.hovered() { 0.06 } else { 0. });
                        ui.row()
                            .w_fill()
                            .h(28)
                            .px(10)
                            .items_center()
                            .rounded(7)
                            .bg(fill)
                            .children(|ui| {
                                ui.text(version).text_size(13.).muted().w_fill().truncate();
                                ui.image(&arrow).size(14, 14);
                            });
                    })
                    .clicked();
            });
        });
        if rename {
            let trimmed = name.text.trim();
            self.save_agent_config(
                "magpie",
                json!({"name":(!trimmed.is_empty()).then_some(trimmed)}),
            );
            name.text = trimmed.into();
        }
        self.keep_setting_text(name);
        if open {
            self.open_settings("harnesses/magpie".into());
        }
        sub_title(
            ui,
            if zh {
                "网关连接"
            } else {
                "Gateway connection"
            },
            false,
        );
        group(ui, |ui| {
            ui.column().w_fill().disabled(busy).children(|ui| {
                field_row(ui, address_title, width, |ui| {
                    let input = ui
                        .text_input(&mut draft.address)
                        .w_fill()
                        .small()
                        .placeholder("https://gateway.example.com")
                        .aria_label(address_title)
                        .response();
                    if input.changed() {
                        draft.done = false;
                    }
                    save |= input.submitted();
                });
                row_divider(ui);
                field_row(ui, key_title, width, |ui| {
                    let hint = if draft.connected {
                        assets::t("services.keyKept")
                    } else if zh {
                        "粘贴网关 API 密钥"
                    } else {
                        "Paste the gateway API key"
                    };
                    let input = ui
                        .text_input(&mut draft.key)
                        .w_fill()
                        .small()
                        .password()
                        .revealable()
                        .placeholder(hint)
                        .aria_label(key_title)
                        .response();
                    if input.changed() {
                        draft.done = false;
                    }
                    save |= input.submitted();
                });
                row_divider(ui);
                field_row(ui, api_title, width, |ui| {
                    let choices = [
                        ("", assets::t("services.apiAuto")),
                        INTERFACES[0],
                        INTERFACES[1],
                        INTERFACES[2],
                    ];
                    let mut choice = choices
                        .iter()
                        .find(|(id, _)| *id == draft.interface)
                        .map_or("", |c| c.0);
                    if ui
                        .select(&mut choice, &choices)
                        .small()
                        .w(width)
                        .aria_label(api_title)
                        .changed()
                    {
                        draft.interface = choice.into();
                        draft.done = false;
                    }
                });
            });
            if let Some((title, detail)) = &draft.error {
                ui.column().px(16).py(6).w_fill().children(|ui| {
                    item::failure(ui, assets::t(title), detail);
                });
            } else if let Some(error) = agent.error.as_deref().filter(|e| {
                enabled && connected && !draft.done && !e.contains("Set MAGPIE_BASE_URL")
            }) {
                ui.column().px(16).py(6).w_fill().children(|ui| {
                    item::failure(ui, "", error);
                });
            }
            row_divider(ui);
            let ready = !busy
                && self.product.connected
                && !draft.address.trim().is_empty()
                && (draft.connected || !draft.key.trim().is_empty());
            ui.row()
                .w_fill()
                .px(16)
                .py(11)
                .gap(10)
                .items_center()
                .children(|ui| {
                    let hint = if draft.done {
                        if zh {
                            "已保存，密钥已加密"
                        } else {
                            "Saved with encrypted key"
                        }
                    } else if draft.connected {
                        if zh {
                            "已保存密钥，更换网关时请重新输入"
                        } else {
                            "Key saved. Enter a new key to switch gateways."
                        }
                    } else if zh {
                        "密钥仅保存在本机"
                    } else {
                        "Your key stays on this computer."
                    };
                    ui.text(hint).text_size(12.).muted().w_fill();
                    if busy {
                        crate::activity::loading(ui, 15.);
                    }
                    save |= ui
                        .button(assets::t("common.save"))
                        .small()
                        .primary()
                        .disabled(!ready)
                        .clicked();
                });
            save &= ready;
        });
        group(ui, |ui| self.launch_settings(ui, agent, enabled));
        if save {
            let params = draft.params();
            draft.error = None;
            draft.sent = Some(params.clone());
            draft.done = false;
            self.action("agents.connectService", params);
        }
        self.product.accounts.service = Some(draft);
    }
}
