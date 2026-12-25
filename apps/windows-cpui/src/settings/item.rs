//! Lists whose rows open a page of their own, and what such a page begins with.
use super::*;

/// What a row or a page is known by.
pub(super) enum Mark<'a> {
    /// The mark of an agent or harness on a quiet square.
    Agent(&'a str),
    /// A square of its own.
    Tile(&'a mcp::Tile),
}

fn mark(ui: &mut Ui<'_>, mark: &Mark<'_>, size: f32, fill: cpui::Color) {
    match mark {
        Mark::Agent(agent) => tile(ui, agent, size, fill),
        Mark::Tile(tile) => tile.draw(ui, size),
    }
}

/// An agent's mark on a quiet square.
fn tile(ui: &mut Ui<'_>, agent: &str, size: f32, fill: cpui::Color) {
    let mark = (size * 0.6).round();
    let icon = assets::icon_color_at(ui, agent, true, ui.theme().foreground, mark);
    ui.row()
        .size(size, size)
        .rounded(size * 0.27)
        .bg(fill)
        .items_center()
        .justify_center()
        .children(|ui| {
            ui.image(&icon).size(mark, mark);
        });
}

pub(super) struct Row<'a> {
    pub mark: Mark<'a>,
    pub name: &'a str,
    pub pill: Option<&'a str>,
    pub line: &'a str,
    /// What `end` shows as words, for those who hear the row.
    pub note: &'a str,
    pub failed: bool,
    /// Switched off, so it steps back.
    pub quiet: bool,
    /// A button of its own follows the row instead of the arrow.
    pub button: bool,
}

/// A row that opens a page as a whole. `end` is painted and takes no clicks of its own.
pub(super) fn row(ui: &mut Ui<'_>, row: &Row<'_>, end: impl FnOnce(&mut Ui<'_>)) -> bool {
    let mut label = vec![row.name, row.line, row.note];
    label.retain(|part| !part.is_empty());
    let label = label.join(" · ");
    let theme = ui.theme();
    let mut opened = false;
    ui.row().w_fill().p(4).children(|ui| {
        let response = ui.action_row(&label, None, |ui, response| {
            let fill = if response.pressed() {
                0.08
            } else if response.hovered() {
                0.045
            } else {
                0.
            };
            ui.row()
                .w_fill()
                .min_h(52)
                .px(12)
                .py(8)
                .gap(12)
                .items_center()
                .rounded(9)
                .bg(theme.foreground.alpha(fill))
                .children(|ui| {
                    let fill = if theme.is_dark() { 0.09 } else { 0.05 };
                    let fill = theme.surface.mix(theme.foreground, fill);
                    mark(ui, &row.mark, 34., fill);
                    ui.column()
                        .w_fill()
                        .gap(1)
                        .opacity(if row.quiet { 0.62 } else { 1. })
                        .children(|ui| words(ui, row));
                    end(ui);
                    if !row.button {
                        let ink = theme.muted_foreground.alpha(0.75);
                        let arrow = assets::icon_color_at(ui, "chevron-right", false, ink, 14.);
                        ui.image(&arrow).size(14, 14);
                    }
                });
        });
        opened = response.clicked();
    });
    opened
}

fn words(ui: &mut Ui<'_>, row: &Row<'_>) {
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text(row.name)
            .text_size(14.)
            .font_semibold()
            .line_height(20)
            .truncate();
        if let Some(pill) = row.pill {
            ui.badge(pill);
        }
    });
    if row.line.is_empty() {
        return;
    }
    let line = ui
        .text(row.line)
        .text_size(12.)
        .line_height(17)
        .truncate()
        .w_fill();
    if row.failed {
        line.text_color(crate::work_header::token("errorForeground"));
    } else {
        line.muted();
    }
}

/// Lines up with the words of the rows it separates.
pub(super) fn separator(ui: &mut Ui<'_>) {
    let line = ui.theme().surface.mix(ui.theme().border, 0.6);
    ui.row().w_fill().pl(62).pr(16).children(|ui| {
        ui.column().w_fill().h(1).bg(line).children(|_| {});
    });
}

/// The way back, the item's mark and name, and what can be done with it at the end.
pub(super) fn header(
    ui: &mut Ui<'_>,
    back: &str,
    known_by: Mark<'_>,
    name: &str,
    line: &str,
    end: impl FnOnce(&mut Ui<'_>),
) -> bool {
    let theme = ui.theme();
    let words = theme.text_size(13.);
    let words = ui.font_system().measure(cpui::Font::ui(words), back).ceil() + 1.;
    let mut leave = false;
    ui.row().w(words + 20.).pb(10).children(|ui| {
        let response = ui.action_row(back, None, |ui, response| {
            let ink = if response.hovered() || response.focused() {
                theme.foreground
            } else {
                theme.muted_foreground
            };
            ui.row()
                .w_fill()
                .h(24)
                .gap(5)
                .items_center()
                .children(|ui| {
                    let arrow = assets::icon_color_at(ui, "arrow-left", false, ink, 14.);
                    ui.image(&arrow).size(14, 14);
                    ui.text(back).text_size(13.).text_color(ink);
                });
        });
        leave = response.clicked();
    });
    ui.row()
        .w_fill()
        .pb(18)
        .gap(14)
        .items_center()
        .children(|ui| {
            mark(ui, &known_by, 46., theme.surface);
            ui.column().w_fill().gap(1).children(|ui| {
                ui.text(name)
                    .text_size(20.)
                    .font_semibold()
                    .line_height(27)
                    .truncate()
                    .w_fill()
                    .tooltip(name);
                if !line.is_empty() {
                    ui.text(line)
                        .text_size(12.5)
                        .line_height(18)
                        .muted()
                        .truncate()
                        .w_fill()
                        .tooltip(line);
                }
            });
            let theme = control_theme(ui);
            ui.with_theme(theme, end);
        });
    leave
}

/// A failure, by its title, in the words of the program that failed, or both.
pub(super) fn failure(ui: &mut Ui<'_>, title: &str, text: &str) {
    let danger = crate::work_header::token("errorForeground");
    ui.column().w_fill().gap(4).children(|ui| {
        if !title.is_empty() {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                let icon = assets::icon_color_at(ui, "circle-alert", false, danger, 15.);
                ui.image(&icon).size(15, 15);
                ui.text(title)
                    .font_medium()
                    .line_height(20)
                    .text_color(danger)
                    .w_fill();
            });
        }
        if !text.is_empty() {
            ui.text(text)
                .text_size(12.)
                .line_height(18)
                .muted()
                .w_fill()
                .selectable();
        }
    });
}

/// A path of the host that can be copied and, if the host takes that, opened there. Returns whether
/// to open it. Without a label it speaks for itself.
pub(super) fn path_row(
    ui: &mut Ui<'_>,
    label: &str,
    hint: &str,
    path: &str,
    openable: bool,
) -> bool {
    let mut open = false;
    row_layout(
        ui,
        true,
        None,
        |ui| {
            if !label.is_empty() {
                ui.text(label).font_medium().line_height(20).w_fill();
            }
            let place = ui.text(path).mono().line_height(19);
            let place = if label.is_empty() {
                place.text_size(12.5)
            } else {
                place.text_size(11.5).muted()
            };
            place.truncate().w_fill().tooltip(path);
        },
        Some(hint),
        |ui| {
            ui.row().gap(2).children(|ui| {
                open = openable && assets::button(ui, "folder-open", assets::t("open.folder"));
                if assets::button(ui, "copy", assets::t("open.copyFilePath")) {
                    ui.copy_text(path);
                }
            });
        },
    );
    open
}
