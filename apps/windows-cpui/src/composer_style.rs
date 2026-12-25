use crate::assets;
use arco_proto::{ConfigCategory, ConfigChoice, ConfigOption};
use cpui::{Font, IconSource, Response, Theme, Ui};

const ICON_SIZE: f32 = 16.;

pub(super) fn controls(ui: &Ui<'_>) -> Theme {
    let mut theme = ui.theme();
    theme.font_size_sm = theme.font_size;
    theme.control_height_sm = 28.;
    theme.radius = 6.;
    theme.spacing = 8.;
    theme.disabled_opacity = 0.64;
    theme.foreground = theme.foreground.alpha(0.8);
    // CPUI hovers ghost buttons with `muted`; the original UI uses the `accent` token.
    theme.muted = assets::color(&assets::current_palette()["accent"]);
    theme
}

pub(super) fn trigger(
    ui: &mut Ui<'_>,
    label: &str,
    icon: impl Into<IconSource>,
    width: f32,
    tooltip: Option<&str>,
) -> Response {
    ui.with_theme(trigger_theme(ui), |ui| {
        let button = ui
            .button(label)
            .icon(icon)
            .icon_size(ICON_SIZE)
            .ghost()
            .small()
            .align_start()
            .truncate()
            .w(width);
        match tooltip {
            Some(tooltip) => button.tooltip(tooltip).response(),
            None => button.response(),
        }
    })
}

/// The original's option trigger: `px-2` and `gap-1.5`, less the icons' `-mx-0.5`, so 7 pixels
/// in from each side and 4 between the parts, with the control radius of 8.
fn trigger_theme(ui: &Ui<'_>) -> Theme {
    let mut theme = controls(ui);
    theme.spacing = 5.6;
    theme.radius = 8.;
    theme
}

pub(super) fn width(ui: &Ui<'_>, label: &str, maximum: f32) -> f32 {
    let theme = trigger_theme(ui);
    // CPUI's small button has two 1.25-spacing paddings and a 0.75-spacing gap.
    let chrome = ICON_SIZE + 3.25 * theme.spacing;
    let font = Font::ui(theme.font_size_sm);
    (ui.font_system().measure(font, label) + chrome)
        .ceil()
        .clamp(72., maximum.max(72.))
}

pub(super) fn label(option: &ConfigOption) -> &str {
    option
        .choices
        .iter()
        .find(|choice| choice.value == option.current_value)
        .map(|choice| choice.name.as_str())
        .unwrap_or(&option.name)
}

/// The options the model control at the composer's end shows, and no other control does.
#[derive(Clone, Default)]
pub(super) struct Chip {
    pub(super) model: Option<usize>,
    pub(super) effort: Option<usize>,
    /// The model's own settings, such as a speed tier, under the efforts. They join the control
    /// only when there is a model or an effort to open it from.
    pub(super) settings: Vec<usize>,
}

impl Chip {
    pub(super) fn contains(&self, index: usize) -> bool {
        self.model == Some(index)
            || self.effort == Some(index)
            || self.settings.binary_search(&index).is_ok()
    }
}

pub(super) fn model_indices(options: &[ConfigOption]) -> (Option<usize>, Option<usize>) {
    let first = |category| {
        options
            .iter()
            .position(|option| option.category == category)
    };
    (
        first(ConfigCategory::Model),
        first(ConfigCategory::ThoughtLevel),
    )
}

pub(super) fn chip(options: &[ConfigOption]) -> Chip {
    let (model, effort) = model_indices(options);
    let settings = if model.is_some() || effort.is_some() {
        (0..options.len())
            .filter(|&index| options[index].category == ConfigCategory::Other)
            .collect()
    } else {
        Vec::new()
    };
    Chip {
        model,
        effort,
        settings,
    }
}

/// The value that turns planning on, wherever an agent puts it: in its permission modes or in a
/// mode of its own.
const PLAN: &str = "plan";

/// Only offer a shortcut when the provider names both a safe return value and a plan.
/// A shared mode (e.g. Plan, Accept edits, Turbo) remains one option on the wire.
#[derive(Clone, Copy)]
pub(super) struct Plan<'a> {
    pub index: usize,
    pub on: &'a ConfigChoice,
    pub off: &'a ConfigChoice,
    pub active: bool,
}

impl<'a> Plan<'a> {
    pub(super) fn target(self) -> &'a ConfigChoice {
        if self.active { self.off } else { self.on }
    }
}

pub(super) fn plan(options: &[ConfigOption]) -> Option<Plan<'_>> {
    let mut candidates = options.iter().enumerate().filter_map(|(index, option)| {
        if option.category != ConfigCategory::Mode {
            return None;
        }
        let safe = |value: &str| {
            option
                .choices
                .iter()
                .find(|choice| !choice.danger && choice.value.eq_ignore_ascii_case(value))
        };
        let on = safe(PLAN)?;
        let off = safe("default")?;
        let active = current(option)?.value == on.value;
        Some(Plan {
            index,
            on,
            off,
            active,
        })
    });
    let candidate = candidates.next()?;
    candidates.next().is_none().then_some(candidate)
}

const PLAN_GAP: f32 = 6.;
const PLAN_TRACK: f32 = 32.;
pub(super) const COMPACT_PLAN: f32 = ICON_SIZE + PLAN_GAP + PLAN_TRACK + 2. * 3.;

pub(super) fn plan_switch(ui: &mut Ui<'_>, plan: Plan<'_>, room: f32) -> bool {
    let theme = controls(ui);
    let name = &plan.on.name;
    let label = ui
        .font_system()
        .measure(Font::ui(theme.font_size), name)
        .ceil();
    let show_label = ICON_SIZE + label + PLAN_TRACK + 2. * PLAN_GAP + 12. <= room;
    // Keep the checklist beside the switch even at the model picker's minimum width.
    let (icon_size, gap, track, height, padding) = if room < COMPACT_PLAN {
        (14., 4., 26., 16., 0.)
    } else {
        (
            ICON_SIZE,
            PLAN_GAP,
            PLAN_TRACK,
            18.,
            if show_label { 6. } else { 3. },
        )
    };
    let mut active = plan.active;
    let (changed, row) = ui
        .row()
        .h(theme.control_height_sm)
        .px(padding)
        .gap(gap)
        .items_center()
        .rounded(theme.radius)
        .hover(|style| style.bg(theme.muted))
        .children_with_response(|ui| {
            let color = if plan.active {
                theme.accent
            } else {
                theme.muted_foreground
            };
            let icon = assets::icon_color_at(ui, "list-todo", false, color, icon_size);
            ui.image(&icon).size(icon_size, icon_size);
            if show_label {
                ui.text(name).text_color(theme.foreground);
            }
            ui.switch(&mut active, "")
                .size(track, height)
                .aria_label(name)
                .changed()
        });
    if row.hovered() {
        ui.set_cursor(cpui::CursorIcon::Pointer);
    }
    if plan.active {
        ui.tooltip(
            &row,
            format!("{} → {}", assets::t("item.plan"), plan.off.name),
        );
    } else if !show_label {
        ui.tooltip(&row, name);
    }
    changed || row.clicked()
}

/// Group modes by capability, leaving a dedicated planning switch out of the menu.
pub(super) fn access(options: &[ConfigOption], plan: Option<Plan<'_>>) -> Vec<usize> {
    let rank = |option: &ConfigOption| {
        let id = option.id.to_ascii_lowercase();
        if id.contains("sandbox") || id.contains("permission") {
            0
        } else if id.contains("approval") {
            1
        } else {
            2
        }
    };
    let mut modes: Vec<usize> = (0..options.len())
        .filter(|&index| {
            options[index].category == ConfigCategory::Mode
                && !plan.is_some_and(|p| p.index == index && options[index].choices.len() == 2)
        })
        .collect();
    modes.sort_by_key(|&index| rank(&options[index]));
    modes
}

pub(super) fn current(option: &ConfigOption) -> Option<&ConfigChoice> {
    option
        .choices
        .iter()
        .find(|choice| choice.value == option.current_value)
}

/// Dangerous choices must remain visible even during planning.
pub(super) fn access_shown(options: &[ConfigOption], access: &[usize]) -> Option<usize> {
    access
        .iter()
        .copied()
        .find(|&index| current(&options[index]).is_some_and(|choice| choice.danger))
        .or_else(|| access.first().copied())
}

/// The icon of an access level, the same for every agent: a raised hand where the agent asks
/// first, a pencil where it edits by itself, a checklist while it only plans, sparkles where it
/// decides what is safe, and a warning where nothing is checked.
pub(super) fn level_icon(choice: &ConfigChoice) -> &'static str {
    if choice.danger {
        return "triangle-alert";
    }
    match choice.value.as_str() {
        PLAN => "list-todo",
        "acceptEdits" | "accept-edits" | "workspace-write" | ":workspace" => "pencil",
        "auto" | "agent" => "sparkles",
        _ => "hand",
    }
}

pub(super) fn switch_parts(option: &ConfigOption) -> Option<(usize, usize)> {
    if option.category != ConfigCategory::Other || option.choices.len() != 2 {
        return None;
    }
    match (
        option.choices[0].value.as_str(),
        option.choices[1].value.as_str(),
    ) {
        ("false", "true") => return Some((0, 1)),
        ("true", "false") => return Some((1, 0)),
        _ => {}
    }
    let speed = [&option.id, &option.name]
        .iter()
        .any(|text| text.to_ascii_lowercase().contains("speed"));
    speed.then_some((0, 1))
}

pub(crate) fn send(ui: &mut Ui<'_>, label: &str, enabled: bool, stop: bool) -> bool {
    send_button(ui, label, enabled, stop, false)
}

/// The send button while the conversation is being prepared, such as its worktree created.
pub(crate) fn busy(ui: &mut Ui<'_>, label: &str) {
    send_button(ui, label, false, false, true);
}

pub(crate) fn action_theme(mut theme: cpui::Theme, enabled: bool) -> cpui::Theme {
    theme.disabled_opacity = 1.;
    if enabled {
        theme.accent = theme.foreground.mix(theme.surface, 0.04);
        theme.accent_hover = theme.foreground.mix(theme.surface, 0.16);
        theme.accent_active = theme.foreground.mix(theme.surface, 0.25);
        theme.accent_foreground = theme.surface;
    } else {
        theme.accent = theme.surface.mix(theme.foreground, 0.08);
        theme.accent_hover = theme.accent;
        theme.accent_active = theme.accent;
        theme.accent_foreground = theme.muted_foreground;
    }
    theme
}

fn send_button(ui: &mut Ui<'_>, label: &str, enabled: bool, stop: bool, loading: bool) -> bool {
    // Once there is something to send, it has the full color of the accent.
    let mut theme = if enabled && !stop && !loading {
        ui.theme()
    } else {
        action_theme(ui.theme(), enabled)
    };
    theme.control_height = 32.;
    theme.radius = 16.;
    if enabled && stop {
        theme.accent = theme
            .surface
            .mix(theme.danger, if theme.is_dark() { 0.18 } else { 0.10 });
        theme.accent_hover = theme.accent.mix(theme.danger, 0.10);
        theme.accent_active = theme.accent.mix(theme.danger, 0.17);
        theme.accent_foreground = theme
            .danger
            .mix(theme.foreground, if theme.is_dark() { 0.32 } else { 0.12 });
    }
    let (name, size) = if stop {
        ("composer-stop", 16.)
    } else {
        ("composer-send", 18.)
    };
    let icon =
        (!loading).then(|| assets::icon_color_at(ui, name, false, theme.accent_foreground, size));
    ui.with_theme(theme, |ui| {
        let button = ui.button(label);
        let button = match icon {
            Some(icon) => button.icon(&icon),
            None => button,
        };
        button
            .icon_size(if loading { 16. } else { size })
            .icon_only()
            .primary()
            .tooltip(label)
            .disabled(!enabled)
            .loading(loading)
            .clicked()
    })
}

#[path = "composer_style/tests.rs"]
#[cfg(test)]
mod tests;
