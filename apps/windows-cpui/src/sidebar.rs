use crate::{Conversation, assets};
use arco_proto::ThreadSummary;
use cpui::Ui;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    time::{Duration, Instant},
};
#[cfg(all(test, windows))]
#[path = "sidebar_filter_tests.rs"]
mod filter_tests;
#[path = "sidebar_model.rs"]
pub(crate) mod model;

#[derive(Clone, Copy)]
pub struct PageInfo {
    count: usize,
    pending: bool,
    failed: bool,
}

#[derive(Clone)]
pub enum Row {
    Heading(String),
    Project(
        String,
        String,
        bool,
        usize,
        Option<model::Mark>,
        model::Running,
    ),
    Thread(Box<ThreadSummary>, usize, u8, Option<String>, bool),
    More(
        String,
        usize,
        bool,
        Option<(crate::catalogue::Scope, PageInfo)>,
    ),
    Remote(crate::catalogue::Scope, PageInfo, u8, bool, usize),
    Section(String, String, usize, bool),
    Empty(String, String, bool, usize),
    LoadOlder,
}
const ADD_PROJECT: &str = "sidebar-add-project";

/// Child sessions further down than this share a level.
const MOST_LEVELS: usize = 6;

/// Where the icon of a row starts: in the first column, or below the name of its project.
fn column(nested: bool) -> f32 {
    if nested { grid::OPENED } else { grid::START }
}

/// For each row, the levels at which another child session of the same parent follows further
/// down, as bits. The lines beside the rows go on there and turn into the last one otherwise.
fn branches(rows: &[Row]) -> Vec<u8> {
    let mut open = 0u8;
    let mut below = vec![0; rows.len()];
    for (row, below) in rows.iter().zip(&mut below).rev() {
        match row {
            Row::Thread(_, 0, ..) => open = 0,
            Row::Thread(_, depth, ..) => {
                let level = 1u8 << (*depth).min(MOST_LEVELS);
                *below = open & (level | (level - 1));
                open = open & (level - 1) | level;
            }
            // These stand among the children of a conversation.
            Row::Remote(_, _, _, _, depth) | Row::Empty(_, _, _, depth) if *depth > 0 => {
                *below = open & ((1u8 << (*depth).min(MOST_LEVELS)) - 1);
            }
            _ => open = 0,
        }
    }
    below
}

impl Row {
    fn key(&self) -> (u8, u8, &str) {
        match self {
            Self::Heading(s) => (0, 0, s),
            Self::Project(path, ..) => (1, 0, path),
            Self::Thread(t, _, scope, _, _) => (2, *scope, &t.id),
            Self::More(p, ..) => (3, 0, p),
            Self::Remote(crate::catalogue::Scope::Project(path), _, slot, ..) => (4, *slot, path),
            Self::Remote(crate::catalogue::Scope::Children(parent), _, slot, ..) => {
                (7, *slot, parent)
            }
            Self::Section(key, ..) => (5, 0, key),
            Self::Empty(key, _, nested, _) => (6, *nested as u8, key),
            Self::LoadOlder => (8, 0, "root"),
        }
    }
}

fn mark_label(mark: model::Mark) -> &'static str {
    match mark {
        model::Mark::Input => assets::t("status.awaiting_input"),
        model::Mark::Error => assets::t("status.error"),
        model::Mark::Running => assets::t("status.running"),
        model::Mark::Unread => assets::t("sidebar.unread"),
    }
}
fn dot(ui: &mut Ui<'_>, token: &str, size: f32) {
    ui.column()
        .size(size, size)
        .rounded(size / 2.)
        .bg(crate::work_header::token(token))
        .children(|_| {});
}
/// The place at the end of a row for the one thing that says how it stands.
fn mark_place(ui: &mut Ui<'_>, mark: impl FnOnce(&mut Ui<'_>)) {
    ui.row()
        .w(16)
        .h(16)
        .items_center()
        .justify_center()
        .children(mark);
}
fn thread_mark(ui: &mut Ui<'_>, mark: model::Mark) {
    let sign = |ui: &mut Ui<'_>, icon, token| {
        let color = crate::work_header::token(token);
        let image = assets::icon_color_at(ui, icon, false, color, 14.);
        ui.image(&image).size(14., 14.);
    };
    mark_place(ui, |ui| match mark {
        model::Mark::Running => crate::activity::working(ui, 14.),
        model::Mark::Error => sign(ui, "circle-alert", "errorForeground"),
        model::Mark::Input => sign(ui, "circle-help", "warningForeground"),
        model::Mark::Unread => dot(ui, "info", 6.),
    });
}
/// How long ago a conversation last moved, at the end of its row, where no mark says more.
fn age(ui: &mut Ui<'_>, at: i64, prefs: &Value) {
    let now = crate::wall_time::now_ms();
    let language = assets::current_language();
    // The words hold for a minute, also when nothing else draws the window again. They stand
    // closer than in a sentence.
    let left = 60_000 - now.rem_euclid(60_000);
    ui.request_repaint_after(Duration::from_millis(left as u64 + 1));
    let text = ui.local(("age", at, now / 60_000, language), || {
        let text = crate::child::relative_time(at, now, prefs);
        let close = matches!(language, "zh" | "zh-Hant");
        std::rc::Rc::<str>::from(if close { text.replace(' ', "") } else { text })
    });
    if text.is_empty() {
        return;
    }
    let ink = ui.theme().muted_foreground.alpha(0.85);
    let text = ui.text(&*text).text_size(11.5).tabular_nums(true);
    text.text_color(ink);
}
/// A change to the row that Arco has not saved yet. It stands in for the row's mark, so that a
/// row never shows two things turning.
fn saving_mark(ui: &mut Ui<'_>) {
    mark_place(ui, |ui| crate::activity::loading(ui, 13.));
}
/// The lines that every row of the sidebar keeps to, counted from its nearer edge.
pub(crate) mod grid {
    /// Fills and icon buttons end here on both sides.
    pub const EDGE: f32 = 8.;
    /// Icons, counts and marks end here: the icon of a button has 6 px around it.
    pub const END: f32 = EDGE + 6.;
    /// Icons and headings start here.
    pub const START: f32 = EDGE + PAD;
    /// Icons of the conversations in a project start here, below its name.
    pub const OPENED: f32 = START + ICON + PAD;
    /// How much further in a child session stands than its parent, past the line from there.
    pub const CHILD: f32 = 22.;
    /// Inside a fill, and between an icon and its words.
    pub const PAD: f32 = 8.;
    /// Icons, and the arrows that take the place of one.
    pub const ICON: f32 = 16.;
    pub const ARROW: f32 = 12.;
}
/// A count at the end of a row. One and two digits take the same room, so what stands before
/// them keeps its place too.
fn count_slot(ui: &mut Ui<'_>, count: usize) {
    ui.row().min_w(16).justify_end().children(|ui| {
        ui.text(count).text_size(12.).tabular_nums(true).muted();
    });
}
/// The keys that do what a row does.
fn shortcut_hint(ui: &mut Ui<'_>, key: char) {
    let ink = ui.theme().muted_foreground.alpha(0.75);
    let keys = if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl "
    };
    ui.text(format_args!("{keys}{}", key.to_ascii_uppercase()))
        .text_size(11.)
        .text_color(ink);
}

/// A plain entry above or below the list: an icon, its name and something at its end.
fn nav_row(
    ui: &mut Ui<'_>,
    icon: &str,
    label: &str,
    hover: cpui::Color,
    end: impl FnOnce(&mut Ui<'_>),
) -> cpui::Response {
    ui.action_row(label, None, |ui, response| {
        let theme = ui.theme();
        let hot = response.hovered() || response.focused();
        ui.row()
            .w_fill()
            .h(32)
            .px(grid::PAD)
            .gap(grid::PAD)
            .items_center()
            .rounded(ROUND)
            .bg(if hot { hover } else { hover.alpha(0.) })
            .children(|ui| {
                let ink = theme.muted_foreground.mix(theme.foreground, 0.25);
                let image = assets::icon_color_at(ui, icon, false, ink, grid::ICON);
                ui.image(&image).size(grid::ICON, grid::ICON);
                ui.text(label).text_size(13.5).w_fill().truncate();
                end(ui);
            });
    })
}

/// The corners of the sidebar's rows.
pub(crate) const ROUND: f32 = 9.;

/// The row of what is open: a card on the chrome. It has no hairline, which an item that fills the
/// card would cover in part.
pub(crate) fn open_row<'u, 'a>(
    row: cpui::Container<'u, 'a>,
    theme: &cpui::Theme,
) -> cpui::Container<'u, 'a> {
    let row = row.bg(assets::color(
        &assets::current_palette()["sidebarRowActive"],
    ));
    if theme.is_dark() {
        return row;
    }
    row.shadow(4, 1, theme.foreground.alpha(0.11))
}

/// The one raised thing at the head of the sidebar.
fn new_thread_button(ui: &mut Ui<'_>) -> cpui::Response {
    let theme = ui.theme();
    let dark = theme.is_dark();
    ui.action_row(assets::t("sidebar.newThread"), None, |ui, response| {
        let hot = response.hovered() || response.focused();
        let card = assets::color(&assets::current_palette()["card"]);
        let card = card.mix(theme.accent, if hot { 0.05 } else { 0. });
        ui.row()
            .w_fill()
            .h(38)
            .pl(7)
            .pr(10)
            .gap(9)
            .items_center()
            .rounded(11)
            .bg(card)
            .border(1, theme.foreground.alpha(if dark { 0.09 } else { 0.07 }))
            .shadow(6, 2, theme.foreground.alpha(if dark { 0. } else { 0.055 }))
            .children(|ui| {
                ui.row()
                    .w(24)
                    .h(24)
                    .rounded(7)
                    .center()
                    .bg(theme.accent)
                    .children(|ui| {
                        let ink = theme.accent_foreground;
                        let plus = assets::icon_color_at(ui, "plus", false, ink, 15.);
                        ui.image(&plus).size(15, 15);
                    });
                ui.text(assets::t("sidebar.newThread"))
                    .text_size(13.5)
                    .font_medium()
                    .w_fill()
                    .truncate();
                shortcut_hint(ui, 'n');
            });
    })
}

/// Let the name shrink before the status and count. The arrow behind it shows while the row is
/// `lit`. Until then the folder alone says whether it is open.
fn project_button(
    ui: &mut Ui<'_>,
    name: &str,
    open: bool,
    (state, running): (Option<model::Mark>, bool),
    hover: cpui::Color,
    lit: impl Fn(&Ui<'_>, &cpui::Response) -> bool,
) -> cpui::Response {
    // Grow the folder around the center of the first column without moving the names.
    const ICON: f32 = 18.;
    const EXTRA: f32 = (ICON - grid::ICON) / 2.;
    const INSET: f32 = grid::PAD - EXTRA;
    const GAP: f32 = grid::PAD - EXTRA;
    const ARROW_GAP: f32 = 4.;
    const NAME_MAX: f32 = 186.;
    let theme = ui.theme();
    let mut clipped = false;
    let response = ui.disclosure_row(name, Some(open), |ui, response| {
        let lit = lit(ui, response);
        let mut room = (response.rect().w - 2. * INSET - ICON - GAP).min(NAME_MAX);
        if lit {
            room -= ARROW_GAP + grid::ARROW;
        }
        let font = cpui::Font::ui(theme.font_size);
        clipped = room > 0. && ui.font_system().measure(font, name) > room + 0.5;
        let hover = if response.hovered() {
            hover
        } else {
            theme.muted.alpha(0.)
        };
        ui.row()
            .w_fill()
            .h(theme.control_height)
            .px(INSET)
            .gap(GAP)
            .items_center()
            .rounded(theme.radius)
            .bg(hover)
            .children(|ui| {
                if open {
                    assets::open_project_folder(ui, ICON);
                } else {
                    assets::project_folder(ui, ICON);
                }
                let line = ui.row().w_fill().max_w(NAME_MAX).gap(ARROW_GAP);
                line.items_center().children(|ui| {
                    ui.text(name).truncate();
                    if lit {
                        let arrow = if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        };
                        let ink = theme.muted_foreground;
                        let arrow = assets::icon_color_at(ui, arrow, false, ink, grid::ARROW);
                        ui.image(&arrow).size(grid::ARROW, grid::ARROW);
                    }
                });
            });
    });
    match (state, running) {
        (Some(mark), true) => ui.aria_description(
            &response,
            format!(
                "{} · {}",
                mark_label(mark),
                mark_label(model::Mark::Running)
            ),
        ),
        (Some(mark), false) => ui.aria_description(&response, mark_label(mark)),
        (None, true) => ui.aria_description(&response, mark_label(model::Mark::Running)),
        _ => {}
    }
    if clipped {
        ui.tooltip(&response, name);
    }
    response
}

/// Which running conversations have their mark in this frame. Each has one, in its own row or in
/// that of the folded session or project above it, and nothing moves out of view.
#[derive(Default)]
pub(crate) struct Marks {
    // Catalogue positions are stable for the frame, even when several rows stand for one child.
    seen: std::cell::RefCell<HashSet<usize>>,
    /// The top and bottom of the list, as last laid out.
    view: std::cell::Cell<(f32, f32)>,
}

impl Marks {
    fn begin(&self) {
        self.seen.borrow_mut().clear();
    }
    fn end(&self, list: cpui::Rect) {
        self.view.set((list.y, list.y + list.h));
    }
    /// Whether the row at `row` marks any of the conversations it stands for.
    fn claim<'a>(
        &self,
        row: cpui::Rect,
        index: &HashMap<String, usize>,
        ids: impl IntoIterator<Item = &'a String>,
    ) -> bool {
        let (top, bottom) = self.view.get();
        // The list also builds a screen of rows on each side of the view. A new row has no place yet.
        let known = row.h > 0. && bottom > top;
        if known && !(top..bottom).contains(&(row.y + row.h / 2.)) {
            return false;
        }
        let mut seen = self.seen.borrow_mut();
        let before = seen.len();
        seen.extend(ids.into_iter().filter_map(|id| index.get(id)));
        seen.len() > before
    }
}

/// Where the rows of conversations are, and when one slid there without the user's doing. A click
/// that was on its way at that moment was meant for another row.
#[derive(Default)]
pub(crate) struct Places {
    rows: Vec<Place>,
    drawn: Vec<Place>,
    frame: Option<Instant>,
    touched: Option<Instant>,
    /// When the rows came to where they are now, unless the user moved them.
    moved: Option<Instant>,
}

struct Place {
    row: cpui::Id,
    top: f32,
    slid: Option<Instant>,
}

impl Places {
    /// How long a click can be on its way, and how long after a click or a key a change of the
    /// list counts as its result.
    const SETTLES: Duration = Duration::from_millis(500);

    fn begin(&mut self, input: &cpui::Input) {
        // The last frame has put the rows where this one finds them.
        self.moved = self.frame.filter(|at| {
            let since = self.touched.map(|touched| at.duration_since(touched));
            since.is_none_or(|time| time >= Self::SETTLES)
        });
        let now = Instant::now();
        self.frame = Some(now);
        // The user moves the rows too while they hold the scroll bar.
        let pressed = input.pressed || input.down || input.released;
        if pressed || input.scroll != 0. || !input.key_events.is_empty() {
            self.touched = Some(now);
        }
        std::mem::swap(&mut self.rows, &mut self.drawn);
        self.drawn.clear();
    }
    /// Whether this row has only just slid to where it is.
    fn slid(&mut self, row: &cpui::Response) -> bool {
        let (row, at) = (row.id(), row.rect());
        if at.h == 0. {
            // It is new and has no place yet.
            return false;
        }
        let slid = match self.rows.iter().find(|place| place.row == row) {
            Some(place) if (place.top - at.y).abs() < 1. => place.slid,
            None if self.rows.is_empty() => None,
            _ => self.moved,
        };
        let top = at.y;
        self.drawn.push(Place { row, top, slid });
        slid.is_some_and(|at| at.elapsed() < Self::SETTLES)
    }
    #[cfg(test)]
    pub fn settle(&mut self) {
        self.drawn.iter_mut().for_each(|place| place.slid = None);
    }
}

/// An alert can coexist with the running mark on a folded project.
fn project_mark(ui: &mut Ui<'_>, mark: model::Mark) {
    let token = match mark {
        model::Mark::Input => "warning",
        model::Mark::Error => "error",
        model::Mark::Running | model::Mark::Unread => "info",
    };
    ui.row()
        .w(14)
        .h(16)
        .items_center()
        .children(|ui| dot(ui, token, 6.));
}

#[derive(Clone, Copy)]
enum PageAction {
    Expand(usize),
    Collapse,
    Fetch(usize),
    Retry,
    History,
}

impl PageAction {
    fn control(self, ui: &mut Ui<'_>, lang: &str, pending: bool, enabled: bool) -> bool {
        let (icon, key, count, zh, hant, en) = self.caption();
        let global = matches!(self, Self::History);
        let number = if count > 0 {
            count.to_string()
        } else {
            String::new()
        };
        let full = assets::t(if pending {
            "common.loading"
        } else if matches!(self, Self::Fetch(0)) {
            "sidebar.loadOlder"
        } else {
            key
        })
        .replace("{n}", &number);
        let caption = match lang {
            _ if pending => assets::t("common.loading"),
            "zh" => zh,
            "zh-Hant" => hant,
            "en" => en,
            _ => full.as_str(),
        };
        let theme = ui.theme();
        let quiet = theme.foreground.mix(theme.muted_foreground, 0.74);
        let disabled = pending || !enabled;
        ui.column().w_fill().disabled(disabled).children(|ui| {
            let response = ui.action_row(&full, None, |ui, r| {
                let hot = !disabled && (r.hovered() || r.focused());
                let ink = if !enabled {
                    quiet.alpha(0.55)
                } else if hot {
                    theme.foreground
                } else {
                    quiet
                };
                let row = ui.row().w_fill().h(28).rounded(7).items_center();
                // One for the whole list stands in its middle, the others below their rows.
                let row = if global {
                    row.px(5).gap(5).justify_center()
                } else {
                    // Two of them share a row, and their words need the room.
                    row.pl(grid::PAD).pr(3).gap(grid::PAD + 2.)
                };
                row.bg(theme.foreground.alpha(if hot { 0.065 } else { 0. }))
                    .children(|ui| {
                        Self::control_label(
                            ui,
                            (icon, caption, lang),
                            count,
                            &number,
                            pending,
                            ink,
                        );
                    });
            });
            if !enabled {
                ui.tooltip(&response, assets::t("conn.lost"));
            } else if !pending && (global || caption != full) {
                ui.tooltip(&response, &full);
            }
            response.clicked() && !disabled
        })
    }

    fn caption(
        self,
    ) -> (
        &'static str,
        &'static str,
        usize,
        &'static str,
        &'static str,
        &'static str,
    ) {
        match self {
            Self::Expand(n) => (
                "chevron-down",
                "sidebar.showMore",
                n,
                "展开",
                "展開",
                "Show",
            ),
            Self::Collapse => ("arrow-up", "sidebar.showLess", 0, "收起", "收起", "Less"),
            Self::Fetch(n) => ("arrow-down", "sidebar.loadMore", n, "加载", "載入", "Load"),
            Self::Retry => ("refresh-cw", "common.retry", 0, "重试", "重試", "Retry"),
            Self::History => (
                "history",
                "sidebar.loadOlder",
                0,
                "更早的会话",
                "較早的對話",
                "Earlier chats",
            ),
        }
    }

    fn control_label(
        ui: &mut Ui<'_>,
        (icon, caption, lang): (&str, &str, &str),
        count: usize,
        number: &str,
        pending: bool,
        ink: cpui::Color,
    ) {
        if pending {
            crate::activity::loading(ui, 13.);
        } else {
            let mark = assets::icon_color_at(ui, icon, false, ink, 14.);
            ui.image(&mark).size(14, 14);
        }
        let badge = count > 0 && !pending && matches!(lang, "zh" | "zh-Hant" | "en");
        let room = (ui.available_width() - if badge { 46. } else { 22. })
            .max(if lang.starts_with("zh") { 26. } else { 31. });
        ui.row().max_w(room).children(|ui| {
            ui.text(caption)
                .text_color(ink)
                .text_size(12.)
                .font_medium()
                .truncate();
        });
        if badge {
            ui.row()
                .h(17)
                .px(5)
                .rounded(9)
                .items_center()
                .bg(ink.alpha(0.10))
                .children(|ui| {
                    ui.text(number)
                        .text_color(ink)
                        .text_size(11.)
                        .tabular_nums(true);
                });
        }
    }
}

impl Conversation {
    fn page_actions(
        &mut self,
        ui: &mut Ui<'_>,
        local: Option<(&str, usize)>,
        remote: Option<(&crate::catalogue::Scope, PageInfo)>,
        column: f32,
    ) {
        let lang = assets::language(&self.product.prefs);
        let paired = local.is_some() && remote.is_some();
        let narrow = paired && ui.available_width() < 248.;
        let icons = if narrow { grid::START } else { column };
        let rule = ui.theme().muted_foreground.alpha(0.22);
        ui.row()
            .w_fill()
            .pl(icons - grid::PAD)
            .pr(grid::EDGE)
            .h(34)
            .items_center()
            .gap(3)
            .children(|ui| {
                if let Some((path, count)) = local {
                    let action = if count == 0 {
                        PageAction::Collapse
                    } else {
                        PageAction::Expand(count)
                    };
                    if action.control(ui, lang, false, true) {
                        if count == 0 {
                            self.product.sidebar.expanded.remove(path);
                        } else {
                            self.product.sidebar.expanded.insert(path.to_owned());
                        }
                        self.product.sidebar.dirty = true;
                    }
                }
                if paired {
                    ui.column().w(1).h(13).bg(rule).children(|_| {});
                }
                if let Some((scope, info)) = remote {
                    let action = if info.failed {
                        PageAction::Retry
                    } else {
                        PageAction::Fetch(info.count)
                    };
                    if action.control(ui, lang, info.pending, self.product.connected) {
                        match scope {
                            crate::catalogue::Scope::Project(path) => {
                                // A fetched page must be visible even if the first five rows
                                // were already present. A later collapse wins over a late reply.
                                self.product.sidebar.expanded.insert(path.clone());
                                self.load_project_group(path);
                            }
                            _ => self.load_page(scope.clone(), false),
                        }
                    }
                }
            });
    }

    fn catalogue_history(&mut self, ui: &mut Ui<'_>) {
        let lang = assets::language(&self.product.prefs);
        let rule = ui.theme().muted_foreground.alpha(0.22);
        let line = |ui: &mut Ui<'_>| ui.column().w_fill().h(1).bg(rule).children(|_| {});
        ui.row()
            .w_fill()
            .px(16)
            .h(42)
            .items_center()
            .gap(8)
            .children(|ui| {
                line(ui);
                let width = (ui.available_width() - 44.).clamp(98., 152.);
                let refreshing = self.product.catalogue.refresh.is_some();
                let clicked = ui.column().w(width).disabled(refreshing).children(|ui| {
                    PageAction::History.control(
                        ui,
                        lang,
                        self.catalog_pending && !refreshing,
                        self.product.connected,
                    )
                });
                line(ui);
                if clicked {
                    self.more_catalogue();
                }
            });
    }
}

/// A section label without its "({n})" part, which the row shows in its own slot.
fn section_title(label: &str) -> &str {
    label
        .split("{n}")
        .next()
        .unwrap_or(label)
        .trim_end_matches([' ', '(', '（'])
}

/// A section header whose title shortens before its count does.
fn section_row(
    ui: &mut Ui<'_>,
    spoken: &str,
    title: &str,
    count: usize,
    open: bool,
    icon: &cpui::Bitmap,
) -> cpui::Response {
    ui.disclosure_row(spoken, Some(open), |ui, response| {
        let theme = ui.theme();
        ui.row()
            .w_fill()
            .h(32)
            .pl(grid::PAD + 2.)
            .pr(grid::END - grid::EDGE)
            .gap(grid::PAD + 2.)
            .items_center()
            .rounded(theme.radius)
            .bg(if response.hovered() {
                theme.muted
            } else {
                theme.muted.alpha(0.)
            })
            .children(|ui| {
                ui.image(icon).size(grid::ARROW, grid::ARROW);
                ui.text(title).w_fill().truncate();
                count_slot(ui, count);
            });
    })
}

/// The thread sources a filter chip stands for, in the order shown.
const SOURCES: [&str; 7] = ["arco", "desktop", "cli", "exec", "ide", "cloud", "unknown"];

/// The filters that list more than the sidebar does by default, with their labels.
const SWITCHES: [(&str, &str); 3] = [
    ("showArchived", "sidebar.showArchived"),
    ("showHidden", "sidebar.showHidden"),
    ("showInternal", "sidebar.showInternal"),
];

/// Height of a filter chip; its corners are half of it.
const CHIP_HEIGHT: f32 = 28.;

/// The strings in the filter array `key`.
fn chosen_values(filters: &Value, key: &str) -> BTreeSet<String> {
    filters[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect()
}

/// Whether any filter differs from its default, which is what "clear filters" restores.
fn filtering(filters: &Value) -> bool {
    let active = |key: &str| match &filters[key] {
        Value::Array(list) => !list.is_empty(),
        value => value.as_bool().unwrap_or(false),
    };
    active("agentIds") || active("sources") || SWITCHES.into_iter().any(|(key, _)| active(key))
}

/// A titled block of the filters dialog.
fn filter_section(ui: &mut Ui<'_>, title: &str, content: impl FnOnce(&mut Ui<'_>)) {
    ui.column().w_fill().gap(8).children(|ui| {
        ui.text(title)
            .text_size(12.)
            .line_height(16)
            .font_medium()
            .muted();
        content(ui);
    });
}

/// A filter's pill, pressed while its value is chosen and led by the agent's icon for an agent.
/// Without a state it is a quiet action.
fn chip(ui: &mut Ui<'_>, label: &str, agent: Option<&str>, pressed: Option<bool>) -> bool {
    let theme = ui.theme();
    let accent = theme.accent;
    let hover = assets::color(&assets::current_palette()["accent"]);
    let (fill, lit, edge) = match pressed {
        Some(true) => (accent.alpha(0.1), accent.alpha(0.16), accent.alpha(0.6)),
        Some(false) => (hover.alpha(0.), hover, theme.border),
        None => (hover.alpha(0.), hover, hover.alpha(0.)),
    };
    let color = match pressed {
        Some(_) => theme.foreground,
        None => theme.muted_foreground,
    };
    let muted = theme.muted_foreground;
    let mut pill = theme;
    pill.radius = CHIP_HEIGHT / 2.;
    // A row sized to the chip: the action row inside fills its parent.
    ui.row().children(|ui| {
        ui.with_theme(pill, |ui| {
            let response = ui.action_row(label, pressed, |ui, response| {
                ui.row()
                    .h(CHIP_HEIGHT)
                    .px(10)
                    .gap(6)
                    .items_center()
                    .rounded(CHIP_HEIGHT / 2.)
                    .border(1, edge)
                    .bg(if response.hovered() { lit } else { fill })
                    .children(|ui| {
                        if let Some(agent) = agent {
                            let icon = assets::icon_color_at(ui, agent, true, muted, 16.);
                            ui.image(&icon).size(16, 16);
                        }
                        ui.text(label).text_size(13.).text_color(color);
                    });
            });
            response.clicked()
        })
    })
}

/// The switches for what else the sidebar lists, as the rows of one bordered group.
fn visibility_switches(ui: &mut Ui<'_>, filters: &mut Value) -> bool {
    let theme = ui.theme();
    let mut changed = false;
    ui.column()
        .w_fill()
        .gap(0)
        .rounded(10)
        .clip_children()
        .border(1, theme.border.alpha(0.6))
        .bg(theme.surface.alpha(0.4))
        .children(|ui| {
            for (index, (key, label)) in SWITCHES.into_iter().enumerate() {
                if index > 0 {
                    crate::settings::divider(ui);
                }
                let mut on = filters[key].as_bool().unwrap_or(false);
                ui.row()
                    .w_fill()
                    .min_h(40)
                    .px(12)
                    .py(6)
                    .gap(12)
                    .items_center()
                    .children(|ui| {
                        ui.text(assets::t(label)).text_size(13.).w_fill();
                        if ui
                            .switch(&mut on, "")
                            .size(30, 18)
                            .aria_label(assets::t(label))
                            .changed()
                        {
                            filters[key] = json!(on);
                            changed = true;
                        }
                    });
            }
        });
    changed
}

pub fn path_key(path: &str) -> String {
    path.strip_prefix(r"\\?\")
        .unwrap_or(path)
        .trim_end_matches(['\\', '/'])
        .replace('\\', "/")
        .to_lowercase()
}

#[cfg(test)]
#[path = "sidebar/column_tests.rs"]
mod column_tests;
#[path = "sidebar/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "sidebar/filters.rs"]
mod filters;
#[path = "sidebar/tree.rs"]
mod tree;
