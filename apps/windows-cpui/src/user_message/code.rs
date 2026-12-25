use super::*;

impl Folds {
    pub(crate) fn unwrapped<R>(
        &mut self,
        ui: &mut Ui<'_>,
        rows: &imbl::Vector<crate::timeline::Row>,
        at: usize,
        runs: &[crate::document::Run],
        size: f32,
        draw: impl FnOnce(&mut Ui<'_>) -> R,
    ) -> R {
        use crate::document::Block;
        let row = &rows[at];
        let panel = self.code_panel(rows, at);
        let size = ui.theme().text_size(size * 0.9);
        let metrics = (size.to_bits(), ui.font_system().revision());
        if panel.metrics != metrics {
            panel.metrics = metrics;
            panel.width = 0.;
            panel.offset = 0.;
        }
        let natural = line_width(ui, runs, size, metrics);
        if natural > panel.width {
            panel.width = natural;
            ui.request_repaint();
        }
        let viewport = ui.available_width();
        let width = panel.width.max(viewport);
        let last = !rows.get(at + 1).is_some_and(|next| {
            next.ordinal == row.ordinal && matches!(next.block.content(), Block::Highlighted(_))
        });
        let (result, area) = ui
            .scroll()
            .flex_row()
            .w_fill()
            .gap(0)
            .scrollbar(if last {
                cpui::Scrollbar::Hover
            } else {
                cpui::Scrollbar::Never
            })
            .children_with_response(|ui| ui.column().w(width).children(draw));
        panel.sync_scroll(ui, &area, width - viewport);
        result
    }

    fn code_panel(
        &mut self,
        rows: &imbl::Vector<crate::timeline::Row>,
        at: usize,
    ) -> &mut CodePanel {
        use crate::document::Block;
        let row = &rows[at];
        let panels = self.panels.entry(row.ordinal).or_default();
        // A virtual row may appear before its header. Walk back only through unindexed lines.
        let previous = panels
            .range(..=row.part)
            .next_back()
            .map(|(&start, p)| (start, p.last));
        let first = at - row.part;
        let mut start = row.part;
        while start > 0 {
            if let Some((known, last)) = previous
                && start <= last + 1
            {
                start = known;
                break;
            }
            if !matches!(
                rows[first + start - 1].block.content(),
                Block::Highlighted(_)
            ) {
                break;
            }
            start -= 1;
        }
        let panel = panels.entry(start).or_default();
        panel.last = panel.last.max(row.part);
        panel
    }
}
fn line_width(
    ui: &mut Ui<'_>,
    runs: &[crate::document::Run],
    size: f32,
    metrics: (u32, u64),
) -> f32 {
    let natural = ui.local_mut(
        "code-line-width",
        || None::<((u32, u64), Vec<String>, f32)>,
        |old| {
            old.as_ref()
                .filter(|(key, text, _)| {
                    *key == metrics
                        && text
                            .iter()
                            .map(String::as_str)
                            .eq(runs.iter().map(|r| r.text.as_str()))
                })
                .map(|v| v.2)
        },
    );
    if let Some(width) = natural {
        return width;
    }
    let font = cpui::Font::new(FontKind::Mono, size);
    let width = runs
        .iter()
        .map(|run| ui.font_system().measure(font, &run.text))
        .sum::<f32>()
        .ceil()
        + 2. * crate::painting::CODE_PAD
        + 2.;
    let text = runs.iter().map(|run| run.text.clone()).collect::<Vec<_>>();
    ui.local_mut(
        "code-line-width",
        || None,
        |cache| *cache = Some((metrics, text, width)),
    );
    width
}
impl CodePanel {
    fn sync_scroll(&mut self, ui: &mut Ui<'_>, area: &cpui::Response, max: f32) {
        let metrics = self.metrics;
        let observed = ui.local("code-line-pan", || None::<((u32, u64), f32)>);
        let actual = ui.scroll_offset(area);
        if let Some((key, old)) = observed
            && key == metrics
            && let Some(layout) = ui.scroll_metrics(area)
            && (actual - old.min(layout.max_offset())).abs() > 0.5
        {
            self.offset = actual;
            ui.request_repaint();
        }
        self.offset = self.offset.min(max);
        if ui.scroll_metrics(area).is_none() || (actual - self.offset).abs() > 0.5 {
            ui.set_scroll_offset(area, self.offset);
        }
        ui.local_mut(
            "code-line-pan",
            || None,
            |position| *position = Some((metrics, self.offset)),
        );
    }
}
