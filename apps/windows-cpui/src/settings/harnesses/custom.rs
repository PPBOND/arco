//! Harnesses the user describes: any command that speaks the Agent Client Protocol.
use super::*;
use agents::launch::{args, env_text, environment, form_field};

pub(super) fn slug(name: &str) -> String {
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

struct CustomDraft {
    original: String,
    id: String,
    name: String,
    command: String,
    extra: String,
    env: String,
}

impl Conversation {
    pub(super) fn begin_custom_agent(&mut self, agent: Option<&Value>) {
        self.product
            .dialogs
            .fields
            .insert("custom:open".into(), "yes".into());
        self.product.dialogs.fields.insert(
            "custom:original".into(),
            agent
                .and_then(|agent| agent["id"].as_str())
                .unwrap_or("")
                .into(),
        );
        for (key, field) in [("name", "name"), ("id", "id"), ("command", "command")] {
            self.product.dialogs.fields.insert(
                format!("custom:{key}"),
                agent
                    .and_then(|agent| agent[field].as_str())
                    .unwrap_or("")
                    .into(),
            );
        }
        self.product.dialogs.fields.insert(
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
        self.product.dialogs.fields.insert(
            "custom:env".into(),
            agent
                .map(|agent| env_text(&agent["env"]))
                .unwrap_or_default(),
        );
    }

    pub(super) fn custom_agents_ui(&mut self, ui: &mut Ui<'_>, read_only: bool) {
        let editing = self.product.dialogs.fields.contains_key("custom:open");
        let pending = self.product.dialogs.fields.contains_key("custom:pending");
        self.custom_heading(ui, editing || pending || read_only);
        self.custom_list(ui, editing, pending || read_only);
        if !self.product.dialogs.fields.contains_key("custom:open") {
            return;
        }
        let mut draft = self.take_custom_draft();
        let clash = draft.id != draft.original && self.agent_id_taken(&draft.id);
        let (cancel, save) = Self::custom_form(ui, &mut draft, clash, pending, read_only);
        if save {
            self.commit_custom(&draft);
        }
        if cancel {
            self.product.dialogs.fields.remove("custom:open");
        }
        for (key, value) in [
            ("name", draft.name),
            ("command", draft.command),
            ("args", draft.extra),
            ("env", draft.env),
        ] {
            self.product
                .dialogs
                .fields
                .insert(format!("custom:{key}"), value);
        }
    }

    fn custom_heading(&mut self, ui: &mut Ui<'_>, disabled: bool) {
        ui.row()
            .w_fill()
            .gap(12)
            .pl(4)
            .pt(8)
            .pb(12)
            .items_center()
            .children(|ui| {
                ui.column().w_fill().gap(2).children(|ui| {
                    ui.text(assets::t("custom.title"))
                        .text_size(13.)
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
                        .disabled(disabled)
                        .clicked()
                }) {
                    self.begin_custom_agent(None);
                }
            });
    }
    fn custom_entries(&self) -> &[Value] {
        self.product.settings["customAcpAgents"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
    }
    fn custom_list(&mut self, ui: &mut Ui<'_>, editing: bool, disabled: bool) {
        let list = self.custom_entries();
        let editing_id = self
            .product
            .dialogs
            .fields
            .get("custom:original")
            .map_or("", String::as_str);
        let mut edit = None;
        let mut remove = None;
        let mut toggle = None;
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
                        Self::custom_details(ui, agent);
                        let open = editing && agent["id"].as_str() == Some(editing_id);
                        ui.row().disabled(disabled).children(|ui| {
                            if let Some(id) = agent["id"].as_str() {
                                let removed = self
                                    .product
                                    .harnesses
                                    .list
                                    .iter()
                                    .any(|h| h.id == id && h.removed);
                                let key = if removed {
                                    "settings.enabled"
                                } else {
                                    "sidebar.remove"
                                };
                                if ui
                                    .button(assets::t(key))
                                    .small()
                                    .ghost()
                                    .disabled(editing)
                                    .clicked()
                                {
                                    toggle = Some((
                                        id.to_owned(),
                                        if removed {
                                            HarnessAction::Restore
                                        } else {
                                            HarnessAction::Remove
                                        },
                                    ));
                                }
                            }
                            if ui.row().disabled(editing).children(|ui| {
                                assets::button(ui, "pencil", assets::t("thread.rename"))
                            }) {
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
        if let Some((id, action)) = toggle {
            self.run_harness(&id, action);
        }
        if let Some(index) = remove {
            let mut next = self.custom_entries().to_vec();
            next.remove(index);
            self.save_custom_agents(next, false);
        }
    }
    fn custom_details(ui: &mut Ui<'_>, agent: &Value) {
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
    }
    fn take_custom_draft(&mut self) -> CustomDraft {
        let original = self
            .product
            .dialogs
            .fields
            .get("custom:original")
            .cloned()
            .unwrap_or_default();
        let name = self
            .product
            .dialogs
            .fields
            .remove("custom:name")
            .unwrap_or_default();
        let id = self
            .product
            .dialogs
            .fields
            .get("custom:id")
            .filter(|id| !id.is_empty())
            .cloned()
            .unwrap_or_else(|| slug(&name));
        let command = self
            .product
            .dialogs
            .fields
            .remove("custom:command")
            .unwrap_or_default();
        let extra = self
            .product
            .dialogs
            .fields
            .remove("custom:args")
            .unwrap_or_default();
        let env = self
            .product
            .dialogs
            .fields
            .remove("custom:env")
            .unwrap_or_default();
        CustomDraft {
            original,
            id,
            name,
            command,
            extra,
            env,
        }
    }
    fn agent_id_taken(&self, id: &str) -> bool {
        assets::product()["agents"].get(id).is_some()
            || self.product.agents.iter().any(|agent| agent.id == id)
            || self
                .custom_entries()
                .iter()
                .any(|agent| agent["id"].as_str() == Some(id))
    }
    fn custom_form(
        ui: &mut Ui<'_>,
        draft: &mut CustomDraft,
        clash: bool,
        pending: bool,
        read_only: bool,
    ) -> (bool, bool) {
        let CustomDraft {
            name,
            id,
            command,
            extra,
            env,
            ..
        } = draft;
        let mut cancel = false;
        let mut save = false;
        let invalid = clash || id.is_empty() || name.trim().is_empty() || command.trim().is_empty();
        let id_line = Self::custom_id_label(id, clash);
        group(ui, |ui| {
            ui.column()
                .w_fill()
                .px(16)
                .py(12)
                .gap(12)
                .disabled(read_only || pending)
                .children(|ui| {
                    Self::identity_fields(ui, name, command, &id_line, clash);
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
                    (cancel, save) = Self::custom_actions(ui, pending, invalid);
                });
        });
        (cancel, save)
    }
    fn custom_actions(ui: &mut Ui<'_>, pending: bool, invalid: bool) -> (bool, bool) {
        crate::settings::dialog_footer(ui, |ui| {
            if pending {
                crate::activity::loading(ui, 14.);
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
        })
    }
    fn custom_id_label(id: &str, clash: bool) -> String {
        format!(
            "id: {}{}",
            if id.is_empty() { "—" } else { id },
            if clash {
                format!(" · {}", assets::t("custom.idTaken"))
            } else {
                String::new()
            }
        )
    }
    fn identity_fields(
        ui: &mut Ui<'_>,
        name: &mut String,
        command: &mut String,
        id_line: &str,
        clash: bool,
    ) {
        ui.column().w_fill().gap(6).children(|ui| {
            ui.text(assets::t("custom.name"))
                .text_size(13.)
                .font_medium()
                .line_height(20);
            ui.text_input(name)
                .w_fill()
                .aria_label(assets::t("custom.name"));
            let line = ui
                .text(id_line)
                .w_fill()
                .text_size(12.)
                .mono()
                .line_height(16);
            if clash {
                line.text_color(assets::color(&assets::current_palette()["errorForeground"]));
            } else {
                line.muted();
            }
        });
        ui.column().w_fill().gap(6).children(|ui| {
            ui.text(assets::t("custom.command"))
                .text_size(13.)
                .font_medium()
                .line_height(20);
            ui.text_input(command)
                .w_fill()
                .aria_label(assets::t("custom.command"));
        });
    }
    fn commit_custom(&mut self, draft: &CustomDraft) {
        let CustomDraft {
            original,
            id,
            name,
            command,
            extra,
            env,
        } = draft;
        match args(extra).and_then(|args| environment(env).map(|env| (args, env))) {
            Ok((args, env)) => {
                let entry = json!({"id":id,"name":name.trim(),"command":command.trim(),"args":args,"env":env});
                let mut next = self.custom_entries().to_vec();
                // An agent removed elsewhere while open here is added back with the edits.
                match next.iter_mut().find(|agent| agent["id"] == *original) {
                    Some(existing) if !original.is_empty() => *existing = entry,
                    _ => next.push(entry),
                }
                self.save_custom_agents(next, true);
            }
            Err(error) => self.report(error.message()),
        }
    }

    pub(super) fn save_custom_agents(&mut self, list: Vec<Value>, close_editor: bool) {
        self.product.dialogs.fields.insert(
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
        if self
            .product
            .dialogs
            .fields
            .remove("custom:pending")
            .as_deref()
            == Some("save")
        {
            self.product.dialogs.fields.remove("custom:open");
        }
        self.product.settings = value;
        self.product.notices.configure(&self.product.settings);
        self.product.sidebar.dirty = true;
        self.each_pane(Self::restore_new_target);
    }

    pub(crate) fn custom_agents_failed(&mut self) {
        self.product.dialogs.fields.remove("custom:pending");
        if self.product.connected {
            self.fetch("settings.get", json!({}), "settings");
        }
    }
}
