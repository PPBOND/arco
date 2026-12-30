use super::{Actions, AgentKind, Conversation, Panel, Ui, Words, assets, split_width, words};
use crate::instance::ScopedKey;

impl Conversation {
    pub(crate) fn side_split(&mut self, ui: &mut Ui<'_>, width: f32) {
        let before = split_width(width, self.product.side_questions.share);
        let mut main = before;
        let labels = words(&self.product.prefs);
        let (_, divider) = ui
            .resizable(&mut main)
            .divider_width(1.)
            .resize_on_release()
            .min(320.)
            .min_rest(320.)
            .aria_label(labels.resize)
            .keyboard_step(16.)
            .first(|ui| self.conversation_beside_panel(ui))
            .second_with_response(|ui| self.side_ui(ui, true));
        if divider.double_clicked() {
            self.product.side_questions.share = None;
        } else if (main - before).abs() > 0.01 {
            self.product.side_questions.share = Some(main / (width - 1.));
        }
    }

    pub(crate) fn side_ui(&mut self, ui: &mut Ui<'_>, wide: bool) {
        // The main pane can open a preview earlier in this same frame.
        if !self.side_open() {
            return;
        }
        let support = self.side_agent_kind();
        let fixed_available = support == Ok(AgentKind::Codex);
        let supported = support.is_ok();
        let switching = self.side_switch_pending();
        let connected = self.product.connected;
        let mut actions = Actions::default();
        let Some(mut panel) = self.product.side_questions.panel.take() else {
            return;
        };
        panel.previewing = false;
        let labels = words(&self.product.prefs);
        ui.scoped_key(("side-chat", panel.chat), |ui| {
            ui.column().fill().gap(0).overflow_hidden().children(|ui| {
                Self::side_header(ui, wide, labels, &mut actions);
                // An ended chat has no context left to choose, and a stacked panel under an
                // SSH terminal can be about 100 pixels tall, so its restart stays near the top.
                if !panel.ended {
                    Self::context_controls(ui, &panel, labels, fixed_available, &mut actions);
                }
                self.side_status(ui, &panel, labels, support, switching, &mut actions);
                let enabled = supported && connected && !switching && !panel.ended;
                Self::side_results(ui, &mut panel, labels, enabled, &mut actions);
                // An ended chat cannot send, so it shows no composer.
                if !panel.ended {
                    self.side_composer(
                        ui,
                        &mut panel,
                        labels,
                        fixed_available,
                        enabled,
                        &mut actions,
                    );
                }
            });
        });
        self.apply_side_actions(ui, panel, actions);
    }

    fn side_header(ui: &mut Ui<'_>, wide: bool, labels: &Words, actions: &mut Actions) {
        let icon = assets::icon_color_at(
            ui,
            "message-square",
            false,
            ui.theme().muted_foreground,
            16.,
        );
        ui.row()
            .w_fill()
            .h(48)
            .pl(16)
            .pr(if wide {
                crate::chrome::CAPTION_WIDTH
            } else {
                8.
            })
            .gap(6)
            .items_center()
            .drag_window()
            .children(|ui| {
                ui.image(&icon).size(16, 16);
                ui.text(labels.answers)
                    .text_size(14.)
                    .font_semibold()
                    .truncate()
                    .w_fill();
                actions.clear = assets::button(ui, "trash-2", assets::t("side.clear"));
                actions.close = assets::button(ui, "x", assets::t("common.close"));
            });
        ui.separator();
    }
    fn context_controls(
        ui: &mut Ui<'_>,
        panel: &Panel,
        labels: &Words,
        fixed_available: bool,
        actions: &mut Actions,
    ) {
        let mut theme = ui.theme();
        theme.control_height_sm = 25.;
        theme.font_size_sm = 12.;
        theme.radius = 8.;
        let muted = theme.muted_foreground;
        let mode = if panel.following {
            labels.live
        } else {
            labels.fixed
        };
        ui.row()
            .w_fill()
            .px(14)
            .py(5)
            .gap(8)
            .items_center()
            .children(|ui| {
                if fixed_available {
                    let mark = if panel.following { "git-branch" } else { "pin" };
                    let icon = assets::icon_color_at(ui, mark, false, muted, 13.);
                    actions.mode = ui.with_theme(theme, |ui| {
                        ui.button(mode)
                            .small()
                            .ghost()
                            .icon(&icon)
                            .icon_size(13.)
                            .tooltip(labels.mode_hint)
                            .disabled(panel.ended)
                            .clicked()
                    });
                }
                ui.text(labels.private)
                    .text_size(12.)
                    .muted()
                    .w_fill()
                    .truncate();
            });
        ui.separator();
    }
    fn side_status(
        &self,
        ui: &mut Ui<'_>,
        panel: &Panel,
        labels: &Words,
        support: Result<AgentKind, &'static str>,
        switching: bool,
        actions: &mut Actions,
    ) {
        let connected = self.product.connected;
        let supported = support.is_ok();
        if panel.ended {
            // The only way forward, beside the reason and above the history, where
            // bottom-right status toasts cannot cover it. Top alignment keeps it in view when
            // the reason wraps in a short panel. The new chat offers the failed question as a
            // draft.
            ui.row()
                .w_fill()
                .px(12)
                .py(6)
                .gap(8)
                .items_start()
                .children(|ui| {
                    ui.text(labels.ended).text_sm().muted().w_fill();
                    actions.restart = ui.button(labels.restart).primary().clicked();
                });
        } else if !supported || !connected || switching {
            ui.row().w_fill().px(12).py(6).children(|ui| {
                ui.text(if let Err(reason) = support {
                    self.unsupported_side_reason(reason)
                } else if switching {
                    labels.finish_switch
                } else {
                    labels.offline
                })
                .text_sm()
                .muted()
                .w_fill();
            });
        }
    }
    fn side_results(
        ui: &mut Ui<'_>,
        panel: &mut Panel,
        labels: &Words,
        can_retry: bool,
        actions: &mut Actions,
    ) {
        if panel.rows.is_empty() {
            ui.column().fill().children(|_| {});
        } else {
            if panel.entries.last().is_some_and(|entry| entry.archived) {
                ui.row().w_fill().px(12).py(4).children(|ui| {
                    ui.text(labels.archive).text_sm().muted().w_fill();
                });
            }

            let can_retry = can_retry && !panel.busy();
            ui.list(panel.rows.len())
                .estimated_row_height(36.)
                .fill()
                .stick_to_end()
                .show(|ui, index| panel.paint_row(ui, index, labels, can_retry, actions));
            if let Some(index) = actions.prepare
                && panel.entries[index].prepare(ui)
            {
                panel.layout();
                ui.request_repaint();
            }
            panel.copy_selection(ui, labels.cancelled);
        }
    }

    fn apply_side_actions(&mut self, ui: &mut Ui<'_>, mut panel: Box<Panel>, actions: Actions) {
        if actions.mode {
            panel.following = !panel.following;
        }
        let current = panel.thread == self.selected;
        let question = actions.ask.then(|| panel.draft.clone());
        if actions.cancel_queued || actions.edit_queued {
            if let Some(item) = panel.queue.pop_front()
                && actions.edit_queued
            {
                panel.draft = item.text;
                panel.focus = true;
            }
            panel.paused &= !panel.queue.is_empty();
        }
        let queued_steer = actions.resume_queue && panel.busy();
        self.product.side_questions.panel = Some(panel);
        if actions.close {
            self.close_side_chat();
        } else if actions.clear {
            self.clear_side_chat();
        } else if actions.restart {
            self.restart_side_chat();
        } else if actions.stop || actions.steer || actions.replace || queued_steer {
            use super::SideAction;
            self.control_side(if actions.stop {
                SideAction::Stop
            } else if queued_steer {
                SideAction::SteerQueued
            } else if actions.replace {
                SideAction::StopAndSend
            } else {
                SideAction::Steer
            });
        } else if actions.resume_queue {
            self.resume_side_queue();
        } else if let Some(question) = question {
            if self.ask_side(&question, None) {
                let panel = self.product.side_questions.panel.as_mut().unwrap();
                panel.draft.clear();
                panel.focus = true;
                ui.request_repaint();
            }
        } else if let Some((id, question)) = actions.retry {
            self.ask_side(&question, Some(id));
        } else if let Some(answer) = actions.quote {
            self.history_action(crate::history_actions::Action::Quote(answer));
        } else if let Some(link) = actions.link
            && current
            && !self.web_link(ui, &link)
            && !self.file_link_action(ui, &link, None)
        {
            if crate::document::file_link(&link).is_some() {
                // The file and browser panes share this slot. Keep the live fork while reading.
                let mut panel = self.product.side_questions.panel.take().unwrap();
                panel.previewing = true;
                self.open_link(&link);
                #[cfg(windows)]
                if self.workspace.open {
                    self.collapse_browser();
                }
                self.product.side_questions.panel = Some(panel);
                ui.request_repaint();
            } else {
                self.open_link(&link);
            }
        }
    }
}
