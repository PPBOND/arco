use crate::{Conversation, assets};
use arco_proto::ThreadSummary;
use cpui::Ui;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};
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
    Remote(crate::catalogue::Scope, PageInfo, u8, bool),
    Section(String, String, usize, bool),
    Empty(String, String, bool),
    LoadOlder,
}
const ADD_PROJECT: &str = "sidebar-add-project";

impl Row {
    fn key(&self) -> (u8, u8, &str) {
        match self {
            Self::Heading(s) => (0, 0, s),
            Self::Project(path, ..) => (1, 0, path),
            Self::Thread(t, _, scope, _, _) => (2, *scope, &t.id),
            Self::More(p, ..) => (3, 0, p),
            Self::Remote(crate::catalogue::Scope::Project(path), _, slot, _) => (4, *slot, path),
            Self::Remote(crate::catalogue::Scope::Children(parent), _, slot, _) => {
                (7, *slot, parent)
            }
            Self::Section(key, ..) => (5, 0, key),
            Self::Empty(key, _, nested) => (6, *nested as u8, key),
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
/// A thread row's state at its end, in a fixed 16 px slot.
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
    mark_place(ui, |ui| match mark {
        model::Mark::Running => crate::activity::working(ui, 13.),
        model::Mark::Error => {
            let color = crate::work_header::token("errorForeground");
            let image = assets::icon_color_at(ui, "circle-alert", false, color, 14.);
            ui.image(&image).size(14., 14.);
        }
        model::Mark::Input => dot(ui, "warning", 8.),
        model::Mark::Unread => dot(ui, "info", 6.),
    });
}
/// A change to the row that Arco has not saved yet. It stands in for the row's mark, so that a
/// row never shows two things turning.
fn saving_mark(ui: &mut Ui<'_>) {
    mark_place(ui, |ui| crate::activity::loading(ui, 13.));
}
/// Let the name shrink before the status, count and disclosure arrow.
fn project_button(
    ui: &mut Ui<'_>,
    name: &str,
    state: Option<model::Mark>,
    running: bool,
    hover: cpui::Color,
) -> cpui::Response {
    const INSET: f32 = 6.;
    const ICON: f32 = 16.;
    const GAP: f32 = 8.;
    const NAME_MAX: f32 = 152.;
    let theme = ui.theme();
    let response = ui.action_row(name, None, |ui, response| {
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
                assets::project_folder(ui, ICON);
                ui.row().w_fill().max_w(NAME_MAX).children(|ui| {
                    ui.text(name).font_semibold().w_fill().truncate();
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
    let room = (response.rect().w - 2. * INSET - ICON - GAP).min(NAME_MAX);
    let font = cpui::Font::ui(theme.font_size).weight(cpui::FontWeight::SEMIBOLD);
    if ui.font_system().measure(font, name) > room + 0.5 {
        ui.tooltip(&response, name);
    }
    response
}

/// Which running conversations have their mark in this frame. One conversation can have several
/// rows: among the active ones, in its project and below its parent. The first in view has it.
#[derive(Default)]
pub(crate) struct Marks {
    seen: std::cell::RefCell<Vec<String>>,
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
    fn claim<'a>(&self, row: cpui::Rect, ids: impl IntoIterator<Item = &'a String>) -> bool {
        let (top, bottom) = self.view.get();
        // The list also builds a screen of rows on each side of the view. A new row has no place yet.
        let known = row.h > 0. && bottom > top;
        if known && !(top..bottom).contains(&(row.y + row.h / 2.)) {
            return false;
        }
        let mut seen = self.seen.borrow_mut();
        let before = seen.len();
        for id in ids {
            if !seen.contains(id) {
                seen.push(id.clone());
            }
        }
        seen.len() > before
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
                ui.row()
                    .w_fill()
                    .h(28)
                    .px(5)
                    .gap(5)
                    .rounded(7)
                    .items_center()
                    .justify_center()
                    .bg(theme.foreground.alpha(if hot { 0.065 } else { 0. }))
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
        nested: bool,
    ) {
        let lang = assets::language(&self.product.prefs);
        let paired = local.is_some() && remote.is_some();
        let narrow = paired && ui.available_width() < 248.;
        let inset = if narrow {
            14
        } else if nested {
            if paired { 30 } else { 40 }
        } else {
            14
        };
        let rule = ui.theme().muted_foreground.alpha(0.22);
        ui.row()
            .w_fill()
            .pl(inset)
            .pr(if narrow { 8 } else { 12 })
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
            .px(8)
            .gap(8)
            .items_center()
            .rounded(theme.radius)
            .bg(if response.hovered() {
                theme.muted
            } else {
                theme.muted.alpha(0.)
            })
            .children(|ui| {
                ui.image(icon).size(16, 16);
                ui.text(title).w_fill().truncate();
                ui.text(count.to_string()).tabular_nums(true);
            });
    })
}

/// `from` moved `by` times the way to `to`, past it when `by` is above 1.
fn extend(from: cpui::Color, to: cpui::Color, by: f32) -> cpui::Color {
    let step = |a: f32, b: f32| (a + (b - a) * by).clamp(0., 1.);
    cpui::Color {
        r: step(from.r, to.r),
        g: step(from.g, to.g),
        b: step(from.b, to.b),
        a: to.a,
    }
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

#[path = "sidebar/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "sidebar/filters.rs"]
mod filters;
#[path = "sidebar/tree.rs"]
mod tree;
