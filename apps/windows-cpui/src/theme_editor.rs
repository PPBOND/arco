use crate::{Conversation, assets, colors};
use cpui::Ui;
use serde_json::{Value, json};

impl Conversation {
    /// Removes a custom theme; the default takes its place only if it was the one in use.
    pub(crate) fn delete_custom_theme(&mut self, id: &str) {
        let mut themes = self.product.prefs["customThemes"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        themes.retain(|theme| theme["id"] != id);
        self.pref("customThemes", json!(themes));
        if self.product.prefs["themeId"] == id {
            self.pref("themeId", json!("default"));
        }
    }
    fn preview_theme(&mut self, theme: &Value) {
        let mut prefs = self.product.prefs.clone();
        let mut themes = prefs["customThemes"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        themes.retain(|t| t["id"] != theme["id"]);
        themes.push(theme.clone());
        prefs["customThemes"] = json!(themes);
        prefs["themeId"] = theme["id"].clone();
        prefs["theme"] = json!(self.product.theme_variant);
        self.product.theme_preview = Some(prefs);
    }
    pub(crate) fn edit_theme_named(&mut self, ui: &mut Ui<'_>, selected: &str, fresh: bool) {
        let custom = self.product.prefs["customThemes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|t| t["id"] == selected)
            .cloned();
        let mut theme = custom.unwrap_or_else(|| {
            let builtin = assets::product()["themes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|theme| theme["id"] == selected)
                .unwrap_or(&assets::product()["themes"][4]);
            let name = assets::text(
                &self.product.prefs,
                builtin["nameKey"].as_str().unwrap_or("theme.untitled"),
            );
            let copy_name =
                assets::text(&self.product.prefs, "theme.copyName").replace("{name}", &name);
            let mut theme = json!({
                "id": format!("custom-{}", uuid::Uuid::new_v4().simple()),
                "name": copy_name, "appearance": "both", "light": {}, "dark": {},
                "overrides": {"light": {}, "dark": {}}
            });
            for mode in ["light", "dark"] {
                for (role, color) in builtin[mode].as_object().unwrap() {
                    if matches!(role.as_str(), "bgHex" | "secondaryLabel" | "iconMuted") {
                        continue;
                    }
                    let target = if colors::SEEDS.contains(&role.as_str()) {
                        &mut theme[mode]
                    } else {
                        &mut theme["overrides"][mode]
                    };
                    target[role] = json!(colors::string(assets::color(color)));
                }
            }
            theme
        });
        if fresh {
            theme["id"] = json!(format!("custom-{}", uuid::Uuid::new_v4().simple()));
            theme["name"] = json!(assets::text(&self.product.prefs, "theme.untitled"));
            for (mode, other) in [("light", "dark"), ("dark", "light")] {
                if !theme[mode].is_object() {
                    theme[mode] = theme[other].clone();
                }
            }
        }
        self.product.theme_variant = match theme["appearance"].as_str() {
            Some(single @ ("light" | "dark")) => single,
            _ if ui.theme().is_dark() => "dark",
            _ => "light",
        }
        .into();
        self.preview_theme(&theme);
        self.product.theme_edit = Some(theme);
        ui.open_dialog("theme-editor");
    }
    pub(crate) fn theme_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some(mut theme) = self.product.theme_edit.take() else {
            return;
        };
        if !ui.is_dialog_open("theme-editor") {
            self.product.theme_preview = None;
            return;
        }
        let (mut changed, mut save, mut cancel, mut delete) = (false, false, false, false);
        ui.dialog("theme-editor")
            .title(assets::text(&self.product.prefs, "theme.editor.title"))
            .children(|ui| {
                fn field(ui: &mut Ui<'_>, key: &'static str) {
                    ui.text(assets::t(key))
                        .text_size(14.)
                        .line_height(20)
                        .font_medium();
                }
                if let Value::String(name) = &mut theme["name"] {
                    ui.column().w_fill().gap(6).children(|ui| {
                        field(ui, "theme.editor.name");
                        ui.text_input(name)
                            .w_fill()
                            .aria_label(assets::text(&self.product.prefs, "theme.editor.name"));
                    });
                }
                let mut appearance = theme["appearance"].as_str().unwrap_or("both").to_owned();
                ui.row().w_fill().gap(12).children(|ui| {
                    ui.column().w_fill().gap(6).children(|ui| {
                        field(ui, "theme.editor.appearance");
                        if ui
                            .select(
                                &mut appearance,
                                &[
                                    ("both".to_owned(), assets::t("theme.editor.both")),
                                    ("light".to_owned(), assets::t("theme.lightOnly")),
                                    ("dark".to_owned(), assets::t("theme.darkOnly")),
                                ],
                            )
                            .w_fill()
                            .aria_label(assets::t("theme.editor.appearance"))
                            .changed()
                        {
                            if appearance != "both" {
                                self.product.theme_variant.clone_from(&appearance);
                            }
                            theme["appearance"] = json!(appearance);
                            changed = true;
                        }
                    });
                    ui.column().w_fill().gap(6).children(|ui| {
                        field(ui, "theme.editor.variant");
                        if ui
                            .select(
                                &mut self.product.theme_variant,
                                &[
                                    ("light".to_owned(), assets::t("settings.themeLight")),
                                    ("dark".to_owned(), assets::t("settings.themeDark")),
                                ],
                            )
                            .w_fill()
                            .disabled(appearance != "both")
                            .aria_label(assets::t("theme.editor.variant"))
                            .changed()
                        {
                            changed = true;
                        }
                    });
                });
                field(ui, "theme.editor.colors");
                let mode = self.product.theme_variant.clone();
                if !theme[&mode].is_object() {
                    theme[&mode] = theme[if mode == "dark" { "light" } else { "dark" }].clone();
                }
                for role in colors::SEEDS {
                    ui.row().w_fill().gap(16).items_center().children(|ui| {
                        ui.text(assets::text(
                            &self.product.prefs,
                            &format!("theme.role.{role}"),
                        ))
                        .muted()
                        .w_fill();
                        let mut color = theme[&mode][role]
                            .as_str()
                            .and_then(colors::css)
                            .unwrap_or(cpui::Color::hex(0));
                        if ui.color_picker(&mut color).changed() {
                            theme[&mode][role] = json!(colors::string(color));
                            if let Some(overrides) = theme["overrides"][&mode].as_object_mut() {
                                overrides.remove(role);
                                for dependency in assets::product()["seedDependents"][role]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                {
                                    if let Some(key) = dependency.as_str() {
                                        overrides.remove(key);
                                    }
                                }
                            }
                            changed = true;
                        }
                    });
                }
                ui.row()
                    .w_fill()
                    .gap(8)
                    .pt(4)
                    .items_center()
                    .children(|ui| {
                        if ui
                            .button(assets::text(&self.product.prefs, "theme.export"))
                            .ghost()
                            .clicked()
                        {
                            let mut export = theme.clone();
                            export["version"] = json!(1);
                            ui.copy_text(serde_json::to_string_pretty(&export).unwrap_or_default());
                        }
                        if ui
                            .button(assets::text(&self.product.prefs, "theme.delete"))
                            .ghost()
                            .clicked()
                        {
                            ui.open_dialog("delete-theme");
                        }
                        ui.spacer();
                        cancel = ui
                            .button(assets::text(&self.product.prefs, "common.cancel"))
                            .ghost()
                            .clicked();
                        save = ui
                            .button(assets::text(&self.product.prefs, "common.save"))
                            .primary()
                            .clicked();
                    });
            });
        let confirm = ui
            .alert_dialog(
                "delete-theme",
                assets::text(&self.product.prefs, "theme.delete"),
            )
            .confirm(assets::text(&self.product.prefs, "theme.delete"))
            .danger();
        delete |= confirm.confirmed();
        if delete {
            self.delete_custom_theme(theme["id"].as_str().unwrap_or_default());
        } else if save {
            let mut themes = self.product.prefs["customThemes"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            themes.retain(|t| t["id"] != theme["id"]);
            themes.push(theme.clone());
            self.pref("customThemes", json!(themes));
            self.pref("themeId", theme["id"].clone());
        }
        if save || cancel || delete {
            self.product.theme_preview = None;
            ui.close_dialog("theme-editor");
        } else {
            if changed {
                self.preview_theme(&theme);
                ui.request_repaint();
            }
            self.product.theme_edit = Some(theme);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn single_appearance_themes_take_their_own_mode_and_keep_the_saved_choice() {
        let mut prefs = json!({"theme":"dark","themeId":"custom-a","customThemes":[
            {"id":"custom-a","appearance":"light"},{"id":"custom-b","appearance":"both"}]});
        assert_eq!(assets::appearance(&prefs), cpui::Appearance::Light);
        prefs["themeId"] = json!("custom-b");
        assert_eq!(assets::appearance(&prefs), cpui::Appearance::Dark);
        prefs["themeId"] = json!("default");
        prefs["theme"] = json!("system");
        assert_eq!(assets::appearance(&prefs), cpui::Appearance::System);
    }
    #[test]
    fn deleting_a_theme_not_in_use_keeps_the_one_in_use() {
        let mut app = Conversation::default();
        app.product.prefs =
            json!({"themeId":"custom-a","customThemes":[{"id":"custom-a"},{"id":"custom-b"}]});
        app.delete_custom_theme("custom-b");
        assert_eq!(app.product.prefs["themeId"], "custom-a");
        assert_eq!(
            app.product.prefs["customThemes"],
            json!([{"id":"custom-a"}])
        );
        app.delete_custom_theme("custom-new");
        assert_eq!(app.product.prefs["themeId"], "custom-a");
        app.delete_custom_theme("custom-a");
        assert_eq!(app.product.prefs["themeId"], "default");
    }
}
