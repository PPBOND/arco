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
    clicked_link: Option<String>,
    editor_path: Option<String>,
    message_action: Option<history_actions::Action>,
    group_toggle: Option<u64>,
    tool_requests: Vec<(String, u64, u64)>,
    child_navigation: Option<String>,
    responses: Vec<(String, arco_proto::RequestResolution)>,
}

struct Viewport {
    trim: usize,
    history_rows: usize,
    more: usize,
    native_more: bool,
    items: usize,
    history_busy: bool,
    working_since: Option<Instant>,
    inset: f32,
}

impl Conversation {
    pub(super) fn conversation(&mut self, ui: &mut Ui<'_>) {
        // The pane owns its width. A new thread resets focus and scroll state
        // but must not fall back to the whole window for its first layout.
        let width = ui.available_width();
        ui.scoped_key(("primary-conversation", self.generation), |ui| {
            self.conversation_inner(ui, width);
            if !self.selected.is_empty() || self.product.new_thread_open {
                self.column_grips(ui, width);
            }
        });
    }

    pub(super) fn conversation_inner(&mut self, ui: &mut Ui<'_>, width: f32) {
        if self.selected.is_empty() && !self.product.new_thread_open {
            ui.row()
                .absolute()
                .top(0)
                .left(0)
                .w_fill()
                .h(48)
                .drag_window()
                .justify_end()
                .items_center()
                .children(|ui| {
                    #[cfg(windows)]
                    {
                        self.side_panel_button(ui);
                        if !self.panel_picker && !self.browser_open() {
                            ui.row().w(crate::chrome::CAPTION_WIDTH).children(|_| {});
                        }
                    }
                    #[cfg(not(windows))]
                    let _ = ui;
                });
            if self.awaiting_last_thread() {
                self.launch_progress(ui, true);
            } else {
                self.welcome(ui);
            }
            return;
        }
        self.conversation_header(ui, width);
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
        self.update_find_reveal();
        // Timeline rows include 20 px on the left and 24 px on the right
        // for actions and the scroll rail. Count these inside the gutters.
        // Never let a selection drag end on the timeline rail or cover the
        // jump button in a narrow split. The composer has no rail of its own.
        let viewport = self.timeline_viewport((inset - 22.).max(20.));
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
        self.composer(ui, inset);
    }

    fn update_find_reveal(&mut self) {
        self.timeline
            .projection
            .set_running(work_projection::running(self.product.thread.as_ref()));
        if let Some(ordinal) = self.find_reveal {
            if self.timeline.projection.contains(ordinal) {
                self.timeline.projection.expand(ordinal);
                self.timeline.user_folds.reveal(ordinal);
            } else if !self.has_more && !self.opening {
                self.cancel_find_reveal();
            }
        }
    }

    fn timeline_viewport(&mut self, inset: f32) -> Viewport {
        let history_busy =
            self.opening || self.loading || self.history.active(history_load::Lane::Main);
        let working_since = self.working_since();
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
            working_since,
            inset,
        }
    }

    fn run_frame_actions(&mut self, ui: &mut Ui<'_>, actions: FrameActions) {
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
            self.open_child(child, None);
        }
        if let Some(link) = clicked_link
            && !self.web_link(ui, &link)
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
