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
                if let Some(next) = panel.queue.front() {
                    ui.row().w_fill().items_center().gap(5).children(|ui| {
                        let state = if panel.paused {
                            labels.paused
                        } else {
                            assets::t("composer.queued")
                        };
                        ui.text(format!("{state} · {}", panel.queue.len()))
                            .text_sm()
                            .muted();
                        ui.text(&next.text)
                            .text_sm()
                            .w_fill()
                            .truncate()
                            .tooltip(&next.text);
                        if panel.control.is_none() {
                            if panel.draft.is_empty() {
                                actions.edit_queued =
                                    assets::button(ui, "pencil", assets::t("composer.editQueued"));
                            }
                            actions.cancel_queued =
                                assets::button(ui, "x", assets::t("composer.cancelQueued"));
                            if enabled && busy && !codex {
                                let label = assets::t("composer.stopAndSend");
                                let icon = assets::icon(ui, "arrow-up", false);
                                let trigger = ui
                                    .button(label)
                                    .small()
                                    .ghost()
                                    .icon(&icon)
                                    .icon_only()
                                    .tooltip(label)
                                    .response();
                                ui.dropdown_menu(&trigger)
                                    .side(cpui::Side::Top)
                                    .align(cpui::Align::End)
                                    .children(|ui| {
                                        actions.replace = ui
                                            .menu_item(assets::t("composer.confirmStopAndSend"))
                                            .clicked();
                                    });
                            } else if enabled {
                                let label = assets::t(if busy {
                                    "composer.steer"
                                } else {
                                    "composer.send"
                                });
                                actions.resume_queue = assets::button(ui, "arrow-up", label);
                            }
                        }
                    });
                }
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
                        // Queue previews and the result list can appear between two
                        // keystrokes. Keep the editor's identity across those changes.
                        let submit = ui.key("side-draft", |ui| {
                            self.side_editor(ui, panel, labels, actions, focused)
                        });
                        let can_ask =
                            enabled && panel.control.is_none() && !panel.draft.trim().is_empty();
                        if busy {
                            ui.row().w_fill().items_center().gap(5).children(|ui| {
                                ui.spacer();
                                if panel.control.is_some() {
                                    chat::busy_button(ui, labels.waiting);
                                    return;
                                }
                                actions.stop =
                                    chat::send_button(ui, assets::t("composer.stop"), true, true);
                                if !panel.draft.trim().is_empty() {
                                    let default = self.running_send_mode(codex, false);
                                    let label = assets::t(if default == "steer" {
                                        "composer.steer"
                                    } else {
                                        "composer.queue"
                                    });
                                    let send = chat::send_button(ui, label, can_ask, false);
                                    let picked = if codex {
                                        Self::send_options(ui, default, can_ask)
                                    } else {
                                        None
                                    };
                                    if can_ask && (submit || send || picked.is_some()) {
                                        let mode = picked.unwrap_or_else(|| {
                                            self.running_send_mode(
                                                codex,
                                                submit && ui.input().command,
                                            )
                                        });
                                        actions.steer = mode == "steer";
                                        actions.ask = !actions.steer;
                                    }
                                }
                            });
                        } else {
                            let send =
                                self.side_toolbar(ui, panel, labels, codex, enabled, can_ask);
                            actions.ask = can_ask && (submit || send);
                        }
                    });
                if tall {
                    Self::key_hints(
                        ui,
                        labels,
                        busy && self.running_send_mode(codex, false) == "queue",
                    );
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
                !enabled,
            );
            chat::send_button(ui, assets::t("side.ask"), can_ask, false)
        })
    }
    fn key_hints(ui: &mut Ui<'_>, labels: &Words, busy: bool) {
        ui.row()
            .w_fill()
            .px(5)
            .items_center()
            .gap(6)
            .children(|ui| {
                ui.text(if busy { labels.queue_keys } else { labels.keys })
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
