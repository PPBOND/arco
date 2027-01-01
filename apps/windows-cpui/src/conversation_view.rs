use super::*;
use crate::{continuity::Above, instance::ScopedKey};

#[path = "conversation_view/header.rs"]
mod header;
#[path = "conversation_view/rows.rs"]
mod rows;
#[path = "conversation_view/scroll.rs"]
mod scroll;
mod width;

/// What a row of the timeline keeps free on each side. The same on both, so that its words begin
/// and end where the composer does.
pub(crate) const ROW_PAD: f32 = 22.;

#[derive(Default)]
struct FrameActions {
    review: Option<crate::workspace::turn::Review>,
    clicked_link: Option<String>,
    picture: Option<crate::inline_images::Opening>,
    editor_path: Option<String>,
    message_action: Option<history_actions::Action>,
    group_toggle: Option<u64>,
    tool_requests: Vec<(String, u64, u64)>,
    child_action: Option<crate::child::Action>,
    responses: Vec<(String, arco_proto::RequestResolution)>,
    grown: crate::inline_images::Grown,
}

struct Viewport {
    trim: usize,
    /// How many rows of earlier sessions stand above the open one.
    past: usize,
    /// What stands above the first message of the open session, and above the first of those.
    line: Option<Above>,
    past_line: Option<Above>,
    /// The open session has more before what is loaded.
    native_more: bool,
    items: usize,
    busy: bool,
    working: bool,
    inset: f32,
}

impl Viewport {
    fn line(&self, row: usize) -> Option<&Above> {
        if row == self.past {
            self.line.as_ref()
        } else {
            self.past_line.as_ref().filter(|_| row == 0)
        }
    }

    /// The space above the message and the model heading that shares it.
    fn lead<'a>(
        &self,
        past: &'a crate::continuity::Past,
        row: usize,
        scale: f32,
    ) -> (f32, Option<&'a crate::continuity::Speaker>) {
        let speaker = self.past.checked_sub(row + 1).and_then(|i| past.heading(i));
        let line = self.line(row).map_or(0., |_| Above::HEIGHT);
        let height = line + if speaker.is_some() { rows::NAME } else { 0. };
        (scale * height, speaker)
    }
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
        if self.cards() {
            return self.panes(ui, right);
        }
        let size = (ui.available_width(), self.conversation_height(ui));
        self.split.grid.set_size(size);
        self.conversation_alone(ui, right);
    }

    /// The conversation in the view, in the place of one pane.
    pub(crate) fn conversation_alone(&mut self, ui: &mut Ui<'_>, right: f32) {
        // Without a connection it is read again anyway, once there is one.
        if self.product.connected && std::mem::take(&mut self.behind) {
            self.reopen();
        }
        // The pane owns its width. A new thread resets focus and scroll state
        // but must not fall back to the whole window for its first layout.
        let (width, drawn) = (ui.available_width(), self.view);
        crate::instance::within_pane(self.pane_scope(), || {
            ui.scoped_key(("primary-conversation", drawn), |ui| {
                self.show_again(ui);
                self.conversation_inner(ui, width, right);
                if (!self.selected.is_empty() || self.product.new_thread_open)
                    && !self.wide_team_launch()
                {
                    self.column_grips(ui, width);
                }
            });
        });
        // Something in it started a new conversation. From the next frame on the message box has
        // another key, and has to ask for the keyboard again.
        if self.view != drawn && self.product.new_thread_open {
            self.product.composer.request_focus = true;
            ui.request_repaint();
        }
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
        if let Some(first) = &self.product.composer.starting {
            let starting =
                self.selected.is_empty() && self.product.pending_sends.contains(self.draft_owner());
            if first.generation == self.generation && (starting || self.opening) {
                let zh = assets::language(&self.product.prefs).starts_with("zh");
                ui.column().fill().overflow_hidden().children(|ui| {
                    let shown = (first.preview.as_str(), first.attachments, false);
                    crate::user_message::outgoing(ui, inset, shown, true, false, zh);
                });
                self.composer(ui, inset);
                return;
            }
            self.product.composer.starting = None;
        }
        if self.selected.is_empty() {
            self.new_view(ui);
            return;
        }
        self.find_bar(ui);
        // The rows below count what shows now.
        if self.timeline.reveal_frame(ui.elapsed()) {
            ui.request_repaint_after(crate::timeline::reveal::STEP);
        }
        if self.product.connected
            && let Some(wait) = self.poll_past()
        {
            ui.request_repaint_after(wait);
        }
        let viewport = self.timeline_viewport(Self::rows_inset(inset));
        // An empty active session can still have earlier sessions to load or retry.
        if (self.opening || self.open_error.is_some() || viewport.line.is_none())
            && self.history_placeholder(ui, inset)
        {
            return;
        }
        let mut actions = FrameActions::default();
        let response = ui.key(self.view, |ui| {
            // Wide rows must not increase the pane width used to center the next frame.
            ui.row().fill().overflow_hidden().children(|ui| {
                let now = |spot| self.row_of(&viewport, spot).map(|(_, spot)| spot);
                let mut leads = crate::reading::Leads::begin(ui, now);
                // Newly visible rows usually fill the same column as their neighbors.
                let body = width - 2. * (viewport.inset + ROW_PAD);
                let (list, asked) = ui.with_width_estimate(body, |ui| {
                    self.conversation_rows(ui, &viewport, &mut leads, &mut actions)
                });
                crate::inline_images::hold_view(ui, &list, viewport.items, &actions.grown);
                self.update_scroll(ui, &list, &viewport, leads, asked);
                list
            })
        });
        self.selection_actions(ui, &response);
        self.run_frame_actions(ui, actions);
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

    fn update_find_reveal(&mut self) {
        if let Some(ordinal) = self.find_reveal {
            if self.timeline.projection.contains(ordinal) {
                self.resolve_find_part(ordinal);
                self.timeline.projection.expand(ordinal);
                self.timeline.user_folds.reveal(ordinal);
            } else if !self.has_more && !self.opening {
                self.cancel_find_reveal();
            }
        }
    }

    /// Timeline rows have room for actions and the scroll rail beside them.
    /// Count it inside the gutters. Never let a selection drag end on the timeline rail or cover the
    /// jump button in a narrow split. The composer has no rail of its own.
    pub(super) fn rows_inset(column: f32) -> f32 {
        (column - ROW_PAD).max(20.)
    }

    fn timeline_viewport(&mut self, inset: f32) -> Viewport {
        let working = self.working_since().is_some();
        let projection = &mut self.timeline.projection;
        projection.set_running(work_projection::at_work(self.product.thread.as_ref()));
        projection.set_aside(working);
        self.update_find_reveal();
        let busy = self.opening || self.loading || self.history.active(history_load::Lane::Main);
        let projection = &self.timeline.projection;
        let past = &self.product.continuity.past;
        // On return to an older member its native prefix already occurs
        // in the logical segments. Keep its live suffix in the normal renderer.
        let first = past.first;
        let trim = if first == 0 || self.timeline.oldest.is_some_and(|oldest| oldest >= first) {
            0
        } else if projection.is_user(first) {
            // A user message starts at its indexed row, never inside a folded work group.
            projection.position(first, 0)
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
        // Something in between is not loaded then. Only a reader who comes back to an earlier
        // session sees it all the same.
        let place = self.restore.or(self.bookmarks.get(&self.selected).copied());
        let there = place.is_some_and(|place| place.is_past());
        let rows = if native_more && !there {
            0
        } else {
            past.lines()
        };
        let mut past_line = past.above(self.handed_on());
        let line = if native_more {
            Some(match &self.history.failed {
                Some(reason) => Above::Failed(reason.clone()),
                None if !busy && projection.len() == 0 => Above::More,
                None => Above::Older { busy },
            })
        } else {
            past_line.take_if(|_| rows == 0)
        };
        Viewport {
            trim,
            past: rows,
            line,
            past_line,
            native_more,
            items: projection.len() - trim + rows,
            busy,
            working,
            inset,
        }
    }

    fn run_frame_actions(&mut self, ui: &mut Ui<'_>, actions: FrameActions) {
        if let Some(review) = actions.review {
            self.open_turn_review(review);
            ui.request_repaint();
        }
        if let Some(opening) = actions.picture {
            let thread = self.product.thread.as_ref();
            let cwd = thread.and_then(|thread| thread.cwd.as_deref());
            let cwd = cwd.unwrap_or(&self.product.cwd);
            let slides = crate::image_viewer::slides(&self.timeline, &self.selected, cwd);
            self.viewer.open_among(ui, opening, slides);
        }
        let FrameActions {
            message_action,
            group_toggle,
            tool_requests,
            child_action,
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
            self.timeline.click_code(ordinal, part, ui.waker());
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
        if let Some(child) = child_action {
            match child {
                crate::child::Action::Open(id) => {
                    self.open_from(ui, id.clone());
                    self.locate_session(&id);
                    return;
                }
                crate::child::Action::Preview(id) => self.open_child(id, None),
                crate::child::Action::Stop(id) => self.stop_child(&id),
                crate::child::Action::Archive(id, away) => self.archive_child(&id, away),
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

#[cfg(test)]
mod tests {
    use crate::{Conversation, assets, render_tests::conversation_fixture, test_driver};
    use arco_proto::{ContentBlock, Item, ItemKind};
    use cpui::accesskit::Role;
    use serde_json::json;

    struct Page(Conversation);

    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            assets::set_current(&self.0.product.prefs, ui.theme().is_dark());
            ui.column().fill().children(|ui| self.0.conversation(ui));
        }
    }

    fn driver(app: Conversation) -> test_driver::Driver<Page> {
        let mut d = test_driver::Driver::with_size(Page(app), 1152., 800.);
        d.frame();
        d
    }

    fn latest_page() -> Conversation {
        let mut app = conversation_fixture();
        app.timeline = Default::default();
        for ordinal in [100, 101] {
            app.timeline.set(Item {
                id: format!("message-{ordinal}"),
                ordinal,
                ts: None,
                turn_id: None,
                kind: ItemKind::user(vec![ContentBlock::Text {
                    text: format!("Message {ordinal}"),
                }]),
            });
        }
        app.product.connected = true;
        app.has_more = true;
        app.history_before = Some(100);
        app
    }

    #[test]
    fn a_returning_session_trims_only_rows_before_its_active_segment() {
        let mut app = latest_page();
        for (first, trim, more) in [
            (99, 0, true),
            (100, 0, false),
            (101, 1, false),
            (102, 2, false),
        ] {
            app.product.continuity.past.first = first;
            let viewport = app.timeline_viewport(0.);
            assert_eq!((viewport.trim, viewport.native_more), (trim, more));
        }
    }

    #[test]
    fn paged_find_reveals_the_matching_block_after_a_failed_page_and_retry() {
        use crate::{backend::Update, reading::Place};
        for global in [false, true] {
            let mut app = latest_page();
            app.snapshot_ready = true;
            app.product.finder.query = "needle".into();
            if global {
                app.search_jump = Some(("older".into(), "unique".into()));
                app.resolve_search_jump();
            } else {
                app.submit_find();
            }
            app.receive_reply(
                app.product.next,
                json!({"matches":[{"itemId":"older","ordinal":40,"count":2}]}),
            );
            if !global {
                app.step_find(true);
            }
            app.earlier();
            let generation = app.generation;
            app.update_model(Update::ThreadFailed(
                generation,
                "busy".into(),
                "Busy".into(),
            ));
            app.update_find_reveal();
            assert!(app.history.failed.is_some() && !app.loading);
            assert_eq!(app.find_reveal, Some(40));
            app.earlier();
            let item = Item {
                id: "older".into(),
                ordinal: 40,
                ts: None,
                turn_id: None,
                kind: ItemKind::AgentMessage {
                    text: format!("needle\n\n{}unique needle", "body\n\n".repeat(48)),
                    streaming: false,
                },
            };
            let page = arco_proto::rpc::ThreadItemsResult {
                seq: None,
                items: vec![item],
                has_more: false,
            };
            app.update_model(Update::Earlier(generation, page));
            app.finish_history_for_test();
            app.update_find_reveal();
            assert_eq!(
                app.restore,
                Some(Place::item(40, 49, 0.)),
                "global={global}"
            );
        }
    }

    #[test]
    fn a_rail_jump_supersedes_a_pending_global_search_lookup() {
        let mut app = latest_page();
        app.search_jump = Some(("remote".into(), "needle".into()));
        app.resolve_search_jump();
        let pending = app.product.next;
        let mut d = driver(app);
        assert!(d.app.0.search_jump.is_some());
        d.click(Role::Slider, assets::t("thread.rail"));
        assert!(d.app.0.search_jump.is_none());
        d.app.0.receive_reply(
            pending,
            json!({"matches":[{"ordinal":1,"itemId":"remote","count":1}]}),
        );
        assert!(d.app.0.find_reveal.is_none());
    }

    #[test]
    fn a_hidden_page_keeps_the_history_retry_available() {
        let mut app = conversation_fixture();
        app.timeline = Default::default();
        app.timeline.set(Item {
            id: "empty".into(),
            ordinal: 100,
            ts: None,
            turn_id: None,
            kind: ItemKind::AgentMessage {
                text: String::new(),
                streaming: false,
            },
        });
        assert_eq!(app.timeline.projection.len(), 0);
        app.has_more = true;
        app.history_before = Some(100);
        let place = crate::reading::Place::item(50, 0, 0.);
        app.restore = Some(place);
        app.product.connected = false;
        let mut d = driver(app);
        assert!(!d.app.0.loading, "no history reads while disconnected");
        d.app.0.product.connected = true;
        // A successful reopen validates the cursor before the bookmark can page back.
        d.app.0.snapshot_ready = true;
        d.frame();
        assert!(d.app.0.loading);
        let generation = d.app.0.generation;
        d.app.0.update_model(crate::backend::Update::ThreadFailed(
            generation,
            "busy".into(),
            "Busy".into(),
        ));
        d.frame();
        d.frame();
        assert!(!d.app.0.loading);
        d.click(Role::Button, "重试");
        assert!(d.app.0.loading && d.app.0.history.failed.is_none());
        assert_eq!(d.app.0.restore, Some(place));
    }

    #[test]
    fn an_empty_active_session_can_retry_and_restore_an_earlier_session() {
        let mut app = conversation_fixture();
        app.timeline = Default::default();
        app.product.connected = true;
        app.snapshot_ready = true;
        let place = crate::reading::Place {
            spot: crate::reading::Spot::Past(1, 0, 0),
            above: 0.,
        };
        app.bookmarks.insert(app.selected.clone(), place);
        app.request_past();
        app.reject_reply(app.product.next, "busy".into(), "Busy".into());
        let mut d = driver(app);
        d.click(Role::Button, "重试");
        assert_eq!(d.app.0.restore, Some(place));
        let retry = d.app.0.product.next;
        d.app.0.receive_reply(
            retry,
            json!({"root":"first","revision":1,"first":0,"next":null,
                "page":{"threadId":"codex:first","segment":1,"before":null,
                    "rows":[{"role":"Assistant","text":"Earlier answer"}]}}),
        );
        d.frame();
        d.frame();
        assert!(d.app.0.restore.is_none());
        assert!(
            d.nodes()
                .iter()
                .any(|(_, n)| n.value() == Some("Earlier answer"))
        );
    }

    #[test]
    fn returning_the_width_handle_to_its_origin_undoes_the_drag() {
        let mut d = driver(conversation_fixture());
        let width = d.app.0.column_target();
        let grip = d.node(Role::Slider, assets::t("settings.chatWidth"));
        let (x, y) = test_driver::center(&grip);
        d.ctx.input.pointer = Some((x, y));
        (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
        d.frame();
        d.ctx.input.pointer = Some((x - 40., y));
        d.frame();
        assert_ne!(d.app.0.column_target(), width);
        d.ctx.input.pointer = Some((x, y));
        (d.ctx.input.released, d.ctx.input.down) = (true, false);
        d.frame();
        assert_eq!(d.app.0.column_target(), width);
        assert!(d.app.0.product.prefs["chatColumnWidth"].is_null());
    }
}
