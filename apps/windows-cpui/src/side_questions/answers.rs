use super::{Answer, Block, Panel, Row, Ui, Words, assets};

#[derive(Default)]
pub(super) struct Actions {
    pub(super) close: bool,
    pub(super) clear: bool,
    pub(super) restart: bool,
    pub(super) mode: bool,
    pub(super) ask: bool,
    pub(super) steer: bool,
    pub(super) stop: bool,
    pub(super) replace: bool,
    pub(super) resume_queue: bool,
    pub(super) cancel_queued: bool,
    pub(super) edit_queued: bool,
    pub(super) retry: Option<(u64, String)>,
    pub(super) quote: Option<String>,
    pub(super) link: Option<String>,
    pub(super) prepare: Option<usize>,
}

impl Panel {
    pub(super) fn paint_row(
        &mut self,
        ui: &mut Ui<'_>,
        row: usize,
        labels: &Words,
        can_retry: bool,
        actions: &mut Actions,
    ) {
        let group = self.selection_group();
        match self.rows[row] {
            Row::Archive | Row::Current => {
                ui.row().w_fill().px(12).py(5).children(|ui| {
                    let label = if matches!(self.rows[row], Row::Archive) {
                        labels.archive
                    } else {
                        labels.current
                    };
                    ui.text(label).text_sm().muted().w_fill();
                });
            }
            Row::Question(index) => self.question_bubble(ui, index),
            Row::Preparing(index) => {
                // Prioritize the newest visible answer. Expanding it may move older rows offscreen.
                actions.prepare = Some(index);
                ui.row().w_fill().px(16).py(6).children(|ui| {
                    ui.text(labels.waiting).text_sm().muted();
                });
            }
            Row::Block(index, at) => {
                let entry = &self.entries[index];
                let blocks = entry
                    .blocks
                    .as_ref()
                    .expect("answer rows are prepared before painting");
                let block = &blocks[at];
                ui.selection_block(group, [entry.id, at as u64 + 1, 0], |ui| {
                    ui.key(("side-answer", entry.id, at), |ui| {
                        let spacing =
                            if at == 0 || block.markup().is_some_and(|m| m.before.is_some()) {
                                0.
                            } else {
                                crate::document::block_gap(&blocks[at - 1], block)
                            };
                        ui.column().w_fill().px(16).pt(spacing).children(|ui| {
                            if let Block::InlineImage { alt, .. } = block.content() {
                                ui.text(alt).text_sm().muted().selectable().w_fill();
                            } else if let Some(crate::PaintAction::Link(link)) =
                                crate::paint_block(ui, block, &mut self.math, &mut self.images, "")
                            {
                                actions.link = Some(link);
                            }
                        });
                    })
                });
            }
            Row::Status(index) => {
                self.answer_status(ui, index, labels, can_retry, actions);
            }
        }
    }

    fn question_bubble(&self, ui: &mut Ui<'_>, index: usize) {
        let entry = &self.entries[index];
        ui.key(("side-question", entry.id), |ui| {
            ui.column().w_fill().pt(14).pb(8).px(16).children(|ui| {
                let max_width = (ui.available_width() * 0.85).max(1.);
                let fill =
                    ui.theme()
                        .foreground
                        .alpha(if ui.theme().is_dark() { 0.095 } else { 0.05 });
                ui.row().w_fill().justify_end().children(|ui| {
                    ui.column()
                        .max_w(max_width)
                        .px(13)
                        .py(8)
                        .rounded(14)
                        .bg(fill)
                        .children(|ui| {
                            for (i, text) in std::iter::once(&entry.question)
                                .chain(&entry.guidance)
                                .enumerate()
                            {
                                if i > 0 {
                                    ui.text(assets::t("composer.steer")).text_sm().muted();
                                }
                                ui.selection_block(
                                    self.selection_group(),
                                    [entry.id, 0, i as u64],
                                    |ui| {
                                        ui.text(text)
                                            .text_size(14.)
                                            .line_height(22.)
                                            .w_fill()
                                            .selectable();
                                    },
                                );
                            }
                        });
                });
            });
        });
    }
    fn answer_status(
        &self,
        ui: &mut Ui<'_>,
        index: usize,
        labels: &Words,
        can_retry: bool,
        actions: &mut Actions,
    ) {
        let entry = &self.entries[index];
        ui.key(("side-status", entry.id), |ui| {
            ui.column()
                .w_fill()
                .px(14)
                .py(7)
                .gap(5)
                .children(|ui| match &entry.state {
                    Answer::Waiting => {
                        ui.row().gap(6).items_center().children(|ui| {
                            crate::activity::loading(ui, 14.);
                            ui.text(labels.waiting).text_sm().muted();
                        });
                    }
                    Answer::Text(answer) => {
                        Self::answer_actions(
                            ui,
                            labels,
                            answer,
                            entry.duration.as_deref(),
                            actions,
                        );
                    }
                    Answer::Error(_) | Answer::Cancelled => {
                        let message = match &entry.state {
                            Answer::Error(error) => error.as_str(),
                            _ => labels.cancelled,
                        };
                        ui.selection_block(self.selection_group(), [entry.id, u64::MAX, 0], |ui| {
                            ui.text(message).text_sm().w_fill().selectable();
                        });
                        if !entry.archived
                            && ui
                                .button(assets::t("common.retry"))
                                .small()
                                .ghost()
                                .disabled(!can_retry)
                                .clicked()
                        {
                            actions.retry = Some((entry.id, entry.question.clone()));
                        }
                    }
                });
        });
    }

    fn answer_actions(
        ui: &mut Ui<'_>,
        labels: &Words,
        answer: &str,
        duration: Option<&str>,
        actions: &mut Actions,
    ) {
        let mut theme = ui.theme();
        theme.control_height_sm = 24.;
        theme.font_size_sm = 12.;
        theme.foreground = theme.muted_foreground;
        theme.spacing = 5.;
        ui.with_theme(theme, |ui| {
            ui.row().w_fill().items_center().gap(4).children(|ui| {
                let quote = assets::icon_color_at(ui, "quote", false, theme.muted_foreground, 13.);
                if ui
                    .button(assets::t("selection.quote"))
                    .icon(&quote)
                    .icon_size(13.)
                    .small()
                    .ghost()
                    .tooltip(labels.quote_hint)
                    .clicked()
                {
                    actions.quote = Some(answer.to_owned());
                }
                let copy = assets::icon_color_at(ui, "copy", false, theme.muted_foreground, 13.);
                if ui
                    .button(assets::t("common.copy"))
                    .icon(&copy)
                    .icon_size(13.)
                    .small()
                    .ghost()
                    .clicked()
                {
                    ui.copy_text(answer);
                }
                if let Some(duration) = duration {
                    ui.text(duration).text_size(12.).muted().tabular_nums(true);
                }
            });
        });
    }
}

impl super::Entry {
    pub(super) fn prepare(&mut self, ui: &mut Ui<'_>) -> bool {
        use std::sync::mpsc::{self, TryRecvError};
        let Answer::Text(text) = &self.state else {
            return false;
        };
        if let Some(rx) = &self.preparing {
            match rx.try_recv() {
                Ok(blocks) => {
                    self.blocks = Some(blocks.into_iter().map(crate::document::localize).collect());
                    self.preparing = None;
                    return true;
                }
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => self.preparing = None,
            }
        } else {
            let (tx, rx) = mpsc::channel();
            let source = text.clone();
            let wake = ui.waker();
            if crate::history_load::try_background(move || {
                if tx.send(crate::document::prepare_answer(&source)).is_ok() {
                    wake.wake();
                }
            })
            .is_ok()
            {
                self.preparing = Some(rx);
                return false;
            }
        }
        self.blocks = Some(crate::document::markdown(text));
        true
    }
}
