use super::{
    PickerEntry, PickerLook, Ui, assets, capitalized, composer_style, flyout_row, picker_head,
    picker_row,
};

/// The reasoning effort: its name on a line of its own, then the levels as segments that share
/// the row; a segment's tooltip says what its level is for. Levels whose names do not fit side
/// by side are listed instead. Returns the level picked this frame.
pub(super) fn effort_control(
    ui: &mut Ui<'_>,
    look: &PickerLook,
    option: &arco_proto::ConfigOption,
    confirm_current: bool,
) -> Option<String> {
    let mut selection = None;
    let names: Vec<String> = option
        .choices
        .iter()
        .map(|choice| capitalized(&choice.name))
        .collect();
    let fits = effort_fits(ui, look.row, &names);

    // Match the model rows inside the panel's inset.
    ui.column()
        .w_fill()
        .px(8)
        .pt(8)
        .pb(10)
        .gap(8)
        .children(|ui| {
            ui.text(&option.name)
                .text_size(13.)
                .text_color(look.secondary)
                .w_fill()
                .truncate();
            if !fits {
                for (choice, name) in option.choices.iter().zip(&names) {
                    let checked = choice.value == option.current_value;
                    let description = choice.description.as_deref();
                    if flyout_row(ui, look, name, description, checked, look.row) {
                        selection = (confirm_current || !checked).then(|| choice.value.clone());
                    }
                }
                return;
            }
            let theme = effort_theme(ui, look);
            selection = effort_segments(ui, theme, option, &names, confirm_current);
        });
    selection
}

fn effort_segments(
    ui: &mut Ui<'_>,
    theme: cpui::Theme,
    option: &arco_proto::ConfigOption,
    names: &[String],
    confirm_current: bool,
) -> Option<String> {
    let mut value = option.current_value.clone();
    let mut clicked = false;
    let changed = ui.with_theme(theme, |ui| {
        ui.segmented(&mut value)
            .small()
            .inset(2.)
            .w_fill()
            .aria_label(&option.name)
            .children(|group| {
                for (choice, name) in option.choices.iter().zip(names) {
                    let item = group.item(choice.value.clone(), name);
                    let item = if let Some(description) = choice
                        .description
                        .as_deref()
                        .filter(|description| !description.is_empty())
                    {
                        item.tooltip(description)
                    } else {
                        item
                    };
                    clicked |= item.response().clicked();
                }
            })
    });
    (changed || (confirm_current && clicked)).then_some(value)
}

fn effort_fits(ui: &Ui<'_>, room: f32, names: &[String]) -> bool {
    // A small segment pads its name with 10/14 of 1.25 spacings on each side, and the track
    // keeps 2 pixels around and between the segments.
    let segment = cpui::Font::ui(ui.theme().text_size(12.)).weight(cpui::FontWeight::MEDIUM);
    let padding = 2. * ui.theme().spacing * 1.25 * 10. / 14.;
    let fonts = ui.font_system();
    let natural: f32 = names
        .iter()
        .map(|name| fonts.measure(segment, name).ceil() + padding)
        .sum();
    natural + 2. * (names.len() + 1) as f32 <= room
}

fn effort_theme(ui: &Ui<'_>, look: &PickerLook) -> cpui::Theme {
    let mut theme = ui.theme();
    theme.control_height_sm = 28.;
    theme.font_size_sm = ui.theme().text_size(12.);
    theme.radius = 8.;
    theme.radius_sm = 6.;
    // The track is the rows' hover fill; in dark themes the default surface would sink
    // into it, so the chosen segment's card is lifted with the foreground instead.
    theme.muted = look.fill;
    if theme.is_dark() {
        theme.surface = look.strong.alpha(0.16);
    }
    theme
}

/// A speed tier as a switch beside `icon`, named after
/// the choice at `on`. Returns the choice made this frame.
pub(super) fn switch_row(
    ui: &mut Ui<'_>,
    look: &PickerLook,
    option: &arco_proto::ConfigOption,
    icon: &str,
    off: usize,
    on: usize,
) -> Option<String> {
    let (Some(off), Some(on)) = (option.choices.get(off), option.choices.get(on)) else {
        return None;
    };
    let mut enabled = option.current_value == on.value;
    let label = if on.value == "true" {
        option.name.as_str()
    } else {
        &on.name
    };
    let icon = assets::icon_color_at(ui, icon, false, look.secondary, 16.);
    let mut changed = false;
    let (_, row) = ui
        .row()
        .w_fill()
        .h(32)
        .px(8)
        .gap(10)
        .items_center()
        .children_with_response(|ui| {
            ui.row()
                .w(20)
                .h(20)
                .items_center()
                .justify_center()
                .children(|ui| {
                    ui.image(&icon).size(16, 16);
                });
            ui.text(label)
                .text_size(13.)
                .text_color(look.strong)
                .w_fill()
                .truncate();
            changed = ui
                .switch(&mut enabled, "")
                .size(26, 16)
                .aria_label(label)
                .changed();
        });
    // The whole row toggles, as the rows above it choose; a click on the switch is its own.
    if row.clicked() && !changed {
        enabled = !enabled;
        changed = true;
    }
    let description = on.description.as_deref().or(option.description.as_deref());
    if let Some(description) = description.filter(|description| !description.is_empty()) {
        ui.tooltip(&row, description);
    }
    changed.then(|| if enabled { &on.value } else { &off.value }.clone())
}

pub(super) fn access_control(
    ui: &mut Ui<'_>,
    options: &[arco_proto::ConfigOption],
    access: &[usize],
    plan: Option<composer_style::Plan<'_>>,
    shown: usize,
    room: f32,
) -> (Option<(String, String)>, f32) {
    let palette = assets::current_palette();
    let red = assets::color(&palette["errorForeground"]);
    let option = &options[shown];
    let shared_plan = plan.is_some_and(|p| p.index == shown && p.active);
    let current = composer_style::current(option).filter(|_| !shared_plan);
    let danger = current.is_some_and(|choice| choice.danger);
    let label = if shared_plan {
        assets::t("settings.permissions")
    } else {
        composer_style::label(option)
    };
    let mut natural = composer_style::width(ui, label, 200.);
    // A shared mode relabels access while planning. Keep the switch in place on return.
    if let Some(plan) = plan.filter(|p| p.index == shown) {
        natural = natural
            .max(composer_style::width(ui, &plan.off.name, 200.))
            .max(composer_style::width(
                ui,
                assets::t("settings.permissions"),
                200.,
            ));
    }
    let mut theme = ui.theme();
    if danger {
        theme.foreground = red;
        theme.muted_foreground = red;
    }
    let trigger = access_trigger(ui, theme, current, label, natural, room);
    let picked = access_menu(ui, &trigger, options, access, plan, red);
    (picked, if room < 72. { 28. } else { natural.min(room) })
}

fn access_trigger(
    ui: &mut Ui<'_>,
    theme: cpui::Theme,
    current: Option<&arco_proto::ConfigChoice>,
    label: &str,
    natural: f32,
    room: f32,
) -> cpui::Response {
    let icon = assets::icon_color_at(
        ui,
        current.map_or("hand", composer_style::level_icon),
        false,
        theme.muted_foreground,
        16.,
    );
    ui.with_theme(theme, |ui| {
        if room < 72. {
            ui.with_theme(composer_style::controls(ui), |ui| {
                ui.button(label)
                    .icon(&icon)
                    .icon_only()
                    .small()
                    .ghost()
                    .tooltip(label)
                    .response()
            })
        } else {
            composer_style::trigger(
                ui,
                label,
                &icon,
                natural.min(room),
                (room < natural).then_some(label),
            )
        }
    })
}

fn access_menu(
    ui: &mut Ui<'_>,
    trigger: &cpui::Response,
    options: &[arco_proto::ConfigOption],
    access: &[usize],
    plan: Option<composer_style::Plan<'_>>,
    red: cpui::Color,
) -> Option<(String, String)> {
    let palette = assets::current_palette();
    let (window_width, window_height) = ui.window_size();
    let panel = 384_f32.min((window_width - 24.).max(160.));
    let max_height = (window_height - 180.).clamp(128., 440.);
    let muted = ui.theme().muted_foreground;
    let line = ui.theme().foreground;
    let look = PickerLook {
        fill: assets::color(&palette["accent"]),
        strong: line,
        secondary: muted,
        muted: muted.alpha(0.8),
        accent: assets::color(&palette["primary"]),
        bar: line.alpha(0.28),
        bar_off: line.alpha(0.08),
        row: panel - 2. * (4. + 8.) - 4.,
        meters: false,
        compact: false,
    };
    let mut picked = None;
    ui.popover(trigger)
        .side(cpui::Side::Top)
        .w(panel)
        .compact()
        .children(|ui| {
            ui.scroll()
                .w_fill()
                .max_h(max_height)
                .gap(0)
                .children(|ui| {
                    access_groups(ui, options, access, plan, red, look, &mut picked);
                });
        });
    picked
}
fn access_groups(
    ui: &mut Ui<'_>,
    options: &[arco_proto::ConfigOption],
    access: &[usize],
    plan: Option<composer_style::Plan<'_>>,
    red: cpui::Color,
    look: PickerLook,
    picked: &mut Option<(String, String)>,
) {
    for (group, &index) in access.iter().enumerate() {
        if group > 0 {
            ui.separator();
        }
        let option = &options[index];
        ui.column().w_fill().p(4).children(|ui| {
            if access.len() > 1 {
                picker_head(ui, &look, &option.name);
            }
            for choice in &option.choices {
                if plan.is_some_and(|p| p.index == index && p.on.value == choice.value) {
                    continue;
                }
                let mut row = look;
                if choice.danger {
                    row.strong = red;
                }
                let tint = if choice.danger { red } else { look.secondary };
                let mark =
                    assets::icon_color_at(ui, composer_style::level_icon(choice), false, tint, 16.);
                let checked = choice.value == option.current_value;
                if picker_row(ui, &row, &mark, choice, PickerEntry::Access, checked)
                    .row
                    .clicked()
                {
                    if !checked {
                        *picked = Some((option.id.clone(), choice.value.clone()));
                    }
                    ui.close_popover();
                }
            }
        });
    }
}

/// The picker's last line: the model under the pointer or the keyboard, else the chosen one, with
/// what it is for; then the keys that move through the list and choose.
pub(super) fn picker_foot(ui: &mut Ui<'_>, look: &PickerLook, caption: &str, width: f32) {
    picker_keys(ui, look, caption, width, &["↑↓", "↵"]);
}

pub(super) fn picker_keys(
    ui: &mut Ui<'_>,
    look: &PickerLook,
    caption: &str,
    width: f32,
    shown: &[&str],
) {
    let mut keys = ui.theme();
    keys.font_size_sm = ui.theme().text_size(11.);
    keys.muted = look.fill;
    keys.muted_foreground = look.secondary;
    // 12 on the left, 8 on the right, the gap before the keys, the panel's border, and the keys:
    // each pads its glyphs with 5 on both sides and is at least as wide as it is tall.
    let fonts = ui.font_system();
    let key = cpui::Font::ui(keys.font_size_sm).weight(cpui::FontWeight::MEDIUM);
    let cap = keys.font_size_sm + 8.;
    let keys_width: f32 = shown
        .iter()
        .map(|glyphs| (fonts.measure(key, glyphs).ceil() + 10.).max(cap) + 4.)
        .sum::<f32>();
    let room = (width - 12. - 8. - 12. - 2. - keys_width).max(0.);
    let font = cpui::Font::ui(ui.theme().text_size(12.));
    let text = (ui.font_system().measure(font, caption).ceil() + 1.).min(room);
    ui.row()
        .w_fill()
        .min_h(36)
        .pl(12)
        .pr(8)
        .py(6)
        .gap(12)
        .items_center()
        .children(|ui| {
            ui.text(caption)
                .text_size(12.)
                .text_color(look.secondary)
                .w(text)
                .truncate();
            ui.spacer();
            ui.with_theme(keys, |ui| {
                ui.row().gap(4).items_center().children(|ui| {
                    for glyphs in shown {
                        ui.kbd(glyphs);
                    }
                });
            });
        });
}
