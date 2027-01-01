#[path = "devices.rs"]
mod devices;
use super::*;

fn direct_pairing(pairing: &Value, status: &Value) -> Value {
    let pairing = live_pairing(pairing, status, crate::wall_time::now_ms());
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
        let read_only = self.settings_read_only();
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
                self.resume_error(ui);
                if self.relay_setup_pending() {
                    return;
                }
                if self.product.host.remote["relayProfileId"].is_string() {
                    self.device_list(ui);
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
                // Closed, it is as far from the next section as a card is.
                let below = if self.relay.show_other { 4. } else { 16. };
                let toggled = ui
                    .row()
                    .mb(below)
                    .children(|ui| ui.button(label).icon(&icon).ghost().clicked());
                if toggled {
                    self.relay.show_other = !self.relay.show_other;
                }
                if !self.relay.show_other {
                    self.device_list(ui);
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
                self.set_remote(params);
            }
            if active {
                self.pair_device(ui);
            }
        }
        self.device_list(ui);
    }

    /// Another computer that stops its remote access also ends the connection to here.
    pub(crate) fn set_remote(&mut self, params: Value) {
        if params["enabled"] == false && self.remote_files() {
            let question =
                assets::t("settings.remoteStopConfirm").replace("{computer}", self.host_name());
            self.product.dialogs.confirm = Some(("remote.set", params, question));
        } else {
            self.fetch("remote.set", params, "remote");
        }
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
            if !cfg!(windows) || remote_url(&self.product.host.remote).is_some() {
                self.resume_error(ui);
            }
        });
    }
    fn resume_error(&self, ui: &mut Ui<'_>) {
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
    }
    fn pair_device(&mut self, ui: &mut Ui<'_>) {
        sub_title(ui, assets::t("settings.pairDevice"), false);
        let pairing = direct_pairing(&self.product.host.pairing, &self.product.host.remote);
        let remaining = pairing["expiresAt"].as_i64().map(|expires| {
            let left = expires.saturating_sub(crate::wall_time::now_ms()).max(0) as u64;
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
                        ui.text(assets::t("settings.pairIntro"))
                            .text_size(12.5)
                            .line_height(18)
                            .muted()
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
                                        <= crate::wall_time::now_ms(),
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
            // The list of computers belongs to this PC.
            #[cfg(windows)]
            if self.product.host.app_info.is_some() && !self.remote_files() {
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
        self.paired_devices(ui);
    }
}
