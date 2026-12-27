//! An agent's account: who is signed in, the agent's own ways to sign in, and one that is under
//! way. The composer shows the same when the chosen agent needs a sign-in.
use super::{
    services::{lacks, takes_services},
    *,
};
use arco_proto::AuthMethod;

pub(crate) enum Action {
    SignIn(String),
    /// For an agent that keeps several sign-ins, the one to remove.
    SignOut(Option<String>),
    Cancel,
    Open(String),
    Copy(String),
    Code(String),
    /// Opens the dialog for a model service, or for a new one.
    Connect(Option<String>),
    Disconnect(arco_proto::ServiceInfo),
}

/// How far a sign-in is.
enum Stage<'a> {
    /// Asked for, and the agent's program is starting.
    Starting,
    Running(&'a SignIn),
    Failed(&'a str),
}

/// The name of a method in the user's language. Other agents name theirs themselves.
fn method_name(agent: &str, method: &AuthMethod) -> String {
    let key = match (harness_of(agent), method.id.as_str()) {
        ("codex", "chatgpt") => "signin.chatgpt",
        ("codex", "chatgptDeviceCode") => "signin.chatgptDeviceCode",
        ("claude", "claudeai") => "signin.claudeai",
        ("claude", "console") => "signin.console",
        _ => return method.name.clone(),
    };
    assets::t(key).to_owned()
}

/// Who signs in. That is the program, whatever the user calls the agent.
fn sign_in_intro(agent: &AgentInfo) -> String {
    let program = harness_name(&agent.id).unwrap_or(&agent.name);
    assets::t("agents.signInIntro").replace("{agent}", program)
}

/// What the agent says about a method, unless its name says it already.
fn method_hint<'a>(agent: &str, method: &'a AuthMethod) -> Option<&'a str> {
    let known = matches!(harness_of(agent), "codex" | "claude");
    method.description.as_deref().filter(|_| !known)
}

impl Conversation {
    fn sign_in_stage(&self, agent: &str) -> Option<Stage<'_>> {
        let starting = self.product.pending.values().any(|pending| {
            matches!(pending, crate::application::Pending::Action {
                method: "agents.authenticate", params, ..
            } if params["agentId"] == agent)
        });
        let known = self.product.accounts.sign_ins.get(agent);
        match known {
            Some(sign_in) => Some(match &sign_in.error {
                Some(reason) => Stage::Failed(reason),
                None => Stage::Running(sign_in),
            }),
            None => starting.then_some(Stage::Starting),
        }
    }

    pub(crate) fn account_action(&mut self, ui: &mut Ui<'_>, agent: &str, action: Action) {
        let id = json!({"agentId": agent});
        match action {
            Action::SignIn(method) => {
                self.product.accounts.sign_in_changed(agent.into(), None);
                let params = json!({"agentId": agent, "methodId": method});
                self.action("agents.authenticate", params);
            }
            Action::SignOut(method) => {
                let info = self.product.agents.iter().find(|info| info.id == agent);
                let name = info.map_or(agent, |info| info.name.as_str());
                let question = if info.is_some_and(|info| self.folder_is_ours(info)) {
                    "agents.signOutOwn"
                } else {
                    "agents.signOutShared"
                };
                let question = assets::t(question).replace("{agent}", name);
                let params = json!({"agentId": agent, "methodId": method});
                self.product.dialogs.confirm = Some(("agents.signOut", params, question));
            }
            Action::Cancel => {
                self.product.accounts.sign_in_changed(agent.into(), None);
                self.action("agents.cancelSignIn", id);
            }
            Action::Open(url) => self.open_link(&url),
            Action::Copy(text) => ui.copy_text(text),
            Action::Code(code) => {
                self.product.accounts.codes.remove(agent);
                let params = json!({"agentId": agent, "code": code});
                self.action("agents.sendSignInCode", params);
            }
            Action::Connect(service) => self.begin_service(ui, agent, service.as_deref()),
            Action::Disconnect(service) => {
                let question = assets::t("services.removeConfirm").replace("{name}", &service.name);
                let params = json!({"agentId": agent, "id": service.id});
                self.product.dialogs.confirm = Some(("agents.disconnectService", params, question));
            }
        }
    }

    pub(super) fn account_group(&mut self, ui: &mut Ui<'_>, agent: &AgentInfo, read_only: bool) {
        let several = agent.auth.methods.iter().any(|m| m.signed_in.is_some());
        let title = if several {
            "agents.providers"
        } else {
            "agents.account"
        };
        sub_title(ui, assets::t(title), !takes_services(&agent.id));
        let mut codes = std::mem::take(&mut self.product.accounts.codes);
        let mut action = None;
        let elsewhere = self.remote_files();
        group(ui, |ui| {
            if read_only {
                who(ui, agent, false);
                return;
            }
            match self.sign_in_stage(&agent.id) {
                Some(Stage::Failed(reason)) => {
                    ui.column().w_fill().px(16).py(12).children(|ui| {
                        item::failure(ui, assets::t("signin.failed"), reason);
                    });
                    row_divider(ui);
                }
                Some(stage) => {
                    ui.column().w_fill().px(16).py(14).children(|ui| {
                        action = under_way(ui, agent, &stage, &mut codes, elsewhere);
                    });
                    return;
                }
                None => {}
            }
            action = if several {
                providers(ui, agent)
            } else if agent.auth.state == AuthState::Required {
                ui.column().w_fill().px(16).pt(13).pb(4).children(|ui| {
                    ui.text(assets::t("composer.needsSignIn"))
                        .font_medium()
                        .line_height(20);
                    let intro = sign_in_intro(agent);
                    ui.text(intro)
                        .text_size(12.)
                        .line_height(17)
                        .muted()
                        .w_fill();
                });
                methods(ui, agent)
            } else {
                who(ui, agent, true)
            };
        });
        self.product.accounts.codes = codes;
        if let Some(action) = action {
            self.account_action(ui, &agent.id, action);
        }
    }

    /// The composer's version, for the agent chosen for a new conversation.
    pub(crate) fn sign_in_card(&mut self, ui: &mut Ui<'_>, agent: &AgentInfo) {
        let read_only = self.settings_read_only();
        let elsewhere = self.remote_files();
        let mut codes = std::mem::take(&mut self.product.accounts.codes);
        let mut action = None;
        let mut more = false;
        match self.sign_in_stage(&agent.id) {
            Some(stage @ (Stage::Starting | Stage::Running(_))) if !read_only => {
                action = under_way(ui, agent, &stage, &mut codes, elsewhere);
            }
            stage => {
                let services = takes_services(&agent.id);
                let hint = match (read_only, services) {
                    (true, _) => assets::t("settings.remoteReadOnly").to_owned(),
                    (false, true) => assets::t("agents.noModelsHint").to_owned(),
                    (false, false) => sign_in_intro(agent),
                };
                ui.text(lacks(&agent.id)).font_medium().line_height(20);
                if let Some(Stage::Failed(reason)) = stage {
                    item::failure(ui, "", reason);
                }
                ui.text(hint)
                    .text_size(12.)
                    .line_height(17)
                    .muted()
                    .w_fill();
                if !read_only {
                    ui.row().w_fill().pt(2).gap(6).flex_wrap().children(|ui| {
                        if services {
                            let add = ui.button(assets::t("services.add")).primary().small();
                            if add.disabled(!self.product.connected).clicked() {
                                // One that does not work, or that conversations already name.
                                let known = agent.auth.services.first();
                                let known = known.map(|service| service.id.clone());
                                action = Some(Action::Connect(known));
                            }
                            let sign_in = ui.button(assets::t("agents.providerSignIn"));
                            more = sign_in.outline().small().clicked();
                            return;
                        }
                        let shown = agent.auth.methods.iter().take(3).enumerate();
                        for (index, method) in shown {
                            let button = ui.button(method_name(&agent.id, method)).small();
                            let button = if index == 0 {
                                button.primary()
                            } else {
                                button.outline()
                            };
                            if button.disabled(!self.product.connected).clicked() {
                                action = Some(Action::SignIn(method.id.clone()));
                            }
                        }
                        if agent.auth.methods.len() > 3 {
                            more = ui.button("…").ghost().small().clicked();
                        }
                    });
                }
            }
        }
        self.product.accounts.codes = codes;
        if let Some(action) = action {
            self.account_action(ui, &agent.id, action);
        }
        if more {
            self.open_settings(format!("agents/{}", agent.id));
        }
    }
}

fn under_way(
    ui: &mut Ui<'_>,
    agent: &AgentInfo,
    stage: &Stage<'_>,
    codes: &mut BTreeMap<String, String>,
    elsewhere: bool,
) -> Option<Action> {
    let mut action = None;
    let sign_in = match stage {
        Stage::Running(sign_in) => Some(*sign_in),
        _ => None,
    };
    // Other agents open their page themselves and say nothing about it.
    let silent = !matches!(harness_of(&agent.id), "codex" | "claude" | "pi");
    let text = match sign_in {
        None if elsewhere && silent => assets::t("signin.openedThere"),
        None => assets::t("composer.signingIn"),
        Some(sign_in) if sign_in.terminal && elsewhere => assets::t("signin.inTerminalThere"),
        Some(sign_in) if sign_in.terminal => assets::t("signin.inTerminal"),
        Some(sign_in) if sign_in.code.is_some() => assets::t("signin.enterCode"),
        Some(_) => assets::t("signin.inBrowser"),
    };
    ui.column().w_fill().gap(11).children(|ui| {
        ui.row().w_fill().gap(10).items_center().children(|ui| {
            crate::activity::loading(ui, 15.);
            ui.text(text).font_medium().line_height(20).w_fill();
            let cancel = ui.button(assets::t("common.cancel")).ghost().small();
            if cancel.disabled(sign_in.is_none()).clicked() {
                action = Some(Action::Cancel);
            }
        });
        let Some(sign_in) = sign_in else { return };
        if let Some(shown) = &sign_in.code {
            ui.row().w_fill().gap(10).items_center().children(|ui| {
                ui.text(shown)
                    .mono()
                    .text_size(24.)
                    .line_height(32)
                    .font_semibold()
                    .selectable();
                if assets::button(ui, "copy", assets::t("common.copy")) {
                    action = Some(Action::Copy(shown.clone()));
                }
            });
        }
        if let Some(url) = &sign_in.url {
            ui.row().w_fill().gap(8).flex_wrap().children(|ui| {
                let open = ui.button(assets::t("signin.openAgain")).outline().small();
                if open.clicked() {
                    action = Some(Action::Open(url.clone()));
                }
                let copy = ui.button(assets::t("open.copyLink")).ghost().small();
                if copy.clicked() {
                    action = Some(Action::Copy(url.clone()));
                }
            });
        }
        if sign_in.takes_code {
            let code = codes.entry(agent.id.clone()).or_default();
            ui.key(&agent.id, |ui| {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    let field = ui
                        .text_input(code)
                        .w_fill()
                        .placeholder(assets::t("signin.pasteCode"))
                        .aria_label(assets::t("signin.pasteCode"))
                        .response();
                    let ready = !code.trim().is_empty();
                    let send = ui.button(assets::t("signin.submit")).primary();
                    if (send.disabled(!ready).clicked() || field.submitted()) && ready {
                        action = Some(Action::Code(code.trim().to_owned()));
                    }
                });
            });
        }
    });
    action
}

/// The signed-in account, or that the agent does not name one.
fn who(ui: &mut Ui<'_>, agent: &AgentInfo, changeable: bool) -> Option<Action> {
    let mut action = None;
    let words = identity(agent);
    let title = match words.first() {
        Some(first) => (*first).to_owned(),
        None if agent.auth.state == AuthState::Ok => assets::t("settings.authOk").to_owned(),
        None if agent.auth.state == AuthState::Required => {
            assets::t("settings.authRequired").to_owned()
        }
        None => assets::t("agents.accountUnknown").replace("{agent}", &agent.name),
    };
    let mut lines: Vec<String> = words
        .get(1)
        .map(|plan| (*plan).to_owned())
        .into_iter()
        .collect();
    if let Some(provider) = &agent.auth.provider {
        let mut route = assets::t("settings.routing").replace("{provider}", provider);
        if let Some(endpoint) = &agent.auth.endpoint {
            route = format!("{route} · {endpoint}");
        }
        lines.push(route);
    }
    row_with(
        ui,
        |ui| {
            ui.text(&title)
                .font_medium()
                .line_height(20)
                .truncate()
                .w_fill()
                .tooltip(&title);
            for line in &lines {
                ui.text(line)
                    .text_size(12.)
                    .line_height(17)
                    .muted()
                    .truncate()
                    .w_fill()
                    .tooltip(line);
            }
        },
        None,
        |ui| {
            if !changeable {
                return;
            }
            ui.row().gap(6).children(|ui| {
                if !agent.auth.methods.is_empty() {
                    let icon = ui.theme().muted_foreground;
                    let icon = assets::icon_color_at(ui, "chevron-down", false, icon, 12.);
                    let key = if agent.auth.state == AuthState::Ok {
                        "agents.switchAccount"
                    } else {
                        "native.signInTitle"
                    };
                    let trigger = ui
                        .button(assets::t(key))
                        .icon_end(&icon)
                        .icon_end_size(12.)
                        .outline()
                        .small()
                        .response();
                    ui.dropdown_menu(&trigger).children(|ui| {
                        for method in &agent.auth.methods {
                            let glyph = if method.terminal {
                                "square-terminal"
                            } else {
                                "external-link"
                            };
                            let name = method_name(&agent.id, method);
                            if assets::context_action(ui, glyph, name, true, false) {
                                action = Some(Action::SignIn(method.id.clone()));
                            }
                        }
                    });
                }
                if agent.auth.can_sign_out && danger_outline(ui, assets::t("agents.signOut")) {
                    action = Some(Action::SignOut(None));
                }
            });
        },
    );
    action
}

/// Every way to sign in as a row of its own, with what the agent says about it.
fn methods(ui: &mut Ui<'_>, agent: &AgentInfo) -> Option<Action> {
    let mut action = None;
    ui.column().w_fill().px(4).pb(4).gap(0).children(|ui| {
        for method in &agent.auth.methods {
            let name = method_name(&agent.id, method);
            let hint = method_hint(&agent.id, method);
            let glyph = if method.terminal {
                "square-terminal"
            } else {
                "external-link"
            };
            let theme = ui.theme();
            let pressed = ui.action_row(&name, None, |ui, response| {
                let fill = match (response.pressed(), response.hovered()) {
                    (true, _) => 0.08,
                    (_, true) => 0.045,
                    _ => 0.,
                };
                ui.row()
                    .w_fill()
                    .min_h(42)
                    .px(12)
                    .py(6)
                    .gap(11)
                    .items_center()
                    .rounded(9)
                    .bg(theme.foreground.alpha(fill))
                    .children(|ui| {
                        let ink = theme.accent;
                        let icon = assets::icon_color_at(ui, glyph, false, ink, 16.);
                        ui.image(&icon).size(16, 16);
                        ui.column().w_fill().gap(0).children(|ui| {
                            ui.text(&name).font_medium().line_height(20).w_fill();
                            if let Some(hint) = hint {
                                ui.text(hint)
                                    .text_size(12.)
                                    .line_height(17)
                                    .muted()
                                    .w_fill();
                            }
                        });
                        let ink = theme.muted_foreground.alpha(0.75);
                        let arrow = assets::icon_color_at(ui, "chevron-right", false, ink, 14.);
                        ui.image(&arrow).size(14, 14);
                    });
            });
            if pressed.clicked() {
                action = Some(Action::SignIn(method.id.clone()));
            }
        }
    });
    action
}

/// An agent that keeps a sign-in for each provider. Those in use come first.
fn providers(ui: &mut Ui<'_>, agent: &AgentInfo) -> Option<Action> {
    let mut action = None;
    ui.column().w_fill().px(16).py(11).children(|ui| {
        let hint = assets::t("agents.providersHint").replace("{agent}", &agent.name);
        ui.text(hint)
            .text_size(12.)
            .line_height(17)
            .muted()
            .w_fill();
    });
    let methods = &agent.auth.methods;
    let (used, open): (Vec<_>, Vec<_>) = methods.iter().partition(|m| m.signed_in == Some(true));
    // A provider that takes an API key is not the way to a plan the user already pays for. Once
    // the agent has models, none of the others is needed.
    let settled = agent.auth.state == AuthState::Ok;
    let (accounts, keys): (Vec<_>, Vec<_>) = open
        .into_iter()
        .partition(|m| m.description.is_none() && !settled);
    for method in used.iter().chain(&accounts) {
        row_divider(ui);
        ui.key(&method.id, |ui| provider(ui, method, &mut action));
    }
    if keys.is_empty() {
        return action;
    }
    row_divider(ui);
    ui.column().w_fill().px(8).py(4).children(|ui| {
        let title = assets::t("agents.moreProviders").replace("{n}", &keys.len().to_string());
        ui.collapsible(title).children(|ui| {
            for method in &keys {
                ui.key(&method.id, |ui| provider(ui, method, &mut action));
            }
        });
    });
    action
}

fn provider(ui: &mut Ui<'_>, method: &AuthMethod, action: &mut Option<Action>) {
    let used = method.signed_in == Some(true);
    ui.row()
        .w_fill()
        .min_h(44)
        .px(16)
        .py(6)
        .gap(10)
        .items_center()
        .children(|ui| {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text(&method.name).line_height(20).truncate();
                if used {
                    ui.badge(assets::t("settings.authOk")).success();
                } else if let Some(hint) = &method.description {
                    ui.text(hint).text_size(12.).muted();
                }
            });
            let theme = control_theme(ui);
            ui.with_theme(theme, |ui| {
                if used {
                    if ui
                        .button(assets::t("agents.signOut"))
                        .ghost()
                        .small()
                        .clicked()
                    {
                        *action = Some(Action::SignOut(Some(method.id.clone())));
                    }
                } else if ui
                    .button(assets::t("native.signInTitle"))
                    .outline()
                    .small()
                    .aria_label(format!(
                        "{} {}",
                        assets::t("native.signInTitle"),
                        method.name
                    ))
                    .clicked()
                {
                    *action = Some(Action::SignIn(method.id.clone()));
                }
            });
        });
}
