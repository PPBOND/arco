use super::*;

fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if assets::current_language().starts_with("zh") {
        zh
    } else {
        en
    }
}

struct Label {
    title: String,
    detail: String,
    icon: &'static str,
    tint: u32,
    code: String,
}

impl Label {
    fn new(device: &Value, alias: Option<&str>) -> Self {
        let name = device["name"].as_str().unwrap_or_default().trim();
        let relay = device["id"]
            .as_str()
            .and_then(|id| id.strip_prefix("relay:"));
        let code: String = relay.unwrap_or_default().chars().take(6).collect();
        let generated = relay.is_some() && name.strip_prefix("Relay ") == Some(code.as_str());
        let old_name = name
            .strip_prefix("Arco Mobile (")
            .and_then(|s| s.strip_suffix(')'))
            .filter(|s| s.starts_with("Android ") || matches!(*s, "iPhone" | "iPad"));
        let platform = match (device["platform"].as_str(), old_name) {
            (None | Some("mobile"), Some(s)) if s.starts_with("Android ") => "android",
            (None | Some("mobile"), Some("iPhone" | "iPad")) => "ios",
            (Some(value), _) => value,
            _ => "",
        };
        let model = device["model"].as_str().filter(|s| !s.is_empty());
        let (os, fallback, icon, tint) = match platform {
            "android" => (
                "Android",
                tr("安卓手机", "Android phone"),
                "device-android",
                0x13865b,
            ),
            "ios" => (
                "iOS",
                old_name
                    .filter(|s| matches!(*s, "iPhone" | "iPad"))
                    .unwrap_or(tr("iOS 设备", "iOS device")),
                "device-ios",
                0x6556ca,
            ),
            "windows" => (
                "Windows",
                tr("Windows 电脑", "Windows PC"),
                "device-windows",
                0x2175d9,
            ),
            "mobile" => (
                tr("移动端", "Mobile"),
                tr("移动设备", "Mobile device"),
                "device-ios",
                0x657689,
            ),
            "web" => (
                tr("网页端", "Web"),
                tr("网页浏览器", "Web browser"),
                "globe",
                0x167e91,
            ),
            _ => (
                tr("平台未知", "Unknown platform"),
                tr("配对设备", "Paired device"),
                "device-link",
                0x657689,
            ),
        };
        let custom =
            (!generated && old_name.is_none() && !name.is_empty() && name != "Arco Mobile")
                .then_some(name);
        let default = if matches!(platform, "android" | "ios") {
            model.unwrap_or(fallback)
        } else {
            fallback
        };
        let title = alias.or(custom).unwrap_or(default).to_owned();
        let mut detail = Vec::new();
        if !title.starts_with(os) || !matches!(platform, "windows" | "ios" | "android") {
            detail.push(os);
        }
        if let Some(model) = model.filter(|v| *v != title && *v != os) {
            detail.push(model);
        }
        detail.push(if relay.is_some() {
            tr("中继", "Relay")
        } else {
            tr("直连", "Direct")
        });
        if device["current"] == true {
            detail.push(tr("当前设备", "This device"));
        }
        Self {
            title,
            detail: detail.join("  ·  "),
            icon,
            tint,
            code,
        }
    }

    fn identity(&self) -> String {
        if self.code.is_empty() {
            self.title.clone()
        } else {
            format!("{} · {}", self.title, self.code)
        }
    }
}

enum Action {
    Alias(String, String),
    Revoke(String, String),
}

fn device_row(ui: &mut Ui<'_>, device: &Value, prefs: &Value, now: i64) -> Option<Action> {
    let id = device["id"].as_str()?;
    let alias = prefs["deviceAliases"][id].as_str();
    let label = Label::new(device, alias);
    let mut action = None;
    let wide = content_width(ui, 0.) >= 470. * ui.theme().text_scale;
    let tint = cpui::Color::hex(label.tint);
    let ink = if ui.theme().is_dark() {
        tint.mix(ui.theme().foreground, 0.39)
    } else {
        tint
    };
    let identity = label.identity();
    let seen = device["lastSeenAt"].as_i64();
    let stamp = seen
        .or_else(|| device["createdAt"].as_i64())
        .filter(|ts| *ts > 0);
    let time = stamp.map(|ts| {
        let when = crate::child::relative_time(ts, now, prefs);
        let prefix = if seen.is_some() {
            tr("上次连接", "Last connected")
        } else {
            tr("配对时间", "Paired")
        };
        let recent = now.saturating_sub(ts);
        let minutes = ((recent as f64 / 1000.).round() / 60.).round();
        let days = ((minutes / 60.).round() / 24.).round();
        let suffix = if recent >= 44_500 && days < 30. {
            tr("前", " ago")
        } else {
            ""
        };
        format!("{prefix} {when}{suffix}")
    });
    ui.row()
        .w_fill()
        .items_center()
        .px(16)
        .py(13)
        .gap(12)
        .children(|ui| {
            ui.row()
                .size(34, 34)
                .rounded(10)
                .bg(ink.alpha(0.11))
                .items_center()
                .justify_center()
                .children(|ui| {
                    let image = assets::icon_color_at(ui, label.icon, false, ink, 20.);
                    ui.image(&image).size(20., 20.);
                });
            ui.column().w_fill().gap(2).children(|ui| {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.text(&label.title)
                        .font_semibold()
                        .text_size(14.)
                        .line_height(20)
                        .truncate();
                    if !label.code.is_empty() {
                        ui.text(&label.code).text_size(11.).mono().muted();
                    }
                });
                ui.text(&label.detail)
                    .text_size(12.)
                    .line_height(17)
                    .muted()
                    .w_fill()
                    .truncate();
                if !wide && let Some(time) = &time {
                    ui.text(time)
                        .text_size(11.)
                        .line_height(16)
                        .muted()
                        .w_fill()
                        .truncate();
                }
            });
            if wide && let Some(time) = &time {
                ui.text(time).muted().text_size(12.).tabular_nums(true);
            }
            let icon = assets::icon(ui, "ellipsis", false);
            let more = format!("{} · {identity}", tr("设备操作", "Device actions"));
            let trigger = ui
                .button(&more)
                .icon(&icon)
                .icon_only()
                .icon_size(18.)
                .ghost()
                .small()
                .tooltip(&more)
                .response();
            ui.dropdown_menu(&trigger).children(|ui| {
                if assets::context_action(ui, "pencil", tr("设置备注", "Edit label"), true, false)
                {
                    action = Some(Action::Alias(
                        id.into(),
                        alias.unwrap_or_default().to_owned(),
                    ));
                }
                if assets::context_action(ui, "x", tr("撤销访问", "Revoke access"), true, true)
                {
                    action = Some(Action::Revoke(id.into(), identity.clone()));
                }
            });
        });
    action
}

impl Conversation {
    pub(crate) fn device_revoked(&mut self, params: &Value) {
        #[cfg(windows)]
        {
            let devices = self.product.host.remote["devices"].as_array();
            let own = devices
                .into_iter()
                .flatten()
                .any(|device| device["current"] == true && device["id"] == params["deviceId"]);
            if own && self.guest.is_some() {
                // The access of this very view. Its card here is of no use anymore.
                self.computer_revoked();
                return;
            }
        }
        #[cfg(not(windows))]
        let _ = params;
        self.fetch("remote.status", json!({}), "remote");
    }

    pub(super) fn paired_devices(&mut self, ui: &mut Ui<'_>) {
        let devices = self.product.host.remote["devices"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        #[cfg(windows)]
        if devices.is_empty() && self.pairing_visible() {
            return;
        }
        let mut action = None;
        let now = crate::wall_time::now_ms();
        group(ui, |ui| {
            if devices.is_empty() {
                ui.row().w_fill().p(16).children(|ui| {
                    ui.text(assets::t("settings.noDevices"))
                        .muted()
                        .line_height(20)
                        .w_fill();
                });
            }
            for (index, device) in devices.iter().enumerate() {
                if index > 0 {
                    let line = ui.theme().surface.mix(ui.theme().border, 0.65);
                    ui.row().w_fill().pl(62).pr(16).children(|ui| {
                        ui.column().w_fill().h(1).bg(line).children(|_| {});
                    });
                }
                ui.key(device["id"].as_str().unwrap_or(""), |ui| {
                    if let Some(next) = device_row(ui, device, &self.product.prefs, now) {
                        action = Some(next);
                    }
                });
            }
        });
        match action {
            Some(Action::Revoke(id, name)) => {
                let title = tr(
                    "确认撤销此设备的访问权限？",
                    "Revoke access for this device?",
                );
                self.product.dialogs.confirm = Some((
                    "remote.revokeDevice",
                    json!({"deviceId":id}),
                    format!("{title}\n{name}"),
                ));
            }
            Some(Action::Alias(id, name)) => {
                let fields = &mut self.product.dialogs.fields;
                fields.insert("device:id".into(), id);
                fields.insert("device:label".into(), name);
                ui.open_dialog("device-label");
            }
            None => {}
        }
        ui.dialog("device-label")
            .title(tr("设置设备备注", "Edit device label"))
            .w(DIALOG_WIDTH)
            .children(|ui| {
                let fields = &mut self.product.dialogs.fields;
                let id = fields.get("device:id").cloned().unwrap_or_default();
                let value = fields.entry("device:label".into()).or_default();
                let submit = ui
                    .text_input(value)
                    .aria_label(tr("设备备注", "Device label"))
                    .w_fill()
                    .autofocus()
                    .max_length(48)
                    .submitted();
                ui.text(tr(
                    "备注仅在本机显示，留空可恢复默认名称。",
                    "Only shown here. Leave blank to restore the default name.",
                ))
                .muted()
                .text_size(12.)
                .w_fill();
                let (cancel, save) = dialog_footer(ui, |ui| {
                    (
                        ui.button(assets::t("common.cancel")).ghost().clicked(),
                        ui.button(assets::t("common.save")).primary().clicked(),
                    )
                });
                if !cancel
                    && (save || submit)
                    && self.product.host.remote["devices"]
                        .as_array()
                        .is_some_and(|items| items.iter().any(|item| item["id"] == id))
                {
                    let mut labels = self.product.prefs["deviceAliases"]
                        .as_object()
                        .cloned()
                        .unwrap_or_default();
                    if value.trim().is_empty() {
                        labels.remove(&id);
                    } else {
                        labels.insert(id, json!(value.trim()));
                    }
                    self.pref("deviceAliases", json!(labels));
                }
                if cancel || save || submit {
                    ui.close_dialog("device-label");
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_direct_names_and_user_labels_survive_recognition() {
        let old = json!({"id":"phone","name":"Arco Mobile (Android 15)"});
        assert_eq!(Label::new(&old, None).icon, "device-android");
        let phone = json!({"id":"phone","name":"Work","platform":"ios","model":"iPhone 16 Pro"});
        let label = Label::new(&phone, None);
        assert_eq!(label.title, "Work");
        assert!(label.detail.contains("iPhone 16 Pro"));
        assert_eq!(Label::new(&phone, Some("Home")).title, "Home");
        let old = json!({"id":"relay:abc123xyz","name":"Relay abc123"});
        let label = Label::new(&old, None);
        assert_eq!(label.code, "abc123");
        assert_eq!(label.icon, "device-link");
        assert!(!label.title.contains("Relay"));
    }
}
