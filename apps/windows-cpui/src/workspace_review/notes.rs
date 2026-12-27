use super::*;
use crate::application::WorkspaceRequest;
use crate::instance::ScopedKey;
#[derive(Default)]
struct NoteActions {
    jump: Option<ReviewNote>,
    stage: Option<Value>,
}
impl Conversation {
    /// Web GitReview's stale-snapshot notice and the saved-comment bar that sit above the code.
    pub(crate) fn review_notes_bar(&mut self, ui: &mut Ui<'_>) {
        if !self.workspace.parked_notes.is_empty() {
            self.review_drafts(ui);
        }
        let Some(review) = self.note_review() else {
            return;
        };
        let count = review["notes"].as_array().map_or(0, Vec::len);
        if self.workspace.note_blocked {
            self.stale_notice(ui);
        }
        if count == 0 {
            return;
        }
        let mut actions = NoteActions::default();
        let theme = ui.theme();
        ui.column()
            .w_fill()
            .gap(0)
            .bg(theme.background)
            .children(|ui| {
                self.notes_toggle(ui, count);
                if self.workspace.notes_open {
                    self.note_cards(ui, &mut actions);
                }
            });
        ui.separator();
        let NoteActions { stage, jump } = actions;
        if let Some(value) = stage {
            self.stage_review(self.review_stage_target(), &value);
        }
        if let Some(note) = jump {
            self.jump_to_note(note);
        }
    }

    // A removed file or an obsolete snapshot may never be opened again.
    fn review_drafts(&mut self, ui: &mut Ui<'_>) {
        let zh = assets::current_language().starts_with("zh");
        let title = if zh { "批注草稿" } else { "Comment drafts" };
        let drafts = &self.workspace.parked_notes;
        let open = &mut self.workspace.drafts_open;
        if ui
            .button(format!("{title} ({})", drafts.len()))
            .ghost()
            .small()
            .expanded(*open)
            .clicked()
        {
            *open = !*open;
        }
        if !*open {
            return;
        }
        self.parked_note_cards(ui, zh);
    }

    fn parked_note_cards(&mut self, ui: &mut Ui<'_>, zh: bool) {
        let drafts = &self.workspace.parked_notes;
        let mut remove = None;
        ui.scroll().w_fill().max_h(160).children(|ui| {
            ui.column().w_fill().px(10).gap(6).children(|ui| {
                for (index, draft) in drafts.iter().enumerate() {
                    let pending = draft
                        .request
                        .is_some_and(|id| self.product.pending.contains_key(&id));
                    let key = (
                        &draft.thread,
                        &draft.cwd,
                        &draft.path,
                        &draft.origin,
                        &draft.snapshot,
                        draft.detail.commit_id(),
                        &draft.selection,
                    );
                    ui.key(key, |ui| {
                        let target = match draft.detail {
                            Detail::File { .. } => draft.origin.as_deref().unwrap_or(&draft.path),
                            _ => draft.path.as_str(),
                        };
                        let label = match &draft.selection {
                            Some((_, a, b)) => format!("{}:{}–{}", draft.path, a.min(b), a.max(b)),
                            None => draft.path.clone(),
                        };
                        ui.row().w_fill().items_center().gap(4).children(|ui| {
                            ui.text(label)
                                .text_sm()
                                .truncate()
                                .w_fill()
                                .tooltip(crate::review::path(&draft.cwd, target));
                            if ui
                                .button(assets::t("common.copy"))
                                .small()
                                .ghost()
                                .clicked()
                            {
                                ui.copy_text(draft.text.clone());
                            }
                            if ui
                                .button(if zh { "移除草稿" } else { "Remove draft" })
                                .small()
                                .ghost()
                                .disabled(pending)
                                .clicked()
                            {
                                remove = Some(index);
                            }
                        });
                        ui.text(&draft.text).text_sm().w_fill().selectable();
                        ui.separator();
                    });
                }
            });
        });
        if let Some(index) = remove {
            self.workspace.parked_notes.remove(index);
        }
    }

    fn stale_notice(&mut self, ui: &mut Ui<'_>) {
        let palette = assets::current_palette();
        let xs = xs_theme(ui);
        // Web: `border-b px-3 py-2 text-xs text-warning-foreground`.
        let warning = assets::color(&palette["warningForeground"]);
        ui.row()
            .w_fill()
            .px(12)
            .py(8)
            .gap(8)
            .items_center()
            .children(|ui| {
                ui.text(assets::t("review.stale"))
                    .text_sm()
                    .text_color(warning)
                    .w_fill();
                if ui.with_theme(xs, |ui| {
                    ui.button(assets::t("common.retry")).small().clicked()
                }) {
                    self.reload_detail();
                }
            });
        ui.separator();
    }
    fn notes_toggle(&mut self, ui: &mut Ui<'_>, count: usize) {
        let xs = xs_theme(ui);
        let icon = assets::icon_color_at(
            ui,
            "message-square-text",
            false,
            ui.theme().muted_foreground,
            14.,
        );
        ui.row().p(4).children(|ui| {
            if ui.with_theme(xs, |ui| {
                ui.button(assets::t("review.count").replace("{n}", &count.to_string()))
                    .icon(&icon)
                    .icon_size(14.)
                    .ghost()
                    .small()
                    .expanded(self.workspace.notes_open)
                    .clicked()
            }) {
                self.workspace.notes_open = !self.workspace.notes_open;
            }
        });
    }
    fn note_cards(&self, ui: &mut Ui<'_>, actions: &mut NoteActions) {
        let Some(review) = self.note_review() else {
            return;
        };
        let snapshot = review["snapshot"].as_str().unwrap_or("");
        let Some(notes) = review["notes"].as_array() else {
            return;
        };
        let theme = ui.theme();
        ui.scroll().w_fill().max_h(160).children(|ui| {
            ui.column().w_fill().px(12).pb(8).gap(8).children(|ui| {
                for value in notes {
                    let Ok(note) = <ReviewNote as serde::Deserialize>::deserialize(value) else {
                        continue;
                    };
                    let stale = note.snapshot != snapshot;
                    ui.key(&note.id, |ui| {
                        ui.column()
                            .w_fill()
                            .px(8)
                            .py(6)
                            .gap(4)
                            .rounded(6)
                            .border(1, theme.border)
                            .children(|ui| {
                                self.note_actions(ui, &note, value, stale, actions);
                                ui.text(&note.path)
                                    .text_sm()
                                    .mono()
                                    .muted()
                                    .truncate()
                                    .w_fill()
                                    .tooltip(&note.path);
                                ui.text(&note.text).text_sm().w_fill().selectable();
                            });
                    });
                }
            });
        });
    }
    fn note_actions(
        &self,
        ui: &mut Ui<'_>,
        note: &ReviewNote,
        value: &Value,
        stale: bool,
        actions: &mut NoteActions,
    ) {
        let xs = xs_theme(ui);
        ui.row().w_fill().gap(4).items_center().children(|ui| {
            ui.with_theme(xs, |ui| {
                if ui
                    .button(crate::review::describe(note))
                    .link()
                    .small()
                    .disabled(stale || self.workspace.note_blocked)
                    .clicked()
                {
                    actions.jump = Some(note.clone());
                }
            });
            if stale {
                ui.text(assets::t("review.stale")).text_sm().muted();
            }
            // Turn comments already live in the conversation draft.
            if self.workspace.turn.is_some() {
                return;
            }
            ui.spacer();
            let mut muted = xs;
            muted.foreground = muted.muted_foreground;
            ui.with_theme(muted, |ui| {
                if ui
                    .button(assets::t("review.toComposer"))
                    .ghost()
                    .small()
                    .disabled(self.selected.is_empty())
                    .clicked()
                {
                    actions.stage = Some(value.clone());
                }
            });
        });
    }

    /// The comment form for the selected line range, as the original's popover under the
    /// range's last line. Offscreen selections fall back to the docked editor.
    pub(crate) fn review_composer(&mut self, ui: &mut Ui<'_>) {
        let anchor = self.workspace.note_anchor.take();
        if self.note_review().is_none() {
            return;
        }
        if !(self.workspace.selection.as_ref()).is_some_and(|(side, _, _)| side != "context") {
            return;
        }
        // Keep an offscreen selection editable without losing its draft.
        if !self.note_pending()
            && ui.input().preedit.is_empty()
            && ui.key_pressed(cpui::Key::Escape)
            && ui.take_key(cpui::Key::Escape)
        {
            self.dismiss_review_selection(ui);
            return;
        }
        // One key in both places keeps the comment input's focus and caret when scrolling moves
        // the form between the popover and the dock.
        const COMPOSER_KEY: &str = "workspace-review-composer";
        let form = |ui: &mut Ui<'_>| ui.scoped_key(COMPOSER_KEY, |ui| self.review_form(ui));
        if let Some(anchor) = anchor {
            crate::review::card(ui, anchor.rect(), Some(&anchor), form);
        } else {
            ui.column().w_fill().p(10).gap(10).children(form);
        }
    }

    pub(super) fn dismiss_review_selection(&mut self, ui: &mut Ui<'_>) {
        self.workspace.selection = None;
        ui.clear_document_selection(("workspace-markdown", self.workspace.selection_generation()));
    }

    pub(super) fn review_form(&mut self, ui: &mut Ui<'_>) {
        let Some((side, start, end)) = self
            .workspace
            .selection
            .clone()
            .filter(|(side, _, _)| side != "context")
        else {
            return;
        };
        let file = self
            .workspace
            .path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default();
        Self::review_title(ui, file, &side, start, end);
        let pending = self.note_pending();
        let blocked = self.workspace.note_blocked || self.workspace.file_unsettled();
        match Self::comment_editor(
            ui,
            &mut self.workspace.note,
            crate::review::Destination::File { pending },
            blocked,
        ) {
            Some(crate::review::Edit::Cancel) => self.dismiss_review_selection(ui),
            Some(crate::review::Edit::Save) => self.save_note(),
            None => {}
        }
    }

    pub(crate) fn comment_editor(
        ui: &mut Ui<'_>,
        text: &mut String,
        destination: crate::review::Destination,
        blocked: bool,
    ) -> Option<crate::review::Edit> {
        use crate::review::Destination;
        let file = matches!(destination, Destination::File { .. });
        let reply = matches!(destination, Destination::Reply { .. });
        let (pending, focus, submit, hint) = match destination {
            Destination::File { pending } => (pending, false, "common.save", "review.add"),
            Destination::Reply { focus, editing } => (
                false,
                focus,
                if editing {
                    "common.save"
                } else {
                    "selection.addReply"
                },
                "selection.replyText",
            ),
            Destination::Composer {
                focus,
                hint,
                editing,
            } => (
                false,
                focus,
                if editing {
                    "common.save"
                } else {
                    "links.stage"
                },
                hint,
            ),
        };
        // A multiline input consumes Enter during construction. Check the
        // previous response against the current focus before building it.
        let previous = ui.local("comment-input", || None::<cpui::Response>);
        let focused = previous.is_some_and(|r| ui.is_focused(&r));
        let composing = !ui.input().preedit.is_empty();
        let enter = focused
            && !pending
            && !ui.input().shift
            && !ui.input().command
            && ui.take_key(cpui::Key::Enter)
            && !composing;
        let theme = ui.theme();
        let active = focused || focus || (file && previous.is_none());
        let response = ui
            .column()
            .w_fill()
            .px(10)
            .py(8)
            .rounded(8)
            .border(
                1,
                if active {
                    theme.accent.alpha(0.52)
                } else {
                    theme.border
                },
            )
            .bg(theme.background)
            .children(|ui| {
                ui.text_input(text)
                    .multiline(2)
                    .max_length(if reply { 65536 } else { 4096 })
                    .w_fill()
                    .disabled(pending)
                    .unframed()
                    .when(file, |input| input.autofocus().max_rows(6))
                    .when(!file, |input| input.h(46))
                    .placeholder(assets::t(hint))
                    .aria_label(assets::t(if reply {
                        "selection.replyText"
                    } else {
                        "review.add"
                    }))
                    .response()
            });
        if focus {
            ui.focus(&response);
        }
        ui.local_mut("comment-input", || None, |last| *last = Some(response));
        let disabled =
            text.trim().is_empty() || (!reply && text.trim().len() > 4096) || pending || blocked;
        let mut action = None;
        let mut buttons = xs_theme(ui);
        buttons.control_height_sm = 29.;
        buttons.radius = 8.;
        buttons.font_size_sm = 13.;
        buttons.spacing = 8.;
        ui.with_theme(buttons, |ui| {
            ui.row().w_fill().gap(6).justify_end().children(|ui| {
                if pending {
                    crate::activity::loading_as(ui, 14., assets::t("item.pending"));
                }
                if ui
                    .button(assets::t("common.cancel"))
                    .ghost()
                    .small()
                    .disabled(pending)
                    .clicked()
                {
                    action = Some(crate::review::Edit::Cancel);
                }
                if ui
                    .button(if pending {
                        format!("{}…", assets::t(submit))
                    } else {
                        format!("{}   ↵", assets::t(submit))
                    })
                    .aria_label(assets::t(submit))
                    .primary()
                    .small()
                    .disabled(disabled)
                    .clicked()
                    || ((response.submitted() || enter) && !composing && !disabled)
                {
                    action = Some(crate::review::Edit::Save);
                }
            });
        });
        action
    }

    fn review_title(ui: &mut Ui<'_>, file: &str, side: &str, start: u32, end: u32) {
        let icon = assets::icon_color_at(
            ui,
            "message-square-text",
            false,
            ui.theme().muted_foreground,
            14.,
        );
        let theme = ui.theme();
        let (label, color) = match side {
            "old" => (assets::t("review.old"), theme.danger),
            "new" => (assets::t("review.new"), theme.success),
            _ => ("", theme.muted_foreground),
        };
        let range = if start == end {
            start.to_string()
        } else {
            format!("{}–{}", start.min(end), start.max(end))
        };
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            ui.image(&icon).size(14, 14);
            ui.text(if file.is_empty() {
                assets::t("review.add")
            } else {
                file
            })
            .text_size(12.5)
            .font_medium()
            .w_fill()
            .truncate();
            ui.row()
                .px(7)
                .py(3)
                .gap(5)
                .rounded(6)
                .bg(color.alpha(0.10))
                .items_center()
                .children(|ui| {
                    if !label.is_empty() {
                        ui.text(label).text_size(12).text_color(color);
                    }
                    ui.text(range).text_size(12).font_medium().text_color(color);
                });
        });
    }

    pub(super) fn jump_to_note(&mut self, note: ReviewNote) {
        let side = match note.side {
            ReviewSide::Source => "source",
            ReviewSide::Old => "old",
            ReviewSide::New => "new",
        };
        self.workspace.note_jump = Some((side.into(), note.start_line));
        if side == "source" {
            self.workspace.preview_history = None;
            self.workspace.source = true;
            return;
        }
        let field = if side == "old" { "oldLine" } else { "newLine" };
        let review = &self.workspace.review;
        if self.workspace.patch.rows.iter().any(|row| {
            (if side == "old" {
                row.old_line
            } else {
                row.new_line
            }) == Some(note.start_line)
        }) {
            return;
        }
        if self.workspace.context_pending || self.workspace.context_rows >= 4000 {
            return;
        }
        let gap = self
            .workspace
            .gaps
            .values()
            .find(|gap| {
                let first = gap[field].as_u64().unwrap_or(u64::MAX);
                note.start_line as u64 >= first
                    && gap["count"]
                        .as_u64()
                        .is_none_or(|count| (note.start_line as u64).saturating_sub(first) < count)
            })
            .cloned();
        let Some(gap) = gap else {
            self.workspace.note_jump = None;
            return;
        };
        let count = gap["count"]
            .as_u64()
            .unwrap_or(100)
            .min(100)
            .min((4000 - self.workspace.context_rows) as u64) as u32;
        let offset = (note.start_line as u64)
            .saturating_sub(gap[field].as_u64().unwrap_or(0))
            .saturating_sub(count as u64 / 2)
            .min(
                gap["count"]
                    .as_u64()
                    .map_or(u64::MAX, |total| total.saturating_sub(count as u64)),
            );
        let old = gap["oldLine"].as_u64().unwrap_or(0) + offset;
        let new = gap["newLine"].as_u64().unwrap_or(0) + offset;
        self.workspace.context_pending = true;
        self.rpc("workspace.gitReviewContext",json!({"cwd":self.workspace.cwd,"path":self.workspace.path,"oldPath":self.workspace.old_path,"snapshot":review["snapshot"],"oldLine":old,"newLine":new,"count":count}),Pending::Workspace(WorkspaceRequest::Context{generation:self.workspace.detail_revision,snapshot:review["snapshot"].as_str().unwrap_or("").into(),old_line:old as u32,new_line:new as u32,count}));
    }
}
