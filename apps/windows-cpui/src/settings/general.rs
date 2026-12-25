use super::*;

impl Conversation {
    pub(super) fn general_settings(&mut self, ui: &mut Ui<'_>) {
        group(ui, |ui| {
            self.select_pref(
                ui,
                "language",
                "settings.language",
                "system",
                &[
                    ("system", "settings.languageSystem"),
                    ("zh", "简体中文"),
                    ("zh-Hant", "繁體中文"),
                    ("en", "English"),
                    ("ja", "日本語"),
                    ("ko", "한국어"),
                    ("es", "Español"),
                    ("de", "Deutsch"),
                    ("fr", "Français"),
                ],
            );
            row_divider(ui);

            self.editor_preference(ui);
            row_divider(ui);
            self.idle_release_setting(ui);
        });
        #[cfg(windows)]
        group(ui, |ui| {
            let available = self.link_ui.available != Some(false);
            if available {
                self.select_pref(
                    ui,
                    "openLinksIn",
                    "links.mode",
                    "browser",
                    &[
                        ("browser", "links.system"),
                        ("session", "links.internal"),
                        ("ask", "links.ask"),
                    ],
                );
            }
            if self.product.prefs["openLinksIn"] != "ask" {
                if available {
                    row_divider(ui);
                }
                let mut confirm = self.product.prefs["confirmLinks"] != false;
                if switch_row(ui, "links.confirm", None, &mut confirm) {
                    self.pref("confirmLinks", json!(confirm));
                }
            }
            if ["linkSites", "knownLinkSites"].iter().any(|key| {
                self.product.prefs[*key]
                    .as_object()
                    .is_some_and(|m| !m.is_empty())
            }) {
                row_divider(ui);
                row(ui, "links.sites", None, |ui| {
                    if ui
                        .button(assets::t("links.clear"))
                        .small()
                        .outline()
                        .clicked()
                    {
                        self.apply_pref_patch(serde_json::Map::from_iter([
                            ("linkSites".into(), json!({})),
                            ("knownLinkSites".into(), json!({})),
                        ]));
                    }
                });
            }
        });
        sub_title(ui, assets::t("settings.background"), false);
        group(ui, |ui| {
            #[cfg(windows)]
            {
                // The host's desktop answers, which can be another computer.
                let known = self.product.host.autostart;
                if known.is_none() && self.full_access() && !self.pairing_busy("autostart") {
                    self.fetch("app.launchAtLogin", json!({}), "autostart");
                }
                let hint = Some(if self.remote_files() {
                    "settings.launchAtLoginThere"
                } else {
                    "settings.launchAtLoginHint"
                });
                if known != Some(None) && self.full_access() {
                    let mut enabled = known.flatten().unwrap_or_default();
                    let row = ui.column().w_fill().gap(0).disabled(known.is_none());
                    row.children(|ui| {
                        if switch_row(ui, "settings.launchAtLogin", hint, &mut enabled) {
                            let params = json!({"enabled": enabled});
                            self.product.host.autostart = Some(Some(enabled));
                            self.fetch("app.launchAtLogin", params, "autostart");
                        }
                    });
                    row_divider(ui);
                }
            }
            self.bool_setting(ui, "closeToTray", "settings.keepRunning");
        });
    }

    fn editor_preference(&mut self, ui: &mut Ui<'_>) {
        let editors = [
            ("auto", assets::t("settings.editor.auto")),
            ("code", assets::t("settings.editor.code")),
            ("cursor", assets::t("settings.editor.cursor")),
            ("zed", assets::t("settings.editor.zed")),
            ("system", assets::t("settings.editor.system")),
        ];
        let mut editor = self.product.settings["externalEditor"]
            .as_str()
            .unwrap_or("auto");
        let mut changed = false;
        row(
            ui,
            "settings.externalEditor",
            Some("settings.externalEditorHint"),
            |ui| {
                changed = ui
                    .select(&mut editor, &editors)
                    .small()
                    .w(CONTROL_WIDTH)
                    .aria_label(assets::t("settings.externalEditor"))
                    .changed();
            },
        );
        if changed {
            self.setting("externalEditor", json!(editor));
        }
    }

    fn idle_release_setting(&mut self, ui: &mut Ui<'_>) {
        let mut minutes = self.product.settings["idleReleaseMinutes"]
            .as_u64()
            .unwrap_or(30) as u32;
        row(
            ui,
            "settings.idleRelease",
            Some("settings.idleReleaseHint"),
            |ui| {
                let label = assets::t("settings.idleRelease");
                if number_control(ui, &mut minutes, 0..=1440, None, label) {
                    self.setting("idleReleaseMinutes", json!(minutes));
                }
            },
        );
    }

    pub(super) fn thread_settings(&mut self, ui: &mut Ui<'_>) {
        group(ui, |ui| {
            self.segmented_pref(
                ui,
                "runningSendMode",
                "settings.runningSend",
                "steer",
                &[("queue", "composer.queue"), ("steer", "composer.steer")],
            );
            row_divider(ui);
            self.bool_setting(ui, "childSessions", "settings.childSessions");
            self.child_limits(ui);
        });
        sub_title(ui, assets::t("settings.usageLimits"), false);
        self.composer_indicators(ui);
        sub_title(ui, assets::t("settings.sidebarHistory"), false);
        group(ui, |ui| {
            self.segmented_pref(
                ui,
                "sidebarOrder",
                "settings.sidebarOrder",
                "projects",
                &[
                    ("projects", "settings.sidebarOrder.projects"),
                    ("quickChats", "settings.sidebarOrder.quickChats"),
                ],
            );
            row_divider(ui);
            self.activity_window(ui);
            row_divider(ui);
            self.bool_pref(
                ui,
                "hideDisabledAgentHistory",
                "settings.hideDisabledHistory",
                true,
            );
        });
        sub_title(ui, assets::t("settings.permissions"), false);
        group(ui, |ui| {
            self.segmented_pref(
                ui,
                "bypassMemoryScope",
                "settings.bypassMemory",
                "project",
                &[
                    ("project", "settings.bypassMemory.project"),
                    ("global", "settings.bypassMemory.global"),
                ],
            );
        });
    }

    /// How far agents go with child sessions before the user has to step in. 0 sets no limit.
    fn child_limits(&mut self, ui: &mut Ui<'_>) {
        use arco_proto::rpc::ChildLimits;
        let saved = &self.product.settings["childLimits"];
        let saved: ChildLimits = serde_json::from_value(saved.clone()).unwrap_or_default();
        let mut limits = saved;
        for (label, hint, limit) in [
            (
                "settings.childWorking",
                "settings.childWorkingHint",
                &mut limits.working,
            ),
            (
                "settings.childWakes",
                "settings.childWakesHint",
                &mut limits.wakes,
            ),
            (
                "settings.childOpen",
                "settings.childOpenHint",
                &mut limits.open,
            ),
        ] {
            row_divider(ui);
            row(ui, label, Some(hint), |ui| {
                number_control(ui, limit, 0..=ChildLimits::MOST, None, assets::t(label));
            });
        }
        if limits != saved {
            self.setting("childLimits", json!(limits));
        }
    }

    fn composer_indicators(&mut self, ui: &mut Ui<'_>) {
        group(ui, |ui| {
            let mut mode = if self.product.prefs["composerShowLimits"] == false {
                "off"
            } else if self.product.prefs["usageDisplay"] == "used" {
                "used"
            } else {
                "remaining"
            };
            row(
                ui,
                "settings.composerShowLimits",
                Some("settings.composerShowLimitsHint"),
                |ui| {
                    if choice_strip(ui, |ui| {
                        ui.segmented(&mut mode)
                            .w_fill()
                            .inset(2.)
                            .aria_label(assets::t("settings.composerShowLimits"))
                            .children(|group| {
                                for (id, key) in [
                                    ("off", "settings.usageDisplay.off"),
                                    ("remaining", "settings.usageDisplay.remaining"),
                                    ("used", "settings.usageDisplay.used"),
                                ] {
                                    group.item(id, assets::t(key).trim_end_matches('%').trim_end());
                                }
                            })
                    }) {
                        // These keys represent one choice. Never send a transient
                        // state with the previous display mode enabled.
                        let mut patch = serde_json::Map::new();
                        patch.insert("composerShowLimits".into(), Value::Bool(mode != "off"));
                        if mode != "off" {
                            patch.insert("usageDisplay".into(), Value::String(mode.into()));
                        }
                        self.apply_pref_patch(patch);
                    }
                },
            );
            row_divider(ui);
            self.bool_pref(
                ui,
                "composerShowContext",
                "settings.composerShowContext",
                true,
            );
        });
    }

    pub(super) fn appearance_settings(&mut self, ui: &mut Ui<'_>) {
        group(ui, |ui| {
            self.appearance_mode(ui);
            #[cfg(windows)]
            {
                row_divider(ui);
                self.ssh_background_setting(ui);
            }
        });
        self.theme_gallery(ui);
        group(ui, |ui| {
            self.bool_pref(ui, "paperGrain", "settings.paperGrain", false);
        });
        self.reading_layout(ui);
        sub_title(ui, assets::t("settings.typographyCode"), false);
        group(ui, |ui| {
            #[cfg(windows)]
            {
                let mut picker = std::mem::take(&mut self.product.dialogs.font_picker);
                picker.poll(ui);
                for (key, label) in [
                    ("fontSans", "settings.interfaceFont"),
                    ("fontMono", "settings.codeFont"),
                ] {
                    row(ui, label, hint_key(label), |ui| {
                        ui.column().gap(4).items_end().children(|ui| {
                            if let Some(value) =
                                picker.control(ui, &self.product.prefs, key, key == "fontMono")
                            {
                                self.pref(key, json!(value));
                            }
                        });
                    });
                    row_divider(ui);
                }
                self.product.dialogs.font_picker = picker;
            }
            self.bool_pref(ui, "codeWrap", "settings.codeWrap", true);
        });
    }

    fn reading_layout(&mut self, ui: &mut Ui<'_>) {
        sub_title(ui, assets::t("settings.readingLayout"), false);
        group(ui, |ui| {
            self.segmented_pref(
                ui,
                "fontStyle",
                "settings.fontStyle",
                "sans",
                &[
                    ("sans", "settings.font.sans"),
                    ("serif", "settings.font.serif"),
                    ("mono", "settings.font.mono"),
                ],
            );
            row_divider(ui);
            self.font_size_control(ui);
            row_divider(ui);
            self.segmented_pref(
                ui,
                "chatWidth",
                "settings.chatWidth",
                if self.product.prefs["chatWidth"] == "full" {
                    "wide"
                } else {
                    "standard"
                },
                &[
                    ("standard", "settings.chatWidth.standard"),
                    ("wide", "settings.chatWidth.wide"),
                ],
            );
            row_divider(ui);
            self.ui_zoom_control(ui);
        });
    }

    #[cfg(windows)]
    pub(super) fn import_theme_file(&mut self, waker: cpui::Waker) {
        if self.theme_import.is_some() {
            return;
        }
        let (send, receive) = std::sync::mpsc::channel();
        match std::thread::Builder::new()
            .name("arco-theme-import".into())
            .spawn(move || {
                use std::io::Read;
                let selected = rfd::FileDialog::new()
                    .add_filter("Theme", &["json"])
                    .pick_file();
                let result = selected.map(|path| {
                    let mut text = String::new();
                    std::fs::File::open(path)
                        .map_err(|e| e.to_string())?
                        .take(256 * 1024 + 1)
                        .read_to_string(&mut text)
                        .map_err(|e| e.to_string())?;
                    crate::colors::import(&text)
                });
                if send.send(result).is_ok() {
                    waker.wake();
                }
            }) {
            Ok(_) => self.theme_import = Some(receive),
            Err(error) => self.report(error.to_string()),
        }
    }

    #[cfg(windows)]
    pub(crate) fn finish_theme_import(&mut self) {
        let Some(receiver) = &self.theme_import else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
        };
        self.theme_import = None;
        match result {
            Some(Ok(theme)) => {
                let id = theme["id"].clone();
                let mut themes = self.product.prefs["customThemes"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                themes.push(theme);
                self.pref("customThemes", json!(themes));
                self.pref("themeId", id);
            }
            Some(Err(error)) => self.report(error),
            None => {}
        }
    }

    #[cfg(windows)]
    pub(super) fn ssh_background_setting(&mut self, ui: &mut Ui<'_>) {
        let background = crate::appearance::ssh_background(&self.product.prefs);
        let mut color = cpui::Color::hex(background);
        // The picker shows the hex code and edits it in its panel, so no second field repeats it.
        row(ui, "ssh.background", None, |ui| {
            ui.row()
                .gap(8)
                .flex_wrap()
                .justify_end()
                .items_center()
                .children(|ui| {
                    if ui
                        .color_picker(&mut color)
                        .aria_label(assets::t("ssh.background"))
                        .changed()
                    {
                        self.pref("sshBackground", json!(crate::colors::string(color)));
                    }
                    if ui
                        .button(assets::t("ssh.followTheme"))
                        .small()
                        .outline()
                        .disabled(self.product.prefs["sshBackground"].is_null())
                        .clicked()
                    {
                        self.pref("sshBackground", Value::Null);
                    }
                });
        });
    }
}
