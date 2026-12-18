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

/// The same physical row is used for status checks, selection and painting.
#[derive(Clone, Copy)]
struct MessageRow<'a> {
    row: &'a timeline::Row,
    position: usize,
    preamble: bool,
}

impl MessageRow<'_> {
    fn code_line(
        &self,
        rows: &imbl::Vector<timeline::Row>,
        projection: &work_projection::Projection,
    ) -> crate::CodeLine {
        let near = |at: usize| {
            rows.get(at)
                .filter(|other| other.ordinal == self.row.ordinal)
                .map(|other| &other.block)
        };
        let at = self.position;
        match self.row.block.content() {
            Block::Highlighted(_) => crate::CodeLine::before(near(at + 1)),
            Block::Live(_) if !projection.current_output(self.row.ordinal) => {
                crate::CodeLine::Quiet
            }
            Block::Live(_) => crate::CodeLine::of(
                at.checked_sub(1).and_then(near),
                &self.row.block,
                near(at + 1),
                near(at + 2),
            ),
            _ => crate::CodeLine::Inside,
        }
    }
}

#[test]
fn old_partial_reply_stops_scheduling_caret_frames() {
    use arco_proto::{Item, ItemKind};
    use cpui::{App, Context, Offscreen, Theme};
    struct Page(timeline::Timeline);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            // Paint the same stale row even when new messages arrive below it.
            let row = &self.0.rows[0];
            let message = MessageRow {
                row,
                position: 0,
                preamble: false,
            };
            paint_block_sized(
                ui,
                &row.block,
                &mut Math::default(),
                &mut inline_images::Images::default(),
                "",
                crate::BlockStyle::Message,
                message.code_line(&self.0.rows, &self.0.projection),
            );
        }
    }
    let partial = |ordinal| Item {
        id: format!("reply-{ordinal}"),
        ordinal,
        turn_id: None,
        ts: None,
        kind: ItemKind::AgentMessage {
            text: "unfinished".into(),
            streaming: true,
        },
    };
    let mut page = Page(timeline::Timeline::default());
    page.0.set(partial(1));
    let mut ctx = Context::new(Theme::light());
    let mut target = Offscreen::new(360., 100., 1.).unwrap();
    page.0.projection.set_running(true);
    assert!(ctx.frame(&mut target, &mut page).wake.is_some());
    page.0.projection.set_running(false);
    assert!(ctx.frame(&mut target, &mut page).wake.is_none());
    page.0.set(partial(2));
    page.0.projection.set_running(true);
    assert!(ctx.frame(&mut target, &mut page).wake.is_none());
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
            .pl(inset + 20.)
            .pr(inset + 24.)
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
        match visible {
            work_projection::Visible::Group {
                ordinal,
                expanded,
                live,
                stats,
            } => {
                if work_log::group(ui, expanded, live, stats) {
                    *toggle = Some(ordinal);
                }
                None
            }
            work_projection::Visible::Item {
                indented, preamble, ..
            } => {
                let message = MessageRow {
                    row: &self.rows[position],
                    position,
                    preamble,
                };
                if self.special_row(ui, message) {
                    return None;
                }
                if matches!(message.row.block, Block::Tool(_) | Block::Image(_))
                    && let Some((pictures, more)) = self.projection.thumbnails(message.row.ordinal)
                {
                    let mut action = None;
                    ui.row().gap(4).items_center().children(|ui| {
                        for ordinal in pictures.into_iter().flatten() {
                            let position = timeline::raw_position(self.rows, ordinal, 0);
                            let row = &self.rows[position];
                            let clicked = ui.key(ordinal, |ui| {
                                if matches!(row.block, Block::Tool(_)) {
                                    let (at, _) = self.tools.at(ordinal)?;
                                    self.tools
                                        .show(ui, at, self.projection, self.images)
                                        .map(PaintAction::Picture)
                                } else {
                                    self.draw_item(
                                        ui,
                                        MessageRow {
                                            row,
                                            position,
                                            preamble: false,
                                        },
                                    )
                                }
                            });
                            if clicked.is_some() {
                                action = clicked;
                            }
                        }
                        if let Some((start, count)) = more {
                            let label = if count == 0 {
                                crate::assets::t("item.showLess").to_owned()
                            } else {
                                format!("+{count}")
                            };
                            if ui.button(label).small().ghost().clicked() {
                                *toggle = Some(start);
                            }
                        }
                    });
                    return action;
                }
                if matches!(message.row.block, Block::Tool(_)) {
                    let (at, status) = self.tools.at(message.row.ordinal)?;
                    let marker = indented.then(|| {
                        let linked = |n| {
                            matches!(
                                self.projection.at(n),
                                Some(work_projection::Visible::Item { indented: true, .. })
                            )
                        };
                        (status, index > 0 && linked(index - 1), linked(index + 1))
                    });
                    return Self::with_indent(
                        ui,
                        indented,
                        if indented { 0. } else { space },
                        marker,
                        |ui| {
                            self.tools
                                .show(ui, at, self.projection, self.images)
                                .map(PaintAction::Picture)
                        },
                    );
                }
                Self::with_indent(ui, indented, space, None, |ui| self.draw_item(ui, message))
            }
        }
    }

    fn with_indent(
        ui: &mut Ui<'_>,
        indented: bool,
        space: f32,
        marker: Option<(arco_proto::ToolStatus, bool, bool)>,
        mut draw: impl FnMut(&mut Ui<'_>) -> Option<PaintAction>,
    ) -> Option<PaintAction> {
        let mut action = None;
        if indented {
            let room = (ui.available_width() - 21.).max(1.);
            ui.row().w_fill().gap(5).items_stretch().children(|ui| {
                step_marker(ui, marker);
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
        action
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
        // Generated image data belongs on the assistant side. User image
        // attachments keep their existing right-aligned bubble.
        if let Block::Image(picture) = &row.block
            && !self.projection.is_user(row.ordinal)
        {
            let clicked =
                inline_images::thumbnail(ui, picture, crate::assets::t("native.previewImage"));
            self.images.observe(
                (row.ordinal, row.part),
                work_projection::images::Kind::Generated,
                picture,
            );
            return clicked.then(|| PaintAction::Picture(picture.clone()));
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
                        self.projection.current_output(row.ordinal),
                    )
                })
        } else {
            let action = self.draw_message(ui, message);
            if let Block::InlineImage { path, .. } = row.block.content() {
                self.images
                    .observe_reply((row.ordinal, row.part), self.cwd, path);
            }
            action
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
    fn selectable_content(
        &mut self,
        ui: &mut Ui<'_>,
        message: MessageRow<'_>,
    ) -> Option<PaintAction> {
        let MessageRow { row, preamble, .. } = message;
        if let Block::User(text) = &row.block {
            let (size, font) = crate::assets::chat_style();
            let fold = (&mut *self.folds, (row.ordinal, row.part));
            return user_message::bubble(ui, text, size, font, Some(fold)).map(PaintAction::Link);
        }
        let line = message.code_line(self.rows, self.projection);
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

// The rail occupies a fixed gutter, including beside expanded output.
// Absolute segments stretch to the actual row height without measuring text.
fn step_marker(ui: &mut Ui<'_>, marker: Option<(arco_proto::ToolStatus, bool, bool)>) {
    use arco_proto::ToolStatus;
    let theme = ui.theme();
    let line = theme.accent.mix(theme.background, 0.71);
    ui.column().w(16).children(|ui| {
        let Some((status, above, below)) = marker else {
            ui.column()
                .absolute()
                .left(7.5)
                .inset_y(0)
                .w(1)
                .bg(line)
                .children(|_| {});
            return;
        };
        let center = crate::work_header::TOOL_HEIGHT * theme.text_scale * 0.5;
        let ink = match status {
            ToolStatus::Failed => crate::work_header::token("errorForeground"),
            ToolStatus::Pending => crate::work_header::token("warningForeground"),
            ToolStatus::Cancelled => theme.muted_foreground,
            ToolStatus::InProgress => crate::work_header::activity_color(ui),
            ToolStatus::Completed => {
                crate::work_header::activity_color(ui).mix(theme.background, 0.42)
            }
        };
        if above {
            ui.column()
                .absolute()
                .left(7.5)
                .top(0)
                .w(1)
                .h(center - 5.)
                .bg(line)
                .children(|_| {});
        }
        ui.column()
            .absolute()
            .left(4.5)
            .top(center - 3.5)
            .size(7, 7)
            .rounded(3.5)
            .bg(ink)
            .children(|_| {});
        if below {
            ui.column()
                .absolute()
                .left(7.5)
                .top(center + 5.)
                .bottom(0)
                .w(1)
                .bg(line)
                .children(|_| {});
        }
    });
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
