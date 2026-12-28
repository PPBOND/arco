use super::{scroll::Asked, *};
use crate::{
    continuity::{Past, PastRow, Said},
    reading::{Leads, Spot},
};

/// How tall the line is that names the model of the messages below it.
pub(super) const NAME: f32 = 36.;

fn model_line(ui: &mut Ui<'_>, name: &str, inset: f32) {
    let height = NAME * ui.theme().text_scale;
    let line = ui.row().w_fill().h(height).px(inset + ROW_PAD);
    line.items_center().gap(10).children(|ui| {
        ui.text(name).muted().text_size(12.).truncate();
        ui.separator();
    });
}

fn handoff_marker(ui: &mut Ui<'_>, inset: f32, agent: &str, name: &str, zh: bool) {
    let theme = ui.theme();
    let icon = assets::icon_color_at(ui, agent, true, theme.foreground, 14.);
    let line = |ui: &mut Ui<'_>| {
        ui.column().w_fill().h(1).bg(theme.border).children(|_| {});
    };
    ui.row()
        .w_fill()
        .px(inset)
        .py(14)
        .items_center()
        .gap(10)
        .children(|ui| {
            line(ui);
            ui.image(&icon).size(14, 14);
            ui.text(if zh {
                format!("{name} 已接手")
            } else {
                format!("{name} took over")
            })
            .text_size(12.)
            .muted()
            .truncate();
            line(ui);
        });
}

fn thread_directory<'a>(
    thread: &'a Option<arco_proto::ThreadSummary>,
    fallback: &'a str,
) -> &'a str {
    thread
        .as_ref()
        .and_then(|thread| thread.cwd.as_deref())
        .unwrap_or(fallback)
}
// A new list has no measured rows. Sample at most a screenful of blocks
// without traversing the whole history or measuring strings a second time.
fn tail_estimate(rows: &imbl::Vector<crate::timeline::Row>) -> i32 {
    use crate::document::Block;
    let mut compact = 0;
    let mut prose = 0;
    let mut structured = false;
    for row in rows.iter().rev().take(12) {
        if let Some(layout) = row.block.markup() {
            structured |= !layout.markers.is_empty() || layout.table.is_some();
        }
        match row.block.content() {
            Block::Highlighted(_) | Block::CodeHeader(..) | Block::CodeEnd => compact += 1,
            Block::Table(..) => structured = true,
            Block::Paragraph(runs, _) => {
                // Byte lengths are already stored. Bound work even on link-heavy paragraphs.
                if runs.iter().take(8).map(|run| run.text.len()).sum::<usize>() >= 96 {
                    prose += 1;
                }
            }
            Block::User(text) if text.len() >= 96 => prose += 1,
            _ => {}
        }
    }
    if compact >= 5 || (!structured && prose < 2) {
        40
    } else if structured || compact > 0 {
        72
    } else {
        96
    }
}

struct RowPainter<'a> {
    view: timeline_view::View<'a>,
    snapshot_ready: bool,
    /// The view follows the newest message.
    at_end: bool,
    picture: &'a mut Option<crate::inline_images::Opening>,
    actions: &'a history_actions::Index,
    caps: history_actions::Caps,
    arrivals: &'a fade::Arrivals,
    clicked_link: &'a mut Option<String>,
    message_action: &'a mut Option<history_actions::Action>,
    group_toggle: &'a mut Option<u64>,
    changes: &'a mut Option<crate::turn_changes::Dialog>,
    review: &'a mut Option<crate::workspace::turn::Review>,
    grown: &'a mut crate::inline_images::Grown,
    local: bool,
    /// The turn's own line follows the last row.
    working: bool,
}

impl Conversation {
    pub(super) fn conversation_rows(
        &mut self,
        ui: &mut Ui<'_>,
        viewport: &Viewport,
        leads: &mut Leads,
        events: &mut FrameActions,
    ) -> (cpui::Response, Asked) {
        let outgoing = if self.outgoing_shown() {
            self.product
                .composer
                .outgoing
                .get(&self.selected)
                .map(|sent| {
                    (
                        sent.preview.as_str(),
                        sent.attachments,
                        !self.product.pending_sends.contains(&self.selected),
                    )
                })
        } else {
            None
        };
        let caps = self.history_caps();
        let local = self.changes_allowed();
        let cwd = thread_directory(&self.product.thread, &self.product.cwd);
        let group = self.selected.as_str();
        let tools = work_log::Tools {
            summary_revision: self.timeline.tool_summary_key(),
            tools: &mut self.timeline.tools,
            rows: &self.timeline.tool_rows,
            disclosures: &mut self.product.tools.disclosures,
            loads: &mut self.product.tools.loads,
            requests: &mut events.tool_requests,
            selected: group,
            connected: self.product.connected,
            cwd,
            wrap: self.product.prefs["codeWrap"] != false,
            open_file: &mut events.editor_path,
            catalog: &self.catalog,
            catalog_ids: &self.product.catalogue.ids,
            chosen: &mut events.child_action,
            active_child: Some(&self.child.id),
            agents: &self.product.agents,
            unobserved_before: work_log::cutoff(
                self.product.thread.as_ref(),
                self.timeline.last_end,
            ),
        };
        let view = timeline_view::View {
            previous: None,
            projection: &self.timeline.projection,
            requests: &self.timeline.requests,
            forms: &mut self.product.composer.question_drafts,
            responses: &mut events.responses,
            responding: None,
            rows: &self.timeline.rows,
            thoughts: &mut self.timeline.thoughts,
            thought_rows: &self.timeline.thought_rows,
            folds: &mut self.timeline.user_folds,
            tools,
            math: &mut self.math,
            images: &mut self.inline_images,
            cwd,
            group,
            document: timeline_view::main_document(group),
        };
        let mut painter = RowPainter {
            view,
            snapshot_ready: self.snapshot_ready,
            at_end: self.restore.is_none() && !self.bookmarks.contains_key(group),
            picture: &mut events.picture,
            actions: &self.timeline.actions,
            caps,
            arrivals: &self.arrivals,
            clicked_link: &mut events.clicked_link,
            message_action: &mut events.message_action,
            group_toggle: &mut events.group_toggle,
            changes: &mut self.product.dialogs.changes,
            review: &mut events.review,
            grown: &mut events.grown,
            local,
            working: viewport.working,
        };
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        let past = &self.product.continuity.past;
        let options = &self.product.options;
        painter.show(ui, viewport, leads, (past, options), zh, outgoing)
    }
}
impl RowPainter<'_> {
    fn show(
        &mut self,
        ui: &mut Ui<'_>,
        viewport: &Viewport,
        leads: &mut Leads,
        (past, options): (&Past, &[arco_proto::ConfigOption]),
        zh: bool,
        outgoing: Option<(&str, usize, bool)>,
    ) -> (cpui::Response, Asked) {
        let Viewport {
            trim,
            past: earlier,
            native_more,
            items,
            inset,
            ..
        } = *viewport;
        let projection = self.view.projection;
        let mut asked = Asked::default();
        // A page of hidden items has no native row to host the load or retry button.
        let outgoing_at = items + usize::from(viewport.line(items).is_some());
        let scale = ui.theme().text_scale;
        // An opaque viewport lets CPUI reuse lines shifted by a whole pixel.
        let style = cpui::Style::column()
            .fill()
            .w(cpui::Sizing::Percent(1.))
            .bg(ui.theme().background);
        // Keep the estimate stable across layout passes, older-page prepends
        // and streaming deltas. Measured heights still take precedence.
        // A partial page can still have a completely different tail. A reader who is further up
        // keeps the one they have: the rows above them that are not measured yet hang on it.
        let estimate = ui.local_mut(
            "history-row-height",
            || None,
            |kept| match kept {
                Some(known) => *known,
                None if !self.at_end => *kept.insert(40),
                None if self.snapshot_ready => *kept.insert(tail_estimate(self.view.rows)),
                None => 40,
            },
        );
        let current = |at| {
            let visible = projection.at(at).unwrap();
            let (ordinal, part) = visible.anchor();
            (Spot::Item(ordinal, part), visible)
        };
        let list = ui
            .list(outgoing_at + usize::from(outgoing.is_some()))
            .estimated_row_height(estimate)
            .style(style)
            .stick_to_end()
            .row_key(|i| {
                if i == outgoing_at {
                    (4u8, 0u64, 0usize, 0usize)
                } else if i == items {
                    (3, 0, 0, 0)
                } else if let Some(index) = earlier.checked_sub(i + 1) {
                    past.spot(index).unwrap().key()
                } else {
                    current(i - earlier + trim).0.key()
                }
            })
            .show(|ui, i| {
                if i == outgoing_at
                    && let Some(outgoing) = outgoing
                {
                    crate::user_message::outgoing(ui, inset, outgoing, false, true, zh);
                    return;
                }
                let line = viewport.line(i);
                let (lead, speaker) = viewport.lead(past, i, scale);
                let name = speaker.map(|speaker| speaker.name(self.view.tools.agents, options));
                let older = i == earlier && native_more;
                let mut above = |ui: &mut Ui<'_>| {
                    if let Some(line) = line {
                        let (clicked, bar) = ui
                            .column()
                            .w_fill()
                            .children_with_response(|ui| line.show(ui, zh));
                        asked.pressing |= bar.pressed();
                        asked.older |= older && clicked;
                        asked.past |= !older && clicked;
                    }
                    if let Some(name) = &name {
                        model_line(ui, name, inset);
                    }
                };
                if i == items {
                    return above(ui);
                }
                asked.gap |= older;
                if let Some(index) = earlier.checked_sub(i + 1) {
                    let (row, part) = past.row(index).unwrap();
                    let (segment, number) = row.id();
                    let spot = Spot::Past(segment, number, part);
                    leads.row(ui, i, (spot, lead, 0.), above, |ui| {
                        self.past_row(ui, (past, row, part), inset, zh);
                        if index == 0 {
                            let agent = self.view.group.split(':').next().unwrap_or_default();
                            let mut agents = self.view.tools.agents.iter();
                            let name = agents.find(|a| a.id == agent);
                            let name = name.map_or(agent, |a| a.name.as_str());
                            handoff_marker(ui, inset, agent, name, zh);
                        }
                    });
                } else {
                    let at = i - earlier + trim;
                    let (spot, visible) = current(at);
                    let starts = self.answers(at, visible);
                    let (position, space) = self.view.locate_row(at, visible);
                    let padding = timeline_view::row_padding(visible, space);
                    let own = padding + if starts { SPEAKER } else { 0. };
                    let last = i + 1 == items && outgoing.is_none();
                    leads.row(ui, i, (spot, lead, own), above, |ui| {
                        self.content(ui, (at, visible), (position, space), inset, starts, last);
                    });
                }
                let by = self.view.images.grown();
                if by != 0. {
                    self.grown.push((i, by));
                }
            });
        (list, asked)
    }

    /// Draws one part of a message of an earlier session. Only an answer has several.
    fn past_row(
        &mut self,
        ui: &mut Ui<'_>,
        (past, row, part): (&Past, &PastRow, usize),
        inset: f32,
        zh: bool,
    ) {
        let (first, last) = (part == 0, part + 1 == row.lines());
        ui.column()
            .w_fill()
            .pl(inset + crate::conversation_view::ROW_PAD)
            .pr(inset + crate::conversation_view::ROW_PAD)
            .pt(if first { 8. } else { 0. })
            .pb(if last { 8. } else { 0. })
            .gap(0)
            .children(|ui| {
                match &row.said {
                    Said::Note(text) => {
                        ui.text(text).text_sm().muted().w_fill().selectable();
                    }
                    Said::User(text) => {
                        let link = past.with_user_spans(row, text, |spans| {
                            crate::user_message::past_bubble(ui, text, spans)
                        });
                        if let Some(link) = link {
                            *self.clicked_link = Some(link);
                        }
                    }
                    Said::Answer {
                        text,
                        blocks,
                        unverified,
                    } => {
                        if *unverified && first {
                            ui.text(if zh {
                                "历史回复 · 未核实"
                            } else {
                                "Unverified historical reply"
                            })
                            .text_size(12.)
                            .muted();
                        }
                        // A selection stays while its ends are out of view, and is copied from
                        // the blocks. It ends with the answer.
                        let group = ("past", self.view.group, row.id());
                        if let Some(block) = blocks.get(part) {
                            if !first && !block.markup().is_some_and(|m| m.before.is_some()) {
                                let gap = crate::document::block_gap(&blocks[part - 1], block);
                                if gap > 0. {
                                    ui.column().h(gap).children(|_| {});
                                }
                            }
                            let action = ui.selection_block(group, [0, part as u64, 0], |ui| {
                                crate::paint_block(
                                    ui,
                                    block,
                                    self.view.math,
                                    self.view.images,
                                    self.view.cwd,
                                )
                            });
                            self.paint_action(action);
                        }
                        if let Some(range) = ui.take_selection_copy(group) {
                            let selected = crate::Timeline::selected_blocks(blocks, range);
                            if !selected.is_empty() {
                                ui.copy_text(selected);
                            }
                        }
                        if last && assets::button(ui, "copy", assets::t("common.copy")) {
                            ui.copy_text(text);
                        }
                    }
                }
            });
    }

    /// The first row after a message names the agent that answers it.
    fn answers(&self, index: usize, visible: work_projection::Visible) -> bool {
        let (ordinal, part) = visible.anchor();
        // Continuation blocks follow another part of this same item.
        matches!(part, 0 | usize::MAX)
            && !self.view.projection.is_user(ordinal)
            && index
                .checked_sub(1)
                .and_then(|at| self.view.projection.at(at))
                .is_some_and(|previous| self.view.is_answered(previous.anchor().0))
    }

    fn content(
        &mut self,
        ui: &mut Ui<'_>,
        (index, visible): (usize, work_projection::Visible),
        (position, space): (usize, f32),
        inset: f32,
        starts: bool,
        last: bool,
    ) {
        let projection = self.view.projection;
        let ordinal = visible.anchor().0;
        let footer = self.view.ends_message(visible, position);
        let arrived = self.arrivals.opacity(ui, ordinal);
        let padding = timeline_view::row_padding(visible, space);
        let draw = |ui: &mut Ui<'_>| {
            if starts {
                speaker(ui, &self.view);
            }
            if matches!(visible, work_projection::Visible::Item { .. })
                && matches!(
                    self.view.rows[position].block,
                    crate::document::Block::TurnEnd
                )
            {
                crate::turn_changes::card(
                    ui,
                    &mut self.view,
                    ordinal,
                    self.changes,
                    self.local,
                    self.review,
                );
                return None;
            }
            self.view
                .row_content(ui, index, visible, position, space, self.group_toggle)
        };
        // Intermediate blocks need neither a footer column nor a second hit target.
        // Keep a percentage width so unbreakable tokens cannot widen the virtual row.
        let row = ui.column().w(cpui::Sizing::Percent(1.)).opacity(arrived);
        let paint = if !footer && !last {
            row.pl(inset + crate::conversation_view::ROW_PAD)
                .pr(inset + crate::conversation_view::ROW_PAD)
                .pt(padding)
                .children(draw)
        } else {
            row.children(|ui| {
                let body = ui
                    .column()
                    .w_fill()
                    .pl(inset + crate::conversation_view::ROW_PAD)
                    .pr(inset + crate::conversation_view::ROW_PAD)
                    .pt(padding);
                let (paint, hovered) = if footer && projection.is_user(ordinal) {
                    let (paint, bounds) = body.children_with_response(draw);
                    (paint, bounds.hovered())
                } else {
                    (body.children(draw), false)
                };
                if footer
                    && let Some(action) = history_actions::message_row(
                        ui,
                        self.actions,
                        projection,
                        ordinal,
                        &self.caps,
                        inset,
                        hovered,
                    )
                {
                    *self.message_action = Some(action);
                }
                if last {
                    ui.column()
                        .h(if self.working { 6 } else { 32 })
                        .children(|_| {});
                }
                paint
            })
        };
        self.paint_action(paint);
    }

    fn paint_action(&mut self, paint: Option<PaintAction>) {
        match paint {
            Some(PaintAction::Picture(open)) => *self.picture = Some(open),
            Some(PaintAction::Link(link)) => *self.clicked_link = Some(link),
            None => {}
        }
    }
}

/// How tall the line is that names the agent, with the space below it.
const SPEAKER: f32 = 30.;

/// The mark and the name of the agent that answers.
fn speaker(ui: &mut Ui<'_>, view: &timeline_view::View<'_>) {
    let id = view.group.split(':').next().unwrap_or_default();
    let agent = view.tools.agents.iter().find(|agent| agent.id == id);
    let name = agent.map_or(id, |agent| agent.name.as_str());
    let theme = ui.theme();
    let mark = assets::icon_color_at(ui, id, true, theme.foreground, 14.);
    ui.row()
        .h(SPEAKER)
        .gap(8)
        .pb(6)
        .items_center()
        .children(|ui| {
            ui.row()
                .w(24)
                .h(24)
                .rounded(8)
                .center()
                .bg(theme.surface)
                .border(1, theme.foreground.alpha(0.09))
                .children(|ui| {
                    ui.image(&mark).size(14, 14);
                });
            ui.text(name).text_size(13.).font_semibold();
        });
}
