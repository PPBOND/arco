use super::*;

/// The control under a long code block: "Show more" over its folded lines, "Show less" once
/// opened, inside the block's card.
pub(crate) fn code_fold(ui: &mut Ui<'_>, hidden: usize) -> bool {
    code_card(ui, false, false, |ui| {
        ui.row().w_fill().h(34).px(5).items_center().children(|ui| {
            let mut theme = ui.theme();
            theme.font_size_sm = 12.;
            theme.control_height_sm = 24.;
            theme.foreground = theme.muted_foreground;
            let label = assets::t(if hidden > 0 {
                "files.more"
            } else {
                "item.showLess"
            });
            ui.with_theme(theme, |ui| {
                ui.button(label)
                    .ghost()
                    .small()
                    .expanded(hidden == 0)
                    .clicked()
            })
        })
    })
}

/// The surface of code and of the other cards in a conversation: the theme's `muted`, a touch
/// stronger. `codeBackground` is the page color in some themes, and in the default light theme too
/// close to it to see.
pub(crate) fn code_surface() -> cpui::Color {
    let palette = assets::current_palette();
    assets::color(&palette["muted"]).mix(assets::color(&palette["foreground"]), 0.012)
}

/// The corners of the cards in a conversation: code, tables, diagrams, changed files.
pub(crate) const CARD: f32 = 10.;

/// One row of a code block's card.
pub(super) fn code_card<R>(
    ui: &mut Ui<'_>,
    top: bool,
    bottom: bool,
    draw: impl FnOnce(&mut Ui<'_>) -> R,
) -> R {
    card_part(ui, (top, bottom), code_surface(), draw)
}

/// A part of a card in a 1-pixel border. Each row of a block or a group of steps is its own
/// virtual-list row, so each draws its part of the frame, as table rows do: the border color shows
/// around the surface at the sides, above the first row and below the last.
pub(crate) fn card_part<R>(
    ui: &mut Ui<'_>,
    (top, bottom): (bool, bool),
    surface: cpui::Color,
    draw: impl FnOnce(&mut Ui<'_>) -> R,
) -> R {
    let border = assets::color(&assets::current_palette()["border"]);
    // The width of the frame on each edge, which also scales its radius.
    let (top, bottom): (f32, f32) = (if top { 1. } else { 0. }, if bottom { 1. } else { 0. });
    ui.column()
        .w_fill()
        .gap(0)
        .px(1)
        .pt(top)
        .pb(bottom)
        .rounded_t(CARD * top)
        .rounded_b(CARD * bottom)
        .bg(border)
        .children(|ui| {
            ui.column()
                .w_fill()
                .gap(0)
                .rounded_t((CARD - 1.) * top)
                .rounded_b((CARD - 1.) * bottom)
                .bg(surface)
                .children(draw)
        })
}

/// The room between the last line of code and the outside of its card.
pub(super) const END: f32 = 11.;

/// The bottom edge of a code block. Its row is lower than two corners, so the frame starts above
/// the row and is cut off there.
pub(super) fn code_end(ui: &mut Ui<'_>) {
    let border = assets::color(&assets::current_palette()["border"]);
    ui.column()
        .w_fill()
        .h(END)
        .overflow_hidden()
        .children(|ui| {
            ui.column()
                .absolute()
                .inset_x(0)
                .top(-2. * CARD)
                .bottom(0)
                .rounded(CARD)
                .border(1, border)
                .bg(code_surface())
                .children(|_| {});
        });
}

impl CodeLine {
    pub(crate) fn before(next: Option<&Block>) -> Self {
        match next.map(Block::content) {
            Some(Block::CodeFold(hidden)) if *hidden > 0 => Self::Fading,
            Some(Block::Highlighted(_) | Block::CodeFold(_) | Block::CodeEnd) => Self::Inside,
            _ => Self::Last,
        }
    }
}
