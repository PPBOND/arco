//! What the user added. A server that several agents use is one row, whatever each of them calls
//! its own settings.
use super::*;
use arco_proto::rpc::McpAccountState as State;

pub(super) struct Installed {
    /// As the agents have it, apart from their switches.
    pub server: McpServer,
    /// The agents that have it, by their place among the targets, and whether it is on there.
    pub uses: Vec<(usize, bool)>,
    /// The entry of the catalogue that it is.
    pub listing: Option<usize>,
    /// Variables without a value.
    pub missing: Vec<String>,
    pub title: String,
    pub brand: Brand,
    /// Where it is, in a few words.
    pub place: String,
}

impl Installed {
    pub fn on(&self) -> bool {
        self.uses.iter().any(|(_, on)| *on)
    }

    /// The address of its page. An agent's name goes with it, because another agent can have a
    /// different server of the same name.
    pub fn route(&self, targets: &[Target]) -> String {
        let agent = self.uses.first().map_or("", |(at, _)| &targets[*at].id);
        route(agent, &self.server.name)
    }
}

pub(super) fn route(agent: &str, server: &str) -> String {
    format!("mcp/server/{agent}/{server}")
}

/// Where a server is: the host of an address, or what a command starts.
pub(super) fn place(server: &McpServer) -> String {
    if !server.url.is_empty() {
        let url = server.url.split_once("://").map_or("", |(_, rest)| rest);
        return url.split('/').next().unwrap_or(url).to_owned();
    }
    let program = catalog::program(&server.command);
    let mut args = server.args.iter().map(String::as_str);
    let main = args.find(|arg| !arg.starts_with('-'));
    match main {
        // The runner matters less than the package it runs.
        Some(package) if matches!(program, "npx" | "uvx") => package.to_owned(),
        Some(main) => format!("{program} {main}"),
        None => program.to_owned(),
    }
}

pub(super) fn merge(
    targets: &[Target],
    listings: &[Listing],
    has_value: impl Fn(&McpServer, &str) -> bool,
) -> Vec<Installed> {
    let mut merged: Vec<Installed> = Vec::new();
    for (at, target) in targets.iter().enumerate() {
        for server in &target.servers {
            let known = merged.iter_mut().find(|known| same(&known.server, server));
            if let Some(known) = known {
                known.uses.push((at, server.enabled));
                continue;
            }
            let listing = catalog::find(listings, server);
            let entry = listing.map(|at| &listings[at]);
            // Someone who has two of the same tells them apart by the names they gave.
            let own = entry.filter(|entry| server.name == entry.id);
            let missing = arco_core::mcp::variables(server);
            merged.push(Installed {
                uses: vec![(at, server.enabled)],
                listing,
                missing: missing
                    .filter(|name| !has_value(server, name))
                    .cloned()
                    .collect(),
                title: own.map_or(&server.name, |entry| &entry.name).clone(),
                brand: entry
                    .map_or_else(|| Brand::of_name(&server.name), |entry| entry.brand.clone()),
                place: place(server),
                server: server.clone(),
            });
        }
    }
    merged
}

impl Center {
    pub(super) fn installed(&mut self, ui: &mut Ui<'_>, steps: &mut Vec<Step>) {
        notice(ui, self.notice.as_ref());
        if self.servers.is_empty() {
            self.nothing_yet(ui);
        } else {
            self.added_rows(ui, steps);
        }
        self.own_servers(ui);
    }

    fn nothing_yet(&mut self, ui: &mut Ui<'_>) {
        let mut browse = false;
        group(ui, |ui| {
            ui.column()
                .w_fill()
                .px(20)
                .py(34)
                .gap(4)
                .items_center()
                .children(|ui| {
                    let icon = assets::settings_icon(ui, ICON.0, ICON.1, 40.);
                    ui.image(&icon).size(40, 40);
                    ui.column().h(8).children(|_| {});
                    ui.text(assets::t("mcp.none"))
                        .text_size(15.)
                        .line_height(22)
                        .font_semibold();
                    ui.text(assets::t("mcp.noneHint"))
                        .text_size(12.5)
                        .line_height(18)
                        .muted();
                    ui.column().h(10).children(|_| {});
                    let theme = control_theme(ui);
                    ui.with_theme(theme, |ui| {
                        browse = ui
                            .button(assets::t("mcp.browse"))
                            .outline()
                            .small()
                            .clicked();
                    });
                });
        });
        if browse {
            self.tab = Tab::Market;
            self.search.clear();
            ui.request_repaint();
        }
    }

    fn added_rows(&mut self, ui: &mut Ui<'_>, steps: &mut Vec<Step>) {
        let words = self.search.trim().to_lowercase();
        let fits = |server: &Installed| {
            let texts = [&server.title, &server.server.name, &server.place];
            texts
                .iter()
                .any(|text| text.to_lowercase().contains(&words))
        };
        let mut shown = 0;
        group(ui, |ui| {
            for server in &self.servers {
                if !words.is_empty() && !fits(server) {
                    continue;
                }
                if shown > 0 {
                    item::separator(ui);
                }
                shown += 1;
                let route = server.route(&self.targets);
                let tile = self.logos.tile(ui, &server.brand, 34.);
                let lack = self.lack(server);
                let opened = ui.key(&route, |ui| {
                    let row = item::Row {
                        mark: item::Mark::Tile(&tile),
                        name: &server.title,
                        pill: (!server.on()).then(|| assets::t("mcp.off")),
                        line: &server.place,
                        note: lack.map_or("", |(text, _)| text),
                        failed: false,
                        quiet: !server.on(),
                        button: false,
                    };
                    item::row(ui, &row, |ui| self.row_end(ui, server, lack))
                });
                if opened {
                    steps.push(Step::Open(route));
                }
            }
            if shown == 0 {
                let text = assets::t("mcp.noMatch").replace("{query}", self.search.trim());
                ui.row()
                    .w_fill()
                    .py(26)
                    .justify_center()
                    .children(|ui| drop(ui.text(text).muted()));
            }
        });
    }

    /// What keeps a server from working, and whether it failed already.
    fn lack(&self, server: &Installed) -> Option<(&'static str, bool)> {
        let signed_out = || {
            let mut accounts = self.accounts.of(&server.server);
            accounts.any(|account| account.state == State::SignedOut)
        };
        if !server.on() {
            None
        } else if !server.missing.is_empty() {
            Some((assets::t("mcp.keyMissing"), false))
        } else if signed_out() {
            Some((assets::t("mcp.signInNeeded"), false))
        } else if let Some(Checked::Done(Err(failure))) = self.checked(&server.server)
            && !(matches!(failure, McpFailure::Unauthorized) && self.signs_in(&server.server, None))
        {
            Some((assets::t("mcp.failed"), true))
        } else {
            None
        }
    }

    /// What a server lacks, and the agents that use it.
    fn row_end(&self, ui: &mut Ui<'_>, server: &Installed, lack: Option<(&str, bool)>) {
        match lack {
            Some((text, true)) => drop(ui.badge(text).danger()),
            Some((text, false)) => drop(ui.badge(text).warning()),
            None => {}
        }
        ui.row().gap(6).children(|ui| {
            for (at, _) in server.uses.iter().filter(|(_, on)| *on).take(5) {
                let ink = ui.theme().foreground.alpha(0.8);
                let icon = assets::icon_color_at(ui, &self.targets[*at].id, true, ink, 15.);
                ui.image(&icon).size(15, 15);
            }
        });
    }

    /// Servers from the agents' own files. Arco shows that they are there and leaves them alone.
    fn own_servers(&mut self, ui: &mut Ui<'_>) {
        let shows = |target: &&Target| match &target.native {
            Some(Ok(names)) => !names.is_empty(),
            Some(Err(_)) => true,
            None => false,
        };
        if !self.targets.iter().any(|target| shows(&target)) {
            return;
        }
        let mut again = false;
        heading(ui, assets::t("mcp.own"), |ui| {
            again = assets::button(ui, "refresh-cw", assets::t("mcp.rescan"));
        });
        group(ui, |ui| {
            for (index, target) in self.targets.iter().filter(shows).enumerate() {
                if index > 0 {
                    row_divider(ui);
                }
                own_row(ui, target);
            }
        });
        agents::intro(ui, assets::t("mcp.ownHint"));
        if again {
            self.scan_again();
            ui.request_repaint();
        }
    }
}

fn own_row(ui: &mut Ui<'_>, target: &Target) {
    ui.row().w_fill().px(16).py(12).gap(12).children(|ui| {
        let icon = assets::icon_color_at(ui, &target.id, true, ui.theme().foreground, 18.);
        ui.column().pt(1).children(|ui| {
            ui.image(&icon).size(18, 18);
        });
        ui.column().w_fill().gap(3).children(|ui| {
            ui.text(&target.name)
                .font_medium()
                .line_height(20)
                .truncate()
                .w_fill();
            match &target.native {
                Some(Ok(names)) => {
                    let mut shown = names
                        .iter()
                        .take(60)
                        .map(|name| name.chars().take(80).collect::<String>())
                        .collect::<Vec<_>>()
                        .join("  ·  ");
                    if names.len() > 60 {
                        shown.push_str("  …");
                    }
                    ui.text(shown)
                        .text_size(12.)
                        .line_height(18)
                        .muted()
                        .w_fill()
                        .selectable();
                }
                _ => {
                    ui.text(assets::t("mcp.ownFailed"))
                        .text_size(12.)
                        .line_height(18)
                        .text_color(crate::work_header::token("errorForeground"))
                        .w_fill();
                }
            }
        });
    });
}

#[test]
fn agents_that_have_the_same_server_share_a_row() {
    let server = |name: &str, url: &str, enabled| McpServer {
        name: name.into(),
        url: url.into(),
        enabled,
        ..McpServer::default()
    };
    let linear = "https://mcp.linear.app/mcp";
    let target = |id: &str, servers| Target {
        id: id.into(),
        servers,
        ..Target::default()
    };
    let targets = [
        target(
            "codex",
            vec![
                server("linear", linear, true),
                server("docs", "https://a.test/mcp", true),
            ],
        ),
        target(
            "claude",
            vec![
                server("linear", linear, false),
                server("docs", "https://b.test/mcp", false),
            ],
        ),
    ];
    let merged = merge(&targets, &catalog::listings(false), |_, _| true);
    let rows: Vec<_> = merged
        .iter()
        .map(|row| (&*row.title, &*row.place, row.uses.len(), row.on()))
        .collect();
    assert_eq!(
        rows,
        [
            ("Linear", "mcp.linear.app", 2, true),
            ("docs", "a.test", 1, true),
            ("docs", "b.test", 1, false),
        ]
    );
    assert_eq!(merged[2].route(&targets), "mcp/server/claude/docs");
}

#[test]
fn a_place_names_what_matters() {
    let command = |command: &str, args: &[&str]| {
        place(&McpServer {
            command: command.into(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            ..McpServer::default()
        })
    };
    assert_eq!(
        command("npx", &["-y", "@playwright/mcp@1.0"]),
        "@playwright/mcp@1.0"
    );
    assert_eq!(
        command(r"C:\Python\python.exe", &["-I", "server.py"]),
        "python server.py"
    );
    assert_eq!(command("demo", &[]), "demo");
}
