use crate::assets;
use cpui::{Color, Response, Ui};

pub(crate) fn token(role: &str) -> Color {
    let palette = assets::current_palette();
    assets::color(palette.get(role).unwrap_or(&palette["mutedForeground"]))
}
pub(crate) struct Header<'a> {
    pub hint: Option<&'a str>,
    pub name: &'a str,
    /// The text the label shows at 14 px, to tell whether it fits.
    pub shown: &'a str,
    pub icon: &'a str,
    pub spinning: bool,
    pub icon_color: Color,
    pub expanded: Option<bool>,
    pub clock: Option<&'a str>,
}
#[derive(Clone, Copy, PartialEq)]
enum Style {
    Plain,
    Summary,
    Tool,
    Command,
}

impl Header<'_> {
    pub fn show(
        self,
        ui: &mut Ui<'_>,
        label: impl FnOnce(&mut Ui<'_>),
        trailing: impl FnOnce(&mut Ui<'_>),
    ) -> Response {
        self.render(ui, label, trailing, Style::Plain)
    }
    pub fn tool(
        self,
        ui: &mut Ui<'_>,
        command: bool,
        label: impl FnOnce(&mut Ui<'_>),
        trailing: impl FnOnce(&mut Ui<'_>),
    ) -> Response {
        self.render(
            ui,
            label,
            trailing,
            if command { Style::Command } else { Style::Tool },
        )
    }
    pub fn summary(self, ui: &mut Ui<'_>, label: impl FnOnce(&mut Ui<'_>)) -> Response {
        self.render(ui, label, |_| {}, Style::Summary)
    }
    fn render(
        self,
        ui: &mut Ui<'_>,
        label: impl FnOnce(&mut Ui<'_>),
        trailing: impl FnOnce(&mut Ui<'_>),
        style: Style,
    ) -> Response {
        let summary = style == Style::Summary;
        let tool = matches!(style, Style::Tool | Style::Command);
        let theme = ui.theme();
        let scale = theme.text_scale;
        let wide = ui.window_size().0 >= 640.;
        let mut label_width = None;
        let response = ui.disclosure_row(self.name, self.expanded, |ui, response| {
            ui.row()
                .w_fill()
                .min_h(if tool { 38. } else { 24. } * scale)
                .when(tool, |row| {
                    let emphasis = if response.hovered() || response.focused() {
                        0.085
                    } else if self.expanded == Some(true) {
                        0.065
                    } else {
                        0.035
                    };
                    row.px(9)
                        .py(6)
                        .rounded(9)
                        .bg(theme.background.mix(theme.foreground, emphasis))
                })
                .gap(if tool { 8 } else { 6 })
                .items_center()
                .children(|ui| {
                    let disclosure = |ui: &mut Ui<'_>| {
                        if let Some(expanded) = self.expanded {
                            let color = token("iconMuted").alpha(0.7);
                            let arrow = assets::icon_color_at(
                                ui,
                                if expanded {
                                    "chevron-down"
                                } else {
                                    "chevron-right"
                                },
                                false,
                                color,
                                12. * scale,
                            );
                            ui.column()
                                .size(16. * scale, 16. * scale)
                                .center()
                                .children(|ui| {
                                    ui.image(&arrow).size(12. * scale, 12. * scale);
                                });
                        }
                    };
                    if summary {
                        disclosure(ui);
                    }
                    ui.column()
                        .size(24. * scale, 24. * scale)
                        .when(summary, |box_| box_.rounded(7).border(1, token("border")))
                        .center()
                        .children(|ui| {
                            if self.spinning {
                                ui.spinner().size(14. * scale);
                            } else {
                                let px = if summary { 13. } else { 16. } * scale;
                                let icon = assets::icon_color_at(
                                    ui,
                                    self.icon,
                                    false,
                                    self.icon_color,
                                    px,
                                );
                                ui.image(&icon).size(px, px);
                            }
                        });
                    ui.column().w_fill().children(|ui| {
                        label(ui);
                        if style == Style::Command {
                            return;
                        }
                        // A hit-testable column would capture presses intended for the disclosure.
                        let strip = ui.canvas(cpui::Sizing::FILL, 0).pointer_events_none();
                        label_width = Some(strip.paint(|_| {}).rect().w);
                    });
                    trailing(ui);
                    if let Some(clock) = self.clock.filter(|_| wide) {
                        let alpha = if response.hovered() || response.focused() {
                            0.7
                        } else {
                            0.
                        };
                        let color = ui.theme().muted_foreground.alpha(alpha);
                        ui.text(clock)
                            .text_size(10.)
                            .tabular_nums(true)
                            .text_color(color);
                    }
                    if !summary {
                        disclosure(ui);
                    }
                });
        });
        let hint = self.hint.unwrap_or(self.name);
        let tip = match self.clock {
            Some(clock) => std::borrow::Cow::Owned(format!("{hint} · {clock}")),
            None => std::borrow::Cow::Borrowed(hint),
        };
        // Command titles can contain entire scripts. Keep them accessible without
        // reintroducing the preview as a tooltip or measuring the script on hover.
        if style == Style::Command {
            ui.aria_description(&response, tip);
            return response;
        }
        let font = cpui::Font::ui(ui.theme().text_size(14.));
        let abbreviated = self.shown != self.name && !self.shown.contains(self.name);
        if abbreviated
            || (self.clock.is_some() && !wide)
            || label_width.is_none_or(|w| ui.font_system().measure(font, self.shown) > w + 0.5)
        {
            ui.tooltip(&response, tip);
        } else {
            ui.aria_description(&response, tip);
        }
        response
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use cpui::accesskit::{Action, ActionRequest, Role, TreeId};
    use cpui::{App, Key, TextScale};
    struct Page {
        open: bool,
        static_row: bool,
        disabled: bool,
    }
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            assets::set_current(&serde_json::json!({"language":"en"}), false);
            ui.column().w_fill().disabled(self.disabled).children(|ui| {
                if (Header {
                    hint: None,
                    name: "Details",
                    shown: "Caption 中文🙂",
                    icon: "brain",
                    spinning: false,
                    icon_color: token("iconMuted"),
                    expanded: (!self.static_row).then_some(self.open),
                    clock: Some("12:34:56"),
                })
                .show(
                    ui,
                    |ui| {
                        ui.text("Caption 中文🙂").text_size(14.).w_fill().truncate();
                    },
                    |_| {},
                )
                .clicked()
                {
                    self.open = !self.open;
                }
            });
            ui.button("Next");
        }
    }
    fn page() -> Page {
        Page {
            open: false,
            static_row: false,
            disabled: false,
        }
    }
    fn request(target_node: cpui::accesskit::NodeId, action: Action) -> ActionRequest {
        ActionRequest {
            action,
            target_tree: TreeId::ROOT,
            target_node,
            data: None,
        }
    }
    #[test]
    fn whole_header_hits_include_icon_and_right_edge_and_keyboard_activates() {
        let mut d = crate::test_driver::Driver::with_size(page(), 640., 300.);
        for scale in [1., 1.5] {
            d.ctx.set_text_scale(TextScale::Fixed(scale));
            d.frame();
            let b = d.node(Role::Button, "Details").bounds().unwrap();
            let y = ((b.y0 + b.y1) / 2.) as f32;
            d.click_at((b.x0 as f32 + 8., y));
            assert!(d.app.open);
            d.click_at((b.x1 as f32 - 8., y));
            assert!(!d.app.open);
            d.key(Key::Space);
            assert!(d.app.open);
            d.key(Key::Enter);
            assert!(!d.app.open);
        }
    }
    #[test]
    fn disclosure_accessibility_is_single_button_and_expand_is_idempotent() {
        let mut d = crate::test_driver::Driver::new(page());
        assert!(
            d.node(Role::Button, "Details")
                .description()
                .unwrap()
                .contains("12:34:56")
        );
        let id = d.id(Role::Button, "Details");
        for (action, open) in [
            (Action::Expand, true),
            (Action::Expand, true),
            (Action::Collapse, false),
            (Action::Collapse, false),
        ] {
            assert!(d.ctx.accessibility_action(request(id, action)));
            d.frame();
            d.frame();
            assert_eq!(d.app.open, open);
            assert_eq!(d.node(Role::Button, "Details").is_expanded(), Some(open));
        }
        d.key(Key::Tab);
        assert_eq!(d.ctx.accessibility().focus, id);
        d.key(Key::Tab);
        assert_eq!(d.ctx.accessibility().focus, d.id(Role::Button, "Next"));
    }
    struct Row {
        width: f32,
        name: &'static str,
    }
    impl App for Row {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            assets::set_current(&serde_json::json!({"language":"en"}), false);
            let label = "Worked 7 steps · Read 1 file · Ran 5 commands";
            ui.column().w(self.width).p(8).children(|ui| {
                Header {
                    hint: None,
                    name: self.name,
                    shown: label,
                    icon: "layers",
                    spinning: false,
                    icon_color: token("iconMuted"),
                    expanded: Some(false),
                    clock: None,
                }
                .show(
                    ui,
                    |ui| {
                        ui.text(label).text_size(14.).w_fill().truncate();
                    },
                    |_| {},
                );
            });
        }
    }
    #[test]
    fn a_row_shows_a_tooltip_only_when_its_label_is_cut_off_or_abbreviated() {
        let label = "Worked 7 steps · Read 1 file · Ran 5 commands";
        let longer = "Worked 7 steps · Read 1 file · Ran 5 commands\nthen 2 more";
        for (width, name, cut) in [
            (700., label, false),
            (160., label, true),
            (700., longer, true),
        ] {
            let mut d = crate::test_driver::Driver::with_size(Row { width, name }, 720., 120.);
            let row = d.first(Role::Button).bounds().unwrap();
            let start = std::time::Instant::now();
            d.ctx.input.pointer = Some(((row.x0 + 12.) as f32, ((row.y0 + row.y1) / 2.) as f32));
            d.ctx.input.time = Some(start);
            d.frame();
            d.ctx.input.time = Some(start + std::time::Duration::from_millis(800));
            d.frame();
            d.frame();
            let tooltip = d.nodes().iter().any(|(_, n)| n.role() == Role::Tooltip);
            assert_eq!(tooltip, cut, "{width} {name}");
        }
    }
    #[test]
    fn static_and_disabled_headers_never_trap_tab_or_toggle() {
        for static_row in [true, false] {
            let mut p = page();
            p.static_row = static_row;
            p.disabled = !static_row;
            let mut d = crate::test_driver::Driver::new(p);
            d.key(Key::Tab);
            assert_eq!(d.ctx.accessibility().focus, d.id(Role::Button, "Next"));
            d.click_at((8., 12.));
            d.key(Key::Space);
            assert!(!d.app.open);
            if static_row {
                assert!(
                    !d.nodes()
                        .iter()
                        .any(|(_, n)| n.role() == Role::Button && n.label() == Some("Details"))
                );
                assert!(
                    d.nodes()
                        .iter()
                        .any(|(_, n)| n.value() == Some("Caption 中文🙂"))
                );
            } else {
                assert!(
                    !d.ctx.accessibility_action(request(
                        d.id(Role::Button, "Details"),
                        Action::Expand
                    ))
                );
            }
        }
    }
    struct Sizes {
        needed: f32,
    }
    impl App for Sizes {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let m = ui.font_system().metrics(cpui::Font::new(
                cpui::FontKind::Mono,
                ui.theme().text_size(30.),
            ));
            self.needed = m.ascent + m.descent;
            ui.column().p(8).gap(8).children(|ui| {
                ui.rich_text::<()>(|t| {
                    t.text("Caption +17");
                })
                .text_size(14.)
                .aria_label("base");
                ui.rich_text::<()>(|t| {
                    t.text("Caption ");
                    t.text("+17").text_size(12.).mono();
                })
                .text_size(14.)
                .aria_label("small");
                ui.rich_text::<()>(|t| {
                    t.text("Caption ");
                    t.text("+17").text_size(30.).mono();
                })
                .text_size(14.)
                .aria_label("large");
                ui.rich_text::<()>(|t| {
                    t.text("中文🙂 ");
                    t.text("עברית").text_size(20.);
                    t.text(" +17").text_size(12.).mono();
                })
                .text_size(14.)
                .selectable()
                .aria_label("copy");
                ui.rich_text::<()>(|t| {
                    t.text("long 中文🙂 ");
                    t.text("+17 −20".repeat(200)).text_size(12.).mono();
                })
                .text_size(14.)
                .w(150)
                .truncate()
                .aria_label("ellipsis");
            });
        }
    }
    #[test]
    fn mixed_sizes_keep_default_room_expand_for_large_text_and_copy_utf8_bidi() {
        let mut d = crate::test_driver::Driver::with_size(Sizes { needed: 0. }, 640., 400.);
        for scale in [1., 1.5] {
            d.ctx.set_text_scale(TextScale::Fixed(scale));
            d.frame();
            let base = d.node(Role::Label, "base").bounds().unwrap();
            let small = d.node(Role::Label, "small").bounds().unwrap();
            let large = d.node(Role::Label, "large").bounds().unwrap();
            assert!((base.height() - small.height()).abs() < 0.1);
            assert!(
                large.height() > base.height() && large.height() + 0.1 >= d.app.needed as f64,
                "scale={scale} base={base:?} small={small:?} large={large:?}"
            );
            assert!(small.width() < base.width());
            let r = d.node(Role::Label, "ellipsis").bounds().unwrap();
            assert!(r.width() <= 150.5);
            let r = d.node(Role::Label, "copy").bounds().unwrap();
            for _ in 0..3 {
                d.click_at((r.x0 as f32 + 3., r.y0 as f32 + 6.));
            }
            d.ctx.input.keys.push(Key::Copy);
            assert_eq!(d.frame().clipboard.as_deref(), Some("中文🙂 עברית +17"));
        }
    }
}
