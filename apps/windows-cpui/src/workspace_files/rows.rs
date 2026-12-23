use super::*;

pub(super) fn file_result(
    ui: &mut Ui<'_>,
    path: &str,
    query: &str,
    selected: bool,
) -> cpui::Response {
    let (folder, name) = path.rsplit_once('/').unwrap_or((".", path));
    let theme = ui.theme();
    let response = ui.action_row(path, Some(selected), |ui, response| {
        let fill = if selected {
            theme
                .background
                .mix(theme.accent, if theme.is_dark() { 0.24 } else { 0.10 })
        } else if response.hovered() {
            theme.muted
        } else {
            theme.muted.alpha(0.)
        };
        ui.row()
            .w_fill()
            .h(46)
            .px(9)
            .gap(9)
            .items_center()
            .rounded(8)
            .bg(fill)
            .children(|ui| {
                let icon = assets::file_icon(ui, path, 16., 0.).unwrap_or_else(|| {
                    assets::icon_color_at(ui, "file", false, theme.muted_foreground, 16.)
                });
                ui.image(&icon).size(16, 16);
                ui.column().w_fill().justify_center().gap(2).children(|ui| {
                    let term = query.rsplit(['/', '\\']).next().unwrap_or(query);
                    crate::search::matched_label(ui, name, term, 13.);
                    ui.text(folder).text_size(11.).muted().w_fill().truncate();
                });
            });
    });
    ui.tooltip(&response, path);
    response
}

pub(super) fn file_row(
    ui: &mut Ui<'_>,
    row: &Row,
    selected: bool,
    change: Option<&GitFileChange>,
    changes: bool,
) -> cpui::Response {
    let (height, step, pad, gap) = row_geometry(row, changes);
    let label = row_label(row);
    let draw = |ui: &mut Ui<'_>, response: &cpui::Response| {
        let indent = (row.depth as f32 * step).min((ui.available_width() - 84.).max(0.));
        ui.row()
            .w_fill()
            .h(height)
            .gap(0)
            .items_center()
            .children(|ui| {
                tree_guides(ui, row, step, indent, height);
                match row.kind {
                    Kind::Loading => {
                        ui.row().w_fill().h(height).center().children(|ui| {
                            crate::activity::loading(ui, 16.);
                        });
                    }
                    Kind::Error => retry_row(ui, label, response.hovered(), height, pad),
                    Kind::Empty | Kind::More => {
                        ui.row()
                            .w_fill()
                            .h(height)
                            .px(pad)
                            .gap(gap)
                            .items_center()
                            .children(|ui| {
                                ui.text(label).text_sm().muted().truncate().w_fill();
                            });
                    }
                    _ => entry_row(
                        ui,
                        row,
                        change,
                        (height, pad, gap),
                        changes,
                        selected,
                        response.hovered(),
                    ),
                }
            });
    };
    let response = match row.kind {
        Kind::Directory { open } => ui.disclosure_row(label, Some(open), draw),
        Kind::Loading | Kind::Empty => ui.disclosure_row(label, None, draw),
        Kind::File => ui.action_row(label, Some(selected), draw),
        _ => ui.action_row(label, None, draw),
    };
    row_tooltip(ui, &response, row, change);
    response
}

fn row_label(row: &Row) -> &str {
    match row.kind {
        Kind::More => assets::t("files.more"),
        Kind::Loading => assets::t("common.loading"),
        Kind::Empty => assets::t("files.empty"),
        _ => row.name.as_str(),
    }
}

fn row_geometry(row: &Row, changes: bool) -> (f32, f32, f32, f32) {
    // Web rows: files are h-8 px-2 gap-2 with nesting `ms-3 border-s ps-1` (17px a level);
    // changed files are h-7 px-1.5 gap-1.5 with `ms-3 border-s ps-0.5` (15px a level).
    let (height, step, pad, gap) = if changes {
        (28., 15., 6., 6.)
    } else {
        (32., 17., 8., 8.)
    };
    // Web folder placeholders: a 16px spinner with `my-4`, and an error as `px-2 py-3 space-y-2`
    // text over an xs outline retry button.
    let height = match row.kind {
        Kind::Loading => 48.,
        Kind::Error => 72.,
        _ => height,
    };
    (height, step, pad, gap)
}

fn row_tooltip(
    ui: &mut Ui<'_>,
    response: &cpui::Response,
    row: &Row,
    change: Option<&GitFileChange>,
) {
    if matches!(row.kind, Kind::Error) {
        ui.tooltip(response, &row.name);
    } else if let Some(old) = change.and_then(|file| file.old_path.as_ref()) {
        ui.tooltip(response, format_args!("{old} → {}", row.path));
    } else {
        ui.tooltip(response, &row.path);
    }
}

fn tree_guides(ui: &mut Ui<'_>, row: &Row, step: f32, indent: f32, height: f32) {
    let theme = ui.theme();
    if indent > 0. {
        ui.canvas(indent, height).paint(|p| {
            for level in 0..row.depth {
                let x = level as f32 * step + 12.5;
                if x >= indent {
                    break;
                }
                p.line((x, 0.), (x, height), 1., theme.border);
            }
        });
    }
}
fn retry_row(ui: &mut Ui<'_>, label: &str, hovered: bool, height: f32, pad: f32) {
    let theme = ui.theme();
    let palette = assets::current_palette();
    // The whole row is the retry control, so the button is only drawn.
    let retry = if hovered {
        assets::color(&palette["accent"]).alpha(0.5)
    } else {
        theme.surface
    };
    ui.column()
        .w_fill()
        .h(height)
        .px(pad)
        .gap(8)
        .justify_center()
        .children(|ui| {
            ui.text(label)
                .text_sm()
                .text_color(assets::color(&palette["destructiveForeground"]))
                .truncate()
                .w_fill();
            ui.row()
                .h(24)
                .px(7)
                .items_center()
                .rounded(theme.radius_sm)
                .border(1, theme.border_strong)
                .bg(retry)
                .children(|ui| {
                    ui.text(assets::t("common.retry")).text_sm();
                });
        });
}
fn entry_row(
    ui: &mut Ui<'_>,
    row: &Row,
    change: Option<&GitFileChange>,
    (height, pad, gap): (f32, f32, f32),
    changes: bool,
    selected: bool,
    hovered: bool,
) {
    let theme = ui.theme();
    let palette = assets::current_palette();
    // Web marks the open file with the neutral `bg-accent`, never the primary colour.
    let accent = assets::color(&palette["accent"]);
    let fill = if selected {
        accent
    } else if hovered {
        accent.alpha(if changes { 1. } else { 0.6 })
    } else {
        accent.alpha(0.)
    };
    ui.row()
        .w_fill()
        .h(height)
        .px(pad)
        .gap(gap)
        .items_center()
        .rounded(theme.radius_sm)
        .bg(fill)
        .children(|ui| {
            entry_icon(ui, row, change, changes, pad, gap);
            {
                let name = ui.text(&row.name).text_sm().truncate().w_fill();
                if changes && row.kind == Kind::File {
                    name.mono();
                }
            }
            if let Some(file) = change {
                if let Some(count) = file.additions.filter(|count| *count > 0) {
                    ui.text(format_args!("+{count}"))
                        .text_sm()
                        .mono()
                        .text_color(assets::color(&palette["diffAdditionForeground"]));
                }
                if let Some(count) = file.deletions.filter(|count| *count > 0) {
                    ui.text(format_args!("−{count}"))
                        .text_sm()
                        .mono()
                        .text_color(assets::color(&palette["diffDeletionForeground"]));
                }
            }
        });
}
fn entry_icon(
    ui: &mut Ui<'_>,
    row: &Row,
    change: Option<&GitFileChange>,
    changes: bool,
    pad: f32,
    gap: f32,
) {
    let theme = ui.theme();
    if let Kind::Directory { open } = row.kind {
        let arrow = assets::icon_color_at(
            ui,
            if open {
                "chevron-down"
            } else {
                "chevron-right"
            },
            false,
            theme.muted_foreground,
            12.,
        );
        ui.image(&arrow).size(12, 12);
    } else if change.is_none() && !changes {
        // Web indents tree files by `ps-6`: 24px against the folder's 8px
        // padding. Search results keep the plain row padding.
        ui.text("").w(24. - pad - gap);
    }
    if let Some(file) = change {
        let palette = assets::current_palette();
        let (status, color) = match file.status.as_str() {
            "added" => ("A", "successForeground"),
            "untracked" => ("U", "successForeground"),
            "deleted" => ("D", "errorForeground"),
            "renamed" => ("R", "infoForeground"),
            "modified" | "replaced" => ("M", "warningForeground"),
            _ => ("?", "mutedForeground"),
        };
        ui.text(status)
            .text_sm()
            .mono()
            .font_weight(cpui::FontWeight::SEMIBOLD)
            .text_color(assets::color(&palette[color]))
            .w(12);
    } else {
        let icon = assets::icon_color_at(
            ui,
            if matches!(row.kind, Kind::Directory { .. }) {
                "folder"
            } else {
                "file"
            },
            false,
            theme.muted_foreground,
            14.,
        );
        ui.image(&icon).size(14, 14);
    }
}
