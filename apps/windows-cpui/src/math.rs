use cpui::{Bitmap, Color};
use std::{collections::HashMap, sync::Arc};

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
    /// Resolve the logical em once. CPUI's pixel scale already includes window zoom.
    pub(crate) fn metrics(ui: &cpui::Ui<'_>, size: f32) -> (f32, f32) {
        (ui.theme().text_size(size) * 1.21, ui.scale_factor())
    }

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
        let bytes = value.as_ref().map_or(0, |r| r.bitmap.rgba().len());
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
        // The PNG renderer pads each empty axis to one pixel before allocating.
        if u64::from(w.max(1)) * u64::from(h.max(1)) > 1024 * 1024 {
            return None;
        }
        let baseline = (&layout.height * &factor).ceil_to_u32().ok()? as f32 / (dpi as f32 / 96.);
        let mut bitmap =
            Bitmap::from_png(&latex_rust::render_png(&layout, font, &options).ok()?).ok()?;
        let (w, h) = bitmap.size();
        // LaTeX takes only RGB. CPUI stores straight alpha, including edge coverage.
        if rgba[3] != 255 {
            let mut pixels = Arc::<[u8]>::from(bitmap.rgba());
            for pixel in Arc::make_mut(&mut pixels).chunks_exact_mut(4) {
                pixel[3] = ((u16::from(pixel[3]) * u16::from(rgba[3]) + 127) / 255) as u8;
            }
            bitmap = Bitmap::from_rgba(w, h, pixels)?;
        }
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

    #[cfg(windows)]
    #[test]
    fn display_math_uses_system_text_size_and_applies_zoom_once() {
        struct Page(Math, Vec<crate::Block>);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                for block in &self.1 {
                    crate::paint_block(ui, block, &mut self.0, &mut Default::default(), "");
                }
            }
        }
        let mut blocks = crate::document::markdown("Inline $y$\n\n| Value |\n| --- |\n| $z$ |");
        blocks.push(crate::Block::Formula("x".into()));
        let mut d = crate::test_driver::Driver::new(Page(Math::default(), blocks));
        d.ctx.set_system_text_scale(1.5);
        d.ctx.set_zoom(1.5);
        d.app.0 = Math::default();
        d.frame();
        let body = crate::assets::chat_style().0;
        for (source, size) in [("x", body), ("y", body), ("z", body * 0.9)] {
            let em = d.ctx.theme().text_size(size) * 1.21;
            let styles = &d.app.0.cache[source];
            // Table measurement and painting should also share one raster.
            assert_eq!(styles.len(), 1, "{source}");
            let (&(size, dpi, _, display), entry) = styles.iter().next().unwrap();
            assert_eq!(
                (size, dpi, display),
                (em.to_bits(), 144, source == "x"),
                "{source}"
            );
            assert!(entry.raster.is_some());
        }
    }

    #[test]
    fn zero_height_spacing_still_obeys_the_raster_pixel_limit() {
        let mut math = Math::default();
        let ink = Color::hex(0);
        assert!(math.get(r"\hspace{50000em}", 16., 1., ink, true).is_none());
        assert_eq!(math.bytes, 0);
        let small = math.get(r"\hspace{1em}", 16., 1., ink, true).unwrap();
        assert_eq!(small.bitmap.size(), (24, 1));
        assert_eq!(math.bytes, 24 * 4);
    }

    #[test]
    fn formula_opacity_preserves_glyph_coverage_across_cache_hits() {
        let mut math = Math::default();
        let ink = Color::hex(0x123456);
        let opaque = math.get("x", 16., 1., ink, false).unwrap();
        let muted = math.get("x", 16., 1., ink.alpha(0.5), false).unwrap();
        let again = math.get("x", 16., 1., ink, false).unwrap();
        assert_eq!(opaque.bitmap, again.bitmap);
        assert_ne!(opaque.bitmap, muted.bitmap);
        let original = opaque.bitmap.rgba().chunks_exact(4);
        for (a, b) in original.zip(muted.bitmap.rgba().chunks_exact(4)) {
            assert_eq!(&a[..3], &b[..3]);
            assert_eq!(b[3], a[3].div_ceil(2));
        }
    }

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
