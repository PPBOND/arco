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
        if !self.note_pending() && ui.take_key(cpui::Key::Escape) {
            self.dismiss_review_selection(ui);
            return;
        }
        // One key in both places keeps the comment input's focus and caret when scrolling moves
        // the form between the popover and the dock.
        const COMPOSER_KEY: &str = "workspace-review-composer";
        let Some(anchor) = anchor else {
            ui.scoped_key(COMPOSER_KEY, |ui| self.review_form(ui));
            return;
        };
        let palette = assets::current_palette();
        let surface = assets::color(&palette["popover"]);
        let border = assets::color(&palette["border"]);
        let radius = ui.theme().radius_lg;
        let width = ui.window_size().0.min(336. + 16.) - 16.;
        ui.overlay_for(&anchor, cpui::Place::Below(anchor.rect()))
            .w(width)
            .bg(surface)
            .border(1, border)
            .rounded(radius)
            .shadow_md()
            .children(|ui| ui.scoped_key(COMPOSER_KEY, |ui| self.review_form(ui)));
    }

    pub(super) fn dismiss_review_selection(&mut self, ui: &mut Ui<'_>) {
        self.workspace.selection = None;
        ui.clear_document_selection(("workspace-markdown", self.workspace.detail_revision));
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
        ui.column().w_fill().p(12).gap(8).children(|ui| {
            Self::review_title(ui, &side, start, end);
            let pending = self.note_pending();
            match Self::comment_editor(
                ui,
                &mut self.workspace.note,
                crate::review::Destination::File { pending },
                self.workspace.note_blocked,
            ) {
                Some(crate::review::Edit::Cancel) => self.dismiss_review_selection(ui),
                Some(crate::review::Edit::Save) => self.save_note(),
                None => {}
            }
        });
    }

    pub(crate) fn comment_editor(
        ui: &mut Ui<'_>,
        text: &mut String,
        destination: crate::review::Destination,
        blocked: bool,
    ) -> Option<crate::review::Edit> {
        use crate::review::Destination;
        let card = !matches!(destination, Destination::File { .. });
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
                image,
                editing,
            } => (
                false,
                focus,
                if editing {
                    "common.save"
                } else {
                    "links.stage"
                },
                if image {
                    "links.imageHint"
                } else {
                    "links.passageHint"
                },
            ),
        };
        let enter = card
            && ui.local("comment-focus", || focus)
            && ui.input().preedit.is_empty()
            && !ui.input().shift
            && !ui.input().command
            && ui.take_key(cpui::Key::Enter);
        let input = |ui: &mut Ui<'_>, text: &mut String| {
            ui.text_input(text)
                .multiline(2)
                .max_length(if reply { 65536 } else { 4096 })
                .w_fill()
                .disabled(pending)
                .when(card, |input| input.h(46).unframed())
                .placeholder(assets::t(hint))
                .aria_label(assets::t(if reply {
                    "selection.replyText"
                } else {
                    "review.add"
                }))
                .response()
        };
        let response = if card {
            let theme = ui.theme();
            let active = ui.local("comment-focus", || focus);
            ui.column()
                .w_fill()
                .px(10)
                .py(8)
                .rounded(8)
                .border(
                    1,
                    if active {
                        theme.accent.alpha(0.68)
                    } else {
                        theme.border
                    },
                )
                .bg(theme.background)
                .children(|ui| input(ui, text))
        } else {
            input(ui, text)
        };
        if focus {
            ui.focus(&response);
        }
        if card {
            let focused = ui.is_focused(&response);
            ui.local_mut("comment-focus", || focus, |previous| *previous = focused);
        }
        let disabled =
            text.trim().is_empty() || (!reply && text.trim().len() > 4096) || pending || blocked;
        let mut action = None;
        let mut buttons = xs_theme(ui);
        if card {
            buttons.control_height_sm = 29.;
            buttons.radius = 8.;
            buttons.font_size_sm = 13.;
            buttons.spacing = 8.;
        }
        ui.with_theme(buttons, |ui| {
            ui.row().w_fill().gap(6).justify_end().children(|ui| {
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
                    .button(if card {
                        format!("{}   ↵", assets::t(submit))
                    } else {
                        assets::t(submit).into()
                    })
                    .aria_label(assets::t(submit))
                    .primary()
                    .small()
                    .disabled(disabled)
                    .clicked()
                    || ((response.submitted() || enter) && !disabled)
                {
                    action = Some(crate::review::Edit::Save);
                }
            });
        });
        action
    }

    fn review_title(ui: &mut Ui<'_>, side: &str, start: u32, end: u32) {
        let icon = assets::icon_color_at(
            ui,
            "message-square-text",
            false,
            ui.theme().muted_foreground,
            14.,
        );
        let side_label = match side {
            "old" => assets::t("review.old"),
            "new" => assets::t("review.new"),
            _ => "",
        };
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            ui.image(&icon).size(14, 14);
            ui.text(format!(
                "{} · {} {}–{}",
                assets::t("review.add"),
                side_label,
                start.min(end),
                start.max(end)
            ))
            .text_sm()
            .font_medium()
            .w_fill();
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
        if review["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|row| row[field].as_u64() == Some(note.start_line as u64))
        {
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
