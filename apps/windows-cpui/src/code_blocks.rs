use super::*;

/// The control under a long code block: "Show more" over its folded lines, "Show less" once
/// opened, inside the block's card.
pub(crate) fn code_fold(ui: &mut Ui<'_>, hidden: usize) -> bool {
    code_card(ui, false, false, |ui| {
        ui.row().w_fill().h(32).px(8).items_center().children(|ui| {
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

/// The surface of a code block, the original's `--muted`: `codeBackground` is the page color in
/// some themes, and in the default light theme too close to it to see.
pub(super) fn code_surface() -> cpui::Color {
    assets::color(&assets::current_palette()["muted"])
}

/// One row of a code block's card, the original's 1-pixel border and 8-pixel radius. Each row of
/// the block is its own virtual-list row, so each draws its part of the frame, as table rows do:
/// the border color shows around the surface at the sides, above the header and below the end.
pub(super) fn code_card<R>(
    ui: &mut Ui<'_>,
    top: bool,
    bottom: bool,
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
        .rounded_t(8. * top)
        .rounded_b(8. * bottom)
        .bg(border)
        .children(|ui| {
            ui.column()
                .w_fill()
                .gap(0)
                .rounded_t(7. * top)
                .rounded_b(7. * bottom)
                .bg(code_surface())
                .children(draw)
        })
}

impl CodeLine {
    pub(crate) fn before(next: Option<&Block>) -> Self {
        match next.map(Block::content) {
            Some(Block::CodeFold(hidden)) if *hidden > 0 => Self::Fading,
            Some(Block::Highlighted(_) | Block::CodeFold(_) | Block::CodeEnd) => Self::Inside,
            _ => Self::Last,
        }
    }

    /// The place of `current` among the rows of its message around it. Of the streamed lines
    /// waiting to be parsed, only the one the text arrives at keeps the caret: the unfinished
    /// last line, or else the empty row after the last finished one.
    pub(crate) fn of(
        previous: Option<&Block>,
        current: &Block,
        next: Option<&Block>,
        after: Option<&Block>,
    ) -> Self {
        let Block::Live(text) = current.content() else {
            return Self::before(next);
        };
        let unfinished = |block: Option<&Block>| matches!(block.map(Block::content), Some(Block::Live(text)) if !text.is_empty() && !text.ends_with('\n'));
        let caret = match next.map(Block::content) {
            None => !text.is_empty() || !unfinished(previous),
            Some(Block::Live(next)) => {
                next.is_empty() && after.is_none() && unfinished(Some(current))
            }
            Some(_) => false,
        };
        if caret { Self::Last } else { Self::Quiet }
    }
}
