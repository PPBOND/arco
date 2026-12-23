//! The two marks for something under way: a star while an agent works, and a turning arc while Arco
//! waits for data. A conversation that runs has one mark that moves in the sidebar and one beside
//! its composer. Everything else about it stays still.
//!
//! Each mark redraws a few times a second. CPUI's own spinner asks for every frame of the display,
//! which rebuilds the whole window up to 165 times a second.
use crate::assets;
use cpui::{
    Color, ColorStop, FillRule, GradientShape, LineCap, Path, Rect, StrokeStyle, Ui,
    accesskit::Role,
};
use std::{
    f32::consts::{PI, TAU},
    time::Duration,
};

/// How long the star's loop takes, and how much of it is its turn. It rests after that.
const LOOP: u64 = 1920;
const TURN: f32 = 0.45;
/// The time between two frames of the turn, and of the rest.
const STEPS: (u64, u64) = (32, 96);
/// A full turn of the arc, and the time between two frames of it.
const ARC: (u64, u64) = (960, 32);

/// What an agent at work is drawn in.
pub(crate) fn ink(ui: &Ui<'_>) -> Color {
    let theme = ui.theme();
    theme
        .accent
        .mix(theme.foreground, if theme.is_dark() { 0.36 } else { 0.08 })
}

/// Where a loop is, from 0 to 1. Marks that show together share the clock, so one frame moves them
/// all.
fn beat(ui: &mut Ui<'_>, length: u64, step: impl Fn(f32) -> u64) -> f32 {
    let now = ui.elapsed().as_millis() as u64 % length;
    let step = step(now as f32 / length as f32);
    ui.request_repaint_after(Duration::from_millis(step - now % step));
    (now - now % step) as f32 / length as f32
}

fn ease(at: f32) -> f32 {
    let at = at.clamp(0., 1.);
    at * at * (3. - 2. * at)
}

/// An agent works: the star turns a quarter, then rests while the small one beside it twinkles.
pub(crate) fn working(ui: &mut Ui<'_>, size: f32) {
    let at = beat(ui, LOOP, |at| if at < TURN { STEPS.0 } else { STEPS.1 });
    draw(ui, size, at, Role::ProgressIndicator);
}

/// The same star at rest, where another mark already moves for it or for what waits on it.
pub(crate) fn still(ui: &mut Ui<'_>, size: f32) {
    draw(ui, size, 1., Role::Image);
}

fn draw(ui: &mut Ui<'_>, size: f32, at: f32, role: Role) {
    let theme = ui.theme();
    let base = if theme.is_dark() {
        ink(ui)
    } else {
        theme.accent.mix(Color::hex(0xffffff), 0.12)
    };
    // Violet to cyan around a blue accent. Another accent keeps to its own neighbors.
    let (warm, cool) = (turned(base, 32.), turned(base, -34.));
    ui.canvas(size, size)
        .pointer_events_none()
        .aria_role(role)
        .aria_label(assets::t("status.running"))
        .paint(|p| {
            let turn = ease(at / TURN);
            let r = size * 0.45 * (1. - 0.2 * (turn * PI).sin());
            let shape = star((size * 0.45, size * 0.55), r, turn * TAU / 4.);
            p.fill_path_gradient(
                &shape,
                FillRule::NonZero,
                GradientShape::Linear(45.),
                &[
                    ColorStop::new(warm, 0.1),
                    ColorStop::new(base, 0.6),
                    ColorStop::new(cool, 0.95),
                ],
                Rect::new(0., 0., size, size),
            );
            // It goes out before the large star turns again.
            let glow = ((at - TURN * 0.6) / (1. - TURN * 0.6)).clamp(0., 1.);
            let glow = (glow * PI).sin();
            if glow > 0.05 {
                let small = star((size * 0.84, size * 0.17), size * 0.18 * glow, 0.);
                p.fill_path(&small, FillRule::NonZero, cool.alpha(glow));
            }
        });
}

/// Four points around `center`, `r` away, with sides that curve in between them.
fn star(center: (f32, f32), r: f32, turn: f32) -> Path {
    let at = |eighth: usize, r: f32| {
        let (sin, cos) = (turn + eighth as f32 * TAU / 8.).sin_cos();
        (center.0 + cos * r, center.1 + sin * r)
    };
    let mut path = Path::new();
    let start = at(0, r);
    path.move_to(start.0, start.1);
    for side in 0..4 {
        let (waist, tip) = (at(2 * side + 1, r * 0.2), at(2 * side + 2, r));
        path.quad_to(waist.0, waist.1, tip.0, tip.1);
    }
    path.close();
    path
}

/// `color` with its hue moved by `degrees`. A gray stays as it is.
fn turned(color: Color, degrees: f32) -> Color {
    let (high, low) = (
        color.r.max(color.g).max(color.b),
        color.r.min(color.g).min(color.b),
    );
    let range = high - low;
    if range < 0.02 {
        return color;
    }
    let sixth = if high == color.r {
        (color.g - color.b) / range
    } else if high == color.g {
        (color.b - color.r) / range + 2.
    } else {
        (color.r - color.g) / range + 4.
    } + degrees / 60.;
    let channel = |offset: f32| {
        let k = (offset + sixth).rem_euclid(6.);
        high - range * k.min(4. - k).clamp(0., 1.)
    };
    Color {
        r: channel(5.),
        g: channel(3.),
        b: channel(1.),
        ..color
    }
}

/// Arco waits for data. A screen reader hears `label`.
pub(crate) fn loading_as(ui: &mut Ui<'_>, size: f32, label: &str) {
    let from = (beat(ui, ARC.0, |_| ARC.1) - 0.25) * TAU;
    let ink = ui.theme().muted_foreground;
    let width = (size * 0.115).max(1.4);
    let (center, radius) = (size / 2., (size - width) / 2. - 0.25);
    ui.canvas(size, size)
        .pointer_events_none()
        .aria_role(Role::ProgressIndicator)
        .aria_label(label)
        .paint(|p| {
            p.circle((center, center), radius, width, ink.alpha(0.2));
            let mut arc = Path::new();
            arc.arc((center, center), radius, from, from + TAU * 0.27);
            p.stroke_path(&arc, StrokeStyle::new(width).cap(LineCap::Round), ink);
        });
}

pub(crate) fn loading(ui: &mut Ui<'_>, size: f32) {
    loading_as(ui, size, assets::t("common.loading"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hue_turns_both_ways_and_a_gray_stays() {
        let near = |color: Color, hex: u32| {
            let other = Color::hex(hex);
            for (a, b) in [(color.r, other.r), (color.g, other.g), (color.b, other.b)] {
                assert!((a - b).abs() < 0.02, "{color:?} {other:?}");
            }
        };
        near(turned(Color::hex(0xff0000), 120.), 0x00ff00);
        near(turned(Color::hex(0xff0000), -120.), 0x0000ff);
        near(turned(Color::hex(0x2f6bff), 360.), 0x2f6bff);
        near(turned(Color::hex(0x2f6bff), 32.), 0x622fff);
        near(turned(Color::hex(0x808080), 90.), 0x808080);
    }

    #[test]
    fn the_steps_of_a_loop_meet_its_end() {
        for (length, step) in [(LOOP, STEPS.0), (LOOP, STEPS.1), ARC] {
            assert_eq!(length % step, 0);
        }
    }
}
