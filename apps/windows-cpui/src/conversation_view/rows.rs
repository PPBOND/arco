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
struct RowPainter<'a> {
    view: timeline_view::View<'a>,
    viewer: &'a mut crate::image_viewer::Viewer,
    actions: &'a history_actions::Index,
    caps: history_actions::Caps,
    arrivals: &'a fade::Arrivals,
    clicked_link: &'a mut Option<String>,
    message_action: &'a mut Option<history_actions::Action>,
    group_toggle: &'a mut Option<u64>,
}

impl Conversation {
    pub(super) fn conversation_rows(
        &mut self,
        ui: &mut Ui<'_>,
        viewport: &Viewport,
        events: &mut FrameActions,
    ) -> (cpui::Response, bool) {
        let caps = self.history_caps();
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
            navigate: &mut events.child_navigation,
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
            viewer: &mut self.viewer,
            actions: &self.timeline.actions,
            caps,
            arrivals: &self.arrivals,
            clicked_link: &mut events.clicked_link,
            message_action: &mut events.message_action,
            group_toggle: &mut events.group_toggle,
        };
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        painter.show(ui, viewport, &self.product.continuity.past, zh)
    }
}
impl RowPainter<'_> {
    fn show(
        &mut self,
        ui: &mut Ui<'_>,
        viewport: &Viewport,
        past: &crate::continuity::Past,
        zh: bool,
    ) -> (cpui::Response, bool) {
        let Viewport {
            trim,
            history_rows,
            more,
            items,
            working_since,
            inset,
            history_busy,
            ..
        } = *viewport;
        let projection = self.view.projection;
        let mut previous = false;
        // An opaque viewport lets CPUI reuse lines shifted by a whole pixel.
        let viewport = cpui::Style::column().fill().bg(ui.theme().background);
        let list = ui
            .list(items + working_since.is_some() as usize)
            .estimated_row_height(40)
            .style(viewport)
            .stick_to_end()
            .row_key(|i| {
                if i < history_rows {
                    (5u8, 0u64, history_rows - i)
                } else if i < more {
                    (0u8, 0u64, 0usize)
                } else if i == items {
                    (3u8, 0u64, 0usize)
                } else {
                    projection.at(i - more + trim).unwrap().key()
                }
            })
            .show(|ui, i| {
                if i < history_rows {
                    let index = history_rows - 1 - i;
                    if index == 0 && !past.rows.is_empty() {
                        let agent = self.view.group.split(':').next().unwrap_or_default();
                        let name = self
                            .view
                            .tools
                            .agents
                            .iter()
                            .find(|a| a.id == agent)
                            .map_or(agent, |a| a.name.as_str());
                        ui.column().w_fill().children(|ui| {
                            previous |= past.paint(ui, index, inset, zh);
                            handoff_marker(ui, inset, agent, name, zh);
                        });
                    } else {
                        previous |= past.paint(ui, index, inset, zh);
                    }
                    return;
                }
                if i < more {
                    history_load::older_row(ui, history_busy);
                    return;
                }
                if let Some(since) = working_since.filter(|_| i == items) {
                    work_log::working(ui, inset, since);
                    ui.column().h(32).children(|_| {});
                    return;
                }
                self.content(
                    ui,
                    i - more + trim,
                    inset,
                    i + 1 == items && working_since.is_none(),
                );
            });
        (list, previous)
    }

    fn content(&mut self, ui: &mut Ui<'_>, index: usize, inset: f32, last: bool) {
        let projection = self.view.projection;
        let visible = projection.at(index).unwrap();
        let ordinal = visible.anchor().0;
        let (position, space) = self.view.locate_row(index, visible);
        let footer = self.view.ends_message(visible, position);
        let arrived = self.arrivals.opacity(ui, ordinal);
        let padding = timeline_view::row_padding(visible, space);
        let draw = |ui: &mut Ui<'_>| {
            self.view
                .row_content(ui, visible, position, space, self.group_toggle)
        };
        // Intermediate blocks need neither a footer column nor a second hit target.
        // Keep a percentage width so unbreakable tokens cannot widen the virtual row.
        let row = ui.column().w(cpui::Sizing::Percent(1.)).opacity(arrived);
        let paint = if !footer && !last {
            row.pl(inset + 20.)
                .pr(inset + 24.)
                .pt(padding)
                .children(draw)
        } else {
            row.children(|ui| {
                let body = ui
                    .column()
                    .w_fill()
                    .pl(inset + 20.)
                    .pr(inset + 24.)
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
                    ui.column().h(32).children(|_| {});
                }
                paint
            })
        };
        match paint {
            Some(PaintAction::Picture(open)) => self.viewer.open(ui, open),
            Some(PaintAction::Link(link)) => *self.clicked_link = Some(link),
            None => {}
        }
    }
}
