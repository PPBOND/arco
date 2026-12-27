use crate::instance::ScopedKey;
use crate::timeline_view::main_document;
use crate::{Conversation, assets, history_actions::Action};
use cpui::{Response, SelectionRange, Ui};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Reply {
    pub id: String,
    pub quote: String,
    pub text: String,
}
impl Reply {
    pub fn message(&self) -> String {
        format!(
            "{}\n\n{}",
            crate::history_actions::quote(&self.quote),
            self.text
        )
    }
}
#[derive(Default)]
pub(crate) struct Selection {
    owner: Option<(u64, String)>,
    range: Option<SelectionRange>,
    revision: Option<u64>,
    text: String,
    anchor: (f32, f32),
    open: bool,
    detached: bool,
    pressing_action: bool,
}
impl Selection {
    fn refresh(
        &mut self,
        timeline: &crate::timeline::Timeline,
        range: Option<SelectionRange>,
    ) -> bool {
        let Some(range) = range else {
            let replaced = self.range.is_some_and(|range| {
                timeline.actions.answer_revision(range.start.order[0]) != self.revision
            });
            if !self.open || replaced || !(self.detached || self.pressing_action) {
                self.range = None;
                self.revision = None;
                self.text.clear();
                self.open = false;
                self.detached = false;
            }
            return false;
        };
        self.detached = false;
        let Some(revision) = timeline.actions.answer_revision(range.start.order[0]) else {
            self.range = None;
            self.revision = None;
            self.text.clear();
            self.open = false;
            return false;
        };
        let moved = self.range != Some(range);
        if moved || self.revision != Some(revision) {
            self.range = Some(range);
            self.revision = Some(revision);
            self.text = timeline.selection_text(range).trim().to_owned();
            self.open = !self.text.is_empty() && (moved || self.open);
        }
        moved
    }
}
/// The original's extra-small ghost button: 24 px high, 12 px text, a 14 px icon, 7 px sides.
fn xs_theme(ui: &Ui<'_>) -> cpui::Theme {
    let mut theme = ui.theme();
    theme.control_height_sm = 24.;
    theme.font_size_sm = 12.;
    theme.radius = theme.radius_sm;
    // Small buttons pad 1.25 and space their icon 0.75 spacings: 7 and 4 px here.
    theme.spacing = 5.6;
    theme
}
fn action_button(ui: &mut Ui<'_>, icon: &str, label: &'static str) -> Response {
    let icon = assets::icon_color_at(ui, icon, false, ui.theme().foreground, 14.);
    let theme = xs_theme(ui);
    ui.with_theme(theme, |ui| {
        ui.button(assets::t(label))
            .icon(&icon)
            .icon_size(14.)
            .ghost()
            .small()
            .response()
    })
}
/// Two buttons of 7 + 14 + 4 + label + 7 px, 2 px apart, inside 4 px padding and a 1 px border.
fn popover_width(ui: &Ui<'_>) -> f32 {
    let font = cpui::Font::new(cpui::FontKind::Ui, 12.);
    let label = |key| ui.font_system().measure(font, assets::t(key)).ceil() + 32.;
    label("selection.quote") + label("selection.reply") + 12.
}
impl Conversation {
    pub(crate) fn selection_actions(&mut self, ui: &mut Ui<'_>, trigger: &Response) {
        let mut state = self.answer_selection(ui);
        let group = main_document(&self.selected);
        let detached = self.timeline.sync_document_selection(ui, group);
        let current = ui.document_selection(group);
        // CPUI clears the text selection on pointer down, before an action
        // clicks on release. The answer can still be replaced during the press.
        state.pressing_action = state.open && (state.pressing_action || ui.input().pressed);
        if current.is_some() {
            state.detached = false;
        } else if detached && state.open {
            state.detached = true;
        }
        let range = current
            .filter(|(range, dragging)| {
                !state.pressing_action
                    && !dragging
                    && range.start.order[0] == range.end.order[0]
                    && self.timeline.actions.is_answer(range.start.order[0])
            })
            .map(|(range, _)| range);
        if state.refresh(&self.timeline, range) {
            let width = ui.window_size().0;
            let (x, y) = ui.pointer().unwrap_or((width / 2., 96.));
            // Centred above the pointer like the original's popover on the selection; the window
            // edge keeps it inside.
            state.anchor = (x - popover_width(ui) / 2., y - 48.);
        }
        if ui.input().scroll != 0.
            || ui.input().scroll_x != 0.
            || ui.input().secondary
            || ui.input().cancel
            || (state.open && self.read_only_thread().is_some())
        {
            state.open = false;
        }
        let (action, holding) = Self::answer_popover(ui, trigger, &mut state);
        // The trigger spans the entire history, so a click in the answer
        // is not an outside click as far as the generic popover is concerned.
        if state.pressing_action && !holding {
            state.open = false;
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        state.pressing_action = holding && state.open;
        if action.is_some() {
            state.open = false;
            ui.clear_document_selection(group);
        }
        if matches!(action, Some(Action::Reply(_))) {
            self.product.composer.reply_anchor =
                cpui::Rect::new(state.anchor.0, state.anchor.1 + 40., 1., 20.);
        }
        self.product.composer.selection_actions = state;
        if let Some(action) = action {
            self.history_action(action);
        }
    }

    fn answer_selection(&mut self, ui: &mut Ui<'_>) -> Selection {
        let mut state = std::mem::take(&mut self.product.composer.selection_actions);
        if !state.owner.as_ref().is_some_and(|(generation, thread)| {
            *generation == self.generation && *thread == self.selected
        }) {
            if let Some((_, thread)) = &state.owner {
                ui.clear_document_selection(main_document(thread));
            }
            ui.clear_document_selection(main_document(&self.selected));
            state = Selection {
                owner: Some((self.generation, self.selected.clone())),
                ..Default::default()
            };
        }
        state
    }

    fn answer_popover(
        ui: &mut Ui<'_>,
        trigger: &Response,
        state: &mut Selection,
    ) -> (Option<Action>, bool) {
        let mut action = None;
        let mut holding = false;
        ui.scoped_key("answer-selection-actions", |ui| {
            ui.popover(trigger)
                .open(&mut state.open)
                .at(state.anchor.0, state.anchor.1)
                .compact()
                .dialog(assets::t("selection.quote"))
                .children(|ui| {
                    ui.row().p(4).gap(2).children(|ui| {
                        let quote = action_button(ui, "quote", "selection.quote");
                        let reply = action_button(ui, "reply", "selection.reply");
                        holding = quote.pressed() || reply.pressed();
                        if quote.clicked() {
                            action = Some(Action::Quote(std::mem::take(&mut state.text)));
                        } else if reply.clicked() {
                            action = Some(Action::Reply(std::mem::take(&mut state.text)));
                        }
                    });
                });
        });
        (action, holding)
    }
    pub(crate) fn reply_dialog(&mut self, ui: &mut Ui<'_>) {
        if !self.product.composer.reply_open {
            return;
        }
        let current = self
            .product
            .dialogs
            .fields
            .get("reply:thread")
            .is_some_and(|thread| thread == self.draft_owner());
        let composer = &self.product.composer;
        let outside = ui.input().pressed
            && ui
                .input()
                .pointer
                .is_some_and(|(x, y)| composer.reply_bounds.is_some_and(|r| !r.contains(x, y)));
        let action = if !current
            || outside
            || (ui.input().preedit.is_empty() && ui.take_key(cpui::Key::Escape))
        {
            crate::review::Edit::Cancel
        } else if let Some(action) = self.reply_card(ui) {
            action
        } else {
            return;
        };
        let composer = &mut self.product.composer;
        composer.reply_open = false;
        composer.reply_shown = false;
        composer.reply_bounds = None;
        // The fields belong to the window, but a parked pane keeps its open flag.
        if !current && self.split.others().any(|pane| pane.product.reply_open) {
            return;
        }
        let fields = &mut self.product.dialogs.fields;
        let thread = fields.remove("reply:thread");
        let quote = fields.remove("reply:quote");
        let text = fields.remove("reply:text");
        let editing = fields.remove("reply:id");
        if let (crate::review::Edit::Save, Some(thread), Some(quote), Some(text)) =
            (action, thread, quote, text)
        {
            self.commit_reply(&thread, &text, quote, editing);
            self.product.composer.request_focus = true;
        }
    }

    fn reply_card(&mut self, ui: &mut Ui<'_>) -> Option<crate::review::Edit> {
        let composer = &mut self.product.composer;
        let anchor = composer.reply_anchor;
        let focus = !composer.reply_shown;
        composer.reply_shown = true;
        let fields = &mut self.product.dialogs.fields;
        let editing = fields.contains_key("reply:id");
        if !fields.contains_key("reply:text") {
            fields.insert("reply:text".into(), String::new());
        }
        let (action, bounds) = ui.scoped_key("reply-selection", |ui| {
            crate::review::card(ui, anchor, None, |ui| {
                let quote = fields.get("reply:quote").map_or("", String::as_str);
                let icon =
                    assets::icon_color_at(ui, "quote", false, ui.theme().muted_foreground, 14.);
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    ui.image(&icon).size(14, 14);
                    ui.text(quote.lines().next().unwrap_or_default())
                        .text_size(12.5)
                        .font_medium()
                        .w_fill()
                        .truncate()
                        .tooltip(quote);
                });
                Self::comment_editor(
                    ui,
                    fields.get_mut("reply:text").unwrap(),
                    crate::review::Destination::Reply { focus, editing },
                    false,
                )
            })
        });
        composer.reply_bounds = Some(bounds);
        action
    }

    fn commit_reply(&mut self, thread: &str, text: &str, quote: String, editing: Option<String>) {
        let replies = self
            .product
            .composer
            .replies
            .entry(thread.to_owned())
            .or_default();
        if let Some(reply) = editing
            .as_ref()
            .and_then(|id| replies.iter_mut().find(|reply| &reply.id == id))
        {
            reply.text = text.trim().into();
        } else {
            replies.push(Reply {
                id: uuid::Uuid::new_v4().to_string(),
                quote,
                text: text.trim().into(),
            });
        }
        self.mark_draft(thread);
    }
    pub(crate) fn composer_replies(&mut self, ui: &mut Ui<'_>, selected: &str, sent: usize) {
        let Some(replies) = self.product.composer.replies.get_mut(selected) else {
            return;
        };
        let mut remove = None;
        let mut edit = None;
        ui.scroll().w_fill().max_h(128).children(|ui| {
            ui.row().w_fill().gap(6).flex_wrap().children(|ui| {
                for (index, reply) in replies.iter().enumerate().skip(sent) {
                    let (chip, close) = ui.key(&reply.id, |ui| {
                        crate::review::chip(
                            ui,
                            assets::t("selection.reply"),
                            &reply.quote,
                            &reply.text,
                        )
                    });
                    if chip.clicked() {
                        edit = Some((reply.clone(), chip.rect()));
                    }
                    if close {
                        remove = Some(index);
                    }
                }
            });
        });
        if let Some(index) = remove {
            replies.remove(index);
            self.mark_draft(selected);
        }
        if let Some((reply, anchor)) = edit {
            for (key, value) in [
                ("reply:id", reply.id),
                ("reply:thread", selected.into()),
                ("reply:quote", reply.quote),
                ("reply:text", reply.text),
            ] {
                self.product.dialogs.fields.insert(key.into(), value);
            }
            self.product.composer.reply_anchor = anchor;
            self.product.composer.reply_open = true;
            self.product.composer.reply_shown = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_driver::Driver;
    use cpui::accesskit::Role;

    fn answer(text: &str, streaming: bool) -> arco_proto::Item {
        arco_proto::Item {
            id: "answer".into(),
            ordinal: 1,
            ts: None,
            turn_id: None,
            kind: arco_proto::ItemKind::AgentMessage {
                text: text.into(),
                streaming,
            },
        }
    }
    fn selected() -> SelectionRange {
        SelectionRange {
            start: cpui::SelectionPoint {
                order: [1, 0, 0],
                byte: 0,
            },
            end: cpui::SelectionPoint {
                order: [1, 0, 0],
                byte: 6,
            },
        }
    }
    #[test]
    fn replacing_a_whole_page_invalidates_the_cached_quote_even_if_revisions_match() {
        let mut app = crate::render_tests::conversation_fixture();
        app.timeline = Default::default();
        app.timeline.set(answer("before", false));
        let state = &mut app.product.composer.selection_actions;
        state.owner = Some((app.generation, app.selected.clone()));
        state.refresh(&app.timeline, Some(selected()));
        state.pressing_action = true;
        let before = state.revision;
        assert_eq!(state.text, "before");
        let snapshot = serde_json::from_value(serde_json::json!({
            "thread":app.product.thread,"seq":1,"items":[answer("after!", false)],"hasMore":false,
            "options":[],"commands":[],"queue":[],"usage":arco_proto::ThreadUsage::default()
        }))
        .unwrap();
        app.timeline.provisional = true;
        app.begin_history_open(app.generation, snapshot);
        app.finish_history_for_test();
        assert_eq!(app.timeline.actions.answer_revision(1), before);
        let state = &app.product.composer.selection_actions;
        assert!(state.owner.is_none() && !state.pressing_action);
        assert!(state.text.is_empty() && !state.open && state.range.is_none());
    }

    #[test]
    fn the_same_range_refreshes_its_quote_after_a_full_answer_replacement() {
        let mut timeline = crate::timeline::Timeline::default();
        timeline.set(answer("before text", false));
        let mut state = Selection::default();
        assert!(state.refresh(&timeline, Some(selected())));
        assert_eq!(state.text, "before");
        let old = state.revision;
        timeline.set(answer("after! text", false));
        assert!(!state.refresh(&timeline, Some(selected())));
        assert_ne!(state.revision, old);
        assert_eq!(state.text, "after!");
        assert!(state.open);
        state.open = false;
        timeline.set(answer("short text", false));
        state.refresh(&timeline, Some(selected()));
        assert_eq!(state.text, "short");
        assert!(!state.open);
    }
    #[test]
    fn appends_and_an_identical_final_snapshot_keep_the_existing_selected_text() {
        let mut timeline = crate::timeline::Timeline::default();
        let mut text = String::from("stable selection");
        timeline.set(answer(&text, true));
        let mut state = Selection::default();
        state.refresh(&timeline, Some(selected()));
        let revision = state.revision;
        let retained = state.text.as_ptr();
        for _ in 0..192 {
            timeline.delta("answer", " append");
            text.push_str(" append");
            assert!(!state.refresh(&timeline, Some(selected())));
            assert_eq!(state.text.as_ptr(), retained);
            assert_eq!(state.revision, revision);
        }
        timeline.set(answer(&text, false));
        assert!(!state.refresh(&timeline, Some(selected())));
        assert_eq!(state.text, "stable");
        assert_eq!(state.text.as_ptr(), retained);
        assert_eq!(state.revision, revision);
        assert!(state.open);
    }
    #[test]
    fn clearing_a_selection_discards_the_quote_and_reselecting_it_reopens() {
        let mut timeline = crate::timeline::Timeline::default();
        timeline.set(answer("before text", false));
        let mut state = Selection::default();
        state.refresh(&timeline, Some(selected()));
        state.refresh(&timeline, None);
        assert!(!state.open && state.text.is_empty() && state.range.is_none());
        assert!(state.refresh(&timeline, Some(selected())));
        assert!(state.open);
    }
    #[test]
    fn an_unmappable_live_selection_keeps_its_detached_quote_snapshot() {
        let mut timeline = crate::timeline::Timeline::default();
        timeline.set(answer("", true));
        // The next line turns these words into the head of a table.
        timeline.delta("answer", "name | size\n");
        let mut range = selected();
        range.end.byte = 11;
        let mut state = Selection::default();
        state.refresh(&timeline, Some(range));
        timeline.track_selection(Some(range));
        assert_eq!(state.text, "name | size");
        timeline.delta("answer", "--- | ---\n\n");
        assert_eq!(timeline.track_selection(Some(range)), Some(None));
        state.detached = true;
        state.refresh(&timeline, None);
        assert_eq!(state.text, "name | size");
        assert!(state.open);
        timeline.set(answer("name | size\n--- | ---\n\n", false));
        state.refresh(&timeline, None);
        assert_eq!(state.text, "name | size");
        assert!(state.open);
    }
    #[test]
    fn a_replaced_or_removed_answer_cannot_keep_an_orphaned_open_quote() {
        let mut timeline = crate::timeline::Timeline::default();
        timeline.set(answer("before text", false));
        let mut state = Selection::default();
        state.refresh(&timeline, Some(selected()));
        timeline.set(answer("replacement", false));
        state.refresh(&timeline, None);
        assert!(!state.open && state.text.is_empty() && state.range.is_none());
        state.refresh(&timeline, Some(selected()));
        timeline.set(arco_proto::Item {
            kind: arco_proto::ItemKind::user(Vec::new()),
            ..answer("", false)
        });
        state.refresh(&timeline, Some(selected()));
        assert!(!state.open && state.text.is_empty() && state.range.is_none());
    }

    #[test]
    fn a_held_quote_needs_the_same_answer_and_a_writable_composer() {
        struct Page(Conversation);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let (_, trigger) = ui.column().fill().children_with_response(|_| {});
                self.0.selection_actions(ui, &trigger);
            }
        }

        for writable in [false, true] {
            let mut app = crate::render_tests::conversation_fixture();
            app.product.thread.as_mut().unwrap().resumable = writable;
            app.timeline = Default::default();
            app.timeline.set(answer("before text", false));
            let state = &mut app.product.composer.selection_actions;
            state.owner = Some((app.generation, app.selected.clone()));
            state.refresh(&app.timeline, Some(selected()));
            state.detached = true;
            state.anchor = (40., 40.);
            let mut d = Driver::new(Page(app));
            d.frame();
            assert_eq!(d.app.0.product.composer.selection_actions.open, writable);
            if !writable {
                continue;
            }
            let button = d.node(Role::Button, assets::t("selection.quote"));
            d.ctx.input.pointer = Some(crate::test_driver::center(&button));
            (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
            d.frame();
            assert!(d.app.0.product.composer.selection_actions.pressing_action);
            d.app.0.timeline.set(answer("replacement", false));
            (d.ctx.input.released, d.ctx.input.down) = (true, false);
            d.frame();
            assert!(d.app.0.drafts.is_empty());
            assert!(!d.app.0.product.composer.selection_actions.open);
        }
    }

    #[test]
    fn reply_edits_and_removal_leave_the_pending_prefix_alone() {
        struct Page(Conversation);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let owner = self.0.draft_owner().to_owned();
                self.0.composer_replies(ui, &owner, 1);
                self.0.reply_dialog(ui);
            }
        }

        let mut app = Conversation::default();
        let owner = ":child:codex:fixture";
        app.product.new_draft_key = owner.into();
        let reply = |s: &str| Reply {
            id: s.into(),
            quote: "Quoted passage".into(),
            text: s.into(),
        };
        app.product
            .composer
            .replies
            .insert(owner.into(), vec![reply("pending"), reply("edit me")]);
        let mut d = Driver::with_size(Page(app), 640., 480.);
        for save in [false, true] {
            d.click(Role::Button, "edit me");
            d.frame();
            assert!(d.app.0.product.composer.reply_bounds.is_some());
            d.key(cpui::Key::SelectAll);
            d.type_text("updated");
            let button = if save { "common.save" } else { "common.cancel" };
            d.click(Role::Button, assets::t(button));
            d.frame();
            let composer = &d.app.0.product.composer;
            assert!(!composer.reply_open && composer.reply_bounds.is_none());
            assert_eq!(composer.replies[owner][0], reply("pending"));
            assert_eq!(
                composer.replies[owner][1].text,
                if save { "updated" } else { "edit me" }
            );
        }
        d.click(Role::Button, assets::t("common.close"));
        assert_eq!(d.app.0.product.composer.replies[owner], [reply("pending")]);
    }

    #[test]
    fn a_reply_edited_after_send_is_retained_by_the_old_receipt() {
        let mut app = Conversation::default();
        app.product.connected = true;
        app.selected = "chat".into();
        app.product.composer.replies.insert(
            "chat".into(),
            vec![Reply {
                id: "first".into(),
                quote: "中文\nanswer".into(),
                text: "old".into(),
            }],
        );
        app.send_draft();
        let receipt = app.product.next;
        if let crate::application::Pending::Sent { params, .. } = &app.product.pending[&receipt] {
            assert_eq!(params["content"][0]["text"], "> 中文\n> answer\n\nold");
        } else {
            panic!("reply-only send");
        }
        app.product.composer.replies.get_mut("chat").unwrap()[0].text = "edited".into();
        app.receive_reply(receipt, serde_json::json!({}));
        assert_eq!(app.product.composer.replies["chat"][0].text, "edited");
    }
}
