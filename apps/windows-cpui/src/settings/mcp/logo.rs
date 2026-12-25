//! The square that a server is known by: its maker's mark in its maker's colour, or initials.
use super::*;
use cpui::{Bitmap, Color};
use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Brand {
    pub color: u32,
    /// The outline of the mark, drawn in a square of 24.
    pub mark: Option<&'static str>,
    pub initials: String,
}

/// Colours for servers whose maker's is not known. White letters are readable on all of them.
const COLORS: [u32; 8] = [
    0x4f6bed, 0x0f8f80, 0xb4508a, 0xc05f2c, 0x7a5cd6, 0x3c8a44, 0x2c80c0, 0x8a6a3b,
];

/// The first letters of the first two words, or a single character.
pub(super) fn initials(name: &str) -> String {
    let split = |c: char| !c.is_alphanumeric();
    let mut firsts = name.split(split).filter_map(|word| word.chars().next());
    let Some(first) = firsts.next() else {
        return "?".into();
    };
    let second = firsts.next().filter(|c| first.is_ascii() && c.is_ascii());
    let letters = std::iter::once(first).chain(second);
    letters.flat_map(char::to_uppercase).collect()
}

impl Brand {
    /// The square of a server that only has a name. The same name always looks the same.
    pub fn of_name(name: &str) -> Self {
        let sum = name.bytes().fold(7_u32, |sum, byte| {
            sum.wrapping_mul(31).wrapping_add(byte.into())
        });
        Self {
            color: COLORS[sum as usize % COLORS.len()],
            mark: None,
            initials: initials(name),
        }
    }

    fn light(&self) -> f32 {
        let Color { r, g, b, .. } = Color::hex(self.color);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// Dark on yellow and mint, white on the rest.
    fn ink(&self) -> u32 {
        if self.light() > 0.66 {
            0x1b1b1f
        } else {
            0xffffff
        }
    }
}

/// The square as pixels, without the initials.
pub(super) fn square(brand: &Brand, pixels: u32) -> Bitmap {
    let glyph = brand.mark.map_or_else(String::new, |path| {
        let ink = brand.ink();
        format!(
            r##"<path transform="translate(5.3 5.3) scale(.5584)" fill="#{ink:06x}" d="{path}"/>"##
        )
    });
    // A black square needs an edge on a dark page.
    let edge = if brand.light() < 0.12 {
        r##"<rect x=".4" y=".4" width="23.2" height="23.2" rx="5.9" fill="none" stroke="white" stroke-opacity=".17" stroke-width=".8"/>"##
    } else {
        ""
    };
    let color = brand.color;
    let source = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
        <linearGradient id="shine" x2="0" y2="1">
        <stop stop-color="white" stop-opacity=".17"/>
        <stop offset="1" stop-color="white" stop-opacity="0"/>
        </linearGradient>
        <rect width="24" height="24" rx="6.2" fill="#{color:06x}"/>
        <rect width="24" height="24" rx="6.2" fill="url(#shine)"/>
        {glyph}{edge}</svg>"##
    );
    assets::svg_bitmap(&source, pixels, pixels).expect("a server's square")
}

/// Every square is drawn once for each size.
#[derive(Default)]
pub(super) struct Logos(HashMap<(u32, usize, u32), Bitmap>);

/// A square ready to be shown.
pub(crate) struct Tile {
    image: Bitmap,
    /// Shown over the square, with their colour.
    initials: Option<(String, Color)>,
}

impl Logos {
    pub fn tile(&mut self, ui: &Ui<'_>, brand: &Brand, size: f32) -> Tile {
        let pixels = (size * ui.scale_factor()).ceil().max(1.) as u32;
        let mark = brand.mark.map_or(0, |mark| mark.as_ptr() as usize);
        let image = self
            .0
            .entry((brand.color, mark, pixels))
            .or_insert_with(|| square(brand, pixels));
        Tile {
            image: image.clone(),
            initials: (brand.mark.is_none())
                .then(|| (brand.initials.clone(), Color::hex(brand.ink()))),
        }
    }
}

impl Tile {
    /// The icon of these pages themselves.
    pub fn page(ui: &Ui<'_>, size: f32) -> Self {
        Self {
            image: assets::settings_icon(ui, ICON.0, ICON.1, size),
            initials: None,
        }
    }

    pub fn draw(&self, ui: &mut Ui<'_>, size: f32) {
        let Some((initials, ink)) = &self.initials else {
            ui.image(&self.image).size(size, size);
            return;
        };
        let letter = if initials.chars().count() > 1 {
            0.36
        } else {
            0.44
        };
        ui.row()
            .size(size, size)
            .items_center()
            .justify_center()
            .children(|ui| {
                ui.column().absolute().inset(0).children(|ui| {
                    ui.image(&self.image).size(size, size);
                });
                ui.text(initials)
                    .text_size((size * letter).round())
                    .line_height((size * 0.6).round())
                    .font_semibold()
                    .text_color(*ink);
            });
    }
}

#[test]
fn initials_are_short_and_never_empty() {
    for (name, letters) in [
        ("Microsoft Learn", "ML"),
        ("context7", "C"),
        ("高德地图", "高"),
        ("飞书 · Lark", "飞"),
        ("my-server", "MS"),
        ("Jira · Confluence", "JC"),
        ("--", "?"),
    ] {
        assert_eq!(initials(name), letters, "{name}");
    }
    assert_eq!(Brand::of_name("demo"), Brand::of_name("demo"));
}
