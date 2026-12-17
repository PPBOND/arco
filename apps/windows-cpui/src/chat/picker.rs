use super::{Ui, assets, model_rating, name_parts};

#[derive(Clone, Copy)]
pub(super) struct PickerLook {
    pub(super) fill: cpui::Color,
    pub(super) strong: cpui::Color,
    pub(super) secondary: cpui::Color,
    pub(super) muted: cpui::Color,
    pub(super) accent: cpui::Color,
    /// A meter's lit and unlit segments.
    pub(super) bar: cpui::Color,
    pub(super) bar_off: cpui::Color,
    /// The room inside a row: the picker's width less the card's 4-pixel inset and a row's 8 on
    /// both sides.
    pub(super) row: f32,
    /// Whether the listed models carry speed, quality and cost meters.
    pub(super) meters: bool,
    pub(super) compact: bool,
}

/// Three 40-pixel columns 8 apart, for the meters and their headings.
pub(super) const METERS_WIDTH: f32 = 3. * 40. + 2. * 8.;

/// The picker is 420 wide, room for a model's name and what it is for beside the meters, or the
/// window less 16 on each side when that is narrower.
pub(super) fn picker_width(ui: &Ui<'_>) -> f32 {
    420_f32.min(ui.window_size().0 - 32.).max(160.)
}

/// "More models" opens beside the picker, 260 wide when the window has room.
pub(super) fn flyout_width(ui: &Ui<'_>) -> f32 {
    260_f32.min(ui.window_size().0 - 32.).max(160.)
}

/// A small uppercase heading at the top of the picker, over the meters' column names when the
/// models have meters.
pub(super) fn picker_head(ui: &mut Ui<'_>, look: &PickerLook, text: &str) {
    ui.row()
        .w_fill()
        .h(28)
        .px(8)
        .pt(4)
        .gap(12)
        .items_center()
        .children(|ui| {
            ui.text(text.to_uppercase())
                .text_size(10.)
                .font_medium()
                .text_color(look.muted);
            ui.spacer();
            if !look.meters {
                return;
            }
            ui.row().w(METERS_WIDTH).gap(8).children(|ui| {
                for key in ["composer.speed", "composer.quality", "composer.cost"] {
                    ui.row().w(40).justify_center().children(|ui| {
                        ui.text(assets::t(key).to_uppercase())
                            .text_size(10.)
                            .font_medium()
                            .text_color(look.muted);
                    });
                }
            });
        });
}

/// Speed, quality and cost as three meters of five segments; a lit row's are in the accent.
pub(super) fn rating_meters(
    ui: &mut Ui<'_>,
    look: &PickerLook,
    rating: Option<[u8; 3]>,
    lit: bool,
) {
    ui.row()
        .w(METERS_WIDTH)
        .gap(8)
        .items_center()
        .children(|ui| {
            let Some(rating) = rating else {
                return;
            };
            let on = if lit { look.accent } else { look.bar };
            for level in rating {
                ui.row().w(40).h(4).gap(2).children(|ui| {
                    for segment in 0..5 {
                        let color = if segment < level { on } else { look.bar_off };
                        ui.row().w_fill().h(4).rounded(1).bg(color).children(|_| {});
                    }
                });
            }
        });
}

/// What a model row reports: whether it was chosen, and whether the pointer or the keyboard is
/// on it.
pub(super) struct RowState {
    pub(super) chosen: bool,
    pub(super) lit: bool,
}

pub(super) enum PickerEntry<'a> {
    Model(&'a str),
    Access,
}

pub(super) fn picker_row(
    ui: &mut Ui<'_>,
    look: &PickerLook,
    mark: &cpui::Bitmap,
    choice: &arco_proto::ConfigChoice,
    entry: PickerEntry<'_>,
    checked: bool,
) -> RowState {
    let name = &choice.name;
    let rating = look
        .meters
        .then(|| model_rating(&choice.value, name))
        .flatten();
    let mut lit_now = false;
    let chosen = ui
        .menu_option_row(name, checked, |ui, lit| {
            lit_now = lit;
            let background = match (lit, checked) {
                (true, _) => look.fill,
                (false, true) => look.fill.alpha(0.6),
                (false, false) => look.fill.alpha(0.),
            };
            ui.row()
                .w_fill()
                .min_h(if look.compact { 34 } else { 44 })
                .px(8)
                .py(if look.compact { 4 } else { 6 })
                .gap(10)
                .items_center()
                .rounded(6)
                .bg(background)
                .children(|ui| {
                    ui.row()
                        .w(20)
                        .h(20)
                        .items_center()
                        .justify_center()
                        .children(|ui| {
                            ui.image(mark).size(16, 16);
                        });
                    picker_description(ui, look, choice, entry, checked);
                    if look.meters {
                        rating_meters(ui, look, rating, lit || checked);
                    }
                });
        })
        .clicked();
    RowState {
        chosen,
        lit: lit_now,
    }
}

fn picker_description(
    ui: &mut Ui<'_>,
    look: &PickerLook,
    choice: &arco_proto::ConfigChoice,
    entry: PickerEntry<'_>,
    checked: bool,
) {
    let name = &choice.name;
    let (title, description) = match entry {
        PickerEntry::Model(summary) => (name_parts(name).0, summary),
        PickerEntry::Access => (
            name.as_str(),
            choice.description.as_deref().unwrap_or_default().trim(),
        ),
    };
    let font = cpui::Font::ui(ui.theme().text_size(13.)).weight(cpui::FontWeight::MEDIUM);
    // The 20-pixel mark and the 10-pixel gap after it, the check with its gap, and the meters.
    let check = if checked { 18. } else { 0. };
    let meters = if look.meters { METERS_WIDTH + 10. } else { 0. };
    let text = (look.row - 30. - meters).max(0.);
    let natural = ui.font_system().measure(font, title).ceil() + 1.;
    let width = natural.min((text - check).max(0.));
    let check = checked.then(|| assets::icon_color_at(ui, "check", false, look.accent, 14.));
    ui.column().w(text).children(|ui| {
        ui.row().w_fill().gap(4).items_center().children(|ui| {
            let label = ui
                .text(title)
                .text_size(13.)
                .font_medium()
                .text_color(look.strong)
                .w(width)
                .truncate();
            if width < natural {
                label.tooltip(name);
            } else {
                drop(label);
            }
            if let Some(check) = &check {
                ui.image(check).size(14, 14);
            }
        });
        if !description.is_empty() {
            let body = ui
                .text(description)
                .text_size(12.)
                .text_color(look.secondary)
                .w(text);
            if matches!(entry, PickerEntry::Model(_)) {
                body.truncate();
            }
        }
    });
}

/// One line of "More models": the agent's mark, the name and a check when chosen, filled as the
/// picker's rows are. What the model is for shows under the list while the row is lit.
pub(super) fn more_row(
    ui: &mut Ui<'_>,
    look: &PickerLook,
    mark: &cpui::Bitmap,
    name: &str,
    checked: bool,
    width: f32,
) -> (cpui::Response, bool) {
    let font = cpui::Font::ui(ui.theme().text_size(13.)).weight(cpui::FontWeight::MEDIUM);
    // The flyout's 4-pixel inset and a row's 8 on both sides, the 20-pixel mark and its gap,
    // and the check with its gap.
    let check = if checked { 18. } else { 0. };
    let room = (width - 24. - 30. - check).max(0.);
    let text = (ui.font_system().measure(font, name).ceil() + 1.).min(room);
    let check = checked.then(|| assets::icon_color_at(ui, "check", false, look.accent, 14.));
    let mut lit_now = false;
    let row = ui.menu_option_row(name, checked, |ui, lit| {
        lit_now = lit;
        let background = match (lit, checked) {
            (true, _) => look.fill,
            (false, true) => look.fill.alpha(0.6),
            (false, false) => look.fill.alpha(0.),
        };
        ui.row()
            .w_fill()
            .min_h(32)
            .px(8)
            .gap(10)
            .items_center()
            .rounded(6)
            .bg(background)
            .children(|ui| {
                ui.row()
                    .w(20)
                    .h(20)
                    .items_center()
                    .justify_center()
                    .children(|ui| {
                        ui.image(mark).size(16, 16);
                    });
                ui.row().gap(4).items_center().children(|ui| {
                    ui.text(name)
                        .text_size(13.)
                        .font_medium()
                        .text_color(look.strong)
                        .w(text)
                        .truncate();
                    if let Some(check) = &check {
                        ui.image(check).size(14, 14);
                    }
                });
            });
    });
    (row, lit_now)
}

/// One line of a list: the name, and a check when chosen; the description shows as a tooltip.
/// Returns whether it was chosen.
pub(super) fn flyout_row(
    ui: &mut Ui<'_>,
    look: &PickerLook,
    name: &str,
    description: Option<&str>,
    checked: bool,
    width: f32,
) -> bool {
    let font = cpui::Font::ui(ui.theme().text_size(13.));
    let check = if checked { 18. } else { 0. };
    let room = (width - 16. - check).max(0.);
    let text = (ui.font_system().measure(font, name).ceil() + 1.).min(room);
    let check = checked.then(|| assets::icon_color_at(ui, "check", false, look.accent, 14.));
    let row = ui.menu_option_row(name, checked, |ui, lit| {
        let background = if lit { look.fill } else { look.fill.alpha(0.) };
        ui.row()
            .w_fill()
            .min_h(32)
            .px(8)
            .gap(4)
            .items_center()
            .rounded(6)
            .bg(background)
            .children(|ui| {
                ui.text(name)
                    .text_size(13.)
                    .text_color(look.strong)
                    .w(text)
                    .truncate();
                if let Some(check) = &check {
                    ui.image(check).size(14, 14);
                }
            });
    });
    if let Some(description) = description.filter(|description| !description.is_empty()) {
        ui.tooltip(&row, description);
    }
    row.clicked()
}
