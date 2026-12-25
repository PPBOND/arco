use super::*;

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
        events: &mut FrameActions,
    ) -> (cpui::Response, bool) {
        let working = self.working_since().is_some();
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
        };
        let mut painter = RowPainter {
            view,
            snapshot_ready: self.snapshot_ready,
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
            working,
        };
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        painter.show(ui, viewport, &self.product.continuity.past, zh, outgoing)
    }
}
impl RowPainter<'_> {
    fn show(
        &mut self,
        ui: &mut Ui<'_>,
        viewport: &Viewport,
        past: &crate::continuity::Past,
        zh: bool,
        outgoing: Option<(&str, usize, bool)>,
    ) -> (cpui::Response, bool) {
        let Viewport {
            trim,
            history_rows,
            more,
            items,
            inset,
            history_busy,
            ..
        } = *viewport;
        let projection = self.view.projection;
        let mut previous = false;
        let tail = usize::from(outgoing.is_some());
        // An opaque viewport lets CPUI reuse lines shifted by a whole pixel.
        let viewport = cpui::Style::column()
            .fill()
            .w(cpui::Sizing::Percent(1.))
            .bg(ui.theme().background);
        // Keep the estimate stable across layout passes, older-page prepends
        // and streaming deltas. Measured heights still take precedence.
        let estimate = if self.snapshot_ready {
            ui.local("history-row-height", || tail_estimate(self.view.rows))
        } else {
            // A partial page can still have a completely different tail.
            40
        };
        let list = ui
            .list(items + tail)
            .estimated_row_height(estimate)
            .style(viewport)
            .stick_to_end()
            .row_key(|i| {
                if i < history_rows {
                    (5u8, 0u64, history_rows - i)
                } else if i < more {
                    (0u8, 0u64, 0usize)
                } else if i == items {
                    (4u8, 0u64, 0usize)
                } else {
                    projection.at(i - more + trim).unwrap().key()
                }
            })
            .show(|ui, i| {
                if i < history_rows {
                    let index = history_rows - 1 - i;
                    let Some(row) = past.rows.get(index) else {
                        previous |= past.load_button(ui, zh);
                        return;
                    };
                    ui.column()
                        .w(cpui::Sizing::Percent(1.))
                        .gap(0)
                        .children(|ui| {
                            self.past_row(ui, row, inset, zh);
                            if index == 0 {
                                let agent = self.view.group.split(':').next().unwrap_or_default();
                                let name = self
                                    .view
                                    .tools
                                    .agents
                                    .iter()
                                    .find(|a| a.id == agent)
                                    .map_or(agent, |a| a.name.as_str());
                                handoff_marker(ui, inset, agent, name, zh);
                            }
                        });
                    return;
                }
                if i < more {
                    history_load::older_row(ui, history_busy);
                    return;
                }
                if i == items
                    && let Some(outgoing) = outgoing
                {
                    crate::user_message::outgoing(ui, inset, outgoing, false, true, zh);
                    return;
                }
                self.content(ui, i - more + trim, inset, i + 1 == items && tail == 0);
                let by = self.view.images.grown();
                if by != 0. {
                    self.grown.push((i, by));
                }
            });
        (list, previous)
    }

    fn past_row(
        &mut self,
        ui: &mut Ui<'_>,
        row: &crate::continuity::PastRow,
        inset: f32,
        zh: bool,
    ) {
        use crate::continuity::PastRow;
        ui.column()
            .w_fill()
            .pl(inset + crate::conversation_view::ROW_PAD)
            .pr(inset + crate::conversation_view::ROW_PAD)
            .py(8)
            .gap(0)
            .children(|ui| {
                match row {
                    PastRow::Segment(_, title) => {
                        ui.row().items_center().w_fill().gap(10).children(|ui| {
                            ui.text(title).muted().text_size(12.).truncate();
                            ui.separator();
                        });
                    }
                    PastRow::Note(text) => {
                        ui.text(text).text_sm().muted().w_fill().selectable();
                    }
                    PastRow::User(text) => {
                        let (size, font) = assets::chat_style();
                        if let Some(link) = crate::user_message::bubble(ui, text, size, font, None)
                        {
                            *self.clicked_link = Some(link);
                        }
                    }
                    PastRow::Answer {
                        text,
                        blocks,
                        unverified,
                    } => {
                        if *unverified {
                            ui.text(if zh {
                                "历史回复 · 未核实"
                            } else {
                                "Unverified historical reply"
                            })
                            .text_size(12.)
                            .muted();
                        }
                        // Parse each historical reply only when it becomes visible.
                        let blocks = blocks.get_or_init(|| crate::document::markdown(text));
                        for (i, block) in blocks.iter().enumerate() {
                            if i > 0 && !block.markup().is_some_and(|m| m.before.is_some()) {
                                let gap = crate::document::block_gap(&blocks[i - 1], block);
                                if gap > 0. {
                                    ui.column().h(gap).children(|_| {});
                                }
                            }
                            let action = crate::paint_block(
                                ui,
                                block,
                                self.view.math,
                                self.view.images,
                                self.view.cwd,
                            );
                            self.paint_action(action);
                        }
                        if assets::button(ui, "copy", assets::t("common.copy")) {
                            ui.copy_text(text);
                        }
                    }
                }
            });
    }

    fn content(&mut self, ui: &mut Ui<'_>, index: usize, inset: f32, last: bool) {
        let projection = self.view.projection;
        let visible = projection.at(index).unwrap();
        let ordinal = visible.anchor().0;
        let (position, space) = self.view.locate_row(index, visible);
        let footer = self.view.ends_message(visible, position);
        let arrived = self.arrivals.opacity(ui, ordinal);
        let padding = timeline_view::row_padding(visible, space);
        // The first row after a message names the agent that answers it.
        let starts = !projection.is_user(ordinal)
            && index
                .checked_sub(1)
                .and_then(|index| projection.at(index))
                .is_some_and(|before| self.view.is_answered(before.anchor().0));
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

/// The mark and the name of the agent that answers.
fn speaker(ui: &mut Ui<'_>, view: &timeline_view::View<'_>) {
    let id = view.group.split(':').next().unwrap_or_default();
    let agent = view.tools.agents.iter().find(|agent| agent.id == id);
    let name = agent.map_or(id, |agent| agent.name.as_str());
    let theme = ui.theme();
    let mark = assets::icon_color_at(ui, id, true, theme.foreground, 14.);
    ui.row().gap(8).pb(6).items_center().children(|ui| {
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
