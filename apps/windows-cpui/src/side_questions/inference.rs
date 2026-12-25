//! Side chat overrides are local to this panel. Only show choices offered by the agent.
use super::Words;
use crate::assets;
use arco_proto::{ConfigOption, rpc::SideChatOptions};
use cpui::Ui;
fn option_label(value: &str) -> &str {
    match value {
        "priority" | "fast" => "Fast",
        "default" => "Standard",
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "XHigh",
        "max" => "Max",
        "ultra" => "Ultra",
        "" => "—",
        _ => value,
    }
}

fn option_trigger(
    ui: &mut Ui<'_>,
    title: &str,
    icon: &str,
    inherited: bool,
    value: &str,
    width: f32,
) -> cpui::Response {
    let theme = ui.theme();
    // As in the main composer. A choice of its own has a pill, one of the conversation's has none.
    let ink = theme.foreground.alpha(0.8);
    let glyph = assets::icon_color_at(ui, icon, false, ink, 14.);
    let arrow = assets::icon_color_at(ui, "chevron-down", false, theme.muted_foreground, 11.);
    let response = ui.row().w(width).children(|ui| {
        ui.action_row(title, None, |ui, r| {
            let fill = if r.hovered() || r.focused() {
                theme.foreground.alpha(0.08)
            } else if inherited {
                theme.foreground.alpha(0.)
            } else {
                theme.foreground.alpha(0.055)
            };
            ui.row()
                .w_fill()
                .h(27)
                .px(5)
                .gap(4)
                .items_center()
                .rounded(8)
                .bg(fill)
                .children(|ui| {
                    ui.image(&glyph).size(14, 14);
                    ui.text(value)
                        .text_color(ink)
                        .text_size(12.)
                        .font_medium()
                        .w_fill()
                        .truncate();
                    ui.image(&arrow).size(11, 11);
                });
        })
    });
    ui.tooltip(&response, format_args!("{title} · {value}"));
    response
}

fn option_row(
    ui: &mut Ui<'_>,
    label: &str,
    selected: bool,
    inherited: Option<&str>,
    hint: Option<&str>,
) -> bool {
    ui.menu_option_row(label, selected, |ui, lit| {
        let accent = ui.theme().accent;
        let muted = ui.theme().muted_foreground;
        let color = if selected { accent } else { muted };
        let fill = if selected {
            accent.alpha(if lit { 0.18 } else { 0.11 })
        } else {
            ui.theme().foreground.alpha(if lit { 0.07 } else { 0. })
        };
        ui.row()
            .w_fill()
            .px(10)
            .py(7)
            .gap(9)
            .items_center()
            .rounded(7)
            .bg(fill)
            .children(|ui| {
                option_icon(ui, label, color, muted, inherited.is_some());
                ui.column().w_fill().gap(2).children(|ui| {
                    ui.text(label).text_size(13.).font_medium();
                    if let Some(hint) = hint {
                        ui.text(hint).text_size(11.).muted().w_fill();
                    }
                });
                if let Some(value) = inherited {
                    let font = cpui::Font::ui(ui.theme().text_size(12.));
                    let width = (ui.font_system().measure(font, value).ceil() + 1.).min(80.);
                    ui.text(value).text_size(12.).muted().w(width).truncate();
                }
                if selected {
                    let check = assets::icon_color_at(ui, "check", false, accent, 15.);
                    ui.image(&check).size(15, 15);
                }
            });
    })
    .clicked()
}

fn option_icon(
    ui: &mut Ui<'_>,
    label: &str,
    color: cpui::Color,
    muted: cpui::Color,
    inherit: bool,
) {
    ui.row()
        .w(18)
        .justify_center()
        .items_center()
        .children(|ui| {
            let level = ["Low", "Medium", "High", "XHigh", "Max", "Ultra"]
                .iter()
                .position(|&s| s == label);
            if let Some(level) = level {
                ui.row().gap(1).items_end().children(|ui| {
                    for i in 0..6 {
                        let bar = if i <= level { color } else { muted.alpha(0.22) };
                        ui.column()
                            .w(2)
                            .h(4. + i as f32 * 2.)
                            .rounded(1)
                            .bg(bar)
                            .children(|_| {});
                    }
                });
            } else {
                let icon = match label {
                    "Fast" => "zap",
                    "Standard" => "history",
                    _ if inherit => "layers",
                    _ => "brain",
                };
                let glyph = assets::icon_color_at(ui, icon, false, color, 15.);
                ui.image(&glyph).size(15, 15);
            }
        });
}

fn choice_menu(
    ui: &mut Ui<'_>,
    option: &ConfigOption,
    choice: &mut Option<String>,
    title: &str,
    labels: &Words,
) {
    let speed = option.id == "serviceTier";
    ui.column().w(248).p(2).gap(1).children(|ui| {
        ui.menu_label(title);
        if option_row(
            ui,
            labels.inherit,
            choice.is_none(),
            Some(option_label(&option.current_value)),
            None,
        ) {
            *choice = None;
        }
        ui.menu_separator();
        for candidate in option.choices.iter().filter(|candidate| !candidate.danger) {
            let id = match candidate.value.as_str() {
                "fast" if speed => "priority",
                "priority" | "default" if speed => candidate.value.as_str(),
                _ if speed => continue,
                _ => candidate.value.as_str(),
            };
            let hint = (speed && id == "priority").then_some(labels.fast_cost);
            if option_row(
                ui,
                option_label(id),
                choice.as_deref() == Some(id),
                None,
                hint,
            ) {
                *choice = Some(id.to_owned());
            }
        }
    });
}

pub(super) fn controls(
    ui: &mut Ui<'_>,
    options: &[ConfigOption],
    parent: Option<&str>,
    selected: &mut SideChatOptions,
    labels: &Words,
    codex: bool,
    disabled: bool,
) {
    let option = |id: &str| options.iter().find(|o| o.id == id);
    let model = option("model")
        .map(|o| o.current_value.as_str())
        .filter(|s| !s.is_empty())
        .or(parent);
    let can_override = codex && model.is_some();
    let effort = option("effort");
    let speed = option("serviceTier");
    let slots = [
        (
            effort,
            &mut selected.effort,
            "brain",
            labels.effort,
            labels.effort_short,
        ),
        (
            speed,
            &mut selected.service_tier,
            "zap",
            labels.speed,
            labels.speed_short,
        ),
    ];
    ui.row()
        .w_fill()
        .gap(2)
        .items_center()
        .disabled(disabled)
        .children(|ui| {
            let available = ui.available_width();
            let room = available - 66.;
            let cap = (room / 2.).clamp(58., 114.);
            model_indicator(ui, model, labels, available, codex, cap);
            for (entry, choice, icon, title, fallback) in slots {
                let slot = Setting {
                    entry,
                    choice,
                    icon,
                    title,
                    fallback,
                };
                slot.show(ui, labels, cap, can_override);
            }
            ui.spacer();
        });
}

struct Setting<'a> {
    entry: Option<&'a ConfigOption>,
    choice: &'a mut Option<String>,
    icon: &'static str,
    title: &'static str,
    fallback: &'static str,
}
impl Setting<'_> {
    fn show(self, ui: &mut Ui<'_>, labels: &Words, cap: f32, can_override: bool) {
        let Setting {
            entry,
            choice,
            icon,
            title,
            fallback,
        } = self;
        let theme = ui.theme();
        let value = choice
            .as_deref()
            .or_else(|| entry.map(|o| o.current_value.as_str()))
            .filter(|v| !v.is_empty())
            .map(option_label)
            .unwrap_or(fallback);
        let font = cpui::Font::ui(theme.text_size(12.));
        let width = (ui.font_system().measure(font, value).ceil() + 46.).min(cap);
        let trigger = option_trigger(ui, title, icon, choice.is_none(), value, width);
        ui.dropdown_menu(&trigger)
            .side(cpui::Side::Top)
            .align(cpui::Align::End)
            .children(|ui| {
                if let Some(option) = entry.filter(|o| can_override && selectable(o)) {
                    choice_menu(ui, option, choice, title, labels);
                } else {
                    inherited_menu(ui, choice, title, labels);
                }
            });
    }
}
fn model_indicator(
    ui: &mut Ui<'_>,
    model: Option<&str>,
    labels: &Words,
    available: f32,
    codex: bool,
    cap: f32,
) {
    let theme = ui.theme();
    let color = theme.foreground.alpha(0.8);
    let name = model
        .map(model_name)
        .unwrap_or(if codex { "Codex" } else { labels.follow });
    let font = cpui::Font::ui(theme.text_size(12.));
    let icon_space = if available >= 260. { 18. } else { 0. };
    let width = (ui.font_system().measure(font, name).ceil() + icon_space + 14.)
        .min((available - 2. * cap - 6.).max(32.));
    ui.row()
        .w(width)
        .gap(4)
        .px(4)
        .items_center()
        .children(|ui| {
            if available >= 260. {
                let quiet = theme.muted_foreground;
                let icon = assets::icon_color_at(ui, "sparkles", false, quiet, 14.);
                ui.image(&icon).size(14, 14);
            }
            ui.text(name)
                .text_size(12.)
                .font_medium()
                .text_color(color)
                .w_fill()
                .truncate()
                .tooltip(format_args!(
                    "{} · {}",
                    labels.inherit,
                    model.unwrap_or(name)
                ));
        });
}
fn model_name(id: &str) -> &str {
    match id {
        "gpt-6.2-sol" => "6.2 Sol",
        "gpt-6.3-astra" => "6.3 Astra",
        other => other,
    }
}

fn selectable(option: &ConfigOption) -> bool {
    option.choices.iter().any(|c| {
        !c.danger
            && (option.id != "serviceTier"
                || matches!(c.value.as_str(), "priority" | "fast" | "default"))
    })
}

fn inherited_menu(ui: &mut Ui<'_>, choice: &mut Option<String>, title: &str, labels: &Words) {
    ui.column().w(232).gap(4).p(4).children(|ui| {
        ui.menu_label(title);
        if option_row(
            ui,
            labels.inherit,
            choice.is_none(),
            Some(labels.follow),
            None,
        ) {
            *choice = None;
        }
        ui.row().w_fill().px(10).py(6).children(|ui| {
            ui.text(labels.auto_only).text_size(12.).muted().w_fill();
        });
    });
}
