//! The market: Arco's own catalogue by category, and behind it the public registry. Only the
//! cards in view are built. Only edits on the market tab schedule an online
//! search. Opening a card never starts a server.
use super::*;
use catalog::Group;

const CARD: f32 = 82.;
const GAP: f32 = 10.;
/// How many of a category show while all of them are listed. An even number fills two columns.
const FEW: usize = 6;

#[derive(Default)]
pub(super) struct Market {
    group: Option<Group>,
    offline: bool,
    due: Option<std::time::Instant>,
    pub registry: registry::Search,
    lines: Vec<Line>,
    /// What the lines were made for: the words, the category and the number of columns.
    made: Option<(String, Option<Group>, usize)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Card {
    /// By its place in the catalogue.
    Known(usize),
    /// By its place among what the registry found.
    Found(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Line {
    Top,
    /// A category, and how many it has when not all of them are here.
    Group(Group, Option<usize>),
    Cards(Card, Option<Card>),
    Nothing,
    /// An offer to look in the registry as well.
    Ask,
    Registry,
    Loading,
    Failed,
    NoneFound,
    More,
    End,
}

impl Market {
    pub fn search_box(&mut self, ui: &mut Ui<'_>, query: &str, edited: bool, submitted: bool) {
        let mut online = !self.offline;
        let changed = ui
            .switch(&mut online, assets::t("mcp.onlineSearch"))
            .tooltip(assets::t("mcp.askHint"))
            .changed();
        if changed {
            self.offline = !online;
            self.stale();
        }
        let words = query.trim();
        if !online || words.is_empty() {
            self.due = None;
            self.registry = Default::default();
            return;
        }
        let now = std::time::Instant::now();
        if edited || changed {
            self.due =
                (words.chars().count() >= 3).then(|| now + std::time::Duration::from_millis(260));
        }
        if submitted || self.due.is_some_and(|at| now >= at) {
            if !ui.input().preedit.is_empty() {
                ui.request_repaint_after(std::time::Duration::from_millis(100));
                return;
            }
            self.due = None;
            let words = words.to_lowercase();
            if self.registry.asked.as_deref() != Some(&words) || self.registry.failed {
                self.registry.ask(ui, &words);
                self.stale();
                ui.request_repaint();
            }
        } else if let Some(at) = self.due {
            ui.request_repaint_after(at.saturating_duration_since(now));
        }
    }

    pub fn stop_search(&mut self) {
        self.due = None;
    }

    /// Makes the lines again before they are shown next.
    pub fn stale(&mut self) {
        self.made = None;
    }

    /// The categories.
    pub fn groups(&mut self, ui: &mut Ui<'_>) {
        ui.row().w_fill().pb(14).gap(6).flex_wrap().children(|ui| {
            if chip(ui, assets::t("mcp.all"), self.group.is_none()) {
                self.group = None;
            }
            for group in Group::ALL {
                if chip(ui, group.title(), self.group == Some(group)) {
                    self.group = Some(group);
                }
            }
        });
    }

    /// Lays out what fits the words. True when that is something else than before.
    fn arrange(&mut self, words: &str, columns: usize, listings: &[Listing]) -> bool {
        let made = (words.to_owned(), self.group, columns);
        if self.made.as_ref() == Some(&made) {
            return false;
        }
        let moved = self
            .made
            .replace(made)
            .is_some_and(|(before, group, _)| before != words || group != self.group);
        self.lines.clear();
        let of_group = |group: Group| {
            let listings = listings.iter().enumerate();
            listings.filter(move |(_, listing)| listing.group == Some(group))
        };
        if !words.is_empty() {
            let mut found: Vec<_> = listings
                .iter()
                .enumerate()
                .filter(|(_, listing)| self.group.is_none() || listing.group == self.group)
                .filter_map(|(at, listing)| Some((listing.rank(words)?, at)))
                .collect();
            found.sort_by_key(|(rank, _)| *rank);
            let found: Vec<_> = found.into_iter().map(|(_, at)| Card::Known(at)).collect();
            if found.is_empty() && (self.offline || self.registry.asked.as_deref() != Some(words)) {
                self.lines.push(Line::Nothing);
            }
            self.cards(&found, columns);
            if !self.offline {
                self.registry_lines(words, columns);
            }
        } else if let Some(group) = self.group {
            let cards: Vec<_> = of_group(group).map(|(at, _)| Card::Known(at)).collect();
            self.cards(&cards, columns);
        } else {
            let top = listings.iter().enumerate();
            let top = top.filter(|(_, listing)| listing.top);
            let top: Vec<_> = top.map(|(at, _)| Card::Known(at)).collect();
            self.lines.push(Line::Top);
            self.cards(&top[..top.len() - top.len() % columns], columns);
            for group in Group::ALL {
                // Those at the top were seen already.
                let rest = of_group(group).filter(|(_, listing)| !listing.top);
                let rest: Vec<_> = rest.map(|(at, _)| Card::Known(at)).take(FEW).collect();
                let all = of_group(group).count();
                self.lines
                    .push(Line::Group(group, (all > rest.len()).then_some(all)));
                self.cards(&rest, columns);
            }
        }
        self.lines.push(Line::End);
        moved
    }

    fn cards(&mut self, cards: &[Card], columns: usize) {
        let pairs = cards.chunks(columns);
        self.lines
            .extend(pairs.map(|pair| Line::Cards(pair[0], pair.get(1).copied())));
    }

    fn registry_lines(&mut self, words: &str, columns: usize) {
        if self.registry.asked.as_deref() != Some(words) {
            self.lines.push(Line::Ask);
            return;
        }
        self.lines.push(Line::Registry);
        let found: Vec<_> = (0..self.registry.found.len()).map(Card::Found).collect();
        self.cards(&found, columns);
        self.lines.push(match () {
            () if self.registry.loading() => Line::Loading,
            () if self.registry.failed => Line::Failed,
            () if self.registry.has_more() => Line::More,
            () if found.is_empty() => Line::NoneFound,
            () => return,
        });
    }
}

/// A category. The chosen one is tinted and never as loud as a button that does something.
fn chip(ui: &mut Ui<'_>, label: &str, chosen: bool) -> bool {
    let mut theme = control_theme(ui);
    theme.radius_sm = 14.;
    theme.border = theme.border.alpha(0.);
    if chosen {
        theme.muted = theme
            .surface
            .mix(theme.accent, if theme.is_dark() { 0.32 } else { 0.13 });
        theme.surface = theme.muted;
        if !theme.is_dark() {
            theme.foreground = theme.accent.mix(theme.foreground, 0.26);
        }
    } else {
        theme.foreground = theme.muted_foreground.mix(theme.foreground, 0.3);
    }
    theme.border_strong = if chosen {
        theme.surface
    } else {
        theme.border_strong.alpha(0.55)
    };
    ui.with_theme(theme, |ui| ui.button(label).outline().small().clicked())
}

/// What a line asks for when it is clicked.
enum Picked {
    Card(Card),
    Group(Group),
    Registry,
}

impl Center {
    pub(super) fn browse(&mut self, ui: &mut Ui<'_>, gutter: f32, steps: &mut Vec<Step>) {
        let room = content_width(ui, 0.);
        let columns = if room >= 540. { 2 } else { 1 };
        let words = self.search.trim().to_lowercase();
        let moved = self.market.arrange(&words, columns, &self.listings);
        let width = ((room - GAP * (columns - 1) as f32) / columns as f32).floor();
        let mut picked = None;
        let Self {
            market,
            listings,
            servers,
            logos,
            search,
            ..
        } = self;
        let (lines, registry) = (&market.lines, &market.registry);
        let list = ui
            .list(lines.len())
            .estimated_row_height_px(CARD + GAP)
            .fill()
            .row_key(|index| lines[index])
            .show(|ui, index| {
                ui.column().w_fill().children(|ui| {
                    column(ui, gutter, |ui| match lines[index] {
                        Line::Cards(first, second) => {
                            ui.row().w_fill().pb(GAP).gap(GAP).children(|ui| {
                                for card in [Some(first), second].into_iter().flatten() {
                                    let listing = match card {
                                        Card::Known(at) => &listings[at],
                                        Card::Found(at) => &registry.found[at],
                                    };
                                    let tile = logos.tile(ui, &listing.brand, 40.);
                                    let added = added(servers, listing).is_some();
                                    let clicked = ui.key(card, |ui| {
                                        draw_card(ui, listing, &tile, added, width)
                                    });
                                    if clicked {
                                        picked = Some(Picked::Card(card));
                                    }
                                }
                            });
                        }
                        line => {
                            let asked = other_line(ui, line, search.trim());
                            picked = asked.or(picked.take());
                        }
                    });
                });
            });
        if moved {
            ui.set_top_row(&list, 0, 0.);
        }
        match picked {
            Some(Picked::Card(Card::Known(at))) => {
                let listing = &self.listings[at];
                let installed = added(&self.servers, listing);
                steps.push(Step::Open(match installed {
                    Some(server) => server.route(&self.targets),
                    None => format!("mcp/market/{}", listing.id),
                }));
            }
            Some(Picked::Card(Card::Found(at))) => {
                let id = &self.market.registry.found[at].id;
                steps.push(Step::Open(format!("mcp/registry/{id}")));
            }
            Some(Picked::Group(group)) => {
                self.market.group = Some(group);
                ui.request_repaint();
            }
            Some(Picked::Registry) => {
                self.market.stop_search();
                self.market.registry.ask(ui, &words);
                self.market.stale();
                ui.request_repaint();
            }
            None => {}
        }
    }
}

/// The server that the user already has from this listing.
pub(super) fn added<'a>(servers: &'a [Installed], listing: &Listing) -> Option<&'a Installed> {
    let is_it = |server: &&Installed| {
        let mut ways = listing.ways.iter();
        ways.any(|way| catalog::matches(&way.server, &server.server))
    };
    servers.iter().find(is_it)
}

fn draw_card(ui: &mut Ui<'_>, listing: &Listing, tile: &Tile, added: bool, width: f32) -> bool {
    let theme = ui.theme();
    let label = [listing.name.as_str(), &listing.detail].join(" · ");
    let mut clicked = false;
    ui.column().w(width).children(|ui| {
        let response = ui.action_row(label, None, |ui, response| {
            let lift = if response.pressed() {
                0.075
            } else if response.hovered() {
                0.04
            } else {
                0.
            };
            ui.row()
                .w_fill()
                .h(CARD)
                .px(14)
                .gap(12)
                .items_center()
                .rounded(12)
                .bg(theme.surface.mix(theme.foreground, lift))
                .children(|ui| {
                    tile.draw(ui, 40.);
                    ui.column().w_fill().gap(2).children(|ui| {
                        ui.text(&listing.name)
                            .text_size(14.)
                            .font_semibold()
                            .line_height(20)
                            .truncate()
                            .w_fill();
                        ui.text(&listing.detail)
                            .text_size(12.)
                            .line_height(17)
                            .muted()
                            .line_clamp(2)
                            .w_fill();
                    });
                    let (icon, ink) = if added {
                        ("check", theme.accent)
                    } else {
                        ("plus", theme.muted_foreground)
                    };
                    let icon = assets::icon_color_at(ui, icon, false, ink, 15.);
                    let ring = if added {
                        theme.accent.alpha(0.12)
                    } else {
                        theme
                            .foreground
                            .alpha(if response.hovered() { 0.1 } else { 0.055 })
                    };
                    ui.row()
                        .size(26, 26)
                        .rounded(13)
                        .bg(ring)
                        .items_center()
                        .justify_center()
                        .children(|ui| drop(ui.image(&icon).size(15, 15)));
                });
        });
        clicked = response.clicked();
    });
    clicked
}

fn other_line(ui: &mut Ui<'_>, line: Line, words: &str) -> Option<Picked> {
    let mut picked = None;
    let about = |key: &'static str| assets::t(key).replace("{query}", words);
    let quiet = |ui: &mut Ui<'_>, text: &str| {
        ui.row().w_fill().py(18).justify_center().children(|ui| {
            ui.text(text).text_size(13.).line_height(20).muted();
        });
    };
    match line {
        Line::Top => section(ui, assets::t("mcp.top"), |_| {}),
        Line::Group(group, all) => section(ui, group.title(), |ui| {
            let Some(all) = all else { return };
            let label = assets::t("mcp.seeAll").replace("{n}", &all.to_string());
            let mut theme = control_theme(ui);
            theme.control_height_sm = 24.;
            theme.font_size_sm = 12.5;
            theme.foreground = theme.muted_foreground;
            theme.muted = theme.foreground.alpha(0.08);
            let clicked = ui.with_theme(theme, |ui| {
                let name = [group.title(), &label].join(" · ");
                let button = ui.button(&label).ghost().small();
                button.aria_label(name).clicked()
            });
            if clicked {
                picked = Some(Picked::Group(group));
            }
        }),
        Line::Registry => section(ui, "MCP Registry", |_| {}),
        Line::Nothing => quiet(ui, &about("mcp.noMatch")),
        Line::NoneFound => quiet(ui, &about("mcp.registryNone")),
        Line::Loading => {
            ui.row().w_fill().py(18).justify_center().children(|ui| {
                crate::activity::loading(ui, 16.);
            });
        }
        Line::Ask => {
            if ask_card(ui, &about("mcp.ask"), assets::t("mcp.askHint")) {
                picked = Some(Picked::Registry);
            }
        }
        Line::Failed | Line::More => {
            ui.row()
                .w_fill()
                .py(10)
                .gap(10)
                .items_center()
                .justify_center()
                .children(|ui| {
                    if line == Line::Failed {
                        ui.text(assets::t("mcp.registryFailed"))
                            .text_size(13.)
                            .muted();
                    }
                    let theme = control_theme(ui);
                    let clicked = ui.with_theme(theme, |ui| {
                        let label = if line == Line::Failed {
                            "common.retry"
                        } else {
                            "mcp.more"
                        };
                        ui.button(assets::t(label)).outline().small().clicked()
                    });
                    if clicked {
                        picked = Some(Picked::Registry);
                    }
                });
        }
        Line::End => {
            ui.column().w_fill().h(34).children(|_| {});
        }
        Line::Cards(..) => {}
    }
    picked
}

/// The title of a category, larger than those within a page of settings.
fn section(ui: &mut Ui<'_>, title: &str, end: impl FnOnce(&mut Ui<'_>)) {
    ui.row()
        .w_fill()
        .h(38)
        .pl(4)
        .pt(6)
        .gap(8)
        .items_center()
        .children(|ui| {
            ui.text(title)
                .text_size(15.)
                .line_height(22)
                .font_semibold()
                .w_fill();
            end(ui);
        });
}

fn ask_card(ui: &mut Ui<'_>, title: &str, hint: &str) -> bool {
    let theme = ui.theme();
    let response = ui.action_row(title, None, |ui, response| {
        let lift = if response.hovered() { 0.04 } else { 0. };
        ui.row()
            .w_fill()
            .min_h(60)
            .px(16)
            .py(10)
            .gap(13)
            .items_center()
            .rounded(12)
            .bg(theme.surface.mix(theme.foreground, lift))
            .children(|ui| {
                let ink = theme.muted_foreground;
                let icon = assets::icon_color_at(ui, "globe", false, ink, 18.);
                ui.image(&icon).size(18, 18);
                ui.column().w_fill().gap(1).children(|ui| {
                    ui.text(title)
                        .font_medium()
                        .line_height(20)
                        .truncate()
                        .w_fill();
                    ui.text(hint)
                        .text_size(12.)
                        .line_height(17)
                        .muted()
                        .w_fill();
                });
                let icon = assets::icon_color_at(ui, "chevron-right", false, ink, 14.);
                ui.image(&icon).size(14, 14);
            });
    });
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(market: &Market, listings: &[Listing]) -> Vec<String> {
        let mut names = Vec::new();
        for line in &market.lines {
            if let Line::Cards(first, second) = line {
                for card in [Some(*first), *second].into_iter().flatten() {
                    names.push(match card {
                        Card::Known(at) => listings[at].id.clone(),
                        Card::Found(at) => market.registry.found[at].id.clone(),
                    });
                }
            }
        }
        names
    }

    #[test]
    fn the_first_view_shows_every_category_once_and_nothing_twice() {
        let listings = catalog::listings(true);
        let mut market = Market::default();
        assert!(!market.arrange("", 2, &listings));
        let shown = names(&market, &listings);
        let once: std::collections::HashSet<_> = shown.iter().collect();
        assert_eq!(once.len(), shown.len());
        assert!(shown.len() > 40, "{}", shown.len());
        let titles = market.lines.iter();
        let titles = titles.filter(|line| matches!(line, Line::Group(..)));
        assert_eq!(titles.count(), Group::ALL.len());
        // Rows are full in two columns, so nothing stands alone beside a gap.
        let cards = market.lines.iter();
        let mut cards = cards.filter(|line| matches!(line, Line::Cards(..)));
        assert!(cards.all(|line| matches!(line, Line::Cards(_, Some(_)))));
        market.group = Some(Group::Data);
        assert!(market.arrange("", 2, &listings));
        let of_group = |listing: &&Listing| listing.group == Some(Group::Data);
        let all = listings.iter().filter(of_group).count();
        assert_eq!(names(&market, &listings).len(), all);
    }

    #[test]
    fn the_registry_is_offered_and_never_asked_by_itself() {
        let listings = catalog::listings(true);
        let mut market = Market::default();
        market.arrange("github", 2, &listings);
        assert_eq!(names(&market, &listings)[0], "github");
        assert!(market.lines.contains(&Line::Ask));
        assert!(market.registry.asked.is_none());
        let found = Listing {
            id: "io.example/github".into(),
            ..Listing::default()
        };
        let page = registry::Page {
            items: vec![found],
            cursor: None,
        };
        market.registry.answer("github", Ok(page));
        market.stale();
        market.arrange("github", 1, &listings);
        assert!(!market.lines.contains(&Line::Ask));
        assert_eq!(
            names(&market, &listings).last().unwrap(),
            "io.example/github"
        );
        // Another word was not sent, so it is offered again.
        market.arrange("githu", 1, &listings);
        assert!(market.lines.contains(&Line::Ask));
    }
}
