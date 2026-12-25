//! The arguments and variables an agent is started with. The program is its harness's.
use super::*;

#[derive(Debug)]
pub(in crate::settings) struct LaunchInputError {
    field: &'static str,
    pub(super) line: usize,
    pub(super) duplicate: bool,
}
impl LaunchInputError {
    pub fn message(&self) -> String {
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
pub(in crate::settings) fn args(text: &str) -> Result<Vec<String>, LaunchInputError> {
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
pub(in crate::settings) fn environment(
    text: &str,
) -> Result<BTreeMap<String, String>, LaunchInputError> {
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
pub(in crate::settings) fn form_field(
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
pub(in crate::settings) fn env_text(value: &Value) -> String {
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| value.as_str().map(|value| format!("{key}={value}")))
        .collect::<Vec<_>>()
        .join("\n")
}
/// Variables that belong to another control: the folder of an added agent, and the models that the
/// user adds to Codex on its harness's page.
fn own_variable(id: &str, variable: &str) -> bool {
    match (harness_of(id), is_added_agent(id)) {
        ("claude", true) => variable.eq_ignore_ascii_case("CLAUDE_CONFIG_DIR"),
        ("codex", true) => variable.eq_ignore_ascii_case("CODEX_HOME"),
        ("antigravity", true) => variable.eq_ignore_ascii_case("ANTIGRAVITY_GEMINI_DIR"),
        ("codex", false) => variable == "ARCO_CODEX_MODELS",
        _ => false,
    }
}

/// What the user types before it is saved.
struct Draft {
    program: String,
    args: String,
    env: String,
}

impl Conversation {
    pub(super) fn launch_settings(&mut self, ui: &mut Ui<'_>, agent: &AgentInfo, enabled: bool) {
        ui.column().w_fill().px(8).py(5).children(|ui| {
            let mut theme = ui.theme();
            theme.font_size = 13.5;
            theme.font_size_sm = 13.5;
            ui.with_theme(theme, |ui| {
                ui.collapsible(assets::t("agents.launch")).children(|ui| {
                    ui.with_theme(control_theme(ui), |ui| {
                        self.launch_form(ui, agent, enabled);
                    });
                });
            });
        });
    }

    fn launch_draft(&mut self, id: &str) -> Draft {
        let config = &self.product.settings["agents"][id];
        let mut env = config["env"].clone();
        if let Some(variables) = env.as_object_mut() {
            variables.retain(|key, _| !own_variable(id, key));
        }
        let args = config["extraArgs"].as_array().into_iter().flatten();
        let args: Vec<_> = args.filter_map(Value::as_str).collect();
        let saved = Draft {
            program: config["binaryPath"].as_str().unwrap_or("").into(),
            args: args.join("\n"),
            env: env_text(&env),
        };
        let mut typed = |name: &str, saved: String| {
            let fields = &mut self.product.dialogs.fields;
            fields
                .remove(&format!("agent:{id}:{name}"))
                .unwrap_or(saved)
        };
        Draft {
            program: typed("binary", saved.program),
            args: typed("args", saved.args),
            env: typed("env", saved.env),
        }
    }

    fn launch_form(&mut self, ui: &mut Ui<'_>, agent: &AgentInfo, enabled: bool) {
        let mut draft = self.launch_draft(&agent.id);
        let mut save = false;
        ui.column()
            .w_fill()
            .px(8)
            .pt(4)
            .pb(8)
            .gap(12)
            .children(|ui| {
                // The program of a harness's own agent is chosen on the Harness page.
                if is_added_agent(&agent.id) {
                    let hint = "settings.binaryOverrideHint";
                    form_field(ui, "settings.binaryOverride", hint, |ui| {
                        ui.text_input(&mut draft.program)
                            .w_fill()
                            .placeholder(agent.path.as_deref().unwrap_or(""))
                            .aria_label(assets::t("settings.binaryOverride"));
                    });
                }
                for (label, hint, text) in [
                    (
                        "settings.extraArgs",
                        "settings.extraArgsHint",
                        &mut draft.args,
                    ),
                    ("settings.env", "settings.envHint", &mut draft.env),
                ] {
                    form_field(ui, label, hint, |ui| {
                        ui.text_input(text)
                            .multiline(3)
                            .w_fill()
                            .aria_label(assets::t(label));
                    });
                }
                save = dialog_footer(ui, |ui| {
                    ui.button(assets::t("common.save"))
                        .primary()
                        .small()
                        .clicked()
                });
            });
        if save {
            self.save_launch(&agent.id, enabled, &draft);
        }
        for (name, text) in [
            ("binary", draft.program),
            ("args", draft.args),
            ("env", draft.env),
        ] {
            let key = format!("agent:{}:{name}", agent.id);
            self.product.dialogs.fields.insert(key, text);
        }
    }

    fn save_launch(&mut self, id: &str, enabled: bool, draft: &Draft) {
        let parsed = args(&draft.args).and_then(|args| Ok((args, environment(&draft.env)?)));
        let (args, mut env) = match parsed {
            Ok(parsed) => parsed,
            Err(error) => return self.report(error.message()),
        };
        env.retain(|key, _| !own_variable(id, key));
        let saved = self.product.settings["agents"][id]["env"].as_object();
        for (key, value) in saved.into_iter().flatten() {
            if let Some(value) = value.as_str().filter(|_| own_variable(id, key)) {
                env.insert(key.clone(), value.to_owned());
            }
        }
        if harness_of(id) == "codex" {
            self.codex_manager.rescan();
        }
        let mut patch = json!({"enabled": enabled, "extraArgs": args, "env": env});
        if is_added_agent(id) {
            let program = draft.program.trim();
            patch["binaryPath"] = json!((!program.is_empty()).then_some(program));
        }
        self.save_agent_config(id, patch);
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
        self.each_pane(Self::restore_new_target);
        *self.product.revisions.entry("settings").or_default() += 1;
        self.fetch(
            "settings.update",
            json!({"patch":{"agents":{(id):wire_patch}}}),
            "settings-write",
        );
    }
}
