//! The page of one server: which agents use it, its keys, its sign-in and its tools. A server that
//! was not added yet shows the same before anything is saved or started.
use super::*;
use account::Act;
use arco_proto::rpc::McpAccountState as State;
use catalog::{Key, Way};
use editor::{Editor, Entry, Kind, Variable};

/// Tools that show without being asked for.
const FEW_TOOLS: usize = 8;
const REMOVE: &str = "mcp-remove";

/// What the user does on the open page. Another page starts afresh.
#[derive(Default)]
pub(super) struct Page {
    pub route: String,
    /// Keys as they are typed, by variable.
    pub typed: BTreeMap<String, String>,
    /// The agents that get a new server, by id. Before the user chooses, all that can take it.
    chosen: Option<Vec<String>>,
    /// Which of several ways to connect.
    way: usize,
    all_tools: bool,
    /// The user tried to go on without a key that is needed.
    short: bool,
    pub editor: Option<Editor>,
    /// Where to go once a change is made.
    pub leave_to: Option<String>,
    /// The active agents of this page have been checked against the current settings.
    pub looked: bool,
}

/// A row for an agent.
struct Use {
    target: usize,
    on: bool,
    /// Why the agent cannot have the server.
    blocked: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Quiet,
    Good,
    Bad,
}

impl Center {
    pub(super) fn page(&mut self, ui: &mut Ui<'_>, route: &str, steps: &mut Vec<Step>) {
        if self.page.route != route {
            self.page = Page {
                route: route.to_owned(),
                ..Page::default()
            };
            if self.idle {
                self.notice = None;
            }
        }
        if let Some(page) = self.page.leave_to.take() {
            steps.push(Step::Open(page));
        }
        let (kind, rest) = route.split_once('/').unwrap_or((route, ""));
        let shown = match kind {
            "new" => {
                self.editor_page(ui, None, steps);
                true
            }
            "market" => match self.listings.iter().find(|listing| listing.id == rest) {
                Some(listing) => {
                    let listing = listing.clone();
                    self.listing_page(ui, &listing, steps);
                    true
                }
                None => false,
            },
            "registry" => {
                let mut found = self.market.registry.found.iter();
                let listing = found.find(|listing| listing.id == rest).cloned();
                if let Some(listing) = &listing {
                    self.listing_page(ui, listing, steps);
                }
                listing.is_some()
            }
            "server" | "edit" => match self.at(rest) {
                Some(at) if kind == "edit" => {
                    self.editor_page(ui, Some(at), steps);
                    true
                }
                Some(at) => {
                    self.server_page(ui, at, steps);
                    true
                }
                None => false,
            },
            _ => false,
        };
        // It was removed here or by another client. Changes under way still need their page.
        if !shown && !self.saving() {
            steps.push(Step::Open("mcp".into()));
        }
    }

    /// The server that a route names by an agent and its own name.
    fn at(&self, route: &str) -> Option<usize> {
        let (agent, name) = route.split_once('/')?;
        self.servers.iter().position(|server| {
            server.server.name == name
                && server
                    .uses
                    .iter()
                    .any(|(at, _)| self.targets[*at].id == agent)
        })
    }

    // -- A server to add ------------------------------------------------------------------------

    fn listing_page(&mut self, ui: &mut Ui<'_>, listing: &Listing, steps: &mut Vec<Step>) {
        if let Some(server) = market::added(&self.servers, listing) {
            // A change that is under way opens the page itself.
            if !self.saving() {
                steps.push(Step::Open(server.route(&self.targets)));
            }
        }
        let way = listing.ways.get(self.page.way).or(listing.ways.first());
        let way = way.cloned();
        let uses = way.as_ref().map(|way| self.uses_of_new(&way.server));
        let uses = uses.unwrap_or_default();
        let tile = self.logos.tile(ui, &listing.brand, 46.);
        let line = maker_line(listing, way.as_ref().map(|way| &way.server));
        let (mut add, saving) = (false, self.saving());
        let ready = self.idle && way.is_some() && uses.iter().any(|used| used.on);
        let mark = item::Mark::Tile(&tile);
        if item::header(ui, "MCP", mark, &listing.name, &line, |ui| {
            website(ui, &listing.site, steps);
            if way.is_none() {
                return;
            }
            if saving {
                crate::activity::loading(ui, 15.);
            }
            let button = ui.button(assets::t("mcp.add")).primary().small();
            add = button.disabled(!ready).clicked();
        }) {
            steps.push(Step::Open("mcp".into()));
        }
        about(ui, &listing.detail);
        notice(ui, self.notice.as_ref());
        let Some(way) = way else {
            agents::intro(ui, assets::t("mcp.unsupported"));
            return;
        };
        if !listing.official {
            // Only the catalogue knows who stands behind a server.
            let known = listing.group.is_some();
            let text = if known {
                "mcp.community"
            } else {
                "mcp.unchecked"
            };
            warning(ui, assets::t(text));
        }
        self.use_group(ui, None, &uses, steps);
        self.keys_group(ui, &way.server, &way.keys, None, steps);
        self.connection_group(ui, listing, &way.server, None, steps);
        if add {
            self.add(&way, &uses, steps);
        }
    }

    fn uses_of_new(&self, server: &McpServer) -> Vec<Use> {
        let row = |(at, target): (usize, &Target)| {
            // While its own file is read, an agent is not refused yet.
            let blocked = target.native.as_ref();
            let blocked = blocked.and_then(|_| target.takes(server, &target.servers).err());
            let chosen = self.page.chosen.as_ref();
            let chosen = chosen.map_or_else(
                || {
                    self.settings
                        .agents
                        .get(&target.id)
                        .is_none_or(|cfg| cfg.enabled)
                },
                |chosen| chosen.contains(&target.id),
            );
            Use {
                target: at,
                on: chosen && blocked.is_none(),
                blocked: blocked.map(|notice| notice.title),
            }
        };
        self.targets
            .iter()
            .enumerate()
            .filter(|(_, target)| self.supports(target, server))
            .map(row)
            .collect()
    }

    fn add(&mut self, way: &Way, uses: &[Use], steps: &mut Vec<Step>) {
        let mut server = way.server.clone();
        let mut values = BTreeMap::new();
        for key in &way.keys {
            let typed = self.page.typed.get(&key.variable);
            let typed = typed.map(|typed| typed.trim()).unwrap_or_default();
            if !typed.is_empty() {
                values.insert(key.variable.clone(), typed.to_owned());
            }
            let known = !typed.is_empty() || self.has_value(&server.name, &key.variable);
            if !known && !key.optional {
                self.page.short = true;
                return;
            }
            let named = arco_core::mcp::variables(&server).any(|name| *name == key.variable);
            if known && !named {
                server.env_vars.push(key.variable.clone());
            }
        }
        let entry = Entry { server, values };
        let chosen: Vec<_> = uses.iter().filter(|used| used.on).collect();
        self.add_entries(&[entry], &chosen, steps);
    }

    /// Gives servers to agents. Their keys go along, all under the name of their own server.
    fn add_entries(&mut self, entries: &[Entry], chosen: &[&Use], steps: &mut Vec<Step>) {
        let [entry, others @ ..] = entries else {
            return;
        };
        let mut change = Change {
            from: self.page.route.clone(),
            ..Change::default()
        };
        for used in chosen {
            let target = &self.targets[used.target];
            let mut servers = target.servers.clone();
            servers.extend(entries.iter().map(|entry| entry.server.clone()));
            change.servers.insert(target.id.clone(), servers);
        }
        let agent = chosen.first().map(|used| &self.targets[used.target].id);
        let agent = agent.map_or("", String::as_str);
        change.open = Some(if others.is_empty() {
            installed::route(agent, &entry.server.name)
        } else {
            "mcp".into()
        });
        change.check = others.is_empty().then(|| entry.server.clone());
        for entry in entries.iter().filter(|entry| !entry.values.is_empty()) {
            change.keys.push(Keys {
                server: entry.server.name.clone(),
                values: entry.values.clone(),
            });
        }
        steps.push(Step::Save(Box::new(change)));
    }

    // -- A server that is there -----------------------------------------------------------------

    fn server_page(&mut self, ui: &mut Ui<'_>, at: usize, steps: &mut Vec<Step>) {
        let server = &self.servers[at];
        let listing = server.listing.map(|at| self.listings[at].clone());
        let config = server.server.clone();
        let (title, on) = (server.title.clone(), server.on());
        let brand = server.brand.clone();
        let uses = self.uses_of(at);
        let keys = self.keys_of(&config, listing.as_ref());
        let signs_in = self.signs_in(&config, listing.as_ref());
        if signs_in && on && !std::mem::replace(&mut self.page.looked, true) {
            for used in uses.iter().filter(|used| used.on) {
                let agent = &self.targets[used.target].id;
                if self.accounts.get(&config, agent).is_none() {
                    self.accounts.start(&config, agent, Act::Look);
                    ui.request_repaint();
                }
            }
        }
        let tile = self.logos.tile(ui, &brand, 46.);
        let unlisted = Listing {
            by: installed::place(&config),
            official: true,
            ..Listing::default()
        };
        let line = maker_line(listing.as_ref().unwrap_or(&unlisted), Some(&config));
        let saving = self.saving();
        if item::header(ui, "MCP", item::Mark::Tile(&tile), &title, &line, |ui| {
            if saving {
                crate::activity::loading(ui, 15.);
            }
            website(
                ui,
                listing.as_ref().map_or("", |listing| &listing.site),
                steps,
            );
        }) {
            steps.push(Step::Open("mcp".into()));
        }
        if let Some(listing) = &listing {
            about(ui, &listing.detail);
        }
        notice(ui, self.notice.as_ref());
        self.use_group(ui, Some((&config, signs_in)), &uses, steps);
        self.keys_group(ui, &config, &keys, Some(&config.name), steps);
        let unlisted = listing.unwrap_or(unlisted);
        self.connection_group(ui, &unlisted, &config, Some(signs_in), steps);
        self.tools_group(ui, &config);
        self.manage_group(ui, at, steps);
        self.remove_dialog(ui, at, &title, steps);
    }

    fn uses_of(&self, at: usize) -> Vec<Use> {
        let server = &self.servers[at];
        let row = |(at, target): (usize, &Target)| {
            let used = server.uses.iter().find(|(used, _)| *used == at);
            let on = used.is_some_and(|(_, on)| *on);
            let refused = || {
                let refused = target.takes(&server.server, &target.servers).err();
                refused.map(|notice| notice.title)
            };
            Use {
                target: at,
                on,
                blocked: (!on && target.native.is_some()).then(refused).flatten(),
            }
        };
        self.targets
            .iter()
            .enumerate()
            .filter(|(at, target)| {
                self.supports(target, &server.server) || server.uses.iter().any(|(i, _)| i == at)
            })
            .map(row)
            .collect()
    }

    /// The keys of an installed server: those of its entry that it reads, and the rest by name.
    fn keys_of(&self, server: &McpServer, listing: Option<&Listing>) -> Vec<Key> {
        let known = listing.into_iter().flat_map(|listing| &listing.ways);
        let known: Vec<_> = known.flat_map(|way| &way.keys).collect();
        arco_core::mcp::variables(server)
            .map(|name| {
                let key = known.iter().find(|key| key.variable == *name);
                key.map_or_else(
                    || Key {
                        variable: name.clone(),
                        label: name.clone(),
                        ..Key::default()
                    },
                    |key| Key::clone(key),
                )
            })
            .collect()
    }

    /// Whether the server is one that an agent signs in to.
    pub(super) fn signs_in(&self, server: &McpServer, listing: Option<&Listing>) -> bool {
        if server.url.is_empty() || !server.bearer_env.is_empty() {
            return false;
        }
        let refused = matches!(
            self.checked(server),
            Some(Checked::Done(Err(McpFailure::Unauthorized)))
        );
        let known = self.accounts.of(server).next().is_some();
        refused || known || listing.is_some_and(|listing| listing.sign_in)
    }

    // -- The parts of a page --------------------------------------------------------------------

    /// The agents. `installed` has the server, and whether agents sign in to it.
    fn use_group(
        &mut self,
        ui: &mut Ui<'_>,
        installed: Option<(&McpServer, bool)>,
        uses: &[Use],
        steps: &mut Vec<Step>,
    ) {
        sub_title(ui, assets::t("mcp.usedBy"), false);
        let mut switched = None;
        let mut act = None;
        let idle = self.idle;
        group(ui, |ui| {
            for (index, used) in uses.iter().enumerate() {
                if index > 0 {
                    row_divider(ui);
                }
                let target = &self.targets[used.target];
                let account = installed
                    .filter(|(_, signs_in)| *signs_in && used.on)
                    .map(|(server, _)| self.accounts.get(server, &target.id));
                let line = used.blocked.clone().map(|text| (text, Tone::Quiet));
                let line = line.or_else(|| {
                    self.settings
                        .agents
                        .get(&target.id)
                        .filter(|cfg| !cfg.enabled)
                        .map(|_| (assets::t("settings.disabled").to_owned(), Tone::Quiet))
                });
                let line = line.or_else(|| account.and_then(account_line));
                ui.key(&target.id, |ui| {
                    agent_row(ui, target, line, |ui| {
                        if let Some(account) = account {
                            act = account_buttons(ui, account, steps)
                                .map(|act| (target.id.clone(), act))
                                .or(act.take());
                        }
                        let mut on = used.on;
                        ui.row()
                            .disabled(!idle || used.blocked.is_some())
                            .children(|ui| {
                                if toggle(ui, &mut on, &target.name) {
                                    switched = Some((used.target, on));
                                }
                            });
                    });
                });
            }
            if uses.is_empty() {
                agents::empty(ui, "mcp.noAgents", "mcp.noAgentsHint");
            }
        });
        if let Some((at, on)) = switched {
            match installed {
                Some((server, _)) => {
                    steps.push(Step::Save(Box::new(self.switched(server, at, on))))
                }
                None => {
                    let on_now = uses.iter().filter(|used| used.on && used.target != at);
                    let mut chosen: Vec<_> = on_now
                        .map(|used| self.targets[used.target].id.clone())
                        .collect();
                    if on {
                        chosen.push(self.targets[at].id.clone());
                    }
                    self.page.chosen = Some(chosen);
                    ui.request_repaint();
                }
            }
        }
        if let (Some((agent, act)), Some((server, _))) = (act, installed) {
            match act {
                Some(act) => self.accounts.start(server, &agent, act),
                None => {
                    let ended = self.accounts.cancel(server, &agent);
                    steps.extend(ended.map(Step::Cancel));
                }
            }
            ui.request_repaint();
        }
    }

    /// The server on or off for one agent. An agent that does not have it yet gets it.
    fn switched(&self, server: &McpServer, at: usize, on: bool) -> Change {
        let target = &self.targets[at];
        let mut servers = target.servers.clone();
        match servers.iter_mut().find(|known| same(known, server)) {
            Some(known) => known.enabled = on,
            None => servers.push(McpServer {
                enabled: on,
                ..server.clone()
            }),
        }
        Change {
            from: self.page.route.clone(),
            servers: [(target.id.clone(), servers)].into(),
            ..Change::default()
        }
    }

    /// `installed` names a server whose keys are saved from here. Otherwise they go with it.
    fn keys_group(
        &mut self,
        ui: &mut Ui<'_>,
        server: &McpServer,
        keys: &[Key],
        installed: Option<&str>,
        steps: &mut Vec<Step>,
    ) {
        if keys.is_empty() {
            return;
        }
        sub_title(ui, assets::t("mcp.keys"), false);
        let mut save = None;
        group(ui, |ui| {
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    row_divider(ui);
                }
                let state = if has_key(&self.stored, &server.name, &key.variable) {
                    KeyState::Stored
                } else if self.set_on_host(&key.variable) {
                    KeyState::System
                } else if key.optional {
                    KeyState::Optional
                } else {
                    let typed = self.page.typed.get(&key.variable);
                    let empty = typed.is_none_or(|typed| typed.trim().is_empty());
                    KeyState::Needed {
                        loud: empty && (installed.is_some() || self.page.short),
                    }
                };
                let typed = self.page.typed.entry(key.variable.clone()).or_default();
                let idle = self.idle;
                let done = ui.key(&key.variable, |ui| {
                    ui.column()
                        .w_fill()
                        .disabled(!idle)
                        .children(|ui| key_row(ui, key, state, typed, installed.is_some(), steps))
                });
                if let Some(value) = done {
                    save = Some((key.variable.clone(), value));
                }
            }
        });
        agents::intro(ui, assets::t("mcp.keysHint"));
        if let (Some((variable, value)), Some(name)) = (save, installed) {
            let check = (!value.is_empty()).then(|| server.clone());
            steps.push(Step::Save(Box::new(Change {
                from: self.page.route.clone(),
                keys: vec![Keys {
                    server: name.to_owned(),
                    values: [(variable, value)].into(),
                }],
                check,
                ..Change::default()
            })));
        }
    }

    /// Where the server is and whether it answers. `installed` says whether agents sign in to it.
    fn connection_group(
        &mut self,
        ui: &mut Ui<'_>,
        listing: &Listing,
        server: &McpServer,
        installed: Option<bool>,
        steps: &mut Vec<Step>,
    ) {
        sub_title(ui, assets::t("mcp.connection"), false);
        let mut check = false;
        group(ui, |ui| {
            if installed.is_none() && listing.ways.len() > 1 {
                way_row(ui, &listing.ways, &mut self.page.way);
                row_divider(ui);
            }
            if server.url.is_empty() {
                let line = editor::join(&server.command, &server.args);
                fact(ui, assets::t("mcp.command"), &line);
                self.runner_row(ui, &server.command, steps);
            } else {
                fact(ui, assets::t("mcp.address"), &server.url);
            }
            match installed {
                None if listing.sign_in => {
                    row_divider(ui);
                    row_with(
                        ui,
                        |ui| label(ui, assets::t("mcp.account")),
                        Some(assets::t("mcp.signInAfter")),
                        |_| {},
                    );
                }
                None => {}
                Some(signs_in) => {
                    row_divider(ui);
                    check = self.status_row(ui, server, signs_in);
                }
            }
        });
        if check {
            self.check_connection(server);
            ui.request_repaint();
        }
    }

    /// Says when the program that runs a package is not on this computer.
    fn runner_row(&self, ui: &mut Ui<'_>, command: &str, steps: &mut Vec<Step>) {
        let program = catalog::program(command);
        let (name, link) = match program {
            "npx" => ("Node.js", "https://nodejs.org/"),
            "uvx" => (
                "uv",
                "https://docs.astral.sh/uv/getting-started/installation/",
            ),
            _ => return,
        };
        let known = self.runners.as_ref();
        if known.is_none_or(|known| known.iter().any(|name| name == program)) {
            return;
        }
        row_divider(ui);
        let text = assets::t("mcp.needsProgram").replace("{name}", name);
        row_layout(
            ui,
            false,
            None,
            |ui| {
                ui.text(&text)
                    .line_height(20)
                    .text_color(crate::work_header::token("errorForeground"))
                    .w_fill();
            },
            None,
            |ui| {
                let button = ui.button(assets::t("mcp.howToInstall")).outline().small();
                if button.clicked() {
                    steps.push(Step::Link(link.into()));
                }
            },
        );
    }

    fn status_row(&self, ui: &mut Ui<'_>, server: &McpServer, signs_in: bool) -> bool {
        let state = self.checked(server);
        let running = matches!(state, Some(Checked::Wanted | Checked::Running(_)));
        let count = |n: usize| assets::t("mcp.works").replace("{n}", &n.to_string());
        let mut detail = String::new();
        let (text, tone) = match state {
            None => (assets::t("mcp.checkHint").to_owned(), Tone::Quiet),
            Some(Checked::Wanted | Checked::Running(_)) => {
                (assets::t("mcp.checking").to_owned(), Tone::Quiet)
            }
            Some(Checked::Done(Ok(report))) => {
                match report.tunnel {
                    Some(true) => assets::t("mcp.tunnelOpen").clone_into(&mut detail),
                    Some(false) => assets::t("mcp.tunnelClosed").clone_into(&mut detail),
                    None if report.cleanup_failed => {
                        assets::t("mcp.notReleased").clone_into(&mut detail);
                    }
                    None => {}
                }
                (count(report.tools.len()), Tone::Good)
            }
            // The agents have the account, so Arco's own attempt has to be refused.
            Some(Checked::Done(Err(McpFailure::Unauthorized))) if signs_in => {
                (assets::t("mcp.reachable").to_owned(), Tone::Quiet)
            }
            Some(Checked::Done(Err(failure))) => {
                let (text, words) = failure_text(failure);
                words.clone_into(&mut detail);
                (text, Tone::Bad)
            }
        };
        let mut clicked = false;
        row_layout(
            ui,
            true,
            None,
            |ui| {
                label(ui, assets::t("mcp.status"));
                tinted(ui, &text, tone);
                if !detail.is_empty() {
                    ui.text(&detail)
                        .text_size(12.)
                        .line_height(17)
                        .muted()
                        .w_fill()
                        .selectable();
                }
            },
            None,
            |ui| {
                if running {
                    crate::activity::loading(ui, 15.);
                } else {
                    clicked = ui
                        .button(assets::t("mcp.check"))
                        .outline()
                        .small()
                        .clicked();
                }
            },
        );
        clicked
    }

    fn tools_group(&mut self, ui: &mut Ui<'_>, server: &McpServer) {
        let report = match self.checked(server) {
            Some(Checked::Done(Ok(report))) => Some(&report.tools),
            _ => None,
        };
        // An agent that is signed in can name the tools that Arco cannot see.
        let mut accounts = self.accounts.of(server);
        let named = accounts.find(|account| !account.tools.is_empty());
        let named = named.map(|account| &account.tools);
        let tool = |at: usize| match (report, named) {
            (Some(tools), _) => (tools[at].name.as_str(), tools[at].detail.as_str()),
            (None, Some(names)) => (names[at].as_str(), ""),
            (None, None) => ("", ""),
        };
        let count = report.map_or_else(|| named.map_or(0, Vec::len), Vec::len);
        if count == 0 {
            return;
        }
        let title = format!("{}  {count}", assets::t("mcp.tools"));
        sub_title(ui, &title, false);
        let height = if report.is_some() { 50. } else { 34. };
        let all = self.page.all_tools || count <= FEW_TOOLS;
        let mut more = false;
        group(ui, |ui| {
            if all && count > FEW_TOOLS + 4 {
                // A server can have hundreds. Only those in view are built.
                ui.list(count)
                    .row_height_px(height)
                    .h(height * 9.5)
                    .show(|ui, at| tool_row(ui, tool(at), height, at > 0));
                return;
            }
            for at in 0..if all { count } else { FEW_TOOLS } {
                tool_row(ui, tool(at), height, at > 0);
            }
            if !all {
                row_divider(ui);
                let label = assets::t("mcp.allTools").replace("{n}", &count.to_string());
                ui.row().w_fill().p(6).justify_center().children(|ui| {
                    let mut theme = control_theme(ui);
                    theme.foreground = theme.muted_foreground;
                    more = ui.with_theme(theme, |ui| ui.button(&label).ghost().small().clicked());
                });
            }
        });
        if more {
            self.page.all_tools = true;
            ui.request_repaint();
        }
    }

    fn manage_group(&mut self, ui: &mut Ui<'_>, at: usize, steps: &mut Vec<Step>) {
        let idle = self.idle;
        group(ui, |ui| {
            row_with(
                ui,
                |ui| label(ui, assets::t("mcp.editTitle")),
                Some(assets::t("mcp.editHint")),
                |ui| {
                    if ui
                        .button(assets::t("services.edit"))
                        .outline()
                        .small()
                        .clicked()
                    {
                        let route = self.servers[at].route(&self.targets);
                        steps.push(Step::Open(route.replacen("/server/", "/edit/", 1)));
                    }
                },
            );
            row_divider(ui);
            row_with(
                ui,
                |ui| label(ui, assets::t("mcp.remove")),
                Some(assets::t("mcp.removeHint")),
                |ui| {
                    ui.row().disabled(!idle).children(|ui| {
                        if danger_outline(ui, assets::t("composer.removeAttachment")) {
                            ui.open_dialog(REMOVE);
                        }
                    });
                },
            );
        });
    }

    fn remove_dialog(&mut self, ui: &mut Ui<'_>, at: usize, title: &str, steps: &mut Vec<Step>) {
        if !ui.is_dialog_open(REMOVE) {
            return;
        }
        let (mut remove, mut cancel) = (false, false);
        ui.dialog(REMOVE)
            .title(assets::t("mcp.removeConfirm").replace("{name}", title))
            .w(DIALOG_WIDTH)
            .children(|ui| {
                ui.text(assets::t("mcp.removeHint")).muted().w_fill();
                dialog_footer(ui, |ui| {
                    cancel = ui.button(assets::t("common.cancel")).ghost().clicked();
                    remove = ui
                        .button(assets::t("composer.removeAttachment"))
                        .danger()
                        .clicked();
                });
            });
        if remove || cancel {
            ui.close_dialog(REMOVE);
        }
        if remove {
            steps.push(Step::Save(Box::new(self.removed(at))));
        }
    }

    /// The core forgets keys with the last server of that name. A later delete could hit a new one.
    fn removed(&self, at: usize) -> Change {
        let gone = &self.servers[at];
        let without = |(at, _): &(usize, bool)| {
            let target = &self.targets[*at];
            let mut servers = target.servers.clone();
            servers.retain(|server| !same(server, &gone.server));
            (target.id.clone(), servers)
        };
        Change {
            from: self.page.route.clone(),
            servers: gone.uses.iter().map(without).collect(),
            open: Some("mcp".into()),
            ..Change::default()
        }
    }

    // -- A server of the user's own -------------------------------------------------------------

    fn editor_page(&mut self, ui: &mut Ui<'_>, at: Option<usize>, steps: &mut Vec<Step>) {
        let old = at.map(|at| self.servers[at].server.clone());
        let mut editor = self.page.editor.take();
        let mut editor = editor
            .take()
            .unwrap_or_else(|| old.as_ref().map(Editor::of).unwrap_or_default());
        let title = match at {
            Some(at) => self.servers[at].title.clone(),
            None => assets::t("mcp.newTitle").to_owned(),
        };
        let tile = match at {
            Some(at) => self.logos.tile(ui, &self.servers[at].brand, 46.),
            None => Tile::page(ui, 46.),
        };
        let line = assets::t(if at.is_some() {
            "mcp.editHint"
        } else {
            "mcp.newHint"
        });
        let leave = match at {
            Some(at) => self.servers[at].route(&self.targets),
            None => "mcp".to_owned(),
        };
        let back = if at.is_some() { &*title } else { "MCP" };
        let mark = item::Mark::Tile(&tile);
        if item::header(ui, back, mark, &title, line, |_| {}) {
            steps.push(Step::Open(leave.clone()));
        }
        notice(ui, self.notice.as_ref());
        let known = |variable: &str| {
            let name = old.as_ref().map(|server| server.name.as_str());
            name.is_some_and(|name| has_key(&self.stored, name, variable))
        };
        let mut save = editor_form(ui, &mut editor, known);
        let server = McpServer {
            name: safe_name(&editor.name),
            ..McpServer::default()
        };
        // Which agents get several servers at once is checked for each of them when saving.
        let uses = if at.is_some() {
            Vec::new()
        } else {
            self.uses_of_new(&server)
        };
        if at.is_none() {
            self.use_group(ui, None, &uses, steps);
        }
        if editor.wrong.is_some() {
            // It goes as soon as it is put right.
            editor.wrong = editor.entries().err();
        }
        if let Some(wrong) = &editor.wrong {
            ui.row().w_fill().pb(12).pl(4).children(|ui| {
                tinted(ui, &wrong.text(), Tone::Bad);
            });
        }
        let many = match (editor.kind, editor.json_entries()) {
            (Kind::Json, Some(Ok(entries))) => entries.len(),
            _ => 1,
        };
        let ready = self.idle && (at.is_some() || uses.iter().any(|used| used.on));
        let saving = self.saving();
        let theme = control_theme(ui);
        ui.with_theme(theme, |ui| {
            dialog_footer(ui, |ui| {
                if saving {
                    crate::activity::loading(ui, 15.);
                }
                if ui
                    .button(assets::t("common.cancel"))
                    .outline()
                    .small()
                    .clicked()
                {
                    steps.push(Step::Open(leave));
                }
                let label = match (at, many) {
                    (Some(_), _) => assets::t("common.save").to_owned(),
                    (None, 2..) => assets::t("mcp.addMany").replace("{n}", &many.to_string()),
                    _ => assets::t("mcp.add").to_owned(),
                };
                let button = ui.button(&label).primary().small();
                save |= button.disabled(!ready).clicked();
            });
        });
        if save && ready {
            match editor.entries() {
                Err(wrong) => editor.wrong = Some(wrong),
                Ok(entries) => {
                    editor.wrong = None;
                    let chosen: Vec<_> = uses.iter().filter(|used| used.on).collect();
                    match (at, &entries[..]) {
                        (Some(at), [entry]) => {
                            steps.push(Step::Save(Box::new(self.edited(at, entry))))
                        }
                        _ => self.add_entries(&entries, &chosen, steps),
                    }
                }
            }
        }
        self.page.editor = Some(editor);
    }

    /// The server changed for every agent that has it. Each keeps its own switch.
    fn edited(&self, at: usize, entry: &Entry) -> Change {
        let old = &self.servers[at];
        let changed = |(at, _): &(usize, bool)| {
            let target = &self.targets[*at];
            let mut servers = target.servers.clone();
            for server in servers.iter_mut().filter(|known| same(known, &old.server)) {
                *server = McpServer {
                    enabled: server.enabled,
                    ..entry.server.clone()
                };
            }
            (target.id.clone(), servers)
        };
        let keys = (!entry.values.is_empty()).then(|| Keys {
            server: entry.server.name.clone(),
            values: entry.values.clone(),
        });
        Change {
            from: self.page.route.clone(),
            servers: old.uses.iter().map(changed).collect(),
            keys: keys.into_iter().collect(),
            given: Vec::new(),
            open: Some(old.route(&self.targets)),
            check: Some(entry.server.clone()),
        }
    }
}

// -- Rows ---------------------------------------------------------------------------------------

fn label(ui: &mut Ui<'_>, text: &str) {
    ui.text(text).font_medium().line_height(20).w_fill();
}

fn tinted(ui: &mut Ui<'_>, text: &str, tone: Tone) {
    let line = ui.text(text).text_size(12.).line_height(17).w_fill();
    match tone {
        Tone::Quiet => line.muted(),
        Tone::Good => line.text_color(crate::work_header::token("successForeground")),
        Tone::Bad => line.text_color(crate::work_header::token("errorForeground")),
    };
}

/// Who makes it and where it runs.
fn maker_line(listing: &Listing, server: Option<&McpServer>) -> String {
    let mut line = vec![listing.by.clone()];
    if let Some(server) = server {
        line.push(assets::t(kind_of(server)).to_owned());
    }
    line.retain(|part| !part.is_empty());
    line.join(" · ")
}

fn kind_of(server: &McpServer) -> &'static str {
    if server.url.is_empty() {
        "mcp.runsHere"
    } else {
        "mcp.online"
    }
}

fn website(ui: &mut Ui<'_>, site: &str, steps: &mut Vec<Step>) {
    if site.is_empty() {
        return;
    }
    let icon = ui.theme().foreground;
    let icon = assets::icon_color_at(ui, "external-link", false, icon, 13.);
    let button = ui.button(assets::t("harness.website"));
    let button = button.icon(&icon).icon_size(13.).outline().small();
    if button.tooltip(site).clicked() {
        steps.push(Step::Link(site.to_owned()));
    }
}

fn about(ui: &mut Ui<'_>, text: &str) {
    if text.is_empty() {
        return;
    }
    ui.column().w_fill().pl(4).pb(18).children(|ui| {
        ui.text(text).text_size(13.5).line_height(21).w_fill();
    });
}

fn warning(ui: &mut Ui<'_>, text: &str) {
    ui.row()
        .w_fill()
        .pl(4)
        .pb(16)
        .gap(8)
        .items_center()
        .children(|ui| {
            let ink = crate::work_header::token("warningForeground");
            let icon = assets::icon_color_at(ui, "triangle-alert", false, ink, 14.);
            ui.image(&icon).size(14, 14);
            ui.text(text)
                .text_size(12.5)
                .line_height(18)
                .text_color(ink)
                .w_fill();
        });
}

fn agent_row(
    ui: &mut Ui<'_>,
    target: &Target,
    line: Option<(String, Tone)>,
    end: impl FnOnce(&mut Ui<'_>),
) {
    row_layout(
        ui,
        true,
        None,
        |ui| {
            ui.row().w_fill().gap(12).items_center().children(|ui| {
                let ink = ui.theme().foreground;
                let icon = assets::icon_color_at(ui, &target.id, true, ink, 20.);
                ui.image(&icon).size(20, 20);
                ui.column().w_fill().gap(1).children(|ui| {
                    ui.text(&target.name)
                        .font_medium()
                        .line_height(20)
                        .truncate()
                        .w_fill();
                    if let Some((text, tone)) = line {
                        tinted(ui, &text, tone);
                    }
                });
            });
        },
        None,
        |ui| ui.row().gap(10).items_center().children(end),
    );
}

/// What an agent says about its account with a server.
fn account_line(account: Option<&account::Account>) -> Option<(String, Tone)> {
    let text = |key: &'static str, tone| Some((assets::t(key).to_owned(), tone));
    let Some(account) = account else {
        return text("mcp.signInNeeded", Tone::Quiet);
    };
    match (account.act(), &account.error, account.state) {
        (Some(Act::SignIn), ..) => text("mcp.inBrowser", Tone::Quiet),
        (Some(_), ..) => text("mcp.looking", Tone::Quiet),
        (None, Some(error), _) => Some((error.clone(), Tone::Bad)),
        (None, None, State::SignedIn) => text("mcp.signedIn", Tone::Good),
        (None, None, State::SignedOut) => text("mcp.signInNeeded", Tone::Bad),
        (None, None, State::Open) => None,
        (None, None, State::Unknown) => text("mcp.accountUnknown", Tone::Quiet),
    }
}

/// Buttons for an agent's account. The answer holds nothing to cancel what runs.
fn account_buttons(
    ui: &mut Ui<'_>,
    account: Option<&account::Account>,
    steps: &mut Vec<Step>,
) -> Option<Option<Act>> {
    let act = account.and_then(account::Account::act);
    let mut done = None;
    match (act, account.map(|account| account.state)) {
        (Some(Act::SignIn), _) => {
            if let Some(page) = account.and_then(|account| account.page.as_ref()) {
                let again = ui.button(assets::t("mcp.openAgain")).ghost().small();
                if again.clicked() {
                    steps.push(Step::Link(page.clone()));
                }
            }
            crate::activity::loading(ui, 14.);
            let cancel = ui.button(assets::t("common.cancel")).outline().small();
            if cancel.clicked() {
                done = Some(None);
            }
        }
        (Some(_), _) => crate::activity::loading(ui, 14.),
        (None, Some(State::SignedIn)) => {
            let leave = ui.button(assets::t("agents.signOut")).ghost().small();
            if leave.clicked() {
                done = Some(Some(Act::SignOut));
            }
        }
        (None, Some(State::Open)) => {}
        (None, _) => {
            let enter = ui.button(assets::t("native.signInTitle")).outline().small();
            if enter.clicked() {
                done = Some(Some(Act::SignIn));
            }
        }
    }
    done
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyState {
    Stored,
    System,
    Optional,
    Needed { loud: bool },
}

/// A key with its field. The answer is a value to save, which is empty to forget the key.
fn key_row(
    ui: &mut Ui<'_>,
    key: &Key,
    state: KeyState,
    typed: &mut String,
    installed: bool,
    steps: &mut Vec<Step>,
) -> Option<String> {
    let mut done = None;
    let (text, tone) = match state {
        KeyState::Stored => (assets::t("mcp.keyStored").to_owned(), Tone::Good),
        KeyState::System => (
            assets::t("mcp.keyFromSystem").replace("{name}", &key.variable),
            Tone::Quiet,
        ),
        KeyState::Optional => (assets::t("mcp.keyOptional").to_owned(), Tone::Quiet),
        KeyState::Needed { loud: true } => (assets::t("mcp.keyNeeded").to_owned(), Tone::Bad),
        KeyState::Needed { loud: false } => (key.variable.clone(), Tone::Quiet),
    };
    row_layout(
        ui,
        false,
        None,
        |ui| {
            label(ui, &key.label);
            tinted(ui, &text, tone);
        },
        None,
        |ui| {
            ui.row().gap(6).items_center().children(|ui| {
                if !key.link.is_empty()
                    && assets::button(ui, "external-link", assets::t("mcp.getKey"))
                {
                    steps.push(Step::Link(key.link.clone()));
                }
                if state == KeyState::Stored
                    && installed
                    && assets::button(ui, "trash-2", assets::t("mcp.clearKey"))
                {
                    done = Some(String::new());
                }
                let hint = if state == KeyState::Stored {
                    "mcp.replaceKey"
                } else {
                    "mcp.enterKey"
                };
                let input = ui.text_input(typed).small().w(230);
                let input = if key.plain {
                    input
                } else {
                    input.password().revealable()
                };
                let field = input
                    .placeholder(assets::t(hint))
                    .aria_label(&key.label)
                    .response();
                let filled = !typed.trim().is_empty();
                if installed && filled {
                    let save = ui.button(assets::t("common.save")).primary().small();
                    if save.clicked() || field.submitted() {
                        done = Some(typed.trim().to_owned());
                    }
                }
            });
        },
    );
    done
}

/// A line of text that can be read and copied.
fn fact(ui: &mut Ui<'_>, title: &str, text: &str) {
    row_layout(
        ui,
        true,
        None,
        |ui| {
            label(ui, title);
            ui.text(text)
                .mono()
                .text_size(12.)
                .line_height(18)
                .muted()
                .w_fill()
                .selectable();
        },
        None,
        |ui| {
            if assets::button(ui, "copy", assets::t("common.copy")) {
                ui.copy_text(text);
            }
        },
    );
}

fn way_row(ui: &mut Ui<'_>, ways: &[Way], chosen: &mut usize) {
    row_with(
        ui,
        |ui| label(ui, assets::t("mcp.way")),
        None,
        |ui| {
            choice_strip(ui, |ui| {
                ui.segmented(chosen)
                    .inset(2.)
                    .aria_label(assets::t("mcp.way"))
                    .children(|group| {
                        for (at, way) in ways.iter().enumerate() {
                            group.item(
                                at,
                                match catalog::program(&way.server.command) {
                                    "npx" => "npm",
                                    "uvx" => "PyPI",
                                    _ => assets::t("mcp.online"),
                                },
                            );
                        }
                    })
            });
        },
    );
}

fn tool_row(ui: &mut Ui<'_>, (name, detail): (&str, &str), height: f32, divided: bool) {
    ui.column()
        .w_fill()
        .h(height)
        .px(16)
        .gap(1)
        .justify_center()
        .children(|ui| {
            if divided {
                let line = ui.theme().surface.mix(ui.theme().border, 0.5);
                ui.column()
                    .absolute()
                    .top(0)
                    .inset_x(16)
                    .h(1)
                    .bg(line)
                    .children(|_| {});
            }
            ui.text(name)
                .mono()
                .text_size(12.5)
                .line_height(18)
                .truncate()
                .w_fill();
            if !detail.is_empty() {
                ui.text(detail)
                    .text_size(12.)
                    .line_height(17)
                    .muted()
                    .truncate()
                    .w_fill()
                    .tooltip(detail);
            }
        });
}

/// The fields of the editor. True when the user is done with them.
fn editor_form(ui: &mut Ui<'_>, editor: &mut Editor, known: impl Fn(&str) -> bool) -> bool {
    let new = editor.original.is_none();
    let mut submit = false;
    if new {
        let theme = choice_theme(ui);
        ui.row().w_fill().pb(14).children(|ui| {
            ui.with_theme(theme, |ui| {
                let changed = ui
                    .segmented(&mut editor.kind)
                    .inset(2.)
                    .aria_label(assets::t("mcp.way"))
                    .children(|group| {
                        group.item(Kind::Command, assets::t("mcp.command"));
                        group.item(Kind::Address, assets::t("mcp.address"));
                        group.item(Kind::Json, "JSON");
                    });
                if changed {
                    editor.wrong = None;
                }
            });
        });
    }
    group(ui, |ui| match editor.kind {
        Kind::Json => json_fields(ui, editor),
        kind => {
            if new {
                let hint = assets::t("mcp.nameHint");
                field(ui, Some(assets::t("custom.name")), Some(hint), |ui| {
                    let input = ui.text_input(&mut editor.name).small().w_fill();
                    let input = input.placeholder("my-server").max_length(64).autofocus();
                    let input = input.aria_label(assets::t("custom.name"));
                    submit |= input.response().submitted();
                });
                row_divider(ui);
            }
            if kind == Kind::Command {
                let title = assets::t("mcp.command");
                field(ui, Some(title), Some(assets::t("mcp.commandHint")), |ui| {
                    let input = ui.text_input(&mut editor.command).small().w_fill().mono();
                    let input = input.placeholder("npx -y example-mcp-server");
                    submit |= input.aria_label(title).response().submitted();
                });
                row_divider(ui);
                variable_fields(ui, &mut editor.variables, &known);
            } else {
                let title = assets::t("mcp.address");
                field(ui, Some(title), Some(assets::t("mcp.addressHint")), |ui| {
                    let input = ui.text_input(&mut editor.address).small().w_fill().mono();
                    let input = input.placeholder("https://example.com/mcp");
                    submit |= input.aria_label(title).response().submitted();
                });
                row_divider(ui);
                let stored = known(&editor.token_name());
                let title = assets::t("mcp.token");
                field(ui, Some(title), Some(assets::t("mcp.tokenHint")), |ui| {
                    let hint = if stored {
                        "mcp.replaceKey"
                    } else {
                        "mcp.enterKey"
                    };
                    let input = ui.text_input(&mut editor.token).small().w_fill();
                    let input = input.password().revealable();
                    let input = input.placeholder(assets::t(hint));
                    submit |= input.aria_label(title).response().submitted();
                });
            }
        }
    });
    submit
}

fn json_fields(ui: &mut Ui<'_>, editor: &mut Editor) {
    let title = "mcpServers";
    field(ui, Some(title), Some(assets::t("mcp.jsonHint")), |ui| {
        ui.text_input(&mut editor.json)
            .multiline(8)
            .max_rows(16)
            .w_fill()
            .mono()
            .autofocus()
            .placeholder("{\n  \"mcpServers\": { … }\n}")
            .aria_label(title);
    });
    match editor.json_entries() {
        None => {}
        Some(Err(wrong)) => {
            row_divider(ui);
            ui.column()
                .w_fill()
                .px(16)
                .py(11)
                .children(|ui| tinted(ui, &wrong.text(), Tone::Bad));
        }
        Some(Ok(entries)) => {
            for entry in entries {
                row_divider(ui);
                let server = &entry.server;
                let line = if server.url.is_empty() {
                    editor::join(&server.command, &server.args)
                } else {
                    server.url.clone()
                };
                ui.column().w_fill().px(16).py(10).gap(2).children(|ui| {
                    label(ui, &server.name);
                    ui.text(&line)
                        .mono()
                        .text_size(12.)
                        .line_height(17)
                        .muted()
                        .truncate()
                        .w_fill();
                    // Which keys were found, never what they are.
                    for name in arco_core::mcp::variables(server) {
                        let kept = entry.values.contains_key(name);
                        let (text, tone) = if kept {
                            ("mcp.keyFound", Tone::Good)
                        } else {
                            ("mcp.keyLater", Tone::Quiet)
                        };
                        tinted(ui, &assets::t(text).replace("{name}", name), tone);
                    }
                });
            }
        }
    }
}

fn variable_fields(ui: &mut Ui<'_>, variables: &mut Vec<Variable>, known: &impl Fn(&str) -> bool) {
    let mut gone = None;
    let title = assets::t("mcp.variables");
    field(
        ui,
        Some(title),
        Some(assets::t("mcp.variablesHint")),
        |ui| {
            for (at, variable) in variables.iter_mut().enumerate() {
                ui.key(at, |ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.text_input(&mut variable.name)
                            .small()
                            .w_fill()
                            .mono()
                            .placeholder("API_KEY")
                            .aria_label(assets::t("mcp.variable"));
                        let hint = if known(variable.name.trim()) {
                            "mcp.replaceKey"
                        } else {
                            "mcp.valueHint"
                        };
                        ui.text_input(&mut variable.value)
                            .small()
                            .w_fill()
                            .password()
                            .revealable()
                            .placeholder(assets::t(hint))
                            .aria_label(assets::t("mcp.value"));
                        if assets::button(ui, "x", assets::t("composer.removeAttachment")) {
                            gone = Some(at);
                        }
                    });
                });
            }
            let icon = assets::icon_color_at(ui, "plus", false, ui.theme().foreground, 13.);
            let add = ui.button(assets::t("mcp.addVariable"));
            if add.icon(&icon).icon_size(13.).outline().small().clicked() {
                variables.push(Variable::default());
            }
        },
    );
    if let Some(at) = gone {
        variables.remove(at);
    }
}
