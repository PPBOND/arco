use crate::assets;
use cpui::{Color, Response, Ui};

pub(crate) fn token(role: &str) -> Color {
    let palette = assets::current_palette();
    assets::color(palette.get(role).unwrap_or(&palette["mutedForeground"]))
}
/// One line of the work log. Between messages it is plain text, as they are. The steps of an open
/// group have icons, in the column of the mark beside the composer.
pub(crate) const ROW: f32 = 28.;
/// The icons' column, and where the text beside it starts.
pub(crate) const RAIL: f32 = 16.;
pub(crate) const TEXT: f32 = 23.;

pub(crate) struct Header<'a> {
    pub hint: Option<&'a str>,
    pub name: &'a str,
    pub icon: Option<(&'a str, Color)>,
    pub expanded: Option<bool>,
    pub clock: Option<&'a str>,
}

impl Header<'_> {
    /// A step, a thought or a group of steps: its label, the arrow right behind it, then what came
    /// of it. The entire row is one keyboard and pointer target. `after` is the room the last part
    /// needs, which a long label leaves free.
    pub fn show(
        self,
        ui: &mut Ui<'_>,
        after: f32,
        label: impl FnOnce(&mut Ui<'_>, Color),
        detail: impl FnOnce(&mut Ui<'_>),
    ) -> Response {
        self.show_step(ui, false, after, label, detail)
    }

    pub fn show_step(
        self,
        ui: &mut Ui<'_>,
        leading: bool,
        after: f32,
        label: impl FnOnce(&mut Ui<'_>, Color),
        detail: impl FnOnce(&mut Ui<'_>),
    ) -> Response {
        // Static rows expose their text directly. There is no button for CPUI to describe.
        let button = self.expanded.is_some();
        let name = if button { self.name } else { "" };
        let response = ui.disclosure_row(name, self.expanded, |ui, response| {
            let hot = button && (response.hovered() || response.focused());
            self.draw(ui, hot, leading, after, label, detail);
        });
        if button {
            self.describe(ui, &response);
        }
        response
    }

    /// A step whose whole row does something other than unfold.
    pub fn action(
        self,
        ui: &mut Ui<'_>,
        after: f32,
        label: impl FnOnce(&mut Ui<'_>, Color),
        detail: impl FnOnce(&mut Ui<'_>),
    ) -> Response {
        let response = ui.action_row(self.name, None, |ui, response| {
            let hot = response.hovered() || response.focused();
            self.draw(ui, hot, false, after, label, detail);
        });
        self.describe(ui, &response);
        response
    }

    /// A notice: one line of text to the end of the row, whole in a tooltip when cut off.
    pub fn line(self, ui: &mut Ui<'_>, ink: Color) {
        let scale = ui.theme().text_scale;
        let font = cpui::Font::ui(ui.theme().text_size(13.));
        let room = ui.available_width() - TEXT * scale;
        let cut = ui.font_system().measure(font, self.name) > room + 0.5;
        ui.row()
            .w_fill()
            .min_h(ROW * scale)
            .gap((TEXT - RAIL) * scale)
            .items_center()
            .children(|ui| {
                self.icon(ui, scale);
                let text = ui
                    .text(self.name)
                    .text_size(13.)
                    .line_height(20.)
                    .text_color(ink)
                    .w_fill()
                    .truncate()
                    .selectable();
                if cut {
                    text.tooltip(self.name);
                }
            });
    }

    fn icon(&self, ui: &mut Ui<'_>, scale: f32) {
        let Some((name, ink)) = self.icon else {
            return;
        };
        let theme = ui.theme();
        let px = 12. * scale;
        let icon = assets::icon_color_at(ui, name, false, ink, px);
        ui.column()
            .size(18. * scale, 18. * scale)
            .rounded(5)
            .bg(theme.surface)
            .border(1, theme.border)
            .center()
            .children(|ui| {
                ui.image(&icon).size(px, px);
            });
    }

    fn draw(
        &self,
        ui: &mut Ui<'_>,
        hot: bool,
        leading: bool,
        after: f32,
        label: impl FnOnce(&mut Ui<'_>, Color),
        detail: impl FnOnce(&mut Ui<'_>),
    ) {
        let theme = ui.theme();
        let scale = theme.text_scale;
        let gap = (TEXT - RAIL) * scale;
        let ink = if hot {
            theme.foreground
        } else {
            // Without an icon the line stays apart from the replies around it by its ink.
            let quiet = if self.icon.is_some() { 0.34 } else { 0.72 };
            theme.foreground.mix(theme.muted_foreground, quiet)
        };
        let arrow = self.expanded.map_or(0., |_| 12. * scale + gap);
        // A step is a row of a card and lights up as one.
        let step = self.icon.is_some();
        let start = if step {
            (TEXT + 2.) * scale + 2. * STEP_INSET
        } else {
            0.
        };
        let room = ui.available_width() - start - arrow - after * scale;
        let row = ui.row().w_fill().gap(gap).items_center();
        let row = if step {
            row.min_h((ROW + 2.) * scale)
                .px(STEP_INSET)
                .rounded(7)
                .bg(theme
                    .foreground
                    .alpha(if hot && self.expanded != Some(true) {
                        0.045
                    } else {
                        0.
                    }))
        } else {
            row.min_h(ROW * scale)
        };
        let arrow = |ui: &mut Ui<'_>| {
            if let Some(open) = self.expanded {
                let glyph = if open {
                    "chevron-down"
                } else {
                    "chevron-right"
                };
                let ink = if hot {
                    theme.foreground
                } else {
                    theme.muted_foreground.alpha(0.7)
                };
                let glyph = assets::icon_color_at(ui, glyph, false, ink, 12. * scale);
                ui.image(&glyph).size(12. * scale, 12. * scale);
            }
        };
        row.children(|ui| {
            if leading {
                arrow(ui);
            }
            self.icon(ui, scale);
            ui.row()
                .max_w(room.max(24.))
                .gap(6. * scale)
                .items_center()
                .children(|ui| label(ui, ink));
            if !leading {
                arrow(ui);
            }
            detail(ui);
        });
    }

    // Titles can hold entire scripts. A screen reader gets them. No tooltip repeats them, as the
    // details open below the row.
    fn describe(&self, ui: &mut Ui<'_>, response: &Response) {
        match (self.hint, self.clock) {
            (Some(hint), Some(clock)) => {
                ui.aria_description(response, format_args!("{hint} · {clock}"))
            }
            (Some(hint), None) => ui.aria_description(response, hint),
            (None, Some(clock)) => ui.aria_description(response, clock),
            (None, None) => {}
        }
    }
}

/// The header and details share one surface. Keep the same parent when
/// folded so keyboard focus does not move when the user opens a step.
pub(crate) fn step_card<R>(ui: &mut Ui<'_>, open: bool, draw: impl FnOnce(&mut Ui<'_>) -> R) -> R {
    let theme = ui.theme();
    ui.column()
        .w_fill()
        .pb(if open { 6. } else { 0. })
        .children(|ui| {
            let card = ui.column().w_fill().gap(0);
            let card = if open {
                card.rounded(crate::CARD)
                    .bg(theme.surface)
                    .border(1, theme.border)
                    .clip_children()
            } else {
                card
            };
            card.children(draw)
        })
}

pub(crate) fn divider(ui: &mut Ui<'_>) {
    let color = ui.theme().border;
    ui.column().w_fill().h(1).bg(color).children(|_| {});
}

pub(crate) fn rail(
    ui: &mut Ui<'_>,
    above: bool,
    below: bool,
    step: bool,
    status: Option<(arco_proto::ToolStatus, bool)>,
) {
    use arco_proto::ToolStatus;
    let theme = ui.theme();
    let scale = theme.text_scale;
    let x = 8. * scale;
    let y = 15. * scale;
    let line = theme.foreground.mix(theme.background, 0.86);
    if above || below {
        let rail = ui
            .column()
            .absolute()
            .left(x - 0.75)
            .w(1.5)
            .top(if above { 0. } else { y });
        let rail = if below { rail.bottom(0) } else { rail.h(y) };
        rail.bg(line).children(|_| {});
    }
    if step {
        let (r, ink) = match status {
            Some((ToolStatus::Failed, _)) => (4., theme.danger),
            Some((ToolStatus::Cancelled, _)) => (4., theme.muted_foreground),
            Some((_, true)) => (5., theme.accent),
            _ => (4., line),
        };
        let radius = r * scale + 2.;
        ui.column()
            .absolute()
            .left(x - radius)
            .top(y - radius)
            .size(radius * 2., radius * 2.)
            .rounded(radius)
            .bg(ink)
            .border(2, theme.background)
            .children(|_| {});
    }
}
/// The room inside a row of it. Its icon and its words stand behind this.
pub(crate) const STEP_INSET: f32 = 8.;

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
                    icon: Some(("brain", token("iconMuted"))),
                    expanded: (!self.static_row).then_some(self.open),
                    clock: Some("12:34:56"),
                })
                .show(
                    ui,
                    0.,
                    |ui, _| {
                        ui.text("Caption 中文🙂").text_size(14.).truncate();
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
    const NOTICE: &str = "Worked 7 steps · Read 1 file · Ran 5 commands";
    struct Row(f32);
    impl App for Row {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            assets::set_current(&serde_json::json!({"language":"en"}), false);
            ui.column().w(self.0).p(8).children(|ui| {
                Header {
                    hint: None,
                    name: NOTICE,
                    icon: Some(("info", token("info"))),
                    expanded: None,
                    clock: None,
                }
                .line(ui, token("secondaryLabel"));
            });
        }
    }
    #[test]
    fn a_notice_shows_a_tooltip_only_when_it_is_cut_off() {
        for (width, cut) in [(700., false), (160., true)] {
            let mut d = crate::test_driver::Driver::with_size(Row(width), 720., 120.);
            let nodes = d.nodes();
            let text = nodes.iter().find(|(_, n)| n.value() == Some(NOTICE));
            let row = text.unwrap().1.bounds().unwrap();
            let start = std::time::Instant::now();
            d.ctx.input.pointer = Some(((row.x0 + 12.) as f32, ((row.y0 + row.y1) / 2.) as f32));
            d.ctx.input.time = Some(start);
            d.frame();
            d.ctx.input.time = Some(start + std::time::Duration::from_millis(800));
            d.frame();
            d.frame();
            let tooltip = d.nodes().iter().any(|(_, n)| n.role() == Role::Tooltip);
            assert_eq!(tooltip, cut, "{width}");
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
