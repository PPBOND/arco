use super::*;

struct MeterLayout {
    width: f32,
    compact: bool,
    resets: bool,
}

impl Conversation {
    pub(crate) fn discover_codex_profiles(&mut self, ui: &Ui<'_>, picked: Option<PathBuf>) {
        if self
            .product
            .host
            .app_info
            .as_ref()
            .is_some_and(|info| info.remote_client)
        {
            return;
        }
        let state = &mut self.product.codex_profiles;
        if picked.is_some() || (state.loading.is_none() && state.choices.is_none()) {
            state.scan(ui, &self.product.settings, picked);
        }
        if let Some(rx) = &state.loading {
            match rx.try_recv() {
                Ok((choices, invalid)) => {
                    state.choices = Some(choices);
                    state.loading = None;
                    if invalid {
                        self.status = format!("CODEX_HOME · {}", assets::t("composer.unavailable"));
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    state.choices = Some(Vec::new());
                    state.loading = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    pub(crate) fn available_codex_profiles(&self) -> impl Iterator<Item = &ProfileChoice> {
        self.product
            .codex_profiles
            .choices
            .iter()
            .flatten()
            .filter(|choice| {
                !self
                    .product
                    .host
                    .app_info
                    .as_ref()
                    .is_some_and(|info| info.remote_client)
                    && self.product.settings["agents"][&choice.id].is_null()
                    && !self.product.agents.iter().any(|a| a.id == choice.id)
            })
    }

    pub(super) fn codex_profile_picker(&mut self, ui: &mut Ui<'_>) {
        let picked = ui
            .file_dialog_result(PICK_CODEX_HOME)
            .and_then(|paths| paths.first().cloned());
        self.discover_codex_profiles(ui, picked);
        let mut add = None;
        let state = &self.product.codex_profiles;
        row_divider(ui);
        ui.column().w_fill().px(16).py(10).gap(8).children(|ui| {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text(format!("Codex · {}", assets::t("settings.dataDir")))
                    .text_size(13.)
                    .font_medium()
                    .w_fill()
                    .truncate();
                if ui
                    .button(assets::t("composer.addFolder"))
                    .outline()
                    .small()
                    .disabled(state.loading.is_some())
                    .clicked()
                {
                    ui.show_file_dialog(PICK_CODEX_HOME, cpui::FileDialog::open_folder());
                }
            });
            for choice in self.available_codex_profiles() {
                ui.key(&choice.id, |ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        assets::project_folder(ui, 18.);
                        ui.column().w_fill().gap(2).children(|ui| {
                            ui.text(&choice.name)
                                .text_size(13.)
                                .font_medium()
                                .truncate()
                                .w_fill();
                            let path = choice.home.to_string_lossy();
                            ui.text(&path)
                                .text_size(12.)
                                .muted()
                                .truncate()
                                .w_fill()
                                .tooltip(&path);
                        });
                        if ui
                            .button(assets::t("composer.add"))
                            .outline()
                            .small()
                            .aria_label(format!("{} {}", assets::t("composer.add"), choice.name))
                            .clicked()
                        {
                            add = Some((choice.id.clone(), choice.home.clone()));
                        }
                    });
                });
            }
        });
        if let Some((id, home)) = add {
            self.save_agent_config(&id, json!({"enabled":true,"env":{"CODEX_HOME":home}}));
        }
    }

    pub(in crate::settings) fn save_agent_config(&mut self, id: &str, patch: Value) {
        let mut current = self.product.settings["agents"][id]
            .as_object()
            .cloned()
            .unwrap_or_default();
        let mut wire_patch = patch.clone();
        if let Some(environment) = wire_patch.get_mut("env").and_then(Value::as_object_mut) {
            for key in current
                .get("env")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .map(|(key, _)| key)
            {
                environment.entry(key.clone()).or_insert(Value::Null);
            }
        }
        for (key, value) in patch.as_object().into_iter().flatten() {
            current.insert(key.clone(), value.clone());
        }
        self.product.settings["agents"][id] = Value::Object(current);
        self.product.sidebar.dirty = true;
        self.restore_new_target();
        *self.product.revisions.entry("settings").or_default() += 1;
        self.fetch(
            "settings.update",
            json!({"patch":{"agents":{(id):wire_patch}}}),
            "settings-write",
        );
    }

    pub(super) fn agent_rate_limits(&self, ui: &mut Ui<'_>, agent: &arco_proto::AgentInfo) {
        if !agent.installed || agent.rate_limits.is_empty() {
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(i64::MAX as u128) as i64;
        let used = self.product.prefs["usageDisplay"] == "used";
        let palette = assets::current_palette();
        // The reset column is kept only when a limit has a reset time, so the bars stay aligned.
        let resets = agent
            .rate_limits
            .iter()
            .any(|limit| limit.resets_at.is_some());
        let width = content_width(ui, 34.);
        let compact = width < (if resets { 470. } else { 350. }) * ui.theme().text_scale;
        let layout = MeterLayout {
            width,
            compact,
            resets,
        };
        ui.column()
            .w_fill()
            .gap(if compact { 9. } else { 7. })
            .children(|ui| {
                for (index, limit) in agent.rate_limits.iter().enumerate() {
                    ui.key(index, |ui| {
                        let color = if limit.used_percent >= 100. {
                            assets::color(&palette["errorForeground"])
                        } else if limit.used_percent >= 80. {
                            assets::color(&palette["warningForeground"])
                        } else {
                            ui.theme().accent
                        };
                        Self::rate_meter(ui, limit, color, used, now, &layout);
                    });
                }
                Self::rate_source(ui, agent, now);
            });
        if let Some(ms) = next_limit_change(
            agent
                .rate_limits_updated_at
                .map(|at| now.saturating_sub(at)),
            agent
                .rate_limits
                .iter()
                .filter_map(|r| r.resets_at.map(|at| at.saturating_sub(now))),
        ) {
            ui.request_repaint_after(std::time::Duration::from_millis(ms));
        }
    }

    fn rate_meter(
        ui: &mut Ui<'_>,
        limit: &arco_proto::RateLimit,
        color: cpui::Color,
        used: bool,
        now: i64,
        layout: &MeterLayout,
    ) {
        let MeterLayout {
            width,
            compact,
            resets,
        } = *layout;
        let percent = limit_percent(limit.used_percent, used);
        let meter = |ui: &mut Ui<'_>| {
            let mut theme = ui.theme();
            theme.accent = color;
            ui.with_theme(theme, |ui| {
                ui.progress(percent as f64 / 100.).w_fill();
            });
        };
        let value = Self::usage_label(used, percent);
        let reset = limit_reset(limit.resets_at, now);
        ui.row().w_fill().gap(10).items_center().children(|ui| {
            let title = ui
                .text(&limit.label)
                .text_sm()
                .truncate()
                .tooltip(&limit.label);
            if compact {
                title.w_fill();
            } else {
                title.w((width * 0.28).min(188.));
                meter(ui);
            }
            ui.text(&value)
                .text_sm()
                .tabular_nums(true)
                .text_align(cpui::Align::End)
                .when(!compact, |v| v.w(94))
                .when(limit.used_percent >= 80., |v| v.text_color(color));
            if resets && !compact {
                ui.text(&reset)
                    .text_sm()
                    .muted()
                    .w(112)
                    .truncate()
                    .text_align(cpui::Align::End)
                    .tooltip(&reset);
            }
        });
        Self::rate_details(ui, limit, compact, &reset, meter);
    }
    fn usage_label(used: bool, percent: u32) -> String {
        assets::t(if used {
            "usage.used"
        } else {
            "usage.remaining"
        })
        .replace("{n}", &percent.to_string())
    }
    fn rate_details(
        ui: &mut Ui<'_>,
        limit: &arco_proto::RateLimit,
        compact: bool,
        reset: &str,
        meter: impl FnOnce(&mut Ui<'_>),
    ) {
        if compact {
            meter(ui);
            if !reset.is_empty() {
                ui.text(reset).text_sm().muted().w_fill();
            }
        }
        if let Some(detail) = &limit.detail {
            ui.text(detail).text_sm().muted().w_fill();
        }
    }
    fn rate_source(ui: &mut Ui<'_>, agent: &arco_proto::AgentInfo, now: i64) {
        let mut metadata = Vec::new();
        if agent.rate_limits_external
            && let Some(source) = &agent.rate_limits_source
        {
            metadata.push(source.clone());
        }
        if let Some(updated) = agent.rate_limits_updated_at {
            let age = now.saturating_sub(updated);
            metadata.push(if age < 60_000 {
                assets::t("usage.updatedNow").into()
            } else {
                assets::t("usage.updated").replace("{time}", &limit_span(age))
            });
        }
        if !agent.rate_limits_external
            && let Some(provider) = &agent.auth.provider
        {
            metadata.push(assets::t("usage.viaLocal").replace("{provider}", provider));
        }
        if !metadata.is_empty() {
            ui.text(metadata.join(" · ")).text_sm().muted().w_fill();
        }
    }
}
