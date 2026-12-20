use super::Upward;
use cpui::{Response, Ui};

/// CPUI routes the wheel to a scroll area, but exposes the raw input to
/// every pane. Only the targeted history should detach its reading anchor.
pub(crate) struct ScrollInput {
    pub(crate) wheel: f32,
    pub(crate) reading_up: bool,
    pub(crate) at_top: bool,
}

impl ScrollInput {
    pub(crate) fn for_list(ui: &Ui<'_>, list: &Response, near_top: bool) -> Self {
        let input = ui.input();
        let over = input.scroll != 0.
            && input.pointer.is_some_and(|(x, y)| {
                // The rail and the jump button sit on top of the timeline. The
                // wheel still reaches the list there, but not through a modal.
                list.rect().contains(x, y) && (list.hovered() || !ui.has_overlay())
            });
        let wheel = if over { input.scroll } else { 0. };
        Self {
            wheel,
            reading_up: wheel < 0. || input.down || input.touch_scroll || !input.keys.is_empty(),
            at_top: near_top && wheel < 0.,
        }
    }
}

impl Upward {
    pub(crate) fn observe(
        &mut self,
        ui: &Ui<'_>,
        list: &Response,
        generation: u64,
        top: usize,
        input: &ScrollInput,
        pane: &'static str,
    ) -> bool {
        let metrics = ui.scroll_metrics(list);
        if ui.input().scroll != 0.
            && crate::startup_trace::enabled()
            && let Some(m) = metrics
        {
            let previous = self.offset.filter(|_| self.generation == generation);
            let moved = previous.map_or(0., |old| m.offset - old);
            let edge = if m.offset <= 0. {
                "top"
            } else if m.offset >= m.max_offset() {
                "bottom"
            } else {
                "inside"
            };
            eprintln!(
                "arco-ui: wheel pane={pane} pointer={} hit={} delta={} offset={} moved={} known={} edge={edge} top={top}",
                ui.pointer().is_some(),
                input.wheel != 0.,
                ui.input().scroll,
                m.offset,
                moved,
                previous.is_some()
            );
        }
        let upward = self.reached(
            generation,
            metrics.map(|m| (m.offset, m.viewport)),
            input.reading_up,
            std::time::Instant::now(),
        );
        self.short_page = top == 0
            && metrics.is_some_and(|m| m.viewport > 0. && m.extent > 0. && m.max_offset() <= 0.5);
        upward
    }
}
