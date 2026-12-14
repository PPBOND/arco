use crate::{
    PaintAction, document::Block, inline_images, math::Math, paint_block_sized, reasoning,
    timeline, user_message, work_log, work_projection,
};
use cpui::{Response, Ui};
use std::collections::HashMap;

#[derive(Clone, Copy)]
pub(crate) struct Located {
    visible: work_projection::Visible,
    raw: usize,
}

#[test]
fn located_rows_match_binary_search_across_folds_gaps_and_jumps() {
    use work_projection::Visible;
    let rows = [(0, 0), (0, 1), (2, 0), (4, 0), (4, 1), (8, 0)]
        .into_iter()
        .map(|(ordinal, part)| timeline::Row {
            ordinal,
            part,
            block: Block::TurnEnd,
        })
        .collect();
    let item = |ordinal, part| Visible::Item {
        ordinal,
        part,
        indented: false,
        preamble: false,
    };
    let group = Visible::Group {
        ordinal: 2,
        live: false,
        expanded: true,
        stats: Default::default(),
    };
    let mut previous = None;
    for visible in [
        item(0, 0),
        item(0, 1),
        group,
        item(2, 0),
        item(8, 0),
        group,
        item(4, 0),
        item(4, 1),
        item(0, 1),
    ] {
        let (ordinal, part) = visible.anchor();
        let located = Located::resolve(&rows, visible, previous);
        assert_eq!(located.raw, timeline::raw_position(&rows, ordinal, part));
        previous = Some(located);
    }
}

impl Located {
    fn resolve(
        rows: &imbl::Vector<timeline::Row>,
        visible: work_projection::Visible,
        previous: Option<Self>,
    ) -> Self {
        let (ordinal, part) = visible.anchor();
        // A folded group, hidden record or jump can break the physical sequence.
        // Only advance when both parts of the next row's identity agree.
        let raw = previous
            .map(|row| row.raw + 1)
            .filter(|&next| {
                rows.get(next)
                    .is_some_and(|r| (r.ordinal, r.part) == (ordinal, part))
            })
            .unwrap_or_else(|| timeline::raw_position(rows, ordinal, part));
        Self { visible, raw }
    }
}

/// Shared row rendering for the primary conversation and read-only inspectors.
pub(crate) struct View<'a> {
    /// Kept only for this list build, while the projection and rows are borrowed.
    pub previous: Option<(usize, Located)>,
    pub projection: &'a work_projection::Projection,
    pub rows: &'a imbl::Vector<timeline::Row>,
    pub thoughts: &'a mut HashMap<String, reasoning::Thought>,
    pub thought_rows: &'a imbl::Vector<(u64, String)>,
    pub folds: &'a mut user_message::Folds,
    pub tools: work_log::Tools<'a>,
    pub math: &'a mut Math,
    pub images: &'a mut inline_images::Images,
    pub cwd: &'a str,
    pub group: &'a str,
    pub requests: &'a HashMap<String, arco_proto::InteractionRequest>,
    pub forms: &'a mut HashMap<(String, String), crate::application::AnswerDraft>,
    pub responses: &'a mut Vec<(String, arco_proto::RequestResolution)>,
    pub responding: Option<&'a std::collections::HashSet<String>>,
}
impl View<'_> {
    pub fn row_with_response(
        &mut self,
        ui: &mut Ui<'_>,
        index: usize,
        visible: work_projection::Visible,
        inset: f32,
        toggle: &mut Option<u64>,
    ) -> (Option<PaintAction>, Response, usize) {
        let mut result = None;
        let (ordinal, part) = visible.anchor();
        let previous = self
            .previous
            .filter(|(at, _)| *at + 1 == index)
            .map(|(_, row)| row);
        let current = Located::resolve(self.rows, visible, previous);
        self.previous = Some((index, current));
        let position = current.raw;
        let space = self.spacing(index, current, previous);
        let (_, response) = ui
            .column()
            .w_fill()
            .pl(inset + 20.)
            .pr(inset + 24.)
            .pt(
                if matches!(
                    visible,
                    work_projection::Visible::Item { indented: true, .. }
                ) {
                    0.
                } else {
                    space
                },
            )
            .children_with_response(|ui| {
                let work_projection::Visible::Item {
                    indented, preamble, ..
                } = visible
                else {
                    if let work_projection::Visible::Group {
                        ordinal,
                        expanded,
                        live,
                        stats,
                    } = visible
                        && work_log::group(ui, expanded, live, stats)
                    {
                        *toggle = Some(ordinal);
                    }
                    return;
                };
                let row = &self.rows[position];
                if matches!(row.block.content(), Block::TurnEnd) {
                    return;
                }
                if let Block::Answered(rows) = row.block.content() {
                    user_message::answered_card(
                        ui,
                        rows,
                        Some((self.group, row.ordinal, row.part)),
                    );
                    return;
                }
                if let Block::CodeFold(hidden) = row.block.content() {
                    let size = if preamble {
                        12.
                    } else {
                        crate::assets::chat_style().0
                    };
                    let clicked = match &row.block {
                        Block::Markup { layout, .. } => {
                            crate::document_view::markup(ui, layout, size, |ui| {
                                crate::code_fold(ui, *hidden)
                            })
                        }
                        _ => crate::code_fold(ui, *hidden),
                    };
                    if clicked {
                        self.folds.code = Some((ordinal, part));
                    }
                    return;
                }
                let near = |at: Option<usize>| {
                    at.and_then(|at| self.rows.get(at))
                        .filter(|near| near.ordinal == ordinal)
                        .map(|near| &near.block)
                };
                let line = crate::CodeLine::of(
                    near(position.checked_sub(1)),
                    &row.block,
                    near(Some(position + 1)),
                    near(Some(position + 2)),
                );
                // A file attached to a user message: a chip beside the bubble, as the original
                // shows it inside.
                if let Block::Note(name) = row.block.content()
                    && self.projection.is_user(ordinal)
                {
                    user_message::attachment(ui, name);
                    return;
                }
                let mut draw = |ui: &mut Ui<'_>| {
                    if let Block::Request(id) = &row.block {
                        if let Some(request) = self.requests.get(id)
                            && let Some(resolution) = crate::chat::request_form(
                                ui,
                                (self.group.into(), id.clone()),
                                request,
                                self.forms,
                                !self.tools.connected
                                    || self.responding.is_some_and(|pending| {
                                        pending.contains(&request.request_id)
                                    }),
                            )
                        {
                            self.responses
                                .push((request.request_id.clone(), resolution));
                        }
                        return None;
                    }
                    if matches!(row.block, Block::Tool(_)) {
                        return self
                            .tools
                            .show(ui, row.ordinal, self.projection)
                            .map(PaintAction::Picture);
                    }
                    if matches!(row.block, Block::Thought(_)) {
                        self.thought_rows
                            .binary_search_by(|(ordinal, _)| ordinal.cmp(&row.ordinal))
                            .ok()
                            .and_then(|at| self.thoughts.get_mut(&self.thought_rows[at].1))
                            .and_then(|thought| {
                                thought.show(
                                    ui,
                                    self.math,
                                    self.images,
                                    self.cwd,
                                    self.group,
                                    row.ordinal,
                                )
                            })
                    } else {
                        let mut paint = |ui: &mut Ui<'_>| {
                            ui.selection_block(
                                ("conversation", self.group),
                                [row.ordinal, row.part as u64, 0],
                                |ui| {
                                    if let Block::User(text) = &row.block {
                                        let (size, font) = crate::assets::chat_style();
                                        let fold = (&mut *self.folds, (row.ordinal, row.part));
                                        return user_message::bubble(
                                            ui,
                                            text,
                                            size,
                                            font,
                                            Some(fold),
                                        )
                                        .map(PaintAction::Link);
                                    }
                                    if !self.tools.wrap
                                        && let Block::Highlighted(runs) = row.block.content()
                                    {
                                        let size = if preamble {
                                            12.
                                        } else {
                                            crate::assets::chat_style().0
                                        };
                                        let last = line == crate::CodeLine::Last;
                                        let mut draw_code = |ui: &mut Ui<'_>| {
                                            crate::code_card(ui, false, last, |ui| {
                                                let link = self.folds.unwrapped(
                                                    ui,
                                                    self.rows,
                                                    position,
                                                    runs,
                                                    size,
                                                    |ui| {
                                                        ui.column()
                                                            .w_fill()
                                                            .px(12)
                                                            .pt(2)
                                                            .pb(if last { 1. } else { 2. })
                                                            .children(|ui| {
                                                                crate::runs(
                                                                    ui,
                                                                    runs,
                                                                    size * 0.9,
                                                                    false,
                                                                    self.math,
                                                                    cpui::FontKind::Mono,
                                                                )
                                                            })
                                                    },
                                                );
                                                if line == crate::CodeLine::Fading {
                                                    let surface = crate::code_surface();
                                                    ui.column()
                                                        .absolute()
                                                        .inset(0)
                                                        .bg_gradient(cpui::Gradient::linear(
                                                            180.,
                                                            surface.alpha(0.),
                                                            surface.alpha(0.85),
                                                        ))
                                                        .children(|_| {});
                                                }
                                                link.map(PaintAction::Link)
                                            })
                                        };
                                        return match &row.block {
                                            Block::Markup { layout, .. } => {
                                                crate::document_view::markup(
                                                    ui, layout, size, draw_code,
                                                )
                                            }
                                            _ => draw_code(ui),
                                        };
                                    }
                                    paint_block_sized(
                                        ui,
                                        &row.block,
                                        self.math,
                                        self.images,
                                        self.cwd,
                                        preamble.then_some(12.),
                                        line,
                                    )
                                },
                            )
                        };
                        // Keep code, attachments, and user bubbles in the existing
                        // theme without allocating a nested theme scope per row.
                        let mut theme = ui.theme();
                        if preamble {
                            theme.foreground = theme.muted_foreground;
                        } else {
                            let fade = match row.block.content() {
                                Block::Table(_, true) => 0.30,
                                Block::Table(_, false) => 0.18,
                                Block::Paragraph(..) | Block::Live(_) if theme.is_dark() => 0.06,
                                Block::Paragraph(..) | Block::Live(_) => 0.12,
                                _ => return paint(ui),
                            };
                            theme.foreground = theme.foreground.mix(theme.background, fade);
                        }
                        ui.with_theme(theme, paint)
                    }
                };
                let mut action = None;
                if indented {
                    let room = (ui.available_width() - 12. - 8. - 1.).max(1.);
                    ui.row()
                        .w_fill()
                        .pl(12)
                        .gap(8)
                        .items_stretch()
                        .children(|ui| {
                            let color = ui.theme().border.alpha(0.7);
                            ui.column().w(1).bg(color).children(|_| {});
                            ui.column()
                                .w_fill()
                                .max_w(room)
                                .gap(0)
                                .pt(space)
                                .children(|ui| action = draw(ui));
                        });
                } else {
                    action = draw(ui);
                }
                result = action;
            });
        (result, response, position)
    }
    fn spacing(&self, index: usize, current: Located, previous: Option<Located>) -> f32 {
        let Some(previous) = previous.or_else(|| {
            let visible = self.projection.at(index.checked_sub(1)?)?;
            Some(Located::resolve(self.rows, visible, None))
        }) else {
            return 16.;
        };
        let current_block = &self.rows[current.raw].block;
        let previous_block = &self.rows[previous.raw].block;
        let (current, previous) = (current.visible, previous.visible);
        let ordinal = current.anchor().0;
        let before = previous.anchor().0;
        if ordinal == before
            && !matches!(current, work_projection::Visible::Group { .. })
            && !matches!(previous, work_projection::Visible::Group { .. })
        {
            if matches!(current_block.content(), Block::Live(_))
                || matches!(previous_block.content(), Block::Live(_))
            {
                return 0.;
            }
            if current_block
                .markup()
                .is_some_and(|layout| layout.before.is_some())
            {
                return 0.;
            }
            return crate::document::block_gap(previous_block, current_block);
        }
        // An answered card already has the user action strip below it.
        if matches!(previous_block.content(), Block::Answered(_)) {
            return 0.;
        }
        if matches!(current_block.content(), Block::TurnEnd) {
            return 6.;
        }
        if matches!(previous_block.content(), Block::TurnEnd) || self.projection.is_user(ordinal) {
            return 24.;
        }
        let work = |visible: work_projection::Visible, block: &Block| {
            matches!(
                visible,
                work_projection::Visible::Group { .. }
                    | work_projection::Visible::Item { indented: true, .. }
            ) || matches!(
                block.content(),
                Block::Tool(_) | Block::Thought(_) | Block::Note(_) | Block::Notice(..)
            )
        };
        match (work(previous, previous_block), work(current, current_block)) {
            (true, true)
                if matches!(current_block.content(), Block::Tool(_))
                    || matches!(previous_block.content(), Block::Tool(_)) =>
            {
                6.
            }
            (true, true) => 0.,
            (true, _) | (_, true) => 8.,
            _ => 16.,
        }
    }
}
