use super::*;
use crate::{
    continuity::Above,
    instance::ScopedKey,
    reading::{Leads, Place, Spot, row_of},
};

impl Conversation {
    pub(super) fn child_history_view(&mut self, ui: &mut Ui<'_>, action: &mut DrawerAction) {
        if self.child.opening && self.child.timeline.oldest.is_none() {
            crate::activity::loading(ui, 16.);
        }
        let group = self.child.id.clone();
        let document = timeline_view::child_document(&group);
        if std::mem::take(&mut self.child.clear_selection) {
            ui.clear_document_selection(document);
        }
        let epoch = self.child.epoch;
        ui.scoped_key(("child-timeline", epoch, group.as_str()), |ui| {
            let projection = &self.child.timeline.projection;
            let now = |spot| row_of(projection, 0, spot).map(|(_, spot)| spot);
            let mut leads = Leads::begin(ui, now);
            let list = self.render_child_rows(ui, &group, &mut leads, action);
            let rows = self.child.timeline.projection.len();
            crate::inline_images::hold_view(ui, &list, rows, &action.grown);
            if let Some(opening) = action.picture.take() {
                let summary = summary_for(&self.product, &self.catalog, &group);
                let cwd = summary.and_then(|t| t.cwd.as_deref()).unwrap_or_default();
                let slides = crate::image_viewer::slides(&self.child.timeline, &group, cwd);
                self.viewer.open_among(ui, opening, slides);
            }
            action.older |= self
                .child
                .scroll_history(ui, &list, leads, self.product.connected);
        });
        self.child.timeline.sync_document_selection(ui, document);
        self.child_turn_status(ui);
    }

    // The projection folds the active item. Its live status must stay visible
    // outside the scrolling list, including in a workflow preview.
    fn child_turn_status(&mut self, ui: &mut Ui<'_>) {
        if !self.product.connected {
            ui.row().w_fill().px(16).py(6).children(|ui| {
                ui.text(assets::t("native.reconnecting")).text_sm().muted();
            });
            return;
        }
        if !self.child.ready_to_send() {
            return;
        }
        let Some(summary) = summary_for(&self.product, &self.catalog, &self.child.id) else {
            return;
        };
        if summary.status == ThreadStatus::Running && summary.after_answer.is_none() {
            let mut now = self.child.timeline.now();
            if now.text == assets::t("now.work") {
                now.text = assets::t("item.thinking").into();
            }
            let clocks = &mut self.product.catalogue.turn_clocks;
            let clock = match clocks.get_mut(&self.child.id) {
                Some(clock) => clock,
                None => clocks.entry(self.child.id.clone()).or_default(),
            };
            let since = clock.child_since(&self.child.timeline, summary.parent_led);
            if work_log::working(ui, 6., since, &now)
                && let Some(ordinal) = now.step
            {
                if let Some(key) = self.child.timeline.open_step(ordinal) {
                    self.child.disclosures.entry(key).or_default().expanded = true;
                }
                ui.request_repaint();
            }
            return;
        }
        let outcome = own_outcome(summary).or_else(|| self.child.timeline.actions.finished_child());
        let label = summary
            .after_answer
            .as_deref()
            .or_else(|| outcome.map(outcome_name));
        if let Some(label) = label {
            ui.row()
                .w_fill()
                .px(17)
                .py(6)
                .gap(6)
                .items_center()
                .children(|ui| {
                    if let Some(outcome) = outcome.filter(|v| *v != Outcome::Running) {
                        draw_outcome(ui, outcome, None, failure(Some(summary)), true);
                    }
                    ui.text(label).text_size(12.5).muted().w_fill().truncate();
                });
        }
    }

    fn render_child_rows(
        &mut self,
        ui: &mut Ui<'_>,
        group: &str,
        leads: &mut Leads,
        action: &mut DrawerAction,
    ) -> cpui::Response {
        let summary = summary_for(&self.product, &self.catalog, group);
        let cwd = summary.and_then(|t| t.cwd.as_deref()).unwrap_or_default();
        let child = &mut self.child;
        let running = work_projection::at_work(summary);
        if child.timeline.reveal_frame(ui.elapsed()) {
            ui.request_repaint_after(crate::timeline::reveal::STEP);
        }
        child.timeline.projection.set_running(running);
        let summary_revision = child.timeline.tool_summary_key();
        let connected = self.product.connected && child.ready_to_send();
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
                summary_revision,
                tools: &mut child.timeline.tools,
                rows: &child.timeline.tool_rows,
                disclosures: &mut child.disclosures,
                loads: &mut child.loads,
                requests: &mut action.requests,
                selected: group,
                connected,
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
            document: timeline_view::child_document(group),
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
            leads,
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
        leads: &mut Leads,
        has_more: bool,
        busy: bool,
        running: bool,
    ) -> cpui::Response {
        let projection = view.projection;
        let first = older_lead(ui, has_more);
        let caps = crate::history_actions::Caps {
            has_more,
            running,
            after_answer: self.after_answer.take(),
            ..Default::default()
        };
        let rows = projection.visible_rows();
        ui.list(projection.len())
            .estimated_row_height(40)
            .fill()
            .stick_to_end()
            .row_key(|at| rows(at).key())
            .show(|ui, at| {
                let visible = rows(at);
                let (ordinal, part) = visible.anchor();
                let lead = if at == 0 { first } else { 0. };
                let above = |ui: &mut Ui<'_>| {
                    Above::Older { busy }.show(ui, false);
                };
                let spot = Spot::Item(ordinal, part);
                let own = if lead > 0. || leads.holds(spot) {
                    view.space_above(at)
                } else {
                    0.
                };
                leads.row(ui, at, (spot, lead, own), above, |ui| {
                    self.render_row(ui, view, at, visible, &caps);
                });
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
        visible: work_projection::Visible,
        caps: &crate::history_actions::Caps,
    ) {
        let projection = view.projection;
        let actions = self.actions;
        ui.column().w(cpui::Sizing::Percent(1.)).children(|ui| {
            let (paint, body, position) = view.row_with_response(ui, at, visible, 0., self.toggle);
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
            if at + 1 == projection.len() {
                ui.column().h(32).children(|_| {});
            }
        });
    }
}
/// How much room the line above a partly loaded history takes.
fn older_lead(ui: &Ui<'_>, has_more: bool) -> f32 {
    if has_more {
        Above::HEIGHT * ui.theme().text_scale
    } else {
        0.
    }
}

impl State {
    fn scroll_history(
        &mut self,
        ui: &mut Ui<'_>,
        list: &cpui::Response,
        mut leads: Leads,
        connected: bool,
    ) -> bool {
        let child = self;
        let busy = child.loading || child.opening || child.preparing;
        let at = ui.top_row(list);
        let place = child.timeline.projection.at(at.0).map(|row| {
            let (ordinal, part) = row.anchor();
            leads.place(Spot::Item(ordinal, part), at.1)
        });
        let input = crate::history_load::ScrollInput::for_list(ui, list, at.0 <= 1);
        let mapped = child.timeline.code_restore.take();
        if child.restore.is_none() {
            child.restore = mapped;
        }
        if input.wheel != 0. || ui.input().pressed && list.hovered() {
            child.restore = None;
        }
        let upward = child
            .upward
            .observe(ui, list, child.epoch, at.0, &input, "child");
        if child.restore.is_some() || input.wheel != 0. {
            child.upward.stop_filling();
        }
        let can_load = child.has_more
            && !busy
            && connected
            && !matches!(child.error_kind, Some(ErrorKind::History | ErrorKind::Open));
        let older = can_load
            && (upward
                || input.at_top
                || (child.restore.is_none()
                    && child
                        .upward
                        .fill_short_page(child.history_before, || ui.request_repaint())));
        child.keep_place(ui, list, &mut leads, (at, place));
        child.timeline.reading = child.bookmark;
        leads.end(ui, list);
        child.follow(ui, list);
        older || can_load && child.restore.is_some()
    }

    /// Takes the reader where they were, or keeps them where they are.
    fn keep_place(
        &mut self,
        ui: &mut Ui<'_>,
        list: &cpui::Response,
        leads: &mut Leads,
        (at, place): ((usize, f32), Option<Place>),
    ) {
        let projection = &self.timeline.projection;
        let first = older_lead(ui, self.has_more);
        let whole = !self.has_more && !self.opening;
        let find = |spot: Spot| {
            let known = spot.ordinal().is_some_and(|at| projection.contains(at));
            let (row, spot) = (known || whole).then(|| row_of(projection, 0, spot))??;
            Some((row, spot, if row == 0 { first } else { 0. }))
        };
        if let Some(sought) = self.restore {
            if let Some((row, spot, lead)) = find(sought.spot) {
                let place = sought.remap(spot);
                leads.show(ui, list, row, place, lead);
                (self.restore, self.bookmark) = (None, Some(place));
            }
        } else if ui.is_scrolled_to_end(list) {
            self.bookmark = None;
        } else if let Some(place) = place {
            self.bookmark = Some(leads.hold(ui, list, (at, place), self.bookmark, find));
        }
    }

    fn follow(&mut self, ui: &mut Ui<'_>, list: &cpui::Response) {
        let at_end = ui.is_scrolled_to_end(list);
        let revision = self.timeline.live_revision;
        if at_end || self.seen.0 != self.epoch {
            self.seen = (self.epoch, revision);
        }
        if !at_end && crate::jump_latest_button(ui, 24., revision > self.seen.1) {
            (self.restore, self.bookmark) = (None, None);
            ui.scroll_to_end(list);
        }
    }
}
