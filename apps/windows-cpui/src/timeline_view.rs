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
    line: crate::CodeLine,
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
        Visible::Group {
            ordinal: 1,
            live: false,
            expanded: false,
            stats: Default::default(),
        },
        item(2, 0),
    ] {
        let (ordinal, part) = visible.anchor();
        let located = Located::resolve(&rows, visible, previous);
        assert_eq!(located.raw, timeline::raw_position(&rows, ordinal, part));
        assert_eq!(located.block(&rows).is_some(), part != usize::MAX);
        previous = Some(located);
    }
    let empty = imbl::Vector::new();
    let header = Located::resolve(&empty, group, None);
    assert!(header.block(&empty).is_none());
}

impl Located {
    fn resolve(
        rows: &imbl::Vector<timeline::Row>,
        visible: work_projection::Visible,
        previous: Option<Self>,
    ) -> Self {
        let (ordinal, part) = visible.anchor();
        // A header shares the first step's location, but never its contents.
        let part = if part == usize::MAX { 0 } else { part };
        // A folded group, hidden record or jump can break the physical sequence.
        // Only advance when both parts of the next row's identity agree.
        let raw = previous
            .map(|row| match row.visible {
                work_projection::Visible::Group { expanded: true, .. } => row.raw,
                _ => row.raw + 1,
            })
            .filter(|&next| {
                rows.get(next)
                    .is_some_and(|r| (r.ordinal, r.part) == (ordinal, part))
            })
            .unwrap_or_else(|| timeline::raw_position(rows, ordinal, part));
        Self { visible, raw }
    }

    fn block<'a>(&self, rows: &'a imbl::Vector<timeline::Row>) -> Option<&'a Block> {
        match self.visible {
            work_projection::Visible::Group { .. } => None,
            work_projection::Visible::Item { .. } => Some(&rows[self.raw].block),
        }
    }
}

// CPUI document selections use window-wide keys, independent of the surrounding widget scope.
pub(crate) type Document<'a> = (&'static str, u64, &'a str);

pub(crate) fn main_document(thread: &str) -> Document<'_> {
    ("conversation", crate::instance::scope(), thread)
}

pub(crate) fn child_document(thread: &str) -> Document<'_> {
    ("child-conversation", crate::instance::scope(), thread)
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
    pub document: Document<'a>,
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

    /// The space that a row begins with, which depends on the one before it.
    pub(super) fn space_above(&self, index: usize) -> f32 {
        self.projection.at(index).map_or(0., |visible| {
            let current = Located::resolve(self.rows, visible, None);
            row_padding(visible, self.spacing(index, current, None))
        })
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
                    // Tools::only names kinds 0–2. Web and image counts need no tool scan.
                    let steps = std::cell::LazyCell::new(|| projection.summarized(ordinal));
                    let single = |kind| match kind {
                        0..=2 => self.tools.only((*steps).clone(), kind),
                        _ => None,
                    };
                    // The disclosure fills the width left by the actual thumbnails and count.
                    let revision = self.tools.summary_revision;
                    if work_log::group(ui, expanded, live, stats, revision, single) {
                        *toggle = Some(ordinal);
                    }
                    if !expanded && stats.images > 0 {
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
                let row = &self.rows[position];
                let tool = matches!(row.block, Block::Tool(_));
                if tool && !indented && self.tools.is_card(row.ordinal) {
                    // The first of several in a row shows the cards of all of them.
                    let previous = index.checked_sub(1).and_then(|at| self.agent_at(at));
                    if previous.is_none() {
                        let rest = (index + 1..).map_while(|at| self.agent_at(at));
                        let run: Vec<_> = std::iter::once(row.ordinal).chain(rest).collect();
                        self.tools.cards(ui, &run, projection);
                    }
                    return None;
                }
                let highlighted = matches!(row.block.content(), Block::Highlighted(_));
                let next = if indented && preamble || highlighted {
                    self.rows
                        .get(position + 1)
                        .filter(|other| other.ordinal == row.ordinal)
                        .map(|other| &other.block)
                } else {
                    None
                };
                let message = MessageRow {
                    row,
                    position,
                    preamble,
                    step: indented,
                    line: if highlighted {
                        crate::CodeLine::before(next)
                    } else {
                        crate::CodeLine::Inside
                    },
                };
                let slot = tool.then(|| self.tools.at(message.row.ordinal)).flatten();
                let cutoff = self.tools.unobserved_before;
                let mut action = None;
                let mut draw = |ui: &mut Ui<'_>| {
                    action = if tool {
                        slot.and_then(|(at, _)| {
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
                let above = row.part > 0 || step(index.checked_sub(1));
                let below = next.is_some() || step(Some(index + 1));
                // Rows of a code block or table draw adjoining pieces of the same frame.
                let joined = matches!(
                    next.map(Block::content),
                    Some(
                        Block::Highlighted(_)
                            | Block::CodeFold(_)
                            | Block::CodeEnd
                            | Block::Table(_, false)
                    )
                );
                // Each virtual row paints only its own portion of the timeline.
                // Reuse the header lookup for the dot, including the stale-turn cutoff.
                use crate::work_header::{STEP_INSET, TEXT};
                let scale = ui.theme().text_scale;
                let beside = TEXT * scale + STEP_INSET;
                let start = if matches!(message.row.block, Block::Notice(..)) {
                    STEP_INSET
                } else {
                    0.
                };
                let status = slot.map(|(_, s)| (s, work_log::is_running(s, row.ordinal, cutoff)));
                ui.column()
                    .w_fill()
                    .gap(0)
                    .pl(16. * scale + if icon { start } else { beside })
                    .pr(if icon { 0. } else { STEP_INSET })
                    .pt(if icon { 0. } else { space.min(4.) })
                    .pb(if icon || joined { 0. } else { 4. })
                    .children(|ui| {
                        crate::work_header::rail(ui, above, below, icon, status);
                        draw(ui);
                    });
                action
            }
        }
    }

    fn agent_at(&self, index: usize) -> Option<u64> {
        match self.projection.at(index)? {
            work_projection::Visible::Item {
                ordinal,
                indented: false,
                ..
            } if self.tools.is_card(ordinal) => Some(ordinal),
            _ => None,
        }
    }

    fn special_row(&mut self, ui: &mut Ui<'_>, message: MessageRow<'_>) -> bool {
        let MessageRow { row, preamble, .. } = message;
        let content = row.block.content();
        if matches!(content, Block::TurnEnd) {
            return true;
        }
        if let Block::Answered(rows) = content {
            user_message::answered_card(ui, rows, Some((self.document, row.ordinal, row.part)));
            return true;
        }
        if let Block::From(source) = content {
            match source {
                Source::News(news) => message_source::news(ui, news, &mut self.tools),
                Source::Parent(id) => message_source::parent(ui, id, &mut self.tools),
            }
            return true;
        }
        if let Block::CodeFold(_) = content {
            let size = if preamble {
                12.
            } else {
                crate::assets::chat_style().0
            };
            if crate::code_fold_row(ui, &row.block, size) == Some(true) {
                self.folds.code = Some((row.ordinal, row.part));
            }
            return true;
        }
        if let Block::Note(name) = content
            && self.projection.is_user(row.ordinal)
        {
            if let Some(lines) = crate::painting::quoted_history(name) {
                crate::painting::handoff(ui, lines, self.tools.agents);
            } else {
                user_message::attachment(ui, name);
            }
            return true;
        }
        false
    }
    fn draw_item(&mut self, ui: &mut Ui<'_>, message: MessageRow<'_>) -> Option<PaintAction> {
        if self.special_row(ui, message) {
            return None;
        }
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
                    let action = thought.show(
                        ui,
                        self.math,
                        self.images,
                        self.cwd,
                        (self.document, row.ordinal),
                        reasoning::Place {
                            current: self.projection.current_output(row.ordinal),
                            step: message.step,
                        },
                    );
                    if let Some(part) = thought.fold.take() {
                        self.folds.code = Some((row.ordinal, part));
                    }
                    action
                })
        } else {
            self.draw_message(ui, message)
        }
    }
    fn draw_message(&mut self, ui: &mut Ui<'_>, message: MessageRow<'_>) -> Option<PaintAction> {
        let MessageRow { row, preamble, .. } = message;
        let mut paint = |ui: &mut Ui<'_>| {
            ui.selection_block(self.document, [row.ordinal, row.part as u64, 0], |ui| {
                self.selectable_content(ui, message)
            })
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
        if !self.tools.wrap
            && let Block::Highlighted(runs) = row.block.content()
        {
            return self.unwrapped_code(ui, message, runs);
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
            message.line,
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
        // News occupies exactly one row. A multipart user message can be recognized by any part.
        let previous = self
            .previous
            .as_ref()
            .filter(|(_, row)| row.visible.anchor().0 == ordinal);
        let at = previous.map_or_else(
            || timeline::raw_position(self.rows, ordinal, 0),
            |(_, row)| row.raw,
        );
        if !matches!(self.rows[at].block, Block::From(Source::News(_))) {
            return true;
        }
        // News may arrive before the first reply, or after the speaker is already visible.
        let index = previous.map_or_else(|| self.projection.position(ordinal, 0), |(at, _)| *at);
        for at in (0..index).rev() {
            let Some(work_projection::Visible::Item { ordinal, part, .. }) = self.projection.at(at)
            else {
                return false;
            };
            let raw = timeline::raw_position(self.rows, ordinal, part);
            match self.rows[raw].block {
                Block::From(Source::News(_)) => continue,
                Block::TurnEnd => return true,
                _ => return self.projection.is_user(ordinal),
            }
        }
        true
    }

    fn unwrapped_code(
        &mut self,
        ui: &mut Ui<'_>,
        message: MessageRow<'_>,
        runs: &[crate::document::Run],
    ) -> Option<PaintAction> {
        let MessageRow {
            row,
            position,
            preamble,
            line,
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
        let current_block = current.block(self.rows);
        let previous_block = previous.block(self.rows);
        let (current, previous) = (current.visible, previous.visible);
        let ordinal = current.anchor().0;
        let before = previous.anchor().0;
        if ordinal == before
            && let (Some(current_block), Some(previous_block)) = (current_block, previous_block)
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
        let current_block = current_block.map(Block::content);
        let previous_block = previous_block.map(Block::content);
        // News has no strip of actions below it.
        if matches!(previous_block, Some(Block::From(Source::News(_)))) {
            return 16.;
        }
        // Only echoed answers have a user action strip. A resolved request stands alone.
        if matches!(previous_block, Some(Block::Answered(_))) && self.projection.is_user(before) {
            return 0.;
        }
        if matches!(current_block, Some(Block::TurnEnd)) {
            return 6.;
        }
        if matches!(previous_block, Some(Block::TurnEnd)) || self.projection.is_user(ordinal) {
            return 24.;
        }
        // The actions of a sent message already keep the reply apart from it.
        if self.projection.is_user(before) {
            return 6.;
        }
        let work = |visible: work_projection::Visible, block: Option<&Block>| {
            matches!(
                visible,
                work_projection::Visible::Group { .. }
                    | work_projection::Visible::Item { indented: true, .. }
            ) || matches!(
                block,
                Some(Block::Tool(_) | Block::Thought(_) | Block::Note(_) | Block::Notice(..))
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

#[cfg(test)]
mod tests {
    use crate::{Conversation, assets, render_tests, test_driver::Driver};
    use arco_proto::{ChildTurn, ChildTurnResult, ContentBlock, Item, ItemKind, MessageSource};
    use cpui::{
        Ui,
        accesskit::{Node, NodeId, Rect, Role},
    };

    struct Page(Conversation);

    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            assets::set_current(&self.0.product.prefs, false);
            ui.column().fill().children(|ui| self.0.conversation(ui));
        }
    }

    fn draw(items: impl IntoIterator<Item = ItemKind>) -> Driver<Page> {
        let mut app = render_tests::conversation_fixture();
        app.timeline = Default::default();
        app.product.agents.clear();
        for (ordinal, kind) in (1..).zip(items) {
            app.timeline.set(Item {
                id: ordinal.to_string(),
                ordinal,
                ts: None,
                turn_id: None,
                kind,
            });
        }
        app.timeline.projection.expand(1);
        let mut d = Driver::with_size(Page(app), 900., 1000.);
        for _ in 0..4 {
            d.frame();
        }
        d
    }

    fn answer(text: &str) -> ItemKind {
        ItemKind::AgentMessage {
            text: text.into(),
            streaming: false,
        }
    }

    fn labels<'a>(nodes: &'a [(NodeId, Node)], text: &'a str) -> impl Iterator<Item = Rect> + 'a {
        nodes
            .iter()
            .filter(move |(_, node)| node.value() == Some(text))
            .filter_map(|(_, node)| node.bounds())
    }

    #[test]
    fn folded_summary_uses_the_room_left_by_its_thumbnails() {
        let tool = |name: &str, file: &str| {
            ItemKind::ToolCall(
                serde_json::from_value(serde_json::json!({
                    "callId": file, "kind": "read", "name": name, "title": file,
                    "status": "completed", "content": [], "locations": [{"path": file}],
                    "childThreadIds": []
                }))
                .unwrap(),
            )
        };
        let prompt = ItemKind::user(vec![ContentBlock::Text {
            text: "Inspect".into(),
        }]);
        let mut d = draw([
            prompt.clone(),
            tool("read", "first.rs"),
            tool("imageView", "one.png"),
            prompt,
            tool("read", "second.rs"),
            tool("imageView", "two.png"),
            tool("imageView", "three.png"),
            tool("imageView", "four.png"),
        ]);
        d.r = cpui::Offscreen::new(390., 800., 1.).unwrap();
        for _ in 0..4 {
            d.frame();
        }
        let nodes = d.nodes();
        let width = |file: &str| {
            nodes
                .iter()
                .find(|(_, n)| {
                    n.is_expanded() == Some(false) && n.label().is_some_and(|s| s.contains(file))
                })
                .unwrap()
                .1
                .bounds()
                .unwrap()
                .width()
        };
        // Two extra 38 px tiles, each with a 4 px gap.
        assert!((width("first.rs") - width("second.rs") - 84.).abs() < 2.);
    }

    #[test]
    fn resolved_question_without_user_actions_keeps_the_reply_gap() {
        let request = serde_json::from_value(serde_json::json!({
            "requestId": "ask", "title": "Question",
            "body": {"type": "questions", "questions": [{
                "id": "q", "text": "Where?", "choices": [],
                "multiSelect": false, "allowFreeText": true
            }]},
            "resolution": {"type": "answered", "answers": {"q": ["Here"]}}
        }))
        .unwrap();
        let d = draw([ItemKind::Request(request), answer("Continuing")]);
        let nodes = d.nodes();
        let answer = labels(&nodes, "Here").next().unwrap();
        let reply = labels(&nodes, "Continuing").next().unwrap();
        // The card's 12 px bottom inset, then the 16 px message gap.
        assert!(
            (reply.y0 - answer.y1 - 28.).abs() < 2.,
            "{answer:?} {reply:?}"
        );
    }

    #[test]
    fn expanded_preamble_keeps_code_and_table_frames_unbroken() {
        let code = "other line\n".repeat(28);
        let d = draw([
            answer(&format!(
                "```text\nfirst line\nsecond line\n{code}```\n\n| Head |\n| --- |\n| Row A |\n| Row B |"
            )),
            ItemKind::Reasoning {
                text: "Checking".into(),
                streaming: false,
            },
            answer("Done"),
        ]);
        let nodes = d.nodes();
        let line = |name: &str| labels(&nodes, name).next().unwrap();
        let (first, second) = (line("first line"), line("second line"));
        let more = assets::text(&d.app.0.product.prefs, "files.more");
        let fold = d.node(Role::Button, &more).bounds().unwrap();
        assert!((first.x0 - fold.x0).abs() < 16., "{first:?} {fold:?}");
        assert!((second.y0 - first.y1).abs() < 3., "{first:?} {second:?}");
        let (a, b) = (line("Row A"), line("Row B"));
        // Two 6.5 px cell insets and the shared 1 px divider.
        assert!((b.y0 - a.y1 - 14.).abs() < 2., "{a:?} {b:?}");
    }

    #[test]
    fn child_news_before_and_during_a_reply_keeps_one_speaker() {
        let prompt = ItemKind::user(vec![ContentBlock::Text {
            text: "Prompt".into(),
        }]);
        let news = ItemKind::UserMessage {
            content: Vec::new(),
            from: Some(MessageSource::Arco {
                children: vec![ChildTurn {
                    thread_id: "pi:child".into(),
                    turn: None,
                    result: ChildTurnResult::Ended,
                }],
            }),
        };
        let d = draw([prompt, news.clone(), answer("First"), news, answer("Last")]);
        let nodes = d.nodes();
        let y = |name: &str| labels(&nodes, name).next().unwrap().y0;
        let (prompt, first, last) = (y("Prompt"), y("First"), y("Last"));
        let mut names = labels(&nodes, "codex").filter(|r| r.y0 > prompt && r.y0 < last);
        assert!(names.next().is_some_and(|r| r.y0 < first));
        assert!(names.next().is_none());
    }
}
