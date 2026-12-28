//! Model services, such as a gateway of the user's own. An agent reaches one by an address and a
//! key instead of a sign-in.
use super::{account::Action, *};
use arco_proto::ServiceInfo;

mod magpie;

const DIALOG: &str = "model-service";
/// Interfaces by the names that services and the wire use.
const INTERFACES: [(&str, &str); 3] = [
    ("anthropic-messages", "Anthropic Messages"),
    ("openai-responses", "OpenAI Responses"),
    ("openai-completions", "OpenAI Chat Completions"),
];

/// Whether an agent on this harness can be connected to model services.
pub(crate) fn takes_services(agent: &str) -> bool {
    harness_of(agent) == "pi"
}

/// What an agent lacks that cannot be used yet.
pub(crate) fn lacks(agent: &str) -> &'static str {
    assets::t(if takes_services(agent) {
        "agents.noModels"
    } else {
        "composer.needsSignIn"
    })
}

#[derive(Default)]
pub(super) struct Draft {
    agent: String,
    /// The service to change, or the one that conversations already name.
    id: Option<String>,
    connected: bool,
    name: String,
    address: String,
    key: String,
    interface: String,
    /// One name per line, for a service that does not list its models.
    models: String,
    unlisted: bool,
    /// The request under way.
    sent: Option<Value>,
    /// What went wrong, and the reason in the words of the core.
    error: Option<(&'static str, String)>,
    done: bool,
    title: String,
}

impl Draft {
    fn params(&self) -> Value {
        let filled = |text: &str| (!text.is_empty()).then(|| text.to_owned());
        let models: Vec<_> = self.models.lines().map(str::trim).collect();
        json!({
            "agentId": self.agent,
            "id": self.id,
            "name": self.name.trim(),
            "baseUrl": self.address.trim(),
            "api": filled(&self.interface),
            "key": filled(self.key.trim()),
            "models": self.unlisted.then_some(models),
        })
    }

    fn form(&mut self, ui: &mut Ui<'_>, agent: &str) -> bool {
        let named = !self.name.is_empty();
        let mut submit = false;
        labelled(ui, "custom.name", None, |ui| {
            let input = ui
                .text_input(&mut self.name)
                .w_fill()
                .max_length(add::NAME_CHARS)
                .placeholder("Magpie")
                .aria_label(assets::t("custom.name"));
            let input = if named { input } else { input.autofocus() };
            submit |= input.response().submitted();
        });
        labelled(ui, "services.address", None, |ui| {
            let input = ui
                .text_input(&mut self.address)
                .w_fill()
                .placeholder("https://gateway.example/v1")
                .aria_label(assets::t("services.address"));
            let input = if named { input.autofocus() } else { input };
            submit |= input.response().submitted();
        });
        let stored = assets::t("services.keyStored").replace("{agent}", agent);
        labelled(ui, "services.key", Some(&stored), |ui| {
            let hint = if self.connected {
                "services.keyKept"
            } else {
                "services.keyOptional"
            };
            let input = ui.text_input(&mut self.key).password().revealable();
            let input = input.w_fill().placeholder(assets::t(hint));
            let input = input.aria_label(assets::t("services.key"));
            submit |= input.response().submitted();
        });
        if self.unlisted {
            let hint = assets::t("services.modelNamesHint");
            labelled(ui, "services.modelNames", Some(hint), |ui| {
                ui.text_input(&mut self.models)
                    .multiline(3)
                    .max_rows(8)
                    .w_fill()
                    .mono()
                    .aria_label(assets::t("services.modelNames"));
            });
        }
        ui.row().w_fill().gap(12).items_center().children(|ui| {
            ui.column()
                .w_fill()
                .children(|ui| caption(ui, "services.api"));
            let automatic = ("", assets::t("services.apiAuto"));
            let choices = [automatic, INTERFACES[0], INTERFACES[1], INTERFACES[2]];
            let known = choices.iter().find(|(id, _)| *id == self.interface);
            let mut chosen = known.map_or("", |(id, _)| *id);
            let select = ui.select(&mut chosen, &choices).small().w(210);
            if select.aria_label(assets::t("services.api")).changed() {
                self.interface = chosen.to_owned();
            }
        });
        submit
    }
}

fn caption(ui: &mut Ui<'_>, key: &'static str) {
    ui.text(assets::t(key))
        .text_size(13.)
        .font_medium()
        .line_height(20);
}

fn labelled(
    ui: &mut Ui<'_>,
    label: &'static str,
    hint: Option<&str>,
    input: impl FnOnce(&mut Ui<'_>),
) {
    ui.column().w_fill().gap(6).children(|ui| {
        caption(ui, label);
        input(ui);
        if let Some(hint) = hint {
            ui.text(hint)
                .text_size(12.)
                .line_height(17)
                .muted()
                .w_fill();
        }
    });
}

/// The address as a row shows it. Only the unusual scheme is worth a word.
fn shown_address(address: &str) -> &str {
    address.strip_prefix("https://").unwrap_or(address)
}

impl Accounts {
    /// The answer to a request to connect a service. True when the user has given up on it.
    pub fn service_connected(&mut self, params: &Value) -> bool {
        if let Some(draft) = &mut self.service
            && draft.sent.as_ref() == Some(params)
        {
            draft.done = true;
            if draft.agent == "magpie" {
                draft.sent = None;
                draft.key.clear();
                draft.connected = true;
            }
        }
        self.gave_up_on(params)
    }

    fn gave_up_on(&mut self, params: &Value) -> bool {
        let at = self.given_up.iter().position(|sent| sent == params);
        at.map(|at| self.given_up.swap_remove(at)).is_some()
    }

    /// Shows a failure where the user typed. False when nothing there waits for it.
    pub fn service_failed(&mut self, params: &Value, code: &str, message: &str) -> bool {
        if self.gave_up_on(params) {
            return true;
        }
        let draft = self.service.as_mut();
        let Some(draft) = draft.filter(|draft| draft.sent.as_ref() == Some(params)) else {
            return false;
        };
        draft.sent = None;
        let detail = message.to_owned();
        draft.error = Some(match code {
            "auth_required" if draft.connected || !draft.key.trim().is_empty() => {
                ("services.keyRefused", String::new())
            }
            "auth_required" => ("services.keyNeeded", String::new()),
            "not_found" => {
                draft.unlisted = true;
                ("services.unlisted", String::new())
            }
            "agent_unavailable" => ("services.noAnswer", detail),
            "bad_request" => ("services.check", detail),
            _ => ("services.failed", detail),
        });
        true
    }
}

impl Conversation {
    /// Opens the dialog for a service of the agent, or for a new one.
    pub(super) fn begin_service(&mut self, ui: &mut Ui<'_>, agent: &str, id: Option<&str>) {
        let mut draft = Draft {
            agent: agent.to_owned(),
            title: assets::t("services.connectTitle").to_owned(),
            ..Draft::default()
        };
        let agents = self.product.agents.iter();
        let mut services = agents
            .filter(|info| info.id == agent)
            .flat_map(|info| &info.auth.services);
        if let Some(service) = services.find(|service| Some(service.id.as_str()) == id) {
            let settings = &self.product.settings["agents"][agent]["services"];
            let settings = settings.as_array().into_iter().flatten();
            let models = settings
                .filter(|saved| saved["id"] == service.id)
                .flat_map(|saved| saved["models"].as_array().into_iter().flatten())
                .filter_map(|model| model["id"].as_str());
            draft.models = models.collect::<Vec<_>>().join("\n");
            draft.id = Some(service.id.clone());
            draft.name = service.name.clone();
            draft.connected = service.base_url.is_some();
            draft.address = service.base_url.clone().unwrap_or_default();
            if draft.connected {
                draft.title.clone_from(&service.name);
            }
            // Conversations name the interface of one model, and a gateway can have several.
            let interface = service.api.filter(|_| draft.connected);
            let interface = interface.map(|interface| json!(interface));
            let interface = interface.as_ref().and_then(Value::as_str);
            draft.interface = interface.unwrap_or_default().to_owned();
        }
        self.product.accounts.service = Some(draft);
        ui.open_dialog(DIALOG);
    }

    pub(crate) fn service_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some(mut draft) = self.product.accounts.service.take() else {
            return;
        };
        if draft.agent == "magpie" {
            if self.product.settings_page.as_deref() == Some("agents/magpie") {
                self.product.accounts.service = Some(draft);
            }
            return;
        }
        if draft.done {
            ui.close_dialog(DIALOG);
            return;
        }
        let program = harness_name(&draft.agent).unwrap_or("Pi");
        let busy = draft.sent.is_some();
        // A cancelled connection can still succeed and need a disconnect before a retry.
        let pending = self.product.pending.values().any(|request| {
            matches!(request, crate::application::Pending::Action {
                method: "agents.connectService" | "agents.disconnectService", params, ..
            } if params["agentId"] == draft.agent)
        });
        let (mut send, mut cancel) = (false, false);
        ui.dialog(DIALOG)
            .title(&draft.title)
            .w(DIALOG_WIDTH)
            .children(|ui| {
                let hint = assets::t("services.dialogHint").replace("{agent}", program);
                ui.text(hint).muted().w_fill();
                if let Some((title, detail)) = &draft.error {
                    item::failure(ui, assets::t(title), detail);
                }
                ui.column().w_fill().gap(12).disabled(busy).children(|ui| {
                    send = draft.form(ui, program);
                });
                let filled = !draft.name.trim().is_empty() && !draft.address.trim().is_empty();
                let named = !draft.unlisted || !draft.models.trim().is_empty();
                let ready = filled && named && !busy && !pending && self.product.connected;
                dialog_footer(ui, |ui| {
                    if busy || pending {
                        crate::activity::loading(ui, 15.);
                    }
                    cancel = ui.button(assets::t("common.cancel")).ghost().clicked();
                    let connect = if draft.connected {
                        "common.save"
                    } else {
                        "services.connect"
                    };
                    let connect = ui.button(assets::t(connect)).primary();
                    send |= connect.disabled(!ready).clicked();
                });
                send &= ready;
            });
        if cancel || !ui.is_dialog_open(DIALOG) {
            ui.close_dialog(DIALOG);
            if let Some(sent) = draft.sent.filter(|_| !draft.connected) {
                self.product.accounts.given_up.push(sent);
            }
        } else if send {
            let params = draft.params();
            draft.error = None;
            draft.sent = Some(params.clone());
            self.product.accounts.service = Some(draft);
            self.action("agents.connectService", params);
        } else {
            self.product.accounts.service = Some(draft);
        }
    }

    pub(super) fn services_group(&mut self, ui: &mut Ui<'_>, agent: &AgentInfo, read_only: bool) {
        let services = &agent.auth.services;
        if read_only && services.is_empty() {
            return;
        }
        sub_title(ui, assets::t("services.title"), true);
        let mut action = None;
        group(ui, |ui| {
            for (index, service) in services.iter().enumerate() {
                if index > 0 {
                    row_divider(ui);
                }
                ui.key(&service.id, |ui| {
                    service_row(ui, agent, service, read_only, &mut action);
                });
            }
            if read_only {
                return;
            }
            if !services.is_empty() {
                row_divider(ui);
            }
            row_with(
                ui,
                |ui| {
                    ui.text(assets::t("services.hint"))
                        .text_size(12.)
                        .line_height(17)
                        .muted()
                        .w_fill();
                },
                None,
                |ui| {
                    let add = ui.button(assets::t("services.add")).outline().small();
                    if add.clicked() {
                        action = Some(Action::Connect(None));
                    }
                },
            );
        });
        if let Some(action) = action {
            self.account_action(ui, &agent.id, action);
        }
    }
}

fn service_row(
    ui: &mut Ui<'_>,
    agent: &AgentInfo,
    service: &ServiceInfo,
    read_only: bool,
    action: &mut Option<Action>,
) {
    let count = |key: &'static str, n: u32| assets::t(key).replace("{n}", &n.to_string());
    let failed = service.base_url.is_some()
        && !service.ready
        && !matches!(agent.auth.state, AuthState::Unknown);
    let line = match &service.base_url {
        None => count("services.missing", service.conversations),
        Some(address) => [
            shown_address(address),
            &if failed {
                assets::t("services.notReady").replace("{agent}", &agent.name)
            } else {
                count("services.models", service.models)
            },
        ]
        .join(" · "),
    };
    row_layout(
        ui,
        true,
        None,
        |ui| {
            ui.text(&service.name)
                .font_medium()
                .line_height(20)
                .truncate()
                .w_fill();
            let line = ui.text(&line).text_size(12.).line_height(17).w_fill();
            if failed {
                line.text_color(crate::work_header::token("errorForeground"));
            } else {
                line.muted();
            }
        },
        None,
        |ui| {
            if read_only {
                return;
            }
            if service.base_url.is_none() {
                let connect = ui.button(assets::t("services.connect")).primary().small();
                let label = [assets::t("services.connect"), &service.name].join(" ");
                if connect.aria_label(label).clicked() {
                    *action = Some(Action::Connect(Some(service.id.clone())));
                }
                return;
            }
            ui.row().gap(2).children(|ui| {
                if assets::button(ui, "pencil", assets::t("services.edit")) {
                    *action = Some(Action::Connect(Some(service.id.clone())));
                }
                if assets::button(ui, "trash-2", assets::t("services.remove")) {
                    *action = Some(Action::Disconnect(service.clone()));
                }
            });
        },
    );
}
