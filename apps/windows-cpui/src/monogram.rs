use crate::assets;
use cpui::{Font, FontKind, FontWeight, Rect, Ui};
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

fn cjk(text: &str) -> bool {
    text.chars().next().is_some_and(|c|matches!(c as u32,0x1100..=0x11ff|0x2e80..=0x9fff|0xac00..=0xd7ff|0xf900..=0xfaff|0x20000..=0x323af))
}
pub fn text(name: &str) -> String {
    let name: String = name.nfkc().collect();
    let words: Vec<_> = name
        .trim()
        .split(|c: char| !c.is_alphanumeric() && !unicode_normalization::char::is_combining_mark(c))
        .filter(|s| !s.is_empty())
        .collect();
    let Some(word) = words.first() else {
        return "PR".into();
    };
    let glyphs: Vec<_> = word.graphemes(true).collect();
    let first = glyphs[0];
    if cjk(first) {
        return first.into();
    }
    if words.len() == 1 && glyphs.len() == 1 {
        return first.to_uppercase();
    }
    let second = glyphs
        .iter()
        .skip(1)
        .find(|s| s.chars().any(char::is_numeric))
        .copied()
        .or_else(|| {
            if words.len() > 1 {
                words.last().and_then(|s| s.graphemes(true).next())
            } else {
                glyphs.last().copied()
            }
        })
        .unwrap_or(first);
    format!("{first}{second}")
        .to_uppercase()
        .graphemes(true)
        .take(2)
        .collect()
}
/// The glyphs and palette slot of a project's monogram, kept by lists that draw many of them.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    text: String,
    index: usize,
}
pub fn mark(name: &str) -> Mark {
    let seed = name.nfkc().collect::<String>().trim().to_lowercase();
    let seed = if seed.is_empty() { "project" } else { &seed };
    let index = seed
        .chars()
        .fold(0, |index, c| (index * 31 + c as usize) % 16);
    Mark {
        text: text(name),
        index,
    }
}
pub fn show(ui: &mut Ui<'_>, name: &str) {
    paint(ui, &mark(name), 16.);
}
/// Draws `mark` in a `size`-pixel square. The original scales a 16-unit SVG, whose two 7.5-unit
/// monospace letters blur at 16 pixels on a CPU-drawn surface; these are the UI face's semibold
/// at half the square, letters a little tighter, so two of them stay legible from 16 pixels up.
pub fn paint(ui: &mut Ui<'_>, mark: &Mark, size: f32) {
    let value = &mark.text;
    let single = value.graphemes(true).count() <= 1;
    let cjk = single && cjk(value);
    let color = assets::color(
        &assets::product()["projectColors"][if ui.theme().is_dark() {
            "dark"
        } else {
            "light"
        }][mark.index],
    );
    let font =
        Font::new(FontKind::Ui, size * if single { 0.62 } else { 0.5 }).weight(if single && !cjk {
            FontWeight::BOLD
        } else {
            FontWeight::SEMIBOLD
        });
    let metrics = ui.font_system().metrics(font);
    // Centered on the cap height rather than the full line, so capitals sit in the middle.
    let top = (size - metrics.ascent - metrics.descent) * 0.5 + if cjk { 0. } else { size * 0.02 };
    let tracking = if single { 0. } else { -0.02 * font.size };
    ui.canvas(size, size).paint(|p| {
        p.rounded(Rect::new(0., 0., size, size), size / 4., color.alpha(0.16));
        let glyphs: Vec<_> = value.graphemes(true).collect();
        let widths: Vec<f32> = glyphs.iter().map(|glyph| p.measure(font, glyph)).collect();
        let width = widths.iter().sum::<f32>() + tracking * (glyphs.len() as f32 - 1.);
        let mut x = (size - width) * 0.5;
        for (glyph, advance) in glyphs.iter().zip(widths) {
            p.text(font, (x, top), glyph, color);
            x += advance + tracking;
        }
    });
}
#[cfg(test)]
mod tests {
    #[test]
    fn original_monogram_rules_cover_cjk_numbers_and_compatibility_glyphs() {
        for (name, want) in [
            ("workspace", "WE"),
            ("foo-bar", "FB"),
            ("draft2", "D2"),
            ("中文项目", "中"),
            ("e\u{301}clair", "ÉR"),
            ("ﬃ", "FI"),
            ("---", "PR"),
        ] {
            assert_eq!(super::text(name), want);
        }
    }
}
