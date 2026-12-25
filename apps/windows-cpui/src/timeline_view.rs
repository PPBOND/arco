use crate::{
    PaintAction,
    document::Block,
    inline_images,
    math::Math,
    message_source::{self, Source},
    paint_block_sized, reasoning, timeline, user_message, work_log, work_projection,
};
use cpui::{Response, Ui};
use std::collections::HashMap;

#[derive(Clone, Copy)]
pub(crate) struct Located {
    visible: work_projection::Visible,
    raw: usize,
}

/// The same physical row is used for status checks, selection and painting.
#[derive(Clone, Copy)]
struct MessageRow<'a> {
    row: &'a timeline::Row,
    position: usize,
    preamble: bool,
    /// One of the steps of an open group.
    step: bool,
}

impl MessageRow<'_> {
    fn code_line(&self, rows: &imbl::Vector<timeline::Row>) -> crate::CodeLine {
        if !matches!(self.row.block.content(), Block::Highlighted(_)) {
            return crate::CodeLine::Inside;
        }
        let next = rows.get(self.position + 1);
        crate::CodeLine::before(
            next.filter(|other| other.ordinal == self.row.ordinal)
                .map(|other| &other.block),
        )
    }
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
    pub(super) fn ends_message(&self, visible: work_projection::Visible, position: usize) -> bool {
        matches!(visible, work_projection::Visible::Item { ordinal, .. }
            if self.rows.get(position + 1).is_none_or(|next| next.ordinal != ordinal))
    }

    pub(super) fn locate_row(
        &mut self,
        index: usize,
        visible: work_projection::Visible,
    ) -> (usize, f32) {
        let previous = self
            .previous
            .filter(|(at, _)| *at + 1 == index)
            .map(|(_, row)| row);
        let current = Located::resolve(self.rows, visible, previous);
        self.previous = Some((index, current));
        (current.raw, self.spacing(index, current, previous))
    }

    pub fn row_with_response(
        &mut self,
        ui: &mut Ui<'_>,
        index: usize,
        visible: work_projection::Visible,
        inset: f32,
        toggle: &mut Option<u64>,
    ) -> (Option<PaintAction>, Response, usize) {
        let (position, space) = self.locate_row(index, visible);
        let (result, response) = ui
            .column()
            .w_fill()
            .pl(inset + crate::conversation_view::ROW_PAD)
            .pr(inset + crate::conversation_view::ROW_PAD)
            .pt(row_padding(visible, space))
            .children_with_response(|ui| {
                self.row_content(ui, index, visible, position, space, toggle)
            });
        (result, response, position)
    }

    pub(super) fn row_content(
        &mut self,
        ui: &mut Ui<'_>,
        index: usize,
        visible: work_projection::Visible,
        position: usize,
        space: f32,
        toggle: &mut Option<u64>,
    ) -> Option<PaintAction> {
        let projection = self.projection;
        match visible {
            work_projection::Visible::Group {
                ordinal,
                expanded,
                live,
                stats,
            } => {
                let mut opened = None;
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    // An open group shows each picture on its own step.
                    let pictures = !expanded && stats.images > 0;
                    let room = ui.available_width();
                    let line = if pictures {
                        ui.column().max_w(room - 148.)
                    } else {
                        ui.column().w_fill()
                    };
                    let steps = projection.summarized(ordinal);
                    let single = |kind| self.tools.only(steps.clone(), kind);
                    let clicked =
                        line.children(|ui| work_log::group(ui, expanded, live, stats, single));
                    if clicked {
                        *toggle = Some(ordinal);
                    }
                    if pictures {
                        opened = self.tools.group_pictures(
                            ui,
                            ordinal,
                            stats.images,
                            self.projection,
                            self.images,
                        );
                    }
                });
                opened.map(PaintAction::Picture)
            }
            work_projection::Visible::Item {
                indented, preamble, ..
            } => {
                let message = MessageRow {
                    row: &self.rows[position],
                    position,
                    preamble,
                    step: indented,
                };
                if self.special_row(ui, message) {
                    return None;
                }
                let mut action = None;
                let mut draw = |ui: &mut Ui<'_>| {
                    action = if matches!(message.row.block, Block::Tool(_)) {
                        self.tools
                            .at(message.row.ordinal)
                            .and_then(|(at, _)| {
                                self.tools
                                    .show(ui, at, self.projection, self.images, indented)
                            })
                            .map(PaintAction::Picture)
                    } else {
                        self.draw_item(ui, message)
                    };
                };
                if !indented {
                    draw(ui);
                    return action;
                }
                // Steps, thoughts and notices put their own icon on the group's line. Everything
                // else stands beside it.
                let icon = matches!(
                    message.row.block,
                    Block::Tool(_) | Block::Thought(_) | Block::Notice(..)
                );
                let step = |at: Option<usize>| {
                    matches!(
                        at.and_then(|at| projection.at(at)),
                        Some(work_projection::Visible::Item { indented: true, .. })
                    )
                };
                let (above, below) = (step(index.checked_sub(1)), step(Some(index + 1)));
                // The steps of an open group stand in one card, of which each row draws its part.
                use crate::work_header::{STEP_INSET, STEP_PAD, TEXT};
                let theme = ui.theme();
                let edge = |outer: bool| if outer { STEP_PAD } else { 0. };
                let beside = TEXT * theme.text_scale + STEP_INSET;
                // A notice has no room of its own around its line.
                let notice = matches!(message.row.block, Block::Notice(..));
                let start = if notice { STEP_INSET } else { 0. };
                crate::card_part(ui, (!above, !below), theme.surface, |ui| {
                    ui.column()
                        .w_fill()
                        .gap(0)
                        .pl(STEP_PAD + if icon { start } else { beside })
                        .pr(STEP_PAD + if icon { 0. } else { STEP_INSET })
                        .pt(edge(!above) + if icon { 0. } else { space.min(4.) })
                        .pb(edge(!below) + if icon { 0. } else { 4. })
                        .children(|ui| draw(ui));
                });
                action
            }
        }
    }

    fn special_row(&mut self, ui: &mut Ui<'_>, message: MessageRow<'_>) -> bool {
        let MessageRow { row, preamble, .. } = message;
        let content = row.block.content();
        if matches!(content, Block::TurnEnd) {
            return true;
        }
        if let Block::Answered(rows) = content {
            user_message::answered_card(ui, rows, Some((self.group, row.ordinal, row.part)));
            return true;
        }
        if let Block::From(source) = content {
            match source {
                Source::News(news) => message_source::news(ui, news, &mut self.tools),
                Source::Parent(id) => message_source::parent(ui, id, &mut self.tools),
            }
            return true;
        }
        if let Block::CodeFold(hidden) = content {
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
                self.folds.code = Some((row.ordinal, row.part));
            }
            return true;
        }
        if let Block::Note(name) = content
            && self.projection.is_user(row.ordinal)
        {
            user_message::attachment(ui, name);
            return true;
        }
        false
    }
    fn draw_item(&mut self, ui: &mut Ui<'_>, message: MessageRow<'_>) -> Option<PaintAction> {
        let row = message.row;
        if let Block::Request(id) = &row.block {
            if let Some(request) = self.requests.get(id)
                && let Some(resolution) = crate::chat::request_form(
                    ui,
                    (self.group.into(), id.clone()),
                    request,
                    self.forms,
                    !self.tools.connected
                        || self
                            .responding
                            .is_some_and(|pending| pending.contains(&request.request_id)),
                )
            {
                self.responses
                    .push((request.request_id.clone(), resolution));
            }
            return None;
        }
        if let Block::Image(picture) = &row.block
            && let Some((ordinal, index)) = picture.borrow().left_out()
        {
            let source = inline_images::Source::Embedded {
                thread: self.group.to_owned(),
                ordinal,
                index,
            };
            return crate::painting::left_out_attachment(ui, self.images, source);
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
                        (self.group, row.ordinal),
                        reasoning::Place {
                            current: self.projection.current_output(row.ordinal),
                            step: message.step,
                        },
                    )
                })
        } else {
            self.draw_message(ui, message)
        }
    }
    fn draw_message(&mut self, ui: &mut Ui<'_>, message: MessageRow<'_>) -> Option<PaintAction> {
        let MessageRow { row, preamble, .. } = message;
        let mut paint = |ui: &mut Ui<'_>| {
            ui.selection_block(
                ("conversation", self.group),
                [row.ordinal, row.part as u64, 0],
                |ui| self.selectable_content(ui, message),
            )
        };
        // Keep code, attachments, and user bubbles in the existing
        // theme without allocating a nested theme scope per row.
        let mut theme = ui.theme();
        // Inline code has the corners of its height.
        theme.radius_sm = 4.5;
        if preamble {
            theme.foreground = theme.muted_foreground;
        } else {
            let fade = match row.block.content() {
                Block::Paragraph(runs, _) if runs.metrics().heading() => 0.,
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
    fn selectable_content(
        &mut self,
        ui: &mut Ui<'_>,
        message: MessageRow<'_>,
    ) -> Option<PaintAction> {
        let MessageRow { row, preamble, .. } = message;
        if let Block::User(text) = &row.block {
            let (size, font) = crate::assets::chat_style();
            let look = if self.names_parent(message.position) {
                user_message::Look::Outlined
            } else {
                user_message::Look::Filled
            };
            let fold = (&mut *self.folds, (row.ordinal, row.part));
            return user_message::bubble_of(ui, text, size, font, Some(fold), look)
                .map(PaintAction::Link);
        }
        let line = message.code_line(self.rows);
        if !self.tools.wrap
            && let Block::Highlighted(runs) = row.block.content()
        {
            return self.unwrapped_code(ui, message, line, runs);
        }
        paint_block_sized(
            ui,
            &row.block,
            self.math,
            self.images,
            self.cwd,
            if preamble {
                crate::BlockStyle::Preamble
            } else {
                crate::BlockStyle::Message
            },
            line,
        )
    }
    /// Whether the text at this place stands below the name of the conversation that wrote it.
    fn names_parent(&self, position: usize) -> bool {
        let row = &self.rows[position];
        let first = self.rows.get(position - row.part);
        first.is_some_and(|first| {
            first.ordinal == row.ordinal && matches!(first.block, Block::From(Source::Parent(_)))
        })
    }

    /// Whether what follows this message is the answer to it. News that joined a running turn
    /// interrupts nobody.
    pub(super) fn is_answered(&self, ordinal: u64) -> bool {
        if !self.projection.is_user(ordinal) {
            return false;
        }
        let at = timeline::raw_position(self.rows, ordinal, 0);
        let news = matches!(
            self.rows.get(at).map(|row| &row.block),
            Some(Block::From(Source::News(_)))
        );
        let before = at.checked_sub(1).and_then(|at| self.rows.get(at));
        !news || before.is_none_or(|before| matches!(before.block, Block::TurnEnd))
    }

    fn unwrapped_code(
        &mut self,
        ui: &mut Ui<'_>,
        message: MessageRow<'_>,
        line: crate::CodeLine,
        runs: &[crate::document::Run],
    ) -> Option<PaintAction> {
        let MessageRow {
            row,
            position,
            preamble,
            ..
        } = message;
        let size = if preamble {
            12.
        } else {
            crate::assets::chat_style().0
        };
        let last = line == crate::CodeLine::Last;
        let mut draw_code = |ui: &mut Ui<'_>| {
            crate::code_card(ui, false, last, |ui| {
                let link = self
                    .folds
                    .unwrapped(ui, self.rows, position, runs, size, |ui| {
                        ui.column()
                            .w_fill()
                            .px(crate::painting::CODE_PAD)
                            .pb(crate::painting::under_code(line))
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
                    });
                if line == crate::CodeLine::Fading {
                    Self::fade_code(ui);
                }
                link.map(PaintAction::Link)
            })
        };
        match &row.block {
            Block::Markup { layout, .. } => {
                crate::document_view::markup(ui, layout, size, draw_code)
            }
            _ => draw_code(ui),
        }
    }
    fn fade_code(ui: &mut Ui<'_>) {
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
    fn spacing(&self, index: usize, current: Located, previous: Option<Located>) -> f32 {
        let Some(previous) = previous.or_else(|| {
            let visible = self.projection.at(index.checked_sub(1)?)?;
            Some(Located::resolve(self.rows, visible, None))
        }) else {
            return 16.;
        };
        let current_block = &self.rows[current.raw].block;
        let previous_block = &self.rows[previous.raw].block;
        self.block_spacing(current_block, previous_block, current, previous)
    }

    fn block_spacing(
        &self,
        current_block: &crate::document::Block,
        previous_block: &crate::document::Block,
        current: Located,
        previous: Located,
    ) -> f32 {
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
            // The name of a parent belongs to its words.
            if matches!(previous_block.content(), Block::From(_)) {
                return 4.;
            }
            if current_block
                .markup()
                .is_some_and(|layout| layout.before.is_some())
            {
                return 0.;
            }
            return crate::document::block_gap(previous_block, current_block);
        }
        // News has no strip of actions below it.
        if matches!(previous_block.content(), Block::From(Source::News(_))) {
            return 16.;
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
        // The actions of a sent message already keep the reply apart from it.
        if self.projection.is_user(before) {
            return 6.;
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
            (true, true) if matches!(previous, work_projection::Visible::Group { .. }) => 5.,
            (true, true) => 0.,
            (true, _) | (_, true) => 10.,
            _ => 16.,
        }
    }
}

pub(super) fn row_padding(visible: work_projection::Visible, space: f32) -> f32 {
    if matches!(
        visible,
        work_projection::Visible::Item { indented: true, .. }
    ) {
        0.
    } else {
        space
    }
}
