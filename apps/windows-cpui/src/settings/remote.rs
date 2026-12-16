use super::*;

fn direct_pairing(pairing: &Value, status: &Value) -> Value {
    let pairing = live_pairing(pairing, status, unix_millis());
    if let (Some(url), Some(address)) = (pairing["url"].as_str(), remote_url(status))
        && url
            .strip_prefix(address)
            .is_some_and(|suffix| suffix.starts_with("/#pair="))
    {
        return pairing;
    }
    Value::Null
}

#[cfg(windows)]
impl Conversation {
    pub(crate) fn needs_direct_pairing(&self) -> bool {
        let status = &self.product.host.remote;
        remote_url(status).is_some() && direct_pairing(&self.product.host.pairing, status).is_null()
    }
}

impl Conversation {
    pub(super) fn remote_settings(&mut self, ui: &mut Ui<'_>) {
        let active = remote_url(&self.product.host.remote).is_some();
        let read_only = self
            .product
            .host
            .app_info
            .as_ref()
            .is_some_and(|info| info.remote_client);
        #[cfg(windows)]
        if read_only {
            self.leave_add_device();
        } else if active {
            self.clear_relay_invitation();
        } else {
            self.clear_direct_pairing();
        }
        if !read_only {
            #[cfg(windows)]
            if !active {
                let zh = assets::current_language().starts_with("zh");
                sub_title(ui, if zh { "中继" } else { "Relay" }, true);
                let width = content_width(ui, 0.);
                self.relay_settings(ui, width);
                if self.relay_setup_pending() {
                    return;
                }
                if self.product.host.remote["relayProfileId"].is_string() {
                    self.device_list(ui);
                    self.resume_setting(ui);
                    return;
                }
                let label = if zh {
                    "局域网、Tailscale 和反向代理"
                } else {
                    "LAN, Tailscale and reverse proxy"
                };
                let icon = assets::icon(
                    ui,
                    if self.relay.show_other {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    false,
                );
                if ui.button(label).icon(&icon).ghost().clicked() {
                    self.relay.show_other = !self.relay.show_other;
                }
                if !self.relay.show_other {
                    self.device_list(ui);
                    self.resume_setting(ui);
                    return;
                }
            }
            let mut request = None;
            group(ui, |ui| {
                request = if let Some(address) = remote_url(&self.product.host.remote) {
                    Self::active_endpoint(
                        ui,
                        address,
                        self.product.host.remote["lanUrl"].is_string(),
                    )
                } else {
                    self.endpoint_choices(ui)
                };
            });
            self.resume_setting(ui);
            if let Some(params) = request {
                self.fetch("remote.set", params, "remote");
            }
            if active {
                self.pair_device(ui);
            }
        }
        self.device_list(ui);
    }

    fn active_endpoint(ui: &mut Ui<'_>, address: &str, lan: bool) -> Option<Value> {
        let mut request = None;
        let label = assets::t("settings.remoteActive");
        row_with(
            ui,
            |ui| {
                ui.text(label).font_medium().line_height(20).w_fill();
                ui.text(address)
                    .mono()
                    .text_size(12.)
                    .line_height(16)
                    .muted()
                    .w_fill()
                    .selectable();
                if lan {
                    let warning = assets::color(&assets::current_palette()["warningForeground"]);
                    ui.text(assets::t("settings.lanActiveHint"))
                        .text_size(12.)
                        .line_height(16)
                        .text_color(warning)
                        .w_fill();
                }
            },
            None,
            |ui| {
                if ui
                    .button(assets::t("settings.remoteStop"))
                    .outline()
                    .small()
                    .clicked()
                {
                    request = Some(json!({"enabled":false,"tailscaleServe":false,"lan":false}));
                }
            },
        );
        request
    }
    fn endpoint_choices(&mut self, ui: &mut Ui<'_>) -> Option<Value> {
        let mut request = None;
        row(
            ui,
            "settings.tailscale",
            Some("settings.remoteEnableHint"),
            |ui| {
                if ui
                    .button(assets::t("settings.tailscaleServe"))
                    .outline()
                    .small()
                    .clicked()
                {
                    request = Some(json!({"enabled":true,"tailscaleServe":true}));
                }
            },
        );
        row_divider(ui);
        row(ui, "settings.lan", Some("settings.lanHint"), |ui| {
            if ui
                .button(assets::t("settings.remoteStart"))
                .outline()
                .small()
                .clicked()
            {
                request = Some(json!({"enabled":true,"lan":true}));
            }
        });
        row_divider(ui);
        self.proxy_settings(ui).or(request)
    }
    fn proxy_settings(&mut self, ui: &mut Ui<'_>) -> Option<Value> {
        let mut request = None;
        let name = assets::t("settings.remoteProxy");
        let port = self.product.host.remote["port"].as_u64().unwrap_or(4180);
        let hint = assets::t("settings.remoteProxyTarget")
            .replace("{target}", &format!("http://127.0.0.1:{port}"));
        field(ui, Some(name), Some(&hint), |ui| {
            let proxy = self
                .product
                .dialogs
                .fields
                .entry("remote:proxy".into())
                .or_default();
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                let submitted = ui
                    .text_input(proxy)
                    .placeholder("https://arco.example.com")
                    .aria_label(assets::t("settings.remoteProxyUrl"))
                    .w_fill()
                    .submitted();
                let start = ui
                    .button(assets::t("settings.remoteStart"))
                    .outline()
                    .small()
                    .disabled(proxy.trim().is_empty())
                    .clicked();
                if (submitted || start) && !proxy.trim().is_empty() {
                    request = Some(json!({"enabled":true,"externalUrl":proxy.trim()}));
                }
            });
        });
        request
    }
    fn resume_setting(&mut self, ui: &mut Ui<'_>) {
        let zh = assets::current_language().starts_with("zh");
        sub_title(ui, if zh { "启动" } else { "Startup" }, false);
        group(ui, |ui| {
            let mut resume = self.product.settings["remoteResume"]
                .as_bool()
                .unwrap_or(false);
            if switch_row(ui, "settings.remoteResume", None, &mut resume) {
                self.setting("remoteResume", json!(resume));
            }
            if let Some(error) = self.product.host.remote["resumeError"]
                .as_str()
                .filter(|e| !e.is_empty())
            {
                let color = assets::color(&assets::current_palette()["errorForeground"]);
                let text = assets::t("settings.remoteResumeFailed").replace("{error}", error);
                ui.column().w_fill().px(16).pb(12).children(|ui| {
                    ui.text(text)
                        .text_size(12.)
                        .line_height(16)
                        .text_color(color)
                        .w_fill()
                        .selectable();
                });
            }
        });
    }
    fn pair_device(&mut self, ui: &mut Ui<'_>) {
        sub_title(ui, assets::t("settings.pairDevice"), false);
        let pairing = direct_pairing(&self.product.host.pairing, &self.product.host.remote);
        let remaining = pairing["expiresAt"].as_i64().map(|expires| {
            let left = expires.saturating_sub(unix_millis()).max(0) as u64;
            ui.request_repaint_after(std::time::Duration::from_millis((left + 1).min(1000)));
            let seconds = left.div_ceil(1000);
            format!("{:02}:{:02}", seconds / 60, seconds % 60)
        });
        #[cfg(windows)]
        let busy = self.pairing_busy("pairing");
        #[cfg(not(windows))]
        let busy = false;
        let mut pair = false;
        group(ui, |ui| {
            let code = pairing["code"].as_str();
            row_with(
                ui,
                |ui| {
                    if let Some(code) = code {
                        ui.text(code)
                            .mono()
                            .font_semibold()
                            .text_size(28.)
                            .line_height(36)
                            .selectable();
                        if let Some(left) = &remaining {
                            ui.text(left).mono().muted().text_size(13.);
                        }
                    } else {
                        ui.text(assets::t("settings.pairDevice"))
                            .font_medium()
                            .line_height(20)
                            .w_fill();
                    }
                },
                pairing["url"].as_str(),
                |ui| {
                    ui.row().gap(8).items_center().children(|ui| {
                        if let Some(url) = pairing["url"].as_str()
                            && ui
                                .button(assets::t("settings.remoteCopyLink"))
                                .outline()
                                .small()
                                .disabled(
                                    pairing["expiresAt"].as_i64().unwrap_or_default()
                                        <= unix_millis(),
                                )
                                .clicked()
                        {
                            ui.copy_text(url);
                        }
                        pair = ui
                            .button(caption(if code.is_some() {
                                "settings.newCode"
                            } else {
                                "settings.pairDevice"
                            }))
                            .outline()
                            .small()
                            .disabled(busy)
                            .clicked();
                    });
                },
            );
            #[cfg(windows)]
            self.relay
                .direct_qr(ui, pairing["url"].as_str().filter(|_| !pair));
        });
        if pair {
            self.product.host.pairing = Value::Null;
            self.fetch("remote.createPairing", json!({}), "pairing");
        }
    }
    fn device_list(&mut self, ui: &mut Ui<'_>) {
        if !self.product.host.remote["relayProfileId"].is_string() {
            #[cfg(windows)]
            if self
                .product
                .host
                .app_info
                .as_ref()
                .is_some_and(|app| !app.remote_client)
            {
                ui.row()
                    .w_fill()
                    .items_center()
                    .pl(4)
                    .pt(4)
                    .pb(8)
                    .children(|ui| {
                        ui.text(assets::t("settings.devices"))
                            .font_semibold()
                            .text_size(13.)
                            .w_fill();
                        let zh = assets::current_language().starts_with("zh");
                        let label = if zh {
                            "连接另一台电脑"
                        } else {
                            "Connect another computer"
                        };
                        if ui.button(label).outline().small().clicked() {
                            self.leave_add_device();
                            self.open_add_computer();
                        }
                    });
            } else {
                sub_title(ui, assets::t("settings.devices"), false);
            }
            #[cfg(not(windows))]
            sub_title(ui, assets::t("settings.devices"), false);
        }
        let devices = self.product.host.remote["devices"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let mut revoke = None;
        #[cfg(windows)]
        if devices.is_empty() && self.pairing_visible() {
            return;
        }
        group(ui, |ui| {
            if devices.is_empty() {
                row_with(
                    ui,
                    |ui| {
                        ui.text(assets::t("settings.noDevices"))
                            .muted()
                            .line_height(20)
                            .w_fill();
                    },
                    None,
                    |_| {},
                );
            }
            for (index, device) in devices.iter().enumerate() {
                if index > 0 {
                    row_divider(ui);
                }
                let name = device["name"].as_str().unwrap_or("");
                ui.key(device["id"].as_str().unwrap_or(""), |ui| {
                    row_layout(
                        ui,
                        false,
                        Some("monitor"),
                        |ui| {
                            ui.text(name).font_medium().line_height(20).w_fill();
                        },
                        None,
                        |ui| {
                            if danger_outline(ui, assets::t("settings.revoke")) {
                                revoke = Some((device["id"].clone(), name.to_owned()));
                            }
                        },
                    );
                });
            }
        });
        if let Some((id, name)) = revoke {
            self.product.dialogs.confirm = Some((
                "remote.revokeDevice",
                json!({"deviceId":id}),
                format!("{} · {name}", assets::t("settings.revoke")),
            ));
        }
    }
}
