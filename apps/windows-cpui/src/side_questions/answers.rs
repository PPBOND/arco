use super::{Answer, Block, Panel, Row, Ui, Words, assets};

#[derive(Default)]
pub(super) struct Actions {
    pub(super) close: bool,
    pub(super) clear: bool,
    pub(super) restart: bool,
    pub(super) mode: bool,
    pub(super) ask: bool,
    pub(super) retry: Option<(u64, String)>,
    pub(super) quote: Option<String>,
    pub(super) link: Option<String>,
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
            Row::Question(index) => {
                self.question_bubble(ui, index);
            }
            Row::Block(index, at) => {
                let entry = &self.entries[index];
                let blocks = entry
                    .blocks
                    .as_ref()
                    .expect("answer rows are prepared before painting");
                let block = &blocks[at];
                ui.key(("side-answer", entry.id, at), |ui| {
                    let spacing = if at == 0 || block.markup().is_some_and(|m| m.before.is_some()) {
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
                            ui.text(&entry.question)
                                .text_size(14.)
                                .line_height(22.)
                                .w_fill()
                                .selectable();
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
                            ui.spinner().size(14);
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
                        ui.text(message).text_sm().w_fill().selectable();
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
