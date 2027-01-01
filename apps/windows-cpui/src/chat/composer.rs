use super::{
    ContentBlock, Conversation, Key, Pending, ThreadStatus, Ui, assets, composer_style, json,
    pick_attachment_files, picked_attachment_files,
};

mod editor;
mod toolbar;

/// Own the draft and any user actions for one draw. Restore the body and
/// attachments before dispatching a send, even when focus changed mid-frame.
#[derive(Default)]
struct ComposerFrame {
    selected: String,
    draft: String,
    attachments: Vec<ContentBlock>,
    sent_attachments: usize,
    sent_reviews: usize,
    sent_replies: usize,
    composer_input: Option<cpui::Response>,
    draft_changed: bool,
    image_added: bool,
    remove_attachment: Option<usize>,
    remove_review: Option<String>,
    preview: Option<crate::document::Picture>,
    send: bool,
    send_mode: Option<String>,
    stop: bool,
    creating: bool,
    can_send: bool,
    switching: bool,
    can_cancel: bool,
}

mod layout;
/// The corners of the message card.
const CORNER: f32 = 22.;
const STOP_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

fn task_card_room(height: f32, scale: f32, attachments: bool, pending: bool) -> f32 {
    // Leave room for the toolbar, footer, a multiline draft and a little history.
    // With less space, keep a single line of tasks above the approval and input.
    let reserved = 224. * scale.max(1.) + if attachments { 72. } else { 0. };
    if pending || height - reserved < 84. {
        32.
    } else {
        (height - reserved).min(132.)
    }
}

impl Conversation {
    pub(crate) fn composer(&mut self, ui: &mut Ui<'_>, inset: f32) {
        if self.read_only_thread().is_some() {
            // There is no message box to put the keyboard in.
            self.product.composer.request_focus = false;
            self.read_only_footer(ui, inset);
            return;
        }
        if !self.selected.is_empty()
            && self.workflow_entry_available()
            && self.workflow_launch(ui, inset)
        {
            ui.column().w_fill().h(12).children(|_| {});
            return;
        }
        // Keep the turn status outside both scroll areas, including while history opens.
        let status_height = if let Some(since) = self.working_since() {
            let now = self.timeline.now();
            if crate::work_log::working(ui, Self::rows_inset(inset), since, &now)
                && let Some(ordinal) = now.step
            {
                self.show_step(ordinal);
                ui.request_repaint_after(std::time::Duration::ZERO);
            }
            crate::work_log::WORKING * ui.theme().text_scale
        } else {
            0.
        };
        self.preload_models(ui);
        let owner = (
            self.view,
            self.draft_owner(),
            self.product.agent.as_str(),
            self.product.cwd.as_str(),
        );
        let height = (self.conversation_height(ui)
            - 48.
            - status_height
            - if self.product.finder.open { 36. } else { 0. })
        .max(32.);
        // Finish hashing before the closure borrows the conversation mutably.
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut key = DefaultHasher::new();
        owner.hash(&mut key);
        ui.key(("composer", key.finish()), |ui| {
            ui.scroll()
                .w_fill()
                .max_h(height)
                .stick_to_end()
                .children(|ui| self.composer_inner(ui, inset, height));
        });
    }

    fn composer_inner(&mut self, ui: &mut Ui<'_>, inset: f32, height: f32) {
        let selected = self.draft_owner().to_owned();
        // Use one bottom-anchored viewport. On a very short pane tasks can scroll
        // out above the approvals, never pushing Send or Stop below the pane.
        let room = task_card_room(
            height,
            ui.theme().text_scale,
            self.product.composer.attachments.contains_key(&selected),
            !self.timeline.requests.is_empty() || !self.product.queue.is_empty(),
        );
        let cards = ui.key("team-cards", |ui| self.team_cards(ui, inset, room));
        // The first message of a conversation waiting for its new worktree is sent as it was
        // when the user sent it, so the card stays as it is until then.
        let creating = self.creating_worktree();
        // What comes and goes above the message must not give it another identity. It would lose the
        // keyboard while somebody types.
        ui.key("notices", |ui| {
            self.composer_notices(ui, inset, &selected, creating);
        });
        // File picks and continuation controls read or edit the stored draft above.
        let draft = self.drafts.remove(&selected).unwrap_or_default();
        let can_send = self.composer_enabled();
        let attachments = self.product.composer.attachments.take_for_view(&selected);
        let switching = self.product.continuity.routes.contains_key(&selected);
        let can_cancel = switching && !self.switch_busy(&selected);
        let mut frame = ComposerFrame {
            selected,
            draft,
            attachments,
            creating,
            can_send,
            switching,
            can_cancel,
            ..Default::default()
        };
        // Keep the submitted chips in the saved draft until delivery settles.
        // New additions follow them and remain editable while waiting.
        if self.product.pending_sends.contains(&frame.selected) {
            for pending in self.product.pending.values() {
                if let Pending::Sent {
                    thread,
                    attachments,
                    reviews,
                    replies,
                    params,
                    ..
                } = pending
                    && thread == &frame.selected
                    && params["recoverOnly"] != true
                {
                    frame.sent_attachments = *attachments;
                    frame.sent_reviews = reviews.len();
                    frame.sent_replies = replies.len();
                    break;
                }
            }
        }
        let rows = layout::max_rows(
            ui,
            height - cards,
            frame.attachments.len() > frame.sent_attachments,
        );
        self.composer_tray(ui, inset, rows, &mut frame);
        self.commit_composer(ui, frame);
    }

    fn composer_tray(&mut self, ui: &mut Ui<'_>, inset: f32, rows: u32, frame: &mut ComposerFrame) {
        let theme = ui.theme();
        #[cfg(windows)]
        let bottom = if self.ssh.footer == crate::ssh::Footer::Below {
            4
        } else {
            8
        };
        #[cfg(not(windows))]
        let bottom = 8;
        // Release both side insets when the compact Plan switch needs the last two pixels.
        let tray_width = ui.available_width() - 2. * inset;
        let compact_usage = (!self.selected.is_empty() && tray_width < 360.)
            || (tray_width < 540. * theme.text_scale && self.product.usage.output_speed.is_some());
        let dark = theme.is_dark();
        // The edge is a hairline, or takes the accent color while the reader writes.
        let edge = if ui.files_hovering() && !frame.creating && self.takes_drop(ui) {
            theme.accent
        } else if self.product.composer.focused {
            let share = if dark { 0.72 } else { 0.62 };
            theme.surface.mix(theme.accent, share)
        } else {
            let share = if dark { 0.14 } else { 0.1 };
            theme.surface.mix(theme.foreground, share)
        };
        // The shadow stays within the room above and beside the card, off the conversation.
        let shade = cpui::Color::hex(0x14182b).alpha(if dark { 0.34 } else { 0.09 });
        ui.column()
            .w_fill()
            .mx(inset)
            .mt(if self.product.queue.is_empty() { 12 } else { 6 })
            .mb(bottom)
            .gap(2)
            .children(|ui| {
                let (_, card) = ui
                    .column()
                    .w_fill()
                    .disabled(frame.creating)
                    .p(1)
                    .gap(0)
                    .rounded(CORNER)
                    .border(1, edge)
                    .bg(theme.surface)
                    .shadow(11, 3, shade)
                    .children_with_response(|ui| self.composer_card(ui, frame, rows));
                let rect = card.rect();
                if self
                    .composer_bounds
                    .is_none_or(|r| rect.right() >= r.right())
                {
                    self.composer_bounds = Some(rect);
                }
                // Child controls handle their own hits. The card receives only the empty
                // space around the editor, including padding below a single line.
                if card.clicked()
                    && !frame.creating
                    && let Some(input) = frame.composer_input
                {
                    ui.focus(&input);
                    self.product.composer.focused = true;
                }
                self.tray_footer(ui, self.selected.is_empty(), compact_usage, tray_width);
            });
    }

    fn tray_footer(&mut self, ui: &mut Ui<'_>, new_thread: bool, compact_usage: bool, width: f32) {
        // What the message goes to and what it draws on, below the card. The project's icon
        // stands below the button that adds files.
        ui.row()
            .w_fill()
            .min_h(layout::FOOTER_MIN_HEIGHT)
            .px(8)
            .gap(if compact_usage { 4 } else { 12 })
            .items_center()
            .children(|ui| {
                // The wrapping project row can measure itself wider than its
                // parent. Reserve both insets, gap and the compact usage icon.
                let place_width = if compact_usage && !new_thread {
                    (width - 16. - 4. - ui.theme().control_height_sm).max(0.)
                } else {
                    width
                };
                self.place_controls(ui, new_thread, place_width);
                self.usage_footer(ui);
                if !new_thread {
                    self.usage_button(ui, compact_usage);
                }
            });
    }
    fn composer_card(&mut self, ui: &mut Ui<'_>, frame: &mut ComposerFrame, rows: u32) {
        let has_replies = self
            .product
            .composer
            .replies
            .get(&frame.selected)
            .is_some_and(|replies| replies.len() > frame.sent_replies);
        if has_replies {
            ui.column()
                .w_fill()
                .px(12)
                .pt(12)
                .children(|ui| self.composer_replies(ui, &frame.selected, frame.sent_replies));
        }
        let (has_reviews, removed) = self.review_notes(ui, &frame.selected, frame.sent_reviews);
        frame.remove_review = removed;
        self.show_attachments(ui, frame);
        let (has_text, side_command) = ui.key("draft", |ui| self.draft_editor(ui, frame, rows));
        let has_content = has_text
            || frame.attachments.len() > frame.sent_attachments
            || has_reviews
            || has_replies;
        self.composer_toolbar(ui, frame, has_content, side_command);
    }

    fn commit_composer(&mut self, ui: &mut Ui<'_>, frame: ComposerFrame) {
        let ComposerFrame {
            selected,
            draft,
            mut attachments,
            mut draft_changed,
            remove_review,
            image_added,
            remove_attachment,
            preview,
            send,
            send_mode,
            stop,
            creating,
            ..
        } = frame;
        draft_changed |= remove_review.is_some() || remove_attachment.is_some();
        if let Some(id) = remove_review
            && let Some(notes) = self.product.composer.reviews.get_mut(&selected)
        {
            notes.retain(|note| note.id() != id);
        }
        if let Some(index) = remove_attachment {
            attachments.remove(index);
        }
        if let Some(picture) = preview {
            self.viewer
                .open(ui, std::rc::Rc::new(std::cell::RefCell::new(picture)));
        }
        self.product.composer.attachments.restore_view(
            &selected,
            attachments,
            image_added || remove_attachment.is_some(),
        );
        if draft_changed
            && !send
            && !stop
            && !creating
            && !draft.trim().is_empty()
            && !draft.trim_start().starts_with('/')
            && !self.product.completions.completing()
            && (!self.selected.is_empty() || !frame.switching || self.product.agent == "dario")
            && selected == self.draft_owner()
        {
            self.warm_typed_draft();
        }
        if !draft_changed && !send && !stop {
            self.drafts.insert(selected, draft);
            return;
        }
        self.drafts.insert(selected.clone(), draft);
        if draft_changed {
            self.mark_draft(&selected);
        }
        if stop {
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        self.composer_actions(&selected, send, send_mode, stop);
    }

    pub(crate) fn stopping(&self) -> bool {
        // Some providers acknowledge cancel before the final turn event.
        self.product.composer.stopping.as_ref().is_some_and(|stop| {
            stop.generation == self.generation
                && stop.after == self.timeline.last_end
                && (self.product.pending.contains_key(&stop.request)
                    || stop.started.elapsed() < STOP_GRACE)
        })
    }

    fn composer_actions(
        &mut self,
        selected: &str,
        send: bool,
        send_mode: Option<String>,
        stop: bool,
    ) {
        // Dispatch only after the draft and attachments have returned to their owner.
        if stop && self.product.connected && selected == self.selected && !self.stopping() {
            self.product.composer.stopping = Some(crate::application::StopRequest {
                generation: self.generation,
                after: self.timeline.last_end,
                request: self.product.next + 1,
                started: std::time::Instant::now(),
            });
            self.action("threads.interrupt", json!({"threadId":selected}));
            #[cfg(windows)]
            if let Some(backend) = &mut self.backend {
                backend.resume_foreground();
            }
        } else if !stop && selected == self.draft_owner() && send {
            self.send_draft_mode(send_mode);
            // A late catalogue can add inference settings and invalidate the submitted preview.
            if self.product.continuity.switch_menu.loading && self.switch_busy(selected) {
                self.product.continuity.switch_menu.cancel_request();
            }
        }
    }
}

#[test]
fn a_menu_refresh_cannot_change_a_switch_between_preview_and_submit() {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.connected = true;
    let id = app.selected.clone();
    app.drafts.insert(id.clone(), "Continue".into());
    let mut row = json!({"agentId":"claude","optionId":"model","model":"opus",
        "label":"Opus","version":"fixture"});
    let target = serde_json::from_value(row.clone()).unwrap();
    app.product
        .continuity
        .routes
        .insert(id.clone(), crate::completions::Selection::new(target));
    app.open_switch_menu();
    let refresh = app.product.next;
    app.composer_actions(&id, true, None, false);
    let preview = app.product.next;
    assert!(matches!(
        app.product.pending[&preview],
        Pending::RoutePreview(..)
    ));

    row["settings"] = json!([{"id":"effort","name":"Effort","category":"thought_level",
        "currentValue":"high","choices":[{"name":"High","value":"high"}]}]);
    app.receive_reply(refresh, json!([row]));
    let route = &app.product.continuity.routes[&id];
    assert!(route.target.inference.is_empty());
    app.open_switch_menu();
    assert_eq!(app.product.next, preview);
    app.receive_reply(
        preview,
        json!({"source":"Codex","destination":"Claude","digest":"ok","text":"history",
            "tokens":1,"available":100,"spent":0,"warning":false,"truncated":false,
            "resume":false,"requiresAccess":false,"access":[],"omissions":[],"sections":[]}),
    );
    assert!(matches!(
        app.product.pending[&app.product.next],
        Pending::Sent {
            method: "conversations.submit",
            ..
        }
    ));
}
