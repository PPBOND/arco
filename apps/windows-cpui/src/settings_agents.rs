use super::*;
use arco_core::registry::{
    codex_profile_candidate, codex_profile_candidates, codex_profile_id, codex_profile_name,
    is_codex_profile,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

const PICK_CODEX_HOME: &str = "settings-codex-folder";

pub(crate) struct ProfileChoice {
    pub id: String,
    pub name: String,
    pub home: PathBuf,
}

#[derive(Default)]
pub(crate) struct CodexProfiles {
    choices: Option<Vec<ProfileChoice>>,
    loading: Option<std::sync::mpsc::Receiver<(Vec<ProfileChoice>, bool)>>,
}

impl CodexProfiles {
    // Directory aliases and the current account must be resolved off the render thread.
    fn scan(&mut self, ui: &Ui<'_>, settings: &Value, picked: Option<PathBuf>) {
        // Only launch settings affect profile discovery. An unrelated preference
        // should never prevent an account from appearing in the picker.
        let settings = arco_proto::rpc::Settings {
            agents: serde_json::from_value(settings["agents"].clone()).unwrap_or_default(),
            ..Default::default()
        };
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        let wake = ui.waker();
        self.loading = Some(receive);
        let _ = std::thread::Builder::new()
            .name("codex-profiles".into())
            .spawn(move || {
                let mut paths = codex_profile_candidates(&settings);
                let mut invalid = false;
                if let Some(home) = picked {
                    if codex_profile_candidate(&settings, &home) {
                        paths.insert(0, home);
                    } else {
                        invalid = true;
                    }
                }
                let mut seen = BTreeSet::new();
                let choices = paths
                    .into_iter()
                    .filter_map(|home| {
                        let id = codex_profile_id(&home)?;
                        seen.insert(id.clone()).then(|| ProfileChoice {
                            id,
                            name: codex_profile_name(&home),
                            home,
                        })
                    })
                    .collect();
                if send.send((choices, invalid)).is_ok() {
                    wake.wake();
                }
            });
    }
}

#[derive(Debug)]
struct LaunchInputError {
    field: &'static str,
    line: usize,
    duplicate: bool,
}
impl LaunchInputError {
    fn message(&self) -> String {
        let line = assets::t("review.lines").replace("{lines}", &self.line.to_string());
        let hint = if self.duplicate {
            assets::t("custom.idTaken")
        } else {
            assets::t(match self.field {
                "settings.extraArgs" => "settings.extraArgsHint",
                _ => "settings.envHint",
            })
        };
        format!("{} · {line}: {hint}", assets::t(self.field))
    }
}
fn args(text: &str) -> Result<Vec<String>, LaunchInputError> {
    text.lines()
        .enumerate()
        .filter(|(_, arg)| !arg.is_empty())
        .map(|(index, arg)| {
            if arg.contains('\0') {
                Err(LaunchInputError {
                    field: "settings.extraArgs",
                    line: index + 1,
                    duplicate: false,
                })
            } else {
                Ok(arg.to_owned())
            }
        })
        .collect()
}
fn environment(text: &str) -> Result<BTreeMap<String, String>, LaunchInputError> {
    let mut values = BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let invalid = || LaunchInputError {
            field: "settings.env",
            line: index + 1,
            duplicate: false,
        };
        let (key, value) = line.split_once('=').ok_or_else(invalid)?;
        if key.is_empty() || key != key.trim() || key.contains('\0') || value.contains('\0') {
            return Err(invalid());
        }
        if values.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(LaunchInputError {
                duplicate: true,
                ..invalid()
            });
        }
    }
    Ok(values)
}
/// A stacked label, input and hint, as the reference client's override form.
fn form_field(
    ui: &mut Ui<'_>,
    label: &'static str,
    hint: &'static str,
    input: impl FnOnce(&mut Ui<'_>),
) {
    ui.column().w_fill().gap(6).children(|ui| {
        ui.text(assets::t(label))
            .text_size(13.)
            .font_medium()
            .line_height(20)
            .w_fill();
        input(ui);
        ui.text(assets::t(hint))
            .text_size(12.)
            .line_height(16)
            .muted()
            .w_fill();
    });
}
fn env_text(value: &Value) -> String {
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| value.as_str().map(|value| format!("{key}={value}")))
        .collect::<Vec<_>>()
        .join("\n")
}
fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut separator = false;
    for ch in name.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            if separator && !out.is_empty() {
                out.push('-');
            }
            out.push(ch);
            separator = false;
        } else {
            separator = true;
        }
    }
    out
}
fn limit_percent(used_percent: f64, used: bool) -> u32 {
    let value = if used {
        used_percent
    } else {
        100. - used_percent
    };
    if value.is_finite() {
        value.clamp(0., 100.).round() as u32
    } else {
        0
    }
}
fn limit_span(ms: i64) -> String {
    let minutes = ((ms.max(0) as u128 + 30_000) / 60_000).max(1);
    let (key, count) = if minutes < 60 {
        ("time.minutes", minutes)
    } else {
        let hours = (minutes + 30) / 60;
        if hours < 24 {
            ("time.hours", hours)
        } else {
            ("time.days", (hours + 12) / 24)
        }
    };
    assets::t(key).replace("{n}", &count.to_string())
}
pub(crate) fn limit_reset(reset: Option<i64>, now: i64) -> String {
    match reset {
        None => String::new(),
        Some(reset) if reset <= now => assets::t("usage.reset").into(),
        Some(reset) => {
            assets::t("usage.resetsIn").replace("{time}", &limit_span(reset.saturating_sub(now)))
        }
    }
}
impl Conversation {
    pub(crate) fn discover_codex_profiles(&mut self, ui: &Ui<'_>, picked: Option<PathBuf>) {
        if self
            .product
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
                    .app_info
                    .as_ref()
                    .is_some_and(|info| info.remote_client)
                    && self.product.settings["agents"][&choice.id].is_null()
                    && !self.product.agents.iter().any(|a| a.id == choice.id)
            })
    }

    fn codex_profile_picker(&mut self, ui: &mut Ui<'_>) {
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

    fn save_agent_config(&mut self, id: &str, patch: Value) {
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
        self.product.sidebar_dirty = true;
        self.restore_new_target();
        *self.product.revisions.entry("settings").or_default() += 1;
        self.fetch(
            "settings.update",
            json!({"patch":{"agents":{(id):wire_patch}}}),
            "settings-write",
        );
    }
    fn agent_rate_limits(&self, ui: &mut Ui<'_>, agent: &arco_proto::AgentInfo) {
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
        ui.column()
            .w_fill()
            .gap(if compact { 9. } else { 7. })
            .children(|ui| {
                for (index, limit) in agent.rate_limits.iter().enumerate() {
                    ui.key(index, |ui| {
                        let percent = limit_percent(limit.used_percent, used);
                        let color = if limit.used_percent >= 100. {
                            assets::color(&palette["errorForeground"])
                        } else if limit.used_percent >= 80. {
                            assets::color(&palette["warningForeground"])
                        } else {
                            ui.theme().accent
                        };
                        let meter = |ui: &mut Ui<'_>| {
                            let mut theme = ui.theme();
                            theme.accent = color;
                            ui.with_theme(theme, |ui| {
                                ui.progress(percent as f64 / 100.).w_fill();
                            });
                        };
                        let value = assets::t(if used {
                            "usage.used"
                        } else {
                            "usage.remaining"
                        })
                        .replace("{n}", &percent.to_string());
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
                        if compact {
                            meter(ui);
                            if !reset.is_empty() {
                                ui.text(reset).text_sm().muted().w_fill();
                            }
                        }
                        if let Some(detail) = &limit.detail {
                            ui.text(detail).text_sm().muted().w_fill();
                        }
                    });
                }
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
            });
        ui.request_repaint_after(std::time::Duration::from_secs(30));
    }
    fn agent_card(&mut self, ui: &mut Ui<'_>, agent: &arco_proto::AgentInfo, read_only: bool) {
        ui.key(&agent.id, |ui| {
            group(ui, |ui| {
                let mut enabled = self.product.settings["agents"][&agent.id]["enabled"]
                    .as_bool()
                    .unwrap_or(true);
                let status: String = if !agent.installed {
                    assets::t("settings.notInstalled").into()
                } else {
                    match agent.auth.state {
                        arco_proto::AuthState::Ok => agent
                            .auth
                            .account
                            .clone()
                            .unwrap_or_else(|| assets::t("settings.authOk").into()),
                        arco_proto::AuthState::Required => {
                            assets::t("settings.authRequired").into()
                        }
                        _ => String::new(),
                    }
                };
                // Header: icon, name with version and sign-in state, details, and the switch.
                ui.row()
                    .w_fill()
                    .px(16)
                    .py(12)
                    .gap(12)
                    .items_center()
                    .children(|ui| {
                        let icon =
                            assets::icon_color_at(ui, &agent.id, true, ui.theme().foreground, 28.);
                        ui.image(&icon).size(28, 28);
                        ui.column().w_fill().gap(2).children(|ui| {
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
                                    let badge_width = ui
                                        .font_system()
                                        .measure(cpui::Font::ui(ui.theme().font_size_sm), &status)
                                        .ceil()
                                        + 16.;
                                    if !status.is_empty()
                                        && badge_width
                                            > content_width(
                                                ui,
                                                if ui.window_size().0 < 640. {
                                                    124.
                                                } else {
                                                    120.
                                                },
                                            )
                                    {
                                        ui.text(&status)
                                            .text_sm()
                                            .muted()
                                            .truncate()
                                            .tooltip(&status);
                                    } else if !status.is_empty() {
                                        let badge = ui.badge(&status);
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
                                });
                            if let Some(provider) = &agent.auth.provider {
                                let mut details = vec![
                                    assets::t("settings.routing").replace("{provider}", provider),
                                ];
                                if let Some(endpoint) = &agent.auth.endpoint {
                                    details.push(endpoint.clone());
                                }
                                if let Some(account) = &agent.auth.account {
                                    details.push(
                                        assets::t("settings.localSignIn")
                                            .replace("{account}", account),
                                    );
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
                                let danger =
                                    assets::color(&assets::current_palette()["errorForeground"]);
                                ui.text(error)
                                    .text_size(12.)
                                    .text_color(danger)
                                    .w_fill()
                                    .selectable();
                            }
                        });
                        ui.row().disabled(read_only).children(|ui| {
                            if toggle(ui, &mut enabled, &agent.name) {
                                self.save_agent_config(&agent.id, json!({"enabled":enabled}));
                            }
                        });
                    });
                if agent.id == "codex" && !read_only {
                    self.codex_profile_picker(ui);
                }
                if agent.installed && !agent.rate_limits.is_empty() {
                    row_divider(ui);
                    ui.column().w_fill().px(16).py(12).children(|ui| {
                        self.agent_rate_limits(ui, agent);
                    });
                }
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
                if agent.id == "codex" || is_codex_profile(&agent.id) {
                    row_divider(ui);
                    self.codex_manager.panel(
                        ui,
                        agent,
                        read_only || !enabled,
                        assets::language(&self.product.prefs).starts_with("zh"),
                    );
                }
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
            });
        });
    }
    fn agent_overrides(
        &mut self,
        ui: &mut Ui<'_>,
        agent: &arco_proto::AgentInfo,
        enabled: bool,
        read_only: bool,
    ) {
        let config = self.product.settings["agents"][&agent.id].clone();
        let prefix = format!("agent:{}:", agent.id);
        let mut binary = self
            .product
            .fields
            .remove(&format!("{prefix}binary"))
            .unwrap_or_else(|| config["binaryPath"].as_str().unwrap_or("").into());
        let mut extra = self
            .product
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
        let mut editable_env = config["env"].clone();
        let codex = agent.id == "codex" || is_codex_profile(&agent.id);
        if codex && let Some(vars) = editable_env.as_object_mut() {
            vars.remove("ARCO_CODEX_MODELS");
        }
        if is_codex_profile(&agent.id)
            && let Some(vars) = editable_env.as_object_mut()
        {
            vars.retain(|key, _| !key.eq_ignore_ascii_case("CODEX_HOME"));
        }
        let mut env = self
            .product
            .fields
            .remove(&format!("{prefix}env"))
            .unwrap_or_else(|| env_text(&editable_env));
        let mut save = false;
        ui.column()
            .w_fill()
            .px(8)
            .py(8)
            .gap(12)
            .disabled(read_only)
            .children(|ui| {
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
                        ui.text_input(&mut binary)
                            .w_fill()
                            .placeholder(agent.path.as_deref().unwrap_or(""))
                            .aria_label(assets::t("settings.binaryOverride"));
                    },
                );
                form_field(ui, "settings.extraArgs", "settings.extraArgsHint", |ui| {
                    ui.text_input(&mut extra)
                        .multiline(3)
                        .w_fill()
                        .aria_label(assets::t("settings.extraArgs"));
                });
                form_field(ui, "settings.env", "settings.envHint", |ui| {
                    ui.text_input(&mut env)
                        .multiline(3)
                        .w_fill()
                        .aria_label(assets::t("settings.env"));
                });
                save = crate::settings::dialog_footer(ui, |ui| {
                    ui.button(assets::t("common.save"))
                        .primary()
                        .small()
                        .clicked()
                });
            });
        if save {
            match args(&extra).and_then(|args| environment(&env).map(|env| (args, env))) {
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
        for (name, value) in [("binary", binary), ("args", extra), ("env", env)] {
            self.product.fields.insert(format!("{prefix}{name}"), value);
        }
    }
    pub(super) fn native_agent_settings(&mut self, ui: &mut Ui<'_>) {
        let read_only = self
            .product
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
        let custom: BTreeSet<_> = self.product.settings["customAcpAgents"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|agent| agent["id"].as_str().map(str::to_owned))
            .collect();
        let (installed, uninstalled): (Vec<_>, Vec<_>) =
            self.product.agents.iter().cloned().partition(|agent| {
                agent.installed
                    || custom.contains(&agent.id)
                    || self.product.settings["agents"][&agent.id]["binaryPath"]
                        .as_str()
                        .is_some_and(|path| !path.is_empty())
            });
        let empty = installed.is_empty();
        for agent in &installed {
            self.agent_card(ui, agent, read_only);
        }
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
                                for agent in &uninstalled {
                                    self.agent_card(ui, agent, read_only);
                                }
                            });
                        });
                    });
                });
            });
        }
        self.custom_agents_ui(ui, read_only);
    }
    fn begin_custom_agent(&mut self, agent: Option<&Value>) {
        self.product
            .fields
            .insert("custom:open".into(), "yes".into());
        self.product.fields.insert(
            "custom:original".into(),
            agent
                .and_then(|agent| agent["id"].as_str())
                .unwrap_or("")
                .into(),
        );
        for (key, field) in [("name", "name"), ("id", "id"), ("command", "command")] {
            self.product.fields.insert(
                format!("custom:{key}"),
                agent
                    .and_then(|agent| agent[field].as_str())
                    .unwrap_or("")
                    .into(),
            );
        }
        self.product.fields.insert(
            "custom:args".into(),
            agent
                .map(|agent| {
                    agent["args"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_else(|| "acp".into()),
        );
        self.product.fields.insert(
            "custom:env".into(),
            agent
                .map(|agent| env_text(&agent["env"]))
                .unwrap_or_default(),
        );
    }
    fn custom_agents_ui(&mut self, ui: &mut Ui<'_>, read_only: bool) {
        let list = self.product.settings["customAcpAgents"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let custom_ids: BTreeSet<_> = list
            .iter()
            .filter_map(|agent| agent["id"].as_str())
            .collect();
        let editing = self.product.fields.contains_key("custom:open");
        let editing_id = self
            .product
            .fields
            .get("custom:original")
            .cloned()
            .unwrap_or_default();
        let pending = self.product.fields.contains_key("custom:pending");
        ui.row()
            .w_fill()
            .gap(12)
            .pt(8)
            .pb(12)
            .items_center()
            .children(|ui| {
                ui.column().w_fill().gap(2).children(|ui| {
                    ui.text(assets::t("custom.title"))
                        .font_semibold()
                        .line_height(20)
                        .w_fill();
                    ui.text(assets::t("custom.hint"))
                        .text_size(12.)
                        .line_height(16)
                        .muted()
                        .w_fill();
                });
                let icon = assets::icon_color_at(ui, "plus", false, ui.theme().foreground, 14.);
                if ui.with_theme(control_theme(ui), |ui| {
                    ui.button(assets::t("custom.add"))
                        .icon(&icon)
                        .icon_size(14.)
                        .outline()
                        .small()
                        .disabled(read_only || editing || pending)
                        .clicked()
                }) {
                    self.begin_custom_agent(None);
                }
            });
        let mut edit = None;
        let mut remove = None;
        group(ui, |ui| {
            if list.is_empty() && !editing {
                ui.column().w_fill().px(16).py(12).children(|ui| {
                    ui.text(assets::t("custom.none"))
                        .text_size(12.)
                        .muted()
                        .w_fill();
                });
            }
            for (i, agent) in list.iter().enumerate() {
                if i > 0 {
                    row_divider(ui);
                }
                ui.row()
                    .w_fill()
                    .px(16)
                    .py(12)
                    .gap(12)
                    .items_center()
                    .children(|ui| {
                        ui.column().w_fill().gap(2).children(|ui| {
                            ui.text(agent["name"].as_str().unwrap_or(""))
                                .w_fill()
                                .font_medium()
                                .line_height(20);
                            let command = std::iter::once(agent["command"].as_str().unwrap_or(""))
                                .chain(
                                    agent["args"]
                                        .as_array()
                                        .into_iter()
                                        .flatten()
                                        .filter_map(Value::as_str),
                                )
                                .collect::<Vec<_>>()
                                .join(" ");
                            ui.text(&command)
                                .text_size(11.)
                                .mono()
                                .muted()
                                .truncate()
                                .w_fill()
                                .tooltip(&command);
                            if assets::product()["agents"]
                                .get(agent["id"].as_str().unwrap_or(""))
                                .is_some()
                            {
                                ui.text(assets::t("custom.shadowed"))
                                    .text_size(12.)
                                    .muted()
                                    .w_fill();
                            }
                        });
                        let open = editing && agent["id"].as_str() == Some(editing_id.as_str());
                        ui.row().disabled(read_only || pending).children(|ui| {
                            if assets::button(ui, "pencil", assets::t("thread.rename")) {
                                edit = Some(agent.clone());
                            }
                            if ui.row().disabled(open).children(|ui| {
                                assets::button(ui, "trash-2", assets::t("custom.remove"))
                            }) {
                                remove = Some(i);
                            }
                        });
                    });
            }
        });
        if let Some(agent) = edit {
            self.begin_custom_agent(Some(&agent));
        }
        if let Some(remove) = remove {
            let mut list = list.clone();
            list.remove(remove);
            self.save_custom_agents(list, false);
        }
        if !self.product.fields.contains_key("custom:open") {
            return;
        }
        let original = self
            .product
            .fields
            .get("custom:original")
            .cloned()
            .unwrap_or_default();
        let mut name = self
            .product
            .fields
            .remove("custom:name")
            .unwrap_or_default();
        let id = self
            .product
            .fields
            .get("custom:id")
            .filter(|id| !id.is_empty())
            .cloned()
            .unwrap_or_else(|| slug(&name));
        let mut command = self
            .product
            .fields
            .remove("custom:command")
            .unwrap_or_default();
        let mut extra = self
            .product
            .fields
            .remove("custom:args")
            .unwrap_or_default();
        let mut env = self.product.fields.remove("custom:env").unwrap_or_default();
        let reserved = (assets::product()["agents"]
            .as_object()
            .is_some_and(|agents| agents.contains_key(&id)))
            || self
                .product
                .agents
                .iter()
                .any(|agent| agent.id == id && !custom_ids.contains(agent.id.as_str()));
        let clash = id != original
            && (reserved
                || list
                    .iter()
                    .any(|agent| agent["id"].as_str() == Some(id.as_str())));
        let mut cancel = false;
        let mut save = false;
        let invalid = clash || id.is_empty() || name.trim().is_empty() || command.trim().is_empty();
        let id_line = format!(
            "id: {}{}",
            if id.is_empty() { "—" } else { &id },
            if clash {
                format!(" · {}", assets::t("custom.idTaken"))
            } else {
                String::new()
            }
        );
        group(ui, |ui| {
            ui.column()
                .w_fill()
                .px(16)
                .py(12)
                .gap(12)
                .disabled(read_only || pending)
                .children(|ui| {
                    ui.column().w_fill().gap(6).children(|ui| {
                        ui.text(assets::t("custom.name"))
                            .text_size(13.)
                            .font_medium()
                            .line_height(20);
                        ui.text_input(&mut name)
                            .w_fill()
                            .aria_label(assets::t("custom.name"));
                        let line = ui
                            .text(&id_line)
                            .w_fill()
                            .text_size(12.)
                            .mono()
                            .line_height(16);
                        if clash {
                            line.text_color(assets::color(
                                &assets::current_palette()["errorForeground"],
                            ));
                        } else {
                            line.muted();
                        }
                    });
                    ui.column().w_fill().gap(6).children(|ui| {
                        ui.text(assets::t("custom.command"))
                            .text_size(13.)
                            .font_medium()
                            .line_height(20);
                        ui.text_input(&mut command)
                            .w_fill()
                            .aria_label(assets::t("custom.command"));
                    });
                    form_field(ui, "settings.extraArgs", "settings.extraArgsHint", |ui| {
                        ui.text_input(&mut extra)
                            .multiline(3)
                            .w_fill()
                            .aria_label(assets::t("settings.extraArgs"));
                    });
                    form_field(ui, "settings.env", "settings.envHint", |ui| {
                        ui.text_input(&mut env)
                            .multiline(3)
                            .w_fill()
                            .aria_label(assets::t("settings.env"));
                    });
                    (cancel, save) = crate::settings::dialog_footer(ui, |ui| {
                        if pending {
                            ui.spinner().size(14);
                        }
                        let cancel = ui
                            .button(assets::t("common.cancel"))
                            .ghost()
                            .small()
                            .clicked();
                        let save = ui
                            .button(assets::t("common.save"))
                            .primary()
                            .small()
                            .disabled(invalid)
                            .clicked();
                        (cancel, save)
                    });
                });
        });
        if save {
            match args(&extra).and_then(|args| environment(&env).map(|env| (args, env))) {
                Ok((args, env)) => {
                    let entry = json!({"id":id,"name":name.trim(),"command":command.trim(),"args":args,"env":env});
                    let mut next = list.clone();
                    // An agent removed elsewhere while open here is added back with the edits.
                    match next.iter_mut().find(|agent| agent["id"] == original) {
                        Some(existing) if !original.is_empty() => *existing = entry,
                        _ => next.push(entry),
                    }
                    self.save_custom_agents(next, true);
                }
                Err(error) => self.report(error.message()),
            }
        }
        if cancel {
            self.product.fields.remove("custom:open");
        }
        for (key, value) in [
            ("name", name),
            ("command", command),
            ("args", extra),
            ("env", env),
        ] {
            self.product.fields.insert(format!("custom:{key}"), value);
        }
    }
    fn save_custom_agents(&mut self, list: Vec<Value>, close_editor: bool) {
        self.product.fields.insert(
            "custom:pending".into(),
            if close_editor { "save" } else { "remove" }.into(),
        );
        *self.product.revisions.entry("settings").or_default() += 1;
        self.fetch(
            "settings.update",
            json!({"patch":{"customAcpAgents":list}}),
            "settings-custom",
        );
    }
    pub(crate) fn custom_agents_saved(&mut self, value: Value) {
        if self.product.fields.remove("custom:pending").as_deref() == Some("save") {
            self.product.fields.remove("custom:open");
        }
        self.product.settings = value;
        self.product.notices.configure(&self.product.settings);
        self.product.sidebar_dirty = true;
        self.restore_new_target();
    }
    pub(crate) fn custom_agents_failed(&mut self) {
        self.product.fields.remove("custom:pending");
        if self.product.connected {
            self.fetch("settings.get", json!({}), "settings");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn codex_profile_requires_an_explicit_add_and_keeps_the_primary_settings() {
        use crate::backend::{Backend, Command};
        use cpui::{App, accesskit::Role};
        struct Page(Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut app = crate::render_tests::conversation_fixture();
        let (backend, mut commands) = Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        app.product.settings_page = Some("agents".into());
        app.product.prefs["sidebarCollapsed"] = json!(true);
        app.product.agents = serde_json::from_value(json!([{
            "id":"codex","name":"Codex","kind":"codex","installed":true,
            "path":"C:/tools/codex.exe","version":"1.0",
            "auth":{"state":"ok","methods":[],"account":"ChatGPT Pro"},
            "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
        }]))
        .unwrap();
        let base = json!({"enabled":true,"extraArgs":["--primary"]});
        app.product.settings["agents"]["codex"] = base.clone();
        let id = "codex-0123456789abcdef";
        let path = "C:/Users/fixture/.kettu/agents/codex~work";
        app.product.codex_profiles.choices = Some(vec![ProfileChoice {
            id: id.into(),
            home: path.into(),
            name: "Codex · work".into(),
        }]);
        let mut d = crate::test_driver::Driver::with_size(Page(app), 880., 720.);
        for _ in 0..4 {
            d.frame();
        }
        crate::render_tests::save(&d.r, "codex-profiles");
        let label = format!("{} Codex · work", assets::t("composer.add"));
        assert!(d.app.0.product.settings["agents"][id].is_null());
        d.click(Role::Button, &label);
        d.frame();
        assert_eq!(d.app.0.product.settings["agents"]["codex"], base);
        assert_eq!(
            d.app.0.product.settings["agents"][id]["env"]["CODEX_HOME"],
            path
        );
        let mut edits = Vec::new();
        while let Ok(command) = commands.try_recv() {
            if let Command::Rpc(_, "settings.update", params) = command {
                edits.push(params);
            }
        }
        assert_eq!(
            edits,
            [json!({"patch":{"agents":{(id):{"enabled":true,"env":{"CODEX_HOME":path}}}}})]
        );
    }
    #[test]
    fn quota_percentages_match_used_and_remaining_preferences_at_the_boundaries() {
        assert_eq!(limit_percent(19.6, true), 20);
        assert_eq!(limit_percent(19.6, false), 80);
        assert_eq!(limit_percent(100.5, true), 100);
        assert_eq!(limit_percent(100.5, false), 0);
        assert_eq!(limit_percent(-1., true), 0);
        assert_eq!(limit_percent(-1., false), 100);
    }
    #[test]
    fn quota_windows_use_original_rounding_and_reset_labels() {
        assert_eq!(limit_span(1), assets::t("time.minutes").replace("{n}", "1"));
        assert_eq!(
            limit_span(3_600_000),
            assets::t("time.hours").replace("{n}", "1")
        );
        assert_eq!(
            limit_span(86_400_000),
            assets::t("time.days").replace("{n}", "1")
        );
        assert!(limit_reset(None, 10).is_empty());
        assert_eq!(limit_reset(Some(10), 10), assets::t("usage.reset"));
        assert_eq!(
            limit_reset(Some(60_010), 10),
            assets::t("usage.resetsIn").replace("{time}", &limit_span(60_000))
        );
    }
    #[test]
    fn launch_arguments_preserve_whitespace_and_environment_values() {
        assert_eq!(
            args(" acp\n\n --model=my model \n").unwrap(),
            [" acp", " --model=my model "]
        );
        assert_eq!(
            environment("A=one=two\n\nB= value ").unwrap(),
            BTreeMap::from([
                ("A".into(), "one=two".into()),
                ("B".into(), " value ".into())
            ])
        );
        assert_eq!(slug("  My Agent / 2  "), "my-agent-2");
        assert!(slug("中文").is_empty());
    }
    #[test]
    fn malformed_launch_input_reports_the_line_instead_of_dropping_it() {
        for text in [
            "A=ok\nignored",
            "A=ok\n B =value",
            "A=ok\n=value",
            "A=ok\nB=bad\0value",
        ] {
            let error = environment(text).err().unwrap();
            assert_eq!(error.line, 2);
            assert!(!error.duplicate);
        }
        let duplicate = environment("A=one\nA=two").err().unwrap();
        assert_eq!(duplicate.line, 2);
        assert!(duplicate.duplicate);
        assert_eq!(args("acp\nbad\0arg").err().unwrap().line, 2);
    }
    #[test]
    fn changing_an_agent_retains_other_overrides_and_its_unedited_fields() {
        let mut app = Conversation::default();
        app.product.settings = json!({"agents":{"one":{"enabled":true,"extraArgs":["acp"],"env":{"KEEP":"value"}},"two":{"enabled":false}}});
        app.save_agent_config("one", json!({"enabled":false}));
        app.save_agent_config("one", json!({"binaryPath":"C:/agent.exe"}));
        assert_eq!(app.product.settings["agents"]["one"]["enabled"], false);
        assert_eq!(
            app.product.settings["agents"]["one"]["extraArgs"],
            json!(["acp"])
        );
        assert_eq!(
            app.product.settings["agents"]["one"]["env"]["KEEP"],
            "value"
        );
        assert_eq!(app.product.settings["agents"]["two"]["enabled"], false);
    }
    #[test]
    fn deleting_environment_lines_sends_merge_patch_tombstones_without_storing_them_locally() {
        use crate::backend::{Backend, Command};
        let mut app = Conversation::default();
        let (backend, mut commands) = Backend::recording();
        app.backend = Some(backend);
        app.product.settings = json!({"agents":{"one":{"enabled":true,"env":{"KEEP":"old","REMOVE":"old"}},"two":{"enabled":false}}});
        app.save_agent_config("one", json!({"env":{"KEEP":"new","ADDED":""}}));
        let Some(Command::Rpc(_, "settings.update", params)) = commands.try_recv().ok() else {
            panic!("No settings patch was sent");
        };
        assert_eq!(
            params["patch"]["agents"]["one"]["env"],
            json!({"KEEP":"new","ADDED":"","REMOVE":null})
        );
        assert_eq!(
            app.product.settings["agents"]["one"]["env"],
            json!({"KEEP":"new","ADDED":""})
        );
        app.save_agent_config("one", json!({"env":{}}));
        let Some(Command::Rpc(_, "settings.update", params)) = commands.try_recv().ok() else {
            panic!("No empty environment patch was sent");
        };
        assert_eq!(
            params["patch"]["agents"]["one"]["env"],
            json!({"KEEP":null,"ADDED":null})
        );
        assert_eq!(app.product.settings["agents"]["one"]["env"], json!({}));
        assert_eq!(app.product.settings["agents"]["two"]["enabled"], false);
    }
    #[test]
    fn custom_save_receipts_close_only_the_form_that_was_saved() {
        let mut app = Conversation::default();
        app.product
            .fields
            .insert("custom:open".into(), "yes".into());
        app.product
            .fields
            .insert("custom:name".into(), "unsaved".into());
        app.save_custom_agents(vec![], false);
        app.custom_agents_saved(json!({"customAcpAgents":[]}));
        assert!(app.product.fields.contains_key("custom:open"));
        assert_eq!(app.product.fields["custom:name"], "unsaved");
        app.save_custom_agents(vec![], true);
        app.custom_agents_failed();
        assert!(app.product.fields.contains_key("custom:open"));
        assert!(!app.product.fields.contains_key("custom:pending"));
        app.save_custom_agents(vec![], true);
        app.custom_agents_saved(json!({"customAcpAgents":[]}));
        assert!(!app.product.fields.contains_key("custom:open"));
    }
    #[cfg(windows)]
    #[test]
    fn the_agent_being_edited_cannot_be_removed_under_its_form() {
        use cpui::{App, accesskit::Role};
        struct Page(Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.custom_agents_ui(ui, false);
            }
        }
        let agent = |id: &str| json!({"id":id,"name":id,"command":"run","args":[],"env":{}});
        let mut app = Conversation::default();
        app.product.settings = json!({"customAcpAgents":[agent("one"), agent("two")]});
        app.begin_custom_agent(Some(&agent("one")));
        let d = crate::test_driver::Driver::with_size(Page(app), 700., 900.);
        let removes: Vec<bool> = d
            .nodes()
            .iter()
            .filter(|(_, node)| {
                node.role() == Role::Button && node.label() == Some(assets::t("custom.remove"))
            })
            .map(|(_, node)| node.is_disabled())
            .collect();
        assert_eq!(removes, [true, false]);
    }
}
