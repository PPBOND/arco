use crate::{
    assets,
    document::{Indent, MarkerKind, Markup},
};
use cpui::{Font, Ui};

/// A block inside lists and quotes. A bullet is a small muted dot, a hollow ring when nested, and
/// a number sits muted and right-aligned before the text. A task has a box, and its text goes
/// quiet once it is done. A quote has a bar in the accent color and quieter text.
pub(crate) fn markup<R>(
    ui: &mut Ui<'_>,
    layout: &Markup,
    size: f32,
    draw: impl FnOnce(&mut Ui<'_>) -> R,
) -> R {
    markup_with_line(
        ui,
        layout,
        size,
        size * crate::typography::LATIN_LEADING,
        draw,
    )
}

pub(crate) fn markup_with_line<R>(
    ui: &mut Ui<'_>,
    layout: &Markup,
    size: f32,
    line: f32,
    draw: impl FnOnce(&mut Ui<'_>) -> R,
) -> R {
    // With no list or quote there is no indent budget to measure. The
    // parent already constrains the row, including in a narrow split.
    if layout.path.is_empty() {
        return ui
            .column()
            .w_fill()
            .pt(layout.before.unwrap_or(0.) + layout.inner_before)
            .children(draw);
    }
    let theme = ui.theme();
    let mut quiet = theme;
    quiet.foreground = theme.muted_foreground;
    let done = |marker: &crate::document::Marker| matches!(marker.kind, MarkerKind::Task(true));
    let quieter = layout.markers.iter().any(done)
        || layout
            .path
            .iter()
            .any(|entry| matches!(entry, Indent::Quote { .. }));
    ui.column()
        .w_fill()
        .pt(layout.before.unwrap_or(0.))
        .children(|ui| {
            ui.row().w_fill().gap(0).items_stretch().children(|ui| {
                let available = ui.available_width();
                let indent = indent_markers(ui, layout, size, line, available);
                let inner = (available - indent).max(1.);
                ui.column()
                    .w_fill()
                    .max_w(inner)
                    .pt(layout.inner_before)
                    .children(|ui| {
                        ui.with_width_estimate(inner, |ui| match quieter {
                            true => ui.with_theme(quiet, draw),
                            false => draw(ui),
                        })
                    })
            })
        })
}

/// A quote's bar, and where its text starts.
const BAR: f32 = 3.;
const QUOTE: f32 = 16.;
const NUMBER_GAP: f32 = 0.6667;

fn ordered_width(fonts: &cpui::FontSystem, em: f32, item: u64, outer: bool) -> f32 {
    let width = em * 1.8667;
    if item < 10 {
        return width;
    }
    // Continuation rows have the item number but no marker. Give them the same gutter.
    let font = Font::new(assets::chat_style().1, em).tabular_nums();
    let digits = (item.ilog10() + 1) as f32;
    let number = fonts.measure(font, "0") * digits + fonts.measure(font, ".");
    // Only outer numbers can hang in the page margin.
    let margin = if outer { 16. } else { 0. };
    width.max(number.ceil() + em * NUMBER_GAP - margin)
}

fn indent_markers(ui: &mut Ui<'_>, layout: &Markup, size: f32, line: f32, available: f32) -> f32 {
    // Keep a readable text column even inside deeply quoted lists.
    let theme = ui.theme();
    let em = theme.text_size(size);
    // CPUI scales text and line_height, but absolute offsets and minimum heights are logical px.
    let height = line * theme.text_scale;
    let budget = (available - 6. * em).max(0.);
    let fonts = ui.font_system().clone();
    let mut levels = layout.path.iter().enumerate().map(|(index, entry)| {
        let width = match *entry {
            Indent::Quote { .. } => QUOTE,
            Indent::List {
                ordered: true,
                item,
                ..
            } => ordered_width(&fonts, em, item, index == 0),
            Indent::List { .. } => em * 1.7333,
        };
        (index, entry, width)
    });
    // Reserve the innermost list even when its body starts with a quote (`1. > …`).
    // Use the path so continuation rows without a marker keep the same indent.
    let last = levels.rfind(|(_, entry, _)| matches!(entry, Indent::List { .. }));
    let quote_start = last.map_or(0, |(index, ..)| index + 1);
    let last = last.filter(|&(_, _, width)| width <= budget.max(available / 2.));
    let mut room = budget - last.map_or(0., |(_, _, width)| width);
    let outer = levels.take_while(|&(_, _, width)| {
        room -= width;
        room >= 0.
    });
    let bar = if theme.is_dark() { 0.7 } else { 0.42 };
    let bar = theme.background.mix(theme.accent, bar);
    let mut indent = 0.;
    let mut markers = layout.markers.iter().peekable();
    let quotes = (quote_start..layout.path.len()).map(|index| (index, &layout.path[index], QUOTE));
    for (index, entry, width) in outer.chain(last).chain(quotes) {
        if index >= quote_start && indent + width > budget {
            break;
        }
        indent += width;
        match entry {
            Indent::Quote { .. } => {
                ui.column()
                    .w(BAR)
                    .mt(if index < layout.continuing {
                        0.
                    } else {
                        layout.inner_before
                    })
                    .bg(bar)
                    .children(|_| {});
                ui.column().w(QUOTE - BAR).children(|_| {});
            }
            Indent::List { .. } => {
                let marker = if index + 1 == quote_start {
                    layout.markers.last().filter(|marker| marker.path == index)
                } else {
                    markers.next_if(|marker| marker.path == index)
                };
                ui.column()
                    .w(width)
                    .min_h(if marker.is_some() {
                        height + layout.inner_before
                    } else {
                        0.
                    })
                    .children(|ui| {
                        if let Some(marker) = marker {
                            list_marker(ui, marker.kind, size, line, layout.inner_before);
                        }
                    });
            }
        }
    }
    indent
}

/// A list item's marker in a column as wide as the item's indent, `top` down.
fn list_marker(ui: &mut Ui<'_>, kind: MarkerKind, size: f32, line: f32, top: f32) {
    let theme = ui.theme();
    let em = theme.text_size(size);
    let middle = top + line * theme.text_scale / 2.;
    match kind {
        MarkerKind::Bullet(nested) => {
            // A 5-pixel dot centred on the first line, about half an em from the edge.
            let dot = ui
                .row()
                .absolute()
                .left(em * 0.5333 - 2.5)
                .top(middle - 2.5)
                .w(5)
                .h(5)
                .rounded(2.5);
            match nested {
                true => dot.border(1, theme.muted_foreground.alpha(0.85)),
                false => dot.bg(theme.foreground.alpha(0.42)),
            }
            .children(|_| {});
        }
        MarkerKind::Task(done) => task_box(ui, done, em, middle),
        MarkerKind::Ordered(number) => {
            ui.row()
                .absolute()
                .right(em * NUMBER_GAP)
                .top(top)
                .children(|ui| {
                    ui.text(format_args!("{number}."))
                        .font(assets::chat_style().1)
                        .text_size(size)
                        .line_height(line)
                        .text_color(theme.muted_foreground)
                        .tabular_nums(true);
                });
        }
    }
}

/// A task's box around `middle`, open or filled with a check.
fn task_box(ui: &mut Ui<'_>, done: bool, size: f32, middle: f32) {
    let theme = ui.theme();
    let side = (size * 1.07).round();
    let glyph = (side * 0.74).round();
    let check =
        done.then(|| assets::icon_color_at(ui, "check", false, theme.accent_foreground, glyph));
    let frame = ui
        .row()
        .absolute()
        .left(0)
        .top(middle - side / 2.)
        .w(side)
        .h(side)
        .rounded(side * 0.28)
        .items_center()
        .justify_center();
    if let Some(check) = check {
        frame.bg(theme.accent).children(|ui| {
            ui.image(&check).size(glyph, glyph).aria_label("☑");
        });
    } else {
        frame
            .border(1.5, theme.muted_foreground.alpha(0.6))
            .children(|ui| {
                ui.text("").aria_label("☐");
            });
    }
}

#[path = "document_view/tests.rs"]
#[cfg(all(test, windows))]
mod tests;
