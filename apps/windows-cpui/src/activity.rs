//! The two marks for something under way: a galaxy that turns while an agent works, and a turning
//! arc while Arco waits for data. A conversation that runs has one mark that moves in the sidebar
//! and one beside its composer. Everything else about it stays still.
//!
//! Each mark redraws a few times a second, because every frame builds the whole window. CPUI's own
//! spinner asks for each frame of the display, up to 165 a second.
use crate::assets;
use cpui::{Bitmap, Color, LineCap, Path, StrokeStyle, Ui, accesskit::Role};
use std::{cell::RefCell, f32::consts::TAU, time::Duration};

/// A full turn of the galaxy, and the time between two frames of it. It turns so slowly that its
/// rim moves about one pixel from frame to frame.
const GALAXY: (u64, u64) = (4800, 64);
/// The same for the arc.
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
fn beat(ui: &mut Ui<'_>, (length, step): (u64, u64)) -> f32 {
    let now = ui.elapsed().as_millis() as u64 % length;
    ui.request_repaint_after(Duration::from_millis(step - now % step));
    (now - now % step) as f32 / length as f32
}

/// How much larger than its slot the galaxy is. It reaches past the slot on all sides, so that what
/// stands beside it keeps the place it has beside an icon.
const REACH: f32 = 1.5;

/// An agent works: the galaxy turns, in a slot of `size`.
pub(crate) fn working(ui: &mut Ui<'_>, size: f32) {
    let at = beat(ui, GALAXY);
    let frame = (at * FRAMES as f32).round() as usize % FRAMES;
    galaxy(ui, size, frame, Role::ProgressIndicator);
}

/// The same galaxy at rest, where another mark already moves for it or for what waits on it.
pub(crate) fn still(ui: &mut Ui<'_>, size: f32) {
    galaxy(ui, size, 0, Role::Image);
}

fn galaxy(ui: &mut Ui<'_>, slot: f32, frame: usize, role: Role) {
    // As wide as a whole number of pixels, so that it is copied to the window as it is.
    let scale = ui.scale_factor();
    let side = (slot * REACH * scale).round().max(1.);
    let kind = (side as usize, ui.theme().is_dark());
    let picture = TURNED.with_borrow_mut(|turned| turned.frame(kind, frame));
    let size = side / scale;
    let over = (slot - size) * 0.5;
    ui.row().size(slot, slot).children(|ui| {
        let place = ui.column().absolute().left(over).top(over);
        place.children(|ui| {
            let picture = ui.image(&picture).size(size, size);
            picture.alt(assets::t("status.running")).aria_role(role);
        });
    });
}

const FRAMES: usize = (GALAXY.0 / GALAXY.1) as usize;

thread_local! {
    static TURNED: RefCell<Turned> = RefCell::default();
    static ARC_PATH: RefCell<Path> = const { RefCell::new(Path::new()) };
}

/// A width in pixels, and whether it is for a dark page.
type Kind = (usize, bool);

/// The galaxy turned and scaled ahead of time. Each frame is made when it first shows, in about a
/// tenth of a millisecond, and only copied from then on.
///
/// There are two pictures without a sky of their own, so that the page is their sky: pigment for a
/// light page and light for a dark one.
#[derive(Default)]
struct Turned {
    sources: [Option<Bitmap>; 2],
    /// The sidebar's kind, the conversation's and those of the last zoom, most recent first.
    kinds: Vec<(Kind, Vec<Option<Bitmap>>)>,
}

impl Turned {
    fn frame(&mut self, kind: Kind, frame: usize) -> Bitmap {
        let (side, dark) = kind;
        let source = self.sources[usize::from(dark)].get_or_insert_with(|| {
            let picture: &[u8] = if dark {
                include_bytes!("../assets/galaxy-dark.png")
            } else {
                include_bytes!("../assets/galaxy-light.png")
            };
            Bitmap::from_png(picture).expect("bundled picture")
        });
        if let Some(at) = self.kinds.iter().position(|(known, _)| *known == kind) {
            self.kinds[..=at].rotate_right(1);
        } else {
            if self.kinds.len() == 4 {
                self.kinds.pop();
            }
            self.kinds.insert(0, (kind, vec![None; FRAMES]));
        }
        self.kinds[0].1[frame]
            .get_or_insert_with(|| turn(source, side, frame as f32 / FRAMES as f32))
            .clone()
    }
}

/// `source`, a square, turned clockwise by a share of a full turn and `side` pixels wide.
fn turn(source: &Bitmap, side: usize, share: f32) -> Bitmap {
    // Each pixel is the mean of a grid of samples, weighted by how much each of them covers.
    const GRID: usize = 4;
    let (width, pixels) = (source.size().0 as usize, source.rgba());
    let (sin, cos) = (share * TAU).sin_cos();
    let step = width as f32 / side as f32;
    let middle = width as f32 / 2.;
    let mut out = Vec::with_capacity(side * side * 4);
    for y in 0..side {
        for x in 0..side {
            let mut sum = [0_u32; 4];
            for sample in 0..GRID * GRID {
                let offset = |at: usize| (at as f32 + 0.5) / GRID as f32;
                let dx = (x as f32 + offset(sample % GRID)) * step - middle;
                let dy = (y as f32 + offset(sample / GRID)) * step - middle;
                let (u, v) = (dx * cos + dy * sin + middle, dy * cos - dx * sin + middle);
                if u < 0. || v < 0. || u >= width as f32 || v >= width as f32 {
                    continue;
                }
                let at = (v as usize * width + u as usize) * 4;
                let alpha = u32::from(pixels[at + 3]);
                for channel in 0..3 {
                    sum[channel] += u32::from(pixels[at + channel]) * alpha;
                }
                sum[3] += alpha;
            }
            let covered = sum[3].max(1);
            out.extend([sum[0], sum[1], sum[2]].map(|part| (part / covered) as u8));
            out.push((sum[3] / (GRID * GRID) as u32) as u8);
        }
    }
    Bitmap::from_rgba(side as u32, side as u32, out).expect("a full picture")
}

/// Arco waits for data. A screen reader hears `label`.
pub(crate) fn loading_as(ui: &mut Ui<'_>, size: f32, label: &str) {
    let from = (beat(ui, ARC) - 0.25) * TAU;
    let ink = ui.theme().muted_foreground;
    let width = (size * 0.115).max(1.4);
    let (center, radius) = (size / 2., (size - width) / 2. - 0.25);
    ui.canvas(size, size)
        .pointer_events_none()
        .aria_role(Role::ProgressIndicator)
        .aria_label(label)
        .paint(|p| {
            p.circle((center, center), radius, width, ink.alpha(0.2));
            // CPUI copies the path on stroke, so the next mark can reuse both buffers.
            ARC_PATH.with_borrow_mut(|arc| {
                arc.clear();
                arc.arc((center, center), radius, from, from + TAU * 0.27);
                p.stroke_path(arc, StrokeStyle::new(width).cap(LineCap::Round), ink);
            });
        });
}

pub(crate) fn loading(ui: &mut Ui<'_>, size: f32) {
    loading_as(ui, size, assets::t("common.loading"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_steps_of_a_loop_meet_its_end() {
        for (length, step) in [GALAXY, ARC] {
            assert_eq!(length % step, 0);
        }
    }

    #[test]
    fn a_quarter_turn_moves_what_is_on_top_to_the_right() {
        // One red corner of four, on a clear ground.
        let mut pixels = vec![0; 8 * 8 * 4];
        for (x, y) in (0..4).flat_map(|y| (0..4).map(move |x| (x, y))) {
            pixels[(y * 8 + x) * 4..][..4].copy_from_slice(&[255, 0, 0, 255]);
        }
        let source = Bitmap::from_rgba(8, 8, pixels).unwrap();
        let corners = |share: f32| {
            let turned = turn(&source, 4, share);
            let at = |x: usize, y: usize| turned.rgba()[(y * 4 + x) * 4 + 3];
            [at(0, 0), at(3, 0), at(3, 3), at(0, 3)]
        };
        assert_eq!(corners(0.), [255, 0, 0, 0]);
        assert_eq!(corners(0.25), [0, 255, 0, 0]);
        assert_eq!(corners(0.5), [0, 0, 255, 0]);
    }

    #[test]
    fn a_frame_is_made_once_and_old_sizes_make_room() {
        let mut turned = Turned::default();
        let first = turned.frame((20, false), 3);
        assert_eq!(first.size(), (20, 20));
        assert!(std::ptr::eq(
            first.rgba(),
            turned.frame((20, false), 3).rgba()
        ));
        assert_ne!(first.rgba(), turned.frame((20, true), 3).rgba());
        for side in 21..25 {
            turned.frame((side, false), 0);
        }
        assert_eq!(turned.kinds.len(), 4);
        assert!(turned.kinds.iter().all(|((side, _), _)| *side != 20));
    }

    #[test]
    fn returning_to_the_previous_zoom_reuses_both_marks() {
        let mut turned = Turned::default();
        let mut marks = |sides: [usize; 2]| sides.map(|side| turned.frame((side, false), 3));
        // Sidebar and composer at 110%, 105%, 110%, 115%, then back to 110%.
        let first = marks([23, 26]);
        marks([22, 25]);
        marks([23, 26]);
        marks([24, 28]);
        for (before, after) in first.iter().zip(marks([23, 26])) {
            assert!(std::ptr::eq(before.rgba(), after.rgba()));
        }
    }

    #[test]
    fn loading_arcs_do_not_keep_the_previous_size_or_angle() {
        struct Spinner(f32);
        impl cpui::App for Spinner {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                loading_as(ui, self.0, "Loading");
            }
        }
        let mut d = crate::test_driver::Driver::with_size(Spinner(20.), 24., 24.);
        let start = std::time::Instant::now();
        let mut draw = |size, ms| {
            d.app.0 = size;
            d.ctx.input.time = Some(start + Duration::from_millis(ms));
            d.frame();
            d.r.snapshot().pixels.clone()
        };
        let first = draw(20., 0);
        assert_ne!(first, draw(12., ARC.0 / 2));
        assert_eq!(first, draw(20., ARC.0));
    }
}
