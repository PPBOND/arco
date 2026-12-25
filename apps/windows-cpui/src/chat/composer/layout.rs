//! Size the editable area and render transient draft notices without copying drafts.
use super::{Conversation, Pending, Ui, assets, picked_attachment_files};

// A single row can grow when the project and branch controls wrap.
pub(super) const FOOTER_MIN_HEIGHT: f32 = 32.;

pub(super) fn max_rows(ui: &Ui<'_>, height: f32, has_attachments: bool) -> u32 {
    let theme = ui.theme();
    let metrics = ui.font_system().metrics(cpui::Font::ui(theme.font_size));
    let line = (metrics.ascent + metrics.descent).ceil();
    let advance = (theme.font_size * 1.5).max(line).round().max(1.);
    // Margins, input padding, the card's toolbar, border, and the place and usage row the card
    // rests on.
    let reserve = 24.
        + 20.
        + 4.
        + 32.
        + 8.
        + 2.
        + FOOTER_MIN_HEIGHT
        + if !has_attachments {
            0.
        } else {
            (60.0_f32).max(theme.control_height_sm) + theme.spacing
        };
    (((height - reserve - line).max(0.) / advance).floor() as u32 + 1).clamp(1, 10)
}
impl Conversation {
    pub(super) fn composer_notices(
        &mut self,
        ui: &mut Ui<'_>,
        inset: f32,
        selected: &str,
        creating: bool,
    ) {
        if selected.is_empty()
            && let Some(error) = self.product.worktrees.draft.error.as_deref()
        {
            ui.column().w_fill().px(inset).gap(2).children(|ui| {
                let danger = ui.theme().danger;
                ui.text(assets::t("worktree.createFailed"))
                    .text_sm()
                    .font_medium()
                    .text_color(danger)
                    .w_fill();
                ui.text(error)
                    .text_size(11.)
                    .mono()
                    .text_color(danger.alpha(0.85))
                    .w_fill()
                    .selectable();
            });
        }
        if let Some(error) = self.draft_error().map(str::to_owned) {
            ui.row().w_fill().mx(inset).gap(4).children(|ui| {
                ui.text(error).text_sm().w_fill();
                if ui.button(assets::t("common.retry")).small().clicked() {
                    self.retry_drafts();
                }
            });
        }
        let mut picked = picked_attachment_files(ui, selected);
        if !creating && self.takes_drop(ui) {
            picked.extend_from_slice(ui.dropped_files());
        }
        if !picked.is_empty() {
            for path in self.attach_paths(picked) {
                self.attach_path_hint(selected, &path);
            }
        }
        if !self.product.recovery.is_empty() {
            ui.row().w_fill().mx(inset).children(|ui| {
                if ui
                    .button(assets::t("native.deliveryUnknownTitle"))
                    .small()
                    .outline()
                    .clicked()
                {
                    ui.open_dialog((crate::instance::view(), "recover-send"));
                }
            });
        }
        self.approvals(ui, inset);
        if let Some((generation, owner, error)) = &self.product.composer.send_failure
            && *generation == self.generation
            && owner == selected
            && !self.product.continuity.routes.contains_key(selected)
        {
            let mut dismiss = false;
            ui.row().w_fill().mx(inset).gap(6).children(|ui| {
                let danger = ui.theme().danger;
                ui.text(error.clone())
                    .text_sm()
                    .text_color(danger)
                    .w_fill()
                    .selectable();
                dismiss = assets::button(ui, "x", assets::t("common.close"));
            });
            if dismiss {
                self.product.composer.send_failure = None;
            }
        } else {
            self.incomplete_turn(ui, inset);
        }
        self.queued(ui, inset);
        if self.product.pending.values().any(|pending| {
            matches!(pending,
            Pending::Attachment { thread, .. } if thread == selected)
        }) {
            ui.row().w_fill().mx(inset).gap(4).children(|ui| {
                crate::activity::loading(ui, 12.);
                ui.text(assets::t("common.loading")).text_sm().muted();
            });
        }
    }

    pub(super) fn draft_placeholder(&self, selected: &str) -> String {
        if self.guided_child() {
            return assets::t("composer.guideChild").into();
        }
        let destination = self.product.continuity.routes.get(selected);
        let agent_id = destination
            .map(|s| s.target.agent_id.as_str())
            .or_else(|| self.product.thread.as_ref().map(|t| t.agent_id.as_str()))
            .unwrap_or(&self.product.agent);
        let agent_name = self
            .product
            .agents
            .iter()
            .find(|agent| agent.id == agent_id)
            .map(|agent| agent.name.as_str())
            .unwrap_or(agent_id);
        assets::t(if self.selected.is_empty() {
            "composer.placeholderNew"
        } else {
            "composer.placeholder"
        })
        .replace(
            "{agent}",
            if agent_name.is_empty() {
                assets::t("composer.agent")
            } else {
                agent_name
            },
        )
    }

    pub(super) fn review_notes(
        &mut self,
        ui: &mut Ui<'_>,
        selected: &str,
        sent: usize,
    ) -> (bool, Option<String>) {
        let Some(reviews) = self
            .product
            .composer
            .reviews
            .get(selected)
            .and_then(|notes| notes.get(sent..))
            .filter(|notes| !notes.is_empty())
        else {
            return (false, None);
        };
        let mut remove_review = None;
        #[cfg(windows)]
        let mut edit = None;
        ui.scroll().w_fill().px(12).pt(8).max_h(128).children(|ui| {
            ui.row().w_fill().gap(6).flex_wrap().children(|ui| {
                for note in reviews {
                    let (chip, remove) = ui.key(note.id(), |ui| match note {
                        crate::review::Draft::Web {
                            page, quote, text, ..
                        } => crate::review::chip(ui, page, quote.preview(), text),
                        crate::review::Draft::File { note: file, .. } => crate::review::chip(
                            ui,
                            crate::document::image_name(&file.path),
                            &note.label(false),
                            note.text(),
                        ),
                    });
                    #[cfg(windows)]
                    if chip.clicked() {
                        edit = Some((note.clone(), chip.rect()));
                    }
                    #[cfg(not(windows))]
                    let _ = chip;
                    if remove {
                        remove_review = Some(note.id().to_owned());
                    }
                }
            });
        });
        #[cfg(windows)]
        if let Some((note, rect)) = edit {
            self.edit_web_comment(ui, note, rect);
        }
        (true, remove_review)
    }
}
