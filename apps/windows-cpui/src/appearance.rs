#[cfg(any(windows, test))]
use crate::assets;
use cpui::{Bitmap, Place, Ui};
use serde_json::Value;
use std::sync::OnceLock;

const TILE: u32 = 160;
const NOISE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="160"><filter id="n"><feTurbulence type="fractalNoise" baseFrequency="0.85" numOctaves="3" stitchTiles="stitch"/><feColorMatrix values="1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 0 0 0 0 1"/></filter><rect width="100%" height="100%" filter="url(#n)"/></svg>"#;

#[cfg(any(windows, test))]
pub(crate) fn ssh_background(prefs: &Value) -> u32 {
    if let Some(digits) = prefs["sshBackground"]
        .as_str()
        .and_then(|value| value.strip_prefix('#'))
        && digits.len() == 6
        && digits.bytes().all(|digit| digit.is_ascii_hexdigit())
        && let Ok(color) = u32::from_str_radix(digits, 16)
    {
        return color;
    }
    let color = assets::color(&assets::current_palette()["background"]);
    ((color.r * 255.).round() as u32) << 16
        | ((color.g * 255.).round() as u32) << 8
        | (color.b * 255.).round() as u32
}

fn noise_pixels() -> Vec<u8> {
    let tree = resvg::usvg::Tree::from_str(NOISE, &resvg::usvg::Options::default())
        .expect("bundled paper grain SVG");
    let mut pixels = resvg::tiny_skia::Pixmap::new(TILE, TILE).expect("paper grain tile size");
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::identity(),
        &mut pixels.as_mut(),
    );
    pixels.take()
}

fn grain_pixels(noise: &[u8], dark: bool) -> Vec<u8> {
    noise
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|pixel| {
            let value = f32::from(pixel[0]) / 255.;
            let (shade, alpha) = if !dark {
                (0, 0.028 * (1. - value))
            } else {
                // SrcOver reproduces soft-light at the dark paper reference shade. Unlike
                // multiply, exact soft-light on arbitrary content needs a backdrop blend mode.
                let paper = 0.1;
                let soft_light = if value <= 0.5 {
                    paper - (1. - 2. * value) * paper * (1. - paper)
                } else {
                    let lifted = ((16. * paper - 12.) * paper + 4.) * paper;
                    paper + (2. * value - 1.) * (lifted - paper)
                };
                let change = 0.035 * (soft_light - paper);
                if change >= 0. {
                    (255, change / (1. - paper))
                } else {
                    (0, -change / paper)
                }
            };
            [shade, shade, shade, (alpha * 255.).round() as u8]
        })
        .collect()
}

fn grain(dark: bool) -> &'static Bitmap {
    static TILES: OnceLock<[Bitmap; 2]> = OnceLock::new();
    &TILES.get_or_init(|| {
        let noise = noise_pixels();
        [false, true].map(|dark| {
            Bitmap::from_rgba(TILE, TILE, grain_pixels(&noise, dark)).expect("paper grain pixels")
        })
    })[usize::from(dark)]
}

pub(crate) fn paint_grain(ui: &mut Ui<'_>, prefs: &Value) {
    if prefs["paperGrain"] != true {
        return;
    }
    let tile = grain(ui.theme().is_dark());
    let (width, height) = ui.window_size();
    let columns = (width / TILE as f32).ceil() as u32;
    let rows = (height / TILE as f32).ceil() as u32;
    ui.global_key("paper-grain", |ui| {
        ui.passive_overlay(Place::Fill)
            .gap(0)
            .clip_children()
            .children(|ui| {
                for _ in 0..rows {
                    ui.row().gap(0).children(|ui| {
                        for _ in 0..columns {
                            ui.image(tile);
                        }
                    });
                }
            });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use cpui::{App, Color, accesskit::Role};
    use serde_json::json;

    #[test]
    fn ssh_color_uses_only_opaque_hex_and_restores_the_palette_after_reset() {
        let prefs = json!({"theme":"light","themeId":"default"});
        assets::set_current(&prefs, false);
        let background = ssh_background(&prefs);
        assert_eq!(
            ssh_background(&json!({"sshBackground":"#12AbCf"})),
            0x12abcf
        );
        for invalid in [
            Value::Null,
            json!("#abc"),
            json!("#+12345"),
            json!("#12345678"),
        ] {
            assert_eq!(
                ssh_background(&json!({"sshBackground":invalid})),
                background
            );
        }
    }

    #[test]
    fn cached_grain_uses_the_original_repeat_size_and_faint_opacity() {
        let noise = noise_pixels();
        assert_eq!(noise.len(), (TILE * TILE * 4) as usize);
        for dark in [false, true] {
            let pixels = grain_pixels(&noise, dark);
            let mut opacity = std::collections::BTreeSet::new();
            for pixel in pixels.as_chunks::<4>().0 {
                assert!(pixel[3] <= if dark { 9 } else { 8 });
                assert!(pixel[..3] == [0, 0, 0] || pixel[..3] == [255, 255, 255]);
                opacity.insert(pixel[3]);
            }
            assert!(opacity.len() > 1);
            assert_eq!(grain(dark).size(), (160, 160));
            assert!(std::ptr::eq(grain(dark), grain(dark)));
        }
    }

    #[cfg(windows)]
    #[test]
    fn grain_changes_the_rendered_background_without_claiming_input_or_repainting_at_idle() {
        struct Page {
            prefs: Value,
            clicks: usize,
        }
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                ui.column().fill().bg(Color::hex(0xfaf7f0)).children(|ui| {
                    if ui.button("Base button").clicked() {
                        self.clicks += 1;
                    }
                });
                paint_grain(ui, &self.prefs);
            }
        }
        let mut driver = crate::test_driver::Driver::new(Page {
            prefs: json!({}),
            clicks: 0,
        });
        driver.frame();
        let plain = driver.r.snapshot().pixels.clone();
        driver.app.prefs["paperGrain"] = json!(true);
        driver.frame();
        driver.frame();
        assert_ne!(driver.r.snapshot().pixels, plain);
        driver.click(Role::Button, "Base button");
        assert_eq!(driver.app.clicks, 1);
        assert!(!driver.frame().repaint);
        driver.app.prefs["paperGrain"] = json!(false);
        driver.frame();
        driver.click(Role::Button, "Base button");
        assert_eq!(driver.app.clicks, 2);
    }
}
