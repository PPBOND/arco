use super::*;
use crate::instance::ScopedKey;

#[path = "conversation_view/header.rs"]
mod header;
#[path = "conversation_view/rows.rs"]
mod rows;
#[path = "conversation_view/scroll.rs"]
mod scroll;
mod width;

#[derive(Default)]
struct FrameActions {
    review: Option<crate::workspace::turn::Review>,
    clicked_link: Option<String>,
    editor_path: Option<String>,
    message_action: Option<history_actions::Action>,
    group_toggle: Option<u64>,
    tool_requests: Vec<(String, u64, u64)>,
    child_navigation: Option<crate::child::Navigation>,
    responses: Vec<(String, arco_proto::RequestResolution)>,
}

struct Viewport {
    trim: usize,
    history_rows: usize,
    more: usize,
    native_more: bool,
    items: usize,
    history_busy: bool,
    inset: f32,
}

impl Conversation {
    pub(super) fn conversation(&mut self, ui: &mut Ui<'_>) {
        self.conversation_pane(ui, chrome::CAPTION_WIDTH);
    }

    // A horizontal split puts the window buttons over the other pane.
    // Follow the actual layout branch, including while a splitter moves.
    pub(crate) fn conversation_beside_panel(&mut self, ui: &mut Ui<'_>) {
        self.conversation_pane(ui, 8.);
    }

    fn conversation_pane(&mut self, ui: &mut Ui<'_>, right: f32) {
        // The pane owns its width. A new thread resets focus and scroll state
        // but must not fall back to the whole window for its first layout.
        let width = ui.available_width();
        ui.scoped_key(("primary-conversation", self.generation), |ui| {
            self.conversation_inner(ui, width, right);
            if !self.selected.is_empty() || self.product.new_thread_open {
                self.column_grips(ui, width);
            }
        });
    }

    fn conversation_inner(&mut self, ui: &mut Ui<'_>, width: f32, right: f32) {
        if self.selected.is_empty() && !self.product.new_thread_open {
            ui.row()
                .absolute()
                .top(0)
                .left(0)
                .w_fill()
                .h(48)
                .drag_window()
                .justify_end()
                .pr(right)
                .items_center()
                .children(|_ui| {
                    #[cfg(windows)]
                    self.side_panel_button(_ui);
                });
            if self.awaiting_last_thread() {
                self.launch_progress(ui, true);
            } else {
                self.welcome(ui);
            }
            return;
        }
        self.conversation_header(ui, width, right);
        self.status_toast(ui);
        // Keep the timeline's initial row measurements independent of composer
        // geometry. Its scroll anchors include the estimated offscreen prefix.
        let inset = self.column_margin(width);
        if self.selected.is_empty() {
            self.new_view(ui);
            return;
        }
        self.find_bar(ui);
        if self.history_placeholder(ui, inset) {
            return;
        }
        // The rows below count what shows now.
        if self.timeline.reveal(std::time::Instant::now()) {
            ui.request_repaint_after(crate::timeline::reveal::STEP);
        }
        self.update_find_reveal();
        let viewport = self.timeline_viewport(Self::rows_inset(inset));
        let mut actions = FrameActions::default();
        let response = ui.key(self.generation, |ui| {
            // Wide rows must not increase the pane width used to center the next frame.
            ui.row().fill().overflow_hidden().children(|ui| {
                let (list, previous) = self.conversation_rows(ui, &viewport, &mut actions);
                self.update_scroll(ui, &list, &viewport, previous);
                list
            })
        });
        self.selection_actions(ui, &response);
        self.run_frame_actions(ui, actions);
        if let Some(range) = ui.take_selection_copy(("conversation", &self.selected)) {
            ui.copy_text(self.timeline.selection_text(range));
        }
        if !self.product.catalogue.latest_child.is_empty() {
            self.child_report(ui, inset);
        }
        if let Some(thread) = &self.product.thread
            && crate::child::refused(thread)
        {
            ui.column()
                .w_fill()
                .px(inset)
                .pb(6)
                .children(|ui| crate::child::refused_note(ui, thread));
        }
        self.composer(ui, inset);
    }

    fn child_report(&mut self, ui: &mut Ui<'_>, inset: f32) {
        // The child is what runs when the conversation itself does not.
        let still = self.working_since().is_some();
        let cat = &self.product.catalogue;
        let Some(id) = cat.latest_child.get(&self.selected) else {
            return;
        };
        let Some(child) = cat.ids.get(id).and_then(|at| self.catalog.get(*at)) else {
            return;
        };
        if child.archived
            || !child
                .parent
                .as_ref()
                .is_some_and(|p| p.delegated && p.thread_id == self.selected)
        {
            return;
        }
        let outcome = crate::child::Outcome::of(child.status).or(child
            .preview
            .is_some()
            .then_some(crate::child::Outcome::Completed));
        let report = child.preview.as_deref().filter(|text| {
            child.status == arco_proto::ThreadStatus::Idle
                && !text.is_empty()
                && *text != child.title
        });
        let theme = ui.theme();
        let mut clicked = false;
        ui.column().w_fill().px(inset).pb(6).children(|ui| {
            let mut state = None;
            let row = ui.action_row(&child.title, None, |ui, row| {
                let name = (ui.available_width() * 0.5).max(96.);
                ui.row()
                    .w_fill()
                    .items_center()
                    .rounded(10)
                    .px(12)
                    .min_h(36. * theme.text_scale)
                    .gap(8)
                    .bg(if row.hovered() {
                        theme.muted
                    } else {
                        theme.accent.alpha(0.065)
                    })
                    .children(|ui| {
                        let icon = assets::icon_color_at(
                            ui,
                            &child.agent_id,
                            true,
                            theme.muted_foreground,
                            16.,
                        );
                        ui.image(&icon).size(16, 16);
                        ui.row().max_w(name).children(|ui| {
                            ui.text(&child.title)
                                .text_color(crate::work_header::token("infoForeground"))
                                .font_medium()
                                .truncate()
                                .text_size(13.);
                        });
                        state = outcome.and_then(|outcome| {
                            crate::child::draw_outcome(ui, outcome, None, still)
                        });
                        ui.text(report.or(state).unwrap_or_default())
                            .muted()
                            .w_fill()
                            .truncate()
                            .text_size(12.);
                        ui.text("↗").muted();
                    });
            });
            if let Some(state) = state {
                ui.aria_description(&row, state);
            }
            clicked = row.clicked();
        });
        if clicked {
            self.open(id.clone());
        }
    }

    fn update_find_reveal(&mut self) {
        let working = self.working_since().is_some();
        let projection = &mut self.timeline.projection;
        projection.set_running(work_projection::running(self.product.thread.as_ref()));
        projection.set_aside(working);
        if let Some(ordinal) = self.find_reveal {
            if self.timeline.projection.contains(ordinal) {
                self.timeline.projection.expand(ordinal);
                self.timeline.user_folds.reveal(ordinal);
            } else if !self.has_more && !self.opening {
                self.cancel_find_reveal();
            }
        }
    }

    /// Timeline rows include 20 px on the left and 24 px on the right
    /// for actions and the scroll rail. Count these inside the gutters.
    /// Never let a selection drag end on the timeline rail or cover the
    /// jump button in a narrow split. The composer has no rail of its own.
    pub(super) fn rows_inset(column: f32) -> f32 {
        (column - 22.).max(20.)
    }

    fn timeline_viewport(&mut self, inset: f32) -> Viewport {
        let history_busy =
            self.opening || self.loading || self.history.active(history_load::Lane::Main);
        let projection = &self.timeline.projection;
        let past = &self.product.continuity.past;
        // On return to an older member its native prefix already occurs
        // in the logical segments. Keep its live suffix in the normal renderer.
        let first = past.first;
        let trim = if first == 0 {
            0
        } else {
            let mut left = 0;
            let mut right = projection.len();
            while left < right {
                let mid = (left + right) / 2;
                if projection.at(mid).is_some_and(|row| row.anchor().0 < first) {
                    left = mid + 1;
                } else {
                    right = mid;
                }
            }
            left
        };
        let native_more = self.has_more && trim == 0 && (first == 0 || !projection.contains(first));
        let history_rows = if native_more {
            0
        } else {
            past.rows.len() + usize::from(past.next.is_some() || past.failed)
        };
        let more = history_rows + native_more as usize;
        let items = projection.len() - trim + more;
        Viewport {
            trim,
            history_rows,
            more,
            native_more,
            items,
            history_busy,
            inset,
        }
    }

    fn run_frame_actions(&mut self, ui: &mut Ui<'_>, actions: FrameActions) {
        if let Some(review) = actions.review {
            self.open_turn_review(review);
            ui.request_repaint();
        }
        let FrameActions {
            message_action,
            group_toggle,
            tool_requests,
            child_navigation,
            clicked_link,
            editor_path,
            ..
        } = actions;
        if let Some(action) = message_action {
            self.history_action(action);
        }
        if let Some(ordinal) = group_toggle {
            self.timeline.projection.toggle(ordinal);
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        if let Some((ordinal, part)) = self.timeline.user_folds.code.take() {
            self.timeline.toggle_code(ordinal, part);
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        for (id, ordinal, revision) in tool_requests {
            self.rpc(
                "threads.items",
                serde_json::json!({"threadId":self.selected,"before":ordinal+1,"limit":1}),
                application::Pending::Tool {
                    generation: self.generation,
                    id,
                    ordinal,
                    revision,
                },
            );
        }
        if let Some(child) = child_navigation {
            match child {
                crate::child::Navigation::Open(id) => {
                    self.open(id);
                    return;
                }
                crate::child::Navigation::Preview(id) => self.open_child(id, None),
            }
        }
        if let Some(link) = clicked_link
            && !self.web_link(ui, &link)
            && !self.file_link_action(ui, &link, None)
        {
            self.open_link(&link);
        }
        if let Some(path) = editor_path {
            let cwd = self
                .product
                .thread
                .as_ref()
                .and_then(|thread| thread.cwd.as_deref())
                .unwrap_or(&self.product.cwd)
                .to_owned();
            self.action(
                "workspace.openExternal",
                serde_json::json!({"cwd":cwd,"target":"editor","path":path}),
            );
        }
    }
}
