//! Settings > MCP: the servers that Arco adds to agents, a market to find them in, and a page for
//! each. The host reads the agents' own files, tries the servers and has the accounts. All of this
//! is kept while its pages are open.
use super::*;
use crate::application::{Asked, answer};
use arco_proto::{
    harness_of,
    rpc::{McpCheckResult, McpFailure, McpHostResult, McpInvalid as Invalid, McpServer, Settings},
};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    sync::mpsc::{self, Receiver, TryRecvError},
};

mod account;
mod catalog;
mod editor;
mod installed;
mod logo;
mod market;
mod page;
mod persistence;
mod registry;
#[cfg(test)]
mod tests;
use catalog::Listing;
use installed::Installed;
use logo::Brand;
pub(super) use logo::Tile;
use persistence::{Change, Keys, Notice, Save};

const ICON: (&str, u32) = ("plug", 0x087f78);
/// The height of the lists' switch and of the search beside it.
const BAR: f32 = 32.;

type Outcome<T> = Result<T, &'static str>;

/// Runs something that can block, and wakes the window when it has an answer.
fn worker<T: Send + 'static>(
    ui: &Ui<'_>,
    task: impl FnOnce() -> Outcome<T> + Send + 'static,
) -> Receiver<Outcome<T>> {
    let wake = ui.waker();
    let (tx, rx) = mpsc::sync_channel(1);
    if std::thread::Builder::new()
        .name("mcp-worker".into())
        .spawn(move || {
            if tx.send(task()).is_ok() {
                wake.wake()
            }
        })
        .is_err()
    {
        ui.waker().wake()
    }
    rx
}

fn ready<T>(rx: &Receiver<Outcome<T>>) -> Option<Outcome<T>> {
    match rx.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(Err("MCP worker stopped")),
    }
}

/// Two entries of different agents are one server when only their switches differ.
fn same(a: &McpServer, b: &McpServer) -> bool {
    a.name == b.name
        && a.command == b.command
        && a.args == b.args
        && a.url == b.url
        && a.env_vars == b.env_vars
        && a.bearer_env == b.bearer_env
}

fn invalid(reason: Invalid) -> &'static str {
    match reason {
        Invalid::TooMany => "mcp.bad.tooMany",
        Invalid::Name => "mcp.bad.name",
        Invalid::Variable => "mcp.bad.variable",
        Invalid::CodeVariable => "mcp.bad.codeVariable",
        Invalid::Command => "mcp.bad.command",
        Invalid::Address => "mcp.bad.address",
    }
}

/// What went wrong, and what the program itself said about it.
fn failure_text(failure: &McpFailure) -> (String, &str) {
    let named = |key: &'static str, name: &str| assets::t(key).replace("{name}", name);
    let plain = |key: &'static str| assets::t(key).to_owned();
    match failure {
        McpFailure::Invalid(reason) => (plain(invalid(*reason)), ""),
        McpFailure::NoProgram(name) => (named("mcp.fail.noProgram", name), ""),
        McpFailure::NotAllowed => (plain("mcp.fail.notAllowed"), ""),
        McpFailure::MissingKey(name) => (named("mcp.fail.missingKey", name), ""),
        McpFailure::Unauthorized => (plain("mcp.fail.unauthorized"), ""),
        McpFailure::NotFound => (plain("mcp.fail.notFound"), ""),
        McpFailure::Unreachable => (plain("mcp.fail.unreachable"), ""),
        McpFailure::Timeout => (plain("mcp.fail.timeout"), ""),
        McpFailure::Closed(words) => (plain("mcp.fail.closed"), words),
        McpFailure::Protocol => (plain("mcp.fail.protocol"), ""),
    }
}

/// A name that agents accept, as close to the given one as possible.
fn safe_name(name: &str) -> String {
    let keep = |c: char| {
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
            c
        } else {
            '-'
        }
    };
    name.trim().chars().take(64).map(keep).collect()
}

/// The variable for the key of a server that only has an address.
fn token_variable(name: &str) -> String {
    let upper = safe_name(name).replace('-', "_").to_ascii_uppercase();
    let name = format!("{upper}_TOKEN");
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        format!("_{name}")
    } else {
        name
    }
}

/// An agent that takes servers from Arco.
#[derive(Default)]
struct Target {
    id: String,
    name: String,
    /// Its own configuration file, once the host has named it.
    path: String,
    /// The names in that file, which Arco must not use again. `None` until it was read.
    native: Option<Outcome<Vec<String>>>,
    servers: Vec<McpServer>,
}

impl Target {
    /// The agent has another server of this name.
    fn taken(&self, server: &McpServer) -> Notice {
        Notice {
            title: assets::t("mcp.sameName")
                .replace("{agent}", &self.name)
                .replace("{name}", &server.name),
            detail: String::new(),
        }
    }

    /// Whether the agent can get this server beside the `servers` that Arco gives it, or why not.
    fn takes(&self, server: &McpServer, servers: &[McpServer]) -> Result<(), Notice> {
        let named = |name: &String| name.eq_ignore_ascii_case(&server.name);
        match &self.native {
            None => Err(Notice::new("mcp.scanFirst")),
            Some(Err(_)) => Err(Notice {
                detail: self.path.clone(),
                ..Notice::new("mcp.ownFailed")
            }),
            Some(Ok(names)) if names.iter().any(named) => Err(self.taken(server)),
            Some(Ok(_)) => {
                let other = |known: &McpServer| named(&known.name) && !same(known, server);
                if servers.iter().any(other) {
                    Err(self.taken(server))
                } else {
                    Ok(())
                }
            }
        }
    }
}

/// A connection that was tried once to see whether it works.
struct Check {
    server: McpServer,
    state: Checked,
}

enum Checked {
    /// Not sent yet.
    Wanted,
    Running(Asked<McpCheckResult>),
    Done(Result<McpCheckResult, McpFailure>),
}

impl Check {
    /// Whether it still says something. A lost answer says nothing about the server.
    fn poll(&mut self, app: &mut Conversation) -> bool {
        match &mut self.state {
            Checked::Wanted => {
                let params = json!({"server": self.server});
                self.state = Checked::Running(app.ask("agents.checkMcp", params));
            }
            Checked::Running(asked) => match asked.poll() {
                None => {}
                Some(Ok(mut result)) => {
                    self.state = Checked::Done(result.failure.take().map_or(Ok(result), Err));
                }
                Some(Err(_)) => return false,
            },
            Checked::Done(_) => {}
        }
        true
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Added,
    Market,
}

/// What a page asks the rest of Arco to do.
enum Step {
    /// A page of the settings.
    Open(String),
    Link(String),
    /// The page of a sign-in.
    SignIn(String),
    Save(Box<Change>),
    /// Agents that use this server have to start again to see its new account.
    Restart(String),
    /// The user gave up this sign-in.
    Cancel(String),
    /// Why an agent did not get another account, for a user who left the page.
    Failed(String),
}

#[derive(Default)]
pub(crate) struct Center {
    revision: Option<u64>,
    /// The catalogue is read for one language.
    language: &'static str,
    settings: Settings,
    /// The core answers, and no change is on its way to it.
    idle: bool,
    targets: Vec<Target>,
    listings: Vec<Listing>,
    servers: Vec<Installed>,
    /// The variables that Arco has a key for, by the server's name in lower case.
    stored: BTreeMap<String, Vec<String>>,
    keys_asked: bool,
    /// The host's own files and programs have to be read.
    look: bool,
    host: Option<Asked<McpHostResult>>,
    connector: Option<McpServer>,
    /// The runners of packages that the host has.
    runners: Option<Vec<String>>,
    /// The environment variables that have a value there.
    variables: Vec<String>,
    save: Save,
    notice: Option<Notice>,
    /// The next server to check.
    wanted: Option<McpServer>,
    checks: Vec<Check>,
    accounts: account::Accounts,
    logos: logo::Logos,
    tab: Tab,
    search: String,
    market: market::Market,
    page: page::Page,
}

impl Conversation {
    /// Why there is nothing to manage here now.
    fn mcp_closed(&self) -> Option<&'static str> {
        if self.settings_read_only() {
            Some("settings.remoteReadOnly")
        } else if !self.product.settings_loaded && self.product.mcp.is_none() {
            Some("common.loading")
        } else {
            None
        }
    }

    /// The first page: what is added, or the market. Its head stays while they scroll.
    pub(super) fn mcp_home(&mut self, ui: &mut Ui<'_>, top: f32, gutter: f32) {
        if let Some(reason) = self.mcp_closed() {
            column(ui, gutter, |ui| {
                ui.column().w_fill().pt(top).children(|ui| {
                    section_title(ui, "MCP", ICON.0, ICON.1, |_| {});
                    agents::intro(ui, assets::t(reason));
                });
            });
            return;
        }
        self.with_mcp(ui, |center, ui, steps| {
            center.home(ui, top, gutter, steps);
        });
    }

    /// The page of a server, of one to add, or of the user's own.
    pub(super) fn mcp_page(&mut self, ui: &mut Ui<'_>, route: &str) {
        if let Some(reason) = self.mcp_closed() {
            agents::intro(ui, assets::t(reason));
            return;
        }
        self.with_mcp(ui, |center, ui, steps| center.page(ui, route, steps));
    }

    fn with_mcp(
        &mut self,
        ui: &mut Ui<'_>,
        draw: impl FnOnce(&mut Center, &mut Ui<'_>, &mut Vec<Step>),
    ) {
        let mut center = self.product.mcp.take().unwrap_or_default();
        let mut steps = Vec::new();
        center.sync(&self.product);
        if self.product.connected {
            center.poll(self, &mut steps);
        }
        draw(&mut center, ui, &mut steps);
        let ask = self.product.connected && !std::mem::replace(&mut center.keys_asked, true);
        center.keys_asked &= self.product.connected;
        self.product.mcp = Some(center);
        if ask {
            self.fetch("agents.mcpKeys", json!({}), "mcp-keys");
        }
        if !steps.is_empty() {
            ui.request_repaint();
        }
        self.take_mcp_steps(steps);
    }

    fn take_mcp_steps(&mut self, steps: Vec<Step>) {
        for step in steps {
            match step {
                Step::Open(page) => self.open_settings(page),
                Step::Link(link) => self.open_link(&link),
                Step::SignIn(page) => self.open_sign_in_page(&page),
                Step::Save(change) => self.save_mcp(*change),
                Step::Restart(server) => {
                    let params = json!({"server": server, "keys": {}});
                    self.fetch("agents.setMcpKeys", params, "mcp-restart");
                }
                Step::Cancel(id) => {
                    self.fetch("agents.cancelMcpSignIn", json!({"id": id}), "ignore");
                }
                Step::Failed(words) if !self.mcp_open() => self.report(words),
                Step::Failed(_) => {}
            }
        }
    }

    fn mcp_open(&self) -> bool {
        let page = self.product.settings_page.as_deref().unwrap_or_default();
        page.split('/').next() == Some("mcp")
    }

    /// Lets go of everything here once its pages are closed. A change and a sign-in go on without
    /// them, and the agents that use the server still have to see its new account.
    pub(crate) fn release_mcp(&mut self) {
        let Some(mut center) = self.product.mcp.take() else {
            return;
        };
        let mut steps = Vec::new();
        if self.product.connected && center.accounts.changing() {
            center.accounts.poll(self, &mut steps);
        }
        if self.mcp_open() || center.saving() || center.accounts.changing() {
            self.product.mcp = Some(center);
        }
        self.take_mcp_steps(steps);
    }
}

/// The column that every settings page shares.
fn column(ui: &mut Ui<'_>, gutter: f32, content: impl FnOnce(&mut Ui<'_>)) {
    ui.column()
        .w_fill()
        .max_w(756)
        .self_center()
        .px(gutter)
        .gap(0)
        .children(content);
}

impl Center {
    fn supports(&self, target: &Target, server: &McpServer) -> bool {
        matches!(harness_of(&target.id), "codex" | "claude")
            || self
                .connector
                .as_ref()
                .is_some_and(|connector| same(connector, server))
    }

    pub(crate) fn signing_in(&self) -> bool {
        self.accounts.signing_in()
    }

    /// Takes over settings and agents that changed since the last frame.
    fn sync(&mut self, product: &crate::application::Product) {
        self.idle = product.connected && product.settings_loaded && !self.saving();
        let language = assets::current_language();
        if self.listings.is_empty() || self.language != language {
            self.language = language;
            self.listings = catalog::listings(language.starts_with("zh"));
            self.revision = None;
        }
        let revision = product.revisions.get("settings").copied();
        let revision = revision.unwrap_or_default();
        let connector = self.connector.is_some();
        let agents = product.agents.iter().filter(|agent| {
            let config = &product.settings["agents"][&agent.id];
            agent.installed && (connector || config["enabled"] != false)
                || config["mcpServers"]
                    .as_array()
                    .is_some_and(|servers| !servers.is_empty())
        });
        if self.revision == Some(revision)
            && self
                .targets
                .iter()
                .map(|target| (&target.id, &target.name))
                .eq(agents.clone().map(|agent| (&agent.id, &agent.name)))
        {
            return;
        }

        let settings = Settings::deserialize(&product.settings).unwrap_or_default();
        // An agent with another folder also has another configuration file.
        fn folders(
            settings: &Settings,
        ) -> impl Iterator<Item = (&String, &BTreeMap<String, String>)> {
            settings
                .agents
                .iter()
                .filter_map(|(id, agent)| (!agent.env.is_empty()).then_some((id, &agent.env)))
        }
        let moved = !folders(&settings).eq(folders(&self.settings));
        if moved {
            self.scan_again();
        }
        // Removing the last server can also take a disabled agent off the target list.
        if self.targets.iter().any(|target| {
            let config = settings.agents.get(&target.id);
            let next = config.and_then(|c| c.mcp_servers.as_ref());
            target.servers.len() > next.map_or(0, Vec::len)
        }) {
            self.keys_asked = false;
        }
        self.look |= self.runners.is_none() && self.host.is_none();
        self.revision = Some(revision);
        self.settings = settings;
        let mut before = std::mem::take(&mut self.targets);
        for agent in agents {
            let config = self.settings.agents.get_mut(&agent.id);
            let servers = config
                .and_then(|c| c.mcp_servers.take())
                .unwrap_or_default();
            let known = before.iter_mut().find(|target| target.id == agent.id);
            let (path, native) = known
                .map(|target| (std::mem::take(&mut target.path), target.native.take()))
                .unwrap_or_default();
            self.look |= native.is_none();
            self.targets.push(Target {
                id: agent.id.clone(),
                name: agent.name.clone(),
                servers,
                path,
                native,
            });
        }
        self.accounts.sync(&self.targets, moved);
        self.page.looked = false;
        self.rebuild();
        self.checks
            .retain(|check| self.servers.iter().any(|s| same(&s.server, &check.server)));
    }

    fn rebuild(&mut self) {
        let bundled = |listing: &Listing| {
            let connector = self.connector.as_ref();
            connector.is_none_or(|connector| connector.name != listing.id)
        };
        self.listings.retain(bundled);
        if let Some(connector) = self.connector.clone() {
            let zh = self.language.starts_with("zh");
            let listing = catalog::connector_listing(connector, zh);
            self.listings.push(listing);
        }
        self.servers = installed::merge(&self.targets, &self.listings, |server, variable| {
            self.has_value(&server.name, variable)
        });
        self.market.stale();
    }

    fn poll(&mut self, app: &mut Conversation, steps: &mut Vec<Step>) {
        if std::mem::take(&mut self.look) {
            self.host = Some(app.ask("agents.mcpHost", json!({})));
        }
        match answer(&mut self.host) {
            Some(Ok(host)) => self.read(host),
            Some(Err(_)) => {
                for target in &mut self.targets {
                    target.native.get_or_insert(Err("Host did not answer"));
                }
            }
            None => {}
        }
        if self.idle
            && let Some(server) = self.wanted.take()
        {
            self.check_connection(&server);
        }
        self.checks.retain_mut(|check| check.poll(app));
        self.accounts.poll(app, steps);
        if self.market.registry.poll() {
            self.market.stale();
        }
    }

    /// Takes over what the host found in its own files and programs.
    fn read(&mut self, mut host: McpHostResult) {
        for target in &mut self.targets {
            let found = host
                .agents
                .iter_mut()
                .find(|agent| agent.agent_id == target.id);
            if let Some(agent) = found {
                target.path = std::mem::take(&mut agent.path);
                target.native = Some(agent.names.take().ok_or("The file cannot be read"));
            } else {
                // An agent that is new to the host has no file yet.
                target.path.clear();
                target.native = Some(Ok(Vec::new()));
            }
        }
        self.runners = Some(host.runners);
        self.variables = host.variables;
        if let Some(old) = self.connector.take() {
            self.listings.retain(|listing| listing.id != old.name);
        }
        self.connector = host.connector;
        // The list of servers to add can have one more, and fewer can lack a key.
        self.rebuild();
    }

    fn scan_again(&mut self) {
        for target in &mut self.targets {
            target.native = None;
        }
        self.look = true;
    }

    /// Has the host connect once and list the tools.
    fn check_connection(&mut self, server: &McpServer) {
        self.checks.retain(|check| !same(&check.server, server));
        self.checks.push(Check {
            server: server.clone(),
            state: Checked::Wanted,
        });
    }

    fn checked(&self, server: &McpServer) -> Option<&Checked> {
        let mut checks = self.checks.iter();
        let check = checks.find(|check| same(&check.server, server))?;
        Some(&check.state)
    }

    /// Windows does not tell the case of such a name apart, and no other host is misled by that.
    fn set_on_host(&self, variable: &str) -> bool {
        let mut known = self.variables.iter();
        known.any(|name| name.eq_ignore_ascii_case(variable))
    }

    fn has_value(&self, server: &str, variable: &str) -> bool {
        has_key(&self.stored, server, variable) || self.set_on_host(variable)
    }

    fn home(&mut self, ui: &mut Ui<'_>, top: f32, gutter: f32, steps: &mut Vec<Step>) {
        // A page that the user left does not call them back.
        self.page = page::Page::default();
        column(ui, gutter, |ui| {
            ui.column().w_fill().pt(top).children(|ui| {
                section_title(ui, "MCP", ICON.0, ICON.1, |ui| {
                    if Conversation::settings_action(ui, "plus", "mcp.addOwn", true) {
                        steps.push(Step::Open("mcp/new".into()));
                    }
                });
                self.bar(ui);
                if self.tab == Tab::Market {
                    self.market.groups(ui);
                }
            });
        });
        match self.tab {
            Tab::Added => {
                ui.scroll().fill().children(|ui| {
                    column(ui, gutter, |ui| {
                        self.installed(ui, steps);
                        ui.column().h(32).children(|_| {});
                    });
                });
            }
            Tab::Market => self.browse(ui, gutter, steps),
        }
    }

    /// The two lists, and a search in the one that is shown.
    fn bar(&mut self, ui: &mut Ui<'_>) {
        let room = content_width(ui, 0.);
        let added = match self.servers.len() {
            0 => assets::t("mcp.added").to_owned(),
            count => format!("{} {count}", assets::t("mcp.added")),
        };
        ui.row()
            .w_fill()
            .pb(14)
            .gap(10)
            .flex_wrap()
            .items_center()
            .children(|ui| {
                let mut theme = choice_theme(ui);
                theme.control_height = BAR;
                ui.with_theme(theme, |ui| {
                    ui.segmented(&mut self.tab)
                        .inset(2.)
                        .aria_label("MCP")
                        .children(|group| {
                            group.item(Tab::Added, &added);
                            group.item(Tab::Market, assets::t("mcp.market"));
                        });
                });
                let ink = ui.theme().muted_foreground;
                let icon = assets::icon_color_at(ui, "search", false, ink, 14.);
                let mut theme = control_theme(ui);
                theme.control_height_sm = BAR;
                theme.radius_sm = 9.;
                let input = ui.with_theme(theme, |ui| {
                    let width = if room < 420. { room } else { 200. };
                    ui.column().w_fill().min_w(width).children(|ui| {
                        ui.text_input(&mut self.search)
                            .small()
                            .w_fill()
                            .icon(&icon)
                            .clearable()
                            .placeholder(assets::t("mcp.search"))
                            .aria_label(assets::t("mcp.search"))
                            .response()
                    })
                });
                if self.tab == Tab::Market {
                    self.market
                        .search_box(ui, &self.search, input.changed(), input.submitted());
                } else {
                    self.market.stop_search();
                }
            });
    }
}

fn has_key(stored: &BTreeMap<String, Vec<String>>, server: &str, variable: &str) -> bool {
    let known = stored.get(&server.to_ascii_lowercase());
    known.is_some_and(|names| names.iter().any(|name| name == variable))
}

/// What went wrong, above the page it went wrong on.
fn notice(ui: &mut Ui<'_>, notice: Option<&Notice>) {
    if let Some(notice) = notice {
        group(ui, |ui| {
            ui.column().w_fill().px(16).py(12).children(|ui| {
                item::failure(ui, &notice.title, &notice.detail);
            });
        });
    }
}

/// The title of a section, with something to do about it at its end.
fn heading(ui: &mut Ui<'_>, title: &str, end: impl FnOnce(&mut Ui<'_>)) {
    ui.row()
        .w_fill()
        .min_h(26)
        .pl(4)
        .pb(6)
        .gap(8)
        .items_center()
        .children(|ui| {
            ui.text(title)
                .text_size(13.)
                .line_height(19)
                .font_semibold()
                .w_fill();
            end(ui);
        });
}
