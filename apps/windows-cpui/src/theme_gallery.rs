use crate::{Conversation, assets};
use cpui::{Color, Rect, Sizing, Ui};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
struct MiniColors {
    background: Color,
    sidebar: Color,
    sidebar_border: Color,
    sidebar_foreground: Color,
    sidebar_active: Color,
    sidebar_muted: Color,
    message: Color,
    foreground: Color,
    muted: Color,
    card: Color,
    border: Color,
    primary: Color,
}

#[path = "theme_gallery/tests.rs"]
#[cfg(all(test, windows))]
mod tests;

impl MiniColors {
    fn new(tokens: &Value) -> Self {
        Self {
            background: assets::color(&tokens["background"]),
            sidebar: assets::color(&tokens["sidebar"]),
            sidebar_border: assets::color(&tokens["sidebarBorder"]),
            sidebar_foreground: assets::color(&tokens["sidebarForeground"]),
            sidebar_active: assets::color(&tokens["sidebarRowActive"]),
            sidebar_muted: assets::color(&tokens["sidebarMutedForeground"]),
            message: assets::color(&tokens["messageSurface"]),
            foreground: assets::color(&tokens["foreground"]),
            muted: assets::color(&tokens["mutedForeground"]),
            card: assets::color(&tokens["card"]),
            border: assets::color(&tokens["border"]),
            primary: assets::color(&tokens["primary"]),
        }
    }

    fn paint(self, p: &mut cpui::Painter<'_>) {
        let (w, h) = p.size();
        let sidebar = w * 0.28;
        let inner = (sidebar - 12.).max(0.);
        // Paint the two panes with rounded outer corners. The canvas is not
        // a clip mask, so rectangular fills would cover the card's corners.
        p.rounded(Rect::new(0., 0., w, h), 9., self.background);
        p.rounded(Rect::new(0., 0., sidebar, h), 9., self.sidebar);
        p.rect(Rect::new(sidebar - 9., 0., 9., h), self.sidebar);
        p.rect(Rect::new(sidebar - 1., 0., 1., h), self.sidebar_border);
        for i in 0..3 {
            p.rounded(
                Rect::new(7. + 6. * i as f32, 7., 3.5, 3.5),
                1.75,
                if i == 0 {
                    self.primary
                } else {
                    self.sidebar_muted.alpha(0.48)
                },
            );
        }
        for (y, width, height, color) in [
            (18., inner, 9., self.sidebar_active),
            (21., inner * 0.7, 3., self.sidebar_foreground.alpha(0.8)),
            (34., inner * 0.78, 3., self.sidebar_muted.alpha(0.6)),
            (42., inner * 0.53, 3., self.sidebar_muted.alpha(0.6)),
        ] {
            p.rounded(Rect::new(6., y, width, height), 2., color);
        }
        let x = sidebar + 8.;
        let width = (w - sidebar - 16.).max(0.);
        p.rounded(
            Rect::new(x + width * 0.5, 8., width * 0.5, 10.),
            5.,
            self.message,
        );
        p.rounded(
            Rect::new(x, 24., width * 0.78, 4.),
            2.,
            self.foreground.alpha(0.85),
        );
        p.rounded(
            Rect::new(x, 34., width * 0.56, 4.),
            2.,
            self.muted.alpha(0.7),
        );
        p.rounded(Rect::new(x, h - 18., width, 12.), 4., self.border);
        p.rounded(
            Rect::new(x + 1., h - 17., (width - 2.).max(0.), 10.),
            3.,
            self.card,
        );
        p.rounded(
            Rect::new(x + width - 11., h - 16., 8., 8.),
            4.,
            self.primary,
        );
    }
}

// The gallery's CPUI nodes disappear on every navigation. Keep the palette
// conversion with the settings data instead of the lifetimes of those nodes.
type BuiltIns = [Vec<(&'static Value, MiniColors)>; 2];

fn built_ins(dark: bool) -> &'static BuiltIns {
    use std::sync::OnceLock;
    static GROUPS: [OnceLock<BuiltIns>; 2] = [const { OnceLock::new() }; 2];
    GROUPS[dark as usize].get_or_init(|| {
        let mode = if dark { "dark" } else { "light" };
        ["paper", "t3"].map(|category| {
            assets::product()["themes"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|theme| theme["category"] == category)
                .map(|theme| (theme, MiniColors::new(&theme[mode])))
                .collect()
        })
    })
}

#[derive(Default)]
pub(crate) struct PreviewCache {
    source: Value,
    dark: bool,
    colors: Vec<MiniColors>,
}

impl PreviewCache {
    fn update(&mut self, themes: &Value, dark: bool) {
        if self.dark == dark && self.source == *themes {
            return;
        }
        self.dark = dark;
        self.source.clone_from(themes);
        self.colors.clear();
        for theme in themes.as_array().into_iter().flatten() {
            let dark = match theme["appearance"].as_str() {
                Some("light") => false,
                Some("dark") => true,
                _ => dark,
            };
            let tokens = crate::colors::tokens(theme, dark);
            let fallback = &assets::product()["themes"][4][if dark { "dark" } else { "light" }];
            self.colors
                .push(MiniColors::new(tokens.as_ref().unwrap_or(fallback)));
        }
    }
}

fn action(ui: &mut Ui<'_>, key: &'static str, icon: &str, danger: bool) -> cpui::Response {
    let mut theme = ui.theme();
    theme.control_height_sm = 24.;
    theme.font_size_sm = 12.;
    theme.secondary = theme.surface.alpha(0.9);
    let bitmap = assets::icon_color_at(ui, icon, false, theme.muted_foreground, 14.);
    ui.with_theme(theme, |ui| {
        ui.button(assets::t(key))
            .icon(&bitmap)
            .icon_size(14.)
            .icon_only()
            .small()
            .when(danger, |button| button.danger())
            .tooltip(assets::t(key))
            .response()
    })
}

impl Conversation {
    pub(super) fn appearance_mode(&mut self, ui: &mut Ui<'_>) {
        let mut mode = self.product.prefs["theme"]
            .as_str()
            .filter(|mode| matches!(*mode, "light" | "dark" | "system"))
            .unwrap_or("system")
            .to_owned();
        super::row(ui, "settings.theme", None, |ui| {
            let theme = super::choice_theme(ui);
            let width = super::content_width(ui, 34.);
            let icons = ["sun", "moon", "monitor"]
                .map(|name| assets::icon_color_at(ui, name, false, theme.foreground, 14.));
            if ui.with_theme(theme, |ui| {
                let control = ui
                    .segmented(&mut mode)
                    .inset(2.)
                    .small()
                    .aria_label(assets::t("settings.theme"));
                let control = if width < 320. {
                    control.w_fill()
                } else {
                    control
                };
                control.children(|group| {
                    for ((value, label), icon) in [
                        ("light", "settings.themeLight"),
                        ("dark", "settings.themeDark"),
                        ("system", "settings.themeSystem"),
                    ]
                    .into_iter()
                    .zip(&icons)
                    {
                        let item = group.item(value.to_owned(), assets::t(label)).icon(icon);
                        if width < 280. {
                            item.icon_only().tooltip(assets::t(label));
                        }
                    }
                })
            }) {
                self.pref("theme", json!(mode));
            }
        });
    }

    pub(super) fn theme_gallery(&mut self, ui: &mut Ui<'_>) {
        // The same heading as other settings cards: 24 px above, 8 px below, the card 12 px over the
        // next one, as in the original.
        ui.column().w_fill().gap(8).pt(8).mb(12).children(|ui| {
            ui.row()
                .w_fill()
                .gap(12)
                .flex_wrap()
                .items_center()
                .children(|ui| {
                    ui.text(assets::t("settings.themes"))
                        .text_size(14.)
                        .line_height(20)
                        .font_semibold();
                    ui.spacer();
                    let mut theme = ui.theme();
                    theme.control_height_sm = 24.;
                    theme.font_size_sm = 12.;
                    ui.with_theme(theme, |ui| {
                        ui.row().gap(6).children(|ui| {
                            self.gallery_actions(ui);
                        })
                    });
                });
            let palette = assets::current_palette();
            let border = ui.theme().border.alpha(0.8);
            ui.column()
                .w_fill()
                .gap(20)
                .p(16)
                .rounded(12)
                .border(1, border)
                .bg(assets::color(&palette["card"]))
                .children(|ui| {
                    let dark = ui.theme().is_dark();
                    let [paper, classic] = built_ins(dark);
                    self.theme_gallery_group(ui, "theme.category.paper", paper.iter().copied());
                    self.theme_gallery_group(ui, "theme.category.t3", classic.iter().copied());
                    // Card actions can edit preferences. Keep a stable snapshot during this pass.
                    let mut previews = std::mem::take(&mut self.theme_previews);
                    previews.update(&self.product.prefs["customThemes"], dark);
                    if let Some(themes) =
                        previews.source.as_array().filter(|items| !items.is_empty())
                    {
                        self.theme_gallery_group(
                            ui,
                            "theme.category.custom",
                            themes.iter().zip(previews.colors.iter().copied()),
                        );
                    }
                    self.theme_previews = previews;
                });
        });
    }

    fn gallery_actions(&mut self, ui: &mut Ui<'_>) {
        #[cfg(windows)]
        {
            let icon =
                assets::icon_color_at(ui, "file-up", false, ui.theme().muted_foreground, 14.);
            if ui
                .button(assets::t("theme.import"))
                .disabled(self.theme_import.is_some())
                .icon(&icon)
                .icon_size(14.)
                .ghost()
                .small()
                .clicked()
            {
                self.import_theme_file(ui.waker());
            }
        }
        let icon = assets::icon_color_at(ui, "plus", false, ui.theme().foreground, 14.);
        if ui
            .button(assets::t("theme.new"))
            .icon(&icon)
            .icon_size(14.)
            .outline()
            .small()
            .clicked()
        {
            let selected = self.product.prefs["themeId"]
                .as_str()
                .unwrap_or("default")
                .to_owned();
            self.edit_theme_named(ui, &selected, true);
        }
    }

    fn theme_gallery_group<'a>(
        &mut self,
        ui: &mut Ui<'_>,
        title: &'static str,
        themes: impl ExactSizeIterator<Item = (&'a Value, MiniColors)>,
    ) {
        ui.column().w_fill().gap(8).children(|ui| {
            ui.text(assets::t(title))
                .text_size(13.)
                .font_medium()
                .muted();
            let width = super::content_width(ui, 32.);
            // The four paper themes fit a single wide row or a balanced 2×2.
            // Six classic themes use three columns on a desktop.
            let columns = if themes.len() == 4 && width >= 628. {
                4
            } else if themes.len() != 4 && width >= 536. {
                3
            } else if width >= 320. {
                2
            } else {
                1
            };
            ui.grid_cols(columns).w_fill().gap(12).children(|ui| {
                for (theme, colors) in themes {
                    ui.key(theme["id"].as_str().unwrap_or_default(), |ui| {
                        self.theme_gallery_card(ui, theme, colors)
                    });
                }
            });
        });
    }

    fn theme_gallery_card(&mut self, ui: &mut Ui<'_>, theme: &Value, colors: MiniColors) {
        let id = theme["id"].as_str().unwrap_or_default();
        let custom = !theme["nameKey"].is_string();
        let name = if custom {
            theme["name"].as_str().unwrap_or_default()
        } else {
            assets::localized(theme["nameKey"].as_str().unwrap())
        };
        let selected = self.product.prefs["themeId"].as_str().unwrap_or("default") == id;
        ui.column().w_fill().children(|ui| {
            let response = ui.action_row(name, Some(selected), |ui, response| {
                ui.column().w_fill().gap(6).children(|ui| {
                    Self::theme_sample(ui, colors, selected || response.focused());
                    Self::theme_caption(ui, theme, name, custom, selected);
                });
            });
            if response.clicked() {
                self.pref("themeId", json!(id));
            }
            let inside = ui
                .pointer()
                .is_some_and(|(x, y)| response.rect().contains(x, y));
            let show = inside || response.focused();
            self.theme_card_buttons(ui, theme, id, custom, show);
        });
    }

    fn theme_sample(ui: &mut Ui<'_>, colors: MiniColors, highlight: bool) {
        let border = ui.theme().border;
        let ring = ui.theme().ring;
        let background = ui.theme().background;
        ui.column()
            .w_fill()
            .rounded(10)
            .border(1, border)
            .when(highlight, |container| container.ring(4, background))
            .children(|ui| {
                if highlight {
                    ui.row()
                        .absolute()
                        .top(-4)
                        .left(-4)
                        .right(-4)
                        .bottom(-4)
                        .rounded(12)
                        .border(2, ring)
                        .children(|_| {});
                }
                ui.canvas(Sizing::FILL, 76.)
                    .rounded(9.)
                    .pointer_events_none()
                    .paint(|p| colors.paint(p));
            });
    }

    fn theme_caption(ui: &mut Ui<'_>, theme: &Value, name: &str, custom: bool, selected: bool) {
        let foreground = ui.theme().foreground;
        ui.row()
            .w_fill()
            .gap(6)
            .px(0.5)
            .items_center()
            .children(|ui| {
                ui.text(name)
                    .w_fill()
                    .truncate()
                    .text_size(12.)
                    .line_height(16)
                    .text_color(foreground.alpha(if selected { 1. } else { 0.8 }))
                    .when(selected, |text| text.font_medium());
                if custom && let Some(mode @ ("light" | "dark")) = theme["appearance"].as_str() {
                    ui.text(assets::t(if mode == "light" {
                        "theme.lightOnly"
                    } else {
                        "theme.darkOnly"
                    }))
                    .text_size(10.)
                    .line_height(16)
                    .muted();
                }
                if selected {
                    let check = assets::icon_color_at(ui, "check", false, ui.theme().accent, 14.);
                    ui.image(&check)
                        .size(14, 14)
                        .aria_label(assets::t("theme.active"));
                }
            });
    }

    fn theme_card_buttons(
        &mut self,
        ui: &mut Ui<'_>,
        theme: &Value,
        id: &str,
        custom: bool,
        show: bool,
    ) {
        ui.row()
            .absolute()
            .top(6)
            .right(6)
            .gap(4)
            .opacity(if show { 1. } else { 0. })
            .focus_within(|style| style.opacity(1.))
            .children(|ui| {
                let edit = action(
                    ui,
                    if custom {
                        "theme.edit"
                    } else {
                        "theme.customize"
                    },
                    if custom { "pencil" } else { "paintbrush" },
                    false,
                );
                if edit.clicked() {
                    self.edit_theme_named(ui, id, false);
                }
                if custom {
                    let export = action(ui, "theme.export", "download", false);
                    if export.clicked() {
                        let mut export = theme.clone();
                        export["version"] = json!(1);
                        ui.copy_text(serde_json::to_string_pretty(&export).unwrap_or_default());
                    }
                    let confirm = ui.local("confirm-delete", || false);
                    let delete = action(
                        ui,
                        if confirm {
                            "theme.deleteConfirm"
                        } else {
                            "theme.delete"
                        },
                        "trash-2",
                        confirm,
                    );
                    if delete.clicked() {
                        if confirm {
                            self.delete_custom_theme(id);
                        }
                        ui.local_mut("confirm-delete", || false, |value| *value = !confirm);
                    } else if !show && !delete.focused() {
                        ui.local_mut("confirm-delete", || false, |value| *value = false);
                    }
                }
            });
    }
}
