use super::{Actions, Conversation, Panel, QUESTION_BYTES, Ui, Words, assets, inference};
use crate::chat;

impl Conversation {
    pub(super) fn side_composer(
        &mut self,
        ui: &mut Ui<'_>,
        panel: &mut Panel,
        labels: &Words,
        codex: bool,
        enabled: bool,
        actions: &mut Actions,
    ) {
        let busy = panel.busy();
        let theme = ui.theme();
        let focused = panel
            .input
            .as_ref()
            .is_some_and(|input| ui.is_focused(input));
        let border = if focused {
            theme.foreground.alpha(0.23)
        } else {
            theme.border
        };
        let tall = ui.window_size().1 >= 650.;
        ui.column()
            .w_fill()
            .px(12)
            .pt(8)
            .pb(8)
            .gap(6)
            .children(|ui| {
                ui.column()
                    .w_fill()
                    .px(9)
                    .pt(10)
                    .pb(8)
                    .gap(6)
                    .rounded(16)
                    .border(1, border)
                    .bg(theme.surface)
                    .children(|ui| {
                        let submit = self.side_editor(ui, panel, labels, actions, focused);
                        let can_ask = enabled && !busy && !panel.draft.trim().is_empty();
                        let send = self.side_toolbar(ui, panel, labels, codex, enabled, can_ask);
                        actions.ask = can_ask && (submit || send);
                    });
                if tall {
                    Self::key_hints(ui, labels);
                }
            });
    }

    fn side_toolbar(
        &self,
        ui: &mut Ui<'_>,
        panel: &mut Panel,
        labels: &Words,
        codex: bool,
        enabled: bool,
        can_ask: bool,
    ) -> bool {
        let busy = panel.busy();
        ui.row().w_fill().items_center().gap(4).children(|ui| {
            let model = self
                .product
                .thread
                .as_ref()
                .and_then(|thread| thread.model.as_deref());
            inference::controls(
                ui,
                &self.product.options,
                model,
                &mut panel.inference,
                labels,
                codex,
                busy || !enabled,
            );
            if busy {
                chat::busy_button(ui, labels.waiting);
                false
            } else {
                chat::send_button(ui, assets::t("side.ask"), can_ask, false)
            }
        })
    }
    fn key_hints(ui: &mut Ui<'_>, labels: &Words) {
        ui.row()
            .w_fill()
            .px(5)
            .items_center()
            .gap(6)
            .children(|ui| {
                ui.text(labels.keys)
                    .text_size(11.)
                    .muted()
                    .w_fill()
                    .truncate();
                ui.text("Ctrl+Shift+B")
                    .text_size(11.)
                    .muted()
                    .tooltip(assets::t("common.close"));
            });
    }
    fn side_editor(
        &mut self,
        ui: &mut Ui<'_>,
        panel: &mut Panel,
        labels: &Words,
        actions: &Actions,
        focused: bool,
    ) -> bool {
        let accepts_keys = focused && !ui.has_overlay() && ui.input().preedit.is_empty();
        let enter = accepts_keys && !ui.input().shift && ui.take_key(cpui::Key::Enter);
        let escape = accepts_keys && ui.take_key(cpui::Key::Escape);
        let placeholder = if panel.entries.is_empty() {
            labels.first
        } else {
            labels.next
        };
        let field = ui.column().w_fill().px(4).min_h(32).children(|ui| {
            ui.text_input(&mut panel.draft)
                .multiline(1)
                .max_rows(4)
                .max_length(QUESTION_BYTES)
                .unframed()
                .w_fill()
                .aria_label(assets::t("side.placeholder"))
                .placeholder(placeholder)
                .response()
        });
        if panel.focus && !actions.close && !actions.clear {
            ui.focus(&field);
            panel.focus = false;
        }
        panel.input = Some(field);
        if escape {
            self.product.composer.request_focus = true;
            ui.request_repaint();
        }
        enter
    }
}
