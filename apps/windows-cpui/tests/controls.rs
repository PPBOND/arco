#[path = "../../../.orchestra/cpui-sdk/crates/cpui/tests/integration/common.rs"]
#[allow(dead_code)]
mod common;
#[path = "../../../.orchestra/cpui-sdk/crates/cpui/tests/integration/pointer_dnd.rs"]
mod pointer_dnd;
#[path = "../../../.orchestra/cpui-sdk/crates/cpui/tests/integration/popups.rs"]
mod popups;
#[path = "../../../.orchestra/cpui-sdk/crates/cpui/tests/integration/resizable.rs"]
mod resizable;
#[path = "../../../.orchestra/cpui-sdk/crates/cpui/tests/integration/rounded_clip.rs"]
mod rounded_clip;
#[path = "../../../.orchestra/cpui-sdk/crates/cpui/tests/integration/table_selection.rs"]
mod table_selection;

use common::Driver;
use cpui::{App, Color, Theme, Ui, accesskit::Role};

struct RoundedHit {
    radius: [f32; 4],
    nested: bool,
    hits: u32,
}

struct TranslucentShadow {
    shadow: bool,
    clip: bool,
    alpha: f32,
    offset: f32,
}

struct ShadowCanvas {
    cutout: bool,
    opaque: bool,
}
impl App for ShadowCanvas {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.custom_area(1, cpui::Sizing::Fixed(140.), cpui::Sizing::Fixed(120.));
    }
    fn paint(&mut self, _: u32, frame: &mut cpui::Frame<'_>, bounds: cpui::Rect) {
        if self.opaque {
            frame.rect(bounds, Color::hex(0xffffff));
        }
        let rect = cpui::Rect::new(24., 24., 80., 60.);
        let color = Color::hex(0x2266bb).alpha(0.5);
        if self.cutout {
            frame.shadow_outside(rect, 12., 10., 2., color);
        } else {
            frame.shadow(rect, 12., 10., 2., color, None);
        }
    }
}
#[test]
fn exact_shadow_corners_preserve_src_over_alpha_on_transparent_targets() {
    let draw = |cutout, opaque| {
        let mut r = cpui::Offscreen::new_transparent(140., 120., 1.).unwrap();
        let theme = Theme {
            background: Color::hex(0xffffff).alpha(if opaque { 1. } else { 0. }),
            ..Theme::light()
        };
        cpui::Context::new(theme).frame(&mut r, &mut ShadowCanvas { cutout, opaque });
        r.snapshot().pixels.clone()
    };
    for opaque in [false, true] {
        let direct = draw(false, opaque);
        let cutout = draw(true, opaque);
        let corner = 25 * 140 + 25;
        assert_eq!(cutout[corner], direct[corner], "fully outside the cutout");
        if opaque {
            assert!(cutout.iter().all(|pixel| pixel >> 24 == 255));
        } else {
            assert!(cutout[corner] >> 24 > 0);
            assert_eq!(cutout[35 * 140 + 35], 0, "fully inside the cutout");
        }
    }
}
impl App for TranslucentShadow {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column().p(24).children(|ui| {
            let card = ui
                .column()
                .size(80, 60)
                .rounded(12)
                .bg(Color::hex(0x6699cc).alpha(self.alpha));
            let card = if self.shadow {
                card.shadow(1, self.offset, Color::hex(0x000000).alpha(0.7))
            } else {
                card
            };
            let card = if self.clip {
                card.clip_children()
            } else {
                card
            };
            card.children(|ui| {
                ui.column().fill().children(|_| {});
            });
        });
    }
}
#[test]
fn shadows_exclude_the_original_card_interior_for_translucent_and_empty_fills() {
    for scale in [1.0, 1.25] {
        for clip in [false, true] {
            for alpha in [0., 0.4, 1.] {
                for offset in [-3., 1., 3.] {
                    let mut d = Driver::new(TranslucentShadow {
                        shadow: false,
                        clip,
                        alpha,
                        offset,
                    });
                    d.r = cpui::Offscreen::new(400., 300., scale).unwrap();
                    d.frame();
                    let width = d.r.snapshot().width as usize;
                    let before = d.r.snapshot().pixels.clone();
                    d.app.shadow = true;
                    assert!(d.frame().damaged > 0.);
                    let after = d.r.snapshot();
                    for y in (32. * scale) as usize..(76. * scale) as usize {
                        for x in (32. * scale) as usize..(96. * scale) as usize {
                            let at = y * width + x;
                            assert_eq!(
                                before[at], after.pixels[at],
                                "interior ({x},{y}), scale={scale}, clip={clip}, alpha={alpha}, offset={offset}"
                            );
                        }
                    }
                    assert_ne!(before, after.pixels, "the outer shadow is still drawn");
                }
            }
        }
    }
}
impl App for RoundedHit {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let mut theme = ui.theme();
        theme.control_height = if self.nested { 60. } else { 80. };
        ui.with_theme(theme, |ui| {
            ui.column()
                .size(120, 80)
                .rounded_tl(self.radius[0])
                .rounded_tr(self.radius[1])
                .rounded_br(self.radius[2])
                .rounded_bl(self.radius[3])
                .clip_children()
                .drag_window()
                .children(|ui| {
                    if self.nested {
                        ui.column()
                            .size(60, 60)
                            .rounded_full()
                            .clip_children()
                            .children(|ui| {
                                if ui.button("hit").w_fill().clicked() {
                                    self.hits += 1;
                                }
                            });
                    } else if ui.button("hit").w_fill().clicked() {
                        self.hits += 1;
                    }
                });
        });
    }
}
#[test]
fn rounded_hit_masks_match_individual_corners_dpi_and_live_geometry() {
    for scale in [1.0, 1.25, 1.5] {
        let mut d = Driver::new(RoundedHit {
            radius: [24., 0., 8., 0.],
            nested: false,
            hits: 0,
        });
        d.r = cpui::Offscreen::new(400., 300., scale).unwrap();
        d.frame();
        d.click_at((1., 1.));
        assert_eq!(d.app.hits, 0, "clipped top left at {scale}");
        assert!(!d.ctx.title_bar_widget_at(1., 1.));
        d.click_at((118., 1.));
        d.click_at((1., 78.));
        assert_eq!(d.app.hits, 2, "square corners at {scale}");
        assert!(d.ctx.title_bar_widget_at(60., 40.));
        d.app.radius = [0.; 4];
        d.frame();
        d.click_at((1., 1.));
        assert_eq!(d.app.hits, 3, "updated clip at the same point");
        d.app.nested = true;
        d.frame();
        d.click_at((58., 58.));
        assert_eq!(d.app.hits, 3, "nested transparent corner");
        d.click_at((30., 30.));
        assert_eq!(d.app.hits, 4);
    }
}

struct ClippedLink {
    clip: bool,
    hits: u32,
}
impl App for ClippedLink {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let panel = ui.column().size(120, 80).rounded(24);
        let panel = if self.clip {
            panel.clip_children()
        } else {
            panel
        };
        panel.children(|ui| {
            if ui
                .rich_text(|text| {
                    text.link("click this link", 1);
                })
                .clicked_key()
                .is_some()
            {
                self.hits += 1;
            }
        });
    }
}
#[test]
fn rich_link_hits_respect_the_same_rounded_clip_as_widgets() {
    let mut d = Driver::new(ClippedLink {
        clip: true,
        hits: 0,
    });
    d.click_at((1., 2.));
    assert_eq!(d.app.hits, 0);
    d.app.clip = false;
    d.frame();
    d.click_at((1., 2.));
    assert_eq!(d.app.hits, 1);
}

struct ClippedScroll {
    offset: f32,
}
impl App for ClippedScroll {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let (_, area) = ui
            .scroll()
            .size(120, 80)
            .rounded(24)
            .children_with_response(|ui| {
                ui.column().w_fill().h(600).children(|ui| {
                    ui.text("scroll content");
                });
            });
        self.offset = ui.scroll_metrics(&area).map_or(0., |m| m.offset);
    }
}
#[test]
fn rounded_scroll_areas_ignore_wheel_input_in_the_transparent_corner() {
    let mut d = Driver::new(ClippedScroll { offset: 0. });
    d.ctx.input.pointer = Some((1., 1.));
    d.ctx.input.scroll = 40.;
    d.frame();
    d.frame();
    assert_eq!(d.app.offset, 0.);
    d.ctx.input.pointer = Some((60., 40.));
    d.ctx.input.scroll = 40.;
    d.frame();
    d.frame();
    assert!(d.app.offset > 0.);
}

struct ClippedPopup(i32);
impl App for ClippedPopup {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column()
            .size(120, 40)
            .rounded(20)
            .clip_children()
            .children(|ui| {
                ui.select(&mut self.0, &[(1, "one"), (2, "two")])
                    .aria_label("clipped select")
                    .w(120);
            });
    }
}
#[test]
fn popup_hits_escape_the_rounded_clip_of_their_anchor() {
    let mut d = Driver::new(ClippedPopup(1));
    d.click(Role::ComboBox, "clipped select");
    d.frame();
    let option = d
        .nodes()
        .into_iter()
        .find(|(_, n)| n.label() == Some("two"))
        .unwrap()
        .1;
    assert!(option.bounds().unwrap().y1 > 40.);
    d.click_node(&option);
    assert_eq!(d.app.0, 2);
}

#[derive(Default)]
struct DragTable {
    offset: f32,
}
impl App for DragTable {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column().fill().children(|ui| {
            let source = ui.button("drag source").response();
            ui.drag_source(&source, || 1_u8);
            let columns = [cpui::TableColumn::new("header").sortable()];
            let mut sort = None;
            let table = ui
                .table(&columns, 100)
                .sort(&mut sort)
                .h(180)
                .row_height(30)
                .show(|row, i| {
                    row.text(i);
                });
            self.offset = ui
                .scroll_metrics(&table.response())
                .map_or(0., |m| m.offset);
        });
    }
}
#[test]
fn dragging_over_either_header_edge_never_scrolls_toward_the_table_bottom() {
    for bottom in [false, true] {
        let mut d = Driver::new(DragTable::default());
        let header = d.node(Role::ColumnHeader, "header").bounds().unwrap();
        let x = ((header.x0 + header.x1) * 0.5) as f32;
        d.ctx.input.pointer = Some((x, header.y1 as f32 + 60.));
        d.ctx.input.scroll = 80.;
        d.frame();
        d.frame();
        let before = d.app.offset;
        assert!(before > 0.);
        d.ctx.input.pointer = Some(common::center(&d.node(Role::Button, "drag source")));
        (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
        d.frame();
        let y = if bottom {
            header.y1 - 1.
        } else {
            header.y0 + 1.
        } as f32;
        d.ctx.input.pointer = Some((x, y));
        for _ in 0..4 {
            d.frame();
        }
        assert!(
            d.app.offset <= before,
            "header bottom={bottom}: {} > {before}",
            d.app.offset
        );
    }
}

struct ClippedCard {
    intrinsic: bool,
    hits: u32,
}
impl App for ClippedCard {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let panel = ui.column().w(200).p(4).gap(8);
        let panel = if self.intrinsic {
            panel.clip_children()
        } else {
            panel.overflow_hidden()
        };
        panel.children(|ui| {
            for name in ["first", "second"] {
                ui.row().w_fill().h(40).children(|ui| {
                    if ui.button(name).clicked() {
                        self.hits += 1;
                    }
                });
            }
        });
        ui.button("after");
    }
}
#[test]
fn intrinsic_clipping_fits_content_and_preserves_existing_containment() {
    for (intrinsic, height) in [(false, 8.), (true, 96.)] {
        let mut d = Driver::with_size(ClippedCard { intrinsic, hits: 0 }, 400., 300.);
        d.frame();
        assert_eq!(d.node(Role::Button, "after").bounds().unwrap().y0, height);
        if intrinsic {
            d.click(Role::Button, "first");
            d.click(Role::Button, "second");
            assert_eq!(d.app.hits, 2);
        }
    }
}
struct RoundedCard(u32);
impl App for RoundedCard {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column()
            .w(200)
            .rounded(16)
            .clip_children()
            .children(|ui| {
                for (name, color) in [("top", 0xff0000), ("bottom", 0x0000ff)] {
                    ui.row()
                        .w_fill()
                        .h(40)
                        .bg(Color::hex(color))
                        .children(|ui| {
                            if ui.button(name).clicked() {
                                self.0 += 1;
                            }
                        });
                }
            });
        ui.button("after");
    }
}
#[test]
fn rounded_intrinsic_clipping_masks_pixels_and_keeps_both_rows_interactive() {
    let mut d = Driver::with_size(RoundedCard(0), 300., 200.);
    d.frame();
    let image = d.r.snapshot();
    assert_eq!(image.pixels[0], 0xffffffff);
    assert_eq!(image.pixels[20 * image.width as usize + 150], 0xffff0000);
    assert_eq!(image.pixels[60 * image.width as usize + 150], 0xff0000ff);
    assert_eq!(d.node(Role::Button, "after").bounds().unwrap().y0, 80.);
    d.click(Role::Button, "top");
    d.click(Role::Button, "bottom");
    assert_eq!(d.app.0, 2);
}
struct ScrollContainment {
    height: f32,
    range: f32,
}
impl App for ScrollContainment {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column().fill().children(|ui| {
            ui.column().w_fill().h(40).children(|_| {});
            let (_, area) = ui
                .scroll()
                .fill()
                .clip_children()
                .children_with_response(|ui| {
                    ui.column().w_fill().h(600).children(|ui| {
                        ui.button("content");
                    });
                });
            if let Some(metrics) = ui.scroll_metrics(&area) {
                self.height = metrics.viewport;
                self.range = metrics.max_offset();
            }
        });
    }
}
#[test]
fn scroll_areas_keep_their_viewport_and_range_with_a_clipping_style() {
    let mut d = Driver::with_size(
        ScrollContainment {
            height: 0.,
            range: 0.,
        },
        400.,
        300.,
    );
    d.frame();
    d.frame();
    assert_eq!(d.app.height, 260.);
    assert_eq!(d.app.range, 340.);
}

struct Choices {
    value: i32,
    editable: bool,
    disabled: bool,
}
impl App for Choices {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let values = [(1, "one"), (2, "two")];
        if self.editable {
            ui.combobox(&mut self.value, &values)
                .aria_label("mode")
                .disabled(self.disabled);
        } else {
            ui.select(&mut self.value, &values)
                .aria_label("mode")
                .disabled(self.disabled);
        }
    }
}
#[test]
fn assistive_popup_expansion_is_idempotent_for_selects_and_editable_comboboxes() {
    use cpui::accesskit::{Action, ActionRequest, TreeId};
    for editable in [false, true] {
        let mut d = Driver::new(Choices {
            value: 1,
            editable,
            disabled: false,
        });
        let request = |d: &mut Driver<Choices>, action| {
            let target_node = d.id(Role::ComboBox, "mode");
            d.ctx.accessibility_action(ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            })
        };
        assert!(request(&mut d, Action::Expand));
        assert!(request(&mut d, Action::Expand));
        d.frame();
        d.frame();
        assert_eq!(d.first(Role::ComboBox).is_expanded(), Some(true));
        assert!(request(&mut d, Action::Collapse));
        assert!(request(&mut d, Action::Collapse));
        d.frame();
        d.frame();
        assert_eq!(d.first(Role::ComboBox).is_expanded(), Some(false));
        d.app.disabled = true;
        d.frame();
        assert!(!request(&mut d, Action::Expand));
    }
}

struct Switches {
    small: bool,
    large: bool,
}
impl App for Switches {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.switch(&mut self.small, "")
            .size(30, 18)
            .aria_label("small");
        ui.switch(&mut self.large, "")
            .size(38, 22)
            .aria_label("large");
    }
}
#[test]
fn sized_unlabelled_switches_keep_exact_tracks_and_pointer_activation() {
    let mut d = Driver::new(Switches {
        small: false,
        large: false,
    });
    for (label, width, height) in [("small", 30., 18.), ("large", 38., 22.)] {
        let bounds = d.node(Role::Switch, label).bounds().unwrap();
        assert_eq!(
            (bounds.x1 - bounds.x0, bounds.y1 - bounds.y0),
            (width, height)
        );
    }
    let before = d.r.snapshot().pixels.clone();
    let at = common::center(&d.node(Role::Switch, "small"));
    d.ctx.input.pointer = Some(at);
    (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
    d.frame();
    assert!(!d.app.small);
    assert_eq!(
        d.r.snapshot().pixels,
        before,
        "pointer press preserves the reference thumb shape"
    );
    (d.ctx.input.released, d.ctx.input.down) = (true, false);
    d.frame();
    assert!(d.app.small);
    d.click(Role::Switch, "large");
    assert!(d.app.large);
}

struct PaletteSwitch {
    on: bool,
    theme: Theme,
}
impl App for PaletteSwitch {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.with_theme(self.theme, |ui| {
            ui.switch(&mut self.on, "").size(30, 18);
        });
    }
}
#[test]
fn switch_thumbs_follow_light_dark_and_changed_palette_surfaces() {
    for (background, on, expected) in [
        (0xe0f0e0, false, 0xffe0f0e0),
        (0xe0f0e0, true, 0xffe0f0e0),
        (0x102030, false, 0xff9aaabb),
        (0x102030, true, 0xff102030),
    ] {
        let theme = Theme {
            background: Color::hex(background),
            muted_foreground: Color::hex(0x9aaabb),
            accent_foreground: Color::hex(0xff0000),
            motion: 0.,
            ..Theme::light()
        };
        let mut d = Driver::with_size(PaletteSwitch { on, theme }, 80., 40.);
        let x = if on { 21 } else { 9 };
        let pixel = |d: &Driver<PaletteSwitch>| {
            let frame = d.r.snapshot();
            frame.pixels[9 * frame.width as usize + x]
        };
        assert_eq!(pixel(&d), expected);
        if on {
            d.app.theme.background = Color::hex(0xc0d0e0);
            d.frame();
            assert_eq!(
                pixel(&d),
                0xffc0d0e0,
                "surface changes invalidate the existing thumb"
            );
        }
    }
}

struct Panes {
    size: f32,
    deferred: bool,
}
impl App for Panes {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let panes = ui
            .resizable(&mut self.size)
            .divider_width(1)
            .min(60)
            .max(300);
        let panes = if self.deferred {
            panes.resize_on_release()
        } else {
            panes
        };
        panes
            .first(|ui| {
                ui.button("left").w_fill();
            })
            .second(|ui| {
                ui.button("right").w_fill();
            });
    }
}
#[test]
fn thin_dividers_keep_the_full_drag_target_without_a_grab_jump() {
    for offset in [-1., 0.5, 2.] {
        let mut d = Driver::with_size(
            Panes {
                size: 120.,
                deferred: false,
            },
            400.,
            300.,
        );
        let bounds = d.first(Role::Splitter).bounds().unwrap();
        assert_eq!(bounds.x1 - bounds.x0, 5.);
        assert_eq!(d.node(Role::Button, "right").bounds().unwrap().x0, 121.);
        d.ctx.input.pointer = Some((120. + offset, 50.));
        (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
        d.frame();
        assert_eq!(d.app.size, 120.);
        d.ctx.input.pointer = Some((150. + offset, 50.));
        d.frame();
        assert_eq!(d.app.size, 150.);
    }
}
#[test]
fn reference_dragging_shows_a_guide_and_reflows_once_on_release() {
    let mut d = Driver::with_size(
        Panes {
            size: 120.,
            deferred: true,
        },
        400.,
        300.,
    );
    let before = d.r.snapshot().pixels.clone();
    d.ctx.input.pointer = Some((120.5, 50.));
    (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
    d.frame();
    d.ctx.input.pointer = Some((150.5, 50.));
    d.frame();
    assert_eq!(d.app.size, 120.);
    assert_eq!(d.node(Role::Button, "right").bounds().unwrap().x0, 121.);
    assert_ne!(
        d.r.snapshot().pixels[100 * 400 + 150],
        before[100 * 400 + 150]
    );
    (d.ctx.input.released, d.ctx.input.down) = (true, false);
    d.frame();
    d.frame();
    assert_eq!(d.app.size, 150.);
    assert_eq!(d.node(Role::Button, "right").bounds().unwrap().x0, 151.);
}
