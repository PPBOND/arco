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

pub(super) fn chip(options: &[ConfigOption]) -> Chip {
    let first = |category| {
        options
            .iter()
            .position(|option| option.category == category)
    };
    let (model, effort) = (
        first(ConfigCategory::Model),
        first(ConfigCategory::ThoughtLevel),
    );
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
    let speed = [&option.id, &option.name]
        .iter()
        .any(|text| text.to_ascii_lowercase().contains("speed"));
    speed.then_some((0, 1))
}

pub(super) fn send(ui: &mut Ui<'_>, label: &str, enabled: bool, stop: bool) -> bool {
    send_button(ui, label, enabled, stop, false)
}

/// The send button while the conversation is being prepared, such as its worktree created.
pub(super) fn busy(ui: &mut Ui<'_>, label: &str) {
    send_button(ui, label, false, false, true);
}

fn send_button(ui: &mut Ui<'_>, label: &str, enabled: bool, stop: bool, loading: bool) -> bool {
    let palette = assets::current_palette();
    let mut theme = ui.theme();
    theme.control_height = 32.;
    theme.radius = 16.;
    theme.disabled_opacity = 1.;
    theme.accent = if !enabled {
        theme.foreground.alpha(0.12)
    } else if stop {
        theme.danger.alpha(0.9)
    } else {
        assets::color(&palette["messageAction"])
    };
    theme.accent_hover = if stop {
        theme.danger
    } else {
        assets::color(&palette["messageActionHover"])
    };
    theme.accent_active = theme.accent_hover;
    theme.accent_foreground = if !enabled {
        theme.muted_foreground
    } else if stop {
        theme.danger_foreground
    } else {
        assets::color(&palette["messageActionForeground"])
    };
    let icon = assets::icon_color_at(
        ui,
        if stop { "square" } else { "arrow-up" },
        false,
        theme.accent_foreground,
        16.,
    );
    ui.with_theme(theme, |ui| {
        ui.button(label)
            .icon(&icon)
            .icon_size(if stop { 12. } else { 16. })
            .icon_only()
            .primary()
            .tooltip(label)
            .disabled(!enabled)
            .loading(loading)
            .clicked()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use arco_proto::ConfigChoice;

    #[cfg(windows)]
    fn caption_pixels(label: &str, size: f32, dark: bool, truncate: bool, delta: f32) -> Vec<u32> {
        use cpui::{App, Context, IconName, Offscreen, Theme};
        struct Page {
            label: String,
            truncate: bool,
            delta: f32,
            width: f32,
        }
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.width = width(ui, &self.label, 208.) + self.delta;
                if self.truncate {
                    trigger(ui, &self.label, IconName::Cpu, self.width, None);
                } else {
                    ui.with_theme(trigger_theme(ui), |ui| {
                        ui.button(&self.label)
                            .icon(IconName::Cpu)
                            .icon_size(ICON_SIZE)
                            .ghost()
                            .small()
                            .align_start()
                            .w(self.width)
                            .tooltip(&self.label);
                    });
                }
            }
        }
        let prefs = serde_json::json!({"language":"en","themeId":"default"});
        assets::set_current(&prefs, dark);
        let theme = Theme {
            font_size: size,
            motion: 0.,
            ..assets::theme(&prefs, dark)
        };
        let mut context = Context::new(theme);
        let scale = 1.25;
        let mut target = Offscreen::with_fonts(320., 48., scale, &assets::fonts(&prefs)).unwrap();
        let mut page = Page {
            label: label.into(),
            truncate,
            delta,
            width: 0.,
        };
        for _ in 0..4 {
            context.frame(&mut target, &mut page);
        }
        let snapshot = target.snapshot();
        let start = (32. * scale).ceil() as usize;
        // Up to the trigger's end, where an ellipsis would show.
        let end = ((page.width - 2.) * scale).floor() as usize;
        (0..(28. * scale).ceil() as usize)
            .flat_map(|y| {
                snapshot.pixels
                    [y * snapshot.width as usize + start..y * snapshot.width as usize + end]
                    .iter()
                    .copied()
            })
            .collect()
    }

    #[cfg(windows)]
    #[test]
    fn short_trigger_captions_paint_without_ellipsis_at_real_dpi_and_decimal_sizes() {
        for size in [14., 15.5] {
            for dark in [false, true] {
                for label in [
                    "Codex",
                    "low",
                    "Read only",
                    "On request",
                    "只读",
                    "按需审批",
                ] {
                    assert_eq!(
                        caption_pixels(label, size, dark, true, 0.),
                        caption_pixels(label, size, dark, false, 0.),
                        "{label}, size={size}, dark={dark}"
                    );
                }
                // Wider than the 72-pixel least width, so the deficit reaches the caption.
                assert_ne!(
                    caption_pixels("On request", size, dark, true, -4.),
                    caption_pixels("On request", size, dark, false, -4.),
                    "The pixel assertion must detect the original four-pixel deficit"
                );
            }
        }
        let long = "Observer fixture model with a deliberately long capability label";
        assert_ne!(
            caption_pixels(long, 14., false, true, 0.),
            caption_pixels(long, 14., false, false, 0.)
        );
    }

    #[cfg(windows)]
    #[test]
    fn corrected_trigger_widths_keep_real_composer_neighbors_and_overflow_inside_narrow_cards() {
        use crate::test_driver::Driver;
        use cpui::{App, Context, Offscreen, Theme, accesskit::Role};
        use serde_json::json;
        struct Page(crate::Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        for window in [700., 900., 1281.6] {
            for fresh in [false, true] {
                let mut app = crate::render_tests::conversation_fixture();
                app.product.connected = true;
                app.product.prefs["chatFontSize"] = json!(15.5);
                app.product.agents = serde_json::from_value(json!([{"id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}}])).unwrap();
                app.product.options = [
                    (
                        "model",
                        ConfigCategory::Model,
                        "Observer fixture model with a deliberately long capability label",
                    ),
                    ("thinking", ConfigCategory::ThoughtLevel, "low"),
                    ("sandbox", ConfigCategory::Mode, "Read only"),
                    ("approvalPolicy", ConfigCategory::Mode, "On request"),
                ]
                .into_iter()
                .map(|(id, category, label)| ConfigOption {
                    id: id.into(),
                    name: id.into(),
                    category,
                    current_value: "current".into(),
                    description: None,
                    choices: vec![ConfigChoice {
                        value: "current".into(),
                        name: label.into(),
                        description: None,
                        group: None,
                        danger: false,
                    }],
                })
                .collect();
                if fresh {
                    app.selected.clear();
                    app.product.thread = None;
                    app.product.new_thread_open = true;
                }
                let fonts = assets::fonts(&app.product.prefs);
                let mut driver = Driver {
                    r: Offscreen::with_fonts(window, 820.8, 1.25, &fonts).unwrap(),
                    ctx: Context::new(Theme {
                        motion: 0.,
                        ..Theme::light()
                    }),
                    app: Page(app),
                };
                for _ in 0..5 {
                    driver.frame();
                }
                let input = driver
                    .node(Role::MultilineTextInput, assets::t("native.messageLabel"))
                    .bounds()
                    .unwrap();
                let chip = "Observer fixture model with a deliberately long capability label Low";
                let captions = [
                    chip,
                    "Observer fixture model with a deliberately long capability label",
                    "Low",
                    "Read only",
                    "On request",
                    "Codex",
                    assets::t("composer.add"),
                    assets::t("composer.send"),
                    assets::t("voice.dictate"),
                    assets::t("composer.moreOptions"),
                ];
                for (_, node) in driver.nodes().into_iter().filter(|(_, n)| {
                    n.role() == Role::Button
                        && n.label().is_some_and(|label| captions.contains(&label))
                        && n.bounds().is_some_and(|r| r.y0 >= input.y0)
                }) {
                    let rect = node.bounds().unwrap();
                    assert!(
                        rect.x0 >= input.x0 - 12. && rect.x1 <= input.x1 + 12. && rect.y1 <= 820.8,
                        "window={window},fresh={fresh},{}: {input:?} {rect:?}",
                        node.label().unwrap_or_default()
                    );
                }
                let model = driver.nodes().into_iter().find(|(_, n)| {
                    n.role() == Role::Button
                        && n.label()
                            == Some(
                                "Observer fixture model with a deliberately long capability label",
                            )
                });
                if let Some((_, node)) = model {
                    assert!(node.bounds().unwrap().width() <= 208.1);
                }
                assert!(driver.node(Role::Button, chip).bounds().unwrap().width() < 240.5);
                let more = assets::t("composer.moreOptions");
                if driver
                    .nodes()
                    .iter()
                    .any(|(_, n)| n.role() == Role::Button && n.label() == Some(more))
                {
                    let buttons = driver.nodes();
                    let hidden: Vec<_> = driver
                        .app
                        .0
                        .product
                        .options
                        .iter()
                        .filter(|option| {
                            !matches!(
                                option.category,
                                ConfigCategory::Model | ConfigCategory::ThoughtLevel
                            )
                        })
                        .map(label)
                        .filter(|label| {
                            !buttons.iter().any(|(_, node)| {
                                node.role() == Role::Button && node.label() == Some(*label)
                            })
                        })
                        .map(str::to_owned)
                        .collect();
                    assert!(
                        !hidden.is_empty(),
                        "The overflow must contain omitted options"
                    );
                    driver.click(Role::Button, more);
                    for caption in hidden {
                        let choice = driver.node(Role::MenuItemCheckBox, &caption);
                        assert_eq!(
                            choice.toggled(),
                            Some(cpui::accesskit::Toggled::True),
                            "window={window},fresh={fresh},caption={caption}"
                        );
                    }
                }
                assert_eq!(driver.app.0.product.prefs["chatFontSize"], 15.5);
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_running_steerable_composer_keeps_one_control_line_and_its_usage_below_the_card() {
        use crate::test_driver::Driver;
        use cpui::{App, Context, Offscreen, Theme, accesskit::Role};
        use serde_json::json;
        struct Page(crate::Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let captions = ["GPT-6.1-Sol", "Low", "Full access", "Never ask"];
        // Steps under the 10-pixel error the send-options estimate once had, so a width where
        // the last shown option no longer fits on the control line cannot be skipped.
        for window in (760..=1000).step_by(6).map(|w| w as f32) {
            let mut app = crate::render_tests::conversation_fixture();
            app.product.connected = true;
            app.product.agents = serde_json::from_value(json!([{"id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}}])).unwrap();
            if let Some(thread) = app.product.thread.as_mut() {
                thread.status = arco_proto::ThreadStatus::Running;
            }
            app.drafts.insert(app.selected.clone(), "Next step".into());
            app.product.usage.last_turn = Some(arco_proto::TokenUsage {
                input: Some(450),
                context_window: Some(1000),
                ..Default::default()
            });
            app.product.usage.output_speed = Some(arco_proto::OutputSpeed {
                tokens: 286,
                ms: 10_000,
                approximate: true,
                basis: Some(arco_proto::OutputSpeedBasis::TurnAverage),
                elapsed_micros: None,
            });
            app.product.options = [
                ("model", ConfigCategory::Model, captions[0]),
                ("thinking", ConfigCategory::ThoughtLevel, captions[1]),
                ("sandbox", ConfigCategory::Mode, captions[2]),
                ("approvalPolicy", ConfigCategory::Mode, captions[3]),
            ]
            .into_iter()
            .map(|(id, category, label)| ConfigOption {
                id: id.into(),
                name: id.into(),
                category,
                current_value: "current".into(),
                description: None,
                choices: vec![ConfigChoice {
                    value: "current".into(),
                    name: label.into(),
                    description: None,
                    group: None,
                    danger: false,
                }],
            })
            .collect();
            let fonts = assets::fonts(&app.product.prefs);
            let mut driver = Driver {
                r: Offscreen::with_fonts(window, 820.8, 1.25, &fonts).unwrap(),
                ctx: Context::new(Theme {
                    motion: 0.,
                    ..Theme::light()
                }),
                app: Page(app),
            };
            for _ in 0..4 {
                driver.frame();
            }
            let bounds = |role, label: &str| driver.node(role, label).bounds().unwrap();
            let input = bounds(Role::MultilineTextInput, assets::t("native.messageLabel"));
            let add = bounds(Role::Button, assets::t("composer.add"));
            let options = bounds(Role::Button, assets::t("composer.sendOptions"));
            let queue = bounds(Role::Button, assets::t("composer.queue"));
            for (_, node) in driver.nodes().into_iter().filter(|(_, n)| {
                n.role() == Role::Button
                    && n.label().is_some_and(|label| {
                        captions.contains(&label)
                            || label == "GPT-6.1-Sol Low"
                            || label == assets::t("composer.moreOptions")
                    })
            }) {
                let rect = node.bounds().unwrap();
                assert!(
                    (rect.y0 - add.y0).abs() < 1.,
                    "window={window},{}: {add:?} {rect:?}",
                    node.label().unwrap_or_default()
                );
            }
            assert!(
                options.x1 <= input.x1 + 12.,
                "window={window}: {input:?} {options:?}"
            );
            let context = bounds(
                Role::Button,
                &assets::t("composer.contextUsed").replace("{n}", "45"),
            );
            assert!(
                context.y0 >= queue.y1 + 8. - 0.5 && context.x1 <= input.x1 + 12.,
                "window={window}: {queue:?} {context:?}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn narrow_composers_shrink_the_first_trigger_and_never_clip_the_send_controls() {
        use crate::test_driver::Driver;
        use cpui::{App, Context, Offscreen, Theme, accesskit::Role};
        use serde_json::json;
        struct Page(crate::Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let model = "Observer fixture model with a deliberately long capability label";
        let chip = "Observer fixture model with a deliberately long capability label Low";
        let captions = [model, "Low", "Read only", "On request"];
        let mut cases: Vec<_> = (420..=760)
            .step_by(20)
            .flat_map(|window| [(window as f32, false, false), (window as f32, true, false)])
            .collect();
        // A conversation beside the workspace panel is narrow in a wide window.
        cases.extend([
            (1100., false, true),
            (1100., true, true),
            (1300., true, true),
        ]);
        for (window, running, split) in cases {
            let mut app = crate::render_tests::conversation_fixture();
            app.product.connected = true;
            app.product.prefs["sidebarCollapsed"] = json!(true);
            app.product.agents = serde_json::from_value(json!([{"id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}}])).unwrap();
            if running {
                if let Some(thread) = app.product.thread.as_mut() {
                    thread.status = arco_proto::ThreadStatus::Running;
                }
                app.drafts.insert(app.selected.clone(), "Next step".into());
            }
            if split {
                app.workspace.open = true;
                app.workspace.tab = "files".into();
            }
            app.product.options = [
                ("model", ConfigCategory::Model, captions[0]),
                ("thinking", ConfigCategory::ThoughtLevel, captions[1]),
                ("sandbox", ConfigCategory::Mode, captions[2]),
                ("approvalPolicy", ConfigCategory::Mode, captions[3]),
            ]
            .into_iter()
            .map(|(id, category, label)| ConfigOption {
                id: id.into(),
                name: id.into(),
                category,
                current_value: "current".into(),
                description: None,
                choices: vec![ConfigChoice {
                    value: "current".into(),
                    name: label.into(),
                    description: None,
                    group: None,
                    danger: false,
                }],
            })
            .collect();
            let fonts = assets::fonts(&app.product.prefs);
            let mut driver = Driver {
                r: Offscreen::with_fonts(window, 820.8, 1.25, &fonts).unwrap(),
                ctx: Context::new(Theme {
                    motion: 0.,
                    ..Theme::light()
                }),
                app: Page(app),
            };
            for _ in 0..5 {
                driver.frame();
            }
            let case = format!("window={window},running={running},split={split}");
            let input = driver
                .node(Role::MultilineTextInput, assets::t("native.messageLabel"))
                .bounds()
                .unwrap();
            let sends = [
                assets::t("composer.send"),
                assets::t("composer.queue"),
                assets::t("composer.steer"),
            ];
            let labels: Vec<&str> = captions
                .into_iter()
                .chain(sends)
                .chain([
                    chip,
                    assets::t("composer.add"),
                    assets::t("composer.stop"),
                    assets::t("composer.sendOptions"),
                    assets::t("composer.moreOptions"),
                    assets::t("voice.dictate"),
                ])
                .collect();
            let controls: Vec<_> = driver
                .nodes()
                .into_iter()
                .filter(|(_, n)| n.role() == Role::Button)
                .filter_map(|(_, n)| {
                    let label = n.label()?;
                    let rect = n.bounds()?;
                    (labels.contains(&label) && rect.y0 >= input.y1 - 1.)
                        .then(|| (label.to_owned(), rect))
                })
                .collect();
            assert!(
                controls
                    .iter()
                    .any(|(label, _)| sends.contains(&label.as_str())),
                "{case}: the send control must stay on the card: {controls:?}"
            );
            for (label, rect) in &controls {
                assert!(
                    rect.x0 >= input.x0 - 12.5 && rect.x1 <= input.x1 + 12.5,
                    "{case}: {label} leaves the composer card: input={input:?}, control={rect:?}"
                );
            }
            for (at, (label, rect)) in controls.iter().enumerate() {
                for (other, next) in &controls[at + 1..] {
                    let same_line = rect.y0 < next.y1 - 1. && next.y0 < rect.y1 - 1.;
                    assert!(
                        !same_line || rect.x1 <= next.x0 + 0.5 || next.x1 <= rect.x0 + 0.5,
                        "{case}: {label} overlaps {other}: {rect:?} {next:?}"
                    );
                }
            }
            let (_, rect) = (controls.iter().find(|(label, _)| label == chip))
                .unwrap_or_else(|| panic!("{case}: the model control stays on the card"));
            assert!(
                (95.5..=240.5).contains(&rect.width()),
                "{case}: the model control keeps 96 to 240 pixels: {rect:?}"
            );
        }
    }

    #[test]
    fn planning_is_independent_of_access_and_requires_a_safe_default() {
        let option = |id: &str, category, value: &str, danger| ConfigOption {
            id: id.into(),
            name: id.into(),
            category,
            current_value: value.into(),
            description: None,
            choices: ["default", value]
                .into_iter()
                .map(|value| ConfigChoice {
                    value: value.into(),
                    name: value.into(),
                    description: None,
                    group: None,
                    danger: danger && value != "default",
                })
                .collect(),
        };
        let mut options = vec![
            option("mode", ConfigCategory::Mode, "default", false),
            option("speed", ConfigCategory::Other, "fast", false),
            option("approvalPolicy", ConfigCategory::Mode, "never", true),
            option("model", ConfigCategory::Model, "m", false),
            option("sandbox", ConfigCategory::Mode, "workspace-write", false),
        ];
        let modes = access(&options, plan(&options));
        assert_eq!(modes, [4, 2, 0]);
        assert_eq!(access_shown(&options, &modes), Some(2), "danger names it");
        options[0].current_value = "plan".into();
        options[0].choices[1].value = "plan".into();
        let planning = plan(&options).unwrap();
        assert_eq!(planning.index, 0);
        assert_eq!(planning.target().value, "default");
        let modes = access(&options, Some(planning));
        assert_eq!(modes, [4, 2]);
        assert_eq!(access_shown(&options, &modes), Some(2));
        assert_eq!(switch_parts(&options[0]), None);
        assert_eq!(switch_parts(&options[1]), Some((0, 1)));
        assert_eq!(switch_parts(&options[2]), None);
        let chip = chip(&options);
        assert_eq!((chip.model, chip.effort), (Some(3), None));
        assert_eq!(chip.settings, [1]);
        assert!(!modes.iter().any(|&index| chip.contains(index)));
        assert_eq!(level_icon(&options[2].choices[1]), "triangle-alert");
        assert_eq!(level_icon(&options[4].choices[1]), "pencil");
        assert_eq!(level_icon(&options[0].choices[1]), "list-todo");
        assert_eq!(level_icon(&options[0].choices[0]), "hand");
        let mut mode = options[0].clone();
        mode.choices[0].danger = true;
        assert!(plan(std::slice::from_ref(&mode)).is_none());
        mode.choices[0].danger = false;
        mode.choices[0].value = "auto".into();
        assert!(plan(std::slice::from_ref(&mode)).is_none());
        mode.choices[0].value = "default".into();
        mode.current_value = "unknown".into();
        assert!(plan(std::slice::from_ref(&mode)).is_none());
        mode.current_value = "default".into();
        assert!(plan(&[mode.clone(), mode.clone()]).is_none());
        mode.category = ConfigCategory::Other;
        assert!(plan(&[mode]).is_none());
    }
}
