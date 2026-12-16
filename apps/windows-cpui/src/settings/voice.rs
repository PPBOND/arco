use super::*;
use crate::application::SettingsRequest;

impl Conversation {
    pub(super) fn voice_settings(&mut self, ui: &mut Ui<'_>) {
        #[cfg(windows)]
        if self.product.host.voice.is_null() {
            self.refresh_voice();
        }
        let mut voice = self.product.settings["voice"].clone();
        if !voice.is_object() {
            voice = json!({});
        }
        let before = voice.clone();
        let status = self.product.host.voice.clone();
        #[cfg(windows)]
        let installing = status["installing"] == true
            || self.product.pending.values().any(|p| {
                matches!(
                    p,
                    crate::application::Pending::Settings(SettingsRequest::VoiceModel { .. })
                )
            });
        #[cfg(not(windows))]
        let installing = status["installing"] == true;

        sub_title(ui, assets::t("voice.models"), true);
        group(ui, |ui| {
            self.voice_models(ui, &status, &mut voice, installing);
            self.voice_download_status(ui, &status, installing);
        });
        Self::recognition_preferences(ui, &status, &mut voice);
        self.voice_terms_editor(ui, &mut voice);
        self.voice_endpoints(ui, &mut voice);
        if voice != before {
            self.setting("voice", voice);
        }
    }

    fn voice_models(
        &mut self,
        ui: &mut Ui<'_>,
        status: &Value,
        voice: &mut Value,
        installing: bool,
    ) {
        if status["mode"] == "endpoint" {
            row_with(
                ui,
                |ui| {
                    ui.text(assets::t("voice.endpointActive"))
                        .muted()
                        .line_height(20)
                        .w_fill();
                },
                None,
                |_| {},
            );
            row_divider(ui);
        }
        let models = status["models"].as_array().map_or(&[][..], Vec::as_slice);
        for (index, model) in models.iter().enumerate() {
            if index > 0 {
                row_divider(ui);
            }
            self.model_row(ui, model, voice, installing, status["supported"] == true);
        }
    }
    fn model_row(
        &mut self,
        ui: &mut Ui<'_>,
        model: &Value,
        voice: &mut Value,
        installing: bool,
        supported: bool,
    ) {
        let id = model["id"].as_str().unwrap_or("");
        let installed = model["installed"] == true;
        let active = model["active"] == true;
        let name = caption(&format!("voice.model.{id}"));
        let name = if name.starts_with("voice.model.") {
            model["name"].as_str().unwrap_or("").to_owned()
        } else {
            name
        };
        let hint = Self::model_hint(model, id, installed);
        ui.key(id, |ui| {
            row_layout(
                ui,
                false,
                Some("mic"),
                |ui| {
                    ui.row()
                        .w_fill()
                        .gap(8)
                        .flex_wrap()
                        .items_center()
                        .children(|ui| {
                            ui.text(&name)
                                .font_medium()
                                .line_height(20)
                                .truncate()
                                .tooltip(&name);
                            let badge = caption(if active && installed {
                                "voice.active"
                            } else if installed {
                                "voice.installed"
                            } else {
                                "voice.notInstalled"
                            });
                            let badge = ui.badge(badge);
                            if active && installed {
                                badge.success();
                            }
                        });
                },
                Some(&hint),
                |ui| {
                    self.model_actions(ui, voice, model, installing, supported);
                },
            );
        });
    }
    fn model_hint(model: &Value, id: &str, installed: bool) -> String {
        let description = caption(&format!("voice.model.{id}.desc"));
        let description = if description.starts_with("voice.model.") {
            model["description"].as_str().unwrap_or("").to_owned()
        } else {
            description
        };
        let bytes = model[if installed {
            "installedBytes"
        } else {
            "downloadBytes"
        }]
        .as_u64()
        .unwrap_or(0);
        let size = format!("{} MB", ((bytes + 524288) / 1048576).max(1));
        let size = caption(if installed {
            "voice.diskUsage"
        } else {
            "voice.downloadSize"
        })
        .replace("{size}", &size);
        format!("{description} · {size}")
    }
    fn model_actions(
        &mut self,
        ui: &mut Ui<'_>,
        voice: &mut Value,
        model: &Value,
        installing: bool,
        supported: bool,
    ) {
        let id = model["id"].as_str().unwrap_or("");
        let installed = model["installed"] == true;
        let active = model["active"] == true;
        ui.row().gap(8).items_center().children(|ui| {
            if installed {
                if !active
                    && ui
                        .button(assets::t("voice.use"))
                        .outline()
                        .small()
                        .disabled(installing)
                        .clicked()
                {
                    voice["modelId"] = model["id"].clone();
                }
                #[cfg(windows)]
                if ui
                    .row()
                    .disabled(installing)
                    .children(|ui| danger_outline(ui, assets::t("voice.uninstall")))
                {
                    self.voice_model(id, false);
                }
            } else {
                #[cfg(windows)]
                if ui
                    .button(assets::t("voice.download"))
                    .outline()
                    .small()
                    .disabled(installing || !supported)
                    .clicked()
                {
                    self.voice_model(id, true);
                }
            }
        });
    }
    fn voice_download_status(&self, ui: &mut Ui<'_>, status: &Value, installing: bool) {
        #[cfg(windows)]
        if installing {
            let progress = &self.voice.progress;
            let done = progress["downloadedBytes"].as_u64().unwrap_or(0);
            let total = progress["totalBytes"].as_u64().unwrap_or(0);
            row_divider(ui);
            ui.column().w_fill().px(16).py(12).gap(6).children(|ui| {
                if total > 0 {
                    ui.progress((done as f64 / total as f64).clamp(0., 1.))
                        .w_fill();
                }
                ui.text(format!(
                    "{} · {} / {} MB",
                    assets::t("voice.installing"),
                    done / 1048576,
                    total / 1048576
                ))
                .text_size(12.)
                .muted()
                .w_fill();
            });
        }
        #[cfg(windows)]
        let progress_error = self.voice.progress["error"].as_str().map(str::to_owned);
        #[cfg(not(windows))]
        let progress_error: Option<String> = None;
        let danger = assets::color(&assets::current_palette()["errorForeground"]);
        for error in [status["error"].as_str().map(str::to_owned), progress_error]
            .into_iter()
            .flatten()
        {
            row_divider(ui);
            ui.column().w_fill().px(16).py(10).children(|ui| {
                ui.text(error)
                    .text_size(12.)
                    .line_height(16)
                    .text_color(danger)
                    .w_fill()
                    .selectable();
            });
        }
    }
    fn recognition_preferences(ui: &mut Ui<'_>, status: &Value, voice: &mut Value) {
        sub_title(ui, assets::t("voice.recognition"), false);
        group(ui, |ui| {
            if status["languageHint"] == true {
                let mut language = voice["language"].as_str().unwrap_or("").to_owned();
                let languages = [
                    ("".to_owned(), assets::t("voice.languageAuto").to_owned()),
                    ("zh".into(), "中文".into()),
                    ("en".into(), "English".into()),
                    ("ja".into(), "日本語".into()),
                    ("ko".into(), "한국어".into()),
                    ("yue".into(), "粵語".into()),
                ];
                row(ui, "voice.language", None, |ui| {
                    if ui
                        .select(&mut language, &languages)
                        .small()
                        .w(CONTROL_WIDTH)
                        .aria_label(assets::t("voice.language"))
                        .changed()
                    {
                        voice["language"] = voice_optional(&language, false).unwrap();
                    }
                });
                row_divider(ui);
            }
            for (index, (key, label, default)) in [
                ("developerTerms", "voice.developerTerms", true),
                ("removeFillers", "voice.removeFillers", false),
            ]
            .into_iter()
            .enumerate()
            {
                if index > 0 {
                    row_divider(ui);
                }
                let mut value = voice[key].as_bool().unwrap_or(default);
                if switch_row(ui, label, hint_key(label), &mut value) {
                    voice[key] = json!(value);
                }
            }
        });
    }
    fn voice_terms_editor(&mut self, ui: &mut Ui<'_>, voice: &mut Value) {
        sub_title(ui, assets::t("voice.terms"), false);
        group(ui, |ui| {
            let hint = assets::t("voice.termsHint");
            field(ui, None, Some(hint), |ui| {
                let terms = self
                    .product
                    .dialogs
                    .fields
                    .entry("voice:terms".into())
                    .or_insert_with(|| {
                        voice["terms"]
                            .as_array()
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                            .unwrap_or_default()
                    });
                let response = ui
                    .text_input(terms)
                    .multiline(5)
                    .max_rows(8)
                    .w_fill()
                    .placeholder("Tailscale\n克劳德 = Claude")
                    .aria_label(assets::t("voice.terms"))
                    .response();
                if response.lost_focus() {
                    match voice_terms(terms) {
                        Ok(terms) => voice["terms"] = json!(terms),
                        Err(error) => self.report(error),
                    }
                }
            });
        });
    }
    fn voice_endpoints(&mut self, ui: &mut Ui<'_>, voice: &mut Value) {
        for (heading, fields) in [
            (
                "voice.cleanup",
                [
                    ("cleanupUrl", "voice.cleanupUrl", false),
                    ("cleanupModel", "voice.modelName", false),
                    ("cleanupInstructions", "voice.cleanupInstructions", true),
                ]
                .as_slice(),
            ),
            (
                "voice.endpointSection",
                [
                    ("endpointUrl", "voice.endpointUrl", false),
                    ("endpointModel", "voice.modelName", false),
                ]
                .as_slice(),
            ),
        ] {
            sub_title(ui, &caption(heading), false);
            group(ui, |ui| {
                for (index, (key, label, multiline)) in fields.iter().copied().enumerate() {
                    if index > 0 {
                        row_divider(ui);
                    }
                    self.endpoint_field(ui, voice, key, label, multiline);
                }
            });
        }
    }
    fn endpoint_field(
        &mut self,
        ui: &mut Ui<'_>,
        voice: &mut Value,
        key: &str,
        label: &str,
        multiline: bool,
    ) {
        let name = caption(label);
        let hint_key = format!("voice.{key}Hint");
        let hint = caption(&hint_key);
        let hint = (hint != hint_key).then_some(hint);
        let placeholder = match key {
            "cleanupUrl" => "http://127.0.0.1:11434/v1/chat/completions".to_owned(),
            "cleanupModel" => "qwen2.5:3b".to_owned(),
            "cleanupInstructions" => assets::t("voice.cleanupInstructionsPlaceholder").to_owned(),
            "endpointUrl" => "http://127.0.0.1:8080/v1/audio/transcriptions".to_owned(),
            _ => "whisper-1".to_owned(),
        };
        field(ui, Some(&name), hint.as_deref(), |ui| {
            let text = self
                .product
                .dialogs
                .fields
                .entry(format!("voice:{key}"))
                .or_insert_with(|| voice[key].as_str().unwrap_or("").into());
            let input = ui
                .text_input(text)
                .w_fill()
                .placeholder(&placeholder)
                .aria_label(&name);
            let input = if multiline {
                input.multiline(2).max_rows(8)
            } else {
                input
            };
            let response = input.response();
            if response.submitted() || response.lost_focus() {
                match voice_optional(text, key.ends_with("Url")) {
                    Ok(value) => voice[key] = value,
                    Err(error) => self.report(error),
                }
            }
        });
    }
}
