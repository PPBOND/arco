//! Settings > Agents. An agent is a harness with a folder of its own, and so with its own sign-in
//! and conversations. The list opens a page for each. Programs are Settings > Harness's.
use super::*;
use arco_proto::{AgentInfo, AuthState, SignIn, harness_of, is_added_agent, rpc::AccountFolder};
use std::{collections::BTreeMap, rc::Rc};

pub(crate) mod account;
mod add;
pub(super) mod launch;
mod page;
pub(crate) mod services;
#[cfg(test)]
mod tests;
mod usage;
pub(super) use usage::limit_span as span;
pub(crate) use usage::{limit_reset, limit_span};

#[derive(Default)]
pub(crate) struct Accounts {
    /// What the core says about sign-ins that run or failed, by agent.
    pub sign_ins: BTreeMap<String, SignIn>,
    /// Several accounts can wait for a pasted code at the same time.
    codes: BTreeMap<String, String>,
    /// Folders of harnesses that no agent uses, read when the user adds one.
    pub folders: Vec<AccountFolder>,
    adding: Option<add::Draft>,
    /// The agent to remove, and whether to sign it out as well.
    removing: Option<(String, bool)>,
    service: Option<services::Draft>,
    /// Requests for services whose dialog the user closed before the answer.
    given_up: Vec<Value>,
}

impl Accounts {
    pub fn sign_in_changed(&mut self, agent: String, sign_in: Option<SignIn>) {
        self.codes.remove(&agent);
        match sign_in {
            Some(sign_in) => self.sign_ins.insert(agent, sign_in),
            None => self.sign_ins.remove(&agent),
        };
    }

    pub fn signing_in(&self) -> bool {
        let mut known = self.sign_ins.values();
        known.any(|sign_in| sign_in.error.is_none())
    }

    pub fn replace_sign_ins(&mut self, sign_ins: Vec<SignIn>) {
        let next: BTreeMap<_, _> = sign_ins
            .into_iter()
            .map(|sign_in| (sign_in.agent_id.clone(), sign_in))
            .collect();
        self.codes.retain(|id, _| {
            next.get(id)
                .is_some_and(|s| self.sign_ins.get(id) == Some(s))
        });
        self.sign_ins = next;
    }
}

/// What a harness is called, whatever the user calls the agent.
pub(super) fn harness_name(id: &str) -> Option<&'static str> {
    Some(match harness_of(id) {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "antigravity" => "Antigravity",
        "pi" => "Pi",
        _ => return None,
    })
}

/// The account in a few words: who, and on which plan.
fn identity(agent: &AgentInfo) -> Vec<&str> {
    let auth = &agent.auth;
    [&auth.email, &auth.account]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .filter(|text| !text.is_empty())
        .collect()
}

impl Conversation {
    /// A computer with an older Arco lets nobody else change its settings.
    pub(crate) fn settings_read_only(&self) -> bool {
        self.product.host.app_info.is_some() && !self.full_access()
    }

    /// Whether Arco created this agent's folder, so that no other program signs in with it.
    fn folder_is_ours(&self, agent: &AgentInfo) -> bool {
        let home = self.product.host.app_info.as_ref();
        let home = home.map(|info| std::path::Path::new(&info.data_dir).join("agents"));
        let folder = agent.folder.as_ref().map(std::path::Path::new);
        folder
            .zip(home)
            .is_some_and(|(folder, home)| folder.starts_with(home))
    }

    pub(super) fn agent_enabled(&self, id: &str) -> bool {
        self.product.settings["agents"][id]["enabled"]
            .as_bool()
            .unwrap_or(true)
    }

    /// Rows can change settings and so the live list, which they must not see while they render.
    pub(super) fn agents_shown(&self, ui: &mut Ui<'_>) -> Rc<[AgentInfo]> {
        ui.local_mut("agents-shown", Rc::<[AgentInfo]>::default, |shown| {
            if shown.as_ref() != self.product.agents.as_slice() {
                *shown = self.product.agents.as_slice().into();
            }
            shown.clone()
        })
    }

    pub(super) fn open_settings(&mut self, page: String) {
        self.product.settings_page = Some(page);
        self.settings_opened();
    }

    pub(super) fn agents_page(&mut self, ui: &mut Ui<'_>) {
        let read_only = self.settings_read_only();
        intro(ui, assets::t("agents.intro"));
        let agents = self.agents_shown(ui);
        // A harness that is not here has no agent to talk to. It waits on the Harness page.
        let mut listed: Vec<_> = agents
            .iter()
            .filter(|agent| agent.installed || is_added_agent(&agent.id))
            .map(|agent| (!self.agent_enabled(&agent.id), agent))
            .collect();
        listed.sort_by_key(|(off, _)| *off);
        let mut open = None;
        group(ui, |ui| {
            for (index, (off, agent)) in listed.iter().enumerate() {
                if index > 0 {
                    item::separator(ui);
                }
                ui.key(&agent.id, |ui| {
                    if self.agent_row(ui, agent, *off) {
                        open = Some(agent.id.clone());
                    }
                });
            }
            if listed.is_empty() {
                empty(ui, "agents.none", "agents.noneHint");
            }
        });
        if let Some(id) = open {
            self.open_settings(format!("agents/{id}"));
        }
        if read_only {
            intro(ui, assets::t("settings.remoteReadOnly"));
        }
        self.add_agent_dialog(ui);
    }

    pub(super) fn agent_row(&self, ui: &mut Ui<'_>, agent: &AgentInfo, off: bool) -> bool {
        let needs_sign_in = !off && agent.auth.state == AuthState::Required;
        let mut line = Vec::new();
        if let Some(harness) = harness_name(&agent.id).filter(|name| !agent.name.contains(name)) {
            line.push(harness.to_owned());
        }
        let failed = agent.error.is_some() && !off;
        if !agent.installed {
            line.push(assets::t("settings.notInstalled").to_owned());
        } else if let Some(error) = agent.error.as_ref().filter(|_| !off) {
            line = vec![error.clone()];
        } else if needs_sign_in {
            line.push(services::lacks(&agent.id).to_owned());
        } else {
            line.extend(identity(agent).into_iter().map(str::to_owned));
            if let Some(provider) = &agent.auth.provider {
                line.push(assets::t("settings.via").replace("{provider}", provider));
            }
        }
        if line.is_empty() {
            line.extend(agent.version.clone());
        }
        let row = item::Row {
            mark: item::Mark::Agent(&agent.id),
            name: &agent.name,
            pill: off.then(|| assets::t("settings.disabled")),
            line: &line.join(" · "),
            note: "",
            failed,
            quiet: off,
            button: false,
        };
        item::row(ui, &row, |ui| {
            if needs_sign_in {
                let badge = if services::takes_services(&agent.id) {
                    "services.connect"
                } else {
                    "native.signInTitle"
                };
                ui.badge(assets::t(badge)).warning();
            } else if !off {
                self.tightest_limit(ui, agent);
            }
        })
    }
}

/// A quiet line under a page's title.
pub(super) fn intro(ui: &mut Ui<'_>, text: &str) {
    ui.column().w_fill().pl(4).pb(12).children(|ui| {
        ui.text(text)
            .text_size(12.5)
            .line_height(18)
            .muted()
            .w_fill();
    });
}

pub(super) fn empty(ui: &mut Ui<'_>, title: &'static str, hint: &'static str) {
    ui.column()
        .w_fill()
        .px(16)
        .py(26)
        .gap(4)
        .items_center()
        .children(|ui| {
            ui.text(assets::t(title)).font_medium().line_height(20);
            ui.text(assets::t(hint))
                .text_size(12.)
                .line_height(18)
                .muted();
        });
}
