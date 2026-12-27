//! The two layers of the window: the chrome, which holds the sidebar, and above it the panel with
//! the conversation or a page. Each is one plain color of the palette.
use crate::assets;
use cpui::{Color, FillRule, Path, StrokeStyle, Ui};
use std::cell::RefCell;
use std::f32::consts::{FRAC_PI_2, PI};

/// Between the panel and the edges of the window. A maximized window has none, so that the pointer
/// reaches the window's buttons in its corner.
pub(crate) const MARGIN: f32 = 8.;
/// The corners of the panel.
pub(crate) const RADIUS: f32 = 14.;

pub(crate) fn chrome() -> Color {
    assets::color(&assets::current_palette()["sidebar"])
}

/// The panel in a pane `width` wide, and what it holds. `draw` gets the width inside.
///
/// The frame is drawn after the content and only where it shows: the chrome beside the panel, its
/// hairline and its four corners. A rounded card below the content would be filled again with
/// every line that scrolls, and the content would need a rounded clip.
pub(crate) fn panel(ui: &mut Ui<'_>, width: f32, page: Color, draw: impl FnOnce(&mut Ui<'_>, f32)) {
    let theme = ui.theme();
    let (inset, hair) = (inset(ui), hairline(ui));
    let line = line_on(page, theme);
    let pane = ui.column().w(width).h_fill().gap(0);
    // The window has the page's color already.
    let pane = if page == theme.background {
        pane
    } else {
        pane.bg(page)
    };
    pane.children(|ui| {
        let content = ui.column().fill().gap(0).pl(hair).pt(inset);
        let content = content.pr(inset).pb(inset);
        content.children(|ui| draw(ui, (width - hair - inset).max(0.)));
        frame(ui, line);
    });
}

fn frame(ui: &mut Ui<'_>, line: Color) {
    let chrome = chrome();
    let (margin, hair) = (margin(ui), hairline(ui));
    // The corners draw their part of the hairline themselves.
    let start = margin + RADIUS;
    let left = ui.column().absolute().left(0).top(start).bottom(start);
    left.w(hair).bg(line).children(|_| {});
    if margin > 0. {
        for below in [false, true] {
            let place = |strip: cpui::Container<'_, '_>, at: f32| {
                let strip = if below {
                    strip.bottom(at)
                } else {
                    strip.top(at)
                };
                strip.children(|_| {});
            };
            let strip = ui.column().absolute().left(0).right(0);
            place(strip.h(margin).bg(chrome), 0.);
            let strip = ui.column().absolute().left(RADIUS).right(start);
            place(strip.h(hair).bg(line), margin);
        }
        let strip = ui.column().absolute().top(margin).bottom(margin);
        strip.right(0).w(margin).bg(chrome).children(|_| {});
        let strip = ui.column().absolute().top(start).bottom(start);
        strip.right(margin).w(hair).bg(line).children(|_| {});
    }
    for (right, below) in [(false, false), (false, true), (true, false), (true, true)] {
        if !right || margin > 0. {
            corner(ui, (right, below), (margin, hair), (chrome, line));
        }
    }
}

/// The chrome outside one round corner of the panel, and the hairline around it.
fn corner(
    ui: &mut Ui<'_>,
    (right, below): (bool, bool),
    (margin, hair): (f32, f32),
    (chrome, line): (Color, Color),
) {
    let place = ui.column().absolute();
    let place = if right {
        place.right(margin)
    } else {
        place.left(0)
    };
    let place = if below {
        place.bottom(margin)
    } else {
        place.top(margin)
    };
    place.children(|ui| {
        let canvas = ui.canvas(RADIUS, RADIUS).pointer_events_none();
        canvas.paint(|p| {
            let edge = |far: bool| if far { RADIUS } else { 0. };
            let center = (edge(!right), edge(!below));
            let from = if below { FRAC_PI_2 } else { -FRAC_PI_2 };
            let to = match (right, below) {
                (true, _) => 0.,
                (false, true) => PI,
                (false, false) => -PI,
            };
            // It reaches past the canvas, which cuts it off, so that its straight sides are sharp.
            let out = |far: bool| if far { RADIUS + 2. } else { -2. };
            // CPUI copies each path into the frame, so all corners can reuse the same buffers.
            thread_local! {
                static PATH: RefCell<Path> = const { RefCell::new(Path::new()) };
            }
            PATH.with_borrow_mut(|path| {
                path.clear();
                path.move_to(out(right), out(below));
                path.line_to(center.0, out(below));
                path.line_to(center.0, edge(below));
                path.arc(center, RADIUS, from, to);
                path.line_to(out(right), center.1).close();
                p.fill_path(path, FillRule::NonZero, chrome);
                path.clear();
                path.arc(center, RADIUS - hair * 0.5, from, to);
                p.stroke_path(path, StrokeStyle::new(hair), line);
            });
        });
    });
}

/// The chrome in place of the panel, for conversations that have a card each.
pub(crate) fn tray(ui: &mut Ui<'_>, width: f32, draw: impl FnOnce(&mut Ui<'_>, f32)) {
    let margin = margin(ui);
    let tray = ui.column().w(width).h_fill().gap(0).bg(chrome());
    let tray = tray.pt(margin).pr(margin).pb(margin);
    tray.children(|ui| draw(ui, (width - margin).max(0.)));
}

/// The sides at which a card reaches the edge of the window. It has no line there.
#[derive(Clone, Copy)]
pub(crate) struct Sides {
    top: bool,
    right: bool,
    bottom: bool,
}

impl Sides {
    /// Only a maximized window has no chrome around its cards.
    pub(crate) fn of(ui: &Ui<'_>, top: bool, right: bool, bottom: bool) -> Self {
        let open = margin(ui) == 0.;
        Self {
            top: top && open,
            right: right && open,
            // On Windows the row with the button of the terminal is below them.
            bottom: bottom && open && cfg!(not(windows)),
        }
    }
}

pub(crate) struct Edge {
    pub line: Color,
    pub flush: Sides,
    /// It has a line all around, also at the edge of the window.
    pub marked: bool,
}

/// The line around a card.
pub(crate) fn line(ui: &Ui<'_>) -> Color {
    line_on(ui.theme().background, ui.theme())
}

fn line_on(page: Color, theme: cpui::Theme) -> Color {
    page.mix(theme.foreground, if theme.is_dark() { 0.1 } else { 0.09 })
}

/// A card on the chrome, as large as its place. Like the panel it draws its edge after what it
/// holds. Returns where it is.
pub(crate) fn card(ui: &mut Ui<'_>, edge: Edge, draw: impl FnOnce(&mut Ui<'_>)) -> cpui::Rect {
    let (hair, page) = (hairline(ui), ui.theme().background);
    let Edge {
        line,
        flush,
        marked,
    } = edge;
    let side = |flush: bool| if flush { 0. } else { hair };
    let card = ui.column().fill().gap(0).overflow_hidden().bg(page);
    let (_, place) = card.children_with_response(|ui| {
        let content = ui.column().fill().gap(0).pl(hair).pt(side(flush.top));
        let content = content.pr(side(flush.right)).pb(side(flush.bottom));
        content.children(draw);
        let left = ui.column().absolute().left(0).top(RADIUS).bottom(RADIUS);
        left.w(hair).bg(line).children(|_| {});
        let end = if flush.right { 0. } else { RADIUS };
        if !flush.right || marked {
            let right = ui.column().absolute().right(0).top(end).bottom(end);
            right.w(hair).bg(line).children(|_| {});
        }
        if !flush.top || marked {
            let top = ui.column().absolute().top(0).left(RADIUS).right(end);
            top.h(hair).bg(line).children(|_| {});
        }
        if !flush.bottom || marked {
            let bottom = ui.column().absolute().bottom(0).left(RADIUS).right(end);
            bottom.h(hair).bg(line).children(|_| {});
        }
        let chrome = chrome();
        for (right, below) in [(false, false), (false, true), (true, false), (true, true)] {
            if !right || !flush.right {
                corner(ui, (right, below), (0., hair), (chrome, line));
            }
        }
    });
    place.rect()
}

/// A length as a whole number of pixels.
pub(crate) fn whole(ui: &Ui<'_>, length: f32) -> f32 {
    let scale = ui.scale_factor();
    (length * scale).round() / scale
}

/// The room around the panel now. A narrow window needs most of it for the content.
///
/// It and the hairline are whole numbers of pixels. The messages then start on a pixel too, and
/// scroll without drawing the column at their edge again.
fn margin(ui: &Ui<'_>) -> f32 {
    let margin = if ui.window_maximized() {
        0.
    } else if ui.window_size().0 < 640. {
        MARGIN * 0.5
    } else {
        MARGIN
    };
    let scale = ui.scale_factor();
    (margin * scale).round() / scale
}

pub(crate) fn hairline(ui: &Ui<'_>) -> f32 {
    let scale = ui.scale_factor();
    scale.round().max(1.) / scale
}

/// Between the edges of the window and what the panel holds: the room around it and its hairline.
pub(crate) fn inset(ui: &Ui<'_>) -> f32 {
    let margin = margin(ui);
    if margin > 0. {
        margin + hairline(ui)
    } else {
        0.
    }
}

/// The height inside the panel.
pub(crate) fn height(ui: &Ui<'_>) -> f32 {
    (ui.window_size().1 - 2. * inset(ui)).max(0.)
}

/// The height of the tray for cards.
pub(crate) fn tray_height(ui: &Ui<'_>) -> f32 {
    (ui.window_size().1 - 2. * margin(ui)).max(0.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_corners_leave_visible_card_content_clickable() {
        struct Page(bool);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let edge = Edge {
                    line: line(ui),
                    flush: Sides::of(ui, false, true, true),
                    marked: false,
                };
                card(ui, edge, |ui| {
                    ui.column().fill().p(8).children(|ui| {
                        self.0 |= ui
                            .canvas(cpui::Sizing::FILL, cpui::Sizing::FILL)
                            .paint(|_| {})
                            .clicked();
                    });
                });
            }
        }
        let mut d = crate::test_driver::Driver::with_size(Page(false), 400., 300.);
        // Inside the terminal's padding box and the clear part of the bottom-left corner.
        d.click_at((11., 289.));
        assert!(d.app.0);
    }
}
