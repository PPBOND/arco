use super::*;

impl Conversation {
    pub(super) fn agent_card(
        &mut self,
        ui: &mut Ui<'_>,
        agent: &arco_proto::AgentInfo,
        read_only: bool,
    ) {
        ui.key(&agent.id, |ui| {
            group(ui, |ui| {
                let mut enabled = self.product.settings["agents"][&agent.id]["enabled"]
                    .as_bool()
                    .unwrap_or(true);
                self.agent_header(ui, agent, read_only, &mut enabled);
                if agent.id == "codex" && !read_only {
                    self.codex_profile_picker(ui);
                }
                if agent.installed && !agent.rate_limits.is_empty() {
                    row_divider(ui);
                    ui.column().w_fill().px(16).py(12).children(|ui| {
                        self.agent_rate_limits(ui, agent);
                    });
                }
                self.sign_in_options(ui, agent, read_only);
                if agent.id == "codex" || is_codex_profile(&agent.id) {
                    row_divider(ui);
                    self.codex_manager.panel(
                        ui,
                        agent,
                        read_only || !enabled,
                        assets::language(&self.product.prefs).starts_with("zh"),
                    );
                }
                self.launch_settings(ui, agent, enabled, read_only);
            });
        });
    }

    fn agent_header(
        &mut self,
        ui: &mut Ui<'_>,
        agent: &arco_proto::AgentInfo,
        read_only: bool,
        enabled: &mut bool,
    ) {
        // Header: icon, name with version and sign-in state, details, and the switch.
        ui.row()
            .w_fill()
            .px(16)
            .py(12)
            .gap(12)
            .items_center()
            .children(|ui| {
                let icon = assets::icon_color_at(ui, &agent.id, true, ui.theme().foreground, 28.);
                ui.image(&icon).size(28, 28);
                ui.column().w_fill().gap(2).children(|ui| {
                    Self::agent_identity(ui, agent);
                    Self::agent_details(ui, agent);
                });
                ui.row().disabled(read_only).children(|ui| {
                    if toggle(ui, enabled, &agent.name) {
                        self.save_agent_config(&agent.id, json!({"enabled":*enabled}));
                    }
                });
            });
    }
    fn agent_identity(ui: &mut Ui<'_>, agent: &arco_proto::AgentInfo) {
        let status = if !agent.installed {
            assets::t("settings.notInstalled")
        } else {
            match agent.auth.state {
                arco_proto::AuthState::Ok => agent
                    .auth
                    .account
                    .as_deref()
                    .unwrap_or_else(|| assets::t("settings.authOk")),
                arco_proto::AuthState::Required => assets::t("settings.authRequired"),
                _ => "",
            }
        };
        ui.row()
            .w_fill()
            .gap(8)
            .flex_wrap()
            .items_center()
            .children(|ui| {
                ui.text(&agent.name)
                    .font_semibold()
                    .text_size(15.)
                    .line_height(20)
                    .truncate()
                    .tooltip(&agent.name);
                if let Some(version) = &agent.version {
                    ui.text(version)
                        .text_size(12.)
                        .muted()
                        .tabular_nums(true)
                        .truncate()
                        .tooltip(version);
                }
                Self::auth_badge(ui, agent, status);
            });
    }
    fn auth_badge(ui: &mut Ui<'_>, agent: &arco_proto::AgentInfo, status: &str) {
        if status.is_empty() {
            return;
        }
        let badge_width = ui
            .font_system()
            .measure(cpui::Font::ui(ui.theme().font_size_sm), status)
            .ceil()
            + 16.;
        if badge_width
            > content_width(
                ui,
                if ui.window_size().0 < 640. {
                    124.
                } else {
                    120.
                },
            )
        {
            ui.text(status).text_sm().muted().truncate().tooltip(status);
        } else {
            let badge = ui.badge(status);
            match (agent.installed, agent.auth.state) {
                (true, arco_proto::AuthState::Ok) => {
                    badge.success();
                }
                (true, arco_proto::AuthState::Required) => {
                    badge.warning();
                }
                _ => {}
            }
        }
    }
    fn agent_details(ui: &mut Ui<'_>, agent: &arco_proto::AgentInfo) {
        if let Some(provider) = &agent.auth.provider {
            let mut details = vec![assets::t("settings.routing").replace("{provider}", provider)];
            if let Some(endpoint) = &agent.auth.endpoint {
                details.push(endpoint.clone());
            }
            if let Some(account) = &agent.auth.account {
                details.push(assets::t("settings.localSignIn").replace("{account}", account));
            }
            ui.text(details.join(" · "))
                .text_size(12.)
                .muted()
                .w_fill()
                .selectable();
        }
        if let Some(path) = &agent.path
            && agent.id != "codex"
            && !is_codex_profile(&agent.id)
        {
            ui.text(path)
                .text_size(11.)
                .mono()
                .muted()
                .truncate()
                .w_fill()
                .tooltip(path);
        }
        if let Some(error) = &agent.error {
            let danger = assets::color(&assets::current_palette()["errorForeground"]);
            ui.text(error)
                .text_size(12.)
                .text_color(danger)
                .w_fill()
                .selectable();
        }
    }
    fn sign_in_options(&mut self, ui: &mut Ui<'_>, agent: &arco_proto::AgentInfo, read_only: bool) {
        if agent.installed
            && agent.auth.state != arco_proto::AuthState::Ok
            && (agent.auth.state == arco_proto::AuthState::Required
                || !agent.auth.methods.is_empty())
        {
            row_divider(ui);
            ui.column().w_fill().px(16).py(10).gap(8).children(|ui| {
                ui.text(
                    assets::t(if agent.auth.state == arco_proto::AuthState::Required {
                        "composer.signInHint"
                    } else {
                        "settings.signInOptional"
                    })
                    .replace("{agent}", &agent.name),
                )
                .text_size(12.)
                .muted()
                .w_fill();
                ui.row().w_fill().gap(8).flex_wrap().children(|ui| {
                    for (index, method) in agent.auth.methods.iter().enumerate() {
                        let button = ui.button(&method.name).small().disabled(read_only);
                        let button = if index == 0 {
                            button.primary()
                        } else {
                            button.outline()
                        };
                        if button.clicked() {
                            self.action(
                                "agents.authenticate",
                                json!({"agentId":agent.id,"methodId":method.id}),
                            );
                        }
                    }
                });
            });
        }
    }
    fn launch_settings(
        &mut self,
        ui: &mut Ui<'_>,
        agent: &arco_proto::AgentInfo,
        enabled: bool,
        read_only: bool,
    ) {
        row_divider(ui);
        let title = format!(
            "{} · {} · {}",
            assets::t("settings.binaryOverride"),
            assets::t("settings.extraArgs"),
            assets::t("settings.env")
        );
        ui.column().w_fill().px(8).py(4).children(|ui| {
            let mut theme = ui.theme();
            theme.font_size = 12.;
            theme.font_size_sm = 12.;
            ui.with_theme(theme, |ui| {
                ui.collapsible(title).children(|ui| {
                    ui.with_theme(control_theme(ui), |ui| {
                        self.agent_overrides(ui, agent, enabled, read_only);
                    });
                });
            });
        });
    }

    pub(super) fn agent_overrides(
        &mut self,
        ui: &mut Ui<'_>,
        agent: &arco_proto::AgentInfo,
        enabled: bool,
        read_only: bool,
    ) {
        let config = &self.product.settings["agents"][&agent.id];
        let prefix = format!("agent:{}:", agent.id);
        let mut binary = self
            .product
            .dialogs
            .fields
            .remove(&format!("{prefix}binary"))
            .unwrap_or_else(|| config["binaryPath"].as_str().unwrap_or("").into());
        let mut extra = self
            .product
            .dialogs
            .fields
            .remove(&format!("{prefix}args"))
            .unwrap_or_else(|| {
                config["extraArgs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            });
        let mut env = self
            .product
            .dialogs
            .fields
            .remove(&format!("{prefix}env"))
            .unwrap_or_else(|| Self::editable_environment(config, &agent.id));
        let mut save = false;
        ui.column()
            .w_fill()
            .px(8)
            .py(8)
            .gap(12)
            .disabled(read_only)
            .children(|ui| {
                save = Self::launch_form(ui, agent, config, &mut binary, &mut extra, &mut env);
            });
        if save {
            self.save_launch(agent, enabled, &binary, &extra, &env);
        }
        for (name, value) in [("binary", binary), ("args", extra), ("env", env)] {
            self.product
                .dialogs
                .fields
                .insert(format!("{prefix}{name}"), value);
        }
    }

    fn editable_environment(config: &Value, id: &str) -> String {
        let mut editable_env = config["env"].clone();
        let codex = id == "codex" || is_codex_profile(id);
        if codex && let Some(vars) = editable_env.as_object_mut() {
            vars.remove("ARCO_CODEX_MODELS");
        }
        if is_codex_profile(id)
            && let Some(vars) = editable_env.as_object_mut()
        {
            vars.retain(|key, _| !key.eq_ignore_ascii_case("CODEX_HOME"));
        }
        env_text(&editable_env)
    }
    fn launch_form(
        ui: &mut Ui<'_>,
        agent: &arco_proto::AgentInfo,
        config: &Value,
        binary: &mut String,
        extra: &mut String,
        env: &mut String,
    ) -> bool {
        if is_codex_profile(&agent.id)
            && let Some(home) = config["env"]["CODEX_HOME"].as_str()
        {
            ui.text(format!("CODEX_HOME = {home}"))
                .text_size(12.)
                .muted()
                .truncate()
                .w_fill()
                .tooltip(home);
        }
        form_field(
            ui,
            "settings.binaryOverride",
            "settings.binaryOverrideHint",
            |ui| {
                ui.text_input(binary)
                    .w_fill()
                    .placeholder(agent.path.as_deref().unwrap_or(""))
                    .aria_label(assets::t("settings.binaryOverride"));
            },
        );
        form_field(ui, "settings.extraArgs", "settings.extraArgsHint", |ui| {
            ui.text_input(extra)
                .multiline(3)
                .w_fill()
                .aria_label(assets::t("settings.extraArgs"));
        });
        form_field(ui, "settings.env", "settings.envHint", |ui| {
            ui.text_input(env)
                .multiline(3)
                .w_fill()
                .aria_label(assets::t("settings.env"));
        });
        crate::settings::dialog_footer(ui, |ui| {
            ui.button(assets::t("common.save"))
                .primary()
                .small()
                .clicked()
        })
    }
    fn save_launch(
        &mut self,
        agent: &arco_proto::AgentInfo,
        enabled: bool,
        binary: &str,
        extra: &str,
        env: &str,
    ) {
        let config = &self.product.settings["agents"][&agent.id];
        let codex = agent.id == "codex" || is_codex_profile(&agent.id);
        match args(extra).and_then(|args| environment(env).map(|env| (args, env))) {
            Ok((args, mut env)) => {
                if is_codex_profile(&agent.id) {
                    env.retain(|key, _| !key.eq_ignore_ascii_case("CODEX_HOME"));
                    if let Some(home) = config["env"]["CODEX_HOME"].as_str() {
                        env.insert("CODEX_HOME".into(), home.to_owned());
                    }
                }
                if codex {
                    env.remove("ARCO_CODEX_MODELS");
                    if let Some(ids) = config["env"]["ARCO_CODEX_MODELS"].as_str() {
                        env.insert("ARCO_CODEX_MODELS".into(), ids.to_owned());
                    }
                    self.codex_manager.rescan();
                }
                let path = (!binary.trim().is_empty()).then(|| binary.trim());
                self.save_agent_config(
                    &agent.id,
                    json!({"enabled":enabled,"binaryPath":path,"extraArgs":args,"env":env}),
                );
            }
            Err(error) => self.report(error.message()),
        }
    }

    pub(crate) fn native_agent_settings(&mut self, ui: &mut Ui<'_>) {
        let read_only = self
            .product
            .host
            .app_info
            .as_ref()
            .is_some_and(|info| info.remote_client);
        if read_only {
            ui.column().w_fill().pb(12).children(|ui| {
                ui.text(assets::t("settings.remoteReadOnly"))
                    .text_size(12.)
                    .muted()
                    .w_fill();
            });
        }
        // Cards can edit settings and change the selected profile. Retain a read-only
        // snapshot while rendering so those actions still see the live agent registry.
        let agents = ui.local_mut(
            "agent-card-snapshot",
            std::rc::Rc::<[arco_proto::AgentInfo]>::default,
            |snapshot| {
                if snapshot.as_ref() != self.product.agents.as_slice() {
                    *snapshot = self.product.agents.as_slice().into();
                }
                snapshot.clone()
            },
        );
        let custom: BTreeSet<_> = self.product.settings["customAcpAgents"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry["id"].as_str())
            .collect();
        let (installed, uninstalled): (Vec<_>, Vec<_>) = agents.iter().partition(|agent| {
            agent.installed
                || custom.contains(agent.id.as_str())
                || self.product.settings["agents"][&agent.id]["binaryPath"]
                    .as_str()
                    .is_some_and(|path| !path.is_empty())
        });
        let empty = installed.is_empty();
        for agent in installed {
            self.agent_card(ui, agent, read_only);
        }
        self.uninstalled_agents(ui, uninstalled, empty, read_only);
        self.custom_agents_ui(ui, read_only);
    }

    fn uninstalled_agents(
        &mut self,
        ui: &mut Ui<'_>,
        uninstalled: Vec<&arco_proto::AgentInfo>,
        empty: bool,
        read_only: bool,
    ) {
        if !uninstalled.is_empty() {
            ui.column().w_fill().pb(8).children(|ui| {
                let mut theme = ui.theme();
                theme.font_size = 12.;
                theme.font_size_sm = 12.;
                ui.with_theme(theme, |ui| {
                    ui.collapsible(
                        assets::t("settings.moreAgents")
                            .replace("{n}", &uninstalled.len().to_string()),
                    )
                    .default_open(empty)
                    .children(|ui| {
                        ui.column().w_fill().pt(8).children(|ui| {
                            ui.with_theme(control_theme(ui), |ui| {
                                for agent in uninstalled {
                                    self.agent_card(ui, agent, read_only);
                                }
                            });
                        });
                    });
                });
            });
        }
    }
}
