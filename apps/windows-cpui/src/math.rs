use cpui::{Bitmap, Color};
use std::collections::HashMap;

#[derive(Clone)]
pub struct Raster {
    pub bitmap: Bitmap,
    pub width: f32,
    pub height: f32,
    pub baseline: f32,
}
type Style = (u32, u32, [u8; 4], bool);
const ENTRIES: usize = 128;
const BYTES: usize = 8 * 1024 * 1024;
struct Entry {
    raster: Option<Raster>,
    bytes: usize,
    used: u64,
}
#[derive(Default)]
pub struct Math {
    font: Option<latex_rust::MathFont>,
    cache: HashMap<String, HashMap<Style, Entry>>,
    count: usize,
    bytes: usize,
    clock: u64,
}
impl Math {
    /// Drops the formula drawn longest ago, so a new one does not cost the others on screen.
    fn evict(&mut self) {
        let oldest = self
            .cache
            .iter()
            .flat_map(|(src, styles)| {
                styles
                    .iter()
                    .map(move |(style, entry)| (entry.used, src, *style))
            })
            .min_by_key(|(used, ..)| *used)
            .map(|(_, src, style)| (src.clone(), style));
        let Some((src, style)) = oldest else {
            (self.count, self.bytes) = (0, 0);
            return;
        };
        if let Some(styles) = self.cache.get_mut(&src) {
            if let Some(entry) = styles.remove(&style) {
                self.count -= 1;
                self.bytes -= entry.bytes;
            }
            if styles.is_empty() {
                self.cache.remove(&src);
            }
        }
    }
    pub fn get(
        &mut self,
        src: &str,
        size: f32,
        scale: f32,
        color: Color,
        display: bool,
    ) -> Option<Raster> {
        if src.len() > 4096 {
            return None;
        }
        let rgba =
            [color.r, color.g, color.b, color.a].map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
        let dpi = (96. * scale).max(144.).round() as u32;
        let style = (size.to_bits(), dpi, rgba, display);
        self.clock += 1;
        let clock = self.clock;
        if let Some(entry) = self
            .cache
            .get_mut(src)
            .and_then(|styles| styles.get_mut(&style))
        {
            entry.used = clock;
            return entry.raster.clone();
        }
        let value = self.rasterize(src, size, dpi, rgba, display);
        let bytes = value.as_ref().map_or(0, |r| {
            let (w, h) = r.bitmap.size();
            w as usize * h as usize * 4
        });
        while self.count > 0 && (self.count >= ENTRIES || self.bytes + bytes > BYTES) {
            self.evict();
        }
        self.cache.entry(src.to_owned()).or_default().insert(
            style,
            Entry {
                raster: value.clone(),
                bytes,
                used: clock,
            },
        );
        self.count += 1;
        self.bytes += bytes;
        value
    }

    fn rasterize(
        &mut self,
        src: &str,
        size: f32,
        dpi: u32,
        rgba: [u8; 4],
        display: bool,
    ) -> Option<Raster> {
        if !size.is_finite() || !(8.0..=64.0).contains(&size) {
            return None;
        }
        if self.font.is_none() {
            self.font = latex_rust::MathFont::stix_two_math().ok();
        }
        let font = self.font.as_ref()?;
        let options = latex_rust::PngOptions {
            display,
            color: latex_rust::Color::rgb(rgba[0], rgba[1], rgba[2]),
            font_size_pt: latex_rust::Dim::from_i64((size * 750.).round() as i64)
                / latex_rust::Dim::from_i64(1000),
            dpi: latex_rust::Dim::from_i64(i64::from(dpi)),
            ..Default::default()
        };
        let ast = latex_rust::parse(src).ok()?;
        let layout = latex_rust::layout_with_em_size_pt(
            &ast,
            font,
            if display {
                latex_rust::MathStyle::Display
            } else {
                latex_rust::MathStyle::Text
            },
            &options.font_size_pt,
        )
        .ok()?;
        let factor = &options.font_size_pt * &options.dpi / latex_rust::Dim::from_i64(72);
        let w = (&layout.width * &factor).ceil_to_u32().ok()?;
        let h = ((&layout.height + &layout.depth) * &factor)
            .ceil_to_u32()
            .ok()?;
        if u64::from(w) * u64::from(h) > 1024 * 1024 {
            return None;
        }
        let baseline = (&layout.height * &factor).ceil_to_u32().ok()? as f32 / (dpi as f32 / 96.);
        let bitmap =
            Bitmap::from_png(&latex_rust::render_png(&layout, font, &options).ok()?).ok()?;
        let (w, h) = bitmap.size();
        Some(Raster {
            bitmap,
            width: w as f32 / (dpi as f32 / 96.),
            height: h as f32 / (dpi as f32 / 96.),
            baseline,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_new_formula_evicts_only_the_one_drawn_longest_ago() {
        let mut math = Math::default();
        let ink = Color::hex(0);
        for at in 0..ENTRIES {
            math.get(&format!("x_{at}"), 100., 1., ink, false);
        }
        math.get("x_0", 100., 1., ink, false);
        math.get("new", 100., 1., ink, false);
        assert_eq!(math.count, ENTRIES);
        assert!(math.cache.contains_key("x_0"));
        assert!(!math.cache.contains_key("x_1"));
        assert!(math.cache.contains_key("new"));
    }
}
