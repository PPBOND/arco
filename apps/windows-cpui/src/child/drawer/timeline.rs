use super::*;
use crate::instance::ScopedKey;

impl Conversation {
    pub(super) fn child_history_view(&mut self, ui: &mut Ui<'_>, action: &mut DrawerAction) {
        if self.child.opening {
            crate::activity::loading(ui, 16.);
        }
        let group = self.child.id.clone();
        let epoch = self.child.epoch;
        ui.scoped_key(("child-timeline", epoch, group.as_str()), |ui| {
            let list = self.render_child_rows(ui, &group, action);
            let rows = self.child.timeline.projection.len() + usize::from(self.child.has_more);
            crate::inline_images::hold_view(ui, &list, rows, &action.grown);
            if let Some(opening) = action.picture.take() {
                let summary = summary_for(&self.product, &self.catalog, &group);
                let cwd = summary.and_then(|t| t.cwd.as_deref()).unwrap_or_default();
                let slides = crate::image_viewer::slides(&self.child.timeline, &group, cwd);
                self.viewer.open_among(ui, opening, slides);
            }
            action.older |= self.child.scroll_history(ui, &list, self.product.connected);
        });
        self.child
            .timeline
            .sync_document_selection(ui, ("conversation", group.as_str()));
    }

    fn render_child_rows(
        &mut self,
        ui: &mut Ui<'_>,
        group: &str,
        action: &mut DrawerAction,
    ) -> cpui::Response {
        let summary = summary_for(&self.product, &self.catalog, group);
        let cwd = summary.and_then(|t| t.cwd.as_deref()).unwrap_or_default();
        let child = &mut self.child;
        let running = work_projection::at_work(summary);
        if child.timeline.reveal(std::time::Instant::now()) {
            ui.request_repaint_after(crate::timeline::reveal::STEP);
        }
        child.timeline.projection.set_running(running);
        let mut view = timeline_view::View {
            previous: None,
            projection: &child.timeline.projection,
            requests: &child.timeline.requests,
            forms: &mut self.product.composer.question_drafts,
            responses: &mut action.responses,
            responding: Some(&child.responding),
            rows: &child.timeline.rows,
            thoughts: &mut child.timeline.thoughts,
            thought_rows: &child.timeline.thought_rows,
            folds: &mut child.timeline.user_folds,
            tools: work_log::Tools {
                tools: &mut child.timeline.tools,
                rows: &child.timeline.tool_rows,
                disclosures: &mut child.disclosures,
                loads: &mut child.loads,
                requests: &mut action.requests,
                selected: group,
                connected: self.product.connected,
                cwd,
                wrap: self.product.prefs["codeWrap"] != false,
                open_file: &mut action.editor,
                catalog: &self.catalog,
                catalog_ids: &self.product.catalogue.ids,
                chosen: &mut action.child,
                active_child: None,
                agents: &self.product.agents,
                unobserved_before: work_log::cutoff(summary, child.timeline.last_end),
            },
            math: &mut self.math,
            images: &mut self.inline_images,
            cwd,
            group,
        };
        let mut rows = ChildRows {
            picture: &mut action.picture,
            actions: &child.timeline.actions,
            link: &mut action.link,
            toggle: &mut action.toggle,
            grown: &mut action.grown,
            after_answer: summary.and_then(|t| t.after_answer.clone()),
        };
        rows.show(
            ui,
            &mut view,
            child.has_more,
            child.loading || child.opening || child.preparing,
            running,
        )
    }
}
struct ChildRows<'a> {
    picture: &'a mut Option<crate::inline_images::Opening>,
    actions: &'a crate::history_actions::Index,
    link: &'a mut Option<String>,
    toggle: &'a mut Option<u64>,
    grown: &'a mut crate::inline_images::Grown,
    after_answer: Option<String>,
}
impl ChildRows<'_> {
    fn show(
        &mut self,
        ui: &mut Ui<'_>,
        view: &mut timeline_view::View<'_>,
        has_more: bool,
        busy: bool,
        running: bool,
    ) -> cpui::Response {
        let projection = view.projection;
        let more = usize::from(has_more);
        let caps = crate::history_actions::Caps {
            has_more,
            running,
            after_answer: self.after_answer.take(),
            ..Default::default()
        };
        ui.list(projection.len() + more)
            .estimated_row_height(40)
            .fill()
            .stick_to_end()
            .row_key(|at| {
                if at < more {
                    (0, 0, 0)
                } else {
                    projection.at(at - more).unwrap().key()
                }
            })
            .show(|ui, at| {
                if at < more {
                    crate::history_load::older_row(ui, busy);
                    return;
                }
                self.render_row(ui, view, at, more, &caps);
                let by = view.images.grown();
                if by != 0. {
                    self.grown.push((at, by));
                }
            })
    }
    fn render_row(
        &mut self,
        ui: &mut Ui<'_>,
        view: &mut timeline_view::View<'_>,
        at: usize,
        more: usize,
        caps: &crate::history_actions::Caps,
    ) {
        let projection = view.projection;
        let actions = self.actions;
        ui.column().w(cpui::Sizing::Percent(1.)).children(|ui| {
            let visible = projection.at(at - more).unwrap();
            let (paint, body, position) =
                view.row_with_response(ui, at - more, visible, 0., self.toggle);
            if let Some(action) = paint {
                match action {
                    PaintAction::Picture(picture) => {
                        *self.picture = Some(picture);
                    }
                    PaintAction::Link(target) => *self.link = Some(target),
                }
            }
            if let work_projection::Visible::Item { ordinal, .. } = visible
                && view.ends_message(visible, position)
            {
                let _ = crate::history_actions::row_with_message(
                    ui, actions, projection, ordinal, caps, 0., &body,
                );
            }
            if at + 1 == projection.len() + more {
                ui.column().h(32).children(|_| {});
            }
        });
    }
}
impl State {
    fn scroll_history(&mut self, ui: &mut Ui<'_>, list: &cpui::Response, connected: bool) -> bool {
        let child = self;
        let more = usize::from(child.has_more);
        let busy = child.loading || child.opening || child.preparing;
        let projection = &child.timeline.projection;
        let (top, _) = ui.top_row(list);
        let input = crate::history_load::ScrollInput::for_list(ui, list, top <= more + 1);
        if input.wheel != 0. || ui.input().pressed {
            child.pinned = None;
        }
        let upward = child
            .upward
            .observe(ui, list, child.epoch, top, &input, "child");
        if child.restore.is_some() || input.wheel != 0. {
            child.upward.stop_filling();
        }
        let mut older = child.has_more
            && !busy
            && connected
            && (upward
                || input.at_top
                || (child.restore.is_none()
                    && child
                        .upward
                        .fill_short_page(child.history_before, || ui.request_repaint())));
        if let Some((ordinal, part, y)) = child.restore {
            if projection.contains(ordinal) || !child.has_more && !child.opening {
                ui.set_top_row(list, projection.position(ordinal, part) + more, y);
                child.restore = None;
            } else if !child.opening && !child.loading {
                older = true;
            }
        } else if let Some(((ordinal, part, y), frames)) = child.pinned {
            if projection.contains(ordinal) {
                ui.set_top_row(list, projection.position(ordinal, part) + more, y);
            }
            child.pinned = (frames > 1).then_some(((ordinal, part, y), frames.saturating_sub(1)));
        }
        child.remember_position(ui, list, more);
        older
    }
    fn remember_position(&mut self, ui: &mut Ui<'_>, list: &cpui::Response, more: usize) {
        let child = self;
        let projection = &child.timeline.projection;
        if child.restore.is_none() {
            if ui.is_scrolled_to_end(list) {
                child.bookmark = None;
            } else {
                let (at, y) = ui.top_row(list);
                if let Some(visible) = at.checked_sub(more).and_then(|at| projection.at(at)) {
                    let (ordinal, part) = visible.anchor();
                    child.bookmark = Some((ordinal, part, y));
                }
            }
        }
        let at_end = ui.is_scrolled_to_end(list);
        let revision = child.timeline.live_revision;
        if at_end || child.seen.0 != child.epoch {
            child.seen = (child.epoch, revision);
        }
        if !at_end && crate::jump_latest_button(ui, 24., revision > child.seen.1) {
            child.restore = None;
            child.pinned = None;
            child.bookmark = None;
            ui.scroll_to_end(list);
        }
    }
}
