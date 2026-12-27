use super::*;

/// The text of a field that shows a setting, or what the user has typed over it.
pub(super) struct SettingText {
    pub text: String,
    key: String,
    saved: String,
    typed: bool,
}

impl Conversation {
    pub(super) fn bool_pref(&mut self, ui: &mut Ui<'_>, key: &str, label: &str, default: bool) {
        let mut value = self.product.prefs[key].as_bool().unwrap_or(default);

        if switch_row(ui, label, hint_key(label), &mut value) {
            self.pref(key, json!(value));
        }
    }

    pub(super) fn select_pref<const N: usize>(
        &mut self,
        ui: &mut Ui<'_>,
        key: &str,
        label: &str,
        default: &str,
        choices: &[(&str, &str); N],
    ) {
        let mut value = choices
            .iter()
            .find(|(id, _)| self.product.prefs[key].as_str() == Some(*id))
            .map_or(default, |c| c.0);
        let labels = choices.map(|(id, name)| (id, assets::localized(name)));
        row(ui, label, hint_key(label), |ui| {
            if ui
                .select(&mut value, &labels)
                .small()
                .w(CONTROL_WIDTH)
                .aria_label(assets::localized(label))
                .changed()
            {
                self.pref(key, json!(value));
            }
        });
    }

    pub(super) fn segmented_pref(
        &mut self,
        ui: &mut Ui<'_>,
        key: &str,
        label: &str,
        default: &str,
        choices: &[(&str, &str)],
    ) {
        let mut value = choices
            .iter()
            .find(|(id, _)| self.product.prefs[key].as_str() == Some(*id))
            .map_or(default, |c| c.0);
        row(ui, label, hint_key(label), |ui| {
            if choice_strip(ui, |ui| {
                ui.segmented(&mut value)
                    .w_fill()
                    .inset(2.)
                    .aria_label(assets::localized(label))
                    .children(|group| {
                        for (id, name) in choices {
                            group.item(*id, assets::localized(name));
                        }
                    })
            }) {
                self.pref(key, json!(value));
            }
        });
    }

    pub(super) fn font_size_control(&mut self, ui: &mut Ui<'_>) {
        let mut size = assets::chat_size(&self.product.prefs) as f64;
        let mut scale = if (size - 13.).abs() < 0.05 {
            "compact"
        } else if (size - 14.).abs() < 0.05 {
            "default"
        } else if (size - 15.5).abs() < 0.05 {
            "large"
        } else if (size - 17.).abs() < 0.05 {
            "xlarge"
        } else {
            ""
        };
        row(ui, "settings.fontScale", None, |ui| {
            ui.row()
                .gap(8)
                .flex_wrap()
                .justify_end()
                .items_center()
                .children(|ui| {
                    if ui.with_theme(choice_theme(ui), |ui| {
                        ui.segmented(&mut scale)
                            .inset(2.)
                            .aria_label(assets::t("settings.fontScale"))
                            .children(|group| {
                                for (id, key) in [
                                    ("compact", "settings.fontScale.compact"),
                                    ("default", "settings.fontScale.default"),
                                    ("large", "settings.fontScale.large"),
                                    ("xlarge", "settings.fontScale.xlarge"),
                                ] {
                                    group.item(id, assets::t(key));
                                }
                            })
                    }) {
                        self.pref("fontScale", json!(scale));
                        size = assets::chat_size(&self.product.prefs) as f64;
                    }
                    let mut theme = ui.theme();
                    theme.spacing = 8.;
                    if ui.with_theme(theme, |ui| {
                        ui.number_input(&mut size, 11.0..=24.0)
                            .step(0.5)
                            .decimals(1)
                            .small()
                            .w(52)
                            .aria_label(assets::t("settings.fontScale"))
                            .changed()
                    }) {
                        self.pref("chatFontSize", json!(size));
                    }
                    ui.text("px").text_size(12.).muted();
                });
        });
    }

    pub(super) fn ui_zoom_control(&mut self, ui: &mut Ui<'_>) {
        let mut value = assets::ui_zoom(&self.product.prefs);

        let label = assets::t("native.uiZoom");
        row(ui, "native.uiZoom", None, |ui| {
            if number_control(ui, &mut value, 0.8..=1.5, Some((0.05, 2)), label) {
                self.pref("uiZoom", json!(value));
            }
        });
    }

    /// Preset spans as in the original, and a day count once "Custom" is chosen.
    pub(super) fn activity_window(&mut self, ui: &mut Ui<'_>) {
        const PRESETS: [u64; 4] = [7, 14, 30, 0];

        let mut days = crate::sidebar::model::activity_days(&self.product.prefs) as u64;
        let custom =
            self.product.dialogs.fields.contains_key("activity:custom") || !PRESETS.contains(&days);
        let mut choice = (!custom).then_some(days);
        let pattern = assets::t("settings.activityDays");
        let names = ui.local_mut(
            ("activity-days", pattern),
            || std::rc::Rc::new(["7", "14", "30"].map(|value| pattern.replace("{n}", value))),
            |labels| labels.clone(),
        );
        let label = assets::t("settings.activityWindow");
        row(
            ui,
            "settings.activityWindow",
            Some("settings.activityWindowHint"),
            |ui| {
                ui.row()
                    .gap(8)
                    .flex_wrap()
                    .justify_end()
                    .items_center()
                    .children(|ui| {
                        if custom {
                            let mut theme = ui.theme();
                            theme.spacing = 8.;
                            let days_label = assets::t("settings.activityCustomDays");
                            if ui.with_theme(theme, |ui| {
                                ui.number_input(&mut days, 1..=3650)
                                    .small()
                                    .w(44)
                                    .aria_label(days_label)
                                    .changed()
                            }) {
                                self.pref("sidebarActivityDays", json!(days));
                            }
                            ui.text(assets::t("settings.activityDaysUnit"))
                                .text_size(12.)
                                .muted();
                        }
                        if ui.with_theme(choice_theme(ui), |ui| {
                            ui.segmented(&mut choice)
                                .inset(2.)
                                .aria_label(label)
                                .children(|group| {
                                    for (days, name) in PRESETS.into_iter().zip(names.iter()) {
                                        group.item(Some(days), name);
                                    }
                                    group.item(Some(0), assets::t("settings.activityAll"));
                                    group.item(None, assets::t("settings.activityCustom"));
                                })
                        }) {
                            self.apply_activity_window(choice);
                        }
                    });
            },
        );
    }

    fn apply_activity_window(&mut self, choice: Option<u64>) {
        if let Some(days) = choice {
            self.product.dialogs.fields.remove("activity:custom");
            self.pref("sidebarActivityDays", json!(days));
        } else {
            self.product
                .dialogs
                .fields
                .insert("activity:custom".into(), String::new());
        }
    }

    pub(super) fn setting_text(&mut self, key: String, saved: String) -> SettingText {
        let typed = self.product.dialogs.fields.remove(&key);
        SettingText {
            typed: typed.is_some(),
            text: typed.unwrap_or_else(|| saved.clone()),
            key,
            saved,
        }
    }

    /// Keeps the text for the next frame. A field without anything new shows the settings as they
    /// are, because other clients change them too. What was saved stays until the core has it.
    pub(super) fn keep_setting_text(&mut self, field: SettingText) {
        let saved = self.product.connected && !self.awaits(&["settings", "settings-write"]);
        if field.text != field.saved || field.typed && !saved {
            self.product.dialogs.fields.insert(field.key, field.text);
        }
    }

    pub(super) fn bool_setting(&mut self, ui: &mut Ui<'_>, key: &str, label: &str) {
        let mut value = self.product.settings[key].as_bool().unwrap_or(false);

        if switch_row(ui, label, hint_key(label), &mut value) {
            self.setting(key, json!(value));
        }
    }
}
