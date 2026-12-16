use super::*;

impl Conversation {
    pub(super) fn notification_settings(&mut self, ui: &mut Ui<'_>) {
        let mut value =
            serde_json::to_value(crate::notices::resolved(&self.product.settings)).unwrap();
        let before = value.clone();

        ui.column().w_fill().gap(0).children(|ui| {
            Self::notification_mode(ui, &mut value);
            Self::event_preferences(ui, &mut value);
            Self::badge_settings(ui, &mut value);
        });
        if value != before {
            self.setting("notifications", value);
        }
    }

    fn notification_mode(ui: &mut Ui<'_>, value: &mut Value) {
        group(ui, |ui| {
            let mut mode = value["mode"]
                .as_str()
                .unwrap_or("notifications")
                .to_string();
            let modes: Vec<_> = ["off", "notifications", "sound", "notifications_and_sound"]
                .into_iter()
                .map(|mode| {
                    (
                        mode.to_owned(),
                        caption(&format!("settings.notificationsMode.{mode}")),
                    )
                })
                .collect();
            row(
                ui,
                "settings.notificationsMode",
                Some("settings.notificationsHint"),
                |ui| {
                    if ui
                        .select(&mut mode, &modes)
                        .small()
                        .w(160)
                        .aria_label(assets::t("settings.notificationsMode"))
                        .changed()
                    {
                        value["mode"] = json!(mode);
                    }
                },
            );
            if value["mode"] != "off" {
                row_divider(ui);
                let mut enabled = value["backgroundOnly"].as_bool().unwrap_or(true);
                let label = "settings.notificationsBackgroundOnly";
                let hint = Some("settings.notificationsBackgroundOnlyHint");
                if switch_row(ui, label, hint, &mut enabled) {
                    value["backgroundOnly"] = json!(enabled);
                }
            }
        });
    }

    fn event_preferences(ui: &mut Ui<'_>, value: &mut Value) {
        if value["mode"] != "off" {
            sub_title(ui, assets::t("settings.notificationsEvents"), false);
            group(ui, |ui| {
                for (i, (key, label)) in [
                    ("onComplete", "settings.notificationsOnComplete"),
                    ("onInput", "settings.notificationsOnInput"),
                    ("onError", "settings.notificationsOnError"),
                ]
                .into_iter()
                .enumerate()
                {
                    if i > 0 {
                        row_divider(ui);
                    }
                    let mut enabled = value[key].as_bool().unwrap_or(true);
                    if switch_row(ui, label, None, &mut enabled) {
                        value[key] = json!(enabled);
                    }
                }
            });
        }
    }

    fn badge_settings(ui: &mut Ui<'_>, value: &mut Value) {
        sub_title(ui, assets::t("settings.notificationsBadgeGroup"), false);
        group(ui, |ui| {
            let label = "settings.notificationsBadge";
            let mut enabled = value["badgeEnabled"].as_bool().unwrap_or(true);
            let hint = Some("settings.notificationsBadgeHint");
            if switch_row(ui, label, hint, &mut enabled) {
                value["badgeEnabled"] = json!(enabled);
            }
            if !enabled {
                return;
            }
            for (key, label, choices) in [
                (
                    "badgeScope",
                    "settings.notificationsBadgeScope",
                    ["attention", "needs_input"],
                ),
                (
                    "badgeClear",
                    "settings.notificationsBadgeClear",
                    ["on_thread_open", "on_window_focus"],
                ),
            ] {
                row_divider(ui);
                let mut selected = value[key].as_str().unwrap_or(choices[0]).to_owned();
                row(ui, label, None, |ui| {
                    if choice_strip(ui, |ui| {
                        ui.segmented(&mut selected)
                            .w_fill()
                            .inset(2.)
                            .aria_label(assets::localized(label))
                            .children(|group| {
                                for choice in choices {
                                    group.item(
                                        choice.to_owned(),
                                        caption(&format!("{label}.{choice}")),
                                    );
                                }
                            })
                    }) {
                        value[key] = json!(selected);
                    }
                });
            }
        });
    }

    pub(super) fn agent_settings(&mut self, ui: &mut Ui<'_>) {
        self.native_agent_settings(ui);
    }
}
