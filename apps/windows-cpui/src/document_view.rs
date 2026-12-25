use crate::{
    assets,
    document::{Indent, MarkerKind, Markup},
};
use cpui::{Align, Font, Ui};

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
                ui.column()
                    .w_fill()
                    .max_w((available - indent).max(1.))
                    .pt(layout.inner_before)
                    .children(|ui| match quieter {
                        true => ui.with_theme(quiet, draw),
                        false => draw(ui),
                    })
            })
        })
}

/// A quote's bar, and where its text starts.
const BAR: f32 = 3.;
const QUOTE: f32 = 16.;

fn indent_markers(ui: &mut Ui<'_>, layout: &Markup, size: f32, line: f32, available: f32) -> f32 {
    // Keep a readable text column even inside deeply quoted lists.
    let theme = ui.theme();
    let budget = (available - 6. * size).max(0.);
    let bar = if theme.is_dark() { 0.7 } else { 0.42 };
    let bar = theme.background.mix(theme.accent, bar);
    let mut indent = 0.;
    let mut markers = layout.markers.iter().peekable();
    for (index, entry) in layout.path.iter().enumerate() {
        match entry {
            Indent::Quote { .. } => {
                if indent + QUOTE > budget {
                    break;
                }
                indent += QUOTE;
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
            Indent::List { ordered, .. } => {
                let width = size * if *ordered { 1.8667 } else { 1.7333 };
                if indent + width > budget {
                    break;
                }
                indent += width;
                let marker = markers.next_if(|marker| marker.path == index);
                ui.column()
                    .w(width)
                    .min_h(if marker.is_some() {
                        line + layout.inner_before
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
    let (_, font) = assets::chat_style();
    let theme = ui.theme();
    let value = match kind {
        MarkerKind::Bullet(nested) => {
            // A 5-pixel dot centred on the first line, about half an em from the edge.
            let dot = ui
                .row()
                .absolute()
                .left(size * 0.5333 - 2.5)
                .top(top + (line - 5.) / 2.)
                .w(5)
                .h(5)
                .rounded(2.5);
            match nested {
                true => dot.border(1, theme.muted_foreground.alpha(0.85)),
                false => dot.bg(theme.foreground.alpha(0.42)),
            }
            .children(|_| {});
            return;
        }
        MarkerKind::Task(done) => return task_box(ui, done, size, top + line / 2.),
        MarkerKind::Ordered(number) => format!("{number}."),
    };
    let marker_font = Font::new(font, size * theme.text_scale).tabular_nums();
    let measured = ui.font_system().measure(marker_font, &value).ceil() + 2.;
    // The text ends 1.2 em into the indent, leaving two thirds of an em before the item.
    let width = size * 1.8667;
    ui.row()
        .absolute()
        .right(width - size * 1.2)
        .top(top)
        .w(measured)
        .h(line)
        .children(|ui| {
            ui.text(value)
                .w_fill()
                .font(font)
                .text_size(size)
                .line_height(line)
                .text_color(theme.muted_foreground)
                .text_align(Align::End)
                .tabular_nums(true);
        });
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
