use super::*;

// Two side insets, the folder or branch icon, two gaps and the chevron.
pub(super) const PLACE_CHROME: f32 = 8. + 14. + 6. + 6. + 12. + 8.;

/// A 28-pixel tray trigger: what `draw` puts in, of `text` wide with a 14-pixel icon, then a
/// chevron, as the new conversation's.
pub(super) fn place_trigger(
    ui: &mut Ui<'_>,
    look: &Look,
    label: &str,
    text: f32,
    draw: impl FnOnce(&mut Ui<'_>),
) -> Response {
    let width = PLACE_CHROME + text;
    let mut trigger = None;
    ui.row().w(width).children(|ui| {
        trigger = Some(ui.action_row(label, None, |ui, response| {
            ui.row()
                .w_fill()
                .h(28)
                .px(8)
                .gap(6)
                .items_center()
                .rounded(6)
                .bg(row_background(look, response.hovered()))
                .children(|ui| {
                    draw(ui);
                    let chevron = assets::icon_color_at(
                        ui,
                        "chevron-down",
                        false,
                        look.muted.alpha(0.7),
                        12.,
                    );
                    ui.image(&chevron).size(12, 12);
                });
        }));
    });
    trigger.expect("the trigger row runs its children")
}

/// The menu above a tray trigger: `items` as icon, text key and the action it asks for.
pub(super) fn place_menu(
    ui: &mut Ui<'_>,
    look: &Look,
    trigger: &Response,
    items: &[(&str, &'static str, PlaceAction)],
    action: &mut Option<PlaceAction>,
) {
    ui.dropdown_menu(trigger)
        .side(cpui::Side::Top)
        .align(cpui::Align::Start)
        .children(|ui| {
            for &(icon, key, choice) in items {
                let icon = assets::icon_color_at(ui, icon, false, look.muted, 16.);
                if ui.menu_item(assets::t(key)).icon(&icon).clicked() {
                    *action = Some(choice);
                }
            }
        });
}

pub(super) fn row_background(look: &Look, active: bool) -> Color {
    if active {
        look.hover
    } else {
        look.hover.alpha(0.)
    }
}

pub(super) fn check(ui: &mut Ui<'_>, look: &Look) {
    let icon = assets::icon_color_at(ui, "check", false, look.foreground, 14.);
    ui.image(&icon).size(14, 14);
}

/// The icons of the menu take one column, so that all its words start on the same line.
pub(super) fn mark(ui: &mut Ui<'_>, look: &Look, name: &str) {
    const SLOT: f32 = 18.;
    let icon = assets::icon_color_at(ui, name, false, look.muted, 16.);
    ui.row()
        .w(SLOT)
        .justify_center()
        .children(|ui| drop(ui.image(&icon).size(16, 16)));
}

pub(super) fn quick_entry(
    ui: &mut Ui<'_>,
    look: &Look,
    label: &str,
    active: bool,
    selected: bool,
) -> Response {
    ui.action_row(label, None, |ui, _| {
        ui.row()
            .w_fill()
            .h(QUICK_ROW)
            .px(8)
            .gap(10)
            .items_center()
            .rounded(4)
            .bg(row_background(look, active))
            .children(|ui| {
                mark(ui, look, "message-square");
                ui.text(label).text_size(look.size).truncate().w_fill();
                if selected {
                    check(ui, look);
                }
            });
    })
}

pub(super) fn project_entry(
    ui: &mut Ui<'_>,
    look: &Look,
    candidate: &Candidate,
    active: bool,
    selected: bool,
) -> Response {
    let response = ui.action_row(&candidate.name, None, |ui, _| {
        ui.row()
            .w_fill()
            .h(PROJECT_ROW)
            .px(8)
            .gap(10)
            .items_center()
            .rounded(4)
            .bg(row_background(look, active))
            .children(|ui| {
                assets::project_folder(ui, 20.);
                ui.column().w_fill().gap(1).children(|ui| {
                    ui.text(&candidate.name)
                        .text_size(look.size)
                        .font_medium()
                        .truncate()
                        .w_fill();
                    ui.text(&candidate.tilde)
                        .mono()
                        .text_size(11.)
                        .muted()
                        .truncate()
                        .w_fill();
                });
                if candidate.pinned {
                    let icon = assets::icon_color_at(ui, "pin", false, look.muted.alpha(0.6), 12.);
                    ui.image(&icon)
                        .size(12, 12)
                        .aria_label(assets::t("sidebar.pin"));
                }
                if selected {
                    check(ui, look);
                }
            });
    });
    // The row's 8-pixel insets, the 18-pixel mark and its 10-pixel gap, and the pin and check
    // with their gaps.
    let room = response.rect().w
        - 16.
        - 28.
        - if candidate.pinned { 22. } else { 0. }
        - if selected { 24. } else { 0. };
    assets::tooltip_if_clipped(
        ui,
        &response,
        &candidate.tilde,
        Font::mono(ui.theme().text_size(11.)),
        room,
    );
    response
}
