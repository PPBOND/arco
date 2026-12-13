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

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::test_driver::Driver;
    use cpui::{
        App, Key,
        accesskit::{Node, Role, Toggled},
    };

    struct Page {
        conversation: Conversation,
        full: bool,
    }
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let prefs = &self.conversation.product.prefs;
            ui.set_themes(assets::theme(prefs, false), assets::theme(prefs, true));
            ui.set_appearance(assets::appearance(prefs));
            assets::set_current(prefs, ui.theme().is_dark());
            ui.column().w_fill().gap(16).children(|ui| {
                if self.full {
                    self.conversation.appearance_settings(ui);
                } else {
                    self.conversation.appearance_mode(ui);
                    self.conversation.theme_gallery(ui);
                }
            });
        }
    }

    fn page() -> Page {
        let mut conversation = Conversation::default();
        conversation.product.prefs = json!({"language":"en","theme":"system","themeId":"default","chatFontSize":15.5,"codeWrap":true});
        Page {
            conversation,
            full: false,
        }
    }

    fn name(id: &str) -> String {
        let theme = assets::product()["themes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|theme| theme["id"] == id)
            .unwrap();
        assets::text(
            &json!({"language":"en"}),
            theme["nameKey"].as_str().unwrap(),
        )
    }

    fn settled(width: f32, zoom: f32) -> Driver<Page> {
        let mut driver = Driver::with_size(page(), width, 2200.);
        driver.ctx.set_zoom(zoom);
        for _ in 0..4 {
            driver.frame();
        }
        driver
    }

    fn inside(node: &Node, width: f32) {
        let rect = node.bounds().unwrap();
        assert!(
            rect.x0 >= -0.5 && rect.x1 <= f64::from(width + 0.5),
            "{}: {rect:?} exceeds {width}",
            node.label().unwrap_or_default()
        );
        assert!(rect.y1 > rect.y0 && rect.x1 > rect.x0);
    }

    #[test]
    fn appearance_modes_are_real_radio_buttons_and_apply_only_the_mode() {
        let mut d = settled(700., 1.);
        assert_eq!(
            d.node(Role::RadioButton, "System").toggled(),
            Some(Toggled::True)
        );
        d.click(Role::RadioButton, "Light");
        assert_eq!(d.app.conversation.product.prefs["theme"], "light");
        d.key(Key::Right);
        assert_eq!(d.app.conversation.product.prefs["theme"], "dark");
        d.key(Key::End);
        assert_eq!(d.app.conversation.product.prefs["theme"], "system");
        assert_eq!(d.app.conversation.product.prefs["themeId"], "default");
        assert_eq!(d.app.conversation.product.prefs["chatFontSize"], 15.5);
    }

    #[test]
    fn gallery_selection_works_by_pointer_and_keyboard_with_pressed_state() {
        let mut d = settled(700., 1.);
        let paper = name("paper");
        d.click(Role::Button, &paper);
        d.frame();
        assert_eq!(d.app.conversation.product.prefs["themeId"], "paper");
        assert_eq!(d.node(Role::Button, &paper).toggled(), Some(Toggled::True));
        let parchment = name("parchment");
        let target = d.id(Role::Button, &parchment);
        for _ in 0..64 {
            if d.ctx.accessibility().focus == target {
                break;
            }
            d.key(Key::Tab);
        }
        assert_eq!(d.ctx.accessibility().focus, target);
        d.key(Key::Space);
        d.frame();
        assert_eq!(d.app.conversation.product.prefs["themeId"], "parchment");
        assert_eq!(d.node(Role::Button, &paper).toggled(), Some(Toggled::False));
        assert_eq!(
            d.node(Role::Button, &parchment).toggled(),
            Some(Toggled::True)
        );
        assert_eq!(d.app.conversation.product.prefs["theme"], "system");
        assert_eq!(d.app.conversation.product.prefs["chatFontSize"], 15.5);
    }

    #[test]
    fn gallery_balances_columns_and_keeps_header_and_modes_inside_at_zoom() {
        for (width, zoom, columns) in [
            (300., 1., 1),
            (480., 1., 2),
            (600., 1., 2),
            (700., 1., 4),
            (700., 1.5, 2),
            (420., 1.5, 1),
        ] {
            let d = settled(width, zoom);
            let logical_width = width / zoom;
            let cards: Vec<_> = ["paper", "parchment", "solarized", "rose-pine"]
                .map(|id| d.node(Role::Button, &name(id)))
                .into_iter()
                .collect();
            let first = cards[0].bounds().unwrap();
            for (index, card) in cards.iter().enumerate() {
                inside(card, logical_width);
                let rect = card.bounds().unwrap();
                if index < columns {
                    assert!((rect.y0 - first.y0).abs() < 0.5);
                } else {
                    assert!(rect.y0 > first.y1 + 4.);
                }
                if index % columns == 0 {
                    assert!((rect.x0 - first.x0).abs() < 0.5);
                }
                if index % columns != 0 {
                    assert!(rect.x0 > cards[index - 1].bounds().unwrap().x1 + 4.);
                }
            }
            for label in ["Light", "Dark", "System"] {
                inside(&d.node(Role::RadioButton, label), logical_width);
            }
            for label in ["Import JSON", "New theme"] {
                inside(&d.node(Role::Button, label), logical_width);
            }
        }
    }

    #[test]
    fn customizing_an_unselected_card_preserves_selection_and_new_copies_active_theme() {
        let mut d = settled(700., 1.);
        let rect = d.node(Role::Button, &name("paper")).bounds().unwrap();
        d.ctx.input.pointer = Some(((rect.x1 - 18.) as f32, (rect.y0 + 18.) as f32));
        d.frame();
        let action = d
            .nodes()
            .into_iter()
            .find(|(_, node)| {
                node.role() == Role::Button
                    && node.label() == Some("Customize")
                    && node.bounds().is_some_and(|b| {
                        b.x0 >= rect.x0 && b.x1 <= rect.x1 && b.y0 >= rect.y0 && b.y1 <= rect.y1
                    })
            })
            .unwrap()
            .1;
        d.click_node(&action);
        assert_eq!(d.app.conversation.product.prefs["themeId"], "default");
        let edit = d.app.conversation.product.theme_edit.as_ref().unwrap();
        assert_ne!(edit["id"], "paper");
        assert_eq!(
            edit["light"]["background"],
            crate::colors::string(assets::color(
                &assets::product()["themes"][0]["light"]["background"]
            ))
        );
        let mut fresh = page();
        fresh.conversation.product.prefs["customThemes"] = json!([{"id":"my-custom","name":"Keep original","appearance":"light","light":{"background":"#ffffff","foreground":"#111111","primary":"#008080","sidebar":"#fafafa","card":"#f0f0f0","messageSurface":"#eeeeee"}}]);
        fresh.conversation.product.prefs["themeId"] = json!("my-custom");
        let mut d = Driver::with_size(fresh, 700., 2200.);
        for _ in 0..3 {
            d.frame();
        }
        d.click(Role::Button, "New theme");
        let edit = d.app.conversation.product.theme_edit.as_ref().unwrap();
        assert_ne!(edit["id"], "my-custom");
        assert_eq!(edit["name"], "My theme");
        assert_eq!(edit["dark"], edit["light"]);
        assert_eq!(d.app.conversation.product.prefs["themeId"], "my-custom");
        assert_eq!(
            d.app.conversation.product.prefs["customThemes"][0]["name"],
            "Keep original"
        );
    }

    #[test]
    fn appearance_keeps_reading_controls_below_gallery_without_resetting_decimal_font_size() {
        let mut fixture = page();
        fixture.full = true;
        let mut d = Driver::with_size(fixture, 700., 2200.);
        d.ctx.set_zoom(1.5);
        for _ in 0..4 {
            d.frame();
        }
        assert_eq!(d.app.conversation.product.prefs["chatFontSize"], 15.5);
        let last_card = d.node(Role::Button, &name("iris")).bounds().unwrap();
        let paper = d
            .node(
                Role::Switch,
                &assets::text(&d.app.conversation.product.prefs, "settings.paperGrain"),
            )
            .bounds()
            .unwrap();
        assert!(paper.y0 > last_card.y1);
        for (_, node) in d
            .nodes()
            .iter()
            .filter(|(_, node)| node.role() == Role::Switch)
        {
            inside(node, 700. / 1.5);
        }
        let font = d.node(
            Role::SpinButton,
            &assets::text(&d.app.conversation.product.prefs, "settings.fontScale"),
        );
        assert_eq!(font.numeric_value(), Some(15.5));
        assert!(font.bounds().unwrap().y0 > paper.y1);
        inside(&font, 700. / 1.5);
    }

    #[test]
    fn gallery_paints_original_palettes_and_honors_a_single_mode_custom_theme() {
        let rgb = |color: &Value| {
            (color[0].as_u64().unwrap() as u32) << 16
                | (color[1].as_u64().unwrap() as u32) << 8
                | color[2].as_u64().unwrap() as u32
        };
        let pixel = |d: &Driver<Page>, node: &Node, sidebar: bool| {
            let bounds = node.bounds().unwrap();
            let x = if sidebar {
                bounds.x0 + 4.
            } else {
                bounds.x0 + (bounds.x1 - bounds.x0) * 0.65
            };
            let y = bounds.y0 + 48.;
            let image = d.r.snapshot();
            let scale = d.ctx.zoom();
            image.pixels[(y * f64::from(scale)) as usize * image.width as usize
                + (x * f64::from(scale)) as usize]
                & 0xffffff
        };
        for (width, zoom) in [(700., 1.), (480., 1.), (420., 1.5)] {
            let mut d = settled(width, zoom);
            for dark in [false, true, false] {
                let mode = if dark { "dark" } else { "light" };
                d.app.conversation.product.prefs["theme"] = json!(mode);
                for _ in 0..3 {
                    d.frame();
                }
                assert_eq!(d.ctx.theme().is_dark(), dark);
                assert_eq!(d.ctx.theme().motion, 0.);
                assert_eq!(d.app.conversation.product.prefs["chatFontSize"], 15.5);
                for theme in assets::product()["themes"].as_array().unwrap() {
                    let id = theme["id"].as_str().unwrap();
                    let card = d.node(Role::Button, &name(id));
                    inside(&card, width / zoom);
                    assert_eq!(
                        pixel(&d, &card, false),
                        rgb(&theme[mode]["background"]),
                        "{id} {mode} background at {width}/{zoom}"
                    );
                    assert_eq!(
                        pixel(&d, &card, true),
                        rgb(&theme[mode]["sidebar"]),
                        "{id} {mode} sidebar at {width}/{zoom}"
                    );
                }
            }
        }
        let mut fixture = page();
        fixture.conversation.product.prefs["theme"] = json!("dark");
        fixture.conversation.product.prefs["customThemes"] = json!([{"id":"one-mode","name":"Light only preview","appearance":"light","light":{"background":"#ffffff","foreground":"#111111","sidebar":"#f8f8f8"},"dark":{"background":"#101010","foreground":"#eeeeee","sidebar":"#161616"}}]);
        let mut d = Driver::with_size(fixture, 700., 2200.);
        for _ in 0..3 {
            d.frame();
        }
        assert!(d.ctx.theme().is_dark());
        assert_eq!(
            pixel(&d, &d.node(Role::Button, "Light only preview"), false),
            0xffffff
        );
    }
}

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

fn mini_colors(ui: &mut Ui<'_>, theme: &Value, dark: bool) -> MiniColors {
    if theme["nameKey"].is_string() {
        return MiniColors::new(&theme[if dark { "dark" } else { "light" }]);
    }
    let dark = match theme["appearance"].as_str() {
        Some("light") => false,
        Some("dark") => true,
        _ => dark,
    };
    ui.local_mut(
        "mini-colors",
        || None::<(Value, bool, MiniColors)>,
        |cache| {
            if cache
                .as_ref()
                .is_none_or(|(source, mode, _)| source != theme || *mode != dark)
            {
                let tokens = crate::colors::tokens(theme, dark).unwrap_or_else(|| {
                    assets::product()["themes"][4][if dark { "dark" } else { "light" }].clone()
                });
                *cache = Some((theme.clone(), dark, MiniColors::new(&tokens)));
            }
            cache.as_ref().unwrap().2
        },
    )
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
                            #[cfg(windows)]
                            {
                                let icon = assets::icon_color_at(
                                    ui,
                                    "file-up",
                                    false,
                                    ui.theme().muted_foreground,
                                    14.,
                                );
                                if ui
                                    .button(assets::t("theme.import"))
                                    .icon(&icon)
                                    .icon_size(14.)
                                    .ghost()
                                    .small()
                                    .clicked()
                                {
                                    self.import_theme_file();
                                }
                            }
                            let icon = assets::icon_color_at(
                                ui,
                                "plus",
                                false,
                                ui.theme().foreground,
                                14.,
                            );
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
                    for category in ["paper", "t3"] {
                        let themes: Vec<_> = assets::product()["themes"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter(|theme| theme["category"] == category)
                            .collect();
                        self.theme_gallery_group(
                            ui,
                            &format!("theme.category.{category}"),
                            &themes,
                        );
                    }
                    let themes = self.product.prefs["customThemes"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    if !themes.is_empty() {
                        self.theme_gallery_group(
                            ui,
                            "theme.category.custom",
                            &themes.iter().collect::<Vec<_>>(),
                        );
                    }
                });
        });
    }

    fn theme_gallery_group(&mut self, ui: &mut Ui<'_>, title: &str, themes: &[&Value]) {
        ui.column().w_fill().gap(8).children(|ui| {
            ui.text(assets::text(&self.product.prefs, title))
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
                for theme in themes {
                    ui.key(theme["id"].as_str().unwrap_or_default(), |ui| {
                        self.theme_gallery_card(ui, theme)
                    });
                }
            });
        });
    }

    fn theme_gallery_card(&mut self, ui: &mut Ui<'_>, theme: &Value) {
        let id = theme["id"].as_str().unwrap_or_default();
        let custom = !theme["nameKey"].is_string();
        let name = if custom {
            theme["name"].as_str().unwrap_or_default().to_owned()
        } else {
            assets::text(&self.product.prefs, theme["nameKey"].as_str().unwrap())
        };
        let selected = self.product.prefs["themeId"].as_str().unwrap_or("default") == id;
        let dark = ui.theme().is_dark();
        let colors = mini_colors(ui, theme, dark);
        let foreground = ui.theme().foreground;
        let border = ui.theme().border;
        let ring = ui.theme().ring;
        let background = ui.theme().background;
        ui.column().w_fill().children(|ui| {
            let response = ui.action_row(&name, Some(selected), |ui, response| {
                ui.column().w_fill().gap(6).children(|ui| {
                    ui.column()
                        .w_fill()
                        .rounded(10)
                        .border(1, border)
                        .when(selected || response.focused(), |container| {
                            container.ring(4, background)
                        })
                        .children(|ui| {
                            if selected || response.focused() {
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
                    ui.row()
                        .w_fill()
                        .gap(6)
                        .px(0.5)
                        .items_center()
                        .children(|ui| {
                            ui.text(&name)
                                .w_fill()
                                .truncate()
                                .text_size(12.)
                                .line_height(16)
                                .text_color(foreground.alpha(if selected { 1. } else { 0.8 }))
                                .when(selected, |text| text.font_medium());
                            if custom
                                && let Some(mode @ ("light" | "dark")) =
                                    theme["appearance"].as_str()
                            {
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
                                let check = assets::icon_color_at(
                                    ui,
                                    "check",
                                    false,
                                    ui.theme().accent,
                                    14.,
                                );
                                ui.image(&check)
                                    .size(14, 14)
                                    .aria_label(assets::t("theme.active"));
                            }
                        });
                });
            });
            if response.clicked() {
                self.pref("themeId", json!(id));
            }
            let inside = ui
                .pointer()
                .is_some_and(|(x, y)| response.rect().contains(x, y));
            let show = inside || response.focused();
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
        });
    }
}
