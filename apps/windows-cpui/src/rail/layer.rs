//! Cache the stationary marks, not the slider. The live canvas above the
//! image continues to own focus, keyboard navigation, dragging and previews.
use super::{MARGIN, Rail, WIDTH};
use cpui::{Bitmap, Color, Rect, Sizing, Ui};
use std::time::Duration;
use tokio::sync::oneshot;

const MIN_TICKS: usize = 96;
const MAX_PIXELS: u32 = 128 * 1024;
// Only copy the strip with ink. Keep the full 20-point slider for hits.
const SIDE: f32 = 4.;
const BURST: Duration = Duration::from_millis(160);

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Palette {
    pub background: Color,
    track: Color,
    turn: Color,
    warning: Color,
}

impl Palette {
    pub fn tick(self, approval: bool) -> (f32, Color) {
        if approval {
            (1., self.warning)
        } else {
            (3., self.turn)
        }
    }
    pub fn new(ui: &Ui<'_>) -> Self {
        let theme = ui.theme();
        Self {
            background: theme.background,
            track: theme.border,
            turn: theme.muted_foreground.alpha(0.55),
            warning: crate::work_header::token("warningForeground"),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Key {
    rect: Rect,
    scale: f32,
    palette: Palette,
}

impl Key {
    pub fn new(rect: Rect, scale: f32, palette: Palette) -> Self {
        Self {
            rect,
            scale,
            palette,
        }
    }

    fn pixels(self) -> Option<(u32, u32)> {
        let r = self.rect;
        if r.w != WIDTH || r.h < 96. || self.palette.background.a < 1. {
            return None;
        }
        let pixels = |p: f32| (p * self.scale).round();
        let w = (pixels(r.right() - SIDE) - pixels(r.x + SIDE)) as u32;
        let h = (pixels(r.bottom()) - pixels(r.y)) as u32;
        (w > 0 && h > 0 && h <= 4096 && w.checked_mul(h)? <= MAX_PIXELS).then_some((w, h))
    }
}

#[derive(Default)]
pub(super) struct Layer {
    last_wheel: Option<Duration>,
    key: Option<Key>,
    pending: Option<oneshot::Receiver<Option<Bitmap>>>,
    bitmap: Option<Bitmap>,
}

impl Layer {
    pub fn bytes(&self) -> usize {
        // A failed render keeps its key to avoid retrying on every wheel event.
        if self.pending.is_none() && self.bitmap.is_none() {
            return 0;
        }
        self.key
            .and_then(Key::pixels)
            .map_or(0, |(w, h)| (w * h * 4) as usize)
    }

    pub fn matches(&self, key: Key) -> bool {
        self.key == Some(key)
    }

    pub fn prepare(&mut self, key: Key, rail: &Rail, now: Duration) {
        if self.matches(key) || self.pending.is_some() || rail.ticks.len() < MIN_TICKS {
            return;
        }
        let Some(size) = key.pixels() else { return };
        // Do not initialize an offscreen renderer for one isolated notch.
        let previous = self.last_wheel.replace(now);
        if !previous.is_some_and(|last| now > last && now - last <= BURST) {
            return;
        }
        let mut marks = Vec::new();
        rail.each_tick(key.rect.h, |y, approval| marks.push((y, approval)));
        let (tx, rx) = oneshot::channel();
        let work = move || {
            if !tx.is_closed() {
                let _ = tx.send(render(key, marks, size));
            }
        };
        if crate::history_load::try_background(work).is_ok() {
            self.bitmap = None;
            self.key = Some(key);
            self.pending = Some(rx);
        }
    }

    pub fn place(&mut self, ui: &mut Ui<'_>, scale: f32, palette: Palette) -> bool {
        let Some(key) = self.key else { return false };
        if let Some(rx) = &mut self.pending {
            match rx.try_recv() {
                Ok(bitmap) => self.bitmap = bitmap,
                Err(oneshot::error::TryRecvError::Empty) => return false,
                Err(oneshot::error::TryRecvError::Closed) => self.bitmap = None,
            }
            self.pending = None;
        }
        if key.scale != scale || key.palette != palette {
            return false;
        }
        let Some(image) = &self.bitmap else {
            return false;
        };
        // Image intrinsic dimensions are physical pixels. Letting the image
        // grow to that minimum would apply the monitor scale a second time.
        ui.column()
            .absolute()
            .inset_y(0)
            .inset_x(SIDE)
            .overflow_hidden()
            .children(|ui| {
                ui.image(image).size(key.rect.w - 2. * SIDE, key.rect.h);
            });
        true
    }
}

struct Marks {
    key: Key,
    ticks: Vec<(f32, bool)>,
}

impl cpui::App for Marks {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let Key {
            rect,
            scale,
            palette,
        } = self.key;
        let left = ((rect.x + SIDE) * scale).round();
        let top = (rect.y * scale).round();
        let x = |u: f32| ((rect.x + ((WIDTH - 8.) * 0.5 + u * 0.8)) * scale - left) / scale;
        let y = |v: f32| ((rect.y + v) * scale - top) / scale;
        ui.canvas(Sizing::FILL, Sizing::FILL).paint(|p| {
            let top = MARGIN * rect.h;
            let bottom = top + (1. - 2. * MARGIN) * rect.h;
            p.line((x(9.), y(top)), (x(9.), y(bottom)), 1., palette.track);
            for &(at, approval) in &self.ticks {
                let (start, color) = palette.tick(approval);
                p.line((x(start), y(at)), (x(9.), y(at)), 1., color);
            }
        });
    }
}

fn render(key: Key, ticks: Vec<(f32, bool)>, (w, h): (u32, u32)) -> Option<Bitmap> {
    let logical = |n: u32| (n as f32 + 0.01) / key.scale;
    let mut surface = cpui::Offscreen::new(logical(w), logical(h), key.scale).ok()?;
    let theme = cpui::Theme {
        background: key.palette.background,
        ..cpui::Theme::light()
    };
    let mut context = cpui::Context::new(theme);
    context.frame(&mut surface, &mut Marks { key, ticks });
    let frame = surface.snapshot();
    let rgba: Vec<_> = frame
        .pixels
        .iter()
        .flat_map(|pixel| {
            let [b, g, r, a] = pixel.to_le_bytes();
            [r, g, b, a]
        })
        .collect();
    Bitmap::from_rgba(w, h, rgba)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_driver::Driver;
    use cpui::{Context, Offscreen, Theme, accesskit::Role};

    struct Page {
        rail: Rail,
        picked: Option<u64>,
        key: Option<Key>,
    }

    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let (w, h) = ui.window_size();
            let rect = Rect::new(
                w - WIDTH - super::super::END,
                MARGIN_Y,
                WIDTH,
                h - 2. * MARGIN_Y,
            );
            self.key = Some(Key::new(rect, ui.scale_factor(), Palette::new(ui)));
            let background = ui.theme().background;
            ui.column().fill().bg(background).children(|ui| {
                if let Some(id) = self.rail.show(ui, None, false) {
                    self.picked = Some(id);
                }
            });
        }
    }
    use super::super::INSET_Y as MARGIN_Y;

    #[test]
    fn rail_ignores_cancel_and_accepts_a_single_frame_click() {
        let mut rail = Rail::default();
        rail.ticks.extend([(1, false), (2, false)]);
        rail.approvals.extend([0, 0, 0]);
        let mut d = Driver::new(Page {
            rail,
            picked: None,
            key: None,
        });
        let rect = d.app.key.unwrap().rect;
        d.ctx.input.pointer = Some((rect.x + WIDTH / 2., rect.y + 5.));
        (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
        d.frame();
        (d.ctx.input.cancel, d.ctx.input.down) = (true, false);
        d.frame();
        assert_eq!(d.app.picked, None);
        (d.ctx.input.pressed, d.ctx.input.released) = (true, true);
        d.frame();
        assert_eq!(d.app.picked, Some(1));
    }

    #[test]
    fn dense_layer_keeps_slider_hits_and_discards_stale_marks() {
        for (scale, theme) in [
            (1., Theme::dark()),
            (1.25, Theme::light()),
            (1.5, Theme::dark()),
        ] {
            let mut rail = Rail::default();
            for n in 0..800 {
                rail.ticks.push_back((n, n == 100));
                rail.approvals.push_back(i32::from(n > 100));
            }
            rail.approvals.push_back(1);
            let mut d = Driver {
                ctx: Context::new(theme),
                r: Offscreen::new(600., 600., scale).unwrap(),
                app: Page {
                    rail,
                    picked: None,
                    key: None,
                },
            };
            d.frame();
            let original = d.r.snapshot().pixels.clone();
            let key = d.app.key.unwrap();
            let (tx, rx) = oneshot::channel();
            d.app.rail.layer.key = Some(key);
            d.app.rail.layer.pending = Some(rx);
            assert!(d.app.rail.layer.bytes() > 0);
            drop(tx);
            d.frame();
            assert_eq!(d.app.rail.layer.bytes(), 0);
            let mut ticks = Vec::new();
            d.app.rail.each_tick(key.rect.h, |y, a| ticks.push((y, a)));
            let bitmap = render(key, ticks, key.pixels().unwrap()).unwrap();
            d.app.rail.layer = Layer {
                last_wheel: None,
                key: Some(key),
                bitmap: Some(bitmap),
                pending: None,
            };
            d.r.invalidate();
            d.frame();
            assert!(d.r.snapshot().pixels == original, "scale {scale}");
            d.click_node(&d.first(Role::Slider));
            assert_eq!(d.app.picked, Some(400));
            d.key(cpui::Key::Home);
            assert_eq!(d.app.picked, Some(0));
            d.app.rail.dirty = true;
            d.frame();
            assert_eq!(d.app.rail.layer.bytes(), 0);
        }
    }
}
